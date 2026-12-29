//! The objects that Random Fill paints.

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_graph::{is_series_group, paint_targets};

/// Add to `out` `n` when it is a filled path, compound path or live compound shape that is shown and unlocked, or the
/// ones inside it when it is a group or a layer. Clipping paths (compound paths included), guides,
/// type, images, symbol instances, blends and envelopes are left as they are.
pub fn filled(n: &Node, out: &mut Vec<NodeId>) {
    if !n.visible || n.locked {
        return;
    }
    if n.is_compound_shape() {
        if !n.appearance.fill_paint().is_none() {
            out.push(n.id);
        }
        return;
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let clip_at = n.clipping_path_index();
            for (_, c) in children.iter().enumerate().filter(|(i, _)| clip_at != Some(*i)) {
                filled(c, out);
            }
        }
        NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. } if !n.appearance.fill_paint().is_none() => out.push(n.id),
        _ => {}
    }
}

/// `ids` with each graph series group replaced by the paths, compound paths and live compound shapes directly inside
/// it. A compound path or live compound shape directly in a series group is kept, and the other ids go through
/// [`paint_targets`], as for `paint.setFill`.
pub fn series_roots(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let is_series = |id: NodeId| doc.node(id).is_some_and(|n| is_series_group(doc, n));
    let compound = |n: &Node| matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape();
    let ordinary: std::collections::HashSet<NodeId> = paint_targets(doc, ids).into_iter().collect();
    let mut out = vec![];
    for id in ids {
        let Some(n) = doc.node(*id) else { continue };
        if is_series(*id) {
            out.extend(n.children().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Path { .. }) || compound(m)).map(|m| m.id));
        } else if (compound(n) && doc.parent_of(*id).is_some_and(is_series)) || ordinary.contains(id) {
            out.push(*id);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|id| seen.insert(*id));
    out
}
