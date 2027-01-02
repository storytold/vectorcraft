//! Slice tool (Shift+K) and Slice Selection tool.
//!
//! The Slice tool drags out a user slice (Shift: a square, Alt: from its centre), snapping to the
//! ruler guides and, like the drawing tools, to art: the drag previews `object.slice.create` and
//! commits it as one undo step. The Slice Selection tool clicks a slice to select it (Shift adds or
//! drops it), drags the selected slices to move them (`object.slice.move`: an object slice moves
//! its object, and the slices snap together as the Selection tool's move does), drags a selected
//! user slice's edge or corner handle to resize it (`object.slice.setRect`: what the handle moves
//! snaps as the Slice tool's drag does, Shift keeps the proportions and Alt resizes about the
//! center), opens Slice Options on a double click and deletes the selected slices with Delete.
//! Cmd/Ctrl pressed during a move or a resize suspends its snapping until it is let go. Hidden or
//! locked slices (View menu) can't be picked.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, OrientedBox, SliceSource};

use crate::bbox::{Handle, hit_handle, move_delta, scale_for_drag};
use crate::guides::{DrawSnap, PointSnap, Targets};
use crate::select::{MoveSnap, past_box};
use crate::shape::drag_rect;
use crate::xform::{BLUE, polygon, rect_corners};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, PressCmd, Tool, ToolContext, ToolKey, json_ids};

/// Create a slice tool by id (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    Some(match id {
        "slice" => Box::new(SliceTool::default()),
        "sliceSelection" => Box::new(SliceSelectionTool::default()),
        _ => return None,
    })
}

fn rect_json(r: Rect) -> Value {
    json!({ "x": r.x0, "y": r.y0, "width": r.width(), "height": r.height() })
}

/// A rectangle with a size (a drag along one axis has none).
fn has_area(r: Rect) -> bool {
    r.width() > 1e-6 && r.height() > 1e-6
}

/// When the Slice tool snaps a point.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// The pointer hovers before a press.
    Hover,
    /// The first corner is pressed: the targets are gathered afresh.
    Press,
    /// The other corner is dragged: the press's targets are kept.
    Drag,
}

/// Snap `p` as the drawing tools do ([`DrawSnap`]), then to the nearest ruler guide within reach
/// (guides win, and the Smart Guides are then not shown), unless the guides are hidden or Allow
/// Snapping is off.
fn snap(draw: &mut DrawSnap, cx: &ToolContext, p: Point, phase: Phase) -> (Point, Vec<Overlay>) {
    let mut q = match phase {
        Phase::Hover => draw.hover(cx, p, &[], None),
        Phase::Press => draw.press(cx, p, &[], None),
        Phase::Drag => draw.drag(cx, p, None),
    };
    let mut ov = draw.guides().to_vec();
    let tol = cx.tol(5.0);
    let guides = if cx.guides_visible && cx.allow_snapping { cx.doc.ruler_guides() } else { vec![] };
    let nearest = |vertical: bool, v: f64| {
        guides
            .iter()
            .filter(|g| {
                g.vertical == vertical && g.slant().is_none() && (g.pos - v).abs() <= tol && cx.doc.guide_shown(g) && cx.doc.guide_passes(g, p, tol)
            })
            .min_by(|a, b| (a.pos - v).abs().total_cmp(&(b.pos - v).abs()))
    };
    if let Some(g) = nearest(true, p.x) {
        q.x = g.pos;
        ov.clear();
        draw.forget_object();
    }
    if let Some(g) = nearest(false, p.y) {
        q.y = g.pos;
        ov.clear();
        draw.forget_object();
    }
    (q, ov)
}

/// The Slice tool: drag to make a user slice.
#[derive(Default)]
pub struct SliceTool {
    start: Option<Point>,
    last: Point,
    began: bool,
    guides: Vec<Overlay>,
    /// Smart Guides for the slice's corners, and for the pointer hovering before a press.
    snap: DrawSnap,
}

impl Tool for SliceTool {
    fn id(&self) -> &'static str {
        "slice"
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    /// None where a ruler guide takes the corner.
    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<crate::HoverTarget> {
        self.snap.hover_object(cx, p)
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.start.is_none() {
            self.guides.clear();
            self.snap.clear();
        }
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Move => {
                if self.start.is_none() {
                    self.guides = snap(&mut self.snap, cx, ev.pos, Phase::Hover).1;
                }
                vec![]
            }
            PointerKind::Down => {
                let (p, guides) = snap(&mut self.snap, cx, ev.pos, Phase::Press);
                (self.start, self.last, self.began, self.guides) = (Some(p), p, false, guides);
                vec![]
            }
            PointerKind::Drag => {
                let Some(start) = self.start else { return vec![] };
                let (p, guides) = snap(&mut self.snap, cx, ev.pos, Phase::Drag);
                (self.last, self.guides) = (p, guides);
                let mut out = vec![];
                if !self.began {
                    if p.distance(start) < cx.tol(2.0) {
                        return out;
                    }
                    self.began = true;
                    out.push(Action::Begin("Slice".into()));
                }
                let r = drag_rect(start, p, ev.mods);
                if has_area(r) {
                    out.push(Action::Preview("object.slice.create".into(), rect_json(r)));
                }
                out
            }
            PointerKind::Up => {
                self.guides.clear();
                self.snap.clear();
                let began = std::mem::take(&mut self.began);
                if self.start.take().is_some() && began { vec![Action::Commit] } else { vec![] }
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.began { self.deactivate(_cx) } else { vec![] }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        match self.start {
            Some(s) if self.began => {
                let d = self.last - s;
                let mut o = self.guides.clone();
                if cx.measurement_labels {
                    o.push(Overlay::Measure { p: self.last, text: cx.size_label(d.x.abs(), d.y.abs()) });
                }
                o
            }
            // The hovering pointer's Smart Guides.
            None => self.guides.clone(),
            _ => vec![],
        }
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::Slice
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.start = None;
        self.guides.clear();
        self.snap.clear();
        if std::mem::take(&mut self.began) { vec![Action::Cancel] } else { vec![] }
    }
}

#[derive(Clone, Debug)]
enum Drag {
    Move { start: Point, ids: Vec<NodeId>, began: bool },
    Resize { id: NodeId, handle: Handle, rect: Rect, began: bool },
}

impl Drag {
    fn began(&self) -> bool {
        match self {
            Drag::Move { began, .. } | Drag::Resize { began, .. } => *began,
        }
    }
}

/// What a user slice's handle snaps to, gathered when it is pressed: the art's bounds, and with Snap
/// to Slices the other user slices, through [`PointSnap`], as a bounding-box handle snaps, and the
/// ruler guides on their own.
struct ResizeSnap {
    art: PointSnap,
    rulers: Targets,
}

impl ResizeSnap {
    /// For a handle of user slice `id`.
    fn new(cx: &ToolContext, id: NodeId) -> Self {
        Self {
            art: PointSnap::scaling_slice(cx, id, || Targets::collect(cx.snap_art(), &[], None)),
            rulers: Targets::rulers(&ToolContext { guides_visible: true, ..*cx }),
        }
    }

