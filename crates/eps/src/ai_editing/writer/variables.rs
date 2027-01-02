//! The variable library: the document's variables, data sets and the objects bound to them, as XML
//! nodes of the `/Document` dictionary (see [`crate::ai_editing`] for the form).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use vectorcraft_doc::graph::{MAX_GRAPH_CSV, drop_blank_data, parse_csv, value_csv};
use vectorcraft_doc::{DataValue, Document, Node, NodeId, NodeKind, TextKind, VariableKind};

use super::Writer;
use crate::ps;

pub(in crate::ai_editing) const BINDINGS: &str = "variable bindings to type written as outlines, to graphs written as their art, and to linked images written as other objects are left out of the editing data for other apps";
pub(in crate::ai_editing) const VALUES: &str = "graph values without rows or series, values that don't fit their variable, linked files that aren't absolute paths or that would read back as other paths, and values of variables whose names have a colon are left out of the editing data for other apps";
pub(in crate::ai_editing) const ACTIVE: &str =
    "the data set shown is left out of the editing data for other apps when it isn't one of the data sets written";

pub(in crate::ai_editing) const LIMITS: &str = "variables and data sets whose names are empty, repeated, longer than 255 characters or start or end with white space, variables past 256, data sets past 1,000, bindings past 100,000, bindings to objects whose XML ids are longer than 255 characters, values past 200,000 text lines and values in all, names and values past 8,388,608 bytes in all, and graph values of more than 10,000 rows, 256 series or 262,144 bytes, or past 300,000 XML nodes or 8,388,608 bytes in all, are left out of the editing data for other apps";

/// The most bytes of a string literal on one line; a longer string is written across lines.
const LITERAL: usize = 64;
/// The reader's caps on a variable library: the variables, bindings and data sets it keeps, the
/// characters of a name and of an object's XML id, and the bytes of the names (a binding's variable name and
/// object id) and values it keeps.
const MAX_VARIABLES: usize = 256;
const MAX_BINDINGS: usize = 100_000;
const MAX_DATASETS: usize = 1_000;
const MAX_ID: usize = 255;
const MAX_BYTES: usize = 8 << 20;
/// The most XML nodes the data sets' values are written with: a value's element, and a text value's
/// `p` element and text for each line.
const MAX_VALUE_NODES: usize = 200_000;
/// The most XML nodes the graph values are written with, attributes included, which leaves room for
/// one with as many cells as [`MAX_GRAPH_CSV`] bytes hold.
const MAX_GRAPH_NODES: usize = 300_000;

/// The bytes of names and values written so far, as the reader counts them, the XML nodes of the
/// values, and whether anything was left out past the caps. Graph values are counted apart, so that
/// they take no room from names and other values.
#[derive(Default)]
struct Budget {
    bytes: usize,
    nodes: usize,
    graph_bytes: usize,
    graph_nodes: usize,
    past: bool,
}

impl Budget {
    /// Whether `len` more bytes fit in [`MAX_BYTES`] (they are then counted).
    fn keep(&mut self, len: usize) -> bool {
        self.keep_value(len, 0)
    }

    /// Whether a value of `len` bytes written with `nodes` XML nodes fits in [`MAX_BYTES`] and
    /// [`MAX_VALUE_NODES`] (it is then counted).
    fn keep_value(&mut self, len: usize, nodes: usize) -> bool {
        let fits = self.bytes.saturating_add(len) <= MAX_BYTES && self.nodes.saturating_add(nodes) <= MAX_VALUE_NODES;
        if fits {
            self.bytes += len;
            self.nodes += nodes;
        }
        fits
    }

    /// [`Self::keep_value`] for a graph value, whose nodes are capped at [`MAX_GRAPH_NODES`].
    fn keep_graph(&mut self, len: usize, nodes: usize) -> bool {
        let fits = self.graph_bytes.saturating_add(len) <= MAX_BYTES && self.graph_nodes.saturating_add(nodes) <= MAX_GRAPH_NODES;
        if fits {
            self.graph_bytes += len;
            self.graph_nodes += nodes;
        }
        fits
    }
}

