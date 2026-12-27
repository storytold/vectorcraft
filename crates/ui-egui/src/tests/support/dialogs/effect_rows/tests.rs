fn draw(app: &mut crate::VectorcraftApp, ui: &mut Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    super::super::host::pump(app, ui.ctx());
}

/// The dialog of `effect` opened live over a new rectangle, with the rectangle's id.
fn open(effect: &str) -> (Panel, DialogId, NodeId) {
    let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
    let mut panel = Panel::new(app, draw);
    panel.room(egui::vec2(900.0, 800.0));
    panel.app().run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
    panel.frame();
    let dialog = panel.app().effect_dialog_id().unwrap();
    (panel, dialog, id)
}

/// The parameters of the live `effect` on the node `id`.
fn live(panel: &Panel, id: NodeId, effect: &str) -> Value {
    let app = panel.app();
    let node = app.session.active().unwrap().doc.node(id).unwrap().clone();
    node.appearance.effects.iter().find(|e| e.id == effect).map(|e| e.params.clone()).unwrap_or(Value::Null)
}

fn still_open(panel: &Panel, dialog: DialogId) -> bool {
    panel.app().effect_dialog_id().is_some_and(|id| id == dialog)
}

/// A rectangle that has `effect` with `params` over its own, with its id and no dialog open.
fn saved(effect: &str, params: &Value) -> (Panel, NodeId) {
    let (mut panel, dialog, id) = open(effect);
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!still_open(&panel, dialog), "{effect}");
    {
        let mut app = panel.app();
        let state = app.session.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        let stored = &mut doc.node_mut(id).unwrap().appearance.effects[0].params;
        for (key, value) in params.as_object().unwrap() {
            stored[key] = value.clone();
        }
    }
    (panel, id)
}

/// The dialog that edits the first effect of the selection, an `effect`.
fn edit(panel: &mut Panel, effect: &str) -> DialogId {
    panel.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
    panel.frame();
    panel.app().effect_dialog_id().unwrap()
}

/// Whether the dialog refuses `value` for its field `key`, as `ui.dialog.set` gives it.
fn refuses(panel: &Panel, dialog: DialogId, key: &str, value: f64) -> bool {
    let app = panel.app();
    let ctx = app.ui_ctx().clone().unwrap();
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, key, json!(value))).is_err()
}
