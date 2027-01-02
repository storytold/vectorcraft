//! VectorCraft renderer: document → premultiplied RGBA pixels.
//!
//! The backend is `vello_cpu` (SIMD, sparse strips). Callers give a *view transform* mapping
//! document points to output pixels; the renderer culls by bounds, evaluates appearance stacks
//! (multiple fills/strokes, opacity, blend modes, stroke alignment, dashes), clip groups,
//! gradients, images and text (via `vectorcraft-text` glyph outlines).
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod addons;
mod brush_fx;
pub mod carry;
mod changed;
mod contour;
#[doc(hidden)]
pub use contour::with_contour_work_limit;
pub use contour::{contour_fallbacks, contour_reductions};
mod definitions;
pub use definitions::DefinitionsKey;
mod dither;
pub mod encode;
mod free_memory;
mod freeform;
mod fx;
mod group;
mod guard;
mod images;
pub use images::{
    forget_closed_images, image_cached, image_decodable, image_known_decodable, keep_decoded_image, physical_memory, undecodable_images_noted,
};
mod ink;
pub use ink::{CmykProfiles, cmyk_rgba, display_inks, keep_cmyk_profiles};
mod kept_renderer;
pub use kept_renderer::{KeptRenderer, release_kept_renderers};
pub use renderer::{RegionCoverage, RegionSample};
mod live;
mod lru;
mod paint;
pub use fx::{
    band_fallback_image_lost, band_fallbacks_given, draws_transparent_bitmap, effect_pixel, give_band_fallbacks, holds_band_fallback, keeps_undrawn,
    leave_out_band_fallback_images, rasterize_band_fallbacks, tracks_band_fallback_images, with_band_fallback_images,
    without_rasterize_band_fallbacks,
};
#[doc(hidden)]
pub use paint::with_decode_room;
pub use paint::{DecodeFailures, DrawMark, allowance_for as image_allowance, decode_failures, drawn_in_tiles, image_decodes, reduced_size};
mod pattern;
pub mod placed_document;
pub mod proof;
mod stroke;

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, Rect, Shape};
use vectorcraft_doc::text::TypeAntiAlias;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, StrokeAlign, StrokeLayer, SymbolBoxes, TextObject, TraceView};
use vello_cpu::kurbo;
use vello_cpu::peniko::{self, BlendMode, Compose, Mix};
use vello_cpu::{Pixmap, RenderContext, Resources};

use group::Composite;
use ink::Ink;
use lru::FrameCache;

pub use brush_fx::instance_art;
pub use changed::{Changed, DrawnAround, Moved, changed, moved_rigidly, placed_area, view_pixels};
pub use effects::stroke::width_outline;
pub use fx::{
    BrushPlace, BrushRoom, PluginEffectObjects, beneath_effects, can_hold_brush, casts_alone, each_brushed_stroke, each_brushed_stroke_in_art,
    kept_brush_art, live_brush_art, pinned_appearance_for_geometry_edit, plugin_overlays, solid_hides_brushes, solid_keeps_brushes,
};
pub use images::{IMAGE_CACHE_MAX, follow_installed_memory, image_cache_bytes, installed_memory, newly_undecodable, set_image_cache_budget};
pub use live::{JoinedPieces, expand_live, joined_warp_pieces};
pub use pattern::{render_pattern_swatch, render_pattern_swatch_words, strict_pattern_nesting_failures};
pub use stacked::STACK_WORK_BUDGET;
pub use vectorcraft_effects as effects;
pub use vello_cpu;

/// Identity of resolved rendering spaces, conversion options and registered profile contents, for
/// picture caches in this process. Equal resolved profiles and options share a key across allocations.
pub fn color_settings_key(cms: &vectorcraft_color::cms::Cms) -> u64 {
    use std::hash::{Hash, Hasher};
    let s = cms.settings();
    let profiles = cms.resolved_profile_ids();
    let generation = vectorcraft_color::cms::profiles_generation();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&s.rgb, &s.cmyk, s.intent, s.bpc, profiles, generation).hash(&mut h);
    h.finish()
}

/// Whether `n` is a CMYK image `doc` shows through the CMYK profile its file embeds, when that one
/// is usable: an RGB document does with [`vectorcraft_doc::NodeExtras::embedded_profile`], and a
/// CMYK document draws every image's inks through its own profile. For [`cmyk_rgba`].
pub fn shows_embedded_profile(doc: &Document, n: &Node) -> bool {
    n.extras().embedded_profile
        && doc.color_mode != vectorcraft_doc::ColorMode::Cmyk
        && matches!(&n.kind, NodeKind::Image(im) if doc.image_blob(im).is_some_and(vectorcraft_doc::ImageBlob::is_cmyk))
}

/// Art made to measure an object ([`Renderer::measured`]): the object, its art, and the key of
/// what the art read from outside the object (`None`: nothing), with its warnings.
type MeasuredArt = (Arc<Node>, Arc<Node>, Option<u64>, frame::FxArtWarnings);

/// A 3D effect's art ([`Renderer::three_d_bounds`]), held weakly, and its bounds once measured at a
/// raster effects resolution (its bits) with a brush library (its key).
type ThreeDArt = (std::sync::Weak<Node>, Option<((u64, u64), Option<Rect>)>);

/// What pixels made from a document read from it ([`Renderer::doc_inputs`]), with the frame and the
/// address of the document they were found for.
type SeenInputs = ((u64, usize), Arc<fx::DocInputs>);

/// An object with a Rasterize effect ([`Renderer::rasterize_bounds`]), held weakly, what the bounds
/// of its image were measured with, and those bounds.
type RasterizeBounds = (std::sync::Weak<Node>, RasterizeKey, Option<Rect>);

