//! Lengths and points along single path segments, for geometry that may hold any coordinates.
//!
//! kurbo's measurements need coordinates of a moderate size. Its search for the point at a length
//! doubles a step count in 64 bits, and never ends (or panics, in a debug build) once a segment is
//! about 2^64 times longer than the accuracy asked for. Where the squares of the coordinates
//! overflow, measuring one cubic takes about two million steps. A live effect can make such
//! geometry from ordinary art: Free Distort takes any finite corner. So a segment that is too large
//! is measured on a smaller copy of itself, whose parameters are the same.

use std::ops::Range;

use craft_geom::bez::{CORNER_COS, tangent, unit};
use craft_geom::path::measured_arclen;
use kurbo::{Affine, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathSeg, Point, Vec2};

/// The largest x or y, in size, of a segment's control points for which the segment is measured as
/// it is. Document coordinates are far inside it, and [`measured_arclen`] measures this far.
const MEASURE_LIMIT: f64 = 1e9;

/// The finest accuracy asked of kurbo, as a share of the length measured.
const FINEST: f64 = 1e-14;

/// The largest coordinate, in size, that points and directions are worked out from as it is. The
/// square of a few times this is still a number.
const SQUARE_LIMIT: f64 = 1e150;

/// The control points of `seg`, the last one repeated for a line or a quadratic segment.
fn control_points(seg: &PathSeg) -> [Point; 4] {
    match seg {
        PathSeg::Line(l) => [l.p0, l.p1, l.p1, l.p1],
        PathSeg::Quad(q) => [q.p0, q.p1, q.p2, q.p2],
        PathSeg::Cubic(c) => [c.p0, c.p1, c.p2, c.p3],
    }
}

/// The largest x or y, in size, of `points`; infinity when one is not finite.
fn farthest(points: [Point; 4]) -> f64 {
    points.iter().fold(0.0, |far: f64, p| if p.is_finite() { far.max(p.x.abs()).max(p.y.abs()) } else { f64::INFINITY })
}

/// The power of two that brings `far` below [`MEASURE_LIMIT`]. It scales a coordinate and a length
/// without rounding them. It is taken for half the limit, so that rounding the logarithm cannot put
/// the copy past it.
fn scale_down(far: f64) -> f64 {
    2.0f64.powi((MEASURE_LIMIT / 2.0 / far).log2().floor() as i32)
}

/// The scale at which geometry whose largest coordinate is `far` is worked out: 1, or a power of
/// two that brings it near when the squares of its coordinates pass the largest number.
pub fn working_scale(far: f64) -> f64 {
    if far.is_finite() && far > SQUARE_LIMIT { scale_down(far) } else { 1.0 }
}

/// [`working_scale`] for `seg`.
fn segment_scale(seg: &PathSeg) -> f64 {
    working_scale(farthest(control_points(seg)))
}

/// The map from `points` to a copy of them near the origin, and the copy's scale, when a coordinate
/// is past `limit`; otherwise no change and 1. The copy starts at the origin and is scaled down only
/// as far as the distances between the points need, so a short segment far out keeps its size.
fn near_map(points: [Point; 4], limit: f64) -> (Affine, f64) {
    let far = farthest(points);
    if far <= limit || !far.is_finite() {
        return (Affine::IDENTITY, 1.0);
    }
    let scale = scale_down(far);
    let [start, ..] = points;
    let reach = farthest(points.map(|p| Point::new(p.x * scale - start.x * scale, p.y * scale - start.y * scale)));
    let scale = if reach / scale <= limit { 1.0 } else { scale * scale_down(reach) };
    (Affine::new([scale, 0.0, 0.0, scale, -scale * start.x, -scale * start.y]), scale)
}

/// The map from `points` to a copy whose distances can be squared, and the copy's scale. Read a
/// distance on the copy with [`full_size`] before comparing it with one in points.
pub fn near_copy(points: [Point; 4]) -> (Affine, f64) {
    near_map(points, SQUARE_LIMIT)
}

/// `v`, worked out on a copy at `scale`, at the size of the original, or as it is where that passes
/// the largest number.
pub fn full_size(v: Vec2, scale: f64) -> Vec2 {
    let full = v * (1.0 / scale);
    if full.is_finite() { full } else { v }
}

/// The point at parameter `t` of `seg`, also where kurbo's sums pass the largest number.
pub fn segment_point(seg: &PathSeg, t: f64) -> Point {
    let scale = segment_scale(seg);
    if scale == 1.0 { seg.eval(t) } else { Affine::scale(1.0 / scale) * (Affine::scale(scale) * *seg).eval(t) }
}

