//! How far apart two numbers may be and still count as one number.
//!
//! A command that computes a value the art already has gets it back with a rounding error. It compares both with these
//! functions and leaves the art as it is when they are the same.

use craft_geom::{Anchor, Point, Rect};

/// The largest difference that arithmetic leaves between two results for one coordinate, length or angle near `at`.
pub fn rounding(at: f64) -> f64 {
    1e-9 + 64.0 * f64::EPSILON * at.abs()
}

/// Whether `a` and `b` are the same number but for [`rounding`]. A number that is not finite is the same as no other.
pub fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= rounding(a.abs().min(b.abs()))
}

/// Whether `a` and `b` are the same point but for [`rounding`].
pub fn same_point(a: Point, b: Point) -> bool {
    same(a.x, b.x) && same(a.y, b.y)
}

/// Whether each edge of `a` is the same as that of `b` but for [`rounding`].
pub fn same_rect(a: Rect, b: Rect) -> bool {
    same(a.x0, b.x0) && same(a.y0, b.y0) && same(a.x1, b.x1) && same(a.y1, b.y1)
}

/// Whether `a` and `b` are anchors of one kind whose points and handles are the same but for [`rounding`].
pub fn same_anchor(a: &Anchor, b: &Anchor) -> bool {
    a.kind == b.kind && same_point(a.p, b.p) && same_point(a.h_in, b.h_in) && same_point(a.h_out, b.h_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::AnchorKind;

    #[test]
    fn numbers_a_rounding_error_apart_are_the_same_near_zero_and_far_out() {
        for (a, b, want) in [
            (0.0, 0.0, true),
            (0.1 + 0.2, 0.3, true),
            (0.0, 1e-10, true),
            (-1e-10, 1e-10, true),
            (0.0, 1e-8, false),
            (250.0, 250.000_001, false),
            (1e9, 1e9 + 1e-5, true),
            (1e9, 1e9 + 1e-3, false),
            (5.0, -5.0, false),
            (f64::NAN, f64::NAN, false),
            (f64::NAN, 1.0, false),
            (f64::INFINITY, 1.0, false),
        ] {
            assert_eq!((same(a, b), same(b, a)), (want, want), "{a} and {b}");
        }
        let at = Point::new(1.0, 2.0);
        assert_eq!([Point::new(1.0, 2.0 + 1e-12), Point::new(1.0, 2.1), Point::new(1.1, 2.0)].map(|q| same_point(at, q)), [true, false, false]);
    }

    #[test]
    fn rectangles_are_the_same_when_each_of_their_edges_is() {
        let r = Rect::new(1.0, 2.0, 30.0, 40.0);
        let others = [
            (Rect::new(1.0 + 1e-12, 2.0 - 1e-12, 30.0 + 1e-12, 40.0 - 1e-12), true),
            (Rect { x0: 1.1, ..r }, false),
            (Rect { y0: 2.1, ..r }, false),
            (Rect { x1: 30.1, ..r }, false),
            (Rect { y1: 40.1, ..r }, false),
        ];
        for (other, want) in others {
            assert_eq!(same_rect(r, other), want, "{other:?}");
        }
    }

    #[test]
    fn anchors_are_the_same_when_their_kind_and_their_three_points_are() {
        let a = Anchor { p: Point::new(10.0, 20.0), h_in: Point::new(5.0, 20.0), h_out: Point::new(18.0, 20.0), kind: AnchorKind::Smooth };
        let noise = Point::new(10.0 + 1e-12, 20.0);
        for (b, want) in [
            (a, true),
            (Anchor { p: noise, ..a }, true),
            (Anchor { p: Point::new(10.1, 20.0), ..a }, false),
            (Anchor { h_in: Point::new(5.1, 20.0), ..a }, false),
            (Anchor { h_out: Point::new(18.0, 20.1), ..a }, false),
            (Anchor { kind: AnchorKind::Corner, ..a }, false),
        ] {
            assert_eq!(same_anchor(&a, &b), want, "{b:?}");
        }
    }
}
