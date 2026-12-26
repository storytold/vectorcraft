fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

/// A 100 point boundary and a 10 point square, selected.
fn shapes(s: &mut Session) -> (NodeId, NodeId) {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let square = rect(s, 0.0, 0.0, 10.0, 10.0);
    select(s, &[boundary, square]);
    (boundary, square)
}

fn info(s: &mut Session) -> Value {
    s.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0].clone()
}
