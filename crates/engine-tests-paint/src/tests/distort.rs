//! Width points, Liquify, Puppet Warp and Perspective Grid commands and tools.

use craft_geom::{PathData, Point, Rect, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn line(s: &mut Session) -> NodeId {
    let r = s.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 500, "y2": 300})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [id.0], "weight": 10})).unwrap();
    id
}

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

fn profile(s: &Session, id: NodeId) -> Option<Vec<(f64, f64, f64)>> {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile.as_ref().map(|p| p.points.clone())
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// How many steps there are to undo and to redo, and whether the document has unsaved changes.
fn history(s: &Session) -> (usize, usize, bool) {
    let st = s.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}

/// Leave a step to redo (a rectangle drawn and undone, which keeps the selection) and mark the
/// document saved.
fn with_a_step_to_redo(s: &mut Session) {
    rect(s, 700.0, 500.0, 10.0, 10.0);
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
}

fn gesture(s: &mut Session, tool: &str, pts: &[(f64, f64)], mods: Mods) {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    for (i, (x, y)) in pts.iter().enumerate() {
        let kind = if i == 0 {
            PointerKind::Down
        } else if i == pts.len() - 1 {
            PointerKind::Up
        } else {
            PointerKind::Drag
        };
        s.pointer(&PointerEvent::new(kind, *x, *y).with_mods(mods), v).unwrap();
    }
}

fn close(a: Point, b: Point, tol: f64) -> bool {
    a.distance(b) <= tol
}

/// `cmd` with `p` fails with the error for `key`, which `p` gives as something other than true or false.
fn refuses_non_boolean(s: &mut Session, cmd: &str, p: &serde_json::Value, key: &str) {
    let r = s.execute(cmd, p);
    let want = format!("`{key}` must be true or false");
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
}

/// Values for an on/off param that are not true, false or null.
fn not_booleans() -> [serde_json::Value; 4] {
    [json!("true"), json!(1), json!("false"), json!([true])]
}

// ---------- width ----------

#[test]
fn width_point_set_creates_profile_and_undoes() {
    let mut s = session();
    let id = line(&mut s);
    let n = undo_len(&s);
    let r = s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.5, "left": 10, "right": 5})).unwrap();
    assert_eq!(r["index"], json!(1));
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 1.0, 1.0), (0.5, 2.0, 1.0), (1.0, 1.0, 1.0)]);
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(profile(&s, id), None);
}

#[test]
fn width_point_move_and_remove() {
    let mut s = session();
    let id = line(&mut s);
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.5, "left": 10, "right": 10})).unwrap();
    let r = s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 10, "right": 10, "index": 1})).unwrap();
    assert_eq!(r["index"], json!(1));
    assert_eq!(profile(&s, id).unwrap()[1], (0.25, 2.0, 2.0));
    assert_eq!(profile(&s, id).unwrap().len(), 3);
    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 1})).unwrap();
    assert_eq!(profile(&s, id).unwrap().len(), 2);
    assert!(s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 7})).is_err());
    assert!(s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.5, "left": -1, "right": 1})).is_err());
}

#[test]
fn width_profile_set_and_clear() {
    let mut s = session();
    let id = line(&mut s);
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[1, 0, 0], [0, 0.5, 0.5]]})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 0.5, 0.5), (1.0, 0.0, 0.0)]);
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": null})).unwrap();
    assert_eq!(profile(&s, id), None);
}

/// Width Profile refuses a point with a place or width given as text, null or another value that is
/// not a number, such as `[0.5, "1", 2, 2]`, and leaves the profile and the undo history as they were.
#[test]
fn width_profile_set_refuses_a_width_given_as_text() {
    let mut s = session();
    let id = line(&mut s);
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [1, 1, 1]]})).unwrap();
    let before = (profile(&s, id), undo_len(&s));
    for points in [json!([[0.5, "1", 2, 2]]), json!([[0.5, 1, 2, "3"]]), json!([[0.5, null, 2, 2]]), json!([[true, 0.5, 2, 2]])] {
        let r = s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points}));
        let want = "points must be [t, left, right] with non-negative widths";
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{points}: {r:?}");
        assert_eq!((profile(&s, id), undo_len(&s)), before, "{points}");
    }
}

#[test]
fn width_tool_gesture_is_one_undo_step() {
    let mut s = session();
    let id = line(&mut s);
    let n = undo_len(&s);
    gesture(&mut s, "width", &[(300.0, 301.0), (300.0, 310.0), (300.0, 320.0)], Mods::default());
    let p = profile(&s, id).unwrap();
    assert_eq!(p.len(), 3);
    // The last drag sample (10 pt from the path) sets both sides: factor 10 / (10 / 2) = 2.
    assert!((p[1].0 - 0.5).abs() < 1e-3 && (p[1].1 - 2.0).abs() < 1e-6 && (p[1].2 - 2.0).abs() < 1e-6, "{p:?}");
    assert_eq!(undo_len(&s), n + 1);
    // Delete removes the selected width point.
    s.tool_key(ToolKey::Delete, Mods::default(), ViewInfo::default()).unwrap();
    assert_eq!(profile(&s, id).unwrap().len(), 2);
}

/// Width Point with the place and widths a point has already (given its index, or at its place, with
/// Adjust Adjoining Width Points, or as Width Point Edit gives back the widths it shows), Copy Width
/// Point onto the side of a discontinuous point that has its widths already, and Width Profile with
/// the profile the strokes have already (or null for a uniform stroke and for art with no stroke)
/// record no undo step: the step to redo stays and the document stays unmodified.
#[test]
fn width_commands_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let id = line(&mut s);
    let uniform = line(&mut s);
    let r = rect(&mut s, 100.0, 400.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    // Points 1 and 2 make a discontinuous point at 0.5 whose sides are both 2 pt and 3 pt wide
    // (point 1 copied onto its own place), and point 3 is at 0.75.
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.5, "left": 2, "right": 3})).unwrap();
    s.execute("stroke.widthPoint.copy", &json!({"id": id.0, "index": 1, "t": 0.5})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.75, "left": 4, "right": 4})).unwrap();
    let points = profile(&s, id).unwrap();
    assert_eq!(points, vec![(0.0, 1.0, 1.0), (0.5, 0.4, 0.6), (0.5, 0.4, 0.6), (0.75, 0.8, 0.8), (1.0, 1.0, 1.0)]);
    // Width Point Edit shows a width as its factor times half the weight (5 pt) and gives that back.
    // For this factor the round trip changes the last bit.
    let dragged = line(&mut s);
    let f = 1.8822996672167678;
    assert_ne!(f * 5.0 / 5.0, f);
    s.execute("stroke.widthProfile.set", &json!({"ids": [dragged.0], "points": [[0, 1, 1], [0.5, f, f], [1, 1, 1]]})).unwrap();
    with_a_step_to_redo(&mut s);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
    let calls = [
        ("stroke.widthPoint.set", json!({"id": id.0, "index": 1, "t": 0.5, "left": 2, "right": 3}), json!({"index": 1})),
        ("stroke.widthPoint.set", json!({"id": id.0, "t": 0.75, "left": 4, "right": 4}), json!({"index": 3})),
        // Adjust Adjoining multiplies point 2's 0.4 by 0.8 and divides the product by 0.8, which
        // gives 0.4000000000000001.
        ("stroke.widthPoint.set", json!({"id": id.0, "index": 3, "t": 0.75, "left": 4, "right": 4, "adjustAdjoining": true}), json!({"index": 3})),
        ("stroke.widthPoint.set", json!({"id": dragged.0, "index": 1, "t": 0.5, "left": f * 5.0, "right": f * 5.0}), json!({"index": 1})),
        ("stroke.widthPoint.copy", json!({"id": id.0, "index": 2, "t": 0.5}), json!({"index": 2})),
        ("stroke.widthProfile.set", json!({"ids": [id.0], "points": points}), json!(null)),
        ("stroke.widthProfile.set", json!({"ids": [uniform.0, group.0], "points": null}), json!(null)),
    ];
    for (c, p, reply) in calls {
        assert_eq!(s.execute(c, &p).unwrap(), reply, "{c} {p}");
        assert_eq!(history(&s), before, "{c} {p}");
        assert_eq!(profile(&s, id).unwrap(), points, "{c} {p}");
        assert_eq!(s.journal.last().unwrap().0, c);
    }
    assert_eq!(profile(&s, dragged).unwrap()[1], (0.5, f, f));
    // Other widths are one undo step, and they clear Redo.
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 1, "t": 0.5, "left": 3, "right": 3})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true));
}

