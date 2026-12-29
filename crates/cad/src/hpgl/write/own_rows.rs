//! The fills and strokes of a group or layer. Applying them makes a piece of art for each one, along the
//! outlines of the members, and a plot draws those outlines once, as it does those of a path with
//! several fills and strokes.

use std::collections::HashMap;

use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::{skips_plot_paint, top_fill, top_stroke};

/// The most different outlines that the pieces of one object are compared with. The pieces left after
/// that are drawn each.
const MAX_OUTLINES: usize = 100;

/// How a plot draws a piece that shares its outlines with other pieces of one group or layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    /// Another piece draws all of this piece's outlines.
    Covered,
    /// This piece draws them for a fill as well, which closes them.
    Closed,
}

/// The pieces among `members`, the objects of one group or layer, that share their outlines, by their
/// place there. The pieces of one object have the same id: the topmost stroke that paints draws for the
/// others, or the topmost fill when no stroke does. A piece whose own effects gave it other outlines is
/// not among them. Copies that live objects make all have the id 0, which does not tell their objects
/// apart, so those are not looked at. The flag indicates that the limit leaves at least two pieces
/// without comparing them to each other.
pub(super) fn shared_outlines(doc: &Document, brushes: &BrushLookup, members: &[&Node]) -> (HashMap<usize, Row>, bool) {
    let mut found = HashMap::new();
    let Some((first, rest)) = members.split_first() else { return (found, false) };
    // One fill or stroke along several members: each piece is the outline of a member of its own.
    if rest.iter().all(|n| n.id == first.id && n.appearance == first.appearance) {
        return (found, false);
    }
    let mut by_id: HashMap<NodeId, Vec<usize>> = HashMap::with_capacity(members.len());
    for (i, n) in members.iter().enumerate().filter(|(_, n)| n.id != NodeId(0)) {
        by_id.entry(n.id).or_default().push(i);
    }
    let mut limited = false;
    'objects: for places in by_id.into_values().filter(|places| places.len() > 1) {
        let mut pieces: Vec<(usize, Vec<&Node>)> = places.into_iter().filter_map(|i| Some((i, outlines(members.get(i)?)?))).collect();
        let strokes = |paths: &[&Node]| paths.iter().any(|p| top_stroke(doc, brushes, p).is_some());
        let fills = |paths: &[&Node]| paths.iter().any(|p| top_fill(p).is_some());
        // Each round takes the topmost piece left and those that share its outlines.
        for _ in 0..MAX_OUTLINES {
            let stroke = pieces.iter().rposition(|(_, p)| strokes(p));
            let Some(at) = stroke.or_else(|| pieces.iter().rposition(|(_, p)| fills(p))) else { continue 'objects };
            let (top, drawn) = pieces.remove(at);
            pieces.retain(|(i, paths)| {
                let covered = holds_all(&drawn, paths);
                if covered {
                    found.insert(*i, Row::Covered);
                    // A fill closes the stroke's outlines only when their whole paths match.
                    if paths.len() == drawn.len() && fills(paths) && paths.iter().zip(&drawn).all(|(p, d)| p.path_data() == d.path_data()) {
                        found.insert(top, Row::Closed);
                    }
                }
                !covered
            });
        }
        limited |= pieces.len() > 1;
    }
    (found, limited)
}

/// The paths of `n` when it is the art of one fill or stroke: a path with a single fill or stroke, or a
/// group of such paths with its id. `None` for other objects and for one that draws nothing.
fn outlines(n: &Node) -> Option<Vec<&Node>> {
    if skips_plot_paint(n, false) {
        return None;
    }
    let single = |p: &Node| matches!(p.kind, NodeKind::Path { guide: false, .. }) && p.appearance.items.len() == 1;
    match &n.kind {
        NodeKind::Path { .. } => single(n).then(|| vec![n]),
        NodeKind::Group { children, clip: false } if n.appearance.items.is_empty() && children.iter().all(|c| c.id == n.id && single(c)) => {
            Some(children.iter().map(|c| &**c).collect())
        }
        _ => None,
    }
}

/// Whether `drawn` holds each of `paths` in order. A drawn path holds a path when it contains
/// all its subpaths in order, as when a fill keeps only the closed subpaths of a member.
fn holds_all(drawn: &[&Node], paths: &[&Node]) -> bool {
    let mut drawn = drawn.iter();
    paths.iter().all(|p| {
        let Some(path) = p.path_data() else { return false };
        drawn.any(|d| {
            d.path_data().is_some_and(|d| {
                let mut subpaths = d.subpaths.iter();
                path.subpaths.iter().all(|p| subpaths.any(|d| d == p))
            })
        })
    })
}
