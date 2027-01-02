//! The Fill Area tool: a click inside an area that visible, unlocked paths enclose adds a new
//! closed path of that area with the current fill and stroke (`shapeBuilder.copyRegion`). The
//! paths around the area stay as they are, and nothing needs to be selected.

use craft_geom::kurbo::{CubicBez, ParamCurveDeriv};
use craft_geom::path::segment_bounds;
use craft_geom::{ParamCurve, PathSeg};

use super::lookup::{area_shapes, path_contains};
use super::mask::Area;
use super::*;

/// The area [`AreaFinder::find`] finds under a point.
#[derive(Clone, Debug, PartialEq)]
pub struct EnclosedArea {
    /// The area's outline, as a Shape Builder merge of that one region makes it.
    pub path: PathData,
    /// The object directly in a layer that holds the front-most path along the area (its outline
    /// touches the area's outline, or it covers the area), or in isolation mode the object directly
    /// in the isolated object: the new path goes directly above it, so it never goes inside a group,
    /// a Live Paint group, a Shaper group or a clipping group other than the isolated one.
    pub above: NodeId,
    /// Whether the gap search of the map that gave the area passed its work limit
    /// ([`BuilderMap::gaps_limited`]): `shapeBuilder.copyRegion` refuses such an area.
    pub gaps_limited: bool,
}

/// How many times [`AreaFinder::find`] widens the part of the document it maps before it maps
/// every path.
const WINDOW_ROUNDS: usize = 24;

/// The side (pt) of the first window [`AreaFinder::find`] maps around a point that no path's bounds
/// hold.
const FIRST_WINDOW: f64 = 32.0;

/// How many times [`AreaFinder::find`] makes the window four times larger when the paths in it hold
/// no area under the point, before it maps every path: a 32 pt window reaches 8,192 pt.
const NEAR_ROUNDS: usize = 4;

/// How many maps of the paths in a window an [`AreaFinder`] keeps for the next searches: those of
/// the first window, of the [`NEAR_ROUNDS`] larger ones, and of one that an area widened.
const WINDOW_MAPS: usize = NEAR_ROUNDS + 2;

/// Finds the area under a point among the paths of some objects, mapping only the paths near the
/// point first: an area that lies inside a window is bounded by the paths whose bounds reach the
/// window, so the paths outside it cannot change it. When the maps of [`NEAR_ROUNDS`] larger windows
/// have no area under the point, or the area does not fit after [`WINDOW_ROUNDS`] widenings, the
/// finder maps every path. When a window's paths have more segments than one Shape Builder map
/// takes, the paths with the most segments are left out until the rest fit, and an area is taken
/// only when no path left out crosses it or comes within the gap of it; a path left out that
/// covers it still counts for where the new path goes. When every path together has more segments than that,
/// an area no window finds is not found. The map of every path, once a search has needed it, is
/// kept for the next search. When that map's gap search passed its work limit, the next search still
/// maps the paths near its point first, and takes the kept map only in place of making it again.
/// The last [`WINDOW_MAPS`] maps of windows are kept until the map of every path can answer on its
/// own. A finder for one search keeps at most one window map ([`Self::one_shot`]).
pub struct AreaFinder {
    /// The inputs back → front, as [`shape_builder_shapes`] gives them, with their bounds and the
    /// object directly in a layer that holds each one ([`outermost`]).
    inputs: Vec<(po::Shape, Rect, NodeId)>,
    /// The segment count of each input, in input order.
    input_segments: Vec<usize>,
    /// Input indexes in descending segment count, with ties in input order.
    largest_first: Vec<usize>,
    /// The bounds of every input.
    total: Option<Rect>,
    gap: f64,
    /// The segments of all the inputs.
    segments: usize,
    /// Whether all the inputs fit the segment limit of one Shape Builder map. Past it a map keeps
    /// only the filled areas and loses the lines between them, so no map of every input is made.
    fits: bool,
    /// The map of every input, with the index of each of its shapes in `inputs`.
    full: Option<(BuilderMap, Vec<usize>)>,
    /// The last maps of the paths in a window, each with the index of each of its shapes in
    /// `inputs`: a search near the last one maps the same paths. At most [`WINDOW_MAPS`], or one
    /// with `one_shot`. Of these maps and `full`, only the one built last can hold its sweep
    /// ([`BuilderMap::filled_sweep`]), wherever it is in the list.
    windows: Vec<(BuilderMap, Vec<usize>)>,
    /// Only one search is made, so a window's map goes before the next map is made.
    one_shot: bool,
    /// The area [`Self::area_in`] gave last.
    last: std::cell::RefCell<Option<LastArea>>,
    /// Whether the last map's gap search passed a work limit.
    gaps_limited: bool,
    /// The search takes only the maps and the area made before ([`Self::find_made`]).
    only_made: bool,
    /// That search needed a map or an area that was not made.
    missing: std::cell::Cell<bool>,
    /// The subpaths of clipped paths that a clipping mask could not cut ([`unmasked`]). They are in
    /// no map, and an area one of them can cut where its masks show it is not filled.
    unresolved: Vec<Unresolved>,
}

/// An area with what [`AreaFinder::area_in`] found it from: the region of the map of the inputs
/// `picked`, with the inputs `left_out` of it.
struct LastArea {
    picked: Vec<usize>,
    left_out: Vec<bool>,
    region: usize,
    /// None when the region gives no area: a path left out of the map, or one that a clipping mask
    /// could not cut ([`AreaFinder::unresolved_cuts`]), may cut it.
    area: Option<EnclosedArea>,
}

impl LastArea {
    /// Is it the region `region` of the map of the inputs `picked`, with `left_out` left out?
    fn is(&self, region: usize, picked: &[usize], left_out: &[bool]) -> bool {
        self.region == region && self.picked == picked && self.left_out == left_out
    }
}

/// Does `r` hold `p`, edges included?
fn holds(r: &Rect, p: Point) -> bool {
    p.x >= r.x0 && p.x <= r.x1 && p.y >= r.y0 && p.y <= r.y1
}

/// Do `a` and `b` overlap or touch?
pub(super) fn meet(a: &Rect, b: &Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// The area a path left out of a window's map may cut: its outline, the same as a closed path
/// (`bez`), and the box (`zone`) its outline reaches with the gap.
struct Reach<'a> {
    face: &'a PathData,
    bez: &'a craft_geom::kurbo::BezPath,
    zone: Rect,
    /// How close (pt) to the outline a path may come and still change the area: the gap and
    /// [`CONTACT`].
    reach: f64,
}

/// Does a segment of `path` (closing segments included) lie inside the area or come within its
/// reach of the area's outline? A path in the box of the area may still lie wholly outside the
/// area, in the empty corner of an L or around it, and such a path does not change it. `budget`
/// counts the work (pieces checked times the outline's segments); when it runs out, the path
/// counts as cutting the area.
fn cuts(path: &PathData, area: &Reach, budget: &mut usize) -> bool {
    let bez = path.to_bezpath();
    let cost = area.face.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>().max(1);
    craft_geom::kurbo::segments(bez.elements().iter().copied()).any(|seg| segment_cuts(seg, area, cost, budget, 0))
}

/// How many times [`segment_cuts`] halves a segment: a piece of 1/2^24 of a segment near the area
/// counts as cutting it.
const REACH_SPLITS: u32 = 24;

/// The side (pt) below which a piece of a segment that may come within reach of the area counts as
/// cutting it.
const REACH_TOLERANCE: f64 = 0.01;

/// How much work [`cuts`] does for one area before it takes a path as cutting it: pieces checked
/// times the segments of the area's outline.
const CUT_BUDGET: usize = 1 << 24;

/// Does `seg` lie inside the area or come within its reach of the area's outline? A piece whose
/// box misses the area's zone does not; a piece whose middle is inside the area or within reach of
/// its outline does; a piece farther from the outline than its box is wide does not, since every
/// point of it is then out of reach and on the same side. The rest is halved.
fn segment_cuts(seg: PathSeg, area: &Reach, cost: usize, budget: &mut usize, depth: u32) -> bool {
    let b = segment_bounds(seg);
    if !meet(&b, &area.zone) {
        return false;
    }
    let Some(left) = budget.checked_sub(cost) else { return true };
    *budget = left;
    let mid = seg.eval(0.5);
    if area.bez.winding(mid) != 0 {
        return true;
    }
    let Some((.., d)) = area.face.nearest(mid) else { return true };
    if d <= area.reach {
        return true;
    }
    let wide = b.width().hypot(b.height());
    if d - area.reach > wide {
        return false;
    }
    if depth >= REACH_SPLITS || wide < REACH_TOLERANCE {
        return true;
    }
    segment_cuts(seg.subsegment(0.0..0.5), area, cost, budget, depth + 1) || segment_cuts(seg.subsegment(0.5..1.0), area, cost, budget, depth + 1)
}

/// How far (pt) an anchor of an area's outline may lie from a path's outline, with Gap Detection
/// off, and still count as on it: the least snap distance [`outline_snap`] gives, five times the
/// 0.01 pt precision the Shape Builder's map works to.
const CONTACT: f64 = 0.05;

/// Does the filled area of the closed subpaths of `s` hold `p`?
fn covers(s: &po::Shape, p: Point) -> bool {
    let closed = PathData::new(s.path.subpaths.iter().filter(|sp| sp.closed).cloned().collect());
    path_contains(&closed, s.rule, p)
}

