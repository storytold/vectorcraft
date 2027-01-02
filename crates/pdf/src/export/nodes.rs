use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::Vec2;
use krilla::geom::Transform;
use vectorcraft_color::GradientPaint;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::overprint::mode_overprints;
use vectorcraft_doc::{FillLayer, MaskId, NodeId, OpacityMask};
use vectorcraft_effects::{
    ElementSeams, PeriodCopies, PieceBoxes, TILES_TOO_DETAILED, TILES_TOO_DETAILED_OFF_PLATE, TileWriter, TypeStrokes, WarpSeams,
};

use crate::tags::{Around, Tag, Tagging};

use super::clip::{ArtClip, fills_its_outline};
use super::exporter::{
    UNDECODED, address, alpha_mask, blend, color, constant_mask, cover, covers, ctm, in_range, norm, rects_overlap, rects_share_area, rule, to_path,
    writable, xf,
};
use super::paint::{CellOverprint, GRADIENTS_KNOCK_OUT, NO_INK, SliceSpots, opacities, process_ink};
use super::parts::{Whole, in_quadrants};
use super::tile_inks::TileInks;
use super::transparency::{draws_members, isolates};
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, Document, Exporter, Fill, FillRule, GradientKind, LineCap, LineJoin, Mark, Node, NodeKind,
    NormalizedF32, Paint, Path, Rect, Shape, Stroke, StrokeAlign, StrokeDash, StrokeLayer, Surface, SymbolBoxes, WrittenShape, krilla, stroke,
};

/// Does `n`, or the art of a symbol it shows as its instance colors it, paint a stroke? Hidden objects
/// and disabled opacity masks do not count. The root of a symbol's or mask's art is drawn when it is
/// hidden too, and so can the objects of a blend be.
fn shows_stroke<'a>(doc: &'a Document, n: &'a Node) -> bool {
    let shows = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if st.visible && st.width > 0.0 && !st.paint.is_none());
    // The art left to look at, and the symbols looked at: each once as it is and once for each instance
    // that changes its art, so that symbols that hold one another end.
    let (mut arts, mut symbols) = (vec![Cow::Borrowed(n)], HashSet::new());
    let mut root_shown = n.visible;
    while let Some(art) = arts.pop() {
        let (mut left, mut masks) = (vec![(&*art, root_shown)], HashSet::new());
        root_shown = true;
        while let Some((n, shown)) = left.pop() {
            if !shown {
                continue;
            }
            if n.appearance.items.iter().any(shows)
                || matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(|a| a.items.iter().any(shows)))
            {
                return true;
            }
            let changed = !n.extras().symbol_overrides.is_empty();
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && let Some(s) = doc.symbols.iter().find(|s| s.name == *symbol)
                && symbols.insert((s.name.as_str(), changed.then_some(n.id)))
            {
                arts.push(if changed { Cow::Owned(vectorcraft_doc::symbol_overrides::dynamic_art(&s.art, n)) } else { Cow::Borrowed(&*s.art) });
            }
            if let Some(m) = n.extras().mask.as_deref().filter(|m| !m.disabled && masks.insert(address(&m.art))) {
                left.push((&*m.art, true));
            }
            // A compound path paints its members' shapes with its own fills and strokes.
            if matches!(n.kind, NodeKind::Compound { .. }) {
                continue;
            }
            let in_blend = matches!(n.kind, NodeKind::Blend { .. });
            left.extend(n.children().into_iter().flatten().map(|c| (&**c, c.visible || in_blend)));
        }
    }
    false
}

/// The warnings for a pattern fill of too many tiles that is written as one color, and that is left out
/// of a plate.
const PATTERN_TILES: [&str; 2] = [
    "pattern fills with more tiles than a fill places are written as one color",
    "pattern fills with more tiles than a fill places are left out of plates when their art is an image, a symbol, type, a brush or another pattern",
];
/// The same for a pattern fill nested past [`vectorcraft_doc::pattern::MAX_TILE_DEPTH`].
const PATTERN_NESTED: [&str; 2] = [vectorcraft_doc::pattern::NESTED_WARNING, vectorcraft_doc::pattern::NESTED_OFF_PLATE_WARNING];

#[derive(Clone, Copy)]
pub(super) enum PaintOverprint {
    Object(bool),
    Character(bool),
}

/// Whether a character paint overprints. Plate preparation already applied Discard White Overprint.
pub(super) fn character_overprints(overprints: bool, paint: &Paint, plate: bool, discards_white: impl FnOnce(&Paint) -> bool) -> bool {
    overprints && !paint.is_none() && (plate || !discards_white(paint))
}

/// The paint by which the art that a brush draws for stroke `st` overprints: that of the stroke, or one with ink
/// for a stroke in a white that Discard White Overprint knocks out (`discards_white`) where the art paints
/// anything else (`has_ink`, as [`vectorcraft_brush::has_ink`] tells). Each paint of the art then overprints or
/// knocks out by itself ([`Exporter::brush_white_knocks_out`]).
pub(super) fn art_overprint_paint<'a>(
    st: &'a StrokeLayer,
    discards_white: &mut dyn FnMut(&Paint) -> bool,
    has_ink: impl FnOnce(&mut dyn FnMut(&Paint) -> bool) -> bool,
) -> Cow<'a, Paint> {
    if discards_white(&st.paint) && has_ink(discards_white) {
        Cow::Owned(Paint::solid(vectorcraft_color::Color::BLACK))
    } else {
        Cow::Borrowed(&st.paint)
    }
}

impl PaintOverprint {
    /// The overprint `on` of a fill or stroke at `opacity`. A clear one paints nothing that could overprint.
    pub(super) fn object(on: bool, opacity: f32) -> Self {
        Self::Object(on && opacity > 0.0)
    }

    /// The same for the characters of type.
    pub(super) fn character(on: bool, opacity: f32) -> Self {
        Self::Character(on && opacity > 0.0)
    }

    /// Whether the fill or stroke is set to overprint.
    fn asked(self) -> bool {
        match self {
            Self::Object(on) | Self::Character(on) => on,
        }
    }

    /// Sets the overprint blend state for `draw` and restores it afterward.
    /// Uses `mode`, the paint's own, to decide how to handle inks and whether the paint is marked to
    /// overprint ([`mode_overprints`]), and leaves pushing it to the caller. An object's mode leaves the
    /// mark and the inks: as on the canvas, the paint overprints first and the result blends (ISO 32000-1,
    /// 11.7.4.3).
    pub(super) fn draw<'a>(
        self,
        ex: &mut Exporter<'a>,
        s: &mut Surface,
        paint: &Paint,
        mode: BlendMode,
        draw: impl FnOnce(&mut Exporter<'a>, &mut Surface),
    ) {
        let on = self.asked();
        let marked = on && mode_overprints(mode);
        let outer = ex.overprint_blends;
        let outer_inkless = (ex.inkless_covers, ex.inkless_blends);
        let blended = s.compositing().blends;
        // The mode of a fill or stroke around this one applies to the paints until a group or a soft mask is
        // opened in it, which blends as a whole: the paints in that keep the inks below them there.
        ex.overprint_blends = mode != BlendMode::Normal || (outer && (!on || blended));
        // The object's mode blends the inks below an overprinting paint with themselves, also where the paint
        // has no ink.
        ex.inkless_blends |= on && blended && !ex.overprint_blends;
        ex.inkless_covers |= ex.inkless_blends;
        match self {
            Self::Object(_) => ex.overprinting(s, marked, paint, draw),
            Self::Character(_) => ex.char_overprinting(s, on, paint, draw),
        }
        ex.overprint_blends = outer;
        (ex.inkless_covers, ex.inkless_blends) = outer_inkless;
    }

    /// [`Self::draw`] for a fill or stroke of `paint` at `opacity` and `mode`. The contour writer selects
    /// overprint after it knows which paint it will emit. A clear paint shows nothing, so nothing is noted of
    /// it ([`Exporter::unseen_art`]). In opacity mask art it is written in the colors of the other paints there.
    pub(super) fn draw_non_contour<'a>(
        self,
        ex: &mut Exporter<'a>,
        s: &mut Surface,
        paint: &Paint,
        (opacity, mode): (f32, BlendMode),
        draw: impl FnOnce(&mut Exporter<'a>, &mut Surface),
    ) {
        let clear = opacity <= 0.0 && ex.image_left_out.is_none();
        ex.with_unseen(clear, |ex| {
            if matches!(paint, Paint::Gradient(g) if g.contour().is_some()) {
                draw(ex, s);
            } else {
                self.draw(ex, s, paint, mode, draw);
            }
        });
    }
}

/// An object's visual box for leaving out what is off the page. A plain group or layer also holds
/// the boxes of the members it is measured through ([`Node::editing_children`], in order), so that
/// the walk measures them once.
struct Measured {
    bounds: Option<Rect>,
    members: Vec<Measured>,
    /// For an element of a knockout group, the PDF layers it is in below that group, the outermost one
    /// first ([`Exporter::knockout_members`]).
    layers: Vec<usize>,
}

/// A hidden PDF layer among the elements of a knockout group. It paints nothing until a reader turns it
/// on, so it is no element of the group and counts toward none of its limits.
struct HiddenLayer<'a> {
    node: &'a Node,
    measured: Measured,
    /// How many of the elements are below it.
    at: usize,
}

/// Those of `hidden`, bottom first, that are right above the first `at` elements of their knockout group.
fn hidden_at<'h, 'a>(hidden: &'h [HiddenLayer<'a>], at: usize) -> &'h [HiddenLayer<'a>] {
    let from = hidden.partition_point(|h| h.at < at);
    let to = hidden.partition_point(|h| h.at <= at);
    hidden.get(from..to).unwrap_or_default()
}

/// An element of a knockout group that has hidden layers, or one that a hidden layer holds.
struct GroupPart<'a> {
    node: &'a Node,
    /// The box it paints in.
    area: Option<Rect>,
    /// The mesh-warped image of the group that it is a piece of ([`vectorcraft_effects::warp_piece_images`]).
    image: Option<usize>,
    /// The index of the lowest part of the hidden layer that holds it, whose art is drawn together. `None`
    /// for an element.
    hidden_from: Option<usize>,
}

/// The boxes of the parts of a knockout group, given in paint order, looked up by place.
struct PartsBelow<'p, 'a> {
    parts: &'p [GroupPart<'a>],
    /// The boxes of all the parts, and of those in hidden layers, topmost first: what
    /// [`PieceBoxes::above`] finds is below.
    all: PieceBoxes,
    hidden: PieceBoxes,
}

impl<'p, 'a> PartsBelow<'p, 'a> {
    fn new(parts: &'p [GroupPart<'a>]) -> Self {
        let all = PieceBoxes::new(parts.iter().rev().map(|part| part.area), 0.0);
        let hidden = PieceBoxes::new(parts.iter().rev().map(|part| part.area.filter(|_| part.hidden_from.is_some())), 0.0);
        PartsBelow { parts, all, hidden }
    }

    /// Whether the box of part `i` meets that of art below it: any art outside its own layer for a part of
    /// a hidden layer, and the art of hidden layers for an element. The pieces of its own image, which are
    /// cut to fit each other, don't count. True also when the lookups run out.
    fn meets(&self, i: usize) -> bool {
        let part = &self.parts[i];
        let Some(area) = part.area else { return false };
        let (boxes, from) = part.hidden_from.map_or((&self.hidden, i), |from| (&self.all, from));
        let last = self.parts.len() - 1;
        let other = |image: Option<usize>| image.is_none() || image != part.image;
        boxes.above(last - from, Some(area)).is_none_or(|below| below.into_iter().any(|j| other(self.parts[last - j].image)))
    }
}

/// Sets the image of each of `parts` that is a piece of a mesh-warped image, and returns the pieces of
/// each image.
fn find_piece_images<'a>(parts: &mut [GroupPart<'a>]) -> Vec<Vec<&'a Node>> {
    let pieces: Vec<&mut GroupPart<'a>> = parts.iter_mut().filter(|part| part.node.knockout_outline().is_some()).collect();
    let copies: Vec<Arc<Node>> = pieces.iter().map(|part| Arc::new(part.node.clone())).collect();
    let mut images: Vec<Vec<&'a Node>> = vec![];
    for (part, image) in pieces.into_iter().zip(vectorcraft_effects::warp_piece_images(&copies)) {
        part.image = image;
        let Some(i) = image else { continue };
        if images.len() <= i {
            images.resize_with(i + 1, Vec::new);
        }
        if let Some(of_image) = images.get_mut(i) {
            of_image.push(part.node);
        }
    }
    images
}

/// What is left of the PDF layers `layers` without the outermost ones that art in the layers `shared` is
/// in too.
fn layers_past<'l>(shared: &[usize], layers: &'l [usize]) -> &'l [usize] {
    let same = shared.iter().zip(layers).take_while(|(a, b)| a == b).count();
    layers.get(same..).unwrap_or_default()
}

/// The outline boxes of mixing and outline-knockout warp pieces, and image alpha for checking overlaps in paint order.
struct WarpPieceOverlaps {
    outlines: PieceBoxes,
    /// Those of `outlines` that can matter to a piece that paints only opaque pixels: of the pieces that
    /// mix or leave a part of their outline less than opaque.
    over_opaque: PieceBoxes,
    seams: WarpSeams,
}

impl WarpPieceOverlaps {
    /// The pieces above piece `i` whose boxes meet `bounds` and that it may need a mask of
    /// ([`PieceBoxes::above`]).
    fn above(&self, i: usize, bounds: Rect) -> Option<Vec<usize>> {
        let outlines = if self.seams.paints_opaque(i) { &self.over_opaque } else { &self.outlines };
        outlines.above(i, Some(bounds))
    }

    /// Whether a blending or overprinting piece overlaps a lower piece over opaque pixels.
    fn mixes_over_opaque(&self, elements: &[(&Node, Measured)], mixes: &[bool]) -> bool {
        for (i, (_, measured)) in elements.iter().enumerate() {
            let Some(bounds) = measured.bounds else { continue };
            let Some(above) = self.above(i, bounds) else { return false };
            if above.into_iter().any(|j| mixes[j] && self.seams.overlaps_opaquely(i, j)) {
                return true;
            }
        }
        false
    }
}

/// The knockout shape of a piece of a mesh-warped image, as the masks of the pieces below it draw it.
struct PieceMask {
    shape: Node,
    /// Whether `shape` is what the piece paints, for a piece whose opacity and mask define its knockout
    /// shape, and not its whole outline.
    painted: bool,
}

/// How the pieces of a mesh-warped image knock out the pieces below them ([`Exporter::warp_knockout`]).
struct WarpKnockout {
    /// Whether each piece blends with or overprints what is below it.
    mixes: Vec<bool>,
    /// The knockout shape of each piece that lower pieces or a fill may need a mask of. Empty when
    /// nothing is drawn through a mask.
    masks: Vec<Option<PieceMask>>,
    /// The highest piece that `masks` holds a shape of.
    last_mask: Option<usize>,
    /// The overlaps to look for masks in, when some piece may need one.
    overlaps: Option<WarpPieceOverlaps>,
    /// Whether the pieces are written as a PDF knockout group.
    knockout: bool,
}

impl WarpKnockout {
    /// Whether a mask of piece `j` (`c`) hides more of what is below than `c` knocks out, where
    /// `c` can show it: `c` knocks out by its own alpha, and the mask has its whole outline or art that is
    /// partly transparent.
    fn hides_too_much(&self, j: usize, c: &Node) -> bool {
        let exact = self.masks.get(j).and_then(Option::as_ref).is_some_and(|m| m.painted)
            && self.overlaps.as_ref().is_none_or(|overlaps| overlaps.seams.paints_opaque(j));
        c.knockout_shape && !exact
    }
}

/// How many segments of clipping paths the box of one layer is checked against. Past it, art counts as
/// if no clipping path hid it, which can only make the box larger.
const MAX_CLIP_SEGMENTS: usize = 1 << 20;

/// What the walk for the box of a layer's art ([`Exporter::drawn_box`]) knows.
struct LayerArt {
    /// Whether the boxes hold all the art.
    certain: bool,
    /// The clipping paths in the layer around the object, outermost first.
    clips: Vec<ArtClip>,
    /// The space of the layer → the space of the page.
    to_page: Affine,
    /// What is left of [`MAX_CLIP_SEGMENTS`].
    segments_left: usize,
}

/// What a knockout element shows and where it paints if its box is exact.
struct KnockoutArea {
    clear: bool,
    area: Option<Rect>,
}

/// What the hidden layers of a knockout group miss of its knockout when a reader turns them on
/// ([`Exporter::hidden_layers_knock_out`]).
#[derive(Clone, Copy, Default)]
struct HiddenKnockout {
    /// A hidden layer knocks out more of the art below it than it does drawn over that.
    below: bool,
    /// An element of the group knocks out more of a hidden layer below it than it does drawn over that.
    hidden: bool,
}

/// The soft mask of the elements above it that each hidden layer of a knockout group still to be drawn is
/// drawn through, the lowest first ([`Exporter::mask_unshown`]). `None` for one without a mask.
type HiddenMasks = std::vec::IntoIter<Option<krilla::mask::Mask>>;

/// An image whose opacity mask shares its corners.
struct MaskedImage {
    /// The image with the mask written into it as its alpha, when it could be, and that alpha.
    image: Option<(krilla::image::Image, crate::images::WrittenAlpha)>,
    /// A distorted image's art, when its masked image needs the size its pieces share.
    expanded: Option<Node>,
}

/// An element of a knockout group whose knockout shape a mask over the elements below it holds.
#[derive(Clone, Copy)]
struct KnockoutShape<'a> {
    node: &'a Node,
    measured: &'a Measured,
    /// How opaque the element is inside its knockout shape: its opacity, as a gray level below 255
    /// ([`Exporter::knockout_mask_art`]). 0 when the mask hides all that the shape covers, as it does
    /// under an element that blends with or overprints what is below it.
    level: u8,
    /// The element's opacity mask, which `level` is drawn through. `None` when `level` is 0.
    mask: Option<&'a OpacityMask>,
    /// The PDF layers the element is in that the element below is not in, the outermost one first. With
    /// one of them off, a reader leaves the shape out of the mask.
    layers: &'a [usize],
}

impl KnockoutShape<'_> {
    /// The shape with how opaque the element is inside it. The level is 0 for a piece of a
    /// mesh-warped image that knocks out its whole outline ([`Node::knocked_out_outline`]), which is
    /// not what it paints. `None` when the opacity mask would draw a brushed stroke or holds more
    /// objects than `search` may still visit.
    fn shown(self, search: &mut BrushSearch) -> Option<Self> {
        let node = self.node;
        let whole = paints_as_shape(node);
        let opacity = match node.knocked_out_outline() {
            Some(_) => 0.0,
            None if whole => 1.0,
            None => node.opacity,
        };
        let level = (opacity * 255.0).round().clamp(0.0, 254.0) as u8;
        let mask = node.extras().mask.as_deref().filter(|m| level > 0 && !whole && !m.disabled);
        if mask.is_some_and(|m| search.node(&m.art, true, 0)) {
            return None;
        }
        Some(Self { level, mask, ..self })
    }
}

/// The opacity masks that the painted parts of a clipping path share.
pub(super) type SharedMasks = HashMap<MaskId, SharedMask>;

/// An opacity mask that painted parts of a clipping path share.
pub(super) struct SharedMask {
    /// The box around all parts with the mask, or `None` if any can paint outside its box.
    area: Option<Rect>,
    /// Its drawing, once one of the parts has drawn it.
    drawn: Option<DrawnMask>,
}

/// What a clipping path still paints once its clip is open ([`Exporter::open_clip`]).
struct ClipPaints {
    /// The box of the clip when it is open. It is not when the artwork is drawn already.
    open: Option<Rect>,
    /// The fill to draw as the lowest element of the knockout group of the artwork.
    fill: Option<Arc<Node>>,
    /// The fill that is drawn already, below the artwork.
    painted: Option<Arc<Node>>,
    /// The strokes to draw over the artwork.
    stroke: Option<Arc<Node>>,
    /// The opacity masks that the parts share.
    shared: SharedMasks,
    /// The tagging override of the strokes.
    stroke_tagging: Option<StrokeTags>,
}

/// The fill of a clipping path while it is drawn, with the artwork it clips or before it.
struct ClipFill<'a> {
    node: &'a Node,
    /// What is around what the clipping path paints ([`crate::tags::PageLinks::open`]).
    own: Around,
    /// The clipping path.
    clip: &'a Node,
    /// Whether the clipping path paints strokes over the artwork.
    stroked: bool,
    /// The opacity masks that the parts of the clipping path share.
    shared: &'a mut SharedMasks,
    /// How the strokes of the clipping path are tagged, once its fill is drawn.
    stroke_tagging: Option<StrokeTags>,
}

/// The fill of the clipping path that a knockout group is in ([`Exporter::knockout_children`]).
enum GroupFill<'f, 'n> {
    /// Drawn already, below the group.
    Painted(&'f Node),
    /// To draw as the lowest element of the group.
    Lowest(&'f mut ClipFill<'n>),
}

/// How the type in the strokes that a clipping path paints is tagged, after its fills.
enum StrokeTags {
    /// As other passes of type that the fills tagged.
    Reuse(Tagging),
    /// As in the fills, without the characters in this range of the inline graphic.
    SkipNested(Range<usize>),
}

/// The frame positions in a clipping path that paints as a group of type.
fn clip_frame_order(clip: &Node) -> HashMap<NodeId, usize> {
    let mut order = HashMap::new();
    clip.walk(&mut |frame| {
        if matches!(frame.kind, NodeKind::Text(_)) {
            let index = order.len();
            order.entry(frame.id).or_insert(index);
        }
    });
    order
}

/// Put the inline clipping frames in reading order in the slots where the two passes record them.
fn order_inline_frames(clip: &Node, filled: &mut [(NodeId, String)], stroked: &mut [(NodeId, String)]) {
    let order = clip_frame_order(clip);
    let mut slots: Vec<_> = filled.iter_mut().chain(stroked).filter(|(id, _)| order.contains_key(id)).collect();
    let mut frames: Vec<_> = slots.iter_mut().map(|slot| (slot.0, std::mem::take(&mut slot.1))).collect();
    frames.sort_by_key(|(id, _)| order.get(id));
    for (slot, frame) in slots.into_iter().zip(frames) {
        *slot = frame;
    }
}

/// The drawing of an opacity mask.
pub(super) struct DrawnMask {
    /// The space and the page it is drawn for.
    transform: Transform,
    page: Rect,
    /// It is drawn for art that shows nothing ([`Exporter::unseen_art`]), and may lack part of its art.
    unseen: bool,
    /// The parts it is drawn for ([`Exporter::art_parts`]). It may lack art outside them.
    parts: Vec<Rect>,
    /// How many clipping paths are around it ([`Exporter::art_clips`]).
    clips: usize,
    /// `None` when it can't be drawn whole ([`Exporter::soft_mask`]).
    stream: Option<krilla::stream::Stream>,
}

/// Box `b` grown by `reach`, the room brush art or type can paint past it; `b` itself when `reach`
/// is 0.
fn grown(b: Option<Rect>, reach: f64) -> Option<Rect> {
    if reach > 0.0 { b.map(|b| b.inflate(reach, reach)) } else { b }
}

/// How far off the page's points art can seem placed by `to_page`, which holds `f32` numbers: 0 but for
/// a transform so far away that they round off whole points, as that of art enlarged beyond measure.
pub(super) fn placed_off(to_page: Affine) -> f64 {
    let [.., x, y] = to_page.as_coeffs();
    let off = x.abs().max(y.abs()) * f64::from(f32::EPSILON);
    if off >= 1.0 { off } else { 0.0 }
}

/// Whether what `m` measures is on `page`, or less than a point off it.
fn on_page(m: &Measured, page: Rect) -> bool {
    m.bounds.is_some_and(|b| rects_overlap(b.inflate(1.0, 1.0), page))
}

/// Whether `b` is a box with an area.
pub(super) fn has_area(b: Rect) -> bool {
    b.x0 < b.x1 && b.y0 < b.y1
}

/// How far the `f32` numbers of a file can move art between `v0` and `v1` that it writes in a space placed
/// at `scale`; 0 where that is less than 0.01. The control points of a cubic segment lie at most 5 times
/// as far from the origin as the segment does.
fn rounding(v0: f64, v1: f64, scale: f64) -> f64 {
    let off = any_rounding(v0, v1) * scale;
    if off >= 0.01 { off } else { 0.0 }
}

/// [`rounding`] in a space placed as it is, however small.
fn any_rounding(v0: f64, v1: f64) -> f64 {
    5.0 * v0.abs().max(v1.abs()) * f64::from(f32::EPSILON) / 2.0
}

/// `b` grown by how far the numbers of a file can move the art in it ([`rounding`]).
pub(super) fn rounded_out(b: Rect) -> Rect {
    b.inflate(rounding(b.x0, b.x1, 1.0), rounding(b.y0, b.y1, 1.0))
}

/// The farthest the numbers of a file can move art in the box `b`, across or down ([`any_rounding`]).
pub(super) fn moved_by_rounding(b: Rect) -> f64 {
    any_rounding(b.x0, b.x1).max(any_rounding(b.y0, b.y1))
}

/// `shown`, the box of art that is written in the box `own` and placed by `placed`, grown by how far the
/// numbers of a file can move it ([`rounding`]).
pub(super) fn placed_out(own: Rect, placed: Affine, shown: Rect) -> Rect {
    let [a, b, c, d, ..] = placed.as_coeffs();
    let scale = (a * a + b * b + c * c + d * d).sqrt();
    let off = rounding(own.x0, own.x1, scale).max(rounding(own.y0, own.y1, scale));
    shown.inflate(off, off)
}

/// Whether `n` holds a placed document, and the names of the symbols that it shows.
fn placed_art(n: &Node) -> (bool, HashSet<&str>) {
    let (mut placed, mut symbols) = (false, HashSet::new());
    n.walk(&mut |c| match &c.kind {
        NodeKind::PlacedDocument(_) => placed = true,
        NodeKind::SymbolInstance { symbol, .. } => {
            symbols.insert(symbol.as_str());
        }
        NodeKind::Text(t) => symbols.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.as_str())),
        _ => {}
    });
    (placed, symbols)
}

/// The names of the symbols of `doc` whose art holds a placed document, itself or in the symbols it shows.
fn symbols_placing(doc: &Document) -> HashSet<&str> {
    let mut shown_in: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut left = vec![];
    for symbol in &doc.symbols {
        let (placed, shown) = placed_art(&symbol.art);
        if placed {
            left.push(symbol.name.as_str());
        }
        for name in shown {
            shown_in.entry(name).or_default().push(&symbol.name);
        }
    }
    let mut placing = HashSet::new();
    while let Some(name) = left.pop() {
        if placing.insert(name) {
            left.extend(shown_in.get(name).into_iter().flatten());
        }
    }
    placing
}

/// The points of patch (`r`, `c`) of valid mesh `m` in the order a Type 6 shading lists them: down
/// the left edge (v), along the bottom (u), back up the right edge and back along the top.
fn patch_points(m: &vectorcraft_doc::live::GradientMesh, r: usize, c: usize) -> [(f32, f32); 12] {
    let (left, bottom, right, top) = (m.edge_v(r, c), m.edge_u(r + 1, c), m.edge_v(r, c + 1), m.edge_u(r, c));
    [left.p0, left.p1, left.p2, left.p3, bottom.p1, bottom.p2, bottom.p3, right.p2, right.p1, right.p0, top.p2, top.p1]
        .map(|p| (p.x as f32, p.y as f32))
}

/// Can the patch shade its own outline without folding across it? The differences of adjacent
/// tensor control points bound each directional derivative in a convex cone. If every pair of
/// derivatives has the same strict orientation, averaging them along any segment keeps them
/// independent, so distinct parameter points cannot map to the same point.
fn unfolded_patch(points: [(f32, f32); 12]) -> bool {
    let p = points.map(|(x, y)| Vec2::new(f64::from(x), f64::from(y)));
    let top = [p[0], p[11], p[10], p[9]];
    let bottom = [p[3], p[4], p[5], p[6]];
    let left = [p[0], p[1], p[2], p[3]];
    let right = [p[9], p[8], p[7], p[6]];
    // Raise the linear blending terms of the Coons surface to cubic degree in each direction.
    let net: [[Vec2; 4]; 4] = std::array::from_fn(|row| {
        let v = row as f64 / 3.0;
        std::array::from_fn(|col| {
            let u = col as f64 / 3.0;
            let bilinear = (p[0] * (1.0 - u) + p[9] * u) * (1.0 - v) + (p[3] * (1.0 - u) + p[6] * u) * v;
            top[col] * (1.0 - v) + bottom[col] * v + left[row] * (1.0 - u) + right[row] * u - bilinear
        })
    });
    let du: [[Vec2; 3]; 4] = std::array::from_fn(|row| std::array::from_fn(|col| net[row][col + 1] - net[row][col]));
    let dv: [[Vec2; 4]; 3] = std::array::from_fn(|row| std::array::from_fn(|col| net[row + 1][col] - net[row][col]));
    let orientation = du[0][0].cross(dv[0][0]).signum();
    du.into_iter().flatten().all(|u| {
        dv.iter().flatten().all(|v| {
            let cross = u.cross(*v) * orientation;
            // Keep near-parallel directions on the existing clipped path through PDF quantization.
            cross > 0.0 && cross * cross > 1e-12 * u.hypot2() * v.hypot2()
        })
    })
}

#[cfg(test)]
std::thread_local! {
    /// The objects this thread has measured for the walk and for the links (tests).
    pub(crate) static MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The opacity masks this thread has drawn (tests).
    pub(crate) static MASKS_DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static GENERATION_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(vectorcraft_doc::live::MAX_GENERATED) };
}

#[cfg(test)]
pub(super) fn generation_limit() -> usize {
    GENERATION_LIMIT.get()
}

#[cfg(not(test))]
pub(super) fn generation_limit() -> usize {
    vectorcraft_doc::live::max_generated()
}

impl<'a> Exporter<'a> {
    /// A search through art drawn where the exporter is now.
    fn brush_search(&self) -> BrushSearch<'_, 'a> {
        BrushSearch {
            overprints: self.overprint || self.darken_overprints,
            ungrouped: !self.groups_overprints(),
            plate: self.brush_plate.is_some(),
            pattern_depth: self.pattern_depth,
            ..BrushSearch::new(&self.symbols, &self.brushes, &self.period_copies)
        }
    }
}

impl Exporter<'_> {
    /// Opacity mask → luminosity soft mask. Outside the art the backdrop is black (clip) or white;
    /// invert is a white Difference rect on top (luminance is linear, so luma(1 − c) = 1 − luma(c)).
    /// `None` when an image of the art, or art past the coordinates a file holds
    /// ([`Self::past_limits`]), is left out, which would change what the mask hides.
    fn soft_mask(&mut self, s: &mut Surface, m: &OpacityMask, page: Rect) -> Option<krilla::stream::Stream> {
        #[cfg(test)]
        MASKS_DRAWN.with(|n| n.set(n.get() + 1));
        let transform = s.group_transform();
        let split = s.splits_resources();
        let mut sb = s.stream_builder();
        let mut ms = Surface::separate_stream(sb.surface(), split);
        ms.push_transform(&transform);
        // An opaque backdrop when it matters: white outside the art (no clip), or black for the
        // inverting Difference pass below to turn white.
        if !m.clip || m.invert {
            cover(&mut ms, page, if m.clip { 0 } else { 255 }, 1.0);
        }
        // Mask art is a picture of its own: it takes no part in a knockout group around the object,
        // and has no inks to overprint (its characters do not darken either). A reader doesn't read
        // its characters. The canvas masks with the brightness of its colors on screen, so a black
        // stays black instead of the color its black ink prints.
        let ink_colors = std::mem::take(&mut self.ink_colors);
        let rich_black = std::mem::take(&mut self.rich_black);
        let tagging = std::mem::take(&mut self.tagging);
        let knockout = std::mem::take(&mut self.knockout);
        let overprint = std::mem::take(&mut self.overprint);
        let darken = std::mem::take(&mut self.darken_overprints);
        // Nothing is noted for the mask of art that shows nothing: it is drawn without what can't be
        // written.
        let image_left_out = std::mem::replace(&mut self.image_left_out, (!self.unseen_art).then_some(false));
        let (brush_plate, brush_colors) = (self.brush_plate.take(), self.brush_colors.take());
        if darken {
            self.count_overprints(false);
        }
        let shared_masks = std::mem::take(&mut self.shared_masks);
        // What the mask hides is the luminance of its colors as they show.
        let shown_colors = std::mem::replace(&mut self.shown_colors, true);
        // Blending in the art doesn't reach the backdrop. An isolated group keeps it in, also where no
        // backdrop is drawn: `crate::import_mask::mask_spec` takes a rectangle under art that blends
        // outside such a group for the backdrop.
        let apart = self.mask_art_blends(&m.art);
        if apart {
            ms.push_isolated();
        }
        self.node(&mut ms, &m.art, page, true);
        if apart {
            ms.pop();
        }
        (self.ink_colors, self.rich_black, self.shown_colors) = (ink_colors, rich_black, shown_colors);
        self.tagging = tagging;
        self.shared_masks = shared_masks;
        (self.brush_plate, self.brush_colors) = (brush_plate, brush_colors);
        if darken {
            self.count_overprints(true);
        }
        let incomplete = self.image_left_out.unwrap_or(false);
        self.image_left_out = image_left_out.map(|outer| outer || incomplete);
        (self.knockout, self.overprint, self.darken_overprints) = (knockout, overprint, darken);
        if incomplete {
            ms.pop();
            ms.finish();
            return None;
        }
        if m.invert {
            ms.push_blend_mode(krilla::blend::BlendMode::Difference);
            cover(&mut ms, page, 255, 1.0);
            ms.pop();
        }
        ms.pop();
        ms.finish();
        Some(sb.finish())
    }

    /// Draw with `draw` art that shows nothing when `unseen`: what of it can't be written is not noted
    /// ([`Exporter::unseen_art`]).
    #[inline(never)]
    fn with_unseen<T>(&mut self, unseen: bool, draw: impl FnOnce(&mut Self) -> T) -> T {
        if !unseen || self.unseen_art {
            return draw(self);
        }
        let image_left_out = self.image_left_out.take();
        self.unseen_art = true;
        let drawn = draw(self);
        self.unseen_art = false;
        self.image_left_out = image_left_out;
        drawn
    }

    /// Draw with `draw` what shows only in the box `area`, in the drawing space of `s`, as the art of an
    /// opacity mask shows only where the masked object is: what can't be written is noted only there
    /// ([`Exporter::art_parts`]). `None` when it can show anywhere.
    #[inline(never)]
    fn with_shown_in<T>(&mut self, s: &mut Surface, area: Option<Rect>, draw: impl FnOnce(&mut Self, &mut Surface) -> T) -> T {
        let to_page = crate::surface::affine(s.page_transform());
        let area = area.filter(|_| to_page.determinant().abs() > 0.0).map(|area| to_page.transform_rect_bbox(area)).filter(Rect::is_finite);
        let Some(area) = area else { return draw(self, s) };
        let mut parts = if self.art_parts.is_empty() { vec![area] } else { self.art_parts.iter().map(|part| part.intersect(area)).collect() };
        parts.retain(|part| has_area(*part));
        if parts.is_empty() {
            return self.with_unseen(true, |ex| draw(ex, s));
        }
        let outer = std::mem::replace(&mut self.art_parts, parts);
        let drawn = draw(self, s);
        self.art_parts = outer;
        drawn
    }

    /// The children of a group, as the elements of a knockout group when it is one.
    pub(super) fn children(&mut self, s: &mut Surface, children: &[std::sync::Arc<Node>], page: Rect) {
        self.measured_children(s, children, page, &[], false);
    }

    /// [`Self::children`] with the boxes of the last members in `measured`, in an isolated group
    /// when `isolated`.
    ///
    /// Objects draw [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`] deep, on a stack of 1 MB (a Windows
    /// main thread). A function's stack frame has room for the locals of every branch, so each kind
    /// of object and of group is drawn by a function of its own that is never inlined into this
    /// walk: a level of plain groups then takes no room for knockout groups, masks and images.
    fn measured_children(&mut self, s: &mut Surface, children: &[std::sync::Arc<Node>], page: Rect, measured: &[Measured], isolated: bool) {
        if self.knockout {
            self.knockout_children(s, children, page, isolated, None);
            return;
        }
        if isolated {
            s.push_isolated();
        }
        let unmeasured = children.len().saturating_sub(measured.len());
        let boxes = |i: usize| i.checked_sub(unmeasured).and_then(|i| measured.get(i));
        self.stream_objects(s, children.len(), true, |ex, s, i| {
            ex.measured_node(s, &children[i], page, false, boxes(i));
        });
        if isolated {
            s.pop();
        }
    }

    /// Draws objects in order, starting a form when the current stream fills up.
    #[inline]
    fn stream_objects(&mut self, s: &mut Surface, len: usize, can_split: bool, mut draw: impl FnMut(&mut Self, &mut Surface, usize)) {
        let mut i = 0;
        while i < len {
            if can_split && s.stream_is_full() && !s.compositing().blends {
                self.objects_in_form(s, &mut i, len, &mut draw);
            } else {
                s.count_resources(1);
                draw(self, s, i);
                i += 1;
            }
        }
    }

    /// Draws objects starting at `i` in a separate form until it fills up.
    #[inline(never)]
    fn objects_in_form(&mut self, s: &mut Surface, i: &mut usize, len: usize, draw: &mut impl FnMut(&mut Self, &mut Surface, usize)) {
        crate::forms::plain_form(s, |s| {
            while *i < len && !s.stream_is_full() {
                s.count_resources(1);
                draw(self, s, *i);
                *i += 1;
            }
        });
    }

    /// The children of a knockout group ([`Self::measured_children`]), over `fill`, the fill of the
    /// clipping path they are in.
    #[inline(never)]
    fn knockout_children(&mut self, s: &mut Surface, children: &[std::sync::Arc<Node>], page: Rect, isolated: bool, fill: Option<GroupFill>) {
        let mut members = vec![];
        self.knockout_members(children, &mut vec![], &mut members);
        let (mut elements, mut hidden) = (vec![], vec![]);
        for (node, measured) in members {
            let shown = on_page(&measured, page);
            if node.visible && shown {
                elements.push((node, measured));
            } else if shown {
                hidden.push(HiddenLayer { node, measured, at: elements.len() });
            } else if self.carries_layers(node) {
                // The PDF layers off the page are written for their content. They paint nothing on the page,
                // so they are no elements of the group and count toward none of its limits.
                self.hidden_layers(s, &[HiddenLayer { node, measured, at: 0 }], page, false);
            }
        }
        self.knockout_on_page(s, elements, hidden, page, isolated, fill);
    }

    /// Draw `hidden`, PDF layers of a knockout group that paint nothing on the page as the file opens.
    /// With `knockout` they are elements of a PDF knockout group, each drawn as one
    /// ([`Self::shown_elements`]).
    #[inline(never)]
    fn hidden_layers(&mut self, s: &mut Surface, hidden: &[HiddenLayer], page: Rect, knockout: bool) {
        for HiddenLayer { node, measured, .. } in hidden {
            let unit = knockout && draws_ungrouped(node);
            if unit {
                let all = constant_mask(s, page, 1.0);
                s.push_mask(all);
            }
            self.in_pdf_layers(s, node, measured, &mut |ex, s| ex.measured_node(s, node, page, false, Some(measured)));
            if unit {
                s.pop();
            }
        }
    }

    /// Draw `hidden` ([`Self::hidden_layers`]), each through the next of `masks` when that is a mask.
    #[inline(never)]
    fn masked_hidden_layers(&mut self, s: &mut Surface, hidden: &[HiddenLayer], masks: &mut HiddenMasks, page: Rect) {
        for layer in hidden {
            let mask = masks.next().flatten();
            let masked = mask.is_some();
            if let Some(mask) = mask {
                s.push_mask(mask);
            }
            self.hidden_layers(s, std::slice::from_ref(layer), page, false);
            if masked {
                s.pop();
            }
        }
    }

    /// Add the elements of a knockout group of `children` ([`Node::knockout_elements`]) to `out`, with
    /// their boxes and the PDF layers they are in: `layers`, and the plain layers among `children` that
    /// contribute their members. The hidden layers that are written are added too, and layers that aren't
    /// written ([`super::transparency::Written::writes`]) contribute nothing.
    fn knockout_members<'c>(&self, children: &'c [std::sync::Arc<Node>], layers: &mut Vec<usize>, out: &mut Vec<(&'c Node, Measured)>) {
        for c in children {
            if c.is_ruler_guide() || !self.written().writes(c) {
                continue;
            }
            let layer = self.pdf_layer_of(c);
            match c.children() {
                Some(members) if c.visible && c.passes_knockout_through() => {
                    layers.extend(layer);
                    self.knockout_members(members, layers, out);
                    if layer.is_some() {
                        layers.pop();
                    }
                }
                _ => out.push((&**c, Measured { layers: layers.clone(), ..self.measure(c) })),
            }
        }
    }

    /// The PDF layer that `n` is written as ([`crate::forms::pdf_layers`]), when it is one.
    fn pdf_layer_of(&self, n: &Node) -> Option<usize> {
        self.layer_index.get(&address(n)).copied().filter(|_| self.layers)
    }

    /// Draw `n`, an element of a knockout group with its box in `measured`, with `draw` as the content of
    /// the PDF layers it is in below the group ([`Measured::layers`]).
    fn in_pdf_layers(&mut self, s: &mut Surface, n: &Node, measured: &Measured, draw: &mut dyn FnMut(&mut Self, &mut Surface)) {
        if measured.layers.is_empty() {
            return draw(self, s);
        }
        let area = self.layer_area(s, n, Some(measured));
        self.in_layer_forms(s, &measured.layers, area, draw);
    }

    /// Draw with `draw` art that paints in the box `area` as the content of the PDF layers `layers`, each
    /// one in the one before it.
    fn in_layer_forms(&mut self, s: &mut Surface, layers: &[usize], area: Rect, draw: &mut dyn FnMut(&mut Self, &mut Surface)) {
        let Some((&layer, inner)) = layers.split_first() else { return draw(self, s) };
        crate::forms::layer_form(s, layer, area, |s| self.in_layer_forms(s, inner, area, draw));
    }

    /// Draw the `elements` of a knockout group that are on the page ([`Self::knockout_children`]), over
    /// `fill`, and the `hidden` layers at their places among them.
    ///
    /// Hidden layers below or above all the elements are drawn outside the group unless a hidden layer
    /// mixes with what is below it and needs the group's isolation.
    #[inline(never)]
    fn knockout_on_page(
        &mut self,
        s: &mut Surface,
        elements: Vec<(&Node, Measured)>,
        mut hidden: Vec<HiddenLayer>,
        page: Rect,
        isolated: bool,
        fill: Option<GroupFill>,
    ) {
        let mut elements: Vec<(&Node, Measured)> = elements;
        let pieces = !elements.is_empty() && elements.iter().all(|(c, _)| c.knockout_outline().is_some());
        let (painted, mut fill) = match fill {
            Some(GroupFill::Painted(node)) => (Some(node).filter(|n| n.visible), None),
            Some(GroupFill::Lowest(fill)) => (None, Some(fill).filter(|f| f.node.visible)),
            None => (None, None),
        };
        if !pieces {
            let lowest = fill.as_deref().map(|f| (f.node, self.measure(f.node))).filter(|(_, m)| on_page(m, page));
            match lowest {
                Some(element) => {
                    elements.insert(0, element);
                    hidden.iter_mut().for_each(|h| h.at += 1);
                }
                None => fill = None,
            }
        }
        let fill_below = fill.as_deref().filter(|_| pieces).map(|f| f.node);
        let knocks_out = self.hidden_layers_knock_out(&elements, &hidden, fill_below.or(painted));
        if knocks_out.below {
            self.warn(KNOCKOUT_HIDDEN);
        }
        let around = isolated && hidden.iter().any(|h| self.mixes_below(h.node));
        if around {
            // An import puts all the art of the group on one layer, which is right when one layer holds it.
            let holds_layers = |n: &Node| n.children().is_some_and(|members| members.iter().any(|c| self.carries_layers(c)));
            let one_layer = elements.is_empty() && matches!(hidden.as_slice(), [only] if !holds_layers(only.node));
            if !one_layer {
                self.warn(KNOCKOUT_ONE_LAYER);
            }
            s.push_isolated();
        }
        if elements.is_empty() {
            self.hidden_layers(s, &hidden, page, false);
        } else {
            let above = hidden.split_off(hidden.partition_point(|h| h.at < elements.len()));
            // The fill under the pieces of an image is no element, and the hidden layers go over it.
            let lowest = if pieces && fill.is_some() { 0 } else { hidden.partition_point(|h| h.at == 0) };
            let none_between = hidden.len() == lowest;
            // An import puts an isolated group on one layer and leaves out the art of the hidden ones in it,
            // so a group that isolates nothing is not isolated around hidden layers.
            let isolates = || elements.iter().map(|(c, _)| *c).chain(fill_below).any(|c| self.mixes_below(c));
            let isolated = isolated && !around && (none_between || isolates());
            if isolated && !none_between && !self.in_knockout_mask {
                self.warn(KNOCKOUT_ONE_LAYER);
            }
            let masked = if pieces {
                let between = hidden.split_off(lowest);
                self.hidden_layers(s, &hidden, page, false);
                self.image_pieces(s, elements, &between, page, isolated, fill);
                false
            } else {
                self.shown_elements(s, elements, hidden, page, isolated, fill)
            };
            if knocks_out.hidden && !masked {
                self.warn(KNOCKOUT_HIDDEN);
            }
            self.hidden_layers(s, &above, page, false);
        }
        if around {
            s.pop();
        }
    }

    /// Whether element `c` of a knockout group leaves less of the art below it than it does drawn over it:
    /// it is less opaque than its knockout shape, or it blends with or overprints what is below it.
    fn knocks_out_more(&self, c: &Node) -> bool {
        !paints_as_shape(c) || self.mixes_below(c)
    }

    /// Whether one of the `hidden` layers of a knockout group, turned on in a reader, would knock out more
    /// of the art below it than it does drawn over that, and whether one of the `elements` above would knock
    /// out more of it. Art is below other art where their boxes meet ([`PartsBelow`]). The visible clipping
    /// path fill that is no element of the group (`fill_below`), under pieces of a mesh-warped image or drawn
    /// before the group, counts as art below all the elements.
    #[inline(never)]
    fn hidden_layers_knock_out(&self, elements: &[(&Node, Measured)], hidden: &[HiddenLayer], fill_below: Option<&Node>) -> HiddenKnockout {
        if hidden.is_empty() {
            return HiddenKnockout::default();
        }
        let mut parts: Vec<GroupPart> = vec![];
        if let Some(node) = fill_below {
            parts.push(GroupPart { node, area: self.measure(node).bounds, image: None, hidden_from: None });
        }
        for i in 0..=elements.len() {
            for h in hidden_at(hidden, i) {
                let from = parts.len();
                self.hidden_layer_parts(h.node, from, &mut parts);
            }
            if let Some((node, m)) = elements.get(i) {
                parts.push(GroupPart { node, area: m.bounds, image: None, hidden_from: None });
            }
        }
        let images = find_piece_images(&mut parts);
        // Each image is read once, and only when a piece of it is over other art.
        let translucent: Vec<std::cell::OnceCell<bool>> = images.iter().map(|_| std::cell::OnceCell::new()).collect();
        let more = |part: &GroupPart| {
            if part.node.knocked_out_outline().is_none() {
                return self.knocks_out_more(part.node);
            }
            let image = part.image.and_then(|i| images.get(i).zip(translucent.get(i)));
            let shows_through = match image {
                Some((pieces, known)) => *known.get_or_init(|| self.pieces_show_through(pieces)),
                None => self.pieces_show_through(&[part.node]),
            };
            shows_through || self.mixes_below(part.node)
        };
        let below = PartsBelow::new(&parts);
        let any = |of_hidden: bool| parts.iter().enumerate().any(|(i, part)| part.hidden_from.is_some() == of_hidden && below.meets(i) && more(part));
        HiddenKnockout { below: any(true), hidden: any(false) }
    }

    /// Whether a piece of a mesh-warped image among `pieces` can show what is below it inside its outline.
    #[inline(never)]
    fn pieces_show_through(&self, pieces: &[&Node]) -> bool {
        let under = self.piece_image.as_ref().and_then(super::images::PieceImage::piece_alpha);
        let unread = vectorcraft_effects::unread_warp_pieces(self.doc, pieces, under.as_ref(), false);
        vectorcraft_effects::warp_pieces_show_through(pieces, unread.as_deref())
    }

    /// Add the elements of a knockout group that hidden layer `n` holds to `out`: the members of a plain
    /// layer, those of the hidden layers written in it included, or `n` itself. The lowest of all that the
    /// layer holds is at `from`.
    fn hidden_layer_parts<'c>(&self, n: &'c Node, from: usize, out: &mut Vec<GroupPart<'c>>) {
        match n.children() {
            Some(members) if n.passes_knockout_through() => {
                for c in members.iter().filter(|c| !c.is_ruler_guide() && self.written().writes(c)) {
                    self.hidden_layer_parts(c, from, out);
                }
            }
            _ => out.push(GroupPart { node: n, area: self.measure(n).bounds, image: None, hidden_from: Some(from) }),
        }
    }

    /// Draw the `elements` of a knockout group ([`Self::knockout_on_page`]), the lowest one as `fill` when
    /// it is that one, and the `hidden` layers below and between them. The lowest hidden layers, below all the
    /// elements, are drawn outside the group. Whether the hidden layers have the soft masks that they need, or
    /// a warning for it.
    #[inline(never)]
    fn shown_elements(
        &mut self,
        s: &mut Surface,
        mut elements: Vec<(&Node, Measured)>,
        mut hidden: Vec<HiddenLayer>,
        page: Rect,
        isolated: bool,
        mut fill: Option<&mut ClipFill>,
    ) -> bool {
        let areas: Vec<_> =
            elements.iter().map(|(c, m)| KnockoutArea { clear: self.shows_nothing(c), area: m.bounds.filter(|_| !self.brushed(c)) }).collect();
        let several = elements.len() > 1 && !self.stack_in_flat_file(&elements);
        // A PDF knockout group (`/K`) knocks out by the area each element paints. Where an element
        // above another knocks out by less (its opacity or mask defines its knockout shape, or it
        // paints translucently), the elements below one that does not paint as its knockout shape
        // are each drawn through one soft mask of the elements above them that overlap them, while
        // those masks hold no more than [`MAX_KNOCKOUT_MASK_OBJECTS`] objects and no brushed stroke.
        // Elements with hidden layers between them are drawn so too, where they can, or without masks where
        // none needs one: an import keeps the art of a transparency group on one layer, and would have to
        // leave the hidden art out. So are hidden layers below a translucent element, also a single one: each
        // is drawn through a soft mask of the elements above it.
        let under = hidden.partition_point(|h| h.at == 0);
        let between = hidden.len() > under;
        let plain = between && !elements.iter().skip(1).any(|(c, _)| self.knocks_out_more(c));
        let needed = several && !plain && self.needs_element_masks(s, &elements, fill.is_some());
        let for_hidden = (between && !plain) || self.needs_hidden_masks(&elements, &hidden[..under]);
        if needed || (for_hidden && !self.in_knockout_mask) {
            let warned = self.warnings.len();
            if let Some(mut masks) = self.element_masks(s, (elements.as_slice(), hidden.as_slice()), &areas, page) {
                let (lowest, hidden) = hidden.split_at(under);
                if !lowest.is_empty() {
                    self.leaving_tiles(&masks.tiled, |ex| ex.masked_hidden_layers(s, lowest, &mut masks.hidden, page));
                }
                if isolated {
                    s.push_isolated();
                }
                self.draw_masked(s, (elements.as_slice(), hidden), &areas, masks, page, fill);
                if isolated {
                    s.pop();
                }
                return true;
            }
            if !needed || fill.is_some() {
                // Art that is written once warns only the first time, so those warnings stay.
                let made = self.warnings.split_off(warned);
                self.warnings.extend(made.into_iter().filter(|w| w != KNOCKOUT_BRUSHES && w != KNOCKOUT_SHAPES));
            }
            // A PDF knockout group would hide the fill below all that the elements paint. The fill is
            // drawn below the group instead, and shows through its elements. In a mask, the objects
            // counted so far stay counted, so a group that ran out of them makes no masks again.
            if needed && let Some(fill) = fill {
                self.warn(KNOCKOUT_FILL);
                self.clip_fill(s, fill, page, None);
                // The fill is the lowest element.
                elements.remove(0);
                hidden.iter_mut().for_each(|h| h.at = h.at.saturating_sub(1));
                self.knockout_on_page(s, elements, hidden, page, isolated, None);
                // That gave the warnings for the hidden layers.
                return true;
            }
        }
        let knockout = several && !plain;
        if knockout && between && !self.in_knockout_mask {
            self.warn(KNOCKOUT_ONE_LAYER);
        }
        let (lowest, hidden) = hidden.split_at(under);
        self.hidden_layers(s, lowest, page, false);
        let group = knockout || isolated;
        if group {
            s.push_group(krilla::blend::GroupOptions { isolated, knockout });
        }
        for (i, (c, _)) in elements.iter().enumerate() {
            // In a PDF knockout group each painting operation knocks out the ones before it. An
            // element drawn with several is one non-isolated group (drawn through a full alpha
            // mask), so that its own fills and strokes don't knock each other out; its opacity
            // or opacity mask makes it one already.
            let unit = knockout && !one_paint(c) && draws_ungrouped(c);
            self.hidden_layers(s, hidden_at(hidden, i), page, knockout);
            if unit {
                let all = constant_mask(s, page, 1.0);
                s.push_mask(all);
            }
            self.knockout_element(s, &elements, &areas, i, page, fill.as_deref_mut());
            if unit {
                s.pop();
            }
        }
        if group {
            s.pop();
        }
        false
    }

    /// Draw element `i` of the knockout group of `elements`, as `fill` when it is that one. One that is
    /// clear in `areas` ([`Self::shows_nothing`]) changes the picture only where it knocks out an element
    /// below it that is not. With such elements below it, it counts wherever it is when one of their
    /// boxes is not known, or when there are more than `MAX_BELOW` elements below it.
    #[inline(never)]
    fn knockout_element(
        &mut self,
        s: &mut Surface,
        elements: &[(&Node, Measured)],
        areas: &[KnockoutArea],
        i: usize,
        page: Rect,
        fill: Option<&mut ClipFill>,
    ) {
        /// Keeps the comparisons for a large group from growing with the square of its elements.
        const MAX_BELOW: usize = 1024;
        let (n, measured) = &elements[i];
        let mut fill = fill.filter(|f| std::ptr::eq(f.node, *n));
        let mut draw = |ex: &mut Self, s: &mut Surface| {
            ex.in_pdf_layers(s, n, measured, &mut |ex, s| match fill.as_deref_mut() {
                Some(fill) => ex.clip_fill(s, fill, page, Some(measured)),
                None => ex.measured_node(s, n, page, false, Some(measured)),
            });
        };
        if !areas[i].clear || self.unseen_art || i > MAX_BELOW {
            draw(self, s);
            return;
        }
        let mut below = areas[..i].iter().filter(|under| !under.clear).peekable();
        // Without opacity, an element whose opacity defines its knockout shape knocks out nothing.
        let overlap = if below.peek().is_none() || (n.opacity <= 0.0 && n.knockout_shape) {
            Some(None)
        } else {
            areas[i].area.and_then(|area| {
                below.try_fold(None, |overlap, under| {
                    let part = under.area?.intersect(area);
                    Some(craft_geom::union_opt(overlap, has_area(part).then_some(part)))
                })
            })
        };
        match overlap {
            None => draw(self, s),
            Some(None) => self.with_unseen(true, |ex| draw(ex, s)),
            Some(area) => self.with_shown_in(s, area, draw),
        }
    }

    /// Whether the elements of a knockout group (with their boxes) are drawn over each other without a
    /// group: in a PDF 1.3 file, which has no transparency groups, when that looks the same. Each one
    /// above another is then as opaque as its knockout shape ([`paints_as_shape`]) and does not blend with
    /// or overprint what is below it, also when it isolates blending.
    #[inline(never)]
    fn stack_in_flat_file(&self, elements: &[(&Node, Measured)]) -> bool {
        self.pdf13 && elements.iter().skip(1).all(|(c, _)| paints_as_shape(c) && !self.mixes_below(c))
    }

    /// Whether the elements of a knockout group (with their boxes) are to be drawn through soft masks:
    /// one above another knocks out by less than the area it paints, or, when the lowest is the fill of
    /// a clipping path (`over_fill`), a path in them may need a mask of its parts, which can't be used in
    /// a PDF knockout group ([`Self::may_need_parts_mask`]).
    #[inline(never)]
    fn needs_element_masks(&self, s: &Surface, elements: &[(&Node, Measured)], over_fill: bool) -> bool {
        let brushed = |st: &StrokeLayer| over_fill && self.brush_paints_opaque(st);
        !elements.iter().skip(1).all(|(c, _)| shape_is_coverage(c, &brushed))
            || (over_fill && elements.iter().any(|(c, _)| self.may_need_parts_mask(s, c)))
    }

    /// Whether a layer of `lowest`, the hidden layers below all the `elements` of a knockout group, needs a
    /// soft mask of those above it: the box of one that knocks out more than it paints over
    /// ([`Self::knocks_out_more`]) meets theirs.
    #[inline(never)]
    fn needs_hidden_masks(&self, elements: &[(&Node, Measured)], lowest: &[HiddenLayer]) -> bool {
        let Some(around) = lowest.iter().fold(None, |around, h| craft_geom::union_opt(around, h.measured.bounds)) else { return false };
        let meets = |bounds: Option<Rect>| bounds.is_none_or(|b| rects_overlap(b, around));
        elements.iter().any(|(c, m)| meets(m.bounds) && self.knocks_out_more(c))
    }

    /// Whether the brush of `st` paints opaquely where it paints, when the paint of `st` is opaque. A
    /// stroke whose brush the export does not have is drawn plain.
    fn brush_paints_opaque(&self, st: &StrokeLayer) -> bool {
        self.brushes.stroke(self.doc, st).is_none_or(|b| {
            // The bristles are translucent, and the art of a brush draws without its own brushed strokes.
            !matches!(b.kind, vectorcraft_brush::BrushKind::Bristle(_)) && b.art().into_iter().all(|art| wholly_opaque(art, &|_| true))
        })
    }

    /// Draw the elements of a knockout group (with their boxes, and what they show in `areas`) through
    /// `masks`, the lowest one as `fill` when it is that one, and the `hidden` layers between them, each
    /// through its own mask of the elements above it when it has one.
    ///
    /// No mask holds the shape of one of the `hidden` layers. A program that draws the file with every
    /// layer on, or one that does not read optional content in masks, would cut it out of the visible art.
    /// The shape of an element that holds a hidden layer has that layer's art as content of the layer.
    #[inline(never)]
    fn draw_masked(
        &mut self,
        s: &mut Surface,
        (elements, hidden): (&[(&Node, Measured)], &[HiddenLayer]),
        areas: &[KnockoutArea],
        masks: ElementMasks,
        page: Rect,
        mut fill: Option<&mut ClipFill>,
    ) {
        let ElementMasks { masks, tiled, hidden: mut hidden_masks } = masks;
        for (i, mask) in masks.into_iter().enumerate() {
            let below = hidden_at(hidden, i);
            if !below.is_empty() {
                self.leaving_tiles(tiled.get(i..).unwrap_or_default(), |ex| ex.masked_hidden_layers(s, below, &mut hidden_masks, page));
            }
            let masked = mask.is_some();
            if let Some(mask) = mask {
                s.push_mask(mask);
            }
            // Each element leaves the ones still to be drawn room for the tiles that the masks
            // below them were cut to, and for those of the masks inside them.
            self.leaving_tiles(tiled.get(i + 1..).unwrap_or_default(), |ex| {
                ex.knockout_element(s, elements, areas, i, page, fill.as_deref_mut());
            });
            if masked {
                s.pop();
            }
        }
    }

    /// Draw with `draw`, leaving room for the pattern tiles of elements that hold `tiled`.
    fn leaving_tiles(&mut self, tiled: &[Tiled], draw: impl FnOnce(&mut Self)) {
        let [art, inner] = self.tiles_needed(tiled);
        let (art, inner) = (keep_back(&mut self.tile_work, art), keep_back(&mut self.mask_tile_work, inner));
        draw(self);
        self.tile_work.give_back(self.tile_work.left() + art);
        self.mask_tile_work.give_back(self.mask_tile_work.left() + inner);
    }

    /// Draw the fill of a clipping path under the pieces of a mesh-warped image (`elements`), through a
    /// mask of the knockout shapes of those that mix with it or can leave their outline partly uncovered
    /// (`unread`, [`vectorcraft_effects::unread_warp_pieces`]).
    #[inline(never)]
    fn fill_under_pieces(
        &mut self,
        s: &mut Surface,
        fill: &mut ClipFill,
        elements: &[(&Node, Measured)],
        plan: &WarpKnockout,
        unread: Option<&[bool]>,
        page: Rect,
    ) {
        let shows = |i: usize| plan.mixes[i] || unread.is_none_or(|unread| unread[i]);
        let masking: Vec<(usize, &PieceMask)> =
            plan.masks.iter().enumerate().filter(|(i, _)| shows(*i)).filter_map(|(i, m)| Some((i, m.as_ref()?))).collect();
        if masking.iter().any(|(i, _)| plan.hides_too_much(*i, elements[*i].0)) {
            self.warn(KNOCKOUT_HIDES);
        }
        let shapes: Vec<(&Node, &[usize])> = masking.iter().map(|(i, m)| (&m.shape, elements[*i].1.layers.as_slice())).collect();
        if !shapes.is_empty() {
            let mask = self.shapes_mask(s, &shapes, page);
            s.push_mask(mask);
        }
        self.clip_fill(s, fill, page, None);
        if !shapes.is_empty() {
            s.pop();
        }
    }

    /// Whether elements of the knockout group of `art` leave less of a fill below them than they do
    /// drawn over it: one is less opaque than its knockout shape, or it blends with or overprints what
    /// is below it. Always false in a file or on a page without transparency.
    #[inline(never)]
    fn knocks_out_fill(&self, art: &[Arc<Node>]) -> bool {
        if self.pdf13 || self.flattened {
            return false;
        }
        Node::knockout_elements(art).into_iter().any(|c| !paints_as_shape(c) || (!self.draws_over(c, false) && self.mixes_below(c)))
    }

    /// The pieces of a mesh-warped image (`elements`, each with its box), each reaching past its
    /// triangle by a set distance on the page ([`vectorcraft_effects::page_warp_piece`]), so that a
    /// viewer shows no seams between them. They are drawn over `fill`, the fill of the clipping path
    /// they are in, as a knockout group that is isolated when `isolated`. The `hidden` layers are drawn at
    /// their places among them.
    #[inline(never)]
    fn image_pieces(
        &mut self,
        s: &mut Surface,
        elements: Vec<(&Node, Measured)>,
        hidden: &[HiddenLayer],
        page: Rect,
        isolated: bool,
        fill: Option<&mut ClipFill>,
    ) {
        if fill.is_none()
            && hidden.is_empty()
            && let Some((mode, plain)) = self.evenly_blended(&elements)
        {
            if isolated {
                s.push_isolated();
            }
            s.push_blend_mode(blend(mode));
            s.push_isolated();
            let elements = plain.iter().zip(elements).map(|(c, (_, measured))| (c, measured)).collect();
            self.image_pieces(s, elements, &[], page, false, None);
            s.pop();
            s.pop();
            if isolated {
                s.pop();
            }
            return;
        }
        // The pieces as the document has them, whose outlines tell whether an image was moved.
        let cut: Vec<&Node> = elements.iter().map(|(c, _)| *c).collect();
        let unread = {
            let under = self.piece_image.as_ref().and_then(super::images::PieceImage::piece_alpha);
            vectorcraft_effects::unread_warp_pieces(self.doc, &cut, under.as_ref(), false)
        };
        let can_show = vectorcraft_effects::warp_pieces_show_through(&cut, unread.as_deref());
        let placed = self.page_xf * self.tile_placement;
        let wide: Vec<Option<Node>> = cut.iter().map(|c| vectorcraft_effects::page_warp_piece(c, placed, can_show)).collect();
        let elements: Vec<(&Node, Measured)> = elements
            .into_iter()
            .zip(&wide)
            .map(|((c, m), w)| match w {
                Some(w) => (w, Measured { layers: m.layers, ..self.measure(w) }),
                None => (c, m),
            })
            .collect();
        let plan = self.warp_knockout(&cut, &elements, unread.as_deref(), can_show, fill.is_some());
        if plan.knockout && !hidden.is_empty() && !self.in_knockout_mask {
            self.warn(KNOCKOUT_ONE_LAYER);
        }
        // The fill is drawn below the PDF knockout group, in the isolated group around both.
        let around = isolated && (fill.is_some() || !plan.knockout);
        if around {
            s.push_isolated();
        }
        if let Some(fill) = fill {
            self.fill_under_pieces(s, fill, &elements, &plan, unread.as_deref(), page);
        }
        if plan.knockout {
            s.push_group(krilla::blend::GroupOptions { isolated: isolated && !around, knockout: true });
        }
        self.warp_pieces(s, &elements, hidden, &plan, page);
        if plan.knockout {
            s.pop();
        }
        if around {
            s.pop();
        }
    }

    /// The blend mode that all the pieces of a mesh-warped image (`elements`) have, and the pieces without
    /// it. In one group with that blend mode they need no PDF knockout group and no mask over opaque
    /// overlaps. `None` when a piece can't have its blend mode on the group
    /// ([`vectorcraft_effects::blends_with_its_group`]) or still mixes with what is below it.
    fn evenly_blended(&self, elements: &[(&Node, Measured)]) -> Option<(BlendMode, Vec<Node>)> {
        let mode = elements.first()?.0.blend;
        let even = |c: &Node| c.blend == mode && vectorcraft_effects::blends_with_its_group(c, mode);
        if elements.len() < 2 || !elements.iter().all(|(c, _)| even(c)) {
            return None;
        }
        let plain = |c: &Node| {
            let mut c = c.clone();
            c.blend = BlendMode::Normal;
            (!self.mixes_below(&c)).then_some(c)
        };
        let plain = elements.iter().map(|(c, _)| plain(c)).collect::<Option<Vec<_>>>()?;
        Some((mode, plain))
    }

    /// How the pieces of a mesh-warped image knock out the pieces below them: `cut` as the document has
    /// them and `elements` as they are drawn, `over_fill` over the fill of a clipping path.
    /// A PDF knockout group (`/K`) lets a piece mix with the art below the group along its antialiased
    /// edge (ISO 32000-1, 11.4.6). It requires a mixing piece above the lowest, clips or plain masks,
    /// and full outline coverage for pieces whose alpha defines their knockout shape.
    /// A piece above the lowest must paint within its outline. With `knockout_shape` on, its clipping
    /// path can also paint past it with opaque paint, which a PDF knockout group erases the lower
    /// pieces under completely.
    /// When a piece is translucent (`unread` is `None`, [`vectorcraft_effects::unread_warp_pieces`]), a
    /// mixing piece must overlap a lower piece over opaque pixels. Soft masks handle overlaps that show
    /// through ([`Self::warp_pieces`]), which `can_show` says there can be.
    #[inline(never)]
    fn warp_knockout(&self, cut: &[&Node], elements: &[(&Node, Measured)], unread: Option<&[bool]>, can_show: bool, over_fill: bool) -> WarpKnockout {
        let mixes: Vec<bool> = elements.iter().map(|(c, _)| self.mixes_below(c)).collect();
        let mix = mixes.iter().skip(1).any(|m| *m);
        let by_outline = elements.iter().enumerate().all(|(i, (c, _))| !c.knockout_shape || unread.is_some_and(|unread| !unread[i]));
        let clips = |c: &Node| c.extras().mask.as_deref().is_none_or(|m| m.disabled) || vectorcraft_effects::clipped_warp_piece(c).is_some();
        let erases_as_painted = |c: &Node| vectorcraft_effects::paints_within_knockout_outline(c) || c.knockout_shape && clip_paints_opaque(c);
        let can_knock_out = mix && by_outline && elements.iter().enumerate().all(|(i, (c, _))| clips(c) && (i == 0 || erases_as_painted(c)));
        let look = can_show || mix && !can_knock_out;
        let masks: Vec<Option<PieceMask>> =
            if look || over_fill { elements.iter().zip(&mixes).map(|((c, _), mixes)| self.piece_mask(c, *mixes)).collect() } else { vec![] };
        let overlaps = look.then(|| {
            let shape_box = |((c, measured), mask): (&(&Node, Measured), &Option<PieceMask>)| match mask {
                Some(mask) if mask.painted => measured.bounds,
                Some(_) => vectorcraft_effects::knockout_outline_box(c),
                None => None,
            };
            let under = self.piece_image.as_ref().and_then(super::images::PieceImage::piece_alpha);
            let drawn: Vec<&Node> = elements.iter().map(|(c, _)| *c).collect();
            let seams = WarpSeams::under(self.doc, cut, under.as_ref()).drawn_as(&drawn);
            let boxes: Vec<Option<Rect>> = elements.iter().zip(&masks).map(shape_box).collect();
            let uncovered = boxes.iter().enumerate().map(|(j, b)| b.filter(|_| mixes[j] || !seams.covers_outline(j)));
            WarpPieceOverlaps { over_opaque: PieceBoxes::new(uncovered, 1.0), outlines: PieceBoxes::new(boxes.iter().copied(), 1.0), seams }
        });
        let knockout = can_knock_out && (unread.is_some() || overlaps.as_ref().is_some_and(|o| o.mixes_over_opaque(elements, &mixes)));
        let last_mask = masks.iter().rposition(Option::is_some);
        WarpKnockout { mixes, masks, last_mask, overlaps, knockout }
    }

    /// The shape that a mask below piece `c` of a mesh-warped image leaves out. A piece knocks out its
    /// whole outline. One whose opacity and mask define its knockout shape knocks out what it paints: the
    /// lower pieces need no mask of it (`None`) unless it mixes with them (`mixes`). When what it paints
    /// is not plain enough to draw again in the mask of each piece below ([`Self::plain_piece`]), the
    /// mask takes the whole outline.
    fn piece_mask(&self, c: &Node, mixes: bool) -> Option<PieceMask> {
        if c.knockout_shape {
            if !mixes {
                return None;
            }
            if self.plain_piece(c) {
                let mut shape = c.clone();
                shape.blend = BlendMode::Normal;
                return Some(PieceMask { shape, painted: true });
            }
        }
        let shape = vectorcraft_effects::knockout_silhouette(c, vectorcraft_doc::color::Color::WHITE)?;
        Some(PieceMask { shape, painted: false })
    }

    /// Whether piece `c` of a mesh-warped image draws only an image and a path that cuts it, without
    /// effects, brushes, patterns or other art in their opacity masks.
    fn plain_piece(&self, c: &Node) -> bool {
        fn plain(n: &Node) -> bool {
            let mask = n.extras().mask.as_deref().filter(|m| !m.disabled);
            !n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).any(|e| e.visible)
                && mask.is_none_or(|m| matches!(m.art.kind, NodeKind::Path { .. }) && m.art.extras().mask.is_none() && plain(&m.art))
        }
        let mut search = self.brush_search();
        c.warp_piece_image().is_some()
            && plain(c)
            && c.children().is_none_or(|members| members.len() == 2 && members.iter().all(|n| plain(n)))
            && !search.node(c, true, 0)
            && !search.by_depth
    }

    /// Draws piece `c` of a mesh-warped image, with its box in `measured`. In a PDF knockout group
    /// (`knockout`) its shape is the area it is cut to and it is one element: a piece cut by an opacity
    /// mask is clipped instead ([`vectorcraft_effects::clipped_warp_piece`]), and one drawn with several
    /// painting operations is a group.
    fn warp_piece(&mut self, s: &mut Surface, c: &Node, measured: &Measured, page: Rect, knockout: bool) {
        if !knockout {
            return self.measured_node(s, c, page, false, Some(measured));
        }
        let clipped = vectorcraft_effects::clipped_warp_piece(c);
        let c = clipped.as_ref().unwrap_or(c);
        if is_one_image(self.doc, c) {
            return self.measured_node(s, c, page, false, Some(measured));
        }
        let all = constant_mask(s, page, 1.0);
        s.push_mask(all);
        self.measured_node(s, c, page, false, Some(measured));
        s.pop();
    }

    /// The soft mask each element of a knockout group is drawn through (`None` for one that needs
    /// none), or no masks, with a warning, when the group is written as a PDF knockout group. The `hidden`
    /// layers below and between the elements are in no mask ([`Self::draw_masked`]), and get the masks they
    /// need too ([`Self::mask_unshown`]).
    #[inline(never)]
    fn element_masks(
        &mut self,
        s: &mut Surface,
        (elements, hidden): (&[(&Node, Measured)], &[HiddenLayer]),
        areas: &[KnockoutArea],
        page: Rect,
    ) -> Option<ElementMasks> {
        let planned = {
            let under = self.piece_image.as_ref().and_then(super::images::PieceImage::piece_alpha);
            knockout_masks(self.brush_search(), elements, under.as_ref(), self.downsampled())
        };
        let MaskedElements { above, plan, mut objects } = match planned {
            Ok(masks) => masks,
            Err(warning) => {
                self.warn(warning);
                return None;
            }
        };
        let mut search = self.brush_search();
        let layers = elements.iter().map(|(c, m)| self.layers_with_own(c, m)).collect();
        let mut held = HeldShapes { plan, shapes: vec![None; elements.len()], layers, hides: false };
        for &j in above.iter().flatten() {
            objects = objects.saturating_add(held.hold(&mut search, j));
        }
        // A group inside art a mask draws is drawn again with each of its copies.
        let outer = if self.in_knockout_mask { self.mask_objects } else { 0 };
        if let Some(room) = self.unshown_mask_room.as_mut().filter(|_| !self.in_knockout_mask) {
            room.objects = 0;
        }
        self.mask_objects = outer.saturating_add(objects);
        if self.mask_objects > MAX_KNOCKOUT_MASK_OBJECTS {
            // The mask this group is drawn in no longer matches what it masks.
            self.mask_art_left_out |= self.in_knockout_mask;
            self.warn(KNOCKOUT_SHAPES);
            return None;
        }
        // Every mask is made before anything is drawn: when the objects the masks may hold run out,
        // one would leave out or change art its element covers, and the group is written as a PDF
        // knockout group instead.
        let outer = std::mem::take(&mut self.mask_art_left_out);
        let room = self.mask_room();
        let budget = vectorcraft_doc::live::generation_left();
        // In opacity mask art, what a mask leaves out matters where the element it is for shows.
        let mask_art = self.image_left_out.is_some();
        let mut masks = Vec::with_capacity(above.len());
        let mut tiled = vec![Tiled::default(); elements.len()];
        for (i, above) in above.into_iter().enumerate() {
            let shapes = held.shapes_of(&above, &held.layers[i]);
            let area = areas[i].area.filter(|_| mask_art);
            masks.push((!shapes.is_empty()).then(|| {
                let (mask, sizes) =
                    self.with_unseen(mask_art && areas[i].clear, |ex| ex.with_shown_in(s, area, |ex, s| ex.knockout_mask(s, &shapes, page)));
                above.into_iter().zip(sizes).for_each(|(j, size)| tiled[j] = tiled[j].max(size));
                mask
            }));
            if self.mask_art_left_out {
                break;
            }
        }
        // The elements are drawn from what the masks leave of the budget around the group. Without room
        // for their placed art there, they would show other art than the masks were made of.
        let left = vectorcraft_doc::live::generation_left();
        if left != budget
            && let Some(left) = left
        {
            let drawn = elements.iter().map(|(c, _)| *c).chain(hidden.iter().map(|h| h.node));
            let cost = drawn.fold(0, |sum: usize, c| sum.saturating_add(self.placed_art_cost(c, page)));
            self.mask_art_left_out |= cost > left;
        }
        // They need as much room for their own tiles too, and for those of the masks of the knockout
        // groups in them.
        let [art, inner] = self.tiles_needed(&tiled);
        let left_out = std::mem::replace(&mut self.mask_art_left_out, outer) || art > self.tile_work.left() || inner > self.mask_tile_work.left();
        if left_out {
            self.mask_art_left_out |= self.in_knockout_mask && self.mask_objects > MAX_KNOCKOUT_MASK_OBJECTS;
            self.give_back_masks(&room);
            self.warn(KNOCKOUT_SHAPES);
            return None;
        }
        let hidden = self.mask_unshown(s, &mut held, hidden, page).into_iter();
        if held.hides {
            self.warn(KNOCKOUT_HIDES);
        }
        Some(ElementMasks { masks, tiled, hidden })
    }

    /// The PDF layers that element `c` of a knockout group is written in below the group, its own included:
    /// the copy of an element that is a layer has no mark of its own.
    fn layers_with_own(&self, c: &Node, measured: &Measured) -> Vec<usize> {
        measured.layers.iter().copied().chain(self.pdf_layer_of(c)).collect()
    }

    /// The soft mask that each of the `hidden` layers of a knockout group is drawn through, so that a reader
    /// that shows it paints it as the elements above it leave it. The page does not show it, so its mask takes
    /// nothing from what the visible art and its masks may hold ([`UnshownMaskRoom`]), and one whose mask
    /// can't be made gets none, with a warning.
    #[inline(never)]
    fn mask_unshown(&mut self, s: &mut Surface, held: &mut HeldShapes, hidden: &[HiddenLayer], page: Rect) -> Vec<Option<krilla::mask::Mask>> {
        if hidden.is_empty() {
            return vec![];
        }
        // Inside such a mask, that room is in use already.
        let mut room = self.unshown_mask_room.take();
        if let Some(room) = &mut room {
            self.swap_mask_room(room);
        }
        let mut left_out = false;
        let mut masks = Vec::with_capacity(hidden.len());
        for under in hidden {
            let mut search = self.brush_search();
            let above = held.plan.elements_over(&mut search, under.at, under.measured.bounds);
            left_out |= above.is_err();
            let above = above.unwrap_or_default();
            if above.is_empty() {
                masks.push(None);
                continue;
            }
            let objects = above.iter().fold(self.mask_objects, |sum, &j| sum.saturating_add(held.objects_of(&mut search, j)));
            let mask = if objects <= MAX_KNOCKOUT_MASK_OBJECTS {
                self.mask_objects = objects;
                let layers = self.layers_with_own(under.node, &under.measured);
                self.unshown_mask(s, &held.shapes_of(&above, &layers), page)
            } else {
                None
            };
            left_out |= mask.is_none();
            masks.push(mask);
        }
        if let Some(mut room) = room {
            self.swap_mask_room(&mut room);
            self.unshown_mask_room = Some(room);
        }
        if left_out {
            self.warn(KNOCKOUT_UNSHOWN);
        }
        masks
    }

    /// The soft mask of elements with the knockout shapes `shapes`, for art below them that the page does
    /// not show. `None` when it would lack some of their art, or hold pattern tiles that the page has no room
    /// for, where it paints one color instead. No room is kept back for them: that could change the page.
    fn unshown_mask(&mut self, s: &mut Surface, shapes: &[KnockoutShape], page: Rect) -> Option<krilla::mask::Mask> {
        let room = self.mask_room();
        let outer = std::mem::take(&mut self.mask_art_left_out);
        let (mask, tiled) = self.knockout_mask(s, shapes, page);
        let [art, _] = self.tiles_needed(&tiled);
        let flat = !self.in_knockout_mask && art > self.tile_work.left();
        let left_out = std::mem::replace(&mut self.mask_art_left_out, outer) || flat;
        if left_out {
            self.give_back_masks(&room);
        }
        (!left_out).then_some(mask)
    }

    /// Exchange what the art in knockout masks may still hold with `room`.
    fn swap_mask_room(&mut self, room: &mut UnshownMaskRoom) {
        std::mem::swap(&mut self.mask_objects, &mut room.objects);
        std::mem::swap(self.mask_counter(), &mut room.symbol_nodes);
        std::mem::swap(self.mask_tiles(), &mut room.tiles);
        std::mem::swap(&mut self.nested_mask_tiles, &mut room.nested_tiles);
    }

    /// The room for art in knockout masks, for [`Self::give_back_masks`].
    fn mask_room(&mut self) -> MaskRoom {
        MaskRoom {
            symbol_nodes: *self.mask_counter(),
            tiles: self.mask_tiles().left(),
            nested: self.nested_mask_tiles,
            undrawn: self.shared_masks.iter().filter(|(_, mask)| mask.drawn.is_none()).map(|(id, _)| *id).collect(),
        }
    }

    /// Set the room for art in knockout masks back to `room`: the masks made since are not used.
    fn give_back_masks(&mut self, room: &MaskRoom) {
        *self.mask_counter() = room.symbol_nodes;
        self.mask_tiles().give_back(room.tiles);
        self.nested_mask_tiles = room.nested;
        // A shared opacity mask first drawn for these masks may lack part of its art.
        for (_, mask) in self.shared_masks.iter_mut().filter(|(id, _)| room.undrawn.contains(id)) {
            mask.drawn = None;
        }
    }

    /// What [`Self::mounted_document`] charges for the placed documents in `n` that draw on `page`, those
    /// in the art of its opacity masks included, when their baked art fits.
    fn placed_art_cost(&self, n: &Node, page: Rect) -> usize {
        // What [`Self::measured_node`] leaves out.
        if !self.written().writes(n) {
            return 0;
        }
        let placed = match &n.kind {
            NodeKind::PlacedDocument(p) if self.painted_box(n).is_some_and(|b| rects_overlap(b.inflate(1.0, 1.0), page)) => {
                let baked = self.doc.baked_placed_count(&p.key);
                self.doc.mounted_placement(p).map_or(0, |read| baked.unwrap_or_else(|| read.shown_art().count()).saturating_add(1))
            }
            _ => 0,
        };
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled).map_or(0, |m| self.placed_art_cost(&m.art, page));
        let members = n.children().into_iter().flatten().fold(0, |sum: usize, c| sum.saturating_add(self.placed_art_cost(c, page)));
        placed.saturating_add(mask).saturating_add(members)
    }

    /// [`Self::measured_children`] of a plain group or layer. When they are the pieces of a
    /// mesh-warped image, every piece, on the page or not, takes part in the one size its pixels
    /// are resampled for ([`Self::warp_image_size`]).
    fn group_children(&mut self, s: &mut Surface, children: &[std::sync::Arc<Node>], page: Rect, measured: &[Measured], isolated: bool) {
        let outer = self.warp_image_size(children).map(|w| self.warp_size.replace(w));
        self.measured_children(s, children, page, measured, isolated);
        if let Some(outer) = outer {
            self.warp_size = outer;
        }
    }

    /// Draw piece `i` of a mesh-warped image through one soft mask for higher pieces whose knockout
    /// outlines overlap it and can show through, when there are any. A mixing piece outside a PDF knockout
    /// group also contributes to the mask over opaque overlaps. The mask holds the shape that the piece
    /// knocks out ([`Self::piece_mask`]), and the export warns when it hides more than that.
    #[inline(never)]
    fn masked_warp_piece(&mut self, s: &mut Surface, elements: &[(&Node, Measured)], i: usize, plan: &WarpKnockout, page: Rect) {
        let WarpKnockout { mixes, masks, last_mask, overlaps, knockout } = plan;
        let knockout = *knockout;
        let (c, measured) = &elements[i];
        let Some(overlaps) = overlaps else { return self.warp_piece(s, c, measured, page, knockout) };
        let near = match measured.bounds {
            Some(b) if last_mask.is_some_and(|last| i < last) => overlaps.above(i, b),
            _ => Some(vec![]),
        };
        let Some(near) = near else {
            self.warn(KNOCKOUT_WARP_PIECES);
            return self.warp_piece(s, c, measured, page, knockout);
        };
        let mut shapes: Vec<(&Node, &[usize])> = vec![];
        let mut hides = false;
        for j in near {
            let Some(mask) = &masks[j] else { continue };
            let shows = overlaps.seams.shows_through(i, j);
            if shows || mixes[j] && !knockout {
                shapes.push((&mask.shape, layers_past(&measured.layers, &elements[j].1.layers)));
                hides |= shows && plan.hides_too_much(j, elements[j].0);
            }
        }
        if shapes.is_empty() {
            return self.warp_piece(s, c, measured, page, knockout);
        }
        if hides {
            self.warn(KNOCKOUT_HIDES);
        }
        let mask = self.shapes_mask(s, &shapes, page);
        s.push_mask(mask);
        self.warp_piece(s, c, measured, page, knockout);
        s.pop();
    }

    /// Draw the pieces of a mesh-warped image, each through its mask ([`Self::masked_warp_piece`]), and the
    /// `hidden` layers between them. The pieces next to each other in the same PDF layers are one run of
    /// content of these layers: an image can have thousands of pieces.
    fn warp_pieces(&mut self, s: &mut Surface, elements: &[(&Node, Measured)], hidden: &[HiddenLayer], plan: &WarpKnockout, page: Rect) {
        let mut from = 0;
        while let Some((_, Measured { layers, .. })) = elements.get(from) {
            self.hidden_layers(s, hidden_at(hidden, from), page, plan.knockout);
            let next = hidden.get(hidden.partition_point(|h| h.at <= from)).map_or(elements.len(), |h| h.at);
            let to = (from + 1..next).find(|&i| elements[i].1.layers != *layers).unwrap_or(next);
            let area = if layers.is_empty() { self.paper } else { self.pieces_area(&elements[from..to]) };
            self.in_layer_forms(s, layers, area, &mut |ex, s| {
                for i in from..to {
                    ex.masked_warp_piece(s, elements, i, plan, page);
                }
            });
            from = to;
        }
    }

    /// The box on the page that `pieces` of an image paint in, or the page when it is not known.
    fn pieces_area(&self, pieces: &[(&Node, Measured)]) -> Rect {
        let around = pieces.iter().fold(None, |around, (_, m)| craft_geom::union_opt(around, m.bounds));
        around.filter(Rect::is_finite).map(|b| rounded_out(b).intersect(self.paper)).filter(|b| has_area(*b)).unwrap_or(self.paper)
    }

    /// A luminosity mask that is 1 − the coverage of `shapes` (each with the PDF layers it is in that what
    /// the mask is for is not in): white, then black through an alpha mask of the shapes drawn one over
    /// another. With one of its layers off, a reader leaves a shape out of the mask.
    fn shapes_mask(&mut self, s: &mut Surface, shapes: &[(&Node, &[usize])], page: Rect) -> krilla::mask::Mask {
        let transform = s.group_transform();
        let split = s.splits_resources();
        let mut sb = s.stream_builder();
        let mut ms = Surface::separate_stream(sb.surface(), split);
        ms.push_transform(&transform);
        cover(&mut ms, page, 255, 1.0);
        let alpha = {
            let transform = ms.group_transform();
            let mut ab = ms.stream_builder();
            let mut als = Surface::separate_stream(ab.surface(), split);
            als.push_transform(&transform);
            let overprint = std::mem::take(&mut self.overprint);
            let tagging = std::mem::take(&mut self.tagging);
            for run in shapes.chunk_by(|(_, a), (_, b)| a == b) {
                let layers = run.first().map_or(&[][..], |(_, layers)| *layers);
                self.in_layer_forms(&mut als, layers, self.paper, &mut |ex, s| {
                    for (shape, _) in run {
                        ex.measured_node(s, shape, page, false, None);
                    }
                });
            }
            self.tagging = tagging;
            self.overprint = overprint;
            als.pop();
            als.finish();
            krilla::mask::Mask::new(ab.finish(), krilla::mask::MaskType::Alpha)
        };
        ms.push_mask(alpha);
        cover(&mut ms, page, 0, 1.0);
        ms.pop();
        ms.pop();
        ms.finish();
        krilla::mask::Mask::new(sb.finish(), krilla::mask::MaskType::Luminosity)
    }

    /// A luminosity mask of the elements `shapes`, bottom first, for an element below them
    /// ([`Self::knockout_mask_art`]). The symbol instances in the copies count toward
    /// [`Exporter::mask_symbol_nodes`], not toward the objects the visible art may draw. A
    /// knockout mask drawn inside another one counts toward the same objects as the outer one. Also
    /// what the pattern tiles of each shape hold.
    fn knockout_mask(&mut self, s: &mut Surface, shapes: &[KnockoutShape], page: Rect) -> (krilla::mask::Mask, Vec<Tiled>) {
        if self.in_knockout_mask {
            let (room, nested) = (self.tile_work.left(), self.nested_mask_tiles);
            let mask = self.knockout_mask_art(s, shapes, page);
            // All of it, the masks deeper inside included.
            self.nested_mask_tiles = nested.saturating_add(room.saturating_sub(self.tile_work.left()));
            return mask;
        }
        self.in_knockout_mask = true;
        let visible = std::mem::replace(&mut self.symbol_nodes, self.mask_symbol_nodes);
        let limit = std::mem::replace(&mut self.symbol_limit, vectorcraft_doc::MAX_SYMBOL_NODES);
        std::mem::swap(&mut self.tile_work, &mut self.mask_tile_work);
        let mask = self.knockout_mask_art(s, shapes, page);
        std::mem::swap(&mut self.tile_work, &mut self.mask_tile_work);
        self.mask_symbol_nodes = std::mem::replace(&mut self.symbol_nodes, visible);
        self.symbol_limit = limit;
        self.in_knockout_mask = false;
        mask
    }

    /// The symbol objects the copies drawn in knockout masks held, together: [`Self::symbol_nodes`]
    /// while a knockout mask is being drawn, [`Exporter::mask_symbol_nodes`] otherwise.
    fn mask_counter(&mut self) -> &mut u64 {
        if self.in_knockout_mask { &mut self.symbol_nodes } else { &mut self.mask_symbol_nodes }
    }

    /// What the pattern tiles in knockout masks may still hold, as [`Self::mask_counter`].
    fn mask_tiles(&mut self) -> &mut vectorcraft_effects::TileWork {
        if self.in_knockout_mask { &mut self.tile_work } else { &mut self.mask_tile_work }
    }

    /// What drawing elements whose tiles hold `tiled` takes of [`Self::tile_work`] and of
    /// [`Exporter::mask_tile_work`]: inside a knockout mask, the masks take from the same room.
    fn tiles_needed(&self, tiled: &[Tiled]) -> [usize; 2] {
        let art = tiled.iter().fold(0, |sum: usize, t| sum.saturating_add(t.art));
        let masks = tiled.iter().fold(0, |sum: usize, t| sum.saturating_add(t.masks));
        if self.in_knockout_mask { [art.saturating_add(masks), 0] } else { [art, masks] }
    }

    /// What the pattern tiles drawn in a knockout mask hold since `room` was left there and
    /// [`Self::nested_mask_tiles`] was `nested`.
    fn tiled_since(&self, room: usize, nested: usize) -> Tiled {
        let masks = self.nested_mask_tiles.saturating_sub(nested);
        Tiled { art: room.saturating_sub(self.tile_work.left()).saturating_sub(masks), masks }
    }

    /// [`Self::knockout_mask`], drawn within the symbol objects counted at the time.
    ///
    /// The elements above leave P of the masked element, the product of 1 − each knockout shape:
    /// white, then black through an alpha mask of each shape (the element at full object opacity
    /// without its own mask, unless those define its shape, and the whole triangle of a piece of a
    /// mesh-warped image: [`shape_art`]). They are then drawn over it, and
    /// where they are A opaque together, 1 − A of it shows through them. So the mask is
    /// P ÷ (1 − A), a Color Dodge of P with A ([`Self::cover_of_elements`]), and P itself where
    /// every [`KnockoutShape::level`] is 0. The levels stay below 255 because readers differ on
    /// the Color Dodge of black with white: P is 0 where A is 1.
    fn knockout_mask_art(&mut self, s: &mut Surface, shapes: &[KnockoutShape], page: Rect) -> (krilla::mask::Mask, Vec<Tiled>) {
        let transform = s.group_transform();
        let split = s.splits_resources();
        let mut sb = s.stream_builder();
        let mut ms = Surface::separate_stream(sb.surface(), split);
        ms.push_transform(&transform);
        // The white is in a group with the Color Dodge, which PDF import keeps together: it reads
        // a cover at the bottom of a mask as the color outside the mask's art.
        let dodge = shapes.iter().any(|e| e.level > 0);
        if dodge {
            ms.push_isolated();
        }
        cover(&mut ms, page, 255, 1.0);
        let mut alphas = Vec::with_capacity(if dodge { shapes.len() } else { 0 });
        let mut tiled = Vec::with_capacity(shapes.len());
        for &element in shapes {
            let (room, nested) = (self.tile_work.left(), self.nested_mask_tiles);
            let KnockoutShape { node: c, measured, .. } = element;
            let shape = shape_art(c);
            // The outline of a piece of a mesh-warped image has a box of its own.
            let measured = c.knockout_outline().is_none().then_some(measured);
            let alpha = {
                let transform = ms.group_transform();
                let mut ab = ms.stream_builder();
                let mut als = Surface::separate_stream(ab.surface(), split);
                als.push_transform(&transform);
                let overprint = std::mem::take(&mut self.overprint);
                let tagging = std::mem::take(&mut self.tagging);
                if let Some(shape) = &shape {
                    self.in_layer_forms(&mut als, element.layers, self.paper, &mut |ex, s| ex.measured_node(s, shape, page, false, measured));
                }
                self.tagging = tagging;
                self.overprint = overprint;
                als.pop();
                als.finish();
                ab.finish()
            };
            if dodge {
                alphas.push((element, alpha.clone()));
            }
            tiled.push(self.tiled_since(room, nested));
            ms.push_mask(krilla::mask::Mask::new(alpha, krilla::mask::MaskType::Alpha));
            cover(&mut ms, page, 0, 1.0);
            ms.pop();
        }
        if dodge {
            ms.push_blend_mode(krilla::blend::BlendMode::ColorDodge);
            ms.push_isolated();
            // An element's own opacity mask is written with it on the page too.
            let masks = self.cover_of_elements(&mut ms, alphas, page);
            for (tiled, mask) in tiled.iter_mut().zip(masks) {
                *tiled = Tiled { art: tiled.art.saturating_add(mask.art), masks: tiled.masks.saturating_add(mask.masks) };
            }
            ms.pop();
            ms.pop();
            ms.pop();
        }
        ms.pop();
        ms.finish();
        (krilla::mask::Mask::new(sb.finish(), krilla::mask::MaskType::Luminosity), tiled)
    }

    /// How opaque elements of a knockout group are together, as a gray level: black, then each
    /// element, bottom first, in the gray of its opacity and opacity mask through its knockout
    /// shape (`elements`, each with the alpha of its shape). Gives what the pattern tiles of each
    /// opacity mask hold, where the page writes them again.
    #[inline(never)]
    fn cover_of_elements(&mut self, s: &mut Surface, elements: Vec<(KnockoutShape, krilla::stream::Stream)>, page: Rect) -> Vec<Tiled> {
        cover(s, page, 0, 1.0);
        let mut tiled = Vec::with_capacity(elements.len());
        for (element, alpha) in elements {
            let (room, nested) = (self.tile_work.left(), self.nested_mask_tiles);
            s.push_mask(krilla::mask::Mask::new(alpha, krilla::mask::MaskType::Alpha));
            match element.mask {
                None => cover(s, page, element.level, 1.0),
                // It draws nothing, and its mask isn't written either ([`Self::ends_symbol`]).
                Some(_) if self.in_own_symbol(element.node) => cover(s, page, 0, 1.0),
                Some(m) => {
                    cover(s, page, 0, 1.0);
                    let area = element.measured.bounds.filter(|_| !self.brushed(element.node));
                    if self.push_soft_mask(s, m, page, area) {
                        cover(s, page, element.level, 1.0);
                        s.pop();
                    }
                }
            }
            s.pop();
            // The page draws a mask that is shared from what is written here, so it needs no room there.
            let kept = element.mask.is_some_and(|m| self.shared_masks.contains_key(&m.id()));
            tiled.push(if kept { Tiled::default() } else { self.tiled_since(room, nested) });
        }
        tiled
    }

    /// The box of `n`, and of the members of a plain group or layer. A box grows by the room brush
    /// art can paint past the brushed strokes of `n` and of the objects in it
    /// ([`vectorcraft_brush::reach_within`]), and by how far the type in it can paint past it
    /// ([`vectorcraft_effects::type_reach_within`]), as the renderer culls it. Brush art along glyphs
    /// starts where they end, so the box grows by both together, and by what live effects in brush art
    /// add ([`vectorcraft_effects::BrushArtBaker::reach`]). The box of a piece of a mesh-warped
    /// image also holds the outline it can knock out ([`vectorcraft_effects::knockout_outline_box`]).
    fn measure(&self, n: &Node) -> Measured {
        let effects = || self.brush_effects.reach(&self.symbols, &self.brushes, n);
        if !matches!(n.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. }) {
            #[cfg(test)]
            MEASURES.with(|m| m.set(m.get() + 1));
            let reach = vectorcraft_brush::reach_within(&self.symbols, n) + vectorcraft_effects::type_reach_within(&self.symbols, n) + effects();
            let painted = grown(n.visual_bounds_with(&self.symbols), reach);
            let bounds = craft_geom::union_opt(painted, vectorcraft_effects::knockout_outline_box(n));
            return Measured { bounds, members: vec![], layers: vec![] };
        }
        let members: Vec<_> = n.editing_children().iter().map(|c| self.measure(c)).collect();
        // The members' boxes have the room for their own brush art.
        let own = vectorcraft_brush::reach(&self.symbols, n);
        let reach = if own > 0.0 { own + effects() } else { own };
        let bounds = grown(n.visual_of_members(members.iter().map(|m| m.bounds)), reach);
        Measured { bounds, members, layers: vec![] }
    }

    /// The box `n` paints in, as the walk measures it.
    pub(super) fn painted_box(&self, n: &Node) -> Option<Rect> {
        self.measure(n).bounds
    }

    /// Whether brush art can paint outside the measured box of `n`.
    pub(super) fn brushed(&self, n: &Node) -> bool {
        fn references(
            ex: &Exporter<'_>,
            n: &Node,
            symbols: &vectorcraft_doc::SymbolBoxes<'_>,
            placement: Option<&vectorcraft_doc::PlacedDocument>,
        ) -> bool {
            match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => symbols.instance_brush_width(n, symbol).is_some(),
                NodeKind::PlacedDocument(p) => {
                    let nested = placement.map(|outer| p.within(outer, Some(ex.doc)));
                    let p = nested.as_ref().unwrap_or(p);
                    ex.doc.mounted_placement(p).is_some_and(|read| {
                        // Art that the document shows in place of the file's names the document's symbols.
                        if let Some(made) = ex.doc.baked_placed_art(&p.key).or_else(|| read.replaced_art()) {
                            return vectorcraft_brush::reach_within(&ex.symbols, made) > 0.0 || references(ex, made, &ex.symbols, None);
                        }
                        let symbols = read.doc.symbol_boxes().quick();
                        vectorcraft_brush::reach_within(&symbols, &read.art) > 0.0 || references(ex, &read.art, &symbols, Some(p))
                    })
                }
                NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => {
                    n.clipping_path().is_some_and(|clip| references(ex, clip, symbols, placement))
                }
                NodeKind::Compound { .. } => false,
                _ => n.children().into_iter().flatten().any(|c| references(ex, c, symbols, placement)),
            }
        }

        vectorcraft_brush::reach_within(&self.symbols, n) > 0.0 || references(self, n, &self.symbols, None)
    }

    pub(super) fn node(&mut self, s: &mut Surface, n: &Node, page: Rect, force: bool) {
        self.measured_node(s, n, page, force, None);
    }

    /// Gives each link in `art` the current reading position in a tagged file.
    pub(super) fn position_art_links(&mut self, art: &[Arc<Node>]) {
        if !matches!(self.tagging, Tagging::On) {
            return;
        }
        for n in art {
            if !n.visible || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
                continue;
            }
            let outside = self.open_link(n);
            if let Some(children) = n.children() {
                self.position_art_links(children);
            }
            self.linked.enter(outside);
        }
    }

    /// Paint the frame outside the glyph clip, then character fills, clipped artwork and strokes.
    fn clip_children(&mut self, s: &mut Surface, children: &[std::sync::Arc<Node>], page: Rect) {
        let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
        // The clipped members, bottom to top, wherever the clipping path sits among them.
        let rest: Vec<std::sync::Arc<Node>> = rest.cloned().collect();
        // A clipping path paints below the art it clips: its link is read before the art, whatever its
        // paint and even with none.
        let outside = self.open_link(clip);
        if let Some(children) = clip.children() {
            self.position_art_links(children);
        }
        // Its painted parts use its link state. The clipped art uses the enclosing state.
        let own = self.linked.enter(outside);
        let Some(ClipPaints { open, fill, painted, stroke, mut shared, mut stroke_tagging }) = self.open_clip(s, (clip, own), &rest, page) else {
            return;
        };
        if let Some(area) = open {
            // Opacity mask art shows only in the clip, so only what the page shows there matters. An
            // object whose brush art can reach into the clip from outside it isn't left out.
            let mask_art = self.image_left_out.is_some();
            if !mask_art || rects_overlap(area, page) {
                let narrow = mask_art && !rest.iter().any(|n| self.brushed(n));
                let paper = self.paper;
                let within = paper.intersect(rounded_out(area));
                if has_area(within) {
                    self.paper = within;
                }
                let page = if narrow { page.intersect(area) } else { page };
                if let Some(fill) = &fill {
                    let mut fill = ClipFill { node: fill, own, clip, stroked: stroke.is_some(), shared: &mut shared, stroke_tagging: None };
                    self.knockout_children(s, &rest, page, false, Some(GroupFill::Lowest(&mut fill)));
                    stroke_tagging = fill.stroke_tagging;
                } else if let Some(fill) = painted.as_deref().filter(|_| self.knockout) {
                    self.knockout_children(s, &rest, page, false, Some(GroupFill::Painted(fill)));
                } else {
                    self.children(s, &rest, page);
                }
                self.paper = paper;
            }
            self.art_clips.pop();
            s.pop();
        }
        if let Some(stroke) = stroke {
            match stroke_tagging {
                Some(StrokeTags::Reuse(tagging)) => {
                    let tagging = std::mem::replace(&mut self.tagging, tagging);
                    self.clip_part(s, (&stroke, own), page, &mut shared);
                    self.tagging = tagging;
                }
                Some(StrokeTags::SkipNested(filled)) => {
                    let Tagging::Inside(shown) = &mut self.tagging else { return };
                    let before = shown.skip_nested.len();
                    let stroke_start = shown.nested.len();
                    shown.skip_nested.extend(shown.nested[filled.clone()].iter().map(|(id, _)| *id));
                    self.clip_part(s, (&stroke, own), page, &mut shared);
                    if let Tagging::Inside(shown) = &mut self.tagging {
                        shown.skip_nested.truncate(before);
                        let (earlier, stroked) = shown.nested.split_at_mut(stroke_start);
                        order_inline_frames(clip, &mut earlier[filled], stroked);
                    }
                }
                None => self.clip_part(s, (&stroke, own), page, &mut shared),
            }
        }
    }

    /// Draw `part` of what a clipping path paints, whose parts share the masks in `shared`. `own` is
    /// what is around what the clipping path paints ([`crate::tags::PageLinks::open`]).
    fn clip_part(&mut self, s: &mut Surface, (part, own): (&Node, Around), page: Rect, shared: &mut SharedMasks) {
        std::mem::swap(&mut self.shared_masks, shared);
        let outside = self.linked.enter(own);
        self.node(s, part, page, false);
        self.linked.enter(outside);
        std::mem::swap(&mut self.shared_masks, shared);
    }

    /// Draw `fill`, whose box is `measured` when the caller has it, and set how the type in the strokes
    /// of its clipping path is tagged after it.
    fn clip_fill(&mut self, s: &mut Surface, fill: &mut ClipFill, page: Rect, measured: Option<&Measured>) {
        let clips_as_type = fill.clip.clips_as_type();
        let nested = |tagging: &Tagging| if let Tagging::Inside(shown) = tagging { shown.nested.len() } else { 0 };
        let before = (self.tags.len(), nested(&self.tagging));
        std::mem::swap(&mut self.shared_masks, fill.shared);
        let outside = self.linked.enter(fill.own);
        let grouped = clips_as_type && matches!(fill.clip.kind, NodeKind::Group { .. });
        let reserved = (grouped && fill.stroked && matches!(self.tagging, Tagging::On)).then(|| self.reserve_tags(fill.clip));
        if let Some(tags) = &reserved {
            self.tagging = Tagging::Reserved(tags.clone());
        }
        self.measured_node(s, fill.node, page, false, measured);
        self.linked.enter(outside);
        std::mem::swap(&mut self.shared_masks, fill.shared);
        let after = nested(&self.tagging);
        if let Some(tags) = reserved {
            self.tagging = Tagging::On;
            fill.stroke_tagging = Some(StrokeTags::Reuse(Tagging::AgainFrom(tags)));
        } else if clips_as_type && after > before.1 {
            fill.stroke_tagging = Some(StrokeTags::SkipNested(before.1..after));
        } else if clips_as_type && self.tags.len() > before.0 {
            fill.stroke_tagging = u32::try_from(before.0).ok().map(Tagging::Again).map(StrokeTags::Reuse);
        }
    }

    /// Paint what clipping object `clip` paints, in `own` ([`Self::clip_part`]), behind the artwork
    /// and clip what is drawn next to it. Returns what is left to paint. In a knockout group whose
    /// elements knock out more of the fill than they cover ([`Self::knocks_out_fill`]), that includes
    /// the fill. An open clip is added to [`Exporter::art_clips`]. The clip is not open when the artwork
    /// `rest` was drawn here, over the fill, in the parts of a long clipping path
    /// ([`Self::clipped_in_parts`]). Where a mask can hold those parts ([`Self::masks_parts`]), a clipping
    /// path with a fill is opened through one instead. `None`, with nothing clipped, when the object has
    /// no outline or one that can't be written.
    #[inline(never)]
    fn open_clip(&mut self, s: &mut Surface, (clip, own): (&Node, Around), rest: &[Arc<Node>], page: Rect) -> Option<ClipPaints> {
        let paint = clip.clip_paint();
        let (background, fill, stroke) = (paint.background.map(Arc::new), paint.fill.map(Arc::new), paint.stroke.map(Arc::new));
        let parts = [&background, &fill, &stroke].into_iter().flatten();
        let round = |users: Vec<&Arc<Node>>| {
            let mut boxes = users.into_iter().map(|n| self.painted_box(n).filter(|_| !self.brushed(n)));
            let first = boxes.next()??;
            boxes.try_fold(first, |area, bounds| Some(area.union(bounds?)))
        };
        let shared = OpacityMask::shared_by(parts).into_iter();
        let mut shared: SharedMasks = shared.map(|(id, users)| (id, SharedMask { area: round(users), drawn: None })).collect();
        if let Some(background) = &background {
            self.clip_part(s, (background, own), page, &mut shared);
        }
        let outline = Arc::new(vectorcraft_effects::clip_outline(clip)?);
        let art_clip = ArtClip::new(outline.clone(), crate::surface::affine(s.page_transform()));
        let Some(p) = to_path(s, &outline.0) else {
            if self.clip_past_limits(s, art_clip, rest, page) {
                // What the path itself paints notes what of it can't be written.
                for part in [&fill, &stroke].into_iter().flatten() {
                    self.clip_part(s, (part, own), page, &mut shared);
                }
            }
            return None;
        };
        let mut stroke_tagging = None;
        if fill.is_none() || !self.masks_parts(s) {
            self.art_clips.push(art_clip.clone());
            let drawn = self.clipped_in_parts(s, &outline, rest, page, |ex, s| {
                let Some(fill) = &fill else { return };
                // The writer draws a long fill in parts of its own. Only one that can paint outside the
                // clipping path needs the whole path around it.
                let clipped = !fills_its_outline(fill);
                if clipped {
                    ex.push_clip(s, (&outline.0, &p), rule(outline.1), page);
                }
                let mut fill = ClipFill { node: fill, own, clip, stroked: stroke.is_some(), shared: &mut shared, stroke_tagging: None };
                ex.clip_fill(s, &mut fill, page, None);
                stroke_tagging = fill.stroke_tagging;
                if clipped {
                    s.pop();
                }
            });
            self.art_clips.pop();
            if drawn {
                return Some(ClipPaints { open: None, fill: None, painted: None, stroke, shared, stroke_tagging });
            }
        }
        self.push_clip(s, (&outline.0, &p), rule(outline.1), page);
        let open = Some(outline.0.bounding_box());
        if fill.is_some() && self.knockout && self.knocks_out_fill(rest) {
            self.art_clips.push(art_clip);
            return Some(ClipPaints { open, fill, painted: None, stroke, shared, stroke_tagging: None });
        }
        if let Some(fill) = &fill {
            let mut fill = ClipFill { node: fill, own, clip, stroked: stroke.is_some(), shared: &mut shared, stroke_tagging: None };
            self.clip_fill(s, &mut fill, page, None);
            stroke_tagging = fill.stroke_tagging;
        }
        self.art_clips.push(art_clip);
        Some(ClipPaints { open, fill: None, painted: fill, stroke, shared, stroke_tagging })
    }

    /// Whether `clip` clips opacity mask art and is past the coordinates `s` can hold. It is noted
    /// ([`Self::past_limits`]) when some of the artwork `rest` in it would show on `page`.
    #[inline(never)]
    fn clip_past_limits(&mut self, s: &Surface, clip: ArtClip, rest: &[Arc<Node>], page: Rect) -> bool {
        let area = clip.outline().control_box();
        if self.image_left_out.is_none() || writable(s, Affine::IDENTITY, area) {
            return false;
        }
        self.art_clips.push(clip);
        let clipped = area.intersect(page);
        let reaches = |n: &Node| {
            let bounds = if self.brushed(n) { Some(clipped) } else { self.painted_box(n).map(|b| b.intersect(clipped)) };
            bounds.is_some_and(|b| !self.clipped_parts(s, b).is_empty())
        };
        let shows = if self.knockout {
            Node::knockout_elements(rest).into_iter().any(|c| self.draws_something(c) && reaches(c))
        } else {
            rest.iter().any(|c| self.draws_something(c) && reaches(c))
        };
        if shows {
            self.past_limits(s, area, Some(page));
        }
        self.art_clips.pop();
        true
    }

    /// Whether some of `n` is drawn: it isn't hidden, clear, unpainted, a guide or a layer that isn't
    /// written (with [`Exporter::non_printing`], layers that don't print are). A clear object that
    /// knocks out what is below it doesn't count, as what is below it does. Live art, type, images and
    /// symbols count unless hidden or clear.
    fn draws_something(&self, n: &Node) -> bool {
        if !n.visible || n.opacity <= 0.0 {
            return false;
        }
        let paints = || n.appearance.items.iter().any(|i| self.item_shows(i));
        match &n.kind {
            NodeKind::RulerGuide { .. } | NodeKind::Path { guide: true, .. } => false,
            NodeKind::Path { .. } | NodeKind::Compound { .. } => paints(),
            NodeKind::Layer { template, printable, .. } if *template || !(*printable || self.non_printing) => false,
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => paints() || children.iter().any(|c| self.draws_something(c)),
            _ => true,
        }
    }

    /// Whether `n` shows nothing where it has nothing below it to knock out: it is clear, or it has an
    /// opacity mask and nothing in it is drawn ([`Self::draws_something`]). Without a mask, what can't
    /// be written of such art isn't noted anyway. Hidden art counts as shown, and so do PDF layers,
    /// which a reader can turn on.
    #[inline(never)]
    fn shows_nothing(&self, n: &Node) -> bool {
        n.opacity <= 0.0
            || (n.extras().mask.as_deref().is_some_and(|m| !m.disabled)
                && n.visible
                && !(self.layers && matches!(n.kind, NodeKind::Layer { .. }))
                && !self.draws_something(n))
    }

    /// Is `n` written as a PDF layer, or is it a clip group with a member that is? A layer is written
    /// also where the page shows none of it, so that it has its content. A clip group's clipping path
    /// clips the layers in it where they are used.
    fn carries_layers(&self, n: &Node) -> bool {
        let written = |n: &Node| self.layer_index.contains_key(&address(n));
        self.layers && (written(n) || matches!(&n.kind, NodeKind::Group { children, clip: true } if children.iter().any(|c| written(c))))
    }

    /// Reserve a tag for each type object in `clip`, in their reading order, before a pass marks any
    /// of them, and count each to the link it is in. A tag that no pass uses gets no element.
    fn reserve_tags(&mut self, clip: &Node) -> Arc<HashMap<NodeId, u32>> {
        fn reserve(ex: &mut Exporter, n: &Node, places: &mut HashMap<NodeId, u32>) {
            if matches!(n.kind, NodeKind::Text(_))
                && !places.contains_key(&n.id)
                && let Ok(index) = u32::try_from(ex.tags.len())
            {
                places.insert(n.id, index);
                ex.linked.add_text(index);
                ex.tags.push(Tag { node: n.id, actual: None });
            }
            for c in n.children().into_iter().flatten() {
                let outside = ex.open_link(c);
                reserve(ex, c, places);
                ex.linked.enter(outside);
            }
        }

        let mut places = HashMap::new();
        reserve(self, clip, &mut places);
        Arc::new(places)
    }

    /// [`Self::node`] with the box of `n` in `measured`, when its parent measured it.
    fn measured_node(&mut self, s: &mut Surface, n: &Node, page: Rect, force: bool, measured: Option<&Measured>) {
        if self.layers
            && self.in_layer != address(n)
            && let NodeKind::Layer { printable, .. } = n.kind
            && (printable || self.non_printing)
            && let Some(&i) = self.layer_index.get(&address(n))
        {
            self.pdf_layer(s, n, i, page, measured);
            return;
        }
        if !force && !n.visible {
            return;
        }
        if let NodeKind::Layer { template, printable, .. } = n.kind
            && (template || !(printable || self.non_printing))
        {
            return;
        }
        // A container written whatever its box is has no use for one.
        let own = (measured.is_none() && !(force && n.is_container())).then(|| self.measure(n));
        let measured = measured.or(own.as_ref());
        match measured.map(|m| m.bounds) {
            Some(Some(b)) if !force && !rects_overlap(b.inflate(1.0, 1.0), page) && !self.carries_layers(n) => return,
            Some(None) if !n.is_container() => return,
            Some(Some(b)) if self.in_gap(s, b, page) && !self.brushed(n) => {
                self.with_unseen(true, |ex| ex.measured_node(s, n, page, force, measured));
                return;
            }
            _ => {}
        }
        // Art that shows nothing changes nothing, whether or not all of it is written. In a knockout
        // group it can still knock out what is below it.
        if !self.knockout && !self.unseen_art && self.shows_nothing(n) {
            self.with_unseen(true, |ex| ex.measured_node(s, n, page, force, measured));
            return;
        }
        if self.ends_symbol(n) {
            return;
        }
        self.warn_raster(&n.appearance.effects, || format!("{} objects", n.kind_label().to_lowercase()));
        // Whether this container's children knock each other out (a knockout group is written as a
        // group). The steps of a blend object do as the children of a group ([`Self::live_art`]).
        let knockout = n.knocks_out(self.knockout) || (matches!(n.kind, NodeKind::Blend { .. }) && n.knockout.resolve(self.knockout));
        let enclosing = std::mem::replace(&mut self.knockout, knockout);
        let unpainted = self.doc.hides_open_fills() && vectorcraft_doc::open_fills::holds_only_outlines(n);
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled && !unpainted);
        let masked = match (&n.kind, mask) {
            (NodeKind::Image(im), Some(m)) if self.shares_mask_grid(n, im, m) => Some(self.image_with_mask(n, im, m)),
            _ => None,
        };
        // A mask written into its image opens no group.
        let mask = mask.filter(|_| masked.as_ref().is_none_or(|i| i.image.is_none()));
        // A reader can leave out a transparency group in which nothing is painted.
        let (mut pushes, isolation) = if unpainted {
            (0, Isolation::None)
        } else {
            let whole = self.object_group(n, mask.is_some(), knockout);
            let whole = self.open_to_overprints(s, n, page, whole, knockout);
            transparency(s, &self.symbols, n, page, whole, knockout)
        };
        let outer_inkless = (self.inkless_covers, self.inkless_blends);
        let isolated = !matches!(isolation, Isolation::None);
        self.inkless_covers |= isolated;
        // A group that starts from the art below blends the inks there with themselves, where something in it
        // paints.
        self.inkless_blends |= !isolated && pushes > 1 && n.blend != BlendMode::Normal;
        if let Some(m) = mask {
            let area = measured.map_or_else(|| self.painted_box(n), |m| m.bounds).filter(|_| !self.brushed(n));
            if !self.push_soft_mask(s, m, page, area) {
                self.knockout = enclosing;
                (self.inkless_covers, self.inkless_blends) = outer_inkless;
                for _ in 0..pushes {
                    s.pop();
                }
                return;
            }
            pushes += 1;
        }
        let outer_blends = self.overprint_blends;
        // In brush art or tiles that a paint around them marks to overprint, an object with a blend mode
        // blends in all its inks.
        self.overprint_blends |= self.tiles_overprint && n.blend != BlendMode::Normal && s.compositing().blends;
        let outside = self.open_link(n);
        match &n.kind {
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                self.group_children(s, children, page, measured.map_or(&[], |m| m.members.as_slice()), matches!(isolation, Isolation::Children));
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                self.clip_children(s, children, page);
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                self.symbol_instance(s, n, (symbol, *xf), page);
            }
            NodeKind::Compound { children, .. } => {
                self.position_art_links(children);
                self.path_art(s, n, page);
            }
            NodeKind::Path { .. } => self.path_art(s, n, page),
            NodeKind::Text(t) => self.text(s, n, t, page),
            NodeKind::Image(im) if !n.is_distorted_image() => self.image_art(s, n, im, masked),
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Image(_) => self.live_art(s, n, page, masked),
            // Ruler guides draw on screen only.
            NodeKind::RulerGuide { .. } => {}
        }
        self.linked.enter(outside);
        self.knockout = enclosing;
        (self.inkless_covers, self.inkless_blends) = outer_inkless;
        self.overprint_blends = outer_blends;
        for _ in 0..pushes {
            s.pop();
        }
    }

    /// Whether art of a pattern tile in the box `b` shows only between the parts of the tile that the
    /// fill shows, or beside the object that the art masks ([`Exporter::art_parts`]).
    #[inline(never)]
    fn in_gap(&self, s: &Surface, b: Rect, page: Rect) -> bool {
        !self.unseen_art && !self.art_parts.is_empty() && self.shown_parts(s, b.intersect(page)).is_empty()
    }

    /// What shows of the box `b`, in the drawing space of `s`: all of it, or where it is in the
    /// [`Exporter::art_parts`]. Parts without an area are left out, and so are those whose opposite
    /// edges are the same on the page in the `f32` coordinates of a file.
    #[inline(never)]
    pub(super) fn shown_parts(&self, s: &Surface, b: Rect) -> Vec<Rect> {
        /// The rounding of a box placed next to the origin, where an `f32` holds far smaller sizes.
        const ROUNDING: f64 = 1e-9;
        let to_page = crate::surface::affine(s.page_transform());
        let held = |from: f64, to: f64| from as f32 != to as f32 && to - from > ROUNDING;
        let shows = |part: &Rect| {
            let placed = to_page.transform_rect_bbox(*part);
            has_area(*part) && held(placed.x0, placed.x1) && held(placed.y0, placed.y1)
        };
        if self.art_parts.is_empty() || to_page.determinant().abs() <= 0.0 {
            return Vec::from_iter(shows(&b).then_some(b));
        }
        let to_art = to_page.inverse();
        let off = placed_off(to_page);
        self.art_parts.iter().map(|part| to_art.transform_rect_bbox(part.inflate(off, off)).intersect(b)).filter(shows).collect()
    }

    /// [`Self::shown_parts`] of the box `b` that the clipping paths around it ([`Exporter::art_clips`])
    /// leave some of. Each path is checked by itself: a part that only several of them together hide
    /// stays.
    #[inline(never)]
    pub(super) fn clipped_parts(&self, s: &Surface, b: Rect) -> Vec<Rect> {
        let mut parts = self.shown_parts(s, b);
        let to_page = crate::surface::affine(s.page_transform());
        for clip in &self.art_clips {
            if parts.is_empty() {
                break;
            }
            clip.retain_filled(&mut parts, to_page);
        }
        parts
    }

    /// Note that art painting in the box `b`, in the drawing space of `s`, is left out. In opacity mask
    /// art that shows some of it, the mask then can't be drawn whole. Returns whether it was noted.
    #[inline(never)]
    pub(super) fn left_out_of_mask(&mut self, s: &Surface, b: Rect) -> bool {
        let missing = self.image_left_out.is_some() && (!b.is_finite() || !self.clipped_parts(s, b).is_empty());
        if missing {
            self.image_left_out = Some(true);
        }
        missing
    }

    /// Draw layer `n` as PDF layer `i`: hidden layers and sublayers are written too (their group
    /// is off).
    #[inline(never)]
    fn pdf_layer(&mut self, s: &mut Surface, n: &Node, i: usize, page: Rect, measured: Option<&Measured>) {
        let enclosing = std::mem::replace(&mut self.in_layer, address(n));
        let own = measured.is_none().then(|| self.measure(n));
        let measured = measured.or(own.as_ref());
        let area = self.layer_area(s, n, measured);
        crate::forms::layer_form(s, i, area, |s| self.measured_node(s, n, page, true, measured));
        self.in_layer = enclosing;
    }

    /// The area the layer paints within the page and open clips. Uses the full available area
    /// when the layer paints nothing there or its bounds are uncertain.
    fn layer_area(&self, s: &Surface, n: &Node, measured: Option<&Measured>) -> Rect {
        let to_page = crate::surface::affine(s.page_transform());
        let mut art = LayerArt { certain: true, clips: vec![], to_page, segments_left: MAX_CLIP_SEGMENTS };
        let drawn = measured.and_then(|m| self.drawn_box(n, m, self.paper, &mut art));
        drawn.filter(|_| art.certain).unwrap_or(self.paper)
    }

    /// Whether one of the clipping paths around the box `b` hides all of it: those around the layer
    /// ([`Exporter::art_clips`]) and those in it. The numbers of the file can move the art in `b` by
    /// `moved`. `false` when that takes too long to tell.
    fn clipped_away(&self, b: Rect, moved: f64, art: &mut LayerArt) -> bool {
        self.art_clips.iter().chain(&art.clips).any(|clip| {
            let Some(left) = art.segments_left.checked_sub(clip.outline().elements().len()) else { return false };
            art.segments_left = left;
            !clip.may_show(b, moved, art.to_page)
        })
    }

    /// The box of what `n` paints within `within` and the clipping paths of `art`. Hidden PDF layers
    /// count too. Clears [`LayerArt::certain`] if the bounds may miss painted art.
    fn drawn_box(&self, n: &Node, measured: &Measured, within: Rect, art: &mut LayerArt) -> Option<Rect> {
        if n.opacity <= 0.0 {
            return None;
        }
        let written = self.written();
        let bounds = match &n.kind {
            NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => {
                let members = n.editing_children().iter().zip(&measured.members).filter(|(c, _)| written.writes(c));
                // Its own fills and strokes go round members that paint nothing too.
                if n.appearance.items.iter().any(|i| self.item_shows(i)) {
                    art.certain &= !self.brushed(n) && !self.places_document(n);
                    let reach = self.shown_outset(&n.appearance);
                    members.map(|(_, m)| m.bounds).fold(None, craft_geom::union_opt).map(|b| b.inflate(reach, reach))
                } else {
                    return members.map(|(c, m)| self.drawn_box(c, m, within, art)).fold(None, craft_geom::union_opt);
                }
            }
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                art.certain &= !self.brushed(n);
                let whole = measured.bounds?;
                let (clip, clipped) = vectorcraft_doc::split_clipping_path(children)?;
                let paint = clip.clip_paint();
                let shows = |part: &Node| {
                    self.draws_something(part)
                        && match &part.kind {
                            NodeKind::Text(t) => self.painted_type_box(part, t, Some(whole)).is_some(),
                            _ => true,
                        }
                };
                let painted = [&paint.background, &paint.fill, &paint.stroke].into_iter().flatten().any(shows);
                if painted || !whole.is_finite() || n.appearance.items.iter().any(|i| self.item_shows(i)) {
                    Some(whole)
                } else {
                    let within = within.intersect(rounded_out(whole));
                    // Without an outline there is no clipping path to check the members by.
                    let outline = vectorcraft_effects::clip_outline(clip).map(|outline| ArtClip::new(Arc::new(outline), art.to_page));
                    let around = art.clips.len();
                    art.clips.extend(outline);
                    let certain = std::mem::replace(&mut art.certain, true);
                    let members = clipped.filter(|c| written.writes(c)).map(|c| self.drawn_box(c, &self.measure(c), within, art));
                    let drawn = members.fold(None, craft_geom::union_opt);
                    art.clips.truncate(around);
                    let inside = std::mem::replace(&mut art.certain, certain);
                    return if inside { drawn } else { Some(within).filter(|b| has_area(*b)) };
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::RulerGuide { .. } if !self.draws_something(n) => None,
            NodeKind::Text(t) => {
                art.certain &= !self.brushed(n) && !self.places_document(n);
                let past = measured.bounds.is_some_and(|b| b.is_finite() && !has_area(rounded_out(b).intersect(within)));
                if past || !art.certain {
                    return None;
                }
                self.type_box(n, t, measured.bounds)
            }
            _ => {
                art.certain &= !self.brushed(n) && !self.places_document(n);
                self.shown_box(n, measured.bounds)
            }
        }?;
        if !bounds.is_finite() {
            art.certain = false;
            return None;
        }
        // Art is rounded where it is written, which can be far past the page.
        let moved = moved_by_rounding(bounds);
        let bounds = rounded_out(bounds).intersect(within);
        (has_area(bounds) && !self.clipped_away(bounds, moved, art)).then_some(bounds)
    }

    /// `measured`, the box of `n`, or a smaller one for a path or compound path with fills or strokes that
    /// show nothing ([`Self::item_shows`]): the box without them. Effects of the whole object can take
    /// their settings from any of its strokes, so with one the box stays.
    pub(super) fn shown_box(&self, n: &Node, measured: Option<Rect>) -> Option<Rect> {
        let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        // One without a paint takes no room in the box as it is.
        let clear = |i: &AppearanceItem| i.visible() && !i.paint().is_none() && !self.item_shows(i);
        if !path || !n.appearance.effects.is_empty() || !n.appearance.items.iter().any(clear) {
            return measured;
        }
        let mut shown = n.clone();
        shown.appearance.items.retain(|i| self.item_shows(i));
        self.painted_box(&shown)
    }

    /// Whether `n` draws a placed document, whose art can paint past its frame, itself or in the symbols
    /// it shows.
    pub(super) fn places_document(&self, n: &Node) -> bool {
        let (placed, symbols) = placed_art(n);
        placed || symbols.iter().any(|name| self.symbols_placing.get_or_init(|| symbols_placing(self.doc)).contains(name))
    }

    /// Open opacity mask `m` over what is drawn next, which paints in the box `area` (anywhere on `page`
    /// when `None`): what the mask art has elsewhere doesn't matter. `false`, with nothing opened, when
    /// it can't be drawn whole there ([`Self::soft_mask`]).
    #[inline(never)]
    fn push_soft_mask(&mut self, s: &mut Surface, m: &OpacityMask, page: Rect, area: Option<Rect>) -> bool {
        // The parts that share the mask share one drawing, for the box round them all.
        let area = match self.shared_masks.get(&m.id()) {
            Some(shared) => shared.area.zip(area).map(|(shared, own)| shared.union(own)),
            None => area,
        };
        let area = area.map_or(page, |b| b.intersect(page));
        let stream = self.with_shown_in(s, Some(area), |ex, s| ex.mask_stream(s, m, page));
        let Some(stream) = stream else { return false };
        s.push_mask(krilla::mask::Mask::new(stream, krilla::mask::MaskType::Luminosity));
        true
    }

    /// The [`Self::soft_mask`] of `m`, drawn once for the parts that share it ([`Exporter::shared_masks`]).
    #[inline(never)]
    fn mask_stream(&mut self, s: &mut Surface, m: &OpacityMask, page: Rect) -> Option<krilla::stream::Stream> {
        let (id, transform) = (m.id(), s.group_transform());
        let (unseen, clips) = (self.unseen_art, self.art_clips.len());
        let same = |d: &&DrawnMask| (d.transform, d.page, d.unseen, d.clips) == (transform, page, unseen, clips) && d.parts == self.art_parts;
        if let Some(drawn) = self.shared_masks.get(&id).and_then(|shared| shared.drawn.as_ref()).filter(same) {
            return drawn.stream.clone();
        }
        let stream = self.soft_mask(s, m, page);
        if let Some(shared) = self.shared_masks.get_mut(&id) {
            shared.drawn = Some(DrawnMask { transform, page, unseen, parts: self.art_parts.clone(), clips, stream: stream.clone() });
        }
        stream
    }

    /// Image `im` of node `n` with opacity mask `m` written into it, where it can be.
    #[inline(never)]
    fn image_with_mask(&mut self, n: &Node, im: &vectorcraft_doc::ImageObject, m: &vectorcraft_doc::OpacityMask) -> Box<MaskedImage> {
        let mut expanded = None;
        let image = self.node_masked_image(n, im, m, &mut expanded);
        Box::new(MaskedImage { image, expanded })
    }

    /// Draw path or compound path `n`.
    #[inline(never)]
    fn path_art(&mut self, s: &mut Surface, n: &Node, page: Rect) {
        match &n.kind {
            NodeKind::Path { path, rule, guide, .. } => {
                if !*guide {
                    self.shape(s, n, &path.to_bezpath(), *rule, page);
                }
            }
            NodeKind::Compound { children, rule } => {
                let mut bp = BezPath::new();
                for c in children {
                    if let Some(p) = c.path_data() {
                        bp.extend(p.to_bezpath());
                    }
                }
                self.shape(s, n, &bp, *rule, page);
            }
            _ => {}
        }
    }

    /// Draw image `im` of node `n`, which is not distorted, as `masked` has it.
    #[inline(never)]
    fn image_art(&mut self, s: &mut Surface, n: &Node, im: &vectorcraft_doc::ImageObject, masked: Option<Box<MaskedImage>>) {
        let im = self.doc.shown_image(n, im);
        match super::images::image_colorize(n, self.doc.image_blob(&im)) {
            Some(p) => {
                let pixels = Rect::new(0.0, 0.0, im.width.max(1).into(), im.height.max(1).into());
                if writable(s, im.xf, pixels) {
                    self.colorized(s, n, &im, p);
                } else if self.left_out_of_mask(s, im.xf.transform_rect_bbox(pixels)) {
                    self.warn(super::exporter::UNWRITABLE_IMAGE);
                }
            }
            None => {
                // A piece of a distorted image draws the image its mask was written into.
                let alpha = masked
                    .and_then(|i| i.image)
                    .map(|(image, _)| image)
                    .or_else(|| self.piece_image.as_ref().filter(|p| p.key == im.key).map(|p| p.image.clone()));
                if alpha.is_some() || !self.psd_plates(s, &im, n.extras()) {
                    self.image(s, &im, alpha, n.extras());
                }
            }
        }
    }

    /// Whether `n` is an instance of a symbol whose art is being drawn.
    fn in_own_symbol(&self, n: &Node) -> bool {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
        self.symbols.symbol(symbol).is_some_and(|sym| self.open_symbols.contains(&address(&sym.art)))
    }

    /// Whether `n` is an instance of a symbol whose art is being drawn ([`Self::in_own_symbol`]).
    /// The canvas and PDF export both draw nothing for the instance.
    /// Only PDF export skips its opacity mask too.
    /// Warns unless drawing [unseen art](Self::unseen_art).
    #[inline(never)]
    fn ends_symbol(&mut self, n: &Node) -> bool {
        let ends = self.in_own_symbol(n);
        if ends && !self.unseen_art {
            self.warn(vectorcraft_doc::depth::symbols_note());
        }
        ends
    }

    /// Draw the art of instance `n` of the symbol named `symbol`, placed by `xf`, with the symbol in
    /// [`Exporter::open_symbols`] ([`Self::ends_symbol`]).
    #[inline(never)]
    fn symbol_instance(&mut self, s: &mut Surface, n: &Node, (symbol, xf): (&str, Affine), page: Rect) {
        let Some(drawn) = self.symbols.symbol(symbol).map(|sym| address(&sym.art)) else { return };
        let Some(art) = self.symbol_art(n, symbol, xf) else { return };
        self.open_symbols.push(drawn);
        self.node(s, &art, page, true);
        self.open_symbols.pop();
    }

    /// The art to draw for instance `n` of `symbol`, placed by `xf`. `None` for a missing symbol,
    /// and within the objects a frame may draw of symbol instances, as on screen: nested instances
    /// multiply.
    ///
    /// Placing through 9-slice guides needs room for the most objects it can make
    /// (`NineSliceMap::most_placed`), and the objects it makes count.
    /// A dynamic symbol's instance shows its own appearance changes, and the instance's fill stains
    /// its art. Generated Repeater colors also replace its paints, and an instance that scales its
    /// art's strokes draws them scaled, as on the canvas.
    #[inline(never)]
    fn symbol_art(&mut self, n: &Node, symbol: &str, xf: Affine) -> Option<Box<Node>> {
        let doc = self.doc;
        let sym = self.symbols.symbol(symbol)?;
        let changed;
        let art: &Node = if n.extras().symbol_overrides.is_empty()
            && n.extras().repeater_color.is_none()
            && vectorcraft_doc::symbol_overrides::stain(n).is_none()
            && !vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
        {
            &sym.art
        } else {
            changed = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
            &changed
        };
        let count = art.count() as u64;
        let source = vectorcraft_doc::placed_document::mounted_source_xf(n, xf, self.mounted_origin);
        let xf = source.unwrap_or(xf);
        let map = doc.symbol_slice_map(symbol, xf);
        let most = map.map_or(count, |m| m.most_placed(art, doc));
        let within = self.symbol_nodes.saturating_add(most) <= self.symbol_limit;
        let placed = within.then(|| {
            vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
                let mut art = match map {
                    Some(m) => m.place(art, doc),
                    None => {
                        let mut a = art.clone();
                        a.transform(xf, false);
                        a
                    }
                };
                if source.is_some() {
                    vectorcraft_doc::placed_document::rebase_mounted_art(&mut art, self.mounted_origin);
                } else {
                    vectorcraft_doc::placed_document::rebase_materialized_art(&mut art, self.mounted_origin);
                }
                // As `most_placed`, placed art counts its opacity-mask art.
                let count = if map.is_some() { art.count_with_masks() } else { art.count() } as u64;
                (art, count)
            })
        });
        let placed = placed.flatten().map(Box::new);
        if placed.is_none() {
            self.note_symbol_art_left_out("symbol instances that exceeded the object limit were left out");
        }
        placed
    }

    fn note_symbol_art_left_out(&mut self, warning: &str) {
        if self.in_knockout_mask {
            // A knockout mask that leaves the art out no longer matches what it masks.
            self.mask_art_left_out = true;
        } else if !self.unseen_art {
            self.warn(warning);
        }
    }

    /// Draw live object or distorted image `n` as its evaluated (expanded) form, an image as
    /// `masked` has it. A gradient mesh is a smooth patch shading where it can be written as one.
    /// The steps of a blend object that knocks out are the elements of a knockout group, as on the
    /// canvas, unless they look the same drawn over each other: opaque steps do, and so do those
    /// whose translucency is in their fills and strokes ([`Self::knockout_adds_nothing`]).
    #[inline(never)]
    fn live_art(&mut self, s: &mut Surface, n: &Node, page: Rect, masked: Option<Box<MaskedImage>>) {
        let outer_blends = self.overprint_blends;
        match &n.kind {
            NodeKind::PlacedDocument(p) if self.doc.mounted_placement(p).is_some() => return self.mounted_document(s, p, page),
            NodeKind::Mesh(m) => {
                // A mesh with a blend mode blends in all its inks, also in a group with that mode.
                self.overprint_blends |= n.blend != BlendMode::Normal;
                if self.mesh(s, m) {
                    self.overprint_blends = outer_blends;
                    return;
                }
            }
            _ => {}
        }
        vectorcraft_doc::live::with_generation_budget(generation_limit(), || {
            let (doc, unbaked) = (self.doc, vectorcraft_effects::files_shown_unbaked());
            let evaluate = || self.evaluated(n, masked);
            let ((g, piece), undistorted) = vectorcraft_effects::expand_finding_undistorted(doc, n, Default::default(), evaluate);
            if undistorted {
                self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
            }
            // Files without what baking made of them may not match a knockout mask of the same art.
            self.mask_art_left_out |= self.in_knockout_mask && vectorcraft_effects::files_shown_unbaked() != unbaked;
            let outer = piece.map(|p| self.piece_image.replace(*p));
            if let Some(children) = g.children() {
                // Only a blend object gets here with this set, and the caller sets it back.
                self.knockout &= g.knockout == vectorcraft_doc::Knockout::On && !self.knockout_adds_nothing(children);
                // A clipped Repeater becomes the clip group of its boundary and copies.
                if g.clips() { self.clip_children(s, children, page) } else { self.children(s, children, page) }
            }
            if let Some(outer) = outer {
                self.piece_image = outer;
            }
        });
        self.overprint_blends = outer_blends;
    }

    /// The evaluated form of live object or distorted image `n`, and the image its pieces draw
    /// when `masked` has one. A blend object that knocks out has a knockout group.
    #[inline(never)]
    fn evaluated(&mut self, n: &Node, masked: Option<Box<MaskedImage>>) -> (Box<Node>, Option<Box<super::images::PieceImage>>) {
        let (image, expanded) = masked.map_or((None, None), |i| (i.image, i.expanded));
        let mut painted = true;
        let expand = if self.knockout { vectorcraft_effects::expand_knockout_blend_mounted } else { vectorcraft_effects::expand_live_deep_mounted };
        let g = expanded.unwrap_or_else(|| {
            vectorcraft_doc::with_mesh_sources(|| {
                vectorcraft_doc::symbol_overrides::with_source_inks(|| {
                    let mut art = if let Some(source) = &n.extras().mounted_live_source {
                        let mut art = expand(self.doc, source, craft_geom::Vec2::ZERO, self.tile_placement);
                        vectorcraft_doc::placed_document::rebase_mounted_art(&mut art, self.mounted_origin);
                        art
                    } else {
                        expand(self.doc, n, self.mounted_origin, self.tile_placement)
                    };
                    painted = vectorcraft_effects::paint_groups(Some(self.doc), &mut art);
                    art
                })
            })
        });
        if !painted {
            self.mask_art_left_out |= self.in_knockout_mask;
            self.warn("fills and strokes of groups in live artwork exceeded the live expansion limit");
        }
        // The pieces draw the image as it is shown, under its color mask's key.
        // The mask's alpha makes the pieces translucent where it is less than opaque.
        let piece = match (&n.kind, image) {
            (NodeKind::Image(im), Some((image, alpha))) => {
                Some(Box::new(super::images::PieceImage { key: self.doc.shown_image(n, im).key.clone(), image, alpha }))
            }
            _ => None,
        };
        (Box::new(g), piece)
    }

    /// Whether a knockout group of `children` looks the same with its elements drawn over each
    /// other: each one above another is as opaque as its knockout shape ([`paints_as_shape`]) and
    /// does not blend with or overprint what is below it. A neutral element would knock out its own
    /// members in the group, so it needs the group.
    #[inline(never)]
    fn knockout_adds_nothing(&self, children: &[std::sync::Arc<Node>]) -> bool {
        let elements = Node::knockout_elements(children);
        let neutral = |c: &Node| c.is_container() && !matches!(c.kind, NodeKind::Compound { .. }) && c.knockout == vectorcraft_doc::Knockout::Neutral;
        elements.iter().all(|c| !neutral(c)) && elements.iter().skip(1).all(|c| paints_as_shape(c) && self.draws_over(c, false))
    }

    /// Whether `n` is paths, and groups of them, in solid colors and gradients that neither blend
    /// with nor overprint what is below them, the art of their brushes included. In brush art
    /// (`in_brush`), a brushed stroke counts as one that may.
    fn draws_over(&self, n: &Node, in_brush: bool) -> bool {
        let item = |i: &AppearanceItem| {
            let paint = matches!(i.paint(), Paint::None | Paint::Solid { .. } | Paint::Gradient(_));
            let brush = match i {
                AppearanceItem::Stroke(st) if st.brush.is_some() => {
                    !in_brush && self.brushes.stroke(self.doc, st).is_none_or(|b| b.art().into_iter().all(|art| self.draws_over(art, true)))
                }
                _ => true,
            };
            !i.visible() || (paint && brush && i.blend() == BlendMode::Normal && !i.overprint() && i.effects().is_empty())
        };
        matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
            && n.blend == BlendMode::Normal
            && n.appearance.effects.is_empty()
            && n.appearance.items.iter().all(item)
            && n.children().into_iter().flatten().all(|c| !c.visible || self.draws_over(c, in_brush))
    }

    /// Write mounted art at its local scale, rebased before converting geometry to f32. Baked art that
    /// does not fit in what is left of the budget gives way to the art of the file, whose Repeaters
    /// are then live.
    #[inline(never)]
    fn mounted_document(&mut self, s: &mut Surface, p: &vectorcraft_doc::PlacedDocument, page: Rect) {
        let Some(read) = self.doc.mounted_placement(p) else { return };
        vectorcraft_doc::live::with_generation_budget(generation_limit(), || {
            use vectorcraft_doc::live::{charge_generated, generation_left};
            const EXCEEDED: &str = "placed artwork exceeded the live expansion limit";
            let made = self.doc.baked_placed_count(&p.key);
            // Together with the placed document itself. A refused charge leaves nothing for the other art.
            let baked = made.filter(|count| generation_left().is_none_or(|left| *count < left));
            if made.is_some() && baked.is_none() {
                // The art of the file has none of the effects that baking applied, so a knockout mask of it
                // may not match what it masks.
                self.mask_art_left_out |= self.in_knockout_mask;
                self.warn(EXCEEDED);
            }
            if !charge_generated(1) || !charge_generated(baked.unwrap_or_else(|| read.shown_art().count())) {
                self.mask_art_left_out |= self.in_knockout_mask;
                self.warn(EXCEEDED);
                return;
            }
            // A transform that flattens the art draws nothing.
            let mounted = if baked.is_some() { p.mounted_art(self.doc) } else { p.mounted_source_art(self.doc) };
            let mounted = mounted.filter(|(_, transform, _)| transform.determinant().abs() > 0.0);
            let Some((art, transform, origin)) = mounted else { return };
            if !(writable(s, Affine::IDENTITY, p.bounds()) && in_range(&transform.as_coeffs())) {
                if self.image_left_out.is_some()
                    && self.draws_something(&art)
                    && let Some(b) = self.painted_box(&art)
                {
                    let painted = if self.brushed(&art) { page } else { transform.transform_rect_bbox(b) };
                    self.past_limits(s, painted, Some(page));
                }
            } else {
                let local_page = transform.inverse().transform_rect_bbox(page);
                s.push_transform(&xf(transform));
                let outer = (self.mounted_origin, self.tile_placement);
                (self.mounted_origin, self.tile_placement) = (origin, self.tile_placement * transform);
                self.node(s, &art, local_page, false);
                (self.mounted_origin, self.tile_placement) = outer;
                s.pop();
            }
        });
    }

    /// Draw image `im` of node `n` colorized with `p` ([`Self::colorized_image`]), overprinting
    /// when its color does ([`Node::colorize_overprints`]) and opaque when it is
    /// ([`Node::colorize_opaque`]). A paper white color ([`Self::paper_white`])
    /// that overprints (Discard White Overprint off) puts no ink down, so it paints nothing. One
    /// whose overprint the file can't keep ([`Self::loses_overprint`]) knocks out, with a warning. An
    /// image with a blend mode blends in that mode only ([`mode_overprints`]).
    fn colorized(&mut self, s: &mut Surface, n: &Node, im: &vectorcraft_doc::ImageObject, p: &Paint) {
        let asked = n.colorize_overprints() && self.overprint;
        let overprint = asked && mode_overprints(n.blend);
        if overprint && !self.doc.setup.discard_white_overprint && self.paper_white(p) {
            return;
        }
        let preserved_stencil = asked && n.colorize_clear_on_screen();
        let lost = overprint && self.loses_overprint(p);
        let overprint = overprint && !lost;
        match self.colorized_image(im, p, !n.extras().pixelated, overprint, n.colorize_opaque(), preserved_stencil) {
            Some(colorized) => {
                if lost {
                    self.warn("images in an overprinting color knock out the art below them in PDF/A files");
                }
                self.overprinting(s, overprint, p, |ex, s| ex.image(s, im, Some(colorized), n.extras()));
            }
            None => {
                self.left_out_of_mask(s, im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, im.width.max(1).into(), im.height.max(1).into())));
                self.warn(UNDECODED);
            }
        }
    }

    /// Gradient mesh `m` as one PDF Type 6 (Coons patch) shading (ISO 32000-1,
    /// 8.7.4.5.7): each patch blends its corner colours bilinearly, as the canvas draws it, and
    /// the viewer or RIP does so smoothly at its own resolution. Cutting the mesh into flat quads
    /// instead banded, left seams between them, and made files with many meshes very large.
    /// Corner colours linked to spot swatches are written in their inks ([`Self::mesh_spots`]).
    /// Others are written as [`Self::page_color`] writes any colour; RGB among other
    /// models goes through RGB, as the writer needs one colour space a shading (ink-based ones:
    /// CMYK and grey, merge). `false` when it isn't written so: the caller draws it expanded.
    /// That is a mesh with see-through points (their opacities would be a soft mask of another
    /// patch shading, which a common viewer, Poppler, draws with gaps and too opaque; the quads
    /// carry their own opacity, and share the plates of the mesh where it overprints,
    /// [`Self::mesh_piece_paint`]), an invalid mesh, or one beyond the coordinates a file holds.
    fn mesh(&mut self, s: &mut Surface, m: &vectorcraft_doc::live::GradientMesh) -> bool {
        if !m.is_valid() {
            return false;
        }
        if !m.points.iter().all(|p| p.opacity >= 1.0) {
            return false;
        }
        let Some(bounds) = m.bounds() else { return false };
        if !writable(s, Affine::IDENTITY, bounds) {
            return false;
        }
        // An unfolded single patch shades its own outline. Filling that exact outline makes some
        // readers antialias it twice and leave seams where patches touch. Keep the outline for
        // folded geometry and for meshes with more than one patch, which can overlap themselves.
        let fills_bounds = m.rows == 1 && m.cols == 1 && unfolded_patch(patch_points(m, 0, 0));
        let ink_mixed = if self.plain_rgb {
            let mut inks = m.clone();
            for p in &mut inks.points {
                p.color = self.ink_color(&p.color);
                // Points linked to different swatches would mix as display colors.
                (p.swatch, p.tint) = (None, 1.0);
            }
            Some(ink_mixed_mesh(&inks).unwrap_or(inks))
        } else {
            None
        };
        let m = ink_mixed.as_ref().unwrap_or(m);
        let colors: Vec<krilla::color::Color> = self.mesh_spots(m).unwrap_or_else(|| {
            let page: Vec<vectorcraft_color::Color> = m.points.iter().map(|p| self.page_color(&p.color)).collect();
            let mixed = page.windows(2).any(|w| w[0].model() != w[1].model());
            let rgb = page.iter().any(|c| matches!(c, vectorcraft_color::Color::Rgb { .. } | vectorcraft_color::Color::Lab { .. }));
            page.iter()
                .map(|c| if mixed && rgb { color(&self.out.in_rgb(c, self.convert)) } else { color(&if rgb { *c } else { self.gray_ink(*c) }) })
                .collect()
        });
        if colors.is_empty() {
            let Some(cover) = self.inkless_cover() else { return true };
            let Some(path) = to_path(s, &m.outline().to_bezpath()) else { return false };
            s.set_stroke(None);
            s.set_fill(Some(Fill { paint: cover.into(), opacity: NormalizedF32::ONE, rule: krilla::paint::FillRule::NonZero }));
            s.draw_path(&path);
            s.set_fill(None);
            return true;
        }
        let mut patches = Vec::with_capacity(m.rows as usize * m.cols as usize);
        for r in 0..m.rows as usize {
            for c in 0..m.cols as usize {
                let corners = [m.idx(r, c), m.idx(r + 1, c), m.idx(r + 1, c + 1), m.idx(r, c + 1)];
                let points = patch_points(m, r, c);
                let Some(colors) =
                    corners.iter().map(|&i| colors.get(i).cloned()).collect::<Option<Vec<_>>>().and_then(|v| <[_; 4]>::try_from(v).ok())
                else {
                    return false;
                };
                patches.push(krilla::paint::MeshPatch { points, colors, opacities: [NormalizedF32::ONE; 4] });
            }
        }
        let bounds_path = if fills_bounds { to_path(s, &bounds.inflate(1.0, 1.0).to_path(0.1)) } else { None };
        let Some(path) = bounds_path.or_else(|| to_path(s, &m.outline().to_bezpath())) else { return false };
        let mesh = krilla::paint::MeshGradient { patches, transform: xf(Affine::IDENTITY), anti_alias: false };
        s.set_stroke(None);
        s.set_fill(Some(Fill { paint: mesh.into(), opacity: NormalizedF32::ONE, rule: krilla::paint::FillRule::NonZero }));
        s.draw_path(&path);
        s.set_fill(None);
        true
    }

    /// Report an expanded mesh's lost ink only when its piece is written.
    fn warn_mesh_ink_loss(&mut self, n: &Node) {
        if self.plain_rgb {
            return;
        }
        if n.extras().mesh_ink_sources.as_ref().is_some_and(|sources| {
            sources.iter().filter_map(|(_, name)| name.as_deref()).any(|name| match name {
                vectorcraft_color::swatch::REGISTRATION => {
                    *self.has_spot_plate.get_or_init(|| self.doc.spot_ink_names().iter().any(|name| process_ink(name).is_none()))
                }
                _ => self.doc.swatch(name).is_some_and(|w| w.spot),
            })
        }) {
            self.warn(crate::print::MESH_INKS_LOST);
        }
    }

    /// Paint the shape's fill and stroke rows. Callers handle object-level effects and compositing.
    pub(super) fn shape(&mut self, s: &mut Surface, n: &Node, bp: &BezPath, r: FillRule, page: Rect) {
        let Some(path) = to_path(s, bp) else {
            self.shape_past_limits(s, n, bp, page);
            return;
        };
        if n.appearance.keeps_outline() && !self.in_knockout_mask {
            unpainted_path(s, bp, r);
        }
        let bounds = bp.bounding_box();
        let source = n.extras().mounted_stroke_path.as_deref().filter(|(_, rebased)| rebased.elements() == bp.elements()).map(|(source, _)| source);
        for item in &n.appearance.items {
            match item {
                AppearanceItem::Fill(fl) => {
                    if !fl.visible || fl.paint.is_none() {
                        continue;
                    }
                    self.warn_raster(&fl.effects, || "fills".into());
                    let overprint = PaintOverprint::object(fl.overprint, fl.opacity);
                    overprint.draw_non_contour(self, s, &fl.paint, (fl.opacity, fl.blend), |ex, s| {
                        ex.without_ink(
                            s,
                            &fl.paint,
                            |ex, ms, g| ex.fade(ms, g, bounds, bounds, true, page),
                            |ex, s, paint| {
                                let fl = filled_as(fl, paint);
                                if ex.area(s, (&path, bp), rule(r), paint, (fl.opacity, fl.blend, overprint), bounds, bounds, true, page) {
                                    ex.warn_mesh_ink_loss(n);
                                    return;
                                }
                                let Some(paint) = ex.fill_paint(s, &fl, bounds) else {
                                    ex.paint_past_limits(s, &fl.paint, bounds, (fl.opacity > 0.0).then_some(page));
                                    return;
                                };
                                let bl = fl.blend != BlendMode::Normal;
                                if bl {
                                    s.push_blend_mode(blend(fl.blend));
                                }
                                let fill = Fill { paint, opacity: norm(fl.opacity), rule: rule(r) };
                                ex.fill_path(s, (bp, &path), fill, opaque_paint(&fl.paint), page);
                                ex.warn_mesh_ink_loss(n);
                                if bl {
                                    s.pop();
                                }
                            },
                        );
                    });
                }
                AppearanceItem::Stroke(st) => {
                    if !st.visible || st.paint.is_none() || st.width <= 0.0 {
                        continue;
                    }
                    self.warn_raster(&st.effects, || "strokes".into());
                    let overprint = PaintOverprint::object(st.overprint, st.opacity);
                    self.stroke(s, (bp, source), &path, r, st, page, bounds, overprint, None);
                }
            }
        }
        s.set_fill(None);
        s.set_stroke(None);
    }

    /// Note shape `bp` of `n`, which `s` can't hold, where one of its fills and strokes would show on
    /// `page` ([`Self::past_limits`]). Brush art can show anywhere on it ([`Self::brushed`]).
    #[inline(never)]
    fn shape_past_limits(&mut self, s: &Surface, n: &Node, bp: &BezPath, page: Rect) {
        if self.image_left_out.is_some()
            && !writable(s, Affine::IDENTITY, bp.control_box())
            && n.appearance.items.iter().any(|i| self.item_shows(i))
            && let Some(painted) = if self.brushed(n) { Some(page) } else { self.painted_box(n) }
        {
            self.past_limits(s, painted, Some(page));
        }
    }

    /// Draw a fill or stroke of `paint` with `draw`: as a form marked to overprint when it
    /// `overprints`, paints and overprints are kept (but not a paper white one with Discard White
    /// Overprint, [`Self::discards_white`]).
    pub(super) fn overprinting(&mut self, s: &mut Surface, overprints: bool, paint: &Paint, draw: impl FnOnce(&mut Self, &mut Surface)) {
        if self.overprint && self.overprints(overprints, paint) {
            self.overprinted = true;
            let outer = std::mem::replace(&mut self.tiles_overprint, true);
            let outer_cover = self.gradients_cover.take();
            // The marked form is not a transparency group: the object's blend mode applies in it.
            crate::forms::form(s, Mark::Overprint, |s| draw(self, s));
            self.tiles_overprint = outer;
            self.gradients_cover = outer_cover;
        } else {
            draw(self, s);
        }
    }

    /// Whether a fill or stroke of `paint` marked to overprint (`overprint`) does.
    pub(super) fn overprints(&mut self, overprint: bool, paint: &Paint) -> bool {
        overprint && !paint.is_none() && !self.discards_white(paint)
    }

    /// [`Self::overprints`] for fill or stroke `item` of `n`, which a brush can draw with art of its own
    /// ([`art_overprint_paint`]).
    pub(super) fn item_overprints(&mut self, n: &Node, item: &AppearanceItem) -> bool {
        let brush = match item {
            AppearanceItem::Stroke(st) => {
                let (doc, brush) = (self.doc, self.brushes.stroke(self.doc, st));
                brush.map(|b| art_overprint_paint(st, &mut |p| self.discards_white(p), |white| b.marks_overprint(doc, n, st, white)))
            }
            AppearanceItem::Fill(_) => None,
        };
        self.overprints(item.overprint(), brush.as_deref().unwrap_or(item.paint()))
    }

    /// [`Self::overprinting`] for a character fill or stroke, which has no blend mode of its own:
    /// with [`Self::darken_overprints`] an overprinting one is drawn with Darken. Plate
    /// preparation has already applied Discard White Overprint to the source paint.
    pub(super) fn char_overprinting(&mut self, s: &mut Surface, overprints: bool, paint: &Paint, draw: impl FnOnce(&mut Self, &mut Surface)) {
        if self.darken_overprints && character_overprints(overprints, paint, self.brush_plate.is_some(), |p| self.discards_white(p)) {
            s.push_blend_mode(krilla::blend::BlendMode::Darken);
            self.overprinting(s, overprints, paint, draw);
            s.pop();
        } else {
            self.overprinting(s, overprints, paint, draw);
        }
    }

    /// Whether paint `p` knocks out where it overprints under Document Setup → Discard White
    /// Overprint ([`vectorcraft_doc::overprint::DiscardWhite::discards`]).
    fn discards_white(&mut self, p: &Paint) -> bool {
        self.doc.setup.discard_white_overprint && self.paper_white(p)
    }

    /// Whether paint `p` is paper white ([`vectorcraft_doc::overprint::DiscardWhite::paper_white`]):
    /// white, and not a tint above 0% of one of the document's spot inks. The spot ink names are
    /// read only for a white linked to a swatch.
    pub(super) fn paper_white(&mut self, p: &Paint) -> bool {
        if !vectorcraft_doc::overprint::is_white(p) {
            return false;
        }
        if !matches!(p, Paint::Solid { swatch: Some(_), .. }) {
            return true;
        }
        let doc = self.doc;
        self.discard_white.get_or_insert_with(|| vectorcraft_doc::overprint::DiscardWhite::of(doc)).paper_white(p)
    }

    /// Is `p` a paint PDF has no paint for when it paints a fill (`fill`) or a stroke, which
    /// [`Self::area`] draws as art: a pattern swatch or a gradient drawn as pixels
    /// ([`vectorcraft_color::GradientPaint::draws_as_pixels`]), but not a Perceptual one of spot
    /// inks ([`Self::perceptual_spot`]), a conic gradient that can't be a sweep shading (in
    /// PDF/A, or with more than [`super::paint::MAX_SWEEP_STOPS`] stops on its own curve or on the
    /// curve that shows the overlap when its spot inks cannot be kept), a diamond gradient
    /// (four linear gradients, [`Self::diamond`]), or a linear or radial gradient that repeats or
    /// reflects (its stops repeated over the area, [`Self::padded`])? A missing pattern is one on a
    /// separation's plate, where [`Self::area`] draws nothing for it: its gray would be plate ink.
    pub(super) fn area_paint(&self, p: &Paint, fill: bool) -> bool {
        match p {
            Paint::Pattern { pattern, .. } => self.brush_plate.is_some() || self.doc.pattern(pattern).is_some(),
            Paint::Gradient(g) => {
                (g.draws_as_pixels(fill) && !self.perceptual_spot(g, fill))
                    || (g.gradient.kind == GradientKind::Conic && self.sweep_unwritable(&g.gradient))
                    || g.gradient.kind == GradientKind::Diamond
                    || (g.gradient.is_spread() && matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial))
            }
            _ => false,
        }
    }

    /// Paint the area `clip` (filled by `rule`; bounds `area`) with `p` at the given opacity and
    /// blend mode when it is an [area paint](Self::area_paint) of a fill (`fill`) or a stroke: a
    /// pattern's [tiling pattern](Self::tiling) (else its tile instances covering it), a diamond
    /// gradient's four linear gradients, a repeating or reflecting linear or radial gradient's
    /// stops repeated over `area`, or an image of a gradient drawn as pixels, placed on
    /// `bounds` (the painted object's box, as on the canvas), clipped to it. `page` is what shows of
    /// the drawing space. False (nothing drawn) for other paints.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn area(
        &mut self,
        s: &mut Surface,
        (clip, geometry): (&Path, &BezPath),
        rule: krilla::paint::FillRule,
        p: &Paint,
        style: (f32, BlendMode, PaintOverprint),
        bounds: Rect,
        area: Rect,
        fill: bool,
        page: Rect,
    ) -> bool {
        if !self.area_paint(p, fill) {
            return false;
        }
        if let Paint::Gradient(g) = p
            && g.contour().is_some()
        {
            self.contour_image(s, p, (clip, geometry), rule, fill, style, page);
            return true;
        }
        let (opacity, mode, _) = style;
        if let Paint::Pattern { pattern, xf } = p {
            // The tiles of a clear pattern, or of one off the page, show nothing.
            let (on_page, mask_art) = (area.intersect(page), self.image_left_out.is_some());
            let shown = if mask_art { self.clipped_parts(s, on_page) } else { self.shown_parts(s, on_page) };
            let unseen = opacity <= 0.0 || shown.is_empty();
            let shown = (mask_art && !unseen).then_some(shown.as_slice());
            let style = (opacity, mode);
            self.with_unseen(unseen, |ex| ex.pattern_area(s, ((geometry, clip), rule), (pattern.as_str(), *xf), style, (area, shown), page));
            return true;
        }
        let overprints = self.overprints_on(s, mode);
        // Below 100% the group of the opacity takes the mode.
        let whole = (opacity >= 1.0 && in_quadrants(p)).then_some(self.in_overprint());
        let mut pushes = self.clip_area(s, ((geometry, clip), rule), (1.0, mode), whole, page);
        if opacity < 1.0 {
            self.push_paint_opacity(s, page, opacity, overprints);
            pushes += 1;
        }
        if let Paint::Gradient(g) = p {
            let outer_overprint = self.gradient_overprint(opacity < 1.0, false);
            self.gradient_area(s, g, bounds, area, fill, page);
            self.tiles_overprint = outer_overprint;
        }
        for _ in 0..pushes {
            s.pop();
        }
        true
    }

    /// Saves the overprint state and disables gradient overprint when opacity or process colors
    /// cause a knockout. An opacity group gives the same warning in every export standard.
    fn gradient_overprint(&mut self, translucent: bool, process_knocks_out: bool) -> bool {
        let outer = self.tiles_overprint;
        if translucent {
            if self.keeps_inks_below() {
                self.warn(GRADIENTS_KNOCK_OUT);
            }
        } else if process_knocks_out {
            self.warn_gradient_knocks_out();
        }
        if translucent || process_knocks_out {
            self.tiles_overprint = false;
        }
        outer
    }

    /// Draw a fill or stroke with `draw`, which is given its paint `p`, or in place of a gradient without ink
    /// in an object with a blend mode ([`Self::inkless_blend`]) a solid color without ink. That keeps the inks
    /// below, so that the object blends them with themselves (ISO 32000-1, 11.7.4.3). See-through stops are a
    /// soft mask around it, which `mask` paints with a gradient of their opacities. Where `mask` gives false,
    /// having painted nothing, or the file holds no masks, `draw` is given `p`.
    pub(super) fn without_ink(
        &mut self,
        s: &mut Surface,
        p: &Paint,
        mask: impl FnOnce(&mut Self, &mut Surface, &GradientPaint) -> bool,
        draw: impl FnOnce(&mut Self, &mut Surface, &Paint),
    ) {
        let Paint::Gradient(g) = p else { return draw(self, s, p) };
        let Some(fades) = self.inkless_blend(g) else { return draw(self, s, p) };
        if fades && !self.push_fade(s, |ex, ms| mask(ex, ms, &opacities(g))) {
            return draw(self, s, p);
        }
        // A gradient is no white that Discard White Overprint lets knock out in brush art.
        let brush = std::mem::take(&mut self.brush_overprints);
        draw(self, s, &Paint::solid(NO_INK));
        self.brush_overprints = brush;
        if fades {
            s.pop();
        }
    }

    /// Open a soft mask that shows what is drawn next as opaque as what `draw` paints. Its art is a picture of
    /// its own, without inks to overprint. False, with nothing opened, when `draw` gives false or the file
    /// can't hold the mask.
    fn push_fade(&mut self, s: &mut Surface, draw: impl FnOnce(&mut Self, &mut Surface) -> bool) -> bool {
        if !self.holds_groups() {
            return false;
        }
        let tagging = std::mem::take(&mut self.tagging);
        let outer = (std::mem::take(&mut self.overprint), std::mem::take(&mut self.knockout));
        let inkless = (std::mem::take(&mut self.inkless_covers), std::mem::take(&mut self.inkless_blends));
        let mut drawn = false;
        let mask = alpha_mask(s, |ms| drawn = draw(self, ms));
        (self.inkless_covers, self.inkless_blends) = inkless;
        (self.overprint, self.knockout) = outer;
        self.tagging = tagging;
        if drawn {
            s.push_mask(mask);
            self.masked = true;
        }
        drawn
    }

    /// Fill `area` and a margin around it with gradient `g`, placed on `bounds`, of a fill (`fill`) or a stroke,
    /// for a mask of its opacities. False, with nothing drawn, for an area or a gradient PDF can't hold, and for
    /// an image of the gradient of which the page shows nothing.
    pub(super) fn fade(&mut self, ms: &mut Surface, g: &GradientPaint, bounds: Rect, area: Rect, fill: bool, page: Rect) -> bool {
        let area = area.inflate(1.0, 1.0);
        let Some(path) = to_path(ms, &area.to_path(0.1)) else { return false };
        let paint = Paint::Gradient(Box::new(g.clone()));
        if self.area_paint(&paint, fill) {
            return self.gradient_area(ms, g, bounds, area, fill, page);
        }
        let Some(paint) = self.paint(ms, &paint, bounds) else { return false };
        ms.set_stroke(None);
        ms.set_fill(Some(Fill { paint, opacity: NormalizedF32::ONE, rule: krilla::paint::FillRule::NonZero }));
        ms.draw_path(&path);
        ms.set_fill(None);
        true
    }

    /// [`Self::fade`] for stroke `st` of the shape `bp` (`path`), whose geometric bounds are `bounds`. A gradient
    /// along or across the stroke is painted as the stroke is, at full opacity.
    fn stroke_fade(
        &mut self,
        ms: &mut Surface,
        (bp, path): (&BezPath, &Path),
        r: FillRule,
        (st, g): (&StrokeLayer, &GradientPaint),
        bounds: Rect,
        page: Rect,
    ) -> bool {
        let paint = Paint::Gradient(Box::new(g.clone()));
        if st.path_gradient().is_none() {
            // An image or repeated stops cover no more than the stroke paints, where that can be outlined.
            let outlined = self.area_paint(&paint, false).then(|| craft_geom::PathData::from_bezpath(bp));
            let region = outlined.and_then(|path| stroke::try_outline_region_placed(&path, r, st, self.tile_placement).ok());
            let area = match region {
                Some(region) if region.is_empty() => return false,
                Some(region) => region.to_bezpath().bounding_box(),
                None => bp.control_box().inflate(st.reach(), st.reach()),
            };
            return self.fade(ms, g, st.paint_bounds(bounds), area, false, page);
        }
        let st = StrokeLayer { paint, opacity: 1.0, ..st.clone() };
        self.stroke_path(ms, (bp, path), r, (&st, PaintOverprint::Object(false)), bounds, page);
        true
    }

    /// [`Self::area`] of gradient `g`, which has no contours, clipped by the caller. False when nothing was drawn.
    #[inline(never)]
    fn gradient_area(&mut self, s: &mut Surface, g: &GradientPaint, bounds: Rect, area: Rect, fill: bool, page: Rect) -> bool {
        let pixels = g.draws_as_pixels(fill) && !self.perceptual_spot(g, fill);
        // A linear or radial gradient that repeats or reflects is drawn by `padded`.
        (!pixels && self.padded(s, g, bounds, area, page))
            || (!pixels && g.gradient.kind == GradientKind::Diamond && self.diamond(s, g, bounds, area, page))
            || self.field_image(s, g, bounds, area, fill, page)
    }

    /// [`Self::area`] of pattern `name` placed by `at`; nothing, with a warning, when it is missing.
    /// Writes one paint when the pattern is nested too deep, needs too many tiles, or the tiles
    /// hold too much art. A small period that runs out of room inside another tile uses its
    /// stand-in without the tile art's blend mode or overprint. In opacity masks, `shown` gives
    /// the parts of the area that show.
    #[inline(never)]
    fn pattern_area(
        &mut self,
        s: &mut Surface,
        clip: ((&BezPath, &Path), krilla::paint::FillRule),
        (name, at): (&str, Affine),
        (opacity, mode): (f32, BlendMode),
        (area, shown): (Rect, Option<&[Rect]>),
        page: Rect,
    ) {
        let doc = self.doc;
        let Some(def) = doc.pattern(name) else {
            self.warn("fills and strokes with a missing pattern are left out of plates");
            return;
        };
        if def.nests_too_deep(at, self.pattern_depth) {
            return self.one_paint_pattern(s, clip, (def, PATTERN_NESTED, true), (opacity, mode), area, page);
        }
        if super::paint::writes_tiling(def, at) && self.period_copies.refused(def) {
            self.mask_art_left_out |= self.in_knockout_mask;
            return self.one_paint_pattern(s, clip, (def, PATTERN_TILES, true), (opacity, mode), area, page);
        }
        let period_fits = self.period_fits(s, def, at, (opacity, mode), shown.is_some());
        if period_fits && self.pattern_fill(s, clip, (name, at), (opacity, mode), page, shown) {
            return;
        }
        if period_fits && def.exceeds_tile_limit(at, area) {
            return self.one_paint_pattern(s, clip, (def, PATTERN_TILES, true), (opacity, mode), area, page);
        }
        if !period_fits || !self.tiles_fit(def, at, area) {
            // A mask with one color in place of the tiles no longer matches what it stands for.
            self.mask_art_left_out |= self.in_knockout_mask;
            // The groups around a pattern in other tiles were chosen for a tiling pattern when its period
            // holds few copies.
            let keeps_mixing = period_fits || self.may_be_one_paint(def);
            let warnings = [TILES_TOO_DETAILED, TILES_TOO_DETAILED_OFF_PLATE];
            return self.one_paint_pattern(s, clip, (def, warnings, keeps_mixing), (opacity, mode), area, page);
        }
        let inks = self.instance_inks(def, at, (opacity, mode), area);
        let translucent = opacity < 1.0;
        let masked = self.masks_instances(inks, opacity);
        let opacity = if masked {
            self.push_paint_opacity(s, page, opacity, true);
            1.0
        } else {
            opacity
        };
        // Tiles that knock out, as those of a fill that blends do, keep no ink below them.
        let whole = Some(self.in_overprint() && inks.is_some());
        let pushes = self.clip_area(s, clip, (opacity, mode), whole, page) + usize::from(masked);
        self.warn("pattern fills with tiles too large for PDF are written as their tiles");
        let tagging = std::mem::take(&mut self.tagging);
        let (outer_group, outer_cover) = (self.gradients_in_group, self.gradients_cover.clone());
        self.gradients_in_group |= translucent;
        let covered = if self.keeps_inks_below() { self.gradient_covers_tiles(def) } else { None };
        self.cover_spots(covered);
        self.inked_instances(s, (def, at), inks, area, shown);
        (self.gradients_in_group, self.gradients_cover) = (outer_group, outer_cover);
        self.tagging = tagging;
        self.tagging.spell_out();
        for _ in 0..pushes {
            s.pop();
        }
    }

    /// Whether the page, or the copy of the art being written on it, has room for the tiles of `def`,
    /// placed by `at`, that reach `area`, written one by one
    /// ([`TileWork::reserve`](vectorcraft_effects::TileWork::reserve)).
    #[inline(never)]
    fn tiles_fit(&mut self, def: &vectorcraft_doc::PatternDef, at: Affine, area: Rect) -> bool {
        self.copies_fit(def, at, def.offsets_covering(at.inverse().transform_rect_bbox(area)).len())
    }

    /// Whether there is room for the copies of `def`'s art, placed by `at`, that the cell of a
    /// [tiling pattern](Self::tiling) holds, where they count
    /// ([`PeriodCopies::counted`](vectorcraft_effects::PeriodCopies::counted)). True for a pattern that
    /// isn't written as one. A fill that repeats a cell takes from the room for repeated ones first
    /// ([`Self::period_cells`]). In a knockout mask it doesn't, as what each element takes there is what
    /// the page keeps for it. Nor does it in opacity mask art (`mask_art`), whose cells can hold only what
    /// shows of each fill.
    #[inline(never)]
    fn period_fits(&mut self, s: &Surface, def: &vectorcraft_doc::PatternDef, at: Affine, style: (f32, BlendMode), mask_art: bool) -> bool {
        if !super::paint::writes_tiling(def, at) {
            return true;
        }
        let Some(count) = self.period_copies.counted(def, self.pattern_depth) else { return true };
        if self.in_knockout_mask || mask_art {
            return self.copies_fit(def, at, count);
        }
        let cell = self.period_cell(s, def, at, style);
        if self.period_cells.repeats(&cell) {
            return true;
        }
        let room = self.tile_work.left();
        let fits = self.copies_fit(def, at, count);
        if fits {
            self.period_cells.write(cell, room - self.tile_work.left());
        }
        fits
    }

    /// Whether a tiling pattern can fall back to one paint that keeps the art's blend and overprint.
    pub(super) fn may_be_one_paint(&self, def: &vectorcraft_doc::PatternDef) -> bool {
        may_be_one_paint(&self.period_copies, def)
    }

    /// [`Self::tiles_fit`] for `count` copies of the art.
    fn copies_fit(&mut self, def: &vectorcraft_doc::PatternDef, at: Affine, count: usize) -> bool {
        let doc = self.doc;
        let writer = TileWriter {
            masks: true,
            type_outlines: self.outline_text,
            type_strokes: TypeStrokes::InType,
            inline_depth: super::MAX_INLINE_DEPTH,
            clear: true,
            trimmed_outlines: true,
            clipped_strokes: true,
            shaded_meshes: true,
            deep_symbols: true,
            diamond_quadrants: true,
            ..TileWriter::default()
        }
        .drawn_under(self.tile_placement * at);
        let (brushes, effects) = (&self.brushes, &self.brush_effects);
        let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
            let (brush, path) = (brushes.stroke(doc, st)?, path?);
            let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, path, st, left);
            // Pieces that already hold too much are measured as they are.
            Some(if *left == 0 { pieces } else { effects.measure(doc, pieces) })
        };
        let placed = self.tile_placement * at;
        let mut work = std::mem::take(&mut self.tile_work);
        let fits = work.reserve_typed(doc, def, count, writer, &mut art, &mut |n, t| Some(self.type_art(n, t, placed)));
        self.tile_work = work;
        fits
    }

    /// [`Self::tile_instances`] of `def` placed by `at`, whose objects cover each other as `inks` says
    /// ([`Self::instance_inks`]): in a knockout group that overprints what is below it, or in a form that
    /// knocks out.
    #[inline(never)]
    fn inked_instances(
        &mut self,
        s: &mut Surface,
        (def, at): (&vectorcraft_doc::PatternDef, Affine),
        inks: Option<TileInks>,
        area: Rect,
        shown: Option<&[Rect]>,
    ) {
        match inks {
            Some(TileInks::Covered) => {
                // Pattern art is a picture of its own: it takes no part in a knockout group around the object.
                let knockout = std::mem::take(&mut self.knockout);
                s.push_group(krilla::blend::GroupOptions { isolated: false, knockout: true });
                self.masked = true;
                self.tile_instances(s, def, at, area, shown);
                s.pop();
                self.knockout = knockout;
            }
            Some(_) => self.tile_instances(s, def, at, area, shown),
            None => {
                let outer = (std::mem::take(&mut self.tiles_overprint), std::mem::replace(&mut self.tiles_knock_out, true));
                let outer_cover = self.gradients_cover.take();
                crate::forms::form(s, Mark::KnockOut, |s| self.tile_instances(s, def, at, area, shown));
                (self.tiles_overprint, self.tiles_knock_out) = outer;
                self.gradients_cover = outer_cover;
            }
        }
    }

    /// Fill `clip` with one paint for pattern `def`, whose tiles aren't written: it is nested too deep,
    /// needs more tiles than a fill places, or has too much art in its tiles. The first warning is
    /// for the paint, and the second for a fill left out of a plate. Neither is given for
    /// [unseen art](Self::unseen_art). With `keeps_mixing`, the paint keeps the art's overprint
    /// ([`Self::stand_in_overprints`]) and takes its blend mode for an opaque Normal fill.
    #[inline(never)]
    fn one_paint_pattern(
        &mut self,
        s: &mut Surface,
        (clip, rule): ((&BezPath, &Path), krilla::paint::FillRule),
        (def, [written, left_out], keeps_mixing): (&vectorcraft_doc::PatternDef, [&str; 2], bool),
        (opacity, mode): (f32, BlendMode),
        area: Rect,
        page: Rect,
    ) {
        let doc = self.doc;
        // Opacity mask art on a plate keeps its own colors.
        let plate = self.brush_plate.is_some();
        let found = match def.stand_in_paint(plate, &|st| self.brushes.stroke(doc, st).is_some()) {
            Some(found) if found.paint.is_none() => {
                // On a plate the first item can be one without its ink, above others that have some.
                if plate && !self.unseen_art && def.stand_in_draws(&|st| self.brushes.stroke(doc, st).is_some()) {
                    self.warn(written);
                }
                return;
            }
            Some(found) => found,
            // Gray on a plate is the plate's own ink, which the art may not use.
            None if plate => {
                if !self.unseen_art {
                    self.warn(left_out);
                }
                return;
            }
            None => vectorcraft_doc::StandIn::plain(Paint::solid(vectorcraft_color::Color::gray(0.5))),
        };
        if !self.unseen_art {
            self.warn(written);
        }
        let overprint = keeps_mixing && self.stand_in_overprints(&found);
        // Only the modes of the two fills or strokes themselves take the overprint away
        // ([`PaintOverprint::draw`]).
        let marked = overprint && mode_overprints(found.row_blend) && mode_overprints(mode);
        // The tiles of an opaque Normal fill blend with what is below as their art does
        // ([`Self::clip_area`]).
        let object_mode = overprint && [mode, found.row_blend] == [BlendMode::Normal; 2];
        let mode = if keeps_mixing && mode == BlendMode::Normal && opacity >= 1.0 { found.blend } else { mode };
        let (p, opacity) = (found.paint, opacity * found.opacity);
        let outer = self.overprint_blends;
        let own = mode != BlendMode::Normal && !object_mode;
        self.overprint_blends = own || (outer && (!overprint || s.compositing().blends));
        self.overprinting(s, marked, &p, |ex, s| {
            // It stands for tiles ([`Self::tile_instances`]).
            let brush_overprints = std::mem::take(&mut ex.brush_overprints);
            let paint = ex.paint(s, &p, area);
            ex.brush_overprints = brush_overprints;
            let Some(paint) = paint else {
                ex.paint_past_limits(s, &p, area, (opacity > 0.0).then_some(page));
                return;
            };
            if mode != BlendMode::Normal {
                s.push_blend_mode(blend(mode));
            }
            ex.fill_path(s, clip, Fill { paint, opacity: norm(opacity), rule }, opaque_paint(&p), page);
            s.set_fill(None);
            if mode != BlendMode::Normal {
                s.pop();
            }
        });
        self.overprint_blends = outer;
    }

    /// Draw the instances of `def`'s tile, placed by `at`, that reach `area`. Each is drawn in the
    /// space its art is stored in, as the canvas draws it: the patterns in that art, and in the
    /// symbol, brush and live art it draws, are placed there. An object whose placement or box PDF
    /// can't hold there ([`super::exporter::MAX_COORD`]) is drawn already placed; under a placement
    /// that also turns or scales, the patterns in its symbol, brush and live art are not placed with
    /// it, except in the symbol instances that 9-slice guides cut. The cell of a tiling pattern is
    /// drawn this way too ([`Self::tiling`]).
    ///
    /// `shown`: in opacity mask art, the parts of `area` that show. What can't be written of an object
    /// is noted only in the parts it reaches ([`Self::tile_page`]). `None` when all of `area` shows.
    #[inline(never)]
    pub(super) fn tile_instances(&mut self, s: &mut Surface, def: &vectorcraft_doc::PatternDef, at: Affine, area: Rect, shown: Option<&[Rect]>) {
        let runs = super::paint::tile_art(def, &self.symbols);
        let (mounted_origin, placement, drawn) = (self.mounted_origin, self.tile_placement, self.drawn_space);
        self.drawn_space = def.drawn_space(self.on_page(s) * at, drawn);
        self.pattern_depth += 1;
        // Fills in and outside a symbol's art can share a written tile, so it holds the same art for
        // both. A symbol that shows itself through a pattern ends at the pattern's nesting limit.
        let open_symbols = std::mem::take(&mut self.open_symbols);
        // A white in a tile is not one of the brush the pattern is in.
        let brush_overprints = std::mem::take(&mut self.brush_overprints);
        // An object drawn already placed has its symbols cut at their size in the pattern. The art of
        // cut instances counts toward the symbol objects, as `symbol_art` counts it. Past the limit
        // the instances stay, and `symbol_art` leaves out those that don't fit.
        let slices = vectorcraft_effects::TileSlices::new(self.doc, def, at);
        let mut cuts_fit = true;
        // The objects looked at for strokes that get an even width, once for all the tiles.
        let mut evened = HashSet::new();
        let offsets = def.offsets_covering(at.inverse().transform_rect_bbox(area));
        // Keeps each tile object separate in a knockout group.
        let can_split = !s.compositing().knocks_out;
        self.stream_objects(s, offsets.len(), can_split, |ex, s, k| {
            let instance = at * def.instance_xf(offsets[k]);
            for run in &runs {
                let placed = instance * Affine::translate(run.origin);
                let local_area = placed.inverse().transform_rect_bbox(area);
                let fits: Vec<bool> = run.art.iter().map(|(_, b)| writable(s, placed, *b)).collect();
                let mut remaining = run.art.as_slice();
                for same in fits.chunk_by(|a, b| a == b) {
                    let (art, rest) = remaining.split_at(same.len());
                    remaining = rest;
                    if same[0] {
                        (ex.mounted_origin, ex.tile_placement) = (run.origin, placement * placed);
                        let moved = placed != Affine::IDENTITY;
                        if moved {
                            s.push_transform(&xf(placed));
                        }
                        ex.stream_objects(s, art.len(), can_split, |ex, s, i| {
                            let (n, _) = &art[i];
                            let page = shown.map_or(Some(local_area), |shown| ex.tile_page(n, placed, shown));
                            ex.with_unseen(page.is_none(), |ex| ex.node(s, n, page.unwrap_or(local_area), true));
                        });
                        if moved {
                            s.pop();
                        }
                    } else {
                        let origin = if instance.with_translation(Vec2::ZERO) == Affine::IDENTITY { -instance.translation() } else { Vec2::ZERO };
                        (ex.mounted_origin, ex.tile_placement) = (origin, placement);
                        ex.stream_objects(s, art.len(), can_split, |ex, s, i| {
                            let (n, _) = &art[i];
                            let n = ex.place_tile_object(n, (placed, instance), (&slices, &mut cuts_fit), &mut evened);
                            let page = shown.map_or(Some(area), |shown| ex.tile_page(&n, Affine::IDENTITY, shown));
                            ex.with_unseen(page.is_none(), |ex| ex.node(s, &n, page.unwrap_or(area), true));
                        });
                    }
                }
            }
        });
        self.open_symbols = open_symbols;
        self.brush_overprints = brush_overprints;
        self.pattern_depth -= 1;
        (self.mounted_origin, self.tile_placement, self.drawn_space) = (mounted_origin, placement, drawn);
    }

    /// A copy of a tile object placed directly when its coordinates exceed PDF limits.
    fn place_tile_object(
        &mut self,
        n: &Node,
        (placed, instance): (Affine, Affine),
        (slices, cuts_fit): (&vectorcraft_effects::TileSlices<'_>, &mut bool),
        evened: &mut HashSet<usize>,
    ) -> Node {
        if evened.insert(address(n)) && vectorcraft_doc::stroke_geometry::placed_width_scale(placed).is_none() && shows_stroke(self.doc, n) {
            self.warn("strokes in a stretched pattern whose tiles are past PDF's number limits have an even width");
        }
        let mut n = n.clone();
        let scaling = vectorcraft_doc::Scaling {
            strokes: true,
            effects: Some(vectorcraft_effects::scale_effect),
            symbol_art_strokes: true,
            patterns: true,
            stretch_corners: true,
            ..Default::default()
        };
        vectorcraft_doc::pattern::place_art(&mut n, placed, scaling);
        let cut = if *cuts_fit { slices.cut(&n, instance) } else { None };
        let nodes = self.symbol_nodes.saturating_add(cut.as_ref().map_or(0, |_| slices.objects()));
        *cuts_fit &= cut.is_none() || nodes <= self.symbol_limit;
        if let Some(cut) = cut.filter(|_| *cuts_fit) {
            self.symbol_nodes = nodes;
            return cut;
        }
        n
    }

    /// The box round the `shown` parts that object `n` of a tile, placed by `placed`, reaches, in the
    /// space of `n`. `None` when it reaches none of them. What is in `n` between those parts does not
    /// show ([`Self::in_gap`], [`Self::past_limits`]). Brush art can reach any of them
    /// ([`Self::brushed`]).
    #[inline(never)]
    fn tile_page(&self, n: &Node, placed: Affine, shown: &[Rect]) -> Option<Rect> {
        let to_art = placed.inverse();
        let painted = self.painted_box(n).filter(|_| !self.brushed(n));
        let parts = shown.iter().map(|part| to_art.transform_rect_bbox(*part));
        parts.filter(|part| painted.is_none_or(|b| rects_share_area(b, *part))).reduce(|a, b| a.union(b))
    }

    /// Fill `clip` with pattern `name` as a [tiling pattern](Self::tiling), of which `shown` shows in
    /// opacity mask art. `false`, with nothing drawn, when it can't be written as one.
    #[inline(never)]
    fn pattern_fill(
        &mut self,
        s: &mut Surface,
        (clip, rule): ((&BezPath, &Path), krilla::paint::FillRule),
        (name, at): (&str, Affine),
        (opacity, mode): (f32, BlendMode),
        page: Rect,
        shown: Option<&[Rect]>,
    ) -> bool {
        let inks = self.overprinted_tiles((name, at), (opacity, mode));
        // Nested cells inherit the enclosing stream's initial state, which can still overprint.
        let overprint = match inks {
            Some(inks) => CellOverprint::Overprint(inks),
            None if self.tiles_overprint || self.tiles_knock_out => CellOverprint::KnockOut,
            None => CellOverprint::Inherit,
        };
        let outer_overprint = std::mem::replace(&mut self.tiles_overprint, inks.is_some());
        let outer_knock_out = std::mem::replace(&mut self.tiles_knock_out, matches!(overprint, CellOverprint::KnockOut));
        // In a cell that knocks out no gradient has inks of earlier art to cover.
        let outer_cover = self.gradients_cover.clone();
        if inks.is_none() {
            self.gradients_cover = None;
        }
        let paint = self.tiling(s, name, at, overprint, shown);
        self.gradients_cover = outer_cover;
        self.tiles_overprint = outer_overprint;
        self.tiles_knock_out = outer_knock_out;
        let Some(paint) = paint else { return false };
        // The PDF writer draws a translucent pattern's cell in an isolated group, in which nothing is
        // left to overprint: the opacity of an overprinting one is a mask around the fill.
        let masked = inks.is_some() && opacity < 1.0;
        let opacity = if masked {
            self.push_paint_opacity(s, page, opacity, true);
            1.0
        } else {
            opacity
        };
        if mode != BlendMode::Normal {
            s.push_blend_mode(blend(mode));
        }
        // Pattern art can be see-through.
        self.fill_path(s, clip, Fill { paint, opacity: norm(opacity), rule }, false, page);
        s.set_fill(None);
        if mode != BlendMode::Normal {
            s.pop();
        }
        if masked {
            s.pop();
        }
        true
    }

    /// Paint stroke `st` of the shape `bp` (`path`), whose geometric bounds `bounds` place its
    /// unplaced gradients.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stroke(
        &mut self,
        s: &mut Surface,
        (bp, source): (&BezPath, Option<&BezPath>),
        path: &Path,
        r: FillRule,
        st: &StrokeLayer,
        page: Rect,
        bounds: Rect,
        overprint: PaintOverprint,
        transform: Option<&Transform>,
    ) {
        // A transform that flattens the stroke draws nothing, whether or not all of it is written.
        if !self.unseen_art && transform.is_some_and(|t| crate::surface::affine(*t).determinant().abs() <= 0.0) {
            self.with_unseen(true, |ex| ex.stroke(s, (bp, source), path, r, st, page, bounds, overprint, transform));
            return;
        }
        if !stroke::is_plain(st) && self.brush_art(s, (bp, source), st, page, overprint, transform) {
            return;
        }
        let page = page_under(page, transform);
        overprint.draw_non_contour(self, s, &st.paint, (st.opacity, st.blend), |ex, s| {
            if let Some(transform) = transform {
                s.push_transform(transform);
            }
            ex.without_ink(
                s,
                &st.paint,
                |ex, ms, g| ex.stroke_fade(ms, (bp, path), r, (st, g), bounds, page),
                |ex, s, paint| {
                    let st = stroked_as(st, paint);
                    ex.stroke_path(s, (bp, path), r, (&*st, overprint), bounds, page);
                },
            );
            if transform.is_some() {
                s.pop();
            }
        });
    }

    /// Paint character stroke `st` of the glyphs `bp`, whose text space `text_xf` places, in a space
    /// enlarged to about the size the stroke is shown at ([`stroke::enlarged_for_writer`]), which
    /// [`Self::tile_placement`] gives: it includes `text_xf`. `bounds` places its unplaced gradients.
    /// False, with nothing painted, for a stroke that [`Self::stroke`] writes in text space.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn enlarged_stroke(
        &mut self,
        s: &mut Surface,
        bp: &BezPath,
        st: &StrokeLayer,
        page: Rect,
        bounds: Rect,
        overprint: PaintOverprint,
        text_xf: Affine,
    ) -> bool {
        let area = self.area_paint(&st.paint, false) && st.path_gradient().is_none();
        let placement = self.tile_placement;
        let Some((mut enlarged, region)) = stroke::enlarged_for_writer(bp, FillRule::NonZero, st, placement, area) else { return false };
        let back = Affine::scale(enlarged.scale.recip());
        let space = text_xf * back;
        // Whole periods bring a pattern near 0 in the enlarged space. One that is a tiling pattern in
        // text space and not there is written in text space.
        if let (Paint::Pattern { pattern, xf: own }, Paint::Pattern { xf, .. }) = (&st.paint, &mut enlarged.stroke.paint)
            && let Some(def) = self.doc.pattern(pattern)
        {
            *xf = self.near_tiling(ctm(s) * space, *xf, def.period());
            if super::paint::writes_tiling(def, *own) && !super::paint::writes_tiling(def, *xf) {
                return false;
            }
        }
        let (bp, st) = (&enlarged.path, &enlarged.stroke);
        let bounds = Affine::scale(enlarged.scale).transform_rect_bbox(bounds);
        let transform = xf(space);
        let Some(region) = region else {
            s.push_transform(&transform);
            let path = to_path(s, bp);
            s.pop();
            let Some(path) = path else { return false };
            self.tile_placement = placement * back;
            // A path enlarged by less than it is shown at is outlined larger by the rest.
            let scale = enlarged.scale * vectorcraft_doc::image_quad::max_stretch(self.tile_placement).max(1.0);
            stroke::with_enlarged_lobe_cutoff(scale, || {
                self.stroke(s, (bp, None), &path, FillRule::NonZero, st, page, bounds, overprint, Some(&transform));
            });
            self.tile_placement = placement;
            return true;
        };
        // The page in the enlarged space. A transform that draws nothing has none.
        let page = if space.determinant().abs() > 0.0 { space.inverse().transform_rect_bbox(page) } else { page };
        self.tile_placement = placement * back;
        overprint.draw_non_contour(self, s, &st.paint, (st.opacity, st.blend), |ex, s| {
            s.push_transform(&transform);
            ex.stroke_area(s, bp, FillRule::NonZero, st, bounds, overprint, page, Some(region));
            s.pop();
        });
        self.tile_placement = placement;
        true
    }

    /// Paint character stroke `st` of the glyphs `bp` (`path`) in text space, which `text_xf` places
    /// and [`Self::tile_placement`] includes. The inner lobes trimmed are those that the stroke loses
    /// at its own size, as on the canvas. `bounds` places its unplaced gradients.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_space_stroke(
        &mut self,
        s: &mut Surface,
        (bp, path): (&BezPath, &Path),
        st: &StrokeLayer,
        page: Rect,
        bounds: Rect,
        overprint: PaintOverprint,
        text_xf: Affine,
    ) {
        // A transform that flattens the type draws nothing, whether or not all of it is written.
        if !self.unseen_art && text_xf.determinant().abs() <= 0.0 {
            self.with_unseen(true, |ex| ex.text_space_stroke(s, (bp, path), st, page, bounds, overprint, text_xf));
            return;
        }
        let placement = self.tile_placement;
        let stretch = vectorcraft_doc::image_quad::max_stretch(placement).max(1.0);
        let transform = xf(text_xf);
        if !matches!(st.paint, Paint::Pattern { .. }) || !self.area_paint(&st.paint, false) {
            stroke::with_enlarged_lobe_cutoff(stretch, || {
                self.stroke(s, (bp, None), path, FillRule::NonZero, st, page, bounds, overprint, Some(&transform));
            });
            return;
        }
        // The strokes in the pattern's tiles are trimmed at the size they are placed at.
        let geometry = craft_geom::PathData::from_bezpath(bp);
        let region = stroke::with_enlarged_lobe_cutoff(stretch, || stroke::outline_region_placed(&geometry, FillRule::NonZero, st, placement));
        let page = if text_xf.determinant().abs() > 0.0 { text_xf.inverse().transform_rect_bbox(page) } else { page };
        overprint.draw_non_contour(self, s, &st.paint, (st.opacity, st.blend), |ex, s| {
            s.push_transform(&transform);
            ex.stroke_area(s, bp, FillRule::NonZero, st, bounds, overprint, page, Some(region));
            s.pop();
        });
    }

    /// Note that contour stroke `st` along `bp` is left out.
    fn contour_stroke_left_out(&mut self, s: &Surface, bp: &BezPath, st: &StrokeLayer) {
        if self.image_left_out.is_some() {
            if self.left_out_of_mask(s, bp.bounding_box().inflate(st.reach(), st.reach())) {
                self.warn("a contour stroke outline could not be written in an opacity mask");
            }
        } else if !self.unseen_art {
            self.warn("a contour stroke outline could not be written and was left out");
        }
    }

    /// Paint the area of stroke `st` along `bp`: `outlined`, when the caller has it.
    #[allow(clippy::too_many_arguments)]
    fn stroke_area(
        &mut self,
        s: &mut Surface,
        bp: &BezPath,
        rule: FillRule,
        st: &StrokeLayer,
        bounds: Rect,
        overprint: PaintOverprint,
        page: Rect,
        outlined: Option<craft_geom::PathData>,
    ) {
        // The area the stroke paints (dashes, caps, joins, profile, arrowheads, alignment), as
        // Outline Stroke makes it, painted with the pattern's tiles or the gradient's image (a
        // gradient along or across the stroke is written as slices below).
        let geometry = craft_geom::PathData::from_bezpath(bp);
        let contour = if let Paint::Gradient(g) = &st.paint
            && g.contour().is_some()
        {
            if super::paint::clear_contour(g, st.opacity) {
                return;
            }
            true
        } else {
            false
        };
        let region = if let Some(region) = outlined {
            region
        } else if contour {
            match stroke::contour_region_placed(&geometry, rule, st, self.tile_placement) {
                Ok(region) => region,
                Err(_) => {
                    self.contour_stroke_left_out(s, bp, st);
                    return;
                }
            }
        } else {
            stroke::outline_region_placed(&geometry, rule, st, self.tile_placement)
        };
        if region.is_empty() {
            return;
        }
        let region = region.to_bezpath();
        if let Some(clip) = to_path(s, &region) {
            let (area, bounds) = (region.bounding_box(), st.paint_bounds(bounds));
            let rule = krilla::paint::FillRule::NonZero;
            self.without_ink(
                s,
                &st.paint,
                |ex, ms, g| ex.fade(ms, g, bounds, area, false, page),
                |ex, s, paint| {
                    let style = (st.opacity, st.blend, overprint);
                    if !ex.area(s, (&clip, &region), rule, paint, style, bounds, area, false, page)
                        && let Some(paint) = ex.paint(s, paint, bounds)
                    {
                        ex.fill_path(s, (&region, &clip), Fill { paint, opacity: norm(st.opacity), rule }, true, page);
                        s.set_fill(None);
                    }
                },
            );
        } else if contour {
            self.contour_stroke_left_out(s, bp, st);
        } else {
            self.outline_past_limits(s, &region, 0.0, self.paint_shows(&st.paint, st.opacity).then_some(page));
        }
    }

    fn stroke_path(
        &mut self,
        s: &mut Surface,
        (bp, path): (&BezPath, &Path),
        r: FillRule,
        (st, overprint): (&StrokeLayer, PaintOverprint),
        bounds: Rect,
        page: Rect,
    ) {
        let path_gradient = st.path_gradient();
        if self.area_paint(&st.paint, false) && path_gradient.is_none() {
            self.stroke_area(s, bp, r, st, bounds, overprint, page, None);
            return;
        }
        // A gradient without stops draws nothing.
        if matches!(st.paint, Paint::None) || path_gradient.is_some_and(|g| g.gradient.stops.is_empty()) {
            return;
        }
        let w = stroke::for_writer_placed(bp, r, st, self.tile_placement);
        let reach = w.reach(st, bp.control_box());
        let shown = self.paint_shows(&st.paint, st.opacity).then_some(page);
        // A stroke whose width, caps or miter spikes reach beyond [`MAX_COORD`] is left out, before
        // its paint notes an ink. Opacity mask art notes it only where it shows.
        if !writable(s, Affine::IDENTITY, reach.inflate(1.0, 1.0)) {
            if self.image_left_out.is_some() {
                self.past_limits(s, reach, shown);
            } else if !self.unseen_art {
                self.warn("strokes that reach past PDF's number limits are left out");
            }
            return;
        }
        // The PDF writer leaves out a path without a width and a height.
        let b = bp.control_box();
        let all_dots = b.x0 as f32 == b.x1 as f32 && b.y0 as f32 == b.y1 as f32;
        let w = w.with_dots(bp, st, all_dots);
        // The line and its separate arrowheads overlap: they take the stroke opacity once, as a group.
        let grouped = matches!(&w.shape, WrittenShape::Fill(outlines) if outlines.len() > 1) && path_gradient.is_none() && st.opacity < 1.0;
        // Slices convert their own pieces of the gradient ([`Self::stroke_slices`]).
        let sliced = matches!(&w.shape, WrittenShape::Fill(_)) && path_gradient.is_some();
        let paint = if sliced { None } else { self.stroke_paint(s, st, bounds, grouped) };
        if !sliced && paint.is_none() {
            self.paint_past_limits(s, &st.paint, reach, shown);
            return;
        }
        let overprints = self.overprints_on(s, st.blend);
        let mut pushes = 0;
        if st.blend != BlendMode::Normal {
            s.push_blend_mode(blend(st.blend));
            pushes += 1;
        }
        match w.side {
            Some(StrokeAlign::Inside) => {
                self.push_clip(s, (bp, path), rule(r), page);
                pushes += 1;
            }
            Some(StrokeAlign::Outside) => {
                // Clip to everything outside the path, in a frame around all the stroke reaches
                // (miter spikes included). Type's bounds leave out an underline under trailing
                // spaces.
                let reach = w.reach(st, bounds.union(bp.bounding_box()));
                let stretch = max_stretch(self.tile_placement);
                let (outside, exact) = stroke::outside_clip(bp, r, reach.inflate(1.0, 1.0), stretch);
                if !exact {
                    self.warn(stroke::OUTSIDE_CLIP_INEXACT);
                }
                if let Some(p) = to_path(s, &outside) {
                    self.push_clip(s, (&outside, &p), krilla::paint::FillRule::EvenOdd, page);
                    pushes += 1;
                }
            }
            _ => {}
        }
        match (&w.shape, path_gradient, paint) {
            (WrittenShape::Stroke { width }, _, Some(paint)) => {
                let dash = st.dash.as_ref().filter(|d| d.is_drawn()).map(|d| {
                    let mut pat: Vec<f32> = d.pattern.iter().map(|v| *v as f32).collect();
                    if pat.len() % 2 == 1 {
                        pat.extend(pat.clone());
                    }
                    // An offset beyond [`MAX_COORD`] is written as its remainder after whole
                    // periods of the pattern.
                    let period: f64 = pat.iter().copied().map(f64::from).sum();
                    let offset = if in_range(&[d.offset]) { d.offset } else { d.offset.rem_euclid(period) };
                    StrokeDash { array: pat, offset: if offset.is_finite() { offset as f32 } else { 0.0 } }
                });
                let written = Stroke {
                    paint,
                    width: *width as f32,
                    miter_limit: st.miter_limit.max(1.0) as f32,
                    line_cap: match st.cap {
                        LineCap::Butt => krilla::paint::LineCap::Butt,
                        LineCap::Round => krilla::paint::LineCap::Round,
                        LineCap::Square => krilla::paint::LineCap::Square,
                    },
                    line_join: match st.join {
                        LineJoin::Miter => krilla::paint::LineJoin::Miter,
                        LineJoin::Round => krilla::paint::LineJoin::Round,
                        LineJoin::Bevel => krilla::paint::LineJoin::Bevel,
                    },
                    opacity: norm(st.opacity),
                    dash,
                };
                self.draw_stroke(s, (bp, path), written, opaque_paint(&st.paint), page);
            }
            (WrittenShape::Fill(outlines), Some(g), _) => self.stroke_slices(s, (bp, r), (st, g), outlines, page, overprints),
            (WrittenShape::Fill(outlines), None, Some(paint)) => {
                if grouped {
                    self.push_paint_opacity(s, page, st.opacity, overprints);
                    pushes += 1;
                } else if outlines.len() > 1 {
                    pushes += self.push_whole(s, page, self.in_overprint());
                }
                let opacity = if grouped { NormalizedF32::ONE } else { norm(st.opacity) };
                let fill = Fill { paint, opacity, rule: krilla::paint::FillRule::NonZero };
                for outline in outlines {
                    if let Some(p) = self.art_path(s, outline, 0.0, shown) {
                        self.fill_path(s, (outline, &p), fill.clone(), opaque_paint(&st.paint), page);
                    }
                }
                s.set_fill(None);
            }
            (_, _, None) => {}
        }
        for _ in 0..pushes {
            s.pop();
        }
    }

    /// The paint of stroke `st`, whose unplaced gradient `bounds` places. One drawn `grouped`, in a group of
    /// the stroke's opacity, knocks out where it is a gradient, with a warning.
    fn stroke_paint(&mut self, s: &Surface, st: &StrokeLayer, bounds: Rect, grouped: bool) -> Option<krilla::paint::Paint> {
        let (outer_colors, outer_overprint) = (self.shown_colors, self.tiles_overprint);
        if grouped && matches!(&st.paint, Paint::Gradient(_)) {
            self.gradient_overprint(true, false);
        }
        // The slices of a gradient along or across the stroke meet at colors that are no ink's.
        self.shown_colors |= st.path_gradient().is_some();
        let paint = self.paint(s, &st.paint, st.paint_bounds(bounds));
        (self.shown_colors, self.tiles_overprint) = (outer_colors, outer_overprint);
        paint
    }

    /// Fill the slices `ws` of a gradient along or across a stroke below 100% opacity (`translucent`) or not,
    /// inside the current clip: in the process inks `inks` of the whole gradient where it overprints, in the
    /// inks `spots` of one with a spot ink, and otherwise in the inks of each slice. `shown` is as in
    /// [`Self::art_path`].
    fn gradient_slices(
        &mut self,
        s: &mut Surface,
        ws: &stroke::WrittenSlices,
        (inks, mut spots, translucent): (Option<[bool; 4]>, Option<SliceSpots>, bool),
        page: Rect,
        shown: Option<Rect>,
    ) {
        let outer = std::mem::replace(&mut self.shown_colors, true);
        self.slice_inks = inks.unwrap_or_default();
        for ((shape, slice), span) in ws.slices.iter().zip(&ws.spans) {
            let b = shape.bounding_box();
            let Some(p) = self.art_path(s, shape, 0.0, shown) else { continue };
            let outer_overprint = self.tiles_overprint;
            let stops = spots.as_mut().and_then(|spots| self.slice_stops(spots, *span));
            self.slice_overprint(slice, inks.is_none() && stops.is_none(), translucent);
            let paint = match stops {
                Some(stops) => self.slice_shading(s, slice, stops),
                None => self.paint(s, slice, b),
            };
            if let Some(paint) = paint {
                let fill = Fill { paint, opacity: NormalizedF32::ONE, rule: krilla::paint::FillRule::NonZero };
                self.fill_path(s, (shape, &p), fill, opaque_paint(slice), page);
            } else {
                self.paint_past_limits(s, slice, b, shown);
            }
            self.tiles_overprint = outer_overprint;
        }
        self.slice_inks = [false; 4];
        self.shown_colors = outer;
        s.set_fill(None);
    }

    /// Whether `slice`, drawn next, overprints, with a warning when it knocks out: `fallback` is whether it
    /// is written in inks of its own.
    fn slice_overprint(&mut self, slice: &Paint, fallback: bool, translucent: bool) {
        let process = fallback && !self.slice_prints_spot(slice);
        let every_ink = process && !translucent && self.keeps_inks_below() && self.slice_prints_every_process_ink(slice);
        if every_ink || (fallback && Self::slice_is_transparent(slice)) {
            self.tiles_overprint = false;
        }
        self.gradient_overprint(translucent, !translucent && process);
    }

    /// Whether a paint in blend mode `mode`, drawn next, overprints what is below it: it is in a form or
    /// a pattern cell marked to overprint and has no blend mode of its own, nor one of a fill or stroke around
    /// it. The mode of its object blends what the overprint gives. Ask before opening its blend mode or clip.
    pub(super) fn overprints_on(&self, s: &Surface, mode: BlendMode) -> bool {
        let blends = s.compositing().blends && self.overprint_blends;
        self.overprint && self.tiles_overprint && mode == BlendMode::Normal && !blends
    }

    /// Whether what is drawn next is in a form or a pattern cell marked to overprint, in a file with inks to keep.
    fn in_overprint(&self) -> bool {
        self.overprint && self.tiles_overprint && !self.plain_rgb
    }

    /// Open a group for a fill or stroke that is drawn next in several pieces, so that they take its blend
    /// mode, or that of its object, once. With `keeps_below`, the inks below stay in the group, which then
    /// does not isolate; a mask over `page` makes it a group. Returns how many were opened: none where
    /// nothing blends, where a group is open in the blend mode already, or in a file that can't hold groups.
    fn push_whole(&mut self, s: &mut Surface, page: Rect, keeps_below: bool) -> usize {
        if !s.compositing().blends || !self.holds_groups() {
            return 0;
        }
        if keeps_below && covers(s, page) {
            self.push_constant_mask(s, page, 1.0);
        } else {
            if keeps_below && !self.unseen_art {
                self.warn(BLEND_KNOCKS_OUT);
            }
            s.push_isolated();
        }
        1
    }

    /// Open opacity for a paint that can use a mask over `page` when it overprints.
    pub(super) fn push_paint_opacity(&mut self, s: &mut Surface, page: Rect, opacity: f32, overprints: bool) -> bool {
        self.push_paint_opacity_with_mask(s, Some(page), opacity, overprints)
    }

    /// Open opacity until [`Surface::pop`], using a mask if the paint overprints, supplies a mask area,
    /// and the file can hold the mask. Otherwise use an isolated group, which knocks out what is below
    /// it (ISO 32000-1, 11.4.5). Returns whether it uses a mask.
    fn push_paint_opacity_with_mask(&mut self, s: &mut Surface, mask_area: Option<Rect>, opacity: f32, overprints: bool) -> bool {
        if overprints
            && self.holds_groups()
            && let Some(page) = mask_area.filter(|page| covers(s, *page))
        {
            self.push_constant_mask(s, page, opacity);
            true
        } else {
            if overprints && !self.unseen_art {
                self.warn(OPACITY_KNOCKS_OUT);
            }
            s.push_opacity(norm(opacity));
            false
        }
    }

    /// Open a mask of `opacity` over `page` ([`constant_mask`]) and note it for the page's group.
    fn push_constant_mask(&mut self, s: &mut Surface, page: Rect, opacity: f32) {
        let mask = constant_mask(s, page, opacity);
        s.push_mask(mask);
        self.masked = true;
    }

    /// Draw stroke `st` of `bp`, whose gradient `g` runs along or across it: slices clipped to its
    /// `outlines`, under the stroke's opacity as a group. Where a gradient of process colors overprints,
    /// every slice is written in the inks of the whole gradient ([`Self::slice_inks`]), and so is every
    /// slice of one with a spot ink ([`Self::slice_spots`]). When one color space can't hold those, each
    /// slice is written in the inks of its own piece, and one without a spot ink is in process colors and
    /// knocks out the process inks below it, with a warning. `overprints` is whether the stroke
    /// overprints ([`Self::overprints_on`]).
    fn stroke_slices(
        &mut self,
        s: &mut Surface,
        (bp, r): (&BezPath, FillRule),
        (st, g): (&StrokeLayer, &vectorcraft_color::GradientPaint),
        outlines: &[BezPath],
        page: Rect,
        overprints: bool,
    ) {
        let translucent = st.opacity < 1.0;
        let shown = self.paint_shows(&st.paint, st.opacity).then_some(page);
        let overprinted = if translucent { None } else { self.overprinted_inks(g) };
        let (mut inks, slices) = if let Some((inks, ramp)) = overprinted {
            let adjusted;
            let st = match ramp {
                Cow::Borrowed(_) => st,
                Cow::Owned(g) => {
                    adjusted = StrokeLayer { paint: Paint::Gradient(Box::new(g)), ..st.clone() };
                    &adjusted
                }
            };
            (Some(inks), stroke::written_slices_in_inks(bp, r, st, outlines, self.tile_placement))
        } else {
            (None, stroke::written_slices_placed(bp, r, st, outlines, self.tile_placement))
        };
        if let Some(ws) = slices
            && let Some(clip) = self.art_path(s, &ws.clip, 0.0, shown)
        {
            self.warn("gradients along or across strokes are exported as slices of linear gradients");
            self.warn_registration(&g.gradient);
            self.warn_straightened(ws.straightened);
            self.warn_simplified(ws.simplified);
            if let Some(inks) = &mut inks {
                self.union_slice_inks(inks, &ws.slices);
            }
            let mut spots = if inks.is_none() { self.slice_spots(&g.gradient) } else { None };
            let mut masked = false;
            if translucent {
                let mask_area = opaque_paint(&st.paint).then_some(page);
                masked = self.push_paint_opacity_with_mask(s, mask_area, st.opacity, overprints);
            }
            let several = ws.slices.len() > 1;
            let mut pushes = if several { self.push_whole(s, page, self.in_overprint()) } else { 0 };
            self.push_clip(s, (&ws.clip, &clip), krilla::paint::FillRule::NonZero, page);
            // Opaque slices overlap and would add their inks there, unless they share one color space.
            let one_space = inks.is_some() || spots.as_ref().is_some_and(SliceSpots::share_a_space);
            let opaque = overprints && !translucent && !one_space && self.holds_groups() && opaque_paint(&st.paint);
            let different_inks = several
                && !masked
                && opaque
                && (spots.as_mut().is_some_and(|spots| self.parts_differ(spots, &ws.spans)) || self.slices_differ_in_inks(&ws.slices));
            if several && (masked || different_inks) {
                s.push_group(krilla::blend::GroupOptions { isolated: false, knockout: true });
                self.masked = true;
                pushes += 1;
            }
            self.gradient_slices(s, &ws, (inks, spots, translucent), page, shown);
            for _ in 0..pushes {
                s.pop();
            }
            s.pop();
            if translucent {
                s.pop();
            }
        }
    }

    /// Whether a stop of `slice` prints a spot ink ([`Self::prints_spot`]). A slice between two stops
    /// has the mixed color of its ends, which is not linked to their swatches.
    fn slice_prints_spot(&self, slice: &Paint) -> bool {
        matches!(slice, Paint::Gradient(g) if self.prints_spot(&g.gradient))
    }

    /// Whether the stops of `slice` put down all four process inks between them, which leaves no process
    /// ink below it to keep.
    fn slice_prints_every_process_ink(&mut self, slice: &Paint) -> bool {
        let Paint::Gradient(g) = slice else { return false };
        let colors = g.gradient.stops.iter().zip(g.gradient.drawn_stops()).filter_map(|(s, draws)| draws.then_some(s.color));
        self.process_inks(colors) == Some([true; 4])
    }

    /// Returns whether every stop in the slice is fully transparent.
    fn slice_is_transparent(slice: &Paint) -> bool {
        matches!(slice, Paint::Gradient(g) if g.gradient.stops.iter().all(|s| s.opacity <= 0.0))
    }

    /// Add to `inks` the process inks of the `slices` of an overprinting gradient: the ends of a slice
    /// can convert to inks the gradient's own stops do not use.
    fn union_slice_inks(&mut self, inks: &mut [bool; 4], slices: &[(BezPath, Paint)]) {
        for (_, slice) in slices {
            let Paint::Gradient(g) = slice else { continue };
            let colors = g.gradient.stops.iter().zip(g.gradient.drawn_stops()).filter_map(|(s, draws)| draws.then_some(s.color));
            if let Some(slice_inks) = self.process_inks(colors) {
                for (ink, used) in inks.iter_mut().zip(slice_inks) {
                    *ink |= used;
                }
            }
        }
    }

    /// Paint stroke `st` of the shape `bp` with its brush art (the stroke's opacity and blend mode
    /// over all of it). False when it has no known brush.
    fn brush_art(
        &mut self,
        s: &mut Surface,
        (bp, source): (&BezPath, Option<&BezPath>),
        st: &StrokeLayer,
        page: Rect,
        overprint: PaintOverprint,
        transform: Option<&Transform>,
    ) -> bool {
        let doc = self.doc;
        let Some(b) = self.brushes.stroke(doc, st) else { return false };
        let unseen = self.unseen_art || st.opacity <= 0.0;
        let effects = |pieces| {
            if unseen { self.brush_effects.measure(doc, pieces) } else { self.brush_effects.bake(doc, pieces) }
        };
        let mut budget = vectorcraft_brush::BrushSymbolBudget::new(&mut self.symbol_nodes, self.symbol_limit);
        budget.effects = Some(&effects);
        // Brush colors converted here convert once, from the paint the stroke was given.
        let given = self.brush_colors.and(st.plate_source.as_deref()).map(|p| StrokeLayer { paint: p.clone(), ..st.clone() });
        let drawn = given.as_ref().unwrap_or(st);
        let (mut art, blend_mode) =
            vectorcraft_effects::drawn_brush_pieces(doc, &b, bp, drawn, self.brush_plate, (self.mounted_origin, source), &mut budget);
        let left_out = budget.left_out;
        if let Some(colors) = self.brush_colors {
            art.iter_mut().for_each(|piece| colors.convert(piece));
        }
        let paint = art_overprint_paint(st, &mut |p| self.discards_white(p), |white| vectorcraft_brush::has_ink(doc, &art, white));
        let brush_overprints = self.overprints(st.overprint, &paint);
        overprint.draw(self, s, &paint, blend_mode, |ex, s| {
            let mut pushes = 0;
            // On a plate and where overprints print simulated, the paints of the art darken one by one.
            let darkens = (ex.brush_plate.is_some() && st.overprint || st.darkened) && blend_mode == BlendMode::Normal;
            let overprints = st.opacity < 1.0 && !darkens && ex.overprints_on(s, blend_mode);
            // In a mask each paint of the art overprints the ones below it, as in an opaque stroke. The mask is
            // a rectangle over `page`, which is in the space `transform` places the stroke in.
            let masked = overprints && ex.holds_groups() && covers(s, page) && !ex.pieces_blend(&art);
            if masked {
                ex.push_constant_mask(s, page, st.opacity);
                pushes += 1;
            } else if overprints && !unseen {
                ex.warn(OPACITY_KNOCKS_OUT);
            }
            if let Some(transform) = transform {
                s.push_transform(transform);
                pushes += 1;
            }
            let page = page_under(page, transform);
            if blend_mode != BlendMode::Normal {
                s.push_blend_mode(blend(blend_mode));
                pushes += 1;
            }
            let (outer_group, outer_cover) = (ex.gradients_in_group, ex.gradients_cover.clone());
            let covered = if ex.keeps_inks_below() { ex.gradient_covers_pieces(&art) } else { None };
            ex.cover_spots(covered);
            let outer_brush = std::mem::replace(&mut ex.brush_overprints, brush_overprints);
            ex.gradients_in_group |= masked;
            if st.opacity < 1.0 && !masked {
                if darkens && covers(s, page) {
                    // The individual brush paints blend with what is below the stroke.
                    ex.push_constant_mask(s, page, st.opacity);
                } else {
                    if darkens && !unseen {
                        ex.warn(OPACITY_KNOCKS_OUT);
                    }
                    s.push_opacity(norm(st.opacity));
                    ex.gradients_in_group = true;
                }
                pushes += 1;
            }
            // A Darken that stands for the overprint applies to each paint of the art too.
            if !darkens && blend_mode == st.blend && s.compositing().blends && !art.is_empty() {
                // Art that blends would blend with the art below in a group that keeps the inks there.
                let keeps_below = ex.in_overprint() && !ex.pieces_blend(&art);
                pushes += ex.push_whole(s, page, keeps_below);
            }
            let tagging = std::mem::take(&mut ex.tagging);
            // The brush art of a clear stroke shows nothing.
            ex.with_unseen(st.opacity <= 0.0, |ex| {
                if left_out {
                    ex.note_symbol_art_left_out("some brush artwork was left out because it exceeded an export limit");
                }
                let can_split = !s.compositing().knocks_out;
                ex.stream_objects(s, art.len(), can_split, |ex, s, i| ex.node(s, &art[i], page, false));
            });
            (ex.gradients_in_group, ex.gradients_cover) = (outer_group, outer_cover);
            ex.brush_overprints = outer_brush;
            ex.tagging = tagging;
            ex.tagging.spell_out();
            for _ in 0..pushes {
                s.pop();
            }
        });
        true
    }

    /// Open blend mode `mode`, a clip to the area `clip` and opacity `opacity` for what is drawn next.
    /// `whole` is given for a paint in several pieces: at full opacity they are in a group around the clip,
    /// with the inks below or not ([`Self::push_whole`]). The mask that a long clip is written as is a group
    /// that does not isolate. Returns how many were opened.
    #[inline(never)]
    fn clip_area(
        &mut self,
        s: &mut Surface,
        (clip, rule): ((&BezPath, &Path), krilla::paint::FillRule),
        (opacity, mode): (f32, BlendMode),
        whole: Option<bool>,
        page: Rect,
    ) -> usize {
        let mut pushes = 1;
        if mode != BlendMode::Normal {
            s.push_blend_mode(blend(mode));
            pushes += 1;
        }
        if let Some(keeps_below) = whole.filter(|_| opacity >= 1.0) {
            pushes += self.push_whole(s, page, keeps_below);
        }
        self.push_clip(s, clip, rule, page);
        if opacity < 1.0 {
            s.push_opacity(norm(opacity));
            pushes += 1;
        }
        pushes
    }
}

/// What `page` shows, in the space of art that `transform` places. A transform that draws nothing has no such
/// space.
fn page_under(page: Rect, transform: Option<&Transform>) -> Rect {
    let placed = transform.map(|t| crate::surface::affine(*t)).filter(|t| t.determinant().abs() > 0.0);
    placed.map_or(page, |t| t.inverse().transform_rect_bbox(page))
}

/// How often [`ink_mixed_mesh`] halves the patches of a mesh.
const INK_HALVINGS: usize = 3;
/// The most patches [`ink_mixed_mesh`] makes.
const MAX_INK_PATCHES: u64 = 4096;

/// `m` with its patches cut into smaller ones whose corners hold the mixed inks, for a file that
/// mixes the corner colors in RGB where the canvas mixes CMYK ones in their inks. `None` for a
/// mesh of other colors or of one color, and for one of too many patches to cut.
fn ink_mixed_mesh(m: &vectorcraft_doc::live::GradientMesh) -> Option<vectorcraft_doc::live::GradientMesh> {
    let cmyk = m.points.iter().all(|p| matches!(p.color, vectorcraft_color::Color::Cmyk { .. }));
    if !cmyk || m.points.windows(2).all(|w| w[0].color == w[1].color) {
        return None;
    }
    let mut fine = None;
    for _ in 0..INK_HALVINGS {
        let from = fine.as_ref().unwrap_or(m);
        if u64::from(from.rows) * u64::from(from.cols) * 4 > MAX_INK_PATCHES {
            break;
        }
        let mut cut = from.clone();
        for r in (0..from.rows as usize).rev() {
            cut.insert_row(r, 0.5);
        }
        for c in (0..from.cols as usize).rev() {
            cut.insert_col(c, 0.5);
        }
        fine = Some(cut);
    }
    fine
}

/// What an object is drawn in, of the groups [`transparency`] opens: no isolated group, one around all
/// of it, or one its children are to open.
enum Isolation {
    None,
    Node,
    Children,
}

/// Opens the blend mode and transparency group for `n` in the document of `symbols`
/// (`whole`: the group it can need at full opacity too, `knockout` when its children knock each
/// other out). Returns the number of pushes and where isolation applies. The knockout group of an
/// unclipped group's elements is its isolated group too.
/// An opaque knockout group in Normal mode that does not isolate opens no group: its elements are
/// drawn on the art below it, in a knockout group without `/I` when there are several.
#[inline(never)]
fn transparency(s: &mut Surface, symbols: &SymbolBoxes, n: &Node, page: Rect, whole: Whole, knockout: bool) -> (usize, Isolation) {
    let mut pushes = 0;
    if n.blend != BlendMode::Normal {
        s.push_blend_mode(blend(n.blend));
        pushes += 1;
    }
    let mut isolation = Isolation::None;
    if n.opacity < 1.0 || whole != Whole::No {
        if (whole == Whole::Open || (!n.isolate && n.blends_through_in(symbols))) && covers(s, page) {
            // Not isolated: blending inside reaches the art below the group. The writer's own group
            // with neither attribute is a plain form, whose parts each take the blend mode.
            let alpha = constant_mask(s, page, n.opacity);
            s.push_mask(alpha);
            pushes += 1;
        } else if n.opacity < 1.0 {
            s.push_opacity(norm(n.opacity));
            pushes += 1;
            isolation = Isolation::Node;
        } else if knockout && !n.isolate && n.blend == BlendMode::Normal {
            // A knockout group that does not isolate: its elements start from the art below it.
        } else if knockout && matches!(n.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. }) {
            isolation = Isolation::Children;
        } else {
            s.push_isolated();
            pushes += 1;
            isolation = Isolation::Node;
        }
    }
    (pushes, isolation)
}

/// Fill `fl` with `paint`, which is its own or a solid color in its place ([`Exporter::without_ink`]).
fn filled_as<'f>(fl: &'f FillLayer, paint: &Paint) -> Cow<'f, FillLayer> {
    if std::ptr::eq(paint, &fl.paint) {
        return Cow::Borrowed(fl);
    }
    Cow::Owned(FillLayer { paint: paint.clone(), mesh_source: None, ..fl.clone() })
}

/// [`filled_as`] for stroke `st`.
fn stroked_as<'s>(st: &'s StrokeLayer, paint: &Paint) -> Cow<'s, StrokeLayer> {
    if std::ptr::eq(paint, &st.paint) {
        return Cow::Borrowed(st);
    }
    Cow::Owned(StrokeLayer { paint: paint.clone(), ..st.clone() })
}

/// Write `path`, filled under `r`, without painting it ([`crate::unpainted`]).
fn unpainted_path(s: &mut Surface, path: &BezPath, r: FillRule) {
    let Some(clip) = to_path(s, &crate::unpainted::written(path)) else { return };
    s.push_clip_path(&clip, &rule(r));
    s.push_clip_path(&clip, &rule(r));
    s.pop();
    s.pop();
}

/// The warning for overprinting paint in a fill, stroke, object or brush art that is written as an isolated group.
pub(crate) const OPACITY_KNOCKS_OUT: &str = concat!(
    "some overprinting paint in see-through or blending fills, strokes, objects and groups knocks out what is below it: ",
    "it is in brush art that blends, isolates blending or holds too many objects to check, ",
    "its gradient along or across a stroke has translucent colors, or the file can't hold transparency or a mask over the page"
);

/// The warning for an overprinting paint in several pieces whose blend mode is on an isolated group.
const BLEND_KNOCKS_OUT: &str =
    "some overprinting fills and strokes with a blend mode knock out what is below them: the file can't hold a mask over the page";

/// The warning for a knockout group whose elements are too many to draw through soft masks: it is
/// written as a PDF knockout group, where an element knocks out all of the area it paints.
pub(crate) const KNOCKOUT_SHAPES: &str = "knockout groups with too many overlapping translucent elements are written as PDF knockout groups: \
     their translucent elements knock out what they cover fully";

/// The most objects the soft masks of one knockout group's elements draw between them, those of the
/// knockout groups inside the art they draw included: each mask draws the elements above its own
/// element that overlap it.
pub(crate) const MAX_KNOCKOUT_MASK_OBJECTS: usize = 1 << 16;

/// The most elements of one knockout group drawn through soft masks: finding the elements that
/// overlap compares every pair.
pub(crate) const MAX_MASKED_ELEMENTS: usize = 2048;

/// The warning for a knockout group in which a soft mask would draw an element with a brushed
/// stroke: it is written as a PDF knockout group, where an element knocks out all of the area it
/// paints.
pub(crate) const KNOCKOUT_BRUSHES: &str = "knockout groups with brushed strokes over other translucent elements are written as PDF knockout groups: \
     their translucent elements knock out what they cover fully";

/// The warning for a knockout group in a filled clipping path whose elements would need soft masks that
/// can't be made ([`KNOCKOUT_BRUSHES`], [`KNOCKOUT_SHAPES`]): the fill is written below the group.
pub(crate) const KNOCKOUT_FILL: &str = "fills of clipping paths whose knockout groups need soft masks with brushed strokes or too many objects are \
     written below the groups: they show through translucent elements";

/// The warning for a knockout group with a partly transparent element whose mask over the elements
/// below it hides all that its knockout shape covers ([`KnockoutShape::level`]).
pub(crate) const KNOCKOUT_HIDES: &str = "partly transparent elements of knockout groups that blend, overprint or have brushed strokes or too many objects in \
     their opacity masks hide too much of the elements below them";

/// The warning for a hidden sublayer of a knockout layer that, turned on in a reader, does not knock out
/// what it does in the document, or is not knocked out as it is there
/// ([`Exporter::hidden_layers_knock_out`]).
pub(crate) const KNOCKOUT_HIDDEN: &str = "hidden sublayers of knockout layers are written without their knockout: turned on in a PDF reader, \
     translucent and blending art shows the art below it";

/// The warning for hidden sublayers written inside a PDF transparency group.
pub(crate) const KNOCKOUT_ONE_LAYER: &str = "some hidden sublayers of knockout layers are written inside a PDF transparency group: opening the PDF \
     does not keep them as layers of their own";

/// The warning for hidden layers in a knockout group that are written without a soft mask of the elements
/// above them, which has too much to draw or would draw a brushed stroke ([`Exporter::mask_unshown`]).
pub(crate) const KNOCKOUT_UNSHOWN: &str = "hidden layers in knockout groups under elements with brushed strokes, or with too many objects or too \
     detailed patterns to mask, are not knocked out: when a reader shows them, they show through translucent elements above them";

/// The warning for pieces of a mesh-warped image that are drawn without soft masks because too many
/// others overlap them ([`PieceBoxes::above`]).
pub(crate) const KNOCKOUT_WARP_PIECES: &str = "pieces of warped images with too many overlapping neighbors to mask can show the pieces below them";

/// The soft masks of a knockout group's elements ([`Exporter::element_masks`]).
struct ElementMasks {
    /// The mask each element is drawn through, if it needs one.
    masks: Vec<Option<krilla::mask::Mask>>,
    /// What the pattern tiles of each element hold in a mask of one below it; nothing for one in no mask.
    tiled: Vec<Tiled>,
    /// The mask each hidden layer among the elements is drawn through.
    hidden: HiddenMasks,
}

/// The room for art in knockout masks before some are made ([`Exporter::mask_room`]).
struct MaskRoom {
    /// [`Exporter::mask_counter`].
    symbol_nodes: u64,
    /// What [`Exporter::mask_tiles`] has left.
    tiles: usize,
    /// [`Exporter::nested_mask_tiles`].
    nested: usize,
    /// The shared opacity masks that are not drawn yet.
    undrawn: Vec<MaskId>,
}

/// What the knockout masks of art that the page does not show may hold, counted apart from the masks of
/// visible art so that these stay the same with and without them ([`Exporter::mask_unshown`]).
#[derive(Default)]
pub(super) struct UnshownMaskRoom {
    /// As [`Exporter::mask_objects`].
    objects: usize,
    /// As [`Exporter::mask_symbol_nodes`].
    symbol_nodes: u64,
    /// As [`Exporter::mask_tile_work`].
    tiles: vectorcraft_effects::TileWork,
    /// As [`Exporter::nested_mask_tiles`].
    nested_tiles: usize,
}

/// The knockout shapes of a knockout group's elements as its masks draw them.
struct HeldShapes<'a> {
    plan: MaskPlan<'a>,
    /// The shape of each element that a mask holds, with the objects in the opacity mask it is drawn with.
    shapes: Vec<Option<(KnockoutShape<'a>, usize)>>,
    /// The PDF layers each element is in, its own included ([`Exporter::layers_with_own`]).
    layers: Vec<Vec<usize>>,
    /// Whether a mask hides more below one of them than the element does ([`KNOCKOUT_HIDES`]).
    hides: bool,
}

impl<'a> HeldShapes<'a> {
    /// Hold the shape of element `j` for a mask → how many objects its opacity mask adds to that mask.
    fn hold(&mut self, search: &mut BrushSearch, j: usize) -> usize {
        if let Some((_, objects)) = self.shapes[j] {
            return objects;
        }
        let elements = self.plan.elements;
        let (node, measured) = &elements[j];
        let whole = KnockoutShape { node, measured, level: 0, mask: None, layers: &[] };
        let shown = if self.plan.mixes(j) { None } else { whole.shown(search) };
        self.hides |= shown.is_none() && node.opacity > 0.0 && !shape_is_coverage(node, &|_| false);
        let shape = shown.unwrap_or(whole);
        let objects = shape.mask.map_or(0, |m| m.art.count_with_masks());
        self.shapes[j] = Some((shape, objects));
        objects
    }

    /// Hold the shape of element `j` for a mask → how many objects its copy there holds in all.
    fn objects_of(&mut self, search: &mut BrushSearch, j: usize) -> usize {
        self.plan.counts[j].saturating_add(self.hold(search, j))
    }

    /// The shapes of the elements `above`, which are all held, for a mask of art in the PDF layers `below`.
    fn shapes_of(&self, above: &[usize], below: &[usize]) -> Vec<KnockoutShape<'_>> {
        let shape = |&j: &usize| self.shapes[j].map(|(shape, _)| KnockoutShape { layers: layers_past(below, &self.layers[j]), ..shape });
        above.iter().filter_map(shape).collect()
    }
}

/// What the pattern tiles of an element hold.
#[derive(Clone, Copy, Debug, Default)]
struct Tiled {
    /// Those of its art and opacity masks.
    art: usize,
    /// Those in the knockout masks of the knockout groups in it.
    masks: usize,
}

impl Tiled {
    /// The larger of each part of `self` and `other`.
    fn max(self, other: Self) -> Self {
        Self { art: self.art.max(other.art), masks: self.masks.max(other.masks) }
    }
}

/// Take `count` of what `work` has left, or all of it, for later → how much that was.
fn keep_back(work: &mut vectorcraft_effects::TileWork, count: usize) -> usize {
    let left = work.left();
    let kept = count.min(left);
    work.give_back(left - kept);
    kept
}

/// What the soft masks of a knockout group's elements hold ([`knockout_masks`]).
struct MaskedElements<'a> {
    /// For each element, the indices of the elements above it that its mask holds.
    above: Vec<Vec<usize>>,
    plan: MaskPlan<'a>,
    /// How many objects the copies of the elements in the masks hold ([`MaskPlan::counts`]).
    objects: usize,
}

/// What decides which elements of a knockout group the mask of art below them holds.
struct MaskPlan<'a> {
    elements: &'a [(&'a Node, Measured)],
    /// The box of each element's knockout shape ([`shape_box`]).
    boxes: Vec<Option<Rect>>,
    /// How many objects a copy of each element in a mask holds. An element's own opacity mask
    /// counts only where it defines the knockout shape: [`HeldShapes::hold`] gives the ones
    /// that [`KnockoutShape::mask`] draws.
    counts: Vec<usize>,
    /// Whether each element can blend with or overprint what is below it, once it was looked through for a
    /// mask, or the warning to give because no mask can hold it.
    looked_through: Vec<Option<Result<bool, &'static str>>>,
}

impl MaskPlan<'_> {
    /// Whether element `j`, which a mask holds, can blend with or overprint what is below it.
    fn mixes(&self, j: usize) -> bool {
        self.looked_through[j] == Some(Ok(true))
    }

    /// The elements from `first` on that a mask for art in the box `below` them holds, as
    /// [`knockout_masks`] says, opaque pieces of an image included.
    fn elements_over(&mut self, search: &mut BrushSearch, first: usize, below: Option<Rect>) -> Result<Vec<usize>, &'static str> {
        let mut above = vec![];
        let Some(below) = below.map(|b| b.inflate(1.0, 1.0)) else { return Ok(above) };
        for (j, over) in self.boxes.iter().enumerate().skip(first) {
            if !over.is_some_and(|b| rects_overlap(below, b.inflate(1.0, 1.0))) {
                continue;
            }
            let node = self.elements[j].0;
            // The mask draws a copy of the element without its own opacity mask, unless the mask defines
            // its knockout shape.
            let looked_through = self.looked_through[j].get_or_insert_with(|| {
                search.mixes = false;
                let brushed = search.node(node, node.knockout_shape, 0);
                if brushed { Err(if search.exhausted { KNOCKOUT_SHAPES } else { KNOCKOUT_BRUSHES }) } else { Ok(search.mixes) }
            });
            (*looked_through)?;
            above.push(j);
        }
        while above.last().is_some_and(|&j| paints_as_shape(self.elements[j].0) && !self.mixes(j)) {
            above.pop();
        }
        Ok(above)
    }
}

/// The elements that the mask of each element of a knockout group (with its box) holds: those above
/// it whose knockout shapes' boxes ([`shape_box`]) overlap its own, up to the topmost that does not
/// paint as its knockout shape ([`paints_as_shape`]) or that can blend with or overprint the
/// elements below it. The elements over that one leave as much of what is below when they are
/// drawn. A piece of a mesh-warped image is not in the mask of a lower piece that it covers with opaque
/// pixels ([`ElementSeams`]), whose alpha `under` can give. The warning to give instead
/// ([`KNOCKOUT_SHAPES`]) when there are more than [`MAX_MASKED_ELEMENTS`] elements or the masks
/// would draw more than [`MAX_KNOCKOUT_MASK_OBJECTS`] objects, or ([`KNOCKOUT_BRUSHES`]) when an
/// element that overlaps one below it draws a brushed stroke ([`BrushSearch`]), whose brush art the
/// object count leaves out.
fn knockout_masks<'a>(
    mut search: BrushSearch,
    elements: &'a [(&'a Node, Measured)],
    under: Option<&vectorcraft_effects::PieceAlpha>,
    resampled: bool,
) -> Result<MaskedElements<'a>, &'static str> {
    if elements.len() > MAX_MASKED_ELEMENTS {
        return Err(KNOCKOUT_SHAPES);
    }
    let seams = ElementSeams::new(search.doc, &elements.iter().map(|(c, _)| *c).collect::<Vec<_>>(), under, false, resampled);
    // The elements whose knockout shapes can be partly transparent.
    let clear: Vec<bool> =
        elements.iter().map(|(c, _)| seams.any() && c.knocked_out_outline().is_none() && !shape_is_coverage(c, &|_| false)).collect();
    let count = |c: &Node| {
        let left_out = c.extras().mask.as_deref().filter(|m| m.disabled || !c.knockout_shape);
        c.count_with_masks() - left_out.map_or(0, |m| m.art.count_with_masks())
    };
    let mut plan = MaskPlan {
        elements,
        boxes: elements.iter().map(|(c, m)| shape_box(c, m)).collect(),
        counts: elements.iter().map(|(c, _)| count(c)).collect(),
        looked_through: vec![None; elements.len()],
    };
    let mut objects = 0usize;
    let mut out = Vec::with_capacity(elements.len());
    for (i, (_, below)) in elements.iter().enumerate() {
        let above = plan.elements_over(&mut search, i + 1, below.bounds)?;
        // Where the mask of element `k` leaves part of both pieces, the lower one shows through `j`. A
        // third piece does that along its edge only, while a held `j` leaves a light line along its own.
        let fades = |j: usize, k: usize| {
            clear[k]
                && (plan.mixes(k) || !paints_as_shape(elements[k].0))
                && plan.boxes[j].zip(plan.boxes[k]).is_none_or(|(a, b)| rects_overlap(a, b))
        };
        let above = seams.masking(i, above, |j| plan.mixes(j), fades);
        for &j in &above {
            objects = objects.checked_add(plan.counts[j]).filter(|&o| o <= MAX_KNOCKOUT_MASK_OBJECTS).ok_or(KNOCKOUT_SHAPES)?;
        }
        out.push(above);
    }
    Ok(MaskedElements { above: out, plan, objects })
}

/// The art a [`BrushSearch`] looks through once: a symbol's or a pattern's, by name, or a
/// symbol's as one instance changes it, by the symbol's name and the changes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SharedArt {
    Symbol,
    Pattern,
    Dynamic,
    SampledSolid,
}

/// The art a [`BrushSearch`] has an answer for, its name, and the [`BrushSearch::pattern_depth`] the
/// answer is for; `None` is for every depth.
type SharedArtKey = (SharedArt, String, Option<u32>);

/// The name of the stain instance `n` puts on its symbol's art
/// ([`vectorcraft_doc::symbol_overrides::stain`]), as far as it decides which of the symbol's paints
/// are white: one name for every stain that leaves no white, nor a color close to white, and the
/// paint, with its swatch, and amount of another one. A color close to white can round to white where
/// an instance in the symbol's art stains with it in turn.
fn stain_name(n: &Node) -> Option<String> {
    use vectorcraft_color::Color;
    let (_, amount) = vectorcraft_doc::symbol_overrides::stain(n)?;
    let (stain, amount) = (n.appearance.fill_paint(), amount.clamp(0.0, 1.0));
    let whites = [Color::WHITE, Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::gray(0.0), Color::lab(100.0, 0.0, 0.0)];
    let shown = |white: Color| vectorcraft_doc::symbol_overrides::stained_paint(&Paint::solid(white), &stain, amount);
    let stays = whites.into_iter().any(|w| shown(w).color().is_some_and(|c| c.to_rgb().iter().all(|&v| v > 0.99)));
    Some(if stays { format!("{stain:?} {amount}") } else { "tints".into() })
}

/// Whether a tiling pattern's period is refused or has enough copies to count on its own.
fn may_be_one_paint(periods: &PeriodCopies, def: &vectorcraft_doc::PatternDef) -> bool {
    periods.refused(def) || periods.counted(def, 0).is_some()
}

/// A search for the brushed strokes drawing an object draws, whose brush art can hold many more
/// objects than the stroked path.
struct BrushSearch<'a, 'd> {
    doc: &'d Document,
    /// `doc`'s symbols, found by name.
    symbols: &'a vectorcraft_doc::SymbolBoxes<'d>,
    /// The brushes the export draws strokes with ([`Exporter::brush_art`]); a stroke whose brush
    /// is not among them is drawn as a plain stroke.
    brushes: &'a vectorcraft_brush::BrushLookup,
    /// The copies in each tiling pattern's period.
    period_copies: &'a PeriodCopies,
    /// The answer for each symbol's and pattern's art, and each symbol's art as an instance
    /// changes it, once found, and its mixing, blending and overprinting: false while
    /// it is being looked through, so that art that uses itself ends the search. The answer for art
    /// that draws patterns is for one [`Self::pattern_depth`].
    seen: HashMap<SharedArtKey, (bool, bool, bool, bool)>,
    /// Whether the art looked through so far draws a pattern, whose writing depends on
    /// [`Self::pattern_depth`].
    by_depth: bool,
    /// Whether something the search looked through can blend with or overprint what is below the
    /// art, from outside opacity-mask art and isolated groups, which keep it to themselves.
    mixes: bool,
    /// Whether something it looked through can blend with what is below the art, as [`Self::mixes`]
    /// but for overprinting: with [`Self::ungrouped`], an object that isolates and is not a container
    /// opens a group only then.
    blends: bool,
    /// Whether drawn paint overprints the art below, outside opacity masks and isolated groups.
    overprinting: bool,
    /// The pattern tiles the art looked through is drawn in, which decides whether a pattern is
    /// written as one paint ([`vectorcraft_doc::PatternDef::nests_too_deep`]).
    pattern_depth: u32,
    /// Whether overprinting fills, strokes and characters mix with what is below them in the file.
    overprints: bool,
    /// Whether overprinting in an object that isolates blending opens no group for the object
    /// ([`Exporter::groups_overprints`]).
    ungrouped: bool,
    /// Whether a plate is drawn, where Discard White Overprint was applied to characters before.
    plate: bool,
    /// Discard White Overprint as the document sets it, once a white is found overprinting.
    discard_white: Option<vectorcraft_doc::overprint::DiscardWhite>,
    /// The objects the search may still visit or copy: [`MAX_KNOCKOUT_MASK_OBJECTS`] at the start.
    left: usize,
    /// Whether the search stopped because [`Self::left`] ran out; it then answers true.
    exhausted: bool,
}

impl<'a, 'd> BrushSearch<'a, 'd> {
    /// A search through the document of `symbols`.
    fn new(symbols: &'a vectorcraft_doc::SymbolBoxes<'d>, brushes: &'a vectorcraft_brush::BrushLookup, period_copies: &'a PeriodCopies) -> Self {
        Self {
            doc: symbols.document(),
            symbols,
            brushes,
            period_copies,
            seen: HashMap::new(),
            by_depth: false,
            mixes: false,
            blends: false,
            overprinting: false,
            pattern_depth: 0,
            overprints: false,
            ungrouped: false,
            plate: false,
            discard_white: None,
            left: MAX_KNOCKOUT_MASK_OBJECTS,
            exhausted: false,
        }
    }

    /// Whether paint `p`, set to overprint, can do so in the file (as [`Exporter::overprinting`]).
    fn overprinted(&mut self, p: &Paint) -> bool {
        self.overprints && !p.is_none() && !self.discards_white(p)
    }

    /// Whether paint `p` loses its overprint to Discard White Overprint
    /// (as [`Exporter::discards_white`]).
    fn discards_white(&mut self, p: &Paint) -> bool {
        let doc = self.doc;
        vectorcraft_doc::overprint::is_white(p)
            && self.discard_white.get_or_insert_with(|| vectorcraft_doc::overprint::DiscardWhite::of(doc)).discards(p)
    }

    /// [`Self::overprinted`] for a character's fill or stroke ([`Exporter::char_overprinting`]).
    fn overprinted_character(&mut self, p: &Paint) -> bool {
        (self.plate && self.overprints && !p.is_none()) || self.overprinted(p)
    }

    /// Whether `n` is an image that overprints as a whole, which it does with what is below it also
    /// where it isolates ([`Exporter::isolates_paints`]).
    fn overprints_whole(&mut self, n: &Node) -> bool {
        let doc = self.doc;
        self.overprints && n.colorize_overprints() && {
            let discard_white = self.discard_white.get_or_insert_with(|| vectorcraft_doc::overprint::DiscardWhite::of(doc));
            vectorcraft_doc::overprint::image_overprints_whole(n, discard_white, &doc.images)
        }
    }

    /// Takes `n` objects from [`Self::left`]; false, and the search exhausted, when fewer are left.
    fn spend(&mut self, n: usize) -> bool {
        match self.left.checked_sub(n) {
            Some(left) if !self.exhausted => {
                self.left = left;
                true
            }
            _ => {
                (self.left, self.exhausted) = (0, true);
                false
            }
        }
    }

    /// Takes the objects of `n` (its members and opacity-mask art included) from [`Self::left`],
    /// counting no further than what is left; false when they don't fit.
    fn spend_tree(&mut self, n: &Node) -> bool {
        self.spend(1)
            && n.extras().mask.as_deref().is_none_or(|m| self.spend_tree(&m.art))
            && n.children().into_iter().flatten().all(|c| self.spend_tree(c))
    }

    /// Whether drawing `n` draws a brushed stroke: on `n` or its visible members (a compound
    /// path's members are drawn with its own paint), in the art of the opacity masks that are on
    /// (`n`'s own when `own_mask`), of symbol instances and inline graphics, of live objects as
    /// evaluated, and of the patterns that fills, strokes and type paint with. `depth` counts the
    /// objects and the mask, symbol and pattern art above `n`: past
    /// [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`] the search stops and counts as a brush, and so
    /// it does when the objects it may visit or copy ([`Self::left`]) run out.
    fn node(&mut self, n: &Node, own_mask: bool, depth: usize) -> bool {
        if depth > vectorcraft_doc::depth::MAX_DRAWN_DEPTH || !self.spend(1) {
            return true;
        }
        let depth = depth + 1;
        let outside = (self.mixes, std::mem::take(&mut self.blends), std::mem::take(&mut self.overprinting));
        let whole_image = n.opacity >= 1.0 && self.overprints_whole(n);
        let mixes = n.blend != BlendMode::Normal || whole_image;
        self.overprinting = n.colorize_overprints() && n.extras().colorize.as_deref().is_some_and(|p| self.overprinted(p));
        if self.overprints
            && let NodeKind::Text(t) = &n.kind
        {
            self.overprinting |= t.runs.iter().map(|r| &r.style).any(|c| {
                (c.overprint_fill && c.fill_opacity > 0.0 && self.overprinted_character(&c.fill))
                    || (c.overprint_stroke && c.stroke_opacity > 0.0 && c.has_stroke() && self.overprinted_character(&c.stroke))
            });
        }
        self.mixes = mixes || self.overprinting;
        if self.rows(n, depth) || self.mask(n, own_mask, depth) || self.members(n, depth) {
            return true;
        }
        // An open group lets overprinting paint reach the art below it ([`Exporter::open_to_overprints`]).
        let opens = self.overprinting && !n.isolate && !self.ungrouped;
        let isolates = isolates(self.symbols, n) && !opens;
        let grouped = n.opacity < 1.0 || draws_members(n) || self.blends || !self.overprints || !self.ungrouped;
        if isolates && grouped {
            self.mixes = mixes;
            self.overprinting = whole_image;
        }
        self.blends = (self.blends && !isolates) || n.blend != BlendMode::Normal;
        if n.opacity <= 0.0 {
            (self.mixes, self.blends, self.overprinting) = outside;
        } else {
            self.mixes |= outside.0;
            self.blends |= outside.1;
            self.overprinting |= outside.2;
        }
        false
    }

    /// Search the node's visible fills and strokes and those of its type path.
    fn rows(&mut self, n: &Node, depth: usize) -> bool {
        let frame = n.type_path_shape();
        // A symbol instance's fill stains its art and is not drawn. An image draws the rows that have a
        // shape of their own.
        let own = if matches!(n.kind, NodeKind::SymbolInstance { .. }) { &[][..] } else { &n.appearance.items[..] };
        let image = matches!(n.kind, NodeKind::Image(_));
        let own = own.iter().filter(|i| !image || vectorcraft_doc::overprint::image_row_draws(i));
        for item in own.chain(frame.iter().flat_map(|shape| shape.appearance.items.iter())).filter(|i| i.visible()) {
            let paint = match item {
                AppearanceItem::Fill(f) if f.paint.is_none() => continue,
                AppearanceItem::Fill(f) => &f.paint,
                AppearanceItem::Stroke(st) if st.paint.is_none() || st.width <= 0.0 => continue,
                AppearanceItem::Stroke(st) => {
                    if self.brushes.stroke(self.doc, st).is_some() {
                        return true;
                    }
                    &st.paint
                }
            };
            let others = (self.mixes, self.blends, self.overprinting);
            let overprinting = item.overprint() && mode_overprints(item.blend()) && self.overprinted(paint);
            self.overprinting |= overprinting;
            self.blends |= item.blend() != BlendMode::Normal;
            self.mixes |= item.blend() != BlendMode::Normal || overprinting;
            let before_tiles = (self.blends, self.overprinting);
            if self.paint(paint, item.opacity(), depth) {
                return true;
            }
            // Translucent tiles written one by one mix inside the paint's group. Tiles under a
            // transform without an inverse draw nothing.
            if let Paint::Pattern { pattern, xf } = paint
                && (item.opacity() < 1.0 || !xf.inverse().is_finite())
                && self.doc.pattern(pattern).is_some_and(|def| !def.nests_too_deep(*xf, self.pattern_depth) && !super::paint::writes_tiling(def, *xf))
            {
                (self.blends, self.overprinting) = before_tiles;
            }
            if item.opacity() <= 0.0 {
                (self.mixes, self.blends, self.overprinting) = others;
            }
        }
        false
    }

    /// Search the opacity mask for brushes. Its paint does not mix with the art below the node.
    fn mask(&mut self, n: &Node, own_mask: bool, depth: usize) -> bool {
        if own_mask && let Some(m) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
            let outside = (self.mixes, self.blends, self.overprinting);
            if self.node(&m.art, true, depth) {
                return true;
            }
            (self.mixes, self.blends, self.overprinting) = outside;
        }
        false
    }

    /// [`Self::node`] for what `n` holds or places: its members, symbol art, inline graphics and
    /// evaluated art, `depth` objects deep.
    fn members(&mut self, n: &Node, depth: usize) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                // Instances can replace pattern paints through overrides or a sampled color. A stain
                // changes only colors, which matter where white does not overprint.
                // Count the art before copying it, once for each set of changes.
                let e = n.extras();
                let discards = self.overprints && self.doc.setup.discard_white_overprint;
                let stain = discards.then(|| stain_name(n)).flatten();
                match self.symbols.symbol(symbol) {
                    Some(s) if !e.symbol_overrides.is_empty() || e.repeater_color.is_some() || stain.is_some() => {
                        let (kind, key) = match e.repeater_color.as_deref() {
                            // A solid sample replaces the same paints at every shade, and only
                            // paper white can lose its overprint.
                            Some(paint @ Paint::Solid { .. }) => {
                                let white = discards && self.discards_white(paint);
                                (SharedArt::SampledSolid, format!("{symbol}\u{0}{:?}\u{0}{white}", e.symbol_overrides))
                            }
                            paint => (SharedArt::Dynamic, format!("{symbol}\u{0}{:?}\u{0}{stain:?}\u{0}{paint:?}", e.symbol_overrides)),
                        };
                        self.shared(kind, &key, |search| {
                            !search.spend_tree(&s.art) || search.node(&vectorcraft_doc::symbol_overrides::instance_art(&s.art, n), true, depth)
                        })
                    }
                    _ => self.symbol(symbol, depth),
                }
            }
            NodeKind::Text(t) => t.runs.iter().any(|r| {
                let stroke = r.style.stroke_width > 0.0 && self.paint(&r.style.stroke, r.style.stroke_opacity, depth);
                stroke || self.paint(&r.style.fill, r.style.fill_opacity, depth) || r.inline.as_ref().is_some_and(|ig| self.symbol(&ig.symbol, depth))
            }),
            NodeKind::Compound { .. } => false,
            // Live objects are drawn as their evaluated art, as `Exporter::measured_node` draws them.
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. } => {
                // Each live object is reached once in the art searched (shared art is searched
                // once); its evaluated art is counted before it is searched.
                use vectorcraft_doc::live;
                // The search draws nothing, so it leaves the budget around it to the art and its masks.
                let (budget, refusals) = (live::generation_left(), live::generation_refusals());
                live::restore_generation(None);
                let mut g = live::with_generation_budget(generation_limit(), || vectorcraft_effects::expand_live_deep(Some(self.doc), n));
                let painted = live::with_generation_budget(self.left, || vectorcraft_effects::paint_groups(Some(self.doc), &mut g));
                live::restore_generation(budget);
                live::forget_generation_refusals(refusals);
                !painted || !self.spend_tree(&g) || g.children().into_iter().flatten().filter(|c| c.visible).any(|c| self.node(c, true, depth))
            }
            _ => n.children().into_iter().flatten().filter(|c| c.visible).any(|c| self.node(c, true, depth)),
        }
    }

    /// Whether the art of the symbol named `name` draws a brushed stroke.
    fn symbol(&mut self, name: &str, depth: usize) -> bool {
        let Some(s) = self.symbols.symbol(name) else { return false };
        self.shared(SharedArt::Symbol, name, |search| search.node(&s.art, true, depth))
    }

    /// Whether the pattern `paint` draws a brushed stroke. Include mixing from the stand-in
    /// when a period may be written as one paint, and search the tiles within the nesting limit.
    fn paint(&mut self, paint: &Paint, opacity: f32, depth: usize) -> bool {
        let Paint::Pattern { pattern, xf } = paint else { return false };
        let Some(def) = self.doc.pattern(pattern) else { return false };
        self.by_depth = true;
        let too_deep = def.nests_too_deep(*xf, self.pattern_depth);
        if (too_deep || (super::paint::writes_tiling(def, *xf) && may_be_one_paint(self.period_copies, def))) && !self.stand_in_mixing(def, opacity) {
            return true;
        }
        if too_deep {
            return false;
        }
        self.pattern_depth += 1;
        let found = self.shared(SharedArt::Pattern, pattern, |search| def.art.iter().filter(|c| c.visible).any(|c| search.node(c, true, depth)));
        self.pattern_depth -= 1;
        found
    }

    /// Record how the stand-in mixes with the art below it. False when the search runs out of room.
    fn stand_in_mixing(&mut self, def: &vectorcraft_doc::PatternDef, opacity: f32) -> bool {
        if !self.spend(def.stand_in_work()) {
            return false;
        }
        let (doc, brushes) = (self.doc, self.brushes);
        if let Some(found) = def.stand_in_paint(self.plate, &|st| brushes.stroke(doc, st).is_some())
            && !found.paint.is_none()
        {
            let blends = opacity >= 1.0 && found.blend != BlendMode::Normal;
            self.blends |= blends;
            // The overprint of art that isolates blending stays inside it where the file has a group for it
            // ([`Exporter::stand_in_overprints`]).
            let kept_inside = found.isolated && !self.ungrouped;
            let overprinting = found.overprint && !kept_inside && self.overprinted(&found.paint);
            self.overprinting |= overprinting;
            self.mixes |= blends || overprinting;
        }
        true
    }

    /// The answer of `search` for the shared art `kind` named `name`, found once, or once for each
    /// [`Self::pattern_depth`] when the art draws patterns.
    fn shared(&mut self, kind: SharedArt, name: &str, search: impl FnOnce(&mut Self) -> bool) -> bool {
        let mut key = (kind, name.to_string(), None);
        for depth in [None, Some(self.pattern_depth)] {
            key.2 = depth;
            if let Some(&(b, mixes, blends, overprinting)) = self.seen.get(&key) {
                self.mixes |= mixes;
                self.blends |= blends;
                self.overprinting |= overprinting;
                self.by_depth |= depth.is_some();
                return b;
            }
        }
        self.seen.insert(key.clone(), (false, false, false, false));
        let outer = (
            std::mem::take(&mut self.mixes),
            std::mem::take(&mut self.blends),
            std::mem::take(&mut self.overprinting),
            std::mem::take(&mut self.by_depth),
        );
        let b = search(self);
        if !self.by_depth {
            self.seen.remove(&key);
            key.2 = None;
        }
        self.seen.insert(key, (b, self.mixes, self.blends, self.overprinting));
        self.mixes |= outer.0;
        self.blends |= outer.1;
        self.overprinting |= outer.2;
        self.by_depth |= outer.3;
        b
    }
}

/// Whether `n` is drawn with one painting operation at most: a path or compound path with at most
/// one visible fill or stroke that paints, in a solid color, without effects, a brush or
/// arrowheads.
fn one_paint(n: &Node) -> bool {
    let mut items = n.appearance.items.iter().filter(|i| i.visible() && !matches!(i.paint(), Paint::None));
    let simple = items.next().is_none_or(|i| {
        let plain = match i {
            AppearanceItem::Fill(_) => true,
            AppearanceItem::Stroke(st) => st.brush.is_none() && st.start_arrow.is_none() && st.end_arrow.is_none(),
        };
        plain && i.effects().is_empty() && matches!(i.paint(), Paint::Solid { .. })
    });
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.appearance.effects.is_empty() && simple && items.next().is_none()
}

/// Whether `n` is drawn without a group of its own: it is opaque and has no opacity mask.
fn draws_ungrouped(n: &Node) -> bool {
    n.opacity >= 1.0 && n.extras().mask.as_deref().is_none_or(|m| m.disabled)
}

/// Whether the clipping path of `piece` paints opaquely wherever it paints outside the clip: its
/// strokes, and the type path behind clipping type. True for a piece without a clipping path.
fn clip_paints_opaque(piece: &Node) -> bool {
    piece.clipping_path().is_none_or(|clip| {
        let paint = clip.clip_paint();
        [&paint.background, &paint.stroke].into_iter().flatten().all(|n| !n.visible || wholly_opaque(n, &|_| false))
    })
}

/// Whether piece `c` of a mesh-warped image is drawn with one painting operation: a clipping path that
/// paints nothing around one image without effects, a color of its own or an opacity mask. An image that
/// holds spot plates is drawn with one operation for each plate ([`Exporter::psd_plates`]).
fn is_one_image(doc: &Document, c: &Node) -> bool {
    let plain = |n: &Node| n.appearance.effects.is_empty() && n.appearance.items.iter().all(|i| !i.visible() || i.paint().is_none());
    let plates = |n: &Node| {
        let NodeKind::Image(im) = &n.kind else { return false };
        doc.image_blob(im).is_some_and(vectorcraft_doc::ImageBlob::is_psd_separated)
    };
    let image = |n: &Node| {
        plain(n) && !n.is_distorted_image() && n.extras().colorize.is_none() && n.extras().mask.as_deref().is_none_or(|m| m.disabled) && !plates(n)
    };
    plain(c)
        && c.warp_piece_image().is_some_and(image)
        && c.children().is_some_and(|c| c.len() == 2)
        && c.clipping_path().is_some_and(|clip| plain(clip))
}

/// Whether element `c` of a knockout group is as opaque as its knockout shape wherever it paints: at
/// full opacity without an opacity mask, or with both defining its shape. Drawn over the elements
/// below it, it leaves as much of them as its shape does.
fn paints_as_shape(c: &Node) -> bool {
    c.knocked_out_outline().is_none() && (c.knockout_shape || (c.opacity >= 1.0 && c.extras().mask.as_deref().is_none_or(|m| m.disabled)))
}

/// The art whose opacity is the knockout shape of element `c` of a knockout group. `None` for a piece of
/// a mesh-warped image that nothing cuts ([`vectorcraft_effects::knockout_silhouette`]): it knocks out
/// nothing.
fn shape_art(c: &Node) -> Option<Node> {
    if c.knockout_shape {
        return Some(c.clone());
    }
    if c.knockout_outline().is_some() {
        return vectorcraft_effects::knockout_silhouette(c, vectorcraft_doc::color::Color::WHITE);
    }
    let mut shape = c.clone().with_mask(None);
    shape.opacity = 1.0;
    Some(shape)
}

/// The box of the knockout shape of element `c` ([`shape_art`]), which paints in the box of `measured`:
/// that box, or for a piece of a mesh-warped image the box of its triangle, which its image may not fill.
/// `None` when it paints nothing, or when that triangle is empty.
fn shape_box(c: &Node, measured: &Measured) -> Option<Rect> {
    match c.knockout_outline() {
        Some(outline) if !c.knockout_shape => vectorcraft_effects::preview::clip_region_box(outline),
        _ => measured.bounds,
    }
}

/// Whether element `c` of a knockout group knocks out all of the area it paints, as an element of
/// a PDF knockout group does: its opacity and opacity mask are full or don't define its knockout
/// shape, and every part of it paints opaquely ([`paints_opaque`]).
fn shape_is_coverage(c: &Node, brushed: &dyn Fn(&StrokeLayer) -> bool) -> bool {
    let own = !c.knockout_shape || (c.opacity >= 1.0 && c.extras().mask.as_deref().is_none_or(|m| m.disabled));
    own && paints_opaque(c, brushed)
}

/// Whether `p` is a solid color, a gradient with opaque stops (opaque points, for a freeform one that
/// has its own), or no paint.
pub(super) fn opaque_paint(p: &Paint) -> bool {
    match p {
        Paint::None | Paint::Solid { .. } => true,
        Paint::Gradient(_) => !vectorcraft_doc::coverage::paint_shows_below(p),
        _ => false,
    }
}

/// Whether `n` is at full opacity, without an opacity mask, and [`paints_opaque`].
fn wholly_opaque(n: &Node, brushed: &dyn Fn(&StrokeLayer) -> bool) -> bool {
    n.opacity >= 1.0 && n.extras().mask.as_deref().is_none_or(|m| m.disabled) && paints_opaque(n, brushed)
}

/// Whether what `n` paints is opaque wherever it paints, at its own opacity and mask: its visible
/// fills and strokes are solid colors or gradients with opaque stops, without effects, and so are
/// the members of a group or compound path, at full opacity without an opacity mask. `brushed` says
/// whether the brush of a stroke with one paints opaquely.
fn paints_opaque(n: &Node, brushed: &dyn Fn(&StrokeLayer) -> bool) -> bool {
    let items = n.appearance.items.iter().all(|i| {
        let brush = matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && !brushed(s));
        !i.visible() || (i.opacity() >= 1.0 && i.effects().is_empty() && !brush && opaque_paint(i.paint()))
    });
    let member = |c: &std::sync::Arc<Node>| !c.visible || wholly_opaque(c, brushed);
    n.appearance.effects.is_empty()
        && items
        && match &n.kind {
            NodeKind::Path { .. } => true,
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => children.iter().all(member),
            NodeKind::Mesh(m) => m.points.iter().all(|p| p.opacity >= 1.0),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, NodeId, Symbol, SymbolOverride};

    use super::super::transparency::BLENDING_STAYS_INSIDE;
    use super::*;

    #[test]
    fn a_blended_mesh_drawn_in_pieces_restores_overprint_state() {
        use vectorcraft_color::Color;
        use vectorcraft_doc::live::{GradientMesh, MeshAppearance};

        let d = Document::new(100.0, 100.0);
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let path = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let mut mesh = GradientMesh::for_path(&path, 1, 2, cyan, MeshAppearance::Flat, 0.0).unwrap();
        for p in &mut mesh.points {
            p.opacity = 0.5;
        }
        let mesh = Node { blend: BlendMode::Multiply, ..Node::new(NodeId(1), NodeKind::Mesh(mesh)) };
        let mut paint = Node::path(NodeId(2), path, Appearance::basic(Paint::solid(cyan), Paint::None, 0.0));
        paint.appearance.fill_mut().unwrap().overprint = true;
        let settings = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &settings);
        ex.overprint = true;
        let mut pdf = krilla::Document::new();
        let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let mut surface = Surface::page(written.surface(), 100.0);
        ex.node(&mut surface, &mesh, page, true);
        assert!(!ex.overprint_blends);
        assert!(!ex.overprinted);
        ex.node(&mut surface, &paint, page, true);
        assert!(ex.overprinted);
        surface.finish();
        written.finish();
    }

    /// The stroke of an area type frame is the type path's own, not the object's.
    #[test]
    fn a_type_paths_stroke_shows_a_stroke() {
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};
        let d = Document::new(10.0, 10.0);
        let frame = |width| {
            let mut t = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), width)));
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        assert!(shows_stroke(&d, &frame(1.0)));
        assert!(!shows_stroke(&d, &frame(0.0)));
    }

    #[test]
    fn a_hidden_stroke_and_one_in_a_disabled_mask_show_no_stroke() {
        use vectorcraft_doc::OpacityMask;
        let mut d = Document::new(10.0, 10.0);
        let line = |visible| {
            let look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
            Node { visible, ..Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)), look) }
        };
        let group = |visible| Node::group(NodeId(2), vec![Arc::new(line(visible))]);
        assert!(shows_stroke(&d, &group(true)));
        assert!(!shows_stroke(&d, &group(false)));
        assert!(!shows_stroke(&d, &line(false)));
        // A compound path paints with its own look, not with that of its members.
        let compound = |look| {
            let kind = NodeKind::Compound { children: vec![Arc::new(line(true))], rule: craft_geom::FillRule::NonZero };
            Node { appearance: look, ..Node::new(NodeId(5), kind) }
        };
        assert!(!shows_stroke(&d, &compound(Appearance::default().into())));
        assert!(shows_stroke(&d, &compound(line(true).appearance)));
        let masked = |disabled| {
            let mut n = Node::group(NodeId(3), vec![]);
            n.extras_mut().mask = Some(Box::new(OpacityMask { disabled, ..OpacityMask::new(line(true), true) }));
            n
        };
        assert!(shows_stroke(&d, &masked(false)));
        assert!(!shows_stroke(&d, &masked(true)));
        // The hidden root of a symbol's art is drawn.
        d.symbols.push(Symbol { name: "S".into(), art: Arc::new(line(false)), dynamic: false });
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        assert!(shows_stroke(&d, &instance));
        // An instance can take the stroke away, or give one to another symbol's art.
        let plain = Node::path(NodeId(6), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)), {
            let mut look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
            look.stroke_mut().unwrap().paint = Paint::None;
            look
        });
        d.symbols.push(Symbol { name: "Plain".into(), art: Arc::new(plain), dynamic: true });
        let repainted = |symbol: &str, stroke: Paint| {
            let mut n = Node::new(NodeId(7), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { stroke: Some(stroke), ..Default::default() }];
            n
        };
        assert!(!shows_stroke(&d, &repainted("S", Paint::None)));
        assert!(shows_stroke(&d, &repainted("Plain", Paint::solid(vectorcraft_color::Color::BLACK))));
    }

    #[test]
    fn a_cmyk_mesh_is_cut_into_patches_that_hold_its_mixed_inks() {
        use vectorcraft_color::Color;
        use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0));
        let mesh = |size: u32, right: Color| {
            let mut m = GradientMesh::for_path(&square, size, size, Color::cmyk(1.0, 0.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
            let last = m.idx(0, size as usize);
            m.points[last].color = right;
            let last = m.idx(size as usize, size as usize);
            m.points[last].color = right;
            m
        };
        let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
        let cut = ink_mixed_mesh(&mesh(1, yellow)).unwrap();
        assert_eq!((cut.rows, cut.cols, cut.is_valid()), (8, 8, true));
        let middle = &cut.points[cut.idx(4, 4)];
        assert!((middle.p - craft_geom::Point::new(40.0, 40.0)).hypot() < 1e-6, "{:?}", middle.p);
        let Color::Cmyk { c, m, y, k } = middle.color else { panic!("{:?}", middle.color) };
        assert!((c - 0.5).abs() < 1e-3 && (y - 0.5).abs() < 1e-3 && m == 0.0 && k == 0.0, "{:?}", middle.color);
        // One color, RGB colors and a mesh of many patches are written as they are.
        assert!(ink_mixed_mesh(&mesh(1, Color::cmyk(1.0, 0.0, 0.0, 0.0))).is_none());
        assert!(ink_mixed_mesh(&mesh(1, Color::rgb(1.0, 0.0, 0.0))).is_none());
        assert!(ink_mixed_mesh(&mesh(40, yellow)).is_none());
        // A mesh halfway to the limit is cut fewer times.
        assert_eq!(ink_mixed_mesh(&mesh(20, yellow)).unwrap().rows, 40);
    }

    /// A warp piece of an image with spot plates is several painting operations, which would knock each
    /// other out in a PDF knockout group.
    #[test]
    fn a_warp_piece_with_spot_plates_is_not_one_painting_operation() {
        use vectorcraft_doc::separated::{InkPlate, Separated};
        use vectorcraft_doc::{ImageBlob, ImageObject};

        let plates = vec![InkPlate { name: "Varnish".into(), cmyk: [0.0; 4], data: vec![255] }];
        let separated = ImageBlob::psd_separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, None, None).unwrap();
        let plain = ImageBlob { mime: "image/jpeg".into(), ..separated.clone() };
        for (blob, one) in [(separated, false), (plain, true)] {
            let mut doc = Document::new(100.0, 100.0);
            doc.images.insert("pic".into(), blob);
            let xf = Affine::scale(100.0);
            let im = ImageObject { key: "pic".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            let image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im.clone())));
            let pieces = vectorcraft_doc::live::mesh_warp_image(&image, &im, &|p| p, 1, false, false);
            assert_eq!(is_one_image(&doc, &pieces.children().unwrap()[0]), one);
        }
    }

    #[test]
    fn overprinting_brush_stamps_share_the_pdf_symbol_limit() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
        use vectorcraft_color::Color;

        let mut doc = Document::new(100.0, 100.0);
        doc.setup.discard_white_overprint = true;
        let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let square =
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-8.0, -8.0, 8.0, 8.0)), Appearance::basic(black.clone(), Paint::None, 0.0));
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(square), dynamic: false });
        let mut stamp = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        let brush =
            Brush { name: "Symbol stamp".into(), kind: BrushKind::Scatter(Scatter { art: stamp.clone(), size: (25.0, 25.0), ..Default::default() }) };
        store(&mut doc, &[brush]);
        stamp.transform(Affine::translate((50.0, 15.0)), false);
        let stamp_id = stamp.id;
        doc.insert(doc.default_layer(), 0, stamp).unwrap();
        let mut look = Appearance::basic(Paint::None, black, 4.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.brush = Some("Symbol stamp".into());
        stroke.overprint = true;
        let lines = [40.0, 80.0].map(|y| {
            let line = Node::path(doc.alloc_id(), shapes::line((10.0, y).into(), (90.0, y).into()), look.clone());
            let id = line.id;
            doc.insert(doc.default_layer(), 1, line).unwrap();
            id
        });
        let plate = crate::print::plate_document(&doc, &Default::default(), "Black");
        let bounds = plate.artboards[0].rect;
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&plate, &settings);

        let mut pdf = krilla::Document::new();
        let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let mut surface = Surface::page(page.surface(), 100.0);
        let line = plate.node(lines[1]).unwrap();
        let path = line.path_data().unwrap().to_bezpath();
        let stroke = StrokeLayer { opacity: 0.0, ..line.appearance.stroke().unwrap().clone() };
        exporter.symbol_limit = 0;
        assert!(exporter.brush_art(&mut surface, (&path, None), &stroke, bounds, PaintOverprint::Object(stroke.overprint), None));
        assert!(!exporter.warnings.iter().any(|warning| warning.contains("brush artwork was left out")));

        exporter.symbol_limit = 2;
        for id in [stamp_id, lines[0], lines[1]] {
            exporter.node(&mut surface, plate.node(id).unwrap(), bounds, false);
        }
        surface.finish();
        page.finish();

        let written = crate::import(&pdf.finish().unwrap()).unwrap();
        let pixels = vectorcraft_testkit::raster::render_artboard(&written);
        assert!(pixels.over_white(50, 15)[0] < 32, "the ordinary instance uses one symbol node");
        assert!((0..100).any(|x| pixels.over_white(x, 40)[0] < 32), "the first stroke uses the remaining symbol node");
        assert!((0..100).all(|x| pixels.over_white(x, 80)[0] > 240), "the second stroke has no symbol nodes left");
        assert!(exporter.warnings.iter().any(|warning| warning.contains("brush artwork was left out")));
    }

    #[test]
    fn a_clear_brush_stroke_counts_no_incomplete_effects() {
        use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, store};
        use vectorcraft_color::Color;

        let mut doc = Document::new(100.0, 100.0);
        let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 4.0)), Appearance::default_art());
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "plugin.test.effects.absent".into(),
            params: serde_json::json!({}),
            visible: true,
        });
        let brush = Brush { name: "Stamp".into(), kind: BrushKind::Art(ArtBrush { art, scale: ArtScale::Stretch, ..Default::default() }) };
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some(brush.name.clone());
        store(&mut doc, &[brush]);
        let path = shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()).to_bezpath();
        let bounds = doc.artboards[0].rect;
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let mut pdf = krilla::Document::new();
        let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let mut surface = Surface::page(page.surface(), 100.0);
        let before = vectorcraft_effects::incomplete_brush_art();
        for (opacity, count) in [(0.0, before), (1.0, before + 1)] {
            stroke.opacity = opacity;
            assert!(exporter.brush_art(&mut surface, (&path, None), &stroke, bounds, PaintOverprint::Object(false), None));
            assert_eq!(vectorcraft_effects::incomplete_brush_art(), count, "opacity: {opacity}");
        }
        surface.finish();
        page.finish();
    }

    /// A pattern whose tile is too large for a tiling pattern is written as its tiles while the file
    /// has room for what they hold, and as its art's color, with a warning, once it has not.
    #[test]
    fn a_pattern_with_too_much_in_its_tiles_is_written_as_one_color() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
        let art = Arc::new(square(Rect::new(30.0, 30.0, 50.0, 50.0), red));
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![art]) });
        let filled = square(Rect::new(20.0, 20.0, 60.0, 60.0), Paint::Pattern { pattern: "Large".into(), xf: Affine::IDENTITY });
        let settings = crate::PdfSettings::default();
        // One tile of a square: the tile, the object and its four points.
        for (limit, warning) in [(6, "are written as their tiles"), (5, TILES_TOO_DETAILED)] {
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(limit);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &filled, page, false);
            surface.finish();
            written.finish();
            assert!(exporter.warnings.len() == 1 && exporter.warnings[0].contains(warning), "{limit}: {:?}", exporter.warnings);
            let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
            vectorcraft_testkit::raster::assert_rgb(&pixels, 40, 40, [255, 0, 0], 4);
            // The art leaves this part of the shape empty; the color that stands in for it fills it.
            let outside = if limit == 6 { [255, 255, 255] } else { [255, 0, 0] };
            vectorcraft_testkit::raster::assert_rgb(&pixels, 24, 24, outside, 4);
        }
    }

    /// A tiling pattern whose art crosses many tiles holds all the copies that reach into its period. They
    /// are written while the file has room for them, and the fill is one color, with a warning, once it has
    /// not. Art that stays near its tile needs no room, except in the tiles of another pattern.
    #[test]
    fn the_period_of_a_tiling_pattern_with_too_much_in_it_is_written_as_one_color() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let mut doc = Document::new(100.0, 100.0);
        // The stripe of "Wide" crosses 50 of its tiles.
        for (name, tile, art) in [
            ("Wide", 10.0, square(Rect::new(0.0, 0.0, 500.0, 4.0), red.clone())),
            ("Near", 10.0, square(Rect::new(0.0, 0.0, 10.0, 4.0), red)),
            ("Outer", 100.0, square(page, pattern("Near"))),
        ] {
            let tile = Rect::new(0.0, 0.0, tile, tile);
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]) });
        }
        let settings = crate::PdfSettings::default();
        // One copy of a square takes 6: the tile, the object and its four points.
        for (name, room, left, flat) in
            [("Wide", 300, 0, false), ("Wide", 299, 299, true), ("Near", 0, 0, false), ("Outer", 6, 0, false), ("Outer", 5, 5, true)]
        {
            let filled = square(Rect::new(20.0, 20.0, 60.0, 60.0), pattern(name));
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(room);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &filled, page, false);
            surface.finish();
            written.finish();
            let case = format!("{name} with room for {room}");
            assert_eq!(exporter.warnings, if flat { vec![TILES_TOO_DETAILED] } else { vec![] }, "{case}");
            assert_eq!(exporter.tile_work.left(), left, "{case}");
            let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
            vectorcraft_testkit::raster::assert_rgb(&pixels, 40, 42, [255, 0, 0], 4);
            // Between the stripes, only the one color paints.
            vectorcraft_testkit::raster::assert_rgb(&pixels, 40, 47, if flat { [255, 0, 0] } else { [255; 3] }, 4);
        }
    }

    /// What the effects in brush art make in a pattern's tile counts toward the room for its tiles.
    #[test]
    fn the_effects_in_brush_art_count_toward_the_tiles_limit() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};

        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let warned = |copies: usize| {
            let mut art = square(Rect::new(0.0, 0.0, 10.0, 10.0), red.clone());
            let params = serde_json::json!({"moveH": 0.1, "copies": copies});
            art.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
            let mut doc = Document::new(100.0, 100.0);
            vectorcraft_brush::store(&mut doc, &[Brush { name: "Copies".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let mut line =
                Node::path(NodeId(0), shapes::line((30.0, 40.0).into(), (45.0, 40.0).into()), Appearance::basic(Paint::None, red.clone(), 1.0));
            line.appearance.stroke_mut().unwrap().brush = Some("Copies".into());
            let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![Arc::new(line)]) });
            let filled = square(Rect::new(20.0, 20.0, 60.0, 60.0), Paint::Pattern { pattern: "Large".into(), xf: Affine::IDENTITY });
            let settings = crate::PdfSettings::default();
            let mut exporter = Exporter::new(&doc, &settings);
            // Room for a few squares of one object and four points, not for fifty.
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(60);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &filled, page, false);
            surface.finish();
            written.finish();
            exporter.warnings.iter().any(|w| w == TILES_TOO_DETAILED)
        };
        assert_eq!([0, 50].map(warned), [false, true]);
    }

    /// A document with a stripe that crosses 50 tiles of "Wide" and a square that crosses too many of
    /// "Refused" to look for its copies, and a square of 40 points filled with `name`, placed by `xf`.
    fn period_fill(name: &str, xf: Affine) -> (Document, Node) {
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let mut doc = Document::new(100.0, 100.0);
        for (name, art) in [("Wide", Rect::new(0.0, 0.0, 500.0, 4.0)), ("Refused", Rect::new(0.0, 0.0, 6_000.0, 6_000.0))] {
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            let art = Arc::new(square(art, red.clone()));
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, vec![art]) });
        }
        (doc, square(Rect::new(20.0, 20.0, 60.0, 60.0), Paint::Pattern { pattern: name.into(), xf }))
    }

    /// Fills that repeat a cell the page already has take from the room for repeated cells, and from the
    /// other room once that is used. A fill with another placement has a cell of its own.
    #[test]
    fn a_repeated_cell_of_a_tiling_pattern_takes_room_once() {
        let moved = Affine::translate((3.0, 0.0));
        // The cell takes 300.
        for (second, room, repeats, left, flat) in [
            (Affine::IDENTITY, 300, 300, 0, false),
            (Affine::IDENTITY, 300, 299, 0, true),
            (Affine::IDENTITY, 600, 300, 300, false),
            (Affine::IDENTITY, 600, 299, 0, false),
            (moved, 300, 300, 0, true),
            (moved, 600, 300, 0, false),
        ] {
            let (doc, first) = period_fill("Wide", Affine::IDENTITY);
            let (_, second_fill) = period_fill("Wide", second);
            let settings = crate::PdfSettings::default();
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(room);
            exporter.period_cells = crate::export::paint::PeriodCells::with_limit(repeats);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            for fill in [&first, &second_fill] {
                exporter.node(&mut surface, fill, Rect::new(0.0, 0.0, 100.0, 100.0), false);
            }
            surface.finish();
            written.finish();
            let case = format!("{second:?}, room for {room} and {repeats}");
            assert_eq!(exporter.warnings, if flat { vec![TILES_TOO_DETAILED] } else { vec![] }, "{case}");
            assert_eq!(exporter.tile_work.left(), left, "{case}");
        }
    }

    /// How the art around a fill treats the inks below it changes what the cell of its pattern holds, so each
    /// such state has a cell of its own.
    #[test]
    fn a_cell_is_shared_only_by_fills_that_treat_the_inks_below_alike() {
        let (doc, _) = period_fill("Wide", Affine::IDENTITY);
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let mut pdf = krilla::Document::new();
        let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let surface = Surface::page(written.surface(), 100.0);
        let cell = |ex: &Exporter| ex.period_cell(&surface, doc.pattern("Wide").unwrap(), Affine::IDENTITY, (1.0, BlendMode::Normal));
        let plain = cell(&exporter);
        assert_eq!(plain, cell(&exporter));
        type Change = fn(&mut Exporter);
        let changes: [(&str, Change); 4] = [
            ("a blend mode around the paint", |ex| ex.overprint_blends ^= true),
            ("brush art", |ex| ex.brush_overprints ^= true),
            ("art that covers without ink", |ex| ex.inkless_covers ^= true),
            ("a blend mode on the object", |ex| ex.inkless_blends ^= true),
        ];
        for (case, change) in changes {
            change(&mut exporter);
            assert_ne!(plain, cell(&exporter), "{case}");
            change(&mut exporter);
            assert_eq!(plain, cell(&exporter), "{case}, taken back");
        }
        surface.finish();
        written.finish();
    }

    /// On a plate, an overprinting fill without ink in a pattern can stand for other tile art that has some,
    /// which the plate then lacks. Only that gives a warning, and not for a pattern that paints nothing.
    #[test]
    fn a_plate_that_lacks_the_ink_of_tiles_written_as_one_color_gives_a_warning() {
        let inkless = || {
            let area = Rect::new(0.0, 0.0, 6_000.0, 6_000.0);
            let mut n = Node::path(NodeId(0), shapes::rectangle(area), Appearance::basic(Paint::None, Paint::None, 0.0));
            n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::None))];
            n.appearance.fill_mut().unwrap().overprint = true;
            Arc::new(n)
        };
        for (case, inked, unseen, warns) in
            [("other tile art has ink", true, false, true), ("the fill is unseen", true, true, false), ("no tile art paints", false, false, false)]
        {
            let (mut doc, fill) = period_fill("Refused", Affine::IDENTITY);
            doc.brush_plate = Some(vectorcraft_doc::BrushPlate::new(|_| {}, None));
            let def = doc.patterns.iter_mut().find(|p| p.name == "Refused").unwrap();
            let painted = def.art[0].clone();
            def.art = if inked { vec![inkless(), painted, inkless()] } else { vec![inkless()] };
            let settings = crate::PdfSettings::default();
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(0);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.with_unseen(unseen, |ex| ex.node(&mut surface, &fill, Rect::new(0.0, 0.0, 100.0, 100.0), false));
            surface.finish();
            written.finish();
            let given = exporter.warnings.iter().any(|w| [PATTERN_TILES[0], TILES_TOO_DETAILED].contains(&w.as_str()));
            assert_eq!(given, warns, "{case}: {:?}", exporter.warnings);
        }
    }

    /// Brush art that a transform places keeps its group's mask over all of the page: a stroke in a blending
    /// object shows above the origin of its own space too.
    #[test]
    fn the_mask_around_placed_brush_art_covers_the_page() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let mut doc = Document::new(100.0, 100.0);
        let stamp = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let art = Node::path(doc.alloc_id(), stamp, Appearance::basic(black(), Paint::None, 0.0));
        store(&mut doc, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let stroke = StrokeLayer { brush: Some("Stamp".into()), overprint: true, ..StrokeLayer::new(black(), 1.0) };
        let line = shapes::line((0.0, 0.0).into(), (60.0, 0.0).into()).to_bezpath();
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.overprint = true;
        let mut pdf = krilla::Document::new();
        let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let mut surface = Surface::page(written.surface(), 100.0);
        surface.push_blend_mode(blend(BlendMode::Multiply));
        let (page, placed) = (Rect::new(0.0, 0.0, 100.0, 100.0), xf(Affine::translate((20.0, 50.0))));
        assert!(exporter.brush_art(&mut surface, (&line, None), &stroke, page, PaintOverprint::Object(true), Some(&placed)));
        surface.pop();
        surface.finish();
        written.finish();
        let bytes = pdf.finish().unwrap();
        assert!(String::from_utf8_lossy(&bytes).split_ascii_whitespace().collect::<String>().contains("/S/Alpha"), "the group has a mask");
        let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&bytes).unwrap());
        for y in [47, 53] {
            vectorcraft_testkit::raster::assert_rgb(&pixels, 50, y, [0; 3], 40);
        }
    }

    /// A pattern written as one color gives its warning only where the fill shows.
    #[test]
    fn one_color_in_place_of_the_tiles_of_unseen_art_gives_no_warning() {
        for (name, warning) in [("Wide", TILES_TOO_DETAILED), ("Refused", PATTERN_TILES[0])] {
            for unseen in [false, true] {
                let (doc, fill) = period_fill(name, Affine::IDENTITY);
                let settings = crate::PdfSettings::default();
                let mut exporter = Exporter::new(&doc, &settings);
                exporter.tile_work = vectorcraft_effects::TileWork::with_limit(299);
                let mut pdf = krilla::Document::new();
                let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
                let mut surface = Surface::page(written.surface(), 100.0);
                exporter.with_unseen(unseen, |ex| ex.node(&mut surface, &fill, Rect::new(0.0, 0.0, 100.0, 100.0), false));
                surface.finish();
                written.finish();
                assert_eq!(exporter.warnings, if unseen { vec![] } else { vec![warning] }, "{name}, unseen {unseen}");
            }
        }
    }

    /// Art that crosses so many tiles that the copies in the period aren't looked for is written in its
    /// color, with a warning.
    #[test]
    fn a_tiling_pattern_whose_period_walk_is_refused_is_written_as_one_color() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let mut doc = Document::new(100.0, 100.0);
        let art = square(Rect::new(0.0, 0.0, 6_000.0, 6_000.0), Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Wide", vec![Arc::new(art)]) });
        let filled = square(Rect::new(20.0, 20.0, 60.0, 60.0), Paint::Pattern { pattern: "Wide".into(), xf: Affine::IDENTITY });
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let mut pdf = krilla::Document::new();
        let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let mut surface = Surface::page(written.surface(), 100.0);
        exporter.node(&mut surface, &filled, page, false);
        surface.finish();
        written.finish();
        assert_eq!(exporter.warnings, [PATTERN_TILES[0]]);
        assert!(exporter.may_be_one_paint(&doc.patterns[0]));
        let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
        vectorcraft_testkit::raster::assert_rgb(&pixels, 40, 40, [255, 0, 0], 4);
        vectorcraft_testkit::raster::assert_rgb(&pixels, 10, 10, [255; 3], 4);
    }

    /// A knockout group uses a PDF knockout when its mask cannot write the tiling pattern's period.
    #[test]
    fn a_tiling_pattern_with_an_unwritable_mask_period_uses_a_pdf_knockout_group() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        for (bounds, refused) in [(Rect::new(0.0, 0.0, 500.0, 4.0), false), (Rect::new(0.0, 0.0, 6_000.0, 6_000.0), true)] {
            let mut doc = Document::new(100.0, 100.0);
            let art = square(bounds, red.clone());
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Wide", vec![Arc::new(art)]) });
            let mut above = square(Rect::new(20.0, 20.0, 60.0, 60.0), Paint::Pattern { pattern: "Wide".into(), xf: Affine::IDENTITY });
            above.opacity = 0.5;
            let below = square(Rect::new(10.0, 10.0, 70.0, 70.0), red.clone());
            let mut group = Node::group(NodeId(0), vec![Arc::new(below), Arc::new(above)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            let settings = crate::PdfSettings::default();
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(300);
            exporter.mask_tile_work = vectorcraft_effects::TileWork::with_limit(299);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &group, page, true);
            surface.finish();
            written.finish();
            assert!(exporter.warnings.iter().any(|w| w == KNOCKOUT_SHAPES), "{:?}", exporter.warnings);
            assert_eq!(exporter.warnings.iter().any(|w| w == PATTERN_TILES[0]), refused, "{:?}", exporter.warnings);
            assert_eq!((exporter.tile_work.left(), exporter.mask_tile_work.left()), (if refused { 300 } else { 0 }, 299));
            let bytes = pdf.finish().unwrap();
            let text = String::from_utf8_lossy(&bytes).split_ascii_whitespace().collect::<String>();
            assert_eq!(text.matches("/Ktrue").count(), 1, "refused: {refused}");
        }
    }

    /// A refused tiling period with only an image leaves the separation plate blank and warns.
    #[test]
    fn a_refused_image_pattern_leaves_the_separation_plate_blank() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut doc = Document::new(100.0, 100.0);
        doc.brush_plate = Some(vectorcraft_doc::BrushPlate::new(|_| {}, None));
        let mut png = Vec::new();
        image::GrayImage::from_pixel(1, 1, image::Luma([0])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        doc.images.insert("image".into(), vectorcraft_doc::ImageBlob::png(png));
        let image = vectorcraft_doc::ImageObject {
            key: "image".into(),
            width: 1,
            height: 1,
            xf: Affine::scale(6_000.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Image", vec![Arc::new(art)]) });
        let fill = Paint::Pattern { pattern: "Image".into(), xf: Affine::IDENTITY };
        let filled = Node::path(doc.alloc_id(), shapes::rectangle(page), Appearance::basic(fill, Paint::None, 0.0));
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        let mut pdf = krilla::Document::new();
        let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
        let mut surface = Surface::page(written.surface(), 100.0);
        exporter.node(&mut surface, &filled, page, false);
        surface.finish();
        written.finish();
        assert_eq!(exporter.warnings, [PATTERN_TILES[1]]);
        let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
        assert_eq!(pixels.ink(), 0);
    }

    /// A wide period's stand-in keeps blend and overprint. A small nested period's stand-in drops both.
    #[test]
    fn only_a_pattern_across_many_tiles_passes_its_blend_mode_to_its_one_color() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        // A mode that takes a spot ink as Normal does leaves the paint marked to overprint.
        assert!(mode_overprints(BlendMode::Difference));
        let differing = |width: f64| {
            let mut n = square(Rect::new(0.0, 0.0, width, 4.0), Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
            let fill = n.appearance.fill_mut().unwrap();
            (fill.blend, fill.overprint) = (BlendMode::Difference, true);
            n
        };
        let mut doc = Document::new(100.0, 100.0);
        for (name, side, art) in [("Wide", 10.0, differing(500.0)), ("Near", 10.0, differing(10.0)), ("Outer", 100.0, square(page, pattern("Near")))]
        {
            let tile = Rect::new(0.0, 0.0, side, side);
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]) });
        }
        let settings = crate::PdfSettings::default();
        for (name, blends) in [("Wide", true), ("Outer", false)] {
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.overprint = true;
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(5);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &square(page, pattern(name)), page, false);
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings, [TILES_TOO_DETAILED], "{name}");
            assert_eq!(exporter.overprinted, blends, "{name}");
            let bytes = pdf.finish().unwrap();
            assert_eq!(String::from_utf8_lossy(&bytes).contains("/Difference"), blends, "{name}");
        }
    }

    /// Type in a pattern's tile counts by its text, with the outlines drawn beside it: those of ruby and
    /// the characters under it, of characters with a stroke or with no size text can be written at, of a run
    /// with color glyphs in a fading gradient without ink, and of a dashed stroke of the object's own.
    #[test]
    fn type_drawn_as_outlines_counts_toward_the_tiles_limit() {
        use vectorcraft_doc::{CharStyle, Dash, FillLayer, RubySpan, TextObject};
        use vectorcraft_text::test_fonts;
        let fonts = vectorcraft_text::FontDb::global();
        let area = Rect::new(20.0, 20.0, 60.0, 60.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let plain = TextObject::point(craft_geom::Point::new(20.0, 50.0), "gab", CharStyle { fill: red.clone(), ..CharStyle::default() });
        let of = |t: TextObject| Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let mut ruby = plain.clone();
        ruby.ruby = vec![RubySpan::new(0, 3, "b")];
        let mut stroked = plain.clone();
        (stroked.runs[0].style.stroke, stroked.runs[0].style.stroke_width) = (red.clone(), 1.0);
        let mut thin = plain.clone();
        (thin.runs[0].style.size, thin.runs[0].style.h_scale) = (0.1, 1.0);
        // Without a paint of their own, the characters are filled and stroked by the object's.
        let mut bare = plain.clone();
        bare.runs[0].style.fill = Paint::None;
        let painted = |dash: Option<Dash>| {
            let mut n = of(bare.clone());
            let stroke = StrokeLayer { dash, ..StrokeLayer::new(red.clone(), 0.1) };
            n.appearance =
                Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(red.clone())), AppearanceItem::Stroke(stroke)], ..Default::default() }
                    .into();
            n
        };
        let dash = Dash { pattern: vec![1.0, 1.0], offset: 0.0, align_corners: false };
        // A see-through fill of the object's own is the characters' fill as text, and paints the bars.
        let faded = |underline: bool| {
            let mut t = bare.clone();
            t.runs[0].style.underline = underline;
            let fill = FillLayer { opacity: 0.5, ..FillLayer::new(red.clone()) };
            Node { appearance: Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }.into(), ..of(t) }
        };
        // A color glyph made of layers is text in its font, and one made of an SVG document is drawn.
        let layers = test_fonts::colr_family(false);
        fonts.add_font(test_fonts::colr_font(false).unwrap());
        crate::tests::read_svg_glyphs();
        let (drawn, gid) = ("Pdftiles Svg", test_fonts::source_sans_gid(test_fonts::SVG_CHAR).unwrap());
        fonts.add_font(test_fonts::svg_font(drawn, &[(gid, gid, "<svg/>")]).unwrap());
        let colored = |family: &str, glyph: char, fill: &Paint| {
            let style = CharStyle { fill: fill.clone(), font_family: family.into(), ..CharStyle::default() };
            of(TextObject::point(craft_geom::Point::new(20.0, 50.0), &glyph.to_string(), style))
        };
        // A gradient without ink whose last stop has `opacity`.
        let inkless = |opacity: f32| {
            use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};
            let stop =
                |offset: f32, opacity: f32| GradientStop { opacity, ..GradientStop::new(offset, Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 }) };
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0, 1.0), stop(1.0, opacity)]))))
        };
        let mut faded_letters = plain.clone();
        faded_letters.runs[0].style.fill = inkless(0.0);
        let fits = |art: &Node, archival: bool, limit: usize| {
            let mut doc = Document::new(100.0, 100.0);
            let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Type", vec![Arc::new(art.clone())]) });
            let mut settings = crate::PdfSettings::default();
            if archival {
                settings.standard = crate::Standard::PdfA2b;
                settings.compatibility = settings.standard.version();
            }
            let mut exporter = Exporter::new(&doc, &settings);
            // An exporter gets the standard of its file from the writer.
            Arc::get_mut(&mut exporter.out).unwrap().standard = settings.standard;
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(limit);
            exporter.tiles_fit(&doc.patterns[0], Affine::IDENTITY, area)
        };
        // In PDF/A no soft mask keeps the inks below, so the glyph stays text.
        assert!(fits(&colored(layers, test_fonts::COLOUR_CHAR, &inkless(0.0)), true, 6), "PDF/A");
        for (name, art, outlines) in [
            ("a glyph of layers", colored(layers, test_fonts::COLOUR_CHAR, &red), false),
            ("a glyph of layers in a gradient without ink", colored(layers, test_fonts::COLOUR_CHAR, &inkless(1.0)), false),
            ("a glyph of layers in a fading gradient without ink", colored(layers, test_fonts::COLOUR_CHAR, &inkless(0.0)), true),
            ("letters in a fading gradient without ink", of(faded_letters), false),
            ("an SVG glyph", colored(drawn, test_fonts::SVG_CHAR, &red), true),
            ("see-through", faded(false), false),
            ("see-through and underlined", faded(true), true),
            ("plain", of(plain.clone()), false),
            ("characters too thin to write as text", of(thin), true),
            ("ruby", of(ruby), true),
            ("stroked characters", of(stroked), true),
            ("filled and stroked", painted(None), false),
            ("filled and dashed", painted(Some(dash)), true),
        ] {
            // The tile, the type, its three bytes and the group of what is drawn beside it.
            assert_eq!([6, 10_000].map(|limit| fits(&art, false, limit)), [!outlines, true], "{name}");
        }
    }

    /// A line too long to be written as text is drawn as its outlines where the object's own fills and
    /// strokes stand in for the characters', so they count toward the tiles limit.
    #[test]
    fn a_line_left_out_of_the_text_counts_its_outlines_toward_the_tiles_limit() {
        use vectorcraft_doc::{CharStyle, FillLayer, TextObject};
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let line = "H".repeat(20_000);
        let solid = || AppearanceItem::Fill(FillLayer::new(red.clone()));
        let faded = || AppearanceItem::Fill(FillLayer { opacity: 0.5, ..FillLayer::new(red.clone()) });
        let stroked = || vec![solid(), AppearanceItem::Stroke(StrokeLayer::new(red.clone(), 0.1))];
        // Set large and scaled down, the end of the line is beyond the coordinate limit in the type's space.
        for (size, scale, left_out) in [(10.0, 1.0, false), (100_000.0, 1e-4, true)] {
            for (name, items) in [("filled and stroked", stroked()), ("see-through", vec![faded()])] {
                let mut t =
                    TextObject::point(craft_geom::Point::new(20.0, 50.0), &line, CharStyle { fill: Paint::None, size, ..CharStyle::default() });
                t.xf *= Affine::scale(scale);
                let appearance = Appearance { items, ..Default::default() }.into();
                let art = Node { appearance, ..Node::new(NodeId(1), NodeKind::Text(Box::new(t))) };
                let mut doc = Document::new(100.0, 100.0);
                let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
                doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Type", vec![Arc::new(art)]) });
                let settings = crate::PdfSettings::default();
                let fits = |limit: usize| {
                    let mut exporter = Exporter::new(&doc, &settings);
                    exporter.tile_work = vectorcraft_effects::TileWork::with_limit(limit);
                    exporter.tiles_fit(&doc.patterns[0], Affine::IDENTITY, Rect::new(20.0, 20.0, 60.0, 60.0))
                };
                // The tile, the type, its text and the group of what is drawn beside it. Each outline has
                // twelve points or more.
                assert_eq!([fits(20_003), fits(200_000), fits(2_000_000)], [!left_out, !left_out, true], "{name} at {size}");
            }
        }
    }

    /// A file without transparency holds no mask for the opacity of an overprinting paint, which then
    /// knocks out, with one warning however many paints do.
    #[test]
    fn a_see_through_overprinting_paint_knocks_out_where_there_are_no_masks() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
        use vectorcraft_color::{Color, Gradient, GradientPaint, GradientStop};

        let mut d = Document::new(20.0, 20.0);
        let page = Rect::new(0.0, 0.0, 20.0, 20.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), look);
        store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))];
        let diamond = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Diamond, stops))));
        let painted = |overprint: bool| {
            let mut fill = Node::path(NodeId(0), shapes::rectangle(page), Appearance::basic(diamond.clone(), Paint::None, 0.0));
            let row = fill.appearance.fill_mut().unwrap();
            (row.opacity, row.overprint) = (0.5, overprint);
            let line = shapes::line((2.0, 10.0).into(), (18.0, 10.0).into());
            let mut brushed = Node::path(NodeId(0), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            let row = brushed.appearance.stroke_mut().unwrap();
            (row.opacity, row.overprint, row.brush) = (0.5, overprint, Some("Dots".into()));
            [fill, brushed]
        };
        let settings = crate::PdfSettings::default();
        let cases = [
            ("a file with groups", (false, false), true, (0, true)),
            ("PDF 1.3", (true, false), true, (1, false)),
            ("a flattened page", (false, true), true, (1, false)),
            ("no overprint in PDF 1.3", (true, false), false, (0, false)),
        ];
        for (case, (pdf13, flattened), overprint, expected) in cases {
            for n in painted(overprint) {
                let mut exporter = Exporter::new(&d, &settings);
                (exporter.pdf13, exporter.flattened, exporter.overprint) = (pdf13, flattened, true);
                let mut pdf = krilla::Document::new();
                let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(20.0, 20.0).unwrap());
                let mut surface = Surface::page(written.surface(), 20.0);
                for _ in 0..2 {
                    exporter.node(&mut surface, &n, page, true);
                }
                surface.finish();
                written.finish();
                let warnings = exporter.warnings.iter().filter(|w| *w == OPACITY_KNOCKS_OUT).count();
                assert_eq!((warnings, exporter.masked), expected, "{case}: {:?}", exporter.warnings);
            }
        }

        // A stroke and its separate arrowhead overprint before the object's blend mode applies.
        let page = Rect::new(0.0, 0.0, 300.0, 100.0);
        let bp = shapes::line((0.0, 0.0).into(), (200.0, 0.0).into()).to_bezpath();
        let stroke = StrokeLayer {
            end_arrow: Some(vectorcraft_doc::Arrowhead::Triangle),
            ..StrokeLayer::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), 0.005)
        };
        let shape = stroke::for_writer_placed(&bp, FillRule::NonZero, &stroke, Affine::IDENTITY);
        assert!(matches!(shape.shape, WrittenShape::Fill(outlines) if outlines.len() > 1));
        for (overprint, plain_rgb, own_blend, effective) in [
            (true, false, BlendMode::Normal, true),
            (false, false, BlendMode::Normal, false),
            (true, true, BlendMode::Normal, false),
            (true, false, BlendMode::Multiply, false),
        ] {
            let stroke = StrokeLayer { blend: own_blend, ..stroke.clone() };
            for (shear, cover) in [(1.0, true), (1e8, false)] {
                let mut exporter = Exporter::new(&d, &settings);
                (exporter.overprint, exporter.plain_rgb) = (overprint, plain_rgb);
                let mut pdf = krilla::Document::new();
                let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(300.0, 100.0).unwrap());
                let mut surface = Surface::page(written.surface(), 100.0);
                surface.push_transform(&xf(Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0])));
                surface.push_blend_mode(blend(BlendMode::Multiply));
                let path = to_path(&surface, &bp).unwrap();
                PaintOverprint::Object(true).draw(&mut exporter, &mut surface, &stroke.paint, stroke.blend, |ex, s| {
                    ex.stroke_path(s, (&bp, &path), FillRule::NonZero, (&stroke, PaintOverprint::Object(true)), bp.bounding_box(), page);
                });
                surface.pop();
                surface.pop();
                surface.finish();
                written.finish();
                let warned = exporter.warnings.iter().any(|w| w == BLEND_KNOCKS_OUT);
                assert_eq!(
                    (exporter.masked, warned),
                    (effective && cover, effective && !cover),
                    "overprint {overprint}, RGB {plain_rgb}, {own_blend:?}, shear {shear}",
                );
            }
        }
    }

    /// The tiles in a knockout mask are counted apart from the visible ones. When the masks have no room
    /// for them, the group is written as a PDF knockout group, and the visible tiles stay.
    #[test]
    fn knockout_masks_take_no_room_from_the_visible_tiles_of_a_pattern() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
        let art = Arc::new(square(Rect::new(30.0, 30.0, 50.0, 50.0), red.clone()));
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![art]) });
        let tiled = square(Rect::new(20.0, 20.0, 60.0, 60.0), Paint::Pattern { pattern: "Large".into(), xf: Affine::IDENTITY });
        // The pattern fills the element, or the art of the opacity mask of a see-through one.
        let mut masked = square(Rect::new(20.0, 20.0, 60.0, 60.0), red.clone()).with_mask(Some(Box::new(OpacityMask::new(tiled.clone(), true))));
        masked.appearance.fill_mut().unwrap().opacity = 0.5;
        let settings = crate::PdfSettings::default();
        // One tile takes 6: one for the page and one for the mask of the square below.
        let rooms = [(6, 6, false), (6, 5, true), (5, 6, true)];
        let cases = [&tiled, &masked].into_iter().flat_map(|above| rooms.map(|room| (above, room, false)));
        // The page draws an opacity mask that is shared from what the knockout mask wrote of it.
        for (above, (visible, masks, knocks_out), shared) in cases.chain([(&masked, (0, 6, false), true)]) {
            let mut above = above.clone();
            above.opacity = 0.5;
            let mask = above.extras().mask.as_ref().filter(|_| shared).map(|m| m.id());
            let mut group = Node::group(NodeId(0), vec![Arc::new(square(Rect::new(10.0, 10.0, 70.0, 70.0), red.clone())), Arc::new(above)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(visible);
            exporter.mask_tile_work = vectorcraft_effects::TileWork::with_limit(masks);
            exporter.shared_masks.extend(mask.map(|id| (id, SharedMask { area: None, drawn: None })));
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &group, page, true);
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings.iter().any(|w| w == KNOCKOUT_SHAPES), knocks_out, "{visible}, {masks}: {:?}", exporter.warnings);
            assert_eq!(exporter.tile_work.left(), visible % 6, "{visible}, {masks}: the visible tile is written where it fits");
            assert_eq!(exporter.mask_tile_work.left(), if knocks_out { masks } else { 0 }, "{visible}, {masks}");
        }
    }

    /// The mask that a hidden sublayer of a knockout layer is drawn through has its own room for tiles: it
    /// takes none from the page or from the masks of visible art. Without enough of it, or on a page without
    /// room for the tiles, the sublayer has no mask, with a warning. A visible fill below the one in the mask
    /// keeps the tiles it has without it.
    #[test]
    fn the_mask_of_a_hidden_sublayer_takes_no_room_from_the_visible_tiles() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let layer = |children: Vec<Node>| {
            let mut layer = Node::layer(NodeId(0), "Layer", vectorcraft_doc::LayerColor::Preset(0));
            layer.children_mut().unwrap().extend(children.into_iter().map(Arc::new));
            layer
        };
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
        let art = Arc::new(square(Rect::new(30.0, 30.0, 50.0, 50.0), red.clone()));
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![art]) });
        let tiled = |r: Rect| square(r, Paint::Pattern { pattern: "Large".into(), xf: Affine::IDENTITY });
        let mut above = tiled(Rect::new(20.0, 42.0, 60.0, 60.0));
        above.opacity = 0.5;
        let hidden = Node { visible: false, ..layer(vec![square(Rect::new(10.0, 45.0, 70.0, 70.0), red)]) };
        let settings = crate::PdfSettings::default();
        // One tile takes 6: one for the page and one for the mask of the hidden sublayer. The second visible
        // fill is below the other and beside it.
        for (visible, hidden_room, beside, left_out) in [(6, 6, false, false), (6, 5, false, true), (5, 6, false, true), (6, 6, true, false)] {
            let case = format!("{visible}, {hidden_room}, a second fill: {beside}");
            let mut members = vec![hidden.clone(), above.clone()];
            if beside {
                members.insert(1, tiled(Rect::new(20.0, 20.0, 60.0, 38.0)));
            }
            let mut main = layer(members);
            main.knockout = vectorcraft_doc::Knockout::On;
            doc.layers = vec![main.into()];
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.layers = true;
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(visible);
            exporter.mask_tile_work = vectorcraft_effects::TileWork::with_limit(6);
            let tiles = vectorcraft_effects::TileWork::with_limit(hidden_room);
            exporter.unshown_mask_room = Some(UnshownMaskRoom { tiles, ..Default::default() });
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &doc.layers[0], page, true);
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings.iter().any(|w| w == KNOCKOUT_UNSHOWN), left_out, "{case}: {:?}", exporter.warnings);
            assert!(!exporter.warnings.iter().any(|w| w == KNOCKOUT_SHAPES), "{case}: {:?}", exporter.warnings);
            assert_eq!(exporter.tile_work.left(), visible % 6, "{case}: the visible tile is written where it fits");
            assert_eq!(exporter.mask_tile_work.left(), 6, "{case}: the room of the visible masks");
            let left = exporter.unshown_mask_room.as_ref().map(|room| room.tiles.left());
            assert_eq!(left, Some(if left_out { hidden_room } else { 0 }), "{case}");
            if beside {
                // Around the tile's art, a fill that has no tiles paints its one color.
                let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
                vectorcraft_testkit::raster::assert_rgb(&pixels, 25, 25, [255; 3], 4);
            }
        }
    }

    /// With room for one tile on the page and one in the masks, a pattern fill below another one in a
    /// knockout group is the one written in one color: its mask is cut to the tile of the other. With
    /// room for two, both keep their tiles, also where the upper one is in the masks of two elements.
    #[test]
    fn a_fill_that_knocks_out_the_ones_below_keeps_the_room_for_its_tiles() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
        let art = Arc::new(square(Rect::new(30.0, 30.0, 50.0, 50.0), red.clone()));
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![art]) });
        let large = Paint::Pattern { pattern: "Large".into(), xf: Affine::IDENTITY };
        let settings = crate::PdfSettings::default();
        for (between, room, flat) in [(false, 6, true), (true, 12, false)] {
            let mut above = square(Rect::new(20.0, 20.0, 60.0, 60.0), large.clone());
            above.opacity = 0.5;
            let mut elements = vec![Arc::new(square(Rect::new(10.0, 10.0, 70.0, 70.0), large.clone())), Arc::new(above)];
            if between {
                elements.insert(1, Arc::new(square(Rect::new(40.0, 40.0, 45.0, 45.0), red.clone())));
            }
            let mut group = Node::group(NodeId(0), elements);
            group.knockout = vectorcraft_doc::Knockout::On;
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(room);
            exporter.mask_tile_work = vectorcraft_effects::TileWork::with_limit(room);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &group, page, true);
            surface.finish();
            written.finish();
            assert!(!exporter.warnings.iter().any(|w| w == KNOCKOUT_SHAPES), "{:?}", exporter.warnings);
            assert_eq!(exporter.warnings.iter().any(|w| w == TILES_TOO_DETAILED), flat, "{:?}", exporter.warnings);
            assert_eq!((exporter.tile_work.left(), exporter.mask_tile_work.left()), (0, 0), "room for {room}");
            let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
            // Around the tile's art, only the one color paints.
            for at in [15, 25] {
                vectorcraft_testkit::raster::assert_rgb(&pixels, at, at, if flat { [255, 0, 0] } else { [255; 3] }, 4);
            }
        }
    }

    /// The masks of a knockout group in the art that a mask draws are written again for the page, which
    /// needs as much room in the masks. Without it, the outer group is written as a PDF knockout group.
    #[test]
    fn a_knockout_group_in_another_ones_masks_needs_room_for_its_own_masks_twice() {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let square = |r: Rect, fill: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
        let art = Arc::new(square(Rect::new(30.0, 30.0, 50.0, 50.0), red.clone()));
        doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![art]) });
        let large = Paint::Pattern { pattern: "Large".into(), xf: Affine::IDENTITY };
        let knockout = |below: Rect, mut above: Node| {
            above.opacity = 0.5;
            let mut group = Node::group(NodeId(0), vec![Arc::new(square(below, red.clone())), Arc::new(above)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            group
        };
        let inner = knockout(Rect::new(15.0, 15.0, 65.0, 65.0), square(Rect::new(20.0, 20.0, 60.0, 60.0), large));
        let group = knockout(Rect::new(10.0, 10.0, 70.0, 70.0), inner);
        let settings = crate::PdfSettings::default();
        // One tile takes 6: the mask of the outer square holds the inner group's tile and the tile of the
        // mask in it, and the page writes both again.
        for (masks, knocks_out) in [(18, false), (17, true), (12, true)] {
            let mut exporter = Exporter::new(&doc, &settings);
            exporter.tile_work = vectorcraft_effects::TileWork::with_limit(6);
            exporter.mask_tile_work = vectorcraft_effects::TileWork::with_limit(masks);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            exporter.node(&mut surface, &group, page, true);
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings.iter().any(|w| w == KNOCKOUT_SHAPES), knocks_out, "{masks}: {:?}", exporter.warnings);
            assert!(!exporter.warnings.iter().any(|w| w == TILES_TOO_DETAILED), "{masks}: {:?}", exporter.warnings);
            // The inner group keeps its mask in either case.
            assert_eq!((exporter.tile_work.left(), exporter.mask_tile_work.left()), (0, if knocks_out { masks - 6 } else { 0 }), "{masks}");
        }
    }

    /// A space sheared so far that the page can't be filled in it has no mask, which would hide the paint.
    #[test]
    fn a_see_through_overprinting_paint_keeps_its_group_where_a_mask_cannot_cover_the_page() {
        let d = Document::new(20.0, 20.0);
        let settings = crate::PdfSettings::default();
        for (shear, masked) in [(1.0, true), (1e8, false)] {
            let mut exporter = Exporter::new(&d, &settings);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(20.0, 20.0).unwrap());
            let mut surface = Surface::page(written.surface(), 20.0);
            surface.push_transform(&xf(Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0])));
            assert_eq!(exporter.push_paint_opacity(&mut surface, Rect::new(0.0, 0.0, 20.0, 20.0), 0.5, true), masked, "shear {shear}");
            surface.pop();
            surface.pop();
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings.contains(&OPACITY_KNOCKS_OUT.to_string()), !masked, "shear {shear}");
        }
    }

    /// An overprinting gradient without ink that fades, in an object with a blend mode, is a color without ink
    /// where its mask is painted. Where the mask holds nothing, the gradient is drawn itself, with a warning.
    #[test]
    fn a_fading_inkless_gradient_without_a_mask_is_drawn_itself_and_knocks_out() {
        use vectorcraft_color::{Gradient, GradientStop};

        let mut d = Document::new(20.0, 20.0);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let stops = [1.0, 0.0].map(|opacity| GradientStop { opacity, ..GradientStop::new(1.0 - opacity, NO_INK) });
        let own = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))));
        let page = Rect::new(0.0, 0.0, 20.0, 20.0);
        let settings = crate::PdfSettings::default();
        for (paints, expected) in [(true, (Some(Paint::solid(NO_INK)), true, false)), (false, (Some(own.clone()), false, true))] {
            let mut exporter = Exporter::new(&d, &settings);
            exporter.overprint = true;
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(20.0, 20.0).unwrap());
            let mut surface = Surface::page(written.surface(), 20.0);
            surface.push_blend_mode(blend(BlendMode::Screen));
            let mut drawn = None;
            PaintOverprint::Object(true).draw(&mut exporter, &mut surface, &own, BlendMode::Normal, |ex, s| {
                ex.without_ink(
                    s,
                    &own,
                    |ex, ms, g| paints && ex.fade(ms, g, page, page, true, page),
                    |ex, s, paint| drawn = ex.paint(s, paint, page).map(|_| paint.clone()),
                );
            });
            surface.pop();
            surface.finish();
            written.finish();
            let warned = exporter.warnings.iter().any(|w| w == GRADIENTS_KNOCK_OUT);
            assert_eq!((drawn, exporter.masked, warned), expected, "{:?}", exporter.warnings);
        }
    }

    /// On a plate, the paints of a see-through overprinting brush stroke whose art has a white that knocks out
    /// darken one by one through a mask of the stroke's opacity. In a space sheared so far that no mask can cover
    /// the page, they are in a group of that opacity, with a warning, because the mask would hide them.
    #[test]
    fn a_see_through_brush_stroke_on_a_plate_is_drawn_where_a_mask_cannot_cover_the_page() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
        let mut doc = Document::new(100.0, 100.0);
        doc.setup.discard_white_overprint = true;
        let [black, white] = [1.0, 0.0].map(|k| Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, k)));
        let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-8.0, -8.0, 8.0, 8.0)), Appearance::basic(black.clone(), white, 2.0));
        store(&mut doc, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, black, 4.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint, stroke.opacity) = (Some("Stamp".into()), true, 0.5);
        let line = Node::path(doc.alloc_id(), shapes::line((10.0, 40.0).into(), (90.0, 40.0).into()), look);
        let id = line.id;
        doc.insert(doc.default_layer(), 0, line).unwrap();
        let plate = crate::print::plate_document(&doc, &Default::default(), "Black");
        let line = plate.node(id).unwrap();
        let (path, stroke) = (line.path_data().unwrap().to_bezpath(), line.appearance.stroke().unwrap());
        let settings = crate::PdfSettings::default();
        for (shear, warned) in [(1.0, false), (1e8, true)] {
            let mut exporter = Exporter::new(&plate, &settings);
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(100.0, 100.0).unwrap());
            let mut surface = Surface::page(written.surface(), 100.0);
            surface.push_transform(&xf(Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0])));
            let page = Rect::new(0.0, 0.0, 100.0, 100.0);
            assert!(exporter.brush_art(&mut surface, (&path, None), stroke, page, PaintOverprint::Object(true), None));
            surface.pop();
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings.contains(&OPACITY_KNOCKS_OUT.to_string()), warned, "shear {shear}: {:?}", exporter.warnings);
        }
    }

    /// The pieces of an overprinting paint with a blend mode are in one group, with a warning where a mask
    /// can't cover the page. A file without groups, a paint that does not blend and one that is in a group in
    /// its blend mode have none.
    #[test]
    fn the_pieces_of_a_blending_paint_open_one_group_where_the_file_holds_groups() {
        let d = Document::new(20.0, 20.0);
        let settings = crate::PdfSettings::default();
        let page = Rect::new(0.0, 0.0, 20.0, 20.0);
        for (mode, shear, flattened, opened, warns) in [
            (BlendMode::Multiply, 1.0, false, 1, false),
            (BlendMode::Multiply, 1e8, false, 1, true),
            (BlendMode::Multiply, 1.0, true, 0, false),
            (BlendMode::Normal, 1.0, false, 0, false),
        ] {
            let mut exporter = Exporter::new(&d, &settings);
            exporter.flattened = flattened;
            let mut pdf = krilla::Document::new();
            let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(20.0, 20.0).unwrap());
            let mut surface = Surface::page(written.surface(), 20.0);
            surface.push_transform(&xf(Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0])));
            surface.push_blend_mode(blend(mode));
            let groups = [exporter.push_whole(&mut surface, page, true), exporter.push_whole(&mut surface, page, true)];
            assert_eq!(groups, [opened, 0], "{mode:?}, shear {shear}, flattened {flattened}");
            for _ in 0..opened + 2 {
                surface.pop();
            }
            surface.finish();
            written.finish();
            assert_eq!(exporter.warnings.contains(&BLEND_KNOCKS_OUT.to_string()), warns, "{mode:?}, shear {shear}, flattened {flattened}");
        }
    }

    /// A see-through object and a see-through pattern fill keep their groups in such a space too, and warn.
    #[test]
    fn a_see_through_object_and_pattern_fill_keep_their_groups_where_a_mask_cannot_cover_the_page() {
        let square = |fill: Paint| {
            let look = Appearance::basic(fill, Paint::None, 0.0);
            let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), look);
            n.appearance.fill_mut().unwrap().overprint = true;
            n
        };
        let cyan = || Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let mut d = Document::new(20.0, 20.0);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(square(cyan()))]));
        let mut object = square(cyan());
        object.opacity = 0.5;
        let mut tiled = square(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
        tiled.appearance.fill_mut().unwrap().opacity = 0.5;
        let blending = |opacity: f32| {
            let mut n = square(cyan());
            n.opacity = 0.5;
            let fill = n.appearance.fill_mut().unwrap();
            (fill.overprint, fill.blend, fill.opacity) = (false, BlendMode::Multiply, opacity);
            n
        };
        let mut opaque = blending(1.0);
        opaque.opacity = 1.0;
        let mut knockout = Node::group(NodeId(0), vec![Arc::new(opaque.clone())]);
        knockout.knockout = vectorcraft_doc::Knockout::On;
        let mut stroked = blending(0.0);
        let stroke = StrokeLayer { overprint: true, ..StrokeLayer::new(cyan(), 0.1) };
        stroked.appearance.items.push(AppearanceItem::Stroke(stroke));
        let mut clear = object.clone();
        clear.opacity = 0.0;
        // The fill only blends with the art below, whatever its overprint.
        let mut multiplied = blending(1.0);
        multiplied.appearance.fill_mut().unwrap().overprint = true;
        let settings = crate::PdfSettings::default();
        for (case, n, warning, sheared) in [
            ("the object", object, OPACITY_KNOCKS_OUT, 1),
            ("the object at 0%", clear, OPACITY_KNOCKS_OUT, 0),
            ("an overprinting fill that blends in an object", multiplied, OPACITY_KNOCKS_OUT, 0),
            ("the pattern fill", tiled, OPACITY_KNOCKS_OUT, 1),
            ("a fill that blends in an object", blending(1.0), BLENDING_STAYS_INSIDE, 1),
            ("a fill that blends in an opaque object", opaque, BLENDING_STAYS_INSIDE, 0),
            ("a fill that blends in an opaque knockout group", knockout, BLENDING_STAYS_INSIDE, 0),
            ("a fill that blends at 0%", blending(0.0), BLENDING_STAYS_INSIDE, 0),
            ("a fill that blends at 0% with an overprinting stroke", stroked, BLENDING_STAYS_INSIDE, 0),
        ] {
            for (shear, warnings) in [(1.0, 0), (1e8, sheared)] {
                let mut exporter = Exporter::new(&d, &settings);
                exporter.overprint = true;
                let mut pdf = krilla::Document::new();
                let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(20.0, 20.0).unwrap());
                let mut surface = Surface::page(written.surface(), 20.0);
                surface.push_transform(&xf(Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0])));
                exporter.node(&mut surface, &n, Rect::new(0.0, 0.0, 20.0, 20.0), true);
                surface.pop();
                surface.finish();
                written.finish();
                let warned = exporter.warnings.iter().filter(|w| *w == warning).count();
                assert_eq!(warned, warnings, "{case}, shear {shear}: {:?}", exporter.warnings);
            }
        }
    }

    /// The pieces of a clipping path that knock each other out share one opacity mask. When the
    /// knockout masks run out of symbol objects while they draw it, it is drawn again, whole, for the
    /// PDF knockout group written instead.
    #[test]
    fn a_shared_opacity_mask_left_incomplete_by_a_knockout_mask_is_drawn_again() {
        let piece = masked_piece(false, white_symbol_mask());
        let (pixels, masks) = draw_clip_pieces(vec![piece.clone(), piece]);
        vectorcraft_testkit::raster::assert_rgb(&pixels, 10, 10, [128, 128, 255], 4);
        assert_eq!(masks, 2, "in the knockout mask and for the page");
    }

    /// The mask that a clipping path's fill and stroke share stays drawn once when the knockout
    /// masks of the stroke pieces run out of symbol objects in another mask.
    #[test]
    fn a_shared_opacity_mask_drawn_before_the_knockout_masks_run_out_is_kept() {
        let shared = white_symbol_mask();
        let pieces = vec![masked_piece(false, shared.clone()), masked_piece(true, shared), masked_piece(true, white_symbol_mask())];
        assert_eq!(draw_clip_pieces(pieces).1, 3, "the shared mask once, and the other in the knockout mask and for the page");
    }

    /// An opacity mask that shows everything: an instance of the symbol "White".
    fn white_symbol_mask() -> OpacityMask {
        OpacityMask::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "White".into(), xf: Affine::IDENTITY }), true)
    }

    /// A 20 × 20 square with one blue fill, or one blue stroke, at 50% through `mask`.
    fn masked_piece(stroke: bool, mask: OpacityMask) -> Node {
        let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
        let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
        look.items = vec![if stroke {
            AppearanceItem::Stroke(StrokeLayer { opacity: 0.5, ..StrokeLayer::new(blue, 4.0) })
        } else {
            AppearanceItem::Fill(vectorcraft_doc::FillLayer { opacity: 0.5, ..vectorcraft_doc::FillLayer::new(blue) })
        }];
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look).with_mask(Some(Box::new(mask)))
    }

    /// Writes a knockout clip group whose clipping path is `pieces` on a 20 × 20 page, with no
    /// symbol objects left for its knockout masks. Returns the page drawn from the file, and the
    /// number of opacity masks the export drew.
    fn draw_clip_pieces(pieces: Vec<Node>) -> (vectorcraft_testkit::raster::Image, usize) {
        let mut doc = Document::new(20.0, 20.0);
        let page = Rect::new(0.0, 0.0, 20.0, 20.0);
        let white = Appearance::basic(Paint::solid(vectorcraft_color::Color::WHITE), Paint::None, 0.0);
        let art = Node::path(NodeId(0), shapes::rectangle(page), white);
        doc.symbols.push(Symbol { name: "White".into(), art: Arc::new(art), dynamic: false });
        let mut pieces = Node::group(NodeId(0), pieces.into_iter().map(Arc::new).collect());
        pieces.extras_mut().clip_pieces = true;
        let mut clip = Node::group(NodeId(0), vec![Arc::new(pieces)]);
        clip.set_clips(true);
        clip.knockout = vectorcraft_doc::Knockout::On;

        MASKS_DRAWN.set(0);
        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&doc, &settings);
        exporter.mask_symbol_nodes = vectorcraft_doc::MAX_SYMBOL_NODES;
        let mut pdf = krilla::Document::new();
        let mut written = pdf.start_page_with(krilla::page::PageSettings::from_wh(20.0, 20.0).unwrap());
        let mut surface = Surface::page(written.surface(), 20.0);
        exporter.node(&mut surface, &clip, page, true);
        surface.finish();
        written.finish();

        assert!(exporter.warnings.iter().any(|w| w == KNOCKOUT_SHAPES), "{:?}", exporter.warnings);
        let pixels = vectorcraft_testkit::raster::render_artboard(&crate::import(&pdf.finish().unwrap()).unwrap());
        (pixels, MASKS_DRAWN.get())
    }

    #[test]
    fn a_box_grows_by_the_rounding_of_the_space_its_art_is_written_in() {
        let own = Rect::new(16_384.0, 0.0, 16_384.000_9, 1.0);
        let enlarged = Affine::new([4096.0, 0.0, 0.0, 1.0, -4096.0 * 16_384.0, 0.0]);
        let shown = enlarged.transform_rect_bbox(own);
        // The file holds 16384 for the right edge.
        let moved = shown.x1 - (enlarged * craft_geom::Point::new(f64::from(own.x1 as f32), 0.0)).x;
        assert!(moved > 3.0 && placed_out(own, enlarged, shown).x1 >= shown.x1 + moved, "{moved}");
        assert_eq!(placed_out(own, Affine::IDENTITY, own), own);
        let near = Rect::new(-1000.0, 0.0, 1000.0, 10.0);
        assert_eq!(rounded_out(near), near);
    }

    #[test]
    fn symbols_that_hold_each_other_end_the_search_for_placed_documents() {
        let mut d = Document::new(10.0, 10.0);
        let instance = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/placed.vectorcraft"),
            key: "placed-1".into(),
            bounding: true,
            page_box: vectorcraft_doc::placed_document::PageBox::Crop,
            width: 4.0,
            height: 2.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let first = Node::group(NodeId(0), vec![instance("Second").into(), Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed))).into()]);
        for (name, art) in [("First", first), ("Second", instance("First")), ("Loop", instance("Loop"))] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        assert_eq!(symbols_placing(&d), HashSet::from(["First", "Second"]));
    }

    /// An instance of a dynamic symbol whose art holds an instance of the same symbol with the same
    /// appearance changes ends the search for brushed strokes where the art comes round again,
    /// after a few objects, instead of recursing until the stack runs out.
    #[test]
    fn a_dynamic_symbol_holding_itself_ends_the_brush_search() {
        let mut d = Document::new(200.0, 200.0);
        let instance = || {
            let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::translate((40.0, 0.0)) });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }];
            n
        };
        let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let art = Node::group(NodeId(0), vec![Arc::new(square), Arc::new(instance())]);
        d.symbols.push(Symbol { dynamic: true, name: "Loop".into(), art: Arc::new(art) });
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        let mut search = BrushSearch::new(&symbols, &brushes, &periods);
        assert!(!search.node(&instance(), true, 0));
        assert!(!search.exhausted);
        assert!(MAX_KNOCKOUT_MASK_OBJECTS - search.left < 10, "{} objects", MAX_KNOCKOUT_MASK_OBJECTS - search.left);
    }

    /// A group of 1,000 instances of a dynamic symbol whose art holds 100 squares, each instance
    /// with appearance changes of its own: copying and looking through every instance's art would
    /// take about 203,000 objects, and the search stops when [`MAX_KNOCKOUT_MASK_OBJECTS`] are
    /// used, counting as a brush. With the same changes on every instance, the art is copied
    /// once.
    #[test]
    fn the_brush_search_stops_within_its_object_limit() {
        let mut d = Document::new(200.0, 200.0);
        let square =
            Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::basic(Paint::None, Paint::None, 0.0)));
        d.symbols.push(Symbol { dynamic: true, name: "Dots".into(), art: Arc::new(Node::group(NodeId(0), vec![square; 100])) });
        let group = |distinct: bool| {
            let instances = (0..1000u32)
                .map(|i| {
                    let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY });
                    let path = if distinct { vec![0, i] } else { vec![0] };
                    n.extras_mut().symbol_overrides = vec![SymbolOverride { path, opacity: Some(0.5), ..Default::default() }];
                    Arc::new(n)
                })
                .collect();
            Node::group(NodeId(0), instances)
        };
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        let mut search = BrushSearch::new(&symbols, &brushes, &periods);
        assert!(search.node(&group(true), true, 0));
        assert!(search.exhausted);
        assert_eq!(search.left, 0);
        let mut search = BrushSearch::new(&symbols, &brushes, &periods);
        assert!(!search.node(&group(false), true, 0));
        assert!(!search.exhausted);
        // The group, the 1,000 instances, and one copy of the art counted and looked through.
        assert_eq!(MAX_KNOCKOUT_MASK_OBJECTS - search.left, 1 + 1000 + 101 + 101);
    }

    /// Whether an overprinting white in a symbol mixes with the art below under Discard White
    /// Overprint depends on the color each instance gives it, also when one search looks through
    /// instances of both kinds.
    #[test]
    fn a_symbols_overprinting_white_mixes_only_in_instances_that_recolor_it() {
        use vectorcraft_color::Color;

        let mut d = Document::new(20.0, 20.0);
        assert!(d.setup.discard_white_overprint);
        let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), white);
        art.appearance.fill_mut().unwrap().overprint = true;
        d.symbols.push(Symbol { dynamic: true, name: "White".into(), art: Arc::new(art) });
        let varnish = Paint::Solid { color: Color::WHITE, swatch: Some("Varnish".into()), tint: 1.0 };
        d.swatches.push(vectorcraft_color::Swatch { name: "Varnish".into(), paint: Paint::solid(Color::WHITE), global: true, spot: true });
        let instance = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "White".into(), xf: Affine::IDENTITY });
        let mut varnished = instance();
        varnished.appearance.items = vec![AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(varnish))];
        let stained = |color: Color, amount: f32| {
            let mut n = instance();
            let stain = vectorcraft_doc::FillLayer { opacity: amount, ..vectorcraft_doc::FillLayer::new(Paint::solid(color)) };
            n.appearance.items = vec![AppearanceItem::Fill(stain)];
            n
        };
        let sampled = |color: Color| {
            let mut n = instance();
            n.extras_mut().repeater_color = Some(Box::new(Paint::solid(color)));
            n
        };
        let changed = |mut n: Node| {
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![], opacity: Some(1.0), ..Default::default() }];
            n
        };
        let painted = |color: Color| {
            let mut n = instance();
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![], fill: Some(Paint::solid(color)), ..Default::default() }];
            n
        };
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let cases = [
            ("unchanged", instance(), false),
            ("stained blue", stained(blue, 1.0), true),
            ("stained white", stained(Color::WHITE, 1.0), false),
            ("stained in a white spot ink", varnished, true),
            ("tinted blue", stained(blue, 0.5), true),
            ("tinted white", stained(Color::WHITE, 0.5), false),
            ("sampled blue", sampled(blue), true),
            ("sampled white", sampled(Color::WHITE), false),
            ("painted blue", painted(blue), true),
            ("painted white", painted(Color::WHITE), false),
            ("changed and stained blue", changed(stained(blue, 1.0)), true),
            ("changed and stained white", changed(stained(Color::WHITE, 1.0)), false),
        ];
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        let mut search = BrushSearch { overprints: true, ..BrushSearch::new(&symbols, &brushes, &periods) };
        for (case, n, mixes) in &cases {
            search.mixes = false;
            assert!(!search.node(n, true, 0), "{case}");
            assert_eq!(search.mixes, *mixes, "{case}");
        }
    }

    /// An object that isolates blending is written in a group when something in it blends, or overprints
    /// in the file, and then does not mix with the art below it. An image that overprints as a whole
    /// gets no group and mixes.
    #[test]
    fn an_object_mixes_unless_it_is_written_in_an_isolated_group() {
        use vectorcraft_color::Color;

        let mut d = Document::new(20.0, 20.0);
        let square = |blend: BlendMode, overprint: bool| {
            let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), blue);
            let fill = n.appearance.fill_mut().unwrap();
            (fill.blend, fill.overprint) = (blend, overprint);
            n
        };
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(BlendMode::Multiply, false)) });
        d.symbols.push(Symbol { dynamic: false, name: "Inks".into(), art: Arc::new(square(BlendMode::Normal, true)) });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(square(BlendMode::Multiply, false))]));
        d.patterns.push(vectorcraft_doc::PatternDef::new(
            "Inked Tile",
            vec![Arc::new(square(BlendMode::Normal, true)), Arc::new(square(BlendMode::Multiply, false))],
        ));
        let instance = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        // The blend mode of the fill that stains an instance is not drawn.
        let mut stained = instance("Inks");
        stained.appearance = square(BlendMode::Multiply, false).appearance;
        // An overprinting fill under tiles that blend, `x` to the right. Placed too far away for a
        // tiling pattern, they are written one by one.
        let far = 2.0 * super::super::exporter::MAX_COORD;
        let tiled = |x: f64, opacity: f32| {
            let mut n = square(BlendMode::Normal, true);
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((x, 0.0)) });
            fill.opacity = opacity;
            n.appearance.items.push(AppearanceItem::Fill(fill));
            n
        };
        // An overprinting fill under a blending stroke `width` wide.
        let stroked = |width: f64| {
            let mut n = square(BlendMode::Normal, true);
            let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), width);
            stroke.blend = BlendMode::Multiply;
            n.appearance.items.push(AppearanceItem::Stroke(stroke));
            n
        };
        let mut image = Node::new(
            NodeId(0),
            NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                key: "gray".into(),
                width: 20,
                height: 20,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        image.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        image.extras_mut().colorize_overprint = true;
        // The same image with a blending fill, which an image draws only in a shape of its own.
        let filled = |shaped: bool| {
            let mut n = image.clone();
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            fill.blend = BlendMode::Multiply;
            if shaped {
                fill.effects.push(vectorcraft_doc::Effect { id: "convertToShape.rectangle".into(), params: serde_json::json!({}), visible: true });
            }
            n.appearance.items.push(AppearanceItem::Fill(fill));
            n
        };
        // What the object draws, whether it blends, and whether it keeps what mixes in it inside when it
        // isolates blending.
        let cases = [
            ("an image with a fill it does not draw", filled(false), false, false),
            ("an image with a blending fill in a shape", filled(true), true, true),
            ("a blending stroke", stroked(2.0), true, true),
            ("a blending stroke without a width", stroked(0.0), false, true),
            ("a blending fill", square(BlendMode::Multiply, false), true, true),
            ("an overprinting fill", square(BlendMode::Normal, true), false, true),
            ("a blending fill that overprints", square(BlendMode::Multiply, true), true, true),
            ("a symbol that blends", instance("Art"), true, true),
            ("a symbol that overprints", instance("Inks"), false, true),
            ("a stained symbol that overprints", stained, false, true),
            ("tiles that blend", tiled(0.0, 1.0), true, true),
            ("translucent tiles that blend", tiled(0.0, 0.5), true, true),
            ("tiles that blend, one by one", tiled(far, 1.0), true, true),
            ("an image that overprints as a whole", image.clone(), false, false),
        ];
        // Translucent tiles written one by one are in a group of their own, which keeps their blending.
        // The object opens one for its overprint.
        let mut translucent = tiled(far, 0.5);
        translucent.isolate = true;
        let settings = crate::PdfSettings::default();
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        for overprints in [false, true] {
            let mut exporter = Exporter::new(&d, &settings);
            exporter.overprint = overprints;
            let mut search = BrushSearch { overprints, ..BrushSearch::new(&symbols, &brushes, &periods) };
            for (case, n, blends, inside) in &cases {
                let mut n = n.clone();
                for isolate in [false, true] {
                    n.isolate = isolate;
                    let (mixes, grouped) = (*blends || overprints, isolate && *inside);
                    let case = format!("{case}, overprints {overprints}, isolate {isolate}");
                    assert_eq!(exporter.isolates_paints(&n), mixes && grouped, "{case}");
                    search.mixes = false;
                    assert!(!search.node(&n, true, 0), "{case}");
                    assert_eq!(search.mixes, mixes && !grouped, "{case}");
                }
            }
            assert_eq!(exporter.isolates_paints(&translucent), overprints);
            search.mixes = false;
            assert!(!search.node(&translucent, true, 0), "overprints {overprints}");
            assert!(!search.mixes, "overprints {overprints}");
        }
        let mut search = BrushSearch { overprints: true, ..BrushSearch::new(&symbols, &brushes, &periods) };
        let hidden_under_tiles = |pattern: &str| {
            let mut n = square(BlendMode::Normal, true);
            n.opacity = 0.5;
            n.appearance.fill_mut().unwrap().visible = false;
            let fill = vectorcraft_doc::FillLayer::new(Paint::Pattern { pattern: pattern.into(), xf: Affine::IDENTITY });
            n.appearance.items.push(AppearanceItem::Fill(fill));
            n
        };
        let (blending, inked) = (hidden_under_tiles("Tile"), hidden_under_tiles("Inked Tile"));
        for (n, mixes) in [(&blending, false), (&inked, true), (&blending, false), (&inked, true)] {
            search.mixes = false;
            assert!(!search.node(n, true, 0));
            assert_eq!(search.mixes, mixes);
        }
        // A flattened page that keeps overprinting as a setting of the paint opens no group for it, so it
        // mixes with what is below it.
        let mut exporter = Exporter::new(&d, &settings);
        (exporter.overprint, exporter.flattened) = (true, true);
        let ungrouped = !exporter.groups_overprints();
        let mut search = BrushSearch { overprints: true, ungrouped, ..BrushSearch::new(&symbols, &brushes, &periods) };
        for mut n in [square(BlendMode::Normal, true), instance("Inks"), translucent] {
            n.isolate = true;
            assert!(!exporter.isolates_paints(&n));
            search.mixes = false;
            assert!(!search.node(&n, true, 0));
            assert!(search.mixes);
        }
    }

    /// How deep in pattern tiles a symbol is drawn decides whether an object in its art opens a group,
    /// and one brush search answers for each depth the symbol is drawn at. Tiles written one by one
    /// count as a level too, as in the writer.
    #[test]
    fn the_brush_search_answers_for_each_depth_a_symbol_is_drawn_at() {
        use super::super::exporter::MAX_COORD;
        use vectorcraft_color::Color;
        use vectorcraft_doc::pattern::MAX_TILE_DEPTH;

        let mut d = Document::new(20.0, 20.0);
        let square =
            |paint: Paint| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0));
        let blue = || Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let pattern = |name: &str, x: f64| Paint::Pattern { pattern: name.into(), xf: Affine::translate((x, 0.0)) };
        let mut blending = square(blue());
        blending.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(blending)]));
        // An isolating object with an overprinting fill under translucent tiles that blend. It opens a
        // group only where the tiles are not nested too deep: the one paint they are written in there
        // does not blend at 50%.
        let mut inner = square(blue());
        inner.isolate = true;
        inner.appearance.fill_mut().unwrap().overprint = true;
        let mut fill = vectorcraft_doc::FillLayer::new(pattern("Tile", 0.0));
        fill.opacity = 0.5;
        inner.appearance.items.push(AppearanceItem::Fill(fill));
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(inner.clone()) });
        let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Outer", vec![Arc::new(instance.clone())]));

        let settings = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&d, &settings);
        for (depth, grouped) in [(MAX_TILE_DEPTH - 1, true), (MAX_TILE_DEPTH, false)] {
            exporter.pattern_depth = depth;
            assert_eq!(exporter.isolates_paints(&inner), grouped, "{depth} tiles deep");
        }

        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        // Where overprinting opens no group for an isolating object, as with this exporter.
        assert!(!exporter.groups_overprints());
        let mut search =
            BrushSearch { overprints: true, ungrouped: true, pattern_depth: MAX_TILE_DEPTH - 1, ..BrushSearch::new(&symbols, &brushes, &periods) };
        // Tiles placed too far away for a tiling pattern are written one by one.
        for (case, n, mixes) in [
            ("the symbol", instance, false),
            ("a tiling pattern", square(pattern("Outer", 0.0)), true),
            ("tiles one by one", square(pattern("Outer", 2.0 * MAX_COORD)), true),
        ] {
            search.mixes = false;
            assert!(!search.node(&n, true, 0), "{case}");
            assert_eq!(search.mixes, mixes, "{case}");
        }
    }

    /// The brush search looks through a pattern nested too deep for its tiles as the one paint it is
    /// written in, which draws no brush, and blends only in an opaque fill.
    #[test]
    fn the_brush_search_takes_a_pattern_nested_too_deep_as_its_one_paint() {
        use vectorcraft_color::Color;
        use vectorcraft_doc::pattern::MAX_TILE_DEPTH;

        let mut d = Document::new(40.0, 20.0);
        let square =
            |paint: Paint| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0));
        let art = |blend: BlendMode, overprint: bool| {
            let mut n = square(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
            let fill = n.appearance.fill_mut().unwrap();
            (fill.blend, fill.overprint) = (blend, overprint);
            vec![Arc::new(n)]
        };
        d.patterns.push(vectorcraft_doc::PatternDef::new("plain", art(BlendMode::Normal, false)));
        d.patterns.push(vectorcraft_doc::PatternDef::new("overprints", art(BlendMode::Normal, true)));
        d.patterns.push(vectorcraft_doc::PatternDef::new("multiplies", art(BlendMode::Multiply, false)));
        d.patterns.push(vectorcraft_doc::PatternDef::new("brushed", vec![Arc::new(brushed_art().1)]));
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        for (name, opacity, mixes) in [
            ("plain", 1.0, false),
            ("overprints", 1.0, true),
            ("overprints", 0.5, true),
            ("multiplies", 1.0, true),
            ("multiplies", 0.5, false),
            ("brushed", 1.0, false),
        ] {
            let mut n = square(Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY });
            n.appearance.fill_mut().unwrap().opacity = opacity;
            let search = |pattern_depth: u32| BrushSearch { overprints: true, pattern_depth, ..BrushSearch::new(&symbols, &brushes, &periods) };
            let mut deep = search(MAX_TILE_DEPTH);
            assert!(!deep.node(&n, true, 0), "{name} at {opacity}");
            assert_eq!(deep.mixes, mixes, "{name} at {opacity}");
            assert_eq!(search(MAX_TILE_DEPTH - 1).node(&n, true, 0), name == "brushed", "{name} at {opacity}, within the limit");
        }
    }

    /// The brush search counts how the one paint that a tiling pattern may be written as mixes with the art
    /// below it: not at all where the art of the tile isolates its blending. It still finds brushes in the
    /// tiles.
    #[test]
    fn the_one_paint_of_isolated_tile_art_mixes_with_nothing_below() {
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        for (name, width, height) in
            [("Near", 10.0, 4.0), ("Wide", 500.0, 4.0), ("Open", 500.0, 4.0), ("Refused", 6_000.0, 6_000.0), ("Brushed", 500.0, 4.0)]
        {
            let mut art = Node::path(
                doc.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, width, height)),
                Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0),
            );
            art.isolate = name != "Open";
            let fill = art.appearance.fill_mut().unwrap();
            (fill.blend, fill.overprint) = (BlendMode::Screen, true);
            let mut art = vec![Arc::new(art)];
            if name == "Brushed" {
                art.push(Arc::new(brushed_art().1));
            }
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, art) });
        }
        let settings = crate::PdfSettings::default();
        let mut ex = Exporter::new(&doc, &settings);
        ex.overprint = true;
        for name in ["Near", "Wide", "Refused", "Brushed"] {
            let pattern = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
            for opacity in [0.5, 1.0] {
                let mut search = ex.brush_search();
                assert_eq!(search.paint(&pattern, opacity, 0), name == "Brushed", "{name} at {opacity}");
                assert_eq!((search.mixes, search.blends), (false, false), "{name} at {opacity}");
            }
        }
        let mut search = ex.brush_search();
        assert!(!search.paint(&Paint::Pattern { pattern: "Open".into(), xf: Affine::IDENTITY }, 1.0, 0));
        assert_eq!((search.mixes, search.blends), (true, true), "without Isolate Blending");
    }

    /// A symbol whose art draws no patterns is looked through once, however deep under tiling
    /// patterns its instances are drawn.
    #[test]
    fn art_without_patterns_is_searched_once_for_every_pattern_depth() {
        let mut d = Document::new(20.0, 20.0);
        let square = |paint: Paint| {
            let look = Appearance::basic(paint, Paint::None, 0.0);
            Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look))
        };
        d.symbols.push(Symbol { dynamic: false, name: "Dots".into(), art: Arc::new(Node::group(NodeId(0), vec![square(Paint::None); 100])) });
        let instance = Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY }));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![instance.clone()]));
        let tiled = square(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
        let group = Node::group(NodeId(0), vec![instance, tiled]);
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        let mut search = BrushSearch::new(&symbols, &brushes, &periods);
        assert!(!search.node(&group, true, 0));
        // The group, the instance, the symbol's art, the square and the instance in its tiles.
        assert_eq!(MAX_KNOCKOUT_MASK_OBJECTS - search.left, 1 + 1 + 101 + 1 + 1);
    }

    #[test]
    fn sampled_shades_share_knockout_brush_search_work() {
        let (mut d, brushed, _) = brushed_art();
        d.patterns.push(vectorcraft_doc::PatternDef::new("Brushed Tile", vec![Arc::new(brushed)]));
        let mut square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art());
        square.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Brushed Tile"));
        let square = Arc::new(square);
        d.symbols.push(Symbol { dynamic: true, name: "Dots".into(), art: Arc::new(Node::group(NodeId(0), vec![square; 256])) });
        let instance = || {
            let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Dots".into(), xf: Affine::IDENTITY });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }];
            n
        };
        let copies = (0..256)
            .map(|i| {
                let mut n = instance();
                n.extras_mut().repeater_color = Some(Box::new(Paint::solid(vectorcraft_color::Color::Gray { k: i as f32 / 255.0 })));
                Arc::new(n)
            })
            .collect();
        let mut group = Node::group(NodeId(0), copies);
        let symbols = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        let below = &d.symbols[0].art.children().unwrap()[0];
        let measured = || Measured { bounds: below.geometric_bounds(), members: vec![], layers: vec![] };
        group.opacity = 0.5;
        let masks = |group: &Node| {
            let search = BrushSearch::new(&symbols, &brushes, &periods);
            knockout_masks(search, &[(below.as_ref(), measured()), (group, measured())], None, false).map(|m| m.above)
        };
        assert_eq!(masks(&group), Ok(vec![vec![1], vec![]]), "the solid samples replace the brushed paint and fit the knockout budget");

        group.children_mut().unwrap().push(Arc::new(instance()));
        assert_eq!(masks(&group), Err(KNOCKOUT_BRUSHES), "an otherwise identical unsampled copy still draws the brushed paint");
    }

    /// A piece of a warped image whose triangle is empty knocks nothing out, also of art that covers the
    /// origin of the page.
    #[test]
    fn a_warped_piece_without_an_outline_knocks_out_no_art_at_the_origin() {
        let d = Document::new(20.0, 20.0);
        let square = |half: f64| shapes::rectangle(Rect::new(-half, -half, half, half));
        let look = || Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let path = |outline| Arc::new(Node::path(NodeId(0), outline, look()));
        let below = path(square(5.0));
        let (symbols, brushes) = (d.symbol_boxes(), vectorcraft_brush::BrushLookup::default());
        let periods = PeriodCopies::default();
        let measured = || Measured { bounds: Some(Rect::new(-5.0, -5.0, 5.0, 5.0)), members: vec![], layers: vec![] };
        for (outline, above) in [(square(3.0), vec![vec![1], vec![]]), (craft_geom::PathData::default(), vec![vec![], vec![]])] {
            let mut piece = Node::new(NodeId(0), NodeKind::Group { children: vec![path(outline), path(square(4.0))], clip: true });
            piece.extras_mut().warp_piece = true;
            let elements = [(&*below, measured()), (&piece, measured())];
            let masks = knockout_masks(BrushSearch::new(&symbols, &brushes, &periods), &elements, None, false);
            assert_eq!(masks.map(|m| m.above), Ok(above));
        }
    }

    /// A placed file read as one square with a 3 pt brushed stroke.
    fn brushed_art() -> (Document, Node, Rect) {
        let mut d = Document::new(40.0, 20.0);
        d.layers.clear();
        let mut st = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 3.0);
        st.brush = Some("3 pt. Round".into());
        let mut square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        square.appearance.items.push(AppearanceItem::Stroke(st));
        let art = Node::group(NodeId(0), vec![Arc::new(square)]);
        (d, art, Rect::new(0.0, 0.0, 40.0, 20.0))
    }

    /// A placed document is drawn as the art read from its file, and the brushed strokes in that
    /// art count.
    #[test]
    fn brushed_strokes_in_a_placed_documents_art_count() {
        let mut d = Document::new(200.0, 200.0);
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/placed.vectorcraft"),
            key: "placed-1".into(),
            bounding: false,
            page_box: vectorcraft_doc::placed_document::PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        // The art the export reads for it before drawing (`Document::with_placed_art`).
        let blob = vectorcraft_doc::ImageBlob::new("application/json", vec![]);
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), brushed_art());
        d.images.insert(placed.key.clone(), blob);
        vectorcraft_brush::scope_placed_brushes(&mut d);
        d.mount_placed_resources([placed.clone()]);
        let n = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed)));
        let brushes = vectorcraft_brush::BrushLookup::default();
        let periods = PeriodCopies::default();
        assert!(BrushSearch::new(&d.symbol_boxes(), &brushes, &periods).node(&n, true, 0));
    }
}
