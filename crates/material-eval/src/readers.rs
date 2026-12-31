use crate::{Cooked, NodeOutput, Options, cook_reuse::CookReuse, prepared_graph::PreparedGraph};
use materialcraft_core::NodeId;
use std::collections::BTreeMap;

/// Consumers are counted after pruning. An image that no unfinished node reads is dropped.
#[derive(Default)]
pub(crate) struct Readers {
    counts: BTreeMap<NodeId, usize>,
    retained_bytes: usize,
}

impl Readers {
    pub fn new(graph: &PreparedGraph<'_>, options: &Options<'_>) -> Self {
        let mut counts = BTreeMap::new();
        if let Some(roots) = &options.only {
            for &id in &graph.order {
                counts.entry(id).or_default();
                for edge in graph.dependencies(id) {
                    *counts.entry(edge.from).or_default() += 1;
                }
            }
            for root in roots {
                counts.remove(root);
            }
        }
        Self { counts, ..Self::default() }
    }

    pub fn finish(&mut self, graph: &PreparedGraph<'_>, id: NodeId, cooked: &mut Cooked, reuse: &CookReuse) {
        if self.counts.is_empty() {
            return;
        }
        for edge in graph.dependencies(id) {
            let Some(left) = self.counts.get_mut(&edge.from) else { continue };
            *left -= 1;
            if *left == 0 {
                self.retire(edge.from, cooked, reuse);
            }
        }
        if self.counts.get(&id) == Some(&0) {
            self.retire(id, cooked, reuse);
        }
    }

    fn retire(&mut self, id: NodeId, cooked: &mut Cooked, reuse: &CookReuse) {
        let Some(result) = cooked.nodes.get(&id) else { return };
        if result.error.is_some() {
            return;
        }

        // Stage small results for history, but never hold more retired images than history could admit
        let bytes = result.outputs.iter().flat_map(NodeOutput::planes).map(|image| crate::expandable_plane::allocation(image).1);
        let retained = bytes.fold(self.retained_bytes, usize::saturating_add);
        if retained <= reuse.history_limit {
            self.retained_bytes = retained;
            return;
        }

        reuse.release(result.key);
        cooked.nodes.remove(&id);
    }
}
