//! Selection & Anchor Display › Keep Handle Angles When Reshaping Segments
//! (`reshapeKeepsHandleAngles`). With it on, a dragged curved segment keeps both of its handles'
//! directions and only changes their lengths. Off (the default), both handles move with the drag.

use craft_geom::kurbo::ParamCurveNearest;
use craft_geom::{ParamCurve, Point, SubPath, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use super::history;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn keep_angles(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "reshapeKeepsHandleAngles", "value": on})).unwrap();
}

/// A curve from (100, 300) to (300, 300) with handles to (150, 200) and (280, 220).
fn curve(s: &mut Session) -> NodeId {
    let anchors = json!([{"x": 100, "y": 300, "out": [150, 200]}, {"x": 300, "y": 300, "in": [280, 220]}]);
    NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap())
}

fn subpath(s: &Session, id: NodeId) -> SubPath {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone()
}

/// Do the segment's handles point the way they did at the start?
fn keeps_directions(sp: &SubPath) -> bool {
    let (a, b) = (sp.anchors[0], sp.anchors[1]);
    let along = |v: Vec2, u: Vec2| v.cross(u).abs() < 1e-9 * v.hypot() && v.dot(u) > 0.0;
    along(a.h_out - a.p, Vec2::new(50.0, -100.0)) && along(b.h_in - b.p, Vec2::new(-20.0, -80.0))
}

fn reshape(s: &mut Session, id: NodeId, extra: Value) {
    let mut p = json!({"id": id.0, "segment": 0, "t": 0.3, "dx": 10, "dy": -15});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    s.execute("path.reshapeSegment", &p).unwrap();
}

#[test]
fn with_the_preference_on_reshape_segment_keeps_the_handle_angles() {
    for on in [false, true] {
        let mut s = session();
        assert!(!s.prefs.reshape_keeps_handle_angles, "off by default");
        keep_angles(&mut s, on);
        let id = curve(&mut s);
        let grabbed = subpath(&s, id).segment(0).eval(0.3);
        reshape(&mut s, id, json!({}));
        let sp = subpath(&s, id);
        assert_eq!(keeps_directions(&sp), on, "on {on}: {sp:?}");
        let landed = sp.segment(0).eval(0.3).distance(grabbed + Vec2::new(10.0, -15.0));
        assert!(landed < 0.05, "on {on}: the grabbed point is {landed} off");
    }
}

