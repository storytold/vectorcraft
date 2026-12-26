//! Pie widgets: two handles just outside a selected live ellipse, at its Pie Start Angle and Pie
//! End Angle. Where the two coincide, as on a whole ellipse (0° to 360°), a press takes the End
//! widget. The Selection tool shows them while the bounding box shows. Dragging one sets its angle
//! (`object.setLiveShape`'s `pieStart` or `pieEnd`) to the angle of the outline's point that lies
//! in the direction of the pointer from the ellipse's center, in one undo step; double-clicking
//! either makes the shape a whole ellipse again. With Smart Guides on, a drag shows angle ticks
//! around the outline and snaps to one it comes near. The Selection tool hits the widgets and the
//! canvas draws them from the same geometry.

use craft_geom::{Affine, Line, ParamCurve, Point, Vec2};
use serde_json::json;
use vectorcraft_doc::{Document, LiveShape, NodeId, NodeKind, Selection};

use crate::angle_ticks::{Oval, turn};
use crate::{Action, Overlay, PointerEvent, ToolContext};

/// A widget's center sits this far (screen px) outside the outline, on the line from the
/// ellipse's center through the outline's point at its angle.
const OFFSET_PX: f64 = 12.0;
/// The widget's radius (screen px), as the canvas draws it.
pub const RADIUS_PX: f32 = 3.5;
/// How near (screen px) the pointer must be to hit a widget.
const HIT_PX: f64 = 5.0;

/// Which of a pie's two angles a widget sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieEnd {
    Start,
    End,
}

impl PieEnd {
    /// The `object.setLiveShape` param that sets this angle.
    fn key(self) -> &'static str {
        match self {
            PieEnd::Start => "pieStart",
            PieEnd::End => "pieEnd",
        }
    }
}

/// One pie widget of a selected live ellipse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PieWidget {
    pub id: NodeId,
    pub end: PieEnd,
    /// The outline's point at the widget's angle, in the document.
    pub on: Point,
    /// The widget's center in the document.
    pub at: Point,
}

/// A live ellipse: `w` × `h` with its top-left at the origin, mapped into the document by `xf`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ellipse {
    w: f64,
    h: f64,
    xf: Affine,
}

impl Ellipse {
    /// Object `id`'s live ellipse and its pie angles, unless it has no area or `xf` can't be
    /// inverted.
    fn of(doc: &Document, id: NodeId) -> Option<(Self, (f64, f64))> {
        let NodeKind::Path { live, .. } = &doc.node(id)?.kind else { return None };
        let Some(LiveShape::Ellipse { w, h, pie, xf, .. }) = live.as_deref() else { return None };
        let finite = w.is_finite() && h.is_finite() && xf.as_coeffs().iter().all(|c| c.is_finite());
        let usable = finite && w.abs() > 1e-9 && h.abs() > 1e-9 && xf.determinant().abs() > 1e-12;
        usable.then_some((Self { w: *w, h: *h, xf: *xf }, *pie))
    }

    fn radii(&self) -> (f64, f64) {
        (self.w.abs() / 2.0, self.h.abs() / 2.0)
    }

    fn center(&self) -> Point {
        self.xf * Point::new(self.w / 2.0, self.h / 2.0)
    }

    /// The ellipse in the document, with its pie angles (degrees counterclockwise from the right,
    /// as `shapes::ellipse_pie` measures them).
    fn oval(&self) -> Oval {
        let (rx, ry) = self.radii();
        let [a, b, c, d, _, _] = self.xf.as_coeffs();
        Oval { center: self.center(), axes: Affine::new([a, b, c, d, 0.0, 0.0]) * Affine::scale_non_uniform(rx, -ry) }
    }

    /// The outline's point at pie angle `deg`, in the document. 360° gives the very point 0° does.
    fn point_at(&self, deg: f64) -> Point {
        self.oval().point_at(deg)
    }

    /// The pie angle (0 to 360 degrees) whose outline point lies on the ray from the center
    /// toward `p` (0 when `p` is the center).
    fn angle_toward(&self, p: Point) -> f64 {
        self.oval().angle_toward(p)
    }

    /// The tick of this ellipse nearest the angle toward `p`, when their points on the outline lie
    /// within `tol` (document units) of each other. `None` when `tol` is not positive or the turn
    /// to the tick reaches the pie's other angle, `other`: a snap onto it makes a slice a whole
    /// ellipse, and one past it makes a thin slice almost a whole ellipse, or the reverse.
    fn snap_tick(&self, p: Point, tol: f64, other: f64) -> Option<f64> {
        self.oval().snap(self.angle_toward(p), tol, &[other])
    }

    /// The angle ticks, from 0° on, just outside the outline.
    fn ticks(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.oval().ticks(cx)
    }
}

