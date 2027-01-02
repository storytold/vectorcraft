//! Smart Connectors in a placed VectorCraft file: File › Place without Link and Break Link attach
//! the copy of a connector to the copies of its objects.

use std::sync::Arc;

use craft_geom::{Point, Rect, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, PatternDef, Symbol};

use crate::tests_links::{Folder, place, save, session, write};
use crate::*;

/// A new 40 × 40 pt square of `s` with its corner at `x`, `y`.
pub(super) fn square(s: &mut Session, x: f64, y: f64) -> NodeId {
    let made = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 40, "height": 40})).unwrap();
    NodeId(made["id"].as_u64().unwrap())
}

/// A connector of `s` along `route` from the right of `start` to the left of `end`.
pub(super) fn connect(s: &mut Session, start: NodeId, end: NodeId, route: &str) -> NodeId {
    let ends = json!({"start": {"object": start, "port": "right"}, "end": {"object": end, "port": "left"}, "route": route});
    NodeId(s.execute("connector.create", &ends).unwrap()["id"].as_u64().unwrap())
}

/// A file at `path` with two squares and an elbow connector between them. → the ids of the squares.
fn linked_squares(path: &str) -> [NodeId; 2] {
    let mut s = session();
    let squares = [square(&mut s, 40.0, 40.0), square(&mut s, 240.0, 180.0)];
    connect(&mut s, squares[0], squares[1], "elbow");
    save(&mut s, path);
    squares
}

/// The connectors in the art of object `root`.
pub(super) fn connectors(s: &Session, root: NodeId) -> Vec<(NodeId, Connector)> {
    let mut found = vec![];
    s.doc().unwrap().doc.node(root).unwrap().walk(&mut |n| found.extend(n.extras().connector.map(|c| (n.id, c))));
    found
}

/// The one connector in the art of `root`, with the objects at its start and its end, which the art
/// of `root` holds.
pub(super) fn attached(s: &Session, root: NodeId) -> (NodeId, [NodeId; 2]) {
    let found = connectors(s, root);
    let [(wire, connector)] = found[..] else { panic!("one connector in the placed art: {found:?}") };
    let ends = [connector.start, connector.end].map(|end| end.expect("an attached end").object);
    let mut held = vec![];
    s.doc().unwrap().doc.node(root).unwrap().walk(&mut |n| held.push(n.id));
    for end in ends {
        assert!(held.contains(&end), "{end:?} is in the placed art");
    }
    (wire, ends)
}

/// The anchors of the path `id`.
pub(super) fn anchors(s: &Session, id: NodeId) -> Vec<Point> {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect()
}

pub(super) fn moved_right(s: &mut Session, id: NodeId, dx: f64) {
    s.execute("object.move", &json!({"ids": [id], "dx": dx, "dy": 0})).unwrap();
}

pub(super) fn close(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-6
}

