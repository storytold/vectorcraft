//! Rotated bounding boxes (#39): a rotation keeps the objects' angle, the bounding box and its
//! handles turn with them, sizes are measured along their own axes, and Reset Bounding Box squares
//! the box to the page again.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveCorners, Node, OrientedBox};
use vectorcraft_tools::bbox::Handle;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("../../../engine/src/tests/support/bboxrotate.rs");

fn angle(s: &Session, id: NodeId) -> f64 {
    s.doc().unwrap().doc.node(id).unwrap().bbox_angle
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// A 100 × 50 rectangle centred on (200, 200), selected and turned to 45°.
fn turned_rect(s: &mut Session) -> NodeId {
    let a = rect(s, 150.0, 175.0, 100.0, 50.0);
    sel(s, &[a]);
    s.execute("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
    a
}

#[test]
fn rotating_to_45_keeps_45() {
    let mut s = session();
    let n = undo_len(&s);
    let a = turned_rect(&mut s);
    assert_eq!(undo_len(&s), n + 2, "the rectangle, then one step for the rotation");
    // The panel's angle and the inspector's.
    let b = selection_box(&s);
    assert!(near(b.angle, 45.0) && near(angle(&s, a), 45.0), "{b:?}");
    assert!(near(s.execute("document.inspect", &json!({})).unwrap()["selectionRotation"].as_f64().unwrap(), 45.0));
    // The box hugs the rectangle: its own sides, its own centre.
    assert!(near(b.rect.width(), 100.0) && near(b.rect.height(), 50.0), "{b:?}");
    assert!(b.center().distance(Point::new(200.0, 200.0)) < 1e-6);
    // Absolute angles: entering 45 again changes nothing, 90 turns it by 45 more.
    s.execute("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
    assert!(near(angle(&s, a), 45.0));
    s.execute("object.rotate", &json!({"angle": 90, "absolute": true})).unwrap();
    assert!(near(angle(&s, a), 90.0));
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert!(near(b.width(), 50.0) && near(b.height(), 100.0), "{b:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(angle(&s, a), 45.0));
}

#[test]
fn handles_turn_with_the_object_and_scale_along_its_axes() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let b = selection_box(&s);
    // The Right handle sits on the turned box, 50 pt from the centre along 45° (up and right).
    let right = b.to_doc() * Handle::Right.pos(b.rect);
    let d = std::f64::consts::FRAC_1_SQRT_2 * 50.0;
    assert!(right.distance(Point::new(200.0 + d, 200.0 - d)) < 1e-6, "{right:?}");
    // Drag it 50 pt further out along the object's own x axis.
    let to = Point::new(right.x + d, right.y - d);
    let n = undo_len(&s);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    for (kind, p) in [(PointerKind::Down, right), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods::default()), v).unwrap();
    }
    assert_eq!(undo_len(&s), n + 1);
    // 150 × 50 along its own axes, still at exactly 45°, the left side where it was.
    assert_eq!(angle(&s, a), b.angle);
    let nb = selection_box(&s);
    assert!(near(nb.rect.width(), 150.0) && near(nb.rect.height(), 50.0), "{nb:?}");
    let left = |b: &OrientedBox| b.to_doc() * Handle::Left.pos(b.rect);
    assert!(left(&nb).distance(left(&b)) < 1e-6);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(selection_box(&s).rect.width(), 100.0));
}

fn live_polygon_angle(s: &Session, id: NodeId) -> f64 {
    let shape = s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap();
    let vectorcraft_doc::LiveShape::Polygon { xf, .. } = shape else { panic!("a live polygon") };
    let [x, y, ..] = xf.as_coeffs();
    -y.atan2(x).to_degrees()
}

#[test]
fn shift_rotation_step_is_opt_in_and_shared_by_the_four_rotation_tools() {
    let view = ViewInfo { smart_guides: false, ..Default::default() };
    let shift = Mods { shift: true, ..Mods::default() };
    let center = Point::new(300.0, 200.0);
    for tool in ["selection", "polygon", "rotate", "freeTransform"] {
        for (enabled, expected) in [(false, -45.0), (true, -30.0)] {
            let mut s = session();
            assert!(!s.prefs.polygon_shift_rotation, "the preference defaults to off");
            if enabled {
                s.execute("prefs.set", &json!({"key": "polygonShiftRotation", "value": true})).unwrap();
            }
            let id = id_of(&s.execute("shape.polygon", &json!({"cx": center.x, "cy": center.y, "radius": 60, "sides": 6})).unwrap());
            sel(&mut s, &[id]);
            s.select_tool(tool, view).unwrap();
            let b = selection_box(&s);
            let start = b.to_doc() * Point::new(b.rect.x0 - 8.0, b.rect.y0 - 8.0);
            let to = center + (Affine::rotate(26.0_f64.to_radians()) * (start - center).to_point()).to_vec2();
            let n = undo_len(&s);
            s.pointer(&PointerEvent::new(PointerKind::Down, start.x, start.y), view).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(shift), view).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Up, to.x, to.y).with_mods(shift), view).unwrap();
            let angle = live_polygon_angle(&s, id);
            assert!(near(angle, expected), "{tool}, preference {enabled}: {angle}° instead of {expected}°");
            assert_eq!(undo_len(&s), n + 1, "{tool} commits one turn");
        }
    }
}

#[test]
fn a_pixel_aligned_triangle_keeps_the_shift_step_from_the_start_of_the_drag() {
    for tool in ["selection", "rectangle", "roundedRectangle", "ellipse", "polygon", "star", "rotate", "freeTransform"] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "polygonShiftRotation", "value": true})).unwrap();
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": true})).unwrap();
        let center = Point::new(300.0, 200.125);
        // The upright triangle's horizontal edge is at 231 pt. Its horizontal edge after a 60° turn
        // is at 169.25 pt, so pixel alignment reshapes the preview.
        let id = id_of(&s.execute("shape.polygon", &json!({"cx": center.x, "cy": center.y, "radius": 61.75, "sides": 3})).unwrap());
        sel(&mut s, &[id]);
        s.execute("stroke.set", &json!({"weight": 2})).unwrap();
        s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
        let regular = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap().polygon_sides_equal();
        assert!(regular(&s), "{tool}: the pixel-aligned triangle starts with equal sides");
        let view = ViewInfo { smart_guides: false, ..Default::default() };
        s.select_tool(tool, view).unwrap();
        let b = selection_box(&s);
        let start = b.to_doc() * Point::new(b.rect.x0 - 8.0, b.rect.y0 - 8.0);
        // Free Transform rotates around the box; the other tools use the live shape's center.
        let pivot = if tool == "freeTransform" { b.center() } else { center };
        let at = |degrees: f64| pivot + (Affine::rotate(degrees.to_radians()) * (start - pivot).to_point()).to_vec2();
        let shift = Mods { shift: true, ..Mods::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, start.x, start.y), view).unwrap();
        let first = at(44.0);
        s.pointer(&PointerEvent::new(PointerKind::Drag, first.x, first.y).with_mods(shift), view).unwrap();
        assert!(!regular(&s), "{tool}: pixel alignment makes the turned preview slightly unequal-sided");
        let first_angle = live_polygon_angle(&s, id);
        assert!((first_angle + 60.0).abs() < 1.0, "{tool}: first preview: {first_angle}°");
        let last = at(103.0);
        s.pointer(&PointerEvent::new(PointerKind::Drag, last.x, last.y).with_mods(shift), view).unwrap();
        let preview_angle = live_polygon_angle(&s, id);
        assert!((preview_angle + 120.0).abs() < 1.0, "{tool}: second preview keeps the 60° step: {preview_angle}°");
        s.pointer(&PointerEvent::new(PointerKind::Up, last.x, last.y).with_mods(shift), view).unwrap();
        let committed = live_polygon_angle(&s, id);
        assert!((committed + 120.0).abs() < 1.0, "{tool}: committed angle: {committed}°");
    }
}

/// Presses, drags and lets go with the current tool along `pts`, holding `mods`.
fn drag_with(s: &mut Session, pts: &[Point], mods: Mods) {
    let v = ViewInfo::default();
    let kinds = std::iter::once(PointerKind::Down).chain(std::iter::repeat_n(PointerKind::Drag, pts.len().saturating_sub(2)));
    for (kind, p) in kinds.chain([PointerKind::Up]).zip(pts) {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(mods), v).unwrap();
    }
}

/// The anchors of path `id`, on the page.
fn anchors(s: &Session, id: NodeId) -> Vec<Point> {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect()
}

fn has_point(pts: &[Point], p: Point) -> bool {
    pts.iter().any(|q| q.distance(p) < 1e-6)
}

#[test]
fn free_transform_handles_turn_with_the_object_and_scale_along_its_axes() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let b = selection_box(&s);
    // The Right handle of the turned box, dragged 50 pt further out along the object's own x axis.
    let right = b.to_doc() * Handle::Right.pos(b.rect);
    let to = b.to_doc() * (Handle::Right.pos(b.rect) + craft_geom::Vec2::new(50.0, 0.0));
    let n = undo_len(&s);
    s.select_tool("freeTransform", ViewInfo::default()).unwrap();
    drag_with(&mut s, &[right, to, to], Mods::default());
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Scale"));
    // 150 × 50 along its own axes, still at exactly 45°, the left side where it was.
    assert_eq!(angle(&s, a), b.angle);
    let nb = selection_box(&s);
    assert!(near(nb.rect.width(), 150.0) && near(nb.rect.height(), 50.0), "{nb:?}");
    let left = |b: &OrientedBox| b.to_doc() * Handle::Left.pos(b.rect);
    assert!(left(&nb).distance(left(&b)) < 1e-6);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(selection_box(&s).rect.width(), 100.0));
}

#[test]
fn free_transform_shears_along_the_turned_side() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let b = selection_box(&s);
    let [tl, tr, br, bl] = b.corners();
    // Dragging the Top handle 20 pt along the object's own top side with Cmd held once the drag
    // started (a Cmd press is the temporary Selection tool) slides that side along itself; the
    // bottom side stays.
    let top = b.to_doc() * Handle::Top.pos(b.rect);
    let along = b.to_doc() * (Handle::Top.pos(b.rect) + craft_geom::Vec2::new(20.0, 0.0));
    let shift = along - top;
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    let cmd = Mods { cmd: true, ..Default::default() };
    for (kind, p, m) in [(PointerKind::Down, top, Mods::default()), (PointerKind::Drag, along, cmd), (PointerKind::Up, along, cmd)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(m), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Shear"));
    let pts = anchors(&s, a);
    for p in [tl + shift, tr + shift, br, bl] {
        assert!(has_point(&pts, p), "{p:?} not in {pts:?}");
    }
}

/// A committed vertical shear keeps the page-aligned box: the box used to tilt by -atan(slant)
/// (#14215). The shear opts into keeping the angles; every other transform tracks where it
/// takes the x-axis, as before.
#[test]
fn vertical_shear_keeps_the_page_aligned_box() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.shear", &json!({"axis": "vertical", "angle": 20})).unwrap();
    assert_eq!(angle(&s, a), 0.0);
    // About the center the slanted shape is 100 wide and taller by the slant on each side.
    let slant = 20f64.to_radians().tan();
    let b = selection_box(&s);
    assert!(near(b.angle, 0.0) && near(b.rect.width(), 100.0), "{b:?}");
    assert!(near(b.rect.height(), 100.0 * (1.0 + slant)), "{b:?}");
}

/// A Selection shear drag from just outside the left edge keeps the page-aligned box
/// (#14215): the drag previews `object.transform` with `keepBoxAngle`, which the command takes.
/// Without it the preview is refused and no shear commits; with the old tracking the committed
/// box would tilt by -atan(slant), about -11.3 degrees here.
#[test]
fn selection_shear_drag_keeps_the_page_aligned_box() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let n = undo_len(&s);
    // The shear strip: just outside the left edge, within the edge's span.
    let press = Point::new(-8.0, 50.0);
    let to = Point::new(-8.0, 70.0);
    for (kind, p) in [(PointerKind::Down, press), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods::default()), v).unwrap();
    }
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Shear"));
    // The dragged edge slides down 20 about the opposite edge: 100 wide, 120 tall, untilted.
    assert_eq!(angle(&s, a), 0.0);
    let b = selection_box(&s);
    assert!(near(b.angle, 0.0) && near(b.rect.width(), 100.0), "{b:?}");
    assert!(near(b.rect.height(), 120.0), "{b:?}");
}

/// A Free Transform shear drag (Cmd on a side handle) keeps the page-aligned box (#14215), as
/// the Selection drag does: the committed shear keeps the boxes' angles.
#[test]
fn free_transform_shear_drag_keeps_the_page_aligned_box() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let b = selection_box(&s);
    // The Left handle, dragged 20 down the page with Cmd held once the drag started.
    let left = b.to_doc() * Handle::Left.pos(b.rect);
    let along = left + craft_geom::Vec2::new(0.0, 20.0);
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    let n = undo_len(&s);
    let cmd = Mods { cmd: true, ..Default::default() };
    for (kind, p, m) in [(PointerKind::Down, left, Mods::default()), (PointerKind::Drag, along, cmd), (PointerKind::Up, along, cmd)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(m), v).unwrap();
    }
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Shear"));
    assert_eq!(angle(&s, a), 0.0);
    let b = selection_box(&s);
    assert!(near(b.angle, 0.0) && near(b.rect.width(), 100.0), "{b:?}");
    assert!(near(b.rect.height(), 120.0), "{b:?}");
}

/// A Shear tool drag down the left edge keeps the page-aligned box (#14215), as the Selection
/// and Free Transform drags do: a vertical shear slants the axes instead of turning them.
#[test]
fn shear_tool_drag_keeps_the_page_aligned_box() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    let v = ViewInfo::default();
    s.select_tool("shear", v).unwrap();
    let n = undo_len(&s);
    // Down the middle of the left edge, then 25 down the page: the edges slant about the center.
    let press = Point::new(100.0, 125.0);
    let to = Point::new(100.0, 150.0);
    for (kind, p) in [(PointerKind::Down, press), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods::default()), v).unwrap();
    }
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Shear"));
    assert_eq!(angle(&s, a), 0.0);
    let b = selection_box(&s);
    assert!(near(b.angle, 0.0) && near(b.rect.width(), 100.0), "{b:?}");
    assert!(near(b.rect.height(), 100.0), "{b:?}");
}

/// A second Shear tool drag acts along the same turned box as the first, so dragging back takes the
/// art back to where it was.
#[test]
fn a_shear_tool_drag_back_along_a_turned_box_undoes_the_first() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let b = selection_box(&s);
    let [tl, tr, br, bl] = b.corners();
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    s.select_tool("shear", v).unwrap();
    // The middle of the box's right side, slid 20 along that side and back.
    let side = b.to_doc() * Handle::Right.pos(b.rect);
    let to = b.to_doc() * (Handle::Right.pos(b.rect) + craft_geom::Vec2::new(0.0, 20.0));
    let shift = to - side;
    for (from, to, corners) in [(side, to, [tl - shift, tr + shift, br + shift, bl - shift]), (to, side, [tl, tr, br, bl])] {
        let n = undo_len(&s);
        for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
        assert_eq!(undo_len(&s), n + 1);
        assert!(near(angle(&s, a), 45.0), "{}", angle(&s, a));
        let pts = anchors(&s, a);
        for p in corners {
            assert!(has_point(&pts, p), "{p:?} not in {pts:?}");
        }
    }
}

/// A saved `object.shear` without `keepBoxAngle` was recorded before shears kept the boxes'
/// angles, so replaying it tracks the sheared x-axis as it did then: a later absolute rotation
/// in the same recording turns as far as when it was recorded. A step recorded now notes the
/// flag and replays to the same geometry.
#[test]
fn saved_shears_without_keep_box_angle_replay_with_the_old_tracking() {
    let same = |(r, a): (Rect, f64), (q, b): (Rect, f64)| [r.x0 - q.x0, r.y0 - q.y0, r.x1 - q.x1, r.y1 - q.y1, a - b].iter().all(|d| d.abs() < 1e-6);
    // A vertical shear and the absolute rotation after it, each recorded live.
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.execute("object.shear", &json!({"axis": "vertical", "angle": 20})).unwrap();
    assert_eq!(angle(&s, a), 0.0);
    let (shear_id, shear_params) = s.journal.last().unwrap().clone();
    assert_eq!(shear_id, "object.shear");
    assert_eq!(shear_params["keepBoxAngle"], json!(true));
    s.execute("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
    let kept = (s.doc().unwrap().doc.bounds_of(&[a], false).unwrap(), angle(&s, a));

    // Replaying the recorded shear lands in the same place under the same absolute rotation.
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.replay(&shear_id, &shear_params).unwrap();
    assert_eq!(angle(&s, a), 0.0);
    s.execute("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
    let replayed = (s.doc().unwrap().doc.bounds_of(&[a], false).unwrap(), angle(&s, a));
    assert!(same(replayed, kept), "{replayed:?} vs {kept:?}");

    // A step recorded before the flag tracks the sheared x-axis instead, so the same absolute
    // rotation leaves different geometry: the shear tilted the box by -20 degrees first.
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    s.replay("object.shear", &json!({"axis": "vertical", "angle": 20})).unwrap();
    assert!(near(angle(&s, a), -20.0), "{}", angle(&s, a));
    s.execute("object.rotate", &json!({"angle": 45, "absolute": true})).unwrap();
    let old = (s.doc().unwrap().doc.bounds_of(&[a], false).unwrap(), angle(&s, a));
    assert!(!same(old, kept), "{old:?} vs {kept:?}");
}

/// A vertical shear of a graph keeps its box square to the page and its upright lines upright, and slants its level lines,
/// before and after a data edit draws it again.
#[test]
fn vertical_shear_of_graph_keeps_its_box_and_its_slant_on_data_edit() {
    let mut s = session();
    let g =
        id_of(&s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 120, "rows": [[1], [2]]})).unwrap());
    sel(&mut s, &[g]);
    s.execute("object.shear", &json!({"axis": "vertical", "angle": 20})).unwrap();
    let check = |s: &Session, when: &str| {
        assert!(near(angle(s, g), 0.0), "{when}: the graph's box stands at {}°", angle(s, g));
        let [xx, xy, yx, yy, _, _] = s.doc().unwrap().doc.node(g).unwrap().extras().graph.as_ref().unwrap().axes().as_coeffs();
        assert!(near(yx, 0.0) && yy > 0.0, "{when}: the graph's y axis runs along {yx}, {yy}");
        assert!(near(xy / xx, 20_f64.to_radians().tan()), "{when}: the graph's x axis runs along {xx}, {xy}");
    };
    check(&s, "sheared");
    s.execute("graph.setData", &json!({"id": g.0, "rows": [[2], [3]]})).unwrap();
    check(&s, "drawn again");
}

