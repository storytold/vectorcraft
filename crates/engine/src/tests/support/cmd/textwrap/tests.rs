fn lines(s: &Session, id: u64) -> Vec<(f64, f64)> {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!() };
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.iter().map(|l| l.avail).collect()
}

fn wrap_of(s: &Session, id: u64) -> Option<vectorcraft_doc::TextWrap> {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap
}

fn area_type(s: &mut Session) -> u64 {
    s.execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}})).unwrap()["id"]
        .as_u64()
        .unwrap()
}

fn ellipse(s: &mut Session) -> u64 {
    s.execute("shape.ellipse", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap()
}

fn run(s: &mut Session, id: &str, p: serde_json::Value) -> serde_json::Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// The objects above the lowest one of the first layer, bottom to top, and the text wrap options
/// in them, each with its object's id.
fn above_type(s: &Session) -> (Vec<u64>, Vec<(u64, vectorcraft_doc::TextWrap)>) {
    let (mut ids, mut wraps) = (vec![], vec![]);
    for n in s.doc().unwrap().doc.layers[0].children().unwrap().iter().skip(1) {
        ids.push(n.id.0);
        n.walk(&mut |c| wraps.extend(c.extras().wrap.map(|w| (c.id.0, w))));
    }
    (ids, wraps)
}

/// A closed path of `anchors` corners.
fn zigzag(anchors: usize) -> craft_geom::PathData {
    use craft_geom::{PathData, Point, SubPath};

    let corners: Vec<Point> = (0..anchors).map(|i| Point::new(i as f64 * 0.05, if i % 2 == 0 { 0.0 } else { 5.0 })).collect();
    PathData::single(SubPath::polyline(&corners, true))
}