/// Width Point refuses an `adjustAdjoining` given as text or as another value that is not true or
/// false, for a new point and for a point given by its index: the profile and the undo history stay
/// as they were; so does a null. Left out, the points either side keep their widths.
#[test]
fn width_point_set_refuses_adjust_adjoining_given_as_text() {
    let mut s = session();
    let id = line(&mut s);
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.5, "left": 10, "right": 10})).unwrap();
    let before = (profile(&s, id), undo_len(&s));
    for v in not_booleans() {
        let added = json!({"id": id.0, "t": 0.25, "left": 4, "right": 4, "adjustAdjoining": v});
        refuses_non_boolean(&mut s, "stroke.widthPoint.set", &added, "adjustAdjoining");
        let moved = json!({"id": id.0, "index": 1, "t": 0.5, "left": 4, "right": 4, "adjustAdjoining": v});
        refuses_non_boolean(&mut s, "stroke.widthPoint.set", &moved, "adjustAdjoining");
        assert_eq!((profile(&s, id), undo_len(&s)), before, "{v}");
    }
    let null = json!({"id": id.0, "t": 0.25, "left": 4, "right": 4, "adjustAdjoining": null});
    refuses_non_boolean(&mut s, "stroke.widthPoint.set", &null, "adjustAdjoining");
    assert_eq!((profile(&s, id), undo_len(&s)), before);
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 4, "right": 4})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 1.0, 1.0), (0.25, 0.8, 0.8), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)]);
}

// ---------- liquify ----------

fn warp_params() -> serde_json::Value {
    json!({"tool": "warp", "points": [[300, 150], [340, 150], [380, 150]], "diameter": 100, "intensity": 100})
}

#[test]
fn liquify_is_deterministic_and_localized() {
    let run = || {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
        let b = rect(&mut s, 500.0, 400.0, 100.0, 100.0);
        s.execute("select.all", &json!({})).unwrap();
        s.execute("object.liquify", &warp_params()).unwrap();
        (path(&s, a), path(&s, b))
    };
    let (a1, b1) = run();
    let (a2, b2) = run();
    assert_eq!(a1, a2);
    assert_eq!(b1, b2);
    // The far rectangle is untouched; the right edge of the first bulged right near y = 150.
    assert_eq!(b1.bounds().unwrap(), Rect::new(500.0, 400.0, 600.0, 500.0));
    let bb = a1.bounds().unwrap();
    assert!(bb.x1 > 320.0 && bb.x0 == 100.0 && bb.y1 == 300.0, "{bb:?}");
    assert!(a1.anchor_count() > 4);
}

#[test]
fn liquify_without_selection_hits_paths_under_the_brush() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let b = rect(&mut s, 500.0, 400.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let r = s.execute("object.liquify", &json!({"tool": "pucker", "points": [[550, 450]], "diameter": 150, "intensity": 1})).unwrap();
    assert_eq!(r["ids"], json!([b.0]));
    assert_eq!(path(&s, a).bounds().unwrap(), Rect::new(100.0, 100.0, 300.0, 300.0));
    assert!(path(&s, b).bounds().unwrap().width() < 100.0);
}

/// The warning about objects under the brush that Liquify leaves as they are names their count
/// with the matching noun and verb.
#[test]
fn liquify_warns_about_one_or_several_skipped_objects() {
    let mut s = session();
    let text =
        |s: &mut Session, x: i32| s.execute("text.create", &json!({"x": x, "y": 460, "text": "Hi", "size": 24})).unwrap()["id"].as_u64().unwrap();
    let pucker = json!({"tool": "pucker", "points": [[550, 450]], "diameter": 150, "intensity": 1});
    let first = text(&mut s, 520);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let r = s.execute("object.liquify", &pucker).unwrap();
    assert_eq!(r["skipped"], json!([first]));
    assert_eq!(r["warning"], "Pucker left 1 object under the brush as it was (type): it reshapes paths only");
    let second = text(&mut s, 560);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let r = s.execute("object.liquify", &pucker).unwrap();
    assert_eq!(r["skipped"], json!([first, second]));
    assert_eq!(r["warning"], "Pucker left 2 objects under the brush as they were (type): it reshapes paths only");
}

/// With nothing selected, a stroke leaves the art on a locked artboard as it is.
#[test]
fn liquify_without_selection_leaves_the_art_on_a_locked_artboard() {
    let mut s = session();
    let b = rect(&mut s, 500.0, 400.0, 100.0, 100.0);
    s.execute("artboard.new", &json!({"x": 450, "y": 350, "width": 300, "height": 300})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let pucker = json!({"tool": "pucker", "points": [[550, 450]], "diameter": 150, "intensity": 1});
    let r = s.execute("object.liquify", &pucker);
    assert_eq!(path(&s, b).bounds().unwrap(), Rect::new(500.0, 400.0, 600.0, 500.0), "{r:?}");
    s.execute("artboard.setProps", &json!({"index": 1, "locked": false})).unwrap();
    s.execute("object.liquify", &pucker).unwrap();
    assert!(path(&s, b).bounds().unwrap().width() < 100.0, "unlocked");
}

#[test]
fn liquify_tool_replays_from_the_journal() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let n = undo_len(&s);
    s.select_tool("twirl", ViewInfo::default()).unwrap();
    s.set_tool_option("diameter", &json!(120));
    gesture(&mut s, "twirl", &[(300.0, 200.0), (302.0, 210.0), (305.0, 220.0), (305.0, 230.0)], Mods::default());
    assert_eq!(undo_len(&s), n + 1);
    let after = path(&s, a);
    assert_ne!(after, path(&session_with_rect(), a));
    let (cmd, params) = s.journal.last().unwrap().clone();
    assert_eq!(cmd, "object.liquify");
    let mut t = session_with_rect();
    t.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    t.execute(&cmd, &params).unwrap();
    assert_eq!(path(&t, a), after);
}

/// `cmd` with `p` fails with the error for `key`, which `p` gives as something other than a number.
fn refuses_non_number(s: &mut Session, cmd: &str, p: &serde_json::Value, key: &str) {
    let r = s.execute(cmd, p);
    let want = format!("`{key}` must be a number, not {}", p[key]);
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
}

/// Liquify refuses a brush size, angle, intensity, detail, simplify, rate, complexity or wrinkle
/// amount given as text or as another value that is not a number, with the tool that uses the key and
/// with one that does not: the path and the undo history stay as they were; so does a null.
#[test]
fn liquify_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = (path(&s, a), undo_len(&s));
    let with = |tool: &str, key: &str, v: serde_json::Value| {
        let mut p = warp_params();
        p["tool"] = json!(tool);
        p[key] = v;
        (key.to_string(), p)
    };
    let calls = [
        with("warp", "diameter", json!("40")),
        with("warp", "width", json!("80")),
        with("pucker", "height", json!([80])),
        with("twirl", "angle", json!("45")),
        with("bloat", "intensity", json!("80%")),
        with("warp", "detail", json!(true)),
        with("warp", "simplify", json!("50")),
        with("twirl", "rate", json!("90")),
        with("crystallize", "complexity", json!("3")),
        with("wrinkle", "horizontal", json!("50")),
        with("wrinkle", "vertical", json!({"value": 50})),
        with("warp", "complexity", json!("3")),
    ];
    for (key, p) in calls {
        refuses_non_number(&mut s, "object.liquify", &p, &key);
        assert_eq!((path(&s, a), undo_len(&s)), before, "{p}");
    }
    let mut p = warp_params();
    p["diameter"] = json!(null);
    refuses_non_number(&mut s, "object.liquify", &p, "diameter");
    assert_eq!((path(&s, a), undo_len(&s)), before, "{p}");
    let mut p = warp_params();
    p.as_object_mut().unwrap().remove("diameter");
    p.as_object_mut().unwrap().remove("intensity");
    assert_eq!(s.execute("object.liquify", &p).unwrap()["ids"], json!([a.0]));
    assert_eq!(undo_len(&s), before.1 + 1);
}

/// A Liquify stroke that reshapes no path (the brush reaches none) records no undo step, run as a
/// command or dragged with the tool, and the command replies with no ids.
#[test]
fn liquify_that_reshapes_no_path_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    with_a_step_to_redo(&mut s);
    let before = history(&s);
    let r = s.execute("object.liquify", &json!({"tool": "warp", "points": [[600, 450], [640, 450]], "diameter": 50})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert_eq!(history(&s), before, "object.liquify");
    gesture(&mut s, "warp", &[(600.0, 450.0), (620.0, 450.0), (640.0, 450.0)], Mods::default());
    assert_eq!(s.journal.last().unwrap().0, "object.liquify");
    assert_eq!(history(&s), before, "a Warp tool drag");
    assert_eq!(path(&s, a).bounds().unwrap(), Rect::new(100.0, 100.0, 300.0, 300.0));
}

