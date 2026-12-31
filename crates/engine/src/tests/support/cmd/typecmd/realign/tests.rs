fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn create(s: &mut Session, p: Value) -> NodeId {
    NodeId(s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap())
}

fn obj(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

/// Where line `line` of `id` starts on the page.
fn line_start(s: &Session, id: NodeId, line: usize) -> Point {
    let t = obj(s, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    t.xf * lay.line_xf * Point::new(lay.lines[line].x0, lay.lines[line].baseline)
}

fn near(a: Point, b: Point) -> bool {
    (a - b).hypot() < 1e-6
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn align(s: &mut Session, id: NodeId, justify: &str, keep: bool) {
    s.execute("text.setStyle", &json!({"id": id.0, "justify": justify, "keepPosition": keep})).unwrap();
}
