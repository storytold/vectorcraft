//! A box round everything an envelope's surface reaches over a rectangle of its (u, v) plane.
//!
//! The surface is cut into pieces that each have a box known to hold them. The pieces whose boxes
//! stick out of the points found on the surface so far are split until none sticks out by more
//! than [`TOLERANCE`]. A surface that would take more work than [`MOST_POINTS`] keeps the boxes of
//! the pieces as they are by then, so the result holds the surface either way.

use super::{Coons, CornerAxes, EnvelopeKind, GradientMesh, envelope_grid, grid_len, grid_neighbors, warp_net};
use craft_geom::{Affine, Point, Rect, Vec2};
use std::cell::RefCell;
use std::collections::HashMap;

/// How far past the surface its box may reach, as a share of the box's longer side.
const TOLERANCE: f64 = 1e-5;

/// About how many points of a surface are read to split its pieces.
const MOST_POINTS: usize = 1 << 21;

/// The control points of a bicubic Bézier patch, row by row (rows along v).
type Net = [[Point; 4]; 4];

/// A box no finite box holds.
const UNBOUNDED: Rect = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);

/// The box round `points`; [`UNBOUNDED`] when one of them is not finite.
fn box_of(points: impl IntoIterator<Item = Point>) -> Rect {
    let mut points = points.into_iter();
    let Some(first) = points.next() else { return UNBOUNDED };
    let start = if first.is_finite() { Rect::from_points(first, first) } else { UNBOUNDED };
    points.fold(start, |r, p| if p.is_finite() { r.union_pt(p) } else { UNBOUNDED })
}

/// A piece of a surface.
trait Piece: Sized {
    /// A box that holds the piece.
    fn hull(&self) -> Rect;
    /// The box round the points of the piece at its corners.
    fn corners(&self) -> Rect;
    /// Smaller pieces that make up this one: none when [`Self::corners`] holds the piece.
    fn split(&self) -> Vec<Self>;
    /// About how many points [`Self::split`] and the boxes of its pieces read.
    fn work(&self) -> usize;
}

/// The box round the surface that `pieces` make up, which are made twice. `None` without pieces or
/// for a surface that is not finite.
fn extent<P: Piece, I: Iterator<Item = P>>(pieces: impl Fn() -> I) -> Option<Rect> {
    let mut reached = pieces().map(|p| p.corners()).reduce(|a, b| a.union(b)).filter(Rect::is_finite)?;
    let mut held = reached;
    // Whether `p` is left to split: `held` takes in the box of one that reaches no farther than allowed.
    let sticks_out = |p: &P, reached: Rect, held: &mut Rect| {
        let hull = p.hull();
        let far = [reached.x0, reached.y0, reached.x1, reached.y1].into_iter().fold(0.0, |far: f64, x| far.max(x.abs()));
        let slack = TOLERANCE * reached.width().max(reached.height()) + 1e-12 * far;
        let inside = reached.inflate(slack, slack).contains_rect(hull);
        if inside {
            *held = held.union(hull);
        }
        !inside
    };
    let mut room = MOST_POINTS;
    // The pieces past those there is room to split are not kept.
    let (mut level, mut kept) = (vec![], 0);
    for p in pieces() {
        if sticks_out(&p, reached, &mut held) {
            if kept + p.work() > room {
                held = held.union(p.hull());
            } else {
                kept += p.work();
                level.push(p);
            }
        }
    }
    while !level.is_empty() {
        let work = level.iter().map(P::work).fold(0, usize::saturating_add);
        if work > room {
            held = level.iter().fold(held, |r, p| r.union(p.hull()));
            break;
        }
        room -= work;
        let parts: Vec<P> = level.iter().flat_map(P::split).collect();
        reached = parts.iter().fold(reached, |r, p| r.union(p.corners()));
        level = parts.into_iter().filter(|p| sticks_out(p, reached, &mut held)).collect();
    }
    Some(held.union(reached)).filter(Rect::is_finite)
}

/// The control points of the piece from `a` to `b` of the cubic Bézier curve with control points `p`.
fn curve_piece(p: [Point; 4], [a, b]: [f64; 2]) -> [Point; 4] {
    if [a, b] == [0.0, 1.0] {
        return p;
    }
    let at = |[r, s, t]: [f64; 3]| {
        let [p0, p1, p2, p3] = p;
        let (q0, q1, q2) = (p0.lerp(p1, r), p1.lerp(p2, r), p2.lerp(p3, r));
        q0.lerp(q1, s).lerp(q1.lerp(q2, s), t)
    };
    [[a, a, a], [a, a, b], [a, b, b], [b, b, b]].map(at)
}

