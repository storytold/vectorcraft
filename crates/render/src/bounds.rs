use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use vectorcraft_doc::placed_document::BrushOwners;

use super::{AntiAlias, BezPath, Document, FillRule, Node, NodeKind, Rect, SymbolBoxes, brush_fx, fx};

/// Bounds of everything `n` paints, as the renderer culls it: its members, strokes, brush art and
/// geometry effects, and the shadows and glows of it and its members. Symbol instances are
/// measured by their art in `doc` ([`Node::visual_bounds_with`]).
pub fn painted_bounds(doc: &Document, n: &Node) -> Option<Rect> {
    as_drawn(doc, n, painted_bounds_with)
}

/// `measure` of `n` as `doc` draws it ([`Document::with_open_fills_hidden`]).
fn as_drawn<R>(doc: &Document, n: &Node, measure: impl FnOnce(&SymbolBoxes, &Node) -> R) -> R {
    let drawn = doc.with_open_fills_hidden();
    measure(&drawn.symbol_boxes(), &drawn.with_open_fills_hidden_in(n))
}

/// [`painted_bounds`] with symbol instances measured by their art in `symbols` (made with
/// [`Document::symbol_boxes`]).
pub fn painted_bounds_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let _brushes = BrushOwners::name();
    brush_fx::cull_bounds(symbols, n)
}

/// What `measure` gives of `n` for an export, which writes art whose effects make more than
/// [`vectorcraft_doc::live::max_generated`] objects without those effects. When measuring them takes more
/// than four times that, as the export's own limit allows, `n` is measured without them
/// ([`Node::visual_bounds_with`]). Art whose effects make no copies has no limit here.
pub fn bounds_within_limit(symbols: &SymbolBoxes, n: &Node, measure: impl FnOnce(&SymbolBoxes, &Node) -> Option<Rect>) -> Option<Rect> {
    bounds_within(symbols, n, effect_copy_limit(), measure)
}

/// [`painted_bounds_with`] of `n` within the limit of [`bounds_within_limit`]. Past it, `n` is measured
/// without its effects too, with room for the farthest that a brushed stroke in it can reach.
pub fn painted_bounds_within_limit(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    painted_bounds_within(symbols, n, effect_copy_limit())
}

/// What `measure` gives of `n` within the limit of [`bounds_within_limit`], or what `past` gives when
/// measuring takes more than that.
pub(crate) fn bounds_within_limit_or(
    symbols: &SymbolBoxes,
    n: &Node,
    measure: impl FnOnce(&SymbolBoxes, &Node) -> Option<Rect>,
    past: impl FnOnce() -> Option<Rect>,
) -> Option<Rect> {
    measured_within(symbols, n, effect_copy_limit(), measure).unwrap_or_else(past)
}

/// What `measure` gives of `n` within the limit of [`bounds_within_limit`]. `None` when it takes more.
pub fn measured_within_limit<T>(symbols: &SymbolBoxes, n: &Node, measure: impl FnOnce(&SymbolBoxes, &Node) -> T) -> Option<T> {
    measured_within(symbols, n, effect_copy_limit(), measure)
}

/// Evaluate art for drawing within the copy limit of [`bounds_within_limit`].
pub fn evaluated_within_limit<T>(n: &Node, evaluate: impl FnOnce() -> T) -> Option<T> {
    if crate::effects::holds_copying_effects(n) { with_effect_copy_work(effect_copy_limit(), evaluate) } else { Some(evaluate()) }
}

/// How many objects and subpaths [`bounds_within_limit`] has room for.
fn effect_copy_limit() -> usize {
    vectorcraft_doc::live::max_generated().saturating_mul(4)
}

/// [`bounds_within_limit`] with room for `work` objects and subpaths.
fn bounds_within(symbols: &SymbolBoxes, n: &Node, work: usize, measure: impl FnOnce(&SymbolBoxes, &Node) -> Option<Rect>) -> Option<Rect> {
    measured_within(symbols, n, work, measure).unwrap_or_else(|| n.visual_bounds_with(symbols))
}

/// [`painted_bounds_within_limit`] with room for `work` objects and subpaths.
fn painted_bounds_within(symbols: &SymbolBoxes, n: &Node, work: usize) -> Option<Rect> {
    measured_within(symbols, n, work, painted_bounds_with).unwrap_or_else(|| painted_bounds_past_limit(symbols, n))
}

/// What [`painted_bounds_within_limit`] gives of `n` past its limit, for a caller whose own measure within
/// that limit ([`measured_within_limit`]) gave `None`. It evaluates no effects.
pub fn painted_bounds_past_limit(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let _brushes = BrushOwners::name();
    let room = brush_room(symbols, n);
    n.visual_bounds_with(symbols).map(|b| b.inflate(room, room))
}

