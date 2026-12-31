use crate::Port;
use materialcraft_core::{Graph, Node, Package, Value};
use materialcraft_nodes::find;

fn value_ports(node: &Node) -> Vec<Port> {
    node.input_values.iter().map(|(identifier, value_type)| Port { id: identifier.clone(), image: false, value_type: Some(*value_type) }).collect()
}

// A legacy collision must not duplicate or mask a source interface socket.
fn with_value_ports(node: &Node, ports: Vec<Port>) -> Vec<Port> {
    if node.input_values.is_empty() {
        return ports;
    }
    let mut extra = value_ports(node);
    extra.retain(|p| !ports.iter().any(|original| original.id == p.id));
    extra.extend(ports);
    extra
}

/// The input and output ports that a cook reads. Sampler and pattern indices address a dense image array, so the image
/// inputs of a pixel processor or a pattern have no gaps up to the last connected one.
pub(crate) fn cook_ports<'a>(
    package: &Package,
    node: &Node,
    incoming: impl IntoIterator<Item = &'a materialcraft_core::Connection>,
) -> (Vec<Port>, Vec<Port>) {
    if node.def == "graph_instance" {
        let ports = |source: &[materialcraft_core::GraphPort]| {
            let port = |port: &materialcraft_core::GraphPort| Port {
                id: port.identifier.clone(),
                image: matches!(port.type_code, 1 | 2),
                value_type: materialcraft_core::ValueType::from_code(port.type_code),
            };
            source.iter().map(port).collect()
        };
        if let Some(instance) = &node.instance {
            return (with_value_ports(node, ports(&instance.inputs)), ports(&instance.outputs));
        }
        let Some((_, graph)) = package.instance_graph(node) else {
            return (value_ports(node), Vec::new());
        };
        let (inputs, outputs) = materialcraft_nodes::graph_interface::graph_ports(graph);
        return (with_value_ports(node, ports(&inputs)), ports(&outputs));
    }

    if node.def == materialcraft_core::MISSING_NODE {
        let (inputs, outputs) = materialcraft_core::missing_ports(node);
        let inputs = inputs.into_iter().map(Port::image).collect();
        let outputs = outputs.into_iter().map(|(id, _)| Port::image(id)).collect();

        return (with_value_ports(node, inputs), outputs);
    }

    let Some(definition) = find(&node.def) else {
        return (Vec::new(), Vec::new());
    };

    let catalog_port = |port: &materialcraft_nodes::PortDefinition| Port {
        id: port.id.into(),
        image: port.kind != materialcraft_nodes::PortKind::Value,
        value_type: None,
    };
    let mut inputs = value_ports(node);
    inputs.extend(definition.inputs.iter().map(catalog_port));
    if let Some(prefix) = materialcraft_nodes::image_input_prefix(&node.def) {
        let last = incoming
            .into_iter()
            .filter_map(|connection| connection.to_port.strip_prefix(prefix)?.parse::<usize>().ok())
            .filter(|index| *index < materialcraft_nodes::MAX_IMAGE_INPUTS)
            .max();
        let count = last.map_or(1, |index| (index + 2).min(materialcraft_nodes::MAX_IMAGE_INPUTS));
        inputs.extend((1..count).map(|index| Port::image(format!("{prefix}{index}"))));
    }

    (inputs, definition.outputs.iter().map(catalog_port).collect())
}

/// The input that a graph's instances take their inherited image properties from.
pub(crate) fn instance_primary(graph: &Graph) -> Option<&str> {
    let input = graph.node(graph.primary_input?).ok()?;
    if !matches!(input.def.as_str(), "input_color" | "input_grayscale") {
        return None;
    }
    Some(match input.params.get("identifier") {
        Some(Value::Text(name)) if !name.is_empty() => name,
        _ => "input",
    })
}

/// An input or output node's identifier (its `identifier` parameter, default "input"/"output")
pub fn identifier(n: &Node) -> String {
    match n.params.get("identifier") {
        Some(Value::Text(s)) if !s.is_empty() => s.clone(),
        _ => if n.def == "output" { "output" } else { "input" }.into(),
    }
}
