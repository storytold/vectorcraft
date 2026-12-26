fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// Turns the bar's action or chip `action` on or off (`window.taskBar.actions`).
fn show_action(app: &mut VectorcraftApp, action: &str, visible: bool) {
    let r = app.run("window.taskBar.actions", json!({"action": action, "visible": visible})).unwrap();
    assert_eq!(r, json!({"action": action, "visible": visible}));
}
