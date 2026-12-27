//! The value of a property as a tree: structure fields, array items and qualifiers to any depth, for
//! the members of `XMPMeta` that reach inside a value ([`crate::xmp_classes`]).
//!
//! A tree is made from a [`Value`] when a member needs one and turned back into a [`Value`] when the
//! member changed it, so metadata keeps its compact form in between. A value whose RDF is in none of
//! the forms [`Reader::element`] reads (a typed node, `rdf:parseType="Literal"`, text beside
//! elements) is [`Data::Kept`]: it has options and text, and its parts are not reached.
//!
//! A tree holds at most [`MAX_TREE_NODES`] nodes, counting each value and each qualifier, and is
//! written at most [`MAX_DEPTH`] elements deep, those around the property included. It is read from
//! at most [`MAX_TREE_ELEMENTS`] XML elements.

use std::collections::HashSet;
use std::mem::size_of;
use std::rc::Rc;

use craft_xml::{Doctype, El, Limits, Names, Node, Options, UnknownEntity};

use super::path::longest_name;
use super::{
    BINDING_BYTES, Form, Item, MAX_ATTRS, MAX_BYTES, MAX_DEPTH, MAX_NODES, PROP_HAS_LANG, PROP_HAS_QUALIFIERS, PROP_IS_QUALIFIER, PROP_IS_STRUCT,
    PROP_VALUE_IS_URI, PROPERTY_DEPTH, RDF, Registry, Scope, Step, Value, XML, XmpError, attrs, is_named, is_stray_text, push_decls, push_escaped,
    resolve, text_of,
};

/// The most nodes of the value of one property that is read or changed by part.
pub(crate) const MAX_TREE_NODES: usize = 1 << 16;
/// The most XML elements a tree is read from: a value takes at most four, those of the property,
/// field or item, of an `rdf:Description`, of its `rdf:value` and of an array, unless one
/// `rdf:value` holds another.
const MAX_TREE_ELEMENTS: usize = 4 * MAX_TREE_NODES;

#[cfg(test)]
thread_local! {
    /// Tests: how many values [`Tree::from_value`] was asked to read.
    pub(crate) static VALUE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests: how many array items [`select`] looked at.
    pub(crate) static ITEMS_SELECTED_FROM: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A value and its qualifiers.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Tree {
    pub(crate) quals: Vec<Field>,
    pub(crate) data: Data,
}

/// A structure field or a qualifier.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Field {
    pub(crate) ns: Rc<str>,
    pub(crate) name: String,
    pub(crate) tree: Tree,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Data {
    Simple {
        text: String,
        uri: bool,
    },
    Array {
        form: Form,
        items: Vec<Tree>,
    },
    Struct(Vec<Field>),
    /// A whole property whose parts are not reached.
    Kept {
        options: u32,
        text: Option<String>,
    },
}

/// What a member puts at a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum New {
    Text(String),
    Array(Form),
    Struct,
}

/// Why a path does not lead to a value that can be read or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    NotArray,
    NotStruct,
    NotSimple,
    NotAltText,
    /// A field of a value that is no structure.
    NotField,
    /// An array position outside the array.
    Range(i64),
    Missing,
    /// The path leads into a [`Data::Kept`] value.
    Kept,
}

/// A child of a node by its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Qual(usize),
    /// An array item or a structure field.
    Child(usize),
}

/// What reading a value into a tree takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cost {
    /// The most bytes the parsed XML, the tree and one more copy of its text hold together.
    pub(crate) room: usize,
    /// The bytes compared to find the namespaces of the names, and to follow a path.
    pub(crate) lookups: u64,
}

/// How many of each part an XML fragment has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Parts {
    elements: usize,
    /// The namespace declarations included.
    attributes: usize,
    /// The texts between two tags.
    texts: usize,
}

impl Parts {
    /// The most bytes the lists of the parsed XML and a tree read from it take, their texts left out.
    fn room(self) -> usize {
        // A list has room for four entries or for twice those it holds, which is at most twice its
        // entries and two more.
        let nodes = 2 * (self.elements + self.texts).min(MAX_NODES) + 2 * self.elements.min(MAX_NODES);
        let tree = 2 * (self.elements + self.attributes).min(MAX_TREE_NODES);
        let attributes = self.attributes.saturating_mul(4 * size_of::<(String, String)>());
        (nodes * size_of::<Node>() + tree * size_of::<Field>()).saturating_add(attributes)
    }
}

/// The most bytes reading the packet `text` takes besides the metadata it gives: the parsed XML, and
/// `text` itself with the copies of its texts in the XML and in the value being read. The parts are
/// counted without following comments and quotes, which can only add to them.
pub(crate) fn packet_room(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut found = Parts::default();
    for (at, b) in bytes.iter().enumerate() {
        let next = bytes.get(at + 1);
        match b {
            b'<' => found.elements += usize::from(next != Some(&b'/')),
            b'>' => found.texts += usize::from(next.is_some_and(|&next| next != b'<')),
            b'=' => {
                let value = bytes.iter().skip(at + 1).find(|b| !b.is_ascii_whitespace());
                found.attributes += usize::from(matches!(value, Some(b'"' | b'\'')));
            }
            _ => {}
        }
    }
    found.room().saturating_add(text.len().saturating_mul(4))
}

/// The parts of `xml`, as a [`Value::Other`] holds it: without comments, CDATA sections and
/// processing instructions, and with its attribute values in double quotes.
fn parts(xml: &str) -> Parts {
    let bytes = xml.as_bytes();
    let mut found = Parts::default();
    let (mut tag, mut quoted) = (false, false);
    for (at, b) in bytes.iter().enumerate() {
        match b {
            b'<' if !tag => {
                tag = true;
                found.elements += usize::from(bytes.get(at + 1) != Some(&b'/'));
            }
            b'"' if tag => {
                quoted = !quoted;
                found.attributes += usize::from(quoted);
            }
            b'>' if tag && !quoted => {
                tag = false;
                found.texts += usize::from(bytes.get(at + 1).is_some_and(|&next| next != b'<'));
            }
            _ => {}
        }
    }
    found
}

