//! Symbol instances measured by their symbol's art: [`SymbolBoxes`] looks each symbol's art up in
//! the document and measures it once, and an instance's bounds are its art's box placed by the
//! instance's transform ([`Node::geometric_bounds_with`]).

mod blending;
mod empty_instances;

use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::{ControlFlow, Deref};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use craft_geom::{Affine, Point, Rect};
pub use empty_instances::EmptyInstances;

use crate::image_quad::max_stretch;
use crate::mem::repeat_kind_list_bytes;
use crate::pattern::{MIN_GRID_PITCH, MaskScope};
use crate::symbol_nine_slice::{
    MAX_SLICE_DEPTH, Nesting, draws_mapped_symbols, draws_symbol_art_with, has_visible_effects, keeps_size, keeps_slices, mask_draws, plain_paint,
    transformed, type_path_draws_symbols,
};
use crate::{
    AppearanceItem, Document, MAX_SYMBOL_NODES, NineSliceMap, Node, NodeKind, PlacedDocument, RepeatKind, RepeatSpec, SYMBOL_HALF, SYMBOL_SIZES,
    Symbol,
    brush_room::{self, Reshaping},
};

/// The box a symbol instance is measured by when its symbol's art has no box
/// ([`SymbolBoxes::art`]), and in [`Node::geometric_bounds`]: the 20 × 20 square around the origin
/// that symbols made in the app keep their art in.
pub(crate) const SYMBOL_SQUARE: Rect = Rect::new(-SYMBOL_HALF, -SYMBOL_HALF, SYMBOL_HALF, SYMBOL_HALF);

/// Instances of a symbol whose art holds symbols nested this many deep are measured by
/// [`SYMBOL_SQUARE`] instead of their art.
const MAX_DEPTH: usize = 32;

/// Most objects walked to check whether nested instances use their 9-slice guides.
const MAX_NESTED_SLICE_OBJECTS: usize = 100_000;

/// Most effect reaches one set of boxes measures for transforms that place the art of symbols
/// holding instances: past it, an estimate stands in ([`SymbolBoxes::effects_reach`]).
const MAX_REACHES: usize = 4096;

/// Most effect reaches one set of boxes measures without keeping them, inside another such measure,
/// for the art of symbols holding instances ([`SymbolBoxes::measure_unkept_reach`]).
const MAX_UNKEPT_REACHES: usize = 16_384;

/// What an effect reach measures ([`SymbolBoxes::effects_reach`], [`SymbolBoxes::outline_reach`],
/// [`SymbolBoxes::part_reach`]), the name of the symbol it is measured for, and what the instance
/// overrides in the art.
type ReachPart = (&'static str, String, crate::symbol_overrides::ReachPaints);

/// What an effect reach measures and the bits of the scale of the art's strokes.
type ReachKey = (ReachPart, u64);

/// What an instance changes in its symbol's art before the reach of the effects in that art is
/// measured ([`SymbolBoxes::effects_reach`]).
#[derive(Clone, Copy, Debug)]
pub struct ArtChange<'a> {
    /// The instance's paint overrides.
    pub overrides: &'a [crate::SymbolOverride],
    /// Whether the art has effects whose reach depends on the paint they are given, so every value in
    /// the overrides counts.
    pub by_value: bool,
    /// The scale of the art's strokes ([`Node::art_stroke_scale`]).
    pub strokes: f64,
}

impl ArtChange<'_> {
    /// Art without overrides whose strokes are scaled by `strokes`.
    pub const fn scaled(strokes: f64) -> Self {
        Self { overrides: &[], by_value: false, strokes }
    }
}

/// Most transformed symbol measurements retained within one query.
const MAX_MEASURED_PLACEMENTS: usize = 4096;

/// The most objects, path points and copies of nested repeats that are placed to measure the turned
/// and flipped copies of one object, or of one symbol's art, by what they draw
/// ([`SymbolBoxes::charge_placed_copy`]).
const MAX_PLACED_COPY_WORK: u64 = 1_000_000;

/// Most objects copied and Repeat copies laid out within one query to estimate boxes through nested
/// 9-slice guides. Past it, an estimate places the box the object has in the art.
const MAX_ESTIMATE_COPIES: u64 = 1_000_000;

/// Most objects of nested symbol art expanded to measure the art of one inline graphic
/// ([`SymbolBoxes::inline_outset`]).
const MAX_INLINE_ART_WORK: u64 = 100_000;

const IDENTITY_LINEAR: [f64; 4] = [1.0, 0.0, 0.0, 1.0];

/// A symbol's name and the bits of the linear part of a transform that places its art.
type Placing = (String, [u64; 4]);

/// Placement, and the paints that the instance changes when they can move the art.
type RepaintedPlacing = (Placing, Option<SlicedPaints>);

/// Placement, measuring frame (linear parts only), and whether strokes contribute.
type PlacementMeasure = (Placing, [u64; 4], bool);

/// Placement, measuring frame (linear parts only), and the bits of the art stroke scale of the
/// instance that places the art.
type StrokeScaledPlacing = (Placing, [u64; 4], u64);

/// How far brush art can paint past the visual box of an instance of the named symbol, from the
/// brushed strokes it draws: 0 when it draws none.
pub type BrushReach = fn(&SymbolBoxes, &Node, &str, Affine, Reshaping) -> f64;

/// What [`SymbolBoxes::kept`] has made, by kind and name.
type KeptByName = HashMap<(&'static str, String), Rc<dyn Any>>;

/// Each symbol name of a document → the index of the first symbol of that name.
pub(crate) type SymbolNames = HashMap<String, usize>;

/// Where each symbol of a document is, by name ([`SymbolBoxes::index`]). It can be kept with the document.
#[derive(Clone)]
pub struct SymbolIndex(Arc<SymbolNames>);

/// A symbol's art measured in symbol space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ArtBox {
    /// The geometric bounds of what the art draws: the art without its hidden members, or all of
    /// it when nothing in it is drawn ([`SymbolBoxes::drawn_art`]).
    pub(crate) geometric: Rect,
    /// The geometric bounds of all of the art, hidden members included: the box that the symbol's
    /// 9-slice guides cut ([`SymbolBoxes::art_bounds`]). In a document that keeps the boxes of another
    /// ([`Document::keep_slice_boxes_of`]) it is the box there, which the art can reach past.
    pub(crate) frame: Rect,
    /// Nested placements or rotated or reflected Repeat copies need outline measurement even for a translation.
    has_transformed_placements: bool,
    /// The art, or the art of a symbol an instance in it shows, holds a Repeat.
    holds_repeats: bool,
    /// A Repeat or an instance in the art turns or flips a Repeat ([`SymbolBoxes::turns_repeats`]).
    turns_repeats: bool,
    /// The art or a nested symbol rebuilds Repeat layout or live corners under scaling.
    rebuilds_when_scaled: bool,
    /// Lower bound for a positive uniform scale that preserves grid pitch. Infinity marks art
    /// that requires remeasurement at every nonidentity scale.
    minimum_uniform_scale: f64,
    /// The art or a nested symbol has rounded rectangles with legacy unequal scales.
    has_legacy_corners: bool,
    /// The art's quick visual bounds (its strokes included), never smaller than `geometric`.
    pub(crate) visual: Rect,
    /// The farthest paint in the art can reach from its path ([`crate::Appearance::outset`]).
    /// For nested instances, the reach grows by their [`Node::art_stroke_scale`] above 1 and
    /// keeps its full value at smaller scales.
    pub(crate) reach: f64,
    /// The farthest character fills and strokes in the art can paint past their glyphs, in any
    /// direction ([`crate::live::max_char_reach`]). They stretch with the transform that places the
    /// art, where the other paint keeps its reach.
    pub(crate) char_reach: f64,
    /// How far the paint of the groups and layers in the art, nested instances included, reaches past
    /// the character paint in them ([`reach_round_type`]). It does not stretch.
    container_reach: f64,
    /// How far the letters of the area type and type on a path in the art can stand from the frames
    /// and paths that `geometric` measures them by ([`Node::letters_past_bounds`]).
    pub(crate) letters_past: f64,
    /// Whether letters in the art can paint outside their frames or away from their paths, however
    /// the instance turns them ([`leaves_frame`]).
    pub(crate) letters_leave: bool,
    /// Whether an instance in the art, at any depth, scales the strokes in its art
    /// ([`crate::symbol_overrides::scales_art_strokes`]).
    scales_art_strokes: bool,
    /// Whether an instance in the art, at any depth, shows art that its symbol's 9-slice guides can
    /// place outside its evenly scaled box ([`SymbolBoxes::guides_move`]), so that this box does not
    /// scale with the art.
    guides_move: bool,
    /// Whether the art, or the art of a symbol an instance in it shows, has a visible effect.
    pub(crate) effects: bool,
    /// The widest stroke of the objects with a visible brushed stroke in the art, or in the art
    /// of a symbol an instance in it shows (times the instance's [`Node::art_stroke_scale`]):
    /// `None` when no object there has one.
    pub(crate) brush: Option<f64>,
    /// How far out the corners those strokes turn at can send brush art ([`crate::brush_room::tip`]),
    /// as the instances in the art place them: 1 without any.
    pub(crate) brush_tip: f64,
    /// Whether the art holds an instance of a symbol with 9-slice guides, or of a symbol whose art
    /// holds one at any depth.
    pub(crate) sliced: bool,
    /// Whether the measuring work ran out for groups that overrides show, of the instance the box is
    /// measured for or of one in the art, so that the box holds them without measuring them
    /// ([`SymbolBoxes::shown_art`]).
    estimated: bool,
    /// The box of the regions that the live geometry effects of the clipping paths in the art give
    /// them ([`crate::hit::set_clip_region`]), and of the instances in the art whose art has such
    /// regions, each measured by [`Node::reach_bounds_with`]. `None` when nothing in the art has
    /// one.
    pub(crate) reshaped: Option<Rect>,
    /// The box and stroke reach of [`unclipped_reach`], for Outline view.
    unclipped: Option<(Rect, f64)>,
}

impl ArtBox {
    /// How far paint in the art can reach past the art placed with its most stretched direction
    /// stretched by `stretch` ([`SymbolBoxes::placed_stretch`]), by an instance that scales the art's
    /// strokes by `k` ([`Node::art_stroke_scale`]).
    pub(crate) fn placed_reach(&self, stretch: f64, k: f64) -> f64 {
        let k = k.max(1.0);
        (self.reach * k).max(self.char_reach * stretch + self.container_reach * k)
    }

    /// Whether this art needs remeasurement even when the placement preserves its axes.
    fn needs_transformed_geometry(self, linear: [f64; 4]) -> bool {
        self.has_transformed_placements
            || linear != IDENTITY_LINEAR && self.rebuilds_when_scaled && positive_uniform_scale(linear).is_none_or(|k| k < self.minimum_uniform_scale)
    }
}

/// How far the paint of the groups and layers in `n`, its own included, reaches past the character
/// paint in it, where the paint of the containers that `n` is in reaches `outer`. `None` when `n`
/// shows no type. The paint of a container goes along the type in its plain groups, so the widest of
/// nested ones counts. It goes round the paint of a compound shape, a clip group or a live object, so
/// their reach adds up, and it leaves out symbol instances ([`Node::visual_of_measured_members`]). Of
/// a clip group, only a clipping path that paints counts, since the clip cuts off the paint of the
/// other members ([`crate::live::painted_past_clip`]).
fn reach_round_type(n: &Node, outer: f64, symbols: &SymbolBoxes) -> Option<f64> {
    let farthest = |members: &[Arc<Node>], outer: f64| members.iter().filter_map(|c| reach_round_type(c, outer, symbols)).reduce(f64::max);
    let inner = match &n.kind {
        NodeKind::Text(_) => Some(0.0),
        NodeKind::SymbolInstance { symbol, .. } => {
            let boxes = [symbols.art(symbol), symbols.shown_art(n, symbol, true)];
            let (characters, containers) =
                boxes.iter().flatten().fold((0.0_f64, 0.0_f64), |(c, k), b| (c.max(b.char_reach), k.max(b.container_reach)));
            return (characters > 0.0 || containers > 0.0).then_some(containers * n.art_stroke_scale().max(1.0));
        }
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
            let own = n.appearance.outset();
            if !n.is_compound_shape() {
                return farthest(children, outer.max(own));
            }
            farthest(children, own)
        }
        NodeKind::Repeat(r) => farthest(r.repeated(), 0.0),
        // The strokes of the steps can reach past those of the keys, round what the keys hold.
        NodeKind::Blend { children, .. } => farthest(children, 0.0).map(|reach| {
            let paint = |n: &Arc<Node>| reach_round_type(n, 0.0, symbols).unwrap_or(0.0);
            reach.max(crate::blend::steps_outset(children, reach, &paint))
        }),
        _ if crate::live::cuts_off_members(n) => farthest(crate::live::painted_past_clip(n), 0.0),
        _ => n.children().and_then(|children| farthest(children, 0.0)),
    };
    inner.map(|reach| outer + reach)
}

/// How far paint reaches in all of a symbol's art, the objects the art does not draw included
/// ([`SymbolBoxes::whole_art_reach`]).
#[derive(Clone, Copy, Debug)]
struct WholeReach {
    /// How far strokes and fills reach.
    reach: f64,
    /// How far character paint reaches ([`ArtBox::char_reach`]).
    char_reach: f64,
    /// How far container paint reaches past character paint ([`ArtBox::container_reach`]).
    container_reach: f64,
    /// How far letters can stand from their frames and paths ([`ArtBox::letters_past`]).
    letters_past: f64,
    /// Whether letters can paint outside their frames or away from their paths
    /// ([`ArtBox::letters_leave`]).
    letters_leave: bool,
    /// The widest brushed stroke ([`ArtBox::brush`]) and its corners ([`ArtBox::brush_tip`]).
    brush: Option<f64>,
    brush_tip: f64,
    /// How far the characters reach once an override strokes them.
    typed: crate::symbol_overrides::TypeReach,
}

/// The objects of symbol art that count in its box, by how 9-slice guides place them
/// ([`SymbolBoxes::sliced_art`]), measured in symbol space.
#[derive(Debug, Default)]
struct SlicedArt {
    /// The box of the objects that the guides cut, or clip to their cells.
    cut: Option<Rect>,
    /// Objects the guides can place whole or draw clipped in each cell and rebuild when scaled.
    /// Includes live paths the guides cut ([`AcrossGuides::Cut`]), since they rebuild in one cell.
    pieces: Vec<SlicedPiece>,
    /// Overlap clips with members that need per-object placement.
    overlaps: Vec<SlicedOverlap>,
}

impl SlicedArt {
    /// The box of the placed objects, where `sides` places a box that the guides cut, `piece` an
    /// object of [`Self::pieces`] and `overlap` a clipping path of [`Self::overlaps`] (`None` when it
    /// shows nothing). `None` when there are none.
    fn placed(
        &self,
        sides: &dyn Fn(Rect) -> Rect,
        piece: &dyn Fn(&SlicedPiece) -> Rect,
        overlap: &dyn Fn(&SlicedOverlap) -> Option<Rect>,
    ) -> Option<Rect> {
        let pieces = self.pieces.iter().fold(self.cut.map(sides), |b, p| craft_geom::union_opt(b, Some(piece(p))));
        self.overlaps.iter().fold(pieces, |b, o| craft_geom::union_opt(b, overlap(o)))
    }
}

/// A clipping path in symbol art that clips by the overlap of members, its own or those of a group in it
/// ([`Node::holds_clip_overlap`]), or such a group in one.
#[derive(Debug)]
struct SlicedOverlap {
    /// The clipping path, or the group in it.
    clip: Arc<Node>,
    /// The box that decides which cells it reaches ([`SymbolBoxes::slicing_box`]).
    slicing: Rect,
    /// The box of the region it clips to in the art. `None` when its members do not overlap there.
    drawn: Option<Rect>,
    /// What it clips to where all of these overlap: the visible members of a group that clips by
    /// their overlap, or the one region of a clipping path.
    members: Vec<SlicedArt>,
}

impl SlicedOverlap {
    /// The box that the boxes of the members share, where `cells` are the cells of the guides and
    /// `sides` and `piece` place boxes and objects as in [`SlicedArt::placed`]: it holds the region
    /// where the members overlap. The guides place a clipping path that lies in one cell whole. `None`
    /// when the boxes share nothing.
    fn estimate(&self, cells: &NineSliceMap, sides: &dyn Fn(Rect) -> Rect, piece: &dyn Fn(&SlicedPiece) -> Rect) -> Option<Rect> {
        if let [cell] = cells.cells_reached(self.slicing)[..] {
            return self.drawn.map(|drawn| cell.transform_rect_bbox(drawn));
        }
        let mut boxes = self.members.iter().map(|m| m.placed(sides, piece, &|o| o.estimate(cells, sides, piece)));
        let first = boxes.next()??;
        boxes.try_fold(first, |a, b| {
            let b = b?;
            (a.x0.max(b.x0) <= a.x1.min(b.x1) && a.y0.max(b.y0) <= a.y1.min(b.y1)).then(|| a.intersect(b))
        })
    }
}

/// How 9-slice guides place an object of symbol art that crosses them.
#[derive(Debug)]
enum AcrossGuides {
    /// In one piece, by the cell of its center ([`SymbolBoxes::stays_whole`]).
    Whole,
    /// As one path that they cut ([`is_cut`]).
    Cut,
    /// Once in each cell it reaches, clipped to the cell.
    Clipped {
        /// Where it lies in the art.
        at: Nesting,
        /// The original object before pruning. `None` if pruning changes nothing, as when a Repeat
        /// keeps its sources whole.
        full: Option<Box<Node>>,
    },
}

/// An object placed whole within one cell. [`AcrossGuides`] describes what happens across cells.
#[derive(Debug)]
struct SlicedPiece {
    /// How the guides place it when it crosses them.
    across: AcrossGuides,
    /// How many objects `art` holds and copies its Repeats can lay out ([`placement_work`]), when it
    /// shows symbols with 9-slice guides of their own ([`SymbolBoxes::draws_sliced_symbols`]), which
    /// place their art again when a cell scales it.
    resliced: Option<u64>,
    /// The box used to choose its placement cells ([`SymbolBoxes::slicing_box`]).
    slicing: Rect,
    /// The quick box of `art`.
    drawn: Rect,
    /// The object without its hidden members.
    art: Node,
}

/// What an instance changes in its symbol's art that decides how 9-slice guides place it
/// ([`SymbolBoxes::sliced_paints`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct SlicedPaints {
    /// The paints it overrides.
    paints: crate::symbol_overrides::PaintKey,
    /// The paint it draws every visible paint in ([`crate::node::NodeExtras::repeater_color`]).
    one_paint: Option<crate::symbol_overrides::PaintExtent>,
    /// The objects it shows or hides by their opacity ([`crate::symbol_overrides::opacity_switches`])
    /// whose type paths or effects can draw symbol art, since the art counts only when the object draws
    /// ([`SymbolBoxes::opacity_places`]).
    switched: Vec<(Vec<u32>, bool)>,
}

/// The art boxes of a document's symbols, which [`Node::geometric_bounds_with`],
/// [`Node::visual_bounds_with`] and [`Node::reach_bounds_with`] measure symbol instances by. Each
/// symbol's art is measured the first time an instance of it is measured; make a new one after the
/// symbols change.
pub struct SymbolBoxes<'a> {
    doc: &'a Document,
    /// Each symbol name of the document → the index of the first symbol of that name (the one a
    /// name finds), made the first time a name is looked up ([`Self::symbol_art`]) or given by
    /// [`Self::with_names`].
    names: OnceCell<Arc<SymbolNames>>,
    /// The art boxes measured so far, by symbol name (`None` for a symbol whose instances are
    /// measured by [`SYMBOL_SQUARE`]).
    measured: RefCell<HashMap<String, Option<ArtBox>>>,
    /// The symbols whose art boxes these boxes measured and do not share ([`Self::into_shared`]).
    unshared: RefCell<Vec<String>>,
    /// The symbols whose art boxes these boxes measured with a limit on copies
    /// ([`Self::copying_at_most`]).
    measured_limited: RefCell<Vec<String>>,
    /// How deep symbols nest in the art of each symbol checked so far, by symbol name
    /// ([`Self::depth`]).
    depths: RefCell<HashMap<String, Option<usize>>>,
    /// How many objects of symbol art were read to find those depths ([`Self::shown`]).
    depth_objects: Cell<u64>,
    /// Whether the art of each symbol checked so far shows a layer whose Preview is off, by symbol
    /// name ([`Self::outlines_a_layer`]).
    outlined_layers: RefCell<HashMap<String, bool>>,
    /// Whether blending in the art of each symbol and brush checked so far reaches the art below what
    /// shows it ([`Self::art_blends`]).
    blending: RefCell<HashMap<blending::Shown, bool>>,
    /// Checks whether an entry can be read as a brush when numbering brushes of the same name.
    is_brush: Option<fn(&serde_json::Value) -> bool>,
    /// Takes out of a brush tile what strokes do not draw of it ([`Self::with_drawn_tiles`]).
    drawn_tile: Option<fn(&Document, &Node) -> Option<Node>>,
    /// Tells whether a placed document is drawn with the art of its file ([`Self::with_drawn_files`]).
    draws_file: Option<fn(&Document, &PlacedDocument, usize) -> bool>,
    /// How many files the document is placed in, for the boxes [`Self::in_file`] makes.
    file_depth: usize,
    /// Whether an answer about blending came from a file placed in the document
    /// ([`Self::in_file`]).
    reads_files: Cell<bool>,
    /// Set in boxes made by [`Self::with_darkened_files`], and in those of the files placed in them.
    darkens_files: bool,
    /// Discard White Overprint of the document that the document is placed in, for the boxes
    /// [`Self::in_file`] makes: it takes the place of the file's own.
    host_discards_white: Option<bool>,
    /// Whether the document is a print plate that brushed strokes are blended with as they are drawn
    /// ([`Document::brush_plate`]), or a file placed in one.
    brush_plate: bool,
    /// Set in boxes made by [`Self::with_darkened_characters`], and in those of the files placed in them.
    darkens_characters: bool,
    /// Whether a placed document whose file has not been read counts as not blending
    /// ([`ReadDocument::art_blends`](crate::placed_document::ReadDocument::art_blends)).
    skips_unread: bool,
    /// Whether the art of each symbol checked so far draws a turned or stretched Repeat in an inline
    /// graphic, by how the art is shown and symbol name ([`Self::draws_inline_repeat`]).
    inline_repeats: RefCell<HashMap<InlineUse, HashMap<String, bool>>>,
    /// Set while symbol art or a click's box is measured, and always in boxes made by
    /// [`Self::quick`]: instances are then measured by their art boxes alone
    /// ([`Self::placed_visual`] returns `None`).
    quick: Cell<bool>,
    /// Checked sizing also measures through axis-aligned instances whose cached art box
    /// contains conservative bounds for a rotated or slanted nested placement.
    exact_geometry: bool,
    /// Set in boxes made by [`Self::beside_brush_art`], and in those made from them for a measure of theirs.
    beside_brush_art: bool,
    /// Set in boxes made by [`Self::with_brush_art`], and cleared while symbol art is measured
    /// ([`Self::scaled_brush_pad`]).
    brush_art: Cell<Option<BrushReach>>,
    /// Cleared in boxes made by [`Self::without_art_strokes`], and set while symbol art is
    /// measured ([`Self::art_strokes`]).
    art_strokes: Cell<bool>,
    /// Set while the frame of symbol art is measured ([`Self::measuring_frames`]): instances are
    /// then measured by their art's frame, hidden objects included.
    frames: Cell<bool>,
    /// Set in boxes made by [`Self::with_drawn_envelopes`].
    drawn_envelopes: bool,
    /// How much work is left to place and measure copies of repeats that turn or flip their source,
    /// `None` once it ran out ([`Self::charge_placed_copy`]).
    copies_left: Cell<Option<u64>>,
    /// Set when a copy did not fit in the work left ([`Self::charge_shrunk_copy`]).
    copy_refused: Cell<bool>,
    /// The reaches [`Self::shrunk_estimate`] has measured, by symbol name.
    turned_grids: RefCell<HashMap<String, (f64, f64)>>,
    /// The reaches of shrunk Grids that [`Self::with_shrunk_grids`] has measured, by symbol name and
    /// the bits of the scale.
    shrunk_grids: RefCell<HashMap<(String, u64), f64>>,
    /// The boxes of the art that [`Self::with_shrunk_grids`] has placed, each with the work it took.
    shrunk_boxes: RefCell<HashMap<Placing, (Option<Rect>, u64)>>,
    /// The work of placing the art of each symbol there, by symbol name.
    shrunk_works: RefCell<HashMap<String, u64>>,
    /// The art of each symbol as instances draw it, pruned so far ([`Self::drawn_art`]), by symbol
    /// name.
    drawn: RefCell<HashMap<String, Arc<Node>>>,
    /// The boxes [`Self::shown_art`] has measured, by symbol name, what the paint overrides of the
    /// instances change and whether they hold the art that the overrides paint farther.
    shown_groups: RefCell<HashMap<(String, crate::symbol_overrides::PaintKey, bool), Option<ArtBox>>>,
    /// Whether the clip groups and clip layers [`Self::is_empty_clip`] has searched show no art, by
    /// symbol name and their path in the symbol's art.
    empty_clips: RefCell<HashMap<String, HashMap<Vec<u32>, bool>>>,
    /// The paint reaches [`Self::whole_art_reach`] has measured, by symbol name.
    whole_reaches: RefCell<HashMap<String, WholeReach>>,
    /// What [`Self::sliced_art`] has found in symbol art, by symbol name and the paints that the
    /// instances change.
    sliced_arts: RefCell<HashMap<(String, SlicedPaints), Arc<SlicedArt>>>,
    /// Whether the opacity of the objects [`Self::opacity_places`] has searched can change how 9-slice
    /// guides place them, by symbol name and their path in the symbol's art.
    opacity_placed: RefCell<HashMap<String, HashMap<Vec<u32>, bool>>>,
    /// The boxes [`Self::placed_in_cells`] has measured, by the placement and the paints that the
    /// instances change.
    sliced_instances: RefCell<HashMap<(Placing, SlicedPaints), Rect>>,
    /// The boxes [`Self::placed_in_cells`] has estimated without the measuring work, by the same.
    /// `None` when the placed art shows nothing.
    sliced_estimates: RefCell<HashMap<(Placing, SlicedPaints), Option<Rect>>>,
    /// Whether the tiles [`Self::tile_draws_symbols`] has searched draw symbol art, by pattern name.
    symbol_tiles: RefCell<HashMap<String, bool>>,
    /// The object of each id that [`Self::draws_mapped`] checked last, and whether its 3D effects draw
    /// symbol art.
    mapped_objects: RefCell<HashMap<crate::NodeId, (Node, bool)>>,
    /// The boxes [`Self::place_shown`] has measured, by the placement and what the paint overrides
    /// of the instances change.
    shown_placements: RefCell<HashMap<(PlacementMeasure, crate::symbol_overrides::PaintKey), Rect>>,
    /// The boxes [`Self::measure_repainted`] has measured, by the placement and the paints that the
    /// instances change.
    repainted_placements: RefCell<HashMap<(PlacementMeasure, SlicedPaints), Option<Rect>>>,
    /// The boxes [`Self::scaled_estimate`] has made, by the placement and paints.
    scaled_estimates: RefCell<HashMap<RepaintedPlacing, Option<Rect>>>,
    /// What [`Self::nested_instances_use_guides`] has found, by the placement.
    nested_guides: RefCell<HashMap<Placing, bool>>,
    /// The effect reaches measured so far, by what they measure, symbol name and the paints that the
    /// instance overrides ([`ReachKey`]), and the bits of the linear part of the transform that
    /// places the art.
    reaches: RefCell<HashMap<(ReachKey, [u64; 4]), f64>>,
    /// How many of them are of symbols whose art holds instances.
    holders: Cell<usize>,
    /// The farthest effect reach measured so far for each symbol and set of overridden paints, of
    /// each kind.
    farthest: RefCell<HashMap<ReachKey, f64>>,
    /// The effect reach of each symbol's art with no transform, for each set of overridden paints
    /// and of each kind, measured past [`MAX_REACHES`] ([`Self::unplaced_reach`]).
    unplaced: RefCell<HashMap<ReachKey, f64>>,
    /// The farthest effect reach measured so far with no transform for each [`ReachPart`], at any
    /// stroke scale.
    farthest_at_any_scale: RefCell<HashMap<ReachPart, f64>>,
    /// How many times [`Self::measure_art`] has run a measure on symbol art ([`Self::art_measured`]).
    runs: Cell<usize>,
    /// Geometric or visual bounds of symbol art placed by the linear part of its transform.
    measured_placements: RefCell<HashMap<PlacementMeasure, Option<Rect>>>,
    /// Remaining measurement work, including live Repeat layout and cache misses.
    geometric_work: Cell<Option<u64>>,
    /// Set while boxes that lay out copies charge for measuring Repeats, as the boxes whose work they
    /// spend do ([`Self::charging_layout`]).
    layout_charged: Cell<bool>,
    /// How many more objects and Repeat copies [`Self::placed_in_cells`] and [`Self::scaled_estimate`]
    /// may place to estimate boxes.
    estimate_work: Cell<u64>,
    /// Whether an allowance without a mark of its own refused some work ([`Self::shared_work_ran_out`]).
    shared_refused: Cell<bool>,
    preview_work_limited: Cell<bool>,
    /// What [`Self::measure_sliced`] has measured, by symbol name and the bits of the linear part of
    /// the transform that placed the art.
    sliced: RefCell<HashMap<Placing, (Option<Rect>, f64)>>,
    /// How many objects of symbol art [`Self::sliced_visual`] has placed, the art of opacity masks
    /// included.
    sliced_placed: Cell<u64>,
    /// The boxes [`Self::stroke_scaled_visual`] has measured for instances without overrides, by
    /// symbol name, the bits of the linear parts of the transform that placed the art and of the
    /// measuring frame, and the bits of the instance's art stroke scale.
    stroke_scaled: RefCell<HashMap<StrokeScaledPlacing, Option<Rect>>>,
    /// The most objects of symbol art [`Self::sliced_visual`] places: [`MAX_SYMBOL_NODES`].
    sliced_most: u64,
    /// How many more objects of symbol art these boxes may copy to measure it, or read to find how
    /// deep symbols nest, when they have such a limit ([`Self::copying_at_most`]).
    copy_room: Cell<Option<u64>>,
    /// Whether a copy was refused for passing that limit ([`Self::may_copy`]).
    copy_limited: Cell<bool>,
    /// How many more objects of symbol art [`Self::place_for_reach`] can place, the art of opacity
    /// masks included.
    reach_left: Cell<u64>,
    /// How many measures [`Self::measure_unkept_reach`] has run inside another one, for symbols
    /// whose art holds instances.
    unkept: Cell<usize>,
    /// Whether such a measure is running.
    in_unkept: Cell<bool>,
    /// The widths [`Self::measured_width`] has measured, by kind and symbol name.
    widths: RefCell<HashMap<(&'static str, String), Option<f64>>>,
    /// What [`Self::kept`] has made, by kind and name.
    kept: Rc<RefCell<KeptByName>>,
    /// The boxes [`Self::outline_placement`] has measured, by the placement and whether layer
    /// Preview is ignored.
    outline_placements: RefCell<HashMap<(Placing, bool), Option<Rect>>>,
    /// What [`Self::is_empty`] has answered, by symbol name.
    empty: RefCell<HashMap<String, bool>>,
    /// While [`Self::consulted`] runs: the symbols whose art boxes [`Self::art`] has given outside
    /// the measuring of symbol art.
    consulted: RefCell<Option<HashSet<String>>>,
    /// The most any measure has read from these boxes since [`Self::reading`] started.
    reads: Cell<Reads>,
    /// The boxes [`Self::inline_drawn`] has measured, by symbol name and the bits of the type's
    /// linear map.
    inline_drawn: RefCell<HashMap<Placing, Option<Rect>>>,
    /// The most objects of nested symbol art [`Self::inline_drawn`] expands for one box:
    /// [`MAX_INLINE_ART_WORK`].
    inline_most: u64,
    /// Whether type is measured with the strokes in its inline graphics: false in the boxes that
    /// [`Self::inline_drawn`] measures the instances it did not expand with.
    inline_strokes: bool,
    /// What [`Self::placed_resources`] gave last, with the [`crate::placed_document::reads_state`]
    /// it was made at and whether [`crate::placed_document::BrushOwners`] was alive.
    placed_resources: RefCell<Option<PlacedResources>>,
    /// In boxes made by [`Self::pooled_boxes`], what they are for.
    pooled: Option<Pooled>,
    /// The art boxes shared by the boxes that [`Self::pooled_boxes`] makes from these, and from one
    /// another, made with the first of them.
    pool: OnceCell<Arc<Mutex<ArtPool>>>,
    /// In boxes made by [`Self::pooled_boxes`], whether an art box they use was measured by boxes
    /// that ran out of work.
    art_ran_out: Cell<bool>,
    /// The boxes [`Self::repeat_measured_apart`] keeps.
    apart_repeats: RefCell<ApartRepeats>,
}

/// What boxes that share an [`ArtPool`] are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pooled {
    /// Measuring exactly within a small amount of work ([`SymbolBoxes::measured_apart`]).
    Apart,
    /// Laying out the copies of a Repeat ([`SymbolBoxes::own_layout_boxes`]).
    Layout,
}

/// The art boxes that boxes made by [`SymbolBoxes::pooled_boxes`] share. Each one is measured by new
/// boxes with all the work they start with, so it is the same whatever was measured before.
#[derive(Default)]
struct ArtPool {
    /// The art boxes that boxes for [`Pooled::Apart`] measure, by symbol name.
    apart: HashMap<String, PooledArt>,
    /// Those that boxes for [`Pooled::Layout`] measure.
    layout: HashMap<String, PooledArt>,
    /// How deep symbols nest ([`SymbolBoxes::depth`]).
    depths: HashMap<String, Option<usize>>,
    /// The work of the measurements made apart and of measuring this art
    /// ([`SymbolBoxes::bounds_work_used`]).
    work: u64,
}

impl ArtPool {
    fn art(&mut self, pooled: Pooled) -> &mut HashMap<String, PooledArt> {
        match pooled {
            Pooled::Apart => &mut self.apart,
            Pooled::Layout => &mut self.layout,
        }
    }
}

/// An art box in an [`ArtPool`], and whether the work to measure it ran out.
type PooledArt = (Option<ArtBox>, bool);

/// The box of a Repeat measured apart, and whether the work ran out.
type ApartBox = (Option<Rect>, bool);

/// The boxes of Repeats with the same sources, measured apart.
#[derive(Clone)]
struct ApartRepeat {
    /// The sources. While these point to them, they are not changed in place, and no other node takes
    /// their addresses.
    sources: Vec<Weak<Node>>,
    /// The kinds are shared, as [`Document::symbol_boxes_from_kept`] copies the boxes and a Template can
    /// have many areas.
    boxes: Vec<(Arc<RepeatKind>, ApartBox)>,
    /// The size of those kinds ([`repeat_kind_list_bytes`]).
    size: usize,
    /// Whether any box for this set of sources has been read or measured since [`ApartRepeats::settle`].
    used: bool,
}

/// The boxes of Repeats measured apart, by the addresses of the sources of the Repeats.
#[derive(Clone, Default)]
struct ApartRepeats {
    by_sources: HashMap<Vec<usize>, ApartRepeat>,
    /// The size of all the kinds kept, at most [`KEPT_KINDS_SIZE`].
    size: usize,
}

impl ApartRepeats {
    /// The box kept for a Repeat of `kind` with the sources at `key`.
    fn get(&mut self, key: &[usize], kind: &RepeatKind) -> Option<ApartBox> {
        let same = self.by_sources.get_mut(key)?;
        let kept = same.boxes.iter().find(|(kept, _)| **kept == *kind).map(|(_, b)| *b)?;
        same.used = true;
        Some(kept)
    }

    /// Keeps the box `measured` of `r`, whose sources are at `key`. If the kind needs more room within
    /// [`KEPT_KINDS_SIZE`], drops entire sets of sources for which no box was used since [`Self::settle`],
    /// provided that makes enough room. If the kind cannot fit, leaves the cache unchanged.
    fn keep(&mut self, key: Vec<usize>, r: &RepeatSpec, measured: ApartBox) {
        let many_areas = matches!(&r.kind, RepeatKind::Repeater(grid) if grid.template.as_deref().is_some_and(|t| t.areas().len() > KEPT_AREAS));
        let same = self.by_sources.get(&key);
        if !many_areas && same.is_some_and(|same| same.boxes.len() >= KEPT_REPEATS) {
            return;
        }
        let size = repeat_kind_list_bytes(&r.kind);
        if size > KEPT_KINDS_SIZE {
            return;
        }
        let replaced_size = if many_areas { same.map_or(0, |same| same.size) } else { 0 };
        if self.size - replaced_size + size > KEPT_KINDS_SIZE {
            let keep_used = |sources: &[usize], same: &ApartRepeat| same.used && !(many_areas && sources == key.as_slice());
            let used_size: usize = self.by_sources.iter().filter(|(sources, same)| keep_used(sources, same)).map(|(_, same)| same.size).sum();
            if used_size + size > KEPT_KINDS_SIZE {
                return;
            }
            self.by_sources.retain(|sources, same| keep_used(sources, same));
            self.size = used_size;
        } else if many_areas {
            self.by_sources.remove(&key);
            self.size -= replaced_size;
        }
        let sources = || r.source.iter().map(Arc::downgrade).collect();
        let same = self.by_sources.entry(key).or_insert_with(|| ApartRepeat { sources: sources(), boxes: vec![], size: 0, used: true });
        same.boxes.push((Arc::new(r.kind.clone()), measured));
        same.used = true;
        same.size += size;
        self.size += size;
    }

    /// Adds the boxes of `other` for sources that these have none for, as far as they fit within
    /// [`KEPT_KINDS_SIZE`]. Clears the cache if it exceeds [`KEPT_SOURCES`].
    fn add(&mut self, other: Self) {
        for (key, r) in other.by_sources {
            if self.size + r.size <= KEPT_KINDS_SIZE && !self.by_sources.contains_key(&key) {
                self.size += r.size;
                self.by_sources.insert(key, r);
            }
        }
        self.limit_sources();
    }

    /// Makes these ready for the next [`SymbolBoxes`], which have used none of them: drops the boxes of
    /// Repeats whose sources are gone, and all of them when more than [`KEPT_SOURCES`] sets of sources
    /// are left.
    fn settle(&mut self) {
        self.by_sources.retain(|_, same| {
            same.used = false;
            same.sources.iter().all(|n| n.strong_count() > 0)
        });
        self.size = self.by_sources.values().map(|r| r.size).sum();
        self.limit_sources();
    }

    fn limit_sources(&mut self) {
        if self.by_sources.len() > KEPT_SOURCES {
            self.by_sources.clear();
            self.size = 0;
        }
    }
}

/// How many Repeats with the same sources [`SymbolBoxes::repeat_measured_apart`] keeps the boxes of.
const KEPT_REPEATS: usize = 8;

/// The byte limit for the lists in repeat kinds kept by [`ApartRepeats`], across all sources
/// ([`repeat_kind_list_bytes`]). A Template with the most areas it can have fits only if its area
/// names are short.
const KEPT_KINDS_SIZE: usize = 32 << 20;

/// The box of a Template with more areas than this takes the place of the boxes kept before it for the
/// same sources. Its areas are kept with its box.
const KEPT_AREAS: usize = 1000;

/// The most sets of sources whose Repeats [`KeptBoxes`] keep the boxes of.
const KEPT_SOURCES: usize = 4096;

/// The work [`SymbolBoxes::measured_apart`] gives each measurement, in the units of
/// [`MAX_SYMBOL_NODES`].
const MAX_APART_WORK: u64 = 1 << 16;

/// The work [`Document::symbol_boxes_for`] gives its boxes, in the units of [`MAX_SYMBOL_NODES`].
/// An evaluation makes such boxes several times for each object it reshapes, and each of them can spend
/// all of it: art that nests turned instances 30 deep reshapes thousands of objects.
const MAX_ART_WORK: u64 = 1 << 16;

type PlacedResources = ((u64, bool), Option<Arc<Document>>);

/// What a measure reads from [`SymbolBoxes`], each kind including those before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reads {
    /// Nothing: the box depends on the measured object alone.
    #[default]
    Object,
    /// The document's symbols.
    Symbols,
    /// A box made within the work the boxes share ([`SymbolBoxes::measure_placement`],
    /// [`SymbolBoxes::sliced_visual`]): what is measured before it can leave too little.
    SharedWork,
}

/// What boxes depend on outside the document: the inputs of the regions that clipping paths with live
/// effects or member overlap clip to ([`crate::hit::set_clip_region`]), and the number that changes
/// with what envelopes measure type by ([`crate::live::set_type_ink`]).
pub(crate) type OutsideInputs = ((u64, bool), Option<u64>);

/// The [`OutsideInputs`] now.
pub(crate) fn outside_inputs() -> OutsideInputs {
    (crate::hit::clip_region_inputs(), crate::live::type_ink_inputs())
}

/// What the art boxes and nesting depths of a document's symbols depend on: each symbol's name and
/// art, the symbols' 9-slice guides (which symbols' art holds instances placed through guides), the
/// boxes the guides cut that the document keeps ([`Document::keep_slice_boxes_of`]), what
/// boxes depend on outside the document ([`OutsideInputs`]), the symbols' natural sizes (how far
/// the strokes of inline graphics reach, [`SymbolBoxes::inline_outset`]), which symbols are variants
/// of others (the area of a Template Repeater that draws an instance,
/// [`crate::repeater_template::template_name_in`]), and the patterns of a document with 9-slice
/// guides, with whether open paths are drawn without their fills (whether the guides cut a path
/// filled with a pattern or place it whole, [`SymbolBoxes::draws_symbol_art`]). The art of each
/// symbol and of each pattern's tile is held by a weak pointer. While a weak pointer to an art's
/// allocation is held, nothing else can be at that address, and the art can't be changed in place
/// (`Arc::make_mut` moves it), so art changed in any way no longer matches, as in the cache of
/// `Document::inline_cycles`.
#[derive(Clone)]
pub(crate) struct KeptKey {
    symbols: Vec<(String, std::sync::Weak<Node>)>,
    patterns: Vec<(String, Vec<Weak<Node>>)>,
    open_fills_hidden: bool,
    guides: Option<serde_json::Value>,
    placed_guides: Arc<BTreeMap<String, crate::SymbolNineSlice>>,
    slice_boxes: crate::symbol_nine_slice::KeptSliceBoxes,
    sizes: Option<serde_json::Value>,
    placed_sizes: Arc<BTreeMap<String, serde_json::Value>>,
    variants: Option<serde_json::Value>,
    inputs: OutsideInputs,
}

impl KeptKey {
    /// The key of the document's 9-slice guides.
    const GUIDES: &str = crate::symbol_nine_slice::SYMBOL_NINE_SLICE;

    /// The patterns that boxes of `doc` depend on: none without 9-slice guides, so hovering in such a
    /// document does not look through its patterns.
    fn patterns(doc: &Document) -> &[crate::PatternDef] {
        let guided = doc.unknown.contains_key(Self::GUIDES) || !doc.placed_reads.symbol_guides.is_empty();
        if guided { &doc.patterns } else { &[] }
    }

    pub(crate) fn of(doc: &Document, inputs: OutsideInputs) -> Self {
        KeptKey {
            symbols: doc.symbols.iter().map(|s| (s.name.clone(), Arc::downgrade(&s.art))).collect(),
            patterns: Self::patterns(doc).iter().map(|p| (p.name.clone(), p.art.iter().map(Arc::downgrade).collect())).collect(),
            open_fills_hidden: doc.hides_open_fills() || doc.setup.dont_fill_open_paths,
            guides: doc.unknown.get(Self::GUIDES).cloned(),
            placed_guides: doc.placed_reads.symbol_guides.clone(),
            slice_boxes: doc.kept_slice_boxes.clone(),
            sizes: doc.unknown.get(SYMBOL_SIZES).cloned(),
            placed_sizes: doc.placed_reads.symbol_sizes.clone(),
            variants: doc.unknown.get(crate::SYMBOL_VARIANTS).cloned(),
            inputs,
        }
    }

    /// Does this describe `doc`'s symbols and patterns as they are now, with inputs `inputs`?
    pub(crate) fn is_of(&self, doc: &Document, inputs: OutsideInputs) -> bool {
        self.inputs == inputs
            && self.symbols.len() == doc.symbols.len()
            && self.symbols.iter().zip(&doc.symbols).all(|((name, art), s)| std::ptr::eq(art.as_ptr(), Arc::as_ptr(&s.art)) && *name == s.name)
            && self.patterns.len() == Self::patterns(doc).len()
            && self.patterns.iter().zip(Self::patterns(doc)).all(|((name, art), p)| {
                *name == p.name && art.len() == p.art.len() && art.iter().zip(&p.art).all(|(a, b)| std::ptr::eq(a.as_ptr(), Arc::as_ptr(b)))
            })
            && self.open_fills_hidden == (doc.hides_open_fills() || doc.setup.dont_fill_open_paths)
            && self.guides.as_ref() == doc.unknown.get(Self::GUIDES)
            && self.placed_guides == doc.placed_reads.symbol_guides
            && self.slice_boxes.same(&doc.kept_slice_boxes)
            && self.sizes.as_ref() == doc.unknown.get(SYMBOL_SIZES)
            && (Arc::ptr_eq(&self.placed_sizes, &doc.placed_reads.symbol_sizes) || self.placed_sizes == doc.placed_reads.symbol_sizes)
            && self.variants.as_ref() == doc.unknown.get(crate::SYMBOL_VARIANTS)
    }

    fn same(&self, other: &KeptKey) -> bool {
        self.inputs == other.inputs
            && self.symbols.len() == other.symbols.len()
            && self.symbols.iter().zip(&other.symbols).all(|((n, a), (m, b))| a.ptr_eq(b) && n == m)
            && self.patterns.len() == other.patterns.len()
            && self
                .patterns
                .iter()
                .zip(&other.patterns)
                .all(|((n, a), (m, b))| n == m && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.ptr_eq(b)))
            && self.open_fills_hidden == other.open_fills_hidden
            && self.guides == other.guides
            && self.placed_guides == other.placed_guides
            && self.slice_boxes.same(&other.slice_boxes)
            && self.sizes == other.sizes
            && self.placed_sizes == other.placed_sizes
            && self.variants == other.variants
    }
}

/// Checks whether a result computed from symbol instances can be reused.
/// It can report a change when an unrelated symbol changed.
pub struct SymbolState(KeptKey);

impl SymbolState {
    /// The state of the symbols of `doc`, or `None` when no object in `nodes` holds a symbol instance.
    pub fn of(doc: &Document, nodes: &[Arc<Node>]) -> Option<Self> {
        nodes.iter().any(|n| crate::inline::holds_instances(n)).then(|| Self(KeptKey::of(doc, outside_inputs())))
    }

    /// Whether the document's symbols still match. Inputs outside the document are not compared.
    pub fn is_of(&self, doc: &Document) -> bool {
        self.0.is_of(doc, self.0.inputs)
    }
}

/// Art boxes, nesting depths, outlined layers, the boxes of inline graphics, the name index and the
/// boxes of Repeats measured apart ([`SymbolBoxes::repeat_measured_apart`]) by boxes made by
/// [`Document::kept_symbol_boxes`], kept for the next ones made for the same symbols.
struct Kept {
    key: KeptKey,
    names: Option<Arc<SymbolNames>>,
    measured: HashMap<String, Option<ArtBox>>,
    depths: HashMap<String, Option<usize>>,
    outlined_layers: HashMap<String, bool>,
    inline_drawn: HashMap<Placing, Option<Rect>>,
    apart_repeats: ApartRepeats,
}

/// The art boxes that some boxes measured and the nesting depths of the same symbols, for other
/// boxes of the same symbols to start with ([`SymbolBoxes::with_shared`]).
#[derive(Default)]
pub(crate) struct SharedArt {
    measured: HashMap<String, Option<ArtBox>>,
    depths: HashMap<String, Option<usize>>,
}

/// How many sets of symbols [`Document::kept_symbol_boxes`] keeps measurements for on each thread:
/// clicks can alternate between two open documents.
const KEPT_SETS: usize = 2;

thread_local! {
    /// The measurements [`Document::kept_symbol_boxes`] keeps, the latest first.
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

/// [`SymbolBoxes`] made by [`Document::kept_symbol_boxes`], which keep their measurements for the
/// next ones when dropped.
pub(crate) struct KeptBoxes<'a> {
    boxes: SymbolBoxes<'a>,
    /// What the measurements depend on, under which they are kept.
    key: Option<KeptKey>,
    /// Other boxes of the same document whose measurements are kept with these
    /// ([`Self::keeping`]).
    also: Option<&'a SymbolBoxes<'a>>,
}

impl<'a> Deref for KeptBoxes<'a> {
    type Target = SymbolBoxes<'a>;

    fn deref(&self) -> &SymbolBoxes<'a> {
        &self.boxes
    }
}

impl<'a> KeptBoxes<'a> {
    /// These boxes, which also keep the art boxes and nesting depths `other` has measured when
    /// dropped. `other` measures the same document, as the boxes of
    /// [`Document::locked_artboards_kept`] do.
    pub(crate) fn keeping(mut self, other: &'a SymbolBoxes<'a>) -> Self {
        self.also = Some(other);
        self
    }
}

/// The boxes to measure the objects of a document by, made by [`Document::node_boxes`]: ones that
/// keep the measurements of symbols once an object shows a symbol instance, plain ones before that.
pub struct NodeBoxes<'a> {
    /// For objects measured before the kept boxes are opened.
    plain: SymbolBoxes<'a>,
    /// Opened for the first object that shows a symbol instance and reused for later objects.
    kept: OnceCell<KeptBoxes<'a>>,
}

impl<'a> NodeBoxes<'a> {
    /// Returns the kept boxes if they are open or the bounds search finds a symbol instance.
    /// Otherwise, returns plain boxes, which measure any missed instances without keeping those
    /// measurements. The search skips opacity masks.
    pub fn of(&self, n: &Node) -> &SymbolBoxes<'a> {
        self.for_measurement(|| bounds_show_symbol_instance(n))
    }

    /// [`Self::of`] for an operation that measures the clipped members of a clipping group too: all of
    /// `n` is searched.
    pub fn of_subtree(&self, n: &Node) -> &SymbolBoxes<'a> {
        self.for_measurement(|| shows_symbol_instance(n))
    }

    fn for_measurement(&self, has_instance: impl FnOnce() -> bool) -> &SymbolBoxes<'a> {
        if let Some(kept) = self.kept.get() {
            kept
        } else if has_instance() {
            self.kept.get_or_init(|| self.plain.document().kept_symbol_boxes())
        } else {
            &self.plain
        }
    }
}

/// Searches `node` for symbol instances that can affect its bounds. For a clipping group or layer,
/// searches only the clipping path. For an envelope, searches the content only for a warp.
fn bounds_show_symbol_instance(node: &Node) -> bool {
    if node.clips() {
        return node.clipping_path().is_some_and(|clip| bounds_show_symbol_instance(clip));
    }
    if let NodeKind::Envelope { kind, .. } = &node.kind
        && matches!(&**kind, crate::EnvelopeKind::Mesh { .. } | crate::EnvelopeKind::TopObject { .. })
    {
        return false;
    }
    matches!(node.kind, NodeKind::SymbolInstance { .. })
        || node.children().is_some_and(|children| children.iter().any(|child| bounds_show_symbol_instance(child)))
}

/// Whether `node` is or holds a symbol instance, its opacity masks left out.
fn shows_symbol_instance(node: &Node) -> bool {
    node.try_walk(&mut |n| match n.kind {
        NodeKind::SymbolInstance { .. } => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    })
    .is_break()
}

impl Drop for KeptBoxes<'_> {
    /// Keeps the measurements, adding them to those kept for the same symbols by other boxes alive
    /// at the same time. Art boxes of symbols whose art holds instances of symbols with 9-slice
    /// guides are left out: measuring them places art within a budget the boxes share
    /// ([`SymbolBoxes::sliced_visual`]). So are art boxes estimated after the measuring work ran out,
    /// and the boxes of Repeats whose sources are gone.
    fn drop(&mut self) {
        let Some(key) = self.key.take() else { return };
        let b = &self.boxes;
        let mut measured = b.measured.take();
        let mut depths = b.depths.take();
        let mut outlined_layers = b.outlined_layers.take();
        if let Some(other) = self.also {
            for (name, a) in other.measured.borrow().iter() {
                measured.entry(name.clone()).or_insert(*a);
            }
            for (name, d) in other.depths.borrow().iter() {
                depths.entry(name.clone()).or_insert(*d);
            }
            for (name, o) in other.outlined_layers.borrow().iter() {
                outlined_layers.entry(name.clone()).or_insert(*o);
            }
        }
        measured.retain(|_, a| a.is_none_or(|a| !a.sliced && !a.estimated));
        let inline_drawn = b.inline_drawn.take();
        let mut apart_repeats = b.apart_repeats.take();
        apart_repeats.settle();
        let mut kept = Kept { key, names: b.names.get().cloned(), measured, depths, outlined_layers, inline_drawn, apart_repeats };
        // Nothing is kept while the thread ends or the list is in use.
        let _ = KEPT.try_with(|k| {
            if let Ok(mut k) = k.try_borrow_mut() {
                if let Some(i) = k.iter().position(|e| e.key.same(&kept.key)) {
                    let mut other = k.remove(i);
                    kept.names = kept.names.or(other.names);
                    for (name, a) in other.measured {
                        kept.measured.entry(name).or_insert(a);
                    }
                    for (name, d) in other.depths {
                        kept.depths.entry(name).or_insert(d);
                    }
                    for (name, o) in other.outlined_layers {
                        kept.outlined_layers.entry(name).or_insert(o);
                    }
                    let room = MAX_MEASURED_PLACEMENTS.saturating_sub(kept.inline_drawn.len());
                    for (placing, drawn) in other.inline_drawn.into_iter().take(room) {
                        kept.inline_drawn.entry(placing).or_insert(drawn);
                    }
                    other.apart_repeats.settle();
                    kept.apart_repeats.add(other.apart_repeats);
                }
                // A full map takes no new measurements, so the next boxes start without it.
                if kept.inline_drawn.len() >= MAX_MEASURED_PLACEMENTS {
                    kept.inline_drawn = HashMap::new();
                }
                k.insert(0, kept);
                k.truncate(KEPT_SETS);
            }
        });
    }
}

impl Document {
    /// [`Self::symbol_boxes`] that find symbols by `index`, made from this document's symbols while they had
    /// the names and order they have now.
    pub fn symbol_boxes_by(&self, index: &SymbolIndex) -> SymbolBoxes<'_> {
        self.symbol_boxes().with_names(&index.0)
    }

    /// [`SymbolBoxes`] for this document's symbols, none measured yet.
    pub fn symbol_boxes(&self) -> SymbolBoxes<'_> {
        SymbolBoxes {
            doc: self,
            names: OnceCell::new(),
            measured: RefCell::default(),
            unshared: RefCell::default(),
            measured_limited: RefCell::default(),
            depths: RefCell::default(),
            depth_objects: Cell::new(0),
            outlined_layers: RefCell::default(),
            blending: RefCell::default(),
            is_brush: None,
            drawn_tile: None,
            draws_file: None,
            file_depth: 0,
            reads_files: Cell::new(false),
            darkens_files: false,
            host_discards_white: None,
            brush_plate: self.brush_plate.as_ref().is_some_and(|plate| !plate.is_postscript()),
            darkens_characters: false,
            skips_unread: false,
            inline_repeats: RefCell::default(),
            quick: Cell::new(false),
            exact_geometry: false,
            beside_brush_art: false,
            brush_art: Cell::new(None),
            art_strokes: Cell::new(true),
            frames: Cell::new(false),
            drawn_envelopes: false,
            copies_left: Cell::new(Some(MAX_PLACED_COPY_WORK)),
            copy_refused: Cell::new(false),
            turned_grids: RefCell::default(),
            shrunk_grids: RefCell::default(),
            shrunk_boxes: RefCell::default(),
            shrunk_works: RefCell::default(),
            drawn: RefCell::default(),
            shown_groups: RefCell::default(),
            empty_clips: RefCell::default(),
            whole_reaches: RefCell::default(),
            sliced_arts: RefCell::default(),
            opacity_placed: RefCell::default(),
            sliced_instances: RefCell::default(),
            sliced_estimates: RefCell::default(),
            symbol_tiles: RefCell::default(),
            mapped_objects: RefCell::default(),
            shown_placements: RefCell::default(),
            repainted_placements: RefCell::default(),
            scaled_estimates: RefCell::default(),
            nested_guides: RefCell::default(),
            reaches: RefCell::default(),
            holders: Cell::new(0),
            farthest: RefCell::default(),
            unplaced: RefCell::default(),
            farthest_at_any_scale: RefCell::default(),
            runs: Cell::new(0),
            measured_placements: RefCell::default(),
            geometric_work: Cell::new(Some(MAX_SYMBOL_NODES)),
            layout_charged: Cell::new(false),
            estimate_work: Cell::new(MAX_ESTIMATE_COPIES),
            shared_refused: Cell::new(false),
            preview_work_limited: Cell::new(false),
            sliced: RefCell::default(),
            sliced_placed: Cell::new(0),
            stroke_scaled: RefCell::default(),
            sliced_most: MAX_SYMBOL_NODES,
            copy_room: Cell::new(None),
            copy_limited: Cell::new(false),
            reach_left: Cell::new(MAX_SYMBOL_NODES),
            unkept: Cell::new(0),
            in_unkept: Cell::new(false),
            widths: RefCell::default(),
            kept: Rc::default(),
            outline_placements: RefCell::default(),
            empty: RefCell::default(),
            consulted: RefCell::default(),
            reads: Cell::default(),
            inline_drawn: RefCell::default(),
            inline_most: MAX_INLINE_ART_WORK,
            inline_strokes: true,
            placed_resources: RefCell::default(),
            pooled: None,
            pool: OnceCell::new(),
            art_ran_out: Cell::new(false),
            apart_repeats: RefCell::default(),
        }
    }

    /// [`Self::symbol_boxes`] that start with the art boxes, nesting depths and name index measured
    /// by the last such boxes made on this thread for the same symbols, and keep theirs for the next
    /// ones when dropped. The measurements are made again when a symbol's name or art, the symbols'
    /// 9-slice guides or natural sizes, which symbols are variants of others, a pattern's name or tile
    /// art, whether open paths are drawn without their fills, the inputs of the live geometry effects
    /// of clipping paths, or what envelopes measure type by have changed since.
    /// Measurements for the last [`KEPT_SETS`] sets of symbols are kept.
    pub(crate) fn kept_symbol_boxes(&self) -> KeptBoxes<'_> {
        self.kept_boxes(false)
    }

    /// The boxes to measure objects of this document by when they are measured again and again, such
    /// as for each pointer move. The art of the symbols they show is measured once on a thread, and
    /// again when the symbols, or what their art is measured by, change.
    pub fn node_boxes(&self) -> NodeBoxes<'_> {
        NodeBoxes { plain: self.symbol_boxes(), kept: OnceCell::new() }
    }

    /// Do this document and `other` measure the instances of a symbol by the same art? Compares what
    /// the measurements of [`Self::kept_symbol_boxes`] depend on, the art by identity, and measures
    /// nothing.
    pub fn same_symbol_art(&self, other: &Self) -> bool {
        let inputs = outside_inputs();
        KeptKey::of(self, inputs).is_of(other, inputs)
    }

    /// The boxes to measure `art` by when it shows a symbol instance, its opacity masks left out, and
    /// `None` for any other art. They start with the measurements that the last such boxes made on this
    /// thread for the same symbols kept, and keep theirs when dropped. Past [`MAX_ART_WORK`], turned
    /// and slanted instances are measured by their art's box as placed, which can be larger than the art.
    pub fn symbol_boxes_for<'a>(&'a self, art: &Node) -> Option<impl Deref<Target = SymbolBoxes<'a>> + use<'a>> {
        shows_symbol_instance(art).then(|| {
            let kept = self.kept_symbol_boxes();
            kept.geometric_work.set(Some(MAX_ART_WORK));
            kept
        })
    }

    /// [`Self::symbol_boxes`] that start with a copy of the measurements
    /// [`Self::kept_symbol_boxes`] would start with, and keep nothing themselves.
    pub(crate) fn symbol_boxes_from_kept(&self) -> SymbolBoxes<'_> {
        let mut kept = self.kept_boxes(true);
        kept.key = None;
        std::mem::replace(&mut kept.boxes, self.symbol_boxes())
    }

    /// [`Self::kept_symbol_boxes`], taking the kept measurements, or with `copy` copying them.
    fn kept_boxes(&self, copy: bool) -> KeptBoxes<'_> {
        let mut boxes = self.symbol_boxes();
        let inputs = outside_inputs();
        let found = KEPT
            .try_with(|k| {
                let mut k = k.try_borrow_mut().ok()?;
                let i = k.iter().position(|e| e.key.is_of(self, inputs))?;
                if copy {
                    let e = k.get(i)?;
                    Some(Kept {
                        key: e.key.clone(),
                        names: e.names.clone(),
                        measured: e.measured.clone(),
                        depths: e.depths.clone(),
                        outlined_layers: e.outlined_layers.clone(),
                        inline_drawn: e.inline_drawn.clone(),
                        apart_repeats: e.apart_repeats.clone(),
                    })
                } else {
                    Some(k.remove(i))
                }
            })
            .ok()
            .flatten();
        let key = match found {
            Some(e) => {
                if let Some(names) = e.names {
                    // The boxes were just made, so no index is set yet.
                    let _ = boxes.names.set(names);
                }
                *boxes.measured.get_mut() = e.measured;
                *boxes.depths.get_mut() = e.depths;
                *boxes.outlined_layers.get_mut() = e.outlined_layers;
                *boxes.inline_drawn.get_mut() = e.inline_drawn;
                *boxes.apart_repeats.get_mut() = e.apart_repeats;
                e.key
            }
            None => KeptKey::of(self, inputs),
        };
        KeptBoxes { boxes, key: Some(key), also: None }
    }

    /// Each symbol name of this document → the index of the first symbol of that name (the one a
    /// name finds).
    pub(crate) fn symbol_names(&self) -> SymbolNames {
        #[cfg(any(test, feature = "symbol-read-count"))]
        SYMBOLS_READ.with(|c| c.set(c.get() + self.symbols.len()));
        let mut names = HashMap::with_capacity(self.symbols.len());
        for (i, s) in self.symbols.iter().enumerate() {
            names.entry(s.name.clone()).or_insert(i);
        }
        names
    }
}

#[cfg(any(test, feature = "symbol-read-count"))]
thread_local! {
    /// How many symbol entries name indexing and inline graph validation have read on this thread.
    pub(crate) static SYMBOLS_READ: Cell<usize> = const { Cell::new(0) };
    /// How many art boxes [`SymbolBoxes::art`] has measured on this thread.
    static ART_BOXES_MEASURED: Cell<usize> = const { Cell::new(0) };
    /// How many boxes [`SymbolBoxes::shown_art`] has measured on this thread.
    static SHOWN_ART_MEASURED: Cell<usize> = const { Cell::new(0) };
    /// How many clip groups [`SymbolBoxes::is_empty_clip`] has searched for art on this thread.
    static CLIPS_SEARCHED: Cell<usize> = const { Cell::new(0) };
    /// How many symbols' art [`SymbolBoxes::outlines_a_layer`] has walked on this thread.
    static OUTLINED_LAYERS_SOUGHT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// How many objects in the art of symbols [`SymbolBoxes::own_art_draws_inline_repeat`] has looked at
    /// on this thread.
    static INLINE_REPEATS_SOUGHT: Cell<usize> = const { Cell::new(0) };
}

/// How many symbol entries name indexing and inline graph validation have read on this thread
/// (the `symbol-read-count` feature, dev-dependencies only).
#[cfg(any(test, feature = "symbol-read-count"))]
#[doc(hidden)]
pub fn symbols_read() -> usize {
    SYMBOLS_READ.with(Cell::get)
}

/// How many art boxes symbol boxes have measured on this thread (the `symbol-read-count`
/// feature, dev-dependencies only).
#[cfg(any(test, feature = "symbol-read-count"))]
#[doc(hidden)]
pub fn art_boxes_measured() -> usize {
    ART_BOXES_MEASURED.with(Cell::get)
}

impl<'a> SymbolBoxes<'a> {
    /// The document whose symbols these are.
    pub fn document(&self) -> &'a Document {
        self.note(Reads::Symbols);
        self.doc
    }

    /// A copy of the document with the symbols, patterns, images and swatches of its placed files
    /// that are read already, under the names the art of a placed document asks for once an effect
    /// or a live object expands it. Only files whose kept reads are all another caller's are read for
    /// it ([`crate::placed_document::set_read_scope`]). `None` when the document holds all of them,
    /// and while placed documents show as crossed boxes ([`crate::placed_document::Crossed`]).
    /// Made once, and again after a file is read, a read is let go or the files the caller may read
    /// change ([`crate::placed_document::reads_state`]), or when the brushed strokes in the symbols
    /// and patterns start or stop naming their file ([`crate::placed_document::BrushOwners`]).
    pub fn placed_resources(&self) -> Option<Arc<Document>> {
        if crate::placed_document::crossed() {
            return None;
        }
        let doc = self.document();
        let now = (crate::placed_document::reads_state(), crate::placed_document::names_brush_owners());
        let mut kept = self.placed_resources.borrow_mut();
        match &*kept {
            Some((made_at, d)) if *made_at == now => d.clone(),
            _ => kept.insert((now, doc.with_read_resources().map(Arc::new))).1.clone(),
        }
    }

    /// Runs `measure`, and returns with its result the most it read from these boxes.
    pub(crate) fn reading<R>(&self, measure: impl FnOnce() -> R) -> (R, Reads) {
        let was = self.reads.take();
        let r = measure();
        let reads = self.reads.replace(was);
        self.note(reads);
        (r, reads)
    }

    fn note(&self, reads: Reads) {
        self.reads.set(self.reads.get().max(reads));
    }

    /// New boxes for the same document, none measured yet and with none of the options set, that
    /// find symbols by name through the same index as these boxes ([`Self::symbol`]). Measuring
    /// objects one at a time in boxes of their own made this way measures them as boxes made by
    /// [`Document::symbol_boxes`] do, without reading the symbol list again.
    pub fn unmeasured(&self) -> SymbolBoxes<'a> {
        let doc: &'a Document = self.doc;
        let names = self.names.get_or_init(|| Arc::new(doc.symbol_names()));
        SymbolBoxes { kept: Rc::clone(&self.kept), ..doc.symbol_boxes().with_names(names) }
    }

    /// The index that these boxes find symbols by, for [`Document::symbol_boxes_by`].
    pub fn index(&self) -> SymbolIndex {
        SymbolIndex(Arc::clone(self.names.get_or_init(|| Arc::new(self.doc.symbol_names()))))
    }

    /// [`Self::unmeasured`], without making the symbol index when these boxes have not made it.
    pub(crate) fn unmeasured_without_index(&self) -> SymbolBoxes<'a> {
        let boxes = self.document().symbol_boxes();
        match self.names.get() {
            Some(names) => boxes.with_names(names),
            None => boxes,
        }
    }

    /// Runs `measure` with new boxes that measure exactly ([`Self::with_exact_geometry`]) within a
    /// small amount of work ([`MAX_APART_WORK`]), and says whether they ran out of it. Every
    /// measurement starts with the same amount and takes nothing from the work of these boxes, so its
    /// result does not depend on what was measured before. The measurements share the art boxes of
    /// symbols ([`ArtPool`]). `None`, without running `measure`, for boxes that measure exactly
    /// themselves and for those made by [`Self::pooled_boxes`], so that measurements do not start
    /// others at each level of nested symbols.
    pub(crate) fn measured_apart<R>(&self, measure: impl FnOnce(&SymbolBoxes<'a>) -> R) -> Option<(R, bool)> {
        if self.pooled.is_some() || self.measures_exact_geometry() {
            return None;
        }
        let boxes = self.pooled_boxes(Pooled::Apart);
        boxes.take_copy_room(self);
        let r = measure(&boxes);
        self.take_copy_room(&boxes);
        self.note(boxes.reads.get().min(Reads::Symbols));
        let work = boxes.placed_work(MAX_APART_WORK);
        self.with_pool(|pool| pool.work = pool.work.saturating_add(work));
        Some((r, boxes.ran_out()))
    }

    /// Whether these boxes ran out of work, or use an art box measured by boxes that did.
    fn ran_out(&self) -> bool {
        self.geometric_work_limit_hit() || self.art_ran_out.get()
    }

    /// New boxes for `pooled`, which share art boxes with these and with the others made from them.
    fn pooled_boxes(&self, pooled: Pooled) -> SymbolBoxes<'a> {
        // Layouts seldom read symbols, so they make the index when they do.
        let mut boxes = if pooled == Pooled::Layout && self.pooled.is_none() { self.unmeasured_without_index() } else { self.unmeasured() };
        boxes.pooled = Some(pooled);
        boxes.beside_brush_art = self.beside_brush_art;
        boxes.pool = OnceCell::from(Arc::clone(self.pool.get_or_init(Arc::default)));
        if pooled == Pooled::Apart {
            boxes.exact_geometry = true;
            boxes.geometric_work = Cell::new(Some(MAX_APART_WORK));
            boxes.sliced_most = MAX_APART_WORK;
            boxes.reach_left = Cell::new(MAX_APART_WORK);
            boxes.estimate_work = Cell::new(MAX_APART_WORK);
        }
        boxes
    }

    /// Runs `f` on the art boxes these boxes share. `f` measures nothing.
    fn with_pool<R>(&self, f: impl FnOnce(&mut ArtPool) -> R) -> R {
        f(&mut self.pool.get_or_init(Arc::default).lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The objects these boxes, which started with `work`, have placed.
    fn placed_work(&self, work: u64) -> u64 {
        work.saturating_sub(self.geometric_work.get().unwrap_or(0)).saturating_add(self.sliced_placed.get())
    }

    /// [`Self::measured_art`] for boxes made by [`Self::pooled_boxes`] for `pooled`, once for all the
    /// boxes that share it. New boxes measure it, with nothing of the work these have left.
    fn pooled_art(&self, pooled: Pooled, name: &str) -> Option<ArtBox> {
        let known = self.with_pool(|pool| pool.art(pooled).get(name).copied());
        let (b, ran_out) = known.unwrap_or_else(|| {
            let boxes = self.pooled_boxes(pooled);
            let limit = boxes.geometric_work.get().unwrap_or(0);
            boxes.take_copy_room(self);
            let art = (boxes.measured_art(name), boxes.ran_out());
            self.take_copy_room(&boxes);
            let read = self.depth(name).and(self.symbol_art(name)).map_or(0, |art| placement_work(art, false, true, true));
            let work = boxes.placed_work(limit).saturating_add(read);
            self.with_pool(|pool| {
                pool.work = pool.work.saturating_add(work);
                pool.art(pooled).insert(name.to_string(), art);
            });
            art
        });
        self.art_ran_out.set(self.art_ran_out.get() || ran_out);
        b
    }

    /// The box that `measure` gives for Repeat `r` with [`Self::measured_apart`], and whether the
    /// work ran out. The box is kept only when [`ApartRepeats::keep`] has room within the byte limit
    /// and [`KEPT_REPEATS`]. [`KeptBoxes`] can carry it over to the next boxes. If it cannot be kept,
    /// it is measured again.
    pub(crate) fn repeat_measured_apart(&self, r: &RepeatSpec, measure: impl FnOnce(&SymbolBoxes<'a>) -> Option<Rect>) -> Option<ApartBox> {
        let key: Vec<usize> = r.source.iter().map(|n| Arc::as_ptr(n) as usize).collect();
        let kept = self.apart_repeats.borrow_mut().get(&key, &r.kind);
        if let Some(kept) = kept {
            self.note(Reads::Symbols);
            return Some(kept);
        }
        let measured = self.measured_apart(measure)?;
        self.apart_repeats.borrow_mut().keep(key, r, measured);
        Some(measured)
    }

    /// Boxes that lay out the copies of a Repeat measured with these boxes. They give the geometric
    /// boxes that those [`crate::pattern::RepeatSpec::expand`] uses do. They share the art boxes of
    /// symbols ([`ArtPool`]), so the copies of nested Repeats do not measure the art again.
    pub(crate) fn own_layout_boxes(&self) -> SymbolBoxes<'a> {
        self.pooled_boxes(Pooled::Layout)
    }

    /// [`Self::own_layout_boxes`] for boxes made by [`Self::pooled_boxes`], and otherwise
    /// [`Document::kept_symbol_boxes`].
    pub(crate) fn layout_boxes(&self) -> KeptBoxes<'a> {
        match self.pooled {
            Some(_) => KeptBoxes { boxes: self.own_layout_boxes(), key: None, also: None },
            None => self.document().kept_symbol_boxes(),
        }
    }

    /// Makes these boxes find symbols by `names` ([`Document::symbol_names`]), made from the
    /// document's symbols while they had the names and order they have now.
    pub(crate) fn with_names(self, names: &Arc<SymbolNames>) -> Self {
        let _ = self.names.set(names.clone());
        self
    }

    /// Makes these boxes start with what other boxes of the same symbols measured
    /// ([`Self::into_shared`]), so that they do not read that art again.
    pub(crate) fn with_shared(self, shared: SharedArt) -> Self {
        self.measured.replace(shared.measured);
        self.depths.replace(shared.depths);
        self
    }

    /// The art boxes measured so far and the nesting depths of those symbols. Art boxes whose
    /// measuring places art within a budget the boxes share are left out, as [`KeptBoxes`] leaves
    /// them out, with their depths: boxes that measure that art again count it again. Boxes that needed
    /// more than they may copy ([`Self::copying_at_most`]) give only the art boxes they started with
    /// ([`Self::with_shared`]), because the ones they measured can be estimates.
    pub(crate) fn into_shared(self) -> SharedArt {
        let ran_out = self.copy_limited.get();
        let (mut measured, mut depths) = (self.measured.into_inner(), self.depths.into_inner());
        for name in self.unshared.into_inner() {
            measured.remove(&name);
            depths.remove(&name);
        }
        if ran_out {
            for name in self.measured_limited.into_inner() {
                measured.remove(&name);
            }
            depths.retain(|name, _| measured.contains_key(name));
        }
        SharedArt { measured, depths }
    }

    /// The first symbol of the document named `name`, found in time independent of the number of
    /// symbols after the first lookup.
    pub fn symbol(&self, name: &str) -> Option<&'a Symbol> {
        self.note(Reads::Symbols);
        let doc: &'a Document = self.doc;
        let names = self.names.get_or_init(|| Arc::new(doc.symbol_names()));
        let i = *names.get(name)?;
        match doc.symbols.get(i) {
            Some(s) if s.name == name => Some(s),
            // Names that no longer match the symbols: the first symbol of that name.
            _ => doc.symbols.iter().find(|s| s.name == name),
        }
    }

    /// The art of the first symbol of the document named `name` ([`Self::symbol`]).
    pub(crate) fn symbol_art(&self, name: &str) -> Option<&'a Arc<Node>> {
        self.symbol(name).map(|s| &s.art)
    }

    /// Whether the art of the symbol named `name` holds nothing with a box but guides, template
    /// layers, hidden members of layers and groups, and instances of other such symbols, so that its
    /// instances print and export nothing. False without such a symbol. When symbols in
    /// the art hold themselves or nest too deep ([`Self::depth`]), every instance counts as art.
    pub fn is_empty(&self, name: &str) -> bool {
        if let Some(empty) = self.empty.borrow().get(name) {
            return *empty;
        }
        // The walk recurses once for each nested symbol. Art it can't follow is measured alone.
        let walks = self.depth(name).is_some();
        let empty = self.symbol_art(name).is_some_and(|art| if walks { !self.holds_box(art, false) } else { art.geometric_bounds().is_none() });
        self.empty.borrow_mut().insert(name.to_string(), empty);
        empty
    }

    /// Whether `n` is or holds an object that [`Self::is_empty`] looks for. `source`: `n` is in a
    /// blend, envelope, repeat or Intertwine object, where hidden objects and guides count too, since
    /// the art made from them can paint.
    fn holds_box(&self, n: &Node, source: bool) -> bool {
        match &n.kind {
            NodeKind::Layer { template: true, .. } => false,
            NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => {
                n.editing_children().iter().any(|c| (source || (c.visible && !c.is_guide())) && self.holds_box(c, source))
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Intertwine { .. } => {
                n.editing_children().iter().any(|c| self.holds_box(c, true))
            }
            NodeKind::Repeat(r) => r.repeated().iter().any(|c| self.holds_box(c, true)),
            NodeKind::SymbolInstance { symbol, .. } => !self.is_empty(symbol),
            _ => n.geometric_bounds().is_some(),
        }
    }

    /// Makes these boxes measure every symbol instance as [`Node::reach_bounds_with`] does, by its
    /// art box alone. An instance that scales or turns stroked art then measures a little larger
    /// than with [`Node::visual_bounds_with`], and its art is not transformed to measure it, except
    /// for an instance that scales the strokes in its art ([`Node::art_stroke_scale`]). The
    /// visual box of an instance placed through 9-slice guides holds the art box placed by each
    /// cell's map ([`crate::NineSliceMap::placement_bounds`]). An instance whose art holds an
    /// instance of a symbol with 9-slice guides at any depth is measured as its art placed by its
    /// transform ([`Self::sliced_visual`]).
    pub fn quick(self) -> Self {
        self.quick.set(true);
        self
    }

    /// Makes these boxes copy at most `room` objects of symbol art to measure it, less the objects
    /// they read to find how deep symbols nest. Past that, what they measure is an estimate, and
    /// [`Self::spent_of`] returns `None`.
    pub(crate) fn copying_at_most(self, room: u64) -> Self {
        self.copy_room.set(Some(room));
        self
    }

    /// Takes `most` objects, which measuring is about to copy, from what these boxes may copy
    /// ([`Self::copying_at_most`]). False when they may not. Without a limit, `most` is not counted.
    fn may_copy(&self, most: impl FnOnce() -> u64) -> bool {
        if self.copy_room.get().is_none() {
            return true;
        }
        if self.copy_limited.get() {
            return false;
        }
        // Counting can measure art, which takes from the same room.
        let most = most();
        let left = self.copy_room.get().filter(|_| !self.copy_limited.get()).and_then(|room| room.checked_sub(most));
        match left {
            Some(_) => self.copy_room.set(left),
            None => self.copy_limited.set(true),
        }
        left.is_some()
    }

    /// [`Self::may_copy`] for a copy of `art`.
    fn may_copy_art(&self, art: &Node) -> bool {
        self.may_copy(|| copied_objects(art))
    }

    /// [`pruned_drawn_art`], taking each group it copies from what these boxes may copy
    /// ([`Self::may_copy`]). Groups past that keep their hidden members. Returns `None` when the
    /// pruned art has no geometric box.
    fn pruned(&self, art: &Node) -> Option<Node> {
        self.pruned_in(art, false).filter(|n| n.geometric_bounds().is_some())
    }

    /// Prunes `art` within the same copy allowance as [`Self::pruned`], keeping the result even
    /// when it has no geometric box. `painted` marks art in a clipping path or in a group or layer
    /// that paints its members along their shapes ([`without_undrawn_members`]).
    pub(crate) fn pruned_in(&self, art: &Node, painted: bool) -> Option<Node> {
        without_undrawn_members([art], painted, &|| self.may_copy(|| 1)).map(|[n]| n)
    }

    /// Reserves a temporary copy of `n` for a 9-slice cell, then charges the work of measuring it.
    /// Boxes that measure drawn envelopes use the work allowance of [`Self::with_shrunk_grids`].
    /// Other boxes use the geometric work allowance. This returns `None` if either reservation fails.
    pub(crate) fn charge_cell(&self, n: &Node) -> Option<()> {
        self.may_copy_art(n).then_some(())?;
        if self.measures_drawn_envelopes() {
            return self.charge_shrunk_copy(crate::pattern::placed_copy_work(&[Arc::new(n.clone())], self)).then_some(());
        }
        self.charge_geometric_work(placement_work(n, self.measures_exact_geometry(), true, self.charges_repeats()))
    }

    /// Gives these boxes what `other`, boxes of the same symbols, may still copy
    /// ([`Self::copying_at_most`]). Whichever of the two measures next has the room that is left.
    fn take_copy_room(&self, other: &Self) {
        self.copy_room.set(other.copy_room.get());
        self.copy_limited.set(other.copy_limited.get());
    }

    /// How many of the `room` objects given to [`Self::copying_at_most`] these boxes have used: the
    /// objects of symbol art they copied, and those they read to find how deep symbols nest. `None`
    /// when they needed more.
    pub(crate) fn spent_of(&self, room: u64) -> Option<u64> {
        self.copy_room.get().filter(|_| !self.copy_limited.get()).map(|left| room.saturating_sub(left))
    }

    /// Measure transformed symbol geometry through nested placements for exact sizing.
    /// Callers must check [`Self::geometric_work_limit_hit`] before using the result.
    pub fn with_exact_geometry(mut self) -> Self {
        self.exact_geometry = true;
        self
    }

    /// Makes the geometric boxes measured with these boxes take in an envelope where it draws the
    /// art of the symbol instances in it ([`crate::live::envelope_drawn_bounds`]), which can be past
    /// its surface: in symbol art, blends, repeats and other envelopes too. An instance that shrinks
    /// a Grid below its minimum pitch has a box grown to hold the tiles
    /// ([`Self::with_shrunk_grids`]). The frames of symbol art ([`Self::art_bounds`]) and the places
    /// of a repeat's copies stay as they are.
    pub(crate) fn with_drawn_envelopes(mut self) -> Self {
        self.drawn_envelopes = true;
        self
    }

    /// Makes these boxes grow the visual box of each symbol instance whose art holds brushed
    /// strokes by as far as their brush art can paint past it, which `reach` measures
    /// (`vectorcraft_brush::instance_reach`). The visual boxes of the groups, layers and live
    /// objects that hold such an instance grow with it.
    pub fn with_brush_art(self, reach: BrushReach) -> Self {
        self.brush_art.set(Some(reach));
        self
    }

    /// Makes these boxes, which have measured nothing yet, leave no room for the miter spikes of the brushed
    /// strokes in live objects and symbol art: the caller adds the brush art, which these strokes draw in
    /// place of their line. For art in which the document has the brush of every brushed stroke.
    pub fn beside_brush_art(self) -> Self {
        SymbolBoxes { beside_brush_art: true, ..self }
    }

    /// Whether these boxes were made by [`Self::beside_brush_art`].
    pub(crate) fn measures_beside_brush_art(&self) -> bool {
        self.beside_brush_art
    }

    /// Whether these boxes were made by [`Self::with_brush_art`].
    pub(crate) fn leaves_brush_room(&self) -> bool {
        self.brush_art.get().is_some()
    }

    /// Makes these boxes measure the visual box of each symbol instance without the strokes in
    /// its art: the art's geometric box placed by the instance's transform, grown by the
    /// instance's own strokes. The strokes in the art keep their weight when the instance scales,
    /// unless the instance scales them ([`Node::art_stroke_scale`]). The visual boxes of the groups, layers and live objects that hold an instance do not include
    /// those strokes either.
    pub fn without_art_strokes(self) -> Self {
        self.art_strokes.set(false);
        self
    }

    /// Whether instances are measured with the strokes in their art: false in boxes made by
    /// [`Self::without_art_strokes`], except while symbol art is measured.
    pub(crate) fn art_strokes(&self) -> bool {
        self.art_strokes.get()
    }

    /// The art box of the symbol named `name`, with the instances in the art measured by their own
    /// art boxes. Returns `None` when [`Self::depth`] is `None` and when the art has no finite
    /// bounds: instances of the symbol are then measured by [`SYMBOL_SQUARE`].
    pub(crate) fn art(&self, name: &str) -> Option<ArtBox> {
        let cached = self.measured.borrow().get(name).copied();
        let b = cached.unwrap_or_else(|| {
            let b = match self.pooled {
                Some(pooled) => self.pooled_art(pooled, name),
                None => self.measured_art(name),
            };
            self.measured.borrow_mut().insert(name.to_string(), b);
            if b.is_some_and(|b| b.sliced || b.estimated) {
                self.unshared.borrow_mut().push(name.to_string());
            }
            if self.copy_room.get().is_some() {
                self.measured_limited.borrow_mut().push(name.to_string());
            }
            b
        });
        // Art that shows symbols with 9-slice guides is measured by `sliced_visual`.
        self.note(if b.is_some_and(|b| b.sliced || b.estimated) { Reads::SharedWork } else { Reads::Symbols });
        if b.is_some()
            && let Some(seen) = self.consulted.borrow_mut().as_mut()
            && !seen.contains(name)
        {
            seen.insert(name.to_string());
        }
        b
    }

    /// Measures the art box that [`Self::art`] keeps.
    fn measured_art(&self, name: &str) -> Option<ArtBox> {
        #[cfg(any(test, feature = "symbol-read-count"))]
        ART_BOXES_MEASURED.with(|c| c.set(c.get() + 1));
        let measure = |art: &Arc<Node>| self.in_art(|| self.with_frames(false, || art_box(art, &self.drawn_art(name, art), self)));
        let art = self.with_all_copy_work(|| self.measure_art(name, measure)).flatten()?;
        Some(ArtBox { frame: self.doc.kept_slice_boxes.get(name).unwrap_or(art.frame), ..art })
    }

    /// How far the strokes in the inline graphics of type `t` can paint past the room the layout
    /// gives the graphics, in document space. The layout measures art with its strokes shrunk with
    /// it to its natural size ([`Document::symbol_art_bounds`]), and the strokes draw at their own
    /// weight there, scaled by the type alone ([`crate::InlinePlacement`]). Graphics in vertical type
    /// are measured both upright and turned with a column. For type on a path, whose layout turns each
    /// graphic by the path, this is an estimate that holds their corners at any angle. Type that
    /// Dynamic Text or Shrink Text to Fit scales is measured at the size it is drawn at
    /// ([`crate::TextObject::fit_scale`]).
    pub fn inline_outset(&self, t: &crate::TextObject) -> f64 {
        self.inline_outset_in(t, Affine::IDENTITY)
    }

    /// [`Self::inline_outset`] along the axes of the frame `frame` maps document coordinates to,
    /// past the box of the room measured in that frame.
    pub fn inline_outset_in(&self, t: &crate::TextObject, frame: Affine) -> f64 {
        use std::f64::consts::{FRAC_PI_2, SQRT_2};
        if !self.inline_strokes {
            return 0.0;
        }
        let xf = frame * t.xf;
        let fit = t.fit_scale();
        let past = t.runs.iter().filter_map(|r| {
            let graphic = r.inline.as_ref()?;
            let room = graphic.bounds?;
            let size = Affine::scale(graphic.safe_scale() * r.style.size * fit / room.height());
            let past = |placed: Affine| self.inline_past(&graphic.symbol, room, placed);
            let mut outset = past(xf * size);
            if t.vertical {
                outset = outset.max(past(xf * Affine::rotate(FRAC_PI_2) * size));
            }
            if matches!(t.kind, crate::TextKind::OnPath { .. }) {
                // The corners of a square turned by an eighth reach this much farther, and those of
                // one that a path effect slants, as much again.
                let turned = match t.path_effect {
                    crate::PathEffect::Rainbow | crate::PathEffect::StairStep => SQRT_2,
                    crate::PathEffect::Skew | crate::PathEffect::Ribbon3d | crate::PathEffect::Gravity => 2.0,
                };
                // The strokes of symbol instances in the art do not grow with the type, and a room that
                // holds them upright can be too small for their corners, so both sizes count.
                let stretch = max_stretch(xf);
                outset = outset.max(past(Affine::scale(stretch) * size).max(past(size) * stretch) * turned);
            }
            Some(outset)
        });
        past.filter(|o| o.is_finite()).fold(0.0, f64::max)
    }

    /// The farthest [`Self::inline_outset`] of `t` once it is turned by any angle and not enlarged, as
    /// the copies of a Repeat and the instances of a symbol that shows `t` can draw it. A box that
    /// holds the paint of an upright graphic holds it at any angle when it is grown by √2 times as
    /// much. The strokes of symbol instances in the art keep their weight in shrunk type, and reach
    /// farther past the smaller room.
    pub(crate) fn inline_reach(&self, t: &crate::TextObject) -> f64 {
        const SHRUNK: f64 = 1e-3;
        let [a, b, ..] = t.xf.as_coeffs();
        // The frame that shows the type upright.
        let upright = Affine::rotate(-b.atan2(a));
        let most = self.inline_outset_in(t, upright).max(self.inline_outset_in(t, Affine::scale(SHRUNK) * upright));
        (most * std::f64::consts::SQRT_2).max(self.inline_outset(t))
    }

    /// How far the art of the symbol named `name` paints past `room`, its room at its natural size,
    /// both placed by the linear part of `placed`.
    fn inline_past(&self, name: &str, room: Rect, placed: Affine) -> f64 {
        let [a, b, c, d, ..] = placed.as_coeffs();
        let k = (a * d - b * c).abs().sqrt();
        if !(k.is_finite() && k > 0.0) {
            return 0.0;
        }
        // The room and the drawn art grow evenly with the type, so all its sizes share a measure. The
        // strokes of symbol instances in the art keep their weight, so that art is measured at each
        // size.
        let shared = if self.depth(name).is_some_and(|nested| nested > 0) { 1.0 } else { k };
        let linear = [a, b, c, d].map(|v| (v / shared * 1e9).round() / 1e9);
        let Some(drawn) = self.inline_drawn(name, linear) else { return 0.0 };
        let [a, b, c, d] = linear;
        let room = Affine::new([a, b, c, d, 0.0, 0.0]).transform_rect_bbox(room);
        let past = (room.x0 - drawn.x0).max(room.y0 - drawn.y0).max(drawn.x1 - room.x1).max(drawn.y1 - room.y1);
        // What rounding leaves is not past the room.
        if past > 1e-6 { shared * past } else { 0.0 }
    }

    /// The box of what type drawn through the linear map `linear` paints of the art of the symbol
    /// named `name`, at its natural size, around the graphic's origin. `None` when it draws nothing.
    /// It leaves out the overhang of inline graphics in the art's own type: they grow with that type,
    /// whose box in the art holds it.
    fn inline_drawn(&self, name: &str, linear: [f64; 4]) -> Option<Rect> {
        self.note(Reads::Symbols);
        let key = (name.to_string(), linear.map(f64::to_bits));
        if let Some(known) = self.inline_drawn.borrow().get(&key) {
            return *known;
        }
        let drawn = self.depth(name).and(self.symbol_art(name)).and_then(|art| {
            let [a, b, c, d] = linear;
            if !self.may_copy_art(art) {
                return None;
            }
            let mut placed = Node::clone(&self.drawn_art(name, art));
            self.doc.inline_placement(name, Affine::new([a, b, c, d, 0.0, 0.0])).place(&mut placed);
            let mut work = self.inline_most;
            if self.expand_instances(&mut placed, &mut work) {
                return placed.visual(None);
            }
            // New boxes, so that the measuring work these have left does not matter.
            let boxes = SymbolBoxes { inline_strokes: false, ..self.unmeasured() };
            // What they copy still counts.
            boxes.take_copy_room(self);
            let drawn = placed.visual(Some(&boxes));
            self.take_copy_room(&boxes);
            drawn
        });
        if self.inline_drawn.borrow().len() < MAX_MEASURED_PLACEMENTS {
            self.inline_drawn.borrow_mut().insert(key, drawn);
        }
        drawn
    }

    /// Puts a group of the art they show in the place of the symbol instances in `n` at any depth, at
    /// most `work` objects of it, so that the art can be measured without these boxes. 9-slice guides
    /// are not applied, and an instance that is a clipping path, which clips nothing, stays. Returns
    /// whether `work` was enough: false when it left an instance in place whose art has yet to be
    /// measured. Once a copy was refused ([`Self::copying_at_most`]), it leaves the instances in place
    /// and returns true: nothing more is measured.
    fn expand_instances(&self, n: &mut Node, work: &mut u64) -> bool {
        if self.copy_limited.get() {
            return true;
        }
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
            let Some(art) = self.depth(symbol).and(self.symbol_art(symbol)) else { return true };
            let Some(left) = work.checked_sub(placement_work(art, false, true, false)) else { return false };
            // The art is copied to show what the instance changes in it, and again to place it.
            if !self.may_copy(|| changed_objects(art, n).saturating_add(copied_objects(art))) {
                return true;
            }
            *work = left;
            let art = crate::symbol_overrides::dynamic_art(art, n);
            let shown = transformed(&self.pruned(&art).unwrap_or(art), *xf);
            let mut group = Node::group(n.id, vec![Arc::new(shown)]);
            group.appearance = n.appearance.clone();
            *n = group;
        }
        let clip = n.clipping_path_index();
        let mut all = true;
        for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
            if Some(i) != clip {
                all &= self.expand_instances(Arc::make_mut(c), work);
            }
        }
        all
    }

    /// Runs `measure`, and returns the names of the symbols whose art boxes it took from these
    /// boxes, the art of symbols it measured left out: the symbols whose art the instances it
    /// measured are measured by.
    pub(crate) fn consulted(&self, measure: impl FnOnce()) -> HashSet<String> {
        let was = self.consulted.replace(Some(HashSet::new()));
        measure();
        self.consulted.replace(was).unwrap_or_default()
    }

    /// Runs `measure` on the art of the symbol named `name`. Returns `None` when [`Self::depth`]
    /// is `None` and once a copy was refused ([`Self::copying_at_most`]), without running it.
    pub fn measure_art<R>(&self, name: &str, measure: impl FnOnce(&Arc<Node>) -> R) -> Option<R> {
        if self.copy_limited.get() {
            return None;
        }
        self.depth(name)?;
        // Finding the depth reads symbol art, which can pass the room for copies.
        if self.copy_limited.get() {
            return None;
        }
        let art = self.symbol_art(name)?;
        self.runs.set(self.runs.get() + 1);
        Some(measure(art))
    }

    /// How many times [`Self::measure_art`] has run a measure on symbol art for these boxes, the
    /// measures behind the cached art boxes and placed visual boxes included.
    pub fn art_measured(&self) -> usize {
        self.runs.get()
    }

    /// The geometric box of the art of the symbol named `name` in symbol space, hidden objects
    /// included, with the instances in the art measured by their own art boxes: the box the
    /// symbol's 9-slice guides cut. Instances are measured by what the art draws, without its
    /// hidden objects. `None` when [`Self::art`] is `None`: instances of the symbol are then
    /// measured by [`SYMBOL_SQUARE`].
    pub fn art_bounds(&self, name: &str) -> Option<Rect> {
        self.art(name).map(|a| a.frame)
    }

    /// Measure the symbol's transformed artwork when its axes are oblique to the measuring axes
    /// or an exact query cannot use its cached box because of nested placements or live geometry that rebuilds.
    /// Reuse measurements for nested placements. A full cache leaves later measurements
    /// uncached. The separate work limit can fall back to art boxes on very complex drawings.
    /// Returns `None` while measuring frames so that [`Self::placed_art_box`] uses the full frame,
    /// including hidden objects.
    pub(crate) fn placed_geometric(&self, name: &str, xf: Affine) -> Option<Rect> {
        if self.quick.get() || self.frames.get() {
            return None;
        }
        let [a, b, c, d, ..] = xf.as_coeffs();
        let linear = [a, b, c, d];
        if keeps_axes(linear) && !(self.exact_geometry && self.art(name).is_some_and(|art| art.needs_transformed_geometry(linear))) {
            return None;
        }
        self.measure_placement(name, xf, Affine::IDENTITY, false)
    }

    /// The preview box for an exact query, with the work-limit status set if it uses an estimate.
    pub(crate) fn rebuilt_visual(&self, name: &str, xf: Affine, art: ArtBox) -> Option<Rect> {
        if !self.exact_geometry || self.quick.get() {
            return None;
        }
        let [a, b, c, d, ..] = xf.as_coeffs();
        let linear = [a, b, c, d];
        let sliced = art.sliced || self.slice_map(name, xf).is_some();
        let strokes = self.art_strokes();
        // Without strokes that reach past it, the art can still be drawn past its geometric box: by an
        // envelope that draws symbol art past its surface.
        let boxed = art.reach == 0.0 && art.visual == art.geometric;
        if (!strokes || boxed) && !sliced && keeps_axes(linear) && !art.needs_transformed_geometry(linear) {
            return Some(xf.transform_rect_bbox(art.geometric));
        }
        // Quick stroke estimates can differ from the outline even for a translated symbol.
        // Placement measurements are cached separately and reused across translations.
        let bounds = self.measure_placement(name, xf, Affine::IDENTITY, strokes);
        Some(bounds.unwrap_or_else(|| self.placement_bounds_estimate(name, art, xf, Affine::IDENTITY, strokes.then_some(1.0))))
    }

    /// The visual box of the whole instance when its paints change placement through guides.
    pub(crate) fn repainted_visual(&self, inst: &Node, name: &str, xf: Affine) -> Option<Rect> {
        let strokes = self.art_strokes();
        if self.quick.get() || self.frames.get() || strokes && crate::symbol_overrides::scales_art_strokes(inst) {
            return None;
        }
        let paints = self.moved_paints(inst, name, xf)?;
        self.measure_repainted(inst, name, paints, xf, Affine::IDENTITY, strokes).filter(|_| !self.geometric_work_limit_hit())
    }

    /// What the paints of instance `inst` of the symbol named `name`, placed by `xf`, add to the visual
    /// box of its unpainted art where [`Self::repainted_visual`] is `None`: [`Self::shown_by_paint`] and,
    /// when the paints change placement through guides, the repainted geometric box
    /// ([`Self::guided_box`]) grown by the reach of the art's strokes.
    pub(crate) fn painted_visual(&self, inst: &Node, name: &str, xf: Affine) -> Option<Rect> {
        let shown = self.shown_by_paint(inst, name, xf, Affine::IDENTITY, true);
        let moved = self.moved_paints(inst, name, xf).and_then(|_| {
            let art = self.art(name)?;
            let reach = if self.art_strokes() { art.placed_reach(self.placed_stretch(name, xf), inst.art_stroke_scale()) } else { 0.0 };
            Some(self.guided_box(inst, name, art, xf)?.inflate(reach, reach))
        });
        craft_geom::union_opt(shown, moved)
    }

    /// The visual box, in `frame`, of instance `inst` of the symbol named `name`, placed by `xf`,
    /// which draws the strokes in its art scaled by [`Node::art_stroke_scale`]: its art as the
    /// instance shows it, placed by `xf` as the canvas places it (through its 9-slice guides when it
    /// has them) and measured in `frame`. Boxes made by [`Self::quick`] give an estimate instead: the
    /// art's box placed by `xf` and grown by the art's reach. The reach grows by the scale above 1
    /// and keeps its full value at smaller scales, and the reach of character paint grows as `xf`
    /// stretches the art ([`ArtBox::placed_reach`]). Quick boxes also include any bounds measured
    /// for nested 9-slice art within the work limit, grown by the increase in reach. For instances
    /// without overrides, the art is placed once for each scale and each linear part of `xf` and
    /// `frame`. Each placement is charged to the measuring work ([`MAX_SYMBOL_NODES`]), the pieces
    /// placed through 9-slice guides included. Once that is spent, or when placing the art through
    /// its guides would make too many objects, the estimate is given and
    /// [`Self::bounds_work_limit_hit`] is set.
    pub(crate) fn stroke_scaled_visual(&self, inst: &Node, name: &str, xf: Affine, art: ArtBox, frame: Affine) -> Rect {
        let k = inst.art_stroke_scale();
        let estimate = || {
            let bounds = self.placement_bounds_estimate(name, art, xf, frame, Some(k));
            self.shown_art(inst, name, true).map_or(bounds, |shown| bounds.union(self.shown_estimate(name, shown, xf, frame, Some(k))))
        };
        if self.quick.get() {
            let mut bounds = estimate();
            if art.sliced
                && let Some(placed) = self.sliced_visual(name, xf)
            {
                let extra = art.reach * (k.max(1.0) - 1.0);
                bounds = bounds.union(frame.transform_rect_bbox(placed.inflate(extra, extra)));
            }
            return bounds;
        }
        self.note(Reads::SharedWork);
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let [p, q, r, s, ..] = frame.as_coeffs();
        let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
        let axes = Affine::new([p, q, r, s, 0.0, 0.0]);
        let shared = inst.extras().symbol_overrides.is_empty();
        let key = ((name.to_string(), [a, b, c, d].map(f64::to_bits)), [p, q, r, s].map(f64::to_bits), k.to_bits());
        let cached = if shared { self.stroke_scaled.borrow().get(&key).copied() } else { None };
        let measured = cached.unwrap_or_else(|| {
            let measured = self
                .measure_art(name, |art| {
                    self.charge_geometric_work(placement_work(art, self.measures_exact_geometry(), true, self.charges_repeats()))?;
                    if !self.may_copy(|| changed_objects(art, inst)) {
                        return None;
                    }
                    // Overrides use member positions in the whole art, and slicing uses its bounds.
                    let art = crate::symbol_overrides::dynamic_art(art, inst);
                    // The boxes that measure the guides' art have the room that is left for copies
                    // until the art is placed, and the pieces that the guides place are taken from it.
                    let boxes = self.doc.symbol_boxes().quick();
                    boxes.take_copy_room(self);
                    let reserve = |most| self.charge_geometric_work(most).is_some() && boxes.may_copy(|| most);
                    let whole = || if boxes.slice_map(name, linear).is_some() { 0 } else { copied_objects(&art) };
                    let placed = if boxes.may_copy(whole) { self.doc.place_symbol_art_with(&boxes, name, &art, linear, reserve) } else { None };
                    self.take_copy_room(&boxes);
                    if self.copy_limited.get() {
                        return None;
                    }
                    let Some(placed) = placed else {
                        self.mark_preview_work_limit();
                        return None;
                    };
                    let placed = self.pruned(&placed).unwrap_or(placed);
                    // Brush reach is added by the outer instance.
                    let brush = self.brush_art.take();
                    let visual = placed.bounds_in_frame(self, axes, true);
                    self.brush_art.set(brush);
                    visual
                })
                .flatten();
            if shared && !self.geometric_work_limit_hit() && self.stroke_scaled.borrow().len() < MAX_MEASURED_PLACEMENTS {
                self.stroke_scaled.borrow_mut().insert(key, measured);
            }
            measured
        });
        measured.map_or_else(estimate, |r| r + (frame * Point::new(e, f)).to_vec2())
    }

    /// Measure live artwork after instance `inst` of the symbol named `name` places it by `xf` in
    /// the document, in the requested box axes.
    pub(crate) fn live_placement_in_frame(&self, inst: &Node, name: &str, xf: Affine, frame: Affine, visual: bool) -> Option<Rect> {
        if self.quick.get() {
            return None;
        }
        let art = self.art(name)?;
        let strokes = visual && self.art_strokes();
        if !(art.rebuilds_when_scaled || strokes && (art.sliced || self.slice_map(name, xf).is_some())) {
            return None;
        }
        // The definition's placement does not show the strokes an instance scales in its art.
        if strokes && crate::symbol_overrides::scales_art_strokes(inst) {
            return Some(self.stroke_scaled_visual(inst, name, xf, art, frame));
        }
        let bounds = match self.moved_paints(inst, name, xf) {
            Some(paints) => self.measure_repainted(inst, name, paints, xf, frame, strokes),
            None => self.measure_placement(name, xf, frame, strokes),
        };
        let bounds = bounds.unwrap_or_else(|| self.placement_bounds_estimate(name, art, xf, frame, strokes.then_some(1.0)));
        Some(self.shown_by_paint(inst, name, xf, frame, visual).map_or(bounds, |b| b.union(bounds)))
    }

    /// The box, in `frame`, of the groups in the art of the symbol named `name` that draw only with
    /// the paint overrides of instance `inst`, placed by `xf`
    /// ([`crate::symbol_overrides::groups_shown_by_paint`]): the art boxes, which all instances of the
    /// symbol share, leave them out. The box is geometric, or with `visual` grown by their strokes
    /// in boxes that measure the strokes in art ([`Self::art_strokes`]). It then also holds the
    /// objects that the overrides paint farther than the art does
    /// ([`crate::symbol_overrides::parts_widened_by_paint`]). `None` when there are none,
    /// while [`Self::measuring_frames`] runs, since the frame holds all of the art, and with strokes
    /// for an instance that scales them, which [`Self::stroke_scaled_visual`] measures.
    /// Placing the groups is charged to the measuring work ([`MAX_SYMBOL_NODES`]), including pieces
    /// placed through 9-slice guides. Boxes made by [`Self::quick`], and boxes that ran out of that work,
    /// give an estimate made from [`Self::shown_art`].
    pub(crate) fn shown_by_paint(&self, inst: &Node, name: &str, xf: Affine, frame: Affine, visual: bool) -> Option<Rect> {
        let strokes = visual && self.art_strokes();
        if self.frames.get() || strokes && crate::symbol_overrides::scales_art_strokes(inst) {
            return None;
        }
        let shown = self.shown_art(inst, name, strokes)?;
        if !self.quick.get() {
            self.note(Reads::SharedWork);
            if let Some(placed) = self.place_shown(inst, name, xf, frame, strokes) {
                return Some(placed);
            }
        }
        Some(self.shown_estimate(name, shown, xf, frame, strokes.then_some(1.0)))
    }

    /// The box, in `frame`, of the objects [`Self::shown_by_paint`] measures, each placed by `xf`.
    /// They are placed once for the instances that differ only in where they are and in paint
    /// that leaves the box alone. `None` when the measuring work runs out.
    fn place_shown(&self, inst: &Node, name: &str, xf: Affine, frame: Affine, strokes: bool) -> Option<Rect> {
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let [p, q, r, s, ..] = frame.as_coeffs();
        let by = (frame * Point::new(e, f)).to_vec2();
        let placing = ((name.to_string(), [a, b, c, d].map(f64::to_bits)), [p, q, r, s].map(f64::to_bits), strokes);
        let key = (placing, crate::symbol_overrides::paint_key(&inst.extras().symbol_overrides));
        if let Some(placed) = self.shown_placements.borrow().get(&key) {
            return Some(*placed + by);
        }
        self.geometric_work.get()?;
        let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
        let axes = Affine::new([p, q, r, s, 0.0, 0.0]);
        let map = self.slice_map(name, linear);
        let art = self.symbol_art(name)?;
        let widened = if strokes { self.parts_widened(art, inst, name)? } else { Vec::new() };
        let mut placed = None;
        for n in self.groups_shown(art, inst, name)?.iter().chain(&widened) {
            placed = craft_geom::union_opt(placed, self.measure_rebuilt(n, map, linear, axes, strokes));
            self.geometric_work.get()?;
        }
        let placed = placed?;
        if self.shown_placements.borrow().len() < MAX_MEASURED_PLACEMENTS {
            self.shown_placements.borrow_mut().insert(key, placed);
        }
        Some(placed + by)
    }

    /// The box, in `frame`, of the groups of art whose box is `shown` ([`Self::shown_art`]) placed by
    /// `xf`, found without placing them: the visual box when they are only moved, otherwise
    /// [`Self::placement_bounds_estimate`].
    fn shown_estimate(&self, name: &str, shown: ArtBox, xf: Affine, frame: Affine, strokes: Option<f64>) -> Rect {
        let to_frame = frame * xf;
        let [a, b, c, d, ..] = to_frame.as_coeffs();
        if strokes == Some(1.0) && [a, b, c, d] == IDENTITY_LINEAR && self.slice_map(name, xf).is_none() {
            return to_frame.transform_rect_bbox(shown.visual);
        }
        let bounds = self.quickly(|| self.placement_bounds_estimate(name, shown, xf, frame, strokes));
        // Groups that were not measured can hold objects the guides place in one piece.
        match shown.estimated.then(|| self.slice_map(name, xf)).flatten() {
            Some(map) => {
                let reach = strokes.map_or(0.0, |k| shown.placed_reach(self.placed_stretch(name, xf) * max_stretch(frame), k));
                bounds.union(frame.transform_rect_bbox(map.placement_bounds(shown.frame)).inflate(reach, reach))
            }
            None => bounds,
        }
    }

    /// The art box of the groups in the art of the symbol named `name` that draw only with the paint
    /// overrides of instance `inst` ([`crate::symbol_overrides::groups_shown_by_paint`]), with the
    /// frame of the whole art. The instances in them are measured by their own art boxes, and the
    /// strokes at their weights in the art. Measured once for each symbol and
    /// [`crate::symbol_overrides::PaintKey`], and charged to the measuring work
    /// ([`MAX_SYMBOL_NODES`]) before the groups are copied. Once that is spent, an estimate that holds
    /// them stands in ([`Self::shown_art_estimate`]). With `strokes`, the box also holds the objects
    /// that the overrides paint farther than the art does
    /// ([`crate::symbol_overrides::parts_widened_by_paint`]): their shapes are in the symbol's art box,
    /// and the strokes that the overrides add are not. `None` when there are no such objects and when
    /// [`Self::art`] is `None`.
    pub(crate) fn shown_art(&self, inst: &Node, name: &str, strokes: bool) -> Option<ArtBox> {
        let overrides = &inst.extras().symbol_overrides;
        if overrides.is_empty() {
            return None;
        }
        let whole = self.art(name)?;
        let key = (name.to_string(), crate::symbol_overrides::paint_key(overrides), strokes);
        let cached = self.shown_groups.borrow().get(&key).copied();
        let shown = match cached {
            Some(shown) => shown,
            None => {
                let art = self.symbol_art(name)?;
                let measure = |groups: Vec<Node>| {
                    #[cfg(test)]
                    SHOWN_ART_MEASURED.with(|c| c.set(c.get() + 1));
                    let art = Arc::new(Node::group(crate::NodeId(0), groups.into_iter().map(Arc::new).collect()));
                    self.with_all_copy_work(|| self.in_art(|| self.with_frames(false, || art_box(&art, &art, self))))
                };
                // The objects are measured without what is around them in the art.
                let placed = |b: ArtBox| {
                    let brush_tip = if b.brush.is_some() { Reshaping::within(art).tip(b.brush_tip) } else { b.brush_tip };
                    ArtBox { frame: whole.frame, brush_tip, ..b }
                };
                let estimate = || Some(self.shown_art_estimate(inst, name, art, whole));
                let widened = if strokes { self.parts_widened(art, inst, name) } else { Some(Vec::new()) };
                let shown = match widened {
                    // The groups alone are measured once for both.
                    Some(parts) if strokes && parts.is_empty() => self.shown_art(inst, name, false),
                    Some(parts) => match self.groups_shown(art, inst, name) {
                        Some(groups) if groups.is_empty() && parts.is_empty() => None,
                        Some(groups) => measure(groups.into_iter().chain(parts).collect()).map(placed),
                        None => estimate(),
                    },
                    None => estimate(),
                };
                self.shown_groups.borrow_mut().insert(key, shown);
                shown
            }
        };
        self.note(if shown.is_some_and(|b| b.sliced || b.estimated) { Reads::SharedWork } else { Reads::Symbols });
        shown
    }

    /// How far the letters in the art that symbol instance `inst` shows can stand from the frames and
    /// paths its box measures them by, stretched as the instance places them
    /// ([`ArtBox::letters_past`]). 0 for anything else, and for an instance in perspective, whose
    /// letters are left out as those of type in perspective are.
    pub(crate) fn instance_letters_past(&self, inst: &Node) -> f64 {
        let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return 0.0 };
        let shared = self.shown_boxes(inst).map(|b| b.letters_past).fold(0.0, f64::max);
        let past = self.changed_type(inst).map(|part| letters_past(&part, self)).fold(shared, f64::max);
        // Most art has no such letters, and then its placement is not looked at.
        if past <= 0.0 {
            return 0.0;
        }
        // The guides of an instance in the art can stretch it more than the two transforms together.
        let placed = self.measure_sliced(symbol, *xf).map_or(0.0, |(_, placed)| placed);
        placed.max(past * self.placed_stretch(symbol, *xf))
    }

    /// Whether letters in the art that symbol instance `inst` shows can paint outside its box
    /// ([`ArtBox::letters_leave`]). `false` for anything else and for an instance in perspective.
    pub(crate) fn letters_leave(&self, inst: &Node) -> bool {
        self.shown_boxes(inst).any(|b| b.letters_leave) || self.changed_type(inst).any(|part| leaves_frame(&part, self))
    }

    /// The type in the art of symbol instance `inst` that its overrides change, with the changes: a
    /// stroke they paint can take the letters out of the frame. Nothing for an instance in
    /// perspective.
    fn changed_type<'b>(&'b self, inst: &'b Node) -> impl Iterator<Item = Node> + 'b {
        let overrides = &inst.extras().symbol_overrides;
        let art = match &inst.kind {
            NodeKind::SymbolInstance { symbol, .. } if !overrides.is_empty() && inst.projection().is_none() => self.symbol_art(symbol),
            _ => None,
        };
        art.into_iter()
            .flat_map(move |art| crate::symbol_overrides::changed_parts(art, overrides))
            .filter(|part| matches!(part.kind, NodeKind::Text(_)))
    }

    /// The art box of the symbol that instance `inst` shows ([`Self::art`]) and that of the groups its
    /// overrides show ([`Self::shown_art`]). Nothing for an instance in perspective.
    fn shown_boxes(&self, inst: &Node) -> impl Iterator<Item = ArtBox> {
        let boxes = match &inst.kind {
            NodeKind::SymbolInstance { symbol, .. } if inst.projection().is_none() => [self.art(symbol), self.shown_art(inst, symbol, false)],
            _ => [None, None],
        };
        boxes.into_iter().flatten()
    }

    /// The groups in the art `art` of the symbol named `name` that draw only with the paint overrides
    /// of instance `inst` ([`crate::symbol_overrides::groups_shown_by_paint`]), charged to the measuring
    /// work. `None` when that runs out.
    fn groups_shown(&self, art: &Node, inst: &Node, name: &str) -> Option<Vec<Node>> {
        let is_empty_clip = |path: &[u32], n: &Node| self.is_empty_clip(name, path, n);
        let copies_group = || self.may_copy(|| 1);
        crate::symbol_overrides::groups_shown_by_paint(art, inst, is_empty_clip, |n| self.charge_group(n), &copies_group)
    }

    /// The objects in the art `art` of the symbol named `name` that the paint overrides of instance
    /// `inst` paint farther than the art does ([`crate::symbol_overrides::parts_widened_by_paint`]),
    /// charged to the measuring work. `None` when that runs out.
    fn parts_widened(&self, art: &Node, inst: &Node, name: &str) -> Option<Vec<Node>> {
        crate::symbol_overrides::parts_widened_by_paint(art, inst, |path, n| self.is_empty_clip(name, path, n), |n| self.charge_group(n))
    }

    /// Whether `n`, the clip group or clip layer at `path` in the art of the symbol named `name`,
    /// shows no art ([`Node::is_clip_without_art`]). Each is searched once, whatever the instances
    /// paint, so the searches cost no measuring work: the ones overrides show lie apart from each
    /// other, and together they are searched at most as far as the art goes.
    fn is_empty_clip(&self, name: &str, path: &[u32], n: &Node) -> bool {
        if let Some(&empty) = self.empty_clips.borrow().get(name).and_then(|clips| clips.get(path)) {
            return empty;
        }
        #[cfg(test)]
        CLIPS_SEARCHED.with(|c| c.set(c.get() + 1));
        let empty = n.is_clip_without_art();
        self.empty_clips.borrow_mut().entry(name.to_string()).or_default().insert(path.to_vec(), empty);
        empty
    }

    /// A box that holds the groups [`Self::shown_art`] measures without looking for them: the frame
    /// of the art `art` of the symbol named `name`, whose art box is `whole`, grown by the farthest
    /// that paint in the art and in the overrides of instance `inst` can reach.
    fn shown_art_estimate(&self, inst: &Node, name: &str, art: &Arc<Node>, whole: ArtBox) -> ArtBox {
        let all = self.whole_art_reach(name, art, whole.frame);
        let (painted, characters, brush, groups) = crate::symbol_overrides::overridden_reach(art, inst, all.typed);
        // A group an override paints goes round the paint its members already have.
        let (reach, char_reach, container_reach) = (all.reach + painted, all.char_reach.max(characters), all.container_reach + groups);
        let room = reach.max(char_reach + container_reach);
        ArtBox {
            geometric: whole.frame,
            visual: whole.frame.inflate(room, room),
            reach,
            char_reach,
            container_reach,
            letters_past: all.letters_past,
            letters_leave: all.letters_leave,
            brush: all.brush.map(|w| w.max(brush)),
            brush_tip: all.brush_tip,
            estimated: true,
            ..whole
        }
    }

    /// How far paint reaches in all of the art `art` of the symbol named `name`, whose frame is
    /// `frame`, the objects the art does not draw included. Measured once for each symbol.
    fn whole_art_reach(&self, name: &str, art: &Arc<Node>, frame: Rect) -> WholeReach {
        if let Some(known) = self.whole_reaches.borrow().get(name) {
            return *known;
        }
        let measure = || {
            let outset = crate::live::max_outset_turned(std::slice::from_ref(art), Some(self), true);
            // The paint of nested groups adds up in the visual box.
            let past = art.visual(Some(self)).map_or(0.0, |v| (frame.x0 - v.x0).max(frame.y0 - v.y0).max(v.x1 - frame.x1).max(v.y1 - frame.y1));
            let (brush, brush_tip) = widest_brush(art, self);
            WholeReach {
                reach: outset.max(past),
                char_reach: crate::live::max_char_reach(art, self),
                container_reach: reach_round_type(art, 0.0, self).unwrap_or(0.0),
                letters_past: letters_past(art, self),
                letters_leave: leaves_frame(art, self),
                brush,
                brush_tip,
                typed: crate::symbol_overrides::TypeReach::of(art),
            }
        };
        let measured = self.with_all_copy_work(|| self.in_art(measure));
        self.whole_reaches.borrow_mut().insert(name.to_string(), measured);
        measured
    }

    /// The box of the art of instance `inst` of the symbol named `name` in symbol space: the
    /// symbol's art box ([`ArtBox::geometric`]) and the groups that only the instance's paint
    /// overrides show ([`Self::shown_art`]). `None` when [`Self::art`] is `None`.
    pub(crate) fn instance_art_box(&self, inst: &Node, name: &str) -> Option<Rect> {
        let art = self.art(name)?.geometric;
        Some(self.shown_art(inst, name, false).map_or(art, |shown| art.union(shown.geometric)))
    }

    /// The art's geometric box placed by `xf` and measured in `frame`, also placed through the
    /// symbol's 9-slice guides when it is smaller than the art's frame
    /// ([`Self::placed_art_box`]). With `strokes`, the scale of
    /// the art's strokes ([`Node::art_stroke_scale`]), the box is grown by how far paint in the
    /// placed art can reach ([`ArtBox::placed_reach`]).
    // An estimate can miss an edge when placement rebuilds live layout. Exact callers
    // reject it using the work-limit status.
    pub(crate) fn placement_bounds_estimate(&self, name: &str, art: ArtBox, xf: Affine, frame: Affine, strokes: Option<f64>) -> Rect {
        let mut bounds = (frame * xf).transform_rect_bbox(art.geometric);
        // Art that hides objects can draw in a cell of its 9-slice guides that keeps its size.
        if art.geometric != art.frame && self.slice_map(name, xf).is_some() {
            bounds = bounds.union(frame.transform_rect_bbox(self.placed_art_box(name, art, xf)));
        }
        if let Some(k) = strokes {
            if let Some(map) = self.slice_map(name, xf) {
                bounds = bounds.union(frame.transform_rect_bbox(map.placement_bounds(art.geometric)));
            }
            let reach = art.placed_reach(self.placed_stretch(name, xf) * max_stretch(frame), k);
            bounds = bounds.inflate(reach, reach);
        }
        bounds
    }

    /// How much an instance with transform `xf` of the symbol named `name` stretches the most
    /// stretched direction of its art, of any of the cells its 9-slice guides cut the art into when
    /// it is placed through them.
    pub fn placed_stretch(&self, name: &str, xf: Affine) -> f64 {
        self.slice_map(name, xf).map_or_else(|| max_stretch(xf), |map| map.max_stretch())
    }

    fn measure_placement(&self, name: &str, xf: Affine, frame: Affine, visual: bool) -> Option<Rect> {
        self.note(Reads::SharedWork);
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let [p, q, r, s, ..] = frame.as_coeffs();
        let key = ((name.to_string(), [a, b, c, d].map(f64::to_bits)), [p, q, r, s].map(f64::to_bits), visual);
        let cached = self.measured_placements.borrow().get(&key).copied();
        let bounds = match cached {
            Some(bounds) => bounds,
            None => {
                self.geometric_work.get()?;
                let cache = self.measured_placements.borrow().len() < MAX_MEASURED_PLACEMENTS;
                if cache {
                    self.measured_placements.borrow_mut().insert(key.clone(), None);
                }
                let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
                let axes = Affine::new([p, q, r, s, 0.0, 0.0]);
                let bounds = self.measure_art(name, |art| self.measure_placed_art(name, art, linear, axes, visual)).flatten();
                if cache && !self.geometric_work_limit_hit() {
                    self.measured_placements.borrow_mut().insert(key, bounds);
                }
                bounds
            }
        };
        bounds.map(|rect| rect + (frame * Point::new(e, f)).to_vec2())
    }

    fn measure_placed_art(&self, name: &str, art: &Arc<Node>, xf: Affine, axes: Affine, visual: bool) -> Option<Rect> {
        // 9-slice guides move the outlines inside the box of the art, and place objects that draw symbol
        // art in one piece, so the geometric box is measured through the guides too.
        let map = self.slice_map(name, xf);
        let art = if map.is_some() { Arc::clone(art) } else { self.drawn_art(name, art) };
        self.charge_geometric_work(placement_work(&art, self.measures_exact_geometry(), true, self.charges_repeats()))?;
        let art = match map.map(|_| self.doc.symbol_art_with_open_fills_hidden(name, &art)) {
            // Open paths can draw without their fills, so a fill that is held back keeps no path whole.
            Some(Cow::Owned(drawn)) => Arc::new(drawn),
            _ => art,
        };
        if visual || map.is_some() {
            self.measure_rebuilt(&art, map, xf, axes, visual)
        } else if !self.may_copy_art(&art) {
            None
        } else if axes == Affine::IDENTITY {
            art.bounds_in(self, xf, false)
        } else {
            transformed(&art, xf).bounds_in_frame(self, axes, false)
        }
    }

    fn charge_geometric_work(&self, work: u64) -> Option<()> {
        let remaining = self.geometric_work.get()?.checked_sub(work);
        self.geometric_work.set(remaining);
        remaining.map(|_| ())
    }

    /// Reserve the work of copying and measuring a group of symbol art that an override shows.
    fn charge_group(&self, group: &Node) -> Option<()> {
        self.geometric_work.get().filter(|_| !self.copy_limited.get())?;
        self.charge_geometric_work(placement_work(group, self.measures_exact_geometry(), true, self.charges_repeats()))?;
        self.may_copy_art(group).then_some(())
    }

    /// Whether [`Self::measuring_frames`] runs.
    pub(crate) fn measures_frames(&self) -> bool {
        self.frames.get()
    }

    /// Whether geometric boxes hold what envelopes draw past their surfaces
    /// ([`Self::with_drawn_envelopes`]).
    pub(crate) fn measures_drawn_envelopes(&self) -> bool {
        self.drawn_envelopes && !self.frames.get()
    }

    /// `bounds`, the box of an instance of the symbol named `name` placed by `xf`, grown to hold the
    /// Grid Repeats in the art that `xf` shrinks, whose tiles keep the minimum pitch. Where they could
    /// do so ([`crate::pattern::shrunk_grid_reach`]), the art is placed and measured, once for each
    /// linear part of `xf`. Without enough work left for that ([`Self::charge_shrunk_copy`]), the box
    /// grows by the farthest they can reach. A side past the largest finite number stops there, so the
    /// box still holds the tiles at finite coordinates.
    ///
    /// Limitation: that estimate leaves out how an envelope in the art enlarges the tiles in it.
    pub(crate) fn with_shrunk_grids(&self, name: &str, xf: Affine, bounds: Rect) -> Rect {
        if !self.art(name).is_some_and(|art| art.rebuilds_when_scaled) {
            return bounds;
        }
        let [a, b, c, d, x, y] = xf.as_coeffs();
        let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
        // The guides can shrink the middle of the art whatever the scale of `xf`.
        let map = self.slice_map(name, linear).map(|map| map.for_geometric_box());
        let shrinks = if map.is_some() { Some(0.0) } else { crate::pattern::shrinking_scale(xf) };
        let (Some(least), Some(whole)) = (shrinks, self.symbol_art(name)) else { return bounds };
        let art = self.drawn_art(name, whole);
        let key = (name.to_string(), least.to_bits());
        let known = self.shrunk_grids.borrow().get(&key).copied();
        let past = known.unwrap_or_else(|| {
            let past = crate::pattern::shrunk_grid_reach(std::slice::from_ref(&art), least, self);
            self.shrunk_grids.borrow_mut().insert(key, past);
            past
        });
        if past <= 0.0 {
            return bounds;
        }
        let key = (name.to_string(), [a, b, c, d].map(f64::to_bits));
        // A box found before takes the work it took then, so what was measured before does not leave
        // more of it.
        let known = self.shrunk_boxes.borrow().get(&key).copied().filter(|(_, work)| self.charge_shrunk_copy(*work));
        let placed = match known {
            Some((placed, _)) => placed,
            None => {
                let known = self.shrunk_works.borrow().get(name).copied();
                let work = known.unwrap_or_else(|| {
                    let work = crate::pattern::placed_copy_work(std::slice::from_ref(&art), self);
                    self.shrunk_works.borrow_mut().insert(name.to_string(), work);
                    work
                });
                let pieces = map.as_ref().map_or(0, |map| map.most_placed_with(whole, self));
                let before = self.copies_left.get();
                if pieces > MAX_SYMBOL_NODES || !self.charge_shrunk_copy(work.saturating_add(pieces)) {
                    let (across, down) = self.shrunk_estimate(name, &art, linear, past);
                    return with_finite_sides(bounds.inflate(across, down));
                }
                let refused = self.copy_refused.replace(false);
                // The guides place some objects whole by the cell of their center, hidden members
                // included.
                let placed = match map {
                    Some(map) => {
                        let placed = map.place_with(whole, self);
                        pruned_drawn_art(&placed).unwrap_or(placed)
                    }
                    None => transformed(&art, linear),
                };
                let placed = placed.geometric(Some(self));
                // A box that holds an estimate can be smaller with more work left, so it is not kept.
                let exact = !self.copy_refused.get();
                self.copy_refused.set(refused || !exact);
                let used = before.unwrap_or(0).saturating_sub(self.copies_left.get().unwrap_or(0));
                if exact && self.shrunk_boxes.borrow().len() < MAX_MEASURED_PLACEMENTS {
                    self.shrunk_boxes.borrow_mut().insert(key, (placed, used));
                }
                placed
            }
        };
        placed.map_or(bounds, |placed| with_finite_sides(bounds.union(placed + Point::new(x, y).to_vec2())))
    }

    /// How far across and down the drawn art `art` of the symbol named `name` can reach past its box
    /// placed by `xf`, whose tiles at the minimum pitch reach `past`: also by the Grids that `xf` lays
    /// out again when it turns, flips or stretches them ([`crate::pattern::most_turned_excess`]).
    fn shrunk_estimate(&self, name: &str, art: &Arc<Node>, xf: Affine, past: f64) -> (f64, f64) {
        if crate::pattern::keeps_layout(xf) {
            return (past, past);
        }
        let known = self.turned_grids.borrow().get(name).copied();
        let (across, down) = known.unwrap_or_else(|| {
            let excess = crate::pattern::most_turned_excess(std::slice::from_ref(art), self);
            self.turned_grids.borrow_mut().insert(name.to_string(), excess);
            excess
        });
        let scale = linear(xf).into_iter().fold(1.0, |most: f64, k| most.max(k.abs()));
        (across * scale + past, down * scale + past)
    }

    /// Takes `work` from the work [`Self::charge_placed_copy`] takes from, when that much is left.
    /// Otherwise returns `false` and leaves the rest for other copies.
    pub(crate) fn charge_shrunk_copy(&self, work: u64) -> bool {
        let left = self.copies_left.get().and_then(|left| left.checked_sub(work));
        match left {
            Some(_) => self.copies_left.set(left),
            None => self.copy_refused.set(true),
        }
        left.is_some()
    }

    /// Takes `work` from the work left to place copies of repeats for [`Self::with_drawn_envelopes`].
    /// Returns `false` when too little is left, and always after that.
    pub(crate) fn charge_placed_copy(&self, work: u64) -> bool {
        let left = self.copies_left.get().and_then(|left| left.checked_sub(work));
        self.copies_left.set(left);
        if left.is_none() {
            self.copy_refused.set(true);
        }
        left.is_some()
    }

    /// Runs `measure` with all of [`MAX_PLACED_COPY_WORK`], whatever was used before, and leaves the
    /// work left outside it, and whether some was refused there, as they were.
    pub(crate) fn with_all_copy_work<R>(&self, measure: impl FnOnce() -> R) -> R {
        let left = self.copies_left.replace(Some(MAX_PLACED_COPY_WORK));
        let refused = self.copy_refused.get();
        let r = measure();
        self.copies_left.set(left);
        self.copy_refused.set(refused);
        r
    }

    pub(crate) fn measures_exact_geometry(&self) -> bool {
        self.exact_geometry && !self.quick.get()
    }

    /// Record that preview measurement had to skip expanding an instance's effects.
    pub fn mark_preview_work_limit(&self) {
        self.preview_work_limited.set(true);
    }

    /// Whether transformed geometry or effect expansion fell back to an estimate.
    pub fn bounds_work_limit_hit(&self) -> bool {
        self.geometric_work_limit_hit() || self.preview_work_limited.get()
    }

    /// Whether an allowance that all the measurements with these boxes share refused some work, so that
    /// the last box can be another one than new boxes ([`Self::unmeasured`]) give. While this is false,
    /// each box is the one that new boxes give: the work of a measurement that was kept was taken once
    /// from the same allowances.
    pub fn shared_work_ran_out(&self) -> bool {
        self.geometric_work_limit_hit() || self.copy_refused.get() || self.shared_refused.get()
    }

    /// What is left of [`Self::estimate_work`] after `work`. `None` when too little is left.
    fn estimate_work_after(&self, work: u64) -> Option<u64> {
        let left = self.estimate_work.get().checked_sub(work);
        if left.is_none() {
            self.shared_refused.set(true);
        }
        left
    }

    /// How much measuring work these boxes have done: the objects of placed symbol art, with all the
    /// work they allow once that limit was hit, the objects placed through 9-slice guides, the
    /// objects read to find how deep symbols nest, and once for each symbol whose art they measured,
    /// the objects, path points and Repeat copies of its art. The work of measuring Repeats that turn
    /// other Repeats, which has limits of its own ([`Self::measured_apart`]), and the art that the
    /// layouts of copies measure ([`Self::own_layout_boxes`]) count too. The art of a symbol that holds
    /// an instance of itself or nests too deep ([`Self::depth`]) is read, and not measured.
    pub fn bounds_work_used(&self) -> u64 {
        let placed = self.placed_work(MAX_SYMBOL_NODES);
        let measured = self.measured.borrow();
        measured
            .keys()
            .filter(|name| self.depth(name).is_some())
            .filter_map(|name| self.symbol_art(name))
            .fold(placed, |sum, art| sum.saturating_add(placement_work(art, false, true, true)))
            .saturating_add(self.depth_objects.get())
            .saturating_add(self.pool.get().map_or(0, |_| self.with_pool(|pool| pool.work)))
    }

    /// Reserve work for a Repeat layout measured in box axes and for each distinct copy shape.
    pub(crate) fn charge_repeat_measurement(&self, work: u64) -> Option<()> {
        if self.charges_repeats() { self.charge_geometric_work(work) } else { Some(()) }
    }

    /// Whether measuring Repeats, and the path points of placed symbol art, takes work from these boxes.
    fn charges_repeats(&self) -> bool {
        self.exact_geometry || self.layout_charged.get()
    }

    /// Whether laying out Repeats takes work from these boxes ([`Self::charge_repeat_measurement`]):
    /// while they measure exactly, and in [`Self::charging_layout`].
    pub(crate) fn charges_layouts(&self) -> bool {
        self.charges_repeats() && !self.quick.get()
    }

    /// Runs `measure`, which measures the sources of a Repeat with `layout`, with the work these boxes
    /// have left, and takes what it used from them: the art of turned symbol instances, and the
    /// Repeats in the sources when these boxes charge for measuring Repeats. These boxes count as
    /// reading what `layout` read. `layout` keeps its own work. It gives the same boxes as without
    /// this until the work runs out, which [`Self::geometric_work_limit_hit`] then tells.
    pub(crate) fn charging_layout<R>(&self, layout: &SymbolBoxes<'_>, measure: impl FnOnce() -> R) -> R {
        let start = self.geometric_work.get();
        let own = layout.geometric_work.replace(start);
        let charged = layout.layout_charged.replace(self.charges_repeats());
        let (r, reads) = layout.reading(measure);
        self.note(reads);
        layout.layout_charged.set(charged);
        match start.zip(layout.geometric_work.replace(own)) {
            // `measure` can also have charged these boxes.
            Some((start, left)) => {
                self.charge_geometric_work(start.saturating_sub(left));
            }
            None => self.geometric_work.set(None),
        }
        r
    }

    /// The measuring work these boxes have left, `None` once it ran out.
    #[cfg(test)]
    pub(crate) fn geometric_work_left(&self) -> Option<u64> {
        self.geometric_work.get()
    }

    /// Whether this query ran out of work for exact transformed symbol geometry.
    pub fn geometric_work_limit_hit(&self) -> bool {
        self.geometric_work.get().is_none()
    }

    /// Whether scaling this subtree can rebuild Repeat layout or live corners, including in symbols.
    pub fn rebuilds_when_scaled(&self, node: &Node) -> bool {
        self.subtree_has(node, has_rebuilt_geometry, |art, _| art.rebuilds_when_scaled)
    }

    /// Whether this subtree shows symbol art whose placement can be cut by nine-slice guides.
    pub fn draws_sliced_symbols(&self, node: &Node) -> bool {
        use std::ops::ControlFlow::{Break, Continue};
        node.try_walk(&mut |part| match &part.kind {
            NodeKind::SymbolInstance { symbol, .. }
                if self.doc.symbol_nine_slice(symbol).is_some() || self.art(symbol).is_some_and(|art| art.sliced) =>
            {
                Break(())
            }
            _ => Continue(()),
        })
        .is_break()
    }

    /// Whether a uniform resize can change live layout, accounting for existing symbol scales.
    pub fn rebuilds_at_uniform_scale(&self, node: &Node, scale: f64) -> bool {
        if scale == 1.0 {
            return false;
        }
        self.subtree_has(
            node,
            |part| has_rebuilt_geometry(part) && scale < minimum_uniform_scale(part),
            |art, xf| {
                let [a, b, c, d, ..] = xf.as_coeffs();
                art.rebuilds_when_scaled
                    && (art.needs_transformed_geometry([a, b, c, d]) || art.needs_transformed_geometry([a * scale, b * scale, c * scale, d * scale]))
            },
        )
    }

    /// Whether a Repeat or a symbol instance in `node` can turn or flip a Repeat it draws, at any
    /// depth and in the art of symbols too: the turned Repeat lays its copies out again, past the
    /// turned box of the ones it holds. With `turned`, `node` itself is drawn turned or flipped, and
    /// any Repeat in it counts.
    pub(crate) fn turns_repeats(&self, node: &Node, turned: bool) -> bool {
        match &node.kind {
            NodeKind::Repeat(r) => turned || r.turns_nested_repeats(self),
            NodeKind::SymbolInstance { symbol, xf } => {
                self.art(symbol).is_some_and(|art| art.turns_repeats || art.holds_repeats && (turned || turns_or_stretches(*xf)))
            }
            _ => node.children().into_iter().flatten().any(|c| self.turns_repeats(c, turned)),
        }
    }

    /// Whether placing this subtree by `xf` can lay out the copies of a Repeat, in symbols included,
    /// past the box that holds them now transformed by `xf`: a Grid Repeat keeps its rows and columns
    /// along the document axes. The Repeats in inline graphics are left to
    /// [`Self::shows_turned_repeats_inline`].
    pub(crate) fn lays_out_repeats_again(&self, node: &Node, xf: Affine) -> bool {
        if linear(xf) == IDENTITY_LINEAR {
            return false;
        }
        let past = |xf: Affine, minimum: f64| positive_uniform_scale(linear(xf)).is_none_or(|k| k < minimum);
        self.subtree_has(
            node,
            |part| matches!(part.kind, NodeKind::Repeat(_)) && past(xf, minimum_uniform_scale(part)),
            // The box of an instance holds the copies as its own transform lays them out, which
            // `xf` can also undo.
            |art, inner| art.rebuilds_when_scaled && [inner, xf * inner].into_iter().any(|m| past(m, art.minimum_uniform_scale)),
        )
    }

    /// Whether type in this subtree placed by `xf`, or in the symbol art it shows, draws a Repeat in
    /// its inline graphics that is turned or stretched unevenly on the way, at any depth of the
    /// symbols and inline graphics in them. The box of such type holds its graphics as they lie in a
    /// line of type, and not the copies laid out along the document axes.
    pub(crate) fn shows_turned_repeats_inline(&self, node: &Node, xf: Affine) -> bool {
        use std::ops::ControlFlow::{Break, Continue};
        let turned = turns_or_stretches(xf);
        node.try_walk(&mut |part| {
            let shows = match &part.kind {
                NodeKind::SymbolInstance { symbol, xf } => {
                    self.draws_inline_repeat(symbol, InlineUse { inline: false, turned: turned || turns_or_stretches(*xf) })
                }
                NodeKind::Text(t) => inlines_shown(t, turned).any(|(symbol, shown)| self.draws_inline_repeat(symbol, shown)),
                _ => false,
            };
            if shows { Break(()) } else { Continue(()) }
        })
        .is_break()
    }

    /// Whether the art of the symbol named `name`, shown as `shown` says, draws a turned or stretched
    /// Repeat in an inline graphic. The art of each symbol is searched once for each [`InlineUse`],
    /// however many symbols show it: the answer of every symbol a search goes through is kept
    /// ([`crate::search_shown`]).
    fn draws_inline_repeat(&self, name: &str, shown: InlineUse) -> bool {
        let kept = |(name, by): (&str, InlineUse)| self.inline_repeats.borrow().get(&by).and_then(|k| k.get(name).copied());
        if let Some(known) = kept((name, shown)) {
            return known;
        }
        let found = crate::search_shown((name, shown), kept, |of, shows| self.own_art_draws_inline_repeat(of, shows));
        let mut answers = self.inline_repeats.borrow_mut();
        for (&(symbol, by), &draws) in &found {
            answers.entry(by).or_default().insert(symbol.to_string(), draws);
        }
        found.get(&(name, shown)).is_some_and(|draws| *draws)
    }

    /// Whether the art of the symbol named `name`, shown as `by` says, draws a turned or stretched
    /// Repeat in an inline graphic, the art of other symbols left out. When it does not, `shows` gets
    /// each symbol that the instances and inline graphics in that art show, once for each way it is
    /// shown.
    fn own_art_draws_inline_repeat<'s>(&'s self, (name, by): (&str, InlineUse), shows: &mut Vec<(&'s str, InlineUse)>) -> bool {
        use std::ops::ControlFlow::{Break, Continue};
        let Some(art) = self.symbol_art(name) else { return false };
        let mut listed = HashSet::new();
        let drawn = art.try_walk(&mut |part| {
            #[cfg(test)]
            INLINE_REPEATS_SOUGHT.with(|c| c.set(c.get() + 1));
            let mut show = |shown: (&'s str, InlineUse)| shows.extend(listed.insert(shown).then_some(shown));
            match &part.kind {
                NodeKind::Repeat(_) if by.inline && by.turned => return Break(()),
                NodeKind::SymbolInstance { symbol, xf } => {
                    show((symbol.as_str(), InlineUse { turned: by.turned || turns_or_stretches(*xf), ..by }));
                }
                NodeKind::Text(t) => inlines_shown(t, by.turned).for_each(show),
                _ => {}
            }
            Continue(())
        });
        drawn.is_break()
    }

    /// Whether an instance in this subtree, or in the symbol art it shows, scales the strokes in its
    /// art ([`crate::symbol_overrides::scales_art_strokes`]).
    pub fn scales_art_strokes(&self, node: &Node) -> bool {
        use std::ops::ControlFlow::{Break, Continue};
        node.try_walk(&mut |part| match &part.kind {
            NodeKind::SymbolInstance { symbol, .. }
                if crate::symbol_overrides::scales_art_strokes(part) || self.art(symbol).is_some_and(|art| art.scales_art_strokes) =>
            {
                Break(())
            }
            _ => Continue(()),
        })
        .is_break()
    }

    /// Whether this subtree, including symbol art, has rounded rectangles whose stored unequal
    /// scales can be folded into their geometry even after a uniform resize.
    pub fn has_legacy_corners(&self, node: &Node) -> bool {
        self.subtree_has(node, has_legacy_corners, |art, _| art.has_legacy_corners)
    }

    fn subtree_has(&self, node: &Node, test_node: impl Fn(&Node) -> bool, test_art: impl Fn(ArtBox, Affine) -> bool) -> bool {
        use std::ops::ControlFlow::{Break, Continue};
        node.try_walk(&mut |part| {
            let found = match &part.kind {
                NodeKind::SymbolInstance { symbol, xf } => self.art(symbol).is_some_and(|art| test_art(art, *xf)),
                _ => test_node(part),
            };
            if found { Break(()) } else { Continue(()) }
        })
        .is_break()
    }

    /// Whether the art of the symbol named `name`, or of a symbol an instance in it shows, has a
    /// visible effect (raster or geometry, the object's own or a fill's or stroke's). False when
    /// [`Self::art`] is `None`.
    pub fn has_effects(&self, name: &str) -> bool {
        self.art(name).is_some_and(|a| a.effects)
    }

    /// A box round everything symbol instance `inst` draws in outline, art outside the clipping
    /// paths included, found without placing the art ([`unclipped_reach`]). `None` when the art has
    /// no such box, or the instance is placed through 9-slice guides.
    pub(crate) fn unclipped_placement(&self, inst: &Node) -> Option<Rect> {
        let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return None };
        let (mut bounds, mut reach) = self.art(symbol)?.unclipped?;
        if self.slice_map(symbol, *xf).is_some() {
            return None;
        }
        // The instance's own fills and strokes can paint farther than the symbol's. Its tints,
        // opacities and blend modes can't, and the reach of the art holds the strokes they are on.
        let art = self.symbol_art(symbol)?;
        let painted = inst.extras().symbol_overrides.iter().filter(|o| o.paints());
        for part in painted.flat_map(|o| crate::symbol_overrides::changed_parts(art, std::slice::from_ref(o))) {
            reach += part.appearance.outset();
            if matches!(part.kind, NodeKind::Text(_)) {
                bounds = craft_geom::union_opt(Some(bounds), part.visual(Some(self)))?;
            }
        }
        let reach = reach * inst.art_stroke_scale().max(1.0) + inst.appearance.outset();
        Some(xf.transform_rect_bbox(bounds).inflate(reach, reach))
    }

    /// The box that `measure` finds round the art of symbol instance `inst` placed in outline. It
    /// is kept for the copies of the instance that are only moved, unless the instance changes
    /// the appearance or the stroke scale of the art. `measure` returns `None` when it ran out of
    /// work, which is not kept.
    pub(crate) fn outline_placement(
        &self,
        inst: &Node,
        ignore_layer_preview: bool,
        measure: impl FnOnce() -> Option<Option<Rect>>,
    ) -> Option<Option<Rect>> {
        let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return measure() };
        if !inst.extras().symbol_overrides.is_empty() || crate::symbol_overrides::scales_art_strokes(inst) {
            return measure();
        }
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let by = craft_geom::Vec2::new(e, f);
        let key = ((symbol.clone(), [a, b, c, d].map(f64::to_bits)), ignore_layer_preview);
        let kept = self.outline_placements.borrow().get(&key).copied();
        if let Some(kept) = kept {
            return Some(kept.map(|r| r + by));
        }
        let measured = measure()?;
        if self.outline_placements.borrow().len() < MAX_MEASURED_PLACEMENTS {
            self.outline_placements.borrow_mut().insert(key, measured.map(|r| r - by));
        }
        Some(measured)
    }

    /// How far the effects in the art of the symbol named `name` paint past that art when an instance
    /// makes `change` to it and a transform with the linear part `linear` places it, as `measure`
    /// measures the art with the overrides in `change` for a stroke scale and a linear part. `measure`
    /// runs once for each symbol, set of overridden paints, stroke scale and linear part. For symbols
    /// whose art holds instances, it runs [`MAX_REACHES`] times at most for these boxes. After that, a
    /// linear part not measured yet takes the reach with no transform, times √2 and the larger of 1
    /// and the linear part's Frobenius norm, or the farthest reach measured for the symbol, paints and
    /// stroke scale when that is farther; `measure` runs once more for each of those whose reach with
    /// no transform was not measured yet. That also stops at [`MAX_REACHES`] for scales other than 1:
    /// the reach at a scale of 1, times the scale when it is above 1, or the farthest reach measured
    /// with no transform for the symbol and paints at any stroke scale when that is farther, then
    /// stands in for the reach with no transform.
    /// The estimate holds for effects that paint a fixed distance past the art, or a distance in
    /// proportion to its size; past the second limit it can miss effects that show only at smaller
    /// stroke scales.
    ///
    /// Two sets of overridden paints differ by what in a paint can change a box: a solid paint counts
    /// whatever its color, and an opacity and a blend mode do not count. With
    /// [`ArtChange::by_value`], two sets differ by every value in them.
    pub fn effects_reach(&self, name: &str, change: ArtChange, linear: [f64; 4], measure: &dyn Fn(f64, [f64; 4]) -> f64) -> f64 {
        self.part_reach("effects", name, change, linear, measure)
    }

    /// [`Self::effects_reach`] for Outline view: how far the art of the symbol named `name` draws
    /// past its visual box there, as `measure` measures it. These reaches are kept apart from the
    /// ones [`Self::effects_reach`] keeps, and count toward the same [`MAX_REACHES`] limit, past
    /// which the same estimate stands in.
    pub fn outline_reach(&self, name: &str, change: ArtChange, linear: [f64; 4], measure: &dyn Fn(f64, [f64; 4]) -> f64) -> f64 {
        self.part_reach("outline", name, change, linear, measure)
    }

    /// [`Self::effects_reach`] of the part of the effects in the symbol's art that `kind` names.
    /// The reaches of each kind are kept apart and count toward the same [`MAX_REACHES`] limit,
    /// past which the same estimate stands in.
    pub fn part_reach(&self, kind: &'static str, name: &str, change: ArtChange, linear: [f64; 4], measure: &dyn Fn(f64, [f64; 4]) -> f64) -> f64 {
        let ArtChange { overrides, by_value, strokes } = change;
        let key: ReachKey = ((kind, name.to_string(), crate::symbol_overrides::ReachPaints::of(overrides, by_value)), strokes.to_bits());
        let placed = (key.clone(), linear.map(f64::to_bits));
        if let Some(r) = self.reaches.borrow().get(&placed) {
            return *r;
        }
        let holder = self.depth(&key.0.1) != Some(0);
        if holder && self.holders.get() >= MAX_REACHES {
            self.shared_refused.set(true);
            let norm = linear.iter().map(|v| v * v).sum::<f64>().sqrt();
            let estimate = self.unplaced_reach(&key, measure) * std::f64::consts::SQRT_2 * norm.max(1.0);
            return self.farthest.borrow().get(&key).map_or(estimate, |f| f.max(estimate));
        }
        if holder {
            self.holders.set(self.holders.get() + 1);
        }
        let r = measure(strokes, linear);
        self.reaches.borrow_mut().insert(placed, r);
        if linear == IDENTITY_LINEAR {
            self.note_farthest(&key.0, r);
        }
        let mut farthest = self.farthest.borrow_mut();
        let f = farthest.entry(key).or_insert(r);
        *f = f.max(r);
        r
    }

    /// Runs `measure` on the art of the symbol named `name` ([`Self::measure_art`]) for an effect
    /// reach these boxes do not keep, such as that of an instance with overrides. Symbols whose art
    /// holds instances can lie one inside the other, and each is measured again for every way down to
    /// it, so the measures of these that run inside another one stop after [`MAX_UNKEPT_REACHES`]:
    /// `None` past that limit, and when [`Self::measure_art`] is `None`. A symbol whose art holds no
    /// instances does not count toward it, as its measure goes through that art and no other symbol's.
    pub fn measure_unkept_reach(&self, name: &str, measure: impl FnOnce(&Arc<Node>) -> f64) -> Option<f64> {
        if self.depth(name)? == 0 {
            return self.measure_art(name, measure);
        }
        let inside = self.in_unkept.get();
        if inside {
            let used = self.unkept.get();
            if used >= MAX_UNKEPT_REACHES {
                self.shared_refused.set(true);
                return None;
            }
            self.unkept.set(used + 1);
        }
        self.in_unkept.set(true);
        let r = self.measure_art(name, measure);
        self.in_unkept.set(inside);
        r
    }

    /// Symbol art `art` placed through the 9-slice guides in `map` ([`NineSliceMap::place`]), to
    /// measure how far its effects reach. `None` when the objects placed this way for these boxes
    /// could pass [`MAX_SYMBOL_NODES`].
    pub fn place_for_reach(&self, map: &NineSliceMap, art: &Node) -> Option<Node> {
        let most = self.in_art(|| map.most_placed_with(art, self));
        let Some(left) = self.reach_left.get().checked_sub(most) else {
            self.shared_refused.set(true);
            return None;
        };
        self.reach_left.set(left);
        Some(self.in_art(|| map.place_with(art, self)))
    }

    /// [`Self::part_reach`] of `key` with no transform, measured once for each key, also past
    /// [`MAX_REACHES`]. The scales of nested instances multiply, so art can hold a symbol at many
    /// stroke scales: past [`MAX_REACHES`] of these reaches, a scale other than 1 takes the reach at a
    /// scale of 1, times the scale when it is above 1, or the farthest reach measured with no transform
    /// at any scale of the same art when that is farther.
    fn unplaced_reach(&self, key: &ReachKey, measure: &dyn Fn(f64, [f64; 4]) -> f64) -> f64 {
        if let Some(r) = self.reaches.borrow().get(&(key.clone(), IDENTITY_LINEAR.map(f64::to_bits))) {
            return *r;
        }
        if let Some(r) = self.unplaced.borrow().get(key) {
            return *r;
        }
        let strokes = f64::from_bits(key.1);
        if strokes != 1.0 && self.unplaced.borrow().len() >= MAX_REACHES {
            // The farthest reach already grew with the scale it was measured at.
            let grown = self.unplaced_reach(&(key.0.clone(), 1f64.to_bits()), measure) * strokes.max(1.0);
            return self.farthest_at_any_scale.borrow().get(&key.0).map_or(grown, |f| f.max(grown));
        }
        let r = measure(strokes, IDENTITY_LINEAR);
        self.unplaced.borrow_mut().insert(key.clone(), r);
        self.note_farthest(&key.0, r);
        r
    }

    /// Counts reach `r` of `part`, measured with no transform, toward the farthest one measured so at
    /// any stroke scale.
    fn note_farthest(&self, part: &ReachPart, r: f64) {
        let mut farthest = self.farthest_at_any_scale.borrow_mut();
        let f = farthest.entry(part.clone()).or_insert(r);
        *f = f.max(r);
    }

    /// The widest stroke of the objects with a visible brushed stroke in the art of the symbol
    /// named `name`, or in the art of a symbol an instance in it shows. `None` when no object there
    /// has one, and when [`Self::art`] is `None`.
    pub fn brush_width(&self, name: &str) -> Option<f64> {
        self.art(name)?.brush
    }

    /// The widest brushed stroke that instance `inst` of the symbol named `name` draws:
    /// [`Self::brush_width`] times the instance's [`Node::art_stroke_scale`], or that of the objects
    /// that its paint overrides show or paint farther when it is wider ([`Self::shown_art`]). `None`
    /// when neither has a brushed stroke, and when [`Self::art`] is `None`.
    pub fn instance_brush_width(&self, inst: &Node, name: &str) -> Option<f64> {
        let shown = self.shown_art(inst, name, true).and_then(|shown| shown.brush);
        self.brush_width(name).into_iter().chain(shown).reduce(f64::max).map(|w| w * inst.art_stroke_scale())
    }

    /// How far out the corners that the brushed strokes instance `inst` of the symbol named `name`
    /// draws turn at can send brush art ([`crate::brush_room::tip`]), in the symbol's art, the art of
    /// the symbols its instances show and the objects that the paint overrides of `inst` show or paint
    /// farther ([`Self::shown_art`]). 1 when there are none. [`Self::placed_brush_tip`] gives it as placed.
    pub fn instance_brush_tip(&self, inst: &Node, name: &str) -> f64 {
        let shown = self.shown_art(inst, name, true).map_or(1.0, |shown| shown.brush_tip);
        self.art(name).map_or(1.0, |a| a.brush_tip).max(shown)
    }

    /// The most `tip`, of brushed strokes in the art of the symbol named `name`, can be in an
    /// instance placed with `xf`, for a symbol whose art has any. 9-slice guides stretch each part of
    /// the art by its own amount, which can turn even a straight path as sharply as any where it
    /// crosses a guide. An instance around this one can stretch it too, so that holds whatever `xf` is.
    /// The effects of the instance `inst` can add corners once the art is placed ([`Reshaping`]).
    pub fn placed_brush_tip(&self, inst: &Node, name: &str, tip: f64, xf: Affine) -> f64 {
        if self.doc.symbol_nine_slice(name).is_some() { brush_room::most() } else { Reshaping::of(inst).tip(brush_room::placed_tip(tip, xf)) }
    }

    /// The width `measure` gives for the symbol named `name`, measured once for these boxes for each
    /// `kind`, which names what `measure` measures. `measure` may call this again for other names.
    pub fn measured_width(&self, kind: &'static str, name: &str, measure: impl FnOnce() -> Option<f64>) -> Option<f64> {
        let key = (kind, name.to_string());
        if let Some(w) = self.widths.borrow().get(&key) {
            return *w;
        }
        let w = measure();
        self.widths.borrow_mut().insert(key, w);
        w
    }

    /// The width these boxes keep for the symbol named `name` and `kind` ([`Self::measured_width`]), or
    /// `None` when it has not been measured.
    pub fn kept_width(&self, kind: &'static str, name: &str) -> Option<Option<f64>> {
        self.widths.borrow().get(&(kind, name.to_string())).copied()
    }

    /// What `make` gives for `name`, made once for these boxes and the boxes made from them by
    /// [`Self::unmeasured`] for each `kind`, which names what `make` makes. `make` may call this
    /// again for other names, and must read nothing but the document.
    pub fn kept<T: 'static>(&self, kind: &'static str, name: &str, make: impl FnOnce() -> T) -> Rc<T> {
        let key = (kind, name.to_string());
        let found = self.kept.borrow().get(&key).cloned();
        if let Some(value) = found.and_then(|value| value.downcast().ok()) {
            return value;
        }
        let value = Rc::new(make());
        self.kept.borrow_mut().insert(key, value.clone());
        value
    }

    /// The art of the symbol named `name` that holds the brushed strokes instance `inst` draws, and
    /// whether that is all of the symbol's art, its hidden objects included: it is for an instance
    /// whose paint overrides show groups with a brushed stroke. `None` when the instance draws no
    /// brushed stroke ([`Self::instance_brush_width`]).
    pub fn brushed_art(&self, inst: &Node, name: &str) -> Option<(Arc<Node>, bool)> {
        self.instance_brush_width(inst, name)?;
        let art = self.symbol_art(name)?;
        let whole = self.shown_art(inst, name, true).is_some_and(|shown| shown.brush.is_some());
        Some((if whole { Arc::clone(art) } else { self.drawn_art(name, art) }, whole))
    }

    /// How far the visual box of instance `inst` of the symbol named `name` grows in boxes made by
    /// [`Self::with_brush_art`] once placed with `xf`, as the [`BrushReach`] given there measures it,
    /// with what `around` says the objects around the instance do to the corners of its art.
    /// This matches the renderer's cull bounds padding for a brushed path (`brush_fx::cull_bounds`
    /// in vectorcraft-render). Returns 0 in other boxes, while symbol art is measured, and when
    /// the art has no brushed stroke.
    pub(crate) fn scaled_brush_pad(&self, inst: &Node, name: &str, xf: Affine, around: impl FnOnce() -> Reshaping) -> f64 {
        match self.brush_art.get() {
            Some(reach) if self.instance_brush_width(inst, name).is_some() => reach(self, inst, name, xf, around()),
            _ => 0.0,
        }
    }

    /// Can the art of the symbol named `name` be placed and walked ([`Self::depth`])? It may still
    /// have no box ([`Self::art`]): a clipping path that leaves no region empties the box, and
    /// Outline view draws the art it clips.
    pub(crate) fn places_art(&self, name: &str) -> bool {
        self.depth(name).is_some()
    }

    /// Does the art of the symbol named `name`, or the art of a symbol an instance in it shows,
    /// hold a layer whose Preview is off, which draws in outline in Preview too? Template layers
    /// don't count. Never when the art can't be placed ([`Self::places_art`]).
    pub(crate) fn outlines_a_layer(&self, name: &str) -> bool {
        use std::ops::ControlFlow::{Break, Continue};
        if !self.places_art(name) {
            return false;
        }
        if let Some(known) = self.outlined_layers.borrow().get(name) {
            return *known;
        }
        #[cfg(test)]
        OUTLINED_LAYERS_SOUGHT.with(|c| c.set(c.get() + 1));
        let holds = self.symbol_art(name).is_some_and(|art| {
            art.try_walk(&mut |n| {
                let outlined = match &n.kind {
                    NodeKind::SymbolInstance { symbol, .. } => self.outlines_a_layer(symbol),
                    NodeKind::Layer { preview, .. } => !preview && !n.is_template(),
                    _ => false,
                };
                if outlined { Break(()) } else { Continue(()) }
            })
            .is_break()
        });
        self.outlined_layers.borrow_mut().insert(name.to_string(), holds);
        holds
    }

    /// How deep symbols nest in the art of the symbol named `name`: 0 when the art holds no
    /// instance of a symbol in the document, 1 when the symbols its instances show hold none, and
    /// so on. Returns `None` when the document has no such symbol, when the symbol or a symbol
    /// nested in its art holds an instance of itself at any depth, and when symbols nest
    /// 32 (`MAX_DEPTH`) deep: instances of the symbol are then measured by [`SYMBOL_SQUARE`]. The
    /// answer depends only on the document's symbols.
    pub fn depth(&self, name: &str) -> Option<usize> {
        self.note(Reads::Symbols);
        if let Some(d) = self.depths.borrow().get(name) {
            return *d;
        }
        if self.pooled.is_some()
            && let Some(d) = self.with_pool(|pool| pool.depths.get(name).copied())
        {
            return d;
        }
        let read = self.depth_objects.get();
        let mut learned = HashMap::new();
        let d = self.find_depth(name, &mut learned);
        learned.insert(name.to_string(), d);
        if self.pooled.is_some() {
            self.with_pool(|pool| {
                pool.depths.extend(learned.iter().map(|(name, d)| (name.clone(), *d)));
                pool.work = pool.work.saturating_add(self.depth_objects.get().saturating_sub(read));
            });
        }
        self.depths.borrow_mut().extend(learned);
        d
    }

    /// Finds [`Self::depth`] for the symbol named `name` by walking the symbols its art's instances
    /// show, depth first, without recursing. `learned` collects what the walk finds out about the
    /// other symbols it reaches: the depth of each one it walks to the end, and `None` for those on
    /// the way down to a symbol that holds an instance of itself or nests too deep.
    fn find_depth(&self, name: &str, learned: &mut HashMap<String, Option<usize>>) -> Option<usize> {
        // The symbols on the way down from `name`: each with the symbols its art shows that are
        // still to be walked, and the deepest nesting found under it so far.
        let mut path: Vec<(String, Vec<String>, usize)> = vec![(name.to_string(), self.shown(self.symbol_art(name)?), 0)];
        loop {
            let (_, todo, _) = path.last_mut()?;
            let Some(next) = todo.pop() else {
                // Everything under it is walked.
                let (done, _, d) = path.pop()?;
                if d >= MAX_DEPTH {
                    learned.insert(done, None);
                    return give_up(&path, learned);
                }
                learned.insert(done, Some(d));
                let Some((_, _, up)) = path.last_mut() else { return Some(d) };
                *up = (*up).max(d + 1);
                continue;
            };
            let known = learned.get(&next).copied().or_else(|| self.depths.borrow().get(&next).copied());
            match known {
                Some(Some(d)) => {
                    if let Some((_, _, deepest)) = path.last_mut() {
                        *deepest = (*deepest).max(d + 1);
                    }
                }
                // It holds an instance of itself or nests too deep, and so does every symbol on
                // the way down to it.
                Some(None) => return give_up(&path, learned),
                // A symbol that holds an instance of itself.
                None if path.iter().any(|(n, ..)| *n == next) => return give_up(&path, learned),
                // Symbols nested MAX_DEPTH deep under `name`.
                None if path.len() >= MAX_DEPTH => return None,
                None => {
                    if let Some(a) = self.symbol_art(&next) {
                        let todo = self.shown(a);
                        path.push((next, todo, 0));
                    }
                }
            }
        }
    }

    /// The visual bounds of symbol `name`'s art drawn as an instance with transform `xf` draws it
    /// (through its 9-slice guides when it has them, [`Document::place_symbol_art`]), its strokes
    /// at their own weight, the instances in it measured by their art boxes. `None`
    /// when [`Self::depth`] is `None`, in boxes made by [`Self::quick`], while symbol art or a
    /// click's box is measured, and when placing the art through its guides could make more than
    /// [`MAX_SYMBOL_NODES`] objects ([`crate::NineSliceMap::most_placed`]).
    pub(crate) fn placed_visual(&self, name: &str, xf: Affine) -> Option<Rect> {
        self.placed_visual_within(name, xf, MAX_SYMBOL_NODES)
    }

    /// [`Self::placed_visual`], `None` when placing the art through its guides could make more
    /// than `most` objects.
    pub(crate) fn placed_visual_within(&self, name: &str, xf: Affine, most: u64) -> Option<Rect> {
        if self.quick.get() {
            return None;
        }
        self.place_and_measure(name, xf, most)
    }

    /// [`Self::placed_visual`] in boxes made by [`Self::quick`] and while symbol art is measured
    /// too, for a symbol whose art holds an instance of a symbol with 9-slice guides at any depth:
    /// where that instance draws its art depends on the transform of each instance above it. The
    /// art is placed once for each symbol and linear part of `xf`, and the box is moved by the rest
    /// of `xf`. `None` for other symbols, when [`Self::placed_visual`] is `None` outside quick
    /// boxes, and when placing the art would take the objects of the art these boxes have placed
    /// for it past [`MAX_SYMBOL_NODES`], the art placed to measure the instances in placed art
    /// included. The renderer draws no more objects of symbol art than that in one frame.
    pub(crate) fn sliced_visual(&self, name: &str, xf: Affine) -> Option<Rect> {
        let [.., e, f] = xf.as_coeffs();
        self.measure_sliced(name, xf)?.0.map(|v| Affine::translate((e, f)).transform_rect_bbox(v))
    }

    /// What [`Self::sliced_visual`] measures, placed by the linear part of `xf`: the visual box of the
    /// art, and how far the letters in it can stand from their frames and paths
    /// ([`ArtBox::letters_past`]). `None` where [`Self::sliced_visual`] does not place the art.
    fn measure_sliced(&self, name: &str, xf: Affine) -> Option<(Option<Rect>, f64)> {
        if self.copy_limited.get() || !self.art(name)?.sliced {
            return None;
        }
        let [a, b, c, d, ..] = xf.as_coeffs();
        let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
        let key = (name.to_string(), [a, b, c, d].map(f64::to_bits));
        let cached = self.sliced.borrow().get(&key).copied();
        Some(match cached {
            Some(v) => v,
            None => {
                // The most objects placing makes, the art of opacity masks included, is set aside
                // while the art is placed and measured, and what placing did not make is given back.
                let art = self.symbol_art(name)?;
                let most = match self.slice_map(name, linear) {
                    Some(m) => self.in_art(|| m.most_placed_with(art, self)),
                    None => art.count_with_masks() as u64,
                };
                let used = self.sliced_placed.get();
                if used.saturating_add(most) > self.sliced_most {
                    self.shared_refused.set(true);
                    return None;
                }
                self.sliced_placed.set(used + most);
                let measure = |art: &Node| (art.visual(Some(self)), letters_past(art, self));
                let (v, placed) = self.place_and_count(name, linear, MAX_SYMBOL_NODES, measure).unwrap_or(((None, 0.0), 0));
                self.sliced_placed.set(self.sliced_placed.get().saturating_sub(most.saturating_sub(placed)));
                self.sliced.borrow_mut().insert(key, v);
                v
            }
        })
    }

    /// [`Document::symbol_slice_map`] with the guides cutting the art box these boxes measure for
    /// the symbol (its geometric part, which does not depend on the mode of the boxes).
    pub fn slice_map(&self, name: &str, xf: Affine) -> Option<NineSliceMap> {
        self.note(Reads::Symbols);
        let guides = self.doc.symbol_nine_slice(name)?;
        let art = self.art_bounds(name).or_else(|| self.symbol_art(name)?.geometric_bounds())?;
        NineSliceMap::new(guides, art, self.doc.symbol_natural_xf(name), xf)
    }

    /// The box [`Self::placed_visual_within`] returns outside quick boxes.
    fn place_and_measure(&self, name: &str, xf: Affine, most: u64) -> Option<Rect> {
        self.place_and_count(name, xf, most, |art| art.visual(Some(self))).and_then(|(v, _)| v)
    }

    /// What `measure` finds of the art placed as [`Self::place_and_measure`] places it, with the
    /// number of objects of the placed art, the art of opacity masks included. `None` when the art is
    /// not placed.
    fn place_and_count<T>(&self, name: &str, xf: Affine, most: u64, measure: impl Fn(&Node) -> T) -> Option<(T, u64)> {
        self.measure_art(name, |art| {
            let (art, placed) = self.place_for_measurement(name, art, xf, most)?;
            Some((self.in_art(|| measure(&art)), placed))
        })
        .flatten()
    }

    fn place_for_measurement(&self, name: &str, art: &Arc<Node>, xf: Affine, most: u64) -> Option<(Node, u64)> {
        let map = self.slice_map(name, xf);
        let pieces = map.map(|m| self.in_art(|| m.most_placed_with(art, self)));
        if pieces.is_some_and(|pieces| pieces > most) || !self.may_copy(|| copied_objects(art).max(pieces.unwrap_or(0))) {
            return None;
        }
        let placed = match map {
            Some(m) => self.in_art(|| m.place_with(art, self)),
            None => transformed(&self.drawn_art(name, art), xf),
        };
        // Charge for all the pieces placement created, including those removed before measuring.
        let count = placed.count_with_masks() as u64;
        let drawn = if map.is_some() { self.pruned(&placed).unwrap_or(placed) } else { placed };
        Some((drawn, count))
    }

    /// The box in `axes` of `art` placed by `xf`, or through the 9-slice guides in `map` and then
    /// without its hidden members: its geometric box, with `visual` grown to its visual box.
    fn measure_rebuilt(&self, art: &Node, map: Option<NineSliceMap>, xf: Affine, axes: Affine, visual: bool) -> Option<Rect> {
        let placed;
        let art = match map {
            Some(map) => {
                let map = if visual { map } else { map.for_geometric_box() };
                let most = self.in_art(|| map.most_placed_with(art, self));
                if most > MAX_SYMBOL_NODES {
                    self.geometric_work.set(None);
                    return None;
                }
                // Reserve the expanded tree before copying it into the cells. Its Repeat nodes
                // may themselves generate copies during measurement.
                self.charge_geometric_work(most)?;
                if !self.may_copy(|| copied_objects(art).max(most)) {
                    return None;
                }
                let whole = self.in_art(|| map.place_with(art, self));
                placed = self.pruned(&whole).unwrap_or(whole);
                self.charge_geometric_work(placement_work(&placed, self.measures_exact_geometry(), false, self.charges_repeats()))?;
                &placed
            }
            // The placement cache handles translation outside this measurement.
            None if xf == Affine::IDENTITY => art,
            None => {
                if !self.may_copy_art(art) {
                    return None;
                }
                placed = transformed(art, xf);
                &placed
            }
        };
        // Keep exact measurement enabled for nested placements. Brush reach is added by the outer instance.
        let brush = self.brush_art.take();
        let bounds = if visual {
            let visual = art.bounds_in_frame(self, axes, true);
            if self.geometric_work_limit_hit() { None } else { craft_geom::union_opt(visual, art.bounds_in_frame(self, axes, false)) }
        } else {
            art.bounds_in_frame(self, axes, false)
        };
        self.brush_art.set(brush);
        bounds
    }

    /// Runs `f` with instances measured by their art boxes alone.
    pub(crate) fn quickly<R>(&self, f: impl FnOnce() -> R) -> R {
        let was = self.quick.replace(true);
        let r = f();
        self.quick.set(was);
        r
    }

    /// Runs `f` as symbol art is measured: instances measured by their art boxes alone, with the
    /// strokes in their art, and without [`Self::scaled_brush_pad`], which the instance that shows the
    /// art adds once.
    fn with_frames<R>(&self, on: bool, f: impl FnOnce() -> R) -> R {
        let was = self.frames.replace(on);
        let r = f();
        self.frames.set(was);
        r
    }

    /// Runs `f` with the instances it measures measured by the frames of their art
    /// ([`ArtBox::frame`]) instead of what their art draws: the frame of art that holds an instance
    /// is the box its 9-slice guides cut whatever the instance's art hides.
    fn measuring_frames<R>(&self, f: impl FnOnce() -> R) -> R {
        self.with_frames(true, f)
    }

    /// The geometric box of object `n` of symbol art with the instances in it measured by the
    /// frames of their art, hidden objects included: the box that picks the cell of 9-slice guides
    /// `n` is placed by ([`NineSliceMap::place_with`]).
    pub fn slicing_box(&self, n: &Node) -> Option<Rect> {
        self.measuring_frames(|| n.geometric(Some(self)))
    }

    /// The geometric box of an instance of the symbol named `name`, whose art box is `art`,
    /// placed by `xf`: [`ArtBox::frame`] while [`Self::measuring_frames`] runs, otherwise
    /// [`ArtBox::geometric`]. When that box is smaller than the frame of art with 9-slice guides,
    /// the art the guides place is measured, since the guides place some objects whole by the
    /// cell of their center. Quick boxes, and boxes past the work limit, take the box's corners
    /// placed by the guides ([`NineSliceMap::map_point`]) and the box placed by every cell
    /// ([`NineSliceMap::placement_bounds`]).
    pub(crate) fn placed_art_box(&self, name: &str, art: ArtBox, xf: Affine) -> Rect {
        let r = if self.frames.get() { art.frame } else { art.geometric };
        match (r != art.frame).then(|| self.slice_map(name, xf)).flatten() {
            Some(map) => {
                if !self.quick.get()
                    && let Some(bounds) = self.measure_placement(name, xf, Affine::IDENTITY, false)
                    && !self.geometric_work_limit_hit()
                {
                    return bounds;
                }
                let corners =
                    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x0, r.y1), Point::new(r.x1, r.y1)].map(|p| map.map_point(p));
                let placed = corners[1..].iter().fold(Rect::from_points(corners[0], corners[0]), |b, p| b.union_pt(*p));
                placed.union(map.placement_bounds(r))
            }
            None => xf.transform_rect_bbox(r),
        }
    }

    /// The geometric box of instance `inst` of the symbol named `name`, placed by `xf`. The groups that
    /// only its overrides show ([`Self::shown_by_paint`]) are measured apart, and this box holds them
    /// only where the overrides change how the guides place the art. It is the box the 9-slice guides place
    /// the art in ([`Self::guided_box`]), the measured art ([`Self::placed_geometric`]) or its placed
    /// art box, or [`SYMBOL_SQUARE`] when [`Self::art`] is `None`.
    pub(crate) fn instance_geometric(&self, inst: &Node, name: &str, xf: Affine) -> Rect {
        let art = self.art(name);
        let guided = art.and_then(|art| self.guided_box(inst, name, art, xf));
        guided.or_else(|| self.placed_geometric(name, xf)).unwrap_or_else(|| match art {
            Some(art) => self.placed_art_box(name, art, xf),
            None => xf.transform_rect_bbox(SYMBOL_SQUARE),
        })
    }

    /// [`Self::placed_art_box`] of instance `inst` of the symbol named `name`, with the objects that
    /// 9-slice guides place in one piece where they draw ([`Self::guided_box`]).
    pub(crate) fn instance_box(&self, inst: &Node, name: &str, art: ArtBox, xf: Affine) -> Rect {
        self.guided_box(inst, name, art, xf).unwrap_or_else(|| self.placed_art_box(name, art, xf))
    }

    /// The geometric box of instance `inst` of the symbol named `name`, whose art box is `art`, placed
    /// by `xf`, where 9-slice guides place its art outside the evenly scaled art box: its own guides,
    /// with the paints that `inst` changes, or those of an instance in the art. `None` where the box of
    /// the art scales with it, where [`Self::placed_art_box`] and [`Self::placed_geometric`] measure the
    /// art through its guides, and while [`Self::measuring_frames`] runs. Quick boxes, and boxes past
    /// the work limit, give an estimate.
    fn guided_box(&self, inst: &Node, name: &str, art: ArtBox, xf: Affine) -> Option<Rect> {
        if self.frames.get() {
            return None;
        }
        let Some(map) = self.slice_map(name, xf) else {
            return self.nested_guided_box(inst, name, art, xf);
        };
        let quick = self.quick.get();
        let paints = self.moved_paints(inst, name, xf);
        // Art that hides objects is measured through the guides without this, except by quick boxes.
        let moved = if art.geometric == art.frame { self.guides_move(inst, name, art) } else { quick };
        if paints.is_none() && !moved {
            return None;
        }
        self.measure_scaled(inst, name, paints.as_ref(), xf, Affine::IDENTITY).or_else(|| {
            let art = self.instance_art_box(inst, name)?;
            Some(map.axes().transform_rect_bbox(self.placed_in_cells(inst, name, xf, art, &map)))
        })
    }

    /// The geometric box where only the guides of instances in the art can move it.
    fn nested_guided_box(&self, inst: &Node, name: &str, art: ArtBox, xf: Affine) -> Option<Rect> {
        let paints = self.moved_paints(inst, name, xf);
        let [a, b, c, d, ..] = xf.as_coeffs();
        if paints.is_none() && (!art.guides_move || [a, b, c, d] == IDENTITY_LINEAR) {
            return None;
        }
        self.measure_scaled(inst, name, paints.as_ref(), xf, Affine::IDENTITY).or_else(|| self.scaled_estimate(inst, name, paints, xf))
    }

    /// Measure placed art in `frame`, with the instance's paints when they change its placement.
    fn measure_scaled(&self, inst: &Node, name: &str, paints: Option<&SlicedPaints>, xf: Affine, frame: Affine) -> Option<Rect> {
        if self.quick.get() {
            return None;
        }
        let placed = match paints {
            Some(paints) => self.measure_repainted(inst, name, paints.clone(), xf, frame, false),
            None => self.measure_placement(name, xf, frame, false),
        };
        placed.filter(|_| !self.geometric_work_limit_hit())
    }

    /// Whether the 9-slice guides of the symbol named `name`, whose art box is `art`, can place the art
    /// of its instance `inst` in a different box due to hidden art, objects placed whole or rebuilt,
    /// an outer cell ([`crate::SymbolNineSlice::past_art`]), or paint overrides.
    fn guides_move(&self, inst: &Node, name: &str, art: ArtBox) -> bool {
        let Some(guides) = self.doc.symbol_nine_slice(name) else { return false };
        art.geometric != art.frame || guides.past_art() || self.places_whole(name, None) || self.changed_paints(inst, name).is_some()
    }

    /// Whether the art with `inst`'s paints has sliced pieces or overlaps ([`Self::sliced_art`]).
    /// Returns `true` if the art could not be searched.
    fn places_whole(&self, name: &str, inst: Option<&Node>) -> bool {
        self.sliced_art(name, inst).is_none_or(|parts| !parts.pieces.is_empty() || !parts.overlaps.is_empty())
    }

    /// Changed paints when the art has sliced pieces or overlaps with or without the overrides.
    fn changed_paints(&self, inst: &Node, name: &str) -> Option<SlicedPaints> {
        let extras = inst.extras();
        if extras.symbol_overrides.is_empty() && extras.repeater_color.is_none() {
            return None;
        }
        let paints = self.sliced_paints(name, inst);
        (paints != SlicedPaints::default() && (self.places_whole(name, None) || self.places_whole(name, Some(inst)))).then_some(paints)
    }

    /// The paints that can change placement through the symbol's own guides or, for a Repeater
    /// paint, through the guides of instances in its art.
    fn moved_paints(&self, inst: &Node, name: &str, xf: Affine) -> Option<SlicedPaints> {
        let extras = inst.extras();
        if extras.symbol_overrides.is_empty() && extras.repeater_color.is_none() {
            return None;
        }
        if self.slice_map(name, xf).is_some() {
            return self.changed_paints(inst, name);
        }
        (extras.repeater_color.is_some() && self.art(name).is_some_and(|art| art.sliced)).then(|| self.sliced_paints(name, inst))
    }

    /// [`Self::measure_placement`] of the art of the symbol named `name` as instance `inst` paints it,
    /// where `paints` are the paints it changes. Measured once for the instances that differ only in
    /// where they are and in paint that leaves the box alone.
    fn measure_repainted(&self, inst: &Node, name: &str, paints: SlicedPaints, xf: Affine, frame: Affine, visual: bool) -> Option<Rect> {
        self.note(Reads::SharedWork);
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let [p, q, r, s, ..] = frame.as_coeffs();
        let by = (frame * Point::new(e, f)).to_vec2();
        let key = (((name.to_string(), [a, b, c, d].map(f64::to_bits)), [p, q, r, s].map(f64::to_bits), visual), paints);
        if let Some(&placed) = self.repainted_placements.borrow().get(&key) {
            return placed.map(|r| r + by);
        }
        self.geometric_work.get()?;
        let (linear, axes) = (Affine::new([a, b, c, d, 0.0, 0.0]), Affine::new([p, q, r, s, 0.0, 0.0]));
        let map = self.slice_map(name, linear);
        let measure = |art: &Arc<Node>| {
            self.charge_group(art)?;
            let art = crate::symbol_overrides::root_shown(art);
            // Open paths can draw without their fills, so a fill that is held back keeps no path whole.
            let mut art = self.doc.symbol_art_with_open_fills_hidden(name, &art);
            repaint(art.to_mut(), inst);
            let drawn = map.is_none().then(|| self.pruned(&art)).flatten();
            self.measure_rebuilt(drawn.as_ref().unwrap_or(&art), map, linear, axes, visual)
        };
        let placed = self.measure_art(name, measure).flatten();
        if !self.geometric_work_limit_hit() && self.repainted_placements.borrow().len() < MAX_MEASURED_PLACEMENTS {
            self.repainted_placements.borrow_mut().insert(key, placed);
        }
        placed.map(|r| r + by)
    }

    /// The quick geometric box of the art placed by `xf`, with the paints of `inst` when they can
    /// move nested instances. Uses [`Self::estimate_work`] and returns `None` when it runs out.
    fn scaled_estimate(&self, inst: &Node, name: &str, paints: Option<SlicedPaints>, xf: Affine) -> Option<Rect> {
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let key = ((name.to_string(), [a, b, c, d].map(f64::to_bits)), paints);
        let known = self.scaled_estimates.borrow().get(&key).copied();
        let placed = match known {
            Some(placed) => placed,
            None => {
                let art = self.symbol_art(name)?;
                let repainted = key.1.is_some();
                let mut art = if repainted { Arc::clone(art) } else { self.drawn_art(name, art) };
                let left = self.estimate_work_after(placement_work(&art, false, true, false))?;
                let copies = if repainted { 2 } else { 1 };
                if !self.may_copy(|| copied_objects(&art).saturating_mul(copies)) {
                    return None;
                }
                self.estimate_work.set(left);
                let drawn = if repainted {
                    repaint(Arc::make_mut(&mut art), inst);
                    self.pruned(&art)
                } else {
                    None
                };
                let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
                let placed = self.quickly(|| transformed(drawn.as_ref().unwrap_or(&art), linear).geometric(Some(self)));
                if self.scaled_estimates.borrow().len() < MAX_MEASURED_PLACEMENTS {
                    self.scaled_estimates.borrow_mut().insert(key, placed);
                }
                placed
            }
        };
        placed.map(|r| r + craft_geom::Vec2::new(e, f))
    }

    /// The box of the art of instance `inst` of the symbol named `name`, placed by `xf`, and the
    /// transform that maps it to the page: the art box ([`Self::instance_art_box`]) and `xf`. Where
    /// 9-slice guides place the art, it is the box they place it in, along the axes of the instance,
    /// and those axes: the symbol's own guides ([`Self::placed_in_cells`]), or those of an instance in
    /// its art ([`Self::scaled_box`]). So is the box of a turned or mirrored instance whose art lays out
    /// the copies of a Repeat again. `None` when [`Self::art`] is `None`.
    pub(crate) fn placed_box(&self, inst: &Node, name: &str, xf: Affine) -> Option<(Rect, Affine)> {
        let art = self.instance_art_box(inst, name)?;
        if let Some(map) = self.slice_map(name, xf) {
            return Some((self.placed_in_cells(inst, name, xf, art, &map), map.axes()));
        }
        Some(self.scaled_box(inst, name, xf).unwrap_or((art, xf)))
    }

    /// [`Self::placed_box`] where guides of nested instances can move the art, including with the
    /// Repeater paint of `inst`, and where `xf` turns or mirrors a Repeat in the art, which lays out its
    /// copies along the page again. `None` when the art scales with the instance or `xf` flattens it.
    ///
    /// Measuring in the inverse of sheared axes can cut a turned instance in the art differently
    /// from how it is drawn.
    /// [`Self::placed_in_cells`] has the same limitation for art placed by a sheared instance.
    fn scaled_box(&self, inst: &Node, name: &str, xf: Affine) -> Option<(Rect, Affine)> {
        let [a, b, c, d, e, f] = xf.as_coeffs();
        let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
        let paints = self.moved_paints(inst, name, xf);
        let turned = b != 0.0 || c != 0.0 || a < 0.0 || d < 0.0;
        let laid_out_again = turned
            && self.art(name).is_some_and(|art| art.holds_repeats)
            && self.symbol_art(name).is_some_and(|art| self.lays_out_repeats_again(art, linear));
        if paints.is_none()
            && !laid_out_again
            && (keeps_slices(linear) || !self.art(name)?.guides_move || (keeps_size([a, b, c, d]) && !self.nested_instances_use_guides(name, linear)))
        {
            return None;
        }
        // The axes and the scale along them that 9-slice guides use ([`NineSliceMap::new`]).
        let width = a.hypot(b);
        let height = (a * d - b * c).abs() / width;
        let axes = Affine::new([a / width, b / width, c / height, d / height, 0.0, 0.0]);
        let frame = axes.inverse();
        if !frame.is_finite() {
            return None;
        }
        let measured = self.measure_scaled(inst, name, paints.as_ref(), linear, frame);
        let placed = measured.or_else(|| self.scaled_estimate(inst, name, paints, Affine::scale_non_uniform(width, height)))?;
        let placed = self.shown_by_paint(inst, name, linear, frame, false).map_or(placed, |shown| shown.union(placed));
        Some((placed, axes.with_translation(craft_geom::Vec2::new(e, f))))
    }

    /// Whether a nested instance uses its guides in the definition of `name` or after placement by `linear`.
    /// Returns true when the object budget runs out. Searched once for each symbol and `linear`.
    fn nested_instances_use_guides(&self, name: &str, linear: Affine) -> bool {
        let [a, b, c, d, ..] = linear.as_coeffs();
        let key = (name.to_string(), [a, b, c, d].map(f64::to_bits));
        if let Some(&uses) = self.nested_guides.borrow().get(&key) {
            return uses;
        }
        let uses = self.search_nested_guides(name, linear);
        self.nested_guides.borrow_mut().insert(key, uses);
        uses
    }

    /// The search of [`Self::nested_instances_use_guides`].
    fn search_nested_guides(&self, name: &str, linear: Affine) -> bool {
        let mut pending = vec![(name, Affine::IDENTITY)];
        let mut seen = HashSet::new();
        let mut left = MAX_NESTED_SLICE_OBJECTS;
        while let Some((name, parent)) = pending.pop() {
            let Some(art) = self.symbol_art(name) else { continue };
            let cut = art.try_walk(&mut |node| {
                left -= 1;
                if left == 0 {
                    return ControlFlow::Break(());
                }
                let NodeKind::SymbolInstance { symbol, xf } = &node.kind else { return ControlFlow::Continue(()) };
                let authored = parent * xf.with_translation(craft_geom::Vec2::ZERO);
                let [a, b, c, d, ..] = authored.as_coeffs();
                if !seen.insert((symbol.as_str(), [a, b, c, d].map(f64::to_bits))) {
                    return ControlFlow::Continue(());
                }
                if self.slice_map(symbol, authored).is_some() || self.slice_map(symbol, linear * authored).is_some() {
                    return ControlFlow::Break(());
                }
                if self.art(symbol).is_some_and(|art| art.guides_move) {
                    pending.push((symbol, authored));
                }
                ControlFlow::Continue(())
            });
            if cut.is_break() {
                return true;
            }
        }
        false
    }

    /// The corners (top left, top right, bottom right, bottom left) of the box that the art of
    /// instance `inst` of the symbol named `name` fills, placed by `xf` ([`Self::placed_box`]), or of
    /// [`SYMBOL_SQUARE`] when it has none.
    pub(crate) fn placed_corners(&self, inst: &Node, name: &str, xf: Affine) -> [Point; 4] {
        let (r, axes) = self.placed_box(inst, name, xf).unwrap_or((SYMBOL_SQUARE, xf));
        [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| axes * Point::from(p))
    }

    /// The box, along the axes of the instance ([`NineSliceMap::axes`]), of the art of instance `inst`
    /// of the symbol named `name`, placed by `xf` through `map`, the symbol's 9-slice guides. `art` is
    /// the art's own box. The guides move the sides of the objects they cut
    /// ([`NineSliceMap::map_point`]). An object that they place in one piece is placed by the cell of
    /// its center, so it can draw outside the corners of the art. An object that they draw in each cell
    /// and that rebuilds when scaled, such as a Repeat, can draw short of the moved sides. Such
    /// objects, and the clipping paths that clip by an overlap with them, are measured as drawn on the
    /// page, once for the instances that differ only in where they are and in paint that leaves the box
    /// alone. Quick boxes, and boxes past the work limit, place the boxes the objects have in the art,
    /// and those of an object that shows symbols with guides of their own through those guides too.
    /// When the work runs out before the paints of the instance are looked at, the box holds the art
    /// however those paints make the guides place it.
    fn placed_in_cells(&self, inst: &Node, name: &str, xf: Affine, art: Rect, map: &NineSliceMap) -> Rect {
        use vectorcraft_color::Paint;
        let cells = &map.along_axes();
        let sides = |r: Rect| Rect::from_points(cells.map_point(Point::new(r.x0, r.y0)), cells.map_point(Point::new(r.x1, r.y1)));
        let quick = |piece: &SlicedPiece| {
            if !matches!(piece.across, AcrossGuides::Whole) {
                return sides(piece.drawn);
            }
            let cell = cells.cell_at(piece.slicing.center());
            // Placing the art copies it and lays its Repeats out again, so that work is counted on its
            // own: this also runs once the measuring work has run out.
            let left = piece.resliced.and_then(|work| self.estimate_work_after(work));
            let resliced = left.filter(|_| self.may_copy_art(&piece.art)).and_then(|left| {
                self.estimate_work.set(left);
                self.quickly(|| transformed(&piece.art, cell).geometric(Some(self)))
            });
            resliced.unwrap_or_else(|| cell.transform_rect_bbox(piece.drawn))
        };
        let quick_overlap = |overlap: &SlicedOverlap| overlap.estimate(cells, &sides, &quick);
        let [a, b, c, d, ..] = xf.as_coeffs();
        let placing = (name.to_string(), [a, b, c, d].map(f64::to_bits));
        let estimate = |parts: &SlicedArt, paints: SlicedPaints| {
            let key = (placing.clone(), paints);
            if let Some(&placed) = self.sliced_estimates.borrow().get(&key) {
                return placed;
            }
            let placed = parts.placed(&sides, &quick, &quick_overlap);
            let mut kept = self.sliced_estimates.borrow_mut();
            if kept.len() < MAX_MEASURED_PLACEMENTS {
                kept.insert(key, placed);
            }
            placed
        };
        let Some(parts) = self.sliced_art(name, Some(inst)) else {
            let extras = inst.extras();
            let overrides = extras.symbol_overrides.iter().flat_map(|o| [&o.fill, &o.stroke]).flatten();
            // These paints keep an object whole when it draws symbol art, by a brush for one.
            let mut paints = overrides.chain(extras.repeater_color.as_deref());
            // So does the paint of a type path that an opacity override shows.
            let whole = paints.any(|p| !matches!(p, Paint::None | Paint::Solid { .. }))
                || self.sliced_paints(name, inst).switched.iter().any(|(_, shown)| *shown)
                || self.shown_art(inst, name, false).is_some();
            let placed = if whole { sides(art).union(cells.placement_bounds(art)) } else { sides(art) };
            let parts = self.sliced_art(name, None).and_then(|parts| estimate(&parts, SlicedPaints::default()));
            return parts.map_or(placed, |parts| placed.union(parts));
        };
        if parts.pieces.is_empty() && parts.overlaps.is_empty() {
            return sides(art);
        }
        if self.quick.get() {
            return estimate(&parts, self.sliced_paints(name, inst)).unwrap_or_else(|| sides(art));
        }
        self.note(Reads::SharedWork);
        let key = (placing.clone(), self.sliced_paints(name, inst));
        if let Some(placed) = self.sliced_instances.borrow().get(&key) {
            return *placed;
        }
        if self.geometric_work_limit_hit() {
            return estimate(&parts, key.1).unwrap_or_else(|| sides(art));
        }
        // A Grid Repeat lays out its rows and columns along the page, so in an instance that turns,
        // slants or mirrors them the objects are placed on the page and then measured along its axes.
        let axes = map.axes();
        let upright = axes.with_translation(craft_geom::Vec2::ZERO) == Affine::IDENTITY;
        let (page, to_axes) = if upright { (cells, Affine::IDENTITY) } else { (map, axes.inverse()) };
        let in_one_piece = |piece: &SlicedPiece| {
            self.charge_group(&piece.art)?;
            transformed(&piece.art, page.cell_at(piece.slicing.center())).bounds_in_frame(self, to_axes, false)
        };
        let measured_piece = |piece: &SlicedPiece| {
            let measured = match &piece.across {
                AcrossGuides::Whole => in_one_piece(piece),
                _ if cells.cells_reached(piece.slicing).len() <= 1 => in_one_piece(piece),
                AcrossGuides::Cut => return sides(piece.drawn),
                AcrossGuides::Clipped { at, full } => {
                    let art = full.as_deref().unwrap_or(&piece.art);
                    self.measure_in_cells(art, *at, page, to_axes)
                }
            };
            measured.filter(|_| !self.geometric_work_limit_hit() && !self.copy_limited.get()).unwrap_or_else(|| quick(piece))
        };
        let measured_overlap = |overlap: &SlicedOverlap| {
            let mask = Node::new(crate::NodeId(0), NodeKind::Group { children: vec![Arc::clone(&overlap.clip)], clip: true });
            let measured = self.measure_in_cells(&mask, Nesting::default(), page, to_axes);
            if self.geometric_work_limit_hit() || self.copy_limited.get() { quick_overlap(overlap) } else { measured }
        };
        let placed = parts.placed(&sides, &measured_piece, &measured_overlap).unwrap_or_else(|| sides(art));
        if !self.geometric_work_limit_hit() && !self.copy_limited.get() && self.sliced_instances.borrow().len() < MAX_MEASURED_PLACEMENTS {
            self.sliced_instances.borrow_mut().insert(key, placed);
        }
        placed
    }

    /// Measure `n` at nesting `at` through the slice `map`, in the frame given by `to_axes`.
    /// A clip group contributes its clip region. If both allowances hold, `None` means no visible box.
    fn measure_in_cells(&self, n: &Node, at: Nesting, map: &NineSliceMap, to_axes: Affine) -> Option<Rect> {
        if self.geometric_work_limit_hit() || self.copy_limited.get() {
            return None;
        }
        let map = map.for_geometric_box();
        let most = self.in_art(|| map.most_nested(n, at, self));
        self.charge_geometric_work(most)?;
        if !self.may_copy(|| most) {
            return None;
        }
        let placed = self.in_art(|| map.place_nested(n, at, self));
        if self.geometric_work_limit_hit() || self.copy_limited.get() {
            return None;
        }
        self.charge_geometric_work(placement_work(&placed, self.measures_exact_geometry(), false, self.charges_repeats()))?;
        placed.bounds_in_frame(self, to_axes, false)
    }

    /// The [`SlicedPaints`] of instance `inst` of the symbol named `name`.
    fn sliced_paints(&self, name: &str, inst: &Node) -> SlicedPaints {
        let extras = inst.extras();
        let overrides = &extras.symbol_overrides;
        let switches = |art: &Arc<Node>| {
            let mut switched = crate::symbol_overrides::opacity_switches(art, overrides);
            switched.retain(|(path, _)| self.opacity_places(name, art, path));
            switched
        };
        SlicedPaints {
            paints: crate::symbol_overrides::paint_key(overrides),
            one_paint: extras.repeater_color.as_deref().map(crate::symbol_overrides::PaintExtent::of),
            switched: self.symbol_art(name).map(switches).unwrap_or_default(),
        }
    }

    /// Whether 9-slice guides can place the object that `path` names in `art`, the art of the symbol
    /// named `name`, another way once its opacity shows or hides it: a type path that then draws in it
    /// or in its opacity masks draws symbol art. The members of a group or layer are placed one by one
    /// whatever its own opacity. A visible effect can draw mapped symbol art once an override gives
    /// it paint and the object shows. Each object is searched once.
    fn opacity_places(&self, name: &str, art: &Node, path: &[u32]) -> bool {
        let Some(n) = crate::symbol_overrides::part(art, path) else { return false };
        if path.len() < MAX_SLICE_DEPTH as usize && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return false;
        }
        if let Some(&places) = self.opacity_placed.borrow().get(name).and_then(|paths| paths.get(path)) {
            return places;
        }
        // A paint override can make a visible effect draw mapped art.
        let mut places = false;
        let mut stack = vec![n];
        while !places && let Some(n) = stack.pop() {
            places = type_path_draws_symbols(n, |pattern| self.tile_draws_symbols(pattern)) || has_visible_effects(n);
            stack.extend(n.children().into_iter().flatten().map(|c| &**c).filter(|c| c.visible));
            stack.extend(n.extras().mask.as_ref().filter(|m| mask_draws(m)).map(|m| &*m.art));
        }
        self.opacity_placed.borrow_mut().entry(name.to_string()).or_default().insert(path.to_vec(), places);
        places
    }

    /// The objects in the art of the symbol named `name` by how 9-slice guides place them, with the
    /// paints and opacities that instance `inst` changes. Searched once for each symbol and
    /// [`SlicedPaints`]. The art with these changes is charged to the measuring work, and `None` when
    /// that runs out.
    fn sliced_art(&self, name: &str, inst: Option<&Node>) -> Option<Arc<SlicedArt>> {
        let paints = inst.map(|inst| self.sliced_paints(name, inst)).unwrap_or_default();
        let repainted = inst.filter(|_| paints != SlicedPaints::default());
        self.note(if repainted.is_some() { Reads::SharedWork } else { Reads::Symbols });
        let key = (name.to_string(), paints);
        if let Some(parts) = self.sliced_arts.borrow().get(&key) {
            return Some(Arc::clone(parts));
        }
        let art = self.symbol_art(name)?;
        if repainted.is_some() {
            self.charge_group(art)?;
        } else if !self.may_copy_art(art) {
            return None;
        }
        let art = crate::symbol_overrides::root_shown(art);
        // Open paths can draw without their fills, so a fill that is held back keeps no path whole.
        let mut art = self.doc.symbol_art_with_open_fills_hidden(name, &art);
        if let Some(inst) = repainted {
            repaint(art.to_mut(), inst);
        }
        let mut parts = SlicedArt::default();
        self.in_art(|| self.sort_sliced(&art, false, 0, &mut parts));
        let parts = Arc::new(parts);
        self.sliced_arts.borrow_mut().insert(key, Arc::clone(&parts));
        Some(parts)
    }

    /// Add `n`, an object of symbol art at nesting depth `depth`, to `parts`, following
    /// [`NineSliceMap::place_with`]: the members of groups, layers and compound paths one by one.
    /// Hidden members are left out, and so are clip groups without art to show unless a group they are
    /// in, as `painted` says, paints along its members. Of a clip group only the objects that shape
    /// its clip region count.
    fn sort_sliced(&self, n: &Node, painted: bool, depth: u32, parts: &mut SlicedArt) {
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } if depth < MAX_SLICE_DEPTH && n.clips() => {
                let Some(clip) = n.clipping_path() else { return };
                let mut region = SlicedArt::default();
                self.sort_sliced_clip(clip, depth, &mut region);
                if region.overlaps.is_empty() {
                    parts.cut = craft_geom::union_opt(parts.cut, region.cut);
                    parts.pieces.append(&mut region.pieces);
                } else if let Some(slicing) = self.slicing_box(n) {
                    // The guides place the whole region when it lies in one cell, and else the members of the
                    // clipping path one by one.
                    let drawn = n.geometric(Some(self));
                    parts.overlaps.push(SlicedOverlap { clip: Arc::clone(clip), slicing, drawn, members: vec![region] });
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if depth < MAX_SLICE_DEPTH => {
                let painted = painted || n.appearance.paints_members();
                for c in n.drawn_children().filter(|c| painted || !c.is_clip_without_art()) {
                    self.sort_sliced(c, painted, depth + 1, parts);
                }
            }
            NodeKind::Compound { children, .. } if depth < MAX_SLICE_DEPTH && plain_paint(n) => {
                children.iter().for_each(|c| self.sort_sliced(c, painted, depth + 1, parts));
            }
            _ => self.sort_sliced_object(n, false, painted, depth, parts),
        }
    }

    /// Add the objects that shape the region of `clip`, a clipping path or a member of one, at nesting
    /// depth `depth`, to `parts` ([`Self::sort_sliced`]). A group that clips to where its members overlap
    /// adds that overlap, also as a member of another group ([`Node::holds_clip_overlap`]).
    fn sort_sliced_clip(&self, clip: &Arc<Node>, depth: u32, parts: &mut SlicedArt) {
        let mut shape = clip;
        while let Some(nested) = shape.clipping_path() {
            shape = nested;
        }
        if depth >= MAX_SLICE_DEPTH || !shape.holds_clip_overlap() {
            let sources = shape.clip_sources().unwrap_or_else(|| if shape.has_clip_shapes() { vec![shape] } else { vec![] });
            return sources.into_iter().for_each(|c| self.sort_sliced_object(c, true, true, depth + 1, parts));
        }
        if !shape.clips_by_overlap() {
            return shape.clip_members().for_each(|c| self.sort_sliced_clip(c, depth + 1, parts));
        }
        let members = shape.clip_members().map(|c| {
            let mut member = SlicedArt::default();
            self.sort_sliced_clip(c, depth + 1, &mut member);
            member
        });
        let members: Vec<SlicedArt> = members.collect();
        let drawn = clip.clip_box(Some(self));
        if members.iter().all(|m| m.pieces.is_empty() && m.overlaps.is_empty()) {
            parts.cut = craft_geom::union_opt(parts.cut, drawn);
        } else if let Some(slicing) = self.slicing_box(clip) {
            // Members that do not overlap in the art can do so once the guides place them apart.
            parts.overlaps.push(SlicedOverlap { clip: Arc::clone(clip), slicing, drawn, members });
        }
    }

    /// Add `n` to `parts` as one object ([`Self::sort_sliced`]): `clips` when it is, or lies in, a
    /// clipping path.
    fn sort_sliced_object(&self, n: &Node, clips: bool, painted: bool, depth: u32, parts: &mut SlicedArt) {
        let whole = self.stays_whole(n, clips, depth);
        let pruned = without_hidden_members(n, painted);
        let shown = pruned.as_ref().unwrap_or(n);
        let Some(drawn) = shown.geometric(Some(self)) else { return };
        // The hidden members of a live object count in the box that picks its cell.
        let slicing = if whole || self.rebuilds_when_scaled(n) { self.slicing_box(n) } else { None };
        match slicing {
            Some(slicing) => {
                let resliced = (whole && self.draws_sliced_symbols(shown)).then(|| placement_work(shown, false, true, false));
                let across = if whole {
                    AcrossGuides::Whole
                } else if is_cut(n, clips, depth) {
                    AcrossGuides::Cut
                } else {
                    AcrossGuides::Clipped { at: Nesting { depth, clips, painted }, full: pruned.is_some().then(|| Box::new(n.clone())) }
                };
                parts.pieces.push(SlicedPiece { across, resliced, slicing, drawn, art: shown.clone() });
            }
            None => parts.cut = craft_geom::union_opt(parts.cut, Some(drawn)),
        }
    }

    /// Whether 9-slice guides place `n`, an object of symbol art at nesting depth `depth`, in one
    /// piece: it draws symbol art ([`Self::draws_symbol_art`]) and is not a path that they cut
    /// ([`is_cut`]). In a clipping path (`clips`) they place any other object but an image in one piece.
    fn stays_whole(&self, n: &Node, clips: bool, depth: u32) -> bool {
        !is_cut(n, clips, depth) && ((clips && !matches!(n.kind, NodeKind::Image(_))) || self.draws_symbol_art(n))
    }

    /// Whether drawing `n` draws the art of a symbol ([`draws_symbol_art_with`]), also by a pattern of
    /// the document whose tile, or a pattern in that tile, draws symbol art as the document is drawn
    /// ([`Document::with_open_fills_hidden`]).
    pub(crate) fn draws_symbol_art(&self, n: &Node) -> bool {
        draws_symbol_art_with(n, |pattern| self.tile_draws_symbols(pattern), |n| self.draws_mapped(n))
    }

    /// Whether the 3D effects of `n` draw symbol art ([`draws_mapped_symbols`]). An object is
    /// checked again only after another one with its id, and where a budget that has refused art can leave
    /// the check incomplete.
    fn draws_mapped(&self, n: &Node) -> bool {
        let three_d = |a: &crate::Appearance| crate::node::three_d(&a.effects) || a.items.iter().any(|i| crate::node::three_d(i.effects()));
        let on_path = || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(three_d));
        if !three_d(&n.appearance) && !on_path() {
            return false;
        }
        if crate::live::budget_refused() {
            return draws_mapped_symbols(self.doc, n);
        }
        let known = self.mapped_objects.borrow().get(&n.id).filter(|(m, _)| m == n).map(|&(_, draws)| draws);
        known.unwrap_or_else(|| {
            let draws = draws_mapped_symbols(self.doc, n);
            self.mapped_objects.borrow_mut().insert(n.id, (n.clone(), draws));
            draws
        })
    }

    /// Whether the tile of the document's pattern `name` draws symbol art. Each tile is searched once.
    fn tile_draws_symbols(&self, name: &str) -> bool {
        if let Some(&draws) = self.symbol_tiles.borrow().get(name) {
            return draws;
        }
        let mut draws = false;
        let mut seen = HashSet::from([name.to_string()]);
        let mut tiles = vec![name.to_string()];
        while !draws && let Some(tile) = tiles.pop() {
            draws = self.doc.pattern(&tile).is_some_and(|def| {
                def.art.iter().any(|n| {
                    let pattern = |nested: &str| {
                        if seen.insert(nested.to_string()) {
                            tiles.push(nested.to_string());
                        }
                        false
                    };
                    draws_symbol_art_with(&self.doc.tile_with_open_fills_hidden(&tile, n), pattern, |n| self.draws_mapped(n))
                })
            });
        }
        self.symbol_tiles.borrow_mut().insert(name.to_string(), draws);
        draws
    }

    /// The art `art` of the symbol named `name` as instances draw it, without its hidden members
    /// ([`without_hidden_members`]). `art` itself when it has none to leave out, and when nothing
    /// in it is drawn: transformed measurements then measure its outlines. Each symbol's art is
    /// pruned once for these boxes.
    fn drawn_art(&self, name: &str, art: &Arc<Node>) -> Arc<Node> {
        if let Some(shown) = self.drawn.borrow().get(name) {
            return Arc::clone(shown);
        }
        let shown = self.pruned(art).map_or_else(|| Arc::clone(art), Arc::new);
        self.drawn.borrow_mut().insert(name.to_string(), Arc::clone(&shown));
        shown
    }

    fn in_art<R>(&self, f: impl FnOnce() -> R) -> R {
        let pad = self.brush_art.take();
        let strokes = self.art_strokes.replace(true);
        let consulted = self.consulted.take();
        let r = self.quickly(f);
        self.brush_art.set(pad);
        self.art_strokes.set(strokes);
        *self.consulted.borrow_mut() = consulted;
        r
    }

    /// The names of the symbols of the document that the instances in `art` show, each once.
    fn shown(&self, art: &Node) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut names = vec![];
        let mut objects = 0;
        art.walk(&mut |n| {
            objects += 1;
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && seen.insert(symbol.as_str())
                && self.symbol_art(symbol).is_some()
            {
                names.push(symbol.clone());
            }
        });
        self.depth_objects.set(self.depth_objects.get().saturating_add(objects));
        // Reading them leaves less room for copies.
        self.may_copy(|| objects);
        names
    }
}

/// The cost of copying and measuring authored art, including a conservative layout cost for
/// live Repeats in quick queries. Nested symbol placements are charged
/// separately on their cache misses. Exact Repeat measurement charges layout where its placements are made.
pub(crate) fn geometric_measurement_cost(node: &Node, measure_copies: bool) -> u64 {
    placement_work(node, measure_copies, true, true)
}

/// [`geometric_measurement_cost`] for a placed copy of `node`, which also transforms the art of
/// its unlinked opacity masks ([`crate::pattern::place_art`]).
pub(crate) fn copy_measurement_cost(node: &Node, measure_copies: bool) -> u64 {
    geometric_measurement_cost(node, measure_copies).saturating_add(unlinked_mask_work(node, MaskScope::default()))
}

/// The work of copying `node` alone, without its children: the node, its anchors and the art of its
/// opacity mask. Live Repeats count as nodes, since a copy does not lay them out.
pub(crate) fn own_copy_work(node: &Node) -> u64 {
    fn with_children(node: &Node) -> u64 {
        node.children().into_iter().flatten().fold(own_copy_work(node), |work, child| work.saturating_add(with_children(child)))
    }
    let mask = node.extras().mask.as_ref().map_or(0, |mask| with_children(&mask.art));
    geometry_work(node).saturating_add(mask).saturating_add(1)
}

/// The geometry of the masks of `node`, in `outer`, and its descendants that
/// [`geometric_measurement_cost`] leaves out because they do not move with their objects, masks
/// inside mask art included.
fn unlinked_mask_work(node: &Node, outer: MaskScope) -> u64 {
    let scope = outer.at(node);
    let mask = node.extras().mask.as_ref().map_or(0, |m| {
        // The mask's art moves as authored: its Repeats are not expanded.
        let own = if scope.moves(m) { 0 } else { placement_work(&m.art, true, true, true) };
        own.saturating_add(unlinked_mask_work(&m.art, scope.mask_art()))
    });
    node.children().into_iter().flatten().fold(mask, |total, child| total.saturating_add(unlinked_mask_work(child, scope)))
}

/// The objects in a copy of `art`, with its ruler guides and the art of its opacity masks.
fn copied_objects(art: &Node) -> u64 {
    let mut count = 0;
    art.walk(&mut |n| count += 1 + n.extras().mask.as_ref().map_or(0, |m| copied_objects(&m.art)));
    count
}

/// The most objects that [`crate::symbol_overrides::dynamic_art`] copies of `art` for instance
/// `inst`: all of them when the instance scales their strokes, otherwise the root and the objects on
/// the way to each one that the instance overrides.
fn changed_objects(art: &Node, inst: &Node) -> u64 {
    let all = copied_objects(art);
    if crate::symbol_overrides::scales_art_strokes(inst) {
        return all;
    }
    inst.extras().symbol_overrides.iter().fold(1, |sum: u64, o| sum.saturating_add(o.path.len() as u64)).min(all)
}

// Sliced placements reserve their expanded node count, including masks, before placing art.
fn placement_work(node: &Node, measure_copies: bool, count_nodes: bool, count_geometry: bool) -> u64 {
    scoped_placement_work(node, MaskScope::default(), measure_copies, count_nodes, count_geometry)
}

/// [`placement_work`] for a `node` in `outer`.
fn scoped_placement_work(node: &Node, outer: MaskScope, measure_copies: bool, count_nodes: bool, count_geometry: bool) -> u64 {
    let scope = outer.at(node);
    let repeats = match &node.kind {
        NodeKind::Repeat(_) if measure_copies => 0,
        NodeKind::Repeat(repeat) => repeat.kind.count() as u64,
        _ => 0,
    };
    // Ordinary callers keep their node and Repeat budgets so a dense path does not
    // change a geometric query into an enclosing-rectangle estimate.
    let geometry = if count_geometry { geometry_work(node) } else { 0 };
    let own = u64::from(count_nodes && !node.is_ruler_guide()).saturating_add(repeats).saturating_add(geometry);
    // When counting transformed geometry, a mask that stays in place shares its art.
    let mask = node
        .extras()
        .mask
        .as_ref()
        .filter(|m| !count_geometry || scope.moves(m))
        .map_or(0, |m| scoped_placement_work(&m.art, scope.mask_art(), false, count_nodes, count_geometry));
    let child_measures_copies = measure_copies
        && matches!(
            node.kind,
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } | NodeKind::Intertwine { .. } | NodeKind::Repeat(_)
        );
    node.children().into_iter().flatten().fold(own.saturating_add(mask), |total, child| {
        total.saturating_add(scoped_placement_work(child, scope, child_measures_copies, count_nodes, count_geometry))
    })
}

fn geometry_work(node: &Node) -> u64 {
    let path_work =
        |path: &craft_geom::PathData| path.subpaths.iter().fold(0_u64, |total, subpath| total.saturating_add(1 + subpath.anchors.len() as u64));
    match &node.kind {
        NodeKind::Path { path, .. } => path_work(path),
        NodeKind::Blend { spec, .. } => spec.spine.as_ref().map_or(0, path_work),
        NodeKind::Text(text) => match &text.kind {
            crate::TextKind::Area { frame } | crate::TextKind::OnPath { path: frame, .. } => path_work(frame),
            crate::TextKind::Point => 0,
        },
        NodeKind::Envelope { kind, .. } => match &**kind {
            crate::EnvelopeKind::TopObject { path, .. } => path_work(path),
            crate::EnvelopeKind::Mesh { points, .. } => points.len() as u64,
            crate::EnvelopeKind::Warp { .. } => 0,
        },
        NodeKind::Mesh(mesh) => mesh.points.len() as u64,
        _ => 0,
    }
}

/// Whether 9-slice guides cut `n`, an object of symbol art at nesting depth `depth`, as one path: a
/// path in plain paint, or any path in a clipping path (`clips`).
fn is_cut(n: &Node, clips: bool, depth: u32) -> bool {
    depth < MAX_SLICE_DEPTH && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && (clips || plain_paint(n))
}

/// Live geometry for which transforming a cached rectangle can miss the rebuilt outline.
fn has_rebuilt_geometry(node: &Node) -> bool {
    use crate::LiveShape;
    let radii: &[f64] = match node.live_shape() {
        Some(LiveShape::Rectangle { radii, .. }) => radii,
        Some(LiveShape::Polygon { radii, .. } | LiveShape::Star { radii, .. } | LiveShape::Path { radii, .. }) => radii,
        _ => &[],
    };
    matches!(node.kind, NodeKind::Repeat(_)) || radii.iter().any(|r| *r > 0.0)
}

fn has_legacy_corners(node: &Node) -> bool {
    let Some(crate::LiveShape::Rectangle { radii, xf, .. }) = node.live_shape() else { return false };
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    (x - y).abs() > 1e-12 * x.max(y) && radii.iter().any(|r| *r > 0.0)
}

/// A plain grid's offsets scale with its source and spacing while both pitches stay at or above
/// the layout floor. Other Repeat kinds and sources that can reshape require a fresh measure.
fn minimum_uniform_scale(node: &Node) -> f64 {
    let NodeKind::Repeat(repeat) = &node.kind else { return f64::INFINITY };
    let RepeatKind::Grid { h_spacing, v_spacing, .. } = repeat.kind else { return f64::INFINITY };
    if !repeat.source.iter().all(|n| matches!(n.kind, NodeKind::Path { .. }) && n.extras().perspective.is_none()) {
        return f64::INFINITY;
    }
    let Some(bounds) = repeat.source_bounds() else { return f64::INFINITY };
    let (w, h) = (bounds.width() + h_spacing, bounds.height() + v_spacing);
    if w.is_finite() && h.is_finite() && w.min(h) >= MIN_GRID_PITCH { MIN_GRID_PITCH / w.min(h) } else { f64::INFINITY }
}

fn positive_uniform_scale([a, b, c, d]: [f64; 4]) -> Option<f64> {
    // Repeat spacing uses the square root of the determinant.
    (a == d && b == 0.0 && c == 0.0 && a > 0.0 && (a * a).is_normal()).then_some(a)
}

/// `b` with each side that overflows at the largest finite number, so that it holds everything in `b`
/// at finite coordinates.
fn with_finite_sides(b: Rect) -> Rect {
    Rect::new(b.x0.max(-f64::MAX), b.y0.max(-f64::MAX), b.x1.min(f64::MAX), b.y1.min(f64::MAX))
}

/// The linear part of `xf`.
fn linear(xf: Affine) -> [f64; 4] {
    let [a, b, c, d, ..] = xf.as_coeffs();
    [a, b, c, d]
}

/// Whether `xf` does more than move and scale evenly.
fn turns_or_stretches(xf: Affine) -> bool {
    positive_uniform_scale(linear(xf)).is_none()
}

/// How symbol art is shown, for [`SymbolBoxes::draws_inline_repeat`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct InlineUse {
    /// The art is in an inline graphic of type.
    inline: bool,
    /// Something around the art turns it or stretches it unevenly.
    turned: bool,
}

/// The symbols that the inline graphics of `t` show, and how, with `turned` for what is around the
/// type. Type on a path and vertical type can turn their characters, and so can a character's own
/// rotation and scales.
fn inlines_shown(t: &crate::TextObject, turned: bool) -> impl Iterator<Item = (&str, InlineUse)> {
    let turned = turned || turns_or_stretches(t.xf) || t.vertical || matches!(t.kind, crate::TextKind::OnPath { .. });
    t.runs.iter().filter_map(move |r| {
        let turned = turned || r.style.rotation != 0.0 || r.style.h_scale != r.style.v_scale;
        Some((r.inline.as_ref()?.symbol.as_str(), InlineUse { inline: true, turned }))
    })
}

/// Whether the linear part of a placement maps each coordinate axis to a coordinate axis.
fn keeps_axes([a, b, c, d]: [f64; 4]) -> bool {
    (a == 0.0 && d == 0.0) || (b == 0.0 && c == 0.0)
}

/// Records every symbol on `path` in `learned` as one whose instances are measured by
/// [`SYMBOL_SQUARE`]. Returns `None`.
fn give_up(path: &[(String, Vec<String>, usize)], learned: &mut HashMap<String, Option<usize>>) -> Option<usize> {
    for (n, ..) in path {
        learned.insert(n.clone(), None);
    }
    None
}

/// The box round all of symbol art `n`, the art outside its clipping paths included, and the
/// farthest its strokes reach past that box. Strokes keep their weight when the art is placed, so
/// any placement of the art lies within its transform of the box, grown by that reach. `None` when
/// placing the art can reshape it: for repeats, blends, envelopes, live corners, art in perspective,
/// and instances that change the art they show or whose symbol has 9-slice guides or no art box.
fn unclipped_reach(n: &Node, symbols: &SymbolBoxes) -> Option<(Option<Rect>, f64)> {
    if n.extras().perspective.is_some() || has_rebuilt_geometry(n) {
        return None;
    }
    let own = n.appearance.outset();
    match &n.kind {
        NodeKind::Path { path, .. } => Some((path.control_bounds(), own)),
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Intertwine { children } => {
            let (mut bounds, mut reach) = (None, 0.0_f64);
            for c in children {
                let (b, r) = unclipped_reach(c, symbols)?;
                (bounds, reach) = (craft_geom::union_opt(bounds, b), reach.max(r));
            }
            Some((bounds, reach + own))
        }
        NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } => None,
        NodeKind::SymbolInstance { symbol, xf } => {
            if !n.extras().symbol_overrides.is_empty() || symbols.doc.symbol_nine_slice(symbol).is_some() {
                return None;
            }
            let (b, r) = symbols.art(symbol)?.unclipped?;
            Some((Some(xf.transform_rect_bbox(b)), r * n.art_stroke_scale().max(1.0) + own))
        }
        // Character strokes scale with the art, and its visual box holds them.
        NodeKind::Text(t) => Some((n.visual(Some(symbols)), own + t.type_path_outset())),
        _ => Some((n.geometric(Some(symbols)), own)),
    }
}

/// Change the paints of `art`, the art of a symbol, as its instance `inst` does ([`SlicedPaints`]).
fn repaint(art: &mut Node, inst: &Node) {
    crate::symbol_overrides::apply(art, &inst.extras().symbol_overrides);
    if let Some(color) = inst.extras().repeater_color.as_deref() {
        crate::pattern::color_repeat_copy(art, color);
    }
}

/// `n` without its hidden members ([`without_hidden_members`]): `None` when it has none to leave
/// out, or when what is left has no geometric box.
pub(crate) fn pruned_drawn_art(n: &Node) -> Option<Node> {
    without_hidden_members(n, false).filter(|pruned| pruned.geometric_bounds().is_some())
}

/// Two copies of the same art with different paints, both without the members that neither of them
/// draws ([`without_undrawn_members`]). `None` when there is no such member, or when what is left has
/// no geometric box.
pub(crate) fn pruned_alike(copies: [&Node; 2]) -> Option<[Node; 2]> {
    without_undrawn_members(copies, false, &|| true).filter(|pruned| pruned.iter().all(|n| n.geometric_bounds().is_some()))
}

/// `n` without the hidden members of its groups, layers and intertwines at every depth, which the
/// canvas does not draw, and without the clip groups and clip layers left drawing nothing
/// ([`Node::is_clip_without_art`]) unless `n` or an ancestor, which `painted` says, paints its
/// members along their shapes. A clip group's clipping path and the first member of a Live Shape
/// or Image Trace object (its stored shape or source image) stay, and so do the clip groups in a
/// clipping path, whose own clipping paths add to the region it clips to ([`Node::clip_shapes`]).
/// The sources of a repeat stay whole, since its layout spaces the copies by them. `None` when
/// nothing changes.
pub fn without_hidden_members(n: &Node, painted: bool) -> Option<Node> {
    without_undrawn_members([n], painted, &|| true).map(|[n]| n)
}

/// [`without_hidden_members`] for `copies` of the same art that differ only in their paints: each
/// loses the same members. A clip group or clip layer goes only when it draws nothing in every copy
/// and no copy of an ancestor paints its members along their shapes. `may_copy` is asked before each
/// group, layer or intertwine that loses a member is copied, and one it refuses stays as it is.
pub(crate) fn without_undrawn_members<const N: usize>(copies: [&Node; N], painted: bool, may_copy: &dyn Fn() -> bool) -> Option<[Node; N]> {
    let n = *copies.first()?;
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. }) {
        return None;
    }
    let count = n.children()?.len();
    let paints = |n: &&Node| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.paints_members();
    let painted = painted || copies.iter().any(paints);
    let clip_at = n.clipping_path_index();
    let kept = clip_at.or_else(|| (n.extras().shaper.is_some() || n.extras().trace.is_some()).then_some(0));
    let mut changed = false;
    let mut members: [Vec<Arc<Node>>; N] = std::array::from_fn(|_| Vec::with_capacity(count));
    for i in 0..count {
        let mut here = [n; N];
        for (c, copy) in here.iter_mut().zip(copies) {
            *c = copy.children()?.get(i)?;
        }
        if Some(i) != kept && here.iter().all(|c| !c.visible) {
            changed = true;
            continue;
        }
        let pruned = without_undrawn_members(here, painted || Some(i) == clip_at, may_copy);
        let left = pruned.as_ref().map_or(here, |p| p.each_ref());
        if Some(i) != kept && !painted && left.iter().all(|c| c.is_clip_without_art()) {
            changed = true;
            continue;
        }
        changed |= pruned.is_some();
        if let Some(pruned) = pruned {
            for (list, c) in members.iter_mut().zip(pruned) {
                list.push(Arc::new(c));
            }
        } else {
            for (list, copy) in members.iter_mut().zip(copies) {
                list.push(Arc::clone(copy.children()?.get(i)?));
            }
        }
    }
    if !changed || !may_copy() {
        return None;
    }
    let mut out = copies.map(Node::clone);
    for (n, list) in out.iter_mut().zip(members) {
        *n.children_mut()? = list;
    }
    Some(out)
}

/// The least room left for brush art, for tests of what [`SymbolBoxes::with_brush_art`] grows: the
/// [`brush_room::room`] of the widest brushed stroke the instance draws, at the corners those strokes
/// turn at once placed with `xf` and reshaped by what the objects `around` it do.
#[cfg(test)]
pub(crate) fn least_brush_reach(symbols: &SymbolBoxes, inst: &Node, name: &str, xf: Affine, around: Reshaping) -> f64 {
    symbols.instance_brush_width(inst, name).map_or(0.0, |w| {
        let placed = symbols.placed_brush_tip(inst, name, symbols.instance_brush_tip(inst, name), xf);
        brush_room::room(w, around.tip(placed))
    })
}

/// [`ArtBox::brush`] of `art`: the widest stroke ([`crate::StrokeLayer::brush_weight`]) of the
/// objects in it with a visible brushed stroke, their type paths' included, and of the brushed strokes its instances draw
/// ([`SymbolBoxes::instance_brush_width`]), and [`ArtBox::brush_tip`] of those strokes, reshaped by
/// the groups, layers and live objects around them ([`Reshaping`]). `None` and 1 when nothing in it
/// has one.
fn widest_brush(art: &Node, symbols: &SymbolBoxes) -> (Option<f64>, f64) {
    fn add(n: &Node, symbols: &SymbolBoxes, around: Reshaping, widest: &mut (Option<f64>, f64)) {
        let (brush, tip) = &mut *widest;
        let type_path = match &n.kind {
            NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_appearance(),
            _ => None,
        };
        for ap in std::iter::once(&*n.appearance).chain(type_path) {
            let strokes = || ap.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None });
            if strokes().any(|s| s.visible && s.brush.is_some()) {
                *brush = Some(strokes().fold(brush.unwrap_or(0.0), |w, s| w.max(s.brush_weight())));
                *tip = tip.max(around.tip(brush_room::tip(n)));
            }
        }
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
            && let Some(w) = symbols.instance_brush_width(n, symbol)
        {
            *brush = Some(brush.map_or(w, |b| b.max(w)));
            *tip = tip.max(around.tip(symbols.placed_brush_tip(n, symbol, symbols.instance_brush_tip(n, symbol), *xf)));
        }
        if let Some(members) = n.children() {
            let around = around.max(Reshaping::of(n));
            members.iter().for_each(|c| add(c, symbols, around, widest));
        }
    }
    let mut widest = (None, 1.0);
    add(art, symbols, Reshaping::Keeps, &mut widest);
    widest
}

/// [`ArtBox::letters_past`] of `art`: 0 when it is not finite.
fn letters_past(art: &Node, symbols: &SymbolBoxes) -> f64 {
    Some(art.letters_past_bounds(Some(symbols))).filter(|past| past.is_finite()).unwrap_or(0.0)
}

/// [`ArtBox::letters_leave`] of `art`: whether it holds type whose letters can paint outside its
/// frame or away from its path ([`crate::TextObject::letters_leave_frame`]), or an instance that
/// shows such art. Type and instances in perspective are left out, as in
/// [`Node::letters_past_bounds`].
fn leaves_frame(art: &Node, symbols: &SymbolBoxes) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    art.try_walk(&mut |n| {
        let leaves = match &n.kind {
            NodeKind::Text(t) => t.letters_leave_frame() && n.projection().is_none(),
            NodeKind::SymbolInstance { .. } => symbols.letters_leave(n),
            _ => false,
        };
        if leaves { Break(()) } else { Continue(()) }
    })
    .is_break()
}

/// Measures symbol art `art`, with the instances in it measured by `symbols`: its art box and the
/// reach and brushes of its paint from `shown`, what it draws ([`SymbolBoxes::drawn_art`]), and
/// its frame and the kinds of objects and effects in it from all of it. The frame measures the
/// instances in the art by their own frames.
fn art_box(art: &Arc<Node>, shown: &Arc<Node>, symbols: &SymbolBoxes) -> Option<ArtBox> {
    let finite = |r: &Rect| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite());
    let frame = symbols.measuring_frames(|| art.geometric(Some(symbols))).filter(finite)?;
    // One object whose box overflows does not take away what the others draw past their frames.
    let geometric = shown.geometric(Some(symbols)).map_or(frame, with_finite_sides);
    let visual = shown.visual(Some(symbols)).filter(finite).map_or(geometric, |v| v.union(geometric));
    let reach = crate::live::max_outset_turned(std::slice::from_ref(shown), Some(symbols), true);
    let char_reach = crate::live::max_char_reach(shown, symbols);
    let container_reach = reach_round_type(shown, 0.0, symbols).unwrap_or(0.0);
    let (brush, brush_tip) = widest_brush(shown, symbols);
    let mut effects = false;
    // Whether the art has a Repeater whose boundary's effects distort its copies, which moves the region
    // that the Repeater clips to, or shows a symbol whose art has a reshaped region.
    let mut distorted = false;
    let mut sliced = false;
    let mut estimated = false;
    let mut has_transformed_placements = false;
    let mut holds_repeats = false;
    let mut rebuilds_when_scaled = false;
    let mut uniform_minimum: f64 = 0.0;
    let mut legacy_corners = false;
    let mut scales_art_strokes = false;
    let mut guides_move = false;
    art.walk(&mut |n| {
        if has_rebuilt_geometry(n) {
            rebuilds_when_scaled = true;
            uniform_minimum = uniform_minimum.max(minimum_uniform_scale(n));
        }
        if let NodeKind::Repeat(repeat) = &n.kind {
            distorted |= repeat.distorted();
            holds_repeats = true;
            // A reflected copy can rebuild live source geometry in its new frame.
            has_transformed_placements |= match repeat.kind {
                RepeatKind::Grid { flip_rows, flip_cols, rows, cols, .. } => {
                    ((flip_rows && rows > 1) || (flip_cols && cols > 1)) && repeat.source.iter().any(|n| symbols.rebuilds_when_scaled(n))
                }
                _ => true,
            };
        }
        legacy_corners |= has_legacy_corners(n);
        // The object's own fills, strokes and effects, and those of the type path that type
        // outside perspective draws behind its characters.
        let type_path = match &n.kind {
            NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_appearance(),
            _ => None,
        };
        for ap in std::iter::once(&*n.appearance).chain(type_path) {
            let mut own = ap.effects.iter().chain(ap.items.iter().flat_map(|i| i.effects().iter()));
            effects |= own.any(|e| e.visible);
        }
        // Kept for every use of the symbol, so the Crop Marks of a type path count wherever this is
        // measured, also under a `MarkedFramesLeftOut`.
        effects |= n.extras().perspective.is_none() && matches!(&n.kind, NodeKind::Text(t) if t.has_marked_type_path());
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
            sliced |= symbols.doc.symbol_nine_slice(symbol).is_some();
            scales_art_strokes |= crate::symbol_overrides::scales_art_strokes(n);
            if let Some(nested) = symbols.art(symbol) {
                scales_art_strokes |= nested.scales_art_strokes;
                guides_move = guides_move || nested.guides_move || symbols.guides_move(n, symbol, nested);
                effects |= nested.effects;
                distorted |= nested.reshaped.is_some();
                sliced |= nested.sliced;
                estimated |= nested.estimated || symbols.shown_art(n, symbol, true).is_some_and(|shown| shown.estimated);
                let [a, b, c, d, ..] = xf.as_coeffs();
                let linear = [a, b, c, d];
                has_transformed_placements |= !keeps_axes(linear) || nested.needs_transformed_geometry(linear);
                holds_repeats |= nested.holds_repeats;
                rebuilds_when_scaled |= nested.rebuilds_when_scaled;
                uniform_minimum = uniform_minimum.max(nested.minimum_uniform_scale / positive_uniform_scale(linear).unwrap_or(1.0));
                legacy_corners |= nested.has_legacy_corners;
            }
        }
    });
    let mut reshaped = None;
    if effects || distorted {
        art.walk(&mut |n| {
            let b = match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } if symbols.art(symbol).is_some_and(|a| a.reshaped.is_some()) => n.reach(Some(symbols)),
                _ => n.clipping_path().and_then(|c| crate::hit::reshaped_clip_box(c)),
            };
            reshaped = craft_geom::union_opt(reshaped, b.filter(finite));
        });
    }
    Some(ArtBox {
        geometric,
        frame,
        has_transformed_placements,
        holds_repeats,
        turns_repeats: holds_repeats && symbols.turns_repeats(art, false),
        rebuilds_when_scaled,
        minimum_uniform_scale: uniform_minimum,
        has_legacy_corners: legacy_corners,
        visual,
        reach,
        char_reach,
        container_reach,
        letters_past: letters_past(shown, symbols),
        letters_leave: leaves_frame(shown, symbols),
        scales_art_strokes,
        guides_move,
        effects,
        brush,
        brush_tip,
        sliced,
        estimated,
        reshaped,
        unclipped: unclipped_reach(art, symbols).and_then(|(b, r)| Some((b.filter(finite)?, r))),
    })
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::{Appearance, NodeId, Symbol};

    /// A rectangle filled black, with a `stroke` pt black stroke (0: none).
    fn rect(d: &mut Document, r: Rect, stroke: f64) -> Node {
        let paint = if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), paint, stroke))
    }

    fn instance(d: &mut Document, symbol: &str, xf: Affine) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
    }

    /// Symbol `name` holding `art` in a group.
    fn symbol(d: &mut Document, name: &str, art: Vec<Node>) {
        let group = Node::group(d.alloc_id(), art.into_iter().map(Arc::new).collect());
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(group) });
    }

    /// Ten symbols of type show "Tiles" as an inline graphic: a group of 20 squares and, last, a Repeat.
    /// Turned, each of them draws the turned Repeat. The searches look at the group and the type of each
    /// of the ten, and once at the 22 objects of "Tiles".
    #[test]
    fn a_repeat_in_an_inline_graphic_of_many_symbols_is_searched_for_once() {
        use crate::text::{InlineArt, TextRun};
        let mut d = Document::new(300.0, 300.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0);
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square.clone())], 60.0, 60.0)));
        let mut art = vec![square; 20];
        art.push(repeat);
        symbol(&mut d, "Tiles", art);
        let names: Vec<String> = (0..10).map(|i| format!("Type {i}")).collect();
        for name in &names {
            let mut text = crate::TextObject::point(Point::ZERO, "", crate::CharStyle::default());
            text.runs = vec![TextRun::inline(InlineArt::new("Tiles"), crate::CharStyle::default())];
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            symbol(&mut d, name, vec![text]);
        }
        let symbols = d.symbol_boxes();
        let before = INLINE_REPEATS_SOUGHT.with(Cell::get);
        for name in &names {
            assert!(symbols.draws_inline_repeat(name, InlineUse { inline: false, turned: true }), "{name}");
        }
        assert!(symbols.draws_inline_repeat("Tiles", InlineUse { inline: true, turned: true }));
        assert_eq!(INLINE_REPEATS_SOUGHT.with(Cell::get) - before, 42);
        assert!(!symbols.draws_inline_repeat("Tiles", InlineUse { inline: false, turned: true }), "not in an inline graphic");
    }

    #[test]
    fn oblique_symbol_preview_excludes_empty_corners() {
        let mut d = Document::new(200.0, 200.0);
        let points = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let triangle = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        symbol(&mut d, "Triangle", vec![triangle]);
        let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
        let placed = instance(&mut d, "Triangle", turn);
        let exact = d.symbol_boxes().with_exact_geometry();
        let expected = placed.geometric_bounds_with(&exact).unwrap();
        let preview = placed.visual_bounds_with(&exact).unwrap();
        assert!((preview.height() - expected.height()).abs() < 1e-9, "{preview:?} vs {expected:?}");
        assert!(!exact.bounds_work_limit_hit());

        let quick = d.symbol_boxes().quick();
        assert!(placed.visual_bounds_with(&quick).unwrap().height() > preview.height());
        let limited = d.symbol_boxes().with_exact_geometry();
        limited.geometric_work.set(Some(0));
        let estimate = placed.visual_bounds_with(&limited).unwrap();
        assert!(estimate.height() > preview.height());
        assert!(limited.bounds_work_limit_hit());
    }

    #[test]
    fn exact_symbol_preview_includes_type_path_strokes() {
        for on_path in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0));
            let mut text = crate::TextObject::point(Point::ZERO, "Type", Default::default());
            text.kind = if on_path { crate::TextKind::OnPath { path, start: 0.0, end: None } } else { crate::TextKind::Area { frame: path } };
            text.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0)));
            let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            for perspective in [false, true] {
                let mut art = art.clone();
                if perspective {
                    art.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment::new("left", 0.0)));
                }
                d.symbols.clear();
                symbol(&mut d, "Type", vec![art.clone()]);
                let shift = Affine::translate((50.0, 60.0));
                let placed = instance(&mut d, "Type", shift);
                let symbols = d.symbol_boxes().with_exact_geometry();
                let expected = shift.transform_rect_bbox(art.visual_bounds().unwrap());
                let geometry = placed.geometric_bounds_with(&symbols).unwrap();
                assert_eq!(expected.width() > geometry.width(), !perspective);
                assert_eq!(placed.visual_bounds_with(&symbols), Some(expected), "on_path {on_path}, perspective {perspective}");
                assert!(!symbols.bounds_work_limit_hit());
            }
        }
    }

    #[test]
    fn exact_symbol_preview_measures_stroked_grid_copies() {
        let mut d = Document::new(200.0, 200.0);
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(40.0, 0.0)], false));
        let mut paint = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        paint.stroke_mut().unwrap().cap = crate::LineCap::Butt;
        let line = Arc::new(Node::path(d.alloc_id(), path, paint));
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![line], 10.0, 10.0)));
        symbol(&mut d, "Grid", vec![grid.clone()]);
        let inner = instance(&mut d, "Grid", Affine::IDENTITY);
        symbol(&mut d, "Nested", vec![inner]);
        let shift = Affine::translate((20.0, 40.0));
        let exact = d.symbol_boxes().with_exact_geometry();
        let drawn = grid.visual_bounds_with(&exact).unwrap();
        let geometry = grid.geometric_bounds_with(&exact).unwrap();
        assert_eq!(drawn.width(), geometry.width(), "butt caps end at the anchors");
        assert!(drawn.height() > geometry.height());
        for name in ["Grid", "Nested"] {
            let placed = instance(&mut d, name, shift);
            let exact = d.symbol_boxes().with_exact_geometry();
            assert_eq!(placed.visual_bounds_with(&exact), Some(shift.transform_rect_bbox(drawn)), "{name}");
            assert!(!exact.bounds_work_limit_hit());

            let limited = d.symbol_boxes().with_exact_geometry();
            limited.geometric_work.set(Some(0));
            assert!(placed.visual_bounds_with(&limited).is_some());
            assert!(limited.bounds_work_limit_hit(), "{name}");

            let unstroked = d.symbol_boxes().with_exact_geometry().without_art_strokes();
            assert_eq!(placed.visual_bounds_with(&unstroked), Some(shift.transform_rect_bbox(geometry)));
            assert!(!unstroked.bounds_work_limit_hit());
        }
    }

    #[test]
    fn exact_symbol_preview_measures_strokes_in_scaled_nested_art() {
        let mut d = Document::new(200.0, 200.0);
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(40.0, 0.0)], false));
        let mut paint = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        paint.stroke_mut().unwrap().cap = crate::LineCap::Butt;
        let line = Node::path(d.alloc_id(), path, paint);
        symbol(&mut d, "Line", vec![line]);
        let scaled = instance(&mut d, "Line", Affine::scale(2.0));
        symbol(&mut d, "Nested", vec![scaled.clone()]);
        let shift = Affine::translate((20.0, 40.0));
        let placed = instance(&mut d, "Nested", shift);
        let symbols = d.symbol_boxes().with_exact_geometry();
        let drawn = scaled.visual_bounds_with(&symbols).unwrap();
        assert_eq!(placed.visual_bounds_with(&symbols), Some(shift.transform_rect_bbox(drawn)));
        assert!(!symbols.bounds_work_limit_hit());
        assert!(placed.visual_bounds_with(&d.symbol_boxes().quick()).unwrap().width() > drawn.width());
    }

    #[test]
    fn symbol_placement_reserves_path_work_before_measuring_and_reuses_translations() {
        let mut d = Document::new(200.0, 200.0);
        let vertices: Vec<_> = (0..64).map(|i| Point::new(f64::from(i), f64::from(i % 7))).collect();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&vertices, false));
        let art = Node::path(d.alloc_id(), path, Appearance::default_art());
        symbol(&mut d, "Path", vec![art]);
        let xf = Affine::rotate(0.3);
        let placed = instance(&mut d, "Path", xf);
        let shift = Affine::translate((5.0, 10.0));
        let moved = instance(&mut d, "Path", shift * xf);

        let symbols = d.symbol_boxes().with_exact_geometry();
        symbols.geometric_work.set(Some(32));
        assert!(placed.geometric_bounds_with(&symbols).is_some());
        assert!(symbols.bounds_work_limit_hit(), "the path alone exceeds the allowance");
        assert!(symbols.bounds_work_used() >= MAX_SYMBOL_NODES, "a limit that was hit counts in full");
        assert_eq!(symbols.measured_placements.borrow().values().filter(|b| b.is_some()).count(), 0);

        let exact = d.symbol_boxes().with_exact_geometry();
        exact.geometric_work.set(Some(80));
        let bounds = placed.geometric_bounds_with(&exact).unwrap();
        let remaining = exact.geometric_work.get().unwrap();
        assert_eq!(moved.geometric_bounds_with(&exact), Some(shift.transform_rect_bbox(bounds)));
        assert_eq!(exact.geometric_work.get(), Some(remaining));
    }

    #[test]
    fn ordinary_symbol_bounds_keep_dense_placed_outlines_for_containment() {
        let mut d = Document::new(200.0, 200.0);
        let vertices: Vec<_> = (0..64).map(|i| Point::new(f64::from(i), -f64::from(i))).collect();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&vertices, false));
        let art = Node::path(d.alloc_id(), path, Appearance::default_art());
        symbol(&mut d, "Path", vec![art]);
        let placements = [0.78, 0.79].map(|angle| instance(&mut d, "Path", Affine::rotate(angle)));
        let symbols = d.symbol_boxes();
        symbols.geometric_work.set(Some(32));
        let board = Rect::new(-1.0, -2.0, 100.0, 2.0);

        for placed in placements {
            let bounds = placed.geometric_bounds_with(&symbols).unwrap();
            assert!(board.contains_rect(bounds), "{bounds:?} should fit on {board:?}");
        }
    }

    #[test]
    fn exact_symbol_bounds_charge_dense_mask_art_only_when_it_moves() {
        let mut d = Document::new(200.0, 200.0);
        let vertices: Vec<_> = (0..64).map(|i| Point::new(f64::from(i), f64::from(i % 7))).collect();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&vertices, false));
        let mask_art = Node::path(d.alloc_id(), path, Appearance::default_art());
        let mut art = rect(&mut d, Rect::new(0.0, 0.0, 30.0, 10.0), 2.0);
        let mut mask = crate::OpacityMask::new(mask_art, true);
        mask.linked = false;
        art.extras_mut().mask = Some(Box::new(mask.clone()));
        symbol(&mut d, "Unlinked", vec![art.clone()]);
        mask.linked = true;
        art.extras_mut().mask = Some(Box::new(mask));
        symbol(&mut d, "Linked", vec![art]);

        let placements = [Affine::rotate(0.3), Affine::rotate(0.7)];
        let unlinked = placements.map(|xf| instance(&mut d, "Unlinked", xf));
        let linked = instance(&mut d, "Linked", placements[0]);
        for visual in [false, true] {
            let measure = |node: &Node, symbols: &SymbolBoxes| {
                if visual { node.visual_bounds_with(symbols) } else { node.geometric_bounds_with(symbols) }
            };
            let full = d.symbol_boxes().with_exact_geometry();
            let limited = d.symbol_boxes().with_exact_geometry();
            limited.geometric_work.set(Some(32));
            for node in &unlinked {
                assert_eq!(measure(node, &limited), measure(node, &full));
                assert!(!limited.bounds_work_limit_hit(), "an unlinked opacity mask stays in place");
            }
            limited.geometric_work.set(Some(32));
            assert!(measure(&linked, &limited).is_some());
            assert!(limited.bounds_work_limit_hit(), "transforming the linked mask exceeds the allowance");
        }
    }

    #[test]
    fn geometric_measurement_is_independent_of_cache_capacity_and_order() {
        let mut d = Document::new(200.0, 200.0);
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)], true));
        let triangle = Node::path(d.alloc_id(), path, Appearance::default_art());
        symbol(&mut d, "Triangle", vec![triangle]);
        let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
        let large = Arc::new(instance(&mut d, "Triangle", turn));
        let mut group: Vec<_> =
            (0..MAX_MEASURED_PLACEMENTS).map(|i| Arc::new(instance(&mut d, "Triangle", turn * Affine::scale(0.01 + i as f64 / 100_000.0)))).collect();
        group.push(large.clone());
        for children in [group.clone(), group.into_iter().rev().collect()] {
            let symbols = d.symbol_boxes();
            let node = Node::group(NodeId(9000), children);
            let actual = node.geometric_bounds_with(&symbols).unwrap();
            let expected = 100.0 / 2.0_f64.sqrt();
            assert!((actual.height() - expected).abs() < 1e-9, "{actual:?}");
            assert!(!symbols.geometric_work_limit_hit());
            assert_eq!(symbols.measured_placements.borrow().len(), MAX_MEASURED_PLACEMENTS);
        }

        let symbols = d.symbol_boxes();
        symbols.geometric_work.set(Some(1));
        assert!(large.geometric_bounds_with(&symbols).is_some(), "callers can still use a conservative box");
        assert!(symbols.geometric_work_limit_hit(), "exact sizing can detect the fallback");
    }

    #[test]
    fn aligned_scaling_measures_rebuilt_symbol_corners_and_reuses_plain_art_bounds() {
        let mut d = Document::new(200.0, 200.0);
        let shape =
            crate::LiveShape::Polygon { radius: 50.0, sides: 3, xf: Affine::IDENTITY, radii: vec![12.0; 3], kinds: vec![], radii_relative: false };
        let outline = shape.to_path();
        let mut rounded = Node::path(d.alloc_id(), outline.clone(), Appearance::default_art());
        let NodeKind::Path { live, .. } = &mut rounded.kind else { panic!("expected a path") };
        *live = Some(Box::new(shape));
        let plain = Node::path(d.alloc_id(), outline, Appearance::default_art());
        let scale = Affine::scale_non_uniform(3.0, 1.0);
        let mut rebuilt = rounded.clone();
        rebuilt.transform(scale, false);
        let expected = rebuilt.geometric_bounds().unwrap();
        let plain_bounds = scale.transform_rect_bbox(rounded.geometric_bounds().unwrap());
        assert!((expected.height() - plain_bounds.height()).abs() > 1e-3, "{expected:?} versus {plain_bounds:?}");
        symbol(&mut d, "Rounded", vec![rounded]);
        symbol(&mut d, "Plain", vec![plain]);
        let rounded = instance(&mut d, "Rounded", scale);
        let plain = instance(&mut d, "Plain", scale);
        let other_scale = instance(&mut d, "Rounded", Affine::scale_non_uniform(2.0, 1.0));

        let symbols = d.symbol_boxes().with_exact_geometry();
        assert_eq!(rounded.geometric_bounds_with(&symbols), Some(expected));
        symbols.geometric_work.set(Some(0));
        assert_eq!(plain.geometric_bounds_with(&symbols), Some(plain_bounds));
        assert!(!symbols.geometric_work_limit_hit(), "a plain aligned path uses the cached art box");
        assert!(rounded.geometric_bounds_with(&symbols).is_some());
        assert!(!symbols.geometric_work_limit_hit(), "the same linear placement is cached");
        assert!(other_scale.geometric_bounds_with(&symbols).is_some(), "an exhausted readout still has bounds");
        assert!(symbols.geometric_work_limit_hit(), "a new placement is charged to the work limit");
    }

    #[test]
    fn transform_review_charges_repeat_copies_before_measuring_a_new_placement() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let repeat = crate::RepeatSpec {
            kind: crate::RepeatKind::Grid {
                h_spacing: 5.0,
                v_spacing: 5.0,
                rows: 2,
                cols: 3,
                grid_type: crate::TileType::Grid,
                flip_rows: false,
                flip_cols: false,
            },
            source: vec![tile],
        };
        let art = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
        symbol(&mut d, "Six copies", vec![art]);
        let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
        let placed = instance(&mut d, "Six copies", turn);

        let limited = d.symbol_boxes().with_exact_geometry();
        limited.geometric_work.set(Some(3));
        assert!(placed.geometric_bounds_with(&limited).is_some(), "readouts keep the cached conservative art box");
        assert!(limited.geometric_work_limit_hit(), "the group, repeat and tile do not account for six generated placements");

        let exact = d.symbol_boxes().with_exact_geometry();
        exact.geometric_work.set(Some(100));
        let b = exact.placed_geometric("Six copies", turn).unwrap();
        let remaining = exact.geometric_work.get().unwrap();
        assert!(remaining <= 91, "repeat copies use the work allowance");
        let move_by = Affine::translate((10.0, 20.0));
        assert_eq!(exact.placed_geometric("Six copies", move_by * turn), Some(move_by.transform_rect_bbox(b)));
        assert_eq!(exact.geometric_work.get(), Some(remaining), "a cached linear placement costs no new layout work");
    }

    #[test]
    fn rotated_repeat_estimate_contains_the_source_symbols_art() {
        let mut d = Document::new(200.0, 200.0);
        let wide = rect(&mut d, Rect::new(0.0, 0.0, 120.0, 40.0), 0.0);
        symbol(&mut d, "Wide tile", vec![wide]);
        let tile = Arc::new(instance(&mut d, "Wide tile", Affine::IDENTITY));
        let repeat = crate::RepeatSpec::grid(vec![tile], 10.0, 10.0);
        let frame = Affine::rotate(0.3);
        let exact = repeat.bounds_in_frame(&d.symbol_boxes().with_exact_geometry(), frame, false).unwrap();
        let limited = d.symbol_boxes().with_exact_geometry();
        limited.geometric_work.set(Some(0));
        let estimate = repeat.bounds_in_frame(&limited, frame, false).unwrap();
        assert!(limited.geometric_work_limit_hit());
        let padded = estimate.inflate(1e-9, 1e-9);
        assert_eq!(padded.union(exact), padded, "{estimate:?} must cover {exact:?}");
    }

    #[test]
    fn transform_review_repeater_boundary_work_is_shared_across_measurements() {
        use craft_geom::PathData;
        use craft_geom::kurbo::BezPath;

        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let simple = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 1..=256 {
            path.line_to((10.0 * f64::from(i) / 256.0, 0.0));
        }
        path.line_to((10.0, 10.0));
        path.line_to((0.0, 10.0));
        path.close_path();
        let dense = Arc::new(Node::path(d.alloc_id(), PathData::from_bezpath(&path), (*simple.appearance).clone()));
        let frame = Affine::rotate(0.3);
        for clipped in [false, true] {
            let repeat = |boundary: &Arc<Node>| {
                let mut repeat = crate::RepeatSpec::repeater(vec![tile.clone()], boundary.clone());
                let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
                grid.clipped = clipped;
                repeat
            };
            let (simple, dense) = (repeat(&simple), repeat(&dense));
            let copies = simple.transforms(Some(&d));
            assert!(!copies.is_empty());
            assert_eq!(dense.transforms(Some(&d)), copies);
            let exact = d.symbol_boxes().with_exact_geometry();
            let measure_cost = |repeat: &crate::RepeatSpec| {
                let initial = exact.geometric_work.get().unwrap();
                let bounds = repeat.bounds_in_frame(&exact, frame, false).unwrap();
                (bounds, initial - exact.geometric_work.get().unwrap())
            };
            let (plain_bounds, plain_cost) = measure_cost(&simple);
            let (dense_bounds, dense_cost) = measure_cost(&dense);
            assert!((plain_bounds.width() - dense_bounds.width()).abs() < 1e-9);
            assert!(dense_cost > plain_cost, "subdivision costs work even though the cell count is unchanged");

            let limited = d.symbol_boxes().with_exact_geometry();
            limited.geometric_work.set(Some(dense_cost + plain_cost));
            assert_eq!(dense.bounds_in_frame(&limited, frame, false), Some(dense_bounds));
            assert!(!limited.geometric_work_limit_hit());
            assert!(dense.bounds_in_frame(&limited, frame, false).is_some(), "readouts can estimate unfinished bounds");
            assert!(limited.geometric_work_limit_hit(), "the second boundary exhausts the same allowance");

            let mut empty = simple;
            // A filled ring keeps zero unclipped cells: the sole center lies in the hole.
            let mut ring = BezPath::new();
            for inset in [0.0, 2.0] {
                ring.move_to((inset, inset));
                ring.line_to((10.0 - inset, inset));
                ring.line_to((10.0 - inset, 10.0 - inset));
                ring.line_to((inset, 10.0 - inset));
                ring.close_path();
            }
            let mut ring = Node::path(crate::NodeId(0), PathData::from_bezpath(&ring), crate::Appearance::default_art());
            let NodeKind::Path { rule, .. } = &mut ring.kind else { panic!("expected a path") };
            *rule = craft_geom::FillRule::EvenOdd;
            empty.source[1] = Arc::new(ring);
            let RepeatKind::Repeater(grid) = &mut empty.kind else { panic!("expected a Repeater") };
            grid.clipped = false;
            assert!(empty.bounds_in_frame(&exact, frame, false).is_none());
            assert!(!exact.geometric_work_limit_hit());
        }
    }

    #[test]
    fn repeat_placements_cache_distinct_measuring_frames() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![tile], 5.0, 10.0)));
        symbol(&mut d, "Grid", vec![repeat]);
        let xf = Affine::rotate(std::f64::consts::FRAC_PI_6);
        let node = instance(&mut d, "Grid", xf);
        let shifted = instance(&mut d, "Grid", Affine::translate((5.0, 10.0)) * xf);
        let symbols = d.symbol_boxes().with_exact_geometry();
        let first = xf.inverse();
        let second = Affine::rotate(0.1) * first;
        let a = node.bounds_in_frame(&symbols, first, false).unwrap();
        let b = node.bounds_in_frame(&symbols, second, false).unwrap();
        assert!((a.width() - b.width()).abs() > 1e-6);
        symbols.geometric_work.set(Some(0));
        let moved = shifted.bounds_in_frame(&symbols, first, false).unwrap();
        assert_eq!(moved, a + (first * Point::new(5.0, 10.0)).to_vec2());
        assert_eq!(node.bounds_in_frame(&symbols, second, false), Some(b));
        assert!(!symbols.geometric_work_limit_hit());
        assert!(node.bounds_in_frame(&symbols, Affine::rotate(0.2) * first, false).is_some());
        assert!(symbols.geometric_work_limit_hit());
    }

    #[test]
    fn exact_nine_slice_preview_charges_expansion_before_placing() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 1.0));
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![tile], 5.0, 5.0)));
        symbol(&mut d, "Sliced grid", vec![repeat]);
        d.set_symbol_nine_slice("Sliced grid", Some(crate::SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(2.0, 3.0);
        let moved = instance(&mut d, "Sliced grid", Affine::translate((5.0, 10.0)) * xf);
        let other_scale = instance(&mut d, "Sliced grid", Affine::scale_non_uniform(3.0, 2.0));
        let placed = instance(&mut d, "Sliced grid", xf);
        let symbols = d.symbol_boxes().with_exact_geometry();
        let art = symbols.symbol_art("Sliced grid").unwrap();
        let authored = geometric_measurement_cost(art, false);
        let expanded = symbols.slice_map("Sliced grid", xf).unwrap().most_placed(art, &d);
        assert!(expanded > authored, "{expanded} expanded nodes, {authored} authored work");
        symbols.geometric_work.set(Some(authored));
        assert!(placed.visual_bounds_with(&symbols).is_some(), "an exhausted readout still has bounds");
        assert!(symbols.geometric_work_limit_hit(), "authored work alone cannot cover slice expansion");

        let exact = d.symbol_boxes().with_exact_geometry();
        exact.geometric_work.set(Some(10_000));
        let bounds = placed.visual_bounds_with(&exact).unwrap();
        let remaining = exact.geometric_work.get().unwrap();
        assert!(10_000 - remaining >= expanded);
        assert_eq!(moved.visual_bounds_with(&exact), Some(Affine::translate((5.0, 10.0)).transform_rect_bbox(bounds)));
        assert_eq!(exact.geometric_work.get(), Some(remaining));
        exact.geometric_work.set(Some(authored));
        assert!(other_scale.visual_bounds_with(&exact).is_some());
        assert!(exact.geometric_work_limit_hit(), "a distinct placement shares the work limit");
    }

    #[test]
    fn translated_symbols_measure_flipped_grid_copies_of_live_sources() {
        for flip_columns in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
            let inner = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![tile], 5.0, 5.0)));
            let outer = crate::RepeatSpec {
                kind: crate::RepeatKind::Grid {
                    h_spacing: 5.0,
                    v_spacing: 5.0,
                    rows: if flip_columns { 1 } else { 2 },
                    cols: if flip_columns { 2 } else { 1 },
                    grid_type: crate::TileType::Grid,
                    flip_rows: !flip_columns,
                    flip_cols: flip_columns,
                },
                source: vec![Arc::new(inner)],
            };
            let art = Node::new(d.alloc_id(), NodeKind::Repeat(outer));
            let xf = Affine::translate((50.0, 25.0));
            let mut direct = art.clone();
            direct.transform(xf, false);
            symbol(&mut d, "Flipped grid", vec![art]);
            let nested = instance(&mut d, "Flipped grid", Affine::IDENTITY);
            symbol(&mut d, "Nested grid", vec![nested]);
            let placements = ["Flipped grid", "Nested grid"].map(|name| instance(&mut d, name, xf));
            let symbols = d.symbol_boxes().with_exact_geometry();
            let expected = direct.bounds_in_frame(&symbols, Affine::IDENTITY, false).unwrap();
            let quick = direct.geometric_bounds().unwrap();
            assert!(expected.width() > quick.width() || expected.height() > quick.height());
            for placed in &placements {
                for measured in [placed.geometric_bounds_with(&symbols), placed.visual_bounds_with(&symbols)] {
                    let measured = measured.unwrap();
                    let same = measured.origin().distance(expected.origin()) < 1e-9
                        && (measured.width() - expected.width()).abs() < 1e-9
                        && (measured.height() - expected.height()).abs() < 1e-9;
                    assert!(same, "{measured:?}, expected {expected:?}");
                }
                assert!(!symbols.geometric_work_limit_hit());
            }
            let limited = d.symbol_boxes().with_exact_geometry();
            limited.geometric_work.set(Some(0));
            assert!(placements[0].geometric_bounds_with(&limited).is_some());
            assert!(limited.geometric_work_limit_hit());
        }
    }

    #[test]
    fn layout_preserving_grid_placements_reuse_art_bounds_without_placement_work() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let repeat = crate::RepeatSpec {
            kind: crate::RepeatKind::Grid {
                h_spacing: 5.0,
                v_spacing: 0.0,
                rows: 1,
                cols: 3,
                grid_type: crate::TileType::Grid,
                flip_rows: false,
                flip_cols: false,
            },
            source: vec![tile],
        };
        let mut flipped = repeat.clone();
        let crate::RepeatKind::Grid { flip_cols, .. } = &mut flipped.kind else { panic!("expected a grid") };
        *flip_cols = true;
        let art = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
        let reflected = Node::new(d.alloc_id(), NodeKind::Repeat(flipped));
        symbol(&mut d, "Grid", vec![art]);
        symbol(&mut d, "Flipped plain grid", vec![reflected]);
        let xf = Affine::translate((50.0, 25.0));
        let reflected = instance(&mut d, "Flipped plain grid", xf);
        let scaled = instance(&mut d, "Grid", Affine::scale(2.0));
        symbol(&mut d, "Scaled grid", vec![scaled]);
        let placements = [1.0, 0.5, 2.0, 3.0].map(|k| {
            let placement = xf * Affine::scale(k);
            (instance(&mut d, "Grid", placement), instance(&mut d, "Scaled grid", placement), placement)
        });

        let symbols = d.symbol_boxes().with_exact_geometry();
        let expected = symbols.art_bounds("Grid").unwrap();
        symbols.geometric_work.set(Some(0));
        let reflected_box = symbols.art_bounds("Flipped plain grid").unwrap();
        assert_eq!(reflected.geometric_bounds_with(&symbols), Some(xf.transform_rect_bbox(reflected_box)));
        assert!(!symbols.geometric_work_limit_hit(), "flipping plain tiles preserves the art box");
        for (grid, nested, placement) in placements {
            assert_eq!(grid.geometric_bounds_with(&symbols), Some(placement.transform_rect_bbox(expected)));
            assert!(!symbols.geometric_work_limit_hit(), "grid at {placement:?}");
            assert_eq!(nested.geometric_bounds_with(&symbols), Some((placement * Affine::scale(2.0)).transform_rect_bbox(expected)));
            assert!(!symbols.geometric_work_limit_hit(), "nested grid at {placement:?}");
        }

        // An outer move must still measure a nested grid already stretched along one axis.
        let stretch = Affine::scale_non_uniform(2.0, 1.0);
        let stretched = instance(&mut d, "Grid", stretch);
        symbol(&mut d, "Stretched grid", vec![stretched]);
        let wrapped = instance(&mut d, "Stretched grid", xf);
        let symbols = d.symbol_boxes().with_exact_geometry();
        let expected = 60.0 + 10.0 * 2.0_f64.sqrt();
        let measured = wrapped.geometric_bounds_with(&symbols).unwrap();
        assert!((measured.width() - expected).abs() < 1e-9, "{measured:?}, expected width {expected}");
    }

    #[test]
    fn uniform_grid_placement_remeasures_when_tile_pitch_is_clamped() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0));
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![tile], -0.998, 0.0)));
        symbol(&mut d, "Grid", vec![grid]);
        let scaled = instance(&mut d, "Grid", Affine::scale(2.0));
        symbol(&mut d, "Scaled grid", vec![scaled]);
        let placed = instance(&mut d, "Scaled grid", Affine::scale(0.125));
        let symbols = d.symbol_boxes().with_exact_geometry();
        let after = placed.geometric_bounds_with(&symbols).unwrap();
        let stale_width = symbols.art_bounds("Scaled grid").unwrap().width() * 0.125;
        assert!(after.width() > stale_width, "{after:?} versus cached width {stale_width}");
        assert!(!symbols.geometric_work_limit_hit());

        let limited = d.symbol_boxes().with_exact_geometry();
        limited.geometric_work.set(Some(0));
        assert!(placed.geometric_bounds_with(&limited).is_some());
        assert!(limited.geometric_work_limit_hit());
    }

    #[test]
    fn rebuilt_symbol_bounds_measure_overlap_in_a_group_clip_mask() {
        let mut d = Document::new(200.0, 200.0);
        let left = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 30.0, 20.0), 0.0));
        let right = Arc::new(rect(&mut d, Rect::new(20.0, 0.0, 50.0, 20.0), 0.0));
        let mut mask = Node::group(d.alloc_id(), vec![left, right]);
        mask.extras_mut().clip_intersect = true;
        let content = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 50.0, 20.0), 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), content], clip: true });
        let shape = crate::LiveShape::Polygon {
            radius: 3.0,
            sides: 3,
            xf: Affine::translate((25.0, 10.0)),
            radii: vec![1.0; 3],
            kinds: vec![],
            radii_relative: false,
        };
        let mut rounded = Node::path(d.alloc_id(), shape.to_path(), Appearance::default_art());
        let NodeKind::Path { live, .. } = &mut rounded.kind else { panic!("expected a path") };
        *live = Some(Box::new(shape));
        symbol(&mut d, "Clipped", vec![clip, rounded]);
        let scale = Affine::scale_non_uniform(2.0, 1.0);
        let placed = instance(&mut d, "Clipped", scale);
        let expected = scale.transform_rect_bbox(Rect::new(20.0, 0.0, 30.0, 20.0));
        assert_eq!(placed.geometric_bounds_with(&d.symbol_boxes().with_exact_geometry()), Some(expected));
    }

    /// A clip group and a clipping layer are measured by the members of the clipping path that clip:
    /// a symbol instance, a guide and a hidden member beside the square widen no box, on the page or
    /// in a turned frame, in a group, a layer or a nested clip group.
    #[test]
    fn a_clip_box_leaves_out_what_adds_nothing_to_the_region() {
        let mut d = Document::new(400.0, 400.0);
        let dot = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0);
        symbol(&mut d, "Dot", vec![dot]);
        let square = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
        let far = Affine::translate((300.0, 0.0));
        let placed = instance(&mut d, "Dot", far);
        let mut guide = rect(&mut d, Rect::new(300.0, 0.0, 320.0, 20.0), 0.0);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let mut hidden = rect(&mut d, Rect::new(300.0, 0.0, 320.0, 20.0), 0.0);
        hidden.visible = false;
        let source = Arc::new(instance(&mut d, "Dot", far));
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![source], 5.0, 5.0)));
        let art = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 400.0, 100.0), 0.0));
        let turn = Affine::rotate(0.5);
        for (what, other) in [("an instance", placed), ("a guide", guide), ("a hidden path", hidden), ("a repeat of instances", repeat)] {
            let members = vec![square.clone(), Arc::new(other)];
            let group = Node::group(d.alloc_id(), members.clone());
            let nested = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(group.clone()), art.clone()], clip: true });
            let mut layer = Node::layer(d.alloc_id(), "Mask", crate::LayerColor::Preset(2));
            *layer.children_mut().unwrap() = members;
            for (mask_kind, mask) in [("group", group), ("clip group", nested), ("layer", layer)] {
                let mask = Arc::new(mask);
                let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask.clone(), art.clone()], clip: true });
                let mut clip_layer = Node::layer(d.alloc_id(), "Clipped", crate::LayerColor::Preset(2));
                *clip_layer.children_mut().unwrap() = vec![mask, art.clone()];
                clip_layer.set_clips(true);
                let symbols = d.symbol_boxes();
                for n in [&clip, &clip_layer] {
                    let what = format!("{what} in a {mask_kind}, clipping layer: {}", n.is_layer());
                    let page = Some(Rect::new(0.0, 0.0, 100.0, 100.0));
                    assert_eq!(n.geometric_bounds_with(&symbols), page, "{what}");
                    assert_eq!(n.visual_bounds_with(&symbols), page, "{what}");
                    for visual in [false, true] {
                        assert_eq!(n.bounds_in_frame(&symbols, turn, visual), square.bounds_in_frame(&symbols, turn, false), "{what}, turned");
                    }
                }
            }
        }
    }

    /// A clipping path of symbol instances alone hides the art, and so does an overlap that one of
    /// them is a member of, so the clip group has no box.
    #[test]
    fn a_clipping_path_of_instances_alone_leaves_no_box() {
        let mut d = Document::new(400.0, 400.0);
        let dot = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0);
        symbol(&mut d, "Dot", vec![dot]);
        let art = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 400.0, 100.0), 0.0));
        let lone = instance(&mut d, "Dot", Affine::IDENTITY);
        let member = Arc::new(instance(&mut d, "Dot", Affine::IDENTITY));
        let grouped = Node::group(d.alloc_id(), vec![member.clone()]);
        let square = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
        let mut overlap = Node::group(d.alloc_id(), vec![square, member]);
        overlap.extras_mut().clip_intersect = true;
        for (what, mask) in [("an instance", lone), ("a group of one", grouped), ("an overlap with one", overlap)] {
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), art.clone()], clip: true });
            let symbols = d.symbol_boxes();
            assert_eq!(clip.geometric_bounds_with(&symbols), None, "{what}");
            assert_eq!(clip.visual_bounds_with(&symbols), None, "{what}");
            assert_eq!(clip.bounds_in_frame(&symbols, Affine::rotate(0.5), true), None, "{what}");
        }

        // A Repeater of instances clips to its boundary when it is clipped, and to nothing when not.
        for clipped in [true, false] {
            let source = Arc::new(instance(&mut d, "Dot", Affine::IDENTITY));
            let boundary = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
            let mut spec = crate::RepeatSpec::repeater(vec![source], boundary);
            let crate::RepeatKind::Repeater(g) = &mut spec.kind else { panic!("a Repeater") };
            g.clipped = clipped;
            let mask = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(spec)));
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask, art.clone()], clip: true });
            assert_eq!(clip.geometric_bounds_with(&d.symbol_boxes()).is_some(), clipped, "clipped: {clipped}");
        }

        // Intertwine areas supply clipping paths around the raised copies of visible members.
        for has_area in [true, false] {
            let mut raised = instance(&mut d, "Dot", Affine::IDENTITY);
            if has_area {
                raised.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(10.0, 0.0, 20.0, 20.0))));
            }
            let other = instance(&mut d, "Dot", Affine::translate((10.0, 0.0)));
            let mask = Arc::new(Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(raised), Arc::new(other)] }));
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask, art.clone()], clip: true });
            assert_eq!(clip.geometric_bounds_with(&d.symbol_boxes()).is_some(), has_area, "overlap area: {has_area}");
        }
    }

    /// A live object clips by its visible contents, so a clipping path whose contents are all hidden
    /// leaves no box and no shapes, type that an envelope outlines included.
    #[test]
    fn a_live_clipping_path_of_hidden_contents_alone_leaves_no_box() {
        let mut d = Document::new(400.0, 400.0);
        let art = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 400.0, 100.0), 0.0));
        let outlined = |n: &Node| Some(Node::path(n.id, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default()));
        let envelope = |content: Vec<Arc<Node>>| NodeKind::Envelope {
            content,
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        type Make<'a> = &'a dyn Fn(Vec<Arc<Node>>) -> NodeKind;
        let kinds: [(&str, Make); 4] = [
            ("envelope", &envelope),
            ("blend", &|children| NodeKind::Blend { children, spec: Default::default() }),
            ("repeat", &|source| NodeKind::Repeat(crate::RepeatSpec::grid(source, 5.0, 5.0))),
            ("intertwine", &|children| NodeKind::Intertwine { children }),
        ];
        let text = crate::TextObject::point(Point::new(10.0, 50.0), "Hi", Default::default());
        for (what, kind) in kinds {
            for content in [rect(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0), 0.0), Node::new(d.alloc_id(), NodeKind::Text(Box::new(text.clone())))] {
                for visible in [true, false] {
                    let mut content = content.clone();
                    content.visible = visible;
                    let mask = Node::new(d.alloc_id(), kind(vec![Arc::new(content)]));
                    assert_eq!(!mask.clip_shapes(Some(&outlined)).is_empty(), visible, "{what} shapes, visible: {visible}");
                    let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), art.clone()], clip: true });
                    assert_eq!(clip.geometric_bounds_with(&d.symbol_boxes()).is_some(), visible, "{what} box, visible: {visible}");
                }
            }
        }
    }

    /// The contents of an envelope that hold type in a clip group map from the box of the shapes
    /// that clip, without a symbol instance in the clipping path.
    #[test]
    fn envelope_contents_leave_an_instance_in_a_clipping_path_out_of_their_box() {
        let mut d = Document::new(400.0, 400.0);
        let square = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
        let far = Arc::new(instance(&mut d, "Dot", Affine::translate((300.0, 0.0))));
        let mask = Arc::new(Node::group(d.alloc_id(), vec![square.clone(), far]));
        let text = crate::TextObject::point(Point::new(10.0, 50.0), "Hi", Default::default());
        let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))));
        let clip = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask, text.clone()], clip: true }));
        assert_eq!(crate::live::envelope_content_bounds(&[clip]), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));

        // A nested clip group that clips by its members' overlap counts by that overlap.
        let right = Arc::new(rect(&mut d, Rect::new(50.0, 0.0, 150.0, 100.0), 0.0));
        let mut overlap = Node::group(d.alloc_id(), vec![square.clone(), right]);
        overlap.extras_mut().clip_intersect = true;
        let nested = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(overlap), square], clip: true }));
        let clip = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![nested, text], clip: true }));
        assert_eq!(crate::live::envelope_content_bounds(&[clip]), Some(Rect::new(50.0, 0.0, 100.0, 100.0)));
    }

    /// An effect on the type path of area type in a symbol's art counts as the art's effect, and
    /// not once the type is in perspective, where the type path doesn't draw.
    #[test]
    fn a_type_path_effect_counts_as_an_effect_of_the_symbols_art() {
        for perspective in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", Default::default());
            t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            ap.effects.push(crate::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
            t.type_path_paint = Some(Box::new(ap));
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            if perspective {
                n.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment::new("left", 0.0)));
            }
            assert!(n.appearance.effects.is_empty());
            symbol(&mut d, "Framed", vec![n]);
            assert_eq!(d.symbol_boxes().has_effects("Framed"), !perspective, "perspective: {perspective}");
        }
    }

    /// The Crop Marks of an unpainted type frame in a symbol's art count as the art's effect wherever the
    /// symbol is first measured, also where such frames are left out. Hidden ones do not.
    #[test]
    fn the_crop_marks_of_a_type_frame_count_wherever_the_symbol_is_measured() {
        for visible in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", Default::default());
            t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
            look.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: Default::default(), visible });
            t.type_path_paint = Some(Box::new(look));
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            symbol(&mut d, "Framed", vec![text]);
            assert_eq!(d.symbol_boxes().has_effects("Framed"), visible, "visible: {visible}");
            let boxes = d.symbol_boxes();
            {
                let _frames = crate::marks::MarkedFramesLeftOut::enter();
                assert_eq!(boxes.has_effects("Framed"), visible, "visible: {visible}, measured where frames are left out");
            }
            assert_eq!(boxes.has_effects("Framed"), visible, "visible: {visible}, measured before");
        }
    }

    #[test]
    fn an_instance_measures_as_its_art_placed_by_its_transform() {
        let mut d = Document::new(200.0, 200.0);
        let bar = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 10.0), 2.0);
        symbol(&mut d, "Bar", vec![bar]);
        let moved = instance(&mut d, "Bar", Affine::translate((20.0, 30.0)));
        let scaled = instance(&mut d, "Bar", Affine::scale(3.0));
        let s = d.symbol_boxes();
        assert_eq!(moved.geometric_bounds_with(&s), Some(Rect::new(20.0, 30.0, 40.0, 40.0)));
        // Without the document: the 20 × 20 square around the origin, moved.
        assert_eq!(moved.geometric_bounds(), Some(Rect::new(10.0, 20.0, 30.0, 40.0)));
        // The 2 pt stroke paints 1 pt around the bar.
        assert_eq!(moved.visual_bounds_with(&s), Some(Rect::new(19.0, 29.0, 41.0, 41.0)));
        assert_eq!(moved.reach_bounds_with(&s), moved.visual_bounds_with(&s));
        // Scaled 3 times: the geometry scales, the stroke keeps its weight.
        assert_eq!(scaled.geometric_bounds_with(&s), Some(Rect::new(0.0, 0.0, 60.0, 30.0)));
        assert_eq!(scaled.visual_bounds_with(&s), Some(Rect::new(-1.0, -1.0, 61.0, 31.0)));
        // A click's box: the geometric box grown by the farthest the stroke can reach (a mitered
        // corner up to its miter limit).
        let reach = d.symbols[0].art.children().unwrap()[0].appearance.outset();
        assert_eq!(scaled.reach_bounds_with(&s), Some(Rect::new(0.0, 0.0, 60.0, 30.0).inflate(reach, reach)));
    }

    #[test]
    fn quick_boxes_hold_art_that_9_slice_guides_move_past_the_instance() {
        // A 100 × 100 frame with guides a quarter in, holding an instance of a bar from x 10 to 70.
        // Scaled 2 times across, the bar crosses the left guide and is placed by the middle
        // column's map, x → 3x − 50: it draws from x −20 to 160, past the frame's left edge at 0.
        let mut d = Document::new(200.0, 200.0);
        let bar = rect(&mut d, Rect::new(10.0, 40.0, 70.0, 60.0), 0.0);
        symbol(&mut d, "Bar", vec![bar]);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        let inner = instance(&mut d, "Bar", Affine::IDENTITY);
        symbol(&mut d, "Panel", vec![frame, inner]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let panel = instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        let exact = panel.visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert_eq!(exact, Rect::new(-20.0, 0.0, 200.0, 100.0));
        let quick = panel.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
        assert_eq!(quick.union(exact), quick, "{quick:?} holds {exact:?}");
    }

    #[test]
    fn quick_boxes_hold_art_that_nested_9_slice_guides_move_past_the_instance() {
        // The panel of the test above, in a symbol without guides: once at its natural size and
        // once scaled 2 times across. Where the bar draws depends on the transform the holder's
        // instance adds to the panel's.
        let mut d = Document::new(200.0, 200.0);
        let bar = rect(&mut d, Rect::new(10.0, 40.0, 70.0, 60.0), 4.0);
        symbol(&mut d, "Bar", vec![bar]);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        let inner = instance(&mut d, "Bar", Affine::IDENTITY);
        symbol(&mut d, "Panel", vec![frame, inner]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let natural = instance(&mut d, "Panel", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![natural]);
        let wide = instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        symbol(&mut d, "Wide holder", vec![wide]);
        // The holder scaled 2 times across scales the panel 2 times across: the bar's outline
        // runs from x −20 to 160 before adding the stroke.
        let holder = instance(&mut d, "Holder", Affine::scale_non_uniform(2.0, 1.0));
        let quick = holder.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
        let drawn = Rect::new(-20.0, 40.0, 160.0, 60.0);
        assert_eq!(quick.union(drawn), quick, "{quick:?} holds {drawn:?}");
        let wide_holder = instance(&mut d, "Wide holder", Affine::scale(2.0));
        for n in [&holder, &wide_holder] {
            let exact = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
            assert!(exact.x0 < 0.0, "{exact:?} reaches past the frame's left edge");
            let quick = n.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
            assert_eq!(quick.union(exact), quick, "{quick:?} holds {exact:?}");
            let reach = n.reach_bounds_with(&d.symbol_boxes()).unwrap();
            assert_eq!(reach.union(exact), reach, "{reach:?} holds {exact:?}");
        }
        let mut scaled_strokes = holder;
        scaled_strokes.scale_art_strokes(2.0);
        let exact = scaled_strokes.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let quick = scaled_strokes.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
        assert_eq!(quick.union(exact), quick, "{quick:?} holds {exact:?} with scaled strokes");
    }

    /// Type at the origin with `weight` pt character strokes.
    fn stroked_type(d: &mut Document, weight: f64) -> Node {
        let style = crate::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: weight, ..Default::default() };
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "Hi", style))))
    }

    /// The quick and click boxes of `n` hold the box of its art as drawn.
    fn holds_drawn_art(d: &Document, n: &Node, what: &str) {
        let exact = n.visual_bounds_with(&d.symbol_boxes()).unwrap().inflate(-1e-9, -1e-9);
        for b in [n.visual_bounds_with(&d.symbol_boxes().quick()), n.reach_bounds_with(&d.symbol_boxes())] {
            let b = b.unwrap();
            assert_eq!(b.union(exact), b, "{what}: {b:?} holds {exact:?}");
        }
    }

    #[test]
    fn quick_boxes_hold_character_strokes_that_an_instance_stretches() {
        let mut d = Document::new(200.0, 200.0);
        let text = stroked_type(&mut d, 10.0);
        symbol(&mut d, "Type", vec![text]);
        let wide = Affine::scale_non_uniform(6.0, 1.0);
        for (what, xf) in [("wide", wide), ("turned", Affine::rotate(0.5) * wide), ("even", Affine::scale(4.0))] {
            let placed = instance(&mut d, "Type", xf);
            holds_drawn_art(&d, &placed, what);
            let mut scaled_strokes = placed.clone();
            scaled_strokes.scale_art_strokes(6.0_f64.sqrt());
            holds_drawn_art(&d, &scaled_strokes, &format!("{what} with scaled strokes"));
        }
        // A wide instance nested in art, and the art of that symbol scaled again.
        let inner = instance(&mut d, "Type", wide);
        symbol(&mut d, "Nested", vec![inner]);
        let outer = instance(&mut d, "Nested", Affine::scale(2.0));
        holds_drawn_art(&d, &outer, "nested");
        let drawn = transformed(&stroked_type(&mut d, 10.0), Affine::scale_non_uniform(12.0, 2.0)).visual_bounds().unwrap();
        let quick = outer.visual_bounds_with(&d.symbol_boxes().quick()).unwrap().inflate(1e-9, 1e-9);
        assert_eq!(quick.union(drawn), quick, "{quick:?} holds the type as drawn, {drawn:?}");
    }

    #[test]
    fn quick_boxes_hold_character_strokes_that_9_slice_guides_stretch() {
        // The type lies between the guides of a frame scaled 3 times across, which stretch the
        // middle column 5 times.
        let mut d = Document::new(400.0, 200.0);
        let frame = rect(&mut d, Rect::new(-10.0, -50.0, 30.0, 30.0), 0.0);
        let text = stroked_type(&mut d, 80.0);
        symbol(&mut d, "Panel", vec![frame, text]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let mut panel = instance(&mut d, "Panel", Affine::scale_non_uniform(3.0, 1.0));
        holds_drawn_art(&d, &panel, "panel");
        panel.scale_art_strokes(2.0);
        holds_drawn_art(&d, &panel, "panel with scaled strokes");
    }

    #[test]
    fn quick_boxes_hold_character_strokes_that_repeater_cells_enlarge() {
        // The cells are several times as large as the type they fit.
        let mut d = Document::new(400.0, 400.0);
        let text = stroked_type(&mut d, 10.0);
        let boundary = rect(&mut d, Rect::new(0.0, 0.0, 150.0, 150.0), 0.0);
        let mut repeat = crate::RepeatSpec::repeater(vec![Arc::new(text)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        (grid.extent_w, grid.extent_h, grid.clipped) = (100.0, 100.0, false);
        let art = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
        symbol(&mut d, "Cells", vec![art]);
        let placed = instance(&mut d, "Cells", Affine::scale(2.0));
        let drawn = placed.visual_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap().inflate(-1e-9, -1e-9);
        let quick = placed.visual_bounds_with(&d.symbol_boxes().quick()).unwrap();
        assert_eq!(quick.union(drawn), quick, "{quick:?} holds {drawn:?}");
    }

    #[test]
    fn a_turned_grid_with_scaled_strokes_is_measured_as_laid_out_on_the_page() {
        let mut d = Document::new(400.0, 400.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 2.0));
        let art = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![tile], 5.0, 5.0)));
        symbol(&mut d, "Grid", vec![art.clone()]);
        let turn = Affine::rotate(std::f64::consts::FRAC_PI_6);
        let xf = Affine::translate((30.0, 20.0)) * turn * Affine::scale(2.0);
        let mut placed = instance(&mut d, "Grid", xf);
        placed.scale_art_strokes(3.0);
        // The copies as drawn, laid out along the page's axes: each turned tile is square to the
        // box, and its 6 pt stroke paints 3 pt around it.
        let mut drawn = art;
        drawn.transform(xf, false);
        let NodeKind::Repeat(repeat) = &drawn.kind else { panic!("expected a Repeat") };
        let mut expected = None;
        for copy in repeat.expand(Some(&d)) {
            copy.walk(&mut |n| {
                let tile = n.path_data().and_then(|p| p.transformed(turn.inverse()).bounds());
                expected = craft_geom::union_opt(expected, tile.map(|b| b.inflate(3.0, 3.0)));
            });
        }
        let expected = expected.unwrap();
        let near = |a: Rect| a.origin().distance(expected.origin()) < 1e-6 && (a.size() - expected.size()).to_vec2().hypot() < 1e-6;
        for symbols in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            let b = placed.bounds_in_frame(&symbols, turn.inverse(), true).unwrap();
            assert!(near(b), "{b:?}, drawn {expected:?}");
        }
        // Moved, it takes the measurement made before.
        let symbols = d.symbol_boxes();
        let b = placed.bounds_in_frame(&symbols, turn.inverse(), true).unwrap();
        let measured = symbols.art_measured();
        let mut moved = placed.clone();
        moved.transform(Affine::translate((7.0, 9.0)), false);
        let by = (turn.inverse() * Point::new(7.0, 9.0)).to_vec2();
        let m = moved.bounds_in_frame(&symbols, turn.inverse(), true).unwrap();
        assert!(m.origin().distance(b.origin() + by) < 1e-9, "{m:?} from {b:?}");
        assert_eq!(symbols.art_measured(), measured);
    }

    #[test]
    fn quick_boxes_place_art_that_holds_9_slice_instances_a_bounded_number_of_times() {
        // A frame with guides, and 16 levels of symbols that each hold an instance of the level
        // below a little taller and one turned a little: the transforms that place the frame differ
        // for each of the 2^16 ways down, so measuring every one would place art 2^17 times.
        let mut d = Document::new(200.0, 200.0);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        symbol(&mut d, "Level 0", vec![frame]);
        d.set_symbol_nine_slice("Level 0", Some(crate::SymbolNineSlice::default()));
        let (taller, turned) = (Affine::scale_non_uniform(1.0, 1.01), Affine::rotate(0.1));
        for i in 1..=16 {
            let below = format!("Level {}", i - 1);
            let pair = vec![instance(&mut d, &below, taller), instance(&mut d, &below, turned)];
            symbol(&mut d, &format!("Level {i}"), pair);
        }
        let top = instance(&mut d, "Level 16", taller);
        // With room for 5,000 objects: each placement places at least one.
        let s = SymbolBoxes { sliced_most: 5000, ..d.symbol_boxes().quick() };
        assert!(top.visual_bounds_with(&s).is_some());
        assert!(s.sliced_placed.get() <= 5000, "{} objects", s.sliced_placed.get());
        assert!(s.art_measured() <= 5000 + d.symbols.len(), "{} measures", s.art_measured());
        // Instances whose transforms differ only by a move place the art once.
        let level = instance(&mut d, "Level 1", taller);
        let moved = instance(&mut d, "Level 1", Affine::translate((5.0, 7.0)) * taller);
        let s = d.symbol_boxes().quick();
        let b = level.visual_bounds_with(&s).unwrap();
        let measured = s.art_measured();
        assert_eq!(moved.visual_bounds_with(&s), Some(Affine::translate((5.0, 7.0)).transform_rect_bbox(b)));
        assert_eq!(s.art_measured(), measured);
        // The art of an opacity mask counts toward the limit: a group holding the framed
        // instance, masked by a group of 10 rectangles, is 13 objects.
        let mut framed = instance(&mut d, "Level 0", Affine::IDENTITY);
        let squares = (0..10).map(|_| Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0))).collect();
        let mask = Node::group(d.alloc_id(), squares);
        framed.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(mask, true)));
        symbol(&mut d, "Masked", vec![framed]);
        let masked = instance(&mut d, "Masked", taller);
        let s = d.symbol_boxes().quick();
        assert!(masked.visual_bounds_with(&s).is_some());
        assert_eq!(s.sliced_placed.get(), 13);
        let used = s.bounds_work_used();
        s.sliced_placed.set(0);
        assert_eq!(used - s.bounds_work_used(), 13);
    }

    /// An instance that keeps its art's axes is measured by the art's box, and only the first one
    /// measures the art.
    #[test]
    fn the_art_box_of_a_symbol_counts_as_work_once() {
        let mut d = Document::new(200.0, 200.0);
        let squares = (0..20).map(|_| rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0)).collect();
        symbol(&mut d, "Row", squares);
        let (a, b) = (instance(&mut d, "Row", Affine::IDENTITY), instance(&mut d, "Row", Affine::translate((50.0, 0.0))));
        let s = d.symbol_boxes();
        assert_eq!(s.bounds_work_used(), 0);
        assert!(a.geometric_bounds_with(&s).is_some());
        let used = s.bounds_work_used();
        // Each square is an object with four points.
        assert!(used >= 20 * 5, "{used}");
        assert!(b.geometric_bounds_with(&s).is_some());
        assert_eq!(s.bounds_work_used(), used);
    }

    /// An unclipped Repeater whose cells draw one of two instances of the symbol named `name`, each
    /// centered by the box its layout measures.
    fn cells_of(d: &mut Document, name: &str) -> Node {
        let sources = [0.0, 3.0].map(|x| Arc::new(instance(d, name, Affine::translate((x, 0.0))))).to_vec();
        let boundary = Arc::new(rect(d, Rect::new(0.0, 0.0, 40.0, 40.0), 0.0));
        let mut spec = RepeatSpec::repeater(sources, boundary);
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("expected a Repeater") };
        grid.clipped = false;
        grid.source_selection = crate::repeater_sources::SourceSelection::Cycle;
        Node::new(d.alloc_id(), NodeKind::Repeat(spec))
    }

    /// A layout measures the art of each symbol once for all the copies of the Repeats round it.
    #[test]
    fn turned_copies_of_a_repeater_measure_the_art_in_it_once_to_lay_it_out() {
        let mut d = Document::new(200.0, 200.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Square", vec![square]);
        let cells = Arc::new(cells_of(&mut d, "Square"));
        let turned = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![cells], 30, Some(100.0))));
        let s = d.symbol_boxes().with_exact_geometry();
        let measured = art_boxes_measured(|| assert!(turned.geometric_bounds_with(&s).is_some()));
        assert!((1..10).contains(&measured), "{measured} times for 30 copies");
    }

    /// Each symbol in ten levels of Repeaters is measured a few times, not again for each way down to
    /// it.
    #[test]
    fn nested_symbols_of_repeaters_are_measured_apart_a_limited_number_of_times() {
        let mut d = Document::new(200.0, 200.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Level 0", vec![square]);
        for i in 1..=10 {
            let cells = cells_of(&mut d, &format!("Level {}", i - 1));
            symbol(&mut d, &format!("Level {i}"), vec![cells]);
        }
        let top = Arc::new(instance(&mut d, "Level 10", Affine::IDENTITY));
        let turned = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![top], 3, Some(100.0))));
        let s = d.symbol_boxes();
        let apart = || assert!(s.measured_apart(|apart| turned.geometric_bounds_with(apart).is_some()).unwrap().0);
        let measured = art_boxes_measured(apart);
        assert!(measured > 0 && measured <= 4 * d.symbols.len(), "{measured} art boxes");
        assert!(s.bounds_work_used() > 0);
        assert_eq!(art_boxes_measured(apart), 0, "the next measurement takes the art boxes of the first");
    }

    /// Art that is read and never measured counts its objects, and not the copies of its Repeats.
    #[test]
    fn a_symbol_inside_itself_counts_the_objects_read_and_not_the_copies() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let mut spec = crate::RepeatSpec::grid(vec![tile], 0.0, 0.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("expected a grid") };
        (*rows, *cols) = (500, 500);
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        let own = instance(&mut d, "Loop", Affine::IDENTITY);
        symbol(&mut d, "Loop", vec![grid.clone(), own]);
        let inner = instance(&mut d, "Loop", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![grid.clone(), inner]);
        symbol(&mut d, "Grid", vec![grid]);
        let work = |name: &str, d: &mut Document| {
            let placed = instance(d, name, Affine::IDENTITY);
            let s = d.symbol_boxes();
            let square = placed.geometric_bounds_with(&s) == Some(SYMBOL_SQUARE);
            (square, s.bounds_work_used())
        };
        // The group, the grid, its tile and the instance, for each symbol read.
        assert_eq!(work("Loop", &mut d), (true, 4));
        assert_eq!(work("Holder", &mut d), (true, 8));
        // Art that is measured counts the copies too.
        let (square, used) = work("Grid", &mut d);
        assert!(!square && used >= 500 * 500, "{used}");
        // Also when nothing in it has a box.
        let empty = (0..20).map(|_| Node::group(d.alloc_id(), vec![])).collect();
        symbol(&mut d, "Empty", empty);
        // The 21 groups, read once for the depth and once for the box.
        assert_eq!(work("Empty", &mut d), (true, 2 * 21));
    }

    #[test]
    fn symbols_are_found_by_name_reading_the_list_once() {
        // 2,000 symbols, then two named "Mark": a name finds the first.
        let mut d = Document::new(200.0, 200.0);
        for i in 0..2000 {
            let r = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
            symbol(&mut d, &format!("Filler {i}"), vec![r]);
        }
        let (first, second) = (rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0), rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0));
        symbol(&mut d, "Mark", vec![first]);
        symbol(&mut d, "Mark", vec![second]);
        let read = || SYMBOLS_READ.with(Cell::get);
        let before = read();
        let s = d.symbol_boxes();
        for _ in 0..1000 {
            assert!(s.symbol("Mark").is_some_and(|m| std::ptr::eq(m, &d.symbols[2000])));
            assert!(s.symbol("Filler 7").is_some_and(|m| std::ptr::eq(m, &d.symbols[7])));
            assert!(s.symbol("Nowhere").is_none());
        }
        assert_eq!(read() - before, d.symbols.len());
    }

    #[test]
    fn art_placed_for_reaches_shares_one_limit() {
        // The guides cut a filled rectangle around them into one path, in the art's group.
        let mut d = Document::new(200.0, 200.0);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        symbol(&mut d, "Panel", vec![frame]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let s = d.symbol_boxes();
        let map = s.slice_map("Panel", Affine::scale_non_uniform(2.0, 1.0)).unwrap();
        let art = &d.symbols[0].art;
        s.reach_left.set(5);
        assert_eq!(s.place_for_reach(&map, art).map(|n| n.count()), Some(2));
        assert!(s.place_for_reach(&map, art).is_some());
        assert!(!s.shared_work_ran_out());
        assert!(s.place_for_reach(&map, art).is_none(), "2 objects do not fit in the 1 left");
        assert_eq!(s.reach_left.get(), 1);
        assert!(s.shared_work_ran_out());
    }

    /// Boxes say so when an allowance that their measurements share refuses work, and not before.
    #[test]
    fn boxes_tell_when_shared_work_ran_out() {
        let mut d = Document::new(400.0, 200.0);
        let art = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 0.0);
        symbol(&mut d, "Panel", vec![art]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let panel = instance(&mut d, "Panel", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![panel]);
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        let n = instance(&mut d, "Holder", wide);
        let told = |work: &dyn Fn(&SymbolBoxes) -> bool, spend: &dyn Fn(&SymbolBoxes)| {
            let plenty = d.symbol_boxes();
            let done = (work(&plenty), plenty.shared_work_ran_out());
            let spent = d.symbol_boxes();
            spend(&spent);
            (done, (work(&spent), spent.shared_work_ran_out()))
        };
        let as_expected = ((true, false), (false, true));
        assert_eq!(told(&|s| s.charge_geometric_work(1).is_some(), &|s| s.geometric_work.set(Some(0))), as_expected);
        assert_eq!(told(&|s| s.charge_shrunk_copy(1), &|s| s.copies_left.set(Some(0))), as_expected);
        assert_eq!(told(&|s| s.scaled_estimate(&n, "Holder", None, wide).is_some(), &|s| s.estimate_work.set(0)), as_expected);
        assert_eq!(told(&|s| s.measure_sliced("Holder", wide).is_some(), &|s| s.sliced_placed.set(s.sliced_most)), as_expected);
        let inside = |s: &SymbolBoxes| {
            s.in_unkept.set(true);
            s.measure_unkept_reach("Holder", |_| 1.0).is_some()
        };
        assert_eq!(told(&inside, &|s| s.unkept.set(MAX_UNKEPT_REACHES)), as_expected);
    }

    #[test]
    fn unmeasured_boxes_share_the_index_and_nothing_measured() {
        // 2,000 symbols, then a 9-slice frame held, scaled, by "Holder", whose instances spend
        // the boxes' budget of placed objects.
        let mut d = Document::new(200.0, 200.0);
        for i in 0..2000 {
            let r = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
            symbol(&mut d, &format!("Filler {i}"), vec![r]);
        }
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0);
        symbol(&mut d, "Panel", vec![frame]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let wide = instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        symbol(&mut d, "Holder", vec![wide]);
        let holder = instance(&mut d, "Holder", Affine::scale_non_uniform(1.5, 1.5));
        let fresh = holder.visual_bounds_with(&d.symbol_boxes().quick());
        let read = || SYMBOLS_READ.with(Cell::get);
        let s = d.symbol_boxes().quick();
        assert_eq!(holder.visual_bounds_with(&s), fresh);
        assert!(s.sliced_placed.get() > 0);
        let before = read();
        let u = s.unmeasured();
        assert_eq!(read(), before, "the index is shared");
        assert!(u.measured.borrow().is_empty() && u.sliced.borrow().is_empty() && u.reaches.borrow().is_empty());
        assert_eq!((u.sliced_placed.get(), u.holders.get(), u.quick.get()), (0, 0, false));
        assert_eq!(holder.visual_bounds_with(&u.quick()), fresh);
        assert_eq!(read(), before);
    }

    #[test]
    fn measuring_9_slice_instances_reads_the_symbol_list_once() {
        // 2,000 symbols, then a frame with guides and a symbol with guides holding the frame
        // scaled 2 times across, each shown by 200 instances scaled by different amounts.
        let mut d = Document::new(200.0, 200.0);
        for i in 0..2000 {
            let dot = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
            symbol(&mut d, &format!("Dot {i}"), vec![dot]);
        }
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0);
        symbol(&mut d, "Panel", vec![frame]);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let wide = instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        symbol(&mut d, "Holder", vec![wide]);
        d.set_symbol_nine_slice("Holder", Some(crate::SymbolNineSlice::default()));
        let scaled = |d: &mut Document, name: &str| -> Vec<Node> {
            (1..=200).map(|i| instance(d, name, Affine::scale_non_uniform(1.0 + f64::from(i) / 100.0, 1.5))).collect()
        };
        let (panels, holders) = (scaled(&mut d, "Panel"), scaled(&mut d, "Holder"));
        // What each instance measures in boxes of its own.
        let exact: Vec<_> = panels.iter().map(|n| n.visual_bounds_with(&d.symbol_boxes())).collect();
        let quick: Vec<_> = holders.iter().map(|n| n.visual_bounds_with(&d.symbol_boxes().quick())).collect();
        let read = || SYMBOLS_READ.with(Cell::get);
        let before = read();
        let s = d.symbol_boxes();
        assert_eq!(panels.iter().map(|n| n.visual_bounds_with(&s)).collect::<Vec<_>>(), exact);
        let s = d.symbol_boxes().quick();
        assert_eq!(holders.iter().map(|n| n.visual_bounds_with(&s)).collect::<Vec<_>>(), quick);
        // Each set of boxes reads the list once to find symbols by name.
        let symbols = d.symbols.len();
        assert!(read() - before <= 2 * symbols, "{} symbols read", read() - before);
    }

    #[test]
    fn missing_symbols_and_symbols_inside_themselves_measure_as_the_square() {
        let mut d = Document::new(200.0, 200.0);
        let missing = instance(&mut d, "Nowhere", Affine::translate((50.0, 50.0)));
        assert_eq!(missing.geometric_bounds_with(&d.symbol_boxes()), Some(Rect::new(40.0, 40.0, 60.0, 60.0)));
        // A symbol whose art holds an instance of itself 100 pt to the right, and a symbol whose
        // art holds an instance of that one.
        let square = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let inner = instance(&mut d, "Loop", Affine::translate((100.0, 0.0)));
        symbol(&mut d, "Loop", vec![square.clone(), inner]);
        let looped = instance(&mut d, "Loop", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![square, looped]);
        let outer = instance(&mut d, "Loop", Affine::IDENTITY);
        let doubled = instance(&mut d, "Loop", Affine::scale(2.0));
        let holder = instance(&mut d, "Holder", Affine::translate((50.0, 50.0)));
        let s = d.symbol_boxes();
        assert_eq!(outer.geometric_bounds_with(&s), Some(Rect::new(-10.0, -10.0, 10.0, 10.0)));
        assert_eq!(outer.visual_bounds_with(&s), Some(Rect::new(-10.0, -10.0, 10.0, 10.0)));
        assert_eq!(doubled.visual_bounds_with(&s), Some(Rect::new(-20.0, -20.0, 20.0, 20.0)));
        assert_eq!(holder.geometric_bounds_with(&s), Some(Rect::new(40.0, 40.0, 60.0, 60.0)));
    }

    #[test]
    fn nested_instances_measure_by_their_own_symbols_art() {
        let mut d = Document::new(200.0, 200.0);
        let dot = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0), 0.0);
        symbol(&mut d, "Dot", vec![dot]);
        let right = instance(&mut d, "Dot", Affine::translate((50.0, 0.0)));
        let below = instance(&mut d, "Dot", Affine::translate((0.0, 50.0)));
        symbol(&mut d, "Pair", vec![right, below]);
        let pair = instance(&mut d, "Pair", Affine::translate((100.0, 100.0)));
        assert_eq!(pair.geometric_bounds_with(&d.symbol_boxes()), Some(Rect::new(100.0, 100.0, 154.0, 154.0)));
    }

    #[test]
    fn each_symbols_art_box_is_measured_once() {
        // `Pair` holds two instances of `Dot`; three instances of `Pair` are measured twice each.
        let mut d = Document::new(200.0, 200.0);
        let dot = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0), 0.0);
        symbol(&mut d, "Dot", vec![dot]);
        let right = instance(&mut d, "Dot", Affine::translate((50.0, 0.0)));
        let below = instance(&mut d, "Dot", Affine::translate((0.0, 50.0)));
        symbol(&mut d, "Pair", vec![right, below]);
        let pairs: Vec<Node> = (0..3).map(|i| instance(&mut d, "Pair", Affine::translate((f64::from(i) * 10.0, 0.0)))).collect();
        let s = d.symbol_boxes().quick();
        assert_eq!(s.art_measured(), 0);
        for _ in 0..2 {
            for p in &pairs {
                p.geometric_bounds_with(&s);
            }
        }
        assert_eq!(s.art_measured(), 2, "the art of Pair and of Dot");
    }

    #[test]
    fn symbols_nested_32_deep_measure_as_the_square_whatever_was_measured_first() {
        // A chain of 40 symbols, each holding a 1 × 1 square and an instance of the next one 1 pt to
        // the right: symbols nest 39 deep in Link 0's art and 31 deep in Link 8's.
        let mut d = Document::new(200.0, 200.0);
        for i in 0..40 {
            let unit = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
            let next = instance(&mut d, &format!("Link {}", i + 1), Affine::translate((1.0, 0.0)));
            symbol(&mut d, &format!("Link {i}"), if i < 39 { vec![unit, next] } else { vec![unit] });
        }
        let link0 = instance(&mut d, "Link 0", Affine::IDENTITY);
        let link7 = instance(&mut d, "Link 7", Affine::IDENTITY);
        let link8 = instance(&mut d, "Link 8", Affine::IDENTITY);
        let (square, chain) = (Some(Rect::new(-10.0, -10.0, 10.0, 10.0)), Some(Rect::new(0.0, 0.0, 32.0, 1.0)));
        let s = d.symbol_boxes();
        assert_eq!(link0.geometric_bounds_with(&s), square);
        assert_eq!(link8.geometric_bounds_with(&s), chain);
        assert_eq!(link7.geometric_bounds_with(&s), square);
        let s = d.symbol_boxes();
        assert_eq!(link8.geometric_bounds_with(&s), chain);
        assert_eq!(link0.geometric_bounds_with(&s), square);
    }

    /// Guides, and instances of symbols that hold nothing else, make a symbol empty. A blend of groups
    /// of hidden guides does not, and neither does art that holds an instance of itself or nests too deep.
    #[test]
    fn a_symbol_is_empty_when_its_art_and_the_symbols_in_it_draw_nothing() {
        let mut d = Document::new(200.0, 200.0);
        let mut guide = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        // The keys are groups that hold a hidden guide.
        let key = Node { visible: false, ..guide.clone() };
        let keys = [key.clone(), key].map(|k| Arc::new(Node::group(d.alloc_id(), vec![Arc::new(k)]))).to_vec();
        symbol(&mut d, "Guide", vec![guide]);
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::default() });
        symbol(&mut d, "Blend", vec![blend]);
        let [own, other] = ["Loop", "Holder"].map(|name| instance(&mut d, name, Affine::IDENTITY));
        symbol(&mut d, "Holder", vec![own]);
        symbol(&mut d, "Loop", vec![other]);
        let deep = 20_000;
        for i in 0..deep {
            let next = instance(&mut d, &format!("Link {}", i + 1), Affine::IDENTITY);
            symbol(&mut d, &format!("Link {i}"), vec![next]);
        }
        let last = instance(&mut d, "Guide", Affine::IDENTITY);
        symbol(&mut d, &format!("Link {deep}"), vec![last]);
        let near = format!("Link {}", deep - 5);
        let s = d.symbol_boxes();
        for name in ["Guide", &near] {
            assert!(s.is_empty(name), "{name}");
        }
        for name in ["Blend", "Loop", "Holder", "Link 0", "None"] {
            assert!(!s.is_empty(name), "{name}");
        }
    }

    #[test]
    fn brushed_strokes_are_found_in_the_art_and_in_nested_symbols_art() {
        let mut d = Document::new(200.0, 200.0);
        let mut line = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 3.0);
        line.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        symbol(&mut d, "Brushed", vec![line]);
        let plain = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 5.0);
        let inner = instance(&mut d, "Brushed", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![plain.clone(), inner]);
        symbol(&mut d, "Plain", vec![plain]);
        let s = d.symbol_boxes();
        assert_eq!(s.brush_width("Brushed"), Some(3.0));
        assert_eq!(s.brush_width("Holder"), Some(3.0), "the 5 pt stroke has no brush");
        assert_eq!(s.brush_width("Plain"), None);
    }

    /// A brush that follows width points widens with them, so the room for its art in a symbol does
    /// too; a profile the brush leaves unused adds none.
    #[test]
    fn a_brush_that_follows_width_points_counts_at_its_widest() {
        for (follows, width) in [(true, 24.0), (false, 3.0)] {
            let mut d = Document::new(200.0, 200.0);
            let mut line = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 3.0);
            let stroke = line.appearance.stroke_mut().unwrap();
            stroke.brush = Some("3 pt. Round".into());
            stroke.set_width_profile(Some(crate::WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 8.0, 2.0), (1.0, 1.0, 1.0)] }));
            stroke.brush_uses_width_profile = follows;
            symbol(&mut d, "Brushed", vec![line]);
            assert_eq!(d.symbol_boxes().brush_width("Brushed"), Some(width), "follows {follows}");
        }
    }

    #[test]
    fn boxes_with_brush_art_grow_instances_of_brushed_art_once() {
        let mut d = Document::new(200.0, 200.0);
        // A line from (0, 40) to (0, 60) with a 1 pt brushed stroke, and a symbol whose art holds an
        // instance of it.
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let line = Node::path(d.alloc_id(), shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), stroke);
        symbol(&mut d, "Nib", vec![line]);
        let inner = instance(&mut d, "Nib", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![inner]);
        let nib = instance(&mut d, "Nib", Affine::translate((-5.0, 0.0)));
        let holder = instance(&mut d, "Holder", Affine::translate((-5.0, 0.0)));
        let group = Node::group(d.alloc_id(), vec![Arc::new(nib.clone())]);
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::mirror(vec![Arc::new(nib.clone())], 90.0, 10.0)));
        let (plain, brushed) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
        // 16 × 1 + 8 for the 1 pt stroke.
        for n in [&nib, &holder, &group, &repeat] {
            let b = n.visual_bounds_with(&plain).unwrap();
            assert_eq!(n.visual_bounds_with(&brushed), Some(b.inflate(24.0, 24.0)), "{}", n.kind_label());
        }
        assert_eq!(nib.geometric_bounds_with(&brushed), nib.geometric_bounds_with(&plain));
        // With its art strokes scaled 2 times, the holder adds one pad for a 2 pt stroke: 16 × 2 + 8.
        let mut scaled = holder.clone();
        scaled.scale_art_strokes(2.0);
        let b = scaled.visual_bounds_with(&plain).unwrap();
        assert_eq!(scaled.visual_bounds_with(&brushed), Some(b.inflate(40.0, 40.0)));

        // Brush art that follows a width profile is as wide as the profile makes it: 16 × 3 + 8.
        let mut tapered = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = tapered.stroke_mut().unwrap();
        stroke.brush = Some("3 pt. Round".into());
        stroke.set_width_profile(Some(crate::WidthProfile { points: vec![(0.0, 3.0, 1.0), (1.0, 1.0, 1.0)] }));
        assert!(stroke.brush_uses_width_profile);
        let line = Node::path(d.alloc_id(), shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), tapered);
        symbol(&mut d, "Tapered", vec![line]);
        let tapered = instance(&mut d, "Tapered", Affine::IDENTITY);
        let (plain, brushed) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
        let b = tapered.visual_bounds_with(&plain).unwrap();
        assert_eq!(tapered.visual_bounds_with(&brushed), Some(b.inflate(56.0, 56.0)));
    }

    /// A straight path in a symbol with 9-slice guides turns where it crosses them when an instance
    /// is stretched, and the box leaves room for the points there, also in a symbol that holds the
    /// instance. Guides on art without a brushed stroke leave the room as it is.
    #[test]
    fn boxes_with_brush_art_leave_room_for_corners_9_slice_guides_make() {
        let mut d = Document::new(200.0, 200.0);
        let mut slash = Node::path(
            d.alloc_id(),
            shapes::line((0.0, 0.0).into(), (40.0, 40.0).into()),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
        );
        slash.appearance.stroke_mut().unwrap().brush = Some("Bar".into());
        symbol(&mut d, "Slash", vec![slash.clone()]);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), 1.0);
        symbol(&mut d, "Panel", vec![frame]);
        for name in ["Slash", "Panel"] {
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
        }
        let wide = Affine::scale_non_uniform(4.0, 1.0);
        let (sliced, panel) = (instance(&mut d, "Slash", wide), instance(&mut d, "Panel", wide));
        symbol(&mut d, "Holder", vec![sliced.clone()]);
        symbol(&mut d, "Beside", vec![slash, panel]);
        let (holder, beside) = (instance(&mut d, "Holder", Affine::IDENTITY), instance(&mut d, "Beside", Affine::IDENTITY));

        let art = d.place_symbol_art("Slash", &d.symbols[0].art, wide).unwrap();
        let mut turned: f64 = 1.0;
        art.walk(&mut |n| turned = turned.max(brush_room::tip(n)));
        let (plain, needed) = (brush_room::room(1.0, 1.0), brush_room::room(1.0, turned));
        assert!(needed > plain, "the guides turn the path into a corner: {turned}");
        let (boxes, brushed) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
        let pad = |n: &Node| n.visual_bounds_with(&boxes).unwrap().x0 - n.visual_bounds_with(&brushed).unwrap().x0;
        for (name, n) in [("sliced", &sliced), ("held", &holder)] {
            assert!(pad(n) >= needed - 1e-6, "{name}: {} for {needed}", pad(n));
        }
        assert!((pad(&beside) - plain).abs() < 1e-6, "guides on art without a brush: {}", pad(&beside));
    }

    /// The point brush art runs to at a corner in a symbol's art is in the box of its instances, and
    /// an instance squeezed one way, which makes the corner sharper, leaves room for a longer one.
    #[test]
    fn boxes_with_brush_art_leave_room_for_points_at_corners() {
        let mut d = Document::new(200.0, 200.0);
        let mut angle = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), 1.0);
        angle.appearance.stroke_mut().unwrap().brush = Some("Bar".into());
        symbol(&mut d, "Angle", vec![angle]);
        let inner = instance(&mut d, "Angle", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![inner]);
        let placed = ["Angle", "Holder"].map(|name| {
            let turned = instance(&mut d, name, Affine::rotate(0.4) * Affine::scale(0.5));
            (name, turned, instance(&mut d, name, Affine::scale_non_uniform(1.0, 0.1)))
        });
        let (plain, brushed) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
        let pad = |n: &Node| n.visual_bounds_with(&plain).unwrap().x0 - n.visual_bounds_with(&brushed).unwrap().x0;
        for (name, turned, squeezed) in &placed {
            assert!((pad(turned) - 24.0 * 2f64.sqrt()).abs() < 1e-6, "{name}: {}", pad(turned));
            assert!(pad(squeezed) > 24.0 / (84f64).to_radians().cos(), "{name}, squeezed: {}", pad(squeezed));
        }
    }

    /// The art that a clip group cuts off takes no room past the group: neither the brushed art of an
    /// instance in the steps of a blend, nor the character strokes of type in a symbol.
    #[test]
    fn clipped_brush_art_and_character_strokes_take_no_room() {
        let mut d = Document::new(200.0, 200.0);
        let mut angle = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), 1.0);
        angle.appearance.stroke_mut().unwrap().brush = Some("Bar".into());
        symbol(&mut d, "Angle", vec![angle]);
        let style = crate::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 10.0, ..Default::default() };
        let text = crate::TextObject::point(Point::ZERO, "Ab", style);
        let nib = instance(&mut d, "Angle", Affine::IDENTITY);
        let letters = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let mask = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0));
        let group = |art: Node, clip: bool| Arc::new(Node::new(NodeId(90), NodeKind::Group { children: vec![mask.clone(), Arc::new(art)], clip }));
        let boxes = d.symbol_boxes().with_brush_art(least_brush_reach);
        let steps = |clip: bool| crate::live::blend_step_room(&[group(nib.clone(), clip), group(nib.clone(), clip)], Some(&boxes));
        let characters = |clip: bool| crate::live::max_char_reach(&group(letters.clone(), clip), &boxes);
        let shown = (steps(false), characters(false));
        assert!(shown.0 > 0.0 && (shown.1 - 5.0).abs() < 1e-9, "without a clip: {shown:?}");
        assert_eq!((steps(true), characters(true)), (0.0, 0.0));
    }

    /// The paint of a group goes round the type in it. It takes no room past a clip that cuts that group
    /// off, and it does round a clip group whose clipping path is type.
    #[test]
    fn the_paint_round_clipped_type_takes_no_room_and_that_round_clipping_type_does() {
        let mut d = Document::new(200.0, 200.0);
        let letters = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::ZERO, "Ab", Default::default())))));
        let square = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0));
        let group = |children: Vec<Arc<Node>>, clip: bool, width: f64| {
            let mut g = Node::new(NodeId(90), NodeKind::Group { children, clip });
            let stroke = if width > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
            g.appearance = Appearance::basic(Paint::None, stroke, width).into();
            Arc::new(g)
        };
        let boxes = d.symbol_boxes();
        let framed = group(vec![letters.clone()], false, 20.0);
        let reach = |n: &Node| reach_round_type(n, 0.0, &boxes);
        let own = framed.appearance.outset();
        assert!(own >= 10.0, "the group's stroke reaches {own}");
        assert_eq!(reach(&group(vec![square.clone(), framed.clone()], false, 0.0)), Some(own), "without a clip");
        assert_eq!(reach(&group(vec![square.clone(), framed], true, 0.0)), None, "under a clip");
        let clipping = group(vec![letters, square], true, 0.0);
        assert_eq!(reach(&group(vec![clipping], false, 20.0)), Some(own), "round clipping type");
    }

    #[test]
    fn effect_reaches_are_measured_once_for_each_linear_part_and_up_to_a_limit() {
        // `Leaf` holds a square; `Holder` and `Other` each hold an instance of `Leaf`.
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        for name in ["Holder", "Other"] {
            let leaf = instance(&mut d, "Leaf", Affine::IDENTITY);
            symbol(&mut d, name, vec![leaf]);
        }
        let s = d.symbol_boxes();
        let runs = &Cell::new(0);
        // A measure that finds `reach` for every linear part.
        let measure = |reach: f64| {
            move |_: f64, _: [f64; 4]| {
                runs.set(runs.get() + 1);
                reach
            }
        };
        let unscaled = [1.0, 0.0, 0.0, 1.0];
        let plain = ArtChange::scaled(1.0);
        assert_eq!(s.effects_reach("Holder", plain, unscaled, &measure(3.0)), 3.0);
        assert_eq!(s.effects_reach("Holder", plain, unscaled, &measure(5.0)), 3.0, "measured once");
        assert_eq!(runs.get(), 1);
        for i in 1..MAX_REACHES {
            s.effects_reach("Holder", plain, [1.0, 0.0, 0.0, 1.0 + i as f64], &measure(1.0));
        }
        assert_eq!(runs.get(), MAX_REACHES);
        assert!(!s.shared_work_ran_out());
        // Past the limit: the reach with no transform, times √2 and the larger of 1 and the
        // Frobenius norm (√8 for a scale of 2, √2 with no transform, √0.5 for a scale of 0.5). That
        // reach is measured once more for a symbol not measured before.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(s.effects_reach("Holder", plain, [2.0, 0.0, 0.0, 2.0], &measure(9.0)), 12.0));
        assert!(s.shared_work_ran_out());
        assert!(near(s.effects_reach("Other", plain, unscaled, &measure(9.0)), 18.0));
        assert!(near(s.effects_reach("Other", plain, [0.5, 0.0, 0.0, 0.5], &measure(7.0)), 9.0 * std::f64::consts::SQRT_2));
        assert_eq!(runs.get(), MAX_REACHES + 1);
        // A symbol whose art holds no instance is measured past the limit too.
        assert_eq!(s.effects_reach("Leaf", plain, [2.0, 0.0, 0.0, 2.0], &measure(7.0)), 7.0);
        assert_eq!(runs.get(), MAX_REACHES + 2);
    }

    #[test]
    fn effect_reaches_are_kept_apart_for_each_scale_of_the_strokes_in_the_art() {
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        let s = d.symbol_boxes();
        let unscaled = [1.0, 0.0, 0.0, 1.0];
        let scaled = ArtChange::scaled;
        assert_eq!(s.effects_reach("Leaf", scaled(1.0), unscaled, &|k, _| 3.0 / k), 3.0);
        assert_eq!(s.effects_reach("Leaf", scaled(0.5), unscaled, &|k, _| 3.0 / k), 6.0, "another scale");
        assert_eq!(s.effects_reach("Leaf", scaled(0.5), unscaled, &|_, _| 7.0), 6.0, "measured once for each scale");
        assert_eq!(s.effects_reach("Leaf", scaled(1.0), unscaled, &|_, _| 7.0), 3.0);
    }

    #[test]
    fn effect_reaches_are_kept_apart_for_the_paints_that_overrides_change() {
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        let s = d.symbol_boxes();
        let unscaled = [1.0, 0.0, 0.0, 1.0];
        let with_stroke = |paint| [crate::SymbolOverride { path: vec![0], stroke: Some(paint), ..Default::default() }];
        let faded = [crate::SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }];
        let reach = |overrides: &[crate::SymbolOverride], found: f64| {
            s.effects_reach("Leaf", ArtChange { overrides, ..ArtChange::scaled(1.0) }, unscaled, &|_, _| found)
        };
        assert_eq!(reach(&[], 3.0), 3.0);
        assert_eq!(reach(&with_stroke(Paint::None), 8.0), 8.0, "a stroke taken away");
        assert_eq!(reach(&with_stroke(Paint::solid(Color::BLACK)), 5.0), 5.0, "a stroke given");
        assert_eq!(reach(&with_stroke(Paint::solid(Color::WHITE)), 9.0), 5.0, "the color does not count");
        assert_eq!(reach(&faded, 9.0), 3.0, "the opacity does not count");
    }

    #[test]
    fn effect_reaches_at_many_stroke_scales_are_measured_up_to_a_limit() {
        // `Leaf` holds a square; `Holder` and `Other` each hold an instance of `Leaf`.
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        for name in ["Holder", "Other"] {
            let leaf = instance(&mut d, "Leaf", Affine::IDENTITY);
            symbol(&mut d, name, vec![leaf]);
        }
        let s = d.symbol_boxes();
        let runs = &Cell::new(0);
        let measure = |reach: f64| {
            move |_: f64, _: [f64; 4]| {
                runs.set(runs.get() + 1);
                reach
            }
        };
        let unscaled = [1.0, 0.0, 0.0, 1.0];
        // The reach of art placed 100 times larger does not count as one with no transform.
        let scaled = ArtChange::scaled;
        assert_eq!(s.effects_reach("Other", scaled(3.0), [100.0, 0.0, 0.0, 100.0], &measure(900.0)), 900.0);
        assert_eq!(s.effects_reach("Other", scaled(1000.0), unscaled, &measure(6.0)), 6.0);
        for i in 2..2 * MAX_REACHES {
            s.effects_reach("Holder", scaled(1.0 + i as f64), unscaled, &measure(3.0));
        }
        assert_eq!(runs.get(), 2 * MAX_REACHES, "one measure for each scale, with the transform and then without one");
        // Past both limits, art is measured once more, with its strokes unscaled. The estimate is that
        // reach times the scale above 1, or the farthest reach at any scale when that is farther, times
        // √2 for the norm of the linear part and √2.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(s.effects_reach("Holder", scaled(0.5), unscaled, &measure(5.0)), 10.0));
        assert!(near(s.effects_reach("Holder", scaled(1.5), unscaled, &measure(9.0)), 15.0));
        assert!(near(s.effects_reach("Holder", scaled(1.0), unscaled, &measure(9.0)), 10.0));
        assert_eq!(runs.get(), 2 * MAX_REACHES + 1);
        assert!(near(s.effects_reach("Other", scaled(2.0), unscaled, &|k, _| 4.0 * k), 16.0), "measured at a scale of 1");
        assert!(near(s.effects_reach("Other", scaled(0.5), unscaled, &|k, _| 4.0 * k), 12.0), "the farthest at another scale");
    }

    #[test]
    fn effect_reaches_are_kept_apart_for_each_set_of_overridden_paints() {
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        let s = d.symbol_boxes();
        let runs = &Cell::new(0);
        let reach = |overrides: &[crate::SymbolOverride], found: f64| {
            s.effects_reach("Leaf", ArtChange { overrides, ..ArtChange::scaled(1.0) }, [1.0, 0.0, 0.0, 1.0], &|_, _| {
                runs.set(runs.get() + 1);
                found
            })
        };
        let fill = |paint: Paint| [crate::SymbolOverride { path: vec![0], fill: Some(paint), ..Default::default() }];
        assert_eq!(reach(&[], 1.0), 1.0);
        assert_eq!(reach(&fill(Paint::solid(Color::BLACK)), 2.0), 2.0, "a painted fill");
        assert_eq!(reach(&fill(Paint::None), 3.0), 3.0, "a fill without paint");
        assert_eq!(runs.get(), 3);
        // A solid paint counts whatever its color, and an opacity does not count.
        assert_eq!(reach(&fill(Paint::solid(Color::WHITE)), 9.0), 2.0);
        assert_eq!(reach(&[crate::SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }], 9.0), 1.0);
        assert_eq!(runs.get(), 3);
    }

    #[test]
    fn effect_reaches_kept_by_value_tell_colors_and_opacities_apart() {
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        let s = d.symbol_boxes();
        let reach = |outline: bool, change: crate::SymbolOverride, found: f64| {
            let change = ArtChange { overrides: &[crate::SymbolOverride { path: vec![0], ..change }], by_value: true, strokes: 1.0 };
            let measure = |_: f64, _: [f64; 4]| found;
            let linear = [1.0, 0.0, 0.0, 1.0];
            if outline { s.outline_reach("Leaf", change, linear, &measure) } else { s.effects_reach("Leaf", change, linear, &measure) }
        };
        let fill = |color: Color, opacity: Option<f32>| crate::SymbolOverride { fill: Some(Paint::solid(color)), opacity, ..Default::default() };
        for outline in [false, true] {
            assert_eq!(reach(outline, fill(Color::BLACK, None), 1.0), 1.0);
            assert_eq!(reach(outline, fill(Color::WHITE, None), 2.0), 2.0, "another color, outline {outline}");
            assert_eq!(reach(outline, fill(Color::BLACK, Some(0.0)), 3.0), 3.0, "another opacity, outline {outline}");
            let clear = crate::SymbolOverride { opacity: Some(0.0), ..Default::default() };
            assert_eq!(reach(outline, clear, 4.0), 4.0, "an opacity alone, outline {outline}");
            assert_eq!(reach(outline, fill(Color::BLACK, None), 9.0), 1.0, "the same values are measured once, outline {outline}");
        }
    }

    #[test]
    fn outline_reaches_are_kept_apart_and_count_toward_the_same_limit() {
        // `Holder` holds an instance of `Leaf`, which holds a square.
        let mut d = Document::new(10.0, 10.0);
        let square = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Leaf", vec![square]);
        let leaf = instance(&mut d, "Leaf", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![leaf]);
        let s = d.symbol_boxes();
        let runs = &Cell::new(0);
        let measure = |reach: f64| {
            move |_: f64, _: [f64; 4]| {
                runs.set(runs.get() + 1);
                reach
            }
        };
        let unscaled = [1.0, 0.0, 0.0, 1.0];
        let plain = ArtChange::scaled(1.0);
        assert_eq!(s.effects_reach("Holder", plain, unscaled, &measure(3.0)), 3.0);
        assert_eq!(s.outline_reach("Holder", plain, unscaled, &measure(0.0)), 0.0, "measured apart from the effect reach");
        assert_eq!(s.outline_reach("Holder", plain, unscaled, &measure(5.0)), 0.0, "measured once");
        assert_eq!(runs.get(), 2);
        for i in 2..MAX_REACHES {
            s.outline_reach("Holder", plain, [1.0, 0.0, 0.0, 1.0 + i as f64], &measure(1.0));
        }
        assert_eq!(runs.get(), MAX_REACHES);
        // Past the limit the estimate stands in: the outline reach with no transform (0), times
        // √2 × √8, or the farthest outline reach measured (1) when that is farther. The effect
        // reach of 3 is not used.
        assert_eq!(s.outline_reach("Holder", plain, [2.0, 0.0, 0.0, 2.0], &measure(9.0)), 1.0);
        assert_eq!(runs.get(), MAX_REACHES, "no measure runs past the limit");
    }

    /// How many art boxes `f` measures on this thread.
    fn art_boxes_measured(f: impl FnOnce()) -> usize {
        let before = ART_BOXES_MEASURED.with(Cell::get);
        f();
        ART_BOXES_MEASURED.with(Cell::get) - before
    }

    /// A document with symbols "S 0" to "S 9", each a 10 × 10 square around the origin, and an
    /// instance of each at (40 i + 20, 20).
    fn ten_symbols() -> Document {
        let mut d = Document::new(400.0, 100.0);
        let layer = d.layers.first().map(|l| l.id);
        for i in 0..10 {
            let square = rect(&mut d, Rect::new(-5.0, -5.0, 5.0, 5.0), 0.0);
            symbol(&mut d, &format!("S {i}"), vec![square]);
            let at = instance(&mut d, &format!("S {i}"), Affine::translate((40.0 * f64::from(i) + 20.0, 20.0)));
            d.insert(layer, usize::MAX, at).unwrap();
        }
        d
    }

    #[test]
    fn hit_tests_measure_each_symbols_art_once_while_the_symbols_stay_the_same() {
        use crate::hit::{self, HitOptions};
        let d = ten_symbols();
        let clicks = || {
            for i in 0..10 {
                let p = Point::new(40.0 * f64::from(i) + 20.0, 20.0);
                assert!(hit::hit_test(&d, p, HitOptions::default()).is_some(), "instance {i} is hit");
                assert_eq!(hit::objects_at(&d, p, HitOptions::default(), None).len(), 1);
            }
            assert_eq!(hit::marquee(&d, Rect::new(0.0, 0.0, 400.0, 100.0), None, false).len(), 10);
        };
        let first = art_boxes_measured(clicks);
        assert_eq!(first, 10, "each symbol's art box measured once");
        assert_eq!(art_boxes_measured(clicks), 0, "art boxes measured again");
    }

    /// Hovers look for a layer whose Preview is off in each symbol's art once, and again when the
    /// art changes.
    #[test]
    fn hit_tests_look_for_outlined_layers_once_while_the_symbols_stay_the_same() {
        use crate::hit::{self, HitOptions};
        let mut d = ten_symbols();
        let sought = |d: &Document| {
            let before = OUTLINED_LAYERS_SOUGHT.with(Cell::get);
            for i in 0..10 {
                assert!(hit::hit_test(d, Point::new(40.0 * f64::from(i) + 20.0, 20.0), HitOptions::default()).is_some(), "instance {i} is hit");
            }
            OUTLINED_LAYERS_SOUGHT.with(Cell::get) - before
        };
        assert_eq!(sought(&d), 10, "each symbol's art walked once");
        assert_eq!(sought(&d), 0, "art walked again");
        assert!(!d.kept_symbol_boxes().outlines_a_layer("S 1"));
        let mut layer = Node::layer(d.alloc_id(), "Off", crate::LayerColor::Preset(2));
        if let NodeKind::Layer { children, preview, .. } = &mut layer.kind {
            children.push(d.symbols[1].art.clone());
            *preview = false;
        }
        d.symbols[1].art = Arc::new(layer);
        assert!(d.kept_symbol_boxes().outlines_a_layer("S 1"), "the changed art is walked again");
        assert!(!d.kept_symbol_boxes().outlines_a_layer("S 2"));
    }

    /// [`Document::node_boxes`] opens the kept boxes when it finds a symbol instance and reuses
    /// its art measurement across calls. A path and a group containing only that path use plain boxes first.
    #[test]
    fn node_boxes_open_kept_boxes_only_when_they_find_a_symbol_instance() {
        let mut d = ten_symbols();
        let path = rect(&mut d, Rect::new(0.0, 0.0, 30.0, 20.0), 0.0);
        let group = Node::group(d.alloc_id(), vec![Arc::new(path.clone())]);
        let at = instance(&mut d, "S 3", Affine::translate((140.0, 20.0)));
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(path.clone()), Arc::new(at.clone())], clip: true });
        let surface = Rect::new(40.0, 50.0, 70.0, 80.0);
        let kind = crate::EnvelopeKind::Mesh { rows: 1, cols: 1, points: crate::live::grid_points(surface, 1, 1), handles: vec![] };
        let envelope = Node::new(
            d.alloc_id(),
            NodeKind::Envelope {
                content: vec![Arc::new(at.clone())],
                kind: Box::new(kind),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            },
        );
        let boxes = d.node_boxes();
        assert_eq!(path.geometric_bounds_with(boxes.of(&path)), Some(Rect::new(0.0, 0.0, 30.0, 20.0)));
        assert!(boxes.kept.get().is_none(), "a path uses the plain boxes");
        assert_eq!(group.geometric_bounds_with(boxes.of(&group)), path.geometric_bounds_with(boxes.of(&path)));
        assert!(boxes.kept.get().is_none(), "a group without symbol instances uses the plain boxes");
        assert_eq!(clipped.geometric_bounds_with(boxes.of(&clipped)), path.geometric_bounds_with(boxes.of(&path)));
        assert!(boxes.kept.get().is_none(), "the clipped symbol instance does not open the kept boxes");
        let b = envelope.geometric_bounds_with(boxes.of(&envelope)).unwrap();
        let off = [b.x0 - surface.x0, b.y0 - surface.y0, b.x1 - surface.x1, b.y1 - surface.y1].map(f64::abs);
        assert!(off.into_iter().fold(0.0, f64::max) < 1e-9, "{b:?} is the box of the mesh {surface:?}");
        assert!(boxes.kept.get().is_none(), "the symbol instance inside the mesh envelope does not open the kept boxes");
        drop(boxes);
        let measure = || assert_eq!(at.geometric_bounds_with(d.node_boxes().of(&at)), Some(Rect::new(135.0, 15.0, 145.0, 25.0)));
        assert_eq!(art_boxes_measured(measure), 1);
        assert_eq!(art_boxes_measured(measure), 0, "the next boxes use the measurements of the last");
    }

    #[test]
    fn hit_tests_measure_a_symbol_again_after_it_changes() {
        use crate::hit::{self, HitOptions};
        let mut d = ten_symbols();
        // Past the square of "S 1" at (60, 20).
        let past = Point::new(71.0, 20.0);
        assert!(hit::hit_test(&d, past, HitOptions::default()).is_none());
        // The art grows 3 times in place: no other copy of it is held in the document.
        Arc::make_mut(&mut d.symbols[1].art).transform(Affine::scale(3.0), false);
        let measured = art_boxes_measured(|| assert!(hit::hit_test(&d, past, HitOptions::default()).is_some(), "the grown art is hit"));
        assert!(measured > 0);
        // New art for "S 2", 40 wide.
        let wide = rect(&mut d, Rect::new(-20.0, -5.0, 20.0, 5.0), 0.0);
        d.symbols[2].art = Arc::new(wide);
        assert!(hit::hit_test(&d, Point::new(115.0, 20.0), HitOptions::default()).is_some(), "the new art is hit");
        // "S 3" renamed: its instance now shows the 20 × 20 square.
        d.symbols[3].name = "Renamed".into();
        assert!(hit::hit_test(&d, Point::new(148.0, 28.0), HitOptions::default()).is_some(), "the square is hit");
        assert_eq!(hits(&d), fresh_hits(&d));
    }

    /// What clicks on a grid over `d` hit, and what a marquee over it selects.
    fn hits(d: &Document) -> (Vec<Option<Vec<NodeId>>>, Vec<NodeId>) {
        use crate::hit::{self, HitOptions};
        let mut clicks = Vec::new();
        for y in (0..400).step_by(5) {
            for x in (0..400).step_by(5) {
                let p = Point::new(f64::from(x), f64::from(y));
                clicks.push(hit::hit_test(d, p, HitOptions::default()).map(|h| h.ancestry));
            }
        }
        (clicks, hit::marquee(d, Rect::new(0.0, 0.0, 400.0, 400.0), None, false))
    }

    /// [`hits`] with no measurements kept from earlier hit tests.
    fn fresh_hits(d: &Document) -> (Vec<Option<Vec<NodeId>>>, Vec<NodeId>) {
        KEPT.with_borrow_mut(Vec::clear);
        hits(d)
    }

    /// A bar in a panel with or without 9-slice guides, in a holder whose instance at (50, 50) is
    /// scaled 2 times across. With the guides, the bar draws from x 30 to 210 and y 90 to 110; without
    /// them, from x 70 to 190, inside the panel's frame from x 50 to 250 and y 50 to 150.
    fn sliced_holder(guides: bool) -> Document {
        let mut d = Document::new(400.0, 400.0);
        let bar = rect(&mut d, Rect::new(10.0, 40.0, 70.0, 60.0), 0.0);
        symbol(&mut d, "Bar", vec![bar]);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        let inner = instance(&mut d, "Bar", Affine::IDENTITY);
        symbol(&mut d, "Panel", vec![frame, inner]);
        if guides {
            d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        }
        let panel = instance(&mut d, "Panel", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![panel]);
        let layer = d.layers.first().map(|l| l.id);
        let holder = instance(&mut d, "Holder", Affine::translate((50.0, 50.0)) * Affine::scale_non_uniform(2.0, 1.0));
        d.insert(layer, usize::MAX, holder).unwrap();
        d
    }

    #[test]
    fn hit_tests_follow_new_9_slice_guides_and_symbol_sizes() {
        use crate::hit::{self, HitOptions};
        let mut d = sliced_holder(false);
        // Left of the frame, where only the bar placed through the guides draws.
        let left = Point::new(40.0, 100.0);
        assert!(hit::hit_test(&d, left, HitOptions::default()).is_none());
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        assert!(hit::hit_test(&d, left, HitOptions::default()).is_some(), "the bar placed through the guides is hit");
        assert_eq!(hits(&d), fresh_hits(&d));
        let before = hits(&d);
        d.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Panel": [200.0, 100.0] }));
        let after = hits(&d);
        assert_ne!(after, before, "the size moves the guides");
        assert_eq!(after, fresh_hits(&d));
    }

    #[test]
    fn hit_tests_measure_symbols_holding_9_slice_instances_on_each_call() {
        use crate::hit::{self, HitOptions};
        let d = sliced_holder(true);
        let left = Point::new(40.0, 100.0);
        assert!(hit::hit_test(&d, left, HitOptions::default()).is_some());
        // The holder's art holds an instance of a symbol with guides; the panel's art holds none.
        KEPT.with_borrow(|k| {
            let measured = &k[0].measured;
            assert!(measured.contains_key("Panel") && !measured.contains_key("Holder"), "{:?}", measured.keys());
        });
        let again = art_boxes_measured(|| assert!(hit::hit_test(&d, left, HitOptions::default()).is_some()));
        assert!(again > 0, "the holder's art box measured again");
    }

    #[test]
    fn kept_measurements_depend_on_the_inputs_of_clipping_path_effects() {
        let d = ten_symbols();
        let key = KeptKey::of(&d, ((0, false), None));
        assert!(key.is_of(&d, ((0, false), None)));
        assert!(!key.is_of(&d, ((1, false), None)), "live inputs changed");
        assert!(!key.is_of(&d, ((0, true), None)), "a clip region registered");
    }

    #[test]
    fn kept_measurements_depend_on_what_envelopes_measure_type_by() {
        let d = ten_symbols();
        let key = KeptKey::of(&d, ((0, false), None));
        assert!(!key.is_of(&d, ((0, false), Some(0))), "a type measure registered");
        let key = KeptKey::of(&d, ((0, false), Some(0)));
        assert!(key.is_of(&d, ((0, false), Some(0))));
        assert!(!key.is_of(&d, ((0, false), Some(1))), "the fonts changed");
        assert!(!key.same(&KeptKey::of(&d, ((0, false), Some(1)))));
    }

    /// Strokes on objects keep their weight where a symbol's natural size shrinks its art, and reach
    /// past the room type gives the graphic. Strokes on characters and in the inline graphics of
    /// the art's own type shrink with it, and do not.
    #[test]
    fn only_strokes_on_objects_reach_past_the_room_of_an_inline_graphic() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        let sizes = ["Square", "Letter", "Nested", "Holder"].map(|name| (name.to_string(), serde_json::json!([4.0, 4.0])));
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::Value::Object(sizes.into_iter().collect()));
        // Type that draws the art of `name` at its natural size.
        let showing = |d: &Document, name: &str| {
            let bounds = d.symbol_art_bounds(name);
            let style = CharStyle { size: bounds.unwrap().height(), ..Default::default() };
            let mut t = TextObject::point(Point::ZERO, "", style.clone());
            t.runs = vec![TextRun::inline(InlineArt { bounds, ..InlineArt::new(name) }, style)];
            t
        };
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let stroked = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 6.0, ..Default::default() };
        let letter = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "A", stroked))));
        symbol(&mut d, "Letter", vec![letter]);
        let nested = Node::new(d.alloc_id(), NodeKind::Text(Box::new(showing(&d, "Square"))));
        symbol(&mut d, "Nested", vec![nested]);
        let holder = instance(&mut d, "Square", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![holder]);
        let boxes = d.symbol_boxes();
        // The 3 pt outside the path is 0.6 pt in the art's box at the natural size. The instance in
        // "Holder" keeps its 6 pt stroke at every size: at half the size, it draws a 2 pt square 8 pt
        // wide in a room of 2.6 pt.
        for (name, wants) in [("Square", [2.4, 7.2, 1.2]), ("Holder", [2.4, 1.2, 2.7]), ("Letter", [0.0; 3]), ("Nested", [0.0; 3])] {
            for (scale, want) in [1.0, 3.0, 0.5].into_iter().zip(wants) {
                let mut turned = showing(&d, name);
                turned.xf = Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(scale);
                let got = boxes.inline_outset(&turned);
                assert!((got - want).abs() < 1e-6, "{name} at {scale} times the size: {got}");
            }
        }
        // Copies of the type turn it and shrink it.
        for name in ["Square", "Holder"] {
            let reach = boxes.inline_reach(&showing(&d, name));
            for (angle, scale) in [(0.0, 1.0), (0.0, 0.5), (0.5, 0.5), (std::f64::consts::FRAC_PI_4, 1.0), (std::f64::consts::FRAC_PI_4, 0.1)] {
                let mut copy = showing(&d, name);
                copy.xf = Affine::rotate(angle) * Affine::scale(scale);
                let got = boxes.inline_outset(&copy);
                assert!(got <= reach + 1e-6, "{name} turned by {angle} at {scale} times the size: {got} past {reach}");
            }
        }
    }

    /// The reach that estimated boxes of symbol instances grow by holds the strokes of the inline
    /// graphics in the art's type when an instance turns it.
    #[test]
    fn a_turned_instance_has_room_for_the_strokes_of_inline_graphics_in_its_type() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0] }));
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let style = CharStyle { size: 5.2, ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt { bounds: d.symbol_art_bounds("Square"), ..InlineArt::new("Square") }, style)];
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        symbol(&mut d, "Card", vec![text]);
        let reach = d.symbol_boxes().art("Card").unwrap().placed_reach(1.0, 1.0);
        assert!(reach >= 2.4 * std::f64::consts::SQRT_2 - 1e-6, "{reach}");
    }

    /// The letters of [`type_symbol`] in its text space.
    const LETTERS: Rect = Rect::new(4.0, -20.0, 60.0, 16.0);

    /// A symbol "Type" of area type 200 wide and 100 high, whose letters start `up` above its frame
    /// and are drawn at [`LETTERS`] when `up` is 20.
    fn type_symbol(d: &mut Document, up: f64) {
        let mut t = crate::TextObject::point(Point::ZERO, "Tall", Default::default());
        t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)) };
        let lines = Rect::new(0.0, -up, 80.0, 40.0 - up);
        t.cached_bounds = Some(lines);
        t.cached_ink = Some((lines, Some(LETTERS + craft_geom::Vec2::new(0.0, 20.0 - up))));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        symbol(d, "Type", vec![text]);
    }

    /// The letters of the type in the art that instance `n` shows, where the canvas draws them.
    fn drawn_letters(d: &Document, n: &Node) -> Rect {
        match &n.kind {
            NodeKind::Text(t) => t.xf.transform_rect_bbox(t.letters_box().unwrap()),
            NodeKind::SymbolInstance { symbol, xf } => {
                let art = d.symbol_boxes().symbol_art(symbol).cloned().unwrap();
                let placed = d.place_symbol_art(symbol, &art, *xf).unwrap();
                let shown = |c: &&Arc<Node>| matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. });
                drawn_letters(d, placed.children().unwrap().iter().find(shown).unwrap())
            }
            _ => panic!("neither type nor an instance"),
        }
    }

    /// The reach of an instance holds the letters above the frame of the type in its art where the
    /// instance draws them: moved, turned, enlarged and in the art of another symbol. Its visual box
    /// does not take them in, and letters inside the frame leave the reach as it is.
    #[test]
    fn the_reach_of_an_instance_holds_the_letters_outside_the_frames_in_its_art() {
        let mut d = Document::new(400.0, 400.0);
        type_symbol(&mut d, 20.0);
        let large = Affine::translate((5.0, 9.0)) * Affine::scale(3.0);
        let inner = instance(&mut d, "Type", large);
        symbol(&mut d, "Outer", vec![inner]);
        let (moved, turned) = (Affine::translate((50.0, 60.0)), Affine::rotate(1.0));
        for (name, xf) in [("Type", moved), ("Type", turned), ("Type", large), ("Outer", moved), ("Outer", turned)] {
            let n = instance(&mut d, name, xf);
            let letters = drawn_letters(&d, &n);
            let boxes = d.symbol_boxes();
            let reach = n.reach_bounds_with(&boxes).unwrap();
            assert!(holds(reach, letters), "{name} by {xf:?}: {reach:?} holds {letters:?}");
            assert!(!holds(n.visual_bounds_with(&boxes).unwrap(), letters), "setup: {name} by {xf:?} shows letters outside its box");
        }

        let mut d = Document::new(400.0, 400.0);
        type_symbol(&mut d, 0.0);
        let n = instance(&mut d, "Type", moved);
        assert_eq!(n.reach_bounds_with(&d.symbol_boxes()), n.visual_bounds_with(&d.symbol_boxes()), "letters inside the frame");
    }

    /// 9-slice guides stretch the cell between them more than the instance's scale, and those of an
    /// instance in the art stretch by the scales of both instances together: the reach holds the
    /// letters there too.
    #[test]
    fn the_reach_of_an_instance_holds_letters_that_its_guides_stretch() {
        let mut d = Document::new(400.0, 400.0);
        guided_type_symbols(&mut d);
        for name in ["Type", "Outer"] {
            let n = instance(&mut d, name, Affine::scale(3.0));
            let letters = drawn_letters(&d, &n);
            assert!(letters.y0 < -390.0, "setup: the cell between the guides is 5 times as high: {letters:?}");
            let reach = n.reach_bounds_with(&d.symbol_boxes()).unwrap();
            assert!(holds(reach, letters), "{name}: {reach:?} holds {letters:?}");
        }
    }

    /// A symbol "Type" of [`type_symbol`] whose frame fills the cell between its 9-slice guides, half
    /// as wide and high as its art, and a symbol "Outer" that shows it.
    fn guided_type_symbols(d: &mut Document) {
        type_symbol(d, 60.0);
        let back = Arc::new(rect(d, Rect::new(-100.0, -50.0, 300.0, 150.0), 0.0));
        Arc::make_mut(&mut d.symbols[0].art).children_mut().unwrap().insert(0, back);
        d.set_symbol_nine_slice("Type", Some(crate::SymbolNineSlice::default()));
        let inner = instance(d, "Type", Affine::IDENTITY);
        symbol(d, "Outer", vec![inner]);
    }

    /// An unclipped Repeater that draws `source` in a cell of its own size at `content` percent.
    fn enlarging_repeater(d: &mut Document, source: Node, content: f64) -> Node {
        let boundary = rect(d, Rect::new(0.0, 0.0, 20.0, 20.0), 0.0);
        let mut spec = crate::RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.content, grid.clipped) = (content, false);
        Node::new(d.alloc_id(), NodeKind::Repeat(spec))
    }

    /// The reach of an unclipped Repeater holds the letters of its enlarged copies where the guides of
    /// their symbols stretch them more than the copies: those of an instance, of an instance in the
    /// art of another symbol, and of a Repeater in a Repeater.
    #[test]
    fn the_reach_of_a_repeater_holds_letters_that_guides_stretch_in_its_copies() {
        fn letters_of_copies(d: &Document, repeat: &Node) -> Vec<Rect> {
            let NodeKind::Repeat(spec) = &repeat.kind else { panic!("a Repeat") };
            let copies = spec.expand(Some(d));
            let art = copies.iter().flat_map(|copy| copy.children().unwrap());
            art.flat_map(|n| if matches!(n.kind, NodeKind::Repeat(_)) { letters_of_copies(d, n) } else { vec![drawn_letters(d, n)] }).collect()
        }
        let mut d = Document::new(400.0, 400.0);
        guided_type_symbols(&mut d);
        let source = instance(&mut d, "Type", Affine::IDENTITY);
        let direct = enlarging_repeater(&mut d, source.clone(), 300.0);
        let outer = instance(&mut d, "Outer", Affine::IDENTITY);
        let in_symbol = enlarging_repeater(&mut d, outer, 300.0);
        let inner = enlarging_repeater(&mut d, source, 150.0);
        let nested = enlarging_repeater(&mut d, inner, 200.0);
        for (repeat, what) in [(direct, "an instance"), (in_symbol, "in another symbol"), (nested, "in a nested Repeater")] {
            let letters = letters_of_copies(&d, &repeat);
            assert!(letters.iter().any(|l| l.height() > 4.5 * LETTERS.height()), "setup, {what}: more than 3 times as high: {letters:?}");
            let reach = repeat.reach_bounds_with(&d.symbol_boxes()).unwrap();
            assert!(letters.iter().all(|l| holds(reach, *l)), "{what}: {reach:?} holds {letters:?}");
        }
    }

    /// The character strokes in an enlarged copy of an instance reach as far as those of an instance
    /// that is as large, which its guides stretch more.
    #[test]
    fn the_character_strokes_of_a_repeaters_copies_reach_as_far_as_guides_stretch_them() {
        let mut d = Document::new(400.0, 400.0);
        guided_type_symbols(&mut d);
        let art = Arc::make_mut(&mut d.symbols[0].art);
        let NodeKind::Text(t) = &mut Arc::make_mut(&mut art.children_mut().unwrap()[1]).kind else { panic!("type") };
        (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::BLACK), 10.0);
        let source = instance(&mut d, "Type", Affine::IDENTITY);
        let repeat = enlarging_repeater(&mut d, source.clone(), 300.0);
        let large = instance(&mut d, "Type", Affine::scale(3.0));
        let boxes = d.symbol_boxes();
        let reach = |n: &Node| crate::live::max_char_reach(n, &boxes);
        assert!(reach(&large) > 3.5 * reach(&source) && reach(&source) > 0.0, "setup: the guides stretch the strokes more than 3 times");
        assert!((reach(&repeat) - reach(&large)).abs() < 1e-6, "{} {}", reach(&repeat), reach(&large));
    }

    /// A stroke that an override paints on the letters can take them out of the frame.
    #[test]
    fn the_reach_of_an_instance_holds_the_strokes_its_overrides_paint_on_letters() {
        let mut d = Document::new(400.0, 400.0);
        type_symbol(&mut d, 0.0);
        let art = Arc::make_mut(&mut d.symbols[0].art);
        let type_ = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
        let NodeKind::Text(t) = &mut type_.kind else { panic!("type") };
        t.runs[0].style.stroke_width = 40.0;
        t.runs[0].style.stroke = Paint::None;
        let plain = instance(&mut d, "Type", Affine::scale(2.0));
        let mut stroked = plain.clone();
        stroked.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let boxes = d.symbol_boxes();
        assert!(!boxes.letters_leave(&plain) && boxes.letters_leave(&stroked));
        assert_eq!(plain.letters_past_bounds(Some(&boxes)), 0.0);
        // The letters start at the top of the frame, and half of the stroke is above them.
        let top = stroked.reach_bounds_with(&boxes).unwrap().y0;
        assert!(top <= -40.0, "{top}");

        // An instance draws the root of its art even when that is hidden.
        let root = hidden((*d.symbols[0].art.children().unwrap()[0]).clone());
        d.symbols[0].art = Arc::new(root);
        stroked.extras_mut().symbol_overrides[0].path.clear();
        let boxes = d.symbol_boxes();
        assert!(boxes.letters_leave(&stroked) && stroked.reach_bounds_with(&boxes).unwrap().y0 <= -40.0, "hidden root");
    }

    /// Whether letters leave their frame does not depend on how the type is turned, though the upright
    /// box of a turned frame can hold them. They can cross a slanted edge of a frame inside its box.
    #[test]
    fn letters_leave_a_turned_frame_whose_upright_box_holds_them() {
        let mut d = Document::new(400.0, 400.0);
        type_symbol(&mut d, 20.0);
        let type_ = d.symbols[0].art.children().unwrap()[0].clone();
        let mut turned = (*type_).clone();
        turned.transform(Affine::rotate(std::f64::consts::FRAC_PI_4), false);
        let text = |n: &Node| if let NodeKind::Text(t) = &n.kind { t.letters_leave_frame() } else { false };
        assert!(text(&type_) && text(&turned));
        d.symbols.clear();
        type_symbol(&mut d, 0.0);
        let mut inside = (*d.symbols[0].art.children().unwrap()[0]).clone();
        assert!(!text(&inside), "letters inside the frame");
        // The same box cut along its diagonal, which leaves the letters at its top left outside.
        let corners = [Point::new(200.0, 0.0), Point::new(200.0, 100.0), Point::new(0.0, 100.0)];
        let NodeKind::Text(t) = &mut inside.kind else { panic!("type") };
        t.kind = crate::TextKind::Area { frame: craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true)) };
        assert!(text(&inside), "letters past the slanted edge");
    }

    /// Letters in the art of an instance in perspective are left out, as those of type in perspective
    /// are.
    #[test]
    fn the_reach_of_an_instance_in_perspective_leaves_the_letters_out() {
        let mut d = Document::new(400.0, 400.0);
        type_symbol(&mut d, 20.0);
        let mut n = instance(&mut d, "Type", Affine::IDENTITY);
        let boxes = d.symbol_boxes();
        assert!(boxes.letters_leave(&n) && n.letters_past_bounds(Some(&boxes)) >= 20.0, "setup: letters outside the frame");
        let projection = Some(craft_geom::Homography::from_affine(Affine::IDENTITY).to_array());
        n.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment { projection, ..crate::PerspectiveAttachment::new("left", 0.0) }));
        assert!(!boxes.letters_leave(&n));
        assert_eq!(n.letters_past_bounds(Some(&boxes)), 0.0);
        assert_eq!(n.reach_bounds_with(&boxes), n.visual_bounds_with(&boxes));
    }

    /// An instance whose override shows a group has room for the letters in the whole art once the
    /// measuring work has run out, since the group is then not looked at.
    #[test]
    fn an_estimate_of_the_groups_an_override_shows_has_room_for_letters() {
        let mut d = Document::new(400.0, 400.0);
        type_symbol(&mut d, 20.0);
        let type_ = hidden((*d.symbols[0].art.children().unwrap()[0]).clone());
        let frame = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(frame), Appearance::basic(Paint::None, Paint::None, 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(type_)], clip: true });
        let shown = rect(&mut d, frame, 0.0);
        symbol(&mut d, "Masked type", vec![shown, clip]);
        let plain = instance(&mut d, "Masked type", Affine::scale(2.0));
        let mut painted = plain.clone();
        painted.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let boxes = d.symbol_boxes();
        assert_eq!(plain.letters_past_bounds(Some(&boxes)), 0.0, "hidden type");
        boxes.geometric_work.set(Some(0));
        assert!(painted.letters_past_bounds(Some(&boxes)) >= 40.0, "twice the 20 pt the letters stand out");
        assert!(boxes.letters_leave(&painted));
    }

    /// Type stretched unevenly squeezes the room of a graphic, stroke included, where the stroke
    /// keeps an even width: art without a recorded size reaches past it too.
    #[test]
    fn the_strokes_of_an_inline_graphic_reach_past_its_room_in_squeezed_type() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let style = CharStyle { size: 26.0, ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt { bounds: d.symbol_art_bounds("Square"), ..InlineArt::new("Square") }, style)];
        t.xf = Affine::scale_non_uniform(4.0, 0.25);
        // The room is 6.5 pt high, and the 5 pt square with its 6 pt stroke 11 pt.
        let got = d.symbol_boxes().inline_outset(&t);
        assert!((got - 2.25).abs() < 1e-6, "{got}");
        // Turned an eighth by its path, the squeezed graphic's corners are farther out still.
        t.xf = Affine::IDENTITY;
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0] }));
        t.runs[0].style.size = 5.2;
        t.runs[0].inline.as_mut().unwrap().bounds = d.symbol_art_bounds("Square");
        let line = craft_geom::shapes::line((0.0, 0.0).into(), (100.0, 100.0).into());
        t.kind = crate::TextKind::OnPath { path: line, start: 0.0, end: None };
        let got = d.symbol_boxes().inline_outset(&t);
        assert!(got >= 2.4 * std::f64::consts::SQRT_2 - 1e-6, "{got}");
        // A slanted room five times as large holds the sides of a stroke that does not grow, and not
        // its corners, which reach 2 pt past it.
        let holder = instance(&mut d, "Square", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![holder]);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0], "Holder": [4.0, 4.0] }));
        t.runs[0].inline = Some(InlineArt { bounds: d.symbol_art_bounds("Holder"), ..InlineArt::new("Holder") });
        t.path_effect = crate::PathEffect::Skew;
        t.xf = Affine::scale(5.0);
        let got = d.symbol_boxes().inline_outset(&t);
        assert!(got >= 2.0, "{got}");
    }

    /// A Repeat of an instance in the art of an inline graphic is measured by the art the instance
    /// shows, wherever that is in symbol space: without strokes, nothing reaches past the room.
    #[test]
    fn unstroked_instances_in_a_repeat_do_not_reach_past_the_room_of_an_inline_graphic() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        let leaf = rect(&mut d, Rect::new(100.0, 100.0, 110.0, 110.0), 0.0);
        symbol(&mut d, "Leaf", vec![leaf]);
        let source = instance(&mut d, "Leaf", Affine::IDENTITY);
        let row = crate::pattern::RepeatSpec::grid(vec![Arc::new(source)], 20.0, 20.0);
        let row = Node::new(d.alloc_id(), NodeKind::Repeat(row));
        symbol(&mut d, "Row", vec![row]);
        let bounds = d.symbol_art_bounds("Row");
        let style = CharStyle { size: bounds.unwrap().height(), ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt { bounds, ..InlineArt::new("Row") }, style)];
        let got = d.symbol_boxes().inline_outset(&t);
        assert!(got < 1e-6, "{got}");
    }

    /// Dynamic Text and Shrink Text to Fit draw type at another size than the stored one, and its
    /// inline graphics with it: they are measured as in type stored at the drawn size.
    #[test]
    fn inline_graphics_are_measured_at_the_fitted_size_of_their_type() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0], "Holder": [4.0, 4.0] }));
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let holder = instance(&mut d, "Square", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![holder]);
        let line = shapes::line(Point::ZERO, Point::new(100.0, 0.0));
        let boxes = d.symbol_boxes();
        // The strokes in "Square" grow with the type and reach farthest in enlarged type. The
        // instance in "Holder" keeps its stroke, which reaches farthest in shrunk type.
        for (name, fit) in [("Square", 3.0), ("Holder", 0.5)] {
            let bounds = d.symbol_art_bounds(name);
            let stored_at = |fit: f64| {
                let style = CharStyle { size: bounds.unwrap().height() * fit, ..Default::default() };
                let mut t = TextObject::point(Point::ZERO, "", style.clone());
                t.runs = vec![TextRun::inline(InlineArt { bounds, ..InlineArt::new(name) }, style)];
                t.kind = crate::TextKind::OnPath { path: line.clone(), start: 0.0, end: None };
                t.cached_bounds = Some(Rect::new(0.0, -10.0, 100.0, 0.0));
                t
            };
            let (unfitted, want) = (boxes.inline_outset(&stored_at(1.0)), boxes.inline_outset(&stored_at(fit)));
            assert!(want > unfitted + 0.1, "{name}: {want} past {unfitted}");
            let mut fitted = stored_at(1.0);
            fitted.cache_fit(fit);
            let got = boxes.inline_outset(&fitted);
            assert!((got - want).abs() < 1e-6, "{name} drawn at {fit} times its size: {got}, not {want}");
            // A fit kept with other bounds is another layout's.
            fitted.cached_bounds = Some(Rect::new(0.0, -20.0, 100.0, 0.0));
            assert_eq!(boxes.inline_outset(&fitted), unfitted, "{name}");
        }
    }

    /// Nested art too large to expand in an inline graphic counts with its strokes, as expanded art
    /// does. The strokes in the inline graphics of the nested art's own type are left out either way.
    #[test]
    fn nested_art_too_large_to_expand_in_an_inline_graphic_counts_with_its_strokes() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0], "Holder": [4.0, 4.0] }));
        let showing = |name: &str, bounds: Rect| {
            let style = CharStyle { size: bounds.height(), ..Default::default() };
            let mut t = TextObject::point(Point::ZERO, "", style.clone());
            t.runs = vec![TextRun::inline(InlineArt { bounds: Some(bounds), ..InlineArt::new(name) }, style)];
            t
        };
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let holder = instance(&mut d, "Square", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![holder]);
        let letter = showing("Square", d.symbol_art_bounds("Square").unwrap());
        let letter = Node::new(d.alloc_id(), NodeKind::Text(Box::new(letter)));
        symbol(&mut d, "Letter", vec![letter]);
        let card = instance(&mut d, "Letter", Affine::IDENTITY);
        symbol(&mut d, "Card", vec![card]);
        let unexpanded = SymbolBoxes { inline_most: 0, ..d.symbol_boxes() };
        // The room of "Card" is smaller than its type, so that something reaches past it.
        for (name, room) in [("Holder", d.symbol_art_bounds("Holder").unwrap()), ("Card", Rect::new(-1.0, -1.0, 1.0, 1.0))] {
            let t = showing(name, room);
            let want = d.symbol_boxes().inline_outset(&t);
            assert!(want > 1.0, "{name}: {want}");
            let got = unexpanded.inline_outset(&t);
            assert!((got - want).abs() < 1e-6, "{name}: {got}, expanded {want}");
        }
        // A turned disk without strokes stays in its room.
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let disk = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), look);
        symbol(&mut d, "Disk", vec![disk]);
        let turned = instance(&mut d, "Disk", Affine::rotate(std::f64::consts::FRAC_PI_4));
        symbol(&mut d, "Turned", vec![turned]);
        let t = showing("Turned", d.symbol_art_bounds("Turned").unwrap());
        let got = SymbolBoxes { inline_most: 0, ..d.symbol_boxes() }.inline_outset(&t);
        assert!(got < 1e-6, "{got}");
    }

    /// An envelope bends the letters of its type and leaves the inline graphics out, so their strokes
    /// add nothing to its box.
    #[test]
    fn an_envelope_has_no_room_for_the_inline_graphics_it_leaves_out() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0] }));
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let style = CharStyle { size: 52.0, ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt { bounds: d.symbol_art_bounds("Square"), ..InlineArt::new("Square") }, style)];
        let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
        let boxes = d.symbol_boxes();
        let outset = crate::live::max_outset(std::slice::from_ref(&text), Some(&boxes));
        assert!((outset - 24.0).abs() < 1e-6, "{outset}");
        // The copies of a grid lie as their source does, and those of a Radial Repeat at every angle.
        let repeat = |spec| crate::live::max_outset(&[Arc::new(Node::new(crate::NodeId(90), NodeKind::Repeat(spec)))], Some(&boxes));
        let grid = repeat(crate::pattern::RepeatSpec::grid(vec![text.clone()], 5.0, 5.0));
        assert!((grid - 24.0).abs() < 1e-6, "{grid}");
        let radial = repeat(crate::pattern::RepeatSpec::radial(vec![text.clone()], 8, Some(100.0)));
        assert!(radial >= 24.0 * std::f64::consts::SQRT_2 - 1e-6, "{radial}");
        assert_eq!(crate::live::max_outset_enveloped(&[text], Some(&boxes)), 0.0);
    }

    /// A stroke in an inline graphic reaches past the graphic's room by what the symbol's natural
    /// size shrinks it by, so measurements made at one natural size are not used at another.
    #[test]
    fn kept_measurements_depend_on_the_natural_sizes_of_symbols() {
        let mut d = ten_symbols();
        let inputs = ((0, false), None);
        let key = KeptKey::of(&d, inputs);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "S 0": [4.0, 4.0] }));
        assert!(!key.is_of(&d, inputs), "a natural size was recorded");
        let key = KeptKey::of(&d, inputs);
        assert!(key.is_of(&d, inputs));
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "S 0": [8.0, 8.0] }));
        assert!(!key.is_of(&d, inputs), "the natural size changed");
    }

    #[test]
    fn kept_measurements_depend_on_pattern_tiles_and_open_fills() {
        let mut d = ten_symbols();
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        d.patterns.push(crate::PatternDef::new("Fill", vec![Arc::new(tile)]));
        let inputs = ((0, false), None);
        // Only 9-slice guides place art by what a pattern draws.
        let unguided = KeptKey::of(&d, inputs);
        let mut empty = d.clone();
        empty.pattern_mut("Fill").unwrap().art.clear();
        assert!(unguided.patterns.is_empty() && unguided.is_of(&empty, inputs), "no guides");
        d.set_symbol_nine_slice("S 0", Some(crate::SymbolNineSlice::default()));
        let key = KeptKey::of(&d, inputs);
        assert!(key.is_of(&d, inputs));
        assert!(key.is_of(&d.clone(), inputs));

        let mut replaced = d.clone();
        let tile = rect(&mut replaced, Rect::new(0.0, 0.0, 20.0, 10.0), 0.0);
        replaced.pattern_mut("Fill").unwrap().art = vec![Arc::new(tile)];
        assert!(!key.is_of(&replaced, inputs), "the tile art was replaced");
        assert!(!key.same(&KeptKey::of(&replaced, inputs)), "the keys describe different tiles");

        let mut changed = d.clone();
        Arc::make_mut(&mut changed.pattern_mut("Fill").unwrap().art[0]).name = Some("Renamed tile member".into());
        assert!(!key.is_of(&changed, inputs), "a tile member changed");

        let mut added = d.clone();
        let tile = Arc::clone(&d.pattern("Fill").unwrap().art[0]);
        added.patterns.push(crate::PatternDef::new("Added", vec![tile]));
        assert!(!key.is_of(&added, inputs), "a pattern was added");

        d.setup.dont_fill_open_paths = true;
        assert!(!key.is_of(&d, inputs), "the open fill setting changed");
    }

    /// The art of an inline graphic can take long to measure, so hit tests measure it at one size
    /// once, and again after a symbol's art changes.
    #[test]
    fn measured_inline_graphics_are_kept_until_the_symbols_change() {
        use crate::{CharStyle, InlineArt, TextObject, TextRun};
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Square": [4.0, 4.0] }));
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 6.0);
        symbol(&mut d, "Square", vec![square]);
        let style = CharStyle { size: 52.0, ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt { bounds: d.symbol_art_bounds("Square"), ..InlineArt::new("Square") }, style)];
        KEPT.with_borrow_mut(Vec::clear);
        let outset = d.kept_symbol_boxes().inline_outset(&t);
        assert!((outset - 24.0).abs() < 1e-6, "{outset}");
        let next = d.kept_symbol_boxes();
        assert_eq!(next.inline_drawn.borrow().len(), 1, "the next boxes start with the measurement");
        assert_eq!(next.inline_outset(&t), outset);
        // Full boxes would take no other size, so the next ones start empty.
        for i in 0..MAX_MEASURED_PLACEMENTS {
            next.inline_drawn.borrow_mut().insert((format!("Other {i}"), [0; 4]), None);
        }
        drop(next);
        let after_full = d.kept_symbol_boxes();
        assert!(after_full.inline_drawn.borrow().is_empty(), "a full map is not kept");
        assert_eq!(after_full.inline_outset(&t), outset);
        drop(after_full);
        // Without its stroke, the art stays in its room.
        d.symbols[0].art = Arc::new(rect(&mut d, Rect::new(-1.0, -1.0, 1.0, 1.0), 0.0));
        assert_eq!(d.kept_symbol_boxes().inline_outset(&t), 0.0);
    }

    #[test]
    fn hit_tests_with_a_locked_artboard_measure_each_symbols_art_once() {
        use crate::hit::{self, HitOptions};
        let mut d = ten_symbols();
        d.artboards[0].locked = true;
        let clicks = || {
            for i in 0..10 {
                let p = Point::new(40.0 * f64::from(i) + 20.0, 20.0);
                assert!(hit::hit_test(&d, p, HitOptions::default()).is_none(), "instance {i} is on the locked artboard");
                assert!(hit::objects_at(&d, p, HitOptions::default(), None).is_empty());
            }
        };
        assert!(art_boxes_measured(clicks) >= 10, "each symbol's art box measured");
        assert_eq!(art_boxes_measured(clicks), 0, "art boxes measured again");
        // A marquee passes over the objects on a locked artboard without measuring them itself: only
        // its locks measure their art.
        let mut d = ten_symbols();
        d.artboards[0].locked = true;
        let marquee = || assert!(hit::marquee(&d, Rect::new(0.0, 0.0, 400.0, 100.0), None, false).is_empty());
        assert_eq!(art_boxes_measured(marquee), 10, "each symbol's art box measured once");
        assert_eq!(art_boxes_measured(marquee), 0, "art boxes measured again");
    }

    #[test]
    fn hit_tests_hold_no_symbol_art() {
        use crate::hit::{self, HitOptions};
        let d = ten_symbols();
        drop(hit::hit_test(&d, Point::new(20.0, 20.0), HitOptions::default()));
        assert!(KEPT.with_borrow(|k| !k.is_empty()));
        assert_eq!(d.symbols.len(), 10);
        assert!(d.symbols.iter().all(|s| Arc::strong_count(&s.art) == 1), "only the document holds the symbols' art");
    }

    #[test]
    fn hit_tests_keep_the_measurements_of_two_sets_of_symbols() {
        use crate::hit::{self, HitOptions};
        let docs = [ten_symbols(), ten_symbols(), ten_symbols()];
        let p = Point::new(20.0, 20.0);
        for d in &docs {
            drop(hit::hit_test(d, p, HitOptions::default()));
        }
        assert_eq!(KEPT.with_borrow(Vec::len), KEPT_SETS);
        // The last two are kept, the first is measured again.
        let kept = art_boxes_measured(|| docs[1..].iter().for_each(|d| drop(hit::hit_test(d, p, HitOptions::default()))));
        assert_eq!(kept, 0);
        let first = art_boxes_measured(|| drop(hit::hit_test(&docs[0], p, HitOptions::default())));
        assert!(first > 0);
    }

    /// Whether the sides of `a` and `b` are within 1e-6 of each other.
    fn near(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6)
    }

    /// `n`, hidden.
    fn hidden(mut n: Node) -> Node {
        n.visible = false;
        n
    }

    #[test]
    fn instances_are_measured_without_the_hidden_objects_of_their_art() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 2.0);
        let far = hidden(rect(&mut d, Rect::new(30.0, 0.0, 40.0, 10.0), 2.0));
        let below = hidden(rect(&mut d, Rect::new(0.0, 30.0, 10.0, 40.0), 0.0));
        let nested = Node::group(d.alloc_id(), vec![Arc::new(below)]);
        symbol(&mut d, "Partly hidden", vec![shown.clone(), far, nested]);
        symbol(&mut d, "Shown", vec![shown]);
        // The 9-slice guides still cut the whole art.
        let frame = d.symbol_boxes().art_bounds("Partly hidden").unwrap();
        assert!(near(frame, Rect::new(0.0, 0.0, 40.0, 40.0)), "{frame:?}");
        for xf in [Affine::translate((100.0, 50.0)), Affine::translate((100.0, 50.0)) * Affine::rotate(0.5) * Affine::scale(2.0)] {
            let partly = instance(&mut d, "Partly hidden", xf);
            let only = instance(&mut d, "Shown", xf);
            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick()] {
                let (g, expected) = (partly.geometric_bounds_with(&boxes).unwrap(), only.geometric_bounds_with(&boxes).unwrap());
                assert!(near(g, expected), "{xf:?}: geometric {g:?}, drawn {expected:?}");
                let (v, expected) = (partly.visual_bounds_with(&boxes).unwrap(), only.visual_bounds_with(&boxes).unwrap());
                assert!(near(v, expected), "{xf:?}: visual {v:?}, drawn {expected:?}");
            }
        }
    }

    #[test]
    fn a_symbol_with_only_hidden_objects_keeps_its_art_box() {
        let mut d = Document::new(200.0, 200.0);
        let art = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Hidden", vec![art]);
        let n = instance(&mut d, "Hidden", Affine::translate((10.0, 10.0)));
        let b = n.geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(b, Rect::new(10.0, 10.0, 50.0, 20.0)), "{b:?}");
    }

    #[test]
    fn a_rotated_symbol_with_only_hidden_objects_keeps_its_outline_bounds() {
        let mut d = Document::new(200.0, 200.0);
        let points = [Point::ZERO, Point::new(100.0, 100.0), Point::new(99.0, 100.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let sliver = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        symbol(&mut d, "Hidden sliver", vec![hidden(sliver)]);
        let turn = Affine::rotate(-std::f64::consts::FRAC_PI_4);
        let placed = instance(&mut d, "Hidden sliver", turn);
        let bounds = placed.geometric_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap();
        assert!(bounds.height() < 5.0 && bounds.width() > 100.0, "{bounds:?}");
    }

    #[test]
    fn a_hidden_clipping_path_in_symbol_art_still_bounds_the_instance() {
        let mut d = Document::new(200.0, 200.0);
        let mask = hidden(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let content = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), 0.0);
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        symbol(&mut d, "Clipped", vec![clip]);
        let n = instance(&mut d, "Clipped", Affine::IDENTITY);
        let b = n.geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(b, Rect::new(0.0, 0.0, 10.0, 10.0)), "{b:?}");
    }

    #[test]
    fn a_clip_group_without_drawn_art_does_not_widen_the_instance_box() {
        let mut d = Document::new(200.0, 200.0);
        let shown = Rect::new(0.0, 0.0, 10.0, 10.0);
        let far = Rect::new(100.0, 0.0, 110.0, 10.0);
        for (name, paint, expected) in [("Empty clip", Paint::None, shown), ("Painted clip", Paint::solid(Color::BLACK), shown.union(far))] {
            let rect_shown = rect(&mut d, shown, 0.0);
            let mask = Node::path(d.alloc_id(), shapes::rectangle(far), Appearance::basic(paint, Paint::None, 0.0));
            let content = hidden(rect(&mut d, far, 0.0));
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
            symbol(&mut d, name, vec![rect_shown, clip]);
            let n = instance(&mut d, name, Affine::IDENTITY);
            let boxes = d.symbol_boxes();
            let (g, v) = (n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap());
            assert!(near(g, expected) && near(v, expected), "{name}: geometric {g:?}, visual {v:?}, drawn {expected:?}");
        }
    }

    #[test]
    fn a_clip_group_without_drawn_art_supplies_a_shape_for_an_ancestor_stroke() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let far = Rect::new(100.0, 0.0, 110.0, 10.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0));
        let content = hidden(rect(&mut d, far, 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        let nested = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
        let mut painted = Node::group(d.alloc_id(), vec![Arc::new(shown), Arc::new(nested)]);
        painted.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
        symbol(&mut d, "Stroked group", vec![painted.clone()]);
        let placed = instance(&mut d, "Stroked group", Affine::IDENTITY);
        let boxes = d.symbol_boxes();
        let expected = painted.visual_bounds_with(&boxes).unwrap();
        let bounds = placed.visual_bounds_with(&boxes).unwrap();
        assert!(expected.x1 > far.x1 && near(bounds, expected), "visual {bounds:?}, expected {expected:?}");
    }

    /// A symbol "Masked" of a visible square at the origin and, 100 points to its right, a clip
    /// group that draws nothing: its clipping path is unpainted and its only member is hidden.
    fn masked_symbol(d: &mut Document) {
        let far = Rect::new(100.0, 0.0, 110.0, 10.0);
        let shown = rect(d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0));
        let content = hidden(rect(d, far, 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        symbol(d, "Masked", vec![shown, clip]);
    }

    #[test]
    fn an_override_that_paints_a_clipping_path_widens_the_instance_box() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        let (near_part, far_part) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(100.0, 0.0, 110.0, 10.0));
        let black = || Some(Paint::solid(Color::BLACK));
        let over = |path: Vec<u32>, fill, stroke| crate::SymbolOverride { path, fill, stroke, ..Default::default() };
        let turn = Affine::rotate(0.5);
        // A stroke painted on a path without one is 1 pt wide.
        let stroked = far_part.inflate(0.5, 0.5);
        let cases = [
            (Affine::IDENTITY, over(vec![1, 0], black(), None), near_part.union(far_part), near_part.union(far_part)),
            (Affine::IDENTITY, over(vec![1, 0], None, black()), near_part.union(far_part), near_part.union(stroked)),
            (turn, over(vec![1, 0], black(), None), turn.transform_rect_bbox(near_part).union(turn.transform_rect_bbox(far_part)), {
                turn.transform_rect_bbox(near_part).union(turn.transform_rect_bbox(far_part))
            }),
            (Affine::IDENTITY, over(vec![1, 0], Some(Paint::None), None), near_part, near_part),
            (Affine::IDENTITY, over(vec![0], black(), None), near_part, near_part),
        ];
        for (xf, change, geometric, visual) in cases {
            let mut n = instance(&mut d, "Masked", xf);
            n.extras_mut().symbol_overrides = vec![change.clone()];
            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick()] {
                let (g, v) = (n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap());
                assert!(near(g, geometric) && near(v, visual), "{change:?}: geometric {g:?}, visual {v:?}, drawn {geometric:?}, {visual:?}");
            }
        }
        // Other instances of the symbol keep the box of what they draw.
        let plain = instance(&mut d, "Masked", Affine::IDENTITY);
        assert!(near(plain.geometric_bounds_with(&d.symbol_boxes()).unwrap(), near_part));
    }

    #[test]
    fn an_override_that_paints_a_clipping_path_of_sliced_art_widens_the_instance_box() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        d.set_symbol_nine_slice("Masked", Some(crate::SymbolNineSlice::default()));
        let mut n = instance(&mut d, "Masked", Affine::scale_non_uniform(2.0, 1.0));
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        // The outer cells keep their size: the clipping path is drawn at the right end.
        let expected = Rect::new(0.0, 0.0, 220.0, 10.0);
        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            let (g, v) = (n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap());
            assert!(near(g, expected) && near(v, expected), "geometric {g:?}, visual {v:?}, drawn {expected:?}");
        }
    }

    #[test]
    fn an_override_under_a_hidden_group_leaves_the_instance_box_alone() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0)), Appearance::default());
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        let group = hidden(Node::group(d.alloc_id(), vec![Arc::new(clip)]));
        symbol(&mut d, "Hidden group", vec![shown, group]);
        let mut n = instance(&mut d, "Hidden group", Affine::IDENTITY);
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0, 0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let b = n.geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(b, Rect::new(0.0, 0.0, 10.0, 10.0)), "{b:?}");
    }

    #[test]
    fn an_override_that_paints_a_group_takes_in_the_clipping_frames_in_it() {
        let mut d = Document::new(200.0, 200.0);
        masked_symbol(&mut d);
        let mut n = instance(&mut d, "Masked", Affine::IDENTITY);
        let overrides = vec![crate::SymbolOverride { path: vec![], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        // The same group outside a symbol, whose stroke is measured along the square and grows the
        // box of the clip group by the farthest it can reach.
        let mut painted = (*d.symbols[0].art).clone();
        crate::symbol_overrides::apply(&mut painted, &overrides);
        n.extras_mut().symbol_overrides = overrides;
        let boxes = d.symbol_boxes();
        let expected = painted.visual_bounds_with(&boxes).unwrap();
        let v = n.visual_bounds_with(&boxes).unwrap();
        assert!(near(v, expected), "{v:?}, expected {expected:?}");
        // The 1 pt stroke is drawn along the square and the clipping frame.
        let drawn = Rect::new(-0.5, -0.5, 110.5, 10.5);
        assert!(holds(v, drawn), "{v:?} holds {drawn:?}");
    }

    #[test]
    fn a_brushed_clipping_path_adds_brush_room_only_to_the_instance_that_paints_it() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let mut mask = rect(&mut d, Rect::new(100.0, 0.0, 110.0, 10.0), 4.0);
        mask.appearance.set_fill(Paint::None);
        if let Some(stroke) = mask.appearance.stroke_mut() {
            stroke.brush = Some("Pen".into());
            stroke.paint = Paint::None;
        }
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        symbol(&mut d, "Brushed mask", vec![shown, clip]);
        let plain = instance(&mut d, "Brushed mask", Affine::IDENTITY);
        let mut painted = plain.clone();
        painted.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        symbol(&mut d, "Holder", vec![painted.clone()]);
        let holder = instance(&mut d, "Holder", Affine::IDENTITY);
        let boxes = d.symbol_boxes().with_brush_art(least_brush_reach);
        assert_eq!(boxes.brush_width("Brushed mask"), None);
        assert_eq!(boxes.instance_brush_width(&painted, "Brushed mask"), Some(4.0));
        let v = plain.visual_bounds_with(&boxes).unwrap();
        assert!(near(v, Rect::new(0.0, 0.0, 10.0, 10.0)), "without the override: {v:?}");
        // The 4 pt stroke reaches 2 pt past the path, and its brush art 16 × 4 + 8 = 72 pt more, as far
        // again as the points at the path's right angles.
        let room = 72.0 * 2f64.sqrt();
        let expected = Rect::new(0.0, -2.0, 112.0, 12.0).inflate(room, room);
        for n in [painted, holder] {
            let v = n.visual_bounds_with(&boxes).unwrap();
            assert!(near(v, expected), "with the override: {v:?}, expected {expected:?}");
        }
    }

    /// The corners of a brushed group that only an override shows count for the instance that shows
    /// it, sharpened as the instance is squeezed, and not for the others: the symbol's own brushed
    /// art is a straight line as wide.
    #[test]
    fn a_brushed_corner_only_an_override_shows_gets_room_for_its_point() {
        let mut d = Document::new(200.0, 200.0);
        let brushed = |n: &mut Node, paint: Paint| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let stroke = ap.stroke_mut().unwrap();
            (stroke.brush, stroke.paint) = (Some("Bar".into()), paint);
            n.appearance = ap.into();
        };
        let mut line = Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (100.0, 0.0).into()), Appearance::default());
        brushed(&mut line, Paint::solid(Color::BLACK));
        let mut corners = rect(&mut d, Rect::new(20.0, 0.0, 80.0, 60.0), 0.0);
        brushed(&mut corners, Paint::None);
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(corners)], clip: true });
        symbol(&mut d, "Line and clip", vec![line, clip]);
        let paint = |mut n: Node| {
            n.extras_mut().symbol_overrides =
                vec![crate::SymbolOverride { path: vec![1, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
            n
        };
        let plain = instance(&mut d, "Line and clip", Affine::IDENTITY);
        let shown = paint(plain.clone());
        let squeezed = paint(instance(&mut d, "Line and clip", Affine::scale_non_uniform(1.0, 0.25)));
        symbol(&mut d, "Holder", vec![shown.clone()]);
        let holder = instance(&mut d, "Holder", Affine::IDENTITY);
        let (boxes, with_art) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
        // The line's left end is the left of every box, so the boxes differ there by the room.
        let pad = |n: &Node| n.visual_bounds_with(&boxes).unwrap().x0 - n.visual_bounds_with(&with_art).unwrap().x0;
        let straight = brush_room::room(1.0, 1.0);
        assert!((pad(&plain) - straight).abs() < 1e-6, "without the override: {}", pad(&plain));
        for (name, n) in [("shown", &shown), ("held", &holder)] {
            assert!((pad(n) - straight * 2f64.sqrt()).abs() < 1e-6, "{name}: {}", pad(n));
        }
        assert!(pad(&squeezed) > pad(&shown) * 1.5, "squeezed: {}", pad(&squeezed));
    }

    /// Zig Zag on an instance of a straight brushed line, or on a group around the line in the symbol,
    /// gives the line corners of any turn, and so does an envelope. The room is the one for the
    /// sharpest of them, and a shadow leaves it as it was.
    #[test]
    fn effects_around_a_straight_brushed_line_give_its_corners_room() {
        let mut d = Document::new(200.0, 200.0);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("Bar".into());
        let line = Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (100.0, 0.0).into()), ap);
        let with = |mut n: Node, id: &str| {
            n.appearance.effects.push(crate::Effect { id: id.into(), params: Default::default(), visible: true });
            n
        };
        symbol(&mut d, "Line", vec![line.clone()]);
        let zigzag = with(Node::group(d.alloc_id(), vec![Arc::new(line.clone())]), "distort.zigZag");
        symbol(&mut d, "Zig Zag group", vec![zigzag, line.clone()]);
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(line.clone())],
            kind: Box::new(crate::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: Default::default(),
            fidelity: 0.0,
            editing: false,
        };
        let envelope = Node::new(d.alloc_id(), envelope);
        symbol(&mut d, "Envelope", vec![envelope, line]);
        let plain = instance(&mut d, "Line", Affine::IDENTITY);
        let cases = [
            ("plain", plain.clone(), false),
            ("shadow", with(plain.clone(), "stylize.dropShadow"), false),
            ("Zig Zag on the instance", with(plain, "distort.zigZag"), true),
            ("Zig Zag in the symbol", instance(&mut d, "Zig Zag group", Affine::IDENTITY), true),
            ("an envelope in the symbol", instance(&mut d, "Envelope", Affine::IDENTITY), true),
        ];
        let (boxes, with_art) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
        for (name, n, corners) in cases {
            let pad = n.visual_bounds_with(&boxes).unwrap().x0 - n.visual_bounds_with(&with_art).unwrap().x0;
            let want = brush_room::room(1.0, if corners { brush_room::most() } else { 1.0 });
            assert!((pad - want).abs() < 1e-6, "{name}: {pad}, expected {want}");
        }
    }

    /// The steps of a blend between two instances of a straight brushed line can turn it as sharply as
    /// any corner. Boxes with brush art leave that room.
    #[test]
    fn boxes_with_brush_art_leave_room_for_the_steps_of_a_blend() {
        let mut d = Document::new(200.0, 200.0);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("Bar".into());
        let line = Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (100.0, 0.0).into()), ap);
        symbol(&mut d, "Line", vec![line]);
        let keys = [1.0, -1.0].map(|y| Arc::new(instance(&mut d, "Line", Affine::scale_non_uniform(1.0, y))));
        // A wide plain stroke next to the instances takes nothing from their room.
        let wide = Arc::new(rect(&mut d, Rect::new(20.0, 0.0, 80.0, 60.0), 600.0));
        let beside = keys.clone().map(|k| Arc::new(Node::group(d.alloc_id(), vec![k, wide.clone()])));
        for (name, keys, own) in [("alone", keys, brush_room::room(1.0, 1.0)), ("next to a wide stroke", beside, 0.0)] {
            let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
            let (boxes, with_art) = (d.symbol_boxes(), d.symbol_boxes().with_brush_art(least_brush_reach));
            let pad = blend.visual_bounds_with(&boxes).unwrap().x0 - blend.visual_bounds_with(&with_art).unwrap().x0;
            let want = own + brush_room::room(1.0, brush_room::most()) - brush_room::room(1.0, 1.0);
            assert!((pad - want).abs() < 1e-6, "{name}: {pad}, expected {want}");
        }
    }

    #[test]
    fn overrides_that_show_groups_are_charged_to_the_shared_work() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        d.set_symbol_nine_slice("Masked", Some(crate::SymbolNineSlice::default()));
        let expected = Rect::new(0.0, 0.0, 220.0, 10.0);
        let mut n = instance(&mut d, "Masked", Affine::scale_non_uniform(2.0, 1.0));
        let plain = n.clone();
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let left = |n: &Node| {
            let boxes = d.symbol_boxes().with_exact_geometry();
            n.geometric_bounds_with(&boxes);
            boxes.geometric_work.get().unwrap()
        };
        assert!(left(&n) < left(&plain), "placing the group the override shows takes work of its own");
        // A moved copy, painted in another color, reuses the measurement.
        let mut moved = n.clone();
        moved.transform(Affine::translate((5.0, 7.0)), false);
        moved.extras_mut().symbol_overrides[0].fill = Some(Paint::solid(Color::WHITE));
        let boxes = d.symbol_boxes().with_exact_geometry();
        let first = n.geometric_bounds_with(&boxes).unwrap();
        let spent = boxes.geometric_work.get();
        let second = moved.geometric_bounds_with(&boxes).unwrap();
        assert_eq!(boxes.geometric_work.get(), spent);
        assert!(near(second, first + craft_geom::Vec2::new(5.0, 7.0)), "{second:?}, first {first:?}");
        // One unit short, the group is estimated and the boxes say so.
        let boxes = d.symbol_boxes().with_exact_geometry();
        boxes.geometric_work.set(Some(MAX_SYMBOL_NODES - left(&n) - 1));
        let b = n.geometric_bounds_with(&boxes).unwrap();
        assert!(boxes.geometric_work_limit_hit(), "the estimate is reported");
        assert!(b.x0 <= expected.x0 && b.x1 >= expected.x1 && b.y0 <= expected.y0 && b.y1 >= expected.y1, "{b:?} holds {expected:?}");
    }

    /// Whether `outer` holds `inner`.
    fn holds(outer: Rect, inner: Rect) -> bool {
        near(outer.union(inner), outer)
    }

    /// An outward contour gradient that grows `distance` points past an edge.
    fn contour(distance: f64) -> Paint {
        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        Paint::Gradient(Box::new(GradientPaint {
            contour: Some(ContourGradient { distance, direction: ContourDirection::Outward, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
        }))
    }

    #[test]
    fn contour_overrides_with_equal_outsets_keep_separate_visual_bounds() {
        let mut d = Document::new(200.0, 200.0);
        let square = Rect::new(0.0, 0.0, 50.0, 50.0);
        let art = rect(&mut d, square, 0.0);
        symbol(&mut d, "Square", vec![art]);
        d.symbols[0].dynamic = true;

        let mut painted = |fill| {
            let mut n = instance(&mut d, "Square", Affine::IDENTITY);
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { fill: Some(fill), ..Default::default() }];
            n
        };
        let sharp_distance = 10.0;
        let round_distance = sharp_distance * 4f64.hypot(1.0);
        let mut sharp_fill = contour(sharp_distance);
        let Paint::Gradient(gradient) = &mut sharp_fill else { panic!("expected a contour") };
        gradient.contour.as_mut().unwrap().corners = vectorcraft_color::ContourCorners::Sharp;
        let sharp = (painted(sharp_fill), sharp_distance);
        let round = (painted(contour(round_distance)), round_distance);

        for order in [[&sharp, &round], [&round, &sharp]] {
            let boxes = d.symbol_boxes();
            for (node, distance) in order {
                let bounds = node.visual_bounds_with(&boxes).unwrap();
                let expected = square.inflate(*distance, *distance);
                assert!(near(bounds, expected), "{bounds:?}, expected {expected:?}");
            }
        }
    }

    #[test]
    fn overrides_with_a_pattern_and_a_solid_paint_are_placed_apart() {
        let mut d = Document::new(400.0, 200.0);
        let dot = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        symbol(&mut d, "Dot", vec![dot]);
        let stamp = instance(&mut d, "Dot", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Stamp", vec![Arc::new(stamp)]));
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let across = shapes::rectangle(Rect::new(50.0, 0.0, 110.0, 10.0));
        let mask = Node::path(d.alloc_id(), across, Appearance::basic(Paint::None, Paint::None, 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        symbol(&mut d, "Crossing", vec![shown, clip]);
        d.set_symbol_nine_slice("Crossing", Some(crate::SymbolNineSlice::default()));
        let mut painted = |fill| {
            let mut n = instance(&mut d, "Crossing", Affine::scale_non_uniform(2.0, 1.0));
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![1, 0], fill: Some(fill), ..Default::default() }];
            n
        };
        // The guides at 27.5 and 82.5 cut the solid path, whose right end keeps its size. A clipping
        // path keeps its shape, so they cut it there with a pattern that draws a symbol too.
        let solid = painted(Paint::solid(Color::BLACK));
        let pattern = painted(Paint::Pattern { pattern: "Stamp".into(), xf: Default::default() });
        let cut = Rect::new(0.0, 0.0, 220.0, 10.0);
        let boxes = d.symbol_boxes();
        for (what, n) in [("solid", &solid), ("pattern", &pattern), ("solid again", &solid)] {
            let b = n.geometric_bounds_with(&boxes).unwrap();
            assert!(near(b, cut), "{what}: {b:?}, expected {cut:?}");
        }
        // Without work left, the box holds the path wherever the guides place it.
        let spent = d.symbol_boxes();
        spent.geometric_work.set(None);
        let b = pattern.geometric_bounds_with(&spent).unwrap();
        assert!(holds(b, cut), "{b:?} holds {cut:?}");
    }

    #[test]
    fn groups_that_overrides_show_are_not_measured_past_the_shared_work() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        let mut painted = |distance| {
            let mut n = instance(&mut d, "Masked", Affine::IDENTITY);
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![1, 0], stroke: Some(contour(distance)), ..Default::default() }];
            n
        };
        let (first, second) = (painted(5.0), painted(20.0));
        let drawn = |n: &Node| n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let measured = || SHOWN_ART_MEASURED.with(Cell::get);
        let boxes = d.symbol_boxes().quick();
        first.visual_bounds_with(&boxes);
        let cost = MAX_SYMBOL_NODES - boxes.geometric_work.get().unwrap();
        assert!(cost > 0, "measuring the group takes work");
        // Work for one group: the second is estimated, and the boxes say so.
        let boxes = d.symbol_boxes().quick();
        boxes.geometric_work.set(Some(cost));
        let (expected_first, expected_second) = (drawn(&first), drawn(&second));
        let before = measured();
        let b = first.visual_bounds_with(&boxes).unwrap();
        assert!(holds(b, expected_first) && !boxes.bounds_work_limit_hit(), "{b:?} holds {expected_first:?}");
        let b = second.visual_bounds_with(&boxes).unwrap();
        assert!(boxes.bounds_work_limit_hit(), "the estimate is reported");
        assert!(holds(b, expected_second), "{b:?} holds {expected_second:?}");
        assert_eq!(measured() - before, 1);
        // An override that only takes paint away shows no group, so there is nothing to estimate.
        let mut unpainted = first.clone();
        unpainted.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![1, 0], fill: Some(Paint::None), ..Default::default() }];
        let b = unpainted.visual_bounds_with(&boxes).unwrap();
        assert!(near(b, Rect::new(0.0, 0.0, 10.0, 10.0)), "{b:?}");
    }

    #[test]
    fn clip_groups_are_searched_for_art_once_whatever_the_overrides_paint() {
        let mut d = Document::new(400.0, 200.0);
        // An empty clip group, one that shows a square, and a hidden square past both.
        masked_symbol(&mut d);
        let far = Rect::new(200.0, 0.0, 210.0, 10.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0));
        let content = rect(&mut d, far, 0.0);
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        let beyond = hidden(rect(&mut d, Rect::new(300.0, 0.0, 310.0, 10.0), 0.0));
        let art = d.symbols[0].art.children().unwrap().iter().cloned().chain([Arc::new(clip), Arc::new(beyond)]).collect();
        d.symbols[0].art = Arc::new(Node::group(NodeId(0), art));
        let mut painted = |path: Vec<u32>, distance| {
            let mut n = instance(&mut d, "Masked", Affine::IDENTITY);
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path, fill: Some(contour(distance)), ..Default::default() }];
            n
        };
        let distances = [1.0, 2.0, 3.0, 4.0];
        let empty = distances.map(|distance| painted(vec![1, 0], distance));
        let shown = distances.map(|distance| painted(vec![2, 0], distance));
        let searched = || CLIPS_SEARCHED.with(Cell::get);
        for work in [Some(MAX_SYMBOL_NODES), None] {
            let boxes = d.symbol_boxes();
            boxes.geometric_work.set(work);
            let before = searched();
            for n in &empty {
                n.geometric_bounds_with(&boxes);
            }
            assert_eq!(searched() - before, 1, "the empty clip group, with {work:?} work left");
            for n in &shown {
                // The clip group draws without the override, so nothing is estimated for it.
                let b = n.geometric_bounds_with(&boxes).unwrap();
                assert!(near(b, Rect::new(0.0, 0.0, 210.0, 10.0)), "{b:?} with {work:?} work left");
            }
            assert_eq!(searched() - before, 2, "and the one that shows a square, with {work:?} work left");
        }
    }

    #[test]
    fn estimates_without_work_left_hold_nested_paint_and_type() {
        let mut d = Document::new(400.0, 200.0);
        // A clip group whose clipping path has a contour fill, in a group the override paints.
        let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(contour(5.0), Paint::None, 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        symbol(&mut d, "Contour", vec![clip]);
        // Unpainted type, stretched 3 times, as a clipping path.
        let style = crate::text::CharStyle { fill: Paint::None, stroke: Paint::None, stroke_width: 4.0, ..Default::default() };
        let mut text = crate::TextObject::point(Point::new(0.0, 0.0), "Ab", style);
        text.xf = Affine::scale(3.0) * text.xf;
        let mask = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        symbol(&mut d, "Type", vec![clip]);
        let fill = |path| crate::SymbolOverride { path, fill: Some(contour(20.0)), ..Default::default() };
        let stroke = |path| crate::SymbolOverride { path, stroke: Some(contour(20.0)), ..Default::default() };
        for (name, change) in [("Contour", fill(vec![])), ("Type", fill(vec![0, 0])), ("Type", stroke(vec![0, 0]))] {
            for xf in [Affine::IDENTITY, Affine::rotate(0.5), Affine::scale(2.0)] {
                let mut n = instance(&mut d, name, xf);
                n.extras_mut().symbol_overrides = vec![change.clone()];
                let drawn = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
                let spent = d.symbol_boxes();
                spent.geometric_work.set(None);
                let b = n.visual_bounds_with(&spent).unwrap();
                assert!(holds(b, drawn), "{name}, {xf:?}: {b:?} holds {drawn:?}");
            }
        }
    }

    #[test]
    fn art_boxes_estimated_without_work_left_are_not_kept() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        let beyond = hidden(rect(&mut d, Rect::new(300.0, 0.0, 310.0, 10.0), 0.0));
        let art = d.symbols[0].art.children().unwrap().iter().cloned().chain([Arc::new(beyond)]).collect();
        d.symbols[0].art = Arc::new(Node::group(NodeId(0), art));
        let mut n = instance(&mut d, "Masked", Affine::IDENTITY);
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        symbol(&mut d, "Holder", vec![n.clone()]);
        let holder = instance(&mut d, "Holder", Affine::IDENTITY);
        // Boxes that measure apart measure art with work of its own, whatever is left to them and
        // whatever they estimated before.
        let measured = d.symbol_boxes().measured_apart(|apart| {
            apart.geometric_work.set(None);
            let estimate = n.geometric_bounds_with(apart).unwrap();
            (estimate, apart.art("Holder").unwrap().geometric)
        });
        let ((estimate, b), _) = measured.unwrap();
        assert!(estimate.x1 > 120.0, "an estimate takes in more art than the override shows: {estimate:?}");
        assert!(near(b, Rect::new(0.0, 0.0, 110.0, 10.0)), "{b:?}");
        // A measurement that uses an art box whose own work ran out says so.
        let s = d.symbol_boxes();
        let ran_out = || s.measured_apart(|apart| apart.art("Holder")).unwrap().1;
        assert!(!ran_out());
        s.with_pool(|pool| pool.art(Pooled::Apart).values_mut().for_each(|(_, out)| *out = true));
        assert!(ran_out());
        KEPT.with_borrow_mut(Vec::clear);
        {
            let kept = d.kept_symbol_boxes();
            kept.geometric_work.set(None);
            let b = holder.geometric_bounds_with(&kept).unwrap();
            assert!(near(b, Rect::new(0.0, 0.0, 310.0, 10.0)), "the estimate takes in the whole art: {b:?}");
        }
        let b = holder.geometric_bounds_with(&d.kept_symbol_boxes()).unwrap();
        assert!(near(b, Rect::new(0.0, 0.0, 110.0, 10.0)), "{b:?}");
    }

    #[test]
    fn groups_that_overrides_show_in_nested_instances_are_measured_once_a_symbol() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        let painted = |d: &mut Document, name: &str, x: f64| {
            let mut n = instance(d, name, Affine::translate((x, 0.0)));
            n.extras_mut().symbol_overrides =
                vec![crate::SymbolOverride { path: vec![], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
            n
        };
        // Each level holds four instances of the one below: measured one by one there are 4^7.
        let mut below = "Masked".to_string();
        for level in 1..8 {
            let members = (0..4).map(|i| painted(&mut d, &below, f64::from(i))).collect();
            below = format!("Level {level}");
            symbol(&mut d, &below, members);
        }
        let top = painted(&mut d, &below, 0.0);
        let before = SHOWN_ART_MEASURED.with(Cell::get);
        let b = top.geometric_bounds_with(&d.symbol_boxes().quick()).unwrap();
        assert_eq!(SHOWN_ART_MEASURED.with(Cell::get) - before, 8);
        assert!(near(b, Rect::new(0.0, 0.0, 131.0, 10.0)), "{b:?}");
    }

    #[test]
    fn a_stroke_an_override_shows_counts_in_the_outset_of_live_objects() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        let plain = instance(&mut d, "Masked", Affine::IDENTITY);
        let mut n = plain.clone();
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let boxes = d.symbol_boxes();
        let outset = |n: Node| crate::live::max_outset(&[Arc::new(n)], Some(&boxes));
        assert_eq!(outset(plain), 0.0);
        assert!(outset(n) >= 0.5, "half the 1 pt stroke");
    }

    /// A symbol "Plain" whose objects have strokes with a weight and without a paint: a filled square,
    /// a clip group that shows a square, type, and a filled group.
    fn unstroked_symbol(d: &mut Document) {
        let unstroked = |width| Appearance::basic(Paint::solid(Color::BLACK), Paint::None, width);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), unstroked(40.0));
        let framed = Rect::new(100.0, 0.0, 110.0, 10.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(framed), Appearance::basic(Paint::None, Paint::None, 80.0));
        let content = Node::path(d.alloc_id(), shapes::rectangle(framed), unstroked(200.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        let style = crate::text::CharStyle { fill: Paint::solid(Color::BLACK), stroke: Paint::None, stroke_width: 60.0, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(0.0, 100.0), "Ab", style))));
        let bare = Appearance::basic(Paint::None, Paint::None, 0.0);
        let member = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 0.0, 210.0, 10.0)), bare);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        group.appearance = unstroked(30.0).into();
        symbol(d, "Plain", vec![square, clip, text, group]);
    }

    /// A stroke that an override gives an object without one counts in the visual box of the instance
    /// as it does for the same art outside a symbol, and not in its geometric box or in the boxes of
    /// other instances. Strokes on clipped art are cut to the clipping path.
    #[test]
    fn strokes_that_overrides_add_widen_the_visual_box_of_their_instance() {
        let mut d = Document::new(400.0, 200.0);
        unstroked_symbol(&mut d);
        let turn = Affine::rotate(0.5);
        for (path, widens) in [(vec![0], true), (vec![1, 0], true), (vec![1, 1], false), (vec![2], true), (vec![3], true)] {
            for xf in [Affine::IDENTITY, turn] {
                let plain = instance(&mut d, "Plain", xf);
                let mut n = plain.clone();
                n.extras_mut().symbol_overrides =
                    vec![crate::SymbolOverride { path: path.clone(), stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
                let mut drawn = crate::symbol_overrides::dynamic_art(&d.symbols[0].art, &n);
                drawn.transform(xf, false);
                let drawn = drawn.visual_bounds().unwrap();
                let spent = d.symbol_boxes();
                spent.geometric_work.set(None);
                for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick(), spent] {
                    let (before, geometric) = (plain.visual_bounds_with(&boxes).unwrap(), plain.geometric_bounds_with(&boxes));
                    let b = n.visual_bounds_with(&boxes).unwrap();
                    assert!(holds(b, drawn), "{path:?}, {xf:?}: {b:?} holds {drawn:?}");
                    assert_eq!(near(b, before), !widens, "{path:?}, {xf:?}: {b:?}, without the override {before:?}");
                    assert_eq!(n.geometric_bounds_with(&boxes), geometric, "{path:?}, {xf:?}");
                    assert_eq!(plain.visual_bounds_with(&boxes), Some(before), "the other instance keeps its box");
                }
                if xf == Affine::IDENTITY {
                    let b = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
                    assert!(near(b, drawn), "{path:?}: {b:?}, drawn {drawn:?}");
                }
            }
        }
    }

    /// The stroke of a group goes round the strokes of the characters in it, which stretch with the
    /// instance: a stroke that an override gives a group with or without a fill, or that the art has,
    /// with the type in the group itself or in a blend in it.
    #[test]
    fn a_group_stroke_round_stroked_type_extends_past_the_character_strokes() {
        let mut d = Document::new(200.0, 200.0);
        let black = Paint::solid(Color::BLACK);
        let style = crate::text::CharStyle { fill: black.clone(), stroke: black.clone(), stroke_width: 40.0, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(50.0, 50.0), "Ab", style))));
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(text.clone())], spec: Default::default() });
        let xf = Affine::scale_non_uniform(3.0, 2.0);
        for (what, member) in [("type", text), ("blend", blend)] {
            for (fill, added) in [(Paint::None, true), (black.clone(), true), (Paint::None, false)] {
                let filled = !fill.is_none();
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(member.clone())]);
                group.appearance = Appearance::basic(fill, if added { Paint::None } else { black.clone() }, 30.0).into();
                let name = format!("{what}, filled: {filled}, added: {added}");
                symbol(&mut d, &name, vec![group]);
                let mut n = instance(&mut d, &name, xf);
                if added {
                    n.extras_mut().symbol_overrides =
                        vec![crate::SymbolOverride { path: vec![0], stroke: Some(black.clone()), ..Default::default() }];
                }
                let drawn = crate::symbol_overrides::dynamic_art(&d.symbols.last().unwrap().art, &n);
                let drawn = d.place_symbol_art(&name, &drawn, xf).unwrap();
                let (geometry, expected) = (drawn.geometric_bounds().unwrap(), drawn.visual_bounds().unwrap());
                let spent = d.symbol_boxes();
                spent.geometric_work.set(None);
                for boxes in [d.symbol_boxes(), d.symbol_boxes().quick(), spent] {
                    let b = n.visual_bounds_with(&boxes).unwrap();
                    assert!(holds(b, expected), "{name}: {b:?} holds {expected:?}");
                    let outset = crate::live::max_outset(&[Arc::new(n.clone())], Some(&boxes));
                    assert!(holds(geometry.inflate(outset, outset), expected), "{name}: {outset} pt holds {expected:?}");
                }
            }
        }
    }

    /// The stroke of a group goes round all that a compound shape in it paints, the stroke that an
    /// override gives the compound shape included, also for a scaled instance and in the room that live
    /// objects leave for it.
    #[test]
    fn a_group_stroke_goes_round_the_stroke_an_override_gives_a_compound_shape_in_it() {
        let mut d = Document::new(200.0, 200.0);
        let black = Paint::solid(Color::BLACK);
        let member = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let mut shape = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = Appearance::basic(Paint::None, Paint::None, 40.0).into();
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(shape)]);
        group.appearance = Appearance::basic(Paint::None, black.clone(), 30.0).into();
        symbol(&mut d, "Shape", vec![group]);
        for xf in [Affine::IDENTITY, Affine::scale(2.0)] {
            let mut n = instance(&mut d, "Shape", xf);
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0, 0], stroke: Some(black.clone()), ..Default::default() }];
            let drawn = crate::symbol_overrides::dynamic_art(&d.symbols[0].art, &n);
            let drawn = d.place_symbol_art("Shape", &drawn, xf).unwrap();
            let (geometry, expected) = (drawn.geometric_bounds().unwrap(), drawn.visual_bounds().unwrap());
            assert!(holds(expected, geometry.inflate(35.0, 35.0)), "setup: both strokes count: {expected:?}");
            let exact = n.visual_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap();
            assert!(near(exact, expected), "{xf:?}: {exact:?} vs {expected:?}");
            let spent = d.symbol_boxes();
            spent.geometric_work.set(None);
            for boxes in [d.symbol_boxes(), d.symbol_boxes().quick(), spent] {
                let b = n.visual_bounds_with(&boxes).unwrap();
                assert!(holds(b, expected), "{xf:?}: {b:?} holds {expected:?}");
                let outset = crate::live::max_outset(&[Arc::new(n.clone())], Some(&boxes));
                assert!(holds(geometry.inflate(outset, outset), expected), "{xf:?}: {outset} pt holds {expected:?}");
            }
        }
    }

    /// A stroke that an override gives type counts inside the stroke that the art gives its group, for
    /// a nested instance and with a stretch, scaled strokes and 9-slice guides.
    #[test]
    fn a_group_stroke_extends_past_character_strokes_added_by_an_override() {
        let mut d = Document::new(200.0, 200.0);
        let style = crate::text::CharStyle { fill: Paint::solid(Color::BLACK), stroke: Paint::None, stroke_width: 40.0, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(50.0, 50.0), "Ab", style))));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(text)]);
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 30.0).into();
        symbol(&mut d, "Type", vec![group]);
        let type_stroke = crate::SymbolOverride { path: vec![0, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() };
        let mut inner = instance(&mut d, "Type", Affine::IDENTITY);
        inner.extras_mut().symbol_overrides = vec![type_stroke.clone()];
        let outer_xf = Affine::scale_non_uniform(8.0, 2.0);
        let drawn = crate::symbol_overrides::dynamic_art(&d.symbols[0].art, &inner);
        let expected = d.place_symbol_art("Type", &drawn, outer_xf).unwrap().visual_bounds().unwrap();
        symbol(&mut d, "Outer", vec![inner]);
        let outer = instance(&mut d, "Outer", outer_xf);
        let spent = d.symbol_boxes();
        spent.geometric_work.set(None);
        for boxes in [d.symbol_boxes().quick(), spent] {
            let b = outer.visual_bounds_with(&boxes).unwrap();
            assert!(holds(b, expected), "{b:?} holds {expected:?}");
        }

        let wide = Affine::scale_non_uniform(3.0, 2.0);
        for (xf, scale, sliced) in [(Affine::IDENTITY, 1.0, false), (wide, 1.0, false), (wide, 2.0, false), (wide, 1.0, true)] {
            let guides = crate::SymbolNineSlice { left: -1.0, top: -1.0, right: -1.0, bottom: -1.0 };
            d.set_symbol_nine_slice("Type", sliced.then_some(guides));
            assert_eq!(d.symbol_boxes().slice_map("Type", xf).is_some(), sliced);
            let mut n = instance(&mut d, "Type", xf);
            n.scale_art_strokes(scale);
            n.extras_mut().symbol_overrides = vec![type_stroke.clone()];
            let drawn = crate::symbol_overrides::dynamic_art(&d.symbols[0].art, &n);
            let drawn = d.place_symbol_art("Type", &drawn, xf).unwrap();
            let expected = drawn.visual_bounds().unwrap();
            let exact = n.visual_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap();
            assert!(near(exact, expected), "{xf:?}, {scale}, {sliced}: {exact:?} vs {expected:?}");
            let spent = d.symbol_boxes();
            spent.geometric_work.set(None);
            for boxes in [d.symbol_boxes().quick(), spent] {
                let b = n.visual_bounds_with(&boxes).unwrap();
                assert!(holds(b, expected), "{xf:?}, {scale}, {sliced}: {b:?} holds {expected:?}");
            }
            if xf == Affine::IDENTITY {
                let geometry = drawn.geometric_bounds().unwrap();
                let outset = crate::live::max_outset(&[Arc::new(n)], Some(&d.symbol_boxes()));
                assert!(holds(geometry.inflate(outset, outset), expected), "{outset} pt holds {expected:?}");
            }
        }
    }

    /// The box of an instance has room for the steps of a blend in the art that draw a group stroke round
    /// a live object of the other key, whether the art is measured whole or by how far its paint reaches.
    #[test]
    fn an_instance_holds_blend_steps_with_a_group_stroke_round_live_objects() {
        let mut d = Document::new(400.0, 400.0);
        let round = |width: f64| {
            let mut stroke = crate::StrokeLayer::new(Paint::solid(Color::BLACK), width);
            stroke.join = crate::LineJoin::Round;
            Appearance { items: vec![crate::AppearanceItem::Stroke(stroke)], ..Default::default() }
        };
        let mut key = |x: f64, group_stroke: f64, stroke: f64| {
            let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), round(stroke));
            let live = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(square)] });
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(live)]);
            group.appearance = round(group_stroke).into();
            Arc::new(group)
        };
        let keys = vec![key(0.0, 40.0, 0.0), key(100.0, 2.0, 40.0)];
        let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Steps(20), ..Default::default() };
        let steps = crate::blend::blend_expand(&keys, &spec);
        let expected = steps.iter().filter_map(Node::visual_bounds).reduce(|a, b| a.union(b)).unwrap();
        let held = keys.iter().filter_map(|k| k.visual_bounds()).reduce(|a, b| a.union(b)).unwrap();
        assert!(expected.y0 < held.y0 - 5.0, "the steps {expected:?} paint past the keys {held:?}");
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        symbol(&mut d, "Blend", vec![blend]);
        let n = instance(&mut d, "Blend", Affine::IDENTITY);
        let spent = d.symbol_boxes();
        spent.geometric_work.set(None);
        for boxes in [d.symbol_boxes(), d.symbol_boxes().quick(), spent] {
            let b = n.visual_bounds_with(&boxes).unwrap();
            assert!(holds(b, expected), "{b:?} holds {expected:?}");
        }
    }

    /// Overrides that stroke a group and the type in it count together, whichever of two overrides of
    /// the group applies last.
    #[test]
    fn stroke_overrides_on_a_group_and_its_type_widen_the_instance_together() {
        let mut d = Document::new(200.0, 200.0);
        let black = Paint::solid(Color::BLACK);
        let style = crate::text::CharStyle { fill: black.clone(), stroke: Paint::None, stroke_width: 40.0, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(50.0, 50.0), "Ab", style))));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(text)]);
        group.appearance = Appearance::basic(Paint::None, Paint::None, 30.0).into();
        symbol(&mut d, "Type", vec![group]);

        let stroke = |path, paint| crate::SymbolOverride { path, stroke: Some(paint), ..Default::default() };
        for xf in [Affine::IDENTITY, Affine::scale_non_uniform(3.0, 2.0)] {
            for paint_group in [true, false] {
                let mut n = instance(&mut d, "Type", xf);
                let (first, last) = if paint_group { (Paint::None, black.clone()) } else { (black.clone(), Paint::None) };
                n.extras_mut().symbol_overrides = vec![stroke(vec![0], first), stroke(vec![0, 0], black.clone()), stroke(vec![0], last)];
                let drawn = crate::symbol_overrides::dynamic_art(&d.symbols[0].art, &n);
                let expected = d.place_symbol_art("Type", &drawn, xf).unwrap().visual_bounds().unwrap();
                let spent = d.symbol_boxes();
                spent.geometric_work.set(None);
                for (boxes, exact) in [
                    (d.symbol_boxes(), xf == Affine::IDENTITY),
                    (d.symbol_boxes().with_exact_geometry(), true),
                    (d.symbol_boxes().quick(), false),
                    (spent, false),
                ] {
                    let b = n.visual_bounds_with(&boxes).unwrap();
                    assert!(if exact { near(b, expected) } else { holds(b, expected) }, "{xf:?}, {paint_group}: {b:?} vs {expected:?}");
                }
            }
        }
    }

    /// A Shaper group draws its visible faces alone, so strokes on its source shapes and on a hidden
    /// face leave the box as it is.
    #[test]
    fn only_visible_faces_of_a_shaper_group_widen_with_stroke_overrides() {
        let mut d = Document::new(200.0, 200.0);
        let square = Rect::new(0.0, 0.0, 10.0, 10.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 40.0);
        let source = Node::path(d.alloc_id(), shapes::rectangle(square), look.clone());
        let sources = Node::group(d.alloc_id(), vec![Arc::new(source)]);
        let face = Node::path(d.alloc_id(), shapes::rectangle(square), look.clone());
        let hidden_face = hidden(Node::path(d.alloc_id(), shapes::rectangle(square), look));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face), Arc::new(hidden_face)]);
        group.extras_mut().shaper = Some(Box::default());
        symbol(&mut d, "Shaped", vec![group]);
        let mut n = instance(&mut d, "Shaped", Affine::IDENTITY);
        let boxes = d.symbol_boxes();
        let stroked = Rect::new(-20.0, -20.0, 30.0, 30.0);
        for (path, expected) in [(vec![0, 0, 0], square), (vec![0, 2], square), (vec![0, 1], stroked)] {
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path, stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
            let b = n.visual_bounds_with(&boxes).unwrap();
            assert!(near(b, expected), "{:?}: {b:?} vs {expected:?}", n.extras().symbol_overrides[0].path);
        }
    }

    /// An instance draws the root of its art even when that is hidden, with the stroke an override
    /// gives it, also as a nested instance and in live objects.
    #[test]
    fn a_stroke_added_to_a_hidden_root_counts_in_nested_and_live_objects() {
        let mut d = Document::new(200.0, 200.0);
        let unstroked = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 40.0);
        let root = hidden(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), unstroked));
        d.symbols.push(Symbol { dynamic: true, name: "Root".into(), art: Arc::new(root) });
        let plain = instance(&mut d, "Root", Affine::IDENTITY);
        let mut n = plain.clone();
        n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        symbol(&mut d, "Holder", vec![n.clone()]);
        let holder = instance(&mut d, "Holder", Affine::IDENTITY);
        let stroked = Rect::new(-20.0, -20.0, 30.0, 30.0);
        for (boxes, exact) in [(d.symbol_boxes(), true), (d.symbol_boxes().quick(), false)] {
            for n in [&n, &holder] {
                let b = n.visual_bounds_with(&boxes).unwrap();
                assert!(if exact { near(b, stroked) } else { holds(b, stroked) }, "{b:?}");
            }
            let outset = |n: &Node| crate::live::max_outset(&[Arc::new(n.clone())], Some(&boxes));
            assert_eq!(outset(&plain), 0.0);
            assert!(outset(&n) >= 20.0 && outset(&holder) >= 20.0, "half the 40 pt stroke");
        }
    }

    /// Instances that differ only in where they are and in the color of the stroke they add share one
    /// measurement, and an override that only recolors a stroke takes none.
    #[test]
    fn strokes_that_overrides_add_are_measured_once_for_all_colors() {
        let mut d = Document::new(400.0, 200.0);
        unstroked_symbol(&mut d);
        let stroked = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 4.0);
        symbol(&mut d, "Stroked", vec![stroked]);
        let measured = || SHOWN_ART_MEASURED.with(Cell::get);
        for (name, measures) in [("Plain", 1), ("Stroked", 0)] {
            let boxes = d.symbol_boxes();
            let before = measured();
            for i in 0..20_u8 {
                let mut n = instance(&mut d.clone(), name, Affine::translate((f64::from(i), 0.0)));
                let color = Color::rgb8(i, 0, 0);
                n.extras_mut().symbol_overrides =
                    vec![crate::SymbolOverride { path: vec![0], stroke: Some(Paint::solid(color)), ..Default::default() }];
                n.visual_bounds_with(&boxes);
            }
            assert_eq!(measured() - before, measures, "{name}");
        }
    }

    #[test]
    fn scaled_stroke_estimates_hold_the_groups_overrides_show() {
        let mut d = Document::new(400.0, 200.0);
        masked_symbol(&mut d);
        d.set_symbol_nine_slice("Masked", Some(crate::SymbolNineSlice::default()));
        let mut n = instance(&mut d, "Masked", Affine::scale_non_uniform(2.0, 1.0));
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        n.scale_art_strokes(2.0);
        assert_eq!(n.art_stroke_scale(), 2.0);
        // The clipping path is drawn at the right end, 10 pt wide, with a 2 pt stroke.
        let frame = Affine::rotate(0.5);
        let drawn = frame.transform_rect_bbox(Rect::new(209.0, -1.0, 221.0, 11.0));
        let boxes = d.symbol_boxes();
        boxes.geometric_work.set(None);
        let b = n.bounds_in_frame(&boxes, frame, true).unwrap();
        assert!(b.x0 <= drawn.x0 && b.x1 >= drawn.x1 && b.y0 <= drawn.y0 && b.y1 >= drawn.y1, "{b:?} holds {drawn:?}");
    }

    #[test]
    fn a_clipping_path_keeps_the_shapes_of_the_clip_groups_in_it() {
        let mut d = Document::new(200.0, 200.0);
        let (left, right) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(100.0, 0.0, 110.0, 10.0));
        let unpainted = |d: &mut Document, r| Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 0.0));
        let first = unpainted(&mut d, left);
        let second = unpainted(&mut d, right);
        let nested = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(second)], clip: true });
        let masks = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(nested)]);
        assert_eq!(masks.clip_shapes(None).len(), 2, "the nested clip group adds its clipping path");
        let content = rect(&mut d, Rect::new(-50.0, -50.0, 150.0, 50.0), 0.0);
        let far = hidden(rect(&mut d, Rect::new(0.0, 60.0, 10.0, 70.0), 0.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(masks), Arc::new(content)], clip: true });
        symbol(&mut d, "Two masks", vec![clip, far]);
        let n = instance(&mut d, "Two masks", Affine::IDENTITY);
        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick()] {
            let (g, v) = (n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap());
            assert!(near(g, left.union(right)) && near(v, left.union(right)), "geometric {g:?}, visual {v:?}");
        }
    }

    #[test]
    fn hidden_objects_of_sliced_art_keep_the_guides_where_the_whole_art_puts_them() {
        // The guides lie a quarter of the whole art, 10 pt, in from its sides, so the outer cells
        // keep their size: 3 times as wide, the right cell is drawn at x 110 to 120, and three
        // quarters as wide, at x 20 to 30. Turned, the left cell turns with the instance.
        let left = Rect::new(0.0, 0.0, 10.0, 10.0);
        let right = Rect::new(30.0, 0.0, 40.0, 10.0);
        let wide = Affine::scale_non_uniform(3.0, 1.0);
        let turn = Affine::rotate(0.5);
        let cases = [
            (left, right, wide, left),
            (right, left, Affine::scale_non_uniform(0.75, 1.0), Rect::new(20.0, 0.0, 30.0, 10.0)),
            (left, right, turn * wide, turn.transform_rect_bbox(left)),
        ];
        for (shown, hidden_part, xf, expected) in cases {
            let mut d = Document::new(400.0, 200.0);
            let art = vec![rect(&mut d, shown, 0.0), hidden(rect(&mut d, hidden_part, 0.0))];
            symbol(&mut d, "Sliced", art);
            d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
            let n = instance(&mut d, "Sliced", xf);
            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
                let (g, v) = (n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap());
                assert!(near(g, expected) && near(v, expected), "{xf:?}: geometric {g:?}, visual {v:?}, drawn {expected:?}");
            }
        }
    }

    #[test]
    fn the_corners_of_sliced_art_that_hides_objects_lie_where_the_guides_place_it() {
        // The guides lie 25 pt in from the sides of the 100 pt frame. Twice as wide, the right cell
        // keeps its size, so art that ends 20 pt before the frame does ends at x 180, not 160.
        let shown = Rect::new(0.0, 0.0, 80.0, 40.0);
        let expected = Rect::new(0.0, 0.0, 180.0, 40.0);
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, shown, 0.0), hidden(rect(&mut d, Rect::new(90.0, 0.0, 100.0, 40.0), 0.0))];
        symbol(&mut d, "Sliced", art);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let same = |got: [Point; 4], want: [Point; 4]| got.iter().zip(want).all(|(a, b)| a.distance(b) < 1e-6);
        let corners = |r: Rect| [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
        let project = craft_geom::Homography::from_array([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]).unwrap();
        let placings = [Affine::IDENTITY, Affine::translate((30.0, 20.0)) * Affine::rotate(0.5), Affine::scale_non_uniform(-1.0, 1.0)];
        for place in placings {
            let mut n = instance(&mut d, "Sliced", place * wide);
            let want = corners(expected).map(|p| place * p);
            let boxes = [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick()];
            for boxes in &boxes {
                let got = n.drawn_corners(boxes).unwrap();
                assert!(same(got, want), "{place:?}: {got:?}, not {want:?}");
            }
            let record = crate::PerspectiveAttachment { projection: Some(project.to_array()), ..Default::default() };
            n.extras_mut().perspective = Some(record.into());
            let want = want.map(|p| project.apply(p).unwrap());
            for boxes in &boxes {
                let got = n.projected_corners(boxes).unwrap();
                assert!(same(got, want), "{place:?}, projected: {got:?}, not {want:?}");
            }
        }
    }

    fn gradient() -> Paint {
        Paint::Gradient(Box::new(crate::color::GradientPaint::new(crate::color::Gradient::default())))
    }

    /// The guides draw these objects in clip groups whose clip paths take in the strokes, or place
    /// them in one piece. The geometric box of the instance leaves the strokes out.
    #[test]
    fn the_geometric_box_of_sliced_art_that_hides_objects_leaves_out_strokes() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 10.0);
        let whole = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 40.0), 0.0);
        let mut shaded = shown.clone();
        shaded.appearance.set_fill(gradient());
        let mut patterned = shown.clone();
        patterned.appearance.set_fill(Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY });
        let compound = NodeKind::Compound { children: vec![Arc::new(shown.clone())], rule: craft_geom::FillRule::NonZero };
        let mut compound = Node::new(d.alloc_id(), compound);
        compound.appearance = shaded.appearance.clone();
        let mut level = shown.clone();
        level.kind = Node::path(level.id, shapes::line(Point::new(0.0, 20.0), Point::new(80.0, 20.0)), Appearance::default()).kind;
        let intertwined = |d: &mut Document, n: Node| {
            let children = vec![Arc::new(n), Arc::new(hidden(whole.clone()))];
            Node::new(d.alloc_id(), NodeKind::Intertwine { children })
        };
        let overlapping = intertwined(&mut d, shown);
        let level = intertwined(&mut d, level);
        let unstroked = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 20.0), Point::new(80.0, 20.0)), Appearance::default());
        let unstroked = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(unstroked)] });
        // The guides lie at x 25 and 75, and the 50 pt between them grow to 150.
        let cut = Rect::new(0.0, 0.0, 180.0, 40.0);
        let cases = [
            ("Gradient", shaded, cut),
            ("Compound", compound, cut),
            // The middle cell places all of it, since its pattern draws a symbol.
            ("Pattern of a symbol", patterned, Rect::new(-50.0, 0.0, 190.0, 40.0)),
            ("Intertwine", overlapping, cut),
            ("Level line", level, Rect::new(0.0, 20.0, 180.0, 20.0)),
            ("Unstroked level line", unstroked, Rect::new(0.0, 20.0, 180.0, 20.0)),
        ];
        for (name, art, expected) in cases {
            symbol(&mut d, name, vec![art, hidden(whole.clone())]);
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
            let n = instance(&mut d, name, Affine::scale_non_uniform(2.0, 1.0));
            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
                let got = n.geometric_bounds_with(&boxes).unwrap();
                assert!(near(got, expected), "{name}: {got:?}, not {expected:?}");
            }
        }
    }

    /// A stroked circle under a hidden object fills the same geometric box with a gradient as with a
    /// solid fill, however the instance turns it.
    #[test]
    fn the_geometric_box_of_a_turned_sliced_symbol_does_not_depend_on_its_paint() {
        let mut d = Document::new(400.0, 200.0);
        let frame = hidden(rect(&mut d, Rect::new(90.0, 0.0, 100.0, 40.0), 0.0));
        for (name, fill) in [("Solid", Paint::solid(Color::BLACK)), ("Gradient", gradient())] {
            let look = Appearance::basic(fill, Paint::solid(Color::BLACK), 10.0);
            let round = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(0.0, 0.0, 80.0, 40.0)), look);
            symbol(&mut d, name, vec![round, frame.clone()]);
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
        }
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        for place in [Affine::IDENTITY, craft_geom::rotate_deg(30.0), Affine::scale_non_uniform(-1.0, 1.0)] {
            let [solid, shaded] = ["Solid", "Gradient"].map(|name| {
                let n = instance(&mut d, name, place * wide);
                n.geometric_bounds_with(&d.symbol_boxes()).unwrap()
            });
            assert!(near(solid, shaded), "{place:?}: {shaded:?}, solid {solid:?}");
        }
    }

    #[test]
    fn a_gradient_in_a_collapsed_column_adds_no_geometric_bounds() {
        let mut d = Document::new(400.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let mut shaded = rect(&mut d, Rect::new(40.0, 15.0, 60.0, 40.0), 0.0);
        shaded.appearance.set_fill(gradient());
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
        symbol(&mut d, "Sliced", vec![shown, shaded, frame]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        // Both outer columns shrink by half, and the middle column collapses at x = 12.5.
        let n = instance(&mut d, "Sliced", Affine::scale_non_uniform(0.25, 1.0));
        let got = n.geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(got, Rect::new(0.0, 0.0, 5.0, 10.0)), "{got:?}");
    }

    #[test]
    fn a_sliced_gradient_path_measures_its_rebuilt_live_corners() {
        let mut d = Document::new(400.0, 200.0);
        let points = [Point::new(10.0, 30.0), Point::new(50.0, 50.0), Point::new(10.0, 70.0)];
        let base = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let shape = crate::LiveShape::Path { base, radii: vec![2.0, 5.0, 2.0], kinds: vec![], radii_relative: false };
        let mut rounded = Node::path(d.alloc_id(), shape.to_path(), Appearance::basic(gradient(), Paint::None, 0.0));
        let NodeKind::Path { live, .. } = &mut rounded.kind else { panic!("expected a path") };
        *live = Some(Box::new(shape));

        // The left column keeps its size and contains the base. The middle column stretches
        // about x = 25 by a factor of 3 and contains the rounded tip.
        let middle = Affine::translate((-50.0, 0.0)) * Affine::scale_non_uniform(3.0, 1.0);
        let original = rounded.geometric_bounds().unwrap();
        let rebuilt = transformed(&rounded, middle).geometric_bounds().unwrap();
        let stretched = middle.transform_rect_bbox(original);
        assert!(rebuilt.x1 > 25.0 && rebuilt.x1 < stretched.x1, "rebuilt {rebuilt:?}, stretched {stretched:?}");
        let expected = Rect::new(original.x0, original.y0, rebuilt.x1, original.y1);
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
        symbol(&mut d, "Sliced", vec![rounded, frame]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Sliced", Affine::scale_non_uniform(2.0, 1.0));
        let got = n.geometric_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap();
        assert!(near(got, expected), "{got:?}, expected {expected:?}");
        let [measured, exact, ..] = corner_boxes(&d, &n);
        assert!(near(measured, expected) && near(exact, expected), "{measured:?}, exact {exact:?}, expected {expected:?}");
    }

    /// A clip group whose contents are all hidden counts in the box of an Intertwine only when a group
    /// around it paints along its frame.
    #[test]
    fn an_empty_clip_group_in_a_sliced_intertwine_counts_when_a_group_paints_it() {
        let mut d = Document::new(400.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 40.0), 0.0);
        // Without a fill: a clipping path that paints counts as shown art.
        let mut frame = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 0.0);
        frame.appearance.set_fill(Paint::None);
        let content = hidden(frame.clone());
        let empty = NodeKind::Group { children: vec![Arc::new(frame), Arc::new(content)], clip: true };
        let empty = Node::new(d.alloc_id(), empty);
        let intertwine = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(shown), Arc::new(empty)] });
        let whole = hidden(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 40.0), 0.0));
        for (name, stroke, right) in [("Plain", 0.0, 20.0), ("Painted", 4.0, 180.0)] {
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(intertwine.clone())]);
            if stroke > 0.0 {
                group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), stroke).into();
            }
            symbol(&mut d, name, vec![group, whole.clone()]);
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
            let n = instance(&mut d, name, Affine::scale_non_uniform(2.0, 1.0));
            let got = n.geometric_bounds_with(&d.symbol_boxes()).unwrap();
            assert!(near(got, Rect::new(0.0, 0.0, right, 40.0)), "{name}: {got:?}");
        }
    }

    #[test]
    fn a_hidden_only_sliced_intertwine_adds_no_geometric_bounds() {
        let mut d = Document::new(400.0, 200.0);
        let left = Rect::new(5.0, 5.0, 20.0, 9.0);
        let shown = rect(&mut d, left, 0.0);
        let member = hidden(rect(&mut d, Rect::new(10.0, 5.0, 90.0, 35.0), 0.0));
        let intertwine = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member)] });
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 40.0), 0.0));
        symbol(&mut d, "Sliced", vec![shown, intertwine, frame]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Sliced", Affine::scale_non_uniform(2.0, 1.0));
        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            let got = n.geometric_bounds_with(&boxes).unwrap();
            assert!(near(got, left), "{got:?}, expected {left:?}");
        }
    }

    fn sliced_grid(d: &mut Document, join: crate::LineJoin) {
        let mut tile = rect(d, Rect::new(0.0, 0.0, 10.0, 10.0), 10.0);
        tile.appearance.stroke_mut().unwrap().join = join;
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(tile)], 5.0, 5.0)));
        let frame = hidden(rect(d, Rect::new(0.0, 0.0, 100.0, 40.0), 0.0));
        symbol(d, "Sliced", vec![grid, frame]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
    }

    /// A Grid keeps its spacing even when the guides stretch it to one side, so its lower tiles move
    /// down into the room that its stroke leaves in the clip groups, and count as far as that goes.
    #[test]
    fn the_geometric_box_of_a_grid_across_the_guides_holds_the_tiles_as_laid_out_again() {
        // The middle cell stretches by 5 across, from x -100, and the spacing grows by √5.
        let gap = 5.0 * 5.0_f64.sqrt();
        let right = -100.0 + 3.0 * 50.0 + 2.0 * gap;
        let tiles = 3.0 * 10.0 + 2.0 * gap;
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        // Half the stroke is 5 pt. A miter join leaves room for spikes of 10 times that, more than the
        // tiles need, and a round join cuts them off.
        for (join, room) in [(crate::LineJoin::Miter, 50.0), (crate::LineJoin::Round, 5.0)] {
            let mut d = Document::new(400.0, 200.0);
            sliced_grid(&mut d, join);
            let n = instance(&mut d, "Sliced", xf);
            let measured = d.symbol_boxes();
            let art = measured.symbol_art("Sliced").unwrap();
            let drawn = measured.slice_map("Sliced", xf).unwrap().place(art, &d).geometric_bounds().unwrap();
            assert!((drawn.y1 - (40.0 + room)).abs() < 1e-6, "{join:?}: the clip groups drawn end at {drawn:?}");
            let expected = Rect::new(0.0, 0.0, right, tiles.min(40.0 + room));
            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
                let got = n.geometric_bounds_with(&boxes).unwrap();
                assert!(near(got, expected), "{join:?}: {got:?}, expected {expected:?}");
            }
        }
    }

    #[test]
    fn a_grid_that_fills_the_slice_frame_is_measured_after_placement() {
        let mut d = Document::new(400.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![tile], 5.0, 5.0)));
        symbol(&mut d, "Sliced", vec![grid]);
        d.set_symbol_nine_slice("Sliced", crate::SymbolNineSlice::new(0.0, 0.25, 0.0, 0.25));
        let xf = Affine::scale_non_uniform(0.5, 1.0);
        let n = instance(&mut d, "Sliced", xf);
        let boxes = d.symbol_boxes().with_exact_geometry();
        let art = boxes.art("Sliced").unwrap();
        assert!(near(art.geometric, art.frame));
        let placed = d.place_symbol_art("Sliced", boxes.symbol_art("Sliced").unwrap(), xf).unwrap();
        // The clips cover their cells, but narrowing the grid also reduces the row spacing.
        let drawn = placed.children().unwrap()[0]
            .children()
            .unwrap()
            .iter()
            .map(|cell| {
                let [clip, grid] = cell.children().unwrap().as_slice() else { panic!("expected a clipped grid") };
                clip.geometric_bounds_with(&boxes).unwrap().intersect(grid.geometric_bounds_with(&boxes).unwrap())
            })
            .reduce(|a, b| a.union(b))
            .unwrap();
        assert!(drawn.y1 < art.geometric.y1);
        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            let got = n.geometric_bounds_with(&boxes).unwrap();
            assert!(near(got, drawn), "{got:?}, expected {drawn:?}");
            let corners = n.drawn_corners(&boxes).unwrap();
            let want = [(drawn.x0, drawn.y0), (drawn.x1, drawn.y0), (drawn.x1, drawn.y1), (drawn.x0, drawn.y1)].map(Point::from);
            assert!(near_corners(corners, want), "{corners:?}, expected {want:?}");
        }
        // Without the work to lay the grid out in each cell, the guides move the sides of its box.
        let limited = d.symbol_boxes();
        assert!(limited.art("Sliced").is_some());
        limited.geometric_work.set(Some(1));
        let [a, _, c, _] = n.drawn_corners(&limited).unwrap();
        assert!(near(Rect::from_points(a, c), Rect::new(0.0, 0.0, 20.0, 40.0)), "{a:?} to {c:?}");
        assert!(limited.geometric_work_limit_hit());
        let object = d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let bottom = crate::connector::Binding { object, port: crate::connector::Port::Bottom };
        let (at, _) = bottom.resolve(&d, &d.symbol_boxes()).unwrap();
        assert!(at.distance(Point::new(drawn.center().x, drawn.y1)) < 1e-6, "{at:?}, expected the bottom of {drawn:?}");
    }

    #[test]
    fn the_corners_of_a_sliced_grid_use_the_moved_sides_when_cell_copies_run_out() {
        let mut d = Document::new(400.0, 200.0);
        sliced_grid(&mut d, crate::LineJoin::Miter);
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let n = instance(&mut d, "Sliced", xf);
        let boxes = d.symbol_boxes();
        let art = boxes.art("Sliced").unwrap().geometric;
        let map = boxes.slice_map("Sliced", xf).unwrap();
        assert!(boxes.sliced_art("Sliced", None).is_some());
        let grid = &boxes.symbol_art("Sliced").unwrap().children().unwrap()[0];
        let most = boxes.in_art(|| map.for_geometric_box().most_placed_with(grid, &boxes));
        // The initial placement reservation fits, but measuring a cell needs another copy.
        boxes.copy_room.set(Some(most));

        let corners = n.drawn_corners(&boxes).unwrap();
        let want = [(art.x0, art.y0), (art.x1, art.y0), (art.x1, art.y1), (art.x0, art.y1)].map(|p| map.map_point(Point::from(p)));
        assert!(near_corners(corners, want), "{corners:?}, expected {want:?}");
        assert_eq!(boxes.copy_room.get(), Some(0));
        assert!(boxes.copy_limited.get());
        assert!(!boxes.geometric_work_limit_hit());
        assert!(boxes.sliced_instances.borrow().is_empty());
    }

    #[test]
    fn the_corners_of_a_sliced_overlap_clip_use_the_estimate_when_cell_copies_run_out() {
        let mut d = Document::new(400.0, 200.0);
        // The rounded path rebuilds when the middle cell stretches it.
        let points = [Point::new(30.0, 30.0), Point::new(70.0, 50.0), Point::new(30.0, 70.0)];
        let base = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let shape = crate::LiveShape::Path { base, radii: vec![2.0, 5.0, 2.0], kinds: vec![], radii_relative: false };
        let mut rounded = Node::path(d.alloc_id(), shape.to_path(), Appearance::default_art());
        let NodeKind::Path { live, .. } = &mut rounded.kind else { panic!("expected a path") };
        *live = Some(Box::new(shape));
        let wide = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 60.0), 0.0);
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(wide), Arc::new(rounded)]);
        mask.extras_mut().clip_intersect = true;
        let content = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        let frame = hidden(content.clone());
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        symbol(&mut d, "Masked", vec![clipped, frame]);
        d.set_symbol_nine_slice("Masked", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Masked", Affine::scale_non_uniform(2.0, 1.0));
        let boxes = d.symbol_boxes();
        assert!(!boxes.sliced_art("Masked", Some(&n)).unwrap().overlaps.is_empty());
        assert!(boxes.art("Masked").is_some());
        boxes.copy_room.set(Some(0));

        let corners = n.drawn_corners(&boxes).unwrap();
        let estimate = n.drawn_corners(&d.symbol_boxes().quick()).unwrap();
        let measured = n.drawn_corners(&d.symbol_boxes()).unwrap();
        assert!(near_corners(corners, estimate), "{corners:?}, expected {estimate:?}");
        assert!(!near_corners(estimate, measured), "{estimate:?}, measured {measured:?}");
        assert!(boxes.copy_limited.get());
        assert!(!boxes.geometric_work_limit_hit());
        assert!(boxes.sliced_instances.borrow().is_empty());
    }

    /// A turned instance lays out the Grid in its art along the page again, so its corners stay those of a
    /// row 40 pt wide and 10 pt tall.
    #[test]
    fn the_corners_of_a_turned_instance_of_a_grid_lie_round_the_row_it_draws() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let mut spec = RepeatSpec::grid(vec![tile], 5.0, 5.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 3);
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        symbol(&mut d, "Row", vec![grid]);
        let n = instance(&mut d, "Row", Affine::rotate(std::f64::consts::FRAC_PI_2));
        let boxes = d.symbol_boxes();
        let drawn = n.geometric_bounds_with(&boxes).unwrap();
        assert!((drawn.width() - 40.0).abs() < 1e-6 && (drawn.height() - 10.0).abs() < 1e-6, "{drawn:?}");
        let q = n.drawn_corners(&boxes).unwrap();
        let got = q[1..].iter().fold(Rect::from_points(q[0], q[0]), |b, p| b.union_pt(*p));
        assert!(near(got, drawn), "{got:?}, expected {drawn:?}");
    }

    /// Each cell lays out the Grid of a turned instance along the page, so the second tile across
    /// lies past the cells and the corners end at the first, 10 pt wide. An Intertwine whose hidden
    /// member reaches farther than its Grid also shows the tiles that move down into that room.
    #[test]
    fn the_corners_of_a_turned_grid_across_the_guides_lie_where_its_cells_end() {
        for with_hidden in [false, true] {
            let mut d = Document::new(400.0, 200.0);
            let tile = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
            let mut art = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![tile], 5.0, 5.0)));
            if with_hidden {
                let unseen = hidden(rect(&mut d, Rect::new(0.0, 0.0, 90.0, 40.0), 0.0));
                art = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(art), Arc::new(unseen)] });
            }
            let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 40.0), 0.0));
            symbol(&mut d, "Sliced", vec![art, frame]);
            d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
            let turn = Affine::rotate(std::f64::consts::FRAC_PI_2);
            let xf = turn * Affine::scale_non_uniform(0.75, 1.0);
            let n = instance(&mut d, "Sliced", xf);
            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
                // A quarter turn keeps a box along the page a box along the instance.
                let drawn = n.geometric_bounds_with(&boxes).unwrap();
                assert!((drawn.width() - 10.0).abs() < 1e-6, "hidden member {with_hidden}: {drawn:?}");
                // The guides map the right side of the Grid from 40 to 32.5.
                assert_eq!(drawn.height() > 32.5 + 1e-6, with_hidden, "{drawn:?}");
                let q = n.drawn_corners(&boxes).unwrap();
                let got = q[1..].iter().fold(Rect::from_points(q[0], q[0]), |b, p| b.union_pt(*p));
                assert!(near(got, drawn), "hidden member {with_hidden}: {got:?}, expected {drawn:?}");
            }
        }
    }

    #[test]
    fn cells_of_a_sliced_grid_are_not_placed_once_measuring_them_uses_up_the_work() {
        let mut d = Document::new(400.0, 200.0);
        sliced_grid(&mut d, crate::LineJoin::Miter);
        let boxes = d.symbol_boxes();
        let art = boxes.symbol_art("Sliced").unwrap();
        let map = boxes.slice_map("Sliced", Affine::scale_non_uniform(3.0, 1.0)).unwrap().for_geometric_box();
        let cells = || boxes.in_art(|| map.place_with(art, &boxes)).children().unwrap()[0].children().unwrap().len();
        assert!(cells() > 1);
        for work in [Some(0), None] {
            boxes.geometric_work.set(work);
            assert_eq!(cells(), 0, "starting work: {work:?}");
            assert!(boxes.geometric_work_limit_hit());
        }
    }

    #[test]
    fn cells_of_a_sliced_grid_use_copy_work_when_measuring_drawn_envelopes() {
        let mut d = Document::new(400.0, 200.0);
        sliced_grid(&mut d, crate::LineJoin::Miter);
        let boxes = d.symbol_boxes().quick().with_drawn_envelopes();
        let art = boxes.symbol_art("Sliced").unwrap();
        let map = boxes.slice_map("Sliced", Affine::scale_non_uniform(3.0, 1.0)).unwrap().for_geometric_box();
        let before = boxes.copies_left.get().unwrap();
        boxes.geometric_work.set(None);

        let placed = boxes.in_art(|| map.place_with(art, &boxes));
        assert!(placed.children().unwrap()[0].children().unwrap().len() > 1);
        assert!(boxes.copies_left.get().unwrap() < before);
        assert!(!boxes.copy_refused.get());
        assert!(boxes.geometric_work_limit_hit());
    }

    #[test]
    fn measuring_a_sliced_grid_requires_work_in_each_cell() {
        let mut d = Document::new(400.0, 200.0);
        sliced_grid(&mut d, crate::LineJoin::Miter);
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let n = instance(&mut d, "Sliced", xf);
        let boxes = d.symbol_boxes();
        assert!(boxes.art("Sliced").is_some());
        let art = boxes.symbol_art("Sliced").unwrap();
        let map = boxes.slice_map("Sliced", xf).unwrap().for_geometric_box();
        let pieces = boxes.in_art(|| map.most_placed_with(art, &boxes));
        let authored = placement_work(art, false, true, false);
        let before = boxes.geometric_work.get().unwrap();
        assert!(n.geometric_bounds_with(&boxes).is_some());
        let used = before - boxes.geometric_work.get().unwrap();
        let placed = boxes.in_art(|| map.place_with(art, &boxes));
        let placed = boxes.pruned(&placed).unwrap_or(placed);
        let tree_work = placement_work(&placed, false, false, false);
        assert!(used > authored + pieces + tree_work, "used {used}, before cell work {}", authored + pieces + tree_work);

        let limited = d.symbol_boxes();
        assert!(limited.art("Sliced").is_some());
        limited.geometric_work.set(Some(authored + pieces + 1));
        assert!(n.geometric_bounds_with(&limited).is_some());
        assert!(limited.geometric_work_limit_hit());

        let drawn_boxes = || {
            let boxes = d.symbol_boxes().quick().with_drawn_envelopes();
            assert!(boxes.art("Sliced").is_some());
            boxes
        };
        let limited = drawn_boxes();
        let art_work = crate::pattern::placed_copy_work(&[limited.drawn_art("Sliced", art)], &limited);
        let pieces = map.most_placed_with(art, &limited);
        limited.copies_left.set(Some(art_work + pieces));
        assert!(n.geometric_bounds_with(&limited).is_some());
        assert_eq!(limited.copies_left.get(), Some(0), "the initial placement reservation fits");
        assert!(limited.shrunk_boxes.borrow().is_empty());

        let full = drawn_boxes();
        assert!(n.geometric_bounds_with(&full).is_some());
        assert_eq!(full.shrunk_boxes.borrow().len(), 1);
    }

    /// Making room for the tiles of a Grid that the guides can shrink leaves out the stroke of the
    /// gradient-filled path beside it.
    #[test]
    fn the_room_for_shrunk_grids_in_sliced_art_leaves_out_strokes() {
        let mut d = Document::new(400.0, 200.0);
        let whole = Rect::new(0.0, 0.0, 100.0, 40.0);
        let mut shaded = rect(&mut d, whole, 10.0);
        shaded.appearance.set_fill(gradient());
        let tile = Arc::new(rect(&mut d, Rect::new(40.0, 12.0, 42.0, 14.0), 0.0));
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![tile], 2.0, 2.0)));
        symbol(&mut d, "Sliced", vec![shaded, grid]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        let n = instance(&mut d, "Sliced", wide);
        let boxes = d.symbol_boxes().quick().with_drawn_envelopes();
        let got = n.geometric_bounds_with(&boxes).unwrap();
        assert!(near(got, wide.transform_rect_bbox(whole)), "{got:?}");
        assert_eq!(boxes.shrunk_boxes.borrow().len(), 1, "the art is placed to measure its Grid");
    }

    #[test]
    fn an_instance_across_a_guide_of_sliced_art_that_hides_objects_stays_in_the_box() {
        // The guides place the bar's instance whole by the middle cell, which stretches it.
        let mut d = Document::new(400.0, 200.0);
        let bar = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        symbol(&mut d, "Bar", vec![bar]);
        let inner = instance(&mut d, "Bar", Affine::IDENTITY);
        let far = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Sliced", vec![inner, far]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let n = instance(&mut d, "Sliced", xf);
        let art = d.symbols.iter().find(|s| s.name == "Sliced").map(|s| Arc::clone(&s.art)).unwrap();
        let placed = d.place_symbol_art("Sliced", &art, xf).unwrap();
        let boxes = d.symbol_boxes();
        let instances = placed.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::SymbolInstance { .. }));
        let drawn = instances.fold(None, |acc, c| craft_geom::union_opt(acc, c.geometric_bounds_with(&boxes)));
        let drawn = drawn.unwrap();
        assert!(drawn.x0 < 0.0, "the bar is stretched past the frame's left edge: {drawn:?}");
        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            for b in [n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap()] {
                assert_eq!(b.union(drawn.inflate(-1e-6, -1e-6)), b, "{b:?} holds {drawn:?}");
            }
        }
    }

    /// The corners that quick boxes and boxes past the work limit estimate hold the bar that the
    /// guides place in one piece, turned and mirrored with the instance.
    #[test]
    fn estimated_corners_of_sliced_art_hold_an_instance_placed_across_a_guide() {
        let mut d = Document::new(400.0, 200.0);
        let bar = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        symbol(&mut d, "Bar", vec![bar]);
        let inner = instance(&mut d, "Bar", Affine::IDENTITY);
        let far = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Sliced", vec![inner, far]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let wide = Affine::scale_non_uniform(3.0, 1.0);
        // The guides lie at x 10 and 30. The 20 pt between them grow to 100, so the middle cell places
        // the bar from x -15 to 85, while its corners map to x 5 and 85.
        let drawn = Rect::new(-15.0, 0.0, 85.0, 10.0);
        let art = d.symbols.iter().find(|s| s.name == "Sliced").map(|s| Arc::clone(&s.art)).unwrap();
        let placed = d.place_symbol_art("Sliced", &art, wide).unwrap();
        let bar = placed.children().unwrap().iter().find(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })).unwrap();
        assert!(near(bar.geometric_bounds_with(&d.symbol_boxes()).unwrap(), drawn), "the bar as drawn");
        for place in [Affine::IDENTITY, Affine::translate((30.0, 20.0)) * Affine::rotate(0.5), Affine::scale_non_uniform(-1.0, 1.0)] {
            let n = instance(&mut d, "Sliced", place * wide);
            // The box of the corners along the axes of the instance.
            let span = |boxes: &SymbolBoxes| {
                let q = n.drawn_corners(boxes).unwrap().map(|p| place.inverse() * p);
                q[1..].iter().fold(Rect::from_points(q[0], q[0]), |b, p| b.union_pt(*p))
            };
            let limited = d.symbol_boxes();
            limited.geometric_work.set(Some(0));
            for boxes in [d.symbol_boxes().quick(), limited] {
                let got = span(&boxes);
                assert_eq!(got.union(drawn.inflate(-1e-6, -1e-6)), got, "{place:?}: {got:?} holds {drawn:?}");
            }
            let got = span(&d.symbol_boxes());
            assert!(near(got, drawn), "{place:?}, measured: {got:?}, not {drawn:?}");
        }
    }

    #[test]
    fn estimated_corners_of_sliced_art_leave_out_a_hidden_instance_and_count_an_overriding_pattern() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let shown = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        let unseen = hidden(instance(&mut d, "Tile", Affine::IDENTITY));
        symbol(&mut d, "Sliced", vec![shown, frame, unseen]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let mut n = instance(&mut d, "Sliced", Affine::scale_non_uniform(3.0, 1.0));
        let estimate = |n: &Node| {
            let [a, _, c, _] = n.drawn_corners(&d.symbol_boxes().quick()).unwrap();
            Rect::from_points(a, c)
        };
        // The path is cut at the guides, so it ends where they place its corners.
        let got = estimate(&n);
        assert!(near(got, Rect::new(5.0, 0.0, 85.0, 10.0)), "{got:?}");
        // The middle cell places a path painted with a pattern of symbol art from x -15 to 85.
        let pattern = Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY };
        n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0], fill: Some(pattern), ..Default::default() }];
        let unknown = estimate(&n);
        assert!(near(unknown, Rect::new(5.0, 0.0, 85.0, 10.0)), "a pattern the document lacks draws no symbol art: {unknown:?}");
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let [a, _, c, _] = n.drawn_corners(&d.symbol_boxes().quick()).unwrap();
        let got = Rect::from_points(a, c);
        assert!(got.x0 <= -15.0 + 1e-6 && got.x1 >= 85.0 - 1e-6, "{got:?}");
    }

    /// The box of the corners of `n` in each kind of box: measured, exact, quick and past the work
    /// limit.
    fn corner_boxes(d: &Document, n: &Node) -> [Rect; 4] {
        let limited = d.symbol_boxes();
        limited.geometric_work.set(Some(0));
        [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick(), limited].map(|boxes| {
            let [a, _, c, _] = n.drawn_corners(&boxes).unwrap();
            Rect::from_points(a, c)
        })
    }

    /// Whether the corners `got` lie at `want`.
    fn near_corners(got: [Point; 4], want: [Point; 4]) -> bool {
        got.iter().zip(want).all(|(a, b)| a.distance(b) < 1e-6)
    }

    /// The geometric box of `n` measured by default, exact and quick boxes.
    fn page_boxes(d: &Document, n: &Node) -> [Rect; 3] {
        [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick()].map(|boxes| n.geometric_bounds_with(&boxes).unwrap())
    }

    /// The box of an instance follows the guides of an instance in its art, also through a symbol
    /// between them, whether or not an override paints it.
    #[test]
    fn an_instance_of_art_that_holds_a_sliced_instance_is_measured_as_the_guides_place_it() {
        // Twice as wide, the right cell of the panel keeps its 25 pt, so the art that ends 20 pt before
        // the panel's frame does ends at x 180. The evenly scaled box ends at 160.
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 0.0), hidden(rect(&mut d, Rect::new(90.0, 0.0, 100.0, 40.0), 0.0))];
        symbol(&mut d, "Panel", art);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let panel = instance(&mut d, "Panel", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![panel]);
        let holder = instance(&mut d, "Holder", Affine::IDENTITY);
        symbol(&mut d, "Outer", vec![holder]);
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        let drawn = Rect::new(0.0, 0.0, 180.0, 40.0);
        let placings = [Affine::IDENTITY, Affine::translate((30.0, 20.0)) * Affine::rotate(0.5), Affine::scale_non_uniform(-1.0, 1.0)];
        for name in ["Panel", "Holder", "Outer"] {
            for place in placings {
                let n = instance(&mut d, name, place * wide);
                let want = place.transform_rect_bbox(drawn);
                for got in page_boxes(&d, &n) {
                    assert!(near(got, want), "{name}, {place:?}: {got:?}, not {want:?}");
                }
                let limited = d.symbol_boxes();
                limited.geometric_work.set(Some(0));
                for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick(), limited] {
                    let got = n.drawn_corners(&boxes).unwrap();
                    let want = [(0.0, 0.0), (180.0, 0.0), (180.0, 40.0), (0.0, 40.0)].map(|p| place * Point::from(p));
                    assert!(near_corners(got, want), "{name}, {place:?}: {got:?}, not {want:?}");
                }
            }
            // A shear along one axis keeps the art at its natural size, so the guides move nothing.
            let sheared = instance(&mut d, name, Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0]));
            for boxes in [d.symbol_boxes(), d.symbol_boxes().quick()] {
                let got = sheared.drawn_corners(&boxes).unwrap();
                let want = [(0.0, 0.0), (80.0, 0.0), (120.0, 40.0), (40.0, 40.0)].map(Point::from);
                assert!(near_corners(got, want), "{name}, sheared: {got:?}");
            }
            // At its natural size the art is drawn as it is.
            let n = instance(&mut d, name, Affine::IDENTITY);
            assert_eq!(page_boxes(&d, &n), [Rect::new(0.0, 0.0, 80.0, 40.0); 3], "{name}");
        }
    }

    #[test]
    fn nested_slice_search_stops_at_its_object_budget() {
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 0.0), hidden(rect(&mut d, Rect::new(90.0, 0.0, 100.0, 40.0), 0.0))];
        symbol(&mut d, "Panel", art);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let panel = instance(&mut d, "Panel", Affine::IDENTITY);
        let mut child = "Holder".to_string();
        symbol(&mut d, &child, vec![panel]);
        // Each choice adds a distinct bit to the total shear. Every product keeps the second
        // axis and the area, so the panel stays at its natural size (`keeps_size`).
        for level in 0..20 {
            let name = format!("Holder {level}");
            let step = 2.0_f64.powi(level - 20);
            let art = [step, 2.0 * step].map(|y| instance(&mut d, &child, Affine::new([1.0, y, 0.0, 1.0, 0.0, 0.0])));
            symbol(&mut d, &name, Vec::from(art));
            child = name;
        }
        assert!(d.symbol_boxes().nested_instances_use_guides(&child, Affine::IDENTITY));
    }

    #[test]
    fn a_size_preserving_shear_measures_nested_instances_through_the_guides_that_cut_them() {
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 0.0), hidden(rect(&mut d, Rect::new(90.0, 0.0, 100.0, 40.0), 0.0))];
        symbol(&mut d, "Panel", art);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let wide = instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        symbol(&mut d, "Scaled holder", vec![wide]);
        let panel = instance(&mut d, "Panel", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![panel]);
        let scaled_holder = instance(&mut d, "Scaled holder", Affine::IDENTITY);
        symbol(&mut d, "Outer", vec![scaled_holder]);

        let shear = Affine::new([1.0, 0.75, 0.0, 1.0, 0.0, 0.0]);
        let cut = [(0.0, 0.0), (184.0, 138.0), (184.0, 178.0), (0.0, 40.0)];
        let uncut = [(0.0, 0.0), (80.0, 60.0), (80.0, 100.0), (0.0, 40.0)];
        for (name, want) in [("Scaled holder", cut), ("Outer", cut), ("Holder", uncut)] {
            let n = instance(&mut d, name, shear);
            let want = want.map(Point::from);
            for boxes in [d.symbol_boxes(), d.symbol_boxes().quick()] {
                let got = n.drawn_corners(&boxes).unwrap();
                assert!(near_corners(got, want), "{name}: {got:?}, expected {want:?}");
            }
        }

        // The panel uses its guides in the holder. The shear leaves it with just a rotation.
        let turn = Affine::new([0.8, 0.6, -0.6, 0.8, 0.0, 0.0]);
        let authored = shear.inverse() * turn;
        let panel = instance(&mut d, "Panel", authored);
        symbol(&mut d, "Cut holder", vec![panel]);
        let n = instance(&mut d, "Cut holder", shear);
        let boxes = d.symbol_boxes();
        assert!(boxes.slice_map("Panel", authored).is_some());
        assert!(boxes.slice_map("Panel", shear * authored).is_none());
        let got = n.drawn_corners(&boxes).unwrap();
        let want = [(-24.0, -18.0), (64.0, 48.0), (64.0, 98.0), (-24.0, 32.0)].map(Point::from);
        assert!(near_corners(got, want), "{got:?}, expected {want:?}");
    }

    /// The middle cell places an instance in the art in one piece, so it can draw past the frame. That
    /// counts in the box without hidden objects in the art too.
    #[test]
    fn an_instance_placed_whole_past_the_frame_of_sliced_art_counts_in_the_box() {
        let mut d = Document::new(400.0, 200.0);
        let bar = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        symbol(&mut d, "Bar", vec![bar]);
        let bar = instance(&mut d, "Bar", Affine::IDENTITY);
        let back = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0);
        symbol(&mut d, "Sliced", vec![back, bar]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let sliced = instance(&mut d, "Sliced", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![sliced]);
        // The guides lie at x 10 and 30, and the 20 pt between them grow to 100, so the bar is drawn
        // from x -15 to 85 over the back, which is drawn from 0 to 120.
        let drawn = Rect::new(-15.0, 0.0, 120.0, 10.0);
        for name in ["Sliced", "Holder"] {
            for place in [Affine::IDENTITY, Affine::rotate(0.5), Affine::scale_non_uniform(-1.0, 1.0)] {
                let n = instance(&mut d, name, place * Affine::scale_non_uniform(3.0, 1.0));
                let want = place.transform_rect_bbox(drawn);
                for got in page_boxes(&d, &n) {
                    assert!(near(got, want), "{name}, {place:?}: {got:?}, not {want:?}");
                }
            }
        }
    }

    #[test]
    fn a_pattern_override_moves_the_corners_only_when_its_tile_draws_symbol_art() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile.clone()]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Paths", vec![Arc::new(tile)]));
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        // The stroke does not count in the corners.
        let shown = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 4.0);
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        let mut patterned = shown.clone();
        patterned.appearance.set_fill(Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY });
        symbol(&mut d, "Plain", vec![shown, frame.clone()]);
        symbol(&mut d, "Patterned", vec![patterned, frame]);
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        // The guides lie at x 10 and 30, and the 20 pt between them grow to 100. A path cut or
        // clipped at them is drawn from x 5 to 85, and one placed whole by the middle cell from -15.
        let (cut, whole) = (Rect::new(5.0, 0.0, 85.0, 10.0), Rect::new(-15.0, 0.0, 85.0, 10.0));
        let cases = [
            ("Plain", None, cut),
            ("Plain", Some(pattern("Paths")), cut),
            ("Plain", Some(pattern("Symbols")), whole),
            ("Patterned", None, whole),
            ("Patterned", Some(pattern("Paths")), cut),
            ("Patterned", Some(Paint::solid(Color::BLACK)), cut),
        ];
        for (name, fill, drawn) in cases {
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
            let mut n = instance(&mut d, name, Affine::scale_non_uniform(3.0, 1.0));
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0], fill: fill.clone(), ..Default::default() }];
            let [measured, exact, quick, limited] = corner_boxes(&d, &n);
            for got in [measured, exact, quick].into_iter().chain(page_boxes(&d, &n)) {
                assert!(near(got, drawn), "{name} with {fill:?}: {got:?}, not {drawn:?}");
            }
            // The stroke counts in the visual box, which holds the path where the guides place it.
            let visual = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
            let stroked = drawn.inflate(2.0, 2.0);
            assert!(near(visual.union(stroked), visual), "{name} with {fill:?}: {visual:?} holds the stroke round {drawn:?}");
            if name == "Patterned" && fill == Some(Paint::solid(Color::BLACK)) {
                assert!(near(visual.union(stroked), stroked), "{visual:?} extends past {stroked:?}");
            }
            let turn = Affine::rotate(0.5);
            let mut turned = n.clone();
            turned.kind = NodeKind::SymbolInstance { symbol: name.into(), xf: turn * Affine::scale_non_uniform(3.0, 1.0) };
            for got in page_boxes(&d, &turned) {
                let want = turn.transform_rect_bbox(drawn);
                assert!(near(got, want), "{name} with {fill:?}, turned: {got:?}, not {want:?}");
            }
            // Past the work limit the overridden art is not searched, and the box holds it.
            assert!(near(limited.union(drawn), limited), "{name} with {fill:?}: {limited:?} holds {drawn:?}");
            if name == "Plain" && fill.is_none() {
                assert!(near(limited, drawn), "{name} with {fill:?}, past the limit: {limited:?}");
            }
        }
        // A generated Repeater color replaces the pattern, so the guides cut the path.
        let mut n = instance(&mut d, "Patterned", Affine::scale_non_uniform(3.0, 1.0));
        n.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        let [measured, _, quick, _] = corner_boxes(&d, &n);
        assert!(near(measured, cut) && near(quick, cut), "one color: {measured:?}, quick {quick:?}");
        check_repeater_paints(&mut d, pattern("Symbols"), cut, whole);
        // With Don't Fill Open Paths on, an open path does not draw the pattern.
        let line = craft_geom::SubPath::polyline(&[Point::new(5.0, 0.0), Point::new(25.0, 0.0), Point::new(25.0, 10.0)], false);
        let open =
            Node::path(d.alloc_id(), craft_geom::PathData::single(line), Appearance::basic(pattern("Symbols"), Paint::solid(Color::BLACK), 1.0));
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Open", vec![open, frame]);
        d.set_symbol_nine_slice("Open", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Open", Affine::scale_non_uniform(3.0, 1.0));
        for (withheld, drawn) in [(false, whole), (true, cut)] {
            d.setup.dont_fill_open_paths = withheld;
            for got in corner_boxes(&d, &n).into_iter().chain(page_boxes(&d, &n)) {
                assert!(near(got, drawn), "fill held back {withheld}: {got:?}, not {drawn:?}");
            }
        }
        // The art and the tiles that a placed document brings keep the fills of their open paths,
        // since they follow the setting of their own file.
        let art = d.symbols.iter().find(|s| s.name == "Open").map(|s| Arc::clone(&s.art)).unwrap();
        let open = Arc::clone(&art.children().unwrap()[0]);
        d.symbols.push(Symbol { dynamic: false, name: "placed:file/Open".into(), art });
        d.set_symbol_nine_slice("placed:file/Open", Some(crate::SymbolNineSlice::default()));
        d.patterns.push(crate::PatternDef::new("placed:file/Tile", vec![Arc::clone(&open)]));
        d.patterns.push(crate::PatternDef::new("Tile of this file", vec![open]));
        let placed = instance(&mut d, "placed:file/Open", Affine::scale_non_uniform(3.0, 1.0));
        let mut tiled = |tile: &str| {
            let mut n = instance(&mut d, "Plain", Affine::scale_non_uniform(3.0, 1.0));
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0], fill: Some(pattern(tile)), ..Default::default() }];
            n
        };
        let cases = [(placed, whole), (tiled("placed:file/Tile"), whole), (tiled("Tile of this file"), cut)];
        for (i, (n, drawn)) in cases.iter().enumerate() {
            let [measured, exact, quick, _] = corner_boxes(&d, n);
            for got in [measured, exact, quick] {
                assert!(near(got, *drawn), "case {i}: {got:?}, not {drawn:?}");
            }
        }
    }

    /// A Repeater can paint a sliced instance directly or through an unsliced holder. Each set of
    /// boxes measures both copies to check that it keeps their placements apart.
    fn check_repeater_paints(d: &mut Document, pattern: Paint, cut: Rect, whole: Rect) {
        let wide = Affine::scale_non_uniform(3.0, 1.0);
        let plain = instance(d, "Plain", wide);
        symbol(d, "Holder", vec![plain]);
        for (name, scale) in [("Plain", wide), ("Holder", Affine::IDENTITY)] {
            for place in [Affine::IDENTITY, Affine::rotate(0.5)] {
                let copies = [(Paint::solid(Color::BLACK), cut), (pattern.clone(), whole)].map(|(paint, drawn)| {
                    let mut n = instance(d, name, place * scale);
                    n.extras_mut().repeater_color = Some(Box::new(paint));
                    (n, drawn)
                });
                for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry(), d.symbol_boxes().quick()] {
                    for (n, drawn) in &copies {
                        let got = n.geometric_bounds_with(&boxes).unwrap();
                        let want = place.transform_rect_bbox(*drawn);
                        assert!(near(got, want), "{name}, {place:?}: {got:?}, expected {want:?}");
                        let got = n.drawn_corners(&boxes).unwrap();
                        let Rect { x0, y0, x1, y1 } = *drawn;
                        let want = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|p| place * Point::from(p));
                        assert!(near_corners(got, want), "{name}, {place:?}: {got:?}, expected {want:?}");
                        // The stroke reaches 2 pt past the path, times the scale of the instance's strokes.
                        for k in [1.0, 2.0] {
                            let mut n = n.clone();
                            n.extras_mut().art_stroke_scale = (k != 1.0).then_some(k);
                            let stroked = place.transform_rect_bbox(*drawn).inflate(2.0 * k, 2.0 * k);
                            let got = n.visual_bounds_with(&boxes).unwrap();
                            assert!(near(got.union(stroked), got), "{name}, {place:?}, strokes times {k}: {got:?} holds {stroked:?}");
                        }
                    }
                }
            }
        }
    }

    /// The box measured along the axes of a turned instance holds the art as its override paints it.
    #[test]
    fn a_pattern_override_counts_in_the_visual_box_along_the_axes_of_an_instance() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let shown = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 4.0);
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Plain", vec![shown, frame]);
        d.set_symbol_nine_slice("Plain", Some(crate::SymbolNineSlice::default()));
        let turn = Affine::rotate(0.5);
        let mut n = instance(&mut d, "Plain", turn * Affine::scale_non_uniform(3.0, 1.0));
        let fill = Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY };
        n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0], fill: Some(fill), ..Default::default() }];
        // The middle cell places the path whole from x -15 to 85, and the stroke adds 2 pt.
        let stroked = Rect::new(-17.0, -2.0, 87.0, 12.0);
        let got = n.bounds_in_frame(&d.symbol_boxes(), turn.inverse(), true).unwrap();
        assert!(near(got.union(stroked), got), "{got:?} holds {stroked:?}");
    }

    /// An estimate copies the art it places, so it is not made without room for that copy, and then
    /// takes nothing from the work of later estimates.
    #[test]
    fn an_estimate_of_nested_sliced_art_needs_room_for_its_copy() {
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), 0.0), hidden(rect(&mut d, Rect::new(90.0, 0.0, 100.0, 40.0), 0.0))];
        symbol(&mut d, "Panel", art);
        d.set_symbol_nine_slice("Panel", Some(crate::SymbolNineSlice::default()));
        let panel = instance(&mut d, "Panel", Affine::IDENTITY);
        symbol(&mut d, "Holder", vec![panel]);
        let wide = Affine::scale_non_uniform(2.0, 1.0);
        let n = instance(&mut d, "Holder", wide);
        for (room, expected) in [(None, Some(Rect::new(0.0, 0.0, 180.0, 40.0))), (Some(0), None)] {
            let boxes = d.symbol_boxes().quick();
            boxes.art("Holder").unwrap();
            let before = boxes.estimate_work.get();
            boxes.copy_room.set(room);
            let got = boxes.scaled_estimate(&n, "Holder", None, wide);
            assert_eq!(got, expected, "room {room:?}");
            assert_eq!(boxes.estimate_work.get() == before, expected.is_none(), "room {room:?}");
        }
    }

    /// An instance's opacity override that shows or hides type whose path draws symbol art moves the
    /// corners as it moves the placed art, whether it changes the type, a group that is placed as one
    /// object or the object that the type masks. The opacity of a group whose members are placed one by
    /// one, and of a path the guides cut, moves nothing.
    #[test]
    fn an_opacity_override_moves_the_corners_when_it_shows_or_hides_a_type_path() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let frame = Rect::new(0.0, 0.0, 40.0, 10.0);
        let mut text = crate::TextObject::point(Point::ZERO, "Label", crate::CharStyle::default());
        text.kind = crate::TextKind::Area { frame: shapes::rectangle(frame) };
        text.xf = Affine::IDENTITY;
        let pattern = Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY };
        text.type_path_paint = Some(Box::new(Appearance::basic(pattern, Paint::None, 0.0)));
        let mut clear = text.clone();
        clear.type_path_paint.as_mut().unwrap().fill_mut().unwrap().opacity = 0.0;
        let clear = Node::new(d.alloc_id(), NodeKind::Text(Box::new(clear)));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        let mut masked = Node::path(d.alloc_id(), shapes::rectangle(frame), Appearance::basic(gradient, Paint::None, 0.0));
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(text.clone(), true)));
        // The guides place the members of a group one by one down to this depth, and a group there as
        // one object.
        let depth = MAX_SLICE_DEPTH as usize;
        let deep = Node::group(d.alloc_id(), vec![Arc::new(text.clone())]);
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        // The guides lie at x 10 and 30, and the 20 pt between them grow to 100. Art drawn in each cell
        // fills x 0 to 120, and art placed whole by the middle cell x -40 to 160.
        let (cut, whole) = (Rect::new(0.0, 0.0, 120.0, 10.0), Rect::new(-40.0, 0.0, 160.0, 10.0));
        let mut unmasked = masked.clone();
        if let Some(mask) = &mut unmasked.extras_mut().mask {
            mask.disabled = true;
        }
        let plain = rect(&mut d, frame, 0.0);
        // Each object, how many groups are around it, and how it is placed when its opacity does not
        // decide that.
        let objects = [
            ("Root", &text, 0, None),
            ("Member", &text, 1, None),
            ("Masked", &masked, 1, None),
            ("Deep", &deep, depth, None),
            ("Group", &deep, 1, Some(whole)),
            ("Path", &plain, 1, Some(cut)),
            ("Disabled mask", &unmasked, 1, Some(cut)),
            ("Clear type path", &clear, 1, Some(cut)),
        ];
        for (name, object, levels, always) in objects {
            for stored in [0.0, 1.0] {
                let mut art = object.clone();
                art.opacity = stored;
                for _ in 0..levels {
                    art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                }
                let name = format!("{name} {stored}");
                d.symbols.push(Symbol { dynamic: true, name: name.clone(), art: Arc::new(art.clone()) });
                d.set_symbol_nine_slice(&name, Some(crate::SymbolNineSlice::default()));
                let cases = [None, Some(0.0), Some(0.5), Some(1.0)].map(|opacity| {
                    let mut n = instance(&mut d, &name, xf);
                    n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0; levels], opacity, ..Default::default() }];
                    (n, opacity)
                });
                let kept = d.symbol_boxes().quick();
                for (n, opacity) in &cases {
                    let what = format!("{name} with {opacity:?}");
                    let drawn = always.unwrap_or(if opacity.unwrap_or(stored) > 0.0 { whole } else { cut });
                    let placed = d.place_symbol_art(&name, &crate::symbol_overrides::dynamic_art(&art, n), xf).unwrap();
                    let placed = placed.geometric_bounds().unwrap();
                    assert!(near(placed, drawn), "{what}, placed: {placed:?}, not {drawn:?}");
                    let [a, _, c, _] = n.drawn_corners(&kept).unwrap();
                    let [measured, exact, quick, limited] = corner_boxes(&d, n);
                    for got in [Rect::from_points(a, c), measured, exact, quick] {
                        assert!(near(got, drawn), "{what}: {got:?}, not {drawn:?}");
                    }
                    // Past the work limit the overridden art is not searched, and the box holds it.
                    assert!(near(limited.union(drawn), limited), "{what}: {limited:?} holds {drawn:?}");
                    if always == Some(cut) {
                        assert!(near(limited, cut), "{what}, past the limit: {limited:?}");
                    }
                }
                let searches = if always.is_some() { 1 } else { 2 };
                assert_eq!(kept.sliced_arts.borrow().len(), searches, "{name}: opacities that place the art alike share a search");
            }
        }
    }

    /// The kept box of a Mirror Repeat of a row is measured again when the tile of a pattern in the
    /// symbol it repeats starts to draw symbol art.
    #[test]
    fn kept_boxes_of_turned_repeats_follow_the_tiles_of_patterns() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile.clone()]);
        d.patterns.push(crate::PatternDef::new("Fill", vec![Arc::new(tile)]));
        let mut patterned = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        patterned.appearance.set_fill(Paint::Pattern { pattern: "Fill".into(), xf: Affine::IDENTITY });
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Patterned", vec![patterned, frame]);
        d.set_symbol_nine_slice("Patterned", Some(crate::SymbolNineSlice::default()));

        let source = instance(&mut d, "Patterned", Affine::scale_non_uniform(3.0, 1.0));
        let mut row = RepeatSpec::grid(vec![Arc::new(source)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a Grid") };
        (*rows, *cols) = (1, 2);
        let row = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(row)));
        let mirror = RepeatSpec { kind: RepeatKind::Mirror { angle: 90.0, center: Point::new(1000.0, 5.0) }, source: vec![row] };
        let id = d.alloc_id();
        let mut node = Node::new(id, NodeKind::Repeat(mirror));
        node.extras_mut().slice = Some(Box::default());
        let layer = d.layers.first().map(|l| l.id);
        d.insert(layer, usize::MAX, node).unwrap();
        let before = d.object_slices();
        assert_eq!(before.len(), 1);

        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.pattern_mut("Fill").unwrap().art = vec![Arc::new(stamp)];
        let after = d.object_slices();
        let fresh = d.node(id).unwrap().visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert_eq!(after, vec![(id, fresh)]);
        // A path cut at the guides starts at x 5. The middle cell places the whole path at x -15.
        assert!((before[0].1.x0 - 5.0).abs() < 1e-6, "{before:?}");
        assert!((fresh.x0 + 15.0).abs() < 1e-6, "{fresh:?}");
    }

    /// The instance in the clipping path adds nothing to the clip region, and an override that takes
    /// the paint of the only object away leaves the corners where the art has them.
    #[test]
    fn the_corners_of_sliced_art_count_what_shapes_its_clip_groups() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 30.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        let mask = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        let content = instance(&mut d, "Tile", Affine::translate((4.0, 0.0)));
        let masks = Node::group(d.alloc_id(), vec![Arc::new(mask.clone()), Arc::new(stamp)]);
        let clip = |d: &mut Document, children: Vec<Node>| {
            Node::new(d.alloc_id(), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip: true })
        };
        let clipped = clip(&mut d, vec![masks, content]);
        let painted = clip(&mut d, vec![mask]);
        symbol(&mut d, "Clipped", vec![clipped, frame.clone()]);
        symbol(&mut d, "Painted", vec![painted, frame]);
        for name in ["Clipped", "Painted"] {
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
            let mut n = instance(&mut d, name, Affine::scale_non_uniform(3.0, 1.0));
            if name == "Painted" {
                n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0, 0], fill: Some(Paint::None), ..Default::default() }];
            }
            for got in corner_boxes(&d, &n) {
                assert!(near(got, Rect::new(5.0, 0.0, 85.0, 10.0)), "{name}: {got:?}");
            }
        }
    }

    #[test]
    fn a_mask_that_clips_by_overlap_ends_where_its_placed_members_overlap() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile.clone()]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let wide = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0);
        let mut patterned = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        patterned.appearance.set_fill(Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY });
        let frame = hidden(wide.clone());
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(wide.clone()), Arc::new(patterned)]);
        mask.extras_mut().clip_intersect = true;
        // The same region comes from a group that holds the group of the two.
        let holder = Node::group(d.alloc_id(), vec![Arc::new(mask.clone())]);
        for (name, mask) in [("Masked", mask), ("Held", holder)] {
            let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(wide.clone())], clip: true });
            symbol(&mut d, name, vec![clipped, frame.clone()]);
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
            // The wide path is cut from x 0 to 120, and the patterned one from 5 to 85, as a clipping path
            // keeps its shape whatever its paint.
            let n = instance(&mut d, name, Affine::scale_non_uniform(3.0, 1.0));
            for got in corner_boxes(&d, &n) {
                assert!(near(got, Rect::new(5.0, 0.0, 85.0, 10.0)), "{name}: {got:?}");
            }
        }
    }

    #[test]
    fn a_mask_whose_overlap_lies_in_one_cell_is_placed_whole_by_it() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        // The members overlap from x 8 to 9, in the left cell, which ends at x 10. The patterned one
        // crosses the guide there, and alone the middle cell would place it from x 0 to 20.
        let left = rect(&mut d, Rect::new(5.0, 0.0, 9.0, 2.0), 0.0);
        let mut patterned = rect(&mut d, Rect::new(8.0, 0.0, 12.0, 2.0), 0.0);
        patterned.appearance.set_fill(Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY });
        let content = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0);
        let frame = hidden(content.clone());
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(left), Arc::new(patterned)]);
        mask.extras_mut().clip_intersect = true;
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        symbol(&mut d, "Masked", vec![clipped, frame]);
        d.set_symbol_nine_slice("Masked", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Masked", Affine::scale_non_uniform(3.0, 1.0));
        for got in corner_boxes(&d, &n) {
            assert!(near(got, Rect::new(8.0, 0.0, 9.0, 2.0)), "{got:?}");
        }
    }

    /// With Don't Fill Open Paths on, the tile "Open" draws only the outline of its path, so the
    /// guides cut the shape painted with it, in the measured corners as in the estimated ones. In a
    /// clipping path they cut a shape whose tile draws a symbol too.
    #[test]
    fn a_mask_painted_with_a_tile_whose_fill_is_held_back_is_cut_by_the_guides() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        d.patterns.push(crate::PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let line = craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(10.0, 0.0), Point::new(10.0, 10.0)], false);
        let open =
            Node::path(d.alloc_id(), craft_geom::PathData::single(line), Appearance::basic(pattern("Symbols"), Paint::solid(Color::BLACK), 1.0));
        d.patterns.push(crate::PatternDef::new("Open", vec![Arc::new(open)]));
        let members = ["Symbols", "Open"].map(|name| {
            let mut n = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
            n.appearance.set_fill(pattern(name));
            Arc::new(n)
        });
        let content = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0);
        let frame = hidden(content.clone());
        let mut mask = Node::group(d.alloc_id(), members.to_vec());
        mask.extras_mut().clip_intersect = true;
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        symbol(&mut d, "Masked", vec![clipped, frame]);
        d.set_symbol_nine_slice("Masked", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Masked", Affine::scale_non_uniform(3.0, 1.0));
        // The guides place the sides of both shapes at x 5 and 85, whatever their tiles draw, as a
        // clipping path keeps its shape.
        for withheld in [false, true] {
            d.setup.dont_fill_open_paths = withheld;
            for got in corner_boxes(&d, &n) {
                assert!(near(got, Rect::new(5.0, 0.0, 85.0, 10.0)), "fill held back {withheld}: {got:?}");
            }
        }
    }

    /// A Grid Repeat keeps its columns along the page when the instance turns, so the corners are
    /// those of the grid laid out again and not of the turned grid.
    #[test]
    fn the_corners_of_turned_sliced_art_hold_a_grid_laid_out_along_the_page() {
        let mut d = Document::new(400.0, 200.0);
        let square = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Square", vec![square]);
        let source = Arc::new(instance(&mut d, "Square", Affine::translate((15.0, 10.0))));
        let mut grid = crate::RepeatSpec::grid(vec![source], 0.0, 0.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 2);
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(grid));
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 80.0, 20.0), 0.0));
        symbol(&mut d, "Sliced", vec![grid, frame]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let turn = Affine::rotate(std::f64::consts::FRAC_PI_2);
        let xf = turn * Affine::scale_non_uniform(3.0, 1.0);
        // The middle cell stretches the square to 100 pt, so a quarter turn draws it 20 pt wide and
        // 100 pt high, and the second column 20 pt to its right.
        let drawn = Rect::new(-20.0, -55.0, 20.0, 45.0);
        let art = d.symbols.iter().find(|s| s.name == "Sliced").map(|s| Arc::clone(&s.art)).unwrap();
        let placed = d.place_symbol_art("Sliced", &art, xf).unwrap();
        let shown = placed.children().unwrap()[0].geometric_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap();
        assert!(near(shown, drawn), "the grid as drawn: {shown:?}");
        let n = instance(&mut d, "Sliced", xf);
        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            let q = n.drawn_corners(&boxes).unwrap();
            let got = q[1..].iter().fold(Rect::from_points(q[0], q[0]), |b, p| b.union_pt(*p));
            assert!(near(got, drawn), "{got:?}, not {drawn:?}");
        }
    }

    /// The middle cell of "Outer" stretches "Inner" by 5, whose own guides keep the outer cells of its
    /// art at 10 pt, so its middle cell stretches by 9 and the shown path reaches past its box in the
    /// art stretched by 5 (x 35 to 85).
    #[test]
    fn estimated_corners_hold_the_art_of_an_instance_that_its_own_guides_place() {
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, Rect::new(15.0, 0.0, 25.0, 10.0), 0.0), hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0))];
        symbol(&mut d, "Inner", art);
        d.set_symbol_nine_slice("Inner", Some(crate::SymbolNineSlice::default()));
        let inner = instance(&mut d, "Inner", Affine::IDENTITY);
        symbol(&mut d, "Outer", vec![inner]);
        d.set_symbol_nine_slice("Outer", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Outer", Affine::scale_non_uniform(3.0, 1.0));
        let drawn = Rect::new(15.0, 0.0, 105.0, 10.0);
        let [measured, exact, quick, limited] = corner_boxes(&d, &n);
        assert!(near(measured, drawn) && near(exact, drawn), "{measured:?}, exact {exact:?}");
        for estimate in [quick, limited] {
            assert_eq!(estimate.union(drawn.inflate(-1e-6, -1e-6)), estimate, "{estimate:?} holds {drawn:?}");
        }
    }

    /// An estimate lays out the copies of a Repeat again for each shape a cell gives it, so it counts
    /// them before it does, and places the box the Repeat has in the art when too little work is left.
    #[test]
    fn estimated_corners_count_the_copies_a_repeat_lays_out() {
        let mut d = Document::new(400.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Inner", vec![shown]);
        d.set_symbol_nine_slice("Inner", Some(crate::SymbolNineSlice::default()));
        let repeat = crate::RepeatSpec {
            kind: crate::RepeatKind::Grid {
                h_spacing: 5.0,
                v_spacing: 5.0,
                rows: 4,
                cols: 5,
                grid_type: crate::TileType::Grid,
                flip_rows: false,
                flip_cols: false,
            },
            source: vec![Arc::new(instance(&mut d, "Inner", Affine::IDENTITY))],
        };
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
        let in_art = repeat.geometric_bounds_with(&d.symbol_boxes().quick()).unwrap();
        symbol(&mut d, "Outer", vec![repeat]);
        d.set_symbol_nine_slice("Outer", Some(crate::SymbolNineSlice::default()));
        let [wide, wider] = [3.0, 4.0].map(|x| instance(&mut d, "Outer", Affine::scale_non_uniform(x, 1.0)));
        // The Repeat, its source and 20 copies.
        let work = 22;
        let boxes = d.symbol_boxes().quick();
        for (n, placed) in [(&wide, 1), (&wide, 1), (&wider, 2)] {
            n.drawn_corners(&boxes).unwrap();
            assert_eq!(boxes.estimate_work.get(), MAX_ESTIMATE_COPIES - placed * work, "each shape is laid out once");
        }
        let limited = d.symbol_boxes().quick();
        limited.estimate_work.set(work - 1);
        let [a, _, c, _] = wide.drawn_corners(&limited).unwrap();
        assert_eq!(limited.estimate_work.get(), work - 1, "the copies are not laid out");
        assert!(limited.shared_work_ran_out() && !boxes.shared_work_ran_out());
        // The guides keep the outer quarters of the art, so the middle cell stretches by 5.
        let got = Rect::from_points(a, c);
        let expected = (in_art.width() * 5.0, in_art.height());
        assert!((got.width() - expected.0).abs() < 1e-6 && (got.height() - expected.1).abs() < 1e-6, "{got:?}, not {expected:?}");
    }

    #[test]
    fn an_instance_the_guides_scale_is_measured_through_its_own_guides() {
        // "Inner" keeps its right cell, 10 pt wide, at its size, and draws only in its left cell.
        let mut d = Document::new(400.0, 200.0);
        let art = vec![rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0), hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0))];
        symbol(&mut d, "Inner", art);
        d.set_symbol_nine_slice("Inner", Some(crate::SymbolNineSlice::default()));
        let inner = instance(&mut d, "Inner", Affine::IDENTITY);
        symbol(&mut d, "Outer", vec![inner]);
        d.set_symbol_nine_slice("Outer", Some(crate::SymbolNineSlice::default()));
        // The middle cell of "Outer" places the 40 pt wide "Inner" 5 times as wide from x -40, and the
        // left cell of "Inner" keeps its 10 pt there.
        let n = instance(&mut d, "Outer", Affine::scale_non_uniform(3.0, 1.0));
        let [measured, exact, ..] = corner_boxes(&d, &n);
        let drawn = Rect::new(-40.0, 0.0, -30.0, 10.0);
        assert!(near(measured, drawn) && near(exact, drawn), "{measured:?}, exact {exact:?}");
    }

    #[test]
    fn a_hidden_instance_in_an_intertwine_still_makes_the_guides_place_it_whole() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let shown = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        let unseen = hidden(instance(&mut d, "Tile", Affine::translate((8.0, 0.0))));
        let intertwine = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(shown), Arc::new(unseen)] });
        let frame = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Sliced", vec![intertwine, frame]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let n = instance(&mut d, "Sliced", Affine::scale_non_uniform(3.0, 1.0));
        // The middle cell places the whole intertwine, so its path is drawn from x -15 to 85.
        for got in corner_boxes(&d, &n) {
            assert!(near(got, Rect::new(-15.0, 0.0, 85.0, 10.0)), "{got:?}");
        }
    }

    #[test]
    fn the_corners_of_sliced_art_without_hidden_objects_lie_where_the_guides_place_it() {
        let mut d = Document::new(400.0, 200.0);
        let tile = rect(&mut d, Rect::new(5.0, 0.0, 25.0, 10.0), 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let bar = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0);
        let stamp = instance(&mut d, "Tile", Affine::IDENTITY);
        symbol(&mut d, "Bar", vec![bar.clone()]);
        symbol(&mut d, "Stamped", vec![bar, stamp]);
        let quarter = crate::SymbolNineSlice::default();
        // Both guides lie past the right edge, so the art is in the left cell and keeps its size.
        let past = crate::SymbolNineSlice::new(1.25, 0.25, -0.5, 0.25).unwrap();
        let cases = [
            ("Bar", quarter, Rect::new(0.0, 0.0, 120.0, 10.0)),
            ("Bar", past, Rect::new(0.0, 0.0, 40.0, 10.0)),
            // The middle cell places the instance from x -15 to 85, past the left edge of the bar.
            ("Stamped", quarter, Rect::new(-15.0, 0.0, 120.0, 10.0)),
        ];
        for (i, (name, guides, drawn)) in cases.into_iter().enumerate() {
            d.set_symbol_nine_slice(name, Some(guides));
            let inner = instance(&mut d, name, Affine::IDENTITY);
            let holder = format!("Holder {i}");
            symbol(&mut d, &holder, vec![inner]);
            for shown in [name, &holder] {
                let n = instance(&mut d, shown, Affine::scale_non_uniform(3.0, 1.0));
                for got in corner_boxes(&d, &n).into_iter().chain(page_boxes(&d, &n)) {
                    assert!(near(got, drawn), "{shown} of {name} with {guides:?}: {got:?}, not {drawn:?}");
                }
            }
        }
    }

    #[test]
    fn the_guides_place_an_instance_by_the_frame_of_its_art() {
        // The whole art of "Inner" crosses both guides, so the middle cell places its instance,
        // though the only object it draws lies in the left cell, which keeps its size.
        let mut d = Document::new(400.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let far = hidden(rect(&mut d, Rect::new(30.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Inner", vec![shown, far]);
        let inner = instance(&mut d, "Inner", Affine::IDENTITY);
        symbol(&mut d, "Sliced", vec![inner]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let n = instance(&mut d, "Sliced", xf);
        let art = d.symbols.iter().find(|s| s.name == "Sliced").map(|s| Arc::clone(&s.art)).unwrap();
        let placed = d.place_symbol_art("Sliced", &art, xf).unwrap();
        let boxes = d.symbol_boxes();
        // The 20 pt between the guides grow to 100, so the middle cell stretches by 5.
        let drawn = placed.children().unwrap()[0].geometric_bounds_with(&boxes).unwrap();
        assert!((drawn.width() - 50.0).abs() < 1e-6, "{drawn:?}");
        let b = n.geometric_bounds_with(&boxes).unwrap();
        assert_eq!(b.union(drawn.inflate(-1e-6, -1e-6)), b, "{b:?} holds {drawn:?}");
    }

    #[test]
    fn an_instance_in_one_edge_cell_of_sliced_art_that_hides_objects_keeps_its_box() {
        let mut d = Document::new(400.0, 200.0);
        let edge = Rect::new(0.0, 0.0, 10.0, 10.0);
        let tile = rect(&mut d, edge, 0.0);
        symbol(&mut d, "Tile", vec![tile]);
        let inner = instance(&mut d, "Tile", Affine::IDENTITY);
        let far = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Sliced", vec![inner, far]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let n = instance(&mut d, "Sliced", xf);
        let art = d.symbols.iter().find(|s| s.name == "Sliced").map(|s| Arc::clone(&s.art)).unwrap();
        let placed = d.place_symbol_art("Sliced", &art, xf).unwrap();
        let inner = placed.children().unwrap().iter().find(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })).unwrap();
        let expected = inner.geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(expected, edge), "placed instance {expected:?}");

        for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
            let (g, v) = (n.geometric_bounds_with(&boxes).unwrap(), n.visual_bounds_with(&boxes).unwrap());
            assert!(near(g, expected) && near(v, expected), "geometric {g:?}, visual {v:?}, drawn {expected:?}");
        }

        let quick = d.symbol_boxes().quick();
        let limited = d.symbol_boxes();
        limited.geometric_work.set(Some(0));
        let g = n.geometric_bounds_with(&quick).unwrap();
        assert!(near(g, expected), "quick {g:?}, drawn {expected:?}");
        let g = n.geometric_bounds_with(&limited).unwrap();
        assert!(g.x1 > expected.x1 && g.union(expected) == g, "estimate {g:?}, drawn {expected:?}");
        assert_eq!(quick.geometric_work.get(), Some(MAX_SYMBOL_NODES));
        assert!(limited.geometric_work_limit_hit());

        let boxes = d.symbol_boxes();
        let frame = boxes.art_bounds("Sliced").unwrap();
        let g = boxes.measuring_frames(|| n.geometric_bounds_with(&boxes)).unwrap();
        assert!(near(g, xf.transform_rect_bbox(frame)), "{g:?}, frame {frame:?}");
        assert_eq!(boxes.geometric_work.get(), Some(MAX_SYMBOL_NODES));
    }

    #[test]
    fn the_frame_of_art_that_holds_an_instance_takes_in_the_hidden_objects_of_its_art() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let far = hidden(rect(&mut d, Rect::new(30.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Inner", vec![shown, far]);
        let inner = instance(&mut d, "Inner", Affine::IDENTITY);
        symbol(&mut d, "Outer", vec![inner]);
        d.set_symbol_nine_slice("Outer", Some(crate::SymbolNineSlice::default()));
        let boxes = d.symbol_boxes();
        let frame = boxes.art_bounds("Outer").unwrap();
        assert!(near(frame, Rect::new(0.0, 0.0, 40.0, 10.0)), "{frame:?}");
        let drawn = boxes.art("Outer").unwrap().geometric;
        assert!(near(drawn, Rect::new(0.0, 0.0, 10.0, 10.0)), "{drawn:?}");
    }

    /// Art loses its hidden members in copies of the groups that hold them, and each of those copies
    /// takes room before it is made. Art without hidden members is not copied.
    #[test]
    fn leaving_out_hidden_members_takes_room_for_each_group_it_copies() {
        let mut d = Document::new(200.0, 200.0);
        for (name, hides) in [("Shown", false), ("Hiding", true)] {
            let [first, second, third] = [0.0, 20.0, 40.0].map(|x| rect(&mut d, Rect::new(x, 0.0, x + 10.0, 10.0), 0.0));
            let first = if hides { hidden(first) } else { first };
            let holder = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(second)]);
            let other = Node::group(d.alloc_id(), vec![Arc::new(third)]);
            symbol(&mut d, name, vec![holder, other]);
        }
        let room = 100;
        let spent = |name: &str| {
            let boxes = d.symbol_boxes().copying_at_most(room);
            boxes.art(name).unwrap();
            boxes.spent_of(room).unwrap()
        };
        let read = copied_objects(&d.symbols[0].art);
        assert_eq!(spent("Shown"), read, "the art is read to find how deep symbols nest in it, and not copied");
        assert_eq!(spent("Hiding"), read + 2, "the group with the hidden member and the root are copied");

        // With room for one of the two groups, the root stays as it is.
        let boxes = d.symbol_boxes().copying_at_most(read + 1);
        boxes.art("Hiding");
        assert_eq!(boxes.spent_of(read + 1), None);
        let art = boxes.symbol_art("Hiding").unwrap();
        assert!(Arc::ptr_eq(&boxes.drawn_art("Hiding", art), art));
    }

    /// Finding how deep symbols nest in art reads it. When that takes more than the room for copies,
    /// the art is not measured.
    #[test]
    fn art_that_takes_more_than_the_room_to_read_is_not_measured() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Mark", vec![shown]);
        let read = copied_objects(&d.symbols[0].art);
        for (room, measured) in [(0, None), (read - 1, None), (read, Some(()))] {
            let boxes = d.symbol_boxes().copying_at_most(room);
            assert_eq!(boxes.measure_art("Mark", |_| ()), measured, "room for {room} of {read}");
            assert_eq!(boxes.art_measured(), usize::from(measured.is_some()), "room for {room} of {read}");
            assert_eq!(boxes.spent_of(room), measured.map(|()| read), "room for {room} of {read}");
        }
    }

    /// The boxes that measure the art for its 9-slice guides copy and read symbol art in the room
    /// that the placed pieces are taken from, so pieces that no longer fit are not placed.
    #[test]
    fn measuring_for_the_guides_leaves_less_room_to_place_the_art() {
        let mut d = Document::new(200.0, 200.0);
        let gradient = crate::color::Paint::Gradient(Box::new(crate::color::GradientPaint::new(crate::color::Gradient::default())));
        let shaded = Appearance::basic(gradient, Paint::None, 0.0);
        let mut art: Vec<Node> =
            (0..10).map(|_| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), shaded.clone())).collect();
        let small = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Inner", vec![small]);
        let xf = Affine::scale(2.0);
        let inner = instance(&mut d, "Inner", xf);
        symbol(&mut d, "Middle", vec![inner]);
        art.push(instance(&mut d, "Middle", xf));
        symbol(&mut d, "Outer", art);
        for name in ["Inner", "Outer"] {
            d.set_symbol_nine_slice(name, Some(crate::SymbolNineSlice::default()));
        }
        let mut n = instance(&mut d, "Outer", xf);
        n.scale_art_strokes(2.0);

        let all = 1_000_000;
        let quick = d.symbol_boxes().quick().copying_at_most(all);
        let art = quick.symbol_art("Outer").unwrap();
        let most = quick.slice_map("Outer", xf).unwrap().most_placed_with(&crate::symbol_overrides::dynamic_art(art, &n), &quick);
        let measured = quick.spent_of(all).unwrap();
        assert!(measured > 0 && measured < most, "{measured} to measure the art, {most} pieces");

        let whole = d.symbol_boxes().copying_at_most(all);
        whole.art("Outer").unwrap();
        // The instance copies the art to scale its strokes.
        let room = whole.spent_of(all).unwrap() + copied_objects(art) + most;
        let boxes = d.symbol_boxes().copying_at_most(room);
        let art_box = boxes.art("Outer").unwrap();
        boxes.stroke_scaled_visual(&n, "Outer", xf, art_box, Affine::IDENTITY);
        assert_eq!(boxes.spent_of(room), None);
        assert_eq!(boxes.copy_room.get(), Some(most - measured), "the pieces are refused before they are placed");
    }

    #[test]
    fn hidden_brushed_strokes_give_an_instance_no_brush_room() {
        let mut d = Document::new(200.0, 200.0);
        let mut brushed = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 4.0);
        if let Some(stroke) = brushed.appearance.stroke_mut() {
            stroke.brush = Some("Pen".into());
        }
        let plain = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        symbol(&mut d, "Hidden brush", vec![plain.clone(), hidden(brushed.clone())]);
        symbol(&mut d, "Shown brush", vec![plain, brushed]);
        let boxes = d.symbol_boxes();
        assert_eq!(boxes.brush_width("Hidden brush"), None);
        assert_eq!(boxes.brush_width("Shown brush"), Some(4.0));
    }

    /// Painting a brushed stroke that has no paint and no weight gives it 1 pt, so the instance has
    /// room for a brush of that weight times its stroke scale.
    #[test]
    fn a_brushed_stroke_that_an_override_paints_gives_its_instance_brush_room() {
        let mut d = Document::new(200.0, 200.0);
        let mut brushed = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        if let Some(stroke) = brushed.appearance.stroke_mut() {
            stroke.brush = Some("Pen".into());
        }
        symbol(&mut d, "Brushed", vec![brushed]);
        let mut n = instance(&mut d, "Brushed", Affine::IDENTITY);
        n.scale_art_strokes(5.0);
        let boxes = d.symbol_boxes();
        assert_eq!(boxes.instance_brush_width(&n, "Brushed"), Some(0.0));
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        assert_eq!(boxes.instance_brush_width(&n, "Brushed"), Some(5.0));
        let spent = d.symbol_boxes();
        spent.geometric_work.set(None);
        assert_eq!(spent.instance_brush_width(&n, "Brushed"), Some(5.0), "estimated");
    }

    /// A brush that leaves the width profile out draws at the full weight of a stroke whose profile
    /// has no width.
    #[test]
    fn a_painted_brushed_stroke_with_a_profile_of_no_width_gives_its_instance_brush_room() {
        let mut d = Document::new(200.0, 200.0);
        let mut brushed = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        if let Some(stroke) = brushed.appearance.stroke_mut() {
            stroke.brush = Some("Pen".into());
            stroke.brush_uses_width_profile = false;
            stroke.profile = Some(crate::WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)] });
        }
        symbol(&mut d, "Brushed", vec![brushed]);
        let mut n = instance(&mut d, "Brushed", Affine::IDENTITY);
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        assert_eq!(d.symbol_boxes().instance_brush_width(&n, "Brushed"), Some(1.0));
    }

    /// Overrides of the same object apply in order: one that takes the paint of a stroke without a
    /// weight away leaves the next to give the stroke 1 pt.
    #[test]
    fn overrides_that_clear_and_paint_a_stroke_without_a_weight_widen_the_visual_box() {
        let mut d = Document::new(200.0, 200.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        symbol(&mut d, "Square", vec![square]);
        let mut n = instance(&mut d, "Square", Affine::IDENTITY);
        n.extras_mut().symbol_overrides = [Paint::None, Paint::solid(Color::BLACK)]
            .into_iter()
            .map(|p| crate::SymbolOverride { path: vec![0], stroke: Some(p), ..Default::default() })
            .collect();
        let b = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(b, Rect::new(-0.5, -0.5, 10.5, 10.5)), "{b:?}");
        let spent = d.symbol_boxes();
        spent.geometric_work.set(None);
        let estimate = n.visual_bounds_with(&spent).unwrap();
        assert!(holds(estimate, b), "{estimate:?}");
    }

    /// A hidden clipping path clips, and its strokes are not drawn.
    #[test]
    fn a_stroke_added_to_a_hidden_clipping_path_leaves_the_visual_box_alone() {
        let mut d = Document::new(200.0, 200.0);
        let square = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mask = Node::path(d.alloc_id(), shapes::rectangle(square), Appearance::basic(Paint::None, Paint::None, 40.0));
        let content = rect(&mut d, square, 0.0);
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(hidden(mask)), Arc::new(content)], clip: true });
        symbol(&mut d, "Clip", vec![clip]);
        let mut n = instance(&mut d, "Clip", Affine::IDENTITY);
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![0, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let b = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(b, square), "{b:?}");
    }

    /// A clipping path can be a group of pieces without paint of its own. A stroke that an override
    /// gives one of the pieces is drawn past the region the group clips to.
    #[test]
    fn a_stroke_added_to_a_piece_of_a_clipping_path_widens_the_visual_box() {
        let mut d = Document::new(200.0, 200.0);
        let square = Rect::new(0.0, 0.0, 10.0, 10.0);
        let piece = Node::path(d.alloc_id(), shapes::rectangle(square), Appearance::basic(Paint::None, Paint::None, 40.0));
        let mut pieces = Node::group(d.alloc_id(), vec![Arc::new(piece)]);
        pieces.extras_mut().clip_pieces = true;
        let content = rect(&mut d, square, 0.0);
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(pieces), Arc::new(content)], clip: true });
        symbol(&mut d, "Clip", vec![clip]);
        let mut n = instance(&mut d, "Clip", Affine::IDENTITY);
        let visual = |n: &Node| n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(near(visual(&n), square), "{:?}", visual(&n));
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![0, 0, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        assert!(near(visual(&n), Rect::new(-20.0, -20.0, 30.0, 30.0)), "{:?}", visual(&n));
    }

    #[test]
    fn overrides_find_their_objects_in_art_with_hidden_objects_before_them() {
        let mut d = Document::new(200.0, 200.0);
        let first = hidden(rect(&mut d, Rect::new(60.0, 0.0, 70.0, 10.0), 0.0));
        let unpainted = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 10.0);
        let second = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), unpainted);
        symbol(&mut d, "Dynamic", vec![first, second]);
        d.symbols.iter_mut().filter(|s| s.name == "Dynamic").for_each(|s| s.dynamic = true);
        let stroked = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 10.0);
        symbol(&mut d, "Stroked", vec![stroked]);
        let mut n = instance(&mut d, "Dynamic", Affine::IDENTITY);
        n.extras_mut().symbol_overrides =
            vec![crate::SymbolOverride { path: vec![1], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        n.scale_art_strokes(2.0);
        let mut expected = instance(&mut d, "Stroked", Affine::IDENTITY);
        expected.scale_art_strokes(2.0);
        let (b, expected) = (n.visual_bounds_with(&d.symbol_boxes()).unwrap(), expected.visual_bounds_with(&d.symbol_boxes()).unwrap());
        assert!(near(b, expected), "{b:?} vs {expected:?}");
    }

    #[test]
    fn the_frame_of_art_that_holds_a_rotated_instance_includes_its_hidden_objects() {
        let mut d = Document::new(200.0, 200.0);
        let shown = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        let far = hidden(rect(&mut d, Rect::new(30.0, 0.0, 40.0, 10.0), 0.0));
        symbol(&mut d, "Inner", vec![shown, far]);
        let turn = Affine::rotate(0.5);
        let inner = instance(&mut d, "Inner", turn);
        symbol(&mut d, "Outer", vec![inner.clone()]);
        d.set_symbol_nine_slice("Outer", Some(crate::SymbolNineSlice::default()));

        let expected = turn.transform_rect_bbox(Rect::new(0.0, 0.0, 40.0, 10.0));
        let boxes = d.symbol_boxes().with_exact_geometry();
        for boxes in [&d.symbol_boxes(), &boxes] {
            let frame = boxes.art_bounds("Outer").unwrap();
            assert!(near(frame, expected), "outer frame {frame:?}, expected {expected:?}");
        }

        let frame = boxes.measuring_frames(|| inner.geometric_bounds_with(&boxes)).unwrap();
        assert!(near(frame, expected), "inner frame {frame:?}, expected {expected:?}");
    }

    /// A Repeater centers a turned symbol instance by placing its art. The boxes that ask for that pay
    /// for it, whether or not they measure exactly, and their box depends on the work they share. Exact
    /// ones pay for the points of its paths too.
    #[test]
    fn centering_a_turned_symbol_instance_takes_the_work_of_the_boxes_that_ask() {
        let mut d = Document::new(200.0, 200.0);
        let mut members: Vec<_> = (0..100).map(|i| Arc::new(rect(&mut d, Rect::new(f64::from(i), 0.0, f64::from(i) + 5.0, 5.0), 0.0))).collect();
        let mut dense = craft_geom::BezPath::new();
        dense.move_to((0.0, 0.0));
        for i in 1..5000 {
            dense.line_to((f64::from(i) / 100.0, f64::from(i % 2)));
        }
        let dense = craft_geom::PathData::from_bezpath(&dense);
        members.push(Arc::new(Node::path(d.alloc_id(), dense, Appearance::default())));
        let art = Arc::new(Node::group(d.alloc_id(), members));
        d.symbols.push(Symbol { dynamic: false, name: "Row".into(), art });
        let source = instance(&mut d, "Row", Affine::IDENTITY);
        let turned = Affine::rotate(0.5);
        for exact in [false, true] {
            let boxes = || if exact { d.symbol_boxes().with_exact_geometry() } else { d.symbol_boxes() };
            let measure = |symbols: &SymbolBoxes<'_>, layout: &SymbolBoxes<'_>| {
                symbols.reading(|| symbols.charging_layout(layout, || source.bounds_in_frame(layout, turned, false)))
            };
            let symbols = boxes();
            let layout = symbols.own_layout_boxes();
            let own = layout.geometric_work.get();
            let (bounds, reads) = measure(&symbols, &layout);
            assert!(bounds.is_some());
            assert_eq!(reads, Reads::SharedWork, "exact: {exact}");
            assert_eq!(layout.geometric_work.get(), own, "the layout keeps its own work");
            let used = MAX_SYMBOL_NODES - symbols.geometric_work.get().unwrap();
            let least = if exact { 5000 } else { 100 };
            assert!(used >= least, "{used} for 101 objects with 5,400 points, exact: {exact}");

            let limited = boxes();
            limited.geometric_work.set(Some(used - 1));
            measure(&limited, &limited.own_layout_boxes());
            assert!(limited.geometric_work_limit_hit(), "exact: {exact}");
        }
    }

    fn template_for_apart_cache(d: &mut Document, areas: usize, name_length: usize) -> RepeatSpec {
        use crate::repeater_template::{RepeaterTemplate, TemplateArea};
        let shape = Arc::new(rect(d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        let boundary = Arc::new(rect(d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0));
        let mut repeat = RepeatSpec::repeater(vec![shape], boundary);
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.geometry = crate::repeater::RepeaterGeometry::Template;
        let area = |i: usize| TemplateArea { name: "x".repeat(name_length), bounds: Rect::new(i as f64, 0.0, i as f64 + 1.0, 1.0) };
        grid.template = Some(Box::new(RepeaterTemplate::new((0..areas).map(area).collect()).unwrap()));
        repeat
    }

    fn turned_apart_template(mut repeat: RepeatSpec) -> RepeatSpec {
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        grid.angle = 30.0;
        repeat
    }

    fn apart_source_key(r: &RepeatSpec) -> Vec<usize> {
        r.source.iter().map(|n| Arc::as_ptr(n) as usize).collect()
    }

    const APART_MEASURED: ApartBox = (Some(Rect::new(0.0, 0.0, 1.0, 1.0)), false);

    /// Repeats measured apart with the same sources are kept beside each other, except that a Template
    /// with many areas leaves only itself.
    #[test]
    fn the_box_of_a_template_with_many_areas_replaces_those_kept_for_its_sources() {
        let mut d = Document::new(200.0, 200.0);
        for (areas, kept) in [(KEPT_AREAS, 2), (KEPT_AREAS + 1, 1)] {
            let template = template_for_apart_cache(&mut d, areas, 4);
            let turned = turned_apart_template(template.clone());
            let boxes = d.symbol_boxes();
            let last = Rect::new(0.0, 0.0, 2.0, 2.0);
            assert_eq!(boxes.repeat_measured_apart(&template, |_| APART_MEASURED.0), Some(APART_MEASURED));
            assert_eq!(boxes.repeat_measured_apart(&turned, |_| Some(last)), Some((Some(last), false)));
            assert_eq!(boxes.apart_repeats.borrow().by_sources.values().map(|same| same.boxes.len()).sum::<usize>(), kept, "{areas} areas");
            // The last one is not measured again.
            assert_eq!(boxes.repeat_measured_apart(&turned, |_| None), Some((Some(last), false)));
        }
    }

    /// The kinds kept with the boxes of Repeats measured apart have one size limit over all sources.
    #[test]
    fn the_kinds_kept_for_repeats_measured_apart_have_a_size_limit_over_all_sources() {
        let mut d = Document::new(200.0, 200.0);
        let mut template = |name_length| template_for_apart_cache(&mut d, 1, name_length);
        // Two of these fit within the limit, and three do not.
        let large = KEPT_KINDS_SIZE / 5 * 2;
        let repeats = [template(large), template(large), template(large)];
        let too_large = template(KEPT_KINDS_SIZE);
        let fits_alone = template(KEPT_KINDS_SIZE / 4 * 3);
        let key = apart_source_key;
        let measured = APART_MEASURED;
        let kept_in = |kept: &ApartRepeats| repeats.each_ref().map(|r| kept.by_sources.contains_key(&key(r)));

        // Boxes in use stay, so the same Repeats measured again find them.
        let mut kept = ApartRepeats::default();
        for (r, expected) in repeats.iter().zip([[true, false, false], [true, true, false], [true, true, false]]) {
            kept.keep(key(r), r, measured);
            assert_eq!(kept_in(&kept), expected);
        }
        // The next boxes drop those they have not used to make room.
        kept.settle();
        assert_eq!(kept.get(&key(&repeats[0]), &repeats[0].kind), Some(measured));
        kept.keep(key(&too_large), &too_large, measured);
        assert_eq!(kept_in(&kept), [true, true, false], "a kind that can't fit leaves the others");
        // This kind fits on its own, but the box in use leaves too little room.
        assert!(repeat_kind_list_bytes(&fits_alone.kind) <= KEPT_KINDS_SIZE);
        let size_before = kept.size;
        kept.keep(key(&fits_alone), &fits_alone, measured);
        assert_eq!(kept_in(&kept), [true, true, false]);
        assert_eq!((kept.by_sources.len(), kept.size), (2, size_before));
        kept.keep(key(&repeats[2]), &repeats[2], measured);
        assert_eq!(kept_in(&kept), [true, false, true]);
        assert_eq!(kept.by_sources.len(), 2);

        // Boxes made at the same time are put together within the limit too.
        let mut others = ApartRepeats::default();
        others.keep(key(&repeats[1]), &repeats[1], measured);
        kept.add(others);
        assert_eq!(kept_in(&kept), [true, false, true]);
        assert!((2 * large..=KEPT_KINDS_SIZE).contains(&kept.size), "{}", kept.size);

        // Repeats whose sources are gone leave room.
        drop(repeats);
        kept.settle();
        assert_eq!((kept.by_sources.len(), kept.size), (0, 0));
    }

    #[test]
    fn replacing_a_template_with_many_areas_reuses_its_space() {
        let mut d = Document::new(200.0, 200.0);
        let large = KEPT_KINDS_SIZE / 100 * 49;
        let areas = KEPT_AREAS + 1;
        let old = template_for_apart_cache(&mut d, areas, large / areas);
        let other = template_for_apart_cache(&mut d, 1, large);
        let new = turned_apart_template(old.clone());
        let key = apart_source_key(&old);
        let other_key = apart_source_key(&other);
        let mut kept = ApartRepeats::default();
        kept.keep(key.clone(), &old, APART_MEASURED);
        kept.keep(other_key.clone(), &other, APART_MEASURED);
        assert!(kept.size + repeat_kind_list_bytes(&new.kind) > KEPT_KINDS_SIZE);

        kept.keep(key.clone(), &new, APART_MEASURED);
        assert_eq!(kept.get(&key, &new.kind), Some(APART_MEASURED));
        assert_eq!(kept.get(&key, &old.kind), None);
        assert_eq!(kept.get(&other_key, &other.kind), Some(APART_MEASURED));
    }

    #[test]
    fn a_larger_template_replaces_its_old_kind_and_drops_unused_sources() {
        let mut d = Document::new(200.0, 200.0);
        let large = KEPT_KINDS_SIZE / 4;
        let old = template_for_apart_cache(&mut d, 1, large);
        let unused = template_for_apart_cache(&mut d, 1, large);
        let used = template_for_apart_cache(&mut d, 1, 4);
        let also_kept = turned_apart_template(used.clone());
        let areas = KEPT_AREAS + 1;
        let mut new = template_for_apart_cache(&mut d, areas, (KEPT_KINDS_SIZE / 5 * 4) / areas);
        new.source = old.source.clone();

        let new_size = repeat_kind_list_bytes(&new.kind);
        assert!(new_size + repeat_kind_list_bytes(&old.kind) > KEPT_KINDS_SIZE);
        assert!(new_size + repeat_kind_list_bytes(&unused.kind) > KEPT_KINDS_SIZE);

        let key = apart_source_key;
        let mut kept = ApartRepeats::default();
        for r in [&old, &unused, &used, &also_kept] {
            kept.keep(key(r), r, APART_MEASURED);
        }
        assert_eq!(kept.by_sources.len(), 3);
        kept.settle();
        assert_eq!(kept.get(&key(&old), &old.kind), Some(APART_MEASURED));
        assert_eq!(kept.get(&key(&used), &used.kind), Some(APART_MEASURED));

        kept.keep(key(&new), &new, APART_MEASURED);
        assert_eq!(kept.get(&key(&new), &new.kind), Some(APART_MEASURED));
        assert_eq!(kept.get(&key(&old), &old.kind), None);
        assert!(!kept.by_sources.contains_key(&key(&unused)));
        assert_eq!(kept.get(&key(&used), &used.kind), Some(APART_MEASURED));
        assert_eq!(kept.get(&key(&used), &also_kept.kind), Some(APART_MEASURED));
    }

    #[test]
    fn merging_apart_repeats_keeps_the_receivers_measurement_and_adds_new_sources() {
        let mut d = Document::new(200.0, 200.0);
        let first = template_for_apart_cache(&mut d, 1, 4);
        let second = template_for_apart_cache(&mut d, 1, 4);
        let (first_key, second_key) = (apart_source_key(&first), apart_source_key(&second));
        let mut kept = ApartRepeats::default();
        let mut other = ApartRepeats::default();
        kept.keep(first_key.clone(), &first, APART_MEASURED);
        other.keep(first_key.clone(), &first, (None, false));
        other.keep(second_key.clone(), &second, APART_MEASURED);

        kept.add(other);
        assert_eq!(kept.get(&first_key, &first.kind), Some(APART_MEASURED));
        assert_eq!(kept.get(&second_key, &second.kind), Some(APART_MEASURED));
    }

    #[test]
    fn merging_too_many_sets_of_sources_clears_apart_repeats() {
        let mut d = Document::new(200.0, 200.0);
        let repeat = template_for_apart_cache(&mut d, 1, 4);
        let mut kept = ApartRepeats::default();
        let mut other = ApartRepeats::default();
        for key in 0..KEPT_SOURCES {
            kept.keep(vec![key], &repeat, APART_MEASURED);
        }
        let new_key = vec![KEPT_SOURCES];
        other.keep(new_key.clone(), &repeat, APART_MEASURED);
        assert_eq!(kept.by_sources.len(), KEPT_SOURCES);
        assert_eq!(other.by_sources.len(), 1);

        kept.add(other);
        assert!(kept.by_sources.is_empty());
        assert_eq!(kept.size, 0);

        kept.keep(new_key.clone(), &repeat, APART_MEASURED);
        assert_eq!(kept.get(&new_key, &repeat.kind), Some(APART_MEASURED));
    }

    #[test]
    fn dead_sources_leave_room_when_kept_boxes_merge() {
        for dead_first in [true, false] {
            let mut d = Document::new(200.0, 200.0);
            // Each kind fits by itself, but both cannot be kept at once.
            let size = KEPT_KINDS_SIZE / 2;
            let dead = template_for_apart_cache(&mut d, 1, size);
            let live = template_for_apart_cache(&mut d, 1, size);
            let (first, second) = if dead_first { (&dead, &live) } else { (&live, &dead) };
            let a = d.kept_symbol_boxes();
            let b = d.kept_symbol_boxes();
            a.repeat_measured_apart(first, |_| APART_MEASURED.0).unwrap();
            b.repeat_measured_apart(second, |_| APART_MEASURED.0).unwrap();
            drop(a);
            drop(dead);
            drop(b);

            let boxes = d.kept_symbol_boxes();
            assert_eq!(boxes.apart_repeats.borrow().by_sources.len(), 1);
            assert_eq!(boxes.repeat_measured_apart(&live, |_| None), Some(APART_MEASURED));
        }
    }

    #[test]
    fn a_hidden_intertwine_member_still_splits_the_art_at_slice_guides() {
        let mut d = Document::new(400.0, 200.0);
        // The guides are 10 points from each edge. The visible member's geometry fits in the
        // top left cell, but its stroke reaches past the guides.
        let shown = rect(&mut d, Rect::new(3.0, 3.0, 9.0, 9.0), 4.0);
        let far = hidden(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), 0.0));
        let intertwine = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(shown), Arc::new(far)] });
        symbol(&mut d, "Sliced", vec![intertwine]);
        d.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));

        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let mut n = instance(&mut d, "Sliced", xf);
        for scale in [1.0, 2.0] {
            n.scale_art_strokes(scale);
            let art = crate::symbol_overrides::dynamic_art(&d.symbols[0].art, &n);
            let placed = d.place_symbol_art("Sliced", &art, xf).unwrap();
            let cells = placed.children().unwrap()[0].children().unwrap();
            assert!(cells.len() > 1 && cells.iter().all(|cell| cell.clips()), "the intertwine splits into clipped cells");
            let drawn = without_hidden_members(&placed, false).unwrap();

            for boxes in [d.symbol_boxes(), d.symbol_boxes().with_exact_geometry()] {
                let expected = drawn.visual_bounds_with(&boxes).unwrap();
                let actual = n.visual_bounds_with(&boxes).unwrap();
                assert!(near(actual, expected), "stroke scale {scale}: visual {actual:?}, drawn {expected:?}");
            }
        }
    }
}
