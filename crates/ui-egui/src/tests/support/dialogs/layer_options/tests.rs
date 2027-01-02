fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app
}

/// The open dialog's id.
fn open_id(app: &VectorcraftApp) -> DialogId {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().map(|d| d.id)).unwrap()
}

/// The open dialog's fields.
fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().and_then(|d| d.fields.clone())).unwrap()
}

/// Sets a field as `ui.dialog.set` does.
fn set(app: &mut VectorcraftApp, field: &str, value: Value) {
    try_set(app, field, value).unwrap();
}

fn try_set(app: &mut VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx().clone().unwrap();
    let id = open_id(app);
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, field, value))
}

/// Presses OK and runs the host pump, which runs the command; the second OK closes an accepted dialog.
fn ok(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    let id = open_id(app);
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    dialogs.with(|host| host.confirm_by_id(&ctx, id));
}
