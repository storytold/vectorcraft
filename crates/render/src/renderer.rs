use super::blobs::{
    blob_key, blob_key_with, blob_pixmap, blob_pixmap_with, image_mip, lookup, mask_value, mip_level, plain_image, shape_masked_image,
    white_shape_mask,
};
use super::clock::now;
use super::frame::{
    ClipEntry, ClipPaintEntry, Frame, FrameStats, GeomEntry, MAX_INLINE_DEPTH, MISSING_INLINE_LOGGED, PlacedEntry, PlacedKey, PlacedSlice, PtrMap,
    SliceEntry, Slices, SnappedClipEntry, StrokeEntry,
};
use super::geometry::{MAX_GUIDE_DASHES, polygon_length, rects_overlap, region_pixels};
use super::node_checks::{
    depends_on_document, drawable, holds_instance, holds_plugin_effect, holds_type, owns_stroke, painted_items, place, single_plain_fill, stain_bits,
};
use super::options::{
    AntiAlias, MAX_CONTEXT_SIDE, MAX_INK_SUPERSAMPLE, RenderOptions, Rendered, downsample, ink_supersample_factor, supersample_factor,
    supersample_fits,
};
use super::paint::{SUBSTITUTED, blend_mode, fill_rule};
use super::text_geom::{TextGeom, text_geom, text_geom_snapped};
use super::threads::{default_threads, single_threaded_context};
use super::{
    Affine, AppearanceItem, Arc, BezPath, BlendMode, Compose, Composite, Document, FillRule, FrameCache, HashMap, Ink, Mix, Node, NodeId, NodeKind,
    Pixmap, Rect, RenderContext, Renderer, Resources, Shape, StrokeAlign, StrokeLayer, SymbolBoxes, TextObject, TraceView, brush_fx, effects, fx,
    group, ink, kurbo, live, lru, peniko, proof, vello_cpu,
};
use crate::placed_document::Expansions;

#[cfg(test)]
pub(crate) use paint::{CONTROL_BOXES_MEASURED, SHAPES_CUT, SLICES_MADE, STROKES_OUTLINED, UNCACHED_DRAW_STROKES, anchors_moved, offset_between};

mod clipped_art;
mod images;
pub(crate) use images::{FoundStack, KeptTiles, WarpTiles, image_tint};
mod nodes;
pub(crate) use nodes::geom_key;
#[cfg(test)]
pub(crate) use nodes::with_wide_layer_budget;
mod paint;
pub(crate) use paint::{coverage_item, crop_reach, min_display_width, uncached_outline, view_cut_tolerance};
mod painted;
mod text;
pub(crate) use text::type_with_source_paints;

#[cfg(test)]
pub(crate) use paint::{CROP_STROKES, crop_line};
#[cfg(test)]
pub(crate) use text::{edge_coverage, edge_grid, type_reach};

