//! Arrange Tools' commands: the geometry each one leaves, one undo step each, when they are off,
//! and bad params refused without a change.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../../../../engine/src/tests/support/cmd/addons/arrange/tests.rs");

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

fn near(a: Rect, b: (f64, f64, f64, f64)) -> bool {
    [(a.x0, b.0), (a.y0, b.1), (a.width(), b.2), (a.height(), b.3)].iter().all(|(x, y)| (x - y).abs() < 1e-6)
}

#[test]
fn grid_lays_objects_out_in_rows_and_columns_from_the_back() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 20.0, 10.0);
    let b = rect(&mut s, 300.0, 50.0, 40.0, 30.0);
    let c = rect(&mut s, 10.0, 200.0, 10.0, 10.0);
    let d = rect(&mut s, 50.0, 5.0, 30.0, 20.0);
    select(&mut s, &[d, c, b, a]);
    let n = steps(&s);
    // Four objects: two columns. The grid starts at the selection's top-left (10, 5).
    let r = s.execute("addon.arrange.grid", &json!({"gapX": 5, "gapY": 2})).unwrap();
    assert_eq!(r["count"], json!(4));
    assert_eq!(steps(&s), n + 1, "one undo step");
    // Columns 20 and 40 wide (the widest in each), rows 30 and 20 tall; each object centred.
    assert!(near(bounds(&s, a), (10.0, 15.0, 20.0, 10.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (35.0, 5.0, 40.0, 30.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (15.0, 42.0, 10.0, 10.0)), "{:?}", bounds(&s, c));
    assert!(near(bounds(&s, d), (40.0, 37.0, 30.0, 20.0)), "{:?}", bounds(&s, d));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(bounds(&s, a), (100.0, 100.0, 20.0, 10.0)));
}

#[test]
fn grid_lays_out_a_row_or_a_column_and_centres_on_the_artboard() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("addon.arrange.grid", &json!({"layout": "row"})).unwrap();
    assert!(near(bounds(&s, b), (30.0, 0.0, 20.0, 20.0)), "gapX defaults to 10");
    s.execute("addon.arrange.grid", &json!({"layout": "column", "gapX": 4})).unwrap();
    assert!(near(bounds(&s, b), (0.0, 24.0, 20.0, 20.0)), "gapY follows gapX");
    // 20 × 44 centred on the 400 × 300 artboard.
    s.execute("addon.arrange.grid", &json!({"layout": "column", "gapY": 4, "centerOnArtboard": true})).unwrap();
    assert!(near(bounds(&s, a), (190.0, 128.0, 20.0, 20.0)), "{:?}", bounds(&s, a));
    // In place already: no step.
    let n = steps(&s);
    s.execute("addon.arrange.grid", &json!({"layout": "column", "gapY": 4, "centerOnArtboard": true})).unwrap();
    assert_eq!(steps(&s), n);
    // More columns than objects: one row.
    s.execute("addon.arrange.grid", &json!({"columns": 50, "gapX": 0})).unwrap();
    assert!(near(bounds(&s, b), (210.0, 128.0, 20.0, 20.0)), "{:?}", bounds(&s, b));
}

#[test]
fn grid_measures_visual_bounds() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    s.execute("addon.arrange.grid", &json!({"layout": "row", "gapX": 0})).unwrap();
    // Visual boxes 24 wide, touching.
    assert!(near(bounds(&s, b), (24.0, 0.0, 20.0, 20.0)), "{:?}", bounds(&s, b));
}

#[test]
fn offset_chains_a_row_in_stacking_order_from_the_first_in_place() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 50.0, 20.0, 10.0);
    let b = rect(&mut s, 0.0, 200.0, 40.0, 30.0);
    let c = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    select(&mut s, &[c, a, b]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.offset", &json!({"gap": 5})).unwrap();
    assert_eq!(r["count"], json!(3));
    assert_eq!(steps(&s), n + 1, "one undo step");
    // From the back: a stays, b starts 5 past a's right edge, c 5 past b's; each keeps its y.
    assert!(near(bounds(&s, a), (100.0, 50.0, 20.0, 10.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (125.0, 200.0, 40.0, 30.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (170.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, c));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(bounds(&s, b), (0.0, 200.0, 40.0, 30.0)));
    assert!(near(bounds(&s, c), (300.0, 0.0, 10.0, 10.0)));
    // Reversed: c stays, then b, then a. The gap defaults to 10.
    s.execute("addon.arrange.offset", &json!({"reverse": true})).unwrap();
    assert!(near(bounds(&s, c), (300.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, c));
    assert!(near(bounds(&s, b), (320.0, 200.0, 40.0, 30.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, a), (370.0, 50.0, 20.0, 10.0)), "{:?}", bounds(&s, a));
}

#[test]
fn offset_chains_a_column_by_position_either_way_and_overlaps_with_a_negative_gap() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 100.0, 10.0, 20.0);
    let b = rect(&mut s, 50.0, 0.0, 10.0, 10.0);
    let c = rect(&mut s, 100.0, 40.0, 10.0, 30.0);
    select(&mut s, &[a, b, c]);
    // Top to bottom: b, c, a; each 5 into the one before it, keeping its x.
    s.execute("addon.arrange.offset", &json!({"direction": "column", "order": "position", "gap": -5})).unwrap();
    assert!(near(bounds(&s, b), (50.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (100.0, 5.0, 10.0, 30.0)), "{:?}", bounds(&s, c));
    assert!(near(bounds(&s, a), (0.0, 30.0, 10.0, 20.0)), "{:?}", bounds(&s, a));
    s.execute("edit.undo", &json!({})).unwrap();
    // Bottom to top: a stays, then c, then b.
    s.execute("addon.arrange.offset", &json!({"direction": "column", "order": "position", "reverse": true, "gap": 0})).unwrap();
    assert!(near(bounds(&s, a), (0.0, 100.0, 10.0, 20.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, c), (100.0, 120.0, 10.0, 30.0)), "{:?}", bounds(&s, c));
    assert!(near(bounds(&s, b), (50.0, 150.0, 10.0, 10.0)), "{:?}", bounds(&s, b));
    s.execute("edit.undo", &json!({})).unwrap();
    // Left to right in a row: a, b, c.
    s.execute("addon.arrange.offset", &json!({"order": "position", "gap": 1})).unwrap();
    assert!(near(bounds(&s, a), (0.0, 100.0, 10.0, 20.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (11.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (22.0, 40.0, 10.0, 30.0)), "{:?}", bounds(&s, c));
}

#[test]
fn offset_measures_visual_bounds_and_clipping_groups_by_their_mask() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    s.execute("addon.arrange.offset", &json!({"gap": 0})).unwrap();
    // Visual boxes 24 wide, touching.
    assert!(near(bounds(&s, b), (24.0, 0.0, 20.0, 20.0)), "{:?}", bounds(&s, b));
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    // A 200 wide object clipped to a 30 wide mask at x 100.
    let clipped = rect(&mut s, 50.0, 50.0, 200.0, 10.0);
    let mask = rect(&mut s, 100.0, 40.0, 30.0, 30.0);
    select(&mut s, &[clipped, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    let c = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a, group, c]);
    s.execute("addon.arrange.offset", &json!({"gap": 0})).unwrap();
    // The mask starts at a's right edge, and c at the mask's.
    assert!(near(bounds(&s, mask), (20.0, 40.0, 30.0, 30.0)), "{:?}", bounds(&s, mask));
    assert!(near(bounds(&s, clipped), (-30.0, 50.0, 200.0, 10.0)), "{:?}", bounds(&s, clipped));
    assert!(near(bounds(&s, c), (50.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, c));
}

#[test]
fn offset_chains_pixel_aligned_objects_from_where_they_snap() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..4).map(|i| rect(&mut s, 100.0 * f64::from(i), 0.0, 10.0, 10.0)).collect();
    select(&mut s, &ids);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    s.execute("addon.arrange.offset", &json!({"gap": 0.25})).unwrap();
    let b: Vec<Rect> = ids.iter().map(|i| bounds(&s, *i)).collect();
    let gaps: Vec<f64> = b.windows(2).map(|w| w[1].x0 - w[0].x1).collect();
    assert_eq!(gaps.len(), 3, "{gaps:?}");
    assert!(gaps.iter().all(|g| *g < 2.0), "they moved together: {gaps:?}");
    // Each one starts from where the one before it snapped to, so every gap is the same.
    assert!(gaps.iter().all(|g| (g - gaps[0]).abs() < 1e-6), "{gaps:?}");
    // Touching objects that all snap back where they were: no undo step.
    let mut s = session();
    let ids: Vec<NodeId> = (0..4).map(|i| rect(&mut s, 10.0 * f64::from(i), 0.0, 10.0, 10.0)).collect();
    select(&mut s, &ids);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    let n = steps(&s);
    s.execute("addon.arrange.offset", &json!({"gap": 0.25})).unwrap();
    assert_eq!(steps(&s), n);
}

#[test]
fn offset_chains_from_where_a_pixel_aligned_symbol_instance_snaps() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    let b = NodeId(s.execute("symbol.new", &json!({"name": "Pixel", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap());
    let c = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a, b, c]);
    let gap = 0.25;
    let n = steps(&s);
    s.execute("addon.arrange.offset", &json!({"gap": gap})).unwrap();
    let (a, b, c) = (bounds(&s, a), bounds(&s, b), bounds(&s, c));
    assert!((b.x0 - a.x1 - gap).abs() > 1e-6, "the instance snapped: {a:?} {b:?}");
    assert!((c.x0 - b.x1 - gap).abs() < 1e-6, "the next gap is {gap}: {b:?} {c:?}");
    assert_eq!(steps(&s), n + 1);
    s.execute("addon.arrange.offset", &json!({"gap": gap})).unwrap();
    assert_eq!(steps(&s), n + 1, "snapping back in place adds no undo step");
}

#[test]
fn offset_chains_from_the_edge_an_objects_on_path_group_ends_with() {
    for gap in [0.6, 0.3, 1.45] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let aligned = rect(&mut s, 100.0, 100.0, 10.0, 10.0);
        select(&mut s, &[aligned]);
        s.execute("object.setPixelAligned", &json!({})).unwrap();
        let loose = rect(&mut s, 100.0, 200.0, 10.0, 10.0);
        let path = NodeId(s.execute("shape.line", &json!({"x1": 30.5, "y1": 50.0, "x2": 30.5, "y2": 150.0})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[aligned, loose]);
        let g = NodeId(s.execute("object.objectsOnPath.attach", &json!({"path": path.0})).unwrap()["id"].as_u64().unwrap());
        let c = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
        select(&mut s, &[a, g, c]);
        s.execute("addon.arrange.offset", &json!({"gap": gap})).unwrap();
        let (gb, cb) = (bounds(&s, g), bounds(&s, c));
        assert!((cb.x0 - gb.x1 - gap).abs() < 1e-6, "gap {gap}: the next one starts {gap} past the group's final edge: {gb:?} {cb:?}");
    }
}

#[test]
fn offset_makes_no_step_when_nothing_moves_and_skips_locked_objects() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 30.0, 50.0, 20.0, 20.0);
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.offset"), "off with one object");
    select(&mut s, &[a, b]);
    assert!(enabled(&s, "addon.arrange.offset"));
    // Already 10 apart in a row.
    let n = steps(&s);
    s.execute("addon.arrange.offset", &json!({})).unwrap();
    assert_eq!(steps(&s), n, "no step when nothing moves");
    // Two objects in one group are one object: nothing to chain.
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    assert!(!enabled(&s, "addon.arrange.offset"), "off with one group");
    refuses(&mut s, "addon.arrange.offset", &[json!({"gap": 50})]);
    s.execute("edit.undo", &json!({})).unwrap();
    let c = rect(&mut s, 200.0, 200.0, 10.0, 10.0);
    select(&mut s, &[b]);
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("addon.arrange.offset", &json!({"gap": 0})).unwrap();
    assert!(near(bounds(&s, b), (30.0, 50.0, 20.0, 20.0)), "the locked object stays, {:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (20.0, 200.0, 10.0, 10.0)), "{:?}", bounds(&s, c));
}

#[test]
fn offset_refuses_bad_params() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    let b = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    select(&mut s, &[a, b]);
    refuses(
        &mut s,
        "addon.arrange.offset",
        &[
            json!({"direction": "diagonal"}),
            json!({"direction": 1}),
            json!({"gap": 1e7}),
            json!({"gap": -1e7}),
            json!({"gap": "10"}),
            json!({"order": "size"}),
            json!({"reverse": "yes"}),
        ],
    );
}

