/// An app with two unstroked squares (selected); `web` gives it a download service (recorded in
/// the log) instead of a file manager.
fn app(web: bool) -> (VectorcraftApp, Log, [u64; 2]) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            l.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    } else {
        services.reveal = Some(Box::new(move |path: &str| {
            l.borrow_mut().push((path.to_string(), vec![]));
            Ok(())
        }));
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.session.paint.stroke = vectorcraft_color::Paint::None;
    let mut rect = |x: f64| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let ids = [rect(10.0), rect(100.0)];
    app.run("select.set", json!({"ids": ids})).unwrap();
    (app, log, ids)
}

/// [`app`] with a 3D asset named Solid in mesh format `format` and a picture asset named Flat.
fn solid_and_flat(web: bool, format: &str) -> (VectorcraftApp, Log, [u64; 2]) {
    let (mut app, log, [a, b]) = app(web);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {}})).unwrap();
    let solid = app.run("assets.add3D", json!({"ids": [a], "format": format})).unwrap()["assets"][0].as_u64().unwrap();
    let flat = app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap()["assets"][0].as_u64().unwrap();
    app.run("assets.rename", json!({"asset": solid, "name": "Solid"})).unwrap();
    (app, log, [solid, flat])
}