/// Does `outer` hold all of `inner`?
fn within(inner: &Rect, outer: &Rect) -> bool {
    inner.x0 >= outer.x0 && inner.x1 <= outer.x1 && inner.y0 >= outer.y0 && inner.y1 <= outer.y1
}

/// The clipping masks [`unmasked`] has read, by the object each clips, so the mask of a clip is
/// looked for among its members once, however many paths it clips. None for an object that does not
/// clip.
pub(super) type Masks = std::collections::HashMap<NodeId, Option<Mask>>;

/// A clipping mask's id and outline: None for a mask that clips to nothing, which hides all it clips.
pub(super) type Mask = (NodeId, Option<Area>);

/// The clipping mask of `clip`, for cutting paths to it, as [`mask_outline`] reads it.
pub(super) fn mask_of(doc: &Document, clip: &Node) -> Option<Mask> {
    let (id, outline) = mask_outline(doc, clip)?;
    Some((id, outline.map(|(path, rule)| Area::new(path, rule))))
}

/// The clipping mask of object `clip` of `doc`, as [`mask_of`] gives it.
pub(super) fn mask_in(doc: &Document, clip: NodeId) -> Option<Mask> {
    #[cfg(test)]
    MASK_LOOKUPS.with(|n| n.set(n.get() + 1));
    mask_of(doc, doc.node(clip)?)
}

/// The id of the clipping mask of `clip`, with its outline and fill rule. The bounds of inline graphics
/// in its type come from the symbols of `doc`, so `clip` can also be art that `doc` does not hold yet.
pub(super) fn mask_outline(doc: &Document, clip: &Node) -> Option<(NodeId, Option<(PathData, FillRule)>)> {
    let mask = clip.clipping_path()?;
    let resolved = doc.inline_resolved_art(mask);
    Some((mask.id, closed_outline(resolved.as_deref().unwrap_or(mask))))
}