/// The value of an XML node's entry, with the type it is written with.
#[derive(Clone, Copy)]
enum Value<'a> {
    /// A `/String`.
    Str(&'a str),
    /// A `/UnicodeString`.
    Unicode(&'a str),
    /// A `/Bool`.
    Bool(bool),
    /// An object's XML id, `/XMLUIDREF`.
    Uid(&'a str),
}

/// `s` as string literals on `%_` lines, at most [`LITERAL`] bytes each, the first line's `%_`
/// included and the last line left open for what follows it.
fn literals(s: &str) -> String {
    let mut parts = vec![];
    let mut start = 0;
    for (at, c) in s.char_indices() {
        if at + c.len_utf8() - start > LITERAL {
            parts.push(&s[start..at]);
            start = at;
        }
    }
    parts.push(&s[start..]);
    parts.iter().map(|p| format!("%_{}", ps::bytes(p.as_bytes()))).collect::<Vec<_>>().join("\n")
}

/// `v` written before an entry's key, from the start of its line.
fn value(v: Value) -> String {
    match v {
        Value::Str(s) => format!("{} /String", literals(s)),
        Value::Unicode(s) => format!("{} /UnicodeString", literals(s)),
        Value::Bool(b) => format!("%_{} /Bool", u8::from(b)),
        Value::Uid(id) => format!("%_/XMLUIDREF : {} ;", ps::bytes(id.as_bytes())),
    }
}

/// An XML node (`/XMLNode`) up to the `;` that closes it: its name, its value, its type `kind` (1 an
/// element, 2 an attribute, 3 text, 9 the document), its children (an array, each closed as an item)
/// and its attribute nodes (a dictionary, each under its name).
fn node(kind: u8, name: &str, v: Value, attributes: &[(&str, Value)], children: &[String]) -> String {
    let mut s = format!(
        "%_/XMLNode :\n{} (xmlnode-nodename) ,\n{} (xmlnode-nodevalue) ,\n%_{kind} /Int (xmlnode-nodetype) ,\n%_/Array :\n",
        value(Value::Str(name)),
        value(v)
    );
    for c in children {
        s.push_str(c);
        s.push_str("%_; ,\n");
    }
    s.push_str("%_; (xmlnode-children) ,\n%_/Dictionary :\n");
    for (k, v) in attributes {
        s.push_str(&node(2, k, *v, &[], &[]));
        let _ = writeln!(s, "%_; {} ,", ps::bytes(k.as_bytes()));
    }
    s.push_str("%_; (xmlnode-attributes) ,\n");
    s
}

/// An element `name` with `attributes` and `children`, up to the `;` that closes it.
fn element(name: &str, attributes: &[(&str, Value)], children: &[String]) -> String {
    node(1, name, Value::Str(""), attributes, children)
}

/// A text node (`#text`) holding `v`, up to the `;` that closes it.
fn text(v: Value) -> String {
    node(3, "#text", v, &[], &[])
}

/// Whether the label `l` is a finite number, so not a word such as `NaN` or `Infinity`.
fn is_number(l: &str) -> bool {
    l.trim().parse::<f64>().is_ok_and(f64::is_finite)
}

/// A `value` element of a graph's `data` element.
struct Cell {
    /// Whether it is a row's name: `key="name"`.
    name: bool,
    /// Whether it is marked as text: `type="string"`.
    string: bool,
    text: String,
}

impl Cell {
    /// The series name `l`, marked as text unless it is blank or a number.
    fn series(l: &str) -> Self {
        Self { name: false, string: !l.is_empty() && !is_number(l), text: l.to_string() }
    }

    /// The name of a row: its category `l`, marked as text unless it is a number (a blank one too), or
    /// blank and not marked when the graph has no categories.
    fn category(l: Option<&str>) -> Self {
        Self { name: true, string: l.is_some_and(|l| !is_number(l)), text: l.unwrap_or_default().to_string() }
    }

    /// A number, or a blank.
    fn number(v: Option<f64>) -> Self {
        Self { name: false, string: false, text: v.map(|v| v.to_string()).unwrap_or_default() }
    }

    /// The XML nodes it is written with: the element, its attributes and its text.
    fn nodes(&self) -> usize {
        1 + usize::from(self.name) + usize::from(self.string) + usize::from(!self.text.is_empty())
    }

    fn element(&self) -> String {
        let mut attributes = vec![];
        if self.name {
            attributes.push(("key", Value::Str("name")));
        }
        if self.string {
            attributes.push(("type", Value::Str("string")));
        }
        let words = if self.text.is_empty() { vec![] } else { vec![text(Value::Unicode(&self.text))] };
        element("value", &attributes, &words)
    }
}

/// A graph value as a variable library holds it: the `data` element of Save Variable Library's XML,
/// with its number of columns (`numDataColumns`), a `propertyRow` of a blank corner cell and the
/// series names when the graph has any, and `values` of a `row` per category, its name in a first
/// `value` and then its numbers. The rows are as long as the longest one, and shorter than the
/// `propertyRow` when there are more series names than numbers, so that no blank series is added.
struct GraphTable {
    series: Vec<String>,
    categories: Vec<String>,
    rows: Vec<Vec<Option<f64>>>,
    /// The cells of the longest row.
    width: usize,
    /// The bytes of the value the reader makes of it.
    len: usize,
}

impl GraphTable {
    /// The graph value `csv`, or `None` when it is past what a graph value holds ([`value_csv`]).
    fn read(csv: &str) -> Option<Self> {
        if csv.len() > MAX_GRAPH_CSV {
            return None;
        }
        let (mut series, mut categories, mut rows) = parse_csv(csv);
        drop_blank_data(&mut series, &mut categories, &mut rows);
        let len = value_csv(series.clone(), categories.clone(), rows.clone())?.len();
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        Some(Self { series, categories, rows, width, len })
    }

    /// Whether it has neither rows nor series, which reads back as no value.
    fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.series.is_empty()
    }

    /// The cells of the `propertyRow`: none when the graph has no series names.
    fn header(&self) -> Vec<Cell> {
        if self.series.is_empty() {
            return vec![];
        }
        std::iter::once(Cell::number(None)).chain(self.series.iter().map(|s| Cell::series(s))).collect()
    }

    /// The cells of row `i`, whose numbers are `row`.
    fn row(&self, i: usize, row: &[Option<f64>]) -> Vec<Cell> {
        let category = (!self.categories.is_empty()).then(|| self.categories.get(i).map(String::as_str).unwrap_or_default());
        let numbers = (0..self.width).map(|s| Cell::number(row.get(s).copied().flatten()));
        std::iter::once(Cell::category(category)).chain(numbers).collect()
    }

    /// The XML nodes the value is written with: the variable's element, `data` and its attribute,
    /// the `propertyRow` and its attribute, `values`, the rows and the cells.
    fn nodes(&self) -> usize {
        let cells = |cells: Vec<Cell>| cells.iter().map(Cell::nodes).sum::<usize>();
        let header = if self.series.is_empty() { 0 } else { 2 + cells(self.header()) };
        4 + header + self.rows.iter().enumerate().map(|(i, r)| 1 + cells(self.row(i, r))).sum::<usize>()
    }

    fn element(&self) -> String {
        let cells = |cells: Vec<Cell>| cells.iter().map(Cell::element).collect::<Vec<_>>();
        let mut parts = vec![];
        if !self.series.is_empty() {
            parts.push(element("propertyRow", &[("key", Value::Str("name"))], &cells(self.header())));
        }
        let rows: Vec<String> = self.rows.iter().enumerate().map(|(i, r)| element("row", &[], &cells(self.row(i, r)))).collect();
        parts.push(element("values", &[], &rows));
        let columns = (self.width.max(self.series.len()) + usize::from(!self.categories.is_empty())).to_string();
        element("data", &[("numDataColumns", Value::Str(&columns))], &parts)
    }
}

/// A linked file's path as a data set holds it: a path from the root (`/…`) as a `file://` URL
/// (`file:///` and the path, with `%`, `#`, `?`, white space, control characters and bytes outside ASCII
/// escaped as `%XX`), another absolute path (a drive's, or a network path) as it is. `None` for a
/// path that isn't absolute, for the root alone (`/`), for a path from the root whose first part
/// starts like a drive (`/C:…`, which the reader reads as the drive's path), and for one written as
/// it is with white space at either end.
fn file_value(path: &str) -> Option<String> {
    // A drive's path from its root (`C:\…`, `C:/…`); `C:name` is relative to the drive's folder.
    let drive = matches!(path.as_bytes(), [l, b':', b'\\' | b'/', ..] if l.is_ascii_alphabetic());
    if path.starts_with('/') && !path.starts_with("//") {
        let rest = &path.as_bytes()[1..];
        if rest.is_empty() || matches!(rest, [l, b':', ..] if l.is_ascii_alphabetic()) {
            return None;
        }
        let mut url = String::from("file:///");
        for &b in path.as_bytes() {
            if matches!(b, b'%' | b'#' | b'?') || !(0x21..=0x7e).contains(&b) {
                let _ = write!(url, "%{b:02X}");
            } else {
                url.push(char::from(b));
            }
        }
        return Some(url);
    }
    // The reader takes white space off both ends of a path written as it is.
    let trimmed = path.trim_matches([' ', '\t', '\n', '\r']) == path;
    (trimmed && path.len() > 1 && (path.starts_with('/') || path.starts_with("\\\\") || drive)).then(|| path.to_string())
}

/// Whether the reader reads `name` as a variable's or a data set's name as it is: not empty, at most
/// [`MAX_ID`] characters, and without white space at either end.
fn readable_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && name.chars().count() <= MAX_ID
}

