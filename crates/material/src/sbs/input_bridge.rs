use materialcraft_core::{GraphPortMetadata, Value};

pub(super) struct InputBridge {
    pub(super) identifier: String,
    pub(super) type_code: u32,
    pub(super) metadata: std::sync::Arc<GraphPortMetadata>,
    pub(super) primary: bool,
    pub(super) default: Value,
    /// Label, description, group and user data, empty when the file has none
    pub(super) texts: [String; 4],
}
