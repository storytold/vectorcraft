fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s
}

fn id(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A blue square at `x` (40 pt, no stroke).
fn square(s: &mut Session, x: f64) -> NodeId {
    let r = id(&s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [r.0], "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [r.0], "none": true})).unwrap();
    r
}

/// Symbol "Pair" of two blue squares (x 10..50 and 60..100) of `kind`, made in place: its instance.
fn pair(s: &mut Session, kind: &str) -> NodeId {
    let (a, b) = (square(s, 10.0), square(s, 60.0));
    id(&s.execute("symbol.new", &json!({"name": "Pair", "ids": [a.0, b.0], "type": kind})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn pixel(s: &Session, x: u32, y: u32) -> [u8; 4] {
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0, true).pixel(x, y)
}

const RED: [u8; 4] = [255, 0, 0, 255];

/// The refusal of a change that is not fill, stroke, opacity or blend on a picked path, compound
/// path or type (or of selecting any other kind of object) says so.
const REFUSED: &str = "fill, stroke, opacity and blend";

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Dynamic symbol "Card" of an instance of "Dot" (a blue 40 pt square, x 10..50) and a blue square
/// (x 60..100), with an unplaced symbol "Star" (a red 20 pt square): Card's instance in place, y
/// 10..50, and a second one below it, y 60..100. The nested Dot is at path `[0]`.
fn card(s: &mut Session) -> (NodeId, NodeId) {
    let star = id(&s.execute("shape.rectangle", &json!({"x": 150, "y": 10, "width": 20, "height": 20})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [star.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [star.0], "none": true})).unwrap();
    let star = id(&s.execute("symbol.new", &json!({"name": "Star", "ids": [star.0]})).unwrap());
    s.execute("edit.clear", &json!({"ids": [star.0]})).unwrap();
    let a = square(s, 10.0);
    let dot = id(&s.execute("symbol.new", &json!({"name": "Dot", "ids": [a.0]})).unwrap());
    let b = square(s, 60.0);
    let inst = id(&s.execute("symbol.new", &json!({"name": "Card", "ids": [dot.0, b.0], "type": "dynamic"})).unwrap());
    let other = id(&s.execute("symbol.place", &json!({"name": "Card", "x": 55, "y": 80})).unwrap());
    (inst, other)
}

/// A Template Repeater of [`card`]'s first instance, with Star in Dot's place there, in an area named
/// Card.
fn template_of_a_changed_instance(s: &mut Session) -> NodeId {
    let (inst, other) = card(s);
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [other.0]})).unwrap();
    let (area, boundary) = (square(s, 110.0), square(s, 150.0));
    let group = id(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    s.edit("Name", |d, _| {
        d.node_mut(area).ok_or(EngineError::NoNode(area))?.name = Some("Card".into());
        Ok(())
    })
    .unwrap();
    let make = json!({"ids": [boundary.0, inst.0, group.0], "boundary": boundary.0, "geometry": "template", "templateId": group.0});
    id(&s.execute("object.repeater.make", &make).unwrap())
}

/// How many copies Repeater `id` draws, and the source of it that draws a symbol of a name starting
/// with "Card".
fn copies_and_source(s: &Session, id: NodeId) -> (usize, Node) {
    let NodeKind::Repeat(spec) = node(s, id).kind else { panic!("a Repeater") };
    let drawn = |n: &&std::sync::Arc<Node>| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol.starts_with("Card"));
    let source = spec.source.iter().find(drawn).unwrap();
    (spec.transforms(Some(&s.doc().unwrap().doc)).len(), (**source).clone())
}
