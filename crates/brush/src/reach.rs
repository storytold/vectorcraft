//! How far brush art can paint past the path it follows, measured from the brush definition.
//!
//! The renderer and the exports leave this room when they cull a brushed path, so it is never less
//! than what [`crate::stroke_pieces`] paints for a stroke. It can be more: it holds the largest
//! size, scatter and width a brush can take, whatever the stroke draws.

use std::rc::Rc;

use craft_geom::{Affine, BezPath, PathEl, Point, Rect};
use vectorcraft_doc::{
    Appearance, AppearanceItem, MAX_COORD, Node, NodeKind, StrokeLayer, SymbolBoxes,
    brush_room::{self, Reshaping},
    image_quad::max_stretch,
};

use crate::warp::TRACK_TOL;
use crate::{
    ArtBrush, ArtScale, Bristle, Brush, BrushKind, BrushLookup, Calligraphic, CornerSource, Direction, PatternBrush, PatternFit, Scatter, Variation,
    file_stroke, node_bezpath, stored_brush, stroke_weight, track, with_stroke_settings,
};

/// The farthest brush art is taken to reach, whatever its definition says: the extent of a
/// standard canvas.
const MOST: f64 = MAX_COORD;

/// The room left past what a definition gives, for flattened curves and rounded sizes.
const SLACK: f64 = 8.0;

/// The largest tangent of half the turn that corner tiles are placed by. A sharper turn, where
/// `1 + cos(turn)` is below 1e-3, gets no automatic corner tile and moves other tiles no farther.
const SHARPEST: f64 = 44.73;

/// The room brush art takes past its path, in the parts that a symbol instance scales in different
/// ways.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    /// The part that follows the stroke weight.
    fixed: f64,
    /// The part that follows the stroke weight and the length of the path.
    length: f64,
    /// The part that follows the stroke weight and the turns of the path at its corners.
    corner: f64,
    /// [`Self::corner`] at the sharpest corner that brush art covers.
    corner_most: f64,
    /// Can the art have live effects, which the other parts leave out ([`can_draw_effects`])?
    effects: bool,
}

impl Room {
    /// The largest of each part of `self` and `other`.
    pub fn max(self, other: Room) -> Room {
        Room {
            fixed: self.fixed.max(other.fixed),
            length: self.length.max(other.length),
            corner: self.corner.max(other.corner),
            corner_most: self.corner_most.max(other.corner_most),
            effects: self.effects || other.effects,
        }
    }

    /// The room for art of the symbol named `name` once its instance `inst` places it: the art's
    /// strokes keep their weights but for the instance's own stroke scale, its paths stretch as `xf`
    /// places them, and its corners can turn more sharply unless every direction stretches alike and
    /// the effects of `inst` keep them.
    pub fn placed_by(self, symbols: &SymbolBoxes, inst: &Node, name: &str, xf: Affine) -> Room {
        self.placed_at(symbols, inst, (name, xf), inst.art_stroke_scale())
    }

    /// [`Self::placed_by`], with the strokes `weight` times (at least 1) as heavy as in the art.
    pub fn placed_at(self, symbols: &SymbolBoxes, inst: &Node, (name, xf): (&str, Affine), weight: f64) -> Room {
        let [a, b, c, d, ..] = xf.as_coeffs();
        let (stretch, area) = (max_stretch(xf), (a * d - b * c).abs());
        let even = (stretch * stretch - area).abs() <= 1e-6 * stretch * stretch && symbols.slice_map(name, xf).is_none();
        self.scaled(weight.max(1.0), symbols.placed_stretch(name, xf), even).inside(Reshaping::of(inst))
    }

    /// The room for the art of strokes `weight` times as heavy along paths up to `stretch` times as
    /// long. The corners of the paths keep their turns when `even`, and otherwise can turn as
    /// sharply as brush art covers.
    pub fn scaled(self, weight: f64, stretch: f64, even: bool) -> Room {
        Room {
            fixed: self.fixed * weight,
            length: self.length * weight * stretch,
            corner: if even { self.corner } else { self.corner_most } * weight,
            corner_most: self.corner_most * weight,
            effects: self.effects,
        }
    }

    /// The room in objects that do `around` to the corners of the art in them.
    pub fn inside(self, around: Reshaping) -> Room {
        if around == Reshaping::Keeps { self } else { Room { corner: self.corner_most, ..self } }
    }