#[test]
fn swap_trades_places_and_optionally_sizes() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    let b = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    let c = rect(&mut s, 200.0, 200.0, 5.0, 5.0);
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.swap"));
    select(&mut s, &[a, b, c]);
    assert!(!enabled(&s, "addon.arrange.swap"));
    refuses(&mut s, "addon.arrange.swap", &[json!({})]);
    select(&mut s, &[a, b]);
    assert!(enabled(&s, "addon.arrange.swap"));
    let n = steps(&s);
    s.execute("addon.arrange.swap", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 1);
    // Centres (10, 5) and (120, 120) swap; sizes stay.
    assert!(near(bounds(&s, a), (110.0, 115.0, 20.0, 10.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (-10.0, -15.0, 40.0, 40.0)), "{:?}", bounds(&s, b));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.arrange.swap", &json!({"size": true})).unwrap();
    assert!(near(bounds(&s, a), (100.0, 100.0, 40.0, 40.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (0.0, 0.0, 20.0, 10.0)), "{:?}", bounds(&s, b));
}

#[test]
fn swap_with_sizes_scales_strokes_as_asked() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    let weight = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width();
    s.execute("addon.arrange.swap", &json!({"size": true})).unwrap();
    assert_eq!((weight(&s, a), weight(&s, b)), (2.0, 2.0), "off by default (the preference)");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.arrange.swap", &json!({"size": true, "scaleStrokes": true})).unwrap();
    assert!((weight(&s, a) - 4.0).abs() < 1e-9 && (weight(&s, b) - 1.0).abs() < 1e-9, "{} {}", weight(&s, a), weight(&s, b));
}

#[test]
fn replace_puts_a_copy_of_the_top_object_in_each_place() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 40.0);
    let b = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    let top = rect(&mut s, 200.0, 200.0, 10.0, 5.0);
    select(&mut s, &[top]);
    assert!(!enabled(&s, "addon.arrange.replace"));
    refuses(&mut s, "addon.arrange.replace", &[json!({})]);
    select(&mut s, &[a, b, top]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.replace", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 1);
    let ids: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 2);
    let st = s.doc().unwrap();
    assert!(st.doc.node(a).is_none() && st.doc.node(b).is_none(), "replaced objects deleted");
    assert!(st.doc.node(top).is_some(), "the top object stays");
    assert_eq!(st.selection.objects, ids, "the copies are selected");
    // Kept size, centred on (10, 20) and (120, 120); each in its object's place (bottom, then middle).
    assert!(near(bounds(&s, ids[0]), (5.0, 17.5, 10.0, 5.0)), "{:?}", bounds(&s, ids[0]));
    assert!(near(bounds(&s, ids[1]), (115.0, 117.5, 10.0, 5.0)), "{:?}", bounds(&s, ids[1]));
    let layer = &s.doc().unwrap().doc.layers[0];
    let order: Vec<NodeId> = layer.children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(order, [ids[0], ids[1], top]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).is_some());
}

#[test]
fn replace_fits_the_copies_and_can_keep_the_originals() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 40.0);
    let top = rect(&mut s, 200.0, 200.0, 10.0, 5.0);
    select(&mut s, &[a, top]);
    let r = s.execute("addon.arrange.replace", &json!({"fit": "bounds", "keep": true})).unwrap();
    let copy = NodeId(r["ids"][0].as_u64().unwrap());
    assert!(near(bounds(&s, copy), (0.0, 0.0, 20.0, 40.0)), "{:?}", bounds(&s, copy));
    let order: Vec<NodeId> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(order, [a, copy, top], "kept: the copy goes right above it");
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[a, top]);
    let r = s.execute("addon.arrange.replace", &json!({"fit": "proportional"})).unwrap();
    let copy = NodeId(r["ids"][0].as_u64().unwrap());
    // 10 × 5 into 20 × 40: twice as large, centred on (10, 20).
    assert!(near(bounds(&s, copy), (0.0, 15.0, 20.0, 10.0)), "{:?}", bounds(&s, copy));
}

#[test]
fn size_gives_each_object_a_width_and_height() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    let b = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    select(&mut s, &[a, b]);
    let n = steps(&s);
    s.execute("addon.arrange.size", &json!({"width": 30})).unwrap();
    assert_eq!(steps(&s), n + 1);
    // About each centre; the height stays.
    assert!(near(bounds(&s, a), (-5.0, 0.0, 30.0, 10.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (105.0, 100.0, 30.0, 40.0)), "{:?}", bounds(&s, b));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.arrange.size", &json!({"width": 40, "proportional": true, "reference": 0})).unwrap();
    assert!(near(bounds(&s, a), (0.0, 0.0, 40.0, 20.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (100.0, 100.0, 40.0, 40.0)), "{:?}", bounds(&s, b));
    s.execute("addon.arrange.size", &json!({"width": 10, "height": 12, "proportional": true, "reference": 8})).unwrap();
    assert!(near(bounds(&s, a), (30.0, 8.0, 10.0, 12.0)), "both given: both set, {:?}", bounds(&s, a));
}

/// Three rectangles from the back, all selected: `a` 20 × 10 at the origin, `b` 40 × 40 at
/// (100, 100) and `c` 10 × 30 at (200, 0).
fn three(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let a = rect(s, 0.0, 0.0, 20.0, 10.0);
    let b = rect(s, 100.0, 100.0, 40.0, 40.0);
    let c = rect(s, 200.0, 0.0, 10.0, 30.0);
    select(s, &[a, b, c]);
    (a, b, c)
}

#[test]
fn match_gives_the_others_the_key_objects_size() {
    let mut s = session();
    let (a, b, c) = three(&mut s);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    let n = steps(&s);
    let r = s.execute("addon.arrange.match", &json!({"size": "both"})).unwrap();
    assert_eq!(r, json!({"source": b.0, "count": 2}));
    assert_eq!(steps(&s), n + 1, "one undo step");
    // About each center; the key object stays.
    assert!(near(bounds(&s, a), (-10.0, -15.0, 40.0, 40.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, c), (185.0, -5.0, 40.0, 40.0)), "{:?}", bounds(&s, c));
    assert!(near(bounds(&s, b), (100.0, 100.0, 40.0, 40.0)), "{:?}", bounds(&s, b));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(bounds(&s, a), (0.0, 0.0, 20.0, 10.0)));
    // The width, with the height in proportion, about the top-left corner.
    s.execute("addon.arrange.match", &json!({"size": "width", "reference": 0})).unwrap();
    assert!(near(bounds(&s, a), (0.0, 0.0, 40.0, 20.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, c), (200.0, 0.0, 40.0, 120.0)), "{:?}", bounds(&s, c));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "height", "reference": 8})).unwrap();
    assert!(near(bounds(&s, a), (-60.0, -30.0, 80.0, 40.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, c), (196.6666666666667, -10.0, 13.333333333333334, 40.0)), "{:?}", bounds(&s, c));
}

