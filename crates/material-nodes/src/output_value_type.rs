use materialcraft_core::{Graph, GraphIndex, Node, NodeId, Value, ValueType};
use std::collections::{BTreeSet, HashMap};

use crate::find;

pub fn output_value_type(graph: &Graph, id: NodeId) -> Result<Option<ValueType>, String> {
    output_port_value_type(graph, id, "output")
}

pub fn output_port_value_type(graph: &Graph, mut id: NodeId, port: &str) -> Result<Option<ValueType>, String> {
    let mut port = port;
    let mut visited = BTreeSet::new();
    loop {
        if !visited.insert((id, port)) {
            return Err("cycle while resolving a value connection".into());
        }

        let node = graph.node(id).map_err(|error| error.to_string())?;
        if node.instance.is_some() || !passes_value(node) {
            return terminal_type(node, port, true);
        }
        let Some(connection) = graph.input_of(id, "input") else { return Ok(None) };
        id = connection.from;
        port = &connection.from_port;
    }
}

pub(crate) fn passes_value(node: &Node) -> bool {
    matches!(node.def.as_str(), "dot" | "output")
}

pub(crate) fn terminal_type(node: &Node, port: &str, linked: bool) -> Result<Option<ValueType>, String> {
    if let Some(instance) = &node.instance {
        return Ok(linked
            .then(|| instance.outputs.iter().find(|output| output.identifier == port))
            .flatten()
            .and_then(|output| ValueType::from_code(output.type_code)));
    }
    match node.def.as_str() {
        "input_value" => Ok(Some(node.params.get("default").and_then(ValueType::of).unwrap_or(ValueType::Float))),
        "value_processor" => {
            let default = find("value_processor").and_then(|definition| definition.param("function"));
            let function = node.params.get("function").or_else(|| default.map(|parameter| &parameter.default));
            let Some(Value::Function(function)) = function else { return Err("missing value function".into()) };
            if !linked && function.nodes.iter().any(|node| node.instance.is_some()) {
                return Ok(None);
            }

            let types = crate::function::node_types(function)?;
            let code = function.output.and_then(|id| types.get(&id).copied()).unwrap_or(256);
            ValueType::from_code(code).map(Some).ok_or_else(|| format!("unsupported value type {code}"))
        }
        _ => Ok(None),
    }
}

/// Reuses value type lookups across output ports of one graph.
pub struct OutputValues<'a> {
    index: GraphIndex<'a>,
    known: HashMap<(NodeId, &'a str), bool>,
    linked: bool,
}

impl<'a> OutputValues<'a> {
    /// Use only local value types when instance links have not been resolved.
    pub fn new(graph: &'a Graph, linked: bool) -> Self {
        Self { index: GraphIndex::new(graph), known: HashMap::new(), linked }
    }

    /// Whether the port is known to return a value rather than an image.
    pub fn is_value(&mut self, id: NodeId, port: &'a str) -> bool {
        let mut key = (id, port);
        let mut path = Vec::new();
        let is_value = loop {
            if let Some(&known) = self.known.get(&key) {
                break known;
            }
            // A second visit on this path is a cycle and cannot resolve to a value.
            self.known.insert(key, false);
            path.push(key);
            let Some(node) = self.index.node(key.0) else { break false };
            if node.instance.is_some() || !passes_value(node) {
                break terminal_type(node, key.1, self.linked).is_ok_and(|kind| kind.is_some());
            }
            let Some(source) = self.index.input_of(key.0, "input") else { break false };
            key = (source.from, &source.from_port);
        };
        if is_value {
            self.known.extend(path.into_iter().map(|key| (key, true)));
        }
        is_value
    }
}
