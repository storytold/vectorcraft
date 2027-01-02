//! `keyObjectEach` of `object.transform` and `object.setBounds`, which the drags of the Selection tool's bounding box
//! and of the transform tools send while the Control bar's Transform Each switch (`object.transformEachByKey`) is on:
//! the key object takes the transform, and each other selected object transforms as much about its own center.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::Node;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::{rect, session};
use crate::*;

/// A quarter turn about (10, 10), the center of the key object of [`pair`].
const TURN: [f64; 6] = [0.0, 1.0, -1.0, 0.0, 20.0, 0.0];

/// The key object (0, 0)-(20, 20) and another object (40, 0)-(80, 20), both selected.
fn pair() -> (Session, NodeId, NodeId) {
    let mut s = session();
    let key = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let other = rect(&mut s, 40.0, 0.0, 40.0, 20.0);
    s.execute("select.set", &json!({"ids": [key.0, other.0]})).unwrap();
    s.execute("select.key", &json!({"id": key.0})).unwrap();
    (s, key, other)
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.bounds_of(&[id], false).unwrap()
}

#[track_caller]
fn assert_box(s: &Session, id: NodeId, center: (f64, f64), size: (f64, f64)) {
    let r = bounds(s, id);
    let far = r.center().distance(Point::from(center)) + (r.width() - size.0).abs() + (r.height() - size.1).abs();
    assert!(far < 1e-6, "{r:?}, not {size:?} about {center:?}");
}

/// The document `s` ends on after its journal plays in a new session.
fn replayed(s: &Session) -> Session {
    let mut r = Session::new();
    for (id, p) in &s.journal {
        r.execute(id, p).unwrap();
    }
    r
}

