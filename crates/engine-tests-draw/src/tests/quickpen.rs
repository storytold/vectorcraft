//! The Quick Pen tool driven through the session, and `path.quickPen`.

use craft_geom::{ParamCurve, PathData, Point, SubPath};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_tools::{Cursor, Mods, Overlay, PointerEvent, PointerKind, ToolKey};

use crate::tooling::ViewInfo;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..Default::default() }
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn paths(s: &Session) -> Vec<(NodeId, PathData)> {
    let mut v = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            v.push((n.id, path.clone()));
        }
    });
    v
}

fn only_path(s: &Session) -> SubPath {
    let all = paths(s);
    assert_eq!(all.len(), 1, "one path");
    all[0].1.subpaths[0].clone()
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn press(s: &mut Session, pts: &[(f64, f64)]) {
    press_in(s, pts, view());
}

fn press_in(s: &mut Session, pts: &[(f64, f64)], v: ViewInfo) {
    press_with(s, pts, v, Mods::default());
}

fn press_with(s: &mut Session, pts: &[(f64, f64)], v: ViewInfo, m: Mods) {
    s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1).with_mods(m), v).unwrap();
    for &(x, y) in &pts[1..] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y).with_mods(m), v).unwrap();
    }
    let l = pts[pts.len() - 1];
    s.pointer(&PointerEvent::new(PointerKind::Up, l.0, l.1).with_mods(m), v).unwrap();
}

fn click(s: &mut Session, x: f64, y: f64) {
    press(s, &[(x, y)]);
}

fn key(s: &mut Session, k: ToolKey) {
    s.tool_key(k, Mods::default(), view()).unwrap();
}

fn quick_pen(s: &mut Session) {
    s.select_tool("quickPen", view()).unwrap();
}

/// Clicks draw lines; Alt tapped alone switches to the next action, so the next clicks draw a
/// continuous arc and a sharp-corner half circle. Each piece is one undo step.
#[test]
fn clicks_draw_lines_and_arcs_one_undo_step_each() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    let undo = undo_steps(&s);
    click(&mut s, 200.0, 100.0);
    assert_eq!(undo_steps(&s), undo + 1);
    key(&mut s, ToolKey::AltTap);
    assert_eq!(s.tool_options()["action"], "continuousArc");
    click(&mut s, 300.0, 200.0);
    key(&mut s, ToolKey::AltTap);
    assert_eq!(s.tool_options()["action"], "sharpArc");
    click(&mut s, 300.0, 300.0);
    assert_eq!(undo_steps(&s), undo + 3);
    let sp = only_path(&s);
    assert!(!sp.closed);
    let ends: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends.first(), Some(&pt(100.0, 100.0)));
    assert_eq!(ends.last(), Some(&pt(300.0, 300.0)));
    // Line (2 points), quarter circle (1 more), half circle in two quarters (2 more).
    assert_eq!(ends.len(), 5);
    // The continuous arc left (200, 100) heading right, as the line arrived.
    let joint = sp.anchors.get(1).unwrap();
    assert!((joint.h_out - joint.p).y.abs() < 1e-9 && joint.h_out.x > joint.p.x);
    // The half circle on (300, 200)–(300, 300) bulges to the left of the way it was drawn
    // (downward, so to the right on the page): its middle point is at x = 350.
    assert!(sp.anchors.get(3).unwrap().p.distance(pt(350.0, 250.0)) < 1e-9);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(only_path(&s).anchors.len(), 3);
}

/// C flips the last sharp-corner arc, and [ and ] make it 15° smaller or larger, each as one
/// undo step; the next arc keeps the new size. C is not taken while the last piece is a line.
#[test]
fn c_flips_and_brackets_size_the_last_sharp_arc() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 300.0, 300.0);
    assert!(only_path(&s).anchors.get(1).unwrap().p.distance(pt(200.0, 200.0)) < 1e-9, "above the chord");
    assert!(s.tool_claims_key(ToolKey::Letter('c'), view()));
    let undo = undo_steps(&s);
    key(&mut s, ToolKey::Letter('c'));
    assert!(only_path(&s).anchors.get(1).unwrap().p.distance(pt(200.0, 400.0)) < 1e-9, "below once flipped");
    assert_eq!(undo_steps(&s), undo + 1);
    key(&mut s, ToolKey::BracketLeft);
    assert_eq!(s.tool_options()["turn"], 165.0);
    let sp = only_path(&s);
    // A 165° arc is two segments; its middle point lies on the chord's perpendicular bisector,
    // still below.
    assert_eq!(sp.anchors.len(), 3);
    let mid = sp.anchors.get(1).unwrap().p;
    assert!((mid.x - 200.0).abs() < 1e-9 && mid.y > 300.0);
    assert_eq!(undo_steps(&s), undo + 2);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "line"})).unwrap();
    click(&mut s, 400.0, 300.0);
    assert!(!s.tool_claims_key(ToolKey::Letter('c'), view()));
}

/// C changes the first arc before it is placed and can flip that same arc after placement.
#[test]
fn c_flips_the_first_arc_before_and_after_placement() {
    for (action, rubber_band) in [("sharpArc", true), ("continuousArc", true), ("continuousArc", false)] {
        let mut s = session();
        quick_pen(&mut s);
        s.prefs.pen_rubber_band = rubber_band;
        s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": action})).unwrap();
        click(&mut s, 100.0, 300.0);
        let undo = undo_steps(&s);
        s.pointer(&PointerEvent::new(PointerKind::Move, 300.0, 300.0), view()).unwrap();
        let preview = s.overlays(view());
        assert!(s.tool_claims_key(ToolKey::Letter('c'), view()), "{action} can flip before placement");
        key(&mut s, ToolKey::Letter('c'));
        assert_eq!(undo_steps(&s), undo, "flipping an aimed arc adds no undo step");
        if rubber_band {
            assert_ne!(s.overlays(view()), preview, "{action} shows the flipped preview without another pointer move");
        }
        click(&mut s, 300.0, 300.0);
        assert!(only_path(&s).anchors.get(1).unwrap().p.distance(pt(200.0, 400.0)) < 1e-9, "{action} was placed below the chord");
        assert!(s.tool_claims_key(ToolKey::Letter('c'), view()));
        key(&mut s, ToolKey::Letter('c'));
        assert!(only_path(&s).anchors.get(1).unwrap().p.distance(pt(200.0, 200.0)) < 1e-9, "{action} was flipped back above the chord");
        assert_eq!(undo_steps(&s), undo + 2);
    }
}

/// Arrows choose a side even when the chord reverses, and leave a tangent-following arc alone.
#[test]
fn arrows_choose_the_aimed_or_dragged_arc_side() {
    for (start, end, down) in [
        (pt(100.0, 300.0), pt(300.0, 300.0), pt(200.0, 400.0)),
        (pt(300.0, 300.0), pt(100.0, 300.0), pt(200.0, 400.0)),
        (pt(200.0, 200.0), pt(200.0, 400.0), pt(300.0, 300.0)),
        (pt(200.0, 400.0), pt(200.0, 200.0), pt(300.0, 300.0)),
    ] {
        let mut s = session();
        quick_pen(&mut s);
        key(&mut s, ToolKey::AltTap);
        click(&mut s, start.x, start.y);
        let undo = undo_steps(&s);
        s.pointer(&PointerEvent::new(PointerKind::Move, end.x, end.y), view()).unwrap();
        assert!(s.tool_claims_key(ToolKey::Up, view()));
        assert!(!s.tool_claims_key_with(ToolKey::Up, Mods { shift: true, ..Mods::default() }, view()));
        key(&mut s, ToolKey::Up);
        let up = s.overlays(view());
        key(&mut s, ToolKey::Up);
        assert_eq!(s.overlays(view()), up, "Up leaves the arc on the chosen side");
        key(&mut s, ToolKey::Down);
        assert_ne!(s.overlays(view()), up);
        s.pointer(&PointerEvent::new(PointerKind::Down, end.x, end.y), view()).unwrap();
        assert!(only_path(&s).anchors.get(1).unwrap().p.distance(down) < 1e-9);
        key(&mut s, ToolKey::Up);
        let other_side = pt(start.x + end.x - down.x, start.y + end.y - down.y);
        assert!(only_path(&s).anchors.get(1).unwrap().p.distance(other_side) < 1e-9);
        key(&mut s, ToolKey::Down);
        s.pointer(&PointerEvent::new(PointerKind::Up, end.x, end.y), view()).unwrap();
        assert!(only_path(&s).anchors.get(1).unwrap().p.distance(down) < 1e-9);
        assert_eq!(undo_steps(&s), undo + 1);
        s.pointer(&PointerEvent::new(PointerKind::Move, end.x + 40.0, end.y + 40.0), view()).unwrap();
        for k in [ToolKey::Up, ToolKey::Down, ToolKey::Letter('c')] {
            assert!(!s.tool_claims_key(k, view()), "the next arc follows the incoming curve");
        }
    }
}

/// The drawing end (where the Quick Pen toolbar sits beside) is the path's last point with the
/// direction it arrives in: none before the first click, no direction for one point, and none
/// once Escape ends the path.
#[test]
fn the_drawing_end_is_the_last_point_and_its_direction() {
    let mut s = session();
    quick_pen(&mut s);
    assert_eq!(s.tool_drawing_end(view()), None);
    click(&mut s, 100.0, 100.0);
    assert_eq!(s.tool_drawing_end(view()), Some((pt(100.0, 100.0), None)));
    click(&mut s, 100.0, 200.0);
    let (p, dir) = s.tool_drawing_end(view()).unwrap();
    assert_eq!(p, pt(100.0, 200.0));
    let dir = dir.unwrap();
    assert!(dir.x.abs() < 1e-9 && dir.y > 0.99, "arrives heading down: {dir:?}");
    key(&mut s, ToolKey::Escape);
    assert_eq!(s.tool_drawing_end(view()), None);
}

/// Alt tapped during a drag draws the piece with the next action: a continuous arc becomes a
/// sharp-corner arc with a corner where it starts, and the path goes on drawing after it.
#[test]
fn an_alt_tap_during_a_drag_switches_the_piece_and_drawing_goes_on() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "continuousArc"})).unwrap();
    // A quarter circle that arrives at (300, 200) heading down.
    click(&mut s, 300.0, 200.0);
    let joint = only_path(&s).anchors.len() - 1;
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 210.0, 310.0), v).unwrap();
    assert_eq!(only_path(&s).anchors.get(joint).unwrap().kind, craft_geom::AnchorKind::Smooth);
    key(&mut s, ToolKey::AltTap);
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 300.0), v).unwrap();
    assert_eq!(s.tool_options()["action"], "sharpArc");
    assert_eq!(only_path(&s).anchors.get(joint).unwrap().kind, craft_geom::AnchorKind::Corner);
    click(&mut s, 100.0, 300.0);
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(100.0, 300.0), "the same path");
}

/// A click on the first point closes the path; the next click starts a new one.
#[test]
fn a_click_on_the_first_point_closes_the_path() {
    let mut s = session();
    quick_pen(&mut s);
    for (x, y) in [(100.0, 100.0), (200.0, 100.0), (200.0, 200.0), (101.0, 101.0)] {
        click(&mut s, x, y);
    }
    let sp = only_path(&s);
    assert!(sp.closed);
    assert_eq!(sp.anchors.len(), 3);
    click(&mut s, 400.0, 400.0);
    assert_eq!(paths(&s).len(), 2);
}

/// Escape ends the path: the next click starts a new path. A press dragged places the piece
/// where it is let go.
#[test]
fn escape_ends_the_path_and_a_drag_places_the_piece() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    press(&mut s, &[(150.0, 100.0), (180.0, 120.0), (250.0, 150.0)]);
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(250.0, 150.0));
    assert!(s.tool_ends_on_escape(view()));
    key(&mut s, ToolKey::Escape);
    assert!(!s.tool_ends_on_escape(view()));
    click(&mut s, 500.0, 500.0);
    assert_eq!(paths(&s).len(), 2);
}

/// The piece a press draws ends where the press is let go, past the last drag too, and a press let
/// go a drag's distance away with no drag in between places it there as well.
#[test]
fn the_piece_ends_where_the_press_is_let_go() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 180.0, 120.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 150.0), v).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(250.0, 150.0));
    let undo = undo_steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 340.0, 100.0), v).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(340.0, 100.0));
    assert_eq!(undo_steps(&s), undo + 1);
}

/// C and `[` `]` during a drag change the sharp-corner arc being dragged, within the press's one
/// undo step.
#[test]
fn c_and_brackets_during_a_drag_change_the_arc_being_dragged() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    let undo = undo_steps(&s);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 300.0, 300.0), v).unwrap();
    assert!(s.tool_claims_key(ToolKey::Letter('c'), view()));
    key(&mut s, ToolKey::Letter('c'));
    assert!(only_path(&s).anchors.get(1).unwrap().p.distance(pt(200.0, 400.0)) < 1e-9, "flipped while dragging");
    key(&mut s, ToolKey::BracketLeft);
    assert_eq!(s.tool_options()["turn"], 165.0);
    // A 165° arc is two segments, and its middle point lies the arc's sagitta below the chord
    // (a 180° arc's lies 100 below).
    let half = 82.5f64.to_radians();
    let mid_165 = pt(200.0, 300.0 + 100.0 / half.sin() * (1.0 - half.cos()));
    assert_eq!(only_path(&s).anchors.len(), 3);
    assert!(only_path(&s).anchors.get(1).unwrap().p.distance(mid_165) < 1e-6, "the dragged arc is 165°");
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0), v).unwrap();
    let sp = only_path(&s);
    assert_eq!(sp.anchors.len(), 3);
    assert!(sp.anchors.get(1).unwrap().p.distance(mid_165) < 1e-6, "the flip and the size stay after the release");
    assert_eq!(undo_steps(&s), undo + 1);
}

/// An edit made by another command during a drag ends the path: the next drag does not draw over
/// the edit, the piece stays as last shown, and the next click starts a new path.
#[test]
fn an_edit_during_a_drag_ends_the_path() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let id = paths(&s)[0].0;
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 180.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 90, "y": 90})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 250.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 260.0, 260.0), v).unwrap();
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(90.0, 90.0), pt(200.0, 100.0), pt(200.0, 200.0)], "the edit and the piece as last shown");
    click(&mut s, 400.0, 400.0);
    assert_eq!(paths(&s).len(), 2, "a new path");
}

/// With Real-time Drawing off, a sharp-corner arc let go past the last drag is placed where it was
/// let go, and C then flips that arc.
#[test]
fn a_deferred_arc_let_go_past_the_last_drag_flips() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 270.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0), v).unwrap();
    let sp = only_path(&s);
    assert_eq!(sp.anchors.len(), 3);
    assert_eq!(sp.anchors.last().unwrap().p, pt(300.0, 300.0));
    let mid = sp.anchors.get(1).unwrap().p;
    key(&mut s, ToolKey::Letter('c'));
    let flipped = only_path(&s);
    assert_eq!(flipped.anchors.len(), 3);
    assert!(flipped.anchors.get(1).unwrap().p.distance(pt(200.0, 600.0 - mid.y)) < 1e-9, "flipped across the chord");
}

/// An edit made by another command to the path's look during a drag ends the path too.
#[test]
fn a_look_edit_during_a_drag_ends_the_path() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let id = paths(&s)[0].0;
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 180.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#00ff00"})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 260.0, 260.0), v).unwrap();
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(200.0, 100.0), pt(200.0, 200.0)], "the piece as last shown");
    click(&mut s, 400.0, 400.0);
    assert_eq!(paths(&s).len(), 2, "a new path");
}

/// An edit made by another command to another object during a drag stays and ends the path: the
/// press previews no more, its piece stays as last shown, and the next click starts a new path.
#[test]
fn an_edit_to_another_object_during_a_drag_stays() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 500, "y": 400, "width": 50, "height": 50})).unwrap();
    let rect = s.doc().unwrap().selection.objects[0];
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 180.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [rect.0], "color": "#00ff00"})).unwrap();
    let edited = s.doc().unwrap().doc.node(rect).unwrap().clone();
    s.pointer(&PointerEvent::new(PointerKind::Up, 260.0, 260.0), v).unwrap();
    assert_eq!(*s.doc().unwrap().doc.node(rect).unwrap(), edited, "the other object's edit stays");
    let pen = paths(&s).into_iter().find(|(id, _)| *id != rect).unwrap().1;
    let ends: Vec<Point> = pen.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(200.0, 100.0), pt(200.0, 200.0)], "the piece as last shown");
    click(&mut s, 400.0, 400.0);
    assert_eq!(paths(&s).len(), 3, "a new path");
}

