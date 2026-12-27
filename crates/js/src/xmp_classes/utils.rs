//! `XMPUtils`, the functions that compose paths, join and separate array items, and copy and delete
//! properties, as
//! <https://extendscript.docsforadobe.dev/scripting-xmp/xmpscript-object-reference/#xmputils-object>
//! lists them. It is an object with functions, and no constructor.
//!
//! An argument that is not of the type the reference gives throws: no value is converted to text, a
//! number or an object, except the field value of `composeFieldSelector`, which can be of any type.
//! `null` is an optional argument left out. The reference gives no numbers for the options, so
//! [`OPTIONS`] has VectorCraft's own, each a bit of its own. A call that throws leaves the metadata
//! as it was.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use super::{
    Target, arg, change, classes_of, delete_node, flags, is_meta, item_index, meta_of, method, namespace, not_array, only, registry, shown, spend,
    spend_tree, string, target, xmp_error,
};
use crate::heap::ObjId;
use crate::interp::{Abrupt, ErrorType, HeldBytes, Interp, JsResult};
use crate::value::Value;
use crate::xmp::list::{Joint, QUOTES, is_separator, separate};
use crate::xmp::merge::{How, Merged, add_texts, deletes, is_blank, is_internal, merge, prune};
use crate::xmp::path::{MAX_STEPS, checked, local_name, parse_path, steps_bytes};
use crate::xmp::tree::{Data, Fault, Field, MAX_TREE_NODES, Tree};
use crate::xmp::{self, Form, Prop, Step, XmpError};

use super::nodes;

const APPEND_ALL_PROPERTIES: u32 = 0x1;
const APPEND_REPLACE_OLD_VALUES: u32 = 0x2;
const APPEND_DELETE_EMPTY_VALUES: u32 = 0x4;
const SEPARATE_ALLOW_COMMAS: u32 = 0x8;
const REMOVE_ALL_PROPERTIES: u32 = 0x10;
const REMOVE_INCLUDE_ALIASES: u32 = 0x20;

const APPEND: u32 = APPEND_ALL_PROPERTIES | APPEND_REPLACE_OLD_VALUES | APPEND_DELETE_EMPTY_VALUES;

/// The options of the functions, as `XMPConst` names them.
pub(super) const OPTIONS: [(&str, u32); 6] = [
    ("APPEND_ALL_PROPERTIES", APPEND_ALL_PROPERTIES),
    ("APPEND_REPLACE_OLD_VALUES", APPEND_REPLACE_OLD_VALUES),
    ("APPEND_DELETE_EMPTY_VALUES", APPEND_DELETE_EMPTY_VALUES),
    ("SEPARATE_ALLOW_COMMAS", SEPARATE_ALLOW_COMMAS),
    ("REMOVE_ALL_PROPERTIES", REMOVE_ALL_PROPERTIES),
    ("REMOVE_INCLUDE_ALIASES", REMOVE_INCLUDE_ALIASES),
];

/// The greatest item position a path is read with.
const MAX_PATH_INDEX: i64 = 999_999_999;

