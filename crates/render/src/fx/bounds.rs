use super::predicates::{has_fx, has_object_fx, is_container};
use super::raster::doc_raster_ppi;
use super::{
    Affine, AppearanceItem, Arc, BezPath, Document, Effect, FillRule, GeomContext, Node, NodeKind, PathEl, Rect, Renderer, Shape, SymbolBoxes,
    effects,
};
use vectorcraft_doc::symbol_overrides::{SymbolOverride, dynamic_art, reach_past_art};
use vectorcraft_effects::{glyphs_box, past_box};

/// Maximum external art placements expanded for one output measurement before conservative fallback.
const OUTPUT_PLACEMENTS: usize = 256;

#[derive(PartialEq, Eq, Hash)]
struct PlacedExtentKey {
    source: usize,
    // Selects the prepared resource prefix, including nested placed-file reads.
    placement: String,
    depth: usize,
    after_reshape: bool,
    brush: bool,
    letters: bool,
}

struct PlacedExtent {
    source: Arc<vectorcraft_doc::placed_document::ReadDocument>,
    bounds: Option<Rect>,
}

#[derive(PartialEq, Eq, Hash)]
struct SymbolExtentKey {
    document: *const Document,
    source: *const Node,
    // Unmodified instances share source bounds; overrides keep their authored instance key.
    instance: Option<vectorcraft_doc::NodeId>,
    placed_depth: usize,
    placed_prefix: String,
    after_reshape: bool,
    brush: bool,
    letters: bool,
}

struct SymbolExtent {
    source: Arc<Node>,
    bounds: Option<Rect>,
}

struct OutputWork {
    remaining: std::cell::Cell<usize>,
    depth: std::cell::Cell<usize>,
    placed_prefix: std::cell::RefCell<String>,
    placed: std::cell::RefCell<std::collections::HashMap<PlacedExtentKey, PlacedExtent>>,
    symbols: std::cell::RefCell<std::collections::HashMap<SymbolExtentKey, SymbolExtent>>,
    /// Measure type by what its letters and their strokes paint ([`letters_bounds`]) instead of by
    /// its layout box with room for miters.
    letters: std::cell::Cell<bool>,
    /// How many inline graphics hold the art now measured ([`inline_image_bounds`]).
    inline_depth: std::cell::Cell<u32>,
}

impl OutputWork {
    fn new(remaining: usize) -> Self {
        Self {
            remaining: std::cell::Cell::new(remaining),
            depth: std::cell::Cell::new(0),
            placed_prefix: Default::default(),
            placed: Default::default(),
            symbols: Default::default(),
            letters: std::cell::Cell::new(false),
            inline_depth: std::cell::Cell::new(0),
        }
    }

    /// Runs `measure` with type measured by its layout box.
    fn without_letters<T>(&self, measure: impl FnOnce() -> T) -> T {
        let letters = self.letters.replace(false);
        let out = measure();
        self.letters.set(letters);
        out
    }
}

pub(super) fn node_bezpath(n: &Node) -> Option<BezPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.to_bezpath()),
        NodeKind::Compound { children, .. } => {
            let mut bp = BezPath::new();
            for c in children {
                if let Some(p) = c.path_data() {
                    bp.extend(p.to_bezpath());
                }
            }
            Some(bp)
        }
        _ => None,
    }
}

/// The box geometry effects on `bp` work from: the object's geometric bounds, lone anchors
/// included, as [`craft_geom::PathData::bounds`] measures them.
pub(super) fn reference_box(bp: &BezPath) -> Rect {
    craft_geom::path::anchored_curve_bounds(bp).unwrap_or_default()
}

pub(super) fn apply(effects: &[Effect], bp: &BezPath, ctx: &GeomContext) -> BezPath {
    if !effects::has_geometry(effects) || bp.elements().is_empty() {
        return bp.clone();
    }
    effects::apply_geometry_bez(effects, bp, reference_box(bp), ctx)
}

/// The object-level effected geometry of `n` (base path `bp`), with the swatches and patterns that
/// live-effect plug-ins painting their pieces name looked up in `doc`.
pub(crate) fn effected_path(doc: &Document, n: &Node, bp: &BezPath) -> BezPath {
    apply(&n.appearance.effects, bp, &GeomContext { doc: Some(doc), ..GeomContext::of(n) })
}

#[cfg(test)]
thread_local! {
    static GEOMETRY_EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn geometry_evaluations() -> usize {
    GEOMETRY_EVALUATIONS.get()
}

/// [`apply`], and how gradients follow the effects ([`effects::Carry`]).
pub(super) fn apply_carrying(effects: &[Effect], bp: &BezPath, ctx: &GeomContext) -> (BezPath, effects::Carry) {
    if !effects::has_geometry(effects) || bp.elements().is_empty() {
        return (bp.clone(), effects::Carry::default());
    }
    #[cfg(test)]
    GEOMETRY_EVALUATIONS.set(GEOMETRY_EVALUATIONS.get() + 1);
    effects::apply_geometry_bez_carrying(effects, bp, reference_box(bp), ctx)
}

/// [`effected_path`], and how `n`'s gradients follow its effects.
pub(crate) fn effected_path_carrying(doc: &Document, n: &Node, bp: &BezPath) -> (BezPath, effects::Carry) {
    apply_carrying(&n.appearance.effects, bp, &GeomContext { doc: Some(doc), ..GeomContext::of(n) })
}

/// `n`, a path or compound path whose own Rasterize effect is followed by Transform effects that
/// move or copy its image ([`effects::rasterize_stage`]), with those Transform effects hidden, and
/// the maps they place the image by, the lowest first ([`effects::stage_maps`]): the image is made
/// of that node's art on its own pixel grid, then drawn through each map. `None` for any other
/// object, when the node without those Transform effects is drawn through its art
/// ([`has_object_fx`]: Crop Marks, a 3D effect…), and when the art before the Transform effects is
/// empty.
pub(crate) fn rasterize_stage(doc: &Document, n: &Node) -> Option<(Node, Vec<Affine>)> {
    if !has_fx(n) {
        return None;
    }
    let at = effects::rasterize_stage(&n.appearance.effects, n.id.0)?;
    let mut stage = n.clone();
    stage.appearance.effects = effects::staged_effects(&n.appearance.effects, &at);
    if has_object_fx(&stage) {
        return None;
    }
    let (g, carry) = effected_path_carrying(doc, &stage, &node_bezpath(n)?);
    let mut ran = n.appearance.effects.clone();
    carry.hide_skipped(&mut ran);
    let maps = effects::stage_maps(&ran, &at, &craft_geom::PathData::from_bezpath(&g), n.id.0)?;
    Some((stage, maps))
}

/// Does `map` ([`rasterize_stage`]) place an image? Not when it flattens it to a line or a point,
/// which leaves nothing to draw.
pub(crate) fn places(map: Affine) -> bool {
    let det = map.determinant();
    det.is_finite() && det.abs() > 1e-12
}

/// The box the maps of [`rasterize_stage`] take `b` to, all placements together; `None` when each
/// one flattens it ([`places`]).
pub(crate) fn staged_reach(maps: &[Affine], b: Rect) -> Option<Rect> {
    maps.iter().filter(|m| places(**m)).map(|m| m.transform_rect_bbox(b)).reduce(|a, r| a.union(r))
}

pub(super) fn item_effects(item: &AppearanceItem) -> &[Effect] {
    match item {
        AppearanceItem::Fill(f) => &f.effects,
        AppearanceItem::Stroke(s) => &s.effects,
    }
}

/// The raster effects of `item`, a fill or stroke of `n`, as they are drawn: each one following its
/// own Transform effects and `n`'s ([`effects::item_effects_in`]).
pub(super) fn item_raster(n: &Node, item: &AppearanceItem) -> Vec<effects::RasterFx> {
    effects::raster_effects_of(&effects::item_effects_in(&n.appearance.effects, item_effects(item), n.id.0), n.id.0)
}

/// Visual bounds including geometry effects, stroke outsets and shadows/glows (symbol instances
/// measured by their art from `symbols`).
pub(crate) fn visual_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if let Some(art) = painted_art(symbols, n) {
        return art.visual_bounds_with(symbols).map(|r| with_raster_reach(symbols, n, r));
    }
    // Copies that each carry the raster effects listed before their Transform effect reach as far
    // as each copy's raster effects paint, and the raster effects after it spread them all,
    // as do copies whose fills and strokes each carry their own raster effects.
    if (effects::copies_carry_raster(n) || effects::has_copied_row_raster(n))
        && let Some(art) = effects::reshape(Some(symbols.document()), n, None)
    {
        return cull_bounds(symbols, &art);
    }
    // A Rasterize image moved or copied by the Transform effects after it reaches as far as the
    // maps take what the art before them reaches, the image included.
    if let Some((stage, maps)) = rasterize_stage(symbols.document(), n) {
        return staged_reach(&maps, visual_bounds(symbols, &stage)?);
    }
    let bp = node_bezpath(n)?;
    visual_path_bounds(symbols, n, &bp, None)
}

/// The path's ordinary visual bounds, optionally keeping the geometry already evaluated for its
/// appearance items. The renderer supplies the exact same path and item inputs when drawing it.
pub(super) fn visual_path_bounds(
    symbols: &SymbolBoxes,
    n: &Node,
    bp: &BezPath,
    mut measured: Option<(&mut [Option<super::entries::ItemGeom>], &mut usize)>,
) -> Option<Rect> {
    let ctx = GeomContext { doc: Some(symbols.document()), ..GeomContext::of(n) };
    let (g, carry) = effected_path_carrying(symbols.document(), n, bp);
    let ctx = ctx.after(&carry);
    // The raster effects reach as far as they are drawn: following only the Transform effects
    // that moved the art ([`effects::Carry::hide_skipped`]).
    let mut ran = std::borrow::Cow::Borrowed(n);
    if carry.skipped() {
        carry.hide_skipped(&mut ran.to_mut().appearance.effects);
    }
    let mut r: Option<Rect> = drawn_box(&g, n.appearance.painted_strokes().any(dotted));
    for (j, item) in n.appearance.items.iter().enumerate() {
        let fx = item_effects(item);
        if effects::has_geometry(fx) {
            let (ig, c, fallback) = if measured.is_some() {
                let ((ig, c), fallback) = effects::stroke::with_lobe_fallback(|| apply_carrying(fx, &g, &ctx.item(item)));
                if fallback {
                    effects::stroke::note_lobe_fallback();
                }
                (ig, c, fallback)
            } else {
                let (ig, c) = apply_carrying(fx, &g, &ctx.item(item));
                (ig, c, false)
            };
            if c.skipped()
                && let Some(it) = ran.to_mut().appearance.items.get_mut(j)
            {
                c.hide_skipped(it.effects_mut());
            }
            r = craft_geom::union_opt(r, drawn_box(&ig, item_dots(item)));
            if let Some((items, remaining)) = measured.as_mut()
                && item.visible()
                && !item.paint().is_none()
                && let Some(slot) = items.get_mut(j)
            {
                let bytes =
                    crate::lru::path_bytes(&ig) + std::mem::size_of::<BezPath>() + std::mem::size_of::<effects::Carry>() + c.allocated_bytes();
                // Bound retained geometry as each item is evaluated. A later item may need
                // more room than remains; drawing that item simply takes the ordinary route.
                if bytes <= **remaining {
                    **remaining -= bytes;
                    *slot = Some((Arc::new(ig), Arc::new(c), fallback));
                }
            }
        }
    }
    let s = n.appearance.outset();
    r.map(|r| with_raster_reach(symbols, &ran, r.inflate(s, s)))
}

/// `n` with the Transform effects its geometry passes leave out (past the budget) hidden, in its
/// own list and in its fills' and strokes' ([`effects::Carry::hide_skipped`]): the effects its
/// raster effects are drawn from. Borrowed when it has no Transform effect or no raster effect, is
/// not a path or compound path, or its art is made by [`effects::reshape`] or a 3D effect.
fn ran<'a>(doc: &Document, n: &'a Node) -> std::borrow::Cow<'a, Node> {
    let transforms = |fx: &[Effect]| fx.iter().any(|e| e.visible && e.id == "distort.transform");
    let mut out = std::borrow::Cow::Borrowed(n);
    if (!transforms(&n.appearance.effects) && !n.appearance.items.iter().any(|i| transforms(item_effects(i))))
        || (effects::raster_effects(&n.appearance.effects).is_empty()
            && n.appearance.items.iter().all(|i| effects::raster_effects(item_effects(i)).is_empty()))
        || effects::has_painted_effects(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
    {
        return out;
    }
    let Some(bp) = node_bezpath(n) else { return out };
    let ctx = GeomContext { doc: Some(doc), ..GeomContext::of(n) };
    let (g, carry) = apply_carrying(&n.appearance.effects, &bp, &ctx);
    let ctx = ctx.after(&carry);
    if carry.skipped() {
        carry.hide_skipped(&mut out.to_mut().appearance.effects);
    }
    for (j, item) in n.appearance.items.iter().enumerate() {
        let fx = item_effects(item);
        if !transforms(fx) || g.elements().is_empty() {
            continue;
        }
        let (_, c) = apply_carrying(fx, &g, &ctx.item(item));
        if c.skipped()
            && let Some(it) = out.to_mut().appearance.items.get_mut(j)
        {
            c.hide_skipped(it.effects_mut());
        }
    }
    out
}

/// `r`, the art of `n` with its strokes, grown by how far the raster effects of `n`'s fills and
/// strokes and then `n`'s own paint past it.
fn with_raster_reach(symbols: &SymbolBoxes, n: &Node, r: Rect) -> Rect {
    let r = n.appearance.items.iter().filter(|i| paints(i)).map(|i| spread(symbols, &item_raster(n, i), r)).fold(r, |acc, b| acc.union(b));
    let o = outset(symbols, &effects::raster_effects_of(&n.appearance.effects, n.id.0), r);
    r.inflate(o, o)
}

/// The art of `n` with each piece a live-effect plug-in returns and the paints of that piece
/// ([`effects::has_painted_effects`]); `None` for any other object.
fn painted_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    effects::has_painted_effects(n).then(|| effects::reshape(Some(symbols.document()), n, None)).flatten()
}