#[cfg(test)]
thread_local! {
    /// Starting charge for exercising the symbol limit without allocating millions of nodes.
    pub(crate) static SYMBOL_START: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Starting extra symbol work for exercising the Rasterize band limit.
    pub(crate) static BAND_EXTRA_SYMBOL_START: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Starting symbol work of repeated draws for exercising its limit.
    pub(crate) static REPEAT_SYMBOL_START: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Paired ink passes retried at the current sampling phase on this thread.
    static INK_RETRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static FRAME_DRAWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn ink_retries() -> u64 {
    INK_RETRIES.get()
}

#[cfg(test)]
pub(crate) fn frame_draws() -> u64 {
    FRAME_DRAWS.get()
}

/// Pixels of a picture, counted from its top left one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// [`Document::with_open_fills_hidden`], or `None` when that is `doc` itself. On the heap: drawing a
/// document can read the files placed in it, which are drawn in turn.
#[inline(never)]
fn open_fills_hidden(doc: &Document) -> Option<Box<Document>> {
    match doc.with_open_fills_hidden() {
        std::borrow::Cow::Borrowed(_) => None,
        std::borrow::Cow::Owned(drawn) => Some(Box::new(drawn)),
    }
}

/// What `make` makes, on the heap as [`open_fills_hidden`]'s document is.
#[inline(never)]
fn on_heap<T>(make: impl FnOnce() -> T) -> Box<T> {
    Box::new(make())
}

/// What [`Renderer::render_as`] returns: screen colors, ink amounts in the working CMYK space
/// ([`Renderer::render_region_inks`]) or the black coverage of a CMYK document
/// ([`Renderer::render_region_black_coverage`]). A sample collects the applicable ink buffers
/// together with its display pixels.
#[derive(Clone, Copy)]
enum FrameOutput<'a> {
    Display,
    Inks,
    BlackCoverage,
    Sample(&'a std::cell::RefCell<RegionPlanes>),
}

#[derive(Default)]
struct RegionPlanes {
    inks: Option<Vec<u8>>,
    coverage: Option<Vec<u8>>,
}

/// Display pixels and optional CMYK buffers from the same region rendering. All buffers share
/// the display frame's dimensions and row order.
pub struct RegionSample {
    /// RGBA display pixels and their frame dimensions.
    pub display: Rendered,
    /// Premultiplied working CMYK ink amounts, four bytes per pixel; absent for display-only views.
    pub inks: Option<Vec<u8>>,
    /// Rich-black eligibility, one byte per pixel; absent when the display skips that pass.
    pub black_coverage: Option<Vec<u8>>,
}

/// A region's art and its coverage ([`Renderer::render_region_and_coverage`]), of the same dimensions.
pub struct RegionCoverage {
    /// The art's pixels.
    pub art: Rendered,
    /// The art drawn for its coverage: its alpha is the share of each pixel the art covers.
    pub coverage: Rendered,
    /// Whether the art was drawn with [`RenderOptions::coverage_bands`]. Another draw of the same
    /// region uses it to make the same images in bands.
    pub coverage_bands: bool,
}

/// The most pixels of a frame that a renderer of [`Renderer::for_pictures`] rasterizes on the calling
/// thread. Starting worker threads takes longer than drawing the art of one object at this size.
const CALLING_THREAD_PIXELS: u32 = 1 << 20;

impl Renderer {
    /// A new renderer for pictures of single objects, images or thumbnails, which are many and mostly
    /// small. A renderer starts its worker threads again for each new frame size. This one starts them
    /// only for a frame of more than 2²⁰ pixels, supersampling included, and rasterizes a smaller one,
    /// and composes its ink planes, on the calling thread. The colors of a large CMYK image can still be
    /// converted on more threads. The pixels are those of a renderer of [`Self::new`].
    pub fn for_pictures() -> Self {
        Self { for_pictures: true, ..Self::new() }
    }

    /// The worker threads that rasterize a frame of `w` × `h` pixels and compose its ink planes.
    pub(crate) fn frame_threads(&self, w: u16, h: u16) -> u16 {
        let small = u32::from(w) * u32::from(h) <= CALLING_THREAD_PIXELS;
        if self.for_pictures && small { 0 } else { self.threads }
    }

    /// A new renderer for the canvas and for whole pages: it draws a frame of any size on
    /// [`default_threads`] worker threads. [`Self::for_pictures`] makes one for many small pictures.
    pub fn new() -> Self {
        // Envelopes map type from its glyphs here too, without an engine session.
        vectorcraft_text::register_envelope_ink();
        Self {
            texts: FrameCache::new(lru::TEXT_BUDGET, 1024),
            text_ids: PtrMap::default(),
            text_fonts: 0,
            clips: FrameCache::new(lru::CLIP_BUDGET, 256),
            snapped_clips: FrameCache::new(lru::CLIP_BUDGET, 64),
            painted_clips: FrameCache::new(lru::CLIP_BUDGET, 64),
            letters_grids: FrameCache::new(lru::LETTERS_GRID_BUDGET, 1024),
            threads: default_threads(),
            for_pictures: false,
            geom: PtrMap::default(),
            outline_plain: PtrMap::default(),
            outline_sources: PtrMap::default(),
            flat_layer_bounds: None,
            wide_layers: PtrMap::default(),
            wide_layers_dropped: 0,
            kept: PtrMap::default(),
            symbols: vec![],
            symbol_scales: [None, None],
            reaches: vec![],
            reaches_of: vec![],
            #[cfg(test)]
            reaches_measured: 0,
            plugin_revision: 0,
            trim_key: 0,
            brush_library: None,
            placed_reads: vectorcraft_doc::placed_document::reads_state(),
            layout_fonts: vectorcraft_text::layout_inputs(),
            painting_plugins: false,
            paint_names: 0,
            strokes: PtrMap::default(),
            moved_strokes: PtrMap::default(),
            char_strokes: FrameCache::new(lru::CHAR_STROKE_BUDGET, 0),
            effect_strokes: FrameCache::new(lru::made_budget(lru::EFFECT_STROKE_BUDGET), 0),
            cur: None,
            made_again: false,
            brush_overprints: false,
            made_strokes: 0,
            in_made_art: false,
            made_drawn: 0,
            left_out_before: 0,
            made_art_omitted: false,
            queued: Default::default(),
            queue_limit: super::made_art::queue_limit(),
            held: Default::default(),
            apart_pixels: 0,
            apart_limit: super::made_art::APART_PIXELS,
            fx_owner: None,
            live_root: None,
            fx_geom: FrameCache::new(lru::made_budget(lru::FX_GEOM_BUDGET), 256),
            fx_stages: PtrMap::default(),
            fx_placement: None,
            fx_placed: None,
            fx_places: None,
            fx_stage_instance: None,
            repeat_levels: 0,
            fx_reach: PtrMap::default(),
            fx_place: 0,
            stamp: 0,
            alpha: 1.0,
            band: None,
            contexts: Vec::new(),
            resources: Resources::new(),
            stats: FrameStats::default(),
            brushes: Default::default(),
            shadows: PtrMap::default(),
            shadows_kept: 0,
            shadows_swept: 0,
            pixel_fx: PtrMap::default(),
            prepaid_effect: None,
            filter_effect_owner: None,
            ink_pan_reuse: None,
            ink_retry: false,
            bitmap_ink_pass: false,
            type_edges: FrameCache::new(lru::TYPE_EDGE_BUDGET, 0),
            doc_inputs: Default::default(),
            live: live::LiveCache::default(),
            knockout: false,
            shape_of: 0,
            apart_of: 0,
            fx_arts: FrameCache::new(lru::made_budget(lru::FX_ART_BUDGET), 256),
            three_d_draft: false,
            measured: PtrMap::default(),
            measured_fx_geom: PtrMap::default(),
            measured_bytes: 0,
            measured_budget: lru::made_budget(lru::MEASURED_BUDGET),
            measuring: false,
            pass_bounds: PtrMap::default(),
            pass_pieces: PtrMap::default(),
            pass_brushes: PtrMap::default(),
            pass_result_art: PtrMap::default(),
            three_d_bounds: PtrMap::default(),
            drawn_effects: PtrMap::default(),
            three_d_kept: 0,
            #[cfg(test)]
            three_d_sweeps: 0,
            rasterize_bounds: PtrMap::default(),
            shown_bounds: PtrMap::default(),
            shown_kept: 0,
            #[cfg(test)]
            shown_sweeps: 0,
            #[cfg(test)]
            shown_measured: 0,
            placed_arts: FrameCache::new(lru::made_budget(lru::PLACED_ART_BUDGET), 256),
            placed_frame: None,
            nested: 0,
            backdrop: None,
            blends: PtrMap::default(),
            #[cfg(test)]
            blends_swept: 0,
            clip_paths: vec![],
            picture: None,
            image_left_out: None,
            tile_side: None,
            offscreen_live: 0,
            offscreen_budget: 0,
            symbol_nodes: 0,
            work_asked: Default::default(),
            rasterize_band: None,
            rasterize_band_fixed_grid: false,
            band_extra_symbol_nodes: 0,
            band_extra_stack_work: 0,
            repeat_symbol_nodes: 0,
            repeat_charge: Default::default(),
            fx_casting: false,
            band_pixels: Default::default(),
            band_shared: Default::default(),
            twice_drawn: 0,
            symbols_held: false,
            symbols_verified: false,
            placed_expanded: Default::default(),
            knockout_passes: 0,
            clip_paints: FrameCache::new(lru::CLIP_BUDGET, 256),
            shared_masks: Default::default(),
            masks_drawn: 0,
            mask_art_depth: 0,
            masks_retried: 0,
            stroke_slices: PtrMap::default(),
            moved_slices: PtrMap::default(),
            adjusts: HashMap::new(),
            dim_images: None,
            template_dim: None,
            host_outline_images: None,
            in_warp_piece: false,
            in_warp_run: false,
            inline_depth: 0,
            open_symbols: Vec::new(),
            raster: vello_cpu::RasterizerSettings::default(),
            isolation: None,
            isolation_settled: false,
            outline_type_ids: Vec::new(),
            outline_type: false,
            proof_art: None,
            proof_source_art: None,
            placed_inks: None,
            proof_plates: None,
            placed_proof_art: HashMap::new(),
            placed_composite_proof: FrameCache::new(lru::PLACED_COMPOSITE_PROOF_BUDGET, 0),
            frame_placed_composite_proofs: Default::default(),
            mounted_proof_art: None,
            mounted_proof_source_art: None,
            hairline: 1.0,
            beside_strip: None,
            stacks: None,
            stacked: None,
            piece_clip: None,
            kept_tiles: Vec::new(),
            warp_tiles: Vec::new(),
            stack_tiles: Vec::new(),
            stack_files: None,
            stacked_page: 0,
            bilevel: HashMap::new(),
            stack_work: 0,
            stack_budget: u64::MAX,
            stack_spent: 0,
            made_stacks_only: false,
            #[cfg(test)]
            stack_member_keys: 0,
            #[cfg(test)]
            stack_bilevel_lookups: 0,
            #[cfg(test)]
            stack_validations: std::cell::Cell::new(0),
        }
    }

    /// Render `doc` into a `width`×`height` image using `view` (document → pixel transform). Type
    /// set in one of the document's composite fonts draws in the document's definition, also when
    /// no session has registered it (a document that is not in front, or read from a file).
    pub fn render(&mut self, doc: &Document, width: u32, height: u32, view: Affine, opts: &RenderOptions) -> Rendered {
        self.render_document(doc, width, height, view, opts, None)
    }

    /// [`Self::render`] with the pixels in words of four bytes ([`Rendered`]), rendered into
    /// that buffer.
    pub fn render_words(&mut self, doc: &Document, width: u32, height: u32, view: Affine, opts: &RenderOptions) -> Rendered<Vec<u32>> {
        self.render_document(doc, width, height, view, opts, None)
    }

    /// Render a plain RGB canvas patch using a separate renderer. Raster effects and offscreen
    /// group compositing require the full render.
    pub fn render_plain_patch(&mut self, doc: &Document, width: u32, height: u32, view: Affine, opts: &RenderOptions) -> Option<Rendered> {
        self.plain_patch(doc, width, height, view, opts)
    }

    /// [`Self::render_plain_patch`] with the pixels in words of four bytes, as
    /// [`Self::render_words`] returns them.
    pub fn render_plain_patch_words(
        &mut self,
        doc: &Document,
        width: u32,
        height: u32,
        view: Affine,
        opts: &RenderOptions,
    ) -> Option<Rendered<Vec<u32>>> {
        self.plain_patch(doc, width, height, view, opts)
    }

    fn plain_patch<P: FramePixels>(&mut self, doc: &Document, width: u32, height: u32, view: Affine, opts: &RenderOptions) -> Option<Rendered<P>> {
        if doc.color_mode != vectorcraft_doc::ColorMode::Rgb || opts.mask_view.is_some() || opts.supersample {
            return None;
        }
        let hit = std::cell::Cell::new(false);
        let image = self.render_document(doc, width, height, view, opts, Some(&hit));
        (!hit.get()).then_some(image)
    }

    fn render_document<P: FramePixels>(
        &mut self,
        doc: &Document,
        width: u32,
        height: u32,
        view: Affine,
        opts: &RenderOptions,
        patch: Option<&std::cell::Cell<bool>>,
    ) -> Rendered<P> {
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
        let _frame = vectorcraft_text::KeptLayoutsFrame::begin();
        self.render_as(doc, width, height, view, opts, FrameOutput::Display, false, 1, patch)
    }

    /// Render display colors, CMYK ink amounts, or black coverage. `cell` is the side of a
    /// pixel of the output in pixels of this render: the supersampling factor while an export
    /// draws its art at several times its size, else 1 ([`Frame::output`]). With `exact_pans` or
    /// a non-display output, no raster kept for pans draws resampled after a pan by part of a pixel
    /// ([`Frame::exact_pans`]).
    #[allow(clippy::too_many_arguments)]
    fn render_as<P: FramePixels>(
        &mut self,
        doc: &Document,
        width: u32,
        height: u32,
        view: Affine,
        opts: &RenderOptions,
        output: FrameOutput<'_>,
        exact_pans: bool,
        cell: u32,
        patch: Option<&std::cell::Cell<bool>>,
    ) -> Rendered<P> {
        let start = now();
        let placement_before = crate::placed_document::refused_placed_expansions();
        let _reads = crate::placed_document::CanvasReads::of(opts);
        let drawn = open_fills_hidden(doc);
        let doc = drawn.as_deref().unwrap_or(doc);
        // The supersampled render below makes these for itself, from the same document and options.
        let (own, asked) = (doc, opts);
        let inks = on_heap(|| proof::with_placed_inks(doc, opts, &mut self.placed_inks));
        let doc = (*inks).as_ref().unwrap_or(doc);
        let adjusted = proof::document_separations(doc, opts);
        let opts = adjusted.as_ref().unwrap_or(opts);
        let exact_pans = exact_pans || opts.supersample;
        if opts.supersample && opts.anti_alias == AntiAlias::Art && opts.mask_view.is_none() {
            let (w, h) = (width.clamp(1, MAX_CONTEXT_SIDE), height.clamp(1, MAX_CONTEXT_SIDE));
            if let Some(k) = Self::supersample_for(doc, view, w, h, opts) {
                #[cfg(test)]
                SUPERSAMPLED_BY.with(|v| v.borrow_mut().push(k));
                let hard = RenderOptions { anti_alias: AntiAlias::None, supersample: false, ..asked.clone() };
                let hairline = std::mem::replace(&mut self.hairline, f64::from(k));
                let big: Rendered = self.render_as(own, w * k, h * k, Affine::scale(f64::from(k)) * view, &hard, output, true, k, patch);
                self.hairline = hairline;
                if let FrameOutput::Sample(extra) = output {
                    let mut extra = extra.borrow_mut();
                    if let Some(inks) = &mut extra.inks {
                        let mut small = vec![0; w as usize * h as usize * 4];
                        downsample(inks, big.width as usize, k as usize, &mut small);
                        *inks = small;
                    }
                    if let Some(coverage) = &mut extra.coverage {
                        let mut small = vec![0; w as usize * h as usize];
                        downsample_coverage(coverage, big.width as usize, k as usize, &mut small);
                        *coverage = small;
                    }
                }
                let mut pixels = P::blank(w as usize * h as usize);
                downsample(&big.pixels, big.width as usize, k as usize, pixels.bytes_mut());
                #[cfg(test)]
                group::FINISHED.with(|p| p.set(pixels.bytes_mut().as_ptr() as usize));
                drop(big);
                self.finish_placement_stats(placement_before);
                self.stats.micros = now().saturating_sub(start);
                return Rendered { width: w, height: h, pixels };
            }
        }
        self.check_plugins(doc);
        // The document's own symbols: proofing rewrites the colors and blend modes of their art.
        self.check_symbols(doc);
        if !proof::overprints(opts) {
            self.mounted_proof_art = None;
            self.mounted_proof_source_art = None;
        }
        let source = on_heap(|| proof::source_colors(doc, opts, &mut self.proof_source_art));
        let unseparated = (*source).as_ref().map(|_| doc.symbol_boxes().quick().with_brush_check(vectorcraft_brush::is_brush));
        let bitmap_source =
            (*source).as_deref().map(|doc| doc.symbol_boxes().quick().with_darkened_files(true).with_brush_check(vectorcraft_brush::is_brush));
        let prepared = on_heap(|| proof::prepare(doc, opts, &mut self.proof_art));
        let doc: &Document = &prepared;
        self.measure_reaches_in(&[doc]);
        let w = width.clamp(1, MAX_CONTEXT_SIDE) as u16;
        let h = height.clamp(1, MAX_CONTEXT_SIDE) as u16;
        // Raster filters (drop shadow, glows, blur) are rendered offscreen on this thread when the
        // main context is multithreaded (see `fx::with_filters`).
        let threads = self.threads;
        self.stats = FrameStats::default();
        let inv = view.inverse();
        let visible = inv.transform_rect_bbox(Rect::new(0.0, 0.0, w as f64, h as f64));
        let px = 1.0 / view.determinant().abs().sqrt().max(1e-12);
        // A proof that preserves the colors' numbers proofs each colour as it is painted; the hold
        // keeps that proof registered until the frame is drawn.
        let (screen, _proof) = match proof::preserving(opts) {
            Some(p) => {
                let (ink, hold) = ink::proofed_ink(p);
                (ink, Some(hold))
            }
            None if opts.rich_black => (Ink::RichBlack, None),
            None => (Ink::Display, None),
        };
        let symbols = doc.symbol_boxes().quick().with_darkened_files(proof::overprints(opts)).with_brush_check(vectorcraft_brush::is_brush);
        let display = matches!(output, FrameOutput::Display | FrameOutput::Sample(_));
        let plates = proof::plate_lut_kept(opts, doc, self.proof_plates.as_ref());
        self.proof_plates.clone_from(&plates);
        let hidden_inputs = Frame::hidden_inputs(opts);
        let editor_marks = std::cell::Cell::new(false);
        let blended_editor_marks = std::cell::Cell::new(false);
        let frame = Frame {
            mt: threads > 0,
            neutral_editor_marks: false,
            editor_reference: 255,
            unseparated_art: None,
            editor_marks: (display && proof::colored_plate(opts).is_some()).then_some(&editor_marks),
            blended_editor_marks: (display && proof::colored_plate(opts).is_some()).then_some(&blended_editor_marks),
            editor_probe: None,
            blending_editor_marks: false,
            unseparated: unseparated.as_ref(),
            bitmap_source: bitmap_source.as_ref(),
            mask_source: unseparated.as_ref(),
            brush_plate: doc.brush_plate.as_ref().filter(|plate| !plate.is_postscript()),
            exact_pans: !display || exact_pans,
            patch,
            doc,
            symbols: &symbols,
            view,
            visible,
            px,
            coarser: 1.0,
            opts,
            hidden_inputs,
            ink: screen,
            output: Affine::scale(1.0 / f64::from(cell.max(1))) * view,
            plates: plates.as_deref(),
        };
        self.draft_three_d(opts.three_d_draft);
        let _crossed = self.cross_placed(&frame);
        let _placements = crate::placed_document::ExpansionFrame::begin();
        let _tiles = crate::pattern::TileFrame::begin();
        self.begin_frame();
        crate::contour::begin_frame();
        // View Opacity Mask: the mask's coverage in greyscale instead of the artwork.
        if let Some(m) = opts.mask_view.and_then(|id| doc.node(id)).and_then(|n| n.extras().mask.as_deref()) {
            let pixels = if matches!(output, FrameOutput::BlackCoverage) {
                P::blank(usize::from(w) * usize::from(h))
            } else {
                P::from_bytes(
                    self.mask_values(&frame, m, w, h)
                        .unwrap_or_else(|| vec![0; w as usize * h as usize])
                        .into_iter()
                        .flat_map(|v| [v, v, v, 255])
                        .collect(),
                )
            };
            self.end_frame();
            self.stats.symbol_art = symbols.art_measured();
            self.finish_placement_stats(placement_before);
            self.stats.micros = now().saturating_sub(start);
            return Rendered { width: w as u32, height: h as u32, pixels };
        }
        let initial_budgets = (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work);
        let initial_band_work = (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels.clone());
        let initial_placements = self.placed_expanded.snapshot();
        let mut pixels = if matches!(output, FrameOutput::BlackCoverage) && !ink::needs_black_coverage(opts) {
            P::blank(usize::from(w) * usize::from(h))
        } else if matches!(output, FrameOutput::Inks) || Self::blends_in_cmyk(doc, opts) {
            // Blending in CMYK: one frame per ink plane, then their inks shown on screen (through a
            // proof that preserves the numbers, when one is on: the planes hold the inks as they
            // are, images included).
            let planes = if proof::preserving(opts).is_some() { None } else { frame.plates };
            let banded = crate::fx::draws_in_bands(opts);
            let before = self.stats;
            let work_fallbacks = crate::fx::band_work_fallbacks();
            let refused_placements = crate::placed_document::refused_placed_expansions();
            let band_fallbacks = crate::rasterize_band_fallbacks();
            let decode_failures = crate::paint::DecodeMark::now();
            let budgets = (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work);
            self.ink_pan_reuse = (opts.image_mips && !opts.precise && !opts.skip_templates && !frame.exact_pans).then(PtrMap::default);
            let mut cmy: Vec<u8> = self.draw_frame(&Frame { ink: Ink::Cmy, plates: planes, ..frame }, w, h);
            let mut stats = self.stats;
            // Each ink pass starts with the same symbol, offscreen, and extra band allowances.
            // Banded frames also give each pass the same starting stack allowance and charge both passes.
            (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget) = (budgets.0, budgets.1, budgets.2, budgets.3);
            (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = initial_band_work.clone();
            let cmy_placements = self.placed_expanded.snapshot();
            self.placed_expanded.replay_from(&initial_placements);
            let mut k: Vec<u8> =
                self.with_ink_stack_allowance(banded, budgets.4, |r| r.draw_frame(&Frame { ink: Ink::K, plates: planes, ..frame }, w, h));
            self.placed_expanded.finish_repeat(&cmy_placements);
            if self.ink_pan_reuse.take().is_some_and(|seen| seen.values().any(crate::InkPanReuse::splits_planes)) {
                // One plane drew a content's kept raster resampled and the other made it again:
                // both passes draw again at the current sampling phase.
                #[cfg(test)]
                INK_RETRIES.set(INK_RETRIES.get().saturating_add(1));
                self.stats = before;
                crate::fx::restore_band_work_fallbacks(work_fallbacks);
                crate::placed_document::restore_refused_expansions(refused_placements);
                crate::fx::restore_rasterize_band_fallbacks(band_fallbacks);
                decode_failures.restore();
                (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work) = budgets;
                (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = initial_band_work.clone();
                // Both first-pass ink buffers are discarded, so undo their placements too.
                self.placed_expanded.restore(initial_placements.clone());
                self.ink_retry = true;
                drop((std::mem::take(&mut cmy), std::mem::take(&mut k)));
                cmy = self.draw_frame(&Frame { ink: Ink::Cmy, plates: planes, ..frame }, w, h);
                stats = self.stats;
                (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget) = (budgets.0, budgets.1, budgets.2, budgets.3);
                (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = initial_band_work.clone();
                let cmy_placements = self.placed_expanded.snapshot();
                self.placed_expanded.replay_from(&initial_placements);
                k = self.with_ink_stack_allowance(banded, budgets.4, |r| r.draw_frame(&Frame { ink: Ink::K, plates: planes, ..frame }, w, h));
                self.placed_expanded.finish_repeat(&cmy_placements);
                self.ink_retry = false;
            }
            self.keep_pass_stats(stats);
            if matches!(output, FrameOutput::Inks) {
                let pixels = ink::amounts(&cmy, &k);
                drop((cmy, k));
                P::from_bytes(pixels)
            } else {
                // A display frame draws the coverage only when a pixel can use it. The other outputs
                // give the coverage itself.
                let covers = ink::needs_black_coverage(opts) && (!matches!(output, FrameOutput::Display) || ink::holds_pure_black(&cmy, &k));
                let rich = if covers {
                    self.black_coverage(budgets, initial_band_work.clone(), &initial_placements, banded, |r, ink| {
                        r.draw_frame(&Frame { ink, exact_pans: true, plates: None, ..frame }, w, h)
                    })
                } else {
                    Vec::new()
                };
                if let FrameOutput::Sample(extra) = output {
                    *extra.borrow_mut() = RegionPlanes { inks: Some(ink::amounts(&cmy, &k)), coverage: (!rich.is_empty()).then(|| rich.clone()) };
                }
                if matches!(output, FrameOutput::BlackCoverage) {
                    // Store coverage in four bytes per pixel for the same downsampling as the frame.
                    for (i, pixel) in cmy.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        *pixel = [rich.get(i).copied().unwrap_or(0); 4];
                    }
                    drop(k);
                    P::from_bytes(cmy)
                } else {
                    let (pixels, composed) = ink::compose_as(&cmy, &k, &rich, opts, self.frame_threads(w, h));
                    self.stats.ink_threads = composed;
                    pixels
                }
            }
        } else if matches!(output, FrameOutput::BlackCoverage) {
            P::blank(usize::from(w) * usize::from(h))
        } else {
            self.draw_frame(&frame, w, h)
        };
        let bytes = pixels.bytes_mut();
        // The visibility passes draw with new renderers, which make every stack in the frame.
        if display && !bytes.is_empty() && !self.leaves_stacks_out() {
            let reference = editor_marks.get().then(|| {
                // Blend-neutral editor marks measure ink coverage. The display pixels
                // retain the original paint, alpha, and stacking order.
                let stats = self.stats;
                let budgets = (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work);
                let band_work = (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels.clone());
                (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work) = initial_budgets;
                (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = initial_band_work.clone();
                let displayed_placements = self.placed_expanded.snapshot();
                self.placed_expanded.replay_from(&initial_placements);
                let reference = Frame { neutral_editor_marks: true, editor_marks: None, ..frame };
                let drawn = self.draw_frame::<Vec<u8>>(&reference, w, h);
                self.placed_expanded.finish_repeat(&displayed_placements);
                (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work) = budgets;
                (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = band_work;
                self.stats = stats;
                drawn
            });
            let visibility = blended_editor_marks.get().then(|| self.editor_visibility(&frame, w, h, &initial_placements));
            proof::post(bytes, opts, doc, reference.as_deref(), visibility.as_ref());
            if frame.editor_marks.is_some()
                && let Some(bg) = opts.background
            {
                over_background(bytes, frame.ink.fixed8(screen_under_art(&frame, bg)));
            }
        }
        self.end_frame();
        self.stats.symbol_art = symbols.art_measured();
        self.finish_placement_stats(placement_before);
        self.stats.micros = now().saturating_sub(start);
        Rendered { width: w as u32, height: h as u32, pixels }
    }

    /// Count refusals that survived the render's speculative work, including
    /// nested renderers (pattern tiles and visibility passes). A frame that
    /// refused a placement cannot supply pixels for a partial redraw.
    fn finish_placement_stats(&mut self, before: u64) {
        self.stats.placement_refusals = crate::placed_document::refused_placed_expansions().wrapping_sub(before);
        if self.stats.placement_refusals > 0 {
            self.stats.view_sized = self.stats.view_sized.max(1);
        }
    }

    /// In both visibility passes the ordinary artwork is identical. Their difference
    /// follows marks through group transparency, clipping, and later paint.
    fn editor_visibility(&self, frame: &Frame, w: u16, h: u16, initial_placements: &Expansions) -> [Vec<u8>; 2] {
        [0, 255].map(|value| {
            let probe = Frame { editor_probe: Some(value), editor_marks: None, blended_editor_marks: None, ..*frame };
            let mut renderer = Renderer { threads: self.threads, for_pictures: self.for_pictures, ..Renderer::new() };
            renderer.hairline = self.hairline;
            renderer.draft_three_d(frame.opts.three_d_draft);
            let _crossed = renderer.cross_placed(&probe);
            renderer.begin_frame();
            let displayed_placements = renderer.placed_expanded.snapshot();
            renderer.placed_expanded.replay_from(initial_placements);
            let drawn = renderer.draw_frame(&probe, w, h);
            renderer.placed_expanded.finish_repeat(&displayed_placements);
            drawn
        })
    }

    /// Give this ink pass the starting stack allowance in a banded frame, then charge its work
    /// on top of earlier passes. Other frames share a running stack allowance.
    pub(crate) fn with_ink_stack_allowance<T>(&mut self, banded: bool, start: u64, draw: impl FnOnce(&mut Self) -> T) -> T {
        if !banded {
            return draw(self);
        }
        let previous = std::mem::replace(&mut self.stack_work, start);
        let result = draw(self);
        self.stack_work = previous.saturating_add(self.stack_work.saturating_sub(start));
        result
    }

    /// Render vector black eligibility through the artwork's clipping, opacity and blends.
    /// Coverage starts with the same allowances as the ink planes in a banded frame.
    fn black_coverage(
        &mut self,
        budgets: (u64, u32, u64, u64, u64),
        band_work: (u64, u64, u64, fx::BandPixels),
        initial_placements: &Expansions,
        banded: bool,
        mut draw: impl FnMut(&mut Self, Ink) -> Vec<u8>,
    ) -> Vec<u8> {
        (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget) = (budgets.0, budgets.1, budgets.2, budgets.3);
        (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = band_work;
        let stats = self.stats;
        let ink_placements = self.placed_expanded.snapshot();
        self.placed_expanded.replay_from(initial_placements);
        let coverage = self.with_ink_stack_allowance(banded, budgets.4, |r| ink::black_coverage(&draw(r, Ink::BlackCoverage)));
        self.placed_expanded.finish_repeat(&ink_placements);
        self.keep_pass_stats(stats);
        coverage
    }

    /// Go back to `first`, the stats before another ink pass of the frame, with what that pass drew
    /// differently from a whole still frame: stacks drawn image by image, and drafts and larger cells
    /// of contour gradients, whose pictures each pass keeps for itself.
    pub(crate) fn keep_pass_stats(&mut self, first: FrameStats) {
        let pass = std::mem::replace(&mut self.stats, first);
        self.stats.stacks_deferred = pass.stacks_deferred;
        self.stats.moved += pass.drafted - first.drafted;
        self.stats.drafted = pass.drafted;
        // Each pass draws the same art. Only what the first one did not already count matters.
        if first.view_sized == 0 && pass.view_sized > 0 {
            self.stats.view_sized = 1;
        }
        if first.contour_reduced == 0 && pass.contour_reduced > 0 {
            self.stats.contour_reduced = 1;
        }
    }

    /// Limit the pixels each frame reads making the pixels of stacked colorized images (and
    /// finding whether they are black and white) to `budget` once it has read some, such as
    /// [`crate::STACK_WORK_BUDGET`]: the stacks past it are drawn image by image, counted in
    /// [`FrameStats::stacks_deferred`], and made in the frames after. For a view that draws again;
    /// a renderer starts without a limit, so an export draws every stack whole.
    pub fn set_stack_budget(&mut self, budget: u64) {
        self.stack_budget = budget;
    }

    /// Start the frames drawn from now on with `spent` of their budget ([`Self::set_stack_budget`])
    /// already used, for a view drawn in several frames that share one budget: pass
    /// [`Self::stack_work`] after each of them, and 0 before the next view.
    pub fn set_stack_spent(&mut self, spent: u64) {
        self.stack_spent = spent;
    }

    /// Whether the frames drawn from now on use only the stacks' pixels made already. The images of
    /// any other stack are left out, not decoded for it, and counted in
    /// [`FrameStats::stacks_deferred`], and nothing is spent of the budget: such a frame is only
    /// for use when that count is 0.
    pub fn set_made_stacks_only(&mut self, only: bool) {
        self.made_stacks_only = only;
    }

    /// Whether this frame draws only the stacks made and has left an image of another out.
    pub(crate) fn leaves_stacks_out(&self) -> bool {
        self.made_stacks_only && self.stats.stacks_deferred > 0
    }

    /// What the last frame used of its budget ([`Self::set_stack_budget`]), with what was used
    /// before it ([`Self::set_stack_spent`]).
    pub fn stack_work(&self) -> u64 {
        self.stack_work
    }

    /// Start a frame: cache entries used from now on are marked with its stamp.
    pub(crate) fn begin_frame(&mut self) {
        if std::mem::take(&mut self.made_art_omitted) {
            self.clear_drawn_pixels();
        }
        self.stamp += 1;
        self.frame_placed_composite_proofs.clear();
        self.measuring = false;
        self.inline_depth = 0;
        self.open_symbols.clear();
        self.ink_retry = false;
        self.bitmap_ink_pass = false;
        // Nothing is drawn offscreen yet (even if an earlier frame stopped part way).
        (self.offscreen_live, self.offscreen_budget) = (0, 0);
        self.in_made_art = false;
        self.start_made_art();
        (self.fx_placement, self.fx_placed, self.fx_places, self.fx_place) = (None, None, None, 0);
        self.fx_stage_instance = None;
        self.repeat_levels = 0;
        self.symbol_nodes = 0;
        self.work_asked = Default::default();
        self.rasterize_band = None;
        self.rasterize_band_fixed_grid = false;
        self.band_extra_symbol_nodes = 0;
        self.band_extra_stack_work = 0;
        self.repeat_symbol_nodes = 0;
        self.repeat_charge = Default::default();
        self.fx_casting = false;
        self.band_pixels = Default::default();
        self.band_shared.clear();
        #[cfg(test)]
        {
            self.symbol_nodes = SYMBOL_START.get();
            self.band_extra_symbol_nodes = BAND_EXTRA_SYMBOL_START.get();
            self.repeat_symbol_nodes = REPEAT_SYMBOL_START.get();
        }
        self.twice_drawn = 0;
        self.knockout_passes = 0;
        // No knockout element is drawn yet: another object can be at the same address by now.
        (self.shape_of, self.apart_of) = (0, 0);
        self.shared_masks = Default::default();
        self.mask_art_depth = 0;
        self.masks_retried = 0;
        self.placed_frame = None;
        self.placed_expanded = Default::default();
        self.kept_tiles.clear();
        self.warp_tiles.clear();
        self.stack_tiles.clear();
        self.stack_files = None;
        self.stack_work = self.stack_spent;
        // Swept here because a frame can be started and never ended.
        self.sweep_blends();
    }

    /// Drop stale bounds and paths, including old versions of edited nodes: those last used more
    /// than three frames before frame `g`.
    fn sweep_node_geometry(&mut self, g: u64) {
        let recent = |stamp: u64| g.saturating_sub(stamp) <= 3;
        // The document measured can be dropped before the next frame, and its address used again.
        self.measure_reaches_in(&[]);
        // Swept however few the entries: each keeps its node alive, and an object dragged or
        // edited makes a new node (with its layer) in every frame. Kept until there were 1,024 of
        // them, a drag left up to that many old copies of the object alive, each with all its
        // members (and, for a compound path, its assembled path).
        self.geom.retain(|_, e| recent(e.stamp));
        // A wide layer's member boxes stay while its own bounds stay in `geom`: a frame that culls
        // the whole layer does not look at them.
        let geom = &self.geom;
        self.wide_layers.retain(|&(_, mode), versions| {
            versions.retain(|e| {
                let bounds = geom.get(&(Arc::as_ptr(&e.layer) as usize | mode));
                recent(e.stamp) || bounds.is_some_and(|k| Arc::ptr_eq(&k.node, &e.layer) && k.raster_ppi == e.raster_ppi)
            });
            !versions.is_empty()
        });
        self.outline_plain.retain(|_, e| recent(e.2));
        self.outline_sources.retain(|_, e| recent(e.2));
        // A kept path stays while its object is in `geom`, which keeps the objects still drawn.
        let geom = &self.geom;
        self.kept.retain(|_, e| recent(e.stamp) || geom.get(&(Arc::as_ptr(&e.node) as usize)).is_some_and(|k| Arc::ptr_eq(&k.node, &e.node)));
    }

    /// Finish measuring an edit whose frame is drawn elsewhere or needs no pixel update.
    /// Age the measurement caches and keep the previous draw's effect rasters available.
    /// Without a [`Self::changed`] since the last frame or the last call, nothing changes:
    /// the paths of the last frame stay for this renderer's next frame.
    pub fn finish_measurement_only(&mut self) {
        if !std::mem::take(&mut self.measuring) {
            return;
        }
        self.stamp += 1;
        self.sweep_node_geometry(self.stamp);
        self.sweep_blends();
        self.let_go_of_measured();
    }

    /// End a frame: drop cache entries not used for a few frames (every render, thumbnails too,
    /// so the nodes they hold go with them).
    fn end_frame(&mut self) {
        self.sweep_frames(self.stamp, self.stamp);
    }

    /// End frames that were drawn as parts of whole renders, such as the tiles of a page, which each
    /// start one: drop the cache entries last used before stamp `oldest`.
    pub(crate) fn end_frames_since(&mut self, oldest: u64) {
        self.sweep_frames(oldest + 3, oldest);
    }

    /// Drop cache entries last used more than three frames before frame `g`, and filtered rasters and
    /// proofed placed art last used before frame `first`.
    fn sweep_frames(&mut self, g: u64, first: u64) {
        let recent = |stamp: u64| g.saturating_sub(stamp) <= 3;
        self.kept_tiles.clear();
        self.stack_tiles.clear();
        self.stack_files = None;
        self.frame_placed_composite_proofs.clear();
        self.placed_proof_art.retain(|_, entry| entry.stamp >= first);
        self.sweep_node_geometry(g);
        if self.strokes.len() > 1024 {
            self.strokes.retain(|_, e| recent(e.stamp));
            let strokes = &self.strokes;
            self.moved_strokes.retain(|_, k| strokes.contains_key(k));
        }
        if self.stroke_slices.len() > 256 {
            self.stroke_slices.retain(|_, e| recent(e.stamp));
            let slices = &self.stroke_slices;
            self.moved_slices.retain(|_, k| slices.contains_key(k));
        }
        self.sweep_shadows(recent);
        self.fx_geom.sweep(g);
        if self.fx_stages.len() > 256 {
            self.fx_stages.retain(|_, e| recent(e.3));
        }
        if self.fx_reach.len() > 256 {
            self.fx_reach.retain(|_, e| recent(e.stamp));
        }
        if self.bilevel.len() > 1024 {
            self.bilevel.retain(|_, e| recent(e.1));
        }
        // Filtered rasters are large: after a frame, only those of that frame stay.
        self.pixel_fx.retain(|_, e| e.stamp >= first);
        self.type_edges.sweep(g);
        self.texts.sweep(g);
        self.text_ids.retain(|_, key| self.texts.contains_key(key));
        self.char_strokes.sweep(g);
        self.effect_strokes.sweep(g);
        self.clips.sweep(g);
        self.snapped_clips.sweep(g);
        self.painted_clips.sweep(g);
        self.letters_grids.sweep_late(g);
        self.clip_paints.sweep(g);
        self.fx_arts.sweep_late(g);
        // Only the 3D art still kept (in `fx_arts`) keeps its bounds.
        self.let_go_of_measured();
        self.placed_arts.sweep(g);
        self.placed_composite_proof.sweep(g);
        self.brushes.sweep(g);
        self.live.sweep(g);
    }

    /// Draw frame `f` (`w`×`h` pixels): the artboards and the page's art, then the background
    /// under them. The art blends only with itself, as it does on the canvas, where the paper is
    /// drawn apart from it: a Screen glow on the bare page stays visible on a white background (#6125).
    fn draw_frame<P: FramePixels>(&mut self, f: &Frame, w: u16, h: u16) -> P {
        #[cfg(test)]
        FRAME_DRAWS.set(FRAME_DRAWS.get().saturating_add(1));
        let (threads, opts) = (self.frame_threads(w, h), f.opts);
        // The rasterizer of a web build has no worker threads, whatever is asked for.
        self.stats.threads = if cfg!(target_arch = "wasm32") { 0 } else { threads };
        let kept = self.contexts.iter().position(|(t, c)| *t == threads && c.width() == w && c.height() == h);
        let mut ctx = match kept.map(|i| self.contexts.remove(i)) {
            Some((_, mut c)) => {
                c.reset();
                c
            }
            None => RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: threads, ..Default::default() }),
        };
        // `reset` keeps the threshold of the previous render: set it every time.
        ctx.set_aliasing_threshold(opts.anti_alias.threshold());
        self.raster = raster_settings(opts);
        if opts.artboards && !opts.outline {
            // Paper: white on screen, no ink on the ink planes; with a proof that preserves the
            // colors' numbers, the device's paper.
            ctx.set_transform(f.view);
            match screen_under_art(f, [255; 4]) {
                [255, 255, 255, _] => ctx.set_paint(peniko::Color::WHITE),
                paper => {
                    let [r, g, b, a] = f.ink.fixed8(paper);
                    ctx.set_paint(peniko::Color::from_rgba8(r, g, b, a));
                }
            }
            for ab in &f.doc.artboards {
                ctx.fill_rect(&ab.rect);
            }
        }
        (self.nested, self.backdrop, self.picture) = (0, None, None);
        self.clip_paths.clear();
        let earlier = self.count_made_art_again();
        if opts.trim && !f.doc.artboards.is_empty() {
            let mut clip = BezPath::new();
            for ab in &f.doc.artboards {
                clip.extend(ab.rect.path_elements(0.1));
            }
            let blends = self.children_blend(f.symbols, &f.doc.layers);
            let trim = Composite { clip: Some((&clip, FillRule::NonZero)), blends, ..Default::default() };
            self.group(&mut ctx, f, trim, &mut |r, c, fr| r.draw_page(c, fr));
        } else {
            self.draw_page(&mut ctx, f);
        }
        self.raise_made_art(earlier);
        let pixels = if f.patch_rejected() {
            self.picture = None;
            None
        } else {
            Some(P::finish(self, &mut ctx))
        };
        self.contexts.push((threads, ctx));
        if self.contexts.len() > 2 {
            self.contexts.remove(0);
        }
        let Some(mut pixels) = pixels else { return P::from_bytes(Vec::new()) };
        if let Some(bg) = opts.background
            && f.editor_marks.is_none()
            && !f.neutral_editor_marks
        {
            over_background(pixels.bytes_mut(), f.ink.fixed8(screen_under_art(f, bg)));
        }
        pixels
    }

    /// The page's art: the layers (or the pattern being edited), inside the page group when the
    /// page has one.
    fn draw_page(&mut self, ctx: &mut RenderContext, f: &Frame) {
        if self.draw_pattern_edit(ctx, f) {
            return;
        }
        let doc = f.doc;
        // While editing an opacity mask its art is seen only through the mask.
        let mask_layer = doc.mask_edit.map(|m| m.layer);
        let layers: Vec<Arc<Node>> = doc.layers.iter().filter(|l| Some(l.id) != mask_layer).cloned().collect();
        // Page Isolated Blending / Page Knockout Group: the page is a group of its own.
        let page_group = !f.opts.outline && (doc.page_isolate || doc.page_knockout);
        let knockout = page_group && doc.page_knockout;
        // Colorized images stacked on one grid are drawn as a stack ([`Self::stack_of`]) on a
        // page drawn whole: not while an opacity mask is edited or in a knockout page.
        let stacked_page = if mask_layer.is_none() && !knockout { std::ptr::from_ref(doc) as usize } else { 0 };
        let mut draw = |r: &mut Self, c: &mut RenderContext, fr: &Frame| {
            r.knockout = knockout;
            let outer = std::mem::replace(&mut r.stacked_page, stacked_page);
            r.draw_children(c, fr, &layers, knockout);
            r.stacked_page = outer;
            r.knockout = false;
        };
        if page_group {
            let blends = self.children_blend(f.symbols, &layers);
            self.group(ctx, f, Composite { isolated: doc.page_isolate, blends, ..Default::default() }, &mut draw);
        } else {
            draw(self, ctx, f);
        }
        self.draw_art_outside_clips(ctx, f);
    }

    /// The caller has charged the next raster effect image of `root` as one of `pixels`
    /// ([`effects::render_allowance`]), so drawing it charges nothing, but for the pixels that the bands
    /// of a Rasterize image take past those ([`Self::take_effect_bands`]).
    pub fn prepay_effect_image(&mut self, root: NodeId, pixels: u64) {
        self.prepaid_effect = Some((root, pixels));
    }

    /// Charge the bands of the Rasterize image of `node`, of `pixels` in all, before they are drawn, as
    /// [`Self::take_effect_image`] charges an image. When the caller has charged that image at the size
    /// of its frame, the pixels past that size are charged here.
    pub(crate) fn take_effect_bands(&mut self, node: NodeId, pixels: u64) -> bool {
        let past = self.prepaid_effect.filter(|(root, _)| *root == node).map_or(0, |(_, charged)| pixels.saturating_sub(charged));
        self.take_effect_image(Some(node), pixels) && effects::render_allowance::take_pixels(past)
    }

    /// Charge the image of a raster effect of `node`, of `pixels`, before it is made. False when the
    /// render allowance refuses it.
    pub(crate) fn take_effect_image(&mut self, node: Option<NodeId>, pixels: u64) -> bool {
        if node.is_some() && self.prepaid_effect.map(|(root, _)| root) == node {
            self.prepaid_effect = None;
            return !effects::render_allowance::refused();
        }
        effects::render_allowance::take_image(pixels)
    }

    /// How many times wider and taller a supersampled `w`×`h` frame of `doc` through `view` is
    /// drawn; `None` when not even twice fits. Shown inks come from one mix per pixel: a frame drawn
    /// by ink planes is drawn fine enough to resolve its images first (#10546). Every output of such
    /// a frame uses the same factor, so a layer's colors, alpha and inks drawn separately (a CMYK
    /// PSD layer) sample the same art; so does a frame that asks for it (`fine_images`). The images
    /// are looked at only when the factor can rise past the usual one.
    pub(crate) fn supersample_for(doc: &Document, view: Affine, w: u32, h: u32, opts: &RenderOptions) -> Option<u32> {
        if let Some(k) = opts.supersample_by.filter(|k| *k >= 2 && supersample_fits(w, h, *k)) {
            return Some(k);
        }
        let base = supersample_factor(w, h)?;
        if !(Self::blends_in_cmyk(doc, opts) || opts.fine_images) || base >= MAX_INK_SUPERSAMPLE || !supersample_fits(w, h, base + 1) {
            return Some(base);
        }
        ink_supersample_factor(w, h, FineImages::finest(doc, view, w, h, !opts.skip_templates))
    }

    /// [`Self::supersample_for`] for `region` of `doc` drawn at `scale` pixels per point.
    pub(crate) fn region_supersample(doc: &Document, region: Rect, scale: f64, opts: &RenderOptions) -> Option<u32> {
        let (w, h) = region_pixels(region, scale);
        let view = Affine::scale(scale) * Affine::translate((-region.x0, -region.y0));
        let adjusted = proof::document_separations(doc, opts);
        let opts = adjusted.as_ref().unwrap_or(opts);
        Self::supersample_for(doc, view, w.clamp(1, MAX_CONTEXT_SIDE), h.clamp(1, MAX_CONTEXT_SIDE), opts)
    }

    /// Render one artboard (or any document rect) at `scale` pixels per point, transparent or on white,
    /// as exported: template layers and guides are left out.
    pub fn render_region(&mut self, doc: &Document, region: Rect, scale: f64, white: bool) -> Rendered {
        self.region(doc, region, scale, &region_options(white), FrameOutput::Display)
    }

    /// [`Self::render_region`] with the pixels in words of four bytes, as [`Self::render_words`]
    /// returns them.
    pub fn render_region_words(&mut self, doc: &Document, region: Rect, scale: f64, white: bool) -> Rendered<Vec<u32>> {
        self.region(doc, region, scale, &region_options(white), FrameOutput::Display)
    }

    /// Render a document rect at `scale` pixels per point with `opts`.
    pub fn render_region_with(&mut self, doc: &Document, region: Rect, scale: f64, opts: &RenderOptions) -> Rendered {
        self.region(doc, region, scale, opts, FrameOutput::Display)
    }

    /// Render a document rect at `scale` pixels per point with `opts`, and the coverage of its art,
    /// which `coverage_doc` holds: drawn on transparency, with [`RenderOptions::coverage_opacity`]
    /// when `coverage_opacity` is set. The coverage is drawn first. A transparent Bitmap can take
    /// more of the Rasterize band allowance in it than in the art's own draw, so when an image falls
    /// back there, the art is drawn with [`RenderOptions::coverage_bands`] and spends as much on the
    /// Bitmap.
    pub fn render_region_and_coverage(
        &mut self,
        doc: &Document,
        coverage_doc: &Document,
        region: Rect,
        scale: f64,
        opts: &RenderOptions,
        coverage_opacity: bool,
    ) -> RegionCoverage {
        let (coverage, coverage_bands) = self.render_region_coverage(coverage_doc, region, scale, opts, coverage_opacity);
        let art = self.render_region_with(doc, region, scale, &RenderOptions { coverage_bands, ..opts.clone() });
        RegionCoverage { art, coverage, coverage_bands }
    }

    /// The coverage that [`Self::render_region_and_coverage`] draws first, and the
    /// [`RenderOptions::coverage_bands`] to draw the art with after it, for callers that choose how to
    /// draw the art by its coverage.
    pub fn render_region_coverage(
        &mut self,
        coverage_doc: &Document,
        region: Rect,
        scale: f64,
        opts: &RenderOptions,
        coverage_opacity: bool,
    ) -> (Rendered, bool) {
        let coverage_opts = RenderOptions { background: None, coverage_opacity, ..opts.clone() };
        let fallbacks = fx::rasterize_band_fallbacks();
        let coverage = self.render_region_with(coverage_doc, region, scale, &coverage_opts);
        let coverage_bands = coverage_opacity && fx::rasterize_band_fallbacks() != fallbacks;
        (coverage, coverage_bands)
    }

    /// [`Self::render_region_with`] with the pixels in words of four bytes, as
    /// [`Self::render_words`] returns them.
    pub fn render_region_with_words(&mut self, doc: &Document, region: Rect, scale: f64, opts: &RenderOptions) -> Rendered<Vec<u32>> {
        self.region(doc, region, scale, opts, FrameOutput::Display)
    }

    fn region<P: FramePixels>(&mut self, doc: &Document, region: Rect, scale: f64, opts: &RenderOptions, output: FrameOutput<'_>) -> Rendered<P> {
        let (width, height) = region_pixels(region, scale);
        self.region_part(doc, region, scale, opts, output, PixelRect { x: 0, y: 0, width, height })
    }

    /// The pixels `part` of what [`Self::render_region_with`] draws of `region`, for a picture too
    /// large to draw in one piece. The parts of one picture share its pixel grid, and are at most
    /// `side` pixels a side.
    pub(crate) fn render_region_part(
        &mut self,
        doc: &Document,
        region: Rect,
        scale: f64,
        opts: &RenderOptions,
        part: PixelRect,
        side: u32,
    ) -> Rendered {
        self.tile_side = Some(side);
        let drawn = self.region_part(doc, region, scale, opts, FrameOutput::Display, part);
        self.tile_side = None;
        drawn
    }

    fn region_part<P: FramePixels>(
        &mut self,
        doc: &Document,
        region: Rect,
        scale: f64,
        opts: &RenderOptions,
        output: FrameOutput<'_>,
        part: PixelRect,
    ) -> Rendered<P> {
        let view = Affine::scale(scale) * Affine::translate((-region.x0, -region.y0));
        let view = Affine::translate((-f64::from(part.x), -f64::from(part.y))) * view;
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
        let _frame = vectorcraft_text::KeptLayoutsFrame::begin();
        let pixels = Rect::new(0.0, 0.0, f64::from(part.width), f64::from(part.height));
        crate::placed_document::refusal::with_region_view(view, pixels, || {
            self.render_as(doc, part.width, part.height, view, opts, output, true, 1, None)
        })
    }

    /// `region` of `doc` as ink amounts in the working CMYK space, 4 bytes a pixel (0 = no ink):
    /// drawn as the two ink planes of [`ink`], so CMYK colours keep their own inks (black type
    /// stays black ink alone) and RGB ones are separated with the colour settings. Where nothing
    /// is drawn (no background) there is no ink. CMYK exports draw this.
    pub fn render_region_inks(&mut self, doc: &Document, region: Rect, scale: f64, opts: &RenderOptions) -> Vec<u8> {
        self.region(doc, region, scale, opts, FrameOutput::Inks).pixels
    }

    /// Render display pixels, ink amounts, and optional black coverage together, reusing each
    /// plane draw. Non-CMYK and display-only views return no ink or coverage buffers.
    pub fn render_region_sample(&mut self, doc: &Document, region: Rect, scale: f64, opts: &RenderOptions) -> RegionSample {
        let extra = std::cell::RefCell::new(RegionPlanes::default());
        let display = self.region(doc, region, scale, opts, FrameOutput::Sample(&extra));
        let RegionPlanes { inks, coverage } = extra.into_inner();
        RegionSample { display, inks, black_coverage: coverage }
    }

    /// Render the premultiplied black coverage used to show rich black in a CMYK region.
    /// The buffer has one byte per pixel in row order. Each byte is zero if the frame skips the pass.
    pub fn render_region_black_coverage(&mut self, doc: &Document, region: Rect, scale: f64, opts: &RenderOptions) -> Vec<u8> {
        let rendered: Rendered = self.region(doc, region, scale, opts, FrameOutput::BlackCoverage);
        rendered.pixels.into_iter().step_by(4).collect()
    }

    /// Render a single node (thumbnails, previews) fitted into `size`×`size` pixels.
    pub fn render_thumbnail(&mut self, doc: &Document, id: NodeId, size: u32) -> Option<Rendered> {
        self.render_node_thumbnail(doc, doc.node(id)?, size, None)
    }

    /// Render node `n` of `doc` (its resources) into `w`×`h` transparent pixels through `view`.
    pub fn render_node(&mut self, doc: &Document, n: &Arc<Node>, w: u16, h: u16, view: Affine) -> Option<Rendered> {
        self.render_node_with(doc, n, w, h, view, &RenderOptions::default())
    }

    /// [`Self::render_node`] with `opts` (e.g. [`RenderOptions::mark_undecoded_images`]).
    pub fn render_node_with(&mut self, doc: &Document, n: &Arc<Node>, w: u16, h: u16, view: Affine, opts: &RenderOptions) -> Option<Rendered> {
        self.node(doc, n, (w, h), view, opts, false)
    }

    /// [`Self::render_node`] with the pixels in words of four bytes, as [`Self::render_words`]
    /// returns them.
    pub fn render_node_words(&mut self, doc: &Document, n: &Arc<Node>, w: u16, h: u16, view: Affine) -> Option<Rendered<Vec<u32>>> {
        self.render_node_words_with(doc, n, w, h, view, &RenderOptions::default())
    }

    /// [`Self::render_node_words`] with `opts`, such as [`RenderOptions::for_preview`].
    pub fn render_node_words_with(
        &mut self,
        doc: &Document,
        n: &Arc<Node>,
        w: u16,
        h: u16,
        view: Affine,
        opts: &RenderOptions,
    ) -> Option<Rendered<Vec<u32>>> {
        self.node(doc, n, (w, h), view, opts, false)
    }

    /// A placed bitmap uses display ink while effects retain the source document's color mode.
    pub(crate) fn render_placed_node(
        &mut self,
        doc: &Document,
        n: &Arc<Node>,
        w: u16,
        h: u16,
        view: Affine,
        opts: &RenderOptions,
    ) -> Option<Rendered> {
        self.node(doc, n, (w, h), view, opts, true)
    }

    fn node<P: FramePixels>(
        &mut self,
        doc: &Document,
        n: &Arc<Node>,
        (w, h): (u16, u16),
        view: Affine,
        opts: &RenderOptions,
        display: bool,
    ) -> Option<Rendered<P>> {
        let drawn = open_fills_hidden(doc);
        let doc = drawn.as_deref().unwrap_or(doc);
        let n = &doc.held_with_open_fills_hidden(n);
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
        self.check_plugins(doc);
        self.check_symbols(doc);
        let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, w as f64, h as f64));
        let pixels = self.node_pixels(doc, n, (w, h), view, visible, opts, false, 1, None, display);
        Some(Rendered { width: w as u32, height: h as u32, pixels })
    }

    /// Node `n` drawn into `w`×`h` transparent pixels through `view`, culled to `visible` (document
    /// space); `forced` draws it whatever its visibility and bounds. With [`RenderOptions::supersample`]
    /// and Art Optimized edges the art is drawn with hard edges at several times the size and
    /// averaged down, and [`RenderOptions::precise`] picks the quality render mode, as in a page
    /// render ([`Self::render_as`], [`Self::draw_frame`]). A document that the page draws through
    /// ink planes ([`Self::blends_in_cmyk`]) draws its nodes through them too, so opaque art shows
    /// the page's colors. The solid straight-alpha `background`, when given, goes under the art on
    /// each ink plane before their inks are shown, as the page's background does
    /// ([`Self::draw_frame`]), so translucent art over it shows the page's colors on that
    /// background; without one, translucent art is shown on no paper. `cell` is as in
    /// [`Self::render_as`]. `display` forces display ink for placed bitmaps without changing the
    /// document mode seen by their effects.
    #[allow(clippy::too_many_arguments)]
    fn node_pixels<P: FramePixels>(
        &mut self,
        doc: &Document,
        n: &Arc<Node>,
        (w, h): (u16, u16),
        view: Affine,
        visible: Rect,
        opts: &RenderOptions,
        forced: bool,
        cell: u32,
        background: Option<[u8; 4]>,
        display: bool,
    ) -> P {
        let inks = !display && Self::blends_in_cmyk(doc, opts);
        if opts.supersample
            && opts.anti_alias == AntiAlias::Art
            && let Some(k) = supersample_factor(u32::from(w), u32::from(h))
        {
            let hard = RenderOptions { anti_alias: AntiAlias::None, supersample: false, ..opts.clone() };
            // `supersample_factor` keeps each side within MAX_CONTEXT_SIDE, so it fits in a u16.
            let (bw, bh) = (u32::from(w) * k, u32::from(h) * k);
            let hairline = std::mem::replace(&mut self.hairline, f64::from(k));
            // Ink planes take the background before their inks are shown; screen colors take it
            // after the averaging.
            let under = if inks { background } else { None };
            let big: Vec<u8> =
                self.node_pixels(doc, n, (bw as u16, bh as u16), Affine::scale(f64::from(k)) * view, visible, &hard, forced, k, under, display);
            self.hairline = hairline;
            let mut pixels = P::blank(usize::from(w) * usize::from(h));
            downsample(&big, bw as usize, k as usize, pixels.bytes_mut());
            if !inks && let Some(bg) = background {
                over_background(pixels.bytes_mut(), bg);
            }
            #[cfg(test)]
            group::FINISHED.with(|p| p.set(pixels.bytes_mut().as_ptr() as usize));
            return pixels;
        }
        // All ink and coverage passes share one frame lifetime in `node_pass`.
        crate::contour::begin_frame();
        let mut pixels: P = self.node_pass(doc, n, (w, h), view, visible, opts, forced, cell, if inks { background } else { None }, display);
        if inks {
            return pixels;
        }
        if let Some(bg) = background {
            over_background(pixels.bytes_mut(), bg);
        }
        pixels
    }

    /// Draw the node in one frame, resetting drawing state for each ink or coverage pass.
    /// The optional background goes beneath each ink plane before composition.
    #[allow(clippy::too_many_arguments)]
    fn node_pass<P: FramePixels>(
        &mut self,
        doc: &Document,
        n: &Arc<Node>,
        (w, h): (u16, u16),
        view: Affine,
        visible: Rect,
        opts: &RenderOptions,
        forced: bool,
        cell: u32,
        background: Option<[u8; 4]>,
        display: bool,
    ) -> P {
        let px = 1.0 / view.determinant().abs().sqrt().max(1e-12);
        self.stats.threads = 0;
        let mut ctx = single_threaded_context(w, h);
        ctx.set_aliasing_threshold(opts.anti_alias.threshold());
        let symbols = doc.symbol_boxes().quick().with_darkened_files(proof::overprints(opts)).with_brush_check(vectorcraft_brush::is_brush);
        let output = Affine::scale(1.0 / f64::from(cell.max(1))) * view;
        let hidden_inputs = Frame::hidden_inputs(opts);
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
            brush_plate: doc.brush_plate.as_ref().filter(|plate| !plate.is_postscript()),
            blended_editor_marks: None,
            editor_probe: None,
            blending_editor_marks: false,
            doc,
            symbols: &symbols,
            view,
            visible,
            px,
            coarser: 1.0,
            opts,
            hidden_inputs,
            ink: Ink::Display,
            output,
            plates: None,
        };
        let raster = std::mem::replace(&mut self.raster, raster_settings(opts));
        self.draft_three_d(opts.three_d_draft);
        let _crossed = self.cross_placed(&frame);
        let _placements = crate::placed_document::ExpansionFrame::begin();
        let _tiles = crate::pattern::TileFrame::begin();
        self.begin_frame();
        (self.knockout, self.nested, self.backdrop, self.picture) = (false, 0, None, None);
        self.clip_paths.clear();
        let budgets = (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget, self.stack_work);
        let band_work = (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels.clone());
        let initial_placements = self.placed_expanded.snapshot();
        let mut draw = |r: &mut Self, ink| {
            ctx.reset();
            ctx.set_aliasing_threshold(opts.anti_alias.threshold());
            (r.knockout, r.nested, r.backdrop, r.picture) = (false, 0, None, None);
            r.clip_paths.clear();
            let earlier = r.count_made_art_again();
            let frame = Frame { ink, ..frame };
            if forced {
                r.draw_forced_arc(&mut ctx, &frame, n);
            } else {
                r.draw_arc(&mut ctx, &frame, n);
            }
            r.raise_made_art(earlier);
            Vec::<u8>::finish(r, &mut ctx)
        };
        let pixels = if !display && Self::blends_in_cmyk(doc, opts) {
            let banded = crate::fx::draws_in_bands(opts);
            let mut cmy = draw(self, Ink::Cmy);
            (self.symbol_nodes, self.twice_drawn, self.offscreen_live, self.offscreen_budget) = (budgets.0, budgets.1, budgets.2, budgets.3);
            (self.band_extra_symbol_nodes, self.band_extra_stack_work, self.repeat_symbol_nodes, self.band_pixels) = band_work.clone();
            let cmy_placements = self.placed_expanded.snapshot();
            self.placed_expanded.replay_from(&initial_placements);
            let mut k = self.with_ink_stack_allowance(banded, budgets.4, |r| draw(r, Ink::K));
            self.placed_expanded.finish_repeat(&cmy_placements);
            if let Some(bg) = background {
                over_background(&mut cmy, Ink::Cmy.fixed8(bg));
                over_background(&mut k, Ink::K.fixed8(bg));
            }
            let covers = ink::needs_black_coverage(opts) && ink::holds_pure_black(&cmy, &k);
            let rich = if covers { self.black_coverage(budgets, band_work, &initial_placements, banded, &mut draw) } else { Vec::new() };
            let shown = RenderOptions { background, ..opts.clone() };
            ink::compose_as(&cmy, &k, &rich, &shown, 0).0
        } else {
            let frame = Frame { ink: if opts.rich_black { Ink::RichBlack } else { Ink::Display }, ..frame };
            if forced {
                self.draw_forced_arc(&mut ctx, &frame, n);
            } else {
                self.draw_arc(&mut ctx, &frame, n);
            }
            P::finish(self, &mut ctx)
        };
        self.end_frame();
        self.raster = raster;
        pixels
    }

    /// Render any node (also one outside the tree, e.g. opacity-mask art) fitted into
    /// `size`×`size` pixels, optionally over a solid straight-alpha background. A symbol instance
    /// is fitted by its symbol's art in `doc`.
    pub fn render_node_thumbnail(&mut self, doc: &Document, n: &Node, size: u32, background: Option<[u8; 4]>) -> Option<Rendered> {
        self.render_node_thumbnail_with(doc, n, size, background, &RenderOptions::default())
    }

    /// [`Self::render_thumbnail`] with `opts` (e.g. [`RenderOptions::image_mips`]).
    pub fn render_thumbnail_with(&mut self, doc: &Document, id: NodeId, size: u32, opts: &RenderOptions) -> Option<Rendered> {
        self.render_node_thumbnail_with(doc, doc.node(id)?, size, None, opts)
    }

    /// [`Self::render_node_thumbnail`] with `opts` (e.g. [`RenderOptions::image_mips`]).
    pub fn render_node_thumbnail_with(
        &mut self,
        doc: &Document,
        n: &Node,
        size: u32,
        background: Option<[u8; 4]>,
        opts: &RenderOptions,
    ) -> Option<Rendered> {
        self.node_thumbnail(doc, n, size, background, opts)
    }

    /// [`Self::render_node_thumbnail`] with the pixels in words of four bytes, as
    /// [`Self::render_words`] returns them.
    pub fn render_node_thumbnail_words(&mut self, doc: &Document, n: &Node, size: u32, background: Option<[u8; 4]>) -> Option<Rendered<Vec<u32>>> {
        self.node_thumbnail(doc, n, size, background, &RenderOptions::default())
    }

    /// [`Self::render_thumbnail`] with the pixels in words of four bytes, as
    /// [`Self::render_words`] returns them.
    pub fn render_thumbnail_words(&mut self, doc: &Document, id: NodeId, size: u32) -> Option<Rendered<Vec<u32>>> {
        self.node_thumbnail(doc, doc.node(id)?, size, None, &RenderOptions::default())
    }

    /// [`Self::render_node_thumbnail_with`] with the pixels in words of four bytes, as
    /// [`Self::render_words`] returns them.
    pub fn render_node_thumbnail_words_with(
        &mut self,
        doc: &Document,
        n: &Node,
        size: u32,
        background: Option<[u8; 4]>,
        opts: &RenderOptions,
    ) -> Option<Rendered<Vec<u32>>> {
        self.node_thumbnail(doc, n, size, background, opts)
    }

    fn node_thumbnail<P: FramePixels>(
        &mut self,
        doc: &Document,
        n: &Node,
        size: u32,
        background: Option<[u8; 4]>,
        opts: &RenderOptions,
    ) -> Option<Rendered<P>> {
        let drawn = open_fills_hidden(doc);
        let doc = drawn.as_deref().unwrap_or(doc);
        let n: &Node = &doc.with_open_fills_hidden_in(n);
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
        self.check_plugins(doc);
        self.check_symbols(doc);
        // Measured in the mode it is drawn in ([`Self::layer_mode`]): in Outline view, without effects.
        let b = {
            let mode = crate::placed_document::LayerMode {
                options: opts.dim_templates && !opts.skip_templates,
                outline: opts.outline,
                images: self.host_outline_images.unwrap_or(doc.setup.outline_images),
            };
            let _mode = mode.enter();
            let symbols = doc.symbol_boxes();
            // Fitted to its brush art, and not to the room culling leaves for it. Outline view draws none.
            if opts.outline { brush_fx::cull_bounds(&symbols, n)? } else { crate::painted_extent_with(&symbols, n)? }
        };
        let w = size.clamp(1, MAX_CONTEXT_SIDE) as u16;
        // A 1-pixel margin on each side, unless the thumbnail is too small to keep one.
        let s = (w as f64 - 2.0).max(1.0) / b.width().max(b.height()).max(1e-6);
        let view = Affine::translate((w as f64 / 2.0, w as f64 / 2.0)) * Affine::scale(s) * Affine::translate(-b.center().to_vec2());
        let pixels: P = self.node_pixels(doc, &Arc::new(n.clone()), (w, w), view, b.inflate(1.0, 1.0), opts, true, 1, background, false);
        Some(Rendered { width: w as u32, height: w as u32, pixels })
    }
}

/// The finest image art in a space: the width of its narrowest image pixel, and the box its
/// images reach (within the clipping paths around them).
#[derive(Clone, Copy, Debug)]
struct Fine {
    px: f64,
    reach: Rect,
}

impl Fine {
    fn add(found: &mut Option<Fine>, more: Fine) {
        *found = Some(match *found {
            Some(f) => Fine { px: f.px.min(more.px), reach: f.reach.union(more.reach) },
            None => more,
        });
    }
}

/// The most objects [`FineImages::finest`] looks at before it gives up and leaves the frame at
/// the usual supersampling.
const FINE_IMAGE_VISITS: u64 = 1 << 22;

#[cfg(test)]
thread_local! {
    /// How many objects [`FineImages`] looked at on this thread.
    pub(crate) static FINE_IMAGE_VISITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The factors supersampled frames were drawn at on this thread, in order.
    pub(crate) static SUPERSAMPLED_BY: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Finds the narrowest image pixel a frame draws ([`ink_supersample_factor`]). A symbol is
/// measured once in its own space and placed by each instance, unless its art shows a symbol with
/// 9-slice guides: those are cut by the transform they end up placed with, so their art is
/// measured through the cells of each instance, as drawing places it.
pub(crate) struct FineImages<'a> {
    boxes: SymbolBoxes<'a>,
    templates: bool,
    /// Document Raster Effects Settings › Resolution, in ppi.
    raster_ppi: f64,
    /// How many symbol instances the walk is inside.
    in_symbols: u32,
    /// Each symbol's images in symbol space, by name. `None` while it's measured (a symbol inside
    /// itself, which drawing leaves out) or when it shows no image.
    symbols: HashMap<&'a str, Option<Fine>>,
    /// Whether each symbol's art shows a symbol with 9-slice guides, by name.
    sliced: HashMap<&'a str, bool>,
    visits: u64,
    stopped: bool,
}

impl<'a> FineImages<'a> {
    /// The width, in pixels of a `w`×`h` render through `view`, of the narrowest image pixel of a
    /// visible image that draws into it; `None` when none does, or when looking took too long or
    /// was cancelled. Template layers count only when `templates` draws them.
    pub(crate) fn finest(doc: &'a Document, view: Affine, w: u32, h: u32, templates: bool) -> Option<f64> {
        let mut walk = FineImages {
            boxes: doc.symbol_boxes().quick(),
            templates,
            raster_ppi: doc.raster_ppi(),
            in_symbols: 0,
            symbols: HashMap::default(),
            sliced: HashMap::default(),
            visits: 0,
            stopped: false,
        };
        let output = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        let mut found = None;
        for layer in &doc.layers {
            walk.visit(layer, view, Affine::IDENTITY, output, 0, &mut found);
        }
        if walk.stopped {
            return None;
        }
        found.map(|f| f.px).filter(|px| px.is_finite() && *px > 0.0)
    }

    /// Charges one object; false once the walk is past its budget or cancelled.
    fn charge(&mut self) -> bool {
        #[cfg(test)]
        FINE_IMAGE_VISITED.with(|v| v.set(v.get() + 1));
        self.visits += 1;
        if self.visits > FINE_IMAGE_VISITS || (self.visits.is_multiple_of(1024) && vectorcraft_doc::cancel::is_cancelled()) {
            self.stopped = true;
        }
        !self.stopped
    }

    /// Adds the images of `n` to `found`. `place` takes `n`'s art to the document, as instances
    /// around it place it, and `view` takes the document to the space of `found`, where `clip`
    /// bounds what shows. `depth` counts the objects and symbols around `n`, as drawing does.
    fn visit(&mut self, n: &'a Node, view: Affine, place: Affine, clip: Rect, depth: usize, found: &mut Option<Fine>) {
        if !self.charge() || depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH || !n.visible || (!self.templates && n.is_template()) {
            return;
        }
        let to = view * place;
        // A live Rasterize draws the art on its own grid, in document units: that image is what
        // shows, whatever images the art holds, as when the effect is expanded. Only outside
        // symbols (their instances would scale the art but not the grid), and only where it is the
        // object's only effect and its image fits the effect's limits ([`Self::rasterized`]; past
        // them the art may be drawn at the frame's resolution); elsewhere the art's images count,
        // which can only make the frame finer than needed.
        if self.in_symbols == 0
            && let Some((cell, b)) = self.rasterized(n)
        {
            Self::add(to, b, cell, clip, found);
            return;
        }
        match &n.kind {
            NodeKind::Image(im) => Self::add(to * im.xf, Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)), 1.0, clip, found),
            NodeKind::SymbolInstance { symbol, xf } => {
                self.in_symbols += 1;
                self.instance(symbol, view, place * *xf, clip, depth + 1, found);
                self.in_symbols -= 1;
            }
            _ => {}
        }
        let Some(children) = n.children() else { return };
        let clip_index = n.clipping_path_index();
        let clip = match clip_index.and_then(|i| children.get(i)) {
            // Only what lies inside the clipping path shows. Effects can move or grow the region
            // it clips to: then everything inside counts.
            Some(path) => match path.geometric_bounds_with(&self.boxes).filter(|_| !reshapes(path)) {
                Some(b) if !rects_overlap(to.transform_rect_bbox(b), clip) => return,
                Some(b) => to.transform_rect_bbox(b).intersect(clip),
                None => clip,
            },
            None => clip,
        };
        for (_, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip_index) {
            self.visit(c, view, place, clip, depth + 1, found);
        }
    }

    /// Adds the images of an instance of symbol `name` that `xf` places in the document.
    fn instance(&mut self, name: &'a str, view: Affine, xf: Affine, clip: Rect, depth: usize, found: &mut Option<Fine>) {
        let Some(sym) = self.boxes.symbol(name) else { return };
        // The boxes keep the art's box, so an instance measures nothing again.
        if let Some(map) = self.boxes.slice_map(name, xf) {
            // Each cell places its part of the art at its own scale.
            if let Some(b) = self.boxes.art_bounds(name)
                && !rects_overlap(view.transform_rect_bbox(map.placement_bounds(b)), clip)
            {
                return;
            }
            self.visit_sliced(&sym.art, &map, view, clip, None, depth, found);
        } else if self.shows_sliced(name, &sym.art) {
            // The 9-slice symbols in the art are cut by where this instance places them.
            self.visit(&sym.art, view, xf, clip, depth, found);
        } else if let Some(art) = self.symbol(name, &sym.art, depth) {
            Self::add(view * xf, art.reach, art.px, clip, found);
        }
    }

    /// [`Self::visit`] for the art of a symbol with 9-slice guides placed by `map`, as
    /// `NineSliceMap::place` places it: an object whose box lies in one cell moves whole with that
    /// cell, a group or layer across the guides places each member the same way, a symbol instance
    /// across them moves whole with the cell its center is in, and anything else across them (an
    /// image, a live object) is cut into a copy per cell it reaches. `art_clip` bounds, in
    /// symbol space, what the clipping paths around `n` in the art let show (`None`: no clipping
    /// path).
    #[allow(clippy::too_many_arguments)]
    fn visit_sliced(
        &mut self,
        n: &'a Node,
        map: &vectorcraft_doc::NineSliceMap,
        view: Affine,
        clip: Rect,
        art_clip: Option<Rect>,
        depth: usize,
        found: &mut Option<Fine>,
    ) {
        if !self.charge() || depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH || !n.visible {
            return;
        }
        // The clipping paths around `n` are placed piece by piece, so what they let show in the
        // output is bounded by their box's corners through the map (it keeps each axis in order).
        let shown = match art_clip {
            Some(c) => {
                let corners = [(c.x0, c.y0), (c.x1, c.y0), (c.x0, c.y1), (c.x1, c.y1)].map(|p| view * map.map_point(p.into()));
                let b = corners.iter().fold(Rect::from_points(corners[0], corners[0]), |b, p| b.union_pt(*p));
                if !rects_overlap(b, clip) {
                    return;
                }
                b.intersect(clip)
            }
            None => clip,
        };
        let Some(b) = n.geometric_bounds_with(&self.boxes) else {
            return self.visit(n, view, map.cell_at(craft_geom::Point::ZERO), shown, depth, found);
        };
        let cells = map.cells_reached(b);
        if let [one] = cells[..] {
            return self.visit(n, view, one, shown, depth, found);
        }
        match &n.kind {
            NodeKind::Image(im) => {
                let pixels = Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height));
                let reach = im.xf.transform_rect_bbox(pixels);
                let reach = match art_clip {
                    Some(c) if !rects_overlap(reach, c) => return,
                    Some(c) => reach.intersect(c),
                    None => reach,
                };
                for cell in cells {
                    Self::add_width(width(view * cell * im.xf), (view * cell).transform_rect_bbox(reach), clip, found);
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let clip_index = n.clipping_path_index();
                let art_clip = match clip_index.and_then(|i| children.get(i)) {
                    // As in `visit`: only what lies inside the clipping path shows.
                    Some(path) => match path.geometric_bounds_with(&self.boxes).filter(|_| !reshapes(path)) {
                        Some(p) => match art_clip {
                            Some(c) if !rects_overlap(p, c) => return,
                            Some(c) => Some(p.intersect(c)),
                            None => Some(p),
                        },
                        None => art_clip,
                    },
                    None => art_clip,
                };
                for (_, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip_index) {
                    self.visit_sliced(c, map, view, clip, art_clip, depth + 1, found);
                }
            }
            // An instance across the guides moves whole with the cell its center is in.
            NodeKind::SymbolInstance { .. } => self.visit(n, view, map.cell_at(b.center()), shown, depth, found),
            // Anything else across them draws a copy in each cell it reaches, at that cell's
            // scale. A live object that draws symbol art moves whole with its center cell instead;
            // measuring it in every cell can only make the frame finer than it needs.
            _ => {
                for cell in cells {
                    self.visit(n, view, cell, shown, depth, found);
                }
            }
        }
    }

    /// Whether the art of symbol `name` shows a symbol with 9-slice guides, found once a symbol.
    fn shows_sliced(&mut self, name: &'a str, art: &Node) -> bool {
        let boxes = &self.boxes;
        *self.sliced.entry(name).or_insert_with(|| boxes.draws_sliced_symbols(art))
    }

    /// The images of symbol `name` (whose art shows no 9-slice symbol) in symbol space, measured
    /// the first time it is asked for.
    fn symbol(&mut self, name: &'a str, art: &'a Node, depth: usize) -> Option<Fine> {
        if let Some(kept) = self.symbols.get(name) {
            return *kept;
        }
        self.symbols.insert(name, None);
        let mut found = None;
        let everywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
        self.visit(art, Affine::IDENTITY, Affine::IDENTITY, everywhere, depth, &mut found);
        self.symbols.insert(name, found);
        found
    }

    /// The pixel width, in document units, and the bounds of the image a live Rasterize effect on
    /// `n` draws, when it is `n`'s only effect (so nothing spreads, moves or copies the art around
    /// it) and its image, over the art's visual bounds and the room around them, fits well within
    /// the effect's limits.
    fn rasterized(&self, n: &Node) -> Option<(f64, Rect)> {
        let [effect] = n.appearance.effects.iter().filter(|e| e.visible).collect::<Vec<_>>()[..] else { return None };
        if effect.id != crate::effects::RASTERIZE {
            return None;
        }
        let [crate::effects::RasterFx::Rasterize(r)] = crate::effects::raster_effects(&n.appearance.effects)[..] else { return None };
        let line = 72.0 / self.raster_ppi;
        let cell = r.cell(line);
        let image = r.image(n.visual_bounds_with(&self.boxes)?, line);
        let (cols, rows) = (image.width() / cell, image.height() / cell);
        // Some slack: the renderer measures the art as drawn.
        let side = f64::from(crate::MAX_RASTER_SIDE) * 0.9;
        (cols <= side && rows <= side && cols * rows <= crate::fx::PIXEL_BUDGET * 0.8).then_some((cell, image))
    }

    /// Adds art whose narrowest pixel is `px` wide and whose images reach `reach`, both before
    /// `to`, to `found` where it shows within `clip`. Through `to` the pixel is at least `px` times
    /// `to`'s smaller singular value wide: the narrowest it can come out.
    fn add(to: Affine, reach: Rect, px: f64, clip: Rect, found: &mut Option<Fine>) {
        Self::add_width(width(to) * px, to.transform_rect_bbox(reach), clip, found);
    }

    /// Adds art whose narrowest pixel is `px` wide and that reaches `bounds` to `found` where it
    /// shows within `clip`.
    fn add_width(px: f64, bounds: Rect, clip: Rect, found: &mut Option<Fine>) {
        // Flat art (no area) draws no pixels and says nothing of their size.
        if rects_overlap(bounds, clip) && px.is_finite() && px > 0.0 {
            Fine::add(found, Fine { px, reach: bounds.intersect(clip) });
        }
    }
}

