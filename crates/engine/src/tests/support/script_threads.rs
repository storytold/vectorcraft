fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// Area type `width` × `height` at `x` holding `text`.
fn area(s: &mut Session, x: f64, width: f64, height: f64, text: &str) -> NodeId {
    let r = s.execute("text.create", &json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn threads(s: &Session) -> Vec<Vec<NodeId>> {
    s.active().unwrap().doc.text_threads.clone()
}

/// Two area frames threaded into one story whose text starts in the first, one line high, and
/// flows on into the second.
fn threaded(text: &str) -> (Session, NodeId, NodeId) {
    let mut s = new_doc();
    let a = area(&mut s, 10.0, 90.0, 18.0, text);
    let b = area(&mut s, 150.0, 200.0, 200.0, "");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(threads(&s), vec![vec![a, b]]);
    (s, a, b)
}