#[cfg(test)]
thread_local! {
    /// Tests: the properties copied, the texts composed or joined, and the items separated.
    pub(crate) static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_made(n: usize) {
    MADE.with(|made| made.set(made.get() + n));
}

#[cfg(not(test))]
fn count_made(_: usize) {}

// ---- arguments ----

/// Is an optional argument left out?
fn absent(v: &Value) -> bool {
    matches!(v, Value::Undefined | Value::Null)
}

/// The `XMPMeta` argument at `at`, called `name`.
fn meta_arg(i: &mut Interp, args: &[Value], at: usize, what: &str, name: &str) -> JsResult<ObjId> {
    match is_meta(i, &arg(args, at)) {
        Some(o) => Ok(o),
        None => Err(i.type_error(&format!("{what}: {name} is not an XMPMeta object"))),
    }
}

/// Refuses the first of the arguments at `names` that is not a string.
fn strings(i: &mut Interp, args: &[Value], names: &[(usize, &str)], what: &str) -> JsResult<()> {
    match names.iter().find(|(at, _)| !matches!(arg(args, *at), Value::String(_))) {
        Some((_, name)) => Err(i.type_error(&format!("{what}: {name} is not a string"))),
        None => Ok(()),
    }
}

/// The string argument at `at`, called `name`, whose bytes `held` holds.
fn text_arg(i: &mut Interp, held: &mut HeldBytes, args: &[Value], at: usize, what: &str, name: &str) -> JsResult<String> {
    let Value::String(s) = arg(args, at) else { return Err(i.type_error(&format!("{what}: {name} is not a string"))) };
    // A UTF-16 unit takes at most three bytes.
    let bytes = s.len().saturating_mul(3);
    spend(i, bytes)?;
    held.add(i, bytes)?;
    Ok(s.to_rust_string())
}

/// The options argument `v`, refused when it has a bit outside `allowed`.
fn options(i: &mut Interp, v: &Value, allowed: u32, what: &str) -> JsResult<u32> {
    if !matches!(v, Value::Undefined | Value::Null | Value::Number(_)) {
        return Err(i.type_error(&format!("{what}: options is not a number")));
    }
    let bits = flags(i, v, what)?;
    only(i, bits, allowed, what)?;
    Ok(bits)
}

fn how(options: u32) -> How {
    How { replace: options & APPEND_REPLACE_OLD_VALUES != 0, delete_empty: options & APPEND_DELETE_EMPTY_VALUES != 0 }
}

/// Is the property `t` names, or the one it is a part of, left as it is without `all`?
fn is_left(t: &Target, all: bool) -> bool {
    !all && is_internal(&t.ns, &t.name)
}

// ---- composing paths ----

/// The path the arguments 0 and 1 give, a namespace and a path in it called `name`, starting with
/// the prefix of the namespace. One more step can follow it.
fn path_arg(i: &mut Interp, held: &mut HeldBytes, args: &[Value], what: &str, name: &str) -> JsResult<String> {
    strings(i, args, &[(0, "schemaNS"), (1, name)], what)?;
    let ns = namespace(i, &arg(args, 0), what)?;
    let path = text_arg(i, held, args, 1, what, name)?;
    // A packet holds no property in the RDF or XML namespace.
    if ns == xmp::RDF || ns == xmp::XML {
        return Err(xmp_error(i, what, XmpError::BadName, &path));
    }
    let known = registry(i)?;
    let prefix = known.prefix_of(&ns).unwrap_or("").to_string();
    let (_, steps) = parse_path(&path, &ns, known).map_err(|e| xmp_error(i, what, e, &path))?;
    if steps.len() >= MAX_STEPS {
        return Err(i.throw(ErrorType::Range, &format!("{what}: {name} has the most steps a path can have")));
    }
    spend(i, steps_bytes(&steps))?;
    held.add(i, path.len().saturating_add(prefix.len()))?;
    let property = path.find(['/', '[']).and_then(|end| path.get(..end)).unwrap_or(&path);
    Ok(if property.contains(':') { path } else { format!("{prefix}:{path}") })
}

/// The name `prefix:name` the arguments at `at` give, a namespace and a name in it with the
/// parameter names `names`, of a structure field or, with `qualifier`, of a qualifier.
fn name_arg(i: &mut Interp, held: &mut HeldBytes, args: &[Value], at: usize, names: [&str; 2], qualifier: bool, what: &str) -> JsResult<String> {
    let [ns_name, local_name_of] = names;
    strings(i, args, &[(at, ns_name), (at + 1, local_name_of)], what)?;
    let ns = namespace(i, &arg(args, at), what)?;
    let name = text_arg(i, held, args, at + 1, what, local_name_of)?;
    let found = {
        let known = registry(i)?;
        let prefix = known.prefix_of(&ns).unwrap_or("").to_string();
        local_name(&name, &ns, known).and_then(|name| {
            let full = format!("{prefix}:{name}");
            checked(if qualifier { Step::Qual { ns, name } } else { Step::Field { ns, name } }).map(|_| full)
        })
    };
    let full = found.map_err(|e| xmp_error(i, what, e, &name))?;
    held.add(i, full.len())?;
    Ok(full)
}

/// The string of `parts` put together.
fn composed(i: &mut Interp, parts: &[&str]) -> JsResult<Value> {
    let len = parts.iter().fold(0usize, |len, part| len.saturating_add(part.len()));
    spend(i, len)?;
    i.reserve_heap(len)?;
    count_made(1);
    let path = parts.concat();
    string(i, &path)
}

fn compose_array_item_path(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.composeArrayItemPath";
    let mut held = HeldBytes::new(i);
    let path = path_arg(i, &mut held, args, what, "arrayName")?;
    let index = arg(args, 2);
    if !matches!(index, Value::Number(_)) {
        return Err(i.type_error(&format!("{what}: itemIndex is not a number")));
    }
    let index = match item_index(i, &index, what)? {
        -1 => "last()".to_string(),
        n if n <= MAX_PATH_INDEX => n.to_string(),
        n => return Err(super::out_of_range(i, what, n)),
    };
    composed(i, &[&path, "[", &index, "]"])
}

/// `text` in double quotes, in which a doubled quote stands for one.
fn in_quotes(i: &mut Interp, held: &mut HeldBytes, text: &str, what: &str) -> JsResult<String> {
    if !xmp::is_text(text) {
        return Err(xmp_error(i, what, XmpError::BadText, ""));
    }
    held.add(i, text.len().saturating_mul(2))?;
    Ok(text.replace('"', "\"\""))
}

fn compose_field_selector(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.composeFieldSelector";
    let mut held = HeldBytes::new(i);
    let path = path_arg(i, &mut held, args, what, "arrayName")?;
    let field = name_arg(i, &mut held, args, 2, ["fieldNS", "fieldName"], false, what)?;
    // The one argument of any type.
    let value = arg(args, 4);
    if absent(&value) {
        return Err(i.type_error(&format!("{what}: fieldValue is missing")));
    }
    let value = Value::String(i.to_str(&value)?);
    let value = text_arg(i, &mut held, &[value], 0, what, "fieldValue")?;
    let value = in_quotes(i, &mut held, &value, what)?;
    composed(i, &[&path, "[", &field, "=\"", &value, "\"]"])
}

/// Is `s` a language code as RFC 3066, section 2.1, writes one: parts of one to eight ASCII letters
/// and digits with a hyphen between two, the first of letters alone?
fn is_language(s: &str) -> bool {
    let part = |p: &str| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric());
    s.split('-').all(part) && !s.split('-').next().unwrap_or("").contains(|c: char| c.is_ascii_digit())
}