/// With Real-time Drawing off, a drag during which another command edits the path adds no piece,
/// and the edit stays.
#[test]
fn an_edit_during_a_deferred_drag_stays() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let id = paths(&s)[0].0;
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 180.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 90, "y": 90})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 250.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 260.0, 260.0), v).unwrap();
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(90.0, 90.0), pt(200.0, 100.0)], "the edit, and no piece");
}

/// An edit made by another command to another object during a click stays, and the path goes on:
/// a click previews its piece only when the press begins.
#[test]
fn an_edit_to_another_object_during_a_click_stays() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 500, "y": 400, "width": 50, "height": 50})).unwrap();
    let rect = s.doc().unwrap().selection.objects[0];
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [rect.0], "color": "#00ff00"})).unwrap();
    let edited = s.doc().unwrap().doc.node(rect).unwrap().clone();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), v).unwrap();
    assert_eq!(*s.doc().unwrap().doc.node(rect).unwrap(), edited, "the other object's edit stays");
    click(&mut s, 300.0, 200.0);
    let all = paths(&s);
    assert_eq!(all.len(), 2, "no new path");
    let pen = all.into_iter().find(|(id, _)| *id != rect).unwrap().1;
    let ends: Vec<Point> = pen.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(200.0, 100.0), pt(200.0, 200.0), pt(300.0, 200.0)]);
}

/// An edit made by another command during a click (a press let go where it went down) ends the
/// path too: the next click starts a new path instead of drawing over the edit.
#[test]
fn an_edit_during_a_click_ends_the_path() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let id = paths(&s)[0].0;
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 180.0), v).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 90, "y": 90})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 180.0), v).unwrap();
    click(&mut s, 400.0, 400.0);
    assert_eq!(paths(&s).len(), 2, "a new path");
    let ends: Vec<Point> = paths(&s)[0].1.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(90.0, 90.0), pt(200.0, 100.0), pt(200.0, 180.0)], "the edit stays");
}

/// With Align New Objects to Pixel Grid on, the path the tool draws is pixel-aligned: its points
/// move onto the grid, and the next click and drag still go on drawing the same path.
#[test]
fn a_pixel_aligned_path_goes_on_drawing() {
    let mut s = session();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let ends = |s: &Session| only_path(s).anchors.iter().map(|a| a.p).collect::<Vec<Point>>();
    let two = ends(&s);
    assert_eq!(two.len(), 2);
    assert_eq!(two[0].y, two[1].y, "a level line");
    press(&mut s, &[(300.0, 150.0), (310.0, 170.0), (320.0, 200.0)]);
    let three = ends(&s);
    assert_eq!(three.len(), 3, "one path of three points");
    assert_eq!(three[..2], two[..], "the points before the piece stay as they were");
    assert!(three[2].distance(pt(320.0, 200.0)) <= 1.0, "the drag's piece ends near where it was let go: {:?}", three[2]);
    click(&mut s, 400.0, 100.0);
    let four = ends(&s);
    assert_eq!(four.len(), 4);
    assert_eq!(four[..3], three[..]);
}

/// A dropped press takes back only its own piece, and with Real-time Drawing off a drag places its
/// piece on the release: in both cases the next click goes on drawing the same path.
#[test]
fn a_dropped_press_and_a_deferred_drag_keep_the_path() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 320.0, 150.0), v).unwrap();
    s.drop_tool_press(v).unwrap();
    assert_eq!(only_path(&s).anchors.len(), 2, "the dropped piece is gone");
    click(&mut s, 300.0, 200.0);
    assert_eq!(only_path(&s).anchors.len(), 3, "the path goes on");
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    press(&mut s, &[(400.0, 200.0), (420.0, 250.0), (450.0, 300.0)]);
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(450.0, 300.0));
    click(&mut s, 500.0, 100.0);
    assert_eq!(only_path(&s).anchors.len(), 5, "the path goes on after the deferred piece");
}

/// An anchor moved by another command ends the path being drawn: C does not flip the old arc back
/// over the edit, and the next click starts a new path instead of rebuilding the old one.
#[test]
fn an_edit_from_outside_ends_the_path() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 300.0, 300.0);
    let (id, _) = paths(&s)[0].clone();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 2, "x": 320, "y": 280})).unwrap();
    assert!(!s.tool_claims_key(ToolKey::Letter('c'), view()));
    click(&mut s, 500.0, 500.0);
    let all = paths(&s);
    assert_eq!(all.len(), 2, "a new path");
    assert_eq!(all[0].1.subpaths[0].anchors.last().unwrap().p, pt(320.0, 280.0), "the edit stays");
    // The same for a point of a path the tool went on from, and for the first point of a new path.
    for new in [true, false] {
        let mut s = session();
        let id = if new {
            quick_pen(&mut s);
            click(&mut s, 100.0, 100.0);
            click(&mut s, 200.0, 100.0);
            paths(&s)[0].0
        } else {
            let r = s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})).unwrap();
            let id = NodeId(r["id"].as_u64().unwrap());
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            quick_pen(&mut s);
            click(&mut s, 200.0, 100.0);
            click(&mut s, 200.0, 200.0);
            id
        };
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 90, "y": 90})).unwrap();
        click(&mut s, 400.0, 400.0);
        assert_eq!(paths(&s).len(), 2, "a new path (new: {new})");
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.first().unwrap().p, pt(90.0, 90.0));
    }
}

/// A click on an end of an open path goes on drawing from it, in the same path; from its start,
/// the path is reversed first.
#[test]
fn a_click_on_an_open_end_continues_the_path() {
    let mut s = session();
    let r = s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 100.0, 200.0);
    let all = paths(&s);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].0, id);
    let ends: Vec<Point> = all[0].1.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(200.0, 100.0), pt(100.0, 100.0), pt(100.0, 200.0)]);
}

/// A path made of the path data `d`, with nothing selected.
fn unselected_path(s: &mut Session, d: &str) -> NodeId {
    let r = s.execute("path.create", &json!({"d": d})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// While a path is being drawn, a click on either end of another open path draws the piece the
/// action asks for up to that end and joins the two in one undo step. The piece keeps its shape, the
/// anchor where they meet keeps the other path's handle, and the next click starts a new path.
#[test]
fn a_click_on_an_end_of_another_path_joins_the_two() {
    use vectorcraft_tools::quickpen::{DEFAULT_TURN, Piece, Stroke, build};
    let (first, last) = (pt(300.0, 200.0), pt(400.0, 200.0));
    for stroke in Stroke::ALL {
        for (click_x, end, own_handle, far) in [(301.0, first, pt(330.0, 150.0), last), (399.0, last, pt(370.0, 150.0), first)] {
            let mut s = session();
            unselected_path(&mut s, "M300 200 C330 150 370 150 400 200");
            quick_pen(&mut s);
            click(&mut s, 100.0, 100.0);
            click(&mut s, 200.0, 100.0);
            s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": stroke.name()})).unwrap();
            let drawn = s.doc().unwrap().selection.objects[0];
            let (before, undo) = (stored_path(&s, drawn), undo_steps(&s));
            click(&mut s, click_x, 200.0);
            assert_eq!(undo_steps(&s), undo + 1, "{stroke:?} to {end:?}");
            assert_eq!(s.doc().unwrap().selection.objects.as_slice(), [drawn]);
            let sp = only_path(&s);
            let piece = build(&before, &[Piece { to: end, stroke, turn: DEFAULT_TURN, flip: false }], false);
            assert_eq!(sp.anchors.len(), piece.anchors.len() + 1, "one anchor where they meet");
            assert!(piece.anchors.iter().zip(sp.anchors.iter()).all(|(a, b)| (a.p, a.h_in) == (b.p, b.h_in)), "{stroke:?}: {sp:?}");
            let meet = sp.anchors.get(piece.anchors.len() - 1).unwrap();
            assert_eq!((meet.p, meet.h_out), (end, own_handle));
            assert_eq!(sp.anchors.last().unwrap().p, far);
            assert!(!sp.closed);

            click(&mut s, 600.0, 500.0);
            assert_eq!(paths(&s).len(), 2, "the drawing ended");
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!((paths(&s).len(), stored_path(&s, drawn)), (2, before), "the piece and the join are one step");
        }
    }
}

/// A press on an end of another path, or on the first point of the path being drawn, that drags adds a
/// piece to where it is let go: nothing joins or closes, one undo step takes the piece back, and the
/// drawing goes on. A release past the drag distance without a drag event before it does the same.
#[test]
fn a_drag_from_an_end_adds_a_piece_instead_of_joining() {
    let to = pt(330.0, 300.0);
    for at in [pt(300.0, 200.0), pt(100.0, 100.0)] {
        for drags in [true, false] {
            let mut s = session();
            let other = unselected_path(&mut s, "M300 200 L400 200");
            quick_pen(&mut s);
            for (x, y) in [(100.0, 100.0), (200.0, 100.0), (200.0, 160.0)] {
                click(&mut s, x, y);
            }
            let drawn = s.doc().unwrap().selection.objects[0];
            let (before, untouched, undo) = (stored_path(&s, drawn), stored_path(&s, other), undo_steps(&s));
            if drags {
                press(&mut s, &[(at.x, at.y), (at.x + 10.0, at.y + 10.0), (to.x, to.y)]);
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), view()).unwrap();
                s.pointer(&PointerEvent::new(PointerKind::Up, to.x, to.y), view()).unwrap();
            }
            let sp = stored_path(&s, drawn);
            assert_eq!((sp.closed, sp.anchors.len()), (false, before.anchors.len() + 1), "from {at:?}, drag events: {drags}");
            assert_eq!(sp.anchors.last().unwrap().p, to);
            assert_eq!(stored_path(&s, other), untouched);
            assert_eq!(undo_steps(&s), undo + 1);
            click(&mut s, 500.0, 400.0);
            assert_eq!(stored_path(&s, drawn).anchors.last().unwrap().p, pt(500.0, 400.0), "the drawing goes on");
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(stored_path(&s, drawn), before);
        }
    }
}

/// A press on a path end that slips past the drag distance, but not off the end, is still a click
/// there: it joins or closes, with Smart Guides on or off.
#[test]
fn a_slip_on_an_end_still_joins_or_closes() {
    for (at, left) in [(pt(300.0, 200.0), 1), (pt(100.0, 100.0), 2)] {
        for smart_guides in [false, true] {
            let v = ViewInfo { smart_guides, ..view() };
            let mut s = session();
            unselected_path(&mut s, "M300 200 L400 200");
            quick_pen(&mut s);
            for (x, y) in [(100.0, 100.0), (200.0, 100.0), (200.0, 160.0)] {
                click(&mut s, x, y);
            }
            let undo = undo_steps(&s);
            press_in(&mut s, &[(at.x, at.y), (at.x + 4.0, at.y)], v);
            let drawn = s.doc().unwrap().selection.objects[0];
            assert_eq!((paths(&s).len(), stored_path(&s, drawn).closed), (left, left == 2), "at {at:?}, Smart Guides {smart_guides}");
            assert_eq!(undo_steps(&s), undo + 1);
        }
    }
}

/// While the button is down on a path end, nothing has changed yet, and the cursor and the preview go
/// on showing the join or the close. Escape then ends the drawing without it.
#[test]
fn a_press_on_an_end_waits_for_its_release() {
    for (at, cursor) in [(pt(300.0, 200.0), Cursor::PenJoin), (pt(100.0, 100.0), Cursor::PenClose)] {
        let mut s = session();
        unselected_path(&mut s, "M300 200 L400 200");
        quick_pen(&mut s);
        for (x, y) in [(100.0, 100.0), (200.0, 100.0), (200.0, 160.0)] {
            click(&mut s, x, y);
        }
        let (before, undo) = (paths(&s), undo_steps(&s));
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x + 1.0, at.y), view()).unwrap();
        assert_eq!((paths(&s), undo_steps(&s)), (before.clone(), undo), "{cursor:?}");
        assert_eq!(s.cursor(pt(at.x + 1.0, at.y), Mods::default(), view()), cursor);
        let ends_there = |o: &Overlay| matches!(o, Overlay::Path { path, .. } if path.segments().last().map(|seg| seg.eval(1.0)) == Some(at));
        assert!(s.overlays(view()).iter().any(ends_there), "the preview ends on {at:?}");
        key(&mut s, ToolKey::Escape);
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x + 1.0, at.y), view()).unwrap();
        assert_eq!((paths(&s), undo_steps(&s)), (before, undo), "{cursor:?}");
    }
}

/// The fill of the path being drawn can cover the other path's end: a click there still joins the
/// two, with the Quick Pen and with the Pen.
#[test]
fn a_path_whose_fill_covers_another_paths_end_joins_it() {
    for tool in ["quickPen", "pen"] {
        let mut s = session();
        unselected_path(&mut s, "M150 150 L400 300");
        s.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        s.select_tool(tool, view()).unwrap();
        for (x, y) in [(100.0, 100.0), (300.0, 100.0), (100.0, 300.0), (150.0, 150.0)] {
            click(&mut s, x, y);
        }
        let all = paths(&s);
        assert_eq!(all.len(), 1, "{tool}");
        let points: Vec<Point> = all[0].1.subpaths[0].anchors.iter().map(|a| a.p).collect();
        assert_eq!(points, [pt(100.0, 100.0), pt(300.0, 100.0), pt(100.0, 300.0), pt(150.0, 150.0), pt(400.0, 300.0)], "{tool}");
    }
}

/// The other end can be on another open subpath of the path being drawn.
#[test]
fn a_click_on_another_subpath_of_the_path_joins_it() {
    let mut s = session();
    let id = unselected_path(&mut s, "M100 100 L200 100 M300 200 L300 300");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    quick_pen(&mut s);
    click(&mut s, 200.0, 100.0);
    let undo = undo_steps(&s);
    click(&mut s, 300.0, 300.0);
    let all = paths(&s);
    assert_eq!((all.len(), all[0].1.subpaths.len()), (1, 1));
    let points: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(points, [pt(100.0, 100.0), pt(200.0, 100.0), pt(300.0, 300.0), pt(300.0, 200.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
}

/// A locked or hidden path is not joined: the click adds a point where it is, and drawing goes on.
/// The click is near enough to the path's end to join it, but too far for Snap to Point.
#[test]
fn a_locked_or_hidden_path_is_not_joined() {
    for command in ["object.lock", "object.hide"] {
        let mut s = session();
        let other = unselected_path(&mut s, "M300 200 L400 200");
        s.execute(command, &json!({"ids": [other.0]})).unwrap();
        quick_pen(&mut s);
        click(&mut s, 100.0, 100.0);
        assert_eq!(s.cursor(pt(303.0, 200.0), Mods::default(), view()), Cursor::PenDrawing, "{command}");
        click(&mut s, 303.0, 200.0);
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_eq!(stored_path(&s, drawn).anchors.last().unwrap().p, pt(303.0, 200.0), "{command}");
        assert_eq!(paths(&s).len(), 2, "{command}");
        assert!(s.tool_ends_on_escape(view()), "still drawing, {command}");
    }
}

/// Over an end of another open path the cursor shows the join and the preview ends on that end; over
/// the first point of the path being drawn it shows the close. A held piece shows neither.
#[test]
fn hovering_an_end_shows_what_the_click_joins() {
    let mut s = session();
    unselected_path(&mut s, "M300 200 L400 200");
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let preview_end = |s: &mut Session, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(PointerKind::Move, x, y), view()).unwrap();
        let shown = s.overlays(view());
        shown.iter().find_map(|o| match o {
            Overlay::Path { path, .. } => path.segments().last().map(|seg| seg.eval(1.0)),
            _ => None,
        })
    };
    assert_eq!(preview_end(&mut s, 302.0, 200.0), Some(pt(300.0, 200.0)));
    assert_eq!(s.cursor(pt(302.0, 200.0), Mods::default(), view()), Cursor::PenJoin);
    assert_eq!(preview_end(&mut s, 102.0, 101.0), Some(pt(100.0, 100.0)));
    assert_eq!(s.cursor(pt(102.0, 101.0), Mods::default(), view()), Cursor::PenClose);
    assert_eq!(preview_end(&mut s, 350.0, 200.0), Some(pt(350.0, 200.0)), "the middle of the other path");
    assert_eq!(s.cursor(pt(350.0, 200.0), Mods::default(), view()), Cursor::PenDrawing);
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 300.0), view()).unwrap();
    assert_eq!(s.cursor(pt(302.0, 200.0), Mods::default(), view()), Cursor::PenDrawing, "held");
}

