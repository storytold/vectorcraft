fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app = crate::testing::windowed(app); // PLAN: assumed path of sh.SH4
    app
}

/// One app frame: the dialog pump runs and the dialogs draw, so an accepted OK closes its dialog.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().unwrap().with(f)
}

fn fields(app: &VectorcraftApp) -> DialogFields {
    with(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.fields().clone())).expect("Blend Options is open")
}

fn is_open(app: &VectorcraftApp) -> bool {
    with(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).is_some())
}

fn set(app: &VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
}

/// Presses OK; the pump then runs the held answer.
fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
    frame(app);
    frame(app);
}

fn cancel(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    frame(app);
}

fn spec(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::BlendSpec {
    match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Blend { spec, .. } => (**spec).clone(),
        _ => panic!("not a blend"),
    }
}

fn app_with_smooth_blend() -> (VectorcraftApp, u64) {
    let mut app = app();
    let id = add_blend_drawing(&mut app);
    (app, id)
}

fn add_blend_drawing(app: &mut VectorcraftApp) -> u64 {
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    for x in [0, 200] {
        app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap()
}