/// Calls `f` on each object in `art`, the art [`painted_art`] makes, that has a visible brushed
/// stroke, looking into the visible members of its groups. Hidden objects are left out.
fn each_brushed_piece(art: &Node, f: &mut impl FnMut(&Node)) {
    if !art.visible {
        return;
    }
    match &art.kind {
        NodeKind::Group { children, .. } => children.iter().for_each(|c| each_brushed_piece(c, f)),
        _ if vectorcraft_brush::has_brush(art) => f(art),
        _ => {}
    }
}

/// [`cull_bounds`] of path or compound path `n` whose live-effect plug-ins paint their pieces
/// ([`painted_art`]), with room for brush art past each piece's brushed strokes
/// ([`crate::brush_fx::pad`] of that piece, from the piece's own stroke widths) and the reach of
/// `n`'s raster effects past them. `None` when the renderer measures `n` otherwise: it has no such
/// pieces, or has Crop Marks, Vector Halftone or a 3D effect.
pub(crate) fn painted_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Option<Rect>> {
    if !effects::has_painted_effects(n)
        || effects::has_crop_marks(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
    {
        return None;
    }
    let art = painted_art(symbols, n)?;
    let mut b = art.visual_bounds_with(symbols);
    each_brushed_piece(&art, &mut |p| {
        let pad = crate::brush_fx::pad(symbols, p);
        b = craft_geom::union_opt(b, p.visual_bounds_with(symbols).map(|r| r.inflate(pad, pad)));
    });
    Some(b.map(|b| with_raster_reach(symbols, n, b)))
}

/// The widest stroke of the pieces with a visible brushed stroke that live-effect plug-ins paint
/// ([`painted_art`]) for the paths in the art of the symbol named `symbol`, and in the art of the
/// symbols the instances in it show, each symbol measured once for `symbols`
/// ([`SymbolBoxes::measured_width`]). `None` when no such piece has one; symbols whose art has no
/// visible effect ([`SymbolBoxes::has_effects`]) are not looked at.
pub(crate) fn painted_brush_width(symbols: &SymbolBoxes, symbol: &str) -> Option<f64> {
    symbols.measured_width("painted brush", symbol, || {
        if !symbols.has_effects(symbol) {
            return None;
        }
        let mut width: Option<f64> = None;
        symbols.measure_art(symbol, |art| {
            art.walk(&mut |n| {
                let nested = match &n.kind {
                    NodeKind::SymbolInstance { symbol, .. } => painted_brush_width(symbols, symbol).map(|w| w * n.art_stroke_scale()),
                    _ => None,
                };
                width = width.into_iter().chain(nested).reduce(f64::max);
                if let Some(pieces) = painted_art(symbols, n) {
                    each_brushed_piece(&pieces, &mut |p| {
                        let widths =
                            p.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.brush_weight()) } else { None });
                        width = Some(widths.fold(width.unwrap_or(0.0), f64::max));
                    });
                }
            })
        });
        width
    })
}

/// Does `item` paint (as [`Renderer::paint_items`] draws it)?
fn paints(item: &AppearanceItem) -> bool {
    item.visible() && !item.paint().is_none()
}

/// The bounds of what `n` draws, its own and its members' geometry effects applied and the raster
/// effects of its members and of its fills and strokes included (each fill's and stroke's
/// spreading what it paints, [`item_bounds`]), with strokes measured as
/// [`Node::visual_bounds_with`] measures them, without the reach of `n`'s own raster effects
/// (symbol instances measured by their art from `symbols`): what Rasterize makes its image over.
pub(crate) fn drawn_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    drawn_bounds_ran(symbols, n, None)
}

/// [`drawn_bounds`], with `ran`, [`ran`] of `n`, when the caller has it.
fn drawn_bounds_ran(symbols: &SymbolBoxes, n: &Node, ran: Option<&Node>) -> Option<Rect> {
    // A 3D effect's art holds its fills' and strokes' raster effects, measured with it.
    if let Some(b) = three_d_bounds(symbols, n) {
        return b;
    }
    let b = art_bounds(symbols, n)?;
    let mut items =
        n.appearance.items.iter().enumerate().filter(|(_, i)| paints(i) && !effects::raster_effects(item_effects(i)).is_empty()).peekable();
    if items.peek().is_none() {
        return Some(b);
    }
    let own;
    let ran = match ran {
        Some(r) => r,
        None => {
            own = self::ran(symbols.document(), n);
            &*own
        }
    };
    Some(
        items
            .map(|(j, i)| {
                let r = ran.appearance.items.get(j).unwrap_or(i);
                spread(symbols, &item_raster(ran, r), item_bounds(symbols.document(), n, i).unwrap_or(b))
            })
            .fold(b, |acc, r| acc.union(r)),
    )
}

/// The bounds of what `item`, a fill or stroke of the path or compound path `n`, paints: the path
/// with `n`'s and `item`'s geometry effects, and for a stroke its width. `None` for other objects,
/// 3D art, a path whose live-effect plug-ins paint their pieces, a brushed stroke and an item that
/// draws no path.
fn item_bounds(doc: &Document, n: &Node, item: &AppearanceItem) -> Option<Rect> {
    let stroke = matches!(item, AppearanceItem::Stroke(_));
    if !has_fx(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
        || effects::has_painted_effects(n)
        || (stroke && vectorcraft_brush::has_brush(n))
    {
        return None;
    }
    let (g, carry) = effected_path_carrying(doc, n, &node_bezpath(n)?);
    let fx = item_effects(item);
    if effects::has_geometry(fx) {
        let ig = apply(fx, &g, &GeomContext { doc: Some(doc), ..GeomContext::of(n) }.after(&carry).item(item));
        let o = if let AppearanceItem::Stroke(s) = item { s.reach() } else { 0.0 };
        return drawn_box(&ig, item_dots(item)).map(|b| b.inflate(o, o));
    }
    let one = vectorcraft_doc::Appearance { items: vec![item.clone()], ..Default::default() };
    drawn_box(&g, item_dots(item)).map(|b| one.stroked_bounds(b, || g.clone()))
}

/// The box of what `g` draws before the strokes' reach ([`craft_geom::path::drawn_curve_bounds`]),
/// with the lone anchors of closed subpaths when `dots`; a path that draws nothing is measured by
/// its anchors, as [`Node::visual_bounds`] measures one. `None` for a path with no elements.
pub(super) fn drawn_box(g: &BezPath, dots: bool) -> Option<Rect> {
    craft_geom::path::drawn_curve_bounds(g, dots)
        .or_else(|| g.elements().iter().filter_map(|e| e.end_point()).map(|p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)))
}

/// Does `s`, a painted stroke, draw a lone anchor of a closed subpath as a dot (a round or
/// projecting cap)?
pub(super) fn dotted(s: &vectorcraft_doc::StrokeLayer) -> bool {
    matches!(s.cap, vectorcraft_doc::LineCap::Round | vectorcraft_doc::LineCap::Square)
}

/// Does `item` draw lone anchors as dots: a painted stroke with a round or projecting cap?
fn item_dots(item: &AppearanceItem) -> bool {
    matches!(item, AppearanceItem::Stroke(s) if paints(item) && dotted(s))
}

/// `b` grown by how far raster effects `fx` paint past it, each spreading what the ones before it
/// paint (Rasterize at the document's raster effects resolution where it takes it).
fn spread(symbols: &SymbolBoxes, fx: &[effects::RasterFx], b: Rect) -> Rect {
    let ppi = doc_raster_ppi(symbols.document());
    fx.iter().fold(b, |r, e| e.at_document_ppi(ppi).spread(r, 72.0 / ppi))
}

/// [`drawn_bounds`] before the raster effects of `n`'s fills and strokes: its art, and the art of
/// its brushed strokes (a symbol's brushed art as far as [`crate::brush_fx::pad`] reaches). A path
/// whose live-effect plug-ins paint their pieces is measured by those pieces, each with the art
/// its brushed strokes draw along it.
fn art_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if let Some(art) = painted_art(symbols, n) {
        let mut b = art.visual_bounds_with(symbols);
        each_brushed_piece(&art, &mut |p| {
            let brushed = vectorcraft_brush::expand(symbols.document(), p).and_then(|a| a.visual_bounds_with(symbols));
            b = craft_geom::union_opt(b, brushed);
        });
        return b;
    }
    let b = shape_bounds(symbols, n);
    let brushed = vectorcraft_brush::has_brush(n)
        .then(|| vectorcraft_brush::expand(symbols.document(), n))
        .flatten()
        .and_then(|art| art.visual_bounds_with(symbols));
    let b = craft_geom::union_opt(b, brushed)?;
    let pad = if matches!(n.kind, NodeKind::SymbolInstance { .. }) { crate::brush_fx::pad(symbols, n) } else { 0.0 };
    Some(b.inflate(pad, pad))
}

/// [`art_bounds`] without brush art.
fn shape_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    // The visible members of `g` (a Shaper group's first member is its source art, which paints
    // nothing).
    let union = |g: &Node, painted_results: bool| {
        let members = g.children()?.get(usize::from(g.extras().shaper.is_some())..).unwrap_or_default();
        members
            .iter()
            .filter(|c| c.visible && (!painted_results || crate::bounds::result_piece_paints(c)))
            .fold(None, |acc, c| craft_geom::union_opt(acc, painted_reach(symbols, c)))
    };
    match &n.kind {
        _ if effects::has_container_appearance(n) => {
            let mut art = effects::evaluate_container(Some(symbols.document()), n);
            if let Some(art) = art.as_mut() {
                crate::bounds::retain_painted_results(symbols.document(), n, art);
            }
            let art = art.as_ref().unwrap_or(n);
            // Nested evaluated results were filtered by source ID. Only an operation on this
            // container makes all its immediate evaluated members result pieces, except where
            // paint-generating effects still need their source geometry.
            if art.clips() {
                art.visual_bounds_with(symbols)
            } else {
                union(art, effects::has_pathfinder(n) && !crate::bounds::needs_result_source(art))
            }
        }
        NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => {
            let members = union(n, false);
            // A group with a Pathfinder effect also takes in the effect's result, which can draw past
            // its members (see [`cull_bounds_in`]).
            if effects::has_pathfinder(n)
                && let Some(items) = crate::bounds::container_result_members(symbols.document(), n)
            {
                crate::bounds::container_result_pieces(n, &items).filter(|c| crate::bounds::result_piece_paints(c)).fold(members, |acc, c| {
                    craft_geom::union_opt(acc, painted_reach(symbols, &crate::bounds::painted_result_art(symbols.document(), c)))
                })
            } else {
                members
            }
        }
        // A clipping layer with a Pathfinder effect: the region its clip shows, and the result's
        // objects that paint past it (see [`cull_bounds_in`]).
        NodeKind::Layer { clip: true, .. } if effects::has_pathfinder(n) => {
            let shown = plain_shape_bounds(symbols, n);
            match crate::bounds::container_result_members(symbols.document(), n) {
                Some(items) => {
                    crate::bounds::container_result_pieces(n, &items).filter(|c| crate::bounds::result_piece_paints(c)).fold(shown, |acc, c| {
                        craft_geom::union_opt(acc, painted_reach(symbols, &crate::bounds::painted_result_art(symbols.document(), c)))
                    })
                }
                None => shown,
            }
        }
        _ if has_fx(n) => {
            let (g, carry) = effected_path_carrying(symbols.document(), n, &node_bezpath(n)?);
            // The path as the fills and strokes without geometry effects of their own paint it
            // (as every fill and stroke would when none paints).
            let mut plain = n.appearance.clone();
            plain.items.retain(|i| !(paints(i) && effects::has_geometry(item_effects(i))));
            let on_path = !n.appearance.items.iter().any(paints) || plain.items.iter().any(paints);
            let dots = plain.painted_strokes().any(dotted);
            let mut r = on_path.then(|| drawn_box(&g, dots)).flatten().map(|b| plain.stroked_bounds(b, || g.clone()));
            let ctx = GeomContext { doc: Some(symbols.document()), ..GeomContext::of(n) }.after(&carry);
            for item in n.appearance.items.iter().filter(|i| paints(i) && effects::has_geometry(item_effects(i))) {
                let ig = apply(item_effects(item), &g, &ctx.item(item));
                let o = if let AppearanceItem::Stroke(s) = item { s.reach() } else { 0.0 };
                r = craft_geom::union_opt(r, drawn_box(&ig, item_dots(item)).map(|b| b.inflate(o, o)));
            }
            r
        }
        // As [`cull_bounds_in`] measures them, without the object's own raster effects: the
        // reshaped art (type's outlines, and an image and the paths of its own fills and strokes,
        // measured one by one with the effects of those fills and strokes), grown by how far the
        // effects in a symbol's art and a live object's content paint past it.
        _ if has_object_fx(n) => {
            let symbol = match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => symbols.symbol(symbol).map(|s| dynamic_art(&s.art, n)),
                _ => None,
            };
            let reshaped = effects::reshape(Some(symbols.document()), n, symbol.as_ref());
            let b = match &reshaped {
                Some(r) if has_instance_row_effects(n) => instance_piece_bounds(symbols, r),
                Some(r) if matches!(n.kind, NodeKind::Text(_)) || (matches!(n.kind, NodeKind::Image(_)) && !r.clips()) => {
                    r.children().into_iter().flatten().fold(None, |acc, c| craft_geom::union_opt(acc, painted_reach(symbols, c)))
                }
                Some(r) => r.visual_bounds_with(symbols),
                None => None,
            }
            .or_else(|| own_box(symbols, n))?;
            let a = match &reshaped {
                Some(r) => reshaped_art_effects_reach(symbols, n, r, false),
                None => art_effects_reach(symbols, n),
            };
            let a = a.max(live_content_reach(symbols, n, false));
            Some(b.inflate(a, a))
        }
        _ => plain_shape_bounds(symbols, n),
    }
}

/// [`shape_bounds`] of `n` measured by its visual bounds ([`Node::visual_bounds_with`]), grown by
/// how far the effects in a symbol instance's art and a live object's content paint past them.
fn plain_shape_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let b = n.visual_bounds_with(symbols)?;
    let a = art_effects_reach(symbols, n).max(live_content_reach(symbols, n, false));
    Some(b.inflate(a, a))
}

/// Is `n` a symbol instance whose active fill or stroke has geometry or raster effects that the
/// fills and strokes of its art take ([`effects::has_item_geometry`],
/// [`effects::has_instance_row_raster`])?
fn has_instance_row_effects(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && (effects::has_item_geometry(n) || effects::has_instance_row_raster(n))
}

