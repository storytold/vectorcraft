//! Measure & Inspect tool (Path Precision Tools): drag between two points to read their distance,
//! angle and offsets (Shift: 45° steps), which stay shown until the next drag; hover a path to
//! read it there: open or closed and its anchor count, the segment's and the path's length, the
//! area it encloses, the radius of curvature and the direction it runs at the pointer, and over an
//! anchor its angle and handles. Over a curve, Shift shows normals at equal steps of the segment
//! and Alt the one at the pointer. Readouts are in the document's units; nothing is drawn into the
//! document (`addon.pathtools.inspect` gives agents the same readouts). Measure Closest Distance
//! (`addon.pathtools.closestDistance`) shows its gap as the tool's measurement (option `line`).

use craft_geom::Point;
use craft_pathops::addons::pathtools::{Inspection, inspect};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{HitOptions, hit_test};
use vectorcraft_doc::{NodeId, Unit};

use crate::guides::DrawSnap;
use crate::select::past_mark;
use crate::xform::measure;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

mod curve_normals;

/// The tool's id.
pub const ID: &str = "measureInspect";
/// How many equal steps of a segment's Bézier parameter Shift's normals start with
/// ([`ToolContext::measure_curve_normal_divisions`]).
pub const DIVISIONS: u32 = 20;
/// The fewest and the most of those steps.
pub const DIVISIONS_RANGE: (u32, u32) = (2, 1000);
const CYAN: [u8; 3] = [0x00, 0xa8, 0xff];
const ORANGE: [u8; 3] = [0xff, 0x8a, 0x00];

#[derive(Default)]
pub struct MeasureInspectTool {
    line: Option<(Point, Point)>,
    dragging: bool,
    /// The line measured before the drag under way, which Escape puts back.
    before: Option<(Point, Point)>,
    /// Where the pointer is during a drag, which snapping and Shift can move the end away from.
    raw: Point,
    /// The path under the pointer and what it reads there.
    hover: Option<(NodeId, Inspection)>,
    hover_mods: Mods,
    /// Snapping for both ends of a measurement.
    snap: DrawSnap,
    /// The measurement was set (`line`) rather than dragged: it shows even when its ends meet.
    set: bool,
    /// Whether the measurement before the drag under way was set.
    before_set: bool,
}

/// `v` as the two ends of a measurement, [x1, y1, x2, y2].
fn line_of(v: &Value) -> Option<(Point, Point)> {
    let [x1, y1, x2, y2] = v.as_array()?.as_slice() else { return None };
    let (a, b) = (Point::new(x1.as_f64()?, y1.as_f64()?), Point::new(x2.as_f64()?, y2.as_f64()?));
    a.distance(b).is_finite().then_some((a, b))
}

/// An area of `pt2` square points in `unit` (`12.5 mm²`).
fn area_label(unit: Unit, pt2: f64) -> String {
    let side = unit.from_pt(1.0);
    format!("{:.2} {}²", pt2 * side * side, unit.suffix())
}

/// The readouts of `i`, a line each.
fn readout(cx: &ToolContext, i: &Inspection) -> String {
    let mut lines = vec![
        format!("{} · {} anchors", if i.closed { "Closed path" } else { "Open path" }, i.anchors),
        format!("Segment: {}", cx.len(i.segment_length)),
        format!("Path: {}", cx.len(i.length)),
        format!("Area: {}", area_label(cx.unit, i.area)),
        format!("Tangent: {:.1}°", i.tangent),
        match i.radius {
            Some(r) => format!("Radius: {}", cx.len(r)),
            None => "Radius: straight".into(),
        },
    ];
    if let Some(a) = &i.anchor {
        let kind = if a.smooth { "smooth" } else { "corner" };
        lines.push(match a.angle {
            Some(deg) => format!("Anchor {} ({kind}) · Angle: {deg:.1}°", a.index + 1),
            None => format!("Anchor {} ({kind}) · open end", a.index + 1),
        });
        for (name, h) in [("In", a.handle_in), ("Out", a.handle_out)] {
            if let Some((len, deg)) = h {
                lines.push(format!("{name}: {} at {deg:.1}°", cx.len(len)));
            }
        }
    }
    lines.join("\n")
}

impl MeasureInspectTool {
    /// The path whose outline is under `p`, and its readouts there.
    fn inspect_at(cx: &ToolContext, p: Point) -> Option<(NodeId, Inspection)> {
        // Outlines only: a fill under the pointer is not a path to read.
        let hit = hit_test(cx.doc, p, HitOptions { outline: true, ..cx.hit_options() })?;
        let path = cx.doc.node(hit.leaf)?.path_data()?;
        let i = inspect(path, p, cx.point_tol())?;
        (i.point.distance(p) <= cx.pick_tol() * 2.0).then_some((hit.leaf, i))
    }
}

