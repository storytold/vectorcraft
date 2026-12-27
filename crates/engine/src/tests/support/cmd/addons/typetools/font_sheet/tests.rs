fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}