#[test]
fn match_takes_the_top_or_the_bottom_object_without_a_key() {
    let mut s = session();
    let (a, b, c) = three(&mut s);
    // No key object: the frontmost, c.
    let r = s.execute("addon.arrange.match", &json!({"size": "both"})).unwrap();
    assert_eq!(r["source"], json!(c.0));
    assert!(near(bounds(&s, a), (5.0, -10.0, 10.0, 30.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (115.0, 105.0, 10.0, 30.0)), "{:?}", bounds(&s, b));
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("addon.arrange.match", &json!({"source": "bottom", "size": "both"})).unwrap();
    assert_eq!(r["source"], json!(a.0));
    assert!(near(bounds(&s, b), (110.0, 115.0, 20.0, 10.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (195.0, 10.0, 20.0, 10.0)), "{:?}", bounds(&s, c));
    s.execute("edit.undo", &json!({})).unwrap();
    // "top" names the frontmost even while a key object is set.
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    let r = s.execute("addon.arrange.match", &json!({"source": "top", "size": "both"})).unwrap();
    assert_eq!(r["source"], json!(c.0));
}

#[test]
fn match_turns_the_others_to_the_sources_angle() {
    let mut s = session();
    let (a, b, c) = three(&mut s);
    select(&mut s, &[b]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    select(&mut s, &[a, b, c]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    let n = steps(&s);
    s.execute("addon.arrange.match", &json!({"rotate": true, "size": "both"})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    for (id, center) in [(a, (10.0, 5.0)), (c, (205.0, 15.0))] {
        let o = s.transform_box(&[id]).unwrap();
        assert!((o.angle - 30.0).abs() < 1e-6, "{id:?} turned to {}", o.angle);
        assert!((o.rect.width() - 40.0).abs() < 1e-6 && (o.rect.height() - 40.0).abs() < 1e-6, "{id:?} sized {:?}", o.rect);
        let at = o.center();
        assert!((at.x - center.0).abs() < 1e-6 && (at.y - center.1).abs() < 1e-6, "{id:?} turned about its center: {at:?}");
    }
    // Turned back to the angle of an unturned source.
    let d = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a, d]);
    s.execute("addon.arrange.match", &json!({"rotate": true, "source": "top"})).unwrap();
    assert!(s.transform_box(&[a]).unwrap().angle.abs() < 1e-6);
}

#[test]
fn match_size_and_rotation_measure_pixel_aligned_art_in_its_final_frame() {
    for size in ["width", "height", "both"] {
        let mut s = session();
        let target = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        select(&mut s, &[target]);
        s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
        let source = rect(&mut s, 100.0, 0.0, 10.5, 10.5);
        select(&mut s, &[source]);
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        let wanted = s.transform_box(&[source]).unwrap();
        select(&mut s, &[target, source]);
        s.execute("select.key", &json!({"id": source.0})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let n = steps(&s);
        let r = s.execute("addon.arrange.match", &json!({"size": size, "rotate": true})).unwrap();
        assert_eq!(r, json!({"source": source.0, "count": 1}));
        let measured = s.transform_box(&[target]).unwrap();
        assert!((measured.angle - wanted.angle).abs() < 1e-6, "{size}: {measured:?}");
        assert!((measured.rect.width() - wanted.rect.width()).abs() < 1e-6, "{size}: {measured:?}");
        assert!((measured.rect.height() - wanted.rect.height()).abs() < 1e-6, "{size}: {measured:?}");
        assert_eq!(steps(&s), n + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(*s.doc().unwrap().doc == *before);
    }
}

#[test]
fn match_rotation_refuses_when_pixel_snapping_would_move_the_reference_point() {
    for wrap in ["path", "group", "compound"] {
        let mut s = session();
        let target = rect(&mut s, 0.0, 0.0, 10.0, 11.0);
        if wrap != "compound" {
            s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
        }
        let target = match wrap {
            "group" => NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()),
            "compound" => NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap()),
            _ => target,
        };
        select(&mut s, &[target]);
        if wrap == "compound" {
            s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
        }
        let source = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
        select(&mut s, &[source]);
        s.execute("object.rotate", &json!({"angle": 90})).unwrap();
        select(&mut s, &[target, source]);
        s.execute("select.key", &json!({"id": source.0})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let n = steps(&s);
        // Turned a quarter about its center (5, 5.5), the 10 x 11 path's edges land on half points,
        // and snapping them back to the grid would move that center.
        let e = s.execute("addon.arrange.match", &json!({"rotate": true})).unwrap_err().to_string();
        assert!(e.contains("reference point"), "{wrap}: {e}");
        assert_eq!(steps(&s), n, "{wrap}: no undo step");
        assert!(*s.doc().unwrap().doc == *before, "{wrap}");
    }
}

#[test]
fn match_rotation_keeps_a_mixed_group_in_one_piece_or_refuses() {
    let mut s = session();
    let aligned = rect(&mut s, 0.0, 0.0, 10.0, 11.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let loose = rect(&mut s, 20.0, 0.0, 10.0, 11.0);
    select(&mut s, &[aligned, loose]);
    let target = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let source = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    select(&mut s, &[source]);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    let gap = |s: &Session| {
        let (a, b) = (s.transform_box(&[aligned]).unwrap().center(), s.transform_box(&[loose]).unwrap().center());
        b - a
    };
    let before = s.doc().unwrap().doc.clone();
    match s.execute("addon.arrange.match", &json!({"rotate": true})) {
        // Turned a quarter, the members' centers keep their distance and only change direction.
        Ok(_) => assert!((gap(&s).hypot() - 20.0).abs() < 1e-6, "the members moved apart: {:?}", gap(&s)),
        Err(e) => {
            assert!(e.to_string().contains("reference point"), "{e}");
            assert!(*s.doc().unwrap().doc == *before);
        }
    }
}

#[test]
fn match_rotation_refuses_a_target_without_bounds_when_its_angle_differs() {
    for angle in [0, 30] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let target = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[a]);
        s.execute("edit.clear", &json!({})).unwrap();
        let b = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
        let source = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.rotate", &json!({"angle": angle})).unwrap();
        select(&mut s, &[b]);
        s.execute("edit.clear", &json!({})).unwrap();
        assert!(s.transform_box(&[target]).is_none());
        assert!(s.transform_box(&[source]).is_none());
        assert!((s.doc().unwrap().doc.bbox_angle(&[source]) - f64::from(angle)).abs() < 1e-6);
        select(&mut s, &[target, source]);
        s.execute("select.key", &json!({"id": source.0})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let n = steps(&s);
        let result = s.execute("addon.arrange.match", &json!({"rotate": true}));
        if angle == 0 {
            assert_eq!(result.unwrap(), json!({"source": source.0, "count": 1}));
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains(&format!("object {} has no bounds to rotate", target.0)), "{error}");
        }
        assert_eq!(steps(&s), n);
        assert!(*s.doc().unwrap().doc == *before);
    }
}

#[test]
fn match_puts_the_others_directly_above_the_source() {
    let mut s = session();
    let (a, b, c) = three(&mut s);
    let d = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    select(&mut s, &[d, a, c]);
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    let n = steps(&s);
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!(layer_order(&s), [a, c, d, b], "in the order they had, above the key object");
    assert!(near(bounds(&s, c), (200.0, 0.0, 10.0, 30.0)), "nothing else changes");
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(steps(&s), n + 1, "already above it: no step");
    // An object in another layer goes into the source's.
    s.execute("layer.new", &json!({})).unwrap();
    let e = rect(&mut s, 0.0, 200.0, 10.0, 10.0);
    select(&mut s, &[b, e]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(layer_order(&s), [a, c, d, b, e]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layer_order(&s), [a, c, d, b]);
}

#[test]
fn match_makes_no_step_when_everything_matches() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    let b = rect(&mut s, 100.0, 100.0, 20.0, 10.0);
    select(&mut s, &[a, b]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.match", &json!({"size": "both", "rotate": true})).unwrap();
    assert_eq!(r["count"], json!(1));
    assert_eq!(steps(&s), n, "the same size and angle: no step");
}

#[test]
fn match_turns_the_others_about_their_reference_point() {
    let mut s = session();
    let (a, b, c) = three(&mut s);
    select(&mut s, &[b]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    select(&mut s, &[a, b, c]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"rotate": true, "reference": 0})).unwrap();
    // Each top-left corner stays where it was.
    for (id, corner) in [(a, (0.0, 0.0)), (c, (200.0, 0.0))] {
        let o = s.transform_box(&[id]).unwrap();
        assert!((o.angle - 30.0).abs() < 1e-6, "{id:?} turned to {}", o.angle);
        let at = o.to_doc() * craft_geom::reference_point(o.rect, 0);
        assert!((at.x - corner.0).abs() < 1e-6 && (at.y - corner.1).abs() < 1e-6, "{id:?} turned about its top-left corner: {at:?}");
    }
}

#[test]
fn match_scales_strokes_as_asked() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    let weight = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width();
    s.execute("addon.arrange.match", &json!({"size": "both"})).unwrap();
    assert_eq!(weight(&s, a), 2.0, "off by default (the preference)");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both", "scaleStrokes": true})).unwrap();
    assert!((weight(&s, a) - 4.0).abs() < 1e-9, "{}", weight(&s, a));
    assert!(near(bounds(&s, a), (-5.0, -5.0, 20.0, 20.0)), "{:?}", bounds(&s, a));
}

/// Running `cmd` with Scale Strokes & Effects on doubles the 2 pt stroke of a 10 pt square, and
/// replaying its journal entry after the preference is turned off scales the stroke the same way.
fn replays_the_stroke_scaling_it_ran_with(cmd: &str, p: Value) {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    let weight = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width();
    s.execute("prefs.set", &json!({"key": "scaleStrokes", "value": true})).unwrap();
    s.execute(cmd, &p).unwrap();
    assert!((weight(&s) - 4.0).abs() < 1e-9, "{cmd}: {}", weight(&s));
    let (id, q) = s.journal.last().unwrap().clone();
    assert_eq!(id, cmd);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "scaleStrokes", "value": false})).unwrap();
    select(&mut s, &[a, b]);
    s.replay(&id, &q).unwrap();
    assert!((weight(&s) - 4.0).abs() < 1e-9, "{cmd} replayed: {}", weight(&s));
}

/// Running `cmd` with Scale Corners on doubles the 2 pt corner radius of a 10 pt rounded square,
/// and replaying its journal entry after the preference is turned off scales the corners the same way.
fn replays_the_corner_scaling_it_ran_with(cmd: &str, p: Value) {
    let mut s = session();
    let a = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10, "radius": 2})).unwrap()["id"].as_u64().unwrap());
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    let radius = |s: &Session| match s.doc().unwrap().doc.node(a).unwrap().live_shape() {
        Some(vectorcraft_doc::LiveShape::Rectangle { radii, xf, .. }) => radii[0] * xf.as_coeffs()[0],
        _ => panic!("not a live rectangle"),
    };
    select(&mut s, &[a, b]);
    s.execute("prefs.set", &json!({"key": "scaleCorners", "value": true})).unwrap();
    s.execute(cmd, &p).unwrap();
    assert!((radius(&s) - 4.0).abs() < 1e-9, "{cmd}: {}", radius(&s));
    let (id, q) = s.journal.last().unwrap().clone();
    assert_eq!(id, cmd);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "scaleCorners", "value": false})).unwrap();
    select(&mut s, &[a, b]);
    s.replay(&id, &q).unwrap();
    assert!((radius(&s) - 4.0).abs() < 1e-9, "{cmd} replayed: {}", radius(&s));
}

#[test]
fn match_replays_with_the_corner_scaling_it_ran_with() {
    replays_the_corner_scaling_it_ran_with("addon.arrange.match", json!({"size": "both"}));
}

#[test]
fn set_size_of_each_replays_with_the_corner_scaling_it_ran_with() {
    replays_the_corner_scaling_it_ran_with("addon.arrange.size", json!({"width": 20, "height": 20}));
}

#[test]
fn swap_replays_with_the_corner_scaling_it_ran_with() {
    replays_the_corner_scaling_it_ran_with("addon.arrange.swap", json!({"size": true}));
}

#[test]
fn match_stacking_leaves_a_clipping_path_in_place() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let mask = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    select(&mut s, &[art, mask]);
    let group = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let container = s.doc().unwrap().doc.node(group).unwrap();
    assert_eq!(container.children().unwrap().first().unwrap().id, art);
    assert_eq!(container.children().unwrap().last().unwrap().id, mask);
    assert_eq!(container.clipping_path().unwrap().id, mask);
    assert!(s.doc().unwrap().doc.node(mask).unwrap().is_clipping_path());
    let x = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    select(&mut s, &[mask, x]);
    s.execute("select.key", &json!({"id": x.0})).unwrap();
    refuses(&mut s, "addon.arrange.match", &[json!({"stacking": true})]);
    select(&mut s, &[art, x]);
    s.execute("select.key", &json!({"id": x.0})).unwrap();
    let n = steps(&s);
    let r = s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(r["count"], json!(1));
    assert_eq!(steps(&s), n + 1);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(art), d.parent_of(x));
    let siblings = d.node(d.parent_of(x).unwrap()).unwrap().children().unwrap();
    let source_index = siblings.iter().position(|c| c.id == x).unwrap();
    assert_eq!(siblings[source_index + 1].id, art);
    assert_eq!(d.node(group).unwrap().clipping_path().unwrap().id, mask);
}

#[test]
fn match_size_refuses_a_target_with_no_width() {
    let mut s = session();
    let line = NodeId(s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 0, "y2": 50})).unwrap()["id"].as_u64().unwrap());
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[line, b]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    refuses(&mut s, "addon.arrange.match", &[json!({"size": "width"}), json!({"size": "both"})]);
    // Its height can still take the source's.
    s.execute("addon.arrange.match", &json!({"size": "height"})).unwrap();
    assert!((bounds(&s, line).height() - 20.0).abs() < 1e-6, "{:?}", bounds(&s, line));
}

#[test]
fn match_size_refuses_a_target_with_no_width_for_a_narrow_tall_source() {
    let mut s = session();
    let line = NodeId(s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 0, "y2": 50})).unwrap()["id"].as_u64().unwrap());
    let b = rect(&mut s, 100.0, 0.0, 0.05, 100000.0);
    select(&mut s, &[line, b]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    refuses(&mut s, "addon.arrange.match", &[json!({"size": "both"})]);
}

#[test]
fn match_size_uses_preview_bounds_for_a_target_with_no_geometric_width() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let line = NodeId(s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 0, "y2": 50})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[line]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2, "cap": "butt"})).unwrap();
    let b = rect(&mut s, 100.0, 0.0, 2.0, 100.0);
    select(&mut s, &[b]);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    select(&mut s, &[line, b]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both", "scaleStrokes": false})).unwrap();
    let measured = s.transform_box(&[line]).unwrap().rect;
    let wanted = s.transform_box(&[b]).unwrap().rect;
    assert!((measured.width() - wanted.width()).abs() < 1e-6, "{measured:?}");
    assert!((measured.height() - wanted.height()).abs() < 1e-6, "{measured:?}");
    select(&mut s, &[b]);
    s.execute("object.setBounds", &json!({"width": 4})).unwrap();
    select(&mut s, &[line, b]);
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    refuses(&mut s, "addon.arrange.match", &[json!({"size": "both", "scaleStrokes": false})]);
}

