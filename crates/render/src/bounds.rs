use std::sync::Arc;

use super::{BezPath, Document, FillRule, Node, NodeKind, Rect, SymbolBoxes, brush_fx, fx};

/// Bounds of everything `n` paints, as the renderer culls it: its members, strokes, brush art and
/// geometry effects, and the shadows and glows of it and its members. Symbol instances are
/// measured by their art in `doc` ([`Node::visual_bounds_with`]).
pub fn painted_bounds(doc: &Document, n: &Node) -> Option<Rect> {
    painted_bounds_with(&doc.symbol_boxes(), n)
}

/// [`painted_bounds`] with symbol instances measured by their art in `symbols` (made with
/// [`Document::symbol_boxes`]).
pub fn painted_bounds_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    brush_fx::cull_bounds(symbols, n)
}

/// [`painted_bounds`] of `n` without the room it leaves for brush art past the brushed strokes of
/// `n` and of a symbol instance's art (the brush art of the objects in a blend, envelope or repeat
/// still counts). A group or layer without effects of its own that does not clip is measured by
/// its members, leaving out the transparent source art of a Shaper group as
/// [`Node::visual_bounds_with`] does; one with a Pathfinder effect is measured by its members, and
/// also by the effect's painted result pieces, which can draw past them. A clipping layer with a Pathfinder
/// effect is measured by the region its clip shows and by the result's objects that paint past
/// it. Symbol instances are measured by their art in `symbols`.
pub fn effect_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    effect_bounds_with(symbols, n, None, None)
}

impl crate::Renderer {
    /// [`effect_bounds`] of `n`, its 3D art measured as this renderer draws and keeps it
    /// (`Renderer::bounds_of`): a pass that measures the same objects again, over each
    /// artboard of an export, builds each solid once. What it keeps is measured with the symbol
    /// boxes it was first measured with, and found by the objects' addresses: give each document,
    /// and each kind of `symbols`, its own renderer. What it keeps is measured again when placed
    /// files are read or let go, the fonts change, or plug-ins are installed or removed.
    pub fn effect_bounds(&mut self, symbols: &SymbolBoxes, n: &Arc<Node>) -> Option<Rect> {
        self.check_reads_and_fonts();
        if crate::effects::plugin_revision() != self.plugin_revision {
            self.check_plugins(symbols.document());
        }
        effect_bounds_with(symbols, n, Some(n), Some(self))
    }
}

/// [`effect_bounds`] of `n` (`held`: `n` as held in its document, which `renderer` keeps what it
/// measures by). Through `renderer`, an object is measured once for every artboard it measures:
/// those it measures as [`effect_bounds`] does (`Renderer::bounds_of`), those whose
/// brushed strokes it leaves room for afresh.
pub(crate) fn effect_bounds_with(
    symbols: &SymbolBoxes,
    n: &Node,
    held: Option<&Arc<Node>>,
    mut renderer: Option<&mut crate::Renderer>,
) -> Option<Rect> {
    match &n.kind {
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } if !fx::has_object_fx(n) => {
            let members = children
                .iter()
                .skip(usize::from(n.extras().shaper.is_some()))
                .fold(None, |acc, c| craft_geom::union_opt(acc, effect_bounds_with(symbols, c, Some(c), renderer.as_deref_mut())));
            // A group with a Pathfinder effect also takes in the effect's result, which can draw past
            // its members: Add takes the art a clip hides, Outline strokes the edges of filled paths,
            // and a placed document's file art can reach past its box.
            if crate::effects::has_pathfinder(n) {
                let items = match (renderer.as_deref_mut(), held) {
                    (Some(r), Some(a)) => r.live_expanded(symbols, a, true),
                    _ => match container_result_members(symbols.document(), n) {
                        Some(items) => Arc::new(items),
                        None => return members,
                    },
                };
                container_result_pieces(n, &items)
                    .filter(|c| result_piece_paints(c))
                    .fold(members, |acc, c| craft_geom::union_opt(acc, fx::effect_cull_bounds(symbols, c)))
            } else {
                members
            }
        }
        NodeKind::Layer { clip: true, .. } if crate::effects::has_pathfinder(n) && !fx::has_object_fx(n) => {
            let items = match (renderer.as_deref_mut(), held) {
                (Some(r), Some(a)) => r.live_expanded(symbols, a, true),
                _ => match container_result_members(symbols.document(), n) {
                    Some(items) => Arc::new(items),
                    None => return fx::plain_cull_bounds(symbols, n),
                },
            };
            clipping_result_bounds_with(symbols, n, &items, |c| effect_bounds_with(symbols, c, Some(c), renderer.as_deref_mut()))
        }
        _ => match (renderer, held) {
            // Viewport bounds include unpainted Pathfinder pieces and can leave room for brush
            // art. External art can contain Pathfinder results even when the instance or placed
            // document does not. Reuse viewport bounds only without those dependencies, or for
            // an object's own 3D art.
            (Some(r), Some(a))
                if brush_fx::pad(symbols, a) == 0.0
                    && ((!crate::node_checks::holds_pathfinder(n)
                        && !crate::node_checks::holds_instance(n)
                        && !crate::node_checks::holds_placed_document(n))
                        || crate::node_checks::measures_three_d(n)) =>
            {
                r.bounds_of(symbols, a)
            }
            _ => fx::effect_cull_bounds(symbols, n),
        },
    }
}

