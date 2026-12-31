use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::{Deref, DerefMut},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{CoreError, Result, Value};

use crate::{
    Attributes, BaseParameter, BaseParameters, Comment, Connection, DEFAULT_PARENT_SIZE, ExposedParameter, Frame, GraphKind, MAX_SIZE_LOG2, MIN_SIZE_LOG2,
    Node, NodeId, OutputFormat, Pin, Preset,
};

/// An editable graph. Snapshots share its contents until an editor changes this graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Graph(Arc<GraphData>);

impl Deref for Graph {
    type Target = GraphData;

    fn deref(&self) -> &GraphData {
        &self.0
    }
}

impl DerefMut for Graph {
    fn deref_mut(&mut self) -> &mut GraphData {
        Arc::make_mut(&mut self.0)
    }
}

/// How an open package offers this graph in the New dialog. Independent of library indexing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphTemplate {
    pub enabled: bool,
    pub category: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphData {
    pub name: String,
    #[serde(skip)]
    pub dependency_aliases: crate::DependencyAliases,
    /// Package folder, retained so external SBS references keep their identity.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(default)]
    pub function: Option<crate::FunctionGraph>,
    /// Declared SBS return type, including functions whose implementation is unavailable.
    #[serde(default)]
    pub function_type: u32,
    pub nodes: Vec<Node>,
    /// The image input designated as primary by this graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_input: Option<NodeId>,
    pub connections: Vec<Connection>,
    #[serde(default)]
    pub frames: Vec<Frame>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub pins: Vec<Pin>,
    /// log2 of the graph ("parent") size per axis
    pub size: [u32; 2],
    /// An authored absolute output size, in log2 texels, independent of the default parent size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute_output_size: Option<[i32; 2]>,
    /// The signed graph output size offset from its caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_output_size: Option<crate::GraphSizeOffset>,
    /// Authored function supplying the two output size exponents or offsets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_size_function: Option<crate::FunctionGraph>,
    #[serde(default)]
    pub format: OutputFormat,
    #[serde(default)]
    pub seed: i32,
    /// Whether a nested graph starts from its own seed or adds to its instance seed.
    #[serde(default)]
    pub seed_mode: crate::ParameterInheritance,
    /// An authored expression for the graph seed offset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_function: Option<crate::FunctionGraph>,
    /// Per-axis sampling scale, applied before node-level pixel size
    #[serde(default = "default_pixel_size", deserialize_with = "read_pixel_size", serialize_with = "write_pixel_size")]
    pub pixel_size: [f32; 2],
    #[serde(default = "default_pixel_size_mode")]
    pub pixel_size_mode: crate::ParameterInheritance,
    #[serde(default)]
    pub pixel_ratio: i32,
    #[serde(default)]
    pub pixel_ratio_mode: crate::ParameterInheritance,
    #[serde(default = "default_tiling")]
    pub tiling: [bool; 2],
    #[serde(default)]
    pub tiling_mode: crate::ParameterInheritance,
    #[serde(default)]
    pub physical_size: [f32; 3],
    #[serde(default)]
    pub exposed: Vec<ExposedParameter>,
    /// Current values of the exposed inputs (missing = default)
    #[serde(default)]
    pub inputs: BTreeMap<String, Value>,
    /// Named sets of input values
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<Preset>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_images: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub input_images_linear: BTreeSet<String>,
    /// SBS image bindings without an explicit preview interpretation use the resource's file transfer.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub input_images_from_file: BTreeSet<String>,
    #[serde(default)]
    pub attributes: Attributes,
    /// Default preview shader identifier. The graph's type and topology are independent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub material_model: String,
    /// Name of an image resource in the owning package.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(default)]
    pub template: GraphTemplate,
    /// Ordered graph-level strings and resource references, independent of interface ports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<crate::MetadataEntry>,
    /// A helper graph can be referenced by a material but cannot be its publication root.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_from_publication: bool,
    /// The id the next node, frame, comment or pin gets
    pub next_id: u64,
}

impl Graph {
    /// Identify this copy-on-write snapshot without retaining its nodes, connections or images.
    /// Any mutable access detaches the graph from existing weak references.
    pub fn weak_snapshot(&self) -> std::sync::Weak<GraphData> {
        Arc::downgrade(&self.0)
    }

    /// Round a requested parent dimension up to a supported power of two.
    pub fn parent_size_log2(pixels: u64) -> u32 {
        craft_material_document::Graph::parent_size_log2(pixels)
    }

    /// Display text never changes the identifier used by SBS references
    pub fn display_name(&self) -> &str {
        if self.attributes.label.is_empty() { &self.name } else { &self.attributes.label }
    }

