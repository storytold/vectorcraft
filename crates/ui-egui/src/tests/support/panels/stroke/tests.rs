/// A line with weight 6 whose stroke has `profile` (a list of width points, or a profile id), or the uniform one.
fn profiled_line(profile: Option<Value>) -> (VectorcraftApp, Value) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let path = app.run("shape.line", json!({"x1": 10, "y1": 50, "x2": 90, "y2": 50})).unwrap();
    app.run("stroke.set", json!({"weight": 6})).unwrap();
    match profile {
        Some(Value::String(id)) => app.run("stroke.set", json!({"profile": id})).unwrap(),
        Some(points) => app.run("stroke.widthProfile.set", json!({"ids": [path["id"]], "points": points})).unwrap(),
        None => Value::Null,
    };
    (app, path)
}