/// What the bounds that [`Renderer::rasterize_bounds`] keeps depend on.
struct RasterizeKey {
    /// The view items left out, with the box of what is left without its brush art.
    shown: Option<(view_items::ViewItems, Option<Rect>)>,
    mode: Option<placed_document::LayerMode>,
    /// The inputs of the object's raster.
    inputs: fx::Inputs,
    /// The stroke trimming key with the placed documents' reads revision.
    at: (u64, u64),
    /// What the object's art reads from outside it, with the file reads that key is made from.
    found: Option<live::Found>,
}

impl PartialEq for RasterizeKey {
    fn eq(&self, other: &Self) -> bool {
        let outside = |k: &Self| k.found.as_ref().map(|f| f.0);
        (self.shown, self.mode, self.at) == (other.shown, other.mode, other.at) && self.inputs == other.inputs && outside(self) == outside(other)
    }
}

/// An object that holds view items its frame leaves out ([`Renderer::shown_bounds`]), held weakly,
/// what its box was measured with, and the box.
type ShownBounds = (std::sync::Weak<Node>, ShownKey, Option<Rect>);

/// What the box of an object without the view items its frame leaves out depends on.
#[derive(Clone, Copy, PartialEq)]
struct ShownKey {
    items: view_items::ViewItems,
    mode: Option<placed_document::LayerMode>,
    /// The bits of the raster effects resolution, and the key of the brush library.
    at: (u64, u64),
    /// The key of what the object's art reads from outside it, `None` when it reads nothing.
    outside: Option<u64>,
}

/// A node whose Rasterize image the Transform effects after it place ([`fx::rasterize_stage`]):
/// the node, the node it draws its image from, the maps that place the image, and the frame it
/// was last drawn in, with any stroke lobe fallback. Or one with raster effects after those
/// Transform effects: the node, its [`effects::placed_image_group`] and no maps.
type FxStage = (Arc<Node>, Arc<Node>, Arc<[Affine]>, u64, bool);

/// A live object, the copy of it Outline view evaluates (`None`: the object itself), and the frame
/// it was last used in ([`Renderer::sources_plain_in`]).
type OutlineSources = (Arc<Node>, Option<Arc<Node>>, u64);

/// An object, its [`Node::blends_through_in`], the frame that last asked
/// ([`Renderer::sweep_blends`]) and, for one that shows art by name, what the answer was found from:
/// the document's symbols and images, its brushes ([`Document::unknown`]), the files read
/// ([`vectorcraft_doc::placed_document::reads_revision`]) and the overprints that count
/// ([`vectorcraft_doc::SymbolBoxes::darkened_overprints`]).
type KeptBlend = (Arc<Node>, bool, u64, Option<NamedArtInputs>);
type NamedArtInputs = (Arc<fx::DocInputs>, std::sync::Weak<BrushMap>, u64, [bool; 3]);
type BrushMap = vectorcraft_brush::serde_json::Map<String, vectorcraft_brush::serde_json::Value>;

/// Sampling decisions for one cached content in [`Renderer::ink_pan_reuse`]: whether the CMY
/// (index 0) and K (index 1) passes drew its kept raster resampled after a pan by part of a pixel
/// (`fractional`) and whether they made its lower-resolution whole-object raster again (`rebuilt`).
struct InkPanReuse {
    fractional: [bool; 2],
    rebuilt: [bool; 2],
}

impl InkPanReuse {
    /// Whether one plane drew the kept raster resampled while the other made it again.
    fn splits_planes(&self) -> bool {
        (self.fractional[0] && self.rebuilt[1]) || (self.fractional[1] && self.rebuilt[0])
    }
}

/// Exact child culling bounds for one flat layer, in drawing order, each with the most that the
/// child's strokes drawn wider can paint past them ([`MemberBox::hairlines`]). An entry without
/// boxes remembers that the layer needs ordinary traversal.
struct FlatLayerBounds {
    layer: std::sync::Weak<Node>,
    children: Option<Arc<[(Rect, f64)]>>,
}

/// The cull bounds of a member of a wide layer, and the most that its strokes drawn wider at any
/// zoom can paint past them, in output pixels ([`Renderer::hairlines_of`]).
#[derive(Clone, Copy)]
struct MemberBox {
    bounds: Option<Rect>,
    hairlines: f64,
}

/// The cull bounds of the members of a wide layer, in drawing order, as `layer` holds them. A
/// member's entry is `None` until it has been measured; hidden members, sublayers, guides and
/// templates stay `None`. `raster_ppi` holds the bits of the raster effects resolution
/// ([`Document::raster_ppi`]) they were measured at, and `stamp` the frame they were last used in.
struct WideLayerBoxes {
    layer: Arc<Node>,
    boxes: Arc<[Option<MemberBox>]>,
    raster_ppi: u64,
    stamp: u64,
}

/// The state of a Rasterize image drawn in bands ([`RenderOptions::rasterize_bands`]).
#[derive(Clone, Copy)]
enum RasterizeBand {
    /// The bands are being drawn.
    Drawing,
    /// A band met an incomplete opacity mask or could not be drawn: the content draws at the frame's resolution.
    Rejected,
    /// A band exceeds a rendering budget. The content draws at the frame's resolution and its
    /// raster stays out of caches for later frames.
    WorkDenied,
}