    pub fn new(name: &str) -> Graph {
        Self(Arc::new(GraphData {
            name: name.into(),
            dependency_aliases: None,
            folder: String::new(),
            function: None,
            function_type: 0,
            nodes: Vec::new(),
            primary_input: None,
            connections: Vec::new(),
            frames: Vec::new(),
            comments: Vec::new(),
            pins: Vec::new(),
            size: [DEFAULT_PARENT_SIZE.ilog2(); 2],
            absolute_output_size: None,
            relative_output_size: None,
            output_size_function: None,
            format: OutputFormat::U16,
            seed: 0,
            seed_mode: crate::ParameterInheritance::default(),
            seed_function: None,
            pixel_size: default_pixel_size(),
            pixel_size_mode: default_pixel_size_mode(),
            pixel_ratio: 0,
            pixel_ratio_mode: crate::ParameterInheritance::default(),
            tiling: [true, true],
            tiling_mode: crate::ParameterInheritance::default(),
            physical_size: [0.0; 3],
            exposed: Vec::new(),
            inputs: BTreeMap::new(),
            presets: Vec::new(),
            input_images: BTreeMap::new(),
            input_images_linear: BTreeSet::new(),
            input_images_from_file: BTreeSet::new(),
            attributes: Attributes::default(),
            material_model: String::new(),
            icon: String::new(),
            template: GraphTemplate::default(),
            metadata: Vec::new(),
            exclude_from_publication: false,
            next_id: 1,
        }))
    }

    pub fn sbs_path(&self) -> String {
        if self.folder.is_empty() { self.name.clone() } else { format!("{}/{}", self.folder, self.name) }
    }

    /// All editable Function canvases, including processor and parameter functions
    pub fn functions(&self) -> impl Iterator<Item = &crate::FunctionGraph> {
        self.function.iter().chain(self.output_size_function.iter()).chain(self.seed_function.iter()).chain(self.nodes.iter().flat_map(Node::functions))
    }

    pub fn functions_mut(&mut self) -> impl Iterator<Item = &mut crate::FunctionGraph> {
        let graph = &mut **self;
        graph
            .function
            .iter_mut()
            .chain(graph.output_size_function.iter_mut())
            .chain(graph.seed_function.iter_mut())
            .chain(graph.nodes.iter_mut().flat_map(Node::functions_mut))
    }

    pub fn instances(&self) -> impl Iterator<Item = &crate::GraphInstance> {
        self.nodes
            .iter()
            .filter_map(|node| node.instance.as_ref())
            .chain(self.functions().flat_map(|function| function.nodes.iter().filter_map(|node| node.instance.as_ref())))
    }

    pub fn instances_mut(&mut self) -> impl Iterator<Item = &mut crate::GraphInstance> {
        let graph = &mut **self;
        graph
            .function
            .iter_mut()
            .chain(graph.output_size_function.iter_mut())
            .chain(graph.seed_function.iter_mut())
            .flat_map(|function| function.nodes.iter_mut().filter_map(|node| node.instance.as_mut()))
            .chain(graph.nodes.iter_mut().flat_map(|node| {
                node.instance.iter_mut().chain(
                    node.base
                        .functions
                        .values_mut()
                        .chain(node.functions.values_mut())
                        .chain(node.params.values_mut().flat_map(value_functions_mut))
                        .flat_map(|function| function.nodes.iter_mut().filter_map(|node| node.instance.as_mut())),
                )
            }))
    }

    pub fn kind(&self) -> GraphKind {
        if self.function.is_some() { GraphKind::Function } else { GraphKind::Material }
    }

