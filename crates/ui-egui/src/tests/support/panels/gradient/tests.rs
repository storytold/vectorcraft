// ---------- framework fixture ----------

/// A selected rectangle filled with `fill` (`paint.setFill` params).
fn app(fill: Value) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", fill).unwrap();
    app
}

// ---------- the panel in the app window ----------

/// A selected gradient stop: the panel shows its Color row.
fn select_a_stop(app: &mut VectorcraftApp) {
    app.run("paint.setFill", json!({"gradient": {}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
}

/// The Gradient panel shown at `place` in the whole app window over a selected rectangle that `setup` paints, drawn
/// in `lang`, with the catalog strings `names` as `lang` shows them. The Gradient Fill box is always asked for, so a
/// docked panel is found by it.
fn shown(lang: &str, place: Place, setup: fn(&mut VectorcraftApp), names: &[&str]) -> Shown {
    let mut app = super::super::tests_appearance::app_with_rect();
    setup(&mut app);
    let asked: Vec<&str> = names.iter().copied().chain(["Gradient Fill"]).collect();
    floated(app, "gradient", lang, place, &asked)
}
