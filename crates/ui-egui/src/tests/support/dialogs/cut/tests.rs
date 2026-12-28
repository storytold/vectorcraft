fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app
}

/// One app frame: the pumps run and the dialogs draw.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().unwrap().with(f)
}

fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    put(app, key, value);
    frame(app);
}

/// Sets `key` without a frame, so the pump has not seen it.
fn put(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
}

fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
    frame(app);
    frame(app);
}

/// A document with a 72 pt (25.4 mm) square selected, and Cut opened from the File menu.
fn opened() -> VectorcraftApp {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    app
}