    pub fn alloc_id(&mut self) -> u64 {
        if self.next_id == u64::MAX {
            // Restart in the widest free range so several ids can be reserved before insertion
            let mut used = vec![0, u64::MAX];
            used.extend(self.nodes.iter().map(|node| node.id.0));
            used.extend(self.frames.iter().map(|frame| frame.id));
            used.extend(self.comments.iter().map(|comment| comment.id));
            used.extend(self.pins.iter().map(|pin| pin.id));
            used.sort_unstable();
            self.next_id = used.array_windows::<2>().rev().max_by_key(|[a, b]| b - a).map_or(1, |[a, _]| a.saturating_add(1));
        }

        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub fn node(&self, id: NodeId) -> Result<&Node> {
        self.nodes.iter().find(|n| n.id == id).ok_or(CoreError::NoNode(id.0))
    }

    pub fn node_mut(&mut self, id: NodeId) -> Result<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id).ok_or(CoreError::NoNode(id.0))
    }

    /// Add a node of definition `def` at `pos`; returns its id
    pub fn add_node(&mut self, def: &str, pos: [f32; 2]) -> NodeId {
        let id = NodeId(self.alloc_id());
        self.nodes.push(Node::new(id, def, pos));
        id
    }

    /// Remove nodes and every connection touching them
    pub fn remove_nodes(&mut self, ids: &[NodeId]) {
        if let [id] = ids {
            self.retain_nodes(|node| node != *id);
        } else if !ids.is_empty() {
            let removed: HashSet<_> = ids.iter().copied().collect();
            self.retain_nodes(|node| !removed.contains(&node));
        }
    }

    /// Keep matching nodes and links whose two endpoints survive.
    pub fn retain_nodes(&mut self, keep: impl Fn(NodeId) -> bool) {
        self.primary_input = self.primary_input.filter(|id| keep(*id));
        self.nodes.retain(|node| keep(node.id));
        self.connections.retain(|link| keep(link.from) && keep(link.to));
    }

    pub fn connect(&mut self, from: NodeId, from_port: &str, to: NodeId, to_port: &str) -> Result<()> {
        self.node(from)?;
        self.node(to)?;
        if from == to || self.reaches(to, from) {
            return Err(CoreError::Cycle);
        }

        if to_port == "input" {
            let node = self.node_mut(to)?;
            if let Some(portal) = node.portal.as_deref_mut() {
                portal.linked = false;
            }
            if node.def == "curve" {
                node.params.insert("expose".into(), crate::Value::Bool(false));
            }
        }
        self.connections.retain(|c| !(c.to == to && c.to_port == to_port));
        self.connections.push(Connection { from, from_port: from_port.into(), to, to_port: to_port.into() });
        Ok(())
    }

    pub fn disconnect(&mut self, to: NodeId, to_port: &str) -> bool {
        let before = self.connections.len();
        self.connections.retain(|c| !(c.to == to && c.to_port == to_port));
        let removed = before != self.connections.len();
        if removed
            && to_port == "input"
            && let Ok(node) = self.node_mut(to)
            && let Some(portal) = node.portal.as_deref_mut()
        {
            portal.linked = false;
        }
        removed
    }

    /// The connection feeding `to.to_port`
    pub fn input_of(&self, to: NodeId, to_port: &str) -> Option<&Connection> {
        self.connections.iter().find(|c| c.to == to && c.to_port == to_port)
    }

    /// Whether `b` is downstream of (or equal to) `a`
    pub fn reaches(&self, a: NodeId, b: NodeId) -> bool {
        let mut stack = vec![a];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(n) = stack.pop() {
            if n == b {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            stack.extend(self.connections.iter().filter(|c| c.from == n).map(|c| c.to));
        }
        false
    }

    pub fn topo_order(&self) -> Vec<NodeId> {
        crate::GraphIndex::new(self).topo_order()
    }

    /// Includes `id` only when a cycle leads back to it.
    pub fn upstream(&self, id: NodeId) -> Vec<NodeId> {
        crate::GraphIndex::new(self).upstream(id)
    }

    /// Includes `id` only when a cycle leads back to it.
    pub fn downstream(&self, id: NodeId) -> Vec<NodeId> {
        crate::GraphIndex::new(self).downstream(id)
    }

    /// The value of exposed input `id` (its default when unset)
    pub fn input_value(&self, id: &str) -> Option<&Value> {
        self.inputs.get(id).or_else(|| self.exposed.iter().find(|e| e.id == id).map(|e| &e.default))
    }

    /// Default parent size used when the graph has no caller.
    pub fn parent_size_px(&self) -> [u32; 2] {
        self.size.map(|axis| 1 << axis.clamp(MIN_SIZE_LOG2, MAX_SIZE_LOG2))
    }

    /// Literal graph size in pixels. Cooking also evaluates the output size function.
    pub fn size_px(&self) -> [u32; 2] {
        self.resolved_output_size(None, None).0
    }

    /// Resolve this graph's output for the caller's parent size, including graph instances.
    pub fn output_size_px(&self, parent: [u32; 2]) -> [u32; 2] {
        self.resolved_output_size(Some((parent, [0; 2])), None).0
    }

    /// The SBS size setting before applying it to a particular caller.
    pub fn output_size_setting(&self) -> (crate::SizeMode, [i32; 2]) {
        use crate::{GraphSizeOffset, SizeMode};
        match (self.absolute_output_size, self.relative_output_size) {
            (Some(size), _) => (SizeMode::Absolute, size),
            (_, Some(GraphSizeOffset::Parent(offset))) => (SizeMode::RelativeToParent, offset),
            (_, Some(GraphSizeOffset::Input(offset))) => (SizeMode::RelativeToInput, offset),
            _ => (SizeMode::RelativeToInput, [0; 2]),
        }
    }

    /// Resolve both the allocated dimensions and the portion of the requested size below one texel.
    pub fn resolved_output_size(&self, parent: Option<([u32; 2], [i32; 2])>, evaluated: Option<[i32; 2]>) -> ([u32; 2], [i32; 2]) {
        let (size, underflow, _) = self.resolved_output_size_with_clipping(parent, evaluated);
        (size, underflow)
    }

    /// Resolve the graph size and track axes whose relative size exceeds the texture limit.
    pub fn resolved_output_size_with_clipping(&self, parent: Option<([u32; 2], [i32; 2])>, evaluated: Option<[i32; 2]>) -> ([u32; 2], [i32; 2], [bool; 2]) {
        let (mode, literal) = self.output_size_setting();
        let size = evaluated.unwrap_or(literal);
        if mode == crate::SizeMode::Absolute {
            return (size.map(|side| 1 << side.clamp(0, MAX_SIZE_LOG2 as i32)), [0; 2], [false; 2]);
        }

        let (extent, underflow) = parent.unwrap_or_else(|| (self.parent_size_px(), [0; 2]));
        if size == [0; 2] {
            let maximum = 1 << MAX_SIZE_LOG2;
            return (extent.map(|side| side.clamp(1, maximum)), underflow, extent.map(|side| side > maximum));
        }

        crate::offset_dimensions_with_clipping(extent, underflow, size)
    }
}

