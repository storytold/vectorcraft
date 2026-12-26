/// One app frame pressing `key`, after an empty frame that builds the board's keymap.
fn press(app: &mut VectorcraftApp, key: Key) {
    let ctx = crate::testing::ui_context();
    key_frame(app, &ctx, vec![]);
    let ev = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    key_frame(app, &ctx, vec![ev]);
}

fn artboard_keys_app(boards: usize) -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400, "artboards": boards})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("artboard");
    (app, id)
}
