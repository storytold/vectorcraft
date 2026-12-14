use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

#[test]
fn free_distort_transforms_a_global_edit_peers_independent_grid() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x| {
        let result = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
        NodeId(result["id"].as_u64().unwrap())
    };
    let (model, peer) = (rect(0), rect(200));
    s.execute("select.set", &json!({"ids": [model.0]})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": model.0, "x": 50, "y": 50})).unwrap();

    let grid = |s: &Session| {
        let NodeKind::Mesh(mesh) = &s.doc().unwrap().doc.node(peer).unwrap().kind else { panic!("expected a mesh") };
        mesh.clone()
    };
    let mut expected = grid(&s);
    s.execute("object.distort", &json!({"from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [140, 100], [40, 100]]})).unwrap();
    expected.transform(craft_geom::Affine::new([1.0, 0.0, 0.4, 1.0, 0.0, 0.0]));
    let actual = grid(&s);
    assert_eq!(actual.points.len(), expected.points.len());
    for (p, q) in actual.points.iter().zip(expected.points) {
        assert!(p.p.distance(q.p) < 1e-6, "{p:?} differs from {q:?}");
        assert!(p.handles.iter().zip(q.handles).all(|(h, k)| (*h - k).hypot() < 1e-6));
        assert_eq!((p.paint(), p.opacity), (q.paint(), q.opacity));
    }
}

#[test]
fn free_distort_transforms_a_global_edit_peers_own_expanded_pieces() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x| {
        let result = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
        NodeId(result["id"].as_u64().unwrap())
    };
    let (model, peer) = (rect(0), rect(200));
    s.execute("paint.setFill", &json!({"ids": [peer.0], "color": "#1122ff"})).unwrap();
    s.execute("select.set", &json!({"ids": [model.0]})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": model.0, "x": 50, "y": 50})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    let mut expected = s.doc().unwrap().doc.node(peer).unwrap().clone();
    let model_pieces = s.doc().unwrap().doc.node(model).unwrap().children().unwrap().len();
    assert_ne!(expected.children().unwrap().len(), model_pieces);
    expected.transform(craft_geom::Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]), false);
    s.execute("object.distort", &json!({"from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [150, 100], [50, 100]]})).unwrap();
    let actual = s.doc().unwrap().doc.node(peer).unwrap();
    let got = actual.geometric_bounds().unwrap();
    let want = expected.geometric_bounds().unwrap();
    assert!((got.size().to_vec2() - want.size().to_vec2()).hypot() < 1e-6, "{got:?} differs from {want:?}");
    assert!(got.origin().distance(want.origin()) < 1e-6);
    let (children, expected) = (actual.children().unwrap(), expected.children().unwrap());
    assert_eq!(children.len(), expected.len());
    for (actual, expected) in children.iter().zip(expected) {
        assert_eq!((actual.id, &actual.appearance), (expected.id, &expected.appearance));
    }

    let before = actual.clone();
    let piece = s.doc().unwrap().doc.node(model).unwrap().children().unwrap()[0].id;
    s.execute("select.set", &json!({"ids": [piece.0]})).unwrap();
    s.execute("object.distort", &json!({"ids": [piece.0], "from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [150, 100], [50, 100]]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(peer).unwrap(), &before);
}
