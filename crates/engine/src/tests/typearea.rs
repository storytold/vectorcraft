//! Resizing area type (#252): a bounding-box handle drag and Area Type Options size the type area
//! and the text reflows at its size; Direct Selection reshapes the frame by a corner or an edge.
//! Point type still scales. The type widget converts point type to area type and back.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind, TextKind, TextObject};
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

/// 12 pt area type of `story` in a 120 × 40 frame, all of it scaled by `by` about the page's origin.
fn scaled_area(by: f64, story: &str) -> (Session, NodeId) {
    let mut s = session();
    let id = area(&mut s, 0.0, 0.0, 120.0, 40.0, story);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    t.xf = Affine::scale(by);
    (s, id)
}

/// The bounds of the frame on the page.
fn page_frame(s: &Session, id: NodeId) -> Rect {
    text(s, id).area_frame().unwrap().bounds().unwrap()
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

/// A frame corner Shift-clicked beside a selected ruler guide moves with the guide, in one step, by
/// the arrow keys and by a drag, as a path's anchors do; without `guides` the guide stays.
#[test]
fn a_frame_corner_picked_beside_a_guide_moves_with_the_guide() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    s.execute("guide.add", &json!({"vertical": true, "pos": 500})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let guide = |s: &Session| s.doc().unwrap().doc.ruler_guides()[0].pos;
    let v = ViewInfo::default();
    s.select_tool("directSelection", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 160.0, 80.0).with_mods(Mods { shift: true, ..Mods::default() }), v).unwrap();
    }
    assert_eq!((s.doc().unwrap().selection.objects.as_slice(), super::selected_guides(&s)), ([id].as_slice(), vec![0]));
    let n = undo_len(&s);
    s.tool_key(ToolKey::Right, Mods::default(), v).unwrap();
    assert_eq!((undo_len(&s), last_step(&s).as_str()), (n + 1, "Reshape Type Area"));
    let moved = |x: f64, y: f64| vec![Point::ZERO, Point::new(120.0, 0.0), Point::new(x, y), Point::new(0.0, 40.0)];
    assert_eq!((corners(&s, id), guide(&s)), (moved(121.0, 40.0), 501.0));
    drag(&mut s, "directSelection", Point::new(161.0, 80.0), Point::new(181.0, 100.0));
    assert_eq!(undo_len(&s), n + 2, "one step");
    assert_eq!((corners(&s, id), guide(&s)), (moved(141.0, 60.0), 521.0));
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 2]], "dx": 4, "dy": 0})).unwrap();
    assert_eq!((corners(&s, id), guide(&s)), (moved(145.0, 60.0), 521.0));
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 2]], "dx": 4, "dy": 0, "guides": "yes"})).unwrap_err();
    assert_eq!((corners(&s, id), guide(&s)), (moved(145.0, 60.0), 521.0));
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!((corners(&s, id), guide(&s)), (moved(120.0, 40.0), 500.0));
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

/// The coordinate limit applies to a frame as it is on the page, not in the type's own space: a frame
/// scaled down reaches 5000 pt in each of the commands that reshape it, and one scaled up is refused
/// 5,000,000 pt out.
#[test]
fn a_scaled_frame_is_limited_on_the_page() {
    let on_page = |s: &Session, id: NodeId, want: Rect| {
        let got = page_frame(s, id);
        assert!(near(got.origin(), want.origin()) && near(Point::new(got.x1, got.y1), Point::new(want.x1, want.y1)), "{got:?} {want:?}");
    };
    let all = [[0, 0], [0, 1], [0, 2], [0, 3]];

    let (mut s, id) = scaled_area(0.001, "Area");
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": all, "dx": 5000, "dy": 0})).unwrap();
    on_page(&s, id, Rect::new(5000.0, 0.0, 5000.12, 0.04));
    // Widened as a bounding box: the frame takes the change, and the type keeps its size.
    s.execute("object.transform", &json!({"ids": [id.0], "matrix": [2, 0, 0, 1, 0, 0], "typeAreas": true})).unwrap();
    on_page(&s, id, Rect::new(10000.0, 0.0, 10000.24, 0.04));
    assert_eq!(text(&s, id).xf, Affine::scale(0.001));
    s.execute("text.areaOptions", &json!({"ids": [id.0], "width": 6000})).unwrap();
    on_page(&s, id, Rect::new(10000.0, 0.0, 16000.0, 0.04));

    // A size that would take the frame past the limit is an error, and the options given with it are
    // not set either.
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": all, "dx": 0, "dy": 9.5e5})).unwrap();
    let (n, before) = (undo_len(&s), text(&s, id));
    let e = s.execute("text.areaOptions", &json!({"ids": [id.0], "height": 100000, "inset": 2})).unwrap_err().to_string();
    assert!(e.contains("would reach past the canvas"), "{e}");
    assert_eq!((undo_len(&s), text(&s, id)), (n, before));

    // 5,000,000 pt out on the page, and 2,000,000,000 pt out in the type's own space, where the
    // layout holds no text.
    for (by, dx) in [(1000.0, 5e6), (0.001, 2e6)] {
        let (mut s, id) = scaled_area(by, "Area");
        let (n, before) = (undo_len(&s), text(&s, id));
        let e = s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": all, "dx": dx, "dy": 0})).unwrap_err().to_string();
        assert!(e.contains("would reach past the canvas"), "{by}: {e}");
        assert_eq!((undo_len(&s), text(&s, id)), (n, before), "{by}");
    }
}

