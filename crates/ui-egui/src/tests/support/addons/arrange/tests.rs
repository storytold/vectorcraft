/// An app with a window, where its dialogs open, and two rectangles without a stroke, both selected.
fn app() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let mut rect = |x, y, w, h| NodeId(app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap());
    let (a, b) = (rect(0, 0, 20, 10), rect(100, 100, 40, 40));
    app.run("select.all", json!({})).unwrap();
    (app, a, b)
}

fn bounds(app: &VectorcraftApp, id: NodeId) -> craft_geom::Rect {
    app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

/// Click the Arrange Tools item `label`.
fn click(app: &mut VectorcraftApp, label: &str) {
    let entries = menus::menu_entries(app);
    let item = entries.iter().find(|e| e.path == ["Object", "Plug-ins", "Arrange Tools"] && e.label == label).expect(label);
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(app, &id, p);
}

/// Replace a numeric field's text and commit by moving focus, without confirming the dialog.
fn type_number(panel: &mut Harness, label: &str, text: &str) {
    panel.click(label);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
}
