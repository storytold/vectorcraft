//! Angle ticks while rotating: with Smart Guides › Angle Ticks While Rotating on, a rotation drag
//! shows the pie widgets' angle ticks ([`crate::angle_ticks`]) around its pivot and snaps the turn
//! to one it comes near ([`rotation_ticks`], [`crate::bbox::rotate_for_drag_ticked`]).

use craft_geom::{Affine, Point};

use crate::angle_ticks::Oval;
use crate::{Overlay, ToolContext, rotation_step};

/// A rotation's ticks go around a circle through the pointer, at least this far (screen px) from
/// the pivot.
const MIN_RADIUS_PX: f64 = 24.0;

/// Do rotation drags show angle ticks and snap to them: Smart Guides and Smart Guides › Angle Ticks
/// While Rotating both on.
pub(crate) fn rotation_ticks_on(cx: &ToolContext) -> bool {
    cx.smart_guides && cx.rotation_angle_ticks
}

/// How a rotation drag snaps to the angle ticks: how near (document units) its pointer must come
/// to a tick's point, the least radius (document units) of the circle the ticks go around, and the
/// degrees from one tick to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TickSnap {
    tol: f64,
    min_radius: f64,
    step: f64,
}

impl TickSnap {
    /// Snaps to no tick.
    pub(crate) const NONE: Self = Self { tol: 0.0, min_radius: 0.0, step: rotation_step::DEFAULT_TICK };

    /// Snapping Tolerance around a circle of at least [`MIN_RADIUS_PX`] on screen while
    /// [`rotation_ticks_on`], else [`Self::NONE`].
    pub(crate) fn rotation(cx: &ToolContext) -> Self {
        if rotation_ticks_on(cx) { Self { tol: cx.snap_tol(), min_radius: cx.tol(MIN_RADIUS_PX), step: cx.rotation_tick_step } } else { Self::NONE }
    }

    /// The turn `deg` (degrees) of a rotation drag snapped to the tick nearest it, when the
    /// pointer at `radius` lies within the tolerance of that tick's point at
    /// `radius.max(self.min_radius)`. The distance includes any radial gap. Returns `None` when the
    /// tolerance is not positive or no tick is that near.
    pub(crate) fn turn(self, deg: f64, radius: f64) -> Option<f64> {
        let tick = rotation_step::nearest(deg, self.step);
        let tick_radius = radius.max(self.min_radius);
        let delta = (deg - tick).to_radians();
        // Use 1 - cos(delta) = 2 sin²(delta / 2) to avoid subtracting nearly equal squares.
        let distance_squared = (tick_radius - radius).powi(2) + (2.0 * (delta / 2.0).sin()).powi(2) * radius * tick_radius;
        (self.tol > 0.0 && deg.is_finite() && distance_squared <= self.tol * self.tol).then_some(tick)
    }
}

/// While [`rotation_ticks_on`], the ticks of a rotation drag about `center` that began at `from`
/// and is at `to`: around the circle about `center` through `to` (at least [`MIN_RADIUS_PX`] on
/// screen), a tick at each step ([`rotation_step::all`]) from the direction of `from`. Empty when the ticks are off or
/// any of the three points has a non-finite coordinate, or the circle's radius is not finite.
pub(crate) fn rotation_ticks(cx: &ToolContext, center: Point, from: Point, to: Point) -> Vec<Overlay> {
    if !rotation_ticks_on(cx) || ![center.x, center.y, from.x, from.y, to.x, to.y].into_iter().all(f64::is_finite) {
        return vec![];
    }
    let radius = (to - center).hypot().max(TickSnap::rotation(cx).min_radius);
    if !radius.is_finite() {
        return vec![];
    }
    let base = (from - center).atan2();
    let base = if base.is_finite() { base } else { 0.0 };
    // Document y runs down, so a turn the canvas shows as clockwise adds to the angle: the circle's
    // angle `deg` lies at `base + deg` from the page's right.
    let circle = Oval { center, axes: Affine::rotate(base) * Affine::scale(radius) };
    circle.ticks_at(cx, rotation_step::all(cx.rotation_tick_step), |deg| circle.point_at(deg))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn snaps to the nearest tick, whichever way and however far round, only within the
    /// tolerance. No tolerance and a turn that is not a number snap to none. Inside the least
    /// radius, the distance to the tick includes the radial gap.
    #[test]
    fn a_turn_snaps_to_the_nearest_tick_within_the_tolerance() {
        let snap = TickSnap { tol: 4.0, min_radius: 24.0, step: 5.0 };
        assert_eq!(snap.turn(31.0, 100.0), Some(30.0));
        assert_eq!(snap.turn(-44.0, 100.0), Some(-45.0));
        assert_eq!(snap.turn(391.0, 100.0), Some(390.0));
        // 2.5° from either tick at 100 pt is a chord of 4.36 pt.
        assert_eq!(snap.turn(32.5, 100.0), None);
        // At 5 pt and 2° from the tick, sqrt(5² + 24² - 2 × 5 × 24 × cos(2°)) is about 19.00 pt.
        assert_eq!(snap.turn(32.0, 5.0), None);
        // At 22 pt and 1° from the tick, sqrt(22² + 24² - 2 × 22 × 24 × cos(1°)) is about 2.04 pt.
        assert_eq!(snap.turn(31.0, 22.0), Some(30.0));
        assert_eq!(TickSnap::NONE.turn(31.0, 100.0), None);
        assert_eq!(snap.turn(f64::NAN, 100.0), None);
        // Steps of 15° have no tick at 20°.
        let wide = TickSnap { step: 15.0, ..snap };
        assert_eq!((wide.turn(31.0, 100.0), wide.turn(20.0, 100.0)), (Some(30.0), None));
    }
}
