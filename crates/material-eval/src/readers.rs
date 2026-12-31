use crate::{Cooked, NodeOutput, Options, cook_reuse::CookReuse, prepared_graph::PreparedGraph};
use materialcraft_core::NodeId;
use std::collections::BTreeMap;

/// Consumers are counted after pruning. With parallel branches only a completed
/// consumer decrements its inputs, under the same lock as publication of its result.
#[derive(Default)]
pub(crate) struct Readers {
    counts: BTreeMap<NodeId, usize>,
    retained_host_bytes: usize,

    // Estimated cost of rebuilding the input chain up to the nearest retained cut
    cost: BTreeMap<NodeId, f64>,
    consumers: BTreeMap<NodeId, usize>,
}

impl Readers {
    pub fn new(graph: &PreparedGraph<'_>, options: &Options<'_>) -> Self {
        let mut counts = BTreeMap::new();
        if options.editor.is_some() || options.replay || (options.depth > 0 && options.only.is_some()) {
            for &id in &graph.order {
                counts.entry(id).or_default();
                for edge in graph.dependencies(id) {
                    *counts.entry(edge.from).or_default() += 1;
                }
            }
            if let Some(roots) = &options.only
                && !(options.replay && options.observer.is_some())
            {
                for root in roots {
                    counts.remove(root);
                }
            }
        }
        let consumers = if options.editor.is_some() { counts.clone() } else { BTreeMap::new() };
        Self { counts, consumers, ..Self::default() }
    }

    pub fn finish(&mut self, graph: &PreparedGraph<'_>, options: &Options<'_>, id: NodeId, cooked: &mut Cooked, reuse: &CookReuse) {
        if self.counts.is_empty() {
            return;
        }
        for edge in graph.dependencies(id) {
            let Some(left) = self.counts.get_mut(&edge.from) else { continue };
            *left -= 1;
            if *left == 0 {
                self.retire(options, edge.from, cooked, reuse);
            }
        }
        if let Some(editor) = &options.editor {
            let measured = cooked.nodes.get(&id).map_or(0.0, |node| node.gpu.as_ref().and_then(|stats| stats.device_pass_ms).map_or(node.ms, |ms| ms as f32));
            let previous = options.observer.and_then(|o| o.previous_ms.get(&id)).copied().unwrap_or_default();
            let own = if measured > 0.0 { measured } else { previous };

            // Speculative inputs can disappear at the next admission, so keep counting their rebuild cost
            let upstream = graph
                .dependencies(id)
                .map(|edge| {
                    if self.counts.get(&edge.from) == Some(&0)
                        && !editor.spare_inputs.contains_key(&edge.from)
                        && cooked.nodes.get(&edge.from).is_some_and(|node| !node.outputs.iter().any(NodeOutput::is_thumbnail))
                    {
                        return 0.0;
                    }
                    let split = self.consumers.get(&edge.from).copied().unwrap_or(1).max(1);
                    self.cost.get(&edge.from).copied().unwrap_or_default() / split as f64
                })
                .sum::<f64>();
            self.cost.insert(id, f64::from(own.max(0.01)) + upstream);
        }
        if self.counts.get(&id) == Some(&0) {
            self.retire(options, id, cooked, reuse);
        }
    }

    fn retire(&mut self, options: &Options<'_>, id: NodeId, cooked: &mut Cooked, reuse: &CookReuse) {
        let Some(result) = cooked.nodes.get_mut(&id) else { return };
        if result.error.is_some() {
            return;
        }

        if let Some(editor) = &options.editor {
            if !editor.pinned.contains(&id) {
                for port in 0..result.outputs.len() {
                    let output = &result.outputs[port];
                    if !matches!(output, NodeOutput::Device(_))
                        && !self.retain_host(std::iter::once(output), reuse.history_limit)
                        && editor.source.compact_host(id, port, result, options.cancel)
                    {
                        reuse.release(result.key);
                    }
                }
            }

            crate::PreviewCache::retire(cooked, editor, id, self.cost.get(&id).copied().unwrap_or_default(), reuse);
            return;
        }

        // Nested graphs only return requested roots. Stage small CPU results for
        // history, but never hold more retired host images than history could admit
        if !options.replay
            && !result.outputs.iter().any(|port| matches!(port, NodeOutput::Device(_) | NodeOutput::DeviceValue(_)))
            && self.retain_host(result.outputs.iter(), reuse.history_limit)
        {
            return;
        }

        reuse.release(result.key);
        cooked.nodes.remove(&id);
    }

    fn retain_host<'a>(&mut self, outputs: impl Iterator<Item = &'a NodeOutput>, limit: usize) -> bool {
        let bytes = outputs.flat_map(NodeOutput::planes).map(|image| crate::expandable_plane::allocation(image).1);
        let retained = bytes.fold(self.retained_host_bytes, usize::saturating_add);
        if retained > limit {
            return false;
        }

        self.retained_host_bytes = retained;
        true
    }
}
