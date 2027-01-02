fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// Selects `whole` as objects, then anchors `anchors` of each path in `partial`.
fn select_direct(s: &mut Session, whole: &[NodeId], partial: &[(NodeId, Value)]) {
    run(s, "select.set", json!({"ids": whole.iter().map(|id| id.0).collect::<Vec<_>>()}));
    for (id, anchors) in partial {
        run(s, "select.anchors", json!({"id": id.0, "anchors": anchors, "mode": "add"}));
    }
}

/// A new document; [`rect`] adds squares to it.
fn new_doc() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    s
}

/// Adds a 10 pt square to the current layer, 20 pt right of the last one.
fn rect(s: &mut Session) -> NodeId {
    let x = 20.0 * s.doc().unwrap().doc.node_count() as f64;
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10}))["id"].as_u64().unwrap())
}

/// Makes a compound path of `ids` and returns it with its members in order.
fn compound(s: &mut Session, ids: &[NodeId]) -> (NodeId, Vec<NodeId>) {
    run(s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    let c = NodeId(run(s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    let members = s.doc().unwrap().doc.node(c).unwrap().children().unwrap().iter().map(|m| m.id).collect();
    (c, members)
}

/// Anchors 0 and 1 of a square: Cut keeps its other three sides.
fn two_anchors() -> Value {
    json!([[0, 0], [0, 1]])
}
