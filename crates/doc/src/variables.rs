//! Variables (data merge): named values bound to objects, with datasets that apply
//! them all at once. One template document produces many variants (badges, price
//! lists, localized copies) by selecting a dataset instead of editing each object.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::graph::csv_gives;
use super::{Document, LockedArtboards, Node, NodeId, NodeKind, TextKind};

/// What a variable drives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VariableKind {
    /// A type object's characters.
    #[default]
    Text,
    /// Whether bound objects show.
    Visibility,
    /// The file path of a linked image or a placed document (another file is shown; the object's
    /// bounds stay).
    Image,
    /// A graph object's data (CSV of categories and series, as Graph Data uses).
    Graph,
    /// A variable a file declares without a kind (or with one VectorCraft doesn't know): it drives
    /// nothing, no value fits it, and nothing can be bound to it.
    Unknown,
}

impl Node {
    /// Whether an image variable can drive this object: an image, or a placed document.
    pub fn takes_image_variable(&self) -> bool {
        matches!(self.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_))
    }
}

impl VariableKind {
    /// Parse the `kind` of `variable.define`: `text`, `visibility` (`visible` is accepted
    /// as the same thing, as the panel and the docs call it both), `image` or `graph`. A variable
    /// of [`Self::Unknown`] kind is never defined this way.
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "text" => Some(Self::Text),
            "visibility" | "visible" => Some(Self::Visibility),
            "image" => Some(Self::Image),
            "graph" => Some(Self::Graph),
            _ => None,
        }
    }

    /// The kind's own name, as `variable.define` takes it and `variable.list` reports it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Visibility => "visibility",
            Self::Image => "image",
            Self::Graph => "graph",
            Self::Unknown => "unknown",
        }
    }
}

/// One named variable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub kind: VariableKind,
}

/// One value a dataset gives a variable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataValue {
    Text(String),
    Visible(bool),
    /// Path of the file the objects of an image variable should show, absolute or relative to the document's folder.
    Image(String),
    /// CSV of a graph's categories and series (same shape as Graph Data / `graph.setData`).
    Graph(String),
}

impl DataValue {
    /// Whether this value fits the variable's kind (a dataset may carry values for
    /// variables of either kind; each binding takes what fits it).
    pub fn fits(&self, kind: VariableKind) -> bool {
        matches!(
            (self, kind),
            (Self::Text(_), VariableKind::Text)
                | (Self::Visible(_), VariableKind::Visibility)
                | (Self::Image(_), VariableKind::Image)
                | (Self::Graph(_), VariableKind::Graph)
        )
    }

    /// Whether `held`, what the art holds as [`Document::captured_values`] read it, is what applying this value gives. A
    /// graph value is compared by the data a graph keeps of it ([`csv_gives`]).
    fn is_held_as(&self, held: &Self) -> bool {
        self == held || matches!((self, held), (Self::Graph(csv), Self::Graph(held)) if csv_gives(csv, held))
    }
}

/// One named row of values, applied with `dataset.select`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DataSet {
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, DataValue>,
}

impl DataSet {
    /// Whether the art, as [`Document::captured_values`] read it, still holds what this row
    /// says. A value the art can't report (its object is gone, or is locked or in a locked layer
    /// or group and the variable isn't a visibility variable) isn't drift: the row keeps it, and
    /// applying it again would skip it too.
    pub fn matches(&self, current: &BTreeMap<String, DataValue>) -> bool {
        self.values.iter().all(|(k, v)| current.get(k).is_none_or(|c| v.is_held_as(c)))
    }
}

