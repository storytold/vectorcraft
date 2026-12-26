fn panel(app: VectorcraftApp) -> Panel {
    Panel::new(app, show)
}

/// A length in points as a length field reads it: its number and the unit painted after it.
fn pt(v: f64) -> String {
    Unit::Points.format(v)
}

/// A shown angle, in degrees.
fn degrees(p: &Panel, name: &str) -> Option<f64> {
    vectorcraft_doc::parse_number(&vectorcraft_doc::decimal_point(p.value(name)?.trim_end_matches('°').trim_end()))
}

fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

/// Chooses the Corner Tool with its option Use Last Corner Radius set to `on`.
fn corner_tool_with_last_radius(app: &mut VectorcraftApp, on: bool) {
    app.run("tool.setOption", json!({"tool": "cornerTool", "key": "useLastRadius", "value": on})).unwrap();
    app.select_tool("cornerTool");
}

/// A rectangle filled with a pattern, selected, in a new document.
fn pattern_app() -> (VectorcraftApp, u64) {
    let mut app = new_app();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 40, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Dots"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, id)
}

/// The matrix coefficients of the tiles of the pattern fill of node `id`.
fn tiles(app: &VectorcraftApp, id: u64) -> [f64; 6] {
    let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let vectorcraft_color::Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("a pattern fill") };
    xf.as_coeffs()
}

const PATTERN_MODES: [&str; 3] = ["ui.transform.objectOnly", "ui.transform.patternOnly", "ui.transform.both"];

/// A 100 × 60 rectangle at (100, 40), selected, in a new app.
fn shear_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 40, "width": 100, "height": 60})).unwrap();
    app
}

fn undo_depth(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// A 30 pt square at (0, 0) turned to 20°, and a vertical ruler guide at 60 pt, both selected; and the square's id.
fn turned_square_and_guide() -> (VectorcraftApp, u64) {
    let mut app = new_app();
    let a = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("object.rotate", json!({"angle": 20, "absolute": true})).unwrap();
    app.run("guide.add", json!({"vertical": true, "pos": 60})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    (app, a)
}