/// The index an item position names in an array of `len` items: -1 is the last.
pub(crate) fn position(index: i64, len: usize) -> Option<usize> {
    let i = if index == -1 { len } else { usize::try_from(index).ok()? };
    (1..=len).contains(&i).then(|| i - 1)
}

/// The position of the first of `items` that `is_it` picks. Each item is looked at once.
fn select(items: &[Tree], is_it: impl Fn(&Tree) -> bool) -> Option<usize> {
    items.iter().position(|item| {
        #[cfg(test)]
        ITEMS_SELECTED_FROM.with(|c| c.set(c.get() + 1));
        is_it(item)
    })
}

impl Field {
    pub(crate) fn is_lang(&self) -> bool {
        &*self.ns == XML
    }

    fn is(&self, ns: &str, name: &str) -> bool {
        &*self.ns == ns && self.name == name
    }

    /// Has the field or qualifier this name and the text `text`?
    fn has(&self, ns: &str, name: &str, text: &str) -> bool {
        self.is(ns, name) && self.tree.text() == Some(text)
    }

    /// The name with the prefix `registry` has for its namespace.
    pub(crate) fn qualified(&self, registry: &Registry) -> Result<String, XmpError> {
        let prefix = registry.prefix_of(&self.ns).ok_or(XmpError::NoPrefix)?;
        Ok(format!("{prefix}:{}", self.name))
    }
}

impl Tree {
    pub(crate) fn leaf(text: String, uri: bool) -> Tree {
        Tree { quals: Vec::new(), data: Data::Simple { text, uri } }
    }

    pub(crate) fn array(form: Form, items: Vec<Tree>) -> Tree {
        Tree { quals: Vec::new(), data: Data::Array { form, items } }
    }

    pub(crate) fn from_new(new: New) -> Tree {
        match new {
            New::Text(text) => Tree::leaf(text, false),
            New::Array(form) => Tree::array(form, Vec::new()),
            New::Struct => Tree { quals: Vec::new(), data: Data::Struct(Vec::new()) },
        }
    }

    /// The node a path makes where none is, given the step after it.
    pub(crate) fn fresh(next: Option<&Step>) -> Result<Tree, Fault> {
        match next {
            None => Ok(Tree::leaf(String::new(), false)),
            Some(Step::Field { .. }) => Ok(Tree::from_new(New::Struct)),
            Some(_) => Err(Fault::Missing),
        }
    }

    /// The text of `item`, with its language when it has one.
    pub(crate) fn from_item(item: Item, xml: &Rc<str>) -> Tree {
        let quals = item.lang.into_iter().map(|l| Field { ns: Rc::clone(xml), name: "lang".into(), tree: Tree::leaf(l, false) }).collect();
        Tree { quals, data: Data::Simple { text: item.text, uri: false } }
    }

    /// The array item this simple value is, `None` when it is a URI or has a qualifier other than a
    /// language.
    pub(crate) fn to_item(&self) -> Option<Item> {
        let Data::Simple { text, uri: false } = &self.data else { return None };
        match self.quals.as_slice() {
            [] => Some(Item { text: text.clone(), lang: None }),
            [q] if q.is_lang() && q.tree.quals.is_empty() => Some(Item { text: text.clone(), lang: Some(q.tree.text()?.to_string()) }),
            _ => None,
        }
    }

    /// The text of the `xml:lang` qualifier.
    pub(crate) fn lang(&self) -> Option<&str> {
        self.quals.iter().find(|q| q.is_lang()).and_then(|q| q.tree.text())
    }

    fn has_lang(&self) -> bool {
        self.lang().is_some_and(|l| !l.is_empty())
    }

    /// Is the value a language alternative: an `rdf:Alt` whose items, if it has any, all have a
    /// language?
    pub(crate) fn is_alt_text(&self) -> bool {
        matches!(&self.data, Data::Array { form: Form::Alt, items } if items.iter().all(Tree::has_lang))
    }

    /// The options `XMPProperty.options` gives.
    pub(crate) fn options(&self) -> u32 {
        let own = match &self.data {
            Data::Simple { uri, .. } => {
                if *uri {
                    PROP_VALUE_IS_URI
                } else {
                    0
                }
            }
            Data::Array { form, items } => form.options() | if !items.is_empty() && self.is_alt_text() { super::ARRAY_IS_ALTTEXT } else { 0 },
            Data::Struct(_) => PROP_IS_STRUCT,
            Data::Kept { options, .. } => *options,
        };
        own | if self.quals.is_empty() { 0 } else { PROP_HAS_QUALIFIERS } | if self.lang().is_some() { PROP_HAS_LANG } else { 0 }
    }

    /// [`Tree::options`], marked as those of a qualifier when the value is one.
    pub(crate) fn options_as(&self, qualifier: bool) -> u32 {
        self.options() | if qualifier { PROP_IS_QUALIFIER } else { 0 }
    }

    /// The text `XMPProperty.value` gives; `None` for an array or a structure.
    pub(crate) fn text(&self) -> Option<&str> {
        match &self.data {
            Data::Simple { text, .. } => Some(text),
            Data::Kept { text, .. } => text.as_deref(),
            Data::Array { .. } | Data::Struct(_) => None,
        }
    }

    fn len(&self) -> usize {
        match &self.data {
            Data::Array { items, .. } => items.len(),
            Data::Struct(fields) => fields.len(),
            Data::Simple { .. } | Data::Kept { .. } => 0,
        }
    }