/// The variable state of a document: definitions, datasets, bindings
/// (object id → the variables bound to it) and which dataset is active.
///
/// An object may be driven by several variables, so a binding is a set. `variable.bind` and Make
/// Text Dynamic refuse a second text variable on one type object, but a document saved before
/// they did may hold two: `dataset.select` applies the text values in the order the variables
/// are defined, so the last one wins, and `applied` counts both. Of two visibility variables on
/// one object, the last one defined wins too.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Variables {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasets: Vec<DataSet>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<NodeId, BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_dataset: Option<String>,
    /// Lock Variables: while set, variables can't be defined, deleted or renamed. Objects can
    /// still be bound to them and unbound, and datasets still change and apply, except that an
    /// import whose header would define a variable is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl Variables {
    /// The variable `name`, if the document defines it.
    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.variables.iter().find(|v| v.name == name)
    }

    /// The dataset `name`, if the document has it.
    pub fn dataset(&self, name: &str) -> Option<&DataSet> {
        self.datasets.iter().find(|d| d.name == name)
    }

    /// Bind `id` to the variable `name`. True when it was not bound to it already.
    pub fn bind(&mut self, id: NodeId, name: &str) -> bool {
        self.bindings.entry(id).or_default().insert(name.to_string())
    }

    /// Drop `id`'s binding to `name` (and the binding itself when that was its last variable).
    /// True when there was one.
    pub fn unbind(&mut self, id: NodeId, name: &str) -> bool {
        let Some(bound) = self.bindings.get_mut(&id) else { return false };
        let dropped = bound.remove(name);
        if bound.is_empty() {
            self.bindings.remove(&id);
        }
        dropped
    }

    /// The objects bound to the variable `name`, in document order.
    pub fn objects_of(&self, name: &str) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self.bindings.iter().filter(|(_, v)| v.contains(name)).map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids
    }

    /// The objects bound to each name, indexed in one pass over the bindings in the same
    /// ascending NodeId order as [`Self::objects_of`]. The name keys borrow the document.
    pub fn objects_by_name(&self) -> BTreeMap<&str, Vec<NodeId>> {
        let mut objects = BTreeMap::<&str, Vec<NodeId>>::new();
        for (&id, names) in &self.bindings {
            for name in names {
                objects.entry(name.as_str()).or_default().push(id);
            }
        }
        objects
    }

    /// Drop the variables `names`, the dataset values that name them and the bindings to
    /// them. Datasets named here are left alone: their names are their own namespace (the
    /// active one is dropped by whoever deletes the dataset).
    pub fn prune(&mut self, names: &[String]) -> usize {
        // A set, so a long list of names costs a lookup per value rather than a scan.
        let names: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        let before = self.variables.len();
        self.variables.retain(|v| !names.contains(v.name.as_str()));
        for dataset in &mut self.datasets {
            dataset.values.retain(|k, _| !names.contains(k.as_str()));
        }
        for bound in self.bindings.values_mut() {
            bound.retain(|v| !names.contains(v.as_str()));
        }
        self.bindings.retain(|_, v| !v.is_empty());
        before - self.variables.len()
    }
}

impl Document {
    /// Forget the bindings of objects that are no longer in the document (after every edit),
    /// like [`Document::prune_assets`] does for Asset Export's. A binding outliving its object
    /// would count as a skip in every dataset application and grow the saved file forever.
    pub fn prune_variable_bindings(&mut self) {
        if self.variables.bindings.keys().all(|id| self.node(*id).is_some()) {
            return;
        }
        // A deletion can leave many stale lookup paths. Find all surviving bindings in one
        // batched lookup instead of walking the tree again for each missing object.
        let paths = self.index_paths(self.variables.bindings.keys().copied());
        self.variables.bindings.retain(|id, _| paths.contains_key(id));
    }

    /// Whether a variable of `kind` may be bound to the object `id`: it is in the document,
    /// nothing above it is hidden, it is not on a locked artboard ([`Document::on_locked_artboard`]),
    /// and, unless `kind` is visibility, neither it nor anything above it is locked. Its own
    /// visibility doesn't count, as that is what a visibility variable drives.
    pub fn variable_target(&self, id: NodeId, kind: VariableKind) -> bool {
        self.variable_target_with(&self.locked_artboards(), id, kind)
    }

    /// [`Document::variable_target`] with the locked artboards `locks` of this document, measured
    /// once for many ids.
    pub fn variable_target_with(&self, locks: &LockedArtboards, id: NodeId, kind: VariableKind) -> bool {
        let locking = kind != VariableKind::Visibility;
        self.ancestry(id).is_some_and(|a| a.iter().all(|i| self.node(*i).is_some_and(|n| !(locking && n.locked) && (n.visible || *i == id))))
            && !locks.holds_id(id)
    }

