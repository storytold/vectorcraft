fn drawing() -> (VectorcraftApp, u64) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let node = rectangle(&mut app, 10);
    (app, node)
}

fn rectangle(app: &mut VectorcraftApp, x: u32) -> u64 {
    app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
}

fn second_drawing(app: &mut VectorcraftApp) -> u64 {
    app.run("file.new", json!({"width": 220, "height": 220})).unwrap();
    rectangle(app, 80)
}

fn open_effect(app: &mut VectorcraftApp, preview: bool) {
    app.run("effect.dialog", json!({"effect": EXTRUDE})).unwrap();
    let ctx = app.ui_ctx().clone().unwrap();
    with_fields(app, |dialog| dialog.set_json_field(&ctx, "preview", json!(preview))).unwrap().unwrap();
}

fn applied(app: &VectorcraftApp, node: u64) -> Vec<String> {
    app.session.active().unwrap().doc.node(NodeId(node)).unwrap().appearance.effects.iter().map(|effect| effect.id.clone()).collect()
}

fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    super::super::host::pump(app, &ctx);
}
