use super::{
    Action, Affine, BoxHandle, Cursor, Handle, Homography, Mods, NodeId, NodeKind, Overlay, PerspectiveGrid, Plane, PlaneDrag, Point, PointerEvent,
    PointerKind, Press, Rect, Tool, ToolContext, ToolKey, Vec2, cell_steps, drag_handle, handles, json, scale_for_drag,
};

use super::widget::WidgetHit;

/// The Hide Grid button's command: hide the perspective grid.
fn hide_grid() -> Action {
    Action::Exec("perspective.grid.show".into(), json!({"visible": false}))
}

/// The position, Shift and Alt of a drag event: what a drag's preview depends on.
type DragAt = (Point, bool, bool);

fn drag_at(ev: &PointerEvent) -> DragAt {
    (ev.pos, ev.mods.shift, ev.mods.alt)
}

#[derive(Default)]
pub struct PerspectiveGridTool {
    drag: Option<Press>,
    /// Dragging a plane widget.
    plane: Option<PlaneDrag>,
    /// The last move of the drag in progress; none until it moves.
    shown: Option<DragAt>,
}

impl Tool for PerspectiveGridTool {
    fn id(&self) -> &'static str {
        "perspectiveGrid"
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return vec![] };
        match ev.kind {
            PointerKind::Down => self.shown = None,
            PointerKind::Drag => self.shown = Some(drag_at(ev)),
            _ => {}
        }
        match ev.kind {
            PointerKind::Down => {
                let mut pre = vec![];
                if !g.visible {
                    pre.push(Action::Exec("perspective.grid.show".into(), json!({"visible": true})));
                }
                match g.widget_hit_cx(cx, p) {
                    Some(WidgetHit::Plane(pl)) => {
                        pre.push(Action::Exec("perspective.plane.set".into(), json!({"plane": pl.id()})));
                        return pre;
                    }
                    // A press on a hidden grid shows it rather than hiding it again.
                    Some(WidgetHit::HideGrid) if g.visible => return vec![hide_grid()],
                    _ => {}
                }
                if let Some(d) = PlaneDrag::hit(&g, cx.tol(6.0), p) {
                    self.plane = Some(d);
                    pre.push(Action::Begin("Move Plane".into()));
                    return pre;
                }
                let tol = cx.tol(6.0);
                if !g.locked
                    && let Some((h, _)) = handles(&g, cx.tol(1.0))
                        .into_iter()
                        .filter(|(_, q)| q.distance(p) <= tol)
                        .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
                {
                    let steps = cell_steps(&g, cx.tol(1.0));
                    self.drag = Some(Press { handle: h, grid: g, at: p, steps });
                    pre.push(Action::Begin("Edit Perspective Grid".into()));
                }
                pre
            }
            PointerKind::Drag if self.plane.is_some() => self.plane.as_mut().and_then(|d| d.preview(cx, &g, p, ev.mods)).into_iter().collect(),
            PointerKind::Drag => match &self.drag {
                Some(press) => {
                    let mut dragged = drag_handle(press, p, ev.mods).definition_json();
                    // The handle leaves the view state alone: a plane key during the drag keeps its plane. The
                    // grid shows, also when the command is replayed where it was hidden.
                    dragged["visible"] = json!(true);
                    if let Some(fields) = dragged.as_object_mut() {
                        for key in ["plane", "locked", "lockStation", "snap", "rulers"] {
                            fields.remove(key);
                        }
                    }
                    vec![Action::Preview("perspective.grid.set".into(), dragged)]
                }
                None => vec![],
            },
            PointerKind::Up => {
                // The release can be the first event at its position or with its Shift and Alt.
                let moves = self.busy() && self.shown.is_some_and(|at| at != drag_at(ev));
                let mut out = if moves { self.pointer(cx, &PointerEvent { kind: PointerKind::Drag, ..*ev }) } else { vec![] };
                out.extend(self.deactivate(cx));
                out
            }
            PointerKind::DoubleClick => PlaneDrag::hit(&g, cx.tol(6.0), p).map(|d| d.options()).into_iter().collect(),
            _ => vec![],
        }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return vec![] };
        // The grid's handles hide with it.
        if !g.visible {
            return vec![];
        }
        let ink = [0x20, 0x20, 0x20];
        handles(&g, cx.tol(1.0))
            .into_iter()
            .map(|(h, p)| match h {
                Handle::VpLeft | Handle::VpRight | Handle::VpVertical => Overlay::Anchor { p, color: ink, filled: true, size: 7.0 },
                Handle::GroundLeft | Handle::GroundRight => Overlay::Anchor { p, color: ink, filled: true, size: 5.0 },
                Handle::Cell => Overlay::Handle { p, color: ink },
                _ => Overlay::Anchor { p, color: ink, filled: false, size: 6.0 },
            })
            .collect()
    }
    fn cursor(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Cursor {
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return Cursor::Arrow };
        let tol = cx.tol(6.0);
        if self.plane.is_some() || PlaneDrag::hit(&g, tol, p).is_some() {
            return Cursor::Move;
        }
        if g.locked {
            return Cursor::Arrow;
        }
        match handles(&g, cx.tol(1.0)).into_iter().find(|(_, q)| q.distance(p) <= tol).map(|h| h.0) {
            Some(Handle::Horizon | Handle::Height | Handle::Cell) => Cursor::ResizeV,
            Some(Handle::ExtentLeft | Handle::ExtentRight) => Cursor::ResizeH,
            Some(_) => Cursor::Move,
            None => Cursor::Arrow,
        }
        .turned(cx.view_angle())
    }
    /// Escape during a handle or plane widget drag cancels it: the grid and the plane go back to
    /// the start of the drag.
    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key != ToolKey::Escape || !self.busy() {
            return vec![];
        }
        (self.drag, self.plane) = (None, None);
        vec![Action::Cancel]
    }
    fn busy(&self) -> bool {
        self.drag.is_some() || self.plane.is_some()
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        match (self.drag.take(), self.plane.take()) {
            (None, None) => vec![],
            _ => vec![Action::Commit],
        }
    }
}