    /// Whether a data set reads and rewrites the bound object `id` for a variable of `kind`: it
    /// is in the document, it is not on a locked artboard ([`Document::on_locked_artboard`]) and,
    /// unless `kind` is visibility, neither it nor anything above it is locked. Hidden objects
    /// count, and so do objects in a hidden layer or group.
    pub fn dataset_target(&self, id: NodeId, kind: VariableKind) -> bool {
        self.dataset_target_with(&self.locked_artboards(), id, kind)
    }

    /// [`Document::dataset_target`] with the locked artboards `locks` of this document, measured
    /// once for many ids.
    pub fn dataset_target_with(&self, locks: &LockedArtboards, id: NodeId, kind: VariableKind) -> bool {
        let locking = kind != VariableKind::Visibility;
        self.ancestry(id).is_some_and(|a| a.iter().all(|i| self.node(*i).is_some_and(|n| !(locking && n.locked)))) && !locks.holds_id(id)
    }

    /// The type objects of the story that the type object `id` belongs to, in thread order: the
    /// frames of its threaded text (area type and type on a path), else `id` alone.
    pub fn story_of(&self, id: NodeId) -> Vec<NodeId> {
        let frame = |f: &NodeId| matches!(self.node(*f).map(|n| &n.kind), Some(NodeKind::Text(t)) if !matches!(t.kind, TextKind::Point));
        match self.text_threads.iter().find(|thread| thread.contains(&id)) {
            Some(thread) if frame(&id) => thread.iter().filter(|f| frame(f)).copied().collect(),
            _ => vec![id],
        }
    }

    /// The characters of the story that the type object `id` belongs to ([`Document::story_of`]):
    /// every frame's text joined in thread order.
    pub fn story_text(&self, id: NodeId) -> String {
        self.story_of(id)
            .into_iter()
            .filter_map(|f| match self.node(f).map(|n| &n.kind) {
                Some(NodeKind::Text(t)) => Some(t.plain_text()),
                _ => None,
            })
            .collect()
    }

    /// Whether a data set reads and rewrites the text of the type object `id`: every frame of its
    /// story ([`Document::story_of`]) is a [`Document::dataset_target`].
    pub fn story_target(&self, id: NodeId) -> bool {
        self.story_target_with(&self.locked_artboards(), id)
    }

    /// [`Document::story_target`] with the locked artboards `locks` of this document, measured
    /// once for many ids.
    pub fn story_target_with(&self, locks: &LockedArtboards, id: NodeId) -> bool {
        self.story_of(id).into_iter().all(|f| self.dataset_target_with(locks, f, VariableKind::Text))
    }

    /// What the object `id` holds for the variable of `kind`: its characters (the whole story
    /// for a frame of threaded text), whether it shows, or its linked file's path. `None` when the
    /// object is gone, is not of that kind, has no link path yet (an embedded image), or, unless
    /// `kind` is visibility, is locked or in a locked layer or group, or is on a locked artboard,
    /// or for text when a frame of its story is (the document's value is whatever it was left at).
    pub fn variable_value(&self, id: NodeId, kind: VariableKind) -> Option<DataValue> {
        self.variable_value_with(&self.locked_artboards(), id, kind)
    }

    /// [`Document::variable_value`] with the locked artboards `locks` of this document.
    fn variable_value_with(&self, locks: &LockedArtboards, id: NodeId, kind: VariableKind) -> Option<DataValue> {
        if !self.dataset_target_with(locks, id, kind) {
            return None;
        }
        let node = self.node(id)?;
        match (kind, &node.kind) {
            (VariableKind::Text, NodeKind::Text(_)) if self.story_target_with(locks, id) => Some(DataValue::Text(self.story_text(id))),
            (VariableKind::Visibility, _) => Some(DataValue::Visible(node.visible)),
            (VariableKind::Image, NodeKind::Image(im)) => im.link.as_ref().map(|l| DataValue::Image(l.path.clone())),
            (VariableKind::Image, NodeKind::PlacedDocument(p)) => Some(DataValue::Image(p.link.path.clone())),
            (VariableKind::Graph, _) => node.extras().graph.as_ref().map(|g| DataValue::Graph(g.to_csv())),
            (VariableKind::Text | VariableKind::Image | VariableKind::Unknown, _) => None,
        }
    }