/// `path.quickPen` with `connect` joins the path after its pieces, with a straight segment where
/// they end elsewhere, in one undo step. Bad params are refused and change nothing.
#[test]
fn path_quick_pen_connects_to_another_path() {
    let mut s = session();
    let a = unselected_path(&mut s, "M100 100 L200 100").0;
    let b = unselected_path(&mut s, "M300 200 L400 200").0;
    let closed = unselected_path(&mut s, "M500 400 L600 400 L600 500 Z").0;
    let locked = unselected_path(&mut s, "M500 100 L600 100").0;
    s.execute("object.lock", &json!({"ids": [locked]})).unwrap();
    let (before, undo) = (paths(&s), undo_steps(&s));
    let to_b = json!({"id": b, "end": "start"});
    for bad in [
        json!({"start": [0, 0], "connect": to_b}),
        json!({"id": a, "closed": true, "connect": to_b}),
        json!({"id": a, "connect": true}),
        json!({"id": a, "connect": {"end": "start"}}),
        json!({"id": a, "connect": {"id": b}}),
        json!({"id": a, "connect": {"id": b, "end": "middle"}}),
        json!({"id": a, "connect": {"id": b, "subpath": 1, "end": "start"}}),
        json!({"id": a, "connect": {"id": b, "subpath": -1, "end": "start"}}),
        json!({"id": a, "connect": {"id": a, "end": "start"}}),
        json!({"id": a, "connect": {"id": closed, "end": "start"}}),
        json!({"id": a, "connect": {"id": locked, "end": "start"}}),
        json!({"id": a, "connect": {"id": 999_999, "end": "start"}}),
    ] {
        assert!(s.execute("path.quickPen", &bad).is_err(), "{bad}");
        assert_eq!((paths(&s), undo_steps(&s)), (before.clone(), undo), "{bad}");
    }
    let r = s.execute("path.quickPen", &json!({"id": a, "pieces": [[200, 150]], "connect": {"id": b, "end": "end"}})).unwrap();
    assert_eq!(r["id"], json!(a));
    let points: Vec<Point> = stored_path(&s, NodeId(a)).anchors.iter().map(|a| a.p).collect();
    assert_eq!(points, [pt(100.0, 100.0), pt(200.0, 100.0), pt(200.0, 150.0), pt(400.0, 200.0), pt(300.0, 200.0)]);
    assert!(s.doc().unwrap().doc.node(NodeId(b)).is_none(), "nothing of it is left");
    assert_eq!(undo_steps(&s), undo + 1);
}

/// Where the pieces do not reach the other end, or the first point of a path being closed, the segment
/// between them is straight, whatever handles the two points had. Their handles on the other side stay.
#[test]
fn path_quick_pen_joins_and_closes_with_a_straight_segment() {
    let mut s = session();
    let a = unselected_path(&mut s, "M100 100 C100 50 150 150 200 100").0;
    let b = unselected_path(&mut s, "M300 200 C330 150 370 150 400 200").0;
    let set_handles = |s: &mut Session, id: u64, first_in: Point, last_out: Point| {
        s.edit("Handles", |d, _| {
            let NodeKind::Path { path, .. } = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("a path") };
            path.subpaths[0].anchors.first_mut().unwrap().h_in = first_in;
            path.subpaths[0].anchors.last_mut().unwrap().h_out = last_out;
            Ok(())
        })
        .unwrap();
    };
    set_handles(&mut s, a, pt(80.0, 160.0), pt(250.0, 50.0));
    set_handles(&mut s, b, pt(270.0, 250.0), pt(430.0, 250.0));

    s.execute("path.quickPen", &json!({"id": a, "closed": true})).unwrap();
    let closed = stored_path(&s, NodeId(a));
    let (first, last) = (closed.anchors.first().unwrap(), closed.anchors.last().unwrap());
    assert_eq!((closed.closed, first.h_in, first.h_out), (true, first.p, pt(100.0, 50.0)));
    assert_eq!((last.h_in, last.h_out), (pt(150.0, 150.0), last.p));
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("path.quickPen", &json!({"id": a, "connect": {"id": b, "end": "start"}})).unwrap();
    let joined = stored_path(&s, NodeId(a));
    let handles: Vec<_> = joined.anchors.iter().map(|a| (a.p, a.h_in, a.h_out)).collect();
    assert_eq!(
        handles,
        [
            (pt(100.0, 100.0), pt(80.0, 160.0), pt(100.0, 50.0)),
            (pt(200.0, 100.0), pt(150.0, 150.0), pt(200.0, 100.0)),
            (pt(300.0, 200.0), pt(300.0, 200.0), pt(330.0, 150.0)),
            (pt(400.0, 200.0), pt(370.0, 150.0), pt(430.0, 250.0)),
        ]
    );
}

/// A guide is not joined, by a click on its end or by `connect`. The click is near enough to the end
/// to join a path there, but too far for Snap to Point, which takes the ends of guides too.
#[test]
fn a_guide_is_not_joined() {
    let mut s = session();
    let guide = unselected_path(&mut s, "M300 200 L400 200");
    s.edit("Guide", |d, _| {
        let NodeKind::Path { guide, .. } = &mut d.node_mut(guide).unwrap().kind else { panic!("a path") };
        *guide = true;
        Ok(())
    })
    .unwrap();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 303.0, 200.0);
    let drawn = s.doc().unwrap().selection.objects[0];
    assert_eq!(stored_path(&s, drawn).anchors.last().unwrap().p, pt(303.0, 200.0));
    let (before, undo) = (paths(&s), undo_steps(&s));
    let p = json!({"id": drawn.0, "connect": {"id": guide.0, "end": "start"}});
    assert!(s.execute("path.quickPen", &p).unwrap_err().to_string().contains("is a guide"));
    assert_eq!((paths(&s), undo_steps(&s)), (before, undo));
}

/// The clipping path of a group is not joined, by a click on its end or by `connect`, also when it is a
/// member of a compound path or a group that clips. The join would remove it, and the group would clip to the
/// art in it.
#[test]
fn a_clipping_path_is_not_joined() {
    for holder in ["none", "compound", "group"] {
        let mut s = session();
        let clip = unselected_path(&mut s, "M300 200 L400 200");
        let art = unselected_path(&mut s, "M320 180 L380 220");
        s.edit("Clip", |d, _| {
            let layer = d.layers[0].id;
            let mut mask = d.remove(clip)?;
            if holder == "compound" {
                let look = mask.appearance.clone();
                let mut whole = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![mask], rule: Default::default() });
                whole.appearance = look;
                mask = std::sync::Arc::new(whole);
            } else if holder == "group" {
                mask = std::sync::Arc::new(Node::group(d.alloc_id(), vec![mask]));
            }
            std::sync::Arc::make_mut(&mut mask).set_clipping_path(true);
            let children = vec![mask, d.remove(art)?];
            let group = d.alloc_id();
            d.insert(Some(layer), 0, Node::new(group, NodeKind::Group { children, clip: true }))?;
            Ok(())
        })
        .unwrap();
        quick_pen(&mut s);
        click(&mut s, 100.0, 100.0);
        click(&mut s, 303.0, 200.0);
        let drawn = s.doc().unwrap().selection.objects[0];
        assert_eq!(stored_path(&s, drawn).anchors.last().unwrap().p, pt(303.0, 200.0), "holder: {holder}");
        let (before, undo) = (paths(&s), undo_steps(&s));
        let p = json!({"id": drawn.0, "connect": {"id": clip.0, "end": "start"}});
        assert!(s.execute("path.quickPen", &p).unwrap_err().to_string().contains("is a clipping path"));
        assert_eq!((paths(&s), undo_steps(&s)), (before, undo));
    }
}

/// With Smart Guides on, a click near another path's anchor puts the point on that anchor; with
/// them off, the point stays where the click was.
#[test]
fn a_point_snaps_to_a_smart_guide() {
    for (guides, want) in [(true, pt(300.0, 300.0)), (false, pt(302.0, 301.0))] {
        let mut s = session();
        s.execute("path.create", &json!({"d": "M250 380 L300 300 L500 450"})).unwrap();
        s.execute("select.set", &json!({"ids": []})).unwrap();
        quick_pen(&mut s);
        let v = ViewInfo { smart_guides: guides, ..Default::default() };
        press_in(&mut s, &[(100.0, 100.0)], v);
        press_in(&mut s, &[(302.0, 301.0)], v);
        let drawn = paths(&s).into_iter().find(|(_, p)| p.subpaths[0].anchors.first().is_some_and(|a| a.p == pt(100.0, 100.0))).unwrap();
        assert!(drawn.1.subpaths[0].anchors.last().unwrap().p.distance(want) < 1e-9, "{guides}");
    }
}

/// A point 100 pt from (200, 100) and 30.5° below the +x direction a path from (100, 100) ends in:
/// a continuous arc to it sweeps 61°.
fn arc_end_61() -> Point {
    let half = 30.5f64.to_radians();
    pt(200.0 + 100.0 * half.cos(), 100.0 + 100.0 * half.sin())
}

/// The protractor's 60° tick for the arc to [`arc_end_61`]: on the same circle, a 60° sweep.
fn tick_60() -> Point {
    let r = 50.0 / 30.5f64.to_radians().sin();
    pt(200.0 + r * 30f64.to_radians().cos(), 100.0 + r * 30f64.to_radians().sin())
}

/// A path from (100, 100) to (200, 100) drawn with Quick Pen, the action then a continuous arc.
fn continuous_arc_after_a_line(s: &mut Session, v: ViewInfo) {
    quick_pen(s);
    press_in(s, &[(100.0, 100.0)], v);
    press_in(s, &[(200.0, 100.0)], v);
    key(s, ToolKey::AltTap);
}

/// Whether the tool shows only the path's points and its length handles (a handle and the line to
/// it from the path's end): no hover preview, label or Smart Guide.
fn only_points(s: &mut Session, v: ViewInfo) -> bool {
    let o = s.overlays(v);
    let handles: Vec<Point> = o.iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(*p) } else { None }).collect();
    o.iter().all(|o| match o {
        Overlay::CurvePoint { .. } | Overlay::Handle { .. } => true,
        Overlay::Line { b, .. } => handles.contains(b),
        _ => false,
    })
}

/// The last point of the path the tool drew (any other path is a two-point line).
fn drawn_end(s: &Session) -> Point {
    let drawn = paths(s).into_iter().find(|(_, p)| p.subpaths[0].anchors.len() >= 3).unwrap();
    drawn.1.subpaths[0].anchors.last().unwrap().p
}

/// A continuous arc dragged to end 61° round goes onto the protractor's 60° tick with Smart Guides
/// on, also with Shift held, which does not constrain Quick Pen points; with them off it ends at
/// the pointer. A Smart Guide in reach (another path's anchor) wins over the tick, also with its
/// label hidden, and so do Snap to Grid and Snap to Pixel.
#[test]
fn a_continuous_arc_end_snaps_to_the_protractor() {
    let at = arc_end_61();
    let anchor = pt(at.x + 0.2, at.y + 0.15);
    let fresh = session();
    let g = &fresh.doc().unwrap().doc.grid;
    let step = g.spacing / g.subdivisions.max(1) as f64;
    let on_grid = pt((at.x / step).round() * step, (at.y / step).round() * step);
    let on_pixel = pt(at.x.round(), at.y.round());
    let shift = Mods { shift: true, ..Default::default() };
    // (Smart Guides, the other path, Snap to Grid, Snap to Pixel, Anchor/Path Labels, mods, where
    // the end goes, the pointer)
    let cases = [
        (true, false, false, false, true, Mods::default(), tick_60(), at),
        (true, false, false, false, true, shift, tick_60(), at),
        (false, false, false, false, true, Mods::default(), at, at),
        (true, true, false, false, true, Mods::default(), anchor, at),
        (true, false, true, false, true, Mods::default(), on_grid, on_grid),
        (true, false, false, true, true, Mods::default(), on_pixel, on_pixel),
        // Exactly on the anchor, which shows no guide with the labels off.
        (true, true, false, false, false, Mods::default(), anchor, anchor),
    ];
    for (guides, other, grid, pixel, labels, m, want, pointer) in cases {
        let mut s = session();
        s.prefs.anchor_path_labels = labels;
        if other {
            s.execute("shape.line", &json!({"x1": anchor.x, "y1": anchor.y, "x2": 600, "y2": anchor.y})).unwrap();
            s.execute("select.set", &json!({"ids": []})).unwrap();
        }
        let v = ViewInfo { smart_guides: guides, snap_to_grid: grid, snap_to_pixel: pixel, ..Default::default() };
        continuous_arc_after_a_line(&mut s, v);
        press_with(&mut s, &[(280.0, 140.0), (pointer.x, pointer.y)], v, m);
        let end = drawn_end(&s);
        assert!(end.distance(want) < 1e-6, "{guides} {other} {grid} {pixel} {labels} {m:?}: {end:?}");
    }
}

/// With Smart Guides on, a click without a drag puts a continuous arc's end on the protractor's
/// tick; after Alt switches to a sharp-corner arc, a click at the same place puts the end at the
/// pointer.
#[test]
fn a_click_puts_a_continuous_arc_end_on_a_tick() {
    let at = arc_end_61();
    let v = ViewInfo::default();
    for (taps, want) in [(0, tick_60()), (1, at)] {
        let mut s = session();
        continuous_arc_after_a_line(&mut s, v);
        for _ in 0..taps {
            key(&mut s, ToolKey::AltTap);
        }
        press_in(&mut s, &[(at.x, at.y)], v);
        let end = drawn_end(&s);
        assert!(end.distance(want) < 1e-6, "{taps}: {end:?}");
    }
}

/// Alt tapped during a press moves the end of the piece for the new action at once, with no
/// further drag: a continuous arc's end on the 60° tick goes to the pointer once the piece is a
/// sharp-corner arc, after a drag and after a press that has not dragged, and a line's end at the
/// pointer goes onto the tick once the piece is a continuous arc.
#[test]
fn an_alt_tap_during_a_press_moves_the_end_for_the_new_action() {
    let at = arc_end_61();
    let v = ViewInfo::default();
    // (drag first, Alt taps before the press, the end before Alt, the end after it)
    for (drag, taps, before, after) in [(true, 0, tick_60(), at), (false, 0, tick_60(), at), (true, 2, at, tick_60())] {
        let mut s = session();
        continuous_arc_after_a_line(&mut s, v);
        for _ in 0..taps {
            key(&mut s, ToolKey::AltTap);
        }
        let first = if drag { (280.0, 140.0) } else { (at.x, at.y) };
        s.pointer(&PointerEvent::new(PointerKind::Down, first.0, first.1), v).unwrap();
        if drag {
            s.pointer(&PointerEvent::new(PointerKind::Drag, at.x, at.y), v).unwrap();
        }
        assert!(drawn_end(&s).distance(before) < 1e-6, "{drag} {taps}: {:?}", drawn_end(&s));
        s.tool_key(ToolKey::AltTap, Mods::default(), v).unwrap();
        assert!(drawn_end(&s).distance(after) < 1e-6, "{drag} {taps} after Alt: {:?}", drawn_end(&s));
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
        assert!(drawn_end(&s).distance(after) < 1e-6, "{drag} {taps} placed: {:?}", drawn_end(&s));
    }
}

