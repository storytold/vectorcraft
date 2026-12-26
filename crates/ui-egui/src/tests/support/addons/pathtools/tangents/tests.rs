fn circle(app: &mut VectorcraftApp, x: f64, r: f64) -> u64 {
    app.run("shape.ellipse", json!({"x": x - r, "y": 100.0 - r, "width": 2.0 * r, "height": 2.0 * r})).unwrap()["id"].as_u64().unwrap()
}

fn circles_app(xs: &[f64]) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ids: Vec<u64> = xs.iter().map(|&x| circle(&mut app, x, 10.0)).collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    app
}

fn geometry(app: &VectorcraftApp) -> Vec<vectorcraft_doc::NodeKind> {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|node| node.kind.clone()).collect()
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}
