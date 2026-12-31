use materialcraft_core::{GraphPortMetadata, Value};

pub(super) struct InputBridge {
    pub identifier: String,
    pub type_code: u32,
    pub metadata: std::sync::Arc<GraphPortMetadata>,
    pub primary: bool,
    pub default: Value,
    /// Label, description, group and user data, empty when the file has none
    pub texts: [String; 4],
}
