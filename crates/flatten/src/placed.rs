//! Art of another document made into art of a document.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};

pub mod adopt;
mod art;
pub mod symbols;

pub use art::{box_nodes, expand_read, group};

/// A clipping path of rectangle `r`, with id `id`.
pub fn clip_path(id: NodeId, r: Rect) -> Node {
    let mut c = Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut c.kind {
        *clipping = true;
    }
    c
}

/// Copies of `nodes` with ids of `d`, and the `threads` of their document among the copies. Each run
/// of a thread's frames without one that `nodes` lacks is a thread, when it has two frames or more.
/// Frames drawn in a font their file carries stay apart: an edit flows a changed thread in the
/// installed fonts, which would take the carried font from them and move their text.
///
/// A connector among the copies is attached to the copies of its objects, and to nothing at an end
/// whose object `nodes` lacks. It has the path of the file ([`Node::keep_connector_routes`]).
pub fn copies(d: &mut Document, nodes: &[Node], threads: &[Vec<NodeId>]) -> (Vec<Arc<Node>>, Vec<Vec<NodeId>>) {
    let parts: Vec<Arc<Node>> = nodes.iter().cloned().map(Arc::new).collect();
    let mut children = d.reid_connector_parts(&parts);
    children.iter_mut().for_each(Node::keep_connector_routes);
    let children: Vec<Arc<Node>> = children.into_iter().map(Arc::new).collect();
    let mut frames = std::collections::HashMap::new();
    let mut in_file_fonts = std::collections::HashSet::new();
    if !threads.is_empty() {
        for (node, copy) in nodes.iter().zip(&children) {
            crate::placed::pasted_frame_ids(node, copy, &mut frames);
            node.walk(&mut |n| {
                if matches!(&n.kind, NodeKind::Text(t) if !t.file_fonts_in_use().is_empty()) {
                    in_file_fonts.insert(n.id);
                }
            });
        }
    }
    let runs = threads.iter().flat_map(|thread| thread.split(|id| !frames.contains_key(id)));
    let runs = runs.filter(|run| run.len() >= 2 && !run.iter().any(|id| in_file_fonts.contains(id)));
    let copied = runs.map(|run| run.iter().filter_map(|id| frames.get(id).copied()).collect()).collect();
    (children, copied)
}

/// Pair source and pasted area text frames before placement changes their parent.
pub fn pasted_frame_ids(source: &Node, pasted: &Node, frames: &mut HashMap<NodeId, NodeId>) {
    if matches!(source.kind, NodeKind::Text(_)) && matches!(pasted.kind, NodeKind::Text(_)) {
        frames.insert(source.id, pasted.id);
    }
    if let (Some(source), Some(pasted)) = (source.children(), pasted.children()) {
        for (source, pasted) in source.iter().zip(pasted) {
            pasted_frame_ids(source, pasted, frames);
        }
    }
}