/// The bounds of `art`, the art [`effects::reshape`] made of a symbol instance whose active fill or
/// stroke has geometry or raster effects ([`has_instance_row_effects`]): its paths measured with the
/// effects of their fills and strokes, shadows and glows included ([`visual_bounds`]), the symbol instances in it that
/// took those effects by their own reshaped art in turn, its groups and layers with their own fills
/// and strokes by the art those paint ([`effects::evaluate_container`]), its clip groups by their
/// clipping paths and other objects as [`Node::visual_bounds_with`] measures them. Hidden objects are left out.
/// An instance more than [`vectorcraft_doc::depth::MAX_DEPTH`] instances deep, or whose art would
/// take the objects measured so far past [`effects::SYMBOL_ART_MAX_NODES`], is measured as
/// [`Node::visual_bounds_with`] measures it.
fn instance_piece_bounds(symbols: &SymbolBoxes, art: &Node) -> Option<Rect> {
    let mut budget = effects::SYMBOL_ART_MAX_NODES;
    pieces_within(symbols, art, 1, &mut budget)
}

/// [`instance_piece_bounds`] of `art`, `depth` instances deep, with `budget` objects left to measure.
fn pieces_within(symbols: &SymbolBoxes, art: &Node, depth: usize, budget: &mut u64) -> Option<Rect> {
    if !art.visible {
        return None;
    }
    match &art.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
            // A group's or layer's own fills and strokes as the art among its members that they paint.
            let evaluated = effects::has_container_appearance(art).then(|| effects::evaluate_container(Some(symbols.document()), art)).flatten();
            let g = evaluated.as_ref().unwrap_or(art);
            if g.clips() {
                return g.visual_bounds_with(symbols);
            }
            g.children().into_iter().flatten().fold(None, |acc, c| craft_geom::union_opt(acc, pieces_within(symbols, c, depth, budget)))
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } if has_fx(art) => visual_bounds(symbols, art),
        NodeKind::SymbolInstance { symbol, .. } if depth < vectorcraft_doc::depth::MAX_DEPTH && has_instance_row_effects(art) => {
            let doc = symbols.document();
            let reshaped = symbols.symbol(symbol).and_then(|s| {
                let count = s.art.count() as u64;
                if count > *budget {
                    return None;
                }
                *budget -= count;
                effects::reshape(Some(doc), art, Some(&dynamic_art(&s.art, art)))
            });
            match reshaped {
                Some(r) => pieces_within(symbols, &r, depth + 1, budget),
                None => art.visual_bounds_with(symbols),
            }
        }
        _ => art.visual_bounds_with(symbols),
    }
}

/// [`drawn_bounds`] of `n` grown by how far its own raster effects paint past them. With Crop
/// Marks, the [`drawn_bounds`] of its art: the marks and the object, which paints its own raster
/// effects inside the art.
pub(crate) fn painted_reach(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if let Some(art) = effects::crop_marks_art(n) {
        return drawn_bounds(symbols, &art);
    }
    if let Some((stage, maps)) = rasterize_stage(symbols.document(), n) {
        return staged_reach(&maps, painted_reach(symbols, &stage)?);
    }
    let ran = ran(symbols.document(), n);
    let b = drawn_bounds_ran(symbols, n, Some(&ran))?;
    // The copies of a group or layer that carry its raster effects are measured with them in `b`.
    let own = if is_container(n) { effects::outer_effects(n) } else { &ran.appearance.effects };
    Some(spread(symbols, &effects::raster_effects_of(own, n.id.0), b))
}

/// The outline the renderer clips `n`'s Feather, Inner Glow and Rasterize with Create Clipping
/// Mask to: a path's or compound path's geometry with its object-level geometry effects applied,
/// the outline of the art [`Renderer::fx_art`] makes for an object with object effects, and with
/// Crop Marks the object's own. For other objects it is [`effects::clip_outline`]. The symbols of
/// instances are found in `symbols`.
pub(crate) fn drawn_outline(symbols: &SymbolBoxes, n: &Node) -> Option<(BezPath, FillRule)> {
    let doc = symbols.document();
    if let Some(art) = effects::crop_marks_art(n) {
        return drawn_outline(symbols, art.children()?.first()?);
    }
    if has_object_fx(n) {
        let art = Renderer::new().fx_art(symbols, &Arc::new(n.clone()), false);
        return effects::clip_outline(&art);
    }
    match &n.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } if effects::has_geometry(&n.appearance.effects) => {
            Some((effected_path(doc, n, &node_bezpath(n)?), *rule))
        }
        _ => effects::clip_outline(n),
    }
}

/// Adds the outlines of `n` to `out`, one per object and without uniting them: the visible members of
/// a group, layer or intertwine (a Shaper group's without its source art) and the evaluated art of a
/// blend, envelope, repeat, Pathfinder result or object with object effects. A gradient mesh adds its
/// mesh lines and a symbol instance its bounds, as the selection highlight shows them; any other
/// object, a clip group included, adds [`drawn_outline`]. Each outline's points and each evaluated
/// object are taken from `left`; `None` when they do not fit in it.
pub(crate) fn drawn_outlines(doc: &Document, symbols: &SymbolBoxes, n: &Node, left: &mut usize, out: &mut Vec<BezPath>) -> Option<()> {
    if let Some(art) = effects::crop_marks_art(n) {
        return match art.children().and_then(|c| c.first()) {
            Some(object) => drawn_outlines(doc, symbols, object, left, out),
            None => Some(()),
        };
    }
    if has_object_fx(n) {
        let makes_art = effects::has_revolve(n) || effects::has_solid(n) || effects::addons::halftone::has_halftone(n);
        // Effects that leave a mesh's shape alone evaluate it to its many colored pieces.
        if let NodeKind::Mesh(m) = &n.kind
            && !makes_art
            && !effects::has_geometry(&n.appearance.effects)
        {
            return push_outline(Some(m.lines().to_bezpath()), left, out);
        }
        let mut object = n.clone();
        // A group's own fills and strokes repeat its members' geometry as more art.
        if is_container(n) && !makes_art && !effects::has_item_geometry(n) {
            object.appearance.items.clear();
        }
        let art = Renderer::new().fx_art(symbols, &Arc::new(object), false);
        if art.children().is_some() && !has_object_fx(&art) {
            return evaluated_outlines(doc, symbols, &art, left, out);
        }
        return push_outline(effects::clip_outline(&art).map(|(path, _)| path), left, out);
    }
    if effects::has_pathfinder(n)
        && let Some(art) = effects::evaluate_container(Some(doc), n).filter(|art| !effects::has_pathfinder(art))
    {
        return evaluated_outlines(doc, symbols, &art, left, out);
    }
    match &n.kind {
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } | NodeKind::Intertwine { children } => {
            for c in children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible) {
                drawn_outlines(doc, symbols, c, left, out)?;
            }
            Some(())
        }
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
            evaluated_outlines(doc, symbols, &effects::expanded_live_group_for_drawing(Some(doc), n), left, out)
        }
        NodeKind::Mesh(m) => push_outline(Some(m.lines().to_bezpath()), left, out),
        NodeKind::SymbolInstance { .. } => {
            push_outline(n.geometric_bounds_with(symbols).map(|b| craft_geom::shapes::rectangle(b).to_bezpath()), left, out)
        }
        _ => push_outline(drawn_outline(symbols, n).map(|(path, _)| path), left, out),
    }
}

/// [`drawn_outlines`] of `art`, the evaluated form of a live object or an object with effects, with
/// each of its objects taken from `left`.
fn evaluated_outlines(doc: &Document, symbols: &SymbolBoxes, art: &Node, left: &mut usize, out: &mut Vec<BezPath>) -> Option<()> {
    *left = left.checked_sub(art.children().map_or(0, Vec::len))?;
    drawn_outlines(doc, symbols, art, left, out)
}

/// Adds `path` to `out` with its points taken from `left`; `None` when they do not fit in it.
fn push_outline(path: Option<BezPath>, left: &mut usize, out: &mut Vec<BezPath>) -> Option<()> {
    if let Some(path) = path {
        *left = left.checked_sub(path.elements().iter().filter(|el| !matches!(el, PathEl::ClosePath)).count())?;
        out.push(path);
    }
    Some(())
}

/// How far raster effects `fx` paint beyond `b`, each spreading what the ones before it paint
/// ([`spread`]).
fn outset(symbols: &SymbolBoxes, fx: &[effects::RasterFx], b: Rect) -> f64 {
    let s = spread(symbols, fx, b);
    [b.x0 - s.x0, b.y0 - s.y0, s.x1 - b.x1, s.y1 - b.y1].into_iter().fold(0.0, f64::max)
}

/// Bounds used for culling: like `Node::visual_bounds_with`, but aware of live effects anywhere in
/// the subtree (a shadow can reach the view while its object is outside it). Symbol instances are
/// measured by their art from `symbols`.
pub(crate) fn cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    cull_bounds_in(symbols, n, true, false, false, &OutputWork::new(OUTPUT_PLACEMENTS))
}

/// [`cull_bounds`] for effect and export measurements: container traversal omits unpainted
/// Pathfinder result pieces, except in a remaining Rasterize image's source geometry. Viewport
/// culling continues to include their geometry.
pub(crate) fn effect_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    effect_cull_bounds_with_budget(symbols, n, OUTPUT_PLACEMENTS)
}

/// Output bounds with a shared limit on expanded symbol and placed-document art. Exhaustion
/// retains conservative viewport bounds rather than omitting placements.
pub(crate) fn effect_cull_bounds_with_budget(symbols: &SymbolBoxes, n: &Node, placements: usize) -> Option<Rect> {
    output_bounds(symbols, n, &OutputWork::new(placements))
}

fn output_bounds(symbols: &SymbolBoxes, n: &Node, work: &OutputWork) -> Option<Rect> {
    // Ordinary source geometry keeps the same conservative measure as cached viewport bounds.
    // Only boolean results and external art need the separate output traversal.
    let painted_results =
        crate::node_checks::holds_pathfinder(n) || crate::node_checks::holds_instance(n) || crate::node_checks::holds_placed_document(n);
    cull_bounds_in(symbols, n, true, false, painted_results, work)
}

/// [`effect_cull_bounds`] of what an export draws of `n`, with type measured by its letters and
/// their strokes, wherever `n` holds it ([`letters_bounds`]). Type keeps its layout box, with room
/// for miters, in Outline view, under an effect that makes an image over that box ([`sizes_image`]),
/// and in placements past the limit on expanded art.
pub(crate) fn export_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let work = OutputWork::new(OUTPUT_PLACEMENTS);
    work.letters.set(true);
    output_bounds(symbols, n, &work)
}

/// [`plain_cull_bounds`] of `n`, a clip group or clipping layer, with a clipping path that holds
/// type measured as in [`export_cull_bounds`].
pub(crate) fn export_clip_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let work = OutputWork::new(OUTPUT_PLACEMENTS);
    work.letters.set(!outline_view() && !sizes_image(n));
    shown_bounds(symbols, n, true, false, &work)
}

/// Does [`export_cull_bounds`] measure `n` otherwise than [`effect_cull_bounds`]: does it draw type,
/// in it or in the art of a symbol or placed document it shows? Not when a 3D effect of its own
/// draws a solid, which both measure.
pub(crate) fn export_measures_letters(symbols: &SymbolBoxes, n: &Node) -> bool {
    let solid = crate::node_checks::measures_three_d(n) && (effects::has_solid(n) || !matches!(n.kind, NodeKind::Text(_)));
    !solid && draws_type(symbols, n)
}

/// Does `n` draw type, in it or in the art of the symbols its instances show? A placed document
/// counts as drawing some. The art of each symbol is searched once for `symbols`.
fn draws_type(symbols: &SymbolBoxes, n: &Node) -> bool {
    let mut draws = false;
    n.walk(&mut |c| {
        draws |= match &c.kind {
            NodeKind::Text(_) | NodeKind::PlacedDocument(_) => true,
            NodeKind::SymbolInstance { symbol, .. } => {
                let found = || symbols.measure_art(symbol, |art| if draws_type(symbols, art) { 1.0 } else { 0.0 });
                symbols.measured_width("type", symbol, found).is_some_and(|t| t > 0.0)
            }
            _ => false,
        }
    });
    draws
}

/// Is the art now measured drawn in Outline view?
fn outline_view() -> bool {
    crate::placed_document::LayerMode::now().is_some_and(|m| m.outline)
}

/// Does an effect of `n` or of one of its visible fills and strokes make an image over `n`'s box,
/// whose background can paint where the art in it paints nothing: Rasterize and SVG filters?
fn sizes_image(n: &Node) -> bool {
    let images = |fx: &[Effect]| {
        effects::raster_effects(fx)
            .iter()
            .any(|e| matches!(e, effects::RasterFx::Rasterize(_) | effects::RasterFx::Pixel(effects::pixel::PixelFx::Svg(_))))
    };
    images(&n.appearance.effects) || n.appearance.items.iter().any(|i| i.visible() && images(i.effects()))
}

/// Does the art of the symbol named `name` hold an object that draws type and [`sizes_image`], in it
/// or in the art of the symbols that its instances and inline graphics show? The canvas sizes that
/// image by the layout box of the type, which the outlines of type that shows the symbol as an
/// inline graphic do not have. The art of each symbol is searched once.
fn holds_sized_image<'a>(symbols: &'a SymbolBoxes, name: &'a str) -> bool {
    let mut seen = std::collections::HashSet::from([name]);
    let mut names = vec![name];
    while let Some(art) = names.pop() {
        let Some(symbol) = symbols.symbol(art) else { continue };
        let mut holds = false;
        symbol.art.walk(&mut |c| {
            holds |= sizes_image(c) && draws_type(symbols, c);
            let mut show = |name: &'a str| names.extend(seen.insert(name).then_some(name));
            match &c.kind {
                NodeKind::SymbolInstance { symbol, .. } => show(symbol),
                NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| show(&i.symbol)),
                _ => {}
            }
        });
        if holds {
            return true;
        }
    }
    false
}

/// [`cull_bounds`] with room for the brush art of the members of the groups and layers in `n`, each
/// member measured as [`crate::brush_fx::cull_bounds`] measures it. The room for `n`'s own brushed
/// strokes is left to the caller.
pub(crate) fn brushed_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    cull_bounds_in(symbols, n, true, true, false, &OutputWork::new(OUTPUT_PLACEMENTS))
}

