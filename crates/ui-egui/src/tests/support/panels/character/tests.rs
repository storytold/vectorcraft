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