#[test]
fn vertical_shear_of_guide_path_keeps_box_angle() {
    let mut s = session();
    let a = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap();
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    let r = s.execute("object.shear", &json!({"axis": "vertical", "angle": 20, "guideLines": false})).unwrap();
    let ids: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    let path = ids.into_iter().find(|&id| id != a).expect("guide path created alongside the art");
    assert_eq!(angle(&s, path), 0.0, "guide path created by a shear keeps an upright box");
}

#[test]
fn break_link_of_sheared_symbol_keeps_nested_box_angle() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    sel(&mut s, &[a]);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let b = rect(&mut s, 120.0, 0.0, 40.0, 40.0);
    sel(&mut s, &[a, b]);
    let inst = id_of(&s.execute("symbol.new", &json!({"name": "Sheared"})).unwrap());
    sel(&mut s, &[inst]);
    s.execute("object.shear", &json!({"axis": "vertical", "angle": 20})).unwrap();
    assert_eq!(angle(&s, inst), 0.0);
    expand_instance(&mut s, "symbol.breakLink", inst);
    let angles = art_angles(&s);
    assert!(
        angles.iter().all(|a| near(*a, 0.0) || near(*a, 90.0)),
        "every nested box keeps its definition angle after vertical shear + breakLink: {angles:?}"
    );
    assert!(angles.iter().any(|a| near(*a, 90.0)), "nested 90° box must stay 90° after breakLink: {angles:?}");
}

#[test]
fn break_link_of_rotated_stretched_reset_symbol_keeps_reset_box_angle() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let b = rect(&mut s, 100.0, 0.0, 40.0, 40.0);
    sel(&mut s, &[a, b]);
    let inst = id_of(&s.execute("symbol.new", &json!({"name": "ObliqueReset"})).unwrap());
    sel(&mut s, &[inst]);
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "basis": "page"})).unwrap();
    s.execute("object.resetBoundingBox", &json!({})).unwrap();
    assert_eq!(angle(&s, inst), 0.0);
    expand_instance(&mut s, "symbol.breakLink", inst);
    let angles = art_angles(&s);
    assert!(angles.len() > 1, "the group and its art have angles: {angles:?}");
    assert!(angles.iter().all(|a| near(*a, 0.0)), "every nested box keeps the reset 0° angle after breakLink: {angles:?}");
}

#[test]
fn object_shear_rejects_non_object_params() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    sel(&mut s, &[a]);
    for bad in [json!([]), json!("shear"), json!(15), json!(true), json!(null)] {
        assert!(s.execute("object.shear", &bad).is_err(), "{bad} must return an error instead of panicking");
    }
}

/// A non-uniform scale along rotated axes tracks the x-axis image, as before: only a shear
/// opts out and keeps the box angle. A group turned 45° with a child reset to 0° takes the
/// child to atan(1/3) under a scale along the turned box.
#[test]
fn oblique_scale_tracks_the_x_axis_image() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    sel(&mut s, &[a]);
    s.execute("object.resetBoundingBox", &json!({})).unwrap();
    assert_eq!(angle(&s, a), 0.0);
    assert!(near(angle(&s, g), 45.0));
    sel(&mut s, &[g]);
    s.execute("object.transform", &json!({"matrix": [1.5, -0.5, -0.5, 1.5, 0.0, 0.0]})).unwrap();
    assert!(near(angle(&s, a), (1.0 / 3.0f64).atan().to_degrees()), "{} vs +18.43", angle(&s, a));
}

#[test]
fn free_transform_distort_starts_from_the_turned_box() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let b = selection_box(&s);
    let [tl, tr, br, bl] = b.corners();
    s.select_tool("freeTransform", ViewInfo::default()).unwrap();
    s.set_tool_option("mode", &json!("distort"));
    let to = br + craft_geom::Vec2::new(10.0, 20.0);
    let n = undo_len(&s);
    drag_with(&mut s, &[br, to, to], Mods::default());
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.journal.last().map(|j| j.0.as_str()), Some("object.distort"));
    // The dragged corner of the turned box lands under the pointer; the other three stay.
    let pts = anchors(&s, a);
    for p in [tl, tr, to, bl] {
        assert!(has_point(&pts, p), "{p:?} not in {pts:?}");
    }
}

/// Where the line through `a` and `b` crosses the line through `c` and `d`.
fn cross(a: Point, b: Point, c: Point, d: Point) -> Point {
    let (r, q) = (b - a, d - c);
    let t = ((c - a).x * q.y - (c - a).y * q.x) / (r.x * q.y - r.y * q.x);
    a + r * t
}

/// The counter-clockwise angle of the direction from `from` to `to`.
fn direction(from: Point, to: Point) -> f64 {
    -(to.y - from.y).atan2(to.x - from.x).to_degrees()
}

fn near_deg(a: f64, b: f64) -> bool {
    craft_geom::normalize_deg(a - b).abs() < 1e-6
}

fn json_points(pts: [Point; 4]) -> Value {
    json!(pts.map(|p| [p.x, p.y]))
}

/// `pts` turned by `deg` (counter-clockwise) about `c`.
fn turned(pts: [Point; 4], c: Point, deg: f64) -> [Point; 4] {
    let a = Affine::translate(c.to_vec2()) * Affine::rotate(-deg.to_radians()) * Affine::translate(-c.to_vec2());
    pts.map(|p| a * p)
}

/// A perspective quad for the 100 × 100 box at the origin: its top-right corner raised 20 pt.
const RAISED: [(f64, f64); 4] = [(0.0, 0.0), (100.0, -20.0), (100.0, 100.0), (0.0, 100.0)];

fn raised() -> [Point; 4] {
    RAISED.map(|(x, y)| Point::new(x, y))
}

/// The angle a warp onto `quad` (from a box square to the page) turns an upright object's x axis
/// to, where the object's center lands at `center`: every horizontal line of the box is drawn
/// through the point where the lines of the quad's top and bottom sides cross.
fn upright_angle_after(quad: [Point; 4], center: Point) -> f64 {
    direction(cross(quad[0], quad[1], quad[3], quad[2]), center)
}

/// Where a warped rectangle's center lands: where the diagonals of its warped corners cross.
fn warped_center(s: &Session, id: NodeId) -> Point {
    let p = anchors(s, id);
    assert_eq!(p.len(), 4, "{p:?}");
    cross(p[0], p[2], p[1], p[3])
}

#[test]
fn distort_turns_an_upright_box_with_the_warp_at_its_center() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let quad = raised();
    s.execute("object.distort", &json!({ "corners": json_points(quad) })).unwrap();
    // The top tilts up to the right: a small counter-clockwise angle (atan 0.1 for this quad).
    let want = upright_angle_after(quad, cross(quad[0], quad[2], quad[1], quad[3]));
    assert!(near(want, 0.1_f64.atan().to_degrees()), "{want}");
    assert!(near(angle(&s, a), want), "{} vs {want}", angle(&s, a));
    // The Selection and Free Transform tools' box stands at it.
    assert!(near(selection_box(&s).angle, want), "{:?}", selection_box(&s));
    // Reset Bounding Box squares it to the page and leaves the art.
    let pts = anchors(&s, a);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    assert_eq!(angle(&s, a), 0.0);
    assert_eq!(anchors(&s, a), pts);

    // A warp that only stretches a turned object along its own axes keeps its angle exactly.
    let mut s = session();
    let t = turned_rect(&mut s);
    let b = selection_box(&s);
    let wide = OrientedBox { angle: b.angle, rect: Rect::new(b.rect.x0, b.rect.y0, b.rect.x1 + 50.0, b.rect.y1) };
    let r = b.rect;
    s.execute("object.distort", &json!({"corners": json_points(wide.corners()), "from": [r.x0, r.y0, r.x1, r.y1], "angle": b.angle})).unwrap();
    assert_eq!(angle(&s, t), b.angle);
    assert!(near(selection_box(&s).rect.width(), 150.0), "{:?}", selection_box(&s));
}

/// Every object's angle in `n`'s subtree, opacity mask art included, each with whether it is the
/// art of an unlinked mask (or inside one).
fn angles_with_links(n: &Node, unlinked: bool, out: &mut Vec<(f64, bool)>) {
    out.push((n.bbox_angle, unlinked));
    for c in n.children().into_iter().flatten() {
        angles_with_links(c, unlinked, out);
    }
    if let Some(m) = &n.extras().mask {
        angles_with_links(&m.art, unlinked || !m.linked, out);
    }
}

fn group_angles(s: &Session, g: NodeId) -> Vec<(f64, bool)> {
    let mut out = vec![];
    angles_with_links(s.doc().unwrap().doc.node(g).unwrap(), false, &mut out);
    out
}

fn selected(s: &Session) -> NodeId {
    s.doc().unwrap().selection.objects[0]
}