fn compose_language_selector(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.composeLanguageSelector";
    let mut held = HeldBytes::new(i);
    let path = path_arg(i, &mut held, args, what, "arrayName")?;
    let locale = text_arg(i, &mut held, args, 2, what, "locale")?;
    if !is_language(&locale) {
        let locale = shown(&locale);
        return Err(i.throw(ErrorType::Range, &format!("{what}: {locale} is not a language code")));
    }
    composed(i, &[&path, "[@xml:lang=\"", &locale, "\"]"])
}

fn compose_struct_field_path(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.composeStructFieldPath";
    let mut held = HeldBytes::new(i);
    let path = path_arg(i, &mut held, args, what, "structName")?;
    let field = name_arg(i, &mut held, args, 2, ["fieldNS", "fieldName"], false, what)?;
    composed(i, &[&path, "/", &field])
}

fn compose_qualifier_path(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.composeQualifierPath";
    let mut held = HeldBytes::new(i);
    let path = path_arg(i, &mut held, args, what, "propName")?;
    let qualifier = name_arg(i, &mut held, args, 2, ["qualNS", "qualName"], true, what)?;
    composed(i, &[&path, "/?", &qualifier])
}

// ---- joining and separating items ----

/// The items a text is made of.
#[derive(Clone, Copy)]
enum Source<'t> {
    /// The array of simple items at this place.
    Prop(usize),
    Node(&'t Tree),
}

/// What `f` gives for the texts of the items of `source`.
fn with_texts<T>(i: &Interp, o: ObjId, source: Source, f: impl FnOnce(&mut dyn Iterator<Item = &str>) -> T) -> JsResult<T> {
    Ok(match source {
        Source::Prop(at) => match &nodes::prop_at(i, o, at)?.value {
            xmp::Value::Array { items, .. } => f(&mut items.iter().map(|item| item.text.as_str())),
            _ => f(&mut std::iter::empty()),
        },
        Source::Node(node) => f(&mut node.items().unwrap_or_default().iter().filter_map(Tree::text)),
    })
}

/// Is an item of an array a simple value?
fn is_simple(item: &Tree) -> bool {
    matches!(item.data, Data::Simple { .. })
}

fn not_texts(i: &mut Interp, what: &str, t: &Target) -> Abrupt {
    let path = shown(&t.path);
    i.throw(ErrorType::Error, &format!("{what}: {path} has an item that is not a simple value"))
}

/// The separator and the quote arguments at `at` and `at + 1`.
fn joint_args(i: &mut Interp, held: &mut HeldBytes, args: &[Value], at: usize, commas: bool, what: &str) -> JsResult<(String, char)> {
    let separator = if absent(&arg(args, at)) { "; ".to_string() } else { text_arg(i, held, args, at, what, "separator")? };
    if !is_separator(&separator, commas) {
        let message = format!("{what}: separator is not one that separates items again");
        return Err(i.throw(ErrorType::Range, &message));
    }
    let quotes = if absent(&arg(args, at + 1)) { "\"".to_string() } else { text_arg(i, held, args, at + 1, what, "quotes")? };
    let mut chars = quotes.chars();
    match (chars.next().filter(|c| QUOTES.contains(c)), chars.next()) {
        (Some(quote), None) => Ok((separator, quote)),
        _ => Err(i.throw(ErrorType::Range, &format!("{what}: quotes is not one double or single quote"))),
    }
}

