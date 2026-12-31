use crate::{Error, Limits};
use materialcraft_core::{Graph, GraphInstance, Package, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// How large a graph is with all the graphs it uses and all the functions it calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GraphSize {
    nodes: u64,
    levels: u32,
}

impl GraphSize {
    fn add(&mut self, used: Self) {
        self.nodes = self.nodes.saturating_add(used.nodes);
        self.levels = self.levels.max(used.levels + 1);
    }
}

/// Graphs by the path of their package in `Package::dependencies`. The path of the file itself is empty.
pub(crate) type UsedGraphs = BTreeMap<String, BTreeSet<usize>>;

type GraphKey = (*const Package, usize);

/// Counts graphs of a file against the limits, before they are linked or drawn.
pub(crate) struct GraphSizes<'a> {
    root: &'a Package,
    limits: &'a Limits,
    /// `None` while the graph is being counted.
    counted: HashMap<GraphKey, Option<GraphSize>>,
}

impl<'a> GraphSizes<'a> {
    pub(crate) fn new(root: &'a Package, limits: &'a Limits) -> Self {
        Self { root, limits, counted: HashMap::new() }
    }

    /// Fail when the graph is over a limit.
    pub(crate) fn check(&mut self, index: usize) -> Result<GraphSize, Error> {
        let levels = self.limits.levels.min(materialcraft_eval::MAX_DEPTH);
        let mut added = Vec::new();
        let result = self.count(self.root, index, levels, &mut added).and_then(|size| {
            let size = size.ok_or(Error::TooDeep)?;
            if size.nodes > self.limits.nodes {
                return Err(Error::TooManyNodes { nodes: size.nodes, limit: self.limits.nodes });
            }
            Ok(size)
        });
        if result.is_err() {
            // A failed walk can leave unfinished counts and counts that skipped a recursive call.
            for key in added {
                self.counted.remove(&key);
            }
        }
        result
    }

    /// The accepted graphs, the graphs they use and the functions they call.
    pub(crate) fn used(&self) -> UsedGraphs {
        let dependencies = self.root.dependencies.iter().map(|(path, package)| (path.as_str(), package.as_ref()));
        let mut paths = HashMap::<_, Vec<_>>::new();
        for (path, package) in dependencies.chain([("", self.root)]) {
            paths.entry(std::ptr::from_ref(package)).or_default().push(path);
        }
        let mut used = UsedGraphs::new();
        for (package, index) in self.counted.keys() {
            for path in paths.get(package).into_iter().flatten() {
                used.entry((*path).to_owned()).or_default().insert(*index);
            }
        }
        used
    }

    /// `left` is the number of levels that this graph may still have, which also ends the recursion. `None` when the
    /// graph is being counted already, because it uses itself.
    fn count(&mut self, package: &'a Package, index: usize, left: u32, added: &mut Vec<GraphKey>) -> Result<Option<GraphSize>, Error> {
        let key = (std::ptr::from_ref(package), index);
        match self.counted.get(&key) {
            Some(Some(size)) => return if size.levels <= left { Ok(Some(*size)) } else { Err(Error::TooDeep) },
            Some(None) => return Ok(None),
            None => {}
        }
        let left = left.checked_sub(1).ok_or(Error::TooDeep)?;
        let graph = package.graph(index).map_err(|error| Error::Graph(error.to_string()))?;
        self.counted.insert(key, None);
        added.push(key);
        let mut size = GraphSize { nodes: own_nodes(graph), levels: 1 };
        for node in graph.nodes.iter().filter(|node| node.def == "graph_instance") {
            let Some((package, index, _)) = materialcraft_eval::instanced_graph(self.root, package, node) else { continue };
            size.add(self.count(package, index, left, added)?.ok_or(Error::TooDeep)?);
        }
        for call in graph.functions().flat_map(|function| &function.nodes).filter_map(|node| node.instance.as_ref()) {
            let Some((package, index)) = called_function(self.root, package, call) else { continue };
            // A function that calls itself has no value. The error belongs to the node that reads it.
            if let Some(called) = self.count(package, index, left, added)? {
                size.add(called);
            }
        }
        self.counted.insert(key, Some(size));
        Ok(Some(size))
    }
}

fn called_function<'a>(root: &'a Package, current: &'a Package, call: &GraphInstance) -> Option<(&'a Package, usize)> {
    let package = if call.package.is_empty() { current } else { root.dependencies.get(&call.package)?.as_ref() };
    let (index, graph) = package.graph_by_name(&call.graph)?;
    graph.function.is_some().then_some((package, index))
}

