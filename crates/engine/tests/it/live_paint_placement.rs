//! `livePaint.fill` and `livePaint.strokeEdge` place a gradient or a swatch on each face and edge as
//! `paint.setFill` and `paint.setStroke` place it on an object, and refuse what those refuse.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

const MATRIX: [f64; 6] = [0.0, 2.0, -2.0, 0.0, 5.0, 7.0];

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn rect(s: &mut Session, x: f64, y: f64, size: f64) -> NodeId {
    let r = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": size, "height": size}));
    NodeId(r["id"].as_u64().unwrap())
}

/// A document with the patterns "Dots" and "Bars" and a Live Paint group of two overlapping
/// squares: (275, 250) is in the 50 by 100 pt face they share, and (300, 250) is on the 100 pt
/// upright edge at its right.
fn live() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    for (name, x) in [("Dots", 0.0), ("Bars", 40.0)] {
        let tile = rect(&mut s, x, 0.0, 10.0);
        run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": name, "width": 20, "height": 20, "edit": false}));
    }
    let ids = [rect(&mut s, 200.0, 200.0, 100.0).0, rect(&mut s, 250.0, 200.0, 100.0).0];
    let g = NodeId(run(&mut s, "livePaint.make", json!({"ids": ids}))["id"].as_u64().unwrap());
    run(&mut s, "select.none", json!({}));
    (s, g)
}

/// The two commands with the key of the part in their reply and their params for the shared face and
/// the edge at its right, the edge with a 4 pt stroke.
fn commands(g: NodeId) -> [(&'static str, &'static str, Value); 2] {
    [
        ("livePaint.fill", "face", json!({"group": g.0, "point": [275, 250]})),
        ("livePaint.strokeEdge", "edge", json!({"group": g.0, "point": [300, 250], "width": 4})),
    ]
}

/// `target` with the paint keys of `paint` added.
fn with(target: &Value, paint: &Value) -> Value {
    let mut p = target.clone();
    p.as_object_mut().unwrap().extend(paint.as_object().unwrap().clone());
    p
}