// ---------- Perspective Selection tool ----------

#[derive(Clone, Debug, Default)]
enum SelDrag {
    #[default]
    Idle,
    /// Pressed on an object: moves `ids` once the pointer leaves the drag threshold. `perp`: along
    /// the plane's normal (5 pressed while dragging); `shift`: Shift at the last event; `copy`: whether
    /// the move copies ([`ToolContext::drag_copies`]).
    Move { ids: Vec<NodeId>, from: Point, last: Point, plane: Plane, began: bool, perp: bool, copy: bool, shift: bool },
    /// Dragging `handle` of the perspective bounding box `rect` (plane space, on `plane` at `depth`):
    /// scales `ids`, the selected objects on `plane` ([`PerspectiveGrid::resized_together`]).
    Scale { ids: Vec<NodeId>, plane: Plane, depth: f64, rect: Rect, handle: BoxHandle },
    /// Dragging a plane widget.
    Plane(PlaneDrag),
}

/// The Perspective Selection tool: selects, moves (Shift constrains to plane-space 45° directions,
/// Alt copies; press 5 while dragging to move perpendicular to the plane) and scales (bounding-box
/// handles; Shift proportional, Alt from the center) objects within their perspective planes; the
/// arrow keys nudge them in perspective. Moves and nudges take the whole selection, each object along
/// its own plane; the handles scale only the objects on the box's plane. A selected object that reaches
/// past its plane's horizon stays where it is ([`PerspectiveGrid::left_out`]), and a status message says so.
#[derive(Default)]
pub struct PerspectiveSelectionTool {
    drag: SelDrag,
    /// The last move of the drag in progress; none until it moves.
    shown: Option<DragAt>,
    measure: Option<(Point, String)>,
}

/// The selection's perspective bounding box: plane, depth, plane-space rect and the homography
/// that draws it.
fn selection_persp_box(cx: &ToolContext, g: &PerspectiveGrid) -> Option<(Plane, f64, Rect, Homography)> {
    let targets = g.selection_targets(cx.doc, &cx.selection.objects);
    let (plane, depth, rect) = g.plane_bounds(cx.doc, &targets)?;
    Some((plane, depth, rect, g.homography_at(plane, depth)?))
}

/// The status message about the selected objects that a drag leaves out ([`PerspectiveGrid::left_out`]).
fn left_out_status(cx: &ToolContext, g: &PerspectiveGrid) -> Option<Action> {
    let out = g.left_out(cx.doc, &g.selection_targets(cx.doc, &cx.selection.objects));
    super::left_out_message(out.len()).map(Action::Status)
}

