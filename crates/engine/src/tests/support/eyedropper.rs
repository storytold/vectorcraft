fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    id_of(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// A red-filled source with a 5 pt round-capped blue stroke at 50 % opacity, and a selected
/// target with the default white fill and a 2 pt black stroke.
fn source_and_target(s: &mut Session) -> (NodeId, NodeId) {
    let src = rect(s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 5, "cap": "round"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let dst = rect(s, 10.0);
    s.execute("paint.default", &json!({})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    (src, dst)
}

/// A text object snapshot, including the local attributes and retained affine transform.
fn sampled_type(s: &Session, id: NodeId) -> vectorcraft_doc::TextObject {
    let NodeKind::Text(t) = node(s, id).kind else { panic!("not text") };
    *t
}

/// How many steps there are to undo.
fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Point type at (`x`, 300) with characters of color `fill`, `below` rows under its characters and `above` rows over
/// them, each row a fill or, with a width, a stroke.
fn type_with_rows(s: &mut Session, x: f64, fill: &str, below: &[(&str, Option<f64>)], above: &[(&str, Option<f64>)]) -> NodeId {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

    let id = id_of(s.execute("text.create", &json!({"x": x, "y": 300, "text": "Type"})).unwrap());
    s.execute("paint.setFill", &json!({"color": fill})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let row = |&(hex, width): &(&str, Option<f64>)| {
        let paint = Paint::solid(Color::from_hex(hex).unwrap());
        match width {
            Some(w) => AppearanceItem::Stroke(StrokeLayer::new(paint, w)),
            None => AppearanceItem::Fill(FillLayer::new(paint)),
        }
    };
    let rows: Vec<AppearanceItem> = below.iter().chain(above).map(row).collect();
    s.edit("Rows", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance.items = rows;
        n.appearance.set_contents_at(below.len());
        Ok(())
    })
    .unwrap();
    id
}
