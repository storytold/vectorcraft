/// An app whose window's dialog host shows in a fixture, over a new 300 × 300 document.
fn shown() -> (VectorcraftApp, Fixture) {
    // PLAN: assumed `dialogs::host::window_dialogs(ctx) -> WindowDialogs` (wg.S1, hub-w2).
    let fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    *app.ui_ctx_mut() = Some(fixture.ctx().clone());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    (app, fixture)
}

fn is_open(app: &VectorcraftApp, kind: &str) -> bool {
    app.dialogs().expect("a window").with(|host| host.get_by_id::<HostedParamDialog>(dialog_id(kind)).is_some())
}

/// The values the open `kind` dialog holds.
fn open_fields(app: &VectorcraftApp, kind: &str) -> DialogFields {
    app.dialogs()
        .expect("a window")
        .with(|host| host.get_by_id::<HostedParamDialog>(dialog_id(kind)).map(|dialog| dialog.fields().clone()))
        .expect("the dialog is open")
}

/// Sets `key` of the open `kind` dialog as automation does.
fn set(app: &VectorcraftApp, fx: &Fixture, kind: &str, key: &str, value: Value) -> Result<(), String> {
    let ctx = fx.ctx().clone();
    app.dialogs().expect("a window").with(|host| host.set_json_field(&ctx, dialog_id(kind), key, value))
}

/// Two frames of the window, each followed by the module pumps: the held OK is filed in the first and answered
/// in the second.
fn settle(app: &mut VectorcraftApp, fx: &mut Fixture) {
    let ctx = fx.ctx().clone();
    for _ in 0..2 {
        fx.frame(vec![]);
        crate::dialogs::host::pump(app, &ctx);
    }
}

fn press_ok(app: &mut VectorcraftApp, fx: &mut Fixture, kind: &str) {
    let ctx = fx.ctx().clone();
    // Whether OK filed its answer shows in the asserts of the trial that pressed it.
    let _ = app.dialogs().expect("a window").with(|host| host.confirm_by_id(&ctx, dialog_id(kind)));
    settle(app, fx);
}

fn cancel(app: &mut VectorcraftApp, fx: &mut Fixture, kind: &str) {
    let ctx = fx.ctx().clone();
    let _ = app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, dialog_id(kind)));
    settle(app, fx);
}

fn drawn(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().len()
}
