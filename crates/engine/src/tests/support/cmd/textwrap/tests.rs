fn lines(s: &Session, id: u64) -> Vec<(f64, f64)> {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!() };
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.iter().map(|l| l.avail).collect()
}

fn wrap_of(s: &Session, id: u64) -> Option<vectorcraft_doc::TextWrap> {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap
}

fn area_type(s: &mut Session) -> u64 {
    s.execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}})).unwrap()["id"]
        .as_u64()
        .unwrap()
}

fn ellipse(s: &mut Session) -> u64 {
    s.execute("shape.ellipse", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap()
}
