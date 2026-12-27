//! Folders, picture files and linked images.

use std::path::{Path, PathBuf};

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageObject, NodeId, NodeKind};
use vectorcraft_engine::Session;

include!("../../engine/src/tests/support/shared/links.rs");

pub fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}
