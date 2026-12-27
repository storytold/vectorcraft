fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A 200×100 rectangle at (100, 100) in a top object envelope whose outline is the same box with
/// an anchor (number 1) on its top side at x = 200; Direct Selection is the tool.
fn in_top_object(s: &mut Session) -> NodeId {
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    let top = id_of(&s.execute("path.create", &json!({"d": "M100 100 L200 100 L300 100 L300 200 L100 200 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [a.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    e
}

fn click(s: &mut Session, at: (f64, f64), shift: bool) {
    let mods = vectorcraft_tools::Mods { shift, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        let mut ev = PointerEvent::new(kind, at.0, at.1);
        ev.mods = mods;
        s.pointer(&ev, ViewInfo::default()).unwrap();
    }
}
