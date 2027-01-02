use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::effects::stroke::{note_lobe_fallback, with_lobe_fallback};
use crate::frame::{FxArtWarnings, PlacedGrids, art_in_type_grid};
use crate::node_checks::HeldThreeD;
use crate::pattern::with_nesting;
use crate::placed_document::{Expansions, placement_sampling_mark};
use crate::thin::Outline;
use crate::view_items::ViewItems;

use super::bounds::{
    brush_art_bounds_before_raster_without, cull_bounds, dotted, drawn_bounds, drawn_bounds_without, drawn_box, effected_path_carrying,
    group_outline, holds_view_items, node_bezpath, one_image, places, rasterize_stage, stages_art, three_d_art_bounds_without, with_brush_art,
};
use super::entries::{
    Content, Drawn, FxGeom, Inputs, Kept, KeptMode, Letters, LettersGrid, Made, PaintedWith, PlacedImages, PlacedReach, Reads, RowImages, Shadow,
    ShadowEntry, StackPart, StagePlaces, fx_raster_budget,
};
use super::painted::{art_room, centers_on_all, painted_box, without_idle};
use super::pixels::{FilterReach, crop_budget, cuts_to_outline, pixel_content_budget};
use super::predicates::{draws_type_rows, evaluates_live, is_container, rasterize_bounds, reads_outside, shifted, snaps_type_rows};
use super::raster::{
    BandRasterRequest, DRAG_PIXEL_BUDGET, MAX_RASTERIZE, PIXEL_BUDGET, ViewCrop, band_work_fallbacks, content_changing, doc_raster_ppi,
    draws_from_whole_color, draws_in_bands, effect_paint, effect_rgb, grid_start, hard_edged, image_grid, image_size, inner_glows_look_around,
    linear_key, margin_view, note_band_work_fallback, pan_margin, reads_bounds, reads_whole_color, shade_filter, shadow_filter, shows_pixels,
    silhouette, split_window, tile_raster_side, tile_scale, transparent_bitmap,
};
use super::row_images::{Rows, joined, row_images};
use super::work::{MAX_REPEAT_LEVELS, ShortShadow};
use super::{
    Affine, Arc, BezPath, FillRule, Frame, GeomContext, Node, NodeKind, RasterFx, Rect, RenderContext, Renderer, Shape, SymbolBoxes, Vec2,
    blend_mode, effects, fill_rule, peniko,
};

#[cfg(test)]
thread_local! {
    pub(crate) static SHADOW_PIXEL_BUDGET: std::cell::Cell<f64> = const { std::cell::Cell::new(PIXEL_BUDGET) };
}

/// The cache slots of placement `k` of a path's Rasterize image ([`Renderer::draw_staged`]) start
/// at `k << PLACEMENT_SLOT_SHIFT`, past those of its effects and of its fills and strokes.
const PLACEMENT_SLOT_SHIFT: u32 = 20;

/// The cache slots that the effects of one fill or stroke have before those of the next one's.
pub(super) const ITEM_SLOTS: usize = 256;

/// The most splits between drawing passes in one effect list ([`Renderer::draw_in_passes`]). The
/// effects before them are drawn in one pass, so an adversarial list costs a bounded number of draws.
pub(super) const MAX_PASS_SPLITS: usize = 16;

/// The most pixel grids that the outline of type in places on different parts of a pixel is made for
/// ([`Renderer::placed_type_grids`]): the letters are outlined once for each.
const MAX_PLACED_GRIDS: usize = 32;

/// The first Rasterize effect of `n` that is drawn, at the document's resolution, and the area of its
/// image, when the effects of `n` start from `bounds`.
fn first_image(n: &Node, bounds: Rect, ppi: f64) -> Option<(effects::Rasterize, Rect)> {
    let mut spread = bounds;
    for fx in effects::drawn_rasterize(&effects::raster_effects_of(effects::outer_effects(n), n.id.0)).iter() {
        match fx.at_document_ppi(ppi) {
            RasterFx::Rasterize(r) => return Some((r, r.image(spread, 72.0 / ppi))),
            fx => spread = fx.spread(spread, 72.0 / ppi),
        }
    }
    None
}

/// The places `maps` of `stage` that draw it, under each grid that `grid_of` gives for them. `None` when no
/// place draws it, and when there are more than [`MAX_PLACED_GRIDS`] grids.
pub(super) fn places_by_grid(stage: &Arc<Node>, maps: &[Affine], grid_of: impl Fn(Affine) -> LettersGrid) -> Option<PlacedGrids> {
    let mut grids = PlacedGrids::new();
    let mut slots = HashMap::new();
    for map in maps.iter().filter(|map| places(**map)) {
        let grid = grid_of(*map);
        // Without Type anti-aliasing the letters stay in place on any pixels.
        let slot = *slots.entry((art_in_type_grid(stage, grid.0), grid.1 == crate::AntiAlias::Type)).or_insert(grids.len());
        if let Some((_, placed)) = grids.get_mut(slot) {
            placed.push(*map);
            continue;
        }
        if grids.len() == MAX_PLACED_GRIDS {
            return None;
        }
        grids.push((grid, vec![*map]));
    }
    (!grids.is_empty()).then_some(grids)
}

/// The view and edge smoothing of `n`'s own Rasterize image when drawing for output. Large images
/// draw in bands on that same grid. `None` when `n` has no such effect or draws nothing.
pub(crate) fn own_image_grid(symbols: &SymbolBoxes, n: &Node) -> Option<(Affine, crate::AntiAlias)> {
    let ppi = doc_raster_ppi(symbols.document());
    let items = ViewItems::EXPORT;
    let bounds = if holds_view_items(symbols, n, items) {
        shown_image_bounds(symbols, n, items, bare_bounds_without(symbols, n, items))
    } else {
        rasterize_bounds(symbols, n)
    };
    let (r, rect) = first_image(n, bounds?, ppi)?;
    Some(image_grid(&r, rect, 72.0 / ppi))
}

/// [`drawn_bounds_without`] of `n` without its brush art, which [`shown_image_bounds`] adds as it is made: the
/// part of its image that [`rasterize_bounds`] measures the same way.
fn bare_bounds_without(symbols: &SymbolBoxes, n: &Node, items: ViewItems) -> Option<Rect> {
    crate::brush_fx::without_brush_art(|| drawn_bounds_without(&symbols.unmeasured(), n, items))
}

/// The shown bounds with room for visible brush art and letters on the image's grid.
fn shown_image_bounds(symbols: &SymbolBoxes, n: &Node, items: ViewItems, shown: Option<Rect>) -> Option<Rect> {
    let b = craft_geom::union_opt(shown, brush_art_bounds_before_raster_without(symbols, n, items))?;
    Some(effects::with_letters_room(symbols, n, b, &|n| items.hold(n)))
}

/// The object whose live type can be drawn on whole pixels when `a` is drawn as `art`: `a` for type
/// with raster effects on its fills and strokes, whose art is outlines ([`draws_type_rows`]).
fn letters_art<'a>(a: &'a Arc<Node>, art: &'a Arc<Node>) -> &'a Arc<Node> {
    if draws_type_rows(a) { a } else { art }
}

/// The outline of the images in a group of placed images ([`Renderer::placed_reach`]).
pub(super) type PlacedOutline = Option<Arc<(BezPath, FillRule)>>;

/// What the placements of a [`effects::placed_image_group`], or of type, an image or a symbol instance
/// that a Rasterize image is made of, share while they are drawn, if anything.
#[derive(Default)]
struct GroupImages {
    /// The image that its Rasterize effect makes.
    image: Option<std::rc::Rc<Kept>>,
    /// The images placed in that of a group.
    inside: Option<PlacedImages>,
    /// Whether it is a group.
    group: bool,
}

/// The draws of an object and of the shadows and glows around it, which show the symbols in it again
/// ([`Renderer::draw_symbol_repeat`]).
#[derive(Clone, Copy)]
pub(super) struct SymbolRepeats {
    /// Whether they charge the symbols in the object to the frame once.
    pub(super) once: bool,
    /// Whether the object is in the draws of another one whose symbols are charged once.
    pub(super) nested: bool,
    /// The own objects of a symbol instance, prepaid for its visible draw. Zero when the content
    /// charges its instances directly.
    pub(super) own: u64,
    /// The frame's symbol total before any of the draws.
    pub(super) start: u64,
    /// Whether all of them are in one band of a Rasterize image.
    in_band: bool,
}

/// What [`Renderer::draw_fx_group`] draws.
#[derive(Clone, Copy)]
enum FxDraw {
    /// An object whose own image no Transform effect places.
    Object,
    /// Type, an image or a symbol instance, in one of the places of its image ([`Renderer::draw_staged`]).
    Stage,
    /// A [`effects::placed_image_group`].
    Group,
}

/// Placements inside one another count through ([`Renderer::draw_staged`]), and each one has slots
/// of its own where a `usize` has 32 bits.
const _: () = assert!(effects::MAX_IMAGE_DRAWS <= 1 << (u32::BITS - PLACEMENT_SLOT_SHIFT));

/// Is `n` an image, or the [`effects::placed_image_group`] of one, which the image is a piece of?
pub(super) fn paints_image(n: &Node) -> bool {
    let holds = |c: &Arc<Node>| effects::is_piece_of(n, c) && matches!(c.kind, NodeKind::Image(_));
    matches!(n.kind, NodeKind::Image(_)) || n.children().and_then(|c| c.first()).is_some_and(holds)
}

/// Do the Inner Glows of `content` follow the alpha of its pixels, not its outline?
fn glows_by_alpha(content: &Content) -> bool {
    content.loose || content.part.painted || paints_image(content.node)
}

/// The effects of `a` whose color adjustments its built art still takes, with `recolored_source` set
/// when the 3D build applied them.
/// Vector Halftone samples the object with its adjustments, and an image of a solid is rendered with
/// them: the dots and the solid keep their colors.
fn adjustments_of_art(a: &Node, recolored_source: bool) -> &[vectorcraft_doc::Effect] {
    let made_with = effects::addons::halftone::has_halftone(a) || recolored_source;
    if made_with { &[] } else { &a.appearance.effects }
}

/// Blend object `a` as the group of its steps, the live objects in them kept as the canvas draws
/// them, when it can knock them out and that shows. `None` for any other object, and under a
/// Pathfinder effect, which joins the steps.
fn knockout_steps(doc: &vectorcraft_doc::Document, a: &Node) -> Option<Node> {
    let may = matches!(a.kind, NodeKind::Blend { .. }) && a.knockout != vectorcraft_doc::Knockout::Off && !effects::has_pathfinder(a);
    may.then(|| effects::expanded_live_group_for_drawing(Some(doc), a)).filter(vectorcraft_doc::blend::knockout_shows)
}

impl FxArtWarnings {
    fn capture<T>(make: impl FnOnce() -> T) -> (T, Self) {
        let before = crate::paint::DrawMark::now();
        let visits = crate::placed_document::placement_expansion_visits();
        let replayed = crate::placed_document::measured_placement_replays();
        let ((art, lobes), nesting) = with_nesting(|| with_lobe_fallback(make));
        let placement_work =
            crate::placed_document::placement_expansion_visits() != visits || crate::placed_document::measured_placement_replays() != replayed;
        (art, Self { lobes, export: before.warnings(), nesting, placement_work, measured_ticket: None })
    }

    fn held_in_frame(&self) -> bool {
        !self.placement_work || self.measured_ticket.is_some_and(crate::placed_document::Expansions::holds_measured_ticket)
    }

    fn keep_measured(&mut self) -> bool {
        if !self.placement_work {
            return true;
        }
        self.measured_ticket = crate::placed_document::Expansions::measured_ticket();
        self.measured_ticket.is_some()
    }

    fn replay(&self) {
        if self.lobes {
            note_lobe_fallback();
        }
        self.export.replay();
        self.nesting.note();
        if self.placement_work {
            crate::placed_document::note_measured_placement_replay();
        }
    }

    fn combine(self, other: Self) -> Self {
        Self {
            lobes: self.lobes || other.lobes,
            export: self.export.combine(other.export),
            nesting: self.nesting.union(other.nesting),
            placement_work: self.placement_work || other.placement_work,
            measured_ticket: None,
        }
    }
}

impl StagePlaces {
    /// The art of the group made of the stage, which `make` makes for the first place. The warnings
    /// recorded while it was made are repeated in each later place.
    pub(super) fn shared_art(&self, make: impl FnOnce() -> Arc<Node>) -> Arc<Node> {
        if let Some((art, warnings)) = self.art.borrow().as_ref().filter(|(_, warnings)| warnings.held_in_frame()) {
            warnings.replay();
            return art.clone();
        }
        let refused = crate::placed_document::refused_placed_expansions();
        let (art, mut warnings) = FxArtWarnings::capture(make);
        if crate::placed_document::refused_placed_expansions() == refused && warnings.keep_measured() {
            *self.art.borrow_mut() = Some((art.clone(), warnings));
        }
        art
    }
}

#[cfg(test)]
thread_local! {
    /// How many times effect art was made on this thread ([`Renderer::make_fx_art`]).
    pub(crate) static FX_ARTS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many silhouettes of drop shadows and outer glows renderers on this thread have drawn:
    /// one per shadow or glow raster made ([`Renderer::shadow_raster`]) and per one drawn through a
    /// filter layer ([`Renderer::draw_shadow_filter`]).
    static SILHOUETTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };

    /// How many path effects' painted bounds are measured again in the drawing stage.
    static SHAPE_BOUNDS_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many groups of placed images were measured to draw the raster effects around them
    /// ([`Renderer::placed_reach`]).
    pub(crate) static PLACED_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// How many outlines of placed images were made to clip those raster effects to
    /// ([`Renderer::placed_outline`]).
    pub(crate) static PLACED_OUTLINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

    /// A token cancelled when the next silhouette starts to draw ([`note_silhouette`]).
    pub(super) static CANCEL_AT_SILHOUETTE: std::cell::RefCell<Option<vectorcraft_doc::cancel::CancelToken>> =
        const { std::cell::RefCell::new(None) };
}

/// [`SILHOUETTES`] of this thread.
#[cfg(test)]
pub(crate) fn silhouettes() -> u64 {
    SILHOUETTES.get()
}

#[cfg(test)]
pub(crate) fn shape_bounds_measures() -> usize {
    SHAPE_BOUNDS_MEASURES.get()
}

fn measure_shape_bounds(symbols: &SymbolBoxes, node: &Node) -> Option<Rect> {
    #[cfg(test)]
    SHAPE_BOUNDS_MEASURES.set(SHAPE_BOUNDS_MEASURES.get() + 1);
    drawn_bounds(symbols, node)
}

/// The most objects that the art of `a` can take of the frame's symbol budget
/// ([`Renderer::charge_fx_instance`]). `None` when `a` is no symbol instance.
fn fx_instance_objects(symbols: &SymbolBoxes, a: &Node) -> Option<u64> {
    let NodeKind::SymbolInstance { symbol, xf } = &a.kind else { return None };
    Some(symbols.symbol(symbol).map_or(0, |s| match symbols.slice_map(symbol, *xf) {
        Some(map) => map.most_placed_with(&crate::brush_fx::instance_art(&s.art, a), symbols),
        None => s.art.count() as u64,
    }))
}

/// The art of the symbol that `n` shows, when it is an instance of a symbol of the document.
fn shown_symbol<'a>(symbols: &SymbolBoxes<'a>, n: &Node) -> Option<&'a Arc<Node>> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    symbols.symbol(symbol).map(|s| &s.art)
}

/// The path and its paints supply the geometry, and [`PaintedWith`] holds what its brush art reads.
/// Plug-ins and 3D use other inputs. The bounds of a path without geometry effects or brush art are
/// quick to measure again.
fn keeps_painted_bounds(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && (effects::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| effects::has_geometry(i.effects()))
            || vectorcraft_brush::has_brush(n))
        && !effects::has_plugin_effect(n)
        && !effects::has_revolve(n)
        && !effects::has_solid(n)
}

/// `source`, the object `a` before the plates separated it, as what `a` draws of it. The instance
/// inside its crop marks shares its id with the whole object, whose art would hold the marks and that
/// instance once more. The Transform effects that place an image of the instance do not move its art.
fn source_of_drawn(a: &Node, source: Node) -> Node {
    let inside = effects::has_outer_crop_marks(&source) && !effects::has_outer_crop_marks(a);
    let mut source = if inside { effects::without_outer_crop_marks(&source) } else { source };
    if let Some(marks) = &a.extras().image_marks {
        source.appearance.effects = a.appearance.effects.clone();
        source.extras_mut().image_marks = Some(marks.clone());
    }
    source
}

/// Adds one to [`SILHOUETTES`], and cancels [`CANCEL_AT_SILHOUETTE`]'s token.
#[cfg(test)]
fn note_silhouette() {
    SILHOUETTES.set(SILHOUETTES.get().saturating_add(1));
    if let Some(token) = CANCEL_AT_SILHOUETTE.take() {
        token.cancel();
    }
}

