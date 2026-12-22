//! Editing an anchor's two direction handles together.

use craft_geom::{Anchor, Point};

/// The rounding of [`handle_factor`]'s own arithmetic, as a fraction of the longer of the handle and
/// the line from the anchor to the point given. A smaller change of length counts as none.
const ROUNDING: f64 = 4.0 * f64::EPSILON;

/// `a` with both handles scaled by one factor, each along its own line: the factor that takes the
/// outgoing (`out`) or incoming handle's end to the point of its line nearest `pos`
/// ([`handle_factor`]). None when the handle has no length, the projection is not finite, or a
/// scaled end would not be a finite point.
pub fn scale_handles(a: Anchor, out: bool, pos: Point) -> Option<Anchor> {
    scaled_by(a, handle_factor(a, out, pos)?)
}

/// The factor that takes the end of `a`'s outgoing (`out`) or incoming handle to the point of its
/// line nearest `pos`: 1 when it is already there, and 0 for a `pos` past the anchor, on the other
/// side from the handle. None when the handle has no length or the projection is not finite.
pub fn handle_factor(a: Anchor, out: bool, pos: Point) -> Option<f64> {
    if !(if out { a.has_out() } else { a.has_in() }) {
        return None;
    }
    let v = if out { a.h_out - a.p } else { a.h_in - a.p };
    // `f64::hypot` keeps a long handle from overflowing the square of its length.
    let len = v.x.hypot(v.y);
    let to = pos - a.p;
    let factor = to.dot(v / len) / len;
    if !factor.is_finite() {
        return None;
    }
    let factor = factor.max(0.0);
    let rounding = ROUNDING * (to.x.hypot(to.y) / len).max(1.0);
    Some(if (factor - 1.0).abs() <= rounding { 1.0 } else { factor })
}

/// `a` with both handles `factor` times as long. The anchor stays where it is and keeps its kind, a
/// retracted handle stays retracted, and a factor of 1 gives `a` back as it is. None when an end
/// would not be a finite point.
pub fn scaled_by(a: Anchor, factor: f64) -> Option<Anchor> {
    if factor == 1.0 {
        return Some(a);
    }
    let scaled = Anchor { h_in: a.p + (a.h_in - a.p) * factor, h_out: a.p + (a.h_out - a.p) * factor, ..a };
    (scaled.h_in.is_finite() && scaled.h_out.is_finite()).then_some(scaled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::AnchorKind;

    fn smooth() -> Anchor {
        Anchor { p: Point::new(100.0, 100.0), h_in: Point::new(40.0, 100.0), h_out: Point::new(140.0, 100.0), kind: AnchorKind::Smooth }
    }

    /// #13281's example: handles 40 and 60 long become 50 and 75, from either side, and a pointer
    /// off the handles' line counts by the point of the line nearest it.
    #[test]
    fn both_handles_take_the_factor_of_the_dragged_one() {
        let want = Anchor { h_in: Point::new(25.0, 100.0), h_out: Point::new(150.0, 100.0), ..smooth() };
        for (out, pos) in [(true, Point::new(150.0, 100.0)), (true, Point::new(150.0, 160.0)), (false, Point::new(25.0, 60.0))] {
            let got = scale_handles(smooth(), out, pos).unwrap();
            assert!(got.h_in.distance(want.h_in) < 1e-9 && got.h_out.distance(want.h_out) < 1e-9, "{out} {pos:?}: {got:?}");
            assert_eq!((got.p, got.kind), (want.p, want.kind));
        }
    }

    #[test]
    fn a_corner_scales_each_handle_along_its_own_line() {
        let corner = Anchor { h_in: Point::new(100.0, 40.0), kind: AnchorKind::Corner, ..smooth() };
        let got = scale_handles(corner, true, Point::new(120.0, 100.0)).unwrap();
        assert!(got.h_in.distance(Point::new(100.0, 70.0)) < 1e-9 && got.h_out.distance(Point::new(120.0, 100.0)) < 1e-9, "{got:?}");
        assert_eq!(got.kind, AnchorKind::Corner);
    }

    /// Past the anchor both handles stop at it; neither comes out on the other side.
    #[test]
    fn a_point_past_the_anchor_retracts_both() {
        let got = scale_handles(smooth(), true, Point::new(30.0, 100.0)).unwrap();
        assert_eq!((got.h_in, got.h_out), (smooth().p, smooth().p));
    }

    #[test]
    fn a_retracted_other_handle_stays_retracted() {
        let one = Anchor { h_in: Point::new(100.0, 100.0), kind: AnchorKind::Corner, ..smooth() };
        let got = scale_handles(one, true, Point::new(180.0, 100.0)).unwrap();
        assert_eq!(got.h_in, one.p);
        assert!(got.h_out.distance(Point::new(180.0, 100.0)) < 1e-9);
    }

    /// A handle left where it is along its line keeps the stored ends exactly, off the grid too.
    #[test]
    fn a_handle_already_there_changes_nothing() {
        let v = craft_geom::Vec2::new(12.3, -45.6);
        let p = Point::new(0.1, 0.7);
        let a = Anchor { p, h_in: p - v * 0.37, h_out: p + v, kind: AnchorKind::Smooth };
        assert_eq!(scale_handles(a, true, a.h_out), Some(a));
        assert_eq!(scale_handles(a, true, a.h_out + craft_geom::Vec2::new(45.6, 12.3)), Some(a));
    }

    /// A point far to the side of a short handle's end leaves both handles as they are.
    #[test]
    fn a_point_far_beside_the_end_changes_nothing() {
        let a = Anchor { p: Point::ZERO, h_in: Point::new(-5000.0, -5000.0), h_out: Point::new(1.0, 1.0), kind: AnchorKind::Smooth };
        assert_eq!(scale_handles(a, true, Point::new(-2999.0, 3001.0)), Some(a));
    }

    /// On an infinite canvas a handle can be 900,000,000 pt long, and 0.0004 pt is then about 40 px at
    /// the highest zoom: the edit counts, however small a fraction of the length it is.
    #[test]
    fn a_small_move_of_a_very_long_handle_counts() {
        let a = Anchor { p: Point::ZERO, h_in: Point::new(-450_000_000.0, 0.0), h_out: Point::new(900_000_000.0, 0.0), kind: AnchorKind::Smooth };
        let pos = Point::new(900_000_000.0 + 0.0004, 0.0);
        let got = scale_handles(a, true, pos).unwrap();
        assert!(got.h_out.distance(pos) < 1e-6 && got.h_in.distance(Point::new(-450_000_000.0 - 0.0002, 0.0)) < 1e-6, "{got:?}");
        assert_eq!(scale_handles(a, true, a.h_out), Some(a));
    }

    #[test]
    fn a_handle_without_a_length_or_a_finite_result_is_refused() {
        let one = Anchor { h_in: Point::new(100.0, 100.0), kind: AnchorKind::Corner, ..smooth() };
        assert_eq!(scale_handles(one, false, Point::new(50.0, 100.0)), None);
        assert_eq!(scale_handles(smooth(), true, Point::new(f64::NAN, 100.0)), None);
        assert_eq!(scale_handles(smooth(), true, Point::new(f64::INFINITY, 100.0)), None);
    }
}