/// A bounding box resize that would take a frame past either limit is an error. The type is not
/// scaled in its place, also when it is not selected and its copy is resized.
#[test]
fn a_frame_resized_out_of_reach_leaves_the_type_as_it_is() {
    // 4,800,000 pt wide on the page, and 2,400,000,000 pt wide in the type's own space.
    for (by, wider) in [(1000.0, 40.0), (1e-5, 2e7)] {
        for copy in [false, true] {
            let (mut s, id) = scaled_area(by, "Area");
            s.execute("select.none", &json!({})).unwrap();
            let (n, before) = (undo_len(&s), s.doc().unwrap().doc.clone());
            let p = json!({"ids": [id.0], "matrix": [wider, 0, 0, 1, 0, 0], "typeAreas": true, "copy": copy});
            let e = s.execute("object.transform", &p).unwrap_err().to_string();
            assert!(e.contains("would reach past the canvas"), "{by} {copy}: {e}");
            assert_eq!(undo_len(&s), n, "{by} {copy}");
            assert_eq!(s.doc().unwrap().doc, before, "{by} {copy}");
        }
    }
}

/// Auto Size fits a scaled frame wherever it is on the page, and stops at the page's coordinate limit.
#[test]
fn auto_size_of_a_scaled_frame_is_limited_on_the_page() {
    let all = [[0, 0], [0, 1], [0, 2], [0, 3]];
    let narrowed = |by: f64, dx: f64, dy: f64| {
        let (mut s, id) = scaled_area(by, STORY);
        s.execute("text.areaOptions", &json!({"ids": [id.0], "fit": "autoHeight"})).unwrap();
        s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": all, "dx": dx, "dy": dy})).unwrap();
        let before = page_frame(&s, id);
        s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 1], [0, 2]], "dx": -60.0 * by, "dy": 0})).unwrap();
        assert_eq!(text(&s, id).area.fit, vectorcraft_doc::AreaFit::AutoHeight, "{by}");
        (before, page_frame(&s, id), layout(&s, id).overflow)
    };
    // At 999,950 pt, the frame is 50,000 units from the end of the range the layout takes. Far out on
    // both axes, the frame still counts as a rectangle.
    for (dx, dy) in [(0.0, 5000.0), (0.0, 999_950.0), (800_000.0, 800_000.0)] {
        let (before, after, overflow) = narrowed(0.001, dx, dy);
        assert!(after.height() > before.height() * 1.5 && !overflow, "{before:?} {after:?}");
    }
    let (before, after, overflow) = narrowed(1000.0, 0.0, 3.85e6);
    assert!(after.height() >= before.height() && after.y1 <= vectorcraft_doc::MAX_COORD && overflow, "{before:?} {after:?}");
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

/// Resizing an area frame moves its placed gradient with the frame while character geometry and
/// styles keep their size. Undo restores the frame and its paint together.
#[test]
fn a_handle_resize_moves_the_type_path_gradient_without_scaling_characters() {
    let mut s = session();
    let id = area(&mut s, 40.0, 40.0, 120.0, 40.0, STORY);
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"start": [60, 50], "end": [130, 70], "stroke": false})).unwrap();
    let before = text(&s, id);
    let before_shape = s.doc().unwrap().doc.node(id).unwrap().type_path_shape().unwrap();
    sel(&mut s, &[id]);
    let from = frame(&s, id);
    drag(&mut s, "selection", Point::new(160.0, 80.0), Point::new(200.0, 140.0));
    let after = text(&s, id);
    let to = frame(&s, id);
    let xf = before.xf * Affine::scale_non_uniform(to.width() / from.width(), to.height() / from.height()) * before.xf.inverse();
    let mut expected = before_shape;
    expected.transform(xf, false);
    let actual = s.doc().unwrap().doc.node(id).unwrap().type_path_shape().unwrap();
    assert_eq!(actual.appearance, expected.appearance);
    assert_ne!(after.type_path_paint, before.type_path_paint);
    assert_eq!(after.xf, before.xf);
    assert_eq!(after.runs, before.runs);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), before);
}

