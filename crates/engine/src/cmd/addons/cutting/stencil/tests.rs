//! Tests for `addon.cutting.bridges`: bridges cut out of the selected art keep a stencil's islands
//! attached.

use super::super::super::super::pathops::node_path;
use crate::*;
use kurbo::Shape;
use serde_json::{Value, json};

include!("../../../../tests/support/cmd/addons/cutting/stencil/tests.rs");

/// Is `(x, y)` inside the area object `id` fills?
fn fills(s: &Session, id: NodeId, x: f64, y: f64) -> bool {
    let (path, rule) = node_path(&node(s, id)).unwrap();
    let w = path.to_bezpath().winding(kurbo::Point::new(x, y));
    match rule {
        craft_geom::FillRule::EvenOdd => w % 2 != 0,
        craft_geom::FillRule::NonZero => w != 0,
    }
}

#[test]
fn an_o_gets_a_bridge_and_the_original_goes_to_a_hidden_layer() {
    let mut s = session();
    let o = letter_o(&mut s);
    let fill = node(&s, o).appearance.fill_paint();
    let steps = undo_steps(&s);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone(), r["unbridged"].clone()), (json!(1), json!(1), json!(0)));
    assert!(r.get("warning").is_none(), "{r}");
    let made = id_of(&r);
    assert_eq!(s.doc().unwrap().selection.objects, vec![made]);
    assert_eq!(undo_steps(&s), steps + 1, "one undo step");
    // The bridge crosses the top bar in the middle; the rest of the O stays, painted as it was.
    assert!(!fills(&s, made, 150.0, 110.0));
    assert!(fills(&s, made, 130.0, 110.0) && fills(&s, made, 150.0, 190.0) && fills(&s, made, 110.0, 150.0));
    assert_eq!(node(&s, made).appearance.fill_paint(), fill);
    // The original, unchanged, is on a new hidden layer.
    let layer = NodeId(r["original"].as_u64().unwrap());
    let l = node(&s, layer);
    assert_eq!((l.name.as_deref(), l.visible), (Some("Stencil Original"), false));
    let held = s.doc().unwrap().doc.children(Some(layer)).map(|c| c.iter().map(|n| n.id).collect::<Vec<_>>());
    assert_eq!(held, Some(vec![o]));
    // The island is joined to the sheet: the result has none left.
    let again = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!(again["islands"], json!(0));
    assert!(again["warning"].as_str().is_some_and(|w| w.contains("no islands")), "{again}");
    assert_eq!(undo_steps(&s), steps + 1, "no islands: no undo step");
    // Undo puts the O back where it was and takes the layer away.
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(layer).is_none() && d.node(made).is_none() && d.node(o).is_some_and(|n| n.visible));
}

#[test]
fn the_bridge_is_as_wide_as_asked() {
    for width in [2.0, 8.0] {
        let mut s = session();
        letter_o(&mut s);
        let r = s.execute("addon.cutting.bridges", &json!({"width": width})).unwrap();
        let made = id_of(&r);
        let half = width / 2.0;
        assert!(!fills(&s, made, 150.0 - half * 0.9, 110.0) && !fills(&s, made, 150.0 + half * 0.9, 110.0), "{width}");
        assert!(fills(&s, made, 150.0 - half * 1.2, 110.0) && fills(&s, made, 150.0 + half * 1.2, 110.0), "{width}");
    }
}

#[test]
fn the_width_takes_units() {
    let mut s = session();
    letter_o(&mut s);
    let r = s.execute("addon.cutting.bridges", &json!({"width": "2 mm"})).unwrap();
    let made = id_of(&r);
    // 2 mm is about 5.67 pt.
    assert!(!fills(&s, made, 152.5, 110.0) && fills(&s, made, 154.0, 110.0));
}

#[test]
fn the_shortest_crossing_takes_the_thinnest_bar() {
    let mut s = session();
    // The left bar is 5 pt thick, the others 20.
    shape_with_holes(&mut s, (100.0, 100.0, 100.0, 100.0), &[(105.0, 120.0, 75.0, 60.0)]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4, "direction": "shortest"})).unwrap();
    let made = id_of(&r);
    assert!(!fills(&s, made, 102.5, 150.0), "the bridge crosses the thin bar");
    assert!(fills(&s, made, 150.0, 110.0) && fills(&s, made, 190.0, 150.0));
}

#[test]
fn horizontal_bridges_cross_the_sides() {
    let mut s = session();
    letter_o(&mut s);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4, "direction": "horizontal"})).unwrap();
    let made = id_of(&r);
    assert!(!fills(&s, made, 110.0, 150.0) || !fills(&s, made, 190.0, 150.0));
    assert!(fills(&s, made, 150.0, 110.0) && fills(&s, made, 150.0, 190.0));
}

#[test]
fn a_shape_with_two_holes_gets_a_bridge_for_each() {
    let mut s = session();
    shape_with_holes(&mut s, (100.0, 100.0, 100.0, 50.0), &[(110.0, 110.0, 30.0, 30.0), (160.0, 110.0, 30.0, 30.0)]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 3, "count": 2})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone(), r["unbridged"].clone()), (json!(2), json!(4), json!(0)));
    let made = id_of(&r);
    for x in [125.0, 175.0] {
        assert!(!fills(&s, made, x, 105.0) && !fills(&s, made, x, 145.0), "{x}: a bridge above and below each hole");
    }
}

#[test]
fn islands_left_without_a_bridge_are_reported_beside_the_ones_bridged() {
    let mut s = session();
    // A wide hole on the left and a 2 pt slot on the right.
    shape_with_holes(&mut s, (100.0, 100.0, 200.0, 100.0), &[(120.0, 120.0, 60.0, 60.0), (249.0, 120.0, 2.0, 60.0)]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone(), r["unbridged"].clone()), (json!(2), json!(1), json!(1)));
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("could not be joined")), "{r}");
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(!fills(&s, id_of(&r), 150.0, 110.0), "the wide hole is bridged");
}
