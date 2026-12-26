//! Bounded resplitting of the two edges beside a mesh point, without adding grid lines.

use super::{CubicBez, GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, ParamCurve, Point, control_polygon, fit_tangents, one_curve};
use craft_geom::kurbo::ParamCurveNearest;

impl GradientMesh {
    /// Slide an interior point along its row (`along_row`) or column towards `target`, keeping
    /// that line within `tolerance` points of its original shape in both directions. The two
    /// neighbouring edges are refitted; colours, other point positions and the grid topology stay intact.
    /// Refuses invalid input, line endpoints, a collapsed edge, a fit outside the bound or work
    /// past the fixed verification budget. A refusal changes nothing.
    pub fn slide_point(&mut self, index: usize, along_row: bool, target: Point, tolerance: f64) -> Option<Point> {
        if !self.is_valid() || !target.is_finite() || !tolerance.is_finite() || !(0.001..=1.0).contains(&tolerance) {
            return None;
        }
        let stride = self.cols as usize + 1;
        let (r, c) = (index / stride, index % stride);
        if index >= self.points.len() || (along_row && (c == 0 || c >= self.cols as usize)) || (!along_row && (r == 0 || r >= self.rows as usize)) {
            return None;
        }
        let (a, b, forward, back, original) = if along_row {
            (index - 1, index + 1, H_RIGHT, H_LEFT, [self.edge_u(r, c - 1), self.edge_u(r, c)])
        } else {
            (index - stride, index + stride, H_DOWN, H_UP, [self.edge_v(r - 1, c), self.edge_v(r, c)])
        };
        if !original.iter().all(finite) {
            return None;
        }
        let nearest = original.map(|edge| edge.nearest(target, 1e-9));
        let segment = usize::from(nearest[1].distance_sq < nearest[0].distance_sq);
        let at = segment as f64 + nearest[segment].t;
        if !(0.001..=1.999).contains(&at) {
            return None;
        }
        let projected = original[segment].eval(nearest[segment].t);
        if projected.distance(self.points[index].p) <= 1e-9 {
            return Some(self.points[index].p);
        }
        let (fitted, certified) = if let Some(curve) = one_curve(&original) {
            let t = curve.nearest(target, 1e-9).t;
            if !(0.001..=0.999).contains(&t) {
                return None;
            }
            ([curve.subsegment(0.0..t), curve.subsegment(t..1.0)], parent_within(&original, curve, tolerance))
        } else {
            ([fit_span(&original, 0.0, at)?, fit_span(&original, at, 2.0)?], false)
        };
        if !fitted.iter().all(finite) || fitted[0].p3.distance(fitted[1].p0) > 1e-9 {
            return None;
        }
        let mut budget = 8192;
        if !certified && (!within(&original, &fitted, tolerance, &mut budget) || !within(&fitted, &original, tolerance, &mut budget)) {
            return None;
        }
        let point = fitted[0].p3;
        self.points[a].handles[forward] = fitted[0].p1 - fitted[0].p0;
        self.points[index].p = point;
        self.points[index].handles[back] = fitted[0].p2 - point;
        self.points[index].handles[forward] = fitted[1].p1 - point;
        self.points[b].handles[back] = fitted[1].p2 - fitted[1].p3;
        Some(point)
    }
}

fn finite(c: &CubicBez) -> bool {
    [c.p0, c.p1, c.p2, c.p3].iter().all(|p| p.is_finite())
}

/// Matching Bézier control points bound every matching point of their curves. If the two
/// original pieces match a partition of the same parent, their union is within this bound of
/// any resplit of that parent, in both directions. This avoids subdividing an unchanged curve
/// merely because it is long or the requested tolerance is small.
fn parent_within(original: &[CubicBez; 2], parent: CubicBez, tolerance: f64) -> bool {
    let (a, b) = ((original[0].p2 - original[0].p3).hypot(), (original[1].p1 - original[1].p0).hypot());
    let t = a / (a + b);
    if !t.is_finite() || !(0.0..1.0).contains(&t) {
        return false;
    }
    original.iter().zip([parent.subsegment(0.0..t), parent.subsegment(t..1.0)]).all(|(a, b)| {
        [a.p0.distance(b.p0), a.p1.distance(b.p1), a.p2.distance(b.p2), a.p3.distance(b.p3)].iter().all(|d| d.is_finite() && *d <= tolerance - 1e-8)
    })
}

