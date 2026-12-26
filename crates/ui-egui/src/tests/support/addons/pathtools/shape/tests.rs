/// The text fields with what each test types: the tool kind that shows the field, its label, its option key and
/// the text typed.
const TYPED: [(&str, &str, &str, &str); 9] = [
    ("gear", "W", "width", "160"),
    ("gear", "H", "height", "40"),
    ("gear", "Count", "count", "9"),
    ("gear", "Rotation", "rotation", "30"),
    ("gear", "Tooth Height", "a", "50"),
    ("arrow", "Shaft", "b", "70"),
    ("gear", "Corner Radius", "radius", "7"),
    ("ellipse", "Slice Start", "sliceStart", "30"),
    ("ring", "Slice End", "sliceEnd", "120"),
];

fn app(kind: &str) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("tool.setOption", json!({"tool": tool::ID, "values": {"kind": kind}})).unwrap();
    app
}

/// `app` with a shape of `kind` drawn and selected.
fn app_with_shape(kind: &str) -> (VectorcraftApp, NodeId) {
    let mut app = app(kind);
    let params = json!({"kind": kind, "center": [150, 150], "width": 100, "height": 80, "radius": 2});
    let id = NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
    (app, id)
}

fn shape_of(app: &VectorcraftApp, id: NodeId) -> ParametricShape {
    app.session.active().and_then(|st| st.doc.node(id)).and_then(read).unwrap()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}
