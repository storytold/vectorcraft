//! Geometric stroke contours are a separate target channel: their fitted
//! vertices are never anchors, intersections, tangent or perpendicular guides.

use super::{Affine, Line, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Shape, Vec2};
use super::{HashSet, ToolContext};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, QueryPaintKind};
use vectorcraft_geom::kurbo::ParamCurveExtrema;
use vectorcraft_geom::kurbo::common::{solve_cubic, solve_quadratic};
use vectorcraft_geom::{FillRule, PathData};

/// A caller's feasible handle positions, in local coordinates. Contour contacts are mapped
/// after subtracting the carried-point offset; the original curve remains the snap target.
#[derive(Clone, Debug)]
pub(crate) struct ContactDomain {
    pub(crate) to_local: Affine,
    pub(crate) regions: Vec<DomainRect>,
}

/// One local rectangle. Infinite bounds are allowed; open edges are x0, y0, x1, y1.
#[derive(Clone, Debug)]
pub(crate) struct DomainRect {
    pub(crate) bounds: Rect,
    pub(crate) open: [bool; 4],
}

impl DomainRect {
    fn contains(&self, p: Point) -> bool {
        let b = self.bounds;
        (p.x > b.x0 || !self.open[0] && p.x == b.x0)
            && (p.y > b.y0 || !self.open[1] && p.y == b.y0)
            && (p.x < b.x1 || !self.open[2] && p.x == b.x1)
            && (p.y < b.y1 || !self.open[3] && p.y == b.y1)
    }
}

const NEAREST_ACCURACY: f64 = 1e-6;

#[derive(Default)]
pub(super) struct Contours {
    contours: Vec<Contour>,
    segments: usize,
    exhausted: bool,
}

struct Contour {
    bounds: Rect,
    segments: Vec<PathSeg>,
}

impl Contours {
    pub(super) fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }
    pub(super) fn push(&mut self, path: &PathData, visible: Option<Rect>) {
        if self.exhausted {
            return;
        }
        let path = path.to_bezpath();
        let bounds = path.bounding_box();
        if !bounds.is_finite() || visible.is_some_and(|v| !overlap(v, bounds)) {
            return;
        }
        let remaining = super::targets::BUDGET.saturating_sub(self.segments);
        let segments: Vec<_> = path.segments().take(remaining + 1).collect();
        if segments.len() > remaining {
            // Regions are atomic. Skipping one that does not fit leaves room for later regions.
            return;
        }
        if !segments.is_empty() {
            self.segments += segments.len();
            self.contours.push(Contour { bounds, segments });
            self.exhausted = self.segments == super::targets::BUDGET;
        }
    }

    pub(super) fn nearest(&self, p: Point, tol: f64) -> Option<Point> {
        self.nearest_with(p, tol, |_| true)
    }

    /// Choose the nearest permitted contact, rather than rejecting the winner afterward.
    pub(super) fn nearest_with(&self, p: Point, tol: f64, valid: impl Fn(Point) -> bool) -> Option<Point> {
        self.nearest_with_domain(p, tol, None, Vec2::ZERO, valid)
    }

    /// Supplement a rejected nearest point with the caller's explicit feasible portions of the
    /// original segment. With no domain the existing query has no additional allocation or work.
    pub(super) fn nearest_with_domain(
        &self,
        p: Point,
        tol: f64,
        domain: Option<&ContactDomain>,
        offset: Vec2,
        valid: impl Fn(Point) -> bool,
    ) -> Option<Point> {
        if !finite_point(p) || !tol.is_finite() || tol < 0.0 {
            return None;
        }
        let domain = domain
            .filter(|d| d.to_local.as_coeffs().iter().all(|n| n.is_finite()) && offset.x.is_finite() && offset.y.is_finite())
            .map(|d| DomainQuery::new(d, offset));
        self.nearest_in_domain(p, tol, domain, valid)
    }

    /// A free shape may begin only outside its press's minimum-travel circle.
    pub(super) fn nearest_with_minimum(&self, p: Point, tol: f64, minimum: Option<(Point, f64)>) -> Option<Point> {
        let domain =
            minimum.map(|(at, radius)| DomainQuery { domain: None, minimum: Some((at, radius)), offset: Vec2::ZERO, xs: vec![], ys: vec![] });
        self.nearest_in_domain(p, tol, domain, |_| true)
    }

    fn nearest_in_domain(&self, p: Point, tol: f64, domain: Option<DomainQuery<'_>>, valid: impl Fn(Point) -> bool) -> Option<Point> {
        if !finite_point(p) || !tol.is_finite() || tol < 0.0 {
            return None;
        }
        self.contours
            .iter()
            .filter(|c| contains_closed(c.bounds.inflate(tol, tol), p))
            .flat_map(|c| &c.segments)
            .filter_map(|s| {
                let n = s.nearest(p, NEAREST_ACCURACY);
                if n.distance_sq <= tol * tol {
                    let q = s.eval(n.t);
                    if valid(q) && domain.as_ref().is_none_or(|d| d.minimum.is_none() || d.contains(q)) {
                        // Preserve the ordinary solver's accepted point, including a caller's numeric collar.
                        Some((n.distance_sq, q))
                    } else {
                        domain.as_ref().and_then(|d| d.nearest(*s, p, tol * tol, &valid))
                    }
                } else {
                    None
                }
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, q)| q)
    }

    /// Actual intersections with the permitted trajectory, never a projection
    /// of a free nearest-point delta back onto the constraint.
    pub(super) fn on_line(&self, at: Point, dir: Vec2, near: Point, tol: f64, ray: bool) -> Option<Point> {
        self.on_line_with(at, dir, near, tol, ray, |_| true)
    }

    /// Keep candidate eligibility inside the constrained nearest-contact search.
    pub(super) fn on_line_with(&self, at: Point, dir: Vec2, near: Point, tol: f64, ray: bool, valid: impl Fn(Point) -> bool) -> Option<Point> {
        self.on_line_with_minimum(at, dir, near, tol, (ray, None), valid)
    }

    /// An initial shape may require a minimum ray distance before it can begin drawing.
    pub(super) fn on_line_with_minimum(
        &self,
        at: Point,
        dir: Vec2,
        near: Point,
        tol: f64,
        (ray, minimum): (bool, Option<f64>),
        valid: impl Fn(Point) -> bool,
    ) -> Option<Point> {
        let len = dir.hypot();
        if !finite_point(at) || !finite_point(near) || !len.is_finite() || len == 0.0 || !tol.is_finite() || tol < 0.0 {
            return None;
        }
        let u = dir / len;
        let center = at + u * (near - at).dot(u);
        let mut line = Line::new(center - u * tol, center + u * tol);
        if let Some(minimum) = minimum.filter(|_| ray) {
            let upper = (line.p1 - at).dot(u);
            if !upper.is_finite() || minimum > upper {
                return None;
            }
            if minimum > (line.p0 - at).dot(u) {
                let mut point = at + u * minimum;
                if !finite_point(point) {
                    return None;
                }
                if point.distance(at) < minimum {
                    // The nominal floor can round just below the Shape tool's strict onset.
                    // Keep a representable accepted endpoint on this same finite ray.
                    let mut accepted = line.p1;
                    if !finite_point(accepted) || accepted.distance(at) < minimum {
                        return None;
                    }
                    let (mut lo, mut hi) = (minimum, upper);
                    for _ in 0..64 {
                        let mid = lo + (hi - lo) * 0.5;
                        if mid == lo || mid == hi {
                            break;
                        }
                        let candidate = at + u * mid;
                        if candidate.distance(at) >= minimum {
                            hi = mid;
                            accepted = candidate;
                        } else {
                            lo = mid;
                        }
                    }
                    point = accepted;
                }
                line.p0 = point;
            }
        }
        self.contours
            .iter()
            .filter(|c| contains_closed(c.bounds.inflate(tol, tol), near))
            .flat_map(|c| &c.segments)
            .flat_map(|s| intersections(*s, line, Some(near)))
            .filter(|q| q.distance(near) <= tol && (!ray || (*q - at).dot(u) > 0.0) && valid(*q))
            .min_by(|a, b| a.distance_squared(near).total_cmp(&b.distance_squared(near)))
    }

    /// A non-ray trajectory with explicit feasible handle regions. The ordinary exact
    /// closest contact keeps priority; a rejected one can expose a nearer feasible interior.
    pub(super) fn on_line_in_domain(
        &self,
        at: Point,
        dir: Vec2,
        near: Point,
        tol: f64,
        domain: (&ContactDomain, Vec2),
        valid: impl Fn(Point) -> bool,
    ) -> Option<Point> {
        let len = dir.hypot();
        if !finite_point(at) || !finite_point(near) || !len.is_finite() || len == 0.0 || !tol.is_finite() || tol < 0.0 {
            return None;
        }
        let (domain, offset) = domain;
        if !domain.to_local.as_coeffs().iter().all(|n| n.is_finite()) || !offset.x.is_finite() || !offset.y.is_finite() {
            return self.on_line_with(at, dir, near, tol, false, valid);
        }
        let u = dir / len;
        let center = at + u * (near - at).dot(u);
        let line = Line::new(center - u * tol, center + u * tol);
        if line.p0 == line.p1 {
            return self.on_line_with(at, dir, near, tol, false, valid);
        }
        let query = DomainQuery::new(domain, offset);
        self.contours
            .iter()
            .filter(|c| contains_closed(c.bounds.inflate(tol, tol), near))
            .flat_map(|c| &c.segments)
            .filter_map(|seg| constrained_domain_contact(*seg, line, near, tol, &query, &valid))
            .min_by(|a, b| a.distance_squared(near).total_cmp(&b.distance_squared(near)))
    }

    /// The nearest contact of a rectangle's finite boundary and a contour.
    /// Point/line bounds use the same geometric query without zero-length
    /// segment division in kurbo's segment-pair solver.
    pub(super) fn rect_delta(&self, rects: &[Rect], tol: f64, along: Option<Vec2>) -> Option<(Vec2, Point)> {
        if !tol.is_finite() || tol < 0.0 {
            return None;
        }
        let along = match along {
            Some(v) if v.hypot().is_finite() && v.hypot() > 0.0 => Some(v / v.hypot()),
            Some(_) => return None,
            None => None,
        };
        let mut best: Option<(Vec2, Point)> = None;
        let mut consider = |delta: Vec2, q: Point| {
            let d = delta.hypot2();
            if finite_point(q) && d.is_finite() && d <= tol * tol && best.is_none_or(|b| d < b.0.hypot2()) {
                best = Some((delta, q));
            }
        };
        for r in rects.iter().filter(|r| r.is_finite()) {
            let points = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
            for c in self.contours.iter().filter(|c| overlap(c.bounds.inflate(tol, tol), *r)) {
                for i in 0..4 {
                    let side = Line::new(points[i], points[(i + 1) % 4]);
                    for seg in &c.segments {
                        if let Some(u) = along {
                            constrained_side(side, *seg, u, tol, &mut consider);
                        } else if let PathSeg::Line(line) = seg {
                            line_contact(side, *line, &mut consider);
                        } else if side.p0 == side.p1 {
                            let n = seg.nearest(side.p0, 1e-6);
                            let q = seg.eval(n.t);
                            consider(q - side.p0, q);
                        } else {
                            let hit = PathSeg::Line(side).min_dist(*seg, 1e-6);
                            let (p, q) = (side.eval(hit.t1), seg.eval(hit.t2));
                            consider(q - p, q);
                        }
                    }
                }
            }
        }
        best
    }
}

