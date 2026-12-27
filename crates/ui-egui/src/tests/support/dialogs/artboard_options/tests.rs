/// An app with one 200 × 150 artboard on a window with a dialog host.
fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150})).unwrap();
    app
}

fn id() -> DialogId {
    dialog_id(KIND)
}

fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().is_some())
}

/// Sets fields as `ui.dialog.set` does, all or none.
fn set(app: &VectorcraftApp, fields: &[(&str, Value)]) -> Result<(), String> {
    let fields: Vec<(String, Value)> = fields.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
    app.dialogs().unwrap().with(|h| h.set_json_fields(&crate::testing::ui_context(), id(), &fields))
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}