/// The type a click at `p` hits and the types a small marquee around it touches, which agree.
fn picked(d: &Document, p: Point) -> Option<NodeId> {
    let hit = vectorcraft_doc::hit::hit_test(d, p, Default::default()).map(|h| h.leaf);
    let touched = vectorcraft_doc::hit::marquee(d, Rect::from_center_size(p, (1.0, 1.0)), None, true);
    assert_eq!(touched, hit.into_iter().collect::<Vec<_>>(), "a marquee as a click at {p:?}");
    hit
}

/// The box, in the document, of the glyph that starts at byte `at`.
fn glyph_box(t: &TextObject, at: usize) -> Rect {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let glyph = layout.glyphs.iter().find(|g| g.byte == at).unwrap();
    t.xf.transform_rect_bbox(craft_geom::Shape::bounding_box(&glyph.outline))
}

/// Letters above the frame of area type are picked line by line: the blank canvas past the end of a
/// short first line passes to the art behind, though the next line runs farther, and with a tight
/// leading the letters of the next line that reach above the frame there are picked.
#[test]
fn letters_above_the_frame_are_picked_as_far_as_their_line_goes() {
    for (leading, next_line_reaches_up) in [(48.0, false), (20.0, true)] {
        let mut s = session();
        let at = json!({"x": 100, "y": 200, "size": 40, "area": {"width": 400, "height": 200}, "text": "H\nHHHHHH"});
        let id = id_of(&s.execute("text.create", &at).unwrap());
        s.execute("text.setStyle", &json!({"ids": [id.0], "leading": leading})).unwrap();
        s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
        let t = text(&s, id);
        let (first, last) = (glyph_box(&t, 0), glyph_box(&t, 7));
        let frame_top = t.bounds().unwrap().y0;
        assert!((first.y1 - frame_top).abs() < 1.0, "setup: the first line stands on the frame's top edge");
        assert_eq!(last.y0 < frame_top - 5.0, next_line_reaches_up, "setup: the second line's letters");

        let d = &s.doc().unwrap().doc;
        assert_eq!(picked(d, Point::new(first.center().x, first.y0 + 1.0)), Some(id), "leading {leading}: on the first line");
        let past = Point::new(last.center().x, frame_top - 5.0);
        assert_eq!(picked(d, past), next_line_reaches_up.then_some(id), "leading {leading}: past its end");
        if next_line_reaches_up {
            // The caret goes to the letter clicked, not to the end of the line above it.
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
            assert!(vectorcraft_text::hit_byte(&layout, t.xf.inverse() * past) >= 7, "in the second line");
        }
    }
}

/// A letter above the frame is picked on its own stroke, the mitered corner included, and not past
/// its edge because of a wide stroke on another line.
#[test]
fn letters_above_the_frame_are_picked_on_their_own_stroke() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let at = json!({"x": 100, "y": 200, "size": 40, "area": {"width": 400, "height": 300}, "text": "H\nHHHHHH"});
    let id = id_of(&s.execute("text.create", &at).unwrap());
    s.execute("text.setStyle", &json!({"ids": [id.0], "leading": 150})).unwrap();
    s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
    let mut plain = text(&s, id);
    let style = plain.runs[0].style.clone();
    plain.runs = vec![vectorcraft_doc::TextRun::new("H\n", style.clone()), vectorcraft_doc::TextRun::new("HHHHHH", style)];
    let letter = glyph_box(&plain, 0);
    let beside = Point::new(letter.x1 + 20.0, letter.center().y);
    let corner = Point::new(letter.x0 - 25.0, letter.y0 - 25.0);
    assert!(beside.y < plain.bounds().unwrap().y0 - 5.0, "setup: above the frame");
    for (stroked_run, on_stroke) in [(0, true), (1, false)] {
        let mut t = plain.clone();
        t.runs[stroked_run].style.stroke = Paint::solid(Color::BLACK);
        t.runs[stroked_run].style.stroke_width = 60.0;
        let mut d = Document::new(800.0, 800.0);
        let type_id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(type_id, NodeKind::Text(Box::new(t)))).unwrap();
        assert_eq!(picked(&d, beside), on_stroke.then_some(type_id), "beside the letter, stroke on run {stroked_run}");
        assert_eq!(picked(&d, corner), on_stroke.then_some(type_id), "off its corner, stroke on run {stroked_run}");
    }
}