/// The top fill of a face or the top stroke of an edge.
fn paint_of(s: &Session, part: &str, id: NodeId) -> Paint {
    let look = &s.doc().unwrap().doc.node(id).unwrap().appearance;
    if part == "face" { look.fill_paint() } else { look.stroke_paint() }
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// `paint` is a gradient placed from `start` to `end` at half its width across the vector.
fn assert_placed(paint: &Paint, start: Point, end: Point, what: &str) {
    let Paint::Gradient(g) = paint else { panic!("{what}: {paint:?}") };
    let geom = g.geom.unwrap_or_else(|| panic!("{what}: the gradient has no place of its own: {g:?}"));
    assert!((geom.start - start).hypot() < 1e-6 && (geom.end - end).hypot() < 1e-6, "{what}: {geom:?}");
    assert!((geom.aspect - 0.5).abs() < 1e-9, "{what}: {geom:?}");
}

/// Where a radial gradient fits the shared face, and the edge with the box its 4 pt stroke fills.
fn fits(part: &str) -> (Point, Point) {
    let (center, radius) = if part == "face" { (Point::new(275.0, 250.0), 50.0) } else { (Point::new(300.0, 250.0), 52.0) };
    (center, Point::new(center.x + radius, center.y))
}

#[test]
fn a_gradient_with_an_aspect_is_placed_on_the_face_or_edge() {
    let (mut s, g) = live();
    let paint = json!({"gradient": {"kind": "radial", "aspect": 50}});
    for (cmd, part, target) in commands(g) {
        let params = with(&target, &paint);
        let steps = undo_len(&s);
        let id = NodeId(run(&mut s, cmd, params.clone())[part].as_u64().unwrap());
        let painted = paint_of(&s, part, id);
        let (start, end) = fits(part);
        assert_placed(&painted, start, end, cmd);
        run(&mut s, cmd, params);
        assert_eq!(undo_len(&s), steps + 1, "{cmd}: the paint it already has records nothing");

        // The paint command on the same face or edge places the gradient at the same place.
        let set = if part == "face" { "paint.setFill" } else { "paint.setStroke" };
        run(&mut s, set, json!({"ids": [id.0], "color": "#ff0000"}));
        run(&mut s, set, with(&json!({"ids": [id.0]}), &paint));
        assert_eq!(paint_of(&s, part, id), painted, "{cmd} and {set}");
    }
}

#[test]
fn a_gradient_swatch_fits_the_face_or_edge_and_keeps_its_aspect() {
    let (mut s, g) = live();
    run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": {"kind": "radial", "aspect": 50}}));
    for (cmd, part, target) in commands(g) {
        let id = NodeId(run(&mut s, cmd, with(&target, &json!({"swatch": "Glow"})))[part].as_u64().unwrap());
        let painted = paint_of(&s, part, id);
        let (start, end) = fits(part);
        assert_placed(&painted, start, end, cmd);
        assert!(matches!(&painted, Paint::Gradient(g) if g.swatch.as_deref() == Some("Glow")), "{cmd}: {painted:?}");
    }
}

#[test]
fn a_gradient_swatch_fits_the_face_or_edge_and_keeps_its_focal_point() {
    let (mut s, g) = live();
    run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": {"kind": "radial", "start": [10, 20], "end": [30, 20], "focal": [20, 20]}}));
    let paint = json!({"swatch": "Glow"});
    for (cmd, part, target) in commands(g) {
        let id = NodeId(run(&mut s, cmd, with(&target, &paint))[part].as_u64().unwrap());
        let painted = paint_of(&s, part, id);
        let Paint::Gradient(gradient) = &painted else { panic!("{cmd}: {painted:?}") };
        let geom = gradient.geom.unwrap();
        let (start, end) = fits(part);
        assert!((geom.start - start).hypot() < 1e-6 && (geom.end - end).hypot() < 1e-6, "{cmd}: {geom:?}");
        assert!((geom.focal.unwrap() - start.midpoint(end)).hypot() < 1e-6, "{cmd}: {geom:?}");

        let set = if part == "face" { "paint.setFill" } else { "paint.setStroke" };
        run(&mut s, set, json!({"ids": [id.0], "color": "#ff0000"}));
        run(&mut s, set, with(&json!({"ids": [id.0]}), &paint));
        assert_eq!(paint_of(&s, part, id), painted, "{cmd} and {set}");
    }
}

#[test]
fn a_gradient_swatch_keeps_its_turned_direction_on_the_face_or_edge() {
    let (mut s, g) = live();
    run(&mut s, "swatch.new", json!({"name": "Turned", "gradient": {"kind": "linear", "start": [0, 0], "end": [20, 0]}}));
    s.edit("Turn gradient", |d, _| {
        let Paint::Gradient(gradient) = &mut d.swatch_mut("Turned").unwrap().paint else { panic!("a gradient swatch") };
        gradient.transform(Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]));
        Ok(())
    })
    .unwrap();
    let paint = json!({"swatch": "Turned"});
    for (cmd, part, target) in commands(g) {
        let id = NodeId(run(&mut s, cmd, with(&target, &paint))[part].as_u64().unwrap());
        let painted = paint_of(&s, part, id);
        let Paint::Gradient(gradient) = &painted else { panic!("{cmd}: {painted:?}") };
        let angle = gradient.geom.map_or(gradient.angle, |geom| geom.angle_deg());
        assert!((angle - 90.0).abs() < 1e-6, "{cmd}: {angle}");

        let set = if part == "face" { "paint.setFill" } else { "paint.setStroke" };
        run(&mut s, set, json!({"ids": [id.0], "color": "#ff0000"}));
        run(&mut s, set, with(&json!({"ids": [id.0]}), &paint));
        assert_eq!(paint_of(&s, part, id), painted, "{cmd} and {set}");
    }
}

#[test]
fn a_pattern_swatch_keeps_the_placement_of_the_pattern_it_replaces() {
    let (mut s, g) = live();
    for (cmd, part, target) in commands(g) {
        let placed = json!({"pattern": "Dots", "patternMatrix": MATRIX});
        let id = NodeId(run(&mut s, cmd, with(&target, &placed))[part].as_u64().unwrap());
        run(&mut s, cmd, with(&target, &json!({"swatch": "Bars"})));
        assert_eq!(paint_of(&s, part, id), Paint::Pattern { pattern: "Bars".into(), xf: Affine::new(MATRIX) }, "{cmd}");
        // Over a color the pattern has no placement to keep.
        run(&mut s, cmd, with(&target, &json!({"color": "#ff0000"})));
        run(&mut s, cmd, with(&target, &json!({"swatch": "Bars"})));
        assert_eq!(paint_of(&s, part, id), Paint::Pattern { pattern: "Bars".into(), xf: Affine::IDENTITY }, "{cmd} over a color");
    }
}