    /// Can the brush art have live effects? They can paint past the room, which leaves them out.
    pub fn can_have_effects(self) -> bool {
        self.effects
    }

    /// Does a part of the room follow the turns of corners in the path?
    pub fn has_corners(self) -> bool {
        self.corner > 0.0
    }

    /// This room, with the part that follows the stroke weight raised until [`Self::past`] is at
    /// least `past`.
    pub fn holding(self, past: f64) -> Room {
        Room { fixed: self.fixed + (past - self.past()).max(0.0), ..self }
    }

    /// How far past its path brush art with this room can paint, by its definition alone: 0
    /// without brush art, and never past the extent of a standard canvas.
    pub fn past(self) -> f64 {
        let past = self.fixed + self.length + self.corner.min(self.corner_most);
        if past < MOST { past } else { MOST }
    }

    /// How far brush art with this room can paint past a path whose widest stroke is `width`
    /// (at least 1) and whose corners send its edges out to points `tip` times as far
    /// ([`brush_room::tip`]): what [`Self::past`] gives, never less than [`brush_room::room`], and never
    /// past the extent of a standard canvas.
    pub fn reach(self, width: f64, tip: f64) -> f64 {
        let art = self.fixed + self.length + SLACK;
        let points = if brush_room::is_corner(tip) { art * tip } else { art };
        let reach = (self.past() + SLACK).max(points).max(brush_room::room(width, tip));
        if reach < MOST { reach } else { MOST }
    }
}

/// How far brush art can paint past the visual box of `n`, when `n` has a visible brushed stroke
/// with a paint: what the definitions of its brushes give ([`room`]), and at least the
/// [`brush_room::room`] of the widest stroke of `n` ([`StrokeLayer::brush_weight`]), at the corners
/// its brushed strokes turn at ([`brush_room::tip`]). 0 when it has none, as a brushed stroke
/// without a paint draws no brush art. Drawable type-path strokes count too. A brush the document
/// lacks draws a plain stroke, so only the least room is left for it. Live effects in the brush art can
/// paint farther ([`reach_and_effects`] tells when it can have them): the renderer and the exports add
/// their reach when they cull.
pub fn reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    reach_inside(symbols, n, Reshaping::Keeps)
}

/// [`reach`] of `n` in objects that do `around` to the corners of the art in them.
pub fn reach_inside(symbols: &SymbolBoxes, n: &Node, around: Reshaping) -> f64 {
    reach_and_effects(symbols, n, around).0
}

/// [`reach_inside`], and whether the brush art can have live effects ([`Room::can_have_effects`]).
pub fn reach_and_effects(symbols: &SymbolBoxes, n: &Node, around: Reshaping) -> (f64, bool) {
    widest_painted(n).map_or((0.0, false), |w| {
        let room = room(symbols, n).inside(around);
        (room.reach(w, around.tip(brush_room::tip(n))), room.can_have_effects())
    })
}

/// [`reach`] of `n` without the room for the points brush art runs to at corners.
pub fn edge_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    widest_painted(n).map_or(0.0, |w| room(symbols, n).reach(w, 1.0))
}

/// The widest stroke of `n`, and at least 1, when it has a visible brushed stroke with a paint.
fn widest_painted(n: &Node) -> Option<f64> {
    let frame = n.type_path_shape();
    let rows = [Some(&*n.appearance), frame.as_ref().map(|shape| &*shape.appearance)];
    let painted = rows.into_iter().flatten().any(|a| painted_brushes(a).next().is_some());
    painted.then(|| rows.into_iter().flatten().flat_map(strokes).map(StrokeLayer::brush_weight).fold(1.0, f64::max))
}

/// The largest [`reach`] of `n` and of the objects in it: the members of its groups, layers and
/// live objects. Of a group or layer with a clipping path only the clipping path counts, as the
/// clip keeps its members' brush art inside it. A compound path counts its own strokes only, as
/// it is painted with its own appearance and not its paths'. Corners that effects of the groups,
/// layers and live objects around a stroke can give it count ([`Reshaping`]). Symbol art is not
/// looked into ([`SymbolBoxes::with_brush_art`] measures it with [`instance_reach`]).
pub fn reach_within(symbols: &SymbolBoxes, n: &Node) -> f64 {
    reach_within_inside(symbols, n, Reshaping::Keeps)
}

