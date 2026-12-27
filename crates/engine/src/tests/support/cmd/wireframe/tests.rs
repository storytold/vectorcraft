/// A new document with a filled 100 pt square; `effect` is applied to it when given.
fn setup(effect: Option<&str>) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = NodeId(s.execute("path.create", &json!({"d":"M100 100L200 100L200 200L100 200Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color":"#338ad6"})).unwrap();
    if let Some(effect) = effect {
        s.execute("effect.apply", &json!({"effect":effect,"item":null,"params":{}})).unwrap();
    }
    (s, id)
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn run(s: &mut Session, p: Value) -> crate::Result<Value> {
    s.execute("effect.expandAsWireframes", &p)
}
