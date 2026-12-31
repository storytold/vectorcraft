//! Content fingerprints for nested instances in one immutable cook
use crate::cache_key::{hash_of, resource_parameter};
use materialcraft_core::{Package, Value};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

type Key = (usize, usize, usize);

#[derive(Default)]
pub(crate) struct GraphDigests {
    subtrees: HashMap<Key, u64>,
    independent: HashSet<Key>,
    #[cfg(test)]
    pub(crate) bodies_hashed: usize,
}

impl GraphDigests {
    pub(crate) fn independent_of_context(&self, registry: &Package, source: &Package, index: usize) -> bool {
        self.independent.contains(&(std::ptr::from_ref(registry) as usize, std::ptr::from_ref(source) as usize, index))
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, registry: &Package, source: &Package, root_index: usize) -> u64 {
        self.get_cached(registry, source, root_index, None)
    }

    pub(crate) fn get_cached(
        &mut self,
        registry: &Package,
        source: &Package,
        root_index: usize,
        history: Option<&std::sync::Mutex<crate::Cache>>,
    ) -> u64 {
        let key = |package: &Package, index| (std::ptr::from_ref(registry) as usize, std::ptr::from_ref(package) as usize, index);
        let root = key(source, root_index);
        if let Some(hash) = self.subtrees.get(&root) {
            return *hash;
        }

        // Finish each reachable body once, then walk reversed edges in decreasing finish order.
        // Each group is one strongly connected component, including singleton acyclic bodies.
        let mut bodies = HashMap::new();
        let mut stable = HashSet::new();
        let mut reverse = HashMap::<Key, Vec<Key>>::new();
        let mut finished = Vec::new();
        let mut pending = vec![(source, root_index, false)];
        while let Some((package, index, finish)) = pending.pop() {
            let id = key(package, index);
            if finish {
                finished.push(id);
                continue;
            }
            if self.subtrees.contains_key(&id) || bodies.contains_key(&id) {
                continue;
            }
            #[cfg(test)]
            {
                self.bodies_hashed += 1;
            }
            let (local, children) = graph_parts(registry, package, index, history);

            // Unknown kernels, unresolved calls and cycles retain the full caller context
            if package.graphs.get(index).is_some_and(context_independent) {
                stable.insert(id);
            }
            let edges: Vec<_> = children.iter().map(|&(p, i)| key(p, i)).collect();
            for &child in &edges {
                reverse.entry(child).or_default().push(id);
            }
            bodies.insert(id, (local, edges));
            pending.push((package, index, true));
            pending.extend(children.into_iter().rev().map(|(p, i)| (p, i, false)));
        }

        let mut visited = HashSet::new();
        let mut components = Vec::new();
        for id in finished.into_iter().rev() {
            if !visited.insert(id) {
                continue;
            }
            let mut component = Vec::new();
            let mut todo = vec![id];
            while let Some(next) = todo.pop() {
                component.push(next);
                todo.extend(reverse.remove(&next).into_iter().flatten().filter(|&p| visited.insert(p)));
            }
            components.push(component);
        }
        for members in components.into_iter().rev() {
            let mut parts: Vec<_> = members
                .iter()
                .map(|id| {
                    let (local, children) = &bodies[id];
                    let edges: Vec<_> = children
                        .iter()
                        .map(|child| match self.subtrees.get(child) {
                            Some(hash) => (false, *hash),
                            None => (true, bodies[child].0),
                        })
                        .collect();
                    hash_of(&(local, edges))
                })
                .collect();
            parts.sort_unstable();
            let component = hash_of(&parts);
            for member in members {
                if stable.contains(&member) && bodies[&member].1.iter().all(|child| self.independent.contains(child)) {
                    self.independent.insert(member);
                }
                self.subtrees.insert(member, hash_of(&(component, bodies[&member].0)));
            }
        }
        self.subtrees[&root]
    }
}

fn context_independent(graph: &materialcraft_core::Graph) -> bool {
    let dynamic = |name: &str| matches!(name, "$randomseed" | "$time" | "$normalformat" | "$uvtile");
    graph.nodes.iter().all(|node| {
        (matches!(node.def.as_str(), "graph_instance" | "pixel_processor" | "value_processor") || crate::cache_key::seed_independent(&node.def))
            && !node.bindings.values().any(|name| dynamic(name))
            && !(node.def == "input_value" && dynamic(&crate::identifier(node)))
    }) && graph.functions().all(|function| {
        function.nodes.iter().all(|op| op.instance.is_none() && op.op != "rand" && !crate::cache_key::variable_read(op).is_some_and(dynamic))
    })
}

fn graph_parts<'a>(
    registry: &'a Package,
    package: &'a Package,
    index: usize,
    history: Option<&std::sync::Mutex<crate::Cache>>,
) -> (u64, Vec<(&'a Package, usize)>) {
    let mut hasher = DefaultHasher::new();
    let mut dependencies = Vec::new();
    let Some(graph) = package.graphs.get(index) else { return (hasher.finish(), dependencies) };

    index.hash(&mut hasher);
    crate::graph_digest::fingerprint(graph, history).hash(&mut hasher);
    for (id, resource_name) in &graph.input_images {
        package.resource(resource_name).map(|resource| resource.bytes.content_hash()).hash(&mut hasher);
        id.hash(&mut hasher);
        graph.input_images_linear.contains(id).hash(&mut hasher);
    }

    for instance in graph.functions().flat_map(|function| &function.nodes).filter_map(|node| node.instance.as_ref()) {
        serde_json::to_string(&instance.defaults).unwrap_or_default().hash(&mut hasher);
        let source = if instance.package.is_empty() { Some(package) } else { registry.dependencies.get(&instance.package).map(AsRef::as_ref) };
        if let Some(source) = source
            && let Some((index, _)) = source.graph_by_name(&instance.graph)
        {
            dependencies.push((source, index));
        }
    }

    for node in &graph.nodes {
        let parameter = resource_parameter(node);
        if node.bindings.contains_key(parameter) || node.functions.contains_key(parameter) {
            // The caller may select another package resource when this instance runs
            for resource in &package.resources {
                resource.name.hash(&mut hasher);
                resource.bytes.content_hash().hash(&mut hasher);
            }
        } else if let Some(Value::Text(name)) = node.params.get(parameter) {
            package.resource(name).map(|resource| resource.bytes.content_hash()).hash(&mut hasher);
        }
        if node.def == "graph_instance"
            && let Some((source, index, _)) = crate::graph_instance::resolve(registry, package, node)
        {
            dependencies.push((source, index));
        }
    }
    (hasher.finish(), dependencies)
}
