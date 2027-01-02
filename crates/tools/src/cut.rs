//! Mirror & Cut, Line Cut and Rectangle Cut: drag across the selected art.
//!
//! The cut previews live while dragging (`path.mirrorCut`, `path.lineCut` or `path.rectCut`
//! re-applied on the snapshot) and the release keeps it as one undo step; Escape cancels.
//!
//! - Mirror & Cut: the drag draws the axis (Shift: 45° steps from the constrain angle). With the
//!   `axis` option vertical or horizontal the axis follows the pointer instead, and a click places
//!   it. `keep` names the side kept; Alt on release keeps the other one.
//! - Line Cut: both ends snap like the Line Segment tool, with Smart Guides on hover and during
//!   the drag (Shift: 45° steps).
//! - Rectangle Cut: the drag draws the rectangle (Shift: a square, Alt: from its centre).

use craft_geom::{Point, Vec2, constrain_angle_from};
use serde_json::{Value, json};

use crate::draw2::FEEDBACK;
use crate::guides::{DrawSnap, Leave};
use crate::shape::drag_rect;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// Create a cutting tool by id (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    matches!(id, "mirrorCut" | "lineCut" | "rectCut").then(|| Box::new(CutTool::new(id)) as Box<dyn Tool>)
}

pub struct CutTool {
    id: &'static str,
    snap: DrawSnap,
    /// The pointer must move far enough to cut even when a snap moves the start.
    press: Point,
    start: Option<Point>,
    end: Point,
    mods: Mods,
    began: bool,
    /// Mirror & Cut: "free", "vertical" or "horizontal".
    pub axis: &'static str,
    /// Mirror & Cut: the side kept, "left", "right", "top" or "bottom" (a side across the axis
    /// stands for its counterpart: left for top, right for bottom).
    pub keep: &'static str,
}

/// Drags shorter than this many screen pixels don't cut.
const MIN_DRAG_PX: f64 = 3.0;

impl CutTool {
    pub fn new(id: &str) -> Self {
        let id = match id {
            "mirrorCut" => "mirrorCut",
            "lineCut" => "lineCut",
            _ => "rectCut",
        };
        Self {
            id,
            snap: DrawSnap::default(),
            press: Point::ZERO,
            start: None,
            end: Point::ZERO,
            mods: Mods::default(),
            began: false,
            axis: "free",
            keep: "left",
        }
    }

    fn label(&self) -> &'static str {
        match self.id {
            "mirrorCut" => "Mirror & Cut",
            "lineCut" => "Line Cut",
            _ => "Rectangle Cut",
        }
    }

    /// A constrained Mirror & Cut axis (it follows the pointer; a click places it).
    fn constrained(&self) -> bool {
        self.id == "mirrorCut" && self.axis != "free"
    }

    /// The drag's end point: Shift snaps lines to 45° steps.
    fn end_point(&mut self, cx: &ToolContext, start: Point, p: Point, m: Mods) -> Point {
        match self.id {
            "lineCut" if self.press.distance(p) < cx.tol(MIN_DRAG_PX) => {
                self.snap.clear();
                start
            }
            "lineCut" => self.snap.drag(cx, p, Some(&Leave::segment(cx, start, m.shift))),
            "mirrorCut" if m.shift => start + constrain_angle_from(p - start, 45.0, cx.constrain_angle),
            _ => p,
        }
    }

    /// The side Mirror & Cut keeps for an axis running along `d`: the `keep` option named for the
    /// axis's orientation, the other side with Alt.
    fn keep_side(&self, d: Vec2, alt: bool) -> &'static str {
        let upright = match self.axis {
            "vertical" => true,
            "horizontal" => false,
            _ => d.y.abs() >= d.x.abs(),
        };
        let first = matches!(self.keep, "left" | "top");
        match (upright, first != alt) {
            (true, true) => "left",
            (true, false) => "right",
            (false, true) => "top",
            (false, false) => "bottom",
        }
    }

    /// The command for the current drag, `None` while it is too short to cut.
    pub fn command(&self, cx: &ToolContext) -> Option<(&'static str, Value)> {
        let start = self.start?;
        let (a, b) = (start, self.end);
        let short = a.distance(b) < cx.tol(MIN_DRAG_PX);
        match self.id {
            "mirrorCut" if self.constrained() => {
                Some(("path.mirrorCut", json!({"axis": self.axis, "from": [b.x, b.y], "keep": self.keep_side(Vec2::ZERO, self.mods.alt)})))
            }
            _ if short => None,
            "mirrorCut" => {
                Some(("path.mirrorCut", json!({"axis": "free", "from": [a.x, a.y], "to": [b.x, b.y], "keep": self.keep_side(b - a, self.mods.alt)})))
            }
            "lineCut" => Some(("path.lineCut", json!({"from": [a.x, a.y], "to": [b.x, b.y]}))),
            _ => {
                let r = drag_rect(a, b, self.mods);
                (r.width() > 0.0 && r.height() > 0.0).then(|| ("path.rectCut", json!({"rect": [r.x0, r.y0, r.width(), r.height()]})))
            }
        }
    }

    fn reset(&mut self) {
        self.snap.clear();
        self.start = None;
        self.began = false;
    }
}