#[test]
fn distort_turns_each_member_and_linked_mask_by_its_own_warp() {
    let mut s = session();
    // A path turned 20° with a linked mask turned with it.
    let a = rect(&mut s, 100.0, 100.0, 60.0, 40.0);
    let am = rect(&mut s, 100.0, 100.0, 60.0, 40.0);
    sel(&mut s, &[a, am]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    // A path with an unlinked mask.
    let u = rect(&mut s, 200.0, 100.0, 40.0, 40.0);
    let um = rect(&mut s, 200.0, 100.0, 40.0, 40.0);
    sel(&mut s, &[u, um]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
    // A compound path turned 10°.
    let c1 = rect(&mut s, 100.0, 200.0, 40.0, 40.0);
    let c2 = rect(&mut s, 120.0, 220.0, 40.0, 40.0);
    sel(&mut s, &[c1, c2]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = selected(&s);
    s.execute("object.rotate", &json!({"angle": 10})).unwrap();
    // A clip group.
    let k1 = rect(&mut s, 250.0, 200.0, 50.0, 50.0);
    let k2 = rect(&mut s, 260.0, 210.0, 50.0, 50.0);
    sel(&mut s, &[k1, k2]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let clip = selected(&s);
    sel(&mut s, &[a, u, compound, clip]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let before = group_angles(&s, g);
    assert!(before.len() >= 10 && before.iter().any(|(a, _)| near(*a, 20.0)) && before.iter().any(|(_, u)| *u), "{before:?}");
    // A warp that turns the group 30° about its center turns every object 30° more, except the
    // art of the unlinked mask, which stays.
    let b = s.doc().unwrap().doc.bounds_of(&[g], false).unwrap();
    let n = undo_len(&s);
    s.execute("object.distort", &json!({ "corners": json_points(turned(OrientedBox::aligned(b).corners(), b.center(), 30.0)) })).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one step");
    let after = group_angles(&s, g);
    assert_eq!(after.len(), before.len());
    for ((old, unlinked), (new, _)) in before.iter().zip(&after) {
        if *unlinked {
            assert_eq!(new, old, "{before:?} → {after:?}");
        } else {
            assert!(near_deg(*new, old + 30.0), "{before:?} → {after:?}");
        }
    }

    // Under a perspective warp each object follows the warp at its own center: two members of a
    // group, one above the other, tilt by different amounts, and the group by the warp at its own
    // center.
    let mut s = session();
    let p = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    let q = rect(&mut s, 0.0, 50.0, 100.0, 50.0);
    sel(&mut s, &[p, q]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let quad = raised();
    s.execute("object.distort", &json!({ "corners": json_points(quad) })).unwrap();
    let (want_p, want_q) = (upright_angle_after(quad, warped_center(&s, p)), upright_angle_after(quad, warped_center(&s, q)));
    assert!(near(angle(&s, p), want_p) && near(angle(&s, q), want_q), "{} {} vs {want_p} {want_q}", angle(&s, p), angle(&s, q));
    assert!(want_p > want_q + 1.0, "{want_p} {want_q}");
    let want_g = upright_angle_after(quad, cross(quad[0], quad[2], quad[1], quad[3]));
    assert!(near(angle(&s, g), want_g), "{} vs {want_g}", angle(&s, g));
}

#[test]
fn mirrored_and_collapsing_distorts_keep_valid_angles() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    // Corners swapped left for right mirror the art: the box stands at the mirrored angle.
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let [tl, tr, br, bl] = OrientedBox::aligned(b).corners();
    s.execute("object.distort", &json!({ "corners": json_points([tr, tl, bl, br]) })).unwrap();
    assert!(near(angle(&s, a), -30.0), "{}", angle(&s, a));
    // A warp that collapses the art to a point leaves the angle as it was.
    let n = undo_len(&s);
    let c = b.center();
    match s.execute("object.distort", &json!({ "corners": json_points([c; 4]) })) {
        Ok(_) => assert!(near(angle(&s, a), -30.0), "{}", angle(&s, a)),
        Err(_) => {
            assert_eq!(undo_len(&s), n);
            assert!(near(angle(&s, a), -30.0));
        }
    }
}

#[test]
fn distort_angles_undo_redo_and_reopen_together() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    sel(&mut s, &[a]);
    let before = anchors(&s, a);
    let n = undo_len(&s);
    let b = Rect::new(0.0, 0.0, 100.0, 100.0);
    s.execute("object.distort", &json!({ "corners": json_points(turned(OrientedBox::aligned(b).corners(), b.center(), 30.0)) })).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Free Distort"));
    assert!(near(angle(&s, a), 30.0), "{}", angle(&s, a));
    let warped = anchors(&s, a);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((anchors(&s, a), angle(&s, a)), (before, 0.0));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(anchors(&s, a), warped);
    assert!(near(angle(&s, a), 30.0));
    // A native file keeps the angle.
    let data = s.execute("document.save", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    s.execute("document.open", &json!({"name": "warped.vectorcraft", "dataBase64": data})).unwrap();
    assert!(near(angle(&s, a), 30.0));
    sel(&mut s, &[a]);
    let b = selection_box(&s);
    assert!(near(b.angle, 30.0) && near(b.rect.width(), 100.0) && near(b.rect.height(), 100.0), "{b:?}");
    // The next handle drag scales along the turned box: the Right handle 50 pt further out.
    let right = b.to_doc() * Handle::Right.pos(b.rect);
    let to = b.to_doc() * (Handle::Right.pos(b.rect) + craft_geom::Vec2::new(50.0, 0.0));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag_with(&mut s, &[right, to, to], Mods::default());
    let nb = selection_box(&s);
    assert!(near(nb.angle, 30.0) && near(nb.rect.width(), 150.0) && near(nb.rect.height(), 100.0), "{nb:?}");
}

/// The selection's bounds square to the page.
fn page_bounds(s: &Session) -> Rect {
    s.selection_page_bounds().unwrap()
}

/// `basis: "page"` gives turned objects the size on the page: the reference point of the bounds square
/// to the page stays, and the side that is not given keeps its length.
#[test]
fn set_bounds_with_the_page_basis_sizes_the_bounds_on_the_page() {
    for (turn, use_preview) in [(45.0, false), (90.0, false), (30.0, true)] {
        let mut s = session();
        let a = turned_rect(&mut s);
        s.execute("stroke.set", &json!({"weight": 10})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": use_preview})).unwrap();
        s.execute("object.rotate", &json!({"angle": turn, "absolute": true})).unwrap();
        let (b, n) = (page_bounds(&s), undo_len(&s));
        s.execute("object.setBounds", &json!({"width": b.width() * 1.5, "reference": 0, "basis": "page"})).unwrap();
        assert_eq!(undo_len(&s), n + 1, "{turn}°");
        let c = page_bounds(&s);
        assert!(near(c.width(), b.width() * 1.5) && near(c.height(), b.height()), "{turn}°: {b:?} to {c:?}");
        assert!(near(c.x0, b.x0) && near(c.y0, b.y0), "{turn}°: the top-left corner stays, {b:?} to {c:?}");
        // In proportion, the art keeps its shape and its box the angle: the height given is exact, and the width
        // follows (with Use Preview Bounds, the strokes' margins, which do not scale, keep their width).
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.setBounds", &json!({"height": b.height() * 2.0, "reference": 8, "proportional": true, "basis": "page"})).unwrap();
        let c = page_bounds(&s);
        assert!(near(c.height(), b.height() * 2.0), "{turn}°: {b:?} to {c:?}");
        assert!(use_preview || near(c.width(), b.width() * 2.0), "{turn}°: {b:?} to {c:?}");
        assert!(near(c.x1, b.x1) && near(c.y1, b.y1), "{turn}°: the bottom-right corner stays, {b:?} to {c:?}");
        assert!(near(angle(&s, a), turn), "{turn}°: the box turned to {}", angle(&s, a));
        // The values the bounds have change nothing.
        s.execute("edit.undo", &json!({})).unwrap();
        let (before, n) = (anchors(&s, a), undo_len(&s));
        s.execute("object.setBounds", &json!({"width": b.width(), "height": b.height(), "basis": "page"})).unwrap();
        assert_eq!((anchors(&s, a), undo_len(&s)), (before, n), "{turn}°");
    }
}

/// In proportion along the page's axes, a negative width turns art at 45° over instead of collapsing it. Without Use
/// Preview Bounds the bounds on the page take the size given; with it, as with the bounding box's basis, the stroke
/// margins that stay are added to that size.
#[test]
fn the_page_basis_in_proportion_turns_art_over_for_a_negative_size() {
    for use_preview in [false, true] {
        let mut s = session();
        turned_rect(&mut s);
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": use_preview})).unwrap();
        let b = page_bounds(&s);
        s.execute("object.setBounds", &json!({"width": -b.width() * 1.5, "reference": 4, "proportional": true, "strokes": false, "basis": "page"}))
            .unwrap();
        let c = page_bounds(&s);
        let sized =
            if use_preview { c.width() >= b.width() * 1.5 - 1e-6 && c.width() < b.width() * 1.5 + 20.0 } else { near(c.width(), b.width() * 1.5) };
        assert!(sized, "preview {use_preview}: {b:?} to {c:?}");
        assert!(near(c.center().x, b.center().x) && near(c.center().y, b.center().y), "preview {use_preview}: {b:?} to {c:?}");
    }
}

#[test]
fn a_negative_page_size_keeps_the_requested_bound_reference() {
    for proportional in [false, true] {
        let mut s = session();
        turned_rect(&mut s);
        let before = page_bounds(&s);
        s.execute("object.setBounds", &json!({"width": -1.6 * before.width(), "reference": 0, "proportional": proportional, "basis": "page"}))
            .unwrap();
        let after = page_bounds(&s);
        assert!(near(after.x0, before.x0) && near(after.y0, before.y0), "{before:?} to {after:?}");
        assert!(near(after.width(), 1.6 * before.width()));
    }
}

#[test]
fn shrinking_preview_effects_do_not_collapse_negative_page_sizes() {
    let mut s = session();
    let id = turned_rect(&mut s);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}, "item": null})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    let points = anchors(&s, id);
    let edge = points[1] - points[0];
    for proportional in [true, false] {
        for (key, target) in [("width", before.width() / 4.0), ("height", before.height())] {
            s.execute("object.setBounds", &json!({key: -target, "reference": 0, "proportional": proportional, "strokes": false, "basis": "page"}))
                .unwrap();
            let after = page_bounds(&s);
            let size = if key == "width" { after.width() } else { after.height() };
            assert!(near(size, target), "{key}, proportional {proportional}: {before:?} to {after:?}, expected {target}");
            assert!(near(after.x0, before.x0) && near(after.y0, before.y0), "{before:?} to {after:?}");
            let points = anchors(&s, id);
            let flipped = points[1] - points[0];
            let component = if key == "width" { edge.x * flipped.x } else { edge.y * flipped.y };
            assert!(component < 0.0, "{edge:?} to {flipped:?}");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

/// A preview of the page basis commits the transform it showed, and a wrong `basis` changes nothing.
#[test]
fn the_page_basis_previews_as_it_applies_and_a_wrong_basis_is_refused() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let p = json!({"width": 300, "reference": 0, "basis": "page"});
    s.execute("object.setBounds", &p).unwrap();
    let applied = anchors(&s, a);
    s.execute("edit.undo", &json!({})).unwrap();
    s.begin_interaction("Transform").unwrap();
    s.preview("object.setBounds", &p).unwrap();
    s.commit_interaction().unwrap();
    let previewed = anchors(&s, a);
    assert!(!applied.is_empty() && applied.len() == previewed.len(), "{applied:?}, {previewed:?}");
    assert!(applied.iter().zip(&previewed).all(|(p, q)| p.distance(*q) < 1e-6), "{applied:?}, {previewed:?}");
    let n = undo_len(&s);
    for basis in [json!("art"), json!(1)] {
        let e = s.execute("object.setBounds", &json!({"width": 50, "basis": basis})).unwrap_err();
        assert!(e.to_string().contains("`basis` must be one of box, page"), "{e}");
    }
    assert_eq!((anchors(&s, a), undo_len(&s)), (previewed, n));
}

#[test]
fn a_bounds_preview_rejects_parameters_specific_to_matrix_transforms() {
    let mut s = session();
    let id = turned_rect(&mut s);
    let before = anchors(&s, id);
    let undo = undo_len(&s);
    let invalid = json!({"basis": "page", "width": 150, "anchors": true});
    let direct = s.execute("object.setBounds", &invalid).unwrap_err().to_string();
    assert!(direct.contains("unknown parameter `anchors`"), "{direct}");

    s.begin_interaction("Transform").unwrap();
    s.preview("object.setBounds", &json!({"basis": "page", "width": 150})).unwrap();
    assert_ne!(anchors(&s, id), before);
    let error = s.preview("object.setBounds", &invalid).unwrap_err();
    assert_eq!(error.to_string(), direct);
    s.commit_interaction().unwrap();
    assert_eq!((anchors(&s, id), undo_len(&s)), (before, undo));
}

/// In proportion along the page's axes, a turned rectangle whose Offset Path effect scales with it (Use Preview
/// Bounds, Scale Strokes & Effects) gets the height given as drawn and keeps its angle and its corner.
#[test]
fn the_page_basis_in_proportion_fits_art_drawn_with_an_effect_that_scales() {
    let mut s = session();
    let a = turned_rect(&mut s);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": 10}, "item": null})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let b = page_bounds(&s);
    s.execute("object.setBounds", &json!({"height": b.height() * 2.0, "reference": 0, "proportional": true, "strokes": true, "basis": "page"}))
        .unwrap();
    let c = page_bounds(&s);
    assert!(near(c.height(), b.height() * 2.0) && near(c.width(), b.width() * 2.0), "{b:?} to {c:?}");
    assert!(near(c.x0, b.x0) && near(c.y0, b.y0), "the top-left corner stays, {b:?} to {c:?}");
    assert!(near(angle(&s, a), 45.0), "the box turned to {}", angle(&s, a));
}

#[test]
fn linked_page_sizes_with_type_areas_fit_fixed_strokes_on_paths() {
    let mut s = session();
    let outer = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let inner = rect(&mut s, 130.0, 130.0, 40.0, 40.0);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 20})).unwrap();
    sel(&mut s, &[outer, inner]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    for key in ["width", "height"] {
        let target = before.width() / 4.0;
        let params = json!({key: target, "basis": "page", "reference": 0, "proportional": true, "strokes": false, "typeAreas": true});
        for preview in [false, true] {
            if preview {
                s.begin_interaction("Transform").unwrap();
                s.preview("object.setBounds", &params).unwrap();
                s.commit_interaction().unwrap();
            } else {
                s.execute("object.setBounds", &params).unwrap();
            }
            let after = page_bounds(&s);
            assert!(near(after.width(), target) && near(after.height(), target), "{key}, preview {preview}: {after:?}, expected {target}");
            assert!(near(after.x0, before.x0) && near(after.y0, before.y0), "{before:?} to {after:?}");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

#[test]
fn page_sizes_fit_fixed_strokes_beside_reflowing_area_text() {
    let mut s = session();
    let area = json!({"x": 100, "y": 100, "size": 12, "area": {"width": 100, "height": 100}, "text": "Text that can reflow"});
    let outer = id_of(&s.execute("text.create", &area).unwrap());
    let inner = rect(&mut s, 130.0, 130.0, 40.0, 40.0);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 20})).unwrap();
    sel(&mut s, &[outer, inner]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    let target = before.width() / 4.0;
    for proportional in [true, false] {
        for preview in [false, true] {
            let params = json!({"width": target, "basis": "page", "reference": 0, "proportional": proportional, "strokes": false, "typeAreas": true});
            if preview {
                s.begin_interaction("Transform").unwrap();
                s.preview("object.setBounds", &params).unwrap();
                s.commit_interaction().unwrap();
            } else {
                s.execute("object.setBounds", &params).unwrap();
            }
            let after = page_bounds(&s);
            let height = if proportional { target } else { before.height() };
            assert!(near(after.width(), target) && near(after.height(), height), "{before:?} to {after:?}, expected {target} by {height}");
            assert!(near(after.x0, before.x0) && near(after.y0, before.y0), "{before:?} to {after:?}");
            let vectorcraft_doc::NodeKind::Text(text) = &s.doc().unwrap().doc.node(outer).unwrap().kind else { panic!("expected area text") };
            assert_eq!(text.xf.as_coeffs()[..4], [1.0, 0.0, 0.0, 1.0], "the type keeps its size");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

#[test]
fn page_sizes_follow_the_drawn_path_when_a_lone_anchor_extends_the_geometry() {
    let mut s = session();
    let id = id_of(&s.execute("path.create", &json!({"d": "M0 0 L100 0 L100 60 L0 60 Z M230 20"})).unwrap());
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    let geometric = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!(geometric.x1 > before.x1, "{geometric:?} and {before:?}");
    let width = before.width() * 0.6;
    for proportional in [true, false] {
        s.execute("object.setBounds", &json!({"width": width, "reference": 8, "basis": "page", "proportional": proportional, "strokes": false}))
            .unwrap();
        let after = page_bounds(&s);
        let height = before.height() * if proportional { 0.6 } else { 1.0 };
        assert!(near(after.width(), width) && near(after.height(), height), "{before:?} to {after:?}, expected {width} by {height}");
        assert!(near(after.x1, before.x1) && near(after.y1, before.y1), "{before:?} to {after:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn linked_page_sizes_fit_legacy_rounded_rectangles_with_scaling_corners() {
    let mut s = session();
    let id = turned_rounded_rectangle(&mut s, 30.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.edit("Legacy rectangle", |doc, _| {
        let node = doc.node_mut(id).unwrap();
        let vectorcraft_doc::NodeKind::Path { path, live: Some(live), .. } = &mut node.kind else { panic!("expected a live path") };
        let vectorcraft_doc::LiveShape::Rectangle { xf, .. } = live.as_mut() else { panic!("expected a live rectangle") };
        // Older documents store the unequal scale in the transform, leaving elliptical corners.
        *xf *= Affine::scale_non_uniform(1.5, 0.7);
        *path = live.to_path();
        Ok(())
    })
    .unwrap();
    for preview in [true, false] {
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        let before = page_bounds(&s);
        let height = before.height() * 1.7;
        s.execute("object.setBounds", &json!({"height": height, "reference": 0, "basis": "page", "proportional": true, "corners": true})).unwrap();
        let after = page_bounds(&s);
        assert!(near(after.height(), height), "{before:?} to {after:?}, expected height {height}");
        assert!(near(after.x0, before.x0) && near(after.y0, before.y0), "{before:?} to {after:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn linked_page_sizes_scale_strokes_that_supply_a_lines_short_dimension() {
    for (to, key, other) in [([160, 60], "height", "width"), ([60, 160], "width", "height")] {
        let mut s = session();
        let id = id_of(&s.execute("shape.line", &json!({"x1": 60, "y1": 60, "x2": to[0], "y2": to[1]})).unwrap());
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 10, "cap": "butt"})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let before = page_bounds(&s);
        let short = |r: Rect| if key == "width" { r.width() } else { r.height() };
        let long = |r: Rect| if key == "width" { r.height() } else { r.width() };

        let scale = 2.0;
        s.execute("object.setBounds", &json!({key: scale * short(before), "basis": "page", "proportional": true, "strokes": true})).unwrap();
        let after = page_bounds(&s);
        assert!(near(short(after), short(before) * scale), "{key}: {before:?} to {after:?}");
        assert!(near(long(after), long(before) * scale), "{key}: {before:?} to {after:?}");
        assert!(after.center().distance(before.center()) < 1e-6);
        s.execute("edit.undo", &json!({})).unwrap();

        let fixed = json!({key: scale * short(before), "basis": "page", "proportional": true, "strokes": false});
        let err = s.execute("object.setBounds", &fixed).unwrap_err().to_string();
        assert!(err.contains(&format!("linked {key} cannot change")), "{err}");
        assert_eq!(page_bounds(&s), before);

        s.execute("object.setBounds", &json!({other: scale * long(before), "basis": "page", "proportional": true, "strokes": false})).unwrap();
        let after = page_bounds(&s);
        assert!(near(short(after), short(before)), "{key}: {before:?} to {after:?}");
        assert!(near(long(after), long(before) * scale), "{key}: {before:?} to {after:?}");
        assert!(after.center().distance(before.center()) < 1e-6);
        s.execute("edit.undo", &json!({})).unwrap();

        s.begin_interaction("Transform").unwrap();
        s.preview("object.setBounds", &json!({key: 0, "basis": "page", "proportional": true, "strokes": true})).unwrap();
        let after = page_bounds(&s);
        assert!(short(after) > 0.0 && long(after) < long(before), "{key}: {before:?} to {after:?}");
        assert!(near(short(after) / short(before), long(after) / long(before)), "{key}: {before:?} to {after:?}");
        s.cancel_interaction().unwrap();

        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
        let points = anchors(&s, id);
        let no_stroke = json!({key: 20, "basis": "page", "proportional": true, "strokes": true});
        s.execute("object.setBounds", &no_stroke).unwrap();
        assert_eq!(anchors(&s, id), points, "a geometric zero has no stroke width to fit");
    }
}

#[test]
fn page_sizes_fit_fixed_strokes_when_a_different_segment_sets_the_bounds() {
    let mut s = session();
    s.execute("path.create", &json!({"d": "M0 0 L90 0 L90 100 L100 100"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 20, "cap": "butt"})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    let width = before.width() / 4.0;
    for proportional in [true, false] {
        s.execute("object.setBounds", &json!({"width": width, "reference": 8, "basis": "page", "proportional": proportional, "strokes": false}))
            .unwrap();
        let after = page_bounds(&s);
        assert!(near(after.width(), width), "proportional {proportional}: {before:?} to {after:?}, expected width {width}");
        if !proportional {
            assert!(near(after.height(), before.height()), "{before:?} to {after:?}");
        }
        assert!(Point::new(after.x1, after.y1).distance(Point::new(before.x1, before.y1)) < 1e-6);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

fn fixed_stroke_plateau(width: f64) -> (Session, NodeId, NodeId) {
    let mut s = session();
    let outer = rect(&mut s, 100.0, 100.0, width, 80.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let x = 100.0 + width / 2.0;
    let line = id_of(&s.execute("shape.line", &json!({"x1": x, "y1": 120, "x2": x, "y2": 160})).unwrap());
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 200, "cap": "butt"})).unwrap();
    sel(&mut s, &[outer, line]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    (s, outer, line)
}

#[test]
fn page_sizes_grow_past_a_fixed_stroke_plateau() {
    let (mut s, _, _) = fixed_stroke_plateau(100.0);
    let before = page_bounds(&s);
    let width = before.width() * 1.25;
    let results = [true, false].map(|proportional| {
        let params = json!({"width": width, "reference": 0, "basis": "page", "proportional": proportional, "strokes": false});
        s.execute("object.setBounds", &params).unwrap();
        let after = page_bounds(&s);
        s.execute("edit.undo", &json!({})).unwrap();
        after
    });
    assert!(results.iter().all(|b| near(b.width(), width)), "{before:?} to linked and unlinked {results:?}, expected width {width}");
    assert!(results.iter().all(|b| b.origin().distance(before.origin()) < 1e-6), "{before:?} to {results:?}");
    assert!(near(results[1].height(), before.height()), "{before:?} to {results:?}");
}

#[test]
fn unlinked_page_sizes_reach_the_minimum_below_a_fixed_stroke_floor() {
    let params = json!({"width": 80, "reference": 0, "basis": "page", "strokes": false});
    for width in [100.0, 300.0] {
        let (mut s, outer, line) = fixed_stroke_plateau(width);
        let before = page_bounds(&s);
        let floor = s.transform_bounds(&[line]).unwrap().width();
        s.begin_interaction("Transform").unwrap();
        s.preview("object.setBounds", &params).unwrap();
        let drag_width = s.doc().unwrap().doc.bounds_of(&[outer], false).unwrap().width();
        assert!(drag_width > 0.0 && drag_width < 1.0, "the drag kept width {drag_width} of {width}");
        assert!(page_bounds(&s).origin().distance(before.origin()) < 1e-6);
        s.cancel_interaction().unwrap();

        s.execute("object.setBounds", &params).unwrap();
        let after = page_bounds(&s);
        let geometry = s.doc().unwrap().doc.bounds_of(&[outer], false).unwrap();
        assert!(near(geometry.width(), 0.001), "the rectangle's width: {geometry:?}");
        assert!(near(after.width(), floor) && near(after.height(), before.height()), "{before:?} to {after:?}");
        assert!(after.origin().distance(before.origin()) < 1e-6, "{before:?} to {after:?}");
    }
}

#[test]
fn auto_height_width_edits_reach_the_minimum_below_a_fixed_stroke_floor() {
    let (mut s, outer, line) = fixed_stroke_plateau(100.0);
    let frame = id_of(
        &s.execute("text.create", &json!({"x": 100, "y": 100, "area": {"width": 100, "height": 80, "fit": "autoHeight"}, "text": "a"})).unwrap(),
    );
    sel(&mut s, &[outer, line, frame]);
    let before = page_bounds(&s);
    let params = json!({"width": 80, "reference": 0, "basis": "page", "strokes": false, "typeAreas": true});
    s.execute("object.setBounds", &params).unwrap();
    let width = s.doc().unwrap().doc.bounds_of(&[outer], false).unwrap().width();
    assert!(near(width, 0.001), "the rectangle's width is {width}");
    let after = page_bounds(&s);
    assert!(near(after.width(), before.width()) && after.origin().distance(before.origin()) < 1e-6, "{before:?} to {after:?}");
}

#[test]
fn width_only_bounds_resizes_keep_auto_height() {
    let mut s = session();
    let area = json!({"width": 80, "height": 200, "fit": "autoHeight"});
    let story = "The quick brown fox jumps over the lazy dog. A second sentence follows.";
    let id = id_of(&s.execute("text.create", &json!({"x": 100, "y": 100, "size": 12, "area": area, "text": story})).unwrap());
    sel(&mut s, &[id]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let fit = |s: &Session| {
        let vectorcraft_doc::NodeKind::Text(text) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected area text") };
        text.area.fit
    };
    let before = page_bounds(&s);
    let width = before.width() * 3.0;
    s.execute("object.setBounds", &json!({"width": width, "basis": "page", "reference": 3, "typeAreas": true})).unwrap();
    let commanded = (page_bounds(&s), fit(&s));
    s.execute("edit.undo", &json!({})).unwrap();

    let view = ViewInfo::default();
    s.select_tool("selection", view).unwrap();
    let start = Handle::Right.pos(before);
    let end = Point::new(before.x0 + width, start.y);
    for (kind, p) in [(PointerKind::Down, start), (PointerKind::Drag, end), (PointerKind::Up, end)] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), view).unwrap();
    }
    let results = [commanded, (page_bounds(&s), fit(&s))];
    assert!(
        results.iter().all(|(b, fit)| near(b.width(), width) && b.height() < before.height() && *fit == vectorcraft_doc::AreaFit::AutoHeight),
        "{before:?} to command and drag {results:?}"
    );
    assert!(results.iter().all(|(b, _)| near(b.x0, before.x0)), "{before:?} to {results:?}");

    let height = page_bounds(&s).height() * 2.0;
    s.execute("object.setBounds", &json!({"height": height, "reference": 0, "typeAreas": true})).unwrap();
    assert_eq!(fit(&s), vectorcraft_doc::AreaFit::None);
    assert!(near(page_bounds(&s).height(), height));
}

#[test]
fn page_sizes_follow_quarter_turned_auto_height_frames() {
    let mut s = session();
    let area = json!({"width": 80, "height": 200, "fit": "autoHeight"});
    let story = "The quick brown fox jumps over the lazy dog. A second sentence follows.";
    let id = id_of(&s.execute("text.create", &json!({"x": 100, "y": 100, "size": 12, "area": area, "text": story})).unwrap());
    sel(&mut s, &[id]);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let fit = |s: &Session| {
        let vectorcraft_doc::NodeKind::Text(text) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected area text") };
        text.area.fit
    };
    let before = page_bounds(&s);
    let height = before.height() * 3.0;
    let mut params = json!({"height": height, "basis": "page", "reference": 0, "typeAreas": true});
    for preview in [false, true] {
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        if preview {
            // A resize interaction can supply the original size on the other axis.
            params["width"] = json!(page_bounds(&s).width());
        }
        let start = page_bounds(&s);
        s.execute("object.setBounds", &params).unwrap();
        let after = page_bounds(&s);
        assert_eq!(fit(&s), vectorcraft_doc::AreaFit::AutoHeight, "{start:?} to {after:?}");
        assert!(near(after.height(), height) && after.width() < start.width(), "{start:?} to {after:?}, expected height {height}");
        assert!(after.origin().distance(start.origin()) < 1e-6, "{start:?} to {after:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }

    let width = page_bounds(&s).width() * 2.0;
    s.execute("object.setBounds", &json!({"width": width, "basis": "page", "typeAreas": true})).unwrap();
    assert_eq!(fit(&s), vectorcraft_doc::AreaFit::None);
    assert!(near(page_bounds(&s).width(), width));
}

#[test]
fn linked_pattern_only_page_sizes_fit_the_preview_bounds() {
    let mut s = session();
    let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Tile", "edit": false})).unwrap();
    let outer = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"swatch": "Tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let inner = rect(&mut s, 130.0, 130.0, 40.0, 40.0);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 20})).unwrap();
    sel(&mut s, &[outer, inner]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    let params = json!({"width": before.width() / 4.0, "basis": "page", "proportional": true, "strokes": false, "typeAreas": true});
    let before_anchors = [anchors(&s, outer), anchors(&s, inner)];
    s.execute("object.setBounds", &params).unwrap();
    let expected = page_bounds(&s).width();
    assert!(near(expected, before.width() / 4.0), "{before:?} to width {expected}");
    let scale = (expected - 20.0) / 40.0;
    s.execute("edit.undo", &json!({})).unwrap();

    let mut params = params;
    params["objects"] = json!(false);
    params["patterns"] = json!(true);
    s.execute("object.setBounds", &params).unwrap();
    assert_eq!([anchors(&s, outer), anchors(&s, inner)], before_anchors);
    let node = s.doc().unwrap().doc.node(outer).unwrap();
    let vectorcraft_color::Paint::Pattern { xf, .. } = node.appearance.fill_paint() else { panic!("expected a pattern fill") };
    let [sx, _, _, sy, ..] = xf.as_coeffs();
    assert!(near(sx, scale) && near(sy, scale), "{xf:?}, expected tile scale {scale}");
}

/// Without Use Preview Bounds, a turned rectangle whose live corners keep their radius still takes the size asked for
/// in proportion: the corners' arcs, which do not scale, reach the box square to the page.
#[test]
fn the_page_basis_in_proportion_fits_live_corners_that_keep_their_radius() {
    let mut s = session();
    let a = turned_rounded_rectangle(&mut s, 45.0);
    let b = page_bounds(&s);
    let radius = |s: &Session| rounded_radius(s, a);
    let before = radius(&s);
    assert!(before > 0.0);
    for (key, target) in [("width", b.width() * 2.0), ("height", b.height() * 2.0)] {
        s.execute("object.setBounds", &json!({key: target, "reference": 0, "proportional": true, "corners": false, "basis": "page"})).unwrap();
        let c = page_bounds(&s);
        let actual = if key == "width" { c.width() } else { c.height() };
        assert!(near(actual, target), "{key}: {b:?} to {c:?}, expected {target}");
        assert!(near(c.x0, b.x0) && near(c.y0, b.y0), "the top-left corner stays, {b:?} to {c:?}");
        assert!(near(radius(&s), before), "the radius changed from {before} to {}", radius(&s));
        assert!(near(angle(&s, a), 45.0), "the box turned to {}", angle(&s, a));
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn linked_page_sizes_keep_turned_art_in_proportion_after_resetting_the_box() {
    let mut s = session();
    let id = turned_rounded_rectangle(&mut s, 30.0);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    let points = anchors(&s, id);
    let edge = (points[1] - points[0]).normalize();
    let radius = rounded_radius(&s, id);
    for use_preview in [true, false] {
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": use_preview})).unwrap();
        let before = page_bounds(&s);
        for (key, target) in [("width", before.width() * 1.7), ("height", before.height() * 1.7)] {
            s.execute("object.setBounds", &json!({key: target, "reference": 8, "proportional": true, "corners": false, "basis": "page"})).unwrap();
            let after = page_bounds(&s);
            let size = if key == "width" { after.width() } else { after.height() };
            assert!(near(size, target), "{key}: {before:?} to {after:?}, expected {target}");
            assert!(near(after.x1, before.x1) && near(after.y1, before.y1), "{before:?} to {after:?}");
            assert!(near(rounded_radius(&s, id), radius));
            let points = anchors(&s, id);
            let resized = (points[1] - points[0]).normalize();
            assert!((resized - edge).hypot() < 1e-6, "{key}, preview {use_preview}: {edge:?} to {resized:?}");
            assert!(near(angle(&s, id), 0.0));
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

#[test]
fn the_page_basis_fits_negative_proportional_sizes_with_fixed_corners() {
    let mut s = session();
    let id = turned_rounded_rectangle(&mut s, 45.0);
    let before = page_bounds(&s);
    let anchor = anchors(&s, id)[0];
    let radius = rounded_radius(&s, id);
    let width = 2.0 * before.width();
    s.execute("object.setBounds", &json!({"width": -width, "proportional": true, "corners": false, "basis": "page"})).unwrap();
    let after = page_bounds(&s);
    assert!(near(after.width(), width), "{before:?} to {after:?}, expected width {width}");
    assert!(after.center().distance(before.center()) < 1e-6);
    assert!(near(rounded_radius(&s, id), radius));
    assert!((anchor - before.center()).dot(anchors(&s, id)[0] - after.center()) < 0.0);
}

#[test]
fn the_page_basis_fits_unlinked_sizes_with_fixed_corners() {
    let mut s = session();
    turned_rounded_rectangle(&mut s, 45.0);
    let before = page_bounds(&s);
    for flip in [1.0, -1.0] {
        let width = 2.0 * before.width();
        s.execute("object.setBounds", &json!({"width": flip * width, "reference": 0, "corners": false, "basis": "page", "typeAreas": true})).unwrap();
        let after = page_bounds(&s);
        assert!(near(after.width(), width) && near(after.height(), before.height()), "{before:?} to {after:?}, expected width {width}");
        assert!(Point::new(after.x0, after.y0).distance(Point::new(before.x0, before.y0)) < 1e-6);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn the_page_basis_fits_a_group_with_rescaled_polygon_corners() {
    let mut s = session();
    let polygon = id_of(&s.execute("shape.polygon", &json!({"cx": 150, "cy": 150, "radius": 60, "sides": 3})).unwrap());
    sel(&mut s, &[polygon]);
    s.execute("object.setLiveShape", &json!({"radius": 20})).unwrap();
    let inner = rect(&mut s, 144.0, 144.0, 10.0, 10.0);
    sel(&mut s, &[polygon, inner]);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.rotate", &json!({"angle": 25})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let before = page_bounds(&s);
    let width = 1.6 * before.width();
    s.execute("object.setBounds", &json!({"width": width, "reference": 8, "corners": true, "basis": "page"})).unwrap();
    let after = page_bounds(&s);
    assert!(near(after.width(), width) && near(after.height(), before.height()), "{before:?} to {after:?}, expected width {width}");
    assert!(near(after.x1, before.x1) && near(after.y1, before.y1));
}

#[test]
fn a_clamped_page_size_preview_keeps_the_rebuilt_reference() {
    let mut s = session();
    turned_rounded_rectangle(&mut s, 45.0);
    let before = page_bounds(&s);
    s.begin_interaction("Transform").unwrap();
    s.preview("object.setBounds", &json!({"width": 0, "reference": 0, "proportional": true, "corners": false, "basis": "page"})).unwrap();
    s.commit_interaction().unwrap();
    let after = page_bounds(&s);
    assert!(after.width() > 0.0 && after.width() < before.width() / 100.0, "{before:?} to {after:?}");
    assert!(near(after.x0, before.x0) && near(after.y0, before.y0), "{before:?} to {after:?}");
}

fn turned_rounded_rectangle(s: &mut Session, angle: f64) -> NodeId {
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": 150, "y": 175, "width": 100, "height": 50, "radius": 20})).unwrap());
    sel(s, &[id]);
    s.execute("object.rotate", &json!({"angle": angle, "absolute": true})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    id
}

fn rounded_radius(s: &Session, id: NodeId) -> f64 {
    LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().drawn_radius(0)
}

fn near_rect(a: Rect, b: Rect) -> bool {
    near(a.x0, b.x0) && near(a.y0, b.y0) && near(a.x1, b.x1) && near(a.y1, b.y1)
}

/// A width or height of 0 leaves art that a later size brings back as it was, whether the command runs or previews.
#[test]
fn a_size_of_zero_can_be_sized_back() {
    for (basis, side, length) in [("box", "width", 100.0), ("page", "width", 100.0), ("page", "height", 50.0)] {
        for (proportional, previewed) in [(false, false), (true, false), (false, true), (true, true)] {
            let case = format!("{basis} {side}, proportional {proportional}, previewed {previewed}");
            let mut s = session();
            let id = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
            sel(&mut s, &[id]);
            let before = page_bounds(&s);
            let mut params = json!({"basis": basis, "proportional": proportional, "clampPreview": false});
            params[side] = json!(0);
            if previewed {
                s.begin_interaction("Transform").unwrap();
                s.preview("object.setBounds", &params).unwrap();
                s.commit_interaction().unwrap();
            } else {
                s.execute("object.setBounds", &params).unwrap();
            }
            let small = page_bounds(&s);
            let shrunk = if side == "width" { small.width() } else { small.height() };
            assert!(shrunk > 0.0 && shrunk < 0.01, "{case}: {small:?}");

            let depth = undo_len(&s);
            s.execute("object.setBounds", &params).unwrap();
            assert_eq!(undo_len(&s), depth, "{case}: a second 0 changes nothing");

            params[side] = json!(length);
            s.execute("object.setBounds", &params).unwrap();
            assert!(near_rect(page_bounds(&s), before), "{case}: {before:?} to {:?}", page_bounds(&s));
        }
    }
}

/// A linked size of 0 on long, thin art keeps the thin side long enough to scale back, also when it is repeated. A
/// linked size other than 0 is exact.
#[test]
fn a_linked_size_of_zero_keeps_the_thin_side_of_long_art() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 100.0, 5000.0, 0.01);
    sel(&mut s, &[id]);
    let zero = json!({"width": 0, "proportional": true, "basis": "page"});
    s.execute("object.setBounds", &zero).unwrap();
    // The pixel grid counts edges a millionth of a point apart as one.
    let small = page_bounds(&s);
    assert!(small.height() > 1e-6 && small.width() < 5000.0, "{small:?}");
    let depth = undo_len(&s);
    s.execute("object.setBounds", &zero).unwrap();
    assert_eq!((page_bounds(&s), undo_len(&s)), (small, depth), "a second 0 changes nothing");
    s.execute("object.setBounds", &json!({"width": 5000, "proportional": true, "basis": "page"})).unwrap();
    let after = page_bounds(&s);
    assert!(near(after.width(), 5000.0) && near(after.height(), 0.01), "{after:?}");
    // The width leads when both are given.
    s.execute("object.setBounds", &json!({"width": 1, "height": 0, "proportional": true, "basis": "page"})).unwrap();
    assert!(near(page_bounds(&s).width(), 1.0), "{:?}", page_bounds(&s));
}

/// With Use Preview Bounds, a width inside the margins of a stroke that does not scale leaves the path
/// a width to scale back from.
#[test]
fn a_width_inside_a_fixed_stroke_can_be_sized_back() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = page_bounds(&s);
    for width in [5.0, before.width()] {
        s.execute("object.setBounds", &json!({"width": width, "strokes": false, "basis": "page"})).unwrap();
    }
    let after = page_bounds(&s);
    assert!((after.width() - before.width()).abs() < 1e-3 && (after.height() - before.height()).abs() < 1e-3, "{before:?} to {after:?}");
}

/// With Use Preview Bounds and strokes that scale, a height of 0 leaves a line's stroke 0.001 pt thick, and a small
/// height is exact, though a stroke scales by the square root of the two scales' product.
#[test]
fn a_scaled_stroke_that_gives_a_line_its_height_can_be_sized_back() {
    let mut s = session();
    let line = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})).unwrap());
    sel(&mut s, &[line]);
    s.execute("stroke.set", &json!({"weight": 10, "cap": "butt"})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    for (height, want) in [(0.05, 0.05), (0.0, 0.001), (10.0, 10.0)] {
        s.execute("object.setBounds", &json!({"height": height, "strokes": true, "basis": "page"})).unwrap();
        let b = page_bounds(&s);
        assert!(near(b.height(), want) && near(b.width(), 100.0), "height {height}: {b:?}");
    }
}

/// The least length is for a size of 0 alone: a small size keeps the proportions of thin art, and a scaled stroke
/// gives nearly upright art the width asked for.
#[test]
fn a_small_size_other_than_zero_is_exact() {
    let mut s = session();
    let rule = rect(&mut s, 0.0, 100.0, 1000.0, 0.05);
    sel(&mut s, &[rule]);
    s.execute("object.setBounds", &json!({"width": 10, "height": 0.0005, "basis": "page"})).unwrap();
    let b = page_bounds(&s);
    assert!(near(b.width(), 10.0) && (b.height() - 0.0005).abs() < 1e-9, "{b:?}");

    let line = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 100.0005, "y2": 200})).unwrap());
    sel(&mut s, &[line]);
    s.execute("stroke.set", &json!({"weight": 10, "cap": "butt"})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    for width in [5.0, 0.05] {
        s.execute("object.setBounds", &json!({"width": width, "strokes": true, "basis": "page"})).unwrap();
        assert!((page_bounds(&s).width() - width).abs() < 1e-3, "width {width}: {:?}", page_bounds(&s));
    }
}

/// With Use Preview Bounds and strokes that scale, a second width of 0 leaves the height alone and adds no undo step.
#[test]
fn a_repeated_width_of_zero_with_scaled_strokes_changes_nothing() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let zero = json!({"width": 0, "strokes": true, "basis": "page"});
    s.execute("object.setBounds", &zero).unwrap();
    let (small, depth) = (page_bounds(&s), undo_len(&s));
    assert!(near(small.height(), 60.0), "{small:?}");
    s.execute("object.setBounds", &zero).unwrap();
    assert_eq!((page_bounds(&s), undo_len(&s)), (small, depth));
}

/// Art aligned to the pixel grid keeps two edges apart at a width of 0, so it can be sized back.
#[test]
fn a_pixel_aligned_width_of_zero_can_be_sized_back() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 20.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
    let before = page_bounds(&s);
    for width in [0.0, before.width()] {
        s.execute("object.setBounds", &json!({"width": width, "reference": 0, "basis": "page"})).unwrap();
        let (sized, depth) = (page_bounds(&s), undo_len(&s));
        assert!(sized.width() > 0.0);
        if width == 0.0 {
            s.execute("object.setBounds", &json!({"width": width, "reference": 0, "basis": "page"})).unwrap();
            assert_eq!((page_bounds(&s), undo_len(&s)), (sized, depth), "a second 0 changes nothing");
        }
    }
    assert!(near_rect(page_bounds(&s), before), "{before:?} to {:?}", page_bounds(&s));
}

/// Repeating a width that leaves pixel-aligned art as narrow as the grid lets it be adds no undo step: a path with a
/// step in it stays 2 pt wide, and a square stays 1 pt wide with a stroke that keeps its weight or scales.
#[test]
fn a_repeated_least_width_on_the_pixel_grid_changes_nothing() {
    let stepped = "M100 100 L120 100 L120 110 L110 110 L110 120 L100 120 Z";
    let square = "M100 100 L120 100 L120 120 L100 120 Z";
    for (d, preview, strokes, basis, width, want) in [
        (stepped, false, false, "page", 0, 2.0),
        (square, true, false, "box", 0, 1.0),
        (square, true, false, "page", 0, 1.0),
        (square, true, false, "page", 5, 1.0),
        (square, true, true, "page", 0, 1.0),
    ] {
        let case = format!("{d}, strokes {strokes}, basis {basis}, width {width}");
        let mut s = session();
        let id = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
        sel(&mut s, &[id]);
        s.execute("stroke.set", &json!({"weight": 10})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
        let params = json!({"width": width, "strokes": strokes, "reference": 0, "basis": basis});
        s.execute("object.setBounds", &params).unwrap();
        let (small, depth) = (page_bounds(&s), undo_len(&s));
        assert!(near(path_width(&s, id), want), "{case}: {:?}", anchors(&s, id));
        s.execute("object.setBounds", &params).unwrap();
        assert_eq!((page_bounds(&s), undo_len(&s)), (small, depth), "{case}");
    }
}

/// A page width inside the margins of a stroke that keeps its weight leaves a path 0.001 pt wide, as a width of 0
/// does, and keeps its height. Repeating the width changes nothing.
#[test]
fn a_page_width_inside_a_fixed_stroke_leaves_the_least_width() {
    for width in [0, 5] {
        let mut s = session();
        let id = id_of(&s.execute("path.create", &json!({"d": "M100 100 L120 100 L120 120 L100 120 Z"})).unwrap());
        sel(&mut s, &[id]);
        s.execute("stroke.set", &json!({"weight": 10})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let params = json!({"width": width, "strokes": false, "reference": 0, "basis": "page"});
        s.execute("object.setBounds", &params).unwrap();
        let (small, depth) = (page_bounds(&s), undo_len(&s));
        assert!((path_width(&s, id) - 0.001).abs() < 1e-9, "width {width}: {:?}", anchors(&s, id));
        assert!(near(small.width(), 10.001) && near(small.height(), 30.0), "width {width}: {small:?}");
        s.execute("object.setBounds", &params).unwrap();
        assert_eq!((page_bounds(&s), undo_len(&s)), (small, depth), "width {width}");
    }
}

/// A width of 0 still sizes pixel-aligned art when a wide fixed stroke next to it keeps the selection as wide as it was.
#[test]
fn a_width_of_zero_sizes_pixel_aligned_art_inside_a_wide_stroke() {
    let mut s = session();
    let line = id_of(&s.execute("shape.line", &json!({"x1": 105, "y1": 100, "x2": 105, "y2": 150})).unwrap());
    sel(&mut s, &[line]);
    s.execute("stroke.set", &json!({"weight": 40, "cap": "butt"})).unwrap();
    let id = rect(&mut s, 100.0, 100.0, 10.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    sel(&mut s, &[line, id]);
    assert!(near(page_bounds(&s).width(), 40.0), "{:?}", page_bounds(&s));
    s.execute("object.setBounds", &json!({"width": 0, "strokes": false, "basis": "page"})).unwrap();
    assert!(near(path_width(&s, id), 1.0), "{:?}", anchors(&s, id));
}

/// The distance along the page between the outermost anchors of path `id`.
fn path_width(s: &Session, id: NodeId) -> f64 {
    let xs = || anchors(s, id).into_iter().map(|p| p.x);
    xs().fold(f64::MIN, f64::max) - xs().fold(f64::MAX, f64::min)
}

/// A width of 0 about an origin moves pixel-aligned art that is already 1 pt wide toward it.
#[test]
fn a_least_width_on_the_pixel_grid_still_moves_toward_an_origin() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 1.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
    s.execute("object.setBounds", &json!({"width": 0, "origin": [0, 100], "strokes": false, "basis": "page"})).unwrap();
    let b = page_bounds(&s);
    assert!(b.x0.abs() < 1.0 && near(b.width(), 1.0), "{b:?}");
}

/// With Use Preview Bounds and strokes that scale, a width near 0 leaves the path inside its stroke a width to scale
/// back from.
#[test]
fn a_tiny_width_with_scaled_strokes_can_be_sized_back() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 10.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    for width in [0.0001, 20.0] {
        s.execute("object.setBounds", &json!({"width": width, "strokes": true, "basis": "box"})).unwrap();
    }
    let b = page_bounds(&s);
    assert!((path_width(&s, id) - 10.0).abs() < 0.01 && (b.width() - 20.0).abs() < 0.01 && (b.height() - 60.0).abs() < 0.01, "{b:?}");
}

/// Far out on an infinite canvas, where neighboring coordinates are more than a billionth of a point apart, a tiny
/// width with a stroke that scales still leaves the path a width to scale back from.
#[test]
fn a_tiny_width_with_scaled_strokes_can_be_sized_back_far_from_the_origin() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "canvas": "infinite"})).unwrap();
    let id = rect(&mut s, 1e8, 100.0, 10.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    for (width, least) in [(0.0001, 1e-7), (20.0, 1.0)] {
        s.execute("object.setBounds", &json!({"width": width, "strokes": true, "basis": "box"})).unwrap();
        assert!(path_width(&s, id) > least, "width {width}: {:?}", anchors(&s, id));
    }
    // Scaling a path this narrow back up this far out rounds its edges to whole points.
    let b = page_bounds(&s);
    assert!((path_width(&s, id) - 10.0).abs() < 2.5 && (b.width() - 20.0).abs() < 2.5, "{b:?}: {:?}", anchors(&s, id));
}

/// A tiny width asked for together with a height that takes the ends of turned art far out still leaves the path a
/// width there, and its box the angle to scale it back at.
#[test]
fn a_tiny_width_with_a_huge_height_can_be_sized_back_on_turned_art() {
    for turn in [45.0, 30.0, 89.9] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300, "canvas": "infinite"})).unwrap();
        let id = rect(&mut s, 100.0, 100.0, 10.0, 50.0);
        sel(&mut s, &[id]);
        s.execute("object.rotate", &json!({"angle": turn, "absolute": true})).unwrap();
        s.execute("stroke.set", &json!({"weight": 10})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        // The turn is stored with the rounding of its sine and cosine.
        let turned = angle(&s, id);
        assert!(near(turned, turn), "{turned}");
        let width = |s: &Session| {
            let a = anchors(s, id);
            a[0].distance(a[1]).min(a[1].distance(a[2]))
        };
        s.execute("object.setBounds", &json!({"width": 0.0001, "height": 1e8, "strokes": true, "basis": "box"})).unwrap();
        // Neighboring coordinates are up to 1.5e-8 pt apart at the ends of the art.
        assert!(width(&s) > 1e-7, "turned {turn}: {:?}", anchors(&s, id));
        assert_eq!(angle(&s, id), turned);
        s.execute("object.setBounds", &json!({"width": 20, "height": 60, "strokes": true, "basis": "box"})).unwrap();
        // The rounding of the narrow path is scaled up with it.
        assert!((width(&s) - 10.0).abs() < 2.5, "turned {turn}: {:?}", anchors(&s, id));
    }
}

/// With Use Preview Bounds and strokes that scale, a width of 0 narrows the stroke of pixel-aligned art whose path is
/// already as narrow as the grid lets it be: an upright line, and a path 1 pt wide. A second 0 changes nothing, also
/// for wider art with a thick stroke.
#[test]
fn a_width_of_zero_narrows_the_stroke_of_the_narrowest_pixel_aligned_art() {
    let line = "M100 100 L100 200";
    let upright = "M100 100 L101 100 L101 120 L100 120 Z";
    let square = "M100 100 L120 100 L120 120 L100 120 Z";
    for (d, weight, most) in [(line, 10.0, 0.0011), (line, 0.4, 0.0011), (upright, 10.0, 2.0), (square, 50.0, 2.0)] {
        let case = format!("{d}, weight {weight}");
        let mut s = session();
        let id = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
        sel(&mut s, &[id]);
        s.execute("stroke.set", &json!({"weight": weight, "cap": "butt"})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
        let (before, path) = (page_bounds(&s), path_width(&s, id).min(1.0));
        let zero = json!({"width": 0, "strokes": true, "basis": "page"});
        s.execute("object.setBounds", &zero).unwrap();
        let (small, depth) = (page_bounds(&s), undo_len(&s));
        assert!(small.width() > 0.0 && small.width() < most, "{case}: {before:?} to {small:?}");
        assert!(near(path_width(&s, id), path), "{case}: {:?}", anchors(&s, id));
        s.execute("object.setBounds", &zero).unwrap();
        assert_eq!((page_bounds(&s), undo_len(&s)), (small, depth), "{case}");
    }
}

/// With Use Preview Bounds and strokes that scale, a width too small for a nearly upright line still narrows its
/// stroke.
#[test]
fn a_tiny_width_narrows_the_stroke_of_a_nearly_upright_line() {
    let mut s = session();
    let line = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 100.0005, "y2": 200})).unwrap());
    sel(&mut s, &[line]);
    s.execute("stroke.set", &json!({"weight": 10, "cap": "butt"})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    s.execute("object.setBounds", &json!({"width": 0.01, "strokes": true, "basis": "page"})).unwrap();
    assert!(page_bounds(&s).width() < 0.1, "{:?}", page_bounds(&s));
}

/// The stroke supplies nearly all the width of a line only a millionth of a point from upright, so the stroke takes the
/// width asked for.
#[test]
fn a_smaller_width_narrows_the_stroke_of_an_almost_upright_line() {
    let mut s = session();
    let line = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 100.000001, "y2": 200})).unwrap());
    sel(&mut s, &[line]);
    s.execute("stroke.set", &json!({"weight": 10, "cap": "butt"})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    for basis in ["page", "box"] {
        s.execute("object.setBounds", &json!({"width": 5, "strokes": true, "basis": basis})).unwrap();
        assert!((page_bounds(&s).width() - 5.0).abs() < 0.01, "{basis}: {:?}", page_bounds(&s));
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// With Use Preview Bounds and strokes that scale, a tiny width leaves pixel-aligned art two edges to scale back from.
#[test]
fn a_tiny_width_with_scaled_strokes_keeps_pixel_aligned_edges_apart() {
    let mut s = session();
    let id = id_of(&s.execute("path.create", &json!({"d": "M100 100 L110 100 L110 150 L100 150 Z"})).unwrap());
    sel(&mut s, &[id]);
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.execute("object.setPixelAligned", &json!({"id": id.0})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    s.execute("object.setBounds", &json!({"width": 0.003, "strokes": true, "basis": "page"})).unwrap();
    assert!(near(path_width(&s, id), 1.0), "{:?}", anchors(&s, id));
}

/// Anchors selected with Direct Selection keep their arrangement at a width of 0.
#[test]
fn selected_anchors_at_a_width_of_zero_can_be_sized_back() {
    for proportional in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]]})).unwrap();
        let before = page_bounds(&s);
        for width in [0.0, 100.0] {
            s.execute("object.setBounds", &json!({"width": width, "proportional": proportional})).unwrap();
        }
        assert!(near_rect(page_bounds(&s), before), "proportional {proportional}: {before:?} to {:?}", page_bounds(&s));
    }
}

