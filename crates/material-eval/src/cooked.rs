use crate::NodeResult;
use craft_texture::Image;
use materialcraft_core::NodeId;
use std::collections::BTreeMap;

/// Results of a cook, by node
#[derive(Clone, Debug, Default)]
pub struct Cooked {
    pub nodes: BTreeMap<NodeId, NodeResult>,
    /// The failing graph driver, including when the graph has no nodes to carry the error.
    pub graph_base_error: Option<(materialcraft_core::BaseParameter, String)>,
    pub canceled: bool,
}

impl Cooked {
    /// Output `port` of node `id`
    pub fn image(&self, id: NodeId, port: usize) -> Option<&Image> {
        self.nodes.get(&id).and_then(|result| result.outputs.get(port)).and_then(crate::NodeOutput::as_image)
    }

    pub fn value(&self, id: NodeId, port: usize) -> Option<&materialcraft_core::Value> {
        self.nodes.get(&id).and_then(|result| result.outputs.get(port)).and_then(crate::NodeOutput::as_value)
    }
}
