fn rect(app: &mut VectorcraftApp, x: f64, y: f64, w: f64, h: f64) -> u64 {
    app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap()
}

fn art_height(app: &mut VectorcraftApp, name: &str) -> f64 {
    let art: vectorcraft_doc::Node = serde_json::from_value(app.run("brush.get", json!({"name": name})).unwrap()["art"].clone()).unwrap();
    art.geometric_bounds().unwrap().height()
}

/// Is the Replace Brush Art question open?
fn asks(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|host| host.get::<ReplaceArtQuestion>().is_some())
}

/// An art brush "Bar" (40 × 8 pt) painting a path, and a 40 × 20 pt rectangle: → (path, rectangle).
fn used_brush(app: &mut VectorcraftApp) -> (NodeId, u64) {
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let bar = rect(app, 10.0, 10.0, 40.0, 8.0);
    app.run("brush.new", json!({"type": "art", "name": "Bar", "ids": [bar]})).unwrap();
    let path = NodeId(rect(app, 100.0, 100.0, 80.0, 40.0));
    app.run("brush.apply", json!({"name": "Bar", "ids": [path.0]})).unwrap();
    (path, rect(app, 10.0, 40.0, 40.0, 20.0))
}
