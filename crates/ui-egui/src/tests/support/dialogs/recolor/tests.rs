/// An app with a new `width` by 100 document.
fn app(width: u32) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": width, "height": 100})).unwrap();
    app
}

/// Recolor Artwork opened on `app` with `params`.
fn opened(app: VectorcraftApp, params: Value) -> Recolor {
    let rc = Recolor::new(app);
    rc.app().run("ui.recolorDialog", params).unwrap();
    rc
}

fn two_red_drawings() -> (Recolor, u64, u64) {
    let mut app = app(120);
    let opening = square(&mut app, 10.0, "#ff0000");
    app.run("select.set", json!({"ids": [opening]})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let other = square(&mut app, 60.0, "#ff0000");
    app.run("select.set", json!({"ids": [other]})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    let mut rc = opened(app, json!({}));
    rc.set("method", json!(Method::Exact.id())).unwrap();
    rc.frame();
    rc.set("rows", json!([{"from": ["rgb 255 0 0"], "to": "rgb 0 255 0"}])).unwrap();
    (rc, opening, other)
}

/// A 15 pt square at (`x`, 10) filled with `fill`, without a stroke.
fn square(app: &mut VectorcraftApp, x: f64, fill: &str) -> u64 {
    let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 15, "height": 15})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": fill})).unwrap();
    app.run("paint.setStroke", json!({"ids": [id], "none": true})).unwrap();
    id
}

/// The fill of object `id`, as hex.
fn fill_hex(rc: &Recolor, id: u64) -> String {
    let app = rc.app();
    let doc = &app.session.doc().unwrap().doc;
    doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill().and_then(|f| f.paint.color()).unwrap().to_hex()
}