fn catenate_array_items(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.catenateArrayItems";
    let o = meta_arg(i, args, 0, what, "xmpObj")?;
    strings(i, args, &[(1, "schemaNS"), (2, "arrayName")], what)?;
    let t = target(i, o, args, 1, what)?;
    let commas = options(i, &arg(args, 5), SEPARATE_ALLOW_COMMAS, what)? != 0;
    let mut held = HeldBytes::new(i);
    let (separator, quote) = joint_args(i, &mut held, args, 3, commas, what)?;
    let plain = plain_array(i, o, &t)?;
    let node = if plain.is_some() { None } else { nodes::copy(i, o, &t, what)? };
    let source = match (plain, &node) {
        (Some(at), _) => {
            let bytes = nodes::prop_at(i, o, at)?.heap_bytes();
            spend(i, bytes.saturating_mul(4))?;
            Source::Prop(at)
        }
        (None, None) => return Ok(Value::str("")),
        (None, Some(node)) => {
            held.add(i, node.heap_bytes())?;
            match node.items() {
                Ok(items) if items.iter().all(is_simple) => Source::Node(node),
                Ok(_) => return Err(not_texts(i, what, &t)),
                Err(_) => return Err(not_array(i, what, &t.path)),
            }
        }
    };
    let joint = Joint { separator: &separator, quote, commas };
    let len = with_texts(i, o, source, |items| joint.len(items))?;
    spend(i, len.saturating_mul(4))?;
    held.add(i, len)?;
    count_made(1);
    let joined = with_texts(i, o, source, |items| joint.join(items, len))?;
    string(i, &joined)
}

/// The place of the property `t` names when it is an array of simple items, which has no limit on
/// their number and is not read by part.
fn plain_array(i: &Interp, o: ObjId, t: &Target) -> JsResult<Option<usize>> {
    let Some(at) = meta_of(i, o)?.find(&t.ns, &t.name).filter(|_| t.steps.is_empty()) else { return Ok(None) };
    Ok(matches!(nodes::prop_at(i, o, at)?.value, xmp::Value::Array { .. }).then_some(at))
}

/// Gives the array of simple items at `at` the texts of `items`, which take `bytes` bytes, or with
/// `replace` false adds those it lacks.
fn add_plain(i: &mut Interp, o: ObjId, at: usize, items: Vec<Tree>, replace: bool, bytes: usize) -> JsResult<()> {
    let room = nodes::prop_at(i, o, at)?.heap_bytes().saturating_add(bytes).saturating_mul(2);
    spend(i, room)?;
    // An index of the texts is held beside the new items.
    i.reserve_heap(room)?;
    let lacking: Vec<bool> = match &nodes::prop_at(i, o, at)?.value {
        xmp::Value::Array { items: old, .. } if !replace => {
            let mut held: HashSet<&str> = old.iter().map(|item| item.text.as_str()).collect();
            items.iter().map(|item| item.text().is_some_and(|text| held.insert(text))).collect()
        }
        _ => vec![true; items.len()],
    };
    let new: Vec<xmp::Item> = items.iter().zip(lacking).filter(|(_, lacking)| *lacking).filter_map(|(item, _)| item.to_item()).collect();
    if new.is_empty() && !replace {
        return Ok(());
    }
    change(i, o, bytes, |m, _| {
        if let Some(xmp::Value::Array { items, .. }) = m.props.get_mut(at).map(|p| &mut p.value) {
            if replace {
                *items = new;
            } else {
                items.extend(new);
            }
        }
    })
}

fn separate_array_items(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.separateArrayItems";
    let o = meta_arg(i, args, 0, what, "xmpObj")?;
    strings(i, args, &[(1, "schemaNS"), (2, "arrayName")], what)?;
    let t = target(i, o, args, 1, what)?;
    let options = options(i, &arg(args, 3), APPEND | SEPARATE_ALLOW_COMMAS, what)?;
    let (how, commas) = (how(options), options & SEPARATE_ALLOW_COMMAS != 0);
    let mut held = HeldBytes::new(i);
    let joined = text_arg(i, &mut held, args, 4, what, "concatString")?;
    if !xmp::is_text(&joined) {
        return Err(xmp_error(i, what, XmpError::BadText, ""));
    }
    if is_left(&t, options & APPEND_ALL_PROPERTIES != 0) {
        return Ok(Value::Undefined);
    }
    // The text is read once to count its items and once for their texts.
    spend(i, joined.len().saturating_mul(8))?;
    // The empty items count too, also when they are dropped.
    let count = separate(&joined, commas).count();
    if count >= MAX_TREE_NODES {
        return Err(xmp_error(i, what, XmpError::TooLarge, ""));
    }
    let bytes = count.saturating_mul(std::mem::size_of::<Field>()).saturating_add(joined.len());
    held.add(i, bytes)?;
    count_made(count);
    let pieces = separate(&joined, commas).filter(|p| !(how.delete_empty && p.raw.is_empty()));
    let items: Vec<Tree> = pieces.map(|p| Tree::leaf(p.text(), false)).collect();
    let plain = plain_array(i, o, &t)?;
    let there = match plain {
        Some(at) => {
            let bytes = nodes::prop_at(i, o, at)?.heap_bytes();
            spend(i, bytes)?;
            let empty = matches!(&nodes::prop_at(i, o, at)?.value, xmp::Value::Array { items, .. } if items.is_empty());
            Some((true, !empty && super::is_alt_text(i, o, at)?))
        }
        None => nodes::read(i, o, &t, what, |node| {
            let items = node.items()?;
            Ok((items.iter().all(is_simple), node.is_alt_text() && !items.is_empty()))
        })?,
    };
    match there {
        Some((false, _)) => return Err(not_texts(i, what, &t)),
        Some((_, true)) => {
            let path = shown(&t.path);
            return Err(i.throw(ErrorType::Error, &format!("{what}: {path} is a language alternative array")));
        }
        _ => {}
    }
    if items.is_empty() {
        if how.delete_empty {
            return delete_node(i, o, &t, what);
        }
        if !how.replace || there.is_none() {
            return Ok(Value::Undefined);
        }
    }
    if let Some(at) = plain {
        add_plain(i, o, at, items, how.replace, bytes)?;
        return Ok(Value::Undefined);
    }
    let room = |tree: &Tree| bytes.saturating_add(tree.heap_bytes()).saturating_mul(2);
    nodes::edit_within(i, o, &t, what, true, room, |tree, fresh| {
        let (node, made) = tree.make(&t.steps)?;
        let new = made || fresh;
        if new {
            node.data = Data::Array { form: Form::Bag, items: Vec::new() };
        }
        let Data::Array { items: old, .. } = &mut node.data else { return Err(Fault::NotArray) };
        if !how.replace {
            return Ok(add_texts(old, items) || new);
        }
        let changed = new || *old != items;
        *old = items;
        Ok(changed)
    })?;
    Ok(Value::Undefined)
}

