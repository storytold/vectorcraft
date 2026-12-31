/// An app with two rectangles, neither selected, and a blank toolbar called Mine.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    crate::testing::windowed(app)
}

fn commands(app: &VectorcraftApp) -> Vec<String> {
    app.ui.custom_toolbars[0].commands.clone()
}
