fn existing_effect(effect: &str) -> ThreeD {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    app.run("effect.apply", json!({"effect": effect, "item": null, "params": {"rotationX": 12.345}})).unwrap();
    let mut h = ThreeD::new(app);
    h.settle();
    h
}
