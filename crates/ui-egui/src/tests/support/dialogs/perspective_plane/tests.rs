fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app
}

fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window").with(f)
}

/// The one open dialog: its id and its fields.
fn the_dialog(app: &VectorcraftApp) -> (craft::ui::dialog::DialogId, Value) {
    let d = host(app, |h| h.open_dialogs().into_iter().next()).expect("a dialog is open");
    (d.id, d.fields.unwrap_or(Value::Null))
}

fn set(app: &VectorcraftApp, field: &str, value: Value) {
    let (ctx, (id, _)) = (app.ui_ctx().clone().unwrap(), the_dialog(app));
    host(app, |h| h.set_json_field(&ctx, id, field, value)).unwrap();
}

fn pump_ok(app: &mut VectorcraftApp) {
    let (ctx, (id, _)) = (app.ui_ctx().clone().unwrap(), the_dialog(app));
    // A held OK reports `false` and files its answer for the app; the dialog closes at its next pass.
    assert!(host(app, |h| h.confirm_by_id(&ctx, id) || h.held_state(id) == Some(craft::ui::dialog::HeldOk::Waiting)), "OK is enabled");
    crate::dialogs::host::pump(app, &ctx);
}

fn ok(app: &mut VectorcraftApp) {
    pump_ok(app);
    let ctx = app.ui_ctx().clone().unwrap();
    crate::tests_synthetic::key_frame(app, &ctx, vec![]);
}
