/// A document with one selected rectangle and the Selection tool. `on` turns Escape Deselects on; otherwise the
/// preference keeps its default.
fn app_with_selection(on: bool) -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    if on {
        app.run("prefs.set", json!({"key": "escapeDeselects", "value": true})).unwrap();
    }
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn escape_event(pressed: bool, modifiers: Modifiers, repeat: bool) -> egui::Event {
    egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat, modifiers }
}

fn selected(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().selection.objects.len()
}