/// The switch is off at first, and turning it on keeps it on in the saved preferences. No undo step is recorded.
#[test]
fn the_switch_is_off_at_first_and_saved_with_the_preferences() {
    let (mut s, ..) = pair();
    assert!(!s.prefs.transform_key_object_each);
    let steps = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("object.transformEachByKey", &json!({})).unwrap(), json!({"on": true}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    let saved = s.prefs.to_json();
    let read: Prefs = serde_json::from_value(saved).unwrap();
    assert!(read.transform_key_object_each);
    s.execute("object.transformEachByKey", &json!({"on": true})).unwrap();
    assert!(s.prefs.transform_key_object_each, "a given value is no toggle");
    assert_eq!(s.execute("object.transformEachByKey", &json!({})).unwrap(), json!({"on": false}));
    assert!(s.execute("object.transformEachByKey", &json!({"on": "yes"})).is_err());
    assert!(!s.prefs.transform_key_object_each, "a refused value changes nothing");
}

/// The switch is the preference `transformKeyObjectEach`: `prefs.set` turns it on, `prefs.list` names the Control bar as
/// its place, and a reset of General turns it off.
#[test]
fn the_switch_is_a_preference_that_a_reset_turns_off() {
    const KEY: &str = "transformKeyObjectEach";
    let mut s = session();
    s.execute("prefs.set", &json!({"key": KEY, "value": true})).unwrap();
    assert!(s.prefs.transform_key_object_each);
    let list = s.execute("prefs.list", &json!({})).unwrap();
    let row = list.as_array().unwrap().iter().find(|row| row["key"] == KEY).expect("listed");
    assert_eq!((&row["value"], &row["control"]), (&json!(true), &json!("Control bar with a key object: Transform Each")));
    s.execute("prefs.reset", &json!({"category": "Type"})).unwrap();
    assert!(s.prefs.transform_key_object_each, "a reset of another category keeps it");
    s.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert!(!s.prefs.transform_key_object_each);
}

/// A live command refuses an explicit null for `keyObjectEach`, and a saved step reads it as the key left out.
#[test]
fn a_null_mode_is_refused_live_and_left_out_in_a_saved_step() {
    for (cmd, mut params) in [("object.setBounds", json!({"width": 40})), ("object.transform", json!({"matrix": TURN}))] {
        let (mut plain, ..) = pair();
        plain.replay(cmd, &params).unwrap();
        params["keyObjectEach"] = Value::Null;
        let (mut s, key, other) = pair();
        let before = [key, other].map(|id| bounds(&s, id));
        assert!(s.execute(cmd, &params).is_err(), "{cmd}");
        assert_eq!([key, other].map(|id| bounds(&s, id)), before, "{cmd}");
        s.replay(cmd, &params).unwrap();
        let after = [key, other].map(|id| bounds(&s, id));
        assert_ne!(after, before, "{cmd}");
        assert_eq!(after, [key, other].map(|id| bounds(&plain, id)), "{cmd}");
    }
}

/// A toggle records the resulting state, so replay keeps the switch on even if it starts on.
#[test]
fn replaying_a_toggle_sets_the_recorded_state() {
    let mut recorded = session();
    recorded.execute("object.transformEachByKey", &json!({})).unwrap();
    let (id, params) = recorded.journal.iter().find(|(id, _)| id == "object.transformEachByKey").unwrap();

    let mut replay = session();
    replay.prefs.transform_key_object_each = true;
    replay.replay(id, params).unwrap();
    assert!(replay.prefs.transform_key_object_each);
}

/// With `keyObjectEach`, the key object takes the matrix, and the other object turns, scales, slants and reflects about
/// its own center. Without it, one matrix takes both. A move goes to both either way.
#[test]
fn each_object_transforms_about_its_own_center() {
    for (matrix, key_box, other_size) in [
        (TURN, ((10.0, 10.0), (20.0, 20.0)), (20.0, 40.0)),
        ([2.0, 0.0, 0.0, 0.5, 0.0, 0.0], ((20.0, 5.0), (40.0, 10.0)), (80.0, 10.0)),
        ([1.0, 0.0, 0.5, 1.0, -5.0, 0.0], ((10.0, 10.0), (30.0, 20.0)), (50.0, 20.0)),
        ([-1.0, 0.0, 0.0, 1.0, 20.0, 0.0], ((10.0, 10.0), (20.0, 20.0)), (40.0, 20.0)),
    ] {
        let (mut s, key, other) = pair();
        s.execute("object.transform", &json!({"matrix": matrix, "keyObjectEach": true})).unwrap();
        assert_box(&s, key, key_box.0, key_box.1);
        assert_box(&s, other, (60.0, 10.0), other_size);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_box(&s, other, (60.0, 10.0), (40.0, 20.0));
    }
    let (mut s, _, other) = pair();
    s.execute("object.transform", &json!({"matrix": TURN})).unwrap();
    assert_box(&s, other, (10.0, 60.0), (20.0, 40.0));
    let (mut s, _, other) = pair();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 7], "keyObjectEach": true})).unwrap();
    assert_box(&s, other, (65.0, 17.0), (40.0, 20.0));
}

/// Rotate takes the selection as one even if the caller supplies the matrix command's option.
#[test]
fn rotate_ignores_key_object_each() {
    for params in [json!({"angle": -90, "origin": [10, 10]}), json!({"angle": -90, "origin": [10, 10], "keyObjectEach": true})] {
        let (mut s, key, other) = pair();
        // Saved steps keep the keys that a command does not name, which `execute` refuses.
        s.replay("object.rotate", &params).unwrap();
        assert_box(&s, key, (10.0, 10.0), (20.0, 20.0));
        assert_box(&s, other, (10.0, 60.0), (20.0, 40.0));
    }
}

/// `object.setBounds` gives the key object the size, and the other object scales as much, both as a command and as the
/// preview of a drag.
#[test]
fn set_bounds_fits_the_key_object() {
    let size = json!({"width": 40, "keyObjectEach": true});
    let (mut s, key, other) = pair();
    s.execute("object.setBounds", &size).unwrap();
    assert_eq!(bounds(&s, key).width(), 40.0);
    assert_box(&s, other, (60.0, 10.0), (80.0, 20.0));

    let (mut s, key, other) = pair();
    s.begin_interaction("Scale").unwrap();
    s.preview("object.setBounds", &size).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(bounds(&s, key).width(), 40.0);
    assert_box(&s, other, (60.0, 10.0), (80.0, 20.0));

    for (cmd, params) in [("object.setBounds", json!({"width": 40})), ("object.transform", json!({"matrix": TURN}))] {
        let mut params = params;
        params["keyObjectEach"] = json!("true");
        assert!(s.execute(cmd, &params).is_err(), "{cmd}");
    }
}

