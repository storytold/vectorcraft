/// The panel over a Repeater of two sources, named First and Second.
fn sources_panel() -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    for (x, name) in [(150, "First"), (170, "Second")] {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        app.session
            .edit("Name", |doc, _| {
                doc.node_mut(NodeId(id)).unwrap().name = Some(name.to_owned());
                Ok(())
            })
            .unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("object.repeater.make", json!({})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    panel.frame();
    panel
}

fn steps(panel: &Panel) -> usize {
    panel.app().session.active().unwrap().history.undo.len()
}

/// Whether Replace, Remove, Move Earlier and Move Later are on.
fn source_buttons(panel: &Panel) -> [bool; 4] {
    ["Replace", "Remove", "Move Earlier", "Move Later"].map(|name| panel.enabled_role(name, Role::BUTTON))
}
