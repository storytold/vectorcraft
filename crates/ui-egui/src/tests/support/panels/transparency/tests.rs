fn run_cmd(app: &mut VectorcraftApp, id: &str, p: serde_json::Value) -> serde_json::Value {
    app.session.execute(id, &p).unwrap()
}

fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    run_cmd(&mut app, "file.new", json!({"width": 100, "height": 100}));
    app
}

// Frame transparency regression fixtures.
fn frame_selection_app() -> (VectorcraftApp, Value) {
    let mut app = new_app();
    let id = run_cmd(&mut app, "text.create", json!({"x": 0, "y": 0, "text": "Hi", "area": {"width": 80, "height": 60}}))["id"].clone();
    run_cmd(&mut app, "appearance.addFill", json!({"ids": [id]}));
    run_cmd(&mut app, "select.typePath", json!({"ids": [id]}));
    run_cmd(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
    (app, id)
}