#[test]
fn keep_angles_overrides_the_preference_and_perpendicular_wins_over_it() {
    let mut s = session();
    keep_angles(&mut s, true);
    let id = curve(&mut s);
    reshape(&mut s, id, json!({"keepAngles": false}));
    assert!(!keeps_directions(&subpath(&s, id)), "keepAngles: false bends as with the preference off");
    let mut s = session();
    let id = curve(&mut s);
    reshape(&mut s, id, json!({"keepAngles": true}));
    assert!(keeps_directions(&subpath(&s, id)), "keepAngles: true keeps them with the preference off");
    for params in [json!({"perpendicular": true}), json!({"perpendicular": true, "keepAngles": true})] {
        let mut s = session();
        keep_angles(&mut s, true);
        let id = curve(&mut s);
        reshape(&mut s, id, params.clone());
        let sp = subpath(&s, id);
        let (a, b) = (sp.anchors[0], sp.anchors[1]);
        assert!(a.h_out.x == a.p.x && b.h_in.x == b.p.x, "{params}: Shift stands both handles upright, {a:?} {b:?}");
    }
    let before = subpath(&s, id);
    let r = s.execute("path.reshapeSegment", &json!({"id": id.0, "segment": 0, "dy": 10, "keepAngles": "true"}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`keepAngles` must be true or false"), "{r:?}");
    assert_eq!(subpath(&s, id), before);
}

/// The preference sits in Selection & Anchor Display: resetting that pane turns it off again, and
/// resetting General leaves it on.
#[test]
fn the_preference_belongs_to_selection_and_anchor_display() {
    let mut s = session();
    keep_angles(&mut s, true);
    s.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert!(s.prefs.reshape_keeps_handle_angles, "General's reset leaves it on");
    s.execute("prefs.reset", &json!({"category": "Selection & Anchor Display"})).unwrap();
    assert!(!s.prefs.reshape_keeps_handle_angles, "its own pane's reset turns it off");
}

/// A saved step without `keepAngles` was recorded before the preference existed: it bends as it
/// did then, whatever the preference is now.
#[test]
fn a_replayed_step_without_keep_angles_bends_as_before() {
    let mut s = session();
    keep_angles(&mut s, true);
    let id = curve(&mut s);
    s.replay("path.reshapeSegment", &json!({"id": id.0, "segment": 0, "t": 0.3, "dx": 10, "dy": -15})).unwrap();
    assert!(!keeps_directions(&subpath(&s, id)));
}

/// The value the preference gave joins the journal entry, so the step plays the same way after the
/// preference is turned off.
#[test]
fn a_journaled_reshape_keeps_the_angles_whatever_the_preference_is_then() {
    let mut s = session();
    keep_angles(&mut s, true);
    let id = curve(&mut s);
    let start = s.journal.len();
    reshape(&mut s, id, json!({}));
    let bent = subpath(&s, id);
    let (cmd, params) = s.journal.since(start).last().cloned().unwrap();
    assert_eq!(params["keepAngles"], json!(true), "{cmd}: journaled");
    s.execute("edit.undo", &json!({})).unwrap();
    keep_angles(&mut s, false);
    s.replay(&cmd, &params).unwrap();
    assert_eq!(subpath(&s, id), bent);
}

/// A Direct Selection drag of the segment, with the preference on, keeps the handles' directions
/// and puts the curve under the pointer (within the damping's small miss), in one undo step.
#[test]
fn a_direct_selection_drag_with_the_preference_on_keeps_the_handle_angles() {
    let mut s = session();
    keep_angles(&mut s, true);
    let id = curve(&mut s);
    let (from, to) = (subpath(&s, id).segment(0).eval(0.4), Point::new(190.0, 200.0));
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("directSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, from.x, from.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, from.x, from.y), v).unwrap();
    let before = history(&s).0;
    s.pointer(&PointerEvent::new(PointerKind::Down, from.x, from.y), v).unwrap();
    for q in [from.midpoint(to), to] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, q.x, q.y), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, to.x, to.y), v).unwrap();
    assert_eq!(history(&s).0, before + 1, "one undo step");
    let sp = subpath(&s, id);
    assert!(keeps_directions(&sp), "{sp:?}");
    let off = sp.segment(0).nearest(to, 1e-9).distance_sq.sqrt();
    assert!(off < 0.05, "the curve is {off} off the pointer");
}

/// A blend's spine shares the bend: with the preference on, its curved segment keeps its handle
/// angles too.
#[test]
fn a_blend_spine_segment_keeps_its_handle_angles() {
    let spine = |s: &Session, g: NodeId| match &s.doc().unwrap().doc.node(g).unwrap().kind {
        NodeKind::Blend { spec, .. } => spec.spine.clone().unwrap().subpaths[0].clone(),
        _ => panic!("not a blend"),
    };
    let directions = |sp: &SubPath| {
        let (a, b) = (sp.anchors[0], sp.anchors[1]);
        let unit = |v: Vec2| v / v.hypot();
        (unit(a.h_out - a.p), unit(b.h_in - b.p))
    };
    for on in [false, true] {
        let mut s = session();
        let rect = |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
        let g = NodeId(s.execute("object.blend.make", &json!({"ids": [a, b], "steps": 1})).unwrap()["id"].as_u64().unwrap());
        // The first bend curves the straight spine, both ways alike; the second keeps its angles
        // only with the preference on.
        s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.3, "dy": 40})).unwrap();
        let before = directions(&spine(&s, g));
        keep_angles(&mut s, on);
        s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.5, "dx": 20, "dy": 10})).unwrap();
        let after = directions(&spine(&s, g));
        let kept = after.0.cross(before.0).abs() < 1e-9 && after.1.cross(before.1).abs() < 1e-9;
        assert_eq!(kept, on, "on {on}: {before:?} {after:?}");
        // `keepAngles` overrides the preference on the spine as on a path, and a value that is not
        // true or false is refused without changing the spine.
        let bent = spine(&s, g);
        let r = s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.5, "dy": 10, "keepAngles": "true"}));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`keepAngles` must be true or false"), "{r:?}");
        assert_eq!(spine(&s, g), bent);
        s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.5, "dx": -15, "dy": 5, "keepAngles": !on})).unwrap();
        let last = directions(&spine(&s, g));
        let kept = last.0.cross(after.0).abs() < 1e-9 && last.1.cross(after.1).abs() < 1e-9;
        assert_eq!(kept, !on, "keepAngles: {}: {after:?} {last:?}", !on);
    }
}

