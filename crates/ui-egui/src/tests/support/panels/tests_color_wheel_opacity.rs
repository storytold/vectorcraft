/// An app with a selected red rectangle and Show Opacity checked.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("ui.colorWheel", json!({"opacity": true})).unwrap();
    app
}

/// The node of `role` named Opacity.
fn named(p: &Panel, role: Role) -> Option<Target> {
    p.fx.by_role(role).into_iter().find(|t| p.fx.tree().name_of(t.node) == Some("Opacity"))
}

/// The row's slider.
fn slider(p: &Panel) -> Target {
    named(p, Role::SLIDER).expect("the Opacity slider")
}

/// An AccessKit action on the slider, then two frames.
fn act(p: &mut Panel, kind: AccessActionKind) {
    let t = slider(p);
    p.fx.access(kind, &t).idle(2);
}
