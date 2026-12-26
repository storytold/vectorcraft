fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// 12 pt area type "Hi" in a 160 × 120 frame at (20, 20), nothing selected.
fn area(s: &mut Session) -> NodeId {
    let id = id_of(&s.execute("text.create", &json!({"x": 20, "y": 20, "size": 12, "area": {"width": 160, "height": 120}, "text": "Hi"})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    id
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

fn type_path(s: &Session, id: NodeId) -> Appearance {
    text(s, id).type_path_appearance().cloned().unwrap_or_default()
}

fn solid(hex: &str) -> Paint {
    Paint::solid(Color::from_hex(hex).unwrap())
}
