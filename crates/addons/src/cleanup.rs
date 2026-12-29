//! Ungrouping and rejoining cut paths.

pub mod checks;
pub mod release;
#[cfg(test)]
mod tests;
pub mod text;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::SubPath;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

/// Keep the items of `items` whose object (`id`) a command acts on: when `named`, every one not on
/// a locked artboard, locked and hidden ones (and ones in a locked or hidden group or layer)
/// included; else only those that can be edited.
pub fn retain_targets<T>(d: &Document, items: &mut Vec<T>, named: bool, id: impl Fn(&T) -> NodeId) {
    if named {
        let locks = d.locked_artboards();
        items.retain(|t| !locks.holds_id(id(t)));
    } else {
        let editable = d.editable();
        items.retain(|t| editable(id(t)));
    }
}

/// Is `n` a group Deep Ungroup takes apart (a clipping group only with `clips`)?
pub fn ungroupable(n: &Node, clips: bool) -> bool {
    matches!(n.kind, NodeKind::Group { clip, .. } if clips || !clip)
}

/// `n` with every level of grouping Deep Ungroup takes apart removed, into `out`; `count` counts
/// the groups. Members take on the opacity of the groups they were in and the text wrap of the
/// outermost one that has some ([`Node::members_with_text_wrap`]), are hidden when one of them was
/// hidden and locked when one of them was locked, and a clipping path becomes a plain path. A locked
/// or hidden group stays whole unless `named`. `left` gets the objects left of each group in
/// `listed` that is taken apart.
pub fn flatten(
    n: Node,
    clips: bool,
    named: bool,
    out: &mut Vec<Node>,
    count: &mut usize,
    listed: &HashSet<NodeId>,
    left: &mut HashMap<NodeId, Vec<NodeId>>,
) {
    if !ungroupable(&n, clips) || (!named && (n.locked || !n.visible)) {
        out.push(n);
        return;
    }
    let clip = n.clips();
    *count += 1;
    let at = out.len();
    for c in n.members_with_text_wrap() {
        let mut c = Arc::unwrap_or_clone(c);
        if clip {
            c.set_clipping_path(false);
        }
        c.opacity *= n.opacity;
        c.visible &= n.visible;
        c.locked |= n.locked;
        flatten(c, clips, named, out, count, listed, left);
    }
    if listed.contains(&n.id) {
        left.insert(n.id, out.iter().skip(at).map(|c| c.id).collect());
    }
}

/// One path Rejoin Path Pieces takes: its id, its subpath, and whether it and every group and layer
/// above it are visible, and whether they are all unlocked.
pub type Piece = (NodeId, SubPath, (bool, bool));

/// The open single-subpath paths under `roots` that Rejoin Path Pieces takes, in paint order
/// (compound path members, clipping paths and guides stay out; [`retain_targets`]).
pub fn pieces(d: &Document, roots: &[NodeId], named: bool) -> Vec<Piece> {
    fn visit(n: &Node, above: (bool, bool), out: &mut Vec<Piece>) {
        let state = (above.0 && n.visible, above.1 && !n.locked);
        match &n.kind {
            NodeKind::Path { path, guide: false, clipping: false, .. } => {
                if let [sp] = path.subpaths.as_slice()
                    && !sp.closed
                {
                    out.push((n.id, sp.clone(), state));
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| visit(c, state, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    for (id, n) in roots.iter().filter_map(|id| Some((*id, d.node(*id)?))) {
        // The groups and layers above the root, and their state.
        let above = d.ancestry(id).unwrap_or_default();
        let above = above.split_last().map_or(&[][..], |(_, up)| up);
        if above.last().and_then(|i| d.node(*i)).is_some_and(|parent| matches!(parent.kind, NodeKind::Compound { .. })) {
            continue;
        }
        let state = above.iter().filter_map(|i| d.node(*i)).fold((true, true), |(v, u), a| (v && a.visible, u && !a.locked));
        visit(n, state, &mut out);
    }
    retain_targets(d, &mut out, named, |piece| piece.0);
    out
}
