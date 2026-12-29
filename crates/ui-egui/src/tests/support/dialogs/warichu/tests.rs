/// A selected point type object with four characters.
fn app() -> (VectorcraftApp, u64) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("text.create", json!({"x": 10, "y": 50, "text": "abcd"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, id)
}

/// (Characters Before Break, Characters After Break) of each run.
fn breaks(app: &VectorcraftApp, id: u64) -> Vec<(u8, u8)> {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.style.warichu_chars_before, r.style.warichu_chars_after)).collect(),
        _ => panic!("not text"),
    }
}
