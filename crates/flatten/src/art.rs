//! Small helpers that the flattening shares with the engine's commands.

use std::sync::Arc;

pub use vectorcraft_doc::is_trace_group;
use vectorcraft_doc::{Node, NodeId};

// ---------- Rasterize / Crop ----------

pub const MAX_PIXELS: f64 = 64.0e6;

/// A copy of `doc` whose only content is `nodes` (paint order), for offscreen rendering. Objects that
/// `doc` draws apart from a knockout page ([`vectorcraft_doc::Document::in_knockout_page`]) do not knock
/// each other out in the copy.
pub fn isolated_doc(doc: &vectorcraft_doc::Document, nodes: Vec<Node>) -> vectorcraft_doc::Document {
    let mut tmp = doc.clone();
    if !nodes.is_empty() {
        tmp.page_knockout = nodes.iter().any(|n| doc.in_knockout_page(n.id));
    }
    let mut layer = Node::layer(NodeId(u64::MAX), "raster", vectorcraft_doc::LayerColor::Preset(0));
    if let Some(ch) = layer.children_mut() {
        *ch = nodes.into_iter().map(Arc::new).collect();
    }
    tmp.layers = vec![Arc::new(layer)];
    tmp
}

pub fn unique_key(d: &vectorcraft_doc::Document, stem: &str) -> String {
    let mut i = d.images.len() + 1;
    loop {
        let k = format!("{stem}-{i}");
        if !d.images.contains_key(&k) {
            return k;
        }
        i += 1;
    }
}

/// The error of an edit that would nest objects deeper than [`vectorcraft_doc::MAX_DEPTH`].
pub const TOO_DEEP: &str = "objects can't be nested more than 32 deep";