/// The farthest that a brushed stroke of `n` or of an object in it can reach past its box
/// ([`brush_fx::pad`]), without the members that a clipping path keeps inside it.
fn brush_room(symbols: &SymbolBoxes, n: &Node) -> f64 {
    let members = if n.clips() { n.clipping_path().map(std::slice::from_ref) } else { n.children().map(|c| &c[..]) };
    members.unwrap_or_default().iter().map(|c| brush_room(symbols, c)).fold(brush_fx::pad(symbols, n), f64::max)
}

/// [`measured_within_limit`] with room for `work` objects and subpaths.
fn measured_within<T>(symbols: &SymbolBoxes, n: &Node, work: usize, measure: impl FnOnce(&SymbolBoxes, &Node) -> T) -> Option<T> {
    if !crate::effects::holds_copying_effects(n) {
        return Some(measure(symbols, n));
    }
    // A measure that is cut short must not stay in `symbols`.
    let own = symbols.unmeasured();
    with_effect_copy_work(work, || crate::effects::measuring_effects(|| measure(&own, n)))
}

fn with_effect_copy_work<T>(mut work: usize, evaluate: impl FnOnce() -> T) -> Option<T> {
    vectorcraft_doc::live::with_inner_placement_work(&mut work, || (evaluate(), 0)).map(|(art, _)| art)
}

/// The bounds an image or a picture of all that `n` paints is sized by: [`painted_bounds`], or for art
/// with brushed strokes its [`effect_bounds`] and the brush art drawn, without the room for the points
/// it can run to at corners. `n` itself counts as visible.
pub fn painted_extent(doc: &Document, n: &Node) -> Option<Rect> {
    as_drawn(doc, n, painted_extent_with)
}

/// [`painted_extent`] with symbol instances measured by their art in `symbols`.
pub fn painted_extent_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !brush_fx::holds_brushed(symbols, n) {
        return painted_bounds_with(symbols, n);
    }
    let mut shown = std::borrow::Cow::Borrowed(n);
    if !n.visible {
        shown.to_mut().visible = true;
    }
    let n: &Node = &shown;
    brush_fx::without_points(|| {
        with_brush_art(symbols, n, || fx::made_live_brush_art(symbols, n), || fx::brush_art_bounds(symbols, n), |symbols| effect_bounds(symbols, n))
    })
}

/// The bounds of `n` that `bounds` measures, grown to its brush art. `live` gives that art when it
/// holds all the brush art of the live objects and symbol instances in `n`
/// ([`fx::made_live_brush_art`]); `bounds` then measures each brushed stroke by its width
/// ([`fx::boxes_beside_brush_art`]). Otherwise `bounds` leaves room for the brush art in them, and
/// `brush_art` measures all of it.
fn with_brush_art(
    symbols: &SymbolBoxes,
    n: &Node,
    live: impl FnOnce() -> Option<Option<Rect>>,
    brush_art: impl FnOnce() -> Option<Rect>,
    bounds: impl FnOnce(&SymbolBoxes) -> Option<Rect>,
) -> Option<Rect> {
    let Some(art) = fx::sharing_live_brushes(live) else { return craft_geom::union_opt(bounds(symbols), brush_art()) };
    let own = fx::boxes_beside_brush_art(symbols, n);
    craft_geom::union_opt(brush_fx::without_brush_art(|| bounds(&own)), art)
}

enum BrushHitBounds {
    Cull(Option<Rect>),
    Drawn(Option<Rect>),
    Rows(Vec<Rect>),
}

/// Check whether an object's brush art would meet an area if shown. The callback takes a node,
/// its clipping role, an area, and whether an exact result is required. For a clipping path, only
/// its painted parts count. The containers contribute only their own strokes, separately for each
/// painted member. Each node and role shares its bounds across areas and passes.
pub fn with_path_brush_hits<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node, bool, Rect, bool) -> bool) -> R) -> R {
    let _brush_owners = BrushOwners::name();
    let _reads = symbols.document().use_prepared_placed_reads();
    let brushes = vectorcraft_brush::BrushLookup::default();
    let cache = RefCell::new(HashMap::new());
    f(&|n, as_clip, area, exact| {
        let meets = |b: Rect| b.overlaps(area);
        let mut kept = cache.borrow_mut();
        let bounds = kept.entry((n.id, as_clip)).or_insert_with(|| brush_cull_boxes(symbols, &brushes, n, as_clip));
        match *bounds {
            BrushHitBounds::Drawn(b) => return b.is_some_and(meets),
            BrushHitBounds::Rows(ref boxes) => return boxes.iter().copied().any(meets),
            BrushHitBounds::Cull(Some(b)) => {
                let hit = meets(b);
                if !hit || !exact {
                    return hit;
                }
            }
            BrushHitBounds::Cull(None) => {}
        }
        let drawn = fx::object_brush_bounds(symbols, &brushes, &shown_for_brush(n, as_clip), as_clip);
        *bounds = BrushHitBounds::Drawn(drawn);
        drawn.is_some_and(meets)
    })
}