fn transposed(net: &Net) -> Net {
    std::array::from_fn(|r| std::array::from_fn(|c| net[c][r]))
}

/// The piece of `net` over `us` across and `vs` down.
fn net_piece(net: &Net, us: [f64; 2], vs: [f64; 2]) -> Net {
    let across = net.map(|row| curve_piece(row, us));
    transposed(&transposed(&across).map(|col| curve_piece(col, vs)))
}

impl Piece for Net {
    /// A Bézier patch lies in the box round its control points.
    fn hull(&self) -> Rect {
        box_of(self.iter().flatten().copied())
    }
    fn corners(&self) -> Rect {
        box_of([self[0][0], self[0][3], self[3][0], self[3][3]])
    }
    fn split(&self) -> Vec<Self> {
        const HALVES: [[f64; 2]; 2] = [[0.0, 0.5], [0.5, 1.0]];
        HALVES.into_iter().flat_map(|vs| HALVES.map(|us| net_piece(self, us, vs))).collect()
    }
    fn work(&self) -> usize {
        64
    }
}

/// The patches of `count` that `range` of the whole side crosses, each with the range of its own it
/// takes; the first and last patches go on past the ends of the side.
fn patches(count: usize, range: [f64; 2]) -> impl Iterator<Item = (usize, [f64; 2])> {
    let last = count.saturating_sub(1);
    let [from, to] = range.map(|x| x * count as f64);
    // A negative number is 0 as a `usize`, and one past the largest is the largest.
    let [first, end] = [from, to].map(|x| (x.floor() as usize).min(last));
    (first..=end).map(move |i| {
        let own = |x: f64| x - i as f64;
        (i, [if i == first { own(from) } else { 0.0 }, if i == end { own(to) } else { 1.0 }])
    })
}

/// The box round the surface over `us` across and `vs` down, of `rows` by `cols` patches with the
/// control points `net` gives by row and column.
fn patches_extent(rows: usize, cols: usize, us: [f64; 2], vs: [f64; 2], net: impl Fn(usize, usize) -> Net) -> Option<Rect> {
    let net = &net;
    extent(|| patches(rows, vs).flat_map(move |(r, vs)| patches(cols, us).map(move |(c, us)| net_piece(&net(r, c), us, vs))))
}

/// The control points of patch (`r`, `c`) of `m`, whose four sides are its cubic edges.
fn coons_net(m: &GradientMesh, r: usize, c: usize) -> Net {
    let points = |c: craft_geom::CubicBez| [c.p0, c.p1, c.p2, c.p3].map(Point::to_vec2);
    let (top, bottom) = (points(m.edge_u(r, c)), points(m.edge_u(r + 1, c)));
    let (left, right) = (points(m.edge_v(r, c)), points(m.edge_v(r, c + 1)));
    std::array::from_fn(|j| {
        std::array::from_fn(|i| {
            let (u, v) = (i as f64 / 3.0, j as f64 / 3.0);
            let sides = (1.0 - v) * top[i] + v * bottom[i] + (1.0 - u) * left[j] + u * right[j];
            let corners = (1.0 - v) * ((1.0 - u) * top[0] + u * top[3]) + v * ((1.0 - u) * bottom[0] + u * bottom[3]);
            (sides - corners).to_point()
        })
    })
}

/// The Bézier control points of the Catmull-Rom curve from `p1` to `p2`.
fn catmull_net([p0, p1, p2, p3]: [Vec2; 4]) -> [Vec2; 4] {
    [p1, p1 + (p2 - p0) / 6.0, p2 - (p3 - p1) / 6.0, p2]
}

/// The control points of patch (`r`, `c`) of the smooth surface through the `rows` by `cols` grid
/// `points` ([`super::grid_eval`]).
fn smooth_net(rows: usize, cols: usize, points: &[Point], r: usize, c: usize) -> Net {
    let across = grid_neighbors(rows, cols, points, r as i64, c as i64).map(catmull_net);
    let down: [[Vec2; 4]; 4] = std::array::from_fn(|i| catmull_net(across.map(|row| row[i])));
    transposed(&down.map(|col| col.map(Vec2::to_point)))
}