#[test]
fn match_stacking_takes_a_member_out_of_its_intertwine_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let b = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    select(&mut s, &[a, b]);
    let g = NodeId(s.execute("object.intertwine.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.intertwine.arrange", &json!({"at": [30, 30], "order": "front", "member": a.0})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).unwrap().extras().intertwine.is_some(), "a is drawn over b in their overlap");
    let c = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a, c]);
    s.execute("select.key", &json!({"id": c.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_ne!(d.parent_of(a), Some(g), "a left the Intertwine group");
    let e = d.node(a).unwrap().extras();
    assert!(e.intertwine.is_none() && e.intertwine_tiers.is_empty(), "a keeps no Intertwine areas");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(a), Some(g), "undo puts a back in its group");
}

#[test]
fn match_stacking_needs_no_bounds_on_the_source() {
    let mut s = session();
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    select(&mut s, &[b, g]);
    s.execute("select.key", &json!({"id": g.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(layer_order(&s), [g, b], "b goes directly above the empty group");
}

#[test]
fn match_stacking_refuses_intertwine_nesting_beside_an_empty_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let source = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let b = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    select(&mut s, &[source, b]);
    let parent = NodeId(s.execute("object.intertwine.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[a]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.transform_box(&[source]).is_none());
    assert_eq!(s.doc().unwrap().doc.parent_of(source), Some(parent));
    let c = rect(&mut s, 100.0, 0.0, 40.0, 40.0);
    let d = rect(&mut s, 120.0, 20.0, 40.0, 40.0);
    select(&mut s, &[c, d]);
    let target = NodeId(s.execute("object.intertwine.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[source, target]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let n = steps(&s);
    let error = s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap_err().to_string();
    assert!(error.contains("can't be intertwined"), "{error}");
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before);
}

#[test]
fn match_refuses_restacking_into_a_locked_container() {
    for lock_ancestor in [false, true] {
        let mut s = session();
        let source = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        select(&mut s, &[source]);
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[group]);
        let ancestor = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let target = rect(&mut s, 100.0, 0.0, 40.0, 40.0);
        select(&mut s, &[source, target]);
        s.execute("select.key", &json!({"id": source.0})).unwrap();
        let locked = if lock_ancestor { ancestor } else { group };
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(locked).unwrap().locked = true;
        let before = s.doc().unwrap().doc.clone();
        let n = steps(&s);
        let e = s.execute("addon.arrange.match", &json!({"size": "both", "stacking": true})).unwrap_err();
        assert!(e.to_string().contains("the layer or group is locked"), "{e}");
        assert_eq!(steps(&s), n);
        assert_eq!(s.doc().unwrap().doc.layers, before.layers);
    }
}

#[test]
fn match_refuses_restacking_among_a_blends_inputs() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("object.blend.make", &json!({})).unwrap();
    let target = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, target]);
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let n = steps(&s);
    let e = s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap_err();
    assert!(e.to_string().contains("can't go beside the source object"), "{e}");
    assert_eq!(steps(&s), n);
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
}

#[test]
fn match_refuses_taking_a_target_out_of_a_locked_container() {
    let mut s = session();
    let target = rect(&mut s, 100.0, 0.0, 40.0, 40.0);
    select(&mut s, &[target]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let source = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[source, target]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group).unwrap().locked = true;
    let before = s.doc().unwrap().doc.clone();
    let n = steps(&s);
    let e = s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap_err();
    assert!(e.to_string().contains("the layer or group is locked"), "{e}");
    assert_eq!(steps(&s), n);
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
}

#[test]
fn match_refuses_taking_a_target_out_of_a_blend_but_restacks_the_whole_blend() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    let blend = NodeId(s.execute("object.blend.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let between = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    let source = rect(&mut s, 250.0, 0.0, 20.0, 20.0);
    assert_eq!(layer_order(&s), [blend, between, source]);
    select(&mut s, &[a, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let n = steps(&s);
    let e = s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap_err();
    assert!(e.to_string().contains("a blend's input objects"), "{e}");
    assert_eq!(steps(&s), n);
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
    select(&mut s, &[blend, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!(layer_order(&s), [between, source, blend]);
}

#[test]
fn match_refuses_restacking_live_paint_art_but_moves_beside_a_whole_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    select(&mut s, &[a, b]);
    let g = NodeId(s.execute("livePaint.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let between = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    let target = rect(&mut s, 250.0, 0.0, 20.0, 20.0);
    assert_eq!(layer_order(&s), [g, between, target]);
    let member = s.doc().unwrap().doc.children(Some(g)).unwrap()[0].id;
    select(&mut s, &[member, target]);
    s.execute("select.key", &json!({"id": member.0})).unwrap();
    let n = steps(&s);
    let e = s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap_err();
    assert!(e.to_string().contains("Live Paint art"), "{e}");
    assert_eq!(steps(&s), n);
    select(&mut s, &[g, target]);
    s.execute("select.key", &json!({"id": g.0})).unwrap();
    let before = s.doc().unwrap().doc.node(g).unwrap().clone();
    s.execute("addon.arrange.match", &json!({"stacking": true})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!(layer_order(&s), [g, target, between]);
    assert_eq!(s.doc().unwrap().doc.node(g).unwrap(), &before);
}

#[test]
fn match_turns_art_with_a_moving_effect_about_its_measured_point() {
    let mut s = session();
    s.prefs.use_preview_bounds = true;
    let a = rect(&mut s, 0.0, 0.0, 20.0, 40.0);
    select(&mut s, &[a]);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let b = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
    s.execute("effect.apply", &json!({"ids": [b.0], "effect": "distort.transform", "params": {"moveH": 30}})).unwrap();
    let center = |s: &Session| {
        let bx = s.transform_box(&[b]).unwrap();
        bx.to_doc() * craft_geom::reference_point(bx.rect, 4)
    };
    let before = center(&s);
    select(&mut s, &[a, b]);
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"rotate": true})).unwrap();
    let after = center(&s);
    assert!((after - before).hypot() < 1e-6, "{before:?} -> {after:?}");
}

/// The pixel-aligned object in a group that a Transform effect moves snaps once, from where the turned
/// group ends, and not also from where the turn alone puts it.
#[test]
fn match_rotation_snaps_a_member_of_a_group_with_a_moving_effect_once() {
    let turned = |aligned: bool| {
        let mut s = session();
        s.prefs.use_preview_bounds = true;
        let source = rect(&mut s, 200.0, 200.0, 20.0, 40.0);
        select(&mut s, &[source]);
        s.execute("object.rotate", &json!({"angle": 90})).unwrap();
        let outer = rect(&mut s, 0.0, 0.0, 100.0, 50.6);
        let member = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
        s.execute("object.setPixelAligned", &json!({"on": aligned})).unwrap();
        select(&mut s, &[outer, member]);
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("effect.apply", &json!({"ids": [group.0], "effect": "distort.transform", "params": {"moveH": 30.4}})).unwrap();
        select(&mut s, &[source, group]);
        s.execute("select.key", &json!({"id": source.0})).unwrap();
        s.execute("addon.arrange.match", &json!({"rotate": true})).unwrap();
        bounds(&s, member)
    };
    let (exact, snapped) = (turned(false), turned(true));
    // Each edge is off the grid by less than half a point, on one side or the other.
    let off = (exact.x0 - exact.x0.round()).abs();
    assert!((off - 0.3).abs() < 1e-6, "{exact:?}");
    assert!(near(snapped, (exact.x0.round(), exact.y0.round(), 10.0, 10.0)), "{exact:?} -> {snapped:?}");
}

/// A path of a pixel-aligned compound path moves as the compound path snaps, so a turn that can't keep
/// its reference point is refused as it is for a pixel-aligned path.
#[test]
fn match_rotation_refuses_a_path_that_its_pixel_aligned_compound_path_moves() {
    let mut s = session();
    let source = rect(&mut s, 200.0, 200.0, 20.0, 40.0);
    select(&mut s, &[source]);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let target = rect(&mut s, 0.0, 0.0, 10.0, 11.0);
    let other = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    select(&mut s, &[target, other]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    select(&mut s, &[source, target]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("addon.arrange.match", &json!({"rotate": true})).unwrap_err().to_string();
    assert!(e.contains("can't keep its size and reference point"), "{e}");
    assert!(*s.doc().unwrap().doc == *before);
}

/// Effects can draw a target so far out that its box can't be measured to a billionth of a point: the size
/// counts as reached at what those coordinates can tell apart.
#[test]
fn match_size_reaches_a_small_size_far_from_the_page() {
    let mut s = session();
    s.prefs.use_preview_bounds = true;
    let target = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    for _ in 0..2 {
        s.execute("effect.apply", &json!({"ids": [target.0], "effect": "distort.transform", "params": {"moveH": 5_000_000.3, "moveV": 5_000_000.7}}))
            .unwrap();
    }
    let source = rect(&mut s, 0.0, 100.0, 0.1, 0.1);
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both"})).unwrap();
    let b = bounds(&s, target);
    assert!((b.width() - 0.1).abs() < 1e-7 && (b.height() - 0.1).abs() < 1e-7, "{b:?}");
}

/// Art that an effect draws far to the side takes a height as exactly as art on the page.
#[test]
fn match_size_far_to_the_side_keeps_the_height_exact() {
    let mut s = session();
    s.prefs.use_preview_bounds = true;
    let target = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    for _ in 0..2 {
        s.execute("effect.apply", &json!({"ids": [target.0], "effect": "distort.transform", "params": {"moveH": 5_000_000.3}})).unwrap();
    }
    let source = rect(&mut s, 0.0, 1.0, 0.1, 0.1);
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both"})).unwrap();
    let b = bounds(&s, target);
    assert!((b.width() - 0.1).abs() < 1e-7 && (b.height() - 0.1).abs() < 1.1e-9, "{b:?}");
}

/// The box of a line painted by a scatter brush grows in steps, as copies are added. The copies here are
/// 10 points wide and are centered 15 and 45 points along the line. A box 35 points wide and high needs a
/// line too long for one copy, and the second copy makes the box larger. The line then takes the size
/// by its stroke.
#[test]
fn match_sizes_a_scatter_brushed_line_that_cannot_take_the_exact_size() {
    let mut s = session();
    s.prefs.use_preview_bounds = true;
    let dot = rect(&mut s, 0.0, 300.0, 10.0, 10.0);
    select(&mut s, &[dot]);
    // Another name than those of the brushes of a new document.
    let brush = s.execute("brush.new", &json!({"type": "scatter", "name": "Spaced squares", "params": {"spacing": [300, 300]}})).unwrap();
    assert_eq!(brush["name"], "Spaced squares");
    let source = rect(&mut s, 0.0, 0.0, 34.0, 34.0);
    let target = NodeId(s.execute("path.create", &json!({"d": "M100 100 L250 250"})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[target]);
    s.execute("brush.apply", &json!({"name": brush["name"]})).unwrap();
    select(&mut s, &[source, target]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both", "scaleStrokes": false})).unwrap();
    let line = s.doc().unwrap().doc.node(target).unwrap().geometric_bounds().unwrap();
    assert!((33.0..35.5).contains(&line.width()) && (33.0..35.5).contains(&line.height()), "{line:?}");
}

#[test]
fn match_checks_a_pixel_aligned_symbols_measured_point_after_snapping() {
    for size in ["none", "both"] {
        for dx in [0.0, 0.25] {
            let mut s = session();
            s.prefs.use_preview_bounds = true;
            let source = rect(&mut s, 0.0, 0.0, 40.0, 20.0);
            let art = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
            select(&mut s, &[art]);
            let target = NodeId(s.execute("symbol.new", &json!({"name": "Aligned", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap());
            s.execute("object.rotate", &json!({"angle": 30})).unwrap();
            s.execute("object.move", &json!({"dx": dx})).unwrap();
            s.execute("effect.apply", &json!({"ids": [target.0], "effect": "distort.transform", "params": {"moveH": 30}})).unwrap();
            let center = |s: &Session| {
                let b = s.transform_box(&[target]).unwrap();
                b.to_doc() * craft_geom::reference_point(b.rect, 4)
            };
            let at = center(&s);
            select(&mut s, &[source, target]);
            s.execute("select.key", &json!({"id": source.0})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let n = steps(&s);
            let result = s.execute("addon.arrange.match", &json!({"rotate": true, "size": size}));
            if dx == 0.0 {
                result.unwrap();
                assert!((center(&s) - at).hypot() < 1e-6, "{size}");
                let b = s.transform_box(&[target]).unwrap();
                assert!(b.angle.abs() < 1e-6, "{size}: {b:?}");
                if size == "both" {
                    let wanted = s.transform_box(&[source]).unwrap();
                    assert!((b.rect.width() - wanted.rect.width()).abs() < 1e-6, "{size}: {b:?}");
                    assert!((b.rect.height() - wanted.rect.height()).abs() < 1e-6, "{size}: {b:?}");
                }
                assert_eq!(steps(&s), n + 1);
                s.execute("edit.undo", &json!({})).unwrap();
            } else {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("can't keep its size and reference point as it turns"), "{size}: {error}");
            }
            assert_eq!(steps(&s), n, "{size}, dx={dx}");
            assert!(*s.doc().unwrap().doc == *before, "{size}, dx={dx}");
        }
    }
}

#[test]
fn match_refuses_when_snapping_moves_a_pixel_aligned_symbol_instance_without_preview_bounds() {
    let mut s = session();
    s.prefs.use_preview_bounds = false;
    let source = rect(&mut s, 0.0, 0.0, 40.0, 20.0);
    let art = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
    select(&mut s, &[art]);
    let target = NodeId(s.execute("symbol.new", &json!({"name": "Aligned", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("object.move", &json!({"dx": 0.25})).unwrap();
    select(&mut s, &[source, target]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let n = steps(&s);
    // Turned back to its natural angle, the instance snaps to whole points, which moves its center.
    let error = s.execute("addon.arrange.match", &json!({"rotate": true})).unwrap_err().to_string();
    assert!(error.contains("can't keep its size and reference point as it turns"), "{error}");
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before);
}

#[test]
fn match_turns_art_with_a_moving_fill_effect_about_its_measured_point() {
    for grouped in [false, true] {
        let mut s = session();
        s.prefs.use_preview_bounds = true;
        let a = rect(&mut s, 0.0, 0.0, 20.0, 40.0);
        select(&mut s, &[a]);
        s.execute("object.rotate", &json!({"angle": 90})).unwrap();
        let b = rect(&mut s, 100.0, 100.0, 40.0, 20.0);
        s.execute("effect.apply", &json!({"ids": [b.0], "item": 0, "effect": "distort.transform", "params": {"moveH": 30}})).unwrap();
        let b = if grouped {
            select(&mut s, &[b]);
            NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap())
        } else {
            b
        };
        let center = |s: &Session| {
            let bx = s.transform_box(&[b]).unwrap();
            bx.to_doc() * craft_geom::reference_point(bx.rect, 4)
        };
        let before = center(&s);
        select(&mut s, &[a, b]);
        s.execute("select.key", &json!({"id": a.0})).unwrap();
        s.execute("addon.arrange.match", &json!({"rotate": true})).unwrap();
        let after = center(&s);
        assert!((after - before).hypot() < 1e-6, "grouped={grouped}: {before:?} -> {after:?}");
        let d = &s.doc().unwrap().doc;
        assert!((d.bbox_angle(&[b]) - d.bbox_angle(&[a])).abs() < 1e-6);
    }
}

#[test]
fn match_replays_with_the_stroke_scaling_it_ran_with() {
    replays_the_stroke_scaling_it_ran_with("addon.arrange.match", json!({"size": "both"}));
}

#[test]
fn set_size_of_each_replays_with_the_stroke_scaling_it_ran_with() {
    replays_the_stroke_scaling_it_ran_with("addon.arrange.size", json!({"width": 20, "height": 20}));
}

#[test]
fn swap_replays_with_the_stroke_scaling_it_ran_with() {
    replays_the_stroke_scaling_it_ran_with("addon.arrange.swap", json!({"size": true}));
}

/// Running `cmd` with Scale Corners on scales the 2 pt corners of two rounded squares with them,
/// and replaying its journal entry after the preference is turned off scales them the same way.
fn replays_the_corner_shapes_it_ran_with(cmd: &str, p: Value) {
    let mut s = session();
    let square = |s: &mut Session, x: f64, w: f64| {
        NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": w, "height": w, "radius": 2})).unwrap()["id"].as_u64().unwrap())
    };
    let a = square(&mut s, 0.0, 10.0);
    let b = square(&mut s, 100.0, 20.0);
    let shapes = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.walk(|n| out.push(format!("{:?}", n.kind)));
        out.sort();
        out
    };
    s.execute("prefs.set", &json!({"key": "scaleCorners", "value": true})).unwrap();
    select(&mut s, &[a, b]);
    s.execute(cmd, &p).unwrap();
    let ran = shapes(&s);
    let (id, q) = s.journal.last().unwrap().clone();
    assert_eq!(id, cmd);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "scaleCorners", "value": false})).unwrap();
    select(&mut s, &[a, b]);
    s.replay(&id, &q).unwrap();
    assert_eq!(shapes(&s), ran, "{cmd} replayed with other corners");
}

#[test]
fn match_replays_two_rounded_squares_with_the_corners_it_ran_with() {
    replays_the_corner_shapes_it_ran_with("addon.arrange.match", json!({"size": "both"}));
}

#[test]
fn set_size_of_each_replays_two_rounded_squares_with_the_corners_it_ran_with() {
    replays_the_corner_shapes_it_ran_with("addon.arrange.size", json!({"width": 30, "height": 30}));
}

#[test]
fn swap_replays_two_rounded_squares_with_the_corners_it_ran_with() {
    replays_the_corner_shapes_it_ran_with("addon.arrange.swap", json!({"size": true}));
}

#[test]
fn replace_replays_with_the_corner_scaling_it_ran_with() {
    replays_the_corner_shapes_it_ran_with("addon.arrange.replace", json!({"fit": "bounds"}));
}

#[test]
fn match_size_reaches_a_size_that_pixel_alignment_then_snaps() {
    let mut s = session();
    let target = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[target]);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let source = rect(&mut s, 100.0, 0.0, 15.5, 15.5);
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "width"})).unwrap();
    let b = bounds(&s, target);
    assert!((b.width() - 15.5).abs() <= 1.0 && (b.height() - 15.5).abs() <= 1.0, "{b:?}");
}

#[test]
fn match_size_fits_a_transform_copy_once_the_target_is_turned() {
    for size in ["width", "both"] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let target = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        s.execute("effect.apply", &json!({"effect": "distort.transform", "item": null, "params": {"moveH": 10, "copies": 1}})).unwrap();
        let source = rect(&mut s, 100.0, 0.0, 30.0, 20.0);
        s.execute("object.rotate", &json!({"angle": 90})).unwrap();
        let wanted = s.transform_box(&[source]).unwrap();
        select(&mut s, &[target, source]);
        s.execute("select.key", &json!({"id": source.0})).unwrap();
        s.execute("addon.arrange.match", &json!({"size": size, "rotate": true, "scaleStrokes": false})).unwrap();
        let measured = s.transform_box(&[target]).unwrap();
        assert!((measured.angle - wanted.angle).abs() < 1e-6, "{size}: {measured:?}");
        assert!((measured.rect.width() - wanted.rect.width()).abs() < 1e-6, "{size}: {measured:?} {wanted:?}");
        if size == "both" {
            assert!((measured.rect.height() - wanted.rect.height()).abs() < 1e-6, "{size}: {measured:?} {wanted:?}");
        }
    }
}

#[test]
fn match_size_fits_a_turned_target_whose_copy_fills_the_height_before_the_turn() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let target = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "item": null, "params": {"moveV": 10, "copies": 1}})).unwrap();
    let source = rect(&mut s, 100.0, 0.0, 20.0, 5.0);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let wanted = s.transform_box(&[source]).unwrap();
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both", "rotate": true, "scaleStrokes": false})).unwrap();
    let measured = s.transform_box(&[target]).unwrap();
    assert!((measured.rect.width() - wanted.rect.width()).abs() < 1e-6, "{measured:?} {wanted:?}");
    assert!((measured.rect.height() - wanted.rect.height()).abs() < 1e-6, "{measured:?} {wanted:?}");
}

#[test]
fn match_size_keeps_the_center_of_a_turned_target_whose_copy_stays_on_the_page() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let target = rect(&mut s, 0.0, 0.0, 2000.0, 20.0);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "item": null, "params": {"moveH": 10, "copies": 1}})).unwrap();
    let center = s.transform_box(&[target]).unwrap().center();
    let source = rect(&mut s, 100.0, 100.0, 11.0, 20.0);
    s.execute("object.rotate", &json!({"angle": 180})).unwrap();
    let wanted = s.transform_box(&[source]).unwrap();
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both", "rotate": true, "scaleStrokes": false})).unwrap();
    let measured = s.transform_box(&[target]).unwrap();
    assert!((measured.rect.width() - wanted.rect.width()).abs() < 1e-6, "{measured:?} {wanted:?}");
    assert!((measured.rect.height() - wanted.rect.height()).abs() < 1e-6, "{measured:?} {wanted:?}");
    assert!((measured.center() - center).hypot() < 1e-6, "{measured:?} {center:?}");
}

