use crate::{Port, ports::cook_ports};
use materialcraft_core::{BaseParameter, Connection, Graph, GraphIndex, NodeId, Package};
use std::collections::{BTreeMap, BTreeSet};

/// Port definitions resolved once for a cook, alongside borrowed graph lookups
pub(crate) struct PreparedGraph<'a> {
    pub index: GraphIndex<'a>,
    pub order: Vec<NodeId>,
    pub parent_base: crate::resolved_base_parameters::ResolvedBaseParameters,
    pub base_error: Option<(BaseParameter, String)>,
    pub probed_switches: bool,
    // An inactive picture can still supply the primary input's drawing properties
    pub inactive: BTreeMap<NodeId, (&'a Connection, crate::ResolvedBaseParameters)>,
    instance_primaries: BTreeMap<NodeId, String>,
    ports: BTreeMap<NodeId, (Vec<Port>, Vec<Port>)>,
}

impl<'a> PreparedGraph<'a> {
    pub fn new(package: &Package, graph: &'a Graph, options: &crate::Options<'_>, variables: &BTreeMap<String, materialcraft_core::Value>) -> Self {
        let index = GraphIndex::new(graph);
        let needed = options.only.as_deref().map(|roots| index.required_nodes(roots));
        let order: Vec<_> = index.topo_order().into_iter().filter(|id| needed.as_ref().is_none_or(|needed| needed.contains(id))).collect();
        Self::prepare(package, graph, options, variables, index, order, false)
    }

    pub fn changed(
        package: &Package,
        graph: &'a Graph,
        options: &crate::Options<'_>,
        variables: &BTreeMap<String, materialcraft_core::Value>,
        order: Vec<NodeId>,
    ) -> Self {
        Self::prepare(package, graph, options, variables, GraphIndex::new(graph), order, true)
    }

    fn prepare(
        package: &Package,
        graph: &'a Graph,
        options: &crate::Options<'_>,
        variables: &BTreeMap<String, materialcraft_core::Value>,
        index: GraphIndex<'a>,
        order: Vec<NodeId>,
        incremental: bool,
    ) -> Self {
        let mut ports = BTreeMap::new();
        let mut instance_primaries = BTreeMap::new();
        let mut resolve = |id| {
            if let Some(node) = index.node(id) {
                ports.entry(id).or_insert_with(|| {
                    if node.def == "graph_instance"
                        && let Some((_, _, source)) = crate::graph_instance::resolve(options.registry.unwrap_or(package), package, node)
                        && let Some(input) = crate::ports::instance_primary(source)
                    {
                        instance_primaries.insert(id, input.to_owned());
                    }

                    cook_ports(package, node, index.incoming(id).iter().copied())
                });
            }
        };
        for &id in &order {
            resolve(id);

            // A changed consumer needs its clean producer's output layout
            if incremental {
                for edge in index.incoming(id) {
                    resolve(edge.from);
                }
            }
        }

        let mut parent_base = crate::resolved_base_parameters::ResolvedBaseParameters::graph(graph, options);
        let base_error = parent_base
            .evaluate_graph_size(graph, options, variables)
            .map_err(|error| (BaseParameter::OutputSize, error))
            .and_then(|()| parent_base.evaluate_graph_seed(graph, options, variables).map_err(|error| (BaseParameter::RandomSeed, error)))
            .err();

        Self { index, order, ports, instance_primaries, parent_base, base_error, probed_switches: false, inactive: BTreeMap::new() }
    }

    pub fn use_device(&self, package: &Package, graph: &Graph, options: &crate::Options<'_>, executor: &dyn materialcraft_nodes::atomic::BlurExecutor) -> bool {
        let (w, h) = crate::node_size::limit(self.parent_base.size, options.max_size);
        let pixels = u64::from(w) * u64::from(h);

        // An incremental edit must keep the original device decision for the whole graph
        let entire = options.session.is_some();
        let mut passes = if entire { graph.nodes.len() } else { self.order.len() } as u64;
        if executor.accepts_graph(pixels.saturating_mul(passes)) {
            return true;
        }

        for node in &graph.nodes {
            if node.def == "graph_instance" && (entire || self.ports.contains_key(&node.id)) {
                if node.instance.as_ref().is_some_and(|instance| !instance.package.is_empty()) {
                    return true;
                }

                if let Some((_, _, child)) = crate::graph_instance::resolve(package, package, node) {
                    passes = passes.saturating_add(child.nodes.len() as u64);
                }
            }
        }
        executor.accepts_graph(pixels.saturating_mul(passes))
    }

