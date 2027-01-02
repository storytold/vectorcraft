//! Pattern fills and the pattern-editing preview.
//!
//! A pattern paint is drawn as a repeating image: the tiling's rectangular super-tile
//! ([`PatternDef::period`]) is rasterized at the device scale it is painted at, a larger one along
//! an axis that is stretched, rounded up to a power of two and capped ([`raster_scale`]), and used as an image paint with `Extend::Repeat`,
//! with the paint transform mapping pixels → pattern space → document. A tile that is squeezed too
//! far below a pixel to be repeated is averaged down first ([`repeat`]). Tiles are cached per
//! pattern name, raster scale, undecoded-image mark setting and ink plane (see [`crate::ink`]) within
//! [`lru::PATTERN_BUDGET`]. A tile is used while the pattern's definition is the one it was
//! rasterized from (art `Arc` identity, tile, tile type, overlap): the pattern's "revision", and,
//! when its art shows more than itself (a symbol, another pattern, an image, type, a brush), while
//! what the document holds of those is what it held then ([`Deps`]), and while the color settings
//! are the ones it was drawn through. A tile whose art has a plug-in effect, or shows symbols or
//! patterns, is also dropped when a plug-in is installed or removed. A pattern inside
//! [`MAX_TILE_DEPTH`] tiles is painted in one paint ([`PatternDef::stand_in_paint`]). A tile that holds
//! such a pattern is used only inside as many tiles as it was drawn in, and one that holds none is
//! used only where that stays so ([`Nesting`]).
//!
//! Pattern editing mode (`Document::pattern_edit`) draws only the temporary tile layer, with
//! dimmed copies of it at the neighbouring tile positions and the tile edge.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft_geom::{Affine, Point, Rect, Shape, Vec2};
use vectorcraft_color::cms::Cms;
use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, Overlap, PatternDef, StandIn, TileType, raster_scale};
use vectorcraft_doc::{ColorMode, Document, Node};
use vello_cpu::peniko::{ImageQuality, ImageSampler};
use vello_cpu::{Pixmap, RenderContext};

use crate::addons::halftone::{add_uncut_strokes, uncut_strokes};
use crate::brush_fx::add_brush_cuts;
use crate::contour::ContourCounts;
use crate::effects::stroke::{note_lobe_fallback, with_lobe_fallback};
use crate::fx::{BandPixels, TileId};
use crate::ink::Ink;
use crate::lru::{self, FrameCache};
use crate::placed_document::{PlacementCharge, placement_expansion_visits, refused_placed_expansions};
use crate::renderer::FramePixels;
use crate::{Frame, RenderOptions, Rendered, Renderer, SymbolBoxes};

mod repeat;

/// A tile key includes the pattern's name, the bits of its raster scale along x and y ([`raster_scale`]), ink
/// plane, document color mode, the undecoded-image mark, image smoothing, hard image mask
/// ([`RenderOptions::hard_image_masks`]), Low-quality 3D ([`RenderOptions::three_d_draft`]) and
/// Rasterize banding, coverage opacity and coverage bands, overprint preview settings (including whether the tile is
/// drawn in mask art), original mask source, document raster effects PPI, plate tables, neutral mark reference and
/// visibility probe. A tile whose Rasterize images depended on the
/// frame's band work also has the number of transparent Bitmap passes that hold it, so it never replaces a tile with all
/// its bands. A tile that holds a pattern nested past [`MAX_TILE_DEPTH`] has the number of tiles it was drawn inside, so it
/// never replaces a complete one. The last part is the template layers and guides left out ([`leaves_out`]): none for a
/// tile that leaving them out does not change ([`view_can_change`]).
type TileKey = (
    String,
    (u64, u64),
    Ink,
    std::mem::Discriminant<ColorMode>,
    (bool, (bool, bool), bool, bool, bool, (bool, bool), Option<(bool, bool)>, bool, u64),
    Option<u64>,
    (bool, u8),
    Option<(u8, bool)>,
    (Option<u8>, Option<u32>),
    (bool, bool, bool),
);

/// A tile hit includes the pixmap and its x and y scales, the decode failures, the contour gradient and Rasterize band
/// fallback counts, whether its Rasterize images depended on the frame's band work, the band pixels it charges, the
/// count of white strokes that Vector Halftone could not cut apart, and the count of brush strokes cut at the limit.
/// Its flags indicate whether an image was left out, whether Low-quality 3D can change the tile, whether it holds
/// editor marks, and whether it fell back from the round lobe inside tight curves, followed by its nesting
/// and the nested placements that it charges.
type TileHit = (
    Arc<Pixmap>,
    f64,
    f64,
    (crate::paint::DecodeFailures, ContourCounts, u64, bool, BandPixels, u64, u64),
    bool,
    bool,
    bool,
    bool,
    Nesting,
    PlacementCharge,
);

/// What a tile was drawn from besides its pattern's own art, for art that shows more than itself:
/// the art of every pattern and symbol and the pixels of every image in the document, the
/// document's swatches (which name the spot inks a gradient mixes) and other data (which holds its
/// brushes), and the fonts and hyphenation exceptions ([`vectorcraft_text::layout_inputs`]). Editing a symbol leaves the art
/// of a pattern that shows it as it was, so the art alone kept the tile from before (#1723). Held
/// weakly: a weak reference keeps the allocation, so no other value gets one of these addresses
/// while the tile is kept.
struct Deps {
    art: Vec<Weak<Node>>,
    pixels: Vec<Weak<Vec<u8>>>,
    swatches: Weak<Vec<vectorcraft_color::Swatch>>,
    swatch_groups: Weak<Vec<vectorcraft_color::SwatchGroup>>,
    /// shortcut: any change to the document's other data draws the tile again, not only a brush
    /// edit; compare the brush library alone if that ever costs a frame.
    unknown: Weak<vectorcraft_brush::serde_json::Map<String, vectorcraft_brush::serde_json::Value>>,
    /// Whether the brushes' open paths draw without their fills ([`Document::hides_open_fills`]).
    open_fills_hidden: bool,
    fonts: u64,
}

impl Deps {
    fn art(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
        doc.patterns.iter().flat_map(|p| p.color_roots()).chain(doc.symbols.iter().map(|s| &s.art))
    }

    fn pixels(doc: &Document) -> impl Iterator<Item = &Arc<Vec<u8>>> {
        doc.images.values().flat_map(|b| std::iter::once(&b.bytes).chain(&b.proxy))
    }

    fn of(doc: &Document) -> Self {
        Self {
            art: Self::art(doc).map(Arc::downgrade).collect(),
            pixels: Self::pixels(doc).map(Arc::downgrade).collect(),
            swatches: vectorcraft_doc::Shared::downgrade(&doc.swatches),
            swatch_groups: vectorcraft_doc::Shared::downgrade(&doc.swatch_groups),
            unknown: vectorcraft_doc::Shared::downgrade(&doc.unknown),
            open_fills_hidden: doc.hides_open_fills(),
            fonts: vectorcraft_text::layout_inputs(),
        }
    }

    /// Does `doc` hold what the tile was drawn from?
    fn current(&self, doc: &Document) -> bool {
        self.fonts == vectorcraft_text::layout_inputs()
            && self.open_fills_hidden == doc.hides_open_fills()
            && std::ptr::eq(self.swatches.as_ptr(), &*doc.swatches)
            && std::ptr::eq(self.swatch_groups.as_ptr(), &*doc.swatch_groups)
            && std::ptr::eq(self.unknown.as_ptr(), &*doc.unknown)
            && self.art.iter().map(Weak::as_ptr).eq(Self::art(doc).map(Arc::as_ptr))
            && self.pixels.iter().map(Weak::as_ptr).eq(Self::pixels(doc).map(Arc::as_ptr))
    }
}