/// The outline clipping mask `mask` clips to, with its fill rule. None when it clips to nothing.
fn closed_outline(mask: &Node) -> Option<(PathData, FillRule)> {
    let (bp, rule) = vectorcraft_effects::clip_outline(mask)?;
    let mut p = PathData::from_bezpath(&bp);
    // A fill closes an open outline with a line, which is an edge of the mask as well.
    p.subpaths.iter_mut().for_each(|sp| sp.closed = true);
    (!p.is_empty()).then_some((p, rule))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has looked for a clip's mask ([`mask_in`]).
    static MASK_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A subpath of a clipped path that a clipping mask could not cut ([`clip_to`]), with its bounds
/// and the outlines of every clipping mask around the path: only a part of it inside all of them
/// shows.
type Unresolved = (PathData, Rect, Vec<(PathData, FillRule)>);

/// `shape`, the outline of `leaf`, cut to where every clipping mask around `leaf` shows it
/// ([`clip_to`]). A path in a mask loses only the parts of its outline on the mask's edge that
/// bound no filled area of that mask ([`in_own_mask`]), and a mask with a stroke that draws keeps
/// all of its outline. For clipped art, a subpath that a mask could not cut goes to `unresolved`,
/// as far as the masks before it had cut it. None when the masks hide all of the rest.
fn unmasked(doc: &Document, leaf: &Node, shape: po::Shape, masks: &mut Masks, unresolved: &mut Vec<Unresolved>) -> Option<po::Shape> {
    let Some(line) = doc.ancestry(leaf.id) else { return Some(shape) };
    let filled = leaf.appearance.has_drawn_fill();
    let (mut out, mut around, mut cut) = (Some(shape), vec![], vec![]);
    for a in line.iter().filter(|a| **a != leaf.id) {
        let Some((mask, outline)) = masks.entry(*a).or_insert_with(|| mask_in(doc, *a)) else { continue };
        // A mask that clips to nothing hides the subpaths no mask could cut, and its own paths, as
        // well.
        let m = outline.as_ref()?;
        if line.contains(mask) {
            // A mask's own stroke draws over what it clips ([`Node::clip_paint`]), all along its
            // outline.
            if *mask == leaf.id && leaf.appearance.has_drawn_stroke() {
                continue;
            }
            if let Some(s) = out.take() {
                out = in_own_mask(s, m);
            }
            continue;
        }
        around.push(*a);
        if let Some(s) = out.take() {
            out = clip_to(s, filled, m, &mut cut);
        }
    }
    if !cut.is_empty() {
        let around: Vec<(PathData, FillRule)> =
            around.iter().filter_map(|a| masks.get(a)?.as_ref()?.1.as_ref()).map(|m| (m.path.clone(), m.rule)).collect();
        unresolved.extend(cut.into_iter().filter_map(|path| path.bounds().map(|b| (path, b, around.clone()))));
    }
    out
}

/// How far (pt) the middle of a piece of an outline may lie from a mask's outline and still count
/// as on the mask's edge, which [`clip_to`] keeps. It covers rounding only, so a piece just outside
/// the mask is still left out.
const ON_MASK: f64 = 1e-6;

/// The maximum distance (pt) to each side of a piece [`shows_through`] samples. Nearby mask
/// segments reduce this distance so a sample stays within a narrow filled band.
const MASK_SIDE: f64 = 1e-4;

/// Distance (pt) within which segments count as the same outline. The floor covers curve-nearest
/// error; 64 times machine epsilon and coordinate magnitude allow repeated-transform rounding.
fn mask_coincidence(p: Point) -> f64 {
    1e-9_f64.max(64.0 * f64::EPSILON * p.x.abs().max(p.y.abs()))
}

/// Does the piece of an outline whose middle is `p`, running in direction `dir` there, show
/// through `mask`? A piece off the mask's outline shows when the filled area
/// holds `p`. A piece on the outline ([`ON_MASK`]) shows when the filled area lies on one side of
/// it (at most [`MASK_SIDE`] away), so every side of a square clipped by the same square shows.
/// An outline with no filled area beside it (two copies under even-odd) stays hidden.
pub(super) fn shows_through(mask: &Area, p: Point, dir: craft_geom::Vec2) -> bool {
    let Some((on, edge)) = mask.nearest_within(p, ON_MASK) else {
        return mask.contains(p);
    };
    let len = dir.hypot();
    if !(len > 0.0 && len.is_finite()) {
        return false;
    }
    // Sample around the nearest point on the mask, so rounding within ON_MASK does not put both
    // samples outside it. Ignore coincident segments within coordinate rounding, but stay closer
    // than every other segment: a fixed offset can jump across a narrow ring into its hole.
    let rounding = mask_coincidence(edge);
    // The containing curve and exact copies have zero clearance. A nearest-point residue on
    // that same curve must not shrink the sample down to floating-point noise.
    let back = CubicBez::new(on.p3, on.p2, on.p1, on.p0);
    let distance = mask.clearance(edge, MASK_SIDE, rounding, |seg| *seg != on && *seg != back);
    let side = dir.turn_90() * (distance / len);
    mask.contains(edge + side) || mask.contains(edge - side)
}

/// `shape` cut to `mask`. With `filled` (the path's fill draws), its closed
/// subpaths are cut to their overlap with the mask, whose edge then bounds the fill. Its other
/// subpaths, and every subpath of a path without a fill, are cut to their pieces inside the mask or
/// on its edge ([`shows_through`]), so a hidden part of an outline does not close an area. A
/// subpath with more segments or crossings than [`po::addons::pathtools::crossings_on`] takes is
/// left out of the shape and goes whole to `unresolved`, since the part of it that shows is not
/// known. So do the closed subpaths when they cross the mask too often to be cut. None when nothing of
/// the rest is inside.
pub(super) fn clip_to(shape: po::Shape, filled: bool, mask: &Area, unresolved: &mut Vec<PathData>) -> Option<po::Shape> {
    let mut refused = None;
    let cut = clip_to_with(shape, filled, mask, unresolved, |path, own, around| {
        let shown = po::try_boolean(path, own, around, mask.rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION);
        Ok(shown.unwrap_or_else(|_| {
            refused = Some(path.clone());
            PathData::default()
        }))
    });
    unresolved.extend(refused);
    cut.ok().flatten()
}

/// Cut to the mask using the caller's closed-contour intersection of a path, filled with its rule,
/// with the mask around it ([`Area::around`]).
pub(super) fn clip_to_with(
    shape: po::Shape,
    filled: bool,
    mask: &Area,
    unresolved: &mut Vec<PathData>,
    intersect: impl FnOnce(&PathData, FillRule, &PathData) -> Result<PathData, po::PathOpsError>,
) -> Result<Option<po::Shape>, po::PathOpsError> {
    let Some((b, mb)) = shape.path.bounds().zip(mask.bounds) else { return Ok(None) };
    if !meet(&b, &mb) {
        return Ok(None);
    }
    let (closed, lines): (Vec<SubPath>, Vec<SubPath>) = shape.path.subpaths.into_iter().partition(|sp| filled && sp.closed);
    let had_closed = !closed.is_empty();
    let mut subs = if had_closed { intersect(&PathData::new(closed), shape.rule, &mask.around(&b))?.subpaths } else { vec![] };
    for sp in lines {
        // A subpath whose crossings with the mask are past what can be found is left out of the
        // shape, so no part of it the mask hides bounds an area, and an area it can cut is not
        // filled ([`AreaFinder::find`]).
        match shown_pieces(&sp, mask) {
            Some(pieces) => subs.extend(pieces),
            None => unresolved.push(PathData::new(vec![sp])),
        }
    }
    if subs.is_empty() {
        return Ok(None);
    }
    let rule = if had_closed { FillRule::NonZero } else { shape.rule };
    Ok(Some(po::Shape::new(PathData::new(subs), rule, shape.key)))
}

/// The pieces of `sp` that show through `mask`. None when it cannot be cut there ([`split`]).
pub(super) fn shown_pieces(sp: &SubPath, mask: &Area) -> Option<Vec<SubPath>> {
    let mut pieces = split(sp, mask)?;
    pieces.retain(|piece| middle(piece).is_some_and(|(p, dir)| shows_through(mask, p, dir)));
    Some(pieces)
}

/// `shape`, the outline of a path in the clipping mask `mask`, without the
/// pieces that lie on the mask's outline ([`ON_MASK`]) where no filled area of the mask borders
/// them ([`shows_through`]): two copies of one outline under even-odd show nothing and bound no
/// area. A subpath with every piece kept stays as it is, and so does a subpath whose crossings
/// with the mask are past what can be found. None when nothing stays.
fn in_own_mask(shape: po::Shape, mask: &Area) -> Option<po::Shape> {
    let on_edge = |p: Point| mask.nearest_within(p, ON_MASK).is_some();
    let mut subs = vec![];
    for sp in shape.path.subpaths {
        let Some(cut) = split(&sp, mask) else {
            subs.push(sp);
            continue;
        };
        let cut: Vec<SubPath> = cut.into_iter().filter(|piece| piece.segment_count() > 0).collect();
        let count = cut.len();
        let kept: Vec<SubPath> =
            cut.into_iter().filter(|piece| middle(piece).is_some_and(|(p, dir)| !on_edge(p) || shows_through(mask, p, dir))).collect();
        if kept.len() == count {
            subs.push(sp);
        } else {
            subs.extend(kept);
        }
    }
    (!subs.is_empty()).then(|| po::Shape::new(PathData::new(subs), shape.rule, shape.key))
}

/// `sp` cut where it crosses `mask`. None when its crossings are past what
/// [`po::addons::pathtools::crossings_on`] finds.
pub(super) fn split(sp: &SubPath, mask: &Area) -> Option<Vec<SubPath>> {
    let one = PathData::new(vec![sp.clone()]);
    let crossed = po::addons::pathtools::crossings_on(&one, &[&*mask.near(sp)])?;
    let places: Vec<(usize, f64)> = crossed.into_iter().map(|(_, s, t)| (s, t)).collect();
    let (cut, at) = po::addons::pathtools::insert_at(sp, &places);
    Some(cut.cut_at(&at))
}

/// The point at the middle of `piece`'s middle segment and the direction the piece runs there. None
/// for a piece without segments.
pub(super) fn middle(piece: &SubPath) -> Option<(Point, craft_geom::Vec2)> {
    let n = piece.segment_count();
    if n == 0 {
        return None;
    }
    let seg = piece.segment(n / 2);
    // Where the tangent vanishes (a cusp at the middle), the curve runs along its second
    // derivative there, and a straight segment with that degenerate form along its chord.
    let d1 = seg.deriv();
    let dir = [d1.eval(0.5).to_vec2(), d1.deriv().eval(0.5).to_vec2(), seg.p3 - seg.p0].into_iter().find(|v| v.hypot2() > 0.0).unwrap_or_default();
    Some((seg.eval(0.5), dir))
}

/// The object directly in `scope` (the isolated object in isolation mode), or else directly in a
/// layer (or sublayer), that holds `id`: `id` itself when `scope` or a layer holds it, or when `id`
/// is `scope`.
fn outermost(doc: &Document, id: NodeId, scope: Option<NodeId>) -> NodeId {
    let Some(line) = doc.ancestry(id) else { return id };
    let k = match scope {
        Some(s) => line.iter().rposition(|a| *a == s),
        None => line.iter().rposition(|a| doc.node(*a).is_some_and(|n| n.is_layer())),
    };
    k.and_then(|k| line.get(k + 1)).copied().unwrap_or(id)
}

/// Does `n` make, move or combine the art in it itself, so that a new path in it would not stay as
/// Fill Area adds it: a Live Paint group, a compound shape, a Shaper group, a graph, an Image Trace
/// result, a dimension, a flare or an Objects on Path group.
fn managed(n: &Node) -> bool {
    let e = n.extras();
    super::lookup::is_live_paint(n)
        || n.is_compound_shape()
        || e.shaper.is_some()
        || e.graph.is_some()
        || e.trace.is_some()
        || e.dimension.is_some()
        || e.flare.is_some()
        || e.objects_on_path.is_some()
}

/// The roots the Fill Area tool and `shapeBuilder.copyRegion` find areas among, with the isolated
/// object the new path goes into ([`AreaFinder::new`]'s `scope`), for `isolation` (the document's
/// isolated object) and `named` (the objects or layers named; None: every layer). In isolation mode
/// only the isolated layer or group's paths count: of `named`, the ones inside it, with the
/// isolated object in place of one that holds it. An isolated object that no longer exists counts
/// as no isolation. None while an object that is not a layer or a group is isolated (a compound
/// path or a single path), a layer or group with a live effect, a group that is [`managed`], a
/// clipping group or clipped layer, or one inside such an object or inside another object that is
/// not a layer or a group (an envelope): no area is found then.
pub fn fill_area_roots(doc: &Document, isolation: Option<NodeId>, named: Option<&[NodeId]>) -> Option<(Vec<NodeId>, Option<NodeId>)> {
    let Some(iso) = isolation.filter(|i| doc.node(*i).is_some()) else {
        return Some((named.map_or_else(|| every_layer(doc), <[NodeId]>::to_vec), None));
    };
    let line = doc.ancestry(iso)?;
    // Every object from the layer down to the isolated one is a layer or a plain group: an
    // envelope, a blend or another object that draws its contents its own way does not hold
    // the new path as drawn.
    // A layer or group with a live effect (a Transform effect moves what is in it) draws the new
    // path elsewhere than the area.
    let plain =
        |a: &Node| (a.is_layer() || (matches!(a.kind, NodeKind::Group { .. }) && !managed(a))) && !a.appearance.effects.iter().any(|e| e.visible);
    if !line.iter().all(|a| doc.node(*a).is_some_and(plain)) {
        return None;
    }
    // A clipping group or clipped layer's mask clips and is not painted, and its mask hides or cuts
    // a new path among the art it clips.
    if line.iter().any(|a| doc.node(*a).is_some_and(Node::clips)) {
        return None;
    }
    let Some(named) = named else { return Some((vec![iso], Some(iso))) };
    let mut out = vec![];
    for r in named {
        if line.contains(r) {
            out.push(iso);
        } else if doc.ancestry(*r).is_some_and(|a| a.contains(&iso)) {
            out.push(*r);
        }
    }
    Some((out, Some(iso)))
}

impl AreaFinder {
    /// The finder over the paths of `roots` (layers or objects) that the Shape Builder takes:
    /// visible, unlocked paths, compound paths and Live Paint faces and edges that draw, not on a
    /// locked artboard. A path a clipping mask clips counts only where the mask shows it
    /// ([`unmasked`]). Gaps up to `gap` close, and with `open_filled_as_closed` a filled open path
    /// bounds an area as if an invisible edge closed it. With `scope` (the isolated object in
    /// isolation mode), an area's new path goes directly above the object in `scope` that holds the
    /// front-most path along it, so it stays inside the isolated object.
    pub fn new(doc: &Document, roots: &[NodeId], scope: Option<NodeId>, gap: f64, open_filled_as_closed: bool) -> Self {
        #[cfg(test)]
        source::READS.with(|n| n.set(n.get() + 1));
        let roots = sorted_roots(doc, roots);
        let (shapes, leaves) = area_shapes(doc, &roots, open_filled_as_closed);
        let editable = doc.editable();
        let mut masks = Masks::new();
        let mut unresolved = vec![];
        let inputs: Vec<(po::Shape, Rect, NodeId)> = shapes
            .into_iter()
            .zip(leaves)
            .filter(|(_, l)| editable(l.id))
            .filter_map(|(s, l)| {
                let s = unmasked(doc, l, s, &mut masks, &mut unresolved)?;
                let b = s.path.bounds()?;
                Some((s, b, outermost(doc, l.id, scope)))
            })
            .collect();
        let total = inputs.iter().map(|(_, b, _)| *b).reduce(|a, b| a.union(b));
        let gap = if gap.is_finite() { gap.clamp(0.0, SHAPE_BUILDER_MAX_GAP) } else { 0.0 };
        let input_segments: Vec<usize> = inputs.iter().map(|(s, ..)| s.path.subpaths.iter().map(|sp| sp.segment_count()).sum()).collect();
        let mut largest_first: Vec<usize> = (0..inputs.len()).collect();
        largest_first.sort_by_key(|&i| std::cmp::Reverse(input_segments.get(i).copied()));
        let segments: usize = input_segments.iter().sum();
        Self {
            inputs,
            input_segments,
            largest_first,
            total,
            gap,
            segments,
            fits: segments <= po::SHAPE_BUILDER_MAX_SEGMENTS,
            full: None,
            windows: vec![],
            one_shot: false,
            last: std::cell::RefCell::default(),
            unresolved,
            gaps_limited: false,
            only_made: false,
            missing: std::cell::Cell::default(),
        }
    }

    /// The finder for a single search: it keeps no more than one window's map at a time, since no
    /// later search takes them.
    #[must_use]
    pub fn one_shot(mut self) -> Self {
        self.windows.clear();
        self.one_shot = true;
        self
    }

    /// What [`Self::find`] gives for `p`, when the maps made for earlier searches and the last area
    /// found answer it. `None` when the search has more to do: a map or the outline of another area
    /// to make, with the paths that may cut it to check.
    fn find_made(&mut self, p: Point) -> Option<Option<EnclosedArea>> {
        self.missing.set(false);
        self.only_made = true;
        let area = self.find(p);
        self.only_made = false;
        (!self.missing.get()).then_some(area)
    }

    /// Did the last map's gap search pass its work limit? The area it found, or missed,
    /// may then run past a gap up to the gap length.
    pub fn gaps_limited(&self) -> bool {
        self.gaps_limited
    }

    /// Does a subpath that a clipping mask could not cut cross the area with outline `area`, which
    /// holds `p`, or come within the gap of it, give or take [`CONTACT`] ([`cuts`]), while the filled
    /// area of every mask around it reaches that far too? A mask whose outline stays out of that
    /// reach holds all of the area when it holds `p`, and none of it otherwise.
    fn unresolved_cuts(&self, area: &PathData, p: Point) -> bool {
        if self.unresolved.is_empty() {
            return false;
        }
        let Some(b) = area.bounds() else { return true };
        let contact = self.gap + CONTACT;
        let zone = b.inflate(contact, contact);
        let bez = area.to_bezpath();
        let reach = Reach { face: area, bez: &bez, zone, reach: contact };
        let mut budget = CUT_BUDGET;
        self.unresolved.iter().any(|(path, pb, masks)| {
            meet(pb, &zone)
                && masks
                    .iter()
                    .all(|(m, rule)| m.bounds().is_some_and(|mb| meet(&mb, &zone)) && (cuts(m, &reach, &mut budget) || path_contains(m, *rule, p)))
                && cuts(path, &reach, &mut budget)
        })
    }

    /// The segments a search may look at: those of the inputs, and those of the subpaths no clipping
    /// mask could cut and of their masks.
    fn workload(&self) -> usize {
        let count = |p: &PathData| p.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
        self.unresolved
            .iter()
            .fold(self.segments, |n, (path, _, masks)| n.saturating_add(count(path)).saturating_add(masks.iter().map(|(m, _)| count(m)).sum()))
    }

    /// The area under `p`: the smallest region of the map of the paths that holds `p`. None when
    /// `p` is in no enclosed area, or when a path left out to meet the segment limit may cut the
    /// area. A subpath that a clipping mask could not cut also rules out the area if the subpath
    /// crosses the area or comes within the gap of it where every mask around the subpath may show it.
    pub fn find(&mut self, p: Point) -> Option<EnclosedArea> {
        // Past its work limit the map of every path does not answer for a point whose nearby paths
        // are within the limit: the windows are searched first, as `shapeBuilder.copyRegion` does.
        if let Some((map, picked)) = self.full.as_ref().filter(|(map, _)| !map.gaps_limited()) {
            self.gaps_limited = false;
            return self.area_in(map, picked, &[], p);
        }
        // A point away from every path has no map, so the last search's answer does not stay.
        self.gaps_limited = false;
        let total = self.total?;
        // A gap bridge reaches at most `gap` past a path, so a window takes in every path within
        // that of it.
        let reach = self.gap + 1.0;
        if !holds(&total.inflate(reach, reach), p) {
            return None;
        }
        let mut window = self
            .inputs
            .iter()
            .filter(|(_, b, _)| holds(&b.inflate(reach, reach), p))
            .map(|(_, b, _)| *b)
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| Rect::from_center_size(p, (FIRST_WINDOW, FIRST_WINDOW)));
        let mut near = 0;
        let mut every_path = false;
        // The paths left out of the windows' maps to keep them within the segment limit, by index.
        let mut left_out = vec![false; self.inputs.len()];
        let mut any_left_out = false;
        for round in 0..=WINDOW_ROUNDS {
            let last = every_path || round == WINDOW_ROUNDS;
            if last && !self.fits {
                return None;
            }
            let zone = window.inflate(reach, reach);
            let mut picked: Vec<usize> = (0..self.inputs.len())
                .filter(|&i| last || (!left_out.get(i).is_some_and(|o| *o) && self.inputs.get(i).is_some_and(|(_, b, _)| meet(b, &zone))))
                .collect();
            // Past the segment limit a map keeps only the filled areas, so the paths with the most
            // segments stay out of the window's map.
            if !last {
                for i in self.over_limit(&picked) {
                    if let Some(o) = left_out.get_mut(i) {
                        *o = true;
                        any_left_out = true;
                    }
                }
                picked.retain(|&i| !left_out.get(i).is_some_and(|o| *o));
            }
            let every = picked.len() == self.inputs.len();
            if self.only_made && !self.made(&picked, every) {
                self.missing.set(true);
                return None;
            }
            if every {
                return self.find_in_full(p, picked);
            }
            // The map used last goes last; the first one goes when there are too many.
            if let Some(i) = self.windows.iter().position(|(_, of)| *of == picked) {
                let kept = self.windows.remove(i);
                self.windows.push(kept);
            } else {
                let most = if self.one_shot { 1 } else { WINDOW_MAPS };
                if self.windows.len() >= most {
                    self.windows.remove(0);
                }
                let map = self.make_map(&picked);
                self.windows.push((map, picked));
            }
            let (map, picked) = self.windows.last()?;
            self.gaps_limited = map.gaps_limited();
            let region = map.region_at(p);
            let face = region.and_then(|k| map.regions.get(k));
            let bounds = face.map(|(.., rb)| *rb);
            let before = window;
            match bounds {
                // A path left out that crosses the area or comes within its reach could cut it, and
                // only the map of every path would hold both. With a path left out, the paths have
                // too many segments for that map, so the region gives no area then.
                Some(rb) if within(&rb, &window) => {
                    let known = self.last.borrow().as_ref().is_some_and(|l| region.is_some_and(|k| l.is(k, picked, &left_out)));
                    if any_left_out
                        && !known
                        && let Some((k, face)) = region.zip(face)
                    {
                        if self.only_made {
                            self.missing.set(true);
                            return None;
                        }
                        if self.left_out_cuts(face, &left_out) {
                            self.last.replace(Some(LastArea { picked: picked.clone(), left_out: left_out.clone(), region: k, area: None }));
                        }
                    }
                    return self.area_in(map, picked, &left_out, p);
                }
                Some(rb) => window = window.union(rb),
                // No area of the paths near the point holds it: an area that does is bounded by
                // paths farther away. The window grows four times over a few rounds, and then the
                // next round maps every path.
                None if near < NEAR_ROUNDS => {
                    near += 1;
                    let (w, h) = (window.width().max(FIRST_WINDOW) * 4.0, window.height().max(FIRST_WINDOW) * 4.0);
                    window = window.union(Rect::from_center_size(window.center(), (w, h)));
                }
                None => window = total,
            }
            // A window that did not grow would give the same map again.
            if window == before {
                every_path = true;
            }
        }
        None
    }

    /// Finds the area in the map of every input, making the map if needed.
    fn find_in_full(&mut self, p: Point, picked: Vec<usize>) -> Option<EnclosedArea> {
        if self.full.is_none() {
            if self.one_shot {
                self.windows.clear();
            }
            let map = self.make_map(&picked);
            if !map.gaps_limited() {
                self.windows.clear();
            }
            self.full = Some((map, picked));
        }
        let (map, picked) = self.full.as_ref()?;
        self.gaps_limited = map.gaps_limited();
        self.area_in(map, picked, &[], p)
    }

    /// Does one of the inputs that `left_out` marks cross the area `face`, or come within the gap of
    /// it, give or take [`CONTACT`] ([`cuts`])? A bridge reaches at most the gap, so a path farther
    /// than that from the outline does not change the area.
    fn left_out_cuts(&self, (region, bez, bounds): &super::lookup::Face, left_out: &[bool]) -> bool {
        let contact = self.gap + CONTACT;
        let zone = bounds.inflate(contact, contact);
        let area = Reach { face: &region.path, bez, zone, reach: contact };
        let mut budget = CUT_BUDGET;
        self.inputs.iter().zip(left_out).any(|((s, b, _), out)| *out && meet(b, &zone) && cuts(&s.path, &area, &mut budget))
    }

    /// Is the map of the inputs `picked` kept from an earlier search? With `every`, they are all the
    /// inputs.
    fn made(&self, picked: &[usize], every: bool) -> bool {
        if every { self.full.is_some() } else { self.windows.iter().any(|(_, of)| of == picked) }
    }

    /// Makes the map of the inputs `picked`. The maps made before it let go of their sweeps, which
    /// are large.
    fn make_map(&mut self, picked: &[usize]) -> BuilderMap {
        for (older, _) in self.windows.iter_mut().chain(&mut self.full) {
            older.release_sweep();
        }
        let shapes: Vec<po::Shape> = picked.iter().filter_map(|&i| self.inputs.get(i).map(|(s, ..)| s.clone())).collect();
        BuilderMap::of_shapes(shapes, false, self.gap)
    }

    /// The inputs among `picked` to leave out of a map so that the rest fit the segment limit of
    /// one Shape Builder map: the ones with the most segments first. Empty when all of `picked` fit.
    fn over_limit(&self, picked: &[usize]) -> Vec<usize> {
        let segments = |i: usize| self.input_segments.get(i).copied().unwrap_or(0);
        let mut sum: usize = picked.iter().map(|&i| segments(i)).sum();
        // The usual case, which a hover meets at every move.
        if sum <= po::SHAPE_BUILDER_MAX_SEGMENTS {
            return vec![];
        }
        let mut candidates = vec![false; self.inputs.len()];
        for &i in picked {
            if let Some(c) = candidates.get_mut(i) {
                *c = true;
            }
        }
        let mut out = vec![];
        for &i in self.largest_first.iter().filter(|&&i| candidates.get(i).is_some_and(|c| *c)) {
            sum -= segments(i);
            out.push(i);
            if sum <= po::SHAPE_BUILDER_MAX_SEGMENTS {
                break;
            }
        }
        out
    }

    /// The area under `p` in `map`, made of the inputs `picked` (in its order). `left_out` marks
    /// the inputs left out of the map, by index, none of which comes near an area that is not in
    /// `last` yet: the front-most of them that covers the area decides where the new path goes when
    /// it is in front of the shape the map gives. None when a path left out or one no clipping mask
    /// could cut may cut the area. Every point of a region has the same answer, so the last one is
    /// kept.
    fn area_in(&self, map: &BuilderMap, picked: &[usize], left_out: &[bool], p: Point) -> Option<EnclosedArea> {
        let region = map.region_at(p)?;
        let same = |l: &LastArea| l.is(region, picked, left_out);
        if self.only_made && !self.last.borrow().as_ref().is_some_and(same) {
            self.missing.set(true);
            return None;
        }
        let last = match self.last.take().filter(same) {
            Some(last) => last,
            None => {
                let area = self.area_of(map, region, picked, left_out, p).filter(|a| !self.unresolved_cuts(&a.path, p));
                LastArea { picked: picked.to_vec(), left_out: left_out.to_vec(), region, area }
            }
        };
        let area = last.area.clone();
        self.last.replace(Some(last));
        area
    }

    /// The area that is the region `region` of `map`, which holds `p` ([`Self::area_in`]).
    fn area_of(&self, map: &BuilderMap, region: usize, picked: &[usize], left_out: &[bool], p: Point) -> Option<EnclosedArea> {
        let (region, ..) = map.regions.get(region)?;
        let path = map.face_merger(self.gap).merge(&[region]);
        if path.is_empty() {
            return None;
        }
        let anchors: Vec<Point> = region.path.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect();
        // The front-most shape that covers the area or that an anchor of its outline lies on. A
        // shape within the gap of an anchor counts only when no shape is along the area itself,
        // so a path near the area that bounds none of it does not decide where the new path goes.
        // Without a gap, an anchor is on a shape's outline within [`CONTACT`].
        let along = |gap: f64| {
            map.shapes.iter().enumerate().rev().find(|(i, s)| {
                let tol = if gap > 0.0 { outline_snap(&s.path) + gap } else { CONTACT };
                region.sources.contains(i)
                    || s.path.bounds().is_some_and(|b| {
                        let b = b.inflate(tol, tol);
                        anchors.iter().any(|q| holds(&b, *q) && s.path.nearest(*q).is_some_and(|(.., d)| d <= tol))
                    })
            })
        };
        let k = along(0.0).or_else(|| along(self.gap)).map_or(map.shapes.len().checked_sub(1)?, |(i, _)| i);
        let mapped = *picked.get(k)?;
        // A path left out comes near no part of the area, so it covers all of it or none of it.
        let covering =
            left_out.iter().enumerate().rev().find(|(i, out)| **out && *i > mapped && self.inputs.get(*i).is_some_and(|(s, ..)| covers(s, p)));
        let front = covering.map_or(mapped, |(i, _)| i);
        let above = self.inputs.get(front).map(|(.., id)| *id)?;
        Some(EnclosedArea { path, above, gaps_limited: map.gaps_limited() })
    }
}