#[test]
fn match_size_refuses_a_width_below_a_fixed_transform_copy() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let target = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "item": null, "params": {"moveH": 100000.05, "copies": 1}})).unwrap();
    let before = s.transform_box(&[target]).unwrap();
    assert!((before.rect.width() - 100020.05).abs() < 1e-6, "{before:?}");
    let source = rect(&mut s, 0.0, 100.0, 100000.0, 20.0);
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    let out = s.execute("addon.arrange.match", &json!({"size": "both", "scaleStrokes": false}));
    assert!(out.is_err(), "{out:?} {:?}", s.transform_box(&[target]));
}

#[test]
fn match_size_refuses_dimensions_a_fixed_rotated_copy_cannot_reach_together() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let target = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute(
        "effect.apply",
        &json!({"effect": "distort.transform", "item": null, "params": {"rotate": 90, "reference": 4, "moveH": 99990.05, "copies": 1}}),
    )
    .unwrap();
    let source = rect(&mut s, 0.0, 100.0, 100000.0, 20.0);
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    refuses(&mut s, "addon.arrange.match", &[json!({"size": "both", "scaleStrokes": false})]);
}

#[test]
fn match_size_takes_a_huge_object_down_to_a_point() {
    let mut s = session();
    let target = rect(&mut s, -10000.0, -10000.0, 20000.0, 20000.0);
    let source = rect(&mut s, 100.0, 0.0, 1.0, 1.0);
    select(&mut s, &[target, source]);
    s.execute("select.key", &json!({"id": source.0})).unwrap();
    s.execute("addon.arrange.match", &json!({"size": "both"})).unwrap();
    let b = bounds(&s, target);
    assert!((b.width() - 1.0).abs() < 1e-6 && (b.height() - 1.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn match_refuses_bad_params() {
    let mut s = session();
    let (a, _, _) = three(&mut s);
    refuses(
        &mut s,
        "addon.arrange.match",
        &[
            json!({}),
            json!({"size": "none"}),
            json!({"size": "area"}),
            json!({"size": 1}),
            json!({"rotate": 1}),
            json!({"stacking": "yes"}),
            json!({"size": "both", "reference": 9}),
            json!({"size": "both", "reference": 1.5}),
            json!({"size": "both", "source": "left"}),
            json!({"size": "both", "scaleStrokes": "no"}),
            json!({"size": "both", "patterns": 0}),
        ],
    );
    let e = s.execute("addon.arrange.match", &json!({"source": "key", "rotate": true})).unwrap_err().to_string();
    assert!(e.contains("no key object"), "{e}");
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.match"), "one object selected");
}

#[test]
fn bad_params_are_refused() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    let b = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    select(&mut s, &[a, b]);
    refuses(
        &mut s,
        "addon.arrange.grid",
        &[
            json!({"layout": "spiral"}),
            json!({"columns": 0}),
            json!({"columns": 1.5}),
            json!({"columns": 1e12}),
            json!({"gapX": 1e308}),
            json!({"gapY": "10"}),
            json!({"centerOnArtboard": "yes"}),
        ],
    );
    refuses(&mut s, "addon.arrange.swap", &[json!({"size": 1}), json!({"scaleStrokes": "no"})]);
    refuses(&mut s, "addon.arrange.replace", &[json!({"fit": "stretch"}), json!({"keep": 0})]);
    refuses(
        &mut s,
        "addon.arrange.size",
        &[
            json!({}),
            json!({"width": 0}),
            json!({"height": -5}),
            json!({"width": 1e308}),
            json!({"width": "10"}),
            json!({"width": 10, "reference": 9}),
            json!({"width": 10, "proportional": "yes"}),
        ],
    );
}

#[test]
fn off_without_a_selection() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    s.execute("select.none", &json!({})).unwrap();
    for c in [
        "addon.arrange.grid",
        "addon.arrange.swap",
        "addon.arrange.replace",
        "addon.arrange.size",
        "addon.arrange.match",
        "addon.arrange.groupOverlapping",
        "addon.arrange.groupRows",
        "addon.arrange.randomizeOpacity",
        "addon.arrange.sort",
    ] {
        assert!(!enabled(&s, c), "{c}");
    }
    assert!(!enabled(&Session::new(), "addon.arrange.swap"));
}

fn ids_of(v: &Value) -> Vec<NodeId> {
    v.as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect()
}

fn children(s: &Session, id: NodeId) -> Vec<NodeId> {
    s.doc().unwrap().doc.node(id).unwrap().children().unwrap().iter().map(|n| n.id).collect()
}

#[test]
fn group_overlapping_groups_chains_and_leaves_loners() {
    let mut s = session();
    // a–b–c a chain (c only touches b), d alone, e over f.
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let d = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 15.0, 15.0, 20.0, 20.0);
    let e = rect(&mut s, 100.0, 100.0, 30.0, 30.0);
    let c = rect(&mut s, 35.0, 0.0, 10.0, 20.0);
    let f = rect(&mut s, 110.0, 110.0, 5.0, 5.0);
    select(&mut s, &[a, b, c, d, e, f]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupOverlapping", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!(r["grouped"], json!(5));
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 2);
    assert_eq!(children(&s, groups[0]), [a, b, c], "members keep their stacking order");
    assert_eq!(children(&s, groups[1]), [e, f]);
    // Each group where its frontmost member was: a d [abc] [ef] → d, group(abc) above it, then (ef).
    let layer: Vec<NodeId> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(layer, [d, groups[0], groups[1]]);
    let sel = &s.doc().unwrap().selection.objects;
    assert!(sel.contains(&groups[0]) && sel.contains(&groups[1]) && sel.contains(&d) && sel.len() == 3, "{sel:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 6);
}

#[test]
fn group_overlapping_keeps_layers_apart_and_measures_visual_bounds() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let gap = rect(&mut s, 22.0, 0.0, 20.0, 20.0);
    s.execute("layer.new", &json!({})).unwrap();
    let other = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    select(&mut s, &[a, gap, other]);
    // 2 pt apart: nothing overlaps within a layer, and a and `other` are in different layers.
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupOverlapping", &json!({})).unwrap();
    assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n), "no groups, no step");
    // A 4 pt stroke reaches 2 pt out: the two in the first layer now touch.
    select(&mut s, &[a, gap]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    select(&mut s, &[a, gap, other]);
    let r = s.execute("addon.arrange.groupOverlapping", &json!({})).unwrap();
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 1);
    assert_eq!(children(&s, groups[0]), [a, gap]);
    let doc = &s.doc().unwrap().doc;
    assert_ne!(doc.layer_of(other), doc.layer_of(a), "left in its own layer");
}

