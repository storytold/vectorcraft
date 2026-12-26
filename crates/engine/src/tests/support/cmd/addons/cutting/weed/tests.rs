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

fn line(s: &mut Session, pts: &[(f64, f64)]) -> NodeId {
    let anchors: Vec<Value> = pts.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    id_of(&s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

/// Runs Weed Box and Lines with `p` and gives the group it made.
fn weed(s: &mut Session, p: Value) -> (Value, Node) {
    let r = s.execute("addon.cutting.weed", &p).unwrap();
    let g = node(s, id_of(&r));
    (r, g)
}

/// The weed box's rectangle in group `g`, if it has one.
fn weed_box(g: &Node) -> Option<Rect> {
    g.children().unwrap().iter().find(|c| c.name.as_deref() == Some("Weed Box")).map(|c| c.geometric_bounds().unwrap())
}

/// The weeding lines in group `g` as their two ends, rounded to 1/1000 pt.
fn lines(g: &Node) -> Vec<((f64, f64), (f64, f64))> {
    let r = |v: f64| (v * 1000.0).round() / 1000.0;
    g.children()
        .unwrap()
        .iter()
        .filter(|c| c.name.is_none())
        .map(|c| match &c.kind {
            NodeKind::Path { path, .. } => {
                let a: Vec<Point> = path.anchors().map(|(_, _, a)| a.p).collect();
                assert_eq!(a.len(), 2, "a weeding line is one straight segment");
                ((r(a[0].x), r(a[0].y)), (r(a[1].x), r(a[1].y)))
            }
            other => panic!("not a path: {other:?}"),
        })
        .collect()
}

/// Adds a clip group, clipping path `clip` over `art` (both unpainted), and selects it.
fn clip_group(s: &mut Session, clip: PathData, art: PathData) -> NodeId {
    let parent = s.doc().unwrap().target_parent().unwrap();
    let id = s
        .edit("clip group", |d, sel| {
            let clip = Arc::new(Node::path(d.alloc_id(), clip, Appearance::default()));
            let art = Arc::new(Node::path(d.alloc_id(), art, Appearance::default()));
            let mut g = Node::group(d.alloc_id(), vec![clip, art]);
            if let NodeKind::Group { clip, .. } = &mut g.kind {
                *clip = true;
            }
            let id = g.id;
            d.insert(parent, usize::MAX, g)?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    select(s, &[id]);
    id
}

/// Adds the object `make` makes with a new id to the current layer, selects it and gives its id.
fn insert(s: &mut Session, make: impl FnOnce(NodeId) -> Node) -> NodeId {
    let parent = s.doc().unwrap().target_parent().unwrap();
    let id = s
        .edit("insert", |d, _| {
            let n = make(d.alloc_id());
            let id = n.id;
            d.insert(parent, usize::MAX, n)?;
            Ok(id)
        })
        .unwrap();
    select(s, &[id]);
    id
}
