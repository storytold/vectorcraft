fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("installed")
}

fn id(app: &VectorcraftApp) -> DialogId {
    app.dialogs().expect("window").with(|h| h.get::<HostedParamDialog>().map(|d| d.id())).expect("a hosted dialog is open")
}

/// Is a hosted dialog open?
pub fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|h| h.get::<HostedParamDialog>().is_some()))
}

/// The open dialog's values.
pub fn fields(app: &VectorcraftApp) -> DialogFields {
    app.dialogs().expect("window").with(|h| h.get::<HostedParamDialog>().map(|d| d.fields().clone())).expect("a hosted dialog is open")
}

/// Sets a field as automation does.
pub fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    try_set(app, key, value).expect("the field takes the value");
}

/// Sets a field as automation does, with the dialog's refusal.
pub fn try_set(app: &mut VectorcraftApp, key: &str, value: Value) -> Result<(), String> {
    let (ctx, id) = (ctx(app), id(app));
    app.dialogs().expect("window").with(|h| h.set_json_field(&ctx, id, key, value))
}

/// Runs the frame's pump.
pub fn pump(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    crate::dialogs::host::pump(app, &ctx);
}

/// Presses OK: the dialog files its answer, the pump answers it and the dialog finishes.
pub fn ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (ctx(app), id(app));
    let host = app.dialogs().expect("window");
    host.with(|h| h.confirm_by_id(&ctx, id));
    pump(app);
    host.with(|h| h.confirm_by_id(&ctx, id));
}

/// Presses Cancel.
pub fn cancel(app: &mut VectorcraftApp) {
    let (ctx, id) = (ctx(app), id(app));
    app.dialogs().expect("window").with(|h| h.cancel_by_id(&ctx, id));
    pump(app);
}