/// Liquify refuses a `usePressure`, `simplifyOn`, `affectAnchors`, `affectIn` or `affectOut` given as
/// text or as another value that is not true or false, whichever tool it is given with: the path and
/// the undo history stay as they were; so does a null.
#[test]
fn liquify_refuses_a_boolean_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = (path(&s, a), undo_len(&s));
    let crystallize = json!({"tool": "crystallize", "points": [[300, 150]], "diameter": 100, "intensity": 100});
    let keys = [("usePressure", warp_params()), ("simplifyOn", warp_params()), ("affectAnchors", crystallize.clone())];
    let keys = keys.into_iter().chain([("affectIn", crystallize.clone()), ("affectOut", crystallize), ("affectOut", warp_params())]);
    for (key, mut p) in keys {
        for v in not_booleans() {
            p[key] = v;
            refuses_non_boolean(&mut s, "object.liquify", &p, key);
        }
    }
    assert_eq!((path(&s, a), undo_len(&s)), before, "nothing changed");
    let mut p = warp_params();
    p["usePressure"] = json!(null);
    refuses_non_boolean(&mut s, "object.liquify", &p, "usePressure");
    let p = warp_params();
    assert_eq!(s.execute("object.liquify", &p).unwrap()["ids"], json!([a.0]));
    assert_eq!(undo_len(&s), before.1 + 1);
}

fn session_with_rect() -> Session {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s
}

// ---------- puppet warp ----------

#[test]
fn puppet_warp_satisfies_pins_and_keeps_area() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 100.0);
    let n = undo_len(&s);
    s.execute("object.puppetWarp", &json!({"id": a.0, "pins": [[120, 150], [250, 150], [380, 150]], "moved": [[120, 150], [250, 150], [370, 90]]}))
        .unwrap();
    let p = path(&s, a);
    let area0 = 300.0 * 100.0;
    let area1 = p.to_bezpath().area().abs();
    assert!((area1 / area0 - 1.0).abs() < 0.08, "area {area1}");
    // The pinned left end stays; the right end rose.
    let bb = p.bounds().unwrap();
    assert!((bb.x0 - 100.0).abs() < 6.0, "{bb:?}");
    assert!(bb.y0 < 80.0, "{bb:?}");
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, a).bounds().unwrap(), Rect::new(100.0, 100.0, 400.0, 200.0));
    assert!(s.execute("object.puppetWarp", &json!({"id": a.0, "pins": [[1, 1]], "moved": []})).is_err());
}

/// Puppet Warp warps an object listed twice in `ids` as far as one listed once. With `rest`, the
/// second warp starts from the rest shape the pins of the first one keep.
#[test]
fn puppet_warp_warps_an_object_listed_twice_once() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 100.0);
    let mut warp = |ids: &[u64], rest: bool, undo: bool| {
        let pins = json!([[120, 150], [250, 150], [380, 150]]);
        let params = json!({"ids": ids, "rest": rest, "pins": pins, "moved": [[120, 150], [250, 150], [370, 90]]});
        let r = s.execute("object.puppetWarp", &params).unwrap();
        assert_eq!(r["ids"], json!([a.0]));
        let warped = path(&s, a);
        if undo {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        warped
    };
    let once = warp(&[a.0], false, true);
    assert_eq!(warp(&[a.0, a.0], false, true), once);
    let from_rest = warp(&[a.0], true, false);
    assert_eq!(warp(&[a.0, a.0], true, false), from_rest, "warps from the rest shape do not add up");
}

/// Puppet Warp and Puppet Warp Pins refuse an `expand` given as text or as another value that is not
/// a number, and Puppet Warp refuses an angle that is not a number or null, such as "90": the art and
/// the undo history stay as they were; so does a null `expand`.
#[test]
fn puppet_warp_refuses_a_number_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 100.0);
    let before = (path(&s, a), undo_len(&s));
    let with = |key: &str, v: serde_json::Value| {
        let mut p = json!({"id": a.0, "pins": [[120, 150], [380, 150]], "moved": [[120, 150], [370, 90]]});
        p[key] = v;
        p
    };
    refuses_non_number(&mut s, "object.puppetWarp", &with("expand", json!("5")), "expand");
    refuses_non_number(&mut s, "object.puppetWarp", &with("expand", json!([5])), "expand");
    refuses_non_number(&mut s, "object.puppetWarp", &with("expand", json!(null)), "expand");
    refuses_non_number(&mut s, "object.puppetWarp.pins", &json!({"id": a.0, "expand": "5"}), "expand");
    for angles in [json!(["90", null]), json!([null, true])] {
        let r = s.execute("object.puppetWarp", &with("angles", angles.clone()));
        let want = "angles must be a list as long as pins (degrees or null)";
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{angles}: {r:?}");
    }
    assert_eq!((path(&s, a), undo_len(&s)), before);
    s.execute("object.puppetWarp", &json!({"id": a.0, "pins": [[120, 150], [380, 150]], "moved": [[120, 150], [370, 90]]})).unwrap();
    assert_eq!(undo_len(&s), before.1 + 1);
}

#[test]
fn puppet_tool_drag_warps_selection() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("puppetWarp", v).unwrap();
    // The automatic pins show at once, one in the middle of each end: drag the right end's up.
    let pins = s.execute("object.puppetWarp.pins", &json!({})).unwrap()["moved"].clone();
    let right = pins
        .as_array()
        .unwrap()
        .iter()
        .map(|q| (q[0].as_f64().unwrap(), q[1].as_f64().unwrap()))
        .fold((0.0, 0.0), |a, q| if q.0 > a.0 { q } else { a });
    assert!(right.0 > 350.0, "{pins}");
    let n = undo_len(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, right.0, right.1), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, right.0, right.1 - 30.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, right.0, right.1 - 30.0), v).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.journal.last().unwrap().0, "object.puppetWarp");
    assert!(path(&s, a).bounds().unwrap().y0 < 95.0);
}

/// Puppet Warp with the pins the art holds already (as object.puppetWarp.pins lists them), and
/// Puppet Warp with every pin left where it is and turning the art by 0° or free, record no undo
/// step and leave the art as it is: a live shape stays live.
#[test]
fn puppet_warp_that_moves_nothing_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 100.0);
    let b = rect(&mut s, 100.0, 300.0, 300.0, 100.0);
    // The automatic pins, the right end's moved up 30 pt, warp the art in one undo step.
    let mut p = s.execute("object.puppetWarp.pins", &json!({"id": a.0})).unwrap();
    let moved = p["moved"].as_array().unwrap();
    let right = (0..moved.len()).max_by(|&i, &j| moved[i][0].as_f64().unwrap().total_cmp(&moved[j][0].as_f64().unwrap())).unwrap();
    let y = p["moved"][right][1].as_f64().unwrap();
    p["moved"][right][1] = json!(y - 30.0);
    let undo = undo_len(&s);
    s.execute("object.puppetWarp", &p).unwrap();
    assert_eq!(undo_len(&s), undo + 1);
    with_a_step_to_redo(&mut s);
    let before = history(&s);
    let pins = json!([[120, 350], [250, 350]]);
    assert_eq!(s.execute("object.puppetWarp", &json!({"id": b.0, "pins": pins, "moved": pins})).unwrap(), json!({"ids": [b.0]}));
    let live = matches!(s.doc().unwrap().doc.node(b).unwrap().kind, NodeKind::Path { live: Some(_), .. });
    assert_eq!((history(&s), live), (before, true), "a live shape with its pins left where they are");
    let held = s.execute("object.puppetWarp.pins", &json!({"id": a.0})).unwrap();
    assert_eq!(held["auto"], json!(false));
    let warped = path(&s, a);
    let still = json!({"id": a.0, "pins": [[120, 150], [250, 150]], "moved": [[120, 150], [250, 150]], "angles": [null, 0]});
    for p in [held, still] {
        assert_eq!(s.execute("object.puppetWarp", &p).unwrap(), json!({"ids": [a.0]}), "{p}");
        assert_eq!(history(&s), before, "{p}");
        assert_eq!(path(&s, a), warped, "{p}");
    }
}

/// Puppet Warp refuses a `rest` given as text or as another value that is not true or false: the art
/// and the undo history stay as they were; so does a null.
#[test]
fn puppet_warp_refuses_rest_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 100.0);
    let before = (path(&s, a), undo_len(&s));
    let warp = |rest| json!({"id": a.0, "pins": [[120, 150], [250, 150], [380, 150]], "moved": [[120, 150], [250, 150], [370, 90]], "rest": rest});
    for v in not_booleans().into_iter().chain([json!(null)]) {
        refuses_non_boolean(&mut s, "object.puppetWarp", &warp(v), "rest");
    }
    assert_eq!((path(&s, a), undo_len(&s)), before, "nothing changed");
    let mut p = warp(json!(false));
    p.as_object_mut().unwrap().remove("rest");
    s.execute("object.puppetWarp", &p).unwrap();
    assert_eq!(undo_len(&s), before.1 + 1);
    assert!(path(&s, a).bounds().unwrap().y0 < 80.0);
}

