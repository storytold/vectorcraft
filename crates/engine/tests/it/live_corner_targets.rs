//! Repeated live-corner targets keep the same geometry, selection, and history as one target.

use serde_json::{Value, json};
use vectorcraft_doc::{LiveCorners, LiveShape, NodeId, NodeKind};
use vectorcraft_engine::Session;

fn session() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    (s, NodeId(id))
}

fn run(s: &mut Session, p: Value) {
    s.execute("object.setLiveShape", &p).unwrap();
}

fn node_path(s: &Session, id: NodeId) -> (craft_geom::PathData, Option<LiveShape>) {
    let NodeKind::Path { path, live, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not a path") };
    (path.clone(), live.as_deref().cloned())
}

#[test]
fn repeated_corner_targets_match_a_single_edit() {
    for items in [true, false] {
        for recover in [true, false] {
            let (mut s, id) = session();
            run(&mut s, json!({"id": id.0, "radius": 6, "corners": [1]}));
            let picks = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().anchors_of(&[1, 3].into());
            if recover {
                s.execute("object.expandShape", &json!({})).unwrap();
            }
            s.execute("select.anchors", &json!({"id": id.0, "anchors": picks, "mode": "set"})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let selection = s.doc().unwrap().selection.clone();
            let anchors_before = node_path(&s, id).0.anchor_count();
            let undo = s.doc().unwrap().history.undo.len();
            let params = |repeat: bool, corner: usize| {
                let mut p = json!({"radius": 0, "recoverRoundedCorners": recover});
                if items {
                    let item = json!({"id": id.0, "corners": [corner]});
                    p["items"] = if repeat { json!([item, item]) } else { json!([item]) };
                } else {
                    p["ids"] = if repeat { json!([id.0, id.0]) } else { json!([id.0]) };
                    p["corners"] = json!([corner]);
                }
                p
            };
            // Invalid repeated targets must fail atomically, including recovered metadata.
            assert!(s.execute("object.setLiveShape", &params(true, 99)).is_err());
            assert!(s.doc().unwrap().doc == before);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo);

            run(&mut s, params(false, 1));
            let expected = node_path(&s, id);
            let selected = s.doc().unwrap().selection.clone();
            assert!(expected.0.anchor_count() < anchors_before);
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc == before);
            run(&mut s, params(true, 1));
            assert_eq!(node_path(&s, id), expected, "items={items}, recover={recover}");
            assert_eq!(s.doc().unwrap().selection, selected, "items={items}, recover={recover}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
            // A repeated no-op does not add an undo step or change the picks.
            run(&mut s, params(true, 1));
            assert_eq!(node_path(&s, id), expected);
            assert_eq!(s.doc().unwrap().selection, selected);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        }
    }
}