/// The grid `points` of `rows` by `cols` patches, and the ranges `us` and `vs` of it to measure. One patch
/// between two sides runs straight, so the grid is cut to the range there, which is then all of it. Cut
/// as a cubic curve ([`curve_piece`]), a straight line loses digits far past its ends.
fn cut_straight(rows: usize, cols: usize, points: &[Point], mut us: [f64; 2], mut vs: [f64; 2]) -> (Vec<Point>, [f64; 2], [f64; 2]) {
    const WHOLE: [f64; 2] = [0.0, 1.0];
    let mut points = points.to_vec();
    if cols == 1 && us != WHOLE {
        points = points.as_chunks().0.iter().flat_map(|[a, b]: &[Point; 2]| us.map(|u| a.lerp(*b, u))).collect();
        us = WHOLE;
    }
    if rows == 1 && vs != WHOLE {
        let (top, bottom) = points.split_at(cols + 1);
        points = vs.into_iter().flat_map(|v| top.iter().zip(bottom).map(move |(a, b)| a.lerp(*b, v))).collect();
        vs = WHOLE;
    }
    (points, us, vs)
}

/// A top object's patch over a rectangle of the (u, v) plane, by the points of its sides at every
/// place across (`us`) and down (`vs`) where one of them has a point. The sides run straight
/// between those places.
struct Sides {
    us: Vec<f64>,
    vs: Vec<f64>,
    top: Vec<Point>,
    bottom: Vec<Point>,
    left: Vec<Point>,
    right: Vec<Point>,
    /// The surface point at the ends of the sides: top left, top right, bottom right, bottom left.
    ends: [Point; 4],
    /// What [`Self::off_the_line`] has measured, by side and places. The cells of one row or column
    /// share theirs, so the sides are read about once for each time the cells are split.
    measured: RefCell<HashMap<(usize, [usize; 2]), Rect>>,
}

impl Sides {
    fn new(patch: &Coons, across: [f64; 2], down: [f64; 2]) -> Self {
        let places = |[from, to]: [f64; 2], own: Vec<f64>| -> Vec<f64> {
            std::iter::once(from).chain(own.into_iter().filter(|x| from < *x && *x < to)).chain([to]).collect()
        };
        let [us, vs] = patch.places();
        let (us, vs) = (places(across, us), places(down, vs));
        let side = |which: usize, at: &[f64]| at.iter().map(|x| patch.side_at(which, *x)).collect();
        Self {
            top: side(0, &us),
            right: side(1, &vs),
            bottom: side(2, &us),
            left: side(3, &vs),
            ends: patch.corners(),
            measured: RefCell::default(),
            us,
            vs,
        }
    }

    /// The box round how far side `which` (0 the top, then clockwise) lies from the straight line
    /// between its points at places `from` and `to`.
    fn off_the_line(&self, which: usize, [from, to]: [usize; 2]) -> Rect {
        let (side, at) = match which {
            0 => (&self.top, &self.us),
            1 => (&self.right, &self.vs),
            2 => (&self.bottom, &self.us),
            _ => (&self.left, &self.vs),
        };
        *self.measured.borrow_mut().entry((which, [from, to])).or_insert_with(|| {
            let (a, b, start, length) = (side[from], side[to], at[from], at[to] - at[from]);
            let off = |i: usize| (side[i] - a.lerp(b, (at[i] - start) / length)).to_point();
            box_of(std::iter::once(Point::ZERO).chain((from + 1..to).map(off)))
        })
    }

    /// The surface point at place `i` across and `j` down.
    fn at(&self, i: usize, j: usize) -> Point {
        let (u, v) = (self.us[i], self.vs[j]);
        let [p00, p10, p11, p01] = self.ends.map(Point::to_vec2);
        let sides =
            (1.0 - v) * self.top[i].to_vec2() + v * self.bottom[i].to_vec2() + (1.0 - u) * self.left[j].to_vec2() + u * self.right[j].to_vec2();
        let corners = (1.0 - u) * (1.0 - v) * p00 + u * (1.0 - v) * p10 + (1.0 - u) * v * p01 + u * v * p11;
        (sides - corners).to_point()
    }
}

/// The part of [`Sides`] between two places across and two down.
struct Cell<'a> {
    sides: &'a Sides,
    across: [usize; 2],
    down: [usize; 2],
}

/// The box round `(1 - t) p + t q` for every `p` in `a`, every `q` in `b` and every `t` in `range`.
fn mixed(a: Rect, b: Rect, range: [f64; 2]) -> Rect {
    let times = |r: Rect, k: f64| Rect::from_points(Point::new(r.x0 * k, r.y0 * k), Point::new(r.x1 * k, r.y1 * k));
    let [from, to] = range.map(|t| sum(times(a, 1.0 - t), times(b, t)));
    from.union(to)
}

