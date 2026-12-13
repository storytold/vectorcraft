//! Resizing area type (#252): a bounding-box handle drag and Area Type Options size the type area
//! and the text reflows at its size; Direct Selection reshapes the frame by a corner or an edge.
//! Point type still scales. The type widget converts point type to area type and back.

use craft_geom::{Affine, ParamCurve, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, TextKind, TextObject};
use vectorcraft_text::TextLayout;
use vectorcraft_tools::bbox::Handle;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

const STORY: &str = "The quick brown fox jumps over the lazy dog. A second sentence follows the first one here. Then a third one ends it.";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// 12 pt area type in a `w` × `h` frame at (`x`, `y`).
fn area(s: &mut Session, x: f64, y: f64, w: f64, h: f64, text: &str) -> NodeId {
    id_of(&s.execute("text.create", &json!({"x": x, "y": y, "size": 12, "area": {"width": w, "height": h}, "text": text})).unwrap())
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

/// The frame's anchors in text space.
fn corners(s: &Session, id: NodeId) -> Vec<Point> {
    match text(s, id).kind {
        TextKind::Area { frame } => frame.anchors().map(|(_, _, a)| a.p).collect(),
        k => panic!("not area type: {k:?}"),
    }
}

fn frame(s: &Session, id: NodeId) -> Rect {
    match text(s, id).kind {
        TextKind::Area { frame } => frame.bounds().unwrap(),
        k => panic!("not area type: {k:?}"),
    }
}

fn layout(s: &Session, id: NodeId) -> TextLayout {
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text(s, id))
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn last_step(s: &Session) -> String {
    s.doc().unwrap().history.undo.last().unwrap().label.clone()
}

/// Press, drag and release `tool` from `from` to `to`.
fn drag(s: &mut Session, tool: &str, from: Point, to: Point) {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods::default()), v).unwrap();
    }
    assert!(!s.in_interaction());
}

fn near(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-6
}

#[test]
fn a_handle_drag_resizes_the_type_area_and_the_text_reflows() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let before = layout(&s, id);
    assert!(before.overflow, "the story overflows 120 × 40");
    sel(&mut s, &[id]);
    let n = undo_len(&s);
    // The bounding box's bottom-right handle, from (160, 80) to (200, 140): 160 × 100.
    drag(&mut s, "selection", Point::new(160.0, 80.0), Point::new(200.0, 140.0));
    assert_eq!(undo_len(&s), n + 1, "one step");
    assert_eq!(last_step(&s), "Resize Type Area");
    let r = frame(&s, id);
    assert!(near(r.origin(), Point::ZERO) && (r.width() - 160.0).abs() < 1e-6 && (r.height() - 100.0).abs() < 1e-6, "{r:?}");
    let t = text(&s, id);
    assert_eq!(t.xf, Affine::translate((40.0, 40.0)), "the type isn't scaled");
    assert!(t.runs.iter().all(|r| r.style.size == 12.0));
    let after = layout(&s, id);
    assert!(after.lines.len() > before.lines.len(), "more lines fit: {} → {}", before.lines.len(), after.lines.len());
    assert!(after.glyphs.len() > before.glyphs.len());
    assert!(!after.overflow, "the whole story fits 160 × 100");
    // The bounding box hugs the new frame.
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().geometric_bounds(), Some(Rect::new(40.0, 40.0, 200.0, 140.0)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 120.0, 40.0));
    assert!(layout(&s, id).overflow);
}

/// Transform Again after a handle drag on area type repeats the drag: it resizes the type area
/// again, and the type keeps its size.
#[test]
fn transform_again_after_a_handle_drag_resizes_the_type_area_again() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    sel(&mut s, &[id]);
    // The bottom-right handle, from (160, 80) to (200, 140): 4/3 as wide and 2.5 times as tall.
    drag(&mut s, "selection", Point::new(160.0, 80.0), Point::new(200.0, 140.0));
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(last_step(&s), "Transform Again");
    let r = frame(&s, id);
    assert!(near(r.origin(), Point::ZERO) && (r.width() - 640.0 / 3.0).abs() < 1e-6 && (r.height() - 250.0).abs() < 1e-6, "{r:?}");
    let t = text(&s, id);
    assert_eq!(t.xf, Affine::translate((40.0, 40.0)), "the type isn't scaled");
    assert_eq!(t.plain_text(), STORY);
    assert!(!t.runs.is_empty() && t.runs.iter().all(|r| r.style.size == 12.0), "{:?}", t.runs);
}

#[test]
fn point_type_still_scales_with_its_handles() {
    let mut s = session();
    let id = id_of(&s.execute("text.create", &json!({"x": 40, "y": 40, "size": 12, "text": "Hello"})).unwrap());
    sel(&mut s, &[id]);
    let b = s.transform_box(&s.doc().unwrap().selection.objects).unwrap();
    let (tl, br) = (b.to_doc() * Handle::TopLeft.pos(b.rect), b.to_doc() * Handle::BottomRight.pos(b.rect));
    drag(&mut s, "selection", br, tl + (br - tl) * 2.0);
    assert_eq!(last_step(&s), "Scale");
    let c = text(&s, id).xf.as_coeffs();
    assert!((c[0] - 2.0).abs() < 1e-6 && (c[3] - 2.0).abs() < 1e-6, "the type doubles: {c:?}");
}

#[test]
fn with_other_objects_the_type_area_resizes_and_the_others_scale() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 120, "height": 20})).unwrap());
    sel(&mut s, &[id, r]);
    // The box spans (40, 40)–(160, 120); its right handle doubles the width.
    drag(&mut s, "selection", Point::new(160.0, 80.0), Point::new(280.0, 80.0));
    assert_eq!(last_step(&s), "Scale");
    assert_eq!(s.doc().unwrap().doc.node(r).unwrap().geometric_bounds(), Some(Rect::new(40.0, 100.0, 280.0, 120.0)));
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 240.0, 40.0));
    assert_eq!(text(&s, id).xf, Affine::translate((40.0, 40.0)));
}

#[test]
fn a_rotated_type_area_resizes_along_its_own_axes() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    sel(&mut s, &[id]);
    s.execute("object.rotate", &json!({"angle": 30, "absolute": true})).unwrap();
    let xf = text(&s, id).xf;
    let b = s.transform_box(&[id]).unwrap();
    let right = b.to_doc() * Handle::Right.pos(b.rect);
    let along = (b.to_doc() * Handle::Right.pos(b.rect)) - (b.to_doc() * Handle::Left.pos(b.rect));
    drag(&mut s, "selection", right, right + along * 0.5);
    assert_eq!(text(&s, id).xf, xf, "the type keeps its size and angle");
    let r = frame(&s, id);
    assert!((r.width() - 180.0).abs() < 1e-6 && (r.height() - 40.0).abs() < 1e-6, "still a rectangle, 180 × 40: {r:?}");
    assert_eq!(corners(&s, id).len(), 4);
}

#[test]
fn direct_selection_drags_a_frame_corner_or_edge() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let glyphs = layout(&s, id).glyphs.len();
    let n = undo_len(&s);
    // The bottom-right corner, not selected yet: the corner moves, the others stay.
    drag(&mut s, "directSelection", Point::new(160.0, 80.0), Point::new(200.0, 140.0));
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    assert_eq!(undo_len(&s), n + 1, "one step");
    assert_eq!(last_step(&s), "Reshape Type Area");
    let c = corners(&s, id);
    assert!(near(c[0], Point::ZERO) && near(c[1], Point::new(120.0, 0.0)) && near(c[3], Point::new(0.0, 40.0)), "{c:?}");
    assert!(near(c[2], Point::new(160.0, 100.0)), "{c:?}");
    assert!(layout(&s, id).glyphs.len() > glyphs, "more text fits the larger area");
    assert_eq!(text(&s, id).xf, Affine::translate((40.0, 40.0)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 120.0, 40.0));
    // The right edge: both its ends move, and the area stays a rectangle.
    drag(&mut s, "directSelection", Point::new(160.0, 60.0), Point::new(180.0, 60.0));
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 140.0, 40.0));
    assert_eq!(text(&s, id).runs[0].style.size, 12.0);
}

/// Direct Selection's marquee selects the frame anchors of area type inside it: a drag of one moves
/// only those, the arrow keys nudge them, and Shift-click takes one out.
#[test]
fn direct_selection_marquee_selects_frame_anchors() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let other = area(&mut s, 300.0, 40.0, 120.0, 40.0, STORY);
    s.execute("select.none", &json!({})).unwrap();
    let v = ViewInfo::default();
    let shift = Mods { shift: true, ..Mods::default() };
    // A marquee round the right-hand corners, (160, 40) and (160, 80).
    drag(&mut s, "directSelection", Point::new(150.0, 20.0), Point::new(180.0, 100.0));
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    let n = undo_len(&s);
    drag(&mut s, "directSelection", Point::new(160.0, 80.0), Point::new(180.0, 100.0));
    assert_eq!(undo_len(&s), n + 1, "one step");
    assert_eq!(last_step(&s), "Reshape Type Area");
    assert_eq!(corners(&s, id), vec![Point::ZERO, Point::new(140.0, 20.0), Point::new(140.0, 60.0), Point::new(0.0, 40.0)]);
    // The arrow keys nudge them, each press one step, and Shift-click takes (179, 60) out.
    assert!(s.tool_claims_key(ToolKey::Left, v));
    s.tool_key(ToolKey::Left, Mods::default(), v).unwrap();
    assert_eq!(undo_len(&s), n + 2);
    assert_eq!(corners(&s, id), vec![Point::ZERO, Point::new(139.0, 20.0), Point::new(139.0, 60.0), Point::new(0.0, 40.0)]);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 179.0, 60.0).with_mods(shift), v).unwrap();
    }
    s.tool_key(ToolKey::Down, shift, v).unwrap();
    assert_eq!(corners(&s, id), vec![Point::ZERO, Point::new(139.0, 20.0), Point::new(139.0, 70.0), Point::new(0.0, 40.0)]);
    // A marquee across both frames' facing corners moves both frames in one step.
    drag(&mut s, "directSelection", Point::new(170.0, 10.0), Point::new(310.0, 65.0));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
    let n = undo_len(&s);
    drag(&mut s, "directSelection", Point::new(300.0, 40.0), Point::new(300.0, 30.0));
    assert_eq!(undo_len(&s), n + 1, "one step");
    assert_eq!(corners(&s, id)[1], Point::new(139.0, 10.0));
    assert_eq!(corners(&s, other), vec![Point::new(0.0, -10.0), Point::new(120.0, 0.0), Point::new(120.0, 40.0), Point::new(0.0, 40.0)]);
    // Shift-click on the other frame's only selected corner deselects that type; the corner of the
    // first frame still nudges.
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 300.0, 30.0).with_mods(shift), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    assert_eq!(corners(&s, id)[1], Point::new(139.0, 9.0));
    // Deselect, then the same two selected again: they are selected whole, so the arrow keys move
    // them as objects.
    s.execute("select.none", &json!({})).unwrap();
    sel(&mut s, &[id, other]);
    assert!(!s.tool_claims_key(ToolKey::Left, v));
    // A click on empty canvas deselects; the arrow keys are then no longer the tool's.
    drag(&mut s, "directSelection", Point::new(600.0, 500.0), Point::new(600.0, 500.0));
    assert!(!s.tool_claims_key(ToolKey::Left, v));
}

