/// An app with a window for its dialogs and one open document.
fn setup() -> (egui::Context, VectorcraftApp) {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    *app.ui_ctx_mut() = Some(ctx.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    (ctx, app)
}

/// Writes `fields` into the open dialog as automation does.
fn set(app: &VectorcraftApp, ctx: &egui::Context, fields: &[(&str, Value)]) {
    let host = app.dialogs().unwrap();
    for (field, value) in fields {
        host.with(|h| h.set_json_field(ctx, dialog_id(KIND), field, value.clone())).unwrap();
    }
}

/// The colour, spot and global flags of swatch `name`.
fn swatch(app: &VectorcraftApp, name: &str) -> (Option<Color>, bool, bool) {
    let sw = app.session.active().unwrap().doc.swatch(name).unwrap();
    (sw.paint.color(), sw.spot, sw.global)
}

/// Colour management with Display P3 as the working RGB space.
fn display_p3() -> Arc<cms::Cms> {
    Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap())
}
