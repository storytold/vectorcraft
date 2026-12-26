fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn text(s: &mut Session, t: &str) -> NodeId {
    NodeId(run(s, "text.create", json!({"x": 100, "y": 100, "text": t, "size": 20}))["id"].as_u64().unwrap())
}

fn obj(s: &Session, id: NodeId) -> TextObject {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(id).map(|n| &n.kind) else { panic!("not text") };
    (**t).clone()
}

/// A session with library `Copy` holding the text item `Sale now`: the 20 pt type "Sale now", its
/// "now" in character style `Loud` (30 pt), in the centered paragraph style `Head`. Returns the type too.
fn sale() -> (Session, NodeId) {
    let mut s = session();
    let id = text(&mut s, "Sale now");
    run(&mut s, "charStyle.new", json!({"name": "Loud", "attrs": {"size": 30.0}}));
    run(&mut s, "paraStyle.new", json!({"name": "Head", "attrs": {"justify": "Center", "space_after": 8.0}}));
    run(&mut s, "charStyle.apply", json!({"name": "Loud", "id": id.0, "start": 5, "end": 8}));
    run(&mut s, "paraStyle.apply", json!({"name": "Head", "id": id.0}));
    run(&mut s, "library.create", json!({"name": "Copy"}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    assert_eq!((&r["name"], &r["existing"], &r["kind"]), (&json!("Sale now"), &json!(false), &json!("text")));
    (s, id)
}

/// Text item `item` of the current library opened for editing: its one type object.
fn opened(s: &mut Session, item: &str) -> NodeId {
    let r = run(s, "library.editText", json!({"item": item}));
    assert_eq!((&r["item"], &r["title"], &r["warnings"]), (&json!(item), &json!(item), &json!([])), "{r}");
    type_object(s)
}

/// The one type object of the front document, opened for editing.
fn type_object(s: &Session) -> NodeId {
    let mut found = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            found.push(n.id);
        }
    });
    assert_eq!(found.len(), 1, "the item's type object is all the document holds");
    found[0]
}

/// Bytes `start`..`end` of type `id` replaced with `insert`.
fn retype(s: &mut Session, id: NodeId, start: usize, end: usize, insert: &str) {
    run(s, "text.editRange", json!({"id": id.0, "start": start, "end": end, "insert": insert}));
}

/// The text items the first library keeps.
fn kept(s: &Session) -> Vec<cmd::library::LibraryText> {
    s.libraries.all()[0].1.texts.clone()
}

/// Why `document.save` in the front document fails.
fn refused(s: &mut Session) -> String {
    s.execute("document.save", &json!({})).unwrap_err().to_string()
}

/// [`sale`]'s library in a file in `dir`: a session with a document, and the file.
#[cfg(not(target_arch = "wasm32"))]
fn sale_on_disk(dir: &std::path::Path) -> (Session, std::path::PathBuf) {
    let (mut s, _) = sale();
    let data = run(&mut s, "library.export", json!({}))["data"].clone();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "library.import", json!({"data": data}));
    let file = dir.join(format!("{}.vclibrary", s.libraries.all()[0].0));
    assert!(file.is_file());
    (s, file)
}
