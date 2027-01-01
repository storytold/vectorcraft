//! How far apart two numbers may be and still count as one number.
//!
//! A command that computes a value the art already has gets it back with a rounding error. It compares both with these
//! functions and leaves the art as it is when they are the same.

use craft_geom::Point;

/// The largest difference that arithmetic leaves between two results for one coordinate, length or angle near `at`.
pub(super) fn rounding(at: f64) -> f64 {
    1e-9 + 64.0 * f64::EPSILON * at.abs()
}

/// Whether `a` and `b` are the same number but for [`rounding`]. A number that is not finite is the same as no other.
pub(super) fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= rounding(a.abs().min(b.abs()))
}

/// Whether `a` and `b` are the same point but for [`rounding`].
pub(super) fn same_point(a: Point, b: Point) -> bool {
    same(a.x, b.x) && same(a.y, b.y)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
