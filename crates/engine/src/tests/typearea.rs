//! Resizing area type (#252): a bounding-box handle drag and Area Type Options size the type area
//! and the text reflows at its size; Direct Selection reshapes the frame by a corner or an edge.
//! Point type still scales. The type widget converts point type to area type and back.

use craft_geom::{Affine, Point, Rect};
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
fn painting_a_direct_selected_area_frame_preserves_character_styles() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 160.0, 100.0, "Frame test");
    let before = text(&s, id);
    s.execute("select.none", &json!({})).unwrap();

    // Pick the bottom edge, away from the text and from its frame handles.
    let edge = Point::new(120.0, 140.0);
    drag(&mut s, "directSelection", edge, edge);
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    s.execute("paint.setFill", &json!({"color":"#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color":"#0000ff"})).unwrap();
    assert_eq!(text(&s, id).runs, before.runs);
    s.execute("select.none", &json!({})).unwrap();
    let preview = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 240, 180, Affine::IDENTITY, &Default::default());
    let fill = preview.pixel(120, 100);
    let stroke = preview.pixel(120, 140);
    assert!(fill[0] > fill[2], "the frame interior shows its red fill: {fill:?}");
    assert!(stroke[2] > stroke[0], "the frame edge shows its blue stroke: {stroke:?}");
}

fn pick_painted_frame(s: &mut Session) -> NodeId {
    let id = area(s, 40.0, 40.0, 160.0, 100.0, "Frame test");
    let edge = Point::new(120.0, 140.0);
    drag(s, "directSelection", edge, edge);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    id
}

#[test]
fn area_frame_controls_read_and_edit_the_frame_through_a_preview_and_commit() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let characters = text(&s, id).runs;
    // Paint commands take percentages, while the proxy reports a fraction.
    let percent = 50.0;
    s.begin_interaction("Fill opacity").unwrap();
    for value in [75.0, percent] {
        s.preview("paint.setFill", &json!({"opacity": value})).unwrap();
        assert_eq!(s.proxy_opacity(false), Some(value / 100.0));
    }
    s.commit_interaction().unwrap();
    s.execute("paint.setStroke", &json!({"opacity": percent / 2.0})).unwrap();
    assert_eq!(s.proxy_opacity(false), Some(0.5));
    assert_eq!(s.proxy_opacity(true), Some(0.25));

    s.begin_interaction("Stroke Weight").unwrap();
    for weight in [3.0, 6.0] {
        s.preview("stroke.set", &json!({"weight": weight})).unwrap();
        assert_eq!(s.shown_stroke().unwrap().width, weight, "the panel shows the frame stroke during a scrub");
        assert_eq!(text(&s, id).runs, characters);
    }
    s.commit_interaction().unwrap();
    let stroke = s.shown_stroke().unwrap();
    let before = s.gradient_edit_paints(false).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": false, "angle": 45})).unwrap();
    assert!(s.gradient_edit_paints(false).unwrap().all_paints_match(|p| matches!(p, vectorcraft_color::Paint::Gradient(_))));
    assert!(before != s.gradient_edit_paints(false).unwrap(), "the Gradient panel reads the paint it edited");
    assert_eq!(s.shown_stroke().unwrap(), stroke, "the fill edit does not change the frame stroke");
    assert_eq!(text(&s, id).runs, characters);

    s.execute("select.none", &json!({})).unwrap();
    sel(&mut s, &[id]);
    assert_eq!(s.proxy_opacity(false), None, "selecting the text again does not select the frame");
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    assert_ne!(text(&s, id).runs, characters, "ordinary text keeps its character targeting");
}