/// `text.reshapeArea` with `items` moves several frames' anchors in one step, and fails whole.
#[test]
fn reshape_area_moves_the_anchors_of_several_frames() {
    let mut s = session();
    let a = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let b = area(&mut s, 300.0, 40.0, 120.0, 40.0, STORY);
    let n = undo_len(&s);
    let items = json!([{"id": a.0, "anchors": [[0, 2]]}, {"id": b.0, "anchors": [[0, 0], [0, 3]]}]);
    s.execute("text.reshapeArea", &json!({"items": items, "dx": -10, "dy": 5})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one step");
    assert_eq!(corners(&s, a)[2], Point::new(110.0, 45.0));
    assert_eq!(corners(&s, b), vec![Point::new(-10.0, 5.0), Point::new(120.0, 0.0), Point::new(120.0, 40.0), Point::new(-10.0, 45.0)]);
    for bad in [
        json!({"items": [], "dx": 1, "dy": 1}),
        json!({"items": {"id": a.0}, "dx": 1, "dy": 1}),
        json!({"items": [{"id": a.0, "anchors": [[0, 2]]}], "id": a.0, "dx": 1, "dy": 1}),
        json!({"items": [{"id": a.0, "anchors": [[0, 2]]}, {"id": a.0, "anchors": [[0, 1]]}], "dx": 1, "dy": 1}),
        // A bad item fails the whole step: the good one does not move either.
        json!({"items": [{"id": a.0, "anchors": [[0, 2]]}, {"id": b.0, "anchors": [[0, 9]]}], "dx": 1, "dy": 1}),
        json!({"items": [{"id": a.0, "anchors": [[0, 2]]}, {"anchors": [[0, 1]]}], "dx": 1, "dy": 1}),
    ] {
        assert!(s.execute("text.reshapeArea", &bad).is_err(), "{bad}");
    }
    assert_eq!(undo_len(&s), n + 1, "nothing more changed");
    assert_eq!(corners(&s, a)[2], Point::new(110.0, 45.0));
}

#[test]
fn a_resized_frame_reflows_its_thread() {
    let mut s = session();
    let a = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let b = area(&mut s, 300.0, 40.0, 120.0, 200.0, "");
    sel(&mut s, &[a, b]);
    s.execute("text.thread.create", &json!({})).unwrap();
    let rest = text(&s, b).plain_text().len();
    assert!(rest > 0, "the overflow flows on");
    // Bounding-box resize of the first frame to 160 × 100, as the Selection tool sends it.
    let m = Affine::translate((40.0, 40.0)) * Affine::scale_non_uniform(160.0 / 120.0, 100.0 / 40.0) * Affine::translate((-40.0, -40.0));
    let c = m.as_coeffs();
    s.execute("object.transform", &json!({"ids": [a.0], "matrix": c, "typeAreas": true})).unwrap();
    assert!(text(&s, b).plain_text().len() < rest, "the second frame holds less");
    assert_eq!(text(&s, a).plain_text().len() + text(&s, b).plain_text().len(), STORY.len());
}

#[test]
fn area_type_options_size_the_type_area() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    sel(&mut s, &[id]);
    let q = s.execute("text.areaOptions", &json!({})).unwrap();
    assert_eq!((q["width"].as_f64(), q["height"].as_f64()), (Some(120.0), Some(40.0)));
    let n = undo_len(&s);
    let r = s.execute("text.areaOptions", &json!({"width": 160, "height": 100})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(160.0), Some(100.0)));
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 160.0, 100.0));
    assert_eq!(text(&s, id).xf, Affine::translate((40.0, 40.0)));
    assert!(!layout(&s, id).overflow);
    // The dialog's OK sends the size back unchanged with the other options: only those change.
    s.execute("text.areaOptions", &json!({"width": 160, "height": 100, "inset": 4})).unwrap();
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 160.0, 100.0));
    assert_eq!(undo_len(&s), n + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 120.0, 40.0));
    // Type scaled 200%: sizes are in points on the page, along the type's axes.
    s.execute("object.scale", &json!({"sx": 200, "origin": [40, 40]})).unwrap();
    assert_eq!(s.execute("text.areaOptions", &json!({})).unwrap()["width"].as_f64(), Some(240.0));
    s.execute("text.areaOptions", &json!({"width": 300})).unwrap();
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 150.0, 40.0));
}

#[test]
fn reshape_area_takes_untrusted_params() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    let point = id_of(&s.execute("text.create", &json!({"x": 40, "y": 300, "text": "Point"})).unwrap());
    let rect = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 50, "height": 50})).unwrap());
    let n = undo_len(&s);
    for bad in [
        json!({}),
        json!({"anchors": [[0, 2]], "dx": 1, "dy": 1}),
        json!({"id": point.0, "anchors": [[0, 0]], "dx": 1, "dy": 1}),
        json!({"id": rect.0, "anchors": [[0, 0]], "dx": 1, "dy": 1}),
        json!({"id": 99_999, "anchors": [[0, 0]], "dx": 1, "dy": 1}),
        json!({"id": id.0, "dx": 1, "dy": 1}),
        json!({"id": id.0, "anchors": [], "dx": 1, "dy": 1}),
        json!({"id": id.0, "anchors": [["a", 1], [0], "x"], "dx": 1, "dy": 1}),
        // A malformed reference among good ones fails rather than moving only the good ones.
        json!({"id": id.0, "anchors": [[0, 2], [0, "3"]], "dx": 1, "dy": 1}),
        json!({"id": id.0, "anchors": [[0, 2], [0, 3, 1]], "dx": 1, "dy": 1}),
        json!({"id": id.0, "anchors": [[0, 9]], "dx": 1, "dy": 1}),
        json!({"id": id.0, "anchors": [[0, 1], [7, 0]], "dx": 1, "dy": 1}),
        json!({"id": id.0, "anchors": [[0, 2]], "dy": 1}),
        json!({"id": id.0, "anchors": [[0, 2]], "dx": "far", "dy": 1}),
        json!({"id": id.0, "anchors": [[0, 2]], "dx": 0, "dy": 1e300}),
        json!({"id": id.0, "anchors": [[0, 2]], "dx": -1e7, "dy": 0}),
    ] {
        assert!(s.execute("text.reshapeArea", &bad).is_err(), "{bad}");
    }
    assert_eq!(undo_len(&s), n, "nothing changed");
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 120.0, 40.0));
    // Listed twice, an anchor still moves once.
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 2], [0, 2]], "dx": 10, "dy": 5})).unwrap();
    assert_eq!(corners(&s, id)[2], Point::new(130.0, 45.0));
    assert_eq!(last_step(&s), "Reshape Type Area");
    // A frame collapsed to nothing lays out (everything overflows) without trouble.
    for m in [[0.0, 0.0, 0.0, 1.0, 40.0, 0.0], [1.0, 0.0, 0.0, 0.0, 0.0, 40.0], [0.0; 6]] {
        s.execute("object.transform", &json!({"ids": [id.0], "matrix": m, "typeAreas": true})).unwrap();
        assert!(layout(&s, id).overflow);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn reshape_area_is_a_registered_command() {
    let spec = cmd::find_command("text.reshapeArea").unwrap();
    assert_eq!(spec.label, "Reshape Type Area");
    assert!(spec.params.contains("anchors") && spec.params.contains("dx"));
    assert!(cmd::find_command("object.transform").unwrap().params.contains("typeAreas"));
    assert!(session().commands().iter().any(|c| c.id == "text.reshapeArea" && c.enabled));
}

/// The Discord report: type in a frame dragged with the Type tool, then the Selection tool. Its
/// bounding box resizes the type area (the text reflows at its size), it doesn't scale the type.
#[test]
fn type_in_a_dragged_frame_resizes_with_the_selection_tool() {
    let mut s = session();
    drag(&mut s, "type", Point::new(40.0, 40.0), Point::new(160.0, 80.0));
    let v = ViewInfo::default();
    s.tool_text(STORY, v).unwrap();
    s.select_tool("selection", v).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 120.0, 40.0));
    let lines = layout(&s, id).lines.len();
    drag(&mut s, "selection", Point::new(160.0, 80.0), Point::new(200.0, 140.0));
    assert_eq!(last_step(&s), "Resize Type Area");
    assert_eq!(frame(&s, id), Rect::new(0.0, 0.0, 160.0, 100.0));
    assert_eq!(text(&s, id).xf, Affine::translate((40.0, 40.0)), "the type isn't scaled");
    assert!(layout(&s, id).lines.len() > lines, "the text reflows into the larger area");
}