    /// Has the value no items and no fields?
    pub(crate) fn is_leaf(&self) -> bool {
        self.len() == 0
    }

    /// The estimated bytes the tree holds, the unused room of its lists and texts included. The
    /// namespaces, which its fields share, are not counted.
    pub(crate) fn heap_bytes(&self) -> usize {
        let spare = |capacity: usize, len: usize| (capacity - len) * size_of::<Field>();
        let fields =
            |list: &Vec<Field>| spare(list.capacity(), list.len()) + list.iter().map(|f| f.name.capacity() + f.tree.heap_bytes()).sum::<usize>();
        let own = match &self.data {
            Data::Array { items, .. } => spare(items.capacity(), items.len()) + items.iter().map(Tree::heap_bytes).sum::<usize>(),
            Data::Struct(list) => fields(list),
            Data::Simple { text, .. } => text.capacity(),
            Data::Kept { text, .. } => text.as_ref().map_or(0, String::capacity),
        };
        size_of::<Field>() + own + fields(&self.quals)
    }

    /// Gives back the unused room of the node's own lists and text.
    fn shrink(&mut self) {
        self.quals.shrink_to_fit();
        match &mut self.data {
            Data::Simple { text, .. } => text.shrink_to_fit(),
            Data::Array { items, .. } => items.shrink_to_fit(),
            Data::Struct(fields) => fields.shrink_to_fit(),
            Data::Kept { .. } => {}
        }
    }

    /// The bytes of the namespaces of the fields and qualifiers, each counted once.
    pub(crate) fn namespace_bytes(&self) -> usize {
        let mut found = Namespaces { list: Vec::new(), seen: HashSet::new() };
        found.of(self);
        found.list.iter().map(|ns| ns.len()).sum()
    }

    /// The most bytes [`Tree::to_value`] holds: a copy of the tree, or its XML, in which a character
    /// can take six bytes and a text being added to can have room for twice its bytes.
    pub(crate) fn value_room(&self) -> usize {
        let bytes = self.heap_bytes().saturating_add(self.namespace_bytes());
        bytes.saturating_mul(2).max(bytes.saturating_mul(6).min(MAX_BYTES).saturating_mul(2))
    }

    /// The bytes of the longest text in the tree.
    pub(crate) fn longest_text(&self) -> usize {
        let fields = match &self.data {
            Data::Struct(fields) => fields.as_slice(),
            _ => &[],
        };
        let parts = self.items().unwrap_or_default().iter().chain(self.quals.iter().chain(fields).map(|f| &f.tree));
        parts.map(Tree::longest_text).max().unwrap_or(0).max(self.text().map_or(0, str::len))
    }

    // ---- paths ----

    pub(crate) fn child(&self, slot: Slot) -> Option<&Tree> {
        match (slot, &self.data) {
            (Slot::Qual(n), _) => self.quals.get(n).map(|q| &q.tree),
            (Slot::Child(n), Data::Array { items, .. }) => items.get(n),
            (Slot::Child(n), Data::Struct(fields)) => fields.get(n).map(|f| &f.tree),
            _ => None,
        }
    }

    fn child_mut(&mut self, slot: Slot) -> Option<&mut Tree> {
        match (slot, &mut self.data) {
            (Slot::Qual(n), _) => self.quals.get_mut(n).map(|q| &mut q.tree),
            (Slot::Child(n), Data::Array { items, .. }) => items.get_mut(n),
            (Slot::Child(n), Data::Struct(fields)) => fields.get_mut(n).map(|f| &mut f.tree),
            _ => None,
        }
    }

    /// The structure field or qualifier in `slot`; `None` for an array item.
    pub(crate) fn field(&self, slot: Slot) -> Option<&Field> {
        match (slot, &self.data) {
            (Slot::Qual(n), _) => self.quals.get(n),
            (Slot::Child(n), Data::Struct(fields)) => fields.get(n),
            _ => None,
        }
    }

    /// The child after `last`, or the first with `None`: the qualifiers, unless `omit` leaves them
    /// out, then the items or fields.
    pub(crate) fn next_child(&self, last: Option<Slot>, omit: bool) -> Option<Slot> {
        let (qual, child) = match last {
            None => (Some(0), 0),
            Some(Slot::Qual(n)) => (Some(n + 1), 0),
            Some(Slot::Child(n)) => (None, n + 1),
        };
        match qual {
            Some(n) if !omit && n < self.quals.len() => Some(Slot::Qual(n)),
            _ => (child < self.len()).then_some(Slot::Child(child)),
        }
    }

    /// The child `step` names, `None` when there is no such child.
    pub(crate) fn locate(&self, step: &Step) -> Result<Option<Slot>, Fault> {
        if matches!(self.data, Data::Kept { .. }) {
            return Err(Fault::Kept);
        }
        let found = match step {
            Step::Qual { ns, name } => return Ok(self.quals.iter().position(|q| q.is(ns, name)).map(Slot::Qual)),
            Step::Field { ns, name } => {
                let Data::Struct(fields) = &self.data else { return Err(Fault::NotField) };
                fields.iter().position(|f| f.is(ns, name))
            }
            Step::Item(index) => position(*index, self.items()?.len()),
            Step::Lang(lang) => self.items()?.iter().position(|i| i.lang().is_some_and(|l| l.eq_ignore_ascii_case(lang))),
            Step::Where { ns, name, text } => {
                let fields = |i: &Tree| matches!(&i.data, Data::Struct(fields) if fields.iter().any(|f| f.has(ns, name, text)));
                select(self.items()?, fields)
            }
            Step::WhereQual { ns, name, text } => select(self.items()?, |i| i.quals.iter().any(|q| q.has(ns, name, text))),
        };
        Ok(found.map(Slot::Child))
    }

