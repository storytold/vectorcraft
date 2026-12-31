//! The Circle tool draws a circle through points it is given (`shape.circleThroughPoints`).
//!
//! Two points are the ends of a diameter: a drag from one to the other, or a click on each. A click
//! on a first point, then a press on a second point dragged to a third, draws the circle through
//! the three. Shift keeps the second point at 45° steps from the first (from General › Constrain
//! Angle), Alt rounds the diameter of a circle drawn on two points to the nearest tick of the
//! rulers at the current zoom, in the General unit, and every point snaps to Smart Guides. Until
//! the release, the tool shows the circle as a dashed outline (solid once it is more than 50,000
//! screen points around) with its points, its center as a small cross, a line from the center to
//! each point and, with Measurement Labels on, the diameter by the pointer. The circle is one undo
//! step. A press let go within 2 screen points of where it was pressed is a click, also after a
//! drag. Escape, a press dropped part way, and an edit, Undo or Redo made outside the tool drop
//! the first point. A second press within 3 screen points
//! of the first point, or one that snaps to it, is a press on it: let go there (a double-click) it
//! places nothing, and dragged out it draws the circle on the diameter it drags out. Where no
//! circle passes through the points (two are the same, three lie on one line) or the circle would
//! reach past the canvas, the tool shows none and the release draws nothing; for three different
//! points on one line, or a circle past the canvas, the pointer shows "Circle too large".
//!
//! With the option From Center (`fromCenter`, in the Control bar) on, the first point is the
//! circle's center and the outline passes through the second: a drag from the center, or a click
//! on the center and then on a point of the outline, draws the circle whose radius is the distance
//! between them (`shape.circleThroughPoints` with `center`). The second point snaps to anchors and
//! Smart Guides as the others do, so the outline can pass exactly through another object's anchor.
//! Shift keeps the second point at 45° steps from the center, and Alt rounds the diameter to the
//! rulers' ticks. The option in force when the first point is placed applies to that circle, and
//! `dragThird` does not apply to it, since it has only two points. With `standardAnchors` off, its
//! one anchor on the outline is the second point.
//!
//! From the first point until the second, the value box ([`ValueBox`]) shows the circle's Diameter
//! and the Angle of the line from the first point. It follows the pointer until a value is typed
//! in it: a typed Diameter keeps the circle at that size in the pointer's direction, a typed Angle
//! keeps the direction while the pointer's distance gives the size, and with both the circle no
//! longer depends on the pointer. A typed size wins over snapping and over Alt's rounding. A click,
//! or Enter, draws the circle; text that gives no circle (`30+`, 0, past the canvas) draws nothing
//! and keeps the first point. Escape first empties the box, then drops the first point; during a
//! held press it cancels the gesture at once. With a value typed, a press on a second point dragged
//! on moves that point: there is no third point.
//! From Center, the box shows the Radius or the Diameter (`centerSize`). Before the first point the
//! pointer shows its position from the rulers' zero point. With `roundSizes` on, the diameter
//! steps to the rulers' ticks without Alt, except where the second point snaps to something.
//!
//! With Tangent to Start Path on, a press on an editable path starts the circle at the nearest
//! point on that path, where the path shows: not on a part that a clipping mask hides, and where a
//! blend draws it. The other end of the diameter follows the normal there, on either side.
//! A start away from a path behaves normally. From Center still places a center rather than an
//! outline point, so it retains its usual behavior. Alt continues to round the diameter. A typed
//! diameter stays exact. A typed angle chooses the side of the normal; an angle parallel to the
//! path leaves the pointer to choose the side, or the normal's positive side when it is on the path.
//!
//! The tool's options (Circle Tool Options, `tool.setOption`; kept with the preferences):
//! `center`, `radii` and `diameter` show or hide the center cross, the radius lines and the
//! diameter (its label, and the value box while nothing is typed); `color` is the color of the
//! cross and the lines (one of [`COLORS`]);
//! `standardAnchors` off puts the circle's anchors at the points it was drawn through instead of
//! at 0°, 90°, 180° and 270° (`anchors: "points"`); `dragThird` off places the second point with
//! a click and draws the circle through three points with a third click, and a click on the second
//! point again (as a double-click there does) draws the circle on the two points. Every option is
//! on by default except `fromCenter`, `roundSizes` and `tangentToStartPath`, which are off, `color` is blue and
//! `centerSize` is `"radius"`.

use craft_geom::kurbo::{ParamCurve, ParamCurveDeriv};
use craft_geom::{Point, Rect, Vec2, shapes};
use serde_json::{Map, Value, json};
use vectorcraft_doc::canvas::coord_limit;
use vectorcraft_doc::{NodeId, NodeKind};

use crate::guides::{DrawSnap, Leave};
use crate::select::past_mark;
use crate::value_box::{Typed, ValueBox, ValueEdit, ValueKind, direction};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

pub const ID: &str = "circle";

/// How far (screen points) the pointer travels from a press before the press counts as a drag.
const DRAG_PX: f64 = 2.0;
/// Half the length (screen points) of each arm of the cross at the circle's center.
const CROSS_PX: f64 = 4.0;
/// How near (screen points) the first point a second click counts as a click on it.
const REACH_PX: f64 = 3.0;
/// The longest outline (screen points) the preview draws dashed, about 7,000 dashes.
const DASHED_PX: f64 = 50_000.0;

/// The colors the center cross and the radius lines can be drawn in, by option value. Blue is the
/// feedback color the other drawing tools use.
pub const COLORS: &[(&str, [u8; 3])] = &[
    ("red", [0xe5, 0x2d, 0x27]),
    ("blue", crate::draw2::FEEDBACK),
    ("magenta", [0xd6, 0x2c, 0xd6]),
    ("green", [0x1f, 0xb4, 0x4b]),
    ("black", [0x00, 0x00, 0x00]),
    ("gray", [0x80, 0x80, 0x80]),
];

/// The option keys that are true or false.
const SWITCHES: &[&str] = &["center", "radii", "diameter", "standardAnchors", "dragThird", "fromCenter", "roundSizes", "tangentToStartPath"];