/// After a click puts a continuous arc's end on a tick away from the pointer, no preview runs from
/// the placed end back to where the pointer was; the next move shows the preview again.
#[test]
fn a_click_on_a_tick_leaves_no_preview_back_to_the_pointer() {
    let at = arc_end_61();
    let v = ViewInfo::default();
    let mut s = session();
    continuous_arc_after_a_line(&mut s, v);
    s.pointer(&PointerEvent::new(PointerKind::Move, at.x, at.y), v).unwrap();
    press_in(&mut s, &[(at.x, at.y)], v);
    assert!(drawn_end(&s).distance(tick_60()) < 1e-6);
    let label = |s: &mut Session| s.overlays(v).iter().any(|o| matches!(o, Overlay::Measure { .. }));
    assert!(!label(&mut s), "no distance label back to the pointer");
    s.pointer(&PointerEvent::new(PointerKind::Move, 400.0, 300.0), v).unwrap();
    assert!(label(&mut s));
}

/// Hovering near a tick as a continuous arc puts the distance label beside the tick; after Alt
/// switches the action, the same hover puts it beside the pointer.
#[test]
fn a_hover_snaps_to_a_tick_only_for_a_continuous_arc() {
    let at = arc_end_61();
    let tick = tick_60();
    let v = ViewInfo::default();
    let mut s = session();
    continuous_arc_after_a_line(&mut s, v);
    s.pointer(&PointerEvent::new(PointerKind::Move, at.x, at.y), v).unwrap();
    let label = |s: &mut Session| {
        s.overlays(v).iter().find_map(|o| match o {
            Overlay::Measure { p, .. } => Some(*p),
            _ => None,
        })
    };
    let off = label(&mut s).unwrap() - tick;
    assert!(off.x > 0.0 && (off.x - off.y).abs() < 1e-9, "the label sits diagonally off the tick: {off:?}");
    for _ in 0..2 {
        key(&mut s, ToolKey::AltTap);
        assert!((label(&mut s).unwrap() - off).distance(at) < 1e-9, "{:?}", s.tool_options()["action"]);
    }
}

/// A hover made with Smart Guides off shows nothing once they are turned on under the still
/// pointer, so it shows no tick that a click would not use (another path's anchor under the
/// pointer takes the click). The next move shows the hover again, its label beside the anchor;
/// once Smart Guides are turned off again, its guides are hidden with it, also after a click.
#[test]
fn a_hover_shows_nothing_after_smart_guides_change() {
    let at = arc_end_61();
    let off = ViewInfo { smart_guides: false, ..Default::default() };
    let on = ViewInfo::default();
    let mut s = session();
    s.execute("shape.line", &json!({"x1": at.x, "y1": at.y, "x2": 600, "y2": at.y})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    continuous_arc_after_a_line(&mut s, off);
    s.pointer(&PointerEvent::new(PointerKind::Move, at.x, at.y), off).unwrap();
    let label = |s: &mut Session, v: ViewInfo| {
        s.overlays(v).iter().find_map(|o| match o {
            Overlay::Measure { p, .. } => Some(*p),
            _ => None,
        })
    };
    assert!(label(&mut s, off).is_some());
    assert_eq!(label(&mut s, on), None, "the hover from before the change shows nothing");
    s.pointer(&PointerEvent::new(PointerKind::Move, at.x, at.y), on).unwrap();
    let off_anchor = label(&mut s, on).unwrap() - at;
    assert!(off_anchor.x > 0.0 && (off_anchor.x - off_anchor.y).abs() < 1e-9, "the label sits diagonally off the anchor: {off_anchor:?}");
    assert!(!only_points(&mut s, on));
    assert!(only_points(&mut s, off), "only the path's points and length handles show");
    // A click before the pointer moves does not bring the stale hover back.
    press_in(&mut s, &[(400.0, 300.0)], off);
    assert_eq!(label(&mut s, off), None, "no label for the stale hover after the click");
}

/// While the pointer hovers, the tool asks the canvas to hover it again when the view, the document
/// or the selection changes under a still pointer, so the snapped point follows the art; a press
/// stops it until the next move.
#[test]
fn a_hover_is_hovered_again_when_the_art_changes() {
    let mut s = session();
    continuous_arc_after_a_line(&mut s, view());
    assert!(!s.tool_wants_rehover());
    s.pointer(&PointerEvent::new(PointerKind::Move, 280.0, 180.0), view()).unwrap();
    assert!(s.tool_wants_rehover());
    s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 180.0), view()).unwrap();
    assert!(!s.tool_wants_rehover());
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 180.0), view()).unwrap();
    assert!(!s.tool_wants_rehover());
}

/// A hover on the path's last point, which another path's anchor shares, shows that anchor's Smart
/// Guide; after Smart Guides are turned off, a click there adds nothing and the guide stays hidden
/// while the button is held and after it is let go.
#[test]
fn a_click_that_adds_nothing_keeps_a_stale_hover_hidden() {
    let off = ViewInfo { smart_guides: false, ..Default::default() };
    let on = ViewInfo::default();
    let mut s = session();
    s.execute("shape.line", &json!({"x1": 200, "y1": 100, "x2": 200, "y2": 400})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    continuous_arc_after_a_line(&mut s, on);
    s.pointer(&PointerEvent::new(PointerKind::Move, 200.0, 100.0), on).unwrap();
    assert!(!only_points(&mut s, on), "the anchor's guide shows");
    assert!(only_points(&mut s, off));
    let steps = undo_steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), off).unwrap();
    assert!(only_points(&mut s, off), "the guide stays hidden while the button is held");
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 100.0), off).unwrap();
    assert_eq!(undo_steps(&s), steps, "the click adds nothing");
    assert!(only_points(&mut s, off), "the guide stays hidden");
}

/// While a press drags an arc, the tool shows its protractor; while it drags a line, it shows none.
#[test]
fn an_arc_drag_shows_the_protractor() {
    let mut s = session();
    quick_pen(&mut s);
    let protractors = |s: &mut Session| s.overlays(view()).iter().filter(|o| matches!(o, Overlay::Path { .. })).count();
    for (action, shown) in [("line", 0), ("continuousArc", 1), ("sharpArc", 1)] {
        key(&mut s, ToolKey::Escape);
        // With the last path selected, a press on its anchors would edit it instead of drawing.
        s.execute("select.set", &json!({"ids": []})).unwrap();
        s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "line"})).unwrap();
        click(&mut s, 100.0, 100.0);
        click(&mut s, 200.0, 100.0);
        s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": action})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 150.0), view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 180.0), view()).unwrap();
        assert_eq!(protractors(&mut s), shown, "{action}");
        s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 180.0), view()).unwrap();
    }
}

/// While hovering, the piece the next click adds shows its protractor beside the rubber band, and
/// neither shows with the Pen tool's rubber band preference off; a line has no protractor. (Smart
/// Guides are off, so no guide paths show.)
#[test]
fn a_hovered_arc_shows_the_protractor_with_the_rubber_band() {
    for (rubber_band, action, paths) in [(true, "continuousArc", 2), (true, "line", 1), (false, "continuousArc", 0)] {
        let mut s = session();
        s.prefs.pen_rubber_band = rubber_band;
        quick_pen(&mut s);
        click(&mut s, 100.0, 100.0);
        click(&mut s, 200.0, 100.0);
        s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": action})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Move, 280.0, 180.0), view()).unwrap();
        let shown = s.overlays(view()).iter().filter(|o| matches!(o, Overlay::Path { .. })).count();
        assert_eq!(shown, paths, "{rubber_band} {action}");
    }
}

/// The two arms of a cross centered on `c` among the overlays.
fn crosses_at(o: &[Overlay], c: Point) -> usize {
    o.iter().filter(|o| matches!(o, Overlay::Line { a, b, .. } if a.midpoint(*b).distance(c) < 1e-9)).count()
}

/// While a half circle from (200, 100) to (300, 100) is dragged, or is the piece the next click
/// adds, the tool shows a cross at its center, (250, 100); while a line is dragged, it shows none.
#[test]
fn an_arc_shows_a_cross_at_its_center() {
    let mut s = session();
    quick_pen(&mut s);
    let center = pt(250.0, 100.0);
    for (action, arms) in [("line", 0), ("sharpArc", 2)] {
        key(&mut s, ToolKey::Escape);
        s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "line"})).unwrap();
        click(&mut s, 100.0, 100.0);
        click(&mut s, 200.0, 100.0);
        s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": action})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Move, 300.0, 100.0), view()).unwrap();
        assert_eq!(crosses_at(&s.overlays(view()), center), arms, "hovering, {action}");
        s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 150.0), view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 300.0, 100.0), view()).unwrap();
        assert_eq!(crosses_at(&s.overlays(view()), center), arms, "dragging, {action}");
        s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 100.0), view()).unwrap();
    }
}

/// With Measurement Labels on, hovering after the path's last point shows the distance label
/// beside the pointer; with them off, no label shows.
#[test]
fn hovering_shows_the_distance_label() {
    for labels in [true, false] {
        let mut s = session();
        s.prefs.measurement_labels = labels;
        quick_pen(&mut s);
        click(&mut s, 100.0, 100.0);
        click(&mut s, 200.0, 100.0);
        s.pointer(&PointerEvent::new(PointerKind::Move, 300.0, 200.0), view()).unwrap();
        let o = s.overlays(view());
        let label = o.iter().find_map(|o| match o {
            Overlay::Measure { p, .. } => Some(*p),
            _ => None,
        });
        assert_eq!(label.is_some(), labels);
        if let Some(p) = label {
            assert!(p.x > 300.0 && p.y > 200.0, "beside the pointer: {p:?}");
        }
    }
}

/// `path.quickPen` makes a new path with the current paint, or a black stroke without any.
#[test]
fn path_quick_pen_makes_a_stroked_path() {
    let mut s = session();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    let r = s
        .execute(
            "path.quickPen",
            &json!({"start": [0, 0], "pieces": [{"x": 100, "y": 0}, {"x": 100, "y": 100, "action": "sharpArc", "turn": 90, "flip": true}]}),
        )
        .unwrap();
    let id = r["id"].as_u64().unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
    assert!(!n.appearance.stroke_paint().is_none(), "a black stroke");
    assert_eq!(n.path_data().unwrap().subpaths[0].anchors.len(), 3);
}

/// Bad params are refused and change nothing.
#[test]
fn path_quick_pen_refuses_bad_params() {
    let mut s = session();
    let r = s.execute("path.quickPen", &json!({"start": [0, 0], "pieces": [{"x": 100, "y": 0}]})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let before = paths(&s);
    let bad: [Value; 11] = [
        json!({}),
        json!({"pieces": []}),
        json!({"start": [0, 0], "pieces": [{"x": 1, "y": 1, "action": "arc"}]}),
        json!({"start": [0, 0], "pieces": [{"x": 1, "y": 1, "action": "sharpArc", "turn": 0}]}),
        json!({"start": [0, 0], "pieces": [{"x": 1, "y": 1, "turn": 360}]}),
        json!({"start": [0, 0], "pieces": [{"x": "1", "y": 1}]}),
        json!({"start": [0, 0], "pieces": [{"x": 1, "y": 1, "flip": "yes"}]}),
        json!({"start": [0, 0], "keep": 1}),
        json!({"id": id, "keep": 0}),
        json!({"id": id, "keep": 3}),
        json!({"id": id, "start": [0, 0]}),
    ];
    for p in bad {
        assert!(s.execute("path.quickPen", &p).is_err(), "{p}");
    }
    assert!(s.execute("path.quickPen", &json!({"start": [0, 0], "pieces": vec![json!({"x": 1, "y": 1}); 10_001]})).is_err());
    s.execute("path.quickPen", &json!({"id": id, "closed": true})).unwrap();
    assert!(s.execute("path.quickPen", &json!({"id": id, "pieces": [{"x": 5, "y": 5}]})).is_err(), "closed");
    assert_eq!(paths(&s).len(), before.len());
}

/// The handle beyond the end of the path being drawn makes its last line longer, as one undo step,
/// and the next click goes on from the new end.
#[test]
fn dragging_the_end_handle_lengthens_the_last_line() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let undo = undo_steps(&s);
    // The handle stands 20 screen points beyond the end, along the line.
    press(&mut s, &[(220.0, 100.0), (250.0, 130.0), (280.0, 140.0)]);
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(260.0, 100.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
    click(&mut s, 260.0, 200.0);
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(260.0, 100.0), pt(260.0, 200.0)], "the drawing went on");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(200.0, 100.0));
}

/// Dragged by its end handle, the last sharp-corner arc goes on around its circle and stays the
/// last piece, so C still flips it and `[` `]` still change its size.
#[test]
fn a_dragged_last_arc_still_flips() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 300.0, 300.0);
    let undo = undo_steps(&s);
    // The half circle over (200, 300) ends heading down, so its end handle is 20 points below. The
    // handle turned a quarter around the center, to (180, 400), takes the end to (200, 400).
    press(&mut s, &[(300.0, 320.0), (260.0, 400.0), (180.0, 400.0)]);
    let sp = only_path(&s);
    assert!(sp.anchors.last().unwrap().p.distance(pt(200.0, 400.0)) < 1e-6, "three quarters around: {:?}", sp.anchors.last());
    assert_eq!(sp.anchors.len(), 4);
    assert_eq!(undo_steps(&s), undo + 1);
    assert!(s.tool_claims_key(ToolKey::Letter('c'), view()));
    key(&mut s, ToolKey::Letter('c'));
    let flipped = only_path(&s);
    assert_ne!(flipped, sp);
    assert!(flipped.anchors.last().unwrap().p.distance(pt(200.0, 400.0)) < 1e-6);
    assert_eq!(undo_steps(&s), undo + 2);
    // `]` makes the dragged arc 15° larger: it keeps its ends and gains its own undo step.
    key(&mut s, ToolKey::BracketRight);
    let larger = only_path(&s);
    assert_ne!(larger, flipped);
    assert!(larger.anchors.last().unwrap().p.distance(pt(200.0, 400.0)) < 1e-6);
    assert_eq!(undo_steps(&s), undo + 3);
}

/// `]` with no arc to change sets the turn of the next one. A batch that makes a document, which starts the tool
/// afresh, and then fails keeps that turn.
#[test]
fn a_failed_batch_keeps_the_turn_a_key_set() {
    let mut s = session();
    quick_pen(&mut s);
    key(&mut s, ToolKey::BracketRight);
    assert_eq!(s.tool_options()["turn"], json!(195.0));
    let steps = json!([
        {"command": "file.new", "params": {"width": 100, "height": 100}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert_eq!(s.tool_options()["turn"], json!(195.0));
}

/// Dragged back past its start, the last sharp-corner arc stops at 1°.
#[test]
fn a_dragged_last_arc_keeps_at_least_one_degree() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 300.0, 300.0);
    // The half circle about (200, 300) runs over the top from (100, 300) to (300, 300); its end
    // handle is 20 points below the end. The pointer goes back around the circle from there, past
    // the start of the arc.
    let (c, r) = (pt(200.0, 300.0), (100.0f64 * 100.0 + 20.0 * 20.0).sqrt());
    let a0 = 20.0f64.atan2(100.0);
    let mut pts = vec![(300.0, 320.0)];
    for d in [45.0f64, 90.0, 135.0, 175.0, 185.0] {
        let a = a0 - d.to_radians();
        pts.push((c.x + r * a.cos(), c.y + r * a.sin()));
    }
    press(&mut s, &pts);
    let sp = only_path(&s);
    let one = 181f64.to_radians();
    let end = pt(200.0 + 100.0 * one.cos(), 300.0 + 100.0 * one.sin());
    assert!(sp.anchors.last().unwrap().p.distance(end) < 1e-6, "{:?}", sp.anchors.last());
    assert_eq!(sp.anchors.first().unwrap().p, pt(100.0, 300.0));
}

/// When the last arc goes on around the circle of the arc before it, its end handle still changes
/// the last arc alone, which C then still flips.
#[test]
fn the_end_handle_changes_the_last_arc_on_a_shared_circle() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 300.0, 300.0);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "turn", "value": 90})).unwrap();
    // A quarter more around the circle about (200, 300), ending heading left.
    click(&mut s, 200.0, 400.0);
    let r = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let to = pt(200.0 - r, 300.0 + r);
    // The handle at (180, 400) turned 45° more around the center takes the end there with it.
    let (sin, cos) = std::f64::consts::FRAC_PI_4.sin_cos();
    let (hx, hy) = (-20.0, 100.0);
    let pointer = (200.0 + hx * cos - hy * sin, 300.0 + hx * sin + hy * cos);
    press(&mut s, &[(180.0, 400.0), (170.0, 400.0), pointer]);
    let sp = only_path(&s);
    assert!(sp.anchors.last().unwrap().p.distance(to) < 1e-6, "135° from (300, 300): {:?}", sp.anchors.last());
    assert!(sp.anchors.get(2).unwrap().p.distance(pt(300.0, 300.0)) < 1e-9, "the first arc stays");
    assert!(s.tool_claims_key(ToolKey::Letter('c'), view()));
}