/// The smaller singular value of `to`'s linear part: how wide `to` makes a unit across its
/// narrowest direction.
fn width(to: Affine) -> f64 {
    let [a, b, c, d, _, _] = to.as_coeffs();
    let sum = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    let widest = ((sum + (sum * sum - 4.0 * det * det).max(0.0).sqrt()) / 2.0).sqrt();
    det.abs() / widest
}

/// Whether live effects on clipping path `path`, or on what it clips by, may reshape the region it
/// clips to ([`effects::clip_outline`]).
fn reshapes(path: &Node) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    path.try_walk(&mut |n| if n.appearance.effects.is_empty() && !effects::has_item_geometry(n) { Continue(()) } else { Break(()) }).is_break()
}

/// The options of [`Renderer::render_region`]: as exported, transparent or on white.
pub(crate) fn region_options(white: bool) -> RenderOptions {
    RenderOptions { background: white.then_some([255, 255, 255, 255]), skip_templates: true, ..Default::default() }
}

/// The rasterizer settings for `opts`: the quality render mode when [`RenderOptions::precise`] is set.
fn raster_settings(opts: &RenderOptions) -> vello_cpu::RasterizerSettings {
    let render_mode = if opts.precise { vello_cpu::RenderMode::OptimizeQuality } else { vello_cpu::RenderMode::OptimizeSpeed };
    vello_cpu::RasterizerSettings { render_mode, ..Default::default() }
}

