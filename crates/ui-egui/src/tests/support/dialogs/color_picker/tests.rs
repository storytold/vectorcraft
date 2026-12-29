fn app() -> (VectorcraftApp, egui::Context) {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    *app.ui_ctx_mut() = Some(ctx.clone());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    (app, ctx)
}

fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let mut out = ctx.run_ui(Default::default(), |ui| super::pump(app, ui.ctx()));
    out.textures_delta.clear();
}

fn fill_hex(app: &VectorcraftApp) -> String {
    crate::panels::current_paints(app).0.color().unwrap().to_hex()
}

fn id(app: &VectorcraftApp) -> DialogId {
    app.picker_ids().last().copied().unwrap()
}

/// `ui.dialog.set {field: "color"}` on the newest picker, then a pass.
fn set_hex(app: &mut VectorcraftApp, ctx: &egui::Context, hex: &str) {
    let id = id(app);
    app.dialogs().unwrap().with(|h| h.set_json_field(ctx, id, "color", json!(hex)).unwrap());
    frame(app, ctx);
}

fn ok(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let id = id(app);
    assert!(app.dialogs().unwrap().with(|h| h.confirm_by_id(ctx, id)));
    frame(app, ctx);
}

fn cancel(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let id = id(app);
    assert!(app.dialogs().unwrap().with(|h| h.cancel_by_id(ctx, id)));
    frame(app, ctx);
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn gradient_stop_hexes(app: &VectorcraftApp, stroke: bool) -> Vec<String> {
    let (fill, line) = crate::panels::current_paints(app);
    let paint = if stroke { line } else { fill };
    match paint {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color.to_hex()).collect(),
        other => panic!("expected gradient, got {other:?}"),
    }
}

fn area_type(app: &mut VectorcraftApp) -> Value {
    let text = json!({"x": 20, "y": 100, "area": {"width": 80, "height": 60}, "text": "Hi"});
    json!({"ids": [app.run("text.create", text).unwrap()["id"]]})
}

/// The paint shown by the fill (or stroke) proxy.
fn paint_of(app: &VectorcraftApp, stroke: bool) -> Paint {
    let (fill, line) = crate::panels::current_paints(app);
    if stroke { line } else { fill }
}

fn set_cmd(stroke: bool) -> &'static str {
    if stroke { "paint.setStroke" } else { "paint.setFill" }
}

/// [`app`] with global swatch "Ink" (a spot color with `spot`).
fn app_with_ink(spot: bool) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = app();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0066cc", "global": true, "spot": spot})).unwrap();
    (app, ctx)
}

/// A blue outside the CMYK gamut that no library has.
const VIVID: Color = Color::Rgb { r: 3.0 / 255.0, g: 7.0 / 255.0, b: 250.0 / 255.0 };
