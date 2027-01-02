/// Runs the command `id` with `p` → its result. Panics with the command and its parameters when it fails.
pub fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// The object `id` of the active document.
pub fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// How many steps the active document has to undo.
pub fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}
