fn editing_text(text: &str) -> (VectorcraftApp, Value) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": text})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    assert!(super::super::character::text_editing(&app).is_some());
    (app, id)
}

fn select_range(app: &mut VectorcraftApp, start: usize, end: usize) {
    app.session.set_tool_option("select", &json!({"start": start, "end": end}));
}

/// The attribute `read` of each paragraph of the text `id`.
fn para_values(app: &VectorcraftApp, id: u64, read: fn(&ParaStyle) -> f64) -> Vec<f64> {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (0..t.paragraph_count()).map(|i| read(t.para_at(i))).collect(),
        _ => panic!("not text"),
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
