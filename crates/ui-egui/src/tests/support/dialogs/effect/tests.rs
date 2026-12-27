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
