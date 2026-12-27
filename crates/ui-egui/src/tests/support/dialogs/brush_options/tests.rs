fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the test app has a context")
}

/// Whether Brush Options is open.
fn is_open(app: &VectorcraftApp) -> bool {
    app.ui.brush_options.is_some()
}

fn open_id(app: &VectorcraftApp) -> DialogId {
    app.ui.brush_options.expect("Brush Options is open")
}

/// Opens Brush Options of brush `name`.
fn open(app: &mut VectorcraftApp, name: &str) {
    app.run("ui.brushOptions", json!({ "name": name })).unwrap();
    assert!(is_open(app), "{name}");
}

/// The values of the open Brush Options dialog.
fn fields_of(app: &VectorcraftApp) -> DialogFields {
    let id = open_id(app);
    let dialogs = app.dialogs().expect("a window");
    dialogs.with(|host| host.get_by_id::<HostedParamDialog>(id).map(|dialog| dialog.fields().clone())).expect("the dialog is open")
}

/// Sets fields of the open dialog as automation does.
fn set(app: &mut VectorcraftApp, fields: Value) {
    let (id, ctx) = (open_id(app), ctx(app));
    let dialogs = app.dialogs().expect("a window");
    for (key, value) in fields.as_object().unwrap() {
        dialogs.with(|host| host.set_json_field(&ctx, id, key, value.clone())).unwrap_or_else(|error| panic!("{key}: {error}"));
    }
}

/// Presses OK: the held OK is answered by the app's pump, which then lets the dialog close. An error
/// is the reason the dialog stays open.
fn confirm(app: &mut VectorcraftApp) -> Result<(), String> {
    let (id, ctx) = (open_id(app), ctx(app));
    let dialogs = app.dialogs().expect("a window");
    for _ in 0..2 {
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        super::super::host::pump(app, &ctx);
    }
    match dialogs.with(|host| host.held_state(id)) {
        Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_string()),
        _ if is_open(app) => Err("the dialog is still open".into()),
        _ => Ok(()),
    }
}

/// Cancels the open dialog.
fn cancel(app: &mut VectorcraftApp) {
    let (id, ctx) = (open_id(app), ctx(app));
    app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id));
    super::super::host::pump(app, &ctx);
}

/// Runs one 1200 × 900 frame with `events`: the dialogs draw, then the app's pump runs.
fn frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) {
    use egui::{Pos2, Rect};
    let ctx = ctx(app);
    let dialogs = app.dialogs().expect("a window");
    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 900.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        dialogs.with(|host| host.run(ui));
        super::super::host::pump(app, ui.ctx());
    });
    out.textures_delta.clear();
}

fn draw_hosted_options(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    super::super::host::pump(app, ui.ctx());
}

/// A level line, selected, painted with brush `brush`.
fn brushed_line(app: &mut VectorcraftApp, y: f64, brush: &str) -> u64 {
    let id = app.run("shape.line", json!({"x1": 20, "y1": y, "x2": 220, "y2": y})).unwrap()["id"].as_u64().unwrap();
    app.run("brush.apply", json!({"name": brush, "ids": [id]})).unwrap();
    id
}

/// A path painted with brush `name`, and the height of the art its stroke draws.
fn brushed(app: &mut VectorcraftApp, name: &str) -> (vectorcraft_doc::NodeId, f64) {
    let id = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 280, "y2": 100})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    app.run("brush.apply", json!({ "name": name, "ids": [id.0] })).unwrap();
    (id, drawn_height(app, id))
}

fn drawn_height(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> f64 {
    let st = app.session.active().unwrap();
    let pieces = vectorcraft_brush::node_pieces(&st.doc, st.doc.node(id).unwrap()).unwrap();
    vectorcraft_brush::pieces_bounds(&pieces).unwrap().height()
}

/// The own brush settings of the first stroke of path `id`.
fn own_options(app: &VectorcraftApp, id: u64) -> Value {
    let st = app.session.active().unwrap().doc.node(NodeId(id)).and_then(|n| n.appearance.stroke().cloned()).unwrap();
    Value::Object(st.brush_options)
}

fn select(app: &mut VectorcraftApp, ids: &[u64]) {
    app.run("select.set", json!({ "ids": ids })).unwrap();
}
