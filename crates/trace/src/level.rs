//! Outlines of the region where a smooth field on a grid is positive, as fitted curves.
//!
//! The field's zero crossings are placed between samples by cubic interpolation and the outline's
//! directions are read from the field's gradient, so a shape a few samples across keeps its size
//! and gets few anchors. A second field can cut the region with straight sides (a Voronoi cell, for
//! one); the outline then has corners where the two meet.

use craft_geom::{BezPath, Point};
use kurbo::{CubicBez, ParamCurveNearest, Vec2};

use crate::logo::{fit_cubics, loop_area2, loop_edges};
use crate::parallel_map;

/// One closed outline, in samples (sample `(x, y)` is at `(x, y)`).
#[derive(Clone, Debug, PartialEq)]
pub struct LevelOutline {
    /// The outline, one closed subpath of curves and, along a [`Cut`] or at zero tolerance, lines.
    pub path: BezPath,
    /// The outline goes around a hole of the region, and winds the other way than the region's
    /// outer outlines.
    pub hole: bool,
    /// A grid sample in the region next to the outline, positive in the cut too when present.
    pub sample: (usize, usize),
}

/// A field of `w` × `h` samples, row by row.
#[derive(Clone, Copy)]
pub struct Level<'a> {
    f: &'a [f32],
    w: usize,
    h: usize,
}

/// The field that cuts the region, by sample: the region is where it is positive too.
pub type Cut<'a> = &'a (dyn Fn(usize, usize) -> f32 + Sync);

/// A point of an outline, and whether it lies on the cut's side of the region.
#[derive(Clone, Copy)]
struct Vertex {
    p: Point,
    cut: bool,
}

/// How far an outline turns between two anchors, at most about (radians).
const TURN: f64 = std::f64::consts::FRAC_PI_2;

impl<'a> Level<'a> {
    /// The field `f`; `None` when it has fewer than `w` × `h` samples.
    pub fn new(f: &'a [f32], w: usize, h: usize) -> Option<Self> {
        (f.len() >= w.checked_mul(h)?).then_some(Self { f, w, h })
    }

    fn at(&self, x: usize, y: usize) -> f64 {
        f64::from(self.f.get(y.min(self.h.saturating_sub(1)) * self.w + x.min(self.w.saturating_sub(1))).copied().unwrap_or(-1.0))
    }

    /// The outlines of the region where the field is positive, each within about `tol` samples of
    /// it. The region's outlines close inside the grid only, so the field must not be positive on
    /// the grid's border. At zero tolerance, the sampled crossings are emitted as lines.
    pub fn outlines(&self, tol: f64) -> Vec<LevelOutline> {
        let (w, h) = (self.w.saturating_sub(1), self.h.saturating_sub(1));
        self.fitted((0..h).flat_map(|y| (0..w).map(move |x| (x, y))), None, tol)
    }

    /// The outlines of the region where the field and `cut` are positive, looked for in `squares`
    /// only (each by its top left sample), which must hold every square the outlines cross.
    /// Each retained component must contain a grid sample positive in both fields. A cap between
    /// separate field and cut crossings with no such sample is omitted; use a finer grid to
    /// retain it. The retained region must close inside the grid. An everywhere-positive cut
    /// preserves the uncut topology.
    /// Zero tolerance keeps the smooth sides as sampled lines.
    pub fn outlines_cut(&self, squares: &[(usize, usize)], cut: Cut, tol: f64) -> Vec<LevelOutline> {
        let (w, h) = (self.w.saturating_sub(1), self.h.saturating_sub(1));
        self.fitted(squares.iter().copied().filter(|&(x, y)| x < w && y < h), Some(cut), tol)
    }