/// The type, images and graphs that `baked`, the baked `source`, holds in a group that has their id:
/// each one's id there with its id in `source`. The group is the one that Crop Marks make
/// ([`vectorcraft_effects::crop_marks_art`]) or, for type, the one of its copies that Transform effects
/// make ([`vectorcraft_effects::bake_document`]) or of its frame or path and its characters
/// ([`vectorcraft_effects::separate_type_path`]); one may be inside another. Only objects bound to
/// variables are among them, and no type of a thread, whose copy alone would take the text of the whole
/// thread.
pub(in crate::ai_editing) fn marked_objects(source: &Document, baked: &Document) -> HashMap<NodeId, NodeId> {
    let bindings = &source.variables.bindings;
    let mut out = HashMap::new();
    if bindings.is_empty() {
        return out;
    }
    // The frames of the threads that have more than one, as [`Document::story_of`] finds them.
    let frame = |id: &NodeId| matches!(source.node(*id).map(|n| &n.kind), Some(NodeKind::Text(t)) if !matches!(t.kind, TextKind::Point));
    let threads = source.text_threads.iter().filter(|thread| thread.iter().filter(|id| frame(id)).count() > 1);
    let threaded: HashSet<NodeId> = threads.flatten().copied().filter(frame).collect();
    let mut marked: HashMap<NodeId, &Node> = HashMap::new();
    source.walk(|n| {
        let grouped = match &n.kind {
            NodeKind::Text(_) => !threaded.contains(&n.id),
            _ => vectorcraft_effects::has_outer_crop_marks(n),
        };
        if grouped && bindings.contains_key(&n.id) {
            marked.insert(n.id, n);
        }
    });
    if marked.is_empty() {
        return out;
    }
    baked.walk(|group| {
        let Some(n) = marked.get(&group.id) else { return };
        if matches!(n.kind, NodeKind::Text(_)) {
            // All the type in the group is made of `n`.
            for c in group.children().into_iter().flatten() {
                c.walk(&mut |t| {
                    if matches!(t.kind, NodeKind::Text(_)) {
                        out.insert(t.id, n.id);
                    }
                });
            }
            return;
        }
        // The object comes first in its group, before the marks.
        let Some(object) = group.children().and_then(|c| c.first()) else { return };
        let same = match (&n.kind, &object.kind) {
            (NodeKind::Image(_), NodeKind::Image(_)) => true,
            _ => n.extras().graph.is_some() && group.extras().graph.is_none() && object.extras().graph.is_some(),
        };
        if same {
            out.insert(object.id, n.id);
        }
    });
    out
}

