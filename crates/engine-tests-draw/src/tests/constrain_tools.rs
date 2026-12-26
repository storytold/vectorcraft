//! General › Constrain Angle turns the axes the arrow keys, Shift-constrained drags and the
//! Rectangle, Rounded Rectangle and Ellipse tools work along, and General › Corner Radius is the
//! Rounded Rectangle tool's radius (G12, #394, first batch).

use craft_geom::{Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use super::history;
use crate::*;

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn set_pref(s: &mut Session, key: &str, value: Value) {
    s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
}

fn rect(s: &mut Session, x: f64, y: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap())
}

fn centre(s: &Session, id: NodeId) -> Point {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().center()
}

fn gesture(s: &mut Session, mods: Mods, events: &[(PointerKind, f64, f64)]) {
    for (k, x, y) in events {
        s.pointer(&PointerEvent::new(*k, *x, *y).with_mods(mods), ViewInfo { smart_guides: false, ..ViewInfo::default() }).unwrap();
    }
}

/// The live rectangle or ellipse `id`: (width, height, rotation in degrees counter-clockwise on
/// the page, corner radius).
fn live_box(s: &Session, id: NodeId) -> (f64, f64, f64, f64) {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let NodeKind::Path { live: Some(live), .. } = &n.kind else { panic!("a live shape: {:?}", n.kind) };
    let (w, h, xf, r) = match &**live {
        LiveShape::Rectangle { w, h, xf, radii, .. } => (*w, *h, *xf, radii[0]),
        LiveShape::Ellipse { w, h, xf, .. } => (*w, *h, *xf, 0.0),
        other => panic!("a rectangle or ellipse: {other:?}"),
    };
    let [a, b, ..] = xf.as_coeffs();
    (w, h, -b.atan2(a).to_degrees(), r)
}