    pub(crate) fn items(&self) -> Result<&[Tree], Fault> {
        match &self.data {
            Data::Array { items, .. } => Ok(items),
            Data::Kept { .. } => Err(Fault::Kept),
            Data::Simple { .. } | Data::Struct(_) => Err(Fault::NotArray),
        }
    }

    pub(crate) fn items_mut(&mut self) -> Result<&mut Vec<Tree>, Fault> {
        match &mut self.data {
            Data::Array { items, .. } => Ok(items),
            Data::Kept { .. } => Err(Fault::Kept),
            Data::Simple { .. } | Data::Struct(_) => Err(Fault::NotArray),
        }
    }

    /// The node at `steps`, `None` when a step names no child.
    pub(crate) fn find(&self, steps: &[Step]) -> Result<Option<&Tree>, Fault> {
        let mut node = self;
        for step in steps {
            let Some(child) = node.locate(step)?.and_then(|slot| node.child(slot)) else { return Ok(None) };
            node = child;
        }
        Ok(Some(node))
    }

    pub(crate) fn find_mut(&mut self, steps: &[Step]) -> Result<Option<&mut Tree>, Fault> {
        let mut node = self;
        for step in steps {
            let Some(slot) = node.locate(step)? else { return Ok(None) };
            let Some(child) = node.child_mut(slot) else { return Ok(None) };
            node = child;
        }
        Ok(Some(node))
    }

    /// The node at `steps`, with the structure fields and qualifiers on the way made where there are
    /// none, and whether the node itself was made. An array item is never made.
    pub(crate) fn make(&mut self, steps: &[Step]) -> Result<(&mut Tree, bool), Fault> {
        let mut node = self;
        let mut made = false;
        for (n, step) in steps.iter().enumerate() {
            let found = node.locate(step)?;
            made = found.is_none();
            let slot = match found {
                Some(slot) => slot,
                None => node.add(step, steps.get(n + 1))?,
            };
            node = node.child_mut(slot).ok_or(Fault::Missing)?;
        }
        Ok((node, made))
    }

    fn add(&mut self, step: &Step, next: Option<&Step>) -> Result<Slot, Fault> {
        match (step, &mut self.data) {
            (Step::Field { ns, name }, Data::Struct(fields)) => {
                fields.push(Field { ns: ns.as_str().into(), name: name.clone(), tree: Tree::fresh(next)? });
                Ok(Slot::Child(fields.len() - 1))
            }
            (Step::Field { .. }, _) => Err(Fault::NotField),
            (Step::Qual { ns, name }, _) => {
                let qual = Field { ns: ns.as_str().into(), name: name.clone(), tree: Tree::fresh(next)? };
                // A language comes before the other qualifiers.
                let at = if qual.is_lang() { 0 } else { self.quals.len() };
                self.quals.insert(at, qual);
                Ok(Slot::Qual(at))
            }
            (Step::Item(index), _) => Err(Fault::Range(*index)),
            (Step::Lang(_) | Step::Where { .. } | Step::WhereQual { .. }, _) => Err(Fault::Missing),
        }
    }

    /// Adds the item an alias stands for, which `step` names, to this array when it has none, and
    /// says whether it did. `next` is the step after it.
    pub(crate) fn add_alias_item(&mut self, step: &Step, next: Option<&Step>) -> Result<bool, Fault> {
        if self.locate(step)?.is_some() {
            return Ok(false);
        }
        let mut item = Tree::fresh(next)?;
        if let Step::Lang(lang) = step {
            item.quals.push(Field { ns: XML.into(), name: "lang".into(), tree: Tree::leaf(lang.clone(), false) });
        }
        self.items_mut()?.insert(0, item);
        Ok(true)
    }

    /// Gives the node the value `new`, and says whether that changed it. A node that was there before
    /// (`made` false) keeps its kind and its qualifiers: a simple value takes a new text, and an array
    /// or a structure stays as it is.
    pub(crate) fn put(&mut self, new: New, made: bool) -> Result<bool, Fault> {
        if made {
            self.data = Tree::from_new(new).data;
            return Ok(true);
        }
        match (new, &mut self.data) {
            (_, Data::Kept { .. }) => Err(Fault::Kept),
            (New::Text(new), Data::Simple { text, uri }) => {
                *text = new;
                *uri = false;
                Ok(true)
            }
            (New::Array(_), Data::Array { .. }) | (New::Struct, Data::Struct(_)) => Ok(false),
            (New::Text(_), _) => Err(Fault::NotSimple),
            (New::Array(_), _) => Err(Fault::NotArray),
            (New::Struct, _) => Err(Fault::NotStruct),
        }
    }

    /// Takes out the node at `steps`, which are not empty, and says whether there was one.
    pub(crate) fn remove(&mut self, steps: &[Step]) -> Result<bool, Fault> {
        let Some((last, parents)) = steps.split_last() else { return Ok(false) };
        let Some(parent) = self.find_mut(parents)? else { return Ok(false) };
        let Some(slot) = parent.locate(last)? else { return Ok(false) };
        let list = match (slot, &mut parent.data) {
            (Slot::Child(n), Data::Array { items, .. }) => {
                items.remove(n);
                return Ok(true);
            }
            (Slot::Child(_), Data::Struct(fields)) => fields,
            (Slot::Qual(_), _) => &mut parent.quals,
            (Slot::Child(_), _) => return Ok(false),
        };
        // A packet may give a name twice; none of them stays.
        if let Step::Field { ns, name } | Step::Qual { ns, name } = last {
            list.retain(|f| !f.is(ns, name));
        }
        Ok(true)
    }

    // ---- sorting ----

