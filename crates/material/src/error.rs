use crate::MAX_SIDE;

/// Why a material file has no maps.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The input exceeds the file byte limit.
    #[error("the file has {bytes} bytes, more than the limit of {limit}")]
    FileTooLarge {
        /// The input length in bytes.
        bytes: u64,
        /// The maximum input length in bytes.
        limit: u64,
    },
    /// The material file could not be read.
    #[error("the file cannot be read: {0}")]
    File(
        /// The reader's error message.
        String,
    ),
    /// A requested dimension is invalid.
    #[error("a side of {0} pixels is not a power of two from 1 to {MAX_SIDE}")]
    Size(
        /// The invalid side in pixels.
        u32,
    ),
    /// The requested graph could not be found.
    #[error("{0}")]
    Graph(
        /// The graph lookup error message.
        String,
    ),
    /// No graph matches the request with a supported image map.
    #[error("the file has no graph with a base color, normal, roughness, metallic, height, ambient occlusion or opacity output")]
    NoMaps,
    /// The graph exceeds the node limit.
    #[error("the graph has {nodes} nodes, more than the limit of {limit}")]
    TooManyNodes {
        /// The node count, including graphs and functions used by the graph.
        nodes: u64,
        /// The maximum node count.
        limit: u64,
    },
    /// The graph exceeds the nesting limit.
    #[error("the graph uses other graphs at too many levels")]
    TooDeep,
    /// Drawing or decoding exceeds the pixel limit.
    #[error("the graph draws more than the limit of {limit} pixels")]
    TooManyPixels {
        /// The maximum number of pixels allowed.
        limit: u64,
    },
    /// The graph could not produce its maps.
    #[error("the graph cannot be drawn: {0}")]
    Draw(
        /// The drawing error and any picture decoding messages.
        String,
    ),
    /// The caller canceled the drawing.
    #[error("canceled")]
    Canceled,
}
