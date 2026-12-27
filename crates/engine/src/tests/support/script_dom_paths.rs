fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap())
}

/// A 400 × 300 pt document with two rectangles, `a` above `b`. Lists start with the topmost
/// object, so `a` is `pathItems[0]` and `b` is `pathItems[1]`.
fn doc() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    s.execute("select.none", &json!({})).unwrap();
    (s, a, b)
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

/// The layers of the active document, to show that a failed run changed nothing.
fn art(s: &Session) -> String {
    format!("{:?}", s.active().unwrap().doc.layers)
}

fn node(s: &Session, id: NodeId) -> crate::doc::Node {
    s.active().unwrap().doc.node(id).unwrap().clone()
}

/// [`doc`] with pattern `Dots` and spot swatch `Ink`, and path `a` with no fill or stroke.
fn doc_with_paints() -> (Session, NodeId) {
    let (mut s, a, _) = doc();
    let dot = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("object.pattern.make", &json!({"ids": [dot.0], "name": "Dots", "width": 20, "height": 20, "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [dot.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#2a6fb0", "spot": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [a.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [a.0], "none": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    (s, a)
}

fn is_guide(s: &Session, id: NodeId) -> bool {
    matches!(node(s, id).kind, NodeKind::Path { guide: true, .. })
}