/// Once another path is selected while one was being drawn, the selected path shows its handles.
#[test]
fn another_selected_path_shows_its_handles() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let r = s.execute("shape.line", &json!({"x1": 300, "y1": 300, "x2": 400, "y2": 300})).unwrap();
    s.execute("select.set", &json!({"ids": [r["id"]]})).unwrap();
    let handle =
        |s: &mut Session| s.overlays(view()).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Handle { p, .. } if *p == pt(420.0, 300.0)));
    assert!(handle(&mut s));
    assert_eq!(s.cursor(pt(420.0, 300.0), Mods::default(), view()), vectorcraft_tools::Cursor::Move);
}

/// A selected path that is not being drawn shows its handles: the one before its start makes the
/// first arc shorter around its circle. Escape during a drag takes the drag back.
#[test]
fn the_start_handle_of_a_selected_path_shortens_its_arc() {
    let mut s = session();
    let r = s
        .execute("path.quickPen", &json!({"start": [100, 100], "pieces": [{"x": 200, "y": 100, "action": "sharpArc"}, {"x": 300, "y": 100}]}))
        .unwrap();
    s.execute("select.set", &json!({"ids": [r["id"]]})).unwrap();
    quick_pen(&mut s);
    let undo = undo_steps(&s);
    let before = only_path(&s);
    // The half circle leaves (100, 100) heading up, so its start handle is 20 points below.
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 120.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 70.0), v).unwrap();
    assert_ne!(only_path(&s), before, "previewed");
    key(&mut s, ToolKey::Escape);
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 70.0), v).unwrap();
    assert_eq!(only_path(&s), before, "taken back");
    assert_eq!(undo_steps(&s), undo);
    // The handle turned a quarter around the center, to (130, 50), takes the start to the top of
    // the circle: the arc is a quarter from there to (200, 100).
    press(&mut s, &[(100.0, 120.0), (130.0, 50.0)]);
    let sp = only_path(&s);
    assert!(sp.anchors.first().unwrap().p.distance(pt(150.0, 50.0)) < 1e-6, "{:?}", sp.anchors.first());
    assert_eq!(sp.anchors.len(), 3);
    assert_eq!(undo_steps(&s), undo + 1);
}

/// A click on a length handle that does not drag is an ordinary click: while drawing it adds a
/// point there, and with no path being drawn it starts a new path.
#[test]
fn a_click_on_a_handle_adds_a_point() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let undo = undo_steps(&s);
    click(&mut s, 220.0, 100.0);
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(200.0, 100.0), pt(220.0, 100.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
    // After Escape the path stays selected with its handles; a click on one starts a new path.
    key(&mut s, ToolKey::Escape);
    assert_eq!(s.cursor(pt(240.0, 100.0), Mods::default(), view()), vectorcraft_tools::Cursor::Move);
    click(&mut s, 240.0, 100.0);
    assert_eq!(paths(&s).len(), 2);
}

/// During a length drag the tool shows the handle and no preview of a next piece to where the
/// pointer was before the press.
#[test]
fn a_length_drag_shows_no_next_piece() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Move, 220.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 100.0), v).unwrap();
    let o = s.overlays(v);
    assert!(o.iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Handle { .. })));
    assert!(!o.iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Path { .. } | vectorcraft_tools::Overlay::Measure { .. })), "{o:?}");
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 100.0), v).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(260.0, 100.0));
}

/// A press on a length handle clears the Smart Guides of the hover before it, so none show during
/// the drag.
#[test]
fn a_length_drag_shows_no_smart_guide() {
    let mut s = session();
    s.execute("shape.line", &json!({"x1": 220, "y1": 100, "x2": 220, "y2": 300})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let on = ViewInfo { smart_guides: true, ..Default::default() };
    // The end handle stands on the other line's anchor, so the hover there shows its guide.
    s.pointer(&PointerEvent::new(PointerKind::Move, 220.0, 100.0), on).unwrap();
    assert!(!only_points(&mut s, on), "the anchor's guide shows");
    s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 100.0), on).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 140.0), on).unwrap();
    assert!(only_points(&mut s, on), "no guide during the drag: {:?}", s.overlays(on));
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 140.0), on).unwrap();
    let drawn = paths(&s).into_iter().find(|(_, p)| p.subpaths[0].anchors.first().is_some_and(|a| a.p == pt(100.0, 100.0))).unwrap();
    assert_eq!(drawn.1.subpaths[0].anchors.last().unwrap().p, pt(260.0, 100.0));
}

/// A length drag that would take the path past the canvas leaves it where the drag last put it,
/// and the drawing goes on from there.
#[test]
fn a_length_drag_stays_on_the_canvas() {
    let mut s = session();
    quick_pen(&mut s);
    let x = vectorcraft_doc::MAX_COORD - 1000.0;
    click(&mut s, x, 100.0);
    click(&mut s, x + 500.0, 100.0);
    let undo = undo_steps(&s);
    let before = only_path(&s);
    // The end handle is at x + 520; a drag to x + 2000 would put the end at x + 1980, past the canvas.
    press(&mut s, &[(x + 520.0, 100.0), (x + 2000.0, 100.0)]);
    assert_eq!(only_path(&s), before);
    assert_eq!(undo_steps(&s), undo);
    press(&mut s, &[(x + 520.0, 100.0), (x + 820.0, 100.0)]);
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(x + 800.0, 100.0));
    assert_eq!(undo_steps(&s), undo + 1);
    click(&mut s, x + 800.0, 200.0);
    assert_eq!(only_path(&s).anchors.len(), 3, "the drawing went on");
}

/// A length drag across a line, or out along it and back, leaves its length as it was: it changes
/// nothing and records no undo step, on the path being drawn and on a selected path.
#[test]
fn a_length_drag_that_keeps_the_length_records_no_undo_step() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let undo = undo_steps(&s);
    let before = only_path(&s);
    // The end handle is at (220, 100); the first drag goes straight down from it, the second out
    // along the line and back.
    for drag in [[(220.0, 100.0), (220.0, 160.0), (220.0, 160.0)], [(220.0, 100.0), (260.0, 100.0), (220.0, 100.0)]] {
        press(&mut s, &drag);
        assert_eq!(only_path(&s), before, "{drag:?}");
        assert_eq!(undo_steps(&s), undo, "{drag:?}");
    }
    key(&mut s, ToolKey::Escape);
    let undo = undo_steps(&s);
    for drag in [[(220.0, 100.0), (220.0, 160.0), (220.0, 160.0)], [(220.0, 100.0), (260.0, 100.0), (220.0, 100.0)]] {
        press(&mut s, &drag);
        assert_eq!(only_path(&s), before, "{drag:?}");
        assert_eq!(undo_steps(&s), undo, "{drag:?}");
    }
}

/// The paths of a selected compound path show length handles, also after a drag selected the
/// compound again.
#[test]
fn a_compound_path_shows_the_length_handles_of_its_paths() {
    let mut s = session();
    let a = s.execute("path.quickPen", &json!({"start": [100, 100], "pieces": [{"x": 200, "y": 100}]})).unwrap();
    let b = s.execute("path.quickPen", &json!({"start": [100, 300], "pieces": [{"x": 200, "y": 300}]})).unwrap();
    s.execute("select.set", &json!({"ids": [a["id"], b["id"]]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    quick_pen(&mut s);
    press(&mut s, &[(220.0, 100.0), (250.0, 100.0), (280.0, 100.0)]);
    press(&mut s, &[(220.0, 300.0), (250.0, 300.0), (270.0, 300.0)]);
    let mut ends: Vec<Point> = paths(&s).iter().filter_map(|(_, pd)| pd.subpaths[0].anchors.last().map(|a| a.p)).collect();
    ends.sort_by(|p, q| p.y.total_cmp(&q.y));
    assert_eq!(ends, [pt(260.0, 100.0), pt(250.0, 300.0)]);
}

/// An edit made outside the tool during a length press ends the press: a later drag does not
/// preview from the path as the press found it, and so does not undo the edit.
#[test]
fn an_outside_edit_during_a_length_press_is_kept() {
    // The edit comes before the first drag event, or after the drag began.
    for began in [false, true] {
        let mut s = session();
        quick_pen(&mut s);
        click(&mut s, 100.0, 100.0);
        click(&mut s, 200.0, 100.0);
        let v = view();
        let id = paths(&s)[0].0.0;
        s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 100.0), v).unwrap();
        if began {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 100.0), v).unwrap();
        }
        s.execute("path.quickPenLength", &json!({"id": id, "length": 40})).unwrap();
        let edited = only_path(&s);
        s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 100.0), v).unwrap();
        assert_eq!(only_path(&s), edited, "began: {began}");
    }
    // Escape after the edit takes the drag back without taking the edit back.
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let v = view();
    let id = paths(&s)[0].0.0;
    s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 100.0), v).unwrap();
    s.execute("path.quickPenLength", &json!({"id": id, "length": 40})).unwrap();
    let edited = only_path(&s);
    key(&mut s, ToolKey::Escape);
    s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 100.0), v).unwrap();
    assert_eq!(only_path(&s), edited, "escape");
}

/// C and `[` `]` wait for a length drag to end: they neither add an undo step of their own nor
/// change the arc the drag is changing.
#[test]
fn piece_keys_do_nothing_during_a_length_drag() {
    let mut s = session();
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 100.0, 300.0);
    click(&mut s, 300.0, 300.0);
    let undo = undo_steps(&s);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 320.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 260.0, 400.0), v).unwrap();
    let during = only_path(&s);
    for k in [ToolKey::Letter('c'), ToolKey::BracketRight, ToolKey::BracketLeft] {
        assert!(s.tool_claims_key(k, view()), "{k:?} stays with the tool");
        key(&mut s, k);
        assert_eq!(only_path(&s), during, "{k:?}");
    }
    s.pointer(&PointerEvent::new(PointerKind::Drag, 180.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 400.0), v).unwrap();
    assert_eq!(undo_steps(&s), undo + 1);
    assert!(only_path(&s).anchors.last().unwrap().p.distance(pt(200.0, 400.0)) < 1e-6);
}

/// Choosing Quick Pen again during a length drag leaves the drawing alone: the drag goes on, ends
/// where the pointer is let go, and the next click goes on drawing the same path.
#[test]
fn choosing_the_tool_again_during_a_length_drag_keeps_the_drawing() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 130.0), v).unwrap();
    quick_pen(&mut s);
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 140.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 140.0), v).unwrap();
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(100.0, 100.0), pt(260.0, 100.0)]);
    click(&mut s, 260.0, 200.0);
    assert_eq!(paths(&s).len(), 1, "the drawing went on");
    assert_eq!(only_path(&s).anchors.len(), 3);
}

/// A length drag ends where the pointer is let go, also when no drag event came after the press.
#[test]
fn a_length_drag_ends_at_the_release_point() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    let undo = undo_steps(&s);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 100.0), v).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(260.0, 100.0));
    assert_eq!(undo_steps(&s), undo + 1);
    // A press let go away from the handle without a drag event drags too.
    s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 320.0, 100.0), v).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(300.0, 100.0));
    assert_eq!(only_path(&s).anchors.len(), 2);
    assert_eq!(undo_steps(&s), undo + 2);
}

/// `path.quickPenLength` refuses a result past the canvas, not only one past the input limit.
#[test]
fn path_quick_pen_length_stays_on_the_canvas() {
    let mut s = session();
    let x = vectorcraft_doc::MAX_COORD - 500_000.0;
    let r = s.execute("path.quickPen", &json!({"start": [x, 0], "pieces": [{"x": x + 10.0, "y": 0}]})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let before = only_path(&s);
    let undo = undo_steps(&s);
    let e = s.execute("path.quickPenLength", &json!({"id": id, "length": 1_000_000})).unwrap_err().to_string();
    assert!(e.contains("would exceed the canvas"), "{e}");
    assert_eq!(only_path(&s), before);
    assert_eq!(undo_steps(&s), undo);
    s.execute("path.quickPenLength", &json!({"id": id, "length": 400_000})).unwrap();
    assert_eq!(only_path(&s).anchors.last().unwrap().p, pt(x + 400_000.0, 0.0));
}

/// Dragged by the start handle while the path is being drawn, the first line changes and the last
/// sharp-corner arc stays the last piece, so C still flips it.
#[test]
fn the_start_handle_keeps_the_last_arc_a_piece() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 300.0);
    click(&mut s, 200.0, 300.0);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 400.0, 300.0);
    assert!(s.tool_claims_key(ToolKey::Letter('c'), view()));
    let undo = undo_steps(&s);
    // The line leaves (100, 300) heading left, seen from the start, so its handle is 20 points left.
    press(&mut s, &[(80.0, 300.0), (60.0, 300.0), (50.0, 300.0)]);
    let sp = only_path(&s);
    assert_eq!(sp.anchors.first().unwrap().p, pt(70.0, 300.0));
    assert_eq!(undo_steps(&s), undo + 1);
    assert!(s.tool_claims_key(ToolKey::Letter('c'), view()), "the last arc is still a piece");
    key(&mut s, ToolKey::Letter('c'));
    let flipped = only_path(&s);
    assert_ne!(flipped, sp);
    assert_eq!(flipped.anchors.first().unwrap().p, pt(70.0, 300.0));
    assert!(flipped.anchors.last().unwrap().p.distance(pt(400.0, 300.0)) < 1e-9);
}

/// `path.quickPenLength` sets the length of a line or an arc at either end; the same length
/// changes nothing and records no undo step; bad params are refused.
#[test]
fn path_quick_pen_length_sets_an_end() {
    let mut s = session();
    let r = s.execute("path.quickPen", &json!({"start": [0, 0], "pieces": [{"x": 100, "y": 0}, {"x": 200, "y": 0, "action": "sharpArc"}]})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let r = s.execute("path.quickPenLength", &json!({"id": id, "end": "start", "length": 40})).unwrap();
    assert_eq!((r["kind"].as_str(), r["length"].as_f64()), (Some("line"), Some(40.0)));
    assert_eq!(only_path(&s).anchors.first().unwrap().p, pt(60.0, 0.0));
    let undo = undo_steps(&s);
    let r = s.execute("path.quickPenLength", &json!({"id": id, "length": std::f64::consts::PI * 50.0})).unwrap();
    assert_eq!(r["kind"], "arc");
    assert_eq!(undo_steps(&s), undo, "unchanged");
    s.execute("path.quickPenLength", &json!({"id": id, "length": std::f64::consts::PI * 25.0})).unwrap();
    assert!(only_path(&s).anchors.last().unwrap().p.distance(pt(150.0, -50.0)) < 1e-9);
    assert_eq!(undo_steps(&s), undo + 1);
    let before = paths(&s);
    let bad: [Value; 7] = [
        json!({"length": 10}),
        json!({"id": id}),
        json!({"id": id, "length": "10"}),
        json!({"id": id, "length": 0}),
        json!({"id": id, "length": 1e7, "end": "start"}),
        json!({"id": id, "length": 10, "end": "middle"}),
        json!({"id": id, "length": 10, "subpath": 1}),
    ];
    for p in bad {
        assert!(s.execute("path.quickPenLength", &p).is_err(), "{p}");
    }
    let curve = s.execute("shape.line", &json!({"x1": 0, "y1": 300, "x2": 100, "y2": 300})).unwrap();
    s.execute("path.convertAnchor", &json!({"id": curve["id"], "anchor": 1, "to": "smooth", "x": 150, "y": 360})).unwrap();
    assert!(s.execute("path.quickPenLength", &json!({"id": curve["id"], "length": 10})).is_err(), "not a line or an arc");
    s.execute("path.quickPen", &json!({"id": id, "closed": true})).unwrap();
    assert!(s.execute("path.quickPenLength", &json!({"id": id, "length": 10})).is_err(), "closed");
    assert_eq!(paths(&s).len(), before.len() + 1);
}

/// With `id` and `keep`, the points after the first `keep` are replaced by the pieces.
#[test]
fn path_quick_pen_replaces_the_points_after_keep() {
    let mut s = session();
    let r = s.execute("path.quickPen", &json!({"start": [0, 0], "pieces": [{"x": 100, "y": 0}, {"x": 100, "y": 100}]})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("path.quickPen", &json!({"id": id, "keep": 2, "pieces": [{"x": 200, "y": 0}]})).unwrap();
    let ends: Vec<Point> = only_path(&s).anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(0.0, 0.0), pt(100.0, 0.0), pt(200.0, 0.0)]);
}