    /// Sorts the structure fields by their qualified names, the unordered arrays of simple items by
    /// value and the language alternatives by language, `x-default` first, at every depth, inside
    /// qualifiers too. The qualifiers themselves keep their order. Says whether anything moved.
    pub(crate) fn sort(&mut self, registry: &Registry) -> Result<bool, XmpError> {
        let mut moved = false;
        for q in &mut self.quals {
            moved |= q.tree.sort(registry)?;
        }
        match &mut self.data {
            Data::Struct(fields) => {
                let mut names = Vec::with_capacity(fields.len());
                for f in fields.iter_mut() {
                    moved |= f.tree.sort(registry)?;
                    names.push(f.qualified(registry)?);
                }
                if !names.is_sorted() {
                    let mut named: Vec<(String, Field)> = names.into_iter().zip(std::mem::take(fields)).collect();
                    named.sort_by(|a, b| a.0.cmp(&b.0));
                    *fields = named.into_iter().map(|(_, f)| f).collect();
                    moved = true;
                }
            }
            Data::Array { form, items } => {
                for item in items.iter_mut() {
                    moved |= item.sort(registry)?;
                }
                if *form == Form::Bag && items.iter().all(|i| matches!(i.data, Data::Simple { .. })) {
                    if !items.is_sorted_by(|a, b| a.text() <= b.text()) {
                        items.sort_by(|a, b| a.text().cmp(&b.text()));
                        moved = true;
                    }
                } else if *form == Form::Alt && items.iter().all(Tree::has_lang) && !items.is_sorted_by_key(|i| super::lang_key(i.lang())) {
                    items.sort_by_cached_key(|i| super::lang_key(i.lang()));
                    moved = true;
                }
            }
            Data::Simple { .. } | Data::Kept { .. } => {}
        }
        Ok(moved)
    }

    // ---- to and from values ----

    /// What [`Tree::from_value`] takes for `value`, or [`XmpError::TooLarge`] when the value is known
    /// to be too large without reading it.
    pub(crate) fn cost(value: &Value) -> Result<Cost, XmpError> {
        match value {
            Value::Simple { text, .. } => Ok(Cost { room: size_of::<Field>() + 2 * text.len(), lookups: 0 }),
            Value::Array { items, .. } => {
                if !fits(items) {
                    return Err(XmpError::TooLarge);
                }
                Ok(Cost { room: items_room(items), lookups: 0 })
            }
            Value::Other { xml, decls, .. } => {
                let parts = parts(xml);
                if parts.elements > MAX_TREE_ELEMENTS {
                    return Err(XmpError::TooLarge);
                }
                // An element's name is looked up up to six times, among all the declarations in scope.
                let lookups = ((6 * parts.elements + parts.attributes) as u64).saturating_mul(BINDING_BYTES * (*decls as u64 + 1));
                Ok(Cost { room: parts.room() + 4 * xml.len(), lookups })
            }
        }
    }

    /// What [`Tree::part`] takes for `value` and `steps`: an item of an array of simple items is read
    /// without the others, and the steps after it compare the names of that item alone.
    pub(crate) fn part_cost(value: &Value, steps: &[Step]) -> Result<Cost, XmpError> {
        match (value, steps.split_first()) {
            (Value::Array { .. }, Some((step, rest))) => {
                let Some(item) = Tree::simple_item(value, step) else { return Ok(Cost::default()) };
                Ok(Cost { room: items_room(std::slice::from_ref(item)), lookups: 4 * longest_name(rest) as u64 })
            }
            _ => Tree::cost_to(value, steps),
        }
    }

    /// [`Tree::cost`] with the names that following `steps` compares. A field or qualifier is met by at
    /// most two of the steps, a selector and the one after it, and a change can follow the steps twice.
    pub(crate) fn cost_to(value: &Value, steps: &[Step]) -> Result<Cost, XmpError> {
        let mut cost = Tree::cost(value)?;
        let longest = longest_name(steps);
        if longest != 0 {
            let names = match value {
                Value::Simple { .. } => 0,
                Value::Array { items, .. } => items.len(),
                Value::Other { xml, .. } => {
                    let parts = parts(xml);
                    parts.elements + parts.attributes
                }
            };
            cost.lookups = cost.lookups.saturating_add((names as u64).saturating_mul(4 * longest as u64));
        }
        Ok(cost)
    }

