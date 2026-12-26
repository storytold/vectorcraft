fn send(s: &mut Session, kind: PointerKind, x: f64) {
    s.pointer(&PointerEvent::new(kind, x, 100.0), ViewInfo::default()).unwrap();
}

/// Two overlapping selected rectangles, then a step that draws a third one away from them.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x: i32, y: i32| s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 80, "height": 40})).unwrap()["id"].clone();
    let pair = [rect(80, 80), rect(120, 80)];
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 500, "y": 500, "width": 40, "height": 40})).unwrap();
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    s
}

/// The undo and redo steps' labels, and the art.
type State = (Vec<String>, Vec<String>, Vec<std::sync::Arc<vectorcraft_doc::Node>>);

fn state(s: &Session) -> State {
    let st = s.doc().unwrap();
    let labels = |steps: &[HistoryEntry]| steps.iter().map(|e| e.label.clone()).collect();
    (labels(&st.history.undo), labels(&st.history.redo), st.doc.layers.clone())
}