/// A selected path drawn with `path.quickPen` from `start` through `pieces`, with the Quick Pen
/// chosen and no path being drawn.
fn selected_quick_pen_path(s: &mut Session, start: (f64, f64), pieces: Value) -> NodeId {
    let r = s.execute("path.quickPen", &json!({"start": [start.0, start.1], "pieces": pieces})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    quick_pen(s);
    id
}

fn points(s: &Session) -> Vec<Point> {
    only_path(s).anchors.iter().map(|a| a.p).collect()
}

fn shift_click(s: &mut Session, x: f64, y: f64) {
    let v = view();
    let mods = Mods { shift: true, ..Mods::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent { mods, ..PointerEvent::new(kind, x, y) }, v).unwrap();
    }
}

/// Is segment `i` of `sp` a circular arc: do its points a quarter and three quarters along lie on
/// the circle through its ends and its middle?
fn segment_is_circular(sp: &SubPath, i: usize) -> bool {
    use craft_geom::ParamCurve;
    let seg = sp.segment(i);
    let (a, b, c) = (seg.eval(0.0), seg.eval(0.5), seg.eval(1.0));
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    let sq = |p: Point| p.x * p.x + p.y * p.y;
    let center = pt(
        (sq(a) * (b.y - c.y) + sq(b) * (c.y - a.y) + sq(c) * (a.y - b.y)) / d,
        (sq(a) * (c.x - b.x) + sq(b) * (a.x - c.x) + sq(c) * (b.x - a.x)) / d,
    );
    let r = center.distance(a);
    [0.25, 0.75].iter().all(|&t| (seg.eval(t).distance(center) - r).abs() < r * 1e-3)
}

/// With no path being drawn, a drag on an anchor of the selected path moves that anchor alone, in
/// one undo step: at the corner between a line and an arc, the line stays a line and the arc a
/// circular arc.
#[test]
fn a_drag_on_an_anchor_moves_it_and_the_arc_stays_an_arc() {
    let mut s = session();
    selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100, "action": "sharpArc", "turn": 90}]));
    assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 100.0), pt(300.0, 100.0)]);
    let undo = undo_steps(&s);
    press(&mut s, &[(200.0, 100.0), (200.0, 80.0), (200.0, 50.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
    let sp = only_path(&s);
    assert_eq!(sp.anchors.iter().map(|a| a.p).collect::<Vec<_>>(), [pt(100.0, 100.0), pt(200.0, 50.0), pt(300.0, 100.0)]);
    assert!(sp.segment_is_line(0), "{:?}", sp.anchors);
    assert!(!sp.segment_is_line(1) && segment_is_circular(&sp, 1), "{:?}", sp.anchors);
    assert_eq!(paths(&s).len(), 1, "no new path");
}

/// A drag on a segment of the selected path moves that segment's two ends.
#[test]
fn a_drag_on_a_segment_moves_its_ends() {
    let mut s = session();
    selected_quick_pen_path(&mut s, (100.0, 300.0), json!([{"x": 300, "y": 300}, {"x": 300, "y": 400}]));
    press(&mut s, &[(200.0, 300.0), (200.0, 280.0), (200.0, 250.0)]);
    assert_eq!(points(&s), [pt(100.0, 250.0), pt(300.0, 250.0), pt(300.0, 400.0)]);
    assert_eq!(paths(&s).len(), 1);
}

/// A drag that starts on an end of the selected open path moves that end; a click there still
/// goes on drawing from it.
#[test]
fn a_drag_on_an_open_end_moves_it() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 300.0), json!([{"x": 300, "y": 300}]));
    press(&mut s, &[(300.0, 300.0), (320.0, 320.0), (350.0, 350.0)]);
    assert_eq!(points(&s), [pt(100.0, 300.0), pt(350.0, 350.0)]);
    assert!(s.doc().unwrap().selection.partial(id).is_some(), "the dragged end is selected");
    click(&mut s, 350.0, 350.0);
    assert!(s.doc().unwrap().selection.partial(id).is_none(), "drawing goes on with the path selected whole");
    click(&mut s, 350.0, 450.0);
    assert_eq!(points(&s), [pt(100.0, 300.0), pt(350.0, 350.0), pt(350.0, 450.0)]);
}

/// A press let go past the drag distance moves what it holds even when no drag event went that
/// far: an inner anchor moves, and an open end moves instead of going on drawing.
#[test]
fn a_release_past_the_drag_distance_moves_the_anchor() {
    let mut s = session();
    selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let undo = undo_steps(&s);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 102.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 150.0), v).unwrap();
    assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 150.0), pt(300.0, 100.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 200.0), v).unwrap();
    assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 150.0), pt(300.0, 200.0)]);
    assert_eq!(undo_steps(&s), undo + 2);
    assert_eq!(paths(&s).len(), 1, "no new path");
}

/// A drag on an anchor or a segment that comes back to where it started moves nothing and records
/// no undo step.
#[test]
fn a_drag_back_to_its_start_records_no_undo_step() {
    let mut s = session();
    selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let undo = undo_steps(&s);
    for at in [(200.0, 100.0), (250.0, 100.0)] {
        press(&mut s, &[at, (at.0, at.1 + 50.0), at]);
        assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 100.0), pt(300.0, 100.0)], "press at {at:?}");
        assert_eq!(undo_steps(&s), undo, "press at {at:?}");
    }
    // Choosing another tool during such a drag records none either.
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 150.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 100.0), v).unwrap();
    s.select_tool("selection", v).unwrap();
    assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 100.0), pt(300.0, 100.0)]);
    assert_eq!(undo_steps(&s), undo);
}

/// When another command changes the selection while the press is down, neither a click nor a drag
/// selects or moves the anchor the press found.
#[test]
fn a_selection_change_during_an_edit_press_stops_it() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let v = view();
    for drag in [false, true] {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let undo = undo_steps(&s);
        s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        let y = if drag { 150.0 } else { 100.0 };
        if drag {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, y), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, y), v).unwrap();
        assert!(s.doc().unwrap().selection.objects.is_empty(), "drag: {drag}");
        assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 100.0), pt(300.0, 100.0)], "drag: {drag}");
        assert_eq!(undo_steps(&s), undo, "drag: {drag}");
    }
}

/// When another command edits the path while the press is down, neither a drag nor a release past
/// the drag distance moves the anchor the press found.
#[test]
fn an_edit_during_an_edit_press_stops_the_move() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let v = view();
    for (drag, x) in [(true, 90.0), (false, 80.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": x, "y": 90})).unwrap();
        let undo = undo_steps(&s);
        if drag {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 150.0), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 150.0), v).unwrap();
        assert_eq!(points(&s), [pt(x, 90.0), pt(200.0, 100.0), pt(300.0, 100.0)], "drag: {drag}");
        assert_eq!(undo_steps(&s), undo, "drag: {drag}");
    }
}

/// An edit made by another command during an anchor drag stays: the rest of the drag and the
/// release move nothing more, and one undo step holds the move as last shown with the edit.
#[test]
fn an_edit_during_an_anchor_drag_stays() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let undo = undo_steps(&s);
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 150.0), v).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 90, "y": 90})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 210.0), v).unwrap();
    assert_eq!(points(&s), [pt(90.0, 90.0), pt(200.0, 150.0), pt(300.0, 100.0)], "the edit and the move as last shown");
    assert_eq!(undo_steps(&s), undo + 1);
    assert!(!s.in_interaction(), "the step is committed");
    // Escape after such an edit keeps it too.
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 300.0, 150.0), v).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 80, "y": 80})).unwrap();
    key(&mut s, ToolKey::Escape);
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 200.0), v).unwrap();
    assert_eq!(points(&s), [pt(80.0, 80.0), pt(200.0, 150.0), pt(300.0, 150.0)]);
    assert!(!s.in_interaction(), "the step is committed");
}

/// When another command edits the path while a click is down, the click neither selects the
/// anchor nor goes on drawing from the open end it found.
#[test]
fn an_edit_during_an_edit_click_does_nothing() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let v = view();
    for (x, moved_y) in [(200.0, 90.0), (300.0, 80.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, 100.0), v).unwrap();
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 100, "y": moved_y})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, 100.0), v).unwrap();
        assert!(s.doc().unwrap().selection.partial(id).is_none(), "no anchor selected after a click at x = {x}");
    }
    // The open end was not taken up, so the next click starts a new path.
    click(&mut s, 400.0, 200.0);
    assert_eq!(paths(&s).len(), 2);
}

/// A click on an anchor selects it alone, Shift-click adds another, and Delete (`edit.clear`, the
/// context menu's Delete) then removes both.
#[test]
fn clicks_select_anchors_for_delete() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 400, "y": 100}]));
    let undo = undo_steps(&s);
    click(&mut s, 200.0, 100.0);
    let picked = |s: &Session| s.doc().unwrap().selection.partial(id).cloned().unwrap_or_default().into_iter().collect::<Vec<_>>();
    assert_eq!(picked(&s), [(0, 1)]);
    shift_click(&mut s, 300.0, 100.0);
    assert_eq!(picked(&s), [(0, 1), (0, 2)]);
    shift_click(&mut s, 300.0, 100.0);
    assert_eq!(picked(&s), [(0, 1)], "Shift-click takes it out again");
    shift_click(&mut s, 300.0, 100.0);
    assert_eq!(undo_steps(&s), undo, "selecting is no edit");
    s.execute("edit.clear", &json!({})).unwrap();
    let left: Vec<Point> = paths(&s).iter().flat_map(|(_, pd)| pd.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p))).collect();
    assert!(!left.contains(&pt(200.0, 100.0)) && !left.contains(&pt(300.0, 100.0)), "{left:?}");
}

/// The first Shift-click on an anchor of a path selected whole selects that anchor alone.
#[test]
fn a_first_shift_click_selects_the_anchor_alone() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    assert!(s.doc().unwrap().selection.partial(id).is_none(), "the path is selected whole");
    shift_click(&mut s, 200.0, 100.0);
    let picked = s.doc().unwrap().selection.partial(id).cloned().unwrap_or_default().into_iter().collect::<Vec<_>>();
    assert_eq!(picked, [(0, 1)]);
}

/// A drag on a segment moves its two ends alone, also when they are selected with another anchor.
#[test]
fn a_segment_drag_moves_only_its_ends() {
    let mut s = session();
    let pieces = json!([{"x": 300, "y": 300}, {"x": 300, "y": 400}, {"x": 100, "y": 400}, {"x": 100, "y": 500}]);
    let id = selected_quick_pen_path(&mut s, (100.0, 300.0), pieces);
    click(&mut s, 300.0, 300.0);
    shift_click(&mut s, 300.0, 400.0);
    shift_click(&mut s, 100.0, 400.0);
    let picked = s.doc().unwrap().selection.partial(id).cloned().unwrap_or_default().into_iter().collect::<Vec<_>>();
    assert_eq!(picked, [(0, 1), (0, 2), (0, 3)]);
    press(&mut s, &[(300.0, 350.0), (320.0, 350.0), (350.0, 350.0)]);
    assert_eq!(points(&s), [pt(100.0, 300.0), pt(350.0, 300.0), pt(350.0, 400.0), pt(100.0, 400.0), pt(100.0, 500.0)]);
    assert_eq!(paths(&s).len(), 1);
}

/// A drag on a segment whose two ends are already selected as anchors selects the segment, so
/// Delete then cuts that connection and keeps both anchors.
#[test]
fn a_segment_drag_from_its_selected_ends_selects_the_segment() {
    let mut s = session();
    let pieces = json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 400, "y": 100}]);
    let id = selected_quick_pen_path(&mut s, (100.0, 100.0), pieces);
    click(&mut s, 200.0, 100.0);
    shift_click(&mut s, 300.0, 100.0);
    let picked = s.doc().unwrap().selection.partial(id).cloned().unwrap_or_default().into_iter().collect::<Vec<_>>();
    assert_eq!(picked, [(0, 1), (0, 2)]);
    press(&mut s, &[(250.0, 100.0), (250.0, 120.0), (250.0, 150.0)]);
    assert_eq!(points(&s), [pt(100.0, 100.0), pt(200.0, 150.0), pt(300.0, 150.0), pt(400.0, 100.0)]);
    let segments = s.doc().unwrap().selection.segments.get(&id).cloned().unwrap_or_default().into_iter().collect::<Vec<_>>();
    assert_eq!(segments, [(0, 1)], "the segment is selected");
    s.execute("edit.clear", &json!({})).unwrap();
    let left: Vec<Point> = paths(&s).iter().flat_map(|(_, pd)| pd.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p))).collect();
    for p in [pt(100.0, 100.0), pt(200.0, 150.0), pt(300.0, 150.0), pt(400.0, 100.0)] {
        assert!(left.contains(&p), "{p:?} stays: {left:?}");
    }
}

/// A click on an open end of another path, in front of the selected path, that lies on a segment
/// of the selected path goes on drawing from that end.
#[test]
fn an_open_end_on_a_selected_segment_continues_its_path() {
    let mut s = session();
    let id = selected_quick_pen_path(&mut s, (100.0, 300.0), json!([{"x": 300, "y": 300}]));
    let r = s.execute("shape.line", &json!({"x1": 200, "y1": 200, "x2": 200, "y2": 300})).unwrap();
    let other = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    click(&mut s, 200.0, 300.0);
    click(&mut s, 250.0, 250.0);
    let all = paths(&s);
    assert_eq!(all.len(), 2, "no new path");
    let ends: Vec<Point> = all.iter().find(|(id, _)| *id == other).unwrap().1.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [pt(200.0, 200.0), pt(200.0, 300.0), pt(250.0, 250.0)]);
}

/// Escape during a drag puts the anchor back, and the release then changes nothing.
#[test]
fn escape_takes_back_an_anchor_drag() {
    let mut s = session();
    selected_quick_pen_path(&mut s, (100.0, 100.0), json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}]));
    let (before, undo) = (points(&s), undo_steps(&s));
    let v = view();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 150.0), v).unwrap();
    assert_ne!(points(&s), before, "the drag previews");
    key(&mut s, ToolKey::Escape);
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 150.0), v).unwrap();
    assert_eq!(points(&s), before);
    assert_eq!(undo_steps(&s), undo);
    assert_eq!(paths(&s).len(), 1);
}

/// While a path is being drawn, a press on one of its points adds a piece as before; the editing
/// starts only after Escape ends the path.
#[test]
fn a_press_while_drawing_adds_a_piece() {
    let mut s = session();
    quick_pen(&mut s);
    click(&mut s, 100.0, 100.0);
    click(&mut s, 200.0, 100.0);
    click(&mut s, 200.0, 200.0);
    press(&mut s, &[(200.0, 100.0), (220.0, 90.0), (250.0, 80.0)]);
    assert_eq!(points(&s).len(), 4, "a piece added");
    key(&mut s, ToolKey::Escape);
    press(&mut s, &[(200.0, 100.0), (200.0, 70.0), (200.0, 50.0)]);
    let got = points(&s);
    assert_eq!(got.len(), 4);
    assert!(got[1].distance(pt(200.0, 50.0)) < 1e-9, "{got:?}");
}

