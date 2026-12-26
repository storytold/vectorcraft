fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// A rectangle filled with white, gray and black stops at 0, 50 and 100 %, stop 0 selected, and an interaction whose
/// preview moves the white stop to 75 %, past the gray one, which `paint.editGradient` sorts to index 1.
fn previewing_a_moved_stop() -> Session {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.begin_interaction("Gradient").unwrap();
    let moved = json!([{"offset": 0.5, "color": "#808080"}, {"offset": 0.75, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": moved})).unwrap();
    s
}
