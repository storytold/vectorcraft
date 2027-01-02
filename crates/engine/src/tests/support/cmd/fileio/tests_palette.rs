/// A 40×30 pt document with a red rectangle and a blue ellipse, no strokes.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 30})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 30})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 22, "y": 5, "width": 15, "height": 20})).unwrap();
    // Fills the new ellipse (selected).
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s
}