/// The type widget beside the selected type's bounding box (as the Selection tool shows it at
/// the default view).
fn widget(s: &Session) -> vectorcraft_tools::typewidget::TypeWidget {
    let st = s.doc().unwrap();
    let bx = s.transform_box(&st.selection.objects).unwrap();
    vectorcraft_tools::typewidget::TypeWidget::of(&st.doc, &st.selection, &bx, ViewInfo::default().zoom).unwrap()
}

fn double_click(s: &mut Session, p: Point) {
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods::default()), v).unwrap();
    }
}

/// Double-clicking the type widget converts point type to area type and back, each one undo
/// step, keeping the text, its styles and where it stands; the selection stays.
#[test]
fn the_type_widget_converts_point_and_area_type() {
    let mut s = session();
    let id = id_of(&s.execute("text.create", &json!({"x": 40, "y": 100, "size": 18, "text": "Two words"})).unwrap());
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 4, "end": 9, "size": 24})).unwrap();
    sel(&mut s, &[id]);
    let before = text(&s, id);
    let glyph = |t: &TextObject| t.xf * vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs[0].origin;
    let w = widget(&s);
    assert!(!w.area);
    let n = undo_len(&s);
    double_click(&mut s, w.at);
    assert_eq!(undo_len(&s), n + 1, "one step");
    assert_eq!(last_step(&s), "Convert To Area Type");
    let t = text(&s, id);
    assert!(matches!(t.kind, TextKind::Area { .. }));
    assert_eq!((t.plain_text(), &t.runs), (before.plain_text(), &before.runs), "the text and its styles stay");
    assert!(glyph(&t).distance(glyph(&before)) < 0.01, "the type stays where it was");
    assert!(!layout(&s, id).overflow);
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    // Now area type: a filled widget, and a double-click turns it back into point type.
    let w = widget(&s);
    assert!(w.area);
    double_click(&mut s, w.at);
    assert_eq!(undo_len(&s), n + 2);
    assert_eq!(last_step(&s), "Convert To Point Type");
    let t = text(&s, id);
    assert!(matches!(t.kind, TextKind::Point));
    assert_eq!(t.runs, before.runs);
    assert!(glyph(&t).distance(glyph(&before)) < 0.01);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), before);
}

#[test]
fn area_type_options_align_the_lines_vertically() {
    use vectorcraft_doc::VerticalAlign;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 200.0, 300.0, "Short story");
    sel(&mut s, &[id]);
    assert_eq!(s.execute("text.areaOptions", &json!({})).unwrap()["verticalAlign"], "top");
    let top = layout(&s, id).lines[0].baseline;
    let before = text(&s, id).cached_bounds;
    let n = undo_len(&s);
    let r = s.execute("text.areaOptions", &json!({"verticalAlign": "bottom"})).unwrap();
    assert_eq!(r["verticalAlign"], "bottom");
    assert_eq!(text(&s, id).area.vertical_align, VerticalAlign::Bottom);
    let l = layout(&s, id);
    let last = l.lines.last().unwrap();
    assert!((last.baseline + last.descent - 300.0).abs() < 1e-6);
    assert!(l.lines[0].baseline > top + 200.0);
    assert_ne!(text(&s, id).cached_bounds, before, "the cached bounds follow the text");
    assert_eq!((undo_len(&s), last_step(&s).as_str()), (n + 1, "Area Type Options"));
    s.execute("text.areaOptions", &json!({"verticalAlign": "center"})).unwrap();
    assert_eq!(text(&s, id).area.vertical_align, VerticalAlign::Center);
    // Unknown values are refused and change nothing.
    for bad in [json!({"verticalAlign": "middle"}), json!({"verticalAlign": 3}), json!({"verticalAlign": null})] {
        assert!(s.execute("text.areaOptions", &bad).is_err(), "{bad}");
    }
    assert_eq!(undo_len(&s), n + 2);
    assert_eq!(text(&s, id).area.vertical_align, VerticalAlign::Center);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id).area.vertical_align, VerticalAlign::Top);
    assert_eq!(layout(&s, id).lines[0].baseline, top);
    assert_eq!(text(&s, id).cached_bounds, before);
    assert!(cmd::find_command("text.areaOptions").unwrap().params.contains("verticalAlign?: top|center|bottom|justify"));
}

/// Area Type Options › Text Flow (#4978): `flow` fills the cells by columns (the default) or by
/// rows, is reported back, refuses other values and undoes.
#[test]
fn area_type_options_set_the_text_flow() {
    use vectorcraft_doc::TextFlow;
    let mut s = session();
    let id = area(&mut s, 0.0, 0.0, 420.0, 300.0, &"Words flow from cell to cell in order. ".repeat(40));
    sel(&mut s, &[id]);
    let r = s.execute("text.areaOptions", &json!({"rows": 2, "columns": 2, "gutter": 20})).unwrap();
    assert_eq!(r["flow"], "columns");
    // Where the second cell sits from the first.
    let second = |s: &Session| {
        let f = layout(s, id).frames;
        (f[1].x0 - f[0].x0, f[1].y0 - f[0].y0)
    };
    assert_eq!(second(&s), (0.0, 160.0), "by columns the second cell is below the first");
    let n = undo_len(&s);
    assert_eq!(s.execute("text.areaOptions", &json!({"flow": "rows"})).unwrap()["flow"], "rows");
    assert_eq!(text(&s, id).area.flow, TextFlow::Rows);
    assert_eq!(second(&s), (220.0, 0.0), "by rows the second cell is beside the first");
    let l = layout(&s, id);
    assert!(l.lines.iter().any(|li| li.region == 1 && li.x0 >= l.frames[1].x0 - 1e-6), "text reaches it");
    assert_eq!((undo_len(&s), last_step(&s).as_str()), (n + 1, "Area Type Options"));
    for bad in [json!({"flow": "diagonal"}), json!({"flow": "Rows"}), json!({"flow": 1}), json!({"flow": null})] {
        assert!(s.execute("text.areaOptions", &bad).is_err(), "{bad}");
    }
    assert_eq!((undo_len(&s), text(&s, id).area.flow), (n + 1, TextFlow::Rows));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((text(&s, id).area.flow, second(&s)), (TextFlow::Columns, (0.0, 160.0)));
    assert!(cmd::find_command("text.areaOptions").unwrap().params.contains("flow?: columns|rows"));
}

/// #3759: options that change nothing (the vertical alignment already set, or
/// `fitMinPercent` alone on a frame without Shrink Text) add no undo step and keep redo; a size
/// change with them still applies.
#[test]
fn unchanged_area_type_options_add_no_undo_step() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 200.0, 300.0, "Short story");
    sel(&mut s, &[id]);
    s.execute("text.areaOptions", &json!({"verticalAlign": "bottom"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.areaOptions", &json!({"verticalAlign": "center"})).unwrap();
    let n = undo_len(&s);
    let before = text(&s, id);
    s.execute("text.areaOptions", &json!({"verticalAlign": "center"})).unwrap();
    s.execute("text.areaOptions", &json!({"fitMinPercent": 40})).unwrap();
    assert_eq!(undo_len(&s), n, "no step for options already set");
    assert_eq!(text(&s, id), before);
    // A real change still counts, and a new width with an unchanged option too.
    s.execute("text.areaOptions", &json!({"verticalAlign": "center", "width": 180})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
}

#[test]
fn pen_edits_area_frame_and_direct_selection_reflows_it() {
    use vectorcraft_tools::Cursor;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    let view = ViewInfo::default();
    let left = Point::new(40.0, 90.0);
    s.select_tool("pen", view).unwrap();
    assert_eq!(s.cursor(left, Mods::default(), view), Cursor::PenAdd);
    let n = undo_len(&s);
    drag(&mut s, "pen", left, left);
    assert_eq!(corners(&s, id).len(), 5);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.cursor(left, Mods::default(), view), Cursor::PenDelete);

    let glyphs = |s: &Session| layout(s, id).glyphs.iter().map(|g| g.origin).collect::<Vec<_>>();
    let before = glyphs(&s);
    let inset = Point::new(125.0, 90.0);
    s.select_tool("directSelection", view).unwrap();
    for (kind, p) in [(PointerKind::Down, left), (PointerKind::Drag, inset)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), view).unwrap();
    }
    assert_ne!(glyphs(&s), before, "text reflows during the drag");
    s.pointer(&PointerEvent::new(PointerKind::Up, inset.x, inset.y), view).unwrap();
    assert_eq!(undo_len(&s), n + 2);
    let reshaped = corners(&s, id);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(glyphs(&s), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(corners(&s, id), reshaped);

    drag(&mut s, "pen", inset, inset);
    let corner = Point::new(40.0, 40.0);
    drag(&mut s, "pen", corner, corner);
    let triangle = corners(&s, id);
    assert_eq!(triangle.len(), 3);
    let remaining = text(&s, id).xf * triangle[0];
    assert_eq!(s.cursor(remaining, Mods::default(), view), Cursor::NotAllowed);
    let n = undo_len(&s);
    drag(&mut s, "pen", remaining, remaining);
    assert!(s.execute("path.removeAnchor", &json!({"id":id.0, "anchor":0})).is_err());
    assert_eq!(corners(&s, id), triangle);
    assert_eq!(undo_len(&s), n);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(corners(&s, id).len(), 4);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(corners(&s, id), triangle);
}

#[test]
fn pen_edits_area_frame_curve_with_direct_selection_handles() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    let p = Point::new(40.0, 90.0);
    drag(&mut s, "pen", p, p);
    let h = Point::new(60.0, 112.0);
    let view = ViewInfo::default();
    for (kind, at) in [(PointerKind::Down, p), (PointerKind::Drag, h), (PointerKind::Up, h)] {
        s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(Mods { alt: true, ..Mods::default() }), view).unwrap();
    }
    let anchor = |s: &Session| text(s, id).area_frame().unwrap().anchors().find(|(_, _, a)| near(a.p, p)).map(|(_, _, a)| *a).unwrap();
    assert!(near(anchor(&s).h_out, h));
    let frame_anchor = text(&s, id).area_frame().unwrap().anchors().position(|(_, _, a)| near(a.p, p)).unwrap();
    let requested = Point::new(60.0, 113.0);
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": frame_anchor, "which": "in", "x": requested.x, "y": requested.y, "independent": true}))
        .unwrap();
    assert!(near(anchor(&s).h_in, requested));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(anchor(&s).h_out, h));
    let next = Point::new(75.0, 115.0);
    let n = undo_len(&s);
    drag(&mut s, "directSelection", h, next);
    assert!(near(anchor(&s).h_out, next));
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(anchor(&s).h_out, h));
}

