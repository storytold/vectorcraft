//! Align to outside edges: `object.align` with `outsideLeft`, `outsideRight`, `outsideTop` and `outsideBottom`
//! puts each object against the reference from outside.

use craft_geom::Rect;
use serde_json::{Value, json};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap())
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// A 40 × 20 object at (100, 100) and a 60 × 80 key object at (300, 250), both selected, the key set.
fn with_key() -> (Session, NodeId, NodeId) {
    let mut s = session();
    let (a, key) = (rect(&mut s, 100.0, 100.0, 40.0, 20.0), rect(&mut s, 300.0, 250.0, 60.0, 80.0));
    run(&mut s, "select.set", json!({"ids": [a.0, key.0]}));
    run(&mut s, "select.key", json!({"id": key.0}));
    (s, a, key)
}

/// One selected object aligns to the artboard: an outside edge puts it just off the artboard's edge.
#[test]
fn one_object_goes_just_off_the_artboard() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "object.align", json!({"horizontal": "outsideLeft", "vertical": "outsideBottom", "to": "artboard"}));
    let got = bounds(&s, a);
    assert!(near(got.x1, 0.0) && near(got.y0, 600.0), "{got:?}");
}

/// Each outside value puts the object's far edge on the key's near edge, leaves the other axis alone, keeps the key
/// in place and takes one undo step.
#[test]
fn each_outside_edge_puts_the_object_against_the_key_from_outside() {
    type Check = fn(Rect, Rect) -> bool;
    let cases: [(&str, &str, Check); 4] = [
        ("horizontal", "outsideLeft", |a, k| near(a.x1, k.x0) && near(a.y0, 100.0)),
        ("horizontal", "outsideRight", |a, k| near(a.x0, k.x1) && near(a.y0, 100.0)),
        ("vertical", "outsideTop", |a, k| near(a.y1, k.y0) && near(a.x0, 100.0)),
        ("vertical", "outsideBottom", |a, k| near(a.y0, k.y1) && near(a.x0, 100.0)),
    ];
    for (axis, value, check) in cases {
        let (mut s, a, key) = with_key();
        let (before, key_before, steps) = (bounds(&s, a), bounds(&s, key), undo_steps(&s));
        run(&mut s, "object.align", json!({axis: value}));
        let (got, k) = (bounds(&s, a), bounds(&s, key));
        assert!(check(got, k), "{value}: {got:?} against {k:?}");
        assert_eq!((k, undo_steps(&s)), (key_before, steps + 1), "{value}: the key stays and one undo step");
        assert!(near(got.width(), before.width()) && near(got.height(), before.height()), "{value}: the object only moves");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(bounds(&s, a), before, "{value}: undo puts it back");
    }
}

/// A second click finds the object in place already: nothing changes and no undo step is recorded.
#[test]
fn an_object_already_outside_records_no_undo_step() {
    let (mut s, a, key) = with_key();
    let steps = undo_steps(&s);
    run(&mut s, "object.align", json!({"horizontal": "outsideRight", "vertical": "outsideBottom"}));
    let (after, k) = (bounds(&s, a), bounds(&s, key));
    assert!(near(after.x0, k.x1) && near(after.y0, k.y1) && undo_steps(&s) == steps + 1, "the first click moves it: {after:?}");
    let steps = undo_steps(&s);
    run(&mut s, "object.align", json!({"horizontal": "outsideRight", "vertical": "outsideBottom"}));
    assert_eq!((bounds(&s, a), undo_steps(&s)), (after, steps));
}

/// Aligning to the selection puts every object outside the bounds the selection had.
#[test]
fn outside_the_selection_moves_every_object_past_its_bounds() {
    let mut s = session();
    let ids = [rect(&mut s, 100.0, 100.0, 40.0, 20.0), rect(&mut s, 200.0, 300.0, 10.0, 30.0)];
    run(&mut s, "select.set", json!({"ids": ids.map(|id| id.0)}));
    let left = ids.iter().map(|id| bounds(&s, *id).x0).fold(f64::INFINITY, f64::min);
    run(&mut s, "object.align", json!({"horizontal": "outsideLeft", "to": "selection"}));
    for id in ids {
        assert!(near(bounds(&s, id).x1, left), "{id:?}: {:?} ends on {left}", bounds(&s, id));
    }
}

