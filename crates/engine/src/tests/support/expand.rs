fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// A selected 100×100 square at (50, 50) with a red fill and a 4 pt blue stroke.
fn square(s: &mut Session) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(s, "stroke.set", json!({"weight": 4}));
    id
}

// ---------- The clipping path of a clip group ----------

const OFFSET: &str = "path.offsetPath";

fn small_square(s: &mut Session, at: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": at, "y": at, "width": 30, "height": 30}))["id"].as_u64().unwrap())
}

/// Make `mask` clip `art`, and select the clip group.
fn clip(s: &mut Session, mask: NodeId, art: NodeId) -> NodeId {
    run(s, "select.set", json!({"ids": [art.0, mask.0]}));
    NodeId(run(s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap())
}

fn apply(s: &mut Session, id: NodeId, effect: &str) {
    let params = if effect == OFFSET { json!({"offset": 3}) } else { json!({}) };
    run(s, "effect.apply", json!({"ids": [id.0], "effect": effect, "params": params}));
}

/// The bounds and the area of the region clip group `group` clips to.
fn region(group: &Node) -> (craft_geom::Rect, f64) {
    use craft_geom::Shape;
    assert!(group.clips(), "{:?}", group.kind);
    let (path, _) = vectorcraft_render::effects::clip_outline(group.clipping_path().unwrap()).expect("a region to clip to");
    (path.bounding_box(), path.area().abs())
}

fn assert_same_region(name: &str, got: (craft_geom::Rect, f64), want: (craft_geom::Rect, f64)) {
    let moved = (got.0.origin() - want.0.origin()).hypot().max((got.0.size().to_vec2() - want.0.size().to_vec2()).hypot());
    assert!(moved < 1e-3 && (got.1 - want.1).abs() < 1.0, "{name}: {got:?}, expected {want:?}");
}

/// The first clip group in `n`.
fn first_clip(n: &Node) -> Option<Node> {
    if n.clips() { Some(n.clone()) } else { n.children()?.iter().find_map(|c| first_clip(c)) }
}