#[test]
fn text_frame_corner_widget_rounds_reflows_and_undoes() {
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    let widgets = |s: &Session| {
        let st = s.doc().unwrap();
        CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap()
    };
    let start = widgets(&s).visible().next().unwrap();
    let before = text(&s, id);
    let n = undo_len(&s);
    drag(&mut s, "directSelection", start, start + craft_geom::Vec2::new(20.0, 20.0));
    let rounded = text(&s, id);
    assert!(rounded.frame_corners.is_some());
    assert!(rounded.area_frame().unwrap().anchors().any(|(_, _, a)| a.has_in() || a.has_out()));
    assert_ne!(widgets(&s).visible().next().unwrap(), start);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(rounded.plain_text(), before.plain_text());
    let saved = serde_json::to_value(&rounded).unwrap();
    let loaded: TextObject = serde_json::from_value(saved).unwrap();
    assert_eq!(loaded.frame_corners, rounded.frame_corners);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(text(&s, id), rounded);
    let at = widgets(&s).visible().next().unwrap();
    drag(&mut s, "directSelection", at, at - craft_geom::Vec2::new(15.0, 15.0));
    assert_ne!(text(&s, id).area_frame(), rounded.area_frame());
}

#[test]
fn text_frame_radius_can_target_one_corner_and_be_removed() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 25})).unwrap();
    let rounded = text(&s, id);
    assert!(rounded.frame_corners.is_some());
    let frame = rounded.area_frame().unwrap();
    let lc = vectorcraft_doc::LiveCorners::new(&frame, rounded.frame_corners.as_deref()).unwrap();
    assert_eq!(lc.radius(0), 25.0);
    assert!((1..4).all(|corner| lc.radius(corner) == 0.0));
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 0})).unwrap();
    assert_eq!(text(&s, id).area_frame().unwrap().anchor_count(), 4);
}

#[test]
fn inserting_on_rounded_area_edge_keeps_other_corners_live() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 20})).unwrap();
    let anchors_before = text(&s, id).area_frame().unwrap().anchor_count();
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 2, "t": 0.5})).unwrap();
    assert_eq!(text(&s, id).area_frame().unwrap().anchor_count(), anchors_before + 1);
    let st = s.doc().unwrap();
    let node = st.doc.node(id).unwrap();
    assert!(text(&s, id).frame_corners.is_some());
    assert!(LiveCorners::of(node).unwrap().radius(0) > 0.0);
}

#[test]
fn removing_rounded_area_anchor_keeps_other_corners_live() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 12})).unwrap();
    let before = text(&s, id).frame_corners.as_deref().unwrap().clone();
    let uncut_count = match &before {
        vectorcraft_doc::LiveShape::Path { base, .. } => base.anchor_count(),
        _ => panic!("rounded area frame is stored as a path"),
    };
    s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 0})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert_eq!(live.base.anchor_count(), uncut_count - 1);
    assert_eq!(text(&s, id).area_frame().unwrap().anchor_count(), 6);
    assert!((0..3).all(|i| live.radius(i) > 0.0));
    assert!(text(&s, id).frame_corners.is_some());
}

#[test]
fn materializing_one_frame_corner_preserves_selection_of_another_corner() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
    let before = text(&s, id).area_frame().unwrap();
    let selected = before.subpaths[0].anchors[4].p;
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 4]], "mode": "set"})).unwrap();
    let target = before.subpaths[0].anchors[2].h_in + craft_geom::Vec2::new(3.0, 7.0);
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 2, "which": "in", "x": target.x, "y": target.y, "independent": true})).unwrap();
    let after = text(&s, id).area_frame().unwrap();
    let refs = s.doc().unwrap().selection.partial(id).unwrap();
    assert!(
        refs.iter().any(|(si, ai)| near(after.subpaths[*si].anchors[*ai].p, selected)),
        "selection follows the unaffected corner, not its renumbered source"
    );
    assert!(!refs.iter().any(|(si, ai)| near(after.subpaths[*si].anchors[*ai].p, before.subpaths[0].anchors[2].p)));
}

#[test]
fn changing_rounded_area_handle_keeps_other_corners_live() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 12})).unwrap();
    let anchor = text(&s, id).area_frame().unwrap().subpaths[0].anchors[0];
    let at = anchor.h_out + craft_geom::Vec2::new(3.0, 7.0);
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 0, "which": "out", "x": at.x, "y": at.y, "independent": true})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert_eq!(live.radius(0), 0.0, "the edited cut corner becomes editable geometry");
    assert!((1..4).all(|i| live.radius(i) > 0.0), "unaffected radii stay live: {:?}", (1..4).map(|i| live.radius(i)).collect::<Vec<_>>());
    let drawn = text(&s, id).area_frame().unwrap();
    assert!(near(drawn.subpaths[0].anchors[0].p, anchor.p), "handle-only edits preserve the drawn anchor");
    assert!(near(drawn.subpaths[0].anchors[0].h_out, at), "handle should remain at {at:?}, anchor={:?}", drawn.subpaths[0].anchors[0]);
}

#[test]
fn changing_one_rounded_handle_does_not_retrim_the_other_materialized_endpoint() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 1, "which": "out", "x": 200.0, "y": 70.0, "independent": true})).unwrap();
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 2, "which": "in", "x": 200.0, "y": 110.0, "independent": true})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1, 2], "radius": 12})).unwrap();
    let before = text(&s, id).area_frame().unwrap();
    let live = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let endpoints: Vec<_> = live.sources()[0].iter().enumerate().filter_map(|(ai, source)| (*source == 1).then_some(ai)).collect();
    assert_eq!(endpoints.len(), 2, "corner 1's cut has two drawn endpoints");
    let changed = endpoints[0];
    let untouched = endpoints[1];
    let target = before.subpaths[0].anchors[changed].h_out + craft_geom::Vec2::new(2.0, 3.0);

    s.execute("path.setHandle", &json!({"id": id.0, "anchor": changed, "which": "out", "x": target.x, "y": target.y, "independent": true})).unwrap();
    let after = text(&s, id).area_frame().unwrap();
    assert!(near(after.subpaths[0].anchors[changed].h_out, target));
    assert!(near(after.subpaths[0].anchors[untouched].h_in, before.subpaths[0].anchors[untouched].h_in));
    assert!(near(after.subpaths[0].anchors[untouched].h_out, before.subpaths[0].anchors[untouched].h_out));
}

#[test]
fn changing_rounded_area_incoming_handle_keeps_the_drawn_handle_position() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 12})).unwrap();
    let before = text(&s, id).area_frame().unwrap().subpaths[0].anchors[0];
    let requested = before.h_in + craft_geom::Vec2::new(0.0, 1.0);
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 0, "which": "in", "x": requested.x, "y": requested.y, "independent": true})).unwrap();

    let frame = text(&s, id).area_frame().unwrap();
    assert!(near(frame.subpaths[0].anchors[0].h_in, requested));
    let live = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert_eq!(live.radius(0), 0.0);
    assert!((1..4).all(|i| live.radius(i) > 0.0));
}

#[test]
fn setting_area_handle_moves_anchor_and_keeps_other_live_radii() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": 12})).unwrap();
    let at = Point::new(45.0, 45.0);
    let handle = Point::new(52.0, 61.0);
    s.execute(
        "path.setHandle",
        &json!({"id": id.0, "anchor": 0, "which": "out", "at": [at.x, at.y], "x": handle.x, "y": handle.y, "independent": true}),
    )
    .unwrap();
    let frame = text(&s, id).area_frame().unwrap();
    let anchor = frame.subpaths[0].anchors.iter().find(|a| near(a.p, at)).unwrap();
    assert!(near(anchor.h_out, handle));
    let live = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert!(live.radius(1) > 0.0);
}

#[test]
fn setting_rounded_area_handle_keeps_requested_anchor_kind_and_other_corners() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 12})).unwrap();
    s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": 0, "to": "corner"})).unwrap();
    let path = text(&s, id).area_frame().unwrap();
    // Conversion keeps the selected drawn-anchor index; the corresponding uncut vertex may
    // not be present in the recut outline.
    let ai = 0;
    let a = path.subpaths[0].anchors[ai];
    let target = a.p + craft_geom::Vec2::new(2.0, 3.0);
    s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": ai, "to": "smooth", "x": target.x, "y": target.y})).unwrap();
    let drawn = text(&s, id).area_frame().unwrap();
    assert!(drawn.subpaths[0].anchors[ai].has_in() && drawn.subpaths[0].anchors[ai].has_out());
    assert_eq!(drawn.subpaths[0].anchors[ai].kind, craft_geom::AnchorKind::Smooth);
    let live = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert_eq!(live.base.anchor_count(), 5);
    assert!((1..4).all(|i| live.radius(i) > 0.0));
}

