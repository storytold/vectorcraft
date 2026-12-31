fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 600, "height": 600})).unwrap();
    app
}

/// The children of the newest flare (a group named Flare), by name.
fn flare_parts(app: &VectorcraftApp) -> Vec<String> {
    let doc = &app.session.doc().unwrap().doc;
    let flare = doc.layers[0].children().unwrap().iter().rev().find(|n| n.name.as_deref() == Some("Flare")).expect("a flare");
    let NodeKind::Group { children, .. } = &flare.kind else { panic!("a flare is a group") };
    children.iter().filter_map(|c| c.name.clone()).collect()
}

/// The id of the open Flare Tool Options.
fn id(app: &VectorcraftApp) -> DialogId {
    app.dialogs()
        .unwrap()
        .with(|host| host.open_dialogs().into_iter().find(|d| d.key.as_deref() == Some(KIND)).map(|d| d.id))
        .expect("the dialog is open")
}

/// The open dialog's values.
fn fields(app: &VectorcraftApp) -> Value {
    let id = id(app);
    app.dialogs().unwrap().with(|host| host.open_dialogs().into_iter().find(|d| d.id == id).and_then(|d| d.fields)).expect("it lists its fields")
}

fn set(app: &VectorcraftApp, key: &str, value: Value) {
    let (ctx, id) = (window(app), id(app));
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value)).unwrap();
}

/// The test app's window context.
fn window(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the app has a window")
}

/// One frame's pump.
fn pump(app: &mut VectorcraftApp) {
    let ctx = window(app);
    crate::dialogs::host::pump(app, &ctx);
}

/// Presses OK and lets the held answer through.
fn press_ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (window(app), id(app));
    app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    pump(app);
}

fn press_cancel(app: &mut VectorcraftApp) {
    let (ctx, id) = (window(app), id(app));
    app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id));
    pump(app);
}
