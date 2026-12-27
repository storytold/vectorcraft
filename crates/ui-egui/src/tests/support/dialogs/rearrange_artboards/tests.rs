fn app(artboards: u32) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 100, "height": 50, "artboards": artboards})).unwrap();
    app
}

fn origins(app: &VectorcraftApp) -> Vec<(f64, f64)> {
    app.session.active().unwrap().doc.artboards.iter().map(|a| (a.rect.x0, a.rect.y0)).collect()
}

/// Opens the dialog as the menu item does.
fn open_from_menu(app: &mut VectorcraftApp) {
    let (id, p) = crate::menus::click_target("Rearrange All Artboards…", CMD, &Value::Null);
    crate::menus::invoke(app, &id, p);
}

fn open_id(app: &VectorcraftApp) -> DialogId {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().map(|d| d.id)).unwrap()
}

/// Sets `edits` in the open dialog in order; the first refusal is returned.
fn set(app: &VectorcraftApp, edits: &[(&str, Value)]) -> Result<(), String> {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), open_id(app));
    edits.iter().try_for_each(|(field, value)| app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, field, value.clone())))
}

/// Presses OK and runs the host pump, which runs the command.
fn ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), open_id(app));
    app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
}

/// The open dialog's fields.
fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().and_then(|d| d.fields.clone())).unwrap()
}

/// Three artboards of 100 x 50 with a square on the second one.
fn app_with_art() -> VectorcraftApp {
    let mut app = app(3);
    let second = origins(&app)[1];
    app.run("shape.rectangle", json!({"x": second.0 + 10.0, "y": second.1 + 10.0, "width": 20, "height": 20})).unwrap();
    app
}