/// On a blend's spine as on a path, the value the preference gave joins the journal, and
/// `perpendicular` (Shift) wins over `keepAngles`.
#[test]
fn a_blend_spine_reshape_journals_keep_angles_and_perpendicular_wins() {
    let mut s = session();
    let rect = |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
    let g = NodeId(s.execute("object.blend.make", &json!({"ids": [a, b], "steps": 1})).unwrap()["id"].as_u64().unwrap());
    let spine = |s: &Session| match &s.doc().unwrap().doc.node(g).unwrap().kind {
        NodeKind::Blend { spec, .. } => spec.spine.clone().unwrap().subpaths[0].clone(),
        _ => panic!("not a blend"),
    };
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.3, "dy": 40})).unwrap();
    keep_angles(&mut s, true);
    let start = s.journal.len();
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "t": 0.5, "dx": 20, "dy": 10})).unwrap();
    let (cmd, params) = s.journal.since(start).last().cloned().unwrap();
    assert_eq!(params["keepAngles"], json!(true), "{cmd}: journaled");
    let p = json!({"id": g.0, "segment": 0, "t": 0.5, "dx": -15, "dy": 5, "perpendicular": true, "keepAngles": true});
    s.execute("object.blend.spine.reshapeSegment", &p).unwrap();
    let sp = spine(&s);
    let (a, b) = (sp.anchors[0], sp.anchors[1]);
    let chord = b.p - a.p;
    let upright = |h: Vec2| h.hypot() > 1e-6 && h.dot(chord).abs() < 1e-9 * h.hypot() * chord.hypot();
    assert!(upright(a.h_out - a.p) && upright(b.h_in - b.p), "Shift stands both handles upright: {a:?} {b:?}");
}

/// Pen borrows Anchor Point for an Alt-drag. Both use the preference, while Shift wins over it.
#[test]
fn pen_alt_and_anchor_point_reshapes_follow_the_preference_unless_shift_is_held() {
    for tool in ["pen", "anchorPoint"] {
        for on in [false, true] {
            for shift in [false, true] {
                let mut s = session();
                keep_angles(&mut s, on);
                let id = curve(&mut s);
                let from = subpath(&s, id).segment(0).eval(0.4);
                let to = from + Vec2::new(10.0, -15.0);
                let original = subpath(&s, id);
                let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
                let mods = Mods { alt: tool == "pen", shift, ..Mods::default() };
                s.select_tool(tool, v).unwrap();
                let before = history(&s).0;
                for (kind, at) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
                    s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(mods), v).unwrap();
                }
                let bent = subpath(&s, id);
                assert_ne!(bent, original, "{tool}, preference {on}, Shift {shift}: reshaped the segment");
                assert_eq!(keeps_directions(&bent), on && !shift, "{tool}, preference {on}, Shift {shift}");
                if shift {
                    let (a, b) = (bent.anchors[0], bent.anchors[1]);
                    assert!(a.h_out.x == a.p.x && b.h_in.x == b.p.x, "{tool}: Shift stands both handles upright");
                }
                assert_eq!(history(&s).0, before + 1, "one undo step");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(subpath(&s, id), original, "Undo restores the segment");
            }
        }
    }
}
