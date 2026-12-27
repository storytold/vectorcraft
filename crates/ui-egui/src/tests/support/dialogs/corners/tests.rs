/// A selected 100 pt live square at (100, 100).
fn app() -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app = crate::testing::windowed(app); // PLAN: assumed path of sh.SH4
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    (app, id)
}

fn live(app: &VectorcraftApp, id: u64) -> LiveShape {
    let Some(NodeKind::Path { live: Some(l), .. }) = app.session.active().unwrap().doc.node(NodeId(id)).map(|n| n.kind.clone()) else {
        panic!("not live")
    };
    *l
}

fn corners(app: &VectorcraftApp, id: u64) -> ([f64; 4], [CornerKind; 4]) {
    let LiveShape::Rectangle { radii, kinds, .. } = live(app, id) else { panic!("not a rectangle") };
    (radii, kinds)
}

fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().unwrap().with(f)
}

fn is_open(app: &VectorcraftApp) -> bool {
    with(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).is_some())
}

fn set(app: &VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
}

/// Presses OK; the app's frames then run the held answer and close the dialog on it.
fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    with(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
    for _ in 0..2 {
        crate::testing::app_frame(app, &ctx, egui::RawInput::default());
    }
}