#[test]
fn editing_a_rounded_handle_closes_an_open_area_frame() {
    let mut s = session();
    let path = s.execute("path.create", &json!({"d": "M40 40 L200 40 L200 140 L40 140"})).unwrap();
    let id = id_of(&s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY, "fit": "none"})).unwrap());
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10})).unwrap();
    let before = text(&s, id).area_frame().unwrap();
    assert!(!before.is_closed());
    let (si, ai, anchor) = before.anchors().find(|(_, _, a)| a.has_out()).unwrap();
    let target = anchor.h_out + craft_geom::Vec2::new(3.0, 5.0);

    s.execute("path.setHandle", &json!({"id": id.0, "subpath": si, "anchor": ai, "which": "out", "x": target.x, "y": target.y, "independent": true}))
        .unwrap();
    assert!(text(&s, id).area_frame().unwrap().is_closed());
}

#[test]
fn convert_anchor_applies_a_space_translation_to_an_open_area_frame() {
    let mut s = session();
    let path = s.execute("path.create", &json!({"d": "M40 40 L200 40 L200 140 L40 140"})).unwrap();
    let id = id_of(&s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY, "fit": "none"})).unwrap());
    let before = text(&s, id).area_frame().unwrap();
    let from = before.subpaths[0].anchors[0].p;
    let at = from + craft_geom::Vec2::new(10.0, 10.0);
    let handle = at + craft_geom::Vec2::new(20.0, 0.0);

    s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": 0, "to": "smooth", "at": [at.x, at.y], "x": handle.x, "y": handle.y})).unwrap();
    let frame = text(&s, id).area_frame().unwrap();
    assert!(frame.is_closed());
    assert!(near(frame.subpaths[0].anchors[0].p, at));
    assert!(near(frame.subpaths[0].anchors[0].h_out, handle));
}

#[test]
fn moving_rounded_area_anchor_with_path_command_keeps_corners_live() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 12})).unwrap();
    let path = text(&s, id).area_frame().unwrap();
    let anchor = path.subpaths[0].anchors[0];
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": anchor.p.x + 2.0, "y": anchor.p.y + 3.0})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert!((0..4).all(|i| live.radius(i) > 0.0));
}

#[test]
fn selected_frame_anchor_follows_its_source_after_a_move_recuts_the_frame() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
    let before = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let selected_source = before.sources()[0][4];
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 4]], "mode": "set"})).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 1, "x": 80, "y": 50})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    let refs = st.selection.partial(id).unwrap();
    assert!(refs.iter().any(|(si, ai)| live.sources()[*si][*ai] == selected_source), "selection follows its original base anchor");
}

#[test]
fn converting_rounded_area_through_point_drops_old_frame_corners() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 25})).unwrap();
    assert!(text(&s, id).frame_corners.is_some());
    s.execute("type.convertToPointType", &json!({"ids": [id.0]})).unwrap();
    assert!(text(&s, id).frame_corners.is_none());
    s.execute("type.convertToAreaType", &json!({"ids": [id.0]})).unwrap();
    let converted = text(&s, id);
    let bounds = converted.area_frame().unwrap().bounds().unwrap();
    assert!(converted.frame_corners.is_none());
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 5})).unwrap();
    assert_eq!(text(&s, id).area_frame().unwrap().bounds().unwrap(), bounds);
}

#[test]
fn direct_selection_rounds_only_picked_text_frame_corners() {
    use vectorcraft_doc::LiveCorners;
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    drag(&mut s, "directSelection", Point::new(40.0, 40.0), Point::new(40.0, 40.0));
    let widget = |s: &Session| {
        let st = s.doc().unwrap();
        CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().next().unwrap()
    };
    let at = widget(&s);
    drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(20.0, 20.0));
    let radii = |s: &Session| {
        let st = s.doc().unwrap();
        let lc = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
        (0..4).map(|i| lc.radius(i)).collect::<Vec<_>>()
    };
    let single = radii(&s);
    assert!(single[0] > 0.0);
    assert!(single[1..].iter().all(|r| *r == 0.0));
    let at = widget(&s);
    drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(5.0, 5.0));
    assert!(radii(&s)[0] > single[0], "a second drag retains the individual corner pick");
    assert!(radii(&s)[1..].iter().all(|r| *r == 0.0));

    let view = ViewInfo::default();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 200.0, 40.0).with_mods(Mods { shift: true, ..Mods::default() }), view).unwrap();
    }
    let at = widget(&s);
    let n = undo_len(&s);
    drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(5.0, 5.0));
    let several = radii(&s);
    assert!(several[0] > 0.0 && several[1] > 0.0);
    assert_eq!(&several[2..], &[0.0, 0.0]);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(radii(&s)[1], 0.0);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(radii(&s), several);
}

#[test]
fn deferred_corner_drag_keeps_the_selected_frame_sources() {
    use vectorcraft_doc::LiveCorners;
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    s.prefs.real_time_drawing = false;
    drag(&mut s, "directSelection", Point::new(40.0, 40.0), Point::new(40.0, 40.0));
    let view = ViewInfo::default();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 200.0, 140.0).with_mods(Mods { shift: true, ..Mods::default() }), view).unwrap();
    }
    let st = s.doc().unwrap();
    let at = CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().next().unwrap();
    drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(20.0, 20.0));
    let live = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let picks = s.frame_corner_picks();
    let sources: std::collections::BTreeSet<_> = picks[0].1.iter().map(|(si, ai)| live.sources()[*si][*ai]).collect();
    assert_eq!(sources, [0, 2].into());
}

#[test]
fn cancelling_corner_drag_keeps_frame_anchor_selection() {
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    drag(&mut s, "directSelection", Point::new(40.0, 40.0), Point::new(40.0, 40.0));
    let before = s.frame_corner_picks();
    let st = s.doc().unwrap();
    let at = CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().next().unwrap();
    let view = ViewInfo::default();
    for (kind, p) in [(PointerKind::Down, at), (PointerKind::Drag, at + craft_geom::Vec2::new(20.0, 20.0))] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), view).unwrap();
    }
    s.tool_key(ToolKey::Escape, Mods::default(), view).unwrap();
    assert_eq!(s.frame_corner_picks(), before);
    assert!(s.tool_claims_key(ToolKey::Right, view));

    sel(&mut s, &[id]);
    for (kind, p) in [(PointerKind::Down, at), (PointerKind::Drag, at + craft_geom::Vec2::new(20.0, 20.0))] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), view).unwrap();
    }
    s.tool_key(ToolKey::Escape, Mods::default(), view).unwrap();
    assert!(s.frame_corner_picks().is_empty(), "a whole-frame selection must not revive old anchor picks");
}

#[test]
fn corner_drag_replaces_stale_picks_from_another_frame() {
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let a = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    let b = area(&mut s, 280.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[a]);
    drag(&mut s, "directSelection", Point::new(40.0, 40.0), Point::new(40.0, 40.0));
    sel(&mut s, &[b]);
    let st = s.doc().unwrap();
    let at = CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().next().unwrap();
    drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(20.0, 20.0));
    let picks = s.frame_corner_picks();
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].0, b);
    assert!(!picks[0].1.is_empty());
}

#[test]
fn whole_frame_shift_click_selects_one_corner_then_toggles_others() {
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for expected in [1, 2, 1] {
        let st = s.doc().unwrap();
        let widgets: Vec<_> = CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().collect();
        let at = widgets[usize::from(expected != 1 || !s.frame_corner_picks().is_empty())];
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(Mods { shift: true, ..Mods::default() }), view).unwrap();
        }
        assert_eq!(tool_frame_sources(&s, id).len(), expected);
    }
}

#[test]
fn corner_drag_initializes_whole_hidden_frames_and_keeps_them_unchanged() {
    use vectorcraft_tools::corners::CornerWidgets;
    for live in [true, false] {
        let mut s = session();
        s.prefs.real_time_drawing = live;
        let a = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        let b = area(&mut s, 300.0, 40.0, 4.0, 4.0, STORY);
        sel(&mut s, &[a, b]);
        let before = text(&s, b);
        let st = s.doc().unwrap();
        let at = CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().next().unwrap();
        drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(20.0, 20.0));
        assert_eq!(text(&s, b), before, "hidden widgets must not become radius targets");
        let picks = s.frame_corner_picks();
        assert_eq!(picks.len(), 2);
        assert_eq!(picks.iter().find(|(id, _)| *id == b).unwrap().1.len(), 4);
        let before = text(&s, b).area_frame().unwrap();
        s.tool_key(ToolKey::Right, Mods::default(), ViewInfo::default()).unwrap();
        let after = text(&s, b).area_frame().unwrap();
        assert!(after.bounds().unwrap().x0 > before.bounds().unwrap().x0, "the next anchor nudge remains available");
    }
}

#[test]
fn live_anchor_removal_closes_open_area_frames_and_undo_restores_them() {
    for curvature in [false, true] {
        let mut s = session();
        let path = s.execute("path.create", &json!({"d": "M40 40 L200 40 L200 140 L40 140"})).unwrap();
        let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY})).unwrap();
        let id = id_of(&made);
        s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": 0, "kind": "chamfer"})).unwrap();
        let original = text(&s, id);
        assert!(!original.area_frame().unwrap().subpaths[0].closed);
        let history = undo_len(&s);
        s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 1, "curvature": curvature})).unwrap();
        let after = text(&s, id);
        assert_eq!(after.area_frame().unwrap().anchor_count(), 3);
        assert!(after.area_frame().unwrap().subpaths[0].closed);
        assert!(s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 1})).is_err());
        assert_eq!(text(&s, id), after);
        assert_eq!(undo_len(&s), history + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s, id), original);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(text(&s, id), after);
    }
}