    pub fn image_edge(&self, id: NodeId, port: &str) -> Option<&'a Connection> {
        self.index.input_of(id, port).filter(|edge| self.inactive.get(&id).is_none_or(|(unused, _)| unused.to_port != edge.to_port))
    }

    pub fn dependencies(&self, id: NodeId) -> impl Iterator<Item = &'a Connection> {
        let unused = self.inactive.get(&id);
        self.index.incoming(id).iter().copied().filter(move |edge| unused.is_none_or(|(inactive, _)| inactive.to_port != edge.to_port))
    }

    /// Finish long input chains first, keeping independent full-resolution intermediates out of each other's way.
    pub fn group_dependencies(&mut self, nested: bool) {
        let mut rank = BTreeMap::new();
        for &id in &self.order {
            let before = self.dependencies(id).filter_map(|edge| rank.get(&edge.from)).copied().max().unwrap_or(0usize);

            // A reference holds its arguments and all requested outputs until return
            // Finish wider operations early so their inputs can retire before a sibling starts
            let weight = if nested { self.dependencies(id).count().max(1) } else { 1 };
            rank.insert(id, before.saturating_add(weight));
        }

        if nested {
            self.order.sort_by_key(|id| rank.get(id));
        }

        // Visit only this cook's pruned or dirty nodes, starting from the sinks
        let mut seen = BTreeSet::new();
        let mut stack = Vec::new();
        let mut order = Vec::with_capacity(self.order.len());
        for &root in self.order.iter().rev() {
            stack.push((root, false));
            while let Some((id, ready)) = stack.pop() {
                if ready {
                    order.push(id);
                    continue;
                }
                if !seen.insert(id) {
                    continue;
                }

                stack.push((id, true));
                let start = stack.len();
                stack.extend(self.dependencies(id).filter(|edge| rank.contains_key(&edge.from)).map(|edge| (edge.from, false)));
                stack[start..].sort_by_key(|(parent, _)| rank.get(parent));
            }
        }
        self.order = order;
    }

    pub fn required_nodes(&self, roots: &[NodeId]) -> BTreeSet<NodeId> {
        if self.inactive.is_empty() {
            return self.index.required_nodes(roots);
        }
        let mut needed = BTreeSet::new();
        let mut pending = roots.to_vec();
        while let Some(id) = pending.pop() {
            if needed.insert(id) {
                pending.extend(self.dependencies(id).map(|edge| edge.from));
            }
        }
        needed
    }

    pub fn primary_input(&self, id: NodeId) -> Option<&str> {
        let node = self.index.node(id)?;
        if node.def == "graph_instance" {
            return self.instance_primaries.get(&id).map(String::as_str);
        }
        let definition = materialcraft_nodes::find(&node.def)?;
        if node.disabled { definition.bypass_input } else { definition.primary_input }
    }

    pub fn input_base(&self, id: NodeId, cooked: &crate::Cooked) -> Option<crate::ResolvedBaseParameters> {
        let node = self.index.node(id)?;
        let definition = materialcraft_nodes::find(&node.def);
        let primary = self.primary_input(id);
        let mut base = self
            .ports(id)
            .0
            .iter()
            .filter(|port| port.kind != materialcraft_nodes::PortKind::Value && primary.is_none_or(|primary| port.id == primary))
            .find_map(|port| self.source_base(id, &port.id, cooked))?;

        // Only bypassed generators take their image dimensions from the input
        if !node.disabled && definition.is_some_and(|definition| definition.generator) {
            base.size = self.parent_base.size;
            base.size_underflow = self.parent_base.size_underflow;
            base.scales_with_parent = self.parent_base.scales_with_parent;
            base.parent_extent = self.parent_base.parent_extent;
            base.dynamic_size = self.parent_base.dynamic_size;
            base.bound_size = self.parent_base.bound_size;
        }

        Some(base)
    }

    pub fn source_base(&self, id: NodeId, port: &str, cooked: &crate::Cooked) -> Option<crate::ResolvedBaseParameters> {
        if let Some((edge, base)) = self.inactive.get(&id)
            && edge.to_port == port
        {
            return Some(*base);
        }
        let edge = self.index.input_of(id, port)?;
        let index = self.ports(edge.from).1.iter().position(|output| output.id == edge.from_port)?;
        cooked.nodes.get(&edge.from)?.output_base(index)
    }

    pub fn ports(&self, id: NodeId) -> (&[Port], &[Port]) {
        self.ports.get(&id).map_or((&[], &[]), |(inputs, outputs)| (inputs.as_slice(), outputs.as_slice()))
    }
}
