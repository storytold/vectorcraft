/// A document with two lines, `a` and `b`, with the same dashed stroke and start arrowhead, and `a` selected.
fn two_lines() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let mut line = |y: f64| NodeId(run(&mut app, "shape.line", json!({"x1": 10, "y1": y, "x2": 190, "y2": y}))["id"].as_u64().unwrap());
    let (a, b) = (line(50.0), line(150.0));
    let head = serde_json::to_value(&vectorcraft_doc::Arrowhead::ALL[0]).unwrap();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "stroke.set", json!({"dash": [12, 12], "startArrow": head}));
    run(&mut app, "select.set", json!({"ids": [a.0]}));
    (app, a, b)
}

/// The top stroke of object `id`.
fn stroke_of(app: &VectorcraftApp, id: NodeId) -> vectorcraft_doc::StrokeLayer {
    app.session.active().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone()
}

/// How many undo steps the document has.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// Starts an unfinished value in the number field `name`: selects its text and types `3+`.
fn start_typing(p: &mut Panel, name: &str) {
    p.click_role(name, Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
}

/// Types `5` into the focused field and presses Enter.
fn finish_typing(p: &mut Panel) {
    p.type_text("5");
    p.key(Key::Enter, Modifiers::NONE);
}
