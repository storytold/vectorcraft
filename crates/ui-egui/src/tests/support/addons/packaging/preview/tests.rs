/// An app with a tray blank (a 100 pt base at x 140 to 240, y 140 to 240, and a 40 pt wall on each
/// side) and a red square printed on the base, nothing selected → (app, the red square's id).
fn app() -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let path = |app: &mut VectorcraftApp, d: &str| app.run("path.create", json!({ "d": d })).unwrap()["id"].as_u64().unwrap();
    let outline = path(&mut app, "M140 100 L240 100 L240 140 L280 140 L280 240 L240 240 L240 280 L140 280 L140 240 L100 240 L100 140 L140 140 Z");
    let creases = [
        path(&mut app, "M140 140 L240 140"),
        path(&mut app, "M240 140 L240 240"),
        path(&mut app, "M240 240 L140 240"),
        path(&mut app, "M140 240 L140 140"),
    ];
    app.run("addon.packaging.setRole", json!({ "role": "cut", "ids": [outline] })).unwrap();
    app.run("addon.packaging.setRole", json!({ "role": "crease", "ids": creases })).unwrap();
    let red = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 180, "height": 180})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({ "ids": [red] })).unwrap();
    app.run("paint.setFill", json!({ "color": "#ff0000" })).unwrap();
    app.run("paint.setStroke", json!({ "none": true })).unwrap();
    app.run("object.arrange.sendToBack", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.now_override = Some(0.0);
    (app, red)
}