/// Solid color `rgba` (straight alpha) under the art of frame `f`: on screen as
/// [`proof::under_art`] gives it; the ink planes paint it as it is, and [`ink::compose`] shows it
/// through the proof.
fn screen_under_art(f: &Frame, rgba: [u8; 4]) -> [u8; 4] {
    if matches!(f.ink.base(), Ink::Cmy | Ink::K) { rgba } else { proof::under_art(f.opts, rgba) }
}

/// The buffer a frame's premultiplied RGBA pixels are returned in ([`Rendered::pixels`]).
pub(crate) trait FramePixels: Sized {
    /// The pixels `ctx` holds, rendered by [`Renderer::finish`]'s rules.
    fn finish(r: &mut Renderer, ctx: &mut RenderContext) -> Self;
    /// The pixels in `bytes` (four a pixel).
    fn from_bytes(bytes: Vec<u8>) -> Self;
    /// `pixels` transparent pixels, to be written through [`Self::bytes_mut`].
    fn blank(pixels: usize) -> Self;
    /// The pixels as bytes, four a pixel.
    fn bytes_mut(&mut self) -> &mut [u8];
}

impl FramePixels for Vec<u8> {
    fn finish(r: &mut Renderer, ctx: &mut RenderContext) -> Self {
        group::into_bytes(r.finish(ctx, r.raster))
    }