/// The part of `seg` between two parameters, also where kurbo's sums pass the largest number.
pub fn segment_part(seg: &PathSeg, range: Range<f64>) -> PathSeg {
    let scale = segment_scale(seg);
    if scale == 1.0 { seg.subsegment(range) } else { Affine::scale(1.0 / scale) * (Affine::scale(scale) * *seg).subsegment(range) }
}

/// The unit direction of `seg` at parameter `t`, also where squares pass the largest number. It is
/// [`tangent`], which takes a derivative or handle of 1e-9 or less for none. On a scaled copy those
/// are compared at the size of `seg`, so a short handle on a very long curve still counts.
pub fn segment_tangent(seg: &PathSeg, t: f64) -> Vec2 {
    let scale = segment_scale(seg);
    if scale == 1.0 {
        return tangent(seg, t);
    }
    let candidates = match Affine::scale(scale) * *seg {
        PathSeg::Line(l) => [l.p1 - l.p0; 3],
        PathSeg::Quad(q) => [q.deriv().eval(t).to_vec2(), q.p2 - q.p0, q.p2 - q.p0],
        PathSeg::Cubic(c) if t < 0.5 => [c.deriv().eval(t).to_vec2(), c.p2 - c.p0, c.p3 - c.p0],
        PathSeg::Cubic(c) => [c.deriv().eval(t).to_vec2(), c.p3 - c.p1, c.p3 - c.p0],
    };
    direction(candidates.map(|v| full_size(v, scale)).into_iter().find(|v| v.hypot() > 1e-9).unwrap_or_default())
}

/// Do segments `a` and `b` (`b` following `a`) meet at a corner? [`craft_geom::bez::kink`] for
/// segments of any size.
pub fn segment_kink(a: &PathSeg, b: &PathSeg) -> bool {
    segment_tangent(a, 1.0).dot(segment_tangent(b, 0.0)) < CORNER_COS
}

/// `v` normalized, or +x when it has no length, also where its square passes the largest number.
pub fn direction(v: Vec2) -> Vec2 {
    unit(v * working_scale(v.x.abs().max(v.y.abs())))
}

/// `seg`, or a copy near the origin when a coordinate is past [`MEASURE_LIMIT`], and the copy's
/// scale. `None` for a segment with a coordinate that is not finite.
fn within_limit(seg: &PathSeg) -> Option<(PathSeg, f64)> {
    let points = control_points(seg);
    let (map, scale) = near_map(points, MEASURE_LIMIT);
    farthest(points).is_finite().then(|| (map * *seg, scale))
}

/// The length of `seg` to `accuracy`, or on a segment that reaches more than 1e9 pt from its start
/// to about 4e-14 of that distance where that is coarser. A length past the largest number is that
/// number. A segment with a coordinate that is not finite has length 0.
pub fn segment_length(seg: &PathSeg, accuracy: f64) -> f64 {
    match within_limit(seg) {
        Some((seg, 1.0)) => measured_arclen(&seg, accuracy),
        Some((near, scale)) => (measured_arclen(&near, (accuracy * scale).max(MEASURE_LIMIT * FINEST)) / scale).min(f64::MAX),
        None => 0.0,
    }
}

