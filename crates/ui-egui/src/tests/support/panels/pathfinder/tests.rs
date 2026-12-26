const LIT: Option<Mixed<bool>> = Some(Mixed::Same(true));

/// A document with two overlapping 50 pt squares, both selected.
fn two_squares() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    select_two_squares(&mut app, 10.0);
    app
}

/// Draw two overlapping 50 pt squares, the first at (`x`, 10), and select only them.
fn select_two_squares(app: &mut VectorcraftApp, x: f64) {
    let a = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": x + 30.0, "y": 40, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
}

/// The kind and geometric bounds of each object on the first layer.
fn objects(app: &VectorcraftApp) -> Vec<(&'static str, [f64; 4])> {
    let doc = &app.session.active().unwrap().doc;
    let kind = |n: &vectorcraft_engine::doc::Node| if matches!(n.kind, NodeKind::Path { .. }) { "path" } else { "other" };
    let bounds = |n: &vectorcraft_engine::doc::Node| n.geometric_bounds().map_or([0.0; 4], |b| [b.x0, b.y0, b.x1, b.y1]);
    doc.layers[0].children().unwrap().iter().map(|n| (kind(n), bounds(n))).collect()
}

/// Repeat Pathfinder as its key's command runs it.
fn press_repeat(app: &mut VectorcraftApp) {
    crate::menus::invoke(app, "pathfinder.repeat", json!({}));
}

/// How many compound shapes the active document holds.
fn compound_shapes(app: &VectorcraftApp) -> usize {
    let mut n = 0;
    app.session.active().unwrap().doc.walk(|node| n += usize::from(node.is_compound_shape()));
    n
}