/// The box round every sum of a point in `a` and one in `b`.
fn sum(a: Rect, b: Rect) -> Rect {
    Rect::new(a.x0 + b.x0, a.y0 + b.y0, a.x1 + b.x1, a.y1 + b.y1)
}

impl Piece for Cell<'_> {
    /// With straight sides the cell would lie in the box round its corners. The surface moves with
    /// each side by the share of it the place takes.
    fn hull(&self) -> Rect {
        let s = self.sides;
        let ends = |at: &[f64], [from, to]: [usize; 2]| [at[from], at[to]];
        let [top, bottom] = [0, 2].map(|side| s.off_the_line(side, self.across));
        let [left, right] = [3, 1].map(|side| s.off_the_line(side, self.down));
        let hull = sum(self.corners(), sum(mixed(top, bottom, ends(&s.vs, self.down)), mixed(left, right, ends(&s.us, self.across))));
        if hull.is_finite() { hull } else { UNBOUNDED }
    }
    fn corners(&self) -> Rect {
        box_of(self.across.into_iter().flat_map(|i| self.down.map(|j| self.sides.at(i, j))))
    }
    fn split(&self) -> Vec<Self> {
        let halves = |[from, to]: [usize; 2]| {
            let middle = from + (to - from) / 2;
            if middle == from { vec![[from, to]] } else { vec![[from, middle], [middle, to]] }
        };
        let (across, down) = (halves(self.across), halves(self.down));
        if across.len() == 1 && down.len() == 1 {
            return vec![];
        }
        down.iter().flat_map(|down| across.iter().map(|across| Cell { sides: self.sides, across: *across, down: *down })).collect()
    }
    fn work(&self) -> usize {
        // The points of the four parts at their corners. The sides are read as often for one cell
        // as for a whole row or column of them ([`Sides::off_the_line`]).
        16
    }
}