/// A line has one side to scale: the other keeps its length of 0, and a length given for it is reported, by the
/// command and by its preview.
#[test]
fn a_length_for_a_flat_side_is_reported_and_changes_nothing() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let line = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})).unwrap());
    sel(&mut s, &[line]);
    let (before, depth) = (page_bounds(&s), undo_len(&s));
    let flat = json!({"height": 30, "basis": "page", "clampPreview": false});
    let reply = s.execute("object.setBounds", &flat).unwrap();
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("no height to scale")), "{reply}");
    s.begin_interaction("Transform").unwrap();
    let reply = s.preview("object.setBounds", &flat).unwrap();
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("no height to scale")), "{reply}");
    s.commit_interaction().unwrap();
    // A handle drag previews both sides, so it has nothing to report.
    s.begin_interaction("Transform").unwrap();
    let reply = s.preview("object.setBounds", &json!({"width": 100, "height": 30})).unwrap();
    assert!(reply.get("warning").is_none(), "{reply}");
    s.cancel_interaction().unwrap();
    assert_eq!((page_bounds(&s), undo_len(&s)), (before, depth));

    for params in [json!({"width": 40, "basis": "page"}), json!({"height": 0, "basis": "page"})] {
        let reply = s.execute("object.setBounds", &params).unwrap();
        assert!(reply.get("warning").is_none(), "{params}: {reply}");
    }
    let after = page_bounds(&s);
    assert!(near(after.width(), 40.0) && near(after.height(), 0.0), "{after:?}");
}