/// The values of `centerSize`: the size the value box shows for a circle drawn from its center.
pub const CENTER_SIZES: [&str; 2] = ["radius", "diameter"];

/// The value box's cells: the size, then the angle.
const SIZE: usize = 0;
const ANGLE: usize = 1;

/// The tool's options (see the module comment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Options {
    center: bool,
    radii: bool,
    diameter: bool,
    /// An entry of [`COLORS`].
    color: usize,
    standard_anchors: bool,
    drag_third: bool,
    /// The option From Center: the first point is the center.
    from_center: bool,
    /// From a center, the value box shows the radius rather than the diameter.
    center_radius: bool,
    /// Round Sizes: the diameter steps to the rulers' ticks without Alt.
    round_sizes: bool,
    /// Constrain a diameter started on a path to its normal at the starting point.
    tangent_to_start_path: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            center: true,
            radii: true,
            diameter: true,
            color: 1,
            standard_anchors: true,
            drag_third: true,
            from_center: false,
            center_radius: true,
            round_sizes: false,
            tangent_to_start_path: false,
        }
    }
}

impl Options {
    fn switch(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            "center" => &mut self.center,
            "radii" => &mut self.radii,
            "diameter" => &mut self.diameter,
            "standardAnchors" => &mut self.standard_anchors,
            "dragThird" => &mut self.drag_third,
            "fromCenter" => &mut self.from_center,
            "roundSizes" => &mut self.round_sizes,
            "tangentToStartPath" => &mut self.tangent_to_start_path,
            _ => return None,
        })
    }
}

/// Is every value in `values` one the tool takes? `tool.setOption` checks them all before setting
/// any; [`Tool::set_option`] skips a value it cannot read.
pub fn check_options(values: &Map<String, Value>) -> Result<(), String> {
    for (key, v) in values {
        if SWITCHES.contains(&key.as_str()) {
            if !v.is_boolean() {
                return Err(format!("`{key}` must be true or false"));
            }
        } else if let Some(names) = match key.as_str() {
            "color" => Some(COLORS.iter().map(|(name, _)| *name).collect::<Vec<_>>()),
            "centerSize" => Some(CENTER_SIZES.to_vec()),
            _ => None,
        } {
            if !v.as_str().is_some_and(|s| names.contains(&s)) {
                return Err(format!("`{key}` must be one of {}", names.join(", ")));
            }
        } else {
            return Err(format!("unknown Circle tool option `{key}`"));
        }
    }
    Ok(())
}

/// The press in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    /// The first point `at`, pressed with the pointer at `from` (before snapping): a release after
    /// a drag draws the circle on that diameter.
    First { at: Point, from: Point, dragged: bool },
    /// The second press, after a click placed the first point, with the pointer at `from` (before
    /// snapping). `snapped` is the point before size rules; `at` applies typed values and diameter
    /// rounding. `aim` keeps its direction and snapping state for a release back at the press.
    /// A release without a drag draws the circle on the diameter to `at`; a drag
    /// places the third point and the circle passes through `snapped`. A press within
    /// [`REACH_PX`] of the first point, or one that snaps to it (`on_first`), is a press on it: let
    /// go there it places nothing, and dragged out it draws the circle on the diameter it drags out.
    /// `on_first` keeps where it was pressed; a typed value overrides that behavior while typed.
    /// With `dragThird` off, a drag moves the second point and the release places it.
    Second { at: Point, snapped: Point, aim: Aim, from: Point, on_first: bool, dragged: bool },
    /// With `dragThird` off, the press after the second point was placed, at `at` (snapped). Let go
    /// on the second point (`on_second`), it draws the circle on the two points; let go on the
    /// first point it places nothing; otherwise it draws the circle through the three points.
    Third { at: Point, from: Point, on_first: bool, on_second: bool, dragged: bool },
}

/// Where the pointer puts the second point, before typed values and the rounding of the diameter.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Aim {
    /// The point, snapped.
    at: Point,
    /// It snapped to something, which Round Sizes leaves alone.
    snapped: bool,
    /// Alt is held, which rounds the diameter also there.
    alt: bool,
}

pub struct CircleTool {
    snap: DrawSnap,
    options: Options,
    /// The first point, placed by a click (or by the press of a drag in progress).
    first: Option<Point>,
    /// With `dragThird` off, the second point, placed by a click where it is shown (snapped, with
    /// Alt's rounding of the diameter when Alt was held), and where the click let go: a press near
    /// either is a press on the second point, so the second click of a double-click finds it even
    /// where Alt's rounding moved it away from the pointer.
    second: Option<(Point, Point)>,
    press: Option<Press>,
    /// Where the pointer is, snapped: the point the next press or release places.
    pointer: Option<Point>,
    /// Where the pointer is before snapping: the label shows beside it.
    raw: Point,
    /// Is the circle being drawn drawn from its center (From Center when its first point was
    /// placed)?
    centered: bool,
    /// Where the pointer last put the second point.
    aim: Option<Aim>,
    /// The size and angle typed for the circle being drawn.
    values: ValueBox,
    /// Round Sizes changed, or a change of `centerSize` emptied the typed size, since the pointer
    /// last moved: the circle shown comes from `aim` again.
    reaim: bool,
    /// Normal at the first point, when it lies on an editable path.
    start_normal: Option<Vec2>,
}

impl Default for CircleTool {
    fn default() -> Self {
        CircleTool {
            snap: DrawSnap::default(),
            options: Options::default(),
            first: None,
            second: None,
            press: None,
            pointer: None,
            raw: Point::ZERO,
            centered: false,
            aim: None,
            values: ValueBox::new(&[("Diameter", ValueKind::Length), ("Angle", ValueKind::Angle)]),
            reaim: false,
            start_normal: None,
        }
    }
}