/// One matrix takes the selection where the objects cannot transform about centers of their own: for `ids`, a copy, a
/// selection without a key object, and a key object without bounds.
#[test]
fn one_transform_takes_the_selection_without_a_key_object_to_measure_by() {
    let turned_as_one = ((10.0, 60.0), (20.0, 40.0));
    let turn = |more: Value| {
        let mut p = json!({"matrix": TURN, "keyObjectEach": true});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        p
    };
    let (mut s, key, other) = pair();
    s.execute("object.transform", &turn(json!({"ids": [key.0, other.0]}))).unwrap();
    assert_box(&s, other, turned_as_one.0, turned_as_one.1);

    let (mut s, _, _) = pair();
    let copies = s.execute("object.transform", &turn(json!({"copy": true}))).unwrap();
    let copy = NodeId(copies["ids"][1].as_u64().unwrap());
    assert_box(&s, copy, turned_as_one.0, turned_as_one.1);

    let (mut s, key, other) = pair();
    s.execute("select.set", &json!({"ids": [key.0, other.0]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.key, None);
    s.execute("object.transform", &turn(json!({}))).unwrap();
    assert_box(&s, other, turned_as_one.0, turned_as_one.1);

    let (mut s, key, other) = pair();
    let st = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let empty = doc.alloc_id();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, Node::group(empty, vec![])).unwrap();
    st.selection.set([key, other, empty]);
    st.selection.key = Some(empty);
    assert_eq!(vectorcraft_doc::hit::transform_each_key(&st.doc, &st.selection), None);
    s.execute("object.transform", &turn(json!({}))).unwrap();
    assert_box(&s, other, turned_as_one.0, turned_as_one.1);
}

/// The previews of a drag take the centers that the first one measured, until something they are measured by changes.
#[test]
fn a_drag_measures_the_centers_once() {
    let (mut s, _, other) = pair();
    let turn = json!({"matrix": TURN, "keyObjectEach": true});
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.transform", &turn).unwrap();
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
    let kept = s.doc().unwrap().interaction.as_ref().unwrap().own_centers.clone();
    // A turn about (60, 0) in place of the center shows that a kept center is used.
    let replace_kept = || {
        let mut kept = kept.lock().unwrap();
        let kept = kept.as_mut().unwrap();
        assert_eq!(kept.centers, [(other, Point::new(60.0, 10.0))]);
        kept.centers = vec![(other, Point::new(60.0, 0.0))];
    };
    replace_kept();
    s.preview("object.transform", &turn).unwrap();
    assert_box(&s, other, (50.0, 0.0), (20.0, 40.0));
    // Another way to measure takes the place of the kept centers, and is kept in turn.
    s.prefs.use_preview_bounds = !s.prefs.use_preview_bounds;
    s.preview("object.transform", &turn).unwrap();
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
    replace_kept();
    s.preview("object.transform", &turn).unwrap();
    assert_box(&s, other, (50.0, 0.0), (20.0, 40.0));
    // So does another setting for the inner lobes of the strokes.
    let trims = vectorcraft_doc::stroke_geometry::trims_inner_lobes();
    vectorcraft_doc::stroke_geometry::with_trim_inner_lobes(!trims, || s.preview("object.transform", &turn)).unwrap();
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
}

/// Transform Again repeats what the transform did: each object about its own center after a drag of a key object, also
/// once the switch is off, and one matrix after a transform that no key object could take. The journal keeps the same.
#[test]
fn transform_again_repeats_the_mode_the_transform_used() {
    let (mut s, _, other) = pair();
    s.execute("object.transformEachByKey", &json!({"on": true})).unwrap();
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.transform", &json!({"matrix": TURN, "keyObjectEach": true})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("object.transformEachByKey", &json!({"on": false})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_box(&s, other, (60.0, 10.0), (40.0, 20.0));
    assert_box(&replayed(&s), other, (60.0, 10.0), (40.0, 20.0));

    let (mut s, key, other) = pair();
    s.execute("select.set", &json!({"ids": [key.0, other.0]})).unwrap();
    s.begin_interaction("Rotate").unwrap();
    s.preview("object.transform", &json!({"matrix": TURN, "keyObjectEach": true})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("select.key", &json!({"id": key.0})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    // The second quarter turn takes both about (10, 10) as well.
    assert_box(&s, other, (-40.0, 10.0), (40.0, 20.0));
    let noted: Vec<_> = s.journal.iter().filter(|(id, _)| id == "object.transform").map(|(_, p)| p["keyObjectEach"].clone()).collect();
    assert_eq!(noted, [json!(false)]);
    assert_box(&replayed(&s), other, (-40.0, 10.0), (40.0, 20.0));
}

/// An explicit false repeats the matrix on the whole selection after a per-object transform.
#[test]
fn transform_again_can_override_the_per_object_mode() {
    let (mut s, key, other) = pair();
    s.execute("object.transform", &json!({"matrix": TURN, "keyObjectEach": true})).unwrap();
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
    s.execute("object.transformAgain", &json!({"keyObjectEach": false})).unwrap();
    assert_box(&s, key, (10.0, 10.0), (20.0, 20.0));
    assert_box(&s, other, (10.0, 60.0), (40.0, 20.0));
}

/// A non-boolean override leaves the art and undo history intact.
#[test]
fn transform_again_rejects_a_non_boolean_mode() {
    let (mut s, key, other) = pair();
    s.execute("object.transform", &json!({"matrix": TURN, "keyObjectEach": true})).unwrap();
    let history = &s.doc().unwrap().history;
    let (undo, redo) = (history.undo.len(), history.redo.len());
    assert!(s.execute("object.transformAgain", &json!({"keyObjectEach": "false"})).is_err());
    let history = &s.doc().unwrap().history;
    assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));
    assert_box(&s, key, (10.0, 10.0), (20.0, 20.0));
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
}

/// A recorded turn of each object stays the command it is: `object.rotate` would turn the selection as one.
#[test]
fn a_recorded_turn_of_each_object_is_no_plain_rotation() {
    let recorded = |params: Value| crate::cmd::actionstudio::rotate_params_from_transform(&params, None);
    assert!(recorded(json!({"matrix": TURN})).is_some());
    assert_eq!(recorded(json!({"matrix": TURN, "keyObjectEach": true})), None);
}

/// A recorded turn plays about the same point of the key object, however far away the other objects are.
#[test]
fn a_recorded_turn_plays_about_the_key_object() {
    let (mut s, key, other) = pair();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    s.execute("object.transform", &json!({"matrix": TURN, "keyObjectEach": true})).unwrap();
    let live = s.execute("actionStudio.list", &json!({})).unwrap()["actionStudio"].clone();
    let turn = live["nodes"].as_array().unwrap().iter().find(|n| n["command"] == "object.transform").unwrap()["id"].clone();
    s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
    s.execute("object.move", &json!({"ids": [other.0], "dx": 300, "dy": 100})).unwrap();
    s.execute("actionStudio.play", &json!({"id": turn})).unwrap();
    assert_box(&s, key, (10.0, 10.0), (20.0, 20.0));
    assert_box(&s, other, (360.0, 110.0), (40.0, 20.0));
}

/// A recorded turn about a point beside a horizontal line that is the key object plays at the same distance beside
/// another key line, also with Use Preview Bounds on and with the matrix given where the canvas shows the objects.
#[test]
fn a_recorded_turn_beside_a_key_line_plays_at_the_same_distance() {
    // A quarter turn about (10, 30), 20 pt below the first key line.
    let turn = [0.0, 1.0, -1.0, 0.0, 40.0, 20.0];
    for (preview_bounds, drawn) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = session();
        s.prefs.use_preview_bounds = preview_bounds;
        let line_pair = |s: &mut Session, x: f64, y: f64| {
            let line = s.execute("shape.line", &json!({"x1": x, "y1": y + 10.0, "x2": x + 20.0, "y2": y + 10.0})).unwrap();
            let key = NodeId(line["id"].as_u64().unwrap());
            let other = rect(s, x + 40.0, y, 40.0, 20.0);
            s.execute("select.set", &json!({"ids": [key.0, other.0]})).unwrap();
            s.execute("select.key", &json!({"id": key.0})).unwrap();
            (key, other)
        };
        let (key, other) = line_pair(&mut s, 0.0, 0.0);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        s.execute("object.transform", &json!({"matrix": turn, "keyObjectEach": true, "drawn": drawn})).unwrap();
        assert_box(&s, key, (30.0, 30.0), (0.0, 20.0));
        assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
        let live = s.execute("actionStudio.list", &json!({})).unwrap();
        let nodes = live["actionStudio"]["nodes"].as_array().unwrap();
        let step = nodes.iter().find(|n| n["command"] == "object.transform").unwrap()["id"].clone();
        s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
        let (key, other) = line_pair(&mut s, 100.0, 50.0);
        s.execute("actionStudio.play", &json!({"id": step})).unwrap();
        assert_box(&s, key, (130.0, 80.0), (0.0, 20.0));
        assert_box(&s, other, (160.0, 60.0), (20.0, 40.0));
    }
}