impl Tool for CutTool {
    fn id(&self) -> &'static str {
        self.id
    }
    fn busy(&self) -> bool {
        self.start.is_some()
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Move if self.id == "lineCut" && !self.busy() => {
                if cx.selection.is_empty() {
                    self.snap.clear();
                } else {
                    self.snap.hover(cx, ev.pos, &[], None);
                }
                vec![]
            }
            PointerKind::Down => {
                // The tools cut the selection: without one there is nothing to do.
                if cx.selection.is_empty() {
                    self.snap.clear();
                    return vec![];
                }
                // Include the selection itself, keeping its original targets through every preview.
                self.press = ev.pos;
                self.end = if self.id == "lineCut" { self.snap.press(cx, ev.pos, &[], None) } else { ev.pos };
                self.start = Some(self.end);
                self.mods = ev.mods;
                self.began = false;
                vec![]
            }
            PointerKind::Drag | PointerKind::Up => {
                let Some(start) = self.start else { return vec![] };
                self.end = self.end_point(cx, start, ev.pos, ev.mods);
                self.mods = ev.mods;
                let mut out = vec![];
                let cmd = self.command(cx);
                if let Some((cmd, p)) = cmd {
                    if !self.began {
                        self.began = true;
                        out.push(Action::Begin(self.label().into()));
                    }
                    out.push(Action::Preview(cmd.into(), p));
                } else if self.id == "lineCut" && self.began {
                    // Snapping back to the start removes the last cut, even on release.
                    self.began = false;
                    out.push(Action::Cancel);
                }
                if ev.kind == PointerKind::Up {
                    if self.began {
                        out.push(Action::Commit);
                    }
                    self.reset();
                }
                out
            }
            _ => vec![],
        }
    }
    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _m: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.start.is_some() {
            let began = self.began;
            self.reset();
            return if began { vec![Action::Cancel] } else { vec![] };
        }
        vec![]
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        let began = self.began;
        self.reset();
        if began { vec![Action::Commit] } else { vec![] }
    }
    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<crate::HoverTarget> {
        self.snap.hover_object(cx, p)
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.snap.clear();
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        // Keyboard edits can change the art under a still pointer. A drag keeps its press targets.
        if self.start.is_none() && (cx.selection.is_empty() || !self.snap.is_current(cx, &[])) {
            return vec![];
        }
        let mut out = self.snap.guides().to_vec();
        let Some(a) = self.start else { return out };
        let b = self.end;
        if self.id == "rectCut" {
            return vec![Overlay::Marquee(drag_rect(a, b, self.mods))];
        }
        // The axis and the cut line run across the art: draw them across the view.
        let d = match (self.id, self.axis) {
            ("mirrorCut", "vertical") => Vec2::new(0.0, 1.0),
            ("mirrorCut", "horizontal") => Vec2::new(1.0, 0.0),
            _ if a.distance(b) < cx.tol(MIN_DRAG_PX) => return out,
            _ => (b - a).normalize(),
        };
        let far = d * cx.tol(10_000.0);
        let mid = if self.constrained() { b } else { a };
        out.push(Overlay::Line { a: mid - far, b: mid + far, color: FEEDBACK, dashed: true });
        out
    }
    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::Crosshair
    }
    fn options(&self) -> Value {
        match self.id {
            "mirrorCut" => json!({"axis": self.axis, "keep": self.keep}),
            _ => Value::Null,
        }
    }
    fn set_option(&mut self, key: &str, v: &Value) {
        match (key, v.as_str()) {
            ("axis", Some(a)) => {
                self.axis = match a {
                    "vertical" => "vertical",
                    "horizontal" => "horizontal",
                    "free" => "free",
                    _ => self.axis,
                }
            }
            ("keep", Some(k)) => {
                self.keep = match k {
                    "left" => "left",
                    "right" => "right",
                    "top" => "top",
                    "bottom" => "bottom",
                    _ => self.keep,
                }
            }
            _ => {}
        }
    }
    /// Mirror & Cut's `axis` and `keep`; the other cutting tools have no options.
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        use crate::option_check as c;
        match (self.id, key) {
            ("mirrorCut", "axis") => c::one_of(key, v, &["vertical", "horizontal", "free"]),
            ("mirrorCut", "keep") => c::one_of(key, v, &["left", "right", "top", "bottom"]),
            _ => Err(c::unknown(key)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    fn drag(t: &mut CutTool, cx: &ToolContext, from: (f64, f64), to: (f64, f64), m: Mods) -> Vec<Action> {
        let mut out = t.pointer(cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        out.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Drag, (from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0).with_mods(m)));
        out.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(m)));
        out
    }

    #[test]
    fn line_cut_previews_and_commits_once() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = CutTool::new("lineCut");
        let a = drag(&mut t, &cx, (150.0, 50.0), (150.0, 250.0), Mods::default());
        assert_eq!(a[0], Action::Begin("Line Cut".into()));
        assert_eq!(a.iter().filter(|x| matches!(x, Action::Begin(_))).count(), 1);
        assert!(matches!(&a[a.len() - 2], Action::Preview(c, v) if c == "path.lineCut" && v["to"] == json!([150.0, 250.0])));
        assert_eq!(a.last(), Some(&Action::Commit));
        assert!(!t.busy());
    }

    #[test]
    fn line_cut_snaps_to_the_selected_art_and_shows_its_guides() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        let p = paint();
        let mut t = CutTool::new("lineCut");
        let hover = PointerEvent::new(PointerKind::Move, 98.0, 102.0);
        t.pointer(&cx(&d, &s, &p), &hover);
        assert!(t.overlays(&cx(&d, &s, &p)).is_empty(), "nothing to cut");
        let empty = Selection::default();
        let deselected = cx(&d, &empty, &p);
        s.set([id]);
        let mut cx = cx(&d, &s, &p);
        let label = |o: &[Overlay], name: &str, at: Point| o.iter().any(|o| matches!(o, Overlay::Label { text, p, .. } if text == name && *p == at));
        t.pointer(&cx, &hover);
        assert!(label(&t.overlays(&cx), "anchor", Point::new(100.0, 100.0)));
        assert!(t.overlays(&deselected).is_empty(), "deselecting under a stationary pointer hides the guide");
        t.hover_ended(&cx);
        assert!(t.overlays(&cx).is_empty());

        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 98.0, 102.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 198.0, 125.0));
        assert_eq!(a[1], Action::Preview("path.lineCut".into(), json!({"from": [100.0, 100.0], "to": [200.0, 125.0]})));
        cx.revision.1 += 1; // The preview changed the document.
        assert!(label(&t.overlays(&cx), "path", Point::new(200.0, 125.0)));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 149.0, 151.0));
        assert!(label(&t.overlays(&cx), "center", Point::new(150.0, 150.0)));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 149.0, 151.0));
        assert!(matches!(&a[..], [Action::Preview(_, v), Action::Commit] if v["to"] == json!([150.0, 150.0])));
        assert!(t.overlays(&cx).is_empty());
    }

    #[test]
    fn line_cut_does_not_restore_a_deleted_anchor_on_reselection() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, id) = doc_with_rect();
        let other = d.alloc_id();
        let path = shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
        d.insert(Some(d.layers[0].id), 1, Node::path(other, path, Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let mut t = CutTool::new("lineCut");
        t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Move, 98.0, 102.0));
        assert!(!t.overlays(&cx(&d, &s, &p)).is_empty());

        d.remove(id).unwrap();
        s.clear();
        assert!(t.overlays(&ToolContext { revision: (0, 1), ..cx(&d, &s, &p) }).is_empty());
        s.set([other]);
        let selected = ToolContext { revision: (0, 2), ..cx(&d, &s, &p) };
        assert!(t.overlays(&selected).is_empty());
        t.pointer(&selected, &PointerEvent::new(PointerKind::Move, 298.0, 302.0));
        assert!(!t.overlays(&selected).is_empty());
    }

    #[test]
    fn line_cut_needs_both_pointer_travel_and_a_nonzero_snapped_line() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = CutTool::new("lineCut");
        // Moving just off the anchor's snap range must not turn a click into a cut.
        assert!(drag(&mut t, &cx, (103.0, 100.0), (105.0, 100.0), Mods::default()).is_empty());
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 98.0, 98.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 180.0));
        assert!(matches!(a.last(), Some(Action::Preview(..))));
        // More than a click away, but back on the very same anchor.
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 102.0, 102.0));
        assert_eq!(a, vec![Action::Cancel]);
        assert!(!t.busy() && t.overlays(&cx).is_empty());
    }

    #[test]
    fn line_cut_respects_shift_and_disabled_snapping() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = CutTool::new("lineCut");
        let a = drag(&mut t, &cx, (50.0, 125.0), (198.0, 140.0), Mods { shift: true, ..Mods::default() });
        assert!(matches!(&a[a.len() - 2], Action::Preview(_, v) if v["to"] == json!([200.0, 125.0])));
        cx.smart_guides = false;
        cx.snap_to_point = false;
        let a = drag(&mut t, &cx, (98.0, 102.0), (198.0, 125.0), Mods::default());
        assert!(matches!(&a[a.len() - 2], Action::Preview(_, v) if v["from"] == json!([98.0, 102.0]) && v["to"] == json!([198.0, 125.0])));
    }

    #[test]
    fn needs_a_selection_and_a_drag() {
        let (d, id) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut t = CutTool::new("rectCut");
        assert!(drag(&mut t, &cx(&d, &s, &p), (0.0, 0.0), (300.0, 300.0), Mods::default()).is_empty());
        let mut s = Selection::default();
        s.set([id]);
        let cx = cx(&d, &s, &p);
        assert!(drag(&mut t, &cx, (10.0, 10.0), (11.0, 11.0), Mods::default()).is_empty(), "a click doesn't cut");
        let a = drag(&mut t, &cx, (120.0, 120.0), (160.0, 140.0), Mods { shift: true, ..Default::default() });
        assert!(matches!(&a[a.len() - 2], Action::Preview(c, v) if c == "path.rectCut" && v["rect"] == json!([120.0, 120.0, 40.0, 40.0])));
    }

    #[test]
    fn mirror_cut_axis_options_and_alt() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = CutTool::new("mirrorCut");
        // A free, mostly horizontal axis keeps the top; Alt the bottom.
        let a = drag(&mut t, &cx, (50.0, 150.0), (250.0, 160.0), Mods::default());
        assert!(matches!(&a[a.len() - 2], Action::Preview(_, v) if v["axis"] == "free" && v["keep"] == "top"));
        let a = drag(&mut t, &cx, (50.0, 150.0), (250.0, 160.0), Mods { alt: true, ..Default::default() });
        assert!(matches!(&a[a.len() - 2], Action::Preview(_, v) if v["keep"] == "bottom"));
        // A vertical axis follows the pointer, and a click places it.
        t.set_option("axis", &json!("vertical"));
        t.set_option("keep", &json!("right"));
        assert_eq!(t.options(), json!({"axis": "vertical", "keep": "right"}));
        let mut a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 140.0, 150.0));
        a.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 140.0, 150.0)));
        assert_eq!(a.len(), 3);
        assert!(matches!(&a[1], Action::Preview(_, v) if v["axis"] == "vertical" && v["from"] == json!([140.0, 150.0]) && v["keep"] == "right"));
        t.set_option("axis", &json!("diagonal"));
        assert_eq!(t.axis, "vertical");
    }

    #[test]
    fn escape_cancels_the_preview() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = CutTool::new("lineCut");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 50.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 250.0));
        assert_eq!(a.len(), 2);
        let overlays = t.overlays(&cx);
        assert_eq!(overlays.iter().filter(|o| matches!(o, Overlay::Line { dashed: true, color: FEEDBACK, .. })).count(), 1);
        assert!(overlays.iter().any(|o| matches!(o, Overlay::Line { dashed: false, .. })));
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert!(!t.busy() && t.overlays(&cx).is_empty());
    }
}
