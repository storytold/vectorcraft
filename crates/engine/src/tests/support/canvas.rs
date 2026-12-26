fn new_doc(canvas: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "canvas": canvas})).unwrap();
    s
}

/// The bounds of area type `id`'s frame in `d`.
fn frame(d: &Document, id: NodeId) -> craft_geom::Rect {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => match &t.kind {
            TextKind::Area { frame } => frame.bounds().unwrap(),
            k => panic!("not area type: {k:?}"),
        },
        k => panic!("not type: {k:?}"),
    }
}

/// Auto Size area type in a rectangle drawn at `at` ([x, y, width, height]).
fn auto_size(s: &mut Session, at: [f64; 4], text: &str, size: f64) -> NodeId {
    s.execute("shape.rectangle", &json!({"x": at[0], "y": at[1], "width": at[2], "height": at[3]})).unwrap();
    let path = s.doc().unwrap().selection.objects[0].0;
    let r = s.execute("text.createInPath", &json!({"path": path, "text": text, "size": size, "fit": "autoHeight"})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}