#[test]
fn group_rows_groups_each_row_and_leaves_loners() {
    let mut s = session();
    // Row one: a and b (y 0 to 12). c only touches it (from y 12), alone in its row. Row two: d and e.
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let d = rect(&mut s, 0.0, 40.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 2.0, 10.0, 10.0);
    let c = rect(&mut s, 40.0, 12.0, 10.0, 10.0);
    let e = rect(&mut s, 20.0, 45.0, 10.0, 10.0);
    select(&mut s, &[a, b, c, d, e]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!(r["grouped"], json!(4));
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 2);
    assert_eq!(children(&s, groups[0]), [a, b], "the top row first, its members in stacking order");
    assert_eq!(children(&s, groups[1]), [d, e]);
    // Each group where its frontmost member was: a d b c e → group(ab) at b, c, group(de) at e.
    assert_eq!(layer_children(&s), [groups[0], c, groups[1]]);
    let sel = &s.doc().unwrap().selection.objects;
    assert!(sel.contains(&groups[0]) && sel.contains(&groups[1]) && sel.contains(&c) && sel.len() == 3, "{sel:?}");
    assert_eq!(s.doc().unwrap().history.undo.last().map(|step| step.label.as_str()), Some("Group by Row"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layer_children(&s), [a, d, b, c, e]);
}

#[test]
fn group_rows_makes_columns_and_joins_rows_an_object_spans() {
    let mut s = session();
    // Columns: a and b share x 0 to 15, c stands apart.
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 5.0, 50.0, 10.0, 10.0);
    let c = rect(&mut s, 30.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a, b, c]);
    let r = s.execute("addon.arrange.groupRows", &json!({"direction": "column"})).unwrap();
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 1);
    assert_eq!(children(&s, groups[0]), [a, b]);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|step| step.label.as_str()), Some("Group by Column"));
    // By row, p and q lie in two rows until r, reaching from one to the other, joins them.
    let mut s = session();
    let p = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let q = rect(&mut s, 50.0, 20.0, 10.0, 10.0);
    select(&mut s, &[p, q]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupRows", &json!({"direction": "row"})).unwrap();
    assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n), "two rows of one: no groups, no step");
    let bridge = rect(&mut s, 100.0, 5.0, 10.0, 20.0);
    select(&mut s, &[p, q, bridge]);
    let r = s.execute("addon.arrange.groupRows", &json!({"direction": "row"})).unwrap();
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 1);
    assert_eq!(children(&s, groups[0]), [p, q, bridge]);
}

/// The row of a brushed line holds the art that its brush draws and the shadows in that art. A square
/// 40 points below the line joins it when the dots of the brush have shadows that far down.
#[test]
fn group_rows_counts_the_shadows_in_brush_art() {
    for (shadowed, grouped) in [(false, 0), (true, 2)] {
        let mut s = session();
        let dot = rect(&mut s, 0.0, 250.0, 10.0, 10.0);
        if shadowed {
            let params = json!({"x": 0, "y": 50, "blur": 0});
            s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": params, "ids": [dot.0]})).unwrap();
        }
        select(&mut s, &[dot]);
        // Another name than those of the brushes of a new document.
        let brush = s.execute("brush.new", &json!({"type": "scatter", "name": "Shaded squares"})).unwrap();
        assert_eq!(brush["name"], "Shaded squares");
        let line = NodeId(s.execute("path.create", &json!({"d": "M100 100 L200 100"})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[line]);
        s.execute("brush.apply", &json!({"name": "Shaded squares"})).unwrap();
        let square = rect(&mut s, 250.0, 140.0, 20.0, 20.0);
        select(&mut s, &[line, square]);
        let r = s.execute("addon.arrange.groupRows", &json!({"direction": "row"})).unwrap();
        assert_eq!(r["grouped"], json!(grouped), "shadowed {shadowed}");
    }
}

#[test]
fn group_rows_keeps_layers_and_artboards_apart_and_measures_visual_bounds() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 200, "height": 300})).unwrap();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    // Touching a's bottom edge: a row of its own until strokes reach over the edge.
    let below = rect(&mut s, 50.0, 20.0, 20.0, 20.0);
    let far = rect(&mut s, 550.0, 0.0, 20.0, 20.0);
    s.execute("layer.new", &json!({})).unwrap();
    let other = rect(&mut s, 100.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, below, far, other]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n), "another artboard, another layer, a touching edge: no groups");
    select(&mut s, &[a, below]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    select(&mut s, &[a, below, far, other]);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 1);
    assert_eq!(children(&s, groups[0]), [a, below], "the strokes overlap");
    let doc = &s.doc().unwrap().doc;
    assert_ne!(doc.parent_of(far), Some(groups[0]), "left on its own artboard");
    assert_ne!(doc.layer_of(other), doc.layer_of(a), "left in its own layer");
}

#[test]
fn group_rows_measures_clipping_groups_by_their_mask() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    // A 200 tall object clipped to a 30 tall mask at y 100.
    let clipped = rect(&mut s, 50.0, 0.0, 10.0, 200.0);
    let mask = rect(&mut s, 40.0, 100.0, 30.0, 30.0);
    select(&mut s, &[clipped, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    let b = rect(&mut s, 100.0, 110.0, 10.0, 10.0);
    select(&mut s, &[a, group, b]);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 1);
    assert_eq!(children(&s, groups[0]), [group, b], "the mask's row, not the clipped art's");
}

#[test]
fn group_rows_keeps_clipping_masks_first_in_groups_and_layers() {
    for clipping_layer in [false, true] {
        let mut s = session();
        let mask = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
        select(&mut s, &[mask, a, b]);
        let parent = if clipping_layer {
            s.doc().unwrap().doc.layers[0].id
        } else {
            s.execute("object.group", &json!({})).unwrap();
            s.doc().unwrap().selection.objects[0]
        };
        s.edit("Set clipping", |d, _| {
            d.node_mut(parent).unwrap().set_clips(true);
            Ok(())
        })
        .unwrap();
        select(&mut s, &[mask, a]);
        let n = steps(&s);
        let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
        assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n));
        assert_eq!(children(&s, parent), [mask, a, b]);
        select(&mut s, &[mask, a, b]);
        let before = s.doc().unwrap().doc.clone();
        let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
        let groups = ids_of(&r["groups"]);
        assert_eq!(r["grouped"], json!(2));
        assert_eq!(children(&s, parent), [mask, groups[0]]);
        assert_eq!(children(&s, groups[0]), [a, b]);
        assert!(s.doc().unwrap().selection.objects.contains(&mask));
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(*s.doc().unwrap().doc == *before);
    }
}

#[test]
fn group_rows_leaves_selected_layers_and_sublayers_in_place() {
    for sublayers in [false, true] {
        let mut s = session();
        let parent = s.doc().unwrap().doc.layers[0].id;
        let mut layers = vec![];
        for _ in 0..2 {
            let command = if sublayers { "layer.newSublayer" } else { "layer.new" };
            let params = if sublayers { json!({"parent": parent.0}) } else { json!({"top": true}) };
            let layer = NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap());
            rect(&mut s, 10.0, 10.0, 20.0, 20.0);
            layers.push(layer);
        }
        s.execute("layer.setCurrent", &json!({"id": parent.0})).unwrap();
        let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let b = rect(&mut s, 15.0, 15.0, 20.0, 20.0);
        for direction in ["row", "column"] {
            select(&mut s, &layers);
            let before = s.doc().unwrap().doc.clone();
            let n = steps(&s);
            let r = s.execute("addon.arrange.groupRows", &json!({"direction": direction})).unwrap();
            assert_eq!(r["grouped"], json!(0), "layers must not become ordinary group members");
            assert_eq!(steps(&s), n);
            assert!(*s.doc().unwrap().doc == *before);
            select(&mut s, &[layers[0], layers[1], a, b]);
            let r = s.execute("addon.arrange.groupRows", &json!({"direction": direction})).unwrap();
            assert_eq!(r["grouped"], json!(2));
            let groups = ids_of(&r["groups"]);
            assert_eq!(children(&s, groups[0]), [a, b]);
            for layer in &layers {
                assert_eq!(s.doc().unwrap().doc.parent_of(*layer), sublayers.then_some(parent));
                assert!(s.doc().unwrap().selection.objects.contains(layer));
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(*s.doc().unwrap().doc == *before);
        }
    }
}