/// [`cull_bounds_in`] of `c`, a member of a group or layer; with `brush`, grown by the room its
/// brushed strokes leave for brush art, as [`crate::brush_fx::cull_bounds`] measures it. A hidden
/// member is measured as [`measuring_left_out`] measures it.
fn member_cull_bounds(symbols: &SymbolBoxes, c: &Node, after_reshape: bool, brush: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    measuring_left_out(c, || measured_member_cull_bounds(symbols, c, after_reshape, brush, painted_results, work))
}

/// [`member_cull_bounds`] of `c`, measured as its visibility asks.
fn measured_member_cull_bounds(
    symbols: &SymbolBoxes,
    c: &Node,
    after_reshape: bool,
    brush: bool,
    painted_results: bool,
    work: &OutputWork,
) -> Option<Rect> {
    if !brush {
        return cull_bounds_in(symbols, c, after_reshape, false, painted_results, work);
    }
    let plain = {
        let _mode = crate::placed_document::enter_layer(c);
        super::predicates::plain_in_outline(c)
    };
    let c = plain.as_ref().unwrap_or(c);
    if let Some(b) = painted_cull_bounds(symbols, c) {
        return b;
    }
    let b = cull_bounds_in(symbols, c, after_reshape, true, painted_results, work)?;
    let pad = crate::brush_fx::pad(symbols, c);
    Some(b.inflate(pad, pad))
}

/// [`cull_bounds`] of path or compound path `n` made from `visual`, its visual bounds as
/// [`Node::visual_bounds_with`] measures them, when [`cull_bounds`] measures `n` by those (it has
/// no crop marks, Vector Halftone, container appearance or effects); else `None`.
pub(crate) fn path_cull_bounds(symbols: &SymbolBoxes, n: &Node, visual: impl FnOnce() -> Option<Rect>) -> Option<Option<Rect>> {
    let plain = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && !effects::has_crop_marks(n)
        && !effects::addons::halftone::has_halftone(n)
        && !effects::has_container_appearance(n)
        && !has_fx(n)
        && !has_object_fx(n);
    plain.then(|| {
        let b = visual()?;
        let a = live_content_reach(symbols, n, true);
        Some(b.inflate(a, a))
    })
}

/// [`cull_bounds`] of `n`. With `after_reshape` true, the effects in the art of a symbol instance
/// with geometry effects of its own are measured on the art as those effects reshape it
/// ([`reshaped_art_effects_reach`]). With `after_reshape` false, they are measured on the art
/// before those effects run ([`art_effects_reach`]), which `symbols` keeps for each symbol and
/// linear part. With `brush` true, the members of a group or layer are measured with the room
/// their brushed strokes leave for brush art ([`member_cull_bounds`]). Text also includes its
/// synthesized type path, measured like an ordinary path with its effects and brush art.
/// With `painted_results` true, unpainted Pathfinder result pieces are omitted, including through
/// effect-bearing ancestors, except where a remaining Rasterize image still needs their source
/// geometry. `work` is shared across recursive calls and limits external art placements expanded
/// for output measurement. A hidden member, guide or template is measured as
/// [`measuring_left_out`] measures it.
fn cull_bounds_in(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, brush: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    measuring_left_out(n, || measured_cull_bounds_in(symbols, n, after_reshape, brush, painted_results, work))
}

/// Measure `n` with `measure`. When `n` is hidden, a guide or a template, which drawing leaves out,
/// a geometry effect left incomplete in its measurement does not fail an evaluation that requires
/// whole effects ([`effects::measuring_effects`]). The measurement of other art reports it, as
/// drawing that art would.
pub(crate) fn measuring_left_out<T>(n: &Node, measure: impl FnOnce() -> T) -> T {
    if !n.visible || n.is_guide() || n.is_template() { effects::measuring_effects(measure) } else { measure() }
}

/// [`cull_bounds_in`] of `n`, measured as its visibility asks.
fn measured_cull_bounds_in(
    symbols: &SymbolBoxes,
    n: &Node,
    after_reshape: bool,
    brush: bool,
    painted_results: bool,
    work: &OutputWork,
) -> Option<Rect> {
    if painted_results && (!n.visible || n.is_guide() || n.is_template()) {
        return None;
    }
    // A layer is measured in the mode its Layer Options draw it in, as the renderer measures the
    // members of a group or layer without effects ([`crate::Renderer::bounds_of`]).
    let _mode = crate::placed_document::enter_layer(n);
    // In Outline view an object is drawn, so measured, without its effects.
    if let Some(plain) = super::predicates::plain_in_outline(n) {
        return cull_bounds_in(symbols, &plain, after_reshape, brush, painted_results, work);
    }
    if work.letters.get() && (outline_view() || sizes_image(n)) {
        return work.without_letters(|| cull_bounds_in(symbols, n, after_reshape, brush, painted_results, work));
    }
    let inner = |c: &Node| cull_bounds_in(symbols, c, after_reshape, false, painted_results, work);
    let member = |c: &Node| member_cull_bounds(symbols, c, after_reshape, brush, painted_results, work);
    // The art that a group's or layer's crop marks or Vector Halftone draw holds its members. The
    // caller leaves the room for an object's own brushed strokes.
    let held = |art: &Node| cull_bounds_in(symbols, art, after_reshape, brush && is_container(n), painted_results, work);
    match &n.kind {
        // The object and its crop marks.
        _ if effects::has_crop_marks(n) => effects::crop_marks_art(n).and_then(|art| held(&art)),
        // The object Vector Halftone samples, and as far as its dots reach past it.
        _ if effects::addons::halftone::has_halftone(n) => {
            let reach = effects::addons::halftone::reach(n);
            held(&effects::addons::halftone::split(n).0).map(|b| b.inflate(reach, reach))
        }
        // A 3D effect's art, as the renderer draws it, and the raster effects' reach: the solid of
        // type or of a group's members reaches past the letters or members the arms below measure.
        _ if (effects::has_revolve(n) || effects::has_solid(n))
            && let Some(b) = three_d_bounds(symbols, n) =>
        {
            b.map(|b| with_own_raster_reach(symbols, n, b))
        }
        // The evaluated art (its fills, strokes and geometry effects) and the raster effects' reach.
        _ if effects::has_container_appearance(n) => {
            // Source IDs identify nested operations after geometry has removed their effects.
            // Viewport measurements keep their unpainted result geometry.
            let mut art = effects::evaluate_container(Some(symbols.document()), n);
            if painted_results && let Some(art) = art.as_mut() {
                crate::bounds::retain_painted_results(symbols.document(), n, art);
            }
            let art = art.as_ref().unwrap_or(n);
            let painted_results = painted_results && !crate::bounds::needs_result_source(art);
            let filter_results = painted_results && effects::has_pathfinder(n);
            let b = if art.clips() {
                match letters_clip_bounds(symbols, art, after_reshape, painted_results, work) {
                    Some(b) => b,
                    None => art.visual_bounds_with(symbols).map(|b| with_clip_region(symbols, art, b)),
                }
            } else {
                art.children()?
                    .iter()
                    .filter(|c| !filter_results || crate::bounds::result_piece_paints(c))
                    .fold(None, |acc, c| craft_geom::union_opt(acc, member_cull_bounds(symbols, c, after_reshape, brush, painted_results, work)))
            }?;
            Some(with_own_raster_reach(symbols, n, b))
        }
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
            // Culling keeps the source art of a Shaper group, which paints nothing.
            let members = children
                .iter()
                .skip(usize::from((painted_results || work.letters.get()) && n.extras().shaper.is_some()))
                .fold(None, |acc, c| craft_geom::union_opt(acc, member(c)));
            // A group with a Pathfinder effect also takes in the effect's result, which can draw past
            // its members: Add takes the art a clip hides, Outline strokes the edges of filled paths,
            // and a placed document's file art can reach past its box.
            if effects::has_pathfinder(n)
                && let Some(items) = crate::bounds::container_result_members(symbols.document(), n)
            {
                crate::bounds::container_result_pieces(n, &items).filter(|c| !painted_results || crate::bounds::result_piece_paints(c)).fold(
                    members,
                    |acc, c| {
                        let art = painted_results.then(|| crate::bounds::painted_result_art(symbols.document(), c));
                        craft_geom::union_opt(acc, member(art.as_ref().unwrap_or(c)))
                    },
                )
            } else {
                members
            }
        }
        // A clipping layer with a Pathfinder effect draws the effect's result without its clip: the
        // region the clip shows, measured as for a clipping layer without one, and the result's
        // visible objects, including unpainted paths in Outline view and path guides.
        NodeKind::Layer { clip: true, .. } if effects::has_pathfinder(n) => {
            let shown = shown_bounds(symbols, n, after_reshape, painted_results, work);
            match crate::bounds::container_result_members(symbols.document(), n) {
                Some(items) => items
                    .iter()
                    .filter(|c| c.visible && (!painted_results || (!c.is_guide() && !c.is_template() && crate::bounds::result_piece_paints(c))))
                    .fold(shown, |acc, c| {
                        let art = painted_results.then(|| crate::bounds::painted_result_art(symbols.document(), c));
                        craft_geom::union_opt(acc, member(art.as_ref().unwrap_or(c)))
                    }),
                None => shown,
            }
        }
        // Outline view draws the members of a clip group or clipping layer whole, past the clip, as
        // the renderer measures them ([`crate::Renderer::bounds_of`]).
        NodeKind::Layer { children, clip: true, .. } | NodeKind::Group { children, clip: true }
            if crate::placed_document::LayerMode::now().is_some_and(|m| m.outline) =>
        {
            children.iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, member(c)))
        }
        // External art has its own Pathfinder operations. Filter after the instance's geometry
        // runs so Transform keeps the same reference box for painted and unpainted pieces.
        NodeKind::SymbolInstance { symbol, xf }
            if painted_results
                && symbols.symbol(symbol).is_some_and(|s| {
                    (work.letters.get() && draws_type(symbols, n))
                        || crate::node_checks::holds_pathfinder(&s.art)
                        || crate::node_checks::holds_instance(&s.art)
                        || crate::node_checks::holds_placed_document(&s.art)
                }) =>
        {
            let fallback = || cull_bounds_in(symbols, n, after_reshape, brush, false, work);
            // Nesting limits do not bound a branching symbol graph. Share a placement budget
            // across this output traversal; viewport bounds conservatively include all result
            // geometry on exhaustion and use the existing symbol reach caches.
            let Some(left) = work.remaining.get().checked_sub(1) else { return fallback() };
            work.remaining.set(left);
            symbols
                .measure_art(symbol, |source| {
                    // The canvas outlines the type in the art of an instance with effects, and draws
                    // the art of other instances as it is, with its type under Rasterize live.
                    if work.letters.get() && !has_object_fx(n) {
                        let Some(mut art) = symbols.document().place_symbol_art(symbol, &dynamic_art(source, n), *xf) else { return fallback() };
                        art.visible = true;
                        return inner(&art);
                    }
                    effects::instance_as_art(Some(symbols.document()), n, Some(&dynamic_art(source, n)))
                        .map(|mut art| {
                            crate::bounds::retain_painted_results(symbols.document(), source, &mut art);
                            inner(&art)
                        })
                        .unwrap_or_else(fallback)
                })
                .unwrap_or_else(fallback)
        }
        NodeKind::PlacedDocument(p) if painted_results => {
            // Placed files can repeat nested placements as symbol definitions can.
            let Some(left) = work.remaining.get().checked_sub(1) else { return cull_bounds_in(symbols, n, after_reshape, brush, false, work) };
            work.remaining.set(left);
            let source = p.art_in(n, Some(symbols.document()));
            if source.is_empty() {
                cull_bounds_in(symbols, n, after_reshape, brush, false, work)
            } else if has_object_fx(n) {
                match effects::reshape(Some(symbols.document()), n, None) {
                    Some(mut art) => {
                        let source = Node::group(n.id, source.into_iter().map(Arc::new).collect());
                        crate::bounds::retain_painted_results(symbols.document(), &source, &mut art);
                        inner(&art)
                    }
                    None => {
                        // Keep loaded paint as well as the blank geometry that sizes a generated image.
                        // Disabling output traversal alone would leave nested placements at their frames.
                        let needs_geometry = crate::bounds::needs_result_source(n);
                        let bounds = source.iter().fold(None, |acc, c| {
                            let paint = inner(c);
                            let geometry = needs_geometry.then(|| cull_bounds_in(symbols, c, after_reshape, false, false, work)).flatten();
                            craft_geom::union_opt(acc, craft_geom::union_opt(paint, geometry))
                        })?;
                        Some(with_own_raster_reach(symbols, n, bounds))
                    }
                }
            } else {
                source.iter().fold(None, |acc, c| craft_geom::union_opt(acc, inner(c)))
            }
        }
        NodeKind::PlacedDocument(p) if work.remaining.get() == 0 => placed_fallback_bounds(symbols, n, p, after_reshape, brush, work),
        NodeKind::SymbolInstance { .. } if work.remaining.get() == 0 => symbol_fallback_bounds(symbols, n, after_reshape, brush, work),
        _ if has_fx(n) => visual_bounds(symbols, n),
        _ if !has_object_fx(n)
            && let Some(b) = letters_bounds(symbols, n, after_reshape, painted_results, work) =>
        {
            b
        }
        // The reshaped art (a symbol instance's reshaped art is made from its symbol's art; type's
        // outlines, and an image and the paths of its own fills and strokes, measured one by one
        // with the geometry effects of those fills and strokes), grown by how far the effects in a
        // symbol instance's art paint past that art.
        _ if has_object_fx(n) => object_cull_bounds(symbols, n, after_reshape, painted_results, work),
        NodeKind::SymbolInstance { .. } => {
            let b = n.visual_bounds_with(symbols)?;
            let a = art_effects_reach(symbols, n).max(placed_type_reach(symbols, n));
            Some(b.inflate(a, a))
        }
        // A spine can rotate a blend's keys and steps past their unrotated visual bounds.
        NodeKind::Blend { .. } => {
            let b = n.reach_bounds_with(symbols)?;
            let a = live_content_reach(symbols, n, true);
            craft_geom::union_opt(Some(b.inflate(a, a)), placed_live_effect_bounds(symbols, n))
        }
        // Repeat instances are placed before their source's geometry effects run.
        NodeKind::Repeat(_) => {
            let b = n.visual_bounds_with(symbols)?;
            let a = live_content_reach(symbols, n, true);
            craft_geom::union_opt(Some(b.inflate(a, a)), placed_live_effect_bounds(symbols, n))
        }
        _ => shown_bounds(symbols, n, after_reshape, painted_results, work),
    }
}