    fn fitted(&self, squares: impl Iterator<Item = (usize, usize)>, cut: Option<Cut>, tol: f64) -> Vec<LevelOutline> {
        if self.w < 2 || self.h < 2 {
            return Vec::new();
        }
        let value = |x: usize, y: usize| {
            let f = self.at(x, y) as f32;
            // (The cut is read only where it can matter.)
            cut.filter(|_| f > 0.0).map_or(f, |cut| f.min(cut(x, y)))
        };
        // The middle of a square is in the region when the field and the cut both are, each the
        // mean of its corners: a cut positive all over leaves the field's own decision.
        let mean = |v: &dyn Fn(usize, usize) -> f64, x: usize, y: usize| (v(x, y) + v(x + 1, y) + v(x + 1, y + 1) + v(x, y + 1)) / 4.0;
        let centre =
            |x: usize, y: usize| mean(&|x, y| self.at(x, y), x, y) > 0.0 && cut.is_none_or(|cut| mean(&|x, y| f64::from(cut(x, y)), x, y) > 0.0);
        let loops = loop_edges(self.w, squares, value, centre);
        let fit = |edges: &Vec<usize>| self.outline(edges, cut, tol);
        // (A few outlines are not worth starting threads for.)
        let fitted = if loops.len() < 64 { loops.iter().map(fit).collect() } else { parallel_map(&loops, fit) };
        fitted.into_iter().flatten().collect()
    }

    /// The outline through the grid edges `edges`.
    fn outline(&self, edges: &[usize], cut: Option<Cut>, tol: f64) -> Option<LevelOutline> {
        let (mut vertices, mut sample) = (Vec::with_capacity(edges.len()), None);
        for &e in edges {
            let (v, inside) = self.vertex(e, cut);
            sample.get_or_insert(inside);
            vertices.push(v);
        }
        let points: Vec<Point> = vertices.iter().map(|v| v.p).collect();
        let hole = loop_area2(&points) > 0.0;
        let mut path = BezPath::new();
        match vertices.iter().position(|v| v.cut) {
            None => self.smooth_closed(&points, tol, &mut path),
            Some(_) => self.cornered(&vertices, cut?, tol, &mut path),
        }
        path.close_path();
        Some(LevelOutline { path, hole, sample: sample? })
    }

    /// Where the region's side crosses grid edge `edge` ([`loop_edges`]), and the edge's end inside
    /// the region.
    fn vertex(&self, edge: usize, cut: Option<Cut>) -> (Vertex, (usize, usize)) {
        let (a, down) = ((edge / 2 % self.w, edge / 2 / self.w), edge % 2);
        let b = if down == 1 { (a.0, a.1 + 1) } else { (a.0 + 1, a.1) };
        let g = |q: (usize, usize)| self.at(q.0, q.1);
        let c = |q: (usize, usize)| cut.map_or(1.0, |cut| f64::from(cut(q.0, q.1)));
        let a_inside = g(a) > 0.0 && c(a) > 0.0;
        let (inner, outer) = if a_inside { (a, b) } else { (b, a) };
        // From the inner end, the first of the two fields to reach zero.
        let field = if g(outer) <= 0.0 { self.crossing(inner, outer) } else { 1.0 };
        let (c0, c1) = (c(inner), c(outer));
        let side = if c1 <= 0.0 && c0 > c1 { (c0 / (c0 - c1)).clamp(0.0, 1.0) } else { 2.0 };
        let t = field.min(side);
        let at = |q: (usize, usize)| Point::new(q.0 as f64, q.1 as f64);
        (Vertex { p: at(inner).lerp(at(outer), t), cut: side < field || g(outer) > 0.0 }, inner)
    }