fn brush_cull_boxes(symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node, as_clip: bool) -> BrushHitBounds {
    let cull = || BrushHitBounds::Cull(fx::object_brush_cull_bounds(symbols, brushes, &shown_for_brush(n, as_clip), as_clip));
    if as_clip {
        return if brush_fx::holds_brushed(symbols, n) { cull() } else { BrushHitBounds::Drawn(None) };
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } if vectorcraft_brush::has_brush(n) => {
            BrushHitBounds::Rows(fx::container_brush_boxes(symbols, brushes, &shown_for_brush(n, false)))
        }
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } if brush_fx::holds_brushed(symbols, n) => cull(),
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) if fx::can_hold_brush(symbols, n) => {
            BrushHitBounds::Cull(None)
        }
        _ => BrushHitBounds::Drawn(None),
    }
}

/// `n` as if it were shown. A clipping path made of pieces ([`vectorcraft_doc::NodeExtras::clip_pieces`])
/// paints as one path, so its hidden pieces are shown too.
fn shown_for_brush(n: &Node, as_clip: bool) -> Cow<'_, Node> {
    if as_clip && n.extras().clip_pieces {
        return shown_pieces(n);
    }
    let mut shown = Cow::Borrowed(n);
    // The clip paint split itself checks visibility when extracting a text background.
    if !n.visible {
        shown.to_mut().visible = true;
    }
    if n.is_template()
        && let NodeKind::Layer { template, .. } = &mut shown.to_mut().kind
    {
        *template = false;
    }
    shown
}

/// `n` and the pieces in it, at every depth of its plain groups, as if they were shown. Only hidden
/// pieces and the groups that hold them are copied.
fn shown_pieces(n: &Node) -> Cow<'_, Node> {
    let mut shown = Cow::Borrowed(n);
    if !n.visible {
        shown.to_mut().visible = true;
    }
    let NodeKind::Group { children, clip: false } = &n.kind else { return shown };
    for (i, piece) in children.iter().enumerate() {
        if let Cow::Owned(piece) = shown_pieces(piece)
            && let Some(slot) = shown.to_mut().children_mut().and_then(|pieces| pieces.get_mut(i))
        {
            *slot = Arc::new(piece);
        }
    }
    shown
}

/// [`painted_bounds`] of `n` without the room it leaves for brush art past the brushed strokes of
/// `n` and of a symbol instance's art (the brush art of the objects in a blend, envelope or repeat
/// still counts). A group or layer without effects of its own that does not clip is measured by
/// its members, leaving out the transparent source art of a Shaper group as
/// [`Node::visual_bounds_with`] does; one with a Pathfinder effect is measured by its members, and
/// also by the effect's painted result pieces, which can draw past them. A clipping layer whose
/// Pathfinder effect replaces its members is measured by the region its clip shows and by the result's
/// objects that paint past it. Symbol instances are measured by their art in `symbols`; branching external art uses
/// conservative viewport bounds after the shared output placement limit.
pub fn effect_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let _brushes = BrushOwners::name();
    brush_fx::without_points(|| effect_bounds_with(symbols, n, None, None))
}

/// [`effect_bounds`] of `n` for an export's crop: type in it, in the symbols and live objects it
/// shows too, is measured by the outlines of its letters and their strokes. [`effect_bounds`] keeps
/// the layout box of type with room for the longest miters its strokes can have. The brush art of the
/// objects in a blend, envelope or repeat is measured by what it paints, where [`effect_bounds`] leaves
/// room for the farthest it could reach. `None` when `n` draws only blank type.
pub fn export_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let _brushes = BrushOwners::name();
    brush_fx::without_points(|| letters_bounds(symbols, n))
}

fn letters_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !fx::export_measures_paint(symbols, n) {
        return effect_bounds(symbols, n);
    }
    match &n.kind {
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false }
            if !fx::has_object_fx(n) && !crate::effects::has_pathfinder(n) && n.extras().shaper.is_none() =>
        {
            fx::sharing_live_brushes(|| children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, letters_bounds(symbols, c))))
        }
        _ => fx::export_cull_bounds(symbols, n),
    }
}