    /// The values a dataset captured right now: what each bound object holds, in the order the
    /// variables are defined. `dataset.capture` writes these into a new row and
    /// `dataset.update` into the active one, for the variables that row holds (`all: true` adds
    /// the rest); the Variables panel compares the active row with them to tell whether the art
    /// still matches what it says.
    pub fn captured_values(&self) -> BTreeMap<String, DataValue> {
        let mut out = BTreeMap::new();
        let locks = self.locked_artboards();
        let objects = self.variables.objects_by_name();
        for v in &self.variables.variables {
            // An object driven by several variables of the same kind reads from the first one
            // bound, so a capture is one value per variable and applies back the same way.
            let value = objects.get(v.name.as_str()).into_iter().flatten().find_map(|&id| self.variable_value_with(&locks, id, v.kind));
            if let Some(value) = value {
                out.insert(v.name.clone(), value);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binding_index_matches_individual_membership_lookup_in_id_order() {
        let mut vars = Variables::default();
        for (id, name) in [(8, "Title"), (2, "Title"), (8, "Visible"), (5, "title"), (2, "Title"), (1, "Visible")] {
            vars.bind(NodeId(id), name);
        }
        let indexed = vars.objects_by_name();
        for name in ["Title", "title", "Visible", "Missing"] {
            assert_eq!(indexed.get(name).map(Vec::as_slice).unwrap_or_default(), vars.objects_of(name).as_slice());
        }
        assert_eq!(indexed["Title"], [NodeId(2), NodeId(8)]);
        assert_eq!(indexed["title"], [NodeId(5)]);
    }

    #[test]
    fn a_graph_value_matches_the_graph_that_holds_its_data() {
        let held = BTreeMap::from([("Chart".to_string(), DataValue::Graph(",North,South\nQ1,3,2\nQ2,5,4\n".into()))]);
        let matches = |value: DataValue| DataSet { name: "A".into(), values: BTreeMap::from([("Chart".to_string(), value)]) }.matches(&held);
        for csv in [
            ",North,South\nQ1,3,2\nQ2,5,4\n",
            ",North,South\nQ1,3,2\nQ2,5,4",
            ",North,South,,\nQ1,3,2\n,,\nQ2,5,4\n\"\"",
            "\tNorth\tSouth\nQ1\t3.0\t2\nQ2\t5\t4",
        ] {
            assert!(matches(DataValue::Graph(csv.into())), "{csv:?}");
        }
        for csv in [
            "",
            ",North,South",
            ",North,South\nQ1,3,2\nQ2,5,1",
            ",North,South\nQ1,3,2",
            ",North,East\nQ1,3,2\nQ2,5,4",
            ",North,South\nQ2,5,4\nQ1,3,2",
        ] {
            assert!(!matches(DataValue::Graph(csv.into())), "{csv:?}");
        }
        assert!(!matches(DataValue::Text(",North,South\nQ1,3,2\nQ2,5,4\n".into())), "a text value");
    }

    /// A graph keeps 256 series and 10,000 rows of the data it is given, so a value matches it whatever its other cells
    /// hold, as long as the ones that the graph keeps are the same.
    #[test]
    fn a_graph_value_past_the_limits_of_a_graph_matches_the_part_a_graph_keeps() {
        let shown = |csv: &str, held: &str| DataValue::Graph(csv.into()).is_held_as(&DataValue::Graph(held.into()));
        let names = ",S".repeat(300);
        let ones = |n: usize| ",1".repeat(n);
        let wide = format!("{names}\nQ1{}\nQ2,2\n", ones(256));
        // The graph writes each row as long as the longest one that it keeps.
        let held = format!("{names}\nQ1{}\nQ2,2{}\n", ones(256), ",".repeat(255));
        assert!(shown(&wide, &held));
        assert!(shown(&format!("{names}\nQ1{}\nQ2,2", ones(300)), &held));
        assert!(!shown(&format!("{names}\nQ1{},2{}\nQ2,2", ones(255), ones(44)), &held), "another last number that the graph keeps");
        assert!(!shown(&format!("{names}\nQ1{}\nQ2,2", ones(255)), &held), "a number less");
        let tall = |n: usize| format!(",North\n{}", "Q,1\n".repeat(n));
        assert!(shown(&tall(10_001), &tall(10_000)));
        assert!(!shown(&tall(9_999), &tall(10_000)));
        assert!(!shown(&tall(10_000), &tall(9_999)));
    }
}