    /// The share of the way from sample `p` (positive) to its neighbor `q` (not positive) where the
    /// field is zero, on the cubic through the two and the samples on either side of them.
    fn crossing(&self, p: (usize, usize), q: (usize, usize)) -> f64 {
        let (f0, f1) = (self.at(p.0, p.1), self.at(q.0, q.1));
        let line = if f0 > f1 { (f0 / (f0 - f1)).clamp(0.0, 1.0) } else { 0.5 };
        // The samples one step before `p` and one after `q`.
        let beyond = |near: usize, far: usize| (2 * far).checked_sub(near);
        let before = beyond(q.0, p.0).zip(beyond(q.1, p.1)).filter(|s| s.0 < self.w && s.1 < self.h);
        let after = beyond(p.0, q.0).zip(beyond(p.1, q.1)).filter(|s| s.0 < self.w && s.1 < self.h);
        let (Some(before), Some(after)) = (before, after) else { return line };
        let (fa, fb) = (self.at(before.0, before.1), self.at(after.0, after.1));
        let value = |t: f64| {
            let (m, n, o) = (t + 1.0, t - 1.0, t - 2.0);
            -fa * t * n * o / 6.0 + f0 * m * n * o / 2.0 - f1 * m * t * o / 2.0 + fb * m * t * n / 6.0
        };
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if value(mid) > 0.0 { lo = mid } else { hi = mid }
        }
        (lo + hi) / 2.0
    }

    /// The field's value and gradient at `p`, between the samples around it.
    fn value_and_gradient(&self, p: Point) -> (f64, Vec2) {
        let (x, y) = (p.x.max(0.0).floor(), p.y.max(0.0).floor());
        let (u, v) = (p.x - x, p.y - y);
        let (x, y) = (x as usize, y as usize);
        let slope = |x: usize, y: usize| {
            let dx = self.at(x + 1, y) - self.at(x.saturating_sub(1), y);
            let dy = self.at(x, y + 1) - self.at(x, y.saturating_sub(1));
            Vec2::new(dx / 2.0, dy / 2.0)
        };
        let weights = [(x, y, (1.0 - u) * (1.0 - v)), (x + 1, y, u * (1.0 - v)), (x, y + 1, (1.0 - u) * v), (x + 1, y + 1, u * v)];
        weights.iter().fold((0.0, Vec2::ZERO), |(value, slopes), &(x, y, k)| (value + self.at(x, y) * k, slopes + slope(x, y) * k))
    }

    /// The outline's direction at `p`, the region on its left (x right, y down); `chord`'s when the
    /// field is flat there.
    fn direction(&self, p: Point, chord: Vec2) -> Vec2 {
        let g = self.value_and_gradient(p).1;
        let d = Vec2::new(-g.y, g.x);
        let d = if d.hypot() > 1e-9 { d } else { chord };
        if d.hypot() > 1e-12 { d.normalize() } else { Vec2::new(1.0, 0.0) }
    }

    fn directions(&self, p: &[Point], closed: bool) -> Vec<Vec2> {
        let n = p.len();
        let at = |i: usize| p.get(i % n.max(1)).copied().unwrap_or_default();
        (0..n)
            .map(|i| {
                let (a, b) = if closed { (at(i + n - 1), at(i + 1)) } else { (at(i.saturating_sub(1)), at((i + 1).min(n - 1))) };
                self.direction(at(i), b - a)
            })
            .collect()
    }

    /// `p` closed, without corners.
    fn smooth_closed(&self, p: &[Point], tol: f64, path: &mut BezPath) {
        let (Some(&first), n) = (p.first(), p.len()) else { return };
        let mut ring = p.to_vec();
        ring.push(first);
        let mut dirs = self.directions(p, true);
        dirs.extend(dirs.first().copied());
        path.move_to(first);
        smooth(&ring, &dirs, 4.min(n), tol, path);
    }

    /// An outline with sides on `cut`: each run of vertices on the field's side is smooth, each on
    /// the cut's is straight, and they meet in corners.
    fn cornered(&self, v: &[Vertex], cut: Cut, tol: f64, path: &mut BezPath) {
        let n = v.len();
        // Start at a change of side; without one, every vertex is on the cut.
        let start = (0..n).find(|&i| v[i].cut != v[(i + n - 1) % n].cut);
        let turned: Vec<Vertex> = (0..n).map(|i| v[(start.unwrap_or(0) + i) % n]).collect();
        let Some(_) = start else {
            let mut ring: Vec<Point> = turned.iter().map(|v| v.p).collect();
            ring.extend(ring.first().copied());
            path.extend(ring.first().map(|&p| craft_geom::kurbo::PathEl::MoveTo(p)));
            straight(&ring, tol, path);
            return;
        };
        let runs: Vec<&[Vertex]> = turned.chunk_by(|a, b| a.cut == b.cut).collect();
        let corner = |a: &[Vertex], b: &[Vertex]| match (a.last(), b.first()) {
            (Some(a), Some(b)) => self.corner(a.p, b.p, cut),
            _ => Point::ZERO,
        };
        let m = runs.len();
        for (k, run) in runs.iter().enumerate() {
            let from = corner(runs[(k + m - 1) % m], run);
            let to = corner(run, runs[(k + 1) % m]);
            if k == 0 {
                path.move_to(from);
            }
            let mut p = vec![from];
            p.extend(run.iter().map(|v| v.p).filter(|q| q.distance(from) > 1e-6 && q.distance(to) > 1e-6));
            p.push(to);
            if run.first().is_some_and(|v| v.cut) {
                straight(&p, tol, path);
            } else {
                let dirs = self.directions(&p, false);
                smooth(&p, &dirs, 1, tol, path);
            }
        }
    }

    /// Where the field and `cut` are both zero, near `a` (on one) and `b` (on the other).
    fn corner(&self, a: Point, b: Point, cut: Cut) -> Point {
        let middle = a.midpoint(b);
        // The square holding the middle; on the grid's last row or column, the square before it.
        let square = |v: f64, n: usize| (v.max(0.0).floor() as usize).min(n.saturating_sub(2));
        let (x, y) = (square(middle.x, self.w), square(middle.y, self.h));
        let c = |dx: usize, dy: usize| f64::from(cut(x + dx, y + dy));
        let corners = [c(0, 0), c(1, 0), c(0, 1), c(1, 1)];
        // The cut is straight: one plane through its samples.
        let slope = Vec2::new((corners[1] - corners[0] + corners[3] - corners[2]) / 2.0, (corners[2] - corners[0] + corners[3] - corners[1]) / 2.0);
        let mean = corners.iter().sum::<f64>() / 4.0;
        let center = Point::new(x as f64 + 0.5, y as f64 + 0.5);
        let mut p = middle;
        for _ in 0..5 {
            let (g, dg) = self.value_and_gradient(p);
            let (c, dc) = (mean + slope.dot(p - center), slope);
            let det = dg.cross(dc);
            if det.abs() < 1e-9 {
                return middle;
            }
            p += Vec2::new((c * dg.y - g * dc.y) / det, (g * dc.x - c * dg.x) / det);
            if !p.is_finite() || p.distance(middle) > 1.5 {
                return middle;
            }
        }
        p
    }
}