/// The box round the surface of an envelope of `kind` ([`super::surface_of`]) over `us` across and
/// `vs` down, which can reach past 0 to 1. It holds the surface, and reaches past it by at most
/// [`TOLERANCE`] unless the surface takes too much work to measure that closely. `None` for a
/// surface not made of patches (a warp from before [`super::super::WARP_NET`], and a malformed mesh or
/// top object) and for one that is not finite.
pub(in crate::live) fn surface_extent(kind: &EnvelopeKind, src: Rect, frame: Affine, us: [f64; 2], vs: [f64; 2]) -> Option<Rect> {
    if !us.iter().chain(&vs).all(|x| x.is_finite()) {
        return None;
    }
    match kind {
        EnvelopeKind::Warp { .. } => {
            let net = warp_net(kind, src)?.control_points().map(|row| row.map(|p| frame * (src.origin() + p.to_vec2())));
            // Content with no width or no height takes the middle of the patch along that side.
            let range = |side: f64, range: [f64; 2]| if side <= 0.0 { [0.5; 2] } else { range };
            patches_extent(1, 1, range(src.width(), us), range(src.height(), vs), |_, _| net)
        }
        EnvelopeKind::Mesh { rows, cols, points, handles } => {
            let (across, down) = (*cols as usize, *rows as usize);
            if !handles.is_empty()
                && let Some(m) = envelope_grid(*rows, *cols, points, handles)
            {
                return patches_extent(down, across, us, vs, |r, c| coons_net(&m, r, c));
            }
            if across == 0 || down == 0 || grid_len(*rows, *cols) != Some(points.len()) {
                return None;
            }
            let (points, us, vs) = cut_straight(down, across, points, us, vs);
            patches_extent(down, across, us, vs, |r, c| smooth_net(down, across, &points, r, c))
        }
        EnvelopeKind::TopObject { path, corners, axes } => {
            let sides = Sides::new(&Coons::from_top_object_in(path, *corners, axes.and_then(CornerAxes::frame))?, us, vs);
            let whole = || std::iter::once(Cell { sides: &sides, across: [0, sides.us.len() - 1], down: [0, sides.vs.len() - 1] });
            extent(whole)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::surface_of;
    use super::*;
    use craft_geom::{PathData, SubPath};

    /// The box round the surface at `n` + 1 even places each way over `us` and `vs`, and at the sixths of
    /// the whole side among them. The lines between the patches of a mesh of 2 by 3 are at sixths, and
    /// handles can give the surface a peak with a corner there, which even places miss.
    fn sampled(kind: &EnvelopeKind, src: Rect, us: [f64; 2], vs: [f64; 2], n: usize) -> Rect {
        let surface = surface_of(kind, src, Affine::IDENTITY);
        let places = |[from, to]: [f64; 2]| -> Vec<f64> {
            let sixths = (0..=6).map(|k| f64::from(k) / 6.0).filter(|x| (from..=to).contains(x));
            (0..=n).map(|i| from + (to - from) * (i as f64 / n as f64)).chain(sixths).collect()
        };
        let (across, down) = (places(us), places(vs));
        box_of(down.iter().flat_map(|v| across.iter().map(|u| surface(*u, *v))))
    }

    /// The extent of `kind` over `us` and `vs` holds a fine sampling of its surface, and reaches at
    /// most `past` farther.
    fn assert_close(what: &str, kind: &EnvelopeKind, us: [f64; 2], vs: [f64; 2], past: f64) {
        let src = Rect::new(0.0, 0.0, 100.0, 60.0);
        let got = surface_extent(kind, src, Affine::IDENTITY, us, vs).unwrap();
        let want = sampled(kind, src, us, vs, 400);
        assert!(got.inflate(1e-9, 1e-9).contains_rect(want), "{what}: {got:?} does not hold {want:?}");
        assert!(want.inflate(past, past).contains_rect(got), "{what}: {got:?} is far past {want:?}");
    }

    fn uneven_grid() -> Vec<Point> {
        let lift = [0.0, 31.0, -12.0, 7.0, 0.0, -25.0, 14.0, 3.0, 9.0, 40.0, -8.0, 0.0];
        (0..12).map(|i| Point::new(f64::from(i % 4) * 30.0 + lift[11 - i as usize] / 3.0, f64::from(i / 4) * 30.0 + lift[i as usize])).collect()
    }

    /// A curved mesh, with and without handles of its own, and a warp are held on the surface and
    /// past it, where the surface peaks between the places an even sampling reads.
    #[test]
    fn curved_surfaces_are_held() {
        let points = uneven_grid();
        let handles = points.iter().enumerate().map(|(i, _)| {
            let bend = if i % 2 == 0 { 17.0 } else { -23.0 };
            [Vec2::new(9.0, bend), Vec2::new(-11.0, bend / 2.0), Vec2::new(bend, 8.0), Vec2::new(-bend, -10.0)]
        });
        let smooth = EnvelopeKind::Mesh { rows: 2, cols: 3, points: points.clone(), handles: vec![] };
        let bent = EnvelopeKind::Mesh { rows: 2, cols: 3, points: points.clone(), handles: handles.collect() };
        let warp = EnvelopeKind::Warp { style: "flag".into(), bend: 60.0, h: 20.0, v: -35.0, horizontal: true, version: crate::live::WARP_NET };
        for (what, kind) in [("smooth mesh", smooth), ("mesh with handles", bent), ("warp", warp)] {
            assert_close(what, &kind, [0.0, 1.0], [0.0, 1.0], 0.02);
            assert_close(what, &kind, [-0.3, 0.45], [0.7, 1.4], 0.05);
        }
    }

    /// A mesh of one patch has straight sides, so far past them its surface and the box round it are as
    /// exact as the corners. The patch leans and narrows. A mesh with one patch one way and more the
    /// other way is held as closely as its curved side allows.
    #[test]
    fn a_straight_patch_is_measured_exactly_far_past_its_sides() {
        let corners = [Point::new(-65.3, -231.7), Point::new(-45.1, -229.9), Point::new(-64.2, -211.3), Point::new(-46.7, -212.1)];
        let (us, vs) = ([10.5, 15.5], [15.5, 17.5]);
        let kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points: corners.to_vec(), handles: vec![] };
        let on_lines = |u: f64, v: f64| corners[0].lerp(corners[1], u).lerp(corners[2].lerp(corners[3], u), v);
        let surface = surface_of(&kind, Rect::ZERO, Affine::IDENTITY);
        let far = us.map(|u| vs.map(|v| (surface(u, v), on_lines(u, v))));
        for (got, want) in far.into_iter().flatten() {
            assert!(got.distance(want) < 1e-9, "{got:?}, not {want:?}");
        }
        let want = box_of(us.into_iter().flat_map(|u| vs.map(|v| on_lines(u, v))));
        let got = surface_extent(&kind, Rect::ZERO, Affine::IDENTITY, us, vs).unwrap();
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-9), "{got:?}, not {want:?}");

        let points = uneven_grid();
        let column = EnvelopeKind::Mesh { rows: 5, cols: 1, points: points.clone(), handles: vec![] };
        let row = EnvelopeKind::Mesh { rows: 1, cols: 5, points, handles: vec![] };
        assert_close("a column", &column, [1.5, 3.0], [0.2, 1.1], 0.05);
        assert_close("a row", &row, [0.2, 1.1], [-2.0, -0.5], 0.05);
    }

    /// A top object with curved and jagged sides is held on its patch and past it.
    #[test]
    fn a_top_object_is_held() {
        let mut outline =
            vec![Point::new(0.0, 0.0), Point::new(50.0, -20.0), Point::new(100.0, 0.0), Point::new(130.0, 30.0), Point::new(100.0, 60.0)];
        outline.extend((1..20).map(|i| Point::new(100.0 - 5.0 * f64::from(i), if i % 2 == 0 { 60.0 } else { 60.0 + f64::from(i) })));
        outline.push(Point::new(0.0, 60.0));
        let last = outline.len() as u32 - 1;
        let path = PathData { subpaths: vec![SubPath::polyline(&outline, true)] };
        let kind = EnvelopeKind::TopObject { path, corners: Some([0, 2, 4, last]), axes: None };
        // The tips lie between the places sampled here, so the surface is a little larger.
        assert_close("top object", &kind, [0.0, 1.0], [0.0, 1.0], 0.5);
        assert_close("top object", &kind, [0.2, 1.3], [-0.5, 0.8], 0.5);
    }

    /// A top object with thousands of tips a side is still measured closely.
    #[test]
    fn a_top_object_with_many_points_is_measured_closely() {
        let n = 1999;
        let wave = |i: i32| if i % 2 == 0 { 0.0 } else { 0.3 };
        let along = |i: i32| 100.0 * f64::from(i) / f64::from(n);
        let mut outline: Vec<Point> = (0..=n).map(|i| Point::new(along(i), -wave(i))).collect();
        outline.extend((0..=n).map(|i| Point::new(100.0 - along(i), 60.0 + wave(i))));
        let corners = [0, n as u32, n as u32 + 1, 2 * n as u32 + 1];
        let path = PathData { subpaths: vec![SubPath::polyline(&outline, true)] };
        let kind = EnvelopeKind::TopObject { path, corners: Some(corners), axes: None };
        let got = surface_extent(&kind, Rect::new(0.0, 0.0, 100.0, 60.0), Affine::IDENTITY, [0.0, 1.0], [0.0, 1.0]).unwrap();
        let want = Rect::new(0.0, -0.3, 100.0, 60.3);
        assert!(got.inflate(1e-6, 1e-6).contains_rect(want) && want.inflate(0.01, 0.01).contains_rect(got), "{got:?}, not {want:?}");
    }

    /// A surface with more pieces than there is room to split keeps a box that holds it.
    #[test]
    fn a_surface_past_the_work_limit_is_held() {
        // Each piece's box reaches 1 pt past it, however often the piece is split.
        struct Loose(f64, f64);
        impl Piece for Loose {
            fn hull(&self) -> Rect {
                Rect::new(self.0, -1.0, self.1, 1.0)
            }
            fn corners(&self) -> Rect {
                Rect::new(self.0, 0.0, self.1, 0.0)
            }
            fn split(&self) -> Vec<Self> {
                let middle = (self.0 + self.1) / 2.0;
                vec![Loose(self.0, middle), Loose(middle, self.1)]
            }
            fn work(&self) -> usize {
                MOST_POINTS / 100
            }
        }
        assert_eq!(extent(|| std::iter::once(Loose(0.0, 8.0))), Some(Rect::new(0.0, -1.0, 8.0, 1.0)));
    }

    /// A surface that is not finite has no box.
    #[test]
    fn a_surface_that_is_not_finite_has_no_box() {
        let mut points = uneven_grid();
        let kind = |points: &[Point]| EnvelopeKind::Mesh { rows: 2, cols: 3, points: points.to_vec(), handles: vec![] };
        let measure = |points: &[Point], us| surface_extent(&kind(points), Rect::new(0.0, 0.0, 1.0, 1.0), Affine::IDENTITY, us, [0.0, 1.0]);
        assert!(measure(&points, [0.0, 1.0]).is_some());
        assert_eq!(measure(&points, [0.0, f64::INFINITY]), None);
        points[5].y = f64::NAN;
        assert_eq!(measure(&points, [0.0, 1.0]), None);
    }
}