// ---- copying properties ----

/// The changes to the properties of an `XMPMeta`, made together once none of them throws.
#[derive(Default)]
struct Edits {
    /// The new property at a place, or `None` to delete the one there.
    at: BTreeMap<usize, Option<Prop>>,
    added: Vec<Prop>,
}

impl Edits {
    fn put(&mut self, at: Option<usize>, prop: Prop) {
        match at {
            Some(at) => drop(self.at.insert(at, Some(prop))),
            None => self.added.push(prop),
        }
    }

    fn make(self, i: &mut Interp, o: ObjId) -> JsResult<()> {
        if self.at.is_empty() && self.added.is_empty() {
            return Ok(());
        }
        let grow = self.at.values().flatten().chain(&self.added).fold(0usize, |sum, p| sum.saturating_add(p.heap_bytes()));
        change(i, o, grow, |m, _| {
            let mut gone = Vec::new();
            for (at, new) in self.at {
                match (new, m.props.get_mut(at)) {
                    (Some(new), Some(old)) => *old = new,
                    _ => gone.push(at),
                }
            }
            let (mut gone, mut at) = (gone.into_iter().peekable(), 0);
            m.props.retain(|_| {
                let keep = gone.next_if_eq(&at).is_none();
                at += 1;
                keep
            });
            m.props.extend(self.added);
        })
    }
}

/// The property `name` in `ns` with the value `tree`, whose bytes `held` holds.
fn prop_of(i: &mut Interp, held: &mut HeldBytes, tree: &Tree, ns: Rc<str>, name: String, what: &str) -> JsResult<Prop> {
    let bytes = tree.heap_bytes();
    spend_tree(i, bytes)?;
    // The value made from the tree is held beside it.
    i.reserve_heap(bytes.saturating_add(tree.value_room()))?;
    let value = tree.to_value(&ns, &name, registry(i)?).map_err(|e| xmp_error(i, what, e, &name))?;
    let prop = Prop { ns, name, value };
    held.add(i, prop.heap_bytes())?;
    Ok(prop)
}

/// A property to copy and where to.
struct Copying {
    from: ObjId,
    at: usize,
    to: ObjId,
    old: Option<usize>,
    /// The namespace and name the copy has.
    ns: Rc<str>,
    name: String,
}

/// How the value of a property is copied.
enum Plan {
    Keep,
    Delete,
    /// The value is copied as it is.
    Whole,
    /// The value is read by part.
    Parts,
}

fn plan(new: &xmp::Value, old: Option<&xmp::Value>, how: How) -> Plan {
    let merged = old.is_some() && !how.replace;
    let blank = match new {
        xmp::Value::Simple { text, .. } => text.is_empty(),
        // An empty item of an array that is merged deletes only its language.
        xmp::Value::Array { items, .. } => items.is_empty() || (!merged && items.iter().all(|item| item.text.is_empty())),
        // Reading its parts tells.
        xmp::Value::Other { .. } => false,
    };
    let simple = |v: &xmp::Value| matches!(v, xmp::Value::Simple { .. });
    match old {
        _ if how.delete_empty && blank => Plan::Delete,
        Some(old) if merged => {
            if simple(new) || (simple(old) && !how.delete_empty) {
                Plan::Keep
            } else {
                Plan::Parts
            }
        }
        _ if !how.delete_empty || simple(new) => Plan::Whole,
        _ => Plan::Parts,
    }
}

