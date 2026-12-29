/// A selected rectangle, for the panel's rows and footer.
fn app_with_a_selected_rectangle() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    app
}

/// The object the panel lists, as the document holds it now.
fn node(app: &VectorcraftApp) -> Arc<Node> {
    first_subject(app).expect("an object")
}

/// The undo steps of the active document.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}