#[test]
fn corner_drag_keeps_picks_on_a_frame_without_widgets() {
    use vectorcraft_tools::corners::CornerWidgets;
    let mut s = session();
    let a = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    let b = area(&mut s, 300.0, 40.0, 4.0, 4.0, STORY);
    sel(&mut s, &[a]);
    drag(&mut s, "directSelection", Point::new(40.0, 40.0), Point::new(40.0, 40.0));
    let view = ViewInfo::default();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 300.0, 40.0).with_mods(Mods { shift: true, ..Mods::default() }), view).unwrap();
    }
    assert_eq!(s.frame_corner_picks().len(), 2);
    let st = s.doc().unwrap();
    let at = CornerWidgets::of(&st.doc, &st.selection, 1.0, true).unwrap().visible().next().unwrap();
    drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(20.0, 20.0));
    let picks = s.frame_corner_picks();
    assert_eq!(picks.len(), 2);
    assert!(picks.iter().any(|(id, refs)| *id == b && !refs.is_empty()));
}

#[test]
fn rounded_area_frame_keeps_live_corners_through_anchor_moves_and_noops() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 20})).unwrap();
    let rounded = text(&s, id);
    let n = undo_len(&s);
    assert!(s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 0], [0, 999]], "dx": 10, "dy": 5})).is_err());
    assert_eq!(text(&s, id), rounded);
    assert_eq!(undo_len(&s), n);
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 0]], "dx": 0, "dy": 0})).unwrap();
    assert_eq!(text(&s, id), rounded);
    assert_eq!(undo_len(&s), n);

    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 0]], "dx": 10, "dy": 5})).unwrap();
    let moved = text(&s, id);
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert!(live.radius(0) > 0.0);
    assert!(moved.frame_corners.is_some());
    assert_ne!(moved.area_frame(), rounded.area_frame());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), rounded);
}

#[test]
fn selected_area_anchor_limits_corner_command_and_relative_mode_is_saved() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert!(live.radius(0) > 0.0);
    assert!((1..4).all(|i| live.radius(i) == 0.0));
    s.execute("object.setLiveShape", &json!({"id": id.0, "relativeRadii": true, "radius": 15})).unwrap();
    let st = s.doc().unwrap();
    assert!(LiveCorners::of(st.doc.node(id).unwrap()).unwrap().radii_relative());
}

#[test]
fn first_area_corner_radius_can_be_created_in_relative_mode() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "relativeRadii": true, "radius": 15})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert!(live.radii_relative());
    assert!((0..4).all(|i| live.drawn_radius(i) > 0.0));
}

#[test]
fn selected_frame_corners_stay_selected_after_the_outline_is_recut() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 3]], "mode": "set"})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
    let st = s.doc().unwrap();
    let live = LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    assert!(live.radius(1) > 10.0 && live.radius(3) > 10.0);
    assert_eq!(live.radius(0), 0.0);
    assert_eq!(live.radius(2), 0.0);
}

#[test]
fn selected_frame_anchors_follow_their_source_after_a_handle_recut() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 4]], "mode": "set"})).unwrap();
    let before = s.doc().unwrap();
    let live = vectorcraft_doc::LiveCorners::of(before.doc.node(id).unwrap()).unwrap();
    let selected_source = live.sources()[0][4];
    let selected_vertex = live.base.anchors().nth(selected_source).unwrap().2.p;
    let selected_radius = live.radius(selected_source);
    let handle = text(&s, id).area_frame().unwrap().subpaths[0].anchors[1].h_out + craft_geom::Vec2::new(3.0, 7.0);
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 1, "which": "out", "x": handle.x, "y": handle.y, "independent": true})).unwrap();
    let after = s.doc().unwrap();
    let live = vectorcraft_doc::LiveCorners::of(after.doc.node(id).unwrap()).unwrap();
    // Baking a different cut inserts a base anchor, renumbering this source. Follow the
    // original uncut vertex, rather than assuming its numeric source index is permanent.
    let selected_source = live.base.anchors().position(|(_, _, a)| near(a.p, selected_vertex)).unwrap();
    assert_eq!(live.radius(selected_source), selected_radius);
    let expected: std::collections::BTreeSet<_> =
        live.sources()[0].iter().enumerate().filter_map(|(ai, source)| (*source == selected_source).then_some((0, ai))).collect();
    assert_eq!(after.selection.partial(id), Some(&expected));
}

#[test]
fn resizing_a_chamfered_text_frame_matches_the_requested_drawn_bounds() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let path = s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 100, "sides": 3})).unwrap();
    let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY, "size": 12})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 12, "kind": "chamfer"})).unwrap();
    let before = text(&s, id).area_frame().unwrap().bounds().unwrap();
    let target = (before.width() * 2.0, before.height() * 2.0);
    let options = s.execute("text.areaOptions", &json!({"id": id.0, "width": target.0, "height": target.1})).unwrap();
    let after = text(&s, id).area_frame().unwrap().bounds().unwrap();
    assert!(near(after.origin(), before.origin()), "the resize keeps the drawn top-left corner: {before:?} → {after:?}; options {options}");
    assert!((after.width() - target.0).abs() < 1e-6, "width: {} vs {}; options {options}", after.width(), target.0);
    assert!((after.height() - target.1).abs() < 1e-6, "height: {} vs {}; options {options}", after.height(), target.1);
    let live = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert_eq!(live.radius(0), 12.0, "the requested absolute radius stays live");
}

#[test]
fn deleting_a_rounded_triangle_anchor_cannot_reduce_its_uncut_contour_below_three() {
    let mut s = session();
    let path = s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 100, "sides": 3})).unwrap();
    let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 8})).unwrap();
    let before = text(&s, id).area_frame().unwrap();
    let history = undo_len(&s);
    let error = s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 0})).unwrap_err();
    assert!(error.to_string().contains("at least three anchors"), "{error}");
    assert_eq!(text(&s, id).area_frame().unwrap(), before);
    assert_eq!(undo_len(&s), history);
}

#[test]
fn deleting_an_anchor_that_pushes_an_unselected_frame_out_of_bounds_is_atomic() {
    let mut s = session();
    let path = s
        .execute("path.create", &json!({"d": "M3999000 0 C3999050 0 3999100 0 3999100 0 L0 0 L0 100 Z M100 200 L200 200 L200 300 L100 300 Z"}))
        .unwrap();
    let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": "x"})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [4], "radius": 10})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let before = text(&s, id).area_frame().unwrap();
    let history = undo_len(&s);
    let error = s.execute("path.removeAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 1, "curvature": true})).unwrap_err();
    assert!(error.to_string().contains("must stay within the canvas"), "{error}");
    assert_eq!(text(&s, id).area_frame().unwrap(), before);
    assert_eq!(undo_len(&s), history);
}

#[test]
fn text_scale_bake_keeps_the_drawn_rounded_frame() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 20})).unwrap();
    sel(&mut s, &[id]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 150, "origin": [0, 0]})).unwrap();
    let before = text(&s, id).area_frame().unwrap();
    s.execute("type.scaleTextAttributes", &json!({})).unwrap();
    let after = text(&s, id);
    assert!(after.frame_corners.is_some());
    let drawn = after.area_frame().unwrap();
    assert_eq!(before.anchor_count(), drawn.anchor_count());
    for ((_, _, old), (_, _, new)) in before.anchors().zip(drawn.anchors()) {
        assert!(near(old.p, new.p) && near(old.h_in, new.h_in) && near(old.h_out, new.h_out));
    }
}

#[test]
fn scale_text_attributes_is_disabled_when_a_live_frame_has_no_bakeable_scale() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 12})).unwrap();
    sel(&mut s, &[id]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "origin": [0, 0]})).unwrap();
    let before = text(&s, id);
    let history = undo_len(&s);
    let error = s.execute("type.scaleTextAttributes", &json!({})).unwrap_err();
    assert!(error.to_string().contains("no scale to bake"), "{error}");
    assert_eq!(text(&s, id), before);
    assert_eq!(undo_len(&s), history);
}

#[test]
fn text_frame_radius_command_uses_document_points_after_scaling() {
    use vectorcraft_doc::LiveCorners;
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 200, "origin": [0, 0]})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 10})).unwrap();
    let st = s.doc().unwrap();
    let radius = LiveCorners::of(st.doc.node(id).unwrap()).unwrap().radius(0);
    let scale = text(&s, id).xf.determinant().abs().sqrt();
    assert!((radius * scale - 10.0).abs() < 1e-6);
    let n = undo_len(&s);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 10})).unwrap();
    assert_eq!(undo_len(&s), n);
}

#[test]
fn recutting_text_corners_keeps_a_selected_straight_anchor() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 2]], "mode": "set"})).unwrap();
    let midpoint = text(&s, id).area_frame().unwrap().subpaths[0].anchors[1].p;
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10})).unwrap();
    let st = s.doc().unwrap();
    let frame = text(&s, id).area_frame().unwrap();
    let selected = st.selection.anchors.get(&id).unwrap();
    assert!(selected.iter().any(|(si, ai)| frame.subpaths.get(*si).and_then(|sp| sp.anchors.get(*ai)).is_some_and(|a| near(a.p, midpoint))));
}

#[test]
fn generic_frame_conversion_remaps_selected_sources() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 4]], "mode": "set"})).unwrap();
    let old_live = vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let vertex = old_live.base.anchors().nth(old_live.sources()[0][4]).unwrap().2.p;
    s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": 1, "to": "corner"})).unwrap();
    let st = s.doc().unwrap();
    let lc = vectorcraft_doc::LiveCorners::of(st.doc.node(id).unwrap()).unwrap();
    let sources: std::collections::BTreeSet<_> = st.selection.partial(id).unwrap().iter().map(|(si, ai)| lc.sources()[*si][*ai]).collect();
    let source = lc.base.anchors().position(|(_, _, a)| near(a.p, vertex)).unwrap();
    assert_eq!(sources, [source].into_iter().collect());
}