fn default_pixel_size() -> [f32; 2] {
    BaseParameters::default().pixel_size
}

fn default_pixel_size_mode() -> crate::ParameterInheritance {
    crate::ParameterInheritance::RelativeToParent
}

// Use the document's pixel size validator in both directions so a saved graph can always reopen
fn check_pixel_size(size: [f32; 2]) -> std::result::Result<(), String> {
    BaseParameter::PixelSize.set_value(&mut BaseParameters::default(), &Value::Float2(size))
}

fn read_pixel_size<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<[f32; 2], D::Error> {
    let size = Deserialize::deserialize(deserializer)?;
    check_pixel_size(size).map_err(serde::de::Error::custom)?;
    Ok(size)
}

fn write_pixel_size<S: serde::Serializer>(size: &[f32; 2], serializer: S) -> std::result::Result<S::Ok, S::Error> {
    check_pixel_size(*size).map_err(serde::ser::Error::custom)?;
    size.serialize(serializer)
}

fn default_tiling() -> [bool; 2] {
    [true, true]
}

impl Node {
    /// Function canvases in the scope of this node's extra value inputs.
    pub fn functions(&self) -> impl Iterator<Item = &crate::FunctionGraph> {
        self.base.functions.values().chain(self.functions.values()).chain(self.params.values().flat_map(value_functions))
    }

    pub fn functions_mut(&mut self) -> impl Iterator<Item = &mut crate::FunctionGraph> {
        self.base.functions.values_mut().chain(self.functions.values_mut()).chain(self.params.values_mut().flat_map(value_functions_mut))
    }
}

fn value_functions(value: &Value) -> impl Iterator<Item = &crate::FunctionGraph> {
    let (function, pattern) = match value {
        Value::Function(function) => (Some(function.as_ref()), None),
        Value::PatternGraph(pattern) => (None, Some(pattern.as_ref())),
        _ => (None, None),
    };
    function.into_iter().chain(
        pattern
            .into_iter()
            .flat_map(|pattern| &pattern.nodes)
            .flat_map(|node| node.parameters.values())
            .filter_map(|value| if let Value::Function(function) = value { Some(function.as_ref()) } else { None }),
    )
}

fn value_functions_mut(value: &mut Value) -> impl Iterator<Item = &mut crate::FunctionGraph> {
    let (function, pattern) = match value {
        Value::Function(function) => (Some(function.as_mut()), None),
        Value::PatternGraph(pattern) => (None, Some(pattern.as_mut())),
        _ => (None, None),
    };
    function.into_iter().chain(
        pattern
            .into_iter()
            .flat_map(|pattern| &mut pattern.nodes)
            .flat_map(|node| node.parameters.values_mut())
            .filter_map(|value| if let Value::Function(function) = value { Some(function.as_mut()) } else { None }),
    )
}

#[cfg(test)]
mod tests {
    use crate::*;

    #[test]
    fn connect_refuses_cycles_and_replaces_inputs() {
        let mut g = Graph::new("g");
        let a = g.add_node("uniform", [0.0, 0.0]);
        let b = g.add_node("blur", [100.0, 0.0]);
        let c = g.add_node("blur", [200.0, 0.0]);
        g.connect(a, "output", b, "input").unwrap();
        g.connect(b, "output", c, "input").unwrap();
        assert!(matches!(g.connect(c, "output", a, "input"), Err(CoreError::Cycle)));
        assert!(matches!(g.connect(c, "output", c, "input"), Err(CoreError::Cycle)));
        g.connect(a, "output", c, "input").unwrap();
        assert_eq!(g.connections.len(), 2);
        assert_eq!(g.topo_order().first(), Some(&a));
        assert_eq!(g.upstream(c), vec![a]);
        g.remove_nodes(&[a]);
        assert_eq!(g.connections.len(), 0);
    }
}
