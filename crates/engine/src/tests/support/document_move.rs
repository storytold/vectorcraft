/// A session with documents A, B, C and D, in that order, D current.
fn four() -> Session {
    let mut s = Session::new();
    for name in ["A", "B", "C", "D"] {
        s.execute("file.new", &json!({"name": name, "created": null})).unwrap();
    }
    s
}

fn moved(s: &mut Session, p: Value) -> Value {
    s.execute("document.move", &p).unwrap_or_else(|e| panic!("document.move {p}: {e}"))
}