struct TileEntry {
    brush_plate: Option<vectorcraft_doc::BrushPlate>,
    art: Vec<Arc<Node>>,
    /// `None` for art that shows only itself.
    deps: Option<Deps>,
    /// The placed files that the tile shows without having them read
    /// ([`crate::placed_document::with_unread`]): it is drawn again once one is read, or can be tried
    /// again ([`crate::placed_document::out_of_date`]).
    unread: crate::placed_document::Unread,
    /// [`crate::placed_document::tile_reads`] when the draw of the tile began.
    reads: crate::placed_document::TileReads,
    /// The color settings the tile was drawn through, held weakly as [`Deps`] holds its values.
    cms: Weak<Cms>,
    params: (Rect, TileType, Overlap),
    sx: f64,
    sy: f64,
    pixmap: Arc<Pixmap>,
    /// The images in the art that failed to decode while the tile was drawn: each frame that draws
    /// from the tile counts them again ([`crate::paint::DecodeFailures::count_again`]). The tile is
    /// drawn again when there is more room for them ([`crate::paint::DecodeFailures::has_more_room`]).
    failed: crate::paint::DecodeFailures,
    uncut_strokes: u64,
    /// The brush strokes cut at the limit while the tile was drawn: each frame that draws from the
    /// tile counts them again ([`add_brush_cuts`]).
    brush_cuts: u64,
    /// Whether a trimmed stroke fell back to keeping its lobes while drawing the tile.
    lobe_fallback: bool,
    rasterize_band_fallbacks: u64,
    /// Whether the tile's Rasterize images depended on the frame's band work. Such a tile is reused
    /// only in a pass that holds its charge.
    band_work_fallback: bool,
    /// Pixels planned for Rasterize bands in this tile and in the tiles its art shows.
    band_pixels: BandPixels,
    /// Complete admission footprint for nested placements, relative to the placement ancestry it drew in.
    placements: PlacementCharge,
    contours: ContourCounts,
    /// Whether an image in the art failed to draw while the tile was drawn: each frame that draws
    /// from the tile counts it again ([`images_left_out`]).
    image_left_out: bool,
    /// Whether drawing 3D effects at Low quality ([`RenderOptions::three_d_draft`]) can change the
    /// tile ([`draft_can_change`]). A tile drawn at stored quality that it cannot change is shown in
    /// draft frames too.
    draft_sensitive: bool,
    /// Whether leaving out template layers and guides can change the tile ([`view_can_change`]). A
    /// tile it cannot change serves every view.
    view_sensitive: bool,
    editor_marks: bool,
    nesting: Nesting,
    /// Whether the tile was drawn in an evaluation that requires whole geometry effects, with none in
    /// it left incomplete ([`vectorcraft_effects::try_whole_effects`]). Such an evaluation uses no
    /// other kept tile.
    whole_effects: bool,
}

/// A renderer kept for tiles that are inside no other.
#[derive(Default)]
struct KeptRenderer {
    renderer: Option<Box<Renderer>>,
    /// The stamp of the last tile. A renderer made anew after a panic counts on from it, so that
    /// `starts` and the first stamp of a render still drawing hold for that one too.
    stamp: u64,
    /// The stamps of the first tile of each of the last three renders that drew any, latest first.
    starts: [u64; 3],
}

impl KeptRenderer {
    /// The stamp of the next tile.
    fn next(&self) -> u64 {
        self.stamp + 1
    }

    /// Take the renderer to draw a tile with it.
    fn take(&mut self) -> Box<Renderer> {
        self.renderer.take().unwrap_or_else(|| {
            let mut r = tile_renderer();
            r.stamp = self.stamp;
            r
        })
    }

    /// Keep `r`, taken with [`Self::take`], for the next tile.
    fn put_back(&mut self, r: Box<Renderer>) {
        self.stamp = r.stamp;
        self.renderer = Some(r);
    }

    /// End the frames that the tiles of one render started, from stamp `first` on. What the tiles of
    /// this render and of the three before it that drew any used stays, however many tiles each
    /// drew. Without a tile since `first`, what the last ones used stays.
    fn end_render(&mut self, first: u64) {
        let Some(r) = self.renderer.as_mut().filter(|r| r.stamp >= first) else { return };
        let [last, before, oldest] = self.starts;
        self.starts = [first, last, before];
        r.end_frames_since(oldest);
    }
}

/// Drop this thread's tiles and the renderers kept for them, with the art of the patterns they drew. Nothing changes
/// while a tile draws.
pub(crate) fn release() {
    CACHE.with(|c| {
        if let Ok(mut c) = c.try_borrow_mut()
            && c.depth == 0
        {
            (c.page.renderer, c.swatches.renderer) = (None, None);
            c.tiles.iter_mut().for_each(FrameCache::clear);
        }
    });
}

/// A new renderer for tiles.
fn tile_renderer() -> Box<Renderer> {
    let mut r = Renderer::new();
    r.threads = 0;
    Box::new(r)
}

struct PatternCache {
    /// Per ink ([`Ink`] as index), each within [`lru::PATTERN_BUDGET`], least recently used first out.
    tiles: [FrameCache<TileKey, TileEntry>; 5],
    /// For the tiles that renders paint with.
    page: KeptRenderer,
    /// For swatches ([`pattern_swatch`]), which are drawn outside a render: drawing many of them
    /// leaves what is kept for the page's tiles alone.
    swatches: KeptRenderer,
    depth: u32,
    /// During a render, tracks whether any tile depends on the frame's band work.
    frame_has_fallbacks: Option<bool>,
    /// The plug-in revision ([`crate::effects::plugin_revision`]) the tiles were last checked
    /// against (see [`PatternCache::check_plugins`]).
    plugin_revision: u64,
    /// The stroke trimming key when the tiles were last checked
    /// (see [`PatternCache::check_plugins`]).
    trim_key: u64,
}

impl Default for PatternCache {
    fn default() -> Self {
        Self {
            tiles: std::array::from_fn(|_| FrameCache::new(lru::PATTERN_BUDGET, usize::MAX)),
            page: KeptRenderer::default(),
            swatches: KeptRenderer::default(),
            depth: 0,
            frame_has_fallbacks: None,
            plugin_revision: 0,
            trim_key: 0,
        }
    }
}

impl PatternCache {
    /// The renderer kept for swatches when `swatch`, else for the tiles of renders.
    fn kept(&mut self, swatch: bool) -> &mut KeptRenderer {
        if swatch { &mut self.swatches } else { &mut self.page }
    }

    /// When a plug-in has been installed or removed since the last check, drop the tiles whose art
    /// can draw differently with it: art with a plug-in effect, art that holds a placed document,
    /// and art that shows symbols or patterns ([`crate::fx::Reads::plugins_can_change`]). When
    /// the stroke trimming key changed ([`crate::effects::stroke::trim_key`]),
    /// drop every tile.
    fn check_plugins(&mut self) {
        let key = crate::effects::stroke::trim_key();
        if key != self.trim_key {
            self.trim_key = key;
            self.tiles.iter_mut().for_each(FrameCache::clear);
        }
        let revision = crate::effects::plugin_revision();
        if revision == self.plugin_revision {
            return;
        }
        self.plugin_revision = revision;
        for tiles in &mut self.tiles {
            tiles.retain(|e| !e.art.iter().any(|a| crate::fx::Reads::of(a).plugins_can_change()));
        }
    }
}

