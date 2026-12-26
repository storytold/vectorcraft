//! Placed images that can't be decoded, and the warning about them.

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_engine::Session;

include!("../../engine/src/tests/support/shared/menucmds.rs");

/// Whether reply `r` warns that an image couldn't be decoded, as raster exports do.
pub fn warns_undecoded(r: &Value) -> bool {
    r["warning"].as_str() == Some("an image couldn't be decoded and is missing from the picture")
}
