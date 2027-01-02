pub fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

pub fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// The object whose ID the reply to `command` gives under `id`.
pub fn made_id(s: &mut Session, command: &str, params: serde_json::Value) -> NodeId {
    NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap())
}

/// A copy of the open document, to change or to compare with.
pub fn document_copy(s: &Session) -> vectorcraft_doc::Document {
    vectorcraft_doc::Document::clone(&s.doc().unwrap().doc)
}

/// Takes the typing in progress back out of the document, leaving its edit to be applied when it is kept.
pub fn unapply_typing(s: &mut Session) {
    let st = s.active_mut().unwrap();
    let it = st.interaction.as_ref().unwrap();
    st.doc = it.doc.clone();
    st.revision = it.revision;
}

/// Runs the unit test `path` (`tests::newdoc::...`) again in a child process of the test binary
/// → whether this is that child. For a test that changes process-wide state the tests running
/// beside it read, such as the active color settings.
pub fn in_own_process(path: &str) -> bool {
    const CHILD: &str = "VECTORCRAFT_TEST_OWN_PROCESS";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let output =
        std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", path, "--nocapture"]).env(CHILD, "1").output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{path} failed in its own process:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    false
}

/// How many steps there are to undo and to redo, and whether the document has unsaved changes.
pub fn history(s: &Session) -> (usize, usize, bool) {
    let st = s.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}