thread_local! {
    static CACHE: RefCell<PatternCache> = RefCell::new(PatternCache::default());
    static IMAGES_LEFT_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static STRICT_NESTING_FAILURES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The deepest pattern painted since the current [`with_nesting`] began: the number of tiles it
    /// is inside, its own included.
    static DEEPEST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// How many tiles [`rasterize`] drew on this thread, nested ones included.
    #[cfg(test)]
    static DRAWN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many times a paint uses a cached tile on this thread.
    #[cfg(test)]
    static HITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many objects [`draft_can_change`] and [`view_can_change`] have looked at on this thread.
    #[cfg(test)]
    static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many band fallbacks the most recent tile draw reports.
    #[cfg(test)]
    static LAST_DRAW_FALLBACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many pattern tiles drawn on this thread so far left out an image of their art: opacity-mask
/// art compares the count before and after it draws ([`Renderer::mask_values`]).
pub(crate) fn images_left_out() -> u64 {
    IMAGES_LEFT_OUT.with(std::cell::Cell::get)
}

/// How many times on this thread a render requiring complete outlines hit the pattern
/// nesting limit. Edits compare the count before and after rendering to detect patterns drawn in
/// one paint.
pub fn strict_pattern_nesting_failures() -> u64 {
    STRICT_NESTING_FAILURES.with(std::cell::Cell::get)
}

/// Restore the count of [`images_left_out`] before a discarded draw.
pub(crate) fn restore_images_left_out(count: u64) {
    IMAGES_LEFT_OUT.set(count);
}

/// How deep the patterns in a drawing go: the pattern tiles it was drawn inside, and the most that
/// lie one inside another in it. It holds a pattern that is painted in one paint when the two
/// together pass [`MAX_TILE_DEPTH`].
#[derive(Clone, Copy, Default)]
pub(crate) struct Nesting {
    at: u32,
    levels: u32,
}

impl Nesting {
    /// Whether the drawing holds a pattern painted in one paint for its depth.
    fn cut(self) -> bool {
        self.at + self.levels > MAX_TILE_DEPTH
    }

    /// Whether the same art drawn inside `depth` tiles shows the same patterns as tiles.
    pub(crate) fn serves(self, depth: u32) -> bool {
        if self.cut() { depth == self.at } else { depth + self.levels <= MAX_TILE_DEPTH }
    }

    /// The nesting of a drawing made of this one and `other`, both drawn inside the same tiles.
    pub(crate) fn union(self, other: Self) -> Self {
        Self { at: self.at, levels: self.levels.max(other.levels) }
    }

    /// Count the patterns of a kept drawing in the [`with_nesting`] around its use.
    pub(crate) fn note(self) {
        note_levels(self.levels);
    }
}

/// Count `levels` patterns painted one inside another here, the first in the current art. In a
/// render requiring complete outlines, going past [`MAX_TILE_DEPTH`] counts as a failure
/// ([`strict_pattern_nesting_failures`]).
fn note_levels(levels: u32) {
    let reached = tile_depth() + levels;
    DEEPEST.set(DEEPEST.get().max(reached));
    if reached > MAX_TILE_DEPTH && vectorcraft_effects::requires_complete_outlines() {
        STRICT_NESTING_FAILURES.with(|n| n.set(n.get().wrapping_add(1)));
    }
}

/// Run `draw`, and tell how deep the patterns it painted go.
pub(crate) fn with_nesting<T>(draw: impl FnOnce() -> T) -> (T, Nesting) {
    let at = tile_depth();
    let outer = DEEPEST.replace(at);
    let out = draw();
    let reached = DEEPEST.get();
    DEEPEST.set(outer.max(reached));
    (out, Nesting { at, levels: reached - at })
}

fn same_art(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Arc::ptr_eq(x, y))
}

/// Can drawing 3D effects at Low quality ([`RenderOptions::three_d_draft`]) change what `art`
/// draws in the document of `symbols`? It can when it holds a 3D effect or a plug-in effect (whose
/// painted pieces can name a pattern), shows a symbol, a brush, placed document art or inline
/// graphics, has an opacity mask whose art can change, or is filled or stroked (characters included)
/// with a pattern that can change. The one paint of a pattern nested past [`MAX_TILE_DEPTH`] does not
/// change. The answers for the patterns it shows are kept with `symbols` ([`ArtAnswers`]).
pub(crate) fn draft_can_change(symbols: &SymbolBoxes, art: &[Arc<Node>]) -> bool {
    let answers = art_answers(symbols);
    draft_can_change_in(symbols.document(), art, 0, &mut answers.draft.borrow_mut())
}

/// The answers of [`draft_can_change`] for patterns, by name and by how many patterns are around each.
type DraftAnswers = HashMap<(String, u32), bool>;

/// The answers of [`draft_can_change`] and [`view_can_change`] for the symbols and patterns of a
/// document. Clones share them.
#[derive(Clone, Default)]
struct ArtAnswers {
    draft: Rc<RefCell<DraftAnswers>>,
    view: Rc<RefCell<ViewAnswers>>,
}

/// The name that symbol boxes keep [`ArtAnswers`] under ([`SymbolBoxes::kept`]).
const ART_ANSWERS: &str = "pattern art answers";

/// The [`ArtAnswers`] that `symbols` keep.
fn art_answers(symbols: &SymbolBoxes) -> Rc<ArtAnswers> {
    symbols.kept(ART_ANSWERS, "", ArtAnswers::default)
}

/// [`draft_can_change`] for art `depth` patterns deep, with the answers for the patterns already
/// looked at in `seen`, so that each is walked once.
fn draft_can_change_in(doc: &Document, art: &[Arc<Node>], depth: u32, seen: &mut DraftAnswers) -> bool {
    use crate::effects;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{AppearanceItem, NodeKind};
    let pattern_can = |name: &str, seen: &mut DraftAnswers| {
        if depth >= MAX_TILE_DEPTH {
            return false;
        }
        if let Some(&can) = seen.get(&(name.to_string(), depth)) {
            return can;
        }
        let can = doc.pattern(name).is_some_and(|p| draft_can_change_in(doc, &p.art, depth + 1, seen));
        seen.insert((name.to_string(), depth), can);
        can
    };
    art.iter().any(|a| {
        let mut can = false;
        a.walk(&mut |c| {
            if can {
                return;
            }
            #[cfg(test)]
            LOOKED_AT.set(LOOKED_AT.get() + 1);
            can = effects::has_revolve(c) || effects::has_solid(c) || effects::has_plugin_effect(c);
            can |= c.extras().mask.as_deref().is_some_and(|m| draft_can_change_in(doc, std::slice::from_ref(&m.art), depth, seen));
            let mut paints: Vec<&Paint> = c.appearance.items.iter().map(AppearanceItem::paint).collect();
            match &c.kind {
                NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => can = true,
                NodeKind::Text(t) => {
                    can |= t.runs.iter().any(|r| r.inline.is_some());
                    paints.extend(t.runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]));
                }
                _ => {}
            }
            can |= c.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some()));
            for paint in paints {
                if let Paint::Pattern { pattern, .. } = paint
                    && !can
                {
                    can = pattern_can(pattern, seen);
                }
            }
        });
        can
    })
}

/// Hash what pattern `def`'s tiling is drawn from, as the tile cache checks it: its name, the number
/// of tile objects, the addresses of its art and stand-in art, its tile, tile type and overlap.
pub(crate) fn hash_tiling(def: &PatternDef, h: &mut impl Hasher) {
    def.name.hash(h);
    def.art.len().hash(h);
    def.color_roots().for_each(|a| (Arc::as_ptr(a) as usize).hash(h));
    [def.tile.x0, def.tile.y0, def.tile.x1, def.tile.y1].map(f64::to_bits).hash(h);
    std::mem::discriminant(&def.tile_type).hash(h);
    if let TileType::BrickByRow { offset } | TileType::BrickByColumn { offset } = def.tile_type {
        offset.to_bits().hash(h);
    }
    (def.overlap.right_in_front, def.overlap.bottom_in_front).hash(h);
}

/// Rasterize `region` (pattern space) of the infinite tiling into a `w`×`h` pixmap, colours as
/// `ink` paints them. When it draws Rasterize images in bands, `band_pixels` is what the enclosing
/// pass has charged for bands. Returns the pixmap, whether an image is left out, whether the tile
/// holds editor marks, its contour gradients' counts, the band pixels it plans and the draws it counts as repeats.
fn rasterize(
    r: &mut Renderer,
    f: &Frame,
    def: &PatternDef,
    (region, size): (Rect, (u16, u16)),
    images: TileImages,
    band_pixels: Option<BandPixels>,
    mask_art_depth: usize,
) -> (Pixmap, bool, bool, ContourCounts, BandPixels, BTreeSet<u64>) {
    let marks = std::cell::Cell::new(false);
    let tile = TileDraw {
        ink: f.ink,
        plates: f.plates,
        symbols: Some(f.symbols),
        unseparated: f.unseparated,
        bitmap_source: f.bitmap_source,
        mask_source: f.mask_source,
        overprint_preview: crate::proof::overprints(f.opts),
        mask_art_depth,
        brush_plate: f.brush_plate,
        neutral_marks: f.neutral_editor_marks,
        editor_reference: f.editor_reference,
        editor_probe: f.editor_probe,
        blending_editor_marks: f.blending_editor_marks,
        editor_marks: f.plates.and_then(crate::proof::PlateLut::separation_proof).map(|_| &marks),
        band_pixels,
        coverage_opacity: f.opts.coverage_opacity,
        coverage_bands: f.opts.coverage_bands,
        made_art: f.opts.made_art,
        leaves_out: leaves_out(f.opts),
    };
    #[cfg(test)]
    let before = crate::rasterize_band_fallbacks();
    let (image, left_out, band_pixels, repeats) = rasterize_as(r, f.doc, def, (region, size, true), tile, images, |r, ctx| r.finish(ctx, r.raster));
    #[cfg(test)]
    LAST_DRAW_FALLBACKS.set(crate::rasterize_band_fallbacks().wrapping_sub(before));
    #[cfg(test)]
    if tests::REPORT_LOBE_FALLBACK.take() {
        note_lobe_fallback();
    }
    #[cfg(test)]
    if tests::REPORT_BRUSH_CUT.take() {
        add_brush_cuts(1);
    }
    (image, left_out, marks.get(), r.stats.contours(), band_pixels, repeats)
}

