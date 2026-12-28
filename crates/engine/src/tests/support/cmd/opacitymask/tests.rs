fn session_with_two() -> (Session, u64, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
    (s, a, b)
}

fn select(s: &mut Session, ids: &[u64]) {
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
}