#[test]
fn dragging_an_area_frame_edge_keeps_its_paint_target_but_an_unrelated_edit_does_not() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let characters = text(&s, id).runs;
    let view = ViewInfo::default();
    for (kind, y) in [(PointerKind::Down, 140.0), (PointerKind::Drag, 152.0), (PointerKind::Drag, 164.0), (PointerKind::Up, 164.0)] {
        s.pointer(&PointerEvent::new(kind, 120.0, y), view).unwrap();
        assert_eq!(s.selected_area_frame_for_paint(), Some(id), "frame target survives {kind:?}");
    }
    assert!(frame(&s, id).height() > 100.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    assert_eq!(text(&s, id).runs, characters);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(s.selected_area_frame_for_paint(), None, "a separate edit invalidates the edge pick");
}

#[test]
fn a_global_swatch_updates_the_area_frame_even_under_a_geometry_effect() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Frame ink", "color": "#ff0000", "global": true})).unwrap();
    let id = pick_painted_frame(&mut s);
    s.execute("paint.setFill", &json!({"swatch": "Frame ink"})).unwrap();
    s.execute("swatch.edit", &json!({"name": "Frame ink", "color": "#00ff00"})).unwrap();
    let pixel = |s: &Session, x| {
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 300, 180, Affine::IDENTITY, &Default::default()).pixel(x, 100)
    };
    let green = pixel(&s, 120);
    assert!(green[1] > green[0] && green[1] > green[2], "the frame takes the updated swatch: {green:?}");
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id.0], "item": null, "params": {"moveH": 50}})).unwrap();
    let moved = pixel(&s, 220);
    assert!(moved[1] > moved[0] && moved[1] > moved[2], "the frame stays painted and moves with the effect: {moved:?}");
}

#[test]
fn transforms_move_frame_paint_in_document_space_and_respect_the_stroke_flag() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Scaling;

    let mut s = session();
    let id = pick_painted_frame(&mut s);
    s.execute("paint.editGradient", &json!({"stroke": false, "angle": 25})).unwrap();
    let mut node = s.doc().unwrap().doc.node(id).unwrap().clone();
    node.pin_gradients();
    let a = node.extras_if_any().unwrap().area_frame_appearance.as_mut().unwrap();
    let Paint::Gradient(g) = &a.fill().unwrap().paint else { panic!("expected a placed frame gradient") };
    let g = g.geom.unwrap();
    let initial_tile = Affine::translate((8.0, 13.0));
    let stroke = a.stroke_mut().unwrap();
    stroke.paint = Paint::Pattern { pattern: "Tile".into(), xf: initial_tile };
    let weight = stroke.width;
    let moved = Affine::translate((12.0, 14.0)) * Affine::scale(2.0);
    for enabled in [false, true] {
        let mut node = node.clone();
        node.transform(moved, Scaling { strokes: enabled, patterns: enabled, ..Default::default() });
        let a = node.extras().area_frame_appearance.as_ref().unwrap();
        let Paint::Gradient(fill) = &a.fill().unwrap().paint else { panic!("expected the frame gradient") };
        let placed = fill.geom.unwrap();
        assert!(near(placed.start, moved * g.start) && near(placed.end, moved * g.end));
        let stroke = a.stroke().unwrap();
        let Paint::Pattern { xf, .. } = stroke.paint else { panic!("expected the frame pattern") };
        assert_eq!(xf, if enabled { moved * initial_tile } else { initial_tile });
        assert_eq!(stroke.width, if enabled { weight * 2.0 } else { weight });
    }
}

#[test]
fn replay_keeps_frame_paint_separate_from_character_paint() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let runs = text(&s, id).runs;
    let start = s.journal.len();
    s.begin_interaction("Frame color").unwrap();
    s.preview("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.commit_interaction().unwrap();
    let entries = s.journal_for_action(start);
    let (cmd, params) = entries.iter().find(|(cmd, _)| cmd == "paint.setFill").unwrap();
    assert_eq!(params["areaFrame"], true);

    // Playback has no edge pick, and the selected frame can be in another document.
    let mut other = session();
    let target = area(&mut other, 40.0, 40.0, 160.0, 100.0, "Other area text");
    let before = text(&other, target).runs;
    sel(&mut other, &[target]);
    other.replay(cmd, params).unwrap();
    assert_eq!(text(&other, target).runs, before);
    let paint = other.doc().unwrap().doc.node(target).unwrap().area_frame_art().unwrap().appearance.fill_paint();
    assert_eq!(paint, s.doc().unwrap().doc.node(id).unwrap().area_frame_art().unwrap().appearance.fill_paint());

    // Older, unmarked actions still paint the characters even if an edge is currently picked.
    s.replay(cmd, &json!({"color": "#0000ff"})).unwrap();
    assert_ne!(text(&s, id).runs, runs);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().area_frame_art().unwrap().appearance.fill_paint(), paint);
}