/// Appends `p` (from the current point on) as curves that join smoothly, with outline directions
/// `dirs` at the points: cut into at least `least` pieces that each turn by about [`TURN`] at most,
/// and fitted within `tol`. Zero tolerance keeps the sampled lines.
fn smooth(p: &[Point], dirs: &[Vec2], least: usize, tol: f64, path: &mut BezPath) {
    let turns: Vec<f64> = dirs.windows(2).map(|d| d[0].cross(d[1]).atan2(d[0].dot(d[1])).abs()).collect();
    let total: f64 = turns.iter().sum();
    let pieces = ((total / TURN - 0.1).ceil().max(0.0) as usize).max(least).max(1);
    let mut cuts = vec![0];
    let (mut turned, mut next) = (0.0, 1);
    for (i, t) in turns.iter().enumerate() {
        turned += t;
        // A cut at the point nearest to the piece's share of the turn.
        while next < pieces && turned - t / 2.0 >= total * next as f64 / pieces as f64 {
            cuts.push(i);
            next += 1;
        }
    }
    cuts.push(p.len().saturating_sub(1));
    cuts.dedup();
    for c in cuts.windows(2) {
        if let (Some(run), Some(dirs)) = (p.get(c[0]..=c[1]), dirs.get(c[0]..=c[1])) {
            fit_run(run, dirs, tol, path);
        }
    }
}