impl Renderer {
    /// Drop shadow / outer glow `fx` (shadow-cache slot `i` of `n`) as a cached raster: the
    /// silhouette `paint` draws is rendered once into a small crop, blurred and tinted on the CPU,
    /// and reused while the object, the zoom/rotation and what the silhouette reads ([`Inputs`]) are
    /// unchanged (pans only move it), and while interacting after the object only moved
    /// ([`Self::move_shadow`]). A raster of the whole reach too large for the budget is cropped to
    /// what can show in the `screen` (device pixels): the view, and around it the blur's spread and
    /// `around` (document units: how far the shadows and glows stacked over this one look), made
    /// coarser to fit the budget where the blur hides the coarser grid. Such a raster, and one
    /// made over it, is reused while a pan keeps the view inside the rect it was made for: the
    /// view, and when the raster kept for the object was made at the same zoom and rotation and no
    /// drag is on, the view with [`pan_margin`] around it, within `over` (the rect, in device
    /// pixels, that the cropped rasters of the shadows and glows it is made over were made for;
    /// `None` when it is made over none). `None` when the effect isn't a shadow/glow or the raster
    /// would still be too large (caller falls back to [`Self::draw_shadow_filter`]).
    /// While dragging on a multithreaded context, a raster that has to be made again counts as too
    /// large when it would hold more than [`DRAG_PIXEL_BUDGET`] pixels. `short` holds the shadows
    /// and glows drawn into the silhouette that left out a symbol.
    #[allow(clippy::too_many_arguments)]
    fn shadow_raster(
        &mut self,
        f: &Frame,
        content: &Content,
        i: usize,
        fx: &RasterFx,
        reach: Rect,
        owner: Option<&Arc<Node>>,
        (screen, around, over): (Rect, f64, Option<Rect>),
        short: Vec<ShortShadow>,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Option<Shadow> {
        let n = content.node;
        let (mode, opacity, dx, dy, blur, color, darkness) = match fx {
            RasterFx::DropShadow { mode, opacity, dx, dy, blur, color, darkness } => (*mode, *opacity, *dx, *dy, *blur, *color, *darkness),
            RasterFx::OuterGlow { mode, opacity, blur, color } => (*mode, *opacity, 0.0, 0.0, *blur, *color, None),
            _ => return None,
        };
        let linear = linear_key(f.view);
        let key = self.raster_key(f, n, i, f.ink);
        let stamp = self.stamp;
        let interacting = f.opts.interacting;
        // What the silhouette reads: as the raster kept for `n` found it, else found now.
        let reads = self.shadows.get(&key).filter(|e| e.node.is(n)).map_or_else(|| Reads::of(n), |e| e.inputs.reads);
        // The least stroke width in the silhouette follows the full-size frame's pixels, and what the
        // symbols in it charged depends on how many objects around it share a charge between their draws.
        // A raster made in made art counts all of its content, and one made outside it does not.
        let levels = reads.can_draw_symbols().then_some(self.repeat_levels);
        let inputs = self.raster_inputs(f, n, reads).with((f.coarser.to_bits(), levels, self.in_made_art));
        let phase = f.type_phase(reads.text);
        let band_request = BandRasterRequest::new(f, screen).filter(|_| self.rasterize_band.is_none()).map(|request| (request, around, over));
        let work = self.work_state(content, f.opts.made_art);
        let tile_side = self.tile_side;
        // Content drawn from an image of what this frame needs makes a raster for this frame alone.
        let keeps = !content.part.cropped;
        let exact = |e: &ShadowEntry| {
            keeps
                && e.linear == linear
                && e.node.is(n)
                && e.inputs == inputs
                && e.phase == phase
                && e.band_request == band_request
                && e.charge.repeats_in(&work)
                && e.short == short
                && (interacting || !e.moved)
                && e.view.is_none_or(|v| e.tile_side == tile_side && v.serves(f.view, screen, f.exact_pans))
                && !e.warnings.has_more_room()
        };
        if keeps && interacting && !self.shadows.get(&key).is_some_and(exact) {
            self.move_shadow(f, content, key, fx, reach + Vec2::new(dx, dy), owner, (&inputs, &short), paint);
        }
        let hit = self.shadows.get_mut(&key).filter(|e| exact(e));
        let left_out_at;
        let (image, x, y, scale, moved, cropped, nesting, band_work_fallback) = match hit {
            Some(e) => {
                e.stamp = stamp;
                self.stats.moved += usize::from(e.moved);
                self.stats.add_contours(e.contours);
                e.warnings.replay();
                if e.lobe_fallback {
                    note_lobe_fallback();
                }
                if e.image_left_out {
                    self.image_left_out = self.image_left_out.map(|_| true);
                }
                let p = f.view * e.anchor;
                let (charge, cropped) = (e.charge.clone(), e.view.map(|v| v.served(f.view)));
                let hit = (e.image.clone(), (p.x + e.rel.0).round(), (p.y + e.rel.1).round(), e.scale, e.moved, cropped, e.nesting, false);
                self.repeat_raster_work(content, &charge);
                left_out_at = charge.left_out_at();
                hit
            }
            None => {
                // An Outer Glow's silhouette grows by a quarter of a pixel of the document's raster grid first.
                let grow = if matches!(fx, RasterFx::OuterGlow { .. }) { 18.0 / doc_raster_ppi(f.doc) } else { 0.0 };
                let spread = (blur.max(0.0) * 1.5 + grow) / f.own_px() + 2.0;
                let reach = reach + Vec2::new(dx, dy);
                let whole = f.view.transform_rect_bbox(reach).inflate(spread, spread);
                // The raster's region and scale within `budget` pixels, coarser than 1 only with `coarser`,
                // the least it may be: `None` when over the limits. Where that least is more than 1, the
                // tiles of a picture share a grid, through the whole pixel at the view's origin.
                let origin = f.view.translation();
                let region = |r: Rect, coarser: Option<f64>, budget: f64| {
                    let (x0, y0) = match coarser {
                        Some(least) if least > 1.0 => {
                            // Rounding error in the view does not move the grid.
                            let pixel = |v: f64| ((v * 1_048_576.0).round() / 1_048_576.0).floor();
                            (grid_start(r.x0, pixel(origin.x), least), grid_start(r.y0, pixel(origin.y), least))
                        }
                        _ => (r.x0.floor(), r.y0.floor()),
                    };
                    let (w, h) = (r.x1.ceil() - x0, r.y1.ceil() - y0);
                    let scale = coarser.map_or(1.0, |least| (w * h / budget).sqrt().ceil().max(least));
                    if !scale.is_finite() || scale > 1.0 && blur / 2.0 / f.own_px() / scale < 2.0 {
                        return None;
                    }
                    let (w, h) = ((w / scale).ceil(), (h / scale).ceil());
                    ((1.0..=8192.0).contains(&w) && (1.0..=8192.0).contains(&h) && w * h <= budget).then_some((x0, y0, w, h, scale))
                };
                // A glow too large for the budget is made coarser, where its blur hides the coarser grid: the filter
                // layer the caller falls back to can't make its silhouette solid.
                #[cfg(test)]
                let budget = SHADOW_PIXEL_BUDGET.get();
                #[cfg(not(test))]
                let budget = PIXEL_BUDGET;
                let coarser = matches!(fx, RasterFx::OuterGlow { .. }).then_some(1.0);
                let full = region(whole, coarser, 4.0e6_f64.min(budget)).filter(|_| over.is_none());
                // Else it is cropped to what can show in the view, within the budget of the filter
                // layer it would otherwise be drawn through, and made coarser in the same way. Made
                // again at this zoom and rotation (after a pan), it covers a margin around the view
                // too, so that later pans within the margin draw it.
                // A draw that can plan bands uses the same crop whether the cache is warm or cold.
                let ((x0, y0, w, h, scale), cropped) = match full {
                    Some(r) => (r, None),
                    None => {
                        let m = spread + around / f.own_px();
                        let again = keeps
                            && band_request.is_none()
                            && self.shadows.get(&key).is_some_and(|e| e.linear == linear)
                            && !f.opts.dragging
                            && self.tile_side.is_none();
                        let e = if again { pan_margin((screen.width(), screen.height()), m, budget, 8192.0) } else { 0.0 };
                        let room = over.map_or(screen.inflate(e, e), |o| screen.inflate(e, e).intersect(o));
                        let r = whole.intersect(room.inflate(m, m));
                        if r.width() <= 0.0 || r.height() <= 0.0 {
                            return None;
                        }
                        // The same grid size in every tile of a picture drawn in tiles.
                        let least = (1.0 / tile_scale(self.tile_side, m, whole, budget)).ceil();
                        let (x0, y0, w, h, scale) = region(r, Some(least), budget)?;
                        #[cfg(test)]
                        super::raster::note_tile_grid(self.tile_side, 1.0 / scale, (x0, y0), origin);
                        // The padded crop can fit at a different scale in another band.
                        if self.rejects_reduced_band_effect(1.0 / scale) {
                            return None;
                        }
                        ((x0, y0, w, h, scale), Some(room))
                    }
                };
                // During a drag, a larger shadow on a multithreaded context is filtered within the
                // drag's budget (`with_filters`), and no raster is kept.
                if f.opts.dragging && f.mt && w * h > DRAG_PIXEL_BUDGET {
                    // The fallback can differ from a still raster (a glow blurs soft alpha here).
                    // A patch over a still frame cannot splice these pictures together.
                    self.stats.view_sized += 1;
                    return None;
                }
                let (w, h) = (w as u16, h as u16);
                self.take_effect_image(Some(n.id), u64::from(w) * u64::from(h)).then_some(())?;
                // Silhouette (the object's painted alpha, and its colors under Darkness), offset by
                // the shadow distance.
                let mut off = f.offscreen_context(w, h);
                let view = Affine::scale(1.0 / scale) * Affine::translate((-x0, -y0)) * f.view;
                // Art is culled against the raster's own area: members of a group outside the view cast their shadows in it.
                let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
                let ink = darkness.map_or(f.ink, |d| f.ink.darkened(d));
                let crop = Frame { mt: false, exact_pans: true, view, visible, coarser: f.coarser * scale, ink, ..*f };
                let before = self.stats.moved;
                let contours = self.stats.contours();
                let (warnings, raster_room) = (crate::paint::DrawMark::now(), crate::images::RasterRoom::start());
                let outer_image_left_out = self.image_left_out.replace(false);
                let pattern_images_left_out = crate::pattern::images_left_out();
                let work_fallbacks = band_work_fallbacks();
                #[cfg(test)]
                note_silhouette();
                let work = self.start_raster_work(content);
                let side = tile_raster_side(self.tile_side, cropped.map(|_| spread + around / f.own_px()), whole, 1.0 / scale);
                let tile = std::mem::replace(&mut self.tile_side, side);
                let ((mut pm, lobe_fallback), nesting) = with_nesting(|| {
                    with_lobe_fallback(|| self.render_apart(&mut off, Default::default(), |r, off| paint(r, off, &shifted(&crop, dx, dy))))
                });
                self.tile_side = tile;
                let charge = self.end_raster_work(content, work);
                left_out_at = charge.left_out_at();
                let warnings = warnings.warnings();
                let image_left_out = self.image_left_out.unwrap_or(false) || crate::pattern::images_left_out() > pattern_images_left_out;
                self.image_left_out = outer_image_left_out.map(|outer| outer || image_left_out);
                // A silhouette drawn over moved rasters makes a moved shadow.
                let moved = self.stats.moved > before;
                drop(off);
                let warnings = warnings.in_raster(raster_room);
                // What the raster is made from, for its object once it moves (`move_shadow`).
                let made =
                    Made { pixels: silhouette(&pm, darkness.is_some()), fx: vec![fx.clone()], size: reach.size(), channels: None, outline: None };
                let (wu, hu) = (w as usize, h as usize);
                let sigma = blur / 2.0 / f.own_px() / scale;
                if darkness.is_some() {
                    // The object's own colors, blurred, with the black Darkness adds (premultiplied).
                    let mut planes: [Vec<f32>; 4] = [
                        pm.data().iter().map(|p| p.r as f32).collect(),
                        pm.data().iter().map(|p| p.g as f32).collect(),
                        pm.data().iter().map(|p| p.b as f32).collect(),
                        pm.data().iter().map(|p| p.a as f32).collect(),
                    ];
                    for plane in &mut planes {
                        effects::pixel::blur_plane(plane, wu, hu, sigma);
                    }
                    let [r, g, b, a] = &planes;
                    for (k, px) in pm.data_mut().iter_mut().enumerate() {
                        let al = (a[k] * opacity).clamp(0.0, 255.0).round();
                        let value = |plane: &Vec<f32>| (plane[k] * opacity).round().clamp(0.0, al) as u8;
                        *px = vello_cpu::color::PremulRgba8 { r: value(r), g: value(g), b: value(b), a: al as u8 };
                    }
                } else {
                    // An Outer Glow blurs a solid silhouette: wherever the art has any alpha, as AI files draw a glow round a glow.
                    let solid = matches!(fx, RasterFx::OuterGlow { .. });
                    let mut a: Vec<f32> = pm.data().iter().map(|p| if solid && p.a > 0 { 255.0 } else { p.a as f32 }).collect();
                    effects::pixel::dilate_plane(&mut a, wu, hu, grow / f.own_px() / scale);
                    effects::pixel::blur_plane(&mut a, wu, hu, sigma);
                    let [cr, cg, cb] = effect_rgb(f, color);
                    let tint = |v: f32, ch: f32| (v * ch).round().clamp(0.0, 255.0) as u8;
                    for (px, av) in pm.data_mut().iter_mut().zip(&a) {
                        let al = (av * opacity).clamp(0.0, 255.0);
                        *px = vello_cpu::color::PremulRgba8 { r: tint(al, cr), g: tint(al, cg), b: tint(al, cb), a: al.round() as u8 };
                    }
                }
                let image = std::sync::Arc::new(pm);
                let anchor = reach.origin();
                let p = f.view * anchor;
                let node = Drawn::of(n, owner);
                let rel = (x0 - p.x, y0 - p.y);
                let view = cropped.map(|room| ViewCrop::of(f.view, room));
                let contours = self.stats.contours_since(contours);
                let entry = ShadowEntry {
                    node,
                    linear,
                    anchor,
                    rel,
                    image: image.clone(),
                    phase,
                    scale,
                    view,
                    tile_side: self.tile_side,
                    made,
                    inputs,
                    moved,
                    warnings,
                    lobe_fallback,
                    nesting,
                    band_request,
                    charge,
                    short,
                    image_left_out,
                    contours,
                    stamp,
                };
                let band_work_fallback = band_work_fallbacks() != work_fallbacks;
                // A cancelled export drew part of the silhouette: it is not kept for later frames.
                if keeps
                    && !vectorcraft_doc::cancel::is_cancelled()
                    && !band_work_fallback
                    && entry.charge.reusable()
                    && !effects::render_allowance::refused()
                    && matches!(self.rasterize_band, None | Some(crate::RasterizeBand::Drawing))
                {
                    self.shadows.insert(key, entry);
                    self.trim_fx_rasters(fx_raster_budget());
                }
                (image, x0, y0, scale, moved, cropped, nesting, band_work_fallback)
            }
        };
        self.stats.view_sized += usize::from(cropped.is_some() || scale != 1.0);
        let at = Affine::translate((x, y)) * Affine::scale(scale);
        Some(Shadow { image, at, mode, moved, cropped, nesting, band_work_fallback, left_out_at })
    }

    /// Draw shadow raster `s` through `to`, from the view the raster was made for to the one `ctx`
    /// draws in. The blend mode applies per draw: a blend layer would be a full-viewport compositing
    /// pass per shadow. A full-size raster drawn as made sits on whole pixels, so the cheapest
    /// sampler is exact.
    fn draw_shadow(&mut self, ctx: &mut RenderContext, s: &Shadow, to: Affine) {
        s.nesting.note();
        note_band_work_fallback(s.band_work_fallback);
        let rect = Rect::new(0.0, 0.0, f64::from(s.image.width()), f64::from(s.image.height()));
        let at = to * s.at;
        ctx.set_transform(at);
        ctx.set_blend_mode(blend_mode(s.mode));
        let [a, b, c, d, _, _] = at.as_coeffs();
        let exact = (a, b, c, d) == (1.0, 0.0, 0.0, 1.0) && at.translation().x.fract() == 0.0 && at.translation().y.fract() == 0.0;
        let quality = if exact { peniko::ImageQuality::Low } else { peniko::ImageQuality::Medium };
        let sampler = peniko::ImageSampler { quality, ..Default::default() };
        ctx.reset_paint_transform();
        ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(s.image.clone()), sampler });
        ctx.fill_rect(&rect);
        self.count_image(ctx, at, &rect);
        ctx.set_blend_mode(blend_mode(vectorcraft_doc::color::BlendMode::Normal));
        ctx.set_transform(Affine::IDENTITY);
    }

    /// Drop shadow / outer glow `fx` of what `paint` draws (bounded by `reach`) through a vello
    /// filter layer, when there is no raster for it ([`Self::shadow_raster`]). vello's shadow filter
    /// blurs the soft alpha, so an Outer Glow drawn here lacks the raster's solid silhouette.
    fn draw_shadow_filter(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        fx: &RasterFx,
        reach: Rect,
        only_effect: bool,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        use vectorcraft_doc::color::BlendMode;

        let (mode, opacity, dx, dy, blur, color, darkness) = match fx {
            RasterFx::DropShadow { mode, opacity, dx, dy, blur, color, darkness } => (*mode, *opacity, *dx, *dy, *blur, *color, *darkness),
            RasterFx::OuterGlow { mode, opacity, blur, color } => (*mode, *opacity, 0.0, 0.0, *blur, *color, None),
            _ => return,
        };
        let filter = match darkness {
            Some(_) => shade_filter(blur),
            None => shadow_filter(0.0, 0.0, blur, effect_paint(f, color)),
        };
        // The offset moves the content rather than the filter: vello_cpu drops layer content
        // that lies entirely outside the viewport before filtering.
        let reach = reach + Vec2::new(dx, dy);
        let plain = matches!(mode, BlendMode::Normal | BlendMode::Multiply) && matches!(fx, RasterFx::DropShadow { darkness: None, .. });
        let reach = if only_effect && plain { FilterReach::PlainDropShadow(reach) } else { FilterReach::Spreads(reach) };
        #[cfg(test)]
        note_silhouette();
        self.with_filters(ctx, f, reach, blur, Some((mode, opacity)), |r, c, fr, comp| {
            c.set_transform(fr.view);
            c.push_layer(None, comp.map(|m| blend_mode(m.0)), comp.map(|m| m.1), None, Some(filter));
            let ink = darkness.map_or(fr.ink, |d| fr.ink.darkened(d));
            let source = Frame { ink, ..*fr };
            r.in_filter_layer(|r| paint(r, c, &shifted(&source, dx, dy)));
            c.pop_layer();
        });
    }

    /// While interacting, give `n` (shadow-cache key `key`) the shadow or glow raster an earlier
    /// frame made for its object (the same id, effect slot and ink, at this zoom and rotation, with
    /// the same `inputs`) when the silhouette still matches: made by the
    /// same effect `fx` from a silhouette whose bounds have the size of `reach` (the content's
    /// bounds moved by the shadow's offset), and whose alpha (and colors, under Darkness) are those
    /// of `n`'s silhouette drawn into a raster placed as that one was against its anchor
    /// ([`silhouette`]). The raster is kept as `n`'s, marked
    /// moved, and is drawn at the nearest whole pixel.
    #[allow(clippy::too_many_arguments)]
    fn move_shadow(
        &mut self,
        f: &Frame,
        content: &Content,
        key: crate::frame::RasterKey,
        fx: &RasterFx,
        reach: Rect,
        owner: Option<&Arc<Node>>,
        (inputs, short): (&Inputs, &[ShortShadow]),
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        let n = content.node;
        let (dx, dy, colored) = match fx {
            RasterFx::DropShadow { dx, dy, darkness, .. } => (*dx, *dy, darkness.is_some()),
            _ => (0.0, 0.0, false),
        };
        let (linear, stamp, size) = (linear_key(f.view), self.stamp, reach.size());
        let fits = |k: &crate::frame::RasterKey, e: &ShadowEntry| {
            (k.1, k.2, k.3, k.4, k.5) == (key.1, key.2, key.3, key.4, key.5)
                && e.stamp < stamp
                && e.linear == linear
                && e.view.is_none()
                && e.node.id() == n.id
                && e.inputs == *inputs
                && e.phase == f.type_phase(inputs.reads.text)
                && e.made.fits(&[fx], size, None, None)
        };
        let Some((old, rel, w, h, scale)) =
            self.shadows.iter().find(|(k, e)| fits(k, e)).map(|(k, e)| (*k, e.rel, e.image.width(), e.image.height(), e.scale))
        else {
            return;
        };
        // The silhouette drawn where the old one lies in its raster.
        let anchor = reach.origin();
        let p = f.view * anchor;
        let mut off = f.offscreen_context(w, h);
        let view = Affine::scale(1.0 / scale) * Affine::translate((-(p.x + rel.0), -(p.y + rel.1))) * f.view;
        // Culled against the raster's area, as `shadow_raster` draws the silhouette.
        let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        let ink = match fx {
            RasterFx::DropShadow { darkness: Some(d), .. } => f.ink.darkened(*d),
            _ => f.ink,
        };
        let crop = Frame { mt: false, exact_pans: true, view, visible, coarser: f.coarser * scale, ink, ..*f };
        let (before, warnings, raster_room) = (self.stats.contours(), crate::paint::DrawMark::now(), crate::images::RasterRoom::start());
        let placement_start = self.placed_expanded.snapshot();
        let refused_placements = crate::placed_document::refused_placed_expansions();
        let work = self.start_raster_work(content);
        let pm = self.render_apart(&mut off, Default::default(), |r, off| paint(r, off, &shifted(&crop, dx, dy)));
        // The frame charges the silhouette and counts its warnings once, when it draws the moved
        // raster or draws the silhouette.
        let charge = self.end_raster_work(content, work);
        self.undo_raster_work(content, &charge);
        self.placed_expanded.restore(placement_start);
        crate::placed_document::restore_refused_expansions(refused_placements);
        let warnings = warnings.take();
        let contours = self.stats.contours_since(before);
        self.stats.restore_contours(before);
        drop(off);
        let warnings = warnings.in_raster(raster_room);
        if charge.has_placements()
            || effects::render_allowance::refused()
            || self.shadows.get(&old).is_none_or(|e| silhouette(&pm, colored) != e.made.pixels)
        {
            return;
        }
        if let Some(mut e) = self.shadows.remove(&old) {
            (e.node, e.anchor, e.moved) = (Drawn::of(n, owner), anchor, true);
            (e.contours, e.charge, e.short, e.warnings) = (contours, charge, short.to_vec(), warnings);
            self.shadows.insert(key, e);
        }
    }

    /// Measure the same path and per-fill operations that the drawing stage will use. These two
    /// built-in geometry effects on solid fills don't read external art, and there are no
    /// object-level effects to change the drawing stage's appearance context. Keep the already
    /// evaluated item geometry only within the normal temporary measurement budget.
    pub(crate) fn measured_fill_effect_bounds(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Option<Option<Rect>> {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::AppearanceItem;
        if !matches!(a.kind, NodeKind::Path { guide: false, .. })
            || !super::predicates::has_fx(a)
            || super::predicates::has_object_fx(a)
            || !a.appearance.effects.is_empty()
            || !a.appearance.items.iter().all(|item| {
                // Effect-free rows that don't paint (including the default no-paint stroke)
                // contribute no additional geometry or external inputs.
                (item.effects().is_empty() && (!item.visible() || item.paint().is_none()))
                    || (matches!(item, AppearanceItem::Fill(_))
                        && matches!(item.paint(), Paint::Solid { .. } | Paint::None)
                        && item.effects().iter().all(|fx| matches!(fx.id.as_str(), "path.offsetPath" | "distort.transform")))
            })
        {
            return None;
        }
        let bp = node_bezpath(a)?;
        let key = Arc::as_ptr(a) as usize;
        // A kept entry already has the drawing geometry. There is no need to retain a second
        // copy from the bounds call, or to capture geometry with no temporary budget left.
        if self.fx_geom.contains_key(&key) {
            return None;
        }
        if let Some((_, old_bytes)) = self.measured_fx_geom.remove(&key) {
            self.measured_bytes = self.measured_bytes.saturating_sub(old_bytes);
        }
        let available = self.measured_budget.saturating_sub(self.measured_bytes);
        let mut remaining = available.checked_sub(
            std::mem::size_of::<FxGeom>()
                + std::mem::size_of::<BezPath>()
                + crate::lru::path_bytes(&bp)
                + a.appearance.items.len() * std::mem::size_of::<Option<super::entries::ItemGeom>>(),
        )?;
        let mut items = vec![None; a.appearance.items.len()];
        let bounds = super::bounds::visual_path_bounds(symbols, a, &bp, Some((&mut items, &mut remaining)));
        if items.iter().any(Option::is_some) {
            let bytes = available - remaining;
            self.measured_bytes += bytes;
            let node = a.clone();
            let measured = FxGeom { node, g: Arc::new(bp), lobe_fallback: false, carried: None, items, painted_bounds: None, row_images: None };
            self.measured_fx_geom.insert(key, (measured, bytes));
        }
        Some(bounds.map(|b| {
            let pad = crate::brush_fx::pad(symbols, a);
            b.inflate(pad, pad)
        }))
    }

    /// Take the exact node's measured effect geometry. The path comparison also ensures the
    /// drawing stage has the same source path; a different path uses the usual evaluator.
    fn take_measured_fx_geom(&mut self, node: &Arc<Node>, bp: &BezPath) -> Option<FxGeom> {
        let key = Arc::as_ptr(node) as usize;
        let (entry, bytes) = self.measured_fx_geom.remove(&key)?;
        self.measured_bytes = self.measured_bytes.saturating_sub(bytes);
        (Arc::ptr_eq(&entry.node, node) && entry.g.as_ref() == bp).then_some(entry)
    }

    /// `draw_shape` for nodes with live effects.
    pub(crate) fn draw_shape_fx(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, bp: &BezPath, rule: FillRule) {
        if !f.opts.outline
            && let Some((group, kept)) = self.placed_group_of(n, self.fx_owner.as_ref().filter(|o| std::ptr::eq(&***o, n)).cloned())
        {
            return self.draw_placed_group(ctx, f, &group, kept);
        }
        if !f.opts.outline
            && let Some(stage) = self.rasterize_stage_of(f, n, self.fx_owner.as_ref().filter(|o| std::ptr::eq(&***o, n)).cloned())
        {
            return self.draw_staged(ctx, f, stage, Some((bp, rule)));
        }
        // The node `draw_arc` is drawing gets its geometry from the cache: `bp` is its own path,
        // made from the node alone, so the effects give the same result every frame while the
        // plug-ins installed stay the same (`check_plugins`).
        // The places of a stage that is not kept share its geometry ([`Self::draw_staged`]).
        let owner = self.fx_owner.as_ref().filter(|o| std::ptr::eq(&***o, n)).cloned();
        let places = self.places_of(n);
        let mut cached = owner.or_else(|| places.as_ref().map(|p| p.stage.clone())).map(|o| {
            let key = Arc::as_ptr(&o) as usize;
            let found = match &places {
                Some(places) => places.geom.take(),
                None => self.fx_geom.take(&key),
            };
            let e = match found {
                Some(e) if Arc::ptr_eq(&e.node, &o) => {
                    if e.lobe_fallback {
                        note_lobe_fallback();
                    }
                    e
                }
                _ => {
                    if let Some(e) = self.take_measured_fx_geom(&o, bp) {
                        return (key, e);
                    }
                    let ((g, carry), lobe_fallback) = with_lobe_fallback(|| effected_path_carrying(f.symbols.document(), n, bp));
                    FxGeom {
                        g: Arc::new(g),
                        lobe_fallback,
                        carried: carried(n, &carry),
                        items: vec![None; n.appearance.items.len()],
                        painted_bounds: None,
                        row_images: None,
                        node: o,
                    }
                }
            };
            (key, e)
        });
        let (g, carried) = match &cached {
            Some((_, e)) => (e.g.clone(), e.carried.clone()),
            None => {
                let (g, carry) = effected_path_carrying(f.symbols.document(), n, bp);
                (Arc::new(g), carried(n, &carry))
            }
        };
        let paints = carried.as_deref().unwrap_or(n);
        self.draw_shape_fx_geom(ctx, f, n, paints, (&g, rule), cached.as_mut().map(|(_, e)| e));
        match (cached, places) {
            (Some((_, e)), Some(places)) => {
                places.geom.replace(Some(e));
            }
            (Some((key, e)), None) => {
                let bytes = e.bytes();
                self.fx_geom.insert(key, e, bytes, self.stamp);
            }
            (None, _) => {}
        }
    }

    /// What the places of `n` share, while [`Self::draw_staged`] draws `n` as a stage that is not kept
    /// across frames.
    fn places_of(&self, n: &Node) -> Option<std::rc::Rc<StagePlaces>> {
        self.fx_places.clone().filter(|p| !p.kept && std::ptr::eq(&*p.stage, n))
    }

    /// [`rasterize_stage`] of `n`, kept across frames when `owner` is `n` as held in its document
    /// (then `true` in the third place: the stage is kept, and so are its caches).
    fn rasterize_stage_of(&mut self, f: &Frame, n: &Node, owner: Option<Arc<Node>>) -> Option<(Arc<Node>, Arc<[Affine]>, bool)> {
        // Checked first: this runs for every path with effects drawn.
        effects::rasterize_stage(n)?;
        let Some(owner) = owner else {
            return rasterize_stage(f.symbols.document(), n).map(|(stage, maps)| (Arc::new(stage), maps.into(), false));
        };
        let key = Arc::as_ptr(&owner) as usize;
        let stamp = self.stamp;
        if let Some(e) = self.fx_stages.get_mut(&key)
            && Arc::ptr_eq(&e.0, &owner)
        {
            e.3 = stamp;
            if e.4 {
                note_lobe_fallback();
            }
            return Some((e.1.clone(), e.2.clone(), true));
        }
        let (stage, fallback) = with_lobe_fallback(|| rasterize_stage(f.symbols.document(), n));
        let (stage, maps) = stage?;
        let (stage, maps): (Arc<Node>, Arc<[Affine]>) = (Arc::new(stage), maps.into());
        self.fx_stages.insert(key, (owner, stage.clone(), maps.clone(), stamp, fallback));
        Some((stage, maps, true))
    }

    /// Draw `stage`, the node an object's Rasterize image is made from ([`rasterize_stage`]), through
    /// each of `maps`, the Transform effects after that Rasterize effect, the lowest first: its art
    /// and its image, on the image's own pixel grid, move with each map. A map that flattens the
    /// art leaves nothing to draw. What the context holds can be rendered between two of the maps
    /// ([`Self::between_copies`]). `shape` is a path's own path with its fill rule, and `None` for
    /// type, images and symbol instances; with `kept`, `stage` is kept across frames and so are the geometry and
    /// rasters drawn for it. With more than one map, the image is made once for all of them
    /// ([`Kept::for_placements`]), and so are the images placed in it that charge no symbols and no
    /// band pixels, outside Rasterize bands ([`PlacedImages`]); each placement keeps its own rasters
    /// in its own cache slots. The painted bounds of `stage`, and what is made of one that is not
    /// kept, are made once for all of them too ([`StagePlaces`]). Drawn inside the placements of
    /// another image, a kept `stage` has its painted bounds taken once for all of those as well.
    fn draw_staged(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        (stage, maps, kept): (Arc<Node>, Arc<[Affine]>, bool),
        shape: Option<(&BezPath, FillRule)>,
    ) {
        let around = self.fx_placed.take();
        let images = around.or_else(|| (maps.len() > 1).then(PlacedImages::default));
        let colors = (f.ink, f.plates.is_some(), self.bitmap_ink_pass);
        let (shared, placed) = images.as_ref().map(|images| images.drawn_in(colors)).unzip();
        let place = self.fx_place;
        let outer_places = self.fx_places.take();
        self.fx_places = match &outer_places {
            Some(outer) if kept => {
                let doc = f.symbols.document();
                Some(outer.inside(&stage, (doc_raster_ppi(doc).to_bits(), self.brushes.library_key(doc, self.stamp))))
            }
            // The one place of an image can hold the places of others.
            _ => (maps.len() > 1 || outer_places.is_some()).then(|| std::rc::Rc::new(StagePlaces::of(stage.clone(), kept))),
        };
        for (k, map) in maps.iter().enumerate() {
            if !places(*map) {
                continue;
            }
            if k > 0 && !self.between_copies(ctx) {
                break;
            }
            let fr = f.placed_by(*map);
            let outer = if kept { self.fx_owner.replace(stage.clone()) } else { self.fx_owner.take() };
            // A placement inside another one ([`Self::draw_placed_group`]) counts on from it.
            self.fx_place = place.wrapping_mul(maps.len()).wrapping_add(k);
            self.fx_placement = shared.clone();
            self.fx_placed = placed.clone();
            match shape {
                Some((bp, rule)) if !effects::images_transform_art(&stage) => self.draw_shape_fx(ctx, &fr, &stage, bp, rule),
                _ => self.draw_staged_art(ctx, &fr, &stage, kept),
            }
            self.fx_placement = None;
            self.fx_placed = None;
            self.fx_owner = outer;
        }
        self.fx_place = place;
        self.fx_places = outer_places;
        if let Some(images) = images {
            images.drop_unshared(colors, self.rasterize_band.is_some());
        }
    }

    /// Draw `a`, an object that [`stages_art`] finds, with its Rasterize image in the places that the Transform
    /// effects after it put it in. `false`, with nothing drawn, when no Transform effect places an image
    /// of `a` ([`rasterize_stage`]), and for any other object. With `cache`, `a` is held in its document.
    fn draw_staged_object(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, cache: bool) -> bool {
        if !stages_art(a) {
            return false;
        }
        let Some(stage) = self.rasterize_stage_of(f, a, cache.then(|| a.clone())) else { return false };
        let previous = self.fx_stage_instance;
        if matches!(a.kind, NodeKind::SymbolInstance { .. }) {
            self.fx_stage_instance = Some(a.id);
        }
        self.draw_staged(ctx, f, stage, None);
        self.fx_stage_instance = previous;
        true
    }

    /// Draw `stage`, an object that a Rasterize image is made of the art of ([`stages_art`]), in one of the places of that
    /// image ([`Self::draw_staged`]): its art with its raster effects, or the images that earlier
    /// Transform effects place in it with the raster effects around them
    /// ([`effects::placed_image_group`]). With `kept`, `stage` is kept across frames.
    fn draw_staged_art(&mut self, ctx: &mut RenderContext, f: &Frame, stage: &Arc<Node>, kept: bool) {
        match self.placed_group_of(stage, kept.then(|| stage.clone())) {
            Some((group, kept)) => self.draw_placed_group(ctx, f, &group, kept),
            None => self.draw_fx_group(ctx, f, stage, kept, FxDraw::Stage),
        }
    }

    /// The [`effects::placed_image_group`] of `n`, kept across frames as [`Self::rasterize_stage_of`]
    /// keeps a stage, in the same cache: no object has both. The places of a stage that is not kept
    /// share its group ([`StagePlaces`]).
    fn placed_group_of(&mut self, n: &Node, owner: Option<Arc<Node>>) -> Option<(Arc<Node>, bool)> {
        let Some(owner) = owner else {
            let make = || effects::placed_image_group(n).map(Arc::new);
            let group = match self.places_of(n) {
                Some(places) => places.group.get_or_init(make).clone(),
                None => make(),
            };
            return group.map(|group| (group, false));
        };
        let key = Arc::as_ptr(&owner) as usize;
        let stamp = self.stamp;
        if let Some(e) = self.fx_stages.get_mut(&key)
            && Arc::ptr_eq(&e.0, &owner)
        {
            // A stage has a map for each of its places.
            let group = e.2.is_empty();
            if group {
                e.3 = stamp;
            }
            return group.then(|| (e.1.clone(), true));
        }
        let group = Arc::new(effects::placed_image_group(n)?);
        self.fx_stages.insert(key, (owner, group.clone(), Arc::from([]), stamp, false));
        Some((group, true))
    }

    /// Draw `group`, an object's Rasterize image in the places the Transform effects after it put it,
    /// with the raster effects listed after those ([`effects::placed_image_group`]) painted around
    /// all of them, inside the transparency group of the object. With `kept`, `group` is kept across
    /// frames and so are the rasters drawn for it. The image that a Rasterize effect of the group
    /// makes, and the images placed in it, are the ones that the placements of the group share
    /// ([`Self::draw_staged`]).
    fn draw_placed_group(&mut self, ctx: &mut RenderContext, f: &Frame, group: &Arc<Node>, kept: bool) {
        self.draw_fx_group(ctx, f, group, kept, FxDraw::Group);
    }

    /// The reach and the [`drawn_bounds`] of `group` ([`effects::placed_image_group`]) without its
    /// own raster effects, brush art included in both, and with `outline` the outline of the images
    /// in it. They are measured once while `group` is `kept` across frames, and once a frame
    /// when it reads anything outside its own nodes, such as a brush. They are measured once for the
    /// places of a stage that is not kept ([`StagePlaces`]).
    fn placed_reach(&mut self, f: &Frame, group: &Arc<Node>, kept: bool, outline: bool) -> (Option<Rect>, Option<Rect>, PlacedOutline) {
        let symbols = f.symbols;
        let key = Arc::as_ptr(group) as usize;
        let at = (doc_raster_ppi(symbols.document()).to_bits(), self.brushes.library_key(symbols.document(), self.stamp));
        let stamp = self.stamp;
        let places = self.fx_places.clone().filter(|p| p.holds(group));
        let found = match &places {
            Some(places) => places.reach.take(),
            None => self.fx_reach.remove(&key),
        };
        let found = found.filter(|e| Arc::ptr_eq(&e.group, group) && e.at == at && (e.own || e.stamp == stamp));
        if found.is_none() {
            // Kept with the measurements before these.
            self.clips.remove(&key);
        }
        let mut entry = found.unwrap_or_else(|| {
            #[cfg(test)]
            PLACED_MEASURES.set(PLACED_MEASURES.get() + 1);
            let members = group.children().into_iter().flatten().filter_map(|c| cull_bounds(symbols, c)).reduce(|a, b| a.union(b));
            let bounds = drawn_bounds(symbols, group);
            let reach = craft_geom::union_opt(members, bounds);
            PlacedReach { group: group.clone(), at, own: !Reads::of(group).any(), reach, bounds, stamp }
        });
        entry.stamp = stamp;
        let measured = (entry.reach, entry.bounds);
        if let Some(places) = &places {
            places.reach.replace(Some(entry));
        } else if kept {
            self.fx_reach.insert(key, entry);
        }
        let outline = outline.then(|| self.placed_outline(f, group, kept)).flatten();
        (measured.0, measured.1, outline)
    }

    /// The outline of the images in `group` ([`group_outline`]), kept with the clip regions
    /// ([`Self::clip_of`]) and within their byte budget while `group` is `kept`: it can hold as many
    /// anchors as geometry effects may make. [`Self::placed_reach`] drops it when it measures
    /// `group` again. The places of a stage that is not kept share it ([`StagePlaces`]).
    fn placed_outline(&mut self, f: &Frame, group: &Arc<Node>, kept: bool) -> PlacedOutline {
        let places = self.fx_places.clone().filter(|p| p.holds(group));
        if let Some((outline, fallback)) = places.as_ref().and_then(|p| p.outline.get()) {
            if *fallback {
                note_lobe_fallback();
            }
            return outline.clone();
        }
        let key = Arc::as_ptr(group) as usize;
        // The cross-frame cache holds outlines with their dashes.
        let solid_dashes = f.opts.solid_dashes;
        if !solid_dashes
            && let Some((node, region, fallback, ..)) = self.clips.get(&key, self.stamp)
            && Arc::ptr_eq(node, group)
        {
            if *fallback {
                note_lobe_fallback();
            }
            return region.clone();
        }
        #[cfg(test)]
        PLACED_OUTLINES.set(PLACED_OUTLINES.get() + 1);
        let sampling = placement_sampling_mark();
        let (outline, fallback) = with_lobe_fallback(|| group_outline(f.symbols, group, Rows::drawn(solid_dashes)).map(Arc::new));
        if placement_sampling_mark() != sampling {
            return outline;
        }
        if let Some(places) = &places {
            let _ = places.outline.set((outline.clone(), fallback));
        }
        let outline = outline?;
        if kept && !solid_dashes {
            let bytes = size_of::<crate::ClipEntry>() + crate::lru::path_bytes(&outline.0);
            let text = crate::holds_type(group);
            self.clips.insert(key, (group.clone(), Some(outline.clone()), fallback, text, Default::default()), bytes, self.stamp);
        }
        Some(outline)
    }

    /// What the painted bounds of path or compound path `n` are measured with in frame `f`.
    fn painted_with(&mut self, f: &Frame, n: &Node) -> PaintedWith {
        let ppi = doc_raster_ppi(f.symbols.document()).to_bits();
        let brush_art = vectorcraft_brush::has_brush(n).then(|| {
            let at = (effects::stroke::trim_key(), vectorcraft_doc::placed_document::reads_revision());
            (self.raster_inputs(f, n, Reads::of(n)), at)
        });
        PaintedWith { ppi, solid_dashes: f.opts.solid_dashes, brush_art }
    }

    /// The outline that the raster effects of path or compound path `n`, whose geometry effects make `g`
    /// of it, cut to when Rasterize effects draw some of its fills and strokes as images on white: `g`
    /// with the boxes of those images. `paints` and `cache` are as in [`Self::draw_shape_fx_geom`]. `None`
    /// when there is no such image.
    fn row_images_cut(
        &mut self,
        f: &Frame,
        n: &Node,
        paints: &Node,
        (g, rule): (&BezPath, FillRule),
        gctx: &GeomContext,
        cache: Option<&mut FxGeom>,
    ) -> Option<RowImages> {
        if !crate::node_checks::rasterizes_row_on_white(paints) {
            return None;
        }
        let make = || {
            let boxes = row_images(f.symbols, paints, g, gctx, f.opts.solid_dashes);
            (!boxes.is_empty()).then(|| Arc::new(joined(paints, (g.clone(), rule), boxes)))
        };
        let Some(cache) = cache else { return make() };
        let with = self.painted_with(f, n);
        if let Some((was, outline)) = &cache.row_images
            && *was == with
        {
            return outline.clone();
        }
        let outline = make();
        cache.row_images = Some((with, outline.clone()));
        outline
    }

    /// [`Self::draw_shape_fx`] on the effected geometry `g`, with its geometry and bounds cache:
    /// `paints` is `n` with the fills and strokes it paints.
    #[allow(clippy::too_many_arguments)]
    fn draw_shape_fx_geom(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        n: &Node,
        paints: &Node,
        (g, rule): (&BezPath, FillRule),
        mut cached: Option<&mut FxGeom>,
    ) {
        if g.elements().is_empty() {
            return;
        }
        if f.opts.outline {
            self.outline_shape(ctx, f, g, rule);
            return;
        }
        let gctx = GeomContext { doc: Some(f.symbols.document()), source: Some(n), ..GeomContext::of(paints) };
        // `paints` hides the Transform effects that did not move `g`.
        let rfx = effects::raster_effects_of(&paints.appearance.effects, paints.id.0);
        // Document-space reach of the painted geometry (strokes, arrowheads…).
        let outset = n.appearance.outset();
        let reach = drawn_box(g, paints.appearance.painted_strokes().any(dotted)).unwrap_or_default().inflate(outset, outset);
        // Object filters cover paint moved or spread by fill and stroke effects. Rasterize also
        // uses the same painted bounds for its image.
        let stroke = (effects::cuts_to_stroke(n) && cuts_to_outline(&rfx)).then(|| self.stroke_cut(f, n, paints, g)).flatten();
        let images =
            (stroke.is_none() && cuts_to_outline(&rfx)).then(|| self.row_images_cut(f, n, paints, (g, rule), &gctx, cached.as_deref_mut())).flatten();
        let area = images.as_deref().map_or((g, rule), |(area, rule)| (area, *rule));
        // Brush art that the effects cut to is measured with its outline.
        let brush_art = stroke.as_ref().and_then(|cut| cut.brush_art);
        let measure = || match brush_art {
            Some(art) => craft_geom::union_opt(crate::brush_fx::without_brush_art(|| measure_shape_bounds(f.symbols, n)), Some(art)),
            None => measure_shape_bounds(f.symbols, n),
        };
        let drawn = if rfx.is_empty() {
            None
        } else if let Some(cache) = cached.as_deref_mut().filter(|_| keeps_painted_bounds(n)) {
            let with = self.painted_with(f, n);
            match &cache.painted_bounds {
                Some((was, bounds)) if *was == with => *bounds,
                _ => {
                    #[cfg(test)]
                    {
                        self.brushes.measured += usize::from(with.brush_art.is_some() && brush_art.is_none());
                    }
                    let bounds = measure();
                    cache.painted_bounds = Some((with, bounds));
                    bounds
                }
            }
        } else {
            // The places of a stage take them once.
            match self.fx_places.as_ref().filter(|p| std::ptr::eq(&*p.stage, n)) {
                Some(places) => *places.painted.get_or_init(measure),
                None => measure(),
            }
        };
        let bounds = drawn.filter(|_| reads_bounds(&rfx));
        let reach = drawn.map_or(reach, |b| reach.union(b));
        // One of several placements of a path's Rasterize image ([`Self::draw_staged`]).
        let placement = self.fx_placement.take();
        self.fx_placed = None;
        let kept = placement.as_deref();
        let slot = self.fx_place << PLACEMENT_SLOT_SHIFT;
        let loose = stroke.as_ref().is_some_and(|cut| cut.loose);
        let repeats = self.brush_repeats(vectorcraft_brush::has_brush(n), loose, &rfx);
        let content = Content {
            node: n,
            owner: None,
            instance: repeats,
            cache: Some(slot),
            reach,
            object: reach,
            painted: &|| drawn,
            outline: Some(stroke.as_ref().map_or(area, |cut| (&*cut.outline, FillRule::NonZero))),
            letters: None,
            loose,
            bounds,
            kept,
            split: None,
            blend: effects::pixels_blend(n),
            part: StackPart::default(),
        };
        let mut items = cached.map(|cache| &mut cache.items);
        self.raster_fx_repeating(ctx, f, &content, &rfx, &mut |r, c, fr| r.paint_items(c, fr, paints, g, rule, &gctx, items.as_deref_mut()));
        ctx.set_transform(Affine::IDENTITY);
    }

    /// Draw type, an image, a symbol instance or a live object with object-level effects
    /// ([`has_object_fx`]) inside its transparency group: its art (reshaped by the geometry
    /// effects, see [`effects::reshape`]) with the raster effects painted around it as for paths,
    /// the art standing for the object's silhouette.
    pub(crate) fn draw_object_fx(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, cache: bool) {
        if f.opts.outline
            && draws_type_rows(a)
            && let NodeKind::Text(t) = &a.kind
        {
            // Outline view leaves raster effects out: live type, with the hairline of its frame or path.
            let outer = cache.then(|| self.fx_owner.replace(a.clone()));
            self.draw_text(ctx, f, a, t);
            if let Some(outer) = outer {
                self.fx_owner = outer;
            }
            self.stats.drawn += 1;
            return;
        }
        let (opacity, blend) = self.object_composite(f, a);
        if !f.opts.outline && (opacity < 1.0 || blend != vectorcraft_doc::color::BlendMode::Normal || a.isolate) {
            let blends = self.object_blends(f.symbols, a);
            let editor_marks = f.editor_probe.is_some() && !f.neutral_editor_marks && crate::proof::raster_can_hold_editor_marks(f, a);
            let bounds = if blends || editor_marks { self.offscreen_bounds_of(f, a) } else { None };
            let comp = crate::group::Composite { blend, editor_marks, opacity, isolated: a.isolate, blends, bounds, ..Default::default() };
            self.group(ctx, f, comp, &mut |r, c, fr| r.draw_object_fx_art(c, fr, a, cache));
        } else if f.opts.outline {
            // In Outline view, the glyph outlines that effects make of the live type in `a` draw
            // filled, as the type does ([`Self::draw_node`]).
            let outer = self.outline_type_ids.len();
            // A copy whose converted type is marked as such is made, and its art evaluated, again
            // each frame.
            let retagged = outline_type_art(f.symbols, a, &mut self.outline_type_ids);
            let (a, cache) = retagged.as_ref().map_or((a, cache), |r| (r, false));
            self.draw_object_fx_art(ctx, f, a, cache);
            self.outline_type_ids.truncate(outer);
        } else {
            self.draw_object_fx_art(ctx, f, a, cache);
        }
        self.stats.drawn += 1;
    }

    /// What [`Self::draw_object_fx`] draws inside the object's transparency group.
    fn draw_object_fx_art(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, cache: bool) {
        // A placed document whose effects make no art of their own (raster effects and color
        // adjustments, which Outline mode does not draw) shows its box crossed as without effects
        // ([`Self::draw_placed`]). Effects that change geometry (plug-in effects among them,
        // [`effects::is_geometry`]), 3D and Pathfinder make art from the crossed box, which the
        // frame gives as the placed document's art ([`Self::cross_placed`]), and that art is drawn;
        // Crop Marks and Vector Halftone draw the placed document itself among their art.
        if let NodeKind::PlacedDocument(p) = &a.kind
            && self.crosses_placed(f)
            && !effects::has_geometry(&a.appearance.effects)
            && !effects::has_revolve(a)
            && !effects::has_solid(a)
            && !effects::has_pathfinder(a)
            && !effects::has_crop_marks(a)
            && !effects::has_vector_bevel(a)
            && !effects::addons::halftone::has_halftone(a)
        {
            return self.draw_crossed_placed(ctx, f, p);
        }
        if shown_symbol(f.symbols, a).is_some_and(|art| self.is_in_symbol_art(art)) {
            return;
        }
        let charged = matches!(a.kind, NodeKind::SymbolInstance { .. }) && self.fx_stage_instance == Some(a.id);
        // Charge a symbol instance once for all the places its image is drawn in, and for all the
        // shadows and glows around them. Without room for it, neither it nor they are drawn.
        if !charged && !self.charge_fx_instance(f.symbols, a) {
            return;
        }
        // A path whose Transform effects after its Rasterize effect hold options that reach its
        // fills and strokes: its image moves with them as for any other path, and raster effects
        // after those paint around the image.
        if !f.opts.outline
            && let Some((group, kept)) = self.placed_group_of(a, cache.then(|| a.clone()))
        {
            let previous = self.fx_stage_instance;
            if matches!(a.kind, NodeKind::SymbolInstance { .. }) {
                self.fx_stage_instance = Some(a.id);
            }
            self.draw_placed_group(ctx, f, &group, kept);
            self.fx_stage_instance = previous;
            return;
        }
        if !f.opts.outline
            && let NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } = &a.kind
            && let Some(stage) = self.rasterize_stage_of(f, a, cache.then(|| a.clone()))
            && let Some(bp) = node_bezpath(a)
        {
            return self.draw_staged(ctx, f, stage, Some((&bp, *rule)));
        }
        if !f.opts.outline && self.draw_staged_object(ctx, f, a, cache) {
            return;
        }
        self.draw_fx_group(ctx, f, a, cache, FxDraw::Object);
    }

    /// The art of `a` and the raster effects around it ([`Self::draw_object_fx_art`]). `draws` tells
    /// what `a` is.
    fn draw_fx_group(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, cache: bool, draws: FxDraw) {
        // One of several placements of the image that the Rasterize effect of a group, of type, of an
        // image or of a symbol instance makes ([`Self::draw_placed_group`], [`Self::draw_staged_art`]). What a group holds
        // is not one of them, but holds the images that they share.
        let (image, inside) = (self.fx_placement.take(), self.fx_placed.take());
        let images = match draws {
            FxDraw::Object => None,
            FxDraw::Stage => Some(GroupImages { image, inside: None, group: false }),
            // The images that placements share are those of one member.
            FxDraw::Group => Some(GroupImages { image, inside: inside.filter(|_| a.children().is_some_and(|c| c.len() == 1)), group: true }),
        };
        let places = self.fx_places.clone().filter(|p| p.holds(a) || p.is_unkept_stage(a));
        let art = match &places {
            Some(places) => places.shared_art(|| self.group_art(f, a, cache, None)),
            None => self.group_art(f, a, cache, None),
        };
        self.with_placed_resources(f, a, |r, f| r.draw_made_fx_art(ctx, f, a, cache, &art, images));
        self.ask_for_placed_files(f, a, std::slice::from_ref(&art));
    }

    /// The art of `a` that [`Self::draw_fx_group`] draws in frame `f`, in the inks of the visible
    /// plates where they change it. With `snap`, `a` is type drawn as its outlines
    /// ([`draws_type_rows`]) with its glyphs on whole pixels of that view
    /// ([`effects::TypeRowLayout::snap`]), and the art is not kept.
    fn group_art(&mut self, f: &Frame, a: &Arc<Node>, cache: bool, snap: Option<Affine>) -> Arc<Node> {
        let cache = cache && snap.is_none();
        let separations = f.opts.proof.as_ref().filter(|proof| proof.separations.is_some());
        let key = Arc::as_ptr(a) as usize;
        let previous = (cache && separations.is_some()).then(|| self.fx_arts.get(&key, self.stamp).map(|entry| entry.1.clone())).flatten();
        let whole_color = separations.is_some() && draws_from_whole_color(effects::outer_effects(a));
        let (symbols, three_d) = self.group_art_symbols(f, a, cache, separations.is_some(), whole_color);
        let type_rows = draws_type_rows(a);
        let mut art = match snap {
            Some(_) => self.make_fx_art_with(symbols, a, true, Some(effects::TypeRowLayout { ink_links: false, snap })),
            None => self.fx_art(symbols, a, cache),
        };
        // The dots of Vector Halftone, the facets of Vector Bevel and the crop marks around the whole
        // object are drawn as they are, in the object's own inks, so the visible plates map them here.
        // The marks that copies carry go through the effects listed after the copies, as the copies do.
        let drafted = effects::has_outer_crop_marks(a) || effects::addons::halftone::has_halftone(a) || effects::has_vector_bevel(a);
        if let Some(proof) = separations
            && (!whole_color || drafted)
            && previous.as_ref().is_none_or(|previous| !Arc::ptr_eq(previous, &art))
        {
            // Outlined type generates its glyph colors from the source inks. Separate the
            // resulting art once, with the generated colors and the original paints together. Art
            // with 3D shading was made from the source inks already.
            let instance = matches!(a.kind, NodeKind::SymbolInstance { .. });
            let source = f.unseparated.filter(|_| !three_d && (type_rows || instance)).and_then(|symbols| {
                let source = f.unseparated_node(a.id)?;
                let original = if type_rows { crate::renderer::type_with_source_paints(a, source)? } else { source.clone() };
                Some((symbols, original))
            });
            let (made, warnings) = FxArtWarnings::capture(|| match source {
                Some((symbols, source)) => {
                    let rows = type_rows.then_some(effects::TypeRowLayout { ink_links: true, snap });
                    let original = self.make_fx_art_with(symbols, &Arc::new(source_of_drawn(a, source)), true, rows);
                    crate::proof::generated_colors(symbols.document(), f.opts, &original)
                }
                None if three_d => self.separate_group_three_d(f, symbols, a, &art),
                None if draws_from_whole_color(&a.appearance.effects) => crate::proof::generated_colors(f.doc, f.opts, &art),
                None if matches!(a.kind, NodeKind::PlacedDocument(_)) => {
                    // Geometry expands a placed read in the file's original inks. Its spot
                    // swatches are available in the mounted document, as they were during expansion.
                    let mounted = symbols.placed_resources();
                    crate::proof::generated_colors(mounted.as_deref().unwrap_or(f.doc), f.opts, &art)
                }
                None => crate::proof::generated_black(f.doc, proof, &art),
            });
            if !Arc::ptr_eq(&made, &art) {
                if let Some((_, bounds)) = self.three_d_bounds.remove(&(Arc::as_ptr(&art) as usize)) {
                    self.three_d_bounds.insert(Arc::as_ptr(&made) as usize, (Arc::downgrade(&made), bounds));
                }
                if let Some(drawn) = self.effects_around(&art).map(<[_]>::to_vec) {
                    self.drawn_effects.insert(Arc::as_ptr(&made) as usize, (Arc::downgrade(&made), drawn));
                }
                if cache
                    && !effects::render_allowance::refused()
                    && let Some((node, _, found, original_warnings)) =
                        self.fx_arts.get(&key, self.stamp).filter(|entry| Arc::ptr_eq(&entry.0, a) && Arc::ptr_eq(&entry.1, &art)).cloned()
                {
                    let warnings = original_warnings.combine(warnings);
                    if !warnings.placement_work {
                        let entry = (node, made.clone(), found, warnings);
                        self.fx_arts.insert(key, entry, crate::lru::node_bytes(&made), self.stamp);
                    } else {
                        // Do not leave unseparated art that a later draw would
                        // mistake for an already converted cache hit.
                        self.fx_arts.remove(&key);
                    }
                }
                art = made;
            }
        }
        art
    }

    /// Choose the source colors for effects that separate their generated art.
    fn group_art_symbols<'a>(
        &mut self,
        f: &Frame<'a>,
        a: &Arc<Node>,
        cache: bool,
        separates: bool,
        whole_color: bool,
    ) -> (&'a SymbolBoxes<'a>, bool) {
        if whole_color {
            (f.bitmap_source.unwrap_or(f.symbols), false)
        } else if separates && self.separates_art(f, a, cache) {
            (f.unseparated.unwrap_or(f.symbols), true)
        } else {
            (f.symbols, false)
        }
    }

    /// Separate the shading of generated 3D art with the document's inks.
    fn separate_group_three_d(&mut self, f: &Frame, symbols: &SymbolBoxes, a: &Arc<Node>, art: &Arc<Node>) -> Arc<Node> {
        let placed = crate::placed_document::shown_resources(symbols, a);
        let doc = placed.as_deref().unwrap_or(f.doc);
        let discard_white = vectorcraft_doc::overprint::DiscardWhite::of(doc);
        let inputs = (std::ptr::eq(doc, f.doc) && HeldThreeD::of(art).reads_definitions()).then(|| self.doc_inputs(doc));
        let definitions = inputs.as_ref().map(|inputs| inputs.three_d(doc));
        crate::proof::generated_three_d(doc, &discard_white, f.opts, art, true, definitions)
    }

    /// Draws `art`, what [`Self::draw_fx_group`] made of `a`, with the object's raster effects. With
    /// `placed`, `a` is a [`effects::placed_image_group`], or type, an image or a symbol instance in one
    /// of the places of its image.
    fn draw_made_fx_art(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, cache: bool, art: &Arc<Node>, placed: Option<GroupImages>) {
        // Restore COLR foregrounds from source paints after the same live adjustments,
        // including adjustments inherited from a containing group or symbol instance.
        let original = f.unseparated.and_then(|symbols| {
            let doc = symbols.document();
            let source = f.unseparated_node(a.id)?;
            let outer = if matches!(source.kind, NodeKind::SymbolInstance { .. }) { source.appearance.effects.clone() } else { vec![] };
            let source = match &source.kind {
                NodeKind::SymbolInstance { symbol, .. } => {
                    let definition = f.source_symbol(symbol)?;
                    crate::brush_fx::instance_art(&definition.art, source)
                }
                _ => source.clone(),
            };
            effects::adjust(&source, &outer, &|name| effects::addons::duotone::swatch_kind(doc, name), &mut |_, _, _| None, &|key| {
                doc.images.contains_key(key)
            })
        });
        let source = original.as_ref().map(crate::frame::SourceArt::new);
        let frame = Frame { unseparated_art: source.as_ref().map(|art| art as &dyn crate::frame::SourceNodes).or(f.unseparated_art), ..*f };
        let (made_in, f) = (f, &frame);
        // Art the cache did not keep is made again in the next frame.
        let kept = cache && self.fx_arts.get(&(Arc::as_ptr(a) as usize), self.stamp).is_some_and(|e| Arc::ptr_eq(&e.1, art));
        let outer = self.made_again;
        self.made_again = outer || !kept;
        // With Crop Marks around it, the object inside the art paints its own raster effects;
        // Vector Halftone samples them with the object. The copies of a Transform effect that carry
        // the raster effects listed before it paint those themselves.
        let rfx = if effects::has_outer_crop_marks(a) || effects::addons::halftone::has_halftone(a) {
            vec![]
        } else {
            effects::raster_effects_of(self.effects_around(art).unwrap_or_else(|| effects::outer_effects(a)), a.id.0)
        };
        // Feather, Inner Glow and Rasterize with Create Clipping Mask clip to the art's outline.
        let clipped = cuts_to_outline(&rfx);
        // Around the images that a [`effects::placed_image_group`] places, they clip to the outline
        // of those images.
        let group = placed.as_ref().is_some_and(|images| images.group);
        let region_start = self.placed_expanded.snapshot();
        let region_sampling = placement_sampling_mark();
        let measured = group.then(|| self.placed_reach(f, a, cache, clipped));
        // The pixel filters go by the art without its members that paint nothing.
        let filters = rfx.iter().any(|fx| matches!(fx, RasterFx::Pixel(_)));
        let shown = filters.then(|| without_idle(f.symbols, art)).flatten();
        let shown = shown.as_ref().unwrap_or(art);
        let placing: &Node = if centers_on_all(&rfx) { art } else { shown };
        let (reach, outline) = match &measured {
            Some((reach, _, outline)) => (*reach, outline.clone()),
            None => (art_room(f.symbols, a, art, placing), None),
        };
        let GroupImages { image, inside, .. } = placed.unwrap_or_default();
        match reach {
            Some(reach) if !f.opts.outline && !rfx.is_empty() => {
                let region = outline.or_else(|| clipped.then(|| self.painted_region(f, art, None)).flatten());
                // A 3D effect's art is in hand: Rasterize and De-Interlace take its bounds, measured once
                // while it is kept, without building it again.
                let rasterizes = rfx.iter().any(|x| matches!(x, RasterFx::Rasterize(_)));
                let bounded = reads_bounds(&rfx);
                // The image leaves out the guides and template layers that the frame does.
                let undrawn = ViewItems::left_out(f.opts);
                let bounds = if let Some((_, bounds, _)) = &measured {
                    bounds.filter(|_| bounded)
                } else if bounded && holds_view_items(f.symbols, a, undrawn) {
                    let Some(b) = self.shown_bounds_with_brush_art(f, a, art, undrawn, cache) else {
                        // The frame draws none of the art: there is no image to make over it.
                        self.draw_after_region_measurement(region_start, region_sampling, |r| r.draw_snapped_fx_art(ctx, (made_in, f), a, art));
                        self.made_again = outer;
                        return;
                    };
                    Some(b)
                } else {
                    match bounded.then(|| self.three_d_art_bounds(f.symbols, art)).flatten() {
                        Some(b) => b,
                        // Finding the area that inverted dots fill unites the outlines of the art, so the
                        // box is kept from frame to frame.
                        None if bounded && holds_view_items(f.symbols, a, ViewItems::EXPORT) => {
                            self.shown_bounds_with_brush_art(f, a, art, undrawn, cache)
                        }
                        None => bounded.then(|| self.image_bounds(f, a, cache)).flatten(),
                    }
                };
                // A symbol's art can change while the instance doesn't: no cached shadows, nor any of
                // the group that an image of an instance is placed in.
                let shows_symbol = matches!(a.kind, NodeKind::SymbolInstance { .. }) || (group && crate::node_checks::holds_instance(a));
                let cache = (cache && !shows_symbol).then_some(self.fx_place << PLACEMENT_SLOT_SHIFT);
                // These bounds hold the brush art already, and so does the reach of placed images.
                let reach = match bounds {
                    Some(b) => reach.union(b),
                    None if measured.is_some() => reach,
                    None => with_brush_art(f.symbols, placing, reach),
                };
                let repeats = self.symbol_repeats(f.symbols, a, &rfx);
                let seen = std::cell::Cell::new(None);
                let content = Content {
                    node: a,
                    owner: Some(a),
                    instance: repeats,
                    cache,
                    reach,
                    object: reach,
                    painted: &|| if measured.is_some() { None } else { painted_box(f.symbols, shown) },
                    outline: region.as_deref().map(|r| (&r.0, r.1)),
                    letters: (!group).then_some(Letters { art: letters_art(a, art), grid: None, seen: &seen }),
                    loose: false,
                    bounds,
                    kept: image.as_deref().filter(|_| rasterizes),
                    split: None,
                    blend: effects::pixels_blend(a),
                    part: StackPart::default(),
                };
                let outer_casting = std::mem::replace(&mut self.fx_casting, false);
                self.draw_after_region_measurement(region_start, region_sampling, |r| {
                    r.raster_fx_repeating(ctx, f, &content, &rfx, &mut |r, c, fr| {
                        r.fx_placed = inside.clone();
                        r.draw_snapped_fx_art(c, (made_in, fr), a, art);
                        r.fx_placed = None;
                    });
                });
                self.fx_casting = outer_casting;
                self.keep_letters_grid(a, (f.view, f.opts.anti_alias), seen.get());
                self.keep_member_grids(a, seen.get().map_or(f.view, |(view, _)| view));
                ctx.set_transform(Affine::IDENTITY);
            }
            _ => self.draw_after_region_measurement(region_start, region_sampling, |r| r.draw_snapped_fx_art(ctx, (made_in, f), a, art)),
        }
        self.made_again = outer;
    }

    /// Outlining live art, e.g. a group's child Vector Halftone, may actually
    /// sample its placed documents. The subsequent picture repeats that same
    /// work; preserve siblings' visits and charge the union of both draws.
    fn draw_after_region_measurement<T>(&mut self, start: Expansions, sampling: (u64, u64), draw: impl FnOnce(&mut Self) -> T) -> T {
        if placement_sampling_mark() == sampling {
            drop(start);
            return draw(self);
        }
        let measured = self.placed_expanded.snapshot();
        self.placed_expanded.replay_from(&start);
        drop(start);
        let result = draw(self);
        self.placed_expanded.finish_repeat(&measured);
        result
    }

    /// [`Self::draw_fx_art`] in the frame `f`, the page or an image that an effect of `a` makes. For
    /// type drawn as its outlines ([`draws_type_rows`]) in a frame that snaps type to whole pixels, the
    /// outlines are made again for the pixels of `f`, from the inks of `made_in`, the frame that `art`
    /// was made for.
    fn draw_snapped_fx_art(&mut self, ctx: &mut RenderContext, (made_in, f): (&Frame, &Frame), a: &Arc<Node>, art: &Arc<Node>) {
        let snap = snaps_type_rows(a, (f.view, f.opts.anti_alias)).then_some(f.view);
        if snap.is_none() {
            return self.drawing_made_art(|r| r.draw_fx_art(ctx, f, a, art));
        }
        let art = self.group_art(made_in, a, false, snap);
        let outer = std::mem::replace(&mut self.made_again, true);
        self.drawing_made_art(|r| r.draw_fx_art(ctx, f, a, &art));
        self.made_again = outer;
    }

    /// Whether the frame has room for the art of `a` when it is a symbol instance, charged to the
    /// frame's symbol budget as an instance without effects is (`draw_node`): an instance whose
    /// effects reshape its art draws through here, and nested instances would otherwise expand
    /// without a limit. Art placed through the symbol's 9-slice guides
    /// ([`vectorcraft_doc::Document::place_symbol_art`]) is charged by the most objects placing it
    /// can make ([`vectorcraft_doc::NineSliceMap::most_placed`]), since the art made for the
    /// instance ([`Self::fx_art`]) does not tell how many it holds. True for any other object.
    pub(crate) fn charge_fx_instance(&mut self, symbols: &SymbolBoxes, a: &Node) -> bool {
        fx_instance_objects(symbols, a).is_none_or(|count| self.charge_fx_objects(count))
    }

    /// Whether the frame has room for `count` objects of a symbol instance, which are charged to its
    /// symbol budget.
    fn charge_fx_objects(&mut self, count: u64) -> bool {
        let mut used = self.symbol_nodes;
        let room = vectorcraft_doc::charge_symbol_art(&mut used, count, || ((), count)).is_some();
        if room {
            self.note_symbols_admitted(count);
        } else {
            self.note_symbol_left_out();
        }
        self.symbol_nodes = used;
        room
    }

    /// The draws of `a` that the shadows and glows in `rfx` repeat ([`Self::draw_symbol_repeat`]).
    /// Returns `None` when none of them draws `a` again ([`effects::draws_art_again`]): an Inner Glow
    /// that follows the outline of `a` draws none of its symbols. The draws share a symbol charge within [`MAX_REPEAT_LEVELS`]
    /// nested objects, also when `a` is in the art of a symbol that another such object shows. Each
    /// level doubles the draws that share a charge.
    pub(super) fn symbol_repeats(&self, symbols: &SymbolBoxes, a: &Node, rfx: &[RasterFx]) -> Option<SymbolRepeats> {
        if !effects::draws_art_again(rfx) {
            return None;
        }
        // The group of a placed image has the id of the instance, which is a piece of it.
        let staged = || {
            let members = a.children().filter(|_| self.fx_stage_instance == Some(a.id))?;
            members.iter().find(|n| effects::is_piece_of(a, n))
        };
        Some(self.repeats_of(fx_instance_objects(symbols, a).or_else(|| fx_instance_objects(symbols, staged()?)).unwrap_or(0)))
    }

    /// [`Self::symbol_repeats`] for a path or one of its fills and strokes, whose brush art can show
    /// symbols when it is `brushed`. An Inner Glow also draws `loose` content again ([`Content::loose`]).
    pub(super) fn brush_repeats(&self, brushed: bool, loose: bool, rfx: &[RasterFx]) -> Option<SymbolRepeats> {
        let glows = || rfx.iter().any(|fx| matches!(fx, RasterFx::InnerGlow { opacity, .. } if *opacity > 0.0));
        (brushed && (effects::draws_art_again(rfx) || (loose && glows()))).then(|| self.repeats_of(0))
    }

    /// The repeated draws, from the current totals on, of an object with `own` objects of a symbol instance.
    fn repeats_of(&self, own: u64) -> SymbolRepeats {
        let once = self.repeat_levels < MAX_REPEAT_LEVELS;
        let nested = once && self.repeat_levels > 0;
        SymbolRepeats { once, nested, own, start: self.symbol_nodes, in_band: self.rasterize_band.is_some() }
    }

    /// [`Self::raster_fx`] with the draws of `paint` sharing the charge of [`Content::instance`]
    /// ([`Self::draw_symbol_repeat`]), when there is one.
    pub(super) fn raster_fx_repeating(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        content: &Content,
        rfx: &[RasterFx],
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        let Some(repeats) = content.instance else {
            return self.raster_fx(ctx, f, content, rfx, rfx.len() == 1, paint);
        };
        let outer_charge = std::mem::take(&mut self.repeat_charge);
        let outer_casting = std::mem::replace(&mut self.fx_casting, false);
        self.raster_fx(ctx, f, content, rfx, rfx.len() == 1, &mut |r, c, fr| r.draw_symbol_repeat(&repeats, |r| paint(r, c, fr)));
        self.fx_casting = outer_casting;
        if repeats.once {
            let charge = self.repeat_charge.most.saturating_add(self.repeat_charge.past_limit);
            self.symbol_nodes = self.symbol_nodes.min(repeats.start.saturating_add(charge));
        }
        self.repeat_charge = outer_charge;
    }

    /// Run `draw`, one of `repeats`: the object itself, or, while [`Self::fx_casting`], its art again for a
    /// shadow or glow. The own objects of an instance are charged before the first of them. What a shadow
    /// or glow draws is counted in [`Self::repeat_symbol_nodes`], also in the bands of a Rasterize image.
    /// One without room there is charged to the frame as other art is, and leaves out what does not fit.
    /// With [`SymbolRepeats::nested`] it shows no symbols instead, since every level could spend the
    /// room of the frame twice.
    ///
    /// With [`SymbolRepeats::once`], the other draws start from the symbol total before the first of
    /// them: they all find the same room for symbols, and the frame is charged for the one that takes
    /// the most. Draws culled to different areas, as the one an offset shadow is cast by, can each hold
    /// a symbol that the others leave out.
    fn draw_symbol_repeat(&mut self, repeats: &SymbolRepeats, draw: impl FnOnce(&mut Self)) {
        let casting = self.fx_casting;
        if !repeats.once && (!casting || repeats.own == 0) {
            draw(self);
            return;
        }
        let past_limit = casting && self.passes_repeat_limit(repeats);
        let now = self.symbol_nodes;
        let outer = self.repeat_levels;
        self.repeat_levels += usize::from(repeats.once);
        let counted = self.repeat_symbol_nodes;
        if casting && !past_limit {
            self.hold_symbol_repeat(repeats.own);
        }
        if past_limit && repeats.nested {
            self.draw_without_symbol_room(repeats.own, draw);
        } else if past_limit {
            if self.charge_fx_objects(repeats.own) {
                draw(self);
            }
            self.charge_repeat_past_limit(self.symbol_nodes.saturating_sub(now));
        } else if repeats.once {
            self.symbol_nodes = repeats.start;
            draw(self);
            let drawn = self.symbol_nodes.saturating_sub(repeats.start);
            if casting {
                self.count_symbol_repeat(counted, drawn);
            }
            self.repeat_charge.most = self.repeat_charge.most.max(drawn);
            // The bands of an image are limited by what each of them draws ([`Self::rasterize_bands`]).
            let bands = self.rasterize_band.is_some() && !repeats.in_band;
            // The visible draw is never left out, so with the casts charged to the frame it can take the
            // last of the room and more.
            self.symbol_nodes = if bands { now.saturating_add(drawn) } else { self.repeat_charge.frame_symbols(repeats.start, now) };
        } else {
            draw(self);
        }
        self.repeat_levels = outer;
    }

    /// Makes the 3D effects' rendered images at Low quality from now on when `draft` is set
    /// ([`crate::RenderOptions::three_d_draft`]), else at the quality each effect holds. When that
    /// changes, the art and the bounds kept for objects whose content reads 3D effects
    /// ([`Reads::three_d`]) are let go and made again when they are next drawn. Their shadow, glow and
    /// filtered rasters are made again too, since their inputs hold the option ([`Reads::three_d`]).
    pub(crate) fn draft_three_d(&mut self, draft: bool) {
        if std::mem::replace(&mut self.three_d_draft, draft) == draft {
            return;
        }
        self.geom.retain(|_, e| !Reads::of(&e.node).three_d);
        self.forget_wide_layers(|n| Reads::of(n).three_d);
        self.fx_arts.retain(|e| !Reads::of(&e.0).three_d);
        self.shown_bounds.retain(|_, e| e.0.upgrade().is_some_and(|n| !Reads::of(&n).three_d));
        let mut freed = 0;
        self.measured.retain(|_, m| {
            let held = Reads::of(&m.0).three_d;
            if held {
                freed += crate::lru::node_bytes(&m.1);
            }
            !held
        });
        self.measured_bytes = self.measured_bytes.saturating_sub(freed);
    }

    /// The art [`Self::draw_object_fx`] draws for `a` (cached by `Arc` identity when `cache`):
    /// reshaped by its geometry effects, else type, images and paths as themselves and the others
    /// as their evaluated art (groups and layers: [`effects::evaluate_container`], keeping their
    /// knockout setting), recoloured by the colour adjustments in it ([`Self::adjusted_art`]),
    /// which an object inside crop marks of its own ([`effects::crop_marks_art`]) keeps instead;
    /// without the object's transparency and effects (a path keeps its geometry effects). Art that
    /// is made from live objects it evaluated ([`evaluates_live`]), or from type, symbol art or
    /// colors shaded through the color settings ([`reads_outside`]), is kept only while what it
    /// reads from outside `a` stays the same ([`Self::fx_art_found`]).
    pub(crate) fn fx_art(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, cache: bool) -> Arc<Node> {
        let key = Arc::as_ptr(a) as usize;
        let mut kept = None;
        if cache
            && let Some((node, art, found, warnings)) = self.fx_arts.get(&key, self.stamp)
            && Arc::ptr_eq(node, a)
        {
            match found {
                None => {
                    warnings.replay();
                    return art.clone();
                }
                Some(was) => kept = Some((art.clone(), was.0, warnings.clone())),
            }
        }
        let found = (kept.is_some() || (cache && (evaluates_live(a) || reads_outside(a)))).then(|| self.fx_art_found(symbols, a));
        if let Some((art, was, warnings)) = kept
            && found.as_ref().is_some_and(|f| f.0 == was)
        {
            warnings.replay();
            return art;
        }
        // Made to measure it ([`Self::measured_fx_art`]): taken out, and kept in `fx_arts` from now
        // on if made from what it reads now, else made again.
        let measured = self.measured.remove(&key).and_then(|m| {
            self.measured_bytes = self.measured_bytes.saturating_sub(crate::lru::node_bytes(&m.1));
            (Arc::ptr_eq(&m.0, a) && m.3.held_in_frame()).then_some((m.1, m.2, m.3))
        });
        let previews = crate::placed_document::stand_ins();
        let refused = crate::placed_document::refused_placed_expansions();
        let (art, warnings) = match measured {
            Some((art, was, warnings)) => {
                let now = match &found {
                    Some(f) => Some(f.0),
                    None => self.outside_key(symbols, a),
                };
                if was == now {
                    warnings.replay();
                    (art, warnings)
                } else {
                    FxArtWarnings::capture(|| self.make_fx_art(symbols, a, now.is_none()))
                }
            }
            None => FxArtWarnings::capture(|| self.make_fx_art(symbols, a, found.is_none())),
        };
        // Art sampled from a pending preview or a frame-dependent placement refusal
        // must not replace the complete art in later draws.
        if cache
            && !warnings.placement_work
            && !effects::render_allowance::refused()
            && crate::placed_document::stand_ins() == previews
            && crate::placed_document::refused_placed_expansions() == refused
        {
            let bytes = crate::lru::node_bytes(&art);
            self.fx_arts.insert(key, (a.clone(), art.clone(), found, warnings), bytes, self.stamp);
        }
        art
    }

    /// The art [`Self::fx_art`] draws for `a`, to measure it: the art kept for it, else made now and
    /// held until the frame ends ([`Renderer::measured`]), for [`Self::fx_art`] to keep if `a` is
    /// drawn. What is measured but never drawn (culled, off the view) is let go, and isn't kept in
    /// place of what is drawn.
    pub(crate) fn measured_fx_art(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Arc<Node> {
        let key = Arc::as_ptr(a) as usize;
        if let Some((node, art, found, warnings)) = self.fx_arts.get(&key, self.stamp)
            && Arc::ptr_eq(node, a)
        {
            let (art, was) = (art.clone(), found.as_ref().map(|f| f.0));
            let warnings = warnings.clone();
            if was.is_none_or(|was| self.fx_art_found(symbols, a).0 == was) {
                warnings.replay();
                return art;
            }
        }
        let now = self.outside_key(symbols, a);
        if let Some((node, art, was, warnings)) = self.measured.get(&key)
            && Arc::ptr_eq(node, a)
            && *was == now
            && warnings.held_in_frame()
        {
            warnings.replay();
            return art.clone();
        }
        let previews = crate::placed_document::stand_ins();
        let refused = crate::placed_document::refused_placed_expansions();
        let (art, mut warnings) = FxArtWarnings::capture(|| self.make_fx_art(symbols, a, now.is_none()));
        // Art held for an object before (made from what it read then) gives way.
        if let Some(old) = self.measured.remove(&key) {
            self.measured_bytes = self.measured_bytes.saturating_sub(crate::lru::node_bytes(&old.1));
        }
        let bytes = crate::lru::node_bytes(&art);
        // Within a budget: past it, what is measured is made again to draw it. So is art sampled from
        // the preview of a file that is being read or made with a placement refusal.
        if self.measured_bytes + bytes <= self.measured_budget
            && !effects::render_allowance::refused()
            && crate::placed_document::stand_ins() == previews
            && crate::placed_document::refused_placed_expansions() == refused
            && warnings.keep_measured()
        {
            self.measured_bytes += bytes;
            self.measured.insert(key, (a.clone(), art.clone(), now, warnings));
        }
        art
    }

    /// The raster effects drawn around `art`, art [`Self::fx_art`] made with one of its object's
    /// Transform effects left out, or of a 3D effect whose copies carry the object's raster effects
    /// ([`effects::finish_solids`], [`Renderer::drawn_effects`]); `None` for any other art, which
    /// has its object's own ([`effects::outer_effects`]).
    pub(crate) fn effects_around(&self, art: &Arc<Node>) -> Option<&[vectorcraft_doc::Effect]> {
        let (held, drawn) = self.drawn_effects.get(&(Arc::as_ptr(art) as usize))?;
        std::ptr::eq(held.as_ptr(), Arc::as_ptr(art)).then_some(drawn.as_slice())
    }

    /// The bounds of `art`, art [`Self::fx_art`] made for an object, when it is a 3D effect's art
    /// ([`super::three_d_art_bounds`]), measured once while it is kept; `None` for any other art.
    pub(crate) fn three_d_art_bounds(&mut self, symbols: &SymbolBoxes, art: &Arc<Node>) -> Option<Option<Rect>> {
        let key = Arc::as_ptr(art) as usize;
        // Raster effects in the art spread by the resolution; brushed strokes in it draw from the
        // brushes.
        let at = (super::raster::doc_raster_ppi(symbols.document()).to_bits(), self.brushes.library_key(symbols.document(), self.stamp));
        let (kept, measured) =
            self.three_d_bounds.get(&key).filter(|e| std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(art))).map(|e| (true, e.1.filter(|m| m.0 == at)))?;
        if let (true, Some((_, b))) = (kept, measured) {
            return Some(b);
        }
        let b = super::three_d_art_bounds(symbols, art);
        if !effects::render_allowance::refused() {
            self.three_d_bounds.insert(key, (Arc::downgrade(art), Some((at, b))));
        }
        Some(b)
    }

    /// The bounds of the Rasterize image of `a` ([`rasterize_bounds`]), or with `shown` those of the
    /// image without these view items: the box given with them, the brush art in `a` without them
    /// ([`brush_art_bounds_before_raster_without`]) and the room for letters
    /// ([`effects::with_letters_room`]). With `cache`, they are measured once while `a` is kept and what
    /// its raster and its art read from outside it ([`Self::raster_inputs`], [`Self::outside_found`])
    /// stays the same and no placed file is read.
    fn rasterize_bounds(&mut self, f: &Frame, a: &Arc<Node>, shown: Option<(ViewItems, Option<Rect>)>, cache: bool) -> Option<Rect> {
        let symbols = f.symbols;
        let measure = || match shown {
            Some((items, shown)) => shown_image_bounds(symbols, a, items, shown),
            None => rasterize_bounds(symbols, a),
        };
        if !cache {
            return measure();
        }
        let ptr = Arc::as_ptr(a) as usize;
        let key = crate::RasterizeKey {
            shown,
            mode: crate::placed_document::LayerMode::now(),
            inputs: self.raster_inputs(f, a, Reads::of(a)),
            // The key of what the art reads holds the files placed in it, not those placed in them.
            at: (effects::stroke::trim_key(), vectorcraft_doc::placed_document::reads_revision()),
            found: self.outside_found(symbols, a),
        };
        if let Some((_, _, b)) = self.rasterize_bounds.get(&ptr).filter(|e| std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(a)) && e.1 == key) {
            return *b;
        }
        let b = measure();
        if !effects::render_allowance::refused() {
            self.rasterize_bounds.insert(ptr, (Arc::downgrade(a), key, b));
        }
        b
    }

    /// The bounds of the Rasterize image of `a` ([`Self::rasterize_bounds`]), measured once for all the
    /// places of a stage that is not kept across frames ([`Self::draw_staged`]).
    fn image_bounds(&mut self, f: &Frame, a: &Arc<Node>, cache: bool) -> Option<Rect> {
        match self.places_of(a) {
            Some(places) => *places.painted.get_or_init(|| rasterize_bounds(f.symbols, a)),
            None => self.rasterize_bounds(f, a, None, cache),
        }
    }

    /// [`Self::shown_bounds`] of `a` with the brush art of the objects in it and the room for its
    /// letters. The bounds of the art of a 3D effect hold the brush art already.
    fn shown_bounds_with_brush_art(&mut self, f: &Frame, a: &Arc<Node>, art: &Arc<Node>, items: ViewItems, cache: bool) -> Option<Rect> {
        let shown = self.shown_bounds(f.symbols, a, art, items, cache);
        if self.holds_three_d_art(art) {
            return shown;
        }
        self.rasterize_bounds(f, a, Some((items, shown)), cache)
    }

    /// Is `art`, made by [`Self::fx_art`], the art of a 3D effect?
    fn holds_three_d_art(&self, art: &Arc<Node>) -> bool {
        self.three_d_bounds.get(&(Arc::as_ptr(art) as usize)).is_some_and(|e| std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(art)))
    }

    /// The bounds of what `a` draws without the view `items` in it, which its frame leaves out
    /// ([`bare_bounds_without`]), measured on `art`, the art [`Self::fx_art`] made for it, when that
    /// is a 3D effect's. With `cache`, measured once while `a` is held and what it reads stays the same.
    pub(super) fn shown_bounds(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, art: &Arc<Node>, items: ViewItems, cache: bool) -> Option<Rect> {
        let at = (super::raster::doc_raster_ppi(symbols.document()).to_bits(), self.brushes.library_key(symbols.document(), self.stamp));
        let key = crate::ShownKey { items, mode: crate::placed_document::LayerMode::now(), at, outside: self.outside_key(symbols, a) };
        let ptr = Arc::as_ptr(a) as usize;
        if cache && let Some((_, _, b)) = self.shown_bounds.get(&ptr).filter(|e| std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(a)) && e.1 == key) {
            return *b;
        }
        #[cfg(test)]
        {
            self.shown_measured += 1;
        }
        let b = if self.holds_three_d_art(art) {
            three_d_art_bounds_without(symbols, art, items)
        } else {
            // The image is as large as this box with its brush art: see [`rasterize_bounds`].
            bare_bounds_without(symbols, a, items)
        };
        if cache && !effects::render_allowance::refused() {
            if self.shown_bounds.len() >= (2 * self.shown_kept).max(1024) {
                self.shown_bounds.retain(|_, e| e.0.strong_count() > 0);
                self.shown_kept = self.shown_bounds.len();
                #[cfg(test)]
                {
                    self.shown_sweeps += 1;
                }
            }
            self.shown_bounds.insert(ptr, (Arc::downgrade(a), key, b));
        }
        b
    }

    /// The inputs to effect art, including the brush libraries sampled by Vector Halftone.
    fn fx_art_found(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> crate::live::Found {
        let mut found = self.live_found(symbols, a);
        if effects::addons::halftone::has_halftone(a) {
            crate::addons::halftone::hash_placed_reads(&mut found);
            let brushes = self.brushes.library_key(symbols.document(), self.stamp);
            let mut hash = DefaultHasher::new();
            (found.0, brushes).hash(&mut hash);
            found.0 = hash.finish();
        }
        found
    }

    /// What `a`'s art reads from outside it ([`Self::fx_art_found`]), `None` when it reads nothing.
    fn outside_found(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Option<crate::live::Found> {
        (evaluates_live(a) || reads_outside(a)).then(|| self.fx_art_found(symbols, a))
    }

    /// The key of what `a`'s art reads from outside it ([`Self::outside_found`]).
    fn outside_key(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>) -> Option<u64> {
        self.outside_found(symbols, a).map(|f| f.0)
    }

    /// The art [`Self::fx_art`] draws for `a`, made now. `refresh`: read the placed files it shows
    /// again where the color settings changed ([`crate::live::placed_resources_for_art`]).
    fn make_fx_art(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, refresh: bool) -> Arc<Node> {
        self.make_fx_art_with(symbols, a, refresh, None)
    }

    /// The outlines that a drawing with the view and edge smoothing `grid` draws type `a` as, on whole
    /// pixels, with the bars, frame and inline graphics that it paints. `None` when it does not put them
    /// there ([`snaps_type_rows`]).
    pub(crate) fn type_rows_on_pixels(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, grid: LettersGrid) -> Option<Arc<Node>> {
        let rows = effects::TypeRowLayout { ink_links: false, snap: Some(grid.0) };
        snaps_type_rows(a, grid).then(|| self.make_fx_art_with(symbols, a, true, Some(rows)))
    }

    /// [`Self::make_fx_art`], with the outlines of type `a` laid out as `rows` says
    /// ([`draws_type_rows`]).
    fn make_fx_art_with(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, refresh: bool, rows: Option<effects::TypeRowLayout>) -> Arc<Node> {
        #[cfg(test)]
        FX_ARTS_MADE.set(FX_ARTS_MADE.get() + 1);
        let draft = self.three_d_draft;
        let (art, solids) =
            effects::counting_three_d_members(|| effects::drawing_three_d_members(draft, || self.built_fx_art(symbols, a, refresh, rows)));
        self.stats.three_d_built += solids;
        art
    }

    /// [`Self::make_fx_art`], with the 3D art of a group's members as it is drawn.
    fn built_fx_art(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, refresh: bool, rows: Option<effects::TypeRowLayout>) -> Arc<Node> {
        let placed = crate::live::placed_resources_for_art(symbols, a, refresh);
        let placed_symbols = placed.as_deref().map(|d| d.symbol_boxes().quick());
        let symbols = placed_symbols.as_ref().unwrap_or(symbols);
        let doc = symbols.document();
        // Whether the art is a 3D effect's ([`Self::three_d_art_bounds`]).
        let mut three_d = false;
        let mut recolored_source = false;
        let symbol = match &a.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                symbols.symbol(symbol).map(|s| converted_type_marked(symbols, crate::brush_fx::instance_art(&s.art, a)))
            }
            _ => None,
        };
        let container = is_container(a);
        // Whether the art is the steps of a blend object that knocks out.
        let mut steps = false;
        let marked = effects::crop_marks_art(Some(doc), a);
        let marks_around = marked.is_some();
        let art = match marked
            .or_else(|| effects::vector_bevel_art(doc, a))
            .or_else(|| crate::addons::halftone::drafted_art(doc, a, self.three_d_draft))
            .or_else(|| {
                let (art, recolored) = effects::three_d_art_drawn_in(Some(doc), a, self.three_d_draft)?;
                self.stats.three_d_built += 1;
                three_d = true;
                recolored_source = recolored;
                Some(art)
            })
            .or_else(|| match rows {
                Some(rows) => effects::reshape_type_rows_as(doc, a, rows),
                None => effects::reshape(Some(doc), a, symbol.as_ref()),
            }) {
            Some(r) => r,
            None if container => effects::drawn_container(Some(doc), a).unwrap_or_else(|| (**a).clone()),
            None if matches!(a.kind, NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::Path { .. } | NodeKind::Compound { .. }) => (**a).clone(),
            None => match knockout_steps(doc, a) {
                Some(group) => {
                    steps = true;
                    group
                }
                None => effects::canvas_art(Some(doc), a, symbol.as_ref()).unwrap_or_else(|| Node::group(a.id, vec![])),
            },
        };
        let has_three_d = effects::has_revolve(a) || effects::has_solid(a);
        let (mut art, around) = if has_three_d { effects::finish_solids(Some(doc), art) } else { (art, None) };
        // A 3D effect on a fill or stroke that built nothing (Revolve after Roughen, a solid too
        // complex) draws the item as without it: left in the art, it would draw the art as an
        // object with effects again, and that art again, without end.
        if has_three_d && !three_d && !container {
            for item in &mut art.appearance.items {
                item.effects_mut().retain(|e| !effects::is_three_d(&e.id));
            }
        }
        // The object inside its crop marks keeps its colour adjustments and is recoloured when it is
        // drawn; the marks keep their paint.
        let mut art = if marks_around { art } else { self.adjusted_art(doc, art, adjustments_of_art(a, recolored_source)) };
        // A path's geometry effects still apply when it is drawn, its Transform effects about the
        // reference points they have with the raster effects.
        let path = matches!(art.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if path {
            effects::pin_transforms(&mut art);
        }
        // Its raster effects are drawn around it; kept here when they are not its object's own.
        let drawn = around.or_else(|| match effects::drawn_outer_effects(a, &art) {
            std::borrow::Cow::Owned(drawn) => Some(drawn),
            std::borrow::Cow::Borrowed(_) => None,
        });
        art.appearance.effects.retain(|e| path && effects::is_geometry(&e.id));
        let mut art = art.with_mask(None);
        art.opacity = 1.0;
        art.blend = Default::default();
        art.isolate = false;
        // One element: its pieces never knock each other out (a group's members still do as its
        // knockout setting says, and so do a blend object's steps).
        art.knockout = if container || steps { a.knockout } else { vectorcraft_doc::Knockout::Off };
        let art = Arc::new(art);
        if let Some(drawn) = drawn {
            self.drawn_effects.retain(|_, e| e.0.strong_count() > 0);
            self.drawn_effects.insert(Arc::as_ptr(&art) as usize, (Arc::downgrade(&art), drawn));
        }
        if three_d {
            // A renderer that only measures (an export, Fit to Artwork Bounds) ends no frame: what
            // it no longer holds is let go here too.
            if self.three_d_bounds.len() >= (2 * self.three_d_kept).max(1024) {
                self.three_d_bounds.retain(|_, e| e.0.strong_count() > 0);
                self.three_d_kept = self.three_d_bounds.len();
                #[cfg(test)]
                {
                    self.three_d_sweeps += 1;
                }
            }
            self.three_d_bounds.insert(Arc::as_ptr(&art) as usize, (Arc::downgrade(&art), None));
        }
        art
    }

    /// Draw `art`, the art [`Self::fx_art`] made for `a`. Type art that `fx_arts` keeps for `a` is
    /// drawn as `fx_owner`, so [`Self::draw_text`] takes its glyph geometry from `texts`. For an
    /// instance, `art` is drawn as the art of its symbol ([`Self::in_symbol_art`]), unless the
    /// instance itself is in it, as Crop Marks leaves it: that then draws as an instance does.
    ///
    /// Of shadows alone ([`crate::RenderOptions::shadows_only`]), it draws those of the lowest fill or
    /// stroke of type drawn as its outlines for the raster effects on them, when that one is below the
    /// characters ([`super::casts_alone`]).
    fn draw_fx_art(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, art: &Arc<Node>) {
        let type_pieces = art.children().filter(|_| draws_type_rows(a));
        let below = &art.extras().type_rows_below;
        if f.opts.shadows_only {
            if below.start == 0
                && !below.is_empty()
                && let Some(rows) = type_pieces.and_then(|pieces| pieces.first())
                && rows
                    .appearance
                    .items
                    .iter()
                    .find(|i| effects::draws(i))
                    .is_some_and(|i| super::bounds::item_raster(rows, i).iter().any(RasterFx::is_below))
            {
                self.draw_node(ctx, f, rows, true);
            }
            return;
        }
        if let Some(pieces) = type_pieces
            && f.opts.highlight_substitutions
            && !f.opts.outline
        {
            // The highlights go over the type's fills and strokes below its characters, as in live type.
            let (under, over) = pieces.split_at(below.end.min(pieces.len()));
            let part = |pieces: &[Arc<Node>]| {
                let mut part = (**art).clone();
                if let Some(children) = part.children_mut() {
                    *children = pieces.to_vec();
                }
                part
            };
            self.draw_node(ctx, f, &part(under), true);
            self.draw_outlined_type_highlights(ctx, f, a);
            self.draw_node(ctx, f, &part(over), true);
            return;
        }
        if let Some(shown) = shown_symbol(f.symbols, a) {
            let itself = |n: &Node| n.id == a.id && shown_symbol(f.symbols, n).is_some_and(|s| Arc::ptr_eq(s, shown));
            let holds = art.try_walk(&mut |n| if itself(n) { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) });
            if holds.is_continue() {
                return self.in_symbol_art(shown, |r| r.draw_node(ctx, f, art, true));
            }
        }
        let kept =
            matches!(art.kind, NodeKind::Text(_)) && self.fx_arts.get(&(Arc::as_ptr(a) as usize), self.stamp).is_some_and(|e| Arc::ptr_eq(&e.1, art));
        if !kept {
            return self.draw_node(ctx, f, art, true);
        }
        let outer = self.fx_owner.replace(art.clone());
        self.draw_node(ctx, f, art, true);
        self.fx_owner = outer;
    }

    /// `art` with the colour adjustments inside it applied, then those in `outer` (its object's own
    /// effects) on everything ([`effects::adjust`]), with `doc`'s swatches. Embedded images become
    /// recoloured copies, cached with the decoded images under a key naming the adjustment.
    fn adjusted_art(&mut self, doc: &vectorcraft_doc::Document, mut art: Node, outer: &[vectorcraft_doc::Effect]) -> Node {
        art.appearance.effects.retain(|e| !effects::is_adjustment(&e.id));
        let mut wanted: Vec<(String, String, u64, effects::ColorMap)> = vec![];
        // shortcut: art kept by `fx_arts` isn't made again when only a swatch's kind (spot or
        // process) changes, which Duotone reads; editing the object makes it again.
        let swatches = |name: &str| effects::addons::duotone::swatch_kind(doc, name);
        let adjusted = effects::adjust(
            &art,
            outer,
            &swatches,
            &mut |key, map, _| {
                let mut h = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(&format!("{map:?}"), &mut h);
                let hash = std::hash::Hasher::finish(&h);
                let derived = format!("{key}\u{0}adjust\u{0}{hash:016x}");
                wanted.push((key.to_string(), derived.clone(), hash, map.clone()));
                Some(derived)
            },
            &|key| doc.images.contains_key(key),
        );
        for (key, derived, hash, map) in wanted {
            self.adjusted_image(&key, derived, hash, &map);
        }
        adjusted.unwrap_or(art)
    }

    /// The view and edge smoothing that Rasterize `r` (the effect `fx`), whose image covers `rect`,
    /// draws its art with in frame `f`: those of the image's own grid, or for an image over the
    /// limits that is not drawn in bands, the frame's ([`Self::rasterize_image`]).
    fn letters_grid(&self, f: &Frame, (fx, r): (&RasterFx, &effects::Rasterize), rect: Rect, line: f64) -> LettersGrid {
        if image_size(r, rect, line).is_some() || (draws_in_bands(f.opts) && self.rasterize_band.is_none()) {
            image_grid(r, rect, line)
        } else if hard_edged(&[fx], f.own_px()) {
            (f.view, crate::AntiAlias::None)
        } else {
            (f.view, f.opts.anti_alias)
        }
    }

    /// The view and edge smoothing that the image of the first Rasterize effect of type `a` draws its
    /// letters with in frame `f`, as [`Self::raster_fx`] makes that image. `None` when `a` has no
    /// Rasterize effect or draws nothing.
    pub(crate) fn type_image_grid(&mut self, f: &Frame, a: &Arc<Node>) -> Option<(Affine, crate::AntiAlias)> {
        let ppi = doc_raster_ppi(f.doc);
        let (r, rect) = first_image(a, self.image_bounds(f, a, true)?, ppi)?;
        Some(self.letters_grid(f, (&RasterFx::Rasterize(r), &r), rect, 72.0 / ppi))
    }

    /// The type that the Rasterize image of type `a` is made of, and the places that the Transform effects
    /// after it put the image in, those of the images around it included. `a` is held across frames.
    /// `None` when no Transform effect places an image of `a`.
    pub(crate) fn placed_type(&mut self, f: &Frame, a: &Arc<Node>) -> Option<(Arc<Node>, Arc<[Affine]>)> {
        if let Some((group, _)) = self.placed_group_of(a, Some(a.clone())) {
            return self.placed_type(f, one_image(&group)?);
        }
        let (stage, maps, _) = self.rasterize_stage_of(f, a, Some(a.clone()))?;
        Some(match self.placed_type(f, &stage) {
            Some((inner, within)) => (inner, effects::nested_places(&maps, &within).into()),
            None => (stage, maps),
        })
    }

    /// [`Self::type_image_grid`] of `stage` drawn in the places `maps` ([`Self::placed_type`]), with the
    /// places that have each grid. An image that is too large to be made has the grid of the frame in each
    /// place: places that are whole pixels apart share it, and places on different parts of a pixel, or
    /// turned or scaled differently, do not. `None` when effects draw its letters as outlines, when no
    /// place draws it, and when there are more than [`MAX_PLACED_GRIDS`] grids.
    pub(crate) fn placed_type_grids(&mut self, f: &Frame, stage: &Arc<Node>, maps: &[Affine]) -> Option<PlacedGrids> {
        if effects::outlines_type(stage) {
            return None;
        }
        let ppi = doc_raster_ppi(f.doc);
        let (r, rect) = first_image(stage, self.image_bounds(f, stage, true)?, ppi)?;
        let fx = RasterFx::Rasterize(r);
        places_by_grid(stage, maps, |map| self.letters_grid(&f.placed_by(map), (&fx, &r), rect, 72.0 / ppi))
    }

    /// The silhouette of `content` with its painted type and the boxes of its images on white.
    /// Uses the recorded grid, the expected Rasterize grid, or the supplied view and edge smoothing
    /// ([`Self::painted_region`]). `None` leaves [`Content::outline`].
    pub(super) fn letters_outline(&mut self, f: &Frame, content: &Content, drawn: LettersGrid) -> Option<Arc<(BezPath, FillRule)>> {
        let letters = content.letters?;
        let grid = letters.seen.get().or(letters.grid).unwrap_or(drawn);
        if grid.1 != crate::AntiAlias::Type && self.letters_grids.is_empty() && !crate::node_checks::paints_past_clip(letters.art) {
            return None;
        }
        if draws_type_rows(letters.art) && !crate::node_checks::rasterizes_row_on_white(letters.art) {
            return self.type_rows_region(f.doc, letters.art, grid);
        }
        self.painted_region(f, letters.art, Some(grid))
    }

    /// Paint `content` with raster effects `rfx`, in which Rasterize only comes first, in their drawing
    /// passes ([`effects::last_pass`]). The last pass paints around what the effects before it
    /// paint. Returns `false`, with nothing drawn, when one pass draws them all, or past
    /// [`MAX_PASS_SPLITS`].
    ///
    /// The visible draw of the content runs the earlier passes as usual, so their shadows and glows
    /// blend with the art below the object. The shadows and glows of the last pass share one image
    /// of what the earlier passes paint, so a list of `n` effects draws the content a number of
    /// times that grows with `n` squared at most.
    fn draw_in_passes(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        content: &Content,
        rfx: &[RasterFx],
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> bool {
        let by_alpha = glows_by_alpha(content);
        let at = effects::last_pass(by_alpha, rfx);
        if at == 0 || content.part.splits >= MAX_PASS_SPLITS {
            return false;
        }
        let (before, after) = rfx.split_at(at);
        let line = 72.0 / doc_raster_ppi(f.doc);
        let (mut reach, mut bounds) = (content.reach, content.bounds);
        // The silhouette the last pass cuts to, where it isn't the outline of the art.
        let mut silhouette = None;
        for fx in before {
            reach = paints_to(fx, reach, line);
            bounds = bounds.map(|b| fx.spread(b, line));
            if matches!(fx, RasterFx::Rasterize(r) if r.white && !r.clipping_mask) {
                silhouette = Some(bounds.unwrap_or(reach).to_path(0.1));
            }
        }
        let painted = effects::paints_silhouette(content.part.painted, before);
        if painted {
            silhouette = Some(reach.to_path(0.1));
        }
        // Whether the last pass draws the content again, for its shadows and glows.
        let casts = after.iter().any(|fx| !content_changing(&fx));
        // Their image of the content holds all of it when it fits, and else what this frame needs.
        let device = f.view.transform_rect_bbox(reach).inflate(2.0, 2.0);
        let whole = device.area() <= pixel_content_budget() && device.width().max(device.height()) < f64::from(crate::MAX_RASTER_SIDE) - 2.0;
        let size = (f64::from(ctx.width()), f64::from(ctx.height()));
        let (size, budget) = margin_view(self.tile_side, size, crop_budget(f.opts.dragging));
        let around = inner_glows_look_around(painted || by_alpha, after, f.own_px());
        let taken_from = |visible: Rect| {
            let visible = visible.inflate(around, around);
            if whole { reach } else { split_window(visible, reach, after, line, f.own_px(), size, budget) }
        };
        let window = taken_from(f.visible);
        // A tile at the picture's edge can be smaller than the others.
        let tile_side = self.tile_side.map(|side| {
            let side = f64::from(side) * f.own_px();
            let window = taken_from(Rect::new(0.0, 0.0, side, side));
            (window.width().max(window.height()) / f.own_px()).ceil() as u32
        });
        // A pass takes the cache slot of its first effect, and past these the slots are others'.
        let crowded = content.part.start + rfx.len() > ITEM_SLOTS;
        let part = StackPart { splits: content.part.splits + 1, cropped: content.part.cropped || crowded, ..content.part };
        let new_image = || Kept::for_pass(content.part.start + at, window, (f.view, f.px, f.coarser), tile_side);
        let kept = new_image();
        let inner = Content { part, ..*content };
        // Inside a cropped image, and around one, rasters are made for this frame alone.
        let held = Content { part: StackPart { cropped: part.cropped || !whole, ..part }, ..*content };
        let outer = Content {
            cache: content.cache.map(|slot| slot + at),
            reach,
            outline: silhouette.as_ref().map(|g| (g, FillRule::NonZero)).or(content.outline),
            letters: content.letters.filter(|_| silhouette.is_none()),
            loose: content.loose && silhouette.is_none(),
            bounds,
            kept: None,
            split: if casts { Some(&kept) } else { content.split },
            part: StackPart { painted, cropped: part.cropped || (casts && !whole), start: content.part.start + at, ..part },
            ..*content
        };
        // As for the image of a Rasterize before a split ([`Self::raster_fx`]), the draws in each color
        // share an image, and those within a shadow's own darkened draw have that Darkness.
        let colors = |r: &Self, fr: &Frame| (fr.ink, fr.plates.is_some(), r.bitmap_ink_pass);
        let own = colors(self, f);
        let shade = f.ink.darkness();
        let mut recolored: Vec<(_, Kept)> = Vec::new();
        self.raster_fx(ctx, f, &outer, after, false, &mut |r, c, fr| {
            if !casts || !r.fx_casting {
                return r.raster_fx(c, fr, &inner, before, false, paint);
            }
            let ink = match shade {
                Some(amount) if fr.ink.darkness() != shade => fr.ink.base().darkened(amount),
                _ => fr.ink,
            };
            let frame = Frame { ink, ..*fr };
            let drawn = colors(r, &frame);
            if drawn != own && !recolored.iter().any(|(k, _)| *k == drawn) {
                recolored.push((drawn, new_image()));
            }
            let image = recolored.iter().find(|(k, _)| *k == drawn).map_or(&kept, |(_, image)| image);
            let made = image.image(KeptMode::of(frame.opts)).borrow().is_some();
            if !made && content.instance.is_some_and(|repeats| r.leaves_out_symbol_repeat(&repeats)) {
                r.note_symbol_left_out();
                return;
            }
            let earlier = Content { cache: None, reach, outline: None, letters: None, loose: false, bounds, kept: Some(image), part, ..*content };
            crate::placed_document::refusal::with_uncertain_reach(|| {
                r.pixel_content(c, &frame, &earlier, &[], &mut |r, c, fr| r.raster_fx(c, fr, &held, before, false, paint))
            });
        });
        true
    }

    /// Paint `content` with raster effects `rfx` (see the module docs): shadows and outer glows
    /// below it, the content blurred or feathered, inner glows above it (clipped to its outline). A
    /// list in another order is drawn in several passes ([`Self::draw_in_passes`]).
    /// `paint` draws the content in the frame it is given.
    pub(super) fn raster_fx(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        content: &Content,
        rfx: &[RasterFx],
        only_effect: bool,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        if !rfx.is_empty() && f.reject_patch() {
            return;
        }
        let casting = self.fx_casting;
        let capped = with_last_rasterizes(rfx);
        let rfx = &capped[..];
        // Rasterize at the document's raster effects resolution takes it here.
        let resolved: Vec<RasterFx>;
        let rfx = if rfx.iter().any(|fx| matches!(fx, RasterFx::Rasterize(r) if r.ppi.is_none())) {
            let ppi = doc_raster_ppi(f.doc);
            resolved = rfx.iter().map(|fx| fx.at_document_ppi(ppi)).collect();
            &resolved[..]
        } else {
            rfx
        };
        // Rasterize makes an image of everything the effects before it paint, shadows and glows
        // included, and the shadows and glows after it paint around that image. When some come
        // after the last Rasterize, the stack splits after it, else when any effect comes before
        // it, the stack splits before it; the effects after the split paint around the content
        // drawn with those before it. Rasterize then comes first in its part.
        if let Some(at) = rfx.iter().rposition(|fx| matches!(fx, RasterFx::Rasterize(_))) {
            let paints_around = |fx: &[RasterFx]| fx.iter().any(|fx| !content_changing(&fx));
            let (_, rest) = rfx.split_at(at + 1);
            let split = if paints_around(rest) { Some(at + 1) } else { (at > 0).then_some(at) };
            if let Some(split) = split {
                let (before, after) = rfx.split_at(split);
                let line = 72.0 / doc_raster_ppi(f.doc);
                let (mut reach, mut spread) = (content.reach, content.bounds);
                // After a Rasterize on white without a clipping mask, the silhouette is its image, and
                // after an effect that paints past the art or fades it, what that effect painted.
                let mut image = None;
                // Whether the image of a Rasterize before the split is over `rasterize_image`'s
                // limits. Such an image is kept only as far as the view needs it, so the effects
                // after the split are not cached.
                let (mut over, mut last_over) = (false, false);
                // Where the first Rasterize before the split draws the art ([`Letters::grid`]).
                let mut grid = None;
                for fx in before {
                    if let RasterFx::Rasterize(r) = fx {
                        let rect = r.image(spread.unwrap_or(reach), line);
                        last_over = image_size(r, rect, line).is_none();
                        over |= last_over;
                        grid = Some(grid.unwrap_or_else(|| self.letters_grid(f, (fx, r), rect, line)));
                    }
                    reach = paints_to(fx, reach, line);
                    spread = spread.map(|b| fx.spread(b, line));
                    if let RasterFx::Rasterize(r) = fx
                        && r.white
                        && !r.clipping_mask
                    {
                        image = Some(spread.unwrap_or(reach).to_path(0.1));
                    }
                }
                // When the split comes after the Rasterize, the shadows and glows after it and the
                // content each draw the content before the split. The first draw makes the image,
                // and the others draw the one it keeps.
                let size = (f64::from(ctx.width()), f64::from(ctx.height()));
                let (size, budget) = margin_view(self.tile_side, size, crop_budget(f.opts.dragging));
                let painted = effects::paints_silhouette(content.part.painted, before);
                let around = inner_glows_look_around(painted, after, f.own_px());
                // Room for an effect that shows none of these pixels could take the image over the budget
                // and draw it at a lower resolution.
                let from_outline = !(painted || content.loose && image.is_none() || paints_image(content.node));
                let reading: Vec<RasterFx> = after.iter().filter(|fx| shows_pixels(fx, from_outline)).cloned().collect();
                let taken_from = |visible: Rect| split_window(visible.inflate(around, around), reach, &reading, line, f.own_px(), size, budget);
                let window = taken_from(f.visible);
                let frame = last_over.then_some((f.view, f.px, f.coarser));
                // A tile at the picture's edge can be smaller than the others.
                let tile_side = self.tile_side.map(|side| {
                    let side = f64::from(side) * f.own_px();
                    let window = taken_from(Rect::new(0.0, 0.0, side, side));
                    (window.width().max(window.height()) / f.own_px()).ceil() as u32
                });
                // One of several placements of a path's Rasterize image ([`Self::draw_staged`])
                // starts from the image on its own grid that the placements share.
                let placements = content.kept.filter(|k| k.shared);
                let kept = (split > at).then(|| Kept::for_split(window, frame, tile_side));
                if let (Some(shared), Some(kept)) = (placements, &kept) {
                    kept.copy_grids_from(shared);
                }
                let inner = Content {
                    node: content.node,
                    owner: content.owner,
                    instance: content.instance,
                    cache: None,
                    reach: content.reach,
                    object: content.object,
                    painted: content.painted,
                    outline: content.outline,
                    letters: content.letters,
                    loose: content.loose,
                    bounds: content.bounds,
                    kept: kept.as_ref(),
                    split: None,
                    blend: content.blend,
                    part: content.part,
                };
                // Create Clipping Mask still clips to the outline of the art.
                let masks = matches!(after.first(), Some(RasterFx::Rasterize(r)) if r.clipping_mask);
                let image = (painted && !masks).then(|| reach.to_path(0.1)).or(image);
                let outline = image.as_ref().map(|g| (g, FillRule::NonZero)).or(content.outline);
                // When the split comes before the Rasterize, the part from it on draws the content
                // once, and its image is the one kept for a split above.
                let outer = Content {
                    node: content.node,
                    owner: content.owner,
                    instance: content.instance,
                    cache: content.cache.filter(|_| !over),
                    reach,
                    object: content.object,
                    painted: content.painted,
                    outline,
                    letters: content.letters.filter(|_| image.is_none()).map(|l| Letters { grid: l.grid.or(grid), ..l }),
                    loose: content.loose && image.is_none(),
                    bounds: spread,
                    kept: content.kept.filter(|_| split == at),
                    split: kept.as_ref(),
                    blend: content.blend,
                    part: StackPart { painted, start: content.part.start + split, ..content.part },
                };
                let bitmap = split > at && matches!(&rfx[at], RasterFx::Rasterize(r) if transparent_bitmap(r));
                // The image holds the colors of the draw that made it. A shadow with Darkness draws the
                // content darkened, and an effect that reads whole colors draws it in both ink planes,
                // or in its own colors instead of the visible plates': the draws in each other color
                // share an image of their own.
                let colors = |r: &Self, fr: &Frame| (fr.ink, fr.plates.is_some(), r.bitmap_ink_pass);
                let own = colors(self, &Frame { ink: if bitmap { f.ink.base() } else { f.ink }, ..*f });
                // Within a shadow's own darkened draw, the shadows of the content draw its image with
                // that Darkness and add none: stacked shadows would double the images each time.
                let shade = f.ink.darkness().filter(|_| inner.kept.is_some());
                let mut recolored: Vec<(_, std::rc::Rc<Kept>)> = Vec::new();
                self.raster_fx(ctx, f, &outer, after, false, &mut |r, c, fr| {
                    let ink = match shade {
                        Some(amount) if fr.ink.darkness() != shade => fr.ink.base().darkened(amount),
                        _ => fr.ink,
                    };
                    // Darkness shades the finished Bitmap (black and transparent), never the colors deciding its cutoff.
                    let frame = Frame { ink: if bitmap { ink.base() } else { ink }, ..*fr };
                    let drawn = colors(r, &frame);
                    if inner.kept.is_none() {
                        return r.raster_fx(c, &frame, &inner, before, false, paint);
                    }
                    if drawn == own {
                        // The content uses this same image, so making it counts as drawing the content.
                        let outer_casting = std::mem::replace(&mut r.fx_casting, casting);
                        r.raster_fx(c, &frame, &inner, before, false, paint);
                        r.fx_casting = outer_casting;
                        return;
                    }
                    let image = match recolored.iter().find(|(k, _)| *k == drawn) {
                        Some((_, image)) => image.clone(),
                        None => {
                            if r.fx_casting && inner.instance.is_some_and(|repeats| r.leaves_out_symbol_repeat(&repeats)) {
                                r.note_symbol_left_out();
                                return;
                            }
                            let image = std::rc::Rc::new(Kept::for_split(window, last_over.then_some((f.view, f.px, f.coarser)), tile_side));
                            recolored.push((drawn, image.clone()));
                            image
                        }
                    };
                    r.raster_fx(c, &frame, &Content { kept: Some(&*image), ..inner }, before, false, paint);
                });
                // The image made on its own grid is the one the other placements draw.
                if let (Some(shared), Some(kept)) = (placements, &kept) {
                    shared.copy_grids_from(kept);
                }
                return;
            }
        }
        if self.draw_in_passes(ctx, f, content, rfx, paint) {
            return;
        }
        // Shadows alone: the silhouettes they are cast by still draw everything.
        let shadows_only = f.opts.shadows_only.then_some(f);
        let opts = shadows_only.map(|f| crate::RenderOptions { shadows_only: false, ..f.opts.clone() });
        let whole = opts.as_ref().map(|opts| Frame { opts, ..*f });
        let f = whole.as_ref().unwrap_or(f);
        // As above, for a Bitmap drawn inside the darkened content of another object's shadow. Only
        // effects that change the content are left after a Rasterize here.
        let bitmap = matches!(rfx.first(), Some(RasterFx::Rasterize(r)) if transparent_bitmap(r));
        let undarkened = bitmap.then(|| Frame { ink: f.ink.base(), ..*f });
        let f = undarkened.as_ref().unwrap_or(f);
        let reach = content.reach;
        // The `Arc` drawn: the caller's, or the node `draw_arc` is drawing.
        let owner = content.owner.cloned().or_else(|| self.fx_owner.clone().filter(|o| std::ptr::eq(&**o, content.node)));
        let made_start = self.made_art();
        let placement_start = self.placed_expanded.snapshot();
        // Below the content: shadows and outer glows, each of the content with the ones before it in the stack, as AI
        // files draw a glow round a glow and the SVG export nests them. Their rasters are made first to last, each once
        // and drawn into the later ones' silhouettes as an image (so n of them cost n rasters, not 2^n draws), then
        // drawn with the last lowest. One without a raster (an object drawn uncached, a glow past the budget) is drawn
        // through a filter layer from the content alone, and goes into the later silhouettes that way.
        let mut made: Vec<(&RasterFx, Option<Shadow>)> = vec![];
        let mut stacked = reach;
        let screen = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
        // How far (document units) a shadow or glow looks from a pixel to the silhouette under it.
        let looks = |fx: &RasterFx| match fx {
            RasterFx::DropShadow { dx, dy, blur, .. } => blur.max(0.0) * 1.5 + dx.abs() + dy.abs(),
            RasterFx::OuterGlow { blur, .. } => blur.max(0.0) * 1.5,
            _ => 0.0,
        };
        // In Separations Preview, content under an effect that reads whole colors is painted in its
        // own colors. The filter shows its finished pixels on the visible plates; a shadow with
        // Darkness, which takes the content's colors, needs the content shown on them too.
        let plates = f.plates.filter(|p| {
            p.separation_proof().is_some()
                && rfx.iter().any(reads_whole_color)
                && rfx.iter().any(|fx| matches!(fx, RasterFx::DropShadow { darkness: Some(_), .. }))
        });
        let mut cast = |r: &mut Self, c: &mut RenderContext, fr: &Frame| {
            let outer_casting = std::mem::replace(&mut r.fx_casting, true);
            r.drawing_again_from(made_start, &placement_start, |r| match plates {
                Some(plates) => r.paint_on_plates(c, fr, plates, paint),
                None => paint(r, c, fr),
            });
            r.fx_casting = outer_casting;
        };
        let cast: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame) = &mut cast;
        let filter_shadow = |r: &mut Self,
                             c: &mut RenderContext,
                             fr: &Frame,
                             fx: &RasterFx,
                             only_effect,
                             cast: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame)| {
            let owner = r.filter_effect_owner.replace(content.node.id);
            r.draw_shadow_filter(c, fr, fx, reach, only_effect, cast);
            r.filter_effect_owner = owner;
        };
        for (i, fx) in rfx.iter().enumerate().filter(|(_, x)| x.is_below()) {
            // A raster cropped to the view covers what the shadows and glows stacked over it read.
            let around: f64 = rfx.iter().skip(i + 1).filter(|x| x.is_below()).map(looks).sum();
            // The rect that the cropped rasters of the earlier ones (drawn into this one's silhouette) were all made for.
            let over = made.iter().filter_map(|(_, s)| s.as_ref()?.cropped).reduce(|a, b| a.intersect(b));
            let shadow = {
                let earlier = &made;
                let view = f.view;
                let mut art = |r: &mut Self, c: &mut RenderContext, fr: &Frame| {
                    let to = fr.view * view.inverse();
                    for (fx, s) in earlier.iter().rev() {
                        match s {
                            Some(s) => {
                                r.stats.moved += usize::from(s.moved);
                                r.draw_shadow(c, s, to);
                            }
                            None => filter_shadow(r, c, fr, fx, false, cast),
                        }
                    }
                    cast(r, c, fr);
                };
                let view = (screen, around, over);
                let short = made.iter().enumerate().filter_map(|(at, (_, s))| Some((at, s.as_ref()?.left_out_at?))).collect();
                // Each raster is measured from where the content starts, so it is reused from the same count.
                content.cache.and_then(|slot| {
                    self.drawing_again_from(made_start, &placement_start, |r| {
                        r.shadow_raster(f, content, slot + i, fx, stacked, owner.as_ref(), view, short, &mut art)
                    })
                })
            };
            if effects::render_allowance::refused()
                || matches!(self.rasterize_band, Some(crate::RasterizeBand::Rejected | crate::RasterizeBand::WorkDenied))
            {
                return;
            }
            stacked = match fx {
                RasterFx::DropShadow { dx, dy, blur, .. } => stacked.union((stacked + Vec2::new(*dx, *dy)).inflate(blur * 1.5, blur * 1.5)),
                _ => stacked.inflate(fx.outset(stacked), fx.outset(stacked)),
            };
            made.push((fx, shadow));
        }
        for (fx, s) in made.iter().rev() {
            match s {
                Some(s) => self.draw_shadow(ctx, s, Affine::IDENTITY),
                None => filter_shadow(self, ctx, f, fx, only_effect, cast),
            }
        }
        if let Some(f) = shadows_only {
            // Then those that the content paints below its art.
            return self.drawing_again_from(made_start, &placement_start, |r| paint(r, ctx, f));
        }
        // Discard grids recorded while drawing the content for shadows.
        content.set_seen_letters_grid(None);
        // The content itself (blurred / feathered / filtered), on its pixels: a filter layer's blur
        // works on a coarser grid tied to the canvas, so the blurred art shifted by up to a pixel
        // and looked blocky as the view moved by parts of a pixel (#755).
        let blurs = rfx.iter().any(|fx| matches!(fx, RasterFx::Feather { radius, .. } | RasterFx::GaussianBlur { radius, .. } if *radius > 0.0));
        if blurs || rfx.iter().any(|fx| matches!(fx, RasterFx::Pixel(_) | RasterFx::Rasterize(_))) {
            // The pixels are made over nothing, so their blend mode applies where they are drawn.
            let blended = content.blend != vectorcraft_doc::color::BlendMode::Normal;
            if blended {
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, Some(blend_mode(content.blend)), None, None, None);
                self.drawing_again_from(made_start, &placement_start, |r| {
                    crate::placed_document::refusal::with_uncertain_reach(|| r.inside_layer(|r| r.pixel_content(ctx, f, content, rfx, paint)))
                });
                ctx.pop_layer();
            } else {
                self.drawing_again_from(made_start, &placement_start, |r| {
                    crate::placed_document::refusal::with_uncertain_reach(|| r.pixel_content(ctx, f, content, rfx, paint))
                });
            }
        } else {
            self.drawing_again_from(made_start, &placement_start, |r| paint(r, ctx, f));
        }
        // Above the content: inner glows, clipped to its outline. An image's glow follows its
        // visible pixels, not its frame (#5308), in the places of its Rasterize image as well, as does
        // that of brush art that is not only paths, and that of what earlier effects painted.
        let glows = rfx.iter().any(|fx| matches!(fx, RasterFx::InnerGlow { .. }));
        let snapped = glows
            .then(|| {
                // The outline can sample live art again after its content was painted.
                let painted = self.placed_expanded.snapshot();
                self.placed_expanded.replay_from(&placement_start);
                let outline = self.letters_outline(f, content, (f.view, f.opts.anti_alias));
                self.placed_expanded.finish_repeat(&painted);
                outline
            })
            .flatten();
        let Some((g, rule)) = snapped.as_deref().map(|(g, rule)| (g, *rule)).or(content.outline) else { return };
        let drawn = content.seen_letters_grid();
        let painted = content.part.painted;
        let pixels = glows_by_alpha(content);
        // Brush art casts its glow at full opacity, as the outline of paths does.
        let solid = content.loose.then(|| crate::RenderOptions { coverage_opacity: true, ..f.opts.clone() });
        for fx in rfx {
            let RasterFx::InnerGlow { mode, opacity, blur, color, center } = fx else { continue };
            if *opacity == 0.0 {
                continue;
            }
            let filter = shadow_filter(0.0, 0.0, *blur, effect_paint(f, *color));
            // Composite against the destination outside the isolated, full-resolution clip.
            // Only the source filter goes offscreen: reducing the destination outline can erase
            // a tiny but painted shape when a large blur forces a coarse raster (#8587).
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, Some(blend_mode(*mode)), Some(*opacity), None, None);
            ctx.set_transform(f.view);
            // The pixels that the fill paints, with the edges it has there. A mask cuts a glow by alpha.
            let fine = (!pixels && self.shows_thin(f)).then(|| crate::thin::smooth_clip(f.view, g, Outline::Fill(rule))).flatten();
            let smooth = fine.is_some();
            let (clip, clip_rule) = match fine {
                Some(fine) => (Cow::Owned(fine), rule),
                None => self.widened(f.view, f, Cow::Borrowed(g), Outline::Fill(rule)),
            };
            ctx.set_fill_rule(fill_rule(clip_rule));
            crate::thin::with_smooth_edges(ctx, smooth, |ctx| ctx.push_clip_layer(&clip));
            let before = content.loose.then(|| self.draw_work());
            // The area that the source of the glow is culled to, which can differ from the frame's.
            let mut visible = f.visible;
            let owner = self.filter_effect_owner.replace(content.node.id);
            self.with_filters(ctx, f, FilterReach::Clipped(g.bounding_box()), *blur, None, |r, c, fr, _| {
                // Objects up to two pixels outside it draw too, and a coarser source has larger pixels.
                let coarser = 2.0 * (fr.px - f.px).max(0.0);
                visible = fr.visible.inflate(coarser, coarser);
                c.set_transform(fr.view);
                c.push_layer(None, None, None, None, Some(filter));
                c.set_paint(peniko::Color::BLACK);
                let smooth_source = smooth || !pixels && fr.px > f.px && r.shows_thin(fr);
                if smooth_source {
                    // The outline can be thinner than a pixel, also of a coarser source: smooth edges keep how
                    // much of such a pixel it covers.
                    c.set_aliasing_threshold(None);
                }
                if pixels {
                    if !*center {
                        // Everything around the visible pixels, so the glow bleeds in from their edges.
                        let pad = blur * 2.0 + 4.0 * fr.own_px();
                        c.fill_rect(&g.bounding_box().inflate(pad, pad));
                        c.push_layer(None, Some(peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::DestOut)), None, None, None);
                    }
                    // The glow is cast by the pixels' alpha alone (the filter takes no color from them).
                    let outer_casting = std::mem::replace(&mut r.fx_casting, true);
                    let source = Frame { opts: solid.as_ref().unwrap_or(fr.opts), ..*fr };
                    r.drawing_again_from(made_start, &placement_start, |r| r.in_filter_layer(|r| paint(r, c, &source)));
                    r.fx_casting = outer_casting;
                    if !*center {
                        c.pop_layer();
                    }
                } else if *center {
                    c.set_fill_rule(fill_rule(clip_rule));
                    c.fill_path(&clip);
                } else {
                    // Everything outside the shape, so the glow bleeds in from the edges.
                    let pad = blur * 2.0 + 4.0 * fr.own_px();
                    let around = clip.bounding_box().inflate(pad, pad);
                    if clip_rule == FillRule::NonZero && crate::geometry::may_overlap(&clip) {
                        // Subpaths that overlap, as the places of an image can, and a subpath that
                        // overlaps itself are cut out as one.
                        c.fill_rect(&around);
                        c.push_layer(None, Some(peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::DestOut)), None, None, None);
                        c.set_fill_rule(peniko::Fill::NonZero);
                        c.fill_path(&clip);
                        c.pop_layer();
                    } else {
                        let mut inv = around.to_path(0.1);
                        inv.extend(clip.iter());
                        c.set_fill_rule(peniko::Fill::EvenOdd);
                        c.fill_path(&inv);
                    }
                }
                if smooth_source {
                    c.set_aliasing_threshold(crate::AntiAlias::None.threshold());
                }
                c.pop_layer();
            });
            self.filter_effect_owner = owner;
            if pixels {
                // Mask only this isolated glow, never the content or the canvas. The content's
                // alpha is painted again on the destination grid, even when the source was coarse.
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, Some(peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::DestIn)), None, None, None);
                let opts = solid.as_ref().unwrap_or(f.opts);
                match &before {
                    // The mask has the room for symbols that the source of the glow had and is culled
                    // to the same area, so it holds the same symbols. It is a repeated draw as the source is.
                    Some(before) => {
                        let mask = Frame { opts, visible, ..*f };
                        let repeated = self.fx_casting || content.instance.is_some();
                        let outer_casting = std::mem::replace(&mut self.fx_casting, repeated);
                        self.charge_with_last_draw(content, opts, (made_start, before), |r| {
                            r.inside_layer(|r| r.layer_content(ctx, &mask, paint));
                        });
                        self.fx_casting = outer_casting;
                    }
                    None => {
                        // What earlier effects painted comes from the image that the glow's source drew.
                        let outer_casting = std::mem::replace(&mut self.fx_casting, casting || painted);
                        self.drawing_again_from(made_start, &placement_start, |r| {
                            r.inside_layer(|r| r.layer_content(ctx, &Frame { opts, ..*f }, paint))
                        });
                        self.fx_casting = outer_casting;
                    }
                }
                ctx.pop_layer();
            }
            ctx.pop_layer();
            ctx.pop_layer();
        }
        // Keep the grid of the content draw for effects after a split.
        content.set_seen_letters_grid(drawn);
    }
}

