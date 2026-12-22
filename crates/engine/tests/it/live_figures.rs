//! Live hearts, arrows and gears (#3865): `shape.heart`, `shape.arrow` and `shape.gear` draw them in a box, and
//! `object.setLiveShape` changes their numbers and keeps each corner on the part of the outline it rounds.

use serde_json::{Value, json};
use vectorcraft_doc::{Figure, LiveCorners, LiveShape, NodeId, NodeKind};
use vectorcraft_engine::Session;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn draw(s: &mut Session, cmd: &str, p: Value) -> NodeId {
    NodeId(s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap())
}

fn live(s: &Session, id: NodeId) -> LiveShape {
    let NodeKind::Path { live: Some(l), .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a live shape") };
    (**l).clone()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn each_figure_is_drawn_live_in_its_box() {
    let mut s = session();
    let boxed = json!({"x": 40, "y": 60, "width": 120, "height": 80});
    for (cmd, label) in [("shape.heart", "Heart"), ("shape.arrow", "Arrow"), ("shape.gear", "Gear")] {
        let id = draw(&mut s, cmd, boxed.clone());
        assert_eq!(live(&s, id).label(), label);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, label);
        let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        assert!(b.x0 >= 40.0 - 1e-6 && b.y0 >= 60.0 - 1e-6 && b.x1 <= 160.0 + 1e-6 && b.y1 <= 140.0 + 1e-6, "{cmd} inside its box: {b:?}");
        assert!(b.width() > 60.0 && b.height() > 40.0, "{cmd} fills its box: {b:?}");
    }
    // Turned about the box's centre, its bounding box with it.
    let turned = draw(&mut s, "shape.arrow", json!({"x": 40, "y": 60, "width": 120, "height": 80, "rotation": 90}));
    let b = s.doc().unwrap().doc.node(turned).unwrap().geometric_bounds().unwrap();
    assert!((b.center().x - 100.0).abs() < 1e-6 && b.height() > b.width(), "{b:?}");
    // Like the other shapes, `select: false` keeps the selection.
    let before = s.doc().unwrap().selection.objects.clone();
    draw(&mut s, "shape.gear", json!({"x": 0, "y": 0, "width": 50, "height": 50, "select": false}));
    assert_eq!(s.doc().unwrap().selection.objects, before);
}

#[test]
fn a_figures_numbers_out_of_range_are_refused() {
    let mut s = session();
    let boxed = |extra: Value| {
        let mut p = json!({"x": 0, "y": 0, "width": 80, "height": 40});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    for (cmd, extra) in [
        ("shape.arrow", json!({"head": 99})),
        ("shape.arrow", json!({"shaft": 2})),
        ("shape.gear", json!({"teeth": 2})),
        ("shape.gear", json!({"teeth": 12.5})),
        ("shape.gear", json!({"depth": 95})),
        ("shape.gear", json!({"depth": "deep"})),
        ("shape.heart", json!({"lobes": 2})),
    ] {
        let undo = steps(&s);
        assert!(s.execute(cmd, &boxed(extra.clone())).is_err(), "{cmd} {extra}");
        assert_eq!(steps(&s), undo, "{cmd} {extra} draws nothing");
    }
    let id = draw(&mut s, "shape.gear", boxed(json!({"teeth": 9, "depth": 30})));
    assert_eq!(live(&s, id).figure(), Some(Figure::Gear { teeth: 9, depth: 0.3 }));
}

#[test]
fn new_numbers_change_a_live_figure_in_one_step() {
    let mut s = session();
    let arrow = draw(&mut s, "shape.arrow", json!({"x": 0, "y": 0, "width": 120, "height": 60}));
    let gear = draw(&mut s, "shape.gear", json!({"x": 200, "y": 0, "width": 100, "height": 100}));
    let undo = steps(&s);
    s.execute("object.setLiveShape", &json!({"ids": [arrow.0, gear.0], "shaft": 20, "teeth": 16})).unwrap();
    assert_eq!(steps(&s), undo + 1);
    assert!(matches!(live(&s, arrow).figure(), Some(Figure::Arrow { shaft, .. }) if (shaft - 0.2).abs() < 1e-12));
    assert!(matches!(live(&s, gear).figure(), Some(Figure::Gear { teeth: 16, .. })));
    // The values it already has: no step. A value out of range: an error that changes nothing.
    s.execute("object.setLiveShape", &json!({"ids": [arrow.0, gear.0], "shaft": 20, "teeth": 16})).unwrap();
    assert_eq!(steps(&s), undo + 1);
    let doc = s.doc().unwrap().doc.clone();
    assert!(s.execute("object.setLiveShape", &json!({"id": gear.0, "depth": 0})).is_err());
    assert!(s.doc().unwrap().doc == doc);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(live(&s, gear).figure(), Some(Figure::gear()));
}

/// A rounded corner stays on the tooth it rounds when the gear gets more teeth, and the rest stay sharp. New teeth
/// can't be set with a radius: the corners named would be laid out again.
#[test]
fn a_rounded_tooth_keeps_its_corner_with_more_teeth() {
    let mut s = session();
    let gear = draw(&mut s, "shape.gear", json!({"x": 0, "y": 0, "width": 200, "height": 200}));
    // Corner 1 is the first tooth's top left, straight up from the centre.
    s.execute("object.setLiveShape", &json!({"id": gear.0, "radius": 4, "corners": [1]})).unwrap();
    let rounded = |s: &Session| {
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(gear).unwrap()).unwrap();
        (0..lc.base.anchor_count()).filter(|k| lc.radius(*k) > 0.0).collect::<Vec<_>>()
    };
    assert_eq!(rounded(&s), vec![1]);
    s.execute("object.setLiveShape", &json!({"id": gear.0, "teeth": 20})).unwrap();
    assert_eq!(rounded(&s), vec![1], "the first tooth keeps its rounded corner");
    assert!(s.execute("object.setLiveShape", &json!({"id": gear.0, "teeth": 9, "radius": 2})).is_err());
}
