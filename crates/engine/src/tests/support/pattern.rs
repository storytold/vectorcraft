fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// A red 10×10 square made into pattern "Dots" (editing finished).
fn make_dots(s: &mut Session) -> NodeId {
    let r = rect(s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [r.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [r.0], "none": true})).unwrap();
    sel(s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    r
}

/// Point type at an angle and stretched, its characters filled and stroked with "Dots", each with a
/// placement of its own.
fn patterned_type(s: &mut Session) -> NodeId {
    let id = id_of(&s.execute("text.create", &json!({"x": 40, "y": 60, "text": "Dots", "size": 48})).unwrap());
    s.execute("object.transform", &json!({"ids": [id.0], "matrix": [2, 1, -1, 3, 20, 10]})).unwrap();
    edit_node(s, id, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("not type") };
        for r in &mut t.runs {
            r.style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((3.0, 4.0)) };
            r.style.stroke = pattern_paint("Dots");
            r.style.stroke_width = 1.0;
        }
    });
    id
}

fn edit_node(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    f(std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(id).unwrap());
}

/// Where the document has the tiles on the characters of type `n`: the fill's and the stroke's.
fn character_tiles(n: &Node) -> [Affine; 2] {
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    [&t.runs[0].style.fill, &t.runs[0].style.stroke].map(|p| {
        let Paint::Pattern { xf, .. } = p else { panic!("not a pattern: {p:?}") };
        t.xf * *xf
    })
}

/// Asserts that the tiles on the characters are those of `before` moved by `m` in the document, and
/// that the type itself is where it was.
#[track_caller]
fn assert_only_tiles_moved(after: &Node, before: &Node, m: Affine, why: &str) {
    let place = |n: &Node| {
        let NodeKind::Text(t) = &n.kind else { panic!("not type") };
        t.xf
    };
    assert_eq!(place(after), place(before), "{why}: the type stays");
    for (now, was) in character_tiles(after).into_iter().zip(character_tiles(before)) {
        let (now, want) = (now.as_coeffs(), (m * was).as_coeffs());
        assert!(now.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{why}: {now:?}, not {want:?}");
    }
}
