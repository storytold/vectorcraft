//! Clearance between the original and half-turned copies of a cut contour.

use craft_geom::PathData;
use craft_geom::kurbo::{CubicBez, Line, ParamCurve as _, ParamCurveNearest as _, Point, Vec2};

const FLATNESS: f64 = 0.001;
const MAX_EDGES: usize = 2_000;
const CHORD_SEARCH_STEPS: usize = 24;
const TOO_COMPLEX: &str = "the cut contour is too complex to measure its clearance";
const NONFINITE: &str = "choose a nonempty, finite cut contour";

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
        // Reserve a chord for every segment, including duplicates and the closing edge.
        let segment_count = part.segment_count();
        let mut remaining = MAX_EDGES.checked_sub(segment_count).ok_or(TOO_COMPLEX)?;
        let mut anchors = part.anchors.iter().map(|anchor| anchor.p - center);
        let needs_interior =
            anchors.next().is_some_and(|first| anchors.find(|&p| p != first).is_none_or(|second| anchors.all(|p| p == first || p == second)));
        let mut vertices = Vec::new();
        let mut push = |p: Point| {
            let p = p - center;
            if vertices.last() != Some(&p) {
                vertices.push(p);
            }
        };
        let mut curves = false;
        for i in 0..segment_count {
            let curve = part.segment(i);
            if !curve.is_finite() {
                return Err(NONFINITE);
            }
            let line = part.segment_is_line(i);
            curves |= !line;
            if line {
                push(curve.p0);
            } else {
                // Two interior samples preserve a bend even if the midpoint lies on the chord.
                let min_chords = if needs_interior && has_bend(curve) { 3 } else { 1 };
                flatten_curve(curve, min_chords, &mut remaining, &mut push)?;
            }
        }
        if vertices.len() > 1 && vertices.first() == vertices.last() {
            vertices.pop();
        }
        if vertices.len() < 3 || !vertices.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return Err(NONFINITE);
        }
        // Reserve FLATNESS for the possible error on each of the two outlines.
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

/// The rightmost axis translation where these two flattened segments remain within `gap`.
/// The segment difference is a parallelogram, and `outward` finds its farthest reach after
/// growing it by a disk of `gap` radius and intersecting the across-axis origin.
pub(in crate::cmd) fn segment_pair_outward(a0: Point, a1: Point, b0: Point, b1: Point, horizontal: bool, reverse: bool, gap: f64) -> Option<f64> {
    if !gap.is_finite() || gap < 0.0 {
        return None;
    }
    let axis = |point: Point| {
        let along = if horizontal { point.x } else { point.y };
        let across = if horizontal { point.y } else { point.x };
        Vec2::new(if reverse { -along } else { along }, across)
    };
    let (a0, a1, b0, b1) = (axis(a0), axis(a1), axis(b0), axis(b1));
    let corners = [a0 - b0, a1 - b0, a1 - b1, a0 - b1, a0 - b0];
    let endpoint = corners.windows(2).map(|edge| outward(edge[0], edge[1], gap)).fold(f64::NEG_INFINITY, f64::max);
    endpoint.is_finite().then_some(endpoint).or_else(|| (endpoint == f64::NEG_INFINITY).then_some(endpoint))
}

fn has_bend(curve: CubicBez) -> bool {
    let chord = curve.p3 - curve.p0;
    let a = curve.p1 - curve.p0;
    let b = curve.p2 - curve.p0;
    chord.cross(a) != 0.0 || chord.cross(b) != 0.0 || a.cross(b) != 0.0
}

fn flatten_curve(curve: CubicBez, min_chords: usize, remaining: &mut usize, mut push: impl FnMut(Point)) -> Result<(), &'static str> {
    // Each segment already owns one chord. Reserve any required interior samples.
    *remaining = remaining.checked_sub(min_chords - 1).ok_or(TOO_COMPLEX)?;
    let mut start = 0.0;
    for i in 1..=min_chords {
        let end = i as f64 / min_chords as f64;
        while !chord_fits(curve.subsegment(start..end)) {
            // The rest still needs its reserved chord. Charge this additional chord before searching for it.
            *remaining = remaining.checked_sub(1).ok_or(TOO_COMPLEX)?;
            let next = chord_end(curve, start, end);
            if next == start {
                return Err(TOO_COMPLEX);
            }
            push(curve.eval(start));
            start = next;
        }
        push(curve.eval(start));
        start = end;
    }
    Ok(())
}

fn chord_end(curve: CubicBez, start: f64, end: f64) -> f64 {
    // Find a long prefix that fits. Keep only tested endpoints so each chord meets the
    // tolerance even if the bound varies nonmonotonically around a bend.
    let (mut fits, mut fails) = (start, end);
    for _ in 0..CHORD_SEARCH_STEPS {
        let mid = fits.midpoint(fails);
        if chord_fits(curve.subsegment(start..mid)) {
            fits = mid;
        } else {
            fails = mid;
        }
    }
    fits
}