/// Prepared once per query: a four-region domain shares its finite axis boundaries.
struct DomainQuery<'a> {
    domain: Option<&'a ContactDomain>,
    minimum: Option<(Point, f64)>,
    offset: Vec2,
    xs: Vec<f64>,
    ys: Vec<f64>,
}

impl<'a> DomainQuery<'a> {
    fn new(domain: &'a ContactDomain, offset: Vec2) -> Self {
        let (mut xs, mut ys) = (vec![], vec![]);
        for r in &domain.regions {
            let b = r.bounds;
            if b.x0 <= b.x1 && b.y0 <= b.y1 {
                xs.extend([b.x0, b.x1].into_iter().filter(|v| v.is_finite()));
                ys.extend([b.y0, b.y1].into_iter().filter(|v| v.is_finite()));
            }
        }
        for bounds in [&mut xs, &mut ys] {
            bounds.sort_by(f64::total_cmp);
            bounds.dedup_by(|a, b| *a == *b);
        }
        Self { domain: Some(domain), minimum: None, offset, xs, ys }
    }

    fn contains(&self, contact: Point) -> bool {
        if let Some((at, radius)) = self.minimum {
            return finite_point(contact) && contact.distance(at) >= radius;
        }
        self.domain.is_some_and(|domain| {
            let p = domain.to_local * (contact - self.offset);
            finite_point(p) && domain.regions.iter().any(|r| r.contains(p))
        })
    }

    fn nearest(&self, seg: PathSeg, p: Point, tol_sq: f64, valid: &impl Fn(Point) -> bool) -> Option<(f64, Point)> {
        let local = self.domain.map_or(seg, |domain| domain.to_local * Affine::translate(-self.offset) * seg);
        if !local.is_finite() {
            return None;
        }
        let mut cuts = vec![0.0, 1.0];
        if let Some((at, radius)) = self.minimum {
            minimum_cuts(seg, at, radius, &mut cuts);
        }
        for &x in &self.xs {
            axis_cuts(local, x, true, &mut cuts);
        }
        for &y in &self.ys {
            axis_cuts(local, y, false, &mut cuts);
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| *a == *b);
        let mut best: Option<(f64, Point)> = None;
        let mut consider = |q: Point| {
            let distance = q.distance_squared(p);
            if finite_point(q) && self.contains(q) && distance <= tol_sq && valid(q) && best.is_none_or(|b| distance < b.0) {
                best = Some((distance, q));
            }
        };
        // Closed singleton domains and tangencies need not have a feasible neighboring interval.
        for &t in &cuts {
            consider(seg.eval(t));
        }
        for interval in cuts.windows(2) {
            let (Some(&a), Some(&b)) = (interval.first(), interval.last()) else { continue };
            let middle = a + (b - a) * 0.5;
            if middle == a || middle == b || !self.contains(seg.eval(middle)) {
                continue;
            }
            let n = seg.subsegment(a..b).nearest(p, NEAREST_ACCURACY);
            if !n.t.is_finite() || !(0.0..=1.0).contains(&n.t) {
                continue;
            }
            let t = a + (b - a) * n.t;
            let q = seg.eval(t);
            if self.contains(q) {
                consider(q);
            } else if t == a || t == b {
                // An open interval may have only an infimum at its excluded endpoint. Find an
                // actual interior curve point within the ordinary solver's geometric accuracy.
                if let Some(q) = self.interior(seg, p, tol_sq, t, middle) {
                    consider(q);
                }
            }
        }
        best
    }

    fn interior(&self, seg: PathSeg, p: Point, tol_sq: f64, endpoint: f64, middle: f64) -> Option<Point> {
        let end = seg.eval(endpoint);
        if !finite_point(end) {
            return None;
        }
        let (mut outside, mut inside) = (endpoint, middle);
        for _ in 0..64 {
            let q = seg.eval(inside);
            if self.contains(q) && q.distance(end) <= NEAREST_ACCURACY && q.distance_squared(p) <= tol_sq {
                return Some(q);
            }
            let t = outside + (inside - outside) * 0.5;
            if t == outside || t == inside {
                break;
            }
            if self.contains(seg.eval(t)) {
                inside = t;
            } else {
                outside = t;
            }
        }
        let q = seg.eval(inside);
        (self.contains(q) && q.distance(end) <= NEAREST_ACCURACY && q.distance_squared(p) <= tol_sq).then_some(q)
    }
}

/// Partition first at the circle's bounding square, then solve on its small curve pieces.
/// Squaring the full control span can erase a high-zoom onset radius on long paths.
fn minimum_cuts(seg: PathSeg, at: Point, radius: f64, cuts: &mut Vec<f64>) {
    if !finite_point(at) || !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let bounds = Rect::new(at.x - radius, at.y - radius, at.x + radius, at.y + radius);
    if !bounds.is_finite() {
        return;
    }
    let mut pieces = vec![0.0, 1.0];
    for x in [bounds.x0, bounds.x1] {
        axis_cuts(seg, x, true, &mut pieces);
    }
    for y in [bounds.y0, bounds.y1] {
        axis_cuts(seg, y, false, &mut pieces);
    }
    pieces.sort_by(f64::total_cmp);
    pieces.dedup_by(|a, b| *a == *b);
    cuts.extend(pieces.iter().copied());
    for pair in pieces.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if !contains_closed(bounds, seg.eval(a + (b - a) * 0.5)) {
            // Outside the square is already outside the circle; no circle roots lie here.
            continue;
        }
        let mut local = vec![];
        minimum_piece_cuts(seg.subsegment(a..b), at, radius, &mut local);
        cuts.extend(local.into_iter().map(|t| a + (b - a) * t));
    }
}

