use super::brush_reach::{
    BrushWork, PLACEMENTS, brush_art_bounds, brush_art_bounds_before_raster, brush_art_bounds_each, images_around, keep_live_brush_art,
    made_brush_art_bounds_with, path_brush_bounds, stroke_outline,
};
use super::predicates::{
    as_layers_draw, draws_type_rows, has_fx, has_object_fx, has_own_effects, is_container, with_letters_room, without_own_effects,
};
use super::raster::doc_raster_ppi;
use super::renderer::MAX_PASS_SPLITS;
use super::row_images::{Rows, with_row_images};
use super::{
    Affine, AppearanceItem, Arc, BezPath, Document, Effect, FillRule, GeomContext, Node, NodeKind, PathEl, Rect, Renderer, Shape, SymbolBoxes,
    effects,
};
use crate::node_checks::{paints_past_clip, rasterizes_on_white};
use crate::view_items::ViewItems;
use std::collections::HashSet;
use vectorcraft_doc::ArtChange;
use vectorcraft_doc::contour_corners::painted_box;
use vectorcraft_doc::symbol_overrides::{
    SymbolOverride, art_to_measure, changed_parts, count_images_around, dynamic_art, reach_past_art, reach_past_scaled_art, scales_art_strokes,
};
use vectorcraft_effects::preview::clip_region_box;
use vectorcraft_effects::{glyphs_box, past_box};

/// Maximum external art placements expanded for one output measurement before conservative fallback.
const OUTPUT_PLACEMENTS: usize = 256;

#[derive(PartialEq, Eq, Hash)]
struct PlacedExtentKey {
    source: usize,
    // Selects the prepared resource prefix, including nested placed-file reads.
    placement: String,
    depth: usize,
    /// How often the images around the placed document draw it, and how many there are ([`images_around`]).
    images_around: (usize, usize),
    after_reshape: bool,
    brush: bool,
    letters: bool,
    // Whether the extent leaves brush art out ([`crate::brush_fx::without_brush_art`]).
    bare: bool,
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
    // An instance in symbol art scales its strokes and counts the images around it as the outer
    // instance that shows it does: its stroke scale, and the draws and the images it is in.
    shown_by: (u64, usize, usize),
    placed_depth: usize,
    placed_prefix: String,
    after_reshape: bool,
    brush: bool,
    letters: bool,
    // Whether the extent leaves brush art out ([`crate::brush_fx::without_brush_art`]).
    bare: bool,
}

struct SymbolExtent {
    source: Arc<Node>,
    bounds: Option<Rect>,
}

struct OutputWork {
    remaining: std::cell::Cell<usize>,
    /// How many copies the plain grids in placed files can still make to be measured.
    copies: std::cell::Cell<usize>,
    /// Measure the placements in the fallback for a placed file by the extents of their art, as when none remain.
    by_extent: std::cell::Cell<bool>,
    depth: std::cell::Cell<usize>,
    placed_prefix: std::cell::RefCell<String>,
    placed: std::cell::RefCell<std::collections::HashMap<PlacedExtentKey, PlacedExtent>>,
    symbols: std::cell::RefCell<std::collections::HashMap<SymbolExtentKey, SymbolExtent>>,
    /// Measure type by what its letters and their strokes paint ([`letters_bounds`]) instead of by
    /// its layout box with room for miters, and the brush art in live objects by what it paints
    /// ([`live_brush_bounds`]) instead of with the room culling leaves for it.
    letters: std::cell::Cell<bool>,
    /// Leave out the original shapes of Shaper groups, which paint nothing. Culling keeps them.
    without_originals: std::cell::Cell<bool>,
    /// How many inline graphics hold the art now measured ([`inline_image_bounds`]).
    inline_depth: std::cell::Cell<u32>,
    // Whether strokes are measured by the spikes and corners they draw, not by culling's room.
    drawn: bool,
}

impl OutputWork {
    fn new(remaining: usize) -> Self {
        Self {
            remaining: std::cell::Cell::new(remaining),
            copies: std::cell::Cell::new(vectorcraft_doc::live::max_generated()),
            by_extent: std::cell::Cell::new(false),
            depth: std::cell::Cell::new(0),
            placed_prefix: Default::default(),
            placed: Default::default(),
            symbols: Default::default(),
            letters: std::cell::Cell::new(false),
            without_originals: std::cell::Cell::new(false),
            inline_depth: std::cell::Cell::new(0),
            drawn: false,
        }
    }

    /// The work of a measurement that leaves the room culling does unless `drawn`
    /// ([`unspiked_bounds`]).
    fn measuring(drawn: bool) -> Self {
        Self { drawn, ..Self::new(OUTPUT_PLACEMENTS) }
    }

    /// Runs `measure` with type measured by its layout box and with room for the brush art in live
    /// objects.
    fn without_letters<T>(&self, measure: impl FnOnce() -> T) -> T {
        let letters = self.letters.replace(false);
        let out = measure();
        self.letters.set(letters);
        out
    }

    /// Whether a placement counts by the extent of its art instead of by its frame.
    fn counts_by_extent(&self) -> bool {
        self.by_extent.get() || self.remaining.get() == 0
    }

    /// How many of the first members of group `n` are left out as the original shapes of a Shaper group.
    fn originals_left_out(&self, n: &Node) -> usize {
        usize::from(self.without_originals.get() && n.extras().shaper.is_some())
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
    /// The objects [`drawn_type_reach_in`] has measured.
    static DRAWN_TYPE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn geometry_evaluations() -> usize {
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

/// `n`, a path, a compound path or an object that [`stages_art`] finds, whose own Rasterize effect is followed
/// by Transform effects that move or copy its image ([`effects::rasterize_stage`]), with those Transform effects
/// hidden, and the maps they place the image by, the lowest first ([`effects::stage_maps`]): the
/// image is made of that node's art on its own pixel grid, then drawn through each map. `None` for
/// any other object, when a path without those Transform effects is drawn through its art
/// ([`has_object_fx`]: Crop Marks, a 3D effect…), other than a [`effects::placed_image_group`] or art of
/// separate objects such as copies ([`effects::images_transform_art`]), for
/// the other objects that [`effects::art_stage_maps`] gives no places, and when the art before the
/// Transform effects is empty.
pub(crate) fn rasterize_stage(doc: &Document, n: &Node) -> Option<(Node, Vec<Affine>)> {
    let art = stages_art(n);
    if !art && !has_fx(n) {
        return None;
    }
    let at = effects::rasterize_stage(n)?;
    let stage = effects::staged(n, &at);
    if art {
        let maps = effects::art_stage_maps(Some(doc), &stage, n, &at)?;
        return Some((stage, maps));
    }
    if has_object_fx(&stage) && !effects::images_transform_art(&stage) && effects::placed_image_group(&stage).is_none() {
        return None;
    }
    let bp = node_bezpath(n)?;
    let ctx = GeomContext { doc: Some(doc), ..GeomContext::of(&stage) };
    let geometry = |fx: &[Effect]| {
        let (g, carry) = apply_carrying(fx, &bp, &ctx);
        (craft_geom::PathData::from_bezpath(&g), carry)
    };
    let maps = effects::stage_maps(n, &at, &geometry)?;
    Some((stage, maps))
}

/// Is `n` type, an image, a symbol instance, or a group, layer or live object with a Rasterize effect, whose
/// image ([`rasterize_stage`]) is made of its art ([`Renderer::fx_art`]) instead of a path
/// ([`effects::places_art_images`])?
pub(super) fn stages_art(n: &Node) -> bool {
    effects::places_art_images(n)
}

/// The outline of the art in the image of `stage` ([`rasterize_stage`]), that of the art drawn for
/// type, an image, a symbol instance or a path drawn as separate objects
/// ([`effects::images_transform_art`]), with its fill rule.
fn stage_outline(symbols: &SymbolBoxes, stage: &Node, rows: Rows) -> Option<Outline> {
    if stages_art(stage) || effects::images_transform_art(stage) {
        let art = Renderer::new().fx_art(symbols, &Arc::new(stage.clone()), false);
        return painted_outline(symbols, &art, effects::clip_outline_for_output, rows);
    }
    effects::clip_outline_for_output(stage).map(|outline| with_row_images(symbols, stage, outline, rows))
}

/// The outline, with its fill rule, that raster effects on `n`, a path, compound path, type, image or
/// symbol instance, clip to when a Rasterize effect drew it as an image: the box of an image on white, else the
/// outline of the art in the image, in every place the Transform effects after it put the image.
/// `None` when no Rasterize effect on white is listed and no Transform effect moves the image, so
/// that they clip to the art.
pub(super) fn image_outline(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    let (outline, maps) = image_places(symbols, n, rows)?;
    Some(effects::placed_outline(&outline, &maps))
}

/// An outline with its fill rule.
type Outline = (BezPath, FillRule);

/// The member of `group` ([`effects::placed_image_group`]) that places an image, when it is the only
/// one. The images and the paths of several fills and strokes are taken together
/// ([`images_together`]).
pub(super) fn one_image(group: &Node) -> Option<&Arc<Node>> {
    match &group.children()?[..] {
        [image] => Some(image),
        _ => None,
    }
}

/// The outline of what the raster effects of `group` ([`effects::placed_image_group`]) paint around:
/// [`image_outline`] of the image in it, or [`images_together`], also when its one member is art of
/// several objects that no image is placed of.
pub(super) fn group_outline(symbols: &SymbolBoxes, group: &Node, rows: Rows) -> Option<Outline> {
    one_image(group).and_then(|image| image_outline(symbols, image, rows)).or_else(|| images_together(symbols, group, rows))
}

/// The outline of the images and paths of several fills and strokes in `group` as one area:
/// [`image_outline`] of each image, and the outline of the art of the others, with the geometry effects
/// of the fill or stroke itself as well as the object's.
fn images_together(symbols: &SymbolBoxes, group: &Node, rows: Rows) -> Option<Outline> {
    // For a path alone, `art_outline` leaves out the effects on its fills and strokes.
    let art = |c: &Node| art_outline(symbols, &Node::group(c.id, vec![Arc::new(c.clone())]), rows);
    effects::members_outline(group, &|c| image_outline(symbols, c, rows).or_else(|| art(c)))
}

/// The box of an image rasterized on white after the Transform effects that ran.
fn white_image_box(symbols: &SymbolBoxes, n: &Node) -> Option<Outline> {
    if !n.appearance.effects.iter().any(|e| e.visible && e.id == effects::RASTERIZE) {
        return None;
    }
    let doc = symbols.document();
    // The copies in the image are measured with the raster effects they carry, and the effects from
    // their Transform effect on paint around all of them.
    if effects::images_copies(n) {
        let b = drawn_bounds(symbols, n).map(|b| with_letters_room(symbols, n, b));
        return effects::white_image_outline(effects::outer_effects(n), b, doc_raster_ppi(doc), n.id.0);
    }
    let ran = self::ran(doc, n);
    let b = drawn_bounds_ran(symbols, n, Some(&ran), None).map(|b| with_letters_room(symbols, n, b));
    effects::white_image_outline(&ran.appearance.effects, b, doc_raster_ppi(doc), n.id.0)
}

/// The box of the image on white that a Rasterize effect of `n` makes, in each place that Transform
/// effects after it put the image. `None` when none places it, and for an image that is not on white.
fn placed_white_box(symbols: &SymbolBoxes, n: &Node) -> Option<Outline> {
    if let Some(group) = effects::placed_image_group(n) {
        return white_image_box(symbols, &group).or_else(|| placed_white_box(symbols, one_image(&group)?));
    }
    let (stage, maps) = rasterize_stage(symbols.document(), n)?;
    let image = placed_white_box(symbols, &stage).or_else(|| white_image_box(symbols, &stage))?;
    Some(effects::placed_outline(&image, &maps))
}

/// The box of the image on white that the effects of `n` draw it as, in each place that Transform
/// effects put the image ([`placed_white_box`]). With Crop Marks it is that of the object inside the
/// marks. The image leaves out the view `items`, as its frame does. `None` for an object that is not
/// drawn as such an image, and with Vector Halftone.
pub(crate) fn white_box_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Outline> {
    measured_without(symbols, n, items, white_box)
}

/// [`white_box_without`], with the view items in `n` that this thread measures.
fn white_box(symbols: &SymbolBoxes, n: &Node) -> Option<Outline> {
    if let Some(art) = effects::crop_marks_art(Some(symbols.document()), n) {
        return white_box(symbols, art.children()?.first()?);
    }
    if effects::addons::halftone::has_halftone(n) {
        return None;
    }
    if let Some(placed) = placed_white_box(symbols, n) {
        return Some(placed);
    }
    let moved = effects::placed_image_group(n).is_some() || rasterize_stage(symbols.document(), n).is_some();
    if moved || !rasterizes_on_white(n) { None } else { drawn_image_outline(symbols, n, Rows::drawn(false)) }
}

/// The outline [`image_outline`] places and its places, those of the images around it included.
fn image_places(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<(Outline, Vec<Affine>)> {
    let doc = symbols.document();
    let white = |n: &Node| white_image_box(symbols, n).map(|outline| (outline, vec![Affine::IDENTITY]));
    if let Some(group) = effects::placed_image_group(n) {
        let together = || Some((images_together(symbols, &group, rows)?, vec![Affine::IDENTITY]));
        return white(&group).or_else(|| one_image(&group).and_then(|image| image_places(symbols, image, rows))).or_else(together);
    }
    if let Some((stage, maps)) = rasterize_stage(doc, n) {
        let (outline, inner) =
            image_places(symbols, &stage, rows).or_else(|| Some((stage_outline(symbols, &stage, rows)?, vec![Affine::IDENTITY])))?;
        return Some((outline, effects::nested_places(&maps, &inner)));
    }
    white(n)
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
/// own Transform effects and `n`'s ([`effects::item_effects_in`]). Those of type that is outlined only
/// for them ([`outlined_for_rows`]) do not follow the item's own Transform effects, which such type
/// does not draw.
pub(super) fn item_raster(n: &Node, item: &AppearanceItem) -> Vec<effects::RasterFx> {
    let own = item_effects(item);
    let own = if effects::has_geometry(own) && outlined_for_rows(n) { effects::painted_row_effects(own) } else { own.into() };
    effects::raster_effects_of(&effects::item_effects_in(&n.appearance.effects, &own, n.id.0), n.id.0)
}

/// Visual bounds including geometry effects, stroke outsets and shadows/glows (symbol instances
/// measured by their art from `symbols`).
pub(crate) fn visual_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    visual_bounds_in(symbols, n, false)
}

/// [`visual_bounds`], and with `drawn` the strokes measured by the spikes and corners they draw
/// ([`path_shape_bounds`]) instead of the farthest a miter could reach.
fn visual_bounds_in(symbols: &SymbolBoxes, n: &Node, drawn: bool) -> Option<Rect> {
    // Raster effects after the Transform effects that place a Rasterize image reach past what is
    // placed.
    if let Some(group) = effects::placed_image_group(n) {
        return cull_bounds_in(symbols, &group, true, false, false, &OutputWork::measuring(drawn));
    }
    if !effects::copies_carry_raster(n)
        && let Some(art) = painted_art(symbols, n)
    {
        return art.visual_bounds_with(symbols).map(|r| with_raster_reach(symbols, n, r));
    }
    // A Rasterize image moved or copied by the Transform effects after it reaches as far as the
    // maps take what the art before them reaches, the image included.
    if let Some((stage, maps)) = rasterize_stage(symbols.document(), n) {
        return staged_reach(&maps, visual_bounds_in(symbols, &stage, drawn)?);
    }
    // Copies that each carry the raster effects listed before their Transform effect reach as far
    // as each copy's raster effects paint, and the raster effects after it spread them all,
    // as do copies whose fills and strokes each carry their own raster effects.
    if (effects::copies_carry_raster(n) || effects::has_copied_row_raster(n))
        && let Some(art) = effects::reshape(Some(symbols.document()), n, None)
    {
        return cull_bounds_in(symbols, &art, true, false, false, &OutputWork::measuring(drawn));
    }
    let bp = node_bezpath(n)?;
    if drawn {
        let (g, carry) = effected_path_carrying(symbols.document(), n, &bp);
        let path = drawn_box(&g, n.appearance.painted_strokes().any(dotted));
        let b = craft_geom::union_opt(path, path_shape_bounds(symbols, n, &g, &carry))?;
        return Some(with_raster_reach(symbols, &ran(symbols.document(), n), b));
    }
    visual_path_bounds(symbols, n, &bp, None)
}

/// The box of what path or compound path `n` draws, whose object-level geometry effects make `g` of
/// it (their pass gave `carry`): `g` with the fills and strokes that have no geometry effect of
/// their own, and `g` as the geometry effects of each of the others reshape it, without raster
/// effects.
fn path_shape_bounds(symbols: &SymbolBoxes, n: &Node, g: &BezPath, carry: &effects::Carry) -> Option<Rect> {
    // The path as the fills and strokes without geometry effects of their own paint it (as every
    // fill and stroke would when none paints).
    let mut plain = n.appearance.clone();
    plain.items.retain(|i| !(paints(i) && effects::has_geometry(item_effects(i))));
    let on_path = !n.appearance.items.iter().any(paints) || plain.items.iter().any(paints);
    let dots = plain.painted_strokes().any(dotted);
    let mut r = on_path.then(|| drawn_box(g, dots)).flatten().map(|b| plain.stroked_bounds(b, || g.clone()));
    let ctx = GeomContext { doc: Some(symbols.document()), ..GeomContext::of(n) }.after(carry);
    for item in n.appearance.items.iter().filter(|i| paints(i) && effects::has_geometry(item_effects(i))) {
        let ig = apply(item_effects(item), g, &ctx.item(item));
        r = craft_geom::union_opt(r, reshaped_box(&ig, item));
    }
    r
}

/// The box of what `item`, a fill or stroke whose geometry effects made `path`, paints.
fn reshaped_box(path: &BezPath, item: &AppearanceItem) -> Option<Rect> {
    let drawn = drawn_box(path, item_dots(item))?;
    Some(match item {
        // The spikes and corners the stroke draws, not the farthest a miter could reach.
        AppearanceItem::Stroke(_) => {
            let one = vectorcraft_doc::Appearance { items: vec![item.clone()], ..Default::default() };
            one.stroked_bounds(drawn, || path.clone())
        }
        AppearanceItem::Fill(f) => f.paint.contour().map_or(drawn, |contour| painted_box(contour, drawn, || path.clone())),
    })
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
pub(super) fn ran<'a>(doc: &Document, n: &'a Node) -> std::borrow::Cow<'a, Node> {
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
pub(super) fn with_raster_reach(symbols: &SymbolBoxes, n: &Node, r: Rect) -> Rect {
    let r = n.appearance.items.iter().filter(|i| paints(i)).map(|i| spread(symbols, &item_raster(n, i), r)).fold(r, |acc, b| acc.union(b));
    let o = outset(symbols, &effects::raster_effects_of(&n.appearance.effects, n.id.0), r);
    r.inflate(o, o)
}

/// The art of `n` with each piece a live-effect plug-in returns and the paints of that piece
/// ([`effects::has_painted_effects`]); `None` for any other object.
pub(super) fn painted_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    effects::has_painted_effects(n).then(|| effects::reshape(Some(symbols.document()), n, None)).flatten()
}

/// Calls `f` on each object in `art`, the art that effects make of an object ([`effects::reshape`]),
/// that has a visible brushed stroke. The boolean tracks whether it and its groups have positive opacity.
pub(super) fn each_brushed_piece(art: &Node, paints: bool, f: &mut impl FnMut(&Node, bool)) {
    if !art.visible {
        return;
    }
    let paints = paints && art.opacity > 0.0;
    match &art.kind {
        NodeKind::Group { children, .. } => children.iter().for_each(|c| each_brushed_piece(c, paints, f)),
        _ if vectorcraft_brush::has_brush(art) => f(art, paints),
        _ => {}
    }
}

/// [`cull_bounds`] of path or compound path `n` whose live-effect plug-ins paint their pieces
/// ([`painted_art`]), with room for brush art past each piece's brushed strokes
/// ([`crate::brush_fx::pad`] of that piece, from the piece's own stroke widths) and the reach of
/// `n`'s raster effects past them. `None` when the renderer measures `n` otherwise: it has no such
/// pieces, or has Crop Marks around its whole art, Vector Halftone or a 3D effect. Copies that each
/// carry the raster effects of `n` are measured with their own ([`copies_bounds_past`]).
pub(crate) fn painted_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Option<Rect>> {
    painted_bounds_past(symbols, n, crate::brush_fx::pad)
}

/// [`painted_cull_bounds`] with the room `pad` gives past each piece.
fn painted_bounds_past(symbols: &SymbolBoxes, n: &Node, pad: fn(&SymbolBoxes, &Node) -> f64) -> Option<Option<Rect>> {
    if !effects::has_painted_effects(n)
        || effects::has_outer_crop_marks(n)
        || effects::has_vector_bevel(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
    {
        return None;
    }
    let art = painted_art(symbols, n)?;
    if effects::copies_carry_raster(n) {
        return Some(copies_bounds_past(symbols, &art, pad));
    }
    let mut b = art.visual_bounds_with(symbols);
    each_brushed_piece(&art, true, &mut |p, _| {
        let pad = pad(symbols, p);
        b = craft_geom::union_opt(b, p.visual_bounds_with(symbols).map(|r| r.inflate(pad, pad)));
    });
    Some(b.map(|b| with_raster_reach(symbols, n, b)))
}

/// The bounds of `art`, an object in the art of an object whose copies each carry raster effects
/// ([`effects::copies_carry_raster`]): each group and piece with the reach of its own raster effects, and
/// each piece with the room `pad` gives past its brushed strokes.
fn copies_bounds_past(symbols: &SymbolBoxes, art: &Node, pad: fn(&SymbolBoxes, &Node) -> f64) -> Option<Rect> {
    if let NodeKind::Group { children, .. } = &art.kind {
        let shown = children.iter().filter(|c| c.visible);
        let b = shown.fold(None, |b, c| craft_geom::union_opt(b, copies_bounds_past(symbols, c, pad)))?;
        return Some(with_own_raster_reach(symbols, art, b));
    }
    let b = art.visual_bounds_with(symbols)?;
    let room = if art.opacity > 0.0 && vectorcraft_brush::has_brush(art) { pad(symbols, art) } else { 0.0 };
    Some(with_raster_reach(symbols, art, b.inflate(room, room)))
}

/// The widest stroke of the pieces with a visible brushed stroke that live-effect plug-ins paint
/// ([`painted_art`]) for the paths in the art of the symbol named `symbol`, and in the art of the
/// symbols the instances in it show, with the room their brushes take
/// ([`vectorcraft_brush::room`]), each symbol measured once for `symbols`
/// ([`SymbolBoxes::kept`]). `None` when no such piece has one; symbols whose art has no
/// visible effect ([`SymbolBoxes::has_effects`]) are not looked at.
pub(crate) fn painted_brush(symbols: &SymbolBoxes, symbol: &str) -> Option<(f64, vectorcraft_brush::Room)> {
    let measured = symbols.kept("painted brush", symbol, || {
        if !symbols.has_effects(symbol) {
            return None;
        }
        let mut most: Option<(f64, vectorcraft_brush::Room)> = None;
        let mut add = |width: f64, room: vectorcraft_brush::Room| {
            let (w, r) = most.unwrap_or_default();
            most = Some((w.max(width), r.max(room)));
        };
        symbols.measure_art(symbol, |art| {
            // The groups and live objects in the art can reshape the pieces in them.
            let around = vectorcraft_doc::brush_room::Reshaping::within(art);
            art.walk(&mut |n| {
                if let Some((w, room)) = instance_painted_brush(symbols, n) {
                    add(w, room.inside(around));
                }
                if let Some(pieces) = painted_art(symbols, n) {
                    each_brushed_piece(&pieces, true, &mut |p, _| {
                        let widths =
                            p.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.brush_weight()) } else { None });
                        add(widths.fold(0.0, f64::max), vectorcraft_brush::room(symbols, p).inside(around));
                    });
                }
            })
        });
        most
    });
    *measured
}

/// [`painted_brush`] of the art symbol instance `n` shows, at the size it draws those pieces'
/// strokes and paths; `None` for any other object.
pub(crate) fn instance_painted_brush(symbols: &SymbolBoxes, n: &Node) -> Option<(f64, vectorcraft_brush::Room)> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let (width, room) = painted_brush(symbols, symbol)?;
    Some((width * n.art_stroke_scale(), room.placed_by(symbols, n, symbol, *xf)))
}

/// How far out the corners the brushed strokes of the pieces [`painted_brush`] looks at turn at
/// can send brush art ([`vectorcraft_doc::brush_room::tip`]), as the instances in the art place
/// them. 1 without any; measured once for `symbols` too.
pub(crate) fn painted_brush_tip(symbols: &SymbolBoxes, symbol: &str) -> f64 {
    use vectorcraft_doc::brush_room;
    let tip = symbols.measured_width("painted brush tip", symbol, || {
        if !symbols.has_effects(symbol) {
            return None;
        }
        let mut tip: f64 = 1.0;
        symbols.measure_art(symbol, |art| {
            art.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
                    && painted_brush(symbols, symbol).is_some()
                {
                    tip = tip.max(symbols.placed_brush_tip(n, symbol, painted_brush_tip(symbols, symbol), *xf));
                }
                if let Some(pieces) = painted_art(symbols, n) {
                    each_brushed_piece(&pieces, true, &mut |p, _| tip = tip.max(brush_room::tip(p)));
                }
            });
            // The groups and live objects in the art can reshape the pieces in them.
            if painted_brush(symbols, symbol).is_some() {
                tip = brush_room::Reshaping::within(art).tip(tip);
            }
        });
        Some(tip)
    });
    tip.unwrap_or(1.0)
}

/// Does `item` paint (as [`Renderer::paint_items`] draws it)?
pub(super) fn paints(item: &AppearanceItem) -> bool {
    item.visible() && !item.paint().is_none()
}

/// The bounds of what `n` draws, its own and its members' geometry effects applied and the raster
/// effects of its members and of its fills and strokes included (each fill's and stroke's
/// spreading what it paints, [`item_bounds`]), with strokes measured as
/// [`Node::visual_bounds_with`] measures them and type that can draw past its box by its outlines
/// ([`plain_shape_bounds`]), without the reach of `n`'s own raster effects
/// (symbol instances measured by their art from `symbols`): what Rasterize makes its image over.
/// The marks that the copies of `n` carry count.
pub(crate) fn drawn_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if let Some(art) = marked_path_art(symbols, n) {
        return drawn_bounds(symbols, &art);
    }
    drawn_bounds_ran(symbols, n, None, None)
}

/// The art of `n`, a path or compound path whose copies carry crop marks, carry raster effects around the
/// pieces that a live-effect plug-in paints ([`effects::has_painted_effects`]), or carry raster effects
/// into the image of a later Rasterize effect ([`effects::images_copies`]) that no Transform effect moves:
/// a group of the copies and their marks with the effects around all of them. `None` for any other
/// object: the art that other objects are measured by has their copies' marks in it. An object with
/// crop marks around its whole art is drawn and measured as [`effects::crop_marks_art`], and the object
/// in that art has only the marks that its copies carry.
fn marked_path_art(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let marked = path && effects::has_crop_marks(n) && !effects::has_outer_crop_marks(n);
    let imaged = || path && effects::images_copies(n) && effects::rasterize_stage(n).is_none() && effects::placed_image_group(n).is_none();
    let painted = || effects::has_painted_effects(n) && !effects::has_outer_crop_marks(n) && effects::copies_carry_raster(n);
    (marked || painted() || imaged()).then(|| effects::reshape(Some(symbols.document()), n, None)).flatten()
}

/// [`drawn_bounds`] of `n` without the view `items` in it, which the frame that draws it leaves out.
/// `None` also when `n` draws nothing else.
pub(crate) fn drawn_bounds_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Rect> {
    measured_without(symbols, n, items, drawn_bounds)
}

/// [`painted_reach`] of `n` without the view `items` in it, `None` also when `n` draws nothing else.
pub(crate) fn painted_reach_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Rect> {
    measured_without(symbols, n, items, painted_reach)
}

/// [`brush_art_bounds`] of `n` without the view `items` in it.
pub(crate) fn brush_art_bounds_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Rect> {
    measured_without(symbols, n, items, brush_art_bounds)
}

/// Test brush art independently for each visible member of a plain group. No other artwork is measured.
pub(crate) fn brush_art_meets_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems, meets_area: impl Fn(Rect) -> bool) -> bool {
    fn meets(measure: &dyn Fn(&Node) -> Option<Rect>, n: &Node, meets_area: &impl Fn(Rect) -> bool) -> bool {
        if !n.visible || n.opacity <= 0.0 || n.is_guide() || n.is_template() {
            return false;
        }
        if let Some(mut members) = plain_paint_members(n) {
            return members.any(|member| meets(measure, member, meets_area));
        }
        measure(n).is_some_and(meets_area)
    }
    measured_without(symbols, n, items, |symbols, n| brush_art_bounds_each(symbols, |measure| meets(measure, n, &meets_area)))
}

/// [`brush_art_bounds_before_raster`] of `n` without the view `items` in it.
pub(super) fn brush_art_bounds_before_raster_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Rect> {
    measured_without(symbols, n, items, brush_art_bounds_before_raster)
}

/// [`paints_in`] of `n` without the view `items` in it.
pub(crate) fn paints_in_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems, area: Rect) -> bool {
    measured_without(symbols, n, items, |symbols, n| sharing_live_brushes(|| paints_in(symbols, n, area)))
}

/// Does the box of `n`, or of an object in it, meet `area`? A group or layer that neither clips nor has
/// an appearance or a Pathfinder effect of its own counts by its visible members, so the gaps between
/// them do not count, nor does the source art of a Shaper group. Any other object counts by its box
/// ([`painted_reach`]), by the one that holds the letters of its type and the art past its measure
/// ([`unspiked_bounds`]), and by that of its brush art ([`brush_art_bounds`]). The first two leave no
/// room for brush art where all of it in a live object is made ([`made_live_brush_art`]).
fn paints_in(symbols: &SymbolBoxes, n: &Node, area: Rect) -> bool {
    let meets = |b: Rect| {
        let on = b.intersect(area);
        on.width() > 0.0 && on.height() > 0.0
    };
    if ViewItems::leave_out(n) {
        return false;
    }
    if let Some(mut members) = plain_paint_members(n) {
        return members.any(|c| paints_in(symbols, c, area));
    }
    let boxes_meet =
        |symbols: &SymbolBoxes| painted_reach(symbols, n).is_some_and(meets) || unspiked_bounds(symbols, &without_undrawn(n)).is_some_and(meets);
    if let Some(art) = made_live_brush_art(symbols, n) {
        let own = boxes_beside_brush_art(symbols, n);
        return art.is_some_and(meets) || crate::brush_fx::without_brush_art(|| boxes_meet(&own));
    }
    boxes_meet(symbols) || brush_art_bounds(symbols, n).is_some_and(meets)
}

/// Visible members of a group or layer that paints without joining or changing their artwork.
fn plain_paint_members(n: &Node) -> Option<impl Iterator<Item = &Node>> {
    let children = match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !clips_art(n) && !has_object_fx(n) && !effects::has_pathfinder(n) => {
            children
        }
        _ => return None,
    };
    let source = usize::from(n.extras().shaper.is_some());
    Some(children.iter().skip(source).filter(|c| c.visible).map(Arc::as_ref))
}

/// `n` without what a group or layer in it does not draw: its hidden members, other than a clipping
/// path, and the source art of a Shaper group.
fn without_undrawn(n: &Node) -> std::borrow::Cow<'_, Node> {
    if !is_container(n) {
        return std::borrow::Cow::Borrowed(n);
    }
    let mut drawn = n.clone();
    let (clip, source) = (n.clipping_path_index(), usize::from(n.extras().shaper.is_some()));
    if source > 0 {
        drawn.extras_mut().shaper = None;
    }
    if let Some(children) = drawn.children_mut() {
        let members = std::mem::take(children).into_iter().enumerate().skip(source);
        *children = members.filter(|(i, c)| c.visible || clip == Some(*i)).map(|(_, c)| Arc::new(without_undrawn(&c).into_owned())).collect();
    }
    std::borrow::Cow::Owned(drawn)
}

/// What `f` returns, given the measure of the box that an object paints: [`export_cull_bounds`] with every
/// stroke measured by the spikes and corners it draws, as [`unspiked_bounds`] does. Objects measured one by
/// one share its limits, as the members of one group do.
pub(super) fn tight_bounds_each<R>(symbols: &SymbolBoxes, f: impl FnOnce(&dyn Fn(&Node) -> Option<Rect>) -> R) -> R {
    let work = OutputWork::measuring(true);
    work.letters.set(true);
    sharing_live_brushes(|| f(&|n| output_bounds(symbols, n, &work)))
}

/// [`three_d_art_bounds`] of `art` without the view `items` in it.
pub(crate) fn three_d_art_bounds_without(symbols: &SymbolBoxes, art: &Node, items: ViewItems) -> Option<Rect> {
    measured_without(symbols, art, items, three_d_art_bounds)
}

/// `n` measured with `measure`, without the view `items` that it holds.
fn measured_without<R>(symbols: &SymbolBoxes, n: &Node, items: ViewItems, measure: impl FnOnce(&SymbolBoxes, &Node) -> R) -> R {
    if !holds_view_items(symbols, n, items) {
        return measure(symbols, n);
    }
    let _measuring = items.measure_without();
    // `symbols` keeps the reaches of symbol art with its guides and template layers.
    measure(&symbols.document().symbol_boxes(), n)
}

/// Is `n`, or does it or the symbol art in it hold, one of the view `items`?
pub(crate) fn holds_view_items(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> bool {
    items.templates && node_holds(symbols, "template layer", n, Node::is_template) || items.guides && node_holds(symbols, "guide", n, Node::is_guide)
}

/// [`drawn_bounds`], with `ran`, [`ran`] of `n`, when the caller has it. `piece` is `Some` for a
/// piece of a live object or of symbol art ([`piece_bounds`]): type in it is measured by its
/// letters as well ([`own_drawn_box`]), and in an envelope the type in the art of its symbol
/// instances as outlines ([`TypeArt::Bent`]). An object that draws the dots of a Vector Halftone is
/// measured by the art they are made from ([`halftoned_bounds`]), and by the blank paper that inverted
/// dots fill ([`inverted_dots`]).
fn drawn_bounds_ran(symbols: &SymbolBoxes, n: &Node, ran: Option<&Node>, piece: Option<TypeArt>) -> Option<Rect> {
    match inverted_dots(symbols, n, false) {
        Some(InvertedDots::Everywhere(area)) => Some(area),
        Some(InvertedDots::InOutline(area)) => craft_geom::union_opt(drawn_art_bounds(symbols, n, ran, piece), Some(area)),
        None => drawn_art_bounds(symbols, n, ran, piece),
    }
}

/// [`drawn_bounds_ran`] without the paper that inverted dots fill.
fn drawn_art_bounds(symbols: &SymbolBoxes, n: &Node, ran: Option<&Node>, piece: Option<TypeArt>) -> Option<Rect> {
    if let Some(b) = halftoned_bounds(symbols, n, piece) {
        return b;
    }
    // A 3D effect's art holds its fills' and strokes' raster effects, measured with it.
    if let Some(b) = three_d_bounds(symbols, n) {
        return b.bounds;
    }
    let b = art_bounds(symbols, n, piece)?;
    // A group's or layer's own fills and strokes are measured as art, with their effects, and so are
    // those of type whose effects make its outlines.
    if is_container(n) || matches!(n.kind, NodeKind::Text(_)) && outlines_type(n) {
        return Some(b);
    }
    // A stroke of no weight gives its effects nothing to spread, unless they create pixels themselves.
    let mut items =
        n.appearance.items.iter().enumerate().filter(|(_, i)| effects::draws(i) && !effects::raster_effects(item_effects(i)).is_empty()).peekable();
    if items.peek().is_none() {
        return Some(b);
    }
    if let Some(rows) = type_rows_bounds(symbols, n, b) {
        return craft_geom::union_opt(Some(b), rows);
    }
    let own;
    let ran = match ran {
        Some(r) => r,
        None => {
            own = self::ran(symbols.document(), n);
            &*own
        }
    };
    // The art of an image holds the raster effects of its fills and strokes, which spread from the art
    // without them.
    let image = matches!(n.kind, NodeKind::Image(_));
    Some(
        items
            .map(|(j, i)| {
                let r = ran.appearance.items.get(j).unwrap_or(i);
                let alone = || image.then(|| art_bounds(symbols, &with_plain_item_alone(n, i), piece)).flatten();
                spread(symbols, &item_raster(ran, r), item_bounds(symbols.document(), n, i).or_else(alone).unwrap_or(b))
            })
            .fold(b, |acc, r| acc.union(r)),
    )
}

/// `n` with only `item` of its fills and strokes, without that item's raster effects.
fn with_plain_item_alone(n: &Node, item: &AppearanceItem) -> Node {
    let mut item = item.clone();
    item.effects_mut().retain(|e| !effects::is_raster(&e.id));
    let mut alone = n.clone();
    alone.appearance.items = vec![item];
    alone.appearance.contents_index = None;
    alone
}

/// The box of what the own fills and strokes of type `n` that have raster effects paint with those
/// effects, which start from the letters and bars that each one paints ([`effects::TypeRows`]). `art` is
/// the box of the type's art. `Some(None)` when nothing in the type draws. `None` for any other object.
fn type_rows_bounds(symbols: &SymbolBoxes, n: &Node, art: Rect) -> Option<Option<Rect>> {
    let rows = effects::TypeRows::of(symbols, n)?;
    let painted = n.appearance.items.iter().filter(|i| effects::draws(i)).filter_map(|item| {
        let raster = item_raster(n, item);
        if raster.is_empty() {
            return None;
        }
        Some(spread(symbols, &raster, rows.painted(item, art)?))
    });
    Some(painted.reduce(|a, b| a.union(b)))
}

/// The area in which an inverted Vector Halftone of an object fills blank paper with dots
/// ([`inverted_dots`]).
enum InvertedDots {
    /// All of the area the art is sampled over, which holds all the art drawn.
    Everywhere(Rect),
    /// The outline of the art, which Clip to Art keeps the dots in.
    InOutline(Rect),
}

/// Where the inverted Vector Halftone of `n`, which holds a guide or a template layer, puts its dots.
/// They are made without those items, over an area that counts them
/// ([`crate::addons::halftone::source_bounds`]), and an outline they are clipped to holds the template
/// layers ([`crate::addons::halftone::inverted_paper`]). The raster effects of `n` itself, which are in
/// that area, are left out of the box unless `own_reach`. The box does not hold the reach past the area
/// of dots that are not clipped, which [`painted_reach`] adds. `None` for any other object, in outline,
/// and when the halftone makes no dots or its area would take too many cells, so that `n` draws without
/// it.
fn inverted_dots(symbols: &SymbolBoxes, n: &Node, own_reach: bool) -> Option<InvertedDots> {
    use crate::addons::halftone::{InvertedPaper, inverted_paper, source_bounds};
    let halftone = effects::addons::halftone::Halftone::of(n).filter(|h| h.invert)?;
    if draws_in_outline() || !holds_view_items(symbols, n, ViewItems::EXPORT) {
        return None;
    }
    let doc = symbols.document();
    let mut object = effects::addons::halftone::split(n).0;
    let area = source_bounds(doc, &object)?;
    halftone.plan(area)?;
    let paper = effects::stroke::without_lobe_fallback(|| inverted_paper(doc, object.clone(), &halftone))?;
    if let InvertedPaper::Clipped(outline) = paper {
        return Some(InvertedDots::InOutline(outline));
    }
    let raster = |e: &Effect| !effects::raster_effects(std::slice::from_ref(e)).is_empty();
    if own_reach || !object.appearance.effects.iter().any(raster) {
        return Some(InvertedDots::Everywhere(area));
    }
    object.appearance.effects.retain(|e| !raster(e));
    source_bounds(doc, &object).map(InvertedDots::Everywhere)
}

/// [`drawn_art_bounds`] of `n` as an export draws it, when `n` has a Vector Halftone that makes dots and
/// holds a layer whose Preview is off, in a frame that shows such a layer in outline, or holds a guide
/// or a template layer: the dots are made from the art an export draws
/// ([`crate::addons::halftone::source_bounds`]), without guides and template layers. `Some(None)` when
/// that leaves nothing to make dots from. `None` for any other object, and when the halftone would take
/// too many cells, so that `n` draws without it.
fn halftoned_bounds(symbols: &SymbolBoxes, n: &Node, piece: Option<TypeArt>) -> Option<Option<Rect>> {
    measured_as_dots(symbols, n, |symbols| drawn_art_bounds(symbols, n, None, piece))
}

/// What `measure` returns for `n` as an export draws it, when [`halftoned_bounds`] measures `n` that way.
fn measured_as_dots(symbols: &SymbolBoxes, n: &Node, measure: impl FnOnce(&SymbolBoxes) -> Option<Rect>) -> Option<Option<Rect>> {
    use crate::placed_document::LayerMode;
    let mode = LayerMode::now().filter(|m| !m.outline)?;
    if !effects::addons::halftone::has_halftone(n) {
        return None;
    }
    let outlined = || mode.options && holds_outlined_layer(symbols, n);
    let undrawn = || ViewItems::now() != Some(ViewItems::EXPORT) && holds_view_items(symbols, n, ViewItems::EXPORT);
    if !outlined() && !undrawn() {
        return None;
    }
    let doc = symbols.document();
    let halftone = effects::addons::halftone::Halftone::of(n)?;
    halftone.plan(crate::addons::halftone::source_bounds(doc, &effects::addons::halftone::split(n).0)?)?;
    let _export = LayerMode::EXPORT.enter();
    let _items = ViewItems::EXPORT.measure_without();
    // `symbols` keeps the reaches of symbol art as the screen draws it.
    Some(measure(&doc.symbol_boxes()))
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
        return reshaped_box(&ig, item);
    }
    painted_item_box(&g, item)
}

/// The box of what `item`, a fill or a stroke without brush art, paints along `path`, a stroke
/// measured by the spikes and corners it draws. `None` for a path with no elements.
pub(super) fn painted_item_box(path: &BezPath, item: &AppearanceItem) -> Option<Rect> {
    let one = vectorcraft_doc::Appearance { items: vec![item.clone()], ..Default::default() };
    drawn_box(path, item_dots(item)).map(|b| one.stroked_bounds(b, || path.clone()))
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
pub(super) fn spread(symbols: &SymbolBoxes, fx: &[effects::RasterFx], b: Rect) -> Rect {
    let ppi = doc_raster_ppi(symbols.document());
    fx.iter().fold(b, |r, e| e.at_document_ppi(ppi).spread(r, 72.0 / ppi))
}

/// [`drawn_bounds`] before the raster effects of `n`'s fills and strokes: its art, and the art of
/// its brushed strokes along the path its geometry effects make (a symbol's brushed art as far as
/// [`crate::brush_fx::edge_pad`] reaches). A path whose live-effect plug-ins paint their pieces is
/// measured by those pieces, each with the art its brushed strokes draw along it. A live object on
/// screen also takes in the art that the layers in it draw past a clip ([`live_art_past_clips`]).
/// `piece` is as in [`drawn_bounds_ran`].
fn art_bounds(symbols: &SymbolBoxes, n: &Node, piece: Option<TypeArt>) -> Option<Rect> {
    if let Some(art) = painted_art(symbols, n) {
        let mut b = art.visual_bounds_with(symbols);
        each_brushed_piece(&art, true, &mut |p, _| {
            b = craft_geom::union_opt(b, crate::brush_fx::art_bounds(symbols, p));
        });
        return b;
    }
    let type_art = piece.unwrap_or(TypeArt::Live).within(n);
    let shown = |c: &Node| {
        let b = piece_bounds(symbols, &piece_as_drawn(n, c), type_art);
        if draws_clips_whole(symbols, c) { craft_geom::union_opt(b, painted_reach(symbols, c)) } else { b }
    };
    if let Some(b) = pieces_without_view_items(symbols, n, &shown) {
        return b;
    }
    let b = shape_bounds(symbols, n, piece);
    // The object that places a piece measures the clips in it.
    let b = if piece.is_none() { craft_geom::union_opt(b, live_art_past_clips(symbols, n)) } else { b };
    let brushed = if !crate::brush_fx::measures_brush_art(n) {
        None
    } else if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        path_brush_bounds(symbols, n)
    } else {
        crate::brush_fx::art_bounds(symbols, n)
    };
    let b = craft_geom::union_opt(b, brushed)?;
    let pad = if matches!(n.kind, NodeKind::SymbolInstance { .. }) { crate::brush_fx::edge_pad(symbols, n) } else { 0.0 };
    Some(b.inflate(pad, pad))
}

/// The box of the pieces that live object or symbol instance `n` draws, as its geometry effects reshape
/// them, when it holds a view item that the measurement on this thread leaves out
/// ([`ViewItems::measure_without`]): its own box holds that item too. `measure` measures each piece.
/// `None` when `n` is any other object, when a clip bounds its pieces, and when the measurement has no
/// room left for them ([`ViewItems::charge`]).
fn pieces_without_view_items(symbols: &SymbolBoxes, n: &Node, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Option<Rect>> {
    let items = ViewItems::now()?;
    let doc = symbols.document();
    let united = |pieces: &mut dyn Iterator<Item = &Node>| pieces.filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, measure(c)));
    // The pieces of `n` as its geometry effects reshape it, `Err` when it has none.
    let reshaped = |symbol_art: Option<&Node>| -> Result<Option<Option<Rect>>, ()> {
        let art = effects::reshape(Some(doc), n, symbol_art).ok_or(())?;
        if art.clips() && !draws_in_outline() || !ViewItems::charge(art.count() as u64) {
            return Ok(None);
        }
        Ok(Some(united(&mut art.children().into_iter().flatten().map(|c| &**c))))
    };
    match &n.kind {
        // The symbol art is measured inside `measure_art`, which stops at a symbol that holds itself.
        NodeKind::SymbolInstance { symbol, xf } if holds_view_items(symbols, n, items) => effects::measuring_effects(|| {
            symbols.measure_art(symbol, |source| {
                if !ViewItems::charge(source.count() as u64) {
                    return None;
                }
                let art = dynamic_art(source, n);
                reshaped(Some(&art)).unwrap_or_else(|()| {
                    let placed = doc.place_symbol_art(symbol, &art, *xf)?;
                    Some(united(&mut std::iter::once(&placed)))
                })
            })?
        }),
        NodeKind::SymbolInstance { .. } => None,
        _ if vectorcraft_doc::live::is_live(n) && holds_view_items(symbols, n, items) => effects::measuring_effects(|| {
            if is_clipped_repeater(n) && !draws_in_outline() || !ViewItems::charge(n.count() as u64) {
                return None;
            }
            reshaped(None).unwrap_or_else(|()| {
                let pieces = effects::expand_live(Some(doc), n);
                let count: u64 = pieces.iter().map(|c| c.count() as u64).sum();
                ViewItems::charge(count).then(|| united(&mut pieces.iter()))
            })
        }),
        _ => None,
    }
}

/// The box of the pieces that live object `n` draws, as its geometry effects reshape them, when a clip
/// in it draws in outline ([`draws_clips_whole`]) and its members show past it. Each piece is measured
/// by its [`painted_reach`]. `None` for any other object, and outside a frame, as for an export.
fn live_art_past_clips(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !vectorcraft_doc::live::is_live(n) || !draws_clips_whole(symbols, n) {
        return None;
    }
    let reshaped = effects::measuring_effects(|| effects::reshape(Some(symbols.document()), n, None));
    let Some(art) = reshaped else { return whole_clip_bounds(symbols, n, &|c| painted_reach(symbols, c)) };
    // A clipped Repeater still clips its copies in Preview.
    if art.clips() && !draws_in_outline() {
        return None;
    }
    art.children().into_iter().flatten().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, painted_reach(symbols, c)))
}

/// The box of what layer `n` draws in a frame that shows it in outline because its Preview is off
/// ([`crate::placed_document::LayerMode::inside`]), and `None` for any other object, outside a frame and
/// in a frame that is all in outline.
fn outlined_layer_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Option<Rect>> {
    let mode = crate::placed_document::LayerMode::now()?.inside(n).filter(|m| m.outline)?;
    let _outline = mode.enter();
    Some(outline_bounds(symbols, n))
}

/// The box of what `n` draws in outline, the mode on this thread: the visible members of groups and
/// layers whole, past any clip, without the effects that outline leaves out. A template layer in it
/// stays in Preview and is measured by its [`painted_reach`].
fn outline_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if ViewItems::leave_out(n) {
        return None;
    }
    let _preview = crate::placed_document::enter_layer(n);
    if !draws_in_outline() {
        return painted_reach(symbols, n);
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            children.iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, outline_bounds(symbols, c)))
        }
        _ => {
            let plain = super::predicates::plain_in_outline(n);
            pieces_without_view_items(symbols, plain.as_ref().unwrap_or(n), &|c| outline_bounds(symbols, c))
                .unwrap_or_else(|| unspiked_bounds(symbols, n))
        }
    }
}

/// [`art_bounds`] without brush art. The art made of symbol instances keeps to one limit, as in
/// [`object_cull_bounds`].
fn shape_bounds(symbols: &SymbolBoxes, n: &Node, piece: Option<TypeArt>) -> Option<Rect> {
    let _shared = effects::SharedSymbolArt::enter();
    let inner = piece.map(|t| t.within(n));
    // The visible members of `g` (a Shaper group's first member is its source art, which paints
    // nothing).
    let union = |g: &Node, painted_results: bool| {
        let members = g.children()?.get(usize::from(g.extras().shaper.is_some())..).unwrap_or_default();
        members
            .iter()
            .filter(|c| c.visible && (!painted_results || crate::bounds::result_piece_paints(c)))
            .fold(None, |acc, c| craft_geom::union_opt(acc, painted_reach_in(symbols, c, inner)))
    };
    match &n.kind {
        _ if effects::has_container_appearance(n) => {
            let mut art = effects::measuring_three_d_members(|| effects::drawn_container(Some(symbols.document()), n));
            if let Some(art) = art.as_mut() {
                crate::bounds::retain_painted_results(symbols.document(), n, art);
            }
            let art = art.as_ref().unwrap_or(n);
            // Nested evaluated results were filtered by source ID. Only an operation on this
            // container makes all its immediate evaluated members result pieces, except where
            // paint-generating effects still need their source geometry.
            if art.clips() {
                let past = letters_past(symbols, n, piece);
                let shown = clipped_visual_bounds(symbols, art).map(|b| b.inflate(past, past));
                let letters = if piece.is_none() { letters_box(symbols, art) } else { None };
                craft_geom::union_opt(craft_geom::union_opt(shown, letters), clip_paint_reach(symbols, art))
            } else {
                union(art, effects::has_pathfinder(n) && !crate::bounds::needs_result_source(art))
            }
        }
        NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => {
            // A group with a Pathfinder effect also takes in the effect's result, which can draw past
            // its members (see [`cull_bounds_in`]). When the effect cuts its members, and in a compound
            // shape, the effects on the fills and strokes of its type paint only on the pieces of the
            // result that keep them. The result draws no outlines of the layers in the members it
            // replaces, whose Preview is off.
            if effects::has_pathfinder(n)
                && let Some(items) = crate::bounds::container_result_members(symbols.document(), n)
            {
                let takes_area = outlines_type(n) || n.is_compound_shape();
                let type_art = if takes_area { TypeArt::Area } else { inner.unwrap_or(TypeArt::Live) };
                let kept: std::collections::HashSet<*const Node> = items.iter().map(Arc::as_ptr).collect();
                let mut sources = n.clone();
                for c in sources.children_mut().into_iter().flatten() {
                    let mut plain = without_type_rows(c, type_art).into_owned();
                    if !kept.contains(&Arc::as_ptr(c)) {
                        turn_preview_on(&mut plain);
                    }
                    *c = Arc::new(plain);
                }
                let members = union(&sources, false);
                crate::bounds::container_result_pieces(n, &items).filter(|c| crate::bounds::result_piece_paints(c)).fold(members, |acc, c| {
                    craft_geom::union_opt(acc, painted_reach(symbols, &crate::bounds::painted_result_art(symbols.document(), c)))
                })
            } else {
                union(n, false)
            }
        }
        // A clipping layer whose Pathfinder effect replaces its members: the region its clip shows, and the result's
        // objects that paint past it (see [`cull_bounds_in`]).
        NodeKind::Layer { clip: true, .. } if effects::has_pathfinder(n) => {
            let shown = plain_shape_bounds(symbols, n, piece);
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
            path_shape_bounds(symbols, n, &g, &carry)
        }
        // As [`cull_bounds_in`] measures them, without the object's own raster effects: the
        // reshaped art (type's outlines, and an image and the paths of its own fills and strokes,
        // measured one by one with the effects of those fills and strokes), grown by how far the
        // effects in a symbol's art and a live object's content paint past it. The copies of a live
        // object or a symbol instance that carry its raster effects are measured one by one with all
        // the effects in them, so they are not grown.
        _ if has_object_fx(n) => {
            let symbol = match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => symbols.symbol(symbol).map(|s| dynamic_art(&s.art, n)),
                _ => None,
            };
            let reshape = || effects::measuring_three_d_members(|| effects::reshape(Some(symbols.document()), n, symbol.as_ref()));
            // [`drawn_art_bounds`] adds the effects on the fills and strokes of type that only they outline.
            let reshaped = if outlined_for_rows(n) { None } else { reshape() };
            let separate = vectorcraft_doc::live::is_live(n) || matches!(n.kind, NodeKind::SymbolInstance { .. });
            let copied = separate && effects::copies_carry_raster(n);
            let art = match &reshaped {
                Some(r) if has_instance_row_effects(n) && !copied => instance_piece_bounds(symbols, r, true),
                Some(r) if matches!(n.kind, NodeKind::Text(_)) || (matches!(n.kind, NodeKind::Image(_)) && !r.clips()) || copied => {
                    r.children().into_iter().flatten().fold(None, |acc, c| craft_geom::union_opt(acc, painted_reach(symbols, c)))
                }
                Some(r) => r.visual_bounds_with(symbols),
                None => None,
            };
            let whole = copied && art.is_some();
            let type_art = piece.unwrap_or(TypeArt::Live);
            // Without reshaped art, a blend's steps and a repeat's copies are measured where they are
            // placed, each with its own effects.
            let (b, placed) = match art {
                Some(b) => (b, None),
                None => (own_drawn_box(symbols, n)?, placed_drawn_bounds(symbols, n, type_art)),
            };
            let a = match &reshaped {
                Some(_) if whole => 0.0,
                Some(r) => reshaped_art_effects_reach(symbols, n, r, false).max(letters_past(symbols, r, piece)),
                None => outlined_art_effects_reach(symbols, n, false, type_art).max(letters_past(symbols, n, piece)),
            };
            let a = if whole { a } else { a.max(live_content_reach(symbols, n, false, type_art)) };
            let grown = grown_by_content(n, reshaped.as_ref(), b, a, |c| painted_reach(symbols, c));
            let letters = if piece.is_none() { letters_box(symbols, reshaped.as_ref().unwrap_or(n)) } else { None };
            craft_geom::union_opt(craft_geom::union_opt(Some(grown), placed), letters)
        }
        _ => plain_shape_bounds(symbols, n, piece),
    }
}

/// `b`, the box of object `n`, grown by `reach`, how far the effects in what `n` holds paint past it.
/// For a live object with such effects, it also holds the visible members of `art`, the art its
/// geometry effects reshape ([`effects::reshape`]), each as `measure` gives it: the raster effects in
/// the art follow those geometry effects, so a scaled shadow can reach farther than
/// [`live_content_reach`] measures it in `n`'s content. Art that clips adds no members.
fn grown_by_content(n: &Node, art: Option<&Node>, b: Rect, reach: f64, measure: impl Fn(&Node) -> Option<Rect>) -> Rect {
    let art = art.filter(|art| reach > 0.0 && vectorcraft_doc::live::is_live(n) && !art.clips());
    let members = art.and_then(|art| art.children()).into_iter().flatten().filter(|c| c.visible);
    members.filter_map(|c| measure(c)).fold(b.inflate(reach, reach), |b, c| b.union(c))
}

/// Turn on the Preview of `n` and of the layers in it, where any is off.
fn turn_preview_on(n: &mut Node) {
    if let NodeKind::Layer { preview, .. } = &mut n.kind {
        *preview = true;
    }
    for c in n.children_mut().into_iter().flatten() {
        if !matches!(c.kind, NodeKind::Path { .. }) {
            turn_preview_on(Arc::make_mut(c));
        }
    }
}

/// The type path of type `n` as the path it draws ([`Node::type_path_shape`]) when it, or a fill or
/// stroke of it, has a visible effect.
fn type_path_fx(n: &Node) -> Option<Node> {
    n.type_path_shape().filter(has_fx)
}

/// How far the effects of the type path of type `n` ([`type_path_fx`]) paint past the visual bounds
/// of `n`, on the farthest side, with the room culling leaves when `culls`. 0 for any other object.
fn type_path_reach(symbols: &SymbolBoxes, n: &Node, culls: bool) -> f64 {
    let Some(p) = type_path_fx(n) else { return 0.0 };
    let drawn = if culls { crate::brush_fx::cull_bounds(symbols, &p) } else { painted_reach(symbols, &p) };
    past_box(drawn, n.visual_bounds_with(symbols))
}

/// The area that the clipping path of clip group or clipping layer `n` can show past the visual bounds
/// of `n` ([`Node::visual_bounds_with`]): what it paints outside the clip, with its effects
/// ([`effects::clip_paint_effects`]), and in Preview the region it clips to when geometry effects move or
/// reshape it ([`clip_region_box`]). `None` for any other object, and for a clipping layer whose
/// Pathfinder effect replaces its members ([`effects::cuts_members`]), which draws the effect's result
/// without its clip.
fn clip_paint_reach(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let clip = n.clipping_path().filter(|_| !draws_in_outline() && !effects::cuts_members(n));
    let reshaped = clip.filter(|c| effects::needs_bake(c));
    let region = reshaped.and_then(|c| effects::measuring_effects(|| clip_region_box(c)));
    effects::clip_paint_effects(n).iter().fold(region, |acc, part| craft_geom::union_opt(acc, painted_reach(symbols, part)))
}

/// The visual bounds of `n` ([`Node::visual_bounds_with`]). A clip group or clipping layer whose clipping
/// path has geometry effects is measured by the region it clips to with them
/// ([`effects::moved_clip_region`]) and by what that path paints outside the clip, as nothing is drawn at
/// the path's own place. One with a Pathfinder effect, which draws the effect's result without its clip,
/// and one that clips to nothing keep their visual bounds.
fn clipped_visual_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let moved = || {
        let clip = n.clipping_path().filter(|_| !effects::has_pathfinder(n))?;
        let region = || effects::moved_clip_region(clip).map(|(path, _)| path.bounding_box());
        let region = if clips_undrawn_art(n) { effects::measuring_effects(region) } else { region() }?;
        let paint = if clip.visible { clip.clip_paint() } else { Default::default() };
        let parts = [paint.background, paint.stroke];
        Some(parts.iter().flatten().fold(region, |b, part| painted_reach(symbols, part).map_or(b, |r| b.union(r))))
    };
    moved().or_else(|| n.visual_bounds_with(symbols))
}

/// [`shape_bounds`] of `n` measured by its visual bounds ([`clipped_visual_bounds`]) and those of
/// its type path with effects ([`type_path_fx`]), grown by how far the effects in a symbol
/// instance's art and a live object's content paint past them, and to hold a blend's steps and a
/// repeat's copies where they are placed ([`placed_drawn_bounds`]) and what a clipping path paints
/// outside the clip ([`clip_paint_reach`]). Type whose letters, miter spikes or underline and
/// strikethrough bars can draw past its visual bounds ([`leaves_box`]), and all type in a `piece`, is
/// measured by its outlines as well ([`own_drawn_box`]). Other objects are grown to hold the outlines
/// of such type in them ([`letters_box`]), and a `piece` by how far the letters in it draw past it.
fn plain_shape_bounds(symbols: &SymbolBoxes, n: &Node, piece: Option<TypeArt>) -> Option<Rect> {
    if matches!(n.kind, NodeKind::Text(_)) && (piece.is_some() || leaves_box(symbols, n)) {
        return effects::measuring_effects(|| own_drawn_box(symbols, n));
    }
    let type_art = piece.unwrap_or(TypeArt::Live);
    let b = craft_geom::union_opt(clipped_visual_bounds(symbols, n), type_path_fx(n).and_then(|p| painted_reach(symbols, &p)))?;
    let a = outlined_art_effects_reach(symbols, n, false, type_art).max(live_content_reach(symbols, n, false, type_art));
    let letters = letters_past(symbols, n, piece);
    let a = if n.clips() { a + letters } else { a.max(letters) };
    let b = craft_geom::union_opt(Some(b.inflate(a, a)), placed_drawn_bounds(symbols, n, type_art));
    let b = if piece.is_none() { craft_geom::union_opt(b, letters_box(symbols, n)) } else { b };
    craft_geom::union_opt(b, clip_paint_reach(symbols, n))
}

/// How far the letters of the type in `n`, a `piece` other than type and groups without a clip,
/// draw past its visual bounds ([`placed_type_reach_in`]). 0 for an object that is not a piece.
fn letters_past(symbols: &SymbolBoxes, n: &Node, piece: Option<TypeArt>) -> f64 {
    if piece.is_none() || matches!(n.kind, NodeKind::Text(_)) { 0.0 } else { placed_type_reach_in(symbols, n, false) }
}

/// The box of the outlines of the type in `n` that has no effects of its own and can draw past its
/// visual bounds ([`leaves_box`]), as `n` draws it: its letters with their strokes and bars. `None`
/// when `n` has no such type. The type in the art of a symbol instance is measured where the instance
/// places it, and of a clip group or clipping layer only the type that clips counts
/// ([`clipping_letters_box`]). A live object, and an instance in symbol art, is measured by its own
/// visual bounds grown on every side by the farthest that its type draws past them
/// ([`drawn_type_reach`]), so that no copies are made and symbols in symbols are measured once.
fn letters_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
        && n.visible
        && n.projection().is_none()
        && drawn_type_reach(symbols, n) > 0.0
    {
        let measure = || {
            symbols.measure_art(symbol, |art| {
                let mut art = symbols.document().place_symbol_art(symbol, &dynamic_art(art, n), *xf)?;
                // An instance draws its symbol's art even when that art itself is hidden.
                art.visible = true;
                Some(letters_box_in(symbols, &art))
            })
        };
        if let Some(b) = effects::measuring_effects(measure).flatten() {
            return b;
        }
    }
    letters_box_in(symbols, n)
}

/// [`letters_box`] of `n`, an object in the art of a symbol, which measures an instance as it does a
/// live object. A group that draws a result of its members ([`draws_result`]) is measured by its
/// [`painted_reach`], or as a live object when it holds an instance and is not a compound shape that
/// draws as one area ([`draws_area`]).
fn letters_box_in(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    match &n.kind {
        // A clipped Repeater hides what its copies draw past its boundary.
        _ if !n.visible || ViewItems::leave_out(n) || is_clipped_repeater(n) => None,
        NodeKind::Text(_) if has_object_fx(n) || !leaves_box(symbols, n) => None,
        NodeKind::Text(_) => letters_drawn(symbols, n),
        _ if n.clips() => n.clipping_path().and_then(|c| clipping_letters_box(symbols, c)),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !draws_result(n) => {
            // The source art of a Shaper group paints nothing.
            let drawn = children.get(usize::from(n.extras().shaper.is_some())..).unwrap_or_default();
            drawn.iter().fold(None, |acc, c| craft_geom::union_opt(acc, letters_box_in(symbols, c)))
        }
        _ => {
            let reach = drawn_type_reach(symbols, n);
            if reach <= 0.0 {
                return None;
            }
            if draws_result(n) && (!node_holds(symbols, "instance", n, is_instance) || draws_area(symbols, n)) {
                return painted_reach(symbols, n);
            }
            n.visual_bounds_with(symbols).map(|b| b.inflate(reach, reach))
        }
    }
}

/// Is `n` a compound shape whose fills, strokes and effects draw the one area of its members
/// ([`effects::evaluate_container`])? The area takes in the art of the symbol instances in `n`, so its
/// [`painted_reach`] measures none of them on its own. False when an instance is left in what `n` draws.
fn draws_area(symbols: &SymbolBoxes, n: &Node) -> bool {
    n.is_compound_shape()
        && effects::has_container_appearance(n)
        && effects::measuring_effects(|| effects::evaluate_container(Some(symbols.document()), n))
            .is_some_and(|art| !node_holds(symbols, "instance", &art, is_instance))
}

fn is_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// Does group or layer `n` draw art made from its members in their place: a compound shape, or one with
/// a Pathfinder effect or fills, strokes or effects of its own?
fn draws_result(n: &Node) -> bool {
    n.is_compound_shape() || effects::has_pathfinder(n) || effects::has_container_appearance(n)
}

/// [`letters_box_in`] of clipping path `clip`, with what counts of the type in it
/// ([`effects::clipping_type`]), without the raster effects of its fills, which the clip hides
/// ([`effects::without_clipped_raster`]).
fn clipping_letters_box(symbols: &SymbolBoxes, clip: &Node) -> Option<Rect> {
    // The visual bounds measure the region that a group clips to by its members' overlap, or by that of a
    // group in it where no member has effects. The pieces of a clipping path can also paint past that region.
    let overlap = clip.extras().clip_intersect || (!clip.extras().clip_pieces && vectorcraft_doc::hit::measures_clip_overlap(clip));
    if overlap || matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return None;
    }
    letters_box_in(symbols, &effects::without_clipped_raster(&effects::clipping_type(clip)))
}

/// Can type `n` draw past its visual bounds: with the miter spikes of its characters' strokes, its
/// underline and strikethrough bars, or letters outside its area or off its path? Asked of the box of
/// its lines and bars ([`type_reach_past`]), which the type keeps from its last layout, so type that
/// stays in its box is not outlined. True for type in perspective and type with inline graphics, whose
/// art can have effects. False for any other object.
fn leaves_box(symbols: &SymbolBoxes, n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    n.projection().is_some() || t.runs.iter().any(|r| r.inline.is_some()) || type_reach_past(symbols, n) > 0.0
}

/// Is `n` a symbol instance whose active fill or stroke has geometry or raster effects that the
/// fills and strokes of its art take ([`effects::has_item_geometry`],
/// [`effects::has_instance_row_raster`])?
fn has_instance_row_effects(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && (effects::has_item_geometry(n) || effects::has_instance_row_raster(n))
}

/// The bounds of `art`, the art [`effects::reshape`] made of a symbol instance whose active fill or
/// stroke has geometry or raster effects ([`has_instance_row_effects`]): its paths measured with the
/// effects of their fills and strokes, shadows and glows included, as drawn when `drawn`
/// ([`visual_bounds_in`]), the symbol instances in it that took those effects by their own reshaped
/// art in turn, its groups and layers with their own fills and strokes by the art those paint
/// ([`effects::drawn_container`]), its clip groups by their clipping paths and what those paint
/// outside the clip ([`clip_paint_reach`]), and other objects as [`Node::visual_bounds_with`] measures
/// them. Hidden objects are left out. An instance more than
/// [`vectorcraft_doc::depth::MAX_DEPTH`] instances deep, or whose art would take the objects
/// measured so far past [`effects::SYMBOL_ART_MAX_NODES`], is measured as
/// [`Node::visual_bounds_with`] measures it.
fn instance_piece_bounds(symbols: &SymbolBoxes, art: &Node, drawn: bool) -> Option<Rect> {
    let mut budget = effects::SYMBOL_ART_MAX_NODES;
    pieces_within(symbols, art, 1, &mut budget, drawn)
}

/// [`instance_piece_bounds`] of `art`, `depth` instances deep, with `budget` objects left to measure.
fn pieces_within(symbols: &SymbolBoxes, art: &Node, depth: usize, budget: &mut u64, drawn: bool) -> Option<Rect> {
    if !art.visible || ViewItems::leave_out(art) {
        return None;
    }
    match &art.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
            // A group's or layer's own fills and strokes as the art among its members that they paint.
            let evaluate = || effects::drawn_container(Some(symbols.document()), art);
            let evaluated = effects::has_container_appearance(art).then(|| effects::measuring_three_d_members(evaluate)).flatten();
            let g = evaluated.as_ref().unwrap_or(art);
            if g.clips() {
                return craft_geom::union_opt(clipped_visual_bounds(symbols, g), clip_paint_reach(symbols, g));
            }
            g.children().into_iter().flatten().fold(None, |acc, c| craft_geom::union_opt(acc, pieces_within(symbols, c, depth, budget, drawn)))
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } if has_fx(art) => visual_bounds_in(symbols, art, drawn),
        NodeKind::SymbolInstance { symbol, .. } if depth < vectorcraft_doc::depth::MAX_DEPTH && has_instance_row_effects(art) => {
            let doc = symbols.document();
            let reshaped = symbols.symbol(symbol).and_then(|s| {
                let count = s.art.count() as u64;
                if count > *budget {
                    return None;
                }
                *budget -= count;
                effects::measuring_three_d_members(|| effects::reshape(Some(doc), art, Some(&dynamic_art(&s.art, art))))
            });
            match reshaped {
                Some(r) => pieces_within(symbols, &r, depth + 1, budget, drawn),
                None => art.visual_bounds_with(symbols),
            }
        }
        _ => craft_geom::union_opt(clipped_visual_bounds(symbols, art), clip_paint_reach(symbols, art)),
    }
}

/// [`drawn_bounds`] of `n` grown by how far its own raster effects, and the dots of its Vector
/// Halftone ([`with_halftone_dots`]), paint past them. With Crop Marks, the
/// bounds of its art: the marks, around the whole object or each copy, and the object, which paints its
/// own raster effects inside the art.
pub(crate) fn painted_reach(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    painted_reach_in(symbols, n, None)
}

/// [`painted_reach`] of `n`, with `piece` as in [`drawn_bounds_ran`]. On screen, a layer whose Preview
/// is off, other than a piece, is measured by the outlines it draws ([`outlined_layer_bounds`]).
/// `None` for a view item that the measurement on this thread leaves out ([`ViewItems::leave_out`]).
fn painted_reach_in(symbols: &SymbolBoxes, n: &Node, piece: Option<TypeArt>) -> Option<Rect> {
    if ViewItems::leave_out(n) {
        return None;
    }
    if piece.is_none()
        && let Some(b) = outlined_layer_bounds(symbols, n)
    {
        return b;
    }
    if let Some(art) = effects::crop_marks_art(Some(symbols.document()), n) {
        return drawn_bounds_ran(symbols, &art, None, piece);
    }
    if let Some(group) = effects::placed_image_group(n) {
        return painted_reach_in(symbols, &group, piece);
    }
    if let Some((stage, maps)) = rasterize_stage(symbols.document(), n) {
        return staged_reach(&maps, painted_reach_in(symbols, &stage, piece)?);
    }
    if let Some(art) = marked_path_art(symbols, n) {
        return painted_reach_in(symbols, &art, piece);
    }
    // Copies of a 3D effect's solids that carry the object's raster effects are measured with them.
    if effects::solids_may_carry_raster(n)
        && !effects::addons::halftone::has_halftone(n)
        && let Some(ThreeDBounds { bounds, around: Some(around) }) = three_d_bounds(symbols, n)
    {
        return bounds.map(|b| spread(symbols, &effects::raster_effects_of(&around, n.id.0), b));
    }
    let ran = ran(symbols.document(), n);
    let b = with_letters_room(symbols, n, drawn_bounds_ran(symbols, n, Some(&ran), piece)?);
    // The copies of a group, layer, live object, type, an image or a symbol instance that carry its
    // raster effects are measured with them in `b`.
    let own = if is_container(n) {
        effects::container_outer_effects(Some(symbols.document()), n)
    } else if vectorcraft_doc::live::is_live(n) || (stages_art(n) && effects::copies_carry_raster(n)) {
        std::borrow::Cow::Borrowed(effects::outer_effects(n))
    } else {
        std::borrow::Cow::Borrowed(ran.appearance.effects.as_slice())
    };
    let b = spread(symbols, &effects::raster_effects_of(&own, n.id.0), b);
    Some(with_halftone_dots(symbols, n, b))
}

/// `b`, the box of what `n` paints, with the room of the dots of its Vector Halftone
/// that nothing clips ([`crate::addons::halftone::leaves_dots_free`]). `b` as it is in outline, and when
/// the area the dots are laid out over ([`crate::addons::halftone::source_bounds`]), which counts the
/// guides and template layers that the view leaves out, takes too many cells for dots.
fn with_halftone_dots(symbols: &SymbolBoxes, n: &Node, b: Rect) -> Rect {
    let halftone = effects::addons::halftone::Halftone::of(n).filter(|h| !draws_in_outline() && h.plan(b).is_some());
    let Some(h) = halftone.filter(|h| crate::addons::halftone::leaves_dots_free(symbols.document(), n, h)) else { return b };
    if holds_view_items(symbols, n, ViewItems::EXPORT) && !makes_dots(symbols, n) {
        return b;
    }
    let reach = h.unclipped_dot_reach();
    b.inflate(reach, reach)
}

/// Does the Vector Halftone of `n` make dots over the area they are laid out over
/// ([`crate::addons::halftone::source_bounds`])? Without them `n` draws as it is.
fn makes_dots(symbols: &SymbolBoxes, n: &Node) -> bool {
    use effects::addons::halftone::{Halftone, split};
    let source = || crate::addons::halftone::source_bounds(symbols.document(), &split(n).0);
    Halftone::of(n).is_some_and(|h| source().is_some_and(|area| h.plan(area).is_some()))
}

/// How far the dots that the Vector Halftone of `n` makes can reach past the art: 0 when it makes none or
/// Clip to Art clips them ([`crate::addons::halftone::leaves_dots_free`]).
pub(super) fn dots_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    use effects::addons::halftone::{Halftone, most_reach};
    if most_reach(n) <= 0.0 || !makes_dots(symbols, n) {
        return 0.0;
    }
    let free = Halftone::of(n).filter(|h| crate::addons::halftone::leaves_dots_free(symbols.document(), n, h));
    free.map_or(0.0, |h| h.unclipped_dot_reach())
}

/// The outline the renderer clips `n`'s Feather, Inner Glow and Rasterize with Create Clipping
/// Mask to: a path's or compound path's geometry with its object-level geometry effects applied,
/// the outline of the art [`Renderer::fx_art`] makes for an object with object effects, and with
/// Crop Marks the object's own. After a Rasterize effect on white without Create Clipping Mask it is
/// the box of the image, and where Transform effects place the image of the object's Rasterize effect
/// ([`rasterize_stage`]), the box or the outline of the art in the places of the image
/// ([`image_outline`]). For a path whose raster effects are those of its one stroke
/// ([`effects::cuts_to_stroke`]) it is the outline of what the stroke paints ([`stroke_outline`]). For
/// other objects it is [`effects::clip_outline`], with the art of the symbol instances in it, the bars,
/// frame and inline graphics of its type and the boxes of the images on white in it
/// ([`painted_outline`]). The symbols of instances are found in `symbols`.
pub(crate) fn drawn_outline(symbols: &SymbolBoxes, n: &Node) -> Option<Outline> {
    drawn_outline_with(symbols, n, Rows::drawn(false))
}

/// [`drawn_outline`] of `n` with what `rows` counts of its fills and strokes.
pub(crate) fn drawn_outline_with(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    if let Some(art) = effects::crop_marks_art(Some(symbols.document()), n) {
        return drawn_outline_with(symbols, art.children()?.first()?, rows);
    }
    image_or_stroke_outline(symbols, n, rows).or_else(|| art_outline(symbols, n, rows))
}

/// [`drawn_outline`] of `n` in a frame that leaves out the view `items`. The images on white in `n` hold
/// the other guides and template layers.
pub(crate) fn drawn_outline_in(symbols: &SymbolBoxes, n: &Node, items: ViewItems, rows: Rows) -> Option<Outline> {
    if !holds_view_items(symbols, n, ViewItems::EXPORT) {
        return drawn_outline_with(symbols, n, rows);
    }
    let _measuring = items.measure_without();
    // `symbols` keeps the reaches of symbol art with its guides and template layers.
    drawn_outline_with(&symbols.document().symbol_boxes(), n, rows)
}

/// [`drawn_image_outline`] of `n`, else the [`stroke_outline`] of a path whose raster effects cut to
/// what its one stroke paints. `None` when `n` is outlined by its art.
fn image_or_stroke_outline(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    let stroke = || effects::cuts_to_stroke(n).then(|| stroke_outline(symbols, n)).flatten();
    drawn_image_outline(symbols, n, rows).or_else(stroke)
}

/// The outline of path or compound path `n`, which its effects draw on its own path, with the images on
/// white that Rasterize effects make of its fills and strokes ([`with_row_images`]), also where Transform
/// effects place those images, as far as `rows` counts them.
pub(crate) fn path_outline_with_images(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    image_or_stroke_outline(symbols, n, rows).or_else(|| Some(with_row_images(symbols, n, effects::clip_outline(n)?, rows)))
}

/// The outline of a text object's Rasterize image in each place its Transform effects draw it.
/// The letters take their positions from their image's own grid. A clipping path uses the glyph
/// contours. Painted text on a white Rasterize background uses the image box.
pub(crate) fn placed_type_outline_on_pixels(symbols: &SymbolBoxes, n: &Node, grid: (Affine, crate::AntiAlias), clip: bool) -> Option<Outline> {
    if !matches!(n.kind, NodeKind::Text(_)) {
        return None;
    }
    if let Some(group) = effects::placed_image_group(n) {
        let image = one_image(&group)?;
        if !clip && let Some(outline) = white_image_box(symbols, &group) {
            return Some(outline);
        }
        return placed_type_outline_on_pixels(symbols, image, grid, clip);
    }
    let (stage, maps) = rasterize_stage(symbols.document(), n)?;
    Some(effects::placed_outline(&outline_on_pixels(symbols, &stage, grid, clip)?, &maps))
}

/// [`drawn_outline`] of `n` in an output image with the view and anti-aliasing in `grid`.
pub(crate) fn drawn_outline_on_pixels(symbols: &SymbolBoxes, n: &Node, grid: (Affine, crate::AntiAlias)) -> Option<Outline> {
    outline_on_pixels(symbols, n, grid, false)
}

fn outline_on_pixels(symbols: &SymbolBoxes, n: &Node, grid: (Affine, crate::AntiAlias), clip: bool) -> Option<Outline> {
    if let Some(art) = effects::crop_marks_art(Some(symbols.document()), n) {
        return outline_on_pixels(symbols, art.children()?.first()?, grid, clip);
    }
    let drawn = Rows::drawn(false);
    let placed = placed_type_outline_on_pixels(symbols, n, grid, clip);
    if let Some(outline) = placed.or_else(|| if clip { None } else { image_or_stroke_outline(symbols, n, drawn) }) {
        return Some(outline);
    }
    let grid = if effects::draws_type_live(n) {
        Some(grid)
    } else if effects::outlines_type(n) {
        None
    } else {
        super::own_image_grid(symbols, n)
    };
    let snapped = grid.and_then(|grid| {
        let mut r = Renderer::new();
        let art = Arc::new(n.clone());
        // The art of type with raster effects on its fills and strokes is outlines already. A clipping
        // path uses its glyphs alone.
        let rows = draws_type_rows(n);
        if rows && !clip {
            let rows = r.type_rows_on_pixels(symbols, &art, grid)?;
            // The images on white of its fills and strokes are boxes in the outline.
            return r.painted_shape(symbols, &rows, None, drawn).or_else(|| Some(Arc::unwrap_or_clone(rows)));
        }
        let art = if has_object_fx(n) && !rows { r.fx_art(symbols, &art, false) } else { art };
        if clip { r.type_on_pixels(symbols, &art, grid) } else { r.painted_shape(symbols, &art, Some(grid), drawn) }
    });
    match snapped {
        // The marks that copies carry are no part of the outline ([`art_outline`]).
        Some(snapped) => effects::clip_outline(&effects::without_carried_marks(&snapped)),
        None if clip => effects::clip_outline(n),
        None => art_outline(symbols, n, drawn),
    }
}

/// The outline of the image that the raster effects around `n`'s art draw it as ([`image_outline`]);
/// `None` when they clip to [`art_outline`]. Copies that each carry the raster effects before their
/// Transform effect are the art, and only the raster effects after them count
/// ([`effects::outer_effects`]). Vector Halftone's dots take the raster effects in their art. Without a
/// Rasterize effect of its own, `n` can hold images of its fills and strokes that Transform effects
/// place ([`effects::placed_image_group`]).
fn drawn_image_outline(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    if effects::addons::halftone::has_halftone(n) {
        return None;
    }
    if !n.appearance.effects.iter().any(|e| e.visible && e.id == effects::RASTERIZE) {
        return group_outline(symbols, &effects::placed_image_group(n)?, rows);
    }
    let doc = symbols.document();
    // Copies of a 3D effect's solids that carry the object's raster effects are measured with them.
    if effects::solids_may_carry_raster(n)
        && let Some(ThreeDBounds { bounds, around: Some(around) }) = three_d_bounds(symbols, n)
    {
        return effects::white_image_outline(&around, bounds, doc_raster_ppi(doc), n.id.0);
    }
    let outer = effects::outer_effects(n);
    let copies = outer.len() < n.appearance.effects.len();
    if copies && effects::placed_image_group(n).is_none() && rasterize_stage(doc, n).is_none() {
        return effects::white_image_outline(outer, drawn_bounds(symbols, n), doc_raster_ppi(doc), n.id.0);
    }
    image_outline(symbols, n, rows)
}

/// The outline of the art of `n` as [`drawn_outline`] gives it when no Rasterize effect draws `n` as
/// an image on white. Where Transform effects place an image of `n`, it is the art in those places. The
/// boxes of the images on white of a path's fills and strokes are in it ([`with_row_images`]).
fn art_outline(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    if let Some((outline, maps)) = drawn_places(symbols, n, &|symbols, n| art_outline(symbols, n, rows)) {
        return Some(effects::placed_outline(&outline?, &maps));
    }
    if has_object_fx(n) {
        let art = Renderer::new().fx_art(symbols, &Arc::new(n.clone()), false);
        // The marks that the object's copies and those of its members carry are no part of its
        // outline.
        return painted_outline(symbols, &effects::without_carried_marks(&art), effects::clip_outline, rows);
    }
    Some(with_row_images(symbols, n, shape_outline(symbols, n, rows)?, rows))
}

/// [`art_outline`] of `n`, an object without effects that draw it as other art, without the images on
/// white of a path's own fills and strokes.
fn shape_outline(symbols: &SymbolBoxes, n: &Node, rows: Rows) -> Option<Outline> {
    match &n.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } if effects::has_geometry(&n.appearance.effects) => {
            Some((effected_path(symbols.document(), n, &node_bezpath(n)?), *rule))
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => effects::clip_outline(n),
        _ => painted_outline(symbols, n, effects::clip_outline, rows),
    }
}

/// What `outline`, [`effects::clip_outline`] or [`effects::clip_outline_for_output`], gives for all that
/// art `n` paints: with the symbol instances in it as their symbols' art, and with the bars, frame and
/// inline graphics of its type, and the box of the image for a member that is drawn on white
/// ([`Renderer::painted_shape`]).
fn painted_outline(symbols: &SymbolBoxes, n: &Node, outline: fn(&Node) -> Option<Outline>, rows: Rows) -> Option<Outline> {
    if !paints_past_clip(n) {
        return outline(n);
    }
    // A Pathfinder effect takes the art of the instances as shapes.
    if effects::has_pathfinder(n)
        && let Some(art) = effects::evaluate_container(Some(symbols.document()), n).filter(|art| !effects::has_pathfinder(art))
    {
        return painted_outline(symbols, &art, outline, rows);
    }
    let shape = Renderer::new().painted_shape(symbols, &Arc::new(n.clone()), None, rows);
    outline(shape.as_ref().unwrap_or(n))
}

/// What `outline` ([`art_outline`]) gives for the art in the image of `n`'s Rasterize effect, with its
/// fill rule, and the places that Transform effects put it in ([`rasterize_stage`]), those of the images
/// around it included. `None` when no Transform effect places an image of `n`.
fn drawn_places(
    symbols: &SymbolBoxes,
    n: &Node,
    outline: &impl Fn(&SymbolBoxes, &Node) -> Option<Outline>,
) -> Option<(Option<Outline>, Vec<Affine>)> {
    if let Some(group) = effects::placed_image_group(n) {
        let Some(image) = one_image(&group) else { return Some((outline(symbols, &group), vec![Affine::IDENTITY])) };
        return drawn_places(symbols, image, outline).or_else(|| Some((outline(symbols, image), vec![Affine::IDENTITY])));
    }
    let (stage, maps) = rasterize_stage(symbols.document(), n)?;
    Some(match drawn_places(symbols, &stage, outline) {
        Some((art, inner)) => (art, effects::nested_places(&maps, &inner)),
        None => (outline(symbols, &stage), maps),
    })
}

/// [`art_outline`] of `n`, art that no Transform effect places, for the selection highlight: without the
/// images on white of fills and strokes, those of the objects in it included ([`Rows::SHAPE`]).
fn highlight_outline(symbols: &SymbolBoxes, n: &Node) -> Option<Outline> {
    art_outline(symbols, n, Rows::SHAPE)
}

/// Adds the outlines of `n` to `out`, one per object and without uniting them: the visible members of
/// a group, layer or intertwine (a Shaper group's without its source art) and the evaluated art of a
/// blend, envelope, repeat, Pathfinder result or object with object effects. A gradient mesh adds its
/// mesh lines and a symbol instance its bounds, as the selection highlight shows them; any other
/// object, a clip group included, adds [`shape_outline`]. A path whose Rasterize image is placed
/// ([`rasterize_stage`]) adds the contours of its art in every place. Each outline's points and each
/// evaluated object are taken from `left`; `None` when they do not fit in it.
pub(crate) fn drawn_outlines(doc: &Document, symbols: &SymbolBoxes, n: &Node, left: &mut usize, out: &mut Vec<BezPath>) -> Option<()> {
    if let Some(art) = effects::crop_marks_art(Some(doc), n) {
        return match art.children().and_then(|c| c.first()) {
            Some(object) => drawn_outlines(doc, symbols, object, left, out),
            None => Some(()),
        };
    }
    if let Some((outline, maps)) = drawn_places(symbols, n, &highlight_outline) {
        return push_outline(outline.map(|(path, _)| effects::outline_in_places(&path, &maps)), left, out);
    }
    if has_object_fx(n) {
        let makes_art =
            effects::has_revolve(n) || effects::has_solid(n) || effects::has_vector_bevel(n) || effects::addons::halftone::has_halftone(n);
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
        let art = effects::without_carried_marks(&art);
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
        _ => push_outline(shape_outline(symbols, n, Rows::SHAPE).map(|(path, _)| path), left, out),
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
/// ([`spread`]), and the most room that a Rasterize image can have for its letters
/// ([`effects::most_letters_room`]), which saves culling laying them out.
fn outset(symbols: &SymbolBoxes, fx: &[effects::RasterFx], b: Rect) -> f64 {
    let s = spread(symbols, fx, b);
    let past = [b.x0 - s.x0, b.y0 - s.y0, s.x1 - b.x1, s.y1 - b.y1].into_iter().fold(0.0, f64::max);
    past + effects::most_letters_room(fx, doc_raster_ppi(symbols.document()))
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
    let painted_results = crate::node_checks::holds_output_art(n);
    work.without_originals.set(true);
    crate::brush_fx::without_points(|| cull_bounds_in(symbols, n, true, false, painted_results, work))
}

/// [`effect_cull_bounds`] of what an export draws of `n`, with type measured by its letters and
/// their strokes, wherever `n` holds it ([`letters_bounds`]). Type keeps its layout box, with room
/// for miters, in Outline view, under an effect that paints by the size of that box ([`sizes_image`]),
/// and in placements past the limit on expanded art. The brush art in live objects is measured by
/// what it paints ([`live_brush_bounds`]).
pub(crate) fn export_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let work = OutputWork::new(OUTPUT_PLACEMENTS);
    work.letters.set(true);
    sharing_live_brushes(|| output_bounds(symbols, n, &work))
}

// Not carried: one drawing sets it and reads it, on one thread.
thread_local! {
    /// How many objects the measure under way can still make to find the brush art in live objects, or
    /// `None` outside one. It starts at [`PLACEMENTS`]. A copy in a repeat takes a group and the objects
    /// in it, a step of a blend the objects in it, and each live object one. A symbol instance or inline
    /// graphic takes one only when [`live_brush_bounds`] measures it or an object around it. The objects
    /// that effects make take one each too, and those of a live object two.
    static LIVE_BRUSHES_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// `measure`, in which every [`live_brush_bounds`] takes the objects it makes from one count of
/// [`PLACEMENTS`] ([`LIVE_BRUSHES_LEFT`]): that of the measure around it, when there is one.
pub(crate) fn sharing_live_brushes<T>(measure: impl FnOnce() -> T) -> T {
    struct Around(Option<usize>);
    impl Drop for Around {
        fn drop(&mut self) {
            if self.0.is_none() {
                LIVE_BRUSHES_LEFT.set(None);
            }
        }
    }
    let around = Around(LIVE_BRUSHES_LEFT.get());
    LIVE_BRUSHES_LEFT.set(Some(around.0.unwrap_or(PLACEMENTS)));
    measure()
}

/// What a measure took from the count that [`sharing_live_brushes`] shares, to keep with its result: the
/// count before it ([`LIVE_BRUSHES_LEFT`]) and after it.
#[derive(Clone, Copy)]
pub(crate) struct LiveBrushes {
    before: Option<usize>,
    after: Option<usize>,
}

impl LiveBrushes {
    /// The result of `measure`, and what it took.
    pub(crate) fn taken<T>(measure: impl FnOnce() -> T) -> (T, Self) {
        let before = LIVE_BRUSHES_LEFT.get();
        let out = measure();
        (out, Self { before, after: LIVE_BRUSHES_LEFT.get() })
    }

    /// Does the kept result stand for a measure made now? If so, this takes from the count what that
    /// measure would. The room left for brush art depends on the count, so the count has to be what it
    /// was before the kept measure. A measure that took nothing while some was left made no brush art,
    /// and its result stands for any count.
    pub(crate) fn take_again(self) -> bool {
        if self.before == self.after && self.before.is_some_and(|left| left > 0) {
            return true;
        }
        let same = LIVE_BRUSHES_LEFT.get() == self.before;
        if same {
            LIVE_BRUSHES_LEFT.set(self.after);
        }
        same
    }
}

/// [`plain_cull_bounds`] of `n`, a clip group or clipping layer, with a clipping path that holds
/// type measured as in [`export_cull_bounds`].
pub(crate) fn export_clip_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let work = OutputWork::new(OUTPUT_PLACEMENTS);
    work.letters.set(!outline_view() && !sizes_image(n));
    work.without_originals.set(true);
    crate::brush_fx::without_points(|| sharing_live_brushes(|| shown_bounds(symbols, n, true, false, &work)))
}

/// Does [`export_cull_bounds`] measure `n` otherwise than [`effect_cull_bounds`]: does it draw type
/// or live art whose painted bounds can be measured? Not when a 3D effect of its own draws a
/// solid, which both measure.
pub(crate) fn export_measures_paint(symbols: &SymbolBoxes, n: &Node) -> bool {
    let solid = crate::node_checks::measures_three_d(n) && (effects::has_solid(n) || !matches!(n.kind, NodeKind::Text(_)));
    !solid && (draws_type(symbols, n) || draws_live_brushes(symbols, n) || draws_plain_live_paths(symbols, n))
}

fn draws_plain_live_paths(symbols: &SymbolBoxes, n: &Node) -> bool {
    use std::ops::ControlFlow;

    n.try_walk(&mut |c| {
        if plain_live_paths(c) || shown_symbol_art_holds(symbols, c, "plain live export paths", &plain_live_paths) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .is_break()
}

/// Grid repeats and warp envelopes made directly from paths with ordinary fills and strokes
/// can be measured from their generated outlines without evaluating any nested live art.
fn plain_live_paths(n: &Node) -> bool {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{EnvelopeKind, RepeatKind};

    let source = match &n.kind {
        NodeKind::Repeat(r) if matches!(r.kind, RepeatKind::Grid { .. }) => r.repeated(),
        NodeKind::Envelope { kind, content, .. } if matches!(**kind, EnvelopeKind::Warp { .. }) => content,
        _ => return false,
    };
    n.appearance.items.is_empty()
        && !has_visible_effects(n)
        && n.extras().mask.is_none()
        && n.projection().is_none()
        && source.iter().all(|c| {
            matches!(c.kind, NodeKind::Path { guide: false, .. })
                && !has_fx(c)
                && !has_object_fx(c)
                && !vectorcraft_brush::has_brush(c)
                && c.extras().mask.is_none()
                && c.projection().is_none()
                && c.appearance.items.iter().all(|item| matches!(item.paint(), Paint::None | Paint::Solid { .. }))
        })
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

/// Does an effect of `n` or of one of its visible fills and strokes paint by the size of `n`'s box,
/// also where the art in it paints nothing: Rasterize and SVG filters, which make an image over the
/// box, Radial Blur, whose center is a place in the box, and an inverted Vector Halftone without Clip
/// to Art, which fills the box with dots?
fn sizes_image(n: &Node) -> bool {
    use effects::pixel::PixelFx;
    let images = |fx: &[Effect]| {
        effects::raster_effects(fx)
            .iter()
            .any(|e| matches!(e, effects::RasterFx::Rasterize(_) | effects::RasterFx::Pixel(PixelFx::Svg(_) | PixelFx::RadialBlur { .. })))
    };
    images(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| i.visible() && images(i.effects()))
        || effects::addons::halftone::Halftone::of(n).is_some_and(|h| h.invert && !h.clip)
}

/// Does the art of the symbol named `name` hold an object that draws type and [`sizes_image`], in it
/// or in the art of the symbols that its instances and inline graphics show? The canvas sizes that
/// image by the layout box of the type, which the outlines of type that shows the symbol as an
/// inline graphic do not have.
fn holds_sized_image(symbols: &SymbolBoxes, name: &str) -> bool {
    symbol_art_holds(symbols, name, "sized image", &|c| sizes_image(c) && draws_type(symbols, c))
}

/// Is `wanted` true of an object in the art of the symbol named `name`, or in the art of the symbols
/// that its instances and inline graphics show, at any depth? `kind` names what `wanted` looks for.
/// The art of each symbol is searched once per `kind` for `symbols`, however many symbols show it and
/// also when symbols hold each other: a search keeps the answer of every symbol it searches, and ends
/// at the first one that holds such an object ([`vectorcraft_doc::search_shown`]).
pub(super) fn symbol_art_holds<'a>(symbols: &'a SymbolBoxes, name: &'a str, kind: &'static str, wanted: &dyn Fn(&Node) -> bool) -> bool {
    symbol_art_holds_beside(symbols, name, kind, wanted, &|_| None)
}

/// [`symbol_art_holds`], with the answers that `settled` gives for some symbols, whose art is then not
/// searched.
pub(super) fn symbol_art_holds_beside<'a>(
    symbols: &'a SymbolBoxes,
    name: &'a str,
    kind: &'static str,
    wanted: &dyn Fn(&Node) -> bool,
    settled: &dyn Fn(&str) -> Option<bool>,
) -> bool {
    let kept = |name: &str| symbols.kept_width(kind, name).map(|v| v.is_some_and(|v| v > 0.0)).or_else(|| settled(name));
    if let Some(known) = kept(name) {
        return known;
    }
    let found = vectorcraft_doc::search_shown(name, kept, |name, shows| own_art_holds(symbols, name, wanted, shows));
    for (name, holds) in &found {
        symbols.measured_width(kind, name, || Some(if *holds { 1.0 } else { 0.0 }));
    }
    found.get(name).is_some_and(|holds| *holds)
}

/// Is `wanted` true of the whole art of the symbol named `name`? The art of each symbol is asked once per
/// `kind`, which names what `wanted` looks for, for `symbols`, however many instances show it. False when
/// the document has no such symbol.
pub(crate) fn symbol_art_is(symbols: &SymbolBoxes, kind: &'static str, name: &str, wanted: impl FnOnce(&Node) -> bool) -> bool {
    let asked = || {
        #[cfg(test)]
        SYMBOLS_ASKED.set(SYMBOLS_ASKED.get() + 1);
        symbols.symbol(name).is_some_and(|s| wanted(&s.art))
    };
    symbols.measured_width(kind, name, || Some(if asked() { 1.0 } else { 0.0 })).is_some_and(|answer| answer > 0.0)
}

#[cfg(test)]
thread_local! {
    /// How many times [`symbol_art_is`] has looked at the art of a symbol on this thread.
    static SYMBOLS_ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// How many objects in the art of symbols [`own_art_holds`] has looked at on this thread.
    pub(super) static SYMBOL_OBJECTS_SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Is `wanted` true of an object in the art of the symbol named `name`, the art of other symbols left
/// out? When it is false, `shows` gets the name of each symbol that the instances and inline graphics
/// in that art show, once each, in the order of the art.
fn own_art_holds<'a>(symbols: &'a SymbolBoxes, name: &str, wanted: &dyn Fn(&Node) -> bool, shows: &mut Vec<&'a str>) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    let Some(symbol) = symbols.symbol(name) else { return false };
    let mut listed = HashSet::new();
    let held = symbol.art.try_walk(&mut |c| {
        #[cfg(test)]
        SYMBOL_OBJECTS_SEARCHED.set(SYMBOL_OBJECTS_SEARCHED.get() + 1);
        if wanted(c) {
            return Break(());
        }
        let mut show = |name: &'a str| shows.extend(listed.insert(name).then_some(name));
        match &c.kind {
            NodeKind::SymbolInstance { symbol, .. } => show(symbol),
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| show(&i.symbol)),
            _ => {}
        }
        Continue(())
    });
    held.is_break()
}

/// Does the art of a symbol shown by `n` as an instance or inline graphic hold an object that
/// `wanted` accepts ([`symbol_art_holds`])?
pub(crate) fn shown_symbol_art_holds(symbols: &SymbolBoxes, n: &Node, kind: &'static str, wanted: &dyn Fn(&Node) -> bool) -> bool {
    any_shown_symbol(n, |name| symbol_art_holds(symbols, name, kind, wanted))
}

/// Does `wanted` accept the name of any symbol that `n` shows as an instance or inline graphic?
pub(super) fn any_shown_symbol(n: &Node, wanted: impl Fn(&str) -> bool) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => wanted(symbol),
        NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| wanted(&i.symbol)),
        _ => false,
    }
}

/// Does `n` draw a blend, envelope or repeat, or an Intertwine group with effects, that holds a
/// brushed stroke, in it or in the art of the symbols its instances and inline graphics show?
/// A clip group or clipped Repeater keeps the brush art inside its clip. This check also returns
/// false while [`crate::brush_fx::without_brush_art`] measures. The members of an Intertwine group
/// without effects count as those of a group do.
fn draws_live_brushes(symbols: &SymbolBoxes, n: &Node) -> bool {
    if crate::brush_fx::leaves_brush_art_out() || clips_art(n) {
        return false;
    }
    let live = match &n.kind {
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => true,
        NodeKind::Intertwine { .. } => has_object_fx(n),
        _ => false,
    };
    if live {
        let paints = |c: &Node| crate::brush_fx::draws_brushed(symbols, c) || effects::has_painted_effects(c);
        let mut brushed = false;
        n.walk(&mut |c| {
            brushed = brushed || paints(c) || shown_symbol_art_holds(symbols, c, "live brush paint", &paints);
        });
        return brushed;
    }
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            let found = || symbols.measure_art(symbol, |art| if draws_live_brushes(symbols, art) { 1.0 } else { 0.0 });
            symbols.measured_width("live brushes", symbol, found).is_some_and(|b| b > 0.0)
        }
        _ => n.children().is_some_and(|members| members.iter().any(|c| draws_live_brushes(symbols, c))),
    }
}

/// Does [`live_brush_bounds`] measure `n` as one: is it a live object, or a group, layer or symbol instance
/// with effects of its own?
pub(super) fn draws_as_live(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => true,
        NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::SymbolInstance { .. } => has_object_fx(n),
        _ => false,
    }
}

/// The bounds of `n`, a live object with brushed strokes or an object whose own effects draw one
/// ([`draws_live_brushes`]), when `work` asks for its letters: what `n` paints with each brushed
/// stroke measured by its width, and the brush art of those strokes. `None` for other objects, and
/// where the room that culling leaves for brush art stays: where an effect in `n` paints by the size
/// of a box that has that room ([`sizes_image`]), around placed documents, and when some of the brush
/// art is not made ([`made_brush_art_bounds_with`]).
fn live_brush_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Option<Rect>> {
    if !draws_as_live(n) || !work.letters.get() || framed(n) || !draws_live_brushes(symbols, n) {
        return None;
    }
    let art = counted_brush_art(symbols, &Default::default(), n)?;
    keep_live_brush_art(n, art);
    let symbols = boxes_beside_brush_art(symbols, n);
    let bare = crate::brush_fx::without_brush_art(|| cull_bounds_in(&symbols, n, after_reshape, false, painted_results, work));
    Some(craft_geom::union_opt(bare, art))
}

/// The bounds of the brush art in `n`, with the objects made for it taken from the count of
/// [`sharing_live_brushes`]. `None` where the room that culling leaves for brush art stays
/// ([`live_brush_bounds`]).
fn counted_brush_art(symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> Option<Option<Rect>> {
    let keeps_room = |c: &Node| sizes_image(c) || matches!(c.kind, NodeKind::PlacedDocument(_));
    let mut kept = false;
    n.walk(&mut |c| {
        kept = kept || keeps_room(c) || shown_symbol_art_holds(symbols, c, "live brush room", &keeps_room);
    });
    if kept {
        return None;
    }
    let left = std::cell::Cell::new(LIVE_BRUSHES_LEFT.get()?);
    let art = made_brush_art_bounds_with(symbols, brushes, n, &left);
    LIVE_BRUSHES_LEFT.set(Some(left.get()));
    art
}

/// New boxes for the document of `symbols`, to measure what `n` draws besides its brush art once all of
/// that is made ([`counted_brush_art`]): [`crate::brush_fx::without_brush_art`] measures with them. A
/// brushed stroke does not draw its line, so they leave no room for the miter spikes of that line
/// ([`SymbolBoxes::beside_brush_art`]), unless something in `n` can draw such a line
/// ([`can_draw_brushed_lines`]). `symbols` may have kept measures of symbol art with room for brush art.
pub(crate) fn boxes_beside_brush_art<'d>(symbols: &SymbolBoxes<'d>, n: &Node) -> SymbolBoxes<'d> {
    let own = symbols.unmeasured();
    if can_draw_brushed_lines(symbols, n) { own } else { own.beside_brush_art() }
}

/// Can an object in `n`, or in the art of the symbols it shows, draw the line of a brushed stroke: a stroke
/// whose brush the document lacks, one that an effect reshapes or paints in another way, or a step of a
/// blend between brushed keys and keys with plain strokes? Strokes without a paint count, as a symbol
/// instance can paint them.
fn can_draw_brushed_lines(symbols: &SymbolBoxes, n: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    fn strokes(n: &Node) -> impl Iterator<Item = &vectorcraft_doc::StrokeLayer> {
        n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None })
    }
    let plain_key = |key: &Node| {
        let plain = |c: &Node| strokes(c).any(|s| s.brush.is_none());
        key.try_walk(&mut |c| if plain(c) { Break(()) } else { Continue(()) }).is_break()
    };
    let draws_line = |c: &Node| {
        let lost = strokes(c).any(|s| s.brush.is_some() && !vectorcraft_brush::draws_with_brush(symbols, s));
        let reshaped = || effects::has_geometry(&c.appearance.effects) || c.appearance.items.iter().any(|i| effects::has_geometry(item_effects(i)));
        lost || reshaped()
            || effects::has_painted_effects(c)
            || matches!(&c.kind, NodeKind::Blend { children, .. } if children.iter().any(|key| plain_key(key)))
    };
    let found = |c: &Node| draws_line(c) || shown_symbol_art_holds(symbols, c, "brushed lines", &draws_line);
    n.try_walk(&mut |c| if found(c) { Break(()) } else { Continue(()) }).is_break()
}

/// Is `n`, or an object in it, an instance of a symbol whose art draws a brushed stroke? As in
/// [`draws_live_brushes`], art in a clip does not count, and the answer is false while
/// [`crate::brush_fx::without_brush_art`] measures.
fn shows_brushed_symbols(symbols: &SymbolBoxes, n: &Node) -> bool {
    if crate::brush_fx::leaves_brush_art_out() || clips_art(n) {
        return false;
    }
    match &n.kind {
        NodeKind::SymbolInstance { .. } => crate::brush_fx::edge_pad(symbols, n) > 0.0,
        _ => n.children().is_some_and(|members| members.iter().any(|c| shows_brushed_symbols(symbols, c))),
    }
}

/// The bounds of the brush art in `n`, when `n` draws the brushed strokes of a blend, envelope, repeat or
/// Intertwine group with effects ([`draws_live_brushes`]) or of a symbol instance
/// ([`shows_brushed_symbols`]) and all of its brush art is made ([`counted_brush_art`]). What `n` draws
/// is then this art and `n` with each brushed stroke measured by its width
/// ([`crate::brush_fx::without_brush_art`]). `None` for other objects, in Outline view, where the room
/// for brush art stays, and when `n`, an object in it or the art of a symbol it shows is [`framed`] or a
/// template layer that the measurement counts. Call it in [`sharing_live_brushes`].
pub(crate) fn made_live_brush_art(symbols: &SymbolBoxes, n: &Node) -> Option<Option<Rect>> {
    made_live_brush_art_with(symbols, &Default::default(), n)
}

/// [`made_live_brush_art`], with `brushes` to look up the brushes of the document of `symbols`.
pub(crate) fn made_live_brush_art_with(symbols: &SymbolBoxes, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> Option<Option<Rect>> {
    if outline_view() || !(draws_live_brushes(symbols, n) || shows_brushed_symbols(symbols, n)) {
        return None;
    }
    // The made art leaves out template layers.
    let counts_templates = ViewItems::now().is_none_or(|items| !items.templates);
    if counts_templates && holds_view_items(symbols, n, ViewItems { templates: true, guides: false }) {
        return None;
    }
    let mut frames = false;
    n.walk(&mut |c| frames = frames || framed(c) || shown_symbol_art_holds(symbols, c, "framed art", &framed));
    if frames { None } else { counted_brush_art(symbols, brushes, n) }
}

/// [`made_live_brush_art`] of `n` with the objects made for it taken from the budget of `work`, and none
/// taken when it gives `None`. Call it in [`sharing_live_brushes`], whose count stays as it is.
pub(crate) fn made_live_brush_art_within(symbols: &SymbolBoxes, n: &Node, work: BrushWork) -> Option<Option<Rect>> {
    let around = LIVE_BRUSHES_LEFT.replace(Some(work.left.get()));
    let art = made_live_brush_art_with(symbols, work.brushes, n);
    let after = LIVE_BRUSHES_LEFT.replace(around);
    if art.is_some() {
        work.left.set(after.unwrap_or(0));
    }
    art
}

/// [`made_live_brush_art`] of `n` without the view `items` in it.
pub(crate) fn made_live_brush_art_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Option<Rect>> {
    measured_without(symbols, n, items, made_live_brush_art)
}

/// Does the room that culling leaves for the brush art in `n` ([`crate::brush_fx::cull_bounds`]) hold all
/// that `n` draws, and does `n` have such art? Only paths, images, radial, grid and mirror repeats, groups
/// and symbol instances without a clip or a visible effect count, in `n` and in the art of the symbols it
/// shows. The rest can draw brush art past that room: a step of a blend can draw the brush of one key
/// with a stroke that the other key widens, a Repeater can distort its copies, and effects, clips,
/// envelopes, type and placed documents change or add art. So can a brush whose own art has them
/// ([`brush_art_is_plain`]).
pub(crate) fn brush_room_holds(symbols: &SymbolBoxes, n: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    if !matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::SymbolInstance { .. })
        || !crate::brush_fx::measures_brushes(symbols, n)
    {
        return false;
    }
    let past_room = |c: &Node| {
        let kind = match &c.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => true,
            NodeKind::Repeat(r) => !matches!(r.kind, vectorcraft_doc::RepeatKind::Repeater(_)),
            NodeKind::Group { .. } | NodeKind::Layer { .. } => !clips_art(c),
            _ => false,
        };
        !kind || !has_no_effects(c) || !brush_art_is_plain(symbols, c)
    };
    n.try_walk(&mut |c| {
        if past_room(c) || shown_symbol_art_holds(symbols, c, "art past brush room", &past_room) { Break(()) } else { Continue(()) }
    })
    .is_continue()
}

/// Is `n` without visible effects, on the object and on its fills and strokes, and no compound shape?
fn has_no_effects(n: &Node) -> bool {
    let on_items = || n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible));
    !has_visible_effects(n) && !effects::has_pathfinder(n) && !n.is_compound_shape() && !on_items()
}

/// Is the art of the brushes that the strokes of `n` name made of paths alone, in groups that do not
/// clip, without effects and without brushed strokes? A brush drawn with ink alone has no art, so its
/// strokes count. A brush of a placed file does not. Each brush is looked at once for `symbols`.
fn brush_art_is_plain(symbols: &SymbolBoxes, n: &Node) -> bool {
    let plain = |c: &Node| {
        let paths = matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { clip: false, .. });
        paths && has_no_effects(c) && !vectorcraft_brush::has_brush(c)
    };
    let holds_other = |art: &Node| {
        let mut other = false;
        art.walk(&mut |c| other = other || !plain(c));
        other
    };
    n.appearance.items.iter().all(|item| {
        let AppearanceItem::Stroke(stroke) = item else { return true };
        let Some(name) = stroke.brush.as_deref() else { return true };
        let look = || {
            // One lookup for all brushes, as it reads the document's whole brush library.
            let brushes = vectorcraft_brush::BrushLookup::of(symbols);
            brushes.stroke(symbols.document(), stroke).is_none_or(|brush| !brush.art().into_iter().any(holds_other))
        };
        stroke.brush_placement.is_none() && *symbols.kept("plain brush art", name, look)
    })
}

/// Is `n` drawn as crop marks, a halftone or 3D art, which are made around or from the object and not
/// from its pieces?
fn framed(n: &Node) -> bool {
    effects::has_crop_marks(n)
        || effects::has_vector_bevel(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
}

/// [`cull_bounds`] with room for the brush art of the members of the groups and layers in `n`, each
/// member measured as [`crate::brush_fx::cull_bounds`] measures it. The room for `n`'s own brushed
/// strokes is left to the caller.
pub(crate) fn brushed_cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    cull_bounds_in(symbols, n, true, true, false, &OutputWork::new(OUTPUT_PLACEMENTS))
}

/// [`cull_bounds_in`] of `c`, a member of a group or layer; with `brush`, grown by the room its
/// brushed strokes leave for brush art, as [`crate::brush_fx::cull_bounds`] measures it. A hidden
/// member is measured as [`measuring_left_out`] measures it. `None` for a view item that the
/// measurement on this thread leaves out ([`ViewItems::leave_out`]).
fn member_cull_bounds(symbols: &SymbolBoxes, c: &Node, after_reshape: bool, brush: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    if ViewItems::leave_out(c) {
        return None;
    }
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
        && !effects::has_vector_bevel(n)
        && !effects::addons::halftone::has_halftone(n)
        && !effects::has_container_appearance(n)
        && !has_fx(n)
        && !has_object_fx(n);
    plain.then(|| {
        let b = visual()?;
        let a = live_content_reach(symbols, n, true, TypeArt::Live);
        Some(b.inflate(a, a))
    })
}

/// [`cull_bounds`] of `n` without the room culling leaves for the farthest a miter could reach:
/// strokes are measured by the spikes and corners they draw ([`visual_bounds_in`],
/// [`own_drawn_box`]), in the live objects and symbol art in `n` too. Hidden members count, as they
/// do in [`cull_bounds`]. The stroke of a clipping path that an effect reshapes, a stroke with a
/// geometry effect of its own and the dots of a Vector Halftone keep their room.
fn unspiked_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    cull_bounds_in(symbols, n, true, false, false, &OutputWork::measuring(true))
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
/// for output measurement, and says whether to leave culling's room ([`unspiked_bounds`]). A hidden
/// member, guide or template is measured as [`measuring_left_out`] measures it.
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

/// The bounds of `n`, which has a Vector Halftone: those of the object it samples, as `held` measures
/// them, as far as its dots reach past it, with the area its inverted dots fill. With `drawn`, both are
/// of the dots that are drawn.
fn halftone_cull_bounds(symbols: &SymbolBoxes, n: &Node, drawn: bool, held: impl Fn(&Node) -> Option<Rect>) -> Option<Rect> {
    use effects::addons::halftone::{Halftone, most_reach};
    let inverted = match drawn.then(|| inverted_dots(symbols, n, true)).flatten() {
        Some(InvertedDots::Everywhere(area)) => {
            let reach = Halftone::of(n).map_or(0.0, |h| h.unclipped_dot_reach());
            return Some(area.inflate(reach, reach));
        }
        Some(InvertedDots::InOutline(area)) => Some(area),
        None => None,
    };
    let reach = if drawn { dots_reach(symbols, n) } else { most_reach(n) };
    let art = effects::addons::halftone::split(n).0;
    let dots = drawn.then(|| measured_as_dots(symbols, n, |symbols| unspiked_bounds(symbols, &art))).flatten();
    let b = dots.unwrap_or_else(|| held(&art)).map(|b| b.inflate(reach, reach));
    craft_geom::union_opt(b, inverted)
}

/// [`cull_bounds_in`] of `n`, a group or layer with an appearance of its own: its evaluated art, and as
/// far as its raster effects reach past that.
fn container_cull_bounds(
    symbols: &SymbolBoxes,
    n: &Node,
    after_reshape: bool,
    brush: bool,
    painted_results: bool,
    work: &OutputWork,
) -> Option<Rect> {
    // Source IDs identify nested operations after geometry has removed their effects.
    // Viewport measurements keep their unpainted result geometry.
    let mut art = effects::measuring_three_d_members(|| effects::drawn_container(Some(symbols.document()), n));
    if painted_results && let Some(art) = art.as_mut() {
        crate::bounds::retain_painted_results(symbols.document(), n, art);
    }
    let art = art.as_ref().unwrap_or(n);
    let painted_results = painted_results && !crate::bounds::needs_result_source(art);
    let filter_results = painted_results && effects::has_pathfinder(n);
    let b = if art.clips() {
        match letters_clip_bounds(symbols, art, after_reshape, painted_results, work) {
            Some(b) => b,
            None => {
                let b = if work.drawn { clipped_visual_bounds(symbols, art) } else { art.visual_bounds_with(symbols) };
                b.map(|b| with_clip_region(symbols, art, b, work.drawn))
            }
        }
    } else {
        art.children()?
            .iter()
            .skip(work.originals_left_out(art))
            .filter(|c| !filter_results || crate::bounds::result_piece_paints(c))
            .fold(None, |acc, c| craft_geom::union_opt(acc, member_cull_bounds(symbols, c, after_reshape, brush, painted_results, work)))
    }?;
    let o = outset(symbols, &effects::raster_effects_of(&effects::drawn_outer_effects(n, art), n.id.0), b);
    Some(b.inflate(o, o))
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
    // A group, layer, live object or symbol instance whose Rasterize image its Transform effects place is
    // measured in those places: the arms below measure the art that the Transform effects move.
    if (is_container(n) || vectorcraft_doc::live::is_live(n) || matches!(n.kind, NodeKind::SymbolInstance { .. }))
        && stages_art(n)
        && let Some(b) = staged_cull_bounds(symbols, n, &|stage| cull_bounds_in(symbols, stage, after_reshape, brush, painted_results, work))
    {
        return b;
    }
    let special = live_brush_bounds(symbols, n, after_reshape, painted_results, work);
    if let Some(b) = special.or_else(|| past_crop_bounds(symbols, n, after_reshape, painted_results, work)) {
        return b;
    }
    let inner = |c: &Node| cull_bounds_in(symbols, c, after_reshape, false, painted_results, work);
    let member = |c: &Node| member_cull_bounds(symbols, c, after_reshape, brush, painted_results, work);
    // The art that a group's or layer's crop marks or Vector Halftone draw holds its members. The
    // caller leaves the room for an object's own brushed strokes.
    let held = |art: &Node| cull_bounds_in(symbols, art, after_reshape, brush && is_container(n), painted_results, work);
    if work.drawn
        && ViewItems::now().is_some()
        && !framed(n)
        && let Some(b) = pieces_without_view_items(symbols, n, &member)
    {
        return b.map(|b| with_own_raster_reach(symbols, n, b));
    }
    match &n.kind {
        // The object and its crop marks.
        _ if effects::has_outer_crop_marks(n) => effects::crop_marks_art(Some(symbols.document()), n).and_then(|art| held(&art)),
        // Vector Bevel: the object itself plus its outward reach when `direction == "outside"`.
        _ if effects::has_vector_bevel(n) => {
            let reach = effects::vector_bevel::reach(n);
            let art = effects::vector_bevel::split(n).0;
            held(&art).map(|b| b.inflate(reach, reach))
        }
        // The object Vector Halftone samples, and as far as its dots reach past it.
        _ if effects::addons::halftone::has_halftone(n) => halftone_cull_bounds(symbols, n, work.drawn, held),
        // A 3D effect's art, as the renderer draws it, and the raster effects' reach: the solid of
        // type or of a group's members reaches past the letters or members the arms below measure.
        _ if (effects::has_revolve(n) || effects::has_solid(n))
            && let Some(ThreeDBounds { bounds, around }) = three_d_bounds(symbols, n) =>
        {
            let around = around.as_deref().unwrap_or_else(|| effects::outer_effects(n));
            bounds.map(|b| with_reach_around(symbols, around, n.id, b))
        }
        // The evaluated art (its fills, strokes and geometry effects) and the raster effects' reach.
        _ if effects::has_container_appearance(n) => container_cull_bounds(symbols, n, after_reshape, brush, painted_results, work),
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
            // Inherited knockout can be on when measuring a subtree on its own.
            let can_ignore_clear = effects::requires_whole_effects()
                && !outline_view()
                && !n.knocks_out(true)
                && !has_object_fx(n)
                && !effects::has_pathfinder(n)
                && n.extras().shaper.is_none();
            let members = children.iter().skip(work.originals_left_out(n)).fold(None, |acc, c| {
                let bounds = if can_ignore_clear && c.opacity <= 0.0 { effects::measuring_effects(|| member(c)) } else { member(c) };
                craft_geom::union_opt(acc, bounds)
            });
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
        // A clipping layer whose Pathfinder effect replaces its members draws the effect's result without its clip: the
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
                && (symbol_art_is(symbols, "output art", symbol, crate::node_checks::holds_output_art)
                    || symbols.symbol(symbol).is_some()
                        && work.letters.get()
                        && (draws_type(symbols, n) || draws_live_brushes(symbols, n) || draws_plain_live_paths(symbols, n))) =>
        {
            let fallback = || cull_bounds_in(symbols, n, after_reshape, brush, false, work);
            // Nesting limits do not bound a branching symbol graph. Share a placement budget
            // across this output traversal; viewport bounds conservatively include all result
            // geometry on exhaustion and use the existing symbol reach caches.
            let Some(left) = work.remaining.get().checked_sub(1) else { return fallback() };
            work.remaining.set(left);
            symbols
                .measure_art(symbol, |source| {
                    let has_effects = has_object_fx(n);
                    // An instance without effects draws the symbol's art as it is.
                    if work.letters.get() && !has_effects {
                        let Some(mut art) = symbols.document().place_symbol_art(symbol, &dynamic_art(source, n), *xf) else { return fallback() };
                        art.visible = true;
                        return inner(&art);
                    }
                    // Effects that draw the symbol's members keep type that places its own image live.
                    let make = if has_effects { effects::instance_as_drawn } else { effects::instance_as_art };
                    effects::measuring_three_d_members(|| make(Some(symbols.document()), n, Some(&dynamic_art(source, n))))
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
            // The effects in the file's art reach as far as the placement scales them. Past the limit for the
            // copies of its grids, the extent of the file's art stands for them.
            let Some(source) = effects::placed_art_as_drawn(symbols.document(), n, p, &work.copies) else {
                let outer = work.by_extent.replace(true);
                let bounds = placed_fallback_bounds(symbols, n, p, after_reshape, brush, work);
                work.by_extent.set(outer);
                return bounds;
            };
            if source.is_empty() {
                cull_bounds_in(symbols, n, after_reshape, brush, false, work)
            } else if has_object_fx(n) {
                match effects::measuring_three_d_members(|| effects::reshape(Some(symbols.document()), n, None)) {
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
        NodeKind::PlacedDocument(p) if work.counts_by_extent() => placed_fallback_bounds(symbols, n, p, after_reshape, brush, work),
        NodeKind::SymbolInstance { .. } if work.counts_by_extent() => symbol_fallback_bounds(symbols, n, after_reshape, brush, work),
        _ if has_fx(n) => visual_bounds_in(symbols, n, work.drawn),
        _ if stages_art(n)
            && let Some(b) = staged_cull_bounds(symbols, n, &|n| cull_bounds_in(symbols, n, after_reshape, brush, painted_results, work)) =>
        {
            b
        }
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
            let culls = !work.drawn;
            let a = art_effects_reach(symbols, n, culls).max(placed_type_reach_in(symbols, n, culls));
            Some(b.inflate(a, a))
        }
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } if work.drawn => {
            let shown = plain_shape_bounds(symbols, n, Some(TypeArt::Live));
            craft_geom::union_opt(shown, whole_clip_bounds(symbols, n, &|c| unspiked_bounds(symbols, c)))
        }
        // A spine can rotate a blend's keys and steps past their unrotated visual bounds.
        NodeKind::Blend { .. } => {
            let b = n.reach_bounds_with(symbols).map(|b| {
                let a = live_content_reach(symbols, n, true, TypeArt::Live);
                b.inflate(a, a)
            });
            craft_geom::union_opt(b, placed_live_effect_bounds(symbols, n))
        }
        // Repeat instances are placed, and an envelope's art is bent, before their geometry effects run.
        NodeKind::Repeat(_) | NodeKind::Envelope { .. } => {
            let b = n.visual_bounds_with(symbols).map(|b| {
                let a = live_content_reach(symbols, n, true, TypeArt::Live);
                b.inflate(a, a)
            });
            craft_geom::union_opt(b, placed_live_effect_bounds(symbols, n))
        }
        NodeKind::Intertwine { .. } => craft_geom::union_opt(plain_cull_bounds_in(symbols, n, false), placed_live_effect_bounds(symbols, n)),
        _ => shown_bounds(symbols, n, after_reshape, painted_results, work),
    }
}

/// How far `n`, an object that [`stages_art`] finds, reaches with its Rasterize image in the places that the Transform
/// effects after it put it in ([`rasterize_stage`]), with the raster effects that paint around them
/// ([`effects::placed_image_group`]); `measure` measures the object in the image, or the group.
/// `None` when no Transform effect places an image of `n`.
fn staged_cull_bounds(symbols: &SymbolBoxes, n: &Node, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Option<Rect>> {
    if let Some(group) = effects::placed_image_group(n) {
        return Some(measure(&group));
    }
    let (stage, maps) = rasterize_stage(symbols.document(), n)?;
    Some(measure(&stage).and_then(|b| staged_reach(&maps, b)))
}

/// What type, or a live object that draws some, paints, when `work` asks for its letters: the union
/// of the outlines of its glyphs, underlines and strikethroughs, each with the joins, caps and miter
/// limit of its strokes, of its inline graphics and color glyphs, and of its type path when that is
/// painted or has Crop Marks. A blend, envelope or repeat is measured by the art it draws, and an
/// Intertwine group by its members. Unpainted letters count by their outlines, as unpainted paths do,
/// and blank type paints nothing (`Some(None)`). `None` for other objects, without `work.letters`, and
/// when a limit leaves some of the art out.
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
        if !crate::brush_fx::leaves_brush_art_out() && vectorcraft_brush::has_brush(c) && !has_fx(c) && painted_cull_bounds(symbols, c).is_none() {
            let art = vectorcraft_brush::without_counting_cuts(|| vectorcraft_brush::expand(doc, c));
            let brushed = art.and_then(|art| art.visual_bounds_with(symbols));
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
            // The outlines leave out a frame that only its Crop Marks draw.
            let marked = n.type_path_shape().filter(|frame| effects::has_crop_marks(frame) && !effects::has_painted_type_frame(n));
            let around = marked.iter().fold(images, add);
            Some(art.children()?.iter().fold(around, |acc, c| add(acc, c)))
        }
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) if draws_type(symbols, n) => {
            let art = effects::expand_live_for_drawing(Some(doc), n);
            (!art.is_empty()).then(|| art.iter().fold(None, add))
        }
        _ if plain_live_paths(n) => {
            let mut left = LIVE_BRUSHES_LEFT.get()?;
            let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, || {
                let art = effects::expand_live_for_drawing(Some(doc), n);
                let used = art.iter().map(Node::count_with_masks).sum();
                (art, used)
            });
            LIVE_BRUSHES_LEFT.set(Some(left));
            let (art, _) = made?;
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
    let layout = vectorcraft_text::laid_out(&resolved);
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
        count_images_around(&mut art, n);
        doc.inline_placement(name, resolved.xf * placed.xf).place(&mut art);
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
    let clip = n.clipping_path().filter(|c| c.visible)?;
    let mut holds_type = false;
    clip.walk(&mut |c| holds_type |= matches!(c.kind, NodeKind::Text(_)));
    if !holds_type {
        return None;
    }
    let region = clip_region_box(clip);
    let paint = clip.clip_paint();
    Some(
        [paint.background, paint.stroke]
            .iter()
            .flatten()
            .filter(|p| p.visible)
            .fold(region, |acc, p| craft_geom::union_opt(acc, member_cull_bounds(symbols, p, after_reshape, true, painted_results, work))),
    )
}

/// [`plain_cull_bounds_in`] of `n`, or [`letters_clip_bounds`] where it measures `n`.
fn shown_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    letters_clip_bounds(symbols, n, after_reshape, painted_results, work).unwrap_or_else(|| plain_cull_bounds_in(symbols, n, work.drawn))
}

/// The existing geometry and object-effect route, also retained in conservative external-art
/// fallback so an extent proxy cannot discard the exact reach of an object's own effects. The art made
/// of the symbol instances in it, and in all that is measured for it, keeps to one limit
/// ([`effects::SharedSymbolArt`]): an instance past the limit is measured by the reach kept for its
/// symbol.
fn object_cull_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Rect> {
    let _shared = effects::SharedSymbolArt::enter();
    let symbol = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbols.symbol(symbol).map(|s| dynamic_art(&s.art, n)),
        _ => None,
    };
    let reshaped = effects::measuring_three_d_members(|| effects::reshape(Some(symbols.document()), n, symbol.as_ref()));
    // Reshaped art holds type as outlines with their strokes, which need no room for miters.
    let culls = !work.drawn && !(work.letters.get() && reshaped.is_some());
    // Copies that each carry the raster effects listed before their Transform effect reach
    // as far as each copy's raster effects paint, and the raster effects after it spread
    // them all: the art and each copy in it are groups with those raster effects, measured
    // with their reach ([`effects::has_container_appearance`]). That holds the effects in what a
    // live object shows too, and the objects in its copies leave the room for their brush art.
    if effects::copies_carry_raster(n)
        && let Some(r) = &reshaped
    {
        return cull_bounds_in(symbols, r, after_reshape, vectorcraft_doc::live::is_live(n), painted_results, work);
    }
    // Its art as it is, the effects inside it included, under the object's own raster effects.
    if reshaped.is_none()
        && let Some(b) = letters_bounds(symbols, n, after_reshape, painted_results, work)
    {
        return b.map(|b| with_own_raster_reach(symbols, n, b));
    }
    let b = match &reshaped {
        Some(r) if has_instance_row_effects(n) => instance_piece_bounds(symbols, r, work.drawn),
        Some(r) if matches!(n.kind, NodeKind::Text(_)) || (matches!(n.kind, NodeKind::Image(_)) && !r.clips()) => r
            .children()
            .into_iter()
            .flatten()
            .fold(None, |acc, c| craft_geom::union_opt(acc, cull_bounds_in(symbols, c, after_reshape, false, painted_results, work))),
        Some(r) => r.visual_bounds_with(symbols),
        None => None,
    };
    let unreshaped = || {
        if !work.drawn {
            return own_box(symbols, n);
        }
        let own = effects::measuring_effects(|| own_drawn_box(symbols, n));
        let own = craft_geom::union_opt(own, placed_drawn_bounds(symbols, n, TypeArt::Live));
        craft_geom::union_opt(own, whole_clip_bounds(symbols, n, &|c| unspiked_bounds(symbols, c)))
    };
    // Blank type still paints nothing once its geometry effects ran.
    let blank = work.letters.get() && reshaped.is_some() && matches!(n.kind, NodeKind::Text(_));
    let b = if blank { b } else { b.or_else(unreshaped) }?;
    let a = match &reshaped {
        Some(r) if after_reshape => reshaped_art_effects_reach(symbols, n, r, culls),
        _ => outlined_art_effects_reach(symbols, n, culls, TypeArt::Live),
    };
    let letters = match &reshaped {
        // The reshaped art draws its type as outlines, except the type in the symbol instances in it.
        Some(r) if !culls => placed_type_reach_in(symbols, r, false),
        _ if !culls || matches!(n.kind, NodeKind::SymbolInstance { .. }) => placed_type_reach_in(symbols, n, culls),
        _ => 0.0,
    };
    let a = a.max(letters);
    let a = a.max(live_content_reach(symbols, n, culls, TypeArt::Live));
    let member = |c: &Node| cull_bounds_in(symbols, c, after_reshape, false, painted_results, work);
    let b = grown_by_content(n, reshaped.as_ref(), b, a, member);
    // The reshaped art of a live object keeps the layers in it, and one whose Preview is off draws
    // the members of its clips whole ([`whole_clip_bounds`]). A clipped Repeater still clips them in
    // Preview.
    let shows_past = |r: &Node| vectorcraft_doc::live::is_live(n) && (!r.clips() || draws_in_outline()) && draws_clips_whole(symbols, n);
    let whole = reshaped
        .as_ref()
        .filter(|r| shows_past(r))
        .and_then(|r| r.children().into_iter().flatten().fold(None, |acc, c| craft_geom::union_opt(acc, member(c))));
    let b = whole.map_or(b, |w| b.union(w));
    // [`drawn_bounds`] grows the layout box of such type, which its outlines can lie inside.
    let rows = if outlined_for_rows(n) && !work.letters.get() { drawn_bounds(symbols, n) } else { None };
    let b = rows.map_or(b, |r| b.union(r));
    Some(with_own_raster_reach(symbols, n, b))
}

/// Conservative loaded-file bounds shared by exhausted output placements with the same images around
/// them. The cache lives only for this measurement, so later reads, font changes and plug-in changes
/// measure afresh.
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
    let mounted = symbols.document().mounted_placement(&prepared);
    let Some(read) = mounted
        .filter(|read| read.replaced_art().is_some())
        .cloned()
        .or_else(|| vectorcraft_doc::placed_document::read_cached(&prepared))
        .or_else(|| mounted.cloned())
    else {
        return fallback();
    };
    let Some(map) = p.art_xf(read.frame) else { return fallback() };
    let letters = work.letters.get();
    let bare = crate::brush_fx::leaves_brush_art_out();
    let (source, placement) = (Arc::as_ptr(&read) as usize, prepared.key.clone());
    let key = PlacedExtentKey { source, placement, depth, images_around: images_around(n), after_reshape, brush, letters, bare };
    let cached = work.placed.borrow().get(&key).filter(|entry| Arc::ptr_eq(&entry.source, &read)).map(|entry| entry.bounds);
    let extent = cached.unwrap_or_else(|| {
        work.depth.set(depth + 1);
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
        // Native art keeps its own symbols and fonts. Only nested file lookups use the
        // resource prefix under which export preparation read those files. Art that a prepared
        // document replaced names the resources and nested files of that document.
        let replaced = read.replaced_art();
        let prefix = match replaced {
            Some(_) => String::new(),
            None => symbols.document().placed_prefix_of(&prepared.key, &read),
        };
        let previous = work.placed_prefix.replace(prefix);
        let counted = vectorcraft_doc::symbol_overrides::shared_art_in_images(read.shown_art(), n);
        let art = counted.as_ref().unwrap_or_else(|| read.shown_art());
        let b = match replaced {
            Some(_) => cull_bounds_in(symbols, art, after_reshape, brush, false, work),
            None => cull_bounds_in(&read.doc.symbol_boxes(), art, after_reshape, brush, false, work),
        };
        work.placed_prefix.replace(previous);
        work.depth.set(depth);
        work.placed.borrow_mut().insert(key, PlacedExtent { source: read.clone(), bounds: b });
        b
    });
    let loaded = extent.map(|b| map.transform_rect_bbox(b));
    let bounds = craft_geom::union_opt(frame, loaded)?;
    placement_extent_bounds(symbols, n, bounds, after_reshape, work)
}

/// [`vectorcraft_doc::symbol_overrides::counts_images`] of the art of the symbol named `symbol`, shown
/// by `n`. The art is searched once for `symbols`.
pub(super) fn symbol_counts_images(symbols: &SymbolBoxes, symbol: &str, n: &Node) -> bool {
    use vectorcraft_doc::symbol_overrides::{counts_images_when, holds_image_places};
    let found = || symbols.measure_art(symbol, |art| if holds_image_places(art) { 1.0 } else { 0.0 });
    counts_images_when(n, || symbols.measured_width("image places", symbol, found).is_some_and(|w| w > 0.0))
}

/// Symbol fallback keeps loaded placements in its art too. Unmodified instances share native
/// source bounds; overrides, scaled art strokes and the images around an instance whose art can place
/// images keep separate measurements. Each placement maps those bounds afresh.
fn symbol_fallback_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, brush: bool, work: &OutputWork) -> Option<Rect> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let reach = art_effects_reach(symbols, n, true).max(placed_type_reach(symbols, n));
    let frame = n.visual_bounds_with(symbols).map(|b| b.inflate(reach, reach));
    let sliced = symbols
        .document()
        .symbol_nine_slice(symbol)
        .zip(symbols.art_bounds(symbol))
        .and_then(|(guides, art)| vectorcraft_doc::NineSliceMap::new(guides, art, symbols.document().symbol_natural_xf(symbol), *xf));
    let extent = symbols
        .measure_art(symbol, |source| {
            let counts = symbol_counts_images(symbols, symbol, n);
            let changed = !n.extras().symbol_overrides.is_empty() || vectorcraft_doc::symbol_overrides::scales_art_strokes(n) || counts;
            let extras = n.extras();
            let (draws, images) = extras.image_marks.as_deref().filter(|_| counts).map_or((1, 0), |marks| (marks.draws, marks.images));
            let key = SymbolExtentKey {
                document: std::ptr::from_ref(symbols.document()),
                source: Arc::as_ptr(source),
                instance: changed.then_some(n.id),
                shown_by: (n.art_stroke_scale().to_bits(), draws, images),
                placed_depth: work.depth.get(),
                placed_prefix: work.placed_prefix.borrow().clone(),
                after_reshape,
                brush,
                letters: work.letters.get(),
                bare: crate::brush_fx::leaves_brush_art_out(),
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

/// Does the art of the symbol named `name`, or of a symbol it shows, hold a placed document whose file's
/// art draws past its box ([`crate::placed_document::painted_past_crop`])? None does in Outline view.
fn draws_past_crop(symbols: &SymbolBoxes, name: &str) -> bool {
    let doc = symbols.document();
    // The answer for Preview is kept for `symbols`, which an outline frame can use too.
    if crate::placed_document::LayerMode::now().is_some_and(|m| m.outline) {
        return false;
    }
    let past = |c: &Node| matches!(&c.kind, NodeKind::PlacedDocument(p) if crate::placed_document::painted_past_crop(doc, p).is_some());
    !doc.images.is_empty() && symbol_art_holds(symbols, name, "past crop", &past)
}

/// What culling leaves for placed document `n` whose file's art draws past its box
/// ([`crate::placed_document::painted_past_crop`]), with the reach of its own effects. `None` for other
/// objects, for one whose effect draws other art, which is measured by that art, and in the measures of
/// output, which look at the art itself.
fn past_crop_bounds(symbols: &SymbolBoxes, n: &Node, after_reshape: bool, painted_results: bool, work: &OutputWork) -> Option<Option<Rect>> {
    let NodeKind::PlacedDocument(p) = &n.kind else { return None };
    let other_art = effects::has_outer_crop_marks(n)
        || effects::has_vector_bevel(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::has_revolve(n)
        || effects::has_solid(n);
    if painted_results || work.drawn || work.letters.get() || other_art {
        return None;
    }
    let past = crate::placed_document::painted_past_crop(symbols.document(), p)?;
    let bounds = plain_cull_bounds(symbols, n).map_or(past, |b| b.union(past));
    Some(placement_extent_bounds(symbols, n, bounds, after_reshape, work))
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
    plain_cull_bounds_in(symbols, n, false)
}

/// [`plain_cull_bounds`], and with `drawn` without the room for miter spikes that the strokes of
/// the type in `n` do not have ([`own_drawn_box`]) and without the place that geometry effects move a
/// clipping path from ([`clipped_visual_bounds`]).
fn plain_cull_bounds_in(symbols: &SymbolBoxes, n: &Node, drawn: bool) -> Option<Rect> {
    let b = if drawn { clipped_visual_bounds(symbols, n) } else { n.visual_bounds_with(symbols) }?;
    let b = match &n.kind {
        NodeKind::Text(_) if drawn => return effects::measuring_effects(|| own_drawn_box(symbols, n)),
        NodeKind::Text(t) => {
            let text = craft_geom::union_opt(Some(b), glyphs_box(symbols, t, n.appearance.outset()));
            let path = n.type_path_shape().and_then(|p| crate::brush_fx::cull_bounds(symbols, &p));
            craft_geom::union_opt(text, path).unwrap_or(b)
        }
        _ => with_clip_region(symbols, n, b, drawn),
    };
    let a = live_content_reach(symbols, n, !drawn, TypeArt::Live);
    Some(b.inflate(a, a))
}

/// `b`, the visual bounds of `n`, grown to the region a clip group's or clipping layer's clipping
/// path clips to when geometry effects in it move or grow that region ([`effects::clip_outline`])
/// past its plain shape, and to where its stroke with effects and unclipped frame background paint,
/// with room for the glyphs of clipping type and their strokes ([`type_reach_past`]), or with `drawn`
/// to the letters it draws ([`letters_reach`]), and its underline and strikethrough bars that a stroke
/// paints ([`effects::clipping_type`]). With `drawn` the stroke and the background have no room for
/// miter spikes they do not draw ([`unspiked_bounds`]), unless brushes or live-effect plug-ins paint
/// them. Other objects keep `b`.
fn with_clip_region(symbols: &SymbolBoxes, n: &Node, b: Rect, drawn: bool) -> Rect {
    if clips_undrawn_art(n) {
        return effects::measuring_effects(|| clip_region_bounds(symbols, n, b, drawn));
    }
    clip_region_bounds(symbols, n, b, drawn)
}

/// Is `n` a clip group or clipping layer in which neither the clipping path nor what it clips draws
/// anything, while an evaluation requires whole effects? An effect that can't be applied on that clipping
/// path does not count then.
fn clips_undrawn_art(n: &Node) -> bool {
    effects::requires_whole_effects()
        && n.clips()
        && !n.knocks_out(false)
        && !has_object_fx(n)
        && !crate::node_checks::members_may_draw(n, false, &|_| false)
}

/// [`with_clip_region`], where every effect that can't be applied counts.
fn clip_region_bounds(symbols: &SymbolBoxes, n: &Node, b: Rect, drawn: bool) -> Rect {
    match &n.kind {
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => {
            let Some(c) = n.clipping_path() else { return b };
            let plain = effects::without_bars(c);
            let past = if drawn { letters_reach(symbols, &plain) } else { type_reach_past(symbols, &plain) };
            let b = b.inflate(past, past);
            // A bar outside the type's lines stands on one side of them.
            let clip = if matches!(c.kind, NodeKind::Text(_)) { effects::clipping_type(c) } else { std::borrow::Cow::Borrowed(&**c) };
            let bars = match &clip.kind {
                NodeKind::Text(t) if effects::has_bars(t) && drawn => effects::measuring_effects(|| own_drawn_box(symbols, &clip)),
                NodeKind::Text(t) if effects::has_bars(t) && clip.projection().is_some() => cull_bounds(symbols, &clip),
                NodeKind::Text(t) if effects::has_bars(t) => glyphs_box(symbols, t, clip.appearance.outset()),
                _ => None,
            };
            let b = craft_geom::union_opt(Some(b), bars).unwrap_or(b);
            let background = c.clips_as_type().then(|| c.clip_paint().background).flatten();
            let measure = |part: &Node| {
                let mut brushed = false;
                part.walk(&mut |c| brushed = brushed || vectorcraft_brush::has_brush(c) || effects::has_painted_effects(c));
                if drawn && !brushed { unspiked_bounds(symbols, part) } else { crate::brush_fx::cull_bounds(symbols, part) }
            };
            let b = background.into_iter().chain(effects::clip_paint_effects(n)).filter_map(|part| measure(&part)).fold(b, |b, r| b.union(r));
            if effects::needs_bake(c) {
                let s = match &c.kind {
                    NodeKind::Text(t) => c.appearance.outset().max(t.char_paint_reach()),
                    _ => c.appearance.outset(),
                };
                let region = clip_region_box(c).map(|b| b.inflate(s, s));
                let painted = if has_fx(c) { visual_bounds_in(symbols, c, drawn) } else { None };
                // A stroke that a Transform effect scales is drawn at its scaled weight.
                let stroke_bounds = |s: Node| if drawn { unspiked_bounds(symbols, &s) } else { cull_bounds(symbols, &s) };
                let scaled = c.clip_paint().stroke.filter(effects::has_transform_options).and_then(stroke_bounds);
                [region, painted, scaled].into_iter().fold(Some(b), craft_geom::union_opt).unwrap_or(b)
            } else {
                b
            }
        }
        _ => b,
    }
}

/// What [`three_d_bounds`] measures.
struct ThreeDBounds {
    /// The bounds of the art, `None` when it paints nothing.
    bounds: Option<Rect>,
    /// The effects drawn around that art when its copies carry the object's raster effects, which
    /// `bounds` then holds ([`effects::finish_solids`]); `None` when the object's own are.
    around: Option<Vec<Effect>>,
}

/// The bounds of the art a 3D effect of `n` draws (Revolve, Extrude & Bevel, Inflate, Rotate),
/// built now, without the raster effects drawn around that art ([`three_d_art_bounds`]): `None` when
/// it draws no such art. The renderer measures the art it keeps instead
/// ([`crate::Renderer::bounds_of`]).
fn three_d_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<ThreeDBounds> {
    if !effects::has_revolve(n) && !effects::has_solid(n) {
        return None;
    }
    let placed = crate::placed_document::shown_resources(symbols, n);
    let placed_symbols = placed.as_deref().map(|d| d.symbol_boxes().quick());
    let symbols = placed_symbols.as_ref().unwrap_or(symbols);
    let doc = Some(symbols.document());
    let art = effects::three_d_bounds_art_in(doc, n)?;
    if !effects::copies_carry_raster(&art) {
        return Some(ThreeDBounds { bounds: three_d_art_bounds(symbols, &art), around: None });
    }
    let (mut art, around) = effects::finish_solids(doc, art);
    art.appearance.effects.clear();
    Some(ThreeDBounds { bounds: three_d_art_bounds(symbols, &art), around })
}

/// The bounds of `art`, the art a 3D effect draws for an object, as the renderer draws it: with
/// its geometry effects, without the raster effects the object paints over it (which
/// [`with_reach_around`] adds), each copy in it with the raster effects it carries
/// ([`effects::finish_solids`]), and each object in it with the raster effects of its own fills
/// and strokes and the art of its brushed strokes (a stroke without a 3D effect of its own keeps
/// its brush): the art itself, which Rasterize and exports take, not the room culling leaves.
pub(crate) fn three_d_art_bounds(symbols: &SymbolBoxes, art: &Node) -> Option<Rect> {
    // A group whose only appearance is raster effects, as a copy that carries them is.
    fn only_raster(n: &Node) -> bool {
        n.projection().is_none() && n.appearance.items.is_empty() && n.appearance.effects.iter().all(|e| !e.visible || effects::is_raster(&e.id))
    }
    fn pieces(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
        match &n.kind {
            _ if ViewItems::leave_out(n) => None,
            NodeKind::Group { children, clip: false } if !has_object_fx(n) || only_raster(n) => children
                .iter()
                .filter(|c| c.visible)
                .fold(None, |acc, c| craft_geom::union_opt(acc, pieces(symbols, c)))
                .map(|b| spread(symbols, &effects::raster_effects_of(&n.appearance.effects, n.id.0), b)),
            // The art its brushed strokes draw, not the room culling leaves for it.
            _ => craft_geom::union_opt(unspiked_bounds(symbols, n), crate::brush_fx::art_bounds(symbols, n)),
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
    with_reach_around(symbols, effects::outer_effects(n), n.id, b)
}

/// `b` grown on every side by how far the raster effects in `around`, drawn around the art of the
/// object with this `id`, paint past it.
pub(crate) fn with_reach_around(symbols: &SymbolBoxes, around: &[Effect], id: vectorcraft_doc::NodeId, b: Rect) -> Rect {
    let o = outset(symbols, &effects::raster_effects_of(around, id.0), b);
    b.inflate(o, o)
}

/// Does raster effect `id` paint only within its reach of each object it is drawn around
/// ([`reach_on_sides`]): a shadow, a glow, a feather or a Gaussian blur?
pub(crate) fn paints_near_each_object(id: &str) -> bool {
    matches!(id, "stylize.dropShadow" | "stylize.outerGlow" | "stylize.innerGlow" | "stylize.feather" | "blur.gaussian")
}

/// The visible raster stack, keeping only the last Rasterize effects that the renderer draws.
pub(crate) fn drawn_raster_effects(effects: &[Effect], seed: u64) -> Vec<effects::RasterFx> {
    let mut stack = effects::raster_effects_of(effects, seed);
    let rasterize = |fx: &effects::RasterFx| matches!(fx, effects::RasterFx::Rasterize(_));
    let mut skipped = stack.iter().filter(|fx| rasterize(fx)).count().saturating_sub(super::raster::MAX_RASTERIZE);
    stack.retain(|fx| {
        let skip = skipped > 0 && rasterize(fx);
        skipped -= usize::from(skip);
        !skip
    });
    stack
}

/// Measures how far the raster effects of `art` paint around one object's bounds, as separate boxes.
/// Each stage, a drawing pass or the part of one up to a Rasterize, works on what the stages before
/// it paint: it spreads its content or casts its shadows and glows from that input. Smart Blur in
/// Edge Only mode preserves coverage.
/// Clear shadows and glows add no paint. A box inside another is left out.
/// Each clip, each shadow stack and each stage unites neighbors from left to right when it has more
/// than 16 boxes. A [`SideBudget`] limits the boxes and the work of all pieces together.
/// For content with an outline, Feather clips to the outline, or stays within what earlier effects
/// painted, and blurs only with the standard fade. For content without an outline, Feather blurs with
/// either fade.
/// A zero-radius Feather runs only when its stage draws on pixels. A stage draws on pixels when it
/// contains a positive-radius Feather or Gaussian Blur, contains a pixel filter, or follows
/// Rasterize and contains only pixel effects.
/// Rasterize puts the stage's paint on a grid from the corner of the whole art. Smooth edges keep
/// every pixel the paint touches, and so do hard edges after another effect. A first Rasterize with
/// hard edges keeps the pixels whose centers the object covers.
/// Create Clipping Mask clips that image before the next stage. Each clip keeps the intersections
/// of the paint boxes and the outline contour boxes. It unites more than 16 of them within each
/// contour first, and across neighboring contours when more than 16 are left. A hole's box repeats
/// part of its outer contour's box. Without an outline, neither effect clips.
/// The outline is that of all that the art paints, with its symbol instances as their symbols' art and
/// with the bars, frames and inline graphics of its type ([`painted_outline`]).
/// A piece with no paint left returns no boxes.
///
/// Effects measured around the whole art include Rasterize on white, SVG filters and Radial Blur.
/// [`SideReach::filled`] gives, apart from the objects, what Inner Glow and a white image with Create
/// Clipping Mask fill.
pub(crate) fn reach_on_sides(symbols: &SymbolBoxes, art: &Node) -> SideReach {
    use effects::RasterFx;

    let line = 72.0 / doc_raster_ppi(symbols.document());
    let stack = drawn_raster_effects(&art.appearance.effects, art.id.0);
    let outline = stack
        .iter()
        .any(|fx| matches!(fx, RasterFx::Feather { .. } | RasterFx::InnerGlow { .. }) || matches!(fx, RasterFx::Rasterize(r) if r.clipping_mask))
        .then(|| painted_outline(symbols, art, effects::clip_outline, Rows::drawn(false)))
        .flatten()
        .map(|(outline, _)| {
            let subpaths = craft_geom::PathData::from_bezpath(&outline).subpaths;
            SideOutline::new(subpaths.into_iter().filter_map(|sp| craft_geom::PathData::single(sp).bounds()).collect())
        });
    // Each Rasterize makes its image over the whole art as spread by the preceding effects.
    let mut area = stack
        .iter()
        .any(|fx| matches!(fx, RasterFx::Rasterize(_)))
        .then(|| {
            let brushed = brush_art_bounds_before_raster_without(symbols, art, ViewItems::EXPORT);
            craft_geom::union_opt(drawn_bounds_without(symbols, art, ViewItems::EXPORT), brushed)
        })
        .flatten();
    let mut stages = Vec::new();
    let mut filled = Vec::new();
    // Inner Glow fills the outline, so a later one adds nothing to the first.
    let mut glows = outline.as_ref();
    let mut start = 0;
    let mut painted = false;
    for (i, fx) in stack.iter().enumerate() {
        let around = area;
        area = around.map(|b| fx.spread(b, line));
        if let RasterFx::Rasterize(r) = fx {
            let (mut passes, glow) = pass_stages(&stack[start..i], painted, start > 0, outline.is_some());
            painted = effects::paints_silhouette(painted, &stack[start..=i]);
            let mut stage = passes.pop().unwrap_or_default();
            // What earlier effects paint can cover a pixel in part, also with hard edges.
            let smooth = r.anti_alias || i > 0;
            stage.grid = around.map(|b| SideGrid { image: r.image(b, line), cell: r.cell(line), smooth });
            stage.masked = r.clipping_mask;
            if let Some((at, outline)) = glow.and_then(|at| Some((at, glows.take()?))) {
                let parts = if at == passes.len() { stage.fill(outline) } else { outline.boxes().collect() };
                filled.push((stages.len() + at + 1, parts));
            }
            stages.append(&mut passes);
            if let Some(b) = around.filter(|_| r.white) {
                let image = r.image(b, line);
                let parts = match &outline {
                    Some(outline) => outline.boxes().map(|b| b.intersect(image)).filter(|&b| has_area(b)).collect(),
                    None => vec![image],
                };
                filled.push((stages.len() + 1, parts));
            }
            stages.push(stage);
            start = i + 1;
        }
    }
    if start < stack.len() {
        let (mut passes, glow) = pass_stages(&stack[start..], painted, start > 0, outline.is_some());
        if let Some((at, outline)) = glow.zip(glows) {
            filled.push((stages.len() + at + 1, outline.boxes().collect()));
        }
        stages.append(&mut passes);
    }
    SideReach { stages, outline, filled, line }
}

/// The stages of `stack`, effects without a Rasterize, one for each of their drawing passes
/// ([`effects::last_pass`]), and which of them has the first Inner Glow that fills the outline.
/// `painted` when the effects before `stack` painted its silhouette ([`effects::paints_silhouette`]).
/// An Inner Glow and a Feather that follow what earlier effects painted stay within it.
/// After [`MAX_PASS_SPLITS`] splits, the remaining effects at the start share one stage.
fn pass_stages(stack: &[effects::RasterFx], mut painted: bool, follows_rasterize: bool, has_outline: bool) -> (Vec<SideStage>, Option<usize>) {
    let mut starts = vec![stack.len()];
    while let Some(&end) = starts.last().filter(|&&end| end > 0) {
        let start = if starts.len() > MAX_PASS_SPLITS { 0 } else { effects::last_pass(painted, &stack[..end]) };
        starts.push(start);
    }
    let mut glow = None;
    let mut stages = Vec::new();
    for pass in starts.windows(2).rev() {
        let fx = &stack[pass[1]..pass[0]];
        let stage = if painted {
            let spreads: Vec<_> = fx.iter().filter(|fx| !matches!(fx, effects::RasterFx::Feather { .. })).cloned().collect();
            SideStage::new(&spreads, false, false)
        } else {
            if inner_glow(fx) {
                glow = glow.or(Some(stages.len()));
            }
            SideStage::new(fx, follows_rasterize && pass[1] == 0, has_outline)
        };
        stages.push(stage);
        painted = effects::paints_silhouette(painted, fx);
    }
    (stages, glow)
}

fn inner_glow(stack: &[effects::RasterFx]) -> bool {
    stack.iter().any(|fx| matches!(fx, effects::RasterFx::InnerGlow { opacity, .. } if *opacity > 0.0))
}

/// The outline that Feather and Create Clipping Mask clip to.
struct SideOutline {
    /// The contour boxes by their left edges, each with the rightmost edge up to it.
    contours: Vec<(Rect, f64)>,
    /// The box around all of them.
    bounds: Rect,
}

impl SideOutline {
    fn new(mut contours: Vec<Rect>) -> Self {
        contours.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let bounds = contours.iter().copied().reduce(|a, b| a.union(b)).unwrap_or_default();
        let mut right = f64::NEG_INFINITY;
        let contours = contours
            .into_iter()
            .map(|b| {
                right = right.max(b.x1);
                (b, right)
            })
            .collect();
        Self { contours, bounds }
    }

    fn boxes(&self) -> impl Iterator<Item = Rect> {
        self.contours.iter().map(|&(b, _)| b)
    }
}

/// What the measures of one art, with the copies in it, may still do. Past it, boxes are united or
/// left larger, never left out.
pub(crate) struct SideBudget {
    /// The contour boxes that paint boxes may be compared with.
    compares: std::cell::Cell<usize>,
    /// The boxes that pieces may keep in addition to one for each piece.
    extra: std::cell::Cell<usize>,
}

impl Default for SideBudget {
    fn default() -> Self {
        Self::new(1 << 22, 1 << 18)
    }
}

impl SideBudget {
    fn new(compares: usize, extra: usize) -> Self {
        Self { compares: compares.into(), extra: extra.into() }
    }

    /// Whether `n` more contour boxes may be compared, which are counted then.
    fn compare(&self, n: usize) -> bool {
        Self::take(&self.compares, n)
    }

    /// `boxes`, the painted boxes of one piece, or the box around them past the budget.
    pub(crate) fn keep(&self, boxes: Vec<Rect>) -> Vec<Rect> {
        if Self::take(&self.extra, boxes.len().saturating_sub(1)) { boxes } else { boxes.into_iter().reduce(|a, b| a.union(b)).into_iter().collect() }
    }

    fn take(left: &std::cell::Cell<usize>, n: usize) -> bool {
        let rest = left.get().checked_sub(n);
        left.set(rest.unwrap_or(left.get()));
        rest.is_some()
    }
}

/// The measure that [`reach_on_sides`] makes for one art.
pub(crate) struct SideReach {
    stages: Vec<SideStage>,
    outline: Option<SideOutline>,
    /// What an effect paints in the outline whether an object paints there or not, and the first
    /// stage after it.
    filled: Vec<(usize, Vec<Rect>)>,
    line: f64,
}

impl SideReach {
    /// The painted boxes of the object that covers `boxes`, at most `MAX_SIDE_BOXES`: a copy in a
    /// copy passes its boxes on to the measure of the outer one.
    pub(crate) fn of(&self, boxes: &[Rect], budget: &SideBudget) -> Vec<Rect> {
        let mut painted: Vec<_> = boxes.iter().flat_map(|&b| self.painted(b, 0, budget)).collect();
        limit_side_boxes(&mut painted);
        painted
    }

    /// The painted boxes of each part that Inner Glow and the images of Rasterize on white fill,
    /// also where no object paints: each contour of the outline, or a whole image without an outline.
    pub(crate) fn filled(&self, budget: &SideBudget) -> impl Iterator<Item = Vec<Rect>> {
        let parts = self.filled.iter().flat_map(|&(after, ref parts)| parts.iter().map(move |&b| (b, after)));
        parts.map(move |(b, after)| self.painted(b, after, budget)).filter(|boxes| !boxes.is_empty())
    }

    /// What the stages from `first` on paint around `b`.
    fn painted(&self, b: Rect, first: usize, budget: &SideBudget) -> Vec<Rect> {
        self.stages[first..].iter().fold(vec![b], |input, stage| stage.paint(input, self.outline.as_ref(), self.line, budget))
    }
}

/// The most separate boxes that a stage of [`reach_on_sides`] keeps for one object.
const MAX_SIDE_BOXES: usize = 16;

/// The raster effects up to a Rasterize or the end of the stack, as [`reach_on_sides`] measures them.
#[derive(Default)]
struct SideStage {
    below: Vec<effects::RasterFx>,
    // Each entry spreads the content up to its next Feather clip.
    feather_spreads: Vec<f64>,
    spread: f64,
    grid: Option<SideGrid>,
    masked: bool,
}

impl SideStage {
    fn new(stack: &[effects::RasterFx], follows_rasterize: bool, has_outline: bool) -> Self {
        use effects::RasterFx;

        let pixel_path = (follows_rasterize && stack.iter().all(|fx| super::raster::content_changing(&fx)))
            || stack.iter().any(|fx| {
                matches!(fx, RasterFx::Feather { radius, .. } | RasterFx::GaussianBlur { radius, .. } if *radius > 0.0)
                    || matches!(fx, RasterFx::Pixel(_))
            });
        let mut stage = Self::default();
        for fx in stack {
            match fx {
                RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } if *opacity > 0.0 => stage.below.push(fx.clone()),
                RasterFx::Feather { radius, wide } if pixel_path => {
                    // The wide fade doesn't blur the art it clips to the outline.
                    if !(*wide && has_outline) {
                        stage.spread += 1.5 * radius;
                    }
                    if has_outline {
                        stage.feather_spreads.push(std::mem::take(&mut stage.spread));
                    }
                }
                RasterFx::GaussianBlur { radius, .. } => stage.spread += 1.5 * radius,
                RasterFx::Pixel(filter) => stage.spread += side_filter_spread(filter),
                _ => {}
            }
        }
        stage
    }

    /// What the stage paints around `input`, in at most `MAX_SIDE_BOXES` boxes.
    fn paint(&self, input: Vec<Rect>, outline: Option<&SideOutline>, line: f64, budget: &SideBudget) -> Vec<Rect> {
        let mut content: Vec<_> = match outline.filter(|_| !self.feather_spreads.is_empty()) {
            Some(outline) => self.paint_feathered(input, outline, line, budget),
            None => input.into_iter().flat_map(|b| self.paint_box(b, line)).collect(),
        };
        if let Some(grid) = &self.grid {
            content.retain_mut(|b| {
                *b = grid.cover(*b);
                has_area(*b)
            });
        }
        if let Some(outline) = outline.filter(|_| self.masked) {
            content = clip_side_boxes(&content, outline, budget);
        }
        limit_side_boxes(&mut content);
        content
    }

    /// What the Rasterize that ends the stage makes of paint that fills each contour of `outline`.
    fn fill(&self, outline: &SideOutline) -> Vec<Rect> {
        let part = |b: Rect| match &self.grid {
            Some(grid) if self.masked => grid.cover(b).intersect(b),
            Some(grid) => grid.cover(b),
            None => b,
        };
        outline.boxes().map(part).filter(|&b| has_area(b)).collect()
    }

    /// The stage's content clipped by its Feathers, then the shadows of each `input` box.
    fn paint_feathered(&self, input: Vec<Rect>, outline: &SideOutline, line: f64, budget: &SideBudget) -> Vec<Rect> {
        let shadows: Vec<_> = input.iter().flat_map(|&b| self.shadow(b, line)).collect();
        let mut content = input;
        for &spread in &self.feather_spreads {
            content.iter_mut().for_each(|b| *b = b.inflate(spread, spread));
            content = clip_side_boxes(&content, outline, budget);
        }
        content.iter_mut().for_each(|b| *b = b.inflate(self.spread, self.spread));
        content.extend(shadows);
        content
    }

    fn paint_box(&self, input: Rect, line: f64) -> Vec<Rect> {
        let mut content = vec![input.inflate(self.spread, self.spread)];
        for shadow in self.shadow(input, line) {
            add_side_box(&mut content, shadow);
        }
        content
    }

    fn shadow(&self, input: Rect, line: f64) -> Vec<Rect> {
        let mut painted = Vec::new();
        for fx in &self.below {
            let cast = |silhouette: Rect| match fx {
                effects::RasterFx::DropShadow { dx, dy, blur, .. } => {
                    let o = 1.5 * blur;
                    (silhouette + craft_geom::Vec2::new(*dx, *dy)).inflate(o, o)
                }
                _ => fx.spread(silhouette, line),
            };
            let shadows: Vec<_> = std::iter::once(input).chain(painted.iter().copied()).map(cast).collect();
            for shadow in shadows {
                add_side_box(&mut painted, shadow);
            }
            limit_side_boxes(&mut painted);
        }
        painted
    }
}

fn side_filter_spread(filter: &effects::PixelFx) -> f64 {
    use effects::{PixelFx, pixel::SmartBlurMode};

    match filter {
        PixelFx::Svg(_) | PixelFx::RadialBlur { .. } | PixelFx::SmartBlur { mode: SmartBlurMode::EdgeOnly, .. } => 0.0,
        _ => filter.outset(Rect::ZERO),
    }
}

fn has_area(b: Rect) -> bool {
    b.x0 < b.x1 && b.y0 < b.y1
}

/// Add `painted` to `boxes`, leaving out boxes that lie inside another.
fn add_side_box(boxes: &mut Vec<Rect>, painted: Rect) {
    if !boxes.iter().any(|b| b.union(painted) == *b) {
        boxes.retain(|b| b.union(painted) != painted);
        boxes.push(painted);
    }
}

/// Unite neighbors from left to right when there are more than `MAX_SIDE_BOXES` boxes.
fn limit_side_boxes(boxes: &mut Vec<Rect>) {
    if boxes.len() > MAX_SIDE_BOXES {
        boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let near = boxes.len().div_ceil(MAX_SIDE_BOXES);
        *boxes = boxes.chunks(near).filter_map(|near| near.iter().copied().reduce(|a, b| a.union(b))).collect();
    }
}

/// The parts of `boxes` inside each contour of `outline`: at most `MAX_SIDE_BOXES` boxes, united
/// within each contour first. A box near more contours than `budget` has left is not compared with
/// them and keeps one part, inside the box around those contours.
fn clip_side_boxes(boxes: &[Rect], outline: &SideOutline, budget: &SideBudget) -> Vec<Rect> {
    fn unite_by_contour(clipped: &mut Vec<(usize, Rect)>) {
        clipped.sort_by_key(|&(i, _)| i);
        clipped.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            if same {
                kept.1 = kept.1.union(next.1);
            }
            same
        });
    }
    let contours = &outline.contours;
    let mut clipped: Vec<(usize, Rect)> = Vec::new();
    for b in boxes {
        // Uniting them here keeps the list no longer than a few entries for each contour.
        if clipped.len() > MAX_SIDE_BOXES + 2 * contours.len() {
            unite_by_contour(&mut clipped);
        }
        let end = contours.partition_point(|(contour, _)| contour.x0 < b.x1);
        let start = contours[..end].partition_point(|&(_, right)| right <= b.x0);
        if !budget.compare(end - start) {
            let around = Rect::new(contours[start].0.x0, outline.bounds.y0, contours[end - 1].1, outline.bounds.y1);
            clipped.extend(Some((start, b.intersect(around))).filter(|&(_, b)| has_area(b)));
            continue;
        }
        let near = contours[start..end].iter().enumerate();
        clipped.extend(near.map(|(i, (contour, _))| (start + i, b.intersect(*contour))).filter(|&(_, b)| has_area(b)));
    }
    if clipped.len() > MAX_SIDE_BOXES {
        unite_by_contour(&mut clipped);
    }
    let mut clipped: Vec<_> = clipped.into_iter().map(|(_, b)| b).collect();
    limit_side_boxes(&mut clipped);
    clipped
}

/// The pixels of a Rasterize image, `cell` wide from the top-left corner of `image`.
struct SideGrid {
    image: Rect,
    cell: f64,
    smooth: bool,
}

impl SideGrid {
    fn cover(&self, b: Rect) -> Rect {
        let axis = |origin: f64, lo: f64, hi: f64| {
            let (lo, hi) = ((lo - origin) / self.cell, (hi - origin) / self.cell);
            let (first, last) = if self.smooth {
                ((lo + 1e-6).floor(), (hi - 1e-6).ceil())
            } else {
                // Include centers within a millionth of a pixel of either edge.
                ((lo - 0.5 - 1e-6).ceil(), (hi - 0.5 + 1e-6).floor() + 1.0)
            };
            (origin + first * self.cell, origin + last * self.cell)
        };
        let (x0, x1) = axis(self.image.x0, b.x0, b.x1);
        let (y0, y1) = axis(self.image.y0, b.y0, b.y1);
        Rect::new(x0.max(self.image.x0), y0.max(self.image.y0), x1.min(self.image.x1), y1.min(self.image.y1))
    }
}

/// `b`, the [`cull_bounds`] of `art`, grown to hold the art that the brushed strokes in it draw
/// ([`drawn_bounds`]), which can reach past the strokes' own weight: the region that raster effects
/// around `art` are made from. The members of a plain group that hold no brushed stroke are in `b`
/// already and are not measured again, as type that can draw past its box would be outlined for it.
pub(super) fn with_brush_art(symbols: &SymbolBoxes, art: &Node, b: Rect) -> Rect {
    if !crate::brush_fx::holds_brushed(symbols, art) {
        return b;
    }
    let plain = matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && !clips_art(art)
        && !has_object_fx(art)
        && !draws_result(art)
        && art.extras().shaper.is_none();
    if !plain {
        return drawn_bounds(symbols, art).map_or(b, |drawn| b.union(drawn));
    }
    let members = art.children().into_iter().flatten().filter(|c| c.visible && crate::brush_fx::holds_brushed(symbols, c));
    members.filter_map(|c| painted_reach(symbols, c)).fold(b, |b, drawn| b.union(drawn))
}

/// `n`'s own box, type's grown to hold its glyphs ([`glyphs_box`]), a blend's to hold its
/// spine-placed keys and steps, a radial or mirror repeat's to hold its placed copies and an
/// envelope's to hold the effects on its bent art: what it draws when its object effects
/// leave it as it is (Revolve builds no art from type).
fn own_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let b = match &n.kind {
        NodeKind::Blend { .. } => craft_geom::union_opt(n.reach_bounds_with(symbols), placed_live_effect_bounds(symbols, n)),
        NodeKind::Repeat(_) | NodeKind::Envelope { .. } | NodeKind::Intertwine { .. } => {
            craft_geom::union_opt(n.visual_bounds_with(symbols), placed_live_effect_bounds(symbols, n))
        }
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

/// The box of what `n` draws when its object effects leave it as it is: [`own_box`] without the
/// room culling leaves, and without the placed steps of a blend and copies of a repeat, which
/// [`placed_drawn_bounds`] measures. Type's box is grown to hold its outlines, their strokes with
/// the miter spikes they have ([`effects::outline_art`]), its inline graphics with their effects,
/// and its type path as that draws. Type without outlines keeps the box of its glyphs
/// ([`glyphs_box`]). The outlines are made only to measure the type, so an effect left incomplete in
/// them does not fail an evaluation that requires whole effects.
fn own_drawn_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    match &n.kind {
        NodeKind::Text(t) => {
            // The effects on the paths of the letters are those of the type's own fills and strokes,
            // which the caller adds.
            let piece = |c: &Node| match c.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } => c.visual_bounds_with(symbols),
                _ => painted_reach(symbols, c),
            };
            let measure = || {
                let art = effects::outline_art(Some(symbols.document()), n, None)?;
                Some(art.children()?.iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, piece(c))))
            };
            let letters = effects::measuring_effects(measure).unwrap_or_else(|| glyphs_box(symbols, t, n.appearance.outset()));
            let path = n.type_path_shape().and_then(|p| painted_reach(symbols, &p));
            craft_geom::union_opt(n.visual_bounds_with(symbols), craft_geom::union_opt(letters, path))
        }
        _ => n.visual_bounds_with(symbols),
    }
}

/// How far type `n` draws past its visual bounds with its letters, their strokes and its type path
/// ([`letters_drawn`]). 0 for any other kind of object, and for type that stays in its box, which is
/// not outlined ([`leaves_box`]).
fn letters_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    if leaves_box(symbols, n) { past_box(letters_drawn(symbols, n), n.visual_bounds_with(symbols)) } else { 0.0 }
}

/// The box of type `n` with its letters, their strokes and its type path ([`own_drawn_box`]). A type
/// path with effects does not count: [`type_path_reach`] and [`clip_paint_reach`] measure it, as the
/// effects do not turn or grow with the copies of a repeat as the letters do
/// ([`placed_type_reach_in`]).
fn letters_drawn(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let letters = type_path_fx(n).map(|_| {
        let mut letters = n.clone();
        if let NodeKind::Text(t) = &mut letters.kind {
            t.type_path_paint = None;
        }
        letters
    });
    effects::measuring_effects(|| own_drawn_box(symbols, letters.as_ref().unwrap_or(n)))
}

/// [`placed_effect_bounds`] with the room culling leaves ([`cull_bounds`]), and the art that the
/// clips in `n` show whole where they draw in outline ([`whole_clip_bounds`]). The pieces are made
/// only to be measured, as in [`own_drawn_box`].
fn placed_live_effect_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let measure = |c: &Node| cull_bounds(symbols, c);
    whole_clip_bounds(symbols, n, &measure).or_else(|| effects::measuring_effects(|| placed_effect_bounds(symbols, n, &measure)))
}

/// The box of what live object `n` draws, each piece measured by `measure` where `n` places it,
/// when a clip in `n` draws in outline ([`draws_clips_whole`]): outline draws the members under a
/// clipping path past the clip, where the visual bounds of `n` stop. The box holds everything that
/// [`placed_effect_bounds`] measures. A Grid Repeat is measured by one of its copies: each side of
/// its box moves out as far as the copy reaches past that side of its own box, and the sides that
/// Flip Row or Flip Column swaps move out as far as the farther of the two. All of its copies are
/// measured when its clips leave it without visual bounds, and when it flips copies that hold a
/// Repeat, which is laid out again in each flipped copy. The copies take from the count of
/// [`sharing_measured_art`], and past it the box is [`ALL_ART`]. `None` for any other object.
fn whole_clip_bounds(symbols: &SymbolBoxes, n: &Node, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
    // In Preview a clipped Repeater clips its copies, whatever the layers in them draw past a clip.
    if !vectorcraft_doc::live::is_live(n) || is_clipped_repeater(n) && !draws_in_outline() || !draws_clips_whole(symbols, n) {
        return None;
    }
    let placed = |n: &Node| {
        let united = || {
            let pieces = expand_to_measure(symbols, n)?;
            Some(pieces.iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, measure(c))))
        };
        sharing_measured_art(|| {
            let whole = effects::measuring_effects(united);
            // Art that was not made can draw anywhere: a piece may be measured without it.
            if MEASURED_ART_LEFT.get() == Some(0) { Some(ALL_ART) } else { whole.flatten() }
        })
    };
    let Some(copy) = one_grid_copy(n) else { return placed(n) };
    let NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind: vectorcraft_doc::RepeatKind::Grid { flip_rows, flip_cols, .. }, .. }) = &copy.kind
    else {
        return None;
    };
    let (Some(own), Some(b), false) = (copy.visual_bounds_with(symbols), n.visual_bounds_with(symbols), lays_repeats_out_again(symbols, n)) else {
        return placed(n);
    };
    let drawn = placed(&copy)?;
    let sides = |low: f64, high: f64, swapped: bool| {
        let (low, high) = (low.max(0.0), high.max(0.0));
        if swapped { (low.max(high), low.max(high)) } else { (low, high) }
    };
    let (left, right) = sides(own.x0 - drawn.x0, drawn.x1 - own.x1, *flip_cols);
    let (top, bottom) = sides(own.y0 - drawn.y0, drawn.y1 - own.y1, *flip_rows);
    Some(Rect::new(b.x0 - left, b.y0 - top, b.x1 + right, b.y1 + bottom))
}

/// Does `n`, as the frame being measured on this thread draws it, or the symbol art in it, hold a
/// clip that can draw in outline: in Outline view, or in a layer whose Preview is off?
fn draws_clips_whole(symbols: &SymbolBoxes, n: &Node) -> bool {
    crate::placed_document::LayerMode::now().is_some_and(|m| m.outline || m.options && holds_outlined_layer(symbols, n))
        && node_holds(symbols, "clip", n, clips_art)
}

/// Is `n`, or does it or the symbol art in it hold, a layer whose Preview is off, other than a template?
pub(super) fn holds_outlined_layer(symbols: &SymbolBoxes, n: &Node) -> bool {
    node_holds(symbols, "outlined layer", n, |n| matches!(n.kind, NodeKind::Layer { preview: false, template: false, .. }))
}

/// Is `n` a clip group, a clipping layer or a clipped Repeater, which draws its copies in a clip
/// group?
fn clips_art(n: &Node) -> bool {
    n.clips() || is_clipped_repeater(n)
}

/// Is `n` a Repeater that clips its copies to its boundary?
fn is_clipped_repeater(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.clipped))
}

/// Grid Repeat `n` with one row and one column. `None` for any other object.
fn one_grid_copy(n: &Node) -> Option<Node> {
    if !matches!(&n.kind, NodeKind::Repeat(r) if matches!(r.kind, vectorcraft_doc::RepeatKind::Grid { .. })) {
        return None;
    }
    let mut copy = n.clone();
    if let NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind: vectorcraft_doc::RepeatKind::Grid { rows, cols, .. }, .. }) = &mut copy.kind {
        (*rows, *cols) = (1, 1);
    }
    Some(copy)
}

/// The box of what live object `n` draws where it places its art, each piece with its own effects
/// ([`piece_bounds`]): the keys and steps of a blend with a stored spine or Align to Path, which can
/// turn or move them past the keys' own boxes, and a repeat's copies and an envelope's bent art as
/// [`placed_effect_bounds`] measures them. `type_art` is how the art around `n` draws the type in
/// it. `None` for any other object. The pieces are made only to be measured, as in
/// [`own_drawn_box`], and count without the effects that a layer drawn in outline leaves out
/// ([`piece_as_drawn`]).
fn placed_drawn_bounds(symbols: &SymbolBoxes, n: &Node, type_art: TypeArt) -> Option<Rect> {
    let type_art = type_art.within(n);
    let shown = |c: &Node| if c.visible { piece_bounds(symbols, &piece_as_drawn(n, c), type_art) } else { None };
    let measure = || {
        if is_blend_on_spine(n) {
            expand_to_measure(symbols, n)?.iter().fold(None, |acc, c| craft_geom::union_opt(acc, shown(c)))
        } else {
            placed_effect_bounds(symbols, n, &shown)
        }
    };
    sharing_measured_art(|| {
        let placed = effects::measuring_effects(measure);
        if placed.is_some() || MEASURED_ART_LEFT.get() != Some(0) || !vectorcraft_doc::live::is_live(n) {
            return placed;
        }
        // Nothing is left to make the art with: the box that holds a blend's steps on their spine,
        // with the room culling leaves around it and room for the spikes of the steps.
        let room = live_content_reach(symbols, n, true, type_art);
        let mut passes = false;
        n.walk_art(&mut |c| passes = passes || steps_pass_keys(c));
        let room = if passes { room.max(step_spikes_room(symbols, n, type_art)) } else { room };
        n.reach_bounds_with(symbols).map(|b| b.inflate(room, room))
    })
}

/// Most objects that evaluating the live objects inside a live object can make for one measure of
/// what it draws ([`placed_drawn_bounds`], [`blend_steps_reach`], [`drawn_type_reach`]). The art that
/// the object itself makes counts but is never refused, as its own limits hold for it. Past this
/// limit, the blends, envelopes and repeats left are measured by their own boxes and the reach of the
/// effects in them.
const MAX_MEASURED_ART: usize = 1 << 20;

/// The box that holds the art of any document, on an infinite canvas too. [`whole_clip_bounds`] takes
/// it past [`MAX_MEASURED_ART`]: an envelope can bend the members past a clip far out of its own box,
/// and a repeat in a turned copy is laid out again.
const ALL_ART: Rect = {
    let far = vectorcraft_doc::MAX_COORD_INFINITE;
    Rect::new(-far, -far, far, far)
};

// Not carried: one drawing sets it and reads it, on one thread.
thread_local! {
    /// How many objects the measure under way can still make ([`MAX_MEASURED_ART`]), or `None`
    /// outside one.
    static MEASURED_ART_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// `measure`, in which every [`expand_to_measure`] takes from one count of [`MAX_MEASURED_ART`]
/// objects: that of the measure around it, when there is one.
fn sharing_measured_art<T>(measure: impl FnOnce() -> T) -> T {
    struct Outermost;
    impl Drop for Outermost {
        fn drop(&mut self) {
            MEASURED_ART_LEFT.set(None);
        }
    }
    let _outermost = MEASURED_ART_LEFT.get().is_none().then(|| {
        MEASURED_ART_LEFT.set(Some(MAX_MEASURED_ART));
        Outermost
    });
    measure()
}

/// `measure` of a symbol's art, whose result `symbols` keeps for every instance: with counts of its
/// own, so that the result does not depend on what the measure around it has left.
fn measuring_kept_art<T>(measure: impl FnOnce() -> T) -> T {
    struct Around(Option<usize>);
    impl Drop for Around {
        fn drop(&mut self) {
            MEASURED_ART_LEFT.set(self.0);
        }
    }
    let _around = Around(MEASURED_ART_LEFT.take());
    measure()
}

/// One level of evaluation of live object `n` ([`effects::expand_live`]), for a measure of its art.
/// `None` when it would make more objects than [`sharing_measured_art`] has left, which leaves none
/// for the objects after it. The first object of a measure is evaluated whatever it takes, and leaves
/// at least one, so that a count of 0 means that art was refused or that nothing is left for more.
/// Without a limit outside [`sharing_measured_art`].
fn expand_to_measure(symbols: &SymbolBoxes, n: &Node) -> Option<Vec<Node>> {
    let expand = || effects::expand_live(Some(symbols.document()), n);
    let Some(left) = MEASURED_ART_LEFT.get() else { return Some(expand()) };
    if left == 0 {
        return None;
    }
    let first = left == MAX_MEASURED_ART;
    let limit = if first { usize::MAX } else { left };
    let mut room = limit;
    let made = vectorcraft_doc::live::with_placement_work(&mut room, || {
        let art = expand();
        let used = art.iter().map(Node::count_with_masks).sum::<usize>().max(1);
        (art, used)
    });
    let after = if made.is_some() { left.saturating_sub(limit - room) } else { 0 };
    MEASURED_ART_LEFT.set(Some(after.max(usize::from(first))));
    match made {
        Some((art, _)) => Some(art),
        None => first.then(expand),
    }
}

/// `c`, a piece that live object `n` places, as the layers in it draw it ([`as_layers_draw`]). A piece
/// of an envelope with Distort Appearance is measured as Preview draws it.
fn piece_as_drawn<'a>(n: &Node, c: &'a Node) -> std::borrow::Cow<'a, Node> {
    match &n.kind {
        NodeKind::Envelope { options, .. } if options.distort_appearance => std::borrow::Cow::Borrowed(c),
        _ => as_layers_draw(c),
    }
}

/// Is `n` a blend with a stored spine or Align to Path, which can turn or move its keys and steps?
fn is_blend_on_spine(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Blend { spec, .. }
        if (spec.spine.is_some() && !spec.no_spine) || spec.orientation == vectorcraft_doc::BlendOrientation::AlignToPath)
}

/// How far the art that live object `n` draws reaches past its visual bounds, on the farthest side,
/// when `n` is or holds a blend whose steps can draw past its keys ([`steps_pass_keys`]): the keys,
/// steps and copies where `n` places them, bent as an envelope bends them, each measured with its
/// own effects ([`evaluated_reach`]). `type_art` is how the art around `n` draws the type in it. 0 for
/// a blend on a spine ([`is_blend_on_spine`]) and for repeats with effects in them other than Grid
/// Repeats, whose steps and copies [`placed_drawn_bounds`] measures, and for any other object.
fn blend_steps_reach(symbols: &SymbolBoxes, n: &Node, type_art: TypeArt) -> f64 {
    let mut passes = false;
    n.walk_art(&mut |c| passes = passes || steps_pass_keys(c));
    if !passes || is_blend_on_spine(n) || (matches!(n.kind, NodeKind::Repeat(_)) && !is_grid(n) && holds_effects(symbols, n)) {
        return 0.0;
    }
    match sharing_measured_art(|| evaluated_reach(symbols, n, type_art)) {
        Some(sides) => sides.into_iter().fold(0.0, f64::max),
        None => step_spikes_room(symbols, n, type_art),
    }
}

/// Room for the miter spikes that the steps of the blends in `n` can draw past their keys, and for
/// the effects around them, without making the steps: a step takes no more than the greatest weight
/// and the greatest miter limit of the strokes in `n`.
fn step_spikes_room(symbols: &SymbolBoxes, n: &Node, type_art: TypeArt) -> f64 {
    let mut strokes: Vec<vectorcraft_doc::StrokeLayer> = vec![];
    let mut effects = member_effects_reach(symbols, n, true, type_art, Baking::Apart);
    n.walk_art(&mut |c| {
        strokes.extend(c.appearance.painted_strokes().cloned());
        if let NodeKind::Text(t) = &c.kind {
            strokes.extend(t.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.style.stroke_layer()));
        }
        effects = effects.max(path_effects_reach(symbols, c, true)).max(art_effects_reach(symbols, c, true));
    });
    let width = strokes.iter().map(|s| s.width).fold(0.0, f64::max);
    let miter_limit = strokes.iter().map(|s| s.miter_limit).fold(0.0, f64::max);
    strokes.into_iter().map(|s| vectorcraft_doc::StrokeLayer { width, miter_limit, ..s }.reach()).fold(0.0, f64::max) + effects
}

/// Does Grid Repeat `n` flip copies that hold a Repeat, which lays its own copies out again in each
/// flipped one?
fn lays_repeats_out_again(symbols: &SymbolBoxes, n: &Node) -> bool {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    let flips =
        matches!(&n.kind, NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { flip_rows, flip_cols, .. }, .. }) if *flip_rows || *flip_cols);
    flips && n.children().into_iter().flatten().any(|c| node_holds(symbols, "repeat", c, |c| matches!(c.kind, NodeKind::Repeat(_))))
}

/// Is `n` a Grid Repeat, whose copies are moved and flipped without being turned or scaled?
fn is_grid(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if matches!(r.kind, vectorcraft_doc::RepeatKind::Grid { .. }))
}

/// How far the art that live object `n` draws reaches past the left, top, right and bottom of its
/// visual bounds, its pieces measured by [`evaluated_bounds`]. A Grid Repeat is measured by one of
/// its copies, or with Flip Rows or Flip Columns by one of each way that it turns them over: a drop
/// shadow falls to the same side of a copy that is turned over. `None` past [`MAX_MEASURED_ART`].
fn evaluated_reach(symbols: &SymbolBoxes, n: &Node, type_art: TypeArt) -> Option<[f64; 4]> {
    let type_art = type_art.within(n);
    let shown = |c: &Node| evaluated_bounds(symbols, &piece_as_drawn(n, c), type_art);
    effects::measuring_effects(|| {
        let NodeKind::Repeat(vectorcraft_doc::RepeatSpec {
            kind: vectorcraft_doc::RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type, flip_rows, flip_cols },
            source,
        }) = &n.kind
        else {
            let pieces = expand_to_measure(symbols, n)?;
            let drawn = pieces.iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, shown(c)));
            return Some(sides_past(drawn, n.visual_bounds_with(symbols)));
        };
        // The grid with `rows` rows and `cols` columns.
        let grid = |rows: u32, cols: u32| {
            let kind = vectorcraft_doc::RepeatKind::Grid {
                h_spacing: *h_spacing,
                v_spacing: *v_spacing,
                rows,
                cols,
                grid_type: *grid_type,
                flip_rows: *flip_rows,
                flip_cols: *flip_cols,
            };
            vectorcraft_doc::RepeatSpec { kind, source: source.clone() }
        };
        let node = |grid| Node::new(n.id, NodeKind::Repeat(grid));
        let ways = |flips: bool, count: u32| if flips { count.min(2) } else { 1 };
        let grid_of_ways = grid(ways(*flip_rows, *rows), ways(*flip_cols, *cols));
        // The box of a grid holds the first copy's box moved to each cell, and turned over there. When
        // it turns over a copy that holds a repeat, which then lays its own copies out again, the box
        // holds each copy as a grid of that copy alone measures it. The copy's own box can be larger:
        // it holds what an envelope in the art of a symbol draws past its surface.
        let cells = grid_of_ways.transforms(Some(symbols.document()));
        let first = node(grid(1, 1)).visual_bounds_with(symbols);
        let turned = node(grid_of_ways);
        let laid_out_again = lays_repeats_out_again(symbols, &turned);
        let alone = |c: &Node| {
            let one = vectorcraft_doc::RepeatSpec { source: vec![std::sync::Arc::new(c.clone())], ..grid(1, 1) };
            node(one).visual_bounds_with(symbols)
        };
        let copies = expand_to_measure(symbols, &turned)?;
        Some(copies.iter().zip(&cells).filter(|(c, _)| c.visible).fold([0.0; 4], |acc, (c, cell)| {
            let own = if laid_out_again { alone(c) } else { first.map(|b| cell.transform_rect_bbox(b)) };
            let sides = sides_past(shown(c), own);
            [0, 1, 2, 3].map(|i| f64::max(acc[i], sides[i]))
        }))
    })
}

/// How far `outer` reaches past the left, top, right and bottom of `inner`. 0 without either.
fn sides_past(outer: Option<Rect>, inner: Option<Rect>) -> [f64; 4] {
    let (Some(o), Some(i)) = (outer, inner) else { return [0.0; 4] };
    [i.x0 - o.x0, i.y0 - o.y0, o.x1 - i.x1, o.y1 - i.y1].map(|past| if past > 1e-6 { past } else { 0.0 })
}

/// [`piece_bounds`] of `n`, with the blends, envelopes and repeats in it measured by the art they
/// draw, not by their own boxes, which leave room for the longest miter spikes that their strokes
/// could have. A Grid Repeat is measured by its own box and how far its copies draw past it, found
/// from one of them or one of each way they are turned over ([`evaluated_reach`]), so grids inside
/// one another do not multiply the copies measured. An object with effects of its own is measured
/// whole, and so are a Shaper group, whose first member is not drawn, and a live object past
/// [`MAX_MEASURED_ART`].
fn evaluated_bounds(symbols: &SymbolBoxes, n: &Node, type_art: TypeArt) -> Option<Rect> {
    let inner = type_art.within(n);
    let shown = |c: &Node| if c.visible { evaluated_bounds(symbols, c, inner) } else { None };
    match &n.kind {
        _ if has_visible_effects(n) || n.is_compound_shape() || n.extras().shaper.is_some() => piece_bounds(symbols, n, type_art),
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
            children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, shown(c)))
        }
        NodeKind::Repeat(_) if is_grid(n) => match evaluated_reach(symbols, n, type_art) {
            Some([left, top, right, bottom]) => {
                n.visual_bounds_with(symbols).map(|b| Rect::new(b.x0 - left, b.y0 - top, b.x1 + right, b.y1 + bottom))
            }
            None => piece_bounds(symbols, n, type_art),
        },
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => match expand_to_measure(symbols, n) {
            Some(art) => art.iter().fold(None, |acc, c| craft_geom::union_opt(acc, shown(c))),
            None => piece_bounds(symbols, n, type_art),
        },
        _ => piece_bounds(symbols, n, type_art),
    }
}

/// Is `n` a blend that holds both a stroke and an effect? A step can take the weight of one key's
/// stroke and the corners of another, and draw a longer miter spike than either, with the effect
/// around it. A blend on a spine ([`is_blend_on_spine`]) needs no stroke, as the spine moves its
/// steps.
fn steps_pass_keys(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        return false;
    }
    let (mut stroked, mut effected) = (is_blend_on_spine(n), false);
    n.walk_art(&mut |c| {
        stroked |=
            c.appearance.painted_strokes().next().is_some() || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.has_stroke()));
        effected |= !std::ptr::eq(c, n) && (has_fx(c) || has_visible_effects(c) || has_row_raster(c));
    });
    stroked && effected
}

/// A radial, mirror or Repeater layout's copies, a spine-aligned blend's steps or the art that an
/// envelope with an effect in it whose reach follows the art's size bends
/// ([`has_proportional_effect`]), each measured by `measure` after placement. Effects run on the
/// placed or bent art, so their reach on the source need not cover what they paint: Transform at 200%
/// adds twice as much to art that an envelope makes twice as wide, and so does a zoom Radial Blur.
/// Without effects inside it, the renderer keeps the quick bounds without evaluating the copies or
/// steps; `n`'s own effects run on the placed whole and are measured by the caller. `None` too past
/// [`MAX_MEASURED_ART`] in a measure of what is drawn or of clips that draw whole
/// ([`whole_clip_bounds`]). Culling outside such a measure has no limit.
fn placed_effect_bounds(symbols: &SymbolBoxes, n: &Node, measure: &dyn Fn(&Node) -> Option<Rect>) -> Option<Rect> {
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
            let mut filled = r.boundary_area()?;
            filled.appearance = vectorcraft_doc::Appearance::default_art().into();
            let mut group = Node::group(n.id, vec![std::sync::Arc::new(filled)]);
            group.appearance.effects.clone_from(&grid.boundary_distortion.as_ref()?.effects);
            return measure(&group);
        }
        NodeKind::Repeat(r)
            if matches!(
                r.kind,
                vectorcraft_doc::RepeatKind::Radial { .. } | vectorcraft_doc::RepeatKind::Mirror { .. } | vectorcraft_doc::RepeatKind::Repeater(_)
            ) => {}
        NodeKind::Envelope { content, .. } if content.iter().any(|c| node_holds(symbols, "effect in proportion", c, has_proportional_effect)) => {}
        _ => return None,
    }
    if !distorted && !matches!(n.kind, NodeKind::Envelope { .. }) && !holds_effects(symbols, n) {
        return None;
    }
    expand_to_measure(symbols, n)?.iter().fold(None, |acc, c| craft_geom::union_opt(acc, measure(c)))
}

/// Does `n` have a visible effect, its own, on a fill or stroke of its own or on its type path
/// ([`type_path_fx`]), whose reach can depend on the size of the art it runs on: a geometry effect, a
/// Radial Blur or an SVG filter?
fn has_proportional_effect(n: &Node) -> bool {
    let proportional = |fx: &[Effect]| {
        let by_size = |e: &effects::RasterFx| matches!(e, effects::RasterFx::Pixel(effects::PixelFx::RadialBlur { .. } | effects::PixelFx::Svg(_)));
        effects::has_geometry(fx) || effects::raster_effects(fx).iter().any(by_size)
    };
    proportional(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| proportional(item_effects(i)))
        || type_path_fx(n).is_some_and(|path| has_proportional_effect(&path))
}

/// Does an object in live object `n`, or the art of a symbol instance in it, have effects that
/// [`placed_effect_bounds`] measures on the copies or steps that `n` places? An Intertwine group
/// with a geometry effect counts where it clips, as the effect reshapes the region.
fn holds_effects(symbols: &SymbolBoxes, n: &Node) -> bool {
    let mut holds = false;
    n.walk_art(&mut |c| {
        holds |= !std::ptr::eq(c, n)
            && (has_fx(c)
                || has_object_fx(c)
                || type_path_fx(c).is_some()
                || clips_by_reshaped_intertwine(symbols, c)
                || match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => symbols.has_effects(symbol),
                    _ => false,
                });
    });
    holds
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

/// [`placed_type_reach`] when `culls`, else [`drawn_type_reach`].
fn placed_type_reach_in(symbols: &SymbolBoxes, n: &Node, culls: bool) -> f64 {
    if culls { placed_type_reach(symbols, n) } else { drawn_type_reach(symbols, n) }
}

/// How far the type in `n` that has no effects of its own draws past its visual bounds, by the box
/// of its letters, strokes and type path ([`own_drawn_box`]); type with effects is measured with
/// them. Of clipping type, only what the clip shows counts ([`effects::clipping_type_in`]), and of the
/// type in a compound shape, only what the area of the shape shows ([`effects::united_type`]).
fn drawn_type_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    drawn_type_reach_in(symbols, n, TypePlace::default())
}

/// The live objects and symbol instances around type.
#[derive(Clone, Copy, Default)]
struct TypePlace {
    /// In an envelope.
    bent: bool,
    /// In an object that can place type unevenly ([`effects::stretches_type`]) or in more than one
    /// envelope, where the character strokes of type in a compound shape count.
    stretched: bool,
    /// In an object whose members join one area ([`effects::clipping_type_in`]).
    joined: bool,
    /// In a clipping path, where [`effects::clipping_type_in`] hides the symbol instances that count
    /// for nothing.
    clipping: bool,
}

impl TypePlace {
    /// Where the members of `n`, an object placed here, are.
    fn within(self, n: &Node) -> Self {
        let envelope = matches!(n.kind, NodeKind::Envelope { .. });
        let stretched = self.stretched || (self.bent && envelope) || effects::stretches_type(n);
        Self { bent: self.bent || envelope, stretched, joined: self.joined || effects::has_pathfinder(n), ..self }
    }
}

/// How far the type in the art of symbol instance `n` draws past its visual bounds
/// ([`drawn_type_reach_in`]), at the size of the art, with the type that the instance's overrides change.
fn drawn_instance_art_reach(symbols: &SymbolBoxes, n: &Node, place: TypePlace) -> f64 {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return 0.0 };
    // An instance can stretch its art, whatever it is measured for, as the reach is kept for all of them.
    let place = TypePlace { stretched: true, clipping: false, ..place };
    let measure = || {
        symbols.measure_art(symbol, |art| {
            // An instance draws its symbol's art even when that art itself is hidden.
            if art.visible {
                return drawn_type_reach_in(symbols, art, place);
            }
            let mut shown = (**art).clone();
            shown.visible = true;
            drawn_type_reach_in(symbols, &shown, place)
        })
    };
    let key = match (place.bent, place.joined) {
        (false, false) => "drawn type reach",
        (true, false) => "bent drawn type reach",
        (false, true) => "joined drawn type reach",
        (true, true) => "joined bent drawn type reach",
    };
    let reach = symbols.measured_width(key, symbol, || measuring_kept_art(measure)).unwrap_or(0.0);
    let overrides = &n.extras().symbol_overrides;
    if overrides.is_empty() {
        return reach;
    }
    // Override paths step through groups and layers only, so they cannot change type inside a live object or nested instance.
    symbols
        .measure_art(symbol, |art| {
            let parts = overrides.iter().flat_map(|o| {
                changed_parts(art, std::slice::from_ref(o)).map(|mut part| {
                    // The instance draws the art itself also when it is hidden.
                    part.visible |= o.path.is_empty();
                    part
                })
            });
            let type_parts = parts.filter(|part| matches!(part.kind, NodeKind::Text(_)));
            type_parts.map(|part| drawn_type_reach_in(symbols, &part, place)).fold(reach, f64::max)
        })
        .unwrap_or(0.0)
}

/// [`drawn_type_reach`] of `n`, placed by the objects of `place`.
fn drawn_type_reach_in(symbols: &SymbolBoxes, n: &Node, place: TypePlace) -> f64 {
    #[cfg(test)]
    DRAWN_TYPE_VISITS.set(DRAWN_TYPE_VISITS.get() + 1);
    let place = place.within(n);
    let TypePlace { bent, stretched, joined, clipping } = place;
    let members = |nodes: &[std::sync::Arc<Node>]| nodes.iter().map(|c| drawn_type_reach_in(symbols, c, place)).fold(0.0, f64::max);
    match &n.kind {
        _ if !n.visible => 0.0,
        NodeKind::Text(_) if has_object_fx(n) => 0.0,
        NodeKind::Text(_) => letters_reach(symbols, n),
        // A clip hides what the members under its clipping path draw past it, and the raster effects
        // of the clipping path's fills.
        _ if n.clips() => {
            let place = TypePlace { clipping: !joined, ..place };
            n.children().and_then(|c| c.first()).map_or(0.0, |c| {
                let clip = effects::clipping_type_in(c, joined);
                drawn_type_reach_in(symbols, &effects::without_clipped_raster(&clip), place)
            })
        }
        _ if n.is_compound_shape() && !stretched => effects::united_type(symbols.document(), n, bent).children().map_or(0.0, |c| members(c)),
        NodeKind::SymbolInstance { symbol, xf } => {
            let [a, b, c, d, _, _] = xf.as_coeffs();
            let keeps_axes = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
            let corners = if keeps_axes { 1.0 } else { std::f64::consts::SQRT_2 };
            drawn_instance_art_reach(symbols, n, place) * symbols.placed_stretch(symbol, *xf) * corners
        }
        NodeKind::Repeat(r) => {
            // Copies that enlarge a source with 9-slice guides are measured as large as they are drawn.
            r.reach_of_copies(symbols, |c| drawn_type_reach_in(symbols, c, place)) * std::f64::consts::SQRT_2
        }
        NodeKind::Blend { children, spec } => {
            let mut stroked = false;
            n.walk_art(&mut |c| stroked |= matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.has_stroke())));
            let along = spec.orientation == vectorcraft_doc::BlendOrientation::AlignToPath;
            let turned = |reach: f64| if along { reach * std::f64::consts::SQRT_2 } else { reach };
            // A step between symbol instances can show the art of one key nearly as large as the other
            // key is, and draw its type farther out than either.
            let art_reach = |c: &Node, joined: bool| drawn_instance_art_reach(symbols, c, TypePlace { joined, ..place });
            let instances = turned(effects::blend_instance_reach(symbols, n, true, joined, clipping, art_reach));
            if !stroked && instances == 0.0 {
                return turned(members(children));
            }
            // A step between keys whose characters have strokes can take the weight of one and the
            // joins of another, and draw longer miter spikes than either. Without room left to make the
            // steps, the keys count as if the steps placed type unevenly, with room for the longest spikes
            // the steps could draw ([`effects::blend_type_reach`], [`effects::blend_instance_reach`]). They
            // are measured once, so the work for blends inside one another past the limit does not double
            // with each of them.
            sharing_measured_art(|| {
                // Without character strokes, only the instances can make the steps reach past the keys.
                let unstroked = (!stroked).then(|| turned(members(children)));
                if let Some(keys) = unstroked.filter(|keys| instances <= keys + 1e-6) {
                    return keys;
                }
                let steps = effects::measuring_effects(|| expand_to_measure(symbols, n));
                match (steps, unstroked) {
                    (Some(steps), _) => {
                        let keys = unstroked.unwrap_or_else(|| turned(members(children)));
                        steps.iter().map(|c| drawn_type_reach_in(symbols, c, place)).fold(keys, f64::max)
                    }
                    (None, Some(keys)) => keys.max(instances),
                    (None, None) => {
                        let place = TypePlace { stretched: true, ..place };
                        let spikes = effects::blend_type_reach(symbols, n, true, joined);
                        turned(children.iter().map(|c| drawn_type_reach_in(symbols, c, place)).fold(spikes, f64::max)).max(instances)
                    }
                }
            })
        }
        _ => n.children().map_or(0.0, |c| members(c)),
    }
}

/// How far the content of live object `n` (a blend, envelope or repeat) can paint past its visual
/// bounds: for each object in it, how far the effects in a symbol instance's art paint past that
/// art ([`art_effects_reach`]), how far brush art can paint ([`crate::brush_fx::pad`]) and how far
/// the object's own effects paint past it ([`path_effects_reach`], [`member_effects_reach`]) or move
/// the region that it clips to ([`reshaped_region_reach`]), and how far the art that an envelope in
/// `n` bends paints past that envelope ([`bent_members_reach`]), on the farthest side; for a path whose
/// live-effect plug-ins paint their pieces, how far its pieces and their brush art reach past it
/// ([`painted_cull_bounds`]). Without `culls`, the steps of the blends
/// in it count too ([`blend_steps_reach`]). 0 for a clipped Repeater, whose source effects cannot
/// escape its boundary, and for any other kind of object. An envelope with Distort Appearance bakes
/// the effects in its symbols' art into the paths it draws, in Outline view too, so the effects in
/// symbol art in such an envelope are measured as Preview draws them ([`art_effects_reach_in`]).
/// With `culls`, for bounds that leave room rather than measure what is drawn, type counts as far as
/// it can paint past its box as `n` places it ([`placed_type_reach`]), in symbol art too, and objects
/// with effects count with the room culling leaves them, and brush art as far as it can run at the
/// corners of its paths. Brush art along glyphs starts where they end, so the room of brushed type is
/// the two together. `type_art` is how the art around `n` draws
/// the type in it.
fn live_content_reach(symbols: &SymbolBoxes, n: &Node, culls: bool, type_art: TypeArt) -> f64 {
    live_reach(symbols, n, culls, type_art, true)
}

/// [`live_content_reach`], and with `brushes` false without the room for brush art.
fn live_reach(symbols: &SymbolBoxes, n: &Node, culls: bool, type_art: TypeArt, brushes: bool) -> f64 {
    if !vectorcraft_doc::live::is_live(n) || is_clipped_repeater(n) {
        return 0.0;
    }
    let baking = Baking::of(n);
    let type_reach = if culls { placed_type_reach(symbols, n) } else { 0.0 };
    let mut reach = type_reach;
    // What `n` and the objects in it can do to the corners of the paths they hold.
    let around = if culls { vectorcraft_doc::brush_room::Reshaping::within(n) } else { Default::default() };
    walk_shown_art(n, culls, baking, false, None, &mut |c, baked, held| {
        let glyphs = if matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) { type_reach } else { 0.0 };
        let own = match painted_bounds_past(symbols, c, if culls { crate::brush_fx::pad } else { crate::brush_fx::edge_pad }) {
            Some(b) => match (b, c.visual_bounds_with(symbols)) {
                (Some(b), Some(v)) => [v.x0 - b.x0, v.y0 - b.y0, b.x1 - v.x1, b.y1 - v.y1].into_iter().fold(0.0, f64::max),
                _ => 0.0,
            },
            None => {
                let art = if held { 0.0 } else { art_effects_reach_in(symbols, c, culls, baked) };
                let pad = match (brushes, culls) {
                    (false, _) => 0.0,
                    (true, true) => crate::brush_fx::pad_inside(symbols, c, around),
                    (true, false) => crate::brush_fx::edge_pad(symbols, c),
                };
                art.max(path_effects_reach(symbols, c, culls)).max(glyphs) + pad
            }
        };
        reach = reach.max(own);
    });
    let steps = if culls { 0.0 } else { blend_steps_reach(symbols, n, type_art) };
    let (region, bent) = match type_art {
        TypeArt::Bent => (0.0, 0.0),
        _ => (reshaped_region_reach(symbols, n), bent_members_reach(symbols, n, culls)),
    };
    reach.max(steps).max(region).max(bent).max(member_effects_reach(symbols, n, culls, type_art, baking))
}

/// Where an object stands to the envelopes with Distort Appearance, which bake the effects of the
/// art in them into the paths they draw, whatever the layers in and around them are set to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Baking {
    /// Neither in such an envelope nor around one.
    Apart,
    /// Around one: measured as Preview draws it, so that the envelope in it is.
    Around,
    /// In one, or one itself.
    Within,
}

impl Baking {
    /// Of `n` by what it is and holds. The art of a symbol instance is measured by what it holds
    /// itself ([`art_type_reach`]).
    fn of(n: &Node) -> Self {
        use std::ops::ControlFlow::{Break, Continue};
        let bakes = |c: &Node| matches!(&c.kind, NodeKind::Envelope { options, .. } if options.distort_appearance);
        if bakes(n) {
            Self::Within
        } else if n.try_walk(&mut |c| if bakes(c) { Break(()) } else { Continue(()) }).is_break() {
            Self::Around
        } else {
            Self::Apart
        }
    }

    /// Of `c`, a member of the object that `self` is of.
    fn member(self, c: &Node) -> Self {
        if self == Self::Around { Self::of(c) } else { self }
    }

    /// Is the object measured with the effects that a layer whose Preview is off leaves out?
    fn keeps_effects(self) -> bool {
        self != Self::Apart
    }
}

/// Visits `n` and the source art in it as [`Node::walk_art`] does, each with whether it is measured
/// as an envelope with Distort Appearance bakes it. `baking` is that of `n`.
fn walk_baking(n: &Node, baking: Baking, f: &mut impl FnMut(&Node, bool)) {
    f(n, baking.keeps_effects());
    let members = match &n.kind {
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    };
    for c in members {
        walk_baking(c, baking.member(c), f);
    }
}

/// Visits `n` and the source art in it whose paint can show. Unless `culls`, that leaves out the
/// sources of a clipped Repeater, whose boundary holds what they paint, and the members under the
/// clipping path of a clip group or clipping layer, which hides what they paint past it. The clip
/// hides the raster effects of the clipping path's fills too ([`effects::without_clipped_raster`]).
/// Unless `culls`, each object is visited in the mode its layers draw it in, and without its own
/// effects where that is outline, as [`as_layers_draw`] leaves them out. They stay in and around an
/// envelope with Distort Appearance, as in [`member_effects_reach`], and when `kept`, in an object
/// that draws in Preview by its evaluated art. `baking` is that of `n`, and `f` takes whether each
/// object is measured as such an envelope bakes it, as in [`walk_baking`], and whether it is held:
/// in an object with visible effects inside the one the walk starts at, which [`member_reach`]
/// measures with everything in it. `held` is that of `n`, `None` where the walk starts. With `culls`,
/// none is held.
fn walk_shown_art(n: &Node, culls: bool, baking: Baking, kept: bool, held: Option<bool>, f: &mut impl FnMut(&Node, bool, bool)) {
    if culls {
        walk_baking(n, baking, &mut |c, baked| f(c, baked, false));
        return;
    }
    let keeps = kept || baking.keeps_effects();
    let mode = crate::placed_document::LayerMode::now().and_then(|m| m.inside(n));
    let _mode = mode.filter(|m| !(keeps && m.outline)).map(crate::placed_document::LayerMode::enter);
    let outline = draws_in_outline();
    let plain = if outline && !keeps { without_own_effects(n) } else { None };
    let shown = plain.as_ref().unwrap_or(n);
    f(shown, baking.keeps_effects(), held == Some(true));
    let kept = kept || !outline && (has_object_fx(n) || effects::has_pathfinder(n));
    let held = Some(held.is_some_and(|held| held || has_visible_effects(shown)));
    for (_, c) in shown_members(n, culls) {
        if n.clips() && !outline {
            walk_shown_art(&effects::without_clipped_raster(c), culls, baking.member(c), kept, held, f);
        } else {
            walk_shown_art(c, culls, baking.member(c), kept, held, f);
        }
    }
}

/// Is art on this thread being drawn or measured in outline, in Outline view or in a layer whose
/// Preview is off?
pub(super) fn draws_in_outline() -> bool {
    crate::placed_document::LayerMode::now().is_some_and(|m| m.outline)
}

/// The members of `n` ([`art_members`]) that can paint past it, by index: the clipping path when `n`
/// clips, else all. Art drawn in outline shows the members under a clipping path without the clip, so
/// all count there too ([`draws_in_outline`]), and when `culls`.
fn shown_members(n: &Node, culls: bool) -> impl Iterator<Item = (usize, &Arc<Node>)> {
    let only = n.clipping_path_index().filter(|_| !culls && !draws_in_outline());
    art_members(n).iter().enumerate().filter(move |(i, _)| only.is_none_or(|clip| clip == *i))
}

/// How the object around some art draws the type in that art.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeArt {
    /// As it draws on its own.
    Live,
    /// As part of one area, that of a compound shape or of a Pathfinder effect's result, which takes
    /// none of the raster effects on the type's own fills and strokes.
    Area,
    /// As outlines, except the type in the art of symbol instances ([`outlines_type`]).
    Outlined,
    /// As outlines, the type in the art of symbol instances included: in an envelope.
    Bent,
}

impl TypeArt {
    /// How the type in `n` is drawn, for `n` in art whose type is drawn as `self`.
    fn within(self, n: &Node) -> Self {
        match self {
            _ if n.is_compound_shape() => Self::Area,
            _ if matches!(n.kind, NodeKind::Envelope { .. }) => Self::Bent,
            Self::Live | Self::Area if outlines_type(n) => Self::Outlined,
            _ => self,
        }
    }
}

/// Is `n` type that is drawn as its outlines only for the raster effects on its own fills and strokes
/// ([`effects::has_type_row_raster`]), which leave the outlines where its glyphs are? Such type is
/// measured as other type is ([`own_drawn_box`]), with each fill and stroke grown by its effects.
pub(super) fn outlined_for_rows(n: &Node) -> bool {
    effects::has_type_row_raster(n) && !outlines_type(n)
}

/// Does `n` reshape itself, when it is type, or draw the type in it as outlines: an envelope, type
/// with a geometry effect, on itself or on a fill or stroke of its own, a perspective, a 3D effect or a
/// Pathfinder effect, a group or layer with a geometry, 3D or cutting Pathfinder effect, and a blend,
/// repeat, Intertwine group or symbol instance whose own effects draw its evaluated art
/// ([`effects::outline_art`])? Crop Marks and Vector Halftone draw the object itself. A compound
/// shape's area takes none of its members' effects.
fn outlines_type(n: &Node) -> bool {
    let own = &n.appearance.effects;
    match &n.kind {
        NodeKind::Envelope { .. } => true,
        // Revolve builds no art from type.
        NodeKind::Text(_) => effects::reshapes_letters(n),
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let cuts = || effects::cuts_members(n);
            // A 3D effect on one of its own fills or strokes leaves its members as they are.
            let solid = || own.iter().any(|e| e.visible && effects::is_three_d(&e.id));
            !n.is_compound_shape() && (effects::has_geometry(own) || cuts() || solid())
        }
        NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } | NodeKind::SymbolInstance { .. } => {
            let object_itself = |id: &str| id == effects::CROP_MARKS || id == effects::addons::halftone::HALFTONE;
            own.iter().any(|e| e.visible && !object_itself(&e.id)) || n.projection().is_some() || has_instance_row_effects(n)
        }
        _ => false,
    }
}

/// How far the effects of a group, type, an image, a symbol instance, a placed document or a live
/// object in `n`, those of its own fills and strokes included, paint past that object's visual
/// bounds, on its farthest side ([`member_reach`]). `type_art` is how the art around `n` draws the
/// type in it. A clip hides what the effects of the members under its clipping path paint past it
/// ([`shown_members`]), and the raster effects of the clipping path's fills
/// ([`effects::without_clipped_raster`]). `baking` is that of `n`. 0 for a clipped Repeater, as in
/// [`live_content_reach`]. A clipping path that is or holds an Intertwine group with effects paints
/// nothing ([`Node::clip_paint`]), so it does not count. [`reshaped_region_reach`] measures the region
/// that its geometry effects reshape. The members of a layer are measured in the mode its Layer Options
/// draw it in, except that a layer whose Preview is off stays in Preview in or around an envelope with
/// Distort Appearance ([`Baking`]).
fn member_effects_reach(symbols: &SymbolBoxes, n: &Node, culls: bool, type_art: TypeArt, baking: Baking) -> f64 {
    let mode = crate::placed_document::LayerMode::now().and_then(|m| m.inside(n));
    let _mode = mode.filter(|m| !(baking.keeps_effects() && m.outline)).map(crate::placed_document::LayerMode::enter);
    let type_art = type_art.within(n);
    let clip = n.clipping_path_index();
    let art_of = |i: usize| if clip.is_some_and(|clip| clip != i) { TypeArt::Live } else { type_art };
    let paints = |i: usize, c: &Node| !(Some(i) == clip && holds_effected_intertwine(symbols, c));
    let members = shown_members(n, culls).filter(|(i, c)| c.visible && paints(*i, c));
    let reach = |(i, c): (usize, &Arc<Node>)| {
        let shown = if Some(i) == clip { effects::without_clipped_raster(c) } else { std::borrow::Cow::Borrowed(&**c) };
        member_reach(symbols, &shown, culls, art_of(i), baking.member(c))
    };
    members.map(reach).fold(0.0, f64::max)
}

/// Is `n` a clip group or clipping layer whose clipping path, shown or hidden, is or holds an
/// Intertwine group with a visible geometry effect?
fn clips_by_reshaped_intertwine(symbols: &SymbolBoxes, n: &Node) -> bool {
    n.clipping_path().is_some_and(|c| holds_reshaped_intertwine(symbols, c))
}

/// How far the regions that the clip groups and clipping layers in live object `n` clip to reach past
/// their visual bounds, on the farthest side, where an Intertwine group with a geometry effect
/// reshapes the region ([`clips_by_reshaped_intertwine`], [`effects::clip_outline`]). A clip hides
/// what the clips in it show past it, so only the outermost ones count. 0 in an envelope, which
/// leaves the effect out of the region, and for objects with effects of their own, which are measured
/// with everything in them ([`member_reach`]).
fn reshaped_region_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    if matches!(n.kind, NodeKind::Envelope { .. }) || n.is_compound_shape() {
        return 0.0;
    }
    if n.clips() {
        if !clips_by_reshaped_intertwine(symbols, n) {
            return 0.0;
        }
        let region = n.clipping_path().and_then(|c| clip_region_box(c));
        return past_box(region, n.visual_bounds_with(symbols));
    }
    let members = art_members(n).iter().filter(|c| c.visible && !has_visible_effects(c));
    members.map(|c| reshaped_region_reach(symbols, c)).fold(0.0, f64::max)
}

/// [`member_effects_reach`] of one object, `c`, in art whose type is drawn as `type_art`. An object
/// with visible effects is measured with everything in it, so only the outermost ones are: by what
/// it draws ([`piece_bounds`]), without the raster effects on the own fills and strokes of the type in
/// it where that is part of an area ([`without_type_rows`]). Type without effects is measured by its
/// type path for the effects on that ([`type_path_reach`]), and a symbol instance in an envelope by
/// its art ([`art_type_reach`]). When `culls`, the object is measured with the room culling leaves
/// ([`cull_bounds`]). In an envelope, the Intertwine groups with effects in `c` are measured as the
/// plain groups it bends ([`with_bent_intertwines`]). `baking` is that of `c`.
/// Apart from envelopes with Distort Appearance, effects that Outline view or a layer whose Preview
/// is off leaves out do not count: the drawn measure takes `c` without them ([`as_layers_draw`]), and
/// [`cull_bounds`] measures it so. In or around such an envelope, the layers in an object with visible
/// effects whose Preview is off are measured in Preview ([`with_layers_in_preview`]).
fn member_reach(symbols: &SymbolBoxes, c: &Node, culls: bool, type_art: TypeArt, baking: Baking) -> f64 {
    if matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return 0.0;
    }
    if let std::borrow::Cow::Owned(plain) = without_type_rows(c, type_art) {
        return member_reach(symbols, &plain, culls, type_art, baking);
    }
    let baked = baking.keeps_effects();
    let effected = has_visible_effects(c);
    let shown = if baked && effected { with_layers_in_preview(c) } else { None };
    let c = shown.as_ref().unwrap_or(c);
    if !culls
        && !baked
        && (effected || matches!(c.kind, NodeKind::Text(_)))
        && let std::borrow::Cow::Owned(plain) = as_layers_draw(c)
    {
        return member_reach(symbols, &plain, culls, type_art, baking);
    }
    match &c.kind {
        _ if effected || matches!(c.kind, NodeKind::Text(_)) => {}
        NodeKind::SymbolInstance { .. } => return if type_art == TypeArt::Bent { art_type_reach(symbols, c, culls, true, baked) } else { 0.0 },
        _ => return member_effects_reach(symbols, c, culls, type_art, baking),
    }
    if !culls {
        return if effected {
            past_box(piece_bounds(symbols, c, type_art), c.visual_bounds_with(symbols))
        } else {
            type_path_reach(symbols, c, culls)
        };
    }
    if effected {
        let (shown, left) = with_bent_intertwines(symbols, c, Bend { bent: type_art == TypeArt::Bent, baked, culls });
        past_box(cull_bounds(symbols, &shown), c.visual_bounds_with(symbols)) + left
    } else {
        type_path_reach(symbols, c, culls)
    }
}

/// How far the art that the envelopes in live object `n` bend paints past the visual bounds of each,
/// on the farthest side, when it holds an effect whose reach follows the size of the bent art
/// ([`placed_effect_bounds`]). 0 in an envelope, which measures all the art it bends itself, and in a
/// clip, which hides what its members paint past it. Objects with effects of their own are measured
/// with everything in them ([`member_reach`]).
fn bent_members_reach(symbols: &SymbolBoxes, n: &Node, culls: bool) -> f64 {
    if matches!(n.kind, NodeKind::Envelope { .. }) || n.clips() || n.is_compound_shape() {
        return 0.0;
    }
    let reach = |c: &Arc<Node>| match &c.kind {
        NodeKind::Envelope { .. } => {
            let bent = if culls { placed_live_effect_bounds(symbols, c) } else { placed_drawn_bounds(symbols, c, TypeArt::Live) };
            past_box(bent, c.visual_bounds_with(symbols))
        }
        _ => bent_members_reach(symbols, c, culls),
    };
    art_members(n).iter().filter(|c| c.visible && !has_visible_effects(c)).map(reach).fold(0.0, f64::max)
}

/// [`member_reach`] of the art of symbol instance `n` when its type is drawn as outlines, with
/// `bent` as an envelope draws them ([`TypeArt`]), measured as Preview draws it when `baked` is true
/// and in the current layer mode otherwise, as [`art_effects_reach_in`] measures art. An envelope with
/// Distort Appearance in the art itself bakes what it holds, in Outline view too ([`Baking`],
/// [`baked_art_reach`]). The reaches in Outline view, in Preview and with `baked` are kept apart
/// ([`placed_art_reach`]). 0 for any other kind of object.
fn art_type_reach(symbols: &SymbolBoxes, n: &Node, culls: bool, bent: bool, baked: bool) -> f64 {
    let type_art = if bent { TypeArt::Bent } else { TypeArt::Outlined };
    let outline = crate::placed_document::LayerMode::now().filter(|m| m.outline);
    let [in_preview, in_outline, in_baked] = match (bent, culls) {
        (false, false) => ["outlined type art reach", "outlined type art reach in Outline view", "baked outlined type art reach"],
        (false, true) => ["outlined type art room", "outlined type art room in Outline view", "baked outlined type art room"],
        (true, false) => ["bent type art reach", "bent type art reach in Outline view", "baked bent type art reach"],
        (true, true) => ["bent type art room", "bent type art room in Outline view", "baked bent type art room"],
    };
    let kind = match outline {
        _ if baked => in_baked,
        Some(_) => in_outline,
        None => in_preview,
    };
    placed_art_reach(symbols, n, kind, &|art| {
        let _preview = outline.filter(|_| baked).map(|m| crate::placed_document::LayerMode { outline: false, ..m }.enter());
        match outline {
            _ if baked => member_reach(symbols, art, culls, type_art, Baking::Within),
            None => member_reach(symbols, art, culls, type_art, Baking::of(art)),
            Some(m) => {
                let drawn = member_reach(symbols, art, culls, type_art, Baking::Apart);
                let _preview = crate::placed_document::LayerMode { outline: false, ..m }.enter();
                drawn.max(baked_art_reach(symbols, art, Baking::of(art), culls, type_art))
            }
        }
    })
}

/// [`member_reach`] of the outermost envelopes with Distort Appearance in symbol art `n`, `n` itself
/// included, measured in the mode on this thread: 0 without any. `baking` is that of `n`.
fn baked_art_reach(symbols: &SymbolBoxes, n: &Node, baking: Baking, culls: bool, type_art: TypeArt) -> f64 {
    match baking {
        Baking::Apart => 0.0,
        Baking::Within => member_reach(symbols, n, culls, type_art, baking),
        Baking::Around => {
            let type_art = type_art.within(n);
            let members = art_members(n).iter().filter(|c| c.visible);
            members.map(|c| baked_art_reach(symbols, c, baking.member(c), culls, type_art)).fold(0.0, f64::max)
        }
    }
}

/// How far `measure` finds that the effects in the art of symbol instance `n` reach, given that art
/// as the linear part of the instance's transform places it, as in [`art_effects_reach`], or through
/// the symbol's 9-slice guides when that reaches farther ([`SymbolBoxes::place_for_reach`]). What an
/// overridden paint adds that the box of the instance leaves out counts too, and art with hidden members is measured
/// with and without them, as in [`art_reach_past`]. `symbols` keeps the reach of art without
/// overrides as `kind`, for each scale of its strokes ([`SymbolBoxes::part_reach`]). Past
/// the limit of [`SymbolBoxes::measure_unkept_reach`], art with overrides takes a reach kept for that
/// scale and for the paints that they change. Past the limit on placed objects the reach is estimated
/// from the art as it is stored. 0 for art without effects and any other kind of object.
fn placed_art_reach(symbols: &SymbolBoxes, n: &Node, kind: &'static str, measure: &dyn Fn(&Node) -> f64) -> f64 {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return 0.0 };
    if !symbols.has_effects(symbol) {
        return 0.0;
    }
    let [m0, m1, m2, m3, _, _] = xf.as_coeffs();
    let reach = |shown: &Node, boxes: &[&Node]| {
        let others = boxes.iter().filter(|n| !std::ptr::eq(**n, shown));
        let added = others.map(|n| past_box(shown.visual_bounds_with(symbols), n.visual_bounds_with(symbols))).fold(0.0, f64::max);
        // An instance draws the root of its symbol's art even when that is hidden.
        let mut shown = shown.clone();
        shown.visible = true;
        added + measure(&shown)
    };
    let past = |art: &Node, overrides: &[SymbolOverride], [m0, m1, m2, m3]: [f64; 4]| {
        let linear = Affine::new([m0, m1, m2, m3, 0.0, 0.0]);
        let whole = || reach_past_art(art, overrides, linear, reach);
        let Some(map) = symbols.slice_map(symbol, linear) else { return whole() };
        let past_limit = std::cell::Cell::new(false);
        let sliced = |shown: &Node, boxes: &[&Node]| {
            let place = |n: &Node| if past_limit.get() { None } else { symbols.place_for_reach(&map, n) };
            let others = boxes.iter().filter(|n| !std::ptr::eq(**n, shown));
            match (place(shown), others.map(|n| place(n)).collect::<Option<Vec<Node>>>()) {
                (Some(shown), Some(boxes)) => reach(&shown, &boxes.iter().collect::<Vec<_>>()),
                _ => {
                    past_limit.set(true);
                    0.0
                }
            }
        };
        let placed = reach_past_art(art, overrides, Affine::IDENTITY, sliced);
        if past_limit.get() {
            let stored = reach_past_art(art, overrides, Affine::IDENTITY, reach);
            return stored * std::f64::consts::SQRT_2 * symbols.placed_stretch(symbol, linear).max(1.0);
        }
        // An image has room for the effects on the art placed without the guides, as in
        // [`art_effects_reach`], and Use Preview Bounds measures that room. The guides can also leave a
        // cell of art smaller than its natural size empty, where the reach without them stands in for
        // others past the limit.
        placed.max(whole())
    };
    let overrides = &n.extras().symbol_overrides;
    let linear = [m0, m1, m2, m3];
    // The box of an instance that scales its strokes is that of the art with the overrides.
    let unkept = |art: &Arc<Node>| if scales_art_strokes(n) { past(&dynamic_art(art, n), &[], linear) } else { past(art, overrides, linear) };
    if !overrides.is_empty()
        && let Some(reach) = symbols.measure_unkept_reach(symbol, unkept)
    {
        return reach;
    }
    let measure = |strokes: f64, linear: [f64; 4]| {
        let shown = |art: &Arc<Node>| match strokes == 1.0 {
            true => past(art, overrides, linear),
            false => past(&art_to_measure(art, overrides, strokes), &[], linear),
        };
        measuring_kept_art(|| symbols.measure_art(symbol, shown)).unwrap_or(0.0)
    };
    let change = ArtChange { overrides, by_value: reach_by_value(symbols, symbol, overrides), strokes: n.art_stroke_scale() };
    symbols.part_reach(sized_apart(kind), symbol, change, linear, &measure)
}

/// The name that a reach of art with the room culling leaves is kept by ([`art_type_reach`]): one of its
/// own while [`crate::brush_fx::without_points`] measures, so that culling never uses the smaller room.
fn sized_apart(kind: &'static str) -> &'static str {
    match kind {
        _ if !crate::brush_fx::leaves_points_out() => kind,
        "outlined type art room" => "sized outlined type art room",
        "outlined type art room in Outline view" => "sized outlined type art room in Outline view",
        "baked outlined type art room" => "sized baked outlined type art room",
        "bent type art room" => "sized bent type art room",
        "bent type art room in Outline view" => "sized bent type art room in Outline view",
        "baked bent type art room" => "sized baked bent type art room",
        _ => kind,
    }
}

/// [`art_effects_reach`] of symbol instance `n`, and when its own effects draw the type in its art as
/// outlines ([`outlines_type`]), or `type_art` says that an envelope around it does, also how far
/// the objects in the art reach with the raster effects on that type's own fills and strokes
/// ([`art_type_reach`]). 0 for any other kind of object.
fn outlined_art_effects_reach(symbols: &SymbolBoxes, n: &Node, culls: bool, type_art: TypeArt) -> f64 {
    let reach = art_effects_reach(symbols, n, culls);
    let bent = type_art == TypeArt::Bent;
    if bent || outlines_type(n) { reach.max(art_type_reach(symbols, n, culls, bent, true)) } else { reach }
}

/// The members of `n` that its art is made from: a Repeater's without its boundary, and none for a
/// clipped Repeater, whose boundary holds whatever its copies paint.
fn art_members(n: &Node) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.clipped) => &[],
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], |c| c.as_slice()),
    }
}

/// Does `n` have a visible effect of its own, or other art that only object effects draw
/// ([`has_object_fx`])?
fn has_visible_effects(n: &Node) -> bool {
    has_object_fx(n) || n.appearance.effects.iter().any(|e| e.visible)
}

/// Does `n` have a raster effect on a fill or stroke of its own that paints?
fn has_row_raster(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| paints(i) && !effects::raster_effects(item_effects(i)).is_empty())
}

/// `n` without the raster effects on the own fills and strokes of the type in it that is part of an
/// area ([`TypeArt::Area`]), which takes none of them. Type that is reshaped ([`outlines_type`]), or
/// that an object in `n` draws as outlines ([`TypeArt::within`]), keeps them.
fn without_type_rows(n: &Node, type_art: TypeArt) -> std::borrow::Cow<'_, Node> {
    fn holds(n: &Node, type_art: TypeArt) -> bool {
        match &n.kind {
            NodeKind::Text(_) => type_art == TypeArt::Area && !outlines_type(n) && has_row_raster(n),
            _ => {
                let inner = type_art.within(n);
                n.children().is_some_and(|c| c.iter().any(|c| holds(c, inner)))
            }
        }
    }
    fn strip(n: &mut Node, type_art: TypeArt) {
        if matches!(n.kind, NodeKind::Text(_)) {
            for item in &mut n.appearance.items {
                item.effects_mut().retain(|e| effects::is_geometry(&e.id));
            }
        }
        let inner = type_art.within(n);
        for c in n.children_mut().into_iter().flatten() {
            if holds(c, inner) {
                strip(Arc::make_mut(c), inner);
            }
        }
    }
    if !holds(n, type_art) {
        return std::borrow::Cow::Borrowed(n);
    }
    let mut plain = n.clone();
    strip(&mut plain, type_art);
    std::borrow::Cow::Owned(plain)
}

/// Is `n` an Intertwine group with a visible geometry effect of its own?
fn is_reshaped_intertwine(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Intertwine { .. }) && effects::has_geometry(&n.appearance.effects)
}

/// Is or holds `n` an Intertwine group with a visible geometry effect, in symbol art too?
fn holds_reshaped_intertwine(symbols: &SymbolBoxes, n: &Node) -> bool {
    node_holds(symbols, "reshaped Intertwine group", n, is_reshaped_intertwine)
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

/// Is `n` an Intertwine group with a visible effect of its own? An envelope around the group draws
/// that effect on the plain group that it makes of it.
fn is_effected_intertwine(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Intertwine { .. }) && n.appearance.effects.iter().any(|e| e.visible)
}

/// Is or holds `n` an Intertwine group with a visible effect, in symbol art too?
fn holds_effected_intertwine(symbols: &SymbolBoxes, n: &Node) -> bool {
    node_holds(symbols, "Intertwine group with effects", n, is_effected_intertwine)
}

/// Is or holds the art of the symbol named `symbol`, or of a symbol an instance in it shows, an
/// Intertwine group with a visible effect?
fn art_holds_effected_intertwine(symbols: &SymbolBoxes, symbol: &str) -> bool {
    art_holds(symbols, "Intertwine group with effects", symbol, is_effected_intertwine)
}

/// How [`with_bent_intertwines`] measures an object.
#[derive(Clone, Copy)]
struct Bend {
    /// Whether an envelope around the object bends it.
    bent: bool,
    /// Whether an envelope bakes the effects in symbol art, as in [`art_type_reach`].
    baked: bool,
    /// Whether to leave the room culling leaves, as in [`art_type_reach`].
    culls: bool,
}

/// `n` with each Intertwine group that has effects, `n` itself or in it at any depth, as the plain
/// group with those effects that an envelope around it bends: `n` as it is when it is not bent. A
/// symbol instance whose art holds such a group becomes that art, while the art placed for `n` stays
/// within `limit` objects, those in opacity masks included. The number returned is how far the
/// farthest of the instances past the limit, which stay instances, paints past its box
/// ([`art_type_reach`]): 0 when there are none. Clip groups and clipping layers keep their members,
/// whose effects do not show past them ([`member_effects_reach`]), and so does an envelope, which
/// measures its own as bent.
fn with_bent_intertwines_within<'a>(symbols: &SymbolBoxes, n: &'a Node, how: Bend, limit: u64) -> (std::borrow::Cow<'a, Node>, f64) {
    fn holds(symbols: &SymbolBoxes, n: &Node) -> bool {
        match &n.kind {
            NodeKind::Envelope { .. } => false,
            _ if !n.visible || n.clips() => false,
            _ if is_effected_intertwine(n) => true,
            NodeKind::SymbolInstance { symbol, .. } => art_holds_effected_intertwine(symbols, symbol),
            _ => n.children().is_some_and(|c| c.iter().any(|c| holds(symbols, c))),
        }
    }
    fn bend(symbols: &SymbolBoxes, n: &mut Node, how: Bend, left: &mut u64, past: &mut f64) {
        let doc = Some(symbols.document());
        let plain = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let count = symbols.symbol(symbol).map_or(0, |s| s.art.count_with_masks() as u64);
                let Some(rest) = left.checked_sub(count) else {
                    *past = past.max(art_type_reach(symbols, n, how.culls, true, how.baked));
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
                bend(symbols, Arc::make_mut(c), how, left, past);
            }
        }
    }
    if !how.bent || !holds(symbols, n) {
        return (std::borrow::Cow::Borrowed(n), 0.0);
    }
    let (mut group, mut left, mut past) = (n.clone(), limit, 0.0);
    bend(symbols, &mut group, how, &mut left, &mut past);
    (std::borrow::Cow::Owned(group), past)
}

/// [`with_bent_intertwines_within`] of [`effects::SYMBOL_ART_MAX_NODES`] objects.
fn with_bent_intertwines<'a>(symbols: &SymbolBoxes, n: &'a Node, how: Bend) -> (std::borrow::Cow<'a, Node>, f64) {
    with_bent_intertwines_within(symbols, n, how, effects::SYMBOL_ART_MAX_NODES)
}

/// The box of what `n`, a member of a live object or a piece it places, draws on its own:
/// [`painted_reach`] of `n`, with each type in it measured by its letters, and without the raster
/// effects on the own fills and strokes of the type that is part of an area
/// ([`without_type_rows`]). An Intertwine group with effects that an envelope bends is
/// measured as a plain group ([`with_bent_intertwines`]). Art that paints past its measured box
/// ([`paints_past_measure`]) is measured with the room it needs ([`unspiked_bounds`]).
fn piece_bounds(symbols: &SymbolBoxes, n: &Node, type_art: TypeArt) -> Option<Rect> {
    if ViewItems::leave_out(n) {
        return None;
    }
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return painted_reach(symbols, n);
    }
    let n = &*without_type_rows(n, type_art);
    // The effects that the layers drawn in outline leave out are already out of `n`, as in
    // [`outlined_art_effects_reach`].
    let (shown, left) = with_bent_intertwines(symbols, n, Bend { bent: type_art == TypeArt::Bent, baked: true, culls: false });
    let n = &*shown;
    if node_holds(symbols, "art past its measure", n, paints_past_measure) {
        return unspiked_bounds(symbols, n).map(|b| b.inflate(left, left));
    }
    painted_reach_in(symbols, n, Some(type_art)).map(|b| b.inflate(left, left))
}

/// Whether the reach of the art of the symbol named `symbol` depends on every value in `overrides`:
/// the art holds an effect that a color or an opacity can reshape.
fn reach_by_value(symbols: &SymbolBoxes, symbol: &str, overrides: &[SymbolOverride]) -> bool {
    !overrides.is_empty() && art_holds(symbols, "effect shaped by paint", symbol, effects::has_effect_shaped_by_paint)
}

/// How much of the room [`cull_bounds`] leaves past a grid, radial or mirror repeat `n` is there for
/// the brush art of the copies. 0 for any other object, and for a repeat that holds, in symbol art
/// too, an object with effects or one that can enlarge or change the brush art in it: a compound
/// shape, a blend, an envelope, a Repeater, a placed document or type with an inline graphic.
pub(super) fn repeat_brush_room(symbols: &SymbolBoxes, n: &Node) -> f64 {
    let changes_art = |n: &Node| {
        has_own_effects(n)
            || has_object_fx(n)
            || n.is_compound_shape()
            || match &n.kind {
                NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::PlacedDocument(_) => true,
                NodeKind::Repeat(r) => matches!(r.kind, vectorcraft_doc::RepeatKind::Repeater(_)),
                NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
                _ => false,
            }
    };
    if !matches!(n.kind, NodeKind::Repeat(_)) || node_holds(symbols, "art that changes brush art", n, changes_art) {
        return 0.0;
    }
    live_content_reach(symbols, n, true, TypeArt::Live) - live_reach(symbols, n, true, TypeArt::Live, false)
}

/// How far the effects of path or compound path `n` (a drop shadow, a glow, a geometry effect)
/// paint past its visual bounds, on its farthest side ([`visual_bounds_in`]), with the room culling
/// leaves for its strokes when `culls`: 0 when it has no visible effects, and for any other kind of
/// object.
fn path_effects_reach(symbols: &SymbolBoxes, n: &Node, culls: bool) -> f64 {
    if has_fx(n) { past_box(visual_bounds_in(symbols, n, !culls), n.visual_bounds_with(symbols)) } else { 0.0 }
}

/// How far the effects in the art of symbol instance `n` (and in the art of the symbols the
/// instances in it show) paint past that art's visual bounds, on its farthest side, measured on the
/// art as the instance places it before its effects run: 0 when the art has no visible effects, and
/// for any other kind of object. In Outline view it is also how far the members of a clip group or
/// clipping layer in the art draw past the clip. The reach is the same wherever the art is moved
/// to, so the art is placed by the linear part of the instance's transform alone, with the instance's
/// overrides on it and its strokes scaled as the instance scales them ([`Node::art_stroke_scale`]),
/// and `symbols` keeps the reach for each symbol, set of paints that the instance overrides, stroke
/// scale and linear part, up to a limit ([`SymbolBoxes::effects_reach`],
/// [`SymbolBoxes::outline_reach`]). When `culls`, the art counts with the room culling leaves
/// ([`cull_bounds`]), else without the room for spikes that its strokes do not have
/// ([`unspiked_bounds`]).
fn art_effects_reach(symbols: &SymbolBoxes, n: &Node, culls: bool) -> f64 {
    art_effects_reach_in(symbols, n, culls, false)
}

/// [`art_effects_reach`], measured as Preview draws the art when `baked` is true: in an envelope
/// with Distort Appearance, which bakes the art's effects into its paths in Outline view too.
fn art_effects_reach_in(symbols: &SymbolBoxes, n: &Node, culls: bool, baked: bool) -> f64 {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return 0.0 };
    let [m0, m1, m2, m3, _, _] = xf.as_coeffs();
    let linear = [m0, m1, m2, m3];
    let overrides = &n.extras().symbol_overrides;
    let change = || ArtChange { overrides, by_value: reach_by_value(symbols, symbol, overrides), strokes: n.art_stroke_scale() };
    // Outline view draws no effects in a symbol's art, so they reach nowhere there, except in a
    // template layer in the art or in the art of a symbol an instance in it shows, which stays in
    // Preview. Outline view also draws the members of a clip group or clipping layer in that art
    // whole, past the clip that the instance's visual box stops at, with or without effects. Such
    // art is measured in Outline view, where the effects of the groups that hold a template layer
    // are not drawn, once for each symbol, stroke scale and linear part up to the limit of
    // [`SymbolBoxes::outline_reach`], which keeps these reaches apart from the ones measured in
    // Preview, the mode an instance in a template layer is drawn in.
    if crate::placed_document::LayerMode::now().is_some_and(|m| m.outline) && !baked {
        if !(art_holds(symbols, "clip", symbol, clips_art)
            || symbols.has_effects(symbol) && art_holds(symbols, "template layer", symbol, Node::is_template))
        {
            return 0.0;
        }
        let measure = |strokes: f64, linear: [f64; 4]| art_reach_past(symbols, symbol, overrides, strokes, linear, culls);
        return match culls {
            true if crate::brush_fx::leaves_points_out() => symbols.part_reach("sized outline", symbol, change(), linear, &measure),
            true => symbols.outline_reach(symbol, change(), linear, &measure),
            false => symbols.part_reach("drawn outline", symbol, change(), linear, &measure),
        };
    }
    // In Preview too, a layer in the art whose own Preview is off draws the members of its clips whole.
    // A file placed in the art can draw past its box ([`past_crop_bounds`]).
    if !symbols.has_effects(symbol) && !draws_clips_whole(symbols, n) && !(culls && draws_past_crop(symbols, symbol)) {
        return 0.0;
    }
    let measure = |strokes: f64, linear: [f64; 4]| {
        let _preview =
            crate::placed_document::LayerMode::now().filter(|m| m.outline).map(|m| crate::placed_document::LayerMode { outline: false, ..m }.enter());
        art_reach_past(symbols, symbol, overrides, strokes, linear, culls)
    };
    match culls {
        true if crate::brush_fx::leaves_points_out() => symbols.part_reach("sized effects", symbol, change(), linear, &measure),
        true => symbols.effects_reach(symbol, change(), linear, &measure),
        false => symbols.part_reach("drawn effects", symbol, change(), linear, &measure),
    }
}

/// How far the effects in the art of the symbol named `symbol`, with `overrides` on it, its strokes
/// scaled by `strokes` and placed by the linear part `[m0, m1, m2, m3]`, paint past its visual bounds,
/// on its farthest side, measured in the current layer mode, with the room culling leaves when
/// `culls`. The visual bounds are those that an instance is measured by: of the art as the symbol has
/// it with the strokes and fills that `overrides` paint farther, or of the art with `overrides` and the
/// scaled strokes when the instance scales its strokes. Art with hidden members is measured with and
/// without them
/// ([`reach_past_scaled_art`]). The art made of the symbol instances in it counts toward the limit of the
/// measure around it ([`object_cull_bounds`]). An instance past that limit is measured where it is
/// placed, with its own effects and the reach kept for its symbol, so a reach kept after the limit was
/// passed still leaves room for what the art paints. When `culls`, art with a file that draws past its box
/// is also measured as the symbol's 9-slice guides place it ([`SymbolBoxes::place_for_reach`]), where the
/// file can be larger than the instance's transform makes it. Past the limit on placed objects that reach is
/// estimated from the art as it is stored.
fn art_reach_past(symbols: &SymbolBoxes, symbol: &str, overrides: &[SymbolOverride], strokes: f64, [m0, m1, m2, m3]: [f64; 4], culls: bool) -> f64 {
    let _shared = effects::SharedSymbolArt::enter();
    let xf = Affine::new([m0, m1, m2, m3, 0.0, 0.0]);
    let past = |shown: &Node, boxes: &[&Node]| {
        let drawn = if culls { cull_bounds(symbols, shown) } else { unspiked_bounds(symbols, shown) };
        boxes.iter().map(|n| past_box(drawn, n.visual_bounds_with(symbols))).fold(0.0, f64::max)
    };
    let map = if culls && draws_past_crop(symbols, symbol) { symbols.slice_map(symbol, xf) } else { None };
    let reach = |art: &Arc<Node>| {
        let whole = reach_past_scaled_art(art, overrides, strokes, xf, past);
        let Some(map) = &map else { return whole };
        let past_limit = std::cell::Cell::new(false);
        let sliced = |shown: &Node, boxes: &[&Node]| {
            let place = |n: &Node| if past_limit.get() { None } else { symbols.place_for_reach(map, n) };
            match (place(shown), boxes.iter().map(|n| place(n)).collect::<Option<Vec<Node>>>()) {
                (Some(shown), Some(boxes)) => past(&shown, &boxes.iter().collect::<Vec<_>>()),
                _ => {
                    past_limit.set(true);
                    0.0
                }
            }
        };
        let placed = reach_past_scaled_art(art, overrides, strokes, Affine::IDENTITY, sliced);
        if past_limit.get() {
            let stored = reach_past_scaled_art(art, overrides, strokes, Affine::IDENTITY, past);
            return whole.max(stored * std::f64::consts::SQRT_2 * symbols.placed_stretch(symbol, xf).max(1.0));
        }
        placed.max(whole)
    };
    measuring_kept_art(|| symbols.measure_art(symbol, reach)).unwrap_or(0.0)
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

/// Is `n` measured by [`unspiked_bounds`] as a piece ([`piece_bounds`]): a clip group or clipping
/// layer whose clipping path is reshaped or paints a background, which can paint past the box of
/// [`drawn_bounds`], and an object with a Vector Halftone without Clip to Art, whose dots do?
fn paints_past_measure(n: &Node) -> bool {
    n.clipping_path().is_some_and(|c| effects::needs_bake(c) || c.clips_as_type() && c.clip_paint().background.is_some())
        || effects::addons::halftone::reach(n) > 0.0
}

/// How far the effects in the art of symbol instance `n` paint past `r`, that art as `n`'s own
/// geometry effects reshape it ([`effects::reshape`]), on its farthest side: 0 when the art has no
/// visible effects. For a live object it is how far the symbol instances that `r` still holds paint
/// with their own effects, such as those past the limit of [`effects::SharedSymbolArt`], and it is 0
/// for any other kind of object. The art in `r` is measured without the raster
/// effects of `n` that `r` carries, by [`cull_bounds_in`] with `after_reshape` false: the effects in
/// the art of an instance in it are measured before that instance's own geometry effects run. With
/// `culls`, the art is measured with the room culling leaves, and art that holds type that paints
/// past its box ([`placed_type_reach`]) or a file that draws past its box ([`draws_past_crop`]) is measured
/// too.
fn reshaped_art_effects_reach(symbols: &SymbolBoxes, n: &Node, r: &Node, culls: bool) -> f64 {
    fn holds_effected_instance(n: &Node) -> bool {
        let shown = n.children().into_iter().flatten().filter(|c| c.visible);
        n.children().is_some()
            && !n.clips()
            && shown.into_iter().any(|c| matches!(c.kind, NodeKind::SymbolInstance { .. }) && has_object_fx(c) || holds_effected_instance(c))
    }
    let measured = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            symbols.has_effects(symbol)
                || draws_clips_whole(symbols, n)
                || (culls && (draws_past_crop(symbols, symbol) || placed_type_reach(symbols, n) > 0.0))
        }
        _ => vectorcraft_doc::live::is_live(n) && holds_effected_instance(r),
    };
    if !measured {
        return 0.0;
    }
    let piece = |c: &Node| cull_bounds_in(symbols, c, false, false, false, &OutputWork::measuring(!culls));
    let art = r.children().into_iter().flatten().fold(None, |acc, c| craft_geom::union_opt(acc, piece(c)));
    past_box(art, r.visual_bounds_with(symbols))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_fontchange::{fonts_steady, with_fonts_unchanged};
    use craft_geom::shapes;
    use serde_json::json;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, NodeId, RepeatKind, RepeatSpec};

    /// A long alternating list uses the same number of splits as the renderer.
    #[test]
    fn pass_stages_respects_the_renderer_split_limit() {
        let stack: Vec<_> = (0..50)
            .flat_map(|_| {
                [
                    Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
                    Effect { id: "stylize.dropShadow".into(), params: json!({"opacity": 75}), visible: true },
                ]
            })
            .collect();
        let (stages, _) = pass_stages(&effects::raster_effects(&stack), false, false, true);
        assert_eq!(stages.len(), MAX_PASS_SPLITS + 1);
    }

    /// While brush art is left out, a brushed line beside type is measured as the same line without a
    /// brush.
    #[test]
    fn letters_bounds_measures_only_stroke_width_without_brush_art() {
        use vectorcraft_color::{Color, Paint};

        let doc = Document::new(200.0, 100.0);
        let symbols = doc.symbol_boxes();
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let mut line = Node::path(NodeId(1), shapes::line(craft_geom::Point::new(150.0, 40.0), craft_geom::Point::new(150.0, 60.0)), look);
        let text = Arc::new(stroked_type(2, "A"));
        let measure = |line| {
            let n = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![text.clone(), Arc::new(line)] });
            let work = OutputWork::measuring(true);
            work.letters.set(true);
            crate::brush_fx::without_brush_art(|| letters_bounds(&symbols, &n, true, false, &work)).flatten().unwrap()
        };
        let plain = measure(line.clone());
        line.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        assert_eq!(measure(line), plain);
    }

    /// A brushed stroke draws its line when the document lacks the brush, an effect reshapes the object or one
    /// of its rows, or a blend has a key with a plain stroke, in symbol art too.
    #[test]
    fn brushed_strokes_draw_their_line_only_where_the_brush_does_not() {
        use vectorcraft_color::{Color, Paint};

        type Change = fn(&mut Node);
        let roughen = || Effect { id: "distort.roughen".into(), params: json!({}), visible: true };
        let line = |id: u64, change: Change| {
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let mut n = Node::path(NodeId(id), shapes::line(craft_geom::Point::new(0.0, 0.0), craft_geom::Point::new(0.0, 20.0)), look);
            n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            change(&mut n);
            n
        };
        let blend = |change: Change| {
            let children = vec![Arc::new(line(1, |_| {})), Arc::new(line(2, change))];
            Node::new(NodeId(3), NodeKind::Blend { children, spec: Box::default() })
        };
        let unknown: Change = |n| n.appearance.stroke_mut().unwrap().brush = Some("Not in the library".into());
        let unpainted: Change = |n| {
            let stroke = n.appearance.stroke_mut().unwrap();
            (stroke.brush, stroke.paint) = (Some("Not in the library".into()), Paint::None);
        };
        let plain: Change = |n| n.appearance.stroke_mut().unwrap().brush = None;
        let mut object = line(1, |_| {});
        object.appearance.effects.push(roughen());
        let mut row = line(1, |_| {});
        row.appearance.stroke_mut().unwrap().effects.push(roughen());
        for (what, n, draws) in [
            ("a brushed line", line(1, |_| {}), false),
            ("a brush the document lacks", line(1, unknown), true),
            ("such a stroke without a paint", line(1, unpainted), true),
            ("an effect on the object", object, true),
            ("an effect on the stroke", row, true),
            ("a blend of brushed keys", blend(|_| {}), false),
            ("a blend with a plain key", blend(plain), true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(n.clone()) });
            let symbols = doc.symbol_boxes();
            assert_eq!(can_draw_brushed_lines(&symbols, &n), draws, "{what}");
            assert_eq!(can_draw_brushed_lines(&symbols, &instance_of(9, "Art")), draws, "{what}, in a symbol");
        }
    }

    /// A square, object `id`.
    fn plain_square(id: u64) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())
    }

    fn instance_of(id: u64, symbol: &str) -> Node {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    /// An export's measure looks once for the Pathfinder effects, instances and placed documents in the art
    /// of a symbol that three instances show.
    #[test]
    fn an_export_measure_looks_at_the_art_of_a_symbol_once() {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(plain_square(1)) });
        let group = Node::group(NodeId(2), (3..6).map(|id| Arc::new(instance_of(id, "Square"))).collect());
        let before = SYMBOLS_ASKED.get();
        let b = effect_cull_bounds(&doc.symbol_boxes(), &group).unwrap();
        assert!(b.x0 < 1.0 && b.x1 > 9.0, "the squares count: {b:?}");
        assert_eq!(SYMBOLS_ASKED.get() - before, 1);
    }

    /// Type whose inline graphic shows the symbol named `symbol`.
    fn type_showing(id: u64, symbol: &str) -> Node {
        use vectorcraft_doc::{InlineArt, TextRun};
        let mut n = stroked_type(id, "A");
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let style = t.runs[0].style.clone();
        t.runs.push(TextRun::inline(InlineArt::new(symbol), style));
        n
    }

    /// Adds the symbol named `name`, whose art is a group of `members`.
    fn add_symbol(doc: &mut Document, name: &str, members: Vec<Node>) {
        let art = Arc::new(Node::group(NodeId(900), members.into_iter().map(Arc::new).collect()));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
    }

    /// Ten symbols show one symbol of 20 squares, five of them as an inline graphic. Searching them all
    /// looks at the group and the object in each of the ten, and once at the group and the 20 squares,
    /// both when no object is what is searched for and when the last square is.
    #[test]
    fn a_symbol_that_many_symbols_show_is_searched_once() {
        let mut doc = Document::new(200.0, 200.0);
        add_symbol(&mut doc, "Shared", (1..=20).map(plain_square).collect());
        let names: Vec<String> = (0..10).map(|i| format!("Outer {i}")).collect();
        for (i, name) in names.iter().enumerate() {
            let member = if i % 2 == 0 { instance_of(100, "Shared") } else { type_showing(100, "Shared") };
            add_symbol(&mut doc, name, vec![member]);
        }
        for (id, held) in [(999, false), (20, true)] {
            let symbols = doc.symbol_boxes();
            let looked = std::cell::Cell::new(0);
            let wanted = |n: &Node| {
                looked.set(looked.get() + 1);
                n.id == NodeId(id)
            };
            for name in &names {
                assert_eq!(shown_symbol_art_holds(&symbols, &instance_of(200, name), "test", &wanted), held, "{name}, object {id}");
            }
            assert_eq!(looked.get(), 41, "object {id}: 2 objects in each of 10 symbols, and 21 in the one they show");
        }
    }

    /// `Loop` shows `Found` and `Other`, `Other` shows `Loop`, and only `Found` has the object searched
    /// for. Every one of them holds it, whichever is asked about first, and each is searched once.
    /// `Bare`, which shows itself and a symbol the document does not have, does not hold it.
    #[test]
    fn symbols_that_hold_each_other_keep_the_right_answers_in_any_order() {
        let mut doc = Document::new(200.0, 200.0);
        // The search looks at the last symbol that art shows first: at "Other" before "Found".
        add_symbol(&mut doc, "Loop", vec![instance_of(1, "Found"), instance_of(2, "Other")]);
        add_symbol(&mut doc, "Other", vec![instance_of(3, "Loop")]);
        add_symbol(&mut doc, "Found", vec![plain_square(4)]);
        add_symbol(&mut doc, "Bare", vec![instance_of(5, "Bare"), instance_of(6, "Missing")]);
        for order in [["Loop", "Other", "Found"], ["Other", "Loop", "Found"], ["Found", "Other", "Loop"], ["Other", "Found", "Loop"]] {
            let symbols = doc.symbol_boxes();
            let looked = std::cell::Cell::new(0);
            let wanted = |n: &Node| {
                looked.set(looked.get() + 1);
                n.id == NodeId(4)
            };
            let holds = |name: &str| shown_symbol_art_holds(&symbols, &instance_of(200, name), "test", &wanted);
            for name in order {
                assert!(holds(name), "{name} in {order:?}");
            }
            assert_eq!(looked.get(), 7, "{order:?}: 3 objects in Loop, 2 in Other and 2 in Found");
            assert!(!holds("Bare"));
            assert_eq!(looked.get(), 10, "{order:?}: 3 objects in Bare");
        }
    }

    /// `Top` shows `Above`, `Found` and `Past`. The search looks at `Past`, ends at `Found`, which has the
    /// object, and leaves `Above` for a search that asks about it. The answer about `Past` is kept. The
    /// square after the object in `Found` is never looked at.
    #[test]
    fn a_symbol_search_ends_at_the_object_and_keeps_what_it_learned() {
        let mut doc = Document::new(200.0, 200.0);
        add_symbol(&mut doc, "Top", vec![instance_of(101, "Above"), instance_of(102, "Found"), instance_of(103, "Past")]);
        add_symbol(&mut doc, "Above", (1..=20).map(plain_square).collect());
        add_symbol(&mut doc, "Found", vec![plain_square(21), plain_square(23)]);
        add_symbol(&mut doc, "Past", vec![plain_square(22)]);
        let symbols = doc.symbol_boxes();
        let looked = std::cell::Cell::new(0);
        let wanted = |n: &Node| {
            looked.set(looked.get() + 1);
            n.id == NodeId(21)
        };
        for (name, held, count) in [("Top", true, 8), ("Past", false, 8), ("Found", true, 8), ("Above", false, 29)] {
            assert_eq!(shown_symbol_art_holds(&symbols, &instance_of(200, name), "test", &wanted), held, "{name}");
            assert_eq!(looked.get(), count, "after {name}");
        }
    }

    /// `Top` shows `Hidden`, `Found` and `Past`, and `Past` shows `Hidden` too. `Hidden` and `Found` have
    /// the object. The search looks at `Past` first, then at the `Hidden` that `Past` shows, and ends
    /// there, before `Found`. The answer kept about `Past` is that it holds the object.
    #[test]
    fn a_symbol_listed_twice_is_searched_before_the_answer_of_the_symbol_that_shows_it_is_kept() {
        let mut doc = Document::new(200.0, 200.0);
        add_symbol(&mut doc, "Top", vec![instance_of(1, "Hidden"), instance_of(2, "Found"), instance_of(3, "Past")]);
        add_symbol(&mut doc, "Hidden", vec![plain_square(4)]);
        add_symbol(&mut doc, "Found", vec![plain_square(4)]);
        add_symbol(&mut doc, "Past", vec![instance_of(5, "Hidden")]);
        let symbols = doc.symbol_boxes();
        let looked = std::cell::Cell::new(0);
        let wanted = |n: &Node| {
            looked.set(looked.get() + 1);
            n.id == NodeId(4)
        };
        for (name, count) in [("Top", 8), ("Past", 8), ("Hidden", 8), ("Found", 10)] {
            assert!(shown_symbol_art_holds(&symbols, &instance_of(200, name), "test", &wanted), "{name}");
            assert_eq!(looked.get(), count, "after {name}");
        }
    }

    /// The search for type whose image is sized by its box keeps the answers of the symbols it reaches,
    /// apart from those of the other searches.
    #[test]
    fn the_search_for_a_sized_image_keeps_the_answers_of_nested_symbols() {
        let mut doc = Document::new(200.0, 200.0);
        let mut rasterized = stroked_type(1, "A");
        rasterized.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
        add_symbol(&mut doc, "Rasterized", vec![rasterized]);
        add_symbol(&mut doc, "Square", vec![plain_square(2)]);
        // The search looks at the last symbol that art shows first: at "Square" before "Rasterized".
        add_symbol(&mut doc, "Holder", vec![type_showing(3, "Rasterized"), instance_of(4, "Square")]);
        let symbols = doc.symbol_boxes();
        assert!(holds_sized_image(&symbols, "Holder"));
        // What is not kept yet is `None`.
        let kept = |kind, name| symbols.measured_width(kind, name, || None);
        assert_eq!(kept("sized image", "Holder"), Some(1.0));
        assert_eq!(kept("sized image", "Rasterized"), Some(1.0));
        assert_eq!(kept("sized image", "Square"), Some(0.0));
        assert_eq!(kept("live brush room", "Rasterized"), None);
    }

    /// A hard drop shadow `x` pt to the right.
    fn shadow(x: f64) -> Effect {
        Effect { id: "stylize.dropShadow".into(), params: json!({"x": x, "y": 0, "blur": 0}), visible: true }
    }

    /// Each shadow falls from the art and from the shadows before it, so `n` shadows make 2^n boxes
    /// with the art's own. More than `MAX_SIDE_BOXES` are united into boxes that hold all of them.
    #[test]
    fn an_objects_shadow_boxes_stay_apart_up_to_the_limit() {
        let piece = Rect::new(0.0, 0.0, 10.0, 10.0);
        let doc = Document::new(100.0, 100.0);
        let painted = |shadows: u32, boxes: &[Rect]| {
            let mut art = Node::path(NodeId(1), shapes::rectangle(piece), Appearance::default_art());
            art.appearance.effects.extend((0..shadows).map(|i| shadow(100.0 * f64::from(1_u32 << i))));
            reach_on_sides(&doc.symbol_boxes(), &art).of(boxes, &SideBudget::default())
        };
        let most = MAX_SIDE_BOXES.ilog2();
        // The boxes of a copy, measured again with the same shadows of the copy around it.
        let nested = painted(most, &painted(most, &[piece]));
        assert!(nested.len() <= MAX_SIDE_BOXES, "too many boxes for a copy in a copy: {}", nested.len());
        let right = 200.0 * f64::from((1_u32 << most) - 1) + 10.0;
        assert_eq!(nested.into_iter().reduce(|a, b| a.union(b)), Some(Rect::new(0.0, 0.0, right, 10.0)), "the boxes hold all shadows");
        for (shadows, apart) in [(most, true), (most + 1, false)] {
            let boxes = painted(shadows, &[piece]);
            assert!(boxes.len() <= MAX_SIDE_BOXES, "{shadows} shadows: too many boxes: {boxes:?}");
            assert_eq!(boxes.len() == 1 << shadows, apart, "{shadows} shadows: whether each box stays apart: {boxes:?}");
            let right = 100.0 * f64::from((1_u32 << shadows) - 1) + 10.0;
            let whole = boxes.into_iter().reduce(|a, b| a.union(b));
            assert_eq!(whole, Some(Rect::new(0.0, 0.0, right, 10.0)), "{shadows} shadows: the boxes hold all of them");
        }
    }

    /// Up to `MAX_SIDE_BOXES` clipped boxes stay apart. More are united within each contour first, so
    /// the boxes in two contours stay apart.
    #[test]
    fn clipped_boxes_past_the_limit_are_united_within_each_contour() {
        let far = Rect::new(-20.0, 0.0, -10.0, 10.0);
        let near = Rect::new(0.0, 0.0, 5.0 * MAX_SIDE_BOXES as f64, 10.0);
        let outline = SideOutline::new(vec![far, near]);
        let budget = SideBudget::default();
        let mut boxes = vec![far];
        boxes.extend((1..MAX_SIDE_BOXES).map(|i| Rect::new(5.0 * i as f64, 0.0, 5.0 * i as f64 + 2.0, 10.0)));
        assert_eq!(clip_side_boxes(&boxes, &outline, &budget).len(), MAX_SIDE_BOXES);
        boxes.push(Rect::new(0.0, 0.0, 2.0, 10.0));
        assert_eq!(clip_side_boxes(&boxes, &outline, &budget), vec![far, Rect::new(0.0, 0.0, near.x1 - 3.0, 10.0)]);
    }

    /// A box over more than `MAX_SIDE_BOXES` contours keeps one box for each few neighbors, which
    /// hold every contour.
    #[test]
    fn a_box_over_more_contours_than_the_limit_keeps_a_box_for_each_few_neighbors() {
        let contour = |i: usize| Rect::new(20.0 * i as f64, 0.0, 20.0 * i as f64 + 10.0, 10.0);
        let most = MAX_SIDE_BOXES;
        for (contours, kept) in [(most, most), (most + 2, most / 2 + 1), (10 * most, most)] {
            let outline = SideOutline::new((0..contours).map(contour).collect());
            let boxes = clip_side_boxes(&[outline.bounds], &outline, &SideBudget::default());
            assert_eq!(boxes.len(), kept, "{contours} contours: {boxes:?}");
            for i in 0..contours {
                assert!(boxes.iter().any(|b| b.contains_rect(contour(i))), "{contours} contours: contour {i} is held: {boxes:?}");
            }
        }
    }

    /// A Feather with the wide fade paints the part of a piece inside the outline and nothing beside
    /// it, where the other fade spreads the piece first. Without an outline the wide fade spreads too.
    #[test]
    fn a_wide_feather_spreads_only_content_without_an_outline() {
        let piece = Rect::new(50.0, 50.0, 150.0, 60.0);
        let painted = |wide: bool, outline: Option<Rect>| {
            let reach = SideReach {
                stages: vec![SideStage::new(&[effects::RasterFx::Feather { radius: 4.0, wide }], false, outline.is_some())],
                outline: outline.map(|r| SideOutline::new(vec![r])),
                filled: vec![],
                line: 1.0,
            };
            reach.of(&[piece], &SideBudget::default()).into_iter().reduce(|a, b| a.union(b)).unwrap()
        };
        let outline = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(painted(true, Some(outline)), piece.intersect(outline));
        let spread = painted(false, Some(outline));
        assert!(spread.y0 < piece.y0 && spread.y1 > piece.y1 && spread.x1 == outline.x1, "{spread:?}");
        let free = painted(true, None);
        assert!(free.x0 < piece.x0 && free.x1 > piece.x1 && free.y0 < piece.y0 && free.y1 > piece.y1, "{free:?}");
    }

    /// Many pieces under as many nested contours, with two Feathers and a masked Rasterize: the
    /// boxes that are kept and the contours that are compared stay within the budget, and the boxes
    /// of each piece hold what an unlimited measure gives. The parts that fill the outline draw on
    /// the same budget.
    #[test]
    fn the_boxes_of_many_pieces_under_many_contours_stay_within_the_budget() {
        const PIECES: usize = 100;
        let nested = |i: usize| Rect::new(0.0, 0.0, 400.0, 400.0).inflate(-(i as f64) / 2.0, -(i as f64) / 2.0);
        let contours: Vec<_> = (0..PIECES).map(nested).collect();
        let feather = effects::RasterFx::Feather { radius: 4.0, wide: false };
        let stage = |follows: bool| SideStage { masked: !follows, ..SideStage::new(&[feather.clone(), feather.clone()], follows, true) };
        let reach = SideReach {
            stages: vec![stage(false), stage(true)],
            outline: Some(SideOutline::new(contours.clone())),
            filled: vec![(1, contours.clone())],
            line: 1.0,
        };
        let measure = |budget: &SideBudget| -> Vec<Vec<Rect>> {
            let pieces = contours.iter().map(|&piece| reach.of(&[piece], budget)).chain(reach.filled(budget));
            pieces.map(|boxes| budget.keep(boxes)).collect()
        };
        let unlimited = SideBudget::new(usize::MAX, usize::MAX);
        let exact = measure(&unlimited);
        let compared = usize::MAX - unlimited.compares.get();
        let count = |pieces: &[Vec<Rect>]| pieces.iter().map(Vec::len).sum::<usize>();
        // Every contour is near each piece, so the first Feather of each compares all of them.
        assert!(compared >= PIECES * PIECES, "compared contours: {compared}");
        assert_eq!(exact.len(), 2 * PIECES);
        assert!(count(&exact) <= 2 * PIECES * MAX_SIDE_BOXES, "boxes: {}", count(&exact));
        assert!(count(&exact) > 2 * PIECES + 100, "boxes: {}", count(&exact));

        let budget = SideBudget::new(compared / 2, 100);
        let limited = measure(&budget);
        assert!(budget.compares.get() < PIECES, "the compared contours stop at the budget: {} are left", budget.compares.get());
        assert_eq!(limited.len(), 2 * PIECES);
        assert!(count(&limited) <= 2 * PIECES + 100, "boxes: {}", count(&limited));
        for (i, (exact, limited)) in exact.iter().zip(&limited).enumerate() {
            for b in exact {
                assert!(limited.iter().any(|l| l.contains_rect(*b)), "piece {i}: {b:?} is held by {limited:?}");
            }
        }
    }

    /// `text` at 40 pt with an 8 pt character stroke, for whose miter spikes culling leaves 40 pt.
    fn stroked_type(id: u64, text: &str) -> Node {
        use vectorcraft_color::{Color, Paint};
        let style = vectorcraft_doc::text::CharStyle {
            size: 40.0,
            fill: Paint::solid(Color::BLACK),
            stroke: Paint::solid(Color::BLACK),
            stroke_width: 8.0,
            ..Default::default()
        };
        Node::new(NodeId(id), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), text, style))))
    }

    /// `text` at 40 pt without a stroke, laid out, so that culling leaves no room around it.
    fn plain_type(id: u64, text: &str) -> Node {
        let mut n = stroked_type(id, text);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        for run in &mut t.runs {
            run.style.stroke = vectorcraft_color::Paint::None;
        }
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        n
    }

    /// Is `got` the box `want`, but for rounding?
    fn near(got: Rect, want: Rect) -> bool {
        got.inflate(1e-6, 1e-6).contains_rect(want) && want.inflate(1e-6, 1e-6).contains_rect(got)
    }

    /// How far the content of `live` is measured to paint past it, as it is drawn and as it is culled.
    fn reaches(symbols: &SymbolBoxes, live: &Node) -> (f64, f64) {
        let reach = |culls: bool| live_content_reach(symbols, live, culls, TypeArt::Live);
        with_fonts_unchanged(|| (reach(false), reach(true)))
    }

    /// A black fill with `effects`.
    fn fill_with(effects: Vec<Effect>) -> AppearanceItem {
        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
        fill.effects = effects;
        AppearanceItem::Fill(fill)
    }

    /// A black fill with a hard drop shadow 20 pt to the right.
    fn shadowed_fill() -> AppearanceItem {
        fill_with(vec![shadow(20.0)])
    }

    /// `member` alone in an envelope that leaves it as it is, a blend and an unclipped Repeater.
    fn live_holders(member: &Node) -> [(&'static str, Node); 3] {
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(member.clone())],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let blend = NodeKind::Blend { children: vec![Arc::new(member.clone())], spec: Default::default() };
        let boundary = Node::path(NodeId(90), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(member.clone())], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        [
            ("envelope", Node::new(NodeId(91), envelope)),
            ("blend", Node::new(NodeId(92), blend)),
            ("repeat", Node::new(NodeId(93), NodeKind::Repeat(spec))),
        ]
    }

    /// A clipping layer whose Preview is off, clipped to x 0 to 50, with a black square at x 500 to 550.
    fn outlined_layer_with_far_square() -> Node {
        let shape = |id, x: f64, art| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), art));
        let mut layer = Node::layer(NodeId(80), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { children, clip, preview, .. } = &mut layer.kind else { panic!("a layer") };
        let clear = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0);
        let black = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        *children = vec![shape(81, 0.0, clear), shape(82, 500.0, black)];
        (*clip, *preview) = (true, false);
        layer
    }

    #[test]
    fn a_plain_live_export_ends_at_the_art_of_its_paths() {
        let doc = Document::new(270.0, 180.0);
        let symbols = doc.symbol_boxes();
        let member = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(60.0, 40.0, 90.0, 85.0)),
            Appearance::basic(
                vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE),
                vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                1.0,
            ),
        );
        let mut warp = live_holders(&member)[0].1.clone();
        let NodeKind::Envelope { kind, .. } = &mut warp.kind else { panic!("an envelope") };
        let vectorcraft_doc::EnvelopeKind::Warp { bend, version, .. } = kind.as_mut() else { panic!("a warp") };
        (*bend, *version) = (35.0, 1);
        let grid = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(member)], 5.0, 7.0)));
        for live in [grid, warp] {
            let expanded = Node::group(NodeId(3), effects::expand_live_for_drawing(Some(&doc), &live).into_iter().map(Arc::new).collect());
            let tight = crate::encode::drawn_bounds(&symbols, &expanded).unwrap();
            assert_eq!(crate::encode::drawn_bounds(&symbols, &live), Some(tight), "{:?}", live.kind);
            let group = Node::group(NodeId(4), vec![Arc::new(live)]);
            assert_eq!(crate::export_bounds(&symbols, &group), Some(tight), "a selected group");
            let mut shelved = doc.clone();
            shelved.symbols.push(vectorcraft_doc::Symbol { name: "Live paths".into(), art: Arc::new(group), dynamic: false });
            let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Live paths".into(), xf: Affine::IDENTITY });
            assert_eq!(crate::export_bounds(&shelved.symbol_boxes(), &instance), Some(tight), "an instance");
        }
    }

    /// A nested symbol instance that two outer instances show, with strokes scaled by different amounts or
    /// in different numbers of images, has the same id in both and keeps a measurement for each.
    #[test]
    fn a_nested_instance_keeps_a_measurement_for_each_way_it_is_shown() {
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let stroke = Appearance::basic(vectorcraft_color::Paint::None, black, 2.0);
        let mut art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), stroke);
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Stroked".into(), art: Arc::new(art.clone()) });
        art.appearance.effects.push(shadow(20.0));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shadowed".into(), art: Arc::new(art.clone()) });
        art.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Rasterized".into(), art: Arc::new(art) });
        let symbols = doc.symbol_boxes();
        let instance = |symbol: &str| Node::new(NodeId(9), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });

        let scaled = |k: f64, work: &OutputWork| {
            let mut n = instance("Stroked");
            n.extras_mut().art_stroke_scale = Some(k);
            symbol_fallback_bounds(&symbols, &n, false, false, work).unwrap()
        };
        let work = OutputWork::new(0);
        let wide = scaled(10.0, &work);
        let narrow = scaled(2.0, &work);
        let alone = scaled(2.0, &OutputWork::new(0));
        assert_eq!(narrow, alone);
        assert!(narrow.width() < wide.width(), "{narrow:?} {wide:?}");

        // The number of images around an instance counts only for art that can place images of its own.
        for (symbol, measured) in [("Rasterized", 3), ("Shadowed", 1)] {
            let work = OutputWork::new(0);
            for (draws, images) in [(2, 1), (4, 1), (4, 2)] {
                let mut n = instance(symbol);
                n.extras_mut().image_marks = Some(Box::new(vectorcraft_doc::ImageMarks { draws, images, ..Default::default() }));
                assert!(symbol_fallback_bounds(&symbols, &n, false, false, &work).is_some(), "{symbol}");
            }
            assert_eq!(work.symbols.borrow().len(), measured, "{symbol}");
        }
    }

    /// Type that shows a new symbol of `doc` as an inline graphic: a letter with a Rasterize image and room in it, which a
    /// Transform effect enlarges.
    fn badge_in_type(doc: &mut Document) -> Node {
        let mut badge = plain_type(1, "A");
        badge.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({"addAround": 100}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"scaleH": 300, "scaleV": 300}), visible: true },
        ];
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(badge) });
        let mut shown = plain_type(2, "B");
        let NodeKind::Text(t) = &mut shown.kind else { panic!("type") };
        let style = t.runs[0].style.clone();
        t.runs = vec![vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Badge"), style)];
        t.cached_bounds = None;
        shown
    }

    /// The type in the art of an inline graphic places its Rasterize image within the limits with the
    /// images around the type that shows the graphic. With eight around it, a Transform effect enlarges
    /// the image and the room in it. With nine, it enlarges the art, and the room keeps its size.
    #[test]
    fn the_bounds_of_an_inline_graphics_image_count_the_images_around_its_type() {
        let mut doc = Document::new(400.0, 400.0);
        let shown = badge_in_type(&mut doc);
        let symbols = doc.symbol_boxes();
        let measured = |images: usize| {
            let mut n = shown.clone();
            n.extras_mut().image_marks = (images > 0).then(|| Box::new(vectorcraft_doc::ImageMarks { draws: 1, images, ..Default::default() }));
            let NodeKind::Text(t) = &n.kind else { panic!("type") };
            inline_image_bounds(&symbols, &n, t, true, &OutputWork::measuring(false)).expect("the graphic is drawn")
        };
        let [none, eight, nine] = with_fonts_unchanged(|| [0, 8, 9].map(measured));
        assert_eq!(eight, none);
        assert!(eight.width() > nine.width() + 1.0, "the room is enlarged with the image: {eight:?}, {nine:?}");
    }

    /// Past the placement limit, the image in a placed file is measured within the limits with the images
    /// around the placed document, once for each number of them. With eight around it, a Transform effect
    /// enlarges the image and the room in it. With nine, it enlarges the art, and the room keeps its size.
    #[test]
    fn the_fallback_bounds_of_a_placed_file_count_the_images_around_the_placed_document() {
        let page = Rect::new(0.0, 0.0, 50.0, 50.0);
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let mut art = Node::path(NodeId(1), shapes::rectangle(page), Appearance::basic(black, vectorcraft_color::Paint::None, 0.0));
        art.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: json!({"addAround": 100}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"scaleH": 300, "scaleV": 300}), visible: true },
        ];
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("images-around-bounds.vectorcraft"),
            key: "images-around-bounds".into(),
            bounding: false,
            page_box: Default::default(),
            width: 50.0,
            height: 50.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(400.0, 400.0);
        doc.keep_placed_read(&placed, Arc::new(b"images around".to_vec()), (Document::new(50.0, 50.0), art, page));
        let _reads = doc.use_prepared_placed_reads();
        let symbols = doc.symbol_boxes();
        let work = OutputWork::new(0);
        let measured = |images: usize| {
            let mut n = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(placed.clone())));
            n.extras_mut().image_marks = (images > 0).then(|| Box::new(vectorcraft_doc::ImageMarks { draws: 1, images, ..Default::default() }));
            placed_fallback_bounds(&symbols, &n, &placed, false, false, &work).expect("the file is drawn")
        };
        let [none, eight, nine, again] = [0, 8, 9, 8].map(measured);
        assert_eq!([eight, again], [none, none]);
        assert!(eight.width() > nine.width() + 1.0, "the room is enlarged with the image: {eight:?}, {nine:?}");
        assert_eq!(work.placed.borrow().len(), 3);
    }

    /// A page of `width` by `height` points, placed by `xf` under `key`.
    fn placed_page(key: &str, (width, height): (f64, f64), xf: Affine) -> vectorcraft_doc::PlacedDocument {
        vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new(format!("{key}.vectorcraft")),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width,
            height,
            xf,
            placement: Default::default(),
        }
    }

    /// A reflected placed file of 120 by 100 points, kept with `doc`, whose art is a grid of four copies and `more`. `file`
    /// has the resources of `more`.
    fn placed_grid(doc: &mut Document, file: Document, more: Option<Node>) -> Node {
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let look = Appearance::basic(black, vectorcraft_color::Paint::None, 0.0);
        let tile = Node::path(NodeId(1), shapes::rectangle(Rect::new(25.0, 25.0, 47.0, 34.0)), look);
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(tile)], 12.0, 8.0);
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
        (*rows, *cols) = (2, 2);
        let placed = placed_page("grid-copies", (120.0, 100.0), Affine::translate((160.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0));
        let grid = Node::new(NodeId(11), NodeKind::Repeat(grid));
        let art = Node::group(NodeId(12), std::iter::once(grid).chain(more).map(Arc::new).collect());
        doc.keep_placed_read(&placed, Arc::new(b"grid copies".to_vec()), (file, art, Rect::new(0.0, 0.0, 120.0, 100.0)));
        Node::new(NodeId(13), NodeKind::PlacedDocument(Box::new(placed)))
    }

    /// The plain grids of placed files share one limit for the copies that measuring makes of them. A placement
    /// past it is measured by the box and the extent of its file, which hold what it draws.
    #[test]
    fn the_copies_of_placed_grids_are_measured_within_one_limit() {
        let mut doc = Document::new(400.0, 400.0);
        let n = placed_grid(&mut doc, Document::new(120.0, 100.0), None);
        let _reads = doc.use_prepared_placed_reads();
        let symbols = doc.symbol_boxes();
        let measured = |work: &OutputWork| cull_bounds_in(&symbols, &n, true, false, true, work).expect("the grid is drawn");

        // Reflected, the copies lie at x 79 to 135.
        let work = OutputWork::new(OUTPUT_PLACEMENTS);
        let room = work.copies.get();
        let drawn = measured(&work);
        assert!((drawn.x0 - 79.0).abs() < 1.0 && (drawn.x1 - 135.0).abs() < 1.0, "{drawn:?}");
        let taken = room - work.copies.get();
        assert!(taken > 0, "the copies come off the limit");

        work.copies.set(2 * taken - 1);
        assert_eq!(measured(&work), drawn, "the first placement has room");
        let past = measured(&work);
        assert_eq!((past.union(drawn), work.copies.get()), (past, 0), "the second has none: {past:?}");
        assert!(past.width() > 110.0, "its box is measured: {past:?}");
    }

    /// The extent of a placed file past the limit for copies holds what a file placed in it paints past its page, also while
    /// there is room for placements.
    #[test]
    fn a_placed_file_past_the_limit_for_copies_keeps_the_paint_of_the_file_in_it() {
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let look = Appearance::basic(black, vectorcraft_color::Paint::None, 0.0);
        let tall = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 300.0)), look);
        let inner = placed_page("inner", (40.0, 20.0), Affine::IDENTITY);
        // The key that the file has as a part of the other one.
        let nested = placed_page(&format!("{}grid-copies/inner", vectorcraft_doc::placed_document::RESOURCE_PREFIX), (40.0, 20.0), Affine::IDENTITY);

        let mut doc = Document::new(400.0, 400.0);
        doc.keep_placed_read(&nested, Arc::new(b"tall".to_vec()), (Document::new(40.0, 20.0), tall, Rect::new(0.0, 0.0, 40.0, 20.0)));
        let shown = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(inner)));
        let n = placed_grid(&mut doc, Document::new(120.0, 100.0), Some(shown));
        let _reads = doc.use_prepared_placed_reads();
        for placements in [1, 2, OUTPUT_PLACEMENTS] {
            let work = OutputWork::new(placements);
            work.copies.set(0);
            let bounds = cull_bounds_in(&doc.symbol_boxes(), &n, true, false, true, &work).expect("the file is drawn");
            assert!((bounds.y1 - 300.0).abs() < 1e-6, "room for {placements} placements: {bounds:?}");
        }
    }

    /// The extent of a placed file past the limit for copies holds the Rasterize image of an inline graphic in it, which
    /// reaches past the type and the page, while there is room for placements.
    #[test]
    fn a_placed_file_past_the_limit_for_copies_keeps_the_images_of_its_inline_graphics() {
        let mut file = Document::new(120.0, 100.0);
        let shown = badge_in_type(&mut file);
        let NodeKind::Text(t) = &shown.kind else { panic!("type") };
        let image = inline_image_bounds(&file.symbol_boxes(), &shown, t, true, &OutputWork::measuring(false)).expect("the graphic is drawn");

        let mut doc = Document::new(400.0, 400.0);
        let n = placed_grid(&mut doc, file, Some(shown));
        let NodeKind::PlacedDocument(p) = &n.kind else { panic!("a placed document") };
        let image = p.xf.transform_rect_bbox(image);
        assert!(image.height() > 200.0, "premise: the image reaches past the page: {image:?}");

        let _reads = doc.use_prepared_placed_reads();
        let work = OutputWork::new(OUTPUT_PLACEMENTS);
        work.letters.set(true);
        work.copies.set(0);
        let bounds = cull_bounds_in(&doc.symbol_boxes(), &n, true, false, true, &work).expect("the file is drawn");
        assert!(bounds.inflate(1e-6, 1e-6).contains_rect(image), "{bounds:?}, {image:?}");
    }

    /// The box of what a live object draws takes in the art that a layer in it whose Preview is off
    /// draws past its clip, with a drop shadow on the object as without one. An export clips it.
    #[test]
    fn the_drawn_box_of_a_live_object_with_a_shadow_holds_an_outlined_layers_art_past_its_clip() {
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        let holders = live_holders(&outlined_layer_with_far_square());
        for (holder, live) in holders.into_iter().filter(|(holder, _)| *holder != "repeat") {
            let mut shadowed = live.clone();
            shadowed.appearance.effects.push(shadow(20.0));
            for n in [live, shadowed] {
                let effects = n.appearance.effects.len();
                let exported = unspiked_bounds(&symbols, &n).unwrap();
                assert!(exported.x1 < 100.0, "{holder} with {effects} effects: an export clips the square, {exported:?}");
                let _preview = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
                let drawn = unspiked_bounds(&symbols, &n).unwrap();
                assert!(drawn.x1 >= 550.0, "{holder} with {effects} effects: {drawn:?} holds the square");
            }
        }
    }

    /// What Rasterize makes its image over: on screen, a group takes in what a sublayer whose Preview
    /// is off draws, so a shadow that outline leaves out does not count, and one in a template layer
    /// does. Hidden members never count. An export measures the sublayer as Preview draws it.
    #[test]
    fn an_outlined_sublayer_is_measured_by_the_outlines_it_draws_on_screen_alone() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = |id, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look.clone());
        let mut shadowed = square(1, 0.0);
        shadowed.appearance.effects.push(shadow(20.0));
        let mut hidden = square(2, 300.0);
        hidden.visible = false;
        let sublayer = |id, is_template: bool, members: Vec<Node>| {
            let mut layer = Node::layer(NodeId(id), "Sublayer", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, template, children, .. } = &mut layer.kind else { panic!("a layer") };
            (*preview, *template) = (is_template, is_template);
            *children = members.into_iter().map(Arc::new).collect();
            layer
        };
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        let far = outlined_layer_with_far_square();
        let outlined = sublayer(3, false, vec![shadowed.clone(), hidden]);
        let kept = sublayer(4, false, vec![sublayer(5, true, vec![shadowed])]);
        for (what, member, exported, shown) in
            [("clipped square", far, 50.0, 550.0), ("shadow", outlined, 60.0, 40.0), ("shadow in a template layer", kept, 60.0, 60.0)]
        {
            let group = Node::group(NodeId(6), vec![Arc::new(member)]);
            let right = || drawn_bounds(&symbols, &group).unwrap().x1;
            assert!((right() - exported).abs() < 0.01, "{what}: an export ends at {}, not {exported}", right());
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            assert!((right() - shown).abs() < 0.01, "{what}: the screen ends at {}, not {shown}", right());
        }
    }

    /// On screen, a group with Vector Halftone around a clipping layer whose Preview is off ends at the
    /// clip, as its dots do. At 300 lines per inch a source 100 pt wide needs more cells than the halftone
    /// makes, so the group draws without the effect and holds the square past the clip.
    #[test]
    fn a_halftoned_group_is_measured_by_the_art_of_its_dots_on_screen() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (frequency, right) in [(20, 100.0), (300, 550.0)] {
            let wide = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look.clone());
            let mut dots = Node::group(NodeId(2), vec![Arc::new(outlined_layer_with_far_square()), Arc::new(wide)]);
            let params = json!({"frequency": frequency});
            dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params, visible: true });
            let group = Node::group(NodeId(3), vec![Arc::new(dots)]);
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            let b = drawn_bounds(&symbols, &group).unwrap();
            assert!((b.x1 - right).abs() < 0.01, "at {frequency} lines per inch it ends at {}, not {right}", b.x1);
        }
    }

    /// A path made into a guide and a template layer, both at x 500 to 550, each with the view items that
    /// leave it out alone.
    fn far_view_items() -> [(&'static str, Node, ViewItems); 2] {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let far = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(500.0, 0.0, 550.0, 50.0)), look.clone());
        let mut path = far(60);
        let NodeKind::Path { guide, .. } = &mut path.kind else { panic!("a path") };
        *guide = true;
        let mut layer = Node::layer(NodeId(61), "Template", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { template, children, .. } = &mut layer.kind else { panic!("a layer") };
        (*template, *children) = (true, vec![Arc::new(far(62))]);
        [("guide", path, ViewItems { templates: false, guides: true }), ("template layer", layer, ViewItems { templates: true, guides: false })]
    }

    /// The box of a Rasterize image ends at the 50 points wide square beside a guide or a template layer
    /// that the view hides, in a group, a layer drawn in outline and clipped to that square, a live object
    /// and a symbol instance, and holds the item that the view shows. Boxes measured before with the item
    /// do not change it.
    #[test]
    fn a_guide_or_template_layer_left_out_of_the_view_is_left_out_of_the_rasterize_box() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = || Arc::new(Node::path(NodeId(63), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look.clone()));
        for (what, item, hidden) in far_view_items() {
            let other = ViewItems { templates: hidden.guides, guides: hidden.templates };
            let held = Node::group(NodeId(64), vec![square(), Arc::new(item.clone())]);
            let mut outlined = Node::layer(NodeId(65), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { children, clip, preview, .. } = &mut outlined.kind else { panic!("a layer") };
            *children = vec![square(), Arc::new(item)];
            (*clip, *preview) = (true, false);
            let mut doc = Document::new(600.0, 200.0);
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Held".into(), dynamic: false, art: Arc::new(held.clone()) });
            let instance = Node::new(NodeId(66), NodeKind::SymbolInstance { symbol: "Held".into(), xf: Affine::IDENTITY });
            let mut moved = instance.clone();
            moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0, "moveV": 5}), visible: true });
            // A repeat lays its copies out over the item too, whether or not the view shows it.
            let live = live_holders(&held).into_iter().filter(|(name, _)| *name != "repeat");
            let holders = [("group", held.clone()), ("outlined layer", outlined), ("instance", instance), ("moved instance", moved)];
            let symbols = doc.symbol_boxes();
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            for (name, n) in holders.into_iter().chain(live) {
                let n = Node::group(NodeId(67), vec![Arc::new(n)]);
                let right = |b: Option<Rect>| b.unwrap().x1;
                assert!(right(drawn_bounds(&symbols, &n)) > 549.0, "{what} in {name}: every item shown");
                assert!(right(drawn_bounds_without(&symbols, &n, other)) > 549.0, "{what} in {name}: the other kind hidden");
                let b = right(drawn_bounds_without(&symbols, &n, hidden));
                assert!((b - 50.0).abs() < 0.5, "{what} in {name}: ends at {b}, not at the square");
                assert!(right(drawn_bounds(&symbols, &n)) > 549.0, "{what} in {name}: every item shown again");
            }
        }
    }

    /// A Rasterize box has nothing to hold in an object whose only art is a guide or a template layer that
    /// the view hides.
    #[test]
    fn an_object_with_nothing_but_hidden_view_items_has_no_rasterize_box() {
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (what, item, hidden) in far_view_items() {
            let group = Node::group(NodeId(64), vec![Arc::new(item)]);
            assert_eq!(drawn_bounds_without(&symbols, &group, hidden), None, "{what}");
            assert!(drawn_bounds(&symbols, &group).is_some(), "{what} shown");
        }
    }

    /// The dots of a Vector Halftone are made from the art an export draws, so on screen the box of a
    /// halftoned group ends at its 100 points wide square, whether or not the view shows the guide or the
    /// template layer in it.
    #[test]
    fn a_halftoned_group_is_measured_without_its_guides_and_template_layers() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (what, item, hidden) in far_view_items() {
            let wide = Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look.clone());
            let mut dots = Node::group(NodeId(69), vec![Arc::new(wide), Arc::new(item)]);
            let params = json!({"frequency": 20});
            dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params, visible: true });
            let group = Node::group(NodeId(70), vec![Arc::new(dots)]);
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            for (view, b) in [("shown", drawn_bounds(&symbols, &group)), ("hidden", drawn_bounds_without(&symbols, &group, hidden))] {
                let b = b.unwrap();
                assert!((b.x1 - 100.0).abs() < 0.01, "{what} {view}: it ends at {}, not 100", b.x1);
            }
        }
    }

    /// A Vector Halftone over nothing but a guide or a template layer makes no dots, so it adds nothing to
    /// the box of a group that also holds a 50 points wide square, whether or not the view shows the item.
    #[test]
    fn a_halftone_of_view_items_alone_adds_nothing_to_the_rasterize_box() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (what, item, hidden) in far_view_items() {
            let square = Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look.clone());
            let mut dots = Node::group(NodeId(69), vec![Arc::new(item)]);
            dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params: json!({}), visible: true });
            let group = Node::group(NodeId(70), vec![Arc::new(square), Arc::new(dots)]);
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            for (view, b) in [("shown", drawn_bounds(&symbols, &group)), ("hidden", drawn_bounds_without(&symbols, &group, hidden))] {
                let b = b.unwrap();
                assert!((b.x1 - 50.0).abs() < 0.01, "{what} {view}: it ends at {}, not 50", b.x1);
            }
        }
    }

    /// Inverted dots fill blank paper, also where a guide or a template layer is left out of the art they
    /// are made from, so the box of a Rasterize image holds them. Clip to Art keeps them to the outline of
    /// the art, which a guide is not part of: beside other art, the dots end at that art.
    #[test]
    fn inverted_halftone_dots_over_view_items_are_in_the_rasterize_box() {
        // Gray, since inverted dots leave nothing of solid black art that Clip to Art clips them to.
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)), vectorcraft_color::Paint::None, 0.0);
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (what, item, hidden) in far_view_items() {
            for (clip, beside) in [(false, false), (false, true), (true, false), (true, true)] {
                let square = || Arc::new(Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look.clone()));
                let dots = inverted_halftone(69, beside.then(square).into_iter().chain([Arc::new(item.clone())]).collect(), clip);
                let drawn = crate::addons::halftone::art(&doc, &dots).unwrap().visual_bounds();
                let group = Node::group(NodeId(70), vec![square(), Arc::new(dots)]);
                let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
                let views = [
                    ("shown", drawn_bounds(&symbols, &group)),
                    ("hidden", drawn_bounds_without(&symbols, &group, hidden)),
                    ("export", drawn_bounds_without(&symbols, &group, ViewItems::EXPORT)),
                ];
                for (view, b) in views {
                    let (b, what) = (b.unwrap(), format!("{what} {view}, clip {clip}, beside a square {beside}"));
                    // Dots reach past the art by up to two cells of 3.6 pt. The box holds that reach
                    // unless Clip to Art is on.
                    let past = if clip { 7.21 } else { 0.01 };
                    let room = b.inflate(past, past);
                    assert!(drawn.is_some_and(|d| room.union(d) == room), "{what}: {b:?} without the dots in {drawn:?}");
                    if clip && beside && hidden.guides {
                        assert!((b.x1 - 50.0).abs() < 0.01, "{what}: it ends at {}, not 50", b.x1);
                    } else {
                        assert!(b.x1 > 549.9, "{what}: it ends at {}, before the dots", b.x1);
                    }
                }
            }
        }
    }

    /// `children` in a group with an inverted Vector Halftone that Clip to Art clips when `clip`.
    fn inverted_halftone(id: u64, children: Vec<Arc<Node>>, clip: bool) -> Node {
        let mut dots = Node::group(NodeId(id), children);
        let params = json!({"frequency": 20, "invert": true, "clip": clip});
        dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params, visible: true });
        dots
    }

    /// Clip to Art does not clip inverted dots when only a white stroke, which is drawn above them, has
    /// an outline: the dots fill the area of the art, out to a guide that an export leaves out.
    #[test]
    fn inverted_dots_that_only_a_white_stroke_could_clip_are_in_the_rasterize_box() {
        let [(_, guide, _), _] = far_view_items();
        let square = |id, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
        let color = vectorcraft_color::Paint::solid;
        let mark = square(68, Appearance::basic(color(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0));
        let white = square(69, Appearance::basic(vectorcraft_color::Paint::None, color(vectorcraft_color::Color::WHITE), 1.0));
        let mut doc = Document::new(600.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), dynamic: false, art: Arc::new(mark) });
        let placed = Node::new(NodeId(70), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let dots = inverted_halftone(71, vec![Arc::new(white), Arc::new(placed), Arc::new(guide)], true);
        let b = drawn_bounds_without(&doc.symbol_boxes(), &Node::group(NodeId(72), vec![Arc::new(dots)]), ViewItems::EXPORT).unwrap();
        // The dots reach up to two cells of 3.6 pt past the guide's end at 550.
        assert!(b.x1 > 557.19, "it ends at {}, before the dots", b.x1);
    }

    /// The dots of an object with a shadow 60 pt below it are made from the shadow too: the box leaves
    /// room for it once.
    #[test]
    fn the_shadow_that_inverted_dots_are_made_from_is_in_the_rasterize_box_once() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let [(_, guide, _), _] = far_view_items();
        let square = Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
        let mut dots = inverted_halftone(69, vec![Arc::new(square), Arc::new(guide)], false);
        let below = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 60, "blur": 0}), visible: true };
        dots.appearance.effects.insert(0, below);
        let doc = Document::new(600.0, 200.0);
        let b = drawn_bounds_without(&doc.symbol_boxes(), &Node::group(NodeId(70), vec![Arc::new(dots)]), ViewItems::EXPORT).unwrap();
        assert!(b.y1 > 109.9 && b.y1 < 125.0, "it ends at {}, not a little below the shadow at 110", b.y1);
    }

    /// The halftones in an inverted one ask for each other's areas again, and each is kept: ten nested ones
    /// around a guide take tens of measurements, not thousands, with Clip to Art and also when their
    /// area takes too many cells for dots.
    #[test]
    fn the_areas_of_nested_inverted_halftones_are_kept_while_the_outer_one_is_measured() {
        use crate::addons::halftone::MEASURED;
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let [(_, guide, _), _] = far_view_items();
        let doc = Document::new(600.0, 200.0);
        let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        for (clip, frequency) in [(false, 20), (true, 20), (false, 300)] {
            let square = Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look.clone());
            let inner = Node::group(NodeId(69), vec![Arc::new(square), Arc::new(guide.clone())]);
            let nested = (70..80).fold(inner, |art, id| {
                let mut dots = inverted_halftone(id, vec![Arc::new(art)], clip);
                dots.appearance.effects[0].params["frequency"] = json!(frequency);
                dots
            });
            let group = Node::group(NodeId(80), vec![Arc::new(nested)]);
            for b in [drawn_bounds, |symbols: &SymbolBoxes, n: &Node| drawn_bounds_without(symbols, n, ViewItems::EXPORT)] {
                let before = MEASURED.get();
                assert!(b(&doc.symbol_boxes(), &group).is_some());
                let measured = MEASURED.get() - before;
                assert!(measured <= 200, "{measured} measurements, clip {clip}, {frequency} lpi");
            }
        }
    }

    /// An inverted halftone that would take too many cells makes no dots, so a template layer in its
    /// outline that an export leaves out does not enlarge the box.
    #[test]
    fn an_inverted_halftone_of_too_many_cells_leaves_view_items_out_of_the_rasterize_box() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let doc = Document::new(600.0, 200.0);
        for (what, item, _) in far_view_items() {
            let square = Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look.clone());
            let mut dots = inverted_halftone(69, vec![Arc::new(square), Arc::new(item)], true);
            dots.appearance.effects[0].params["frequency"] = json!(300);
            let b = drawn_bounds_without(&doc.symbol_boxes(), &Node::group(NodeId(70), vec![Arc::new(dots)]), ViewItems::EXPORT).unwrap();
            assert!((b.x1 - 50.0).abs() < 0.01, "{what}: it ends at {}, not 50", b.x1);
        }
    }

    /// The dots of a halftone without Clip to Art are in the box, two cells past the square they are made
    /// from. At 300 lines per inch a guide or a template layer that an export leaves out makes the area of
    /// the dots take too many cells, so there are no dots and the box ends at the square.
    #[test]
    fn unclipped_dots_are_in_the_rasterize_box_only_when_the_halftone_makes_them() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let doc = Document::new(600.0, 200.0);
        for (what, item, _) in far_view_items() {
            for (frequency, right) in [(20, 57.2), (300, 50.0)] {
                let square = Node::path(NodeId(68), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look.clone());
                let mut dots = Node::group(NodeId(69), vec![Arc::new(square), Arc::new(item.clone())]);
                let params = json!({"frequency": frequency, "clip": false});
                dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params, visible: true });
                let group = Node::group(NodeId(70), vec![Arc::new(dots)]);
                let b = drawn_bounds_without(&doc.symbol_boxes(), &group, ViewItems::EXPORT).unwrap();
                assert!((b.x1 - right).abs() < 0.01, "{what}, {frequency} lpi: it ends at {}, not {right}", b.x1);
            }
        }
    }

    /// An outline that is one anchor point has no area for dots: the box does not reach to the origin.
    #[test]
    fn inverted_dots_in_an_outline_without_area_add_nothing_to_the_rasterize_box() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let [(_, guide, _), _] = far_view_items();
        let mut point = craft_geom::BezPath::new();
        point.move_to((400.0, 30.0));
        let point = Node::path(NodeId(68), craft_geom::PathData::from_bezpath(&point), look.clone());
        let dots = inverted_halftone(69, vec![Arc::new(point), Arc::new(guide)], true);
        let square = Node::path(NodeId(70), shapes::rectangle(Rect::new(300.0, 0.0, 350.0, 50.0)), look);
        let doc = Document::new(600.0, 200.0);
        let group = Node::group(NodeId(71), vec![Arc::new(square), Arc::new(dots)]);
        let b = drawn_bounds_without(&doc.symbol_boxes(), &group, ViewItems::EXPORT).unwrap();
        assert!((b.x0 - 300.0).abs() < 0.01, "it starts at {}, not 300", b.x0);
    }

    /// Symbol art with halftone dots that are not clipped is measured with the room the dots need. An
    /// instance beside them, whose art holds a guide or a template layer at x 500 that the view hides,
    /// still counts by what it draws: the box ends near the 100 points wide dots.
    #[test]
    fn an_instance_beside_unclipped_dots_in_symbol_art_is_measured_without_hidden_view_items() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = |id, side: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, 50.0)), look.clone()));
        let instance = |id, name: &str| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY }));
        for (what, item, hidden) in far_view_items() {
            let mut dots = Node::group(NodeId(71), vec![square(72, 100.0)]);
            let params = json!({"frequency": 20, "clip": false});
            dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params, visible: true });
            let mut doc = Document::new(600.0, 200.0);
            for (name, art) in [
                ("Inner", Node::group(NodeId(73), vec![square(74, 50.0), Arc::new(item)])),
                ("Outer", Node::group(NodeId(75), vec![Arc::new(dots), instance(76, "Inner")])),
            ] {
                doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
            }
            let symbols = doc.symbol_boxes();
            let group = Node::group(NodeId(77), vec![instance(78, "Outer")]);
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            let shown = drawn_bounds(&symbols, &group).unwrap();
            assert!(shown.x1 > 549.0, "{what} shown: {shown:?} holds the item");
            let b = drawn_bounds_without(&symbols, &group, hidden).unwrap();
            assert!(b.x1 >= 99.99 && b.x1 < 150.0, "{what} hidden: it ends at {}, not near the dots", b.x1);
        }
    }

    /// On screen, a group with a Pathfinder Intersect effect draws the result in place of a clipping
    /// layer whose Preview is off, so its box stays at the clip. Trap keeps the layer, which draws whole.
    #[test]
    fn a_pathfinder_effect_that_replaces_an_outlined_layer_is_measured_at_its_clip() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (effect, right) in [("pathfinder.intersect", 50.0), ("pathfinder.trap", 550.0)] {
            let mut group = Node::group(NodeId(2), vec![Arc::new(square.clone()), Arc::new(outlined_layer_with_far_square())]);
            group.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
            let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
            let b = drawn_bounds(&symbols, &group).unwrap();
            assert!((b.x1 - right).abs() < 0.01, "{effect}: it ends at {}, not {right}", b.x1);
        }
    }

    /// An instance beside a halftoned instance of the same symbol keeps the art that a layer in the
    /// symbol, whose Preview is off, draws past its clip: the reach measured for the dots is not used
    /// for it. The shadowed square gives the symbol art an effect to measure for the dots.
    #[test]
    fn an_instance_beside_a_halftoned_one_holds_its_outlined_layers_art_past_the_clip() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let mut shadowed = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
        shadowed.appearance.effects.push(shadow(20.0));
        let art = Arc::new(Node::group(NodeId(2), vec![Arc::new(outlined_layer_with_far_square()), Arc::new(shadowed)]));
        let mut doc = Document::new(600.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Art".into(), dynamic: false, art });
        let symbols = doc.symbol_boxes();
        let instance = |id| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY }));
        let mut dots = Node::group(NodeId(3), vec![instance(4)]);
        dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params: json!({}), visible: true });
        let group = Node::group(NodeId(5), vec![Arc::new(dots), instance(6)]);
        let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        let b = drawn_bounds(&symbols, &group).unwrap();
        assert!(b.x1 >= 550.0 - 0.01, "{b:?} holds the square that ends at x 550");
    }

    /// A clipped Repeater with a Transform effect clips in Preview what a layer in its source draws
    /// past its own clip, so its box stays at the boundary, which ends at x 100.
    #[test]
    fn a_moved_clipped_repeaters_box_stays_at_its_boundary_in_preview() {
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        let [_, _, (_, mut repeat)] = live_holders(&outlined_layer_with_far_square());
        let NodeKind::Repeat(spec) = &mut repeat.kind else { panic!("a repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = true;
        let params = json!({"moveH": 20});
        repeat.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
        let _preview = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        let b = cull_bounds(&symbols, &repeat).unwrap();
        assert!(b.x1 < 400.0, "{b:?} leaves out the square past the boundary");
    }

    #[test]
    fn effects_on_type_and_groups_in_live_objects_are_measured_without_culling_room() {
        let _fonts = fonts_steady();
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let mut lettering = stroked_type(1, "I");
        lettering.appearance.effects.push(shadow(20.0));
        let mut group = Node::group(NodeId(2), vec![Arc::new(stroked_type(1, "I"))]);
        group.appearance.effects.push(shadow(20.0));
        for (what, member) in [("type", lettering), ("group", group)] {
            for (holder, live) in live_holders(&member) {
                let (drawn, culled) = reaches(&symbols, &live);
                assert!((drawn - 20.0).abs() < 1e-6, "{what} in a {holder}: the shadow paints 20 pt past the {what}, measured {drawn}");
                assert!(culled > 50.0, "{what} in a {holder}: culling leaves the miter spikes' room as well, {culled}");
                let (plain, bounds) = with_fonts_unchanged(|| (live.visual_bounds_with(&symbols).unwrap(), drawn_bounds(&symbols, &live).unwrap()));
                assert!(near(bounds, plain.inflate(20.0, 20.0)), "{what} in a {holder}: {bounds:?} around {plain:?}");
            }
        }
    }

    /// Type and a square with an 8 pt stroke and a shadow of 20 pt each reach 20 pt past themselves
    /// in the art of a symbol, for an instance alone, one with a shadow of 10 pt of its own and either
    /// in a live object. Culling leaves the room for the longest miters as well.
    #[test]
    fn effects_on_stroked_art_in_a_symbol_are_measured_without_culling_room() {
        use vectorcraft_color::{Color, Paint};
        let _fonts = fonts_steady();
        let mut lettering = stroked_type(1, "I");
        lettering.appearance.effects.push(shadow(20.0));
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0);
        let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        square.appearance.effects.push(shadow(20.0));
        for (what, art) in [("type", lettering), ("square", square)] {
            let mut doc = Document::new(200.0, 200.0);
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Art".into(), dynamic: false, art: Arc::new(art) });
            let symbols = doc.symbol_boxes();
            for own in [0.0, 10.0] {
                let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
                if own > 0.0 {
                    instance.appearance.effects.push(shadow(own));
                }
                let want = 20.0 + own;
                let (b, painted, culled) = with_fonts_unchanged(|| {
                    (
                        instance.visual_bounds_with(&symbols).unwrap(),
                        painted_reach(&symbols, &instance).unwrap(),
                        cull_bounds(&symbols, &instance).unwrap(),
                    )
                });
                assert!(near(painted, b.inflate(want, want)), "{what}, own shadow {own}: {painted:?} around {b:?}");
                assert!(culled.width() > b.width() + 100.0, "{what}, own shadow {own}: culling leaves {culled:?} around {b:?}");
                for (holder, live) in live_holders(&instance) {
                    let (drawn, culled) = reaches(&symbols, &live);
                    assert!((drawn - want).abs() < 1e-6, "{what}, own shadow {own}, in a {holder}: {drawn}, not {want}");
                    assert!(culled > 50.0, "{what}, own shadow {own}, in a {holder}: culling leaves {culled}");
                }
            }
        }
    }

    /// A stroked square with a shadow of 20 pt reaches 20 pt past itself in a live object, and in the
    /// art of an instance that Offset Path reshapes.
    #[test]
    fn a_shadow_on_a_stroked_path_is_measured_without_culling_room() {
        use vectorcraft_color::{Color, Paint};
        let square = |shadowed: bool| {
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0);
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
            if shadowed {
                n.appearance.effects.push(shadow(20.0));
            }
            n
        };
        let doc = Document::new(200.0, 200.0);
        for (holder, live) in live_holders(&square(true)) {
            let (drawn, culled) = reaches(&doc.symbol_boxes(), &live);
            assert!((drawn - 20.0).abs() < 1e-6, "in a {holder}: {drawn}");
            assert!(culled > 50.0, "in a {holder}: culling leaves {culled}");
        }
        let reshaped = |shadowed: bool| {
            let mut doc = Document::new(200.0, 200.0);
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), dynamic: false, art: Arc::new(square(shadowed)) });
            let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
            instance.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
            drawn_bounds(&doc.symbol_boxes(), &instance).unwrap()
        };
        let (plain, shadowed) = (reshaped(false), reshaped(true));
        assert!(near(shadowed, plain.inflate(20.0, 20.0)), "offset: {shadowed:?} around {plain:?}");
    }

    /// In an envelope, the shadow of 20 pt on a fill of type in the middle of a wide rectangle stays
    /// inside the rectangle. A group of the two with a shadow of 10 pt reaches 10 pt past it, and 60 pt
    /// when the rectangle has a shadow of 50 pt: the shadows of separate objects do not add up.
    #[test]
    fn the_shadow_of_a_fill_of_type_inside_a_wide_group_does_not_widen_an_envelope() {
        let _fonts = fonts_steady();
        let mut doc = Document::new(200.0, 200.0);
        let mut lettering = plain_type(1, "I");
        lettering.appearance.items.push(shadowed_fill());
        let letter = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
        let card = |member: &Node, back_shadow: f64| {
            let mut back = Node::path(NodeId(2), shapes::rectangle(Rect::new(-50.0, -50.0, 150.0, 150.0)), Appearance::default_art());
            if back_shadow > 0.0 {
                back.appearance.effects.push(shadow(back_shadow));
            }
            let mut group = Node::group(NodeId(4), vec![Arc::new(back), Arc::new(member.clone())]);
            group.appearance.effects.push(shadow(10.0));
            group
        };
        let instance = |name: &str| Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        for (name, art) in [("Letter", lettering.clone()), ("Card 0", card(&lettering, 0.0)), ("Card 50", card(&lettering, 50.0))] {
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        let symbols = doc.symbol_boxes();
        for (back, symbol, want) in [(0.0, "Card 0", 10.0), (50.0, "Card 50", 60.0)] {
            for (what, member) in [
                ("a group with type", card(&lettering, back)),
                ("a group with a symbol instance of type", card(&letter, back)),
                ("a symbol instance of the group", instance(symbol)),
            ] {
                let [(_, envelope), ..] = live_holders(&member);
                let (drawn, culled) = reaches(&symbols, &envelope);
                assert!((drawn - want).abs() < 1e-6, "{what}, a shadow of {back} pt on the rectangle: {drawn}, not {want}");
                assert!(culled >= want - 1e-6, "{what}, a shadow of {back} pt on the rectangle: culling leaves {culled}");
            }
        }
    }

    #[test]
    fn effects_on_an_own_fill_of_a_group_or_type_in_a_live_object_are_measured() {
        let _fonts = fonts_steady();
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let group = |member: Node| {
            let mut group = Node::group(NodeId(2), vec![Arc::new(member)]);
            group.appearance.items.push(shadowed_fill());
            group
        };
        for (holder, live) in live_holders(&group(stroked_type(1, "I"))) {
            // The fill paints the letters, which their strokes and layout box reach past.
            let (drawn, _) = reaches(&symbols, &live);
            assert!(drawn > 1.0 && drawn < 20.0, "group in a {holder}: {drawn}");
        }
        for (holder, live) in live_holders(&group(plain_type(1, "I"))) {
            let (drawn, culled) = reaches(&symbols, &live);
            assert!(drawn > 1.0 && culled >= drawn - 1e-6, "group in a {holder}: culling, {culled}, holds the shadow, {drawn}");
        }
        let mut lettering = plain_type(1, "I");
        lettering.appearance.items.push(shadowed_fill());
        for (holder, live) in live_holders(&lettering) {
            // The shadow counts once around the type, whether or not the object draws it as outlines.
            let (drawn, culled) = reaches(&symbols, &live);
            assert!((drawn - 20.0).abs() < 1e-6, "type in a {holder}: {drawn}");
            assert!(culled >= 20.0 - 1e-6, "type in a {holder}: culling leaves {culled}");
        }
    }

    /// Type whose own fill has a shadow of 20 pt, in an envelope inside an object with a shadow of
    /// 10 pt of its own: that object's shadow falls around the fill's.
    #[test]
    fn the_shadow_of_a_fill_of_type_below_an_object_with_effects_in_an_envelope_is_measured() {
        let _fonts = fonts_steady();
        let mut doc = Document::new(200.0, 200.0);
        let mut lettering = plain_type(1, "I");
        lettering.appearance.items.push(shadowed_fill());
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: false, art: Arc::new(lettering.clone()) });
        let symbols = doc.symbol_boxes();
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
        let group = Node::group(NodeId(2), vec![Arc::new(lettering.clone())]);
        let [envelope, blend, repeat] = live_holders(&lettering);
        for (what, inner) in [("type", lettering), ("group", group), ("symbol instance", instance), envelope, blend, repeat] {
            for own in [0.0, 10.0] {
                let mut inner = inner.clone();
                if own > 0.0 {
                    inner.appearance.effects.push(shadow(own));
                }
                let [(_, outer), ..] = live_holders(&inner);
                let (drawn, culled) = reaches(&symbols, &outer);
                let want = 20.0 + own;
                assert!((drawn - want).abs() < 1e-6, "{what} with a shadow of {own} pt: measured {drawn}, not {want}");
                assert!(culled >= want - 1e-6, "{what} with a shadow of {own} pt: culling leaves {culled}, less than {want}");
            }
        }
    }

    /// A geometry effect on type, on its fill or on a group that holds it draws the type as its
    /// outlines, whose fill keeps its shadow in every live object. Offset Path takes the outlines
    /// past the type's box on each side, and the shadow's 20 pt counts once around them.
    #[test]
    fn the_shadow_of_a_fill_of_type_that_a_geometry_effect_outlines_is_measured() {
        let _fonts = fonts_steady();
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let offset = || Effect { id: "path.offsetPath".into(), params: json!({"offset": 60}), visible: true };
        let lettering = |effects: Vec<Effect>| {
            let mut n = plain_type(1, "I");
            n.appearance.items.push(fill_with(effects));
            n
        };
        let members = |x: f64| {
            let mut own = lettering(vec![shadow(x)]);
            own.appearance.effects.push(offset());
            let mut group = Node::group(NodeId(2), vec![Arc::new(lettering(vec![shadow(x)]))]);
            group.appearance.effects.push(offset());
            [("type", own), ("type's fill", lettering(vec![offset(), shadow(x)])), ("group", group)]
        };
        for ((what, flat), (_, shadowed)) in members(0.0).into_iter().zip(members(20.0)) {
            for ((holder, flat), (_, shadowed)) in live_holders(&flat).into_iter().zip(live_holders(&shadowed)) {
                let ((drawn, culled), (drawn_past, culled_past)) = (reaches(&symbols, &flat), reaches(&symbols, &shadowed));
                assert!(drawn > 1.0, "Offset Path on a {what} in a {holder} reaches past the type's box: {drawn}");
                assert!((drawn_past - drawn - 20.0).abs() < 1e-6, "Offset Path on a {what} in a {holder}: {drawn}, with the shadow {drawn_past}");
                assert!((culled_past - culled - 20.0).abs() < 1e-6, "Offset Path on a {what} in a {holder}: culling, {culled}, {culled_past}");
                assert!(culled_past >= drawn_past - 1e-6, "Offset Path on a {what} in a {holder}: culling leaves {culled_past}, not {drawn_past}");
            }
        }
    }

    /// A blend, repeat or symbol instance draws the shadow of 20 pt on the fill of its type, and a
    /// shadow of 10 pt of its own falls around that.
    #[test]
    fn a_live_object_or_symbol_instance_draws_the_shadow_of_a_fill_of_its_type() {
        let _fonts = fonts_steady();
        let mut doc = Document::new(200.0, 200.0);
        let mut lettering = plain_type(1, "I");
        lettering.appearance.items.push(shadowed_fill());
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: false, art: Arc::new(lettering.clone()) });
        let symbols = doc.symbol_boxes();
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
        let [_, blend, repeat] = live_holders(&lettering);
        for (what, plain) in [("symbol instance", instance), blend, repeat] {
            let mut shadowed = plain.clone();
            shadowed.appearance.effects.push(shadow(10.0));
            let (b, live, drawn, painted, culled) = with_fonts_unchanged(|| {
                (
                    plain.visual_bounds_with(&symbols).unwrap(),
                    drawn_bounds(&symbols, &plain).unwrap(),
                    drawn_bounds(&symbols, &shadowed).unwrap(),
                    painted_reach(&symbols, &shadowed).unwrap(),
                    cull_bounds(&symbols, &shadowed).unwrap(),
                )
            });
            assert!(near(live, b.inflate(20.0, 20.0)), "{what} without effects: {live:?} around {b:?}");
            assert!(near(drawn, b.inflate(20.0, 20.0)), "{what} before its own shadow: {drawn:?} around {b:?}");
            assert!(near(painted, b.inflate(30.0, 30.0)), "{what} with its own shadow: {painted:?} around {b:?}");
            assert!(culled.inflate(1e-6, 1e-6).contains_rect(painted), "{what}: culling, {culled:?}, holds {painted:?}");
        }
    }

    /// A zoom Radial Blur reaches as far as the art it blurs is large, so on a fill of type in the
    /// art of an instance at 300% it reaches three times as far as at 100%.
    #[test]
    fn a_blur_on_a_fill_of_type_in_symbol_art_is_measured_at_the_instances_size() {
        let _fonts = fonts_steady();
        let mut doc = Document::new(200.0, 200.0);
        let mut lettering = plain_type(1, "I");
        let blur = Effect { id: "blur.radial".into(), params: json!({"method": "zoom", "amount": 100}), visible: true };
        lettering.appearance.items.push(fill_with(vec![blur]));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: false, art: Arc::new(lettering) });
        let symbols = doc.symbol_boxes();
        let reach = |scale: f64| {
            let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::scale(scale) });
            art_type_reach(&symbols, &instance, false, false, true)
        };
        let (whole, tripled) = with_fonts_unchanged(|| (reach(1.0), reach(3.0)));
        assert!(whole > 1.0 && (tripled / whole - 3.0).abs() < 0.01, "{whole} at 100%, {tripled} at 300%");
    }

    /// In an envelope, culling holds the shadow of a type's fill and leaves the room for the miter
    /// spikes of the character strokes, in the type itself and in the art of a symbol.
    #[test]
    fn culling_holds_the_shadow_of_a_fill_of_type_and_the_room_for_its_spikes() {
        let _fonts = fonts_steady();
        let mut doc = Document::new(200.0, 200.0);
        let mut lettering = stroked_type(1, "I");
        lettering.appearance.items.push(shadowed_fill());
        let NodeKind::Text(t) = &mut lettering.kind else { panic!("type") };
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: false, art: Arc::new(lettering.clone()) });
        let symbols = doc.symbol_boxes();
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
        let spikes = with_fonts_unchanged(|| type_reach_past(&symbols, &lettering));
        assert!(spikes > 30.0, "{spikes}");
        for (what, member) in [("type", lettering), ("symbol instance", instance)] {
            let [(_, envelope), ..] = live_holders(&member);
            let (drawn, culled) = reaches(&symbols, &envelope);
            // The shadow of 20 falls from the letters of the fill, and the type's box already holds the
            // 4 pt that their stroke paints around them.
            assert!((16.0 - 1e-6..20.0 - 1e-6).contains(&drawn), "{what}: the shadow of 20 counts from the letters: {drawn}");
            assert!(culled >= spikes.max(drawn) - 1e-6, "{what}: culling leaves {culled} for spikes of {spikes} and paint {drawn} past the type");
        }
    }

    /// A shadow on type's own fill falls from the letters, not from the painted frame around them or the
    /// strokes of the characters: it widens the drawn box only on the sides where it passes them.
    #[test]
    fn the_shadow_of_a_fill_of_type_is_measured_from_the_letters_and_not_from_their_frame() {
        let _fonts = fonts_steady();
        let doc = Document::new(400.0, 400.0);
        let symbols = doc.symbol_boxes();
        let frame = Rect::new(20.0, 20.0, 320.0, 320.0);
        let drawn = |x: Option<f64>| {
            let mut n = plain_type(1, "I");
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
            t.xf = Affine::IDENTITY;
            let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            t.type_path_paint = Some(Box::new(Appearance::basic(black, vectorcraft_color::Paint::None, 0.0)));
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
            n.appearance.items.push(fill_with(x.map(shadow).into_iter().collect()));
            drawn_bounds(&symbols, &n).unwrap()
        };
        let (plain, near_shadow, far_shadow) = with_fonts_unchanged(|| (drawn(None), drawn(Some(20.0)), drawn(Some(300.0))));
        assert!(near(plain, frame), "the painted frame holds the letters: {plain:?}");
        // The letters start at the top left corner of the frame, and the shadow is measured on all sides.
        assert!(near_shadow.x0 < frame.x0 - 10.0, "the shadow passes the left side: {near_shadow:?}");
        assert!((near_shadow.x1 - frame.x1).abs() < 1e-6, "the shadow ends inside the right side: {near_shadow:?}");
        assert!((near_shadow.y1 - frame.y1).abs() < 1e-6, "the shadow ends inside the bottom: {near_shadow:?}");
        // From the letters, which end less than 100 pt into the frame.
        let past = far_shadow.x1 - frame.x1;
        assert!(past > 1.0 && past < 100.0, "a shadow of 300 pt passes the right side by {past}");
    }

    /// The effects of separate objects in a symbol's art each reach from their own object: a
    /// rectangle's 50 pt shadow and the 20 pt shadow of a fill of type inside it paint 50 pt past
    /// the art, not 70.
    #[test]
    fn the_effects_of_separate_objects_in_symbol_art_do_not_add_up() {
        let _fonts = fonts_steady();
        let mut doc = Document::new(200.0, 200.0);
        let mut lettering = plain_type(1, "I");
        lettering.appearance.items.push(shadowed_fill());
        let mut back = Node::path(NodeId(2), shapes::rectangle(Rect::new(-50.0, -50.0, 150.0, 150.0)), Appearance::default_art());
        back.appearance.effects.push(shadow(50.0));
        let art = Node::group(NodeId(4), vec![Arc::new(back), Arc::new(lettering)]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Card".into(), dynamic: false, art: Arc::new(art) });
        let symbols = doc.symbol_boxes();
        let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
        instance.appearance.effects.push(shadow(10.0));
        let (b, drawn) = with_fonts_unchanged(|| (instance.visual_bounds_with(&symbols).unwrap(), drawn_bounds(&symbols, &instance).unwrap()));
        assert!(near(drawn, b.inflate(50.0, 50.0)), "{drawn:?} around {b:?}");
    }

    /// The shadow of a fill of type does not widen a live object that draws its type as outlines
    /// when the type is under a clip, which hides it, in a compound shape, whose area does not take
    /// it, or in a group with Pathfinder › Add whose top object's appearance the result takes.
    #[test]
    fn the_shadow_of_a_fill_of_type_that_a_group_does_not_draw_is_not_measured() {
        let _fonts = fonts_steady();
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let members = |x: f64| {
            let mut lettering = plain_type(1, "I");
            lettering.appearance.items.push(fill_with(vec![shadow(x)]));
            let frame = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
            let mut clip = Node::group(NodeId(3), vec![Arc::new(frame), Arc::new(lettering.clone())]);
            clip.set_clips(true);
            let mut shape = Node::group(NodeId(4), vec![Arc::new(lettering.clone())]);
            shape.extras_mut().compound_shape = true;
            let top = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
            let mut added = Node::group(NodeId(6), vec![Arc::new(lettering), Arc::new(top)]);
            added.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
            [("clip group", clip), ("compound shape", shape), ("group with Add", added)]
        };
        for ((what, flat), (_, shadowed)) in members(0.0).into_iter().zip(members(20.0)) {
            for ((holder, mut flat), (_, mut shadowed)) in live_holders(&flat).into_iter().zip(live_holders(&shadowed)) {
                flat.appearance.effects.push(shadow(10.0));
                shadowed.appearance.effects.push(shadow(10.0));
                let (without, with) = with_fonts_unchanged(|| (drawn_bounds(&symbols, &flat).unwrap(), drawn_bounds(&symbols, &shadowed).unwrap()));
                assert!(near(with, without), "{what} in a {holder}: {with:?}, not {without:?}");
            }
        }
    }

    #[test]
    fn an_own_fills_shadow_counts_once_in_a_groups_drawn_bounds() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let mut group = Node::group(NodeId(2), vec![Arc::new(square)]);
        group.appearance.items.push(shadowed_fill());
        assert_eq!(drawn_bounds(&symbols, &group), Some(Rect::new(-20.0, -20.0, 30.0, 30.0)));
    }

    #[test]
    fn a_repeats_own_effects_are_measured_around_what_its_copies_draw() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let mut source = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        source.appearance.effects.push(shadow(20.0));
        let [_, _, (_, plain)] = live_holders(&source);
        let mut live = plain.clone();
        live.appearance.effects.push(shadow(5.0));
        let b = plain.visual_bounds_with(&symbols).unwrap();
        for (what, got, reach) in [
            ("the copies' shadows count once", drawn_bounds(&symbols, &live), 20.0),
            ("the repeat's own shadow falls around them", painted_reach(&symbols, &live), 25.0),
        ] {
            let (got, want) = (got.unwrap(), b.inflate(reach, reach));
            assert!(near(got, want), "{what}: {got:?}, not {want:?}");
        }
    }

    /// A Transform effect that widens a tall bar to four times its width widens the copies and keys
    /// that a repeat or a spine turns on their side by far more than it widens the bar itself, so
    /// the box holds each one where it is drawn. A blend without effects holds its turned key too.
    #[test]
    fn turned_copies_and_blend_keys_are_measured_where_they_are_drawn() {
        let doc = Document::new(400.0, 400.0);
        let symbols = doc.symbol_boxes();
        // A bar 2 pt wide and 20 pt tall.
        let bar = |id: u64, x: f64, y: f64, widened: bool| {
            let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x - 1.0, y - 10.0, x + 1.0, y + 10.0)), look);
            if widened {
                let params = json!({"scaleH": 400, "scaleV": 100, "reference": 4});
                n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            }
            Arc::new(n)
        };
        let radial = NodeKind::Repeat(RepeatSpec::radial(vec![bar(1, 48.0, 35.0, true)], 4, Some(12.0)));
        // The spine runs right and then down, so the last key and the step before it turn a quarter.
        let blend = |widened: bool| {
            let spec = vectorcraft_doc::BlendSpec {
                spacing: vectorcraft_doc::BlendSpacing::Steps(1),
                orientation: vectorcraft_doc::BlendOrientation::AlignToPath,
                ..Default::default()
            };
            let keys = vec![bar(1, 100.0, 100.0, widened), bar(2, 200.0, 100.0, widened), bar(3, 200.0, 200.0, widened)];
            NodeKind::Blend { children: keys, spec: Box::new(spec) }
        };
        for (what, kind, x0, x1) in [
            // Copies around (48, 47): two of them on their side, 80 pt wide around x 36 and 60.
            ("radial repeat", radial, -4.0, 100.0),
            ("blend of widened keys", blend(true), 96.0, 240.0),
            ("blend without effects", blend(false), 99.0, 210.0),
        ] {
            let plain = Node::new(NodeId(9), kind);
            let mut shadowed = plain.clone();
            shadowed.appearance.effects.push(shadow(5.0));
            for (which, live) in [("no effect", plain), ("a shadow", shadowed)] {
                let b = drawn_bounds(&symbols, &live).unwrap();
                assert!((b.x0 - x0).abs() < 1e-6 && (b.x1 - x1).abs() < 1e-6, "{what} with {which} of its own: {b:?}, not from {x0} to {x1}");
            }
        }
    }

    /// Type keys with a shadow of 20 pt on an own fill, turned by Align to Path: the shadow counts once
    /// around each key where the blend places it, with or without a shadow of the blend's own.
    #[test]
    fn the_shadow_of_a_fill_of_type_widens_a_blend_on_a_path() {
        let _fonts = fonts_steady();
        let doc = Document::new(400.0, 400.0);
        let symbols = doc.symbol_boxes();
        let blend = |shadowed: bool| {
            let key = |id: u64, x: f64, y: f64| {
                let mut n = plain_type(id, "I");
                let mut fill = shadowed_fill();
                if !shadowed {
                    fill.effects_mut().clear();
                }
                n.appearance.items.push(fill);
                n.transform(Affine::translate((x, y)), false);
                Arc::new(n)
            };
            let spec = vectorcraft_doc::BlendSpec {
                spacing: vectorcraft_doc::BlendSpacing::Steps(1),
                orientation: vectorcraft_doc::BlendOrientation::AlignToPath,
                ..Default::default()
            };
            let keys = vec![key(1, 0.0, 0.0), key(2, 100.0, 0.0), key(3, 100.0, 100.0)];
            Node::new(NodeId(9), NodeKind::Blend { children: keys, spec: Box::new(spec) })
        };
        for own in [0.0, 5.0] {
            let measured = |shadowed: bool| {
                let mut n = blend(shadowed);
                if own > 0.0 {
                    n.appearance.effects.push(shadow(own));
                }
                drawn_bounds(&symbols, &n).unwrap()
            };
            let (with, without) = with_fonts_unchanged(|| (measured(true), measured(false)));
            assert!(near(with, without.inflate(20.0, 20.0)), "with an own shadow of {own} pt: {with:?} around {without:?}");
        }
    }

    /// An envelope, a blend and a repeat draw the art of an Intertwine group where the group's Transform
    /// effect moves it, so the moved art counts, also in a group with effects and in symbol art. A blend
    /// and a repeat clip to the region it moves.
    #[test]
    fn an_intertwine_group_that_its_effect_moves_is_measured_where_it_is_drawn() {
        let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true };
        check_intertwine_reaches(moved, 200.0);
    }

    /// A drop shadow of an Intertwine group counts in the same places, and never moves the region that
    /// the group clips to.
    #[test]
    fn the_shadow_of_an_intertwine_group_is_measured_and_moves_no_clip_region() {
        check_intertwine_reaches(shadow(200.0), 0.0);
    }

    /// Checks how far an Intertwine group with `effect`, which paints 200 pt past it, is measured in
    /// each of [`live_holders`], alone and in other objects. In a blend and a repeat it moves the region
    /// that the group clips to by `region`. As a clipping path the group itself paints nothing.
    fn check_intertwine_reaches(effect: Effect, region: f64) {
        let square = |id: u64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art()));
        let mut woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![square(1), square(2)] });
        woven.appearance.effects.push(effect);
        let mut group = Node::group(NodeId(4), vec![Arc::new(woven.clone())]);
        group.appearance.effects.push(shadow(5.0));
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Woven".into(), dynamic: false, art: Arc::new(woven.clone()) });
        let symbols = doc.symbol_boxes();
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY });
        let shadowed = |mut n: Node| {
            n.appearance.effects.push(shadow(5.0));
            n
        };
        let grouped_instance = shadowed(Node::group(NodeId(6), vec![Arc::new(instance.clone())]));
        let blend = shadowed(Node::new(NodeId(7), NodeKind::Blend { children: vec![Arc::new(woven.clone())], spec: Default::default() }));
        // Outside an envelope the effect moves the region that a clipping path clips to, where the wide
        // art under it shows. An envelope leaves the effect out of the region.
        let wide = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 80.0)), Appearance::default_art());
        let clip = Node::new(NodeId(8), NodeKind::Group { children: vec![Arc::new(woven.clone()), Arc::new(wide.clone())], clip: true });
        // The region of a clip whose clipping path is itself such a clip moves too. A clip that stays
        // where it is hides what the moved region in it shows past it.
        let nested = Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(clip.clone()), Arc::new(wide)], clip: true });
        let hidden = Node::new(NodeId(12), NodeKind::Group { children: vec![square(13), Arc::new(clip.clone())], clip: true });
        for (what, member, bent, plain) in [
            ("a clipping path that is a clip group", nested, 0.0, region),
            ("a moved region under a clip", hidden, 0.0, 0.0),
            ("an Intertwine group", woven, 200.0, 200.0),
            ("a shadowed group", group, 205.0, 205.0),
            ("a symbol instance", instance.clone(), 200.0, 200.0),
            ("a shadowed instance", shadowed(instance), 205.0, 205.0),
            ("a shadowed group of an instance", grouped_instance, 205.0, 205.0),
            ("a shadowed blend", blend, 205.0, 205.0),
            ("a clipping path", clip, 0.0, region),
        ] {
            for (holder, live) in live_holders(&member) {
                let want = if holder == "envelope" { bent } else { plain };
                let (drawn, culled) = reaches(&symbols, &live);
                assert!((drawn - want).abs() < 1e-6, "{what} in a {holder}: {drawn}, not {want}");
                assert!(culled >= want - 1e-6, "{what} in a {holder}, culled: {culled}, less than {want}");
            }
        }
    }

    /// Offset Path at -30 pt leaves nothing of the region that an Intertwine group of 40 pt squares
    /// clips to, so the region does not reach past the clip group.
    #[test]
    fn a_clip_region_that_offset_path_shrinks_away_adds_no_room() {
        let doc = Document::new(1200.0, 1200.0);
        let symbols = doc.symbol_boxes();
        let square =
            |id: u64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(1000.0, 1000.0, 1040.0, 1040.0)), Appearance::default_art()));
        let mut woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![square(1), square(2)] });
        woven.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": -30}), visible: true });
        let clip = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(woven), square(5)], clip: true });
        for (holder, live) in live_holders(&clip) {
            let (drawn, culled) = reaches(&symbols, &live);
            // Culling may leave room for the strokes, but none for a region.
            assert!(drawn < 1e-6 && culled < 50.0, "in a {holder}: {drawn}, culled {culled}");
        }
    }

    /// An envelope makes a 40 pt square 120 pt wide, and Transform then widens that to 240 pt around
    /// its middle, at x 80. The effect adds 20 pt to each side of the square before it is bent.
    #[test]
    fn a_transform_effect_in_an_envelope_is_measured_on_the_bent_art() {
        let doc = Document::new(300.0, 100.0);
        let symbols = doc.symbol_boxes();
        let square = |id: u64| {
            let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look)
        };
        let widen = Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 100, "reference": 4}), visible: true };
        let woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![Arc::new(square(1)), Arc::new(square(2))] });
        let group = Node::group(NodeId(4), vec![Arc::new(square(1))]);
        for (what, mut member) in [("a path", square(1)), ("a group", group), ("an Intertwine group", woven)] {
            member.appearance.effects.push(widen.clone());
            let points = vectorcraft_doc::live::grid_points(Rect::new(20.0, 20.0, 140.0, 60.0), 1, 1);
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(member)],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            let envelope = Node::new(NodeId(5), envelope);
            let mut shadowed = envelope.clone();
            shadowed.appearance.effects.push(shadow(5.0));
            for (which, live) in [("no effect", envelope), ("a shadow", shadowed)] {
                let drawn = drawn_bounds(&symbols, &live).unwrap();
                assert!((drawn.x0 + 40.0).abs() < 0.01 && (drawn.x1 - 200.0).abs() < 0.01, "{what}, {which} on the envelope: {drawn:?}");
                let culled = cull_bounds(&symbols, &live).unwrap();
                assert!(culled.inflate(0.01, 0.01).contains_rect(drawn), "{what}, {which} on the envelope: culling, {culled:?}, holds {drawn:?}");
            }
        }
    }

    /// A zoom Radial Blur of 100 reaches as far past a square as from the middle to a corner. An
    /// envelope makes a 20 pt square 80 pt wide and high, so the blur of its content reaches 56.57 pt
    /// past that, not the 14.14 pt it reaches past the square: for a blur on a path, a fill, a group,
    /// an Intertwine group and in symbol art, and with the envelope in a blend, a repeat and another
    /// envelope.
    #[test]
    fn a_zoom_blur_in_an_envelope_is_measured_on_the_bent_art() {
        let blur = Effect { id: "blur.radial".into(), params: json!({"method": "zoom", "amount": 100}), visible: true };
        let square_at = |id: u64, at: Rect| {
            let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(at), look)
        };
        let square = |id: u64| square_at(id, Rect::new(20.0, 20.0, 40.0, 40.0));
        let blurred = |mut n: Node| {
            n.appearance.effects.push(blur.clone());
            n
        };
        let mut filled = square(1);
        filled.appearance.items = vec![fill_with(vec![blur.clone()])];
        let mut doc = Document::new(200.0, 200.0);
        // An envelope maps an instance from the 20 pt square about its origin, which this art fills.
        let art = blurred(square_at(1, Rect::new(-10.0, -10.0, 10.0, 10.0)));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Blurred".into(), dynamic: false, art: Arc::new(art) });
        let symbols = doc.symbol_boxes();
        let woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![Arc::new(square(1)), Arc::new(square(2))] });
        let reach = 40.0 * std::f64::consts::SQRT_2;
        let want = Rect::new(20.0, 20.0, 100.0, 100.0).inflate(reach, reach);
        for (what, member) in [
            ("a path", blurred(square(1))),
            ("a fill", filled),
            ("a group", blurred(Node::group(NodeId(4), vec![Arc::new(square(1))]))),
            ("an Intertwine group", blurred(woven)),
            ("symbol art", Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Blurred".into(), xf: Affine::IDENTITY })),
        ] {
            let points = vectorcraft_doc::live::grid_points(Rect::new(20.0, 20.0, 100.0, 100.0), 1, 1);
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(member)],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            let envelope = Node::new(NodeId(6), envelope);
            let [(_, outer), (_, blend), (_, repeat)] = live_holders(&envelope);
            for (holder, live) in [("no holder", &envelope), ("an envelope", &outer)] {
                let drawn = drawn_bounds(&symbols, live).unwrap();
                let same = drawn.inflate(0.01, 0.01).contains_rect(want) && want.inflate(0.01, 0.01).contains_rect(drawn);
                assert!(same, "{what}, in {holder}: {drawn:?}, not {want:?}");
                let culled = cull_bounds(&symbols, live).unwrap();
                assert!(culled.inflate(0.01, 0.01).contains_rect(want), "{what}, in {holder}: culling, {culled:?}, holds {want:?}");
            }
            for (holder, live) in [("a blend", &blend), ("a repeat", &repeat)] {
                let (drawn, culled) = reaches(&symbols, live);
                assert!((drawn - reach).abs() < 0.01, "{what}, in {holder}: {drawn}, not {reach}");
                assert!(culled >= reach - 0.01, "{what}, in {holder}, culled: {culled}, less than {reach}");
            }
            // A clip as large as the envelope hides what the blur paints past it.
            let shown = Node::path(NodeId(7), shapes::rectangle(Rect::new(20.0, 20.0, 100.0, 100.0)), Appearance::default());
            let clip = Node::new(NodeId(8), NodeKind::Group { children: vec![Arc::new(shown), Arc::new(envelope)], clip: true });
            let [_, (_, blend), (_, repeat)] = live_holders(&clip);
            for (holder, live) in [("a blend", &blend), ("a repeat", &repeat)] {
                let (drawn, _) = reaches(&symbols, live);
                assert!(drawn < reach / 2.0, "{what}, clipped in {holder}: {drawn}");
            }
        }
    }

    /// Letters above their path, a type frame's shadow, a clipping path that Offset Path grows and
    /// halftone dots without a clip paint past their object's box, and an effect of the group or
    /// object paints around them.
    #[test]
    fn art_that_paints_past_its_box_in_a_live_object_keeps_its_room() {
        let _fonts = fonts_steady();
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let square = |id: u64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art()));
        let mut on_path = plain_type(1, "I");
        let NodeKind::Text(t) = &mut on_path.kind else { panic!("type") };
        let line = [craft_geom::Point::new(20.0, 60.0), craft_geom::Point::new(120.0, 60.0)];
        t.kind = vectorcraft_doc::TextKind::OnPath {
            path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&line, false)),
            start: 0.0,
            end: None,
        };
        t.xf = Affine::IDENTITY;
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        let mut framed = on_path.clone();
        let NodeKind::Text(t) = &mut framed.kind else { panic!("type") };
        let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| craft_geom::Point::new(x, y));
        t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true)) };
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        let mut frame_look = Appearance::default_art();
        frame_look.effects.push(shadow(40.0));
        t.type_path_paint = Some(Box::new(frame_look));
        let shadowed = |id: u64, member: Node| {
            let mut group = Node::group(NodeId(id), vec![Arc::new(member)]);
            group.appearance.effects.push(shadow(5.0));
            group
        };
        let mut clip = square(3);
        Arc::make_mut(&mut clip).appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 30}), visible: true });
        let mut clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![clip, square(5)], clip: true });
        clipped.appearance.effects.push(shadow(20.0));
        let mut dots = Node::group(NodeId(6), vec![square(7)]);
        let params = json!({"clip": false, "frequency": 5});
        dots.appearance.effects.push(Effect { id: effects::addons::halftone::HALFTONE.into(), params, visible: true });
        // Capital letters at 40 pt are more than 20 pt tall. A halftone cell is 14.4 pt wide, and
        // the dots reach up to two cells.
        for (what, member, least) in [("type on a path", shadowed(2, on_path.clone()), 20.0), ("clip group", clipped, 50.0), ("halftone", dots, 28.8)]
        {
            for (holder, live) in live_holders(&member) {
                let (drawn, _) = reaches(&symbols, &live);
                assert!(drawn >= least - 1e-6, "{what} in a {holder}: {drawn}, less than {least}");
            }
        }
        // The frame's edge at 100 pt, half its 1 pt stroke, its 40 pt shadow and the group's 5 pt shadow
        // end at 145.5 pt. The reach counts from the type's box, which ends farther out than the stroke.
        let in_frame = shadowed(8, framed);
        let box_edge = with_fonts_unchanged(|| in_frame.visual_bounds_with(&symbols).unwrap()).x1;
        for (holder, live) in live_holders(&in_frame) {
            let (drawn, _) = reaches(&symbols, &live);
            let edge = box_edge + drawn;
            assert!((edge - 145.5).abs() < 1e-6, "type in a frame with a shadow in a {holder}: ends at {edge} pt, not 145.5");
        }
        // In symbol art, a live object's own shadow falls around the letters in it, and a live object
        // that Offset Path reshapes holds the letters in the art of the instances in it. The letters are
        // measured by their outlines: the type's own box also holds its path, which paints nothing.
        let letters = with_fonts_unchanged(|| effects::outline_art(Some(&doc), &on_path, None).unwrap().visual_bounds_with(&symbols).unwrap());
        assert!(letters.height() > 20.0 && letters.width() < 20.0, "a capital I: {letters:?}");
        let woven = Node::new(NodeId(94), NodeKind::Intertwine { children: vec![square(3), Arc::new(on_path.clone())] });
        let mut woven_group = Node::group(NodeId(95), vec![Arc::new(woven)]);
        woven_group.appearance.effects.push(shadow(20.0));
        let live_objects = live_holders(&on_path).map(|(holder, mut live)| {
            live.appearance.effects.push(shadow(20.0));
            (holder, live)
        });
        for (holder, live) in live_objects.into_iter().chain([("group with an Intertwine group", woven_group)]) {
            let mut doc = Document::new(200.0, 200.0);
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Live".into(), dynamic: false, art: Arc::new(live) });
            let instance = Node::new(NodeId(10), NodeKind::SymbolInstance { symbol: "Live".into(), xf: Affine::IDENTITY });
            let drawn = with_fonts_unchanged(|| painted_reach(&doc.symbol_boxes(), &instance).unwrap()).inflate(1e-6, 1e-6);
            assert!(drawn.contains_rect(letters.inflate(20.0, 20.0)), "a shadowed {holder} in symbol art: {drawn:?} around {letters:?}");
        }
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "On a path".into(), dynamic: false, art: Arc::new(on_path) });
        let symbols = doc.symbol_boxes();
        let instance = Node::new(NodeId(10), NodeKind::SymbolInstance { symbol: "On a path".into(), xf: Affine::IDENTITY });
        for (what, mut inner) in live_holders(&instance) {
            inner.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
            let drawn = with_fonts_unchanged(|| piece_bounds(&symbols, &inner, TypeArt::Live).unwrap()).inflate(1e-6, 1e-6);
            assert!(drawn.contains_rect(letters), "a reshaped {what} of an instance of type on a path: {drawn:?} around {letters:?}");
        }
    }

    /// A step between a triangle with a wide stroke, whose tip is too sharp for its miter limit, and one
    /// with a thin stroke and a blunter tip draws a longer spike than either. A blend of the two is
    /// measured with that spike and the shadow around it. The box of an envelope or a repeat leaves
    /// room for the longest spike that a step could have, so the shadows of the keys are all that
    /// draws past it, also when the wide stroke has the lower limit and no key could draw that spike.
    #[test]
    fn the_miter_spikes_of_a_blends_steps_are_measured_with_their_shadows() {
        use vectorcraft_color::{Color, Paint};
        let triangle = |id: u64, x: f64, half: f64, weight: f64, limit: f64| {
            let points = [(x - half, 150.0), (x, 50.0), (x + half, 150.0)].map(|(x, y)| craft_geom::Point::new(x, y));
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
            let mut n = Node::path(NodeId(id), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), weight));
            n.appearance.stroke_mut().unwrap().miter_limit = limit;
            n.appearance.effects.push(shadow(20.0));
            n
        };
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let top = |n: &Node| painted_reach(&symbols, n).unwrap().y0;
        // The tips are 10° and 30° wide. The room is half the larger weight times the larger miter
        // limit, which only a step can have together when they are those of different keys.
        for (limits, room, of_one_key) in [([10.0, 10.0], 100.0, true), ([2.0, 20.0], 200.0, false)] {
            let keys = [triangle(1, 50.0, 8.75, 20.0, limits[0]), triangle(2, 150.0, 26.8, 1.0, limits[1])];
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(9), ..Default::default() };
            let highest_key = keys.iter().map(top).fold(f64::INFINITY, f64::min);
            let blend = Node::new(NodeId(3), NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Box::new(spec) });
            let highest_step = effects::expand_live(Some(&doc), &blend).iter().map(top).fold(f64::INFINITY, f64::min);
            assert!(highest_step < highest_key - 30.0, "{limits:?}: a step's spike ends at {highest_step}, those of the keys at {highest_key}");
            assert!(top(&blend) <= highest_step + 1e-6, "{limits:?}: measured from {}, a step from {highest_step}", top(&blend));
            // The box of a blend whose steps can have a longer spike than either key's stroke leaves
            // room for it.
            assert!(of_one_key || top(&blend) <= 50.0 - room + 1e-6, "{limits:?}: measured from {}, with {room} of room", top(&blend));
            assert!(!of_one_key || top(&blend) >= highest_step - 1e-6, "{limits:?}: measured from {}, a step from {highest_step}", top(&blend));
            // The steps draw past the tips at y 50 and the room by less than the keys' shadows.
            let want = 20.0;
            let past = 50.0 - highest_step - room;
            assert!(past < want, "{limits:?}: the steps pass the room by {past}");
            for holder in [
                Node::new(NodeId(94), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(blend.clone())], 10.0, 10.0))),
                live_holders(&blend)[0].1.clone(),
            ] {
                let box_top = holder.visual_bounds_with(&symbols).unwrap().y0;
                assert!(box_top <= 50.0 - room + 0.5, "{limits:?}: a box from {box_top} without room for the steps of {room}");
            }
            // The same blend on a spine along the line between the keys' centers.
            let mut on_spine = blend.clone();
            let NodeKind::Blend { spec, .. } = &mut on_spine.kind else { panic!("a blend") };
            spec.orientation = vectorcraft_doc::BlendOrientation::AlignToPath;
            for (what, blend) in [("a blend", blend), ("a blend that aligns to its path", on_spine)] {
                let grid = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(blend.clone())], 10.0, 10.0));
                let [envelope, ..] = live_holders(&blend);
                for (holder, live) in [envelope, ("grid repeat", Node::new(NodeId(94), grid))] {
                    let (drawn, _) = reaches(&symbols, &live);
                    assert!((drawn - want).abs() < 0.5, "{limits:?}: {what} in a {holder} reaches {drawn} past its box, not {want}");
                    let measured = top(&live);
                    assert!(measured <= highest_step + 0.5, "{limits:?}: {what} in a {holder} is measured from {measured}, not {highest_step}");
                }
                let [(_, mut distorted), ..] = live_holders(&blend);
                let NodeKind::Envelope { options, .. } = &mut distorted.kind else { panic!("an envelope") };
                options.distort_appearance = true;
                let measured = top(&distorted);
                assert!(measured <= highest_step + 0.5, "{limits:?}: {what} with Distort Appearance is measured from {measured}, not {highest_step}");
                // The tips turned 45 degrees, in a radial repeat whose copies turn them every way, in an
                // envelope: the box holds the spikes of the copy that points up.
                let mut turned = blend.clone();
                turned.transform(Affine::rotate_about(std::f64::consts::FRAC_PI_4, craft_geom::Point::new(100.0, 300.0)), false);
                let radial = Node::new(NodeId(95), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(turned)], 8, Some(200.0))));
                // Each copy is a group that holds the turned blend.
                let copies = effects::expand_live(Some(&doc), &radial);
                let blends = copies.iter().flat_map(|c| c.children().unwrap());
                let tops: Vec<f64> = blends.flat_map(|b| effects::expand_live(Some(&doc), b)).map(|c| top(&c)).collect();
                assert!(tops.len() >= 8 * 9, "{limits:?}: 8 copies of {what} with 9 steps draw {} paths", tops.len());
                let highest = tops.into_iter().fold(f64::INFINITY, f64::min);
                let [(_, envelope), ..] = live_holders(&radial);
                let measured = top(&envelope);
                assert!(measured <= highest + 0.5, "{limits:?}: copies of {what} are measured from {measured}, a step from {highest}");
            }
        }
    }

    /// A blend of two triangles, each with a hard shadow 200 pt to the right, whose steps draw longer
    /// miter spikes than either ([`steps_pass_keys`]). The box of a repeat of it leaves 200 pt for those
    /// spikes, so they pass it with their shadows.
    fn spiked_blend() -> Node {
        use vectorcraft_color::{Color, Paint};
        let triangle = |id: u64, x: f64, half: f64, weight: f64, limit: f64| {
            let points = [(x - half, 150.0), (x, 50.0), (x + half, 150.0)].map(|(x, y)| craft_geom::Point::new(x, y));
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
            let mut n = Node::path(NodeId(id), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), weight));
            n.appearance.stroke_mut().unwrap().miter_limit = limit;
            n.appearance.effects.push(shadow(200.0));
            Arc::new(n)
        };
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(9), ..Default::default() };
        let children = vec![triangle(1, 50.0, 8.75, 20.0, 2.0), triangle(2, 150.0, 26.8, 1.0, 20.0)];
        Node::new(NodeId(3), NodeKind::Blend { children, spec: Box::new(spec) })
    }

    /// `art` in a Grid Repeat of 10 rows and 10 columns.
    fn in_grid(art: Node) -> Node {
        let mut spec = RepeatSpec::grid(vec![Arc::new(art)], 10.0, 10.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (10, 10);
        Node::new(NodeId(94), NodeKind::Repeat(spec))
    }

    /// The reach of the blend steps in `live` when measuring can make `limit` objects, and how many of
    /// them it takes.
    fn steps_within(symbols: &SymbolBoxes, live: &Node, limit: usize) -> (f64, usize) {
        MEASURED_ART_LEFT.set(Some(limit));
        let reach = blend_steps_reach(symbols, live, TypeArt::Live);
        let left = MEASURED_ART_LEFT.take().expect("the measure around this one keeps the count");
        (reach, limit - left)
    }

    /// One copy of each of three Grid Repeats inside one another is measured, not 100 copies of each,
    /// and the art in them reaches as far as in one grid.
    #[test]
    fn grid_repeats_inside_one_another_are_measured_by_one_copy_of_each() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let one = in_grid(spiked_blend());
        let (reach, made) = steps_within(&symbols, &one, MAX_MEASURED_ART);
        assert!(reach > 20.0, "the steps pass the box of the grid: {reach}");
        // A copy of the blend and its keys, and the 9 steps with the keys.
        assert!((11..100).contains(&made), "one grid makes {made} objects");
        let nested = in_grid(in_grid(one));
        let (nested_reach, nested_made) = steps_within(&symbols, &nested, MAX_MEASURED_ART);
        assert!((nested_reach - reach).abs() < 1e-6, "{nested_reach} in three grids, {reach} in one");
        assert!(nested_made < made + 100, "three grids make {nested_made} objects, one makes {made}");
    }

    /// The spikes of a copy that Flip Columns turns over point to its right, and the room of their
    /// shadows is measured past them there as it is on the left of the other copies.
    #[test]
    fn a_turned_over_copy_of_a_grid_repeat_is_measured_with_its_shadow() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        // The spikes point left. A shadow takes the room of its distance on every side.
        let grid = |flips: bool, away: f64| {
            let mut blend = spiked_blend();
            blend.transform(Affine::rotate_about(-std::f64::consts::FRAC_PI_2, craft_geom::Point::new(100.0, 100.0)), false);
            blend.children_mut().unwrap().iter_mut().for_each(|key| Arc::make_mut(key).appearance.effects = vec![shadow(away)]);
            let mut grid = in_grid(blend);
            let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { flip_cols, .. }, .. }) = &mut grid.kind else { panic!("a grid") };
            *flip_cols = flips;
            grid
        };
        let sides = |live: &Node| {
            let [left, _, right, _] = evaluated_reach(&symbols, live, TypeArt::Live).unwrap();
            (left, right)
        };
        let (left, right) = sides(&grid(false, 200.0));
        assert!(left > right + 20.0, "one way, the grid reaches {left} to the left and {right} to the right");
        let both = sides(&grid(true, 200.0));
        assert!((both.0 - left).abs() < 1e-6 && (both.1 - left).abs() < 1e-6, "both ways, it reaches {both:?}, not {left} on both sides");
        let (_, farther) = sides(&grid(true, 220.0));
        assert!((farther - both.1 - 20.0).abs() < 1e-6, "{farther} to the right with shadows 20 pt farther away, {} without", both.1);
        let (nested, _) = steps_within(&symbols, &in_grid(grid(true, 200.0)), MAX_MEASURED_ART);
        assert!((nested - left).abs() < 1e-6, "{nested} in a grid, {left} alone");
    }

    /// A grid in a copy that Flip Columns turns over starts at that copy's right side and still runs
    /// to the right, two tiles past the box of a copy of three tiles. The visual bounds hold those
    /// tiles, so the reach past them does not count them again.
    #[test]
    fn a_grid_in_a_turned_over_copy_is_measured_where_it_draws() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let row = |art: Node, columns: u32, flip: bool| {
            let mut row = in_grid(art);
            let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, flip_cols, .. }, .. }) = &mut row.kind else { panic!("a grid") };
            (*rows, *cols, *flip_cols) = (1, columns, flip);
            row
        };
        let pitch = spiked_blend().geometric_bounds_with(&symbols).unwrap().width() + 10.0;
        let measure = |flip: bool| {
            let live = in_grid(row(row(spiked_blend(), 3, false), 2, flip));
            (steps_within(&symbols, &live, MAX_MEASURED_ART).0, live.visual_bounds_with(&symbols).unwrap().width())
        };
        let ((plain, width), (flipped, flipped_width)) = (measure(false), measure(true));
        assert!(plain < pitch && flipped < pitch, "{plain}, and {flipped} with Flip Columns, tiles {pitch} apart");
        assert!(flipped_width > width + 1.5 * pitch, "{flipped_width} across with Flip Columns, {width} without");
    }

    /// A symbol holds a grid and an envelope that draws symbol art past its surface. The box of a grid
    /// that flips an instance of it leaves that art out, so the reach past the box counts it.
    #[test]
    fn a_grid_that_flips_a_grid_in_a_symbol_is_measured_with_the_envelope_beside_it() {
        use vectorcraft_color::{Color, Paint};
        let mut doc = Document::new(400.0, 400.0);
        let square = |id: u64, x: f64, y: f64| {
            let path = shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0));
            Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let instance = |id: u64, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let row = |art: Node, columns: u32, flip: bool| {
            let mut row = in_grid(art);
            let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, flip_cols, .. }, .. }) = &mut row.kind else { panic!("a grid") };
            (*rows, *cols, *flip_cols) = (1, columns, flip);
            row
        };
        // The envelope maps the 20 pt square round the origin to 0..40, and the art past that square to
        // 60..100 across and 70..110 down.
        let points = vectorcraft_doc::live::grid_points(Rect::new(0.0, 0.0, 40.0, 40.0), 1, 1);
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(instance(2, "Far"))],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let both = vec![Arc::new(row(square(3, 0.0, 0.0), 3, false)), Arc::new(Node::new(NodeId(4), envelope))];
        for (name, art) in [("Far", square(1, 20.0, 25.0)), ("Both", Node::group(NodeId(5), both))] {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let symbols = doc.symbol_boxes();
        let flipped = row(instance(6, "Both"), 2, true);
        let measured = evaluated_bounds(&symbols, &flipped, TypeArt::Live).unwrap();
        let copies = expand_to_measure(&symbols, &flipped).unwrap();
        assert_eq!(copies.len(), 2);
        for copy in &copies {
            let drawn = evaluated_bounds(&symbols, copy, TypeArt::Live).unwrap();
            assert!(drawn.y1 > 109.0, "{drawn:?} holds the art that the envelope draws");
            assert!(measured.inflate(1e-6, 1e-6).contains_rect(drawn), "{measured:?} does not hold {drawn:?}");
        }
    }

    /// With no objects left to measure with, the box of a blend that aligns to its path still holds
    /// the steps where the path places them.
    #[test]
    fn a_blend_on_a_spine_past_the_limit_keeps_room_for_its_steps() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let mut blend = spiked_blend();
        let NodeKind::Blend { children, spec } = &mut blend.kind else { panic!("a blend") };
        spec.orientation = vectorcraft_doc::BlendOrientation::AlignToPath;
        for key in children {
            Arc::make_mut(key).appearance.stroke_mut().unwrap().miter_limit = 1.0;
        }
        let drawn = placed_drawn_bounds(&symbols, &blend, TypeArt::Live).unwrap();
        MEASURED_ART_LEFT.set(Some(0));
        let estimate = placed_drawn_bounds(&symbols, &blend, TypeArt::Live);
        assert_eq!(MEASURED_ART_LEFT.take(), Some(0));
        let estimate = estimate.expect("a box past the limit");
        assert!(estimate.inflate(1e-6, 1e-6).contains_rect(drawn), "{estimate:?}, {drawn:?}");
    }

    /// With no objects left to measure with, blends of stroked type inside one another are walked once:
    /// each of their objects is measured one time, however deep they are.
    #[test]
    fn blends_of_stroked_type_inside_one_another_are_walked_once_past_the_limit() {
        const DEPTH: usize = 16;
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let text = Arc::new(stroked_type(1, "A"));
        let nested = (0..DEPTH).fold(text.clone(), |inner, _| {
            let children = vec![inner, text.clone()];
            Arc::new(Node::new(NodeId(2), NodeKind::Blend { children, spec: Default::default() }))
        });
        let before = DRAWN_TYPE_VISITS.get();
        MEASURED_ART_LEFT.set(Some(0));
        drawn_type_reach(&symbols, &nested);
        assert_eq!(MEASURED_ART_LEFT.take(), Some(0));
        // Each blend and its second key, and the innermost type.
        assert_eq!(DRAWN_TYPE_VISITS.get() - before, 2 * DEPTH + 1);
    }

    /// With no objects left to measure with, a blend keeps room for steps that take the weight of one
    /// key's character stroke and the miter limit of the other's, and draw longer spikes than either.
    #[test]
    fn a_blend_of_stroked_type_past_the_limit_keeps_room_for_the_spikes_of_its_steps() {
        use vectorcraft_color::{Color, Paint};
        // The first use of the wedge adds its font.
        let _adding = crate::tests_fontchange::adding_fonts();
        let doc = Document::new(400.0, 200.0);
        let symbols = doc.symbol_boxes();
        let key = |id: u64, x: f64, stroke_width: f64, stroke_miter_limit: f64| {
            let style = vectorcraft_doc::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width, stroke_miter_limit, ..Default::default() };
            let t = vectorcraft_text::test_fonts::wedge_type(craft_geom::Point::new(x, 90.0), style).unwrap();
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        // The heavy stroke bevels the tip of its wedge, and the light one draws a spike 3.5 pt long.
        let children = vec![key(1, 40.0, 20.0, 2.0), key(2, 160.0, 1.0, 20.0)];
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(9), ..Default::default() };
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: children.clone(), spec: Box::new(spec) });
        let keys = children.iter().map(|c| drawn_type_reach(&symbols, c)).fold(0.0, f64::max);
        let steps = drawn_type_reach(&symbols, &blend);
        assert!(steps > keys + 5.0, "the steps reach {steps}, the keys {keys}");
        MEASURED_ART_LEFT.set(Some(0));
        let estimate = drawn_type_reach(&symbols, &blend);
        assert_eq!(MEASURED_ART_LEFT.take(), Some(0));
        assert!(estimate >= steps, "{estimate} without the steps, {steps} with them");
    }

    /// The steps of a blend between instances of two symbols show the stroked type of one at a size
    /// between the keys, larger than its key, so their spikes count, past the limit too.
    #[test]
    fn a_blend_of_symbol_instances_keeps_room_for_the_spikes_of_the_steps_that_grow() {
        use vectorcraft_color::{Color, Paint};
        // The first use of the wedge adds its font.
        let _adding = crate::tests_fontchange::adding_fonts();
        let mut doc = Document::new(400.0, 400.0);
        let style =
            vectorcraft_doc::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
        let wedge = vectorcraft_text::test_fonts::wedge_type(craft_geom::Point::new(0.0, 0.0), style).unwrap();
        let wedge = Node::new(NodeId(1), NodeKind::Text(Box::new(wedge)));
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
        let square = Node::path(NodeId(2), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        for (name, art) in [("Wedge", wedge), ("Square", square)] {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let symbols = doc.symbol_boxes();
        let key = |id: u64, symbol: &str, scale: f64| {
            Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::scale(scale) }))
        };
        let children = vec![key(3, "Wedge", 1.0), key(4, "Square", 3.0)];
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(9), ..Default::default() };
        let blend = Node::new(NodeId(5), NodeKind::Blend { children: children.clone(), spec: Box::new(spec) });
        let keys = children.iter().map(|c| drawn_type_reach(&symbols, c)).fold(0.0, f64::max);
        let steps = drawn_type_reach(&symbols, &blend);
        assert!(keys > 20.0 && steps > 1.7 * keys, "the steps reach {steps}, the keys {keys}");
        MEASURED_ART_LEFT.set(Some(0));
        let estimate = drawn_type_reach(&symbols, &blend);
        assert_eq!(MEASURED_ART_LEFT.take(), Some(0));
        assert!(estimate >= steps, "{estimate} without the steps, {steps} with them");
    }

    /// The drawn spikes of type in the enlarged copies of a symbol instance count as far as the 9-slice
    /// guides of the symbol stretch them there, which is more than the copies are enlarged.
    #[test]
    fn a_repeater_keeps_room_for_the_spikes_that_guides_stretch_in_its_copies() {
        use vectorcraft_color::{Color, Paint};
        // The first use of the wedge adds its font.
        let _adding = crate::tests_fontchange::adding_fonts();
        let mut doc = Document::new(400.0, 400.0);
        let style =
            vectorcraft_doc::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
        let wedge = vectorcraft_text::test_fonts::wedge_type(craft_geom::Point::new(40.0, 100.0), style).unwrap();
        let wedge = Node::new(NodeId(1), NodeKind::Text(Box::new(wedge)));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(wedge) });
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
        let boundary = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(instance)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.clipped, grid.content) = (false, 300.0);
        let repeat = Node::new(NodeId(4), NodeKind::Repeat(spec));
        let plain = drawn_type_reach(&doc.symbol_boxes(), &repeat);
        doc.set_symbol_nine_slice("Wedge", Some(Default::default()));
        let symbols = doc.symbol_boxes();
        let stretch = symbols.placed_stretch("Wedge", Affine::scale(3.0));
        assert!(plain > 0.0 && stretch > 3.5, "setup: {plain} {stretch}");
        let guided = drawn_type_reach(&symbols, &repeat);
        assert!((guided - plain * stretch / 3.0).abs() < 1e-6 * guided, "{guided} is {stretch} / 3 times {plain}");
    }

    /// The reach kept for a symbol's art does not depend on what the measure around the first
    /// instance has left.
    #[test]
    fn a_kept_reach_of_symbol_art_is_measured_with_a_count_of_its_own() {
        let left = || MEASURED_ART_LEFT.get();
        sharing_measured_art(|| {
            MEASURED_ART_LEFT.set(Some(1));
            measuring_kept_art(|| {
                assert_eq!(left(), None);
                sharing_measured_art(|| assert_eq!(left(), Some(MAX_MEASURED_ART)));
            });
            assert_eq!(left(), Some(1));
        });
        assert_eq!(left(), None);
    }

    /// The copies of Radial Repeats inside one another multiply, and all of them take from one count
    /// of objects.
    #[test]
    fn live_objects_inside_one_another_share_one_count_of_measured_objects() {
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let radial = |art: Node| Node::new(NodeId(95), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(art)], 8, Some(200.0))));
        let nested = in_grid(radial(radial(spiked_blend())));
        let (_, made) = steps_within(&symbols, &nested, MAX_MEASURED_ART);
        assert!(made > 8 * 8 * 9, "64 blends of 9 steps make {made} objects");
        let (_, taken) = steps_within(&symbols, &nested, made / 2);
        assert_eq!(taken, made / 2, "the measure stops at the limit");

        // Enough for all of it gives the same reach. Without the steps, the reach leaves room for
        // the longest spikes they could have, with the shadows around them.
        let grid = in_grid(spiked_blend());
        let (whole, made) = steps_within(&symbols, &grid, MAX_MEASURED_ART);
        assert_eq!(steps_within(&symbols, &grid, made), (whole, made));
        let (estimate, taken) = steps_within(&symbols, &grid, made - 1);
        assert_eq!(taken, made - 1, "the blend does not fit");
        assert!(estimate >= whole, "{estimate} without the steps, {whole} with them");

        // A measure with none around it ends its count.
        assert_eq!(blend_steps_reach(&symbols, &grid, TypeArt::Live), whole);
        assert!(MEASURED_ART_LEFT.get().is_none());
    }

    /// The copies measured for the clips that Outline view draws whole take from one count, through the
    /// repeats inside one another in flipped grids. Past it, the box still holds all that is drawn.
    #[test]
    fn whole_clips_in_flipped_grids_share_one_count_of_measured_objects() {
        let doc = Document::new(600.0, 200.0);
        let symbols = doc.symbol_boxes();
        let flipped = |art: Node| {
            let mut grid = in_grid(art);
            let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, flip_cols, .. }, .. }) = &mut grid.kind else { panic!("a grid") };
            (*rows, *cols, *flip_cols) = (2, 2, true);
            grid
        };
        let radial = RepeatSpec::radial(vec![Arc::new(outlined_layer_with_far_square())], 8, Some(200.0));
        let nested = flipped(flipped(Node::new(NodeId(95), NodeKind::Repeat(radial))));
        let _outline = crate::placed_document::LayerMode { options: true, outline: true, images: false }.enter();
        let within = |limit: usize| {
            MEASURED_ART_LEFT.set(Some(limit));
            let whole = whole_clip_bounds(&symbols, &nested, &|c| cull_bounds(&symbols, c)).expect("the clip draws whole");
            let left = MEASURED_ART_LEFT.take().expect("the measure around this one keeps the count");
            (whole, limit - left)
        };
        let (whole, made) = within(MAX_MEASURED_ART);
        assert!(made > 4 * 4 * 8, "16 radial repeats of 8 copies make {made} objects");
        assert_eq!(within(made + 1), (whole, made), "a count with room for all of it gives the same box");
        for limit in [made / 2, 1, 0] {
            let (estimate, taken) = within(limit);
            assert_eq!(taken, limit, "the measure stops at the limit");
            assert!(estimate.contains_rect(whole), "{estimate:?} with room for {limit} objects, {whole:?} with all of them");
        }

        // Culling, with no measure around it, shares one count as well and ends it.
        assert!(cull_bounds(&symbols, &nested).unwrap().contains_rect(whole));
        assert!(MEASURED_ART_LEFT.get().is_none());
    }

    /// An instance draws the art of its symbol when that art itself is hidden, letters past the box of
    /// type on a path included.
    #[test]
    fn letters_in_hidden_symbol_art_are_measured_for_an_instance_in_other_symbol_art() {
        let _fonts = fonts_steady();
        let mut hidden = stroked_type(1, "I");
        let NodeKind::Text(t) = &mut hidden.kind else { panic!("type") };
        let line = [craft_geom::Point::new(20.0, 60.0), craft_geom::Point::new(120.0, 60.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&line, false));
        t.kind = vectorcraft_doc::TextKind::OnPath { path, start: 0.0, end: None };
        t.xf = Affine::IDENTITY;
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        let reach = |visible: bool| {
            let mut doc = Document::new(200.0, 200.0);
            let mut art = hidden.clone();
            art.visible = visible;
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: false, art: Arc::new(art) });
            let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
            let symbols = doc.symbol_boxes();
            with_fonts_unchanged(|| placed_type_reach_in(&symbols, &instance, false))
        };
        assert!(reach(true) > 20.0, "capital letters at 40 pt are more than 20 pt tall: {}", reach(true));
        assert_eq!(reach(false), reach(true));
    }

    /// The box of type on a path holds the 40 pt stroke of its path, 20 pt to either side. An instance
    /// that paints the 20 pt stroke of the letters takes them 10 pt farther past that box, also when
    /// the symbol's art itself is hidden.
    #[test]
    fn letters_that_an_instance_strokes_in_hidden_symbol_art_are_measured() {
        use vectorcraft_color::{Color, Paint};
        let _fonts = fonts_steady();
        let mut letter = stroked_type(1, "I");
        let NodeKind::Text(t) = &mut letter.kind else { panic!("type") };
        for run in &mut t.runs {
            run.style.stroke = Paint::None;
            run.style.stroke_width = 20.0;
        }
        let line = [craft_geom::Point::new(20.0, 60.0), craft_geom::Point::new(220.0, 60.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&line, false));
        t.kind = vectorcraft_doc::TextKind::OnPath { path, start: 0.0, end: None };
        t.xf = Affine::IDENTITY;
        let mut path_look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0);
        path_look.stroke_mut().unwrap().join = vectorcraft_doc::LineJoin::Round;
        t.type_path_paint = Some(Box::new(path_look));
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        let reach = |visible: bool, stroked: bool| {
            let mut doc = Document::new(300.0, 200.0);
            let mut art = letter.clone();
            art.visible = visible;
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: true, art: Arc::new(art) });
            let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
            if stroked {
                let stroke = vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() };
                instance.extras_mut().symbol_overrides.push(stroke);
            }
            with_fonts_unchanged(|| placed_type_reach_in(&doc.symbol_boxes(), &instance, false))
        };
        let (plain, stroked) = (reach(true, false), reach(true, true));
        assert!(stroked > plain + 5.0, "the letters reach {stroked} with their stroke, {plain} without it");
        assert_eq!(reach(false, true), stroked);
    }

    /// An outward contour gradient of 30 pt on a fill that Offset Path grows by 10 pt paints 40 pt past
    /// the path.
    #[test]
    fn a_contour_gradient_on_a_reshaped_fill_is_measured_past_the_reshaped_path() {
        use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        gradient.contour = Some(ContourGradient { distance: 30.0, direction: ContourDirection::Outward, ..Default::default() });
        let square = Rect::new(60.0, 60.0, 100.0, 100.0);
        let look = Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::None, 0.0);
        let mut n = Node::path(NodeId(1), shapes::rectangle(square), look);
        n.appearance.fill_mut().unwrap().effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true });
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        let drawn = painted_reach(&symbols, &n).unwrap();
        assert!(near(drawn, square.inflate(40.0, 40.0)), "{drawn:?}");
        let unspiked = unspiked_bounds(&symbols, &n).unwrap();
        assert!(near(unspiked, square.inflate(40.0, 40.0)), "{unspiked:?}");
        // A 20 pt shadow of the fill falls around the contour.
        n.appearance.fill_mut().unwrap().effects.push(shadow(20.0));
        let shadowed = painted_reach(&symbols, &n).unwrap();
        assert!(near(shadowed, square.inflate(60.0, 60.0)), "with a shadow: {shadowed:?}");
    }

    #[test]
    fn type_with_a_raster_effect_is_drawn_within_its_outlines_and_box() {
        let _fonts = fonts_steady();
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        for text in ["I", "V", "M"] {
            let mut n = stroked_type(1, text);
            n.appearance.effects.push(shadow(20.0));
            let (outlines, drawn, room) = with_fonts_unchanged(|| {
                let outlines = effects::outline_text(&n).unwrap().visual_bounds_with(&symbols).unwrap();
                (outlines, drawn_bounds(&symbols, &n).unwrap(), own_box(&symbols, &n).unwrap())
            });
            assert_eq!(drawn, n.visual_bounds_with(&symbols).unwrap().union(outlines), "{text}: the letters with their strokes");
            assert!(room.contains_rect(drawn) && room.width() > drawn.width() + 20.0, "{text}: culling leaves {room:?} around {drawn:?}");
        }
    }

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
        assert_eq!(live_content_reach(&symbols, &live, true, TypeArt::Live), 0.0);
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

    /// A Transform effect on a repeat or an Intertwine group that doubles its 20 pt square, to x -10
    /// to 30, doubles the 25 pt offset of the square's shadow too: the shadow ends at x 80, and at x
    /// 55 where the square's own size places it.
    #[test]
    fn a_live_objects_box_holds_the_shadows_that_its_transform_effect_scales() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        square.appearance.items.retain(AppearanceItem::is_fill);
        square.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 25, "y": 0, "blur": 0})));
        let square = Arc::new(square);
        let mut grid = RepeatSpec::grid(vec![square.clone()], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        let doc = Document::new(200.0, 200.0);
        let symbols = doc.symbol_boxes();
        for (what, kind) in [("a repeat", NodeKind::Repeat(grid)), ("an Intertwine group", NodeKind::Intertwine { children: vec![square] })] {
            let mut live = Node::new(NodeId(2), kind);
            live.appearance.effects.push(effect("distort.transform", json!({"scaleH": 200, "scaleV": 200})));
            for (box_of, b) in [("culled", cull_bounds(&symbols, &live)), ("drawn", drawn_bounds(&symbols, &live))] {
                let b = b.unwrap();
                assert!(b.x1 > 79.9, "{what}, {box_of}: {b:?}");
            }
        }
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
                for culls in [true, false] {
                    let reach = art_type_reach(&symbols, &instance, culls, true, baked);
                    assert_eq!(reach > 199.0, baked, "baked {baked}, culls {culls}, measured in the order {order:?}: {reach}");
                }
            }
        }
    }

    /// A symbol's layer whose Preview is off draws in outline, without the effects of a group in it or
    /// its own, in an envelope that does not bake them. A template layer keeps them in Outline view.
    #[test]
    fn effects_that_an_outlined_layer_leaves_out_are_not_measured_in_an_envelope() {
        let widen = Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 100, "reference": 4}), visible: true };
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look));
        let layer = |is_template: bool, member: Node| {
            let mut layer = Node::layer(NodeId(3), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, template, children, .. } = &mut layer.kind else { panic!("a layer") };
            (*preview, *template, *children) = (is_template, is_template, vec![Arc::new(member)]);
            layer
        };
        let group = |effects: Vec<Effect>| {
            let mut group = Node::group(NodeId(2), vec![square.clone()]);
            group.appearance.effects = effects;
            group
        };
        // Each effect draws 20 pt past the square's right edge.
        for effect in [shadow(20.0), widen] {
            let mut own = layer(false, group(vec![]));
            own.appearance.effects.push(effect.clone());
            let inside = layer(false, group(vec![effect.clone()]));
            let kept = layer(true, group(vec![effect.clone()]));
            for (what, art, want) in [("a group in the layer", inside, 0.0), ("the layer", own, 0.0), ("a group in a template layer", kept, 20.0)] {
                let mut doc = Document::new(200.0, 200.0);
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
                let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
                let [(_, envelope), ..] = live_holders(&instance);
                for outline in [false, true] {
                    let _mode = crate::placed_document::LayerMode { options: true, outline, images: false }.enter();
                    let symbols = doc.symbol_boxes();
                    let what = format!("{} on {what}, outline {outline}", effect.id);
                    let reach = art_type_reach(&symbols, &instance, false, true, false);
                    assert!((reach - want).abs() < 0.01, "{what}: the art is measured {reach}, not {want}");
                    let reach = past_box(drawn_bounds(&symbols, &envelope), envelope.visual_bounds_with(&symbols));
                    assert!((reach - want).abs() < 0.01, "{what}: the envelope is measured {reach}, not {want}");
                    let baked = art_type_reach(&symbols, &instance, false, true, true);
                    assert!((baked - 20.0).abs() < 0.01, "{what}: baked, the art is measured {baked}, not 20");
                }
            }
        }
    }

    /// Outline view draws the members under a clipping path without the clip, so the shadow of a group
    /// in a template layer there counts, 20 pt past the group. In Preview the clip hides it.
    #[test]
    fn a_clip_hides_the_effects_under_it_in_preview_and_not_in_outline_view() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look.clone()));
        let mut group = Node::group(NodeId(2), vec![square(1)]);
        group.appearance.effects.push(shadow(20.0));
        let mut layer = Node::layer(NodeId(3), "Template", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { template, children, .. } = &mut layer.kind else { panic!("a layer") };
        (*template, *children) = (true, vec![Arc::new(group)]);
        let clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![square(5), Arc::new(layer)], clip: true });
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(clipped) });
        let instance = Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        for (outline, want) in [(false, 0.0), (true, 20.0)] {
            let _mode = crate::placed_document::LayerMode { options: true, outline, images: false }.enter();
            let reach = art_type_reach(&doc.symbol_boxes(), &instance, false, true, false);
            assert!((reach - want).abs() < 0.01, "outline {outline}: measured {reach}, not {want}");
        }
    }

    /// A path with a 20 pt shadow in a layer in a live object counts it where the layer draws it: not
    /// in a layer whose Preview is off, and in a template layer in such a layer also under a clipping
    /// path, as outline draws the members of a clip whole. A template layer that clips hides it.
    #[test]
    fn the_shadow_of_a_path_in_a_live_object_counts_where_its_layer_draws_it() {
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look.clone());
        let mut shadowed = square(1);
        shadowed.appearance.effects.push(shadow(20.0));
        let layer = |id: u64, is_template: bool, clips: bool, members: Vec<Node>| {
            let mut layer = Node::layer(NodeId(id), "Layer", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, template, clip, children, .. } = &mut layer.kind else { panic!("a layer") };
            (*preview, *template, *clip) = (is_template, is_template, clips);
            *children = members.into_iter().map(Arc::new).collect();
            layer
        };
        let outlined = layer(2, false, false, vec![shadowed.clone()]);
        let kept = layer(4, false, true, vec![square(3), layer(2, true, false, vec![shadowed.clone()])]);
        let hidden = layer(2, true, true, vec![square(3), shadowed]);
        let doc = Document::new(200.0, 200.0);
        for (what, art, want) in [("outlined", outlined, 0.0), ("template under a clip", kept, 20.0), ("clipping template", hidden, 0.0)] {
            let [(_, envelope), ..] = live_holders(&art);
            for outline in [false, true] {
                let _mode = crate::placed_document::LayerMode { options: true, outline, images: false }.enter();
                let reach = live_content_reach(&doc.symbol_boxes(), &envelope, false, TypeArt::Live);
                assert!((reach - want).abs() < 0.01, "{what}, outline {outline}: measured {reach}, not {want}");
            }
        }
    }

    /// A layer with a geometry effect of its own that draws in Preview evaluates the layer in it with
    /// that layer's effects, also when the inner layer's Preview is off. The inner effect draws 20 pt
    /// past the square on each side, and the outer one moves that 5 pt to the right.
    #[test]
    fn a_geometry_effect_around_an_outlined_layer_keeps_the_effects_in_it() {
        let transform = |params| Effect { id: "distort.transform".into(), params, visible: true };
        let look = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        let mut group = Node::group(NodeId(2), vec![Arc::new(square)]);
        group.appearance.effects.push(transform(json!({"scaleH": 200, "scaleV": 100, "reference": 4})));
        let layer = |id: u64, shows: bool, member: Node| {
            let mut layer = Node::layer(NodeId(id), "Layer", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, children, .. } = &mut layer.kind else { panic!("a layer") };
            (*preview, *children) = (shows, vec![Arc::new(member)]);
            layer
        };
        let mut outer = layer(4, true, layer(3, false, group));
        outer.appearance.effects.push(transform(json!({"moveH": 5})));
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(outer) });
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        let _mode = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        let reach = art_type_reach(&doc.symbol_boxes(), &instance, false, true, false);
        assert!(reach > 19.99, "the widened square, moved, reaches 25, measured {reach}");
    }

    /// The box of an instance holds a 20 pt stroke that an override paints on the square beside an
    /// Intertwine group, so the reach past that box is the 200 points that the group's effect moves it,
    /// with and without the override.
    #[test]
    fn an_overridden_stroke_does_not_add_to_the_reach_of_an_intertwine_group_in_symbol_art() {
        use vectorcraft_color::{Color, Paint};
        let unpainted = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 20.0);
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), unpainted));
        let mut woven = Node::new(NodeId(2), NodeKind::Intertwine { children: vec![square.clone(), square.clone()] });
        woven.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
        let art = Node::group(NodeId(4), vec![Arc::new(woven), square]);
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Woven".into(), art: Arc::new(art) });
        let plain = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY });
        let mut stroked = plain.clone();
        stroked.extras_mut().symbol_overrides =
            vec![SymbolOverride { path: vec![1], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let symbols = doc.symbol_boxes();
        for (what, instance) in [("no override", &plain), ("a painted stroke", &stroked)] {
            for culls in [true, false] {
                let measured = art_type_reach(&symbols, instance, culls, true, false);
                assert!((measured - 200.0).abs() < 1e-6, "{what}, culls {culls}: {measured}, not 200");
            }
        }
    }

    /// A shadow in symbol art reaches no farther past the box of an instance that gives the art a 40 pt
    /// stroke, which its box holds, than past one that does not. The box grown by the reach holds what
    /// the art paints.
    #[test]
    fn a_shadow_in_symbol_art_does_not_count_a_stroke_that_the_instance_adds() {
        use vectorcraft_color::{Color, Paint};
        let mut art = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 40.0),
        );
        art.appearance.effects.push(shadow(10.0));
        let art = Arc::new(art);
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Shadowed".into(), art: art.clone() });
        let plain = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Shadowed".into(), xf: Affine::IDENTITY });
        let mut stroked = plain.clone();
        stroked.extras_mut().symbol_overrides = vec![SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let symbols = doc.symbol_boxes();
        let [own, with_stroke] = [&plain, &stroked].map(|n| art_effects_reach(&symbols, n, false));
        assert!(own > 9.99 && with_stroke < own + 1e-6, "{with_stroke} with the stroke, {own} without");
        let painted = unspiked_bounds(&symbols, &dynamic_art(&art, &stroked)).unwrap();
        let room = stroked.visual_bounds_with(&symbols).unwrap().inflate(with_stroke + 1e-6, with_stroke + 1e-6);
        assert!(room.contains_rect(painted), "{room:?} holds {painted:?}");
    }

    /// In Preview, a layer whose Preview is off draws without its own effects. An envelope with
    /// Distort Appearance bakes them, so it measures the layer with them, also when it is in a group
    /// that has effects of its own.
    #[test]
    fn a_layer_with_effects_and_preview_off_is_measured_with_them_in_a_baked_envelope() {
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        let mut layer = Node::layer(NodeId(2), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { preview, children, .. } = &mut layer.kind else { panic!("a layer") };
        (*preview, *children) = (false, vec![square]);
        layer.appearance.effects.push(shadow(200.0));
        let mut group = Node::group(NodeId(3), vec![Arc::new(layer.clone())]);
        group.appearance.effects.push(shadow(1.0));
        let doc = Document::new(200.0, 200.0);
        let _mode = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
        for (what, member) in [("the layer", &layer), ("a group around it", &group)] {
            for (baking, baked) in [(Baking::Apart, false), (Baking::Within, true)] {
                let reach = member_reach(&doc.symbol_boxes(), member, true, TypeArt::Bent, baking);
                assert_eq!(reach > 199.0, baked, "{what}, baked {baked}: {reach}");
            }
        }
    }

    /// In an envelope without Distort Appearance that holds one with it, a layer whose Preview is off
    /// is measured with the effects in it only when it is in the inner envelope or around it, and not
    /// beside it. The same goes in Outline view for the effects in the art of a symbol instance. In
    /// symbol art the same layers count by the envelope in that art, not by the one beside the
    /// instance. The effect moves a square 200 pt.
    #[test]
    fn an_envelope_that_bakes_effects_keeps_none_of_those_beside_it() {
        let envelope = |id: u64, distort_appearance: bool, members: Vec<Node>| {
            let [(_, mut envelope), ..] = live_holders(&members[0]);
            envelope.id = NodeId(id);
            let NodeKind::Envelope { content, options, .. } = &mut envelope.kind else { panic!("an envelope") };
            *content = members.into_iter().map(Arc::new).collect();
            options.distort_appearance = distort_appearance;
            envelope
        };
        let layer = |member: Node| {
            let mut layer = Node::layer(NodeId(3), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, children, .. } = &mut layer.kind else { panic!("a layer") };
            (*preview, *children) = (false, vec![Arc::new(member)]);
            layer
        };
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut moved = Node::group(NodeId(2), vec![Arc::new(square(1))]);
        moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true });
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(moved.clone()) });
        let baked = layer(envelope(8, true, vec![moved.clone()]));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Baked".into(), art: Arc::new(baked.clone()) });
        let outlined = layer(moved);
        let beside = Node::group(NodeId(9), vec![Arc::new(envelope(5, true, vec![square(6)])), Arc::new(outlined.clone())]);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Beside".into(), art: Arc::new(beside) });
        let instance_of = |symbol: &str| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let instance = instance_of("Moved");
        let cases = [
            ("a layer beside the envelope", false, vec![envelope(5, true, vec![square(6)]), outlined.clone()], false),
            ("a layer in the envelope", false, vec![envelope(5, true, vec![square(6), outlined])], true),
            ("a layer around the envelope", false, vec![baked], true),
            ("a layer around an envelope in symbol art", false, vec![envelope(5, true, vec![square(6)]), instance_of("Baked")], true),
            ("a layer beside an envelope in symbol art", false, vec![envelope(5, true, vec![square(6)]), instance_of("Beside")], false),
            ("an envelope in symbol art in Outline view", true, vec![square(6), instance_of("Baked")], true),
            ("a layer beside one there in Outline view", true, vec![square(6), instance_of("Beside")], false),
            ("an instance beside the envelope", true, vec![envelope(5, true, vec![square(6)]), instance.clone()], false),
            ("an instance in the envelope", true, vec![envelope(5, true, vec![square(6), instance])], true),
        ];
        for (what, outline, members, kept) in cases {
            let outer = envelope(7, false, members);
            let _mode = crate::placed_document::LayerMode { options: true, outline, images: false }.enter();
            for culls in [false, true] {
                let reach = live_content_reach(&doc.symbol_boxes(), &outer, culls, TypeArt::Live);
                assert_eq!(reach > 199.0, kept, "{what}, culls {culls}: {reach}");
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
                for culls in [true, false] {
                    let reach = live_content_reach(&doc.symbol_boxes(), &outer, culls, TypeArt::Live);
                    assert_eq!(reach > 199.0, inside, "{what}, in the baked envelope {inside}, culls {culls}: {reach}");
                }
            }
            let mut around = Node::layer(NodeId(6), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
            let NodeKind::Layer { preview, children, .. } = &mut around.kind else { panic!("a layer") };
            (*preview, *children) = (false, vec![envelope(4, true, vec![member])]);
            let outer = envelope(5, false, vec![Arc::new(around)]);
            for culls in [true, false] {
                let reach = live_content_reach(&doc.symbol_boxes(), &outer, culls, TypeArt::Live);
                assert!(reach > 199.0, "{what}, in a baked envelope in a layer with Preview off, culls {culls}: {reach}");
            }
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
            let how = Bend { bent: true, baked: false, culls: true };
            let (shown, past) = with_bent_intertwines_within(&symbols, &group, how, limit);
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
        for culls in [true, false] {
            let measured = art_type_reach(&doc.symbol_boxes(), &placed, culls, true, false);
            assert!((479.999..500.0).contains(&measured), "culls {culls}, {measured}: the effect reaches 480, and 320 without the guides");
            let full = doc.symbol_boxes();
            for i in 0..4096 {
                full.part_reach("other", "Holder", ArtChange::scaled(1.0), [1.0, 0.0, 0.0, 1.0 + f64::from(i)], &|_, _| 0.0);
            }
            let estimated = art_type_reach(&full, &placed, culls, true, false);
            assert!(estimated >= measured, "culls {culls}: {estimated} past the limit, {measured} measured");
        }
    }

    /// Two instances with overrides in the art of each of 16 symbols, one inside the other, draw the
    /// innermost art 2^16 times, and 2^17 measures would run without a limit. The reaches of art that
    /// holds instances are measured at most 16,384 times with overrides and 4,096 times without, and
    /// each of those measures the innermost art at most twice. A few more measures for each symbol make
    /// the boxes and estimates. The shadow in that art still counts past the limits.
    #[test]
    fn nested_instances_with_overrides_measure_their_reach_within_the_limit() {
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut art = Node::group(NodeId(2), vec![Arc::new(square)]);
        art.appearance.effects.push(shadow(20.0));
        let mut doc = Document::new(200.0, 200.0);
        let instance = |id: u64, level: usize, scale: f64| {
            let xf = Affine::scale_non_uniform(scale, 1.0);
            let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: format!("Level {level}"), xf });
            n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() });
            n
        };
        for level in 0..=16 {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: format!("Level {level}"), art: Arc::new(art) });
            let id = 10 * (level as u64 + 1);
            art = Node::group(NodeId(id), vec![Arc::new(instance(id + 1, level, 1.1)), Arc::new(instance(id + 2, level, 1.2))]);
        }
        let symbols = doc.symbol_boxes();
        let reach = art_type_reach(&symbols, &instance(1000, 16, 1.1), true, true, false);
        assert!(reach >= 19.999, "{reach}: the shadow reaches 20");
        assert!(symbols.art_measured() < 70_000, "{} measures", symbols.art_measured());
    }

    /// Past the limit on measures of nested instances with overrides, the reach of such an instance
    /// still counts the paints that its overrides change, apart for each set of them: a fill with a
    /// 20 pt shadow that an override shows, alone and with another that takes away the 8 pt stroke
    /// around the shadow's side, and the same art with that fill still unpainted.
    #[test]
    fn overrides_past_the_limit_count_the_effects_that_they_show() {
        use vectorcraft_color::{Color, Paint};
        let black = || Paint::solid(Color::BLACK);
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(black(), Paint::None, 0.0));
        let mut hidden_fill = shadowed_fill();
        *hidden_fill.paint_mut() = Paint::None;
        let mut group = Node::group(NodeId(2), vec![Arc::new(square(1))]);
        group.appearance.items.push(hidden_fill);
        let instance = |id, symbol: &str, change: vectorcraft_doc::SymbolOverride| {
            let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            n.extras_mut().symbol_overrides.push(change);
            n
        };
        let faded = || vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() };
        let shown = |stroke| vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(black()), stroke, ..Default::default() };
        let mut stroked = group.clone();
        stroked.appearance.items.push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black(), 8.0)));
        let mut doc = Document::new(200.0, 200.0);
        let symbol = |name: &str, members: Vec<Node>| vectorcraft_doc::Symbol {
            dynamic: true,
            name: name.into(),
            art: Arc::new(Node::group(NodeId(10), members.into_iter().map(Arc::new).collect())),
        };
        doc.symbols.push(symbol("Leaf", vec![square(3)]));
        doc.symbols.push(symbol("Plain", vec![group, instance(4, "Leaf", faded())]));
        doc.symbols.push(symbol("Stroked", vec![stroked, instance(4, "Leaf", faded())]));
        doc.symbols.push(symbol("Fill shown", vec![instance(5, "Plain", shown(None))]));
        doc.symbols.push(symbol("Fill unpainted", vec![instance(6, "Plain", faded())]));
        doc.symbols.push(symbol("Fill for stroke", vec![instance(7, "Stroked", shown(Some(Paint::None)))]));
        let full = doc.symbol_boxes();
        let mut refused = false;
        full.measure_unkept_reach("Fill shown", |_| {
            refused = (0..20_000).any(|_| full.measure_unkept_reach("Plain", |_| 0.0).is_none());
            0.0
        });
        assert!(refused, "the boxes measure no more nested instances with overrides");
        for culls in [true, false] {
            for (name, want) in [("Fill shown", 20.0), ("Fill unpainted", 0.0), ("Fill for stroke", 20.0)] {
                let outer = instance(8, name, faded());
                let measured = art_type_reach(&doc.symbol_boxes(), &outer, culls, true, false);
                assert!((measured - want).abs() < 0.01, "{name}, culls {culls}: measured {measured}, not {want}");
                let past_limit = art_type_reach(&full, &outer, culls, true, false);
                assert!((past_limit - measured).abs() < 0.01, "{name}, culls {culls}: {past_limit} past the limit, {measured} measured");
            }
        }
    }

    /// An instance inside a symbol scales the strokes in its art. The group in that art has a stroke
    /// and a fill whose shadow reaches 20 pt right of its square. A 64 pt stroke covers the shadow,
    /// and at an eighth of its weight it leaves 16 pt of it. An 8 pt stroke at twice its weight
    /// leaves 12 pt. The reach is the same with overrides on the instance, also past the limit on
    /// measures of nested instances with overrides.
    #[test]
    fn a_reach_counts_the_strokes_in_the_art_as_the_instance_scales_them() {
        use vectorcraft_color::{Color, Paint};
        let black = || Paint::solid(Color::BLACK);
        let square = |d: &mut Document| {
            let shape = shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
            Node::path(d.alloc_id(), shape, Appearance::basic(black(), Paint::None, 0.0))
        };
        let instance =
            |d: &mut Document, symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let add_symbol = |d: &mut Document, name: &str, members: Vec<Node>| {
            let art = Arc::new(Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect()));
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: name.into(), art });
        };
        let faded = |mut n: Node| {
            n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() });
            n
        };
        for (weight, scale, want) in [(64.0, 0.125, 16.0), (8.0, 2.0, 12.0)] {
            let mut doc = Document::new(200.0, 200.0);
            let leaf = square(&mut doc);
            add_symbol(&mut doc, "Leaf", vec![leaf]);
            let member = Arc::new(square(&mut doc));
            let mut group = Node::group(doc.alloc_id(), vec![member]);
            let stroke = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black(), weight));
            group.appearance.items.extend([shadowed_fill(), stroke]);
            let leaf = instance(&mut doc, "Leaf");
            add_symbol(&mut doc, "Stroked", vec![group, leaf]);
            let mut scaled = instance(&mut doc, "Stroked");
            scaled.scale_art_strokes(scale);
            add_symbol(&mut doc, "Scaled", vec![scaled.clone()]);
            add_symbol(&mut doc, "Scaled and changed", vec![faded(scaled)]);
            let outers = ["Scaled", "Scaled and changed"].map(|name| (name, faded(instance(&mut doc, name))));
            let full = doc.symbol_boxes();
            let mut refused = false;
            full.measure_unkept_reach("Scaled", |_| {
                refused = (0..20_000).any(|_| full.measure_unkept_reach("Stroked", |_| 0.0).is_none());
                0.0
            });
            assert!(refused, "the boxes measure no more nested instances with overrides");
            for (name, outer) in &outers {
                for (boxes, limit) in [(&doc.symbol_boxes(), "within"), (&full, "past")] {
                    let reach = art_type_reach(boxes, outer, false, true, false);
                    assert!((reach - want).abs() < 0.01, "{name}, a stroke of {weight} scaled by {scale}, {limit} the limit: {reach}, not {want}");
                }
            }
        }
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

    /// A Transform effect moves an image out of the box of a Distort Appearance envelope that makes it
    /// ten times as large: the bounds that cull the envelope hold the image where it draws, 100 pt
    /// past the box. They also hold the image when an instance of a symbol shows it in the envelope,
    /// and the copies that a Grid Repeat makes of the envelope.
    #[test]
    fn an_envelopes_cull_bounds_hold_an_image_its_effect_moves_before_the_bend() {
        let mut doc = Document::new(200.0, 200.0);
        let image = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        image.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
        // The envelope takes its box from a square around the instance, which the art has to leave.
        let mut far = image.clone();
        far.appearance.effects[0].params = json!({"moveH": 100});
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Photo".into(), art: Arc::new(far) });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Photo".into(), xf: Affine::IDENTITY });
        let symbols = doc.symbol_boxes();
        let enveloped = |n: Node| {
            let points = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0), (100.0, 100.0)].map(craft_geom::Point::from).to_vec();
            let kind = Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] });
            let options = vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, ..Default::default() };
            let frame = Box::new(Affine::IDENTITY);
            let content = vec![Arc::new(n)];
            Node::new(NodeId(2), NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame })
        };
        let measured = |n: Node| {
            let drawn = crate::effects::expand_live_deep(Some(&doc), &n).geometric_bounds().unwrap();
            (drawn, cull_bounds(&symbols, &n).unwrap())
        };
        let repeat = RepeatSpec::grid(vec![Arc::new(enveloped(image.clone()))], 0.0, 0.0);
        let (drawn, culled) = measured(Node::new(NodeId(4), NodeKind::Repeat(repeat)));
        assert!(culled.inflate(1e-6, 1e-6).contains_rect(drawn), "copies: {culled:?} holds {drawn:?}");
        let (drawn, culled) = measured(enveloped(image));
        assert!((drawn.x0 - 100.0).abs() < 1.0 && (drawn.x1 - 200.0).abs() < 1.0, "{drawn:?}");
        assert!(culled.inflate(1e-6, 1e-6).contains_rect(drawn), "{culled:?} holds {drawn:?}");
        let (drawn, culled) = measured(enveloped(instance));
        assert!(drawn.x1 > 220.0, "{drawn:?}");
        assert!(culled.inflate(1e-6, 1e-6).contains_rect(drawn), "an instance: {culled:?} holds {drawn:?}");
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

    #[test]
    fn export_bounds_hold_the_scaled_image_of_type_in_a_shadowed_symbol_instance() {
        if !vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script("Jpan")) {
            eprintln!("skipped: built without Japanese craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout)");
            return;
        }
        let _fonts = fonts_steady();
        with_fonts_unchanged(|| {
            let mut doc = Document::new(800.0, 800.0);
            doc.raster_effects_ppi = 72.0;
            let mut lettering = plain_type(1, "日");
            lettering.appearance.effects = vec![
                Effect { id: "rasterize".into(), params: json!({"background": "white", "addAround": 100}), visible: true },
                Effect { id: "distort.transform".into(), params: json!({"scaleH": 300, "scaleV": 300}), visible: true },
            ];
            let lettering = Arc::new(lettering);
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Letter".into(), dynamic: false, art: lettering.clone() });
            let mut group = Node::group(NodeId(2), vec![lettering]);
            let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
            group.appearance.effects.push(shadow(20.0));
            instance.appearance.effects.push(shadow(20.0));

            let symbols = doc.symbol_boxes();
            let expected = export_cull_bounds(&symbols, &group).expect("the group draws the padded image");
            let actual = export_cull_bounds(&symbols, &instance).expect("the instance draws the padded image");
            assert!(near(actual, expected), "the same image and shadow have the same export bounds: {actual:?}, {expected:?}");
        });
    }
}