/// The paths the Fill Area tool finds areas among: every layer's.
pub fn every_layer(doc: &Document) -> Vec<NodeId> {
    doc.layers.iter().map(|l| l.id).collect()
}

/// Fill Area (in the Live Paint Bucket's group): a click inside an area that visible, unlocked
/// paths on any layer enclose adds a new closed path of that area with the current fill and stroke
/// (`shapeBuilder.copyRegion`), directly above the front-most object along it. The paths stay as
/// they are and nothing needs to be selected. The area under the pointer is outlined while it
/// hovers. An area the command would refuse ([`EnclosedArea::gaps_limited`]) is not outlined: a
/// tooltip gives the reason, and so does the status bar after a click, also after one at a point
/// where the command refuses a search that finds no area. Gap Detection and Consider Open Filled
/// Paths as Closed are the Shape Builder's options.
#[derive(Default)]
pub struct FillAreaTool {
    gap_detection: bool,
    gap_length: f64,
    /// Consider Open Filled Paths as Closed turned off: a filled open path cuts areas as a line
    /// does.
    open_filled_cuts: bool,
    /// The finder for the document as it is, with the key it was made for. Away while a search
    /// runs on another thread.
    finder: Option<(FinderKey, AreaFinder)>,
    /// The area under the pointer, with the key of the finder that found it.
    hover: Option<(FinderKey, EnclosedArea)>,
    /// The point of the last search, whether or not it found an area. None also once a drag took
    /// the answer of its press away.
    searched: Option<Point>,
    /// Where the pointer last moved over the canvas, or pressed or was released since.
    at: Option<Point>,
    /// A hover search running on another thread.
    job: Option<HoverJob>,
    /// The key whose search on another thread failed: hovering does not search it again.
    failed: Option<FinderKey>,
    /// A press added the path as a preview, which the release keeps.
    pressing: bool,
    /// A press added nothing, so its release can update the hover.
    hover_on_release: bool,
    /// The last press put [`GAPS_LIMITED`] in the status bar: the next one not refused for that
    /// reason clears it.
    refused: bool,
}

