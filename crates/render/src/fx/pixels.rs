use super::bounds::{apply_carrying, item_effects, item_raster, painted_item_box};
use super::entries::{
    Content, DocInputs, Drawn, Inputs, ItemGeom, KeptImage, KeptMode, Made, Reads, ShadowEntry, StackPart, feather_outline, fx_raster_budget,
    raster_bytes,
};
use super::painted::{AROUND_REACH, filter_art, spread_over, spread_over_paint};
use super::raster::{
    BandPixels, BandRasterRequest, BitmapPasses, DRAG_PIXEL_BUDGET, MAX_RASTERIZE, PIXEL_BUDGET, PixelEntry, SharedCharges, TileId, ViewCrop,
    add_rasterize_band_fallbacks, band_work_fallbacks, content_changing, doc_raster_ppi, drag_scale, draw_placed, draw_scaled, draws_in_bands,
    filter_region, filter_region_within, filter_spread, grid_start, hard_edged, image_bands, image_grid, image_size, kept_image_owner, linear_key,
    margin_view, note_band_work_fallback, paint_scaled, pan_margin, rasterize_band_fallbacks, rasterize_budget, reads_bounds, reads_whole_color,
    restore_band_work_fallbacks, restore_rasterize_band_fallbacks, separate_pixels, separated_plane, tile_raster_side, tile_scale,
    transparent_bitmap, view_margin,
};
#[cfg(test)]
use super::raster::{RASTERIZED, RASTERIZED_FROM_FRAME};
use super::work::RepeatCharge;
use super::{
    Affine, AppearanceItem, Arc, BezPath, Channels, DefaultHasher, Document, FillRule, Frame, GeomContext, Hash, Hasher, Ink, Node, PixelFx,
    RasterFx, Rect, RenderContext, Renderer, Shape, blend_mode, effects, fill_rule, paint, peniko,
};
use crate::definitions::DefinitionHashes;
use crate::effects::stroke::{note_lobe_fallback, with_lobe_fallback, without_lobe_fallback};
use crate::made_art::MadeArt;
use crate::pattern::with_nesting;
use crate::placed_document::Expansions;
use crate::thin::Outline;
use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::sync::OnceLock;
use vectorcraft_doc::contour_corners::{painted_box, region_box};
use vello_cpu::Pixmap;

/// How many shadows a renderer keeps before it looks for those of objects no longer drawn ([`Renderer::sweep_shadows`]).
pub(crate) const SHADOWS_UNSWEPT: usize = 16;

/// The options that draw the art of Separations Preview's frame `f` in its own colors.
fn plate_source_options(f: &Frame) -> crate::RenderOptions {
    crate::RenderOptions { proof: None, overprint_preview: true, ..f.opts.clone() }
}

/// Separations Preview's frame `f` drawing art in its own colors, with `opts` from
/// [`plate_source_options`].
fn plate_source<'a>(f: &Frame<'a>, opts: &'a crate::RenderOptions) -> Frame<'a> {
    Frame {
        ink: f.ink.screen(),
        opts,
        doc: f.bitmap_source.map_or(f.doc, crate::SymbolBoxes::document),
        brush_plate: match f.bitmap_source {
            Some(symbols) => symbols.document().brush_plate.as_ref().filter(|plate| !plate.is_postscript()),
            None => f.brush_plate,
        },
        symbols: f.bitmap_source.unwrap_or(f.symbols),
        plates: None,
        unseparated: None,
        bitmap_source: None,
        unseparated_art: None,
        ..*f
    }
}

/// The ink whose planes the source art of a frame from [`plate_source`] is blended in, with the
/// frame's darkness: that of a CMYK document.
fn plate_source_ink(source: &Frame) -> Option<Ink> {
    (source.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk).then(|| source.ink.planes()[0])
}

/// The content to filter. An inner glow's output has an enclosing clip, while a shadow can spread beyond its content.
pub(super) enum FilterReach {
    Clipped(Rect),
    Spreads(Rect),
    PlainDropShadow(Rect),
}

/// An image on its own grid, stored as premultiplied RGBA bytes, columns and rows.
type RasterImage = (Vec<u8>, usize, usize);

/// The grid the first effect reads, or the point already reached by the pixel draw.
enum SourceGrid {
    /// Content drawn on the output raster's grid, ready for the first effect.
    Output,
    /// A Rasterize image on its own grid, ready to compose into the output raster.
    Image(std::rc::Rc<RasterImage>, Rect),
    /// A banded Rasterize image already composed into the output raster.
    Composed,
    /// The coverage draw has completed the effect chain.
    Filtered,
}

/// Pack one bit per live pixel with nonzero alpha.
fn bitmap_cutoff(live: &[u8]) -> Vec<u8> {
    live.as_chunks::<4>().0.chunks(8).map(|chunk| chunk.iter().enumerate().fold(0, |bits, (i, p)| bits | (u8::from(p[3] > 0) << i))).collect()
}

/// Keep normalized alpha where the live Bitmap has nonzero alpha.
fn mask_bitmap_coverage(coverage: &mut [u8], cutoff: Vec<u8>) {
    let kept = cutoff.into_iter().flat_map(|byte| (0..8).map(move |i| byte & (1 << i) != 0));
    for (out, kept) in coverage.as_chunks_mut::<4>().0.iter_mut().zip(kept) {
        *out = [0, 0, 0, if kept { out[3] } else { 0 }];
    }
}

/// The live alpha of a Bitmap on the output grid.
enum BitmapCutoff {
    /// A smaller image cell retains the normalized geometry of the output pixel.
    Mask(Vec<u8>),
    /// A resolved image cell retains its quantized alpha, including image boundary coverage.
    Alpha(Vec<u8>),
}

/// Cutoffs recorded or read at each Bitmap step in a pixel chain.
enum ChainCoverage<'a> {
    /// Run a normal effect chain.
    Draw,
    /// Record each Bitmap step's live cutoff.
    Save(&'a mut VecDeque<BitmapCutoff>),
    /// Read each Bitmap step's live cutoff.
    Apply(&'a mut VecDeque<BitmapCutoff>),
}

impl ChainCoverage<'_> {
    /// Save or apply the cutoff for this step. A native coverage image already has its cutoff.
    fn bitmap_step(&mut self, pixels: &mut [u8], native: bool, resolved: bool) {
        match self {
            Self::Draw => {}
            Self::Save(cutoffs) => {
                let cutoff = if resolved && !native {
                    BitmapCutoff::Alpha(pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect())
                } else {
                    BitmapCutoff::Mask(bitmap_cutoff(pixels))
                };
                cutoffs.push_back(cutoff);
            }
            Self::Apply(cutoffs) => match cutoffs.pop_front().filter(|_| !native) {
                Some(BitmapCutoff::Mask(cutoff)) => mask_bitmap_coverage(pixels, cutoff),
                Some(BitmapCutoff::Alpha(alpha)) => {
                    for (out, a) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(alpha) {
                        *out = [0, 0, 0, a];
                    }
                }
                None => {}
            },
        }
    }
}

/// The frame that plans an image grid and the frame for its output pixmap.
struct PixelDraw<'a, 'f> {
    /// Frame whose view and output determine whole-image or banded drawing.
    plan: &'a Frame<'f>,
    /// Frame that draws at the effect raster's resolution when there is no initial image.
    output: &'a Frame<'f>,
    /// The dimensions of the output pixmap.
    size: (u16, u16),
    /// The output pixmap's placement and the effects' scale.
    space: &'a effects::PixelSpace,
}

/// The work counters that the live and coverage draws share, apart from band pixels.
type BitmapWork = (u64, u64, u64, u64, u32, u64, RepeatCharge);

/// The work charged before draws of the same content that count once ([`Renderer::draw_work`]).
pub(crate) struct DrawWork {
    counters: BitmapWork,
    placements: crate::placed_document::Expansions,
    made: MadeArt,
    band_pixels: BandPixels,
    band_shared: SharedCharges,
}

impl DrawWork {
    /// These charges, with each counter raised to that of `other`.
    pub(super) fn with_most_work(self, other: &Self) -> Self {
        let mut placements = other.placements.clone();
        placements.merge_seen(&self.placements);
        let ((a, b, c, d, e, g, charge), other, most_made) = (self.counters, other.counters, other.made);
        Self {
            counters: (a.max(other.0), b.max(other.1), c.max(other.2), d.max(other.3), e.max(other.4), g.max(other.5), charge.max(other.6)),
            made: self.made.max(most_made),
            placements,
            ..self
        }
    }
}

const WIDE_DRAG_SHADOW_PIXEL_BUDGET: f64 = 500_000.0;
const WIDE_DRAG_SHADOW_MIN_SIGMA: f64 = 64.0;

