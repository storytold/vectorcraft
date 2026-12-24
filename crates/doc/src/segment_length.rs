//! Lengths along single path segments, for geometry that may hold any coordinates.
//!
//! kurbo's measurements need coordinates of a moderate size. Its search for the point at a length
//! doubles a step count in 64 bits, and never ends (or panics, in a debug build) once a segment is
//! about 2^64 times longer than the accuracy asked for. Where the squares of the coordinates
//! overflow, measuring one cubic takes about two million steps. A live effect can make such
//! geometry from ordinary art: Free Distort takes any finite corner. So a segment that is too large
//! is measured on a smaller copy of itself, whose parameters are the same.

use craft_geom::path::measured_arclen;
use kurbo::{Affine, ParamCurveArclen, PathSeg};

/// The largest x or y, in size, of a segment's control points for which the segment is measured as
/// it is. Document coordinates are far inside it, and [`measured_arclen`] measures this far.
const MEASURE_LIMIT: f64 = 1e9;

/// The finest accuracy asked of kurbo, as a share of the length measured.
const FINEST: f64 = 1e-14;

/// `seg`, or a copy scaled down when a coordinate is past [`MEASURE_LIMIT`], and the copy's scale.
/// `None` for a segment with a coordinate that is not finite.
fn within_limit(seg: &PathSeg) -> Option<(PathSeg, f64)> {
    let far = match seg {
        PathSeg::Line(l) => [l.p0, l.p1, l.p1, l.p1],
        PathSeg::Quad(q) => [q.p0, q.p1, q.p2, q.p2],
        PathSeg::Cubic(c) => [c.p0, c.p1, c.p2, c.p3],
    }
    .iter()
    .fold(0.0, |far: f64, p| if p.is_finite() { far.max(p.x.abs()).max(p.y.abs()) } else { f64::INFINITY });
    if far <= MEASURE_LIMIT {
        return Some((*seg, 1.0));
    }
    // A power of two scales a coordinate and a length without rounding them. It is taken for half
    // the limit, so that rounding the logarithm cannot put the copy past it.
    let scale = 2.0f64.powi((MEASURE_LIMIT / 2.0 / far).log2().floor() as i32);
    far.is_finite().then(|| (Affine::scale(scale) * *seg, scale))
}

/// The length of `seg` to `accuracy`, or on a segment with a coordinate past 1e9 to about 4e-14 of
/// that coordinate where that is coarser. A length past the largest number is that number. A
/// segment with a coordinate that is not finite has length 0.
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