/// Adds what copying the property `c` names makes to `edits`, whose bytes `held` holds.
fn copy_prop(i: &mut Interp, held: &mut HeldBytes, edits: &mut Edits, c: Copying, how: How, what: &str) -> JsResult<()> {
    let bytes = nodes::prop_at(i, c.from, c.at)?.heap_bytes();
    spend(i, bytes)?;
    let mut plan = {
        let old = match c.old {
            Some(at) => Some(&nodes::prop_at(i, c.to, at)?.value),
            None => None,
        };
        plan(&nodes::prop_at(i, c.from, c.at)?.value, old, how)
    };
    let mut read = None;
    // The trees are given up when the property is made.
    let mut trees = HeldBytes::new(i);
    if matches!(plan, Plan::Parts) {
        match nodes::tree_within(i, c.from, c.at, &[], what)?.filter(|tree| !matches!(tree.data, Data::Kept { .. })) {
            // A value that is not read by part is copied whole or not at all.
            None => plan = if c.old.is_none() || how.replace { Plan::Whole } else { Plan::Keep },
            Some(tree) => {
                spend_tree(i, tree.heap_bytes())?;
                trees.add(i, tree.heap_bytes())?;
                if deletes(&tree, how) || (c.old.is_none() && how.delete_empty && is_blank(&tree)) {
                    plan = Plan::Delete;
                } else {
                    read = Some(tree);
                }
            }
        }
    }
    match plan {
        Plan::Keep => {}
        Plan::Delete => {
            if let Some(at) = c.old {
                edits.at.insert(at, None);
            }
        }
        Plan::Whole => {
            held.add(i, bytes.saturating_add(c.ns.len() + c.name.len()))?;
            count_made(1);
            let value = nodes::prop_at(i, c.from, c.at)?.value.clone();
            edits.put(c.old, Prop { ns: c.ns, name: c.name, value });
        }
        Plan::Parts => {
            let Some(mut new) = read else { return Ok(()) };
            let tree = match c.old.filter(|_| !how.replace) {
                None => {
                    prune(&mut new);
                    new
                }
                Some(at) => {
                    let Some(mut old) = nodes::tree_within(i, c.to, at, &[], what)? else { return Ok(()) };
                    trees.add(i, old.heap_bytes())?;
                    spend_tree(i, old.heap_bytes())?;
                    // Merging holds the names or the languages of both beside them, or their items in
                    // the order they are compared in.
                    let both = old.heap_bytes().saturating_add(new.heap_bytes());
                    i.reserve_heap(both.saturating_mul(2))?;
                    match merge(&mut old, new, how) {
                        Merged::Changed => old,
                        Merged::Same => return Ok(()),
                        Merged::Gone => {
                            edits.at.insert(at, None);
                            return Ok(());
                        }
                    }
                }
            };
            count_made(1);
            let prop = prop_of(i, held, &tree, c.ns, c.name, what)?;
            edits.put(c.old, prop);
        }
    }
    Ok(())
}

/// The bytes an index of the names of the properties of `o` holds.
fn index_bytes(i: &Interp, o: ObjId) -> JsResult<usize> {
    Ok(meta_of(i, o)?.props.iter().map(|p| 256 + p.name.len() + p.ns.len()).sum())
}

fn append_properties(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.appendProperties";
    let from = meta_arg(i, args, 0, what, "source")?;
    let to = meta_arg(i, args, 1, what, "dest")?;
    let options = options(i, &arg(args, 2), APPEND, what)?;
    let all = options & APPEND_ALL_PROPERTIES != 0;
    let names = index_bytes(i, from)?.saturating_add(index_bytes(i, to)?);
    spend(i, names.saturating_mul(2))?;
    let mut held = HeldBytes::new(i);
    held.add(i, names)?;
    let pairs: Vec<(usize, Option<usize>)> = {
        let (source, dest) = (meta_of(i, from)?, meta_of(i, to)?);
        let places: HashMap<(&str, &str), usize> = dest.props.iter().enumerate().map(|(at, p)| ((&*p.ns, p.name.as_str()), at)).collect();
        let copied = source.props.iter().enumerate().filter(|(_, p)| all || !is_internal(&p.ns, &p.name));
        copied.map(|(at, p)| (at, places.get(&(&*p.ns, p.name.as_str())).copied())).collect()
    };
    let mut edits = Edits::default();
    for (at, old) in pairs {
        i.use_fuel()?;
        let (ns, name) = {
            let p = nodes::prop_at(i, from, at)?;
            (Rc::clone(&p.ns), p.name.clone())
        };
        copy_prop(i, &mut held, &mut edits, Copying { from, at, to, old, ns, name }, how(options), what)?;
    }
    // The change counts the new properties.
    drop(held);
    edits.make(i, to)?;
    Ok(Value::Undefined)
}