/// Bounds of the region a clipping layer shows and the art its Pathfinder result draws past it.
/// Kept members use `member_bounds`; unpainted paths and compound paths are omitted.
pub(crate) fn clipping_result_bounds_with(
    symbols: &SymbolBoxes,
    n: &Node,
    items: &[Arc<Node>],
    mut member_bounds: impl FnMut(&Arc<Node>) -> Option<Rect>,
) -> Option<Rect> {
    let shown = fx::plain_cull_bounds(symbols, n);
    let retained: std::collections::HashSet<*const Node> = n.children().into_iter().flatten().map(Arc::as_ptr).collect();
    container_result_pieces(n, items).filter(|c| result_piece_paints(c)).fold(shown, |acc, c| {
        let bounds = if retained.contains(&Arc::as_ptr(c)) { member_bounds(c) } else { fx::effect_cull_bounds(symbols, c) };
        craft_geom::union_opt(acc, bounds)
    })
}

/// The members [`crate::Renderer::live_expanded`] draws for the group or layer `n` with a Pathfinder
/// effect, or `None` without one. [`crate::effects::pathfinder_children`] keeps the members it leaves
/// unchanged, ruler guides included, as the same objects.
pub(crate) fn container_result_members(doc: &Document, n: &Node) -> Option<Vec<Arc<Node>>> {
    if crate::effects::has_pathfinder(n) {
        let hook = |c: &Node| crate::effects::outline_object(Some(doc), c);
        crate::effects::pathfinder_children(Some(doc), n, Some(&hook))
    } else {
        None
    }
}

/// The visible objects among `items`, the evaluated members of the group or layer `n`
/// ([`container_result_members`]), that are not members of `n` itself: the pieces its Pathfinder
/// effect makes. For a clipping layer, which draws its result without its clip, also the members
/// the result keeps other than guides and template layers.
pub(crate) fn container_result_pieces<'a>(n: &Node, items: &'a [Arc<Node>]) -> impl Iterator<Item = &'a Arc<Node>> + use<'a> {
    let clips = n.clips();
    let retained: std::collections::HashSet<*const Node> = n.children().into_iter().flatten().map(Arc::as_ptr).collect();
    items.iter().filter(move |c| c.visible && if clips { !c.is_guide() && !c.is_template() } else { !retained.contains(&Arc::as_ptr(c)) })
}

/// Can `n`, a generated or retained member, draw anything Rasterize and exports measure? Paths
/// and compound paths need painted items or effects that can produce paint. A visible painted
/// item's effects can paint even with no stroke width, as Rasterize's white background does.
pub(crate) fn result_piece_paints(n: &Node) -> bool {
    let paints = |e: &vectorcraft_doc::Effect| e.visible && !crate::effects::is_geometry_only(&e.id);
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            n.appearance.items.iter().any(|i| crate::effects::paints(i) || (crate::effects::draws_effects(n, i) && i.effects().iter().any(paints)))
                || n.appearance.effects.iter().any(paints)
        }
        _ => true,
    }
}

