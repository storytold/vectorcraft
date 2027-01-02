use std::borrow::Cow;
use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};

use vectorcraft_color::{BlendMode as Blend, Paint};

use super::options::{AntiAlias, RenderOptions};
use super::threads::single_threaded_context;
use super::{
    Affine, Arc, BezPath, Document, FillRule, HashMap, Ink, Node, NodeKind, Pixmap, Rect, RenderContext, StrokeLayer, SymbolBoxes, TextObject,
    TypeAntiAlias, fx, kurbo, live,
};

/// Hasher for pointer-keyed caches: a multiply-xorshift (SipHash showed up in frame profiles).
#[derive(Default, Clone, Copy)]
pub(crate) struct PtrHasher(pub(crate) u64);

impl std::hash::Hasher for PtrHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ *b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn write_u64(&mut self, n: u64) {
        let x = (self.0 ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = x ^ (x >> 29);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

pub(crate) type PtrMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<PtrHasher>>;

/// Source node, effect slot, ink plane, neutral editor marks, Bitmap ink passes and whether Rasterize
/// bands are planned for coverage.
pub(crate) type RasterKey = (usize, usize, Ink, bool, bool, bool);

/// The key of a cached stroke outline: ([`Renderer::stroke_owner`] of what owns the stroke, the
/// stroke's place in it, width bits, tolerance level).
pub(crate) type StrokeKey = (usize, usize, u64, i32);

/// A plain stroke on an immutable live-effect path. The exact width and tolerance, cap, join,
/// miter and curve fitting mode distinguish the outlines this path can draw.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct EffectStrokeKey {
    pub(crate) geometry: usize,
    pub(crate) width: u64,
    pub(crate) tolerance: u64,
    pub(crate) cap: vectorcraft_doc::LineCap,
    pub(crate) join: vectorcraft_doc::LineJoin,
    pub(crate) miter: u64,
    pub(crate) fine: bool,
    pub(crate) trim: u64,
}

/// What the [`StrokeKey`] of the latest outline of an object's stroke is found under once the
/// object has changed: (the object's id, the stroke's place in its appearance items, width bits,
/// tolerance level).
pub(crate) type MovedKey = (u64, usize, u64, i32);

/// A stroke expanded to a fill outline: (owning node, outline, last frame used, the region a frame
/// must lie in to draw the outline, when the outline leaves out the segments far from that region,
/// `None` when it has every segment, and whether the outline was made along a line of the node's
/// own path, the one [`Node::stroke_path`] makes, so that the line can be made again from the
/// node and its stroke).
pub(crate) struct StrokeEntry {
    pub(crate) node: Arc<Node>,
    pub(crate) outline: Arc<BezPath>,
    pub(crate) stamp: u64,
    pub(crate) crop: Option<Rect>,
    pub(crate) own: bool,
}

/// The slices of a stroke whose gradient runs along or across it, each with its paint and bounds.
pub(crate) type Slices = Arc<Vec<(BezPath, vectorcraft_color::Paint, Rect)>>;

/// The key of cached [`Slices`]: ([`Renderer::stroke_owner`] of the stroke's object, stroke layer
/// address, tolerance level, hash of the stops with two spot inks printed over each other
/// ([`Frame::spot_mixes`]) and of whether they are cut as inks, or 0 without them).
pub(crate) type SliceKey = (usize, usize, i32, u64);

/// What the [`SliceKey`] of the latest slices of an object's stroke is found under once the object
/// has changed: (the object's id, the stroke's place in its appearance items, tolerance level, the
/// key's hash).
pub(crate) type MovedSliceKey = (u64, usize, i32, u64);

/// [`Slices`] cached for a stroke: (owning node, the node whose path and stroke the slices were
/// made from, either the owning node or an earlier copy of it that the owning node is moved from,
/// the slices, the offset they are drawn moved by, the fill rule they were made with, whether they
/// were made along the path [`Node::stroke_path`] makes from that node, last frame used).
pub(crate) struct SliceEntry {
    pub(crate) node: Arc<Node>,
    pub(crate) made: Arc<Node>,
    pub(crate) slices: Slices,
    pub(crate) by: kurbo::Vec2,
    pub(crate) rule: FillRule,
    pub(crate) own: bool,
    pub(crate) stamp: u64,
}

/// Cached per-node geometry, keyed by `Arc` identity. Structural sharing means an unchanged node
/// keeps its allocation across edits, so a pointer match (with the Arc kept alive here so the
/// address can't be reused) is an exact cache hit — no invalidation logic needed.
pub(crate) struct GeomEntry {
    pub(crate) node: Arc<Node>,
    pub(crate) bounds: Option<Rect>,
    pub(crate) path: Option<Arc<BezPath>>,
    /// The bits of the raster effects resolution ([`Document::raster_ppi`]) `bounds` was measured at.
    pub(crate) raster_ppi: u64,
    /// The most that strokes drawn wider at any zoom can paint past `bounds`, in output pixels, two
    /// of them included (`Renderer::hairlines_of`), once measured.
    pub(crate) hairlines: Option<f64>,
    /// The bits of a frame's points per output pixel and `bounds` grown by what the strokes drawn
    /// wider at that zoom paint past them (`Renderer::with_widened_strokes`), once measured.
    pub(crate) widened: Option<(u64, Rect)>,
    pub(crate) stamp: u64,
}

/// A clipping path (kept alive so its address can't be reused), the region it clips to, whether a
/// trimmed stroke fell back to keeping its lobes, whether it holds type, and the sizes its type
/// was laid out with.
pub(crate) type ClipEntry = (Arc<Node>, Option<Arc<(BezPath, FillRule)>>, bool, bool, InlineSizes);

/// The art is held weakly so its address cannot be reused. The entry also holds the clip region,
/// whether a trimmed stroke fell back to keeping its lobes, the sizes its type was laid out with, the
/// edge smoothing it was drawn with, and the grids of the members drawn on one of their own.
pub(crate) type SnappedClipEntry = (std::sync::Weak<Node>, Option<Arc<(BezPath, FillRule)>>, bool, InlineSizes, AntiAlias, MemberGrids);

/// The address of some art and the bits of the coefficients of the view it is drawn through.
pub(crate) type ArtInView = (usize, [u64; 6]);

/// The address of some art, the bits of the view's linear coefficients, and the fractional
/// translation in steps of 2^-30 pixels. Views offset by whole pixels share a type grid.
pub(crate) type ArtInTypeGrid = (usize, [u64; 4], [i64; 2]);

/// The view and edge smoothing that the type of members of a group is drawn with, for those drawn in a
/// raster of their own whose view or edge smoothing differs from the group's, or in the image of a
/// Rasterize effect of their own.
pub(crate) type MemberGrids = std::collections::HashMap<ArtInTypeGrid, (Affine, AntiAlias)>;

/// Each view and edge smoothing that draws the letters of a placed Rasterize image, and the places it
/// draws them in ([`crate::Renderer::placed_type_grids`]).
pub(crate) type PlacedGrids = Vec<((Affine, AntiAlias), Vec<Affine>)>;

/// Type (kept alive), the type that its Rasterize image is made of, and the places that Transform effects
/// put the image in.
pub(crate) type PlacedType = (Arc<Node>, Arc<Node>, PlacedGrids);

/// What draws the type of the members of a group on pixels of its own.
#[derive(Default)]
pub(crate) struct FoundGrids<'a, 'f> {
    /// The frame that draws the group, to find `placed` in. `None` leaves those out.
    pub(crate) frame: Option<&'a Frame<'f>>,
    /// The edge smoothing of the pixels that the members being looked at are drawn on, when it is known.
    pub(crate) anti_alias: Option<AntiAlias>,
    pub(crate) grids: MemberGrids,
    /// The members whose Rasterize image Transform effects place, by address. Their grids are in
    /// `grids` too, under the type that the image is made of.
    pub(crate) placed: HashMap<usize, PlacedType>,
}

/// The [`ArtInView`] of `n` drawn through `view`.
pub(crate) fn art_in_view(n: &Arc<Node>, view: Affine) -> ArtInView {
    (Arc::as_ptr(n) as usize, view.as_coeffs().map(f64::to_bits))
}

/// The [`ArtInTypeGrid`] of `n` drawn through `view`.
pub(crate) fn art_in_type_grid(n: &Arc<Node>, view: Affine) -> ArtInTypeGrid {
    let (linear, phase) = type_grid(view);
    (Arc::as_ptr(n) as usize, linear.map(f64::to_bits), phase)
}

/// The linear coefficients of `view`, and its [`type_phase`]: views with equal ones put type on the
/// same whole pixels.
pub(crate) fn type_grid(view: Affine) -> ([f64; 4], [i64; 2]) {
    let [a, b, c, d, _, _] = view.as_coeffs();
    ([a, b, c, d], type_phase(view))
}

/// Where `view` puts the document's origin between whole pixels, in steps of 2^-30 pixels.
fn type_phase(view: Affine) -> [i64; 2] {
    const STEPS: i64 = 1 << 30;
    let part = |v: f64| ((v - v.floor()) * STEPS as f64).round() as i64 % STEPS;
    let at = view.translation();
    [part(at.x), part(at.y)]
}

/// The names of the symbols that the inline graphics in some art show, each once, with the bounds
/// of their art in the document. Type is laid out around those bounds.
#[derive(Clone, Default)]
pub(crate) struct InlineSizes(Box<[(String, Option<Rect>)]>);

impl InlineSizes {
    /// Those of the type in `art` of `doc`.
    pub(crate) fn of(doc: &Document, art: &Node) -> Self {
        Self::collect(doc, [art], false)
    }