/// What type, or a live object that draws some, paints, when `work` asks for its letters: the union
/// of the outlines of its glyphs, underlines and strikethroughs, each with the joins, caps and miter
/// limit of its strokes, of its inline graphics and color glyphs, and of its painted type path. A
/// blend, envelope or repeat is measured by the art it draws, and an Intertwine group by its
/// members. Unpainted letters count by their outlines, as unpainted paths do, and blank type paints
/// nothing (`Some(None)`). `None` for other objects, without `work.letters`, and when a limit leaves
/// some of the art out.
fn letters_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Option<Rect>> {
    if !work.letters.get() {
        return None;
    }
    let doc = symbols.document();
    // The outlines of type hold the art of its inline graphics, whose hidden objects, guides and
    // template layers the canvas leaves out.
    let painted_results = painted_results || matches!(n.kind, NodeKind::Text(_));
    // Room for brush art is kept in groups and live objects; a brushed path is measured by its art.
    // One with effects keeps the room, since its effects also draw around the brush art.
    let piece = |c: &Node| {
        if vectorcraft_brush::has_brush(c) && !has_fx(c) && painted_cull_bounds(symbols, c).is_none() {
            let brushed = vectorcraft_brush::expand(doc, c).and_then(|art| art.visual_bounds_with(symbols));
            craft_geom::union_opt(cull_bounds_in(symbols, c, after_reshape, false, painted_results, work), brushed)
        } else {
            member_cull_bounds(symbols, c, after_reshape, true, painted_results, work)
        }
    };
    let add = |acc: Option<Rect>, c: &Node| if c.visible { craft_geom::union_opt(acc, piece(c)) } else { acc };
    match &n.kind {
        NodeKind::Text(t) if n.projection().is_none() => {
            let art = effects::outline_art_with_complete_inlines(Some(doc), n, None)?;
            let images = inline_image_bounds(symbols, n, t, after_reshape, work);
            Some(art.children()?.iter().fold(images, |acc, c| add(acc, c)))
        }
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) if draws_type(symbols, n) => {
            let art = effects::expand_live_for_drawing(Some(doc), n);
            (!art.is_empty()).then(|| art.iter().fold(None, add))
        }
        // The copies drawn over other members lie inside the members.
        NodeKind::Intertwine { children } if draws_type(symbols, n) => Some(children.iter().fold(None, |acc, c| add(acc, c))),
        _ => None,
    }
}

/// The bounds of the inline graphics of type `n`, `t`, whose art [`holds_sized_image`], placed as the
/// canvas draws them ([`crate::Renderer`]'s `draw_inlines`), with their type live. `None` when `t`
/// draws none. Past the limit on expanded art, the layout box of `n` stands in for the rest.
fn inline_image_bounds(symbols: &SymbolBoxes, n: &Node, t: &vectorcraft_doc::TextObject, after_reshape: bool, work: &OutputWork) -> Option<Rect> {
    let sized: std::collections::HashSet<&str> =
        t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str()).filter(|name| holds_sized_image(symbols, name)).collect();
    let depth = work.inline_depth.get();
    if sized.is_empty() || depth >= vectorcraft_doc::MAX_INLINE_DEPTH {
        return None;
    }
    let doc = symbols.document();
    let resolved = doc.inline_resolved(t);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved);
    let mut bounds = None;
    for placed in &layout.inlines {
        let Some(name) = resolved.runs.get(placed.run).and_then(|r| r.inline.as_ref()).map(|i| i.symbol.as_str()) else { continue };
        let Some(symbol) = symbols.symbol(name).filter(|_| sized.contains(name)) else { continue };
        let Some(left) = work.remaining.get().checked_sub(1) else {
            return craft_geom::union_opt(bounds, plain_cull_bounds(symbols, n));
        };
        work.remaining.set(left);
        let mut art = Node::clone(&symbol.art);
        art.visible = true;
        art.transform(resolved.xf * placed.xf * doc.symbol_natural_xf(name), true);
        work.inline_depth.set(depth + 1);
        let b = cull_bounds_in(symbols, &art, after_reshape, false, true, work);
        work.inline_depth.set(depth);
        bounds = craft_geom::union_opt(bounds, b);
    }
    bounds
}

/// What clip group or clipping layer `n` shows when its clipping path holds type and `work` asks for
/// its letters: the region that path clips to, and its stroke and frame background, which paint
/// outside the clip. `None` for other objects and without `work.letters`.
fn letters_clip_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Option<Rect>> {
    if !work.letters.get() || !n.clips() {
        return None;
    }
    let clip = n.children()?.first().filter(|c| c.visible)?;
    let mut holds_type = false;
    clip.walk(&mut |c| holds_type |= matches!(c.kind, NodeKind::Text(_)));
    if !holds_type {
        return None;
    }
    let region = effects::clip_outline(clip).filter(|(bp, _)| !bp.elements().is_empty()).map(|(bp, _)| bp.bounding_box());
    let paint = clip.clip_paint();
    Some(
        [paint.background, paint.stroke]
            .iter()
            .flatten()
            .filter(|p| p.visible)
            .fold(region, |acc, p| craft_geom::union_opt(acc, member_cull_bounds(symbols, p, after_reshape, true, painted_results, work))),
    )
}

/// [`plain_cull_bounds`] of `n`, or [`letters_clip_bounds`] where it measures `n`.
fn shown_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    letters_clip_bounds(symbols, n, after_reshape, painted_results, work).unwrap_or_else(|| plain_cull_bounds(symbols, n))
}

/// The existing geometry and object-effect route, also retained in conservative external-art
/// fallback so an extent proxy cannot discard the exact reach of an object's own effects.
fn object_cull_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    let symbol = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbols.symbol(symbol).map(|s| dynamic_art(&s.art, n)),
        _ => None,
    };
    let reshaped = effects::reshape(Some(symbols.document()), n, symbol.as_ref());
    // Reshaped art holds type as outlines with their strokes, which need no room for miters.
    let culls = !(work.letters.get() && reshaped.is_some());
    // Copies that each carry the raster effects listed before their Transform effect reach
    // as far as each copy's raster effects paint, and the raster effects after it spread
    // them all: the art and each copy in it are groups with those raster effects, measured
    // with their reach ([`effects::has_container_appearance`]).
    if effects::copies_carry_raster(n)
        && let Some(r) = &reshaped
    {
        let a = live_content_reach(symbols, n, culls);
        return cull_bounds_in(symbols, r, after_reshape, false, painted_results, work).map(|b| b.inflate(a, a));
    }
    // Its art as it is, the effects inside it included, under the object's own raster effects.
    if reshaped.is_none()
        && let Some(b) = letters_bounds(symbols, n, after_reshape, painted_results, work)
    {
        return b.map(|b| with_own_raster_reach(symbols, n, b));
    }
    let b = match &reshaped {
        Some(r) if has_instance_row_effects(n) => instance_piece_bounds(symbols, r),
        Some(r) if matches!(n.kind, NodeKind::Text(_)) || (matches!(n.kind, NodeKind::Image(_)) && !r.clips()) => r
            .children()
            .into_iter()
            .flatten()
            .fold(None, |acc, c| craft_geom::union_opt(acc, cull_bounds_in(symbols, c, after_reshape, false, painted_results, work))),
        Some(r) => r.visual_bounds_with(symbols),
        None => None,
    };
    // Blank type still paints nothing once its geometry effects ran.
    let blank = work.letters.get() && reshaped.is_some() && matches!(n.kind, NodeKind::Text(_));
    let b = if blank { b } else { b.or_else(|| own_box(symbols, n)) }?;
    let a = match &reshaped {
        Some(r) if after_reshape => reshaped_art_effects_reach(symbols, n, r, culls),
        _ => art_effects_reach(symbols, n),
    };
    let a = if culls && matches!(n.kind, NodeKind::SymbolInstance { .. }) { a.max(placed_type_reach(symbols, n)) } else { a };
    let a = a.max(live_content_reach(symbols, n, culls));
    let b = b.inflate(a, a);
    Some(with_own_raster_reach(symbols, n, b))
}

/// Conservative loaded-file bounds shared by exhausted output placements. The cache lives only
/// for this measurement, so later reads, font changes and plug-in changes measure afresh.
fn placed_fallback_bounds(
    symbols: &SymbolBoxes,
    n: &Node,
    p: &vectorcraft_doc::PlacedDocument,
    after_reshape: bool,
    brush: bool,
    work: &OutputWork,
) -> Option<Rect> {
    let frame = plain_cull_bounds(symbols, n);
    let fallback = || if has_object_fx(n) { object_cull_bounds(symbols, n, after_reshape, false, work) } else { frame };
    let depth = work.depth.get();
    if depth >= vectorcraft_doc::placed_document::MAX_DEPTH {
        return fallback();
    }
    let prepared = vectorcraft_doc::PlacedDocument { key: format!("{}{}", work.placed_prefix.borrow(), p.key), ..p.clone() };
    let Some(read) = vectorcraft_doc::placed_document::read_cached(&prepared) else { return fallback() };
    let Some(map) = p.art_xf(read.frame) else { return fallback() };
    let letters = work.letters.get();
    let key = PlacedExtentKey { source: Arc::as_ptr(&read) as usize, placement: prepared.key.clone(), depth, after_reshape, brush, letters };
    let cached = work.placed.borrow().get(&key).filter(|entry| Arc::ptr_eq(&entry.source, &read)).map(|entry| entry.bounds);
    let extent = cached.unwrap_or_else(|| {
        work.depth.set(depth + 1);
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
        // Native art keeps its own symbols and fonts. Only nested file lookups use the
        // resource prefix under which export preparation read those files.
        let prefix = format!("{}{}/", vectorcraft_doc::placed_document::RESOURCE_PREFIX, prepared.key);
        let previous = work.placed_prefix.replace(prefix);
        let b = cull_bounds_in(&read.doc.symbol_boxes(), &read.art, after_reshape, brush, false, work);
        work.placed_prefix.replace(previous);
        work.depth.set(depth);
        work.placed.borrow_mut().insert(key, PlacedExtent { source: read.clone(), bounds: b });
        b
    });
    let loaded = extent.map(|b| map.transform_rect_bbox(b));
    let bounds = craft_geom::union_opt(frame, loaded)?;
    placement_extent_bounds(symbols, n, bounds, after_reshape, work)
}

/// Symbol fallback keeps loaded placements in its art too. Unmodified instances share native
/// source bounds; overrides and scaled art strokes keep separate measurements. Each placement maps those bounds afresh.
fn symbol_fallback_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, brush: bool, work: &OutputWork) -> Option<Rect> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let reach = art_effects_reach(symbols, n).max(placed_type_reach(symbols, n));
    let frame = n.visual_bounds_with(symbols).map(|b| b.inflate(reach, reach));
    let sliced = symbols
        .document()
        .symbol_nine_slice(symbol)
        .zip(symbols.art_bounds(symbol))
        .and_then(|(guides, art)| vectorcraft_doc::NineSliceMap::new(guides, art, symbols.document().symbol_natural_xf(symbol), *xf));
    let extent = symbols
        .measure_art(symbol, |source| {
            let key = SymbolExtentKey {
                document: std::ptr::from_ref(symbols.document()),
                source: Arc::as_ptr(source),
                instance: (!n.extras().symbol_overrides.is_empty() || vectorcraft_doc::symbol_overrides::scales_art_strokes(n)).then_some(n.id),
                placed_depth: work.depth.get(),
                placed_prefix: work.placed_prefix.borrow().clone(),
                after_reshape,
                brush,
                letters: work.letters.get(),
            };
            let cached = work.symbols.borrow().get(&key).filter(|entry| Arc::ptr_eq(&entry.source, source)).map(|entry| entry.bounds);
            cached.unwrap_or_else(|| {
                let art = dynamic_art(source, n);
                let bounds = cull_bounds_in(symbols, &art, after_reshape, brush, false, work);
                work.symbols.borrow_mut().insert(key, SymbolExtent { source: source.clone(), bounds });
                bounds
            })
        })
        .flatten()
        .map(|b| {
            let affine = xf.transform_rect_bbox(b);
            // Include the ordinary fallback as well as every guided placement's reach.
            sliced.as_ref().map_or(affine, |map| affine.union(map.placement_bounds(b))).inflate(reach, reach)
        });
    let bounds = craft_geom::union_opt(frame, extent)?;
    placement_extent_bounds(symbols, n, bounds, after_reshape, work)
}

fn placement_extent_bounds(symbols: &SymbolBoxes, n: &Node, bounds: Rect, after_reshape: bool, work: &OutputWork) -> Option<Rect> {
    if has_object_fx(n) {
        let exact = object_cull_bounds(symbols, n, after_reshape, false, work);
        let mut proxy = n.clone();
        proxy.kind = Node::path(n.id, craft_geom::shapes::rectangle(bounds), Default::default()).kind;
        craft_geom::union_opt(exact, visual_bounds(symbols, &proxy))
    } else {
        let outset = n.appearance.outset();
        Some(with_own_raster_reach(symbols, n, bounds.inflate(outset, outset)))
    }
}

/// [`cull_bounds`] of `n` measured by its visual bounds ([`Node::visual_bounds_with`]): type with
/// its glyph boxes, a clip group or clipping layer with the region its clipping path clips to
/// ([`with_clip_region`]), grown by how far a live object's content paints past them.
pub(crate) fn plain_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let b = n.visual_bounds_with(symbols)?;
    let b = match &n.kind {
        NodeKind::Text(t) => {
            let text = craft_geom::union_opt(Some(b), glyphs_box(symbols, t, n.appearance.outset()));
            let path = n.type_path_shape().and_then(|p| crate::brush_fx::cull_bounds(symbols, &p));
            craft_geom::union_opt(text, path).unwrap_or(b)
        }
        _ => with_clip_region(symbols, n, b),
    };
    let a = live_content_reach(symbols, n, true);
    Some(b.inflate(a, a))
}