/// Omit unpainted results after container evaluation, including nested operations whose effects
/// evaluation has removed. Source container IDs also identify their evaluated placements.
/// Filtering after geometry preserves Transform's reference bounds. Clipping geometry and the
/// source geometry of a remaining Rasterize image stay whole.
pub(crate) fn retain_painted_results(source: &Node, art: &mut Node) {
    let mut operations = std::collections::HashSet::new();
    source.walk(&mut |n| {
        if crate::effects::has_pathfinder(n) {
            operations.insert(n.id);
        }
    });
    if operations.is_empty() {
        return;
    }
    fn retain(art: &mut Node, operations: &std::collections::HashSet<vectorcraft_doc::NodeId>) {
        if !matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return;
        }
        // Rasterize measures this evaluated container's geometry to size its image. Even blank
        // members can determine visible white pixels; measure the intact subtree at that boundary.
        if crate::effects::raster_effects(&art.appearance.effects).iter().any(|fx| matches!(fx, crate::effects::RasterFx::Rasterize(_))) {
            return;
        }
        // Retained operations still need their source geometry when their own appearance runs.
        let result = operations.contains(&art.id) && !crate::effects::has_pathfinder(art);
        let clip = usize::from(art.clips());
        let Some(children) = art.children_mut() else { return };
        // A clipping object's geometry clips even when it has no paint, at every depth of its art.
        for child in children.iter_mut().skip(clip) {
            if matches!(child.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                retain(Arc::make_mut(child), operations);
            }
        }
        if result {
            let mut index = 0;
            children.retain(|child| {
                let keep = index < clip || (child.visible && !child.is_guide() && !child.is_template() && result_piece_paints(child));
                index += 1;
                keep
            });
        }
    }
    retain(art, &operations);
}

/// Bounds of what `n` draws with its own and its members' geometry effects applied and with the
/// reach of its own and its members' raster effects, measured as [`Node::visual_bounds_with`]
/// measures art without effects: what Object › Rasterize makes its image over.
pub fn drawn_bounds(doc: &Document, n: &Node) -> Option<Rect> {
    drawn_bounds_with(&doc.symbol_boxes(), n)
}

/// [`drawn_bounds`] with symbol instances measured by their art in `symbols` (made with
/// [`Document::symbol_boxes`]).
pub fn drawn_bounds_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    fx::painted_reach(symbols, n)
}

/// For a path or compound path whose own Rasterize effect is followed by Transform effects that
/// move or copy the art ([`crate::effects::rasterize_stage`]): `n` with those Transform effects
/// hidden, which the image is made of, and the maps they place the image by, the lowest first
/// (one per copy, the original's last). The canvas draws the image on its own pixel grid and
/// places it, and the room around the art, through each map. `None` for other objects.
pub fn rasterize_stage(doc: &Document, n: &Node) -> Option<(Node, Vec<craft_geom::Affine>)> {
    fx::rasterize_stage(doc, n)
}

/// The outline, with `n`'s geometry effects applied, that the canvas clips `n`'s Rasterize with
/// Create Clipping Mask to. Object › Rasterize's clipping mask follows it.
pub fn drawn_outline(doc: &Document, n: &Node) -> Option<(BezPath, FillRule)> {
    fx::drawn_outline(&doc.symbol_boxes(), n)
}

/// The outlines a drag draws for `nodes` with Real-time Drawing off: one for each object in them,
/// without uniting a group's members. `None` when the outlines' points and the objects evaluated to
/// make them come to more than `max_points`.
pub fn drawn_outlines<'a>(doc: &Document, nodes: impl IntoIterator<Item = &'a Node>, max_points: usize) -> Option<Vec<BezPath>> {
    let symbols = doc.symbol_boxes();
    let (mut left, mut out) = (max_points, vec![]);
    for n in nodes {
        fx::drawn_outlines(doc, &symbols, n, &mut left, &mut out)?;
    }
    Some(out)
}