/// Reuse kurbo's polynomial solver on a local parameter interval whose curve lies in the
/// circle's bounding square. Its control span is comparable to the radius before squaring.
fn minimum_piece_cuts(seg: PathSeg, at: Point, radius: f64, cuts: &mut Vec<f64>) {
    let points = controls(seg);
    let scale = points.iter().fold(radius.abs(), |s, p| s.max((p.x - at.x).abs()).max((p.y - at.y).abs()));
    if !finite_point(at) || !radius.is_finite() || radius < 0.0 || !scale.is_finite() || scale == 0.0 {
        return;
    }
    let points: Vec<_> = points.into_iter().map(|p| (p - at) / scale).collect();
    let p0 = points[0];
    let coefficients = match points.as_slice() {
        [_, p1] => [p0, *p1 - p0, Vec2::ZERO, Vec2::ZERO],
        [_, p1, p2] => [p0, 2.0 * (*p1 - p0), p0 - 2.0 * *p1 + *p2, Vec2::ZERO],
        [_, p1, p2, p3] => [p0, 3.0 * (*p1 - p0), 3.0 * (p0 - 2.0 * *p1 + *p2), -p0 + 3.0 * *p1 - 3.0 * *p2 + *p3],
        _ => return,
    };
    let mut squared = [0.0; 7];
    for (i, a) in coefficients.iter().enumerate() {
        for (j, b) in coefficients.iter().enumerate() {
            squared[i + j] += a.dot(*b);
        }
    }
    squared[0] -= (radius / scale).powi(2);
    let polynomial = polycool::Poly::new(squared);
    // Parameter accuracy scales with a bound on the curve's document-space speed.
    let speed = points.windows(2).map(|p| (p[1] - p[0]).hypot()).fold(0.0, f64::max) * 3.0 * scale;
    let accuracy = (NEAREST_ACCURACY / speed.max(1.0)).clamp(f64::EPSILON, 1e-6);
    cuts.extend(polynomial.roots_between(0.0, 1.0, accuracy));
    cuts.extend(polynomial.deriv().roots_between(0.0, 1.0, accuracy));
}

/// Analytic intersections with an infinite axis boundary. Normalizing coordinates keeps the
/// polynomial coefficients finite without changing the boundary or adding a tolerance floor.
fn axis_cuts(seg: PathSeg, bound: f64, x_axis: bool, cuts: &mut Vec<f64>) {
    let points = match seg {
        PathSeg::Line(l) => [l.p0, l.p1, l.p1, l.p1],
        PathSeg::Quad(q) => [q.p0, q.p1, q.p2, q.p2],
        PathSeg::Cubic(c) => [c.p0, c.p1, c.p2, c.p3],
    };
    let values = points.map(|p| if x_axis { p.x } else { p.y });
    if let PathSeg::Line(_) = seg {
        let [a, b, _, _] = values;
        let (distance, span) = (bound - a, b - a);
        if distance.is_finite() && span.is_finite() {
            if span != 0.0 {
                let t = distance / span;
                if t.is_finite() && (0.0..=1.0).contains(&t) {
                    cuts.push(t);
                }
            }
            return;
        }
    }
    let scale = values.iter().fold(bound.abs(), |s, v| s.max(v.abs()));
    if scale == 0.0 || !scale.is_finite() {
        return;
    }
    let [a, b, c, d] = values.map(|v| v / scale);
    let k = bound / scale;
    let mut add = |t: f64| {
        if t.is_finite() && (0.0..=1.0).contains(&t) {
            cuts.push(t);
        }
    };
    match seg {
        PathSeg::Line(_) => {
            if b != a {
                add((k - a) / (b - a));
            }
        }
        PathSeg::Quad(_) => solve_quadratic(a - k, 2.0 * (b - a), a - 2.0 * b + c).into_iter().for_each(add),
        PathSeg::Cubic(_) => solve_cubic(a - k, 3.0 * (b - a), 3.0 * (a - 2.0 * b + c), -a + 3.0 * b - 3.0 * c + d).into_iter().for_each(add),
    }
}

fn contains_closed(r: Rect, p: Point) -> bool {
    p.x >= r.x0 && p.x <= r.x1 && p.y >= r.y0 && p.y <= r.y1
}

/// The exact finite line-segment case avoids the iterative curve-pair solver's
/// tangential parameter drift. A closest pair is an intersection, or an endpoint
/// projected onto the opposite finite segment. Strict candidate ties retain the
/// caller's document/side order.
fn line_contact(a: Line, b: Line, emit: &mut impl FnMut(Vec2, Point)) {
    if !a.is_finite() || !b.is_finite() {
        return;
    }
    if let Some(q) = a.crossing_point(b)
        && finite_point(q)
        && within_segment(a, q)
        && within_segment(b, q)
    {
        emit(Vec2::ZERO, q);
        return;
    }
    for p in [a.p0, a.p1] {
        let q = project_segment(b, p);
        emit(q - p, q);
    }
    for q in [b.p0, b.p1] {
        let p = project_segment(a, q);
        emit(q - p, q);
    }
}

fn within_segment(line: Line, p: Point) -> bool {
    let d = line.p1 - line.p0;
    let length = d.hypot2();
    if length == 0.0 {
        return p == line.p0;
    }
    let t = (p - line.p0).dot(d) / length;
    (0.0..=1.0).contains(&t)
}