/// Rejected flips preserve both the arc and its reported side, during and after placement.
#[test]
fn rejected_arc_flips_preserve_the_piece_state() {
    for action in ["sharpArc", "continuousArc"] {
        for held in [false, true] {
            let mut s = session();
            quick_pen(&mut s);
            s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": action})).unwrap();
            click(&mut s, 100.0, 3_999_900.0);
            s.pointer(&PointerEvent::new(PointerKind::Down, 500.0, 3_999_900.0), view()).unwrap();
            if !held {
                s.pointer(&PointerEvent::new(PointerKind::Up, 500.0, 3_999_900.0), view()).unwrap();
            }
            let before = only_path(&s);
            let undo = undo_steps(&s);
            for k in [ToolKey::Letter('c'), ToolKey::Down] {
                s.tool_key(k, Mods::default(), view()).unwrap();
                assert_eq!(only_path(&s), before, "rejected geometry, {action}, held={held}");
                assert_eq!(s.tool_key_toggle_state(ToolKey::Letter('c'), view()), Some(false));
                assert_eq!(undo_steps(&s), undo);
            }
        }
    }
}

/// Repeated hover after a release keeps the placed arc targeted; actual motion aims the next one.
#[test]
fn stationary_hover_keeps_the_placed_arc_target() {
    for action in ["sharpArc", "continuousArc"] {
        for dragged in [false, true] {
            let mut s = session();
            quick_pen(&mut s);
            s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": action})).unwrap();
            click(&mut s, 100.0, 300.0);
            s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 300.0), view()).unwrap();
            if dragged {
                s.pointer(&PointerEvent::new(PointerKind::Drag, 340.0, 300.0), view()).unwrap();
            }
            let x = if dragged { 360.0 } else { 300.0 };
            s.pointer(&PointerEvent::new(PointerKind::Up, x, 300.0), view()).unwrap();
            let before = only_path(&s);
            for _ in 0..2 {
                s.pointer(&PointerEvent::new(PointerKind::Move, x, 300.0), view()).unwrap();
            }
            key(&mut s, ToolKey::Letter('c'));
            assert_ne!(only_path(&s), before, "stationary hover must keep the placed arc targeted");
            let flipped = only_path(&s);
            s.pointer(&PointerEvent::new(PointerKind::Move, x + 40.0, 340.0), view()).unwrap();
            if action == "continuousArc" {
                assert_eq!(s.tool_key_toggle_state(ToolKey::Letter('c'), view()), None);
            } else {
                key(&mut s, ToolKey::Letter('c'));
                assert_eq!(only_path(&s), flipped, "real motion targets the next arc");
                assert_eq!(s.tool_key_toggle_state(ToolKey::Letter('c'), view()), Some(true));
            }
        }
    }
}

/// A side chosen while held survives release and action cycling, but ends with the path.
#[test]
fn held_arc_side_survives_release_until_the_path_ends() {
    for realtime in [false, true] {
        for k in [ToolKey::Down, ToolKey::Letter('c')] {
            let mut s = session();
            quick_pen(&mut s);
            s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": realtime})).unwrap();
            s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
            click(&mut s, 100.0, 300.0);
            s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 300.0), view()).unwrap();
            key(&mut s, k);
            for _ in 0..3 {
                key(&mut s, ToolKey::AltTap);
            }
            s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0), view()).unwrap();
            assert!(only_path(&s).anchors[1].p.y > 300.0, "the held arc keeps its side");
            click(&mut s, 500.0, 300.0);
            assert!(only_path(&s).anchors[3].p.y > 300.0, "the next arc inherits the held side");
            key(&mut s, ToolKey::Escape);
            click(&mut s, 100.0, 100.0);
            click(&mut s, 300.0, 100.0);
            let all = paths(&s);
            assert_eq!(all.len(), 2);
            let fresh = all.iter().find(|(_, p)| p.subpaths[0].anchors[0].p == pt(100.0, 100.0)).unwrap();
            assert!(fresh.1.subpaths[0].anchors[1].p.y < 100.0, "a new path starts on the default side");
        }
    }
}

/// A line stored as (220, 250)–(280, 250) in a key that Align to Path turns a quarter turn, so the
/// canvas shows it as (250, 220)–(250, 280). With `grouped`, the key also holds a square from
/// (200, 200) to (300, 300), so what is drawn inside the square does not move the key's center.
/// Returns the line, which is selected, and the blend.
fn quarter_turned_line(s: &mut Session, grouped: bool) -> (NodeId, NodeId) {
    let made = |s: &mut Session, command: &str, p: Value| NodeId(s.execute(command, &p).unwrap()["id"].as_u64().unwrap());
    let first = made(s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20}));
    let square = grouped.then(|| made(s, "shape.rectangle", json!({"x": 200, "y": 200, "width": 100, "height": 100})));
    let line = made(s, "path.create", json!({"d": "M220 250 L280 250"}));
    let key = square.map_or(line, |square| made(s, "object.group", json!({"ids": [square.0, line.0]})));
    let blend = made(s, "object.blend.make", json!({"ids": [first.0, key.0], "steps": 1, "orientation": "path"}));
    s.execute("object.blend.spine.addAnchor", &json!({"id": blend.0, "x": 150, "y": 150})).unwrap();
    bend(s, blend, 250.0, 50.0);
    s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    assert_near(&drawn_points(s, line), &[pt(250.0, 220.0), pt(250.0, 280.0)]);
    (line, blend)
}

/// Moves the middle point of the spine of `blend` to (`x`, `y`).
fn bend(s: &mut Session, blend: NodeId, x: f64, y: f64) {
    s.execute("object.blend.spine.moveAnchor", &json!({"id": blend.0, "anchor": 1, "x": x, "y": y})).unwrap();
}

fn stored_path(s: &Session, id: NodeId) -> SubPath {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone()
}

/// The points of path `id` where the canvas shows them.
fn drawn_points(s: &Session, id: NodeId) -> Vec<Point> {
    let shown = vectorcraft_doc::hit::drawn_object(&s.doc().unwrap().doc, id).unwrap();
    shown.path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect()
}

#[track_caller]
fn assert_near(at: &[Point], want: &[Point]) {
    assert!(at.len() == want.len() && at.iter().zip(want).all(|(a, w)| a.distance(*w) < 1e-6), "{at:?}, not {want:?}");
}

/// `path.quickPen` with `drawn` ends its pieces where the canvas shows them on a turned blend key,
/// and the points before them stay where they are drawn, in one undo step. Without it the pieces end
/// in stored coordinates.
#[test]
fn path_quick_pen_draws_on_a_turned_key_where_the_canvas_shows_it() {
    let mut s = session();
    let (line, _) = quarter_turned_line(&mut s, false);
    let (before, undo) = (stored_path(&s, line), undo_steps(&s));
    let pieces = json!([{"x": 250, "y": 300}, [250, 340]]);
    s.execute("path.quickPen", &json!({"id": line.0, "pieces": pieces, "drawn": true})).unwrap();
    assert_near(&drawn_points(&s, line), &[pt(250.0, 220.0), pt(250.0, 280.0), pt(250.0, 300.0), pt(250.0, 340.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stored_path(&s, line), before, "one undo step");

    for bad in [json!({"drawn": 1, "pieces": pieces}), json!({"drawn": true, "pieces": [{"x": 250}]}), json!({"drawn": true, "pieces": [[250]]})] {
        let mut p = bad.clone();
        p["id"] = json!(line.0);
        assert!(s.execute("path.quickPen", &p).is_err(), "{bad}");
        assert_eq!((stored_path(&s, line), undo_steps(&s)), (before.clone(), undo), "{bad}");
    }

    s.execute("path.quickPen", &json!({"id": line.0, "pieces": [{"x": 340, "y": 250}]})).unwrap();
    let stored: Vec<Point> = stored_path(&s, line).anchors.iter().map(|a| a.p).collect();
    assert_eq!(stored, [pt(220.0, 250.0), pt(280.0, 250.0), pt(340.0, 250.0)]);
}

/// Far from the origin, where turning a point and turning it back rounds it by more than the
/// distance that joins points, a drawn piece on the last point still adds nothing and one on the
/// first point closes the path without a short segment. Only some places round that far, so the
/// test tries many.
#[test]
fn drawn_pieces_join_the_points_of_a_turned_key_far_from_the_origin() {
    let mut s = session();
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    let (line, blend) = quarter_turned_line(&mut s, false);
    bend(&mut s, blend, 80.0, 90.0);
    let (mut short, mut added) = (0, 0);
    let mut step = (-3_990_000.3, 3_990_000.7);
    for _ in 0..300 {
        s.execute("select.set", &json!({"ids": [blend.0]})).unwrap();
        s.execute("object.move", &json!({"dx": step.0, "dy": step.1})).unwrap();
        step = (317.3, -211.9);
        let (before, at) = (stored_path(&s, line), drawn_points(&s, line));
        s.execute("path.quickPen", &json!({"id": line.0, "pieces": [[at[1].x, at[1].y]], "drawn": true})).unwrap();
        if stored_path(&s, line) != before {
            added += 1;
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let pieces = json!([[at[1].x + 40.0, at[1].y], [at[0].x, at[0].y]]);
        s.execute("path.quickPen", &json!({"id": line.0, "pieces": pieces, "closed": true, "drawn": true})).unwrap();
        let closed = stored_path(&s, line);
        assert!(closed.closed);
        short += usize::from(closed.anchors.len() != 3);
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!((added, short), (0, 0), "points added at the last point, and short segments at the first");
}

/// `path.quickPenLength` with `drawn` makes the line of a turned blend key longer and leaves its
/// other point where it is drawn.
#[test]
fn path_quick_pen_length_keeps_the_place_of_a_turned_key() {
    let mut s = session();
    let (line, _) = quarter_turned_line(&mut s, false);
    let undo = undo_steps(&s);
    assert!(s.execute("path.quickPenLength", &json!({"id": line.0, "length": 90, "drawn": "yes"})).is_err());
    s.execute("path.quickPenLength", &json!({"id": line.0, "length": 90, "drawn": true})).unwrap();
    assert_near(&drawn_points(&s, line), &[pt(250.0, 220.0), pt(250.0, 310.0)]);
    s.execute("path.quickPenLength", &json!({"id": line.0, "end": "start", "length": 100, "drawn": true})).unwrap();
    assert_near(&drawn_points(&s, line), &[pt(250.0, 210.0), pt(250.0, 310.0)]);
    assert_eq!(undo_steps(&s), undo + 2);
}

/// The Quick Pen goes on drawing a turned blend key from the end the canvas shows: the hovered and
/// the dragged arc leave from there, each piece ends under the pointer, C flips the last arc in
/// place, and a click on the first point shown closes the path.
#[test]
fn drawing_goes_on_from_the_shown_end_of_a_turned_key() {
    let mut s = session();
    let (line, _) = quarter_turned_line(&mut s, true);
    quick_pen(&mut s);
    click(&mut s, 250.0, 280.0);
    let (end, way) = s.tool_drawing_end(view()).expect("the path goes on");
    assert_near(&[end, way.unwrap().to_point()], &[pt(250.0, 280.0), pt(0.0, 1.0)]);
    let undo = undo_steps(&s);
    click(&mut s, 270.0, 280.0);
    let mut want = vec![pt(250.0, 220.0), pt(250.0, 280.0), pt(270.0, 280.0)];
    assert_near(&drawn_points(&s, line), &want);
    assert_eq!(undo_steps(&s), undo + 1);

    // A half circle upward, around (270, 250).
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 270.0, 220.0), view()).unwrap();
    assert_eq!(crosses_at(&s.overlays(view()), pt(270.0, 250.0)), 2, "hovering");
    s.pointer(&PointerEvent::new(PointerKind::Down, 265.0, 230.0), view()).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 270.0, 220.0), view()).unwrap();
    assert_eq!(crosses_at(&s.overlays(view()), pt(270.0, 250.0)), 2, "dragging");
    s.pointer(&PointerEvent::new(PointerKind::Up, 270.0, 220.0), view()).unwrap();
    want.extend([pt(240.0, 250.0), pt(270.0, 220.0)]);
    assert_near(&drawn_points(&s, line), &want);
    key(&mut s, ToolKey::Letter('c'));
    want[3] = pt(300.0, 250.0);
    assert_near(&drawn_points(&s, line), &want);

    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "line"})).unwrap();
    click(&mut s, 250.0, 220.0);
    assert!(stored_path(&s, line).closed, "a click on the first point");
    assert_near(&drawn_points(&s, line), &want);
}

/// A turned blend key joined to a path outside the blend keeps its points where they are drawn, and
/// the two meet where the canvas shows the other path's end.
#[test]
fn a_turned_key_joins_another_path_where_the_canvas_shows_it() {
    let mut s = session();
    let (line, _) = quarter_turned_line(&mut s, true);
    let other = unselected_path(&mut s, "M270 280 L290 260");
    s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    quick_pen(&mut s);
    click(&mut s, 250.0, 280.0);
    let undo = undo_steps(&s);
    click(&mut s, 270.0, 280.0);
    assert!(s.doc().unwrap().doc.node(other).is_none(), "joined");
    assert_near(&drawn_points(&s, line), &[pt(250.0, 220.0), pt(250.0, 280.0), pt(270.0, 280.0), pt(290.0, 260.0)]);
    assert_eq!(undo_steps(&s), undo + 1);
}

/// The length handles of a turned blend key stand beyond the ends the canvas shows, and a drag moves
/// the end with the pointer, with the key selected and while its path is being drawn.
#[test]
fn length_handles_of_a_turned_key_follow_the_pointer() {
    for drawing in [false, true] {
        let mut s = session();
        let (line, _) = quarter_turned_line(&mut s, false);
        quick_pen(&mut s);
        if drawing {
            click(&mut s, 250.0, 280.0);
        }
        let undo = undo_steps(&s);
        s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 300.0), view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 330.0), view()).unwrap();
        let held = s.overlays(view()).iter().any(|o| matches!(o, Overlay::Handle { p, .. } if p.distance(pt(250.0, 330.0)) < 1e-6));
        assert!(held, "the handle follows, drawing {drawing}");
        s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 330.0), view()).unwrap();
        assert_near(&drawn_points(&s, line), &[pt(250.0, 220.0), pt(250.0, 310.0)]);
        assert_eq!(undo_steps(&s), undo + 1, "drawing {drawing}");
    }
}

/// An arc that moves the center of its key bends the blend's spine, which turns the key. C then
/// flips the arc between the points the canvas shows, so its chord keeps its length.
#[test]
fn c_flips_an_arc_that_turned_its_key_between_the_shown_points() {
    let mut s = session();
    let (line, _) = quarter_turned_line(&mut s, false);
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 250.0, 280.0);
    click(&mut s, 290.0, 280.0);
    let turned = drawn_points(&s, line);
    assert!(turned.last().unwrap().distance(pt(290.0, 280.0)) > 1.0, "the key turned: {turned:?}");
    let before = stored_path(&s, line);
    key(&mut s, ToolKey::Letter('c'));
    let flipped = stored_path(&s, line);
    assert_ne!(flipped, before);
    let chord = |sp: &SubPath| sp.anchors[1].p.distance(sp.anchors[3].p);
    assert!((chord(&before) - 40.0).abs() < 1e-6 && (chord(&flipped) - 40.0).abs() < 1e-6, "{} and {}", chord(&before), chord(&flipped));
}

