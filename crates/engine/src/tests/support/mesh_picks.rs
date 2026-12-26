/// A session with a selected 1 x 1 gradient mesh (four white points) at (10, 10), 50 pt square.
fn mesh_session() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let m = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    (s, m)
}

fn colors(s: &Session, m: NodeId) -> Vec<Color> {
    match &s.doc().unwrap().doc.node(m).unwrap().kind {
        NodeKind::Mesh(g) => g.points.iter().map(|p| p.color).collect(),
        k => panic!("not a mesh: {k:?}"),
    }
}

fn sliding_mesh(s: &Session, id: NodeId) -> vectorcraft_doc::live::GradientMesh {
    let NodeKind::Mesh(mesh) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected a gradient mesh") };
    mesh.clone()
}

/// Opens a panel's preview that moves the rectangle `other`, and returns its interaction's id.
fn panel_move(s: &mut Session, other: u64) -> u64 {
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.begin_interaction("Panel Move").unwrap();
    s.preview("object.move", &json!({"dx": 30, "dy": 30})).unwrap();
    s.doc().unwrap().interaction.as_ref().unwrap().id
}

/// Click mesh point `i` of `m` with the active tool.
fn press(s: &mut Session, m: NodeId, i: usize, mods: Mods) {
    let q = match &s.doc().unwrap().doc.node(m).unwrap().kind {
        NodeKind::Mesh(g) => g.points[i].p,
        k => panic!("not a mesh: {k:?}"),
    };
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, q.x, q.y).with_mods(mods), ViewInfo::default()).unwrap();
    }
}
