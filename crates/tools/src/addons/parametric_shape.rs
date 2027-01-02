//! Parametric Shape Tool (Path Precision Tools): shapes that stay editable as numbers. A drag from
//! the center draws one (`addon.pathtools.shape.create`). The drag's length sets its size and its
//! direction sets its rotation. Shift constrains a new shape's rotation to 45° steps. During the
//! drag, ↑/↓ change the kind's count or first value and ←/→ change its second value or corner radius.
//! A click selects a parametric shape and shows its handles (center, size, rotation, corner radius
//! and one of the kind's own), whose drags run
//! `addon.pathtools.shape.set`; a double-click on the canvas places one with the last settings.
//! With Shift held, the rotation handle counts the steps set by `rotationShiftStep` from upright.
//! Each gesture is one undo step. A new shape's center (from a press or a double-click) and the
//! point dragged out from it snap as a drawing tool's points do ([`DrawSnap`]), hovering before
//! the press too.
//!
//! A parametric shape is an ordinary path that keeps its numbers in one entry of its object data
//! ([`KEY`]) with a fingerprint of the outline they drew. Moved, turned or scaled by any tool it
//! stays editable ([`DrawnShape::recover`]); once its anchors are edited it is a plain path. A
//! slice is closed through the shape's center, or drawn open along the outline alone
//! ([`DrawnShape`]).

use craft_geom::{Affine, BezPath, PathData, Point};
use craft_pathops::addons::pathtools::shapes::fingerprint;
pub use craft_pathops::addons::pathtools::shapes::{MAX_COUNT, MAX_SIZE, MIN_COUNT, MIN_SIZE, ParametricShape, ShapeKind};
use serde_json::{Value, json};
use vectorcraft_doc::hit::hit_test;
pub use vectorcraft_doc::shape_data::KEY;
use vectorcraft_doc::shape_data::{self, MAX_STORED, SLICE_OPEN};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::guides::DrawSnap;
use crate::rotation_step::DEFAULT_SHIFT;
use crate::select::past_mark;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The tool's id.
pub const ID: &str = "parametricShape";
/// The undo steps' names.
pub const CREATE: &str = "Parametric Shape";
pub const EDIT: &str = "Edit Parametric Shape";
const BLUE: [u8; 3] = [0x4f, 0x9d, 0xff];
/// How far (px) the rotation handle stands above the shape.
const STEM_PX: f64 = 24.0;

/// A parametric shape and how its slice is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawnShape {
    /// Its numbers.
    pub shape: ParametricShape,
    /// Draw a slice without the straight edges to the shape's center (a ring's: across to its
    /// hole), as open paths along the outline. A shape that is not sliced is drawn whole either way.
    pub slice_open: bool,
}

impl DrawnShape {
    /// `shape` with its slice closed.
    pub fn closed(shape: ParametricShape) -> Self {
        Self { shape, slice_open: false }
    }

    /// The outline on the page; `None` when a number is out of range.
    pub fn path(&self) -> Option<PathData> {
        self.shape.path_with_open_slice(self.slice_open)
    }

    /// Is it cut as a slice that is drawn open?
    pub fn open_slice(&self) -> bool {
        self.slice_open && self.shape.sliced()
    }

    /// The shape `path` is when it is this shape's outline moved, turned or scaled. `moved` is the
    /// transform an open slice keeps ([`shape_data::moved`]); it counts only when it gives `path`.
    fn recover(&self, path: &PathData, moved: Affine) -> Option<Self> {
        let known = if self.open_slice() { self.shape.transformed_with_open_slice(path, moved, true) } else { None };
        let shape = known.or_else(|| self.shape.recover_with_open_slice(path, self.slice_open))?;
        Some(Self { shape, ..*self })
    }
}

/// `s` as commands take it.
pub fn to_json(s: &DrawnShape) -> Value {
    let DrawnShape { shape: s, slice_open } = s;
    json!({
        "kind": s.kind.id(), "center": [s.center.x, s.center.y], "width": s.width, "height": s.height,
        "rotation": s.rotation, "count": s.count, "a": s.a, "b": s.b, "radius": s.radius,
        "sliceStart": s.slice_start, "sliceEnd": s.slice_end, SLICE_OPEN: slice_open,
    })
}

/// `s` with the numbers `p` gives, as [`apply`] takes them, and its `sliceOpen`.
pub fn apply_drawn(s: DrawnShape, p: &Value) -> Result<DrawnShape, String> {
    let slice_open = match p.get(SLICE_OPEN) {
        Some(v) => v.as_bool().ok_or_else(|| format!("`{SLICE_OPEN}` must be true or false"))?,
        None => s.slice_open,
    };
    Ok(DrawnShape { shape: apply(s.shape, p)?, slice_open })
}

/// `s` with the numbers `p` gives (as [`to_json`] writes them; any left out stay as they are). A
/// new `kind` comes first, with its own defaults for what `p` leaves out. Every number is checked:
/// the error says which is wrong.
pub fn apply(mut s: ParametricShape, p: &Value) -> Result<ParametricShape, String> {
    let given = |key: &str| p.get(key).filter(|v| !v.is_null());
    let num = |key: &str| -> Result<Option<f64>, String> {
        given(key).map(|v| v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| format!("`{key}` must be a number"))).transpose()
    };
    if let Some(k) = given("kind") {
        let kind = k.as_str().and_then(ShapeKind::parse);
        s = s.with_kind(kind.ok_or("`kind` must be one of: rectangle, ellipse, polygon, star, ring, arrow, cross, heart, gear, bubble")?);
    }
    if let Some(c) = given("center") {
        let xy = c.as_array().filter(|a| a.len() == 2).and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
        let (x, y) = xy.ok_or("`center` must be [x, y]")?;
        s.center = Point::new(x, y);
    }
    let slots = [
        ("width", &mut s.width),
        ("height", &mut s.height),
        ("a", &mut s.a),
        ("b", &mut s.b),
        ("radius", &mut s.radius),
        ("sliceStart", &mut s.slice_start),
        ("sliceEnd", &mut s.slice_end),
    ];
    for (key, slot) in slots {
        if let Some(v) = num(key)? {
            *slot = v;
        }
    }
    if let Some(r) = num("rotation")? {
        s.rotation = craft_geom::normalize_deg(r);
    }
    if let Some(n) = num("count")? {
        if n.fract() != 0.0 || !(f64::from(MIN_COUNT)..=f64::from(MAX_COUNT)).contains(&n) {
            return Err("`count` must be a whole number from 3 to 1000".into());
        }
        s.count = n as u32;
    }
    s.check().map_err(|(key, lo, hi)| format!("`{key}` must be from {lo} to {hi}"))?;
    Ok(s)
}

