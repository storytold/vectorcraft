use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeId, NodeKind};

use crate::Session;

use super::COMMAND;

fn square() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 300, "height": 300 })).unwrap();
    let id = s.execute("shape.rectangle", &json!({ "x": 100, "y": 100, "width": 100, "height": 100 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [id] })).unwrap();
    (s, id)
}

fn id(value: &Value) -> u64 {
    value["id"].as_u64().unwrap()
}

fn circle(s: &Session, id: u64) -> (Point, f64) {
    let NodeKind::Path { live: Some(live), .. } = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("live circle") };
    let LiveShape::Ellipse { w, h, xf, .. } = live.as_ref() else { panic!("circle") };
    assert!((w - h).abs() < 1e-9, "circle has equal axes");
    (*xf * Point::new(w / 2.0, h / 2.0), w / 2.0)
}

#[test]
fn both_original_commands_keep_their_zero_offset_geometry() {
    let (mut old_bounding, _) = square();
    let old = id(&old_bounding.execute("addon.pathtools.boundingCircle", &json!({})).unwrap());
    let old_shape = circle(&old_bounding, old);

    let (mut combined_bounding, _) = square();
    let combined = id(&combined_bounding.execute(COMMAND, &json!({ "bounding": true })).unwrap());
    assert_eq!(circle(&combined_bounding, combined), old_shape);

    let (mut old_inscribed, _) = square();
    let old = id(&old_inscribed.execute("addon.pathtools.inscribedCircle", &json!({})).unwrap());
    let old_shape = circle(&old_inscribed, old);

    let (mut combined_inscribed, _) = square();
    let combined = id(&combined_inscribed.execute(COMMAND, &json!({ "bounding": false, "offset": 0 })).unwrap());
    assert_eq!(circle(&combined_inscribed, combined), old_shape);
}

#[test]
fn positive_inscribed_offset_is_clearance_and_exhaustion_is_atomic() {
    let (mut s, source) = square();
    let original = id(&s.execute(COMMAND, &json!({ "bounding": false, "offset": 0 })).unwrap());
    let (center, radius) = circle(&s, original);

    s.execute("select.set", &json!({ "ids": [source] })).unwrap();
    let offset = id(&s.execute(COMMAND, &json!({ "bounding": false, "offset": 5 })).unwrap());
    let (offset_center, offset_radius) = circle(&s, offset);
    assert_eq!(offset_center, center);
    assert!((radius - offset_radius - 5.0).abs() < 1e-9);

    s.execute("select.set", &json!({ "ids": [source] })).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute(COMMAND, &json!({ "bounding": false, "offset": 100 })).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn inscribed_offset_that_collapses_at_the_center_is_refused_atomically() {
    let (mut s, source) = square();
    let original = id(&s.execute(COMMAND, &json!({ "bounding": false })).unwrap());
    let (center, radius) = circle(&s, original);
    let offset = radius.next_down();
    let remaining = radius - offset;
    assert!(remaining > 0.0, "a positive radius can still collapse at this center");
    assert_eq!(center.x - remaining, center.x + remaining);

    s.execute("select.set", &json!({ "ids": [source] })).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let error = s.execute(COMMAND, &json!({ "bounding": false, "offset": offset })).unwrap_err();
    assert!(error.to_string().contains("the offset leaves no room for an inscribed circle"), "{error}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn offsets_must_remain_nonnegative_in_both_modes() {
    for bounding in [true, false] {
        let (mut s, _) = square();
        let before = s.doc().unwrap().doc.clone();
        assert!(s.execute(COMMAND, &json!({ "bounding": bounding, "offset": -1 })).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn selection_counts_keep_bounding_and_inscribed_behavior() {
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 300, "height": 300 })).unwrap();
    let a = s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 30, "height": 30 })).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({ "x": 80, "y": 10, "width": 30, "height": 30 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [a, b] })).unwrap();

    let one_bounding = s.execute(COMMAND, &json!({ "bounding": true, "each": false })).unwrap();
    assert_eq!(one_bounding["ids"].as_array().unwrap().len(), 1);
    s.execute("select.set", &json!({ "ids": [a, b] })).unwrap();
    let per_object = s.execute(COMMAND, &json!({ "bounding": true, "each": true })).unwrap();
    assert_eq!(per_object["ids"].as_array().unwrap().len(), 2);
    s.execute("select.set", &json!({ "ids": [a, b] })).unwrap();
    let inscribed = s.execute(COMMAND, &json!({ "bounding": false, "each": true })).unwrap();
    assert_eq!(inscribed["ids"].as_array().unwrap().len(), 2);
}
