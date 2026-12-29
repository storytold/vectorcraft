//! The steps of a rotation drag: Shift's (Smart Guides › Shift Step While Rotating) and the angle ticks' (Smart Guides ›
//! Angle Tick Step), in degrees.
//!
//! A drag counts its steps from where it began, both ways, up to half a turn. A step that does not divide a full turn
//! leaves a wider or a narrower gap opposite the start, and the turns either side of it mirror each other: steps of 50°
//! are at 0°, ±50°, ±100° and ±150°.

use std::ops::RangeInclusive;

/// The least step a preference takes, in degrees.
pub const MIN: f64 = 1.0;

/// The greatest step a preference takes, in degrees: one step is then half a turn.
pub const MAX: f64 = 180.0;

/// The steps a preference takes, in degrees.
pub const RANGE: RangeInclusive<f64> = MIN..=MAX;

/// Shift's step when none is set.
pub const DEFAULT_SHIFT: f64 = 45.0;

/// The angle ticks' step when none is set.
pub const DEFAULT_TICK: f64 = crate::angle_ticks::TICK_DEG as f64;

/// The tolerance in degrees for a step that ends at half a turn.
const SLACK: f64 = 1e-9;

/// `step` when it is in [`RANGE`], else `default`: a hand-edited preferences file can hold any number.
pub fn valid_or(step: f64, default: f64) -> f64 {
    if RANGE.contains(&step) { step } else { default }
}

/// The number of whole steps in half a turn.
fn in_half_turn(step: f64) -> f64 {
    let count = 180.0 / step;
    let upper = count.ceil();
    if upper * step <= 180.0 + SLACK { upper } else { count.floor() }
}

/// The step nearest the turn `deg` (degrees). A turn past half a turn counts from its nearest whole turn, so a drag
/// lands on the same steps whichever way round it is measured. Half a turn counts as a positive one both ways.
/// The value of `step` is a number in [`RANGE`].
pub fn nearest(deg: f64, step: f64) -> f64 {
    let whole = (((deg + 180.0) / 360.0).ceil() - 1.0) * 360.0;
    let most = in_half_turn(step);
    // Adding 0.0 turns a negative zero, which a readout would show as "-0.0°", into 0.0.
    whole + ((deg - whole) / step).round().clamp(-most, most) * step + 0.0
}

/// Every step around the full turn once, in degrees: from 0 up to half a turn, then the negative ones up toward 0. That
/// is the order of their places around the circle.
/// The value of `step` is a number in [`RANGE`].
pub fn all(step: f64) -> impl Iterator<Item = f64> {
    let most = in_half_turn(step);
    // Half a turn is the same place both ways.
    let closes = most * step >= 180.0 - SLACK;
    let most = most as i32;
    (0..=most).chain(i32::from(closes) - most..0).map(move |k| f64::from(k) * step)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn takes the nearest step either way round, and a turn measured the long way round takes the same place as the
    /// short one.
    #[test]
    fn a_turn_takes_the_nearest_step_from_the_start() {
        assert_eq!(nearest(26.0, 15.0), 30.0);
        assert_eq!(nearest(-26.0, 15.0), -30.0);
        assert_eq!(nearest(30.0, 22.5), 22.5);
        assert_eq!(nearest(-340.0, 45.0), -360.0);
        assert_eq!(nearest(-340.0, 15.0), -345.0);
        assert!(nearest(-1.0, 45.0).is_sign_positive(), "no negative zero");
        assert!(nearest(f64::NAN, 45.0).is_nan());
    }

    /// A step that does not divide a full turn stops before half a turn on each side, and the turns between the last two
    /// take the nearer one.
    #[test]
    fn a_step_that_does_not_divide_the_turn_mirrors_at_half_a_turn() {
        assert_eq!(all(50.0).collect::<Vec<_>>(), [0.0, 50.0, 100.0, 150.0, -150.0, -100.0, -50.0]);
        assert_eq!((nearest(179.0, 50.0), nearest(-179.0, 50.0)), (150.0, -150.0));
        // 185° is -175° from a whole turn on, so it takes -150°.
        assert_eq!(nearest(185.0, 50.0), 210.0);
        // 20° measured the long way round is 20° still.
        assert_eq!(nearest(-340.0, 50.0), -360.0);
        // Half a turn is one place, so both ways round take the same step: -260° is 100° too.
        assert_eq!((nearest(180.0, 100.0), nearest(-180.0, 100.0)), (100.0, -260.0));
        assert_eq!(all(100.0).collect::<Vec<_>>(), [0.0, 100.0, -100.0]);
    }

    /// A step that divides a full turn has each place once, half a turn included.
    #[test]
    fn a_step_that_divides_the_turn_has_each_place_once() {
        assert_eq!(all(90.0).collect::<Vec<_>>(), [0.0, 90.0, 180.0, -90.0]);
        assert_eq!(all(180.0).collect::<Vec<_>>(), [0.0, 180.0]);
        assert_eq!(all(120.0).collect::<Vec<_>>(), [0.0, 120.0, -120.0]);
        for (step, count) in [(1.0, 360), (5.0, 72), (7.2, 50), (22.5, 16), (72.0, 5)] {
            assert_eq!(all(step).count(), count, "{step}");
        }
    }

    /// Only steps that reach half a turn within the rounding tolerance include that tick.
    #[test]
    fn steps_stop_at_half_a_turn_within_rounding_tolerance() {
        let step = 90.00000001;
        assert_eq!(all(step).collect::<Vec<_>>(), [0.0, step, -step]);
        assert_eq!(nearest(180.0, step), step);
        for step in [1.0, 1.2, 3.6, 5.0, 7.2, 22.5, 180.0 / 7.0] {
            assert_eq!(all(step).filter(|tick| (*tick - 180.0).abs() < 1e-9).count(), 1, "{step}");
            assert!((nearest(180.0, step) - 180.0).abs() < 1e-9, "{step}");
        }
    }

    /// A number outside the range, or none at all, stands for the default.
    #[test]
    fn a_step_outside_the_range_is_the_default() {
        for (step, want) in [(1.0, 1.0), (180.0, 180.0), (0.0, 45.0), (-15.0, 45.0), (180.5, 45.0), (f64::NAN, 45.0)] {
            assert_eq!(valid_or(step, DEFAULT_SHIFT), want, "{step}");
        }
    }
}