// ---------- perspective ----------

fn grid(s: &Session) -> PerspectiveGrid {
    PerspectiveGrid::from_doc(&s.doc().unwrap().doc).unwrap()
}

#[test]
fn grid_show_and_plane_are_view_state() {
    let mut s = session();
    let n = undo_len(&s);
    assert_eq!(s.execute("perspective.grid.show", &json!({})).unwrap(), json!({"visible": true}));
    s.execute("perspective.plane.set", &json!({"plane": "ground"})).unwrap();
    assert_eq!(grid(&s).plane, Plane::Ground);
    assert_eq!(undo_len(&s), n);
    assert_eq!(s.execute("perspective.grid.show", &json!({})).unwrap(), json!({"visible": false}));
    assert!(s.execute("perspective.plane.set", &json!({"plane": "up"})).is_err());
    let ov = s.overlays(ViewInfo::default());
    assert!(ov.is_empty(), "hidden grid draws nothing with the selection tool");
    s.select_tool("perspectiveGrid", ViewInfo::default()).unwrap();
    assert!(s.overlays(ViewInfo::default()).len() > 20);
}

#[test]
fn the_grid_hides_while_a_perspective_tool_is_chosen() {
    // #321: choosing the Perspective Grid tool showed the grid for good.
    let mut s = session();
    let v = ViewInfo::default();
    for tool in ["perspectiveGrid", "perspectiveSelection"] {
        s.select_tool(tool, v).unwrap();
        assert!(s.overlays(v).len() > 20, "{tool}");
        let n = undo_len(&s);
        assert_eq!(s.execute("perspective.grid.show", &json!({})).unwrap(), json!({"visible": false}));
        assert!(s.overlays(v).is_empty(), "{tool}: the hidden grid still draws");
        assert_eq!(undo_len(&s), n);
        // Choosing the tool again shows it again.
        s.select_tool(tool, v).unwrap();
        assert!(s.overlays(v).len() > 20, "{tool}");
        s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
        s.select_tool("selection", v).unwrap();
    }
}

#[test]
fn a_hidden_grid_stays_hidden_back_from_a_temporary_tool() {
    // Cmd-dragging with a perspective tool borrows the Selection tool; going back to the
    // perspective tool is not choosing it, so the grid hidden meanwhile stays hidden.
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("perspectiveGrid", v).unwrap();
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    s.switch_tool("selection", v).unwrap();
    s.switch_tool("perspectiveGrid", v).unwrap();
    assert!(s.overlays(v).is_empty());
    s.select_tool("selection", v).unwrap();
    s.select_tool("perspectiveGrid", v).unwrap();
    assert!(s.overlays(v).len() > 20, "choosing it shows the grid");
}

#[test]
fn grid_preset_and_set_are_undoable() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 3})).unwrap();
    assert_eq!(grid(&s).kind, 3);
    s.execute("perspective.grid.set", &json!({"cell": 40, "horizon": 200})).unwrap();
    assert_eq!((grid(&s).cell, grid(&s).horizon), (40.0, 200.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(grid(&s).kind, 3);
    assert_ne!(grid(&s).cell, 40.0);
    assert!(s.execute("perspective.grid.set", &json!({"distance": 0})).is_err());
    assert!(s.execute("perspective.grid.preset", &json!({"kind": 4})).is_err());
    // The grid is saved with the document.
    let saved = serde_json::to_value(&*s.doc().unwrap().doc).unwrap();
    assert_eq!(saved["unknown"]["perspectiveGrid"]["kind"], json!(3));
}

#[test]
fn attach_projects_onto_the_plane_and_releases() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let a = rect(&mut s, 450.0, 300.0, 100.0, 100.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    let g = grid(&s);
    assert_eq!(g.attached_plane(a), Some(Plane::Right));
    // Every anchor lies on the plane: its plane coordinates form an axis-aligned rectangle.
    let p = path(&s, a);
    let q: Vec<Point> = p.anchors().map(|(_, _, an)| g.to_plane(Plane::Right, an.p).unwrap()).collect();
    let xs: Vec<f64> = q.iter().map(|v| v.x).collect();
    let ys: Vec<f64> = q.iter().map(|v| v.y).collect();
    for v in &q {
        assert!(xs.iter().filter(|x| (*x - v.x).abs() < 1e-6).count() == 2 && ys.iter().filter(|y| (*y - v.y).abs() < 1e-6).count() == 2, "{q:?}");
    }
    // The top-left corner stays, and the square stays a square on the plane.
    assert!(p.anchors().any(|(_, _, an)| close(an.p, Point::new(450.0, 300.0), 1e-6)));
    let span = |v: &[f64]| v.iter().copied().fold(f64::MIN, f64::max) - v.iter().copied().fold(f64::MAX, f64::min);
    assert!((span(&xs) - span(&ys)).abs() < 1e-6 * span(&xs), "{q:?}");
    s.execute("perspective.release", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(grid(&s).attached_plane(a), None);
    assert_eq!(path(&s, a), p);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, a).bounds().unwrap(), Rect::new(450.0, 300.0, 550.0, 400.0));
}

/// The plane-space bounds of the anchors of every path in `id`, on `plane`.
fn plane_bounds_of(s: &Session, id: NodeId, plane: Plane) -> Rect {
    let g = grid(s);
    let mut pts = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |c| {
        if let Some(p) = c.path_data() {
            pts.extend(p.anchors().map(|(_, _, an)| g.to_plane(plane, an.p).unwrap()));
        }
    });
    pts.iter().fold(Rect::from_points(pts[0], pts[0]), |r, p| r.union_pt(*p))
}

/// A wide, short box keeps its proportions on each plane: its top stays above its bottom, its left
/// stays left of its right, and its top-left corner stays where it is.
#[test]
fn attach_keeps_a_wide_boxs_proportions_and_orientation_on_every_plane() {
    for plane in [Plane::Left, Plane::Right, Plane::Ground] {
        let mut s = session();
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        let g = grid(&s);
        let d = g.domain(plane);
        let tl = g.to_page(plane, Point::new(d.x0 + d.width() * 0.3, d.y0 + d.height() * 0.4)).unwrap();
        let a = rect(&mut s, tl.x, tl.y, 200.0, 30.0);
        let flat: Vec<Point> = path(&s, a).anchors().map(|(_, _, an)| an.p).collect();
        let at = |pt: Point| flat.iter().position(|p| close(*p, pt, 1e-9)).unwrap();
        let (i_tl, i_tr, i_bl) = (at(tl), at(tl + craft_geom::Vec2::new(200.0, 0.0)), at(tl + craft_geom::Vec2::new(0.0, 30.0)));
        s.execute("perspective.attach", &json!({"ids": [a.0], "plane": plane.id()})).unwrap();
        let after: Vec<Point> = path(&s, a).anchors().map(|(_, _, an)| an.p).collect();
        assert!(close(after[i_tl], tl, 1e-6), "{plane:?}: the top-left corner stays: {:?} → {:?}", tl, after[i_tl]);
        assert!(after[i_tl].y < after[i_bl].y, "{plane:?}: the top stays above the bottom: {after:?}");
        assert!(after[i_tl].x < after[i_tr].x, "{plane:?}: the left stays left of the right: {after:?}");
        let b = plane_bounds_of(&s, a, plane);
        assert!((b.width() / b.height() - 200.0 / 30.0).abs() < 1e-6, "{plane:?}: proportions {b:?}");
    }
}