fn reach_within_inside(symbols: &SymbolBoxes, n: &Node, around: Reshaping) -> f64 {
    let members = match &n.kind {
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => n.clipping_path().map(std::slice::from_ref).unwrap_or_default(),
        NodeKind::Compound { .. } => &[],
        _ => n.children().map_or(&[][..], |c| &c[..]),
    };
    let own = reach_inside(symbols, n, around);
    if members.is_empty() {
        return own;
    }
    let around = around.max(Reshaping::of(n));
    members.iter().map(|c| reach_within_inside(symbols, c, around)).fold(own, f64::max)
}

/// How far the brush art of the brushed strokes that instance `inst` of the symbol named `name`
/// draws can paint past its art once placed with `xf`, those in the symbols its art shows included:
/// measured as [`reach`] measures a path, from the widest of them
/// ([`SymbolBoxes::instance_brush_width`]) and the corners they turn at
/// ([`SymbolBoxes::placed_brush_tip`]), in objects that do `around` to those corners. 0 when it draws
/// none.
pub fn instance_reach(symbols: &SymbolBoxes, inst: &Node, name: &str, xf: Affine, around: Reshaping) -> f64 {
    symbols.instance_brush_width(inst, name).map_or(0.0, |w| {
        let tip = symbols.placed_brush_tip(inst, name, symbols.instance_brush_tip(inst, name), xf);
        instance_room(symbols, inst, name, xf).inside(around).reach(w, around.tip(tip))
    })
}

/// [`instance_reach`] without the room for the points brush art runs to at corners.
pub fn instance_edge_reach(symbols: &SymbolBoxes, inst: &Node, name: &str, xf: Affine) -> f64 {
    symbols.instance_brush_width(inst, name).map_or(0.0, |w| instance_room(symbols, inst, name, xf).reach(w, 1.0))
}

/// The most the width profile of `stroke` widens the art of a brush that follows it, and at least 1.
fn widening(stroke: &StrokeLayer) -> f64 {
    if stroke.brush_uses_width_profile { stroke.profile_max().max(1.0) } else { 1.0 }
}

fn strokes(a: &Appearance) -> impl Iterator<Item = &StrokeLayer> {
    a.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None })
}

/// The visible brushed strokes of `a`, those without a paint included.
fn brushes(a: &Appearance) -> impl Iterator<Item = &StrokeLayer> {
    strokes(a).filter(|s| s.visible && s.brush.is_some())
}

fn painted_brushes(a: &Appearance) -> impl Iterator<Item = &StrokeLayer> {
    brushes(a).filter(|s| !s.paint.is_none())
}

/// The room the brushes of `n`'s own strokes take, its type path's included. A stroke without a
/// paint counts too: an instance of a symbol can paint the strokes in its art.
pub fn room(symbols: &SymbolBoxes, n: &Node) -> Room {
    let own = |n: &Node| brushes(&n.appearance).map(|s| stroke_room(symbols, Along::Object(n), s)).fold(Room::default(), Room::max);
    n.type_path_shape().map_or(own(n), |frame| own(n).max(own(&frame)))
}

/// The room of the brushed strokes instance `inst` draws once placed with `xf`, those of the symbols
/// nested in its art included. None for a symbol that holds an instance of itself or symbols nested
/// 32 deep: it has no [`SymbolBoxes::brushed_art`], which also ends the walk down.
fn instance_room(symbols: &SymbolBoxes, inst: &Node, name: &str, xf: Affine) -> Room {
    let Some((art, whole)) = symbols.brushed_art(inst, name) else { return Room::default() };
    let kind = if whole { "brush room of all art" } else { "brush room of drawn art" };
    let art_room = symbols.kept(kind, name, || {
        let mut most = Room::default();
        art.walk(&mut |n| {
            most = most.max(room(symbols, n));
            if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
                most = most.max(instance_room(symbols, n, symbol, *xf));
            }
        });
        most.inside(Reshaping::within(&art))
    });
    art_room.placed_by(symbols, inst, name, xf)
}

