fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap();
    NodeId(id)
}

fn select(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
}

/// The newest undo step's label and its English name.
fn last(s: &Session) -> (String, String) {
    let e = s.doc().unwrap().history.undo.last().unwrap();
    (e.label.clone(), e.described())
}