/// `origin` keeps a page point in place while the selection is sized, in place of the reference point; it is an
/// error with `x` or `y`, with anchor points selected, and when it is not two numbers, and nothing changes then.
#[test]
fn set_bounds_keeps_the_origin_in_place() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.setBounds", &json!({"width": 200, "reference": 0, "origin": [150, 125]})).unwrap();
    let b = page_bounds(&s);
    assert!(near(b.x0, 50.0) && near(b.x1, 250.0) && near(b.y0, 100.0) && near(b.height(), 50.0), "{b:?}");
    let (before, n) = (anchors(&s, a), undo_len(&s));
    let refused = [
        json!({"width": 50, "origin": [0, 0], "x": 10}),
        json!({"width": 50, "origin": [0, 0], "y": 10}),
        json!({"width": 50, "origin": [0]}),
        json!({"width": 50, "origin": [0, 0, 0]}),
        json!({"width": 50, "origin": "center"}),
    ];
    for p in refused {
        assert!(s.execute("object.setBounds", &p).is_err(), "{p}");
    }
    assert_eq!((anchors(&s, a), undo_len(&s)), (before.clone(), n));
    // A null origin keeps the reference point, as an omitted one does.
    s.execute("object.setBounds", &json!({"width": 100, "reference": 0, "origin": null})).unwrap();
    let c = page_bounds(&s);
    assert!(near(c.x0, b.x0) && near(c.width(), 100.0), "{b:?} to {c:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    let n = undo_len(&s);
    let e = s.execute("object.setBounds", &json!({"width": 50, "origin": [0, 0]})).unwrap_err();
    assert!(e.to_string().contains("anchor points"), "{e}");
    assert_eq!((anchors(&s, a), undo_len(&s)), (before, n));
}

/// `object.setBounds` with its default basis measures along the turned box.
#[test]
fn set_bounds_by_default_follows_the_turned_box() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let n = undo_len(&s);
    s.execute("object.setBounds", &json!({"width": 200, "reference": 4})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let b = selection_box(&s);
    assert!(near(b.rect.width(), 200.0) && near(b.rect.height(), 50.0) && near(b.angle, 45.0), "{b:?}");
    assert!(b.center().distance(Point::new(200.0, 200.0)) < 1e-6);
    // X/Y place the box's own reference point on the page.
    s.execute("object.setBounds", &json!({"x": 300, "y": 100, "reference": 0})).unwrap();
    let b = selection_box(&s);
    assert!(b.reference_point(0).distance(Point::new(300.0, 100.0)) < 1e-6, "{b:?}");
    assert!(near(angle(&s, a), 45.0));
}

#[test]
fn set_bounds_whole_number_references_match_integer_references() {
    for direct in [false, true] {
        for index in 0..=9 {
            let run = |reference: Value| {
                let mut s = session();
                let a = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
                sel(&mut s, &[a]);
                if direct {
                    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
                }
                let before = anchors(&s, a);
                let selection = s.doc().unwrap().selection.clone();
                let n = undo_len(&s);
                s.execute("object.setBounds", &json!({"x": 200, "y": 300, "reference": reference})).unwrap();
                assert_eq!(undo_len(&s), n + 1);
                assert_eq!(s.doc().unwrap().selection, selection);
                if !direct {
                    let b = selection_box(&s);
                    assert!(b.reference_point(index.min(8)).distance(Point::new(200.0, 300.0)) < 1e-6, "{b:?}");
                }
                let after = anchors(&s, a);
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(anchors(&s, a), before);
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(anchors(&s, a), after);
                after
            };
            assert_eq!(run(json!(index as f64)), run(json!(index)), "reference {index}, direct {direct}");
            if index == 8 {
                assert_eq!(run(json!(u64::MAX)), run(json!(8)), "large reference, direct {direct}");
                assert_eq!(run(json!(1e100)), run(json!(8)), "large float reference, direct {direct}");
            }
        }
    }
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    assert!(s.execute("object.setBounds", &json!({"x": 200, "y": 300, "reference": Value::Null})).is_err());
    s.execute("object.setBounds", &json!({"x": 200, "y": 300})).unwrap();
    assert!(selection_box(&s).center().distance(Point::new(200.0, 300.0)) < 1e-6);
}

#[test]
fn set_bounds_rejects_invalid_references_without_changes() {
    for direct in [false, true] {
        for reference in [json!(-1), json!(-1.0), json!(0.5), json!(8.5), json!("0"), json!(true), json!([]), json!({})] {
            let mut s = session();
            let a = rect(&mut s, 10.0, 20.0, 100.0, 50.0);
            sel(&mut s, &[a]);
            if direct {
                s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
            }
            let before = anchors(&s, a);
            let selection = s.doc().unwrap().selection.clone();
            let n = undo_len(&s);
            assert!(s.execute("object.setBounds", &json!({"x": 200, "y": 300, "reference": reference})).is_err(), "{reference}, direct {direct}");
            assert_eq!(anchors(&s, a), before);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_len(&s), n);
        }
    }
}

#[test]
fn reset_bounding_box_squares_the_box_in_one_step() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let geometry = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let n = undo_len(&s);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(angle(&s, a), 0.0);
    // The art stays; the box is square to the page around it.
    let b = selection_box(&s);
    assert_eq!(b.angle, 0.0);
    assert_eq!(b.rect, geometry);
    // Nothing left to reset: no step.
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 0);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(angle(&s, a), 45.0));
}

/// The angles of every object in `n`'s subtree, opacity mask art included, layers left out.
fn subtree_angles(n: &Node, out: &mut Vec<f64>) {
    if !n.is_layer() {
        out.push(n.bbox_angle);
    }
    for c in n.children().into_iter().flatten() {
        subtree_angles(c, out);
    }
    if let Some(m) = &n.extras().mask {
        subtree_angles(&m.art, out);
    }
}

/// The angles of every object in the document, opacity mask art included, layers left out.
fn object_angles(s: &Session) -> Vec<f64> {
    let mut out = vec![];
    for l in &s.doc().unwrap().doc.layers {
        subtree_angles(l, &mut out);
    }
    out
}

#[test]
fn reset_bounding_box_squares_the_objects_inside_a_group() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.rotate", &json!({"angle": 10})).unwrap();
    assert!(near(angle(&s, g), 10.0) && near(angle(&s, a), 30.0) && near(angle(&s, b), 30.0));
    let n = undo_len(&s);
    // The group and both members, in one step.
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 3);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(object_angles(&s), [0.0; 3], "the group and both members");
    s.execute("object.ungroup", &json!({})).unwrap();
    assert_eq!(selection_box(&s).angle, 0.0);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 0);
    // Undo brings every angle back.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(angle(&s, g), 10.0) && near(angle(&s, a), 30.0) && near(angle(&s, b), 30.0));
}

#[test]
fn reset_bounding_box_squares_the_turned_members_of_a_square_group() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    assert_eq!(selection_box(&s).angle, 0.0);
    let n = undo_len(&s);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 2);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("object.ungroup", &json!({})).unwrap();
    assert_eq!(selection_box(&s).angle, 0.0);
}

#[test]
fn rotate_bounding_box_turns_the_box_and_leaves_the_art() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    let art = anchors(&s, a);
    let n = undo_len(&s);
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": 90})).unwrap();
    assert_eq!((r["changed"].as_u64(), r["angle"].as_f64()), (Some(1), Some(90.0)));
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(anchors(&s, a), art, "the art stays where it is");
    // The box is at 90°, so its width runs along the rectangle's 50 pt side.
    let b = selection_box(&s);
    assert!(near(b.angle, 90.0));
    assert!(near(b.rect.width(), 50.0) && near(b.rect.height(), 100.0), "{b:?}");
    // By an angle from the box's angle; absolute sets it; the result wraps to (-180, 180].
    s.execute("object.rotateBoundingBox", &json!({"angle": 20})).unwrap();
    assert!(near(angle(&s, a), 110.0));
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": 200, "absolute": true})).unwrap();
    assert!(near(r["angle"].as_f64().unwrap(), -160.0) && near(angle(&s, a), -160.0));
    // A box already at the angle changes nothing and adds no step.
    let n = undo_len(&s);
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": -160, "absolute": true})).unwrap();
    assert_eq!(r["changed"], 0);
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": 360})).unwrap();
    assert_eq!(r["changed"], 0);
    assert_eq!(undo_len(&s), n);
    // Undo turns the box back; Reset Bounding Box squares it.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(angle(&s, a), 110.0));
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    assert_eq!(anchors(&s, a), art);
}

/// Turns that add up to 0 within the tolerance leave the box at exactly 0, so the box measures
/// square to the page and Reset Bounding Box has nothing to square.
#[test]
fn rotate_bounding_box_back_to_zero_stores_zero() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    for by in [0.3, -0.1] {
        s.execute("object.rotateBoundingBox", &json!({"angle": by})).unwrap();
    }
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": -0.2})).unwrap();
    assert_eq!((r["angle"].as_f64(), angle(&s, a)), (Some(0.0), 0.0), "{r}");
    assert_eq!(selection_box(&s).angle, 0.0);
    let n = undo_len(&s);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 0);
    assert_eq!(undo_len(&s), n);
    // A negative zero is reported and stored as 0.
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": -0.0, "absolute": true})).unwrap();
    let got = r["angle"].as_f64().unwrap();
    assert!(got == 0.0 && got.is_sign_positive(), "{r}");
    assert_eq!(r["changed"], 0);
}

