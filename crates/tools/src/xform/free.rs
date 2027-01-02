//! Free Transform tool (E).
//!
//! Shows the bounding box with handles. In the default mode handles scale (Shift proportional,
//! Alt from centre), outside the corners rotates, inside moves, and Cmd-dragging a side handle
//! shears along that side. A scale snaps as the Selection tool's does. The Perspective Distort and Free Distort modes (tool option `mode`, or
//! Cmd / Cmd+Alt+Shift while dragging a corner like classic Illustrator) move the corners of the
//! box and preview `object.distort`; in Free Distort, Shift or the Constrain option keeps a dragged
//! corner on the diagonal through the opposite corner. After a rotation the box stays turned with
//! the selection, as the Selection tool's does: its handles scale, shear and distort along the selection's own sides.

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::OrientedBox;

use super::{BLUE, polygon, rect_corners};
use crate::bbox::{Handle, hit_handle, in_rotate_zone, move_delta, rotate_for_drag_ticked, scale_for_drag};
use crate::drawn::transform_on_canvas;
use crate::guides::PointSnap;
use crate::guides::level::LevelSnap;
use crate::guides::ticks::{TickSnap, rotation_ticks};
use crate::select::{corner_travel, handle_cursor, matrix_json, past_mark, scaled_box_size, screen_handle, selection_box};
use crate::{Action, Cursor, Mods, Overlay, PixelOp, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DistortMode {
    /// Scale / rotate / shear / move.
    #[default]
    Free,
    /// Corners move symmetrically along their side.
    Perspective,
    /// Corners and sides move independently.
    Distort,
}

impl DistortMode {
    fn name(self) -> &'static str {
        match self {
            DistortMode::Free => "free",
            DistortMode::Perspective => "perspective",
            DistortMode::Distort => "distort",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Move,
    Scale(Handle),
    Shear(Handle),
    Rotate,
    Corners(Handle, DistortMode),
}

impl Op {
    /// The bounding-box handle being dragged, if any.
    fn handle(self) -> Option<Handle> {
        match self {
            Op::Scale(h) | Op::Shear(h) | Op::Corners(h, _) => Some(h),
            Op::Move | Op::Rotate => None,
        }
    }

    /// The undo step's name.
    fn label(self) -> &'static str {
        match self {
            Op::Move => "Move",
            Op::Scale(_) => "Scale",
            Op::Shear(_) => "Shear",
            Op::Rotate => "Rotate",
            Op::Corners(..) => "Distort",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    op: Op,
    /// The selection's bounding box at the press, turned with the selection.
    bx: OrientedBox,
    start: Point,
    /// How far the pressed handle, or the corner a rotation was pressed by, lies from where the press found it
    /// ([`Tool::press_shown`]): the drag keeps that offset.
    offset: Vec2,
    began: bool,
    /// Whether strokes or effects put the visual box (Use Preview Bounds) off the geometric one
    /// along x and y; true where it was not measured, with no size marked at the press.
    margins: [bool; 2],
    /// Along an axis with [`Self::margins`]: whether the scale in proportion that takes the box to
    /// the size marked at the press gives it that size. Strokes and effects that keep their size,
    /// such as the strokes in a symbol's art, can leave it off.
    in_proportion: [bool; 2],
}

/// [`Drag::in_proportion`] of the selection, whose box is `bx`, with its `margins`.
fn in_proportion(cx: &ToolContext, bx: &OrientedBox, margins: [bool; 2]) -> [bool; 2] {
    // Pixels, and the grid unless snap targets go first, snap instead of the marked size.
    let marked = cx.snap_size_reference.filter(|_| !cx.grid_overrides_snap_targets() && !cx.snaps_to_pixel(PixelOp::Scaling));
    let Some(marked) = marked else { return [false; 2] };
    let length = [bx.rect.width(), bx.rect.height()];
    [0, 1].map(|i| {
        let k = marked[i] / length[i];
        let lands = |size: [f64; 2]| (size[i] - marked[i]).abs() <= 1e-6 * marked[i];
        margins[i] && k.is_finite() && k > 0.0 && scaled_box_size(cx, bx.angle, k).is_some_and(lands)
    })
}

/// [`Drag::margins`] of the selection, whose box is `bx`.
fn margins(cx: &ToolContext, bx: &OrientedBox) -> [bool; 2] {
    if !cx.preview_bounds {
        return [false; 2];
    }
    if cx.snap_size_reference.is_none() {
        return [true; 2];
    }
    let Some(geometric) = selection_box(&ToolContext { preview_bounds: false, preview_memo: None, ..*cx }) else { return [true; 2] };
    let (g, r) = (geometric.rect, bx.rect);
    let off = |a: f64, b: f64| a.abs() > 1e-6 || b.abs() > 1e-6;
    [off(g.x0 - r.x0, g.x1 - r.x1), off(g.y0 - r.y0, g.y1 - r.y1)]
}

#[derive(Default)]
pub struct FreeTransformTool {
    pub mode: DistortMode,
    /// The on-canvas "Constrain" toggle (acts like holding Shift).
    pub constrain: bool,
    drag: Option<Drag>,
    /// The current (distorted) quad while dragging corners.
    quad: Option<[Point; 4]>,
    measure: Option<(Point, String)>,
    /// What a scale snaps to ([`PointSnap::snap_scale`]): pixels, the grid, the other objects with
    /// Smart Guides, or their anchors with Snap to Point.
    targets: Option<PointSnap>,
    /// The lines of the current snap.
    guides: Vec<Overlay>,
    /// The levels a rotation snaps to (Level Guides While Rotating).
    level: Option<LevelSnap>,
}

/// Shear for dragging side `h` of `r` by `d` (about the opposite side, or the centre with Alt).
pub fn shear_for_side(r: Rect, h: Handle, d: Vec2, from_center: bool) -> Affine {
    let o = if from_center { r.center() } else { h.opposite().pos(r) };
    let hp = h.pos(r);
    let m = match h {
        Handle::Top | Handle::Bottom => {
            let lever = hp.y - o.y;
            let k = if lever.abs() > 1e-9 { d.x / lever } else { 0.0 };
            Affine::new([1.0, 0.0, k, 1.0, 0.0, 0.0])
        }
        _ => {
            let lever = hp.x - o.x;
            let k = if lever.abs() > 1e-9 { d.y / lever } else { 0.0 };
            Affine::new([1.0, k, 0.0, 1.0, 0.0, 0.0])
        }
    };
    Affine::translate(o.to_vec2()) * m * Affine::translate(-o.to_vec2())
}

/// The displayed shear angle in degrees, with the same sign as the Shear tool.
pub(crate) fn shear_angle(handle: Handle, a: Affine) -> f64 {
    let [_, vertical, horizontal, ..] = a.as_coeffs();
    let slope = if matches!(handle, Handle::Top | Handle::Bottom) { horizontal } else { vertical };
    0.0 - slope.atan().to_degrees()
}

/// The shear cursor along the handle's edge at its angle on screen.
pub(crate) fn shear_cursor(handle: Handle, shown: f64) -> Cursor {
    match screen_handle(handle, shown) {
        Handle::Top | Handle::Bottom | Handle::TopLeft | Handle::BottomRight => Cursor::ShearH,
        _ => Cursor::ShearV,
    }
}

/// Corner index (TL, TR, BR, BL) for a corner handle.
fn corner_index(h: Handle) -> Option<usize> {
    match h {
        Handle::TopLeft => Some(0),
        Handle::TopRight => Some(1),
        Handle::BottomRight => Some(2),
        Handle::BottomLeft => Some(3),
        _ => None,
    }
}

/// The part of drag `d` that lies along the diagonal from corner `h` of `r` to the opposite
/// corner. A Free Distort corner dragged with Shift or Constrain moves only along that line, so its
/// offset from the opposite corner keeps the box's width-to-height ratio. A box with no width and no height gives no movement.
pub fn along_diagonal(r: Rect, h: Handle, d: Vec2) -> Vec2 {
    let u = h.pos(r) - h.opposite().pos(r);
    let len2 = u.hypot2();
    if len2 <= 1e-18 || !len2.is_finite() {
        return Vec2::ZERO;
    }
    u * (d.dot(u) / len2)
}

/// The distorted quad for dragging handle `h` of `r` by `d`.
pub fn distort_quad(r: Rect, h: Handle, d: Vec2, mode: DistortMode) -> [Point; 4] {
    let mut q = rect_corners(r);
    match (corner_index(h), mode) {
        (Some(i), DistortMode::Perspective) => {
            // Move along the dominant axis; the partner corner on that side mirrors the move.
            if d.x.abs() >= d.y.abs() {
                let partner = [1, 0, 3, 2][i];
                q[i].x += d.x;
                q[partner].x -= d.x;
            } else {
                let partner = [3, 2, 1, 0][i];
                q[i].y += d.y;
                q[partner].y -= d.y;
            }
        }
        (Some(i), _) => q[i] += d,
        (None, _) => {
            let (a, b) = match h {
                Handle::Top => (0, 1),
                Handle::Right => (1, 2),
                Handle::Bottom => (2, 3),
                _ => (3, 0),
            };
            q[a] += d;
            q[b] += d;
        }
    }
    q
}

impl FreeTransformTool {
    /// What dragging handle `h` with modifiers `m` does: Cmd on a corner distorts it freely,
    /// Cmd+Alt+Shift in perspective, Cmd on a side shears; otherwise the tool's mode.
    fn handle_op(&self, h: Handle, m: Mods) -> Op {
        let mode = if h.is_corner() && m.cmd && m.alt && m.shift {
            DistortMode::Perspective
        } else if h.is_corner() && m.cmd {
            DistortMode::Distort
        } else {
            self.mode
        };
        match mode {
            DistortMode::Free if !h.is_corner() && m.cmd => Op::Shear(h),
            DistortMode::Free => Op::Scale(h),
            DistortMode::Perspective if !h.is_corner() => Op::Scale(h),
            mode => Op::Corners(h, mode),
        }
    }

    /// What a press at `p` on box `bx` does, read in the box's own frame.
    fn classify(&self, cx: &ToolContext, bx: &OrientedBox, p: Point, m: Mods) -> Option<Op> {
        let (tol, r, lp) = (cx.tol(5.0), bx.rect, bx.to_local(p));
        if let Some(h) = hit_handle(r, lp, tol) {
            return Some(self.handle_op(h, m));
        }
        if self.mode == DistortMode::Free && in_rotate_zone(r, lp, tol, cx.tol(18.0)).is_some() {
            return Some(Op::Rotate);
        }
        r.contains(lp).then_some(Op::Move)
    }

    fn preview(&mut self, cx: &ToolContext, d: Drag, p: Point, m: Mods) -> Action {
        let shift = m.shift || self.constrain;
        let bx = d.bx;
        let delta = p - d.start;
        // The drag along the box's own sides.
        let local = bx.to_local(p) - bx.to_local(d.start);
        self.guides.clear();
        let xf = match d.op {
            Op::Corners(h, mode) => {
                // Shift or Constrain keeps a Free Distort corner on its diagonal.
                let constrained = shift && mode == DistortMode::Distort && h.is_corner();
                let local = if constrained { along_diagonal(bx.rect, h, local) } else { local };
                let q = distort_quad(bx.rect, h, local, mode).map(|c| bx.to_doc() * c);
                self.quad = Some(q);
                let moved = if constrained { bx.to_doc() * (h.pos(bx.rect) + local) - bx.to_doc() * h.pos(bx.rect) } else { delta };
                self.measure = cx.measurement_labels.then(|| (p, cx.offset_label(moved.x, moved.y)));
                let corners: Vec<Value> = q.iter().map(|c| json!([c.x, c.y])).collect();
                let r = bx.rect;
                let mut params = json!({ "corners": corners, "from": [r.x0, r.y0, r.x1, r.y1] });
                if bx.angle != 0.0 {
                    params["angle"] = json!(bx.angle);
                }
                return Action::Preview("object.distort".into(), transform_on_canvas(cx, params));
            }
            Op::Move => {
                let v = move_delta(d.start, p, shift, cx.constrain_angle);
                self.measure = cx.measurement_labels.then(|| (p, cx.offset_label(v.x, v.y)));
                Affine::translate(v)
            }
            Op::Scale(h) => {
                // Scaled in the box's own frame, then turned back onto the page.
                let mut a = scale_for_drag(bx.rect, h, bx.to_local(p + d.offset), shift, m.alt);
                if let Some(t) = &self.targets {
                    // Margins that don't scale with the box leave it off the marked size: they can only
                    // in proportion, and only those that scale. A size of 0 is not snapped to.
                    let reach = |size: f64, i: usize| if d.margins[i] && !(shift && d.in_proportion[i]) { 0.0 } else { size };
                    let size = cx.snap_size_reference.map(|[w, h]| [reach(w, 0), reach(h, 1)]);
                    let cx = ToolContext { snap_size_reference: size, ..*cx };
                    (a, self.guides) = t.snap_scale(&cx, &bx, h, a, shift, m.alt);
                }
                let (w, h) = bx.shown_size(a.transform_rect_bbox(bx.rect));
                self.measure = cx.transform_tools_guides.then(|| (p, cx.size_label(w, h)));
                bx.conjugate(a)
            }
            Op::Shear(h) => {
                let a = shear_for_side(bx.rect, h, local, m.alt);
                self.measure = cx.transform_tools_guides.then(|| (p, format!("{:.1}°", shear_angle(h, a))));
                bx.conjugate(a)
            }
            Op::Rotate => {
                let level = self.level.as_ref();
                let (from, to) = (d.start + d.offset, p + d.offset);
                let step = cx.shift_turn(shift);
                let (a, deg) = rotate_for_drag_ticked(bx.center(), from, to, step, TickSnap::rotation(cx), level.and_then(|l| l.at(cx)));
                self.measure = cx.transform_tools_guides.then(|| (p, format!("{:.1}°", -deg)));
                self.guides = rotation_ticks(cx, bx.center(), from, to, cx.rotation_tick_step);
                self.guides.extend(level.map(|l| l.overlays(cx, bx.center(), deg)).unwrap_or_default());
                a
            }
        };
        self.quad = Some(if cx.square_box { rect_corners(xf.transform_rect_bbox(bx.rect)) } else { bx.corners().map(|c| xf * c) });
        let mut preview = json!({ "matrix": matrix_json(xf), "copy": false });
        if matches!(d.op, Op::Shear(_)) {
            // The committed shear keeps the boxes' angles (a shear slants the axes).
            preview["keepBoxAngle"] = json!(true);
        }
        Action::Preview("object.transform".into(), transform_on_canvas(cx, preview))
    }
}

impl Tool for FreeTransformTool {
    fn id(&self) -> &'static str {
        "freeTransform"
    }

    fn busy(&self) -> bool {
        self.drag.is_some_and(|d| d.began)
    }

    fn draws_deferred_square_box(&self) -> bool {
        self.busy()
    }

    /// The press takes the box as `shown`; its drag works on the box there is `now`.
    fn press_shown(&mut self, shown: &ToolContext, now: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let out = self.pointer(shown, ev);
        if let Some(d) = &mut self.drag
            && let Some(new) = selection_box(now)
        {
            if let Some(h) = d.op.handle() {
                d.offset = new.to_doc() * h.pos(new.rect) - d.bx.to_doc() * h.pos(d.bx.rect);
                self.targets = Some(PointSnap::scaling_selection(now).by_matrix());
                d.margins = margins(now, &new);
                d.in_proportion = in_proportion(now, &new, d.margins);
            }
            if matches!(d.op, Op::Rotate) {
                d.offset = corner_travel(&d.bx, &new, ev.pos);
                self.level = LevelSnap::begin(now, false);
            }
            d.bx = new;
        }
        out
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Down => {
                self.drag = None;
                let Some(bx) = selection_box(cx) else { return vec![] };
                if let Some(op) = self.classify(cx, &bx, p, ev.mods) {
                    self.targets = op.handle().is_some().then(|| PointSnap::scaling_selection(cx).by_matrix());
                    self.level = if matches!(op, Op::Rotate) { LevelSnap::begin(cx, false) } else { None };
                    let margins = if op.handle().is_some() { margins(cx, &bx) } else { [true; 2] };
                    let in_proportion = if op.handle().is_some() { in_proportion(cx, &bx, margins) } else { [false; 2] };
                    self.drag = Some(Drag { op, bx, start: p, offset: Vec2::ZERO, began: false, margins, in_proportion });
                }
                vec![]
            }
            PointerKind::Drag => {
                let Some(mut d) = self.drag else { return vec![] };
                let mut out = vec![];
                // A handle drag follows the modifiers held now: the gesture is to start dragging
                // and then hold Cmd (a Cmd press on the canvas is the temporary Selection tool).
                if let Some(h) = d.op.handle() {
                    let op = self.handle_op(h, ev.mods);
                    if d.began && op.label() != d.op.label() {
                        // Another operation: it gets an undo step of its own.
                        out.push(Action::Cancel);
                        out.push(Action::Begin(op.label().into()));
                    }
                    d.op = op;
                }
                if !d.began {
                    if p.distance(d.start) < cx.tol(2.0) {
                        self.drag = Some(d);
                        return out;
                    }
                    d.began = true;
                    out.push(Action::Begin(d.op.label().into()));
                }
                self.drag = Some(d);
                out.push(self.preview(cx, d, p, ev.mods));
                out
            }
            PointerKind::Up => {
                let d = self.drag.take();
                self.quad = None;
                self.measure = None;
                self.guides.clear();
                (self.targets, self.level) = (None, None);
                if d.is_some_and(|d| d.began) { vec![Action::Commit] } else { vec![] }
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.busy() {
            self.drag = None;
            self.quad = None;
            self.measure = None;
            self.guides.clear();
            (self.targets, self.level) = (None, None);
            return vec![Action::Cancel];
        }
        vec![]
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = vec![];
        // Use the measured preview bounds when the box stays square to the page.
        let applied = cx.interaction_doc.is_some_and(|began| !std::ptr::eq(began, cx.doc));
        let previewed = cx.square_box && applied && !self.drag.is_some_and(|d| matches!(d.op, Op::Corners(..)));
        let quad = match (cx.deferred_box, self.quad) {
            (Some(bx), _) => bx.corners(),
            (None, Some(q)) if !previewed => q,
            _ => match selection_box(cx) {
                Some(bx) => bx.corners(),
                None => return o,
            },
        };
        o.push(Overlay::Path { path: polygon(&quad, true), color: BLUE, width: 1.0, dashed: false });
        for i in 0..4 {
            let (a, b) = (quad[i], quad[(i + 1) % 4]);
            o.push(Overlay::Anchor { p: a, color: BLUE, filled: false, size: 6.0 });
            if self.mode != DistortMode::Perspective {
                o.push(Overlay::Anchor { p: a.midpoint(b), color: BLUE, filled: false, size: 6.0 });
            }
        }
        o.extend(self.guides.iter().cloned());
        if let Some((p, t)) = &self.measure {
            o.push(Overlay::Measure { p: past_mark(cx, *p), text: t.clone() });
        }
        o
    }

    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        let Some(bx) = self.drag.map(|d| d.bx).or_else(|| selection_box(cx)) else { return Cursor::Arrow };
        // The box's angle as it shows on screen.
        let shown = bx.angle - cx.view_angle();
        match self.drag.map(|d| d.op).or_else(|| self.classify(cx, &bx, p, m)) {
            Some(Op::Rotate) => Cursor::rotate_about_in_view(bx.center(), p, cx.view_angle()),
            Some(Op::Move) => Cursor::Move,
            Some(Op::Shear(h)) => shear_cursor(h, shown),
            Some(Op::Scale(h)) => handle_cursor(h, shown),
            Some(Op::Corners(..)) => Cursor::Crosshair,
            None => Cursor::Arrow,
        }
    }

    fn options(&self) -> Value {
        json!({ "mode": self.mode.name(), "constrain": self.constrain })
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "mode" => {
                self.mode = match value.as_str() {
                    Some("perspective") => DistortMode::Perspective,
                    Some("distort") | Some("freeDistort") => DistortMode::Distort,
                    _ => DistortMode::Free,
                }
            }
            "constrain" => self.constrain = value.as_bool().unwrap_or(false),
            _ => {}
        }
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        use crate::option_check as c;
        match key {
            "mode" => c::one_of(key, value, &["free", "perspective", "distort", "freeDistort"]),
            "constrain" => c::boolean(key, value),
            _ => Err(c::unknown(key)),
        }
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.quad = None;
        self.guides.clear();
        self.targets = None;
        if self.drag.take().is_some_and(|d| d.began) { vec![Action::Cancel] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::{Appearance, Node, Selection};

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    #[test]
    fn corner_scales_and_inside_moves() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FreeTransformTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 300.0));
        assert_eq!(a[0], Action::Begin("Scale".into()));
        assert!(matches!(&a[1], Action::Preview(c, v) if c == "object.transform" && v["matrix"][0] == 2.0));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 300.0)), vec![Action::Commit]);
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 170.0));
        assert_eq!(a[0], Action::Begin("Move".into()));
        assert!(matches!(&a[1], Action::Preview(_, v) if v["matrix"][4] == 10.0 && v["matrix"][5] == 20.0));
    }

    /// Transform Each leaves Free Transform's box around the whole selection.
    #[test]
    fn free_transform_keeps_the_selection_wide_box_in_key_object_mode() {
        let (mut d, key) = doc_with_rect();
        let second = d.alloc_id();
        d.insert(
            Some(d.layers[0].id),
            1,
            Node::path(second, craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), Appearance::default_art()),
        )
        .unwrap();
        let mut selection = Selection::default();
        selection.set([key, second]);
        selection.key = Some(key);
        let p = paint();
        let c =
            ToolContext { transform_key_object_each: true, smart_guides: false, snap_to_point: false, snap_to_grid: false, ..cx(&d, &selection, &p) };

        assert_eq!(selection_box(&c).unwrap().center(), Point::new(250.0, 250.0));
        let mut tool = FreeTransformTool::default();
        assert!(tool.pointer(&c, &ev(PointerKind::Down, 400.0, 400.0)).is_empty());
        let drag = tool.pointer(&c, &ev(PointerKind::Drag, 500.0, 500.0));
        assert!(
            matches!(drag.as_slice(), [Action::Begin(label), Action::Preview(command, params)] if label == "Scale" && command == "object.transform" && (params["matrix"][0].as_f64().unwrap() - 4.0 / 3.0).abs() < 1e-9),
            "{drag:?}"
        );
    }

    /// Free Transform shows and snaps to angle ticks at the configured step when angle ticks are on.
    #[test]
    fn a_rotation_snaps_to_angle_ticks_with_the_preference_on() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let (center, press) = (Point::new(150.0, 150.0), Point::new(210.0, 210.0));
        let to = center + Vec2::from_angle(72.4_f64.to_radians()) * (press - center).hypot();
        for (ticks_on, step, want, ticks) in [(true, 5.0, 25.0, 72), (true, 30.0, 30.0, 12), (false, 5.0, 27.4, 0)] {
            let cx = ToolContext { rotation_angle_ticks: ticks_on, rotation_tick_step: step, ..cx(&d, &s, &p) };
            let mut t = FreeTransformTool::default();
            t.pointer(&cx, &ev(PointerKind::Down, press.x, press.y));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
            assert_eq!(a[0], Action::Begin("Rotate".into()));
            let Action::Preview(_, v) = &a[1] else { panic!("{a:?}") };
            let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            assert!((m[1].atan2(m[0]).to_degrees() - want).abs() < 1e-9, "{ticks_on}, {step}: {m:?}");
            let shown =
                t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Line { color, dashed: false, .. } if *color == cx.smart_guide_color)).count();
            assert_eq!(shown, ticks, "{ticks_on}, {step}");
        }
    }

    /// #973: a Free Transform rotation with Shift held or Constrain on goes in the steps of Smart
    /// Guides › Shift Step While Rotating.
    #[test]
    fn a_shift_rotation_goes_in_the_steps_of_the_preference() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let (center, press) = (Point::new(150.0, 150.0), Point::new(210.0, 210.0));
        let to = center + Vec2::from_angle(76f64.to_radians()) * (press - center).hypot();
        for (step, shift, want) in [(45.0, true, 45.0), (10.0, true, 30.0), (10.0, false, 30.0)] {
            let cx = ToolContext { rotation_shift_step: step, ..cx(&d, &s, &p) };
            let mut t = FreeTransformTool { constrain: !shift, ..Default::default() };
            t.pointer(&cx, &ev(PointerKind::Down, press.x, press.y));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift, ..Default::default() }));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            assert!((m[1].atan2(m[0]).to_degrees() - want).abs() < 1e-9, "{step}, Shift {shift}: {m:?}");
        }
    }

    /// #13044: with Smart Guides › Level Guides While Rotating on, a Free Transform rotation that
    /// comes near putting a side of the selected triangle level takes that turn and shows a line
    /// through the side; off, it does neither. The levels end with the release.
    #[test]
    fn a_rotation_snaps_to_a_level_with_the_preference_on() {
        let (d, id) = doc_with_tilted_triangle();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let (center, press) = (Point::new(150.0, 150.0), Point::new(210.0, 210.0));
        let to = center + Vec2::from_angle(28f64.to_radians()) * (press - center).hypot();
        let level = -(30f64.atan2(100.0).to_degrees());
        for (on, want, lines) in [(true, level, 1), (false, -17.0, 0)] {
            let cx = ToolContext { rotation_level_guides: on, ..cx(&d, &s, &p) };
            let mut t = FreeTransformTool::default();
            t.pointer(&cx, &ev(PointerKind::Down, press.x, press.y));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
            assert_eq!(a[0], Action::Begin("Rotate".into()));
            let Action::Preview(_, v) = &a[1] else { panic!("{a:?}") };
            let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            assert!((m[1].atan2(m[0]).to_degrees() - want).abs() < 1e-9, "{on}: {m:?}");
            let shown =
                t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Line { color, dashed: false, .. } if *color == cx.smart_guide_color)).count();
            assert_eq!(shown, lines, "{on}");
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y)), vec![Action::Commit]);
            assert_eq!(t.level, None, "{on}");
        }
    }

    /// #2054: with Snap to Grid on, a handle drag lands the side it moves on the nearest gridline
    /// (every 9 pt by default) while the opposite side stays put.
    #[test]
    fn handle_drag_snaps_to_the_grid() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
        let matrix = |a: &[Action]| {
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]])
        };
        let mut t = FreeTransformTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 150.0));
        let r = matrix(&t.pointer(&cx, &ev(PointerKind::Drag, 213.0, 150.0))).transform_rect_bbox(Rect::new(100.0, 100.0, 200.0, 200.0));
        assert!((r.x1 - 216.0).abs() < 1e-9 && (r.x0 - 100.0).abs() < 1e-9, "{r:?}");
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 213.0, 150.0)), vec![Action::Commit]);
    }

    /// With Use Preview Bounds on, a handle drags the visual box, and Smart Guides line up the
    /// selection's geometric edge with the other art's geometric edge. The matrix scales the
    /// geometric box with the visual one, whether the strokes scale or not.
    #[test]
    fn handle_drag_lines_up_geometric_edges_with_use_preview_bounds_on() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Node};
        let mut d = Document::new(1000.0, 1000.0);
        let l = d.layers[0].id;
        let mut add = |r: Rect| {
            let id = d.alloc_id();
            let wide = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 20.0);
            d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), wide)).unwrap();
            id
        };
        let a = add(Rect::new(100.0, 100.0, 200.0, 200.0));
        add(Rect::new(300.0, 100.0, 400.0, 200.0));
        let s = Selection { objects: vec![a], ..Default::default() };
        let p = paint();
        for scale_strokes in [false, true] {
            let c = ToolContext { preview_bounds: true, scale_strokes, ..cx(&d, &s, &p) };
            // Where `x` goes in a drag of the right-middle handle of the visual box (90 to 210).
            let moved = |to: f64, x: f64| {
                let mut t = FreeTransformTool::default();
                t.pointer(&c, &ev(PointerKind::Down, 210.0, 150.0));
                let a = t.pointer(&c, &ev(PointerKind::Drag, to, 150.0));
                let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
                v["matrix"][0].as_f64().unwrap() * x + v["matrix"][4].as_f64().unwrap()
            };
            // The geometric edge (200) 1 pt short of x = 300 lands on it; the visual edge 1 pt past
            // does not.
            assert!((moved(318.0, 200.0) - 300.0).abs() < 1e-9, "strokes {scale_strokes}: {}", moved(318.0, 200.0));
            assert!((moved(301.0, 210.0) - 301.0).abs() < 1e-9, "strokes {scale_strokes}: {}", moved(301.0, 210.0));
        }
    }

    /// A handle lands on a marked size when the scale gives the box that size, and not when strokes
    /// leave the visual box off it.
    #[test]
    fn a_marked_size_snaps_only_when_the_scale_reaches_it() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Node};
        let p = paint();
        let square = Rect::new(100.0, 100.0, 200.0, 200.0);
        // Its 20 pt stroke reaches past the top of `square` and not past its sides.
        let above = Rect::new(120.0, 90.0, 180.0, 110.0);
        let (plain, stroked, top) = (vec![(square, 0.0)], vec![(square, 20.0)], vec![(square, 0.0), (above, 20.0)]);
        // The art, Use Preview Bounds, Scale Strokes & Effects, Constrain, and whether it snaps.
        for (art, preview_bounds, scale_strokes, constrain, snaps) in [
            (&stroked, false, false, false, true),
            (&stroked, true, false, false, false),
            (&stroked, true, false, true, false),
            // A stroke scales by the mean of the two axes, so only a drag in proportion fits.
            (&stroked, true, true, false, false),
            (&stroked, true, true, true, true),
            (&plain, true, false, false, true),
            (&top, true, false, false, true),
        ] {
            let mut d = Document::new(1000.0, 1000.0);
            let l = d.layers[0].id;
            let mut objects = vec![];
            for (r, stroke) in art {
                let id = d.alloc_id();
                let line = if *stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
                let look = Appearance::basic(Paint::solid(Color::WHITE), line, *stroke);
                d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(*r), look)).unwrap();
                objects.push(id);
            }
            let s = Selection { objects, ..Default::default() };
            let c = ToolContext { preview_bounds, scale_strokes, snap_size_reference: Some([160.0, 0.0]), ..cx(&d, &s, &p) };
            let b = selection_box(&c).unwrap().rect;
            let mut t = FreeTransformTool { constrain, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, b.x1, b.center().y));
            let a = t.pointer(&c, &ev(PointerKind::Drag, b.x0 + 161.0, b.center().y));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            let width = v["matrix"][0].as_f64().unwrap() * b.width();
            let want = if snaps { 160.0 } else { 161.0 };
            assert!((width - want).abs() < 1e-6, "{art:?}, preview {preview_bounds}, scaled {scale_strokes}, in proportion {constrain}: {width}");
        }
    }

    /// A drag in proportion with Use Preview Bounds and Scale Strokes & Effects on lands a symbol
    /// instance on a marked size when the strokes in its art scale with it, or stay inside the box.
    #[test]
    fn a_marked_size_counts_the_strokes_in_symbol_art_that_keep_their_weight() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Symbol};
        let p = paint();
        let stroked = |id, r| {
            let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 20.0);
            Node::path(id, craft_geom::shapes::rectangle(r), look)
        };
        // Scale Strokes in Symbol Instances, whether a larger stroked path lies around the
        // instance, Snap to Grid with snap targets going first, and whether it snaps.
        for (art_strokes, around, grid, snaps) in
            [(false, false, false, false), (true, false, false, true), (false, true, false, true), (true, false, true, true)]
        {
            let mut d = Document::new(1000.0, 1000.0);
            let l = d.layers[0].id;
            // A 100 pt square in the symbol, 120 pt wide with its stroke.
            let art = stroked(NodeId(0), Rect::new(-50.0, -50.0, 50.0, 50.0));
            d.symbols.push(Symbol { dynamic: false, name: "Frame".into(), art: std::sync::Arc::new(art) });
            let instance = d.alloc_id();
            let xf = Affine::translate((200.0, 200.0));
            d.insert(Some(l), 0, Node::new(instance, NodeKind::SymbolInstance { symbol: "Frame".into(), xf })).unwrap();
            let mut objects = vec![instance];
            if around {
                let id = d.alloc_id();
                d.insert(Some(l), 0, stroked(id, Rect::new(100.0, 100.0, 300.0, 300.0))).unwrap();
                objects.push(id);
            }
            let s = Selection { objects, ..Default::default() };
            let shown = ToolContext { preview_bounds: true, scale_strokes: true, scale_symbol_art_strokes: art_strokes, ..cx(&d, &s, &p) };
            let b = selection_box(&shown).unwrap().rect;
            assert!((b.width() - if around { 220.0 } else { 120.0 }).abs() < 1e-6, "{b:?}");
            let marked = b.width() + 40.0;
            let c = ToolContext { snap_size_reference: Some([marked, 0.0]), snap_to_grid: grid, prefer_snap_targets_over_grid: grid, ..shown };
            let mut t = FreeTransformTool { constrain: true, ..Default::default() };
            t.pointer(&c, &ev(PointerKind::Down, b.x1, b.center().y));
            let a = t.pointer(&c, &ev(PointerKind::Drag, b.x1 + 41.0, b.center().y));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            let width = v["matrix"][0].as_f64().unwrap() * b.width();
            let want = if snaps { marked } else { marked + 1.0 };
            assert!((width - want).abs() < 1e-6, "art strokes scale {art_strokes}, path around {around}, grid {grid}: {width}, not {want}");
        }
    }

    /// In a view turned 90° the handles' cursors turn with the view.
    #[test]
    fn handle_cursors_turn_with_the_view() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        c.screen = turned_view(90.0);
        let t = FreeTransformTool::default();
        assert_eq!(t.cursor(&c, Point::new(150.0, 100.0), Mods::default()), Cursor::ResizeH, "top-middle");
        assert_eq!(t.cursor(&c, Point::new(200.0, 200.0), Mods::default()), Cursor::ResizeNeSw, "bottom-right");
        assert_eq!(t.cursor(&c, Point::new(207.0, 93.0), Mods::default()), Cursor::RotateToward(3), "out from the top right");
    }

    /// After a 30° turn the box, its handles and their cursors turn with the selection, and a side
    /// handle scales along the selection's own width.
    #[test]
    fn the_box_and_its_handles_turn_with_the_selection() {
        let (mut d, id) = doc_with_rect();
        let c = Vec2::new(150.0, 150.0);
        let turn = Affine::translate(c) * Affine::rotate(-30f64.to_radians()) * Affine::translate(-c);
        d.node_mut(id).unwrap().transform(turn, false);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let bx = selection_box(&cx).unwrap();
        assert!((bx.angle - 30.0).abs() < 1e-9, "{bx:?}");
        let mut t = FreeTransformTool::default();
        let shown: Vec<Point> = t.overlays(&cx).iter().filter_map(|o| if let Overlay::Anchor { p, .. } = o { Some(*p) } else { None }).collect();
        for corner in bx.corners() {
            assert!(shown.iter().any(|q| q.distance(corner) < 1e-9), "{corner:?} not in {shown:?}");
        }
        let top = bx.to_doc() * Handle::Top.pos(bx.rect);
        assert_eq!(t.cursor(&cx, top, Mods::default()), Cursor::ResizeNwSe, "the top handle, turned 30°");
        // The Right handle dragged 100 pt out along the selection's own x axis doubles its width.
        let right = bx.to_doc() * Handle::Right.pos(bx.rect);
        let to = bx.to_doc() * (Handle::Right.pos(bx.rect) + Vec2::new(100.0, 0.0));
        t.pointer(&cx, &ev(PointerKind::Down, right.x, right.y));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
        assert_eq!(a[0], Action::Begin("Scale".into()));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let m = Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]);
        let local = bx.to_doc().inverse() * m * bx.to_doc();
        let want = Affine::translate((bx.rect.x0, 0.0)) * Affine::scale_non_uniform(2.0, 1.0) * Affine::translate((-bx.rect.x0, 0.0));
        for (got, want) in local.as_coeffs().iter().zip(want.as_coeffs()) {
            assert!((got - want).abs() < 1e-9, "{local:?}");
        }
    }

    /// [`ToolContext::square_box`] measures the box of a turned object square to the page, and the
    /// session's memo of the turned box is not used for it.
    #[test]
    fn a_box_kept_square_has_its_handles_on_the_page_bounds() {
        let (mut d, id) = doc_with_rect();
        let c = Vec2::new(150.0, 150.0);
        d.node_mut(id).unwrap().transform(Affine::translate(c) * Affine::rotate(-30f64.to_radians()) * Affine::translate(-c), false);
        let mut s = Selection::default();
        s.add(id);
        let (p, memo) = (paint(), crate::select::PreviewMemo::default());
        let turned = ToolContext { preview_memo: Some(&memo), ..cx(&d, &s, &p) };
        assert!((selection_box(&turned).unwrap().angle - 30.0).abs() < 1e-9);
        let square = ToolContext { square_box: true, ..turned };
        let bx = selection_box(&square).unwrap();
        // A 100 × 100 square turned 30° is 136.6 wide and high on the page.
        let half = 50.0 * (30f64.to_radians().cos() + 30f64.to_radians().sin());
        assert!(bx.angle == 0.0 && (bx.rect.width() - 2.0 * half).abs() < 1e-6 && (bx.rect.height() - 2.0 * half).abs() < 1e-6, "{bx:?}");
        let t = FreeTransformTool::default();
        let shown: Vec<Point> = t.overlays(&square).iter().filter_map(|o| if let Overlay::Anchor { p, .. } = o { Some(*p) } else { None }).collect();
        for corner in bx.corners() {
            assert!(shown.iter().any(|q| q.distance(corner) < 1e-9), "{corner:?} not in {shown:?}");
        }
        assert_eq!(t.cursor(&square, Point::new(150.0, 150.0 - half), Mods::default()), Cursor::ResizeV, "the top handle, upright");
        // Its size is one on the page; an upright object's box is the same on both, and names no basis.
        let size = |cx: &ToolContext| crate::select::box_size_params(cx, Rect::new(0.0, 0.0, 10.0, 10.0), 0).get("basis").cloned();
        assert_eq!((size(&square), size(&turned)), (Some(json!("page")), None));
        let (upright, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        assert_eq!(size(&ToolContext { square_box: true, ..cx(&upright, &s, &p) }), None);
    }

    /// A rotate or shear drag of a box kept square draws the previewed object's bounds on the page, not the box of
    /// the press turned or slanted with it.
    #[test]
    fn a_box_kept_square_stays_square_during_a_drag() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cmd = Mods { cmd: true, ..Default::default() };
        for (label, from, to, mods) in [("Rotate", (208.0, 92.0), (215.0, 130.0), Mods::default()), ("Shear", (150.0, 100.0), (170.0, 100.0), cmd)] {
            for square_box in [false, true] {
                let mut t = FreeTransformTool::default();
                let began = ToolContext { square_box, ..cx(&d, &s, &p) };
                t.pointer(&began, &ev(PointerKind::Down, from.0, from.1).with_mods(mods));
                let a = t.pointer(&began, &ev(PointerKind::Drag, to.0, to.1).with_mods(mods));
                assert_eq!(a[0], Action::Begin(label.into()));
                let Action::Preview(_, v) = &a[1] else { panic!("{a:?}") };
                let c: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
                let mut shown = d.clone();
                shown.node_mut(id).unwrap().transform(Affine::new([c[0], c[1], c[2], c[3], c[4], c[5]]), false);
                let now = ToolContext { square_box, interaction_doc: Some(&d), ..cx(&shown, &s, &p) };
                let corners = crate::select::selection_bounds(&now).unwrap();
                let on_page = [(corners.x0, corners.y0), (corners.x1, corners.y0), (corners.x1, corners.y1), (corners.x0, corners.y1)];
                let anchors: Vec<Point> =
                    t.overlays(&now).iter().filter_map(|o| if let Overlay::Anchor { p, .. } = o { Some(*p) } else { None }).collect();
                let square = on_page.iter().all(|c| anchors.iter().any(|a| a.distance(Point::from(*c)) < 1e-9));
                assert_eq!(square, square_box, "{label}: {anchors:?}");
                // A deferred preview supplies its measured box while the document stays at the press.
                let deferred_box = if square_box { selection_box(&now) } else { None };
                let deferred = ToolContext { interaction_doc: Some(&d), deferred_box, ..began };
                let held: Vec<Point> =
                    t.overlays(&deferred).iter().filter_map(|o| if let Overlay::Anchor { p, .. } = o { Some(*p) } else { None }).collect();
                assert!(
                    held.len() == anchors.len() && held.iter().zip(&anchors).all(|(a, b)| a.distance(*b) < 1e-9),
                    "{label}: {held:?}, {anchors:?}"
                );
            }
        }
    }

    #[test]
    fn cmd_side_handle_shears() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FreeTransformTool::default();
        let cmd = Mods { cmd: true, ..Default::default() };
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 100.0).with_mods(cmd));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 100.0).with_mods(cmd));
        assert_eq!(a[0], Action::Begin("Shear".into()));
        // Bottom edge fixed, top edge moved 20 right.
        let Action::Preview(_, v) = &a[1] else { panic!() };
        let c: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let m = Affine::new([c[0], c[1], c[2], c[3], c[4], c[5]]);
        assert!((m * Point::new(100.0, 200.0)).distance(Point::new(100.0, 200.0)) < 1e-9);
        assert!((m * Point::new(100.0, 100.0)).distance(Point::new(120.0, 100.0)) < 1e-9);
    }

    #[test]
    fn cmd_over_a_side_shows_the_shear_cursor_along_it() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FreeTransformTool::default();
        let cmd = Mods { cmd: true, ..Default::default() };
        let (top, left) = (Point::new(150.0, 100.0), Point::new(100.0, 150.0));
        assert_eq!(t.cursor(&cx, top, cmd), Cursor::ShearH);
        assert_eq!(t.cursor(&cx, left, cmd), Cursor::ShearV);
        // Without Cmd the sides scale; corners never shear.
        assert_eq!(t.cursor(&cx, top, Mods::default()), Cursor::ResizeV);
        assert_eq!(t.cursor(&cx, Point::new(200.0, 200.0), cmd), Cursor::Crosshair);
        // The cursor stays while the shear is dragged.
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 100.0).with_mods(cmd));
        t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 100.0).with_mods(cmd));
        assert_eq!(t.cursor(&cx, Point::new(170.0, 100.0), cmd), Cursor::ShearH);
    }

    #[test]
    fn modifiers_pressed_during_a_handle_drag_change_what_it_does() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FreeTransformTool::default();
        let cmd = Mods { cmd: true, ..Default::default() };
        let perspective = Mods { cmd: true, alt: true, shift: true, ..Default::default() };
        // Start dragging the bottom-right corner, then hold Cmd: Free Distort, a step of its own.
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 210.0, 210.0));
        assert_eq!(a[0], Action::Begin("Scale".into()));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 220.0, 230.0).with_mods(cmd));
        let corners = json!({"corners": [[100.0, 100.0], [200.0, 100.0], [220.0, 230.0], [100.0, 200.0]], "from": [100.0, 100.0, 200.0, 200.0]});
        assert_eq!(a, vec![Action::Cancel, Action::Begin("Distort".into()), Action::Preview("object.distort".into(), corners)]);
        // Cmd+Alt+Shift: Perspective Distort, still the same step.
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 220.0, 230.0).with_mods(perspective));
        assert!(matches!(&a[..], [Action::Preview(c, _)] if c == "object.distort"), "{a:?}");
        // Letting go of the keys scales again.
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 220.0, 230.0));
        assert_eq!(a[..2], [Action::Cancel, Action::Begin("Scale".into())]);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 220.0, 230.0)), vec![Action::Commit]);
        // Cmd held during a side handle's drag shears.
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 100.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 155.0, 100.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 100.0).with_mods(cmd));
        assert_eq!(a[..2], [Action::Cancel, Action::Begin("Shear".into())]);
    }

    #[test]
    fn distort_modes_emit_corners() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FreeTransformTool::default();
        t.set_option("mode", &json!("distort"));
        assert_eq!(t.options()["mode"], "distort");
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 220.0, 230.0));
        assert_eq!(a[0], Action::Begin("Distort".into()));
        assert_eq!(
            a[1],
            Action::Preview(
                "object.distort".into(),
                json!({"corners": [[100.0, 100.0], [200.0, 100.0], [220.0, 230.0], [100.0, 200.0]], "from": [100.0, 100.0, 200.0, 200.0]})
            )
        );
        t.pointer(&cx, &ev(PointerKind::Up, 220.0, 230.0));
        let q = distort_quad(Rect::new(0.0, 0.0, 10.0, 10.0), Handle::TopLeft, Vec2::new(2.0, 0.0), DistortMode::Perspective);
        assert_eq!(q[0], Point::new(2.0, 0.0));
        assert_eq!(q[1], Point::new(8.0, 0.0));
        assert_eq!(q[2], Point::new(10.0, 10.0));
    }

    /// The corners an `object.distort` preview sends.
    fn sent_corners(a: &[Action]) -> Vec<Point> {
        let Some(Action::Preview(c, v)) = a.last() else { panic!("{a:?}") };
        assert_eq!(c, "object.distort");
        v["corners"].as_array().unwrap().iter().map(|p| Point::new(p[0].as_f64().unwrap(), p[1].as_f64().unwrap())).collect()
    }

    fn assert_corners(got: &[Point], want: [(f64, f64); 4]) {
        for (g, w) in got.iter().zip(want) {
            assert!(g.distance(Point::new(w.0, w.1)) < 1e-9, "{got:?} != {want:?}");
        }
    }

    /// A 200 × 100 rectangle at (100, 100)–(300, 200), selected.
    fn wide_rect() -> (vectorcraft_doc::Document, Selection, vectorcraft_doc::NodeId) {
        let (mut d, id) = doc_with_rect();
        let wide = Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(2.0, 1.0) * Affine::translate((-100.0, -100.0));
        d.node_mut(id).unwrap().transform(wide, false);
        let mut s = Selection::default();
        s.add(id);
        (d, s, id)
    }

    /// In Free Distort, Shift or the Constrain option keeps the dragged corner on the diagonal
    /// through the opposite corner; the other three corners stay put.
    #[test]
    fn free_distort_corner_keeps_to_its_diagonal_with_shift_or_constrain() {
        let (d, s, _) = wide_rect();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let shift = Mods { shift: true, ..Default::default() };
        // The bottom-right corner dragged by (40, 60): along the diagonal (200, 100) that is
        // (40·200 + 60·100) / (200² + 100²) = 0.28 of it, (56, 28).
        let fixed = [(100.0, 100.0), (300.0, 100.0), (356.0, 228.0), (100.0, 200.0)];
        let drag = |t: &mut FreeTransformTool, m: Mods| {
            t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0).with_mods(m));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 260.0).with_mods(m));
            t.pointer(&cx, &ev(PointerKind::Up, 340.0, 260.0).with_mods(m));
            sent_corners(&a)
        };
        let mut t = FreeTransformTool::default();
        t.set_option("mode", &json!("distort"));
        assert_corners(&drag(&mut t, Mods::default()), [(100.0, 100.0), (300.0, 100.0), (340.0, 260.0), (100.0, 200.0)]);
        assert_corners(&drag(&mut t, shift), fixed);
        t.set_option("constrain", &json!(true));
        assert_corners(&drag(&mut t, Mods::default()), fixed);
        // Cmd+Shift on a corner in the Free Transform mode is Free Distort, constrained too.
        let mut t = FreeTransformTool::default();
        assert_corners(&drag(&mut t, Mods { cmd: true, shift: true, ..Default::default() }), fixed);
        // Cmd+Alt+Shift stays Perspective Distort, with Constrain on as well.
        t.set_option("constrain", &json!(true));
        let perspective = Mods { cmd: true, alt: true, shift: true, ..Default::default() };
        assert_corners(&drag(&mut t, perspective), [(100.0, 100.0), (300.0, 40.0), (300.0, 260.0), (100.0, 200.0)]);
        // The measurement label shows how far the corner moved.
        let cx = ToolContext { measurement_labels: true, ..cx };
        let mut t = FreeTransformTool::default();
        t.set_option("mode", &json!("distort"));
        t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0).with_mods(shift));
        t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 260.0).with_mods(shift));
        let want = cx.offset_label(56.0, 28.0);
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)), "{want}");
    }

    /// Shift pressed in the middle of a Free Distort corner drag constrains it from then on, in the
    /// same undo step; letting go frees the corner again.
    #[test]
    fn shift_pressed_during_a_free_distort_drag_constrains_it() {
        let (d, s, _) = wide_rect();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FreeTransformTool::default();
        t.set_option("mode", &json!("distort"));
        t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 310.0, 210.0));
        assert_eq!(a[0], Action::Begin("Distort".into()));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 260.0).with_mods(Mods { shift: true, ..Default::default() }));
        assert_eq!(a.len(), 1, "no new undo step: {a:?}");
        assert_corners(&sent_corners(&a), [(100.0, 100.0), (300.0, 100.0), (356.0, 228.0), (100.0, 200.0)]);
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 260.0));
        assert_corners(&sent_corners(&a), [(100.0, 100.0), (300.0, 100.0), (340.0, 260.0), (100.0, 200.0)]);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 340.0, 260.0)), vec![Action::Commit]);
    }

    /// A turned box is constrained along its own diagonal.
    #[test]
    fn a_turned_box_is_constrained_along_its_own_diagonal() {
        let (mut d, s, id) = wide_rect();
        let c = Vec2::new(200.0, 150.0);
        let turn = Affine::translate(c) * Affine::rotate(-30f64.to_radians()) * Affine::translate(-c);
        d.node_mut(id).unwrap().transform(turn, false);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let bx = selection_box(&cx).unwrap();
        assert!((bx.rect.width() - 200.0).abs() < 1e-9 && (bx.rect.height() - 100.0).abs() < 1e-9, "{bx:?}");
        let corner = Handle::BottomRight.pos(bx.rect);
        let (from, to) = (bx.to_doc() * corner, bx.to_doc() * (corner + Vec2::new(40.0, 60.0)));
        let mut t = FreeTransformTool::default();
        t.set_option("mode", &json!("distort"));
        t.set_option("constrain", &json!(true));
        t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
        let got = sent_corners(&t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y)));
        let want = bx.to_doc() * (corner + Vec2::new(56.0, 28.0));
        assert!(got[2].distance(want) < 1e-9, "{got:?} {want:?}");
        for (i, k) in [(0, Handle::TopLeft), (1, Handle::TopRight), (3, Handle::BottomLeft)] {
            assert!(got[i].distance(bx.to_doc() * k.pos(bx.rect)) < 1e-9, "{got:?}");
        }
    }

    /// A box with no size has no diagonal to move along; a line keeps to its own length.
    #[test]
    fn along_diagonal_of_a_degenerate_box() {
        assert_eq!(along_diagonal(Rect::new(5.0, 5.0, 5.0, 5.0), Handle::BottomRight, Vec2::new(3.0, 4.0)), Vec2::ZERO);
        assert_eq!(along_diagonal(Rect::new(5.0, 0.0, 5.0, 10.0), Handle::BottomRight, Vec2::new(3.0, 4.0)), Vec2::new(0.0, 4.0));
        let d = along_diagonal(Rect::new(0.0, 0.0, 10.0, 10.0), Handle::TopLeft, Vec2::new(1.0, 0.0));
        assert!(d.x.is_finite() && (d - Vec2::new(0.5, 0.5)).hypot() < 1e-12, "{d:?}");
    }

    #[test]
    fn distort_drag_shows_move_measurement_labels() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = |on: bool| ToolContext { measurement_labels: on, ..cx(&d, &s, &p) };
        let mut t = FreeTransformTool::default();
        t.set_option("mode", &json!("distort"));
        t.pointer(&cx(true), &ev(PointerKind::Down, 200.0, 200.0));
        t.pointer(&cx(true), &ev(PointerKind::Drag, 220.0, 230.0));
        let want = cx(true).offset_label(20.0, 30.0);
        assert!(t.overlays(&cx(true)).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)));
        t.pointer(&cx(true), &ev(PointerKind::Up, 220.0, 230.0));
        t.pointer(&cx(false), &ev(PointerKind::Down, 200.0, 200.0));
        t.pointer(&cx(false), &ev(PointerKind::Drag, 220.0, 230.0));
        assert!(t.overlays(&cx(false)).iter().all(|o| !matches!(o, Overlay::Measure { .. })));
    }

    /// The label a drag shows next to the pointer, and where.
    fn shown_measure(t: &FreeTransformTool, cx: &ToolContext) -> Option<(Point, String)> {
        t.overlays(cx).into_iter().find_map(|o| if let Overlay::Measure { p, text } = o { Some((p, text)) } else { None })
    }

    /// With Smart Guides' Transform Tools on, a Cmd side-handle shear shows its angle next to the
    /// pointer, with the Shear tool's sign: the top side moved right and the right side moved down
    /// by 20 pt on the 100 pt square slant 11.3° either way. Alt shears about the center.
    #[test]
    fn shear_drag_shows_its_angle_with_transform_tools_guides() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = |on: bool| ToolContext { transform_tools_guides: on, ..cx(&d, &s, &p) };
        let cmd = Mods { cmd: true, ..Default::default() };
        let shear = |c: &ToolContext, from: (f64, f64), to: (f64, f64), m: Mods| {
            let mut t = FreeTransformTool::default();
            t.pointer(c, &ev(PointerKind::Down, from.0, from.1).with_mods(m));
            let a = t.pointer(c, &ev(PointerKind::Drag, to.0, to.1).with_mods(m));
            assert_eq!(a[0], Action::Begin("Shear".into()));
            let shown = shown_measure(&t, c);
            assert_eq!(t.pointer(c, &ev(PointerKind::Up, to.0, to.1).with_mods(m)), vec![Action::Commit]);
            assert_eq!(shown_measure(&t, c), None, "the label goes with the drag");
            shown
        };
        let on = cx(true);
        let off = Vec2::new(on.tol(12.0), on.tol(12.0));
        assert_eq!(shear(&on, (150.0, 100.0), (170.0, 100.0), cmd), Some((Point::new(170.0, 100.0) + off, "11.3°".into())));
        assert_eq!(shear(&on, (200.0, 150.0), (200.0, 170.0), cmd), Some((Point::new(200.0, 170.0) + off, "-11.3°".into())));
        // About the center the lever is half as long: atan(20 / 50).
        let alt = Mods { alt: true, ..cmd };
        assert_eq!(shear(&on, (150.0, 100.0), (170.0, 100.0), alt).map(|m| m.1), Some("21.8°".into()));
        // A drag straight away from the side, at right angles to it, shears nothing.
        assert_eq!(shear(&on, (150.0, 100.0), (150.0, 90.0), cmd).map(|m| m.1), Some("0.0°".into()));
        assert_eq!(shear(&cx(false), (150.0, 100.0), (170.0, 100.0), cmd), None);
    }

    /// A handle drag that turns into a shear, and back into a scale, labels only what it does now.
    #[test]
    fn a_handle_drag_that_changes_operation_relabels_it() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = ToolContext { transform_tools_guides: true, ..cx(&d, &s, &p) };
        let cmd = Mods { cmd: true, ..Default::default() };
        let mut t = FreeTransformTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 100.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 90.0));
        let size = cx.size_label(100.0, 110.0);
        assert_eq!(shown_measure(&t, &cx).map(|m| m.1), Some(size.clone()));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 100.0).with_mods(cmd));
        assert_eq!(a[..2], [Action::Cancel, Action::Begin("Shear".into())]);
        assert_eq!(shown_measure(&t, &cx).map(|m| m.1), Some("11.3°".into()));
        t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 90.0));
        assert_eq!(shown_measure(&t, &cx).map(|m| m.1), Some(size));
    }
}