fn last_id(s: &Session) -> NodeId {
    *s.doc().unwrap().selection.objects.first().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// General › Constrain Angle turns the arrow keys' axes: at 30°, → moves the art 30° up from the
/// horizontal and ↓ 30° round from straight down; ruler guides keep to the page's axes.
#[test]
fn constrain_angle_turns_the_arrow_keys() {
    let mut s = new_doc();
    let id = rect(&mut s, 100.0, 100.0);
    set_pref(&mut s, "keyboardIncrement", json!(10));
    let at = centre(&s, id);
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    assert!(close(centre(&s, id).x - at.x, 10.0) && close(centre(&s, id).y, at.y), "0°: straight right");
    set_pref(&mut s, "constrainAngle", json!(30));
    let at = centre(&s, id);
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    let d = centre(&s, id) - at;
    assert!(close(d.x, 10.0 * 30f64.to_radians().cos()) && close(d.y, -5.0), "→ at 30°: {d:?}");
    let at = centre(&s, id);
    s.execute("object.nudge", &json!({"dx": 0, "dy": 1})).unwrap();
    let d = centre(&s, id) - at;
    assert!(close(d.x, 5.0) && close(d.y, 10.0 * 30f64.to_radians().cos()), "↓ at 30°: {d:?}");
    // Ruler guides: along the page.
    let g = s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap()["index"].as_u64().unwrap();
    s.execute("guide.select", &json!({"indexes": [g]})).unwrap();
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    let pos = s.doc().unwrap().doc.ruler_guides()[g as usize].pos;
    assert!(close(pos, 60.0), "a vertical guide moves 10 right: {pos}");
}

/// General › Constrain Angle holds Shift-drags to the turned axes: a Selection-tool move dragged
/// 2° off the 30° axis lands on it.
#[test]
fn constrain_angle_holds_shift_drags_to_the_turned_axes() {
    use PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let id = rect(&mut s, 100.0, 200.0);
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let shift = Mods { shift: true, ..Mods::default() };
    let drag = |s: &mut Session| {
        let at = centre(s, id);
        let a = 32f64.to_radians();
        let to = at + Vec2::new(a.cos(), -a.sin()) * 100.0;
        gesture(s, shift, &[(Down, at.x, at.y), (Drag, at.x + 20.0, at.y - 5.0), (Drag, to.x, to.y), (Up, to.x, to.y)]);
        let d = centre(s, id) - at;
        s.execute("edit.undo", &json!({})).unwrap();
        -d.y.atan2(d.x).to_degrees()
    };
    let a = drag(&mut s);
    assert!(close(a, 45.0), "0°: 45° steps from the page's axes, {a}");
    set_pref(&mut s, "constrainAngle", json!(30));
    let a = drag(&mut s);
    assert!(close(a, 30.0), "30°: the drag keeps to the turned x axis, {a}");
}

/// General › Constrain Angle: rectangles, rounded rectangles and ellipses are drawn along the
/// turned axes (the drag's width and height measured along them).
#[test]
fn constrain_angle_draws_boxes_along_the_turned_axes() {
    use PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    set_pref(&mut s, "constrainAngle", json!(90));
    for tool in ["rectangle", "ellipse"] {
        // The shape drawn before stays selected, and a press on its box's corner handle would
        // scale it instead of drawing.
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool(tool, ViewInfo::default()).unwrap();
        // 60 right and 20 down on the page: along axes turned 90°, 20 wide and 60 high.
        gesture(&mut s, Mods::default(), &[(Down, 100.0, 100.0), (Drag, 130.0, 110.0), (Drag, 160.0, 120.0), (Up, 160.0, 120.0)]);
        let id = last_id(&s);
        let (w, h, rot, _) = live_box(&s, id);
        assert!(close(w, 20.0) && close(h, 60.0) && close(rot.rem_euclid(360.0), 90.0), "{tool}: {w} × {h} at {rot}°");
        let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        assert!(close(b.x0, 100.0) && close(b.y0, 100.0) && close(b.x1, 160.0) && close(b.y1, 120.0), "{tool}: covers the drag, {b:?}");
    }
    set_pref(&mut s, "constrainAngle", json!(0));
    s.select_tool("rectangle", ViewInfo::default()).unwrap();
    gesture(&mut s, Mods::default(), &[(Down, 100.0, 200.0), (Drag, 130.0, 210.0), (Drag, 160.0, 220.0), (Up, 160.0, 220.0)]);
    let (w, h, rot, _) = live_box(&s, last_id(&s));
    assert!(close(w, 60.0) && close(h, 20.0) && close(rot, 0.0), "0°: along the page, {w} × {h} at {rot}°");
}

/// General › Constrain Angle of a whole turn (±360°) is no turn: the arrow keys move along
/// the page exactly as at 0°, with no floating-point noise.
#[test]
fn constrain_angle_whole_turns_nudge_as_zero() {
    let mut s = new_doc();
    let id = rect(&mut s, 100.0, 100.0);
    set_pref(&mut s, "keyboardIncrement", json!(10));
    let moved = |s: &mut Session, dx: i32, dy: i32| {
        let at = centre(s, id);
        s.execute("object.nudge", &json!({"dx": dx, "dy": dy})).unwrap();
        centre(s, id) - at
    };
    let flat = [moved(&mut s, 1, 0), moved(&mut s, 0, 1)];
    // The preference takes −360…360.
    for turn in [360, -360] {
        set_pref(&mut s, "constrainAngle", json!(turn));
        assert_eq!([moved(&mut s, 1, 0), moved(&mut s, 0, 1)], flat, "{turn}°");
    }
    // A quarter turn is exact too: → moves straight up.
    set_pref(&mut s, "constrainAngle", json!(90));
    assert_eq!(moved(&mut s, 1, 0), Vec2::new(0.0, -10.0));
}

/// General › Constrain Angle turns only the art's arrow-key axes: ruler guides selected with the
/// art keep to the page's axes. At 90°, → moves the art straight up, a vertical guide 10 right and
/// a horizontal guide not at all; ↓ moves the horizontal guide 10 down. Copies alike.
#[test]
fn constrain_angle_keeps_guides_selected_with_art_on_the_page_axes() {
    let mut s = new_doc();
    let id = rect(&mut s, 100.0, 100.0);
    set_pref(&mut s, "keyboardIncrement", json!(10));
    set_pref(&mut s, "constrainAngle", json!(90));
    let v = s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap()["index"].as_u64().unwrap() as usize;
    let h = s.execute("guide.add", &json!({"vertical": false, "pos": 50})).unwrap()["index"].as_u64().unwrap() as usize;
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("guide.select", &json!({"indexes": [v, h], "toggle": true})).unwrap();
    let pos = |s: &Session| s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.pos).collect::<Vec<_>>();
    let at = centre(&s, id);
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    assert_eq!(centre(&s, id) - at, Vec2::new(0.0, -10.0), "the art moves along the turned axis");
    assert_eq!(pos(&s), [60.0, 50.0], "→: the vertical guide moves right, the horizontal one stays");
    s.execute("object.nudge", &json!({"dx": 0, "dy": 1})).unwrap();
    assert_eq!(pos(&s), [60.0, 60.0], "↓: the horizontal guide moves down");
    // With a copy, the guides' copies keep to the page too.
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0, "copy": true})).unwrap();
    assert_eq!(pos(&s), [60.0, 60.0, 70.0, 60.0]);
}

