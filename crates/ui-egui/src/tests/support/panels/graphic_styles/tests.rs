/// An app with a window, on a document holding one rectangle.
fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app
}

fn names(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.graphic_styles.iter().map(|g| g.name.clone()).collect()
}

/// The open dialog with key `key`.
fn open_dialog(app: &VectorcraftApp, key: &str) -> Option<DialogId> {
    open_dialogs(app).into_iter().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id)
}

/// The panel in `view`, on a document whose last style is Mine.
fn panel_in(view: View) -> crate::tests::panel_harness::Panel {
    let mut app = app();
    app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
    app.ui.graphic_styles_view = view;
    crate::tests::panel_harness::Panel::new(app, show)
}

/// Answers the open Graphic Style Options with the name Renamed.
fn rename_in_options(app: &mut VectorcraftApp) {
    let dialog = open_dialog(app, graphic_style_options::KIND).expect("Graphic Style Options is open");
    answer_dialog(app, dialog, &[("name", json!("Renamed"))], true);
}