    /// Those of the type in all of `art`, including its opacity masks.
    pub(crate) fn of_all<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>) -> Self {
        Self::collect(doc, art, true)
    }

    fn collect<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>, masks: bool) -> Self {
        let mut names: Vec<&str> = vec![];
        for node in art {
            let mut find = |n: &'a Node| {
                if let NodeKind::Text(t) = &n.kind {
                    names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str()));
                }
            };
            if masks {
                vectorcraft_doc::swatches::walk_with_masks(node, &mut find);
            } else {
                node.walk(&mut find);
            }
        }
        if names.is_empty() {
            return Self::default();
        }
        names.sort_unstable();
        names.dedup();
        let inline_bounds = doc.inline_bounds();
        Self(names.into_iter().map(|name| (name.to_owned(), inline_bounds.bounds(name))).collect())
    }

    /// Whether the art holds no inline graphic.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the symbols have the same bounds in `doc`.
    pub(crate) fn hold_in(&self, doc: &Document) -> bool {
        if self.is_empty() {
            return true;
        }
        let inline_bounds = doc.inline_bounds();
        self.0.iter().all(|(name, bounds)| inline_bounds.bounds(name) == *bounds)
    }

    /// The bytes held on the heap.
    pub(crate) fn bytes(&self) -> usize {
        size_of_val(&*self.0) + self.0.iter().map(|(name, _)| name.capacity()).sum::<usize>()
    }
}