fn project_segment(line: Line, p: Point) -> Point {
    // Preserve the common coordinate exactly for axis-aligned sides. In
    // particular an overlapping parallel stroke edge never nudges the body
    // tangentially merely because an iterative parameter was approximate.
    if line.p0.x == line.p1.x {
        return Point::new(line.p0.x, p.y.clamp(line.p0.y.min(line.p1.y), line.p0.y.max(line.p1.y)));
    }
    if line.p0.y == line.p1.y {
        return Point::new(p.x.clamp(line.p0.x.min(line.p1.x), line.p0.x.max(line.p1.x)), line.p0.y);
    }
    line.eval(line.nearest(p, 0.0).t)
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

fn finite_point(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

// Pointer-ranked callers pass the original pointer: clipping a minimum ray moves its midpoint.
// Other contact queries keep their existing midpoint sample and endpoint candidates.
fn intersections(seg: PathSeg, line: Line, near: Option<Point>) -> Vec<Point> {
    if line.p0 == line.p1 {
        let nearest = seg.nearest(line.p0, 1e-6);
        return (nearest.distance_sq <= 1e-18).then_some(line.p0).into_iter().collect();
    }
    let v = line.p1 - line.p0;
    let normal = Vec2::new(-v.y, v.x);
    if controls(seg).iter().all(|p| normal.dot(*p - line.p0) == 0.0) {
        let l2 = v.hypot2();
        let ts: Vec<_> = projected_extrema(seg, v).into_iter().map(|t| (seg.eval(t) - line.p0).dot(v) / l2).collect();
        let lo = ts.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
        let hi = ts.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(1.0);
        return if lo <= hi {
            let t = near.map_or(0.5, |p| (p - line.p0).dot(v) / l2);
            vec![line.eval(t.clamp(lo, hi)), line.eval(lo), line.eval(hi)]
        } else {
            vec![]
        };
    }
    seg.intersect_line(line)
        .into_iter()
        .filter(|x| (0.0..=1.0).contains(&x.line_t) && (0.0..=1.0).contains(&x.segment_t))
        .map(|x| seg.eval(x.segment_t))
        .filter(|q| finite_point(*q))
        .collect()
}

/// Supplement a collinear overlap only after its true closest ordinary sample is rejected.
/// Farther accepted overlap extrema still compete with the feasible original-curve contact.
fn constrained_domain_contact(
    seg: PathSeg,
    line: Line,
    near: Point,
    tol: f64,
    domain: &DomainQuery<'_>,
    valid: &impl Fn(Point) -> bool,
) -> Option<Point> {
    let samples = intersections(seg, line, Some(near));
    let closest_valid = samples.first().is_some_and(|q| q.distance(near) <= tol && valid(*q));
    let best = samples
        .into_iter()
        .filter(|q| q.distance(near) <= tol && valid(*q))
        .min_by(|a, b| a.distance_squared(near).total_cmp(&b.distance_squared(near)));
    let v = line.p1 - line.p0;
    let normal = Vec2::new(-v.y, v.x);
    if closest_valid || !controls(seg).iter().all(|p| normal.dot(*p - line.p0) == 0.0) {
        return best;
    }
    let feasible = domain.nearest(seg, near, tol * tol, valid).map(|(_, q)| q).filter(|q| q.distance(near) <= tol);
    match (best, feasible) {
        (Some(old), Some(new)) if new.distance_squared(near) < old.distance_squared(near) => Some(new),
        (None, new) => new,
        (old, _) => old,
    }
}

fn projected_extrema(seg: PathSeg, normal: Vec2) -> Vec<f64> {
    let projected = Affine::new([normal.x, 0.0, normal.y, 0.0, 0.0, 0.0]) * seg;
    std::iter::once(0.0).chain(projected.extrema()).chain([1.0]).collect()
}

fn controls(seg: PathSeg) -> Vec<Point> {
    match seg {
        PathSeg::Line(l) => vec![l.p0, l.p1],
        PathSeg::Quad(q) => vec![q.p0, q.p1, q.p2],
        PathSeg::Cubic(c) => vec![c.p0, c.p1, c.p2, c.p3],
    }
}

/// Minimise |lambda| with q(t)=p0+s*v+lambda*u and 0<=s<=1.
/// For a nonparallel side, lambda(t) is the target's projection onto
/// the SOURCE SIDE NORMAL divided by n.u. The finite candidate set is:
/// current intersections (lambda=0), target endpoints/normal extrema,
/// and the side endpoints' trajectories (the feasible-interval boundary).
fn constrained_side(side: Line, seg: PathSeg, u: Vec2, tol: f64, emit: &mut impl FnMut(Vec2, Point)) {
    let v = side.p1 - side.p0;
    if v.hypot2() == 0.0 {
        endpoint_contacts(side.p0, seg, u, tol, emit);
        return;
    }
    for q in intersections(seg, side, None) {
        emit(Vec2::ZERO, q);
    }
    let n = Vec2::new(-v.y, v.x);
    let denominator = n.dot(u);
    if denominator != 0.0 {
        nonparallel_side(side, seg, u, tol, emit);
    } else {
        parallel_side(side, seg, u, tol, emit);
    }
}

fn nonparallel_side(side: Line, seg: PathSeg, u: Vec2, tol: f64, emit: &mut impl FnMut(Vec2, Point)) {
    let v = side.p1 - side.p0;
    let n = Vec2::new(-v.y, v.x);
    let denominator = n.dot(u);
    // Target endpoints and source-side-normal extrema still require the
    // finite source-side feasibility check below.
    for t in projected_extrema(seg, n).into_iter().filter(|t| (0.0..=1.0).contains(t)) {
        let q = seg.eval(t);
        let lambda = n.dot(q - side.p0) / denominator;
        let p = q - u * lambda;
        let s = (p - side.p0).dot(v) / v.hypot2();
        if lambda.is_finite() && (0.0..=1.0).contains(&s) && lambda.abs() <= tol {
            emit(u * lambda, q);
        }
    }
    // These roots already lie on a KNOWN finite source endpoint's permitted
    // trajectory. Reconstructing its side parameter from curve.eval(root)
    // can round s just outside[0,1] or divide by a near-zero normal.u.
    for endpoint in [side.p0, side.p1] {
        endpoint_contacts(endpoint, seg, u, tol, emit);
    }
}

/// Keep the finite trajectory parameter returned by the intersection solver.
/// This preserves the actual constraint direction, including its cos/sin
/// residual; it is not a projection of a free nearest-point delta.
fn endpoint_contacts(endpoint: Point, seg: PathSeg, u: Vec2, tol: f64, emit: &mut impl FnMut(Vec2, Point)) {
    let line = Line::new(endpoint - u * tol, endpoint + u * tol);
    if line.p0 == line.p1 {
        for q in intersections(seg, line, None) {
            emit(Vec2::ZERO, q);
        }
        return;
    }
    let v = line.p1 - line.p0;
    let normal = Vec2::new(-v.y, v.x);
    // Preserve the existing coincident-trajectory behavior for a degenerate
    // point box too. These points are already on the permitted finite line.
    if controls(seg).iter().all(|p| normal.dot(*p - line.p0) == 0.0) {
        for q in intersections(seg, line, None) {
            let lambda = (q - endpoint).dot(u);
            emit(u * lambda, endpoint + u * lambda);
        }
        return;
    }
    for hit in seg.intersect_line(line).into_iter().filter(|h| (0.0..=1.0).contains(&h.line_t) && (0.0..=1.0).contains(&h.segment_t)) {
        let lambda = (2.0 * hit.line_t - 1.0) * tol;
        emit(u * lambda, endpoint + u * lambda);
    }
}

fn parallel_side(side: Line, seg: PathSeg, _u: Vec2, tol: f64, emit: &mut impl FnMut(Vec2, Point)) {
    let v = side.p1 - side.p0;
    let n = Vec2::new(-v.y, v.x);
    // The side slides along its own supporting line. Contact is possible
    // only where the curve lies on that line. A collinear curve contributes
    // its complete projected interval, including a contact at zero shift.
    let length = v.hypot();
    let w = v / length;
    let line = Line::new(side.p0 - w * tol, side.p1 + w * tol);
    let collinear = controls(seg).iter().all(|p| n.dot(*p - side.p0) == 0.0);
    let hits = if collinear {
        let extrema = projected_extrema(seg, w);
        let points: Vec<_> = extrema.into_iter().map(|t| seg.eval(t)).collect();
        let lo = points.iter().min_by(|a, b| ((**a - side.p0).dot(w)).total_cmp(&((**b - side.p0).dot(w)))).copied();
        let hi = points.iter().max_by(|a, b| ((**a - side.p0).dot(w)).total_cmp(&((**b - side.p0).dot(w)))).copied();
        if let (Some(a), Some(b)) = (lo, hi) {
            let (x, y) = ((a - side.p0).dot(w), (b - side.p0).dot(w));
            if x <= length && y >= 0.0 {
                let q = side.p0 + w * x.max(0.0);
                emit(Vec2::ZERO, q);
            }
        }
        points
    } else {
        intersections(seg, line, None)
    };
    for q in hits {
        let at = (q - side.p0).dot(w);
        let shift = if at < 0.0 {
            at
        } else if at > length {
            at - length
        } else {
            0.0
        };
        let delta = w * shift;
        if delta.hypot() <= tol {
            emit(delta, q);
        }
    }
}

/// Gather once per existing target-cache/gesture. OFF leaves before cloning or
/// evaluating any art. Root-limited uses still evaluate ancestor effects/clips,
/// but only the requested source owners can emit targets.
pub(super) fn gather(cx: &ToolContext, exclude: &[NodeId], visible: Option<Rect>, roots: Option<&[NodeId]>) -> Contours {
    if !cx.smart_guides || !cx.snap_to_stroke_edges {
        return Contours::default();
    }
    let view = vectorcraft_effects::stroke_paint_view(cx.doc);
    gather_from_view(cx, &view, exclude, visible, roots)
}

/// Filter contours from an already evaluated view without changing its source provenance.
pub(super) fn gather_from_view(cx: &ToolContext, view: &Document, exclude: &[NodeId], visible: Option<Rect>, roots: Option<&[NodeId]>) -> Contours {
    if !cx.smart_guides || !cx.snap_to_stroke_edges {
        return Contours::default();
    }
    let mut blocked: HashSet<NodeId> = exclude.iter().copied().collect();
    for id in exclude {
        if let Some(n) = cx.doc.node(*id) {
            n.walk(&mut |n| {
                blocked.insert(n.id);
            });
        }
        // A compound owns its members' stroke. Container paint/reference-bound
        // geometry also changes when a selected descendant moves.
        if let Some(parents) = cx.doc.ancestry(*id) {
            blocked.extend(parents);
        }
    }
    let allowed = roots.map(|roots| {
        let mut ids = HashSet::new();
        for id in roots {
            if let Some(n) = cx.doc.node(*id) {
                n.walk(&mut |n| {
                    ids.insert(n.id);
                });
            }
        }
        ids
    });
    let mut out = Contours::default();
    let eligibility = Eligibility { blocked: &blocked, allowed: allowed.as_ref() };
    for layer in &view.layers {
        gather_node(view, layer, &[], &eligibility, visible, &mut out, 0);
    }
    out
}

struct Eligibility<'a> {
    blocked: &'a HashSet<NodeId>,
    allowed: Option<&'a HashSet<NodeId>>,
}

impl Eligibility<'_> {
    /// Clipping depends on geometry even when the mask is outside the requested paint roots.
    fn blocked_dependency(&self, n: &Node) -> bool {
        n.extras().query_origin.0.is_some_and(|o| self.blocked.contains(&o.paint_owner) || self.blocked.contains(&o.geometry_source))
    }

    fn accepts(&self, n: &Node) -> bool {
        n.extras().query_origin.0.is_some_and(|o| {
            !self.blocked.contains(&o.paint_owner)
                && !self.blocked.contains(&o.geometry_source)
                && self.allowed.is_none_or(|ids| ids.contains(&o.paint_owner))
        })
    }
}