    /// Snap the resize `a` ([`scale_for_drag`]) of the slice `rect` by `handle`: the handle snaps
    /// as a bounding-box handle does ([`PointSnap::snap_scale`]), then a ruler guide within 5 px of
    /// where that leaves it takes what the handle moves on its axis, as [`snap`] does for a drawn
    /// slice's corner. Returns the scale and the guides showing why.
    fn scale(&self, cx: &ToolContext, rect: Rect, handle: Handle, a: Affine, m: Mods) -> (Affine, Vec<Overlay>) {
        let bx = OrientedBox::aligned(rect);
        let (a, ov) = self.art.snap_scale(cx, &bx, handle, a, m.shift, m.alt);
        // The ruler guides may have been hidden, or Allow Snapping turned off, since the press.
        if !cx.guides_visible || !cx.allow_snapping {
            return (a, ov);
        }
        let (b, guide) = self.rulers.snap_scale(&bx, handle, a, m.shift, m.alt, cx.tol(5.0));
        let (r, s) = (a.transform_rect_bbox(rect), b.transform_rect_bbox(rect));
        let moved = [r.x0 - s.x0, r.y0 - s.y0, r.x1 - s.x1, r.y1 - s.y1].iter().any(|d| d.abs() > 1e-9);
        if moved || !guide.is_empty() { (b, guide) } else { (a, ov) }
    }
}

/// The Slice Selection tool: select, move, resize and delete slices.
#[derive(Default)]
pub struct SliceSelectionTool {
    drag: Option<Drag>,
    /// What the user slice handle being dragged snaps to.
    snap: Option<ResizeSnap>,
    /// What the slices being moved snap to, gathered when the move begins.
    moving: Option<MoveSnap>,
    /// The guides showing what the move or the resize snapped to.
    guides: Vec<Overlay>,
    /// Whether the Cmd/Ctrl held was down at the press: only one pressed after it suspends snapping.
    cmd: PressCmd,
}

/// Can the slices be picked (not hidden or locked)?
fn pickable(cx: &ToolContext) -> bool {
    !cx.slices_hidden && !cx.slices_locked
}

/// The user or object slice under `p` (the smallest one where several overlap).
fn slice_at(cx: &ToolContext, p: Point) -> Option<NodeId> {
    // The art's size places only auto slices, which can't be picked.
    let lay = cx.doc.slice_layout(|_| None);
    let hit = lay.iter().filter(|a| a.source != SliceSource::Auto && a.rect.contains(p));
    hit.min_by(|a, b| a.rect.area().total_cmp(&b.rect.area())).and_then(|a| a.id)
}

/// A handle of a selected user slice under `p`: (slice, handle, its rectangle).
fn handle_at(cx: &ToolContext, p: Point) -> Option<(NodeId, Handle, Rect)> {
    cx.selection.slices.iter().filter_map(|id| cx.doc.slice(*id)).find_map(|s| hit_handle(s.rect, p, cx.tol(5.0)).map(|h| (s.id, h, s.rect)))
}

impl SliceSelectionTool {
    /// Select `ids` only.
    fn select(ids: &[NodeId]) -> Action {
        Action::Exec("object.slice.select".into(), json!({ "slices": json_ids(ids) }))
    }

