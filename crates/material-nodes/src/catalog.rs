use crate::NodeDefinition;
use std::sync::OnceLock;

/// Every node definition, in library order
pub fn catalog() -> &'static [NodeDefinition] {
    static CAT: OnceLock<Vec<NodeDefinition>> = OnceLock::new();
    CAT.get_or_init(crate::atomic::defs)
}

pub fn find(id: &str) -> Option<&'static NodeDefinition> {
    catalog().iter().find(|d| d.id == id)
}
