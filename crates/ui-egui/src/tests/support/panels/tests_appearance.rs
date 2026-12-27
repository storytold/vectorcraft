pub(super) fn app_with_rect() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let id = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 100}))["id"].clone();
    run(&mut app, "select.set", json!({ "ids": [id] }));
    app
}

pub(super) fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
    app.session.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// One headless frame with input `events`: every text drawn, with its screen rect.
pub(super) fn frame_events(
    ctx: &egui::Context,
    app: &mut VectorcraftApp,
    events: Vec<egui::Event>,
    f: impl FnMut(&mut VectorcraftApp, &mut egui::Ui),
) -> Vec<(String, egui::Rect)> {
    frame_raw(ctx, app, egui::RawInput { events, ..Default::default() }, f)
}

/// One headless frame with input `raw`: every text drawn, with its screen rect.
pub(super) fn frame_raw(
    ctx: &egui::Context,
    app: &mut VectorcraftApp,
    raw: egui::RawInput,
    mut f: impl FnMut(&mut VectorcraftApp, &mut egui::Ui),
) -> Vec<(String, egui::Rect)> {
    let mut out = ctx.run_ui(raw, |ui| f(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::text_shapes(&out)
        .into_iter()
        .map(|(t, transform)| (t.galley.text().to_string(), transform * t.visual_bounding_rect()))
        .collect()
}

/// The id of the open effect dialog.
fn effect_dialog_id(app: &VectorcraftApp) -> DialogId {
    // PLAN: assumed `Open::id` of ef.C1's record
    app.effect_dialog_id().expect("an open effect dialog")
}

/// Whether an effect dialog is open.
pub(super) fn dialog_open(app: &VectorcraftApp) -> bool {
    app.effect_dialog_id().is_some()
}

/// Runs `f` on the window's dialog host with the window's context.
pub(super) fn with_host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost, &egui::Context) -> R) -> R {
    let ctx = app.ui_ctx().clone().expect("a window context");
    app.dialogs().expect("the window's dialog host").with(|host| f(host, &ctx))
}

/// A point of the row named by the link `name`, past the link's text: a press on the link follows it, so
/// production's tests pressed rows there.
pub(super) fn row_spot(panel: &mut Panel, name: &str) -> egui::Pos2 {
    panel.frame();
    let link = panel.rect_role(name, Role::LINK);
    egui::pos2(link.right() + 8.0, link.center().y)
}

/// Clicks the row named by the link `name` past its text, with `mods` held.
pub(super) fn click_row(panel: &mut Panel, name: &str, mods: egui::Modifiers) {
    let at = row_spot(panel, name);
    panel.click_at_with(at, mods);
}

/// Drags the row named by the link `from`, pressed past its text, onto the control named `to`.
pub(super) fn drag_row(panel: &mut Panel, from: &str, to: &str, mods: egui::Modifiers) {
    let from = row_spot(panel, from);
    let to = panel.rect(to).center();
    panel.drag_between(from, to, mods);
}
