//! Angle ticks: short lines in the smart guide color around a center, one at every 5°, longer at
//! each 10°, longer still at each 45° and longest at each 90°, sized on screen. A pie widget drag
//! shows them around its ellipse ([`crate::pie`]); with Smart Guides › Angle Ticks While Rotating
//! on, a rotation drag shows them around its pivot and snaps the turn to one it comes near
//! ([`rotation_ticks`], [`crate::bbox::rotate_for_drag_ticked`]).

use craft_geom::{Point, Vec2};

use crate::{Overlay, ToolContext};

/// A tick marks each multiple of this many degrees.
pub(crate) const TICK_DEG: u32 = 5;
/// The ticks start this far (screen px) outside the outline or circle they go around.
const TICK_GAP_PX: f64 = 3.0;
/// A rotation's ticks go around a circle through the pointer, at least this far (screen px) from
/// the pivot.
const MIN_RADIUS_PX: f64 = 24.0;

/// The length (screen px) of the tick at `deg` degrees.
fn tick_length(deg: u32) -> f64 {
    if deg.is_multiple_of(90) {
        18.0
    } else if deg.is_multiple_of(45) {
        14.0
    } else if deg.is_multiple_of(10) {
        10.0
    } else {
        5.0
    }
}

/// The turn from angle `from` to angle `to` the shorter way (-180 to 180 degrees).
pub(crate) fn turn(from: f64, to: f64) -> f64 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// The tick angle nearest `deg` (degrees).
pub(crate) fn nearest(deg: f64) -> f64 {
    (deg / f64::from(TICK_DEG)).round() * f64::from(TICK_DEG)
}

/// The ticks around `center`, from 0° on: the one for angle `deg` lies just outside `point_at(deg)`
/// on the ray from `center` through it. An angle whose point is at or too near the center, or
/// whose point is not finite, gets no tick.
pub(crate) fn ticks(cx: &ToolContext, center: Point, point_at: impl Fn(f64) -> Point) -> Vec<Overlay> {
    (0..360)
        .step_by(TICK_DEG as usize)
        .filter_map(|deg| {
            let out = point_at(f64::from(deg)) - center;
            let len = out.hypot();
            if !len.is_finite() || len <= 1e-9 {
                return None;
            }
            let at = |px: f64| center + out * (1.0 + cx.tol(px) / len);
            let (a, b) = (at(TICK_GAP_PX), at(TICK_GAP_PX + tick_length(deg)));
            Some(Overlay::Line { a, b, color: cx.smart_guide_color, dashed: false })
        })
        .collect()
}

/// Do rotation drags show angle ticks and snap to them: Smart Guides and Smart Guides › Angle Ticks
/// While Rotating both on.
pub(crate) fn rotation_ticks_on(cx: &ToolContext) -> bool {
    cx.smart_guides && cx.rotation_angle_ticks
}

/// How a rotation drag snaps to the angle ticks: how near (document units) its pointer must come
/// to a tick's point, and the least radius (document units) of the circle the ticks go around.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TickSnap {
    tol: f64,
    min_radius: f64,
}

impl TickSnap {
    /// Snaps to no tick.
    pub(crate) const NONE: Self = Self { tol: 0.0, min_radius: 0.0 };

    /// Snapping Tolerance around a circle of at least [`MIN_RADIUS_PX`] on screen while
    /// [`rotation_ticks_on`], else [`Self::NONE`].
    pub(crate) fn rotation(cx: &ToolContext) -> Self {
        if rotation_ticks_on(cx) { Self { tol: cx.snap_tol(), min_radius: cx.tol(MIN_RADIUS_PX) } } else { Self::NONE }
    }

    /// The turn `deg` (degrees) of a rotation drag snapped to the tick nearest it, when the
    /// pointer at `radius` lies within the tolerance of that tick's point at
    /// `radius.max(self.min_radius)`. The distance includes any radial gap. Returns `None` when the
    /// tolerance is not positive or no tick is that near.
    pub(crate) fn turn(self, deg: f64, radius: f64) -> Option<f64> {
        let tick = nearest(deg);
        let tick_radius = radius.max(self.min_radius);
        let delta = (deg - tick).to_radians();
        // Use 1 - cos(delta) = 2 sin²(delta / 2) to avoid subtracting nearly equal squares.
        let distance_squared = (tick_radius - radius).powi(2) + (2.0 * (delta / 2.0).sin()).powi(2) * radius * tick_radius;
        (self.tol > 0.0 && deg.is_finite() && distance_squared <= self.tol * self.tol).then_some(tick)
    }
}

/// While [`rotation_ticks_on`], the ticks of a rotation drag about `center` that began at `from`
/// and is at `to`: around the circle about `center` through `to` (at least [`MIN_RADIUS_PX`] on
/// screen), each tick at its turn from the direction of `from`. Empty when the ticks are off or
/// any of the three points has a non-finite coordinate.
pub(crate) fn rotation_ticks(cx: &ToolContext, center: Point, from: Point, to: Point) -> Vec<Overlay> {
    if !rotation_ticks_on(cx) || ![center.x, center.y, from.x, from.y, to.x, to.y].into_iter().all(f64::is_finite) {
        return vec![];
    }
    let radius = (to - center).hypot().max(TickSnap::rotation(cx).min_radius);
    let base = (from - center).atan2();
    let base = if base.is_finite() { base } else { 0.0 };
    // Document y runs down, so a turn the canvas shows as clockwise adds to the angle.
    ticks(cx, center, |deg| center + Vec2::from_angle(base + deg.to_radians()) * radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn snaps to the nearest tick, whichever way and however far round, only within the
    /// tolerance. No tolerance and a turn that is not a number snap to none. Inside the least
    /// radius, the distance to the tick includes the radial gap.
    #[test]
    fn a_turn_snaps_to_the_nearest_tick_within_the_tolerance() {
        let snap = TickSnap { tol: 4.0, min_radius: 24.0 };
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
    }
}
