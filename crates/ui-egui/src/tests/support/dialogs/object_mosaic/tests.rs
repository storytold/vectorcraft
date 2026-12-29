/// An app with a 100 × 50 pt embedded image selected.
fn app_with_image() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    add_image(&mut app);
    app
}

fn add_image(app: &mut VectorcraftApp) {
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
}

/// The mosaic group's size and tile count.
fn mosaic(app: &VectorcraftApp) -> Option<(f64, f64, usize)> {
    let mut found = None;
    app.session.active()?.doc.walk(|n| {
        if n.name.as_deref() == Some("Object Mosaic") {
            let b = n.geometric_bounds().unwrap();
            found = Some(((b.width() * 1e6).round() / 1e6, (b.height() * 1e6).round() / 1e6, n.children().map_or(0, |c| c.len())));
        }
    });
    found
}

/// Runs `f` on the open dialog, `None` when none is open. // PLAN: the sheet's `dialog(app) -> &mut ObjectMosaicDialog` cannot outlive the host's lock.
fn with_dialog<R>(app: &mut VectorcraftApp, f: impl FnOnce(&mut ObjectMosaicDialog) -> R) -> Option<R> {
    app.dialogs()?.with(|host| host.get_mut::<ObjectMosaicDialog>().map(f))
}

fn is_open(app: &mut VectorcraftApp) -> bool {
    with_dialog(app, |_| ()).is_some()
}

/// The open dialog's fields.
fn fields(app: &mut VectorcraftApp) -> Value {
    with_dialog(app, |d| d.json_fields()).flatten().expect("an open dialog")
}

fn number_of(app: &mut VectorcraftApp, key: &str) -> f64 {
    fields(app)[key].as_f64().unwrap()
}

/// `ui.dialog.set` on the open dialog.
fn set(app: &mut VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = crate::testing::ui_context();
    app.dialogs().expect("a window").with(|host| host.set_json_field(&ctx, dialog_id(KIND), field, value))
}

/// OK as a click: the dialog files its answer, the app runs the command, and an accepted answer closes the dialog.
fn ok(app: &mut VectorcraftApp) {
    let ctx = crate::testing::ui_context();
    let confirm = |app: &mut VectorcraftApp| {
        app.dialogs().expect("a window").with(|host| host.confirm_by_id(&ctx, dialog_id(KIND)));
    };
    confirm(app);
    crate::dialogs::host::pump(app, &ctx);
    if app.dialogs().expect("a window").with(|host| host.held_state(dialog_id(KIND))) == Some(HeldOk::Accepted) {
        confirm(app);
    }
}

fn select_image(app: &mut VectorcraftApp) {
    let id = image_id(app);
    app.run("select.set", json!({"ids": [id]})).unwrap();
}

/// The id of the image in the document.
fn image_id(app: &VectorcraftApp) -> u64 {
    let mut id = None;
    app.session.active().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            id = Some(n.id.0);
        }
    });
    id.unwrap()
}