/// Reusable renderer (keeps the render context, geometry and glyph caches between frames; decoded
/// images are shared by all renderers, see [`set_image_cache_budget`]).
pub struct Renderer {
    /// Glyph geometry per text object, keyed by `Arc` identity like `geom` (see [`Self::text_geom_of`]).
    texts: FrameCache<usize, (Arc<Node>, Arc<TextGeom>)>,
    /// The latest cached glyph geometry for each text object id. A move changes the node's Arc
    /// but not its glyphs in text space, so the old geometry can still be used after comparison.
    text_ids: PtrMap<NodeId, usize>,
    /// The [`vectorcraft_text::layout_inputs`] `texts` was laid out with: type lays out again
    /// when fonts are added or rescanned and when the hyphenation exceptions change.
    text_fonts: u64,
    /// Clip regions per clipping path (see [`Self::clip_of`]).
    clips: FrameCache<usize, ClipEntry>,
    /// Clip regions of art whose type is on whole pixels of a view, by the art and the bits of the
    /// view's coefficients (see [`Self::drawn_clip_of`]).
    snapped_clips: FrameCache<frame::ArtInView, SnappedClipEntry>,
    /// The regions of all that art paints, for the raster effects around it, kept as `snapped_clips`
    /// keeps its own, by the bits of the raster effects resolution, by the view items that the frame
    /// leaves out and by whether it draws dashed lines as solid lines (see [`Self::painted_region`]).
    painted_clips: FrameCache<(frame::ArtInView, u64, view_items::ViewItems, bool), SnappedClipEntry>,
    /// The view and edge smoothing that the last raster of an object with raster effects drew its
    /// type with, where they differ from those that the object is drawn with or a Rasterize effect of
    /// the object made it (see [`Self::keep_letters_grid`]). The object is held weakly so its address cannot be reused.
    letters_grids: FrameCache<frame::ArtInTypeGrid, (std::sync::Weak<Node>, (Affine, AntiAlias))>,
    /// Worker threads for the multithreaded rasterizer (0 = single-threaded).
    pub threads: u16,
    /// Whether small frames are rasterized on the calling thread ([`Self::for_pictures`]).
    for_pictures: bool,
    geom: PtrMap<usize, GeomEntry>,
    /// Objects with effects as Outline view draws and measures them, without those effects, by the
    /// address of the object (see [`Self::plain_in`]): the object, its copy and the frame stamp
    /// it was last used in. The copy is kept, so `geom` and the other caches keep what they made
    /// for it.
    outline_plain: PtrMap<usize, (Arc<Node>, Arc<Node>, u64)>,
    /// Live objects as Outline view evaluates them, their sources without their own effects (see
    /// [`Self::sources_plain_in`]), or `None` for one whose sources have none, kept as
    /// `outline_plain` keeps its copies.
    outline_sources: PtrMap<usize, OutlineSources>,
    flat_layer_bounds: Option<FlatLayerBounds>,
    /// The cull bounds of the members of wide layers, by layer id and the bits of the layer mode
    /// they were measured in ([`LayerMode`](placed_document::LayerMode); see
    /// [`Self::wide_layer_boxes`]): a frame culls the members against them without looking up
    /// each member in `geom`, and an edit keeps the boxes of the members it does not replace.
    /// A layer's boxes are dropped when `geom` drops the layer's bounds for any reason other
    /// than age.
    wide_layers: PtrMap<(NodeId, usize), Vec<WideLayerBoxes>>,
    /// Counts the times boxes were dropped from `wide_layers`, so that boxes measured across one
    /// are not kept.
    wide_layers_dropped: u64,
    /// The paths of long paths and compound paths, by object id (see [`Self::kept_path`]): after
    /// an edit, `geom` makes the new object's path and bounds from the path kept for its id.
    kept: PtrMap<NodeId, kept_paths::KeptPath>,
    /// The symbols (name and art) of the document last drawn, which `geom`'s bounds measured
    /// symbol instances by (see [`Self::check_symbols`]). The art is held weakly: the reference
    /// keeps the art's allocation, so no other art can get its address, and does not keep the
    /// art's content.
    symbols: Vec<(String, std::sync::Weak<Node>)>,
    /// The 9-slice guides and natural sizes of the symbols of that document, as it stores them:
    /// they set the scales at which instances and inline graphics draw character strokes.
    symbol_scales: [Option<vectorcraft_brush::serde_json::Value>; 2],
    /// The reach of widened strokes measured in the documents at the addresses `reaches_of` (two
    /// when an edit is measured), one entry for each zoom asked for, so that objects that show the
    /// same symbol walk its art once (see [`Self::reach_past`]).
    reaches: Vec<changed::SymbolReach>,
    reaches_of: Vec<usize>,
    /// How many times [`Self::reach_past`] has measured an object.
    #[cfg(test)]
    reaches_measured: usize,
    /// The plug-in revision ([`effects::plugin_revision`]) that `geom`, `fx_geom` and `fx_arts` were
    /// last checked against (see [`Self::check_plugins`]).
    plugin_revision: u64,
    /// The stroke trimming key ([`effects::stroke::trim_key`]) when the caches
    /// were last checked (see [`Self::check_trim_lobes`]).
    trim_key: u64,
    /// The key of the brush library ([`brush_fx::BrushCache::library_key`]) when `geom`'s bounds of
    /// brushed strokes and of 3D art were measured with it (see [`Self::check_symbols`]): set by the
    /// first such measure and kept, whether or not those bounds still are, until the library
    /// changes. `None` until then, and nothing is checked.
    brush_library: Option<u64>,
    /// The number for what placed documents could show
    /// ([`vectorcraft_doc::placed_document::reads_state`]) when `geom`'s bounds of objects holding
    /// one were measured (see [`Self::check_symbols`]).
    placed_reads: u64,
    /// The font layout inputs ([`vectorcraft_text::layout_inputs`]) that `geom`'s bounds of objects
    /// holding type, placed documents or symbol instances were measured at (see [`Self::check_symbols`]).
    layout_fonts: u64,
    /// Is a live-effect plug-in that paints its pieces installed (found when `plugin_revision`
    /// changes)?
    painting_plugins: bool,
    /// The hash of the document's swatch and pattern names at the last check, kept while
    /// `painting_plugins` holds (see [`Self::check_plugins`]).
    paint_names: u64,
    /// Expanded stroke outlines keyed by ([`Self::stroke_owner`], stroke layer address, width bits,
    /// tolerance level): panning re-renders reuse them instead of re-expanding every stroke.
    strokes: PtrMap<StrokeKey, StrokeEntry>,
    /// The key in `strokes` of the latest outline of each stroke of an object, under its
    /// [`frame::MovedKey`]: a moved copy of the object draws that outline moved ([`Self::moved_outline`]).
    moved_strokes: PtrMap<frame::MovedKey, StrokeKey>,
    /// Expanded character stroke outlines, with a weak reference to the charged glyph geometry,
    /// keyed by ([`Self::stroke_owner`] of that geometry, run, width bits, tolerance level): type
    /// that doesn't change draws them again instead of expanding its strokes in every frame. Within
    /// a byte budget, and swept by frame, so the outlines of type that changes in every frame go
    /// within a few frames.
    char_strokes: FrameCache<StrokeKey, (std::sync::Weak<TextGeom>, Arc<BezPath>)>,
    /// Expanded strokes of kept live-effect geometry, with a weak reference to the exact path.
    effect_strokes: FrameCache<frame::EffectStrokeKey, (std::sync::Weak<BezPath>, Arc<BezPath>)>,
    /// The node being drawn on the plain-path fast path, or the path of brush art being drawn
    /// ([`Self::draw_brush_pieces`]): the owner of cached stroke outlines.
    cur: Option<Arc<Node>>,
    /// Whether the art being drawn is made again in every frame: symbol art that
    /// [`Self::placed_art`] did not keep, evaluations of live objects and effect art that their
    /// caches did not keep, and brush art that the brush cache did not keep.
    made_again: bool,
    /// How many outlines of such art `strokes` has been given since they were last let go
    /// ([`Self::forget_made`]).
    made_strokes: usize,
    /// Whether the art being drawn is that of a brush on a stroke that shows overprinting: the inline graphics
    /// and color glyphs of its type then darken what is below them ([`Self::draw_type_picture`]).
    brush_overprints: bool,
    /// Whether the art being drawn was made by a live object or an effect.
    in_made_art: bool,
    /// How much of that art the frame has drawn, counted for [`RenderOptions::made_art`].
    made_drawn: u64,
    /// [`made_art_left_out`] when the frame started ([`made_art::MadeArt::left_out`]).
    left_out_before: u64,
    /// Whether this frame left out made art that could affect cached pixels.
    made_art_omitted: bool,
    /// What was drawn into the current context since it was last rendered, and the most tiles it
    /// holds ([`Self::render_queued`]).
    queued: made_art::Queued,
    queue_limit: u64,
    /// How the art in the current context can be rendered in parts.
    held: made_art::Held,
    /// The pixels that the layers being drawn again keep alive, and the most that those inside
    /// another one may ([`Self::layer_content`]).
    apart_pixels: u64,
    apart_limit: u64,
    /// The node `draw_shape_fx` may cache the live-effect geometry of (the one `draw_arc` is drawing).
    /// In Outline view its path comes from `geom` too ([`Self::outline_path`]), and
    /// [`Self::draw_outline_member`] sets it to each member of a clip group or shape of an Image
    /// Trace object that it draws.
    fx_owner: Option<Arc<Node>>,
    /// The live object [`Self::draw_kept_node`] is drawing (kept symbol art, an opacity mask's art,
    /// a member of a clip group in Outline view, kept brush art): [`Self::draw_content`] draws its
    /// evaluation from the live cache.
    live_root: Option<Arc<Node>>,
    /// Live-effect geometry per node ([`fx::FxGeom`]), keyed by `Arc` identity like `geom`, within a
    /// byte budget.
    fx_geom: FrameCache<usize, fx::FxGeom>,
    /// Per node whose Rasterize image moves with the Transform effects after it, keyed by `Arc`
    /// identity like `fx_geom` ([`FxStage`]).
    fx_stages: PtrMap<usize, FxStage>,
    /// While one of several placements of a path's Rasterize image is drawn: where the image is
    /// kept for all of them ([`fx::Kept`]).
    fx_placement: Option<std::rc::Rc<fx::Kept>>,
    /// While one of several placements is drawn: the images placed in that image, which all the
    /// placements share.
    fx_placed: Option<fx::PlacedImages>,
    /// While the placements of a path's Rasterize image are drawn: what is made of the path once for
    /// all of them.
    fx_places: Option<std::rc::Rc<fx::StagePlaces>>,
    /// The symbol instance already charged to the frame, while its Rasterize stage or the group its
    /// image is placed in is drawn. `None` inside its symbol's art.
    fx_stage_instance: Option<NodeId>,
    /// How many objects whose shadows, glows and own draw charge the symbols in them once are being
    /// drawn, one in another or in the art of a symbol that another one shows: at most
    /// `MAX_REPEAT_LEVELS`.
    repeat_levels: usize,
    /// Per [`effects::placed_image_group`] that `fx_stages` keeps, keyed by `Arc` identity: what the
    /// raster effects on it paint around.
    fx_reach: PtrMap<usize, fx::PlacedReach>,
    /// While a placement of a path's Rasterize image is drawn: which one it is, counted through
    /// the placements it is inside of, so that each keeps its rasters in its own cache slots.
    fx_place: usize,
    stamp: u64,
    /// Opacity folded into paint alpha for the leaf being drawn (avoids a compositing layer).
    alpha: f32,
    /// While a stroke of a shape cut to the guard band is drawn: the band without the stroke reach
    /// and the flattening tolerance (document units) that its outlines, heads, clips and gradient
    /// slices are cut with ([`guard`]).
    band: Option<(Rect, f64)>,
    /// The contexts kept for the next frames, with the threads they draw on, the last used last: a
    /// frame of the size of one reuses it instead of making a context and its threads. Two are
    /// kept, so a view's frames and the parts of them drawn again ([`changed`]) each keep theirs.
    contexts: Vec<(u16, RenderContext)>,
    resources: Resources,
    /// Statistics of the last frame.
    pub stats: FrameStats,
    /// Brush art per brushed stroke.
    brushes: brush_fx::BrushCache,
    /// Evaluated blends/envelopes and tessellated meshes.
    live: live::LiveCache,
    /// Blurred, tinted drop shadow / outer glow rasters per object and effect (see `fx`).
    shadows: PtrMap<crate::frame::RasterKey, fx::ShadowEntry>,
    /// How many entries `shadows` kept when it was last swept ([`Self::sweep_shadows`]).
    shadows_kept: usize,
    /// The frame stamp of the last shadow sweep.
    shadows_swept: u64,
    /// Objects' content run through Photoshop-style effects, per object and content slot (see
    /// `fx`): kept only while drawn.
    pixel_fx: PtrMap<crate::frame::RasterKey, fx::PixelEntry>,
    /// The object whose next effect image its export has charged, and the pixels charged for it
    /// ([`Self::prepay_effect_image`]).
    prepaid_effect: Option<(NodeId, u64)>,
    /// The object whose shadow or glow is drawn with a filter.
    filter_effect_owner: Option<NodeId>,
    /// During paired CMY and K passes of a frame that allows fractional reuse (`image_mips` on,
    /// `precise`, `skip_templates` and `exact_pans` off), sampling decisions keyed by node address
    /// and content slot. Otherwise `None`. If one plane reuses a raster at a fractional offset and
    /// the other rebuilds it, both passes draw again at the current sampling phase (`Self::ink_retry`).
    ink_pan_reuse: Option<PtrMap<(usize, usize), InkPanReuse>>,
    /// Set while the CMY and K passes are drawn again: kept rasters draw only at the current
    /// sampling phase, as in an exact frame, and the rasters made are stored as the frame's own.
    ink_retry: bool,
    /// Set while an effect that reads whole colors, such as a transparent Bitmap, paints its paired
    /// ink passes.
    bitmap_ink_pass: bool,
    /// Type drawn with an anti-aliasing method other than Sharp, per object and ink (see
    /// [`Self::draw_type_edges`]).
    type_edges: FrameCache<(usize, Ink, bool, bool), TypeEdgeEntry>,
    /// What the contents of those rasters read from the document, and the color settings, as last
    /// found for a frame (`stamp`) and document (address) (see [`Self::doc_inputs`]), the latest
    /// first: Separations Preview reads the document and its plates by turns.
    doc_inputs: [Option<SeenInputs>; 2],
    /// Whether the group being drawn is a knockout group (what its neutral children inherit).
    knockout: bool,
    /// Address of the knockout-group element being drawn as its knockout shape: at full object
    /// opacity and without its opacity mask (see [`Self::draw_knockout`]); 0 = none.
    shape_of: usize,
    /// Address of the knockout-group element being drawn over transparency, where its own blend
    /// mode has nothing to blend with (see [`Self::knockout_apart`]); 0 = none.
    apart_of: usize,
    /// The art drawn for objects with effects that apply through it (see `fx::has_object_fx`).
    fx_arts: FrameCache<usize, FxArtEntry>,
    /// Whether the art in `fx_arts` and `measured` was made with [`RenderOptions::three_d_draft`]:
    /// the 3D effects' art there is let go when the option changes ([`Renderer::draft_three_d`]).
    three_d_draft: bool,
    /// The art of objects with object effects made to measure them ([`Renderer::bounds_of`]) and
    /// not drawn yet, by the object's address, with the object and the key of what it read from
    /// outside the object when it was made (`None`: nothing): drawing one keeps it in `fx_arts`
    /// while that is unchanged; the frame's end lets go of the rest.
    measured: PtrMap<usize, MeasuredArt>,
    /// Exact per-fill geometry made to measure a path, kept only until drawing it or the end of
    /// the measurement pass. The size is charged to the same temporary art budget.
    measured_fx_geom: PtrMap<usize, (fx::FxGeom, usize)>,
    /// The bytes of the art in `measured` and `measured_fx_geom`, within `measured_budget`
    /// ([`lru::MEASURED_BUDGET`]).
    measured_bytes: usize,
    measured_budget: usize,
    /// [`Renderer::changed`] measured through this renderer since its last frame began or since
    /// [`Renderer::finish_measurement_only`] last aged its caches.
    measuring: bool,
    /// The export bounds of the objects measured without their hidden members
    /// (`encode::drawn_bounds`), by the object they were made from: kept for a pass over artboards,
    /// let go when a frame ends. Each is kept with the brush art its measure made.
    pub(crate) pass_bounds: PtrMap<usize, (Arc<Node>, Option<Rect>, fx::LiveBrushes)>,
    /// The painted boxes in a layer's evaluated Pathfinder and geometry art, grouped by piece.
    /// The cache holds the source layer and its pieces for a pass over artboards until the frame ends.
    /// Each is kept with the brush art its measure made. They hold the pieces' brush art, so all go
    /// when placed files are read or let go, or the fonts or the plug-ins change.
    pub(crate) pass_pieces: PtrMap<usize, frame::PiecesEntry>,
    /// The brush art bounds of the objects measured for Fit to Artwork Bounds, by the object: kept
    /// for a pass over artboards, with the same external-input invalidation as `pass_pieces`.
    pub(crate) pass_brushes: encode::KeptBrushArt,
    /// Filtered retained Pathfinder result trees by source identity, kept for one measurement
    /// pass, with the same external-input invalidation as `pass_bounds`.
    pub(crate) pass_result_art: PtrMap<usize, (Arc<Node>, Arc<Node>)>,
    /// The 3D effects' art among the art `fx_art` made, by its address, with the art (weakly: what
    /// keeps the art is `fx_arts` and `measured`) and its bounds once measured. An entry is added
    /// for every 3D art made, measured or not. Entries whose art is gone are swept when a frame
    /// ends (`let_go_of_measured`) and, for a renderer that only measures, when the map reaches
    /// twice the size it kept at the last sweep (at least 1024): it holds at most max(twice the
    /// entries kept at the last sweep, 1024). Until swept, an entry's weak pointer keeps the art's
    /// allocation (not its contents) alive.
    three_d_bounds: PtrMap<usize, ThreeDArt>,
    /// By the art's address, the art made with one of its object's Transform effects left out past
    /// the effect budget, or of a 3D effect whose copies carry the object's raster effects, held
    /// weakly, and the object's raster effects as they are drawn around it
    /// ([`effects::drawn_outer_effects`], [`effects::finish_solids`]). Entries whose art is gone go
    /// when another is added and when a frame ends (`let_go_of_measured`).
    drawn_effects: PtrMap<usize, (std::sync::Weak<Node>, Vec<vectorcraft_doc::Effect>)>,
    /// How many entries `three_d_bounds` kept when it last let go of the art no longer held: it
    /// does so again when it holds twice as many.
    three_d_kept: usize,
    /// How many times `three_d_bounds` was swept for art no longer held between frames.
    #[cfg(test)]
    three_d_sweeps: usize,
    /// The bounds of the Rasterize images of objects drawn through their art, by the object's
    /// address, or of the brush art in them for an object in `shown_bounds`. Entries whose object is
    /// gone are swept when a frame ends (`let_go_of_measured`).
    rasterize_bounds: PtrMap<usize, RasterizeBounds>,
    /// The boxes of the Rasterize images of objects that hold guides or template layers their frame
    /// leaves out, by the object's address ([`Self::shown_bounds`]). Entries whose object is gone are
    /// swept when a frame ends and when the map reaches twice the size it kept at the last sweep (at
    /// least 1024).
    shown_bounds: PtrMap<usize, ShownBounds>,
    /// How many entries `shown_bounds` kept when it last let go of the objects that are gone: it does
    /// so again when it holds twice as many.
    shown_kept: usize,
    /// How many times `shown_bounds` was swept for objects that are gone between frames.
    #[cfg(test)]
    shown_sweeps: usize,
    /// How many boxes were measured for `shown_bounds`.
    #[cfg(test)]
    shown_measured: usize,
    /// Symbol art as instances and inline graphics draw it (see [`Self::placed_art`]).
    placed_arts: FrameCache<PlacedKey, PlacedEntry>,
    /// The bitmap clock of [`placed_document`] when this frame first drew a placed document from
    /// a bitmap: the bitmaps drawn since then are not dropped to make room for those it asks for.
    placed_frame: Option<u64>,
    /// Layers open around the drawing point in the current context: a non-isolated group can copy
    /// its backdrop only when there are none (see [`Self::group`]).
    nested: u32,
    /// Copy of the backdrop of the non-isolated group being drawn offscreen, in its context's
    /// pixels: the elements of a non-isolated knockout group composite against it.
    backdrop: Option<Arc<Pixmap>>,
    /// [`Node::blends_through_in`] per container, keyed by its address.
    blends: PtrMap<usize, KeptBlend>,
    /// How many entries of `blends` its sweeps have looked at.
    #[cfg(test)]
    blends_swept: usize,
    /// Clip paths pushed on the current context (path, rule, transform): starting the context
    /// again from a picture of it pushes them again (see [`Self::group`]).
    clip_paths: Vec<group::ClipPath>,
    /// The picture [`Self::flatten`] started the current context again from, with 8-bit
    /// compositing: [`Self::finish`] renders the context over it.
    picture: Option<Arc<Pixmap>>,
    /// Whether an image failed to draw while opacity-mask art is being drawn.
    image_left_out: Option<bool>,
    /// Pixels of a tile's longer side while a picture is drawn in tiles
    /// ([`Self::render_region_part`]): effects draw at one scale in all of them.
    tile_side: Option<u32>,
    /// Pixels of the groups being drawn offscreen (contexts and backdrop copies), and the most
    /// they may hold (set from the frame when the first opens, see [`Self::group`]); both reset
    /// at the start of every frame.
    offscreen_live: u64,
    offscreen_budget: u64,
    /// Objects the symbol instances drawn in this frame held, together ([`vectorcraft_doc::MAX_SYMBOL_NODES`]).
    symbol_nodes: u64,
    /// What the draws of the raster being made asked of the symbol and band allowances
    /// ([`fx::WorkAsked`]).
    work_asked: fx::WorkAsked,
    /// The status of a Rasterize band draw in progress.
    rasterize_band: Option<RasterizeBand>,
    /// The current band draws into a nested Rasterize image on its fixed grid.
    rasterize_band_fixed_grid: bool,
    /// Symbol nodes charged to repeated and discarded Rasterize bands in this frame.
    band_extra_symbol_nodes: u64,
    /// Image-stack work ([`Self::stack_budget`]) charged to repeated and discarded Rasterize bands in this frame.
    band_extra_stack_work: u64,
    /// Objects of symbol art that shadows and glows draw again in this frame without charging
    /// `symbol_nodes`, up to [`vectorcraft_doc::MAX_SYMBOL_NODES`]. A draw that starts below the limit
    /// can pass it by the symbols it holds. Nested draws can each do so ([`Self::repeat_levels`]).
    repeat_symbol_nodes: u64,
    /// What the raster effects of the object being drawn charged the frame for the symbols in it.
    repeat_charge: fx::RepeatCharge,
    /// The content of raster effects is drawn to cast a shadow or glow around it, not as itself.
    fx_casting: bool,
    /// Source pixels reserved for Rasterize band plans in this frame or ink pass, those of its
    /// shared draws included.
    band_pixels: fx::BandPixels,
    /// Shared draw charges in the draw being recorded ([`Self::record_band_pixels`]), keyed by
    /// the unique number of each pattern tile or shared Rasterize image draw.
    band_shared: fx::SharedCharges,
    /// Groups drawn twice (blending with their backdrop) that hold what is being drawn.
    twice_drawn: u32,
    /// The symbols are held as they are ([`Self::hold_symbols`]) and were compared since.
    symbols_held: bool,
    symbols_verified: bool,
    /// Placed documents drawn inside placed documents in this frame ([`placed_document::MAX_PLACED_EXPANSIONS`]).
    placed_expanded: placed_document::Expansions,
    /// Knockout elements drawn once per pass that hold what is being drawn (see
    /// [`Self::draw_knockout`]).
    knockout_passes: u32,
    /// What clipping paths paint, per clipping path (see [`Self::clip_paint_of`]).
    clip_paints: FrameCache<usize, ClipPaintEntry>,
    /// While a part a clipping path paints is drawn: the opacity masks its parts share
    /// ([`Self::object_mask_values`]). Empty while mask art is drawn.
    shared_masks: shared_masks::SharedMasks,
    /// The opacity masks this renderer has drawn ([`Self::mask_values`]), those in the art of other
    /// masks included.
    masks_drawn: u64,
    /// The depth of opacity mask art currently being drawn.
    mask_art_depth: usize,
    /// The work of the shared masks drawn again for one part within the current outermost mask
    /// ([`shared_masks::MAX_RETRIED`]).
    masks_retried: u64,
    /// Gradients along or across strokes (see [`Self::fill_path_gradient`]), keyed by
    /// ([`Self::stroke_owner`], stroke layer address, tolerance level).
    stroke_slices: PtrMap<frame::SliceKey, SliceEntry>,
    /// The key in `stroke_slices` of the latest slices of each stroke of an object, under its
    /// [`frame::MovedSliceKey`]: a moved copy of the object draws those slices moved
    /// ([`Self::moved_slices`]).
    moved_slices: PtrMap<frame::MovedSliceKey, frame::SliceKey>,
    /// What the image keys colour adjustments give their recoloured images name: the image
    /// recoloured and the adjustment, with its hash (see [`Self::adjusted_image`]).
    adjusts: HashMap<String, (String, u64, Arc<vectorcraft_effects::ColorMap>)>,
    /// Layer Options → Dim Images to, of the layer being drawn (screen views only): images show
    /// faded to this opacity over white.
    dim_images: Option<f32>,
    /// The effective dim of the template layers around the art being drawn (screen views only):
    /// nested templates dim to the smallest percentage, and each layer's group fades by its share
    /// of it, so the whole layer dims once.
    template_dim: Option<f32>,
    /// Document Setup → Show Images in Outline Mode of the document whose placed documents are
    /// being drawn ([`Self::shows_outline_images`]): the art inside them follows it, not the
    /// placed files' own setup.
    host_outline_images: Option<bool>,
    /// Drawing the image a piece of a mesh-warped image clips
    /// ([`vectorcraft_doc::Node::warp_piece_image`]): a copy of the whole image, which is not crossed
    /// in Outline mode ([`Self::cross_linked_image`]).
    in_warp_piece: bool,
    /// Drawing the pieces of a mesh-warped image that run past its outer edge, inside a layer their
    /// outline clips ([`Self::draw_warp_pieces`]): each one's image is painted past its frame too.
    in_warp_run: bool,
    /// Inline graphics being drawn inside inline graphics (a symbol whose art holds text showing
    /// it): drawing stops at [`MAX_INLINE_DEPTH`].
    inline_depth: u32,
    /// The addresses of the symbol art being drawn for an instance, the outermost first. An instance
    /// of a symbol in that symbol's own art draws nothing ([`Self::in_symbol_art`]).
    open_symbols: Vec<usize>,
    /// How the frame being drawn is rasterized ([`RenderOptions::precise`]): its offscreen groups,
    /// masks and patterns too.
    raster: vello_cpu::RasterizerSettings,
    /// [`RenderOptions::isolated`]'s layers and groups, from the top layer down to it, for the
    /// frame (`stamp`) and document they were found in.
    isolation: Option<(u64, usize, NodeId, Vec<NodeId>)>,
    /// Drawing inside the isolated object or a dimmed one, or drawing mask art: nothing further dims.
    isolation_settled: bool,
    /// In Outline view, the ids of the live type in the objects whose effects' art or evaluated
    /// art is being drawn ([`Self::draw_object_fx`], [`Self::draw_live_body`]): the glyph outlines
    /// made of that type carry the type's id.
    outline_type_ids: Vec<NodeId>,
    /// Drawing, in Outline view, the glyphs of live type as paths (glyph outlines that effects or
    /// live objects made of it, color glyph layers): their paths draw filled, as live type does
    /// ([`Self::outline_shape`]), except clipping paths.
    outline_type: bool,
    /// The art the last frame drew with Overprint Preview or Separations Preview: the next frame
    /// draws it again for the objects that have not changed ([`proof::prepare`]).
    proof_art: Option<proof::Prepared>,
    /// The same art prepared for overprints only, without mapping the source paints to plates.
    proof_source_art: Option<proof::Prepared>,
    /// The swatches of the document last drawn with Separations Preview joined with those of its
    /// placed files ([`proof::with_placed_inks`]).
    placed_inks: Option<proof::PlacedInks>,
    /// Plate lookups for the current canvas, retained through other documents' redraws.
    proof_plates: Option<Arc<proof::PlateLut>>,
    /// Plate-prepared art and its last use, kept for the placed documents the frame shows.
    placed_proof_art: HashMap<String, placed_document::PlacedProof>,
    /// Composite proof documents keyed by the exact placed-file read.
    placed_composite_proof: FrameCache<usize, placed_document::CompositeProof>,
    /// The composite proofs that could not be cached there, kept during the frame.
    frame_placed_composite_proofs: placed_document::FrameProofs,
    /// [`Self::proof_art`] for the symbols and patterns of placed files that effects and live
    /// objects draw with ([`Self::with_placed_resources`]).
    mounted_proof_art: Option<proof::Prepared>,
    /// [`Self::proof_source_art`] for the same symbols and patterns.
    mounted_proof_source_art: Option<proof::Prepared>,
    /// Width of [`Self::hairline`] in the pixels being drawn: 1, or the supersampling factor while
    /// a supersampled render draws its larger frame, so outlines stay one output pixel wide. Type
    /// outlines and dotted guides scale by it too.
    hairline: f64,
    /// The object being drawn, when it is a thin strip that lies beside another ([`thin::side_by_side`]).
    beside_strip: Option<NodeId>,
    /// The colorized images stacked on one pixel grid in the document last drawn
    /// ([`Self::stack_of`]).
    stacks: Option<stacked::Stacks>,
    /// The stack of the image node being drawn, set for [`Self::draw_image_in`] by its caller
    /// ([`Self::stack_of`]).
    stacked: Option<stacked::Stack>,
    /// While the image of a mesh-warped image's piece is drawn through a clip layer or a mask, the
    /// piece's outline in the document: all that shows of the image. It stays until the piece is
    /// done, because a knockout group draws the image twice.
    piece_clip: Option<BezPath>,
    /// The kept tiles that the tiny pieces of the bent images in this frame share, one for each level
    /// of an image: neighboring pieces can draw from different levels.
    kept_tiles: Vec<renderer::KeptTiles>,
    /// The tiles read from the files of the mesh-warped images whose pieces are being drawn
    /// ([`Self::read_warp_tiles`]).
    warp_tiles: Vec<renderer::WarpTiles>,
    /// The tiles made from the files of stacks' images ([`Self::stack_of`]), each with its stack's
    /// address, held until the last image of the stack is drawn.
    stack_tiles: Vec<(usize, Arc<Pixmap>)>,
    /// The files of the stack drawn last in this frame.
    stack_files: Option<renderer::FoundStack>,
    /// The address of the document whose page is being drawn ([`Self::draw_page`]), 0 when none:
    /// images are drawn as stacks only there ([`Self::stack_of`]).
    stacked_page: usize,
    /// Whether the decoded pixels of an image, by their key, are all black or white
    /// ([`images::bilevel`]), with the stamp of the frame that last asked: swept between frames,
    /// never while a stack is looked at.
    bilevel: HashMap<images::ImageKey, (bool, u64)>,
    /// The pixels read this frame making stacks' pixels and finding whether stacked images are
    /// black and white, shared by all of the frame's stacks, and the most a frame reads once it
    /// has read some ([`Self::set_stack_budget`], no limit unless set): the stacks past it are drawn
    /// image by image ([`FrameStats::stacks_deferred`]) and made in the frames after.
    stack_work: u64,
    stack_budget: u64,
    /// The [`Self::stack_work`] each frame starts with ([`Self::set_stack_spent`], 0 unless set).
    stack_spent: u64,
    /// Whether the frames draw only the stacks whose pixels are made ([`Self::set_made_stacks_only`]).
    made_stacks_only: bool,
    /// How many times the key of a stacked image's pixels was looked up ([`Self::stack_member_key`]).
    #[cfg(test)]
    stack_member_keys: usize,
    /// How many times whether a stacked image's pixels are black and white was looked up
    /// ([`Self::stack_bilevel`]).
    #[cfg(test)]
    stack_bilevel_lookups: usize,
    /// How many times the stacks kept were checked against a frame's layers ([`Self::stack_of`]).
    #[cfg(test)]
    stack_validations: std::cell::Cell<usize>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
use tests::fontchange as tests_fontchange;

mod black_on_screen;
mod blobs;
mod bounds;
mod clock;
mod frame;
mod geometry;
mod kept_paths;
mod made_art;
mod node_checks;
mod options;
mod renderer;
mod shared_masks;
mod stacked;
mod text_geom;
mod thin;
mod threads;
mod view_items;

pub use black_on_screen::{rich_black_on_screen, save_rich_black_on_screen, set_rich_black_on_screen_by, take_back_rich_black_on_screen};
pub use bounds::with_path_brush_hits;
pub use bounds::{
    bounds_within_limit, brush_art_bounds_with, brush_art_meets_with, drawn_bounds, drawn_bounds_with, drawn_bounds_with_brush_art,
    drawn_bounds_with_brush_art_apart, drawn_bounds_with_brush_art_each, drawn_bounds_without_guides_with, drawn_outline, drawn_outline_on_pixels,
    drawn_outline_with, drawn_outlines, effect_bounds, effect_bounds_without_brush_art, effect_source_bounds, evaluated_within_limit, export_bounds,
    export_bounds_each, export_bounds_without_brush_art_each, measured_within_limit, output_bounds, output_bounds_each, painted_bounds,
    painted_bounds_with, painted_bounds_within_limit, painted_extent, painted_extent_with, rasterize_bounds, rasterize_bounds_with, rasterize_stage,
    rasterizes_in,
};
pub use frame::FrameStats;
use frame::{
    ClipEntry, ClipPaintEntry, Frame, FxArtEntry, GeomEntry, PlacedEntry, PlacedKey, PtrHasher, PtrMap, SliceEntry, SnappedClipEntry, StrokeEntry,
    StrokeKey, TypeEdgeEntry,
};
#[cfg(test)]
use frame::{OFFSCREEN_PIXELS, Slices};
pub use geometry::{may_overlap, region_pixels};
pub use made_art::{PICTURE_ART, made_art_left_out};
pub use node_checks::draws_placed_documents;
pub use node_checks::draws_plugin_effects;
pub use node_checks::draws_type;
#[cfg(test)]
use node_checks::painted_items;
use node_checks::{holds_placed_document, holds_plugin_effect, holds_type};
pub use options::{AntiAlias, ISOLATION_DIM, MAX_RASTER_PIXELS, MAX_RASTER_SIDE, RenderOptions, Rendered, raster_size, supersample_factor};
pub(crate) use paint::blend_mode;
use paint::fill_rule;
#[cfg(test)]
use renderer::{edge_coverage, edge_grid, type_reach};
use text_geom::TextGeom;
#[cfg(test)]
pub(crate) use text_geom::is_opentype_alternate;
#[cfg(test)]
use text_geom::text_geom;
pub(crate) use threads::single_threaded_context;
pub use threads::{
    MAX_THREADS, automatic_default_threads, default_threads, default_threads_override, save_default_threads, set_default_threads,
    set_default_threads_by, set_usable_cores, take_back_default_threads, usable_threads,
};
#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    /// The times the whole symbol table was compared with a document's on this thread.
    pub(crate) static SYMBOL_COMPARES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub use placed_document::refused_placed_expansions;
