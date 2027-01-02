pub(crate) use vectorcraft_engine_art::limits::rect_in_range;
use vectorcraft_engine_art::limits::rect_within;
pub(crate) use vectorcraft_flatten::art::too_deep;
pub use vectorcraft_flatten::art::{DRAWN_TOO_DEEP, TOO_DEEP};

use super::{Document, NodeId, NodeKind, Selection, cmd};

/// Is `id` a path made into a guide (View → Guides → Make Guides)?
pub(crate) fn is_guide_path(d: &Document, id: NodeId) -> bool {
    d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: true, .. }))
}

/// Deselect the ruler guides and the paths made into guides: while View → Guides → Lock Guides is
/// on, they can't be selected (#1534), whatever selects them. A targeted layer stays targeted, as it
/// does with locked objects in it. → whether any was selected.
pub(crate) fn deselect_guides(d: &Document, sel: &mut Selection) -> bool {
    let paths: Vec<NodeId> = sel.objects.iter().copied().filter(|id| is_guide_path(d, *id)).collect();
    let any = !paths.is_empty() || !sel.guides.is_empty();
    let layer = sel.target.filter(|t| d.node(*t).is_some_and(vectorcraft_doc::Node::is_layer));
    sel.remove_all(paths);
    if layer.is_some() {
        sel.target = layer;
    }
    sel.guides.clear();
    sel.key_guide = None;
    // A key object kept only for the guides to line up on goes with them.
    if sel.key.is_some_and(|k| sel.objects.iter().all(|o| *o == k)) {
        sel.key = None;
    }
    any
}

/// Deselect what the View menu keeps from being selected: the guides while Lock Guides is on
/// ([`deselect_guides`]), and the slices that the Slice Selection tool or a slice command selected
/// ([`Selection::slices`]) while Lock Slices or Hide Slices is on. A selected object that is an
/// object slice stays selected. → whether any was selected.
pub(crate) fn deselect_hidden(menu: &cmd::menucmds::MenuState, d: &Document, sel: &mut Selection) -> bool {
    let guides = menu.guides_locked && deselect_guides(d, sel);
    let slices = (menu.slices_locked || menu.slices_hidden) && !sel.slices.is_empty();
    if slices {
        sel.slices.clear();
    }
    guides || slices
}

/// Cheap sanity check after an edit: artboards and the objects just touched (the selection) must
/// have finite geometry within the document's limit ([`Document::coord_limit`]), so saved files
/// always reload and renderers never see NaN/∞.
pub(crate) fn doc_sane(d: &Document, sel: &Selection) -> bool {
    let limit = d.coord_limit();
    d.ruler_origin.is_finite()
        && d.ruler_origin.x.abs() <= limit
        && d.ruler_origin.y.abs() <= limit
        && d.artboards.iter().all(|a| rect_within(a.rect, limit))
        && d.ruler_guides().iter().all(|g| g.pos.is_finite() && g.pos.abs() <= limit && g.angle.is_finite())
        && objects_in_range(d, &sel.objects)
}

/// Do the objects `ids` have finite geometry within [`Document::coord_limit`] (the ones not there
/// pass)?
///
/// A path or compound path whose anchors and handles are all finite and inside the range by a
/// margin passes without being measured: its curves stay inside their control points. Any other
/// object, and a path with a point outside that margin, is measured.
pub(crate) fn objects_in_range(d: &Document, ids: &[NodeId]) -> bool {
    if ids.is_empty() {
        return true;
    }
    let limit = d.coord_limit();
    // Coordinates at most this far from 0 keep a curve's measured bounds within `limit` whatever
    // the rounding of its extrema.
    let points_limit = limit * (1.0 - 1e-9);
    // Bounds are folded with min and max, which skip NaN, so the points are checked by themselves.
    let node_ok = |n: &vectorcraft_doc::Node| {
        points_in_range(n, points_limit) || (points_finite(n) && n.geometric_bounds().is_none_or(|b| rect_within(b, limit)))
    };
    // A cached document or a few ids: look each one up. Otherwise one walk of the tree, with no
    // path vectors allocated.
    if d.has_lookup_cache() || ids.len() <= 16 {
        return ids.iter().all(|id| d.node(*id).is_none_or(node_ok));
    }
    let want: vectorcraft_doc::IdSet = ids.iter().copied().collect();
    let mut ok = true;
    d.walk(|n| {
        if ok && want.contains(&n.id) && !node_ok(n) {
            ok = false;
        }
    });
    ok
}

/// Whether every anchor and handle of path `n`, or of each path of compound path `n`, is finite and
/// within `limit`. `false` for any other object.
fn points_in_range(n: &vectorcraft_doc::Node, limit: f64) -> bool {
    let near = |p: craft_geom::Point| p.x.is_finite() && p.y.is_finite() && p.x.abs() <= limit && p.y.abs() <= limit;
    match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().flat_map(|s| &s.anchors).all(|a| near(a.p) && near(a.h_in) && near(a.h_out)),
        NodeKind::Compound { .. } => n.editing_children().iter().all(|c| points_in_range(c, limit)),
        _ => false,
    }
}

/// Whether every anchor and handle of the paths in `n` is finite. `true` for an object without paths.
fn points_finite(n: &vectorcraft_doc::Node) -> bool {
    let mut finite = true;
    n.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            finite &= path.subpaths.iter().flat_map(|s| &s.anchors).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite());
        }
    });
    finite
}