/// `rfx` with only the last [`MAX_RASTERIZE`] of its Rasterize effects, the ones that are drawn.
fn with_last_rasterizes(rfx: &[RasterFx]) -> Cow<'_, [RasterFx]> {
    let count = rfx.iter().filter(|fx| matches!(fx, RasterFx::Rasterize(_))).count();
    let mut left_out = count.saturating_sub(MAX_RASTERIZE);
    if left_out == 0 {
        return Cow::Borrowed(rfx);
    }
    let drawn = rfx.iter().filter(|fx| {
        let out = left_out > 0 && matches!(fx, RasterFx::Rasterize(_));
        left_out -= usize::from(out);
        !out
    });
    Cow::Owned(drawn.cloned().collect())
}

/// How far what `fx` paints around art over `reach` can reach, with raster grid lines `line` apart: a
/// Rasterize by its own outset, as its image starts from the art's bounds and not from `reach`.
fn paints_to(fx: &RasterFx, reach: Rect, line: f64) -> Rect {
    if matches!(fx, RasterFx::Rasterize(_)) {
        let o = fx.outset(reach);
        return reach.inflate(o, o);
    }
    fx.spread(reach, line)
}

/// `n` with the gradients of its fills and strokes moved along with its effects by `carry`, and
/// the Transform effects the geometry pass left out hidden ([`effects::Carry::hide_skipped`]), so
/// its raster effects and those of its fills and strokes stay with its art; `None` when it stays
/// as it is.
pub(super) fn carried(n: &Node, carry: &effects::Carry) -> Option<Arc<Node>> {
    let moves = carry.moves(&n.appearance);
    (moves || carry.skipped()).then(|| {
        let mut m = n.clone();
        if moves {
            carry.apply(&mut m.appearance);
        }
        carry.hide_skipped(&mut m.appearance.effects);
        Arc::new(m)
    })
}