impl PieWidget {
    /// The widgets of the selected live ellipses at `zoom` (screen px per document point), each
    /// ellipse's End widget before its Start widget. Empty while anchors are Direct-Selected.
    pub fn of(doc: &Document, selection: &Selection, zoom: f64) -> Vec<Self> {
        if !selection.anchors.is_empty() || !zoom.is_finite() || zoom <= 0.0 {
            return vec![];
        }
        // Made for the first ellipse, then shared: on a locked artboard it measures the art of the
        // layer object that holds each ellipse.
        let editable = std::cell::OnceCell::new();
        let mut out = vec![];
        for id in selection.objects.iter().filter(|id| !selection.segments.contains_key(*id)) {
            let Some((e, (start, end))) = Ellipse::of(doc, *id) else { continue };
            if !editable.get_or_init(|| doc.editable())(*id) {
                continue;
            }
            let c = e.center();
            let outline = doc.node(*id).and_then(|n| {
                let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { return None };
                let LiveShape::Ellipse { anchors, .. } = live.as_ref() else { return None };
                // A slice has a center anchor in addition to its arc anchors.
                let anchors = (*anchors).max(2) as usize;
                (anchors < 4 && path.subpaths.first().is_some_and(|sub| sub.anchors.len() == anchors))
                    .then(|| Affine::translate(-c.to_vec2()) * path.to_bezpath())
            });
            for (which, deg) in [(PieEnd::End, end), (PieEnd::Start, start)] {
                let ideal = e.point_at(deg);
                let on = outline
                    .as_ref()
                    .and_then(|outline| {
                        let toward = ideal - c;
                        let ray = Line::new(Point::ORIGIN, (toward * 2.0).to_point());
                        let tolerance = toward.hypot() * 1e-9;
                        outline.segments().find_map(|segment| {
                            segment.intersect_line(ray).iter().find_map(|hit| {
                                let point = ray.eval(hit.line_t);
                                (hit.line_t > 0.0 && point.distance(segment.eval(hit.segment_t)) <= tolerance).then_some(c + point.to_vec2())
                            })
                        })
                    })
                    .unwrap_or(ideal);
                let len = (on - c).hypot();
                if len > 1e-9 {
                    out.push(Self { id: *id, end: which, on, at: on + (on - c) * (OFFSET_PX / zoom / len) });
                }
            }
        }
        out
    }

    /// The widgets the Selection tool can drag (its bounding box and the shape widgets showing).
    pub fn for_tool(cx: &ToolContext) -> Vec<Self> {
        if !cx.show_bbox || !cx.shape_widgets {
            return vec![];
        }
        Self::of(cx.doc, cx.selection, cx.zoom)
    }

    /// The widget of `cx` nearest `p` within reach; of two at one spot, the first listed.
    fn at_point(cx: &ToolContext, p: Point) -> Option<Self> {
        let d = |w: &Self| w.at.distance(p);
        Self::for_tool(cx).into_iter().filter(|w| d(w) <= cx.tol(HIT_PX)).min_by(|a, b| d(a).total_cmp(&d(b)))
    }
}

/// Is `p` over a pie widget?
pub fn over_widget(cx: &ToolContext, p: Point) -> bool {
    PieWidget::at_point(cx, p).is_some()
}

/// A double-click on a pie widget makes its ellipse whole: 0° to 360°.
pub fn double_click(cx: &ToolContext, p: Point) -> Option<Action> {
    let w = PieWidget::at_point(cx, p)?;
    Some(Action::Exec("object.setLiveShape".into(), json!({ "id": w.id.0, "pieStart": 0, "pieEnd": 360 })))
}

/// Dragging a pie widget: its angle follows the outline's point that lies in the direction of the
/// pointer from the ellipse's center, or a tick near it.
#[derive(Clone, Debug)]
pub struct PieDrag {
    widget: PieWidget,
    start: Point,
    /// How far the widget lies from where the press found it ([`Self::on_resized`]): the drag keeps that offset.
    offset: Vec2,
    began: bool,
    /// The angle the last preview set.
    angle: f64,
    at: Point,
    /// What [`Self::target`] gave for the last preview.
    target: Option<(Ellipse, f64)>,
}

impl PieDrag {
    /// The drag has left the click: the angle is changing.
    pub fn adjusting(&self) -> bool {
        self.began
    }

    /// Start a drag when the press `ev` is on a pie widget of the selection.
    pub fn hit(cx: &ToolContext, ev: &PointerEvent) -> Option<Self> {
        let widget = PieWidget::at_point(cx, ev.pos)?;
        Some(Self { widget, start: ev.pos, offset: Vec2::ZERO, began: false, angle: 0.0, at: ev.pos, target: None })
    }

    /// The drag of the same widget of the ellipse as it is `now`, for a press that also resized it
    /// ([`crate::Tool::press_shown`]).
    pub fn on_resized(self, now: &ToolContext) -> Self {
        match PieWidget::for_tool(now).into_iter().find(|w| (w.id, w.end) == (self.widget.id, self.widget.end)) {
            Some(widget) => Self { offset: widget.at - self.widget.at, widget, ..self },
            None => self,
        }
    }