#[test]
fn freeform_points_change_the_picked_frame_and_keep_the_pick() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let runs = text(&s, id).runs;
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "freeform"})).unwrap();
    let at = Point::new(80.0, 90.0);
    s.execute("paint.freeform.setPoint", &json!({"stroke": false, "index": 0, "at": [at.x, at.y]})).unwrap();
    assert_eq!(s.proxy_freeform(false).unwrap().0.points[0].at, at);
    assert_eq!(text(&s, id).runs, runs);
    assert_eq!(s.selected_area_frame_for_paint(), Some(id));
}

#[test]
fn frame_swap_and_default_do_not_change_the_characters() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let runs = text(&s, id).runs;
    let frame_appearance = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().area_frame_art().unwrap().appearance;
    let before = frame_appearance(&s);
    s.execute("paint.swap", &json!({})).unwrap();
    let swapped = frame_appearance(&s);
    assert_eq!(swapped.fill_paint(), before.stroke_paint());
    assert_eq!(swapped.stroke_paint(), before.fill_paint());
    assert_eq!(text(&s, id).runs, runs);
    assert_eq!(s.selected_area_frame_for_paint(), Some(id));
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(*frame_appearance(&s), vectorcraft_doc::Appearance::default_art());
    assert_eq!(text(&s, id).runs, runs);
}

#[test]
fn translucent_frame_paint_counts_as_transparent_art() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let transparent = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().shows_transparency();
    assert!(!transparent(&s));
    s.execute("paint.setFill", &json!({"opacity": 50})).unwrap();
    assert!(transparent(&s));
    s.execute("paint.setFill", &json!({"opacity": 100})).unwrap();
    assert!(!transparent(&s));
}

#[test]
fn action_replay_keeps_stroke_settings_and_gradient_points_on_the_frame() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let runs = text(&s, id).runs;
    let start = s.journal.len();
    s.begin_interaction("Frame stroke weight").unwrap();
    s.preview("stroke.set", &json!({"weight": 7})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "freeform"})).unwrap();
    s.execute("paint.freeform.setPoint", &json!({"stroke": false, "index": 0, "at": [80.0, 90.0]})).unwrap();

    let mut other = session();
    let target = area(&mut other, 40.0, 40.0, 160.0, 100.0, "Other area text");
    let other_runs = text(&other, target).runs;
    sel(&mut other, &[target]);
    other.execute("paint.setFill", &json!({"color": "#ff0000", "areaFrame": true})).unwrap();
    other.execute("paint.setStroke", &json!({"color": "#0000ff", "areaFrame": true})).unwrap();
    let entries = s.journal_for_action(start);
    for command in ["stroke.set", "paint.editGradient", "paint.freeform.setPoint"] {
        let (cmd, params) = entries.iter().find(|(cmd, _)| cmd == command).unwrap();
        assert_eq!(params["areaFrame"], true, "{command}");
        other.replay(cmd, params).unwrap();
    }
    let frame_art = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().area_frame_art().unwrap();
    let left = frame_art(&s, id);
    let right = frame_art(&other, target);
    assert_eq!(right.appearance.stroke().unwrap().width, 7.0);
    assert_eq!(left.appearance.fill_paint(), right.appearance.fill_paint());
    assert_eq!(text(&other, target).runs, other_runs);
    assert_eq!(text(&s, id).runs, runs);

    // Old actions without a frame marker still affect the characters even with an edge picked.
    s.replay("stroke.set", &json!({"weight": 3})).unwrap();
    assert_ne!(text(&s, id).runs, runs);
    let edge = Point::new(120.0, 140.0);
    drag(&mut s, "directSelection", edge, edge);
    s.replay("paint.editGradient", &json!({"stroke": false, "kind": "freeform"})).unwrap();
    drag(&mut s, "directSelection", edge, edge);
    s.replay("paint.freeform.setPoint", &json!({"stroke": false, "index": 0, "at": [83.0, 90.0]})).unwrap();
    assert_eq!(frame_art(&s, id).appearance, left.appearance);
}