    /// The item `step` names by position or language when `value` is an array of simple items.
    pub(crate) fn simple_item<'v>(value: &'v Value, step: &Step) -> Option<&'v Item> {
        let Value::Array { items, .. } = value else { return None };
        match step {
            Step::Item(index) => position(*index, items.len()).and_then(|at| items.get(at)),
            Step::Lang(lang) => items.iter().find(|i| i.lang.as_ref().is_some_and(|l| l.eq_ignore_ascii_case(lang))),
            // A simple item has no field, and no qualifier besides its language.
            Step::Where { .. } | Step::WhereQual { .. } | Step::Field { .. } | Step::Qual { .. } => None,
        }
    }

    /// The node at `steps` in `value`, `None` when they lead to none. An item of an array of simple
    /// items is read alone, however long the array is.
    pub(crate) fn part(value: &Value, steps: &[Step]) -> Result<Option<Tree>, XmpError> {
        let (mut tree, rest) = match (value, steps.split_first()) {
            (Value::Array { .. }, Some((step, rest))) => {
                let Some(item) = Tree::simple_item(value, step) else { return Ok(None) };
                (Tree::from_item(item.clone(), &XML.into()), rest)
            }
            _ => (Tree::from_value(value)?, steps),
        };
        match tree.find_mut(rest) {
            Ok(node) => Ok(node.map(|node| std::mem::replace(node, Tree::leaf(String::new(), false)))),
            Err(Fault::Kept) => Err(XmpError::NotYet),
            Err(_) => Ok(None),
        }
    }

    /// `value` as one node whose parts are not reached.
    pub(crate) fn whole(value: &Value) -> Tree {
        Tree { quals: Vec::new(), data: Data::Kept { options: value.options(), text: value.text().map(str::to_string) } }
    }

    /// The tree of `value`, or [`XmpError::TooLarge`] when it would hold more than [`MAX_TREE_NODES`]
    /// nodes or be read from more than [`MAX_TREE_ELEMENTS`] elements.
    pub(crate) fn from_value(value: &Value) -> Result<Tree, XmpError> {
        #[cfg(test)]
        VALUE_READS.with(|c| c.set(c.get() + 1));
        match value {
            Value::Simple { text, uri } => Ok(Tree::leaf(text.clone(), *uri)),
            Value::Array { form, items } => {
                if !fits(items) {
                    return Err(XmpError::TooLarge);
                }
                let xml: Rc<str> = XML.into();
                Ok(Tree::array(*form, items.iter().map(|i| Tree::from_item(i.clone(), &xml)).collect()))
            }
            Value::Other { xml, options, text, .. } => {
                Tree::cost(value)?;
                // The XML nodes also count the text between the elements, indentation included.
                let limits = Limits {
                    max_input: usize::MAX,
                    max_depth: MAX_DEPTH,
                    max_nodes: MAX_NODES,
                    max_elements: MAX_TREE_ELEMENTS,
                    max_attrs: MAX_ATTRS,
                    ..Limits::DEFAULT
                };
                let opts = Options {
                    names: Names::AsWritten,
                    doctype: Doctype::Reject,
                    unknown_entity: UnknownEntity::Error,
                    drop_blank_text: false,
                    limits,
                    ..Options::default()
                }
                .strict();
                let root = opts.parse(xml.as_bytes()).map_err(|e| if e.is_limit() { XmpError::TooLarge } else { XmpError::Malformed })?;
                let tree = Reader::new().element(&root, &mut Scope::new())?;
                Ok(tree.unwrap_or_else(|| Tree { quals: Vec::new(), data: Data::Kept { options: *options, text: text.clone() } }))
            }
        }
    }

    /// The value of the property `name` in the namespace `ns` that holds this tree. One that could
    /// not be read back is refused: more than [`MAX_TREE_NODES`] nodes, elements nested past the depth
    /// a packet may have, or too many namespaces or bytes.
    pub(crate) fn to_value(&self, ns: &str, name: &str, registry: &Registry) -> Result<Value, XmpError> {
        if self.quals.is_empty() {
            match &self.data {
                Data::Simple { text, uri } => return Ok(Value::Simple { text: text.clone(), uri: *uri }),
                Data::Array { form, items } => {
                    if let Some(items) = items.iter().map(Tree::to_item).collect::<Option<Vec<Item>>>() {
                        return if fits(&items) { Ok(Value::Array { form: *form, items }) } else { Err(XmpError::TooLarge) };
                    }
                }
                Data::Struct(_) | Data::Kept { .. } => {}
            }
        }
        let mut found = Namespaces { list: vec![ns, RDF], seen: HashSet::from([ns, RDF]) };
        found.of(self);
        let mut header = String::new();
        for uri in &found.list {
            let prefix = registry.prefix_of(uri).ok_or(XmpError::NoPrefix)?;
            header.push_str(&format!(" xmlns:{prefix}=\"{}\"", craft_xml::esc_attr(uri)));
        }
        // The property's element also takes `xml:lang` and `rdf:parseType`.
        if found.list.len() + 2 > MAX_ATTRS {
            return Err(XmpError::TooLarge);
        }
        let prefix = registry.prefix_of(ns).ok_or(XmpError::NoPrefix)?;
        let mut out = Writer { registry, out: String::new(), nodes: 0 };
        out.element(&format!("{prefix}:{name}"), self, &header, 1)?;
        if out.nodes > MAX_TREE_NODES {
            return Err(XmpError::TooLarge);
        }
        out.out.shrink_to_fit();
        Ok(Value::Other {
            expanded_bytes: out.out.len(),
            xml: out.out,
            options: self.options(),
            text: self.text().map(str::to_string),
            decls: found.list.len(),
        })
    }
}

/// The most bytes `items` take in a tree, with one more copy of their text.
fn items_room(items: &[Item]) -> usize {
    let texts: usize = items.iter().map(|i| i.text.len() + i.lang.as_ref().map_or(0, String::len)).sum();
    (2 * items.len() + 1) * 2 * size_of::<Field>() + 2 * texts
}

/// Is an array of `items` a tree of at most [`MAX_TREE_NODES`] nodes?
fn fits(items: &[Item]) -> bool {
    1 + items.len() + items.iter().filter(|i| i.lang.is_some()).count() <= MAX_TREE_NODES
}

/// The options and text of the property element `p`, whose value is in a form a [`Tree`] holds, or
/// `None`.
pub(super) fn shape(p: &El, scope: &mut Scope) -> Option<(u32, Option<String>)> {
    let tree = Reader::new().element(p, scope).ok()??;
    let options = tree.options();
    let text = match tree.data {
        Data::Simple { text, .. } => Some(text),
        _ => None,
    };
    Some((options, text))
}

/// The namespaces of the fields and qualifiers of a tree, each once, in the order they are met.
struct Namespaces<'t> {
    list: Vec<&'t str>,
    seen: HashSet<&'t str>,
}

impl<'t> Namespaces<'t> {
    fn of(&mut self, tree: &'t Tree) {
        let fields = match &tree.data {
            Data::Struct(fields) => fields.as_slice(),
            Data::Array { items, .. } => {
                items.iter().for_each(|i| self.of(i));
                &[]
            }
            Data::Simple { .. } | Data::Kept { .. } => &[],
        };
        for f in tree.quals.iter().chain(fields) {
            if &*f.ns != XML && self.seen.insert(&f.ns) {
                self.list.push(&f.ns);
            }
            self.of(&f.tree);
        }
    }
}