/// The arguments that name the destination of `duplicateSubtree`: `destNS`, and `destRoot` or, when
/// it is left out, the source root as a path in that namespace.
fn dest_args(i: &mut Interp, args: &[Value], source: &Target, what: &str) -> JsResult<[Value; 2]> {
    strings(i, args, &[(4, "destNS")], what)?;
    let (ns, root) = (arg(args, 4), arg(args, 5));
    if !absent(&root) {
        strings(i, args, &[(5, "destRoot")], what)?;
        return Ok([ns, root]);
    }
    let path = &source.path;
    let property = path.find(['/', '[']).and_then(|end| path.get(..end)).unwrap_or(path);
    let local = property.find(':').map_or(0, |colon| colon + 1);
    Ok([ns, string(i, path.get(local..).unwrap_or(path))?])
}

fn duplicate_subtree(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.duplicateSubtree";
    let from = meta_arg(i, args, 0, what, "source")?;
    let to = meta_arg(i, args, 1, what, "dest")?;
    strings(i, args, &[(2, "sourceNS"), (3, "sourceRoot")], what)?;
    let s = target(i, from, args, 2, what)?;
    let dest = dest_args(i, args, &s, what)?;
    let d = target(i, to, &dest, 0, what)?;
    let options = options(i, &arg(args, 6), APPEND, what)?;
    let how = how(options);
    let Some(at) = meta_of(i, from)?.find(&s.ns, &s.name) else { return Err(nodes::faulted(i, what, &s.path, Fault::Missing)) };
    if is_left(&s, options & APPEND_ALL_PROPERTIES != 0) {
        let missing = nodes::is_missing(i, from, at, &s, what)?;
        return if missing { Err(nodes::faulted(i, what, &s.path, Fault::Missing)) } else { Ok(Value::Undefined) };
    }
    // The XML of a value kept as XML has the name of its property.
    let same_name = s.ns == d.ns && s.name == d.name;
    let movable = same_name || !matches!(nodes::prop_at(i, from, at)?.value, xmp::Value::Other { .. });
    if s.steps.is_empty() && d.steps.is_empty() && movable {
        let old = meta_of(i, to)?.find(&d.ns, &d.name);
        let mut held = HeldBytes::new(i);
        let mut edits = Edits::default();
        let copying = Copying { from, at, to, old, ns: d.ns.as_str().into(), name: d.name.clone() };
        copy_prop(i, &mut held, &mut edits, copying, how, what)?;
        drop(held);
        edits.make(i, to)?;
        return Ok(Value::Undefined);
    }
    let Some(mut new) = nodes::copy(i, from, &s, what)? else { return Err(nodes::faulted(i, what, &s.path, Fault::Missing)) };
    let bytes = new.heap_bytes();
    spend_tree(i, bytes)?;
    let mut held = HeldBytes::new(i);
    held.add(i, bytes)?;
    if how.delete_empty && is_blank(&new) {
        // Nothing is made for a value with only empty ones.
        let old = meta_of(i, to)?.find(&d.ns, &d.name);
        let Some(old) = old.filter(|_| !deletes(&new, how)) else { return delete_node(i, to, &d, what) };
        // A value that is not read by part stays as it is.
        if !matches!(nodes::exists(i, to, &d, what)?, Value::Bool(true)) || nodes::tree_within(i, to, old, &[], what)?.is_none() {
            return Ok(Value::Undefined);
        }
    }
    count_made(1);
    let mut gone = false;
    let room = |tree: &Tree| bytes.saturating_add(tree.heap_bytes()).saturating_mul(2);
    nodes::edit_within(i, to, &d, what, true, room, |tree, fresh| {
        let array = d.steps.split_last().and_then(|(_, array)| tree.find(array).ok().flatten());
        let in_languages = array.is_some_and(Tree::is_alt_text);
        let (node, made) = tree.make(&d.steps)?;
        // The item of a language alternative stays in its language.
        if let Some(lang) = node.quals.iter().find(|q| in_languages && q.is_lang()) {
            new.quals.retain(|q| !q.is_lang());
            new.quals.insert(0, lang.clone());
        }
        if made || fresh {
            if how.delete_empty {
                prune(&mut new);
            }
            *node = new;
            return Ok(true);
        }
        let merged = merge(node, new, how);
        gone = merged == Merged::Gone;
        Ok(merged == Merged::Changed)
    })?;
    if gone { delete_node(i, to, &d, what) } else { Ok(Value::Undefined) }
}

// ---- removing properties ----

/// The places of the properties of `o` that `removeProperties` deletes for the aliases of `ns`, each
/// with the step to the item an alias stands for, or `None` for the whole property.
fn aliased(i: &Interp, o: ObjId, ns: &str, all: bool) -> JsResult<BTreeMap<usize, Option<Step>>> {
    let c = classes_of(i)?;
    let aliases = &c.aliases;
    let props = &meta_of(i, o)?.props;
    let places: HashMap<(&str, &str), usize> = props.iter().enumerate().map(|(at, p)| ((&*p.ns, p.name.as_str()), at)).collect();
    // A property with the name of an alias comes before the alias.
    let in_use = aliases.iter().filter(|(alias_ns, name, _)| *alias_ns == ns && !places.contains_key(&(ns, *name)));
    let actual = in_use.filter(|(_, _, a)| all || !is_internal(&a.ns, &a.name));
    Ok(actual.filter_map(|(_, _, a)| Some((*places.get(&(a.ns.as_str(), a.name.as_str()))?, a.form.step()))).collect())
}