/// Art a brush places, measured from the center of its frame (the art's geometric box, or the
/// repeat frame of a pattern tile).
#[derive(Clone, Copy, Debug)]
struct Tile {
    /// The size of the frame.
    width: f64,
    height: f64,
    /// The farthest the art reaches from the center, along and across, its strokes and their
    /// miters included.
    along: f64,
    across: f64,
}

impl Tile {
    fn of(symbols: &SymbolBoxes, art: &Node, frame: Option<Rect>) -> Option<Tile> {
        let frame = match frame {
            Some(frame) => frame,
            None => art.geometric_bounds()?,
        };
        let boxes = symbols.unmeasured().quick();
        let mut outset = 0.0f64;
        art.walk(&mut |n| outset = outset.max(n.appearance.outset()));
        let outlined = art.geometric_bounds_with(&boxes).map(|b| b.inflate(outset, outset));
        let ink = [art.visual_bounds_with(&boxes), outlined].into_iter().flatten().fold(frame, |all, b| all.union(b));
        let c = frame.center();
        Some(Tile { width: frame.width(), height: frame.height(), along: (ink.x1 - c.x).max(c.x - ink.x0), across: (ink.y1 - c.y).max(c.y - ink.y0) })
    }

    fn turned(self) -> Tile {
        Tile { width: self.height, height: self.width, along: self.across, across: self.along }
    }

    /// How far the art runs past the ends of the frame.
    fn overhang(self) -> f64 {
        (self.along - self.width / 2.0).max(0.0)
    }

    /// The farthest the art reaches from the center in any direction.
    fn radius(self) -> f64 {
        self.along.hypot(self.across)
    }
}

/// A brush with its art measured: the brush holds empty art, so taking a stroke's settings into it
/// copies little.
struct Measured {
    brush: Brush,
    /// Can the art have live effects ([`can_draw_effects`])?
    effects: bool,
    /// The art of a scatter or art brush, or a pattern brush's side tile.
    main: Option<Tile>,
    /// The other tiles of a pattern brush.
    outer_corner: Option<Tile>,
    inner_corner: Option<Tile>,
    start: Option<Tile>,
    end: Option<Tile>,
}

impl Measured {
    fn of(symbols: &SymbolBoxes, brush: Brush) -> Measured {
        let mut brush = crate::with_laid_out_type(symbols.document(), std::borrow::Cow::Owned(brush)).into_owned();
        let tile = |art: &Node, frame| Tile::of(symbols, art, frame);
        let other = |art: &Option<Node>, frame| art.as_ref().and_then(|art| Tile::of(symbols, art, frame));
        let (main, [outer_corner, inner_corner, start, end]) = match &brush.kind {
            BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => (None, [None; 4]),
            BrushKind::Scatter(s) => (tile(&s.art, None), [None; 4]),
            BrushKind::Art(a) => (tile(&a.art, None), [None; 4]),
            BrushKind::Pattern(p) => (
                tile(&p.side, p.side_frame),
                [
                    other(&p.outer_corner, p.outer_corner_frame),
                    other(&p.inner_corner, p.inner_corner_frame),
                    other(&p.start, p.start_frame),
                    other(&p.end, p.end_frame),
                ],
            ),
        };
        let effects = brush.art().into_iter().any(can_draw_effects);
        for art in brush.art_mut() {
            *art = Node::group(art.id, Vec::new());
        }
        Measured { brush, effects, main, outer_corner, inner_corner, start, end }
    }
}

/// Can brush art `art` draw live effects? True for a visible effect on it, on an object in it, on their
/// fills and strokes or in their masks, and for any object that can show other art or draws live.
pub(crate) fn can_draw_effects(art: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(art, &mut std::collections::HashSet::new(), &mut |n| {
        let mut effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
        let plain = matches!(
            n.kind,
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Image(_)
        );
        found = found || !plain || effects.any(|e| e.visible);
    });
    found
}

/// The brush `stroke` names, measured once for `symbols` and the boxes made from them.
fn measured(symbols: &SymbolBoxes, stroke: &StrokeLayer) -> Option<Rc<Option<Measured>>> {
    let name = stroke.brush.as_deref()?;
    let doc = symbols.document();
    let measure = |brush: Option<Brush>| brush.map(|brush| Measured::of(symbols, brush));
    Some(match &stroke.brush_placement {
        None => symbols.kept("brush", name, || measure(stored_brush(doc, name))),
        // The length keeps a placement and a name apart whatever characters they hold.
        Some(place) => symbols.kept("placed brush", &format!("{}:{place}{name}", place.len()), || {
            measure(BrushLookup::default().stroke(doc, stroke).map(|brush| Brush::clone(&brush)))
        }),
    })
}