/// The document revision, gap, open-filled rule, isolated object and stroke trimming key an
/// [`AreaFinder`] uses. It also tracks fonts and plug-ins for clipping path outlines, and placed
/// files for artboard membership while any artboard is locked.
type FinderKey = ((u64, u64), f64, bool, Option<NodeId>, u64, (u64, u64));

/// A search for the area under `p` on another thread, which hands back the finder it took.
struct HoverJob {
    key: FinderKey,
    p: Point,
    done: std::sync::mpsc::Receiver<(AreaFinder, Option<EnclosedArea>)>,
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// The hover searches this thread has started on other threads ([`hover_searches_started`]).
    static HOVER_SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many hover searches this thread has started on other threads, for tests that count them.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn hover_searches_started() -> usize {
    HOVER_SEARCHES.with(std::cell::Cell::get)
}

/// The paths to make a finder over, not read yet: a copy of the document, which shares its objects,
/// and the rest of what [`AreaFinder::new`] takes.
struct UnreadArt {
    doc: Document,
    roots: Vec<NodeId>,
    scope: Option<NodeId>,
    gap: f64,
    open_filled_as_closed: bool,
}

/// What a hover search looks through.
enum Search {
    /// A finder made before, or over few paths.
    Made(Box<AreaFinder>),
    /// So many paths, or paths clipped by so much, that another thread should make the finder too
    /// ([`source::is_heavy`]).
    Unread(Box<UnreadArt>),
}

impl Search {
    /// The finder, made here when it is not made yet.
    fn finder(self) -> AreaFinder {
        match self {
            Self::Made(finder) => *finder,
            Self::Unread(art) => AreaFinder::new(&art.doc, &art.roots, art.scope, art.gap, art.open_filled_as_closed),
        }
    }
}

/// Makes the finder of `search` when it is not made yet and runs its [`AreaFinder::find`] for `p` on
/// another thread; gives `search` back when no thread starts.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_find(search: Search, p: Point) -> Result<std::sync::mpsc::Receiver<(AreaFinder, Option<EnclosedArea>)>, Search> {
    HOVER_SEARCHES.with(|n| n.set(n.get() + 1));
    let (tx, done) = std::sync::mpsc::channel();
    let (back_tx, back) = std::sync::mpsc::channel::<Search>();
    let settings = source::ReadSettings::here();
    #[cfg(feature = "testing")]
    let gate = testing::take(testing::Work::Search);
    let spawned = std::thread::Builder::new().name("vectorcraft-fill-area".into()).spawn(move || {
        // The search comes in through a channel, so a thread that does not start leaves it here.
        let Ok(search) = back.recv() else { return };
        #[cfg(feature = "testing")]
        if let Some(gate) = gate {
            gate.wait();
        }
        let mut finder = match search {
            Search::Made(finder) => *finder,
            Search::Unread(art) => {
                let doc = art.doc.clone();
                settings.run(&doc, || Search::Unread(art).finder())
            }
        };
        let area = finder.find(p);
        // The tool may have dropped the receiver meanwhile (another tool, a new revision).
        let _ = tx.send((finder, area));
    });
    match spawned {
        Ok(_) => back_tx.send(search).map(|()| done).map_err(|e| e.0),
        Err(_) => Err(search),
    }
}