#[test]
fn relative_frame_width_resize_keeps_height_and_fractions() {
    let mut s = session();
    let path = s.execute("path.create", &json!({"d": "M0 100 L100 0 L200 100 Z"})).unwrap();
    let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("text.areaOptions", &json!({"id": id.0, "fit": "none"})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": 20, "relativeRadii": true})).unwrap();
    let before = text(&s, id).area_frame().unwrap().bounds().unwrap();
    let fraction = vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().radius(1);
    s.execute("text.areaOptions", &json!({"id": id.0, "width": 400})).unwrap();
    let after = text(&s, id).area_frame().unwrap().bounds().unwrap();
    assert!((after.width() - 400.0).abs() < 1e-6);
    assert!((after.height() - before.height()).abs() < 1e-6);
    assert!(near(after.origin(), before.origin()));
    let lc = vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert!(lc.radii_relative());
    assert_eq!(lc.radius(1), fraction);
}

#[test]
fn generic_frame_edit_checks_autoheight_after_fitting_in_document_space() {
    for (y, mode) in [
        (40.0, 0),
        (crate::MAX_COORD - 15.0, 0),
        (40.0, 1),
        (crate::MAX_COORD - 15.0, 1),
        (40.0, 2),
        (crate::MAX_COORD - 15.0, 2),
        (40.0, 3),
        (crate::MAX_COORD - 15.0, 3),
    ] {
        let mut s = session();
        let d = match mode {
            1 => "M0 0 L30 5 L60 0 L60 10 L0 10",
            2 | 3 => "M0 0 L100 0 L90 5 L100 10 L0 10 Z",
            _ => "M0 0 C0 5 60 0 60 0 L60 10 L0 10 Z",
        };
        let path = s.execute("path.create", &json!({"d": d})).unwrap();
        let made =
            s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY, "size": 12, "fit": "autoHeight"})).unwrap();
        let id = id_of(&made);
        if mode == 1 {
            s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": 0, "kind": "chamfer"})).unwrap();
        }
        s.execute("object.transform", &json!({"ids": [id.0], "matrix": [1, 0, 0, 1, 40, y]})).unwrap();
        sel(&mut s, &[]);
        let before = s.doc().unwrap().doc.clone();
        let history = undo_len(&s);
        let result = if mode == 1 {
            s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 1}))
        } else if mode == 2 {
            s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 2, "x": 140, "y": y + 5.0}))
        } else if mode == 3 {
            s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 2]], "dx": 10, "dy": 0}))
        } else {
            s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": 0, "to": "corner"}))
        };
        if y > crate::MAX_COORD / 2.0 {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("canvas"), "{error}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_len(&s), history);
        } else {
            result.unwrap();
            assert!(text(&s, id).area_frame().unwrap().bounds().unwrap().height() > 15.0, "the rectangular result must actually AutoHeight-fit");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
            s.execute("edit.redo", &json!({})).unwrap();
            assert!(text(&s, id).area_frame().unwrap().bounds().unwrap().height() > 15.0);
        }
    }
}

#[test]
fn generic_frame_conversion_keeps_the_drawn_endpoint_inside_the_canvas() {
    let mut s = session();
    let path = s.execute("path.create", &json!({"d": "M3999900 0 L3999700 100 L3999700 -100 Z"})).unwrap();
    let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": "Text"})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("text.areaOptions", &json!({"id": id.0, "fit": "none"})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 100})).unwrap();
    let anchor = text(&s, id).area_frame().unwrap().subpaths[0].anchors[0].p;
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": anchor.x + 120.0, "y": anchor.y})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let history = undo_len(&s);
    let expected = text(&s, id).area_frame().unwrap();
    s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": 0, "to": "corner"})).unwrap();
    let actual = text(&s, id).area_frame().unwrap();
    assert_eq!(actual.anchor_count(), expected.anchor_count());
    assert!(actual.anchors().zip(expected.anchors()).all(|((_, _, a), (_, _, b))| near(a.p, b.p)));
    let bounds = actual.bounds().unwrap();
    assert!([bounds.x0, bounds.y0, bounds.x1, bounds.y1].into_iter().all(|v| v.is_finite() && v.abs() <= crate::MAX_COORD));
    assert_eq!(undo_len(&s), history + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

fn tool_frame_sources(s: &Session, id: NodeId) -> std::collections::BTreeSet<usize> {
    let lc = vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let picks = s.frame_corner_picks();
    let refs = &picks.iter().find(|(picked_id, _)| *picked_id == id).unwrap().1;
    refs.iter().map(|(si, ai)| lc.sources()[*si][*ai]).collect()
}

#[test]
fn a_single_cut_endpoint_stays_picked_through_nudges_drags_and_cancellation() {
    for real_time in [false, true] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        s.prefs.show_handles_multiple_anchors = false;
        let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
        let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[2].p;
        drag(&mut s, "directSelection", at, at);
        let picked = s.frame_corner_picks();
        assert_eq!(picked, vec![(id, vec![(0, 2)])]);
        s.tool_key(ToolKey::Right, Mods::default(), ViewInfo::default()).unwrap();
        assert_eq!(s.frame_corner_picks(), picked);
        let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[2].p;
        drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(8.0, 5.0));
        assert_eq!(s.frame_corner_picks(), picked);
        let before = text(&s, id);
        let at = before.area_frame().unwrap().subpaths[0].anchors[2].p;
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), ViewInfo::default()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 8.0, at.y + 5.0), ViewInfo::default()).unwrap();
        s.tool_key(ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap();
        assert_eq!(s.frame_corner_picks(), picked);
        assert_eq!(text(&s, id), before);
    }
}

#[test]
fn insertion_closes_live_area_contours_and_retains_the_inserted_anchor() {
    for radius in [0.0, 10.0] {
        let mut s = session();
        let path = s.execute("path.create", &json!({"d": "M40 40 L200 40 L200 140 L40 140"})).unwrap();
        let made = s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY, "fit": "none"})).unwrap();
        let id = id_of(&made);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": radius, "kind": "chamfer"})).unwrap();
        let before = text(&s, id);
        let old_path = before.area_frame().unwrap();
        assert!(!old_path.subpaths[0].closed);
        let at = old_path.subpaths[0].segment(0).eval(0.5);
        let response = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
        let after = text(&s, id);
        let path = after.area_frame().unwrap();
        assert!(path.subpaths.iter().all(|sp| sp.closed));
        let index = response["anchor"].as_u64().unwrap() as usize;
        assert!(near(path.subpaths[0].anchors[index].p, at));
        let lc = vectorcraft_doc::LiveCorners::new(&path, after.frame_corners.as_deref()).unwrap();
        assert!((0..lc.base.anchor_count()).any(|i| lc.kind(i) == craft_geom::shapes::CornerKind::Chamfer));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s, id), before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(text(&s, id), after);
    }
}

#[test]
fn corner_edits_skip_perspective_text_frames_even_in_a_mixed_selection() {
    let mut s = session();
    let projected = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    let plain = area(&mut s, 300.0, 40.0, 160.0, 100.0, STORY);
    s.execute("perspective.attach", &json!({"ids": [projected.0], "plane": "right"})).unwrap();
    let before = s.doc().unwrap().doc.node(projected).unwrap().clone();
    let history = undo_len(&s);
    s.execute("object.setLiveShape", &json!({"id": projected.0, "radius": 20})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(projected), Some(&before));
    assert_eq!(undo_len(&s), history);
    s.execute("object.setLiveShape", &json!({"ids": [projected.0, plain.0], "radius": 20})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(projected), Some(&before));
    assert!(text(&s, plain).frame_corners.is_some());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(projected), Some(&before));
    assert!(text(&s, plain).frame_corners.is_none());
}

#[test]
fn corner_properties_preserve_picks_across_edits_but_not_undo_or_unrelated_edits() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    drag(&mut s, "directSelection", Point::new(200.0, 40.0), Point::new(200.0, 40.0));
    for params in [
        json!({"radius": 8}),
        json!({"radius": 0}),
        json!({"radius": 12}),
        json!({"relativeRadii": true}),
        json!({"kind": "chamfer"}),
        json!({"relativeRadii": false}),
    ] {
        let mut params = params;
        params["id"] = json!(id.0);
        params["corners"] = json!([1]);
        s.execute("object.setLiveShape", &params).unwrap();
        assert_eq!(tool_frame_sources(&s, id), [1].into(), "the same corner stays selected");
    }
    let picks = s.frame_corner_picks();
    assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "radius": "invalid"})).is_err());
    assert_eq!(s.frame_corner_picks(), picks, "a rejected command preserves valid picks");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.frame_corner_picks().is_empty(), "undo invalidates the old tool picks");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.frame_corner_picks().is_empty(), "redo does not revive stale picks");
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": 6})).unwrap();
    assert!(s.frame_corner_picks().is_empty(), "a later corner command cannot revive stale picks");
}

#[test]
fn a_corner_property_edit_of_other_art_does_not_refresh_frame_picks() {
    let mut s = session();
    let other = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 80, "height": 80})).unwrap()["id"].clone();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    sel(&mut s, &[id]);
    drag(&mut s, "directSelection", Point::new(200.0, 40.0), Point::new(200.0, 40.0));
    assert_eq!(tool_frame_sources(&s, id), [1].into());
    s.execute("object.setLiveShape", &json!({"id": other, "radius": 10})).unwrap();
    assert!(s.frame_corner_picks().is_empty(), "an unrelated edit retains normal invalidation");
}