/// The command the tool runs for `points`: with `centered`, the first point is the center and
/// the second is on the outline. With `standard_anchors` off, the circle's anchors are at the
/// points (from a center, the one point on the outline).
fn command(points: &[Point], centered: bool, standard_anchors: bool) -> (String, Value) {
    let pair = |p: &Point| json!([p.x, p.y]);
    let mut params = match points {
        [c, p] if centered => json!({ "center": pair(c), "points": [pair(p)] }),
        _ => json!({ "points": points.iter().map(pair).collect::<Vec<_>>() }),
    };
    if !standard_anchors {
        params["anchors"] = json!("points");
    }
    ("shape.circleThroughPoints".into(), params)
}

/// Is the circle at `c` with radius `r` inside the canvas, with its opposite edges on different
/// numbers (as `shape.circleThroughPoints` requires)?
fn on_canvas(c: Point, r: f64) -> bool {
    let limit = coord_limit();
    [c.x - r, c.y - r, c.x + r, c.y + r].iter().all(|v| v.abs() <= limit) && c.x - r < c.x + r && c.y - r < c.y + r
}

/// The circle through two points (the ends of a diameter) or three, as `shape.circleThroughPoints`
/// draws it: none where no circle passes through them or it would reach past the canvas.
pub fn circle_of(points: &[Point]) -> Option<(Point, f64)> {
    shapes::circle_through_points(points).filter(|(c, r)| on_canvas(*c, *r))
}

/// The circle `points` give: with `centered`, the circle at the first point whose outline passes
/// through the second, as `shape.circleThroughPoints` with `center` draws it (none for a second
/// point on the center or a circle past the canvas); otherwise [`circle_of`].
fn circle_for(points: &[Point], centered: bool) -> Option<(Point, f64)> {
    match *points {
        [c, p] if centered => {
            let r = c.distance(p);
            (c.is_finite() && r.is_finite() && r > 0.0 && on_canvas(c, r)).then_some((c, r))
        }
        _ if centered => None,
        _ => circle_of(points),
    }
}

/// [`circle_for`], as the tool draws it: with `standard_anchors` off, also none where the path with
/// an anchor at each point ([`shapes::circle_with_anchors_at`]; from a center, the one point on the
/// outline) reaches past the canvas, since its curves can reach slightly outside the circle.
fn drawn_circle(points: &[Point], centered: bool, standard_anchors: bool) -> Option<(Point, f64)> {
    let anchors = if centered { points.get(1..).unwrap_or(&[]) } else { points };
    let fits = |(c, r): &(Point, f64)| {
        let b = craft_geom::Shape::bounding_box(&shapes::circle_with_anchors_at(*c, *r, anchors).to_bezpath());
        [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= coord_limit())
    };
    circle_for(points, centered).filter(|c| standard_anchors || fits(c))
}

/// `p` moved along the line from `first` so that the diameter (their distance, or twice it from a
/// center) is on the nearest ruler tick at the current zoom, in the General unit; `p` itself when
/// that rounding leaves no distance.
fn round_diameter(cx: &ToolContext, first: Point, p: Point, centered: bool) -> Point {
    let per = if centered { 2.0 } else { 1.0 };
    let d = first.distance(p) * per;
    let rounded = cx.unit.snap_to_ruler_tick(d, cx.zoom);
    if d > 0.0 && rounded > 0.0 && rounded.is_finite() { first + (p - first) * (rounded / d) } else { p }
}

/// Whether a circle preview of radius `r` is drawn dashed. The canvas draws a dashed outline dash by
/// dash along its whole length, so a circle longer than [`DASHED_PX`] on screen is drawn solid.
pub(crate) fn preview_dashed(cx: &ToolContext, r: f64) -> bool {
    std::f64::consts::TAU * r <= cx.tol(DASHED_PX)
}

/// Are the points two or more different points through which no circle is drawn: three on one
/// line, or a circle that would reach past the canvas?
fn too_large(points: &[Point], centered: bool, standard_anchors: bool) -> bool {
    let distinct = points.iter().enumerate().all(|(i, p)| !points.iter().take(i).any(|q| q == p));
    points.len() >= 2 && distinct && drawn_circle(points, centered, standard_anchors).is_none()
}

/// The closest editable path at the start, and its normal in document space, where the canvas draws
/// the path. The same pickable paths and tolerance as the drawing tools keep hidden and locked art
/// out, and the parts of a path that a clipping mask hides do not count
/// ([`crate::draw2::nearest_segment`]). A path without a direction at its nearest point is passed over.
fn start_path_normal(cx: &ToolContext, p: Point) -> Option<(Point, Vec2)> {
    let paths = crate::draw2::candidate_paths(cx).into_iter().filter(|id| cx.doc.node(*id).is_some_and(|n| !n.is_guide()));
    let hit = crate::draw2::nearest_segment(cx, paths, p, cx.pick_tol(), |segment, t| {
        let derivative = segment.deriv().eval(t).to_vec2();
        let nearby = segment.eval((t + 0.01).min(1.0)) - segment.eval((t - 0.01).max(0.0));
        derivative.hypot() > 1e-12 || nearby.hypot() > 1e-12
    })?;
    let tangent = crate::distort::pathutil::tangent(&hit.curve, hit.t);
    Some((hit.curve.eval(hit.t), crate::distort::pathutil::left_normal(tangent)))
}

/// Whether `id` is one of the paths [`start_path_normal`] takes.
fn is_start_path(cx: &ToolContext, id: NodeId) -> bool {
    cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: false, .. }))
        && cx.doc.is_editable(id)
        && crate::in_isolation(cx.doc, cx.isolation, id)
}

/// Whether `at` lies on the path `id`, one that [`start_path_normal`] takes, so that a circle started
/// there stays on it. It measures that path alone, so a hover can ask on every move.
fn starts_on(cx: &ToolContext, id: NodeId, at: Point) -> bool {
    is_start_path(cx, id) && crate::draw2::segment_in(cx, [id], at, 1e-6).is_some()
}

impl CircleTool {
    fn clear(&mut self) {
        self.first = None;
        self.second = None;
        self.press = None;
        self.pointer = None;
        self.centered = false;
        self.aim = None;
        self.values.reset();
        self.reaim = false;
        self.start_normal = None;
        self.snap.clear();
    }

