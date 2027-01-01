//! Bounding-box handle geometry shared by the Selection tool and the UI.

use craft_geom::{Affine, Point, Rect, Vec2};

use crate::guides::level::LevelTurn;
use crate::guides::ticks::TickSnap;

/// The 8 handles, clockwise from top-left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl Handle {
    pub const ALL: [Handle; 8] =
        [Handle::TopLeft, Handle::Top, Handle::TopRight, Handle::Right, Handle::BottomRight, Handle::Bottom, Handle::BottomLeft, Handle::Left];

    pub fn pos(self, r: Rect) -> Point {
        let c = r.center();
        match self {
            Handle::TopLeft => Point::new(r.x0, r.y0),
            Handle::Top => Point::new(c.x, r.y0),
            Handle::TopRight => Point::new(r.x1, r.y0),
            Handle::Right => Point::new(r.x1, c.y),
            Handle::BottomRight => Point::new(r.x1, r.y1),
            Handle::Bottom => Point::new(c.x, r.y1),
            Handle::BottomLeft => Point::new(r.x0, r.y1),
            Handle::Left => Point::new(r.x0, c.y),
        }
    }
    pub fn opposite(self) -> Handle {
        Handle::ALL[(self as usize + 4) % 8]
    }
    pub fn is_corner(self) -> bool {
        (self as usize).is_multiple_of(2)
    }
    /// Which axes this handle scales (x, y).
    pub fn axes(self) -> (bool, bool) {
        match self {
            Handle::Top | Handle::Bottom => (false, true),
            Handle::Left | Handle::Right => (true, false),
            _ => (true, true),
        }
    }
    /// The handle's point in the 9-point reference grid (row-major from the top-left, 4 the center)
    /// that `object.setBounds` takes as `reference`.
    pub fn reference(self) -> usize {
        match self {
            Handle::TopLeft => 0,
            Handle::Top => 1,
            Handle::TopRight => 2,
            Handle::Left => 3,
            Handle::Right => 5,
            Handle::BottomLeft => 6,
            Handle::Bottom => 7,
            Handle::BottomRight => 8,
        }
    }
}

/// Handle under `p` (within `tol` document units).
pub fn hit_handle(r: Rect, p: Point, tol: f64) -> Option<Handle> {
    Handle::ALL.into_iter().find(|h| {
        let q = h.pos(r);
        (q.x - p.x).abs() <= tol && (q.y - p.y).abs() <= tol
    })
}

/// Is `p` in the rotate zone just outside a corner (Illustrator shows the curved rotate cursor there)?
pub fn in_rotate_zone(r: Rect, p: Point, inner: f64, outer: f64) -> Option<Handle> {
    [Handle::TopLeft, Handle::TopRight, Handle::BottomRight, Handle::BottomLeft].into_iter().find(|h| {
        let q = h.pos(r);
        let d = p.distance(q);
        d > inner && d <= outer && !r.contains(p)
    })
}

/// Scale transform for dragging `handle` of `r` to `p`.
/// `proportional` (Shift) keeps the aspect ratio; `from_center` (Alt) scales about the centre.
pub fn scale_for_drag(r: Rect, handle: Handle, p: Point, proportional: bool, from_center: bool) -> Affine {
    let origin = if from_center { r.center() } else { handle.opposite().pos(r) };
    let start = handle.pos(r);
    let (ax, ay) = handle.axes();
    let d0 = start - origin;
    let d1 = p - origin;
    let mut sx = if ax && d0.x.abs() > 1e-9 { d1.x / d0.x } else { 1.0 };
    let mut sy = if ay && d0.y.abs() > 1e-9 { d1.y / d0.y } else { 1.0 };
    if proportional {
        if handle.is_corner() {
            // The corner goes to the point of its diagonal nearest the pointer, as the Scale tool's
            // uniform Shift-drag does: a drag along one axis still resizes, a small movement across
            // a wide or tall box changes the size only a little, and both axes mirror together
            // once the pointer crosses the origin.
            let l2 = d0.hypot2();
            let s = if l2 > 1e-18 { d1.dot(d0) / l2 } else { 1.0 };
            sx = s;
            sy = s;
        } else if ax {
            sy = sx.abs();
        } else {
            sx = sy.abs();
        }
    }
    // Avoid degenerate zero scales (Illustrator never collapses an object completely).
    let clamp = |s: f64| if s.abs() < 1e-4 { 1e-4 * if s < 0.0 { -1.0 } else { 1.0 } } else { s };
    Affine::translate(origin.to_vec2()) * Affine::scale_non_uniform(clamp(sx), clamp(sy)) * Affine::translate(-origin.to_vec2())
}

