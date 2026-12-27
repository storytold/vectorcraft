/// `#rrggbb` of display sRGB `rgb`, as the chips report it.
fn hex([r, g, b]: [f32; 3]) -> String {
    craft::theme::Srgba::new(r, g, b, 1.0).to_hex()
}

const NAMES: [&str; 4] = ["Protanopia", "Deuteranopia", "Tritanopia", "Achromatopsia"];

/// A document with a selected rectangle filled with `fill`, with Show Color Vision Preview on.
fn app(fill: Value) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": fill})).unwrap();
    app.run("ui.colorWheel", json!({"vision": true})).unwrap();
    app
}