/// Reads the RDF of property elements into trees.
struct Reader {
    /// The namespaces read, each held once.
    pool: HashSet<Rc<str>>,
    nodes: usize,
}

/// The parts of a structure's content: its fields, and the value of its `rdf:value`.
#[derive(Default)]
struct Content {
    fields: Vec<Field>,
    value: Option<Tree>,
}

impl Content {
    /// The structure, or the value in the `rdf:value` form with the fields as its qualifiers.
    fn tree(self) -> Tree {
        match self.value {
            Some(mut tree) => {
                tree.quals.extend(self.fields);
                tree
            }
            None => Tree { quals: Vec::new(), data: Data::Struct(self.fields) },
        }
    }
}

impl Reader {
    fn new() -> Reader {
        Reader { pool: HashSet::new(), nodes: 0 }
    }

    fn count(&mut self) -> Result<(), XmpError> {
        self.nodes += 1;
        if self.nodes > MAX_TREE_NODES { Err(XmpError::TooLarge) } else { Ok(()) }
    }

    fn field(&mut self, ns: &str, name: &str, tree: Tree) -> Field {
        let ns = match self.pool.get(ns) {
            Some(shared) => Rc::clone(shared),
            None => {
                let shared: Rc<str> = ns.into();
                self.pool.insert(Rc::clone(&shared));
                shared
            }
        };
        Field { ns, name: name.to_string(), tree }
    }

    /// The value of the property element, field or item `el` with its qualifiers, `None` when its
    /// form is not one read here (XMP Specification Part 1, 7.4 to 7.9): text or an `rdf:resource`
    /// with its other attributes as qualifiers, a container, a structure in `rdf:Description`, with
    /// `rdf:parseType="Resource"` or as the attributes of an empty element, and the `rdf:value` form
    /// of a value with qualifiers.
    fn element(&mut self, el: &El, scope: &mut Scope) -> Result<Option<Tree>, XmpError> {
        let mark = scope.len();
        push_decls(el, scope);
        let tree = self.element_in_scope(el, scope);
        scope.truncate(mark);
        tree
    }

    fn element_in_scope(&mut self, el: &El, scope: &mut Scope) -> Result<Option<Tree>, XmpError> {
        self.count()?;
        let (mut lang, mut resource, mut resource_type) = (None, None, false);
        let mut held = Content::default();
        for (k, v) in attrs(el) {
            let Some((ns, local)) = resolve(k, scope, false) else { return Ok(None) };
            match (ns.as_str(), local) {
                (XML, "lang") => lang = Some(v),
                (RDF, "resource") => resource = Some(v),
                (RDF, "value") => held.value = Some(Tree::leaf(v.to_string(), false)),
                (RDF, "parseType") if v == "Resource" => resource_type = true,
                (RDF | XML | "", _) => return Ok(None),
                _ => {
                    self.count()?;
                    let field = self.field(&ns, local, Tree::leaf(v.to_string(), false));
                    held.fields.push(field);
                }
            }
        }
        let blank = !el.children.iter().any(is_stray_text);
        let children: Vec<&El> = el.elements().collect();
        let bare = resource.is_none() && held.value.is_none() && held.fields.is_empty();
        let tree = if resource_type {
            if !bare || !blank {
                return Ok(None);
            }
            self.content(&children, held, scope)?.map(Content::tree)
        } else if let [child] = children.as_slice() {
            if !bare || !blank {
                return Ok(None);
            }
            self.node(child, scope)?
        } else if !children.is_empty() {
            None
        } else if let Some(uri) = resource {
            (blank && held.value.is_none()).then(|| Tree { quals: held.fields, data: Data::Simple { text: uri.to_string(), uri: true } })
        } else if blank && (held.value.is_some() || !held.fields.is_empty()) {
            Some(held.tree())
        } else if held.value.is_some() {
            None
        } else {
            Some(Tree { quals: held.fields, data: Data::Simple { text: text_of(el), uri: false } })
        };
        let Some(mut tree) = tree else { return Ok(None) };
        if let Some(lang) = lang {
            if tree.lang().is_some() {
                return Ok(None);
            }
            self.count()?;
            let lang = self.field(XML, "lang", Tree::leaf(lang.to_string(), false));
            tree.quals.insert(0, lang);
        }
        tree.shrink();
        Ok(Some(tree))
    }

    /// The value of the one element inside a property element: a container or an `rdf:Description`.
    fn node(&mut self, el: &El, scope: &mut Scope) -> Result<Option<Tree>, XmpError> {
        let mark = scope.len();
        push_decls(el, scope);
        let tree = self.node_in_scope(el, scope);
        scope.truncate(mark);
        tree
    }

    fn node_in_scope(&mut self, el: &El, scope: &mut Scope) -> Result<Option<Tree>, XmpError> {
        if el.children.iter().any(is_stray_text) {
            return Ok(None);
        }
        let own = attrs(el);
        if is_named(&el.name, scope, true, RDF, "Description") {
            let mut held = Content::default();
            for (k, v) in own {
                let Some((ns, local)) = resolve(k, scope, false) else { return Ok(None) };
                match (ns.as_str(), local) {
                    (RDF, "value") => held.value = Some(Tree::leaf(v.to_string(), false)),
                    (RDF | XML | "", _) => return Ok(None),
                    _ => {
                        self.count()?;
                        let field = self.field(&ns, local, Tree::leaf(v.to_string(), false));
                        held.fields.push(field);
                    }
                }
            }
            let children: Vec<&El> = el.elements().collect();
            return Ok(self.content(&children, held, scope)?.map(Content::tree));
        }
        let form = [Form::Bag, Form::Seq, Form::Alt].into_iter().find(|f| is_named(&el.name, scope, true, RDF, &f.element()[4..]));
        let Some(form) = form.filter(|_| own.is_empty()) else { return Ok(None) };
        let mut items = Vec::new();
        for li in el.elements() {
            let mark = scope.len();
            push_decls(li, scope);
            let named = is_named(&li.name, scope, true, RDF, "li");
            scope.truncate(mark);
            if !named {
                return Ok(None);
            }
            let Some(item) = self.element(li, scope)? else { return Ok(None) };
            items.push(item);
        }
        Ok(Some(Tree::array(form, items)))
    }