#[test]
fn rotate_bounding_box_gives_a_mixed_selection_one_angle() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = turned_rect(&mut s);
    sel(&mut s, &[a, b]);
    // The objects share no angle, so the box is square to the page and turns from 0.
    assert_eq!(selection_box(&s).angle, 0.0);
    let n = undo_len(&s);
    assert_eq!(s.execute("object.rotateBoundingBox", &json!({"angle": 10})).unwrap()["changed"], 2);
    assert_eq!(undo_len(&s), n + 1, "one step for both");
    assert!(near(angle(&s, a), 10.0) && near(angle(&s, b), 10.0));
    assert!(near(selection_box(&s).angle, 10.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(angle(&s, a), 0.0) && near(angle(&s, b), 45.0));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(near(angle(&s, a), 10.0) && near(angle(&s, b), 10.0));
}

#[test]
fn rotate_bounding_box_turns_the_objects_inside_a_group_with_it() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let art = (anchors(&s, a), anchors(&s, b));
    // The group and both members, as Reset Bounding Box counts them.
    assert_eq!(s.execute("object.rotateBoundingBox", &json!({"angle": 30})).unwrap()["changed"], 3);
    // The members keep their 20° relative to the group's box.
    assert!(near(angle(&s, g), 30.0) && near(angle(&s, a), 50.0) && near(angle(&s, b), 50.0));
    assert_eq!((anchors(&s, a), anchors(&s, b)), art);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(angle(&s, g), 0.0) && near(angle(&s, a), 20.0) && near(angle(&s, b), 20.0));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(near(angle(&s, g), 30.0) && near(angle(&s, a), 50.0) && near(angle(&s, b), 50.0));
    // After Ungroup the members still share a turned box.
    s.execute("object.ungroup", &json!({})).unwrap();
    assert!(near(selection_box(&s).angle, 50.0));
}

/// The art of a linked opacity mask turns with its object; an unlinked mask's art keeps its angle.
#[test]
fn rotate_bounding_box_turns_a_linked_masks_art_only() {
    let mask_angle = |s: &Session, a: NodeId| s.doc().unwrap().doc.node(a).unwrap().extras().mask.as_ref().unwrap().art.bbox_angle;
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 150.0, 120.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert_eq!(s.execute("object.rotateBoundingBox", &json!({"angle": 30})).unwrap()["changed"], 2);
    assert!(near(angle(&s, a), 30.0) && near(mask_angle(&s, a), 30.0));
    s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
    assert_eq!(s.execute("object.rotateBoundingBox", &json!({"angle": 10})).unwrap()["changed"], 1);
    assert!(near(angle(&s, a), 40.0) && near(mask_angle(&s, a), 30.0));
}

/// Rotate Bounding Box and Reset Bounding Box act on the same boxes: after a turn of a group that
/// holds an object with a linked opacity mask, Reset squares every box it turned.
#[test]
fn reset_bounding_box_squares_every_box_rotate_bounding_box_turned() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 150.0, 120.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let c = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a, c]);
    s.execute("object.group", &json!({})).unwrap();
    let art = (anchors(&s, a), anchors(&s, c));
    // The group, the masked object, its mask's art and the other rectangle.
    assert_eq!(s.execute("object.rotateBoundingBox", &json!({"angle": 25})).unwrap()["changed"], 4);
    let turned = object_angles(&s);
    assert_eq!(turned.len(), 4, "{turned:?}");
    assert!(turned.iter().all(|x| near(*x, 25.0)), "{turned:?}");
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 4);
    assert_eq!(object_angles(&s), [0.0; 4]);
    assert_eq!((anchors(&s, a), anchors(&s, c)), art);
}

#[test]
fn rotate_bounding_box_refuses_bad_params() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    let n = undo_len(&s);
    for p in [json!({}), json!({"angle": null}), json!({"angle": "30"}), json!({"angle": 30, "absolute": "yes"})] {
        assert!(s.execute("object.rotateBoundingBox", &p).is_err(), "{p}");
    }
    assert_eq!((angle(&s, a), undo_len(&s)), (0.0, n));
    // Nothing selected: the command is not enabled.
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("object.rotateBoundingBox", &json!({"angle": 30})).is_err());
}

/// Two rectangles turned 20°, put in a container by `make`, turned 10° with it and reset, then
/// released by `release`: nothing stands at an angle before or after the release.
fn reset_then_release(make: &str, release: &str) -> Session {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 150.0, 120.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    s.execute(make, &json!({})).unwrap();
    s.execute("object.rotate", &json!({"angle": 10})).unwrap();
    assert!(object_angles(&s).iter().any(|a| near(*a, 30.0)), "{make}: {:?}", object_angles(&s));
    s.execute("object.resetBoundingBox", &json!({})).unwrap();
    assert!(object_angles(&s).iter().all(|a| *a == 0.0), "{make}: {:?}", object_angles(&s));
    s.execute(release, &json!({})).unwrap();
    assert!(object_angles(&s).iter().all(|a| *a == 0.0), "{release}: {:?}", object_angles(&s));
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 0, "{release}");
    s
}

#[test]
fn reset_bounding_box_then_release_clipping_mask() {
    reset_then_release("object.clippingMask.make", "object.clippingMask.release");
}

#[test]
fn reset_bounding_box_then_release_compound_path() {
    reset_then_release("object.compoundPath.make", "object.compoundPath.release");
}

#[test]
fn reset_bounding_box_then_expand_blend() {
    reset_then_release("object.blend.make", "object.blend.expand");
}

#[test]
fn reset_bounding_box_then_release_envelope() {
    reset_then_release("object.envelope.makeWithWarp", "object.envelope.release");
}

#[test]
fn reset_bounding_box_then_release_repeat() {
    reset_then_release("object.repeat.grid", "object.repeat.release");
}

#[test]
fn reset_bounding_box_then_release_intertwine() {
    reset_then_release("object.intertwine.make", "object.intertwine.release");
}

/// A symbol of two rectangles, the first turned `inner` degrees before the symbol is made, placed
/// as an instance that is then turned 20°.
fn turned_instance(inner: f64) -> (Session, NodeId) {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 150.0, 220.0, 100.0, 50.0);
    if inner != 0.0 {
        sel(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": inner})).unwrap();
    }
    sel(&mut s, &[a, b]);
    let inst = id_of(&s.execute("symbol.new", &json!({"name": "Pair"})).unwrap());
    sel(&mut s, &[inst]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    assert!(near(angle(&s, inst), 20.0));
    (s, inst)
}

/// Break Link and Expand with the parameters that turn instance `inst` into its art.
fn expand_instance(s: &mut Session, command: &str, inst: NodeId) {
    sel(s, &[inst]);
    let params = if command == "symbol.breakLink" { json!({"ids": [inst.0]}) } else { json!({"object": true, "fill": false, "stroke": false}) };
    s.execute(command, &params).unwrap();
    assert!(s.doc().unwrap().doc.node(inst).is_none_or(|n| !matches!(n.kind, vectorcraft_doc::NodeKind::SymbolInstance { .. })), "{command}");
}

/// The angles of the objects inside the document's only top-level object, that object included.
fn art_angles(s: &Session) -> Vec<f64> {
    let d = &s.doc().unwrap().doc;
    let layer = d.layers.first().unwrap();
    let top = layer.children().unwrap();
    assert_eq!(top.len(), 1);
    let mut out = vec![];
    subtree_angles(&top[0], &mut out);
    out
}

#[test]
fn reset_bounding_box_then_expand_symbol_instance() {
    for command in ["symbol.breakLink", "object.expand"] {
        let (mut s, inst) = turned_instance(0.0);
        assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
        assert_eq!(angle(&s, inst), 0.0);
        expand_instance(&mut s, command, inst);
        let angles = art_angles(&s);
        assert!(angles.len() >= 2 && angles.iter().all(|a| near(*a, 0.0)), "{command}: {angles:?}");
        s.execute("select.all", &json!({})).unwrap();
        assert_eq!(selection_box(&s).angle, 0.0, "{command}");
    }
}

#[test]
fn expanding_a_turned_symbol_instance_keeps_its_angle() {
    for command in ["symbol.breakLink", "object.expand"] {
        let (mut s, inst) = turned_instance(0.0);
        expand_instance(&mut s, command, inst);
        let angles = art_angles(&s);
        assert!(angles.len() >= 2 && angles.iter().all(|a| near(*a, 20.0)), "{command}: {angles:?}");
    }
}

#[test]
fn reset_bounding_box_then_expand_keeps_the_angles_inside_the_symbol() {
    for command in ["symbol.breakLink", "object.expand"] {
        let (mut s, inst) = turned_instance(30.0);
        s.execute("object.resetBoundingBox", &json!({})).unwrap();
        expand_instance(&mut s, command, inst);
        // The turned rectangle keeps the 30° it had in the symbol; the rest stand square.
        let mut angles = art_angles(&s);
        angles.sort_by(f64::total_cmp);
        assert!(near(*angles.last().unwrap(), 30.0) && angles[..angles.len() - 1].iter().all(|a| near(*a, 0.0)), "{command}: {angles:?}");
    }
}

/// The group that an instance's opacity adds around the art of a one-object symbol stands as the
/// instance's box does, turned or reset.
#[test]
fn expanding_a_faded_symbol_instance_gives_its_group_the_instance_box() {
    for command in ["symbol.breakLink", "object.expand"] {
        for reset in [false, true] {
            let mut s = session();
            let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
            sel(&mut s, &[a]);
            let inst = id_of(&s.execute("symbol.new", &json!({"name": "One"})).unwrap());
            sel(&mut s, &[inst]);
            s.execute("object.rotate", &json!({"angle": 20})).unwrap();
            s.execute("object.setProps", &json!({"ids": [inst.0], "opacity": 50})).unwrap();
            if reset {
                s.execute("object.resetBoundingBox", &json!({})).unwrap();
            }
            expand_instance(&mut s, command, inst);
            let want = if reset { 0.0 } else { 20.0 };
            let angles = art_angles(&s);
            assert!(angles.len() == 2 && angles.iter().all(|a| near(*a, want)), "{command}, reset {reset}: {angles:?}");
        }
    }
}

/// A mirrored instance: turned 170° and then reflected, its box stands 180° from the box its
/// transform gives in one step. The art takes the instance's box, and stands square after a reset.
#[test]
fn expanding_a_reflected_symbol_instance_keeps_its_box() {
    for command in ["symbol.breakLink", "object.expand"] {
        for reset in [false, true] {
            let (mut s, inst) = turned_instance(0.0);
            s.execute("object.rotate", &json!({"angle": 150})).unwrap();
            s.execute("object.reflect", &json!({"axis": "horizontal", "basis": "page"})).unwrap();
            assert!(near(angle(&s, inst), -170.0), "{}", angle(&s, inst));
            if reset {
                s.execute("object.resetBoundingBox", &json!({})).unwrap();
            }
            let want = angle(&s, inst);
            expand_instance(&mut s, command, inst);
            let angles = art_angles(&s);
            assert!(angles.len() >= 2 && angles.iter().all(|a| near(*a, want)), "{command}, reset {reset}: {angles:?}");
        }
    }
}

#[test]
fn reset_bounding_box_then_release_linked_opacity_mask() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 150.0, 120.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let mask = s.doc().unwrap().doc.node(a).unwrap().extras().mask.clone().unwrap();
    assert!(mask.linked && near(mask.art.bbox_angle, 20.0));
    drop(s);
    reset_then_release("transparency.makeOpacityMask", "transparency.releaseOpacityMask");
}

#[test]
fn reset_bounding_box_leaves_the_art_of_an_unlinked_opacity_mask() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 150.0, 120.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
    let mask_angle = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().extras().mask.as_ref().unwrap().art.bbox_angle;
    assert!(near(angle(&s, a), 20.0) && near(mask_angle(&s), 20.0));
    // Only the object: its mask's art no longer turns with it.
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    assert_eq!(angle(&s, a), 0.0);
    assert!(near(mask_angle(&s), 20.0));
}

#[test]
fn page_flips_keep_an_upright_box_upright() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    sel(&mut s, &[a]);
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    s.execute("object.reflect", &json!({"axis": "horizontal"})).unwrap();
    assert_eq!(angle(&s, a), 0.0);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    // Along the box's own axis the box keeps its angle; along the page's axis it flips with the object
    // (-30° stands as 150° does).
    s.execute("object.reflect", &json!({"axis": "vertical", "basis": "box"})).unwrap();
    assert!(near(angle(&s, a), 30.0));
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    assert!(near(angle(&s, a), -30.0));
}

fn same_matrix(a: Affine, b: Affine) -> bool {
    a.as_coeffs().iter().zip(b.as_coeffs()).all(|(x, y)| near(*x, y))
}

/// After a rotation, Scale and a named Reflect with `basis: "box"` act along the turned bounding box
/// until Reset Bounding Box, and Transform Again repeats the matrix the transform applied on the page.
#[test]
fn scale_and_reflect_follow_the_turned_box() {
    let mut s = session();
    let a = turned_rect(&mut s);
    let page = |s: &Session, ids: &[NodeId]| s.doc().unwrap().doc.bounds_of(ids, false).unwrap();
    let c = Point::new(200.0, 200.0);
    let frame = OrientedBox { angle: 45.0, rect: Rect::ZERO };
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "basis": "box"})).unwrap();
    let b = selection_box(&s);
    assert!(near(b.angle, 45.0) && near(angle(&s, a), 45.0), "{b:?}");
    assert!(near(b.rect.width(), 200.0) && near(b.rect.height(), 50.0), "{b:?}");
    assert!(b.center().distance(c) < 1e-6, "{b:?}");
    let want = Affine::translate(c.to_vec2()) * frame.conjugate(Affine::scale_non_uniform(2.0, 1.0)) * Affine::translate(-c.to_vec2());
    let Some(LastTransform::Matrix(m, _)) = s.doc().unwrap().last_transform.clone() else { panic!("no transform to repeat") };
    assert!(same_matrix(m, want), "{m:?}");
    // The recorded step names its basis, so a replay acts in the same frame.
    let steps = s.journal_for_action(0);
    assert!(steps.iter().any(|(id, p)| id == "object.scale" && p["basis"] == "box"), "{steps:?}");

    // Reflected across the box's vertical axis through its left side: the box keeps its angle and
    // size, and its centre moves a width to the left along the box.
    let left = b.reference_point(3);
    s.execute("object.reflect", &json!({"axis": "vertical", "origin": [left.x, left.y], "basis": "box"})).unwrap();
    let r = selection_box(&s);
    let moved = c + (frame.to_doc() * Point::new(-200.0, 0.0)).to_vec2();
    assert!(near(r.angle, 45.0) && near(r.rect.width(), 200.0) && near(r.rect.height(), 50.0), "{r:?}");
    assert!(r.center().distance(moved) < 1e-6, "{r:?}");
    // Across its horizontal axis through its centre: the box stays where it is.
    s.execute("object.reflect", &json!({"axis": "horizontal", "basis": "box"})).unwrap();
    assert!(selection_box(&s).center().distance(moved) < 1e-6 && near(angle(&s, a), 45.0));

    // Unknown bases are errors and change nothing.
    let n = undo_len(&s);
    assert!(s.execute("object.scale", &json!({"sx": 50, "basis": "turned"})).is_err());
    assert!(s.execute("object.reflect", &json!({"axis": "vertical", "basis": 1})).is_err());
    assert!(s.execute("object.reflect", &json!({"axis": 30, "basis": "turned"})).is_err());
    assert_eq!(undo_len(&s), n);

    // On the page's axes, the box no longer stands at 45°.
    s.execute("object.scale", &json!({"sx": 50, "sy": 100, "basis": "page"})).unwrap();
    assert!(!near(angle(&s, a), 45.0));
    // Transform Again repeats the page matrix after Reset Bounding Box too.
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "basis": "box"})).unwrap();
    let Some(LastTransform::Matrix(m, _)) = s.doc().unwrap().last_transform.clone() else { panic!("no transform to repeat") };
    s.execute("object.resetBoundingBox", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().clone();
    s.execute("object.transformAgain", &json!({})).unwrap();
    let mut want = before;
    want.transform(m, false);
    let (got, want) = (page(&s, &[a]), want.geometric_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap());
    assert!([got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].iter().all(|d| d.abs() < 1e-6), "{got:?} {want:?}");
}

/// Without `basis`, Scale and a named Reflect of a turned object act along the page's axes, run or
/// replayed, and the journal entry says so. A saved step that names the box still replays along the
/// turned box.
#[test]
fn scale_and_reflect_follow_the_page_unless_a_step_names_the_box() {
    // The turned rectangle after `run` runs on it: its page bounds and its box's angle.
    let after = |run: &dyn Fn(&mut Session)| {
        let mut s = session();
        let a = turned_rect(&mut s);
        run(&mut s);
        let st = (s.doc().unwrap().doc.bounds_of(&[a], false).unwrap(), angle(&s, a));
        (st, s.journal.last().unwrap().clone())
    };
    let same = |(r, a): (Rect, f64), (q, b): (Rect, f64)| [r.x0 - q.x0, r.y0 - q.y0, r.x1 - q.x1, r.y1 - q.y1, a - b].iter().all(|d| d.abs() < 1e-6);
    // The 100 × 50 pt rectangle turned by 45° about (200, 200) is 75√2 pt wide and tall on the page.
    let half = 37.5 * 2f64.sqrt();
    let page_box = |w: f64| Rect::new(200.0 - w, 200.0 - half, 200.0 + w, 200.0 + half);
    for (id, p, want) in [
        // Twice as wide on the page, the box's x axis runs along (2, 1).
        ("object.scale", json!({"sx": 200, "sy": 100}), (page_box(2.0 * half), 0.5f64.atan().to_degrees())),
        // Mirrored left to right the square bounds stay, and the box turns the other way.
        ("object.reflect", json!({"axis": "vertical"}), (page_box(half), -45.0)),
    ] {
        let (run, (_, noted)) = after(&|s| {
            s.execute(id, &p).unwrap();
        });
        assert!(same(run, want), "{id}: {run:?} {want:?}");
        assert_eq!(noted["basis"], "page", "{id}");
        let (replayed, (_, noted)) = after(&|s| {
            s.replay(id, &p).unwrap();
        });
        assert!(same(replayed, want), "{id} replayed: {replayed:?} {want:?}");
        assert_eq!(noted["basis"], "page", "{id} replayed");

        let mut in_box = p.clone();
        in_box["basis"] = json!("box");
        let (boxed, (_, noted)) = after(&|s| {
            s.replay(id, &in_box).unwrap();
        });
        assert!(near(boxed.1, 45.0), "{id} along the box: {boxed:?}");
        assert_eq!(noted["basis"], "box", "{id} along the box");
    }
}

