//! Arc Segment Tool Options › Ease Arc Ends Toward the Chord (`easeArcEnds`). With it on, an arc whose slope lies
//! between 0 and ±100 is its quarter-ellipse arc blended with the straight chord between its ends,
//! so an end no longer leaves along its base axis and turns sharply when the arc is shallow or its
//! box is narrow. Off (the default), each end leaves along its base axis.

use craft_geom::{Point, SubPath};
use serde_json::{Value, json};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

use PointerKind::{Down, Drag, Up};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn ease(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "easeArcEnds", "value": on})).unwrap();
}

fn subpath(s: &Session, id: NodeId) -> SubPath {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone()
}

fn arc(s: &mut Session, p: &Value) -> SubPath {
    let id = NodeId(s.execute("shape.arc", p).unwrap()["id"].as_u64().unwrap());
    subpath(s, id)
}

fn with(p: &Value, key: &str, v: Value) -> Value {
    let mut p = p.clone();
    p[key] = v;
    p
}

fn ends(sp: &SubPath) -> Vec<Point> {
    sp.anchors.iter().map(|a| a.p).collect()
}

/// The radius of curvature of the arc segment (the first segment) at its start, or at its end
/// with `at_end`: how sharply it turns there.
fn radius(sp: &SubPath, at_end: bool) -> f64 {
    let (a, b) = (sp.anchors[0], sp.anchors[1]);
    let (p0, p1, p2) = if at_end { (b.p, b.h_in, a.h_out) } else { (a.p, a.h_out, b.h_in) };
    let (d1, d2) = (p1 - p0, p2 - p1);
    d1.hypot().powi(3) / (2.0 / 3.0 * d1.cross(d2).abs())
}

fn sharpest(sp: &SubPath) -> f64 {
    radius(sp, false).min(radius(sp, true))
}

/// A tall, narrow arc (its box 5 wide and 190 high), a wide, flat one with its base along y, a
/// square one at a slope of 10 and a narrow concave one from the dialog's form: off, each turns at
/// an end on a radius far smaller than half of a 24 pt stroke, so the stroke shows a hook there;
/// on, neither end turns that sharply. The arc's anchors stay where they were.
#[test]
fn with_the_preference_on_a_shallow_or_narrow_arc_turns_gently_at_its_ends() {
    let half = 12.0;
    let cases = [
        json!({"x1": 100, "y1": 100, "x2": 105, "y2": 290, "slope": 50}),
        json!({"x1": 100, "y1": 100, "x2": 290, "y2": 105, "slope": 50, "baseAlong": "y"}),
        json!({"x1": 100, "y1": 100, "x2": 200, "y2": 200, "slope": 10}),
        json!({"x": 100, "y": 100, "lengthX": 5, "lengthY": 190, "slope": -50}),
    ];
    for on in [false, true] {
        let mut s = session();
        assert!(!s.prefs.ease_arc_ends, "off by default");
        ease(&mut s, on);
        for p in &cases {
            let sp = arc(&mut s, p);
            assert_eq!(sharpest(&sp) > half, on, "on {on}, {p}: radius {}, {sp:?}", sharpest(&sp));
            let plain = arc(&mut s, &with(p, "easeEnds", json!(false)));
            assert_eq!(ends(&sp), ends(&plain), "on {on}, {p}");
        }
    }
}

/// An eased end leaves between its base axis and the chord: the narrow arc's first handle still
/// points to the right, toward the side the arc bulges, and down toward its other end.
#[test]
fn an_eased_end_leaves_between_its_base_axis_and_the_chord() {
    let mut s = session();
    ease(&mut s, true);
    let sp = arc(&mut s, &json!({"x1": 100, "y1": 100, "x2": 105, "y2": 290, "slope": 50}));
    let v = sp.anchors[0].h_out - sp.anchors[0].p;
    let chord = sp.anchors[1].p - sp.anchors[0].p;
    assert!(v.x > 0.0 && v.y > 0.0, "{v:?}");
    assert!(v.cross(chord) > 0.0, "the handle turns from the chord toward the x axis: {v:?} {chord:?}");
}