/// Appends the run `p` (from the current point on), which turns little, as curves within `tol`,
/// or as sampled lines at zero tolerance.
fn fit_run(p: &[Point], dirs: &[Vec2], tol: f64, path: &mut BezPath) {
    if tol <= 0.0 {
        p.iter().skip(1).for_each(|&q| path.line_to(q));
        return;
    }
    let (Some(&from), Some(&to), Some(&d0), Some(&d1)) = (p.first(), p.last(), dirs.first(), dirs.last()) else { return };
    if p.len() <= 3 {
        // Too few points to fit: the arc of that turn and chord.
        let turn = d0.cross(d1).atan2(d0.dot(d1)).abs().clamp(1e-6, 3.0);
        let handle = 4.0 / 3.0 * (turn / 4.0).tan() * from.distance(to) / (2.0 * (turn / 2.0).sin());
        let curve = CubicBez::new(from, from + d0 * handle, to - d1 * handle, to);
        // Keep a compact arc only when it also fits the middle crossing. Otherwise both halves
        // end on that crossing, including short runs reached by the recursive fallback.
        if p.len() == 3 && curve.nearest(p[1], 1e-6).distance_sq > tol * tol {
            fit_run(&p[..=1], &dirs[..=1], tol, path);
            fit_run(&p[1..], &dirs[1..], tol, path);
            return;
        }
        path.curve_to(curve.p1, curve.p2, to);
        return;
    }
    let fitted = fit_cubics(p, d0, -d1, tol);
    // Between nearly parallel ends, a curve can pass by every point of the run and still leave it
    // between two of them, on handles longer than its chord.
    if !fitted.is_empty() && fitted.iter().all(|[a, b, c, d]| a.distance(*b).max(c.distance(*d)) <= a.distance(*d)) {
        fitted.into_iter().for_each(|[_, b, c, d]| path.curve_to(b, c, d));
        return;
    }
    let half = p.len() / 2;
    fit_run(&p[..=half], &dirs[..=half], tol, path);
    fit_run(&p[half..], &dirs[half..], tol, path);
}

