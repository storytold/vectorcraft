/// An empty app with a window.
pub fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the test app has a window")
}

/// The open dialog `key` names.
pub fn open_dialog(app: &VectorcraftApp, key: &str) -> Option<OpenDialog> {
    app.dialogs()?.with(|h| h.open_dialogs().into_iter().find(|d| d.key.as_deref() == Some(key)))
}

/// Whether a dialog `key` names is open.
pub fn is_open(app: &VectorcraftApp, key: &str) -> bool {
    open_dialog(app, key).is_some()
}

/// The fields of the open dialog `key` names, as automation lists them.
pub fn fields(app: &VectorcraftApp, key: &str) -> Value {
    open_dialog(app, key).and_then(|d| d.fields).expect("the dialog is open and lists its fields")
}

/// Sets `field` of the open dialog as the control channel does; `Err` is the dialog's refusal.
pub fn try_set(app: &VectorcraftApp, key: &str, field: &str, value: Value) -> Result<(), String> {
    let id = open_dialog(app, key).ok_or("the dialog is not open")?.id;
    let windows = app.dialogs().ok_or("no window")?;
    windows.with(|h| h.set_json_field(&ctx(app), id, field, value))
}

/// [`try_set`] that must succeed.
pub fn set(app: &VectorcraftApp, key: &str, field: &str, value: Value) {
    try_set(app, key, field, value).expect("the dialog takes the value");
}

/// Presses OK on the open dialog `key` names and lets the host run the import: `Err` is the reason
/// the import refused, with the dialog left open.
pub fn confirm(app: &mut VectorcraftApp, key: &str) -> Result<(), String> {
    let id = open_dialog(app, key).ok_or("the dialog is not open")?.id;
    let windows = app.dialogs().ok_or("no window")?;
    let ctx = ctx(app);
    windows.with(|h| h.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    let state = windows.with(|h| h.held_state(id));
    match state {
        Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_owned()),
        Some(HeldOk::Accepted) => {
            windows.with(|h| h.confirm_by_id(&ctx, id));
            Ok(())
        }
        Some(_) => Err("the import did not answer".into()),
        None if is_open(app, key) => Err("OK was not filed".into()),
        None => Ok(()),
    }
}

/// Cancels the open dialog `key` names.
pub fn cancel(app: &VectorcraftApp, key: &str) {
    let Some(id) = open_dialog(app, key).map(|d| d.id) else { return };
    if let Some(windows) = app.dialogs() {
        windows.with(|h| h.cancel_by_id(&ctx(app), id));
    }
}
