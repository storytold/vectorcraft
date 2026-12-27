fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn ratio(r: &Value) -> f64 {
    r["ratio"].as_f64().unwrap()
}

/// A selected black square at (50, 50)–(150, 150) over the artboard's white.
fn black_square() -> Session {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s
}