#[derive(Default)]
struct TileDraw<'a> {
    ink: Ink,
    plates: Option<&'a crate::proof::PlateLut>,
    /// The boxes of the frame the tile is made for, whose [`ArtAnswers`] the tile's own boxes share. They
    /// are of the document the tile draws.
    symbols: Option<&'a SymbolBoxes<'a>>,
    unseparated: Option<&'a SymbolBoxes<'a>>,
    bitmap_source: Option<&'a SymbolBoxes<'a>>,
    mask_source: Option<&'a SymbolBoxes<'a>>,
    overprint_preview: bool,
    mask_art_depth: usize,
    brush_plate: Option<&'a vectorcraft_doc::BrushPlate>,
    neutral_marks: bool,
    editor_reference: u8,
    editor_probe: Option<u8>,
    blending_editor_marks: bool,
    editor_marks: Option<&'a std::cell::Cell<bool>>,
    /// What the enclosing pass has charged for Rasterize bands, when the tile draws in bands.
    band_pixels: Option<BandPixels>,
    /// Draw positive art opacity at full strength.
    coverage_opacity: bool,
    /// Plan Rasterize bands as a coverage draw does ([`RenderOptions::coverage_bands`]).
    coverage_bands: bool,
    /// The most art of live objects and effects that the tile draws ([`RenderOptions::made_art`]).
    made_art: Option<u64>,
    /// The template layers and guides left out ([`leaves_out`]).
    leaves_out: (bool, bool, bool),
}

/// What a frame drawn with `opts` leaves out of its art, its pattern tiles included:
/// [`RenderOptions::skip_templates`], [`RenderOptions::hide_templates`] and
/// [`RenderOptions::hide_guides`]. The first leaves out what the other two do, so it sets them too.
fn leaves_out(opts: &RenderOptions) -> (bool, bool, bool) {
    let skip = opts.skip_templates;
    (skip, skip || opts.hide_templates, skip || opts.hide_guides)
}

/// Can what a frame leaves out ([`leaves_out`]) change what `art` draws in the document of `symbols`?
/// It can when the art holds a template layer, a layer with Preview off or Dim Images on, a guide, or a
/// colorized image that shows its white pixels clear on screen, itself or in its opacity masks and the
/// symbols and patterns it shows. Placed documents, brush art, inline graphics and the art that 3D and
/// plug-in effects show are not looked into: they count as if they held one. The answers for the
/// symbols and patterns it shows are kept with `symbols` ([`ArtAnswers`]).
fn view_can_change(symbols: &SymbolBoxes, art: &[Arc<Node>]) -> bool {
    let doc = symbols.document();
    let answers = art_answers(symbols);
    let kept = |(kind, name): (ArtKind, &str)| answers.view.borrow().get(&kind).and_then(|k| k.get(name).copied());
    own_view_can_change(art, &mut |shown| {
        if let Some(known) = kept(shown) {
            return known;
        }
        let found = vectorcraft_doc::search_shown(shown, kept, |(kind, name), shows| {
            let art = match kind {
                ArtKind::Symbol => symbols.symbol(name).map(|s| std::slice::from_ref(&s.art)),
                ArtKind::Pattern => doc.pattern(name).map(|p| p.art.as_slice()),
            };
            let mut show = |shown| {
                shows.push(shown);
                false
            };
            art.is_some_and(|art| own_view_can_change(art, &mut show))
        });
        let mut kept = answers.view.borrow_mut();
        for (&(kind, name), &can) in &found {
            kept.entry(kind).or_default().insert(name.to_string(), can);
        }
        found.get(&shown).is_some_and(|can| *can)
    })
}

/// The art of a symbol or of a pattern, which can have the same name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ArtKind {
    Symbol,
    Pattern,
}

/// The answers of [`view_can_change`] for symbols and patterns, by name.
type ViewAnswers = HashMap<ArtKind, HashMap<String, bool>>;

/// [`view_can_change`] for `art` and its opacity masks. `show` gets the name of each symbol and pattern
/// the art shows, once each, until something in the art can change it. `show` returns whether the art of
/// that name can.
fn own_view_can_change<'a>(art: &'a [Arc<Node>], show: &mut dyn FnMut((ArtKind, &'a str)) -> bool) -> bool {
    use crate::effects;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{AppearanceItem, NodeKind};
    let mut listed = HashSet::new();
    let mut show_once = |shown: (ArtKind, &'a str)| listed.insert(shown) && show(shown);
    let mut left: Vec<&'a Node> = art.iter().map(|a| &**a).collect();
    while let Some(n) = left.pop() {
        #[cfg(test)]
        LOOKED_AT.set(LOOKED_AT.get() + 1);
        let mut paints: Vec<&Paint> = n.appearance.items.iter().map(AppearanceItem::paint).collect();
        let mut shown = None;
        let own = match &n.kind {
            NodeKind::Layer { template, preview, dim_images, .. } => *template || !*preview || dim_images.is_some(),
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } | NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => {
                paints.extend(t.runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]));
                paints.extend(t.type_path_appearance().into_iter().flat_map(|a| a.items.iter().map(AppearanceItem::paint)));
                t.runs.iter().any(|r| r.inline.is_some())
                    || t.type_path_appearance().is_some_and(|a| a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some())))
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                paints.extend(n.extras().symbol_overrides.iter().flat_map(|o| [&o.fill, &o.stroke]).flatten());
                paints.extend(n.extras().repeater_color.as_deref());
                shown = Some(symbol.as_str());
                false
            }
            _ => false,
        };
        let shows_art = |n: &Node| effects::has_revolve(n) || effects::has_solid(n) || effects::has_plugin_effect(n);
        if own
            || n.extras().colorize_clear_on_screen
            || shows_art(n)
            || n.type_path_shape().is_some_and(|path| shows_art(&path))
            || n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some()))
            || shown.is_some_and(|symbol| show_once((ArtKind::Symbol, symbol)))
        {
            return true;
        }
        for paint in paints {
            if let Paint::Pattern { pattern, .. } = paint
                && show_once((ArtKind::Pattern, pattern.as_str()))
            {
                return true;
            }
        }
        left.extend(n.extras().mask.as_deref().map(|m| &*m.art));
        left.extend(n.children().into_iter().flatten().map(|c| &**c));
    }
    false
}

/// How a tile's images are drawn: (marked when undecoded, smoothed ([`RenderOptions::image_smoothing`]),
/// image masks kept hard, Low-quality 3D).
type TileImages = (bool, (bool, bool), bool, bool);