/// An arc that brings the center of its key level with the middle point of the spine takes the
/// turn away. C then flips the arc between the points the canvas shows.
#[test]
fn c_flips_an_arc_that_took_the_turn_of_its_key_away() {
    let mut s = session();
    let (line, _) = quarter_turned_line(&mut s, false);
    quick_pen(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    click(&mut s, 250.0, 280.0);
    // A half circle upward of radius 460, whose key then has its center at (710, 50).
    click(&mut s, 1170.0, 280.0);
    let shown = drawn_points(&s, line);
    assert_near(&shown, &[pt(880.0, 510.0), pt(940.0, 510.0), pt(480.0, 50.0), pt(940.0, -410.0)]);
    let stored: Vec<Point> = stored_path(&s, line).anchors.iter().map(|a| a.p).collect();
    assert_near(&stored, &shown);
    key(&mut s, ToolKey::Letter('c'));
    assert_near(&drawn_points(&s, line), &[pt(880.0, 510.0), pt(940.0, 510.0), pt(1400.0, 50.0), pt(940.0, -410.0)]);
}

/// The pens pass over an end that art above it hides, as the canvas draws that art: each case is
/// rendered with the object below and without it, and the art hides it where that makes no difference.
#[test]
fn art_hides_what_is_below_it_as_the_canvas_draws_it() {
    use std::sync::Arc;
    use vectorcraft_color::{BlendMode, Color, Paint};
    use vectorcraft_doc::hit::{HitOptions, hit_test_hiding_art, still_hides};
    use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, Knockout, Node, OpacityMask};

    // The hit tests ask the renderer which images decode.
    let _registers = Session::new();
    let square = |id| Node::path(id, craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let mut blank = Document::new(100.0, 100.0);
    let bottom = blank.layers[0].id;
    let layer = blank.add_layer(Some("Above"));
    let [below, sheet, element, both, mask] = std::array::from_fn(|_| blank.alloc_id());
    let red = {
        let mut n = square(below);
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0).into();
        n
    };
    let masked = |mut n: Node, id| {
        let mut dark = square(id);
        dark.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0).into();
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(dark, true)));
        n
    };
    // Off the diagonals, where the box of an image without pixels has its cross.
    let p = pt(30.0, 50.0);
    let check = |name: &str, d: &Document, hides: bool| {
        let shot = |d: &Document| {
            let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), dim_templates: true, ..Default::default() };
            vectorcraft_render::Renderer::new().render(d, 100, 100, craft_geom::Affine::IDENTITY, &opts).pixel(30, 50)
        };
        let mut without = d.clone();
        without.node_mut(below).unwrap().visible = false;
        assert_eq!(shot(d) == shot(&without), hides, "{name}: the pixels");
        // After the document was drawn, which finds the images that do not decode.
        assert_eq!(hit_test_hiding_art(d, below, p, HitOptions::default(), &|id| id == below).is_some(), hides, "{name}: the hit test");
    };

    // Above the object, on a layer of its own.
    let above = |art: Node| {
        let mut d = blank.clone();
        d.insert(Some(bottom), 0, red.clone()).unwrap();
        d.insert(Some(layer), 0, art).unwrap();
        d
    };
    check("a filled shape", &above(square(sheet)), true);
    check("an opacity mask", &above(masked(square(sheet), mask)), false);
    for (name, bytes, hides) in [
        ("an image without pixels", None, false),
        ("an image that does not decode", Some(b"not the pixels of the image over the end".to_vec()), false),
        ("an image", Some(super::links::png(4, 4, [0, 90, 170])), true),
    ] {
        let xf = craft_geom::Affine::scale(25.0);
        let im = ImageObject { key: "k".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
        let mut d = above(Node::new(sheet, NodeKind::Image(Box::new(im))));
        if let Some(bytes) = bytes {
            d.images.insert("k".into(), ImageBlob::new("image/png", bytes));
        }
        check(name, &d, hides);
    }
    for (name, on, hides) in [("a layer with Preview off", false, false), ("a template layer with Preview off", true, true)] {
        let mut d = above(square(sheet));
        if let NodeKind::Layer { preview, template, .. } = &mut d.node_mut(layer).unwrap().kind {
            (*preview, *template) = (false, on);
        }
        check(name, &d, hides);
    }

    // The own fill of a group or a layer paints the shape of a member that alone shows the object.
    let faded = {
        let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        gradient.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.5);
        let mut n = square(sheet);
        n.appearance = Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::None, 1.0).into();
        n
    };
    check("a gradient that fades", &above(faded.clone()), false);
    let own_fill = |n: &mut Node, opacity| {
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
        fill.opacity = opacity;
        n.appearance.insert_item(0, vectorcraft_doc::AppearanceItem::Fill(fill));
    };
    for (opacity, hides) in [(1.0, true), (0.5, false)] {
        let mut group = Node::group(element, vec![Arc::new(faded.clone())]);
        own_fill(&mut group, opacity);
        let d = above(group.clone());
        check(&format!("a group's own fill at {opacity}"), &d, hides);
        assert_eq!(still_hides(&d, element, below, p, HitOptions::default()), hides, "asked again about the fill at {opacity}");
        check(&format!("the same in another group, at {opacity}"), &above(Node::group(both, vec![Arc::new(group)])), hides);
        let mut d = above(faded.clone());
        own_fill(d.node_mut(layer).unwrap(), opacity);
        check(&format!("a layer's own fill at {opacity}"), &d, hides);
        // Under a second fill that fades and a stroke, which paint the same shapes over it.
        let mut group = Node::group(element, vec![Arc::new(faded.clone())]);
        let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        group.appearance.insert_item(0, vectorcraft_doc::AppearanceItem::Stroke(stroke));
        own_fill(&mut group, 0.5);
        own_fill(&mut group, opacity);
        check(&format!("a group's own fill at {opacity} under others"), &above(group), hides);
        let mut art = Node::group(NodeId(0), vec![Arc::new(faded.clone())]);
        own_fill(&mut art, opacity);
        let placed = |art: &Node| {
            let instance = Node::new(sheet, NodeKind::SymbolInstance { symbol: "Sheet".into(), xf: craft_geom::Affine::IDENTITY });
            let mut d = above(instance);
            let art = Arc::new(d.reid(art));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Sheet".into(), art, dynamic: false });
            d
        };
        check(&format!("the own fill of a group in a symbol, at {opacity}"), &placed(&art), hides);
        // Two members without a fill, and a geometry effect that moves the group off the point or not.
        for (by, over) in [(2, true), (60, false)] {
            let empty = || {
                let mut n = square(NodeId(0));
                n.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
                Arc::new(n)
            };
            let mut art = Node::group(NodeId(0), vec![empty(), empty()]);
            own_fill(&mut art, opacity);
            let params = json!({"moveH": by});
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            check(&format!("the own fill of a group in a symbol moved by {by}, at {opacity}"), &placed(&art), over && hides);
        }
        // The same effect on the fill itself, in a clip group whose clipping path has a stroke that an
        // effect moves: its members and its fill are then tested without the drawn art of the group.
        for (by, over) in [(2, true), (60, false)] {
            let shift = |by| vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true };
            let mut clip = square(mask);
            clip.set_clipping_path(true);
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            clip.appearance.items.iter_mut().filter(|i| !i.is_fill()).for_each(|i| i.effects_mut().push(shift(2)));
            let mut group = Node::group(element, vec![Arc::new(clip), Arc::new(faded.clone())]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            own_fill(&mut group, opacity);
            group.appearance.items.iter_mut().for_each(|i| i.effects_mut().push(shift(by)));
            let d = above(group);
            check(&format!("a clip group's own fill that its effect moves by {by}, at {opacity}"), &d, over && hides);
            // Asked again elsewhere: the moved fill covers inside the clip, which ends with the moved
            // stroke of the clipping path at 102, and past it nothing is drawn.
            let again = |x| still_hides(&d, element, below, pt(x, 50.0), HitOptions::default());
            let found = [again(30.0), again(80.0), again(101.0), again(110.0)];
            assert_eq!(found, [over && hides, hides, hides, false], "asked again, moved by {by}, at {opacity}");
            let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
            let canvas = vectorcraft_render::Renderer::new().render(&d, 120, 100, craft_geom::Affine::IDENTITY, &opts);
            assert_eq!(canvas.pixel(101, 50) == [0, 0, 0, 255], hides, "the canvas inside the clip, moved by {by}, at {opacity}");
            assert_eq!(canvas.pixel(110, 50), [255; 4], "the canvas past the clip, moved by {by}, at {opacity}");
        }
    }
    // The fill of a group that holds the object paints the object's shape too, so it covers no end of it,
    // and neither does that of a group with a member that is passed over.
    let mut group = Node::group(element, vec![Arc::new(red.clone()), Arc::new(faded.clone())]);
    own_fill(&mut group, 1.0);
    let mut d = blank.clone();
    d.insert(Some(layer), 0, group).unwrap();
    assert!(hit_test_hiding_art(&d, below, p, HitOptions::default(), &|id| id == below).is_none(), "the group that holds the object");
    let mut group = Node::group(element, vec![Arc::new(faded.clone())]);
    own_fill(&mut group, 1.0);
    let passed = |id: NodeId| id == below || id == sheet;
    assert!(hit_test_hiding_art(&above(group), below, p, HitOptions::default(), &passed).is_none(), "a group with a member passed over");

    // In a knockout group with the object: `edit` changes the shape and the group that holds it.
    let knockout = |edit: &dyn Fn(&mut Node, &mut Node)| {
        let mut art = square(sheet);
        let mut held = Node::group(element, vec![]);
        held.knockout = Knockout::Off;
        edit(&mut art, &mut held);
        if let NodeKind::Group { children, .. } = &mut held.kind {
            children.push(Arc::new(art));
        }
        let mut group = Node::group(both, vec![Arc::new(red.clone()), Arc::new(held)]);
        group.knockout = Knockout::On;
        let mut d = blank.clone();
        d.insert(Some(layer), 0, group).unwrap();
        d
    };
    let multiplied = knockout(&|art, _| art.appearance.fill_mut().unwrap().blend = BlendMode::Multiply);
    check("a fill that multiplies in a knockout group", &multiplied, true);
    let member = knockout(&|art, held| (art.blend, held.opacity) = (BlendMode::Multiply, 0.5));
    check("a member that multiplies in a faded element", &member, true);
    check("a faded member of an element", &knockout(&|art, _| art.opacity = 0.5), false);
    // The own fill of an element that a geometry effect moves, over two members without a fill. An
    // opaque fill that its own effect moves off the point does not make up for a faded one.
    for (opacity, beside, hides) in [(1.0, false, true), (0.5, false, false), (0.5, true, false)] {
        let moved = knockout(&|art, held| {
            art.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
            if let NodeKind::Group { children, .. } = &mut held.kind {
                children.push(Arc::new(Node { id: mask, ..art.clone() }));
            }
            own_fill(held, opacity);
            let shift = |by| vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true };
            if beside {
                let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
                fill.effects.push(shift(60));
                held.appearance.insert_item(0, vectorcraft_doc::AppearanceItem::Fill(fill));
            }
            held.appearance.effects.push(shift(2));
        });
        check(&format!("an element's own fill with a geometry effect, at {opacity}, beside another: {beside}"), &moved, hides);
    }
    let shaped = |defines| {
        knockout(&|_, held| {
            *held = masked(held.clone(), mask);
            held.knockout_shape = defines;
        })
    };
    check("a mask that defines the knockout shape", &shaped(true), false);
    check("a mask that does not", &shaped(false), true);
}

/// A live-effect plug-in on a group's own fill gives the piece it returns a paint of its own, so an
/// opaque piece covers an end that the fill's own gradient, which fades, would show. The piece keeps
/// the opacity of the fill, unless the plug-in gives it one.
#[test]
fn an_opaque_piece_of_a_faded_group_fill_hides_what_is_below_it() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
    use vectorcraft_doc::hit::{HitOptions, hit_test_hiding_art, still_hides};
    use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, Symbol};

    const KEEPS: &str = "test.engine.quickpen.opaquepaint";
    const GIVES: &str = "test.engine.quickpen.opaquelook";
    // The hit tests ask the renderer for the shapes that the fills paint.
    let _registers = Session::new();
    let sheet = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
    let black = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    for (id, fill) in [(KEEPS, black.clone()), (GIVES, json!({"paint": black, "opacity": 1.0}))] {
        let manifest = json!({
            "id": id, "name": id, "version": "1", "kind": "effect", "api": 3, "paintOutput": true, "appearanceOutput": true, "params": {}
        });
        let output = json!({"objects": [{"path": sheet(), "fills": [fill]}]});
        let wat = vectorcraft_plugins::wat::returning(&manifest.to_string(), &output.to_string());
        vectorcraft_plugins::registry::install_bytes(&wat::parse_str(wat).unwrap()).unwrap();
    }

    let mut blank = Document::new(100.0, 100.0);
    let bottom = blank.layers[0].id;
    let layer = blank.add_layer(Some("Above"));
    let [below, group, clip, member] = std::array::from_fn(|_| blank.alloc_id());
    blank.insert(Some(bottom), 0, Node::path(below, sheet(), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0))).unwrap();
    let above = |art: Node| {
        let mut d = blank.clone();
        d.insert(Some(layer), 0, art).unwrap();
        d
    };
    let faded = || {
        let mut gradient = GradientPaint::new(Gradient::default());
        gradient.gradient.stops.iter_mut().for_each(|s| s.opacity = 0.5);
        Paint::Gradient(Box::new(gradient))
    };
    let filled = |plugin: &str, opacity: f32, clips: bool| {
        let mut children = vec![Arc::new(Node::path(member, sheet(), Appearance::basic(Paint::None, Paint::None, 1.0)))];
        if clips {
            // An effect moves the stroke of the clipping path: the fill of the group is then tested
            // without the drawn art of the group.
            let mut path = Node::path(clip, sheet(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            path.set_clipping_path(true);
            let shift = Effect { id: "distort.transform".into(), params: json!({"moveH": 2}), visible: true };
            path.appearance.items.iter_mut().filter(|i| !i.is_fill()).for_each(|i| i.effects_mut().push(shift.clone()));
            children.insert(0, Arc::new(path));
        }
        let mut n = Node::group(group, children);
        if let NodeKind::Group { clip, .. } = &mut n.kind {
            *clip = clips;
        }
        let mut fill = FillLayer::new(faded());
        fill.opacity = opacity;
        fill.effects.push(Effect { id: vectorcraft_plugins::effect::effect_id(plugin), params: json!({}), visible: true });
        n.appearance.insert_item(0, AppearanceItem::Fill(fill));
        n
    };
    let p = pt(30.0, 50.0);
    for (plugin, opacity, hides) in [(KEEPS, 1.0, true), (KEEPS, 0.5, false), (GIVES, 0.5, true)] {
        for clips in [false, true] {
            let art = filled(plugin, opacity, clips);
            let direct = above(art.clone());
            let again = still_hides(&direct, group, below, p, HitOptions::default());
            assert_eq!(again, hides, "{plugin}, asked again at {opacity}, clips: {clips}");
            let mut placed = above(Node::new(group, NodeKind::SymbolInstance { symbol: "Sheet".into(), xf: craft_geom::Affine::IDENTITY }));
            let art = Arc::new(placed.reid(&art));
            placed.symbols.push(Symbol { name: "Sheet".into(), art, dynamic: false });
            for (name, d) in [("in a layer", &direct), ("in a symbol", &placed)] {
                let shot = |d: &Document| {
                    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
                    vectorcraft_render::Renderer::new().render(d, 100, 100, craft_geom::Affine::IDENTITY, &opts).pixel(30, 50)
                };
                let mut without = d.clone();
                without.node_mut(below).unwrap().visible = false;
                assert_eq!(shot(d) == shot(&without), hides, "{plugin}, {name} at {opacity}, clips: {clips}: the pixels");
                let hit = hit_test_hiding_art(d, below, p, HitOptions::default(), &|id| id == below);
                assert_eq!(hit.is_some(), hides, "{plugin}, {name} at {opacity}, clips: {clips}: the hit test");
            }
        }
    }
    vectorcraft_plugins::registry::remove(KEEPS);
    vectorcraft_plugins::registry::remove(GIVES);
}

/// When another command bends the spine of the blend, the path being drawn, which the canvas then
/// shows elsewhere, ends, and a press on one of its points no longer moves the point.
#[test]
fn a_bent_spine_ends_the_drawing_of_a_key() {
    let mut s = session();
    let (line, blend) = quarter_turned_line(&mut s, true);
    quick_pen(&mut s);
    click(&mut s, 250.0, 280.0);
    let before = stored_path(&s, line);
    assert!(s.tool_drawing_end(view()).is_some());
    bend(&mut s, blend, 50.0, 250.0);
    s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    assert_eq!(stored_path(&s, line), before, "only its place changed");
    assert_eq!(s.tool_drawing_end(view()), None);
    key(&mut s, ToolKey::Escape);

    bend(&mut s, blend, 250.0, 50.0);
    s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 280.0), view()).unwrap();
    bend(&mut s, blend, 50.0, 250.0);
    s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    let undo = undo_steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Drag, 260.0, 290.0), view()).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 260.0, 290.0), view()).unwrap();
    assert_eq!((stored_path(&s, line), undo_steps(&s)), (before, undo), "the pressed point stays");
}
