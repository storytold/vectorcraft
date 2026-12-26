fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn id(v: Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// The em box (point type) or frame (area type): what Align measures by default.
fn em(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn node_mut(s: &mut Session, id: NodeId) -> &mut Node {
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap()
}
