/// A document with a bar selected → the bar's id.
fn bar() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x":40,"y":40,"width":100,"height":16})).unwrap()["id"].as_u64().unwrap();
    (s, id)
}
