//! Include Variable Data: the document's text variables, its data sets and the object each text
//! variable is bound to, written as a `variableSets` element in the layout Load Variable Library
//! reads (`variableSets` › `variableSet` › `variables` of `variable` elements, and
//! `sampleDataSets` of `sampleDataSet` elements). A variable's bound object is named by its
//! element's id in a `docRef` attribute, `docRef="id('…')"`.

use std::collections::HashSet;

use vectorcraft_doc::{DataValue, Document, Node, NodeId, NodeKind, VariableKind};

use super::output::{valid_xml_value, xml_attr_escape, xml_ncname, xml_text};
use super::{Writer, xml_escape};

/// The namespace of a variable library's elements.
const NS_VARIABLES: &str = "http://ns.adobe.com/Variables/1.0/"; // brand-ok: the namespace variable libraries use

/// The default namespace inside `sampleDataSets`, which the elements holding values are in.
const NS_CUSTOM: &str = "http://ns.adobe.com/GenericCustomNamespace/1.0/"; // brand-ok: the namespace variable libraries use

/// The `category` of a text variable.
const NS_FLOWS: &str = "http://ns.adobe.com/Flows/1.0/"; // brand-ok: the namespace variable libraries use

/// The most variable data a file holds: the largest variable library Load Variable Library reads.
const MAX_VARIABLE_DATA: usize = 8 << 20;

/// The most variables a variable library Load Variable Library reads declares.
const MAX_VARIABLES: usize = 256;

/// The most data sets a variable library Load Variable Library reads holds.
const MAX_DATASETS: usize = 1_000;

/// The most XML nodes (elements and text) a variable library Load Variable Library reads holds.
const MAX_NODES: usize = 2_000_000;

/// The text variables of `doc` that a variable library can hold: those whose names can name an
/// element, the first [`MAX_VARIABLES`] of them.
fn written_variables(doc: &Document) -> Vec<&str> {
    nameable_variables(doc).take(MAX_VARIABLES).collect()
}

/// The text variables of `doc` whose names can name an element.
fn nameable_variables(doc: &Document) -> impl Iterator<Item = &str> {
    doc.variables.variables.iter().filter(|v| v.kind == VariableKind::Text && xml_ncname(&v.name)).map(|v| v.name.as_str())
}

/// The type that the text variables of a document are written bound to.
#[derive(Default)]
pub(super) struct BoundType<'a> {
    /// The type object each text variable names, by the variable's name.
    objects: Vec<(&'a str, NodeId)>,
    /// A variable without one is bound to type that its effects draw more than once.
    repeated: bool,
    /// A variable without one is bound to type that its effects turn into paths.
    outlined: bool,
}

/// What baking its effects makes of a type object.
enum Baked {
    /// One type object, with this id.
    Type(NodeId),
    /// More than one type object.
    Repeated,
    /// Art without type.
    Outlined,
}

/// What the object `id` of `source`, a type object there, is in `doc`, which is `source` with its
/// effects baked. An effect that moves or copies the type, that adds crop marks or that reshapes the
/// type's frame makes it a group with the type's id, and the type in it has another one. `None` for
/// other objects and for one that `doc` doesn't hold.
fn baked_type(source: &Document, doc: &Document, id: NodeId) -> Option<Baked> {
    source.node(id).filter(|n| is_type(n))?;
    let mut found = None;
    if repeats_type(doc.node(id)?, &mut found) {
        return Some(Baked::Repeated);
    }
    Some(found.map_or(Baked::Outlined, Baked::Type))
}

fn is_type(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
}

/// Whether `n` is or holds a type object after the one `found`, which the first one becomes.
fn repeats_type(n: &Node, found: &mut Option<NodeId>) -> bool {
    if is_type(n) {
        return found.replace(n.id).is_some();
    }
    n.children().into_iter().flatten().any(|c| repeats_type(c, found))
}