/// Add to `out` the ids of the live type in `n`, its members and the art of the symbols that its
/// instances and the inline graphics of its type show, and return the object to draw for `n` in Outline view. Generated art (an
/// Intertwine group's copies, a symbol's art) can give live type and a group of type converted to
/// outlines the same id. The groups of converted type in `n` and its members that share an id
/// with live type are then marked as converted type ([`vectorcraft_doc::NodeExtras::converted_type`])
/// in a copy of `n` that is returned: they draw hollow, while the glyph outlines that effects make
/// of the live type draw filled. Every object keeps its id, so the random moves and other results
/// that effects seed with an object's id stay as they are in Preview. When `n` is a symbol
/// instance, its symbol's art is marked in the copy that its effects are made from
/// ([`converted_type_marked`]), and `None` is returned. Live type whose id a group of converted
/// type in the art of another symbol also has is left out of `out`, and its glyph outlines draw
/// hollow.
pub(crate) fn outline_type_art(symbols: &SymbolBoxes<'_>, n: &Arc<Node>, out: &mut Vec<vectorcraft_doc::NodeId>) -> Option<Arc<Node>> {
    let mut ids = TypeIds::default();
    let shown = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbols.symbol(symbol),
        _ => None,
    };
    match shown {
        Some(s) => {
            ids.seen.insert(s.name.as_str(), 0);
            type_ids(symbols, &s.art, false, &mut ids);
        }
        None => type_ids(symbols, n, false, &mut ids),
    }
    out.extend(ids.live.iter().copied().filter(|id| !ids.outlined_in_symbols.contains(id)));
    if shown.is_some() || !ids.live.iter().any(|id| ids.outlined.contains(id)) {
        return None;
    }
    let live: std::collections::HashSet<_> = ids.live.iter().copied().collect();
    let mut art = (**n).clone();
    mark_converted_type(&mut art, &live);
    Some(Arc::new(art))
}