/// What a parametric shape keeps in its object data ([`KEY`]): its numbers and the fingerprint of
/// `path`, the outline they drew. `sliceOpen` is kept only when it is on.
pub fn stored(s: &DrawnShape, path: &PathData) -> String {
    let mut v = to_json(s);
    if !s.slice_open
        && let Some(fields) = v.as_object_mut()
    {
        fields.remove(SLICE_OPEN);
    }
    v["fp"] = json!(format!("{:016x}", fingerprint(path)));
    v.to_string()
}

/// The parametric shape object `n` is, if it is one: a path (not a guide) with a [`KEY`] entry
/// whose fingerprint is its outline's, or which it is moved, turned or scaled. `None` for any
/// other object, a damaged entry, or a path whose anchors were edited since.
pub fn read_drawn(n: &Node) -> Option<DrawnShape> {
    let NodeKind::Path { path, guide: false, .. } = &n.kind else { return None };
    let (_, text) = n.extras().attrs.as_deref()?.data.iter().find(|(k, _)| k == KEY)?;
    if text.len() > MAX_STORED {
        return None;
    }
    let v: Value = serde_json::from_str(text).ok()?;
    let s = apply_drawn(DrawnShape::closed(ParametricShape::new(ShapeKind::Polygon, Point::ZERO, 100.0, 100.0)), &v).ok()?;
    let fp = v.get("fp").and_then(Value::as_str).and_then(|f| u64::from_str_radix(f, 16).ok())?;
    let moved = shape_data::moved(&v)?;
    // A straight open slice stretched along or across its line can have the same outline with other numbers.
    let as_drawn = fp == fingerprint(path) && (moved == Affine::IDENTITY || !s.open_slice());
    if as_drawn { Some(s) } else { s.recover(path, moved) }
}

/// The numbers of the parametric shape object `n` is ([`read_drawn`]).
pub fn read(n: &Node) -> Option<ParametricShape> {
    read_drawn(n).map(|s| s.shape)
}

/// The values the arrow keys change while drawing: ↑/↓ the first, ←/→ the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Count,
    A,
    B,
    Radius,
}

/// The kind's (↑/↓, ←/→) values.
fn arrow_fields(kind: ShapeKind) -> (Option<Field>, Option<Field>) {
    match kind {
        ShapeKind::Rectangle => (None, Some(Field::Radius)),
        ShapeKind::Ellipse => (None, None),
        ShapeKind::Polygon => (Some(Field::Count), Some(Field::Radius)),
        ShapeKind::Star | ShapeKind::Gear => (Some(Field::Count), Some(Field::A)),
        ShapeKind::Ring => (Some(Field::A), None),
        ShapeKind::Arrow | ShapeKind::Cross | ShapeKind::Heart | ShapeKind::Bubble => (Some(Field::A), Some(Field::B)),
    }
}

/// `s` with `field` one step up (`up`) or down: a count by one, a value by 5 % of its range, the
/// corner radius by `step` pt; each kept within its range.
fn stepped(mut s: ParametricShape, field: Field, up: bool, step: f64) -> ParametricShape {
    let sign = if up { 1.0 } else { -1.0 };
    let value = |v: f64, slot: usize| match s.kind.values().get(slot).copied().flatten() {
        Some(r) => (v + sign * 0.05 * (r.max - r.min)).clamp(r.min, r.max),
        None => v,
    };
    match field {
        Field::Count => s.count = if up { (s.count + 1).min(MAX_COUNT) } else { s.count.saturating_sub(1).max(MIN_COUNT) },
        Field::A => s.a = value(s.a, 0),
        Field::B => s.b = value(s.b, 1),
        Field::Radius => s.radius = (s.radius + sign * step).clamp(0.0, MAX_SIZE),
    }
    s
}

/// The handles of a selected shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grip {
    /// The centre: moves the shape.
    Move,
    /// The box's lower right corner: sizes it about its centre (Shift keeps its proportions).
    Size,
    /// Above the top: turns it (Shift: steps of [`ToolContext::rotation_shift_step`]).
    Rotate,
    /// On the box's top edge, the radius in from its left end: the corner radius.
    Corner,
    /// One of the kind's own values, where it shows.
    Value,
    SliceStart,
    SliceEnd,
}

/// Where the kind's own value handle is, in the shape's unit box (−1..1 each way, y down).
fn value_spot(s: &ParametricShape) -> Option<Point> {
    let n = f64::from(s.count.max(1));
    Some(match s.kind {
        ShapeKind::Star => {
            let (sn, cs) = (std::f64::consts::PI / n).sin_cos();
            Point::new(s.a * sn, -s.a * cs)
        }
        ShapeKind::Ring => Point::new(0.0, -s.a),
        ShapeKind::Gear => Point::new(0.0, -(1.0 - s.a)),
        ShapeKind::Arrow => Point::new(1.0, -1.0 + 2.0 * s.a),
        ShapeKind::Cross => Point::new(-1.0, s.a * (1.0 - s.b)),
        ShapeKind::Heart => Point::new(0.0, -1.0 + s.a),
        ShapeKind::Bubble => Point::new(s.b, 1.0),
        ShapeKind::Rectangle | ShapeKind::Ellipse | ShapeKind::Polygon => return None,
    })
}