/// [`effect_bounds`] of `n` without any brush art, in live objects, symbol art, placed documents and
/// under effects too: each brushed stroke is measured by its width. The dots of a Vector Halftone
/// still count where the brush art they are made from puts them.
pub fn effect_bounds_without_brush_art(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    // `symbols` may have kept measures of symbol art with its brush art.
    let symbols = symbols.unmeasured();
    brush_fx::without_brush_art(|| effect_bounds(&symbols, n))
}

/// What `f` returns, given the measure of [`export_bounds`]. Objects measured one by one share its
/// limits, as the members of one group do.
pub fn export_bounds_each<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>) -> R) -> R {
    fx::sharing_live_brushes(|| f(&|n| export_bounds(symbols, n)))
}

/// [`export_bounds_each`] without any brush art, as [`effect_bounds_without_brush_art`] leaves it out.
pub fn export_bounds_without_brush_art_each<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>) -> R) -> R {
    // `symbols` may have kept measures of symbol art with its brush art.
    let symbols = symbols.unmeasured();
    brush_fx::without_brush_art(|| export_bounds_each(&symbols, f))
}

/// [`export_bounds`] of `n` grown to the brush art its brushed strokes draw, and to that of the
/// objects, symbol instances and placed documents in it: what an export crops to so that it holds
/// all of `n`.
pub fn output_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    output_bounds_each(symbols, |measure| measure(n))
}

/// What `f` returns, given the measure of [`output_bounds`]. Objects measured one by one share what the
/// measure reads and its limits, as the members of one group do.
pub fn output_bounds_each<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>) -> R) -> R {
    let _brushes = BrushOwners::name();
    fx::brush_art_bounds_each(symbols, |brush_art| {
        export_bounds_each(symbols, |bounds| f(&|n| fx::keeping_live_brush_art([n], || craft_geom::union_opt(bounds(n), brush_art(n)))))
    })
}

impl crate::Renderer {
    /// [`effect_bounds`] of `n`, its 3D art measured as this renderer draws and keeps it
    /// (`Renderer::bounds_of`): a pass that measures the same objects again, over each
    /// artboard of an export, builds each solid once. What it keeps is measured with the symbol
    /// boxes it was first measured with, and found by the objects' addresses: give each document,
    /// and each kind of `symbols`, its own renderer. What it keeps is measured again when placed
    /// files are read or let go, the fonts change, plug-ins are installed or removed, or stroke trimming changes.
    pub fn effect_bounds(&mut self, symbols: &SymbolBoxes, n: &Arc<Node>) -> Option<Rect> {
        self.check_reads_and_fonts();
        self.check_trim_lobes();
        if crate::effects::plugin_revision() != self.plugin_revision {
            self.check_plugins(symbols.document());
        }
        let _brushes = BrushOwners::name();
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
                    .fold(members, |acc, c| craft_geom::union_opt(acc, fx::effect_cull_bounds(symbols, &painted_result_art(symbols.document(), c))))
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
            clipping_result_bounds_with(symbols, n, &items, fx::plain_cull_bounds(symbols, n), |c| {
                let painted = painted_result_held(symbols.document(), c, renderer.as_deref_mut());
                effect_bounds_with(symbols, &painted, Some(&painted), renderer.as_deref_mut())
            })
        }
        _ => match (renderer, held) {
            // Viewport bounds include unpainted Pathfinder pieces and leave room for brush art, at
            // the corners of its paths too. External art can contain Pathfinder results even when the
            // instance or placed document does not. Reuse viewport bounds only without those
            // dependencies, or for an object's own 3D art.
            (Some(r), Some(a))
                if !brush_fx::holds_brushed(symbols, a) && (!crate::node_checks::holds_output_art(n) || crate::node_checks::measures_three_d(n)) =>
            {
                r.bounds_of(symbols, a)
            }
            _ => fx::effect_cull_bounds(symbols, n),
        },
    }
}