/// Along the page's axes and without `origin`, Scale and Reflect act about the center of the page
/// bounds, which is not the center of the turned box when the art fills that box unevenly: a flip
/// leaves the page bounds where they are, at a named axis and at an angle. Along the box they act
/// about the center of the box.
#[test]
fn page_scales_and_flips_of_a_turned_triangle_keep_the_center_of_its_page_bounds() {
    let turned = || {
        let mut s = session();
        let a = id_of(&s.execute("path.create", &json!({"d": "M0 0 L100 0 L0 50 Z"})).unwrap());
        sel(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": 45})).unwrap();
        (s, a)
    };
    let page = |s: &Session, a: NodeId| s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    for p in [json!({"axis": "vertical"}), json!({"axis": "horizontal"}), json!({"axis": 90})] {
        let (mut s, a) = turned();
        let before = page(&s, a);
        assert!(!near(before.center().x, selection_box(&s).center().x), "the two centers differ: {before:?}");
        s.execute("object.reflect", &p).unwrap();
        assert!(near_rect(page(&s, a), before), "{p}: {before:?} became {:?}", page(&s, a));
        // -45° and 135° are the same box.
        assert!(near_deg(2.0 * angle(&s, a), -90.0), "{p}: the box stands at {}", angle(&s, a));
    }
    let (mut s, a) = turned();
    let before = page(&s, a);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let wide = page(&s, a);
    assert!(near(wide.width(), 2.0 * before.width()) && wide.center().distance(before.center()) < 1e-6, "{before:?} became {wide:?}");

    let (mut s, _) = turned();
    let center = selection_box(&s).center();
    s.execute("object.reflect", &json!({"axis": "vertical", "basis": "box"})).unwrap();
    assert!(selection_box(&s).center().distance(center) < 1e-6);
}

/// A step recorded now notes `pivot: "page"` and replays about the center of the page bounds. A step
/// saved before `pivot` replays about the center of the turned box, as it did when it was recorded.
#[test]
fn a_saved_scale_or_flip_without_a_pivot_replays_about_the_center_of_the_box() {
    // The turned triangle's page bounds after `run` runs on it, with the step it left in the journal.
    let after = |run: &dyn Fn(&mut Session)| {
        let mut s = session();
        let a = id_of(&s.execute("path.create", &json!({"d": "M0 0 L100 0 L0 50 Z"})).unwrap());
        sel(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": 45})).unwrap();
        run(&mut s);
        (s.doc().unwrap().doc.bounds_of(&[a], false).unwrap(), s.journal.last().unwrap().1.clone())
    };
    for (id, old) in [
        ("object.reflect", json!({"axis": 90})),
        ("object.reflect", json!({"axis": "vertical", "basis": "page"})),
        ("object.scale", json!({"sx": 200, "sy": 100, "basis": "page"})),
    ] {
        let (now, noted) = after(&|s| {
            s.execute(id, &old).unwrap();
        });
        assert_eq!(noted["pivot"], "page", "{id} {old}");
        let (replayed, _) = after(&|s| {
            s.replay(id, &noted).unwrap();
        });
        assert!(near_rect(replayed, now), "{id} {noted}: {replayed:?} is not {now:?}");

        let mut about_box = old.clone();
        about_box["pivot"] = json!("box");
        let (boxed, _) = after(&|s| {
            s.execute(id, &about_box).unwrap();
        });
        assert!(!near_rect(boxed, now), "{id} {old}: the two centers give one result");
        let (saved, _) = after(&|s| {
            s.replay(id, &old).unwrap();
        });
        assert!(near_rect(saved, boxed), "{id} {old}: {saved:?} is not {boxed:?}");
    }
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    for (id, p) in [
        ("object.scale", json!({"sx": 50, "pivot": "middle"})),
        ("object.reflect", json!({"axis": 90, "pivot": 1})),
        ("object.scale", json!({"sx": 50, "origin": [0, 0], "pivot": "middle"})),
    ] {
        assert!(s.execute(id, &p).is_err(), "{id} {p}");
    }
    // An origin takes the place of either center, and the journal adds no pivot to a step with one.
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0], "pivot": "box"})).unwrap();
    assert!(near_rect(s.doc().unwrap().doc.bounds_of(&[a], false).unwrap(), Rect::new(0.0, 0.0, 20.0, 20.0)));
    s.execute("object.scale", &json!({"sx": 50, "origin": [0, 0]})).unwrap();
    assert!(s.journal.last().unwrap().1.get("pivot").is_none(), "{:?}", s.journal.last());
}

/// A ruler guide selected with a turned object counts toward the center of a flip, together with the
/// object's bounds square to the page: about it, the object ends where the guide was.
#[test]
fn a_page_flip_with_a_guide_selected_acts_about_the_center_of_both() {
    let mut s = session();
    let a = id_of(&s.execute("path.create", &json!({"d": "M200 200 L300 200 L200 250 Z"})).unwrap());
    sel(&mut s, &[a]);
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    sel(&mut s, &[a]);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    let page = |s: &Session| s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let before = page(&s);
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    let want = Rect::new(100.0, before.y0, 100.0 + before.width(), before.y1);
    assert!(near_rect(page(&s), want), "{before:?} became {:?}, not {want:?}", page(&s));
}

/// Once Reset Bounding Box squares the box, and for objects standing at different angles, Scale with
/// `basis: "box"` acts along the page's axes.
#[test]
fn scale_follows_the_page_after_a_reset_and_for_mixed_angles() {
    let mut s = session();
    let a = turned_rect(&mut s);
    s.execute("object.resetBoundingBox", &json!({})).unwrap();
    let page = |s: &Session, ids: &[NodeId]| s.doc().unwrap().doc.bounds_of(ids, false).unwrap();
    let w = page(&s, &[a]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "basis": "box"})).unwrap();
    let r = page(&s, &[a]);
    assert!(near(r.width(), 2.0 * w.width()) && near(r.height(), w.height()), "{w:?} {r:?}");
    assert_eq!(angle(&s, a), 0.0);
    // A turned rectangle with an upright one: the box is square to the page.
    let b = turned_rect(&mut s);
    let u = rect(&mut s, 400.0, 100.0, 50.0, 50.0);
    sel(&mut s, &[b, u]);
    let w = page(&s, &[b, u]);
    s.execute("object.scale", &json!({"sx": 100, "sy": 200, "basis": "box"})).unwrap();
    let r = page(&s, &[b, u]);
    assert!(near(r.width(), w.width()) && near(r.height(), 2.0 * w.height()), "{w:?} {r:?}");
}

/// With anchors selected, Scale and a named Reflect with `basis: "box"` move the anchors along the
/// page's axes, but with Transform Objects off they move the whole objects' pattern tiles, along the
/// turned box.
#[test]
fn pattern_only_transforms_of_selected_anchors_follow_the_turned_box() {
    let c = Point::new(200.0, 200.0);
    let frame = OrientedBox { angle: 45.0, rect: Rect::ZERO };
    let about = |m: Affine| Affine::translate(c.to_vec2()) * m * Affine::translate(-c.to_vec2());
    let last = |s: &Session| match s.doc().unwrap().last_transform.clone() {
        Some(LastTransform::Matrix(m, _)) => m,
        other => panic!("no matrix to repeat: {other:?}"),
    };
    let scale = Affine::scale_non_uniform(2.0, 1.0);
    let flip = Affine::scale_non_uniform(-1.0, 1.0);
    for (cmd, p, m) in [("object.scale", json!({"sx": 200, "sy": 100}), scale), ("object.reflect", json!({"axis": "vertical"}), flip)] {
        for objects in [false, true] {
            let mut s = session();
            let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
            s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Tile", "edit": false})).unwrap();
            let a = turned_rect(&mut s);
            s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Tile"})).unwrap();
            let tiles = |s: &Session| match s.doc().unwrap().doc.node(a).unwrap().appearance.fill_paint() {
                vectorcraft_color::Paint::Pattern { xf, .. } => xf,
                other => panic!("expected a pattern fill: {other:?}"),
            };
            let (before, was) = (anchors(&s, a), tiles(&s));
            s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
            let mut p = p.clone();
            p["origin"] = json!([c.x, c.y]);
            p["basis"] = json!("box");
            p["objects"] = json!(objects);
            p["patterns"] = json!(true);
            s.execute(cmd, &p).unwrap();
            let want = if objects { about(m) } else { about(frame.conjugate(m)) };
            assert!(same_matrix(last(&s), want), "{cmd} objects {objects}: {:?}", last(&s));
            if !objects {
                assert_eq!(anchors(&s, a), before, "{cmd}: the art stays");
                assert!(same_matrix(tiles(&s), want * was), "{cmd}: the tiles {:?}", tiles(&s));
            }
        }
    }
}

/// With an anchor selected and Transform Objects off, Scale and Reflect move the whole object's pattern
/// tiles about the center that `pivot` names, or `basis` without it, and the journal entry names that
/// center. A saved step without `pivot` replays about the selected anchor, as it did when it was recorded.
#[test]
fn pattern_only_transforms_of_selected_anchors_act_about_the_named_center() {
    // A turned triangle, whose page bounds and turned box have different centers, with one of its
    // anchors selected; the two centers and the anchor.
    let turned = || {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Tile", "edit": false})).unwrap();
        let a = id_of(&s.execute("path.create", &json!({"d": "M0 0 L100 0 L0 50 Z"})).unwrap());
        sel(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": 45})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Tile"})).unwrap();
        let page = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap().center();
        let boxed = selection_box(&s).center();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
        let anchor = anchors(&s, a)[0];
        (s, a, page, boxed, anchor)
    };
    // How far the last transform moves `q`: 0 for the center it acts about.
    let moves = |s: &Session, q: Point| match s.doc().unwrap().last_transform.clone() {
        Some(LastTransform::Matrix(m, _)) => (m * q).distance(q),
        other => panic!("no matrix to repeat: {other:?}"),
    };
    for (cmd, p) in [
        ("object.scale", json!({"sx": 200, "sy": 50, "objects": false, "patterns": true})),
        ("object.reflect", json!({"axis": "vertical", "objects": false, "patterns": true})),
    ] {
        for (named, want) in [
            (json!({"pivot": "page"}), "page"),
            (json!({"pivot": "box"}), "box"),
            (json!({}), "page"),
            (json!({"basis": "box"}), "box"),
            (json!({"pivot": "page", "drawn": true}), "page"),
        ] {
            let mut p = p.clone();
            p.as_object_mut().unwrap().extend(named.as_object().unwrap().clone());
            let (mut s, a, page, boxed, anchor) = turned();
            let before = anchors(&s, a);
            s.execute(cmd, &p).unwrap();
            assert_eq!(anchors(&s, a), before, "{cmd} {named}: the art stays");
            let (center, other) = if want == "page" { (page, boxed) } else { (boxed, page) };
            assert!(moves(&s, center) < 1e-6, "{cmd} {named}: the {want} center moves by {}", moves(&s, center));
            assert!(moves(&s, other) > 1.0 && moves(&s, anchor) > 1.0, "{cmd} {named}: about another center");
            let noted = s.journal.last().unwrap().1.clone();
            assert_eq!(noted["pivot"], want, "{cmd} {named}");
            let (mut s, ..) = turned();
            s.replay(cmd, &noted).unwrap();
            assert!(moves(&s, center) < 1e-6, "{cmd} {named}: replayed about another center");
        }
        let (mut s, _, page, _, anchor) = turned();
        s.replay(cmd, &p).unwrap();
        assert!(moves(&s, anchor) < 1e-6 && moves(&s, page) > 1.0, "{cmd}: a saved step acts about the anchor");
        assert!(s.journal.last().unwrap().1.get("pivot").is_none(), "{cmd}: {:?}", s.journal.last());
    }
}

#[test]
fn groups_type_and_multiple_selections_keep_their_angle() {
    let mut s = session();
    // Objects turned together share the box.
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 20})).unwrap();
    assert!(near(selection_box(&s).angle, 20.0) && near(angle(&s, a), 20.0) && near(angle(&s, b), 20.0));
    // Mixed angles: the box is square to the page.
    let c = rect(&mut s, 100.0, 300.0, 50.0, 50.0);
    sel(&mut s, &[a, c]);
    assert_eq!(selection_box(&s).angle, 0.0);
    // A group turns as one; its members keep their own angles inside it.
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(selection_box(&s).angle, 0.0);
    s.execute("object.rotate", &json!({"angle": 30, "absolute": true})).unwrap();
    assert!(near(angle(&s, g), 30.0) && near(angle(&s, a), 50.0) && near(angle(&s, c), 30.0));
    s.execute("object.ungroup", &json!({})).unwrap();
    sel(&mut s, &[c]);
    let cb = selection_box(&s);
    assert!(near(cb.angle, 30.0) && near(cb.rect.width(), 50.0) && near(cb.rect.height(), 50.0), "{cb:?}");
    // Type keeps its angle too.
    let t = id_of(&s.execute("text.create", &json!({"x": 50, "y": 500, "text": "Turn"})).unwrap());
    sel(&mut s, &[t]);
    let before = selection_box(&s).rect;
    s.execute("object.rotate", &json!({"angle": 60, "absolute": true})).unwrap();
    let tb = selection_box(&s);
    assert!(near(tb.angle, 60.0), "{tb:?}");
    assert!(near(tb.rect.width(), before.width()) && near(tb.rect.height(), before.height()), "{tb:?} vs {before:?}");
}

#[test]
fn native_files_keep_the_angle() {
    let mut s = session();
    let plain = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let a = turned_rect(&mut s);
    let data = s.execute("document.save", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let text = String::from_utf8(vectorcraft_format::base64_decode(&data).unwrap()).unwrap();
    // Only turned objects write it.
    assert_eq!(text.matches("bbox_angle").count(), 1);
    s.execute("document.open", &json!({"name": "turned.vectorcraft", "dataBase64": data})).unwrap();
    assert!(near(angle(&s, a), 45.0));
    assert_eq!(angle(&s, plain), 0.0);
    sel(&mut s, &[a]);
    assert!(near(selection_box(&s).rect.width(), 100.0));
}

#[test]
fn rotated_box_rect_matches_page_bounds_when_upright() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    sel(&mut s, &[a]);
    assert_eq!(selection_box(&s), OrientedBox::aligned(Rect::new(10.0, 20.0, 40.0, 60.0)));
}

/// The Selection tool says when a drag moves, scales or rotates the selection (the canvas hides the
/// bounding box meanwhile, #712), and not on a press that hasn't moved or a marquee.
#[test]
fn the_selection_tool_reports_a_transforming_drag() {
    let mut s = session();
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let ev = |kind, x: f64, y: f64| PointerEvent::new(kind, x, y).with_mods(Mods::default());
    s.pointer(&ev(PointerKind::Down, 150.0, 125.0), v).unwrap();
    assert!(!s.tool_transforming(), "a press that hasn't moved");
    s.pointer(&ev(PointerKind::Drag, 190.0, 160.0), v).unwrap();
    assert!(s.tool_transforming(), "moving");
    s.pointer(&ev(PointerKind::Up, 190.0, 160.0), v).unwrap();
    assert!(!s.tool_transforming());
    // A marquee on empty canvas isn't a transform.
    s.pointer(&ev(PointerKind::Down, 500.0, 400.0), v).unwrap();
    s.pointer(&ev(PointerKind::Drag, 550.0, 450.0), v).unwrap();
    assert!(s.tool_busy() && !s.tool_transforming());
    s.pointer(&ev(PointerKind::Up, 550.0, 450.0), v).unwrap();
}

/// A shape being drawn has no preview applied after a step that failed (with Real-time Drawing on,
/// also when the failed command left a document other than the interaction's snapshot), and with
/// Real-time Drawing off, where the document stays at the snapshot. A successful step with Real-time
/// Drawing on applies it.
#[test]
fn a_shape_being_drawn_reports_whether_a_preview_is_applied() {
    for real_time in [true, false] {
        let what = format!("real time {real_time}");
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        let v = ViewInfo::default();
        s.select_tool("rectangle", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 160.0, 140.0), v).unwrap();
        assert_eq!(s.interaction_unapplied(), !real_time, "{what}: after a step that succeeded");
        assert!(s.preview("shape.rectangle", &json!({"x": "left"})).is_err(), "{what}: the preview fails");
        assert!(s.interaction_unapplied(), "{what}: after a step that failed");
        if real_time {
            // A failed command that copied the document on write leaves another document than the
            // snapshot; no preview is applied all the same.
            let st = s.doc_mut().unwrap();
            st.doc = std::sync::Arc::new((*st.doc).clone());
            assert!(s.interaction_unapplied(), "{what}: a failed step with a copied document");
        }
        s.pointer(&PointerEvent::new(PointerKind::Drag, 180.0, 150.0), v).unwrap();
        assert_eq!(s.interaction_unapplied(), !real_time, "{what}: the next step succeeded");
        s.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 150.0), v).unwrap();
        assert!(!s.interaction_unapplied(), "{what}: no interaction after the release");
    }
}

/// #11385: `object.rotate` with no origin turns a single live triangle about the point it was drawn
/// about, so its centre point (Attributes panel › Show Center) stays put through the turn. An
/// `origin` still names the point to turn about.
#[test]
fn rotating_a_live_triangle_keeps_its_centre_point_in_place() {
    let mut s = session();
    let id = id_of(&s.execute("shape.polygon", &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 3})).unwrap());
    sel(&mut s, &[id]);
    let centre = |s: &Session| {
        let st = s.doc().unwrap();
        st.doc.node(id).unwrap().center_point_with(&st.doc.symbol_boxes()).unwrap()
    };
    let drawn_about = Point::new(300.0, 200.0);
    assert!(centre(&s).distance(drawn_about) < 1e-9, "{:?}", centre(&s));
    s.execute("object.rotate", &json!({"angle": 37})).unwrap();
    assert!(centre(&s).distance(drawn_about) < 1e-9, "after 37°: {:?}", centre(&s));
    // The journal names the pivot, so a replay turns about the same point.
    let (cmd, recorded) = s.journal.last().unwrap().clone();
    assert_eq!(recorded["pivot"], "shape");
    s.replay(&cmd, &recorded).unwrap();
    assert!(centre(&s).distance(drawn_about) < 1e-9, "a replay of it: {:?}", centre(&s));
    s.execute("object.rotate", &json!({"angle": 90, "origin": [0, 0]})).unwrap();
    assert!(centre(&s).distance(Point::new(200.0, -300.0)) < 1e-9, "about the origin given: {:?}", centre(&s));
    assert!(s.execute("object.rotate", &json!({"angle": 10, "pivot": "middle"})).is_err(), "an unknown pivot");
}

