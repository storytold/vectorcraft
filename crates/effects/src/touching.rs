//! Shapes that touch along an edge with a gap between them that is too thin to see.
//!
//! The path operations join two shapes only where their edges meet to within the tolerance of the
//! sweep, about a millionth of a point. Shapes that were placed side by side by rounded numbers often
//! miss each other by more than that, and stay two outlines with a hairline between them.
//! [`close_gaps`] puts such edges on each other before the shapes are combined.

use std::cell::Cell;
use std::collections::BTreeMap;

use craft_geom::{BezPath, CubicBez, FillRule, Line, ParamCurve as _, PathData, PathEl, PathSeg, Point, Rect, Shape as _, SubPath, Vec2, bez};
use craft_pathops::{PathfinderOp, Shape};
use kurbo::{ParamCurveDeriv as _, ParamCurveNearest as _, QuadBez};
use vectorcraft_three_d::spend_geometry_work;

/// The widest gap that [`close_gaps`] closes, in points: 10 micrometers. A lower Precision closes only
/// gaps up to that precision.
pub const WIDEST_CLOSED_GAP: f64 = 72.0 / 2540.0;

/// Edges this near each other already meet, in points. It is below the tolerance of the sweep.
const MEETS: f64 = 1e-7;

/// Largest coordinate of a shape whose edges are moved. Past it a thin gap is no longer exact.
const MAX_COORDINATE: f64 = 1e8;

/// Most steps that one search takes ([`Work`]). Counts boxes checked, pairs measured, stretches checked for
/// overlap, and the points at which the pieces put in their place are measured.
const MAX_STEPS: usize = 1 << 25;

/// Steps to measure two straight edges against each other.
const LINE_STEPS: usize = 64;

/// Steps to measure two edges against each other when one of them is a curve.
const CURVE_STEPS: usize = 512;

/// How many times two edges are halved to tell whether they can run beside each other when one of them is a curve.
const CURVE_HALVINGS: u32 = 6;

/// Points an edge is measured at, apart from its end and those beside the ends of the other edge.
const SAMPLES: u32 = 8;

/// Most parts of a piece that are measured to tell whether all of it stays beside an edge.
const MAX_PARTS: usize = 1 << 12;

/// The search for gaps took more steps than it may, so no gap was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooManyEdges;

/// The precision to close the gaps between the shapes that `op` takes at ([`close_gaps`]): `precision` for
/// the operations that join shapes that touch along an edge, and 0, which closes none, for the others.
pub fn joining_precision(op: PathfinderOp, precision: f64) -> f64 {
    if matches!(op, PathfinderOp::Unite | PathfinderOp::Exclude | PathfinderOp::Merge) { precision } else { 0.0 }
}

/// The paths of `paths`, back to front, that change for an operation that joins them at `precision` points,
/// by their index. Where an edge of a path runs beside an edge of one behind it with a gap of at most
/// `precision`, and at most [`WIDEST_CLOSED_GAP`], that part of it is put on the edge behind it. Gaps inside
/// one path stay, and so do paths that overlap, that meet at a point or whose edges only pass near each other.
pub fn close_gaps(paths: &[(&PathData, FillRule)], precision: f64) -> Result<Vec<(usize, PathData)>, TooManyEdges> {
    close_gaps_within(paths, precision, MAX_STEPS)
}

/// [`close_gaps`] in at most `steps` steps.
fn close_gaps_within(paths: &[(&PathData, FillRule)], precision: f64, steps: usize) -> Result<Vec<(usize, PathData)>, TooManyEdges> {
    if paths.len() < 2 || precision.is_nan() || precision <= MEETS {
        return Ok(vec![]);
    }
    let widest = widest_at(precision);
    let bounds: Vec<Option<Rect>> = paths.iter().map(|(path, _)| Edges::bounds_of(path)).collect();
    let work = Work(Cell::new(steps));
    let beside = beside_each_other(&bounds, 4.0 * widest, &work)?;
    let mut edges = edges_beside(paths.iter().copied(), &beside, |_| true);
    let mut closed = vec![];
    for (i, behind) in beside.into_iter().enumerate() {
        let Some(Some(front)) = edges.get(i) else { continue };
        let behind = behind.iter().filter_map(|&k| edges.get(k)?.as_ref());
        let moved = moved_onto(front, behind, widest, &work)?;
        let Some((path, rule)) = paths.get(i).filter(|_| !moved.is_empty()) else { continue };
        let path = with_contours(path, moved);
        if let Some(moved) = Edges::of(&path, *rule) {
            edges[i] = Some(moved);
            closed.push((i, path));
        }
    }
    Ok(closed)
}

/// The widest gap closed at `precision`. The gap of coordinates that are not exact in binary can be a rounding
/// error wider than their decimals.
fn widest_at(precision: f64) -> f64 {
    precision.min(WIDEST_CLOSED_GAP) * (1.0 + 1e-6)
}