/// Appends `p` (from the current point on) as lines, leaving out the points within `tol` of them.
fn straight(p: &[Point], tol: f64, path: &mut BezPath) {
    if p.len() > 3 && p.first() == p.last() {
        let mut simplified = BezPath::new();
        simplified.move_to(p[0]);
        straight_run(p, tol, &mut simplified);
        let points: Vec<Point> = simplified
            .elements()
            .iter()
            .filter_map(|e| match e {
                craft_geom::kurbo::PathEl::MoveTo(p) | craft_geom::kurbo::PathEl::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect();
        if loop_area2(&points) == 0.0 && loop_area2(p) != 0.0 {
            p.iter().skip(1).for_each(|&q| path.line_to(q));
        } else {
            path.extend(simplified.elements().iter().skip(1).copied());
        }
        return;
    }
    straight_run(p, tol, path);
}

fn straight_run(p: &[Point], tol: f64, path: &mut BezPath) {
    let (Some(&a), Some(&b)) = (p.first(), p.last()) else { return };
    // The farthest point from the line (from `a`, when the run is closed).
    let chord = b - a;
    let off = |q: Point| if chord.hypot() > 1e-9 { (chord.cross(q - a) / chord.hypot()).abs() } else { a.distance(q) };
    let far = (1..p.len().saturating_sub(1)).map(|i| (i, off(p[i]))).max_by(|x, y| x.1.total_cmp(&y.1));
    match far {
        Some((i, d)) if d > tol => {
            straight_run(&p[..=i], tol, path);
            straight_run(&p[i..], tol, path);
        }
        _ => path.line_to(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::kurbo::{PathEl, Shape};

    /// The field `v` of 40 × 40 samples.
    fn field(v: impl Fn(f64, f64) -> f64) -> Vec<f32> {
        (0..1600).map(|i| v(f64::from(i % 40), f64::from(i / 40)) as f32).collect()
    }

    fn curves(p: &BezPath) -> usize {
        p.elements().iter().filter(|e| !matches!(e, PathEl::MoveTo(_) | PathEl::ClosePath)).count()
    }

    /// A round peak's outline is the circle where it crosses zero, of four curves, down to a circle
    /// little wider than the samples are apart.
    #[test]
    fn a_round_peak_is_a_circle_of_four_curves() {
        for r in [0.8, 1.5, 9.0] {
            let f = field(|x, y| r * r - (x - 20.3).powi(2) - (y - 19.6).powi(2));
            let out = Level::new(&f, 40, 40).unwrap().outlines(0.1);
            assert_eq!(out.len(), 1, "{r}");
            assert!(!out[0].hole);
            assert_eq!(curves(&out[0].path), 4, "{r}: {:?}", out[0].path);
            let area = out[0].path.area().abs();
            assert!((area / (std::f64::consts::PI * r * r) - 1.0).abs() < 0.03, "{r}: {area}");
        }
    }

    #[test]
    fn a_hole_winds_the_other_way() {
        let f = field(|x, y| 4.0 - ((x - 20.0).hypot(y - 20.0) - 10.0).abs());
        let out = Level::new(&f, 40, 40).unwrap().outlines(0.1);
        assert_eq!(out.len(), 2);
        let area = |hole: bool| out.iter().find(|o| o.hole == hole).unwrap().path.area();
        let (outer, inner) = (area(false), area(true));
        assert!(outer.abs() > inner.abs() && outer * inner < 0.0, "{outer}, {inner}");
        // The areas' signs differ, so their sum is the ring's.
        assert!(((outer + inner).abs() - std::f64::consts::PI * (14.0 * 14.0 - 36.0)).abs() < 5.0, "{outer}, {inner}");
    }

    /// A circle cut along x = 23.4 keeps its arc and gets one straight side with two corners.
    #[test]
    fn a_cut_gives_a_straight_side_with_corners() {
        let f = field(|x, y| 100.0 - (x - 20.0).powi(2) - (y - 20.0).powi(2));
        let cut = |x: usize, _: usize| 23.4 - x as f32;
        // Squares past the grid are left out.
        let squares: Vec<(usize, usize)> = (0..39 * 39).map(|i| (i % 39, i / 39)).chain([(usize::MAX, 3), (39, 39)]).collect();
        let out = Level::new(&f, 40, 40).unwrap().outlines_cut(&squares, &cut, 0.1);
        assert_eq!(out.len(), 1);
        let lines: Vec<Point> = out[0].path.elements().iter().filter_map(|e| if let PathEl::LineTo(p) = e { Some(*p) } else { None }).collect();
        assert_eq!(lines.len(), 1, "{:?}", out[0].path);
        // The corner is on both the circle and the cut.
        assert!((lines[0].x - 23.4).abs() < 0.02 && (lines[0].distance(Point::new(20.0, 20.0)) - 10.0).abs() < 0.05, "{lines:?}");
        let (d, r) = (3.4f64, 10.0f64);
        let segment = std::f64::consts::PI * r * r - (r * r * (d / r).acos() - d * (r * r - d * d).sqrt());
        assert!((out[0].path.area().abs() - segment).abs() < 2.0, "{} against {segment}", out[0].path.area());
    }

    /// A run whose points are all near one end leaves a least-squares curve free at the other; the
    /// run's curves keep near its points instead of shooting past them.
    #[test]
    fn a_run_with_its_points_at_one_end_gets_no_long_handles() {
        let p = [(0.0, 0.0), (0.02, -0.01), (0.04, -0.02), (1.0, 1.0)].map(Point::from);
        let (across, down) = (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0));
        let mut path = BezPath::new();
        path.move_to(p[0]);
        fit_run(&p, &[across, across, across, down], 0.12, &mut path);
        let b = path.control_box();
        assert!(b.x0 >= -0.5 && b.y0 >= -0.5 && b.x1 <= 1.5 && b.y1 <= 1.5, "{path:?}");
    }

    /// Two samples that touch at a corner are one region, and a cut positive all over keeps them
    /// one.
    #[test]
    fn a_cut_positive_all_over_keeps_a_joined_saddle() {
        let mut f = vec![-1.0f32; 16];
        (f[5], f[10]) = (2.0, 2.0);
        let level = Level::new(&f, 4, 4).unwrap();
        assert_eq!(level.outlines(0.1).len(), 1);
        let squares: Vec<(usize, usize)> = (0..9).map(|i| (i % 3, i / 3)).collect();
        assert_eq!(level.outlines_cut(&squares, &|_, _| 0.25, 0.1).len(), 1);
    }

    /// A corner of the region on the grid's last column reads the cut inside the grid.
    #[test]
    fn a_corner_on_the_last_column_reads_the_cut_inside_the_grid() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let f = [-1.0f32, -1.0, -1.0, -1.0, 1.0, 0.0, -1.0, 1.0, 1.0, -1.0, -1.0, -1.0];
        let (x_most, y_most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let cut = |x: usize, y: usize| {
            x_most.fetch_max(x, Ordering::Relaxed);
            y_most.fetch_max(y, Ordering::Relaxed);
            2.0 - x as f32
        };
        let squares: Vec<(usize, usize)> = (0..6).map(|i| (i % 2, i / 2)).collect();
        let out = Level::new(&f, 3, 4).unwrap().outlines_cut(&squares, &cut, 0.1);
        assert!(!out.is_empty());
        assert!(x_most.into_inner() < 3 && y_most.into_inner() < 4);
    }

    #[test]
    fn a_small_closed_cut_keeps_its_area() {
        let field = [1.0; 9];
        let squares = [(0, 0), (1, 0), (0, 1), (1, 1)];
        let cut = |x, y| if (x, y) == (1, 1) { 0.01 } else { -1.0 };
        let level = Level::new(&field, 3, 3).unwrap();
        let original = level.outlines_cut(&squares, &cut, 0.0);
        let simplified = level.outlines_cut(&squares, &cut, 0.12);
        assert_eq!(simplified.len(), 1);
        assert!(simplified[0].path.area().abs() > 0.0);
        assert_eq!(simplified[0].path.area(), original[0].path.area());
        assert!(level.outlines_cut(&squares, &|_, _| -1.0, 0.12).is_empty());
        // Open straight sides still simplify.
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        straight(&[(0.0, 0.0), (0.5, 0.01), (1.0, 0.0)].map(Point::from), 0.12, &mut line);
        assert_eq!(curves(&line), 1);
        // A large closed ring keeps its area while redundant points are removed.
        let ring = [(0.0, 0.0), (1.0, 0.01), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0), (0.0, 0.0)].map(Point::from);
        let mut path = BezPath::new();
        path.move_to(ring[0]);
        straight(&ring, 0.12, &mut path);
        path.close_path();
        assert!(path.area().abs() > 3.0 && curves(&path) < ring.len() - 1);
    }

    #[test]
    fn a_three_point_run_passes_through_its_middle_crossing() {
        let p = [(0.0, 0.0), (0.5, 0.4), (1.0, 0.0)].map(Point::from);
        let dirs = [Vec2::new(1.0, 0.0); 3];
        for via_smooth in [false, true] {
            let mut path = BezPath::new();
            path.move_to(p[0]);
            if via_smooth {
                smooth(&p, &dirs, 1, 0.01, &mut path);
            } else {
                fit_run(&p, &dirs, 0.01, &mut path);
            }
            assert!(path.elements().iter().any(|e| matches!(e, PathEl::CurveTo(_, _, q) if q.distance(p[1]) < 0.01)), "{path:?}");
            assert!(path.control_box().is_finite());
        }
    }

    #[test]
    fn an_empty_fit_falls_back_to_segments() {
        // The fitter declines a tolerance that is not positive, even with finite crossings.
        let points = [(0.0, 0.0), (1.0, 0.1), (2.0, 0.1), (3.0, 0.0)].map(Point::from);
        let dirs = [Vec2::new(1.0, 0.0); 4];
        let mut path = BezPath::new();
        path.move_to(points[0]);
        fit_run(&points, &dirs, f64::NAN, &mut path);
        assert!(matches!(path.elements().last(), Some(PathEl::CurveTo(_, _, p)) if *p == points[3]));
        assert!(path.control_box().is_finite());
    }

    #[test]
    fn zero_tolerance_keeps_every_sampled_crossing() {
        let mut f = vec![-1.0; 13 * 5];
        for x in 1..=11 {
            f[2 * 13 + x] = 1.0;
        }
        let level = Level::new(&f, 13, 5).unwrap();
        let loops = loop_edges(13, (0..4).flat_map(|y| (0..12).map(move |x| (x, y))), |x, y| f[y * 13 + x], |_, _| false);
        assert_eq!(loops.len(), 1);
        let crossings: Vec<Point> = loops[0].iter().map(|&e| level.vertex(e, None).0.p).collect();
        let mut expected = BezPath::new();
        expected.move_to(crossings[0]);
        crossings.iter().skip(1).for_each(|&p| expected.line_to(p));
        expected.close_path();
        let out = level.outlines(0.0);
        assert_eq!(out.len(), 1);
        let elements = out[0].path.elements();
        assert!(elements.len() >= crossings.len());
        assert!(elements.iter().all(|e| !matches!(e, PathEl::CurveTo(..))));
        assert!((out[0].path.area() - expected.area()).abs() < 1e-9);
        for p in crossings {
            assert!(out[0].path.elements().iter().any(|e| matches!(e, PathEl::MoveTo(q) | PathEl::LineTo(q) if *q == p)), "missing {p:?}");
        }
        let smooth = level.outlines(0.01);
        assert!(smooth[0].path.elements().iter().any(|e| matches!(e, PathEl::CurveTo(..))));
        assert!((smooth[0].path.area() - expected.area()).abs() < 1.0);
        assert!(Level::new(&[-1.0; 65], 13, 5).unwrap().outlines(0.0).is_empty());
    }

    #[test]
    fn grids_without_squares_do_not_scan_rows_or_read_the_cut() {
        for (w, h, f) in [(0, usize::MAX, &[][..]), (usize::MAX, 0, &[][..]), (1, 3, &[-1.0; 3][..]), (3, 1, &[-1.0; 3][..])] {
            let level = Level::new(f, w, h).unwrap();
            // Fail immediately if fitting tries to consume even an empty row's iterator.
            let squares = std::iter::from_fn(|| panic!("a grid without squares must not be scanned"));
            assert!(level.fitted(squares, None, 0.1).is_empty());
            assert!(level.outlines(0.1).is_empty());
            assert!(level.outlines_cut(&[(0, 0)], &|_, _| panic!("no cut sample exists"), 0.1).is_empty());
        }
    }

    #[test]
    fn a_cut_component_requires_a_shared_positive_sample() {
        let mut f = [-0.5; 9];
        f[4] = 0.5;
        let level = Level::new(&f, 3, 3).unwrap();
        let squares = [(0, 0), (1, 0), (0, 1), (1, 1)];
        for tol in [0.0, 0.1] {
            let original = level.outlines(tol);
            assert_eq!(original.len(), 1);
            assert!(original[0].path.area().abs() > 0.0);
            assert_eq!(level.outlines_cut(&squares, &|_, _| 1.0, tol), original);
            assert!(level.outlines_cut(&squares, &|x, _| 0.9 - x as f32, tol).is_empty());
            let retained = level.outlines_cut(&squares, &|x, _| 1.1 - x as f32, tol);
            assert_eq!(retained.len(), 1);
            assert!(retained[0].path.area().abs() > 0.0);
            assert!(retained[0].path.area().abs() < original[0].path.area().abs());
            assert!(level.outlines_cut(&squares, &|_, _| -1.0, tol).is_empty());
        }
    }

    #[test]
    fn a_field_shorter_than_its_size_is_refused() {
        assert!(Level::new(&[1.0; 10], 4, 4).is_none());
        assert!(Level::new(&[], 0, 0).unwrap().outlines(0.1).is_empty());
    }
}