impl Tool for MeasureInspectTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.dragging
    }

    fn edits_on_release(&self) -> bool {
        false
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Move => {
                self.hover_mods = ev.mods;
                self.hover = Self::inspect_at(cx, ev.pos);
            }
            PointerKind::Down => {
                let p = self.snap.measure(cx, ev.pos, None);
                (self.before, self.before_set) = (self.line, self.set);
                (self.line, self.set) = (Some((p, p)), false);
                self.dragging = true;
                self.hover = None;
            }
            PointerKind::Drag | PointerKind::Up if self.dragging => {
                self.raw = ev.pos;
                if let Some((a, _)) = self.line {
                    self.line = Some((a, crate::xform::measure_end_point(cx, &mut self.snap, a, ev.pos, ev.mods.shift)));
                }
                self.dragging = ev.kind == PointerKind::Drag;
            }
            _ => {}
        }
        vec![]
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.dragging {
            self.dragging = false;
            (self.line, self.set) = (self.before, self.before_set);
        }
        vec![]
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = vec![];
        if let Some((a, b)) = self.line.filter(|(a, b)| a != b || self.set) {
            let (dist, ang, dx, dy) = measure(a, b);
            out.push(Overlay::Line { a, b, color: CYAN, dashed: false });
            // By the pointer during the drag, by the end of the line after it.
            let at = if self.dragging { self.raw } else { b };
            out.push(Overlay::Measure { p: past_mark(cx, at), text: format!("D: {}\nAngle: {ang:.1}°\n{}", cx.len(dist), cx.offset_label(dx, dy)) });
        }
        if let Some((id, i)) = self.hover.as_ref().filter(|_| !self.dragging) {
            if let Some(sp) =
                cx.doc.node(*id).and_then(|n| n.path_data()).and_then(|p| p.subpaths.get(i.subpath)).filter(|sp| i.segment < sp.segment_count())
            {
                let c = sp.segment(i.segment);
                curve_normals::draw(&mut out, c, i.t, self.hover_mods, cx.measure_curve_normal_divisions);
                let mut bp = craft_geom::BezPath::new();
                bp.move_to(c.p0);
                bp.curve_to(c.p1, c.p2, c.p3);
                out.push(Overlay::Path { path: bp, color: ORANGE, width: 2.0, dashed: false });
            }
            let at = i.anchor.as_ref().map_or(i.point, |a| a.p);
            out.push(Overlay::Anchor { p: at, color: ORANGE, filled: i.anchor.is_some(), size: 6.0 });
            out.push(Overlay::Measure { p: past_mark(cx, at), text: readout(cx, i) });
        }
        out.extend(self.snap.guides().iter().filter(|_| self.dragging).cloned());
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::MeasureInspect
    }

    /// `line`: [x1, y1, x2, y2] shows a measurement from (x1, y1) to (x2, y2), as a drag between them
    /// does. It ends a drag under way. Only Measure Closest Distance sets it: `tool.setOption`
    /// refuses it, as [`Tool::check_option`] takes no option.
    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "line"
            && let Some(line) = line_of(value)
        {
            (self.line, self.set, self.dragging) = (Some(line), true, false);
            self.hover = None;
        }
    }

    /// The last measurement, as the Measure tool reports it.
    fn options(&self) -> Value {
        match self.line {
            Some((a, b)) => {
                let (d, ang, dx, dy) = measure(a, b);
                json!({ "x": a.x, "y": a.y, "distance": d, "angle": ang, "dx": dx, "dy": dy })
            }
            None => Value::Null,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use craft_geom::Vec2;
    use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, Selection, TextObject};
    use vectorcraft_text::{FontDb, layout as layout_text};

    #[test]
    fn a_drag_measures_and_hovering_a_path_reads_it() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = MeasureInspectTool::default();
        for (k, x, y) in [(PointerKind::Down, 10.0, 10.0), (PointerKind::Drag, 40.0, -30.0), (PointerKind::Up, 40.0, -30.0)] {
            assert!(t.pointer(&cx, &PointerEvent::new(k, x, y)).is_empty(), "nothing goes into the document");
        }
        assert!((t.options()["distance"].as_f64().unwrap() - 50.0).abs() < 1e-9);
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.starts_with("D: 50"))));
        // Hover the rectangle's top edge (100, 100)–(200, 100), then its corner.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 150.0, 101.0));
        let text = t
            .overlays(&cx)
            .into_iter()
            .filter_map(|o| if let Overlay::Measure { text, .. } = o { Some(text) } else { None })
            .find(|t| t.contains("Segment"))
            .expect("the readout");
        assert!(text.contains("Closed path · 4 anchors") && text.contains("Segment: 100") && text.contains("Path: 400"), "{text}");
        assert!(text.contains("Area: 10000.00 pt²") && text.contains("Radius: straight"), "{text}");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 199.0, 101.0));
        let ov = t.overlays(&cx);
        assert!(ov.iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.contains("Angle: 90.0°"))), "{ov:?}");
        // Away from every outline (inside the fill) there is nothing to read.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 150.0, 150.0));
        assert!(!t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.contains("Segment"))));
        assert_eq!(t.cursor(&cx, Point::ZERO, Mods::default()), Cursor::MeasureInspect);
    }

    #[test]
    fn hover_modifiers_show_finite_curve_normals_without_editing() {
        use craft_geom::kurbo::ParamCurve;
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::Appearance;

        let (mut doc, _) = doc_with_rect();
        let path = shapes::ellipse(Rect::new(250.0, 250.0, 450.0, 450.0));
        let at = path.subpaths[0].segment(0).eval(0.37);
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::path(id, path, Appearance::default_art())).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let four = ToolContext { measure_curve_normal_divisions: 4, ..cx(&doc, &selection, &paint) };
        let mut tool = MeasureInspectTool::default();

        let mut hover = |context: &ToolContext, point: Point, shift, alt| {
            let move_event = PointerEvent::new(PointerKind::Move, point.x, point.y).with_mods(Mods { shift, alt, ..Mods::default() });
            assert!(tool.pointer(context, &move_event).is_empty());
            tool.overlays(context)
                .into_iter()
                .filter_map(|overlay| match overlay {
                    Overlay::Line { a, b, color, .. } => Some((a, b, color)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        assert!(hover(&four, at, false, false).is_empty());
        let cursor = hover(&four, at, false, true);
        assert_eq!(cursor.len(), 1);
        assert!(cursor[0].0.distance(at) < 0.1);
        assert!(cursor[0].1.distance(Point::new(350.0, 350.0)) < 3.0, "the radius points toward the circle's center");
        let sampled = hover(&four, at, true, false);
        assert_eq!(sampled.len(), 5);
        assert!(sampled.iter().all(|(_, _, color)| *color != cursor[0].2));
        assert_eq!(hover(&four, at, true, true).len(), sampled.len() + cursor.len());
        assert!(hover(&four, Point::new(150.0, 100.0), true, true).is_empty(), "straight segments have no finite radius");
        assert!(hover(&four, Point::new(350.0, 350.0), true, true).is_empty(), "moving off the outline clears the normals");

        // A drag along the curve with Shift held draws its measurement alone.
        assert_eq!(hover(&four, at, true, false).len(), 5);
        for (kind, x) in [(PointerKind::Down, at.x), (PointerKind::Drag, at.x + 40.0)] {
            tool.pointer(&four, &PointerEvent::new(kind, x, at.y).with_mods(Mods { shift: true, ..Mods::default() }));
        }
        let lines = tool.overlays(&four).iter().filter(|o| matches!(o, Overlay::Line { color, .. } if *color == ORANGE)).count();
        assert_eq!(lines, 0, "no normals during a drag");
    }

    #[test]
    fn escape_puts_back_the_measurement_before() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = MeasureInspectTool::default();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 30.0, 0.0));
        t.key(&cx, ToolKey::Escape, Mods::default());
        assert!(!t.busy());
        assert_eq!(t.options(), Value::Null);
        assert_eq!(area_label(Unit::Points, 2.0), "2.00 pt²");
    }

    /// A measurement set as `line` shows as a drag between its ends does, also when the ends meet
    /// (paths that cross are 0 apart), and Escape during the next drag puts it back.
    #[test]
    fn a_set_line_shows_as_the_measurement() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = MeasureInspectTool::default();
        let shown = |t: &MeasureInspectTool| {
            t.overlays(&cx).into_iter().find_map(|o| match o {
                Overlay::Measure { text, .. } => text.lines().next().map(str::to_owned),
                _ => None,
            })
        };
        let shows_segment =
            |t: &MeasureInspectTool| t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.contains("Segment")));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 150.0, 101.0));
        assert!(shows_segment(&t));
        t.set_option("line", &json!([0, 0, 30, 40]));
        assert!(!shows_segment(&t));
        assert_eq!(shown(&t), Some(format!("D: {}", cx.len(50.0))));
        t.set_option("line", &json!([0, 0, 30]));
        assert_eq!(shown(&t), Some(format!("D: {}", cx.len(50.0))), "a line without four numbers is not one");
        assert!(t.check_option("line", &json!([0, 0, 30, 40])).is_err(), "tool.setOption refuses it");
        t.set_option("line", &json!([10, 10, 10, 10]));
        let zero = Some(format!("D: {}", cx.len(0.0)));
        assert_eq!(shown(&t), zero, "a gap of 0 shows");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 50.0));
        assert_eq!(shown(&t), None, "a press without a drag shows nothing");
        t.key(&cx, ToolKey::Escape, Mods::default());
        assert_eq!(shown(&t), zero, "Escape puts the set measurement back");

        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 50.0, 50.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 50.0));
        t.set_option("line", &json!([0, 0, 30, 40]));
        let set = t.options();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 100.0, 50.0));
        assert_eq!(t.options(), set);
    }

    /// A Shift-drag snaps its end point to the grid, then projects it onto its 45° step.
    #[test]
    fn shift_drag_snaps_its_end_point() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        cx.snap_to_grid = true;
        let shift = Mods { shift: true, ..Mods::default() };
        let mut t = MeasureInspectTool::default();
        // (37.3, 12.1) snaps to (36, 9) on the 9 pt grid, and Shift keeps it at 0°: (36, 0).
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 0.0, 0.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 37.3, 12.1).with_mods(shift));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 37.3, 12.1).with_mods(shift));
        let o = t.options();
        assert!((o["distance"].as_f64().unwrap() - 36.0).abs() < 1e-9, "on the 9 pt grid: {o}");
        assert!(o["dy"].as_f64().unwrap().abs() < 1e-9, "kept horizontal: {o}");
    }

    /// With Snap to Glyph on, both ends and a Shift-drag's end land on the guides of live type.
    #[test]
    fn its_ends_land_on_glyph_guides_with_snap_to_glyph() {
        let mut d = Document::new(500.0, 500.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let text = TextObject::point(Point::new(100.0, 300.0), "Hg", CharStyle { size: 60.0, ..Default::default() });
        d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
        let lay = layout_text(FontDb::global(), &text);
        let base = (text.xf * lay.line_xf * Point::new(lay.lines[0].x0, lay.lines[0].baseline)).y;
        let (s, p) = (Selection::default(), paint());
        let on = ToolContext { snap_to_glyph: true, ..cx(&d, &s, &p) };
        let run = |c: &ToolContext, from: Point, to: Point, shift: bool| {
            let mods = Mods { shift, ..Mods::default() };
            let mut t = MeasureInspectTool::default();
            t.pointer(c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
            t.pointer(c, &PointerEvent::new(PointerKind::Up, to.x, to.y).with_mods(mods));
            let o = t.options();
            let a = Point::new(o["x"].as_f64().unwrap(), o["y"].as_f64().unwrap());
            (a, a + Vec2::new(o["dx"].as_f64().unwrap(), o["dy"].as_f64().unwrap()))
        };
        let (from, to) = (Point::new(400.0, base + 2.0), Point::new(450.0, base - 40.0));
        assert_eq!(run(&on, from, to, false).0, Point::new(400.0, base));
        let (from, to) = (Point::new(300.0, base - 100.0), Point::new(401.0, base + 1.0));
        let landed = run(&on, from, to, true).1;
        assert!(landed.distance(Point::new(400.0, base)) < 1e-9, "{landed:?}");
        let off = ToolContext { snap_to_glyph: false, ..on };
        let stayed = run(&off, from, to, true).1;
        assert!(stayed.distance(to) < 1e-9, "{stayed:?}");
    }

    /// The guide an end lands on shows while the drag lasts.
    #[test]
    fn a_drag_shows_the_glyph_guide_it_lands_on() {
        let mut d = Document::new(500.0, 500.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let text = TextObject::point(Point::new(100.0, 300.0), "Hg", CharStyle { size: 60.0, ..Default::default() });
        d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
        let lay = layout_text(FontDb::global(), &text);
        let base = (text.xf * lay.line_xf * Point::new(lay.lines[0].x0, lay.lines[0].baseline)).y;
        let (s, p) = (Selection::default(), paint());
        let on = ToolContext { snap_to_glyph: true, ..cx(&d, &s, &p) };
        let mut t = MeasureInspectTool::default();
        t.pointer(&on, &PointerEvent::new(PointerKind::Down, 400.0, 50.0));
        let (drag, up) = (PointerKind::Drag, PointerKind::Up);
        let count = |t: &MeasureInspectTool| t.overlays(&on).iter().filter(|o| !matches!(o, Overlay::Measure { .. })).count();
        t.pointer(&on, &PointerEvent::new(drag, 450.0, base + 2.0));
        assert!(count(&t) > 1, "the measured line and the guide");
        t.pointer(&on, &PointerEvent::new(up, 450.0, base + 2.0));
        assert_eq!(count(&t), 1, "the measured line alone");
    }
}