#[cfg(test)]
thread_local! {
    static STROKE_ROW_OUTLINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static GAUSSIAN_BLUR_DRAWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(super) static PIXEL_CONTENT_BUDGET: std::cell::Cell<f64> = const { std::cell::Cell::new(PIXEL_BUDGET) };
    /// The raster buffer the bands compose into.
    pub(super) static BAND_DESTINATION: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Image-stack work charged in each band for tests of the ink passes.
    pub(super) static BAND_STACK_WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Most pixels the raster of [`Renderer::pixel_content`] holds: [`PIXEL_BUDGET`].
pub(super) fn pixel_content_budget() -> f64 {
    #[cfg(test)]
    {
        PIXEL_CONTENT_BUDGET.get()
    }
    #[cfg(not(test))]
    {
        PIXEL_BUDGET
    }
}

/// The pixels to count on for a raster of [`Renderer::pixel_content`] cropped to the view: a drag's
/// keeps to [`DRAG_PIXEL_BUDGET`] and may cover twice the view with what the effects look at around it.
pub(super) fn crop_budget(dragging: bool) -> f64 {
    if dragging { 0.5 * DRAG_PIXEL_BUDGET } else { pixel_content_budget() }
}

/// How many stroke rows built a separate outline for their raster effects on this thread.
#[cfg(test)]
pub(super) fn stroke_row_outlines() -> usize {
    STROKE_ROW_OUTLINES.get()
}

/// A hash of `doc`'s swatch and pattern names, global paints, spot ink identities, and the
/// Spot Colors option those colors depend on.
pub(crate) fn paint_names(doc: &Document) -> u64 {
    let mut h = DefaultHasher::new();
    doc.spot_use_lab.hash(&mut h);
    doc.swatches_iter().for_each(|s| {
        (&s.name, s.spot).hash(&mut h);
        if s.global {
            format!("{:?}", s.paint).hash(&mut h);
        } else if s.spot {
            s.paint.color().is_some().hash(&mut h);
        }
    });
    doc.patterns.iter().for_each(|p| p.name.hash(&mut h));
    h.finish()
}

/// Whether a raster of content filtered by `chain` can move with its object
/// ([`Renderer::move_pixel_content`]): not under De-Interlace, nor under a Rasterize first in the
/// chain.
fn movable(chain: &[&RasterFx]) -> bool {
    !chain.iter().any(|fx| matches!(fx, RasterFx::Pixel(PixelFx::DeInterlace { .. }))) && !matches!(chain.first(), Some(RasterFx::Rasterize(_)))
}

/// The device pixels a frame onto `screen` shows of content reaching `full`, against the device
/// position `at` of the content's anchor. Each side where `screen` cuts the content includes one
/// device pixel for placement rounding and, for raster scale `k` below 1, `ceil(1 / k)` more for
/// bilinear sampling, up to the content's edges. Uncut sides stay at the content's edges.
fn shown(full: Rect, screen: Rect, at: craft_geom::Point, k: f64) -> Rect {
    let s = full.intersect(screen);
    let margin = if k < 1.0 { 1.0 + (1.0 / k).ceil() } else { 1.0 };
    let cut = |c: bool| if c { margin } else { 0.0 };
    Rect::new(s.x0 - cut(screen.x0 > full.x0), s.y0 - cut(screen.y0 > full.y0), s.x1 + cut(screen.x1 < full.x1), s.y1 + cut(screen.y1 < full.y1))
        .intersect(full)
        - at.to_vec2()
}

/// Whether `outer` holds all of `inner`, to a millionth of a pixel: the edges of moved content,
/// against its anchor, can differ by rounding.
fn holds(outer: Rect, inner: Rect) -> bool {
    let e = 1e-6;
    outer.x0 <= inner.x0 + e && outer.y0 <= inner.y0 + e && outer.x1 + e >= inner.x1 && outer.y1 + e >= inner.y1
}

impl Renderer {
    /// Marks a band for rejection when an effect's reduced grid can vary between bands.
    /// The frame-resolution retry stays out of caches because a smaller crop can fit the budget.
    pub(super) fn rejects_reduced_band_effect(&mut self, scale: f64) -> bool {
        if scale < 1.0 && self.rasterize_band.is_some() && !self.rasterize_band_fixed_grid {
            if matches!(self.rasterize_band, Some(crate::RasterizeBand::Drawing)) {
                self.rasterize_band = Some(crate::RasterizeBand::WorkDenied);
            }
            return true;
        }
        false
    }

    /// The key of the raster kept for effect `slot` of `n`, painted in `ink` in frame `f`. The ink
    /// passes of a transparent Bitmap effect keep theirs apart: transparent Bitmap effects nested in
    /// it read their content in screen colors, and as outermost ones blended in inks
    /// ([`Self::paint_in_inks`]).
    pub(super) fn raster_key(&self, f: &Frame, n: &Node, slot: usize, ink: Ink) -> crate::frame::RasterKey {
        (std::ptr::from_ref(n) as usize, slot, ink, f.raster_neutral_marks(n), self.bitmap_ink_pass, f.opts.plans_coverage())
    }

    /// Whether kept pixel rasters and view copies draw in frame `f` only at the current sampling
    /// phase: in an exact frame and while the ink passes are drawn again ([`Renderer::ink_retry`]).
    fn exact_pixel_pans(&self, f: &Frame) -> bool {
        f.exact_pans || self.ink_retry
    }

    /// Records fractional reuse and lower-resolution whole-object rebuilds per cached content
    /// and ink plane during paired passes of a frame that is not exact.
    fn note_ink_pan_reuse(&mut self, f: &Frame, key: Option<crate::frame::RasterKey>, fractional: bool, rebuilt: bool) {
        let Some(seen) = self.ink_pan_reuse.as_mut().filter(|_| !f.exact_pans && (fractional || rebuilt)) else { return };
        let Some((node, slot, ink, ..)) = key else { return };
        let plane = match ink.base() {
            Ink::Cmy => 0,
            Ink::K => 1,
            _ => return,
        };
        let entry = seen.entry((node, slot)).or_insert(crate::InkPanReuse { fractional: [false; 2], rebuilt: [false; 2] });
        entry.fractional[plane] |= fractional;
        entry.rebuilt[plane] |= rebuilt;
    }

    /// Paint `content` through the content-changing effects of `rfx` (Gaussian Blur, Feather, the
    /// Photoshop-style filters and Rasterize) in stack order on its pixels: rendered offscreen over
    /// all it can reach, filtered on the CPU and drawn back. A Rasterize first in the chain draws the
    /// content on its image's own grid instead ([`Self::rasterize_image`]) when that image is within
    /// the limits below; content with a [`Kept`] image draws that image after its first draw. The
    /// raster holds at most [`PIXEL_BUDGET`] pixels and [`crate::MAX_RASTER_SIDE`] a side: content
    /// over the budget is cropped to the view (content with a [`Kept`] image to its window) when
    /// every effect only looks nearby, and content still over either limit is rendered at a lower
    /// resolution. A raster of the whole content is cached while the object, the zoom and what the
    /// content reads ([`Inputs`]) stay the same (panning only moves it; at a lower resolution, with
    /// the same output linear coefficients, onto whole pixels after a pan by whole view and output
    /// pixels with the same raster origin, scale and size as a fresh render, and in
    /// screen views resampled at the pan's offset after a pan by part of a pixel,
    /// [`PixelEntry::pan`]), and at full resolution while interacting
    /// after the content only moved ([`Self::move_pixel_content`]). One at a
    /// lower resolution draws through its copy resampled
    /// to the view's pixels ([`Self::draw_kept`]). A cropped raster is cached while the object, the
    /// zoom and what the content reads stay the same and a pan keeps the view inside the rect it
    /// was made for ([`PixelEntry::view`]): the view, and for a raster cropped to it that is made
    /// again at the same zoom and rotation, outside a drag and for content without a [`Kept`] image,
    /// the view with [`pan_margin`] around it. A cropped one at a lower resolution is kept
    /// resampled to the view's pixels ([`Self::resampled`]).
    /// While dragging, content without such a raster to draw renders within [`DRAG_PIXEL_BUDGET`]
    /// pixels and is not cached, except content cropped to the view whose raster can move: its
    /// raster covers the view with [`pan_margin`] around it, and the drag's later frames move it with
    /// the object while what they show of it lies within ([`PixelEntry::valid`]).
    pub(super) fn pixel_content(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        content: &Content,
        rfx: &[RasterFx],
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        content.set_seen_letters_grid(None);
        let chain: Vec<&RasterFx> = rfx.iter().filter(content_changing).collect();
        if self.draw_split_raster(ctx, f, content) {
            return;
        }
        // Content kept with an image over the limits is drawn in the split's frame, over where the
        // effects after the split take it from, then placed in this one.
        let call = f.view;
        let split_frame;
        let (f, screen, tile_side) = match content.kept.and_then(|k| k.frame.map(|frame| (k, frame))) {
            Some((kept, (view, px, coarser))) => {
                split_frame = Frame { exact_pans: true, view, visible: kept.window, px, coarser, ..*f };
                (&split_frame, view.transform_rect_bbox(kept.window), kept.tile_side)
            }
            None => (f, Rect::new(0.0, 0.0, ctx.width() as f64, ctx.height() as f64), self.tile_side),
        };
        // A Bitmap image on a transparent background is clear where the art's color is light, and
        // the filters that draw the art again from its tones choose their colors by it, which one
        // ink plane alone does not show: the content and effects draw in screen colors, and the
        // result is separated into the plane.
        let ink = f.ink;
        // The colors that tell apart the images kept for one object ([`TileId::image`]).
        let colors = (ink, f.plates.is_some(), self.bitmap_ink_pass);
        let separated = separated_plane(ink, &chain);
        // Separations Preview prepares vector paints in the visible plates. These effects must draw
        // their original source instead, and show the finished image through the same tables as Rasterize.
        let plate = f.plates.filter(|p| separated.is_none() && p.separation_proof().is_some() && chain.iter().any(|fx| reads_whole_color(fx)));
        let source_opts = plate.map(|_| plate_source_options(f));
        let screen_colors = match &source_opts {
            Some(opts) => plate_source(f, opts),
            None => Frame { ink: separated.map_or(ink, Ink::screen), ..*f },
        };
        let f = &screen_colors;
        let source_ink = if plate.is_some() { plate_source_ink(f) } else { separated };
        let mut paint = |r: &mut Self, ctx: &mut RenderContext, frame: &Frame| r.paint_content(ctx, frame, source_ink, &mut *paint);
        let paint = &mut paint;
        // Where the result can paint.
        let reach = spread_over(&chain, content.reach);
        let full = f.view.transform_rect_bbox(reach).inflate(AROUND_REACH, AROUND_REACH);
        if !(full.area().is_finite() && full.x1 > screen.x0 && full.y1 > screen.y0 && full.x0 < screen.x1 && full.y0 < screen.y1) {
            return;
        }
        let budget = pixel_content_budget();
        let fits = full.area() <= budget;
        // Device pixels from a pixel to the content deciding it (`None`: anywhere).
        // De-Interlace's field lines and Color Halftone's pixels: the rows of the document's
        // raster grid (1 to 2400 ppi).
        let ppi = doc_raster_ppi(f.doc);
        let line = 72.0 / ppi;
        // The pixels an effect looks across whatever their size are wider in a raster over the budget.
        let (size, around_budget) = margin_view(tile_side, (screen.width(), screen.height()), crop_budget(f.opts.dragging));
        let margin = view_margin(chain.iter().copied(), line, f.own_px(), size, around_budget).map(|(m, _)| m);
        let linear = linear_key(f.view);
        let key = content.cache.filter(|_| !content.part.cropped).map(|slot| self.raster_key(f, content.node, slot, ink));
        let band_request = BandRasterRequest::new(f, screen).filter(|_| self.rasterize_band.is_none());
        // Made again at this zoom and rotation (after a pan), a raster cropped to the view covers a
        // margin around the view too, so that later pans within the margin draw it.
        // A draw that can plan bands uses the same crop whether the cache is warm or cold.
        let again = band_request.is_none()
            && key.and_then(|key| self.pixel_fx.get(&key)).is_some_and(|e| e.linear == linear && e.valid.is_none())
            && content.kept.is_none_or(|k| k.shared)
            && !f.opts.dragging
            && tile_side.is_none();
        // A drag's raster of content cropped to the view covers a margin around the view too, of
        // twice the view's area with the reach around it, and is kept: the drag's later frames move
        // it with the object while what they show of it lies within.
        let drag_margin = margin
            .filter(|_| f.opts.dragging && f.opts.interacting && !fits && key.is_some() && content.kept.is_none() && movable(&chain))
            .map(|m| {
                let (w, h) = (screen.width(), screen.height());
                pan_margin((w, h), m, 2.0 * (w + 2.0 * m) * (h + 2.0 * m), f64::from(crate::MAX_RASTER_SIDE))
            })
            .filter(|e| *e > 0.0);
        let drag_keep = drag_margin.is_some();
        let room = match (margin, drag_margin) {
            (_, Some(e)) => screen.inflate(e, e),
            (Some(m), None) if !fits && again => {
                let e = pan_margin((screen.width(), screen.height()), m, budget, f64::from(crate::MAX_RASTER_SIDE));
                screen.inflate(e, e)
            }
            _ => screen,
        };
        let crop_margin = margin.filter(|_| !fits);
        let region = match crop_margin {
            Some(m) => full.intersect(room.inflate(m, m)),
            _ => full,
        };
        // The origin and the sizes, rounded to 2^-20 device pixels, keep the raster's place, dimensions
        // and filter scale stable across whole-pixel pans that leave rounding error in the view. Origin
        // ties round to even steps, so whole-pixel shifts round alike across zero. Origins of 2^32 pixels
        // or more in magnitude are kept as they are. Size fractions round ties away from zero.
        let snap_origin = |v: f64| if v.abs() < 4_294_967_296.0 { (v * 1_048_576.0).round_ties_even() / 1_048_576.0 } else { v };
        let round_size = |v: f64| v.trunc() + (v.fract() * 1_048_576.0).round() / 1_048_576.0;
        let most = crop_margin.map_or(1.0, |m| tile_scale(tile_side, m, full, budget));
        let origin = f.view.translation();
        let (x0, y0) = if most < 1.0 {
            (grid_start(region.x0, origin.x, 1.0 / most), grid_start(region.y0, origin.y, 1.0 / most))
        } else {
            (snap_origin(region.x0).floor(), snap_origin(region.y0).floor())
        };
        let (rw, rh) = (round_size((region.x1 - x0).max(1.0)), round_size((region.y1 - y0).max(1.0)));
        // (vello_cpu panics drawing near `u16::MAX` pixels a side.)
        let side = f64::from(crate::MAX_RASTER_SIDE);
        let k = (budget / (rw * rh)).sqrt().min(side / rw).min(side / rh).min(most);
        #[cfg(test)]
        super::raster::note_tile_grid(tile_side, k, (x0, y0), origin);
        // A band's padded view can contain the whole effect while another band crops it and uses a different grid.
        if crop_margin.is_some() && self.rejects_reduced_band_effect(k) {
            return;
        }
        let (w, h) = ((rw * k).ceil().clamp(1.0, side), (rh * k).ceil().clamp(1.0, side));
        // The scale of a drag's kept raster: 1 when the frame's region fits the drag's budget at full
        // resolution, else the scale at which the view, its margin and the reach around them fit
        // it, the same for each frame of the drag whatever part of the object the frame shows.
        let keep_k = drag_keep.then(|| {
            if rw * rh <= DRAG_PIXEL_BUDGET {
                return 1.0;
            }
            let around = room.inflate(margin.unwrap_or(0.0), margin.unwrap_or(0.0));
            let (aw, ah) = (around.width().ceil() + 1.0, around.height().ceil() + 1.0);
            (DRAG_PIXEL_BUDGET / (aw * ah)).sqrt().min(side / aw).min(side / ah).min(1.0)
        });
        // The cached raster: of the whole content at this zoom (at full size, or at a lower
        // resolution when an effect looks anywhere in the object), else of this view (and the margin
        // around it).
        let entire = fits || margin.is_none();
        let whole = fits && k >= 1.0;
        self.stats.view_sized += usize::from(!whole);
        let in_view = (!entire).then(|| ViewCrop::of(f.view, room));
        let stamp = self.stamp;
        let channels = match f.ink.base() {
            Ink::Cmy => effects::pixel::Channels::CmyPlane,
            Ink::K | Ink::BlackCoverage => effects::pixel::Channels::KPlane,
            Ink::Display | Ink::RichBlack | Ink::Proofed(_) if f.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk => effects::pixel::Channels::Cmyk,
            _ => effects::pixel::Channels::Rgb,
        };
        // What the content reads (as the raster kept for it found it, else found now), with the
        // channels the effects run on and, under De-Interlace, Color Halftone (its dots are sized
        // in the grid's pixels) or Rasterize, the resolution, and what the least stroke width follows.
        // The scale of a raster cropped to a tile of a picture follows the tile's size.
        let inputs = key.map(|key| {
            let reads = self.pixel_fx.get(&key).filter(|e| e.node.is(content.node)).map_or_else(|| Reads::of(content.node), |e| e.inputs.reads);
            let interlaced = chain
                .iter()
                .any(|fx| matches!(fx, RasterFx::Pixel(PixelFx::DeInterlace { .. } | PixelFx::ColorHalftone { .. }) | RasterFx::Rasterize(_)));
            self.raster_inputs(f, content.node, reads).with((
                std::mem::discriminant(&channels),
                interlaced.then_some(ppi.to_bits()),
                plate.map(|p| p.generation),
                f.coarser.to_bits(),
                tile_side.filter(|_| crop_margin.is_some()),
                // What the symbols in it charged depends on this.
                reads.can_draw_symbols().then_some(self.repeat_levels),
                // And so does what counts as made art.
                self.in_made_art,
            ))
        });
        let phase = inputs.as_ref().and_then(|inputs| f.type_phase(inputs.reads.text));
        let interacting = f.opts.interacting;
        let exact_pans = self.exact_pixel_pans(f);
        let in_place = |e: &PixelEntry, exact_pans: bool| match e.view {
            None => e.pan.map_or(whole, |_| entire && e.draws_after_pan(&Frame { exact_pans, ..*f }, k, (w, h), (x0, y0))),
            // Trimming can replace the source with a view copy sampled at a fractional offset.
            Some(v) => !whole && (!exact_pans || v.allows_exact_pans()) && (e.valid.is_some() || v.serves(f.view, screen, exact_pans)),
        };
        // A raster a drag kept draws during a drag, while what the frame shows of the content lies
        // where its pixels are right ([`PixelEntry::valid`]).
        let work = self.work_state(content, f.opts.made_art);
        let exact = |e: &PixelEntry| {
            e.linear == linear
                && in_place(e, exact_pans)
                && (e.pan.is_some() || e.phase == phase)
                && e.band_request == band_request
                && e.charge.repeats_in(&work)
                && e.valid.is_none_or(|v| f.opts.dragging && holds(v, shown(full, screen, f.view * e.anchor, e.k)))
                && e.node.is(content.node)
                && Some(&e.inputs) == inputs.as_ref()
                && (interacting || !e.moved)
                && !e.warnings.has_more_room()
        };
        // During a drag, what the frame shows of the content, against the content's anchor.
        let crop = keep_k.map(|d| (d, shown(full, screen, f.view * content.reach.origin(), d)));
        if interacting
            && (whole || crop.is_some())
            && let Some(key) = key
            && let Some(inputs) = &inputs
            && !self.pixel_fx.get(&key).is_some_and(exact)
        {
            self.move_pixel_content(f, content, key, &chain, channels, inputs, crop, paint);
        }
        if let Some(e) = key.and_then(|key| self.pixel_fx.get_mut(&key)).filter(|e| exact(e)) {
            let fractional = !in_place(e, true);
            (e.stamp, e.phase) = (stamp, phase);
            self.stats.moved += usize::from(e.moved);
            self.stats.add_contours(e.contours);
            let (image, at, k, charge) = (e.image.clone(), e.top_left(f.view, f.output), e.k, e.charge.clone());
            content.set_seen_letters_grid(e.drawn);
            e.warnings.replay();
            if e.lobe_fallback {
                note_lobe_fallback();
            }
            e.nesting.note();
            if e.image_left_out {
                self.image_left_out = self.image_left_out.map(|_| true);
            }
            self.repeat_raster_work(content, &charge);
            self.note_ink_pan_reuse(f, key, fractional, false);
            self.draw_kept(ctx, f, key, screen, (image, at, k));
            return;
        }
        self.note_ink_pan_reuse(f, key, false, entire && k < 1.0);
        // During a drag, content without a raster to draw renders within the drag's budget (#2558).
        // Its raster is kept, marked moved, only when it is cropped to the view and can move.
        let (k, w, h, key) = match (keep_k, drag_scale(f.opts.dragging, (rw, rh), k)) {
            (Some(d), _) => {
                self.stats.moved += 1;
                self.stats.previewed += usize::from(d < 1.0);
                (d, (rw * d).ceil().clamp(1.0, side), (rh * d).ceil().clamp(1.0, side), key)
            }
            (None, Some(d)) => {
                self.stats.moved += 1;
                self.stats.previewed += 1;
                (d, (rw * d).ceil().clamp(1.0, side), (rh * d).ceil().clamp(1.0, side), None)
            }
            (None, None) => (k, w, h, key),
        };
        let (wu, hu) = (w as u16, h as u16);
        // Rasterize alone is charged on its own grid, or on the output grid if it falls back.
        if !matches!(&chain[..], [RasterFx::Rasterize(_)]) && !self.take_effect_image(Some(content.node.id), u64::from(wu) * u64::from(hu)) {
            return;
        }
        let view = Affine::scale(k) * Affine::translate((-x0, -y0)) * f.view;
        let to_doc = view.inverse();
        let px = f.px / k;
        let frame = Frame { mt: false, exact_pans: true, view, visible: to_doc.transform_rect_bbox(Rect::new(0.0, 0.0, w, h)), px, ..*f };
        let (before, warnings, contours) = (self.stats.moved, crate::paint::DrawMark::now(), self.stats.contours());
        let raster_room = crate::images::RasterRoom::start();
        let work = self.start_raster_work(content);
        let outer_image_left_out = self.image_left_out.replace(false);
        let pattern_images_left_out = crate::pattern::images_left_out();
        let work_fallbacks = band_work_fallbacks();
        let (center, extent) = (content.reach.center(), 0.5 * content.reach.width().hypot(content.reach.height()));
        // The Blur Center lies in the object's bounds; a split stack's later part spreads `reach`
        // evenly, so the centre stays the same.
        let size = content.object.size().to_vec2();
        let painted = chain.iter().any(|fx| matches!(fx, RasterFx::Pixel(_))).then(content.painted).flatten();
        let space = effects::PixelSpace { to_doc, px: frame.own_px(), center, size, painted, channels, line, extent };
        let draw = PixelDraw { plan: f, output: &frame, size: (wu, hu), space: &space };
        let placement_start = self.placed_expanded.snapshot();
        let charged = feathers_loose_art(content, &chain).then(|| (self.made_art(), self.draw_work()));
        // The node can be a copy made by each renderer ([`Renderer::draw_staged`]), with the same id and effects.
        let owner = kept_image_owner(content.node, content.kept.map_or(0, |kept| kept.effects));
        let image = TileId::image(owner, colors, f.opts.plans_coverage());
        let side = tile_raster_side(tile_side, crop_margin, full, k);
        let tile = std::mem::replace(&mut self.tile_side, side);
        let (((mut pm, grid), lobe_fallback), nesting) = with_nesting(|| {
            with_lobe_fallback(|| {
                self.charge_image_once(content.kept, KeptMode::of(f.opts), image, |r| r.pixel_source(&draw, content, &chain, paint))
            })
        });
        // The art is drawn on the same grid, so the effects in it take the same scale.
        let art = if effects::render_allowance::refused() {
            None
        } else {
            charged.and_then(|charged| self.feather_art(&frame, content, &chain, (&pm, &grid, charged), paint))
        };
        self.tile_side = tile;
        // The final silhouette may sample the same live art again. Do that
        // within the raster's measured work, not after it has been finalized.
        let snapped = if effects::render_allowance::refused() || matches!(grid, SourceGrid::Filtered) {
            None
        } else {
            self.chain_letters_outline(&frame, content, &chain, &space, &grid, &placement_start)
        };
        let charge = self.end_raster_work(content, work);
        let warnings = warnings.warnings().in_raster(raster_room);
        let contours = self.stats.contours_since(contours);
        let image_left_out = self.image_left_out.unwrap_or(false) || crate::pattern::images_left_out() > pattern_images_left_out;
        self.image_left_out = outer_image_left_out.map(|outer| outer || image_left_out);
        if effects::render_allowance::refused() {
            return;
        }
        // Content drawn over moved rasters makes a moved raster, as does a drag.
        let moved = drag_keep || self.stats.moved > before;
        // What the raster is made from, for its object once it moves (`move_pixel_content`): of
        // the rasters cropped to the view or made coarser, only a drag's moves.
        let made = key.map(|_| Made {
            pixels: if (whole || drag_keep) && matches!(grid, SourceGrid::Output | SourceGrid::Image(..)) {
                pm.data_as_u8_slice().to_vec()
            } else {
                Vec::new()
            },
            fx: chain.iter().map(|fx| (*fx).clone()).collect(),
            size: content.reach.size(),
            channels: Some(channels),
            outline: feather_outline(&chain, content, content.reach.origin()),
        });
        self.apply_pixel_chain(&frame, content, &chain, &space, &mut pm, (grid, ChainCoverage::Draw, art, snapped));
        separate_pixels(separated, pm.data_as_u8_slice_mut());
        if let Some(plate) = plate {
            plate.show_rgb_pixels(&mut pm);
        }
        let image = std::sync::Arc::new(pm);
        // A raster kept for this view alone at a lower resolution than the view's is resampled to the
        // view's pixels once: each frame that draws it then copies it pixel for pixel, where sampling
        // it again across the whole view cost several times as much as a plain fill.
        let view_raster = key.is_some() && in_view.is_some() && k < 1.0 && content.kept.is_none_or(|k| k.shared) && !drag_keep;
        let (image, x0, y0, k) = match view_raster.then(|| self.resampled(f, image.clone(), (x0, y0), k, screen)).flatten() {
            Some((image, x, y)) => (image, x, y, 1.0),
            None => (image, x0, y0, k),
        };
        // A raster of the whole content at a lower resolution is kept whole for pans, and drawn
        // through its copy resampled to the view's pixels ([`Self::draw_kept`]).
        let low = key.is_some() && in_view.is_none() && k < 1.0 && content.kept.is_none_or(|k| k.shared) && !drag_keep;
        let mut kept_low = None;
        let work_fallback = band_work_fallbacks() != work_fallbacks;
        // An image over the limits keeps its frame-resolution raster for the draws after a split.
        // Each placement of a copied image draws its own raster (`Kept::shared`).
        let split_place = content
            .kept
            .filter(|kept| !kept.shared && kept.image(KeptMode::of(f.opts)).borrow().is_none())
            .map(|kept| (kept, f.view.inverse() * Affine::translate((x0, y0)) * Affine::scale(1.0 / k)));
        if let Some((kept, place)) = split_place {
            *kept.image(KeptMode::of(f.opts)).borrow_mut() = Some(KeptImage::Raster(
                image.clone(),
                (place, content.seen_letters_grid()),
                warnings.clone(),
                image_left_out,
                nesting,
                lobe_fallback,
                contours,
                work_fallback,
            ));
        }
        // A cancelled export drew part of the content, which is not kept for later frames. Nor is a
        // raster with a frame-dependent Rasterize fallback, or one drawn in a Rasterize band that is
        // being discarded. A kept raster draws on whole pixels ([`PixelEntry::top_left`]), which one on
        // the coarser grid of a picture's tiles can start between.
        if !vectorcraft_doc::cancel::is_cancelled()
            && (x0.fract(), y0.fract()) == (0.0, 0.0)
            && !work_fallback
            && charge.reusable()
            && !effects::render_allowance::refused()
            && matches!(self.rasterize_band, None | Some(crate::RasterizeBand::Drawing))
            && let Some(((key, made), inputs)) = key.zip(made).zip(inputs)
        {
            let anchor = content.reach.origin();
            let p = f.view * anchor;
            let rel = (x0 - p.x, y0 - p.y);
            let owner = content.owner.cloned().or_else(|| self.fx_owner.clone().filter(|o| std::ptr::eq(&**o, content.node)));
            let node = Drawn::of(content.node, owner.as_ref());
            // The effects saw all they look at for the pixels of the view and its margin.
            let valid = drag_keep.then(|| full.intersect(room) - p.to_vec2());
            let entry = PixelEntry {
                node,
                linear,
                anchor,
                rel,
                k,
                image: image.clone(),
                view: (!whole && !low).then(|| ViewCrop::of(f.view, room)),
                valid,
                pan: low.then(|| (f.view.translation(), f.output.translation(), linear_key(f.output))),
                exact_pans: f.exact_pans,
                phase,
                drawn: content.seen_letters_grid(),
                shown: None,
                made,
                inputs,
                moved,
                warnings,
                lobe_fallback,
                nesting,
                band_request,
                charge,
                image_left_out,
                contours,
                stamp,
            };
            self.keep_pixel_content(key, entry);
            kept_low = low.then_some(key);
        }
        match split_place {
            Some((_, place)) => {
                if f.view == call {
                    draw_scaled(self, ctx, image, (x0, y0), k)
                } else {
                    draw_placed(self, ctx, image, call * place)
                }
            }
            None => self.draw_kept(ctx, f, kept_low, screen, (image, (x0, y0), k)),
        }
    }

    /// Draw the raster kept by an earlier draw of the same part of a split stack.
    fn draw_split_raster(&mut self, ctx: &mut RenderContext, f: &Frame, content: &Content) -> bool {
        let Some(KeptImage::Raster(image, place, warnings, image_left_out, nesting, lobe_fallback, contours, work_fallback)) =
            content.kept.and_then(|k| k.image(KeptMode::of(f.opts)).borrow().clone())
        else {
            return false;
        };
        let (place, drawn) = place;
        if let Some(kept) = content.kept {
            self.charge_kept_image(kept, KeptMode::of(f.opts));
        }
        note_band_work_fallback(work_fallback);
        nesting.note();
        self.stats.add_contours(contours);
        warnings.replay();
        if lobe_fallback {
            note_lobe_fallback();
        }
        if image_left_out {
            self.image_left_out = self.image_left_out.map(|_| true);
        }
        content.set_seen_letters_grid(drawn);
        draw_placed(self, ctx, image, f.view * place);
        true
    }

    /// Paint content that Separations Preview keeps in its own colors
    /// ([`super::raster::draws_from_whole_color`]) into `ctx` with `paint`, shown on the visible `plates`.
    pub(super) fn paint_on_plates(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        plates: &crate::proof::PlateLut,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        let opts = plate_source_options(f);
        let source = Frame { mt: false, ..plate_source(f, &opts) };
        let mut off = f.offscreen_context(ctx.width(), ctx.height());
        let pm = match plate_source_ink(&source).filter(|_| !self.bitmap_ink_pass) {
            // The planes keep the art's own inks: black ink prints on the black plate alone.
            Some(ink) => {
                let [mut cmy, k] = self.inside_layer(|r| r.ink_planes(&mut off, &source, ink, paint));
                plates.show_ink_planes(&mut cmy, &k);
                cmy
            }
            None => {
                let mut pm = self.render_apart(&mut off, Default::default(), |r, off| paint(r, off, &source));
                plates.show_rgb_pixels(&mut pm);
                pm
            }
        };
        draw_placed(self, ctx, Arc::new(pm), Affine::IDENTITY);
    }

    /// Paint content into `ctx` with `paint`. For an effect that reads whole colors
    /// ([`reads_whole_color`]) being separated in a CMYK document, blend in both ink planes unless
    /// another such effect is painting its planes ([`Self::paint_in_inks`]). Otherwise paint once in
    /// `frame`, which holds screen colors when separating such an effect.
    fn paint_content(
        &mut self,
        ctx: &mut RenderContext,
        frame: &Frame,
        separated: Option<Ink>,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        match separated {
            Some(ink) if frame.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk && !self.bitmap_ink_pass => {
                self.paint_in_inks(ctx, frame, ink, paint)
            }
            _ => paint(self, ctx, frame),
        }
    }

    /// Paint content into `ctx` in both planes of `ink` and draw the two composed into screen
    /// colors, without a soft proof, so an effect that reads whole colors ([`reads_whole_color`])
    /// reads the content blended in inks ([`Self::ink_planes`]).
    fn paint_in_inks(&mut self, ctx: &mut RenderContext, frame: &Frame, ink: Ink, paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame)) {
        let [mut cmy, k] = self.ink_planes(ctx, frame, ink, paint);
        // These are offscreen artwork planes, with no display background painted beneath them.
        let opts = crate::RenderOptions { proof: None, background: None, ..frame.opts.clone() };
        let threads = self.frame_threads(cmy.width(), cmy.height());
        let (pixels, _) = crate::ink::compose(cmy.data_as_u8_slice(), k.data_as_u8_slice(), &[], &opts, threads);
        cmy.data_as_u8_slice_mut().copy_from_slice(&pixels);
        draw_placed(self, ctx, Arc::new(cmy), Affine::IDENTITY);
    }

    /// Content painted with `paint` in the CMY and K planes of `ink`, drawn through `ctx`, which is
    /// left empty. Both passes start with the same symbol, image-stack, offscreen, and band pixel
    /// allowances. A pattern tile charged earlier is free in a pass only when an earlier such effect
    /// charged it in both planes. Both passes charge the band pixels they plan to the frame. In a
    /// banded frame, both charge their stack work to it too. Within a band, the CMY pass charges
    /// extra band work and the K pass charges the band. Nested effects that read whole colors,
    /// including earlier ones in the same appearance stack, paint once in screen colors.
    fn ink_planes(
        &mut self,
        ctx: &mut RenderContext,
        frame: &Frame,
        ink: Ink,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> [Pixmap; 2] {
        let bitmap_ink_pass = std::mem::replace(&mut self.bitmap_ink_pass, true);
        let [cmy_ink, k_ink] = ink.planes();
        let inside_band = self.rasterize_band.is_some();
        let banded = !inside_band && draws_in_bands(frame.opts);
        let budgets = (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work);
        let band_work = (self.band_extra_symbol_nodes, self.band_extra_stack_work);
        let repeat_symbols = self.repeat_symbol_nodes;
        let repeat_charge = self.repeat_charge;
        let band_pixels = self.band_pixels.clone();
        let made = self.made_art();
        let placement_start = self.placed_expanded.snapshot();
        let (cmy, cmy_charge) = self.bitmap_band_pass(&band_pixels, BitmapPasses::Inks, |r| {
            r.render_apart(ctx, Default::default(), |r, ctx| paint(r, ctx, &Frame { ink: cmy_ink, ..*frame }))
        });
        ctx.reset();
        (self.twice_drawn, self.offscreen_live, self.offscreen_budget) = (budgets.1, budgets.2, budgets.3);
        if inside_band {
            self.band_extra_symbol_nodes = self.band_extra_symbol_nodes.saturating_add(self.symbol_nodes.saturating_sub(budgets.0));
            self.band_extra_stack_work = self.band_extra_stack_work.saturating_add(self.stack_work.saturating_sub(budgets.4));
        } else {
            (self.band_extra_symbol_nodes, self.band_extra_stack_work) = band_work;
        }
        (self.symbol_nodes, self.repeat_symbol_nodes) = (budgets.0, repeat_symbols);
        let cmy_repeat_charge = std::mem::replace(&mut self.repeat_charge, repeat_charge);
        if !banded {
            self.stack_work = budgets.4;
        }
        let cmy_placements = self.placed_expanded.snapshot();
        self.placed_expanded.replay_from(&placement_start);
        let (k, k_charge) = self.bitmap_band_pass(&band_pixels, BitmapPasses::Inks, |r| {
            r.with_ink_stack_allowance(banded, budgets.4, |r| {
                r.drawing_again(made, |r| r.render_apart(ctx, Default::default(), |r, ctx| paint(r, ctx, &Frame { ink: k_ink, ..*frame })))
            })
        });
        self.placed_expanded.finish_repeat(&cmy_placements);
        self.repeat_charge = self.repeat_charge.max(cmy_repeat_charge);
        self.charge_bitmap_passes(&band_pixels, BitmapPasses::Inks, [cmy_charge, k_charge]);
        ctx.reset();
        self.bitmap_ink_pass = bitmap_ink_pass;
        [cmy, k]
    }

    /// Draw or reuse the Rasterize image on its own grid for this draw's placements.
    fn rasterize_kept_image(
        &mut self,
        f: &Frame,
        content: &Content,
        r: &effects::Rasterize,
        rect: Rect,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Option<std::rc::Rc<RasterImage>> {
        if let Some(KeptImage::Grid(image, warnings, image_left_out, nesting, lobe_fallback, contours, work_fallback)) =
            content.kept.and_then(|k| k.image(KeptMode::of(f.opts)).borrow().clone())
        {
            if let Some(kept) = content.kept {
                self.charge_kept_image(kept, KeptMode::of(f.opts));
            }
            note_band_work_fallback(work_fallback);
            warnings.replay();
            if lobe_fallback {
                note_lobe_fallback();
            }
            if image_left_out {
                self.image_left_out = self.image_left_out.map(|_| true);
            }
            nesting.note();
            self.stats.add_contours(contours);
            let (image, drawn) = image;
            content.set_seen_letters_grid(drawn);
            return Some(image);
        }
        let (w, h) = image_size(r, rect, 72.0 / doc_raster_ppi(f.doc))?;
        if !self.take_effect_image(Some(content.node.id), u64::from(w) * u64::from(h)) {
            return None;
        }
        let warnings = crate::paint::DrawMark::now();
        let contours = self.stats.contours();
        let outer_image_left_out = self.image_left_out.replace(false);
        let pattern_images_left_out = crate::pattern::images_left_out();
        let work_fallbacks = band_work_fallbacks();
        let ((image, lobe_fallback), nesting) =
            with_nesting(|| with_lobe_fallback(|| self.rasterize_image(f, r, rect, None, paint).map(std::rc::Rc::new)));
        let left_out = self.image_left_out.unwrap_or(false) || crate::pattern::images_left_out() > pattern_images_left_out;
        self.image_left_out = outer_image_left_out.map(|outer| outer || left_out);
        if !effects::render_allowance::refused()
            && let (Some(k), Some(image)) = (content.kept, image.as_ref())
        {
            let work_fallback = band_work_fallbacks() != work_fallbacks;
            *k.image(KeptMode::of(f.opts)).borrow_mut() = Some(KeptImage::Grid(
                (image.clone(), content.seen_letters_grid()),
                warnings.warnings(),
                left_out,
                nesting,
                lobe_fallback,
                self.stats.contours_since(contours),
                work_fallback,
            ));
        }
        image
    }

    /// Keep `entry` for `key` and trim the cache, deferring trimming for a whole raster at a lower
    /// resolution until [`Self::draw_kept`] draws it.
    fn keep_pixel_content(&mut self, key: crate::frame::RasterKey, entry: PixelEntry) {
        let low = entry.pan.is_some();
        self.pixel_fx.insert(key, entry);
        if !low {
            self.trim_fx_rasters(fx_raster_budget());
        }
    }

    /// Draw `(image, at, k)` as [`draw_scaled`] draws `image` at `at`, `1 / k` device pixels a
    /// pixel. When it is the raster kept for `key` of the whole content at a lower resolution
    /// ([`PixelEntry::pan`]), in the frame `f` onto `screen`, its copy resampled to the device
    /// pixels of a frame through the same view ([`PixelEntry::shown`]) is drawn instead, made again
    /// for a frame it does not serve, which includes every frame panned by part of a pixel from
    /// the one it was made for ([`ViewCrop::serves`]).
    /// A copy that alone exceeds [`fx_raster_budget`] is not made; the raster draws scaled. When
    /// the cache exceeds its budget, [`Self::trim_fx_rasters`] replaces a frame's whole rasters
    /// with their view copies before it evicts that frame's entries, least recently drawn frames
    /// first.
    /// A raster that covers none of `screen`'s pixels draws scaled.
    fn draw_kept(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        key: Option<crate::frame::RasterKey>,
        screen: Rect,
        (image, at, k): (std::sync::Arc<vello_cpu::Pixmap>, (f64, f64), f64),
    ) {
        let Some((key, e)) = key.and_then(|key| self.pixel_fx.get(&key).filter(|e| e.pan.is_some()).map(|e| (key, e))) else {
            return draw_scaled(self, ctx, image, at, k);
        };
        let p = f.view * e.anchor;
        // An exact-pan frame draws only a copy sampled on whole pixels, as for a promoted copy;
        // otherwise the source is resampled at this frame's placement.
        let exact_pans = self.exact_pixel_pans(f);
        if let Some((_, copy, rel)) =
            e.shown.as_ref().filter(|(v, ..)| (!exact_pans || v.allows_exact_pans()) && v.serves(f.view, screen, exact_pans))
        {
            let (copy, at) = (copy.clone(), ((p.x + rel.0).round(), (p.y + rel.1).round()));
            return draw_scaled(self, ctx, copy, at, 1.0);
        }
        let covered = Rect::new(at.0, at.1, at.0 + f64::from(image.width()) / k, at.1 + f64::from(image.height()) / k).intersect(screen);
        let (w, h) = (covered.x1.ceil() - covered.x0.floor(), covered.y1.ceil() - covered.y0.floor());
        if w * h * 4.0 > fx_raster_budget() as f64 {
            if let Some(e) = self.pixel_fx.get_mut(&key) {
                e.shown = None;
            }
            self.trim_fx_rasters(fx_raster_budget());
            return draw_scaled(self, ctx, image, at, k);
        }
        match self.resampled(f, image.clone(), at, k, screen) {
            Some((copy, x, y)) => {
                if let Some(e) = self.pixel_fx.get_mut(&key) {
                    e.shown = Some((ViewCrop::sampled(f.view, screen, at), copy.clone(), (x - p.x, y - p.y)));
                }
                self.trim_fx_rasters(fx_raster_budget());
                draw_scaled(self, ctx, copy, (x, y), 1.0);
            }
            None => {
                self.trim_fx_rasters(fx_raster_budget());
                draw_scaled(self, ctx, image, at, k);
            }
        }
    }

    /// `image` as [`draw_scaled`] draws it with its top-left at (`x`, `y`) device pixels, `1 / k`
    /// device pixels a pixel, resampled to the device pixels it covers of `screen`, with their
    /// top-left. `None` when it covers none of them.
    fn resampled(
        &mut self,
        f: &Frame,
        image: std::sync::Arc<vello_cpu::Pixmap>,
        (x, y): (f64, f64),
        k: f64,
        screen: Rect,
    ) -> Option<(std::sync::Arc<vello_cpu::Pixmap>, f64, f64)> {
        let covered = Rect::new(x, y, x + f64::from(image.width()) / k, y + f64::from(image.height()) / k).intersect(screen);
        let (x0, y0) = (covered.x0.floor(), covered.y0.floor());
        let (w, h) = (covered.x1.ceil() - x0, covered.y1.ceil() - y0);
        let side = f64::from(crate::MAX_RASTER_SIDE);
        if !((1.0..=side).contains(&w) && (1.0..=side).contains(&h)) {
            return None;
        }
        let (w, h) = (w as u16, h as u16);
        let mut off = f.offscreen_context(w, h);
        paint_scaled(&mut off, image, (x - x0, y - y0), k);
        off.flush();
        let mut pm = vello_cpu::Pixmap::new(w, h);
        off.render(&mut pm, &mut self.resources);
        Some((std::sync::Arc::new(pm), x0, y0))
    }

    /// While interacting, give `content` (cache key `key`) the filtered raster an earlier frame
    /// made at full size for its object (the same id, slot and ink, at this zoom and rotation, with
    /// the same `inputs`) when the content still draws the same pixels: made by the same
    /// effects `chain`, told of the same `channels`, from content whose bounds have the same size
    /// (and the same Feather outline against its anchor), and whose pixels are the pixels of
    /// `content` drawn into a raster placed as that one was against its anchor. The raster is kept
    /// as `content`'s, marked moved, and is drawn at the nearest whole pixel. Content under
    /// De-Interlace, or under a Rasterize first in the chain, takes none ([`movable`]).
    ///
    /// With `crop` (a drag's frame of content cropped to the view: the scale its raster is made at,
    /// and the device pixels the frame shows of the content against its anchor), the raster is
    /// instead one a drag's earlier frame kept at that scale or at full resolution
    /// ([`PixelEntry::valid`]), whose pixels the effects decided with all they look at over the
    /// part the frame shows.
    #[allow(clippy::too_many_arguments)]
    fn move_pixel_content(
        &mut self,
        f: &Frame,
        content: &Content,
        key: crate::frame::RasterKey,
        chain: &[&RasterFx],
        channels: Channels,
        inputs: &Inputs,
        crop: Option<(f64, Rect)>,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) {
        if !movable(chain) {
            return;
        }
        let (linear, stamp, anchor) = (linear_key(f.view), self.stamp, content.reach.origin());
        let outline = feather_outline(chain, content, anchor);
        let fits = |k: &crate::frame::RasterKey, e: &PixelEntry| {
            (k.1, k.2, k.3, k.4, k.5) == (key.1, key.2, key.3, key.4, key.5)
                && e.stamp < stamp
                && e.linear == linear
                && match crop {
                    None => e.k >= 1.0 && e.view.is_none(),
                    Some((scale, need)) => {
                        (e.k.to_bits() == scale.to_bits() || e.k == 1.0) && e.view.is_some() && e.valid.is_some_and(|v| holds(v, need))
                    }
                }
                && e.node.id() == content.node.id
                && e.inputs == *inputs
                && e.phase == f.type_phase(inputs.reads.text)
                && e.made.fits(chain, content.reach.size(), Some(channels), outline.as_ref())
        };
        let Some((old, rel, k, w, h)) =
            self.pixel_fx.iter().find(|(k, e)| fits(k, e)).map(|(k, e)| (*k, e.rel, e.k, e.image.width(), e.image.height()))
        else {
            return;
        };
        // The content drawn where the old content lies in its raster.
        let p = f.view * anchor;
        let view = Affine::scale(k) * Affine::translate((-(p.x + rel.0), -(p.y + rel.1))) * f.view;
        let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        let px = f.px / k;
        let frame = Frame { mt: false, exact_pans: true, view, visible, px, ..*f };
        let mut off = f.offscreen_context(w, h);
        let (before, warnings, raster_room) = (self.stats.contours(), crate::paint::DrawMark::now(), crate::images::RasterRoom::start());
        let placement_start = self.placed_expanded.snapshot();
        let refused_placements = crate::placed_document::refused_placed_expansions();
        let work = self.start_raster_work(content);
        let pm = self.render_apart(&mut off, Default::default(), |r, off| paint(r, off, &frame));
        // The frame charges the content and counts its warnings once:
        // when it draws the moved raster, or draws the content.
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
            || self.pixel_fx.get(&old).is_none_or(|e| e.made.pixels.as_slice() != pm.data_as_u8_slice())
        {
            return;
        }
        let owner = content.owner.cloned().or_else(|| self.fx_owner.clone().filter(|o| std::ptr::eq(&**o, content.node)));
        if let Some(mut e) = self.pixel_fx.remove(&old) {
            e.drawn = e.drawn.map(|(view, anti_alias)| (view * Affine::translate(e.anchor - anchor), anti_alias));
            (e.node, e.anchor, e.moved) = (Drawn::of(content.node, owner.as_ref()), anchor, true);
            (e.contours, e.charge, e.warnings) = (contours, charge, warnings);
            self.pixel_fx.insert(key, e);
        }
    }

    /// The inputs a raster of `n`'s content, which reads `reads`, is drawn with in frame `f`: the
    /// document's color mode, the color settings, the render mode ([`crate::RenderOptions::precise`]),
    /// the image mip option ([`crate::RenderOptions::image_mips`]), the edge smoothing mode,
    /// whether thin shapes are widened,
    /// whether large Rasterize images can be drawn in bands ([`draws_in_bands`]), whether
    /// the draw is inside a Rasterize band, and whether it uses a nested Rasterize image's fixed grid,
    /// the hidden objects and the instance left out during symbol editing, whether
    /// guides and template layers are left out, the guide color and style, whether Layer Options
    /// show on screen, whether dashed strokes draw as solid lines,
    /// the document's raster effects resolution (which a Rasterize or De-Interlace anywhere in the
    /// content follows), the knockout `n` inherits and, while `n` holds the isolated group,
    /// isolation mode; the pattern definitions, symbols and brush library it reads; for images and
    /// placed documents their pixels and files, the layer's Dim Images, whether images show in
    /// Outline mode ([`Self::shows_outline_images`]) and the options they are drawn with (with
    /// [`crate::RenderOptions::kept_images_only`], also which pixels and undecodable notes the
    /// image store holds); for content that holds placed documents, shows symbol art or uses
    /// brushed strokes, whether placed documents draw from background bitmaps
    /// ([`crate::placed_document::progressive_bitmaps`]) and, when progressive previews are on,
    /// how many bitmaps are ready ([`crate::placed_document::generation`]), which a canvas frame also
    /// reads for symbol and pattern art when the document's holds placed documents
    /// ([`crate::placed_document::reads_later`]), with how many pauses of files that could not be read
    /// have ended ([`crate::placed_document::pauses_ended`]); for placed documents in the content or its opacity
    /// masks, in the symbol and pattern art it shows and in the brush art it uses, the installed
    /// plug-ins that effects in the placed art draw with; for type and
    /// placed documents the fonts, hyphenation exceptions, overprint preview, Discard White
    /// Overprint and substitution highlights; and the plug-ins installed, with the names of the
    /// document's swatches and patterns and its pattern definitions, when an
    /// object in the content has a plug-in effect, when it uses brushed strokes and an object in the
    /// document's brush art has one, and when it shows symbol or pattern art and an object in the
    /// document's symbol or pattern art has one. When those plug-ins count, an installed plug-in can
    /// return painted output and the document has patterns, the content also reads what pattern art
    /// can hold ([`Reads::with_definitions`]). It also reads whether 3D effects draw at Low quality
    /// ([`crate::RenderOptions::three_d_draft`]) when it holds a 3D effect or a placed document,
    /// uses brushed strokes, or shows symbol or pattern art, and the names and kinds of the
    /// document's swatches when it has a gradient that can mix two spot inks or shows any of those.
    /// Exact-pan frames share source rasters with screen frames; fractional reuse is checked when drawing them.
    pub(crate) fn raster_inputs(&mut self, f: &Frame, n: &Node, reads: Reads) -> Inputs {
        let doc = self.doc_inputs(f.doc);
        // The frame's brush library is found before asking whether its art has a plug-in effect.
        let library = reads.brushes.then(|| self.brushes.library_key(f.doc, self.stamp));
        let plugins = reads.plugins || (library.is_some() && self.brushes.has_plugins()) || (doc.plugins && reads.shows_definitions());
        // A plug-in's painted pieces can be painted with any of the document's patterns, and
        // pattern art can hold anything. `painting_plugins` is the renderer's record of whether
        // an installed plug-in paints its pieces.
        let hashed = if plugins && !f.doc.patterns.is_empty() && self.painting_plugins { reads.with_definitions() } else { reads };
        let mut h = DefaultHasher::new();
        std::mem::discriminant(&f.doc.color_mode).hash(&mut h);
        (doc.cms, f.opts.precise, f.opts.image_mips, std::mem::discriminant(&f.opts.anti_alias), self.knockout, f.doc.raster_effects_ppi.to_bits())
            .hash(&mut h);
        // The least width of a stroke follows the supersampling factor there.
        self.shows_thin(f).then_some(self.hairline.to_bits()).hash(&mut h);
        (draws_in_bands(f.opts), self.rasterize_band.is_some(), self.rasterize_band_fixed_grid, f.opts.coverage_opacity, f.opts.coverage_bands)
            .hash(&mut h);
        // The tiles of a picture draw effects at a scale of their own ([`tile_scale`]). The size of
        // the tiles is compared where a raster follows it.
        self.tile_side.is_some().hash(&mut h);
        // Cached effects on containers can include paths made into guides, drawn in the guide
        // color and style, template layers, and sublayers drawn as their Layer Options show them.
        let o = f.opts;
        (o.hide_guides, o.guide, o.hide_templates, o.skip_templates, o.dim_templates).hash(&mut h);
        o.proof
            .as_ref()
            .and_then(|proof| Some((proof.separations.as_ref()?, &proof.target, proof.intent, proof.simulate_paper, proof.simulate_black)))
            .hash(&mut h);
        if hashed.images || hashed.placed_documents || hashed.shows_definitions() {
            f.plates.map(|plates| plates.generation).hash(&mut h);
        }
        // Reference passes share ordinary artwork rasters with the display pass. Only a
        // subtree carrying editor marks can change with the reference or visibility sample.
        if (f.neutral_editor_marks || f.editor_probe.is_some()) && crate::proof::raster_can_hold_editor_marks(f, n) {
            f.editor_reference.hash(&mut h);
            if let Some(probe) = f.editor_probe {
                (probe, f.blending_editor_marks, f.neutral_editor_marks).hash(&mut h);
            }
        }
        // Cached effects can include dashed strokes drawn as solid lines.
        f.opts.solid_dashes.hash(&mut h);
        f.hidden_inputs.hash(&mut h);
        f.opts.isolated.and_then(|_| f.doc.symbol_edit.as_ref()?.instance).hash(&mut h);
        if let Some((isolated, path)) = self.isolation_path(f)
            && n.id != isolated
            && path.contains(&n.id)
        {
            isolated.hash(&mut h);
            f.opts.isolation_dim.to_bits().hash(&mut h);
        }
        if hashed.patterns {
            doc.patterns.hash(&mut h);
        }
        if hashed.symbols {
            doc.symbols.hash(&mut h);
        }
        if let Some(tpl) = self.template_dim {
            let holds_dim_template = n
                .try_walk(&mut |c| {
                    if matches!(c.kind, vectorcraft_doc::NodeKind::Layer { template: true, dim_images: Some(_), dim_all_art: true, .. }) {
                        std::ops::ControlFlow::Break(())
                    } else {
                        std::ops::ControlFlow::Continue(())
                    }
                })
                .is_break();
            if holds_dim_template {
                tpl.to_bits().hash(&mut h);
            }
        }
        if hashed.images {
            let o = f.opts;
            (
                doc.images,
                self.image_fade().map(f32::to_bits),
                self.template_dim.map(f32::to_bits),
                o.image_smoothing(),
                o.trace_views,
                o.progressive_placed,
            )
                .hash(&mut h);
            self.shows_outline_images(f).hash(&mut h);
            o.trace_source.as_deref().hash(&mut h);
            (o.mark_undecoded_images, o.hard_image_masks).hash(&mut h);
            // With only kept pixels drawn, a raster is made again once the store holds more pixels
            // or notes an image as undecodable.
            o.kept_images_only.then(|| crate::images::store().added()).hash(&mut h);
        }
        if hashed.placed_documents {
            let progressive = crate::placed_document::progressive_bitmaps(f);
            progressive.hash(&mut h);
            if f.opts.progressive_placed {
                crate::placed_document::generation().hash(&mut h);
            }
        }
        // A canvas frame's pattern tiles and sampled art draw with progressive previews off, but show
        // the preview of a file placed in a placed file until it has been read. A raster that shows the
        // preview of a file that could not be read is made again once the file can be tried again.
        if crate::placed_document::reads_later() && (hashed.placed_documents || (doc.placed_documents && hashed.shows_definitions())) {
            (crate::placed_document::generation(), crate::placed_document::pauses_ended()).hash(&mut h);
        }
        let library = hashed.brushes.then(|| library.unwrap_or_else(|| self.brushes.library_key(f.doc, self.stamp)));
        if let Some(key) = library {
            key.hash(&mut h);
        }
        // A placed document too large to keep as a bitmap draws its art exactly, with progressive
        // previews on too. Placed documents can be in the content, in the symbol and pattern art it
        // shows and in the brush art it uses.
        if hashed.holds_placed_documents
            || (doc.placed_documents && hashed.shows_definitions())
            || (library.is_some() && self.brushes.has_placed_documents())
        {
            // The same linked art can be drawn inside a mask with its original blends.
            let [darkens_files, discards_white, _] = f.symbols.darkened_overprints();
            (darkens_files, discards_white).hash(&mut h);
            effects::plugin_revision().hash(&mut h);
            // A pattern tile that showed a placed file's saved preview is drawn again once the file is
            // read. Each draw of a tile makes its own rasters, so that it finds the files they show.
            crate::placed_document::tile_draw().hash(&mut h);
            if hashed.patterns && !f.doc.patterns.is_empty() {
                vectorcraft_doc::placed_document::reads_revision().hash(&mut h);
            }
            // Art kept while a file that a placed one links to was missing was replaced.
            vectorcraft_doc::placed_document::stand_ins_revision().hash(&mut h);
        }
        if hashed.text {
            let o = f.opts;
            let highlights = o.highlight_substitutions.then_some((
                o.highlight_substituted_fonts,
                f.doc.setup.highlight_substituted_glyphs,
                o.highlight_alternate_glyphs,
            ));
            // Color bitmap glyphs are sampled as images are (`draw_glyph_image`).
            let overprints = crate::proof::overprints(f.opts);
            (vectorcraft_text::layout_inputs(), overprints, highlights, o.image_smoothing()).hash(&mut h);
            if overprints {
                // Whether overprinting characters reach the art below a group: not in a mask.
                f.symbols.darkened_overprints()[0].hash(&mut h);
                f.doc.setup.discard_white_overprint.then_some(doc.names).hash(&mut h);
            }
        }
        if plugins {
            (effects::plugin_revision(), doc.names, doc.patterns).hash(&mut h);
        }
        if reads.three_d {
            self.three_d_draft.hash(&mut h);
        }
        if hashed.spots {
            doc.names.hash(&mut h);
        }
        Inputs { reads, key: h.finish(), brush_plate: f.brush_plate.cloned(), _doc: doc }
    }

    /// [`DocInputs`] for document `doc`: found once a frame (and again for another document drawn
    /// in it, such as a placed document's own), and kept while they stay the same.
    pub(crate) fn doc_inputs(&mut self, doc: &Document) -> Arc<DocInputs> {
        let at = (self.stamp, std::ptr::from_ref(doc) as usize);
        if let Some((_, d)) = self.doc_inputs.iter().flatten().find(|(seen, _)| *seen == at) {
            return d.clone();
        }
        let cms = vectorcraft_color::cms::active();
        let DefinitionHashes { patterns, symbols, images } = DefinitionHashes::of(doc);
        let names = paint_names(doc);
        let raster_ppi = doc.raster_ppi().to_bits();
        let found = (patterns, symbols, images, names, Arc::as_ptr(&cms) as usize, raster_ppi);
        let same = |d: &DocInputs| (d.patterns, d.symbols, d.images, d.names, d.cms, d.raster_ppi) == found;
        let place = self.doc_inputs.iter().position(|e| e.as_ref().is_some_and(|(_, d)| same(d)));
        let d = match place.and_then(|i| self.doc_inputs[i].as_ref()) {
            Some((_, d)) => d.clone(),
            None => {
                let doc_art = || doc.patterns.iter().flat_map(|p| &p.art).chain(doc.symbols.iter().map(|s| &s.art));
                let (art, pixels) = crate::definitions::held(doc);
                let plugins = doc_art().any(|a| crate::holds_plugin_effect(a));
                let placed_documents = doc_art().any(|a| crate::holds_placed_document(a));
                Arc::new(DocInputs {
                    patterns,
                    symbols,
                    images,
                    names,
                    cms: found.4,
                    raster_ppi,
                    plugins,
                    placed_documents,
                    three_d: OnceLock::new(),
                    unmeasured_symbols: OnceLock::new(),
                    _held: (art, pixels, Arc::downgrade(&cms)),
                })
            }
        };
        // Reuse the first slot for matching inputs unless its entry still serves address lookups this frame.
        if place != Some(0) || self.doc_inputs[0].as_ref().is_some_and(|(seen, _)| seen.0 == self.stamp && seen.1 != 0) {
            self.doc_inputs.swap(0, 1);
        }
        self.doc_inputs[0] = Some((at, d.clone()));
        d
    }

    /// End of a frame: drop shadows not drawn in a frame that `recent` accepts, whose object is on no page this renderer
    /// drew lately (it was edited or deleted, or its document closed). An object out of view keeps its shadow. Past 256
    /// shadows, those of objects out of view go too. Otherwise, sweep when there are more than
    /// [`SHADOWS_UNSWEPT`] shadows and twice as many as the last sweep left, or every 64 frames while shadows are kept.
    pub(crate) fn sweep_shadows(&mut self, recent: impl Fn(u64) -> bool) {
        let count = self.shadows.len();
        let due = self.stamp.saturating_sub(self.shadows_swept) >= 64;
        if count == 0 || (count <= 256 && !due && count <= SHADOWS_UNSWEPT.max(2 * self.shadows_kept)) {
            return;
        }
        self.shadows_swept = self.stamp;
        if count > 256 {
            self.shadows.retain(|_, e| recent(e.stamp));
            self.shadows_kept = self.shadows.len();
            return;
        }
        let address = |e: &ShadowEntry| match &e.node {
            Drawn::Shared(a) => Some(Arc::as_ptr(a)),
            Drawn::Copy(_) => None,
        };
        let mut unused = self.shadows.values().filter(|e| !recent(e.stamp)).peekable();
        if unused.peek().is_none() {
            self.shadows_kept = count;
            return;
        }
        let mut unused: HashSet<*const Node> = unused.filter_map(address).collect();
        // The objects `geom` holds were drawn or culled lately. A container culled whole has members that are not in it.
        let mut on_page = HashSet::new();
        let mut walked = HashSet::new();
        let mut left: Vec<&Arc<Node>> = self.geom.values().map(|e| &e.node).collect();
        while let Some(node) = left.pop() {
            if unused.is_empty() {
                break;
            }
            let at = Arc::as_ptr(node);
            if unused.remove(&at) {
                on_page.insert(at);
            }
            if walked.insert(at) {
                left.extend(node.children().into_iter().flatten());
                left.extend(node.extras().mask.iter().map(|mask| &mask.art));
                if let Some((_, background, fill, stroke)) = self.clip_paints.peek(&(at as usize)) {
                    left.extend([background, fill, stroke].into_iter().flatten());
                }
            }
        }
        self.shadows.retain(|_, e| recent(e.stamp) || address(e).is_some_and(|at| on_page.contains(&at)));
        self.shadows_kept = self.shadows.len();
    }

    /// Trim the shadow and filtered-content entries to `budget` bytes ([`fx_raster_budget`]), one
    /// frame stamp at a time from the least recently drawn: replace that stamp's whole rasters that
    /// have view copies with those copies, then, while the entries still exceed the budget, evict
    /// that stamp's entries, reduced ones included. The CMY and K entries of one content are paired
    /// for reduction and eviction, whatever their stamps, only if both start this call as
    /// lower-resolution whole-object rasters (`pan.is_some()`, `k < 1.0`) made without exact pans;
    /// a pair is reduced only when both planes have view copies.
    pub(super) fn trim_fx_rasters(&mut self, budget: usize) {
        let mut total: usize = self.shadows.values().map(|e| e.bytes()).sum::<usize>() + self.pixel_fx.values().map(|e| e.bytes()).sum::<usize>();
        if total <= budget {
            return;
        }
        let mut planes = std::collections::HashMap::<_, Vec<_>>::new();
        for (&key, e) in &self.pixel_fx {
            if matches!(key.2.base(), Ink::Cmy | Ink::K) && e.pan.is_some() && e.k < 1.0 && !e.exact_pans {
                planes.entry((key.0, key.1, key.4, key.5)).or_default().push(key);
            }
        }
        planes.retain(|_, keys| keys.iter().any(|key| key.2.base() == Ink::Cmy) && keys.iter().any(|key| key.2.base() == Ink::K));
        let shadows = self.shadows.iter().map(|(k, e)| (e.stamp, false, *k));
        let pixels = self.pixel_fx.iter().map(|(k, e)| (e.stamp, true, *k));
        let mut all: Vec<_> = shadows.chain(pixels).collect();
        all.sort_unstable_by_key(|e| e.0);
        for group in all.chunk_by(|a, b| a.0 == b.0) {
            for &(_, pixel, key) in group {
                if total <= budget {
                    return;
                }
                if !pixel {
                    continue;
                }
                let keys =
                    planes.get(&(key.0, key.1, key.4, key.5)).filter(|keys| keys.contains(&key)).map_or(std::slice::from_ref(&key), Vec::as_slice);
                // A pair is reduced only when every plane has a view copy; otherwise both keep
                // their whole rasters, and are evicted together below if still over budget.
                if keys.len() > 1 && !keys.iter().all(|key| self.pixel_fx.get(key).is_some_and(|e| e.pan.is_some() && e.shown.is_some())) {
                    continue;
                }
                for key in keys {
                    if let Some(e) = self.pixel_fx.get_mut(key).filter(|e| e.pan.is_some())
                        && let Some((view, copy, rel)) = e.shown.take()
                    {
                        total -= raster_bytes(&e.image);
                        e.image = copy;
                        e.k = 1.0;
                        e.rel = rel;
                        e.view = Some(view);
                        e.pan = None;
                    }
                }
            }
            for &(_, pixel, key) in group {
                if total <= budget {
                    return;
                }
                if pixel {
                    let keys = planes
                        .get(&(key.0, key.1, key.4, key.5))
                        .filter(|keys| keys.contains(&key))
                        .map_or(std::slice::from_ref(&key), Vec::as_slice);
                    for key in keys {
                        total -= self.pixel_fx.remove(key).map_or(0, |e| e.bytes());
                    }
                } else {
                    total -= self.shadows.remove(&key).map_or(0, |e| e.bytes());
                }
            }
        }
    }

    /// The image Effect › Rasterize `r` makes of the content `paint` draws over `rect` (whole
    /// pixels of the image): drawn on the image's own grid as Object › Rasterize draws it (with
    /// hard edges when `r` doesn't anti-alias), then given `r`'s background and color model. `None`
    /// when it would hold more than [`PIXEL_BUDGET`] pixels or be wider or taller than
    /// [`crate::MAX_RASTER_SIDE`]. Objects outside `whole_image` (the document rect of the whole
    /// image when `rect` is one band of it), or else outside `rect`, are not drawn.
    /// A larger Rasterize inside a band is made from the art drawn at the band's resolution.
    /// Transparent Bitmap coverage uses the live image's surviving cells at full alpha.
    /// → (pixels, columns, rows)
    fn rasterize_image(
        &mut self,
        f: &Frame,
        r: &effects::Rasterize,
        rect: Rect,
        whole_image: Option<Rect>,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Option<RasterImage> {
        let line = 72.0 / doc_raster_ppi(f.doc);
        let (w, h) = image_size(r, rect, line)?;
        #[cfg(test)]
        RASTERIZED.with(|n| n.set(n.get() + 1));
        let cell = r.cell(line);
        let (view, anti_alias) = image_grid(r, rect, line);
        // A transparent Bitmap on its own grid reads live colors and opacity for its cutoff.
        // Pattern tiles inherit the output's banding mode and its band pixels, and use their own
        // symbol and image-stack allowances.
        let live = transparent_bitmap(r);
        let bitmap_coverage = f.opts.coverage_opacity && live;
        let opts = crate::RenderOptions {
            anti_alias,
            coverage_opacity: f.opts.coverage_opacity && !live,
            coverage_bands: f.opts.coverage_bands && !live,
            ..f.opts.clone()
        };
        // The image's pixels are the output's.
        let visible = whole_image.unwrap_or(rect);
        let frame = Frame { mt: false, exact_pans: true, view, visible, px: cell, coarser: 1.0, opts: &opts, output: view, ..*f };
        let mut off = frame.offscreen_context(w, h);
        let fixed_grid = self.rasterize_band_fixed_grid;
        self.rasterize_band_fixed_grid = self.rasterize_band.is_some() && whole_image.is_none();
        // The image is the same whichever tile of a picture shows it.
        let tile = self.tile_side.take();
        let pm = self.on_own_pixels(|s| s.render_apart(&mut off, Default::default(), |s, off| paint(s, off, &frame)));
        self.tile_side = tile;
        self.rasterize_band_fixed_grid = fixed_grid;
        #[cfg(test)]
        let rendered = pm.data().as_ptr() as usize;
        let mut pixels = crate::group::into_bytes(pm);
        #[cfg(test)]
        crate::group::RASTERIZE_BUFFERS.with(|b| b.set((rendered, pixels.as_ptr() as usize)));
        r.finish(&mut pixels);
        if bitmap_coverage {
            // Every surviving native Bitmap pixel covers its entire cell.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                *pixel = [0, 0, 0, if pixel[3] > 0 { 255 } else { 0 }];
            }
        }
        Some((pixels, usize::from(w), usize::from(h)))
    }

    /// Draw both Bitmap passes with the same starting work allowances and return the second pass's result:
    /// the coverage, or the live pixels again with [`crate::RenderOptions::coverage_bands`].
    /// A pattern tile charged earlier is free in a pass only when an earlier Bitmap charged it in both
    /// passes. The enclosing draw is charged for the band pixels of both passes and the larger charge
    /// of each other kind. Inside the coverage pass of another Bitmap, only the coverage pass counts
    /// against the pixels left, as the outer live pass draws this Bitmap once.
    fn bitmap_passes<T>(&mut self, opts: &crate::RenderOptions, mut draw: impl FnMut(&mut Self, &crate::RenderOptions) -> T) -> T {
        use crate::RasterizeBand::{Rejected, WorkDenied};

        let before = self.bitmap_work();
        let made = self.made_art();
        let band_pixels = self.band_pixels.clone();
        let band = self.rasterize_band;
        let placement_start = self.placed_expanded.snapshot();
        let live_opts = crate::RenderOptions { coverage_opacity: false, coverage_bands: false, ..opts.clone() };
        let (_, live_charge) = self.bitmap_band_pass(&band_pixels, BitmapPasses::Coverage, |r| draw(r, &live_opts));
        let live_work = self.bitmap_work();
        let live_band = self.rasterize_band;
        self.set_bitmap_work(before);
        self.rasterize_band = band;
        let live_placements = self.placed_expanded.snapshot();
        self.placed_expanded.replay_from(&placement_start);
        let (coverage, coverage_charge) = self.bitmap_coverage_pass(&band_pixels, |r| {
            r.band_pixels.coverage_bands = opts.coverage_bands;
            if !band_pixels.in_coverage_pass() {
                r.band_pixels.set_live_draws(&live_charge);
            }
            r.drawing_again(made, |r| draw(r, opts))
        });
        self.placed_expanded.finish_repeat(&live_placements);
        self.charge_bitmap_passes(&band_pixels, BitmapPasses::Coverage, [live_charge, coverage_charge]);
        let (symbols, stacks, band_symbols, band_stacks, twice_drawn, repeat_symbols, repeat_charge) = self.bitmap_work();
        self.set_bitmap_work((
            symbols.max(live_work.0),
            stacks.max(live_work.1),
            band_symbols.max(live_work.2),
            band_stacks.max(live_work.3),
            twice_drawn.max(live_work.4),
            repeat_symbols.max(live_work.5),
            repeat_charge.max(live_work.6),
        ));
        self.rasterize_band = match (live_band, self.rasterize_band) {
            (Some(WorkDenied), _) | (_, Some(WorkDenied)) => Some(WorkDenied),
            (Some(Rejected), _) | (_, Some(Rejected)) => Some(Rejected),
            _ => band,
        };
        coverage
    }

    /// Save the work charged so far, for draws of the same content that each start from it.
    pub(crate) fn draw_work(&self) -> DrawWork {
        DrawWork {
            counters: self.bitmap_work(),
            placements: self.placed_expanded.snapshot(),
            made: self.made_art(),
            band_pixels: self.band_pixels.clone(),
            band_shared: self.band_shared.clone(),
        }
    }

    /// Restore the work that [`Self::draw_work`] saved, the record of shared draws around it included.
    pub(crate) fn set_draw_work(&mut self, work: &DrawWork) {
        self.set_bitmap_work(work.counters);
        self.placed_expanded.replay_from(&work.placements);
        self.set_made_art(work.made);
        self.band_pixels = work.band_pixels.clone();
        self.band_shared = work.band_shared.clone();
    }

    /// Save the counters shared by the Bitmap's two passes.
    fn bitmap_work(&self) -> BitmapWork {
        let bands = (self.band_extra_symbol_nodes, self.band_extra_stack_work);
        (self.symbol_nodes, self.stack_work, bands.0, bands.1, self.twice_drawn, self.repeat_symbol_nodes, self.repeat_charge)
    }

    /// Restore the counters shared by the Bitmap's two passes.
    fn set_bitmap_work(&mut self, work: BitmapWork) {
        (self.symbol_nodes, self.stack_work) = (work.0, work.1);
        (self.band_extra_symbol_nodes, self.band_extra_stack_work) = (work.2, work.3);
        (self.twice_drawn, self.repeat_symbol_nodes) = (work.4, work.5);
        self.repeat_charge = work.6;
    }

    /// Draw the chain's source or the finished coverage when both passes need to run the chain.
    fn pixel_source(
        &mut self,
        draw: &PixelDraw,
        content: &Content,
        chain: &[&RasterFx],
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> (Pixmap, SourceGrid) {
        let last_bitmap = if draw.plan.opts.plans_coverage() {
            chain.iter().rposition(|fx| matches!(fx, RasterFx::Rasterize(r) if transparent_bitmap(r)))
        } else {
            None
        };
        match last_bitmap {
            Some(last) if last > 0 => (self.bitmap_pixel_chain(draw, content, chain, last, paint), SourceGrid::Filtered),
            bitmap => self.pixel_source_image(draw, content, chain, paint).unwrap_or_else(|| {
                let (w, h) = draw.size;
                if effects::render_allowance::refused()
                    || matches!(chain, [RasterFx::Rasterize(_)]) && !self.take_effect_image(Some(content.node.id), u64::from(w) * u64::from(h))
                {
                    // The caller restores its draw state and discards the refused result.
                    (Pixmap::new(1, 1), SourceGrid::Filtered)
                } else if bitmap.is_some() {
                    (self.bitmap_pixel_chain(draw, content, chain, 0, paint), SourceGrid::Filtered)
                } else {
                    (self.content_raster(draw.output, chain, draw.size, paint), SourceGrid::Output)
                }
            }),
        }
    }

    /// Draw an initial Rasterize on its own grid, as a whole image or in bands.
    fn pixel_source_image(
        &mut self,
        draw: &PixelDraw,
        content: &Content,
        chain: &[&RasterFx],
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Option<(Pixmap, SourceGrid)> {
        let RasterFx::Rasterize(r) = chain.first()? else { return None };
        self.first_rasterize(draw.plan, content, r, draw.size, draw.space, paint)
    }

    /// Record cutoffs through the last live Bitmap, then run the full coverage chain with those
    /// cutoffs, or the full live chain with [`crate::RenderOptions::coverage_bands`]. An initial
    /// Rasterize can draw on its native grid unless it already fell back.
    fn bitmap_pixel_chain(
        &mut self,
        draw: &PixelDraw,
        content: &Content,
        chain: &[&RasterFx],
        last_bitmap: usize,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Pixmap {
        let content = Content { kept: None, ..*content };
        let mut cutoffs = VecDeque::new();
        let coverage = self.bitmap_passes(draw.plan.opts, |r, opts| {
            let (chain, coverage) = if opts.coverage_opacity {
                (chain, ChainCoverage::Apply(&mut cutoffs))
            } else if opts.coverage_bands {
                (chain, ChainCoverage::Draw)
            } else {
                (&chain[..=last_bitmap], ChainCoverage::Save(&mut cutoffs))
            };
            let plan = Frame { opts, ..*draw.plan };
            let output = Frame { opts, ..*draw.output };
            let draw = PixelDraw { plan: &plan, output: &output, ..*draw };
            let placement_start = r.placed_expanded.snapshot();
            let before = feathers_loose_art(&content, chain).then(|| (r.made_art(), r.draw_work()));
            let image = (last_bitmap > 0).then(|| r.pixel_source_image(&draw, &content, chain, paint)).flatten();
            let (mut pm, grid) = image.unwrap_or_else(|| (r.content_raster(&output, chain, draw.size, paint), SourceGrid::Output));
            let art = before.and_then(|before| r.feather_art(&output, &content, chain, (&pm, &grid, before), paint));
            let snapped = if effects::render_allowance::refused() || matches!(grid, SourceGrid::Filtered) {
                None
            } else {
                r.chain_letters_outline(&output, &content, chain, draw.space, &grid, &placement_start)
            };
            r.apply_pixel_chain(&output, &content, chain, draw.space, &mut pm, (grid, coverage, art, snapped));
            opts.plans_coverage().then_some(pm)
        });
        coverage.unwrap_or_else(|| Pixmap::new(draw.size.0, draw.size.1))
    }

    /// What Feather in `chain` measures the coverage of `content` by where [`feathers_loose_art`]: the
    /// content drawn at full opacity in `frame`, as large as `pm`, its raster at `grid`, whose draw
    /// started from the charges in `before`. `None` when the effects have run already.
    fn feather_art(
        &mut self,
        frame: &Frame,
        content: &Content,
        chain: &[&RasterFx],
        (pm, grid, (made, before)): (&Pixmap, &SourceGrid, (MadeArt, DrawWork)),
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Option<Pixmap> {
        if matches!(grid, SourceGrid::Filtered) {
            return None;
        }
        // The pixels that earlier effects painted are the silhouette as they are. A Rasterize first in
        // the chain replaces these with its image ([`Self::apply_pixel_chain`]).
        if content.part.painted || (frame.opts.coverage_opacity && matches!(grid, SourceGrid::Output)) {
            return Some(pm.clone());
        }
        let opts = crate::RenderOptions { coverage_opacity: true, ..frame.opts.clone() };
        // The draw of the content itself reports what goes wrong in it.
        let (failures, contours) = (crate::paint::DecodeMark::now(), self.stats.contours());
        let (full, size) = (Frame { opts: &opts, ..*frame }, (pm.width(), pm.height()));
        let art = without_lobe_fallback(|| {
            self.charge_with_last_draw(content, frame.opts, (made, &before), |r| r.content_raster(&full, chain, size, paint))
        });
        failures.restore();
        self.stats.restore_contours(contours);
        Some(art)
    }

    /// [`Self::letters_outline`] of `content` for the effects of `chain` that clip to it, on the
    /// grid that drew its type: that of an earlier part of a split stack, else that of the source of
    /// the chain at `grid`, which is the image that a Rasterize first in the chain made, or `frame`
    /// ([`Self::content_raster`]). Notes that grid for the effects after the chain
    /// ([`super::entries::Letters::seen`]).
    fn chain_letters_outline(
        &mut self,
        frame: &Frame,
        content: &Content,
        chain: &[&RasterFx],
        space: &effects::PixelSpace,
        grid: &SourceGrid,
        placement_start: &Expansions,
    ) -> Option<Arc<(BezPath, FillRule)>> {
        let letters = content.letters?;
        let source = match (grid, chain.first()) {
            (SourceGrid::Image(..) | SourceGrid::Composed, Some(RasterFx::Rasterize(r))) => {
                image_grid(r, r.image(content.bounds.unwrap_or(content.reach), space.line), space.line)
            }
            _ if hard_edged(chain, space.px) => (frame.view, crate::AntiAlias::None),
            _ => (frame.view, frame.opts.anti_alias),
        };
        let drawn = letters.seen.get().or(letters.grid).unwrap_or(source);
        letters.seen.set(Some(drawn));
        let clips = |fx: &&RasterFx| matches!(fx, RasterFx::Feather { .. }) || matches!(fx, RasterFx::Rasterize(r) if r.clipping_mask);
        if !chain.iter().any(clips) {
            return None;
        }
        // Like the inner-glow outline, this repeats the content drawn on the
        // picture's grid. Reuse its visits without refunding distinct work or
        // making earlier siblings' visits available again.
        let painted = self.placed_expanded.snapshot();
        self.placed_expanded.replay_from(placement_start);
        let outline = self.letters_outline(frame, content, drawn);
        self.placed_expanded.finish_repeat(&painted);
        outline
    }

    /// Apply the stack's pixel effects in order on the source or Rasterize image. `art` is that of
    /// [`Self::feather_art`].
    fn apply_pixel_chain(
        &mut self,
        frame: &Frame,
        content: &Content,
        chain: &[&RasterFx],
        space: &effects::PixelSpace,
        pm: &mut Pixmap,
        (grid, mut coverage, mut art, snapped): (SourceGrid, ChainCoverage<'_>, Option<Pixmap>, Option<Arc<(BezPath, FillRule)>>),
    ) {
        if matches!(grid, SourceGrid::Filtered) {
            return;
        }
        let (wz, hz) = (usize::from(pm.width()), usize::from(pm.height()));
        let source_anti_alias = frame.opts.anti_alias != crate::AntiAlias::None && !hard_edged(chain, space.px);
        let tight = space.painted.map(|painted| spread_over_paint(content, chain, painted));
        // What the content covers after the effects run so far: Rasterize makes its image over it.
        let mut bounds = content.bounds.unwrap_or(content.reach);
        // The silhouette Feather and Create Clipping Mask clip to: the content's, or after a Rasterize
        // on white without a clipping mask, its image.
        let mut image_outline: Option<BezPath> = None;
        // The image can also come from the part of a split stack before these effects.
        let own_pixels =
            matches!(grid, SourceGrid::Image(..) | SourceGrid::Composed) || content.split.is_some_and(|k| k.holds_grid(KeptMode::of(frame.opts)));
        for (i, fx) in chain.iter().enumerate() {
            let before = bounds;
            bounds = fx.spread(before, space.line);
            let letters = snapped.as_deref().map(|(g, rule)| (g, *rule)).or(content.outline);
            let outline = image_outline.as_ref().map(|g| (g, FillRule::NonZero)).or(letters);
            match fx {
                RasterFx::GaussianBlur { radius, linear } => {
                    #[cfg(test)]
                    GAUSSIAN_BLUR_DRAWS.set(GAUSSIAN_BLUR_DRAWS.get() + 1);
                    let blur = if *linear { effects::pixel::gaussian_rgba_linear } else { effects::pixel::gaussian_rgba };
                    blur(pm.data_as_u8_slice_mut(), wz, hz, radius / 2.0 / space.px)
                }
                RasterFx::Feather { radius, wide } => {
                    let art = art.as_ref().filter(|_| image_outline.is_none());
                    // The wide fade leaves the art itself sharp. Without an outline to fade, Feather blurs.
                    if !*wide || outline.is_none() {
                        effects::pixel::gaussian_rgba(pm.data_as_u8_slice_mut(), wz, hz, radius / 2.0 / space.px);
                    }
                    if let Some(outline) = outline {
                        let (g, rule) = self.cut_outline(frame, own_pixels, outline);
                        self.feather_pixels(pm, frame, (&g, rule), art, (radius / space.px, *wide));
                    }
                }
                RasterFx::Pixel(p) => {
                    // An image on its own grid is drawn with soft edges whatever the edges of its source.
                    let softened = |fx: &&RasterFx| matches!(fx, RasterFx::Rasterize(r) if r.softens_edges(space));
                    let soft = source_anti_alias || own_pixels || chain.iter().take(i).any(softened);
                    filter_art(p, pm.data_as_u8_slice_mut(), (wz, hz), space, tight, effects::ArtBounds { rect: before, soft });
                }
                RasterFx::Rasterize(r) => {
                    let bitmap = transparent_bitmap(r);
                    let native = matches!((i, &grid), (0, SourceGrid::Image(..) | SourceGrid::Composed));
                    match (i, &grid) {
                        (0, SourceGrid::Image(image, rect)) => {
                            let (pixels, cols, rows) = &**image;
                            r.compose(pm.data_as_u8_slice_mut(), wz, hz, space, pixels, *cols, *rows, *rect);
                        }
                        (0, SourceGrid::Composed) => {}
                        _ if bitmap && matches!(coverage, ChainCoverage::Apply(_)) => {
                            r.apply_bitmap_coverage(pm.data_as_u8_slice_mut(), wz, hz, space, before, source_anti_alias);
                        }
                        _ => r.apply(pm.data_as_u8_slice_mut(), wz, hz, space, before, source_anti_alias),
                    }
                    if bitmap {
                        coverage.bitmap_step(pm.data_as_u8_slice_mut(), native, r.cell(space.line) >= space.px);
                    }
                    if let Some(outline) = outline.filter(|_| r.clipping_mask) {
                        let (g, rule) = self.cut_outline(frame, own_pixels, outline);
                        self.clip_pixels(pm, frame, &g, rule);
                    }
                    if r.white && !r.clipping_mask {
                        image_outline = Some(bounds.to_path(0.1));
                    }
                    if let Some(art) = art.as_mut().filter(|_| i == 0 || r.white) {
                        if bitmap || content.part.painted {
                            // The pixels a transparent Bitmap keeps are opaque whatever the art's opacity,
                            // and the image of what earlier effects painted is the silhouette.
                            art.clone_from(pm);
                        } else {
                            r.apply(art.data_as_u8_slice_mut(), wz, hz, space, before, source_anti_alias);
                            // An image drawn on its own grid can decide other pixels than one made
                            // from this grid: what it paints is covered, and nothing else is.
                            for (art, image) in art.data_mut().iter_mut().zip(pm.data()) {
                                art.a = if image.a == 0 { 0 } else { art.a.max(image.a) };
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The content `paint` draws in `frame` as a `w` × `h` raster, without anti-aliasing when the
    /// effects in `chain` draw hard edges.
    fn content_raster(
        &mut self,
        frame: &Frame,
        chain: &[&RasterFx],
        (w, h): (u16, u16),
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> vello_cpu::Pixmap {
        #[cfg(test)]
        if matches!(chain.first(), Some(RasterFx::Rasterize(_))) {
            RASTERIZED.with(|n| n.set(n.get() + 1));
            RASTERIZED_FROM_FRAME.with(|n| n.set(n.get() + 1));
        }
        let opts = hard_edged(chain, frame.own_px()).then(|| crate::RenderOptions { anti_alias: crate::AntiAlias::None, ..frame.opts.clone() });
        let source = Frame { opts: opts.as_ref().unwrap_or(frame.opts), ..*frame };
        let mut off = source.offscreen_context(w, h);
        self.render_apart(&mut off, Default::default(), |r, off| paint(r, off, &source))
    }

    /// What Effect › Rasterize `r`, first in the content's chain, makes of `content` drawn by
    /// `paint` for a raster of size `(wu, hu)` lying in the document as `space` says: its image on its own
    /// grid ([`Self::rasterize_kept_image`]), or in a frame drawing for output ([`draws_in_bands`])
    /// a larger image drawn in bands and composed into the raster's pixels
    /// ([`Self::rasterize_bands`]). `None` falls back to the frame's resolution. Band planning
    /// limits and skipped or discarded bands count toward the output warning. A band planning
    /// refusal or work limit marks the retry as frame-dependent and keeps it out of caches.
    fn first_rasterize(
        &mut self,
        f: &Frame,
        content: &Content,
        r: &effects::Rasterize,
        (wu, hu): (u16, u16),
        space: &effects::PixelSpace,
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> Option<(Pixmap, SourceGrid)> {
        let rect = r.image(content.bounds.unwrap_or(content.reach), space.line);
        if let Some(image) = self.rasterize_kept_image(f, content, r, rect, paint) {
            return Some((Pixmap::new(wu, hu), SourceGrid::Image(image, rect)));
        }
        if effects::render_allowance::refused() {
            return None;
        }
        if self.rasterize_band.is_some() {
            // The nested image uses its band's grid, which can differ from another frame's grid.
            note_band_work_fallback(true);
            add_rasterize_band_fallbacks(1);
            return None;
        }
        if !draws_in_bands(f.opts) {
            return None;
        }
        let (w, h) = (usize::from(wu), usize::from(hu));
        let cell = r.cell(space.line);
        let Some(bands) = image_bands(rect, cell, space.to_doc, (w, h), rasterize_budget()) else {
            note_band_work_fallback(true);
            add_rasterize_band_fallbacks(1);
            return None;
        };
        let band_pixels: u64 = bands.iter().map(|(_, part)| ((part.width() / cell).round() as u64) * ((part.height() / cell).round() as u64)).sum();
        if !bands.is_empty()
            && (self.band_extra_symbol_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES
                || (self.band_extra_stack_work > 0 && self.band_extra_stack_work >= self.stack_budget)
                || band_pixels > self.band_pixels.left())
        {
            note_band_work_fallback(true);
            add_rasterize_band_fallbacks(1);
            return None;
        }
        if !bands.is_empty() && !self.take_effect_bands(content.node.id, band_pixels) {
            return None;
        }
        // The frame reserves the full plan even when the draw discards its bands.
        self.band_pixels.reserve(band_pixels);
        if !bands.is_empty() {
            self.note_bands_admitted(self.band_extra_symbol_nodes + 1);
        }
        let mut pm = vello_cpu::Pixmap::new(wu, hu);
        let symbols = self.symbol_nodes;
        let composed = self.rasterize_bands(f, r, rect, &bands, (pm.data_as_u8_slice_mut(), w, space), paint);
        if composed && let Some(repeats) = content.instance.filter(|repeats| repeats.once) {
            // The bands count each draw separately. The image shares its frame charge with the other draws.
            self.symbol_nodes = self.repeat_charge.frame_symbols(repeats.start, symbols);
        }
        composed.then_some((pm, SourceGrid::Composed))
    }

    /// Draw the image Effect › Rasterize `r` makes of the content `paint` draws into `data`,
    /// premultiplied RGBA8 pixels in rows `w` wide lying in the document as `space` says, one band
    /// of [`image_bands`] at a time: the band's part of the image drawn on its own grid
    /// ([`Self::rasterize_image`]) and composed into the rows it decides
    /// ([`effects::Rasterize::compose_part`]). Each band starts with the same work allowances, and a
    /// completed image charges the frame the largest band charge of each kind. Repeated and discarded band work can spend
    /// one extra allowance in the frame. An incomplete mask, effect reduced on a grid cropped to the band,
    /// or denied charge discards the bands and restores the starting allowances for the
    /// frame-resolution retry. Stops when the export is canceled.
    pub(super) fn rasterize_bands(
        &mut self,
        f: &Frame,
        r: &effects::Rasterize,
        rect: Rect,
        bands: &[(std::ops::Range<usize>, Rect)],
        (data, w, space): (&mut [u8], usize, &effects::PixelSpace),
        paint: &mut dyn FnMut(&mut Self, &mut RenderContext, &Frame),
    ) -> bool {
        use crate::RasterizeBand::{Drawing, Rejected, WorkDenied};

        #[cfg(test)]
        BAND_DESTINATION.set(data.as_ptr() as usize);
        let work = (self.symbol_nodes, self.stack_work);
        let placement_work = self.placed_expanded.snapshot();
        let mut largest_placement_work = placement_work.clone();
        let refused = crate::placed_document::refused_placed_expansions();
        let made = self.made_art();
        let repeat_charge = self.repeat_charge;
        let mut largest_repeat_charge = repeat_charge;
        let mut largest_charge = (0, 0);
        // Several bands can each charge up to the stack budget, which may be u64::MAX.
        let mut total_charge = (0_u128, 0_u128);
        let live = (self.twice_drawn, self.offscreen_live, self.offscreen_budget);
        let (stats, image_left_out) = (self.stats, self.image_left_out);
        let failures = crate::paint::DecodeMark::now();
        let work_fallbacks = band_work_fallbacks();
        let band_fallbacks = rasterize_band_fallbacks();
        let pattern_images_left_out = crate::pattern::images_left_out();
        let marks = [f.editor_marks, f.blended_editor_marks].map(|mark| mark.map(|m| (m, m.get())));
        let mut lobe_fallback = false;
        let cell = r.cell(space.line);
        let whole = (rect, (rect.width() / cell).round() as usize, (rect.height() / cell).round() as usize);
        self.rasterize_band = Some(Drawing);
        for (rows, part) in bands {
            if vectorcraft_doc::cancel::is_cancelled() {
                break;
            }
            (self.symbol_nodes, self.stack_work) = work;
            self.placed_expanded.restore(placement_work.clone());
            self.repeat_charge = repeat_charge;
            #[cfg(test)]
            if BAND_STACK_WORK.get() > 0 {
                let _ = self.charge_stack_work(BAND_STACK_WORK.get());
            }
            // Cull against the whole image so band boundaries do not change which symbols enter the draw.
            // Only the kept image contributes stroke warnings to the enclosing draw.
            let (image, band_lobe_fallback) =
                without_lobe_fallback(|| with_lobe_fallback(|| self.drawing_again(made, |s| s.rasterize_image(f, r, *part, Some(rect), paint))));
            lobe_fallback |= band_lobe_fallback;
            // Cropped effects may admit different placements before the whole content
            // draws in each band. A refusal could therefore splice two versions of
            // the same placed art. Discard the bands and use the single frame draw.
            if crate::placed_document::refused_placed_expansions() != refused {
                self.rasterize_band = Some(WorkDenied);
            }
            largest_repeat_charge = largest_repeat_charge.max(self.repeat_charge);
            let placement_charge = self.placed_expanded.snapshot();
            if placement_charge.admitted() >= largest_placement_work.admitted() {
                largest_placement_work = placement_charge;
            }
            (self.twice_drawn, self.offscreen_live, self.offscreen_budget) = live;
            let charge = (self.symbol_nodes.saturating_sub(work.0), self.stack_work.saturating_sub(work.1));
            largest_charge = (largest_charge.0.max(charge.0), largest_charge.1.max(charge.1));
            total_charge.0 += u128::from(charge.0);
            total_charge.1 += u128::from(charge.1);
            let extra_symbols = u128::from(self.band_extra_symbol_nodes) + total_charge.0 - u128::from(largest_charge.0);
            let extra_stacks = u128::from(self.band_extra_stack_work) + total_charge.1 - u128::from(largest_charge.1);
            if extra_symbols > u128::from(vectorcraft_doc::MAX_SYMBOL_NODES) || extra_stacks > u128::from(self.stack_budget) {
                self.rasterize_band = Some(WorkDenied);
            } else if let Ok(symbols) = u64::try_from(extra_symbols) {
                self.note_bands_admitted(symbols);
            }
            if !matches!(self.rasterize_band, Some(Drawing)) {
                break;
            }
            let Some((pixels, cols, n)) = image else {
                self.rasterize_band = Some(Rejected);
                break;
            };
            let Some(out) = data.get_mut(rows.start * w * 4..rows.end * w * 4) else {
                self.rasterize_band = Some(Rejected);
                break;
            };
            // Each band finds its image pixels in whole-image coordinates, so a point on a grid line
            // reads the pixel the whole image gives it.
            let at = (((part.x0 - rect.x0) / cell).round() as usize, ((part.y0 - rect.y0) / cell).round() as usize);
            r.compose_part(out, w, rows.len(), rows.start, space, &pixels, (cols, n), at, whole);
        }
        let rejection = self.rasterize_band.take().filter(|status| matches!(status, Rejected | WorkDenied));
        let charged = if rejection.is_some() { (0, 0) } else { largest_charge };
        self.placed_expanded.restore(if rejection.is_some() { placement_work } else { largest_placement_work });
        self.repeat_charge = if rejection.is_some() { repeat_charge } else { largest_repeat_charge };
        (self.symbol_nodes, self.stack_work) = (work.0.saturating_add(charged.0), work.1.saturating_add(charged.1));
        let extra_symbols = u64::try_from(total_charge.0 - u128::from(charged.0)).unwrap_or(u64::MAX);
        let extra_stacks = u64::try_from(total_charge.1 - u128::from(charged.1)).unwrap_or(u64::MAX);
        self.band_extra_symbol_nodes = self.band_extra_symbol_nodes.saturating_add(extra_symbols);
        self.band_extra_stack_work = self.band_extra_stack_work.saturating_add(extra_stacks);
        if let Some(rejection) = rejection {
            (self.stats, self.image_left_out) = (stats, image_left_out);
            self.set_made_art(made);
            failures.restore();
            restore_band_work_fallbacks(work_fallbacks);
            crate::placed_document::restore_refused_expansions(refused);
            restore_rasterize_band_fallbacks(band_fallbacks);
            crate::pattern::restore_images_left_out(pattern_images_left_out);
            for (mark, before) in marks.into_iter().flatten() {
                mark.set(before);
            }
            data.fill(0);
            note_band_work_fallback(matches!(rejection, WorkDenied));
            add_rasterize_band_fallbacks(1);
            return false;
        }
        if lobe_fallback {
            note_lobe_fallback();
        }
        true
    }

    /// The outline that an effect cuts art in `frame` to, from the art's own outline `g` filled by `rule`: with
    /// the edges of its thin shapes moved out by half a pixel ([`crate::thin::covering`]). An
    /// image that Rasterize made on pixels of its own (`own_pixels`) is cut to their own edges.
    fn cut_outline<'p>(&self, frame: &Frame, own_pixels: bool, (g, rule): (&'p BezPath, FillRule)) -> (Cow<'p, BezPath>, FillRule) {
        if own_pixels || !self.shows_thin(frame) {
            return (Cow::Borrowed(g), rule);
        }
        crate::thin::covering(frame.view, Cow::Borrowed(g), Outline::Fill(rule))
    }

    /// The silhouette of `g` filled by `rule` as `frame` draws it, on a grid the size of `pm`.
    fn silhouette(&mut self, pm: &vello_cpu::Pixmap, frame: &Frame, g: &BezPath, rule: FillRule) -> vello_cpu::Pixmap {
        let mut m = frame.offscreen_context(pm.width(), pm.height());
        m.set_transform(frame.view);
        m.set_fill_rule(fill_rule(rule));
        m.set_paint(peniko::Color::BLACK);
        m.fill_path(g);
        m.flush();
        let mut mask = vello_cpu::Pixmap::new(pm.width(), pm.height());
        m.render(&mut mask, &mut self.resources);
        mask
    }

    /// Keep `pm`'s pixels only inside `g` filled by `rule` as `frame` draws it (the clipping mask of
    /// Rasterize).
    fn clip_pixels(&mut self, pm: &mut vello_cpu::Pixmap, frame: &Frame, g: &BezPath, rule: FillRule) {
        let mask = self.silhouette(pm, frame, g, rule);
        scale_pixels(pm, mask.data().iter().map(|c| c.a));
    }

    /// Feather's fade: `pm` within the silhouette `g`, clear on the outline and full `radius`
    /// pixels inside it, by each pixel's distance from the outline. The blurred content alone is
    /// still half opaque on the outline, so clipping it there left a hard edge (#9761). A grid too
    /// large to measure is clipped to `g`. `art` is the content at full opacity before the blur, when
    /// it can leave parts of `g` clear, which are then outside the silhouette too. A `wide` fade is
    /// [`effects::pixel::wide_feather_fade`]'s.
    fn feather_pixels(
        &mut self,
        pm: &mut vello_cpu::Pixmap,
        frame: &Frame,
        (g, rule): (&BezPath, FillRule),
        art: Option<&Pixmap>,
        (radius, wide): (f64, bool),
    ) {
        let mask = self.silhouette(pm, frame, g, rule);
        let clip: Vec<u8> = mask.data().iter().map(|c| c.a).collect();
        let mut coverage = clip.clone();
        for (c, p) in coverage.iter_mut().zip(art.into_iter().flat_map(|art| art.data())) {
            // The wide fade blurs the coverage, so faint art covers as much of it as opaque art.
            *c = if wide && p.a > 0 { *c } else { (*c).min(p.a) };
        }
        let (w, h) = (pm.width() as usize, pm.height() as usize);
        // Below half scale the grid's margin is under a pixel, so an outline near the grid's edge
        // can leave no clear pixel outside it there. Where the silhouette ends inside the grid,
        // nothing past that edge is covered, so a clear pixel is added beyond it; an edge that
        // cuts the silhouette is not, as the shape goes on past it.
        let shape = frame.view.transform_rect_bbox(g.bounding_box());
        let pad = |inside: bool| usize::from(inside);
        let (l, t) = (pad(shape.x0 >= 0.0), pad(shape.y0 >= 0.0));
        let (r, b) = (pad(shape.x1 <= w as f64), pad(shape.y1 <= h as f64));
        let pw = w + l + r;
        let mut padded = vec![0u8; pw * (h + t + b)];
        for (y, row) in coverage.chunks_exact(w.max(1)).enumerate() {
            let at = (y + t) * pw + l;
            padded[at..at + w].copy_from_slice(row);
        }
        let measure = if wide { effects::pixel::wide_feather_fade } else { effects::pixel::feather_fade };
        let fade = measure(&padded, pw, h + t + b, radius)
            .map(|fade| fade.chunks_exact(pw).skip(t).take(h).flat_map(|row| row[l..l + w].to_vec()).collect::<Vec<u8>>())
            .unwrap_or(clip);
        scale_pixels(pm, fade);
    }

    /// Run `draw`, which pushes source filter layers. Single-threaded contexts draw directly
    /// when the region fits at full resolution and the source fits within any Rasterize band. In
    /// that case `draw` applies `composite` (blend mode, opacity). Otherwise the source is drawn into
    /// a bounded offscreen single-threaded context covering `reach` (document space) plus the
    /// blur's spread, then composited back.
    /// Destination clips and alpha masks belong outside this call so they keep full resolution.
    /// While dragging, an offscreen context holds at most [`DRAG_PIXEL_BUDGET`] pixels.
    pub(super) fn with_filters(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        reach: FilterReach,
        blur: f64,
        composite: Option<(vectorcraft_doc::color::BlendMode, f32)>,
        draw: impl FnOnce(&mut Self, &mut RenderContext, &Frame, Option<(vectorcraft_doc::color::BlendMode, f32)>),
    ) {
        // A filter layer's coarser grid starts where its context does: at the corner of a context
        // drawn single-threaded, and at the frame's edge for a region cropped to the frame.
        let (reach, clipped, plain_shadow) = match reach {
            FilterReach::Clipped(rect) => (rect, true, false),
            FilterReach::Spreads(rect) => (rect, false, false),
            FilterReach::PlainDropShadow(rect) => (rect, false, true),
        };
        let screen = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
        let device_reach = f.view.transform_rect_bbox(reach);
        let size = (ctx.width(), ctx.height());
        let blur_pixels = blur / f.own_px();
        if !f.mt || device_reach.union(screen) != screen {
            if clipped {
                self.note_view_sized_clip(f, reach);
            } else {
                self.stats.view_sized += 1;
            }
        }
        let origin = f.view.translation();
        let Some((x0, y0, w, h, k)) = filter_region(device_reach, size, blur_pixels, self.tile_side, origin) else { return };
        #[cfg(test)]
        super::raster::note_tile_grid(self.tile_side, k, (x0, y0), origin);
        // A mask or group crops its source to the context, so a filter reaching beyond a
        // Rasterize band draws in the expanded region before compositing onto the band.
        let band_source = self.rasterize_band.is_some() && device_reach.union(screen) != screen;
        if !f.mt && k == 1.0 && !band_source {
            if self.take_effect_image(self.filter_effect_owner, u64::from(size.0) * u64::from(size.1)) {
                self.inside_layer(|r| draw(r, ctx, f, composite));
            }
            return;
        }
        self.stats.view_sized += usize::from(k < 1.0);
        // During a drag, the region holds at most `DRAG_PIXEL_BUDGET` pixels (#2558).
        let drag = || {
            let region = filter_region_within(device_reach, size, blur_pixels, DRAG_PIXEL_BUDGET)?;
            // A wide plain shadow's alpha is already smooth. Keep a wide kernel in the
            // coarser preview raster and leave the still render and narrower shadows alone.
            let sigma = blur_pixels * 0.5;
            if plain_shadow
                && f.mt
                && sigma * region.4 >= WIDE_DRAG_SHADOW_MIN_SIGMA
                && f64::from(region.2) * f64::from(region.3) > WIDE_DRAG_SHADOW_PIXEL_BUDGET
                && let Some(coarse) = filter_region_within(device_reach, size, blur_pixels, WIDE_DRAG_SHADOW_PIXEL_BUDGET)
                && sigma * coarse.4 >= WIDE_DRAG_SHADOW_MIN_SIGMA
            {
                return Some(coarse);
            }
            Some(region)
        };
        let (x0, y0, w, h, k) = match f.opts.dragging.then(drag).flatten().filter(|r| r.4 < k) {
            Some(r) => {
                self.stats.moved += 1;
                self.stats.previewed += 1;
                r
            }
            None => (x0, y0, w, h, k),
        };
        if self.rejects_reduced_band_effect(k) || !self.take_effect_image(self.filter_effect_owner, u64::from(w) * u64::from(h)) {
            return;
        }
        let mut off = f.offscreen_context(w, h);
        let view = Affine::scale(k) * Affine::translate((-x0, -y0)) * f.view;
        // Include the filter source in culling and outlining. A band also culls against the
        // whole image so every band considers symbols in the same order.
        let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        let visible = if band_source { visible.union(f.visible) } else { visible };
        let shifted = Frame { mt: false, exact_pans: true, view, visible, px: f.px / k, ..*f };
        let spread = filter_spread(blur_pixels);
        let side = tile_raster_side(self.tile_side, Some(spread), device_reach.inflate(spread, spread), k);
        let tile = std::mem::replace(&mut self.tile_side, side);
        let pm = self.render_apart(&mut off, Default::default(), |r, off| draw(r, off, &shifted, None));
        self.tile_side = tile;
        let layered = composite.is_some_and(|(m, o)| m != vectorcraft_doc::color::BlendMode::Normal || o < 1.0);
        if let Some((m, o)) = composite.filter(|_| layered) {
            ctx.set_transform(Affine::IDENTITY);
            ctx.push_layer(None, Some(blend_mode(m)), Some(o), None, None);
        }
        if k < 1.0 {
            draw_scaled(self, ctx, std::sync::Arc::new(pm), (x0, y0), k);
            ctx.set_transform(Affine::IDENTITY);
        } else {
            self.draw_picture(ctx, std::sync::Arc::new(pm), (x0, y0));
        }
        if layered {
            ctx.pop_layer();
        }
    }

    /// Paint the fills and strokes of `n` on geometry `g`, applying per-item geometry effects and
    /// painting per-item raster effects around that item alone.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_items(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        n: &Node,
        g: &BezPath,
        rule: FillRule,
        gctx: &GeomContext,
        mut cache: Option<&mut Vec<Option<ItemGeom>>>,
    ) {
        let bounds = g.bounding_box();
        // The object is made art when the limit on it could leave the object out
        // ([`Self::leaves_out_made`]), not when all its effects draw nothing. `n` can miss some of the
        // effects of the object.
        let counts = self.in_made_art || super::has_drawn_fx(gctx.source.unwrap_or(n));
        for (j, item) in n.appearance.items.iter().enumerate() {
            if !item.visible() || item.paint().is_none() {
                continue;
            }
            // The item's own geometry effects on `g`, from the cache when there is one.
            let slot = cache.as_deref_mut().and_then(|c| c.get_mut(j));
            let keeps_geometry = slot.is_some();
            let made = || {
                let ((ig, carry), fallback) = with_lobe_fallback(|| apply_carrying(item_effects(item), g, &gctx.item(item)));
                (Arc::new(ig), Arc::new(carry), fallback)
            };
            let (ig, carry, _): ItemGeom = match slot {
                Some(Some(e)) => {
                    if e.2 {
                        note_lobe_fallback();
                    }
                    e.clone()
                }
                Some(s) => s.insert(made()).clone(),
                None => made(),
            };
            let kept_geometry = keeps_geometry.then_some(&ig);
            let ig = &*ig;
            let source = item;
            // The item with its gradient moved along with its own effects.
            let carried = (!carry.is_empty() && matches!(item.paint(), vectorcraft_color::Paint::Gradient(_))).then(|| {
                let mut ap = vectorcraft_doc::Appearance { items: vec![item.clone()], ..Default::default() };
                carry.apply(&mut ap);
                ap.items.pop()
            });
            let item = carried.as_ref().and_then(Option::as_ref).unwrap_or(item);
            // Its raster effects follow only the Transform effects that moved it.
            let ran = carry.skipped().then(|| {
                let mut it = item.clone();
                carry.hide_skipped(it.effects_mut());
                it
            });
            let item = ran.as_ref().unwrap_or(item);
            let ib = if effects::has_geometry(item_effects(item)) && !ig.elements().is_empty() { ig.bounding_box() } else { bounds };
            let rfx = item_raster(n, item);
            // Shadows alone: those of the lowest fill or stroke that draws.
            let last = f.opts.shadows_only && effects::draws(item);
            if rfx.is_empty() {
                if last {
                    break;
                }
                self.paint_item(ctx, f, n, source, item, ig, rule, ib, kept_geometry, counts);
                continue;
            }
            // Clipping effects use the item's silhouette. Rasterize also measures it for its image.
            // The first Rasterize that runs sets the grid for its source, including earlier effects.
            let rasterize = rfx
                .iter()
                .rev()
                .filter_map(|fx| match fx {
                    RasterFx::Rasterize(r) => Some(r),
                    _ => None,
                })
                .take(MAX_RASTERIZE)
                .last();
            let clips = rfx.iter().any(|fx| matches!(fx, RasterFx::InnerGlow { .. } | RasterFx::Feather { .. }));
            // A brushed stroke paints its brush art, which can reach past the plain stroke.
            let masks = cuts_to_outline(&rfx);
            let art = self.item_brush_area(f, n, source, item, ig, masks);
            let outline = (rasterize.is_some() || (clips && art.is_none())).then(|| match item {
                AppearanceItem::Fill(_) => ig.clone(),
                AppearanceItem::Stroke(st) => stroke_silhouette(f, st, ig, rule, masks),
            });
            let outset = n.appearance.outset();
            let orule = if item.is_fill() { rule } else { FillRule::NonZero };
            // Each item's shadows get their own cache slots.
            // Rasterize measures the painted area. Explicit clips keep the original silhouette, which
            // for a brushed stroke is that of its brush art.
            let bounds = outline.as_ref().zip(rasterize).map(|(outline, r)| {
                let shown = item_as_dashed(f, item);
                let plain = || rasterize_item_bounds(&shown, ig, rule, outline, doc_raster_ppi(f.doc), r);
                match &art {
                    Some(art) if outline.elements().is_empty() => art.bounds,
                    Some(art) => art.bounds.union(plain()),
                    None => plain(),
                }
            });
            // The box of what the item paints, at any scale of the frame: De-Interlace takes it without a
            // Rasterize.
            let painted = || art.as_ref().map(|art| art.bounds).or_else(|| painted_item_box(ig, item));
            let bounds = bounds.or_else(|| reads_bounds(&rfx).then(painted).flatten());
            let reach = bounds.into_iter().chain(art.as_ref().map(|a| a.bounds)).fold(ib.inflate(outset, outset), |acc, b| acc.union(b));
            let brushed = art.as_ref().and_then(|a| a.outline.as_ref());
            let loose = brushed.is_some_and(|(_, loose)| *loose);
            let repeats = self.brush_repeats(art.is_some(), loose, &rfx);
            let content = Content {
                node: n,
                owner: None,
                instance: repeats,
                cache: Some((j + 1) * super::renderer::ITEM_SLOTS),
                reach,
                object: reach,
                painted: &painted,
                outline: brushed.map(|(g, _)| (&**g, FillRule::NonZero)).or(outline.as_ref().map(|g| (g, orule))),
                letters: None,
                loose,
                bounds,
                kept: None,
                split: None,
                // Effects that change the item's pixels draw it apart from the art below, so what they
                // make blends with that art in the item's mode. Shadows and glows have modes of their own.
                blend: crate::renderer::coverage_item(f, item).blend(),
                part: StackPart::default(),
            };
            self.raster_fx_repeating(ctx, f, &content, &rfx, &mut |r, c, fr| r.paint_item(c, fr, n, source, item, ig, rule, ib, None, counts));
            ctx.set_transform(Affine::IDENTITY);
            if last {
                break;
            }
        }
    }

    /// What the raster effects of the one stroke of `n`, drawn as effects of `n` on its geometry `g`
    /// ([`effects::cuts_to_stroke`]), cut to: the outline of the stroke or of its brush art. `None` when
    /// `n`, with the fills and strokes it paints in `paints`, paints no stroke. The places of a stage
    /// drawn one after another at the same size share the outline of its line.
    pub(super) fn stroke_cut(&mut self, f: &Frame, n: &Node, paints: &Node, g: &BezPath) -> Option<StrokeCut> {
        let item = paints.appearance.items.iter().find(|i| !i.is_fill())?;
        if let Some(art) = self.item_brush_area(f, paints, item, item, g, true)
            && let Some((outline, loose)) = art.outline
        {
            return Some(StrokeCut { outline, loose, brush_art: Some(art.bounds) });
        }
        let AppearanceItem::Stroke(st) = item else { return None };
        let places = self.fx_places.as_ref().filter(|p| std::ptr::eq(&*p.stage, n));
        if let Some((px, outline)) = places.and_then(|p| p.stroke.borrow().clone())
            && (px - f.px).abs() <= f.px * 1e-9
        {
            return Some(StrokeCut { outline, loose: false, brush_art: None });
        }
        let outline = Arc::new(stroke_silhouette(f, st, g, GeomContext::of(n).rule, true));
        if let Some(places) = places {
            places.stroke.replace(Some((f.px, outline.clone())));
        }
        Some(StrokeCut { outline, loose: false, brush_art: None })
    }

    /// Where the brush art that `item`, drawn for the item `source` of `n`, paints along `ig`
    /// ([`Self::paint_item`]) lies, with its outline when `outlined` asks for it; `None` for a fill,
    /// a plain stroke and a stroke whose brush is unknown.
    fn item_brush_area(
        &mut self,
        f: &Frame,
        n: &Node,
        source: &AppearanceItem,
        item: &AppearanceItem,
        ig: &BezPath,
        outlined: bool,
    ) -> Option<crate::brush_fx::BrushArea> {
        let item = crate::renderer::coverage_item(f, item);
        let AppearanceItem::Stroke(st) = item.as_ref() else { return None };
        if st.width <= 0.0 {
            return None;
        }
        self.brush_area(f, n, ig, st, source, outlined)
    }

    /// Paint one fill or stroke of `n` on its geometry `ig` (bounds `ib`). `made`: it counts as made art.
    #[allow(clippy::too_many_arguments)]
    fn paint_item(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        n: &Node,
        source: &AppearanceItem,
        item: &AppearanceItem,
        ig: &BezPath,
        rule: FillRule,
        ib: Rect,
        kept_geometry: Option<&Arc<BezPath>>,
        made: bool,
    ) {
        if f.opts.shadows_only {
            return;
        }
        match crate::renderer::coverage_item(f, item).as_ref() {
            AppearanceItem::Fill(fl) => {
                if fl.opacity <= 0.0 {
                    return;
                }
                self.paint_layer(ctx, f, &fl.paint, (fl.opacity, fl.blend), || ig.bounding_box(), &mut |r, ctx, f| {
                    ctx.set_transform(f.view);
                    if let vectorcraft_color::Paint::Gradient(g) = &fl.paint
                        && g.contour().is_some()
                    {
                        r.draw_contour(ctx, f, g, ig, rule, (true, made, false));
                    } else if paint::set_paint(ctx, &fl.paint, ib, f, r) {
                        r.count_painted(ctx, f.view, ig, made);
                        r.fill_effect_path(ctx, f, ig, rule);
                    }
                });
            }
            AppearanceItem::Stroke(st) => {
                if st.width <= 0.0 {
                    return;
                }
                // Brushed strokes keep their brush art under effects (e.g. a glowing scatter brush).
                if st.brush.is_some() && self.draw_brush(ctx, f, n, ig, st, source) {
                    return;
                }
                self.draw_effect_stroke(ctx, f, ig, rule, st, ib, kept_geometry, made);
            }
        }
    }
}

/// What the raster effects of a stroke cut to ([`Renderer::stroke_cut`]).
pub(super) struct StrokeCut {
    pub(super) outline: Arc<BezPath>,
    /// Whether the art can leave parts of the outline clear ([`Content::loose`]).
    pub(super) loose: bool,
    /// Where the brush art of a brushed stroke lies.
    pub(super) brush_art: Option<Rect>,
}

/// Whether one of `fx` cuts to the outline of the content: Feather, Inner Glow, or Rasterize with
/// Create Clipping Mask.
pub(super) fn cuts_to_outline(fx: &[RasterFx]) -> bool {
    fx.iter().any(|fx| match fx {
        RasterFx::Feather { .. } | RasterFx::InnerGlow { .. } => true,
        RasterFx::Rasterize(r) => r.clipping_mask,
        _ => false,
    })
}

/// `item` as frame `f` draws its dashes ([`Frame::stroke`]).
fn item_as_dashed<'a>(f: &Frame, item: &'a AppearanceItem) -> Cow<'a, AppearanceItem> {
    match item {
        AppearanceItem::Stroke(st) => match f.stroke(st) {
            Cow::Borrowed(_) => Cow::Borrowed(item),
            Cow::Owned(st) => Cow::Owned(AppearanceItem::Stroke(st)),
        },
        AppearanceItem::Fill(_) => Cow::Borrowed(item),
    }
}

/// The outline of the line that plain stroke `st` paints along `path`, to fill non-zero, with its
/// arrowheads and on its side of the path (filled with `rule`) when `painted` asks for that.
fn stroke_silhouette(f: &Frame, st: &vectorcraft_doc::StrokeLayer, path: &BezPath, rule: FillRule, painted: bool) -> BezPath {
    #[cfg(test)]
    STROKE_ROW_OUTLINES.set(STROKE_ROW_OUTLINES.get() + 1);
    row_silhouette(&f.stroke(st), path, rule, painted, f.px * 0.25)
}

/// [`stroke_silhouette`] of `st` with its dashes, to the tolerance `tol`.
pub(super) fn row_silhouette(st: &vectorcraft_doc::StrokeLayer, path: &BezPath, rule: FillRule, painted: bool, tol: f64) -> BezPath {
    let w = effects::stroke::aligned_width(st, effects::stroke::is_closed(path));
    if painted {
        return crate::stroke::painted_outline(path, rule, st, w, tol);
    }
    crate::stroke::outline(&effects::stroke::stroke_pieces(path, st).line, st, w, tol)
}

/// The box the image of the Rasterize effect `r` of `item`, a fill or stroke drawn along `path`, is made
/// over in a document with the raster effects resolution `ppi`: that of its `outline`, a stroke's
/// arrowheads included. A stroke whose outline is empty, such as one of no weight, has the box of `path`.
pub(super) fn rasterize_item_bounds(
    item: &AppearanceItem,
    path: &BezPath,
    rule: FillRule,
    outline: &BezPath,
    ppi: f64,
    r: &effects::Rasterize,
) -> Rect {
    let bounds = if outline.elements().is_empty() { path.bounding_box() } else { outline.bounding_box() };
    if let AppearanceItem::Stroke(st) = item {
        if st.width <= 0.0 {
            return bounds;
        }
        let px = r.cell(72.0 / ppi);
        let min_width = crate::renderer::min_display_width(st, px, Affine::IDENTITY);
        if let Some(contour) = st.paint.contour() {
            if let Ok(region) = effects::stroke::contour_region(&craft_geom::PathData::from_bezpath(path), rule, st, min_width) {
                return region.bounds().map_or(bounds, |shape| region_box(contour, shape, &region));
            }
        } else if st.start_arrow.is_none() && st.end_arrow.is_none() {
            return bounds;
        }
        // A normal stroke includes its heads. Measure its line at the raster's own scale.
        let width = effects::stroke::aligned_width(st, effects::stroke::is_closed(path)).max(min_width);
        let pieces = effects::stroke::stroke_pieces(path, st);
        let fine = st.profile.is_none() && crate::stroke::fine(Affine::scale(1.0 / px), px);
        let line = crate::renderer::uncached_outline(&pieces.line, st, width, px * 0.25, fine);
        return std::iter::once(&line)
            .chain(pieces.heads.iter().map(|head| &head.outline))
            .filter(|part| !part.elements().is_empty())
            .map(Shape::bounding_box)
            .reduce(|a, b| a.union(b))
            .unwrap_or(bounds);
    }
    item.paint().contour().map_or(bounds, |contour| painted_box(contour, bounds, || outline.clone()))
}

/// Whether a Feather in `chain` follows the pixels that `content` draws ([`Content::loose`]), or those
/// that earlier effects painted ([`super::entries::StackPart::painted`]).
fn feathers_loose_art(content: &Content, chain: &[&RasterFx]) -> bool {
    (content.loose || content.part.painted) && chain.iter().any(|fx| matches!(fx, RasterFx::Feather { .. }))
}

/// Multiply each of `pm`'s premultiplied pixels by the matching value in `alphas` (0 clear, 255 kept).
fn scale_pixels(pm: &mut vello_cpu::Pixmap, alphas: impl IntoIterator<Item = u8>) {
    for (p, a) in pm.data_mut().iter_mut().zip(alphas) {
        let keep = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
        *p = vello_cpu::color::PremulRgba8 { r: keep(p.r), g: keep(p.g), b: keep(p.b), a: keep(p.a) };
    }
}

#[cfg(test)]
#[test]
fn paired_ink_and_bitmap_draws_replay_only_their_placement_visits() {
    use crate::placed_document::{ExpansionFrame, PLACEMENT_LIMIT};

    super::tests::with_small_banded_rasterize(|f, _| {
        let limit = PLACEMENT_LIMIT.replace(5);
        for cover in [false, true] {
            let _frame = ExpansionFrame::begin();
            let mut r = Renderer::new();
            assert!(r.placed_expanded.admit(1)); // an earlier sibling
            let mut counts = Vec::new();
            let mut draw = |r: &mut Renderer| {
                counts.push((0..3).filter(|_| r.placed_expanded.admit(2)).count());
            };
            if cover {
                r.bitmap_passes(f.opts, |r, _| draw(r));
            } else {
                let _ = r.ink_planes(&mut f.offscreen_context(12, 12), f, Ink::Cmy, &mut |r, _, _| draw(r));
            }
            assert_eq!(counts, [3, 3]);
            assert!(r.placed_expanded.admit(1), "the earlier sibling's consumed visit was not replayed");
            assert!(!r.placed_expanded.admit(2), "the repeated draw spends its admissions once, leaving no room for another");
        }
        PLACEMENT_LIMIT.set(limit);
    });
}