type Clips = Vec<(PathData, FillRule)>;

fn clip_region(mut path: PathData, mut rule: FillRule, clips: &[(PathData, FillRule)]) -> PathData {
    for (clip, clip_rule) in clips {
        path = vectorcraft_pathops::boolean(&path, rule, clip, *clip_rule, vectorcraft_pathops::BoolOp::Intersect);
        rule = FillRule::NonZero;
        if path.is_empty() {
            break;
        }
    }
    // Normalize even-odd too before unions/contour extraction.
    if rule == FillRule::EvenOdd {
        path = vectorcraft_pathops::boolean(&path, rule, &PathData::default(), FillRule::NonZero, vectorcraft_pathops::BoolOp::Union);
    }
    path
}

fn union_regions(regions: Vec<PathData>) -> PathData {
    regions.into_iter().fold(PathData::default(), |a, b| {
        if a.is_empty() { b } else { vectorcraft_pathops::boolean(&a, FillRule::NonZero, &b, FillRule::NonZero, vectorcraft_pathops::BoolOp::Union) }
    })
}

fn expanded(doc: &Document, n: &Node) -> Option<Node> {
    if let Some(m) = vectorcraft_effects::evaluate_container(Some(doc), n) {
        return Some(m);
    }
    if let Some(m) = vectorcraft_effects::reshape(Some(doc), n, None) {
        return Some(m);
    }
    match &n.kind {
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => vectorcraft_effects::outline_object(Some(doc), n),
        NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Mesh(_)
        | NodeKind::Repeat(_)
        | NodeKind::Intertwine { .. }
        | NodeKind::PlacedDocument(_) => Some(vectorcraft_effects::expanded_live_group(Some(doc), n)),
        _ => None,
    }
}

fn gather_node(
    doc: &Document,
    n: &Node,
    clips: &[(PathData, FillRule)],
    eligibility: &Eligibility,
    visible: Option<Rect>,
    out: &mut Contours,
    depth: usize,
) {
    if out.exhausted || !n.visible || n.opacity <= 0.0 || depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        return;
    }
    let origin = n.extras().query_origin.0;
    if origin.is_some_and(|o| o.kind == QueryPaintKind::Fill) {
        return;
    }
    if origin.is_some_and(|o| o.kind == QueryPaintKind::Stroke) {
        if eligibility.accepts(n) {
            for region in painted_layers(doc, n, clips, depth) {
                out.push(&region, visible);
            }
        }
        return;
    }
    if let Some(m) = expanded(doc, n) {
        gather_node(doc, &m, clips, eligibility, visible, out, depth);
        return;
    }
    if matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
        if !eligibility.accepts(n) {
            return;
        }
        for paint in vectorcraft_effects::resolved_stroke_paints(n) {
            if let AppearanceItem::Stroke(st) = paint.item {
                let region = stroke_region(doc, &paint.path, paint.rule, &st, clips, depth);
                out.push(&region, visible);
            }
        }
        return;
    }
    let Some(children) = n.children() else {
        return;
    };
    let mut inner: Clips = clips.to_vec();
    let first = usize::from(n.clips());
    if first == 1 {
        let Some(clip) = children.first() else {
            return;
        };
        // The clipping object's own stroke paints above the mask, under only
        // the outer clip context. Its original fill never enters this channel.
        gather_node(doc, clip, clips, eligibility, visible, out, depth + 1);
        // The sibling paint's clipped boundary changes with this mask. Its old boundary cannot
        // be a stationary target while the mask (or its geometry dependency) is being edited.
        if eligibility.blocked_dependency(clip) {
            return;
        }
        let Some((path, rule)) = vectorcraft_effects::clip_outline(clip) else {
            return;
        };
        inner.push((PathData::from_bezpath(&path), rule));
    }
    for child in children.iter().skip(first.max(usize::from(n.extras().shaper.is_some()))) {
        gather_node(doc, child, &inner, eligibility, visible, out, depth + 1);
    }
}

/// One stroke's pieces are united, but explicit Transform-copy wrappers
/// partition that source paint into separate contour layers.
fn painted_layers(doc: &Document, n: &Node, clips: &[(PathData, FillRule)], depth: usize) -> Vec<PathData> {
    let walk = PaintWalk { clips: clips.to_vec(), path: vec![], partition: vec![], split_copies: true, depth };
    let mut layers = std::collections::BTreeMap::<Vec<usize>, Vec<PathData>>::new();
    for (key, path) in painted_in(doc, n, &walk) {
        layers.entry(key).or_default().push(path);
    }
    layers.into_values().map(union_regions).collect()
}

/// Brush art is all part of its source stroke paint, including repeated brush
/// pieces. No fitted vertices, colour-piece seams or brush-internal copies.
fn painted_regions(doc: &Document, n: &Node, clips: &[(PathData, FillRule)], depth: usize) -> Vec<PathData> {
    let walk = PaintWalk { clips: clips.to_vec(), path: vec![], partition: vec![], split_copies: false, depth };
    painted_in(doc, n, &walk).into_iter().map(|(_, path)| path).collect()
}

struct PaintWalk {
    clips: Clips,
    path: Vec<usize>,
    partition: Vec<usize>,
    split_copies: bool,
    depth: usize,
}

impl PaintWalk {
    fn child(&self, index: usize, clips: &[(PathData, FillRule)], partition: bool) -> Self {
        let mut path = self.path.clone();
        path.push(index);
        Self {
            clips: clips.to_vec(),
            partition: if partition { path.clone() } else { self.partition.clone() },
            path,
            split_copies: self.split_copies,
            depth: self.depth + 1,
        }
    }
}

type PaintedRegions = Vec<(Vec<usize>, PathData)>;

fn painted_in(doc: &Document, n: &Node, walk: &PaintWalk) -> PaintedRegions {
    if !n.visible || n.opacity <= 0.0 || walk.depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        return vec![];
    }
    if let Some(m) = expanded(doc, n) {
        return painted_in(doc, &m, walk);
    }
    if matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
        return vectorcraft_effects::resolved_stroke_paints(n)
            .into_iter()
            .map(|p| {
                let region = match p.item {
                    AppearanceItem::Fill(_) => clip_region(p.path, p.rule, &walk.clips),
                    AppearanceItem::Stroke(st) => stroke_region(doc, &p.path, p.rule, &st, &walk.clips, walk.depth),
                };
                (walk.partition.clone(), region)
            })
            .collect();
    }
    if let Some(frame) = n.image_frame() {
        let region = clip_region(PathData::from_bezpath(&frame), FillRule::NonZero, &walk.clips);
        return vec![(walk.partition.clone(), region)];
    }
    let Some(children) = n.children() else {
        return vec![];
    };
    let partition = walk.split_copies && n.extras().query_origin.0.is_some_and(|o| o.kind == QueryPaintKind::Geometry);
    let first = usize::from(n.clips());
    let mut regions = vec![];
    let mut inner = walk.clips.clone();
    if first == 1 {
        let Some(clip) = children.first() else {
            return regions;
        };
        let paint = clip.clip_paint();
        if let Some(stroke) = paint.stroke {
            regions.extend(painted_in(doc, &stroke, &walk.child(0, &walk.clips, partition)));
        }
        let Some((path, rule)) = vectorcraft_effects::clip_outline(clip) else {
            return regions;
        };
        inner.push((PathData::from_bezpath(&path), rule));
        if let Some(fill) = paint.fill {
            regions.extend(painted_in(doc, &fill, &walk.child(1, &inner, partition)));
        }
    }
    for (index, child) in children.iter().enumerate().skip(first.max(usize::from(n.extras().shaper.is_some()))) {
        regions.extend(painted_in(doc, child, &walk.child(index + 2, &inner, partition)));
    }
    regions
}