/// A clipping path (kept alive) and what it paints: its background, fills and strokes ([`Node::clip_paint`]).
pub(crate) type ClipPaintEntry = (Arc<Node>, Option<Arc<Node>>, Option<Arc<Node>>, Option<Arc<Node>>);

/// A layer (kept alive) whose evaluated art was measured, the painted boxes of each piece in that art,
/// and what the measure took from the counts of brush art.
pub(crate) type PiecesEntry = (Arc<Node>, Arc<[Vec<Rect>]>, (crate::fx::LiveBrushes, Option<crate::encode::BrushesTaken>));

/// An object with effects (kept alive), the art drawn for it ([`Renderer::fx_art`]), and, when that
/// art can be made from evaluated live objects (`fx::evaluates_live`) or from type, symbol art or
/// colors shaded through the color settings (`fx::reads_outside`), the inputs it was made with
/// ([`live::Found`]). The last field records warnings from making the art and
/// the pattern tiles in it.
pub(crate) type FxArtEntry = (Arc<Node>, Arc<Node>, Option<live::Found>, FxArtWarnings);

#[derive(Clone, Default)]
pub(crate) struct FxArtWarnings {
    pub(crate) lobes: bool,
    pub(crate) export: crate::paint::DrawWarnings,
    /// The pattern tiles painted to make the art (Vector Halftone's dots).
    pub(crate) nesting: crate::pattern::Nesting,
}

/// What symbol art placed by [`Renderer::placed_art`] or [`Renderer::sliced_art`] is kept under:
/// the art's address, the bits of the transform's coefficients, the bits of what its strokes scale
/// by (`None` when they keep their weights), and the stain ([`stain_bits`]).
pub(crate) type PlacedKey = (usize, [u64; 6], Option<u64>, [u32; 6]);

/// Symbol art placed by [`Renderer::placed_art`] or [`Renderer::sliced_art`].
pub(crate) struct PlacedEntry {
    /// The symbol's art, held weakly: the reference keeps the art's allocation, so no other art can
    /// get its address while the entry exists, and does not keep the art's content.
    pub(crate) art: std::sync::Weak<Node>,
    /// The art placed, or `None` for art placed again in every frame ([`depends_on_document`]).
    pub(crate) placed: Option<Arc<Node>>,
    /// The layout inputs ([`vectorcraft_text::layout_inputs`]) the art was placed with, when it
    /// holds type: the art is placed again when the fonts or the hyphenation exceptions change.
    pub(crate) fonts: Option<u64>,
    /// How the art was placed through 9-slice guides ([`Renderer::sliced_art`]), or `None` for art
    /// placed by the transform alone ([`Renderer::placed_art`]). An entry is used only by the
    /// function that made it.
    pub(crate) slice: Option<PlacedSlice>,
    /// The paints that stain the art ([`StainPaints::of`]), which a full stain gives it with their
    /// swatches.
    pub(crate) stains: StainPaints<Paint>,
}

/// The paints that a symbol instance stains its art with. Stains of one color can link to different
/// swatches, and two stains can look the same on a plate.
#[derive(Clone, PartialEq)]
pub(crate) struct StainPaints<P> {
    /// The instance's fill.
    own: Option<P>,
    /// Its fill before the visible plates changed it, which brushed strokes in the art keep.
    before_plates: Option<P>,
}

impl<'a> StainPaints<&'a Paint> {
    /// The paints that `inst` stains its art with, none for art without an instance.
    pub(crate) fn of(inst: Option<&'a Node>) -> Self {
        Self {
            own: inst.and_then(|i| vectorcraft_brush::stain(i).and(i.appearance.fill())).map(|fill| &fill.paint),
            before_plates: inst.and_then(|i| i.extras().plate_stain.as_deref()),
        }
    }

    pub(crate) fn cloned(&self) -> StainPaints<Paint> {
        StainPaints { own: self.own.cloned(), before_plates: self.before_plates.cloned() }
    }
}

impl StainPaints<Paint> {
    pub(crate) fn as_ref(&self) -> StainPaints<&Paint> {
        StainPaints { own: self.own.as_ref(), before_plates: self.before_plates.as_ref() }
    }
}

