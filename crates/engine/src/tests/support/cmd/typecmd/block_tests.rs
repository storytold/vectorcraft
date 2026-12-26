fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn area(s: &mut Session, w: f64, h: f64, text: &str) -> u64 {
    let id = s.execute("text.create", &json!({"x": 40, "y": 40, "size": 12, "area": {"width": w, "height": h}, "text": text})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    id
}

fn text(s: &Session, id: u64) -> TextObject {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Each laid-out line's (start byte, content width, room): the room is the frame's span less the
/// indents.
fn lines(t: &TextObject) -> Vec<(usize, f64, f64)> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    lay.lines.iter().map(|l| (l.start, l.x1 - l.x0, l.avail.1 - l.avail.0)).collect()
}

/// 12 pt point type at (300, 100) with `extra` params for `text.create`, selected.
fn point(s: &mut Session, text: &str, extra: Value) -> u64 {
    let mut p = json!({"x": 300, "y": 100, "size": 12, "text": text});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(extra.clone());
    }
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    id
}

/// Area type with Block on, its lines at different sizes, and a line gap of 0.
fn block_text(s: &mut Session) -> u64 {
    let id = area(s, 300.0, 400.0, "BIG\na much longer second line\nmid one");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    assert_eq!(text(s, id).area.line_gap, 0.0);
    id
}

/// The leading of the one-byte character at `byte` (`style_at` reads the character before a run
/// end, so it is asked for the end of the character).
fn leading_at(t: &TextObject, byte: usize) -> Option<f64> {
    vectorcraft_text::edit::style_at(&t.runs, byte + 1).leading
}