#[test]
fn a_connector_placed_as_editable_art_follows_the_placed_squares() {
    let dir = Folder::new("placed-connector-editable");
    let path = dir.file("squares.vectorcraft");
    let of_file = linked_squares(&path);
    let mut s = session();
    // The document's own squares have the ids that the file's squares have.
    let own = [square(&mut s, 0.0, 250.0), square(&mut s, 60.0, 250.0)];
    assert_eq!(own, of_file);
    let placed = s.execute("file.place", &json!({"path": path, "link": false, "at": [200, 150]})).unwrap();
    let root = NodeId(placed["ids"][0].as_u64().unwrap());
    let (wire, [start, end]) = attached(&s, root);
    assert!(!own.contains(&start) && !own.contains(&end), "{start:?} and {end:?} are the placed squares");

    let before = anchors(&s, wire);
    let (first, last) = (before[0], before[before.len() - 1]);
    moved_right(&mut s, own[0], 30.0);
    assert_eq!(anchors(&s, wire), before, "the document's square does not lead the connector");
    moved_right(&mut s, start, 10.0);
    let after = anchors(&s, wire);
    assert!(close(after[0], Point::new(first.x + 10.0, first.y)), "{before:?} {after:?}");
    assert!(close(after[after.len() - 1], last), "{before:?} {after:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(anchors(&s, wire), before);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(root).is_none(), "one undo step takes the placed art away");
}

/// Break Link of two copies of a file, one of them turned: each copy's connector is attached in its
/// own copy, and the turned one keeps the slant of its legs until a square moves.
#[test]
fn break_link_keeps_the_connector_of_each_copy_and_its_drawn_route() {
    let dir = Folder::new("placed-connector-break-link");
    let path = dir.file("squares.vectorcraft");
    linked_squares(&path);
    let mut s = session();
    let upright = place(&mut s, &path);
    let turned = place(&mut s, &path);
    s.execute("object.rotate", &json!({"ids": [turned], "angle": 30})).unwrap();
    let r = s.execute("links.embed", &json!({"ids": [upright, turned]})).unwrap();
    assert_eq!(r["embedded"].as_array().map(Vec::len), Some(2), "{r}");

    let (level, _) = attached(&s, upright);
    let legs = anchors(&s, level);
    assert_eq!(legs.len(), 4, "{legs:?}");
    assert!((legs[1].y - legs[0].y).abs() < 1e-6, "{legs:?}");
    // The upright copy is drawn along its route, which stays level when the art turns.
    s.execute("object.rotate", &json!({"ids": [upright], "angle": 30})).unwrap();
    let rerouted = anchors(&s, level);
    assert!(!close(rerouted[0], legs[0]), "{legs:?} {rerouted:?}");
    assert!((rerouted[1].y - rerouted[0].y).abs() < 1e-6, "{rerouted:?}");

    let (wire, [start, _]) = attached(&s, turned);
    let legs = anchors(&s, wire);
    assert_eq!(legs.len(), 4, "{legs:?}");
    let first = legs[1] - legs[0];
    assert!(((first.y / first.x).abs() - 30f64.to_radians().tan()).abs() < 1e-6, "{legs:?}");
    // An edit elsewhere leaves the line as it is.
    square(&mut s, 5.0, 5.0);
    assert_eq!(anchors(&s, wire), legs);
    moved_right(&mut s, start, 10.0);
    let after = anchors(&s, wire);
    assert!(close(after[0], Point::new(legs[0].x + 10.0, legs[0].y)), "{legs:?} {after:?}");
    assert!((after[1].y - after[0].y).abs() < 1e-6, "{after:?}");
}

/// The end of a connector whose square lies on a hidden layer, which Place leaves out, stays where
/// it is.
#[test]
fn an_end_whose_square_is_not_placed_stays_where_it_is() {
    let dir = Folder::new("placed-connector-hidden-layer");
    let path = dir.file("hidden-end.vectorcraft");
    let mut source = session();
    let shown = square(&mut source, 40.0, 40.0);
    let first = source.doc().unwrap().doc.layers[0].id;
    let hidden = source.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    let left_out = square(&mut source, 240.0, 180.0);
    source.execute("layer.setCurrent", &json!({"id": first})).unwrap();
    let wire = connect(&mut source, shown, left_out, "elbow");
    source.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    let on_first: Vec<NodeId> = source.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(on_first, [shown, wire]);
    let drawn = anchors(&source, wire);
    save(&mut source, &path);

    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    let root = NodeId(placed["ids"][0].as_u64().unwrap());
    let found = connectors(&s, root);
    let [(wire, connector)] = found[..] else { panic!("one connector in the placed art: {found:?}") };
    let start = connector.start.expect("the end at the placed square").object;
    assert_eq!(connector.end, None);
    let before = anchors(&s, wire);
    assert_eq!(before.len(), drawn.len());
    let by = before[0] - drawn[0];
    for (at, was) in before.iter().zip(&drawn) {
        assert!(close(*at, *was + by), "{drawn:?} {before:?}");
    }
    moved_right(&mut s, start, 10.0);
    let after = anchors(&s, wire);
    assert!(close(after[0], Point::new(before[0].x + 10.0, before[0].y)), "{before:?} {after:?}");
    assert_eq!(after[after.len() - 1], before[before.len() - 1]);
}

/// Two squares and an elbow connector between them, of `d`.
pub(super) fn linked_nodes(d: &mut Document) -> Vec<Arc<Node>> {
    let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let [a, b] = [0.0, 60.0].map(|at| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(at, at, at + 20.0, at + 20.0)), look()));
    let line = Route::Elbow.path(Point::new(20.0, 10.0), Point::new(60.0, 70.0), Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0));
    let mut wire = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let to = |n: &Node, port| Some(Binding { object: n.id, port });
    wire.extras_mut().connector =
        Some(Connector { route: Route::Elbow, start: to(&a, Port::Right), end: to(&b, Port::Left), keep_copied_route: false, radius: None });
    [a, b, wire].into_iter().map(Arc::new).collect()
}