/// What symbol art kept by [`Renderer::sliced_art`] was placed with.
#[derive(Clone)]
pub(crate) struct PlacedSlice {
    /// The 9-slice map: the art is placed again through any other.
    pub(crate) map: vectorcraft_doc::NineSliceMap,
    /// The most objects placing the art could make ([`vectorcraft_doc::NineSliceMap::most_placed`]).
    pub(crate) most: u64,
    /// The document's inputs when the art shows pattern, symbol or brush art
    /// ([`fx::Reads::shows_definitions`]). An object that crosses a guide is placed as one piece
    /// when the tile of a pattern it is painted with draws a symbol, and otherwise in clip groups
    /// for the cells, so the art is placed again when the patterns change
    /// ([`fx::DocInputs::same_patterns`]).
    pub(crate) patterns: Option<Arc<fx::DocInputs>>,
}

/// Type drawn with an anti-aliasing method other than Sharp, as [`Renderer::draw_type_edges`] drew
/// it offscreen on the pixels of the output ([`Frame::output`]).
pub(crate) struct TypeEdgeEntry {
    /// A copy of the type's object: the kept pixels are used only for an object equal to it.
    pub(crate) node: Node,
    /// The output's zoom and rotation ([`fx::linear_key`]).
    pub(crate) linear: [u64; 4],
    /// The method, the edge threshold, the frame's edge smoothing, whether the frame composites
    /// precisely, and the opacity folded into the paints.
    pub(crate) settings: (TypeAntiAlias, Option<u8>, AntiAlias, bool, u32),
    /// What the type read from the document and the color settings ([`Renderer::raster_inputs`]).
    pub(crate) inputs: fx::Inputs,
    /// The output's offset: in a frame whose offset differs from it by whole pixels, the pixels are
    /// placed moved by them.
    pub(crate) shift: kurbo::Vec2,
    /// The output pixel at the image's top-left corner.
    pub(crate) origin: (f64, f64),
    /// Whether a trimmed stroke fell back to keeping its lobes while drawing these pixels.
    pub(crate) lobe_fallback: bool,
    /// The pattern tiles in these pixels.
    pub(crate) nesting: crate::pattern::Nesting,
    pub(crate) image: Arc<Pixmap>,
    /// The made art that each reuse of these pixels counts again ([`Renderer::made_art`]).
    pub(crate) made: u64,
    /// The contour gradients that each reuse of these pixels counts again.
    pub(crate) contours: crate::contour::ContourCounts,
    /// Export warnings that each reuse of these pixels reports.
    pub(crate) warnings: crate::paint::DrawWarnings,
    /// Source pixels planned for the Rasterize bands of the pattern tiles in these pixels.
    pub(crate) band_pixels: fx::BandPixels,
}

pub(crate) use vectorcraft_doc::MAX_INLINE_DEPTH;

/// Set once a missing inline symbol has been logged (it would log every frame otherwise).
pub(crate) static MISSING_INLINE_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub drawn: usize,
    pub culled: usize,
    /// How many times the frame looked up or measured the cull bounds of an object
    /// (`Renderer::bounds_with_patch`).
    pub(crate) bounds_looked_up: usize,
    /// Contour gradients drawn with their first stop when rasterization could not proceed.
    /// A raster drawn at reduced resolution does not add to this count.
    pub contour_fallbacks: usize,
    /// Contour gradients drawn at a lower resolution than the view's to fit the cell or work limit.
    /// Thin parts may be missing. A frame that draws them from a kept raster counts them too.
    /// A draft ([`Self::drafted`]) does not add to this count.
    pub contour_reduced: usize,
    /// How many times the frame's symbol boxes measured symbol art ([`SymbolBoxes::art_measured`]):
    /// the art boxes of symbols and how far the effects in their art paint past it. Pattern tiles
    /// and placed documents measure with symbol boxes of their own, which are not counted.
    pub symbol_art: usize,
    /// The drop shadows, outer glows and filtered contents the frame drew from rasters made before
    /// their object moved, or made over such rasters ([`RenderOptions::interacting`]), and those it
    /// drew at a drag's lower resolution ([`Self::previewed`]) or as a draft ([`Self::drafted`]).
    pub moved: usize,
    /// The contour gradients the frame sampled with fewer cells during an interaction, or drew
    /// with their first stop when sampling exceeded the draft work limit
    /// ([`RenderOptions::interacting`]). [`Self::moved`] counts them too, so no raster made over
    /// one is kept for a still frame.
    pub drafted: usize,
    /// The filtered contents, shadows and glows the frame filtered at a drag's lower resolution
    /// ([`RenderOptions::dragging`]). [`Self::moved`] counts them too, and counts alone a raster a
    /// drag's earlier frame kept that this frame draws again.
    pub previewed: usize,
    /// What the frame drew in a way that depends on the frame's size: effect rasters and filter
    /// layers cropped to it or made at a lower resolution, blending groups drawn as layers past its
    /// offscreen budget, gradient meshes drawn quad by quad past the mesh buffer, contour gradients
    /// with larger cells because the view shows more than one picture holds or takes too long to
    /// sample, patterns squeezed so far that a large frame draws their tiles averaged down, and every
    /// filter layer drawn on a single-threaded context: on a single-threaded renderer, or offscreen
    /// in a group or an effect's raster. A part of the frame rendered on its own can draw that art
    /// with other pixels than the whole frame does.
    pub view_sized: usize,
    bounded_view_sized: usize,
    view_sized_bounds: Option<Rect>,
    /// The worker threads the frame's rasterizer was made with; 0 when the calling thread rasterized it.
    /// A web build has none, whatever [`crate::Renderer::threads`] holds.
    pub threads: u16,
    /// How many threads composed the frame from its two ink planes, in a CMYK document that shows
    /// transparency; 0 for other frames.
    pub ink_threads: usize,
    /// The type objects the frame drew offscreen with an anti-aliasing method other than Sharp
    /// ([`Renderer::draw_type_edges`]). Type drawn from the pixels an earlier frame kept is not
    /// counted.
    pub type_edges: usize,
    /// The art of 3D effects (Revolve, Extrude & Bevel, Inflate, Rotate) this renderer made for the
    /// objects it draws or measures itself (`Renderer::bounds_of`), and for the members of the groups
    /// and layers it evaluated, whose effects reshape that art, since its last frame
    /// began: none it found kept, and none made by measures without a renderer (the free bounds
    /// functions), which this renderer doesn't see. A view that measured what changed through the
    /// renderer ([`crate::Renderer::changed`]) made the art then, and draws it with none made.
    pub three_d_built: usize,
    /// The images of stacks of colorized images on one pixel grid ([`crate::Renderer::stack_of`])
    /// the frame drew each on its own, the art below showing between them, because making the
    /// stack's pixels was past the frame's budget for it: a frame drawn after makes them.
    pub stacks_deferred: usize,
    pub micros: u64,
}

