/// Two rectangles, the back one at x 10 and the front one at x 80, selected front first →
/// (the app, the back one's id, the front one's id).
fn back_and_front() -> (VectorcraftApp, Value, Value) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let back = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let front = app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [front, back]})).unwrap();
    (app, back, front)
}

/// The left edge of object `id`.
fn left_edge(app: &VectorcraftApp, id: &Value) -> f64 {
    let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0
}

/// Runs the Object → Align item `label` as a click on it does.
fn object_align(app: &mut VectorcraftApp, label: &str) {
    let entry = crate::menus::menu_entries(app).into_iter().find(|e| e.path == ["Object", "Align"] && e.label == label).expect("menu item");
    let (id, p) = crate::menus::click_target(&entry.label, entry.command.as_deref().unwrap(), &entry.params);
    crate::menus::invoke(app, &id, p);
}

/// The Align To choices of Object → Align ([`ALIGN_TO_COMMANDS`]), in their order: (command id,
/// label).
const ALIGN_TO_ENTRIES: [(&str, &str); 3] =
    [("align.toSelection", "Align to Selection"), ("align.toKeyObject", "Align to Key Object"), ("align.toArtboard", "Align to Artboard")];

/// Which of Object → Align's Align To items are checked, in their order.
fn align_to_checks(app: &VectorcraftApp) -> Vec<Option<bool>> {
    ALIGN_TO_ENTRIES.iter().map(|(id, _)| crate::menus::checked(app, id, &json!({}))).collect()
}

/// Three artboards, 0 at (0, 0) 100 × 100, 1 at (150, 40) 60 × 80 and 2 at (400, 10) 100 × 50, with
/// the Artboard tool chosen and all three selected, artboard 1 active.
fn selected_artboards() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("artboard.new", json!({"x": 150, "y": 40, "width": 60, "height": 80})).unwrap();
    app.run("artboard.new", json!({"x": 400, "y": 10, "width": 100, "height": 50})).unwrap();
    app.select_tool("artboard");
    app.session.set_tool_option("selected", &json!([1, 0, 2]));
    app
}

/// The top-left corner of each artboard.
fn artboard_corners(app: &VectorcraftApp) -> Vec<(f64, f64)> {
    app.session.active().unwrap().doc.artboards.iter().map(|a| (a.rect.x0, a.rect.y0)).collect()
}

/// [`artboard_corners`] of the app in the panel.
fn panel_corners(panel: &Panel) -> Vec<(f64, f64)> {
    artboard_corners(&panel.app())
}

/// The command the app ran last, with its `to` and `spacing`.
fn last_sent(app: &VectorcraftApp) -> (String, Value, Option<Value>) {
    let (id, p) = app.session.journal.last().unwrap();
    (id.clone(), p["to"].clone(), p.get("spacing").cloned())
}
