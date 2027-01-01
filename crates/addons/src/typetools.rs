//! The add-ons that make and change type.

pub mod font_sheet;
pub mod numbers;

use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, TextObject};
use vectorcraft_engine_base::params::bad;
use vectorcraft_engine_base::{EngineError, Result};

/// Release Type on a Path's command.
pub const RELEASE: &str = "addon.type.releasePath";

/// The path `t` is set on, as a plain path object `id` in document space, with no fill and no
/// stroke: type paths carry no paint of their own. None for other type.
fn released_path(id: NodeId, t: &TextObject) -> Option<Node> {
    Some(Node::path(id, t.type_path()?, Appearance::basic(Paint::None, Paint::None, 1.0)))
}

/// Release type on a path `id` in `d`: its path (`want_path`) where the type was, or just above it
/// when the original stays (`keep`), then the point type `text` (None: no text) above that.
/// Without `keep` the original goes, and released text takes its place as the same object, so a
/// frame of threaded text leaves its thread with the text it holds, as Convert To Point Type's
/// does. The released (path, text).
pub fn release_one(d: &mut Document, id: NodeId, text: Option<TextObject>, want_path: bool, keep: bool) -> Result<(Option<NodeId>, Option<NodeId>)> {
    let (parent, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
    let original = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    let NodeKind::Text(t) = &original.kind else { return Ok((None, None)) };
    let mut path =
        if want_path { Some(released_path(d.alloc_id(), t).ok_or_else(|| bad(RELEASE, format!("object {} has no path", id.0)))?) } else { None };
    if !keep && text.is_none() {
        // Only path-only release replaces the source identity. Other modes keep it on the
        // original or point type, so their added path must remain ordinary artwork.
        if let Some(path) = &mut path {
            d.mark_clipping_replacement(&[id], path);
        }
        d.remove(id)?;
    }
    // Where the next released object goes: above the original when it stays, else in its place.
    let mut at = if keep { idx + 1 } else { idx };
    let path = match path {
        Some(n) => {
            at += 1;
            Some(d.insert(parent, at - 1, n)?)
        }
        None => None,
    };
    let text = match text {
        None => None,
        Some(text) if keep => {
            let mut n = original.clone();
            n.id = d.alloc_id();
            n.kind = NodeKind::Text(Box::new(text));
            Some(d.insert(parent, at, n)?)
        }
        Some(text) => {
            // The original, now just above the path.
            d.node_mut(id).ok_or(EngineError::NoNode(id))?.kind = NodeKind::Text(Box::new(text));
            Some(id)
        }
    };
    Ok((path, text))
}
