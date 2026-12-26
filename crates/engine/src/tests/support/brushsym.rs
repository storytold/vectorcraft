fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn brush_of(s: &Session, id: NodeId) -> Option<String> {
    node(s, id).appearance.stroke().and_then(|st| st.brush.clone())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    let ids = ids.to_vec();
    s.select(|_, sel| sel.set(ids)).unwrap();
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.clone()
}
