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

pub(crate) const DEFAULT_ROTATION_STEP: f64 = 45.0;

/// The Shift rotation step at the press, before preview geometry can change the shape.
/// Equal-sided live polygons of the same side count use half the central angle when enabled.
pub(crate) fn shift_rotation_step(cx: &crate::ToolContext<'_>) -> f64 {
    if !cx.polygon_shift_rotation || !cx.selection.anchors.is_empty() || !cx.selection.guides.is_empty() {
        return DEFAULT_ROTATION_STEP;
    }
    let mut selected_sides = None;
    for id in &cx.selection.objects {
        let Some(shape) = cx.doc.node(*id).and_then(|node| node.live_shape()) else { return DEFAULT_ROTATION_STEP };
        let vectorcraft_doc::LiveShape::Polygon { sides, .. } = shape else { return DEFAULT_ROTATION_STEP };
        if *sides < 3 || !shape.polygon_sides_equal() || selected_sides.is_some_and(|count| count != *sides) {
            return DEFAULT_ROTATION_STEP;
        }
        selected_sides = Some(*sides);
    }
    selected_sides.map_or(DEFAULT_ROTATION_STEP, |sides| 180.0 / f64::from(sides))
}

/// A pattern-only rotation keeps the regular Shift step. The cached polygon step
/// belongs to the object and still applies if the gesture returns to rotating it.
pub(crate) fn shift_rotation_step_for_mode(captured: f64, patterns_only: bool) -> f64 {
    if patterns_only { DEFAULT_ROTATION_STEP } else { captured }
}

/// Rotation about `center` taking `from` to `to`; `snap` constrains to 45° steps.
pub fn rotate_for_drag(center: Point, from: Point, to: Point, snap: bool) -> (Affine, f64) {
    rotate_for_drag_step(center, from, to, snap.then_some(DEFAULT_ROTATION_STEP))
}

fn rotate_for_drag_step(center: Point, from: Point, to: Point, step_degrees: Option<f64>) -> (Affine, f64) {
    let a0 = (from - center).atan2();
    let a1 = (to - center).atan2();
    let mut a = a1 - a0;
    if let Some(step) = step_degrees {
        let step = step.to_radians();
        a = (a / step).round() * step;
    }
    (Affine::translate(center.to_vec2()) * Affine::rotate(a) * Affine::translate(-center.to_vec2()), -a.to_degrees())
}

