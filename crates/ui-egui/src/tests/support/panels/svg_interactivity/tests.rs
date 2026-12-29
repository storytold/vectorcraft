fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
    app.session.execute(id, &p).unwrap()
}

/// A rectangle with two events, `onclick: 1;` and `onmouseover: 2;`, in the panel.
fn two_events() -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
    run(&mut app, "svgInteractivity.setEvent", json!({"event": "onclick", "script": "1;"}));
    run(&mut app, "svgInteractivity.setEvent", json!({"event": "onmouseover", "script": "2;"}));
    Panel::new(app, show)
}

fn undo_len(panel: &Panel) -> usize {
    panel.app().session.active().unwrap().history.undo.len()
}
