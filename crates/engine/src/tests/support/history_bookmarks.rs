/// A new document with `n` rectangles drawn, one step each.
fn session_with_steps(n: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    for i in 0..n {
        s.execute("shape.rectangle", &json!({"x": i * 10, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    s
}

fn add(s: &mut Session, p: Value) -> u64 {
    s.execute("history.addBookmark", &p).unwrap()["id"].as_u64().unwrap()
}

fn enter_symbol_editing_with_a_bookmarked_redo() -> (Session, u64) {
    let mut s = session_with_steps(1);
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let redo_row = s.doc().unwrap().history.undo.len() + 1;
    let bookmark = add(&mut s, json!({"index": redo_row, "name": "Rectangle"}));
    s.execute("symbol.edit", &json!({"id": instance["id"]})).unwrap();
    assert!(s.doc().unwrap().history.redo.is_empty());
    (s, bookmark)
}
