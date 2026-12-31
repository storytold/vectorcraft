//! Selection & Anchor Display › Bend Segments Most Near the Pointer (`reshapeBendsNearPointer`).
//! With it on, the handle nearer the grabbed point of a dragged curved segment moves more. Off (the
//! default), both handles move alike.

use craft_geom::{ParamCurve, SubPath, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use crate::*;

const DRAG: Vec2 = Vec2::new(10.0, -15.0);

fn session(near_pointer: bool) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    prefer(&mut s, "reshapeBendsNearPointer", near_pointer);
    s
}

fn prefer(s: &mut Session, key: &str, on: bool) {
    s.execute("prefs.set", &json!({"key": key, "value": on})).unwrap();
}

/// A path from (100, 300) to (300, 300), curved by `handles` or straight without them.
fn segment(s: &mut Session, handles: bool) -> NodeId {
    let anchors = if handles {
        json!([{"x": 100, "y": 300, "out": [150, 200]}, {"x": 300, "y": 300, "in": [280, 220]}])
    } else {
        json!([{"x": 100, "y": 300}, {"x": 300, "y": 300}])
    };
    NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap())
}

fn subpath(s: &Session, id: NodeId) -> SubPath {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone()
}

fn params(id: NodeId, t: f64, extra: &Value) -> Value {
    let mut p = json!({"id": id.0, "segment": 0, "t": t, "dx": DRAG.x, "dy": DRAG.y});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    p
}

/// A curved segment dragged at `t` with `extra` params.
fn bent(s: &mut Session, t: f64, extra: Value) -> SubPath {
    let id = segment(s, true);
    s.execute("path.reshapeSegment", &params(id, t, &extra)).unwrap();
    subpath(s, id)
}

/// How far the segment's two handles moved between `before` and `after`.
fn moves(before: &SubPath, after: &SubPath) -> (f64, f64) {
    (before.anchors[0].h_out.distance(after.anchors[0].h_out), before.anchors[1].h_in.distance(after.anchors[1].h_in))
}

#[test]
fn with_the_preference_on_the_handle_nearer_the_grabbed_point_moves_more() {
    assert!(!Session::new().prefs.reshape_bends_near_pointer, "off by default");
    for on in [false, true] {
        for t in [0.2, 0.8] {
            let mut s = session(on);
            let id = segment(&mut s, true);
            let before = subpath(&s, id);
            s.execute("path.reshapeSegment", &params(id, t, &json!({}))).unwrap();
            let after = subpath(&s, id);
            let (start, end) = moves(&before, &after);
            let (near, far) = if t < 0.5 { (start, end) } else { (end, start) };
            if on {
                assert!(near > far * 1.5, "t {t}: {near} {far}");
            } else {
                assert!((near - far).abs() < 1e-9, "t {t}: both alike, {near} {far}");
            }
            let off = after.segment(0).eval(t).distance(before.segment(0).eval(t) + DRAG);
            assert!(off < 1e-9, "on {on}, t {t}: the grabbed point is {off} off the pointer");
        }
    }
}

/// `nearPointer` overrides the preference, and Keep Handle Angles and `perpendicular` win over both.
#[test]
fn near_pointer_overrides_the_preference_and_the_other_bends_win_over_it() {
    let even = bent(&mut session(false), 0.2, json!({}));
    let near = bent(&mut session(true), 0.2, json!({}));
    assert_eq!(bent(&mut session(true), 0.2, json!({"nearPointer": false})), even);
    assert_eq!(bent(&mut session(false), 0.2, json!({"nearPointer": true})), near);
    for other in ["keepAngles", "perpendicular"] {
        let expected = bent(&mut session(false), 0.2, json!({ other: true }));
        assert_ne!(expected, near);
        assert_eq!(bent(&mut session(true), 0.2, json!({ other: true })), expected, "{other} wins");
    }
    let mut s = session(true);
    prefer(&mut s, "reshapeKeepsHandleAngles", true);
    assert_eq!(bent(&mut s, 0.2, json!({})), bent(&mut session(false), 0.2, json!({"keepAngles": true})), "with both preferences on");
}

