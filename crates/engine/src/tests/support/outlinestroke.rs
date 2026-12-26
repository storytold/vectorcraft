fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

/// A horizontal 100 pt line from (0, 50), black, no fill, with stroke options `opts`.
fn line(s: &mut Session, opts: Value) -> NodeId {
    let r = s.execute("shape.line", &json!({"x1": 0, "y1": 50, "x2": 100, "y2": 50})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("stroke.set", &opts).unwrap();
    id
}

pub(super) fn outline(s: &mut Session) -> Node {
    let r = s.execute("object.path.outlineStroke", &json!({})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

/// A filled path with a 20 pt profiled stroke whose outline exceeds the sweep budget.
pub(crate) fn filled_path_with_complex_stroke() -> (Session, NodeId) {
    let mut s = session();
    let id = line(&mut s, json!({"weight": 20, "cap": "butt", "join": "miter"}));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let mut path = kurbo::BezPath::new();
    for _ in 0..2048 {
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 0.0));
        path.line_to((1.0, 1.0));
    }
    s.edit("Set the profiled path", |d, _| {
        let n = d.node_mut(id).unwrap();
        let NodeKind::Path { path: data, live, .. } = &mut n.kind else { panic!("expected a path") };
        *data = PathData::from_bezpath(&path);
        *live = None;
        let st = n
            .appearance
            .items
            .iter_mut()
            .find_map(|i| match i {
                AppearanceItem::Stroke(st) => Some(st),
                _ => None,
            })
            .unwrap();
        st.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        Ok(())
    })
    .unwrap();
    (s, id)
}

/// An unstroked translucent rectangle away from the complex path at the origin.
fn translucent_rectangle(s: &mut Session) -> u64 {
    let r = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    s.execute("transparency.set", &json!({"ids": [id], "opacity": 50})).unwrap();
    id
}