#[test]
fn an_action_replays_a_single_frame_gradient_stop_without_an_edge_pick() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let linear = json!({"stroke": false, "kind": "linear"});
    s.execute("paint.editGradient", &linear).unwrap();
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"stroke": false, "stop": {"index": 0, "color": "#00ff00"}})).unwrap();
    let entries = s.journal_for_action(start);
    let (cmd, params) = entries.iter().find(|(cmd, _)| cmd == "paint.editGradient").unwrap();
    assert_eq!(params["areaFrame"], true);

    let mut other = session();
    let target = area(&mut other, 40.0, 40.0, 160.0, 100.0, "Other area text");
    let before = text(&other, target).runs;
    sel(&mut other, &[target]);
    other.execute("paint.setFill", &json!({"color": "#ff0000", "areaFrame": true})).unwrap();
    let mut linear = linear;
    linear["areaFrame"] = json!(true);
    other.execute("paint.editGradient", &linear).unwrap();
    assert_eq!(other.selected_area_frame_for_paint(), None);
    other.replay(cmd, params).unwrap();
    let fill = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().area_frame_art().unwrap().appearance.fill_paint();
    let final_frame = fill(&other, target);
    assert_eq!(final_frame, fill(&s, id));
    assert_eq!(text(&other, target).runs, before);

    let mut bad = params.clone();
    bad["angle"] = json!(45);
    assert!(other.replay(cmd, &bad).unwrap_err().to_string().contains("cannot be combined"));
    assert_eq!(fill(&other, target), final_frame);
}

#[test]
fn a_translucent_area_frame_uses_its_default_style_to_blend_with_the_backdrop() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 235, "height": 170})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ffff"})).unwrap();

    let style = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 0, "width": 60, "height": 60})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let fill_row = s.doc().unwrap().doc.node(style).unwrap().appearance.items.iter().position(|i| i.is_fill()).unwrap();
    s.execute("transparency.set", &json!({"item": fill_row, "blend": "multiply"})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style", "id": style.0})).unwrap();

    let id = pick_painted_frame(&mut s);
    let runs = text(&s, id).runs;
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(text(&s, id).runs, runs);
    s.execute("transparency.set", &json!({"item": null, "opacity": 50})).unwrap();
    let sample = |s: &Session| {
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 240, 180, Affine::IDENTITY, &Default::default()).pixel(120, 100)
    };
    let blended = sample(&s);
    s.execute("transparency.set", &json!({"item": null, "isolate": true})).unwrap();
    let isolated = sample(&s);
    assert!(blended[0] < isolated[0], "Multiply should darken against the cyan backdrop only without isolation: {blended:?} vs {isolated:?}");
}

#[test]
fn a_frame_gradient_stop_does_not_follow_the_character_gradient() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    s.execute("paint.editGradient", &json!({"id": id.0, "stroke": false, "kind": "linear", "angle": 30})).unwrap();
    let edge = Point::new(120.0, 140.0);
    drag(&mut s, "directSelection", edge, edge);
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "linear"})).unwrap();
    s.execute("paint.toggleActive", &json!({"fill": true})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_stop(), Some(0));
    s.execute("object.move", &json!({"dx": 10})).unwrap();
    assert_eq!(s.selected_area_frame_for_paint(), None);
    assert!(matches!(s.proxy_paints().0, vectorcraft_color::Paint::Gradient(_)), "the characters also have a gradient");
    assert_eq!(s.selected_stop(), None, "a newly shown character gradient has no selected stop");
}