/// Rotation about `center` taking `from` to `to`; with a `step` (degrees, as
/// [`crate::ToolContext::shift_turn`] gives it), the turn is the nearest of its steps
/// ([`crate::rotation_step::nearest`]). The turn is the shorter way round, at most half a turn, and its degrees are
/// counter-clockwise.
pub fn rotate_for_drag(center: Point, from: Point, to: Point, step: Option<f64>) -> (Affine, f64) {
    use std::f64::consts::{PI, TAU};
    let a0 = (from - center).atan2();
    let a1 = (to - center).atan2();
    let mut a = a1 - a0;
    // Each direction is within half a turn of the page's right, so their difference can pass half a turn.
    if a > PI {
        a -= TAU;
    } else if a <= -PI {
        a += TAU;
    }
    if let Some(step) = step {
        a = crate::rotation_step::nearest(a.to_degrees(), step).to_radians();
    }
    (Affine::translate(center.to_vec2()) * Affine::rotate(a) * Affine::translate(-center.to_vec2()), -a.to_degrees())
}

/// [`rotate_for_drag`] that snaps to the angle ticks ([`crate::guides::ticks`]): without a `step`
/// (Shift's), a turn whose pointer lies near enough to a tick by `ticks`
/// ([`TickSnap::turn`]) takes that tick's turn. [`TickSnap::NONE`], as
/// [`TickSnap::rotation`] gives with the ticks off, snaps to none. A turn near enough to a level
/// of `level` ([`LevelTurn::turn`]) takes that level's turn first.
pub(crate) fn rotate_for_drag_ticked(
    center: Point,
    from: Point,
    to: Point,
    step: Option<f64>,
    ticks: TickSnap,
    level: Option<LevelTurn<'_>>,
) -> (Affine, f64) {
    let (a, deg) = rotate_for_drag(center, from, to, step);
    if step.is_some() {
        return (a, deg);
    }
    let radius = (to - center).hypot();
    match level.and_then(|l| l.turn(deg, radius)).or_else(|| ticks.turn(deg, radius)) {
        Some(tick) => {
            // A tick or level near half a turn can lie past it. The shorter way round reaches the same place.
            let tick = if tick.abs() > 180.0 { tick - 360.0 * tick.signum() } else { tick };
            let a = (0.0 - tick).to_radians();
            (Affine::translate(center.to_vec2()) * Affine::rotate(a) * Affine::translate(-center.to_vec2()), -a.to_degrees())
        }
        None => (a, deg),
    }
}

/// The point on the page's horizontal or vertical line through `center` in the direction nearest
/// to `p` from `center`, at the same distance from it: the pointer pulled onto the nearest of the
/// four axis directions of the page (0°, 90°, 180° and 270° on the page; a rotated view turns the
/// page's axes). `None` when `p` lies on `center` or a coordinate is not finite.
pub(crate) fn axis_snap_point(center: Point, p: Point) -> Option<Point> {
    let d = p - center;
    let radius = d.hypot();
    if !radius.is_finite() || radius <= 1e-9 || !d.x.is_finite() || !d.y.is_finite() {
        return None;
    }
    let k = (d.y.atan2(d.x) / std::f64::consts::FRAC_PI_2).round() as i64;
    let (ux, uy) = match k.rem_euclid(4) {
        0 => (1.0, 0.0),
        1 => (0.0, 1.0),
        2 => (-1.0, 0.0),
        _ => (0.0, -1.0),
    };
    Some(Point::new(center.x + ux * radius, center.y + uy * radius))
}

/// [`rotate_for_drag`] with the line from `center` to the pointer locked level or upright (Ctrl
/// while rotating): the pointer is pulled to the nearest horizontal or vertical direction through
/// `center` ([`axis_snap_point`]), and the selection turns from `from` to there. Returns the
/// transform, the angle turned in degrees counter-clockwise (as `object.rotate` takes it), and
/// where the pointer snapped to. When the pointer lies on `center` (no direction) it does not
/// snap.
pub(crate) fn rotate_for_drag_axis(center: Point, from: Point, to: Point) -> (Affine, f64, Point) {
    let Some(p) = axis_snap_point(center, to) else {
        let (a, deg) = rotate_for_drag(center, from, to, None);
        return (a, deg, to);
    };
    let (a, deg) = rotate_for_drag(center, from, p, None);
    (a, deg, p)
}

/// Move constrained to 45° multiples when `shift`, counted from `base` degrees (General ›
/// Constrain Angle, [`crate::ToolContext::constrain_angle`]): Shift holds a drag to the rotated x
/// and y axes and their diagonals.
pub fn move_delta(from: Point, to: Point, shift: bool, base: f64) -> Vec2 {
    let d = to - from;
    if shift { craft_geom::constrain_angle_from(d, 45.0, base) } else { d }
}

