fn new_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s
}

fn id_of(s: &mut Session, cmd: &str, p: serde_json::Value) -> NodeId {
    NodeId(s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"))["id"].as_u64().unwrap())
}

fn shape_of(s: &Session, id: NodeId) -> CustomShape {
    CustomShape::read(s.doc().unwrap().doc.node(id).unwrap()).unwrap()
}
