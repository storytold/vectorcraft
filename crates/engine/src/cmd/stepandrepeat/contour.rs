//! Clearance between the original and half-turned copies of a cut contour.

use craft_geom::PathData;
use craft_geom::kurbo::{ParamCurve as _, PathEl, PathSeg, Point, Vec2, flatten};

const FLATNESS: f64 = 0.001;
const MAX_EDGES: usize = 2_000;

pub(super) struct Contour {
    vertices: Vec<Vec2>,
    tolerance: f64,
}

impl Contour {
    pub fn new(path: &PathData, center: Point) -> Result<Self, &'static str> {
        let [part] = path.subpaths.as_slice() else { return Err("choose one closed cut contour to measure") };
        if !part.closed {
            return Err("choose one closed cut contour to measure");
        }
        let bez = path.to_bezpath();
        let curves = bez.elements().iter().any(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..)));
        let mut vertices = Vec::new();
        let mut overflowed = false;
        for segment in bez.segments() {
            let end = match segment {
                PathSeg::Line(line) => PathEl::LineTo(line.p1),
                PathSeg::Quad(quad) => PathEl::QuadTo(quad.p1, quad.p2),
                PathSeg::Cubic(cubic) => PathEl::CurveTo(cubic.p1, cubic.p2, cubic.p3),
            };
            flatten([PathEl::MoveTo(segment.start()), end], FLATNESS, |el| {
                let (PathEl::MoveTo(p) | PathEl::LineTo(p)) = el else { return };
                let p = p - center;
                if vertices.last() == Some(&p) {
                    return;
                }
                if vertices.len() > MAX_EDGES {
                    overflowed = true;
                    return;
                }
                vertices.push(p);
            });
            if overflowed {
                return Err("the cut contour is too complex to measure its clearance");
            }
        }
        if vertices.first() == vertices.last() {
            vertices.pop();
        }
        if vertices.len() > MAX_EDGES {
            return Err("the cut contour is too complex to measure its clearance");
        }
        if vertices.len() < 3 || !vertices.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return Err("choose a nonempty, finite cut contour");
        }
        // Each flattened contour can deviate from the original by its tolerance.
        Ok(Self { vertices, tolerance: if curves { 2.0 * FLATNESS } else { 0.0 } })
    }

    /// Minimum outward pitch on the chosen axis, with the second contour offset by `across` on the other.
    pub fn pitch(&self, vertical: bool, turns: (bool, bool), across: f64, gap: f64) -> f64 {
        let gap = gap + self.tolerance;
        let map = |p: Vec2, turned: bool| {
            let p = if turned { -p } else { p };
            if vertical { Vec2::new(p.y, p.x) } else { p }
        };
        let edges = |turned, offset: Vec2| {
            let points: Vec<_> = self.vertices.iter().map(|p| map(*p, turned) + offset).collect();
            points.iter().copied().zip(points.iter().copied().cycle().skip(1)).collect::<Vec<_>>()
        };
        let a = edges(turns.0, Vec2::ZERO);
        let b = edges(turns.1, Vec2::new(0.0, across));
        let mut pitch: f64 = 0.0;
        for (a0, a1) in a {
            let (low, high) = (a0.y.min(a1.y) - gap, a0.y.max(a1.y) + gap);
            for &(b0, b1) in &b {
                if b0.y.min(b1.y) > high || b0.y.max(b1.y) < low {
                    continue;
                }
                // The four edges of the difference parallelogram between the two segments.
                // They bound the translations where the two segments can be within `gap` of each other.
                let corners = [a0 - b0, a1 - b0, a1 - b1, a0 - b1, a0 - b0];
                for edge in corners.windows(2) {
                    pitch = pitch.max(outward(edge[0], edge[1], gap));
                }
            }
        }
        pitch
    }
}

/// Furthest positive X on y=0 reached by the segment `a..b` grown by a disk of `gap` radius.
fn outward(a: Vec2, b: Vec2, gap: f64) -> f64 {
    let vec = b - a;
    let radius_at_y = |y: f64| (gap * gap - y * y).max(0.0).sqrt();
    if vec.y == 0.0 {
        return if a.y.abs() <= gap { a.x.max(b.x) + radius_at_y(a.y) } else { f64::NEG_INFINITY };
    }
    let low = (-gap - a.y) / vec.y;
    let high = (gap - a.y) / vec.y;
    let (first, last) = (low.min(high).max(0.0), low.max(high).min(1.0));
    if first > last {
        return f64::NEG_INFINITY;
    }
    let reach = |t: f64| {
        let p = a + vec * t;
        p.x + radius_at_y(p.y)
    };
    let best_y = gap * vec.x * vec.y.signum() / vec.hypot();
    let best = ((best_y - a.y) / vec.y).clamp(first, last);
    reach(first).max(reach(last)).max(reach(best))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::SubPath;

    #[test]
    fn duplicate_points_cannot_hide_a_contours_exceeded_edge_limit() {
        let mut points = vec![Point::ZERO; 4];
        points.extend((1..=MAX_EDGES).map(|i| Point::new(i as f64, (i % 2) as f64)));
        let contour = PathData::single(SubPath::polyline(&points, true));
        assert!(Contour::new(&contour, Point::ZERO).is_err());
    }
}