/// The web build has no threads.
#[cfg(target_arch = "wasm32")]
fn spawn_find(search: Search, _p: Point) -> Result<std::sync::mpsc::Receiver<(AreaFinder, Option<EnclosedArea>)>, Search> {
    Err(search)
}

impl FillAreaTool {
    /// A tool with the Shape Builder's default options.
    pub fn new() -> Self {
        Self { gap_length: GAP_LENGTHS[0], ..Self::default() }
    }

    fn gap(&self) -> f64 {
        if self.gap_detection { self.gap_length } else { 0.0 }
    }

    fn open_filled_as_closed(&self) -> bool {
        !self.open_filled_cuts
    }

    fn finder_key(&self, cx: &ToolContext) -> FinderKey {
        let trim = vectorcraft_effects::stroke::trim_key();
        let (outlines, placed) = crate::select::hover_inputs();
        let placed = if cx.doc.artboards.iter().any(|artboard| artboard.locked) { placed } else { 0 };
        (cx.revision, self.gap(), self.open_filled_as_closed(), cx.isolation, trim, (outlines, placed))
    }

    /// The finder for the document as `cx` has it, made again when the key changed. In isolation
    /// mode it takes only the isolated object's paths, as the command does.
    fn take_finder(&mut self, cx: &ToolContext) -> AreaFinder {
        self.take_search(cx).finder()
    }

    /// [`Self::take_finder`], but the paths are left unread when there is much to read in them.
    fn take_search(&mut self, cx: &ToolContext) -> Search {
        let key = self.finder_key(cx);
        if let Some((_, finder)) = self.finder.take().filter(|(k, _)| *k == key) {
            return Search::Made(Box::new(finder));
        }
        // An isolated object Fill Area does not work in gives a finder of no paths.
        let (roots, scope) = fill_area_roots(cx.doc, key.3, None).unwrap_or_default();
        let heavy = source::is_heavy(cx.doc, &roots);
        let unread = Search::Unread(Box::new(UnreadArt { doc: cx.doc.clone(), roots, scope, gap: key.1, open_filled_as_closed: key.2 }));
        if heavy { unread } else { Search::Made(Box::new(unread.finder())) }
    }

    /// The hover area when it is current and holds `p`.
    fn hover_holding(&self, cx: &ToolContext, p: Point) -> Option<&EnclosedArea> {
        self.hover.as_ref().filter(|(k, a)| *k == self.finder_key(cx) && path_contains(&a.path, FillRule::NonZero, p)).map(|(_, a)| a)
    }

    /// [`Self::hover_holding`] when it is also the answer for `p`. With Gap Detection on, an area
    /// answers only for the point it was searched at: the gap search over the paths near one point
    /// in it may pass the work limit, and the one over the paths near another point may not.
    fn hover_answering(&self, cx: &ToolContext, p: Point) -> Option<&EnclosedArea> {
        self.hover_holding(cx, p).filter(|_| self.gap() <= 0.0 || self.searched == Some(p))
    }

    /// The area under `p`, found here and now (a click), and whether the command refuses the point
    /// ([`AreaFinder::gaps_limited`]), which it does also when no area is found. A search running on
    /// another thread is waited for first, so its finder is not made again; no search starts for
    /// where the pointer moved meanwhile.
    fn area_at(&mut self, cx: &ToolContext, p: Point) -> (Option<EnclosedArea>, bool) {
        if let Some(a) = self.hover_answering(cx, p) {
            return (Some(a.clone()), a.gaps_limited);
        }
        self.settle(cx, true, false);
        let key = self.finder_key(cx);
        let mut finder = self.take_finder(cx);
        let area = finder.find(p);
        let limited = finder.gaps_limited();
        self.finder = Some((key, finder));
        (area, limited)
    }

    /// Looks for the area under `p` for the hover. A search of more than [`BACKGROUND_SEGMENTS`]
    /// segments runs on another thread, which also reads the paths when there are that many or their
    /// clipping paths take work, and [`Tool::poll`] takes its result; while one runs, a new
    /// position waits for it. With Gap Detection on, a position that the maps of the last searches
    /// answer ([`AreaFinder::find_made`]) needs no thread.
    fn hover_at(&mut self, cx: &ToolContext, p: Point) {
        self.at = Some(p);
        if self.hover_answering(cx, p).is_some() {
            return;
        }
        // The outline of an area the pointer left, or the answer for another point of it, goes at
        // once, while the next search runs.
        self.hover = None;
        if self.job.is_some() {
            return;
        }
        let key = self.finder_key(cx);
        if self.failed == Some(key) {
            return;
        }
        let search = self.take_search(cx);
        let Some(mut finder) = self.search_elsewhere(key, search, p) else { return };
        self.hover = finder.find(p).map(|a| (key, a));
        self.searched = Some(p);
        self.finder = Some((key, finder));
    }

    /// Answers the hover at `p` from the maps made before, or starts its search on another thread.
    /// Gives the finder back when neither is so: `p` is searched here.
    fn search_elsewhere(&mut self, key: FinderKey, search: Search, p: Point) -> Option<AreaFinder> {
        let search = match search {
            Search::Made(finder) if finder.workload() <= BACKGROUND_SEGMENTS => return Some(*finder),
            Search::Made(mut finder) => {
                // Each point has its own answer then, and the outline stays while the pointer moves in
                // the area.
                if self.gap() > 0.0
                    && let Some(area) = finder.find_made(p)
                {
                    self.hover = area.map(|a| (key, a));
                    self.searched = Some(p);
                    self.finder = Some((key, *finder));
                    return None;
                }
                Search::Made(finder)
            }
            unread @ Search::Unread(_) => unread,
        };
        match spawn_find(search, p) {
            Ok(done) => {
                self.job = Some(HoverJob { key, p, done });
                None
            }
            Err(search) => Some(search.finder()),
        }
    }

    /// Takes the result of the hover search on another thread when it is done (`wait`: waits for
    /// it), and with `follow` starts the search for where the pointer moved meanwhile.
    pub(super) fn settle(&mut self, cx: &ToolContext, wait: bool, follow: bool) {
        let Some(job) = self.job.take() else { return };
        let got = if wait {
            job.done.recv().ok()
        } else {
            match job.done.try_recv() {
                Ok(v) => Some(v),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.job = Some(job);
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            }
        };
        let Some((finder, area)) = got else {
            // The search failed (a bug in the planar map): hovering does not search it again, and
            // a click searches here, which reports the failure.
            self.failed = Some(job.key);
            self.hover = None;
            return;
        };
        let current = job.key == self.finder_key(cx);
        if current {
            self.finder = Some((job.key, finder));
        }
        // The area found shows wherever the pointer moved meanwhile, as long as it holds it. With Gap
        // Detection on, a search on another thread that follows for that point takes it away.
        let at = self.at;
        self.hover = area.filter(|a| current && at.is_some_and(|p| path_contains(&a.path, FillRule::NonZero, p))).map(|a| (job.key, a));
        self.searched = Some(job.p);
        if follow
            && let Some(p) = at
            && self.hover_answering(cx, p).is_none()
            && (p != job.p || !current)
        {
            self.hover_at(cx, p);
        }
    }
}

impl Tool for FillAreaTool {
    fn id(&self) -> &'static str {
        "fillArea"
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Move => {
                self.hover_at(cx, ev.pos);
                vec![]
            }
            PointerKind::Down => {
                self.hover_on_release = true;
                self.at = self.at.map(|_| ev.pos);
                let (area, limited) = self.area_at(cx, ev.pos);
                self.searched = Some(ev.pos);
                if limited {
                    self.refused = true;
                    // The pointer shows the refusal of an area, whatever a search at another point
                    // found.
                    self.hover = area.map(|a| (self.finder_key(cx), a));
                    return vec![Action::Status(GAPS_LIMITED.into())];
                }
                self.hover = None;
                // The reason an earlier click was refused does not stay for this one.
                let clear = std::mem::take(&mut self.refused).then(|| Action::ClearStatus(GAPS_LIMITED.into()));
                // A click in no enclosed area adds nothing.
                if area.is_none() {
                    return clear.into_iter().collect();
                }
                let mut params = json!({ "point": [ev.pos.x, ev.pos.y], "gap": self.gap() });
                if !self.open_filled_as_closed() {
                    params["openFilledAsClosed"] = json!(false);
                }
                // The path shows at once and is kept on the release; a press that is dropped (a
                // long or canceled touch, a second finger) or Escape before the release takes it
                // back.
                self.pressing = true;
                self.hover_on_release = false;
                clear.into_iter().chain([Action::Begin("Fill Area".into()), Action::Preview("shapeBuilder.copyRegion".into(), params)]).collect()
            }
            PointerKind::Up if std::mem::take(&mut self.pressing) => vec![Action::Commit],
            // After a press that added nothing, its refusal goes when the pointer leaves the point,
            // and the release hovers where it is.
            PointerKind::Drag if !self.pressing => {
                if self.hover.is_some() && self.hover_answering(cx, ev.pos).is_none() {
                    (self.hover, self.searched) = (None, None);
                }
                vec![]
            }
            PointerKind::Up if std::mem::take(&mut self.hover_on_release) && self.at.is_some() => {
                // Where the press was, the press has the answer, unless a drag took its refusal away.
                if self.at != Some(ev.pos) || self.searched.is_none() {
                    self.hover_at(cx, ev.pos);
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            self.hover_on_release = false;
            if std::mem::take(&mut self.pressing) {
                return vec![Action::Cancel];
            }
        }
        vec![]
    }