/// Outlined type attached to a side plane keeps its glyphs in reading order, upright, and the
/// group's proportions.
#[test]
fn attach_keeps_outlined_type_upright_and_in_order() {
    for plane in [Plane::Left, Plane::Right] {
        let mut s = session();
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        let g = grid(&s);
        let d = g.domain(plane);
        let at = g.to_page(plane, Point::new(d.x0 + d.width() * 0.3, d.y0 + d.height() * 0.4)).unwrap();
        let t = s.execute("text.create", &json!({"x": at.x, "y": at.y, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        let group = NodeId(s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
        let anchors = |s: &Session| -> Vec<Point> {
            let mut pts = vec![];
            s.doc().unwrap().doc.node(group).unwrap().children().unwrap()[0].walk(&mut |c| {
                if let Some(p) = c.path_data() {
                    pts.extend(p.anchors().map(|(_, _, an)| an.p));
                }
            });
            pts
        };
        let flat = s.doc().unwrap().doc.node(group).unwrap().geometric_bounds().unwrap();
        let flat_h = anchors(&s);
        let top = (0..flat_h.len()).min_by(|i, j| flat_h[*i].y.total_cmp(&flat_h[*j].y)).unwrap();
        let bottom = (0..flat_h.len()).max_by(|i, j| flat_h[*i].y.total_cmp(&flat_h[*j].y)).unwrap();
        s.execute("perspective.attach", &json!({"ids": [group.0], "plane": plane.id()})).unwrap();
        let n = s.doc().unwrap().doc.node(group).unwrap().clone();
        let centres: Vec<Point> = n.children().unwrap().iter().map(|c| c.geometric_bounds().unwrap().center()).collect();
        assert_eq!(centres.len(), 5);
        assert!(centres.windows(2).all(|w| w[0].x < w[1].x), "{plane:?}: glyphs in reading order: {centres:?}");
        // Upright and not squashed: the H's top stays above its bottom by more than half its height.
        let h = anchors(&s);
        assert!(h[bottom].y - h[top].y > 0.5 * (flat_h[bottom].y - flat_h[top].y), "{plane:?}: {:?} above {:?}", h[top], h[bottom]);
        let b = plane_bounds_of(&s, group, plane);
        assert!((b.width() / b.height() - flat.width() / flat.height()).abs() < 1e-6, "{plane:?}: proportions {b:?} vs {flat:?}");
    }
}

/// Attaching an object that is already on the plane leaves it where it is, at its own depth, and
/// records no undo step while the document holds the grid; a selection that mixes it with a loose
/// object attaches only the loose one.
#[test]
fn attach_leaves_an_object_already_on_the_plane_in_place() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let a = rect(&mut s, 450.0, 300.0, 100.0, 40.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    // Off the plane's own depth: moved perpendicular to it.
    s.execute("perspective.move", &json!({"ids": [a.0], "from": [480.0, 330.0], "to": [470.0, 320.0], "perpendicular": true})).unwrap();
    let attachment = |s: &Session| grid(s).attachment_of(&s.doc().unwrap().doc, a).unwrap();
    let (placed, at) = (path(&s, a), attachment(&s));
    assert_ne!(at.1, 0.0, "the object sits off the plane");
    let n = undo_len(&s);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    assert_eq!((path(&s, a), attachment(&s)), (placed.clone(), at));
    assert_eq!(undo_len(&s), n, "nothing changed, so no undo step");
    let b = rect(&mut s, 480.0, 420.0, 60.0, 20.0);
    let n = undo_len(&s);
    s.execute("perspective.attach", &json!({"ids": [a.0, b.0], "plane": "right"})).unwrap();
    assert_eq!((path(&s, a), attachment(&s)), (placed, at));
    assert_eq!(grid(&s).attached_plane(b), Some(Plane::Right));
    assert_eq!(undo_len(&s), n + 1);
}

/// A loose object that a perspective move attaches first keeps its proportions and stays upright,
/// as Attach to Active Plane places it.
#[test]
fn perspective_move_attaches_a_loose_wide_box_in_proportion() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    let g = grid(&s);
    let d = g.domain(Plane::Left);
    let tl = g.to_page(Plane::Left, Point::new(d.x0 + d.width() * 0.3, d.y0 + d.height() * 0.4)).unwrap();
    let a = rect(&mut s, tl.x, tl.y, 200.0, 30.0);
    let flat: Vec<Point> = path(&s, a).anchors().map(|(_, _, an)| an.p).collect();
    let i_tl = flat.iter().position(|p| close(*p, tl, 1e-9)).unwrap();
    let i_bl = flat.iter().position(|p| close(*p, tl + craft_geom::Vec2::new(0.0, 30.0), 1e-9)).unwrap();
    s.execute("perspective.move", &json!({"ids": [a.0], "plane": "left", "from": [tl.x, tl.y], "to": [tl.x - 5.0, tl.y]})).unwrap();
    assert_eq!(grid(&s).attached_plane(a), Some(Plane::Left));
    let after: Vec<Point> = path(&s, a).anchors().map(|(_, _, an)| an.p).collect();
    assert!(after[i_tl].y < after[i_bl].y, "the top stays above the bottom: {after:?}");
    let b = plane_bounds_of(&s, a, Plane::Left);
    assert!((b.width() / b.height() - 200.0 / 30.0).abs() < 1e-6, "proportions {b:?}");
    // The move still applies: the same as attaching the box first and then moving it.
    let mut t = session();
    t.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    t.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    let c = rect(&mut t, tl.x, tl.y, 200.0, 30.0);
    t.execute("perspective.attach", &json!({"ids": [c.0], "plane": "left"})).unwrap();
    let attached_only = path(&t, c);
    t.execute("perspective.move", &json!({"ids": [c.0], "from": [tl.x, tl.y], "to": [tl.x - 5.0, tl.y]})).unwrap();
    assert_ne!(path(&t, c), attached_only, "the move moves the box");
    assert_eq!(path(&s, a), path(&t, c));
}

#[test]
fn a_repeated_id_attaches_moves_and_transforms_an_object_once() {
    let edited = |cmd: &str, ids: &[u64], extra: Value| {
        let mut s = session();
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        let a = rect(&mut s, 450.0, 300.0, 100.0, 100.0);
        let ids: Vec<u64> = ids.iter().map(|_| a.0).collect();
        let mut p = json!({"ids": ids, "plane": "right"});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        s.execute(cmd, &p).unwrap();
        path(&s, a)
    };
    let moved = json!({"from": [480.0, 330.0], "to": [500.0, 350.0], "constrain": true});
    let scaled = json!({"matrix": [1.5, 0.0, 0.0, 1.5, 10.0, 0.0]});
    for (cmd, extra) in [("perspective.attach", json!({})), ("perspective.move", moved), ("perspective.transform", scaled)] {
        assert_eq!(edited(cmd, &[0, 0], extra.clone()), edited(cmd, &[0], extra), "{cmd}");
    }
}

#[test]
fn rectangle_tool_draws_in_perspective_on_the_active_plane() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
    // Snap to Grid (on by default) would move the dragged corners onto gridlines.
    s.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    let n = undo_len(&s);
    gesture(&mut s, "rectangle", &[(300.0, 320.0), (330.0, 360.0), (350.0, 400.0)], Mods::default());
    assert_eq!(undo_len(&s), n + 1);
    let (cmd, params) = s.journal.last().unwrap().clone();
    assert_eq!(cmd, "perspective.draw");
    assert_eq!(params["command"], json!("shape.rectangle"));
    let id = *s.doc().unwrap().selection.objects.last().unwrap();
    assert_eq!(grid(&s).attached_plane(id), Some(Plane::Left));
    let p = path(&s, id);
    assert!(p.anchors().any(|(_, _, an)| close(an.p, Point::new(300.0, 320.0), 1e-6)));
    // Not a plain rectangle any more: the top edge slopes toward the left vanishing point.
    let ys: Vec<f64> = p.anchors().map(|(_, _, an)| an.p.y).collect();
    assert!(ys.iter().any(|y| (y - 320.0).abs() > 0.5 && (y - 400.0).abs() > 0.5), "{ys:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none());
}

/// Where a drag starts on each plane of the two-point grid, away from the horizon.
const PLANE_PRESSES: [(Plane, Point); 3] =
    [(Plane::Left, Point::new(300.0, 320.0)), (Plane::Right, Point::new(500.0, 320.0)), (Plane::Ground, Point::new(400.0, 480.0))];

/// The four diagonal directions of a drag.
const DIAGONALS: [Vec2; 4] = [Vec2::new(50.0, 40.0), Vec2::new(-50.0, 40.0), Vec2::new(-50.0, -40.0), Vec2::new(50.0, -40.0)];

/// A session with the two-point grid showing, `plane` active and Snap to Grid off.
fn on_unsnapped_plane(plane: Plane) -> Session {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": plane.id()})).unwrap();
    s.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    s
}

/// Drag `tool` from `from` to `to` on the active plane; the path it drew there.
fn drag_on_plane(s: &mut Session, tool: &str, from: Point, to: Point) -> PathData {
    let mid = from.midpoint(to);
    gesture(s, tool, &[(from.x, from.y), (mid.x, mid.y), (to.x, to.y), (to.x, to.y)], Mods::default());
    assert_eq!(s.journal.last().unwrap().0, "perspective.draw", "{tool}");
    let id = *s.doc().unwrap().selection.objects.last().unwrap();
    let g = grid(s);
    assert_eq!(g.attached_plane(id), Some(g.plane), "{tool}");
    path(s, id)
}

/// Whether the first two anchors of `p` are at `from` and `to`.
fn runs_between(p: &PathData, from: Point, to: Point) -> bool {
    let a = &p.subpaths[0].anchors;
    close(a[0].p, from, 1e-6) && close(a[1].p, to, 1e-6)
}

/// A line or an arc dragged out on a plane starts at the press and ends at the pointer whichever
/// way the drag goes. The arc still lies on the plane: it leaves the press along the plane's
/// horizontal axis, toward the pointer's side.
#[test]
fn lines_and_arcs_drawn_in_perspective_end_at_the_pointer_in_every_direction() {
    for (plane, from) in PLANE_PRESSES {
        for d in DIAGONALS {
            let to = from + d;
            let line = drag_on_plane(&mut on_unsnapped_plane(plane), "lineSegment", from, to);
            assert!(runs_between(&line, from, to), "line on {plane:?} by {d:?}: {line:?}");
            let mut s = on_unsnapped_plane(plane);
            let arc = drag_on_plane(&mut s, "arc", from, to);
            assert!(runs_between(&arc, from, to), "arc on {plane:?} by {d:?}: {arc:?}");
            let g = grid(&s);
            let flat = |p: Point| g.to_plane(plane, p).unwrap();
            let (base, run) = (flat(arc.subpaths[0].anchors[0].h_out) - flat(from), flat(to) - flat(from));
            assert!(base.y.abs() < 1e-6 && base.x * run.x > 0.0, "arc on {plane:?} by {d:?} leaves along {base:?}, not toward {run:?}");
        }
    }
}

/// A line that Shift keeps level or upright on the page lies along the plane's own axis from the
/// press, whichever way it is dragged, and reaches as far along that axis as the pointer.
#[test]
fn level_and_upright_lines_drawn_in_perspective_lie_along_the_plane_from_the_press() {
    for (plane, from) in PLANE_PRESSES {
        for d in [Vec2::new(50.0, 0.0), Vec2::new(-50.0, 0.0), Vec2::new(0.0, -40.0)] {
            let mut s = on_unsnapped_plane(plane);
            let to = from + d;
            let line = json!({"command": "shape.line", "params": {"x1": from.x, "y1": from.y, "x2": to.x, "y2": to.y}});
            let r = s.execute("perspective.draw", &line).unwrap();
            let p = path(&s, NodeId(r["id"].as_u64().unwrap()));
            let g = grid(&s);
            let flat = |q: Point| g.to_plane(plane, q).unwrap();
            let (a, b) = (flat(from), flat(to));
            let end = g.to_page(plane, if d.y == 0.0 { Point::new(b.x, a.y) } else { Point::new(a.x, b.y) }).unwrap();
            assert!(runs_between(&p, from, end), "{plane:?} by {d:?}: {p:?}, not to {end:?}");
        }
    }
}

/// A Line Segment drag with Shift held, a little off level, starts at the press and lies along the
/// plane's horizontal axis.
#[test]
fn a_shift_dragged_line_in_perspective_lies_along_the_plane() {
    for (plane, from) in [PLANE_PRESSES[0], PLANE_PRESSES[1]] {
        let mut s = on_unsnapped_plane(plane);
        let shift = Mods { shift: true, ..Mods::default() };
        gesture(&mut s, "lineSegment", &[(from.x, from.y), (from.x - 25.0, from.y + 2.0), (from.x - 50.0, from.y + 3.0)], shift);
        let p = path(&s, *s.doc().unwrap().selection.objects.last().unwrap());
        let g = grid(&s);
        let run = g.to_plane(plane, p.subpaths[0].anchors[1].p).unwrap() - g.to_plane(plane, from).unwrap();
        assert!(close(p.subpaths[0].anchors[0].p, from, 1e-6), "{plane:?}: {p:?}");
        assert!(run.y.abs() < 1e-6 && run.x.abs() > 1.0, "{plane:?}: {run:?}");
    }
}

/// An arc dragged exactly level or upright on the page is a straight line, and unlike such a line it
/// still ends at the pointer.
#[test]
fn a_level_or_upright_arc_drawn_in_perspective_ends_at_the_pointer() {
    for (plane, from) in PLANE_PRESSES {
        for d in [Vec2::new(50.0, 0.0), Vec2::new(-50.0, 0.0), Vec2::new(0.0, -40.0)] {
            let mut s = on_unsnapped_plane(plane);
            let to = from + d;
            let arc = json!({"command": "shape.arc", "params": {"x1": from.x, "y1": from.y, "x2": to.x, "y2": to.y}});
            let r = s.execute("perspective.draw", &arc).unwrap();
            let p = path(&s, NodeId(r["id"].as_u64().unwrap()));
            assert!(runs_between(&p, from, to), "{plane:?} by {d:?}: {p:?}, not to {to:?}");
        }
    }
}

/// With a Constrain Angle an arc in perspective still runs from the press to the pointer, and
/// leaves the press along the plane's horizontal turned by that angle, for a small angle too.
#[test]
fn an_arc_drawn_in_perspective_follows_the_plane_turned_by_the_constrain_angle() {
    for (plane, from) in PLANE_PRESSES {
        for d in DIAGONALS {
            for angle in [1.0, 30.0] {
                let mut s = on_unsnapped_plane(plane);
                s.execute("prefs.set", &json!({"key": "constrainAngle", "value": angle})).unwrap();
                let to = from + d;
                let arc = drag_on_plane(&mut s, "arc", from, to);
                assert!(runs_between(&arc, from, to), "{plane:?} by {d:?} at {angle}: {arc:?}");
                let g = grid(&s);
                let base = g.to_plane(plane, arc.subpaths[0].anchors[0].h_out).unwrap() - g.to_plane(plane, from).unwrap();
                let turn = base.y.abs().atan2(base.x.abs()).to_degrees();
                assert!((turn - angle).abs() < 1e-6, "{plane:?} by {d:?} at {angle}: leaves at {turn}");
            }
        }
    }
}

/// An arc dragged along one of the axes that a Constrain Angle of 45° turns is a straight line, and
/// runs from the press to the pointer too, on every plane.
#[test]
fn an_arc_drawn_in_perspective_along_a_turned_axis_ends_at_the_pointer() {
    for (plane, from) in PLANE_PRESSES {
        for d in [Vec2::new(40.0, 40.0), Vec2::new(-40.0, 40.0), Vec2::new(-40.0, -40.0), Vec2::new(40.0, -40.0)] {
            let mut s = on_unsnapped_plane(plane);
            s.execute("prefs.set", &json!({"key": "constrainAngle", "value": 45})).unwrap();
            let to = from + d;
            let arc = drag_on_plane(&mut s, "arc", from, to);
            assert!(runs_between(&arc, from, to), "{plane:?} by {d:?}: {arc:?}");
        }
    }
}

/// With Snap to Grid, each end of a line dragged up and to the right moves onto the gridlines
/// within a quarter cell of it, and stays put on an axis with none that near.
#[test]
fn a_line_drawn_in_perspective_snaps_each_end_to_the_grid() {
    let (from, to) = (Point::new(300.0, 320.0), Point::new(350.0, 280.0));
    let mut s = on_unsnapped_plane(Plane::Left);
    s.execute("perspective.grid.snap", &json!({"on": true})).unwrap();
    let p = drag_on_plane(&mut s, "lineSegment", from, to);
    let g = grid(&s);
    let cells = |q: Point| g.to_plane(Plane::Left, q).unwrap().to_vec2() / g.cell;
    let (a, b) = (cells(p.subpaths[0].anchors[0].p), cells(p.subpaths[0].anchors[1].p));
    // The press is by the seventh gridline across; the pointer by the third across and seventh up.
    assert!((a - Vec2::new(7.0, cells(from).y)).hypot() < 1e-6, "{a:?}");
    assert!((b - Vec2::new(3.0, 7.0)).hypot() < 1e-6, "{b:?}");
}

/// Draw the shape command `command` with `params` on the left plane with Snap to Grid; its anchors
/// in cells of the plane.
fn snapped_cells(command: &str, params: Value) -> Vec<Vec2> {
    let mut s = on_unsnapped_plane(Plane::Left);
    s.execute("perspective.grid.snap", &json!({"on": true})).unwrap();
    let r = s.execute("perspective.draw", &json!({"command": command, "params": params})).unwrap();
    let g = grid(&s);
    let p = path(&s, NodeId(r["id"].as_u64().unwrap()));
    p.subpaths[0].anchors.iter().map(|a| g.to_plane(Plane::Left, a.p).unwrap().to_vec2() / g.cell).collect()
}

/// The page point `u` cells across and `v` cells up the left plane.
fn left_cell(u: f64, v: f64) -> Point {
    let g = grid(&on_unsnapped_plane(Plane::Left));
    g.to_page(Plane::Left, Point::new(u * g.cell, v * g.cell)).unwrap()
}

/// With Snap to Grid, a line drawn with both ends by one intersection of the gridlines keeps its
/// extent along its longer axis instead of shrinking to a point, a level one and an upright one
/// too, and the closer end lands on the gridline.
#[test]
fn a_short_line_drawn_in_perspective_by_one_intersection_keeps_its_length() {
    let line = |a: Point, b: Point| {
        let c = snapped_cells("shape.line", json!({"x1": a.x, "y1": a.y, "x2": b.x, "y2": b.y}));
        (c[0], c[1])
    };
    let near = |a: Vec2, u: f64, v: f64| (a - Vec2::new(u, v)).hypot() < 1e-6;
    let from = left_cell(7.1, 5.1);
    let (a, b) = line(from, left_cell(6.95, 5.05));
    assert!(near(a, 7.15, 5.0) && near(b, 7.0, 5.0), "slanted: {a:?} {b:?}");
    let (a, b) = line(from, Point::new(left_cell(6.95, 5.1).x, from.y));
    assert!(near(a, 7.15, 5.0) && near(b, 7.0, 5.0), "level: {a:?} {b:?}");
    let (a, b) = line(from, Point::new(from.x, left_cell(7.1, 4.95).y));
    assert!(near(a, 7.0, 5.15) && near(b, 7.0, 5.0), "upright: {a:?} {b:?}");
}

/// With Snap to Grid, a rectangle and an arc drawn with both corners by one intersection of the
/// gridlines keep their size on the plane on both axes instead of being flattened.
#[test]
fn a_small_shape_drawn_in_perspective_by_one_intersection_keeps_its_size() {
    let (from, to) = (left_cell(7.1, 5.1), left_cell(6.95, 4.95));
    let (w, h) = (to.x - from.x, to.y - from.y);
    assert!(w > 0.0 && h > 0.0, "from the top left to the bottom right of the page: {w} by {h}");
    let rect = snapped_cells("shape.rectangle", json!({"x": from.x, "y": from.y, "width": w, "height": h}));
    let arc = snapped_cells("shape.arc", json!({"x1": from.x, "y1": from.y, "x2": to.x, "y2": to.y}));
    for (name, anchors) in [("rectangle", rect), ("arc", arc)] {
        let span = |of: fn(&Vec2) -> f64| {
            let v = anchors.iter().map(of);
            (v.clone().fold(f64::INFINITY, f64::min), v.fold(f64::NEG_INFINITY, f64::max))
        };
        let ((u0, u1), (v0, v1)) = (span(|a| a.x), span(|a| a.y));
        assert!((u0 - 7.0).abs() < 1e-6 && (u1 - 7.15).abs() < 1e-6, "{name}: {u0} to {u1} across");
        assert!((v0 - 5.0).abs() < 1e-6 && (v1 - 5.15).abs() < 1e-6, "{name}: {v0} to {v1} up");
    }
}

/// A line with one end beyond the plane's horizon is refused, and nothing is drawn.
#[test]
fn a_line_to_beyond_the_horizon_is_refused_in_perspective() {
    let mut s = on_unsnapped_plane(Plane::Ground);
    let before = history(&s);
    let objects = s.doc().unwrap().doc.clone();
    let line = json!({"command": "shape.line", "params": {"x1": 400, "y1": 480, "x2": 450, "y2": 200}});
    let e = s.execute("perspective.draw", &line).unwrap_err();
    assert!(e.to_string().contains("horizon"), "{e}");
    assert_eq!(history(&s), before);
    assert_eq!(s.doc().unwrap().doc, objects);
}

/// Draw in Perspective refuses a `snap` given as text or as another value that is not true or false
/// before it draws, null included: no shape is made and the undo history stays as it was.
#[test]
fn perspective_draw_refuses_snap_given_as_text() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
    let before = (history(&s), s.doc().unwrap().selection.objects.clone());
    let draw = |snap| json!({"command": "shape.rectangle", "params": {"x": 300, "y": 320, "width": 50, "height": 80}, "snap": snap});
    for v in not_booleans().into_iter().chain([json!(null)]) {
        refuses_non_boolean(&mut s, "perspective.draw", &draw(v), "snap");
    }
    assert_eq!((history(&s), s.doc().unwrap().selection.objects.clone()), before, "nothing drawn");
    let r = s.execute("perspective.draw", &json!({"command": "shape.rectangle", "params": {"x": 300, "y": 320, "width": 50, "height": 80}})).unwrap();
    assert_eq!((r["plane"].clone(), history(&s).0), (json!("left"), before.0.0 + 1));
}

#[test]
fn perspective_selection_moves_within_the_plane() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let a = rect(&mut s, 450.0, 380.0, 60.0, 60.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    // Snap to Grid (on by default) would land the moved edges on gridlines.
    s.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    let g = grid(&s);
    let before: Vec<Point> = path(&s, a).anchors().map(|(_, _, an)| g.to_plane(Plane::Right, an.p).unwrap()).collect();
    let centre = before.iter().fold(craft_geom::Vec2::ZERO, |a, p| a + p.to_vec2()) / before.len() as f64;
    let from = g.to_page(Plane::Right, centre.to_point()).unwrap();
    let to = g.to_page(Plane::Right, (centre + craft_geom::Vec2::new(40.0, 20.0)).to_point()).unwrap();
    let n = undo_len(&s);
    gesture(&mut s, "perspectiveSelection", &[(from.x, from.y), (to.x, to.y), (to.x, to.y)], Mods::default());
    assert_eq!(undo_len(&s), n + 1);
    let after: Vec<Point> = path(&s, a).anchors().map(|(_, _, an)| g.to_plane(Plane::Right, an.p).unwrap()).collect();
    for (b, c) in before.iter().zip(&after) {
        assert!((*c - *b - craft_geom::Vec2::new(40.0, 20.0)).hypot() < 1e-6, "{b:?} → {c:?}");
    }
}

#[test]
fn perspective_move_attaches_loose_objects_to_the_given_plane() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 1})).unwrap();
    let a = rect(&mut s, 250.0, 380.0, 50.0, 50.0);
    s.execute("perspective.move", &json!({"ids": [a.0], "from": [260, 390], "to": [270, 390], "plane": "ground"})).unwrap();
    assert_eq!(grid(&s).attached_plane(a), Some(Plane::Ground));
    assert!(s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "none"})).is_err());
}