/// A letter above the frame is picked on an outward contour gradient that fills it, and not past its
/// edge because of such a fill on another line.
#[test]
fn letters_above_the_frame_are_picked_on_their_own_contour_fill() {
    use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = session();
    let at = json!({"x": 100, "y": 200, "size": 40, "area": {"width": 400, "height": 300}, "text": "H\nHHHHHH"});
    let id = id_of(&s.execute("text.create", &at).unwrap());
    s.execute("text.setStyle", &json!({"ids": [id.0], "leading": 150})).unwrap();
    s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
    let mut plain = text(&s, id);
    let style = plain.runs[0].style.clone();
    plain.runs = vec![vectorcraft_doc::TextRun::new("H\n", style.clone()), vectorcraft_doc::TextRun::new("HHHHHH", style)];
    let letter = glyph_box(&plain, 0);
    let beside = Point::new(letter.x1 + 20.0, letter.center().y);
    let ramp = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { distance: 30.0, direction: ContourDirection::Outward });
    let fill = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(ramp) }));
    for (filled_run, on_fill) in [(0, true), (1, false)] {
        let mut t = plain.clone();
        t.runs[filled_run].style.fill = fill.clone();
        let mut d = Document::new(800.0, 800.0);
        let type_id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(type_id, NodeKind::Text(Box::new(t)))).unwrap();
        assert_eq!(picked(&d, beside), on_fill.then_some(type_id), "contour fill on run {filled_run}");
    }
}

/// The miter spike at an acute corner of a letter above the frame, which reaches past the box of the
/// letter and its stroke, is picked by a click, a marquee and a loop, also in turned type and on type
/// placed by an uneven scale. The blank canvas as far out below the spike is not.
#[test]
fn miter_spikes_of_letters_above_the_frame_are_picked_where_they_paint() {
    use craft_geom::kurbo::{self, Shape};
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let at = json!({"x": 300, "y": 300, "size": 40, "area": {"width": 400, "height": 200}, "text": "V"});
    let id = id_of(&s.execute("text.create", &at).unwrap());
    s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
    let mut t = text(&s, id);
    let style = &mut t.runs[0].style;
    (style.stroke, style.stroke_width) = (Paint::solid(Color::BLACK), 100.0);

    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let outline = &layout.glyphs[0].outline;
    let letter = outline.bounding_box();
    let pen = kurbo::Stroke::new(100.0).with_join(kurbo::Join::Miter).with_miter_limit(10.0);
    let painted = kurbo::stroke(outline.iter(), &pen, &kurbo::StrokeOpts::default(), 0.01);
    let spike = Point::new(letter.x0 - 60.0, letter.y0 - 48.0);
    let below = Point::new(spike.x, letter.y1 - 2.0);
    assert_ne!(painted.winding(spike), 0, "setup: the spike paints 60 pt left of the letter");
    assert_eq!(painted.winding(below), 0, "setup: blank below it");

    let origin = t.xf.translation();
    let quarter_turn = Affine::rotate(std::f64::consts::FRAC_PI_2);
    for (turn, what) in [(Affine::IDENTITY, "upright"), (quarter_turn, "turned"), (Affine::scale_non_uniform(1.0, 2.0), "stretched")] {
        let xf = Affine::translate(origin) * turn;
        let mut d = Document::new(800.0, 800.0);
        let type_id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(type_id, NodeKind::Text(Box::new(TextObject { xf, ..t.clone() })))).unwrap();
        assert_eq!(picked(&d, xf * spike), Some(type_id), "{what}: on the spike");
        assert_eq!(picked(&d, xf * below), None, "{what}: below it");
        let around = [(-1.0, -1.0), (1.0, -1.0), (0.0, 1.0)].map(|(x, y)| xf * (spike + craft_geom::Vec2::new(x, y)));
        let strokes_only = vectorcraft_doc::hit::PathTouchOptions { ignore_fills: true, ..Default::default() };
        assert_eq!(vectorcraft_doc::hit::touched_by_loop(&d, &around, strokes_only), [type_id], "{what}: a loop that leaves out fills");
    }

    // The fill of the frame is not a stroke of the letters: by path only a click on it passes.
    t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::default_art()));
    let on_frame = t.xf * Point::new(letter.x1 + 150.0, 50.0);
    let mut d = Document::new(800.0, 800.0);
    let type_id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(type_id, NodeKind::Text(Box::new(t)))).unwrap();
    let hit = |path_only| {
        let opt = vectorcraft_doc::hit::HitOptions { path_only, ..Default::default() };
        vectorcraft_doc::hit::hit_test(&d, on_frame, opt).map(|h| h.leaf)
    };
    assert_eq!(hit(false), Some(type_id), "on the fill of the frame");
    assert_eq!(hit(true), None, "on that fill by path only");
}

