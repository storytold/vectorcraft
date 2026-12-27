/// An app whose searches run off the UI thread, with "Retype me" set in Source Sans 3, outlined and
/// selected → the app and the outlines' group.
fn outlined() -> (VectorcraftApp, u64) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 40, "y": 100, "text": "Retype me", "size": 30, "font": "Source Sans 3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = app.session.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [g]})).unwrap();
    app.set_retype_off_the_ui_thread(true);
    (app, g)
}

fn undos(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn has_type(app: &VectorcraftApp) -> bool {
    let mut found = false;
    app.session.doc().unwrap().doc.walk(|n| found |= matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)));
    found
}

/// A selected disposable image, without outlined shapes or an installed-font search.
fn image_app() -> VectorcraftApp {
    let (mut app, _) = outlined();
    app.run("object.rasterize", json!({"ppi": 216, "background": "white", "padding": 4})).unwrap();
    app
}