/// The segments `with` lists bend as the dragged one does: one that runs the other way (`reversed`) moves its handle
/// nearer the same place more, which is that of its other anchor.
#[test]
fn listed_segments_bend_most_near_the_same_place() {
    let mut s = session(false);
    let (id, same) = (segment(&mut s, true), segment(&mut s, true));
    let anchors = json!([{"x": 300, "y": 300, "out": [280, 220]}, {"x": 100, "y": 300, "in": [150, 200]}]);
    let turned = NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap());
    let before = subpath(&s, turned);
    let with = json!([{"id": same.0, "segment": 0}, {"id": turned.0, "segment": 0, "reversed": true}]);

    s.execute("path.reshapeSegment", &params(id, 0.2, &json!({"nearPointer": true, "with": with}))).unwrap();

    let dragged = subpath(&s, id);
    assert_eq!(dragged, bent(&mut session(false), 0.2, json!({"nearPointer": true})));
    assert_eq!(subpath(&s, same), dragged);
    let after = subpath(&s, turned);
    let (start, end) = moves(&before, &after);
    assert!(end > start * 1.5, "the handle at (100, 300) moves more: {end} {start}");
    for (a, b) in [(after.anchors[0].h_out, dragged.anchors[1].h_in), (after.anchors[1].h_in, dragged.anchors[0].h_out)] {
        assert!(a.distance(b) < 1e-9, "both bend alike: {a:?} {b:?}");
    }
}

/// Handles pulled straight out of a line's anchors would curl its ends (#9225).
#[test]
fn a_straight_segment_bows_evenly_with_the_preference_on() {
    let bow = |on: bool| {
        let mut s = session(on);
        let id = segment(&mut s, false);
        s.execute("path.reshapeSegment", &params(id, 0.2, &json!({}))).unwrap();
        subpath(&s, id)
    };
    assert_eq!(bow(true), bow(false));
}

/// The value the preference gave joins the journal, so the step plays the same way whatever the
/// preference is then; a step saved before the preference existed moves both handles alike.
#[test]
fn a_journaled_reshape_plays_as_it_was_made() {
    let mut s = session(true);
    let id = segment(&mut s, true);
    let start = s.journal.len();
    s.execute("path.reshapeSegment", &params(id, 0.2, &json!({}))).unwrap();
    let near = subpath(&s, id);
    let (cmd, noted) = s.journal.since(start).last().cloned().unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.replay(&cmd, &params(id, 0.2, &json!({}))).unwrap();
    assert_eq!(subpath(&s, id), bent(&mut session(false), 0.2, json!({})), "saved without the param");
    s.execute("edit.undo", &json!({})).unwrap();
    prefer(&mut s, "reshapeBendsNearPointer", false);
    s.replay(&cmd, &noted).unwrap();
    assert_eq!(subpath(&s, id), near);
}

#[test]
fn a_blend_spine_segment_bends_most_near_the_pointer() {
    for on in [false, true] {
        let mut s = session(on);
        let rect = |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
        let g = NodeId(s.execute("object.blend.make", &json!({"ids": [a, b], "steps": 1})).unwrap()["id"].as_u64().unwrap());
        let spine = |s: &Session| match &s.doc().unwrap().doc.node(g).unwrap().kind {
            NodeKind::Blend { spec, .. } => spec.spine.clone().unwrap().subpaths[0].clone(),
            _ => panic!("not a blend"),
        };
        // The first bend curves the straight spine, both ways alike.
        s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.5, "dy": 40})).unwrap();
        let before = spine(&s);
        s.execute("object.blend.spine.reshapeSegment", &params(g, 0.2, &json!({}))).unwrap();
        let (start, end) = moves(&before, &spine(&s));
        assert_eq!(start > end * 1.5, on, "on {on}: {start} {end}");
    }
}
