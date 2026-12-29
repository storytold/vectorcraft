fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}

#[track_caller]
fn assert_length(s: &Session, want: f64, why: &str) {
    let length = s.selection_path_length().unwrap();
    assert!((length - want).abs() < 1e-3, "{why}: {length}, not {want}");
}

/// A view without snapping, so a drag lands where the pointer goes.
fn no_snapping() -> ViewInfo {
    ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() }
}
