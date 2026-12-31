const LIT: Option<Mixed<bool>> = Some(Mixed::Same(true));

/// An app with a window, so its dialogs open, and a 200 pt document.
fn windowed() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

fn host(app: &VectorcraftApp) -> craft::ui::shell::WindowDialogs {
    app.dialogs().expect("a window")
}

/// The id of the dialog on top of the host's stack.
fn open_dialog(app: &mut VectorcraftApp) -> egui::Id {
    host(app).with(|h| h.stack().top()).expect("an open dialog")
}

/// The values of the open parameter dialog `id`.
fn dialog_fields(app: &VectorcraftApp, id: egui::Id) -> DialogFields {
    host(app).with(|h| h.get_by_id::<HostedParamDialog>(id).map(|d| d.fields().clone())).expect("an open parameter dialog")
}

/// Sets `fields` of the open dialog `id`, presses its OK and lets the app apply the answer; the dialog holds its OK
/// until the app takes the answer.
fn confirm_dialog(app: &mut VectorcraftApp, id: egui::Id, fields: &[(&str, Value)]) {
    crate::tests::picks::answer_dialog(app, id, fields, true);
}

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
