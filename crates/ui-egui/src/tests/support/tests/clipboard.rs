fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
    app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

static TEST_CLIP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn type_at(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    let node = app.session.active().unwrap().doc.node(NodeId(id)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!("not type") };
    (**t).clone()
}

/// Edit type `id` with bytes `start..end` of its text selected.
fn edit_type(app: &mut VectorcraftApp, id: u64, start: usize, end: usize) {
    let view = app.view_info();
    app.session.select_tool("selection", view).unwrap();
    app.session.select_tool("type", view).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
}

fn type_command(app: &mut VectorcraftApp, id: &str) {
    assert!(crate::panels::character::intercept_text_command(app, id).is_some(), "{id} acts on the type being edited");
    crate::background::wait_all(app);
}

fn new_type(app: &mut VectorcraftApp, text: &str) -> u64 {
    run(app, "text.create", json!({"x": 20, "y": 200, "text": text, "size": 12}))["id"].as_u64().unwrap()
}