#[test]
fn corner_radius_preview_tracks_sources_and_escape_restores_exact_picks() {
    use vectorcraft_tools::corners::CornerWidgets;
    for real_time in [true, false] {
        for cancel in [true, false] {
            let mut s = session();
            let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
            s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
            s.prefs.real_time_drawing = real_time;
            let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[2].p;
            drag(&mut s, "directSelection", at, at);
            let before = s.frame_corner_picks();
            assert_eq!(tool_frame_sources(&s, id), [1].into());
            let st = s.doc().unwrap();
            let widget = CornerWidgets::of(&st.doc, &st.selection, 1.0, true)
                .unwrap()
                .visible()
                .min_by(|a, b| a.distance(Point::new(200.0, 40.0)).total_cmp(&b.distance(Point::new(200.0, 40.0))))
                .unwrap();
            let end = widget + craft_geom::Vec2::new(100.0, -100.0);
            for (kind, p) in [(PointerKind::Down, widget), (PointerKind::Drag, end)] {
                s.pointer(&PointerEvent::new(kind, p.x, p.y), ViewInfo::default()).unwrap();
            }
            assert_eq!(tool_frame_sources(&s, id), [1].into(), "preview marks the original source corner");
            if cancel {
                s.tool_key(ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap();
                assert_eq!(s.frame_corner_picks(), before, "Escape restores exact drawn references");
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, end.x, end.y), ViewInfo::default()).unwrap();
                assert_eq!(tool_frame_sources(&s, id), [1].into());
                let lc = vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
                assert_eq!(lc.radius(1), 0.0, "the drag actually removed the rounding");
            }
        }
    }
}

#[test]
fn overflowing_local_frame_radius_is_rejected_without_a_history_or_selection_change() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.edit("Scale fixture", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("area fixture") };
        t.xf *= Affine::scale(0.1);
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[id]);
    drag(&mut s, "directSelection", Point::new(40.0, 40.0), Point::new(40.0, 40.0));
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let picks = s.frame_corner_picks();
    let history = undo_len(&s);
    assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 1e308})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.frame_corner_picks(), picks);
    assert_eq!(undo_len(&s), history);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 1e100})).unwrap();
    let t = text(&s, id);
    let encoded = serde_json::to_string(&t).unwrap();
    let restored = serde_json::from_str::<TextObject>(&encoded).unwrap();
    assert_eq!(restored.frame_corners, t.frame_corners);
    assert_eq!(restored.kind, t.kind);
    assert_eq!(restored.xf, t.xf);
    assert_eq!(restored.plain_text(), t.plain_text());
}

#[test]
fn moving_an_anchor_closes_an_open_frame_and_history_restores_it() {
    for radius in [0.0, 10.0] {
        let mut s = session();
        let path = s.execute("path.create", &json!({"d": "M40 40 L200 40 L200 140 L40 140"})).unwrap();
        let id = id_of(&s.execute("text.createInPath", &json!({"path": path["id"], "mode": "area", "text": STORY, "fit": "none"})).unwrap());
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": radius, "kind": "chamfer"})).unwrap();
        let before = text(&s, id);
        assert!(!before.area_frame().unwrap().is_closed());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        let old = before.area_frame().unwrap().subpaths[0].anchors[1].p;
        s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 1, "x": old.x + 8.0, "y": old.y + 4.0})).unwrap();
        let after = text(&s, id);
        let frame = after.area_frame().unwrap();
        assert!(frame.is_closed());
        let mid = frame.subpaths[0].segment(frame.subpaths[0].segment_count() - 1).eval(0.5);
        assert!(frame.nearest(mid).unwrap().4 < 1e-6, "the closing side is an editable segment");
        assert!(!s.doc().unwrap().selection.anchors.get(&id).unwrap().is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s, id), before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(text(&s, id), after);
    }
}

#[test]
fn dragging_an_initially_unselected_rounded_frame_keeps_one_exact_pick() {
    for real_time in [false, true] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        s.prefs.show_handles_multiple_anchors = false;
        let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
        sel(&mut s, &[]);
        let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[2].p;
        drag(&mut s, "directSelection", at, at + craft_geom::Vec2::new(8.0, 5.0));
        assert_eq!(s.frame_corner_picks(), vec![(id, vec![(0, 2)])]);
    }
}

#[test]
fn a_corner_kind_round_trip_keeps_the_exact_drawn_endpoint_picked() {
    use vectorcraft_tools::corners::CornerWidgets;
    for real_time in [false, true] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
        let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[2].p;
        drag(&mut s, "directSelection", at, at);
        let picks = s.frame_corner_picks();
        let before = text(&s, id);
        let st = s.doc().unwrap();
        let widget = CornerWidgets::of(&st.doc, &st.selection, 1.0, true)
            .unwrap()
            .with_frame_picks(&st.doc, &picks)
            .visible_on()
            .find(|(_, _, picked)| *picked)
            .unwrap()
            .1;
        s.pointer(&PointerEvent::new(PointerKind::Down, widget.x, widget.y), ViewInfo::default()).unwrap();
        for key in [ToolKey::Up, ToolKey::Down] {
            s.tool_key(key, Mods::default(), ViewInfo::default()).unwrap();
        }
        assert_eq!(s.frame_corner_picks(), picks, "returning to the original preview layout restores exact picks");
        s.pointer(&PointerEvent::new(PointerKind::Up, widget.x, widget.y), ViewInfo::default()).unwrap();
        assert_eq!(s.frame_corner_picks(), picks, "commit keeps the exact endpoint");
        assert_eq!(text(&s, id), before);
    }
}

#[test]
fn cancelling_a_corner_property_scope_restores_exact_picks_and_the_next_edit() {
    for nested in [false, true] {
        let mut s = session();
        let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
        let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[2].p;
        drag(&mut s, "directSelection", at, at);
        let before = text(&s, id);
        let picks = s.frame_corner_picks();
        let outer = nested.then(|| s.begin_undo_scope().unwrap());
        let scope = s.begin_undo_scope().unwrap();
        for radius in [0, 8, 0] {
            s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": radius})).unwrap();
        }
        s.end_undo_scope(scope, true);
        assert_eq!(text(&s, id), before);
        assert_eq!(s.frame_corner_picks(), picks);
        s.tool_key(ToolKey::Right, Mods::default(), ViewInfo::default()).unwrap();
        assert_ne!(text(&s, id), before, "the restored picks still drive the next keyboard edit");
        if let Some(outer) = outer {
            s.end_undo_scope(outer, false);
        }
    }
}

#[test]
fn an_external_contour_change_ends_a_frame_drag_before_indices_can_be_reused() {
    for (real_time, handle, preview, whole) in [
        (false, false, false, false),
        (true, false, false, false),
        (false, true, false, false),
        (true, true, false, false),
        (false, false, true, false),
        (true, false, true, false),
        (false, true, true, false),
        (true, true, true, false),
        (false, true, false, true),
        (true, true, false, true),
        (false, true, true, true),
        (true, true, true, true),
    ] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
        let path = text(&s, id).area_frame().unwrap();
        let at = path.subpaths[0].anchors[4].p;
        if whole {
            sel(&mut s, &[id]);
            s.select_tool("directSelection", ViewInfo::default()).unwrap();
            assert!(s.frame_corner_picks().is_empty());
        } else {
            drag(&mut s, "directSelection", at, at);
        }
        let at = if handle { path.subpaths[0].anchors[4].h_in } else { at };
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), ViewInfo::default()).unwrap();
        if preview {
            s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 8.0, at.y + 5.0), ViewInfo::default()).unwrap();
        }
        assert_eq!(s.in_interaction(), handle || preview);
        s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [0], "radius": 0})).unwrap();
        assert!(!s.in_interaction(), "the old contour indices cannot be replayed: handle={handle}, real_time={real_time}");
        if whole {
            assert!(s.frame_corner_picks().is_empty());
        } else {
            assert_eq!(tool_frame_sources(&s, id), [2].into(), "the original source stays picked after ending the gesture");
        }
        let after = text(&s, id);
        s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 16.0, at.y + 10.0), ViewInfo::default()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x + 16.0, at.y + 10.0), ViewInfo::default()).unwrap();
        assert_eq!(text(&s, id), after, "a later drag event cannot edit the newly numbered anchor");
    }
}

#[test]
fn unrelated_or_refused_corner_commands_do_not_end_a_frame_drag() {
    for unrelated in [false, true] {
        let mut s = session();
        let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 20})).unwrap();
        let other = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 100, "height": 100})).unwrap()["id"].clone();
        sel(&mut s, &[id]);
        let at = text(&s, id).area_frame().unwrap().subpaths[0].anchors[4].p;
        drag(&mut s, "directSelection", at, at);
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), ViewInfo::default()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 8.0, at.y + 5.0), ViewInfo::default()).unwrap();
        if unrelated {
            s.execute("object.setLiveShape", &json!({"id": other, "radius": 10})).unwrap();
        } else {
            assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "radius": -1})).is_err());
        }
        assert!(s.in_interaction());
        let before = text(&s, id);
        s.pointer(&PointerEvent::new(PointerKind::Drag, at.x + 16.0, at.y + 10.0), ViewInfo::default()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x + 16.0, at.y + 10.0), ViewInfo::default()).unwrap();
        assert_ne!(text(&s, id), before, "the unaffected drag still responds");
        assert_eq!(tool_frame_sources(&s, id), [2].into());
    }
}

#[test]
fn repeated_dormant_relative_radius_keeps_the_same_stored_value() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    let params = json!({"id": id.0, "corners": [1], "radius": 2, "relativeRadii": true});
    s.execute("object.setLiveShape", &params).unwrap();
    let first = text(&s, id).frame_corners.unwrap();
    s.execute("object.setLiveShape", &params).unwrap();
    assert_eq!(text(&s, id).frame_corners.as_deref(), Some(first.as_ref()));
}

#[test]
fn moving_an_opposite_vertex_keeps_a_single_rounded_endpoint_selected() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, STORY);
    s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [1], "radius": 20})).unwrap();
    sel(&mut s, &[id]);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]]})).unwrap();
    let frame = text(&s, id).area_frame().unwrap();
    let other = frame.subpaths[0].anchors[4].p;
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 4, "x": other.x + 2.0, "y": other.y + 2.0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.anchors[&id], std::collections::BTreeSet::from([(0, 2)]));
}