/// Bounds of `shown`, the region a clipping layer shows, and the art its Pathfinder result draws past it.
/// Kept members use `member_bounds`, which omits blank result descendants. Geometry that
/// clips or supplies container paint or a Rasterize image remains intact.
pub(crate) fn clipping_result_bounds_with(
    symbols: &SymbolBoxes,
    n: &Node,
    items: &[Arc<Node>],
    shown: Option<Rect>,
    mut member_bounds: impl FnMut(&Arc<Node>) -> Option<Rect>,
) -> Option<Rect> {
    let retained: std::collections::HashSet<*const Node> = n.children().into_iter().flatten().map(Arc::as_ptr).collect();
    container_result_pieces(n, items).filter(|c| result_piece_paints(c)).fold(shown, |acc, c| {
        let bounds = if retained.contains(&Arc::as_ptr(c)) {
            member_bounds(c)
        } else {
            fx::effect_cull_bounds(symbols, &painted_result_art(symbols.document(), c))
        };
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
/// Containers need an appearance that can paint or painted descendants. Zero object opacity
/// omits output paint; clipping geometry and viewport bounds are measured separately.
pub(crate) fn result_piece_paints(n: &Node) -> bool {
    if n.opacity <= 0.0 {
        return false;
    }
    let paints = |e: &vectorcraft_doc::Effect| e.visible && !crate::effects::is_geometry_only(&e.id);
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            n.appearance.items.iter().any(|i| crate::effects::paints(i) || (crate::effects::draws_effects(n, i) && i.effects().iter().any(paints)))
                || n.appearance.effects.iter().any(paints)
        }
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
            *clip
                || n.appearance
                    .items
                    .iter()
                    .any(|i| crate::effects::paints(i) || (crate::effects::draws_effects(n, i) && i.effects().iter().any(paints)))
                || n.appearance.effects.iter().any(paints)
                || children
                    .iter()
                    .skip(usize::from(n.extras().shaper.is_some()))
                    .any(|c| c.visible && !c.is_guide() && !c.is_template() && result_piece_paints(c))
        }
        _ => true,
    }
}

/// Effects that can generate paint from an otherwise blank container still need its source
/// geometry: Crop Marks locates its marks there, while Rasterize and SVG filters size an image.
pub(crate) fn needs_result_source(n: &Node) -> bool {
    crate::effects::has_crop_marks(n)
        || crate::effects::raster_effects(&n.appearance.effects)
            .iter()
            .any(|fx| matches!(fx, crate::effects::RasterFx::Rasterize(_) | crate::effects::RasterFx::Pixel(crate::effects::pixel::PixelFx::Svg(_))))
}

/// A result member with blank descendants omitted. Evaluate geometry before filtering so its
/// reference bounds stay intact. Clips, container paint and paint-generating effects still use source geometry.
pub(crate) fn painted_result_art(doc: &Document, n: &Node) -> Node {
    (*painted_result_arc(doc, &Arc::new(n.clone()))).clone()
}

/// Keep a filtered tree by its source for a pass over artboards. Unchanged members retain their
/// document identity, including the solids whose geometry and effect art the renderer caches.
pub(crate) fn painted_result_held(doc: &Document, n: &Arc<Node>, renderer: Option<&mut crate::Renderer>) -> Arc<Node> {
    let Some(r) = renderer else { return painted_result_arc(doc, n) };
    let key = Arc::as_ptr(n) as usize;
    if let Some((source, art)) = r.pass_result_art.get(&key)
        && Arc::ptr_eq(source, n)
    {
        return art.clone();
    }
    let (art, solids) = crate::effects::counting_three_d_members(|| painted_result_arc(doc, n));
    r.stats.three_d_built += solids;
    if !Arc::ptr_eq(n, &art) && !crate::effects::render_allowance::refused() {
        r.pass_result_art.insert(key, (n.clone(), art.clone()));
    }
    art
}

fn painted_result_arc(doc: &Document, n: &Arc<Node>) -> Arc<Node> {
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        || n.clips()
        || n.appearance.items.iter().any(crate::effects::draws)
        || needs_result_source(n)
    {
        return n.clone();
    }
    let evaluated = crate::effects::measuring_three_d_members(|| crate::effects::drawn_container(Some(doc), n));
    let source = evaluated.as_ref().unwrap_or(n);
    let skip = usize::from(source.extras().shaper.is_some());
    let Some(children) = source.children() else { return n.clone() };
    // Shaper metadata makes bounds consumers skip child zero. Keep that source slot intact.
    let painted: Vec<_> = children
        .iter()
        .take(skip)
        .cloned()
        .chain(
            children
                .iter()
                .skip(skip)
                .filter(|c| c.visible && !c.is_guide() && !c.is_template() && result_piece_paints(c))
                .map(|c| painted_result_arc(doc, c)),
        )
        .collect();
    if evaluated.is_none() && children.len() == painted.len() && children.iter().zip(&painted).all(|(a, b)| Arc::ptr_eq(a, b)) {
        return n.clone();
    }
    let mut art = evaluated.unwrap_or_else(|| (**n).clone());
    if let Some(children) = art.children_mut() {
        *children = painted;
    }
    Arc::new(art)
}