/// `art`, a symbol instance's copy of its symbol's art, with the groups of converted type in it
/// that share an id with live type in it marked as converted type ([`outline_type_art`]). The
/// marks are read only in Outline view.
pub(crate) fn converted_type_marked(symbols: &SymbolBoxes<'_>, mut art: Node) -> Node {
    let mut ids = TypeIds::default();
    type_ids(symbols, &art, false, &mut ids);
    if ids.live.iter().any(|id| ids.outlined.contains(id)) {
        let live: std::collections::HashSet<_> = ids.live.iter().copied().collect();
        mark_converted_type(&mut art, &live);
    }
    art
}

/// Mark the groups of converted type in `n` and its members whose id is in `live` as converted
/// type ([`outline_type_art`]).
fn mark_converted_type(n: &mut Node, live: &std::collections::HashSet<vectorcraft_doc::NodeId>) {
    if matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) {
        return;
    }
    if n.extras().type_outlines && live.contains(&n.id) {
        n.extras_mut().converted_type = true;
    }
    for c in n.children_mut().into_iter().flatten() {
        mark_converted_type(Arc::make_mut(c), live);
    }
}

/// The ids [`outline_type_art`] reads.
#[derive(Default)]
struct TypeIds<'a> {
    /// Live type.
    live: Vec<vectorcraft_doc::NodeId>,
    /// Groups of type converted to outlines ([`vectorcraft_doc::NodeExtras::type_outlines`]) in
    /// the object and its members.
    outlined: std::collections::HashSet<vectorcraft_doc::NodeId>,
    /// Groups of type converted to outlines in the art of the symbols that the object's instances
    /// and the inline graphics of its type show.
    outlined_in_symbols: std::collections::HashSet<vectorcraft_doc::NodeId>,
    /// The symbols whose art has been read, with the fewest symbols' art the walk was inside when
    /// it read each: a symbol is read again only when the walk reaches it inside fewer, where the
    /// depth limit leaves more of its art to read.
    seen: std::collections::HashMap<&'a str, usize>,
    /// How many symbols' art the walk is inside: it reads no deeper than
    /// [`vectorcraft_doc::depth::MAX_DEPTH`].
    depth: usize,
}

