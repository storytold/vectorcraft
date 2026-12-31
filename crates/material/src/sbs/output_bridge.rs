use materialcraft_core::GraphPortMetadata;

#[derive(Clone)]
pub(super) struct OutputBridge {
    pub(super) identifier: String,
    pub(super) metadata: std::sync::Arc<GraphPortMetadata>,
    pub(super) channels: u32,
    pub(super) texts: [String; 4],
    pub(super) format: u32,
    pub(super) mipmaps: u32,
}

impl Default for OutputBridge {
    fn default() -> Self {
        Self { identifier: "output".into(), metadata: Default::default(), channels: 1, texts: Default::default(), format: 0, mipmaps: 0 }
    }
}