    /// The ellipse each preview applies to (the document as the drag began, or as a command during
    /// the drag left it) and the pie angle the drag leaves alone.
    fn target(&self, cx: &ToolContext) -> Option<(Ellipse, f64)> {
        let (ellipse, (start, end)) = Ellipse::of(cx.interaction_doc.unwrap_or(cx.doc), self.widget.id)?;
        Some(match self.widget.end {
            PieEnd::Start => (ellipse, end),
            PieEnd::End => (ellipse, start),
        })
    }

    pub fn drag(&mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        let mut out = vec![];
        let Some((ellipse, other)) = self.target(cx) else { return out };
        if !self.began {
            if p.distance(self.start) < cx.tol(3.0) {
                return out;
            }
            self.began = true;
            out.push(Action::Begin("Live Shape".into()));
        }
        let toward = p + self.offset;
        let raw = ellipse.angle_toward(toward);
        self.angle = cx.smart_guides.then(|| ellipse.snap_tick(toward, cx.snap_tol(), other)).flatten().unwrap_or(raw);
        self.target = Some((ellipse, other));
        self.at = p;
        let mut params = json!({ "id": self.widget.id.0 });
        params[self.widget.end.key()] = json!(self.angle);
        out.push(Action::Preview("object.setLiveShape".into(), params));
        out
    }

    /// Releases the pointer at `p` and commits the drag. When a command since the last preview
    /// changed the ellipse or the pie's other angle, the angle is first measured again. One on the
    /// other angle would make the slice the command left a whole ellipse, so the last preview
    /// stays; when that one lies there too, the drag is canceled.
    pub fn finish(mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        let last = self.angle;
        let changed = self.target(cx).filter(|now| self.began && Some(*now) != self.target);
        let mut out = if p != self.at || changed.is_some() { self.drag(cx, p) } else { vec![] };
        if !self.began {
            return out;
        }
        if let Some(now) = changed {
            let on_other = |angle: f64| turn(angle, now.1).abs() <= 1e-9;
            if on_other(self.angle) {
                if on_other(last) {
                    return vec![Action::Cancel];
                }
                out.clear();
            }
        }
        out.push(Action::Commit);
        out
    }

