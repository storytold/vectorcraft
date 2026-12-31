use crate::NodeResult;
use craft_texture::Image;
use materialcraft_core::NodeId;
use std::collections::BTreeMap;

/// Results of a cook, by node
#[derive(Clone, Debug, Default)]
pub struct Cooked {
    /// Derived planes for packed graph outputs. Shared while these cooked pixels are retained.
    pub material_planes: BTreeMap<(NodeId, &'static str), Result<crate::NodeOutput, String>>,
    pub nodes: BTreeMap<NodeId, NodeResult>,
    /// The failing graph driver, including when the graph has no nodes to carry the error.
    pub graph_base_error: Option<(materialcraft_core::BaseParameter, String)>,
    /// Authored Parent Size when these pixels were generated
    pub parent_size: Option<[u32; 2]>,
    /// Completed device operations across this graph and its instances, excluding cache hits.
    pub gpu_work: crate::GpuWork,
    pub preview_cache: crate::PreviewCache,
    pub preview_source: Option<std::sync::Arc<crate::PreviewSource>>,
    pub preview_plan: Option<std::sync::Arc<crate::PreviewPlan>>,
    pub preview_sampling: Option<std::sync::Arc<crate::PreviewSampling>>,
    /// Total wall time of the cook in milliseconds
    pub ms: f32,
    pub cancelled: bool,
    /// Previous kernel costs retained by cache hits for this graph.
    pub scheduling_ms: BTreeMap<NodeId, f32>,
}

impl Cooked {
    /// Host memory held by extracted preview channels, once per distinct component mask.
    pub fn material_bytes(&self) -> usize {
        self.material_planes.values().filter_map(|plane| plane.as_ref().ok()?.ready_image()).map(|image| crate::expandable_plane::allocation(image).1).sum()
    }

    /// Measured work for scheduling a subsequent cook. A cache hit has no kernel time.
    pub fn node_times(&self) -> BTreeMap<NodeId, f32> {
        self.scheduling_ms
            .iter()
            .map(|(id, ms)| (*id, *ms))
            .chain(self.nodes.iter().filter(|(_, node)| node.ms > 0.0).map(|(id, node)| (*id, node.ms)))
            .collect()
    }

    /// Output `port` of node `id`
    pub fn image(&self, id: NodeId, port: usize) -> Option<&Image> {
        self.nodes.get(&id).and_then(|result| result.outputs.get(port)).and_then(crate::NodeOutput::as_image)
    }

    pub fn value(&self, id: NodeId, port: usize) -> Option<&materialcraft_core::Value> {
        self.nodes.get(&id).and_then(|result| result.outputs.get(port)).and_then(crate::NodeOutput::as_value)
    }
}
