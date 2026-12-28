/// An app on a document holding point type `texts`, bottom first, with nothing selected → the
/// app and the type objects' ids.
fn app_with(texts: &[&str]) -> (VectorcraftApp, Vec<u64>) {
    let mut s = vectorcraft_engine::Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let ids = texts.iter().map(|t| s.execute("text.create", &json!({"x": 50, "y": 50, "text": t})).unwrap()["id"].as_u64().unwrap()).collect();
    s.execute("select.none", &json!({})).unwrap();
    (VectorcraftApp::new(s, crate::Services::default()), ids)
}

/// One frame of the window's dialogs and of their pump, as the shell runs them.
fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    crate::dialogs::host::pump(app, ui.ctx());
}
