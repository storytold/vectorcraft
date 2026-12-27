//! Tests for `addon.cutting.bridges`: bridges cut out of the selected art keep a stencil's islands
//! attached.

use crate::*;
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

include!("../../../../../../engine/src/tests/support/cmd/addons/cutting/stencil/tests.rs");

#[test]
fn keep_original_off_replaces_the_art() {
    let mut s = session();
    let o = letter_o(&mut s);
    let layers = s.doc().unwrap().doc.layers.len();
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4, "keepOriginal": false})).unwrap();
    assert_eq!(r["original"], Value::Null);
    let d = &s.doc().unwrap().doc;
    assert!(d.node(o).is_none() && d.node(id_of(&r)).is_some());
    assert_eq!(d.layers.len(), layers);
}

#[test]
fn type_is_bridged_by_its_glyph_outlines_and_stays_type() {
    let mut s = session();
    let t = NodeId(s.execute("text.create", &json!({"x": 100, "y": 300, "text": "O", "size": 144})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[t]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 3})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone(), r["unbridged"].clone()), (json!(1), json!(1), json!(0)), "{r}");
    assert!(matches!(node(&s, id_of(&r)).kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
    // The type itself is not converted: it is on the hidden layer, still type.
    assert!(matches!(node(&s, t).kind, NodeKind::Text(_)));
    assert!(!node(&s, NodeId(r["original"].as_u64().unwrap())).visible);
}

#[test]
fn the_result_is_painted_as_the_topmost_object_with_outlines() {
    let mut s = session();
    let o = letter_o(&mut s);
    // Type holding only a space draws no outlines, so it does not set the paint, though it is on top.
    let t = NodeId(s.execute("text.create", &json!({"x": 100, "y": 300, "text": " ", "size": 24})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[o]);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let red = node(&s, o).appearance.fill_paint();
    select(&mut s, &[o, t]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!(node(&s, id_of(&r)).appearance.fill_paint(), red);
}

#[test]
fn hidden_members_of_a_group_are_left_out() {
    let mut s = session();
    let o = letter_o(&mut s);
    // A hidden square that would fill the O's hole, grouped with it.
    let cover = rect(&mut s, 120.0, 120.0, 60.0, 60.0);
    select(&mut s, &[o, cover]);
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[cover]);
    s.execute("object.hide", &json!({})).unwrap();
    select(&mut s, &[g]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone()), (json!(1), json!(1)), "{r}");
}

#[test]
fn art_without_islands_changes_nothing() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    select(&mut s, &[a]);
    let (steps, count) = (undo_steps(&s), s.doc().unwrap().doc.node_count());
    let r = s.execute("addon.cutting.bridges", &json!({})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone(), r["id"].clone()), (json!(0), json!(0), Value::Null));
    assert!(r["warning"].as_str().is_some(), "{r}");
    assert_eq!((undo_steps(&s), s.doc().unwrap().doc.node_count()), (steps, count));
}

#[test]
fn an_island_too_narrow_for_the_width_is_reported() {
    let mut s = session();
    shape_with_holes(&mut s, (100.0, 100.0, 100.0, 100.0), &[(149.0, 120.0, 2.0, 60.0)]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone(), r["unbridged"].clone()), (json!(1), json!(0), json!(1)));
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("No bridge")), "{r}");
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn each_run_keeps_its_original_on_a_layer_of_its_own() {
    let mut s = session();
    letter_o(&mut s);
    let first = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    shape_with_holes(&mut s, (300.0, 100.0, 100.0, 100.0), &[(320.0, 120.0, 60.0, 60.0)]);
    let second = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    let name = |r: &Value| node(&s, NodeId(r["original"].as_u64().unwrap())).name;
    assert_eq!((name(&first).as_deref(), name(&second).as_deref()), (Some("Stencil Original"), Some("Stencil Original 2")));
}