/// `b`, the visual bounds of `n`, grown to the region a clip group's or clipping layer's clipping
/// path clips to when geometry effects in it move or grow that region ([`effects::clip_outline`])
/// past its plain shape, and to where its stroke and unclipped frame background paint, with room for
/// the glyphs of clipping type and their strokes ([`type_reach_past`]) and its underline and
/// strikethrough bars that a stroke paints ([`effects::clipping_type`]). Other objects keep `b`.
fn with_clip_region(symbols: &SymbolBoxes, n: &Node, b: Rect) -> Rect {
    match &n.kind {
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
            let Some(c) = children.first() else { return b };
            let past = type_reach_past(symbols, &effects::without_bars(c));
            let b = b.inflate(past, past);
            // A bar outside the type's lines stands on one side of them.
            let clip = effects::clipping_type(c);
            let bars = match &clip.kind {
                NodeKind::Text(t) if effects::has_bars(t) && clip.projection().is_some() => cull_bounds(symbols, &clip),
                NodeKind::Text(t) if effects::has_bars(t) => glyphs_box(symbols, t, clip.appearance.outset()),
                _ => None,
            };
            let b = craft_geom::union_opt(Some(b), bars).unwrap_or(b);
            let background = matches!(c.kind, NodeKind::Text(_))
                .then(|| c.clip_paint().background)
                .flatten()
                .and_then(|n| crate::brush_fx::cull_bounds(symbols, &n));
            let b = craft_geom::union_opt(Some(b), background).unwrap_or(b);
            if effects::needs_bake(c) {
                let s = match &c.kind {
                    NodeKind::Text(t) => c.appearance.outset().max(t.char_paint_reach()),
                    _ => c.appearance.outset(),
                };
                let region = effects::clip_outline(c).map(|(bp, _)| bp.bounding_box().inflate(s, s));
                let painted = if has_fx(c) { visual_bounds(symbols, c) } else { None };
                // A stroke that a Transform effect scales is drawn at its scaled weight.
                let scaled = c.clip_paint().stroke.filter(effects::has_transform_options).and_then(|s| cull_bounds(symbols, &s));
                [region, painted, scaled].into_iter().fold(Some(b), craft_geom::union_opt).unwrap_or(b)
            } else {
                b
            }
        }
        _ => b,
    }
}

/// The bounds of the art a 3D effect of `n` draws (Revolve, Extrude & Bevel, Inflate, Rotate),
/// built now, without `n`'s own raster effects ([`three_d_art_bounds`]): `None` when it draws no
/// such art, `Some(None)` when that art paints nothing. The renderer measures the art it keeps
/// instead ([`crate::Renderer::bounds_of`]).
fn three_d_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Option<Rect>> {
    if !effects::has_revolve(n) && !effects::has_solid(n) {
        return None;
    }
    let doc = Some(symbols.document());
    let art = effects::three_d_bounds_art_in(doc, n)?;
    Some(three_d_art_bounds(symbols, &art))
}

/// The bounds of `art`, the art a 3D effect draws for an object, as the renderer draws it: with
/// its geometry effects, without the raster effects the object paints over it (which
/// [`with_own_raster_reach`] adds), and each object in it with the raster effects of its own fills
/// and strokes and the art of its brushed strokes (a stroke without a 3D effect of its own keeps
/// its brush): the art itself, which Rasterize and exports take, not the room culling leaves.
pub(crate) fn three_d_art_bounds(symbols: &SymbolBoxes, art: &Node) -> Option<Rect> {
    fn pieces(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
        match &n.kind {
            NodeKind::Group { children, clip: false } if !has_object_fx(n) => {
                children.iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, pieces(symbols, c)))
            }
            // The art its brushed strokes draw, not the room culling leaves for it.
            _ => {
                let brushed = vectorcraft_brush::has_brush(n)
                    .then(|| vectorcraft_brush::expand(symbols.document(), n))
                    .flatten()
                    .and_then(|art| art.visual_bounds_with(symbols));
                craft_geom::union_opt(cull_bounds(symbols, n), brushed)
            }
        }
    }
    let mut art = art.clone();
    // The Transform effects left keep the reference points they have with the raster effects.
    effects::pin_transforms(&mut art);
    art.appearance.effects.retain(|e| effects::is_geometry(&e.id));
    let art = effects::evaluate_container(Some(symbols.document()), &art).unwrap_or(art);
    pieces(symbols, &art)
}

/// `b`, the bounds of what `n` draws, grown by how far `n`'s own raster effects paint past it: those
/// around its whole art ([`effects::outer_effects`]), as the copies of a Transform effect that carry
/// the ones listed before it are measured in `b`.
pub(crate) fn with_own_raster_reach(symbols: &SymbolBoxes, n: &Node, b: Rect) -> Rect {
    let o = outset(symbols, &effects::raster_effects_of(effects::outer_effects(n), n.id.0), b);
    b.inflate(o, o)
}

/// `b`, the [`cull_bounds`] of `art`, grown to hold the art that the brushed strokes in it draw
/// ([`drawn_bounds`]), which can reach past the strokes' own weight: the region that raster effects
/// around `art` are made from.
pub(super) fn with_brush_art(symbols: &SymbolBoxes, art: &Node, b: Rect) -> Rect {
    use std::ops::ControlFlow;
    let brushed = art.try_walk(&mut |n| if crate::brush_fx::pad(symbols, n) > 0.0 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) });
    if brushed.is_continue() {
        return b;
    }
    drawn_bounds(symbols, art).map_or(b, |drawn| b.union(drawn))
}

/// `n`'s own box, type's grown to hold its glyphs ([`glyphs_box`]), a blend's to hold its
/// spine-placed keys and steps and a radial or mirror repeat's to hold its placed copies: what it
/// draws when its object effects leave it as it is (Revolve builds no art from type).
fn own_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let b = match &n.kind {
        NodeKind::Blend { .. } => craft_geom::union_opt(n.reach_bounds_with(symbols), placed_live_effect_bounds(symbols, n)),
        NodeKind::Repeat(_) => craft_geom::union_opt(n.visual_bounds_with(symbols), placed_live_effect_bounds(symbols, n)),
        _ => n.visual_bounds_with(symbols),
    }?;
    Some(match &n.kind {
        NodeKind::Text(t) => {
            let text = craft_geom::union_opt(Some(b), glyphs_box(symbols, t, n.appearance.outset()));
            let path = n.type_path_shape().and_then(|p| crate::brush_fx::cull_bounds(symbols, &p));
            craft_geom::union_opt(text, path).unwrap_or(b)
        }
        _ => b,
    })
}

/// A radial, mirror or Repeater layout's copies or a spine-aligned blend's steps, measured after
/// placement. Geometry effects run on the placed shapes, so their reach on the source
/// need not cover what they paint.
/// Without effects inside it, the renderer keeps the quick bounds without evaluating the copies or
/// steps; `n`'s own effects run on the placed whole and are measured by the caller.
fn placed_live_effect_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    // With Distorted on, the boundary's geometry effects run on the copies as one group, clipped
    // or not, so they can move the copies past the boundary.
    let distorted = matches!(&n.kind, NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid)
        if grid.distorted && grid.boundary_distortion.as_ref().is_some_and(|d| d.effects.iter().any(|e| e.visible))));
    match &n.kind {
        NodeKind::Blend { spec, .. } if spec.orientation == vectorcraft_doc::BlendOrientation::AlignToPath => {}
        NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.clipped) => {
            if !distorted {
                return None;
            }
            // The clipped copies stay inside the boundary, so the boundary filled and carrying the
            // effects holds everything the group draws, without copying the source. The group
            // takes the Repeater's id, as the drawn clip group does, which seeds Random in a
            // Transform effect.
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &r.kind else { return None };
            let mut filled = (**r.boundary()?).clone();
            filled.appearance = vectorcraft_doc::Appearance::default_art().into();
            let mut group = Node::group(n.id, vec![std::sync::Arc::new(filled)]);
            group.appearance.effects.clone_from(&grid.boundary_distortion.as_ref()?.effects);
            return cull_bounds(symbols, &group);
        }
        NodeKind::Repeat(r)
            if matches!(
                r.kind,
                vectorcraft_doc::RepeatKind::Radial { .. } | vectorcraft_doc::RepeatKind::Mirror { .. } | vectorcraft_doc::RepeatKind::Repeater(_)
            ) => {}
        _ => return None,
    }
    let mut has_effects = distorted;
    n.walk_art(&mut |c| {
        has_effects |= !std::ptr::eq(c, n)
            && (has_fx(c)
                || has_object_fx(c)
                || match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => symbols.has_effects(symbol),
                    _ => false,
                });
    });
    if !has_effects {
        return None;
    }
    effects::expand_live(Some(symbols.document()), n).iter().fold(None, |acc, c| craft_geom::union_opt(acc, cull_bounds(symbols, c)))
}

/// How far the glyphs of type `n` and their strokes can paint past its visual bounds
/// ([`effects::type_reach_past`]), with type in perspective measured by its [`cull_bounds`].
fn type_reach_past(symbols: &SymbolBoxes, n: &Node) -> f64 {
    effects::type_reach_past(symbols, n, cull_bounds)
}

/// How far type in `n` can paint past its own geometric bounds ([`effects::placed_type_reach`]),
/// with type in perspective measured by its [`cull_bounds`].
fn placed_type_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    effects::placed_type_reach(symbols, n, cull_bounds)
}

/// How far the content of live object `n` (a blend, envelope or repeat) can paint past its visual
/// bounds: for each object in it, how far the effects in a symbol instance's art paint past that
/// art ([`art_effects_reach`]), how far brush art can paint ([`crate::brush_fx::pad`]) and how far
/// the object's own effects paint past it ([`path_effects_reach`], [`member_effects_reach`]), on
/// the farthest side; for a path whose live-effect plug-ins paint their pieces, how far its pieces
/// and their brush art reach past it ([`painted_cull_bounds`]). 0 for a clipped Repeater, whose
/// source effects cannot escape its boundary, and for any other kind of object. An envelope with
/// Distort Appearance bakes the effects in its symbols' art into the paths it draws, in Outline
/// view too, so when `n` holds one, the effects in symbol art are measured as Preview draws them
/// ([`art_effects_reach_in`]). With `culls`, for bounds that leave room rather than measure what is
/// drawn, type counts as far as it can paint past its box as `n` places it ([`placed_type_reach`]),
/// in symbol art too.
fn live_content_reach(symbols: &SymbolBoxes, n: &Node, culls: bool) -> f64 {
    if !vectorcraft_doc::live::is_live(n)
        || matches!(&n.kind, NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.clipped))
    {
        return 0.0;
    }
    let baked = holds_baking(n);
    let mut reach = if culls { placed_type_reach(symbols, n) } else { 0.0 };
    n.walk_art(&mut |c| {
        let own = match painted_cull_bounds(symbols, c) {
            Some(b) => match (b, c.visual_bounds_with(symbols)) {
                (Some(b), Some(v)) => [v.x0 - b.x0, v.y0 - b.y0, b.x1 - v.x1, b.y1 - v.y1].into_iter().fold(0.0, f64::max),
                _ => 0.0,
            },
            None => art_effects_reach_in(symbols, c, baked).max(path_effects_reach(symbols, c)) + crate::brush_fx::pad(symbols, c),
        };
        reach = reach.max(own);
    });
    reach.max(member_effects_reach(symbols, n, false, false))
}

/// Is `n` an envelope with Distort Appearance, which bakes the effects in its art?
fn bakes_effects(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Envelope { options, .. } if options.distort_appearance)
}

/// Is `n` an envelope that bakes the effects in its art ([`bakes_effects`]), or does it hold one?
fn holds_baking(n: &Node) -> bool {
    use std::ops::ControlFlow;
    n.try_walk(&mut |c| if bakes_effects(c) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// How far the effects of a group, type, an image, a symbol instance, a placed document or a live
/// object in live object `n` paint past that object's visual bounds, on its farthest side
/// ([`member_reach`]). `bent` is true when an envelope around `n` bends it, and `baked` when one
/// around it bakes its effects ([`bakes_effects`]) or `n` holds one that bakes art: that art draws
/// where its effects put it, also in a layer whose Preview is off. 0 for a clipped Repeater, as in
/// [`live_content_reach`]. An envelope leaves the effects of an Intertwine group out of a clipping
/// path, and a clip hides what its other members paint past it. The members of a layer are measured
/// in the mode its Layer Options draw it in, except that with `baked` a layer whose Preview is off
/// stays in Preview.
fn member_effects_reach(symbols: &SymbolBoxes, n: &Node, bent: bool, baked: bool) -> f64 {
    let mode = crate::placed_document::LayerMode::now().and_then(|m| m.inside(n));
    let _mode = mode.filter(|m| !(baked && m.outline)).map(crate::placed_document::LayerMode::enter);
    let members = match &n.kind {
        NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.clipped) => return 0.0,
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    };
    let bent = (bent || matches!(n.kind, NodeKind::Envelope { .. })) && !n.clips();
    let baked = baked || bakes_effects(n);
    members.iter().filter(|c| c.visible).map(|c| member_reach(symbols, c, bent, baked || holds_baking(c))).fold(0.0, f64::max)
}

/// [`member_effects_reach`] of one object, `c`. An object with visible effects is measured with
/// everything in it ([`cull_bounds`]), so only the outermost ones are. With `bent`, the effects of
/// the Intertwine groups in `c`, which draw only in an envelope, count too
/// ([`with_bent_intertwines`], [`bent_art_reach`]). With `baked`, the layers in such an object whose
/// Preview is off are measured in Preview ([`with_layers_in_preview`]).
fn member_reach(symbols: &SymbolBoxes, c: &Node, bent: bool, baked: bool) -> f64 {
    let shown = if baked && c.appearance.effects.iter().any(|e| e.visible) { with_layers_in_preview(c) } else { None };
    let c = shown.as_ref().unwrap_or(c);
    match &c.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => 0.0,
        _ if c.appearance.effects.iter().any(|e| e.visible) => {
            let (shown, left) = with_bent_intertwines(symbols, c, bent, baked);
            past_box(cull_bounds(symbols, &shown), c.visual_bounds_with(symbols)) + left
        }
        NodeKind::SymbolInstance { .. } if bent => bent_art_reach(symbols, c, baked),
        _ => member_effects_reach(symbols, c, bent, baked),
    }
}

