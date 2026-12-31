use crate::output_value_type::{passes_value, terminal_type};
use crate::{PortKind, find};
use materialcraft_core::{Graph, GraphPort, Node, NodeId, Value, ValueType};
use std::collections::{HashMap, HashSet};

pub fn graph_ports(graph: &Graph) -> (Vec<GraphPort>, Vec<GraphPort>) {
    let types = OutputTypes::new(graph);
    let mut values = HashMap::new();
    let mut images = HashMap::new();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for node in &graph.nodes {
        let type_code = match node.def.as_str() {
            "input_color" => 1,
            "input_grayscale" => 2,
            "input_value" => node.params.get("default").and_then(ValueType::of).unwrap_or(ValueType::Float) as u32,
            "output" => types.port_type((node.id, "output"), &mut values, &mut images),
            _ => continue,
        };
        let identifier = match node.params.get("identifier") {
            Some(Value::Text(name)) if !name.is_empty() => name.clone(),
            _ => if node.def == "output" { "output" } else { "input" }.into(),
        };
        let port = GraphPort { identifier, type_code };
        if node.def == "output" {
            outputs.push(port);
        } else {
            inputs.push(port);
        }
    }
    (inputs, outputs)
}

pub fn output_type(graph: &Graph, id: NodeId, port: &str) -> u32 {
    OutputTypes::new(graph).port_type((id, port), &mut HashMap::new(), &mut HashMap::new())
}

type Port<'a> = (NodeId, &'a str);

enum ImageStep<'a> {
    Visit(Port<'a>),
    Finish(Port<'a>),
}

struct InstancePort {
    value: Option<ValueType>,
    color: bool,
}

struct OutputTypes<'a> {
    nodes: HashMap<NodeId, &'a Node>,
    sources: HashMap<Port<'a>, Port<'a>>,
    instance_ports: HashMap<Port<'a>, InstancePort>,
}

impl<'a> OutputTypes<'a> {
    fn new(graph: &'a Graph) -> Self {
        let mut nodes = HashMap::new();
        let mut instance_ports: HashMap<_, InstancePort> = HashMap::new();
        for node in &graph.nodes {
            if let std::collections::hash_map::Entry::Vacant(entry) = nodes.entry(node.id) {
                entry.insert(node);
                if let Some(instance) = &node.instance {
                    for output in &instance.outputs {
                        let port = instance_ports
                            .entry((node.id, output.identifier.as_str()))
                            .or_insert_with(|| InstancePort { value: ValueType::from_code(output.type_code), color: false });
                        port.color |= output.type_code == 1;
                    }
                }
            }
        }

        let mut sources = HashMap::new();
        for wire in &graph.connections {
            sources.entry((wire.to, wire.to_port.as_str())).or_insert((wire.from, wire.from_port.as_str()));
        }
        Self { nodes, sources, instance_ports }
    }

    fn value_type(&self, mut key: Port<'a>, known: &mut HashMap<Port<'a>, Option<ValueType>>) -> Option<ValueType> {
        let mut path = Vec::new();
        let kind = loop {
            if let Some(&kind) = known.get(&key) {
                break kind;
            }
            // A second visit before resolving the path means it is a cycle.
            known.insert(key, None);
            path.push(key);
            let Some(node) = self.nodes.get(&key.0) else { break None };
            if node.instance.is_some() {
                break self.instance_ports.get(&key).and_then(|port| port.value);
            }
            if !passes_value(node) {
                break terminal_type(node, key.1, true).ok().flatten();
            }
            let Some(&source) = self.sources.get(&(key.0, "input")) else { break None };
            key = source;
        };
        if kind.is_some() {
            known.extend(path.into_iter().map(|key| (key, kind)));
        }
        kind
    }

    fn port_type(&self, key: Port<'a>, values: &mut HashMap<Port<'a>, Option<ValueType>>, images: &mut HashMap<Port<'a>, Option<bool>>) -> u32 {
        if let Some(kind) = self.value_type(key, values) {
            return kind as u32;
        }
        let color = self.image_color(key, images).unwrap_or_else(|| self.cyclic_image_color(key, images));
        if color { 1 } else { 2 }
    }

    fn image_color(&self, root: Port<'a>, known: &mut HashMap<Port<'a>, Option<bool>>) -> Option<bool> {
        let mut pending = vec![ImageStep::Visit(root)];
        let mut active = HashSet::new();
        while let Some(step) = pending.pop() {
            let key = match step {
                ImageStep::Visit(key) => key,
                ImageStep::Finish(key) => {
                    active.remove(&key);
                    known.insert(key, None);
                    continue;
                }
            };

            let color = if let Some(&color) = known.get(&key) {
                color
            } else {
                if !active.insert(key) {
                    return None;
                }
                pending.push(ImageStep::Finish(key));
                self.color_source(key, |source| pending.push(ImageStep::Visit(source)))
            };
            if let Some(color) = color {
                // The first decisive port supplies the result for all active ancestors.
                known.extend(active.into_iter().map(|key| (key, Some(color))));
                return Some(color);
            }
        }
        Some(false)
    }

    fn cyclic_image_color(&self, root: Port<'a>, known: &mut HashMap<Port<'a>, Option<bool>>) -> bool {
        // With a cycle, the first decisive port can depend on which port started the walk.
        let mut pending = vec![root];
        let mut visited = HashSet::new();
        while let Some(key) = pending.pop() {
            if visited.insert(key)
                && let Some(color) = self.color_source(key, |source| pending.push(source))
            {
                return color;
            }
        }
        known.extend(visited.into_iter().map(|key| (key, None)));
        false
    }

    fn color_source(&self, key: Port<'a>, mut follow: impl FnMut(Port<'a>)) -> Option<bool> {
        let (id, port) = key;
        let node = self.nodes.get(&id)?;
        if node.def == "output"
            && !self.sources.contains_key(&(id, "input"))
            && let Some(color) = node.params.get("color_mode").and_then(Value::as_bool)
        {
            return Some(color);
        }
        if node.instance.is_some() {
            return self.instance_ports.get(&key).filter(|port| port.color).map(|_| true);
        }
        let Some(definition) = find(&node.def) else { return Some(true) };
        if let Some(parameter) = definition.param("color_mode") {
            return (node.params.get("color_mode").unwrap_or(&parameter.default).as_bool() == Some(true)).then_some(true);
        }
        match definition.outputs.iter().find(|output| output.id == port).map(|output| output.kind) {
            Some(PortKind::Color) => return Some(true),
            Some(PortKind::Gray) => return None,
            _ => {}
        }

        let mut sources = definition.inputs.iter().filter(|input| input.kind != PortKind::Gray).filter_map(|input| self.sources.get(&(id, input.id)));
        if node.def == "blend" {
            sources.copied().for_each(follow);
        } else if let Some(&source) = sources.next() {
            follow(source);
        }
        None
    }
}
