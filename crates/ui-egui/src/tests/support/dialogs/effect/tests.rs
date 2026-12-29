fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

fn rect(app: &mut VectorcraftApp, x: u32) -> u64 {
    app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap()
}

fn id(app: &VectorcraftApp) -> DialogId {
    app.effect_dialog_id().unwrap()
}

fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), id(app));
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
}

fn number(app: &mut VectorcraftApp, key: &str) -> Option<f64> {
    let id = id(app);
    fields(app, id).number(key)
}

fn ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), id(app));
    app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
    super::super::host::pump(app, &ctx);
}

/// The values of the open dialog `id`.
fn fields(app: &VectorcraftApp, id: DialogId) -> DialogFields {
    app.dialogs().unwrap().with(|h| h.get_mut_by_id::<HostedParamDialog>(id).unwrap().fields().clone())
}

fn params(app: &VectorcraftApp, node: u64) -> Value {
    app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params.clone()
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn effect_frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    super::super::host::pump(app, &ctx);
}

/// The effects of `node`: its own, or those of its fill or stroke `item`.
fn effects_of(app: &VectorcraftApp, node: u64, item: Option<usize>) -> Vec<vectorcraft_doc::Effect> {
    app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects_at(item).unwrap().clone()
}

/// A rectangle with a Roughen (Size 5, Detail 3) as its only effect, selected.
fn roughened(app: &mut VectorcraftApp) -> u64 {
    let node = rect(app, 10);
    app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 5, "detail": 3}})).unwrap();
    app.run("select.set", json!({"ids": [node]})).unwrap();
    node
}

/// What a command from outside the dialog does: removes the first effect of `node` and applies `effect` in its place.
fn replace_first_effect(app: &mut VectorcraftApp, node: u64, effect: &str, params: Value) {
    app.run("effect.remove", json!({"ids": [node], "index": 0, "item": null})).unwrap();
    app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": params})).unwrap();
}

/// Whether the open effect dialog refused its OK and asks to be reopened.
fn asks_to_reopen(app: &VectorcraftApp) -> bool {
    let Some(open) = app.effect_dialog_id() else { return false };
    let held = app.dialogs().unwrap().with(|h| h.held_state(open));
    matches!(held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog"))
}
