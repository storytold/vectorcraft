use materialcraft_core::GraphPortMetadata;

#[derive(Clone)]
pub(super) struct OutputBridge {
    pub identifier: String,
    pub metadata: std::sync::Arc<GraphPortMetadata>,
    pub channels: u32,
    pub texts: [String; 4],
    pub format: u32,
    pub mipmaps: u32,
}

impl Default for OutputBridge {
    fn default() -> Self {
        Self { identifier: "output".into(), metadata: Default::default(), channels: 1, texts: Default::default(), format: 0, mipmaps: 0 }
    }
}