/// #11385: a rotation recorded on a selection that has no shape center (two objects) still notes
/// `pivot: "shape"`, so the step played later on a single live triangle turns it about its center
/// point and not about its box. With an `origin` given, no pivot is noted.
#[test]
fn a_rotate_recorded_on_two_objects_plays_on_a_live_triangle_about_its_centre() {
    let mut s = session();
    let a = id_of(&s.execute("shape.polygon", &json!({"cx": 100, "cy": 100, "radius": 40, "sides": 3})).unwrap());
    let b = id_of(&s.execute("shape.polygon", &json!({"cx": 300, "cy": 100, "radius": 40, "sides": 3})).unwrap());
    sel(&mut s, &[a, b]);
    s.execute("object.rotate", &json!({"angle": 37})).unwrap();
    let (cmd, recorded) = s.journal.last().unwrap().clone();
    assert_eq!(recorded["pivot"], "shape", "{recorded}");
    let t = id_of(&s.execute("shape.polygon", &json!({"cx": 300, "cy": 400, "radius": 60, "sides": 3})).unwrap());
    sel(&mut s, &[t]);
    s.replay(&cmd, &recorded).unwrap();
    let centre = s.doc().unwrap().doc.node(t).unwrap().live_shape().unwrap().center().unwrap();
    assert!(centre.distance(Point::new(300.0, 400.0)) < 1e-9, "{centre:?}");
    s.execute("object.rotate", &json!({"angle": 10, "origin": [0, 0]})).unwrap();
    assert!(s.journal.last().unwrap().1.get("pivot").is_none(), "{:?}", s.journal.last());
}

/// A malformed `origin` is an error for Rotate, Scale, Reflect and Shear and changes nothing; it is
/// not read as an omitted one. A null `origin` gives the default point.
#[test]
fn a_malformed_origin_is_an_error() {
    let mut s = session();
    let id = id_of(&s.execute("shape.polygon", &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 3})).unwrap());
    sel(&mut s, &[id]);
    let before = s.doc().unwrap().doc.clone();
    for (cmd, mut p) in [
        ("object.rotate", json!({"angle": 30})),
        ("object.scale", json!({"sx": 50})),
        ("object.reflect", json!({"axis": "vertical"})),
        ("object.shear", json!({"angle": 20})),
    ] {
        for origin in [json!([0]), json!([10, 20, 30]), json!("centre"), json!({"x": 0, "y": 0})] {
            p["origin"] = origin;
            assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
        }
    }
    s.execute("object.rotate", &json!({"angle": 30, "origin": null})).unwrap();
    let centre = s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap().center().unwrap();
    assert!(centre.distance(Point::new(300.0, 200.0)) < 1e-9, "a null origin: {centre:?}");
}

/// #11385: `pivot: "box"`, and a saved `object.rotate` step without `pivot` (recorded before it),
/// turn a live triangle about its bounding box's center, as before.
#[test]
fn a_box_pivot_and_an_old_saved_rotate_turn_a_live_triangle_about_its_box() {
    let turned = |run: &dyn Fn(&mut Session)| {
        let mut s = session();
        let id = id_of(&s.execute("shape.polygon", &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 3})).unwrap());
        sel(&mut s, &[id]);
        run(&mut s);
        s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap().center().unwrap()
    };
    // The box's center is (300, 185); turning 90° counter-clockwise about it takes (300, 200) to
    // (315, 185).
    let about_box = Point::new(315.0, 185.0);
    let boxed = turned(&|s| {
        s.execute("object.rotate", &json!({"angle": 90, "pivot": "box"})).unwrap();
    });
    assert!(boxed.distance(about_box) < 1e-9, "{boxed:?}");
    let replayed = turned(&|s| {
        s.replay("object.rotate", &json!({"angle": 90})).unwrap();
    });
    assert!(replayed.distance(about_box) < 1e-9, "{replayed:?}");
}

/// General › Keep Bounding Box Square to the Page.
fn keep_square(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "boundingBoxStaysSquare", "value": on})).unwrap();
}

/// With Keep Bounding Box Square to the Page on, the shown box of turned objects is their bounds on
/// the page, and turning it off shows the turned box again: the objects keep the angle, and the
/// preference makes no undo step.
#[test]
fn a_box_kept_square_shows_the_page_bounds_and_the_objects_keep_their_angle() {
    let pair = |s: &mut Session| [rect(s, 100.0, 100.0, 100.0, 50.0), rect(s, 300.0, 200.0, 60.0, 90.0)];
    let one = {
        let mut s = session();
        turned_rect(&mut s);
        s
    };
    let several = {
        let mut s = session();
        let ids = pair(&mut s);
        sel(&mut s, &ids);
        s.execute("object.rotate", &json!({"angle": 20})).unwrap();
        s
    };
    let group = {
        let mut s = session();
        let ids = pair(&mut s);
        sel(&mut s, &ids);
        s.execute("object.group", &json!({})).unwrap();
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        s
    };
    let area_type = {
        let mut s = session();
        let area = json!({"width": 80, "height": 200});
        let id = id_of(&s.execute("text.create", &json!({"x": 100, "y": 100, "size": 12, "area": area, "text": "Turn"})).unwrap());
        sel(&mut s, &[id]);
        s.execute("object.rotate", &json!({"angle": 25})).unwrap();
        s
    };
    for (what, mut s) in [
        ("one object", one),
        ("several objects", several),
        ("a group", group),
        ("area type", area_type),
        ("a symbol instance", turned_instance(0.0).0),
    ] {
        let ids = s.doc().unwrap().selection.objects.clone();
        let (turned, n) = (s.shown_box(&ids).unwrap(), undo_len(&s));
        assert!(turned.angle > 15.0, "{what}: {turned:?}");
        let doc = s.doc().unwrap().doc.clone();
        keep_square(&mut s, true);
        let square = s.shown_box(&ids).unwrap();
        assert!(square.angle == 0.0 && near_rect(square.rect, page_bounds(&s)), "{what}: {square:?}");
        assert!(s.doc().unwrap().doc == doc && undo_len(&s) == n, "{what}: the document does not change");
        assert_eq!(s.transform_box(&ids), Some(turned), "{what}: commands along the box find it where it was");
        keep_square(&mut s, false);
        assert_eq!(s.shown_box(&ids), Some(turned), "{what}");
    }
}

/// With the bounding box kept square to the page, the side handle of the Selection and Free Transform
/// tools sits on the bounds square to the page and changes their width alone.
#[test]
fn the_handles_of_a_box_kept_square_scale_along_the_page() {
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    for (tool, preview_bounds) in [("selection", false), ("selection", true), ("freeTransform", false)] {
        let mut s = session();
        turned_rect(&mut s);
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview_bounds})).unwrap();
        keep_square(&mut s, true);
        let ids = s.doc().unwrap().selection.objects.clone();
        let (b, n) = (s.shown_box(&ids).unwrap().rect, undo_len(&s));
        s.select_tool(tool, v).unwrap();
        let (from, to) = (Point::new(b.x1, b.center().y), Point::new(b.x1 + 50.0, b.center().y));
        for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
        assert_eq!(undo_len(&s), n + 1, "{tool}, preview bounds {preview_bounds}");
        let got = s.shown_box(&ids).unwrap();
        let near_side = |a: f64, b: f64| (a - b).abs() < 0.01;
        let same =
            near_side(got.rect.x0, b.x0) && near_side(got.rect.x1, b.x1 + 50.0) && near_side(got.rect.y0, b.y0) && near_side(got.rect.y1, b.y1);
        assert!(got.angle == 0.0 && same, "{tool}, preview bounds {preview_bounds}: {b:?} became {got:?}");
    }
}

/// A handle drag of a box kept square to the page scales along the page at every step. The first
/// step here turns the rectangle's own box and leaves the type area's, so the two no longer share an
/// angle; a drag through several steps ends as one that goes straight to its last point.
#[test]
fn a_handle_drag_of_a_box_kept_square_scales_along_the_page_at_every_step() {
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    let dragged = |steps: &[f64]| {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
        let area = json!({"width": 80, "height": 60});
        let text = id_of(&s.execute("text.create", &json!({"x": 260, "y": 100, "size": 12, "area": area, "text": "Turn"})).unwrap());
        sel(&mut s, &[a, text]);
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        for (key, value) in [("usePreviewBounds", true), ("realTimeDrawing", true)] {
            s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
        }
        keep_square(&mut s, true);
        let b = s.shown_box(&[a, text]).unwrap().rect;
        s.select_tool("selection", v).unwrap();
        let at = |dx: f64| Point::new(b.x1 + dx, b.center().y);
        s.pointer(&PointerEvent::new(PointerKind::Down, at(0.0).x, at(0.0).y), v).unwrap();
        for (i, dx) in steps.iter().enumerate() {
            s.pointer(&PointerEvent::new(PointerKind::Drag, at(*dx).x, at(*dx).y), v).unwrap();
            if i == 0 {
                assert!((angle(&s, a) - angle(&s, text)).abs() > 1.0, "the first step sets the two boxes at different angles");
            }
        }
        let end = at(*steps.last().unwrap());
        s.pointer(&PointerEvent::new(PointerKind::Up, end.x, end.y), v).unwrap();
        anchors(&s, a)
    };
    let (straight, stepped) = (dragged(&[60.0]), dragged(&[20.0, 40.0, 60.0]));
    for (a, b) in straight.iter().zip(&stepped) {
        assert!(a.distance(*b) < 1e-6, "{straight:?} in one step, {stepped:?} in three");
    }
}

/// With the bounding box turned, a Scale tool drag and a Reflect tool drag with Shift change the art as
/// `object.scale` and `object.reflect` do: along the page's axes, about the center of the page bounds,
/// which is not the center of a triangle's turned box. Each drag is one undo step.
#[test]
fn scale_and_reflect_drags_of_a_turned_triangle_match_the_commands() {
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    let turned = || {
        let mut s = session();
        let a = id_of(&s.execute("path.create", &json!({"d": "M200 200 L300 200 L200 250 Z"})).unwrap());
        sel(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        (s, a)
    };
    // Each drag from and to a place beside the center of the page bounds, and the command it matches.
    let cases = [
        ("scale", (60.0, 40.0), (120.0, 40.0), false, "object.scale", json!({"sx": 200, "sy": 100})),
        ("reflect", (40.0, 60.0), (5.0, 60.0), true, "object.reflect", json!({"axis": "vertical"})),
    ];
    for (tool, from, to, shift, command, params) in cases {
        let (mut s, a) = turned();
        let (center, before) = (page_bounds(&s).center(), anchors(&s, a));
        assert!((center.x - selection_box(&s).center().x).abs() > 1.0, "the two centers differ across the page");
        s.select_tool(tool, v).unwrap();
        let n = undo_len(&s);
        for (kind, (x, y)) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            let ev = PointerEvent::new(kind, center.x + x, center.y + y).with_mods(Mods { shift, ..Mods::default() });
            s.pointer(&ev, v).unwrap();
        }
        assert_eq!(undo_len(&s), n + 1, "{tool}");

        let (mut by_command, b) = turned();
        by_command.execute(command, &params).unwrap();
        let (got, want) = (anchors(&s, a), anchors(&by_command, b));
        assert_ne!(got, before, "{tool} moved nothing");
        assert_eq!(got.len(), want.len(), "{tool}");
        for (p, q) in got.iter().zip(&want) {
            assert!(p.distance(*q) < 1e-6, "{tool}: {got:?} is not {want:?}");
        }
        // Angles half a turn apart are the same box.
        assert!(
            near_deg(2.0 * angle(&s, a), 2.0 * angle(&by_command, b)),
            "{tool}: the box stands at {}, not {}",
            angle(&s, a),
            angle(&by_command, b)
        );
    }
}

/// With the bounding box kept square to the page, the Scale and Shear tools act along the page's axes
/// about the center of the page bounds.
#[test]
fn the_transform_tools_follow_a_box_kept_square() {
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    let c = Point::new(200.0, 200.0);
    let half = 75.0 * std::f64::consts::FRAC_1_SQRT_2;
    let side = Point::new(200.0 + half, 200.0);
    let slope = 20.0 / half;
    // Each drag with Shift up, and where it takes a corner that lies (x, y) from the center.
    type Moved = fn(f64, f64, f64) -> (f64, f64);
    let cases: [(&str, Point, Point, Moved); 2] = [
        ("scale", Point::new(260.0, 260.0), Point::new(290.0, 260.0), |x, y, _| (1.5 * x, y)),
        ("shear", side, Point::new(side.x, side.y + 20.0), |x, y, slope| (x, y + slope * x)),
    ];
    for (tool, from, to, moved) in cases {
        let mut s = session();
        let a = turned_rect(&mut s);
        keep_square(&mut s, true);
        let before = anchors(&s, a);
        s.select_tool(tool, v).unwrap();
        for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
        for (was, now) in before.iter().zip(anchors(&s, a)) {
            let (x, y) = moved(was.x - c.x, was.y - c.y, slope);
            let want = Point::new(c.x + x, c.y + y);
            assert!(now.distance(want) < 1e-6, "{tool}: {was:?} went to {now:?}, not {want:?}");
        }
    }
}

/// With the box kept square to the page and Real-time Drawing off, a Free Transform rotation draws the box
/// that the selection has after the release.
#[test]
fn a_deferred_free_transform_rotation_draws_the_committed_page_bounds() {
    use craft_geom::Shape;
    use vectorcraft_tools::{Overlay, xform::BLUE};

    let mut s = session();
    let a = turned_rect(&mut s);
    keep_square(&mut s, true);
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    let b = page_bounds(&s);
    let from = Point::new(b.x1 + 8.0, b.y1 + 8.0);
    let to = Point::new(b.center().x, from.y);
    let ev = |kind, p: Point| PointerEvent::new(kind, p.x, p.y).with_mods(Mods { shift: true, ..Mods::default() });
    s.pointer(&ev(PointerKind::Down, from), v).unwrap();
    s.pointer(&ev(PointerKind::Drag, to), v).unwrap();
    let boxes: Vec<_> = s
        .overlays(v)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Path { path, color: BLUE, dashed: false, .. } => Some(path.bounding_box()),
            _ => None,
        })
        .collect();
    let [shown] = boxes.as_slice() else { panic!("expected one transform box, got {boxes:?}") };
    assert!(near(angle(&s, a), 45.0));
    s.pointer(&ev(PointerKind::Up, to), v).unwrap();
    assert!(near(angle(&s, a), 0.0));
    let committed = page_bounds(&s);
    assert!(
        near(shown.x0, committed.x0) && near(shown.y0, committed.y0) && near(shown.x1, committed.x1) && near(shown.y1, committed.y1),
        "preview {shown:?}, committed {committed:?}"
    );
}

/// `pivot: "page"` turns and shears about the center of the bounds square to the page, which is not
/// that of the turned box of a triangle, and the journal keeps it for a replay. Another pivot is an
/// error.
#[test]
fn a_page_pivot_turns_and_shears_about_the_center_of_the_page_bounds() {
    for (cmd, p) in [("object.rotate", json!({"angle": 180})), ("object.shear", json!({"angle": 30}))] {
        let mut s = session();
        let a = id_of(&s.execute("path.create", &json!({"d": "M100 100 L200 100 L100 150 Z"})).unwrap());
        sel(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": 45})).unwrap();
        let (before, page, boxed) = (anchors(&s, a), page_bounds(&s).center(), selection_box(&s).center());
        assert!(page.distance(boxed) > 1.0, "the two centers differ");
        let about = |c: Point| -> Vec<Point> {
            let turn = if cmd == "object.rotate" {
                Affine::rotate(std::f64::consts::PI)
            } else {
                Affine::new([1.0, 0.0, -30f64.to_radians().tan(), 1.0, 0.0, 0.0])
            };
            before.iter().map(|q| c + (turn * (*q - c).to_point()).to_vec2()).collect()
        };
        let lands = |s: &Session, want: &[Point]| anchors(s, a).iter().zip(want).all(|(q, w)| q.distance(*w) < 1e-6);
        for (pivot, center) in [(None, boxed), (Some("box"), boxed), (Some("page"), page)] {
            let mut p = p.clone();
            if let Some(pivot) = pivot {
                p["pivot"] = json!(pivot);
            }
            s.execute(cmd, &p).unwrap();
            assert!(lands(&s, &about(center)), "{cmd} {pivot:?}: {:?}", anchors(&s, a));
            let (id, recorded) = s.journal.last().cloned().unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            s.replay(&id, &recorded).unwrap();
            assert!(lands(&s, &about(center)), "{cmd} {pivot:?} replayed: {recorded}");
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let n = undo_len(&s);
        let mut bad = p.clone();
        bad["pivot"] = json!("turned");
        assert!(s.execute(cmd, &bad).is_err() && undo_len(&s) == n, "{cmd}");
    }
}

/// `pivot: "page"` leaves a live triangle turning about the center it was drawn about, where its
/// center point is drawn.
#[test]
fn a_page_pivot_turns_a_live_triangle_about_its_center() {
    let mut s = session();
    let id = id_of(&s.execute("shape.polygon", &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 3})).unwrap());
    sel(&mut s, &[id]);
    s.execute("object.rotate", &json!({"angle": 90, "pivot": "page"})).unwrap();
    let center = s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap().center().unwrap();
    assert!(center.distance(Point::new(300.0, 200.0)) < 1e-9, "{center:?}");
    assert_eq!(s.journal.last().unwrap().1["pivot"], json!("page"));
}

/// Commands that act along the box keep to the turned box while the canvas shows it square to the
/// page, so a recorded step does the same with the preference on and off.
#[test]
fn recorded_steps_along_the_box_do_not_depend_on_keeping_it_square() {
    let sized = |square: bool| {
        let mut s = session();
        let a = turned_rect(&mut s);
        keep_square(&mut s, square);
        s.execute("object.scale", &json!({"sx": 200, "sy": 100, "basis": "box"})).unwrap();
        s.execute("object.setBounds", &json!({"width": 300, "reference": 0})).unwrap();
        (anchors(&s, a), angle(&s, a))
    };
    let (off, on) = (sized(false), sized(true));
    assert_eq!(off, on);
    assert!(near(on.1, 45.0), "{}", on.1);
}