/// Transform in Perspective refuses a `depth`, Nudge in Perspective refuses a `dx` or `dy`, and Move Plane
/// refuses an `offset` or `by` given as text or as another value that is not a number, such as "10". Draw in
/// Perspective refuses an `at` that is not two numbers. The object, the grid and the undo history stay as they
/// were; so does a null `depth`. A null `at` is read as the key left out.
#[test]
fn perspective_commands_refuse_a_number_given_as_text() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    let a = rect(&mut s, 450.0, 380.0, 60.0, 60.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = (path(&s, a), grid(&s).definition_json(), undo_len(&s));
    let calls = [
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 0, 0], "depth": "10"}), "depth"),
        ("perspective.nudge", json!({"dx": "1", "dy": 0}), "dx"),
        ("perspective.nudge", json!({"dx": 0, "dy": [1]}), "dy"),
        ("perspective.plane.move", json!({"plane": "right", "offset": "10"}), "offset"),
        ("perspective.plane.move", json!({"plane": "right", "offset": "10", "by": 5}), "offset"),
        ("perspective.plane.move", json!({"plane": "right", "by": true}), "by"),
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 10, 0], "depth": null}), "depth"),
    ];
    for (c, p, key) in calls {
        refuses_non_number(&mut s, c, &p, key);
        assert_eq!((path(&s, a), grid(&s).definition_json(), undo_len(&s)), before, "{c} {p}");
    }
    let draw = |at: serde_json::Value| json!({"command": "shape.rectangle", "params": {"x": 450, "y": 380, "width": 20, "height": 20}, "plane": "right", "at": at});
    for at in [json!(["450", 380]), json!("450, 380"), json!([450]), json!([450, 380, 0])] {
        let r = s.execute("perspective.draw", &draw(at.clone()));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`at` must be [x, y]"), "at {at}: {r:?}");
        assert_eq!((path(&s, a), grid(&s).definition_json(), undo_len(&s)), before, "at {at}");
    }
    s.execute("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 10, 0]})).unwrap();
    assert_eq!(undo_len(&s), before.2 + 1);
    s.execute("perspective.draw", &draw(json!(null))).unwrap();
    assert_eq!(undo_len(&s), before.2 + 2);
}