/// `s` with its own value set from the handle dragged to `u` (unit box), within its range.
fn value_from(mut s: ParametricShape, u: Point) -> ParametricShape {
    let clamp = |v: f64, slot: usize| s.kind.values().get(slot).copied().flatten().map_or(v, |r| v.clamp(r.min, r.max));
    match s.kind {
        ShapeKind::Star | ShapeKind::Ring => s.a = clamp(u.to_vec2().hypot(), 0),
        ShapeKind::Gear => s.a = clamp(1.0 - u.to_vec2().hypot(), 0),
        ShapeKind::Arrow => s.a = clamp((u.y + 1.0) / 2.0, 0),
        ShapeKind::Cross => s.a = clamp(u.y / (1.0 - s.b).max(1e-9), 0),
        ShapeKind::Heart => s.a = clamp(u.y + 1.0, 0),
        ShapeKind::Bubble => s.b = clamp(u.x, 1),
        ShapeKind::Rectangle | ShapeKind::Ellipse | ShapeKind::Polygon => {}
    }
    s
}

/// The handles of `s` and where they are on the page.
fn grips(cx: &ToolContext, s: &ParametricShape) -> impl Iterator<Item = (Grip, Point)> {
    let (f, rx, ry) = (s.frame(), s.width / 2.0, s.height / 2.0);
    let slice = |grip, degrees: f64, padding| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        (grip, f * Point::new(sin * (rx + cx.tol(padding)), -cos * (ry + cx.tol(padding))))
    };
    [
        Some((Grip::Move, s.center)),
        Some((Grip::Size, f * Point::new(rx, ry))),
        Some((Grip::Rotate, f * Point::new(0.0, -ry - cx.tol(STEM_PX)))),
        s.kind.rounds().then(|| (Grip::Corner, f * Point::new(-rx + s.radius.min(rx), -ry))),
        value_spot(s).map(|u| (Grip::Value, f * Point::new(u.x * rx, u.y * ry))),
        s.kind.slices().then(|| slice(Grip::SliceStart, s.slice_start, STEM_PX + 16.0)),
        s.kind.slices().then(|| slice(Grip::SliceEnd, s.slice_end, STEM_PX + 32.0)),
    ]
    .into_iter()
    .flatten()
}

/// The angle (degrees clockwise from straight up) of `p` seen from `c`; with a `step`, the nearest of its steps from
/// straight up ([`crate::rotation_step::nearest`]).
fn angle(c: Point, p: Point, step: Option<f64>) -> f64 {
    let d = p - c;
    let deg = d.x.atan2(-d.y).to_degrees();
    craft_geom::normalize_deg(step.map_or(deg, |step| crate::rotation_step::nearest(deg, step)))
}

/// A drag under way.
#[derive(Clone, Debug, PartialEq)]
enum Drag {
    /// Drawing a shape out from its centre.
    Create { center: Point, from: Point },
    /// Dragging a handle of shape `id`, which was `shape` when the drag began at `from`.
    Edit { id: NodeId, shape: ParametricShape, grip: Grip, from: Point, scale: f64 },
}

pub struct ParametricShapeTool {
    /// What the next shape is (its kind and numbers, and the size and rotation a double-click
    /// gives it: the last drawn one's).
    next: ParametricShape,
    /// Whether the next shape's slice is drawn open ([`DrawnShape::slice_open`]).
    slice_open: bool,
    drag: Option<Drag>,
    /// Where the pointer last was during the drag, and the keys held.
    last: (Point, Mods),
    /// The step (degrees) that Shift turns the rotation handle in.
    shift_step: f64,
    /// Where it was before snapping: the label shows beside it.
    raw: Point,
    /// Smart Guides for a new shape's center and the point dragged out from it.
    snap: DrawSnap,
}

impl Default for ParametricShapeTool {
    fn default() -> Self {
        Self {
            next: ParametricShape::new(ShapeKind::Polygon, Point::ZERO, 100.0, 100.0),
            slice_open: false,
            drag: None,
            last: (Point::ZERO, Mods::default()),
            shift_step: DEFAULT_SHIFT,
            raw: Point::ZERO,
            snap: DrawSnap::default(),
        }
    }
}

/// The one selected object when it is an editable parametric shape.
fn selected(cx: &ToolContext) -> Option<(NodeId, ParametricShape)> {
    let [id] = cx.selection.objects.as_slice() else { return None };
    let s = read(cx.doc.node(*id)?)?;
    cx.doc.is_editable(*id).then_some((*id, s))
}

/// The editable parametric shape under `p`.
fn shape_at(cx: &ToolContext, p: Point) -> Option<NodeId> {
    let id = hit_test(cx.doc, p, cx.hit_options())?.leaf;
    (cx.doc.is_editable(id) && read(cx.doc.node(id)?).is_some()).then_some(id)
}

impl ParametricShapeTool {
    /// The next shape and how its slice is drawn.
    fn next_drawn(&self) -> DrawnShape {
        DrawnShape { shape: self.next, slice_open: self.slice_open }
    }

    /// The shape a drag to `p` with `mods` makes, and the command that makes it.
    fn shaped(&self, drag: &Drag, p: Point, mods: Mods) -> (&'static str, ParametricShape, Option<NodeId>) {
        let fit = |v: f64| v.clamp(MIN_SIZE, MAX_SIZE);
        match *drag {
            Drag::Create { center, .. } => {
                let r = center.distance(p);
                let aspect = self.next.width / self.next.height;
                let s = ParametricShape {
                    center,
                    width: fit(2.0 * r * aspect),
                    height: fit(2.0 * r),
                    // The drag draws the shape, so Shift keeps the steps drawing has.
                    rotation: angle(center, p, mods.shift.then_some(DEFAULT_SHIFT)),
                    ..self.next
                };
                ("addon.pathtools.shape.create", s, None)
            }
            Drag::Edit { id, shape: s, grip, from, scale } => {
                let local = s.frame().inverse() * p;
                let (rx, ry) = (s.width / 2.0, s.height / 2.0);
                let out = match grip {
                    Grip::Move => ParametricShape { center: s.center + (p - from), ..s },
                    Grip::Size if mods.shift => {
                        let k = (local.x.abs() / rx).max(local.y.abs() / ry);
                        ParametricShape { width: fit(s.width * k), height: fit(s.height * k), ..s }
                    }
                    Grip::Size => ParametricShape { width: fit(2.0 * local.x.abs()), height: fit(2.0 * local.y.abs()), ..s },
                    Grip::Rotate => ParametricShape { rotation: angle(s.center, p, mods.shift.then_some(self.shift_step)), ..s },
                    Grip::Corner => ParametricShape { radius: (local.x + rx).clamp(0.0, rx.min(MAX_SIZE)), ..s },
                    Grip::Value => value_from(s, Point::new(local.x / rx, local.y / ry)),
                    Grip::SliceStart | Grip::SliceEnd => {
                        let start = grip == Grip::SliceStart;
                        let padding = if start { STEM_PX + 16.0 } else { STEM_PX + 32.0 };
                        let local_from = s.frame().inverse() * from;
                        let bearing = |p: Point| (p.x / (rx + padding * scale)).atan2(-p.y / (ry + padding * scale)).to_degrees();
                        let initial = if start { s.slice_start } else { s.slice_end };
                        let degrees = initial + bearing(local) - bearing(local_from);
                        let degrees = (if mods.shift { (degrees / 45.0).round() * 45.0 } else { degrees }).rem_euclid(360.0);
                        if start { ParametricShape { slice_start: degrees, ..s } } else { ParametricShape { slice_end: degrees, ..s } }
                    }
                };
                ("addon.pathtools.shape.set", out, Some(id))
            }
        }
    }

