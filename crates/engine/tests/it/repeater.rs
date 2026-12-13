//! Repeater command refusals, boundary roles, and atomic option updates.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    s
}
fn id_of(value: &Value) -> NodeId {
    NodeId(value["id"].as_u64().unwrap())
}
fn rect(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x":x,"y":y,"width":width,"height":height})).unwrap())
}
fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids":ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}
fn shapes(s: &mut Session) -> (NodeId, NodeId) {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let art = rect(s, 0.0, 0.0, 10.0, 10.0);
    select(s, &[boundary, art]);
    (boundary, art)
}
fn info(s: &mut Session) -> Value {
    s.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0].clone()
}
fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn repeater_review_duplicate_ids_change_one_repeater_once() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let before = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.options", &json!({"ids":[id.0,id.0],"extentW":30})).unwrap()["changed"], json!(1));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.options", &json!({"ids":[id.0,id.0],"extentW":30})).unwrap()["changed"], json!(0));
    assert!(s.execute("object.repeater.options", &json!({"ids":[id.0,999999],"extentW":40})).is_err());
    assert_eq!(info(&mut s)["extentW"], json!(30.0));
}

#[test]
fn repeater_review_boundary_cannot_move_or_be_removed_before_release() {
    let mut s = session();
    let (boundary, shape) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let layer = s.doc().unwrap().doc.layers[0].id;
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let extra = d.alloc_id();
        let node = vectorcraft_doc::Node::path(
            extra,
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 2.0, 2.0)),
            vectorcraft_doc::Appearance::default_art(),
        );
        d.insert(Some(id), usize::MAX, node).unwrap();
        d.move_node(extra, Some(id), usize::MAX).unwrap();
        let NodeKind::Repeat(spec) = &d.node(id).unwrap().kind else { panic!("a Repeater") };
        assert_eq!(spec.boundary().unwrap().id, boundary);
        assert!(d.remove(boundary).is_err());
    }
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("node.move", &json!({"id":boundary.0,"parent":layer.0})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(info(&mut s)["boundary"], json!(boundary.0));
    assert!(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove_many(&[boundary]).is_err());
    assert!(s.execute("node.move", &json!({"id":shape.0,"parent":layer.0})).is_ok());
    select(&mut s, &[id]);
    s.execute("object.repeat.release", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(boundary).is_some());
}

#[test]
fn repeater_review_make_and_options_reject_overflow_without_an_undo_step() {
    let mut s = session();
    let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let a = rect(&mut s, 0.0, 0.0, 1.0, 1.0);
    select(&mut s, &[a, b]);
    let before = undo_steps(&s);
    let bad = json!({"extentW":1e308,"extentH":1e308,"content":1000,"spaceX":0,"spaceY":0,"fixedTileCount":true});
    assert!(s.execute("object.repeater.make", &bad).is_err());
    assert_eq!(undo_steps(&s), before);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &bad).is_err());
    assert_eq!(undo_steps(&s), before);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

#[test]
fn repeater_review_make_validates_filled_area_and_final_frame() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    *std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap() = vectorcraft_doc::Node::path(
        boundary,
        craft_geom::shapes::line(craft_geom::Point::ZERO, craft_geom::Point::new(80.0, 80.0)),
        vectorcraft_doc::Appearance::default_art(),
    );
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"boundary": boundary.0})).is_err());
    assert_eq!(undo_steps(&s), before);
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 1e-10, 10.0);
    let source = rect(&mut s, 20.0, 0.0, 1.0, 1.0);
    select(&mut s, &[boundary, source]);
    s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap();
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

#[test]
fn repeater_review_work_limit_refuses_make_and_options_atomically() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    let mut path = craft_geom::BezPath::new();
    path.move_to((-100.0, -100.0));
    path.curve_to((-100.0, 100.0), (100.0, -100.0), (100.0, 100.0));
    path.line_to((100.01, 100.0));
    path.curve_to((100.01, -100.0), (-99.99, 100.0), (-99.99, -100.0));
    path.close_path();
    *std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap() =
        vectorcraft_doc::Node::path(boundary, craft_geom::PathData::from_bezpath(&path), vectorcraft_doc::Appearance::default_art());
    let dense = json!({"boundary":boundary.0,"extentW":0.0001,"extentH":0.0001,"spaceX":0,"spaceY":0,"clipped":false});
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &dense).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.make", &json!({"boundary":boundary.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &dense).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}
