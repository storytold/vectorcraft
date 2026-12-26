fn app() -> VectorcraftApp {
    VectorcraftApp::new(Session::new(), crate::Services::default())
}

fn new_doc(app: &mut VectorcraftApp, dirty: bool) {
    app.run("file.new", json!({ "width": 100, "height": 100 })).unwrap();
    if dirty {
        app.run("shape.rectangle", json!({ "x": 0, "y": 0, "width": 10, "height": 10 })).unwrap();
    }
}