/// The handle of the perspective box (`rect` drawn by `h`) within `tol` of `p`.
fn persp_handle_at(rect: Rect, h: &Homography, p: Point, tol: f64) -> Option<BoxHandle> {
    BoxHandle::ALL.into_iter().find(|k| h.apply(k.pos(rect)).is_some_and(|q| q.distance(p) <= tol))
}

/// The resize cursor that fits a handle seen in direction `d` from the box's centre.
pub(super) fn resize_cursor(d: Vec2) -> Cursor {
    // Counter-clockwise degrees on screen (y down), folded to 0..180.
    let a = (-d.y).atan2(d.x).to_degrees().rem_euclid(180.0);
    match a {
        a if !(22.5..157.5).contains(&a) => Cursor::ResizeH,
        a if a < 67.5 => Cursor::ResizeNeSw,
        a if a < 112.5 => Cursor::ResizeV,
        _ => Cursor::ResizeNwSe,
    }
}

impl PerspectiveSelectionTool {
    /// The `perspective.move` preview for the move drag (and its measurement label).
    fn move_preview(&mut self, cx: &ToolContext, g: &PerspectiveGrid) -> Option<Action> {
        let SelDrag::Move { ids, from, last, plane, perp, copy, shift, .. } = &self.drag else { return None };
        let move_plane = if g.plane == Plane::None { *plane } else { g.plane };
        let at =
            ids.first().and_then(|id| g.attachment_of(cx.doc, *id)).or((move_plane != Plane::None).then_some((move_plane, g.offset(move_plane))));
        let constrained = if *shift && !*perp {
            at.and_then(|(plane, depth)| {
                let delta = g.plane_delta(plane, depth, *from, *last)?;
                Some(super::constrain_move_delta(delta).1)
            })
        } else {
            None
        };
        let mut v = json!({"ids": crate::json_ids(ids), "from": [from.x, from.y], "to": [last.x, last.y], "copy": copy, "perpendicular": perp});
        if *shift && !*perp {
            v["constrain"] = json!(true);
        }
        if move_plane != Plane::None {
            v["plane"] = json!(move_plane.id());
        }
        self.measure = at.and_then(|(pl, depth)| {
            let text = if *perp {
                format!("dZ: {}", cx.len(g.depth_at(pl, depth, *from, *last)? - depth))
            } else {
                let d = constrained.unwrap_or(g.plane_delta(pl, depth, *from, *last)?);
                cx.offset_label(d.x, d.y)
            };
            Some((*last, text))
        });
        Some(Action::Preview("perspective.move".into(), v))
    }
}

