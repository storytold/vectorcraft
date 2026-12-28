fn ctx_of(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("a window")
}

pub(super) fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window").with(f)
}

/// One frame of the app's dialog pump.
pub(super) fn pump(app: &mut VectorcraftApp) {
    let ctx = ctx_of(app);
    super::host::pump(app, &ctx);
}

/// The ids of the open dialogs, the top one last.
pub(super) fn open_ids(app: &VectorcraftApp) -> Vec<DialogId> {
    host(app, |h| h.open_dialogs()).into_iter().map(|d| d.id).collect()
}

/// The values the dialog `id` reports for a script.
pub(super) fn json_fields(app: &VectorcraftApp, id: DialogId) -> Value {
    host(app, |h| h.open_dialogs()).into_iter().find(|d| d.id == id).and_then(|d| d.fields).expect("an open dialog with fields")
}

/// Sets a field of the dialog `id` as `ui.dialog.set` does.
pub(super) fn set(app: &VectorcraftApp, id: DialogId, field: &str, value: Value) {
    let ctx = ctx_of(app);
    host(app, |h| h.set_json_field(&ctx, id, field, value)).unwrap_or_else(|e| panic!("{field}: {e}"));
}

/// Answers the dialog `id` with OK: the held answer is filed, the app's pump runs it, and the next confirm closes the
/// dialog with it.
pub(super) fn accept(app: &mut VectorcraftApp, id: DialogId) {
    let ctx = ctx_of(app);
    host(app, |h| h.confirm_by_id(&ctx, id));
    pump(app);
    host(app, |h| h.confirm_by_id(&ctx, id));
    pump(app);
}

/// Cancels the dialog `id`; the pump rolls back what it previewed.
pub(super) fn dismiss(app: &mut VectorcraftApp, id: DialogId) {
    let ctx = ctx_of(app);
    host(app, |h| h.cancel_by_id(&ctx, id));
    pump(app);
}
