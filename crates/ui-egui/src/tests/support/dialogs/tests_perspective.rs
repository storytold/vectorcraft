/// One whole app frame, then the pump of the dialogs, which takes the answers the dialogs filed.
fn frame(app: &mut VectorcraftApp) {
    let ctx = window(app);
    crate::tests::synthetic::key_frame(app, &ctx, vec![]);
    super::host::pump(app, &ctx);
}

fn window(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the test app has a window context")
}

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app
}

/// Runs `f` on the window's dialog host.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("the test app has a window").with(f)
}

/// The kind of the dialog on top.
fn kind(app: &VectorcraftApp) -> Option<String> {
    host(app, |h| h.open_dialogs().pop().and_then(|d| d.key))
}

/// A field of the dialog on top.
fn field(app: &VectorcraftApp, k: &str) -> Value {
    host(app, |h| h.open_dialogs().pop().and_then(|d| d.fields).and_then(|f| f.get(k).cloned())).unwrap_or_default()
}

/// Sets a field of the dialog on top, as a script does.
fn set(app: &mut VectorcraftApp, k: &str, v: Value) -> Result<(), String> {
    let ctx = window(app);
    host(app, |h| {
        let id = h.open_dialogs().pop().ok_or("no dialog is open")?.id;
        h.set_json_field(&ctx, id, k, v)
    })
}

/// OK on the dialog on top: files its answer, which the pump runs and a later pass closes the dialog with.
fn ok(app: &mut VectorcraftApp) {
    let ctx = window(app);
    host(app, |h| {
        let id = h.open_dialogs().pop().expect("a dialog is open").id;
        h.confirm_by_id(&ctx, id)
    });
    frame(app);
    frame(app);
}

fn grid(app: &VectorcraftApp) -> PerspectiveGrid {
    PerspectiveGrid::effective(&app.session.active().unwrap().doc)
}
