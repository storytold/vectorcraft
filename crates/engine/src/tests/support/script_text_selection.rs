fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// A 400 × 300 pt document with nothing selected and point type holding `text`.
fn doc_with(text: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = s.execute("text.create", &json!({"x": 20, "y": 100, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.none", &json!({})).unwrap();
    (s, NodeId(id))
}

/// Two threaded area frames, the first one line high, with the story `text`, and the text of each.
fn threaded_with(text: &str) -> (Session, (NodeId, String), (NodeId, String)) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let mut area = |x: f64, width: f64, height: f64, text: &str| {
        let params = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}});
        NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap())
    };
    let a = area(10.0, 90.0, 18.0, text);
    let b = area(150.0, 200.0, 200.0, "");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let text = |id: NodeId| match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    let (first, second) = (text(a), text(b));
    assert!(!first.is_empty() && !second.is_empty(), "the story flows through both frames: {first:?} {second:?}");
    (s, (a, first), (b, second))
}

/// [`threaded_with`] a story of one paragraph, which starts in the first frame and goes on in the
/// second.
fn threaded() -> (Session, (NodeId, String), (NodeId, String)) {
    let frames = threaded_with("alpha beta gamma delta epsilon zeta eta theta");
    assert!(frames.2.1.contains(' '), "the second frame holds several words: {:?}", frames.2.1);
    frames
}

/// The variables most of the scripts here use: the active document and its topmost text frame.
const FRAME: &str = "var d = app.activeDocument, t = d.textFrames[0];";