impl FrameStats {
    /// A conservative enclosure in the frame's output pixels, when every view-sized operation has
    /// a known bound. `None` leaves the choice to render the whole frame.
    pub fn view_sized_bounds(&self) -> Option<Rect> {
        self.view_sized_bounds.filter(|_| self.bounded_view_sized == self.view_sized)
    }
}

impl super::Renderer {
    /// Records an operation bounded by its own output clip. A nested effect can affect more than
    /// its own clip once an ancestor filters or composites it, so only bound direct RGB output.
    pub(crate) fn note_view_sized_clip(&mut self, f: &Frame, clip: Rect) {
        self.stats.view_sized += 1;
        if self.nested == 0 && self.offscreen_live == 0 && f.view == f.output && f.doc.color_mode == vectorcraft_doc::ColorMode::Rgb {
            let bound = f.output.transform_rect_bbox(clip).inflate(1.0, 1.0);
            if bound.is_finite() {
                self.stats.bounded_view_sized += 1;
                self.stats.view_sized_bounds = craft_geom::union_opt(self.stats.view_sized_bounds, Some(bound));
            }
        }
    }
}

pub(crate) trait SourceNodes {
    fn node(&self, id: crate::NodeId) -> Option<&Node>;
}

/// Source art of one placement, indexed in drawing order as far as its ink lookups reach.
pub(crate) struct SourceArt<'a> {
    root: Option<&'a Node>,
    members: &'a [Arc<Node>],
    preferred: Option<&'a dyn SourceNodes>,
    cursor: RefCell<Option<SourceCursor<'a>>>,
}

struct SourceCursor<'a> {
    nodes: HashMap<crate::NodeId, &'a Node>,
    children: Vec<std::slice::Iter<'a, Arc<Node>>>,
}

impl<'a> SourceArt<'a> {
    pub(crate) fn new(root: &'a Node) -> Self {
        Self { root: Some(root), members: &[], preferred: None, cursor: RefCell::new(None) }
    }

    pub(crate) fn members(members: &'a [Arc<Node>]) -> Self {
        Self { root: None, members, preferred: None, cursor: RefCell::new(None) }
    }

    /// An inline graphic uses its definition's paints after checking its containing placement.
    pub(crate) fn inline(root: &'a Node, preferred: Option<&'a dyn SourceNodes>) -> Self {
        Self { preferred, ..Self::new(root) }
    }
}

impl SourceNodes for SourceArt<'_> {
    fn node(&self, id: crate::NodeId) -> Option<&Node> {
        if let Some(node) = self.preferred.and_then(|source| source.node(id)) {
            return Some(node);
        }
        if let Some(root) = self.root.filter(|root| root.id == id) {
            return Some(root);
        }
        let mut cursor = self.cursor.borrow_mut();
        let cursor = cursor.get_or_insert_with(|| SourceCursor {
            nodes: HashMap::new(),
            children: vec![self.root.map_or(self.members, |root| root.children().map_or(&[], Vec::as_slice)).iter()],
        });
        if let Some(&node) = cursor.nodes.get(&id) {
            return Some(node);
        }
        while let Some(siblings) = cursor.children.last_mut() {
            let Some(child) = siblings.next() else {
                cursor.children.pop();
                continue;
            };
            #[cfg(test)]
            SOURCE_NODES_READ.with(|reads| reads.set(reads.get() + 1));
            cursor.nodes.entry(child.id).or_insert(child);
            if let Some(children) = child.children() {
                cursor.children.push(children.iter());
            }
            if child.id == id {
                return Some(child);
            }
        }
        None
    }
}

