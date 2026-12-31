/// The window the tests draw in.
pub(super) const SCREEN: egui::Vec2 = egui::vec2(1600.0, 1100.0);

pub(super) fn app() -> VectorcraftApp {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

/// One frame of the whole window with `events`. The frame pumps the dialog host itself after the shell pass (wg.A18), so
/// a dialog's answer is taken in it.
pub(super) fn frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
    let ctx = app.ui_ctx().clone().expect("a window app");
    let raw = egui::RawInput { events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)), ..Default::default() };

    crate::testing::app_frame(app, &ctx, raw)
}

/// Frames until what a command just opened has measured, placed itself and run its first preview.
pub(super) fn settle(app: &mut VectorcraftApp) {
    for _ in 0..6 {
        frame(app, vec![]);
    }
}

/// The dialogs the host has open, bottom first, each with its id and the fields automation reads.
fn open_dialogs(app: &VectorcraftApp) -> Vec<(egui::Id, Value)> {
    app.dialogs()
        .map(|host| host.with(|host| host.open_dialogs().into_iter().map(|d| (d.id, d.fields.unwrap_or(Value::Null))).collect()))
        .unwrap_or_default()
}

/// Whether the host shows a dialog.
pub(super) fn is_open(app: &VectorcraftApp) -> bool {
    !open_dialogs(app).is_empty()
}

fn top(app: &VectorcraftApp) -> (egui::Id, Value) {
    open_dialogs(app).pop().expect("a dialog is open")
}

/// The fields of the top dialog, as `ui.dialog` reads them.
pub(super) fn fields(app: &VectorcraftApp) -> Value {
    top(app).1
}

/// A number field of the top dialog; `None` while it reads Mixed or is absent.
pub(super) fn field(app: &VectorcraftApp, key: &str) -> Option<f64> {
    fields(app).get(key).and_then(Value::as_f64)
}

pub(super) fn num(app: &VectorcraftApp, key: &str) -> f64 {
    field(app, key).unwrap_or(f64::NAN)
}

pub(super) fn flag(app: &VectorcraftApp, key: &str) -> bool {
    fields(app).get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Sets one field of the top dialog as `ui.dialog.set` does; a field the dialog refuses fails the test.
pub(super) fn set(app: &mut VectorcraftApp, field: &str, value: Value) {
    let (id, ctx) = (top(app).0, app.ui_ctx().clone().expect("a window app"));
    app.dialogs().expect("a window app").with(|host| host.set_json_field(&ctx, id, field, value)).unwrap_or_else(|e| panic!("{field}: {e}"));
}

pub(super) fn set_all<'a>(app: &mut VectorcraftApp, fields: impl IntoIterator<Item = (&'a str, Value)>) {
    for (field, value) in fields {
        set(app, field, value);
    }
}

/// Answers the top dialog OK or Cancel as the control channel does; the frames after it take the answer. Whether the
/// host took it (a dialog with an open child does not, nor a held OK the app refuses).
fn answer(app: &mut VectorcraftApp, ok: bool) -> bool {
    let (id, ctx) = (top(app).0, app.ui_ctx().clone().expect("a window app"));
    let taken = app.dialogs().expect("a window app").with(|host| if ok { host.confirm_by_id(&ctx, id) } else { host.cancel_by_id(&ctx, id) });
    frame(app, vec![]);
    frame(app, vec![]);
    // A held OK reports `false` at the press; the app's answer then closes the dialog.
    taken || (ok && open_dialogs(app).iter().all(|(open, _)| *open != id))
}

pub(super) fn confirm(app: &mut VectorcraftApp) -> bool {
    answer(app, true)
}

pub(super) fn cancel(app: &mut VectorcraftApp) -> bool {
    answer(app, false)
}

/// Types `text` into the number field `name` of the open dialog and leaves it with Tab.
fn type_scale(panel: &mut crate::tests::panel_harness::Panel, name: &str, text: &str) {
    use craft::ui::contract::Role as Control;
    use egui::{Key, Modifiers};

    panel.click_role(name, Control::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
}

/// The corners in the open dialog, and those of the first object's first effect.
fn free_distort_corners(app: &VectorcraftApp) -> (Value, Value) {
    let s = app.session.active().unwrap();
    let node = s.doc.node(s.selection.objects[0]).unwrap();
    (fields(app)["corners"].clone(), node.appearance.effects[0].params["corners"].clone())
}

/// The `key` of each dialog `ui.inspect` lists, bottom first.
fn dialog_keys(app: &VectorcraftApp) -> Vec<String> {
    let ctx = app.ui_ctx().clone().expect("a window app");
    let ui = crate::control::inspect(app, &ctx);
    ui["dialogs"].as_array().into_iter().flatten().filter_map(|d| d["key"].as_str().map(str::to_string)).collect()
}

/// The part of `doc` after `start`, up to the first of `ends`; empty when `doc` does not have `start`.
fn clause<'a>(doc: &'a str, start: &str, ends: &[char]) -> &'a str {
    let Some(at) = doc.find(start) else { return "" };
    let rest = &doc[at + start.len()..];
    &rest[..rest.find(ends).unwrap_or(rest.len())]
}
