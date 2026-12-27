/// Whether a dialog is open on the app's window.
fn dialog_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|host| host.with(|h| !h.open_dialogs().is_empty()))
}

fn input_request(app: &mut VectorcraftApp, method: &str, params: Value) -> Value {
    let (req, _) = ControlRequest::new(method, params);
    let Reply::Done(r) = handle(app, &crate::testing::ui_context(), &req) else { panic!("expected immediate reply") };
    r
}

/// One host frame of `app` on `ctx` with `raw`: the input the host hands before the frame, then the
/// UI passes. `pass` runs at the start of each pass.
fn host_frame(app: &mut VectorcraftApp, ctx: &egui::Context, mut raw: egui::RawInput, mut pass: impl FnMut(&egui::Context)) {
    app.adopt_context(ctx);
    app.raw_input(ctx, &mut raw);
    craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
    let mut out = ctx.run_ui(raw, |ui| {
        pass(ui.ctx());
        app.tick(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
}

/// The input the host hands before the next frame, which publishes the passes of the frame before.
fn next_input(app: &mut VectorcraftApp, ctx: &egui::Context) {
    craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
}

fn start_shape_builder_merge(app: &mut VectorcraftApp) {
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let view = app.view_info();
    let at = |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
    crate::canvas::dispatch(app, &at(PointerKind::Move), view);
    app.session.tool_poll(view, true).unwrap();
    crate::canvas::dispatch(app, &at(PointerKind::Down), view);
    crate::canvas::dispatch(app, &at(PointerKind::Up), view);
}
