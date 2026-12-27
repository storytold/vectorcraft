fn undo_depth(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

fn rect(app: &mut VectorcraftApp, x: f64, y: f64, w: f64, h: f64) -> serde_json::Value {
    app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].clone()
}

/// A square path, not a live shape, its top-left corner at (`x`, 50) → its id.
fn square_path(app: &mut VectorcraftApp, x: f64) -> u64 {
    let id = rect(app, x, 50.0, 100.0, 100.0);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    id.as_u64().unwrap()
}

/// The radius and kind of each corner of path `id`, from the top-left clockwise.
fn path_corners(app: &VectorcraftApp, id: u64) -> Vec<(f64, craft_geom::shapes::CornerKind)> {
    let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
    (0..4).map(|k| (lc.radius(k), lc.kind(k))).collect()
}

/// A rectangle at 100, 100, 100 × 60 pt, selected, with `then` run on it, and the Transform
/// panel's reference point on the top-left square.
fn reference_setup(then: &[(&str, Value)]) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 60})).unwrap();
    for (id, p) in then {
        app.run(id, p.clone()).unwrap();
    }
    app.ui.transform_panel.reference_point = 0;
    app
}

/// Two 20 pt squares attached to a horizontal line in an Objects on Path group (`rotate` degrees),
/// with the group selected → the group.
fn objects_on_path(app: &mut VectorcraftApp, y: f64, rotate: f64) -> Value {
    let line = app.run("shape.line", json!({"x1": 20, "y1": y, "x2": 380, "y2": y})).unwrap()["id"].clone();
    let a = rect(app, 40.0, y - 60.0, 20.0, 20.0);
    let b = rect(app, 80.0, y - 60.0, 20.0, 20.0);
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let group = app.run("object.objectsOnPath.attach", json!({"path": line, "rotate": rotate})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    group
}