/// With the grid defined, Define Perspective Grid with the values the grid has (Reproject or not),
/// Attach to Active Plane with no object, Release with Perspective on art not in perspective, Move
/// Plane to where the plane is (its objects moved with it or not), and Move Plane to Match Object for
/// an object the active plane is at already record no undo step and reply as before.
#[test]
fn perspective_grid_commands_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.grid.set", &json!({"cell": 40})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
    let a = rect(&mut s, 300.0, 320.0, 40.0, 40.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "left"})).unwrap();
    let loose = rect(&mut s, 600.0, 100.0, 20.0, 20.0);
    with_a_step_to_redo(&mut s);
    let before = history(&s);
    let definition = grid(&s).definition_json();
    let left = |ids: Vec<u64>| json!({"plane": "left", "offset": 0.0, "ids": ids});
    let calls = [
        ("perspective.grid.set", json!({"cell": 40}), definition.clone()),
        ("perspective.grid.set", json!({"cell": 40, "reproject": true}), definition),
        ("perspective.attach", json!({"ids": []}), json!({"ids": [], "plane": "left"})),
        ("perspective.release", json!({"ids": [loose.0]}), json!(null)),
        ("perspective.plane.move", json!({"by": 0}), left(vec![])),
        ("perspective.plane.move", json!({"offset": 0, "objects": "move"}), left(vec![a.0])),
        ("perspective.plane.matchObject", json!({"id": a.0}), json!({"plane": "left", "offset": 0.0})),
    ];
    for (c, p, reply) in calls {
        assert_eq!(s.execute(c, &p).unwrap(), reply, "{c} {p}");
        assert_eq!(history(&s), before, "{c} {p}");
        assert_eq!(s.journal.last().unwrap().0, c);
    }
    // Moving the plane by 0 with copies of its objects is one undo step.
    s.execute("perspective.plane.move", &json!({"by": 0, "objects": "copy"})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true));
}