/// A document with a 10 pt Keyboard Increment and Constrain Angle `angle`, holding a rectangle, an
/// S-curve from (100, 200) to (200, 300) with level handles, and a vertical and a horizontal guide
/// at 50. Nothing is selected.
fn turned_axes(angle: i32) -> (Session, NodeId, NodeId) {
    let mut s = new_doc();
    set_pref(&mut s, "keyboardIncrement", json!(10));
    set_pref(&mut s, "constrainAngle", json!(angle));
    let art = rect(&mut s, 300.0, 100.0);
    let anchors = json!([{"x": 100, "y": 200, "out": [150, 200]}, {"x": 200, "y": 300, "in": [150, 300]}]);
    let path = NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap());
    for vertical in [true, false] {
        s.execute("guide.add", &json!({"vertical": vertical, "pos": 50})).unwrap();
    }
    s.execute("select.none", &json!({})).unwrap();
    (s, art, path)
}

/// Adds the ruler guides at `indexes` to the selection.
fn add_guides(s: &mut Session, indexes: &[usize]) {
    s.execute("guide.select", &json!({"indexes": indexes, "toggle": true})).unwrap();
}

fn guide_positions(s: &Session) -> Vec<f64> {
    s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.pos).collect()
}

fn first_anchor(s: &Session, id: NodeId) -> Point {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p
}