    /// `held` with the field elements `children` added.
    fn content(&mut self, children: &[&El], mut held: Content, scope: &mut Scope) -> Result<Option<Content>, XmpError> {
        for c in children {
            let mark = scope.len();
            push_decls(c, scope);
            let name = resolve(&c.name, scope, true);
            scope.truncate(mark);
            let Some((ns, local)) = name else { return Ok(None) };
            let is_value = ns == RDF && local == "value";
            if !is_value && (ns.is_empty() || ns == RDF || ns == XML) || is_value && held.value.is_some() {
                return Ok(None);
            }
            if is_value {
                // The value and the element that holds it with its qualifiers are one node.
                self.nodes = self.nodes.saturating_sub(1);
            }
            let Some(tree) = self.element(c, scope)? else { return Ok(None) };
            if is_value {
                held.value = Some(tree);
            } else {
                let field = self.field(&ns, local, tree);
                held.fields.push(field);
            }
        }
        Ok(Some(held))
    }
}

/// Writes a tree as RDF, in the forms [`Reader::element`] reads.
struct Writer<'r> {
    registry: &'r Registry,
    out: String,
    nodes: usize,
}

impl Writer<'_> {
    fn push(&mut self, s: &str) -> Result<(), XmpError> {
        if self.out.len().saturating_add(s.len()) > MAX_BYTES {
            return Err(XmpError::TooLarge);
        }
        self.out.push_str(s);
        Ok(())
    }

    /// `text` escaped for an attribute or for an element.
    fn escaped(&mut self, text: &str, attribute: bool) -> Result<(), XmpError> {
        push_escaped(text, attribute, |piece| self.push(piece))
    }

    /// The element `name`, `depth` elements deep in the property, with the namespace declarations
    /// `header` and the value and qualifiers of `tree`.
    fn element(&mut self, name: &str, tree: &Tree, header: &str, depth: usize) -> Result<(), XmpError> {
        self.nodes += 1;
        // Each value may be inside a container or an `rdf:value` of its own.
        if self.nodes > MAX_TREE_NODES || PROPERTY_DEPTH + depth > MAX_DEPTH {
            return Err(XmpError::TooLarge);
        }
        self.push("<")?;
        self.push(name)?;
        self.push(header)?;
        if let Some(q) = tree.quals.iter().find(|q| q.is_lang()) {
            // A language is an attribute, which holds text alone.
            let Tree { quals, data: Data::Simple { text, uri: false } } = &q.tree else { return Err(XmpError::BadName) };
            if !quals.is_empty() {
                return Err(XmpError::BadName);
            }
            self.nodes += 1;
            self.push(" xml:lang=\"")?;
            self.escaped(text, true)?;
            self.push("\"")?;
        }
        let plain = tree.quals.iter().all(Field::is_lang) && (tree.quals.is_empty() || matches!(tree.data, Data::Simple { .. }));
        if plain {
            return self.data(name, &tree.data, depth);
        }
        self.push(" rdf:parseType=\"Resource\"><rdf:value")?;
        self.data("rdf:value", &tree.data, depth + 1)?;
        for q in tree.quals.iter().filter(|q| !q.is_lang()) {
            self.element(&q.qualified(self.registry)?, &q.tree, "", depth + 1)?;
        }
        self.close(name)
    }

    fn close(&mut self, name: &str) -> Result<(), XmpError> {
        self.push("</")?;
        self.push(name)?;
        self.push(">")
    }

    /// The rest of the element `name`, `depth` elements deep, whose start tag is still open.
    fn data(&mut self, name: &str, data: &Data, depth: usize) -> Result<(), XmpError> {
        if PROPERTY_DEPTH + depth > MAX_DEPTH {
            return Err(XmpError::TooLarge);
        }
        match data {
            Data::Simple { text, uri: true } => {
                self.push(" rdf:resource=\"")?;
                self.escaped(text, true)?;
                self.push("\"/>")
            }
            Data::Simple { text, uri: false } if text.is_empty() => self.push("/>"),
            Data::Simple { text, uri: false } => {
                self.push(">")?;
                self.escaped(text, false)?;
                self.close(name)
            }
            Data::Array { form, items } => {
                if PROPERTY_DEPTH + depth + 1 > MAX_DEPTH {
                    return Err(XmpError::TooLarge);
                }
                self.push("><")?;
                self.push(form.element())?;
                if items.is_empty() {
                    self.push("/>")?;
                    return self.close(name);
                }
                self.push(">")?;
                for item in items {
                    self.element("rdf:li", item, "", depth + 2)?;
                }
                self.close(form.element())?;
                self.close(name)
            }
            Data::Struct(fields) => {
                self.push(" rdf:parseType=\"Resource\"")?;
                if fields.is_empty() {
                    return self.push("/>");
                }
                self.push(">")?;
                for f in fields {
                    self.element(&f.qualified(self.registry)?, &f.tree, "", depth + 1)?;
                }
                self.close(name)
            }
            Data::Kept { .. } => Err(XmpError::Malformed),
        }
    }
}