fn piece(at: f64) -> (usize, f64) {
    if at < 1.0 { (0, at) } else { (1, at - 1.0) }
}

fn fit_span(curves: &[CubicBez; 2], from: f64, to: f64) -> Option<CubicBez> {
    let (a, t0) = piece(from);
    let (b, t1) = piece(to);
    if a == b {
        return Some(curves[a].subsegment(t0..t1));
    }
    let first = curves[a].subsegment(t0..1.0);
    let last = curves[b].subsegment(0.0..t1);
    let (d0, d1) = (first.p1 - first.p0, last.p2 - last.p3);
    if d0.hypot() <= 1e-12 || d1.hypot() <= 1e-12 {
        return None;
    }
    let samples: Vec<Point> = (1..32)
        .map(|i| {
            let (j, t) = piece(from + (to - from) * i as f64 / 32.0);
            curves[j].eval(t)
        })
        .collect();
    fit_tangents(&samples, (first.p0, d0.normalize()), (last.p3, d1.normalize()))
}

/// Distance to a fixed curve is 1-Lipschitz. Every point of a cubic is at most half its control
/// polygon's length from one of its ends along the curve. Endpoint distance plus that half-length
/// therefore bounds the whole piece, unlike checking a fixed set of samples. Subdivide until the
/// bound passes, or refuse at a fixed depth/budget. The small nearest-solver margin is charged to
/// the tolerance rather than added after accepting a candidate.
fn within(source: &[CubicBez; 2], target: &[CubicBez; 2], tolerance: f64, budget: &mut usize) -> bool {
    let distance = |p: Point| target.iter().map(|c| c.nearest(p, 1e-9).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
    let mut stack: Vec<_> = source.iter().copied().map(|c| (c, 0)).collect();
    while let Some((c, depth)) = stack.pop() {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let ends = distance(c.p0).max(distance(c.p3));
        if !ends.is_finite() || ends > tolerance - 1e-8 {
            return false;
        }
        if ends + control_polygon(&c) * 0.5 <= tolerance - 1e-8 {
            continue;
        }
        if depth == 16 {
            return false;
        }
        stack.push((c.subsegment(0.5..1.0), depth + 1));
        stack.push((c.subsegment(0.0..0.5), depth + 1));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::Color;
    use super::*;

    fn mesh() -> GradientMesh {
        GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 * u, 100.0 * v), &|_, _| Color::WHITE)
    }

    fn row(m: &GradientMesh) -> [CubicBez; 2] {
        [m.edge_u(1, 0), m.edge_u(1, 1)]
    }

    fn set_row(m: &mut GradientMesh, curves: [CubicBez; 2]) {
        let [a, b] = curves;
        let (left, mid, right) = (m.idx(1, 0), m.idx(1, 1), m.idx(1, 2));
        m.points[left].p = a.p0;
        m.points[mid].p = a.p3;
        m.points[right].p = b.p3;
        m.points[left].handles[H_RIGHT] = a.p1 - a.p0;
        m.points[mid].handles[H_LEFT] = a.p2 - a.p3;
        m.points[mid].handles[H_RIGHT] = b.p1 - b.p0;
        m.points[right].handles[H_LEFT] = b.p2 - b.p3;
    }

    #[test]
    fn a_slide_keeps_straight_and_curved_mesh_lines_and_point_paint() {
        let curve = CubicBez::new(Point::new(0.0, 50.0), Point::new(25.0, 20.0), Point::new(75.0, 80.0), Point::new(100.0, 50.0));
        for curved in [false, true] {
            let mut m = mesh();
            if curved {
                set_row(&mut m, [curve.subsegment(0.0..0.5), curve.subsegment(0.5..1.0)]);
            }
            let before = m.clone();
            let old = row(&m);
            let index = m.idx(1, 1);
            let moved = m.slide_point(index, true, Point::new(60.0, 65.0), 0.1).expect("the line permits a bounded slide");
            assert!(moved.distance(before.points[index].p) > 1.0, "the point moved along the line");
            assert_eq!(m.points[index].color, before.points[index].color);
            assert_eq!(m.points[index].opacity, before.points[index].opacity);
            assert_eq!(m.points.len(), before.points.len(), "sliding does not add grid points");
            let after = row(&m);
            for (source, target) in [(&old, &after), (&after, &old)] {
                for c in source {
                    for k in 0..=128 {
                        let p = c.eval(k as f64 / 128.0);
                        let d = target.iter().map(|c| c.nearest(p, 1e-9).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
                        assert!(d <= 0.1, "both directions stay within the promised bound: {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_noncoalescible_line_is_fitted_or_refused_without_straightening_it() {
        let mut m = mesh();
        let mut curves = row(&m);
        curves[0].p1.y -= 0.2;
        set_row(&mut m, curves);
        assert!(one_curve(&curves).is_none(), "the regression takes the general fitter path");
        let index = m.idx(1, 1);
        assert!(m.slide_point(index, true, Point::new(52.0, 50.0), 0.1).is_some(), "a small general-curve slide fits");
        let before = m.clone();
        assert!(m.slide_point(index, true, Point::new(f64::NAN, 0.0), 0.1).is_none());
        assert_eq!(m, before, "a refused request leaves all mesh data intact");
        assert!(m.slide_point(0, true, Point::new(10.0, 0.0), 0.1).is_none(), "a line endpoint cannot be slid internally");
        assert_eq!(m, before);
        let mut budget = 0;
        assert!(!within(&curves, &curves, 0.1, &mut budget), "verification has an explicit work bound");
    }

    #[test]
    fn a_slide_refuses_a_corner_it_cannot_refit_within_the_bound_atomically() {
        let mut m = mesh();
        let line = |a: Point, b: Point| CubicBez::new(a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b);
        set_row(&mut m, [line(Point::new(0.0, 50.0), Point::new(50.0, 50.0)), line(Point::new(50.0, 50.0), Point::new(50.0, 0.0))]);
        let before = m.clone();
        let index = m.idx(1, 1);
        assert!(m.slide_point(index, true, Point::new(50.0, 20.0), 0.001).is_none(), "a sharp old knot cannot be erased as a smooth fit");
        assert_eq!(m, before, "a fidelity refusal does not touch neighboring handles or the point");
        assert_eq!(m.slide_point(index, true, before.points[index].p, 0.1), Some(before.points[index].p));
        assert_eq!(m, before, "targeting the existing point is a true no-op");
    }

    #[test]
    fn a_column_slide_keeps_its_line_and_a_long_exact_line_supports_small_tolerance() {
        let mut m = mesh();
        let before = m.clone();
        let index = m.idx(1, 1);
        let p = m.slide_point(index, false, Point::new(60.0, 70.0), 0.001).expect("an exact column slide stays within a small bound");
        assert!((p.x - 50.0).abs() < 1e-9 && p.y > 60.0, "the point follows the column, not the pointer's x");
        assert_eq!(m.points[index].color, before.points[index].color);
        assert_eq!(m.points.len(), before.points.len());
        let mut long = mesh();
        assert!(!long.points.is_empty(), "the fixture has geometry to scale");
        for point in &mut long.points {
            point.p.x *= 1000.0;
            for h in &mut point.handles {
                h.x *= 1000.0;
            }
        }
        assert!(
            long.slide_point(index, true, Point::new(60_000.0, 55.0), 0.001).is_some(),
            "a control-point certificate avoids work proportional to a straight line's length"
        );
    }
}