    /// The second point with current typed units or an option change since the pointer last moved (`reaim`), from the
    /// pointer's aim or, during a second press not yet dragged, the press's own: the one Enter and
    /// the release draw. None where no circle is shown on two points.
    fn reaimed(&self, cx: &ToolContext) -> Option<Point> {
        let ready = (self.reaim || self.values.is_typed()) && self.value_box_open() && self.pointer.is_some();
        let aim = match self.press {
            Some(Press::Second { on_first: true, dragged: false, .. }) if !self.values.is_typed() => None,
            Some(Press::Second { aim, dragged: false, .. }) => Some(aim),
            _ => self.aim,
        };
        self.first.zip(aim).filter(|_| ready).map(|(a, aim)| self.second_at(cx, a, aim))
    }

    /// Where the last snap at `at` puts the second point. A construction guide through
    /// the first point sets only the direction, so a point on one alone is not snapped.
    fn aim_at(&self, at: Point, mods: Mods) -> Aim {
        let snapped = self.snap.lands_on_snap_target();
        Aim { at, snapped, alt: mods.alt }
    }

    /// The second point `aim` gives a circle from `first`: at the typed diameter or angle, else at
    /// `aim` with the diameter rounded where Alt or Round Sizes rounds it. Typed text that gives no
    /// size or angle gives `first` itself, through which no circle is drawn.
    fn second_at(&self, cx: &ToolContext, first: Point, aim: Aim) -> Point {
        if let Some(normal) = self.start_normal {
            let (size, angle) = (self.values.typed(cx, SIZE), self.values.typed(cx, ANGLE));
            let along = (aim.at - first).dot(normal);
            // The angle can choose a side, but cannot rotate the normal. A parallel angle
            // leaves the pointer in charge, with the normal's positive side as the tie-break.
            let side = match angle {
                Typed::Value(degrees) => {
                    let projection = direction(degrees).dot(normal);
                    if projection.abs() > 1e-9 { projection } else { along }
                }
                Typed::Unreadable => return first,
                Typed::Nothing => along,
            };
            let sign = if side < 0.0 { -1.0 } else { 1.0 };
            return match size {
                Typed::Value(v) if v > 0.0 => first + normal * (sign * v),
                Typed::Value(_) | Typed::Unreadable => first,
                Typed::Nothing => {
                    let p = first + normal * (sign * along.abs());
                    let keeps_snap = aim.snapped && p.distance(aim.at) <= 16.0 * f64::EPSILON * first.distance(aim.at).max(1.0);
                    if aim.alt || (self.options.round_sizes && !keeps_snap) { round_diameter(cx, first, p, false) } else { p }
                }
            };
        }
        let toward = aim.at - first;
        let distance = toward.hypot();
        let (size, angle) = (self.values.typed(cx, SIZE), self.values.typed(cx, ANGLE));
        let rounds = aim.alt || (self.options.round_sizes && !aim.snapped);
        let unit = match angle {
            Typed::Value(degrees) => direction(degrees),
            Typed::Unreadable => return first,
            Typed::Nothing if size == Typed::Nothing => return if rounds { round_diameter(cx, first, aim.at, self.centered) } else { aim.at },
            // The pointer is still on the first point: the circle goes to the right.
            Typed::Nothing if distance == 0.0 => direction(0.0),
            Typed::Nothing => toward / distance,
        };
        match size {
            // A diameter typed for a circle drawn from its center is twice the distance.
            Typed::Value(v) if v > 0.0 => first + unit * if self.centered && !self.options.center_radius { v / 2.0 } else { v },
            Typed::Value(_) | Typed::Unreadable => first,
            Typed::Nothing => {
                let p = first + unit * distance;
                // An angle can keep the snapped endpoint, including an equivalent full turn.
                // Allow only floating-point noise from constructing the direction again.
                let keeps_snap = aim.snapped && p.distance(aim.at) <= 16.0 * f64::EPSILON * distance.max(1.0);
                if aim.alt || (self.options.round_sizes && !keeps_snap) { round_diameter(cx, first, p, self.centered) } else { p }
            }
        }
    }

    /// Follow a change of the typed values: the second point moves where they put it.
    fn retype(&mut self, cx: &ToolContext) {
        let (Some(a), Some(aim)) = (self.first, self.aim) else { return };
        let p = self.second_at(cx, a, aim);
        // Returning to untyped second-point placement transfers the current aim and snap together.
        if !self.options.drag_third
            && !self.on_two_points()
            && let Some(Press::Second { aim: pressed_aim, snapped, on_first: false, dragged: true, .. }) = &mut self.press
        {
            *pressed_aim = aim;
            *snapped = aim.at;
        }
        // A release back at the press uses its saved aim with the current values.
        let pressed = match self.press {
            Some(Press::Second { aim, .. }) => Some(self.second_at(cx, a, aim)),
            _ => None,
        };
        if let Some(Press::Second { at, .. }) = &mut self.press {
            *at = pressed.unwrap_or(p);
        }
        self.pointer = Some(p);
    }

    /// Is the circle drawn on two points whatever the press does: from its center, or with a size or
    /// an angle typed? The second point then follows the pointer, and there is no third.
    fn on_two_points(&self) -> bool {
        self.centered || self.start_normal.is_some() || self.values.is_typed()
    }

    /// Does a drag place the third point? A circle drawn on two points in every case has none, so
    /// `dragThird` does not apply to it.
    fn drag_third(&self) -> bool {
        self.options.drag_third || self.on_two_points()
    }

    /// Enter, or a release with a value typed: draws the circle on the first point and `second`.
    /// Where there is none, the tool's state stays.
    fn draw_shown(&mut self, second: Option<Point>) -> Vec<Action> {
        let (Some(a), Some(b)) = (self.first, second) else { return vec![] };
        if drawn_circle(&[a, b], self.centered, self.options.standard_anchors).is_none() {
            return vec![];
        }
        self.draw(&[a, b])
    }