/// Can an edge of one of `paths`, back to front, that `joined` marks have a gap to one behind it that
/// [`close_gaps`] closes at `precision`, also after other shapes cut parts off the edges and the areas? `true`
/// where that is not certain.
pub(crate) fn may_leave_gaps(paths: &[(PathData, FillRule)], joined: &[bool], precision: f64) -> Result<bool, TooManyEdges> {
    let widest = widest_at(precision);
    let bounds: Vec<Option<Rect>> = paths.iter().map(|(path, _)| Edges::bounds_of(path)).collect();
    let work = Work(Cell::new(MAX_STEPS));
    let beside = beside_each_other(&bounds, widest, &work)?;
    let is_joined = |i: usize| joined.get(i) == Some(&true);
    let edges = edges_beside(paths.iter().map(|(path, rule)| (path, *rule)), &beside, is_joined);
    for (i, behind) in beside.into_iter().enumerate() {
        let Some(Some(front)) = edges.get(i).filter(|_| is_joined(i)) else { continue };
        for back in behind.iter().filter_map(|&k| edges.get(k)?.as_ref()) {
            for edge in front.bands.near(&front.boxes, back.bounds.inflate(widest, widest), &work)? {
                for k in back.bands.near(&back.boxes, front.boxes[edge].inflate(widest, widest), &work)? {
                    if may_run_beside(&front.segs[edge], &back.segs[k], widest, &work)? {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

/// Can a part of `front` run beside a part of `back` with a gap of at most `widest`? Curves are compared in small
/// pieces. Edges that meet all along, or that cross at an angle, do not.
fn may_run_beside(front: &PathSeg, back: &PathSeg, widest: f64, work: &Work) -> Result<bool, TooManyEdges> {
    let halvings = match (front, back) {
        (PathSeg::Line(a), PathSeg::Line(b)) if apart(a, b, widest) => return Ok(false),
        (PathSeg::Line(_), PathSeg::Line(_)) => 0,
        _ => CURVE_HALVINGS,
    };
    let halves = |seg: &PathSeg| [seg.subsegment(0.0..0.5), seg.subsegment(0.5..1.0)];
    let leaves_gap = |seg: &PathSeg, beside: &PathSeg| {
        [0.0, 0.5, 1.0].into_iter().any(|t| {
            let p = seg.eval(t);
            let f = foot(beside, p);
            f.gap > MEETS && !passes_end(beside, &f, p)
        })
    };
    let mut parts = vec![(*front, *back, halvings)];
    while let Some((a, b, halvings)) = parts.pop() {
        work.spend(1)?;
        if !overlaps(control_box(&a).inflate(widest, widest), control_box(&b)) {
            continue;
        }
        if halvings > 0 {
            parts.extend(halves(&a).into_iter().flat_map(|a| halves(&b).map(|b| (a, b, halvings - 1))));
            continue;
        }
        work.spend(LINE_STEPS)?;
        // Edges that run along each other have about the same direction ([`runs_along`]). A piece of a long curve
        // that still turns can have any.
        let [of_a, of_b] = [&a, &b].map(|seg| [0.0, 1.0].map(|t| bez::tangent(seg, t)));
        let turns = |[from, to]: [Vec2; 2]| from.dot(to) < 0.98;
        let along = turns(of_a) || turns(of_b) || of_a[0].dot(of_b[0]).abs() >= 0.8;
        if along && (leaves_gap(&a, back) || leaves_gap(&b, front)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// [`close_gaps`] between the shapes, back to front, that `op` joins where they touch ([`joining_precision`]):
/// all of them for Unite and Exclude, and those with the same key for Merge. On an error they stay as they are.
pub fn close_shape_gaps(op: PathfinderOp, shapes: &mut [Shape], precision: f64) -> Result<(), TooManyEdges> {
    let precision = joining_precision(op, precision);
    let mut joined: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, shape) in shapes.iter().enumerate() {
        joined.entry(if op == PathfinderOp::Merge { shape.key } else { 0 }).or_default().push(i);
    }
    let mut closed = vec![];
    for at in joined.values() {
        let paths: Vec<(&PathData, FillRule)> = at.iter().map(|&i| (&shapes[i].path, shapes[i].rule)).collect();
        closed.extend(close_gaps(&paths, precision)?.into_iter().map(|(k, path)| (at[k], path)));
    }
    for (i, path) in closed {
        shapes[i].path = path;
    }
    Ok(())
}

/// The steps that a search has left. They count as steps of 3D geometry too ([`spend_geometry_work`]), so a
/// search for a 3D effect also stops at the limit of that.
struct Work(Cell<usize>);

impl Work {
    fn spend(&self, steps: usize) -> Result<(), TooManyEdges> {
        let left = self.0.get().checked_sub(steps);
        self.0.set(left.unwrap_or(0));
        if left.is_some() && spend_geometry_work(steps) { Ok(()) } else { Err(TooManyEdges) }
    }
}

/// Boxes sorted into bands of equal height, to find those near a place.
struct Bands {
    top: f64,
    height: f64,
    /// The boxes that reach into each band, by their index.
    bands: Vec<Vec<usize>>,
}

impl Bands {
    /// Bands without boxes, for `boxes` that `bounds` is around. There are fewer for tall boxes, so that a
    /// box is in five bands on average at most.
    fn around(boxes: &[Rect], bounds: Rect) -> Self {
        let heights: f64 = boxes.iter().map(Rect::height).sum();
        let most = boxes.len() as f64;
        let count = (4.0 * most * bounds.height() / heights.max(f64::MIN_POSITIVE)).min(most / 4.0).max(1.0) as usize;
        Self { top: bounds.y0, height: bounds.height().max(f64::MIN_POSITIVE), bands: vec![vec![]; count] }
    }

    fn at(&self, y: f64) -> usize {
        let at = (y - self.top) / self.height * self.bands.len() as f64;
        (at.max(0.0) as usize).min(self.bands.len() - 1)
    }

    fn add(&mut self, i: usize, r: Rect) {
        let (first, last) = (self.at(r.y0), self.at(r.y1));
        self.bands[first..=last].iter_mut().for_each(|band| band.push(i));
    }

    /// The boxes that overlap `around`, each once. `boxes` has all of them by their index.
    fn near(&self, boxes: &[Rect], around: Rect, work: &Work) -> Result<Vec<usize>, TooManyEdges> {
        let mut found = vec![];
        let first = self.at(around.y0);
        for band in first..=self.at(around.y1) {
            work.spend(self.bands[band].len())?;
            // A box in several of the bands is found in the first one.
            let starts_here = |i: &usize| self.at(boxes[*i].y0).max(first) == band;
            found.extend(self.bands[band].iter().copied().filter(|i| overlaps(boxes[*i], around) && starts_here(i)));
        }
        Ok(found)
    }
}

/// The edges of each of `paths` that `is_front` takes and that has others behind it in `beside`
/// ([`beside_each_other`]), and of those others. `None` for a path that is beside no other.
fn edges_beside<'p>(
    paths: impl Iterator<Item = (&'p PathData, FillRule)>,
    beside: &[Vec<usize>],
    is_front: impl Fn(usize) -> bool,
) -> Vec<Option<Edges>> {
    let mut compared = vec![false; beside.len()];
    for (i, behind) in beside.iter().enumerate().filter(|(i, behind)| !behind.is_empty() && is_front(*i)) {
        compared[i] = true;
        behind.iter().for_each(|&k| compared[k] = true);
    }
    paths.zip(compared).map(|((path, rule), compared)| if compared { Edges::of(path, rule) } else { None }).collect()
}

/// For each shape, those behind it whose bounds are at most `reach` from its own, back to front.
fn beside_each_other(bounds: &[Option<Rect>], reach: f64, work: &Work) -> Result<Vec<Vec<usize>>, TooManyEdges> {
    let mut beside = vec![vec![]; bounds.len()];
    let shapes: Vec<(usize, Rect)> = bounds.iter().enumerate().filter_map(|(i, bounds)| Some((i, (*bounds)?))).collect();
    let boxes: Vec<Rect> = shapes.iter().map(|(_, bounds)| *bounds).collect();
    let Some(bounds) = boxes.iter().copied().reduce(|a, b| a.union(b)) else { return Ok(beside) };
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| boxes[a].x0.total_cmp(&boxes[b].x0));
    let mut open = Bands::around(&boxes, bounds);
    for at in order {
        let around = boxes[at].inflate(reach, reach);
        // Those that end before this one starts are beside none of the shapes that follow.
        for band in open.at(around.y0)..=open.at(around.y1) {
            work.spend(open.bands[band].len())?;
            open.bands[band].retain(|&k| boxes[k].x1 >= around.x0);
        }
        for k in open.near(&boxes, around, work)? {
            let (a, b) = (shapes[at].0, shapes[k].0);
            beside[a.max(b)].push(a.min(b));
        }
        open.add(at, boxes[at]);
    }
    beside.iter_mut().for_each(|behind| behind.sort_unstable());
    Ok(beside)
}

/// `path` with the contours that `moved` has by their index in place of its own.
fn with_contours(path: &PathData, moved: Vec<(usize, BezPath)>) -> PathData {
    let mut path = path.clone();
    for (i, contour) in moved {
        if let (Some(slot), Some(sub)) = (path.subpaths.get_mut(i), PathData::from_bezpath(&contour).subpaths.into_iter().next()) {
            *slot = sub;
        }
    }
    path
}

/// Do `a` and `b` overlap or touch?
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// The edges around the area that a path fills, with a lookup by height.
struct Edges {
    rule: FillRule,
    bounds: Rect,
    /// The edges of all contours, one contour after another.
    segs: Vec<PathSeg>,
    /// Does the contour turn a corner where each edge starts, and where it ends?
    corners: Vec<[bool; 2]>,
    /// The box around the control points of each edge.
    boxes: Vec<Rect>,
    /// The index of each contour in the path and the end of its edges in `segs`.
    contours: Vec<(usize, usize)>,
    bands: Bands,
}

/// Are all coordinates of `path` at most [`MAX_COORDINATE`]? One that is not a number passes no comparison.
fn has_exact_coordinates(path: &PathData) -> bool {
    let exact = |p: Point| p.x.abs() <= MAX_COORDINATE && p.y.abs() <= MAX_COORDINATE;
    path.anchors().all(|(_, _, a)| exact(a.p) && exact(a.h_in) && exact(a.h_out))
}

/// The contours of `path` that have edges, by their index.
fn contours_with_edges(path: &PathData) -> impl Iterator<Item = (usize, &SubPath)> {
    path.subpaths.iter().enumerate().filter(|(_, sub)| sub.anchors.len() >= 2)
}

/// Make `outline` the outline of the area that `sub` fills, closed with a line when `sub` is open.
fn fill_outline(sub: &SubPath, outline: &mut BezPath) {
    outline.truncate(0);
    if sub.closed {
        sub.to_bezpath_into(outline);
    } else {
        sub.closed_for_fill().to_bezpath_into(outline);
    }
}

/// Tests: how many paths [`Edges::of`] listed the edges of on this thread.
#[cfg(test)]
thread_local! {
    static EDGE_LISTS: Cell<usize> = const { Cell::new(0) };
}

impl Edges {
    /// The `bounds` of [`Self::of`], without a list of the edges. `None` for the same paths.
    fn bounds_of(path: &PathData) -> Option<Rect> {
        if !has_exact_coordinates(path) {
            return None;
        }
        let mut contour = BezPath::new();
        let mut bounds: Option<Rect> = None;
        for (_, sub) in contours_with_edges(path) {
            fill_outline(sub, &mut contour);
            for seg in contour.segments().filter(bez::has_length) {
                let edge = control_box(&seg);
                bounds = Some(bounds.map_or(edge, |b| b.union(edge)));
            }
        }
        bounds
    }

    /// `None` for a path that fills nothing or has coordinates past [`MAX_COORDINATE`].
    fn of(path: &PathData, rule: FillRule) -> Option<Self> {
        #[cfg(test)]
        EDGE_LISTS.set(EDGE_LISTS.get() + 1);
        if !has_exact_coordinates(path) {
            return None;
        }
        let (mut segs, mut corners, mut contours) = (vec![], vec![], vec![]);
        let mut contour = BezPath::new();
        for (i, sub) in contours_with_edges(path) {
            fill_outline(sub, &mut contour);
            let start = segs.len();
            segs.extend(contour.segments().filter(bez::has_length));
            corners.extend(corners_of(&segs[start..]));
            contours.push((i, segs.len()));
        }
        let boxes: Vec<Rect> = segs.iter().map(control_box).collect();
        let bounds = boxes.iter().copied().reduce(|a, b| a.union(b))?;
        let mut bands = Bands::around(&boxes, bounds);
        boxes.iter().enumerate().for_each(|(i, r)| bands.add(i, *r));
        Some(Self { rule, bounds, segs, corners, boxes, contours, bands })
    }

    /// Is `p` in the filled area?
    fn fills(&self, p: Point, work: &Work) -> Result<bool, TooManyEdges> {
        let beside = self.bands.near(&self.boxes, Rect::new(self.bounds.x0, p.y, p.x.max(self.bounds.x0), p.y), work)?;
        let winding: i32 = beside.into_iter().map(|i| [PathEl::MoveTo(self.segs[i].start()), self.segs[i].as_path_el()].winding(p)).sum();
        Ok(match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        })
    }

    /// Does the filled area end at `t` of its edge `seg`? It does not at a line that a path runs along both ways,
    /// or at an edge inside the area. The two sides are looked at a small part of `widest` from the edge.
    fn bounds_fill(&self, seg: &PathSeg, t: f64, widest: f64, work: &Work) -> Result<bool, TooManyEdges> {
        let (p, along) = (seg.eval(t), bez::tangent(seg, t));
        let aside = Vec2::new(-along.y, along.x) * (widest / 64.0);
        Ok(self.fills(p + aside, work)? != self.fills(p - aside, work)?)
    }
}

/// Whether the closed contour `segs` turns by more than about six degrees at the start and at the end of each edge.
fn corners_of(segs: &[PathSeg]) -> Vec<[bool; 2]> {
    let turns = |a: &PathSeg, b: &PathSeg| bez::tangent(a, 1.0).dot(bez::tangent(b, 0.0)) < 0.995;
    let count = segs.len();
    let starts: Vec<bool> = (0..count).map(|i| turns(&segs[(i + count - 1) % count], &segs[i])).collect();
    (0..count).map(|i| [starts[i], starts[(i + 1) % count]]).collect()
}

/// The box around the control points of `seg`.
fn control_box(seg: &PathSeg) -> Rect {
    let ends = Rect::from_points(seg.start(), seg.end());
    match seg {
        PathSeg::Line(_) => ends,
        PathSeg::Quad(q) => ends.union_pt(q.p1),
        PathSeg::Cubic(c) => ends.union_pt(c.p1).union_pt(c.p2),
    }
}

/// The place on an edge that is nearest to a point.
#[derive(Clone, Copy)]
struct Foot {
    t: f64,
    at: Point,
    /// The distance to the point.
    gap: f64,
}

/// The place on `seg` nearest to `p`.
fn foot(seg: &PathSeg, p: Point) -> Foot {
    let mut t = seg.nearest(p, 1e-3).t;
    if let PathSeg::Cubic(c) = seg {
        // The search above measures quadratic curves near the cubic one. A few Newton steps make it exact.
        let (first, second) = (c.deriv(), c.deriv().deriv());
        for _ in 0..4 {
            let (away, along, turn) = (c.eval(t) - p, first.eval(t).to_vec2(), second.eval(t).to_vec2());
            let slope = along.hypot2() + away.dot(turn);
            if slope <= 0.0 {
                break;
            }
            t = (t - away.dot(along) / slope).clamp(0.0, 1.0);
        }
    }
    let at = seg.eval(t);
    Foot { t, at, gap: at.distance(p) }
}

/// An edge of the shape behind.
#[derive(Clone, Copy)]
struct Back {
    seg: PathSeg,
    corners: [bool; 2],
}

/// A part of an edge that runs beside an edge behind it.
#[derive(Clone, Copy)]
struct Stretch {
    /// The index of the edge.
    edge: usize,
    from: f64,
    to: f64,
    /// Does it leave a gap anywhere? Otherwise the edges already meet.
    gap: bool,
    along: Back,
}

/// The contours of `front` that have an edge beside an edge of one of `behind` across a gap of at most
/// `widest`, by their index in the path, with those edges put on the edges behind.
fn moved_onto<'e>(front: &Edges, behind: impl Iterator<Item = &'e Edges>, widest: f64, work: &Work) -> Result<Vec<(usize, BezPath)>, TooManyEdges> {
    let mut found: BTreeMap<usize, Vec<Stretch>> = BTreeMap::new();
    for back in behind {
        for edge in front.bands.near(&front.boxes, back.bounds.inflate(widest, widest), work)? {
            for k in back.bands.near(&back.boxes, front.boxes[edge].inflate(widest, widest), work)? {
                let pair = Pair { front, edge, back, along: Back { seg: back.segs[k], corners: back.corners[k] }, widest, work };
                let stretches = pair.stretches()?;
                if !stretches.is_empty() {
                    found.entry(edge).or_default().extend(stretches);
                }
            }
        }
    }
    let mut start = 0;
    let mut moved = vec![];
    for &(contour, end) in &front.contours {
        let edges = start..end;
        start = end;
        let mut stretches = vec![];
        for (_, all) in found.range(edges.clone()) {
            stretches.extend(without_overlaps(all, work)?);
        }
        let seams = seams(front, stretches, widest);
        if seams.iter().any(|s| s.gap) {
            let on = |edge: usize| &seams[seams.partition_point(|s| s.edge < edge)..seams.partition_point(|s| s.edge <= edge)];
            let mut all = vec![];
            for i in edges {
                all.extend(pieces(&front.segs[i], on(i), widest, work)?);
            }
            let pieces: Vec<Piece> = all;
            if pieces.iter().any(|p| p.fixed) {
                moved.extend(closed(pieces).map(|path| (contour, path)));
            }
        }
    }
    Ok(moved)
}

/// An edge of the shape in front and one of the shape behind, to measure against each other.
struct Pair<'e> {
    front: &'e Edges,
    edge: usize,
    back: &'e Edges,
    along: Back,
    widest: f64,
    work: &'e Work,
}

impl Pair<'_> {
    fn seg(&self) -> &PathSeg {
        &self.front.segs[self.edge]
    }

    /// The gap where the edge in front runs beside the other one at `t`, with nothing filled between them.
    fn gap_at(&self, t: f64) -> Result<Option<f64>, TooManyEdges> {
        let p = self.seg().eval(t);
        let f = foot(&self.along.seg, p);
        if f.gap > self.widest || passes_end(&self.along.seg, &f, p) {
            return Ok(None);
        }
        if !self.back.bounds_fill(&self.along.seg, f.t, self.widest, self.work)? || !self.front.bounds_fill(self.seg(), t, self.widest, self.work)? {
            return Ok(None);
        }
        if f.gap <= MEETS {
            return Ok(Some(f.gap));
        }
        // Beside each of the edges the point tells whether that edge faces the other one: the far side of a
        // shape thinner than the gap has the shape itself between.
        for across in [1.0 / 64.0, 0.5, 63.0 / 64.0] {
            let between = p.lerp(f.at, across);
            if self.front.fills(between, self.work)? || self.back.fills(between, self.work)? {
                return Ok(None);
            }
        }
        Ok(Some(f.gap))
    }

    /// Where the edge stops running beside the other one, between `beside`, where it does, and `not`.
    fn limit(&self, mut beside: f64, mut not: f64) -> Result<f64, TooManyEdges> {
        for _ in 0..24 {
            let middle = 0.5 * (beside + not);
            if self.gap_at(middle)?.is_some() {
                beside = middle;
            } else {
                not = middle;
            }
        }
        Ok(beside)
    }

    /// The parts of the edge in front that run beside the other one.
    fn stretches(&self) -> Result<Vec<Stretch>, TooManyEdges> {
        let (edge, along) = (self.seg(), &self.along.seg);
        match (edge, along) {
            (PathSeg::Line(a), PathSeg::Line(b)) if apart(a, b, self.widest) => return Ok(vec![]),
            (PathSeg::Line(_), PathSeg::Line(_)) => self.work.spend(LINE_STEPS)?,
            _ => self.work.spend(CURVE_STEPS)?,
        }
        let mut at: Vec<f64> = (0..=SAMPLES).map(|k| f64::from(k) / f64::from(SAMPLES)).collect();
        at.extend([foot(edge, along.start()).t, foot(edge, along.end()).t]);
        at.sort_by(f64::total_cmp);
        let gaps = at.iter().map(|&t| self.gap_at(t)).collect::<Result<Vec<_>, _>>()?;
        let mut out = vec![];
        let mut next = 0;
        for run in gaps.chunk_by(|a, b| a.is_some() == b.is_some()) {
            let (first, last) = (next, next + run.len() - 1);
            next += run.len();
            if run.iter().any(Option::is_none) {
                continue;
            }
            let from = if first == 0 { at[0] } else { self.limit(at[first], at[first - 1])? };
            let to = at.get(next).map_or(Ok(at[last]), |&not| self.limit(at[last], not))?;
            let places: Vec<f64> = [from].into_iter().chain(at[first..=last].iter().copied()).chain([to]).collect();
            if runs_along(edge, along, &places) {
                let gap = run.iter().flatten().any(|g| *g > MEETS);
                out.push(Stretch { edge: self.edge, from, to, gap, along: self.along });
            }
        }
        Ok(out)
    }
}

/// Is all of `a` farther than `widest` from the line through `b`, on one side of it?
fn apart(a: &Line, b: &Line, widest: f64) -> bool {
    let along = b.p1 - b.p0;
    let [from, to] = [along.cross(a.p0 - b.p0), along.cross(a.p1 - b.p0)];
    from.signum() == to.signum() && from.abs().min(to.abs()) > widest * along.hypot()
}

/// Is `p`, whose nearest place on `along` is `foot`, past an end of `along` and not beside it?
fn passes_end(along: &PathSeg, foot: &Foot, p: Point) -> bool {
    let at_end = foot.t <= 0.0 || foot.t >= 1.0;
    at_end && (p - foot.at).dot(bez::tangent(along, foot.t)).abs() > 0.5 * foot.gap
}

/// Does `edge` run in about the direction of `along` at `places`? The places on `along` beside an edge that
/// leaves it at an angle are closer together than those on the edge. The parts of the edge past the ends of
/// `along` do not count: they are most of what is beside an edge shorter than the gap.
fn runs_along(edge: &PathSeg, along: &PathSeg, places: &[f64]) -> bool {
    let feet: Vec<(Point, Foot)> = places.iter().map(|&t| edge.eval(t)).map(|p| (p, foot(along, p))).collect();
    let (mut length, mut covered) = (0.0, 0.0);
    for ((p, f), (q, g)) in feet.iter().zip(feet.iter().skip(1)) {
        let past_end = f.t.max(g.t) <= 0.0 || f.t.min(g.t) >= 1.0;
        if !past_end {
            length += p.distance(*q);
            covered += f.at.distance(g.at);
        }
    }
    covered > 0.0 && covered >= 0.9 * length
}

/// Keep each part of an edge once, preferring stretches that already meet, then those further back.
/// Return them in order along the edge, or stop when the work limit is reached.
fn without_overlaps(stretches: &[Stretch], work: &Work) -> Result<Vec<Stretch>, TooManyEdges> {
    let mut taken = Vec::<Stretch>::new();
    let mut merged = vec![];
    let (meeting, apart): (Vec<&Stretch>, Vec<&Stretch>) = stretches.iter().partition(|s| !s.gap);
    for stretch in meeting.into_iter().chain(apart) {
        work.spend(taken.len() + 1)?;
        let mut from = stretch.from;
        let add = |from: f64, to: f64, out: &mut Vec<Stretch>| {
            if to - from > 1e-9 {
                out.push(Stretch { from, to, ..*stretch });
            }
        };
        for t in taken.drain(..) {
            add(from, t.from.min(stretch.to), &mut merged);
            from = from.max(t.to);
            merged.push(t);
        }
        add(from, stretch.to, &mut merged);
        std::mem::swap(&mut taken, &mut merged);
    }
    Ok(taken)
}

/// The `stretches` of one contour of `front`, in order along it, that are part of a seam: a run of them, over
/// one or more edges, along which the two shapes lie beside each other ([`is_seam`]).
fn seams(front: &Edges, mut stretches: Vec<Stretch>, widest: f64) -> Vec<Stretch> {
    let count = stretches.len();
    let place = |s: &Stretch, t: f64| {
        let p = front.segs[s.edge].eval(t);
        (p, foot(&s.along.seg, p).at)
    };
    let follows = |a: &Stretch, b: &Stretch| {
        let ((p, f), (q, g)) = (place(a, a.to), place(b, b.from));
        // Compare the distances between stretches on each contour.
        p.distance(q) <= widest && f.distance(g) <= 2.0 * widest
    };
    let starts = |all: &[Stretch], i: usize| !follows(&all[(i + count - 1) % count], &all[i]);
    let Some(first) = (0..count).find(|&i| starts(&stretches, i)) else {
        // They go all the way round.
        return stretches;
    };
    stretches.rotate_left(first);
    let mut kept: Vec<Stretch> = stretches.chunk_by(|a, b| follows(a, b)).filter(|run| is_seam(front, run)).flatten().copied().collect();
    kept.sort_by(|a, b| a.edge.cmp(&b.edge).then(a.from.total_cmp(&b.from)));
    kept
}

/// Is `run`, stretches of `front` that follow each other, a seam, or do the shapes only pass near each other?
/// A seam ends at corners, or its gap stays about the same until the shapes part. Two curves that touch at a
/// point, or two edges that leave one point at an angle, part all along the way.
fn is_seam(front: &Edges, run: &[Stretch]) -> bool {
    let mut gaps: Vec<(f64, f64)> = vec![];
    for s in run {
        let at = |k: u32| front.segs[s.edge].eval(s.from + (s.to - s.from) * f64::from(k) / f64::from(2 * SAMPLES));
        gaps.extend((0..SAMPLES).map(|k| (foot(&s.along.seg, at(2 * k + 1)).gap, at(2 * k).distance(at(2 * k + 2)))));
    }
    let largest_gap = gaps.iter().map(|(gap, _)| *gap).fold(MEETS, f64::max);
    let length: f64 = gaps.iter().map(|(_, length)| length).sum();
    if length < 2.0 * largest_gap {
        return false;
    }
    let near_corner = |p: Point, seg: &PathSeg, corners: [bool; 2]| {
        let near = |corner: bool, end: Point| corner && p.distance(end) <= 4.0 * largest_gap;
        near(corners[0], seg.start()) || near(corners[1], seg.end())
    };
    let at_corner = |s: &Stretch, t: f64| {
        let p = front.segs[s.edge].eval(t);
        near_corner(p, &front.segs[s.edge], front.corners[s.edge]) || near_corner(p, &s.along.seg, s.along.corners)
    };
    // Both ends of a shorter run can be near one corner.
    let between_corners = length > 8.0 * largest_gap;
    if between_corners && run.first().is_some_and(|s| at_corner(s, s.from)) && run.last().is_some_and(|s| at_corner(s, s.to)) {
        return true;
    }
    let least = gaps.iter().map(|(gap, _)| *gap).fold(largest_gap, f64::min);
    let even: f64 = gaps.iter().filter(|(gap, _)| *gap <= least + 0.25 * (largest_gap - least)).map(|(_, length)| length).sum();
    even >= 0.75 * length
}

/// A piece of a moved contour.
struct Piece {
    seg: PathSeg,
    /// Is it a piece of the edge behind? Those keep their ends, and the pieces beside them follow.
    fixed: bool,
}

/// `edge` in pieces, with its `stretches` replaced by the pieces of the edges they run along.
fn pieces(edge: &PathSeg, stretches: &[Stretch], widest: f64, work: &Work) -> Result<Vec<Piece>, TooManyEdges> {
    let mut out = vec![];
    let mut done = 0.0;
    let free = |from: f64, to: f64, out: &mut Vec<Piece>| {
        if to > from {
            out.push(Piece { seg: edge.subsegment(from..to), fixed: false });
        }
    };
    for stretch in stretches {
        if stretch.to <= done {
            continue;
        }
        let along = &stretch.along.seg;
        let placed = |to_ends: bool| {
            // A short remainder goes with the stretch only if its end can reach the edge behind.
            let end = |extra, at| {
                let place = |t| place_beside(along, edge.eval(t), widest, to_ends).map(|u| (t, u));
                if is_short(edge, extra, at, widest)
                    && let Some(moved) = place(extra)
                {
                    Some(moved)
                } else {
                    place(at)
                }
            };
            let (Some((from, start)), Some((to, stop))) = (end(done, stretch.from.max(done)), end(1.0, stretch.to)) else { return Ok(None) };
            let Some(seg) = piece_beside(along, start, stop) else { return Ok(None) };
            Ok(stays_beside(&seg, edge, widest, work)?.then_some((from, to, seg)))
        };
        // The edge behind can fold away between its end and the stretch: the piece then starts and stops at the
        // nearest points, and the stretch stays where it is if that piece has a fold too.
        let found = match placed(true)? {
            None => placed(false)?,
            found => found,
        };
        let Some((from, to, seg)) = found else { continue };
        free(done, from, &mut out);
        out.push(Piece { seg, fixed: true });
        done = to;
    }
    free(done, 1.0, &mut out);
    Ok(out)
}

/// The handles of `seg` as a cubic curve. The curve lies in the hull of them and its ends.
fn handles(seg: PathSeg) -> [Point; 2] {
    match seg {
        PathSeg::Line(l) => [l.p0.lerp(l.p1, 1.0 / 3.0), l.p0.lerp(l.p1, 2.0 / 3.0)],
        PathSeg::Quad(q) => [q.p0.lerp(q.p1, 2.0 / 3.0), q.p2.lerp(q.p1, 2.0 / 3.0)],
        PathSeg::Cubic(c) => [c.p1, c.p2],
    }
}

/// Is all of `edge` between the parameters `a` and `b` within `widest` of one of the two points there? A curve can
/// come back to its start from far away.
fn is_short(edge: &PathSeg, a: f64, b: f64, widest: f64) -> bool {
    if a.total_cmp(&b).is_eq() {
        return true;
    }
    let part = edge.subsegment(a.min(b)..a.max(b));
    let (start, [first, second], end) = (part.start(), handles(part), part.end());
    [start, end].iter().any(|at| [start, first, second, end].iter().all(|p| p.distance(*at) <= widest))
}

/// Is `piece` within `widest` of `edge` where it is measured, and within twice that at every point?
fn stays_beside(piece: &PathSeg, edge: &PathSeg, widest: f64, work: &Work) -> Result<bool, TooManyEdges> {
    let count = 2 * SAMPLES;
    for k in 0..=count {
        work.spend(1)?;
        if foot(edge, piece.eval(f64::from(k) / f64::from(count))).gap > widest + MEETS {
            return Ok(false);
        }
    }
    all_within(piece, edge, 2.0 * widest, work)
}

/// Is every point of `piece` within `reach` of `edge`? The piece is halved until its handles show it. One that
/// needs more than [`MAX_PARTS`] parts is not.
fn all_within(piece: &PathSeg, edge: &PathSeg, reach: f64, work: &Work) -> Result<bool, TooManyEdges> {
    let mut parts = vec![(0.0, 1.0)];
    let mut measured = 0;
    while let Some((from, to)) = parts.pop() {
        measured += 1;
        // The nearest points to its ends and handles.
        work.spend(4)?;
        let part = piece.subsegment(from..to);
        let (start, end) = (foot(edge, part.start()), foot(edge, part.end()));
        if measured > MAX_PARTS || start.gap.max(end.gap) > reach {
            return Ok(false);
        }
        let own = handles(part);
        let near = if matches!(edge, PathSeg::Line(_)) {
            // A curve lies in the hull of its points, and so does its distance to a straight line.
            own.iter().all(|&p| foot(edge, p).gap <= reach)
        } else {
            // The points of two curves at the same parameter are no farther apart than their points and handles.
            let beside = if start.t <= end.t { edge.subsegment(start.t..end.t) } else { edge.subsegment(end.t..start.t).reverse() };
            own.iter().zip(handles(beside)).all(|(p, q)| p.distance(q) <= reach)
        };
        if !near {
            let middle = 0.5 * (from + to);
            parts.extend([(middle, to), (from, middle)]);
        }
    }
    Ok(true)
}

/// The parameter on `along` where `p` can move within `widest`. With `to_ends`, prefer a reachable end to the
/// nearest point on the edge.
fn place_beside(along: &PathSeg, p: Point, widest: f64, to_ends: bool) -> Option<f64> {
    let (start, end) = (p.distance(along.start()), p.distance(along.end()));
    if to_ends && start.min(end) <= widest {
        return Some(if start <= end { 0.0 } else { 1.0 });
    }
    let f = foot(along, p);
    (f.gap <= widest).then_some(f.t)
}

/// The piece of `along` between two parameters, in the direction the contour follows.
fn piece_beside(along: &PathSeg, from: f64, to: f64) -> Option<PathSeg> {
    if from < to { Some(along.subsegment(from..to)) } else { (to < from).then(|| along.subsegment(to..from).reverse()) }
}

/// `seg` between other ends, with the handles moved with them.
fn between_ends(seg: &PathSeg, start: Point, end: Point) -> PathSeg {
    let (first, last): (Vec2, Vec2) = (start - seg.start(), end - seg.end());
    match *seg {
        PathSeg::Line(_) => Line::new(start, end).into(),
        PathSeg::Quad(q) => QuadBez::new(start, q.p1 + 0.5 * (first + last), end).into(),
        PathSeg::Cubic(c) => CubicBez::new(start, c.p1 + first, c.p2 + last, end).into(),
    }
}

/// Close the contour by moving the ends of free pieces to meet adjacent fixed pieces. Join any remaining
/// breaks with lines.
fn closed(pieces: Vec<Piece>) -> Option<BezPath> {
    let count = pieces.len();
    let fixed = |i: usize| pieces.get(i % count).filter(|p| p.fixed).map(|p| p.seg);
    let segs: Vec<PathSeg> = pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            if piece.fixed {
                return piece.seg;
            }
            let start = fixed(i + count - 1).map_or(piece.seg.start(), |s| s.end());
            let end = fixed(i + 1).map_or(piece.seg.end(), |s| s.start());
            between_ends(&piece.seg, start, end)
        })
        .collect();
    let first = segs.first()?.start();
    let mut path = BezPath::new();
    path.move_to(first);
    let mut last = first;
    for seg in segs.into_iter().filter(bez::has_length) {
        if seg.start().distance(last) > MEETS {
            path.line_to(seg.start());
        }
        path.push(seg.as_path_el());
        last = seg.end();
    }
    path.close_path();
    Some(path)
}

#[cfg(test)]
mod tests;
