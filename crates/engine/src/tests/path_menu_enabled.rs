//! Object → Path items that work on paths are disabled while only non-path objects are selected.

use serde_json::json;

use crate::*;

const PATH_ITEMS: [&str; 9] = [
    "path.reverse",
    "path.join",
    "path.average",
    "path.averageJoin",
    "object.path.simplify",
    "object.path.smooth",
    "object.path.addAnchorPoints",
    "object.path.divideObjectsBelow",
    "object.path.splitIntoGrid",
];

fn enabled(s: &Session, id: &str) -> bool {
    command_specs().iter().find(|c| c.id == id).is_some_and(|c| (c.enabled)(s).is_ok())
}

#[test]
fn path_items_need_a_path_selected() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap();
    for id in PATH_ITEMS {
        assert!(!enabled(&s, id), "{id} enabled for text");
    }
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    for id in PATH_ITEMS {
        assert!(enabled(&s, id), "{id} disabled for a path");
    }
}

#[test]
fn join_availability_follows_selected_paths_and_coincident_anchors() {
    let mut s = Session::new();
    let can_join = |s: &Session| crate::cmd::can_join_selection(s).is_ok();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    assert!(!can_join(&s), "a closed shape has no open path to join");

    s.execute("path.create", &json!({"d": "M100 10 L140 10 L140 60"})).unwrap();
    assert!(can_join(&s), "one open path can be closed");
    s.execute("path.join", &json!({})).unwrap();
    assert!(!can_join(&s));

    let closed = s.execute("path.create", &json!({"d": "M10 10 L50 10 L50 10 L50 60 L10 60 Z"})).unwrap();
    let id = vectorcraft_doc::NodeId(closed["id"].as_u64().unwrap());
    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (0, 1)].into());
    assert!(!can_join(&s), "selected neighboring anchors at different points cannot merge");
    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 1), (0, 2)].into());
    assert!(can_join(&s), "selected neighboring anchors at the same point can merge");
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len(), 4);

    let line = s.execute("path.create", &json!({"d": "M100 10 L140 10 L140 60"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("path.join", &json!({"ids": [line["id"]]})).unwrap();
}

#[test]
fn join_availability_rejects_missing_paths_and_invalid_anchor_indices() {
    let mut s = Session::new();
    assert!(crate::cmd::can_join_selection(&s).is_err());
    s.execute("file.new", &json!({})).unwrap();
    assert!(crate::cmd::can_join_selection(&s).is_err());
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap();
    assert!(crate::cmd::can_join_selection(&s).is_err());

    let closed = s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 20, "y": 0}, {"x": 0, "y": 0}], "closed": true})).unwrap();
    let id = vectorcraft_doc::NodeId(closed["id"].as_u64().unwrap());
    s.doc_mut().unwrap().selection.anchors.insert(id, [(usize::MAX, 0), (0, usize::MAX)].into());
    let before = s.doc().unwrap().doc.clone();
    assert!(crate::cmd::can_join_selection(&s).is_err());
    assert!(s.execute("path.join", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);

    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (0, 2)].into());
    assert!(crate::cmd::can_join_selection(&s).is_ok(), "the closing pair of coincident anchors can merge");
    s.execute("path.join", &json!({})).unwrap();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "the closing pair was merged");

    s.edit("Empty subpath", |doc, _| {
        let sp = &mut doc.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0];
        sp.closed = false;
        sp.anchors.clear();
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "an empty open subpath has no ends");
    assert!(s.execute("path.join", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn join_availability_follows_direct_selected_ends() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let path = s.execute("path.create", &json!({"d": "M0 0 L20 0 M40 0 L60 0 M80 0 L100 0"})).unwrap();
    let id = vectorcraft_doc::NodeId(path["id"].as_u64().unwrap());
    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (1, 0), (2, 0)].into());
    let before = s.doc().unwrap().doc.clone();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "three picked ends cannot name a join");
    assert!(s.execute("path.join", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);

    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 1), (1, 0)].into());
    assert!(crate::cmd::can_join_selection(&s).is_ok());
    s.execute("path.join", &json!({})).unwrap();
    assert!(
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths.len() < before.node(id).unwrap().path_data().unwrap().subpaths.len()
    );

    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (0, 3)].into());
    assert!(crate::cmd::can_join_selection(&s).is_ok(), "both ends of one subpath can close it");
    s.execute("path.join", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].closed);
}