/// Letters on an arch are picked where they stand above it, and the blank corner of the box around
/// them all is not.
#[test]
fn letters_on_an_arch_are_picked_along_it() {
    let mut s = session();
    let path = id_of(&s.execute("path.create", &json!({"d": "M100 300 C200 100 400 100 500 300"})).unwrap());
    let on_path = json!({"path": path.0, "mode": "onPath", "text": "HHHHHHHHHHHH", "size": 60, "at": [100, 300]});
    let id = id_of(&s.execute("text.createInPath", &on_path).unwrap());
    let t = text(&s, id);
    let arch = t.bounds().unwrap();
    let letters = t.xf.transform_rect_bbox(t.ink().flatten().unwrap());
    assert!(letters.y0 < arch.y0 - 20.0, "setup: the letters stand above the arch");
    let y = letters.y0 + 10.0;
    let d = &s.doc().unwrap().doc;
    assert_eq!(picked(d, Point::new(arch.center().x, y)), Some(id), "on the letters at the top");
    assert_eq!(picked(d, Point::new(arch.x0 + 10.0, y)), None, "above the start of the arch");
}

/// In a symbol whose clipping path grows by an effect, a click and a small marquee outside the
/// instance's box pick the instance inside the stem of a letter above the type's frame, and on ink
/// past the laid-out lines of turned type. The blank canvas between two stems picks nothing.
#[test]
fn letters_outside_the_frame_are_picked_where_they_paint_in_symbol_art() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    let mut s = session();
    let at = json!({"x": 0, "y": 0, "size": 200, "area": {"width": 900, "height": 200}, "text": "HHHH"});
    let id = id_of(&s.execute("text.create", &at).unwrap());
    s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
    let mut t = text(&s, id);
    t.xf = Affine::IDENTITY;
    let letter = glyph_box(&t, 3);
    let (stem, gap) = (Point::new(letter.x0 + 8.0, letter.y0 + 20.0), Point::new(letter.center().x, letter.y0 + 20.0));

    let raised = TextObject { xf: Affine::translate((100.0, 300.0)), ..t.clone() };
    // Only the feet of the letters are in the laid-out lines, so the rest is ink past them.
    let mut turned = TextObject { xf: Affine::translate((300.0, 100.0)) * Affine::rotate(std::f64::consts::FRAC_PI_4), ..t };
    let ink = turned.ink().unwrap();
    let feet = Rect::new(0.0, -10.0, letter.x1, 10.0);
    turned.cached_bounds = Some(feet);
    turned.cached_ink = Some((feet, ink));
    assert!(!raised.bounds().unwrap().contains(raised.xf * stem), "setup: above the frame");
    assert!(turned.bounds().unwrap().contains(turned.xf * stem), "setup: in the upright box of the turned frame");

    // An inline graphic that is filled only, after the letters and as high as they are.
    let square = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut graphic = raised.clone();
    let inline = vectorcraft_doc::InlineArt { bounds: Some(square), ..vectorcraft_doc::InlineArt::new("Square") };
    let style = graphic.runs[0].style.clone();
    graphic.runs.push(vectorcraft_doc::TextRun::inline(inline, style));
    crate::cmd::typecmd::refresh_bounds_for_first_frame(&mut graphic);
    let room = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &graphic).inlines[0].bounds;
    assert!(!graphic.bounds().unwrap().contains(graphic.xf * room.center()), "setup: the graphic is above the frame");

    let cases = [(raised, stem, "above the frame"), (turned, stem, "past the lines"), (graphic, room.center(), "in the filled graphic")];
    for (t, stem, what) in cases {
        let (stem, gap) = (t.xf * stem, t.xf * gap);
        let mut d = Document::new(1200.0, 1200.0);
        let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), fill);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
        let mask_path = craft_geom::shapes::rectangle(Rect::new(0.0, 1100.0, 10.0, 1110.0));
        let mut mask = Node::path(d.alloc_id(), mask_path, Default::default());
        let params = json!({"offset": 3000});
        mask.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(text)]);
        art.set_clips(true);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(art) });
        let instance = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(instance, NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY })).unwrap();
        let instance_box = d.node(instance).unwrap().geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(!instance_box.contains(stem), "setup: outside the instance's box");

        assert_eq!(picked(&d, stem), Some(instance), "{what}: in a stem");
        if what != "past the lines" {
            assert_eq!(picked(&d, gap), None, "{what}: between the stems");
        }
    }
}