fn stroke_region(
    doc: &Document,
    path: &PathData,
    rule: FillRule,
    stroke: &vectorcraft_doc::StrokeLayer,
    clips: &[(PathData, FillRule)],
    depth: usize,
) -> PathData {
    if let Some(name) = stroke.brush.as_deref()
        && let Some(brush) = vectorcraft_brush::find(doc, name)
    {
        let regions = vectorcraft_brush::stroke_pieces(doc, &brush, &path.to_bezpath(), stroke)
            .iter()
            .flat_map(|piece| painted_regions(doc, piece, clips, depth + 1))
            .collect();
        return union_regions(regions);
    }
    // Missing brush names follow the renderer's ordinary-stroke fallback.
    clip_region(vectorcraft_effects::stroke::outline_region(path, rule, stroke), FillRule::NonZero, clips)
}

#[cfg(test)]
mod constrained_endpoint_tests {
    use super::*;

    #[test]
    fn derived_curve_endpoint_contact_preserves_real_constraint() {
        // Original asymmetric-profile outline segment from the actual public
        // Shift-body probe, not an adversarial or enlarged numeric fixture.
        let curve = PathSeg::Cubic(vectorcraft_geom::kurbo::CubicBez::new(
            (128.45052114776985, 190.28101068323193),
            (108.2940972295255, 174.686473997535),
            (94.99623809803211, 151.98943264693503),
            (87.32982187797965, 127.98475829585894),
        ));
        let endpoint = Point::new(110.32236828168163, 175.44113071748868);
        let u = Vec2::new(-1.0, 1.2246467991473532e-16);
        let closest = |side: Line| {
            let mut best: Option<(Vec2, Point)> = None;
            constrained_side(side, curve, u, 4.0, &mut |d, q| {
                if d.hypot2() <= 16.0 && best.is_none_or(|old| d.hypot2() < old.0.hypot2()) {
                    best = Some((d, q));
                }
            });
            best
        };
        let (delta, q) =
            closest(Line::new(endpoint, endpoint + Vec2::new(0.0, 40.0))).expect("the independently proven endpoint trajectory is feasible");
        assert!(delta.x > 2.5 && delta.x < 2.7 && delta.hypot() <= 4.0);
        assert!(delta.y != 0.0 && delta.cross(u).abs() < 1e-15, "retain the real Shift direction, not bitexact horizontal");
        assert_eq!(q, endpoint + delta);
        assert!(curve.nearest(q, 1e-9).distance_sq < 1e-18, "the contact must lie on the actual curved contour");
        // Same endpoint trajectory also serves a point-sized source box.
        assert!(closest(Line::new(endpoint, endpoint)).is_some());
        // Its infinite supporting line is not permission to contact a curve
        // outside this finite source side's y interval.
        let blocked_x = 128.45052114776985 - 2.0; // endpoint x is within reach; y is not.
        assert!(closest(Line::new((blocked_x, 230.0), (blocked_x, 260.0))).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brush_image_paint_follows_the_visible_frame() {
        let doc = Document::new(200.0, 100.0);
        let mut image = Node::new(
            NodeId(1),
            NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                key: "brush-image".into(),
                width: 10,
                height: 8,
                xf: Affine::translate((40.0, 30.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        let affine_center = Point::new(45.0, 34.0);
        let quad_center = Point::new(110.0, 30.0);
        let paint = |node: &Node| {
            let regions = painted_regions(&doc, node, &[], 0);
            assert_eq!(regions.len(), 1);
            regions[0].to_bezpath()
        };
        let affine_paint = paint(&image);
        assert!(affine_paint.contains(affine_center));
        assert!(!affine_paint.contains(quad_center));

        image.set_image_corners([(100.0, 20.0), (124.0, 22.0), (119.0, 40.0), (98.0, 38.0)].map(Point::from)).unwrap();
        assert!(image.is_distorted_image());
        let distorted_paint = paint(&image);
        assert!(distorted_paint.contains(quad_center));
        assert!(!distorted_paint.contains(affine_center));
    }

    #[test]
    fn line_contacts_are_finite_and_keep_parallel_slide_exact() {
        let closest = |a: Line, b: Line| {
            let mut best: Option<(Vec2, Point)> = None;
            line_contact(a, b, &mut |d, q| {
                if best.is_none_or(|old| d.hypot2() < old.0.hypot2()) {
                    best = Some((d, q));
                }
            });
            best.unwrap()
        };
        // The ordinary body's y=140 must remain exactly140 beside a vertical
        // stroke edge; no relaxed public drag/Undo guard is needed.
        assert_eq!(
            closest(Line::new((207.0, 140.0), (207.0, 160.0)), Line::new((205.0, 100.0), (205.0, 200.0))),
            (Vec2::new(-2.0, 0.0), Point::new(205.0, 140.0))
        );
        // Finite endpoints: the target's supporting infinite line is closer,
        // but that point is outside the painted segment.
        assert_eq!(closest(Line::new((4.0, 0.0), (7.0, 0.0)), Line::new((0.0, 3.0), (2.0, 3.0))), (Vec2::new(-2.0, 3.0), Point::new(2.0, 3.0)));
        assert_eq!(closest(Line::new((0.0, 0.0), (10.0, 0.0)), Line::new((5.0, -5.0), (5.0, 5.0))), (Vec2::ZERO, Point::new(5.0, 0.0)));
    }
}

#[cfg(test)]
mod review_597185_before {
    use super::*;
    use vectorcraft_geom::kurbo::BezPath;

    fn polygon(segments: usize) -> PathData {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 1..segments {
            path.line_to((i as f64, (i % 2) as f64));
        }
        path.close_path();
        let path = PathData::from_bezpath(&path);
        assert_eq!(path.to_bezpath().segments().count(), segments, "CONTROL: exact finite cap-boundary fixture");
        path
    }

    fn rectangle() -> PathData {
        vectorcraft_geom::shapes::rectangle(Rect::new(195.0, 100.0, 205.0, 200.0))
    }

    #[test]
    fn review_4626304603_oversized_region_keeps_capacity_for_later_simple_contact() {
        let simple = vectorcraft_geom::shapes::rectangle(Rect::new(30000.0, 100.0, 30004.0, 200.0));
        let probe = Point::new(30004.5, 150.0); // Strictly inside inflated bounds: independent of4610.
        let expected = Point::new(30004.0, 150.0);
        let mut ordinary = Contours::default();
        ordinary.push(&simple, None);
        assert_eq!(ordinary.nearest(probe, 1.0), Some(expected), "CONTROL: the simple later region is a valid contact");
        let mut full = Contours::default();
        full.push(&polygon(super::super::targets::BUDGET), None);
        assert_eq!(full.segments, super::super::targets::BUDGET, "CONTROL: the stored cap is retained");
        full.push(&simple, None);
        assert_eq!(full.segments, super::super::targets::BUDGET);
        assert!(full.nearest(probe, 1.0).is_none(), "CONTROL: a genuinely full collector still stops");
        let oversized = polygon(super::super::targets::BUDGET + 1);
        let mut contours = Contours::default();
        contours.push(&oversized, None);
        assert!(contours.is_empty(), "CONTROL: an oversized region is discarded atomically");
        assert_eq!(contours.segments, 0);
        contours.push(&simple, None);
        assert_eq!(contours.nearest(probe, 1.0), Some(expected), "REGRESSION: a discarded oversized region must not hide a later fitting region");
        assert_eq!(contours.segments, 4);
        let mut reversed = Contours::default();
        reversed.push(&simple, None);
        reversed.push(&oversized, None);
        assert_eq!(reversed.nearest(probe, 1.0), Some(expected), "existing stored contacts survive an oversized later region");
        assert!(reversed.segments <= super::super::targets::BUDGET);
    }

    #[test]
    fn review_4626304610_point_tolerance_includes_the_maximum_boundary() {
        let mut contours = Contours::default();
        contours.push(&rectangle(), None);
        assert_eq!(contours.nearest(Point::new(208.5, 150.0), 4.0), Some(Point::new(205.0, 150.0)), "CONTROL: ordinary interior reach");
        assert_eq!(contours.nearest(Point::new(191.0, 150.0), 4.0), Some(Point::new(195.0, 150.0)), "CONTROL: minimum boundary already works");
        assert!(contours.nearest(Point::new(209.001, 150.0), 4.0).is_none(), "CONTROL: outside the exact tolerance remains excluded");
        assert_eq!(
            contours.nearest(Point::new(209.0, 150.0), 4.0),
            Some(Point::new(205.0, 150.0)),
            "REGRESSION: maximum boundary has the same inclusive tolerance"
        );
        assert_eq!(contours.nearest(Point::new(200.0, 204.0), 4.0), Some(Point::new(200.0, 200.0)));
    }

    #[test]
    fn review_4626304610_trajectory_tolerance_includes_the_maximum_boundary() {
        let mut contours = Contours::default();
        contours.push(&rectangle(), None);
        let query = |p, dir| contours.on_line(p, dir, p, 4.0, false);
        assert_eq!(
            query(Point::new(208.5, 150.0), Vec2::new(1.0, 0.0)),
            Some(Point::new(205.0, 150.0)),
            "CONTROL: ordinary finite trajectory contact"
        );
        assert_eq!(query(Point::new(191.0, 150.0), Vec2::new(1.0, 0.0)), Some(Point::new(195.0, 150.0)), "CONTROL: minimum boundary");
        assert!(query(Point::new(209.001, 150.0), Vec2::new(1.0, 0.0)).is_none(), "CONTROL: outside tolerance");
        assert_eq!(
            query(Point::new(209.0, 150.0), Vec2::new(1.0, 0.0)),
            Some(Point::new(205.0, 150.0)),
            "REGRESSION: maximum boundary must reach the exact intersection"
        );
        assert_eq!(query(Point::new(200.0, 204.0), Vec2::new(0.0, 1.0)), Some(Point::new(200.0, 200.0)));
    }
}

#[cfg(test)]
mod review_597185_domain_after {
    use super::*;
    use vectorcraft_geom::kurbo::{CubicBez, QuadBez};

    fn contour(seg: PathSeg) -> Contours {
        Contours { contours: vec![Contour { bounds: Shape::bounding_box(&seg), segments: vec![seg] }], segments: 1, exhausted: false }
    }

    fn domain(bounds: Rect, open: [bool; 4]) -> ContactDomain {
        ContactDomain { to_local: Affine::IDENTITY, regions: vec![DomainRect { bounds, open }] }
    }

    #[test]
    fn review_7909_free_minimum_searches_line_quad_and_cubic_portions() {
        let at = Point::new(105.0, 100.0);
        let near = Point::new(108.0, 101.0);
        for seg in [
            PathSeg::Line(Line::new((105.0, 90.0), (105.0, 110.0))),
            PathSeg::Quad(QuadBez::new((105.0, 90.0), (105.0, 100.0), (105.0, 110.0))),
            PathSeg::Cubic(CubicBez::new((105.0, 90.0), (105.0, 95.0), (105.0, 105.0), (105.0, 110.0))),
        ] {
            let c = contour(seg);
            let ordinary = c.nearest(near, 4.0).unwrap();
            assert!(ordinary.distance(at) < 2.0, "the old nearest contact cannot begin drawing");
            let q = c.nearest_with_minimum(near, 4.0, Some((at, 2.0))).unwrap();
            assert!(q.distance(Point::new(105.0, 102.0)) <= NEAREST_ACCURACY, "nearest feasible point stays on the original curve: {q:?}");
            assert!(q.distance(at) >= 2.0 && q.distance(near) <= 4.0);
            assert_eq!(c.nearest_with_minimum(near, 4.0, None), Some(ordinary), "begun drags retain the exact unrestricted nearest");
            assert!(c.nearest_with_minimum(near, 3.0, Some((at, 2.0))).is_none(), "minimum travel never expands snapping tolerance");
        }
        let inside = contour(PathSeg::Line(Line::new((104.0, 100.0), (106.0, 100.0))));
        assert!(inside.nearest_with_minimum(near, 4.0, Some((at, 2.0))).is_none(), "an entirely subthreshold edge remains ineligible");
    }

    #[test]
    fn review_7909_high_zoom_minimum_survives_long_line_quad_and_cubic() {
        let at = Point::ZERO;
        let radius: f64 = 2.0 / 640.0;
        let tol = 4.0 / 640.0;
        let near = Point::new(3.0 / 640.0, 1.0 / 640.0);
        // All coordinates are within MAX_COORD. The offset control also needs the correct
        // circle/line crossing, not an assumed full-radius displacement along the edge.
        for x in [0.0, radius * 0.5] {
            let expected = Point::new(x, ((radius - x) * (radius + x)).sqrt());
            for seg in [
                PathSeg::Line(Line::new((x, -1e6), (x, 1e6))),
                PathSeg::Quad(QuadBez::new((x, -1e6), (x, 0.0), (x, 1e6))),
                PathSeg::Cubic(CubicBez::new((x, -1e6), (x, -5e5), (x, 5e5), (x, 1e6))),
            ] {
                let c = contour(seg);
                let ordinary = c.nearest(near, tol).unwrap();
                assert!(ordinary.distance(at) < radius, "the nearest painted point is inside the onset circle");
                let q = c.nearest_with_minimum(near, tol, Some((at, radius))).expect("the long edge has a feasible onset contact");
                assert!(q.distance(expected) <= NEAREST_ACCURACY, "nearest feasible long-edge contact: {q:?}, expected {expected:?}");
                assert!(q.distance(at) >= radius && q.distance(near) <= tol);
                assert!(seg.nearest(q, NEAREST_ACCURACY).distance_sq <= NEAREST_ACCURACY * NEAREST_ACCURACY);
                assert_eq!(c.nearest_with_minimum(near, tol, None), Some(ordinary), "begun drags retain their exact ordinary contact");
                let tight = expected.distance(near) - radius / 32.0;
                assert!(c.nearest_with_minimum(near, tight, Some((at, radius))).is_none(), "minimum travel never expands pointer tolerance");
            }
        }
    }

    #[test]
    fn review_4626304623_line_searches_its_feasible_interior_and_maps_handle_offset() {
        let contours = contour(PathSeg::Line(Line::new((-5.0, 6.0), (10.0, 21.0))));
        let p = Point::new(2.0, 10.0);
        let valid = |q: Point| q.x >= 1.0 && q.y >= 1.0;
        let region = domain(Rect::new(1.0, 1.0, f64::INFINITY, f64::INFINITY), [false; 4]);
        assert!(contours.nearest(p, 4.0).unwrap().distance(Point::new(0.5, 11.5)) < 1e-12, "ordinary nearest remains unchanged");
        let q = contours.nearest_with_domain(p, 4.0, Some(&region), Vec2::ZERO, valid).unwrap();
        assert!(q.distance(Point::new(1.0, 12.0)) < 1e-8, "the permitted point lies inside the ORIGINAL line segment: {q:?}");
        assert!((q.y - q.x - 11.0).abs() < 1e-12 && valid(q));
        let mapped = contour(PathSeg::Line(Line::new((10.0, 0.0), (14.0, 0.0))));
        let region = ContactDomain {
            to_local: Affine::scale(2.0),
            regions: vec![DomainRect { bounds: Rect::new(4.0, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY), open: [false; 4] }],
        };
        let q = mapped.nearest_with_domain(Point::new(10.0, 0.5), 3.0, Some(&region), Vec2::new(10.0, 0.0), |q| q.x >= 12.0).unwrap();
        assert_eq!(q, Point::new(12.0, 0.0), "world contact minus carried offset is mapped into local handle space");
    }

    #[test]
    fn review_4626304623_cubic_domain_clips_original_parameter_intervals() {
        // x=8*t^3, y=t: a genuine cubic with the domain boundary at t=.5.
        let seg = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (0.0, 1.0 / 3.0), (0.0, 2.0 / 3.0), (8.0, 1.0)));
        let contours = contour(seg);
        let region = domain(Rect::new(1.0, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY), [false; 4]);
        let q = contours.nearest_with_domain(Point::new(0.0, 0.5), 2.0, Some(&region), Vec2::ZERO, |q| q.x >= 1.0).unwrap();
        assert!(q.distance(Point::new(1.0, 0.5)) <= NEAREST_ACCURACY);
        assert!((q.x - 8.0 * q.y.powi(3)).abs() < 1e-10, "contact stays on the original cubic, not a domain edge");
    }

    #[test]
    fn review_4626304623_closed_tangent_singleton_is_not_lost() {
        let contours = contour(PathSeg::Quad(QuadBez::new((0.0, -1.0), (1.0, 1.0), (2.0, -1.0))));
        let region = domain(Rect::new(f64::NEG_INFINITY, 0.0, f64::INFINITY, 0.0), [false; 4]);
        let p = Point::new(0.5, 0.25);
        assert!(contours.nearest(p, 1.0).unwrap().y < 0.0, "CONTROL: unrestricted nearest is not the singleton contact");
        assert_eq!(contours.nearest_with_domain(p, 1.0, Some(&region), Vec2::ZERO, |q| q.y == 0.0), Some(Point::new(1.0, 0.0)));
    }

    #[test]
    fn review_4626304623_open_endpoint_stays_open_with_bounded_numeric_contact() {
        let contours = contour(PathSeg::Line(Line::new((0.0, 0.0), (2.0, 0.0))));
        let region = domain(Rect::new(1.0, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY), [true, false, false, false]);
        let q = contours.nearest_with_domain(Point::new(0.0, 0.0), 2.0, Some(&region), Vec2::ZERO, |q| q.x > 1.0).unwrap();
        assert!(q.x > 1.0 && q.x - 1.0 <= NEAREST_ACCURACY && q.y == 0.0, "the open boundary is never closed or moved: {q:?}");
        assert!(
            contours.nearest_with_domain(Point::new(0.0, 0.0), 1.0, Some(&region), Vec2::ZERO, |q| q.x > 1.0).is_none(),
            "an excluded infimum exactly at tolerance is not an eligible contact"
        );
        let p = Point::new(0.99999995, 0.0);
        let ordinary = contours.nearest(p, 1.0).unwrap();
        assert!(ordinary.x < 1.0);
        assert_eq!(
            contours.nearest_with_domain(p, 1.0, Some(&region), Vec2::ZERO, |q| q.x >= 0.9999999),
            Some(ordinary),
            "a callback-accepted ordinary nearest point keeps its exact numeric-collar priority"
        );
    }
}
#[cfg(test)]
mod review_597368_collinear_after {
    use super::*;
    use vectorcraft_geom::kurbo::{CubicBez, QuadBez};

    fn review_597368_contour(seg: PathSeg) -> Contours {
        Contours {
            contours: vec![Contour { bounds: vectorcraft_geom::kurbo::Shape::bounding_box(&seg), segments: vec![seg] }],
            segments: 1,
            exhausted: false,
        }
    }

    #[test]
    fn review_597368_collinear_domain_searches_original_primitives_and_keeps_ordinary_contacts() {
        let region = ContactDomain {
            to_local: Affine::IDENTITY,
            regions: vec![DomainRect { bounds: Rect::new(1.0, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY), open: [false; 4] }],
        };
        let dir = Vec2::new(1.0, 0.0);
        let near = Point::new(0.5, 50.0);
        let valid = |q: Point| q.x >= 1.0;
        for seg in [
            PathSeg::Line(Line::new((-5.0, 50.0), (10.0, 50.0))),
            PathSeg::Quad(QuadBez::new((-5.0, 50.0), (7.0, 50.0), (10.0, 50.0))),
            PathSeg::Cubic(CubicBez::new((-5.0, 50.0), (-4.0, 50.0), (8.0, 50.0), (10.0, 50.0))),
        ] {
            let contours = review_597368_contour(seg);
            assert_eq!(contours.on_line_with(near, dir, near, 4.0, false, valid), Some(Point::new(4.5, 50.0)));
            let q = contours.on_line_in_domain(near, dir, near, 4.0, (&region, Vec2::ZERO), valid).unwrap();
            assert!(q.distance(Point::new(1.0, 50.0)) <= NEAREST_ACCURACY, "near feasible interior beats the accepted far extremum: {q:?}");
            assert!(valid(q) && seg.nearest(q, NEAREST_ACCURACY).distance_sq <= NEAREST_ACCURACY * NEAREST_ACCURACY);
            let accepted = Point::new(2.0, 50.0);
            let old = contours.on_line_with(accepted, dir, accepted, 4.0, false, valid);
            assert_eq!(
                contours.on_line_in_domain(accepted, dir, accepted, 4.0, (&region, Vec2::ZERO), valid),
                old,
                "accepted true nearest stays exact"
            );
            let invalid = ContactDomain { to_local: Affine::new([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]), regions: vec![] };
            assert_eq!(contours.on_line_in_domain(near, dir, near, 4.0, (&invalid, Vec2::ZERO), valid), Some(Point::new(4.5, 50.0)));
        }
        let mapped = review_597368_contour(PathSeg::Line(Line::new((10.0, 20.0), (14.0, 20.0))));
        let mapped_region = ContactDomain {
            to_local: Affine::new([0.0, 2.0, -1.0, 0.0, 0.0, 0.0]),
            regions: vec![DomainRect { bounds: Rect::new(f64::NEG_INFINITY, 4.0, f64::INFINITY, f64::INFINITY), open: [false; 4] }],
        };
        let p = Point::new(10.0, 20.0);
        let q = mapped.on_line_in_domain(p, dir, p, 4.0, (&mapped_region, Vec2::new(10.0, 20.0)), |q| q.x >= 12.0).unwrap();
        assert_eq!(q, Point::new(12.0, 20.0), "world contact minus offset is mapped by the actual affine");
        let crossing = review_597368_contour(PathSeg::Line(Line::new((2.0, 48.0), (2.0, 52.0))));
        assert_eq!(
            crossing.on_line_in_domain(near, dir, near, 4.0, (&region, Vec2::ZERO), valid),
            crossing.on_line_with(near, dir, near, 4.0, false, valid)
        );
        assert_eq!(crossing.on_line_in_domain(near, dir, near, 1.0, (&region, Vec2::ZERO), valid), None, "ordinary exact-distance guard remains");
        let at = Point::new(2.0, 50.0);
        assert_eq!(crossing.on_line_in_domain(at, dir, at, 0.0, (&region, Vec2::ZERO), valid), crossing.on_line_with(at, dir, at, 0.0, false, valid));
        assert_eq!(crossing.on_line_in_domain(at, Vec2::ZERO, at, 4.0, (&region, Vec2::ZERO), valid), None);
    }

    #[test]
    fn review_7909_collinear_minimum_ray_keeps_the_pointer_contact() {
        let contours = review_597368_contour(PathSeg::Line(Line::new((-10.0, 50.0), (20.0, 50.0))));
        let at = Point::new(0.0, 50.0);
        let dir = Vec2::new(1.0, 0.0);
        let near = Point::new(4.0, 50.0);
        let valid = |q: Point| q.distance(at) >= 2.0;
        assert_eq!(
            contours.on_line_with_minimum(at, dir, near, 4.0, (true, Some(2.0)), valid),
            Some(near),
            "the pointer is already on eligible paint; the clipped query midpoint at x=5 must not displace it"
        );
        assert_eq!(
            contours.on_line_with_minimum(at, dir, Point::new(1.0, 50.0), 4.0, (true, Some(2.0)), valid),
            Some(Point::new(2.0, 50.0)),
            "below-floor pointers retain the nearest allowed overlap endpoint"
        );
        assert_eq!(
            contours.on_line_with_minimum(at, dir, near, 4.0, (true, Some(2.0)), |q| q.x == 2.0 || q.x == 8.0),
            Some(Point::new(2.0, 50.0)),
            "overlap endpoints remain eligible when the closest interior sample is rejected"
        );
        assert_eq!(contours.on_line(at, dir, near, 4.0, false), Some(near), "ordinary untrimmed contacts stay exact");
        let crossing = review_597368_contour(PathSeg::Line(Line::new((3.0, 48.0), (3.0, 52.0))));
        assert_eq!(
            crossing.on_line_with_minimum(at, dir, near, 4.0, (true, Some(2.0)), valid),
            Some(Point::new(3.0, 50.0)),
            "ordinary noncollinear intersections keep their exact contact"
        );
    }
}
