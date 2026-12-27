const FIELD: &str = "Hex or CSS color";

/// An app with a selected red rectangle and Show Hex Field checked.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("ui.colorWheel", json!({"hexField": true})).unwrap();
    app
}

/// The panel of `app`, with room for every row.
fn panel(app: VectorcraftApp) -> Panel {
    let mut p = Panel::new(app);
    p.fx.room(vec2(260.0, 480.0)).settle();
    p
}

fn field(p: &Panel) -> Option<Target> {
    p.fx.by_label(FIELD)
}

/// Selects the field's text and types `text` over it, without committing it.
fn type_pending(p: &mut Panel, text: &str) {
    let t = field(p).expect("the hex field");
    p.fx.click(&t).key(Key::A, Modifiers::COMMAND).type_text(text);
}

/// Types `text` over the field's text and presses Enter.
fn type_in(p: &mut Panel, text: &str) {
    type_pending(p, text);
    p.fx.key(Key::Enter, Modifiers::NONE).settle();
}

fn shown(p: &Panel) -> String {
    p.value(FIELD).unwrap_or_default()
}
