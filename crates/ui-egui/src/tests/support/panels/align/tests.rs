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

#[test]
fn the_between_locked_checkbox_distributes_only_the_selected_artboards() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
    for x in [32, 100, 172, 260] {
        app.run("artboard.new", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    for i in [0, 2, 4] {
        app.run("artboard.setProps", json!({"index": i, "locked": true})).unwrap();
    }
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([0, 1, 2, 3, 4]));
    let before = artboard_corners(&app);
    let mut panel = Panel::new(app, show);
    let checkbox = "Between Locked Artboards";
    assert!(panel.enabled(checkbox));
    assert!(!panel.app().ui.align_between_locked);
    panel.click("Horizontal Distribute Space");
    assert!(panel.app().session.journal.last().unwrap().1.get("betweenLocked").is_none(), "off does not opt in");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(panel_corners(&panel), before);
    panel.click(checkbox);
    assert!(panel.app().ui.align_between_locked);
    panel.click("Horizontal Distribute Space");
    let after = panel_corners(&panel);
    assert_eq!([after[0], after[2], after[4]], [before[0], before[2], before[4]], "anchors stay");
    assert_eq!(after[1].0, (after[0].0 + after[2].0) * 0.5, "first segment is spaced equally");
    assert_eq!(after[3].0, (after[2].0 + after[4].0) * 0.5, "second segment is spaced equally");
    assert_eq!(panel.app().session.journal.last().unwrap().1["betweenLocked"], true);
    panel.click("Align to Artboard");
    assert!(!panel.enabled(checkbox), "explicit spacing and Align to Artboard are incompatible");
    panel.click("Horizontal Distribute Space");
    assert_eq!(last_sent(&panel.app()), ("artboard.distributeSpacing".into(), json!("artboard"), Some(json!(0.0))));
    assert!(panel.app().session.journal.last().unwrap().1.get("betweenLocked").is_none());
    panel.app().select_tool("selection");
    panel.frame();
    assert!(!panel.shows(checkbox), "objects never use the artboard option");
}
