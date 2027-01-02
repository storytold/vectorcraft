//! Ellipse dialog › Keep Ellipses with Other Anchor Counts Live (`keepEllipseAnchorsLive`). With it on, an
//! ellipse of another anchor count than 4 is live: it has pie angles and pie widgets, and its pie
//! keeps the count on the arc. Off (the default), it is a plain path.

use craft_geom::{PathData, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, Node};
use vectorcraft_tools::pie::{PieEnd, PieWidget};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

use PointerKind::{DoubleClick, Down, Drag, Up};

fn session(on: bool) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    assert!(!s.prefs.keep_ellipse_anchors_live, "off by default");
    s.execute("prefs.set", &json!({"key": "keepEllipseAnchorsLive", "value": on})).unwrap();
    s
}

/// A 200 × 100 ellipse centered on (150, 150) with `anchors` anchors.
fn six(anchors: u32) -> Value {
    json!({"x": 50, "y": 100, "width": 200, "height": 100, "anchors": anchors})
}

fn with(mut p: Value, key: &str, v: Value) -> Value {
    p[key] = v;
    p
}

fn draw(s: &mut Session, p: &Value) -> NodeId {
    NodeId(s.execute("shape.ellipse", p).unwrap()["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn path(s: &Session, id: NodeId) -> PathData {
    node(s, id).path_data().unwrap().clone()
}

/// The pie angles and anchor count of live ellipse `id`, or none for a plain path.
fn live(s: &Session, id: NodeId) -> Option<((f64, f64), u32)> {
    match node(s, id).live_shape() {
        Some(LiveShape::Ellipse { pie, anchors, .. }) => Some((*pie, *anchors)),
        None => None,
        other => panic!("{other:?}"),
    }
}

fn depth(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Asserts that `path` is a pie of the ellipse centered on (150, 150): the center, then `n` anchors
/// on the outline.
fn is_pie(path: &PathData, n: usize) {
    let sp = &path.subpaths[0];
    assert!(sp.closed && sp.anchors.len() == n + 1, "{sp:?}");
    assert!(sp.anchors[0].p.distance(Point::new(150.0, 150.0)) < 1e-9, "{sp:?}");
    for a in sp.anchors.iter().skip(1) {
        let r = ((a.p.x - 150.0) / 100.0).hypot((a.p.y - 150.0) / 50.0);
        assert!((r - 1.0).abs() < 1e-9, "{:?} is off the outline", a.p);
    }
}

/// On, an ellipse of 6 anchors draws the same outline as the plain path it is when off, but stays
/// live: a pie from 0° to 90° has its 6 anchors on the arc, Invert Pie cuts the rest of the
/// ellipse, and 0° to 360° is the whole outline again. Off, the same pie angles change nothing.
#[test]
fn the_preference_keeps_a_six_anchor_ellipse_live_and_cuts_its_pie() {
    let mut off = session(false);
    let plain = draw(&mut off, &six(6));
    assert_eq!(live(&off, plain), None);
    let outline = path(&off, plain);
    let steps = depth(&off);
    let _ = off.execute("object.setLiveShape", &json!({"pieEnd": 90}));
    assert_eq!((path(&off, plain), depth(&off)), (outline.clone(), steps), "a plain path has no pie");

    let mut s = session(true);
    let id = draw(&mut s, &six(6));
    assert_eq!(live(&s, id), Some(((0.0, 360.0), 6)));
    assert_eq!(path(&s, id), outline);
    let steps = depth(&s);
    s.execute("object.setLiveShape", &json!({"pieEnd": 90})).unwrap();
    assert_eq!((live(&s, id), depth(&s)), (Some(((0.0, 90.0), 6)), steps + 1));
    is_pie(&path(&s, id), 6);
    s.execute("object.setLiveShape", &json!({"invertPie": true})).unwrap();
    assert_eq!(live(&s, id), Some(((90.0, 360.0), 6)));
    is_pie(&path(&s, id), 6);
    s.execute("object.setLiveShape", &json!({"pieStart": 0, "pieEnd": 360})).unwrap();
    assert_eq!((live(&s, id), path(&s, id)), (Some(((0.0, 360.0), 6)), outline));
}

/// `live` takes the place of the preference either way and at any count; anything but true or false
/// is an error, and nothing is drawn and no undo step is added.
#[test]
fn live_overrides_the_preference_and_must_be_true_or_false() {
    for on in [false, true] {
        let mut s = session(on);
        for (anchors, unset) in [(4, true), (6, on)] {
            let id = draw(&mut s, &six(anchors));
            assert_eq!(live(&s, id).is_some(), unset, "on {on}, {anchors} anchors");
            for want in [false, true] {
                let other = draw(&mut s, &with(six(anchors), "live", json!(want)));
                assert_eq!(live(&s, other).is_some(), want, "on {on}, {anchors} anchors, live {want}");
                assert_eq!(path(&s, other), path(&s, id), "on {on}, {anchors} anchors, live {want}");
            }
        }
        let before = json!(s.doc().unwrap().doc);
        let steps = depth(&s);
        for bad in [json!("true"), json!(1), Value::Null] {
            let r = s.execute("shape.ellipse", &with(six(6), "live", bad.clone()));
            assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`live` must be true or false"), "{bad}: {r:?}");
            assert_eq!((json!(s.doc().unwrap().doc), depth(&s)), (before.clone(), steps), "{bad}");
        }
    }
}

/// An Ellipse tool drag with a remembered count of 6 follows the preference. Live, its pie widgets
/// answer the Selection tool: a drag of the End widget to straight up leaves a quarter with 6
/// anchors on its arc, and a double-click on a widget makes the ellipse whole.
#[test]
fn a_drawn_ellipses_pie_widgets_follow_the_preference() {
    for on in [false, true] {
        let mut s = session(on);
        let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        let gesture = |s: &mut Session, events: &[(PointerKind, f64, f64)]| {
            for (kind, x, y) in events {
                s.pointer(&PointerEvent::new(*kind, *x, *y).with_mods(Mods::default()), v).unwrap();
            }
        };
        s.select_tool("ellipse", v).unwrap();
        s.set_tool_option_cmd(&json!({"tool": "ellipse", "key": "anchors", "value": 6})).unwrap();
        gesture(&mut s, &[(Down, 50.0, 100.0), (Drag, 150.0, 150.0), (Drag, 250.0, 200.0), (Up, 250.0, 200.0)]);
        let id = s.doc().unwrap().selection.objects[0];
        let outline = path(&s, id);
        assert_eq!(outline.anchor_count(), 6, "on {on}");
        assert_eq!(live(&s, id), on.then_some(((0.0, 360.0), 6)));
        s.select_tool("selection", v).unwrap();
        let widgets = |s: &Session| {
            let active = s.doc().unwrap();
            PieWidget::of(&active.doc, &active.selection, v.zoom)
        };
        let whole = widgets(&s);
        if !on {
            assert!(whole.is_empty(), "a plain path has no pie widgets");
            continue;
        }
        assert_eq!(whole.len(), 2);
        let end = whole.iter().find(|widget| widget.end == PieEnd::End).unwrap().at;
        gesture(&mut s, &[(Down, end.x, end.y), (Drag, 150.0, 20.0), (Up, 150.0, 20.0)]);
        let (pie, anchors) = live(&s, id).unwrap();
        assert!(pie.0.abs() < 1e-9 && (pie.1 - 90.0).abs() < 1e-9 && anchors == 6, "{pie:?}, {anchors}");
        is_pie(&path(&s, id), 6);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let start = widgets(&s).iter().find(|widget| widget.end == PieEnd::Start).unwrap().at;
        gesture(&mut s, &[(DoubleClick, start.x, start.y)]);
        assert_eq!((live(&s, id), path(&s, id)), (Some(((0.0, 360.0), 6)), outline));
    }
}

/// Inserting and dragging a point on a live ellipse edits locally: the far anchors keep their
/// original handles instead of being reflowed.
#[test]
fn inserting_a_point_on_a_live_ellipse_keeps_the_far_anchors_handles() {
    let mut s = session(true);
    let id = draw(&mut s, &six(6));
    let before = path(&s, id);
    let sp = &before.subpaths[0];
    let at = kurbo::ParamCurve::eval(&sp.segment(0), 0.5);
    let moved = Point::new(at.x + 20.0, at.y + 30.0);
    s.execute(
        "path.curvatureEdit",
        &json!({"id": id.0, "subpath": 0, "op": "insert", "segment": 0, "t": 0.5, "x": moved.x, "y": moved.y, "reflow": true}),
    )
    .unwrap();
    let after = path(&s, id);
    let anchors = &after.subpaths[0].anchors;
    assert_eq!(anchors.len(), sp.anchors.len() + 1);
    assert!(anchors[1].p.distance(moved) < 1e-9);
    // The inserted point is between original anchors 0 and 1, so originals 2.. keep their handles.
    for (old, new) in (2..sp.anchors.len()).zip(3..anchors.len()) {
        assert_eq!((anchors[new].h_in, anchors[new].h_out), (sp.anchors[old].h_in, sp.anchors[old].h_out), "anchor {new}");
    }
}

/// A saved document keeps a live ellipse's count: opened again, the pie is still live and a wider
/// cut still has 6 anchors on its arc.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_saved_ellipse_keeps_its_anchor_count() {
    let mut s = session(true);
    let id = draw(&mut s, &six(6));
    s.execute("object.setLiveShape", &json!({"pieEnd": 90})).unwrap();
    let before = path(&s, id);
    let file = std::env::temp_dir().join(format!("vc-live-ellipse-anchors-{}.vectorcraft", std::process::id()));
    s.execute("file.saveAs", &json!({"path": file})).unwrap();
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"path": file}));
    let _ = std::fs::remove_file(&file);
    opened.unwrap();
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    assert_eq!((live(&s, id), path(&s, id)), (Some(((0.0, 90.0), 6)), before));
    s.execute("object.setLiveShape", &json!({"id": id.0, "pieEnd": 200})).unwrap();
    is_pie(&path(&s, id), 6);
}