impl Tool for PerspectiveSelectionTool {
    fn id(&self) -> &'static str {
        "perspectiveSelection"
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let (p, m) = (ev.pos, ev.mods);
        match ev.kind {
            PointerKind::Down => self.shown = None,
            PointerKind::Drag => self.shown = Some(drag_at(ev)),
            PointerKind::Up => {
                // The release can be the first event at its position or with its Shift and Alt.
                let moves = self.busy() && self.shown.is_some_and(|at| at != drag_at(ev));
                let mut out = if moves { self.pointer(cx, &PointerEvent { kind: PointerKind::Drag, ..*ev }) } else { vec![] };
                out.extend(self.deactivate(cx));
                return out;
            }
            _ => {}
        }
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return vec![] };
        match (ev.kind, std::mem::take(&mut self.drag)) {
            (PointerKind::Down, _) => {
                self.measure = None;
                match g.widget_hit_cx(cx, p) {
                    Some(WidgetHit::Plane(pl)) => return vec![Action::Exec("perspective.plane.set".into(), json!({"plane": pl.id()}))],
                    Some(WidgetHit::HideGrid) if g.visible => return vec![hide_grid()],
                    _ => {}
                }
                if let Some(d) = PlaneDrag::hit(&g, cx.tol(6.0), p) {
                    self.drag = SelDrag::Plane(d);
                    return vec![Action::Begin("Move Plane".into())];
                }
                if let Some((plane, depth, rect, h)) = selection_persp_box(cx, &g)
                    && let Some(handle) = persp_handle_at(rect, &h, p, cx.tol(5.0))
                    && let Some(ids) = g.resized_together(cx.doc, &g.editable_together(cx.doc, g.selection_targets(cx.doc, &cx.selection.objects)))
                {
                    self.drag = SelDrag::Scale { ids, plane, depth, rect, handle };
                    let mut out = vec![Action::Begin("Scale in Perspective".into())];
                    out.extend(left_out_status(cx, &g));
                    return out;
                }
                let Some(hit) = vectorcraft_doc::hit::hit_test(cx.doc, p, cx.hit_options()) else {
                    return vec![Action::Exec("select.set".into(), json!({"ids": []}))];
                };
                let top = hit.top_object(cx.isolation);
                let mut acts = vec![];
                let pressed = g.selection_targets(cx.doc, &[top]);
                let together = g.editable_together(cx.doc, g.selection_targets(cx.doc, &cx.selection.objects));
                // A press on one of these objects, or on what goes with one, keeps the selection. A press
                // on a selected object that an edit leaves out selects it alone.
                let with_top: Vec<NodeId> = together.iter().copied().chain([top]).collect();
                let ids = if !together.is_empty() && g.selection_targets(cx.doc, &with_top) == together {
                    together
                } else {
                    acts.push(Action::Exec("select.set".into(), json!({"ids": [top.0]})));
                    pressed.clone()
                };
                // Selecting an object in perspective makes its plane the active one.
                let mut plane = g.plane;
                if let Some((pl, _)) = pressed.first().and_then(|id| g.attachment_of(cx.doc, *id))
                    && pl != g.plane
                {
                    acts.push(Action::Exec("perspective.plane.set".into(), json!({"plane": pl.id()})));
                    plane = pl;
                }
                self.drag = SelDrag::Move { ids, from: p, last: p, plane, began: false, perp: false, copy: m.alt, shift: m.shift };
                acts
            }
            (PointerKind::Drag, SelDrag::Move { ids, from, plane, began, perp, copy: copied, .. }) => {
                if !began && p.distance(from) < cx.tol(3.0) {
                    self.drag = SelDrag::Move { ids, from, last: p, plane, began, perp, copy: m.alt, shift: m.shift };
                    return vec![];
                }
                let mut out = vec![];
                let copy = cx.drag_copies(m.alt, began && copied);
                if !began {
                    out.push(Action::Begin(if copy { "Copy in Perspective" } else { "Move in Perspective" }.into()));
                    out.extend(left_out_status(cx, &g));
                }
                self.drag = SelDrag::Move { ids, from, last: p, plane, began: true, perp, copy, shift: m.shift };
                out.extend(self.move_preview(cx, &g));
                out
            }
            (PointerKind::Drag, SelDrag::Scale { ids, plane, depth, rect, handle }) => {
                let q = g.homography_at(plane, depth).and_then(|h| h.inverse()).and_then(|hi| hi.apply(p));
                self.drag = SelDrag::Scale { ids: ids.clone(), plane, depth, rect, handle };
                let Some(q) = q else { return vec![] };
                let a = scale_for_drag(rect, handle, q, m.shift, m.alt);
                let nr = a.transform_rect_bbox(rect);
                self.measure = Some((p, cx.size_label(nr.width(), nr.height())));
                // `onePlane` makes Transform Again leave out the objects on other planes too.
                let params = json!({"ids": crate::json_ids(&ids), "matrix": crate::select::matrix_json(a), "onePlane": true});
                vec![Action::Preview("perspective.transform".into(), params)]
            }
            (PointerKind::Drag, SelDrag::Plane(mut d)) => {
                let out = d.preview(cx, &g, p, m).into_iter().collect();
                self.drag = SelDrag::Plane(d);
                out
            }
            (PointerKind::DoubleClick, d) => {
                self.drag = d;
                if let Some(w) = PlaneDrag::hit(&g, cx.tol(6.0), p) {
                    return vec![w.options()];
                }
                // Type in perspective: Edit Text, then type.
                match vectorcraft_doc::hit::hit_test(cx.doc, p, cx.hit_options()).map(|h| h.top_object(cx.isolation)) {
                    Some(id) if cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)) && n.projection().is_some()) => {
                        vec![Action::Exec("perspective.editText".into(), json!({"id": id.0})), Action::SwitchTool("type".into())]
                    }
                    _ => vec![],
                }
            }
            // Automatic Plane Positioning: Shift held over an anchor point of art in perspective or
            // over a gridline intersection, with no button down. During a drag Shift constrains.
            (PointerKind::Move, SelDrag::Idle) if m.shift => super::infer::hover_action(cx, &g, p).into_iter().collect(),
            (_, d) => {
                self.drag = d;
                vec![]
            }
        }
    }
    /// Escape during a move, a resize or a plane widget drag cancels it: the objects and the plane
    /// go back to the start of the drag. With no drag, Escape puts a plane that Automatic Plane
    /// Positioning holds back in its place.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.busy() {
            self.measure = None;
            return match std::mem::take(&mut self.drag) {
                SelDrag::Move { began: false, .. } => vec![],
                _ => vec![Action::Cancel],
            };
        }
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return vec![] };
        if key == ToolKey::Escape && g.inferred.is_some() {
            return vec![Action::Exec("perspective.plane.infer".into(), json!({"clear": true}))];
        }
        if let (ToolKey::Digit(5), SelDrag::Move { perp, began, shift, .. }) = (key, &mut self.drag) {
            *perp = !*perp;
            *shift = mods.shift;
            return if *began { self.move_preview(cx, &g).into_iter().collect() } else { vec![] };
        }
        if matches!(key, ToolKey::Digit(1..=4))
            && let SelDrag::Move { began, plane, shift, .. } = &mut self.drag
        {
            *shift = mods.shift;
            if g.plane != Plane::None {
                *plane = g.plane;
            }
            return if *began { self.move_preview(cx, &g).into_iter().collect() } else { vec![] };
        }
        let (dx, dy) = match key {
            ToolKey::Left => (-1, 0),
            ToolKey::Right => (1, 0),
            ToolKey::Up => (0, -1),
            ToolKey::Down => (0, 1),
            _ => return vec![],
        };
        if !self.claims_key(cx, key) {
            return vec![];
        }
        vec![Action::Exec("perspective.nudge".into(), json!({"dx": dx, "dy": dy, "big": mods.shift, "fine": mods.cmd, "copy": mods.alt}))]
    }
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        // The arrows nudge a selection in perspective.
        matches!(key, ToolKey::Left | ToolKey::Right | ToolKey::Up | ToolKey::Down)
            && matches!(self.drag, SelDrag::Idle)
            && cx.selection.anchors.is_empty()
            && PerspectiveGrid::try_current(cx.doc)
                .is_ok_and(|g| g.selection_targets(cx.doc, &cx.selection.objects).iter().any(|id| g.attachment_of(cx.doc, *id).is_some()))
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        // The selection's bounding box in perspective, in its plane's colour, with its handles.
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return vec![] };
        let mut out = vec![];
        if let Some((plane, _, rect, h)) = selection_persp_box(cx, &g) {
            let corners: Vec<Point> = crate::xform::rect_corners(rect).iter().filter_map(|q| h.apply(*q)).collect();
            if corners.len() == 4 {
                out.push(Overlay::Path { path: crate::xform::polygon(&corners, true), color: plane.color(), width: 1.0, dashed: false });
            }
            for k in BoxHandle::ALL {
                if let Some(q) = h.apply(k.pos(rect)) {
                    out.push(Overlay::Anchor { p: q, color: plane.color(), filled: false, size: 6.0 });
                }
            }
        }
        if cx.measurement_labels
            && let Some((p, t)) = &self.measure
        {
            out.push(Overlay::Measure { p: *p, text: t.clone() });
        }
        out
    }
    fn cursor(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Cursor {
        let Ok(g) = PerspectiveGrid::try_current(cx.doc) else { return Cursor::Arrow };
        let handle = match &self.drag {
            SelDrag::Scale { handle, .. } => Some(*handle),
            SelDrag::Move { began: true, .. } | SelDrag::Plane(_) => return Cursor::Move,
            _ => None,
        };
        if PlaneDrag::hit(&g, cx.tol(6.0), p).is_some() {
            return Cursor::Move;
        }
        if let Some((_, _, rect, h)) = selection_persp_box(cx, &g)
            && let Some(k) = handle.or_else(|| persp_handle_at(rect, &h, p, cx.tol(5.0)))
            && let (Some(a), Some(c)) = (h.apply(k.pos(rect)), h.apply(rect.center()))
        {
            // The handle's direction on screen: the view turns it clockwise.
            return resize_cursor((Affine::rotate(cx.view_angle().to_radians()) * (a - c).to_point()).to_vec2());
        }
        Cursor::Arrow
    }
    fn busy(&self) -> bool {
        !matches!(self.drag, SelDrag::Idle)
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.measure = None;
        match std::mem::take(&mut self.drag) {
            SelDrag::Move { began: true, .. } | SelDrag::Scale { .. } | SelDrag::Plane(_) => vec![Action::Commit],
            _ => vec![],
        }
    }
}
