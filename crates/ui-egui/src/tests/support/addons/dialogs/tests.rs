/// Clicks the Object › Plug-ins › `group` item `label`.
pub(crate) fn open_item(app: &mut VectorcraftApp, group: &str, label: &str) {
    let entries = menus::menu_entries(app);
    let item = entries.iter().find(|e| e.path == ["Object", "Plug-ins", group] && e.label == label).expect(label);
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(app, &id, p);
}

/// The window context of `app`, which its dialogs live on.
pub(crate) fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the test window's context")
}

/// The id of the one dialog open.
pub(crate) fn dialog_id(app: &VectorcraftApp) -> DialogId {
    app.dialogs().unwrap().with(|h| h.open_dialogs().first().map(|d| d.id)).unwrap()
}

/// Reads the values of the hosted dialog `id`.
pub(crate) fn read<R>(app: &VectorcraftApp, id: DialogId, f: impl FnOnce(&DialogFields) -> R) -> R {
    app.dialogs().unwrap().with(|h| f(h.get_by_id::<HostedParamDialog>(id).unwrap().fields()))
}

/// Sets a value of dialog `id` as automation does.
pub(crate) fn set(app: &VectorcraftApp, id: DialogId, key: &str, value: Value) {
    let ctx = ctx(app);
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
}

/// Presses OK of dialog `id`; whether it was enabled. A held OK reports `false` and files its answer for the app.
pub(crate) fn confirm(app: &VectorcraftApp, id: DialogId) -> bool {
    let ctx = ctx(app);
    app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id) || h.held_state(id) == Some(HeldOk::Waiting))
}

/// Presses Cancel of dialog `id`.
pub(crate) fn cancel(app: &VectorcraftApp, id: DialogId) {
    let ctx = ctx(app);
    app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
}

/// One frame, then the pump that answers what the dialogs filed.
pub(crate) fn frame(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    key_frame(app, &ctx, vec![]);
    crate::dialogs::host::pump(app, &ctx);
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn count(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers[0].children().map_or(0, Vec::len)
}

fn x0(app: &VectorcraftApp, i: usize) -> f64 {
    app.session.doc().unwrap().doc.layers[0].children().unwrap()[i].geometric_bounds().unwrap().x0
}

fn new_app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    app
}

/// Two rectangles without a stroke, both selected.
fn two_rects() -> VectorcraftApp {
    let mut app = new_app();
    select_two_rects(&mut app);
    app
}

fn select_two_rects(app: &mut VectorcraftApp) {
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    app.run("select.all", json!({})).unwrap();
}

/// Two filled rectangles, both selected.
fn two_rects_filled() -> VectorcraftApp {
    let mut app = two_rects();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    app
}

fn two_drawings() -> VectorcraftApp {
    let mut app = two_rects();
    app.run("file.new", json!({"width": 700, "height": 500})).unwrap();
    select_two_rects(&mut app);
    activate(&mut app, 0);
    app
}

fn activate(app: &mut VectorcraftApp, index: usize) {
    app.run("document.activate", json!({"index": index})).unwrap();
}