/// Omit unpainted results after container evaluation, including nested operations whose effects
/// evaluation has removed. Source container IDs also identify their evaluated placements.
/// Filtering after geometry preserves Transform's reference bounds. Clipping geometry and the
/// source geometry of remaining paint-generating effects stay whole.
pub(crate) fn retain_painted_results(doc: &Document, source: &Node, art: &mut Node) {
    let mut operations = std::collections::HashSet::new();
    source.walk(&mut |n| {
        if crate::effects::has_pathfinder(n) {
            operations.insert(n.id);
        }
    });
    if operations.is_empty() {
        return;
    }
    fn retain(doc: &Document, art: &mut Node, operations: &std::collections::HashSet<vectorcraft_doc::NodeId>, in_result: bool) {
        if !matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return;
        }
        // Remaining effects can still generate paint using blank source geometry.
        if needs_result_source(art) {
            return;
        }
        // A parent's Pathfinder can retain whole child containers with live geometry effects.
        // Bake those effects while their reference geometry is intact, before pruning descendants.
        if (in_result || operations.contains(&art.id))
            && crate::effects::has_geometry(&art.appearance.effects)
            && let Some(evaluated) = crate::effects::measuring_three_d_members(|| crate::effects::drawn_container(Some(doc), art))
        {
            *art = evaluated;
            if needs_result_source(art) {
                return;
            }
        }
        // Retained operations still need their source geometry when their own appearance runs.
        let result = (in_result || operations.contains(&art.id))
            && !crate::effects::has_pathfinder(art)
            && !art.clips()
            && !art.appearance.items.iter().any(crate::effects::draws);
        let preserved = usize::from(!art.clips() && art.extras().shaper.is_some());
        let clip = art.clipping_path_index();
        let Some(children) = art.children_mut() else { return };
        // Preserve source members: clipping geometry and Shaper source geometry.
        for (_, child) in children.iter_mut().enumerate().skip(preserved).filter(|(i, _)| Some(*i) != clip) {
            if matches!(child.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                retain(doc, Arc::make_mut(child), operations, result);
            }
        }
        if result {
            let mut index = 0;
            children.retain(|child| {
                let keep = index < preserved || (child.visible && !child.is_guide() && !child.is_template() && result_piece_paints(child));
                index += 1;
                keep
            });
        }
    }
    retain(doc, art, &operations, false);
}

/// Bounds of what `n` draws with its own and its members' geometry effects applied and with the
/// reach of its own and its members' raster effects, measured as [`Node::visual_bounds_with`]
/// measures art without effects, and type that can draw past that box (miter spikes, underline and
/// strikethrough bars, letters outside its area or off its path) by its outlines. The brush art of a
/// clipping path, of a blend, envelope or repeat and of a placed document can reach past it
/// ([`drawn_bounds_with_brush_art`]).
pub fn drawn_bounds(doc: &Document, n: &Node) -> Option<Rect> {
    as_drawn(doc, n, drawn_bounds_with)
}

/// [`drawn_bounds_with_brush_art`] of `n` without the template layers and the paths made into guides in
/// it, which an export leaves out: what Object › Rasterize makes its image over. `None` when `n` draws
/// nothing else.
pub fn rasterize_bounds(doc: &Document, n: &Node) -> Option<Rect> {
    as_drawn(doc, n, rasterize_bounds_with)
}

/// [`rasterize_bounds`] with symbol instances and placed files measured as [`drawn_bounds_with`]
/// measures them.
pub fn rasterize_bounds_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    bounds_without_items(symbols, n, crate::view_items::ViewItems::EXPORT)
}

/// [`rasterize_bounds_with`] that takes in the template layers in `n`: what `n` paints, without the paths
/// made into guides in it. The effects of `n` are measured with those guides, as the canvas runs them.
pub fn drawn_bounds_without_guides_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    bounds_without_items(symbols, n, crate::view_items::ViewItems { templates: false, guides: true })
}

/// The bounds of what `n`, without the view `items` in it, draws, its brush art included.
fn bounds_without_items(symbols: &SymbolBoxes, n: &Node, items: crate::view_items::ViewItems) -> Option<Rect> {
    with_brush_art(
        symbols,
        n,
        || fx::made_live_brush_art_without(symbols, n, items),
        || fx::brush_art_bounds_without(symbols, n, items),
        |symbols| with_placed_resources(symbols, n, |symbols| fx::painted_reach_without(symbols, n, items)),
    )
}

