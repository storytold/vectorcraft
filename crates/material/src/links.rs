//! Connects graphs to the graphs and functions they use: the ports and default values of a used graph, and the body of
//! a called function.

use crate::graph_size::UsedGraphs;
use materialcraft_core::{Graph, GraphInstance, GraphPort, Package, Value};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type Sources = BTreeMap<String, Arc<Package>>;

/// Link the `used` graphs of the package and of the packages it depends on. A port of one graph can take its type from a
/// graph that it uses, so this repeats until nothing changes, at most once for each level of graphs. Returns `false` when
/// `canceled` stops it.
pub(crate) fn link(package: &mut Package, used: &UsedGraphs, levels: u32, canceled: &dyn Fn() -> bool) -> bool {
    let mut sources = package.dependencies.clone();
    for _ in 0..=levels {
        let previous = sources.clone();
        let mut changed = false;
        for (path, source) in &previous {
            if canceled() {
                return false;
            }
            let Some(used) = used.get(path) else { continue };
            let mut source = Package::clone(source);
            if refresh(&mut source, used, &previous) {
                sources.insert(path.clone(), Arc::new(source));
                changed = true;
            }
        }
        if canceled() {
            return false;
        }
        if let Some(used) = used.get("") {
            changed |= refresh(package, used, &sources);
        }
        if !changed {
            break;
        }
    }
    package.dependencies = sources;
    true
}

/// The declared interface is shared by every instance of the same source during a refresh.
struct Interface {
    inputs: Vec<GraphPort>,
    outputs: Vec<GraphPort>,
    input_names: BTreeSet<String>,
    output_names: BTreeSet<String>,
    defaults: BTreeMap<String, Value>,
    label: String,
}

impl Interface {
    fn new(graph: &Graph) -> Self {
        let (inputs, outputs) = materialcraft_nodes::graph_interface::graph_ports(graph);
        Self {
            input_names: inputs.iter().map(|p| p.identifier.clone()).collect(),
            output_names: outputs.iter().map(|p| p.identifier.clone()).collect(),
            inputs,
            outputs,
            defaults: graph.exposed.iter().map(|p| (p.id.clone(), graph.input_value(&p.id).unwrap_or(&p.default).clone())).collect(),
            label: graph.display_name().into(),
        }
    }

    fn matches(&self, instance: &GraphInstance) -> bool {
        instance.inputs == self.inputs && instance.outputs == self.outputs && instance.label == self.label && instance.defaults == self.defaults
    }
}

fn keep_connected_ports(
    declared: &[GraphPort],
    names: &BTreeSet<String>,
    previous: &[GraphPort],
    connected: impl Fn(&str) -> bool,
) -> Vec<GraphPort> {
    let mut ports = declared.to_vec();
    let mut added = BTreeSet::new();
    ports.extend(previous.iter().filter(|p| !names.contains(&p.identifier) && connected(&p.identifier) && added.insert(&p.identifier)).cloned());
    ports
}

/// Whether anything in the `used` graphs of the package changed.
fn refresh(package: &mut Package, used: &BTreeSet<usize>, sources: &Sources) -> bool {
    let updates = changed_instances(package, used, sources);
    let mut changed = !updates.is_empty();
    for (graph, node, instance) in updates {
        if let Some(node) = package.graphs.get_mut(graph).and_then(|graph| graph.nodes.get_mut(node)) {
            node.instance = Some(instance);
        }
    }

    let calls = |graph: &Graph| graph.functions().any(|f| f.nodes.iter().any(|n| n.instance.is_some()));
    if !used.iter().filter_map(|&index| package.graphs.get(index)).any(calls) {
        return changed;
    }
    let local = package.clone();
    let mut resolver = materialcraft_nodes::function::InstanceResolver::new(&local, sources);
    for function in package
        .graphs
        .iter_mut()
        .enumerate()
        .filter(|(index, graph)| used.contains(index) && calls(graph))
        .flat_map(|(_, graph)| graph.functions_mut())
    {
        if function.nodes.iter().any(|node| node.instance.is_some()) {
            let previous = function.clone();
            resolver.resolve(function);
            changed |= *function != previous;
        }
    }

    changed
}

/// The instances that differ from the graphs they use, by graph and node.
fn changed_instances(package: &Package, used: &BTreeSet<usize>, sources: &Sources) -> Vec<(usize, usize, GraphInstance)> {
    let mut declared = BTreeMap::new();
    let mut updates = Vec::new();
    for (graph_index, owner) in used.iter().filter_map(|&index| Some((index, package.graphs.get(index)?))) {
        // Most instances only use current ports. Index wires on demand for removed sockets.
        let incoming = OnceCell::<BTreeSet<_>>::new();
        let outgoing = OnceCell::<BTreeSet<_>>::new();
        for (node_index, node) in owner.nodes.iter().enumerate() {
            let (file, name) = match &node.instance {
                Some(instance) => (instance.package.as_str(), instance.graph.as_str()),
                None if node.def == "graph_instance"
                    && let Some(Value::Text(name)) = node.params.get("graph") =>
                {
                    ("", name.as_str())
                }
                None => continue,
            };
            let interface = declared.entry((file, name)).or_insert_with(|| {
                let source = if file.is_empty() { Some(package) } else { sources.get(file).map(AsRef::as_ref) };
                source.and_then(|p| p.graph_by_name(name)).filter(|(_, g)| g.function.is_none()).map(|(_, graph)| Interface::new(graph))
            });
            let Some(interface) = interface else { continue };
            let old = node.instance.as_ref();
            if old.is_some_and(|instance| interface.matches(instance)) {
                continue;
            }
            let inputs = keep_connected_ports(&interface.inputs, &interface.input_names, old.map_or(&[], |i| i.inputs.as_slice()), |port| {
                incoming.get_or_init(|| owner.connections.iter().map(|wire| (wire.to, wire.to_port.as_str())).collect()).contains(&(node.id, port))
            });
            let outputs = keep_connected_ports(&interface.outputs, &interface.output_names, old.map_or(&[], |i| i.outputs.as_slice()), |port| {
                outgoing
                    .get_or_init(|| owner.connections.iter().map(|wire| (wire.from, wire.from_port.as_str())).collect())
                    .contains(&(node.id, port))
            });
            let instance = GraphInstance {
                package: file.into(),
                graph: name.into(),
                label: interface.label.clone(),
                defaults: interface.defaults.clone(),
                inputs,
                outputs,
            };
            if old != Some(&instance) {
                updates.push((graph_index, node_index, instance));
            }
        }
    }
    updates
}

#[cfg(test)]
#[path = "links.test.rs"]
mod tests;