    /// The value box over the circle `circle` on the first point and the second: none once the
    /// second point is placed, and with nothing typed only while the diameter shows.
    fn value_box(&self, cx: &ToolContext, circle: Option<(Point, f64)>) -> Option<Overlay> {
        let from = self.first?;
        let shown = self.values.is_typed() || (cx.measurement_labels && self.options.diameter);
        if !shown || !self.value_box_open() {
            return None;
        }
        // The second point the preview shows, so the values measure the circle Enter draws.
        let to = self.shown_points(cx).get(1).copied().unwrap_or(from);
        let radius = self.centered && self.options.center_radius;
        let (distance, angle, ..) = crate::xform::measure(from, to);
        let mut cells = self.values.shown(|cell| {
            let readable = matches!(self.values.typed(cx, cell), Typed::Value(_));
            if cell == SIZE {
                let size = distance * if self.centered && !radius { 2.0 } else { 1.0 };
                // A readable size that draws nothing is 0, negative or past the canvas.
                (cx.len(size), !readable || (circle.is_none() && self.values.typed(cx, ANGLE) != Typed::Unreadable))
            } else {
                (format!("{angle:.1}°"), !readable || (circle.is_none() && self.values.typed(cx, SIZE) != Typed::Unreadable))
            }
        });
        if self.start_normal.is_some()
            && let Some(cell) = cells.get_mut(ANGLE)
        {
            cell.name = "Angle (side)";
        }
        if radius && let Some(cell) = cells.get_mut(SIZE) {
            cell.name = "Radius";
        }
        Some(Overlay::ValueBox { cells, from, to, room: circle })
    }

    /// How the second point keeps to the first: Shift's 45° steps and the construction guides. A
    /// third point keeps to neither.
    fn leave(&self, cx: &ToolContext, mods: Mods) -> Option<Leave> {
        self.first.filter(|_| self.second.is_none()).map(|a| Leave::segment(cx, a, mods.shift))
    }

    /// The points the circle passes through as the tool shows it now.
    fn points(&self) -> Vec<Point> {
        let mut out: Vec<Point> = self.first.into_iter().collect();
        if let Some((b, _)) = self.second {
            match self.press {
                // Let go where it was pressed, a press on the first point draws nothing and one on
                // the second point draws the circle on the two.
                Some(Press::Third { on_first: true, dragged: false, .. }) => {}
                Some(Press::Third { on_second: true, dragged: false, .. }) => out.push(b),
                _ => {
                    out.push(b);
                    out.extend(self.pointer);
                }
            }
            return out;
        }
        match self.press {
            Some(Press::First { .. }) | None => out.extend(self.pointer.filter(|_| self.first.is_some())),
            // A press on the first point adds no point: a drag from it drags out a diameter.
            Some(Press::Second { on_first: true, dragged, .. }) if !self.values.is_typed() => out.extend(self.pointer.filter(|_| dragged)),
            // On two points, the second follows the pointer once the press has been dragged; until
            // then it is the pressed point, which a release within DRAG_PX draws through.
            Some(Press::Second { dragged: true, .. }) if self.on_two_points() => out.extend(self.pointer),
            Some(Press::Second { at, dragged: false, .. }) => out.push(at),
            // With `dragThird` off, a drag moves the second point.
            Some(Press::Second { at, .. }) if !self.drag_third() => out.push(at),
            Some(Press::Second { snapped, dragged: true, .. }) => {
                out.push(snapped);
                out.extend(self.pointer);
            }
            Some(Press::Third { .. }) => {}
        }
        out
    }

    /// The preview's points, using the current units and options without requiring pointer movement.
    fn shown_points(&self, cx: &ToolContext) -> Vec<Point> {
        match self.reaimed(cx) {
            Some(second) => self.first.into_iter().chain([second]).collect(),
            None => self.points(),
        }
    }

    /// The second point as the tool shows it: none for a press on the first point, nor for a
    /// circle drawn from its center or with a value typed, whose second point follows the pointer.
    fn second(&self) -> Option<Point> {
        if self.on_two_points() {
            return None;
        }
        if let Some((b, _)) = self.second {
            return Some(b);
        }
        match self.press {
            Some(Press::Second { on_first: false, at, .. }) if !self.drag_third() => Some(at),
            Some(Press::Second { on_first: false, dragged: false, at, .. }) => Some(at),
            Some(Press::Second { on_first: false, dragged: true, snapped, .. }) => Some(snapped),
            _ => None,
        }
    }

    /// Runs the circle through `points` and starts afresh; where no circle is drawn through them
    /// (the tool showed none), it only starts afresh.
    fn draw(&mut self, points: &[Point]) -> Vec<Action> {
        let centered = self.centered;
        self.clear();
        if drawn_circle(points, centered, self.options.standard_anchors).is_none() {
            return vec![];
        }
        let (c, v) = command(points, centered, self.options.standard_anchors);
        vec![Action::Exec(c, v)]
    }

    /// With `dragThird` off, the release of a press after the second point was placed: on the
    /// second point it draws the circle on the two points, on the first it places nothing, and
    /// elsewhere it draws the circle through the three, or keeps the points where none passes
    /// through them.
    fn third_up(&mut self, at: Point, on_first: bool, on_second: bool, dragged: bool) -> Vec<Action> {
        let (Some(a), Some((b, _))) = (self.first, self.second) else { return vec![] };
        if on_second && !dragged {
            return self.draw(&[a, b]);
        }
        if (on_first && !dragged) || drawn_circle(&[a, b, at], false, self.options.standard_anchors).is_none() {
            self.snap.clear();
            return vec![];
        }
        self.draw(&[a, b, at])
    }

    /// Is the press let go at `ev` a drag: is `ev` [`DRAG_PX`] or more from the press? A release
    /// nearer the press is a click, also after a drag that came back to it.
    fn drags(&self, cx: &ToolContext, ev: &PointerEvent) -> bool {
        match self.press {
            Some(Press::First { from, .. } | Press::Second { from, .. } | Press::Third { from, .. }) => ev.pos.distance(from) >= cx.tol(DRAG_PX),
            None => false,
        }
    }
}