/// The bounds of the brush art that `n` draws, including brush art in its members, symbol instances and
/// placed documents and the raster effects on that art. For a clip group, only the clipping path counts.
/// If `n` can draw a brush and has a 3D effect such as Revolve, all of the effect's art counts.
/// `None` when there is no art to measure.
pub fn brush_art_bounds_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    fx::brush_art_bounds_without(symbols, n, crate::view_items::ViewItems::EXPORT)
}

/// Does the brush art of `n` meet `meets_area`? The gaps between plain group members are empty.
pub fn brush_art_meets_with(symbols: &SymbolBoxes, n: &Node, meets_area: impl Fn(Rect) -> bool) -> bool {
    fx::brush_art_meets_without(symbols, n, crate::view_items::ViewItems::EXPORT, meets_area)
}

/// Does art that [`rasterize_bounds`] of `n` measures lie in `area`? The gap between the members of a
/// plain group or layer holds none; any other object fills its box.
pub fn rasterizes_in(doc: &Document, n: &Node, area: Rect) -> bool {
    as_drawn(doc, n, |symbols, n| {
        with_placed_resources(symbols, n, |symbols| fx::paints_in_without(symbols, n, crate::view_items::ViewItems::EXPORT, area))
    })
}

/// [`drawn_bounds`] with symbol instances measured by their art in `symbols` (made with
/// [`Document::symbol_boxes`]). Art that shows placed files is measured with the resources of the
/// files read, as the canvas draws it.
pub fn drawn_bounds_with(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    with_placed_resources(symbols, n, |symbols| fx::painted_reach(symbols, n))
}

/// `measure` with `symbols`, or with the resources of the files read when `n` shows placed files.
fn with_placed_resources<R>(symbols: &SymbolBoxes, n: &Node, measure: impl FnOnce(&SymbolBoxes) -> R) -> R {
    let _brushes = BrushOwners::name();
    // Asked first, as `symbols` keep the answer: without a file read, `n` is not walked.
    let placed = symbols.placed_resources().filter(|_| crate::effects::shows_placed_document(symbols, n));
    let placed = placed.as_deref().map(Document::symbol_boxes);
    brush_fx::without_points(|| measure(placed.as_ref().unwrap_or(symbols)))
}

/// [`drawn_bounds_with`] without the reach of `n`'s own raster effects: what they run on.
pub fn effect_source_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    fx::drawn_bounds(symbols, n)
}

/// [`drawn_bounds`] of `n` grown to the brush art its brushed strokes draw, and to that of the
/// objects, symbol instances and placed documents in it, as [`output_bounds`] takes it in: what a
/// picture of `n` alone covers. Without brush art it is [`drawn_bounds`], which leaves less room around
/// some live objects and type than [`output_bounds`].
pub fn drawn_bounds_with_brush_art(doc: &Document, n: &Node) -> Option<Rect> {
    as_drawn(doc, n, |symbols, n| drawn_bounds_with_brush_art_each(symbols, |measure| measure(n)))
}

/// Measure objects as [`drawn_bounds_with_brush_art`] does, using one brush measurement pass.
/// The objects share the brush lookups, placement allowance and cached measurements.
pub fn drawn_bounds_with_brush_art_each<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>) -> R) -> R {
    let _brushes = BrushOwners::name();
    fx::with_brush_art_bounds(symbols, |brush_art, _, work| {
        let live = |n: &Node| fx::made_live_brush_art_within(symbols, n, work);
        f(&|n| with_brush_art(symbols, n, || live(n), || brush_art(n), |symbols| drawn_bounds_with(symbols, n)))
    })
}

/// Measure objects as [`drawn_bounds_with_brush_art`] does, each in the boxes given with it and with a
/// placement allowance of its own: its bounds do not depend on the objects measured before it. The
/// objects are in one document and share the brush lookups.
pub fn drawn_bounds_with_brush_art_apart<R>(f: impl FnOnce(&dyn Fn(&SymbolBoxes, &Node) -> Option<Rect>) -> R) -> R {
    let _brushes = BrushOwners::name();
    let brushes = vectorcraft_brush::BrushLookup::default();
    brush_fx::without_points(|| {
        f(&|symbols, n| {
            let live = || fx::made_live_brush_art_with(symbols, &brushes, n);
            let brush_art = || fx::object_brush_bounds(symbols, &brushes, n, false);
            with_brush_art(symbols, n, live, brush_art, |symbols| drawn_bounds_with(symbols, n))
        })
    })
}

