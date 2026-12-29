fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

fn doc(app: &VectorcraftApp) -> Document {
    app.session.doc().unwrap().doc.as_ref().clone()
}

/// The open dialog with `key`, the top one when several are.
fn dialog_id(app: &VectorcraftApp, key: &str) -> Option<DialogId> {
    open_dialogs(app).into_iter().rev().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id)
}

fn dialog_open(app: &VectorcraftApp, key: &str) -> bool {
    dialog_id(app, key).is_some()
}

fn confirm(app: &mut VectorcraftApp, key: &str) {
    let id = dialog_id(app, key).expect("the dialog is open");
    answer_dialog(app, id, &[], true);
}

/// Red's row, named with its value.
const RED: &str = "Red, #ed1c24";

/// The app with the colour group Mine, in a list view: groups are renamed in place in the list views.
fn with_group() -> VectorcraftApp {
    let mut app = app();
    app.run("swatch.newGroup", json!({"name": "Mine", "colors": ["#123456"]})).unwrap();
    app.ui.swatches_view = View::SmallList;
    app
}

/// The panel on `app` with the row named `name` clicked, its rename field opened with F2 and `typed` typed into it.
fn renaming(app: VectorcraftApp, name: &str, typed: &str) -> Panel {
    let mut panel = Panel::new(app, show);
    panel.click(name);
    panel.key(Key::F2, Modifiers::NONE);
    panel.type_text(typed);
    assert!(panel.shows_value(typed), "the rename field of {name:?} holds {typed:?}");
    panel
}

fn names_of(app: &VectorcraftApp, group: Option<&str>) -> Vec<String> {
    let d = &app.session.active().unwrap().doc;
    let list = match group {
        Some(g) => &d.swatch_groups.iter().find(|x| x.name == g).unwrap().swatches,
        None => &*d.swatches,
    };
    list.iter().map(|w| w.name.clone()).collect()
}

/// The app with a filled rectangle whose fill changed more times than Recent Colors keeps; → it and the recent
/// colors' hex names, newest first.
fn app_with_full_recent_colors() -> (VectorcraftApp, Vec<String>) {
    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    for i in 0..40u32 {
        app.run("paint.setFill", json!({"ids": [id], "color": format!("#{:02x}40{:02x}", i * 6, 255 - i * 6)})).unwrap();
    }
    let recent: Vec<String> = app.session.recent_colors.iter().map(Color::to_hex).collect();
    assert!(recent.len() > 20, "a long recent list: {}", recent.len());
    (app, recent)
}

/// The fill of art `id`.
fn fill_of(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> Option<Paint> {
    app.session.doc().unwrap().doc.node(id).map(|n| n.appearance.fill_paint())
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}