/// `n` with Preview on in each layer that has it off, `n` itself or in it at any depth, as an
/// envelope with Distort Appearance bakes it. `None` when it holds no such layer.
fn with_layers_in_preview(n: &Node) -> Option<Node> {
    fn outlined(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Layer { preview: false, .. }) || n.children().is_some_and(|c| c.iter().any(|c| outlined(c)))
    }
    fn show(n: &mut Node) {
        if let NodeKind::Layer { preview, .. } = &mut n.kind {
            *preview = true;
        }
        for c in n.children_mut().into_iter().flatten() {
            if outlined(c) {
                show(Arc::make_mut(c));
            }
        }
    }
    outlined(n).then(|| {
        let mut n = n.clone();
        show(&mut n);
        n
    })
}

/// Is `n` an Intertwine group with a visible effect of its own? Only an envelope around the group
/// draws that effect, on the plain group that it makes of it.
fn is_effected_intertwine(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Intertwine { .. }) && n.appearance.effects.iter().any(|e| e.visible)
}

/// Is or holds the art of the symbol named `symbol`, or of a symbol an instance in it shows, an
/// Intertwine group with a visible effect?
fn art_holds_effected_intertwine(symbols: &SymbolBoxes, symbol: &str) -> bool {
    art_holds(symbols, "Intertwine group with effects", symbol, is_effected_intertwine)
}

/// `n` with each Intertwine group that has effects, `n` itself or in it at any depth, as the plain
/// group with those effects that an envelope around it bends: `n` as it is when `bent` is false. A
/// symbol instance whose art holds such a group becomes that art, while the art placed for `n` stays
/// within `limit` objects, those in opacity masks included. The number returned is how far the
/// farthest of the instances past the limit, which stay instances, paints past its box
/// ([`bent_art_reach`], with `baked`): 0 when there are none. Clip groups and clipping layers keep
/// their members, whose effects do not show past them ([`member_effects_reach`]), and so does an
/// envelope, which measures its own as bent.
fn with_bent_intertwines_within<'a>(
    symbols: &SymbolBoxes,
    n: &'a Node,
    (bent, baked): (bool, bool),
    limit: u64,
) -> (std::borrow::Cow<'a, Node>, f64) {
    fn holds(symbols: &SymbolBoxes, n: &Node) -> bool {
        match &n.kind {
            NodeKind::Envelope { .. } => false,
            _ if !n.visible || n.clips() => false,
            _ if is_effected_intertwine(n) => true,
            NodeKind::SymbolInstance { symbol, .. } => art_holds_effected_intertwine(symbols, symbol),
            _ => n.children().is_some_and(|c| c.iter().any(|c| holds(symbols, c))),
        }
    }
    fn bend(symbols: &SymbolBoxes, n: &mut Node, baked: bool, left: &mut u64, past: &mut f64) {
        let doc = Some(symbols.document());
        let plain = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let count = symbols.symbol(symbol).map_or(0, |s| s.art.count_with_masks() as u64);
                let Some(rest) = left.checked_sub(count) else {
                    *past = past.max(bent_art_reach(symbols, n, baked));
                    return;
                };
                *left = rest;
                effects::outline_object(doc, n)
            }
            _ if is_effected_intertwine(n) => Some(effects::measuring_effects(|| effects::expanded_live_group(doc, n))),
            _ => None,
        };
        if let Some(mut group) = plain {
            group.appearance.effects.extend(n.appearance.effects_on_art());
            *n = group;
        }
        for c in n.children_mut().into_iter().flatten() {
            if holds(symbols, c) {
                bend(symbols, Arc::make_mut(c), baked, left, past);
            }
        }
    }
    if !bent || !holds(symbols, n) {
        return (std::borrow::Cow::Borrowed(n), 0.0);
    }
    let (mut group, mut left, mut past) = (n.clone(), limit, 0.0);
    bend(symbols, &mut group, baked, &mut left, &mut past);
    (std::borrow::Cow::Owned(group), past)
}

/// [`with_bent_intertwines_within`] of [`effects::SYMBOL_ART_MAX_NODES`] objects.
fn with_bent_intertwines<'a>(symbols: &SymbolBoxes, n: &'a Node, bent: bool, baked: bool) -> (std::borrow::Cow<'a, Node>, f64) {
    with_bent_intertwines_within(symbols, n, (bent, baked), effects::SYMBOL_ART_MAX_NODES)
}

/// [`member_reach`] of the art of symbol instance `n` in an envelope, as the linear part of the
/// instance's transform places it, or through the symbol's 9-slice guides when that reaches farther
/// ([`vectorcraft_doc::Document::place_symbol_art`]), measured as Preview draws it when `baked` is
/// true and in the current layer mode otherwise, as [`art_effects_reach_in`] measures art. `symbols`
/// keeps the reach for each symbol, set of paints that the instance overrides and linear part apart in
/// Outline view, in Preview and with `baked` ([`SymbolBoxes::part_reach`]). What an overridden paint
/// adds to the box of the art counts too, as in [`art_reach_past`]. 0 for art that holds no Intertwine
/// group with effects, which [`art_effects_reach`] measures, and for any other kind of object.
fn bent_art_reach(symbols: &SymbolBoxes, n: &Node, baked: bool) -> f64 {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return 0.0 };
    if !art_holds_effected_intertwine(symbols, symbol) {
        return 0.0;
    }
    let [m0, m1, m2, m3, _, _] = xf.as_coeffs();
    let overrides = &n.extras().symbol_overrides;
    let outline = crate::placed_document::LayerMode::now().filter(|m| m.outline);
    let past = |art: &Node, [m0, m1, m2, m3]: [f64; 4]| {
        let _preview = outline.filter(|_| baked).map(|m| crate::placed_document::LayerMode { outline: false, ..m }.enter());
        let (doc, linear) = (symbols.document(), Affine::new([m0, m1, m2, m3, 0.0, 0.0]));
        let reach = |shown: &Node, boxes: &[&Node]| {
            let shown_box = shown.visual_bounds_with(symbols);
            let added = boxes.iter().map(|n| past_box(shown_box, n.visual_bounds_with(symbols))).fold(0.0, f64::max);
            // An instance draws the root of its symbol's art even when that is hidden.
            let mut shown = shown.clone();
            shown.visible = true;
            added + member_reach(symbols, &shown, true, baked)
        };
        let whole = reach_past_art(art, overrides, linear, reach);
        if doc.symbol_nine_slice(symbol).is_none() {
            return whole;
        }
        // The guides can leave a cell of art smaller than its natural size empty, so the reach that
        // stands in for others past the limit takes in the art placed without them.
        let sliced = |shown: &Node, boxes: &[&Node]| {
            let place = |n: &Node| doc.place_symbol_art(symbol, n, linear);
            let boxes: Vec<Node> = boxes.iter().filter_map(|n| place(n)).collect();
            place(shown).map_or(0.0, |shown| reach(&shown, &boxes.iter().collect::<Vec<_>>()))
        };
        whole.max(reach_past_art(art, overrides, Affine::IDENTITY, sliced))
    };
    let measure = |linear: [f64; 4]| symbols.measure_art(symbol, |art| past(art, linear)).unwrap_or(0.0);
    let kind = match (baked, outline.is_some()) {
        (true, _) => "baked bent art",
        (false, true) => "bent art in Outline view",
        (false, false) => "bent art",
    };
    let by_value = reach_by_value(symbols, symbol, overrides);
    symbols.part_reach(kind, symbol, overrides, by_value, [m0, m1, m2, m3], &measure) * n.art_stroke_scale().max(1.0)
}

/// Whether the reach of the art of the symbol named `symbol` depends on every value in `overrides`:
/// the art holds an effect that a color or an opacity can reshape.
fn reach_by_value(symbols: &SymbolBoxes, symbol: &str, overrides: &[SymbolOverride]) -> bool {
    !overrides.is_empty() && art_holds(symbols, "effect shaped by paint", symbol, effects::has_effect_shaped_by_paint)
}

/// How far the effects of path or compound path `n` (a drop shadow, a glow, a geometry effect)
/// paint past its visual bounds, on its farthest side ([`visual_bounds`]): 0 when it has no
/// visible effects, and for any other kind of object.
fn path_effects_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    if !has_fx(n) {
        return 0.0;
    }
    match (visual_bounds(symbols, n), n.visual_bounds_with(symbols)) {
        (Some(c), Some(v)) => [v.x0 - c.x0, v.y0 - c.y0, c.x1 - v.x1, c.y1 - v.y1].into_iter().fold(0.0, f64::max),
        _ => 0.0,
    }
}

/// How far the effects in the art of symbol instance `n` (and in the art of the symbols the
/// instances in it show) paint past that art's visual bounds, on its farthest side, measured on the
/// art as the instance places it before its effects run: 0 when the art has no visible effects, and
/// for any other kind of object. In Outline view it is also how far the members of a clip group or
/// clipping layer in the art draw past the clip. The reach is the same wherever the art is moved
/// to, so the art is placed by the linear part of the instance's transform alone, and `symbols`
/// keeps the reach for each symbol, set of paints that the instance overrides and linear part, up to
/// a limit ([`SymbolBoxes::effects_reach`], [`SymbolBoxes::outline_reach`]).
fn art_effects_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    art_effects_reach_in(symbols, n, false)
}

/// [`art_effects_reach`], measured as Preview draws the art when `baked` is true: in an envelope
/// with Distort Appearance, which bakes the art's effects into its paths in Outline view too.
/// The returned reach grows in proportion to any increase in the instance's art stroke scale above 1.
fn art_effects_reach_in(symbols: &SymbolBoxes, n: &Node, baked: bool) -> f64 {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return 0.0 };
    let [m0, m1, m2, m3, _, _] = xf.as_coeffs();
    let overrides = &n.extras().symbol_overrides;
    let by_value = || reach_by_value(symbols, symbol, overrides);
    // Outline view draws no effects in a symbol's art, so they reach nowhere there, except in a
    // template layer in the art or in the art of a symbol an instance in it shows, which stays in
    // Preview. Outline view also draws the members of a clip group or clipping layer in that art
    // whole, past the clip that the instance's visual box stops at, with or without effects. Such
    // art is measured in Outline view, where the effects of the groups that hold a template layer
    // are not drawn, once for each symbol and linear part up to the limit of
    // [`SymbolBoxes::outline_reach`], which keeps these reaches apart from the ones measured in
    // Preview, the mode an instance in a template layer is drawn in.
    if crate::placed_document::LayerMode::now().is_some_and(|m| m.outline) && !baked {
        if !(art_holds(symbols, "clip", symbol, Node::clips)
            || symbols.has_effects(symbol) && art_holds(symbols, "template layer", symbol, Node::is_template))
        {
            return 0.0;
        }
        let measure = |linear: [f64; 4]| art_reach_past(symbols, symbol, overrides, linear);
        return symbols.outline_reach(symbol, overrides, by_value(), [m0, m1, m2, m3], &measure) * n.art_stroke_scale().max(1.0);
    }
    if !symbols.has_effects(symbol) {
        return 0.0;
    }
    let measure = |linear: [f64; 4]| {
        let _preview =
            crate::placed_document::LayerMode::now().filter(|m| m.outline).map(|m| crate::placed_document::LayerMode { outline: false, ..m }.enter());
        art_reach_past(symbols, symbol, overrides, linear)
    };
    symbols.effects_reach(symbol, overrides, by_value(), [m0, m1, m2, m3], &measure) * n.art_stroke_scale().max(1.0)
}

/// How far the effects in the art of the symbol named `symbol`, with `overrides` on it and placed by
/// the linear part `[m0, m1, m2, m3]`, paint past its visual bounds, on its farthest side, measured in
/// the current layer mode. The visual bounds are those of the art as the symbol has it, which an
/// instance is measured by, and those of the art with `overrides`, which an instance that scales its
/// strokes is measured by. A stroke that an override paints or takes away counts too, which leaves
/// more room than needed around an instance whose own box already holds the effect. Art with hidden
/// members is measured with and without them ([`reach_past_art`]).
fn art_reach_past(symbols: &SymbolBoxes, symbol: &str, overrides: &[SymbolOverride], [m0, m1, m2, m3]: [f64; 4]) -> f64 {
    let xf = Affine::new([m0, m1, m2, m3, 0.0, 0.0]);
    let past = |shown: &Node, boxes: &[&Node]| {
        let drawn = cull_bounds(symbols, shown);
        boxes.iter().map(|n| past_box(drawn, n.visual_bounds_with(symbols))).fold(0.0, f64::max)
    };
    symbols.measure_art(symbol, |art| reach_past_art(art, overrides, xf, past)).unwrap_or(0.0)
}

/// Whether the art of the symbol named `name`, or the art of a symbol an instance in it shows, at
/// any depth, holds an object that `test` accepts, such as a template layer. `kind` names what
/// `test` looks for. Checked once for each symbol and `kind` for these boxes. False for a symbol
/// whose art [`SymbolBoxes::measure_art`] does not measure (a symbol that holds itself).
fn art_holds(symbols: &SymbolBoxes, kind: &'static str, name: &str, test: fn(&Node) -> bool) -> bool {
    let found = || symbols.measure_art(name, |art| node_holds(symbols, kind, art, test)).map(|t| if t { 1.0 } else { 0.0 });
    symbols.measured_width(kind, name, found).is_some_and(|t| t > 0.0)
}

/// Whether `test` accepts `n` or an object in it, the art of the symbols its instances show included
/// ([`art_holds`]).
fn node_holds(symbols: &SymbolBoxes, kind: &'static str, n: &Node, test: fn(&Node) -> bool) -> bool {
    test(n)
        || matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if art_holds(symbols, kind, symbol, test))
        || n.children().is_some_and(|c| c.iter().any(|c| node_holds(symbols, kind, c, test)))
}