/// What `paint.setFill` and `paint.setStroke` refuse, and a key the commands do not take, is an
/// error that changes nothing.
#[test]
fn a_bad_paint_or_key_is_refused_with_nothing_changed() {
    let (mut s, g) = live();
    let dither = json!({"gradient": {"kind": "radial", "dither": true}});
    let [fill, edge] = commands(g);
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s), s.recent_colors.clone());
    for (cmd, _, target) in [&fill, &edge] {
        let mut cases = vec![
            (json!({"color": "#ff0000", "tint": 50}), "`tint` goes with a global or spot `swatch`"),
            (json!({"tint": 50}), "`tint` goes with a global or spot `swatch`"),
            (json!({"colour": "#ff0000"}), "unknown parameter `colour`; did you mean `color`?"),
        ];
        if *cmd == "livePaint.strokeEdge" {
            cases.push((dither.clone(), "`dither` applies to gradient fills"));
        }
        for (paint, why) in cases {
            let e = s.execute(cmd, &with(target, &paint)).unwrap_err().to_string();
            assert!(e.contains(why), "{cmd} {paint}: {e}");
            assert!((s.doc().unwrap().doc.clone(), undo_len(&s), s.recent_colors.clone()) == before, "{cmd} {paint} changed something");
        }
    }
    let face = NodeId(run(&mut s, fill.0, with(&fill.2, &dither))["face"].as_u64().unwrap());
    let painted = paint_of(&s, "face", face);
    assert!(matches!(&painted, Paint::Gradient(g) if g.gradient.dither), "a fill takes dither: {painted:?}");
}

/// A gradient with an aspect lies at a place of its own on each face and edge, and `samePaint` still
/// reaches every one of them.
#[test]
fn same_paint_reaches_a_gradient_placed_on_each_part() {
    let (mut s, g) = live();
    let info = run(&mut s, "livePaint.info", json!({"group": g.0}));
    let ids = |key: &str| info[key].as_array().unwrap().iter().map(|part| part["id"].as_u64().unwrap()).collect::<Vec<_>>();
    let (faces, edges) = (ids("faces"), ids("edges"));
    assert_eq!(faces.len(), 3);
    assert!(edges.len() > 1, "{edges:?}");
    let gradient = json!({"kind": "radial", "aspect": 50});
    run(&mut s, "paint.setFill", json!({"ids": faces, "gradient": gradient}));
    run(&mut s, "paint.setStroke", json!({"ids": edges, "gradient": gradient}));
    let same = json!({"color": "#00ff00", "scope": "samePaint"});
    let [(fill, _, face), (stroke, _, edge)] = commands(g);
    assert_eq!(run(&mut s, fill, with(&face, &same))["count"], json!(3));
    assert_eq!(run(&mut s, stroke, with(&edge, &same))["count"], json!(edges.len()));
}

/// Filling plain objects makes them a Live Paint group first, and the gradient fits the face it
/// lands on.
#[test]
fn a_fill_that_makes_the_group_places_its_paint_too() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let id = rect(&mut s, 200.0, 200.0, 100.0);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let steps = undo_len(&s);
    let r = run(&mut s, "livePaint.fill", json!({"point": [250, 250], "gradient": {"kind": "radial", "aspect": 50}}));
    let face = NodeId(r["face"].as_u64().unwrap());
    assert_placed(&paint_of(&s, "face", face), Point::new(250.0, 250.0), Point::new(300.0, 250.0), "the made group's face");
    assert_eq!(undo_len(&s), steps + 1);
}

/// A paint of none adds no fill or stroke to a face or edge that has none, and records nothing.
#[test]
fn none_leaves_a_part_without_a_row_as_it_is() {
    let (mut s, g) = live();
    for (cmd, part, target) in commands(g) {
        let id = NodeId(run(&mut s, cmd, with(&target, &json!({"color": "#ff0000"})))[part].as_u64().unwrap());
        s.edit("t", |d, _| {
            d.node_mut(id).unwrap().appearance.items.clear();
            Ok(())
        })
        .unwrap();
        let steps = undo_len(&s);
        run(&mut s, cmd, with(&target, &json!({"none": true})));
        assert!(s.doc().unwrap().doc.node(id).unwrap().appearance.items.is_empty(), "{cmd}");
        assert_eq!(undo_len(&s), steps, "{cmd}");
    }
}
