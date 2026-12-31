use crate::Port;
use materialcraft_core::{Graph, Node, Package, Value};
use materialcraft_nodes::{PortKind, find};

/// The input and output ports of a node in its package
pub fn ports(package: &Package, graph: &Graph, node: &Node) -> (Vec<Port>, Vec<Port>) {
    ports_with_connections(package, node, graph.connections.iter().filter(|connection| connection.to == node.id))
}

/// Resolve ports using the node's incoming connections in document order
pub fn ports_with_connections<'a>(
    package: &Package,
    node: &Node,
    incoming: impl IntoIterator<Item = &'a materialcraft_core::Connection>,
) -> (Vec<Port>, Vec<Port>) {
    resolve_ports(package, node, incoming, true)
}

// Sampler and pattern indices address a dense image array. Omitting a socket on the canvas must leave a hole in that array
pub(crate) fn cook_ports<'a>(package: &Package, node: &Node, incoming: impl IntoIterator<Item = &'a materialcraft_core::Connection>) -> (Vec<Port>, Vec<Port>) {
    resolve_ports(package, node, incoming, false)
}

fn value_ports(node: &Node) -> Vec<Port> {
    node.input_values
        .iter()
        .map(|(identifier, value_type)| Port {
            id: identifier.clone(),
            label: format!("{} ({})", crate::value_input_label(identifier), value_type.label()),
            kind: PortKind::Value,
            value_type: Some(*value_type),
        })
        .collect()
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

fn resolve_ports<'a>(
    package: &Package,
    node: &Node,
    incoming: impl IntoIterator<Item = &'a materialcraft_core::Connection>,
    for_display: bool,
) -> (Vec<Port>, Vec<Port>) {
    if node.def == "graph_instance" {
        let ports = |source: &[materialcraft_core::GraphPort]| {
            source
                .iter()
                .map(|port| Port {
                    id: port.identifier.clone(),
                    label: port.identifier.clone(),
                    kind: match port.type_code {
                        1 => PortKind::Color,
                        2 => PortKind::Gray,
                        _ => PortKind::Value,
                    },
                    value_type: materialcraft_core::ValueType::from_code(port.type_code),
                })
                .collect()
        };
        if let Some(instance) = &node.instance {
            return (with_value_ports(node, ports(&instance.inputs)), ports(&instance.outputs));
        }
        let Some((_, graph)) = instance_graph(package, node) else {
            return (value_ports(node), Vec::new());
        };
        let (inputs, outputs) = materialcraft_nodes::graph_interface::graph_ports(graph);
        return (with_value_ports(node, ports(&inputs)), ports(&outputs));
    }

    if node.def == materialcraft_core::MISSING_NODE {
        let (inputs, outputs) = materialcraft_core::missing_ports(node);
        let inputs = inputs.into_iter().map(|id| Port { label: id.clone(), id, kind: PortKind::Any, value_type: None }).collect();
        let outputs = outputs
            .into_iter()
            .map(|(id, grayscale)| Port { label: id.clone(), id, kind: if grayscale { PortKind::Gray } else { PortKind::Color }, value_type: None })
            .collect();

        return (with_value_ports(node, inputs), outputs);
    }

    let Some(definition) = find(&node.def) else {
        return (Vec::new(), Vec::new());
    };

    let catalog_port = |port: &materialcraft_nodes::PortDefinition| Port { id: port.id.into(), label: port.label.into(), kind: port.kind, value_type: None };
    let mut inputs = value_ports(node);
    inputs.extend(definition.inputs.iter().map(catalog_port));
    if let Some(prefix) = materialcraft_nodes::image_input_prefix(&node.def) {
        let mut connected = [false; materialcraft_nodes::MAX_IMAGE_INPUTS];
        let mut count = 1;
        for index in incoming
            .into_iter()
            .filter_map(|connection| connection.to_port.strip_prefix(prefix)?.parse::<usize>().ok())
            .filter(|index| *index < materialcraft_nodes::MAX_IMAGE_INPUTS)
        {
            connected[index] = true;
            count = count.max((index + 2).min(materialcraft_nodes::MAX_IMAGE_INPUTS));
        }

        let declared = for_display && !node.image_inputs.is_empty();
        let visible = |index: usize| !declared || connected[index] || node.image_inputs.get(&(index as u8)).copied().unwrap_or(true);
        if declared {
            if !visible(0) {
                let zero = format!("{prefix}0");
                inputs.retain(|port| port.id != zero);
            }

            // Keep a spare even after the previous spare was deliberately removed
            while count < materialcraft_nodes::MAX_IMAGE_INPUTS && !visible(count - 1) {
                count += 1;
            }
        }
        let added = node.image_inputs.iter().filter_map(|(&index, &shown)| (declared && shown && usize::from(index) >= count).then_some(usize::from(index)));
        inputs.extend((1..count).filter(|index| visible(*index)).chain(added).map(|index| Port {
            id: format!("{prefix}{index}"),
            label: format!("Input image {index}"),
            kind: PortKind::Any,
            value_type: None,
        }));
    }

    (inputs, definition.outputs.iter().map(catalog_port).collect())
}

/// The input that supplies inherited image properties. Without a restriction the first wired image wins.
pub fn primary_image_input<'a>(package: &'a Package, node: &Node) -> Option<&'a str> {
    if node.def == "graph_instance" {
        let (_, graph) = instance_graph(package, node)?;
        return instance_primary(graph);
    }

    let definition = find(&node.def)?;
    if node.disabled { definition.bypass_input } else { definition.primary_input }
}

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

/// The graph a graph-instance node refers to
pub fn instance_graph<'a>(pkg: &'a Package, node: &Node) -> Option<(usize, &'a Graph)> {
    pkg.instance_graph(node)
}

/// An input or output node's identifier (its `identifier` parameter, default "input"/"output")
pub fn identifier(n: &Node) -> String {
    match n.params.get("identifier") {
        Some(Value::Text(s)) if !s.is_empty() => s.clone(),
        _ => if n.def == "output" { "output" } else { "input" }.into(),
    }
}