/// A slope of ±100 (a quarter ellipse) and of 0 (a straight chord) draw the same arc with the
/// preference on as off, open or closed, in both forms; so does a closed arc at any slope, whose
/// ends are corners with its straight sides.
#[test]
fn a_quarter_ellipse_a_straight_chord_and_a_closed_arc_are_unchanged() {
    let mut s = session();
    ease(&mut s, true);
    for (slope, both) in [(100.0, true), (-100.0, true), (0.0, true), (50.0, false), (-30.0, false)] {
        for closed in [true, false].into_iter().filter(|c| *c || both) {
            for p in
                [json!({"x1": 100, "y1": 100, "x2": 105, "y2": 290}), json!({"x": 100, "y": 100, "lengthX": 80, "lengthY": 40, "baseAlong": "y"})]
            {
                let p = with(&with(&p, "slope", json!(slope)), "closed", json!(closed));
                assert_eq!(arc(&mut s, &p), arc(&mut s, &with(&p, "easeEnds", json!(false))), "{p}");
            }
        }
    }
}

/// `easeEnds` takes the place of the preference either way; anything but true or false is an
/// error, and nothing is drawn and no undo step is added.
#[test]
fn ease_ends_overrides_the_preference_and_must_be_true_or_false() {
    let p = json!({"x1": 100, "y1": 100, "x2": 105, "y2": 290, "slope": 50});
    let mut s = session();
    let plain = arc(&mut s, &p);
    let eased = arc(&mut s, &with(&p, "easeEnds", json!(true)));
    assert_ne!(plain, eased);
    ease(&mut s, true);
    assert_eq!(arc(&mut s, &p), eased);
    assert_eq!(arc(&mut s, &with(&p, "easeEnds", json!(false))), plain);
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = (objects(&s), undo(&s));
    for bad in [json!("true"), json!(1), Value::Null] {
        let r = s.execute("shape.arc", &with(&p, "easeEnds", bad.clone()));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`easeEnds` must be true or false"), "{bad}: {r:?}");
        assert_eq!((objects(&s), undo(&s)), before, "{bad}");
    }
}

/// An Arc tool drag follows the preference: a tall, narrow drag at the tool's slope of 50 still
/// runs from the press to the pointer, and with the preference on its ends turn gently.
#[test]
fn an_arc_tool_drag_follows_the_preference() {
    for on in [false, true] {
        let mut s = session();
        ease(&mut s, on);
        s.select_tool("arc", ViewInfo::default()).unwrap();
        for (k, x, y) in [(Down, 100.0, 100.0), (Drag, 103.0, 200.0), (Drag, 105.0, 290.0), (Up, 105.0, 290.0)] {
            s.pointer(&PointerEvent::new(k, x, y).with_mods(Mods::default()), ViewInfo { smart_guides: false, ..ViewInfo::default() }).unwrap();
        }
        let id = *s.doc().unwrap().selection.objects.first().unwrap();
        let sp = subpath(&s, id);
        assert_eq!(ends(&sp), [Point::new(100.0, 100.0), Point::new(105.0, 290.0)], "on {on}");
        assert_eq!(sharpest(&sp) > 12.0, on, "on {on}: radius {}", sharpest(&sp));
    }
}

/// With Real-time Drawing and Editing off, the outline an Arc tool drag shows follows a change of
/// the preference made while the drag is held, and the release draws the arc it showed last.
#[test]
fn a_deferred_arc_outline_follows_a_preference_change_during_the_drag() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    s.select_tool("arc", ViewInfo::default()).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let outline = |s: &mut Session| -> Vec<String> {
        s.overlays(view).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Path { .. })).map(|o| format!("{o:?}")).collect()
    };
    for (k, x, y) in [(Down, 100.0, 100.0), (Drag, 103.0, 200.0), (Drag, 105.0, 290.0)] {
        s.pointer(&PointerEvent::new(k, x, y), view).unwrap();
    }
    let plain = outline(&mut s);
    assert!(!plain.is_empty(), "the drag shows an outline");
    ease(&mut s, true);
    let eased = outline(&mut s);
    assert!(!eased.is_empty(), "the drag still shows an outline");
    assert_ne!(eased, plain, "the outline is measured again under the new preference");
    s.pointer(&PointerEvent::new(Up, 105.0, 290.0), view).unwrap();
    let id = *s.doc().unwrap().selection.objects.first().unwrap();
    assert!(sharpest(&subpath(&s, id)) > 12.0, "the release draws the eased arc");
}

