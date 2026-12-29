fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.kinsoku_sets.iter().map(|k| k.name.clone()).collect()
}

fn text(s: &Session, id: u64) -> vectorcraft_doc::TextObject {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// Two paragraphs of area type, the second one selected by its range.
fn type_object(s: &mut Session) -> u64 {
    s.execute("text.create", &json!({"x": 10, "y": 10, "text": "あいう\nかきく", "area": {"width": 100, "height": 100}})).unwrap()["id"]
        .as_u64()
        .unwrap()
}

fn tight() -> Value {
    json!({"name": "Tight", "cannotStart": "」。、う", "cannotEnd": "「", "hanging": "、。", "inseparable": ["——"]})
}

fn tight_set(s: &Session) -> Value {
    json!(s.doc().unwrap().doc.kinsoku_sets[0])
}
