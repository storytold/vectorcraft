/// Selected area type of two equal lines with Dynamic Text (Block) on and a Line Gap of 7 pt.
fn block_app() -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let id =
        app.run("text.create", json!({"x": 20, "y": 20, "size": 12, "area": {"width": 300, "height": 2000}, "text": "Hello\nHello"})).unwrap()["id"]
            .as_u64()
            .unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("type.dynamicText", json!({"on": true, "lineGap": 7})).unwrap();
    let leading = shared_leading(&app).expect("both lines share a leading");
    assert!((leading - block_text(&app, NodeId(id)).runs[0].style.size - 7.0).abs() < 1e-9);
    (app, NodeId(id))
}

fn block_text(app: &VectorcraftApp, id: NodeId) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("text"),
    }
}

/// Types `3+` into the field `name` without committing it.
fn type_unfinished(p: &mut crate::tests::panel_harness::Panel, name: &str) {
    p.focus(name);
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("3+");
}

/// Draws a frame, then types `1` and Enter into the focused field.
fn finish_typing(p: &mut crate::tests::panel_harness::Panel) {
    p.frame();
    p.type_text("1");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
}

/// The attribute `read` of each run of the text `id`.
fn run_values(app: &VectorcraftApp, id: u64, read: fn(&CharStyle) -> f64) -> Vec<(String, f64)> {
    block_text(app, NodeId(id)).runs.iter().map(|r| (r.text.clone(), read(&r.style))).collect()
}

fn story_frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}
