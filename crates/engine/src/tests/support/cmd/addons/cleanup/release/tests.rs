fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Option<Node> {
    s.doc().unwrap().doc.node(id).cloned()
}

fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    s.edit("t", |d, _| {
        f(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.select(|_, sel| sel.set(ids.iter().copied())).unwrap();
}

fn group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    id_of(&s.execute("object.group", &json!({})).unwrap())
}