/// Does `stroke` draw with a brush in place of its line? One without a brush, or whose brush the library
/// lacks, draws its line. The brush is looked up once for `symbols` and the boxes made from them.
pub fn draws_with_brush(symbols: &SymbolBoxes, stroke: &StrokeLayer) -> bool {
    measured(symbols, stroke).is_some_and(|found| found.is_some())
}

/// The room the brush of `stroke` takes along `path`, the path its art is made along. It holds every
/// variation the brush can draw, also where the path is too short for the art of a scatter brush.
pub fn room_along(symbols: &SymbolBoxes, path: &BezPath, stroke: &StrokeLayer) -> Room {
    stroke_room(symbols, Along::Path(path), stroke)
}

/// The room the brush of `stroke` takes. The art of a placed file is made in the file's coordinates
/// and then transformed ([`file_stroke`]). `along` is measured where the file is placed, where a path
/// is at least as long as in the file times the least stretch of the transform.
fn stroke_room(symbols: &SymbolBoxes, along: Along, stroke: &StrokeLayer) -> Room {
    let Some((own, placed)) = file_stroke(stroke) else { return own_room(symbols, along, stroke) };
    let (most, area) = (max_stretch(placed), placed.determinant().abs());
    let even = (most * most - area).abs() <= 1e-6 * most * most;
    own_room(symbols, along, &own).scaled(most, most / area, even)
}

/// [`stroke_room`] of a stroke whose art is made in the coordinates of its path.
fn own_room(symbols: &SymbolBoxes, along: Along, stroke: &StrokeLayer) -> Room {
    let Some(found) = measured(symbols, stroke) else { return Room::default() };
    let Some(m) = found.as_ref() else { return Room::default() };
    let brush = with_stroke_settings(&m.brush, stroke);
    let w = stroke_weight(stroke) * if brush.kind.takes_width_profile() { widening(stroke) } else { 1.0 };
    let room = match &brush.kind {
        BrushKind::Calligraphic(c) => Room { fixed: nib_radius(c) * w, ..Default::default() },
        BrushKind::Bristle(b) => Room { fixed: bristle_radius(b, w), ..Default::default() },
        BrushKind::Art(a) => m.main.map_or(Room::default(), |tile| art_room(a, tile, w, along)),
        BrushKind::Scatter(s) => m.main.map_or(Room::default(), |tile| Room { fixed: scatter_radius(s, tile) * w, ..Default::default() }),
        BrushKind::Pattern(p) => m.main.map_or(Room::default(), |side| pattern_room(p, m, side, (w, stroke.brush_uses_width_profile), along)),
    };
    Room { effects: m.effects, ..room }
}

/// Half the largest size the nib of `c` takes at a 1 pt stroke.
fn nib_radius(c: &Calligraphic) -> f64 {
    let [.., varied] = c.variation;
    let [.., mode] = c.modes();
    let [.., (_, largest)] = Calligraphic::RANGES;
    let size = match mode {
        Variation::Fixed => c.size,
        Variation::Random => c.size + varied.abs(),
        _ => (c.size + varied.abs()).min(largest),
    };
    size.max(0.05) / 2.0
}

/// How far the strands of `b` paint at stroke weight `w`: the outermost lane at half the size with
/// its wobble, both at the largest the pen spreads them to (1.5 by pressure, 1.25 by tilt), and
/// half the width of the widest strand.
fn bristle_radius(b: &Bristle, w: f64) -> f64 {
    let size = b.size.max(0.1) * w;
    let strand = (size * b.thickness.clamp(1.0, 100.0) / 100.0 * 0.45).max(0.15) * 1.2;
    size * 0.58 * 1.5 * 1.25 + strand * 1.5 / 2.0
}

/// How far the copies of `s` paint from the path at a 1 pt stroke: their largest offset, and the
/// farthest corner of the largest copy, whichever way it turns.
fn scatter_radius(s: &Scatter, tile: Tile) -> f64 {
    let [_, _, mode, _] = s.modes();
    (largest(s.scatter, mode) / 100.0 * tile.height.max(1e-3) + tile.radius()) * scatter_size(s)
}