/// Adds the deletion of the item at `step` of the property at `at` of `o` to `edits`. A property
/// with no such item is left as it is.
fn remove_item(i: &mut Interp, held: &mut HeldBytes, edits: &mut Edits, (o, at): (ObjId, usize), step: Step, what: &str) -> JsResult<()> {
    let p = nodes::prop_at(i, o, at)?;
    let (ns, name, bytes) = (Rc::clone(&p.ns), p.name.clone(), p.heap_bytes());
    let place = match (&p.value, &step) {
        (xmp::Value::Simple { .. }, _) => return Ok(()),
        // An array of simple items has no limit on their number and is not read by part.
        (xmp::Value::Array { items, .. }, Step::Lang(lang)) => items.iter().position(|item| super::same_lang(item.lang.as_deref(), lang)),
        (xmp::Value::Array { items, .. }, _) => (!items.is_empty()).then_some(0),
        (xmp::Value::Other { .. }, _) => {
            let mut tree = nodes::tree_at(i, o, at, std::slice::from_ref(&step), what)?;
            if let Ok(true) = tree.remove(&[step]) {
                let prop = prop_of(i, held, &tree, ns, name, what)?;
                edits.put(Some(at), prop);
            }
            return Ok(());
        }
    };
    let Some(place) = place else { return Ok(()) };
    spend(i, bytes)?;
    held.add(i, bytes)?;
    let mut value = nodes::prop_at(i, o, at)?.value.clone();
    if let xmp::Value::Array { items, .. } = &mut value {
        items.remove(place);
    }
    edits.put(Some(at), Prop { ns, name, value });
    Ok(())
}

fn remove_properties(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPUtils.removeProperties";
    let o = meta_arg(i, args, 0, what, "xmpObj")?;
    let (ns, name) = (arg(args, 1), arg(args, 2));
    let options = options(i, &arg(args, 3), REMOVE_ALL_PROPERTIES | REMOVE_INCLUDE_ALIASES, what)?;
    let all = options & REMOVE_ALL_PROPERTIES != 0;
    if !absent(&name) {
        strings(i, args, &[(2, "propName")], what)?;
        if absent(&ns) {
            return Err(i.throw(ErrorType::Error, &format!("{what}: a property name needs a namespace")));
        }
        strings(i, args, &[(1, "schemaNS")], what)?;
        let t = target(i, o, args, 1, what)?;
        return if is_left(&t, all) { Ok(Value::Undefined) } else { delete_node(i, o, &t, what) };
    }
    let ns = if absent(&ns) {
        None
    } else {
        strings(i, args, &[(1, "schemaNS")], what)?;
        Some(namespace(i, &ns, what)?)
    };
    let aliases = classes_of(i)?.aliases.bytes();
    let names = index_bytes(i, o)?.saturating_add(aliases);
    spend(i, names.saturating_mul(2))?;
    let mut held = HeldBytes::new(i);
    held.add(i, names)?;
    let mut edits = Edits::default();
    for (at, p) in meta_of(i, o)?.props.iter().enumerate() {
        if ns.as_deref().is_none_or(|ns| *p.ns == *ns) && (all || !is_internal(&p.ns, &p.name)) {
            edits.at.insert(at, None);
        }
    }
    if let Some(ns) = ns.as_deref().filter(|_| options & REMOVE_INCLUDE_ALIASES != 0) {
        for (at, step) in aliased(i, o, ns, all)? {
            match step {
                // The property itself is deleted.
                _ if edits.at.contains_key(&at) => {}
                None => drop(edits.at.insert(at, None)),
                Some(step) => remove_item(i, &mut held, &mut edits, (o, at), step, what)?,
            }
        }
    }
    drop(held);
    edits.make(i, o)?;
    Ok(Value::Undefined)
}

pub(super) fn members(i: &mut Interp, utils: ObjId) -> JsResult<()> {
    method(i, utils, "appendProperties", append_properties, 3)?;
    method(i, utils, "catenateArrayItems", catenate_array_items, 6)?;
    method(i, utils, "composeArrayItemPath", compose_array_item_path, 3)?;
    method(i, utils, "composeFieldSelector", compose_field_selector, 5)?;
    method(i, utils, "composeLanguageSelector", compose_language_selector, 3)?;
    method(i, utils, "composeStructFieldPath", compose_struct_field_path, 4)?;
    method(i, utils, "composeQualifierPath", compose_qualifier_path, 4)?;
    method(i, utils, "duplicateSubtree", duplicate_subtree, 7)?;
    method(i, utils, "removeProperties", remove_properties, 4)?;
    method(i, utils, "separateArrayItems", separate_array_items, 5)
}
