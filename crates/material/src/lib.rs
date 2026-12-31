//! Reads `.sbs` and `.mcraft` material graph files and draws the maps of a graph on the CPU.
#![doc(test(attr(forbid(unsafe_code))))]
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod dds_image;
mod error;
mod format_error;
mod graph_size;
mod guard;
mod image;
mod links;
mod maps;
mod pictures;
mod project;
mod sbs;
mod svg;

pub use error::Error;
pub use maps::{Limits, MAX_SIDE, Maps, draw_maps};

pub(crate) use format_error::FormatError;
pub(crate) use guard::guard;

pub(crate) type Result<T> = std::result::Result<T, FormatError>;
/// Bytes of one picture, font or document inside a file.
pub(crate) const MAX_RESOURCE: u64 = 256 << 20;

/// A name without folders and without characters that a file system reads as something else.
pub(crate) fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base.chars().map(|c| if c.is_alphanumeric() || "._- ".contains(c) { c } else { '_' }).collect();
    let cleaned = cleaned.trim_start_matches('.').to_string();
    if cleaned.is_empty() { "resource".into() } else { cleaned }
}
