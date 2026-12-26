fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

fn blue() -> Paint {
    Paint::solid(Color::rgb(0.0, 0.0, 1.0))
}

fn yellow() -> Paint {
    Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))
}

fn edit(s: &mut Session, id: NodeId, change: impl FnOnce(&mut Node)) {
    s.edit("test", |d, _| {
        change(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

/// A rectangle 100 pt high from `x0` to `x1`, filled with `fill` and without a stroke.
fn bar(s: &mut Session, x0: f64, x1: f64, fill: Paint) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x0, "y": 0, "width": x1 - x0, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    edit(s, id, |n| n.appearance = Appearance::basic(fill, Paint::None, 0.0).into());
    id
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn add_effect(s: &mut Session, id: NodeId, effect: &str, visible: bool) {
    let effect = Effect { id: effect.into(), params: json!({}), visible };
    edit(s, id, |n| n.appearance.effects.push(effect));
}

/// `ids` as one group with a visible live `effect`.
fn group(s: &mut Session, ids: &[NodeId], effect: &str) -> NodeId {
    select(s, ids);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    add_effect(s, g, effect, true);
    g
}

/// `ids` as one compound shape in `mode`, filled with `fill`, with a visible live `effect`.
fn compound(s: &mut Session, ids: &[NodeId], mode: &str, fill: Paint, effect: &str) -> NodeId {
    select(s, ids);
    let r = s.execute("object.compoundShape.make", &json!({"mode": mode})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    edit(s, id, |n| n.appearance = Appearance::basic(fill, Paint::None, 0.0).into());
    add_effect(s, id, effect, true);
    id
}

fn run(s: &mut Session, op: &str) -> Result<Node> {
    let r = s.execute(&format!("object.pathfinder.{op}"), &json!({}))?;
    Ok(node(s, NodeId(r["ids"][0].as_u64().unwrap())))
}

/// A blue 100 pt square and a 50 pt one in front of its middle, which cuts a ring out of it.
fn frame(s: &mut Session) -> (NodeId, NodeId) {
    let (outer, hole) = (bar(s, 0.0, 100.0, blue()), bar(s, 25.0, 75.0, blue()));
    edit(s, hole, |n| n.kind = Node::path(n.id, shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), Appearance::default()).kind);
    (outer, hole)
}

/// A Shaper group with `original` as the original shape it keeps, drawing `face`.
fn shaper_group(s: &mut Session, original: NodeId, face: NodeId) -> NodeId {
    select(s, &[original, face]);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    edit(s, g, |n| n.extras_mut().shaper = Some(Box::default()));
    assert_eq!(node(s, g).children().unwrap()[0].id, original);
    g
}
