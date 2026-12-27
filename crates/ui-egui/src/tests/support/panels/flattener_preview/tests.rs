/// A half-transparent blue rectangle over type, and a green square apart.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("text.create", json!({"x": 20, "y": 80, "text": "Under", "size": 48})).unwrap();
    let top = app.run("shape.rectangle", json!({"x": 10, "y": 30, "width": 200, "height": 80})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#3366cc", "ids": [top]})).unwrap();
    app.run("transparency.set", json!({"ids": [top], "opacity": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 240, "y": 140, "width": 40, "height": 40})).unwrap();
    app
}