/// The largest size of a copy of `s` at a 1 pt stroke, as a multiple of its art.
fn scatter_size(s: &Scatter) -> f64 {
    let [mode, ..] = s.modes();
    largest(s.size, mode).max(1.0) / 100.0
}

/// The largest absolute value `(a, b)` gives with `mode`.
fn largest((a, b): (f64, f64), mode: Variation) -> f64 {
    if mode == Variation::Fixed { a.abs() } else { a.abs().max(b.abs()) }
}

/// The largest size of a copy that scatter brush `brush` draws for `stroke`, as a multiple of its
/// art. 1 for the other brushes.
pub fn largest_copy(brush: &Brush, stroke: &StrokeLayer) -> f64 {
    match &with_stroke_settings(brush, stroke).kind {
        BrushKind::Scatter(s) => scatter_size(s) * stroke_weight(stroke),
        _ => 1.0,
    }
}

fn art_room(a: &ArtBrush, tile: Tile, w: f64, along: Along) -> Room {
    let tile = if matches!(a.direction, Direction::TopToBottom | Direction::BottomToTop) { tile.turned() } else { tile };
    let (light, heavy) = a.width_range();
    let k = w * light.max(heavy) / 100.0;
    match a.scale {
        // The art widens as much as it stretches along the path.
        ArtScale::Proportional => Room {
            fixed: past_frame(tile, 0.0),
            length: (tile.across + tile.overhang()) * k * along.length() / tile.width.max(1e-9),
            ..Default::default()
        },
        ArtScale::Stretch | ArtScale::BetweenGuides { .. } => Room { fixed: tile.across * k + past_frame(tile, k), ..Default::default() },
    }
}

/// How far along the path `tile` paints past the end of its frame when the art in the frame is
/// scaled by up to `scale`. Where the art bends or its width varies, a point of the art outside the
/// frame is as far from the end of the frame on the path as it is in the art, at any scale.
fn past_frame(tile: Tile, scale: f64) -> f64 {
    tile.overhang() * scale.max(1.0)
}

/// The room for pattern brush `p` at stroke weight `w` along `along`. `profiled`: a width profile
/// sets the width of its tiles, and `w` is the weight at its widest.
fn pattern_room(p: &PatternBrush, m: &Measured, side: Tile, (w, profiled): (f64, bool), along: Along) -> Room {
    let (light, heavy) = p.scale_range();
    let k = p.scale.max(light).max(heavy).max(1.0) / 100.0 * w;
    let spacing = p.spacing.max(0.0) / 100.0;
    let mut room = Room::default();
    // A tile bends along the path, and what it draws past its frame follows it. One tile fitted to
    // a run is stretched by up to 1.5 and half the spacing; tiles that keep their length pass the
    // ends of a run too short for them. A tile that bends, or whose width varies, keeps what it
    // draws past its frame at full length ([`past_frame`]).
    for tile in [Some(side), m.start, m.end].into_iter().flatten() {
        let past = if p.fit == PatternFit::Stretch { 0.0 } else { tile.width * k * 0.5f64.max((1.0 + spacing) / 4.0) };
        room.fixed = room.fixed.max(tile.across * k + past_frame(tile, k * (1.5 + spacing / 2.0)) + past);
    }
    // Past the most tiles a run takes, tiles stretch to fill it, those at the largest scale more
    // than the others.
    if side.overhang() > 0.0 {
        let (light, heavy) = (light.max(1.0), heavy.max(1.0));
        let uneven = light.max(heavy) / light.min(heavy);
        room.length = side.overhang() * uneven * along.length() / (20_000.0 * side.width.max(1e-9));
    }
    let corners = [m.outer_corner, m.inner_corner].into_iter().flatten();
    if let Some(radius) = corners.map(Tile::radius).reduce(f64::max) {
        room.fixed = room.fixed.max(radius * k);
        // A width profile that is wider on one side moves the corner tile, and the ends of the runs
        // that meet it, to where the shifted side tiles cross: farther the sharper the turn.
        if profiled {
            let shift = side.across * k / 2.0;
            room.fixed += shift;
            room.corner = shift * along.sharpest_corner();
            room.corner_most = shift * SHARPEST;
        }
    }
    // An automatic corner runs the side tile to the diagonal of the corner, farther the sharper
    // the turn. With `ahead` the farthest the diagonal is from the corner, the tile is stretched to
    // `2 * ahead`, and a centered one again by up to 2 on the side where the diagonal is ahead: what
    // it draws past its frame is then `4 * ahead / width` times as long.
    if [p.outer_source, p.inner_source].into_iter().flatten().any(|source| source != CornerSource::None) {
        room.fixed = room.fixed.max(side.across * k + side.width * k / 2.0 + side.overhang() * k);
        let miter = side.across * k * (2.0 + 4.0 * side.overhang() / side.width.max(1e-9));
        room.corner = room.corner.max(miter * along.sharpest_corner());
        room.corner_most = room.corner_most.max(miter * SHARPEST);
    }
    room
}