/// [`rasterize`] of `region` into `size` pixels, with the pixels taken from the context by
/// `finish`. Returns them, whether an image is left out, the band pixels the tile plans and its repeated draws.
fn rasterize_as<T>(
    r: &mut Renderer,
    doc: &Document,
    def: &PatternDef,
    (region, size, exact_pans): (Rect, (u16, u16), bool),
    tile: TileDraw<'_>,
    (mark_undecoded_images, (smooth_images, smooth_shrunk_images), hard_image_masks, three_d_draft): TileImages,
    finish: impl FnOnce(&mut Renderer, &mut RenderContext) -> T,
) -> (T, bool, BandPixels, BTreeSet<u64>) {
    #[cfg(test)]
    DRAWN.with(|n| n.set(n.get() + 1));
    let (w, h) = (size.0.max(1), size.1.max(1));
    let mut ctx = crate::single_threaded_context(w, h);
    let view = Affine::scale_non_uniform(w as f64 / region.width().max(1e-9), h as f64 / region.height().max(1e-9))
        * Affine::translate(-region.origin().to_vec2());
    let proof = tile.plates.and_then(crate::proof::PlateLut::separation_proof);
    let opts = RenderOptions {
        mark_undecoded_images,
        smooth_images,
        smooth_shrunk_images,
        hard_image_masks,
        three_d_draft,
        rasterize_bands: tile.band_pixels.is_some(),
        coverage_opacity: tile.coverage_opacity,
        coverage_bands: tile.coverage_bands,
        made_art: tile.made_art,
        overprint_preview: tile.overprint_preview,
        proof: proof.cloned(),
        skip_templates: tile.leaves_out.0 || proof.is_some(),
        hide_templates: tile.leaves_out.1,
        hide_guides: tile.leaves_out.2,
        ..Default::default()
    };
    r.draft_three_d(three_d_draft);
    r.image_left_out = Some(false);
    let pattern_images_left_out = images_left_out();
    r.check_plugins(doc);
    r.check_symbols(doc);
    let symbols = doc
        .symbol_boxes()
        .quick()
        .with_darkened_files(tile.mask_art_depth == 0 && crate::proof::overprints(&opts))
        .with_brush_plate(tile.brush_plate.is_some_and(|plate| !plate.is_postscript()))
        .with_brush_check(vectorcraft_brush::is_brush);
    if let Some(around) = tile.symbols {
        symbols.kept(ART_ANSWERS, "", || ArtAnswers::clone(&art_answers(around)));
    }
    for a in &def.art {
        crate::placed_document::read_reshaped_files(&symbols, a);
    }
    // Each tile pass gets fresh symbol and image-stack allowances, including both planes of a
    // swatch. Its bands share the enclosing pass's band pixels.
    r.stats.restore_contours(ContourCounts::default());
    // Standalone tiles start a frame; nested tiles borrow the enclosing placement allowance.
    let _placements = crate::placed_document::ExpansionFrame::begin();
    r.begin_frame();
    r.mask_art_depth = tile.mask_art_depth;
    r.band_pixels = tile.band_pixels.unwrap_or_default();
    let px_rect = Rect::new(0.0, 0.0, w as f64, h as f64);
    // A tile drawn for a proof that preserves the colors' numbers shows its images through that
    // proof too.
    let kept_lut = tile.plates.is_none().then(|| crate::proof::ink_plate_lut(tile.ink, doc)).flatten();
    let plates = tile.plates.or(kept_lut.as_deref());
    let hidden_inputs = Frame::hidden_inputs(&opts);
    // Tile instances keep their source IDs. Reuse one lookup across all offsets of the tile.
    let source = tile.unseparated.and_then(|symbols| symbols.document().pattern(&def.name)).map(|p| crate::frame::SourceArt::members(&p.art));
    let ((), band_pixels) = r.record_band_pixels(|r| {
        for o in def.offsets_covering(region) {
            let v = view * def.instance_xf(o);
            let frame = Frame {
                mt: false,
                exact_pans,
                patch: None,
                neutral_editor_marks: tile.neutral_marks,
                editor_reference: tile.editor_reference,
                unseparated_art: source.as_ref().map(|source| source as &dyn crate::frame::SourceNodes),
                editor_marks: tile.editor_marks,
                unseparated: tile.unseparated,
                bitmap_source: tile.bitmap_source,
                mask_source: tile.mask_source,
                brush_plate: tile.brush_plate,
                blended_editor_marks: None,
                editor_probe: tile.editor_probe,
                blending_editor_marks: tile.blending_editor_marks,
                doc,
                symbols: &symbols,
                view: v,
                visible: v.inverse().transform_rect_bbox(px_rect),
                px: 1.0 / v.determinant().abs().sqrt().max(1e-12),
                coarser: 1.0,
                opts: &opts,
                hidden_inputs,
                ink: tile.ink,
                output: v,
                plates,
            };
            for a in &def.art {
                r.draw_arc(&mut ctx, &frame, a);
            }
        }
    });
    let repeats = r.band_pixels.repeated_draws(&band_pixels);
    let pixels = finish(r, &mut ctx);
    r.mask_art_depth = 0;
    r.frame_placed_composite_proofs.clear();
    // Tiles skip the standard frame-end sweep.
    r.brushes.sweep(r.stamp);
    (pixels, r.image_left_out.take().unwrap_or(false) || images_left_out() > pattern_images_left_out, band_pixels, repeats)
}

/// Draws a tile without art in `r`, for tests of what the renderer keeps between tiles.
#[cfg(test)]
pub(crate) fn draw_blank_tile(r: &mut Renderer, doc: &Document) {
    let at = (Rect::new(0.0, 0.0, 8.0, 8.0), (8, 8), true);
    rasterize_as(r, doc, &PatternDef::new("Blank", Vec::new()), at, TileDraw::default(), (false, (false, false), false, false), |_, _| ());
}

/// How many tiles this thread has drawn, nested ones included.
#[cfg(test)]
pub(crate) fn tiles_drawn() -> u64 {
    DRAWN.get()
}

/// How many pattern tiles this thread is drawing, one inside another.
pub(crate) fn tile_depth() -> u32 {
    CACHE.with(|c| c.borrow().depth)
}

/// Run `f` with an off-screen renderer. Tiles inside no other share one renderer, and swatches
/// another. A tile inside another has a renderer of its own, so that what it draws around a pattern
/// nested past [`MAX_TILE_DEPTH`] (effect images, shadows, sampled art) is not used where that
/// pattern can be drawn as tiles.
fn with_tile_renderer<T>(f: impl FnOnce(&mut Renderer) -> T) -> T {
    // The shared renderer can hold art drawn with an incomplete outline or geometry effect.
    let keep = !vectorcraft_effects::requires_complete_outlines()
        && !vectorcraft_effects::requires_whole_effects()
        && !vectorcraft_effects::render_allowance::is_active();
    let (mut r, swatch) = CACHE.with(|c| {
        let mut c = c.borrow_mut();
        // Outside a render, no [`TileFrame`] is open.
        let swatch = c.frame_has_fallbacks.is_none();
        let r = if keep && c.depth == 0 { c.kept(swatch).take() } else { tile_renderer() };
        c.depth += 1;
        (r, swatch)
    });
    let first = r.stamp + 1;
    // Restores the depth even if `f` panics and the panic is caught (the renderer is then dropped).
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            CACHE.with(|c| c.borrow_mut().depth -= 1);
        }
    }
    let guard = Restore;
    let left_out = crate::made_art_left_out();
    let out = f(&mut r);
    drop(guard);
    // Art made without what a tile left out is not kept for the tiles that draw all of it.
    let keep = keep && crate::made_art_left_out() == left_out;
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if keep && c.depth == 0 {
            let kept = c.kept(swatch);
            kept.put_back(r);
            // The tiles of a render end with it ([`TileFrame`]).
            if swatch {
                kept.end_render(first);
            }
        }
    });
    out
}

/// The scope of one render for the tiles it draws. Nested renders keep the tiles whose Rasterize
/// images depended on the frame's band work, and the outermost render drops them when it ends. It
/// then also ends the frames that its tiles started in the kept renderer ([`KeptRenderer`]), so that
/// what one tile made stays for the render's other tiles and ink planes, and old art is let go.
///
/// Holds the stamp of the first of those frames for the outermost render, `None` for a nested one.
pub(crate) struct TileFrame(Option<u64>);

impl TileFrame {
    pub(crate) fn begin() -> Self {
        Self(CACHE.with(|c| {
            let mut c = c.borrow_mut();
            let outer = c.frame_has_fallbacks.is_none();
            c.frame_has_fallbacks.get_or_insert(false);
            outer.then(|| c.page.next())
        }))
    }
}