#[test]
fn bad_params_are_refused() {
    let mut s = session();
    letter_o(&mut s);
    let steps = undo_steps(&s);
    for (key, p) in [
        ("width", json!({"width": 0})),
        ("width", json!({"width": 5000})),
        ("width", json!({"width": "wide"})),
        ("count", json!({"count": 0})),
        ("count", json!({"count": 1.5})),
        ("count", json!({"count": 17})),
        ("count", json!({"count": "two"})),
        ("direction", json!({"direction": "diagonal"})),
        ("direction", json!({"direction": 90})),
        ("keepOriginal", json!({"keepOriginal": "yes"})),
    ] {
        let e = s.execute("addon.cutting.bridges", &p).unwrap_err().to_string();
        assert!(e.contains(key), "{p}: {e}");
    }
    assert_eq!(undo_steps(&s), steps);
    assert!(s.execute("addon.cutting.bridges", &json!({"width": 4})).is_ok(), "good params run");
}

#[test]
fn art_too_detailed_to_bridge_is_refused_with_a_message_that_says_so() {
    let mut s = session();
    let parent = s.doc().unwrap().target_parent().unwrap();
    let id = s
        .edit("dense", |d, sel| {
            // More anchors than Stencil Bridges measures.
            let mut zigzag = kurbo::BezPath::new();
            zigzag.move_to((100.0, 100.0));
            for i in 1..=craft_pathops::addons::stencil::MAX_STENCIL_SEGMENTS {
                zigzag.line_to((100.0 + i as f64 * 0.001, if i % 2 == 0 { 100.0 } else { 101.0 }));
            }
            zigzag.close_path();
            let huge = craft_geom::PathData::from_bezpath(&zigzag);
            let n = vectorcraft_doc::Node::path(d.alloc_id(), huge, vectorcraft_doc::Appearance::default());
            let id = n.id;
            d.insert(parent, usize::MAX, n)?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    select(&mut s, &[id]);
    let steps = undo_steps(&s);
    let e = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap_err().to_string();
    assert!(e.contains("Stencil Bridges: the selected art is too large or too detailed to bridge"), "{e}");
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn selected_objects_without_outlines_stay_where_they_are() {
    for keep in [true, false] {
        let mut s = session();
        let o = letter_o(&mut s);
        // Type holding only a space has no outlines.
        let t = NodeId(s.execute("text.create", &json!({"x": 100, "y": 300, "text": " ", "size": 24})).unwrap()["id"].as_u64().unwrap());
        let layer = |s: &Session, id: NodeId| s.doc().unwrap().doc.layer_of(id);
        let before = layer(&s, t);
        select(&mut s, &[o, t]);
        let r = s.execute("addon.cutting.bridges", &json!({"width": 4, "keepOriginal": keep})).unwrap();
        assert_eq!(r["bridges"], json!(1), "{r}");
        assert!(node(&s, t).visible && layer(&s, t) == before, "keep {keep}: the type stays where it was");
        if keep {
            let held =
                s.doc().unwrap().doc.children(Some(NodeId(r["original"].as_u64().unwrap()))).map(|c| c.iter().map(|n| n.id).collect::<Vec<_>>());
            assert_eq!(held, Some(vec![o]));
        }
    }
}

#[test]
fn the_result_takes_the_place_of_the_topmost_selected_object() {
    let mut s = session();
    let o = letter_o(&mut s);
    let between = rect(&mut s, 400.0, 100.0, 50.0, 50.0);
    let o2 = shape_with_holes(&mut s, (500.0, 100.0, 100.0, 100.0), &[(520.0, 120.0, 60.0, 60.0)]);
    let above = rect(&mut s, 400.0, 300.0, 50.0, 50.0);
    select(&mut s, &[o, o2]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4, "keepOriginal": false})).unwrap();
    let made = id_of(&r);
    let d = &s.doc().unwrap().doc;
    let order: Vec<NodeId> = d.children(d.layer_of(made)).unwrap().iter().map(|n| n.id).collect();
    let at = |id: NodeId| order.iter().position(|i| *i == id).unwrap();
    assert!(at(between) < at(made) && at(made) < at(above), "{order:?}");
}

#[test]
fn the_result_is_one_path_when_one_outline_is_left() {
    for (count, plain) in [(1, true), (2, false)] {
        let mut s = session();
        letter_o(&mut s);
        let r = s.execute("addon.cutting.bridges", &json!({"width": 4, "count": count})).unwrap();
        let kind = node(&s, id_of(&r)).kind;
        // One bridge leaves a C, one outline; two leave two pieces.
        assert_eq!(matches!(kind, NodeKind::Path { .. }), plain, "count {count}");
        assert_eq!(matches!(kind, NodeKind::Compound { .. }), !plain, "count {count}");
    }
}