/// An arc drawn on an active perspective plane, by an Arc tool drag or by `perspective.draw` named
/// directly, is journaled as `perspective.draw` with the arc's `easeEnds`, taken from the
/// preference, in its params, so replaying the step draws the arc that was drawn.
#[test]
fn an_arc_drawn_in_perspective_records_the_preference() {
    for on in [false, true] {
        let mut s = session();
        ease(&mut s, on);
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
        s.select_tool("arc", ViewInfo::default()).unwrap();
        for (k, x, y) in [(Down, 100.0, 100.0), (Drag, 103.0, 200.0), (Up, 105.0, 290.0)] {
            s.pointer(&PointerEvent::new(k, x, y), ViewInfo { smart_guides: false, ..ViewInfo::default() }).unwrap();
        }
        let direct = json!({"command": "shape.arc", "params": {"x1": 100, "y1": 100, "x2": 105, "y2": 290, "slope": 50}});
        s.execute("perspective.draw", &direct).unwrap();
        let n = s.journal.len();
        for (cmd, params) in s.journal.since(n - 2) {
            assert_eq!((cmd.as_str(), &params["command"]), ("perspective.draw", &json!("shape.arc")), "on {on}");
            assert_eq!(params["params"]["easeEnds"], json!(on), "on {on}: {params}");
        }
    }
}

/// A saved step without `easeEnds` was recorded before the preference existed: it draws as it did
/// then, whatever the preference is now.
#[test]
fn a_replayed_arc_without_ease_ends_draws_as_before() {
    let p = json!({"x1": 100, "y1": 100, "x2": 105, "y2": 290, "slope": 50});
    let mut s = session();
    let plain = arc(&mut s, &p);
    ease(&mut s, true);
    let id = NodeId(s.replay("shape.arc", &p).unwrap()["id"].as_u64().unwrap());
    assert_eq!(subpath(&s, id), plain);
}

/// The commands an `action.batch` call hands in run as new commands: an arc step without
/// `easeEnds` follows the preference, one with it keeps it, and an invalid value fails the step.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_batched_arc_follows_the_preference_and_its_ease_ends() {
    let p = json!({"x1": 100, "y1": 100, "x2": 105, "y2": 290, "slope": 50});
    let mut s = session();
    s.execute("dataset.new", &json!({"name": "One"})).unwrap();
    let plain = arc(&mut s, &p);
    ease(&mut s, true);
    let eased = arc(&mut s, &p);
    let batch = s
        .execute(
            "action.batch",
            &json!({"source": "datasets", "commands": [
                {"command": "shape.arc", "params": p},
                {"command": "shape.arc", "params": with(&p, "easeEnds", json!(false))}
            ]}),
        )
        .unwrap();
    assert_eq!(batch["failed"], 0, "{batch}");
    let results = &batch["processed"][0]["result"]["results"];
    let batched = |i: usize| subpath(&s, NodeId(results[i]["id"].as_u64().unwrap()));
    assert_eq!(batched(0), eased);
    assert_eq!(batched(1), plain);

    let invalid = s
        .execute("action.batch", &json!({"source": "datasets", "commands": [{"command": "shape.arc", "params": with(&p, "easeEnds", Value::Null)}]}))
        .unwrap();
    assert!(invalid["processed"][0]["error"].as_str().unwrap_or_default().contains("`easeEnds` must be true or false"), "{invalid}");
}