#[test]
fn group_rows_refuses_objects_without_a_parent() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 15.0, 15.0, 20.0, 20.0);
    s.edit("Set root objects", |d, _| {
        for id in [a, b] {
            let node = d.remove(id)?;
            d.layers.push(node);
        }
        Ok(())
    })
    .unwrap();
    select(&mut s, &[a, b]);
    refuses(&mut s, "addon.arrange.groupRows", &[json!({"direction": "row"}), json!({"direction": "column"})]);
}

fn refuse_row_parts_and_group_whole(s: &mut Session, group: NodeId, parts: &[Vec<NodeId>]) {
    let center = bounds(s, group).center();
    let a = rect(s, center.x - 10.0, center.y - 10.0, 20.0, 20.0);
    let b = rect(s, center.x - 5.0, center.y - 5.0, 20.0, 20.0);
    let members = children(s, group);
    for direction in ["row", "column"] {
        for selected in parts {
            select(s, selected);
            let selection = s.doc().unwrap().selection.clone();
            refuses(s, "addon.arrange.groupRows", &[json!({"direction": direction})]);
            assert_eq!(s.doc().unwrap().selection, selection);
            let mut mixed = selected.clone();
            mixed.extend([a, b]);
            select(s, &mixed);
            refuses(s, "addon.arrange.groupRows", &[json!({"direction": direction})]);
            assert_eq!(children(s, group), members);
        }
        select(s, &[group, a, b]);
        let before = s.doc().unwrap().doc.clone();
        let n = steps(s);
        let r = s.execute("addon.arrange.groupRows", &json!({"direction": direction})).unwrap();
        assert_eq!(r["grouped"], json!(3));
        let groups = ids_of(&r["groups"]);
        assert_eq!(children(s, groups[0]), [group, a, b]);
        assert_eq!(children(s, group), members);
        assert_eq!(steps(s), n + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(*s.doc().unwrap().doc == *before);
    }
}

#[test]
fn group_rows_refuses_objects_on_path_children_but_groups_the_whole_group() {
    let mut s = session();
    let path = rect(&mut s, 20.0, 20.0, 100.0, 100.0);
    let member = rect(&mut s, 30.0, 30.0, 20.0, 20.0);
    let group = NodeId(s.execute("object.objectsOnPath.attach", &json!({"path": path.0, "ids": [member.0]})).unwrap()["id"].as_u64().unwrap());
    refuse_row_parts_and_group_whole(&mut s, group, &[vec![path, member]]);
    assert!(s.doc().unwrap().doc.node(group).unwrap().extras().objects_on_path.is_some());
}

#[test]
fn group_rows_refuses_live_paint_faces_and_edges_but_groups_the_whole_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    select(&mut s, &[a, b]);
    let group = NodeId(s.execute("livePaint.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let node = s.doc().unwrap().doc.node(group).unwrap();
    let faces: Vec<_> = vectorcraft_tools::builder::faces(node).iter().map(|n| n.id).collect();
    let edges: Vec<_> = vectorcraft_tools::builder::edges(node).iter().map(|n| n.id).collect();
    assert!(faces.len() >= 2);
    assert!(edges.len() >= 2);
    refuse_row_parts_and_group_whole(&mut s, group, &[faces.clone(), edges.clone()]);
    let node = s.doc().unwrap().doc.node(group).unwrap();
    assert_eq!(vectorcraft_tools::builder::faces(node).iter().map(|n| n.id).collect::<Vec<_>>(), faces);
    assert_eq!(vectorcraft_tools::builder::edges(node).iter().map(|n| n.id).collect::<Vec<_>>(), edges);
}

#[test]
fn group_rows_refuses_live_graph_descendants_but_groups_the_whole_graph() {
    let mut s = session();
    let params = json!({"type": "column", "x": 20, "y": 20, "width": 200, "height": 200, "csv": ",Series\nA,3\nB,5"});
    let graph = NodeId(s.execute("graph.create", &params).unwrap()["id"].as_u64().unwrap());
    let node = s.doc().unwrap().doc.node(graph).unwrap();
    let series = node.children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    let marks: Vec<_> = series.children().unwrap().iter().take(2).map(|n| n.id).collect();
    assert_eq!(marks.len(), 2);
    let direct = children(&s, graph);
    refuse_row_parts_and_group_whole(&mut s, graph, &[marks, direct]);
    assert!(s.doc().unwrap().doc.node(graph).unwrap().extras().graph.is_some());
}

#[test]
fn group_rows_refuses_explicitly_selected_live_blend_keys() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 30.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("object.blend.make", &json!({})).unwrap();
    let blend = s.doc().unwrap().selection.objects[0];
    let c = rect(&mut s, 60.0, 0.0, 20.0, 20.0);
    let d = rect(&mut s, 90.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    refuses(&mut s, "addon.arrange.groupRows", &[json!({})]);
    select(&mut s, &[a, b, c, d]);
    refuses(&mut s, "addon.arrange.groupRows", &[json!({})]);
    assert_eq!(children(&s, blend), [a, b]);
}

#[test]
fn group_rows_refuses_explicitly_selected_shaper_children() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    select(&mut s, &[a, b]);
    let shaper = NodeId(s.execute("shaper.scribble", &json!({"points": [[25, 25], [125, 25]]})).unwrap()["id"].as_u64().unwrap());
    let members = children(&s, shaper);
    assert!(members.len() >= 2);
    let sources = members[0];
    let face = s
        .doc()
        .unwrap()
        .doc
        .node(shaper)
        .unwrap()
        .children()
        .unwrap()
        .iter()
        .find(|n| n.name.as_deref().is_some_and(|name| name.starts_with(vectorcraft_doc::shaper::FILL_PREFIX)))
        .unwrap()
        .id;
    let c = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    let d = rect(&mut s, 230.0, 0.0, 20.0, 20.0);
    for direction in ["row", "column"] {
        select(&mut s, &[sources, face]);
        refuses(&mut s, "addon.arrange.groupRows", &[json!({"direction": direction})]);
        select(&mut s, &[sources, face, c, d]);
        refuses(&mut s, "addon.arrange.groupRows", &[json!({"direction": direction})]);
        assert_eq!(children(&s, shaper), members);
    }
}

#[test]
fn group_rows_refuses_explicitly_selected_live_compound_shape_operands() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
    let b = rect(&mut s, 10.0, 0.0, 30.0, 30.0);
    select(&mut s, &[a, b]);
    s.execute("object.compoundShape.make", &json!({"mode": "subtract"})).unwrap();
    let shape = s.doc().unwrap().selection.objects[0];
    let c = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    let d = rect(&mut s, 230.0, 0.0, 20.0, 20.0);
    for direction in ["row", "column"] {
        select(&mut s, &[a, b]);
        refuses(&mut s, "addon.arrange.groupRows", &[json!({"direction": direction})]);
        select(&mut s, &[a, b, c, d]);
        refuses(&mut s, "addon.arrange.groupRows", &[json!({"direction": direction})]);
        assert_eq!(children(&s, shape), [a, b]);
    }
}

#[test]
fn group_rows_skips_explicitly_selected_locked_and_hidden_objects() {
    for command in ["object.lock", "object.hide"] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let b = rect(&mut s, 30.0, 0.0, 20.0, 20.0);
        let c = rect(&mut s, 60.0, 0.0, 20.0, 20.0);
        select(&mut s, &[b]);
        s.execute(command, &json!({})).unwrap();
        select(&mut s, &[a, b, c]);
        assert!(s.doc().unwrap().selection.objects.contains(&b));
        let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
        let groups = ids_of(&r["groups"]);
        assert_eq!(r["grouped"], json!(2));
        assert_eq!(children(&s, groups[0]), [a, c]);
        assert_eq!(s.doc().unwrap().doc.parent_of(b), Some(s.doc().unwrap().doc.layers[0].id));
    }
}

#[test]
fn group_rows_leaves_objects_outside_all_artboards_ungrouped() {
    for direction in ["row", "column"] {
        let mut s = session();
        let a = rect(&mut s, 500.0, 500.0, 20.0, 20.0);
        let b = rect(&mut s, 505.0, 505.0, 20.0, 20.0);
        select(&mut s, &[a, b]);
        let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
        let r = s.execute("addon.arrange.groupRows", &json!({"direction": direction})).unwrap();
        assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n));
        assert!(*s.doc().unwrap().doc == *before);
        let c = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let d = rect(&mut s, 5.0, 5.0, 20.0, 20.0);
        select(&mut s, &[a, b, c, d]);
        let r = s.execute("addon.arrange.groupRows", &json!({"direction": direction})).unwrap();
        let groups = ids_of(&r["groups"]);
        assert_eq!(r["grouped"], json!(2));
        assert_eq!(children(&s, groups[0]), [c, d]);
        assert_eq!(layer_children(&s), [a, b, groups[0]]);
        let sel = &s.doc().unwrap().selection.objects;
        assert!(sel.contains(&a) && sel.contains(&b));
    }
}

#[test]
fn group_rows_is_off_with_one_object_skips_locked_ones_and_refuses_bad_params() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.groupRows"));
    let b = rect(&mut s, 30.0, 0.0, 20.0, 20.0);
    let c = rect(&mut s, 60.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b, c]);
    assert!(enabled(&s, "addon.arrange.groupRows"));
    refuses(
        &mut s,
        "addon.arrange.groupRows",
        &[json!({"direction": "diagonal"}), json!({"direction": 3}), json!({"direction": true}), json!({"direction": null})],
    );
    select(&mut s, &[b]);
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    let groups = ids_of(&r["groups"]);
    assert_eq!(groups.len(), 1);
    assert_eq!(children(&s, groups[0]), [a, c], "the locked object stays out");
    assert_eq!(s.doc().unwrap().doc.parent_of(b), Some(s.doc().unwrap().doc.layers[0].id));
}

#[test]
fn group_rows_refuses_non_object_params_without_an_edit() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 30.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    let selection = s.doc().unwrap().selection.objects.clone();
    refuses(&mut s, "addon.arrange.groupRows", &[json!([]), json!(["row"]), json!("row"), json!(true), json!(3)]);
    assert_eq!(s.doc().unwrap().selection.objects, selection);
}

#[test]
fn group_rows_reads_the_symbol_index_once_for_all_members() {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Symbol};

    let mut d = Document::new(400.0, 300.0);
    for i in 0..200 {
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        d.symbols.push(Symbol { dynamic: false, name: format!("Mark {i}"), art: Arc::new(art) });
    }
    let layer = d.layers[0].id;
    let ids: Vec<_> = (0..8)
        .map(|i| {
            let xf = Affine::translate((0.0, f64::from(i) * 20.0));
            let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("Mark {i}"), xf });
            d.insert(Some(layer), usize::MAX, n).unwrap()
        })
        .collect();
    let symbol_count = d.symbols.len();
    let mut s = Session::new();
    s.add_document(d, None);
    select(&mut s, &ids);
    let n = steps(&s);
    let before = vectorcraft_doc::symbols_read();
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    let read = vectorcraft_doc::symbols_read() - before;
    assert!(read <= symbol_count, "{read} symbols read, {symbol_count} in the document");
    assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n));
    assert_eq!(layer_children(&s), ids);
}

fn opacity(s: &Session, id: NodeId) -> f32 {
    s.doc().unwrap().doc.node(id).unwrap().opacity
}