fn own_nodes(graph: &Graph) -> u64 {
    let patterns = graph.nodes.iter().flat_map(|node| node.params.values()).map(|value| match value {
        Value::PatternGraph(pattern) => pattern.nodes.len(),
        _ => 0,
    });
    (graph.nodes.len() + graph.functions().map(|function| function.nodes.len()).sum::<usize>() + patterns.sum::<usize>()) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use materialcraft_core::FunctionGraph;
    use std::sync::Arc;

    fn check(package: &Package, limits: &Limits) -> Result<GraphSize, Error> {
        GraphSizes::new(package, limits).check(0)
    }

    /// A package of graphs where each graph uses the next one twice.
    fn chain(graphs: usize) -> Package {
        let mut package = Package::new("chain");
        for index in 0..graphs {
            let mut graph = Graph::new(&format!("g{index}"));
            graph.add_node("uniform", [0.0; 2]);
            for _ in 0..2 {
                let id = graph.add_node("graph_instance", [0.0; 2]);
                graph.node_mut(id).unwrap().params.insert("graph".into(), Value::Text(format!("g{}", index + 1)));
            }
            package.graphs.push(graph);
        }
        package
    }

    /// A function graph with one call of each of these functions of the same package.
    fn calls(name: &str, called: &[&str]) -> Graph {
        let mut function = FunctionGraph::default();
        for name in called {
            function.output = Some(function.add("instance", &[], None));
            let instance = GraphInstance {
                label: String::new(),
                package: String::new(),
                graph: (*name).into(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                defaults: BTreeMap::new(),
            };
            function.nodes.last_mut().unwrap().instance = Some(instance);
        }
        let mut graph = Graph::new(name);
        graph.function = Some(function);
        graph
    }

    #[test]
    fn a_graph_counts_once_for_each_use() {
        assert_eq!(check(&chain(3), &Limits::default()).unwrap(), GraphSize { nodes: 21, levels: 3 });
        let error = check(&chain(60), &Limits::default()).unwrap_err();
        assert!(matches!(error, Error::TooManyNodes { limit: 1_000_000, .. }), "{error:?}");
    }

    #[test]
    fn a_called_function_counts_once_for_each_call() {
        let mut package = Package::new("calls");
        package.graphs.extend([calls("top", &["middle", "middle", "missing"]), calls("middle", &["leaf"]), calls("leaf", &["leaf"])]);
        assert_eq!(check(&package, &Limits::default()).unwrap(), GraphSize { nodes: 3 + 2 * (1 + 1), levels: 3 });
        assert!(matches!(check(&package, &Limits { levels: 2, ..Limits::default() }), Err(Error::TooDeep)));
    }

    #[test]
    fn used_graphs_are_listed_by_package() {
        let mut library = Package::new("library");
        library.graphs.extend([calls("other", &[]), calls("leaf", &[])]);
        let mut package = Package::new("file");
        package.graphs.extend([calls("top", &["middle"]), calls("other", &[]), calls("middle", &["leaf"])]);
        package.graphs[2].function.as_mut().unwrap().nodes[0].instance.as_mut().unwrap().package = "library".into();
        package.dependencies.insert("library".into(), Arc::new(library));

        let limits = Limits::default();
        let mut sizes = GraphSizes::new(&package, &limits);
        sizes.check(0).unwrap();
        assert_eq!(sizes.used(), UsedGraphs::from([(String::new(), BTreeSet::from([0, 2])), ("library".into(), BTreeSet::from([1]))]));
    }

    #[test]
    fn levels_and_loops_are_refused() {
        let limits = Limits { levels: 4, ..Limits::default() };
        assert!(check(&chain(4), &limits).is_ok());
        assert!(matches!(check(&chain(5), &limits), Err(Error::TooDeep)));

        let mut looped = chain(2);
        let id = looped.graphs[1].add_node("graph_instance", [0.0; 2]);
        looped.graphs[1].node_mut(id).unwrap().params.insert("graph".into(), Value::Text("g0".into()));
        assert!(matches!(check(&looped, &Limits::default()), Err(Error::TooDeep)));
    }

    #[test]
    fn refusing_a_graph_keeps_only_the_accepted_graphs_in_the_memo() {
        let package = chain(4);
        for limits in [Limits { levels: 3, ..Limits::default() }, Limits { nodes: 21, ..Limits::default() }] {
            let mut sizes = GraphSizes::new(&package, &limits);
            sizes.check(3).unwrap();
            assert!(matches!(sizes.check(0), Err(Error::TooDeep | Error::TooManyNodes { .. })));
            assert_eq!(sizes.used(), UsedGraphs::from([(String::new(), BTreeSet::from([3]))]));
            assert_eq!(sizes.check(1).unwrap(), GraphSize { nodes: 21, levels: 3 });
            assert_eq!(sizes.used(), UsedGraphs::from([(String::new(), BTreeSet::from([1, 2, 3]))]));
        }
    }
}