#[test]
fn create_outlines_keeps_the_area_frame_as_separate_painted_art() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let frame = s.doc().unwrap().doc.node(id).unwrap().area_frame_art().unwrap();
    let result = s.execute("type.createOutlines", &json!({})).unwrap();
    let group = NodeId(result["ids"][0].as_u64().unwrap());
    let children = s.doc().unwrap().doc.node(group).unwrap().children().unwrap();
    let first = &children[0];
    assert!(children.len() > 1, "the group still has glyph artwork");
    assert_ne!(first.id, id, "the frame path gets its own document ID");
    assert_eq!(first.path_data(), frame.path_data());
    assert_eq!(first.appearance, frame.appearance);
}

#[test]
fn text_clipping_does_not_keep_the_painted_area_frame() {
    let mut s = session();
    let art = id_of(&s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 200, "height": 160})).unwrap());
    let id = pick_painted_frame(&mut s);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id.0], "item": null, "params": {"moveH": 20}})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let (clip, _) = vectorcraft_render::effects::reshaped_clip_outline(n).unwrap().unwrap();
    use craft_geom::Shape;
    assert!(clip.bounding_box().width() < frame(&s, id).width(), "a text clip still follows the glyphs");
    sel(&mut s, &[art, id]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    assert!(s.doc().unwrap().doc.node(id).unwrap().extras().area_frame_appearance.is_none());
    sel(&mut s, &[group]);
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().extras().area_frame_appearance.is_none(), "releasing the mask does not bring frame color back");
}

#[test]
fn exports_draw_the_area_frame_paint_under_live_type() {
    use vectorcraft_doc::Document;

    let mut s = session();
    let id = pick_painted_frame(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let doc: Document = (*s.doc().unwrap().doc).clone();
    let mut bare = doc.clone();
    bare.node_mut(id).unwrap().extras_mut().area_frame_appearance = None;
    fn svg(d: &Document) -> Vec<u8> {
        vectorcraft_svg::export(d, &Default::default()).into_bytes()
    }
    fn pdf(d: &Document) -> Vec<u8> {
        vectorcraft_pdf::export(d, &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() }).unwrap()
    }
    fn eps(d: &Document) -> Vec<u8> {
        let o = vectorcraft_eps::EpsOptions { region: Rect::new(0.0, 0.0, 240.0, 180.0), created: Some(0), ..Default::default() };
        vectorcraft_eps::export(d, &o, None, None).unwrap().bytes
    }
    fn ai(d: &Document) -> Vec<u8> {
        vectorcraft_eps::export_ai_editing(d, &vectorcraft_eps::AiEditingOptions { created: Some(0), ..Default::default() }).unwrap().program
    }
    type Export = fn(&Document) -> Vec<u8>;
    let exports: [(&str, Export); 4] = [("SVG", svg), ("PDF", pdf), ("EPS", eps), ("AI", ai)];
    for (name, export) in exports {
        assert_eq!(export(&bare), export(&bare), "{name} writes the same bytes each time");
        assert_ne!(export(&doc), export(&bare), "{name} writes the frame paint");
    }
}

#[test]
fn converting_area_type_to_point_type_drops_the_frame_paint() {
    let mut s = session();
    let id = pick_painted_frame(&mut s);
    let frame_paint = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().extras().area_frame_appearance.is_some();
    s.execute("select.none", &json!({})).unwrap();
    sel(&mut s, &[id]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    assert!(!frame_paint(&s), "point type has no frame to paint");
    s.execute("type.convertToAreaType", &json!({})).unwrap();
    assert!(!frame_paint(&s), "a new frame starts unpainted");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(frame_paint(&s), "undo brings the painted frame back");
}