impl Drop for TileFrame {
    fn drop(&mut self) {
        if let Some(first) = self.0 {
            CACHE.with(|c| {
                let mut c = c.borrow_mut();
                c.page.end_render(first);
                if c.frame_has_fallbacks.take() == Some(true) {
                    for tiles in &mut c.tiles {
                        tiles.retain(|entry| !entry.band_work_fallback);
                    }
                }
            });
        }
    }
}

/// Set the gray that stands for a pattern `f` has no color for. `false`, with no paint set, on a
/// separation's plate, where gray is the plate's own ink and the printed plate leaves it out.
fn set_placeholder(ctx: &mut RenderContext, f: &Frame) -> bool {
    if f.brush_plate.is_some() {
        return false;
    }
    ctx.set_paint(f.editor_paint([128, 128, 128, 255]));
    true
}

/// The paint that stands in for the tiles of `def`, nested past [`MAX_TILE_DEPTH`], in frame `f`
/// ([`PatternDef::stand_in_paint`]).
pub(crate) fn stand_in(def: &PatternDef, f: &Frame) -> Option<StandIn> {
    let brushes = vectorcraft_brush::BrushLookup::default();
    def.stand_in_paint(f.brush_plate.is_some(), &|st| brushes.stroke(f.doc, st).is_some())
}

/// Set the one paint of a pattern nested past [`MAX_TILE_DEPTH`]: its [`stand_in`], or else its
/// [placeholder](set_placeholder). `false`, with no paint set, when it paints nothing. The tile
/// around it is an image of its own, so a blend mode has nothing to blend with there.
fn set_stand_in(ctx: &mut RenderContext, def: &PatternDef, f: &Frame) -> bool {
    note_levels(1);
    let Some(found) = stand_in(def, f) else { return set_placeholder(ctx, f) };
    let vectorcraft_color::Paint::Solid { color, .. } = found.paint else { return false };
    ctx.set_paint(f.ink.color(&color, if f.opts.coverage_opacity { 1.0 } else { found.opacity }));
    true
}