/// The arrow keys move ruler guides selected with a direct-selected anchor along the page's axes
/// and the anchor along the turned ones, in one undo step, with Shift's ten steps and with an
/// object selected whole beside them too.
#[test]
fn constrain_angle_keeps_guides_selected_with_anchors_on_the_page_axes() {
    for angle in [0, 30, 90] {
        for (dx, dy) in [(1, 0), (0, 1)] {
            for (big, step) in [(false, 10.0), (true, 100.0)] {
                for with_object in [false, true] {
                    let why = format!("{angle}°, arrow ({dx}, {dy}), big {big}, with an object {with_object}");
                    let (mut s, art, path) = turned_axes(angle);
                    if with_object {
                        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
                    }
                    s.execute("select.anchors", &json!({"id": path.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
                    add_guides(&mut s, &[0, 1]);
                    let (from, art_from, steps) = (first_anchor(&s, path), centre(&s, art), history(&s).0);

                    s.execute("object.nudge", &json!({"dx": dx, "dy": dy, "big": big})).unwrap();

                    let page = Vec2::new(f64::from(dx), f64::from(dy)) * step;
                    let (sin, cos) = f64::from(angle).to_radians().sin_cos();
                    let turned = Vec2::new(page.x * cos + page.y * sin, page.y * cos - page.x * sin);
                    assert_eq!(guide_positions(&s), [50.0 + page.x, 50.0 + page.y], "{why}: the guides");
                    let moved = first_anchor(&s, path) - from;
                    assert!((moved - turned).hypot() < 1e-6, "{why}: the anchor moved by {moved:?}");
                    let art_moved = centre(&s, art) - art_from;
                    let want = if with_object { turned } else { Vec2::ZERO };
                    assert!((art_moved - want).hypot() < 1e-6, "{why}: the object moved by {art_moved:?}");
                    assert_eq!(history(&s).0, steps + 1, "{why}: one undo step");

                    s.execute("edit.undo", &json!({})).unwrap();
                    assert_eq!(guide_positions(&s), [50.0, 50.0], "{why}: undone");
                    assert_eq!(first_anchor(&s, path), from, "{why}: undone");
                }
            }
        }
    }
}

/// Transform Again after an arrow key repeats the guides' step along the page's axes and the art's
/// along the turned ones, with an anchor or a whole object selected, and the journal plays back to
/// the same places.
#[test]
fn transform_again_repeats_a_nudge_of_guides_along_the_page_axes() {
    for whole in [false, true] {
        let start = || {
            let (mut s, _, path) = turned_axes(90);
            if whole {
                s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
            } else {
                s.execute("select.anchors", &json!({"id": path.0, "anchors": [[0, 0]]})).unwrap();
            }
            add_guides(&mut s, &[0, 1]);
            (s, path)
        };
        let (mut s, path) = start();
        let from = s.journal.len();
        s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
        for (guide, y) in [(70.0, 180.0), (80.0, 170.0)] {
            s.execute("object.transformAgain", &json!({})).unwrap();
            assert_eq!(guide_positions(&s), [guide, 50.0], "whole {whole}: the guides");
            assert_eq!(first_anchor(&s, path), Point::new(100.0, y), "whole {whole}: the art");
        }
        let saved = s.journal.since(from).to_vec();
        assert_eq!(saved.len(), 3, "{saved:?}");
        let (mut played, path) = start();
        for (cmd, p) in &saved {
            played.replay(cmd, p).unwrap();
        }
        assert_eq!(guide_positions(&played), [80.0, 50.0], "whole {whole}: played back");
        assert_eq!(first_anchor(&played, path), Point::new(100.0, 170.0), "whole {whole}: played back");
    }
}

/// A nudge to the grid (`gridDelta`) moves ruler guides by the same page displacement as the art, and
/// Transform Again moves a guide selected after it by that displacement too, not by the Keyboard
/// Increment.
#[test]
fn a_nudge_to_the_grid_moves_guides_by_its_displacement() {
    let nudge = json!({"dx": 1, "dy": 0, "gridDelta": [9, 0]});
    for angle in [0, 90] {
        for whole in [false, true] {
            for guides_first in [false, true] {
                let why = format!("{angle}°, whole {whole}, guides selected first {guides_first}");
                let (mut s, _, path) = turned_axes(angle);
                if whole {
                    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
                } else {
                    s.execute("select.anchors", &json!({"id": path.0, "anchors": [[0, 0]]})).unwrap();
                }
                if guides_first {
                    add_guides(&mut s, &[0, 1]);
                }
                s.execute("object.nudge", &nudge).unwrap();
                let nudged = if guides_first { 59.0 } else { 50.0 };
                assert_eq!(guide_positions(&s), [nudged, 50.0], "{why}: the guides after the nudge");
                assert_eq!(first_anchor(&s, path), Point::new(109.0, 200.0), "{why}: the art after the nudge");
                if !guides_first {
                    add_guides(&mut s, &[0, 1]);
                }
                s.execute("object.transformAgain", &json!({})).unwrap();
                assert_eq!(guide_positions(&s), [nudged + 9.0, 50.0], "{why}: the guides after the repeat");
                assert_eq!(first_anchor(&s, path), Point::new(118.0, 200.0), "{why}: the art after the repeat");
            }
        }
        let (mut s, ..) = turned_axes(angle);
        add_guides(&mut s, &[0, 1]);
        s.execute("object.nudge", &nudge).unwrap();
        assert_eq!(guide_positions(&s), [59.0, 50.0], "{angle}°: guides selected alone");
    }
}

/// A nudge of a pixel-aligned path's anchors that the pixel-grid snap takes back, beside a guide
/// that runs along the arrow, records no undo step; a guide across the arrow moves in one.
#[test]
fn a_nudge_the_pixel_grid_takes_back_beside_a_guide_along_it_records_no_undo_step() {
    let mut s = new_doc();
    set_pref(&mut s, "keyboardIncrement", json!(0.25));
    let id = NodeId(s.execute("path.create", &json!({"d": "M10 10 L20 10 L20 20 L10 20 Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    for vertical in [true, false] {
        s.execute("guide.add", &json!({"vertical": vertical, "pos": 50})).unwrap();
    }
    for (guide, want, more) in [(1, [50.0, 50.0], 0), (0, [50.25, 50.0], 1)] {
        s.execute("select.none", &json!({})).unwrap();
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 2]]})).unwrap();
        add_guides(&mut s, &[guide]);
        let (before, steps) = (s.doc().unwrap().doc.node(id).cloned(), history(&s).0);
        s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
        assert_eq!(guide_positions(&s), want, "guide {guide}");
        assert_eq!(history(&s).0, steps + more, "guide {guide}");
        assert_eq!(s.doc().unwrap().doc.node(id).cloned(), before, "guide {guide}: the path stays on the pixel grid");
    }
}

/// An arrow key that neither bends the selected curved segment nor moves the selected guide, which
/// runs along it, records no undo step; a guide across the arrow moves in one.
#[test]
fn a_nudge_along_a_guide_beside_a_held_segment_records_no_undo_step() {
    let (mut s, _, path) = turned_axes(90);
    // → is up on the page here, across the segment's level handles.
    for (guide, want, more) in [(1, [50.0, 50.0], 0), (0, [60.0, 50.0], 1)] {
        s.execute("select.none", &json!({})).unwrap();
        s.execute("select.segments", &json!({"id": path.0, "segments": [[0, 0]]})).unwrap();
        add_guides(&mut s, &[guide]);
        let (before, steps) = (s.doc().unwrap().doc.node(path).cloned(), history(&s).0);
        s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
        assert_eq!(guide_positions(&s), want, "guide {guide}");
        assert_eq!(history(&s).0, steps + more, "guide {guide}");
        assert_eq!(s.doc().unwrap().doc.node(path).cloned(), before, "guide {guide}: the segment stays");
    }
}

/// An arrow key on guides alone, or on guides beside a selected curved segment, which holds its
/// anchors, leaves what Transform Again repeats as it was: the move of the rectangle before it.
#[test]
fn a_nudge_of_guides_alone_or_beside_a_held_segment_keeps_the_transform_again_before_it() {
    for held in [false, true] {
        let (mut s, art, path) = turned_axes(90);
        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        if held {
            s.execute("select.segments", &json!({"id": path.0, "segments": [[0, 0]]})).unwrap();
        }
        add_guides(&mut s, &[0]);
        let from = first_anchor(&s, path);

        s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
        assert_eq!(guide_positions(&s), [60.0, 50.0], "held {held}: the nudge");
        assert_eq!(first_anchor(&s, path), from, "held {held}: the nudge leaves the path");

        s.execute("object.transformAgain", &json!({})).unwrap();
        assert_eq!(guide_positions(&s), [65.0, 50.0], "held {held}: the repeat moves the guide by 5 pt");
        let by = if held { 5.0 } else { 0.0 };
        assert_eq!(first_anchor(&s, path), from + Vec2::new(by, 0.0), "held {held}: the path after the repeat");
    }
}

/// General › Corner Radius is the Rounded Rectangle tool's radius, a change while the tool is
/// active reaches it, and the radius ↑ sets while drawing one becomes the preference.
#[test]
fn corner_radius_is_the_rounded_rectangle_tools_radius() {
    use PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let v = ViewInfo::default();
    set_pref(&mut s, "cornerRadius", json!(7));
    s.select_tool("roundedRectangle", v).unwrap();
    let draw = |s: &mut Session, y: f64, up: bool| {
        gesture(s, Mods::default(), &[(Down, 100.0, y), (Drag, 150.0, y + 30.0), (Drag, 200.0, y + 60.0)]);
        if up {
            s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
        }
        gesture(s, Mods::default(), &[(Up, 200.0, y + 60.0)]);
        live_box(s, last_id(s)).3
    };
    assert!(close(draw(&mut s, 10.0, false), 7.0), "the preference's radius");
    // Set while the tool is active: the tool takes it.
    set_pref(&mut s, "cornerRadius", json!(4));
    assert!(close(draw(&mut s, 100.0, false), 4.0), "the new preference's radius");
    assert!(close(draw(&mut s, 200.0, true), 5.0), "↑ adds a point");
    assert_eq!(s.execute("prefs.get", &json!({"key": "cornerRadius"})).unwrap(), json!(5.0), "and it is the preference now");
    s.select_tool("selection", v).unwrap();
    s.select_tool("roundedRectangle", v).unwrap();
    assert_eq!(s.tool_options()["cornerRadius"], json!(5.0), "chosen again, the tool keeps it");
    // A tool option set from the Tool Options dialog is the preference too, within its range.
    s.set_tool_option("cornerRadius", &json!(5000));
    assert_eq!(s.execute("prefs.get", &json!({"key": "cornerRadius"})).unwrap(), json!(1296.0));
    assert_eq!(s.tool_options()["cornerRadius"], json!(1296.0), "and the tool itself stops at the range");
    draw(&mut s, 300.0, true);
    assert_eq!(s.tool_options()["cornerRadius"], json!(1296.0), "↑ at the top stays there");
}

/// A failed batch during a drag keeps the radius that ↑ set in it, which is not the preference until the drag ends:
/// a dropped drag still takes it back. That holds also when the steps set the preference back to what it was.
#[test]
fn a_failed_batch_keeps_the_radius_a_key_set() {
    use PointerKind::{Down, Drag};
    for radii in [&[30.0][..], &[30.0, 7.0]] {
        let mut s = new_doc();
        set_pref(&mut s, "cornerRadius", json!(7));
        s.select_tool("roundedRectangle", ViewInfo::default()).unwrap();
        gesture(&mut s, Mods::default(), &[(Down, 100.0, 100.0), (Drag, 150.0, 130.0), (Drag, 200.0, 160.0)]);
        s.tool_key(ToolKey::Up, Mods::default(), ViewInfo::default()).unwrap();
        let mut steps: Vec<_> = radii.iter().map(|r| json!({"command": "prefs.set", "params": {"key": "cornerRadius", "value": r}})).collect();
        steps.push(json!({"command": "select.set", "params": {"ids": [999_999]}}));
        s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
        assert_eq!(s.tool_options()["cornerRadius"], json!(8.0), "{radii:?}");
        assert_eq!(s.prefs.corner_radius, 7.0, "{radii:?}");
        s.drop_tool_press(ViewInfo::default()).unwrap();
        assert_eq!((s.tool_options()["cornerRadius"].clone(), s.prefs.corner_radius), (json!(7.0), 7.0), "{radii:?}");
    }
}

/// General › Corner Radius set for the Rounded Rectangle tool by name (`tool.setOption {tool}`)
/// while it has lent a selection tool for a Cmd-drag reaches the tool kept aside: back from the
/// drag, it draws the radius that is the preference now, not the one from before.
#[test]
fn corner_radius_set_by_name_reaches_the_tool_that_lent_a_selection_tool() {
    use PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let v = ViewInfo::default();
    set_pref(&mut s, "cornerRadius", json!(7));
    s.select_tool("roundedRectangle", v).unwrap();
    let cmd = Mods { cmd: true, ..Mods::default() };
    gesture(&mut s, cmd, &[(Down, 300.0, 300.0), (Drag, 320.0, 320.0)]);
    assert_eq!(s.tool_id(), "selection", "Cmd lends the Selection tool");
    s.set_tool_option_cmd(&json!({"tool": "roundedRectangle", "key": "cornerRadius", "value": 9})).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "cornerRadius"})).unwrap(), json!(9.0), "the preference");
    gesture(&mut s, cmd, &[(Up, 320.0, 320.0)]);
    assert_eq!(s.tool_id(), "roundedRectangle", "the drag over, the tool is back");
    assert_eq!(s.tool_options()["cornerRadius"], json!(9.0), "with the radius set while it was aside");
    gesture(&mut s, Mods::default(), &[(Down, 100.0, 100.0), (Drag, 150.0, 130.0), (Drag, 200.0, 160.0), (Up, 200.0, 160.0)]);
    assert!(close(live_box(&s, last_id(&s)).3, 9.0), "and draws it");
}