/// A symbol of area type or type on a path alone is picked in the stem of a letter outside the frame
/// or away from the path, at the edge of its art, and not between the stems: moved, turned or
/// enlarged, in the art of another symbol and in a Repeat. Letters that only the upright box of a
/// turned frame holds are picked too when the instance turns the frame back.
#[test]
fn letters_at_the_edge_of_a_symbols_art_are_picked() {
    use std::sync::Arc;
    use vectorcraft_doc::{RepeatKind, RepeatSpec, Symbol};
    let mut s = session();
    let at = json!({"x": 100, "y": 300, "size": 200, "area": {"width": 900, "height": 200}, "text": "HHHH"});
    let id = id_of(&s.execute("text.create", &at).unwrap());
    s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
    let area = text(&s, id);
    let line = id_of(&s.execute("path.create", &json!({"d": "M100 300 L1000 300"})).unwrap());
    let along = json!({"path": line.0, "mode": "onPath", "text": "HHHH", "size": 200, "at": [100, 300]});
    let on_path = id_of(&s.execute("text.createInPath", &along).unwrap());
    let on_path = text(&s, on_path);

    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    let mut turned = area.clone();
    turned.transform(turn);
    let instance = |symbol: &str, xf| NodeKind::SymbolInstance { symbol: symbol.into(), xf };
    let mirror = |kind| {
        let source = vec![Arc::new(Node::new(NodeId(9000), kind))];
        NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Mirror { angle: 90.0, center: Point::new(3000.0, 0.0) }, source })
    };
    let (moved, large) = (Affine::translate((30.0, 40.0)), Affine::scale(2.0));
    let upended = Affine::rotate(std::f64::consts::FRAC_PI_2);
    // The type, what shows it, and the transform from the type as it is to where it is drawn.
    let cases = [
        (&area, instance("Type", moved), moved, "moved"),
        (&area, instance("Type", large), large, "enlarged"),
        (&area, instance("Type", upended), upended, "turned"),
        (&area, instance("Outer", moved), moved * large, "in another symbol"),
        (&area, mirror(instance("Type", moved)), moved, "in a repeat"),
        (&on_path, instance("Type", moved), moved, "on a path"),
        (&turned, instance("Type", turn.inverse()), turn.inverse(), "turned back"),
    ];
    for (t, kind, to_doc, what) in cases {
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let glyph = layout.glyphs.iter().find(|g| g.byte == 3).unwrap();
        let letter = craft_geom::Shape::bounding_box(&glyph.outline);
        let to_doc = to_doc * t.xf;
        let (stem, gap) = (to_doc * Point::new(letter.x0 + 8.0, letter.y0 + 20.0), to_doc * Point::new(letter.center().x, letter.y0 + 20.0));

        let mut d = Document::new(1200.0, 1200.0);
        let type_ = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
        d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(type_) });
        let outer = Node::new(d.alloc_id(), instance("Type", large));
        d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, kind)).unwrap();
        let shown = d.node(id).unwrap().geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(!shown.contains(stem), "setup, {what}: outside the box");

        assert_eq!(picked(&d, stem), Some(id), "{what}: in a stem");
        assert_eq!(picked(&d, gap), None, "{what}: between the stems");
        let drag = |p: Point| vectorcraft_doc::hit::touched_by_path(&d, &[p, p + craft_geom::Vec2::new(1.0, 1.0)], Default::default());
        assert_eq!(drag(stem), [id], "{what}: a drag in a stem");
        assert!(drag(gap).is_empty(), "{what}: a drag between the stems");
    }
}
