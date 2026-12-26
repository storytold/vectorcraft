/// The panel over a new document measured in points, with a 60 by 40 pt rectangle selected.
fn panel() -> (Panel, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("document.setUnits", json!({"units": "pt"})).unwrap();
    let made = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap();
    (Panel::new(app, show), NodeId(made["id"].as_u64().unwrap()))
}

fn bounds(panel: &Panel, id: NodeId) -> Rect {
    panel.app().session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

fn undo_steps(panel: &Panel) -> usize {
    panel.app().session.active().unwrap().history.undo.len()
}