/// With Use Preview Bounds the strokes touch: the paths stay half of each stroke apart.
#[test]
fn preview_bounds_put_the_strokes_against_each_other() {
    let (mut s, a, key) = with_key();
    for id in [a, key] {
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "stroke.set", json!({"weight": 10}));
    }
    run(&mut s, "select.set", json!({"ids": [a.0, key.0]}));
    run(&mut s, "select.key", json!({"id": key.0}));
    run(&mut s, "object.align", json!({"horizontal": "outsideRight", "bounds": "preview"}));
    assert!(near(bounds(&s, a).x0 - bounds(&s, key).x1, 10.0), "the 5 pt outer halves of both strokes meet");
    run(&mut s, "object.align", json!({"horizontal": "outsideRight", "bounds": "geometric"}));
    assert!(near(bounds(&s, a).x0, bounds(&s, key).x1), "the paths meet");
}

/// A selected ruler guide has no size, so an outside value puts it on the key's edge: a vertical guide on its left
/// edge, a horizontal one on its bottom edge. The key stays where it is.
#[test]
fn selected_guides_go_to_the_key_edge() {
    let (mut s, _, key) = with_key();
    let key_before = bounds(&s, key);
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 20}));
    run(&mut s, "guide.add", json!({"vertical": false, "pos": 30}));
    run(&mut s, "guide.select", json!({"indexes": [0, 1], "toggle": true}));
    run(&mut s, "object.align", json!({"horizontal": "outsideLeft", "vertical": "outsideBottom", "to": "key"}));
    let guides = s.doc().unwrap().doc.ruler_guides();
    let pos = |vertical: bool| guides.iter().find(|g| g.vertical == vertical).map(|g| g.pos);
    assert_eq!((pos(true), pos(false)), (Some(key_before.x0), Some(key_before.y1)));
    assert_eq!(bounds(&s, key), key_before);
}

/// A vertical key guide takes objects on the side named and leaves their vertical position alone.
#[test]
fn objects_go_to_either_side_of_a_vertical_key_guide() {
    for value in ["outsideLeft", "outsideRight"] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
        run(&mut s, "guide.add", json!({"vertical": true, "pos": 250}));
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        run(&mut s, "guide.select", json!({"indexes": [0], "toggle": true}));
        run(&mut s, "select.key", json!({"guide": 0}));
        run(&mut s, "object.align", json!({"horizontal": value, "vertical": "outsideTop"}));
        let got = bounds(&s, a);
        let side = if value == "outsideLeft" { got.x1 } else { got.x0 };
        assert!(near(side, 250.0) && near(got.y0, 100.0), "{value}: {got:?}");
        assert_eq!(s.doc().unwrap().doc.ruler_guides()[0].pos, 250.0, "{value}: the guide stays");
    }
}

/// Selected anchor points have no size either: they go to the reference edge on the axis named, and keep the
/// other coordinate.
#[test]
fn selected_points_go_to_the_reference_edge() {
    for (axis, value, edge) in [("horizontal", "outsideRight", 800.0), ("vertical", "outsideTop", 0.0)] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
        run(&mut s, "select.anchors", json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"}));
        let anchors = |s: &Session| {
            let path = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().clone();
            [0, 1].map(|i| path.subpaths[0].anchors[i].p)
        };
        let before = anchors(&s);
        run(&mut s, "object.align", json!({axis: value, "to": "artboard"}));
        for (p, q) in anchors(&s).into_iter().zip(before) {
            let (moved, kept) = if axis == "horizontal" { ((p.x, edge), (p.y, q.y)) } else { ((p.y, edge), (p.x, q.x)) };
            assert!(near(moved.0, moved.1) && near(kept.0, kept.1), "{value}: {p:?} from {q:?}");
        }
    }
}

/// The outside values are Align's: Distribute and unknown values are still errors, and nothing moves.
#[test]
fn outside_values_outside_align_are_errors() {
    let (mut s, a, _) = with_key();
    let before = (bounds(&s, a), undo_steps(&s));
    for (cmd, p) in [
        ("object.align", json!({"horizontal": "outside"})),
        ("object.align", json!({"horizontal": "outsideTop"})),
        ("object.align", json!({"vertical": "outsideLeft"})),
        ("object.distribute", json!({"horizontal": "outsideLeft"})),
    ] {
        let e = s.execute(cmd, &p).expect_err(&p.to_string()).to_string();
        assert!(e.contains("must be one of"), "{cmd} {p}: {e}");
    }
    assert_eq!((bounds(&s, a), undo_steps(&s)), before);
}