/// How far the effects in the art of symbol instance `n` paint past `r`, that art as `n`'s own
/// geometry effects reshape it ([`effects::reshape`]), on its farthest side: 0 when the art has no
/// visible effects, and for any other kind of object. The art in `r` is measured without the raster
/// effects of `n` that `r` carries, by [`cull_bounds_in`] with `after_reshape` false: the effects in
/// the art of an instance in it are measured before that instance's own geometry effects run. With
/// `culls`, art that holds type that paints past its box ([`placed_type_reach`]) is measured too.
fn reshaped_art_effects_reach(symbols: &SymbolBoxes, n: &Node, r: &Node, culls: bool) -> f64 {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return 0.0 };
    if !symbols.has_effects(symbol) && !(culls && placed_type_reach(symbols, n) > 0.0) {
        return 0.0;
    }
    let art = r
        .children()
        .into_iter()
        .flatten()
        .fold(None, |acc, c| craft_geom::union_opt(acc, cull_bounds_in(symbols, c, false, false, false, &OutputWork::new(OUTPUT_PLACEMENTS))));
    match (art, r.visual_bounds_with(symbols)) {
        (Some(c), Some(v)) => [v.x0 - c.x0, v.y0 - c.y0, c.x1 - v.x1, c.y1 - v.y1].into_iter().fold(0.0, f64::max),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, NodeId, RepeatKind, RepeatSpec};

    #[test]
    fn repeater_revision_clipped_effects_skip_placement() {
        let doc = Document::new(200.0, 200.0);
        let mut source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        source.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x":200,"y":0,"blur":0}), visible: true });
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let symbols = doc.symbol_boxes();
        let live = Node::new(NodeId(3), NodeKind::Repeat(spec.clone()));
        assert!(placed_live_effect_bounds(&symbols, &live).is_none());
        assert_eq!(cull_bounds(&symbols, &live), live.visual_bounds_with(&symbols));
        let RepeatKind::Repeater(g) = &mut spec.kind else { panic!("a Repeater grid") };
        g.clipped = false;
        assert!(placed_live_effect_bounds(&symbols, &Node::new(NodeId(4), NodeKind::Repeat(spec.clone()))).is_some());
        spec.source.clear();
        let RepeatKind::Repeater(g) = &mut spec.kind else { panic!("a Repeater grid") };
        g.clipped = true;
        let empty = Node::new(NodeId(5), NodeKind::Repeat(spec));
        assert!(placed_live_effect_bounds(&symbols, &empty).is_none());
        assert!(cull_bounds(&symbols, &empty).is_none());
    }

    #[test]
    fn repeater_review_boundary_effects_do_not_expand_painted_art() {
        let doc = Document::new(200.0, 200.0);
        let source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        boundary.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x":200,"y":0,"blur":0}), visible: true });
        let spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let symbols = doc.symbol_boxes();
        let live = Node::new(NodeId(3), NodeKind::Repeat(spec));
        assert!(placed_live_effect_bounds(&symbols, &live).is_none());
        assert_eq!(live_content_reach(&symbols, &live, true), 0.0);
    }

    #[test]
    fn repeater_bounds_include_the_sources_effect_on_each_copy() {
        let doc = Document::new(200.0, 200.0);
        let mut source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        source.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 20, "y": 0, "blur": 0}), visible: true });
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        let expanded = Node::group(NodeId(4), spec.expand(Some(&doc)).into_iter().map(Arc::new).collect());
        let live = Node::new(NodeId(3), NodeKind::Repeat(spec));
        let symbols = doc.symbol_boxes();
        let plain = live.visual_bounds_with(&symbols).unwrap();
        let expanded_bounds = cull_bounds(&symbols, &expanded).unwrap();
        assert!(expanded_bounds.x1 > plain.x1, "the copies' shadows reach past their shapes");
        let placed = placed_live_effect_bounds(&symbols, &live).expect("the copies' effects are measured");
        assert!(placed.contains_rect(expanded_bounds), "{placed:?} holds the expanded art's {expanded_bounds:?}");
        let culled = cull_bounds(&symbols, &live).unwrap();
        assert!(culled.contains_rect(expanded_bounds), "{culled:?} holds the expanded art's {expanded_bounds:?}");
    }

    /// In Preview, a symbol's layer whose Preview is off draws an Intertwine group in it in outline,
    /// without its effects. An envelope with Distort Appearance measures it with them, and the same
    /// boxes keep the two reaches apart, whichever is measured first.
    #[test]
    fn an_intertwine_group_in_an_outlined_layer_has_a_reach_of_its_own_in_a_baked_envelope() {
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut woven = Node::new(NodeId(2), NodeKind::Intertwine { children: vec![square.clone(), square] });
        woven.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
        let mut layer = Node::layer(NodeId(3), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { preview, children, .. } = &mut layer.kind else { panic!("a layer") };
        (*preview, *children) = (false, vec![Arc::new(woven)]);
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Woven".into(), art: Arc::new(layer) });
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY });
        let _mode = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        for order in [[false, true], [true, false]] {
            let symbols = doc.symbol_boxes();
            for baked in order {
                let reach = bent_art_reach(&symbols, &instance, baked);
                assert_eq!(reach > 199.0, baked, "baked {baked}, measured in the order {order:?}: {reach}");
            }
        }
    }

    /// An instance is measured by its symbol's art without its overrides, so a 20 pt stroke that an
    /// override paints on the art adds 10 points to the 200 that the Intertwine group's effect moves
    /// it. The same boxes keep the reaches with and without the override apart.
    #[test]
    fn an_overridden_stroke_adds_to_the_reach_of_an_intertwine_group_in_symbol_art() {
        use vectorcraft_color::{Color, Paint};
        let unpainted = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 20.0);
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), unpainted));
        let mut woven = Node::new(NodeId(2), NodeKind::Intertwine { children: vec![square.clone(), square] });
        woven.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Woven".into(), art: Arc::new(woven) });
        let plain = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY });
        let mut stroked = plain.clone();
        stroked.extras_mut().symbol_overrides =
            vec![SymbolOverride { path: vec![0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let symbols = doc.symbol_boxes();
        for (what, instance, reach) in [("no override", &plain, 200.0), ("a painted stroke", &stroked, 210.0)] {
            let measured = bent_art_reach(&symbols, instance, false);
            assert!((measured - reach).abs() < 1e-6, "{what}: {measured}, not {reach}");
        }
    }

    /// In Preview, a layer whose Preview is off draws without its own effects. An envelope with
    /// Distort Appearance bakes them, so it measures the layer with them, also when it is in a group
    /// that has effects of its own.
    #[test]
    fn a_layer_with_effects_and_preview_off_is_measured_with_them_in_a_baked_envelope() {
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let shadow = |x: f64| Effect { id: "stylize.dropShadow".into(), params: json!({"x": x, "y": 0, "blur": 0}), visible: true };
        let mut layer = Node::layer(NodeId(2), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { preview, children, .. } = &mut layer.kind else { panic!("a layer") };
        (*preview, *children) = (false, vec![square]);
        layer.appearance.effects.push(shadow(200.0));
        let mut group = Node::group(NodeId(3), vec![Arc::new(layer.clone())]);
        group.appearance.effects.push(shadow(1.0));
        let doc = Document::new(200.0, 200.0);
        let _mode = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        for (what, member) in [("the layer", &layer), ("a group around it", &group)] {
            for baked in [false, true] {
                let reach = member_reach(&doc.symbol_boxes(), member, true, baked);
                assert_eq!(reach > 199.0, baked, "{what}, baked {baked}: {reach}");
            }
        }
    }

    /// Only the art in an envelope with Distort Appearance is baked: a layer beside such an envelope,
    /// both in one without that option, is measured with its Preview off, as it draws. The baked art
    /// is measured with its effects also when the envelope is in a layer whose Preview is off.
    #[test]
    fn a_layer_beside_a_baked_envelope_is_measured_with_its_preview_off() {
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let shadow = |x: f64| Effect { id: "stylize.dropShadow".into(), params: json!({"x": x, "y": 0, "blur": 0}), visible: true };
        let envelope = |id, distort_appearance, content: Vec<Arc<Node>>| {
            let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let options = vectorcraft_doc::live::EnvelopeOptions { distort_appearance, ..Default::default() };
            let frame = Box::new(Affine::IDENTITY);
            Arc::new(Node::new(NodeId(id), NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame }))
        };
        let mut layer = Node::layer(NodeId(2), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { preview, children, .. } = &mut layer.kind else { panic!("a layer") };
        (*preview, *children) = (false, vec![square.clone()]);
        layer.appearance.effects.push(shadow(200.0));
        let layer = Arc::new(layer);
        let mut group = Node::group(NodeId(3), vec![layer.clone()]);
        group.appearance.effects.push(shadow(1.0));
        let doc = Document::new(200.0, 200.0);
        let _mode = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        for (what, member) in [("the layer", layer), ("a group around it", Arc::new(group))] {
            for inside in [false, true] {
                let (baked, beside) = if inside { (member.clone(), square.clone()) } else { (square.clone(), member.clone()) };
                let outer = envelope(5, false, vec![envelope(4, true, vec![baked]), beside]);
                let reach = live_content_reach(&doc.symbol_boxes(), &outer, false);
                assert_eq!(reach > 199.0, inside, "{what}, in the baked envelope {inside}: {reach}");
            }
            let mut around = Node::layer(NodeId(6), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, children, .. } = &mut around.kind else { panic!("a layer") };
            (*preview, *children) = (false, vec![envelope(4, true, vec![member])]);
            let reach = live_content_reach(&doc.symbol_boxes(), &envelope(5, false, vec![Arc::new(around)]), false);
            assert!(reach > 199.0, "{what}, in a baked envelope in a layer with Preview off: {reach}");
        }
    }

    /// The art of a symbol instance counts with its opacity masks toward the objects that measuring
    /// an object in an envelope may place. An instance past that limit stays one, and the reach of
    /// the Intertwine group in its art, which an effect moves 200 points, is given beside it.
    #[test]
    fn an_instance_past_the_object_limit_gives_the_reach_of_its_masked_intertwine_group() {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut woven = Node::new(NodeId(1), NodeKind::Intertwine { children: vec![Arc::new(square(2)), Arc::new(square(3))] });
        woven.appearance.effects.push(effect("distort.transform", json!({"moveH": 200})));
        woven.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(4), false)));
        let (unmasked, masked) = (woven.count() as u64, woven.count_with_masks() as u64);
        assert!(unmasked < masked, "{unmasked} objects, {masked} with the mask");
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Woven".into(), art: Arc::new(woven) });
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY });
        let mut group = Node::group(NodeId(6), vec![Arc::new(instance)]);
        group.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 1, "y": 0, "blur": 0})));
        let symbols = doc.symbol_boxes();
        for (limit, kept) in [(unmasked, true), (masked, false)] {
            let (shown, past) = with_bent_intertwines_within(&symbols, &group, (true, false), limit);
            let stays = matches!(shown.children().unwrap()[0].kind, NodeKind::SymbolInstance { .. });
            assert_eq!((stays, past > 199.0), (kept, kept), "at most {limit} objects: {past}");
        }
    }

    /// An Intertwine group 8 points high and scaled to 900% by its effect, in the middle cell of a
    /// symbol drawn five times the size its art is stored at. The instance is 200 points high: the
    /// group is 120 and its effect reaches 480 past it. Once the boxes have measured all the reaches
    /// they keep, the estimate for the instance is no shorter.
    #[test]
    fn a_reach_estimated_past_the_limit_holds_an_intertwine_group_in_nine_slice_guides() {
        let square = |id, half: f64, a| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(-half, -half, half, half)), a));
        let fill = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let mut woven = Node::new(NodeId(1), NodeKind::Intertwine { children: vec![square(2, 4.0, fill.clone()), square(3, 4.0, fill.clone())] });
        woven.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleV": 900}), visible: true });
        let instance = |id, symbol: &str, xf| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        let leaf = Arc::new(instance(4, "Leaf", Affine::IDENTITY));
        let mut doc = Document::new(200.0, 200.0);
        let art = Arc::new(Node::group(NodeId(5), vec![square(6, 10.0, Appearance::default()), leaf, Arc::new(woven)]));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Leaf".into(), art: square(7, 1.0, fill) });
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art });
        doc.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({ "Holder": [100.0, 100.0] }));
        doc.set_symbol_nine_slice("Holder", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let placed = instance(8, "Holder", Affine::scale_non_uniform(5.0, 10.0));
        let measured = bent_art_reach(&doc.symbol_boxes(), &placed, false);
        assert!((479.999..500.0).contains(&measured), "{measured}: the effect reaches 480, and 320 without the guides");
        let full = doc.symbol_boxes();
        for i in 0..4096 {
            full.part_reach("other", "Holder", &[], false, [1.0, 0.0, 0.0, 1.0 + f64::from(i)], &|_| 0.0);
        }
        let estimated = bent_art_reach(&full, &placed, false);
        assert!(estimated >= measured, "{estimated} past the limit, {measured} measured");
    }

    #[test]
    fn distorted_repeater_bounds_include_the_boundary_effects_on_its_copies() {
        let doc = Document::new(400.0, 200.0);
        let source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let symbols = doc.symbol_boxes();
        for clipped in [false, true] {
            let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], Arc::new(boundary.clone()));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.clipped = clipped;
            grid.distorted = true;
            let effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true }];
            grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
            let expanded = Node::group(NodeId(4), spec.expand(Some(&doc)).into_iter().map(Arc::new).collect());
            let live = Node::new(NodeId(3), NodeKind::Repeat(spec));
            let expanded_bounds = cull_bounds(&symbols, &expanded).unwrap();
            assert!(expanded_bounds.x1 > 200.0, "the boundary's effect moves the copies: {expanded_bounds:?}");
            let culled = cull_bounds(&symbols, &live).unwrap();
            assert!(culled.contains_rect(expanded_bounds), "clipped {clipped}: {culled:?} holds the expanded art's {expanded_bounds:?}");
        }
    }

    #[test]
    fn distorted_repeater_draws_culls_and_expands_random_effects_alike() {
        let doc = Document::new(400.0, 200.0);
        let source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let boundary = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let symbols = doc.symbol_boxes();
        let effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 1000, "random": true}), visible: true }];
        for clipped in [false, true] {
            let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], Arc::new(boundary.clone()));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.clipped = clipped;
            grid.distorted = true;
            grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects: effects.clone() }));
            for id in 3..19 {
                let live = Node::new(NodeId(id), NodeKind::Repeat(spec.clone()));
                let drawn = crate::effects::expand_live_for_drawing(Some(&doc), &live)
                    .iter()
                    .fold(None, |acc, c| craft_geom::union_opt(acc, cull_bounds(&symbols, c)))
                    .unwrap();
                let expanded = cull_bounds(&symbols, &crate::effects::expanded_live_group(Some(&doc), &live)).unwrap();
                assert_eq!(drawn, expanded, "clipped {clipped}, id {id}: Expand keeps the drawn copies");
                let culled = cull_bounds(&symbols, &live).unwrap();
                assert!(culled.contains_rect(drawn), "clipped {clipped}, id {id}: {culled:?} holds the drawn art's {drawn:?}");
            }
        }
    }
}
