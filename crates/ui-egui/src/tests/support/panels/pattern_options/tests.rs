/// A panel over a document with one pattern, "Dots", in editing mode.
fn editing_panel() -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("object.pattern.make", json!({"name": "Dots"})).unwrap();
    Panel::new(app, show)
}
