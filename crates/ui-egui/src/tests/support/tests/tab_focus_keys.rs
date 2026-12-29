/// The Cmd key on a Mac, Ctrl elsewhere.
fn cmd() -> Modifiers {
    craft::keymap::Mods::CMD.to_egui(crate::keymap::platform())
}

/// Two documents, Alpha and Bravo, with nothing selected: Group is dimmed.
fn two_docs() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "name": "Alpha"})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 200, "name": "Bravo"})).unwrap();
    app.sync_views();
    app
}

/// The id of the text field [`tabs_and_field`] draws.
fn field_id() -> egui::Id {
    egui::Id::unique("tab-focus-keys-field")
}

/// The document tabs with a text field under them.
fn tabs_and_field(app: &mut VectorcraftApp, ui: &mut Ui) {
    chrome::doc_tabs(app, ui);
    let mut text = ui.data_mut(|d| d.get_temp::<String>(field_id()).unwrap_or_default());
    ui.add(egui::TextEdit::singleline(&mut text).id(field_id()));
    ui.data_mut(|d| d.insert_temp(field_id(), text));
}
