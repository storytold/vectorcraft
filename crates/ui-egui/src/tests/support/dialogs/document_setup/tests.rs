/// The dialog's id.
fn id() -> DialogId {
    dialog_id(super::KIND)
}

/// An app with a 200 × 200 document and a window to show dialogs in.
fn new_app() -> (VectorcraftApp, egui::Context) {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    *app.ui_ctx_mut() = Some(ctx.clone());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    (app, ctx)
}

/// An app with Document Setup open.
fn setup_open() -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = new_app();
    app.run("file.documentSetup", json!({})).unwrap();
    (app, ctx)
}

/// Sets the field `key` as the automation channel does.
fn set(app: &VectorcraftApp, ctx: &egui::Context, key: &str, value: Value) {
    app.dialogs().unwrap().with(|h| h.set_json_field(ctx, id(), key, value)).unwrap();
}

fn fields(app: &VectorcraftApp) -> DialogFields {
    app.dialogs().unwrap().with(|h| h.get_by_id::<HostedPropertiesDialog>(id()).map(|d| d.fields().clone())).unwrap()
}

fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.get_by_id::<HostedPropertiesDialog>(id()).is_some())
}

/// Runs one frame of the dialog host.
fn frame(app: &VectorcraftApp, ctx: &egui::Context) {
    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 900.0))), ..Default::default() };
    let dialogs = app.dialogs().unwrap();
    let mut out = ctx.run_ui(raw, |ui| dialogs.with(|h| h.run(ui)));
    out.textures_delta.clear();
}

/// Frames enough for the dialog to show its tab and apply answers.
fn settle(app: &VectorcraftApp, ctx: &egui::Context) {
    for _ in 0..4 {
        frame(app, ctx);
    }
}

/// Presses OK: whether the app accepted it (the dialog then closes).
fn press_ok(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|h| h.confirm_by_id(ctx, id()));
    crate::dialogs::host::pump(app, ctx);
    let accepted = dialogs.with(|h| matches!(h.held_state(id()), Some(HeldOk::Accepted)));
    if accepted {
        dialogs.with(|h| h.confirm_by_id(ctx, id()));
    }
    accepted
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// Document Setup open on `tab` over a 200 × 200 document, drawn in the panel harness.
fn setup_panel(tab: &str) -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1280.0, 1100.0));
    panel.app().run("file.documentSetup", json!({})).unwrap();
    set(&panel.app(), panel.ctx(), "tab", json!(tab));
    panel.frame();
    panel.frame();
    panel
}

/// The dialog's values in the panel harness.
fn panel_values(panel: &Panel) -> serde_json::Map<String, Value> {
    super::json_map(&fields(&panel.app()))
}

/// Clicks OK in the panel harness: the dialog closes with the values applied.
fn panel_ok(panel: &mut Panel) {
    panel.click("OK");
    let app = panel.app();
    assert!(!is_open(&app), "{}", app.ui.status);
}

/// [`wide_space_grid`] before the dialog's first pass.
fn undrawn_wide_space_grid(first: &str) -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"})).unwrap();
    app.run("swatch.new", json!({"name": "Setup blue", "color": "#336699"})).unwrap();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("document.setup", json!({"gridColors": [first, "#cccccc"]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(vec2(1280.0, 1100.0));
    panel.app().run("file.documentSetup", json!({})).unwrap();
    set(&panel.app(), panel.ctx(), "tab", json!("Transparency"));
    panel
}

/// The color that the hex field of the first grid color shows.
fn first_grid_hex(panel: &Panel) -> Option<Color> {
    panel.value_role("Grid Colors: 1", Role::TEXT_INPUT).and_then(|value| Color::from_hex(&value))
}

/// A new document with a red square → the app, its window and the square.
fn red_square() -> (VectorcraftApp, egui::Context, NodeId) {
    let (mut app, ctx) = new_app();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": "#ff0000"})).unwrap();
    (app, ctx, NodeId(id))
}

fn fill(app: &VectorcraftApp, id: NodeId) -> Paint {
    app.session.active().unwrap().doc.node(id).unwrap().appearance.fill().unwrap().paint.clone()
}

/// Opens Document Setup on the Color tab and sets `values` in it.
fn color_tab(app: &mut VectorcraftApp, ctx: &egui::Context, values: Value) {
    app.run("file.documentSetup", json!({})).unwrap();
    set(app, ctx, "tab", json!("Color"));
    for (k, v) in values.as_object().unwrap() {
        set(app, ctx, k, v.clone());
    }
}

/// The Light pair a new document's transparency grid starts with.
const LIGHT: [&str; 2] = ["#ffffff", "#cccccc"];

fn hex(h: &str) -> Color {
    Color::from_hex(h).unwrap_or_else(|| panic!("bad hex {h}"))
}

/// The grid colors the dialog holds.
fn dialog_grid(app: &VectorcraftApp) -> Vec<Color> {
    let map = super::json_map(&fields(app));
    map["gridColors"].as_array().unwrap().iter().map(|c| vectorcraft_engine::cmd::color_value(c).unwrap()).collect()
}

/// Document Setup open on its Transparency tab, drawn.
fn transparency_tab() -> (VectorcraftApp, egui::Context) {
    let (app, ctx) = setup_open();
    set(&app, &ctx, "tab", json!("Transparency"));
    settle(&app, &ctx);
    (app, ctx)
}
