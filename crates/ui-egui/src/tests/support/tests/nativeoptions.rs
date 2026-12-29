/// Gives `app` a window to host dialogs in.
pub(super) fn host(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx_mut().get_or_insert_with(egui::Context::default).clone();
    crate::testing::install(&ctx);
}

/// One frame of the host (which opens a queued question), then the pump; first the answers of the save panels, as a
/// frame's tick takes them.
pub(super) fn pass(app: &mut VectorcraftApp) {
    let Some(ctx) = app.ui_ctx().clone() else { return };
    crate::tests_svg::picked(app);
    let Some(dialogs) = app.dialogs() else { return };
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| dialogs.with(|host| host.run(ui)));
    out.textures_delta.clear();
    dialogs::host::pump(app, &ctx);
}

/// The open dialogs, the top one last.
fn open_dialogs(app: &VectorcraftApp) -> Vec<OpenDialog> {
    app.dialogs().map(|d| d.with(|host| host.open_dialogs())).unwrap_or_default()
}

/// Sets `fields` on the top dialog and answers it: OK when `ok`, else Cancel.
pub(super) fn answer(app: &mut VectorcraftApp, fields: &[(&str, Value)], ok: bool) {
    pass(app);
    let ctx = app.ui_ctx().clone().unwrap();
    for (field, value) in fields {
        app.dialogs().unwrap().with(|host| {
            let id = host.open_dialogs().last().unwrap().id;
            host.set_json_field(&ctx, id, field, value.clone()).unwrap_or_else(|e| panic!("{field}: {e}"));
        });
        // A row this one enables (All after Save each artboard) takes input once the dialog showed it.
        pass(app);
    }
    app.dialogs().unwrap().with(|host| {
        let id = host.open_dialogs().last().unwrap().id;
        if ok {
            host.confirm_by_id(&ctx, id);
        } else {
            host.cancel_by_id(&ctx, id);
        }
    });
    // OK is held: the pump accepts the options, and the next frame closes the dialog and goes on with the save.
    pass(app);
    pass(app);
}

/// The files the replace question open now names.
pub(super) fn replace_files(app: &VectorcraftApp) -> Option<Vec<String>> {
    dialogs::confirm::open_replace_files(app)
}
