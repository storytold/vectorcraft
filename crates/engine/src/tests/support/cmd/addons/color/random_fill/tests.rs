const C: &str = "addon.color.randomFill";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap())
}

fn rects(s: &mut Session, n: usize) -> Vec<NodeId> {
    (0..n).map(|i| rect(s, i as f64 * 10.0)).collect()
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn fill(s: &Session, id: NodeId) -> Paint {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint()
}

fn fills(s: &Session, ids: &[NodeId]) -> Vec<Paint> {
    ids.iter().map(|id| fill(s, *id)).collect()
}