#[cfg(test)]
pub(crate) fn source_nodes_read() -> usize {
    SOURCE_NODES_READ.with(std::cell::Cell::get)
}

#[cfg(test)]
std::thread_local! {
    static SOURCE_SYMBOLS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SOURCE_NODES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The longest side of a device square's document bounds, relative to the side of a document
/// square of the same area. This is 1 for an upright, uniformly scaled view and can exceed √2
/// with shear or uneven scaling. A singular view uses 1.
pub(crate) fn turned_by(view: Affine) -> f64 {
    let [a, b, c, d, _, _] = view.as_coeffs();
    let wide = (c.abs() + d.abs()).max(a.abs() + b.abs()) / view.determinant().abs().sqrt();
    if wide.is_finite() { wide.max(1.0) } else { 1.0 }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame<'a> {
    /// Drawing with a renderer that has worker threads: vello filter layers must be rendered offscreen, as
    /// a multithreaded context can't draw them. A small frame of [`crate::Renderer::for_pictures`] sets it too,
    /// though its context has no threads, so that its effects are drawn and charged as in other frames.
    pub(crate) mt: bool,
    /// Drawing offscreen input or output other than an interactive screen view: a raster kept for
    /// pans is filtered again after a pan by part of a pixel. Only frames drawn into the screen
    /// view's own context (each ink plane of a CMYK screen view included) draw kept rasters
    /// resampled at a fractional offset.
    pub(crate) exact_pans: bool,
    /// Set the flag if the incomplete paint would need a full render.
    pub(crate) patch: Option<&'a std::cell::Cell<bool>>,
    pub(crate) doc: &'a Document,
    pub(crate) brush_plate: Option<&'a vectorcraft_doc::BrushPlate>,
    /// Original resources while drawing separated art, including opacity-mask luminance.
    pub(crate) unseparated: Option<&'a SymbolBoxes<'a>>,
    /// Original colors prepared for overprinting inside an effect that reads whole colors, such as
    /// a transparent Bitmap.
    pub(crate) bitmap_source: Option<&'a SymbolBoxes<'a>>,
    /// Original resources for opacity masks, also while drawing a Bitmap source.
    pub(crate) mask_source: Option<&'a SymbolBoxes<'a>>,
    /// `doc`'s symbol art boxes, which culling measures symbol instances by ([`SymbolBoxes::quick`]).
    pub(crate) symbols: &'a SymbolBoxes<'a>,
    pub(crate) view: Affine,
    /// Visible region in document coordinates (for culling).
    pub(crate) visible: Rect,
    /// Size of one of this frame's pixels in document units (of the full-size frame's: [`Self::coarser`]).
    pub(crate) px: f64,
    /// How many times larger than `px` this frame's pixels are: 1, except in the silhouette of a
    /// shadow or glow made coarser to fit its budget, and in what is drawn for it. Art drawn there
    /// keeps the least stroke width and the level of detail of the full-size frame (`px`), and the
    /// effects in it are measured in the silhouette's own pixels ([`Self::own_px`]).
    pub(crate) coarser: f64,
    pub(crate) opts: &'a RenderOptions,
    /// The order-independent fingerprint of `opts.hidden`, shared by this frame's raster lookups.
    pub(crate) hidden_inputs: u64,
    /// What colours paint as: screen colours, or one ink plane of a CMYK document (see [`ink`]).
    pub(crate) ink: Ink,
    /// Document → pixels of the output being drawn: `view` itself, except while an export draws
    /// its art at several times its size (the export's own pixels) and in offscreen layers (the
    /// pixels they are placed back on). Type with an anti-aliasing method other than Sharp is
    /// drawn on these pixels ([`Renderer::draw_type_edges`]).
    pub(crate) output: Affine,
    /// With Separations Preview, the tables placed images show the visible plates through.
    pub(crate) plates: Option<&'a crate::proof::PlateLut>,
    /// Editor marks use blend-neutral coverage samples in the reference. With `editor_probe` set,
    /// the art pass omits only the marks restored by the probes.
    pub(crate) neutral_editor_marks: bool,
    /// Reference paint, retaining an outer no-op boundary through nested groups.
    pub(crate) editor_reference: u8,
    /// Source paints after instance overrides, stain, and active color adjustments.
    pub(crate) unseparated_art: Option<&'a dyn SourceNodes>,
    /// Set when an editor mark draws while tinting a solo plate.
    pub(crate) editor_marks: Option<&'a std::cell::Cell<bool>>,
    /// Track marks whose contribution depends on group blending.
    pub(crate) blended_editor_marks: Option<&'a std::cell::Cell<bool>>,
    pub(crate) blending_editor_marks: bool,
    /// Paint complex editor marks white or black in a visibility probe. With `neutral_editor_marks`
    /// set, draw the art pass with those marks omitted and other marks in their own colors.
    pub(crate) editor_probe: Option<u8>,
}

#[cfg(test)]
pub(crate) fn source_symbols_read() -> usize {
    SOURCE_SYMBOLS_READ.with(std::cell::Cell::get)
}

/// Text space → device pixels where a drawing through a view, with the edge smoothing `anti_alias`,
/// snaps type `t` to the pixel grid ([`AntiAlias::Type`]).
pub(crate) fn text_snap((view, anti_alias): (Affine, AntiAlias), t: &TextObject) -> Option<Affine> {
    (anti_alias == AntiAlias::Type).then(|| view * t.xf)
}

impl Frame<'_> {
    /// The size of this frame's own pixels in document units, which raster effects measure in.
    pub(crate) fn own_px(&self) -> f64 {
        self.px * self.coarser
    }

    /// The factor that expands a square in this frame's pixels to cover its document bounds ([`turned_by`]).
    pub(crate) fn turned(&self) -> f64 {
        turned_by(self.view)
    }

    /// This frame for art that is drawn through `map`, which does not flatten it.
    pub(crate) fn placed_by(&self, map: Affine) -> Self {
        // A pixel's size in document units through the view and the map, measured as a frame
        // measures it from its view.
        let px = self.px / map.determinant().abs().sqrt();
        Self { view: self.view * map, visible: map.inverse().transform_rect_bbox(self.visible), px, output: self.output * map, ..*self }
    }

    pub(crate) fn source_symbol(&self, name: &str) -> Option<&vectorcraft_doc::Symbol> {
        let symbols = self.unseparated?;
        #[cfg(test)]
        let start = vectorcraft_doc::symbols_read();
        let symbol = symbols.symbol(name);
        #[cfg(test)]
        SOURCE_SYMBOLS_READ.with(|reads| reads.set(reads.get() + 1 + vectorcraft_doc::symbols_read() - start));
        symbol
    }

    /// A cached raster can carry editor marks without calling their paint routines again.
    pub(crate) fn raster_neutral_marks(&self, node: &Node) -> bool {
        let missing_editor_marks = self.editor_marks.is_some_and(|marks| !marks.get());
        let missing_blended_marks = self.blended_editor_marks.is_some_and(|marks| !marks.get());
        if !(self.neutral_editor_marks || missing_editor_marks || missing_blended_marks) {
            return false;
        }
        let holds_marks = crate::proof::raster_can_hold_editor_marks(self, node);
        if let Some(marks) = self.editor_marks {
            marks.set(marks.get() || holds_marks);
        }
        if let Some(marks) = self.blended_editor_marks {
            // A cached subtree can contain its own blend groups.
            marks.set(marks.get() || holds_marks);
        }
        self.neutral_editor_marks && holds_marks
    }

    pub(crate) fn editor_paint(&self, rgba: [u8; 4]) -> vello_cpu::peniko::Color {
        if let Some(marks) = self.editor_marks
            && rgba[..3] != [255; 3]
        {
            marks.set(true);
            self.track_blended_editor_mark(true);
        }
        let probe = self.editor_probe.filter(|_| self.blending_editor_marks && rgba[..3] != [255; 3]);
        let probe = probe.filter(|_| self.editor_reference != 0 || rgba[..3] != [0; 3]);
        if self.neutral_editor_marks && self.editor_probe.is_some() {
            return self.ink.fixed(if probe.is_some() { [rgba[0], rgba[1], rgba[2], 0] } else { rgba });
        }
        let neutral = if self.neutral_editor_marks { Some(self.editor_reference) } else { probe };
        // Black is neutral for these blends only where a backdrop exists. Omitting the mark
        // also avoids inventing ink coverage where the backdrop is transparent.
        let alpha = if self.neutral_editor_marks && neutral == Some(0) { 0 } else { rgba[3] };
        self.ink.fixed(neutral.map_or(rgba, |value| [value, value, value, alpha]))
    }

    /// This frame inside a layer composited with `blend`: editor marks take the paint that is
    /// neutral in that mode in the reference, and are followed in the visibility probes.
    pub(crate) fn blended(&self, blend: Blend) -> Self {
        // An outer no-op boundary must continue omitting the mark through nested blends.
        // Other boundaries keep the inner blend's reference for artwork inside that layer.
        let editor_reference = if self.blending_editor_marks && self.editor_reference == 0 {
            self.editor_reference
        } else {
            match blend {
                Blend::Normal => self.editor_reference,
                Blend::Screen | Blend::Lighten | Blend::ColorDodge | Blend::Difference | Blend::Exclusion => 0,
                Blend::Overlay | Blend::SoftLight | Blend::HardLight => 128,
                _ => 255,
            }
        };
        Self { editor_reference, blending_editor_marks: self.blending_editor_marks || blend != Blend::Normal, ..*self }
    }

    /// The frame that sets `paint` of a fill or stroke composited with `blend`. Only pattern paints
    /// draw editor marks (those in their tiles, or the placeholder of a missing pattern).
    pub(crate) fn paint_frame(&self, paint: &Paint, blend: Blend) -> Cow<'_, Self> {
        if blend == Blend::Normal || !self.follows_marks() || !matches!(paint, Paint::Pattern { .. }) {
            return Cow::Borrowed(self);
        }
        Cow::Owned(self.blended(blend))
    }

    /// Whether what this frame draws for editor marks depends on the blend modes around them.
    pub(crate) fn follows_marks(&self) -> bool {
        self.blended_editor_marks.is_some() || self.neutral_editor_marks || self.editor_probe.is_some()
    }

    /// Whether a fill or stroke of `paint` composited with `blend` is drawn as a group that can
    /// hold editor marks ([`Renderer::paint_probe`](crate::Renderer::paint_probe)) in this frame.
    /// The art pass of such a group keeps the paint's own blend.
    pub(crate) fn probes_paint(&self, paint: &Paint, blend: Blend) -> bool {
        self.editor_probe.is_some()
            && !self.neutral_editor_marks
            && blend != Blend::Normal
            && matches!(paint, Paint::Pattern { .. })
            && crate::proof::paint_can_hold_editor_marks(self, paint)
    }

    pub(crate) fn track_blended_editor_mark(&self, drawn: bool) {
        if drawn
            && self.blending_editor_marks
            && let Some(marks) = self.blended_editor_marks
        {
            marks.set(true);
        }
    }

    /// Find source paints in the active instance before falling back to shared definitions.
    pub(crate) fn unseparated_node(&self, id: crate::NodeId) -> Option<&Node> {
        use std::ops::ControlFlow;
        fn find(root: &Node, id: crate::NodeId) -> Option<&Node> {
            match root.try_walk(&mut |node| {
                #[cfg(test)]
                SOURCE_NODES_READ.with(|reads| reads.set(reads.get() + 1));
                if node.id == id { ControlFlow::Break(node) } else { ControlFlow::Continue(()) }
            }) {
                ControlFlow::Break(node) => Some(node),
                ControlFlow::Continue(()) => None,
            }
        }
        if let Some(node) = self.unseparated_art.and_then(|art| art.node(id)) {
            return Some(node);
        }
        let doc = self.unseparated?.document();
        if let Some(node) = doc.node(id) {
            return Some(node);
        }
        doc.symbols.iter().map(|s| &*s.art).chain(doc.patterns.iter().flat_map(|p| p.art.iter().map(|a| &**a))).find_map(|root| find(root, id))
    }

    /// Hash the hidden objects once for the options a frame draws with.
    pub(crate) fn hidden_inputs(opts: &RenderOptions) -> u64 {
        let mut hidden: Vec<_> = opts.hidden.iter().collect();
        hidden.sort_unstable();
        let mut h = DefaultHasher::new();
        hidden.hash(&mut h);
        h.finish()
    }

    pub(crate) fn reject_patch(&self) -> bool {
        self.patch.is_some_and(|hit| {
            hit.set(true);
            true
        })
    }

    pub(crate) fn patch_rejected(&self) -> bool {
        self.patch.is_some_and(std::cell::Cell::get)
    }

    /// [`text_snap`] of `t` in this frame.
    pub(crate) fn text_snap(&self, t: &TextObject) -> Option<Affine> {
        text_snap((self.view, self.opts.anti_alias), t)
    }

    /// Where the view puts the document's origin between whole pixels, when the frame snaps type to
    /// the pixel grid and what it draws holds type (`text`). Two frames at one zoom and rotation move
    /// each glyph by the same part of a pixel when this is the same. The steps of 2^-30 pixels are
    /// wider than the rounding errors that a pan by whole pixels adds.
    pub(crate) fn type_phase(&self, text: bool) -> Option<[i64; 2]> {
        (text && self.opts.anti_alias == AntiAlias::Type).then(|| type_phase(self.view))
    }

    /// Stroke `st` as this frame draws it: a copy without its dashes when the frame draws dashed
    /// lines as solid lines ([`RenderOptions::solid_dashes`]), else `st` itself.
    pub(crate) fn stroke<'s>(&self, st: &'s StrokeLayer) -> std::borrow::Cow<'s, StrokeLayer> {
        if self.opts.solid_dashes && st.dash.is_some() {
            std::borrow::Cow::Owned(StrokeLayer { dash: None, ..st.clone() })
        } else {
            std::borrow::Cow::Borrowed(st)
        }
    }

    /// A render context for drawing this frame's art offscreen (on the calling thread), with its
    /// edge smoothing: hard edges must not depend on where the art is drawn.
    pub(crate) fn offscreen_context(&self, w: u16, h: u16) -> RenderContext {
        #[cfg(test)]
        OFFSCREEN_PIXELS.with(|n| n.set(n.get() + u64::from(w) * u64::from(h)));
        let mut ctx = single_threaded_context(w, h);
        ctx.set_aliasing_threshold(self.opts.anti_alias.threshold());
        ctx
    }

    /// [`Self::offscreen_context`] that rasterizes on `threads` threads, for art drawn apart from the
    /// frame's own multithreaded context.
    pub(crate) fn threaded_context(&self, w: u16, h: u16, threads: u16) -> RenderContext {
        #[cfg(test)]
        OFFSCREEN_PIXELS.with(|n| n.set(n.get() + u64::from(w) * u64::from(h)));
        let mut ctx = RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: threads, ..Default::default() });
        ctx.set_aliasing_threshold(self.opts.anti_alias.threshold());
        ctx
    }
}

#[cfg(test)]
thread_local! {
    /// The pixels of the offscreen contexts [`Frame::offscreen_context`] has made on this thread.
    pub(crate) static OFFSCREEN_PIXELS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