/// The curve parameter, from 0 to 1, at arc length `s` along `seg`, whose [`segment_length`] is
/// `len`. A `len` of the largest number stands for the whole of a segment that may be longer, so
/// `s` is then taken as its share of `len`: half of `len` is halfway along, and `len` is the end.
pub fn segment_param(seg: &PathSeg, len: f64, s: f64, accuracy: f64) -> f64 {
    if s <= 0.0 {
        return 0.0;
    }
    if s >= len {
        return 1.0;
    }
    if let PathSeg::Line(_) = seg {
        return s / len;
    }
    let Some((near, scale)) = within_limit(seg) else { return 0.0 };
    let accuracy = accuracy.max(len * FINEST) * scale;
    let s = if len < f64::MAX { s * scale } else { s / len * measured_arclen(&near, accuracy) };
    near.inv_arclen(s, accuracy).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{CubicBez, Line, QuadBez};

    /// A curve about 372 pt long at scale 1, whose parameter is not its share of the length.
    fn curve(scale: f64) -> PathSeg {
        Affine::scale(scale) * PathSeg::Cubic(CubicBez::new((0.0, 0.0), (10.0, 40.0), (100.0, 200.0), (300.0, 0.0)))
    }

    #[test]
    fn a_segment_within_the_limit_is_measured_as_kurbo_measures_it() {
        let c = curve(1.0);
        let len = segment_length(&c, 1e-6);
        assert_eq!(len, c.arclen(1e-6));
        assert_eq!(segment_param(&c, len, len * 0.25, 1e-6), c.inv_arclen(len * 0.25, 1e-6));
        assert_eq!((segment_param(&c, len, 0.0, 1e-6), segment_param(&c, len, len, 1e-6)), (0.0, 1.0));
    }

    /// kurbo's own search does not end on these: they are more than 2^64 times longer than 1e-6.
    #[test]
    fn a_far_segment_is_measured_as_its_small_copy() {
        let near = curve(1.0);
        let near_len = near.arclen(1e-9);
        for scale in [1e14, 1e200, 1e305] {
            let far = curve(scale);
            let len = segment_length(&far, 1e-6);
            assert!((len / scale - near_len).abs() < 1e-8, "{scale:e}: {len:e}");
            for share in [0.1, 0.5, 0.9] {
                let (t, want) = (segment_param(&far, len, len * share, 1e-6), near.inv_arclen(near_len * share, 1e-9));
                assert!((t - want).abs() < 1e-9, "{scale:e} at {share}: {t}, not {want}");
            }
        }
    }

    #[test]
    fn a_far_line_is_measured_end_to_end() {
        let line = PathSeg::Line(Line::new((0.0, 0.0), (3e200, 4e200)));
        let len = segment_length(&line, 1e-6);
        assert!((len / 5e200 - 1.0).abs() < 1e-12, "{len:e}");
        assert_eq!(segment_param(&line, len, len * 0.5, 1e-6), 0.5);
        // Scaling it down and its length back up rounds nothing.
        for x in [1.062e9, 2.124e9, 4.21e9, 7e300] {
            assert_eq!(segment_length(&PathSeg::Line(Line::new((0.0, 0.0), (x, 0.0))), 1e-6), x);
        }
        let past = PathSeg::Line(Line::new((-1.5e308, 0.0), (1.5e308, 0.0)));
        assert_eq!(segment_length(&past, 1e-6), f64::MAX);
    }

    /// Lines and curves whose length is past the largest number are divided alike, by the share of
    /// the length, up to their ends.
    #[test]
    fn a_segment_longer_than_the_largest_number_is_divided_by_share() {
        let uneven = |scale: f64| Affine::scale(scale) * PathSeg::Cubic(CubicBez::new((-1.5, 0.0), (-1.2, 0.0), (-0.9, 0.0), (1.5, 0.0)));
        let line = PathSeg::Line(Line::new((-1.5e308, 0.0), (1.5e308, 0.0)));
        let (near, far) = (uneven(1.0), uneven(1e308));
        let len = segment_length(&far, 1e-6);
        assert_eq!((len, segment_length(&line, 1e-6)), (f64::MAX, f64::MAX));
        for share in [0.25, 0.5, 0.9] {
            let t = segment_param(&line, len, len * share, 1e-6);
            assert!((t - share).abs() < 1e-12, "line at {share}: {t}");
            // The curve runs 3 units to the right without turning back.
            let (t, want) = (segment_param(&far, len, len * share, 1e-6), near.inv_arclen(3.0 * share, 1e-12));
            assert!((t - want).abs() < 1e-9, "curve at {share}: {t}, not {want}");
        }
        assert_eq!((segment_param(&line, len, len, 1e-6), segment_param(&far, len, len, 1e-6)), (1.0, 1.0));
    }

    /// kurbo's squares overflow at both sizes, and its sums at the larger one too.
    #[test]
    fn a_point_on_a_far_segment_is_the_one_on_a_small_copy() {
        let curve = |scale: f64| Affine::scale(scale) * PathSeg::Cubic(CubicBez::new((-1.5, 0.0), (-1.5, 1.0), (1.5, -1.0), (1.5, 0.5)));
        let near = curve(1.0);
        for scale in [1e200, 1e308] {
            let far = curve(scale);
            let same = |a: Point, b: Point| (a.x / scale - b.x).abs() < 1e-12 && (a.y / scale - b.y).abs() < 1e-12;
            for t in [0.0, 0.25, 0.5, 1.0] {
                let (p, want) = (segment_point(&far, t), near.eval(t));
                assert!(same(p, want), "{scale:e} at {t}: {p:?}, not {want:?}");
                let (d, want) = (segment_tangent(&far, t), tangent(&near, t));
                assert!((d - want).hypot() < 1e-12, "{scale:e} at {t}: {d:?}, not {want:?}");
                assert_eq!((segment_point(&near, t), segment_tangent(&near, t)), (near.eval(t), want));
            }
            let (PathSeg::Cubic(part), PathSeg::Cubic(want)) = (segment_part(&far, 0.25..0.75), near.subsegment(0.25..0.75)) else {
                panic!("a part of a cubic is a cubic")
            };
            assert!(same(part.p0, want.p0) && same(part.p1, want.p1) && same(part.p2, want.p2) && same(part.p3, want.p3), "{part:?}, not {want:?}");
        }
    }

    #[test]
    fn far_segments_meet_at_a_corner_only_where_they_turn() {
        for scale in [1.0, 1e200, 1e308] {
            let line = |a: (f64, f64), b: (f64, f64)| Affine::scale(scale) * PathSeg::Line(Line::new(a, b));
            let first = line((-1.5, 0.0), (0.5, 0.0));
            assert!(!segment_kink(&first, &line((0.5, 0.0), (1.5, 0.0))), "{scale:e}: straight on");
            assert!(segment_kink(&first, &line((0.5, 0.0), (0.5, 1.5))), "{scale:e}: a right angle");
            let d = direction(Vec2::new(3.0 / 5.0, 4.0 / 5.0) * scale);
            assert!((d - Vec2::new(0.6, 0.8)).hypot() < 1e-12, "{scale:e}: {d:?}");
        }
    }

    /// A segment 100 pt long is measured and points the same way wherever it is.
    #[test]
    fn a_short_segment_far_out_keeps_its_length_and_direction() {
        for x in [0.0, 1e10, 1e151, 1e200, 1.5e308] {
            let line = |a: f64, b: f64| PathSeg::Line(Line::new((x, a), (x, b)));
            let quad = PathSeg::Quad(QuadBez::new((x, 0.0), (x, 50.0), (x, 100.0)));
            let retracted = PathSeg::Cubic(CubicBez::new((x, 0.0), (x, 0.0), (x, 100.0), (x, 100.0)));
            for seg in [line(0.0, 100.0), quad, retracted] {
                let len = segment_length(&seg, 1e-6);
                assert!((len - 100.0).abs() < 1e-5, "{seg:?}: {len}");
                let middle = segment_param(&seg, len, len / 2.0, 1e-6);
                assert!((middle - 0.5).abs() < 1e-6, "{seg:?}: {middle}");
                for t in [0.0, 0.5, 1.0] {
                    let d = segment_tangent(&seg, t);
                    assert!((d - Vec2::new(0.0, 1.0)).hypot() < 1e-12, "{seg:?} at {t}: {d:?}");
                }
            }
            assert!(!segment_kink(&line(0.0, 10.0), &line(10.0, 15.0)), "{x:e}: straight on");
            assert!(segment_kink(&line(0.0, 10.0), &line(10.0, -5.0)), "{x:e}: turned back");
        }
    }

    /// The handle at the end of a curve gives its direction there, however far the curve goes. One
    /// too short to have a direction is passed over for the next control point, as on any curve.
    #[test]
    fn a_short_handle_on_a_far_curve_gives_its_direction() {
        for far in [1e6, 1e200, 1.5e308] {
            let curve = |handle: f64| CubicBez::new((0.0, 0.0), (0.0, handle), (far, far), (far, far));
            for (handle, want) in [(100.0, Vec2::new(0.0, 1.0)), (1e-10, Vec2::new(0.5f64.sqrt(), 0.5f64.sqrt()))] {
                let c = curve(handle);
                let back = CubicBez::new(c.p3, c.p2, c.p1, c.p0);
                let (start, end) = (segment_tangent(&PathSeg::Cubic(c), 0.0), segment_tangent(&PathSeg::Cubic(back), 1.0));
                assert!((start - want).hypot() < 1e-9, "{far:e}, {handle}: {start:?}");
                assert!((end + want).hypot() < 1e-9, "{far:e}, {handle}: {end:?}");
            }
        }
    }

    #[test]
    fn a_segment_that_cannot_be_measured_has_no_length() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let c = PathSeg::Cubic(CubicBez::new((0.0, 0.0), (bad, 1.0), (2.0, 3.0), (4.0, 0.0)));
            assert_eq!(segment_length(&c, 1e-6), 0.0, "{bad}");
        }
        let point = PathSeg::Quad(QuadBez::new((5.0, 5.0), (5.0, 5.0), (5.0, 5.0)));
        assert_eq!(segment_length(&point, 1e-6), 0.0);
    }
}