    /// With Smart Guides on, the angle ticks around the ellipse each preview applies to; with
    /// measurement labels on, the angle readout next to the pointer.
    pub fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if !self.began {
            return vec![];
        }
        let Some((ellipse, _)) = self.target(cx) else { return vec![] };
        let mut out = if cx.smart_guides { ellipse.ticks(cx) } else { vec![] };
        if cx.measurement_labels {
            out.push(Overlay::Measure { p: self.at, text: format!("{:.1}°", self.angle) });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select::SelectionTool;
    use crate::shape::ShapeTool;
    use crate::testutil::*;
    use crate::{Cursor, Mods, PointerKind, Tool};
    use vectorcraft_doc::{Appearance, Node};

    /// A document holding a live 200 × 100 ellipse at (100, 100) with pie angles `pie`, and a
    /// selection of it.
    fn doc_with_ellipse(pie: (f64, f64)) -> (Document, NodeId, Selection) {
        ellipse_doc(200.0, 100.0, pie, Affine::translate((100.0, 100.0)))
    }

    /// A document holding a live `w` × `h` ellipse placed by `xf` with pie angles `pie`, and a
    /// selection of it.
    fn ellipse_doc(w: f64, h: f64, pie: (f64, f64), xf: Affine) -> (Document, NodeId, Selection) {
        let live = LiveShape::Ellipse { w, h, pie, xf, anchors: 4 };
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut n = Node::path(id, live.to_path(), Appearance::default_art());
        if let NodeKind::Path { live: slot, .. } = &mut n.kind {
            *slot = Some(Box::new(live));
        }
        d.insert(Some(l), 0, n).unwrap();
        let mut s = Selection::default();
        s.add(id);
        (d, id, s)
    }

    fn ev(kind: PointerKind, p: Point) -> PointerEvent {
        PointerEvent::new(kind, p.x, p.y)
    }

    fn near(a: Point, b: Point) -> bool {
        a.distance(b) < 1e-9
    }

    #[test]
    fn a_whole_two_anchor_ellipse_places_pie_widgets_outside_the_drawn_outline() {
        use craft_geom::kurbo::ParamCurveNearest;

        for (pie, size, xf) in [
            ((0.0, 360.0), 2_000.0, Affine::IDENTITY),
            ((132.51, 132.51), 2_000.0, Affine::IDENTITY),
            ((45.0, 45.0), 100.0, Affine::translate((900_000_000.0, 900_000_000.0))),
        ] {
            let (mut doc, id, selection) = ellipse_doc(size, size, pie, xf);
            let node = doc.node_mut(id).unwrap();
            let NodeKind::Path { path, live: Some(live), .. } = &mut node.kind else { panic!("expected a live ellipse") };
            let LiveShape::Ellipse { anchors, .. } = live.as_mut() else { panic!("expected an ellipse") };
            *anchors = 2;
            *path = live.to_path();
            let outline = path.to_bezpath();
            let widgets = PieWidget::of(&doc, &selection, 1.0);
            assert_eq!(widgets.len(), 2);
            for widget in widgets {
                let deg = if widget.end == PieEnd::End { pie.1 } else { pie.0 };
                let (sin, cos) = deg.to_radians().sin_cos();
                let direction = craft_geom::Vec2::new(cos, -sin);
                let radial = widget.on - xf * Point::new(size / 2.0, size / 2.0);
                assert!(radial.dot(direction) > 0.0 && radial.cross(direction).abs() < 1e-6, "{pie:?} {widget:?}");
                assert!(outline.segments().any(|segment| segment.nearest(widget.on, 1e-9).distance_sq < 1e-12), "{pie:?} {widget:?}");
                assert!(widget.at.distance(widget.on + direction * 12.0) < 1e-6);
            }
        }
    }

    #[test]
    fn the_widgets_sit_outside_the_outline_at_the_pie_angles() {
        // A whole ellipse: both at 0°, 12 px right of the outline at any zoom.
        let (d, id, s) = doc_with_ellipse((0.0, 360.0));
        let w = PieWidget::of(&d, &s, 1.0);
        assert_eq!(w.iter().map(|w| w.end).collect::<Vec<_>>(), [PieEnd::End, PieEnd::Start]);
        assert!(w.iter().all(|w| w.id == id && near(w.on, Point::new(300.0, 150.0)) && near(w.at, Point::new(312.0, 150.0))), "{w:?}");
        assert!(near(PieWidget::of(&d, &s, 4.0)[0].at, Point::new(303.0, 150.0)));
        // A quarter: the End widget above the center, the Start widget right of it.
        let (d, _, s) = doc_with_ellipse((0.0, 90.0));
        let w = PieWidget::of(&d, &s, 1.0);
        assert!(near(w[0].on, Point::new(200.0, 100.0)) && near(w[0].at, Point::new(200.0, 88.0)), "{w:?}");
        assert!(near(w[1].at, Point::new(312.0, 150.0)), "{w:?}");
        // No widgets with the bounding box or the shape widgets hidden, with nothing selected, or on
        // another shape.
        let p = paint();
        assert_eq!(PieWidget::for_tool(&cx(&d, &s, &p)).len(), 2);
        assert!(PieWidget::for_tool(&ToolContext { show_bbox: false, ..cx(&d, &s, &p) }).is_empty());
        let hidden = ToolContext { shape_widgets: false, ..cx(&d, &s, &p) };
        assert!(PieWidget::for_tool(&hidden).is_empty());
        assert!(!over_widget(&hidden, w[1].at) && double_click(&hidden, w[1].at).is_none());
        assert!(PieWidget::of(&d, &Selection::default(), 1.0).is_empty());
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        assert!(PieWidget::of(&d, &s, 1.0).is_empty());
    }

    /// Dragging the End widget of a whole ellipse from 0° to straight up sets Pie End Angle to 90
    /// in one step, with the angle shown next to the pointer.
    #[test]
    fn dragging_the_end_widget_sets_the_end_angle() {
        let (d, id, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        assert_eq!(t.cursor(&c, Point::new(312.0, 150.0), Mods::default()), Cursor::ArrowHollow);
        assert!(t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0))).is_empty());
        let a = t.pointer(&c, &ev(PointerKind::Drag, Point::new(200.0, 20.0)));
        assert_eq!(a[0], Action::Begin("Live Shape".into()));
        let Action::Preview(cmd, v) = &a[1] else { panic!("{a:?}") };
        assert_eq!((cmd.as_str(), &v["id"]), ("object.setLiveShape", &json!(id.0)));
        assert!((v["pieEnd"].as_f64().unwrap() - 90.0).abs() < 1e-9, "{v}");
        assert!(v.get("pieStart").is_none(), "{v}");
        assert!(t.transforming());
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == "90.0°")));
        let quiet = ToolContext { measurement_labels: false, ..cx(&d, &s, &p) };
        assert!(!t.overlays(&quiet).iter().any(|o| matches!(o, Overlay::Measure { .. })));
        // Below the center and to the left: 225°, on the ellipse's own angles (not the page's).
        let a = t.pointer(&c, &ev(PointerKind::Drag, Point::new(100.0, 200.0)));
        assert!(matches!(&a[0], Action::Preview(_, v) if (v["pieEnd"].as_f64().unwrap() - 225.0).abs() < 1e-9), "{a:?}");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, Point::new(100.0, 200.0))), vec![Action::Commit]);
        // A click that doesn't move sends no action.
        assert!(t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0))).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, Point::new(312.0, 150.0))).is_empty());
    }

    /// Escape during a pie widget drag with the Selection tool cancels it: the angle readout is removed,
    /// and the release after it commits nothing.
    #[test]
    fn escape_cancels_a_pie_widget_drag() {
        let (d, _, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        assert!(t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0))).is_empty());
        let a = t.pointer(&c, &ev(PointerKind::Drag, Point::new(200.0, 20.0)));
        assert_eq!(a[0], Action::Begin("Live Shape".into()));
        assert_eq!(t.key(&c, crate::ToolKey::Escape, Mods::default()), vec![Action::Cancel], "Escape cancels the drag");
        assert!(!t.busy() && !t.transforming());
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { .. })), "the readout is removed");
        assert!(t.pointer(&c, &ev(PointerKind::Drag, Point::new(100.0, 200.0))).is_empty(), "the drag is over");
        assert!(t.pointer(&c, &ev(PointerKind::Up, Point::new(100.0, 200.0))).is_empty(), "the release commits nothing");
    }

    /// A pie widget drag with the Selection tool reads where it is released, and a tool switch
    /// cancels it.
    #[test]
    fn a_pie_widget_drag_reads_its_release_and_a_tool_switch_cancels_it() {
        let (d, _, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        check_widget_release_and_tool_switch(&c, Point::new(312.0, 150.0), Point::new(200.0, 20.0), Point::new(100.0, 150.0));
    }

    /// On a whole ellipse the two widgets sit at the very same point, whatever its size, place or
    /// angle, so a press there always takes the End widget.
    #[test]
    fn a_whole_ellipse_gives_a_press_its_end_widget() {
        let p = paint();
        for (w, h, xf) in [
            (100.0, 100.0, Affine::IDENTITY),
            (37.5, 81.25, Affine::translate((13.0, 7.0))),
            (120.0, 60.0, Affine::translate((200.0, 150.0)) * Affine::rotate(0.7)),
        ] {
            let (d, _, s) = ellipse_doc(w, h, (0.0, 360.0), xf);
            let ws = PieWidget::of(&d, &s, 1.0);
            assert_eq!(ws[0].at, ws[1].at, "{ws:?}");
            let c = cx(&d, &s, &p);
            let mut t = SelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, ws[0].at));
            let center = xf * Point::new(w / 2.0, h / 2.0);
            let a = t.pointer(&c, &ev(PointerKind::Drag, center + (xf * Point::new(w / 2.0, 0.0) - center) * 2.0));
            assert!(matches!(&a[1], Action::Preview(_, v) if v.get("pieEnd").is_some() && v.get("pieStart").is_none()), "{a:?}");
        }
    }

    /// The Start widget sets Pie Start Angle and leaves the end where it is.
    #[test]
    fn dragging_the_start_widget_sets_the_start_angle() {
        let (d, _, s) = doc_with_ellipse((0.0, 90.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0)));
        let a = t.pointer(&c, &ev(PointerKind::Drag, Point::new(50.0, 150.0)));
        let Action::Preview(_, v) = &a[1] else { panic!("{a:?}") };
        assert!((v["pieStart"].as_f64().unwrap() - 180.0).abs() < 1e-9, "{v}");
        assert!(v.get("pieEnd").is_none(), "{v}");
    }

    /// The angle the last preview in `a` sets for `end`.
    fn previewed(a: &[Action], end: PieEnd) -> f64 {
        let angle = a.iter().rev().find_map(|a| match a {
            Action::Preview(_, v) => v[end.key()].as_f64(),
            _ => None,
        });
        angle.unwrap_or_else(|| panic!("no preview sets {end:?}: {a:?}"))
    }

    /// The point twice as far from the center as the outline's point at pie angle `deg` of `c`'s
    /// selected ellipse.
    fn toward(c: &ToolContext, deg: f64) -> Point {
        let (e, _) = Ellipse::of(c.doc, c.selection.objects[0]).unwrap();
        e.center() + (e.point_at(deg) - e.center()) * 2.0
    }

    /// A press on the `end` widget of `c`'s selected ellipse.
    fn press(c: &ToolContext, end: PieEnd) -> PieDrag {
        let w = PieWidget::for_tool(c).into_iter().find(|w| w.end == end).unwrap();
        let drag = PieDrag::hit(c, &ev(PointerKind::Down, w.at)).unwrap();
        assert_eq!(drag.widget.end, end);
        drag
    }

    /// The angle a drag of the `end` widget toward pie angle `deg` sets.
    fn drag_to(c: &ToolContext, end: PieEnd, deg: f64) -> f64 {
        previewed(&press(c, end).drag(c, toward(c, deg)), end)
    }

    /// Releases `drag` without moving the pointer.
    fn release(drag: &PieDrag, c: &ToolContext) -> Vec<Action> {
        drag.clone().finish(c, drag.at)
    }

    /// The length of each tick a drag shows.
    fn tick_lengths(o: &[Overlay], c: &ToolContext) -> Vec<f64> {
        let tick = |o: &Overlay| match o {
            Overlay::Line { a, b, color, .. } if *color == c.smart_guide_color => Some(a.distance(*b)),
            _ => None,
        };
        o.iter().filter_map(tick).collect()
    }

    /// With Smart Guides on, the angle snaps to the 5° tick nearest the pointer's angle when their
    /// points on the outline lie within Snapping Tolerance of each other.
    #[test]
    fn a_pie_widget_drag_snaps_to_the_nearest_tick() {
        let (d, _, s) = doc_with_ellipse((90.0, 300.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        for (deg, want) in [(30.3, 30.0), (44.8, 45.0), (357.2, 355.0), (357.9, 0.0), (2.0, 0.0)] {
            assert_eq!(drag_to(&c, PieEnd::End, deg), want, "toward {deg}");
        }
        let tight = ToolContext { snapping_tolerance: 1.0, ..cx(&d, &s, &p) };
        assert_eq!(drag_to(&tight, PieEnd::End, 30.3), 30.0);
        let free = |c: &ToolContext, deg: f64| assert!((drag_to(c, PieEnd::End, deg) - deg).abs() < 1e-9);
        free(&tight, 32.0);
        free(&ToolContext { snapping_tolerance: 0.0, ..cx(&d, &s, &p) }, 30.3);
        free(&ToolContext { smart_guides: false, ..cx(&d, &s, &p) }, 30.3);
        // Several ticks within reach: at the end of a flat ellipse, and across a thin one, where the
        // tick at 270° lies nearer the pointer's point than the one at 90°.
        let (d, _, s) = ellipse_doc(180.0, 20.0, (90.0, 300.0), Affine::IDENTITY);
        let c = cx(&d, &s, &p);
        assert_eq!(drag_to(&c, PieEnd::End, 3.5), 5.0);
        assert_eq!(drag_to(&c, PieEnd::End, 1.5), 0.0);
        let (d, _, s) = ellipse_doc(180.0, 1.0, (0.0, 200.0), Affine::IDENTITY);
        assert_eq!(drag_to(&cx(&d, &s, &p), PieEnd::End, 92.0), 90.0);
    }

    /// The snap never reaches the pie's other angle: where the nearest tick is at it or past it,
    /// the angle follows the pointer.
    #[test]
    fn a_pie_widget_drag_does_not_snap_onto_or_past_the_other_angle() {
        let p = paint();
        let wide = (200.0, 100.0);
        let flat = (180.0, 20.0);
        // Ellipse size, pie angles, dragged widget, pointer's angle, angle set.
        for ((w, h), pie, end, deg, want) in [
            (wide, (30.0, 120.0), PieEnd::End, 30.3, 30.3),
            (wide, (30.0, 120.0), PieEnd::End, 29.7, 29.7),
            (wide, (30.0, 120.0), PieEnd::End, 33.5, 35.0),
            (flat, (30.0, 120.0), PieEnd::End, 30.1, 30.1),
            (flat, (330.0, 120.0), PieEnd::End, 329.9, 329.9),
            (wide, (30.0, 120.0), PieEnd::Start, 119.7, 119.7),
            (wide, (30.0, 120.0), PieEnd::Start, 30.3, 30.0),
            (wide, (40.0, 360.0), PieEnd::Start, 0.3, 0.3),
            (wide, (40.0, 360.0), PieEnd::Start, 359.7, 359.7),
            (wide, (40.0, 360.0), PieEnd::Start, 4.0, 5.0),
            // The other angle between two ticks.
            (wide, (32.0, 120.0), PieEnd::End, 32.1, 32.1),
            (wide, (32.0, 120.0), PieEnd::End, 32.0, 32.0),
            (wide, (32.0, 120.0), PieEnd::End, 31.0, 30.0),
            // The End widget of a whole ellipse dragged straight out, or close to it.
            ((200.0, 60.0), (0.0, 360.0), PieEnd::End, 0.0, 0.0),
            ((200.0, 60.0), (0.0, 360.0), PieEnd::End, 1.0, 1.0),
            ((200.0, 60.0), (0.0, 360.0), PieEnd::End, 359.0, 359.0),
        ] {
            let (d, _, s) = ellipse_doc(w, h, pie, Affine::IDENTITY);
            let got = drag_to(&cx(&d, &s, &p), end, deg);
            assert!((got - want).abs() < 1e-9, "{pie:?}, {end:?} toward {deg}: {got}, not {want}");
        }
    }

    /// Ticks and the snap's reach keep their size on screen at any zoom.
    #[test]
    fn pie_ticks_and_their_snap_are_sized_on_screen() {
        let (d, _, s) = doc_with_ellipse((90.0, 300.0));
        let p = paint();
        assert_eq!(drag_to(&cx(&d, &s, &p), PieEnd::End, 31.8), 30.0);
        let c = ToolContext { zoom: 4.0, ..cx(&d, &s, &p) };
        // About 8 px and 2 px from the tick at 30°.
        assert!((drag_to(&c, PieEnd::End, 31.8) - 31.8).abs() < 1e-9);
        assert_eq!(drag_to(&c, PieEnd::End, 30.4), 30.0);
        // How far (px) the tick at 0° starts and ends from the outline.
        let tick = |c: &ToolContext| {
            let mut drag = press(c, PieEnd::End);
            drag.drag(c, toward(c, 200.0));
            let o = drag.overlays(c);
            let Overlay::Line { a, b, .. } = &o[0] else { panic!("{o:?}") };
            (Point::new(a.x, b.x) - Point::new(300.0, 300.0)) * c.zoom
        };
        assert!((tick(&c) - tick(&cx(&d, &s, &p))).hypot() < 1e-9);
    }

    /// A drag shows a tick every 5°, longer at multiples of 10°, 45° and 90°, with or without
    /// measurement labels; none before the drag leaves the click or with Smart Guides off.
    #[test]
    fn a_pie_widget_drag_shows_angle_ticks() {
        let (d, _, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = ToolContext { measurement_labels: false, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0)));
        assert!(tick_lengths(&t.overlays(&c), &c).is_empty(), "no ticks before the drag leaves the click");
        t.pointer(&c, &ev(PointerKind::Drag, Point::new(200.0, 20.0)));
        let o = t.overlays(&c);
        assert!(!o.iter().any(|o| matches!(o, Overlay::Measure { .. })));
        let lengths = tick_lengths(&o, &c);
        assert_eq!(lengths.len(), 72);
        // Those at 90°, 45°, 10° and 5°.
        assert!(lengths[18] > lengths[9] && lengths[9] > lengths[2] && lengths[2] > lengths[1], "{lengths:?}");
        // The tick at 90° runs up from just above the top of the outline.
        let Overlay::Line { a, b, .. } = &o[18] else { panic!("{o:?}") };
        assert!(near(Point::new(a.x, b.x), Point::new(200.0, 200.0)) && b.y < a.y && a.y < 100.0, "{a:?} {b:?}");
        let off = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        assert!(tick_lengths(&t.overlays(&off), &off).is_empty());
    }

    /// A pie widget released near a tick takes the tick's angle.
    #[test]
    fn a_pie_widget_released_near_a_tick_takes_its_angle() {
        let (d, _, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0)));
        t.pointer(&c, &ev(PointerKind::Drag, Point::new(200.0, 20.0)));
        let a = t.pointer(&c, &ev(PointerKind::Up, toward(&c, 30.3)));
        assert_eq!(previewed(&a, PieEnd::End), 30.0);
        assert_eq!(a.last(), Some(&Action::Commit));
    }

    /// A pie widget dragged with a shape tool shows the ticks, snaps to them and takes its angle
    /// where it is released.
    #[test]
    fn a_pie_widget_drag_with_a_shape_tool_snaps_to_the_ticks() {
        let (d, _, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = ShapeTool::new("ellipse");
        t.pointer(&c, &ev(PointerKind::Down, Point::new(312.0, 150.0)));
        assert_eq!(previewed(&t.pointer(&c, &ev(PointerKind::Drag, toward(&c, 30.3))), PieEnd::End), 30.0);
        assert_eq!(tick_lengths(&t.overlays(&c), &c).len(), 72);
        let a = t.pointer(&c, &ev(PointerKind::Up, toward(&c, 44.8)));
        assert_eq!((previewed(&a, PieEnd::End), a.last()), (45.0, Some(&Action::Commit)));
    }

    /// The angle, snap and ticks use the ellipse each preview applies to, regardless of the ellipse
    /// on show.
    #[test]
    fn a_pie_widget_drag_measures_on_the_document_its_preview_applies_to() {
        let (began, _, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = ToolContext { zoom: 4.0, ..cx(&began, &s, &p) };
        let mut drag = press(&c, PieEnd::End);
        let (shown, _, _) = ellipse_doc(200.0, 100.0, (0.0, 360.0), Affine::translate((100.0, 140.0)));
        let moved = ToolContext { zoom: 4.0, interaction_doc: Some(&began), ..cx(&shown, &s, &p) };
        let free = ToolContext { smart_guides: false, zoom: 4.0, interaction_doc: Some(&began), ..cx(&shown, &s, &p) };
        assert!((previewed(&drag.drag(&free, toward(&c, 60.2)), PieEnd::End) - 60.2).abs() < 1e-9);
        assert_eq!(previewed(&drag.drag(&moved, toward(&c, 60.2)), PieEnd::End), 60.0);
        assert_eq!(previewed(&drag.drag(&c, toward(&c, 60.2)), PieEnd::End), 60.0);
        assert_eq!(release(&drag, &moved), vec![Action::Commit], "the document the preview applies to did not change");
        let o = drag.overlays(&moved);
        assert!(matches!(&o[0], Overlay::Line { a, .. } if a.x > 300.0 && (a.y - 150.0).abs() < 1e-9), "{o:?}");
        // A pointer on a tick's ray of the ellipse on show stays free when no tick of the ellipse
        // the preview applies to is within reach.
        let pointer = toward(&moved, 60.0);
        let (b, _) = Ellipse::of(&began, s.objects[0]).unwrap();
        let raw = b.angle_toward(pointer);
        assert!((previewed(&drag.drag(&moved, pointer), PieEnd::End) - raw).abs() < 1e-9);
    }

    /// When a command during the drag removes the ellipse or makes it a plain path, the drag
    /// previews nothing, shows nothing and its release ends the undo step.
    #[test]
    fn a_pie_widget_drag_stops_when_its_ellipse_goes() {
        let (d, id, s) = doc_with_ellipse((0.0, 360.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut expanded = d.clone();
        let NodeKind::Path { live, .. } = &mut expanded.node_mut(id).unwrap().kind else { panic!("expected a path") };
        *live = None;
        let mut removed = d.clone();
        removed.remove(id).unwrap();
        for gone in [expanded, removed] {
            let mut drag = press(&c, PieEnd::End);
            drag.drag(&c, toward(&c, 90.0));
            let c = ToolContext { interaction_doc: Some(&gone), ..cx(&gone, &s, &p) };
            assert!(drag.drag(&c, Point::new(100.0, 150.0)).is_empty());
            assert!(drag.overlays(&c).is_empty());
            assert_eq!(release(&drag, &c), vec![Action::Commit]);
        }
    }

    /// When a command during the drag moves the ellipse or the pie's other angle, the release
    /// measures the angle again, and keeps the last preview or cancels the drag rather than make
    /// the ellipse whole.
    #[test]
    fn a_pie_widget_release_after_a_command_measures_the_angle_again() {
        let (d, _, s) = doc_with_ellipse((0.0, 120.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut drag = press(&c, PieEnd::End);
        assert_eq!(previewed(&drag.drag(&c, toward(&c, 30.3)), PieEnd::End), 30.0);
        assert_eq!(release(&drag, &c), vec![Action::Commit]);
        let (left, _, _) = doc_with_ellipse((30.0, 120.0));
        let (shown, _, _) = doc_with_ellipse((30.0, 30.0));
        let a = release(&drag, &ToolContext { interaction_doc: Some(&left), ..cx(&shown, &s, &p) });
        assert!((previewed(&a, PieEnd::End) - 30.3).abs() < 1e-9, "{a:?}");
        assert_eq!(a.last(), Some(&Action::Commit));
        drag.drag(&c, toward(&c, 90.0));
        let after = |left: &Document| release(&drag, &ToolContext { interaction_doc: Some(left), ..cx(left, &s, &p) });
        // The other angle moved to the preview's angle, where the pointer is.
        let (left, _, _) = doc_with_ellipse((90.0, 120.0));
        assert_eq!(after(&left), vec![Action::Cancel]);
        // The ellipse moved to the right of the pointer.
        let (left, _, _) = ellipse_doc(200.0, 100.0, (0.0, 120.0), Affine::translate((200.0, 0.0)));
        let a = after(&left);
        assert_eq!((previewed(&a, PieEnd::End), a.len()), (180.0, 2), "{a:?}");
        // It moved to the left, so the pointer is at the other angle: the preview's 90° stays.
        let (left, _, _) = ellipse_doc(200.0, 100.0, (0.0, 120.0), Affine::IDENTITY);
        assert_eq!(after(&left), vec![Action::Commit]);
        let moved = ToolContext { interaction_doc: Some(&left), ..cx(&left, &s, &p) };
        assert_eq!(drag.clone().finish(&moved, Point::new(250.0, 50.0)), vec![Action::Commit]);
    }

    /// A double-click on either widget makes the ellipse whole again.
    #[test]
    fn a_double_click_on_a_widget_resets_the_pie() {
        let (d, id, s) = doc_with_ellipse((30.0, 120.0));
        let p = paint();
        let c = cx(&d, &s, &p);
        let reset = vec![Action::Exec("object.setLiveShape".into(), json!({ "id": id.0, "pieStart": 0, "pieEnd": 360 }))];
        for w in PieWidget::of(&d, &s, 1.0) {
            let mut t = SelectionTool::default();
            for k in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up] {
                assert_eq!(t.pointer(&c, &ev(k, w.at)), vec![], "{k:?}");
            }
            assert_eq!(t.pointer(&c, &ev(PointerKind::DoubleClick, w.at)), reset);
        }
    }
}