impl Tool for CircleTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if !ev.pos.is_finite() {
            return vec![];
        }
        self.raw = ev.pos;
        if self.reaimed(cx).is_some() {
            self.retype(cx);
        }
        // Every pointer event sets the second point again.
        self.reaim = false;
        // A drag ends where it is let go: the release moves the points as a drag to it would. A
        // click, or a release within DRAG_PX of the press (also after a drag), keeps the points of
        // the press.
        if ev.kind == PointerKind::Up {
            if self.drags(cx, ev) {
                self.pointer(cx, &PointerEvent { kind: PointerKind::Drag, ..*ev });
            } else if let Some(press) = &mut self.press {
                let (at, on_first, aim) = match press {
                    Press::First { at, dragged, .. } => {
                        *dragged = false;
                        (*at, false, Aim { at: *at, snapped: false, alt: false })
                    }
                    Press::Second { at, aim, on_first, dragged, .. } => {
                        *dragged = false;
                        (*at, *on_first && !self.values.is_typed(), *aim)
                    }
                    // With `dragThird` off, a click on the third point's press: the point goes back
                    // to where it was pressed.
                    Press::Third { at, from, dragged, .. } => {
                        *dragged = false;
                        *at = self.snap.press(cx, *from, &[], None);
                        (*at, false, Aim { at: *at, snapped: true, alt: false })
                    }
                };
                // A click on the first point places nothing: the pointer goes back to that point, so
                // the tool shows no circle.
                self.pointer = if on_first { self.first } else { Some(at) };
                self.aim = if on_first { self.first.map(|at| Aim { at, snapped: false, alt: false }) } else { Some(aim) };
                self.snap.clear();
            }
        }
        match ev.kind {
            PointerKind::Move => {
                let leave = self.leave(cx, ev.mods);
                let p = self.snap.hover(cx, ev.pos, &[], leave.as_ref());
                // The typed values and the rounding of the diameter are for the second point only.
                self.pointer = match self.first.filter(|_| self.second.is_none()) {
                    Some(a) => {
                        let aim = self.aim_at(p, ev.mods);
                        self.aim = Some(aim);
                        Some(self.second_at(cx, a, aim))
                    }
                    None => Some(p),
                };
                vec![]
            }
            PointerKind::Down => {
                if let (Some(a), Some((b, clicked))) = (self.first, self.second) {
                    let at = self.snap.press(cx, ev.pos, &[], None);
                    let reach = cx.tol(REACH_PX);
                    let to_second = ev.pos.distance(b).min(ev.pos.distance(clicked));
                    let (mut on_first, mut on_second) = (at == a || ev.pos.distance(a) <= reach, at == b || to_second <= reach);
                    // A press in reach of both points is on the one it snapped to, otherwise on the
                    // nearer one.
                    if on_first && on_second {
                        let first = if (at == a) != (at == b) { at == a } else { ev.pos.distance(a) < to_second };
                        (on_first, on_second) = (first, !first);
                    }
                    self.press = Some(Press::Third { at, from: ev.pos, on_first, on_second, dragged: false });
                    self.pointer = Some(at);
                    return vec![];
                }
                match self.first {
                    None => {
                        let mut at = self.snap.press(cx, ev.pos, &[], None);
                        // From Center uses the first point as a center, not a point on the outline.
                        if self.options.tangent_to_start_path
                            && !self.options.from_center
                            && let Some((point, normal)) = start_path_normal(cx, at)
                        {
                            at = point;
                            self.start_normal = Some(normal);
                        }
                        self.first = Some(at);
                        self.centered = self.options.from_center;
                        self.press = Some(Press::First { at, from: ev.pos, dragged: false });
                        self.pointer = Some(at);
                        self.aim = Some(Aim { at, snapped: false, alt: false });
                    }
                    Some(a) => {
                        let leave = self.leave(cx, ev.mods);
                        let snapped = self.snap.press(cx, ev.pos, &[], leave.as_ref());
                        let aim = self.aim_at(snapped, ev.mods);
                        self.aim = Some(aim);
                        let at = self.second_at(cx, a, aim);
                        let on_first = snapped == a || ev.pos.distance(a) <= cx.tol(REACH_PX);
                        self.press = Some(Press::Second { at, snapped, aim, from: ev.pos, on_first, dragged: false });
                        self.pointer = Some(at);
                    }
                }
                vec![]
            }
            PointerKind::Drag => {
                let (on_two_points, drag_third) = (self.on_two_points(), self.drag_third());
                let first = self.first;
                let mut press = self.press.take();
                match &mut press {
                    // With `dragThird` off, the second point follows the pointer as it does before
                    // the press.
                    // The point stays where it was pressed until the press is a drag.
                    Some(Press::Second { at, snapped, aim: press_aim, from, on_first: false, dragged }) if !drag_third => {
                        *dragged |= ev.pos.distance(*from) >= cx.tol(DRAG_PX);
                        if *dragged {
                            let leave = first.map(|a| Leave::segment(cx, a, ev.mods.shift));
                            *snapped = self.snap.drag(cx, ev.pos, leave.as_ref());
                            let aim = self.aim_at(*snapped, ev.mods);
                            self.aim = Some(aim);
                            *press_aim = aim;
                            *at = first.map_or(*snapped, |a| self.second_at(cx, a, aim));
                            self.pointer = Some(*at);
                        }
                    }
                    Some(Press::Third { at, from, dragged, .. }) => {
                        *dragged |= ev.pos.distance(*from) >= cx.tol(DRAG_PX);
                        if *dragged {
                            *at = self.snap.drag(cx, ev.pos, None);
                            self.pointer = Some(*at);
                        }
                    }
                    Some(Press::First { at, from, dragged }) => {
                        *dragged |= ev.pos.distance(*from) >= cx.tol(DRAG_PX);
                        let leave = Leave::segment(cx, *at, ev.mods.shift);
                        let p = self.snap.drag(cx, ev.pos, Some(&leave));
                        let aim = self.aim_at(p, ev.mods);
                        self.aim = Some(aim);
                        self.pointer = Some(self.second_at(cx, *at, aim));
                    }
                    // Dragged from the first point, the pointer is the other end of a diameter, as
                    // for a drag from a first press; on two points, the second point is always the
                    // pointer.
                    Some(Press::Second { from, dragged, on_first, .. }) if *on_first || on_two_points => {
                        *dragged |= ev.pos.distance(*from) >= cx.tol(DRAG_PX);
                        let leave = first.map(|a| Leave::segment(cx, a, ev.mods.shift));
                        let p = self.snap.drag(cx, ev.pos, leave.as_ref());
                        let aim = self.aim_at(p, ev.mods);
                        self.aim = Some(aim);
                        self.pointer = Some(first.map_or(p, |a| self.second_at(cx, a, aim)));
                    }
                    Some(Press::Second { from, dragged, .. }) => {
                        *dragged |= ev.pos.distance(*from) >= cx.tol(DRAG_PX);
                        self.pointer = Some(self.snap.drag(cx, ev.pos, None));
                    }
                    None => {}
                }
                self.press = press;
                vec![]
            }
            // With a value typed, the release draws the circle the box gives, except the release of
            // the click that places the first point.
            PointerKind::Up if self.press.is_some() && self.value_box_open() && self.values.is_typed() => {
                if matches!(self.press, Some(Press::First { dragged: false, .. })) {
                    self.press = None;
                    self.snap.clear();
                    self.retype(cx);
                    return vec![];
                }
                let second = self.pointer;
                self.press = None;
                self.snap.clear();
                self.draw_shown(second)
            }
            PointerKind::Up => match (self.press.take(), self.first, self.pointer) {
                (Some(Press::Third { at, on_first, on_second, dragged, .. }), ..) => self.third_up(at, on_first, on_second, dragged),
                // With `dragThird` off, the release places the second point; let go on the first
                // point, as a press there is, it places nothing.
                (Some(Press::Second { at, snapped, on_first: false, .. }), Some(a), _) if !self.drag_third() => {
                    if !(at == a || snapped == a || ev.pos.distance(a) <= cx.tol(REACH_PX)) {
                        self.second = Some((at, ev.pos));
                    }
                    self.snap.clear();
                    vec![]
                }
                // A release DRAG_PX or more from the press draws the circle the tool shows; where it
                // shows none, the release draws nothing and starts afresh.
                (Some(Press::First { at, dragged: true, .. }), _, Some(b))
                    if b.distance(at) >= cx.tol(DRAG_PX) || circle_for(&[at, b], self.centered).is_some() =>
                {
                    self.draw(&[at, b])
                }
                // A click, or a drag back onto the press, places the first point; the guides of the
                // press go.
                (Some(Press::First { .. }), ..) => {
                    self.snap.clear();
                    vec![]
                }
                // The second click of a double-click lands on the first point and places nothing;
                // a drag from there draws the circle on the diameter it drags out.
                (Some(Press::Second { on_first: true, dragged: false, .. }), ..) => vec![],
                (Some(Press::Second { on_first: true, dragged: true, .. }), Some(a), Some(c)) => self.draw(&[a, c]),
                // From a center: the outline passes through the point the tool shows it on, where
                // the drag ends or, within DRAG_PX of the press, the pressed point.
                (Some(Press::Second { .. }), Some(a), Some(c)) if self.centered || self.start_normal.is_some() => self.draw(&[a, c]),
                (Some(Press::Second { at, dragged: false, .. }), Some(a), _) => self.draw(&[a, at]),
                // Three points: Alt's rounding of the diameter does not apply.
                (Some(Press::Second { snapped, dragged: true, .. }), Some(a), Some(c)) => self.draw(&[a, snapped, c]),
                _ => vec![],
            },
            PointerKind::DoubleClick | PointerKind::TripleClick => vec![],
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        let open = self.value_box_open();
        match key {
            // Escape first empties the value box. During a press it drops the press, and the points
            // with it.
            ToolKey::Escape if open && self.press.is_none() && self.values.is_typed() => {
                self.values.reset();
                self.retype(cx);
            }
            ToolKey::Escape => self.clear(),
            // The circle shown, with an option set since the pointer moved. None shows once the
            // pointer left the canvas with nothing typed.
            ToolKey::Enter if open => {
                let second = self.shown_points(cx).get(1).copied();
                return self.draw_shown(second);
            }
            ToolKey::Tab if open => self.values.next(mods.shift),
            ToolKey::Backspace | ToolKey::Delete if open => {
                self.values.erase();
                self.retype(cx);
            }
            _ => {}
        }
        vec![]
    }

    fn text_input(&mut self, cx: &ToolContext, s: &str) -> Vec<Action> {
        if self.value_box_open() && self.values.type_text(s) {
            self.retype(cx);
        }
        vec![]
    }

    /// Open from the first point until a second one is placed, or dragged on to a third.
    fn value_box_open(&self) -> bool {
        let to_third = matches!(self.press, Some(Press::Second { on_first: false, dragged: true, .. })) && !self.on_two_points();
        self.first.is_some() && self.second.is_none() && (!to_third || !self.options.drag_third)
    }

    fn value_box_takes(&self, text: &str) -> bool {
        self.value_box_open() && self.values.takes(text)
    }

    fn value_box_edit(&mut self, cx: &ToolContext, edit: ValueEdit) -> bool {
        if !self.value_box_open() {
            return false;
        }
        match edit {
            ValueEdit::SelectAll => self.values.select_all(),
            ValueEdit::Clear => {
                let cleared = self.values.clear_active();
                if cleared {
                    self.retype(cx);
                }
                cleared
            }
        }
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        match key {
            ToolKey::Escape => self.first.is_some(),
            ToolKey::Enter | ToolKey::Tab | ToolKey::Backspace | ToolKey::Delete => self.value_box_open(),
            _ => false,
        }
    }

    /// A first point placed: Escape empties the value box or drops the point.
    fn ends_on_escape(&self, _cx: &ToolContext) -> bool {
        self.first.is_some()
    }

    fn busy(&self) -> bool {
        self.first.is_some()
    }

    /// A dropped press (a second finger, a canceled touch) drops the points placed so far.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.clear();
        vec![]
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.clear();
        vec![]
    }

    /// For the first point only: a typed or rounded diameter moves the second off the snapped one. Where
    /// a press can move the first point onto a path near it, only the path it already lies on is named.
    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<crate::HoverTarget> {
        if self.first.is_some() {
            return None;
        }
        let target = self.snap.hover_object(cx, p)?;
        let at = self.snap.landed(cx, p)?;
        let moves = self.options.tangent_to_start_path
            && !self.options.from_center
            && !starts_on(cx, target.id, at)
            && self.snap.may_have_segment_near(cx, at, cx.pick_tol(), |id| is_start_path(cx, id));
        (!moves).then_some(target)
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.press.is_none() {
            // A circle with a value typed stays shown, so Enter draws what is seen.
            if !self.values.is_typed() {
                self.pointer = None;
            }
            self.snap.clear();
        }
    }

    /// An edit, Undo or Redo made outside the tool, or another document, drops the first point.
    fn history_moved(&mut self) {
        self.clear();
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        // With an angle typed, what the pointer lines up with does not set the second point.
        let guides = if self.values.typed(cx, ANGLE) == Typed::Nothing { self.snap.guides() } else { &[] };
        let mut o = guides.to_vec();
        let points = self.shown_points(cx);
        if let [first, endpoint] = points.as_slice() {
            // On two points, typed units or Alt can move the endpoint after snapping the pointer.
            // On three points, the snap guides already follow the active third point.
            o.retain(|overlay| !matches!(overlay, Overlay::GridSnapGuide { .. }));
            if first != endpoint {
                o.extend(crate::guides::grid_snap_guides(cx, [*endpoint]));
            }
        }
        let color = crate::draw2::FEEDBACK;
        let circle = drawn_circle(&points, self.centered, self.options.standard_anchors);
        let label = |text: String| Overlay::Measure { p: past_mark(cx, self.raw), text };
        let values = self.value_box(cx, circle);
        if let Some((c, r)) = circle {
            // The path the release draws: with `standardAnchors` off, the one with an anchor at each
            // point (from a center, at the one point on the outline).
            let path = if self.options.standard_anchors {
                shapes::ellipse(Rect::new(c.x - r, c.y - r, c.x + r, c.y + r)).to_bezpath()
            } else {
                let on_outline = if self.centered { points.get(1..).unwrap_or(&[]) } else { &points[..] };
                shapes::circle_with_anchors_at(c, r, on_outline).to_bezpath()
            };
            o.push(Overlay::Path { path, color, width: 1.0, dashed: preview_dashed(cx, r) });
            let opts = self.options;
            let lines = COLORS.get(opts.color).map_or(color, |(_, rgb)| *rgb);
            if opts.radii {
                // A circle drawn from its center has one radius, to the point on its outline.
                for p in points.iter().filter(|p| **p != c) {
                    o.push(Overlay::Line { a: c, b: *p, color: lines, dashed: false });
                }
            }
            if opts.center {
                let arm = cx.tol(CROSS_PX);
                o.push(Overlay::Line { a: c - Vec2::new(arm, 0.0), b: c + Vec2::new(arm, 0.0), color: lines, dashed: false });
                o.push(Overlay::Line { a: c - Vec2::new(0.0, arm), b: c + Vec2::new(0.0, arm), color: lines, dashed: false });
            }
            if self.pointer.is_some() && values.is_none() && cx.measurement_labels && opts.diameter {
                o.push(label(format!("D: {}", cx.len(2.0 * r))));
            }
        } else if let Some(p) = self.pointer.filter(|_| too_large(&points, self.centered, self.options.standard_anchors)) {
            o.push(Overlay::Label { p, text: "Circle too large".into(), color });
        } else if let Some(p) = self.pointer.filter(|_| self.first.is_none() && cx.measurement_labels) {
            o.push(label(cx.position_label(p)));
        }
        o.extend(values);
        // A pending second point uses the same resolved endpoint as the outline. A placed second
        // point in a three-point circle stays fixed while the third point follows the pointer.
        let second = self.second().map(|cached| self.reaimed(cx).unwrap_or(cached));
        for p in self.first.into_iter().chain(second) {
            o.push(Overlay::Anchor { p, color, filled: true, size: 6.0 });
        }
        o
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }

    fn options(&self) -> Value {
        let o = self.options;
        let color = COLORS.get(o.color).map_or("blue", |(name, _)| *name);
        json!({
            "center": o.center,
            "radii": o.radii,
            "diameter": o.diameter,
            "color": color,
            "standardAnchors": o.standard_anchors,
            "dragThird": o.drag_third,
            "fromCenter": o.from_center,
            "centerSize": if o.center_radius { "radius" } else { "diameter" },
            "roundSizes": o.round_sizes,
            "tangentToStartPath": o.tangent_to_start_path,
        })
    }

    /// Takes the values [`check_options`] takes.
    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        check_options(&Map::from_iter([(key.to_string(), value.clone())]))
    }

    /// Sets one option; a value the option does not take leaves it as it was. Switching
    /// `dragThird` drops the points placed so far; a circle being drawn keeps the `fromCenter` mode
    /// it started with. Another `centerSize` empties only the size cell, whose typed size was the
    /// other one, and keeps the angle.
    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "centerSize" {
            let radius = match value.as_str() {
                Some("radius") => true,
                Some("diameter") => false,
                _ => return,
            };
            if std::mem::replace(&mut self.options.center_radius, radius) != radius && self.centered && self.values.clear(SIZE) {
                // The pointer gives the size again, also before it moves.
                self.reaim = true;
            }
            return;
        }
        if key == "color" {
            if let Some(i) = value.as_str().and_then(|s| COLORS.iter().position(|(name, _)| *name == s)) {
                self.options.color = i;
            }
            return;
        }
        let Some(on) = value.as_bool() else { return };
        let was = self.options.drag_third;
        if let Some(switch) = self.options.switch(key) {
            // Round Sizes moves the second point the pointer gives, also before the pointer moves again.
            self.reaim |= key == "roundSizes" && *switch != on;
            *switch = on;
        }
        // A circle drawn from its center has no third point, so its center stays placed.
        if self.options.drag_third != was && !self.centered {
            self.clear();
        }
    }
}

#[cfg(test)]
mod tests;