    fn busy(&self) -> bool {
        self.pressing
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.hover
            .iter()
            .filter(|(k, _)| *k == self.finder_key(cx))
            .filter_map(|(_, a)| {
                if a.gaps_limited {
                    return self.at.map(|at| gaps_limited_tip(cx, at));
                }
                Some(Overlay::Path { path: a.path.to_bezpath(), color: HIGHLIGHT_RED, width: 3.0, dashed: false })
            })
            .collect()
    }

    fn cursor(&self, cx: &ToolContext, p: Point, _m: Mods) -> Cursor {
        match self.hover_answering(cx, p) {
            Some(a) if a.gaps_limited => Cursor::NotAllowed,
            Some(_) => Cursor::LivePaintBucketFace,
            None => Cursor::LivePaintBucket,
        }
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
        self.at = None;
    }

    /// The area under a still pointer changes with the document and the view.
    fn wants_rehover(&self) -> bool {
        true
    }

    fn waiting(&self) -> bool {
        self.job.is_some()
    }

    fn poll(&mut self, cx: &ToolContext, wait: bool) -> Vec<Action> {
        self.settle(cx, wait, true);
        while wait && self.job.is_some() {
            self.settle(cx, true, true);
        }
        vec![]
    }

    /// The Shape Builder's Gap Detection, Gap Length and Consider Open Filled Paths as Closed,
    /// which the tool shares.
    fn options(&self) -> Value {
        json!({
            "gapDetection": self.gap_detection,
            "gapLength": self.gap_length,
            "openFilledAsClosed": self.open_filled_as_closed(),
        })
    }

    fn set_option(&mut self, key: &str, v: &Value) {
        match key {
            "gapDetection" => self.gap_detection = v.as_bool().unwrap_or(self.gap_detection),
            "gapLength" => {
                if let Some(n) = v.as_f64().filter(|n| n.is_finite()) {
                    self.gap_length = n.clamp(0.0, SHAPE_BUILDER_MAX_GAP);
                }
            }
            "openFilledAsClosed" => {
                if let Some(b) = v.as_bool() {
                    self.open_filled_cuts = !b;
                }
            }
            _ => {}
        }
        self.hover = None;
    }
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        check_builder_options(self.id(), &serde_json::Map::from_iter([(key.to_string(), v.clone())]))
    }
}

#[cfg(test)]
mod mask_boundary_tests {
    use super::*;
    use crate::testutil::{HELD_OUTSIDE_INPUTS, cx, doc_with_rect, doc_with_stroke_lobe_clip, hold_outside_inputs, paint};
    use craft_geom::shapes;

    fn shows_through(mask: &PathData, rule: FillRule, p: Point, dir: craft_geom::Vec2) -> bool {
        super::shows_through(&Area::new(mask.clone(), rule), p, dir)
    }

    fn in_own_mask(shape: po::Shape, mask: &PathData, rule: FillRule) -> Option<po::Shape> {
        super::in_own_mask(shape, &Area::new(mask.clone(), rule))
    }