/// The type each text variable of `source` that a library can hold names in `doc`, `source` with its
/// effects baked: the first of its bound objects (by object id) that is one type object there
/// ([`baked_type`]) and that no variable before it names.
fn bound_type<'a>(source: &Document, doc: &'a Document) -> BoundType<'a> {
    let mut taken = HashSet::new();
    let mut out = BoundType::default();
    for name in written_variables(doc) {
        let (mut repeated, mut outlined) = (false, false);
        let object = doc.variables.objects_of(name).into_iter().find_map(|id| match baked_type(source, doc, id)? {
            Baked::Type(id) => taken.insert(id).then_some(id),
            Baked::Repeated => {
                repeated = true;
                None
            }
            Baked::Outlined => {
                outlined = true;
                None
            }
        });
        if let Some(id) = object {
            out.objects.push((name, id));
        } else {
            out.repeated |= repeated;
            out.outlined |= outlined;
        }
    }
    out
}

impl Writer<'_> {
    /// With Include Variable Data, give each object a text variable names an id when its name gave
    /// it none (an unnamed object, or Minimal object ids). Called after the named objects' ids are
    /// taken. `source` is the document before its effects were baked.
    pub(super) fn assign_bound_ids(&mut self, source: &Document) {
        if !self.opts.variable_data {
            return;
        }
        let bound = bound_type(source, self.doc);
        for &(name, id) in &bound.objects {
            if !self.names.contains_key(&id) {
                let cand = self.unique_id(&super::sanitize_id(name));
                self.names.insert(id, cand);
            }
            self.bound.insert(id, Bound::Pending);
        }
        self.bound_type = bound;
    }

    /// Note that the object `id` was written with the element id `element`, when a variable names
    /// it (the first element written for it).
    pub(super) fn note_bound(&mut self, id: NodeId, element: &str) {
        if let Some(slot) = self.bound.get_mut(&id)
            && *slot == Bound::Pending
        {
            *slot = Bound::Written(element.to_string());
        }
    }

    /// Note that `element`, the text of an element written for the object `id`, was taken out of the file again:
    /// a variable that names the object by the id of that element has no object there.
    pub(super) fn unbind(&mut self, id: NodeId, element: &str) {
        if let Some(slot) = self.bound.get_mut(&id)
            && matches!(slot, Bound::Written(written) if element.contains(&format!(" id=\"{}\"", xml_escape(written))))
        {
            *slot = Bound::Pending;
        }
    }

    /// Note that the type object `id` was written as outlines, which open as art rather than type.
    pub(super) fn note_outlined(&mut self, id: NodeId) {
        if let Some(slot) = self.bound.get_mut(&id) {
            *slot = Bound::Outlined;
        }
    }

    /// The `variableSets` element, indented one level, or nothing when the option is off or the
    /// document has no text variable a library can hold. Variables of other kinds, names that
    /// can't name an element, and data sets whose names are blank, have white space at either end,
    /// hold characters XML can't hold or repeat a name are left out, each kind with a warning. A
    /// variable whose object this file doesn't hold, or holds as outlines or as several type objects,
    /// is written without a `docRef` (the last two with a warning), since a `docRef` names one object.
    /// Characters XML can't hold are left out of the values, with a warning. Variable data larger
    /// than Load Variable Library reads ([`MAX_VARIABLE_DATA`]) is left out with a warning.
    pub(super) fn variable_sets(&mut self) -> String {
        let doc = self.doc;
        let vars = &doc.variables;
        if !self.opts.variable_data || vars.variables.is_empty() {
            return String::new();
        }
        if vars.variables.iter().any(|v| v.kind != VariableKind::Text) {
            self.warn("Variables that aren't text variables were left out of the SVG's variable data");
        }
        if vars.variables.iter().any(|v| v.kind == VariableKind::Text && !xml_ncname(&v.name)) {
            self.warn("Text variables whose names can't name an XML element were left out of the SVG's variable data");
        }
        let names = written_variables(doc);
        if names.is_empty() {
            return String::new();
        }
        if nameable_variables(doc).nth(MAX_VARIABLES).is_some() {
            self.warn("Text variables past the first 256, which Load Variable Library reads, were left out of the SVG's variable data");
        }
        // XML names can't be written as character references.
        self.non_latin1_names |= names.iter().any(|n| n.chars().any(|c| u32::from(c) > 0xff));
        let bound = std::mem::take(&mut self.bound_type);
        let slots: Vec<Option<&Bound>> =
            names.iter().map(|name| bound.objects.iter().find(|(n, _)| n == name).and_then(|(_, id)| self.bound.get(id))).collect();
        let outlined = bound.outlined || slots.contains(&Some(&Bound::Outlined));
        let refs: Vec<Option<String>> = slots
            .into_iter()
            .map(|s| match s {
                Some(Bound::Written(e)) => Some(e.clone()),
                _ => None,
            })
            .collect();
        if outlined {
            self.warn("Type written as outlines opens as art: its text variables were written unbound in the SVG's variable data");
        }
        if bound.repeated {
            self.warn(
                "Type that its effects draw more than once is written as several objects: its text variables were written unbound in the SVG's variable data",
            );
        }
        let mut seen = HashSet::new();
        let mut datasets: Vec<_> = vars
            .datasets
            .iter()
            .filter(|ds| !ds.name.is_empty() && ds.name.trim() == ds.name && valid_xml_value(&ds.name) && seen.insert(ds.name.as_str()))
            .collect();
        if datasets.len() < vars.datasets.len() {
            self.warn(
                "Data sets whose names are blank, start or end with white space, hold characters XML can't hold or repeat a name were left out of the SVG's variable data",
            );
        }
        if datasets.len() > MAX_DATASETS {
            datasets.truncate(MAX_DATASETS);
            self.warn("Data sets past the first 1,000, which Load Variable Library reads, were left out of the SVG's variable data");
        }
        let values = || datasets.iter().flat_map(|ds| names.iter().filter_map(|n| ds.values.get(*n)));
        if values().any(|v| matches!(v, DataValue::Text(t) if !valid_xml_value(t))) {
            self.warn("Characters XML can't hold were left out of data set values in the SVG's variable data");
        }
        let nl = if self.opts.minify { "" } else { "\n" };
        let mut out = String::new();
        // The XML nodes the reader makes: each start tag an element, the white space before each
        // line a text node unless minified, and each paragraph's text another.
        let mut nodes = 0usize;
        let mut line = |depth: usize, s: &str| {
            nodes += usize::from(!s.starts_with("</")) + usize::from(!self.opts.minify) + usize::from(s.starts_with("<p>") && s != "<p></p>");
            out.push_str(&self.indent(depth));
            out.push_str(s);
            out.push_str(nl);
        };
        line(1, &format!("<variableSets xmlns=\"{NS_VARIABLES}\">"));
        line(2, "<variableSet varSetName=\"binding1\" locked=\"none\">");
        line(3, "<variables>");
        for (name, element) in names.iter().zip(&refs) {
            let doc_ref = element.as_ref().map_or_else(String::new, |e| format!(" docRef=\"id('{}')\"", xml_attr_escape(e)));
            line(4, &format!("<variable varName=\"{name}\" trait=\"textcontent\" category=\"{NS_FLOWS}\"{doc_ref}></variable>"));
        }
        line(3, "</variables>");
        line(3, &format!("<v:sampleDataSets xmlns:v=\"{NS_VARIABLES}\" xmlns=\"{NS_CUSTOM}\">"));
        for ds in datasets {
            line(4, &format!("<v:sampleDataSet dataSetName=\"{}\">", xml_attr_escape(&ds.name)));
            for name in &names {
                let Some(DataValue::Text(t)) = ds.values.get(*name) else { continue };
                line(5, &format!("<{name}>"));
                // One paragraph per line; a carriage return as a reference, which reads back as itself.
                for para in t.split('\n') {
                    line(6, &format!("<p>{}</p>", xml_text(para).replace('\r', "&#13;")));
                }
                line(5, &format!("</{name}>"));
            }
            line(4, "</v:sampleDataSet>");
        }
        line(3, "</v:sampleDataSets>");
        line(2, "</variableSet>");
        line(1, "</variableSets>");
        // Measured as written: a Latin-1 file holds other characters as references.
        let mut written = std::borrow::Cow::Borrowed(out.as_str());
        if self.opts.encoding == crate::Encoding::Latin1 {
            super::latin1_refs(written.to_mut());
        }
        if written.len() > MAX_VARIABLE_DATA {
            self.warn("The variable data is larger than 8 MiB, which Load Variable Library reads, and was left out of the SVG");
            return String::new();
        }
        if nodes > MAX_NODES {
            self.warn("The variable data holds more than 2,000,000 XML nodes, which Load Variable Library reads, and was left out of the SVG");
            return String::new();
        }
        out
    }
}

/// What an object a text variable names became in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Bound {
    /// Not written yet.
    Pending,
    /// Written as an element with this id.
    Written(String),
    /// Written as outlines, which open as art.
    Outlined,
}
