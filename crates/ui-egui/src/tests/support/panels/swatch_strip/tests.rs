/// A document with three global color swatches (art painted with one stays linked to it) and a gradient swatch,
/// and one selected rectangle.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    for (name, color) in [("Strip Red", "#cc2222"), ("Strip Green", "#22aa44"), ("Strip Blue", "#2244cc")] {
        app.run("swatch.new", json!({"name": name, "color": color, "global": true})).unwrap();
    }
    let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
    app.run("swatch.new", json!({"name": "Strip Ramp", "gradient": ramp})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app
}