/// An instance of a placed symbol that is turned and then expanded: the connector is attached in
/// the art and keeps the slant of its legs.
#[test]
fn expanding_a_turned_instance_of_a_placed_symbol_keeps_the_drawn_route() {
    let dir = Folder::new("placed-connector-instance");
    let path = dir.file("instance.vectorcraft");
    let mut d = Document::new(400.0, 300.0);
    let children = linked_nodes(&mut d);
    let art = Arc::new(Node::group(d.alloc_id(), children));
    d.symbols.push(Symbol { name: "Turned".into(), art, dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Turned".into(), xf: craft_geom::Affine::translate((100.0, 100.0)) });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance).unwrap();
    write(&path, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    let mut instance = None;
    s.doc().unwrap().doc.node(NodeId(placed["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| {
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            instance = Some(n.id);
        }
    });
    let instance = instance.expect("the placed instance");
    s.execute("object.rotate", &json!({"ids": [instance], "angle": 30})).unwrap();
    let r = s.execute("symbol.breakLink", &json!({"ids": [instance]})).unwrap();
    let (wire, _) = attached(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let legs = anchors(&s, wire);
    assert_eq!(legs.len(), 4, "{legs:?}");
    let first = legs[1] - legs[0];
    assert!(((first.y / first.x).abs() - 30f64.to_radians().tan()).abs() < 1e-6, "{legs:?}");
}

/// Symbol and pattern art that comes along with placed art keeps its connectors attached. Placing
/// the file again shares it, and art drawn the same whose line is attached to nothing is not shared.
#[test]
fn connectors_in_placed_symbols_and_patterns_stay_attached() {
    let dir = Folder::new("placed-connector-definitions");
    let path = dir.file("definitions.vectorcraft");
    let mut d = Document::new(400.0, 300.0);
    let children = linked_nodes(&mut d);
    let art = Arc::new(Node::group(d.alloc_id(), children));
    d.symbols.push(Symbol { name: "Joined".into(), art, dynamic: false });
    let tile = linked_nodes(&mut d);
    d.patterns.push(PatternDef::new("Joints", tile));
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Joined".into(), xf: craft_geom::Affine::translate((50.0, 50.0)) });
    let fill = Appearance::basic(pattern_paint("Joints"), Paint::None, 0.0);
    let filled = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 100.0, 300.0, 200.0)), fill);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance).unwrap();
    d.insert(Some(layer), 1, filled).unwrap();
    write(&path, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let names = |s: &Session| -> [Value; 2] {
        let doc = &s.doc().unwrap().doc;
        [json!(doc.symbols.iter().map(|x| &x.name).collect::<Vec<_>>()), json!(doc.patterns.iter().map(|x| &x.name).collect::<Vec<_>>())]
    };
    s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    let once = names(&s);
    s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    assert_eq!(names(&s), once);

    let loose = dir.file("loose.vectorcraft");
    for n in Arc::make_mut(&mut d.symbols[0].art).children_mut().unwrap().iter_mut().chain(&mut d.patterns[0].art) {
        if let Some(extras) = Arc::make_mut(n).extras_if_any() {
            extras.connector = None;
        }
    }
    write(&loose, &vectorcraft_format::save_file(&d));
    s.execute("file.place", &json!({"path": loose, "link": false})).unwrap();
    let count = |names: [Value; 2]| names.map(|n| n.as_array().unwrap().len());
    assert_eq!(count(names(&s)), count(once).map(|n| n + 1), "a line attached to nothing is other art");

    let doc = &s.doc().unwrap().doc;
    let symbol = doc.symbol("Joined").unwrap().art.children().unwrap().clone();
    let pattern = doc.pattern("Joints").unwrap().art.clone();
    for art in [symbol, pattern] {
        let [a, b, wire] = &art[..] else { panic!("two squares and a connector: {art:?}") };
        let connector = wire.extras().connector.expect("the connector is attached");
        assert_eq!([connector.start, connector.end].map(|end| end.map(|end| end.object)), [Some(a.id), Some(b.id)]);
    }
}