    /// The mask of a clip is looked for among its members once, not once for each path in it, with
    /// the mask on top as well as at the bottom.
    #[test]
    fn a_clips_mask_is_looked_for_once_for_all_of_its_paths() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, NodeKind};

        for on_top in [false, true] {
            let mut doc = Document::new(400.0, 400.0);
            let mut members: Vec<Arc<Node>> = (0..40)
                .map(|i| {
                    let x = 10.0 * f64::from(i);
                    Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 8.0, 20.0)), Appearance::default_art()))
                })
                .collect();
            let mut mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-10.0, 5.0, 410.0, 15.0)), Appearance::default());
            mask.set_clipping_path(true);
            let at = if on_top { members.len() } else { 0 };
            members.insert(at, Arc::new(mask));
            let clip = Node::new(doc.alloc_id(), NodeKind::Group { children: members, clip: true });
            let (layer, id) = (doc.default_layer(), clip.id);
            doc.insert(layer, usize::MAX, clip).unwrap();
            // The layer and the clip around the paths, each looked at once.
            let before = MASK_LOOKUPS.with(std::cell::Cell::get);
            let finder = AreaFinder::new(&doc, &[id], None, 0.0, false);
            assert_eq!(MASK_LOOKUPS.with(std::cell::Cell::get) - before, 2, "mask on top: {on_top}");
            // Each path is cut to the mask's height.
            let bars = finder.inputs.iter().filter(|(_, b, _)| (b.width() - 8.0).abs() < 1e-6).collect::<Vec<_>>();
            assert_eq!(bars.len(), 40, "mask on top: {on_top}");
            assert!(bars.iter().all(|(_, b, _)| b.y0 >= 5.0 - 1e-6 && b.y1 <= 15.0 + 1e-6), "mask on top: {on_top}");
        }
    }

    /// Trimming a live mask invalidates the cached finder and any pending search of its old paths.
    #[test]
    fn fill_area_refreshes_its_finder_when_stroke_trimming_changes() {
        use vectorcraft_effects::stroke::with_trim_inner_lobes;

        let (doc, a, b) = doc_with_stroke_lobe_clip();
        let (selection, paint) = (Default::default(), paint());
        let cx = cx(&doc, &selection, &paint);
        let p = a.lerp(b, 0.5);
        let has_edge = |finder: &AreaFinder| finder.inputs.iter().any(|(s, ..)| s.path.nearest(p).is_some_and(|(.., d)| d < CONTACT));
        let mut tool = FillAreaTool::new();
        let key = with_trim_inner_lobes(false, || {
            let _ = tool.area_at(&cx, p);
            assert!(has_edge(&tool.finder.as_ref().unwrap().1));
            tool.finder_key(&cx)
        });
        with_trim_inner_lobes(true, || {
            assert!(!has_edge(&tool.take_finder(&cx)));
        });

        let old = with_trim_inner_lobes(false, || tool.take_finder(&cx));
        let (tx, done) = std::sync::mpsc::channel();
        assert!(tx.send((old, None)).is_ok());
        tool.job = Some(HoverJob { key, p, done });
        with_trim_inner_lobes(true, || {
            tool.settle(&cx, false, false);
            assert!(tool.finder.is_none(), "the completed search used the old mask");
        });
    }

    /// Searches reuse paths across placed file changes when every artboard is unlocked, and read
    /// them again when fonts or plug-ins change.
    #[test]
    fn fill_area_reads_the_paths_again_after_a_change_outside_the_document() {
        let _held = hold_outside_inputs();
        let (doc, _) = doc_with_rect();
        let (selection, paint) = (Default::default(), paint());
        let cx = cx(&doc, &selection, &paint);
        let mut tool = FillAreaTool::new();
        let before = source::READS.with(std::cell::Cell::get);
        let mut reads_after = |inputs: (u64, u64)| {
            HELD_OUTSIDE_INPUTS.set(Some(inputs));
            assert!(tool.area_at(&cx, Point::new(150.0, 150.0)).0.is_some());
            source::READS.with(std::cell::Cell::get) - before
        };
        assert_eq!([reads_after((1, 0)), reads_after((1, 0)), reads_after((1, 1)), reads_after((2, 1))], [1, 1, 1, 2]);
    }

    /// A search that widens over several windows leaves a finder for one search with the last
    /// window's map alone. A finder kept for the hover keeps several. Both find the same area and
    /// both release their window maps when the map of every path answers.
    #[test]
    fn fill_area_one_shot_finder_keeps_one_window_map() {
        let mut d = Document::new(800.0, 600.0);
        let l = d.layers[0].id;
        let square = |x: f64, y: f64| shapes::rectangle(Rect::new(x, y, x + 5.0, y + 5.0));
        let side = |a: (f64, f64), b: (f64, f64)| PathData::single(SubPath::polyline(&[a.into(), b.into()], false));
        let art = [
            // Larger and larger windows around (100, 100), which is in no area, reach these.
            square(0.0, 100.0),
            square(140.0, 100.0),
            square(300.0, 100.0),
            square(900.0, 100.0),
            // Four lines enclose (5000, 5000), and the square there is nearer than they are.
            square(5040.0, 5000.0),
            side((4880.0, 4900.0), (5120.0, 4900.0)),
            side((4880.0, 5100.0), (5120.0, 5100.0)),
            side((4900.0, 4880.0), (4900.0, 5120.0)),
            side((5100.0, 4880.0), (5100.0, 5120.0)),
        ];
        let roots = art.map(|path| {
            let id = d.alloc_id();
            d.insert(Some(l), 0, Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
            id
        });
        let new = || AreaFinder::new(&d, &roots, None, 0.0, false);
        let mut kept = new();
        for (p, found) in [(Point::new(5000.0, 5000.0), true), (Point::new(100.0, 100.0), false)] {
            let mut once = new().one_shot();
            let area = once.find(p);
            assert_eq!(area.is_some(), found, "{p:?}");
            assert_eq!(area, kept.find(p), "{p:?}");
            if found {
                assert!(kept.windows.len() > 1);
                assert!(kept.full.is_none());
            } else {
                assert!(kept.windows.is_empty());
                assert!(kept.full.is_some());
            }
            assert_eq!((once.windows.len(), once.full.is_some()), if found { (1, false) } else { (0, true) }, "{p:?}");
        }
    }

    /// Of the maps a finder keeps, only the one made last holds its sweep. A map that let go of its
    /// sweep gives the same area as before.
    #[test]
    fn fill_area_keeps_the_sweep_of_the_newest_map_only() {
        let mut d = Document::new(2000.0, 2000.0);
        let l = d.layers[0].id;
        // Two pairs of overlapping squares, far apart: each pair is a window of its own.
        let roots = [0.0, 50.0, 1000.0, 1050.0].map(|x| {
            let id = d.alloc_id();
            let square = shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
            d.insert(Some(l), 0, Node::path(id, square, vectorcraft_doc::Appearance::default_art())).unwrap();
            id
        });
        let mut finder = AreaFinder::new(&d, &roots, None, 0.0, false);
        let [near, far] = [75.0, 1075.0].map(|x| Point::new(x, 50.0));
        let held = |finder: &AreaFinder| finder.windows.iter().map(|(map, _)| map.holds_sweep()).collect::<Vec<_>>();
        let area = finder.find(near).expect("the first pair overlaps here");
        assert_eq!(held(&finder), [true]);
        assert!(finder.find(far).is_some());
        assert_eq!(held(&finder), [false, true]);
        // The first pair's map answers again and goes last.
        assert_eq!(finder.find(near), Some(area));
        assert_eq!(held(&finder), [true, false]);
        // Between the pairs no window has an area, and the map of every path is made.
        assert_eq!(finder.find(Point::new(500.0, 50.0)), None);
        assert!(finder.windows.is_empty());
        let full_holds = |finder: &AreaFinder| finder.full.as_ref().map(|(map, _)| map.holds_sweep());
        assert_eq!(full_holds(&finder), Some(true));
        // Past its gap search's work limit that map stays, and windows are searched first.
        finder.full.as_mut().unwrap().0.gaps_limited = std::sync::OnceLock::from(true);
        assert!(finder.find(far).is_some());
        assert_eq!((held(&finder), full_holds(&finder)), (vec![true], Some(false)));
    }

    /// A path with too many segments for a window's map, checked against the area of the last
    /// search, needs no other search for another point of that area, whether it crosses the area,
    /// which is not found then, or not.
    #[test]
    fn fill_area_reuses_the_last_area_beside_a_path_left_out_of_its_map() {
        // The path runs around two sides of the square, or into it.
        for (end, crosses) in [(Point::new(150.0, 150.0), false), (Point::new(50.0, 50.0), true)] {
            let mut d = Document::new(800.0, 600.0);
            let l = d.layers[0].id;
            let n = po::SHAPE_BUILDER_MAX_SEGMENTS;
            let mut pts: Vec<Point> = (0..=n).map(|k| Point::new(-50.0 + 200.0 * k as f64 / n as f64, -50.0)).collect();
            pts.push(end);
            let roots = [PathData::single(SubPath::polyline(&pts, false)), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0))].map(|path| {
                let id = d.alloc_id();
                d.insert(Some(l), 0, Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
                id
            });
            let mut finder = AreaFinder::new(&d, &roots, None, 0.0, false);
            let area = finder.find(Point::new(20.0, 80.0));
            assert_eq!(area.is_some(), !crosses);
            assert_eq!(finder.find_made(Point::new(30.0, 70.0)), Some(area), "crosses: {crosses}");
        }
    }

    #[test]
    fn fill_area_mask_rounded_rectangles_cancel() {
        rounded_copies_cancel(false);
    }

    #[test]
    fn fill_area_mask_rounded_circles_cancel() {
        rounded_copies_cancel(true);
    }

    fn rounded_copies_cancel(round: bool) {
        for origin in [0.0, 1_000_000.0] {
            let outline: fn(Rect) -> PathData = if round { shapes::ellipse } else { shapes::rectangle };
            let original = outline(Rect::new(origin, origin, origin + 100.0, origin + 100.0));
            let mut moved = original.clone();
            for _ in 0..100 {
                moved = moved.transformed(craft_geom::Affine::translate((0.1, 0.1)));
            }
            moved = moved.transformed(craft_geom::Affine::translate((-10.0, -10.0)));
            assert_ne!(original, moved, "the round trip leaves coordinate rounding");
            let mut mask = original.clone();
            mask.subpaths.extend(moved.subpaths);
            for i in 0..original.subpaths[0].segment_count() {
                let curve = original.subpaths[0].segment(i);
                let p = curve.eval(0.5);
                let dir = curve.deriv().eval(0.5).to_vec2();
                assert!(!shows_through(&mask, FillRule::EvenOdd, p, dir), "rounded copies cancel: round {round}, origin {origin}, segment {i}");
                assert!(
                    shows_through(&mask, FillRule::NonZero, p, dir),
                    "rounded copies retain nonzero fill: round {round}, origin {origin}, segment {i}"
                );
            }
        }
    }

    #[test]
    fn fill_area_mask_samples_stay_beside_the_boundary() {
        let outer = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let p = Point::new(50.0, 0.0);
        let dir = craft_geom::Vec2::new(1.0, 0.0);
        let mut ring = outer.clone();
        ring.subpaths.extend(shapes::rectangle(Rect::new(0.00005, 0.00005, 99.99995, 99.99995)).subpaths);
        assert!(shows_through(&ring, FillRule::EvenOdd, p, dir));
        assert!(shows_through(&ring, FillRule::EvenOdd, Point::new(50.0, -0.0000005), dir), "rounding onto the edge");
        assert!(!shows_through(&ring, FillRule::EvenOdd, Point::new(50.0, -0.005), dir), "outside the mask");

        let mut canceled = outer.clone();
        canceled.subpaths.extend(outer.subpaths);
        // A separate filled island near a canceled edge must not make that edge visible.
        canceled.subpaths.extend(shapes::rectangle(Rect::new(49.0, 0.00005, 51.0, 0.0002)).subpaths);
        assert!(!shows_through(&canceled, FillRule::EvenOdd, p, dir));
        assert!(shows_through(&canceled, FillRule::EvenOdd, Point::new(50.0, 0.0001), dir), "the island itself shows");

        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        let curve = circle.subpaths[0].segment(0);
        let (p, dir) = (curve.eval(0.5), curve.deriv().eval(0.5).to_vec2());
        let mut copies = circle.clone();
        copies.subpaths.extend(circle.subpaths.clone());
        assert!(shows_through(&copies, FillRule::NonZero, p, dir), "coincident curves still border a nonzero fill");
        assert!(!shows_through(&copies, FillRule::EvenOdd, p, dir), "coincident curves cancel under even-odd");
        let mut back = circle;
        back.reverse();
        copies.subpaths.extend(back.subpaths);
        assert!(shows_through(&copies, FillRule::NonZero, p, dir), "a reversed copy leaves one filled contour");
    }

    #[test]
    fn fill_area_own_mask_keeps_visible_parts_and_uncuttable_paths() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let visible = shapes::rectangle(Rect::new(200.0, 0.0, 300.0, 100.0));
        let mut mask = square.clone();
        mask.subpaths.extend(square.subpaths.clone());
        mask.subpaths.extend(visible.subpaths.clone());
        let mut path = square.clone();
        path.subpaths.extend(visible.subpaths);
        let kept = in_own_mask(po::Shape::new(path, FillRule::NonZero, 1), &mask, FillRule::EvenOdd).unwrap();
        assert!(kept.path.bounds().unwrap().x0 > 100.0, "only the visible component remains");

        let mut overlap = square.clone();
        overlap.subpaths.extend(shapes::rectangle(Rect::new(50.0, 0.0, 100.0, 100.0)).subpaths);
        let kept = in_own_mask(po::Shape::new(square.clone(), FillRule::NonZero, 1), &overlap, FillRule::EvenOdd).unwrap();
        assert!(kept.path.bounds().unwrap().x1 < 75.0, "only the visible part of a contour remains");

        let anchors = square.subpaths[0].anchors.iter().cloned().cycle().take(po::addons::pathtools::MAX_CROSSING_SEGMENTS + 1).collect();
        let large = SubPath::new(anchors, true);
        assert!(split(&large, &Area::new(mask.clone(), FillRule::EvenOdd)).is_none(), "the crossing limit was reached");
        let path = PathData::single(large);
        let kept = in_own_mask(po::Shape::new(path.clone(), FillRule::NonZero, 1), &mask, FillRule::EvenOdd).unwrap();
        assert_eq!(kept.path, path, "a mask's own outline is retained when it cannot be split");
    }

    #[test]
    fn fill_area_mask_samples_reject_missing_geometry_or_direction() {
        let mask = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let p = Point::new(50.0, 0.0);
        for dir in [craft_geom::Vec2::ZERO, craft_geom::Vec2::new(f64::INFINITY, 0.0)] {
            assert!(!shows_through(&mask, FillRule::NonZero, p, dir));
        }
        assert!(!shows_through(&PathData::default(), FillRule::NonZero, p, craft_geom::Vec2::new(1.0, 0.0)));
    }
}