/// An ellipse made a chord or an open arc with the shape options keeps its count, and so does the
/// pie or whole ellipse it is made after that.
#[test]
fn an_arc_mode_keeps_the_anchor_count() {
    let mut s = session(true);
    let id = draw(&mut s, &six(6));
    let outline = path(&s, id);
    for (mode, closed, count) in [("chord", true, 6), ("arc", false, 6), ("pie", true, 7)] {
        s.execute("addon.shapes.configure", &json!({"arcMode": mode, "startAngle": 0, "endAngle": 90})).unwrap();
        let sp = path(&s, id).subpaths[0].clone();
        assert_eq!((sp.closed, sp.anchors.len()), (closed, count), "{mode}");
    }
    s.execute("addon.shapes.configure", &json!({"reset": true})).unwrap();
    assert_eq!((live(&s, id), path(&s, id)), (Some(((0.0, 360.0), 6)), outline));
}

/// The journal records whether an ellipse of another count is live, on the page and on a
/// perspective plane, so replaying the step does not depend on the preference. A saved step without
/// `live` was recorded before the preference existed and draws the plain path it drew then.
#[test]
fn a_recorded_ellipse_does_not_depend_on_the_preference() {
    for on in [false, true] {
        let mut s = session(on);
        draw(&mut s, &six(6));
        let (command, params) = s.journal.since(s.journal.len() - 1)[0].clone();
        assert_eq!((command.as_str(), &params["live"]), ("shape.ellipse", &json!(on)));
        let mut other = session(!on);
        let id = NodeId(other.replay(&command, &params).unwrap()["id"].as_u64().unwrap());
        assert_eq!(live(&other, id).is_some(), on);

        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
        s.execute("perspective.draw", &json!({"command": "shape.ellipse", "params": six(6)})).unwrap();
        let (_, params) = s.journal.since(s.journal.len() - 1)[0].clone();
        assert_eq!(params["params"]["live"], json!(on), "{params}");
    }
    let mut s = session(true);
    let id = NodeId(s.replay("shape.ellipse", &six(6)).unwrap()["id"].as_u64().unwrap());
    assert_eq!(live(&s, id), None);
}

/// A recorded trail keeps each ellipse live on replay, even with the preference off.
#[test]
fn a_recorded_shape_trail_keeps_its_ellipses_live() {
    let trail = json!({"commands": [
        {"command": "shape.ellipse", "params": six(6)},
        {"command": "shape.ellipse", "params": with(six(6), "x", json!(80))}
    ]});
    let batch = json!({"commands": [{"command": "shape.drawTrail", "params": trail}]});
    for (id, params) in [("shape.drawTrail", &trail), ("command.batch", &batch)] {
        let mut s = session(true);
        s.execute(id, params).unwrap();
        let (command, params) = s.journal.last().unwrap();
        assert_eq!(command.as_str(), id);

        let mut other = session(false);
        other.replay(command, params).unwrap();
        let ellipses = other.doc().unwrap().doc.layers[0].children().unwrap();
        assert_eq!(ellipses.len(), 2);
        for ellipse in ellipses {
            assert_eq!(live(&other, ellipse.id), Some(((0.0, 360.0), 6)), "{id}");
            assert_eq!(path(&other, ellipse.id).anchor_count(), 6);
        }
    }
}