    /// The preview of the drag under way at the pointer's last place.
    fn preview(&self) -> Option<Action> {
        let drag = self.drag.as_ref()?;
        let (cmd, s, id) = self.shaped(drag, self.last.0, self.last.1);
        let mut p = to_json(&DrawnShape { shape: s, slice_open: self.slice_open });
        if let Some(id) = id {
            p["id"] = json!(id.0);
            // A handle's drag keeps the shape's own open or closed slice.
            if let Some(params) = p.as_object_mut() {
                params.remove(SLICE_OPEN);
            }
        }
        Some(Action::Preview(cmd.into(), p))
    }

    /// Show the Smart Guides of a new shape's center at `p`, the pointer hovering; none over a
    /// handle of the selected shape or over a parametric shape, where a press does not draw.
    fn hover(&mut self, cx: &ToolContext, p: Point) {
        let tol = cx.point_tol();
        let on_grip = selected(cx).is_some_and(|(_, s)| grips(cx, &s).any(|(_, at)| at.distance(p) <= tol));
        if on_grip || shape_at(cx, p).is_some() {
            self.snap.clear();
        } else {
            self.snap.hover(cx, p, &[], None);
        }
    }
}

impl Tool for ParametricShapeTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if ev.kind == PointerKind::Move && self.drag.is_none() {
            self.hover(cx, ev.pos);
        }
        self.raw = ev.pos;
        match ev.kind {
            PointerKind::Move | PointerKind::TripleClick => vec![],
            PointerKind::Down => {
                let tol = cx.point_tol();
                let grip = selected(cx).and_then(|(id, s)| {
                    let near = grips(cx, &s).filter(|(_, at)| at.distance(ev.pos) <= tol);
                    near.min_by(|a, b| a.1.distance(ev.pos).total_cmp(&b.1.distance(ev.pos))).map(|(g, _)| (id, s, g))
                });
                if let Some((id, shape, grip)) = grip {
                    self.snap.clear();
                    self.drag = Some(Drag::Edit { id, shape, grip, from: ev.pos, scale: cx.tol(1.0) });
                    self.last = (ev.pos, ev.mods);
                    return vec![Action::Begin(EDIT.into())];
                }
                if let Some(id) = shape_at(cx, ev.pos) {
                    self.snap.clear();
                    return if cx.selection.objects == [id] { vec![] } else { vec![Action::Exec("select.set".into(), json!({ "ids": [id.0] }))] };
                }
                let center = self.snap.press(cx, ev.pos, &[], None);
                self.drag = Some(Drag::Create { center, from: ev.pos });
                self.last = (center, ev.mods);
                vec![Action::Begin(CREATE.into())]
            }
            PointerKind::Drag | PointerKind::Up => {
                if self.drag.is_none() {
                    return vec![];
                }
                // The point a new shape is dragged out to snaps; a handle's drag does not.
                let pos = if matches!(self.drag, Some(Drag::Create { .. })) { self.snap.drag(cx, ev.pos, None) } else { ev.pos };
                if ev.kind == PointerKind::Drag || pos != self.last.0 {
                    self.shift_step = cx.rotation_shift_step;
                }
                self.last = (pos, ev.mods);
                let Some(preview) = self.preview() else { return vec![] };
                if ev.kind == PointerKind::Drag {
                    return vec![preview];
                }
                self.snap.clear();
                let Some(drag) = self.drag.take() else { return vec![] };
                match drag {
                    // A click draws nothing (a double-click places a shape), even when its center
                    // snapped a few pixels from where it was pressed.
                    Drag::Create { from, .. } if from.distance(ev.pos) <= cx.tol(2.0) => vec![Action::Cancel],
                    Drag::Create { .. } => {
                        if let Action::Preview(_, p) = &preview
                            && let Ok(s) = apply(self.next, p)
                        {
                            self.next = ParametricShape { center: Point::ZERO, ..s };
                        }
                        vec![preview, Action::Commit]
                    }
                    Drag::Edit { from, .. } if from == ev.pos => vec![Action::Cancel],
                    Drag::Edit { .. } => vec![preview, Action::Commit],
                }
            }
            PointerKind::DoubleClick => {
                if self.drag.is_some() {
                    return vec![];
                }
                if let Some((id, shape)) = selected(cx)
                    && let Some((Grip::SliceStart | Grip::SliceEnd, _)) = grips(cx, &shape)
                        .filter(|(_, at)| at.distance(ev.pos) <= cx.point_tol())
                        .min_by(|a, b| a.1.distance(ev.pos).total_cmp(&b.1.distance(ev.pos)))
                {
                    return if shape.slice_start != 0.0 || shape.slice_end != 0.0 {
                        vec![Action::Exec("addon.pathtools.shape.set".into(), json!({"id":id.0,"sliceStart":0.0,"sliceEnd":0.0}))]
                    } else {
                        vec![]
                    };
                }
                if shape_at(cx, ev.pos).is_some() {
                    return vec![];
                }
                let mut s = self.next_drawn();
                s.shape.center = self.snap.press(cx, ev.pos, &[], None);
                self.snap.clear();
                vec![Action::Exec("addon.pathtools.shape.create".into(), to_json(&s))]
            }
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.drag.take().is_some() {
            self.snap.clear();
            return vec![Action::Cancel];
        }
        if !matches!(self.drag, Some(Drag::Create { .. })) {
            return vec![];
        }
        let (primary, secondary) = arrow_fields(self.next.kind);
        let (field, up) = match key {
            ToolKey::Up => (primary, true),
            ToolKey::Down => (primary, false),
            ToolKey::Right => (secondary, true),
            ToolKey::Left => (secondary, false),
            _ => return vec![],
        };
        let Some(field) = field else { return vec![] };
        self.next = stepped(self.next, field, up, cx.keyboard_increment.max(0.01));
        self.preview().into_iter().collect()
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        match self.drag {
            Some(Drag::Create { .. }) => matches!(key, ToolKey::Up | ToolKey::Down | ToolKey::Left | ToolKey::Right | ToolKey::Escape),
            Some(Drag::Edit { .. }) => key == ToolKey::Escape,
            None => false,
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if let Some(drag @ Drag::Create { .. }) = &self.drag {
            let (_, s, _) = self.shaped(drag, self.last.0, self.last.1);
            let text = format!("{}\nAngle: {:.1}°", cx.size_label(s.width, s.height), s.rotation);
            let mut out = self.snap.guides().to_vec();
            out.push(Overlay::Measure { p: past_mark(cx, self.raw), text });
            return out;
        }
        // The hovering pointer's Smart Guides, then the selected shape's box and handles.
        let mut out = self.snap.guides().to_vec();
        let Some((_, s)) = selected(cx) else { return out };
        let (rx, ry) = (s.width / 2.0, s.height / 2.0);
        let mut bp = BezPath::new();
        let f: Affine = s.frame();
        let corners = [(-rx, -ry), (rx, -ry), (rx, ry), (-rx, ry)].map(|(x, y)| f * Point::new(x, y));
        for (i, p) in corners.iter().enumerate() {
            if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
        }
        bp.close_path();
        out.push(Overlay::Path { path: bp, color: BLUE, width: 1.0, dashed: true });
        for (grip, p) in grips(cx, &s) {
            if grip == Grip::Rotate {
                out.push(Overlay::Line { a: f * Point::new(0.0, -ry), b: p, color: BLUE, dashed: false });
            }
            out.push(match grip {
                Grip::Move | Grip::Size => Overlay::Anchor { p, color: BLUE, filled: grip == Grip::Move, size: 7.0 },
                Grip::Rotate => Overlay::Handle { p, color: BLUE },
                Grip::SliceStart | Grip::SliceEnd => Overlay::CurvePoint { p, color: BLUE, filled: grip == Grip::SliceStart, size: 7.0 },
                Grip::Corner | Grip::Value => Overlay::CurvePoint { p, color: BLUE, filled: grip == Grip::Value, size: 7.0 },
            });
        }
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::ParametricShape
    }

    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<crate::HoverTarget> {
        self.snap.hover_object(cx, p)
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.drag.is_none() {
            self.snap.clear();
        }
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.snap.clear();
        vec![]
    }

    /// The next shape's numbers (its size and rotation are a double-click's).
    fn options(&self) -> Value {
        let mut v = to_json(&self.next_drawn());
        if let Some(o) = v.as_object_mut() {
            o.remove("center");
        }
        v
    }

    fn set_option(&mut self, key: &str, v: &Value) {
        if key != "center"
            && let Ok(s) = apply_drawn(self.next_drawn(), &json!({ key: v }))
        {
            (self.next, self.slice_open) = (s.shape, s.slice_open);
        }
    }

    /// The numbers [`Self::options`] shows, each as [`apply`] checks it; null is not a value.
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        if self.options().get(key).is_none() {
            return Err(crate::option_check::unknown(key));
        }
        if v.is_null() {
            return Err(format!("`{key}` must not be null"));
        }
        apply_drawn(self.next_drawn(), &json!({ key: v })).map(|_| ())
    }

    /// The options together, as [`apply`] takes them: a `kind` given with them sets the kind
    /// first, and the other values are checked against that kind's ranges.
    fn check_options(&self, values: &serde_json::Map<String, Value>) -> Result<(), String> {
        let options = self.options();
        for (key, v) in values {
            if options.get(key).is_none() {
                return Err(crate::option_check::unknown(key));
            }
            if v.is_null() {
                return Err(format!("`{key}` must not be null"));
            }
        }
        apply_drawn(self.next_drawn(), &Value::Object(values.clone())).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use craft_geom::Vec2;
    use vectorcraft_doc::{Appearance, Document, Selection};

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    /// A document with a parametric star about (250, 250), 100 × 100: the document and its id.
    fn doc_with_star() -> (Document, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let s = ParametricShape::new(ShapeKind::Star, Point::new(250.0, 250.0), 100.0, 100.0);
        let path = s.path().unwrap();
        let mut n = Node::path(id, path.clone(), Appearance::default_art());
        n.edit_attrs(|a| a.data.push((KEY.into(), stored(&DrawnShape::closed(s), &path))));
        d.insert(Some(l), 0, n).unwrap();
        (d, id)
    }

    fn preview_of(acts: &[Action]) -> (String, Value) {
        match acts.first() {
            Some(Action::Preview(c, p)) => (c.clone(), p.clone()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn leaving_the_canvas_clears_parametric_shape_hover_guides() {
        let (d, _) = doc_with_rect();
        let (sel, paint) = (Selection::default(), paint());
        let c = cx(&d, &sel, &paint);
        let mut tool = ParametricShapeTool::default();
        let labeled = |t: &ParametricShapeTool| {
            t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(100.0, 100.0) && text == "anchor"))
        };
        tool.pointer(&c, &ev(PointerKind::Move, 98.0, 102.0));
        assert!(labeled(&tool));
        tool.hover_ended(&c);
        assert!(tool.overlays(&c).is_empty());
        tool.pointer(&c, &ev(PointerKind::Move, 98.0, 102.0));
        assert!(labeled(&tool), "returning to the canvas shows the current target");
    }

    #[test]
    fn a_drag_from_the_centre_draws_sized_and_turned_and_arrows_change_its_numbers() {
        let (d, _) = doc_with_rect();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let mut t = ParametricShapeTool::default();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0)), vec![Action::Begin(CREATE.into())]);
        // 40 pt to the right: 80 across, turned a quarter clockwise.
        let acts = t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 300.0));
        let (cmd, p) = preview_of(&acts);
        assert_eq!(cmd, "addon.pathtools.shape.create");
        assert_eq!(
            (p["kind"].clone(), p["center"].clone(), p["width"].clone(), p["rotation"].clone()),
            (json!("polygon"), json!([300.0, 300.0]), json!(80.0), json!(90.0))
        );
        assert!(t.claims_key(&cx, ToolKey::Up) && t.busy());
        // ↑ adds a side, ← takes a point off the corner radius (none left: stays 0), → adds one.
        let (_, p) = preview_of(&t.key(&cx, ToolKey::Up, Mods::default()));
        assert_eq!(p["count"], json!(7));
        let (_, p) = preview_of(&t.key(&cx, ToolKey::Right, Mods::default()));
        assert_eq!(p["radius"], json!(1.0));
        // Shift turns in 45° steps.
        let shifted = ev(PointerKind::Drag, 340.0, 290.0).with_mods(Mods { shift: true, ..Mods::default() });
        let (_, p) = preview_of(&t.pointer(&cx, &shifted));
        assert_eq!(p["rotation"], json!(90.0));
        let up = t.pointer(&cx, &ev(PointerKind::Up, 300.0, 250.0));
        assert!(
            matches!(up.as_slice(), [Action::Preview(_, p), Action::Commit] if p["rotation"] == json!(0.0) && p["height"] == json!(100.0)),
            "{up:?}"
        );
        assert!(!t.busy() && !t.claims_key(&cx, ToolKey::Up), "arrows nudge again");
        // The next shape remembers the numbers; a double-click places it.
        assert_eq!((t.options()["count"].clone(), t.options()["radius"].clone()), (json!(7), json!(1.0)));
        let acts = t.pointer(&cx, &ev(PointerKind::DoubleClick, 50.0, 400.0));
        let [Action::Exec(cmd, p)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(
            (cmd.as_str(), p["center"].clone(), p["count"].clone(), p["height"].clone()),
            ("addon.pathtools.shape.create", json!([50.0, 400.0]), json!(7), json!(100.0))
        );
        // A click without a drag draws nothing; Escape drops a drag.
        t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0)), vec![Action::Cancel]);
        t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert_eq!(t.cursor(&cx, Point::ZERO, Mods::default()), Cursor::ParametricShape);
    }

    #[test]
    fn each_kinds_arrow_keys_step_within_range() {
        let s = ParametricShape::new(ShapeKind::Star, Point::ZERO, 10.0, 10.0);
        assert_eq!(stepped(s, Field::Count, false, 1.0).count, 4);
        assert_eq!(stepped(ParametricShape { count: 3, ..s }, Field::Count, false, 1.0).count, 3);
        assert_eq!(stepped(ParametricShape { count: MAX_COUNT, ..s }, Field::Count, true, 1.0).count, MAX_COUNT);
        assert!((stepped(s, Field::A, true, 1.0).a - 0.5495).abs() < 1e-9);
        assert_eq!(stepped(ParametricShape { a: 1.0, ..s }, Field::A, true, 1.0).a, 1.0);
        for kind in ShapeKind::ALL {
            let (up, side) = arrow_fields(kind);
            let s = ParametricShape::new(kind, Point::ZERO, 10.0, 10.0);
            for f in [up, side].into_iter().flatten() {
                assert_eq!(stepped(s, f, true, 1.0).check(), Ok(()), "{kind:?} {f:?}");
                assert_eq!(stepped(s, f, false, 1.0).check(), Ok(()), "{kind:?} {f:?}");
            }
        }
    }

    #[test]
    fn a_click_selects_a_shape_and_its_handles_drag_into_set() {
        let (d, id) = doc_with_star();
        let p = paint();
        let none = Selection::default();
        let mut t = ParametricShapeTool::default();
        let acts = t.pointer(&cx(&d, &none, &p), &ev(PointerKind::Down, 250.0, 250.0));
        assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({ "ids": [id.0] }))]);
        assert!(t.overlays(&cx(&d, &none, &p)).is_empty());
        let mut sel = Selection::default();
        sel.set([id]);
        let mut cx = cx(&d, &sel, &p);
        let ov = t.overlays(&cx);
        assert!(matches!(ov.first(), Some(Overlay::Path { dashed: true, .. })) && ov.len() >= 6, "{ov:?}");
        // The size handle, at the box's lower right corner: 150 × 120 now.
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0)), vec![Action::Begin(EDIT.into())]);
        let (cmd, p) = preview_of(&t.pointer(&cx, &ev(PointerKind::Drag, 325.0, 310.0)));
        assert_eq!(
            (cmd.as_str(), p["id"].clone(), p["width"].clone(), p["height"].clone()),
            ("addon.pathtools.shape.set", json!(id.0), json!(150.0), json!(120.0))
        );
        assert!(matches!(t.pointer(&cx, &ev(PointerKind::Up, 325.0, 310.0)).as_slice(), [Action::Preview(..), Action::Commit]));
        // The centre moves it.
        t.pointer(&cx, &ev(PointerKind::Down, 251.0, 249.0));
        let (_, p) = preview_of(&t.pointer(&cx, &ev(PointerKind::Drag, 261.0, 229.0)));
        assert_eq!(p["center"], json!([260.0, 230.0]));
        t.key(&cx, ToolKey::Escape, Mods::default());
        // The rotation handle above the top.
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 200.0 - STEM_PX));
        let (_, p) = preview_of(&t.pointer(&cx, &ev(PointerKind::Drag, 350.0, 250.0)));
        assert_eq!(p["rotation"], json!(90.0));
        // Shift turns it in the steps of the preference, 45° when none is set: the pointer is at 63.4°.
        let shifted = ev(PointerKind::Drag, 350.0, 200.0).with_mods(Mods { shift: true, ..Mods::default() });
        for (step, want) in [(DEFAULT_SHIFT, 45.0), (15.0, 60.0)] {
            cx.rotation_shift_step = step;
            let (_, p) = preview_of(&t.pointer(&cx, &shifted));
            assert_eq!(p["rotation"], json!(want), "{step}");
        }
        t.key(&cx, ToolKey::Escape, Mods::default());
        // The star's inner radius, on its first inner corner.
        let inner = Point::new(250.0, 250.0) + Vec2::new((36f64).to_radians().sin(), -(36f64).to_radians().cos()) * 25.0;
        t.pointer(&cx, &ev(PointerKind::Down, inner.x, inner.y));
        let (_, p) = preview_of(&t.pointer(&cx, &ev(PointerKind::Drag, 250.0, 210.0)));
        assert!((p["a"].as_f64().unwrap() - 0.8).abs() < 1e-9, "{p}");
        t.key(&cx, ToolKey::Escape, Mods::default());
        // The corner radius on the top edge.
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0));
        let (_, p) = preview_of(&t.pointer(&cx, &ev(PointerKind::Drag, 212.0, 200.0)));
        assert_eq!(p["radius"], json!(12.0));
        // Pressing and letting go of a handle without moving changes nothing.
        t.key(&cx, ToolKey::Escape, Mods::default());
        t.pointer(&cx, &ev(PointerKind::Down, 300.0, 300.0));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 300.0)), vec![Action::Cancel]);
        // A double-click on a shape places none.
        assert!(t.pointer(&cx, &ev(PointerKind::DoubleClick, 250.0, 250.0)).is_empty());
    }

    /// The rotation handle keeps the preview at the same position and uses the current Shift step at a new position.
    #[test]
    fn the_rotation_handle_keeps_the_last_shift_step_on_release() {
        let (d, id) = doc_with_star();
        let mut sel = Selection::default();
        sel.set([id]);
        let p = paint();
        let mut cx = cx(&d, &sel, &p);
        let mut tool = ParametricShapeTool::default();
        let shift = Mods { shift: true, ..Mods::default() };
        for (release_y, want) in [(200.0, 60.0), (190.0, 45.0)] {
            tool.pointer(&cx, &ev(PointerKind::Down, 250.0, 200.0 - STEM_PX));
            cx.rotation_shift_step = 15.0;
            let drag = tool.pointer(&cx, &ev(PointerKind::Drag, 350.0, 200.0).with_mods(shift));
            assert_eq!(preview_of(&drag).1["rotation"], json!(60.0));

            cx.rotation_shift_step = 45.0;
            let up = tool.pointer(&cx, &ev(PointerKind::Up, 350.0, release_y).with_mods(shift));
            assert_eq!(preview_of(&up).1["rotation"], json!(want));
            assert_eq!(up.last(), Some(&Action::Commit));
        }
    }

    #[test]
    fn slice_handles_snap_clear_and_preserve_no_move() {
        let (mut d, id) = doc_with_star();
        let shape = ParametricShape { slice_end: 90.0, rotation: 30.0, width: 140.0, ..read(d.node(id).unwrap()).unwrap() };
        let path = shape.path().unwrap();
        let node = d.node_mut(id).unwrap();
        *node = Node::path(id, path.clone(), Appearance::default_art());
        node.edit_attrs(|a| a.data.push((KEY.into(), stored(&DrawnShape::closed(shape), &path))));
        let mut sel = Selection::default();
        sel.set([id]);
        let paint = paint();
        let cx = cx(&d, &sel, &paint);
        let at = |want| grips(&cx, &shape).find(|(grip, _)| *grip == want).unwrap().1;
        let mut tool = ParametricShapeTool::default();
        let start = at(Grip::SliceStart);
        let end = at(Grip::SliceEnd);
        let pointer = |kind, p: Point| ev(kind, p.x, p.y);
        assert_eq!(tool.pointer(&cx, &pointer(PointerKind::Down, start)), vec![Action::Begin(EDIT.into())]);
        assert_eq!(tool.pointer(&cx, &pointer(PointerKind::Up, start)), vec![Action::Cancel]);

        tool.pointer(&cx, &pointer(PointerKind::Down, end));
        let pad = cx.tol(STEM_PX + 32.0);
        let (sin, cos) = 263.0_f64.to_radians().sin_cos();
        let target = shape.frame() * Point::new(sin * (70.0 + pad), -cos * (50.0 + pad));
        let drag = pointer(PointerKind::Drag, target).with_mods(Mods { shift: true, ..Mods::default() });
        let (_, preview) = preview_of(&tool.pointer(&cx, &drag));
        assert_eq!(preview["sliceEnd"], json!(270.0));
        assert_eq!(preview["sliceStart"], json!(0.0));
        assert_eq!(tool.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert_eq!(
            tool.pointer(&cx, &pointer(PointerKind::DoubleClick, end)),
            vec![Action::Exec("addon.pathtools.shape.set".into(), json!({"id":id.0,"sliceStart":0.0,"sliceEnd":0.0}))]
        );
    }

    #[test]
    fn stored_numbers_are_read_back_only_while_the_path_is_the_shape() {
        let (mut d, id) = doc_with_star();
        let s = read(d.node(id).unwrap()).unwrap();
        assert_eq!((s.kind, s.center, s.count), (ShapeKind::Star, Point::new(250.0, 250.0), 5));
        // Moved: still the shape, about its new centre.
        d.node_mut(id).unwrap().path_data_mut().unwrap().transform(Affine::translate((10.0, 0.0)));
        assert_eq!(read(d.node(id).unwrap()).map(|s| s.center), Some(Point::new(260.0, 250.0)));
        // An anchor moved: a plain path.
        d.node_mut(id).unwrap().path_data_mut().unwrap().anchor_mut(0, 2).unwrap().p.x += 3.0;
        assert_eq!(read(d.node(id).unwrap()), None);
        // Damaged entries are no shape.
        for bad in ["", "{", "[]", r#"{"kind":"blob"}"#, r#"{"kind":"star","count":5000,"fp":"0"}"#, r#"{"kind":"star"}"#] {
            let mut n = d.node(id).unwrap().clone();
            n.edit_attrs(|a| a.data = vec![(KEY.into(), bad.into())]);
            assert_eq!(read(&n), None, "{bad}");
        }
        let plain = Node::path(NodeId(99), PathData::default(), Appearance::default_art());
        assert_eq!(read(&plain), None);
    }

    #[test]
    fn options_set_the_next_shape_and_refuse_bad_values() {
        let mut t = ParametricShapeTool::default();
        t.set_option("kind", &json!("gear"));
        t.set_option("count", &json!(20));
        t.set_option("count", &json!(5000));
        t.set_option("a", &json!(0.3));
        t.set_option("width", &json!(-4));
        t.set_option("kind", &json!("cloud"));
        let o = t.options();
        assert_eq!((o["kind"].clone(), o["count"].clone(), o["a"].clone(), o["width"].clone()), (json!("gear"), json!(20), json!(0.3), json!(100.0)));
        assert!(o.get("center").is_none());
        assert!(apply(t.next, &json!({"center": [1, "x"]})).is_err());
        assert_eq!(apply(t.next, &json!({"rotation": 450})).map(|s| s.rotation), Ok(90.0));
    }

    #[test]
    fn the_open_slice_option_goes_to_new_shapes_and_not_to_a_handles_drag() {
        let (d, id) = doc_with_star();
        let (none, p) = (Selection::default(), paint());
        let mut t = ParametricShapeTool::default();
        assert_eq!(t.options()["sliceOpen"], json!(false));
        assert!(t.check_option("sliceOpen", &json!("yes")).is_err());
        t.set_option("sliceOpen", &json!("yes"));
        assert_eq!(t.options()["sliceOpen"], json!(false));
        t.set_option("sliceOpen", &json!(true));
        let c = cx(&d, &none, &p);
        let acts = t.pointer(&c, &ev(PointerKind::DoubleClick, 50.0, 400.0));
        let [Action::Exec(_, placed)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(placed["sliceOpen"], json!(true));
        t.pointer(&c, &ev(PointerKind::Down, 50.0, 50.0));
        let (_, drawn) = preview_of(&t.pointer(&c, &ev(PointerKind::Drag, 80.0, 50.0)));
        assert_eq!(drawn["sliceOpen"], json!(true));
        t.pointer(&c, &ev(PointerKind::Up, 80.0, 50.0));
        assert_eq!(t.options()["sliceOpen"], json!(true));
        let mut sel = Selection::default();
        sel.set([id]);
        let c = cx(&d, &sel, &p);
        t.pointer(&c, &ev(PointerKind::Down, 300.0, 300.0));
        let (cmd, edited) = preview_of(&t.pointer(&c, &ev(PointerKind::Drag, 325.0, 310.0)));
        assert_eq!((cmd.as_str(), edited.get("sliceOpen")), ("addon.pathtools.shape.set", None));
    }

    /// The straight top edge of a rectangle, cut from it as an open slice.
    fn open_top_edge() -> Node {
        let mut shape = ParametricShape::new(ShapeKind::Rectangle, Point::new(100.0, 100.0), 100.0, 60.0);
        (shape.slice_start, shape.slice_end) = (330.0, 30.0);
        let s = DrawnShape { shape, slice_open: true };
        let path = s.path().unwrap();
        let mut n = Node::path(NodeId(7), path.clone(), Appearance::default_art());
        n.edit_attrs(|a| a.data.push((KEY.into(), stored(&s, &path))));
        n
    }

    #[test]
    fn a_straight_open_slice_keeps_its_numbers_through_transforms() {
        let mut n = open_top_edge();
        assert_eq!(n.path_data().unwrap().anchor_count(), 2);
        // Only the height changes: the edge keeps its length and direction.
        n.transform(Affine::scale_non_uniform(1.0, 2.0), false);
        n.transform(Affine::translate((10.0, 5.0)), false);
        let s = read_drawn(&n).expect("a stretched and moved slice is still the shape");
        assert!(s.slice_open);
        assert!((s.shape.height - 120.0).abs() < 1e-9 && (s.shape.width - 100.0).abs() < 1e-9, "{s:?}");
        assert!(s.shape.center.distance(Point::new(110.0, 205.0)) < 1e-9, "{s:?}");
        // An anchor moved: a plain path.
        n.path_data_mut().unwrap().anchor_mut(0, 1).unwrap().p.x += 3.0;
        assert_eq!(read_drawn(&n), None);
    }

    #[test]
    fn a_stretch_that_leaves_the_edge_in_place_still_changes_the_numbers() {
        let mut n = open_top_edge();
        let before = fingerprint(n.path_data().unwrap());
        // Stretched down from the edge itself, at y = 70.
        n.transform(Affine::translate((0.0, 70.0)) * Affine::scale_non_uniform(1.0, 2.0) * Affine::translate((0.0, -70.0)), false);
        assert_eq!(fingerprint(n.path_data().unwrap()), before);
        let s = read(&n).unwrap();
        assert!((s.height - 120.0).abs() < 1e-9 && s.center.distance(Point::new(100.0, 130.0)) < 1e-9, "{s:?}");
        // Mirrored over its own line, it is no shape until it is mirrored back.
        let mirror = Affine::translate((0.0, 70.0)) * Affine::FLIP_Y * Affine::translate((0.0, -70.0));
        n.transform(mirror, false);
        assert_eq!(read(&n), None);
        n.transform(mirror, false);
        assert!((read(&n).unwrap().height - 120.0).abs() < 1e-9);
    }

    #[test]
    fn closed_slices_store_no_open_flag_and_a_bad_flag_is_no_shape() {
        let s = ParametricShape::new(ShapeKind::Ellipse, Point::ZERO, 10.0, 10.0);
        let path = s.path().unwrap();
        let entry: Value = serde_json::from_str(&stored(&DrawnShape::closed(s), &path)).unwrap();
        assert_eq!(entry.get("sliceOpen"), None);
        let mut n = Node::path(NodeId(7), path, Appearance::default_art());
        for (key, value) in [("sliceOpen", json!(1)), ("moved", json!([1, 0, 0, 1, 5]))] {
            let mut bad = entry.clone();
            bad[key] = value;
            n.edit_attrs(|a| a.data = vec![(KEY.into(), bad.to_string())]);
            assert_eq!(read_drawn(&n), None, "{key}");
        }
    }
}