/// How far to slide along the line of unit direction `u` to take away the offset `pull` on one
/// axis (a snap of a move Shift keeps to that line): on an axis the line runs along, the shorter
/// way of the two; 0 when it runs along neither.
pub(crate) fn slide_along(pull: Vec2, u: Vec2) -> f64 {
    [(pull.x, u.x), (pull.y, u.y)]
        .into_iter()
        .filter(|(_, c)| c.abs() > 1e-9)
        .map(|(p, c)| p / c)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rect = Rect::new(0.0, 0.0, 100.0, 50.0);

    #[test]
    fn handle_positions() {
        assert_eq!(Handle::Right.pos(R), Point::new(100.0, 25.0));
        assert_eq!(Handle::TopLeft.opposite(), Handle::BottomRight);
        assert_eq!(Handle::Top.opposite(), Handle::Bottom);
        assert_eq!(hit_handle(R, Point::new(99.0, 24.0), 3.0), Some(Handle::Right));
        assert_eq!(hit_handle(R, Point::new(50.0, 25.0), 3.0), None);
        for h in Handle::ALL {
            assert_eq!(craft_geom::reference_point(R, h.reference()), h.pos(R), "{h:?}");
        }
    }

    #[test]
    fn scale_corner_free_and_proportional() {
        let a = scale_for_drag(R, Handle::BottomRight, Point::new(200.0, 50.0), false, false);
        assert_eq!(a.transform_rect_bbox(R), Rect::new(0.0, 0.0, 200.0, 50.0));
        let a = scale_for_drag(R, Handle::BottomRight, Point::new(200.0, 100.0), true, false);
        assert_eq!(a.transform_rect_bbox(R), Rect::new(0.0, 0.0, 200.0, 100.0));
    }

    #[test]
    fn proportional_corner_follows_a_drag_along_one_axis() {
        let scale = |p: Point, from_center: bool| {
            let a = scale_for_drag(R, Handle::BottomRight, p, true, from_center).as_coeffs();
            (a[0], a[3])
        };
        for from_center in [false, true] {
            let o = if from_center { R.center() } else { Point::new(0.0, 0.0) };
            let d0 = Handle::BottomRight.pos(R) - o;
            // Horizontal drag, then vertical drag: the size follows the pointer, uniformly, and
            // keeps shrinking until both axes mirror together.
            for horizontal in [true, false] {
                let mut last = f64::INFINITY;
                for t in [0.5, 0.25, -0.5, -1.0, -5.0] {
                    let p = if horizontal { Point::new(o.x + d0.x * t, 50.0) } else { Point::new(100.0, o.y + d0.y * t) };
                    let (sx, sy) = scale(p, from_center);
                    let at = format!("{p:?} center={from_center}");
                    assert!((sx - sy).abs() < 1e-9, "{at}: not uniform ({sx}, {sy})");
                    assert!(sx < last, "{at}: the size stopped following the pointer ({sx} after {last})");
                    // The corner lands on the point of its diagonal nearest the pointer.
                    let corner = o + d0 * sx;
                    assert!((p - corner).dot(d0).abs() < 1e-6, "{at}: corner {corner:?} is not the nearest point");
                    last = sx;
                }
                assert!(last < 0.0, "center={from_center} horizontal={horizontal}: a drag past the origin did not mirror");
            }
        }
    }

    #[test]
    fn proportional_corner_on_a_wide_or_tall_box_ignores_small_jitter() {
        // A line of type: a 1 pt slip across it hardly changes the size, and a drag along it with
        // that slip back and forth grows steadily instead of jumping.
        let wide = Rect::new(0.0, 0.0, 300.0, 20.0);
        let tall = Rect::new(0.0, 0.0, 20.0, 300.0);
        let s = |r: Rect, h: Handle, p: Point| scale_for_drag(r, h, p, true, false).as_coeffs()[0];
        assert!((s(wide, Handle::BottomRight, Point::new(300.0, 21.0)) - 1.0).abs() < 1e-3);
        assert!((s(tall, Handle::TopLeft, Point::new(-1.0, 0.0)) - 1.0).abs() < 1e-3);
        let mut last = (1.0, 1.0);
        for i in 1..=10 {
            let (step, slip) = (3.0 * f64::from(i), f64::from(i % 2));
            let w = s(wide, Handle::BottomRight, Point::new(300.0 + step, 20.0 + slip));
            let t = s(tall, Handle::TopLeft, Point::new(-slip, -step));
            assert!(w > last.0 && t > last.1, "step {i}: wide {w} after {}, tall {t} after {}", last.0, last.1);
            last = (w, t);
        }
    }

    #[test]
    fn scale_side_and_center() {
        let a = scale_for_drag(R, Handle::Right, Point::new(150.0, 999.0), false, false);
        assert_eq!(a.transform_rect_bbox(R), Rect::new(0.0, 0.0, 150.0, 50.0));
        let a = scale_for_drag(R, Handle::Right, Point::new(150.0, 25.0), false, true);
        assert_eq!(a.transform_rect_bbox(R), Rect::new(-50.0, 0.0, 150.0, 50.0));
    }

    #[test]
    fn ctrl_locks_the_line_to_the_nearest_axis_direction() {
        let o = Point::new(100.0, 100.0);
        let from = Point::new(200.0, 100.0);
        let off = |deg: f64, r: f64| Point::new(o.x + r * deg.to_radians().cos(), o.y + r * deg.to_radians().sin());
        // 10° below the horizontal: the line snaps level at the same distance, and the selection
        // does not turn from a pressed direction that was level already.
        let (m, deg, p) = rotate_for_drag_axis(o, from, off(10.0, 100.0));
        assert!(p.distance(Point::new(200.0, 100.0)) < 1e-9 && deg.abs() < 1e-9, "{p:?} {deg}");
        assert!((m * from).distance(p) < 1e-9, "{m:?}");
        // Down (90°), left (180°) and up (270°): the line lies upright or level each way.
        for (bearing, want, want_deg) in
            [(80.0, Point::new(100.0, 200.0), -90.0), (170.0, Point::new(0.0, 100.0), -180.0), (-100.0, Point::new(100.0, 0.0), 90.0)]
        {
            let (m, deg, p) = rotate_for_drag_axis(o, from, off(bearing, 100.0));
            assert!(p.distance(want) < 1e-9 && (deg - want_deg).abs() < 1e-9, "{bearing}: {p:?} {deg}");
            assert!((m * from).distance(p) < 1e-9, "{bearing}: {m:?}");
        }
        // Starting left of the pivot, 170° to -90° is a 100° turn, not 260° the long way round.
        let left = off(170.0, 100.0);
        let end = off(-90.0, 100.0);
        let (m, deg, p) = rotate_for_drag_axis(o, left, end);
        assert!(p.distance(end) < 1e-9 && (deg + 100.0).abs() < 1e-9, "{p:?} {deg}");
        assert!((m * left).distance(end) < 1e-9, "{m:?}");
        // On the pivot there is no direction to lock to: the pointer stays put.
        let (_, _, p) = rotate_for_drag_axis(o, from, o);
        assert_eq!(p, o);
    }

    #[test]
    fn rotate_snaps() {
        let (_, deg) = rotate_for_drag(Point::ZERO, Point::new(10.0, 0.0), Point::new(10.0, 9.0), Some(45.0));
        assert!((deg + 45.0).abs() < 1e-9);
        assert!(in_rotate_zone(R, Point::new(-8.0, -8.0), 4.0, 20.0).is_some());
        assert!(in_rotate_zone(R, Point::new(5.0, 5.0), 4.0, 20.0).is_none());
    }

    /// A drag that passes the page's left, where directions change sign, turns by the shorter way round, so its degrees
    /// are one of the steps: from 45° to 195° clockwise is 150° and back is -150°.
    #[test]
    fn a_turn_past_the_left_of_the_pivot_is_at_most_half_a_turn() {
        let at = |deg: f64| Point::ZERO + Vec2::from_angle(deg.to_radians()) * 10.0;
        for step in [None, Some(50.0), Some(30.0)] {
            for (from, to, turn) in [(45.0, 195.0, 150.0), (195.0, 45.0, -150.0)] {
                let (m, deg) = rotate_for_drag(Point::ZERO, at(from), at(to), step);
                assert!((deg + turn).abs() < 1e-9, "{from} to {to} by {step:?}: {deg}");
                assert!(((m * at(from)) - at(to)).hypot() < 1e-9, "{from} to {to} by {step:?}");
            }
        }
    }

    /// Ticks 59.5° apart do not close half a turn, so the tick nearest half a turn can lie past it.
    #[test]
    fn a_tick_past_half_a_turn_reads_as_the_shorter_way_round() {
        let (doc, selection, paint) = (crate::testutil::doc_with_rect().0, Default::default(), crate::testutil::paint());
        let cx = crate::testutil::cx(&doc, &selection, &paint);
        let cx = crate::ToolContext { smart_guides: true, rotation_angle_ticks: true, rotation_tick_step: 59.5, ..cx };
        let (from, to) = (Point::new(100.0, 0.0), Point::new(-100.0, 0.0));
        let (m, deg) = rotate_for_drag_ticked(Point::ZERO, from, to, None, TickSnap::rotation(&cx), None);
        assert!((deg - 178.5).abs() < 1e-9, "{deg}");
        let place = Point::ZERO + Vec2::from_angle(-deg.to_radians()) * 100.0;
        assert!((m * from - place).hypot() < 1e-9);
    }
}