/// For a path, compound path, type, image or symbol instance whose own Rasterize effect is followed by
/// Transform effects that move or copy the art ([`crate::effects::rasterize_stage`]): `n` with those Transform
/// effects hidden, which the image is made of, and the maps they place the image by, the lowest
/// first (one per copy, the original's last). The canvas draws the image on its own pixel grid and
/// places it, and the room around the art, through each map. `None` for other objects.
pub fn rasterize_stage(doc: &Document, n: &Node) -> Option<(Node, Vec<craft_geom::Affine>)> {
    fx::rasterize_stage(doc, n)
}

/// The outline, with `n`'s geometry effects applied, that the canvas clips `n`'s Rasterize with
/// Create Clipping Mask to: after a Rasterize effect on white, the box of its image in each place it
/// is drawn. Use [`drawn_outline_on_pixels`] for the clipping mask of Object › Rasterize.
pub fn drawn_outline(doc: &Document, n: &Node) -> Option<(BezPath, FillRule)> {
    as_drawn(doc, n, drawn_outline_with)
}

/// [`drawn_outline`] with the symbols of instances found in `symbols` (made with
/// [`Document::symbol_boxes`]).
pub fn drawn_outline_with(symbols: &SymbolBoxes, n: &Node) -> Option<(BezPath, FillRule)> {
    fx::drawn_outline(symbols, n)
}

/// [`drawn_outline`] of `n` for an image drawn with `view` and `anti_alias`. Type anti-aliasing
/// snaps live type to the output image's whole pixels. A Rasterize effect of its own places the
/// letters according to that effect's grid and anti-aliasing.
pub fn drawn_outline_on_pixels(doc: &Document, n: &Node, view: craft_geom::Affine, anti_alias: AntiAlias) -> Option<(BezPath, FillRule)> {
    as_drawn(doc, n, |symbols, n| fx::drawn_outline_on_pixels(symbols, n, (view, anti_alias)))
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

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Effect, NodeId};

    use super::*;

    /// A group whose Transform effect makes 9 copies of its square, each 10 pt further right. Past the
    /// room for them it is measured without the effect, and the boxes of its symbols keep nothing of it.
    #[test]
    fn a_measure_past_the_limit_leaves_the_effects_out() {
        let d = Document::new(200.0, 200.0);
        let square = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut group = Node::group(NodeId(2), vec![Arc::new(square)]);
        let plain = group.clone();
        group.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 10, "copies": 9}), visible: true }];
        let symbols = d.symbol_boxes();
        let whole = drawn_bounds_with(&symbols, &group).unwrap();
        let without = plain.visual_bounds_with(&symbols).unwrap();
        assert!(whole.width() > without.width() + 80.0, "{whole:?} {without:?}");
        assert_eq!(bounds_within(&symbols, &group, 1000, drawn_bounds_with), Some(whole));
        assert_eq!(bounds_within(&symbols, &group, 5, drawn_bounds_with), Some(without));
        assert_eq!(bounds_within(&symbols, &plain, 0, drawn_bounds_with), drawn_bounds_with(&symbols, &plain), "no copies, no limit");
    }

    /// The same group with a wide brush on its own stroke: past the room for its copies, its painted
    /// bounds leave them out and still hold the brush art of the square.
    #[test]
    fn painted_bounds_past_the_limit_leave_room_for_brush_art() {
        let mut d = Document::new(200.0, 200.0);
        let nib = vectorcraft_brush::Calligraphic { roundness: 100.0, size: 100.0, ..Default::default() };
        vectorcraft_brush::store(
            &mut d,
            &[vectorcraft_brush::Brush { name: "Wide nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) }],
        );
        let square = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut group = Node::group(NodeId(2), vec![Arc::new(square)]);
        let mut stroke = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        stroke.brush = Some("Wide nib".into());
        group.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        group.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 1000, "copies": 9}), visible: true }];
        let symbols = d.symbol_boxes();
        let whole = painted_bounds_within(&symbols, &group, 100_000).unwrap();
        assert!(whole.x1 > 9050.0, "{whole:?}");
        let past = painted_bounds_within(&symbols, &group, 5).unwrap();
        assert!(past.x1 < 1000.0, "the copies are left out: {past:?}");
        assert!(past.contains_rect(Rect::new(-50.0, -50.0, 60.0, 60.0)), "{past:?}");

        // A clipping path keeps the brush art of the other members inside it.
        let effects = std::mem::take(&mut group.appearance.effects);
        let frame = Node::path(NodeId(3), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let mut clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(frame), Arc::new(group)], clip: true });
        clipped.appearance.effects = effects;
        assert_eq!(painted_bounds_within(&symbols, &clipped, 5), clipped.visual_bounds_with(&symbols));
    }
}