/// Set a pattern paint on `ctx` for frame `f`. Record the tile's contour fallbacks, band pixels, and
/// whether fitting it can depend on the frame size. Return `false` for empty art, a placement that
/// has no inverse on its own or in the frame, or a missing pattern on a separation's plate
/// ([`set_placeholder`]).
pub(crate) fn set_pattern_paint(ctx: &mut RenderContext, name: &str, xf: Affine, f: &Frame, r: &mut Renderer) -> bool {
    let (doc, ink) = (f.doc, f.ink);
    let Some(def) = doc.pattern(name) else { return set_placeholder(ctx, f) };
    if def.art.is_empty() || !xf.inverse().is_finite() {
        return false;
    }
    let depth = tile_depth();
    if def.nests_too_deep(xf, depth) {
        return set_stand_in(ctx, def, f);
    }
    let (pw, ph) = def.period();
    let scale = raster_scale(*ctx.transform() * xf, (pw, ph));
    let params = (def.tile, def.tile_type, def.overlap);
    let plate_generation = f.plates.map(|plates| plates.generation);
    let rasterize_bands = crate::fx::draws_in_bands(f.opts);
    let mask_art_depth = r.mask_art_depth;
    let view = leaves_out(f.opts);
    // `cut` is the tiles around this one, for a tile that holds a pattern nested past the limit.
    let key_for = |draft: bool, (bitmap_depth, cut): (Option<u8>, Option<u32>), view: (bool, bool, bool)| {
        (
            name.to_string(),
            (scale.0.to_bits(), scale.1.to_bits()),
            ink,
            std::mem::discriminant(&doc.color_mode),
            (
                f.opts.mark_undecoded_images,
                f.opts.image_smoothing(),
                f.opts.hard_image_masks,
                draft,
                rasterize_bands,
                (f.opts.coverage_opacity, f.opts.coverage_bands),
                crate::proof::overprints(f.opts).then_some((doc.setup.discard_white_overprint, mask_art_depth > 0)),
                f.mask_source.is_some(),
                doc.raster_effects_ppi.to_bits(),
            ),
            plate_generation,
            (f.neutral_editor_marks, f.editor_reference),
            f.editor_probe.map(|value| (value, f.blending_editor_marks)),
            (bitmap_depth, cut),
            view,
        )
    };
    let cms = vectorcraft_color::cms::active();
    // A normal tile can hide an outline failure, and a strict tile can omit partial outlines.
    let keep = !vectorcraft_effects::requires_complete_outlines() && !vectorcraft_effects::render_allowance::is_active();
    let whole_effects = vectorcraft_effects::requires_whole_effects();
    let charged = &r.band_pixels;
    let placement_state = r.placed_expanded.snapshot();
    let current = |e: &TileEntry| {
        (e.whole_effects || !whole_effects)
            && e.brush_plate.as_ref() == f.brush_plate
            && e.params == params
            && same_art(&e.art, &def.art)
            && std::ptr::eq(e.cms.as_ptr(), Arc::as_ptr(&cms))
            && e.nesting.serves(depth)
            && e.deps.as_ref().is_none_or(|d| d.current(doc))
            && !crate::placed_document::out_of_date(&e.unread, e.reads)
            && !e.failed.has_more_room()
    };
    // The band pixels of a kept tile, whether or not the pass has room for them.
    let kept_charge = |key: &TileKey| {
        if !keep {
            return None;
        }
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.check_plugins();
            let tiles = &mut c.tiles[ink.index()];
            let t = tiles.tick();
            tiles.get(key, t).filter(|e| current(e)).map(|e| e.band_pixels.clone())
        })
    };
    // `any_view`: only a tile that what a frame leaves out does not change.
    let lookup = |key: &TileKey, any_view: bool| {
        if !keep {
            return None;
        }
        // In a coverage pass, a kept coverage tile stands for the live tile that is kept now, or else for
        // one that the live pass drew.
        let live = (rasterize_bands && charged.in_coverage_pass() && f.opts.plans_coverage()).then(|| {
            let mut key = key.clone();
            key.4.5 = (false, false);
            kept_charge(&key).unwrap_or_else(|| charged.live_pass())
        });
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.check_plugins();
            let tiles = &mut c.tiles[ink.index()];
            let t = tiles.tick();
            tiles
                .get(key, t)
                .filter(|e| !(any_view && e.view_sensitive) && current(e) && placement_state.admits_footprint(&e.placements))
                .map(|e| (e, live.map_or_else(|| e.band_pixels.clone(), |live| e.band_pixels.standing_for(&live))))
                .filter(|(e, band_pixels)| if e.band_work_fallback { charged.holds(band_pixels) } else { charged.admits(band_pixels) })
                .map(|(e, band_pixels)| {
                    // A tile that shows this one shows its files.
                    crate::placed_document::note_all_unread(&e.unread);
                    (
                        e.pixmap.clone(),
                        e.sx,
                        e.sy,
                        (e.failed.clone(), e.contours, e.rasterize_band_fallbacks, e.band_work_fallback, band_pixels, e.uncut_strokes, e.brush_cuts),
                        e.image_left_out,
                        e.draft_sensitive,
                        e.editor_marks,
                        e.lobe_fallback,
                        e.nesting,
                        e.placements.clone(),
                    )
                })
        })
    };
    // The tile with all its bands when they fit, else the one this pass has drawn without some.
    let bitmap_depth = charged.bitmap_depth();
    // The tile kept for every view when leaving templates and guides out does not change it, else the
    // one drawn for this view.
    let in_view = |draft: bool, kept_as: (Option<u8>, Option<u32>)| {
        let leaves_out_some = view != Default::default();
        lookup(&key_for(draft, kept_as, Default::default()), leaves_out_some)
            .or_else(|| if leaves_out_some { lookup(&key_for(draft, kept_as, view), false) } else { None })
    };
    let find = |draft: bool| {
        [None, Some(depth)]
            .into_iter()
            .find_map(|cut| in_view(draft, (None, cut)).or_else(|| if rasterize_bands { in_view(draft, (Some(bitmap_depth), cut)) } else { None }))
    };
    // A tile drawn at stored quality that Low-quality 3D cannot change is shown in draft frames too;
    // only the others are drawn and kept apart for them.
    let still = find(false);
    let hit = if f.opts.three_d_draft && still.as_ref().is_none_or(|h| h.5) { find(true) } else { still };
    let keep_marks = |editor_marks| {
        // The tile can contain blend groups of its own, even in a Normal outer frame.
        if editor_marks && let Some(marks) = f.blended_editor_marks {
            marks.set(true);
        }
        if editor_marks && let Some(marks) = f.editor_marks {
            marks.set(true);
        }
    };
    let kept = |r: &mut Renderer, (pm, sx, sy, work, image_left_out, _, editor_marks, lobe_fallback, nesting, placements): TileHit| {
        #[cfg(test)]
        HITS.set(HITS.get() + 1);
        let (failed, contours, band_fallbacks, band_work_fallback, band_pixels, uncut, brush_cuts) = work;
        r.stats.add_contours(contours);
        r.replay_band_pixels(&band_pixels);
        r.placed_expanded.replay_footprint(&placements);
        keep_marks(editor_marks);
        failed.count_again();
        add_uncut_strokes(uncut);
        add_brush_cuts(brush_cuts);
        if lobe_fallback {
            note_lobe_fallback();
        }
        nesting.note();
        crate::fx::add_rasterize_band_fallbacks(band_fallbacks);
        crate::fx::note_band_work_fallback(band_work_fallback);
        if image_left_out {
            IMAGES_LEFT_OUT.with(|n| n.set(n.get().saturating_add(1)));
        }
        (pm, sx, sy)
    };
    let (pm, sx, sy) = match hit {
        Some(hit) => kept(r, hit),
        None => {
            let draft_sensitive = draft_can_change(f.symbols, &def.art);
            let images = (f.opts.mark_undecoded_images, f.opts.image_smoothing(), f.opts.hard_image_masks, f.opts.three_d_draft && draft_sensitive);
            let (w, h) = def.raster_size(scale);
            let (before, raster_room) = (crate::paint::decode_failures(), crate::images::RasterRoom::start());
            let (uncut_before, cuts_before) = (uncut_strokes(), vectorcraft_brush::strokes_cut());
            let band_fallbacks = crate::rasterize_band_fallbacks();
            let work_fallbacks = crate::fx::band_work_fallbacks();
            let placement_visits = placement_expansion_visits();
            let measured_replays = crate::placed_document::measured_placement_replays();
            let refused_placements = refused_placed_expansions();
            let (previews, reads) = (crate::placed_document::stand_ins(), crate::placed_document::tile_reads());
            let made_left_out = crate::made_art_left_out();
            let view_sensitive = view_can_change(f.symbols, &def.art);
            let kept_view = if view_sensitive { view } else { Default::default() };
            let tile_id = {
                let mut key = key_for(false, (None, None), kept_view);
                key.4.5 = (false, false);
                let mut h = std::hash::DefaultHasher::new();
                key.hash(&mut h);
                hash_tiling(def, &mut h);
                TileId { art: h.finish(), coverage: f.opts.plans_coverage() }
            };
            // The charge of the tile kept in the other opacity mode.
            let other_mode = |kept_as: (Option<u8>, Option<u32>)| {
                let mut key = key_for(images.3, kept_as, kept_view);
                key.4.5 = charged.other_mode(key.4.5);
                kept_charge(&key)
            };
            let in_coverage_pass = rasterize_bands && charged.in_coverage_pass();
            // The one that this draw repeats, or else any that can hold Rasterize images it repeats.
            let any_kept = [(None, None), (Some(bitmap_depth), None), (None, Some(depth)), (Some(bitmap_depth), Some(depth))];
            let other = in_coverage_pass.then(|| any_kept.into_iter().filter_map(other_mode)).and_then(|kept| {
                let kept: Vec<_> = kept.collect();
                let at = kept.iter().position(|other| charged.repeats_tile(tile_id, other)).unwrap_or(0);
                kept.into_iter().nth(at)
            });
            let charged =
                rasterize_bands.then(|| other.as_ref().map_or_else(|| r.band_pixels.clone(), |other| r.band_pixels.tile_start(tile_id, other)));
            let ((((pm, image_left_out, editor_marks, contours, band_pixels, repeats), nesting), lobe_fallback), unread) =
                crate::placed_document::with_unread(|| {
                    with_lobe_fallback(|| {
                        with_nesting(|| {
                            note_levels(1);
                            with_tile_renderer(|r| rasterize(r, f, def, (Rect::new(0.0, 0.0, pw, ph), (w, h)), images, charged, mask_art_depth))
                        })
                    })
                });
            keep_marks(editor_marks);
            r.stats.add_contours(contours);
            // A tile is drawn by another renderer; the enclosing page must also know
            // whether its pixels depend on the frame's remaining placement allowance.
            let placements_refused = refused_placed_expansions() != refused_placements;
            r.stats.view_sized += usize::from(placements_refused);
            let placements = (!placements_refused && crate::placed_document::measured_placement_replays() == measured_replays)
                .then(|| r.placed_expanded.snapshot().footprint(&placement_state, placement_expansion_visits().wrapping_sub(placement_visits)))
                .flatten();
            let band_work_fallback = crate::fx::band_work_fallbacks() != work_fallbacks;
            let kept_as = (band_work_fallback.then_some(bitmap_depth), nesting.cut().then_some(depth));
            let key = key_for(images.3, kept_as, kept_view);
            let other =
                if in_coverage_pass && tile_id.coverage { other_mode(kept_as).or(other).or_else(|| Some(r.band_pixels.live_pass())) } else { other };
            let band_pixels = r.charge_tile_draw(band_pixels, tile_id, band_work_fallback, other.as_ref(), &repeats);
            let failed = crate::paint::DecodeFailures::since(before).in_raster(raster_room);
            if image_left_out {
                IMAGES_LEFT_OUT.with(|n| n.set(n.get().saturating_add(1)));
            }
            let pm = Arc::new(pm);
            let (sx, sy) = (w as f64 / pw, h as f64 / ph);
            let deps = crate::fx::Reads::of_all(def.art.iter().map(|a| &**a)).any().then(|| Deps::of(doc));
            // A cancelled export drew part of the tile, which is not kept for later frames. A tile
            // whose Rasterize images depended on the band work left in the frame is kept only until
            // this render ends. A tile that shows a preview while its file is read is not kept, and
            // neither is one that left out art past its limit or cannot replay its placement work.
            let previewed = crate::placed_document::stand_ins() != previews;
            let incomplete = crate::made_art_left_out() != made_left_out;
            r.made_art_omitted |= incomplete;
            CACHE.with(|c| {
                if !keep || previewed || incomplete || vectorcraft_doc::cancel::is_cancelled() {
                    return;
                }
                let Some(mut placements) = placements else { return };
                let mut c = c.borrow_mut();
                if band_work_fallback {
                    let Some(has_fallbacks) = &mut c.frame_has_fallbacks else { return };
                    *has_fallbacks = true;
                }
                let tiles = &mut c.tiles[ink.index()];
                let listed: usize = unread.keys().map(|key| size_of::<(String, bool)>() + key.len()).sum();
                let (t, bytes) = (tiles.tick(), size_of::<TileEntry>() + listed + placements.bytes() + w as usize * h as usize * 4);
                // The complete image is shared by all matching fills of this
                // tile. Its first draw paid the nested placement footprint;
                // later cache hits in this frame need not pay it again.
                placements.share_tile();
                let entry = TileEntry {
                    brush_plate: f.brush_plate.cloned(),
                    art: def.art.clone(),
                    deps,
                    unread,
                    reads,
                    cms: Arc::downgrade(&cms),
                    params,
                    sx,
                    sy,
                    pixmap: pm.clone(),
                    failed,
                    uncut_strokes: uncut_strokes().wrapping_sub(uncut_before),
                    brush_cuts: vectorcraft_brush::strokes_cut().wrapping_sub(cuts_before),
                    lobe_fallback,
                    rasterize_band_fallbacks: crate::rasterize_band_fallbacks().wrapping_sub(band_fallbacks),
                    band_work_fallback,
                    band_pixels,
                    placements,
                    contours,
                    image_left_out,
                    draft_sensitive,
                    view_sensitive,
                    editor_marks,
                    nesting,
                    whole_effects: whole_effects && !vectorcraft_effects::whole_effects_failed(),
                };
                tiles.insert(key, entry, bytes, t);
            });
            (pm, sx, sy)
        }
    };
    let xf = near_placement(*ctx.transform(), xf, (pw, ph), (sx, sy));
    let smooth = f.opts.smooth_images || f.opts.smooth_shrunk_images;
    let Some(sized_by_frame) = set_tile_paint(ctx, pm, xf, (sx, sy), smooth) else { return false };
    r.stats.view_sized += usize::from(sized_by_frame);
    true
}