/// Add the ids of `n` to `ids`, `in_symbol` when `n` is in a symbol's art.
fn type_ids<'a>(symbols: &SymbolBoxes<'a>, n: &Node, in_symbol: bool, ids: &mut TypeIds<'a>) {
    let shown = |symbol: &str, ids: &mut TypeIds<'a>| {
        if ids.depth < vectorcraft_doc::depth::MAX_DEPTH
            && let Some(s) = symbols.symbol(symbol)
            && ids.seen.get(s.name.as_str()).is_none_or(|&read_at| ids.depth < read_at)
        {
            ids.seen.insert(s.name.as_str(), ids.depth);
            ids.depth += 1;
            type_ids(symbols, &s.art, true, ids);
            ids.depth -= 1;
        }
    };
    match &n.kind {
        NodeKind::Text(t) => {
            ids.live.push(n.id);
            t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| shown(&i.symbol, ids));
        }
        NodeKind::SymbolInstance { symbol, .. } => shown(symbol, ids),
        _ => {
            if n.extras().type_outlines {
                if in_symbol { &mut ids.outlined_in_symbols } else { &mut ids.outlined }.insert(n.id);
            }
            for c in n.children().into_iter().flatten() {
                type_ids(symbols, c, in_symbol, ids);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RenderOptions;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Document, color::BlendMode};

    /// Outline view reads the type in symbols nested as deep as symbols draw, and no deeper.
    #[test]
    fn outline_type_ids_stop_at_the_symbol_depth_limit() {
        use vectorcraft_doc::text::{CharStyle, TextObject};
        let depth = vectorcraft_doc::depth::MAX_DEPTH;
        for (levels, read) in [(depth, true), (depth + 1, false)] {
            let mut d = Document::new(100.0, 100.0);
            let text = d.alloc_id();
            let t = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", CharStyle::default());
            let mut art = Node::new(text, NodeKind::Text(Box::new(t)));
            // Symbol S0 holds the type; each symbol after it holds an instance of the one before.
            for i in 0..=levels {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("S{i}"), art: Arc::new(art) });
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: craft_geom::Affine::IDENTITY });
                art = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
            }
            let top = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("S{levels}"), xf: craft_geom::Affine::IDENTITY }));
            let mut out = vec![];
            outline_type_art(&d.symbol_boxes(), &top, &mut out);
            assert_eq!(out.contains(&text), read, "{levels} levels");
            if read {
                continue;
            }
            // S2 is reached first at the limit, where its art is not read, then directly.
            let mut instance =
                |name: String| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: craft_geom::Affine::IDENTITY }));
            let members = vec![instance(format!("S{levels}")), instance("S2".into())];
            let both = Arc::new(Node::group(d.alloc_id(), members));
            let mut out = vec![];
            outline_type_art(&d.symbol_boxes(), &both, &mut out);
            assert!(out.contains(&text), "a symbol reached again nearer the top is read");
        }
    }

    /// The node a path is painted from hides a Transform effect left out past the effect budget,
    /// so the drop shadow before it is drawn with its own offset and blur, as the art stays.
    #[test]
    fn a_path_paints_from_the_transforms_that_moved_it() {
        use craft_geom::{Anchor, PathData, Point, SubPath};
        let anchors = (0..=30_000)
            .map(|i| {
                let x = 2.0 * f64::from(i);
                Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
            })
            .collect();
        let path = PathData::single(SubPath::new(anchors, true));
        let mut n = Node::path(
            vectorcraft_doc::NodeId(1),
            path.clone(),
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vectorcraft_color::Paint::None, 0.0),
        );
        n.appearance.effects = vec![
            vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 10, "y": 5, "blur": 4}), visible: true },
            vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"scaleH": 100000, "scaleV": 100000}),
                visible: true,
            },
        ];
        let doc = Document::new(100.0, 100.0);
        let bp = path.to_bezpath();
        let (g, carry) = effected_path_carrying(&doc, &n, &bp);
        assert_eq!(g.bounding_box(), bp.bounding_box(), "the art stays where it is");
        let paints = carried(&n, &carry).expect("the Transform effect is hidden");
        match effects::raster_effects(&paints.appearance.effects).first() {
            Some(RasterFx::DropShadow { dx, dy, blur, .. }) => assert!((*dx, *dy, *blur) == (10.0, 5.0, 4.0), "{dx} {dy} {blur}"),
            other => panic!("expected a drop shadow, got {other:?}"),
        }
    }

    #[test]
    fn uncached_darkness_shadow_subtracts_before_separate_opacity() {
        let doc = Document::new(100.0, 100.0);
        let symbols = doc.symbol_boxes().quick();
        let opts = RenderOptions::default();
        let frame = Frame {
            mt: false,
            exact_pans: true,
            patch: None,
            neutral_editor_marks: false,
            editor_reference: 255,
            unseparated_art: None,
            editor_marks: None,
            unseparated: None,
            bitmap_source: None,
            mask_source: None,
            brush_plate: None,
            blended_editor_marks: None,
            editor_probe: None,
            blending_editor_marks: false,
            doc: &doc,
            symbols: &symbols,
            view: Affine::IDENTITY,
            visible: Rect::new(0.0, 0.0, 100.0, 100.0),
            px: 1.0,
            coarser: 1.0,
            opts: &opts,
            hidden_inputs: Frame::hidden_inputs(&opts),
            ink: crate::Ink::Display,
            output: Affine::IDENTITY,
            plates: None,
        };
        let mut ctx = frame.offscreen_context(100, 100);
        let mut r = Renderer::new();
        let fx =
            RasterFx::DropShadow { mode: BlendMode::Normal, opacity: 0.5, dx: 40.0, dy: 0.0, blur: 0.0, color: Color::BLACK, darkness: Some(0.25) };
        let source = Rect::new(10.0, 10.0, 30.0, 30.0);
        r.draw_shadow_filter(&mut ctx, &frame, &fx, source, true, &mut |_, c, f| {
            c.set_transform(f.view);
            c.set_paint(f.ink.color(&Color::rgb(0.8, 0.4, 0.2), 1.0));
            c.fill_rect(&source);
        });
        ctx.flush();
        let mut pm = vello_cpu::Pixmap::new(100, 100);
        ctx.render(&mut pm, &mut r.resources);
        let px = pm.data()[20 * 100 + 60];
        assert!(px.r.abs_diff(70) <= 1 && px.g.abs_diff(19) <= 1 && px.b == 0 && px.a.abs_diff(128) <= 1, "{px:?}");
        assert!(r.shadows.is_empty());
    }
}