/// What a brushed stroke follows.
#[derive(Clone, Copy)]
enum Along<'a> {
    /// The stroke of this object, measured by the paths stored in it.
    Object(&'a Node),
    /// This path.
    Path(&'a BezPath),
}

impl Along<'_> {
    /// No less than the length of the longest stretch of path the stroke follows.
    fn length(self) -> f64 {
        match self {
            Along::Object(n) => path_length(n),
            Along::Path(bp) => polygon_lengths(bp).into_iter().fold(0.0, f64::max),
        }
    }

    /// The tangent of half the turn at the sharpest corner of the path, as corner tiles are placed
    /// by it: 0 without corners, less again where the path turns back on itself, and [`SHARPEST`]
    /// for an object that does not store the path its strokes follow.
    fn sharpest_corner(self) -> f64 {
        match self {
            Along::Object(n) => node_bezpath(n).filter(|_| follows_stored_path(n)).map_or(SHARPEST, |bp| sharpest_corner(&bp)),
            Along::Path(bp) => sharpest_corner(bp),
        }
    }
}

/// Is what `n`'s strokes follow the path stored in it: a path or a compound path, without live
/// effects?
fn follows_stored_path(n: &Node) -> bool {
    let plain = n.appearance.effects.is_empty() && n.appearance.items.iter().all(|i| i.effects().is_empty());
    plain && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !n.is_compound_shape()
}

/// [`Along::sharpest_corner`] of `bp`.
fn sharpest_corner(bp: &BezPath) -> f64 {
    let mut most = 0.0f64;
    for t in track::tracks(bp, TRACK_TOL) {
        for (i, _) in t.corner_positions() {
            let (a, b) = t.in_out(i);
            most = most.max(a.cross(b).abs() / (1.0 + a.dot(b)).max(1e-3));
        }
    }
    most.min(SHARPEST)
}

/// No less than the length of the longest stretch of path the strokes of `n` follow: the control
/// polygons of all the paths in it, and four times the width and height of the box of anything
/// else.
fn path_length(n: &Node) -> f64 {
    let mut length = 0.0;
    n.walk(&mut |c| {
        length += match (&c.kind, c.children()) {
            (NodeKind::Path { path, .. }, _) => polygon_lengths(&path.to_bezpath()).into_iter().sum(),
            (_, None) => c.geometric_bounds().map_or(0.0, |b| 4.0 * (b.width() + b.height())),
            _ => 0.0,
        }
    });
    length
}

/// The length of the control polygon of each subpath of `bp`.
fn polygon_lengths(bp: &BezPath) -> Vec<f64> {
    let (mut at, mut start, mut lengths) = (Point::ZERO, Point::ZERO, Vec::new());
    for el in bp.elements() {
        let (through, end) = match *el {
            PathEl::MoveTo(p) => {
                (at, start) = (p, p);
                lengths.push(0.0);
                continue;
            }
            PathEl::LineTo(p) => ([None, None], p),
            PathEl::QuadTo(a, p) => ([Some(a), None], p),
            PathEl::CurveTo(a, b, p) => ([Some(a), Some(b)], p),
            PathEl::ClosePath => ([None, None], start),
        };
        for p in through.into_iter().flatten().chain([end]) {
            if let Some(length) = lengths.last_mut() {
                *length += at.distance(p);
            }
            at = p;
        }
    }
    lengths
}
