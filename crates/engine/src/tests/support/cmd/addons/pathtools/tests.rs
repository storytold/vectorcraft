fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn line(s: &mut Session, pts: &[(f64, f64)], closed: bool) -> NodeId {
    let anchors: Vec<Value> = pts.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    id_of(&s.execute("path.create", &json!({"anchors": anchors, "closed": closed})).unwrap())
}

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.select(|_, sel| sel.set(ids.iter().copied())).unwrap();
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// This stroke packs 10,000 short steps into a 10 pt square before sweeping to `end`.
fn packed_stroke_with_a_long_sweep(end: (f64, f64)) -> Vec<(f64, f64)> {
    let mut pts: Vec<(f64, f64)> = (0..=10_000).map(|k| (f64::from(k % 100) * 0.1, f64::from(k / 100) * 0.1)).collect();
    pts.push(end);
    pts
}

/// These anchors are near the packed steps and beyond the reach of both the steps and the sweep.
fn anchors_beside_the_packed_steps() -> Vec<(f64, f64)> {
    (0..12_000).map(|k| (20.0 + f64::from(k) * 0.03, 500.0)).collect()
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect()
}