    fn from_bytes(bytes: Vec<u8>) -> Self {
        bytes
    }

    fn blank(pixels: usize) -> Self {
        vec![0; pixels * 4]
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        self
    }
}

/// Each word holds a pixel's four bytes in memory in the order a byte buffer holds them.
impl FramePixels for Vec<u32> {
    /// Over transparency, `ctx` renders straight into the words. Over a picture
    /// ([`Renderer::finish`]), the rendered pixmap is copied into them.
    fn finish(r: &mut Renderer, ctx: &mut RenderContext) -> Self {
        if r.picture.is_none() {
            ctx.flush();
            let (w, h) = (ctx.width(), ctx.height());
            let mut words = vec![0u32; usize::from(w) * usize::from(h)];
            if let Some(target) = vello_cpu::PixmapMut::new(w, h, bytemuck::cast_slice_mut(&mut words)) {
                ctx.render_with(target, &mut r.resources, r.raster);
                #[cfg(test)]
                group::FINISHED.with(|p| p.set(words.as_ptr() as usize));
                return words;
            }
        }
        Self::from_bytes(group::into_bytes(r.finish(ctx, r.raster)))
    }

    fn from_bytes(bytes: Vec<u8>) -> Self {
        bytes.as_chunks::<4>().0.iter().map(|p| u32::from_ne_bytes(*p)).collect()
    }