    /// Forget what the drag snapped to and the guides showing it.
    fn clear_snap(&mut self) {
        (self.snap, self.moving) = (None, None);
        self.guides.clear();
    }
}

impl Tool for SliceSelectionTool {
    fn id(&self) -> &'static str {
        "sliceSelection"
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn pointer_cmd_released(&mut self) {
        self.cmd.release();
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let (p, m) = (ev.pos, ev.mods);
        self.cmd.note(ev);
        match (ev.kind, self.drag.clone()) {
            (PointerKind::Down, _) => {
                self.drag = None;
                self.clear_snap();
                if !pickable(cx) {
                    return vec![];
                }
                if let Some((id, handle, rect)) = handle_at(cx, p) {
                    self.drag = Some(Drag::Resize { id, handle, rect, began: false });
                    self.snap = Some(ResizeSnap::new(cx, id));
                    return vec![];
                }
                let selected = &cx.selection.slices;
                match slice_at(cx, p) {
                    Some(id) if m.shift => vec![Action::Exec("object.slice.select".into(), json!({ "slices": [id.0], "toggle": true }))],
                    Some(id) if selected.contains(&id) => {
                        self.drag = Some(Drag::Move { start: p, ids: selected.clone(), began: false });
                        vec![]
                    }
                    Some(id) => {
                        self.drag = Some(Drag::Move { start: p, ids: vec![id], began: false });
                        vec![Self::select(&[id])]
                    }
                    None if !m.shift && !selected.is_empty() => vec![Self::select(&[])],
                    None => vec![],
                }
            }
            (PointerKind::Drag, Some(Drag::Move { start, ids, began })) => {
                let mut out = vec![];
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    // Gathered before the first preview moves anything.
                    self.moving = Some(MoveSnap::of_slices(cx, &ids));
                    out.push(Action::Begin("Move Slice".into()));
                }
                let mut d = move_delta(start, p, m.shift, cx.constrain_angle);
                self.guides.clear();
                if !self.cmd.suspends_snapping(m)
                    && let Some(s) = &mut self.moving
                {
                    (d, self.guides) = if m.shift { s.snap_along(cx, start, d, false) } else { s.snap(cx, start, d, false) };
                }
                out.push(Action::Preview("object.slice.move".into(), json!({ "slices": json_ids(&ids), "dx": d.x, "dy": d.y })));
                self.drag = Some(Drag::Move { start, ids, began: true });
                out
            }
            (PointerKind::Drag, Some(Drag::Resize { id, handle, rect, began })) => {
                let mut out = vec![];
                if !began {
                    out.push(Action::Begin("Resize Slice".into()));
                }
                self.drag = Some(Drag::Resize { id, handle, rect, began: true });
                let mut a = scale_for_drag(rect, handle, p, m.shift, m.alt);
                self.guides.clear();
                if !self.cmd.suspends_snapping(m)
                    && let Some(s) = &self.snap
                {
                    (a, self.guides) = s.scale(cx, rect, handle, a, m);
                }
                let r = a.transform_rect_bbox(rect);
                if has_area(r) {
                    let mut v = rect_json(r);
                    v["id"] = json!(id.0);
                    out.push(Action::Preview("object.slice.setRect".into(), v));
                }
                out
            }
            (PointerKind::Up, Some(d)) => {
                self.drag = None;
                self.clear_snap();
                if d.began() { vec![Action::Commit] } else { vec![] }
            }
            (PointerKind::DoubleClick, _) => {
                self.drag = None;
                self.clear_snap();
                match slice_at(cx, p).filter(|_| pickable(cx)) {
                    Some(id) if cx.selection.slices == [id] => vec![Action::Dialog("sliceOptions".into(), json!({}))],
                    Some(id) => vec![Self::select(&[id]), Action::Dialog("sliceOptions".into(), json!({}))],
                    None => vec![],
                }
            }
            _ => vec![],
        }
    }

    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Delete | ToolKey::Backspace) && !cx.selection.slices.is_empty() && pickable(cx)
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        match key {
            ToolKey::Delete | ToolKey::Backspace if self.drag.is_none() && self.claims_key(cx, key) => {
                vec![Action::Exec("object.slice.delete".into(), json!({}))]
            }
            ToolKey::Escape => self.deactivate(cx),
            _ => vec![],
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = vec![];
        for id in &cx.selection.slices {
            let Some(r) = cx.doc.slice_bounds(*id) else { continue };
            o.push(Overlay::Path { path: polygon(&rect_corners(r), true), color: BLUE, width: 1.0, dashed: false });
            if cx.doc.slice(*id).is_some() && pickable(cx) {
                o.extend(Handle::ALL.iter().map(|h| Overlay::Anchor { p: h.pos(r), color: BLUE, filled: false, size: 7.0 }));
            }
        }
        o.extend(self.guides.iter().cloned());
        // Smart Guides › Transform Tools: W/H while resizing; Measurement Labels: while moving.
        if let Some(Drag::Resize { id, began: true, .. }) = self.drag.as_ref()
            && cx.transform_tools_guides
            && let Some(r) = cx.doc.slice_bounds(*id)
        {
            o.push(Overlay::Measure { p: past_box(cx, r), text: cx.size_label(r.width(), r.height()) });
        }
        if let Some(Drag::Move { ids, began: true, .. }) = self.drag.as_ref()
            && cx.measurement_labels
            && let Some(r) = ids.iter().filter_map(|id| cx.doc.slice_bounds(*id)).reduce(|a, b| a.union(b))
        {
            o.push(Overlay::Measure { p: past_box(cx, r), text: cx.size_label(r.width(), r.height()) });
        }
        o
    }

    fn cursor(&self, cx: &ToolContext, p: Point, _m: Mods) -> Cursor {
        match handle_at(cx, p).filter(|_| pickable(cx)).map(|(_, h, _)| h) {
            Some(Handle::Top | Handle::Bottom) => Cursor::ResizeV,
            Some(Handle::Left | Handle::Right) => Cursor::ResizeH,
            Some(Handle::TopLeft | Handle::BottomRight) => Cursor::ResizeNwSe,
            Some(Handle::TopRight | Handle::BottomLeft) => Cursor::ResizeNeSw,
            None => Cursor::SliceSelect,
        }
        .turned(cx.view_angle())
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.clear_snap();
        if self.drag.take().is_some_and(|d| d.began()) { vec![Action::Cancel] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use craft_geom::{Vec2, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Guide, Node, Selection, Slice};

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    fn with(kind: PointerKind, x: f64, y: f64, m: Mods) -> PointerEvent {
        ev(kind, x, y).with_mods(m)
    }

    fn create_preview(a: &[Action]) -> Option<Value> {
        a.iter().find_map(|a| match a {
            Action::Preview(c, v) if c == "object.slice.create" => Some(v.clone()),
            _ => None,
        })
    }

    #[test]
    fn the_hover_object_is_the_one_the_first_corner_lands_on() {
        let (mut doc, rect) = doc_with_rect();
        let (selection, paint) = (Selection::default(), paint());
        let named = |doc: &Document| {
            let context = cx(doc, &selection, &paint);
            let mut tool = SliceTool::default();
            tool.pointer(&context, &ev(PointerKind::Move, 98.0, 102.0));
            tool.hover_object(&context, Point::new(98.0, 102.0), Mods::default()).map(|h| h.id)
        };
        assert_eq!(named(&doc), Some(rect));
        doc.add_ruler_guide(&Guide::new(true, 97.0));
        assert_eq!(named(&doc), None, "the ruler guide takes the corner");
    }

    #[test]
    fn idle_slice_hover_guides_clear_when_leaving_canvas() {
        let (doc, _) = doc_with_rect();
        let selection = Selection::default();
        let paint = paint();
        let context = cx(&doc, &selection, &paint);
        let mut tool = SliceTool::default();
        let hover = ev(PointerKind::Move, 98.0, 102.0);
        tool.pointer(&context, &hover);
        assert!(!tool.overlays(&context).is_empty());
        tool.hover_ended(&context);
        assert!(tool.overlays(&context).is_empty());
        tool.pointer(&context, &hover);
        assert!(!tool.overlays(&context).is_empty());
    }

    #[test]
    fn the_slice_tool_drags_out_a_slice_in_one_undo_step() {
        let (mut d, _) = doc_with_rect();
        d.add_ruler_guide(&Guide::new(true, 403.0));
        let s = Selection::default();
        let p = paint();
        let mut c = cx(&d, &s, &p);
        c.smart_guides = false;
        let mut t = SliceTool::default();
        assert!(t.pointer(&c, &ev(PointerKind::Down, 300.0, 300.0)).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 300.5, 300.0)).is_empty(), "a jitter is no drag");
        let a = t.pointer(&c, &ev(PointerKind::Drag, 350.0, 320.0));
        assert_eq!(a[0], Action::Begin("Slice".into()));
        assert_eq!(create_preview(&a), Some(json!({"x": 300.0, "y": 300.0, "width": 50.0, "height": 20.0})));
        assert!(matches!(t.overlays(&c).last(), Some(Overlay::Measure { .. })));
        // Shift: a square; Alt: from the centre.
        let sq = t.pointer(&c, &with(PointerKind::Drag, 350.0, 320.0, Mods { shift: true, ..Default::default() }));
        assert_eq!(create_preview(&sq), Some(json!({"x": 300.0, "y": 300.0, "width": 50.0, "height": 50.0})));
        let mid = t.pointer(&c, &with(PointerKind::Drag, 350.0, 320.0, Mods { alt: true, ..Default::default() }));
        assert_eq!(create_preview(&mid), Some(json!({"x": 250.0, "y": 280.0, "width": 100.0, "height": 40.0})));
        // The edge near a guide snaps to it.
        let g = t.pointer(&c, &ev(PointerKind::Drag, 401.0, 320.0));
        assert_eq!(create_preview(&g), Some(json!({"x": 300.0, "y": 300.0, "width": 103.0, "height": 20.0})));
        // A drag along one axis has no area: no preview.
        assert_eq!(create_preview(&t.pointer(&c, &ev(PointerKind::Drag, 350.0, 300.0))), None);
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 350.0, 320.0)), vec![Action::Commit]);
        assert!(!t.busy());
        // A click makes nothing; Escape cancels a drag.
        t.pointer(&c, &ev(PointerKind::Down, 10.0, 10.0));
        assert!(t.pointer(&c, &ev(PointerKind::Up, 10.0, 10.0)).is_empty());
        t.pointer(&c, &ev(PointerKind::Down, 10.0, 10.0));
        t.pointer(&c, &ev(PointerKind::Drag, 40.0, 40.0));
        assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert_eq!(t.cursor(&c, Point::ZERO, Mods::default()), Cursor::Slice);
    }

    fn doc_with_slices() -> (Document, NodeId, NodeId) {
        let (mut d, _) = doc_with_rect();
        let a = d.alloc_id();
        d.slices.push(Slice { id: a, rect: Rect::new(10.0, 10.0, 60.0, 40.0), options: Default::default() });
        let b = d.alloc_id();
        d.slices.push(Slice { id: b, rect: Rect::new(300.0, 300.0, 400.0, 400.0), options: Default::default() });
        (d, a, b)
    }

    #[test]
    fn the_slice_selection_tool_selects_moves_resizes_and_deletes() {
        let (d, a, b) = doc_with_slices();
        let p = paint();
        let none = Selection::default();
        let c = cx(&d, &none, &p);
        let mut t = SliceSelectionTool::default();
        // A click selects the slice under the pointer; a drag moves it as one gesture.
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 20.0, 20.0)), vec![Action::Exec("object.slice.select".into(), json!({"slices": [a.0]}))]);
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let c = cx(&d, &sel, &p);
        let m = t.pointer(&c, &ev(PointerKind::Drag, 30.0, 25.0));
        assert_eq!(
            m,
            vec![Action::Begin("Move Slice".into()), Action::Preview("object.slice.move".into(), json!({"slices": [a.0], "dx": 10.0, "dy": 5.0}))]
        );
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 30.0, 25.0)), vec![Action::Commit]);
        // Shift-click toggles another slice.
        let shift = Mods { shift: true, ..Default::default() };
        assert_eq!(
            t.pointer(&c, &with(PointerKind::Down, 350.0, 350.0, shift)),
            vec![Action::Exec("object.slice.select".into(), json!({"slices": [b.0], "toggle": true}))]
        );
        t.pointer(&c, &ev(PointerKind::Up, 350.0, 350.0));
        // A corner handle of the selected user slice resizes it.
        assert_eq!(t.cursor(&c, Point::new(60.0, 40.0), Mods::default()), Cursor::ResizeNwSe);
        // In a view turned 90° its cursor turns with the view.
        let mut turned = cx(&d, &sel, &p);
        turned.screen = turned_view(90.0);
        assert_eq!(t.cursor(&turned, Point::new(60.0, 40.0), Mods::default()), Cursor::ResizeNeSw);
        assert!(t.pointer(&c, &ev(PointerKind::Down, 60.0, 40.0)).is_empty());
        let r = t.pointer(&c, &ev(PointerKind::Drag, 80.0, 50.0));
        assert_eq!(r[0], Action::Begin("Resize Slice".into()));
        assert_eq!(r[1], Action::Preview("object.slice.setRect".into(), json!({"id": a.0, "x": 10.0, "y": 10.0, "width": 70.0, "height": 40.0})));
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 80.0, 50.0)), vec![Action::Commit]);
        assert!(t.overlays(&c).iter().filter(|o| matches!(o, Overlay::Anchor { .. })).count() == 8);
        // A double click opens Slice Options; Delete deletes the selected slices.
        assert_eq!(t.pointer(&c, &ev(PointerKind::DoubleClick, 20.0, 20.0)), vec![Action::Dialog("sliceOptions".into(), json!({}))]);
        assert!(t.claims_key(&c, ToolKey::Delete));
        assert_eq!(t.key(&c, ToolKey::Delete, Mods::default()), vec![Action::Exec("object.slice.delete".into(), json!({}))]);
        // A click on no slice deselects.
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 5.0)), vec![Action::Exec("object.slice.select".into(), json!({"slices": []}))]);
        // Locked slices can't be picked.
        let mut locked = cx(&d, &sel, &p);
        locked.slices_locked = true;
        assert!(t.pointer(&locked, &ev(PointerKind::Down, 20.0, 20.0)).is_empty());
        assert!(!t.claims_key(&locked, ToolKey::Delete));
        assert_eq!(t.cursor(&locked, Point::new(60.0, 40.0), Mods::default()), Cursor::SliceSelect);
    }

    /// The rectangle the last `object.slice.setRect` preview in `a` gives the slice.
    fn set_rect(a: &[Action]) -> Rect {
        let Some(Action::Preview(c, v)) = a.last() else { panic!("{a:?}") };
        assert_eq!(c, "object.slice.setRect");
        let n = |k: &str| v[k].as_f64().unwrap();
        Rect::new(n("x"), n("y"), n("x") + n("width"), n("y") + n("height"))
    }

    fn near(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-9)
    }

    /// Drag a handle of slice `a` (10–60 × 10–40, selected) from `from` to `to` with `mods`: the
    /// rectangle the drag previews.
    fn resize(c: &ToolContext, from: (f64, f64), to: (f64, f64), mods: Mods) -> Rect {
        let mut t = SliceSelectionTool::default();
        assert!(t.pointer(c, &with(PointerKind::Down, from.0, from.1, mods)).is_empty());
        set_rect(&t.pointer(c, &with(PointerKind::Drag, to.0, to.1, mods)))
    }

    /// With View › Snap to Grid on, a slice's handle lands what it moves on the nearest gridline
    /// (every 9 pt by default), as the Slice tool's drag and the Selection tool's handles do;
    /// with Snap to Pixel on, on whole pixels.
    #[test]
    fn slice_handles_snap_to_the_grid_and_to_pixels() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let grid = ToolContext { snap_to_grid: true, ..cx(&d, &sel, &p) };
        let none = Mods::default();
        // The right side, dragged to x = 64, lands on the gridline at 63.
        assert!(near(resize(&grid, (60.0, 25.0), (64.0, 25.0), none), Rect::new(10.0, 10.0, 63.0, 40.0)));
        // The bottom-right corner, dragged to (64, 46), lands on (63, 45).
        assert!(near(resize(&grid, (60.0, 40.0), (64.0, 46.0), none), Rect::new(10.0, 10.0, 63.0, 45.0)));
        // Shift keeps the proportions, with a moved side on a gridline.
        let r = resize(&grid, (60.0, 40.0), (64.0, 46.0), Mods { shift: true, ..none });
        assert!((r.width() / r.height() - 50.0 / 30.0).abs() < 1e-9 && (r.x0, r.y0) == (10.0, 10.0), "{r:?}");
        assert!([r.x1, r.y1].iter().any(|v| (v / 9.0 - (v / 9.0).round()).abs() < 1e-9), "{r:?}");
        // Alt: the right side lands on 63 and the left side mirrors it about the center (35).
        assert!(near(resize(&grid, (60.0, 25.0), (64.0, 25.0), Mods { alt: true, ..none }), Rect::new(7.0, 10.0, 63.0, 40.0)));
        let pixel = ToolContext { snap_to_pixel: true, ..cx(&d, &sel, &p) };
        assert!(near(resize(&pixel, (60.0, 40.0), (72.4, 50.7), none), Rect::new(10.0, 10.0, 72.0, 51.0)));
    }

    /// A slice's handle snaps to the art as the Slice tool's drag does: with Smart Guides on it
    /// lines up with the other objects' edges, and with them off View › Snap to Point lands it on
    /// an anchor within 2 px. Then a ruler guide within 5 px moves the side or the corner onto
    /// it, with Smart Guides on or off.
    #[test]
    fn slice_handles_snap_to_the_art_and_the_ruler_guides() {
        let (mut d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let none = Mods::default();
        let on = cx(&d, &sel, &p);
        // The right side, 3 px from the rectangle's left edge (x = 100), lands on it, and the
        // guide shows until the button goes up.
        let mut t = SliceSelectionTool::default();
        t.pointer(&on, &ev(PointerKind::Down, 60.0, 25.0));
        let r = set_rect(&t.pointer(&on, &ev(PointerKind::Drag, 97.0, 25.0)));
        assert!(near(r, Rect::new(10.0, 10.0, 100.0, 40.0)), "{r:?}");
        assert!(t.overlays(&on).iter().any(|o| matches!(o, Overlay::Line { .. })));
        t.pointer(&on, &ev(PointerKind::Up, 97.0, 25.0));
        assert!(!t.overlays(&on).iter().any(|o| matches!(o, Overlay::Line { .. })));
        // Smart Guides off: Snap to Point lands the corner, 1.4 px from the rectangle's corner, on it.
        let off = ToolContext { smart_guides: false, ..cx(&d, &sel, &p) };
        assert!(near(resize(&off, (60.0, 40.0), (99.0, 101.0), none), Rect::new(10.0, 10.0, 100.0, 100.0)));
        // Snap to Point off too: the side follows the pointer.
        let neither = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
        assert!(near(resize(&neither, (60.0, 25.0), (97.0, 25.0), none), Rect::new(10.0, 10.0, 97.0, 40.0)));
        // A ruler guide at x = 98 takes the side dragged 1 px from it, over the rectangle's edge
        // 1 px the other way, with Smart Guides on or off.
        d.add_ruler_guide(&Guide::new(true, 98.0));
        for c in [cx(&d, &sel, &p), ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) }] {
            assert!(near(resize(&c, (60.0, 25.0), (99.0, 25.0), none), Rect::new(10.0, 10.0, 98.0, 40.0)));
        }
        // With Snap to Grid on, the guide takes the corner's x and the grid still takes its y.
        let grid = ToolContext { snap_to_grid: true, ..cx(&d, &sel, &p) };
        assert!(near(resize(&grid, (60.0, 40.0), (99.0, 46.0), none), Rect::new(10.0, 10.0, 98.0, 45.0)));
    }

    /// With Snap to Slices on, a drawn slice's corner and a resized slice's side land on another
    /// slice's edge, and the guide shows; the resized slice's own edges and center do not hold it.
    #[test]
    fn slices_snap_to_the_other_slices_with_snap_to_slices_on() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        for on in [false, true] {
            let c = ToolContext { snap_to_slices: on, ..cx(&d, &sel, &p) };
            let to = |free: f64, edge: f64| if on { edge } else { free };
            let mut t = SliceTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 450.0, 220.0));
            // 3 pt right of the right edge of the slice at 300–400.
            let v = create_preview(&t.pointer(&c, &ev(PointerKind::Drag, 403.0, 280.0))).unwrap();
            assert_eq!(v["x"], to(403.0, 400.0), "{v}");
            assert_eq!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align")), on);
            let none = Mods::default();
            assert!(near(resize(&c, (60.0, 25.0), (298.0, 25.0), none), Rect::new(10.0, 10.0, to(298.0, 300.0), 40.0)), "{on}");
            // Near where the side was, and near the slice's center: neither holds it.
            for x in [62.0, 36.0] {
                assert!(near(resize(&c, (60.0, 25.0), (x, 25.0), none), Rect::new(10.0, 10.0, x, 40.0)), "{on} {x}");
            }
        }
    }

    /// A slice reaching past the artboard is a target where the canvas draws it: clipped with Clip to
    /// Artboard on, whole with it off.
    #[test]
    fn a_clipped_slice_is_a_target_where_it_is_drawn() {
        let mut d = Document::new(500.0, 500.0);
        let id = d.alloc_id();
        d.slices.push(vectorcraft_doc::Slice { id, rect: Rect::new(420.0, 100.0, 580.0, 160.0), options: Default::default() });
        let (s, p) = (Selection::default(), paint());
        // The clipped slice's center is at x = 460, and the whole one's at the artboard's edge.
        for (clip, x) in [(true, 460.0), (false, 462.0)] {
            d.slices_clip_to_artboard = clip;
            let c = ToolContext { snap_to_slices: true, ..cx(&d, &s, &p) };
            assert_eq!(DrawSnap::default().hover(&c, Point::new(462.0, 400.0), &[], None).x, x, "clipped: {clip}");
        }
    }

    /// Turning Snap to Slices on between two hovers gathers the slices for the second.
    #[test]
    fn a_hover_reads_snap_to_slices_again() {
        let (d, ..) = doc_with_slices();
        let (s, p) = (Selection::default(), paint());
        let off = cx(&d, &s, &p);
        let on = ToolContext { snap_to_slices: true, ..cx(&d, &s, &p) };
        let mut draw = DrawSnap::default();
        let at = Point::new(403.0, 280.0);
        assert_eq!([&off, &on, &off].map(|c| draw.hover(c, at, &[], None).x), [403.0, 400.0, 403.0]);
    }

    /// The Snapping Scope preferences limit the slices as they limit the art: with Snap Only to the
    /// Active Artboard on, a slice off that artboard holds neither a hovering point nor a resized
    /// slice, and with Snap Only Inside the Isolated Group on, no slice does.
    #[test]
    fn slices_keep_to_the_snapping_scope() {
        use crate::guides::SnapScope;
        let (mut d, a, _) = doc_with_slices();
        let mut board = d.artboards[0].clone();
        board.rect = Rect::new(600.0, 0.0, 1100.0, 500.0);
        d.artboards.push(board);
        let id = d.alloc_id();
        d.slices.push(Slice { id, rect: Rect::new(700.0, 100.0, 760.0, 140.0), options: Default::default() });
        let layer = d.layers[0].id;
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        // One `DrawSnap` for all: a changed scope gathers the slices again.
        let mut draw = DrawSnap::default();
        for (artboard, isolated, x, side) in [
            (None, None, 760.0, 300.0),
            (Some(0), None, 763.0, 300.0),
            (Some(1), None, 760.0, 298.0),
            (None, Some(layer), 763.0, 298.0),
            (None, None, 760.0, 300.0),
        ] {
            let scope = SnapScope { artboard, isolated };
            let c = ToolContext { snap_to_slices: true, snap_scope: scope, ..cx(&d, &sel, &p) };
            // 3 pt right of the slice on the second artboard.
            assert_eq!(draw.hover(&c, Point::new(763.0, 280.0), &[], None).x, x, "hover: {scope:?}");
            // The first slice's right side, 2 pt left of the slice at 300–400 on the first artboard.
            let r = resize(&c, (60.0, 25.0), (298.0, 25.0), Mods::default());
            assert!(near(r, Rect::new(10.0, 10.0, side, 40.0)), "resize: {scope:?} {r:?}");
        }
    }

    /// A drawn slice's dragged corner and a resized slice's side snap to locked or unlocked ruler
    /// guides when the guides are shown and Allow Snapping is on at the drag event.
    #[test]
    fn slices_leave_hidden_ruler_guides_alone() {
        let (mut d, a, _) = doc_with_slices();
        d.add_ruler_guide(&Guide::new(true, 78.0));
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let shown = cx(&d, &sel, &p);
        let hidden = guides_hidden(&shown);
        let locked = ToolContext { guides_pickable: false, ..cx(&d, &sel, &p) };
        let ruler_only = ToolContext { guides_pickable: false, smart_guides: false, snap_to_point: false, allow_snapping: true, ..cx(&d, &sel, &p) };
        // As the session passes it with Allow Snapping off.
        let off = ToolContext { allow_snapping: false, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
        for (down, drag, edge) in [
            (&shown, &shown, 78.0),
            (&shown, &locked, 78.0),
            (&locked, &locked, 78.0),
            (&ruler_only, &ruler_only, 78.0),
            (&hidden, &locked, 78.0),
            (&off, &ruler_only, 78.0),
            (&shown, &hidden, 80.0),
            (&hidden, &hidden, 80.0),
            (&shown, &off, 80.0),
            (&off, &off, 80.0),
        ] {
            let mut t = SliceTool::default();
            t.pointer(down, &ev(PointerKind::Down, 30.0, 60.0));
            let v = create_preview(&t.pointer(drag, &ev(PointerKind::Drag, 80.0, 75.0))).unwrap();
            assert_eq!(v["width"], edge - 30.0, "{v}");
            let mut t = SliceSelectionTool::default();
            t.pointer(down, &ev(PointerKind::Down, 60.0, 25.0));
            let r = set_rect(&t.pointer(drag, &ev(PointerKind::Drag, 80.0, 25.0)));
            assert!(near(r, Rect::new(10.0, 10.0, edge, 40.0)), "{r:?}");
        }
    }

    /// Drag the selected slices, pressed at (20, 20) in the first, by `by` with `mods`: how far the
    /// drag previews moving them.
    fn moved(c: &ToolContext, by: (f64, f64), mods: Mods) -> Vec2 {
        let mut t = SliceSelectionTool::default();
        assert!(t.pointer(c, &ev(PointerKind::Down, 20.0, 20.0)).is_empty());
        moved_by(&t.pointer(c, &with(PointerKind::Drag, 20.0 + by.0, 20.0 + by.1, mods)))
    }

    /// The shift of the last `object.slice.move` preview in `a`.
    fn moved_by(a: &[Action]) -> Vec2 {
        let Some(Action::Preview(c, v)) = a.last() else { panic!("{a:?}") };
        assert_eq!(c, "object.slice.move");
        Vec2::new(v["dx"].as_f64().unwrap(), v["dy"].as_f64().unwrap())
    }

    fn by(d: Vec2, x: f64, y: f64) -> bool {
        (d - Vec2::new(x, y)).hypot() < 1e-9
    }

    /// A moved slice snaps as the Selection tool's move does: its sides line up with the art while
    /// Smart Guides is on, and with it off View › Snap to Point lands the pressed point on an anchor.
    #[test]
    fn a_moved_slice_snaps_to_the_art() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let none = Mods::default();
        let on = cx(&d, &sel, &p);
        // The right side, 3 px from the rectangle's left edge (x = 100), lands on it, and the guide
        // shows until the button goes up.
        let lines = |t: &SliceSelectionTool| t.overlays(&on).iter().filter(|o| matches!(o, Overlay::Line { .. })).count();
        let mut t = SliceSelectionTool::default();
        t.pointer(&on, &ev(PointerKind::Down, 20.0, 20.0));
        let m = moved_by(&t.pointer(&on, &ev(PointerKind::Drag, 57.0, 23.0)));
        assert!(by(m, 40.0, 3.0), "{m:?}");
        assert_ne!(lines(&t), 0);
        assert_eq!(t.pointer(&on, &ev(PointerKind::Up, 57.0, 23.0)), vec![Action::Commit]);
        assert_eq!(lines(&t), 0);
        // Escape during a move forgets the guides too.
        t.pointer(&on, &ev(PointerKind::Down, 20.0, 20.0));
        t.pointer(&on, &ev(PointerKind::Drag, 57.0, 23.0));
        assert_eq!(t.key(&on, ToolKey::Escape, none), vec![Action::Cancel]);
        assert_eq!(lines(&t), 0);
        // Shift keeps the move level, and it slides along its line onto the edge.
        let m = moved(&on, (37.0, 0.0), Mods { shift: true, ..none });
        assert!(by(m, 40.0, 0.0), "{m:?}");
        // Smart Guides off: Snap to Point lands the pressed point, 1.4 px from the corner, on it.
        let off = ToolContext { smart_guides: false, ..cx(&d, &sel, &p) };
        let m = moved(&off, (79.0, 81.0), none);
        assert!(by(m, 80.0, 80.0), "{m:?}");
        // Snap to Point off too: the slice follows the pointer.
        let neither = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
        for to in [(37.0, 3.0), (79.0, 81.0)] {
            let m = moved(&neither, to, none);
            assert!(by(m, to.0, to.1), "{m:?}");
        }
    }

    /// With View › Snap to Grid on, a moved slice's nearest side lands on a gridline (every 9 pt by
    /// default) on each axis; with Snap to Pixel on, its top left lands on whole pixels.
    #[test]
    fn a_moved_slice_snaps_to_the_grid_and_to_pixels() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let grid = ToolContext { snap_to_grid: true, ..cx(&d, &sel, &p) };
        // The left side, dragged to x = 26, lands on 27; the bottom side, dragged to y = 43, on 45.
        let m = moved(&grid, (16.0, 3.0), Mods::default());
        assert!(by(m, 17.0, 5.0), "{m:?}");
        let pixel = ToolContext { snap_to_pixel: true, ..cx(&d, &sel, &p) };
        let m = moved(&pixel, (16.4, 2.6), Mods::default());
        assert!(by(m, 16.0, 3.0), "{m:?}");
    }

    /// A moved slice's side lands on a ruler guide, locked or not, while View › Snap to Point is on,
    /// until the guides are hidden, before the press or during the drag.
    #[test]
    fn a_moved_slice_snaps_to_the_ruler_guides_shown() {
        let (mut d, a, _) = doc_with_slices();
        d.add_ruler_guide(&Guide::new(true, 78.0));
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let shown = cx(&d, &sel, &p);
        let hidden = guides_hidden(&shown);
        let locked = ToolContext { guides_pickable: false, ..cx(&d, &sel, &p) };
        let no_point = ToolContext { snap_to_point: false, ..cx(&d, &sel, &p) };
        for (down, drag, x) in
            [(&shown, &shown, 18.0), (&shown, &hidden, 16.0), (&hidden, &hidden, 16.0), (&shown, &locked, 18.0), (&no_point, &no_point, 16.0)]
        {
            let mut t = SliceSelectionTool::default();
            t.pointer(down, &ev(PointerKind::Down, 20.0, 20.0));
            // The targets are gathered when the move begins; the right side is then at x = 70.
            t.pointer(down, &ev(PointerKind::Drag, 30.0, 23.0));
            // The right side at x = 76.
            let m = moved_by(&t.pointer(drag, &ev(PointerKind::Drag, 36.0, 23.0)));
            assert!(by(m, x, 3.0), "{m:?}");
        }
    }

    /// With Snap to Slices on, a moved slice lines up with the slices that stay, and slices moved
    /// together line up by the box around them, with none of their own rectangles holding them.
    #[test]
    fn a_moved_slice_snaps_to_the_slices_that_stay() {
        let (d, a, b) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let none = Mods::default();
        for on in [false, true] {
            let c = ToolContext { snap_to_slices: on, ..cx(&d, &sel, &p) };
            // The left side 3 pt right of the slice at 300–400.
            let m = moved(&c, (393.0, 3.0), none);
            assert!(by(m, if on { 390.0 } else { 393.0 }, 3.0), "{on}: {m:?}");
            // Within reach of where it was.
            let m = moved(&c, (3.5, 0.0), none);
            assert!(by(m, 3.5, 0.0), "{on}: {m:?}");
        }
        sel.set_slices([a, b]);
        let c = ToolContext { snap_to_slices: true, ..cx(&d, &sel, &p) };
        // The box around both (10–400) has its right side 3 pt left of the artboard's edge, and its
        // center 2 pt right of where the second slice's left side was.
        let m = moved(&c, (97.0, 3.0), none);
        assert!(by(m, 100.0, 3.0), "{m:?}");
    }

    /// An object slice moves its object, which is no target of its own move.
    #[test]
    fn a_moved_object_slice_does_not_snap_to_its_object() {
        let (mut d, id) = doc_with_rect();
        d.node_mut(id).unwrap().extras_mut().slice = Some(Box::default());
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([id]);
        let c = cx(&d, &sel, &p);
        let mut t = SliceSelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 120.0, 130.0));
        let m = moved_by(&t.pointer(&c, &ev(PointerKind::Drag, 123.5, 130.0)));
        assert!(by(m, 3.5, 0.0), "{m:?}");
    }

    /// The crop marks around an object slice move with it and are no targets of that move either.
    #[test]
    fn a_moved_object_slice_does_not_snap_to_its_crop_marks() {
        let (mut d, id) = doc_with_rect();
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.3);
        let bounds = d.node(id).unwrap().geometric_bounds().unwrap();
        // The slice's left side goes 3.5 pt right, 0.5 pt from the mark.
        let mark = Rect::new(bounds.x0 + 4.0, bounds.y0 - 40.0, bounds.x0 + 14.0, bounds.y0 - 20.0);
        let mark = Node::path(d.alloc_id(), shapes::rectangle(mark), look);
        for named in [true, false] {
            let mut d = d.clone();
            let mut object = Node::clone(&d.remove(id).unwrap());
            object.extras_mut().slice = Some(Box::default());
            let mut marks = Node::group(d.alloc_id(), vec![std::sync::Arc::new(mark.clone())]);
            marks.name = named.then(|| vectorcraft_doc::marks::TrimMarks::GROUP_NAME.into());
            let group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(object), std::sync::Arc::new(marks)]);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            let p = paint();
            let mut sel = Selection::default();
            sel.set_slices([id]);
            let c = cx(&d, &sel, &p);
            let mut t = SliceSelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 120.0, 130.0));
            let m = moved_by(&t.pointer(&c, &ev(PointerKind::Drag, 123.5, 130.0)));
            assert!(by(m, if named { 3.5 } else { 4.0 }, 0.0), "crop marks: {named}: {m:?}");
        }
    }

    /// Crop marks outside the isolated group stay where they are, so a slice moved in that group snaps to them.
    #[test]
    fn a_moved_object_slice_snaps_to_the_crop_marks_outside_the_isolated_group() {
        use std::sync::Arc;

        let (mut d, id) = doc_with_rect();
        let bounds = d.node(id).unwrap().geometric_bounds().unwrap();
        let mut object = d.remove(id).unwrap();
        Arc::make_mut(&mut object).extras_mut().slice = Some(Box::default());
        let mut around = |object: Arc<Node>, x: f64| {
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.3);
            let mark = Rect::new(bounds.x0 + x, bounds.y0 - 40.0, bounds.x0 + x + 10.0, bounds.y0 - 20.0);
            let mut marks = Node::group(d.alloc_id(), vec![Arc::new(Node::path(d.alloc_id(), shapes::rectangle(mark), look))]);
            marks.name = Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME.into());
            Node::group(d.alloc_id(), vec![object, Arc::new(marks)])
        };
        // The slice's left side goes 3.5 pt right, 0.5 pt from the outer mark and far from the inner one.
        let inner = around(object, 50.0);
        let inner_id = inner.id;
        let outer = around(Arc::new(inner), 4.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, outer).unwrap();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([id]);
        for (isolation, expected) in [(None, 3.5), (Some(inner_id), 4.0)] {
            let c = ToolContext { isolation, ..cx(&d, &sel, &p) };
            let mut t = SliceSelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 120.0, 130.0));
            let m = moved_by(&t.pointer(&c, &ev(PointerKind::Drag, 123.5, 130.0)));
            assert!(by(m, expected, 0.0), "{isolation:?}: {m:?}");
        }
    }

    /// A moved object slice snaps by its object's geometry, as the object moved with the Selection
    /// tool does, and not by the slice's rectangle, which takes in the stroke.
    #[test]
    fn a_moved_object_slice_snaps_without_its_stroke() {
        let (mut d, _) = doc_with_rect();
        d.add_ruler_guide(&Guide::new(true, 450.0));
        let (layer, id) = (d.layers[0].id, d.alloc_id());
        let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 10.0);
        d.insert(Some(layer), 1, Node::path(id, shapes::rectangle(Rect::new(300.0, 250.0, 400.0, 350.0)), look)).unwrap();
        d.node_mut(id).unwrap().extras_mut().slice = Some(Box::default());
        assert_eq!(d.slice_bounds(id), Some(Rect::new(295.0, 245.0, 405.0, 355.0)));
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([id]);
        let drag = |c: &ToolContext, dx: f64, dy: f64| {
            let mut t = SliceSelectionTool::default();
            t.pointer(c, &ev(PointerKind::Down, 330.0, 270.0));
            moved_by(&t.pointer(c, &ev(PointerKind::Drag, 330.0 + dx, 270.0 + dy)))
        };
        // Its left side goes to x = 103, near the other rectangle's at 100.
        let c = cx(&d, &sel, &p);
        let m = drag(&c, -197.0, 0.0);
        assert!(by(m, -200.0, 0.0), "{m:?}");
        // Its right side goes to x = 448, near the ruler guide at 450.
        let m = drag(&c, 48.0, 0.0);
        assert!(by(m, 50.0, 0.0), "{m:?}");
        // Its right side goes to x = 404, near the gridline at 405, and its top to y = 253, near the
        // one at 252.
        let grid = ToolContext { snap_to_grid: true, ..cx(&d, &sel, &p) };
        let m = drag(&grid, 4.0, 3.0);
        assert!(by(m, 5.0, 2.0), "{m:?}");
    }

    /// Cmd/Ctrl pressed during a move or a resize suspends its snapping until it is let go; one held
    /// since the press does not.
    #[test]
    fn cmd_pressed_during_a_slice_drag_suspends_snapping() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let c = cx(&d, &sel, &p);
        let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
        // The right side, moved from inside the slice or resized by its handle, 3 px from x = 100.
        let right = |a: &[Action]| match a.last() {
            Some(Action::Preview(c, v)) if c == "object.slice.move" => 60.0 + v["dx"].as_f64().unwrap(),
            Some(Action::Preview(_, v)) => v["x"].as_f64().unwrap() + v["width"].as_f64().unwrap(),
            _ => panic!("{a:?}"),
        };
        for (x, y) in [(20.0, 20.0), (60.0, 25.0)] {
            let mut t = SliceSelectionTool::default();
            let mut drag = |down: Mods, held: Mods| {
                t.pointer(&c, &with(PointerKind::Down, x, y, down));
                let out = right(&t.pointer(&c, &with(PointerKind::Drag, x + 37.0, y, held)));
                (out, t.overlays(&c).iter().any(|o| matches!(o, Overlay::Line { .. })))
            };
            let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
            let (at, guide) = drag(none, none);
            assert!(near(at, 100.0) && guide, "from {x}: {at}");
            let (at, guide) = drag(none, cmd);
            assert!(near(at, 97.0) && !guide, "from {x}: {at}");
            let (at, guide) = drag(cmd, cmd);
            assert!(near(at, 100.0) && guide, "from {x}: {at}");
            // Let go and pressed again, it suspends the snapping; let go, the slice snaps again.
            t.pointer_cmd_released();
            for (held, to) in [(cmd, 97.0), (none, 100.0)] {
                let at = right(&t.pointer(&c, &with(PointerKind::Drag, x + 37.0, y, held)));
                assert!(near(at, to), "from {x}: {at}");
            }
        }
    }

    /// Smart Guides › Snap to Last Location puts a slice back where its move began.
    #[test]
    fn a_moved_slice_snaps_back_to_its_last_location() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        for (on, x, y) in [(true, 0.0, 0.0), (false, 6.0, 5.0)] {
            let c = ToolContext { snap_to_last_location: on, snapping_tolerance: 8.0, ..cx(&d, &sel, &p) };
            let m = moved(&c, (6.0, 5.0), Mods::default());
            assert!(by(m, x, y), "{on}: {m:?}");
        }
    }

    #[test]
    fn slice_resize_readout_honors_transform_tools_guides() {
        let (d, a, _) = doc_with_slices();
        let p = paint();
        let mut sel = Selection::default();
        sel.set_slices([a]);
        let measures = |t: &SliceSelectionTool, c: &ToolContext| t.overlays(c).iter().filter(|o| matches!(o, Overlay::Measure { .. })).count();
        for on in [true, false] {
            let c = ToolContext { transform_tools_guides: on, ..cx(&d, &sel, &p) };
            let mut t = SliceSelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 60.0, 40.0));
            t.pointer(&c, &ev(PointerKind::Drag, 80.0, 50.0));
            assert_eq!(measures(&t, &c), usize::from(on), "transform tools {on}");
            t.pointer(&c, &ev(PointerKind::Up, 80.0, 50.0));
        }
        let move_labels = ToolContext { measurement_labels: true, transform_tools_guides: false, ..cx(&d, &sel, &p) };
        let mut t = SliceSelectionTool::default();
        t.pointer(&move_labels, &ev(PointerKind::Down, 20.0, 20.0));
        t.pointer(&move_labels, &ev(PointerKind::Drag, 30.0, 25.0));
        assert_eq!(measures(&t, &move_labels), 1);
        let no_labels = ToolContext { measurement_labels: false, transform_tools_guides: true, ..cx(&d, &sel, &p) };
        assert_eq!(measures(&t, &no_labels), 0, "move still follows measurement labels");
    }
}
