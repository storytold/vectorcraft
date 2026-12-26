//! Editing an anchor's two direction handles together.

use craft_geom::{Anchor, Point, Vec2};

/// `a` with both handles scaled along their own lines by the outgoing (`out`) or incoming
/// handle's projection factor from [`handle_factor`]. None when the handle is retracted, the
/// projection is not finite, or a scaled end would not be a finite point.
pub fn scale_handles(a: Anchor, out: bool, pos: Point) -> Option<Anchor> {
    scaled_by(a, handle_factor(a, out, pos)?)
}

/// The factor that takes the end of `a`'s outgoing (`out`) or incoming handle to the point of its
/// line nearest `pos`. The factor is 0 when the projection is at or past the anchor.
/// A positive factor becomes 1 if the projected move is within the input rounding allowance,
/// capped at 1e-9 times the handle length.
/// Returns `None` if the handle is retracted or the projection factor is not finite.
pub fn handle_factor(a: Anchor, out: bool, pos: Point) -> Option<f64> {
    if !(if out { a.has_out() } else { a.has_in() }) {
        return None;
    }
    let end = if out { a.h_out } else { a.h_in };
    let v = end - a.p;
    let ((dx, rx), (dy, ry)) = (difference(pos.x, end.x), difference(pos.y, end.y));
    let dot = compensated_dot(Vec2::new(dx, dy), v) + compensated_dot(Vec2::new(rx, ry), v);
    let factor = 1.0 + dot / compensated_dot(v, v);
    if !factor.is_finite() {
        return None;
    }
    if factor <= 0.0 {
        return Some(0.0);
    }
    let len = v.x.hypot(v.y);
    let line = v / len;
    let input_size = line.x.abs() * (pos.x.abs() + end.x.abs()) + line.y.abs() * (pos.y.abs() + end.y.abs());
    let tolerance = (f64::EPSILON * input_size).min(1e-9 * len);
    Some(if (dot / len).abs() <= tolerance { 1.0 } else { factor })
}

/// `a - b` and what its rounding lost: the two add up to the exact difference.
fn difference(a: f64, b: f64) -> (f64, f64) {
    let d = a - b;
    let t = d - a;
    (d, (a - (d - t)) - (b + t))
}

/// The dot product of `a` and `b` with the rounding of its first product added back, so two large
/// products that cancel keep their small difference.
fn compensated_dot(a: Vec2, b: Vec2) -> f64 {
    let w = a.y * b.y;
    let e = a.y.mul_add(b.y, -w);
    let f = a.x.mul_add(b.x, w);
    f + e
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

        let p = Point::new(0.0, 0.0);
        let a = Anchor { p, h_in: Point::new(-1.0, -1.0), h_out: Point::new(1e-7, 1e-7), kind: AnchorKind::Smooth };
        let got = scale_handles(a, true, Point::new(1e8, -100000000.0000001)).unwrap();
        assert_eq!((got.h_in, got.h_out), (p, p));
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

    /// Small moves still change long handles and short handles far from the origin.
    /// A target far across a short handle's line can still shorten it.
    #[test]
    fn a_small_move_far_from_the_origin_is_not_dropped() {
        let p = Point::new(0.0, 0.0);
        let a = Anchor { p, h_in: p, h_out: Point::new(9e8, 0.0), kind: AnchorKind::Corner };
        let to = Point::new(9e8 + 0.0004, 0.0);
        let got = scale_handles(a, true, to).unwrap();
        assert!(got.h_out.x > a.h_out.x && got.h_out.distance(to) < 1e-6, "{got:?}");

        let h = 2.0_f64.powi(-22);
        let far = 2.0_f64.powi(27);
        let a = Anchor { p, h_in: p, h_out: Point::new(h, h), kind: AnchorKind::Corner };
        let factor = handle_factor(a, true, Point::new(far, -far + h)).unwrap();
        assert_eq!(factor, 0.5);

        let p = Point::new(0.0, 9e8);
        let a = Anchor { p, h_in: Point::new(-1000.0, 9e8), h_out: Point::new(0.001, 9e8), kind: AnchorKind::Smooth };
        let got = scale_handles(a, true, Point::new(0.001001, 9e8)).unwrap();
        assert!((got.h_in.x + 1001.0).abs() < 1e-6, "{got:?}");

        // A handle of a few representable steps: taken to its anchor, it retracts with the other.
        let p = Point::new(9e8, 0.0);
        let a = Anchor { p, h_in: Point::new(9e8 - 1000.0, 0.0), h_out: Point::new(9e8 + 1e-6, 0.0), kind: AnchorKind::Smooth };
        let got = scale_handles(a, true, p).unwrap();
        assert_eq!((got.h_in, got.h_out), (p, p));
    }

    /// A point far to the side of a short handle's end leaves both handles as they are.
    #[test]
    fn a_point_far_beside_the_end_changes_nothing() {
        let a = Anchor { p: Point::ZERO, h_in: Point::new(-5000.0, -5000.0), h_out: Point::new(1.0, 1.0), kind: AnchorKind::Smooth };
        assert_eq!(scale_handles(a, true, Point::new(-2999.0, 3001.0)), Some(a));

        let h = 2.0_f64.powi(-19);
        let end = Point::new(3.0 * h, 4.0 * h);
        let a = Anchor { h_in: Point::new(-3000.0, -4000.0), h_out: end, ..a };
        assert_eq!(scale_handles(a, true, end + Vec2::new(-400.0, 300.0)), Some(a));

        // The end is too small to change the point's coordinates when it is subtracted from them.
        let (e, h, far) = (2.0_f64.powi(-26), 2.0_f64.powi(-20), 2.0_f64.powi(27));
        let end = Point::new(4.0 * e, -3.0 * e);
        let a = Anchor { p: end - Vec2::new(3.0 * h, 4.0 * h), h_out: end, ..a };
        assert_eq!(scale_handles(a, true, Point::new(4.0 * far, -3.0 * far)), Some(a));
    }

    /// Distance across the handle's line hides neither a small change along it nor a retraction.
    #[test]
    fn a_point_far_across_the_line_still_scales_and_retracts() {
        let a = Anchor { p: Point::ZERO, h_in: Point::new(-1e8, 0.0), h_out: Point::new(1.0, 0.0), kind: AnchorKind::Smooth };
        let got = scale_handles(a, true, Point::new(1.0000001, 1e9)).unwrap();
        assert!((got.h_in.x + 1e8 + 10.0).abs() < 1e-6, "{got:?}");

        let a = Anchor { p: Point::ZERO, h_in: Point::new(-100.0, 0.0), h_out: Point::new(1e-7, 0.0), kind: AnchorKind::Smooth };
        let got = scale_handles(a, true, Point::new(-1e-7, 1e9)).unwrap();
        assert_eq!((got.h_in, got.h_out), (Point::ZERO, Point::ZERO));

        // Straight across from the anchor.
        let a = Anchor { p: Point::ZERO, h_in: Point::new(-1000.0, -1000.0), h_out: Point::new(2e-7, 2e-7), kind: AnchorKind::Smooth };
        let got = scale_handles(a, true, Point::new(1e8, -1e8)).unwrap();
        assert!(got.h_in.distance(a.p) < 1e-9 && got.h_out.distance(a.p) < 1e-9, "{got:?}");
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
