const YELLOW: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 };

const BLUE: Color = Color::Cmyk { c: 1.0, m: 0.6, y: 0.0, k: 0.0 };

/// How far the tests' traps reach, in points.
const REACH: f64 = 4.0;

/// A filled rectangle without a stroke.
fn rect(s: &mut Session, r: Rect, c: Color) -> NodeId {
    let p = json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()});
    let id = id_of(&s.execute("shape.rectangle", &p).unwrap());
    change(s, id, |n| {
        n.appearance.items.clear();
        n.appearance.set_fill(Paint::solid(c));
    });
    id
}

/// `cmd` (Group, Make Clipping Mask, …) of `ids`: the object it makes.
fn made(s: &mut Session, cmd: &str, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    id_of(&s.execute(cmd, &json!({})).unwrap())
}

fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    s.edit("Change", |d, _| {
        f(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

fn members(s: &Session, id: NodeId) -> Vec<NodeId> {
    node(s, id).children().unwrap().iter().map(|c| c.id).collect()
}

/// Trap of `ids` at full tint: the new groups, which are selected.
fn trap(s: &mut Session, ids: &[NodeId]) -> Vec<NodeId> {
    select(s, ids);
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": REACH, "tintReduction": 100})).unwrap();
    let new: Vec<_> = r["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert_eq!(s.doc().unwrap().selection.objects, new);
    new
}

/// A yellow rectangle (20..50) next to a blue one (50..80), both from 20 to 80 down.
fn pair(s: &mut Session) -> [NodeId; 2] {
    [rect(s, Rect::new(20.0, 20.0, 50.0, 80.0), YELLOW), rect(s, Rect::new(50.0, 20.0, 80.0, 80.0), BLUE)]
}

/// A change to a group's settings.
type Look = fn(&mut Node);

/// A pair in a group at 50% opacity with `look`, in a plain group: the pair and the two groups.
fn nested(s: &mut Session, look: Look) -> ([NodeId; 2], NodeId, NodeId) {
    let art = pair(s);
    let group = made(s, "object.group", &art);
    let outer = made(s, "object.group", &[group]);
    change(s, group, |g| {
        g.opacity = 0.5;
        look(g);
    });
    (art, group, outer)
}
