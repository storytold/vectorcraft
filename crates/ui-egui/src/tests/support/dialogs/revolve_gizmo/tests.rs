/// The dialog of `effect` over what `build` makes in a new document, its Preview `on`.
fn dialog(effect: &str, build: &[(&str, Value)], on: bool) -> ThreeD {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":300,"height":300})).unwrap();
    for (id, p) in build {
        app.run(id, p.clone()).unwrap();
    }
    let mut h = ThreeD::new(app);
    // The first frames give the app its window and lay the canvas out.
    h.settle();
    h.open(json!({"effect": effect, "item": null}));
    if !on {
        h.set("preview", json!(false));
    }
    h
}

fn is_open(h: &ThreeD) -> bool {
    h.app().three_d_dialog().is_some()
}
