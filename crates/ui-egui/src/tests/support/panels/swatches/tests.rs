fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

/// One frame of the panel at `time` on the app's window context.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) {
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(280.0, 700.0)));
    let mut out = ctx.run_ui(egui::RawInput { time: Some(time), screen_rect, ..Default::default() }, |ui| show(app, ui));
    out.textures_delta.clear();
}

/// The app's window context, which its dialog host lives on.
fn context(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("a window context")
}

fn doc(app: &VectorcraftApp) -> Document {
    app.session.doc().unwrap().doc.as_ref().clone()
}

/// The row `name` is: a colour group or a swatch.
fn key_of(app: &VectorcraftApp, name: &str) -> SwatchKey {
    if doc(app).swatch_groups.iter().any(|g| g.name == name) { SwatchKey::Group(name.into()) } else { SwatchKey::Swatch(name.into()) }
}

/// The panel's rows `names` selected, as the browser selects them.
fn select_rows(app: &mut VectorcraftApp, names: &[&str]) {
    let keys: Vec<SwatchKey> = names.iter().map(|n| key_of(app, n)).collect();
    app.ui.swatches_state_mut().selection = Selection::new(keys.clone(), keys.last().cloned(), keys.first().cloned());
}

/// The open dialog with `key`, the top one when several are.
fn dialog_id(app: &VectorcraftApp, key: &str) -> Option<DialogId> {
    open_dialogs(app).into_iter().rev().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id)
}

fn dialog_open(app: &VectorcraftApp, key: &str) -> bool {
    dialog_id(app, key).is_some()
}

fn dialog_field(app: &VectorcraftApp, key: &str, field: &str) -> Value {
    open_dialogs(app).into_iter().rev().find(|d| d.key.as_deref() == Some(key)).and_then(|d| d.fields?.get(field).cloned()).unwrap_or(Value::Null)
}

fn set_field(app: &mut VectorcraftApp, key: &str, field: &str, value: Value) {
    let id = dialog_id(app, key).expect("the dialog is open");
    answer_dialog(app, id, &[(field, value)], false);
}

fn confirm(app: &mut VectorcraftApp, key: &str) {
    let id = dialog_id(app, key).expect("the dialog is open");
    answer_dialog(app, id, &[], true);
}

fn cancel(app: &mut VectorcraftApp, key: &str) {
    let id = dialog_id(app, key).expect("the dialog is open");
    cancel_dialog(app, id);
}

/// One frame of the hosted dialogs, which preview live edits.
fn dialog_frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    draw_dialogs(app, ctx);
}

fn names_of(app: &VectorcraftApp, group: Option<&str>) -> Vec<String> {
    let d = &app.session.active().unwrap().doc;
    let list = match group {
        Some(g) => &d.swatch_groups.iter().find(|x| x.name == g).unwrap().swatches,
        None => &*d.swatches,
    };
    list.iter().map(|w| w.name.clone()).collect()
}

/// The app with a filled rectangle whose fill changed more times than Recent Colors keeps; → it and the recent
/// colors' hex names, newest first.
fn app_with_full_recent_colors() -> (VectorcraftApp, Vec<String>) {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    for i in 0..40u32 {
        app.run("paint.setFill", json!({"ids": [id], "color": format!("#{:02x}40{:02x}", i * 6, 255 - i * 6)})).unwrap();
    }
    let recent: Vec<String> = app.session.recent_colors.iter().map(Color::to_hex).collect();
    assert!(recent.len() > 20, "a long recent list: {}", recent.len());
    (app, recent)
}

/// The name of the Recent Colors chip of `color`: its values in its own model.
fn chip_name(color: &Color) -> String {
    crate::panels::libraries::own_value(color)
}

/// A rectangle filled with a CMYK color and then an RGB one, so Recent Colors holds the RGB color
/// first and the CMYK one second; → its id and the CMYK color.
fn art_with_two_recent_colors(app: &mut VectorcraftApp) -> (vectorcraft_doc::NodeId, Color) {
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": {"c": 10, "m": 60, "y": 20, "k": 5}, "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": "#2050a0"})).unwrap();
    let cmyk = app.session.recent_colors[1];
    assert!(matches!(cmyk, Color::Cmyk { .. }), "the second recent color is CMYK: {cmyk:?}");
    (vectorcraft_doc::NodeId(id), cmyk)
}

/// The fill of art `id`.
fn fill_of(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> Option<Paint> {
    app.session.doc().unwrap().doc.node(id).map(|n| n.appearance.fill_paint())
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}
