fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn new_id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

/// Selected point type in Source Sans 3 Regular.
fn point_type(s: &mut Session, text: &str) -> u64 {
    let id = new_id(&s.execute("text.create", &json!({"x": 20, "y": 60, "text": text, "font": "Source Sans 3", "size": 24})).unwrap());
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    id
}

/// Area type threaded into a second frame, with both selected.
fn threaded(s: &mut Session) -> [u64; 2] {
    threaded_with_text(s, "Several words that do not fit the first frame and so continue in the second one.")
}

fn threaded_with_text(s: &mut Session, text: &str) -> [u64; 2] {
    let area = json!({"x": 10, "y": 10, "text": text, "font": "Source Sans 3", "area": {"width": 120, "height": 40}});
    let first = new_id(&s.execute("text.create", &area).unwrap());
    let second = new_id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 200, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    [first, second]
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}