fn chord_fits(curve: CubicBez) -> bool {
    if !curve.is_finite() {
        return false;
    }
    // Distance to a finite segment is convex and catches overshoot past either endpoint.
    // The endpoints have zero distance, and the two interior Bernstein weights sum to
    // 3t(1-t) <= 3/4, which bounds the curve's distance by the larger control distance times 3/4.
    let chord = Line::new(curve.p0, curve.p3);
    let d1 = chord.nearest(curve.p1, FLATNESS).distance_sq;
    let d2 = chord.nearest(curve.p2, FLATNESS).distance_sq;
    d1.is_finite() && d2.is_finite() && 0.75 * d1.max(d2).sqrt() <= FLATNESS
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
    use craft_geom::kurbo::{BezPath, PathSeg};

    #[test]
    fn flattening_counts_duplicate_segments_and_the_closing_edge() {
        let mut points = vec![Point::ZERO; MAX_EDGES - 2];
        points.extend([Point::new(10.0, 0.0), Point::new(0.0, 10.0)]);
        let within = PathData::single(SubPath::polyline(&points, true));
        assert!(Contour::new(&within, Point::ZERO).is_ok());

        points.push(Point::ZERO);
        let over = PathData::single(SubPath::polyline(&points, true));
        assert_eq!(Contour::new(&over, Point::ZERO).err(), Some(TOO_COMPLEX));
    }

    #[test]
    fn flattening_counts_added_chords_against_the_budget() {
        for duplicates in [MAX_EDGES - 4, MAX_EDGES - 3] {
            let mut points = vec![Point::ZERO; duplicates];
            points.extend([Point::new(1.0, 0.0), Point::new(0.0, 1.0)]);
            let mut part = SubPath::polyline(&points, true);
            part.anchors[duplicates - 1].h_out = Point::new(1.0 / 3.0, 0.01);
            part.anchors[duplicates].h_in = Point::new(2.0 / 3.0, 0.01);
            let result = Contour::new(&PathData::single(part), Point::ZERO);
            if duplicates == MAX_EDGES - 4 {
                assert!(result.is_ok());
            } else {
                assert_eq!(result.err(), Some(TOO_COMPLEX));
            }
        }
    }

    fn curved_outline(width: f64, height: f64) -> PathData {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.curve_to((0.0, height), (width, height), (width, 0.0));
        path.line_to((width / 2.0, -10.0));
        path.close_path();
        PathData::from_bezpath(&path)
    }

    #[test]
    fn flattening_rejects_a_finite_curve_that_exceeds_the_edge_budget() {
        let path = curved_outline(100_000.0, 100_000.0);
        assert_eq!(Contour::new(&path, Point::ZERO).err(), Some(TOO_COMPLEX));
        let path = curved_outline(20.0, f64::MAX / 2.0);
        assert_eq!(Contour::new(&path, Point::ZERO).err(), Some(TOO_COMPLEX));
    }

    #[test]
    fn flattening_rejects_nonfinite_control_points() {
        for height in [f64::INFINITY, f64::NAN] {
            let path = curved_outline(20.0, height);
            assert_eq!(Contour::new(&path, Point::ZERO).err(), Some(NONFINITE));
        }
    }

    #[test]
    fn flattening_preserves_excursions_past_chord_ends() {
        for end in [0.0, 10.0] {
            let mut outline = BezPath::new();
            outline.move_to((0.0, 0.0));
            outline.curve_to((100.0, 0.0), (100.0, 0.0), (end, 0.0));
            outline.line_to((10.0, 10.0));
            outline.line_to((0.0, 10.0));
            outline.close_path();
            let path = PathData::from_bezpath(&outline);
            let contour = Contour::new(&path, Point::ZERO).unwrap();
            let curve_midpoint = path.subpaths[0].segment(0).eval(0.5);
            assert!(contour.vertices.iter().any(|p| p.x >= curve_midpoint.x - FLATNESS));
        }
    }

    #[test]
    fn flattening_preserves_bends_between_duplicate_anchors() {
        let mut part = SubPath::polyline(&[Point::ZERO, Point::new(10.0, 0.0), Point::ZERO], true);
        part.anchors[0].h_out = Point::new(3.0, 0.0);
        part.anchors[1].h_in = Point::new(7.0, 0.0);
        let path = PathData::single(part.clone());
        assert_eq!(Contour::new(&path, Point::ZERO).err(), Some(NONFINITE));

        part.anchors[0].h_out.y = 0.0006;
        part.anchors[1].h_in.y = -0.0006;
        let path = PathData::single(part);
        let contour = Contour::new(&path, Point::ZERO).unwrap();
        assert!(contour.vertices.iter().any(|p| p.y > 0.0));
        assert!(contour.vertices.iter().any(|p| p.y < 0.0));
    }

    #[test]
    fn flattened_curve_stays_within_the_clearance_tolerance() {
        let path = curved_outline(20.0, 50.0);
        let contour = Contour::new(&path, Point::ZERO).unwrap();
        let curve = path.subpaths[0].segment(0);
        let curve = PathSeg::Cubic(curve);
        for pair in contour.vertices.windows(2) {
            let midpoint = Point::ZERO + (pair[0] + pair[1]) * 0.5;
            if midpoint.y > 0.0 {
                assert!(curve.nearest(midpoint, 1e-10).distance_sq <= FLATNESS * FLATNESS);
            }
        }
        assert!(contour.vertices.iter().any(|p| p.y > 30.0), "the flattened curve follows the arch");
    }
}
