fn key(code: egui::Key) -> Event {
    Event::Key { key: code, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

fn app_with_dense_path() -> VectorcraftApp {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let anchors: Vec<_> = (0..20).map(|i| json!({"x": 30 + i * 15, "y": 100.0 + (i % 2) as f64 * 0.1})).collect();
    let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 19]]})).unwrap();
    app
}

/// Object › Path › Simplify, then the slider's More Options: the Simplify dialog.
fn open_simplify_dialog(app: &mut VectorcraftApp) {
    crate::menus::invoke(app, "object.path.simplify", json!({}));
    simplify_slider::more_options(app).unwrap();
}

/// The parameters of the Simplify preview on the canvas.
fn simplify_preview(app: &VectorcraftApp) -> serde_json::Value {
    app.session.doc().unwrap().interaction.as_ref().and_then(|it| it.preview.clone()).expect("a preview").1
}

/// One control channel request, answered at once.
fn control(app: &mut VectorcraftApp, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = app.ui_ctx().clone().unwrap();
    let (req, _) = craft::automation::ControlRequest::new(method, params);
    let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("{method} answered later") };
    r
}

/// The open dialog `key` in `ui.inspect`'s `dialogs`.
fn inspected_dialog(app: &mut VectorcraftApp, key: &str) -> Option<serde_json::Value> {
    let r = control(app, "ui.inspect", json!({}));
    r["result"]["dialogs"].as_array()?.iter().find(|d| d["key"] == key).cloned()
}