/// The farthest, in the tile's pixels, that a tiling is painted from where its placement puts it. The
/// painter finds a pixel of the tile in `f32`, which holds a position to 1/128 pixel up to there.
const MAX_NEAR_PX: f64 = 65_536.0;

/// Placement `xf` of a tiling with period (`w`, `h`), drawn at `sx` × `sy` pixels a pattern unit
/// under `view`, moved by whole periods to the frame's corner when it is farther from there than
/// [`MAX_NEAR_PX`]. The tiles stay where they are, and the painter's positions in them stay exact.
fn near_placement(view: Affine, xf: Affine, (w, h): (f64, f64), (sx, sy): (f64, f64)) -> Affine {
    let corner = (view * xf).inverse() * Point::ZERO;
    if (corner.x * sx).abs().max((corner.y * sy).abs()) <= MAX_NEAR_PX {
        return xf;
    }
    let near = xf * Affine::translate(((corner.x / w).floor() * w, (corner.y / h).floor() * h));
    if near.is_finite() { near } else { xf }
}

/// Set tile `pm` as `ctx`'s repeating paint at `scale` pixels per pattern unit with transform `xf`.
/// Without `smooth`, the tile's own pixels are drawn with hard edges.
/// Return whether fitting the tile can depend on frame size, or `None` if the placement has no inverse in the frame.
fn set_tile_paint(ctx: &mut RenderContext, pm: Arc<Pixmap>, xf: Affine, scale: (f64, f64), smooth: bool) -> Option<bool> {
    let repeat::Fitted { pixmap, xf, x_extend, y_extend, sized_by_frame } =
        repeat::fit(*ctx.transform(), pm, xf, scale, (ctx.width(), ctx.height()))?;
    let quality = if smooth { ImageQuality::Medium } else { ImageQuality::Low };
    let sampler = ImageSampler { x_extend, y_extend, quality, alpha: 1.0 };
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pixmap), sampler });
    ctx.set_paint_transform(xf);
    Some(sized_by_frame)
}

/// A swatch thumbnail of pattern `name`: the tiling around the tile, fitted into `size`². In a
/// document the page draws through ink planes (a CMYK document), the swatch is drawn through them
/// too, so its colors match the page's as the canvas shows it without a proof
/// ([`RenderOptions::for_preview`]); translucent art is shown on no paper.
pub fn render_pattern_swatch(doc: &Document, name: &str, size: u32) -> Option<Rendered> {
    pattern_swatch(doc, name, size)
}

/// [`render_pattern_swatch`] with the pixels in words of four bytes, as
/// [`Renderer::render_words`] returns them.
pub fn render_pattern_swatch_words(doc: &Document, name: &str, size: u32) -> Option<Rendered<Vec<u32>>> {
    pattern_swatch(doc, name, size)
}

fn pattern_swatch<P: FramePixels>(doc: &Document, name: &str, size: u32) -> Option<Rendered<P>> {
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let def = doc.pattern(name)?;
    let (w, h) = (def.width(), def.height());
    let side = w.max(h);
    let region = Rect::from_center_size((w / 2.0, h / 2.0), (side, side));
    let px = size.clamp(1, 1024) as u16;
    let at = (region, (px, px), true);
    let images = (false, (true, false), true, false);
    let opts = RenderOptions::for_preview();
    let tile = |ink| TileDraw { ink, brush_plate: doc.brush_plate.as_ref(), ..Default::default() };
    crate::contour::begin_frame();
    // A document the page draws through ink planes ([`Renderer::blends_in_cmyk`]) shows its
    // swatches through them too, so a swatch has the colors its pattern has on the page.
    let pixels = if Renderer::blends_in_cmyk(doc, &opts) {
        let (cmy, k, rich) = with_tile_renderer(|r| {
            let mut plane = |ink| rasterize_as(r, doc, def, at, tile(ink), images, <Vec<u8> as FramePixels>::finish).0;
            let (cmy, k) = (plane(Ink::Cmy), plane(Ink::K));
            let covers = crate::ink::needs_black_coverage(&opts) && crate::ink::holds_pure_black(&cmy, &k);
            let rich = if covers { crate::ink::black_coverage(&plane(Ink::BlackCoverage)) } else { Vec::new() };
            (cmy, k, rich)
        });
        crate::ink::compose_as(&cmy, &k, &rich, &opts, 0).0
    } else {
        let ink = if opts.rich_black { Ink::RichBlack } else { Ink::Display };
        with_tile_renderer(|r| rasterize_as(r, doc, def, at, tile(ink), images, P::finish)).0
    };
    Some(Rendered { width: px as u32, height: px as u32, pixels })
}

impl Renderer {
    /// Dimmed pattern-editing preview copies at `offsets`.
    fn draw_dimmed_pattern_copies(&mut self, ctx: &mut RenderContext, f: &Frame, dim: f32, offsets: &[Vec2], children: &[Arc<Node>]) {
        if offsets.is_empty() {
            return;
        }
        let comp = crate::group::Composite { opacity: dim, ..Default::default() };
        self.group(ctx, f, comp, &mut |r, c, fr| {
            for o in offsets {
                let moved = Affine::translate(*o);
                let frame = Frame { exact_pans: true, view: fr.view * moved, visible: fr.visible - *o, output: fr.output * moved, ..*fr };
                for a in children {
                    r.draw_arc(c, &frame, a);
                }
            }
        });
    }

    /// Pattern editing mode: draw the tile layer, its dimmed copies and the tile edge instead of
    /// the document. Returns false when not in pattern editing mode.
    pub(crate) fn draw_pattern_edit(&mut self, ctx: &mut RenderContext, f: &Frame) -> bool {
        let Some(pe) = &f.doc.pattern_edit else { return false };
        let Some(layer) = f.doc.layers.iter().find(|l| l.id == pe.layer) else { return false };
        let Some(def) = f.doc.pattern(&pe.pattern) else { return false };
        // The tile's art: the layer's ruler guides are not part of it.
        let children: Vec<Arc<Node>> = layer.children().into_iter().flatten().filter(|c| !c.is_ruler_guide()).cloned().collect();
        if layer.visible && !children.is_empty() {
            let dim = (def.dim_copies / 100.0).clamp(0.0, 1.0);
            let (before, after) = def.preview_offsets_dimmed_sides();
            self.draw_dimmed_pattern_copies(ctx, f, dim, &before, &children);
            // The tile and its copies share the art's raster cache, so each draws at its own pixel phase.
            let frame = Frame { exact_pans: true, ..*f };
            self.draw_arc(ctx, &frame, layer);
            self.draw_dimmed_pattern_copies(ctx, f, dim, &after, &children);
        } else {
            self.draw_arc(ctx, f, layer);
        }
        // The tile edge and swatch bounds are editing aids: exports and thumbnails leave them out,
        // as they do guides (#3261).
        if f.opts.skip_templates {
            return true;
        }
        let [r, g, b] = f.opts.tile_edge;
        if def.show_tile_edge {
            self.hairline(ctx, f, &def.tile.to_path(0.1), [r, g, b, 255]);
        }
        if def.show_swatch_bounds {
            let mut bounds = def.swatch_bounds().to_path(0.1);
            bounds.apply_affine(f.view);
            ctx.set_transform(Affine::IDENTITY);
            ctx.set_stroke(vello_cpu::kurbo::Stroke::new(1.0).with_dashes(0.0, [4.0, 3.0]));
            ctx.set_paint(f.editor_paint([r, g, b, 255]));
            ctx.stroke_path(&bounds);
        }
        true
    }
}

#[cfg(test)]
mod tests;