/// Define Perspective Grid refuses a `reproject`, and Show Perspective Grid a `visible`, given as text
/// or as another value that is not true or false: the grid, the object on it and the undo history
/// stay as they were; so does a null `reproject`. Left out, `reproject` leaves the object where it
/// is, and a null `visible` toggles the grid, as the key left out does.
#[test]
fn perspective_grid_commands_refuse_a_boolean_given_as_text() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let a = rect(&mut s, 450.0, 380.0, 60.0, 60.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    let state = |s: &Session| (grid(s).definition_json(), grid(s).visible, path(s, a), history(s));
    let before = state(&s);
    for v in not_booleans() {
        refuses_non_boolean(&mut s, "perspective.grid.set", &json!({"horizon": 250, "reproject": v}), "reproject");
        refuses_non_boolean(&mut s, "perspective.grid.show", &json!({"visible": v}), "visible");
        assert_eq!(state(&s), before, "{v}");
    }
    refuses_non_boolean(&mut s, "perspective.grid.set", &json!({"horizon": 250, "reproject": null}), "reproject");
    assert_eq!(state(&s), before);
    s.execute("perspective.grid.set", &json!({"horizon": 250})).unwrap();
    assert_eq!((grid(&s).horizon, path(&s, a)), (250.0, before.2));
    assert_eq!(s.execute("perspective.grid.show", &json!({"visible": null})).unwrap(), json!({"visible": !before.1}));
}

/// For an object in perspective, Move in Perspective by 0 (along its plane or its normal),
/// Transform in Perspective by the identity, Transform Again after each, and a Perspective Selection
/// drag that ends where it started record no undo step. So do a Move by 0 of an object Snap to Grid
/// keeps on the gridlines its edges are on, and Transform Again after it. With Copy, the identity
/// copies the object in one undo step. (A Nudge in Perspective isn't snapped: it moves by its step,
/// see `arrow_keys_nudge_in_perspective_by_the_step_with_snap_to_grid`.)
#[test]
fn perspective_moves_that_move_nothing_record_no_undo_step() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.grid.snap", &json!({"on": false})).unwrap();
    let a = rect(&mut s, 450.0, 380.0, 60.0, 60.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    with_a_step_to_redo(&mut s);
    let before = history(&s);
    let shape = path(&s, a);
    let at = json!([480, 410]);
    let calls = [
        ("perspective.move", json!({"from": at, "to": at})),
        ("object.transformAgain", json!({})),
        ("perspective.move", json!({"from": at, "to": at, "perpendicular": true})),
        ("object.transformAgain", json!({})),
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 0, 0]})),
        ("object.transformAgain", json!({})),
    ];
    for (c, p) in calls {
        assert_eq!(s.execute(c, &p).unwrap(), json!({"ids": [a.0]}), "{c} {p}");
        assert_eq!((history(&s), path(&s, a)), (before, shape.clone()), "{c} {p}");
        assert_eq!(s.journal.last().unwrap().0, c);
    }
    // Grabbing the object makes its plane the active one (perspective.plane.set), which marks the
    // document modified without an undo step.
    gesture(&mut s, "perspectiveSelection", &[(480.0, 410.0), (500.0, 420.0), (480.0, 410.0), (480.0, 410.0)], Mods::default());
    assert_eq!(s.journal.last().unwrap().0, "perspective.move");
    let (undo, redo, _) = history(&s);
    assert_eq!(((undo, redo), path(&s, a)), ((before.0, before.1), shape.clone()), "a drag back to its start");
    // Snap to Grid takes a move that ends 0.3 pt past a gridline crossing onto the crossing. Then a
    // move by 0 there, and Transform Again after it, moves nothing.
    s.execute("perspective.grid.snap", &json!({"on": true})).unwrap();
    let g = grid(&s);
    let (_, _, b) = g.plane_bounds(&s.doc().unwrap().doc, &[a]).unwrap();
    let past = |v: f64| (v / g.cell).ceil() * g.cell + 0.3 - v;
    let (c, dv) = (b.center(), craft_geom::Vec2::new(past(b.x0), past(b.y0)));
    let (from, to) = (g.to_page(Plane::Right, c).unwrap(), g.to_page(Plane::Right, c + dv).unwrap());
    s.execute("perspective.move", &json!({"from": [from.x, from.y], "to": [to.x, to.y]})).unwrap();
    with_a_step_to_redo(&mut s);
    let before = history(&s);
    let on_grid = path(&s, a);
    let calls = [("perspective.move", json!({"from": [to.x, to.y], "to": [to.x, to.y]})), ("object.transformAgain", json!({}))];
    for (c, p) in calls {
        assert_eq!(s.execute(c, &p).unwrap(), json!({"ids": [a.0]}), "{c} {p}");
        assert_eq!((history(&s), path(&s, a)), (before, on_grid.clone()), "{c} {p}");
    }
    // The identity with Copy copies the object in one undo step.
    let r = s.execute("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 0, 0], "copy": true})).unwrap();
    assert_ne!(r, json!({"ids": [a.0]}));
    assert_eq!(history(&s), (before.0 + 1, 0, true));
}

/// Move in Perspective refuses a `copy`, `perpendicular` or `snap`, Transform in Perspective a `copy`,
/// and Nudge in Perspective a `big`, `fine` or `copy`, given as text or as another value that is not true or
/// false, null included: the object stays where it is, nothing is copied, and the undo history stays
/// as it was.
#[test]
fn perspective_moves_refuse_a_boolean_given_as_text() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let a = rect(&mut s, 450.0, 380.0, 60.0, 60.0);
    s.execute("perspective.attach", &json!({"ids": [a.0], "plane": "right"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let state = |s: &Session| (path(s, a), history(s), s.doc().unwrap().selection.objects.clone());
    let before = state(&s);
    let (from, to) = (json!([480, 410]), json!([500, 420]));
    for v in not_booleans().into_iter().chain([json!(null)]) {
        for key in ["copy", "perpendicular", "snap", "skipPastHorizon"] {
            refuses_non_boolean(&mut s, "perspective.move", &json!({"from": from, "to": to, key: v}), key);
        }
        for key in ["copy", "skipPastHorizon"] {
            refuses_non_boolean(&mut s, "perspective.transform", &json!({"matrix": [1.5, 0, 0, 1.5, 0, 0], key: v}), key);
        }
        for key in ["big", "fine", "copy", "wholeCompounds", "skipPastHorizon"] {
            refuses_non_boolean(&mut s, "perspective.nudge", &json!({"dx": 1, "dy": 0, key: v}), key);
        }
        assert_eq!(state(&s), before, "{v}");
    }
    let calls = [
        ("perspective.move", json!({"from": from, "to": to})),
        ("perspective.transform", json!({"matrix": [1.5, 0, 0, 1.5, 0, 0]})),
        ("perspective.nudge", json!({"dx": 1, "dy": 0})),
    ];
    for (i, (c, p)) in calls.into_iter().enumerate() {
        assert_eq!(s.execute(c, &p).unwrap(), json!({"ids": [a.0]}), "{c} {p}");
        assert_eq!(history(&s).0, before.1.0 + i + 1, "{c} {p}");
    }
}