    fn blank(pixels: usize) -> Self {
        vec![0; pixels]
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        bytemuck::cast_slice_mut(self)
    }
}

/// Premultiplied RGBA `pixels` drawn over the solid color `background` (`[r, g, b, a]`, straight).
pub(crate) fn over_background(pixels: &mut [u8], [r, g, b, a]: [u8; 4]) {
    let alpha = u32::from(a);
    let under = [u32::from(r) * alpha / 255, u32::from(g) * alpha / 255, u32::from(b) * alpha / 255, alpha];
    for p in pixels.as_chunks_mut::<4>().0 {
        let rest = 255 - u32::from(p[3]);
        for (v, bg) in p.iter_mut().zip(under) {
            *v = (u32::from(*v) + (bg * rest + 127) / 255).min(255) as u8;
        }
    }
}

/// Average a one-byte coverage plane with the same rounding as the display pixels.
fn downsample_coverage(src: &[u8], w: usize, k: usize, out: &mut [u8]) {
    let ow = w / k.max(1);
    let n = (k * k).max(1) as u32;
    for (o, value) in out.iter_mut().enumerate() {
        let (ox, oy) = (o % ow.max(1), o / ow.max(1));
        let mut sum = 0u32;
        for y in oy * k..(oy + 1) * k {
            let row = y * w + ox * k;
            for byte in src.get(row..row + k).unwrap_or_default() {
                sum += u32::from(*byte);
            }
        }
        *value = ((sum + n / 2) / n).min(255) as u8;
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    /// Single-channel downsampling retains display rounding at edges and partial coverage.
    #[test]
    fn coverage_downsampling_matches_display_blocks() {
        for k in [1, 2, 3, 4] {
            let w = 3 * k;
            for source in [vec![0; w * 2 * k], vec![255; w * 2 * k], (0..w * 2 * k).map(|i| ((i * 37) % 256) as u8).collect()] {
                let rgba = source.iter().flat_map(|v| [*v; 4]).collect::<Vec<_>>();
                let mut reference = vec![0; 6 * 4];
                downsample(&rgba, w, k, &mut reference);
                let mut coverage = vec![0; 6];
                downsample_coverage(&source, w, k, &mut coverage);
                assert_eq!(coverage, reference.into_iter().step_by(4).collect::<Vec<_>>());
            }
        }
        let mut empty = [];
        downsample_coverage(&[], 0, 0, &mut empty);
        let mut missing = [255];
        downsample_coverage(&[], 1, 1, &mut missing);
        assert_eq!(missing, [0]);
    }
}