#[test]
fn randomize_opacity_gives_each_object_its_own_opacity_within_the_range() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..20).map(|i| rect(&mut s, i as f64 * 10.0, 0.0, 5.0, 5.0)).collect();
    select(&mut s, &ids);
    let n = steps(&s);
    let r = s.execute("addon.arrange.randomizeOpacity", &json!({"min": 30, "max": 60, "seed": 7})).unwrap();
    assert_eq!(r["count"], json!(20));
    assert_eq!(steps(&s), n + 1, "one undo step");
    let first: Vec<f32> = ids.iter().map(|id| opacity(&s, *id)).collect();
    assert!(first.iter().all(|o| (0.3..=0.6).contains(o)), "{first:?}");
    assert!(first.windows(2).any(|w| w[0] != w[1]), "each its own: {first:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(ids.iter().all(|id| opacity(&s, *id) == 1.0), "undone");
    // The same seed repeats them; another seed doesn't.
    s.execute("addon.arrange.randomizeOpacity", &json!({"min": 30, "max": 60, "seed": 7})).unwrap();
    assert_eq!(ids.iter().map(|id| opacity(&s, *id)).collect::<Vec<_>>(), first);
    s.execute("addon.arrange.randomizeOpacity", &json!({"min": 30, "max": 60, "seed": 8})).unwrap();
    assert_ne!(ids.iter().map(|id| opacity(&s, *id)).collect::<Vec<_>>(), first);
    // Defaults 30 to 100; min = max gives every object that opacity.
    s.execute("addon.arrange.randomizeOpacity", &json!({})).unwrap();
    assert!(ids.iter().all(|id| (0.3..=1.0).contains(&opacity(&s, *id))));
    s.execute("addon.arrange.randomizeOpacity", &json!({"min": 45, "max": 45})).unwrap();
    assert!(ids.iter().all(|id| opacity(&s, *id) == 0.45));
}

#[test]
fn randomize_opacity_takes_ids_and_leaves_the_rest() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    let b = rect(&mut s, 10.0, 0.0, 5.0, 5.0);
    select(&mut s, &[a, b]);
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let c = rect(&mut s, 20.0, 0.0, 5.0, 5.0);
    s.execute("select.none", &json!({})).unwrap();
    assert!(!enabled(&s, "addon.arrange.randomizeOpacity"));
    s.execute("addon.arrange.randomizeOpacity", &json!({"ids": [c.0], "min": 10, "max": 10})).unwrap();
    assert_eq!((opacity(&s, a), opacity(&s, b), opacity(&s, c)), (1.0, 1.0, 0.1));
    // A group takes one opacity of its own; the objects inside keep theirs.
    select(&mut s, &[g]);
    s.execute("addon.arrange.randomizeOpacity", &json!({"min": 20, "max": 20})).unwrap();
    assert_eq!((opacity(&s, g), opacity(&s, a), opacity(&s, b)), (0.2, 1.0, 1.0));
}

#[test]
fn randomize_opacity_records_no_undo_step_when_no_opacity_changes() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    let b = rect(&mut s, 10.0, 0.0, 5.0, 5.0);
    select(&mut s, &[a, b]);
    let n = steps(&s);
    // Every object already has the one opacity the range allows.
    let r = s.execute("addon.arrange.randomizeOpacity", &json!({"min": 100, "max": 100})).unwrap();
    assert_eq!(r["count"], json!(2));
    assert_eq!(steps(&s), n);
    assert_eq!((opacity(&s, a), opacity(&s, b)), (1.0, 1.0));
    s.execute("addon.arrange.randomizeOpacity", &json!({"min": 40, "max": 40})).unwrap();
    assert_eq!(steps(&s), n + 1);
    s.execute("addon.arrange.randomizeOpacity", &json!({"min": 40, "max": 40})).unwrap();
    assert_eq!(steps(&s), n + 1, "the same opacities again");
    assert_eq!((opacity(&s, a), opacity(&s, b)), (0.4, 0.4));
}

#[test]
fn randomize_opacity_refuses_bad_params() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    select(&mut s, &[a]);
    refuses(
        &mut s,
        "addon.arrange.randomizeOpacity",
        &[
            json!({"min": -1}),
            json!({"max": 101}),
            json!({"min": 80, "max": 20}),
            json!({"min": 1e308}),
            json!({"max": "50"}),
            json!({"seed": -1}),
            json!({"seed": 1.5}),
            json!({"seed": "x"}),
            json!({"ids": [999_999]}),
            json!({"ids": "x"}),
        ],
    );
    let e = s.execute("addon.arrange.randomizeOpacity", &json!({"min": 80, "max": 20})).unwrap_err().to_string();
    assert!(e.contains("`min` is greater than `max`"), "{e}");
}

fn layer_order(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

/// Three squares: `a` 30 wide at x 0, `b` 10 wide at x 100, `c` 20 wide at x 200, all selected.
fn squares(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let a = rect(s, 0.0, 0.0, 30.0, 30.0);
    let b = rect(s, 100.0, 0.0, 10.0, 10.0);
    let c = rect(s, 200.0, 0.0, 20.0, 20.0);
    select(s, &[a, b, c]);
    (a, b, c)
}

#[test]
fn sort_by_area_lines_objects_up_along_x() {
    let mut s = session();
    let (a, b, c) = squares(&mut s);
    let n = steps(&s);
    let r = s.execute("addon.arrange.sort", &json!({"by": "area", "apply": "x"})).unwrap();
    assert_eq!(r["count"], json!(3));
    assert_eq!(steps(&s), n + 1, "one undo step");
    // Smallest first: b, c, a take the left edges 0, 100, 200; y stays.
    assert!(near(bounds(&s, b), (0.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (100.0, 0.0, 20.0, 20.0)), "{:?}", bounds(&s, c));
    assert!(near(bounds(&s, a), (200.0, 0.0, 30.0, 30.0)), "{:?}", bounds(&s, a));
    // Large to small: a, c, b.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.arrange.sort", &json!({"by": "area", "apply": "x", "order": "descending"})).unwrap();
    assert_eq!((bounds(&s, a).x0, bounds(&s, c).x0, bounds(&s, b).x0), (0.0, 100.0, 200.0));
    // Already in order: no step.
    let n = steps(&s);
    s.execute("addon.arrange.sort", &json!({"by": "area", "apply": "x", "order": "descending"})).unwrap();
    assert_eq!(steps(&s), n);
}

#[test]
fn sort_distributes_values_evenly() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 10.0, 50.0, 10.0, 50.0);
    let c = rect(&mut s, 200.0, 0.0, 10.0, 20.0);
    select(&mut s, &[a, b, c]);
    // Left edges 0, 10, 200 step evenly: 0, 100, 200.
    s.execute("addon.arrange.sort", &json!({"by": "x", "apply": "x", "distribute": true})).unwrap();
    assert_eq!((bounds(&s, a).x0, bounds(&s, b).x0, bounds(&s, c).x0), (0.0, 100.0, 200.0));
    // Heights that step evenly with x (10 to 50), each about its centre.
    s.execute("addon.arrange.sort", &json!({"by": "x", "apply": "height", "distribute": true})).unwrap();
    assert!(near(bounds(&s, a), (0.0, 0.0, 10.0, 10.0)), "{:?}", bounds(&s, a));
    assert!(near(bounds(&s, b), (100.0, 60.0, 10.0, 30.0)), "{:?}", bounds(&s, b));
    assert!(near(bounds(&s, c), (200.0, -15.0, 10.0, 50.0)), "{:?}", bounds(&s, c));
}

#[test]
fn sort_restacks_within_each_layer() {
    let mut s = session();
    let (a, b, c) = squares(&mut s);
    // Largest at the back.
    s.execute("addon.arrange.sort", &json!({"by": "area", "apply": "stacking", "order": "descending"})).unwrap();
    assert_eq!(layer_order(&s), [a, c, b]);
    s.execute("addon.arrange.sort", &json!({})).unwrap();
    assert_eq!(layer_order(&s), [b, c, a], "by area, small to large, into the stacking order by default");
    // An object in another layer keeps its layer; the others trade places among themselves.
    s.execute("layer.new", &json!({})).unwrap();
    let big = rect(&mut s, 0.0, 100.0, 50.0, 50.0);
    select(&mut s, &[a, b, c, big]);
    s.execute("addon.arrange.sort", &json!({"order": "descending"})).unwrap();
    assert_eq!(layer_order(&s), [a, c, b]);
    let doc = &s.doc().unwrap().doc;
    assert_ne!(doc.layer_of(big), doc.layer_of(a), "left in its own layer");
}

#[test]
fn sort_by_stacking_and_opacity() {
    let mut s = session();
    let (a, b, c) = squares(&mut s);
    // Back to front a, b, c; reversed: c, b, a take the left edges 0, 100, 200.
    s.execute("addon.arrange.sort", &json!({"by": "stacking", "apply": "x", "order": "descending"})).unwrap();
    assert_eq!((bounds(&s, c).x0, bounds(&s, b).x0, bounds(&s, a).x0), (0.0, 100.0, 200.0));
    for (id, o) in [(a, 20), (b, 80), (c, 50)] {
        s.execute("object.setProps", &json!({"ids": [id.0], "opacity": o})).unwrap();
    }
    select(&mut s, &[a, b, c]);
    let opacity = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().opacity;
    // By x, large to small: a (x 200) gets the least opacity, then b, then c.
    s.execute("addon.arrange.sort", &json!({"by": "x", "apply": "opacity", "order": "descending"})).unwrap();
    assert_eq!((opacity(&s, a), opacity(&s, b), opacity(&s, c)), (0.2, 0.5, 0.8));
    // By opacity into the stacking order, large to small: the most opaque at the back.
    s.execute("addon.arrange.sort", &json!({"by": "opacity", "order": "descending"})).unwrap();
    assert_eq!(layer_order(&s), [c, b, a]);
}

#[test]
fn sort_by_area_into_areas_scales_in_proportion() {
    let mut s = session();
    let (a, b, c) = squares(&mut s);
    // Areas 900, 100, 400 by x: a (x 0) 100, b 500, c 900.
    s.execute("addon.arrange.sort", &json!({"by": "x", "apply": "area", "distribute": true})).unwrap();
    let side = |s: &Session, id| bounds(s, id).width();
    assert!((side(&s, a) - 10.0).abs() < 1e-6 && (side(&s, b) - 500f64.sqrt()).abs() < 1e-6 && (side(&s, c) - 30.0).abs() < 1e-6);
    assert!((bounds(&s, b).height() - 500f64.sqrt()).abs() < 1e-6, "in proportion");
}

#[test]
fn sort_in_random_order_repeats_with_a_seed() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..12).map(|i| rect(&mut s, i as f64 * 10.0, 0.0, 5.0, 5.0)).collect();
    select(&mut s, &ids);
    s.execute("addon.arrange.sort", &json!({"order": "random", "seed": 5})).unwrap();
    let first = layer_order(&s);
    assert_ne!(first, ids, "shuffled");
    let mut sorted = first.clone();
    sorted.sort_by_key(|i| i.0);
    assert_eq!(sorted, ids, "the same objects");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layer_order(&s), ids);
    s.execute("addon.arrange.sort", &json!({"order": "random", "seed": 5})).unwrap();
    assert_eq!(layer_order(&s), first, "the same seed, the same order");
}

#[test]
fn sort_takes_ids_and_refuses_bad_params() {
    let mut s = session();
    let (a, b, c) = squares(&mut s);
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.sort"));
    s.execute("addon.arrange.sort", &json!({"ids": [b.0, a.0], "apply": "x"})).unwrap();
    assert_eq!((bounds(&s, b).x0, bounds(&s, a).x0, bounds(&s, c).x0), (0.0, 100.0, 200.0), "c is left alone");
    select(&mut s, &[a, b, c]);
    refuses(
        &mut s,
        "addon.arrange.sort",
        &[
            json!({"by": "color"}),
            json!({"apply": 3}),
            json!({"order": "up"}),
            json!({"distribute": "yes"}),
            json!({"seed": -1}),
            json!({"seed": 0.5}),
            json!({"scaleStrokes": 1}),
            json!({"ids": "x"}),
            json!({"ids": [999_999]}),
        ],
    );
}