/// Rotation with a Shift step in degrees. Without a step, a turn whose pointer lies near enough
/// to a 5° tick by [`TickSnap::turn`] takes that tick's turn. A turn near enough to a level
/// by [`LevelTurn::turn`] takes the level first. [`TickSnap::NONE`] snaps to no angle ticks.
pub(crate) fn rotate_for_drag_ticked(
    center: Point,
    from: Point,
    to: Point,
    step_degrees: Option<f64>,
    ticks: TickSnap,
    level: Option<LevelTurn<'_>>,
) -> (Affine, f64) {
    let (a, deg) = rotate_for_drag_step(center, from, to, step_degrees);
    if step_degrees.is_some() {
        return (a, deg);
    }
    let radius = (to - center).hypot();
    match level.and_then(|l| l.turn(deg, radius)).or_else(|| ticks.turn(deg, radius)) {
        Some(tick) => {
            let a = (0.0 - tick).to_radians();
            (Affine::translate(center.to_vec2()) * Affine::rotate(a) * Affine::translate(-center.to_vec2()), -a.to_degrees())
        }
        None => (a, deg),
    }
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
    fn shift_rotation_step_uses_matching_regular_live_polygons_only() {
        use vectorcraft_doc::{Appearance, Document, LiveShape, Node, NodeId, NodeKind, Selection};

        let mut doc = Document::new(500.0, 500.0);
        let layer = doc.layers[0].id;
        let add_shape = |doc: &mut Document, shape: LiveShape| {
            let id = doc.alloc_id();
            let mut node = Node::path(id, shape.to_path(), Appearance::default_art());
            if let NodeKind::Path { live, .. } = &mut node.kind {
                *live = Some(Box::new(shape));
            }
            doc.insert(Some(layer), 0, node).unwrap();
            id
        };
        let polygon = |sides, xf| LiveShape::Polygon { radius: 60.0, sides, xf, radii: vec![], kinds: vec![], radii_relative: false };
        let triangle = add_shape(&mut doc, polygon(3, Affine::IDENTITY));
        let square = add_shape(&mut doc, polygon(4, Affine::IDENTITY));
        let pentagon = add_shape(&mut doc, polygon(5, Affine::IDENTITY));
        let hexagon = add_shape(&mut doc, polygon(6, Affine::IDENTITY));
        let other_hexagon = add_shape(&mut doc, polygon(6, Affine::translate((200.0, 200.0))));
        let stretched = add_shape(&mut doc, polygon(6, Affine::scale_non_uniform(2.0, 1.0)));
        let star = add_shape(
            &mut doc,
            LiveShape::Star { r1: 60.0, r2: 30.0, points: 5, xf: Affine::IDENTITY, radii: vec![], kinds: vec![], radii_relative: false },
        );
        let paint = crate::testutil::paint();
        let step = |ids: &[NodeId], enabled| {
            let mut selection = Selection::default();
            selection.set(ids.iter().copied());
            let mut context = crate::testutil::cx(&doc, &selection, &paint);
            context.polygon_shift_rotation = enabled;
            shift_rotation_step(&context)
        };
        for (id, degrees) in [(triangle, 60.0), (square, 45.0), (pentagon, 36.0), (hexagon, 30.0)] {
            assert_eq!(step(&[id], false), 45.0);
            assert_eq!(step(&[id], true), degrees);
        }
        assert_eq!(step(&[hexagon, other_hexagon], true), 30.0);
        assert_eq!(step(&[triangle, hexagon], true), 45.0);
        assert_eq!(step(&[stretched], true), 45.0);
        assert_eq!(step(&[star], true), 45.0);
        assert_eq!(step(&[hexagon, star], true), 45.0);

        let (rect_doc, rectangle) = crate::testutil::doc_with_live_rect();
        let mut selection = Selection::default();
        selection.set([rectangle]);
        let mut context = crate::testutil::cx(&rect_doc, &selection, &paint);
        context.polygon_shift_rotation = true;
        assert_eq!(shift_rotation_step(&context), 45.0, "rectangle");
    }

    #[test]
    fn rotation_can_snap_to_a_shape_specific_step() {
        let center = Point::ZERO;
        let from = Point::new(10.0, 0.0);
        let angle = 16.0_f64.to_radians();
        let to = Point::new(10.0 * angle.cos(), 10.0 * angle.sin());
        let (turn, degrees) = rotate_for_drag_ticked(center, from, to, Some(30.0), TickSnap::NONE, None);
        assert!((degrees + 30.0).abs() < 1e-9);
        let expected = Point::new(10.0 * 30.0_f64.to_radians().cos(), 10.0 * 30.0_f64.to_radians().sin());
        assert!((turn * from).distance(expected) < 1e-9);
    }

    #[test]
    fn polygon_rotation_keeps_the_matrix_and_reported_angle_signs() {
        let origin = Point::ZERO;
        let from = Point::new(10.0, 0.0);
        for sign in [-1.0, 1.0] {
            let to = Affine::rotate((sign * 16.0_f64).to_radians()) * from;
            let (turn, degrees) = rotate_for_drag_ticked(origin, from, to, Some(30.0), TickSnap::NONE, None);
            assert!((degrees + sign * 30.0).abs() < 1e-9);
            let expected = Affine::rotate((sign * 30.0_f64).to_radians()) * from;
            assert!((turn * from).distance(expected) < 1e-9);
        }
    }

    #[test]
    fn rotate_snaps() {
        let (_, deg) = rotate_for_drag(Point::ZERO, Point::new(10.0, 0.0), Point::new(10.0, 9.0), true);
        assert!((deg + 45.0).abs() < 1e-9);
        assert!(in_rotate_zone(R, Point::new(-8.0, -8.0), 4.0, 20.0).is_some());
        assert!(in_rotate_zone(R, Point::new(5.0, 5.0), 4.0, 20.0).is_none());
    }
}
