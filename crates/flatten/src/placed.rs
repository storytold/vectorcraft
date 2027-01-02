//! Art of another document made into art of a document.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Symbol, random_transform};
use vectorcraft_engine_base::{EngineError, Result};

pub mod adopt;
mod art;
pub(crate) mod live_art;
mod routes;
mod strokes;
pub mod symbols;

pub use art::{box_nodes, expand_read, group};
pub use strokes::{note_strokes_kept, place_art, place_new_art};

/// A clipping path of rectangle `r`, with id `id`.
pub fn clip_path(id: NodeId, r: Rect) -> Node {
    let mut c = Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { clipping, .. } = &mut c.kind {
        *clipping = true;
    }
    c
}

/// Does clipping path `clip` paint a fill, a stroke or the art along a type path, hidden or not?
pub fn clip_paints(clip: &Node) -> bool {
    let paint = clip.clip_paint();
    paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
}

/// Does `n` hold a visible object besides clipping paths that paint nothing, whether or not `n`
/// itself shows? A clipping path counts if it paints or if a container paints its clipping
/// region (`painted`: one around `n` paints its members), but a hidden one paints nothing of its own.
pub fn holds_art(n: &Node, painted: bool) -> bool {
    let Some(held) = n.children() else { return true };
    let painted = painted || n.appearance.paints_members();
    let path = n.clipping_path_index();
    held.iter().enumerate().any(|(i, c)| {
        let clip = Some(i) == path;
        (clip && painted) || (c.visible && if clip { clip_paints(c) } else { holds_art(c, painted) })
    })
}

/// Brings the art of `group`, placed `depth` deep in `d`, within the caps, with a warning: inside a
/// group it nests deeper than in the file. Where nothing the group holds can be that deep it stays
/// as it is, and the edit refuses it. Returns whether anything changed.
pub fn limit_placed(d: &Document, group: &mut Node, depth: usize, warnings: &mut Vec<String>) -> Result<bool> {
    let Some(children) = group.children_mut().filter(|_| depth < vectorcraft_doc::MAX_DEPTH) else { return Ok(false) };
    let Some(passed) = d.limit_art_noting(children, depth + 1, warnings) else { return Ok(false) };
    // Placing only empty groups, or the frame that clips the art, is no use, also where a group
    // around them paints its members.
    if !holds_art(group, false) {
        return Err(EngineError::Other(crate::art::too_deep(passed).into()));
    }
    Ok(true)
}

/// Copies of `nodes`, art of `src`, with ids of `d`, and the `threads` of `src` among the copies. Each
/// run of a thread's frames without one that `nodes` lacks is a thread, when it has two frames or more.
/// Frames drawn in a font their file carries stay apart: an edit flows a changed thread in the
/// installed fonts, which would take the carried font from them and move their text.
///
/// The copy of a symbol set has the Symbol Set Density that `src` records for the set.
///
/// A connector among the copies is attached to the copies of its objects, and to nothing at an end
/// whose object `nodes` lacks. It has the path of the file ([`Node::keep_connector_routes`]).
///
/// The copies take other random values than `nodes`: call [`settle_random`] on those first.
pub fn copies(d: &mut Document, src: &Document, nodes: &[Node], threads: &[Vec<NodeId>]) -> (Vec<Arc<Node>>, Vec<Vec<NodeId>>) {
    let parts: Vec<Arc<Node>> = nodes.iter().cloned().map(Arc::new).collect();
    let mut children = d.reid_connector_parts(&parts);
    for (node, copy) in nodes.iter().zip(&children) {
        d.carry_set_densities_from(src, node, copy);
    }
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

/// Gives the Transform effects with Random on in `nodes`, the art of a file, the values that the objects take
/// there, with Random off ([`random_transform::settle_before_new_ids`]). It goes before [`symbols::fit`] and
/// [`copies`]: a blend that becomes a group for this can show more symbol instances. Returns whether
/// a blend's random keys stayed live.
pub fn settle_random(nodes: &mut Vec<Node>) -> bool {
    let mut parts: Vec<Arc<Node>> = std::mem::take(nodes).into_iter().map(Arc::new).collect();
    let refused = settle_random_parts(&mut parts, &mut vectorcraft_doc::live::max_generated());
    *nodes = parts.into_iter().map(Arc::unwrap_or_clone).collect();
    refused
}

/// Settles random effects, leaving blends with color adjustments live so they still adjust their steps.
fn settle_random_parts(parts: &mut [Arc<Node>], remaining: &mut usize) -> bool {
    random_transform::settle_before_new_ids(parts, remaining, &vectorcraft_render::effects::has_adjustment)
}

/// [`settle_random_parts`] for the art of symbol `def`. The blends in a dynamic symbol stay blends, since its
/// instances refer to the objects in it by their places. Returns whether a blend's random keys stayed
/// live in one that is not dynamic.
fn settle_symbol(def: &mut Symbol, remaining: &mut usize) -> bool {
    let mut none = 0;
    let room = if def.dynamic { &mut none } else { remaining };
    settle_random_parts(std::slice::from_mut(&mut def.art), room) && !def.dynamic
}

/// The warning that a blend's random keys stayed live.
pub const RANDOM_BLEND_REFUSED: &str = "a blend in a placed document could not keep the random values of its Transform effects";

/// Adds [`RANDOM_BLEND_REFUSED`] once when a blend's random keys stayed live.
pub fn note_random_blend_refused(notes: &mut Vec<String>, refused: bool) {
    if refused && !notes.iter().any(|n| n == RANDOM_BLEND_REFUSED) {
        notes.push(RANDOM_BLEND_REFUSED.into());
    }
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