impl Writer<'_> {
    /// The id the document's variables are bound to object `n` by: `n`'s own, or the one the group
    /// that its effects make has ([`Self::marked`]).
    pub(super) fn bound_id(&self, n: &Node) -> NodeId {
        self.marked.get(&n.id).copied().unwrap_or(n.id)
    }

    /// Is `n` an object of the document being written, or written in place of one ([`Self::widened`]),
    /// and not a copy?
    pub(super) fn of_document(&self, n: &Node) -> bool {
        let written_for = self.widened.get(&std::ptr::from_ref(n)).copied().unwrap_or(std::ptr::from_ref(n));
        self.doc.node(n.id).is_some_and(|d| std::ptr::eq(d, written_for))
    }

    /// The variables layer or object `n` is bound to that its XML id is written for: visibility
    /// variables, image variables when `n` was written as a placed file (`placed`, see
    /// [`Self::placed`]; `n` may be what an image's effects made of it, [`Self::styled`]), text
    /// variables when `n` was written as type (`typed`, see [`Self::typed`]), and graph
    /// variables when `n` was written as a graph (`graphed`, see [`Self::graphed`]). Only layers and
    /// objects of the document's own tree are bound, not copies of them (symbol art, live objects'
    /// art, opacity masks' art, pattern tiles), and the widened pieces of a bent image written in
    /// place of them ([`Self::warp_pieces`]). In a live envelope's contents only type directly in
    /// them is, to text variables (not type in a group inside them): the reader binds them to the
    /// type it makes the envelope's contents of again.
    /// An object with Crop Marks is written in a group with its marks: the group has its visibility
    /// variables, and the object in it the others ([`Self::bound_id`]). So is type in a group of its
    /// copies, each of which has the text variables, unless one of them is written as outlines
    /// ([`Self::note_outlined_copy`]). An object written with an art style, and a group's members with
    /// it, are bound on the `%_` lines that hold it ([`Self::own_level`]), not in its drawn look. An
    /// object at the top level is written as a copy in a layer of its own: the layer has its
    /// visibility variables, and the copy the others ([`Self::layered`]).
    /// The bindings left out are reported by [`Self::variable_library`].
    pub(super) fn bound_variables(&self, n: &Node, placed: bool, typed: bool, graphed: bool) -> Vec<String> {
        let doc = self.doc;
        let id = self.bound_id(n);
        let in_group = id != n.id;
        let Some(names) = doc.variables.bindings.get(&id) else { return vec![] };
        // An object written as it was before baking, with an art style, has members that baking may
        // have taken out of `doc` (a Pathfinder effect's).
        let styled = self.own_level == Some((self.hidden, self.nest));
        // Type with an art style is on `%_` lines of its own, one level deeper than the contents it is in.
        let hidden = if styled && matches!(n.kind, NodeKind::Text(_)) { self.hidden.saturating_sub(1) } else { self.hidden };
        let contents = self.contents_level.filter(|contents| contents.level == (hidden, self.nest));
        let in_contents = contents.is_some();
        let in_doc = self.of_document(n);
        let layered = !in_doc && !self.in_look && self.layered == Some(n.id);
        let own = (in_contents || (self.nest == 0 && self.hidden == 0)) && (in_doc || layered);
        if self.in_look || !(own || styled) {
            return vec![];
        }
        let image = |n: &Node| matches!(n.kind, NodeKind::Image(_));
        let was_image = image(n) || self.styled.get(&n.id).is_some_and(|orig| image(orig));
        let fits = |name: &&String| match doc.variables.variable(name).map(|v| v.kind) {
            Some(VariableKind::Visibility) => !in_contents && !in_group && !layered,
            Some(VariableKind::Image) => !in_contents && placed && was_image,
            Some(VariableKind::Text) => typed && matches!(n.kind, NodeKind::Text(_)) && contents.is_none_or(|contents| contents.member == n.id),
            Some(VariableKind::Graph) => !in_contents && graphed,
            Some(VariableKind::Unknown) | None => false,
        };
        names.iter().filter(fits).cloned().collect()
    }

    /// The graph bound by `id` ([`Self::bound_id`]) is written as its art after all: its bindings to
    /// graph variables aren't written ([`Self::bound_variables`]).
    pub(super) fn unbind_graph(&mut self, id: NodeId) {
        let vars = &self.doc.variables;
        for (_, _, names) in self.bound.iter_mut().filter(|(n, _, _)| *n == id) {
            names.retain(|name| vars.variable(name).is_none_or(|v| v.kind != VariableKind::Graph));
        }
    }

    /// Note in [`Self::bound`], as an entry without names, that `n`, type in a group made of type bound
    /// to text variables ([`marked_objects`]), was written as its outlines (`typed` is false, see
    /// [`Self::typed`]).
    pub(super) fn note_outlined_copy(&mut self, n: &Node, typed: bool) {
        if typed || self.in_look || !self.marked.contains_key(&n.id) || !matches!(n.kind, NodeKind::Text(_)) {
            return;
        }
        // Only what would have been bound as type.
        if !self.bound_variables(n, false, true, false).is_empty() {
            self.bound.push((self.bound_id(n), String::new(), vec![]));
        }
    }

    /// Take the text variables from type with a copy written as outlines ([`Self::note_outlined_copy`]):
    /// a data set would change its other copies only.
    fn unbind_partly_outlined(&mut self) {
        let outlined: HashSet<NodeId> = self.bound.iter().filter(|(_, _, names)| names.is_empty()).map(|(id, _, _)| *id).collect();
        let vars = &self.doc.variables;
        for (_, _, names) in self.bound.iter_mut().filter(|(id, _, _)| outlined.contains(id)) {
            names.retain(|name| vars.variable(name).is_none_or(|v| v.kind != VariableKind::Text));
        }
    }

    /// The `#document` entry of the `/Document` dictionary's `/Recorded` part that holds the
    /// variable library, on `%_` lines: nothing when the document has no variables or data sets.
    pub(in crate::ai_editing) fn variable_library(&mut self) -> String {
        let doc = self.doc;
        let vars = &doc.variables;
        if vars.variables.is_empty() && vars.datasets.is_empty() && !vars.locked {
            return String::new();
        }
        self.unbind_partly_outlined();
        // Bindings not written: to type written as outlines, to graphs written as their art, and to
        // objects not written as themselves. Bindings to objects no longer in the document have
        // nothing to write.
        let pairs: HashSet<(NodeId, &str)> = self.bound.iter().flat_map(|(n, _, names)| names.iter().map(|name| (*n, name.as_str()))).collect();
        let written = |id: &NodeId, name: &String| pairs.contains(&(*id, name.as_str()));
        let kind = |name: &str| vars.variable(name).map(|v| v.kind);
        let missing = vars.bindings.iter().any(|(id, names)| {
            self.in_document(*id) && names.iter().any(|name| kind(name).is_some_and(|k| k != VariableKind::Unknown) && !written(id, name))
        });
        if missing {
            self.warn(BINDINGS);
        }
        // What the reader keeps: names it doesn't read, and names, bindings and values past its
        // caps, are left out.
        let mut budget = Budget::default();
        let mut kept: Vec<&vectorcraft_doc::Variable> = vec![];
        for v in &vars.variables {
            let new = readable_name(&v.name) && !kept.iter().any(|k| k.name == v.name);
            if new && kept.len() < MAX_VARIABLES && budget.keep(v.name.len()) {
                kept.push(v);
            } else {
                budget.past = true;
            }
        }
        let mut declared = vec![];
        let mut bindings = 0usize;
        for v in &kept {
            let mut attributes = vec![];
            let kind = match v.kind {
                VariableKind::Text => Some(("textcontent", "&ns_flows;")),
                VariableKind::Visibility => Some(("visibility", "&ns_vars;")),
                VariableKind::Image => Some(("fileref", "&ns_vars;")),
                VariableKind::Graph => Some(("graphdata", "&ns_vars;")),
                VariableKind::Unknown => None,
            };
            if let Some((t, category)) = kind {
                attributes.push(("trait", Value::Str(t)));
                attributes.push(("category", Value::Str(category)));
            }
            attributes.push(("varName", Value::Unicode(&v.name)));
            // A variable bound to several objects is declared once for each.
            let objects: Vec<(NodeId, &str)> =
                self.bound.iter().filter(|(_, _, names)| names.contains(&v.name)).map(|(n, id, _)| (*n, id.as_str())).collect();
            let mut written = 0;
            // The copies of one object ([`Self::bound_id`]), written one after another, are all bound or
            // none is.
            for copies in objects.chunk_by(|a, b| a.0 == b.0) {
                let readable = copies.iter().all(|(_, id)| id.chars().count() <= MAX_ID);
                let bytes = copies.iter().fold(0usize, |sum, (_, id)| sum.saturating_add(v.name.len()).saturating_add(id.len()));
                if !readable || bindings.saturating_add(copies.len()) > MAX_BINDINGS || !budget.keep(bytes) {
                    budget.past = true;
                    continue;
                }
                bindings += copies.len();
                written += copies.len();
                for &(_, id) in copies {
                    let mut with = attributes.clone();
                    with.push(("docRef", Value::Uid(id)));
                    declared.push(element("variable", &with, &[]));
                }
            }
            if written == 0 {
                declared.push(element("variable", &attributes, &[]));
            }
        }
        let mut left_out = false;
        let mut rows = vec![];
        let mut row_names: Vec<&str> = vec![];
        for ds in &vars.datasets {
            let new = readable_name(&ds.name) && !row_names.contains(&ds.name.as_str());
            if !new || rows.len() >= MAX_DATASETS || !budget.keep(ds.name.len()) {
                budget.past = true;
                continue;
            }
            let mut values = vec![];
            for (name, v) in &ds.values {
                let Some(kind) = kept.iter().find(|k| &k.name == name).map(|k| k.kind) else {
                    // A value of a variable left out, or of none.
                    left_out |= vars.variable(name).is_none();
                    continue;
                };
                if let (DataValue::Graph(csv), VariableKind::Graph, false) = (v, kind, name.contains(':')) {
                    match GraphTable::read(csv) {
                        Some(graph) if graph.is_empty() => left_out = true,
                        Some(graph) if budget.keep_graph(graph.len, graph.nodes()) => values.push(element(name, &[], &[graph.element()])),
                        _ => budget.past = true,
                    }
                    continue;
                }
                // The value's bytes as the reader counts them, and the nodes it is written with.
                let (len, nodes) = match (v, kind) {
                    _ if name.contains(':') => {
                        left_out = true;
                        continue;
                    }
                    (DataValue::Text(t), VariableKind::Text) => {
                        let lines = t.bytes().filter(|b| *b == b'\n').count() + 1;
                        (t.len(), 1 + 2 * lines)
                    }
                    (DataValue::Visible(_), VariableKind::Visibility) => (1, 2),
                    (DataValue::Image(path), VariableKind::Image) if file_value(path).is_some() => (path.len(), 2),
                    _ => {
                        left_out = true;
                        continue;
                    }
                };
                if !budget.keep_value(len, nodes) {
                    budget.past = true;
                    continue;
                }
                let children = match v {
                    DataValue::Text(t) => t
                        .split('\n')
                        .map(|line| {
                            let words = if line.is_empty() { vec![] } else { vec![text(Value::Unicode(line))] };
                            element("p", &[], &words)
                        })
                        .collect(),
                    DataValue::Visible(show) => vec![text(Value::Bool(*show))],
                    DataValue::Image(path) => file_value(path).map(|f| vec![text(Value::Unicode(&f))]).unwrap_or_default(),
                    DataValue::Graph(_) => vec![],
                };
                values.push(element(name, &[], &children));
            }
            rows.push(element("v:sampleDataSet", &[("dataSetName", Value::Unicode(&ds.name))], &values));
            row_names.push(&ds.name);
        }
        if left_out {
            self.warn(VALUES);
        }
        if budget.past {
            self.warn(LIMITS);
        }
        let mut attributes = vec![];
        // The data set shown, when a data set of that exact name is written.
        if let Some(active) = &vars.active_dataset {
            if row_names.contains(&active.as_str()) {
                attributes.push(("i:activeDataSet", Value::Unicode(active)));
            } else {
                self.warn(ACTIVE);
            }
        }
        attributes.push(("xmlns", Value::Str("&ns_custom;")));
        attributes.push(("xmlns:v", Value::Str("&ns_vars;")));
        let data_sets = element("v:sampleDataSets", &attributes, &rows);
        let locked = if vars.locked { "variableAndTypes" } else { "none" };
        let set = element(
            "variableSet",
            &[("locked", Value::Str(locked)), ("varSetName", Value::Str("binding1"))],
            &[element("variables", &[], &declared), data_sets],
        );
        let sets = element("variableSets", &[("xmlns", Value::Str("&ns_vars;"))], &[set]);
        let document = node(9, "#document", Value::Str(""), &[], &[element("metadata", &[], &[sets])]);
        format!("{document}%_; (#document) ,\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_from_the_root_are_file_urls() {
        assert_eq!(file_value("/Users/a b/100%.png").as_deref(), Some("file:////Users/a%20b/100%25.png"));
        assert_eq!(file_value("/tmp/é.png").as_deref(), Some("file:////tmp/%C3%A9.png"));
        assert_eq!(file_value("C:\\Art\\pic.png").as_deref(), Some("C:\\Art\\pic.png"));
        assert_eq!(file_value("\\\\server\\share\\pic.png").as_deref(), Some("\\\\server\\share\\pic.png"));
        assert_eq!(file_value("//server/share/pic.png").as_deref(), Some("//server/share/pic.png"));
        assert_eq!(file_value("/a/#1?.png").as_deref(), Some("file:////a/%231%3F.png"));
        assert_eq!(file_value("pic.png"), None);
        assert_eq!(file_value("C:pic.png"), None);
        assert_eq!(file_value("C:\\Art\\pic.png "), None);
        assert_eq!(file_value("/tmp/pic.png ").as_deref(), Some("file:////tmp/pic.png%20"));
    }

    #[test]
    fn paths_the_reader_reads_as_other_paths_are_left_out() {
        assert_eq!(file_value("/"), None);
        assert_eq!(file_value("/a:b/x.png"), None);
        assert_eq!(file_value("/C:/x.png"), None);
        assert_eq!(file_value("/1:b/x.png").as_deref(), Some("file:////1:b/x.png"));
        assert_eq!(file_value("/ab:c/x.png").as_deref(), Some("file:////ab:c/x.png"));
    }

    /// Labels are marked as text unless they are finite numbers; a blank series name isn't marked, and
    /// neither is the name of a row in a graph without categories.
    #[test]
    fn labels_that_arent_numbers_are_marked_as_text() {
        for (label, series, category) in
            [("North", true, true), ("NaN", true, true), ("Infinity", true, true), (" 2025 ", false, false), ("", false, true)]
        {
            assert_eq!((Cell::series(label).string, Cell::category(Some(label)).string), (series, category), "{label}");
        }
        assert!(!Cell::category(None).string);
    }

    /// A graph value's count is the XML nodes it is written with, with its variable's element.
    #[test]
    fn a_graph_values_nodes_are_counted() {
        for csv in [",Sales,2025\nNorth,1,\n\"\",2,3\n", ",\n1\n2\n", ",A,B\n", ",A,B\nNorth,1\nSouth,\n"] {
            let graph = GraphTable::read(csv).unwrap();
            assert_eq!(graph.nodes(), 1 + graph.element().matches("%_/XMLNode :").count(), "{csv}");
        }
    }

    /// Graph values are counted apart from names and other values, up to caps of their own. A value of
    /// 10,000 rows of 13 numbers, 260,014 bytes, fits.
    #[test]
    fn graph_values_have_caps_of_their_own() {
        let full = GraphTable::read(&format!("{}\n{}", ",".repeat(13), "1,1,1,1,1,1,1,1,1,1,1,1,1\n".repeat(10_000))).unwrap();
        assert_eq!((full.len, full.nodes()), (260_014, 290_004));
        let mut budget = Budget::default();
        assert!(budget.keep_graph(full.len, full.nodes()));
        assert!(!budget.keep_graph(1, MAX_GRAPH_NODES - 290_004 + 1));
        assert!(budget.keep_graph(1, MAX_GRAPH_NODES - 290_004));
        let mut budget = Budget::default();
        assert!(budget.keep_graph(MAX_BYTES, 1));
        assert!(!budget.keep_graph(1, 1));
        assert!(budget.keep_value(MAX_BYTES, MAX_VALUE_NODES));
        assert!(!budget.keep_value(1, 0));
    }

    #[test]
    fn long_strings_are_written_across_lines() {
        // 140 bytes: two lines of 64 bytes and one of 12.
        let s = "é".repeat(70);
        let lines = literals(&s);
        assert_eq!(lines.lines().count(), 3);
        assert!(lines.lines().all(|l| l.starts_with("%_(")));
    }
}
