/// An app with a window context and a 40 pt square, and the gallery open on it. Returns the square's id.
fn drawing() -> (VectorcraftApp, egui::Context, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    *app.ui_ctx_mut() = Some(ctx.clone());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    super::open(&mut app, &json!({})).unwrap();
    (app, ctx, id)
}

fn id() -> DialogId {
    dialog_id(super::KEY)
}

/// `ui.dialog.set` on the gallery.
fn set(app: &VectorcraftApp, ctx: &egui::Context, field: &str, value: Value) {
    app.dialogs().unwrap().with(|host| host.set_json_field(ctx, id(), field, value)).unwrap();
}

/// The pump of one frame: the canvas preview, the held OK and the file asks.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    crate::dialogs::host::pump(app, ctx);
}

fn effects(app: &VectorcraftApp, node: u64) -> Vec<vectorcraft_doc::Effect> {
    app.session.active().unwrap().doc.node(NodeId(node)).unwrap().appearance.effects.clone()
}

/// The gallery over a window, with two Neon Glow layers in their default color and the lower one selected. Returns
/// the square's id too.
fn two_neon_glows() -> (crate::tests::panel_harness::Panel, u64) {
    two_neon_glows_in(vectorcraft_color::cms::SRGB)
}

/// [`two_neon_glows`] over a drawing in the RGB space `profile`.
fn two_neon_glows_in(profile: &str) -> (crate::tests::panel_harness::Panel, u64) {
    let app = VectorcraftApp::new(Session::new(), Default::default());
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 700.0));
    let node = open_over_new_drawing(&mut panel, profile);
    (panel, node)
}

/// Opens the gallery with two Neon Glow layers over a rectangle of a new drawing in the RGB space `profile`, and gives
/// the rectangle's id.
fn open_over_new_drawing(panel: &mut crate::tests::panel_harness::Panel, profile: &str) -> u64 {
    let node = {
        let mut app = panel.app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        if profile != vectorcraft_color::cms::SRGB {
            app.run("edit.assignProfile", json!({"rgb": profile})).unwrap();
        }
        let node = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        super::open(&mut app, &json!({})).unwrap();
        node["id"].as_u64().unwrap()
    };
    set_in(panel, "filter", json!("artistic.neonGlow"));
    set_in(panel, "add", json!(true));
    set_in(panel, "select", json!(0));
    panel.frame();
    node
}

/// [`set`] on the gallery of `panel`, then a frame.
fn set_in(panel: &mut crate::tests::panel_harness::Panel, field: &str, value: Value) {
    let ctx = panel.ctx().clone();
    set(&panel.app(), &ctx, field, value);
    panel.frame();
}

/// Presses the settings' color swatch and returns the color picker it opens over the gallery.
fn press_swatch(panel: &mut crate::tests::panel_harness::Panel) -> DialogId {
    panel.click_role("Color", craft::ui::contract::Role::COLOR_WELL);
    panel.frame();
    let open = crate::tests::picks::open_dialogs(&panel.app());
    open.iter().find(|dialog| dialog.parent == Some(id())).expect("the swatch opens a color picker over the gallery").id
}

fn ownership_stack(app: &VectorcraftApp, ctx: &egui::Context) {
    set(app, ctx, "effects", json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } }]));
}

fn hold_ok(app: &VectorcraftApp, ctx: &egui::Context) {
    assert!(!app.dialogs().unwrap().with(|host| host.confirm_by_id(ctx, id())));
}