/// A recorded Rotate drag follows the key object's center when the whole selection moves.
#[test]
fn a_recorded_rotate_drag_follows_the_moved_key_object() {
    let (mut s, key, other) = pair();
    s.execute("object.transformEachByKey", &json!({"on": true})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    s.select_tool("rotate", view).unwrap();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    for (kind, x, y) in [(PointerKind::Down, 30.0, 10.0), (PointerKind::Drag, 10.0, 30.0), (PointerKind::Up, 10.0, 30.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
    let live = s.execute("actionStudio.list", &json!({})).unwrap();
    let turn = live["actionStudio"]["nodes"].as_array().unwrap().iter().find(|n| n["command"] == "object.transform").unwrap()["id"].clone();
    s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
    s.execute("object.move", &json!({"dx": 100, "dy": 80})).unwrap();
    let moved_key = bounds(&s, key).center();
    s.execute("actionStudio.play", &json!({"id": turn})).unwrap();
    assert!(bounds(&s, key).center().distance(moved_key) < 1e-6);
    assert_box(&s, other, (160.0, 90.0), (40.0, 20.0));
}

/// The center is that of the box the canvas shows for the object: a hidden member of a group does not count.
#[test]
fn an_object_turns_about_the_center_of_the_box_the_canvas_shows() {
    let (mut s, key, other) = pair();
    let far = rect(&mut s, 200.0, 200.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [other.0, far.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(far).unwrap().visible = false;
    s.execute("select.set", &json!({"ids": [key.0, group.0]})).unwrap();
    s.execute("select.key", &json!({"id": key.0})).unwrap();
    s.execute("object.transform", &json!({"matrix": TURN, "keyObjectEach": true})).unwrap();
    assert_box(&s, other, (60.0, 10.0), (20.0, 40.0));
}

/// With Real-time Drawing off, the box shown during a drag of the key object's handle is the key object's, also while
/// the drag transforms pattern tiles alone.
#[test]
fn a_deferred_resize_shows_the_key_objects_box() {
    for (backquote, size) in [(false, 40.0), (true, 20.0)] {
        let (mut s, ..) = pair();
        s.execute("object.transformEachByKey", &json!({"on": true})).unwrap();
        s.prefs.real_time_drawing = false;
        let view = ViewInfo::default();
        s.select_tool("selection", view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 20.0, 20.0), view).unwrap();
        s.pointer(&PointerEvent { backquote, ..PointerEvent::new(PointerKind::Drag, 40.0, 40.0) }, view).unwrap();
        let (shown, _) = s.deferred_transform_box().expect("the box of the drag");
        assert!((shown.rect.width() - size).abs() < 1e-9 && (shown.rect.height() - size).abs() < 1e-9, "{backquote}: {shown:?}");
    }
}
