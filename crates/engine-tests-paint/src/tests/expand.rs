//! Object → Expand Appearance: fills and strokes as objects, baked geometry effects, raster
//! effects as images, brushes as art, and the enable rule.

use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine_test_support::expand::{RANDOM_CASES, random_transforms};

use crate::tests_menucmds::{place_undecodable_png, warns_undecoded};
use crate::*;

include!("../../../engine/src/tests/support/expand.rs");

fn render(s: &Session) -> vectorcraft_render::Rendered {
    let doc = s.doc().unwrap().doc.clone();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&doc, 200, 200, craft_geom::Affine::IDENTITY, &opts)
}

/// Pixels (of 200×200) whose colour differs by more than `tol` in any channel.
fn differing(a: &vectorcraft_render::Rendered, b: &vectorcraft_render::Rendered, tol: u8) -> usize {
    a.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > tol))
        .count()
}

fn expandable(s: &Session) -> bool {
    s.commands().iter().find(|c| c.id == "effect.expandAppearance").unwrap().enabled
}

#[test]
fn symbol_instance_tint_survives_expanding_an_object_effect() {
    let mut s = session();
    square(&mut s);
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Tinted Square"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let fill = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": fill, "color": "#00ff00", "opacity": 50}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "path.offsetPath", "params": {"offset": 6}}));
    assert!(matches!(node(&s, id).kind, NodeKind::SymbolInstance { .. }));
    let before = render(&s);
    assert_ne!(before.pixel(100, 100), [255, 255, 255, 255], "the symbol is visible");
    assert_ne!(before.pixel(100, 100), [255, 0, 0, 255], "the instance fill tints the red symbol art");
    assert!(expandable(&s));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    n.walk(&mut |part| assert!(part.appearance.effects.is_empty()));
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "expanding changed {} pixels", differing(&before, &after, 8));
}

/// Two expanded instances of one symbol share no object with each other or with the symbol, in their
/// opacity masks either.
#[test]
fn expanded_instances_of_one_symbol_have_objects_of_their_own() {
    let mut s = session();
    let square = square(&mut s);
    s.edit("Mask", |d, _| {
        let art = Node { id: d.alloc_id(), ..d.node(square).unwrap().clone() };
        d.node_mut(square).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    let first = run(&mut s, "symbol.new", json!({"name": "Masked"}))["id"].as_u64().unwrap();
    let second = run(&mut s, "symbol.place", json!({"name": "Masked", "x": 120, "y": 120}))["id"].as_u64().unwrap();
    let placed = [first, second];
    run(&mut s, "effect.apply", json!({"ids": placed, "effect": "distort.transform", "params": {"moveH": 10}}));
    run(&mut s, "select.set", json!({"ids": placed}));
    let listed = run(&mut s, "effect.expandAppearance", json!({}))["ids"].clone();

    let d = &s.doc().unwrap().doc;
    let (mut ids, mut masks) = (vec![], 0);
    let art = d.symbols.iter().find(|x| x.name == "Masked").unwrap().art.clone();
    for root in d.layers.iter().chain([&art]) {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            ids.push(n.id);
            masks += usize::from(n.extras().mask.is_some());
        });
    }
    assert!(masks >= 3, "each instance and the symbol have a mask: {masks}");
    let distinct: std::collections::HashSet<_> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), ids.len(), "{ids:?}");
    let listed: Vec<u64> = listed.as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    assert!(placed.iter().all(|id| listed.contains(id)), "{listed:?}");
    assert_eq!(listed.iter().filter(|id| d.node(NodeId(**id)).is_none()).count(), 0, "{listed:?}");
}

/// The reply of Expand Appearance names each object that it expanded in two instances of one symbol
/// in a group once.
#[test]
fn the_expanded_objects_of_grouped_instances_are_each_listed_once() {
    let mut s = session();
    let squares = [square(&mut s), square(&mut s)].map(|id| id.0);
    run(&mut s, "select.set", json!({"ids": squares}));
    let first = run(&mut s, "symbol.new", json!({"name": "Pair"}))["id"].as_u64().unwrap();
    let second = run(&mut s, "symbol.place", json!({"name": "Pair", "x": 120, "y": 120}))["id"].as_u64().unwrap();
    let placed = [first, second];
    run(&mut s, "effect.apply", json!({"ids": placed, "effect": "adjust.hueSaturation", "params": {"hue": 120}}));
    run(&mut s, "select.set", json!({"ids": placed}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [group]}));
    let reply = run(&mut s, "effect.expandAppearance", json!({}));

    let listed: Vec<u64> = reply["ids"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    assert!(placed.iter().all(|id| listed.contains(id)), "{listed:?}");
    let distinct: std::collections::HashSet<_> = listed.iter().copied().collect();
    assert_eq!(distinct.len(), listed.len(), "{listed:?}");
    let mut inside = std::collections::HashSet::new();
    node(&s, NodeId(group)).walk(&mut |n| {
        assert!(inside.insert(n.id.0), "two objects have the id {:?}", n.id);
    });
    assert!(distinct.is_subset(&inside), "{listed:?}");
}

/// The canvas tints a symbol's art with the instance fill before the instance's color adjustment,
/// and expanding gives the same colors.
#[test]
fn symbol_instance_tint_comes_before_a_color_adjustment_when_expanded() {
    let mut s = session();
    square(&mut s);
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Tinted Square"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let fill = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": fill, "color": "#00ff00", "opacity": 50}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "adjust.hueSaturation", "params": {"hue": 120}}));
    let before = render(&s);
    assert_ne!(before.pixel(100, 100), [255, 255, 255, 255], "the symbol is visible");
    assert!(expandable(&s));

    run(&mut s, "effect.expandAppearance", json!({}));
    assert!(!matches!(node(&s, id).kind, NodeKind::SymbolInstance { .. }));
    let after = render(&s);
    let (b, a) = (before.pixel(100, 100), after.pixel(100, 100));
    // test-lint: allow all-unguarded a pixel is a `[u8; 4]`, never empty
    assert!(b.iter().zip(a.iter()).all(|(x, y)| x.abs_diff(*y) <= 8), "expanding changed the color from {b:?} to {a:?}");
    assert!(differing(&before, &after, 8) < 200, "expanding changed {} pixels", differing(&before, &after, 8));
}

/// An instance fill with an opacity of 0 does not tint the symbol's art, so expanding keeps the
/// art's global swatch link.
#[test]
fn a_symbol_instance_fill_with_no_opacity_keeps_swatch_links_when_expanded() {
    let mut s = session();
    let sq = square(&mut s);
    run(&mut s, "swatch.new", json!({"name": "Brand", "color": "#2a6fb0", "global": true}));
    run(&mut s, "paint.setFill", json!({"ids": [sq.0], "swatch": "Brand"}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Linked Square"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let fill = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": fill, "color": "#00ff00", "opacity": 0}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "path.offsetPath", "params": {"offset": 6}}));
    assert!(expandable(&s));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    let mut linked = 0;
    n.walk(&mut |part| {
        if let vectorcraft_color::Paint::Solid { swatch: Some(name), .. } = part.appearance.fill_paint() {
            assert_eq!(name, "Brand");
            linked += 1;
        }
    });
    assert!(linked > 0, "the expanded art keeps the Brand swatch link");
}

/// The square of [`square`] made a symbol, its instance selected, with a new fill (`fill`) or
/// stroke on top that has no paint: it neither stains nor strokes the art. Returns the instance and
/// the new row's index.
fn instance_with_row(s: &mut Session, name: &str, fill: bool) -> (NodeId, usize) {
    square(s);
    let id = NodeId(run(s, "symbol.new", json!({"name": name}))["id"].as_u64().unwrap());
    run(s, if fill { "appearance.addFill" } else { "appearance.addStroke" }, json!({"ids": [id.0]}));
    let row = node(s, id).appearance.items.len() - 1;
    run(s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    (id, row)
}

fn offset_row(s: &mut Session, id: NodeId, row: usize, offset: f64) {
    run(s, "effect.apply", json!({"ids": [id.0], "item": row, "effect": "path.offsetPath", "params": {"offset": offset}}));
}

fn near(p: [u8; 4], q: [u8; 4]) -> bool {
    p.iter().zip(q.iter()).all(|(x, y)| x.abs_diff(*y) <= 24)
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// No object in `n` keeps an effect of its own or on a fill or stroke.
fn no_effects_left(n: &Node) {
    n.walk(&mut |part| {
        assert!(part.appearance.effects.is_empty(), "{:?} keeps object effects", part.id);
        assert!(part.appearance.items.iter().all(|i| i.effects().is_empty()), "{:?} keeps fill or stroke effects", part.id);
    });
}

/// An effect on a symbol instance's fill reshapes the filled shapes of its art, keeping their
/// colors, and leaves their strokes where they were; Expand Appearance bakes the same look into
/// editable art in one undo step.
#[test]
fn a_symbol_instance_fill_effect_reshapes_its_filled_art_and_expands() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    assert!(!expandable(&s));
    let plain = render(&s);
    assert!(near(plain.pixel(44, 100), WHITE));
    offset_row(&mut s, id, row, 10.0);
    assert!(expandable(&s), "the fill's effect can be expanded");
    let before = render(&s);
    assert!(near(before.pixel(44, 100), RED), "the art's red fill grows by the offset: {:?}", before.pixel(44, 100));
    assert!(near(before.pixel(50, 100), BLUE), "the blue stroke stays on the square: {:?}", before.pixel(50, 100));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    no_effects_left(&n);
    let mut paints = (0, 0);
    n.walk(&mut |part| {
        if part.appearance.fill().is_some_and(|f| f.paint.color().is_some_and(|c| c.to_hex() == "#ff0000")) {
            paints.0 += 1;
        }
        if part.appearance.stroke().is_some_and(|st| st.paint.color().is_some_and(|c| c.to_hex() == "#0000ff")) {
            paints.1 += 1;
        }
    });
    assert!(paints.0 > 0 && paints.1 > 0, "the art keeps its red fill and blue stroke: {paints:?}");
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "expanding changed {} pixels", differing(&before, &after, 8));

    run(&mut s, "edit.undo", json!({}));
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::SymbolInstance { .. }), "one undo gives the instance back");
    assert!(n.appearance.items[row].effects().iter().any(|e| e.id == "path.offsetPath"));
}

/// Export bakes a symbol instance's fill effect into its art as the canvas draws it.
#[test]
fn export_bakes_a_symbol_instance_fill_effect() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    offset_row(&mut s, id, row, 10.0);
    let doc = s.doc().unwrap().doc.clone();
    let baked = vectorcraft_render::effects::bake_document(&doc).expect("the instance is baked");
    let n = baked.node(id).expect("the baked art keeps the instance's id").clone();
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    no_effects_left(&n);
    let b = n.geometric_bounds().expect("the baked art has bounds");
    assert!((b.x0 - 40.0).abs() < 1.0 && (b.x1 - 160.0).abs() < 1.0, "the fill grows by the offset: {b:?}");
}

/// An effect on a symbol instance's stroke reshapes the stroked shapes of its art and leaves
/// their fills where they were.
#[test]
fn a_symbol_instance_stroke_effect_reshapes_its_stroked_art_and_expands() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", false);
    assert!(near(render(&s).pixel(40, 100), WHITE));
    offset_row(&mut s, id, row, 10.0);
    assert!(expandable(&s));
    let before = render(&s);
    assert!(near(before.pixel(40, 100), BLUE), "the stroke moves out with the offset: {:?}", before.pixel(40, 100));
    assert!(near(before.pixel(45, 100), WHITE), "the fill keeps its shape: {:?}", before.pixel(45, 100));
    assert!(near(before.pixel(100, 100), RED));

    run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
    let n = node(&s, id);
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    no_effects_left(&n);
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "expanding changed {} pixels", differing(&before, &after, 8));
}

/// A dynamic symbol's instance that paints a stroke of its own on art without one: the instance's
/// stroke effect reshapes that stroke, and its bounds take in where the stroke is drawn.
#[test]
fn a_stroke_effect_reshapes_a_stroke_a_dynamic_instance_adds() {
    let mut s = session();
    square(&mut s);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Art", "type": "dynamic"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    s.edit("paint", |d, _| {
        let o = vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![], stroke: Some(blue), ..Default::default() };
        d.node_mut(id).ok_or(EngineError::NoNode(id))?.extras_mut().symbol_overrides.push(o);
        Ok(())
    })
    .unwrap();
    // The 1 pt stroke's center moves to x = 30.5, so it covers the pixel column from 30 to 31.
    offset_row(&mut s, id, row, 19.5);
    assert!(near(render(&s).pixel(30, 100), BLUE), "the added stroke moves out with the offset: {:?}", render(&s).pixel(30, 100));
    let doc = s.doc().unwrap().doc.clone();
    let b = vectorcraft_render::painted_bounds(&doc, doc.node(id).unwrap()).expect("the instance has bounds");
    assert!(b.x0 <= 31.0 && b.x1 >= 169.0, "the bounds take in the offset stroke: {b:?}");
    let drawn = vectorcraft_render::drawn_bounds(&doc, doc.node(id).unwrap()).expect("the instance is drawn");
    assert!(drawn.x0 <= 31.0 && drawn.x1 >= 169.0, "the drawn bounds take in the offset stroke: {drawn:?}");
    assert_eq!(hit_at(&s, 30.5, vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() }), Some(id), "a click on the added stroke");
}

/// What a click at (`x`, 100) with `opt` hits.
fn hit_at(s: &Session, x: f64, opt: vectorcraft_doc::hit::HitOptions) -> Option<NodeId> {
    vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(x, 100.0), opt).map(|h| h.leaf)
}

/// [`instance_with_row`] of a symbol whose art is an instance of another symbol made of the square.
fn nested_instance_with_row(s: &mut Session) -> (NodeId, usize) {
    square(s);
    let inner = NodeId(run(s, "symbol.new", json!({"name": "Inner"}))["id"].as_u64().unwrap());
    run(s, "select.set", json!({"ids": [inner.0]}));
    let id = NodeId(run(s, "symbol.new", json!({"name": "Outer"}))["id"].as_u64().unwrap());
    run(s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(s, id).appearance.items.len() - 1;
    run(s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    (id, row)
}

/// Effect › Pathfinder › Add on a group holding a symbol instance combines the art the instance
/// draws: the effects on the instance's fill and stroke reshape the result as they reshape the
/// instance, in a symbol placed inside another symbol too.
#[test]
fn pathfinder_takes_a_symbol_instance_fill_and_stroke_effects() {
    for (fill, x, color) in [(true, 44, RED), (false, 40, BLUE)] {
        let mut s = session();
        let (id, row) = instance_with_row(&mut s, "Square", fill);
        offset_row(&mut s, id, row, 10.0);
        let g = NodeId(run(&mut s, "object.group", json!({"ids": [id.0]}))["id"].as_u64().unwrap());
        run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "pathfinder.add"}));
        let r = render(&s);
        assert!(near(r.pixel(x, 100), color), "fill {fill}: the result keeps the offset: {:?}", r.pixel(x, 100));
        assert!(near(r.pixel(100, 100), RED), "fill {fill}: the result keeps the art's fill: {:?}", r.pixel(100, 100));
    }
    // An effect of the instance's own reshapes the art as well.
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    offset_row(&mut s, id, row, 10.0);
    run(&mut s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "path.offsetPath", "params": {"offset": 5}}));
    assert!(near(render(&s).pixel(37, 100), RED), "both offsets grow the art on the canvas: {:?}", render(&s).pixel(37, 100));
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [id.0]}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "pathfinder.add"}));
    assert!(near(render(&s).pixel(37, 100), RED), "both offsets grow the result: {:?}", render(&s).pixel(37, 100));

    let mut s = session();
    let (id, row) = nested_instance_with_row(&mut s);
    offset_row(&mut s, id, row, 10.0);
    assert!(near(render(&s).pixel(44, 100), RED), "the nested art grows on the canvas: {:?}", render(&s).pixel(44, 100));
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [id.0]}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "pathfinder.add"}));
    assert!(near(render(&s).pixel(44, 100), RED), "the nested art grows in the result: {:?}", render(&s).pixel(44, 100));
}

/// Effect › Pathfinder › Trim, Merge and Crop draw a group's members without their strokes, as the
/// Pathfinder panel's buttons leave the same objects. Expand Appearance and SVG export give the same
/// art without strokes, and the members keep theirs in the group.
#[test]
fn live_trim_merge_and_crop_draw_no_strokes_as_the_panel_does() {
    // The red square from x = 50 to 150 with a green bar from 100 to 150 in front, both stroked.
    let objects = |s: &mut Session| {
        let back = square(s);
        let front = NodeId(run(s, "shape.rectangle", json!({"x": 100, "y": 50, "width": 50, "height": 100}))["id"].as_u64().unwrap());
        run(s, "paint.setFill", json!({"color": "#00ff00"}));
        run(s, "paint.setStroke", json!({"color": "#0000ff"}));
        run(s, "stroke.set", json!({"weight": 4}));
        [back.0, front.0]
    };
    let svg = |s: &Session| vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    for op in ["trim", "merge", "crop"] {
        let mut s = session();
        let ids = objects(&mut s);
        let g = NodeId(run(&mut s, "object.group", json!({"ids": ids}))["id"].as_u64().unwrap());
        let plain = render(&s);
        assert!(near(plain.pixel(151, 100), BLUE), "{op}: the stroke before the effect: {:?}", plain.pixel(151, 100));
        assert!(svg(&s).contains("stroke=\""), "{op}: {}", svg(&s));

        run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": format!("pathfinder.{op}")}));
        let live = render(&s);
        assert!(near(live.pixel(151, 100), WHITE), "{op}: no stroke: {:?}", live.pixel(151, 100));
        assert!(!near(live.pixel(125, 100), WHITE), "{op}: the fill stays: {:?}", live.pixel(125, 100));
        assert!(!svg(&s).contains("stroke=\""), "{op}: {}", svg(&s));
        for id in ids {
            assert!(node(&s, NodeId(id)).appearance.stroke_width() > 0.0, "{op}: member {id} keeps its stroke");
        }

        let mut panel = session();
        let ids = objects(&mut panel);
        run(&mut panel, "select.set", json!({"ids": ids}));
        run(&mut panel, &format!("object.pathfinder.{op}"), json!({}));
        assert_eq!(differing(&live, &render(&panel), 8), 0, "{op}: the effect draws what the panel makes");

        run(&mut s, "effect.expandAppearance", json!({"ids": [g.0]}));
        assert_eq!(differing(&live, &render(&s), 8), 0, "{op}: the expanded art draws the same");
        s.doc().unwrap().doc.walk(|n| assert!(n.appearance.stroke_paint().is_none(), "{op}: {:?} has a stroke", n.id));
    }
}

/// A click where the effect on a symbol instance's fill or stroke paints its art outside the
/// instance's bounds selects the instance; a click past the drawn art, a fill with Selection by
/// Path Only and outline mode do not.
#[test]
fn a_click_where_a_symbol_instance_fill_or_stroke_effect_paints_selects_it() {
    use vectorcraft_doc::hit::HitOptions;
    let opt = HitOptions { tol: 1.0, ..Default::default() };
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    assert_eq!(hit_at(&s, 44.0, opt), None);
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(hit_at(&s, 44.0, opt), Some(id), "a click on the grown fill");
    assert_eq!(hit_at(&s, 100.0, opt), Some(id), "a click inside the instance");
    assert_eq!(hit_at(&s, 36.0, opt), None, "a click past the grown fill");
    assert_eq!(hit_at(&s, 44.0, HitOptions { path_only: true, ..opt }), None, "Selection by Path Only leaves the fill out");
    assert_eq!(hit_at(&s, 44.0, HitOptions { outline: true, ..opt }), None, "outline mode draws the art as it is");

    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", false);
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(hit_at(&s, 40.0, opt), Some(id), "a click on the moved stroke");
    assert_eq!(hit_at(&s, 45.0, opt), None, "a click between the moved stroke and the fill");
    assert_eq!(hit_at(&s, 40.0, HitOptions { path_only: true, ..opt }), Some(id), "Selection by Path Only takes the stroke");

    let mut s = session();
    let (id, row) = nested_instance_with_row(&mut s);
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(hit_at(&s, 44.0, opt), Some(id), "a click on the grown fill of the nested art");

    // A path in the art with an Offset Path of its own: both offsets grow what it draws.
    let mut s = session();
    let art = square(&mut s);
    run(&mut s, "effect.apply", json!({"ids": [art.0], "item": null, "effect": "path.offsetPath", "params": {"offset": 5}}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Offset"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    offset_row(&mut s, id, row, 10.0);
    assert!(near(render(&s).pixel(37, 100), RED), "both offsets grow the art on the canvas: {:?}", render(&s).pixel(37, 100));
    assert_eq!(hit_at(&s, 37.0, opt), Some(id), "a click where both offsets grow the art");
}

/// A group in the symbol's art with a fill of its own: the instance's fill effect reshapes what
/// that fill paints, and the instance's bounds take it in.
#[test]
fn a_fill_effect_reshapes_the_fill_of_a_group_in_the_art() {
    let mut s = session();
    square(&mut s);
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
    run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "color": "#ff0000"}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Group"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    offset_row(&mut s, id, row, 20.0);
    assert!(near(render(&s).pixel(35, 100), RED), "the group's fill grows by the offset: {:?}", render(&s).pixel(35, 100));
    let doc = s.doc().unwrap().doc.clone();
    let b = vectorcraft_render::painted_bounds(&doc, doc.node(id).unwrap()).expect("the instance has bounds");
    assert!(b.x0 <= 31.0 && b.x1 >= 169.0, "the bounds take in the group's grown fill: {b:?}");
    let drawn = vectorcraft_render::drawn_bounds(&doc, doc.node(id).unwrap()).expect("the instance is drawn");
    assert!(drawn.x0 <= 31.0 && drawn.x1 >= 169.0, "the drawn bounds take in the group's grown fill: {drawn:?}");
    assert_eq!(hit_at(&s, 35.0, vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() }), Some(id), "a click on the group's grown fill");

    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    no_effects_left(&node(&s, id));
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "expanding changed {} pixels", differing(&before, &after, 8));
}

/// An image whose fill Convert to Shape gives a shape, selected. The frame runs from 85 to 115;
/// the fill's shape is 9 pt larger on each side.
fn image_with_shaped_fill(s: &mut Session) -> NodeId {
    let mut png = vec![];
    image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let r = run(s, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [100, 100]}));
    let im = NodeId(r["ids"][0].as_u64().unwrap());
    run(s, "select.set", json!({"ids": [im.0]}));
    run(s, "appearance.addFill", json!({}));
    run(s, "paint.setFill", json!({"color": "#0000ff", "item": 0}));
    run(s, "effect.apply", json!({"effect": "convertToShape.rectangle", "item": 0}));
    im
}

/// The objects a marquee from `x0` to `x1` across y = 100 touches, as the canvas shows them, in
/// outline with `outline`.
fn marquee_at(s: &Session, x0: f64, x1: f64, outline: bool) -> Vec<NodeId> {
    let r = craft_geom::Rect::new(x0, 90.0, x1, 110.0);
    vectorcraft_doc::hit::marquee_in_view(&s.doc().unwrap().doc, r, None, true, outline, false)
}

/// A marquee touches a symbol instance where the geometry effects of its fill or stroke paint its
/// art outside its box, as a click there selects it, except in outline.
#[test]
fn a_marquee_where_a_symbol_instance_fill_or_stroke_effect_paints_selects_it() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    assert_eq!(marquee_at(&s, 38.0, 45.0, false), []);
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(marquee_at(&s, 38.0, 45.0, false), [id], "a marquee across the grown fill");
    assert_eq!(marquee_at(&s, 30.0, 37.0, false), [], "a marquee past the grown fill");
    assert_eq!(marquee_at(&s, 38.0, 45.0, true), [], "outline mode draws the art as it is");

    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", false);
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(marquee_at(&s, 38.0, 42.0, false), [id], "a marquee across the moved stroke");
    assert_eq!(marquee_at(&s, 43.0, 45.0, false), [], "a marquee between the moved stroke and the fill");

    let mut s = session();
    let (id, row) = nested_instance_with_row(&mut s);
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(marquee_at(&s, 38.0, 45.0, false), [id], "a marquee across the grown fill of the nested art");
}

/// A marquee touches an image where the shape of its own fill lies outside its frame, and an
/// instance of a symbol made of that image where the instance's fill effect grows that shape, as
/// clicks there select them, except in outline.
#[test]
fn a_marquee_on_the_shape_of_an_image_fill_selects_it() {
    let mut s = session();
    let im = image_with_shaped_fill(&mut s);
    assert_eq!(marquee_at(&s, 74.0, 79.0, false), [im], "a marquee across the fill's shape outside the frame");
    assert_eq!(marquee_at(&s, 70.0, 75.0, false), [], "a marquee past the fill's shape");
    assert_eq!(marquee_at(&s, 74.0, 79.0, true), [], "outline mode draws the frame");

    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Image"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    offset_row(&mut s, id, row, 10.0);
    assert_eq!(marquee_at(&s, 64.0, 68.0, false), [id], "a marquee across the instance's grown fill");
    assert_eq!(marquee_at(&s, 58.0, 63.0, false), [], "a marquee past the grown fill");
}

/// An image in the symbol's art whose fill Convert to Shape gives a shape: the instance's fill
/// effect grows what that fill paints, and a click there selects the instance.
#[test]
fn a_click_on_the_grown_fill_of_an_image_in_the_art_selects_the_instance() {
    let mut s = session();
    image_with_shaped_fill(&mut s);
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Image"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    let opt = vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() };
    assert_eq!(hit_at(&s, 70.0, opt), None);
    offset_row(&mut s, id, row, 10.0);
    assert!(near(render(&s).pixel(70, 100), BLUE), "the image's fill grows by the offset: {:?}", render(&s).pixel(70, 100));
    assert_eq!(hit_at(&s, 70.0, opt), Some(id), "a click on the image's grown fill");
    assert_eq!(hit_at(&s, 60.0, opt), None, "a click past the grown fill");
}

/// A group in the symbol's art with Effect › Pathfinder › Subtract: the instance's fill effect
/// grows the result, and a click past both shapes where only the subtracted shape would grow does
/// not select the instance.
#[test]
fn a_click_on_a_shape_a_pathfinder_effect_in_the_art_subtracts_misses_the_instance() {
    let mut s = session();
    // The back square runs from 50 to 110 and the front one from 80 to 140; the result runs from 50 to 80.
    let back = NodeId(run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 60, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    let front = NodeId(run(&mut s, "shape.rectangle", json!({"x": 80, "y": 50, "width": 60, "height": 100}))["id"].as_u64().unwrap());
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [back.0, front.0]}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "pathfinder.subtract"}));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Subtracted"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    let opt = vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() };
    assert_eq!(hit_at(&s, 45.0, opt), None);
    offset_row(&mut s, id, row, 10.0);
    let r = render(&s);
    assert!(near(r.pixel(45, 100), RED), "the result's fill grows by the offset: {:?}", r.pixel(45, 100));
    assert!(near(r.pixel(145, 100), WHITE), "the subtracted shape is not drawn: {:?}", r.pixel(145, 100));
    assert_eq!(hit_at(&s, 45.0, opt), Some(id), "a click on the result's grown fill");
    assert_eq!(hit_at(&s, 145.0, opt), None, "a click where only the subtracted shape would grow");
}

/// A Shaper group in the symbol's art: the instance's fill effect grows the faces it shows, and a
/// click where only its original shapes would grow does not select the instance.
#[test]
fn a_click_on_a_shaper_groups_original_shapes_in_the_art_misses_the_instance() {
    let mut s = session();
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": []}));
    for x in [0, 50] {
        run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": []}));
        run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 100, "height": 100}));
    }
    // The scribble inside the overlap removes the front rectangle's face; the face left runs from 0 to 50.
    let g = NodeId(run(&mut s, "shaper.scribble", json!({"points": [[65, 70], [85, 90], [65, 110], [85, 130]]}))["id"].as_u64().unwrap());
    assert!(node(&s, g).extras().shaper.is_some());
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Shaped"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    let opt = vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() };
    assert_eq!(hit_at(&s, 57.0, opt), None);
    offset_row(&mut s, id, row, 10.0);
    let r = render(&s);
    assert!(near(r.pixel(57, 100), RED), "the face's fill grows by the offset: {:?}", r.pixel(57, 100));
    assert!(near(r.pixel(125, 100), WHITE), "the original shapes are not drawn: {:?}", r.pixel(125, 100));
    assert_eq!(hit_at(&s, 57.0, opt), Some(id), "a click on the face's grown fill");
    assert_eq!(hit_at(&s, 125.0, opt), None, "a click on an original shape");
}

/// A Shaper group in the symbol's art with a stroke of its own below its Contents row: the
/// instance's stroke effect moves what that stroke paints, and a click selects the instance where
/// the canvas draws the moved stroke, not inside the original shapes.
#[test]
fn a_click_on_a_shaper_group_with_a_stroke_below_its_contents_selects_the_instance_where_it_draws() {
    let mut s = session();
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": []}));
    for x in [0, 50] {
        run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": []}));
        run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 100, "height": 100}));
    }
    // The scribble removes the front rectangle's face; the group's stroke outlines both rectangles.
    let g = NodeId(run(&mut s, "shaper.scribble", json!({"points": [[65, 70], [85, 90], [65, 110], [85, 130]]}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
    let stroke = node(&s, g).appearance.items.len() - 1;
    run(&mut s, "paint.setStroke", json!({"ids": [g.0], "item": stroke, "color": "#0000ff"}));
    run(&mut s, "stroke.set", json!({"ids": [g.0], "item": stroke, "weight": 4}));
    run(&mut s, "appearance.moveItem", json!({"ids": [g.0], "from": "contents", "to": stroke + 1}));
    assert_eq!(node(&s, g).appearance.split_contents().0.len(), stroke + 1, "the group's stroke is below its Contents row");
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Shaped"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    offset_row(&mut s, id, row, 10.0);
    let r = render(&s);
    let opt = vectorcraft_doc::hit::HitOptions { tol: 1.0, ..Default::default() };
    assert!(near(r.pixel(160, 100), BLUE), "the group's stroke moves out by the offset: {:?}", r.pixel(160, 100));
    assert!(near(r.pixel(125, 100), WHITE), "the original shapes are not drawn: {:?}", r.pixel(125, 100));
    assert_eq!(hit_at(&s, 160.0, opt), Some(id), "a click on the group's moved stroke");
    assert_eq!(hit_at(&s, 125.0, opt), None, "a click inside an original shape");
}

/// Of several fills, only the topmost one's effects reach the art, and only while it is visible.
#[test]
fn only_the_topmost_visible_instance_fill_reshapes_the_art() {
    let mut s = session();
    let (id, lower) = instance_with_row(&mut s, "Square", true);
    offset_row(&mut s, id, lower, 30.0);
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let top = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": top, "none": true}));
    assert!(!expandable(&s), "a lower fill's effect does not reach the art");
    offset_row(&mut s, id, top, 10.0);
    let both = render(&s);
    assert!(near(both.pixel(44, 100), RED), "the top fill's offset shows");
    assert!(near(both.pixel(25, 100), WHITE), "the lower fill's offset does not: {:?}", both.pixel(25, 100));

    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": top, "visible": false}));
    assert!(near(render(&s).pixel(44, 100), WHITE), "a hidden top fill reshapes nothing");
    assert!(!expandable(&s));

    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": top, "visible": true}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    assert!(differing(&both, &after, 8) < 200, "expanding changed {} pixels", differing(&both, &after, 8));
    let n = node(&s, id);
    no_effects_left(&n);
}

/// An instance inside a symbol's art passes the outer instance's fill effect on to its own art.
#[test]
fn a_nested_symbol_instance_takes_the_outer_fill_effect() {
    let mut s = session();
    square(&mut s);
    run(&mut s, "symbol.new", json!({"name": "Inner"}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Outer"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    offset_row(&mut s, id, row, 40.0);
    let before = render(&s);
    assert!(near(before.pixel(20, 100), RED), "the inner art grows by the offset: {:?}", before.pixel(20, 100));
    assert!(expandable(&s));
    // A view that shows only the grown part, right of the square: the instance is still drawn.
    let doc = s.doc().unwrap().doc.clone();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let right = vectorcraft_render::Renderer::new().render(&doc, 200, 200, craft_geom::Affine::translate((-155.0, 0.0)), &opts);
    assert!(near(right.pixel(20, 100), RED), "the grown art past the square's box is drawn: {:?}", right.pixel(20, 100));
    let b = vectorcraft_render::painted_bounds(&doc, doc.node(id).unwrap()).expect("the instance has bounds");
    assert!(b.x0 <= 11.0 && b.x1 >= 189.0, "the bounds take in the inner art's offset: {b:?}");

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    n.walk(&mut |part| assert!(!matches!(part.kind, NodeKind::SymbolInstance { .. }), "the inner instance is expanded too"));
    no_effects_left(&n);
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "expanding changed {} pixels", differing(&before, &after, 8));
}

/// A symbol whose art holds an instance of itself draws, exports and expands without running away.
/// The Offset Path of the fill can't take all of that art, so Expand Appearance refuses it and the
/// instance stays as it was.
#[test]
fn a_fill_effect_on_an_instance_of_a_symbol_that_holds_itself_ends() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    offset_row(&mut s, id, row, 4.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let inst = d.node(id).unwrap().clone();
        let sym = d.symbols.iter_mut().find(|sy| sy.name == "Square").unwrap();
        sym.art = std::sync::Arc::new(Node::group(NodeId(90_000), vec![sym.art.clone(), std::sync::Arc::new(inst)]));
    }
    let doc = s.doc().unwrap().doc.clone();
    assert!(vectorcraft_render::effects::bake_document(&doc).is_some(), "export bakes the instance");
    assert!(vectorcraft_render::painted_bounds(&doc, doc.node(id).unwrap()).is_some(), "the instance is measured");
    render(&s);
    assert!(expandable(&s));
    let e = s.execute("effect.expandAppearance", &json!({})).expect_err("the symbol nests without end");
    assert!(e.to_string().contains(crate::cmd::APPEARANCE_INCOMPLETE), "{e}");
    assert!(matches!(node(&s, id).kind, NodeKind::SymbolInstance { .. }), "the instance stays as it was");
}

/// A clip group's clipping path in the art keeps its shape, a compound one included, while the art
/// it clips takes the instance's fill effect.
#[test]
fn a_compound_clipping_path_in_the_art_keeps_its_shape() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    offset_row(&mut s, id, row, 10.0);
    let red = || {
        let mut ap = vectorcraft_doc::Appearance::default();
        ap.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(
            vectorcraft_color::Color::rgb(1.0, 0.0, 0.0),
        ))));
        ap
    };
    let square = |id: u64, x: f64| {
        let rect = craft_geom::Rect::new(x, 50.0, x + 100.0, 150.0);
        std::sync::Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(rect), red()))
    };
    let mut clip = Node::new(NodeId(90_001), NodeKind::Compound { children: vec![square(90_002, 40.0)], rule: Default::default() });
    clip.appearance = red().into();
    let group = Node::new(NodeId(90_003), NodeKind::Group { children: vec![std::sync::Arc::new(clip), square(90_004, 50.0)], clip: true });
    let doc = {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let sym = d.symbols.iter_mut().find(|sy| sy.name == "Square").unwrap();
        sym.art = std::sync::Arc::new(group);
        d.clone()
    };
    let inst = doc.node(id).unwrap();
    let art = doc.symbols.iter().find(|sy| sy.name == "Square").unwrap().art.clone();
    let out = vectorcraft_render::effects::outline_art(Some(&doc), inst, Some(&art)).expect("the instance's art");
    let mut seen = (false, false);
    out.walk(&mut |part| {
        let offset = part.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.id == "path.offsetPath"));
        match part.id.0 {
            90_001 => {
                seen.0 = true;
                assert!(!offset, "the compound clipping path keeps its shape");
            }
            90_004 => {
                seen.1 = true;
                assert!(offset, "the clipped square takes the fill effect");
            }
            _ => {}
        }
    });
    assert_eq!(seen, (true, true));
}

/// A Drop Shadow 20 pt to the right on row `row` of instance `id`, solid black with no blur.
fn shadow_row(s: &mut Session, id: NodeId, row: usize) {
    let params = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"});
    run(s, "effect.apply", json!({"ids": [id.0], "item": row, "effect": "stylize.dropShadow", "params": params}));
}

/// A blur on a hidden fill draws nothing: Expand Appearance makes vector art without an image.
#[test]
fn a_hidden_blurred_fill_expands_to_vector_art() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "effect.apply", json!({"ids": [id.0], "item": row, "effect": "blur.gaussian", "params": {"radius": 5}}));
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "visible": false}));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    n.walk(&mut |part| assert!(!matches!(part.kind, NodeKind::Image(_)), "an image"));
    no_effects_left(&n);
    assert_eq!(differing(&before, &render(&s), 24), 0, "the look stays");
}

/// Is `p` dark: a shadow, not the white page or the red fill?
fn dark(p: [u8; 4]) -> bool {
    p[..3].iter().all(|c| *c < 100)
}

/// A raster effect on a symbol instance's fill draws on the filled shapes of its art: the shadow
/// falls right of the square, the bounds take it in, a hidden fill draws none, and Expand
/// Appearance keeps the look in one undo step.
#[test]
fn a_symbol_instance_fill_shadow_shadows_its_filled_art() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    assert!(near(render(&s).pixel(160, 100), WHITE));
    shadow_row(&mut s, id, row);
    let before = render(&s);
    assert!(dark(before.pixel(165, 100)), "the fill's shadow falls right of the square: {:?}", before.pixel(165, 100));
    assert!(near(before.pixel(100, 100), RED), "the art draws over its shadow: {:?}", before.pixel(100, 100));
    let doc = s.doc().unwrap().doc.clone();
    let b = vectorcraft_render::painted_bounds(&doc, doc.node(id).unwrap()).expect("the instance has bounds");
    assert!(b.x1 >= 169.0, "the bounds take in the shadow: {b:?}");
    // A view that shows only the shadow, right of the square: the instance is still drawn.
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let right = vectorcraft_render::Renderer::new().render(&doc, 200, 200, craft_geom::Affine::translate((-155.0, 0.0)), &opts);
    assert!(dark(right.pixel(10, 100)), "the shadow past the square's box is drawn: {:?}", right.pixel(10, 100));

    assert!(expandable(&s), "the fill's shadow can be expanded");
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    let ch = n.children().cloned().expect("the instance becomes a group");
    assert!(matches!(ch[0].kind, NodeKind::Image(_)), "the shadow is an image under the art: {}", ch[0].kind_label());
    n.walk(&mut |part| assert!(!matches!(part.kind, NodeKind::SymbolInstance { .. }), "the art is no longer an instance"));
    no_effects_left(&n);
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 400, "expanding changed {} pixels", differing(&before, &after, 24));
    run(&mut s, "edit.undo", json!({}));
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::SymbolInstance { .. }), "one undo gives the instance back");
    assert!(n.appearance.items[row].effects().iter().any(|e| e.id == "stylize.dropShadow"));

    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "visible": false}));
    assert!(near(render(&s).pixel(165, 100), WHITE), "a hidden fill draws no shadow");
}

/// A raster effect on a symbol instance's stroke draws on the stroked shapes of its art only: the
/// stroke's shadow falls right of the stroke, and none falls where only the fill would cast one.
#[test]
fn a_symbol_instance_stroke_shadow_shadows_only_its_stroked_art() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", false);
    shadow_row(&mut s, id, row);
    let r = render(&s);
    assert!(dark(r.pixel(170, 100)), "the stroke's shadow falls right of the stroke: {:?}", r.pixel(170, 100));
    assert!(near(r.pixel(160, 100), WHITE), "the fill casts no shadow: {:?}", r.pixel(160, 100));
}

/// Geometry and raster effects on one fill of an instance: the shadow falls from the grown fill.
#[test]
fn a_symbol_instance_fill_shadow_follows_the_fill_offset_before_it() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    offset_row(&mut s, id, row, 10.0);
    shadow_row(&mut s, id, row);
    let r = render(&s);
    assert!(near(r.pixel(44, 100), RED), "the fill grows by the offset: {:?}", r.pixel(44, 100));
    assert!(dark(r.pixel(175, 100)), "the shadow falls from the grown fill: {:?}", r.pixel(175, 100));
}

/// An instance inside a symbol's art passes the outer instance's fill shadow on to its own art.
#[test]
fn a_nested_symbol_instance_takes_the_outer_fill_shadow() {
    let mut s = session();
    square(&mut s);
    run(&mut s, "symbol.new", json!({"name": "Inner"}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Outer"}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(&s, id).appearance.items.len() - 1;
    run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    shadow_row(&mut s, id, row);
    assert!(dark(render(&s).pixel(165, 100)), "the inner art casts the shadow: {:?}", render(&s).pixel(165, 100));
}

/// An instance of an Inner symbol of the square, with a new fill without paint on top that `inner`
/// gives effects, placed in the art of an Outer symbol; the Outer instance is selected, with a new
/// fill without paint on top. Returns the Outer instance and its new row's index.
fn nested_with_row(s: &mut Session, inner: impl FnOnce(&mut Session, NodeId, usize)) -> (NodeId, usize) {
    let (inner_id, inner_row) = instance_with_row(s, "Inner", true);
    inner(s, inner_id, inner_row);
    let id = NodeId(run(s, "symbol.new", json!({"name": "Outer"}))["id"].as_u64().unwrap());
    run(s, "appearance.addFill", json!({"ids": [id.0]}));
    let row = node(s, id).appearance.items.len() - 1;
    run(s, "appearance.setItem", json!({"ids": [id.0], "index": row, "none": true}));
    (id, row)
}

/// The symbol instances and the images in `n`.
fn instances_and_images(n: &Node) -> (usize, usize) {
    let mut found = (0, 0);
    n.walk(&mut |part| match part.kind {
        NodeKind::SymbolInstance { .. } => found.0 += 1,
        NodeKind::Image(_) => found.1 += 1,
        _ => {}
    });
    found
}

/// Replace the art of every symbol with an empty group.
fn empty_symbols(s: &mut Session) {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (i, sym) in d.symbols.iter_mut().enumerate() {
        sym.art = std::sync::Arc::new(Node::group(NodeId(91_000 + i as u64), vec![]));
    }
}

/// When the outer instance's art expands, an instance in it whose own fill has a shadow becomes art
/// too, the shadow an image under it: no instance or effect is left, the look stays, and the result
/// no longer follows either symbol.
#[test]
fn a_nested_instance_fill_shadow_becomes_an_image_when_the_outer_art_expands() {
    let mut s = session();
    let (id, row) = nested_with_row(&mut s, shadow_row);
    offset_row(&mut s, id, row, 10.0);
    let before = render(&s);
    assert!(dark(before.pixel(175, 100)), "the inner art casts its shadow: {:?}", before.pixel(175, 100));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    let (instances, images) = instances_and_images(&n);
    assert_eq!(instances, 0, "the outer and inner instances become art");
    assert!(images >= 1, "the inner shadow is an image");
    no_effects_left(&n);
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 400, "expanding changed {} pixels", differing(&before, &after, 24));
    empty_symbols(&mut s);
    assert_eq!(differing(&after, &render(&s), 0), 0, "the expanded art no longer follows the symbols");
}

/// A shadow on the outer instance's fill alone: the instance becomes its art over the shadow's
/// image, and an instance in that art with a shadow of its own becomes art and an image in turn, in
/// one undo step.
#[test]
fn an_outer_fill_shadow_expands_the_instance_and_reaches_the_nested_art() {
    let mut s = session();
    let (id, row) = nested_with_row(&mut s, shadow_row);
    shadow_row(&mut s, id, row);
    let before = render(&s);
    assert!(expandable(&s));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    let (instances, images) = instances_and_images(&n);
    assert_eq!(instances, 0, "the outer and inner instances become art");
    assert!(images >= 2, "the outer and inner shadows are images: {images}");
    no_effects_left(&n);
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 400, "expanding changed {} pixels", differing(&before, &after, 24));

    run(&mut s, "edit.undo", json!({}));
    assert!(matches!(node(&s, id).kind, NodeKind::SymbolInstance { .. }), "one undo gives the instance back");
    run(&mut s, "edit.redo", json!({}));
    empty_symbols(&mut s);
    assert_eq!(differing(&after, &render(&s), 0), 0, "the expanded art no longer follows the symbols");
}

/// A blur on the nested instance's fill: the nested instance becomes the image.
#[test]
fn a_nested_instance_fill_blur_becomes_an_image_when_the_outer_art_expands() {
    let mut s = session();
    let blur = |s: &mut Session, id: NodeId, row: usize| {
        run(s, "effect.apply", json!({"ids": [id.0], "item": row, "effect": "blur.gaussian", "params": {"radius": 3}}));
    };
    let (id, row) = nested_with_row(&mut s, blur);
    offset_row(&mut s, id, row, 10.0);
    let before = render(&s);

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    let (instances, images) = instances_and_images(&n);
    assert_eq!(instances, 0, "the outer and inner instances become art");
    assert_eq!(images, 1, "the blurred inner art is one image");
    no_effects_left(&n);
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 400, "expanding changed {} pixels", differing(&before, &after, 24));
}

/// A blue rectangle from x 140 to 200, drawn first, so a shadow right of the square falls on it.
fn blue_backdrop(s: &mut Session) {
    run(s, "shape.rectangle", json!({"x": 140, "y": 0, "width": 60, "height": 200}));
    run(s, "paint.setFill", json!({"color": "#0000ff"}));
}

/// A red Drop Shadow 20 pt to the right on row `row` of instance `id`, with no blur, painting with `mode`.
fn red_shadow_row(s: &mut Session, id: NodeId, row: usize, mode: &str) {
    let params = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": mode, "color": "#ff0000"});
    run(s, "effect.apply", json!({"ids": [id.0], "item": row, "effect": "stylize.dropShadow", "params": params}));
}

/// The blend modes of the images in `n`, in the order the walk visits them.
fn image_modes(n: &Node) -> Vec<BlendMode> {
    let mut modes = vec![];
    n.walk(&mut |part| {
        if matches!(part.kind, NodeKind::Image(_)) {
            modes.push(part.blend);
        }
    });
    modes
}

/// A Multiply stroke of no weight whose Rasterize effect draws a white background expands to an image of
/// its own in Multiply, on a path and on type, and the fill beside it stays a path.
#[test]
fn a_blended_stroke_of_no_weight_expands_to_an_image_beside_the_fill() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Effect, StrokeLayer, TextObject};

    for on_type in [false, true] {
        let mut s = session();
        run(&mut s, "document.rasterEffectsSettings", json!({"resolution": 72}));
        let id = square(&mut s);
        s.edit("Paint", |d, _| {
            let mut row = StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
            row.blend = BlendMode::Multiply;
            row.effects = vec![Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true }];
            let n = d.node_mut(id).unwrap();
            let mut look = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
            look.items.push(AppearanceItem::Stroke(row));
            n.appearance = look.into();
            if on_type {
                let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 120.0, fill: Paint::None, ..Default::default() };
                n.kind = NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(40.0, 140.0), "H", style)));
            }
            Ok(())
        })
        .unwrap();
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        let n = node(&s, id);
        assert_eq!(image_modes(&n), [BlendMode::Multiply], "on type: {on_type}");
        let mut filled = 0;
        n.walk(&mut |part| filled += usize::from(part.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        assert_eq!(filled, 1, "on type: {on_type}");
    }
}

/// A Multiply shadow on the nested instance's fill: its image multiplies with the blue art below
/// as the shadow did, rather than painting red over it.
#[test]
fn a_nested_instance_multiply_shadow_image_keeps_its_mode() {
    let mut s = session();
    blue_backdrop(&mut s);
    let (id, row) = nested_with_row(&mut s, |s, id, row| red_shadow_row(s, id, row, "multiply"));
    offset_row(&mut s, id, row, 10.0);
    let before = render(&s);
    assert!(dark(before.pixel(170, 100)), "red multiplied with blue is dark: {:?}", before.pixel(170, 100));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert_eq!(instances_and_images(&n).0, 0, "the outer and inner instances become art");
    assert_eq!(image_modes(&n), [BlendMode::Multiply]);
    no_effects_left(&n);
    let after = render(&s);
    assert!(dark(after.pixel(170, 100)), "the image multiplies with the blue art: {:?}", after.pixel(170, 100));
    assert!(differing(&before, &after, 24) < 400, "expanding changed {} pixels", differing(&before, &after, 24));
}

/// A Multiply shadow on an instance's own fill: the image under its art paints with Multiply.
#[test]
fn an_instance_multiply_shadow_image_keeps_its_mode() {
    let mut s = session();
    blue_backdrop(&mut s);
    let (id, row) = instance_with_row(&mut s, "Square", true);
    red_shadow_row(&mut s, id, row, "multiply");
    let before = render(&s);
    assert!(dark(before.pixel(160, 100)), "red multiplied with blue is dark: {:?}", before.pixel(160, 100));

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert_eq!(image_modes(&n), [BlendMode::Multiply]);
    let after = render(&s);
    assert!(dark(after.pixel(160, 100)), "the image multiplies with the blue art: {:?}", after.pixel(160, 100));
    assert!(differing(&before, &after, 24) < 400, "expanding changed {} pixels", differing(&before, &after, 24));
}

/// A shadow on a hidden fill of the nested instance draws nothing, and expanding makes no image of it.
#[test]
fn a_hidden_nested_instance_fill_shadow_makes_no_image() {
    let mut s = session();
    let hidden = |s: &mut Session, id: NodeId, row: usize| {
        shadow_row(s, id, row);
        run(s, "appearance.setItem", json!({"ids": [id.0], "index": row, "visible": false}));
    };
    let (id, row) = nested_with_row(&mut s, hidden);
    offset_row(&mut s, id, row, 10.0);
    assert!(!dark(render(&s).pixel(175, 100)), "the hidden fill casts no shadow");

    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert_eq!(instances_and_images(&n), (0, 0), "the instances become art without an image");
    no_effects_left(&n);
}

/// A nested instance with a shadow whose symbol is missing stays as it is while the outer art
/// expands around it.
#[test]
fn a_nested_instance_of_a_missing_symbol_stays_an_instance() {
    let mut s = session();
    let (id, row) = nested_with_row(&mut s, shadow_row);
    offset_row(&mut s, id, row, 10.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.symbols.retain(|sym| sym.name != "Inner");
    }
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert_eq!(instances_and_images(&n), (1, 0), "the inner instance stays, without an image");
}

/// 1,100 blurred instances in the outer art, far fewer objects than the symbol limit: one Expand
/// Appearance makes 1,024 images of them, and the other 76 stay instances with their blur, which
/// the result reports.
#[test]
fn nested_instance_raster_effects_stop_at_the_image_limit() {
    let mut s = session();
    // Images of a pixel or two each.
    run(&mut s, "document.rasterEffectsSettings", json!({"resolution": 1}));
    let blur = |s: &mut Session, id: NodeId, row: usize| {
        run(s, "effect.apply", json!({"ids": [id.0], "item": row, "effect": "blur.gaussian", "params": {"radius": 3}}));
    };
    let (id, row) = nested_with_row(&mut s, blur);
    offset_row(&mut s, id, row, 10.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let outer = d.symbols.iter().position(|sym| sym.name == "Outer").unwrap();
        let inner = (*d.symbols[outer].art).clone();
        assert!(matches!(inner.kind, NodeKind::SymbolInstance { .. }), "the outer art is the inner instance");
        let copies = (0..1_100)
            .map(|_| {
                let mut copy = inner.clone();
                copy.id = d.alloc_id();
                std::sync::Arc::new(copy)
            })
            .collect();
        d.symbols[outer].art = std::sync::Arc::new(Node::group(d.alloc_id(), copies));
    }

    let r = run(&mut s, "effect.expandAppearance", json!({}));
    assert_eq!(r["rasterLeft"], 76, "{r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("1,024 images")), "{r}");
    let n = node(&s, id);
    assert_eq!(instances_and_images(&n), (76, 1_024), "1,024 instances become images and the rest stay");
    n.walk(&mut |part| {
        if matches!(part.kind, NodeKind::SymbolInstance { .. }) {
            assert!(part.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.id == "blur.gaussian")), "a left instance keeps its blur");
        }
    });
}

/// Gives `id` a color adjustment and a blur, puts it in a group above 1,024 blurred squares, which
/// take every image one Expand Appearance makes, and expands the group. Returns `id` as it was
/// before expanding.
fn adjusted_and_left_by_the_image_limit(s: &mut Session, id: NodeId) -> Node {
    // Images of a pixel or two each.
    run(s, "document.rasterEffectsSettings", json!({"resolution": 1}));
    run(s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "adjust.hueSaturation", "params": {"hue": 120}}));
    run(s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "blur.gaussian", "params": {"radius": 3}}));
    let sq = NodeId(run(s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap());
    run(s, "effect.apply", json!({"ids": [sq.0], "item": null, "effect": "blur.gaussian", "params": {"radius": 3}}));
    let before = node(s, id);
    let group = {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let blurred = d.node(sq).unwrap().clone();
        d.remove(sq).unwrap();
        let mut members: Vec<_> = (0..1_024)
            .map(|_| {
                let mut copy = blurred.clone();
                copy.id = d.alloc_id();
                std::sync::Arc::new(copy)
            })
            .collect();
        members.push(std::sync::Arc::new(before.clone()));
        let group = d.alloc_id();
        *d.node_mut(id).unwrap() = Node::group(group, members);
        group
    };

    let r = run(s, "effect.expandAppearance", json!({"ids": [group.0]}));
    assert_eq!(r["rasterLeft"], 1, "{r}");
    before
}

/// A symbol instance with a color adjustment and a blur, left by the image limit, stays an instance
/// of its symbol, with both effects.
#[test]
fn a_color_adjusted_instance_left_by_the_image_limit_stays_an_instance() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Adjusted Square"}))["id"].as_u64().unwrap());
    let before = adjusted_and_left_by_the_image_limit(&mut s, id);
    assert!(matches!(before.kind, NodeKind::SymbolInstance { .. }));
    assert_eq!(node(&s, id), before, "the instance stays as it is, with its adjustment and blur");
}

/// An embedded image with a color adjustment and a blur, left by the image limit, stays as it is,
/// and the document keeps no recolored copy of its pixels.
#[test]
fn a_color_adjusted_image_left_by_the_image_limit_adds_no_pixels() {
    let mut s = session();
    let mut png = vec![];
    image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let r = run(&mut s, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [100, 100]}));
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let images: Vec<String> = s.doc().unwrap().doc.images.keys().cloned().collect();
    let before = adjusted_and_left_by_the_image_limit(&mut s, id);
    assert!(matches!(before.kind, NodeKind::Image(_)));
    assert_eq!(node(&s, id), before, "the image stays as it is, with its adjustment and blur");
    // Besides the squares' images, the document holds the image's pixels alone.
    let after: Vec<String> = s.doc().unwrap().doc.images.keys().filter(|k| !k.starts_with("raster-effect-")).cloned().collect();
    assert_eq!(after, images, "no recolored copy stays in the document");
}

/// Export draws a symbol instance's fill shadow on the filled shapes of its art: baking leaves the
/// shadow on the art's fill, not its stroke, and PDF export makes an image of it.
#[test]
fn export_draws_a_symbol_instance_fill_shadow() {
    let mut s = session();
    let (id, row) = instance_with_row(&mut s, "Square", true);
    shadow_row(&mut s, id, row);
    let doc = s.doc().unwrap().doc.clone();
    let baked = vectorcraft_render::effects::bake_document(&doc).expect("the instance is baked");
    let n = baked.node(id).expect("the baked art keeps the instance's id").clone();
    assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
    let shadowed = |i: &vectorcraft_doc::AppearanceItem| i.effects().iter().any(|e| e.id == "stylize.dropShadow");
    let (mut fills, mut strokes) = (0, 0);
    n.walk(&mut |part| {
        fills += part.appearance.items.iter().filter(|i| i.is_fill() && shadowed(i)).count();
        strokes += part.appearance.items.iter().filter(|i| !i.is_fill() && shadowed(i)).count();
    });
    assert_eq!((fills, strokes), (1, 0), "the art's fill carries the shadow");

    let flat = crate::flatten_raster_effects(&doc).expect("the shadow becomes an image");
    let mut image = None;
    flat.node(id).expect("the flattened art keeps the instance's id").walk(&mut |part| {
        if matches!(part.kind, NodeKind::Image(_)) {
            image = part.geometric_bounds();
        }
    });
    let image = image.expect("the shadow is an image");
    assert!(image.x1 >= 165.0, "the image holds the shadow right of the square: {image:?}");
}

#[test]
fn two_fills_and_an_offset_stroke_become_three_paths_that_look_the_same() {
    let mut s = session();
    let id = square(&mut s);
    assert!(!expandable(&s), "a basic appearance has nothing to expand");
    // A second fill on top (half-transparent green) and an outset stroke.
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#00ff00", "opacity": 50}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "item": 1}));
    assert!(expandable(&s));
    let before = render(&s);
    let r = run(&mut s, "effect.expandAppearance", json!({}));
    assert_eq!(r["ids"], json!([id.0]));
    let n = node(&s, id);
    let ch = n.children().expect("a group of the fills and the stroke");
    assert_eq!(ch.len(), 3);
    assert!(ch.iter().all(|c| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && c.appearance.items.len() == 1));
    // In paint order: red fill, the stroke on the path offset 10 pt out (still a 4 pt stroke, which
    // Object › Expand would outline, #3089), the green fill.
    assert!(ch.iter().all(|c| c.appearance.items[0].effects().is_empty()));
    assert!(ch[0].appearance.items[0].is_fill() && !ch[1].appearance.items[0].is_fill() && ch[2].appearance.items[0].is_fill());
    assert_eq!(ch[1].appearance.stroke_width(), 4.0);
    let ring = ch[1].geometric_bounds().unwrap();
    assert!((ring.width() - 120.0).abs() < 0.5, "{ring:?}");
    let ring = ch[1].visual_bounds().unwrap();
    assert!((ring.width() - 124.0).abs() < 0.5, "{ring:?}");
    assert!((ch[2].opacity - 0.5).abs() < 1e-6, "the fill's opacity is the path's own");
    assert!(ch[2].appearance.is_basic());
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "{} pixels differ", differing(&before, &after, 8));
    assert!(!expandable(&s));
    // One undo step.
    run(&mut s, "edit.undo", json!({}));
    assert!(matches!(node(&s, id).kind, NodeKind::Path { .. }));
    assert_eq!(node(&s, id).appearance.items.len(), 3);
}

/// Random in a Transform effect takes its seed from the object's id. The expanded art draws as the
/// canvas drew each of [`random_transforms`]' objects.
#[test]
fn expanded_art_keeps_the_random_transforms_the_canvas_drew() {
    let mut differ = vec![];
    for case in RANDOM_CASES {
        let mut s = session();
        let id = random_transforms(&mut s, case);
        let before = render(&s);
        let r = run(&mut s, "effect.expandAppearance", json!({}));
        differ.push((case, differing(&before, &render(&s), 64)));
        let mut art = node(&s, id);
        // Crop marks: the reply names the group of the object and its marks, then the object.
        if case.ends_with("crop marks") {
            art = (*art.children().unwrap()[0]).clone();
            assert_eq!((&r["ids"][0], &r["ids"][1]), (&json!(id.0), &json!(art.id.0)), "{case}");
        }
        // No object keeps an effect, and in the copies cases every object has a basic appearance:
        // every copy is expanded (its stroke a stroked path of its own, #3089).
        art.walk(&mut |n| {
            let unexpanded = case.ends_with("copies") && !n.appearance.is_basic();
            assert!(n.appearance.effects.is_empty() && !unexpanded, "{case}: {n:?}");
        });
    }
    assert_eq!(differ, RANDOM_CASES.map(|case| (case, 0)));
}

/// The reply lists each object whose appearance expanded once, by the id it has in the document,
/// starting with the selected object. In "group copies" the group's art holds the square with its
/// stroke's effect applied, so the reply names the group alone; the two copies of the square share
/// ids until Expand Appearance gives every object in them an id of its own.
#[test]
fn the_reply_names_each_expanded_copy_by_its_own_id() {
    for case in RANDOM_CASES {
        let mut s = session();
        let id = random_transforms(&mut s, case);
        let r = run(&mut s, "effect.expandAppearance", json!({}));
        let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert_eq!(ids.first(), Some(&id.0), "{case}: {ids:?}");
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{case}: {ids:?}");
        assert!(ids.iter().all(|&i| s.doc().unwrap().doc.node(NodeId(i)).is_some()), "{case}: {ids:?}");
        if case == "group copies" {
            let art = node(&s, id);
            assert_eq!(ids, [id.0], "{case}");
            let copies = art.children().unwrap();
            assert_eq!(copies.len(), 2, "{case}");
            let mut seen = std::collections::HashSet::new();
            let mut repeated = vec![];
            art.walk(&mut |n| {
                if !seen.insert(n.id) {
                    repeated.push(n.id);
                }
            });
            assert!(repeated.is_empty(), "{case}: {repeated:?}");
        }
    }
}

/// A square with a color adjustment and crop marks: the reply names the group of the square and its
/// marks once. The adjusted square has a basic appearance, so the reply does not name it.
#[test]
fn the_reply_names_an_adjusted_object_with_crop_marks_once() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "effect.apply", json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}}));
    run(&mut s, "effect.apply", json!({"effect": "cropMarks", "item": null}));
    let r = run(&mut s, "effect.expandAppearance", json!({}));
    assert!(node(&s, id).children().is_some_and(|c| c.len() > 1));
    assert_eq!(r["ids"], json!([id.0]));
}

#[test]
fn a_shadow_becomes_an_image_under_the_art_and_transparency_stays_on_the_group() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 8, "y": 8, "blur": 2, "opacity": 100}}));
    run(&mut s, "transparency.set", json!({"opacity": 60, "blend": "multiply"}));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!((n.opacity - 0.6).abs() < 1e-6 && n.blend == BlendMode::Multiply);
    assert!(n.appearance.effects.is_empty() && n.appearance.items.is_empty());
    let ch = n.children().unwrap();
    assert_eq!(ch.len(), 3, "the shadow image, the fill, the outlined stroke");
    let NodeKind::Image(im) = &ch[0].kind else { panic!("the shadow is an image: {}", ch[0].kind_label()) };
    assert!(s.doc().unwrap().doc.images.contains_key(&im.key));
    assert!(ch[1..].iter().all(|c| c.opacity == 1.0 && c.appearance.effects.is_empty()));
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 400, "{} pixels differ", differing(&before, &after, 24));
    // The shadow is still there, below and right of the square.
    let p = after.pixel(155, 155);
    assert!(p[0] < 200, "{p:?}");
}

/// The drop shadow of a translucent fill shows through it, and the shadow of an upper fill falls
/// on the fills under it, in Expand Appearance and PDF export as on the canvas: on one fill of a
/// path, on the whole path, under a Multiply fill, on a group's fill, and on each copy a
/// Transform effect makes.
#[test]
fn shadows_show_through_translucent_fills_once_expanded_and_in_pdf() {
    let shadow = json!({"x": 6, "y": 6, "blur": 0, "opacity": 75, "mode": "multiply", "color": "#000000"});
    for case in ["fill", "lower fill", "object", "object, two fills", "multiply", "glow", "group", "group fill", "group fill and group", "copies"] {
        let mut s = session();
        run(&mut s, "document.rasterEffectsSettings", json!({"resolution": 72}));
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 60, "height": 60}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let upper = |s: &mut Session, p: Value| {
            run(s, "paint.setFill", json!({"color": "#2255cc"}));
            run(s, "appearance.addFill", json!({}));
            let top = node(s, id).appearance.items.len() - 1;
            let mut p = p;
            p["index"] = json!(top);
            p["color"] = json!("#ee6633");
            run(s, "appearance.setItem", p);
            top
        };
        let (mut item, mut params) = (json!(null), shadow.clone());
        match case {
            "fill" | "copies" => item = json!(upper(&mut s, json!({"opacity": 55}))),
            "multiply" => item = json!(upper(&mut s, json!({"blend": "multiply"}))),
            "glow" => {
                item = json!(upper(&mut s, json!({"opacity": 40})));
                params = json!({"mode": "normal", "color": "#00ff00", "opacity": 100, "blur": 10});
            }
            "lower fill" => {
                upper(&mut s, json!({"opacity": 55}));
                run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 60}));
                item = json!(0);
            }
            "object, two fills" => {
                upper(&mut s, json!({"opacity": 55}));
                run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 60}));
            }
            "object" | "group" => {
                run(&mut s, "paint.setFill", json!({"color": "#2255cc"}));
                run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 55}));
            }
            _ => {
                run(&mut s, "paint.setFill", json!({"color": "#2255cc"}));
            }
        }
        if case.starts_with("group") {
            let other = run(&mut s, "shape.rectangle", json!({"x": 130, "y": 40, "width": 20, "height": 60}))["id"].clone();
            run(&mut s, "select.set", json!({"ids": [id.0, other]}));
            run(&mut s, "object.group", json!({}));
        }
        if case.starts_with("group fill") {
            run(&mut s, "appearance.addFill", json!({}));
            run(&mut s, "appearance.setItem", json!({"index": 0, "color": "#ee6633", "opacity": 55}));
            item = json!(0);
        }
        let effect = if case == "glow" { "stylize.outerGlow" } else { "stylize.dropShadow" };
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "item": item}));
        if case == "group fill and group" {
            // The group's shadow is cast by its fill's shadow too.
            run(&mut s, "effect.apply", json!({"effect": effect, "params": {"x": 30, "y": 0, "blur": 0, "opacity": 75}}));
        }
        if case == "copies" {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 20, "moveV": 20, "copies": 1}}));
        }
        let before = render(&s);
        let pdf = crate::cmd::rasterfx::export_pdf_with_report(&s.doc().unwrap().doc, &Default::default()).unwrap();
        let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let pdf = vectorcraft_pdf::import(&pdf.bytes).unwrap();
        let pdf = vectorcraft_render::Renderer::new().render(&pdf, 200, 200, craft_geom::Affine::IDENTITY, &opts);
        run(&mut s, "effect.expandAppearance", json!({}));
        assert!(s.doc().unwrap().doc.images.keys().any(|k| k.starts_with("raster-effect")), "{case}: an image of the shadow");
        let after = render(&s);
        for (what, back) in [("expanded", &after), ("PDF", &pdf)] {
            let (inside, want) = (back.pixel(70, 70), before.pixel(70, 70));
            assert!(inside.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) < 6), "{case}, {what}: {inside:?} inside, {want:?} on the canvas");
            let off = differing(&before, back, 24);
            assert!(off < 40, "{case}, {what}: {off} pixels differ");
        }
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(differing(&before, &render(&s), 0), 0, "{case}: undone");
    }
}

/// The blend mode of a brushed stroke over a fill stays on its brush art, off the image of its
/// own shadow.
#[test]
fn a_brushed_strokes_blend_mode_stays_off_its_shadow() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "brush.apply", json!({"name": "Charcoal"}));
    run(&mut s, "appearance.setItem", json!({"index": 1, "blend": "multiply"}));
    let shadow = json!({"x": 6, "y": 6, "blur": 0, "opacity": 75, "mode": "normal"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "item": 1}));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let (mut images, mut multiplied) = (0, 0);
    node(&s, id).walk(&mut |n| {
        images += usize::from(matches!(n.kind, NodeKind::Image(_)));
        if n.blend == BlendMode::Multiply {
            multiplied += 1;
            n.walk(&mut |c| assert!(!matches!(c.kind, NodeKind::Image(_)), "the shadow multiplies with the brush art"));
        }
    });
    assert!(images == 1 && multiplied > 0, "{images} images, {multiplied} multiplied");
    let off = differing(&before, &render(&s), 24);
    assert!(off < 200, "{off} pixels differ");
}

#[test]
fn a_blur_turns_the_object_into_an_image() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "effect.apply", json!({"effect": "blur.gaussian", "params": {"radius": 3}}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Image(_)), "{}", n.kind_label());
    assert!(n.appearance.effects.is_empty());
}

#[test]
fn expanding_a_blur_says_when_an_image_could_not_be_decoded() {
    let mut s = session();
    let cut = place_undecodable_png(&mut s);
    run(&mut s, "effect.apply", json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [cut.0]}));
    let r = run(&mut s, "effect.expandAppearance", json!({"ids": [cut.0]}));
    assert!(warns_undecoded(&r), "{r}");
    assert!(matches!(node(&s, cut).kind, NodeKind::Image(_)));
}

#[test]
fn an_art_brush_becomes_a_group_of_its_art() {
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.line", json!({"x1": 20, "y1": 100, "x2": 180, "y2": 100}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "brush.apply", json!({"name": "Charcoal"}));
    assert!(expandable(&s));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Group { .. }), "{}", n.kind_label());
    let mut brushed = false;
    n.walk(&mut |c| brushed |= vectorcraft_brush::has_brush(c));
    assert!(!brushed, "no brush strokes are left");
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 200, "{} pixels differ", differing(&before, &after, 24));
    run(&mut s, "edit.undo", json!({}));
    assert!(vectorcraft_brush::has_brush(&node(&s, id)));
}

#[test]
fn a_targeted_layer_with_a_fill_expands_into_art_among_its_members() {
    let mut s = session();
    let a = square(&mut s);
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "layer.target", json!({"id": layer.0}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "stroke.set", json!({"item": 0, "weight": 6}));
    assert!(expandable(&s));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let l = node(&s, layer);
    assert!(l.appearance.items.is_empty());
    let ch = l.children().unwrap();
    assert_eq!(ch.len(), 2, "the square, then the layer's stroke above it");
    assert_eq!(ch[0].id, a);
    // The layer's stroke stays a stroke, on a path of its own (#3089).
    let mut six = 0;
    ch[1].walk(&mut |n| {
        assert!(n.appearance.items.iter().all(|i| !i.is_fill()), "{n:?}");
        six += usize::from(n.appearance.stroke_width() == 6.0);
    });
    assert!(six > 0, "the layer's 6 pt stroke: {:?}", ch[1]);
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 200, "{} pixels differ", differing(&before, &after, 8));
}

#[test]
fn type_with_a_shadow_stays_type_and_type_with_its_own_stroke_is_outlined() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 80, "text": "Hi", "size": 48}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, t);
    let ch = n.children().unwrap();
    assert!(matches!(ch[0].kind, NodeKind::Image(_)) && matches!(ch[1].kind, NodeKind::Text(_)));
    // A stroke of its own: outlined glyphs.
    let u = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 160, "text": "Yo", "size": 48}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [u.0]}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let mut text = false;
    node(&s, u).walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    assert!(!text, "the type is outlined");
    assert!(!expandable(&s));
}

#[test]
fn type_with_its_own_stroke_expands_with_its_underline() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 160, "text": "Hi", "size": 48}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "text.setFormat", json!({"underline": true}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "effect.expandAppearance", json!({}));
    // "Hi" has no ink below its baseline (y 160): the pieces reach the bar under it.
    let b = node(&s, t).geometric_bounds().unwrap();
    assert!(b.y1 > 162.0, "{b:?}");
}

#[test]
fn a_blurred_layer_keeps_its_image_as_its_only_member() {
    let mut s = session();
    square(&mut s);
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer.0}));
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    run(&mut s, "effect.apply", json!({"effect": "blur.gaussian"}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let l = node(&s, layer);
    assert!(l.is_layer() && !l.clips() && l.appearance.effects.is_empty());
    let ch = l.children().unwrap();
    assert!(ch.len() == 1 && matches!(ch[0].kind, NodeKind::Image(_)));
}

/// A selected open curve with no fill, stroked in blue with `stroke` (stroke.set's params) and
/// given a Zig Zag (#3089).
fn zig_zag_curve(s: &mut Session, stroke: Value) -> NodeId {
    let id = NodeId(run(s, "path.create", json!({"d": "M 30 100 C 70 40 130 160 170 100"}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"none": true}));
    run(s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(s, "stroke.set", stroke);
    run(s, "effect.apply", json!({"effect": "distort.zigZag", "params": {"size": 8, "ridges": 5, "relative": false}}));
    id
}

#[test]
fn a_stroke_stays_a_stroke_with_its_dashes_arrowheads_alignment_and_width_profile() {
    for stroke in [
        json!({"weight": 4, "cap": "round", "join": "round", "dash": [10, 5]}),
        json!({"weight": 3, "startArrow": "Arrow", "endArrow": "Circle"}),
        json!({"weight": 8, "profile": "lens"}),
        json!({"weight": 6, "align": "inside"}),
    ] {
        let mut s = session();
        let id = zig_zag_curve(&mut s, stroke.clone());
        let was = node(&s, id).appearance.stroke().unwrap().clone();
        let before = render(&s);
        run(&mut s, "effect.expandAppearance", json!({}));
        // The zig-zag is baked into the path, which keeps the very same stroke and no fill: no outline.
        let n = node(&s, id);
        assert!(matches!(n.kind, NodeKind::Path { .. }), "{stroke}: a path, not a group: {:?}", n.kind);
        assert!(n.appearance.effects.is_empty() && n.appearance.is_basic(), "{stroke}");
        assert_eq!(n.appearance.stroke(), Some(&was), "{stroke}: the stroke's attributes stay");
        assert!(n.appearance.fill().is_none_or(|f| f.paint.is_none()), "{stroke}: no fill");
        assert!(n.path_data().unwrap().anchors().count() > 4, "{stroke}: the zig-zag is baked");
        let after = render(&s);
        assert!(differing(&before, &after, 8) < 40, "{stroke}: {} pixels differ", differing(&before, &after, 8));
        assert!(!expandable(&s), "{stroke}: nothing left for Expand Appearance");
    }
}

#[test]
fn several_strokes_become_stroked_paths_in_appearance_order() {
    let mut s = session();
    let id = square(&mut s);
    // [red fill, 4 pt blue stroke, 12 pt green stroke] with a Zig Zag on the object.
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "stroke.set", json!({"item": 2, "weight": 12}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#00ff00"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.zigZag", "params": {"size": 6, "ridges": 4, "relative": false}}));
    let items = node(&s, id).appearance.items.clone();
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, id);
    let ch = n.children().expect("a group of the fill and the two strokes");
    assert_eq!(ch.len(), 3);
    for (c, item) in ch.iter().zip(&items) {
        assert!(matches!(c.kind, NodeKind::Path { .. }) && c.appearance.items.len() == 1, "{:?}", c.kind);
        assert_eq!(&c.appearance.items[0], item, "each piece keeps its own fill or stroke, in appearance order");
    }
    let after = render(&s);
    assert!(differing(&before, &after, 8) < 60, "{} pixels differ", differing(&before, &after, 8));
}

const SHADOW: &str = "stylize.dropShadow";

/// A square that covers the page.
fn backdrop(s: &mut Session) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"none": true}));
    id
}

fn type_at(s: &mut Session, y: f64, text: &str) -> NodeId {
    NodeId(run(s, "text.create", json!({"x": 20, "y": y, "text": text, "size": 72}))["id"].as_u64().unwrap())
}

/// Expanding a clip group keeps the region it clips to, whatever kind of object clips and wherever
/// in it the effect is: a geometry effect is baked into the region, and a shadow, which the
/// clipping path does not paint, makes no image in it.
#[test]
fn a_clipping_path_with_effects_expands_to_the_region_it_clips_to() {
    type Mask = fn(&mut Session, &str) -> NodeId;
    let masks: [(&str, Mask); 5] = [
        ("type", |s, fx| {
            let (art, t) = (backdrop(s), type_at(s, 120.0, "HI"));
            let g = clip(s, t, art);
            apply(s, t, fx);
            g
        }),
        ("type in a group", |s, fx| {
            // The group clips where its members overlap.
            let (art, t, other) = (backdrop(s), type_at(s, 120.0, "HI"), small_square(s, 70.0));
            run(s, "select.set", json!({"ids": [t.0, other.0]}));
            let mask = NodeId(run(s, "object.group", json!({}))["id"].as_u64().unwrap());
            let g = clip(s, mask, art);
            apply(s, t, fx);
            g
        }),
        ("group of type", |s, fx| {
            let (art, t) = (backdrop(s), type_at(s, 120.0, "HI"));
            run(s, "select.set", json!({"ids": [t.0]}));
            let mask = NodeId(run(s, "object.group", json!({}))["id"].as_u64().unwrap());
            let g = clip(s, mask, art);
            apply(s, mask, fx);
            g
        }),
        ("compound path", |s, fx| {
            // The second square is a hole in the first.
            let (art, a, b) = (backdrop(s), square(s), small_square(s, 70.0));
            run(s, "select.set", json!({"ids": [a.0, b.0]}));
            let mask = NodeId(run(s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
            let g = clip(s, mask, art);
            apply(s, mask, fx);
            g
        }),
        ("type that clips a layer", |s, fx| {
            let (_, t) = (backdrop(s), type_at(s, 120.0, "HI"));
            let layer = s.doc().unwrap().doc.layers[0].id;
            run(s, "layer.clippingMask.toggle", json!({"id": layer.0}));
            apply(s, t, fx);
            run(s, "layer.target", json!({"id": layer.0}));
            layer
        }),
    ];
    for (mask, make) in masks {
        for fx in [OFFSET, SHADOW] {
            for command in ["object.expand", "effect.expandAppearance"] {
                let name = format!("{command}, {mask}, {fx}");
                let mut s = session();
                let group = make(&mut s, fx);
                let (want, drawn) = (region(&node(&s, group)), render(&s));
                assert!(want.1 > 0.0, "{name}");
                if node(&s, group).is_layer() {
                    // Object › Expand takes the selected objects, never a layer.
                    if command == "object.expand" {
                        continue;
                    }
                } else {
                    run(&mut s, "select.set", json!({"ids": [group.0]}));
                }
                run(&mut s, command, if command == "object.expand" { json!({"fill": false}) } else { json!({}) });
                let g = node(&s, group);
                assert_same_region(&name, region(&g), want);
                let clip = g.clipping_path().unwrap();
                assert!(!vectorcraft_render::effects::clip_has_effects(clip), "{name}: {clip:?}");
                g.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Image(_)), "{name}: a shadow became an image"));
                let after = render(&s);
                assert!(differing(&drawn, &after, 24) < 60, "{name}: {} pixels differ", differing(&drawn, &after, 24));
                run(&mut s, "edit.undo", json!({}));
                assert!(vectorcraft_render::effects::clip_has_effects(node(&s, group).clipping_path().unwrap()), "{name}: one undo step");
            }
        }
    }
}

/// Type made a clipping path has nothing to expand, and expanding the art it clips leaves it type.
#[test]
fn clipping_type_without_effects_stays_type() {
    let mut s = session();
    let (art, t) = (backdrop(&mut s), type_at(&mut s, 120.0, "HI"));
    let g = clip(&mut s, t, art);
    assert!(!expandable(&s));
    assert!(s.execute("effect.expandAppearance", &json!({})).is_err());

    apply(&mut s, art, OFFSET);
    assert!(expandable(&s));
    let (type_node, want) = (node(&s, t), region(&node(&s, g)));
    run(&mut s, "effect.expandAppearance", json!({"ids": [g.0]}));
    assert_eq!(node(&s, t), type_node);
    assert_same_region("the art alone expanded", region(&node(&s, g)), want);
    assert!(node(&s, art).appearance.effects.is_empty());

    // Object › Expand is not held back for an appearance, and its outlines clip as the type does.
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert!(!crate::cmd::expand::has_appearance(&s));
    run(&mut s, "object.expand", json!({"fill": false}));
    assert_same_region("outlined", region(&node(&s, g)), want);
}

/// An effect of a group around the clip group, or of an instance of a symbol that holds it, expands
/// with the region as the canvas draws it.
#[test]
fn a_clip_group_inside_an_object_with_an_effect_keeps_its_region() {
    for symbol in [false, true] {
        for outer_fx in [OFFSET, SHADOW] {
            for fx in [OFFSET, SHADOW] {
                let name = format!("symbol {symbol}, {outer_fx} around {fx}");
                let mut s = session();
                let (art, t) = (small_square(&mut s, 70.0), type_at(&mut s, 120.0, "HI"));
                clip(&mut s, t, art);
                apply(&mut s, t, fx);
                let outer = if symbol {
                    NodeId(run(&mut s, "symbol.new", json!({"name": "Clipped"}))["id"].as_u64().unwrap())
                } else {
                    NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap())
                };
                apply(&mut s, outer, outer_fx);
                let before = render(&s);
                run(&mut s, "effect.expandAppearance", json!({"ids": [outer.0]}));
                let after = render(&s);
                assert!(differing(&before, &after, 24) < 60, "{name}: {} pixels differ", differing(&before, &after, 24));
                if !symbol {
                    let clip = first_clip(&node(&s, outer)).expect("the clip group");
                    assert!(!vectorcraft_render::effects::clip_has_effects(clip.clipping_path().unwrap()), "{name}");
                }
            }
        }
    }
}

/// A clipping type that paints, with a geometry effect and a shadow: what it paints becomes art
/// beside its region, the fill under the clipped art and the stroke over it, unclipped.
#[test]
fn a_clipping_type_that_paints_expands_to_its_region_and_its_paint() {
    for alone in [false, true] {
        let mut s = session();
        let (art, t) = (small_square(&mut s, 70.0), type_at(&mut s, 120.0, "HI"));
        let g = clip(&mut s, t, art);
        // It stays when the type alone expands.
        apply(&mut s, art, OFFSET);
        run(&mut s, "select.set", json!({"ids": [t.0]}));
        run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
        run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
        apply(&mut s, t, OFFSET);
        apply(&mut s, t, SHADOW);
        let before = render(&s);
        let target = if alone { t } else { g };
        run(&mut s, "effect.expandAppearance", json!({"ids": [target.0]}));
        let after = render(&s);
        assert!(differing(&before, &after, 24) < 120, "alone {alone}: {} pixels differ", differing(&before, &after, 24));
        let n = node(&s, g);
        let (mut images, mut types, mut ids) = (0, 0, vec![]);
        n.walk(&mut |c| {
            images += usize::from(matches!(c.kind, NodeKind::Image(_)));
            types += usize::from(matches!(c.kind, NodeKind::Text(_)));
            ids.push(c.id);
        });
        assert!(images > 0 && types == 0, "alone {alone}: the shadows are images, the type is outlined");
        let count = ids.len();
        ids.sort_unstable_by_key(|id| id.0);
        ids.dedup();
        assert_eq!(ids.len(), count, "alone {alone}: every object has an id of its own");
        assert_eq!(node(&s, art).appearance.effects.len(), usize::from(alone), "alone {alone}");
    }
}

/// Expanding just the clipping path, or just an object in the group that clips, keeps the region
/// and leaves the art it clips and the clip group's own effect as they are.
#[test]
fn a_clipping_path_selected_on_its_own_expands_in_its_clip_group() {
    for grouped in [false, true] {
        for fx in [OFFSET, SHADOW] {
            let mut s = session();
            let (art, t) = (backdrop(&mut s), type_at(&mut s, 120.0, "HI"));
            let mut mask = t;
            if grouped {
                run(&mut s, "select.set", json!({"ids": [t.0]}));
                mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
            }
            let g = clip(&mut s, mask, art);
            for id in [t, art, g] {
                apply(&mut s, id, fx);
            }
            let want = region(&node(&s, g));
            run(&mut s, "select.set", json!({"ids": [t.0]}));
            assert!(expandable(&s), "{grouped} {fx}");
            let r = run(&mut s, "effect.expandAppearance", json!({}));
            assert_eq!(r["ids"], json!([t.0]), "{grouped} {fx}");
            let n = node(&s, g);
            assert_same_region(&format!("{grouped} {fx}"), region(&n), want);
            assert!(!vectorcraft_render::effects::clip_has_effects(n.clipping_path().unwrap()), "{grouped} {fx}");
            assert_eq!((n.appearance.effects.len(), node(&s, art).appearance.effects.len()), (1, 1), "{grouped} {fx}");
        }
    }
}

/// A piece of a clipping path that paints as a group expands with the whole clipping path.
#[test]
fn a_painted_clipping_piece_selected_on_its_own_keeps_its_paint() {
    let mut s = session();
    let art = backdrop(&mut s);
    let piece = square(&mut s);
    run(&mut s, "paint.setFill", json!({"none": true}));
    apply(&mut s, piece, OFFSET);
    let group = s
        .edit("Clip by painted pieces", |d, _| {
            let mask = d.alloc_id();
            d.wrap(&[piece], |children| {
                let mut n = Node::group(mask, children);
                n.extras_mut().clip_pieces = true;
                n
            })?;
            let group = d.alloc_id();
            d.wrap(&[mask, art], |children| Node::new(group, NodeKind::Group { children, clip: true }))?;
            Ok(group)
        })
        .unwrap();
    let (want, before) = (region(&node(&s, group)), render(&s));
    run(&mut s, "select.set", json!({"ids": [piece.0]}));
    assert!(expandable(&s));
    let result = run(&mut s, "effect.expandAppearance", json!({}));
    let inner = first_clip(&node(&s, group)).unwrap();
    assert_same_region("painted piece", region(&inner), want);
    assert!(differing(&before, &render(&s), 8) < 10);
    node(&s, group).walk(&mut |n| assert!(n.appearance.effects.is_empty()));
    let ids = result["ids"].as_array().unwrap();
    assert!(!ids.is_empty());
    for id in ids {
        assert!(s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).is_some());
    }
}

/// Expand Appearance of a clip group whose clipping pieces are a filled and a stroked square, with Crop
/// Marks that each copy carries: the marks of both copies go around the filled square as the Offset Path
/// effect of its fill widens it, and none of the hidden fills that place them is left.
#[test]
fn expanded_clipping_pieces_keep_their_crop_marks_without_the_fills_that_place_them() {
    let mut s = session();
    let art = backdrop(&mut s);
    let filled = square(&mut s);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let stroked = square(&mut s);
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "object.move", json!({"dx": 40, "dy": 0}));
    let group = s
        .edit("Clip by painted pieces", |d, _| {
            let widen = vectorcraft_render::effects::new_effect("path.offsetPath", &json!({"offset": 20})).unwrap();
            for item in d.node_mut(filled).unwrap().appearance.items.iter_mut().filter(|i| i.is_fill()) {
                item.effects_mut().push(widen.clone());
            }
            let mask = d.alloc_id();
            d.wrap(&[filled, stroked], |children| {
                let mut n = Node::group(mask, children);
                n.extras_mut().clip_pieces = true;
                for (id, params) in [("cropMarks", json!({})), ("distort.transform", json!({"rotate": 90, "moveV": 300, "copies": 1}))] {
                    n.appearance.effects.push(vectorcraft_render::effects::new_effect(id, &params).unwrap());
                }
                n
            })?;
            let group = d.alloc_id();
            d.wrap(&[mask, art], |children| Node::new(group, NodeKind::Group { children, clip: true }))?;
            Ok(group)
        })
        .unwrap();
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let (mut marks, mut hidden) = (vec![], 0);
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| {
            if n.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                marks.extend(n.geometric_bounds());
            }
            hidden += n.appearance.items.iter().filter(|i| i.measure_for_marks()).count();
        });
    }
    marks.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    let [first, turned] = marks.as_slice() else { panic!("the marks of both copies: {marks:?}") };
    // The wider fill is 30..170 across and the 4 pt stroke 88..192, and both are within 30..170 down.
    let wider = first.width() - first.height();
    assert!((wider - 22.0).abs() < 1.0, "the marks go around both squares: {first:?}");
    assert!((turned.height() - first.width()).abs() < 1.0 && (turned.width() - first.height()).abs() < 1.0, "{first:?} {turned:?}");
    assert!((turned.center().y - first.center().y - 300.0).abs() < 2.0, "{first:?} {turned:?}");
    assert_eq!(hidden, 0, "no hidden fill is left");
}

/// Clips `art` by a group of clipping pieces with a 1 pt stroke of its own. A group in it holds `pieces`
/// and has a Transform effect with a copy turned by 90°. Returns the clip group and the clipping path.
fn clip_by_turned_pieces(s: &mut Session, pieces: &[NodeId], art: NodeId) -> (NodeId, NodeId) {
    s.edit("Clip by turned pieces", |d, _| {
        let turned = d.alloc_id();
        d.wrap(pieces, |children| {
            let mut n = Node::group(turned, children);
            let copy = vectorcraft_render::effects::new_effect("distort.transform", &json!({"rotate": 90, "copies": 1}));
            n.appearance.effects.push(copy.unwrap());
            n
        })?;
        let mask = d.alloc_id();
        d.wrap(&[turned], |children| {
            let mut n = Node::group(mask, children);
            n.extras_mut().clip_pieces = true;
            let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black, 1.0)));
            n
        })?;
        let group = d.alloc_id();
        d.wrap(&[mask, art], |children| Node::new(group, NodeKind::Group { children, clip: true }))?;
        Ok((group, mask))
    })
    .unwrap()
}

/// How many objects of the document hold a copy of a group to measure in its place.
fn measured_copies(s: &Session) -> usize {
    let mut held = 0;
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| held += usize::from(n.extras().measured_as.is_some()));
    }
    held
}

/// The bounds of each outline in the document with a painted stroke over 3 pt, from left to right. The
/// copies of one path can be the members of a compound path that has the stroke.
fn wide_stroked_outlines(s: &Session) -> Vec<craft_geom::Rect> {
    let mut found = vec![];
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| {
            if !n.appearance.painted_strokes().any(|st| st.width > 3.0) {
                return;
            }
            match &n.kind {
                NodeKind::Path { path, .. } => {
                    found.extend(path.subpaths.iter().filter_map(|sp| craft_geom::PathData::single(sp.clone()).bounds()));
                }
                NodeKind::Compound { children, .. } => found.extend(children.iter().filter_map(|c| c.geometric_bounds())),
                _ => {}
            }
        });
    }
    found.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    found
}

/// Expand Appearance of clipping pieces in a group with a Transform effect, inside a group with a stroke
/// of its own: the copies turn about the center of all the pieces, as on the canvas, and not about that
/// of the filled or the stroked piece. No object keeps the copy of the group that gives that center.
#[test]
fn expanded_copies_of_nested_clipping_pieces_stay_where_the_canvas_draws_them() {
    for whole in [true, false] {
        let mut s = session();
        let art = backdrop(&mut s);
        let filled = square(&mut s);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let stroked = square(&mut s);
        run(&mut s, "paint.setFill", json!({"none": true}));
        run(&mut s, "object.move", json!({"dx": 40, "dy": 0}));
        // Without the rows that have no paint, the fills hold one square and the strokes the other.
        s.edit("Keep the painted rows", |d, _| {
            for id in [filled, stroked] {
                d.node_mut(id).unwrap().appearance.items.retain(|i| !i.paint().is_none());
            }
            Ok(())
        })
        .unwrap();
        let (group, mask) = clip_by_turned_pieces(&mut s, &[filled, stroked], art);
        let before = render(&s);
        let target = if whole { group } else { mask };
        run(&mut s, "select.set", json!({"ids": [target.0]}));
        run(&mut s, "effect.expandAppearance", json!({"ids": [target.0]}));
        let changed = differing(&before, &render(&s), 24);
        assert!(changed < 120, "whole {whole}: {changed} pixels differ");
        let squares = wide_stroked_outlines(&s);
        let [turned, first] = squares.as_slice() else { panic!("whole {whole}: the stroked square and its copy: {squares:?}") };
        // The pieces are 50..190 across and 50..150 down, so their center is (120, 100). The turn takes the
        // center of the stroked square from (140, 100) to (120, 80).
        let moved = turned.center() - first.center();
        assert!((moved - craft_geom::Vec2::new(-20.0, -20.0)).hypot() < 2.5, "whole {whole}: {first:?} {turned:?}");
        assert_eq!(measured_copies(&s), 0, "whole {whole}");
    }
}

/// Clipping pieces that Expand Appearance refuses to expand stay as they were, and none of their groups
/// keeps a copy of itself to measure.
#[test]
fn refused_clipping_pieces_keep_no_copy_to_measure() {
    let (mut s, path) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    run(&mut s, "paint.setFill", json!({"ids": [path.0], "none": true}));
    let art = backdrop(&mut s);
    s.edit("Set the live outline", |d, _| {
        let outline = vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap();
        d.node_mut(path).unwrap().appearance.effects.push(outline);
        Ok(())
    })
    .unwrap();
    let (group, _) = clip_by_turned_pieces(&mut s, &[path], art);
    let before = node(&s, group);
    // The offset square expands, so the command changes the document around the pieces.
    let other = small_square(&mut s, 70.0);
    apply(&mut s, other, OFFSET);
    let out = run(&mut s, "effect.expandAppearance", json!({"ids": [group.0, other.0]}));
    assert_eq!(out["ids"], json!([other.0]));
    assert_eq!(node(&s, group), before);
    assert_eq!(measured_copies(&s), 0);
}

/// A failed clipping path outline stays live, and the clipped art still expands with its group.
#[test]
fn a_clipping_path_with_a_failed_outline_stays_live() {
    for whole in [true, false] {
        let (mut s, path) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
        run(&mut s, "paint.setFill", json!({"ids": [path.0], "none": true}));
        let art = backdrop(&mut s);
        run(&mut s, "select.set", json!({"ids": [path.0]}));
        let mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "object.arrange.bringToFront", json!({}));
        let appearance = node(&s, path).appearance;
        let group = clip(&mut s, mask, art);
        s.edit("Set the live outline", |d, _| {
            let n = d.node_mut(path).unwrap();
            n.appearance = appearance;
            n.appearance.effects.push(vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap());
            Ok(())
        })
        .unwrap();
        let before = node(&s, group);
        let target = if whole { group } else { path };
        let error = s.execute("effect.expandAppearance", &json!({"ids": [target.0]})).unwrap_err();
        assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
        assert_eq!(node(&s, group), before);

        let mask_before = node(&s, mask);
        apply(&mut s, art, OFFSET);
        let art_before = node(&s, art);
        let other = small_square(&mut s, 70.0);
        apply(&mut s, other, OFFSET);
        let out = run(&mut s, "effect.expandAppearance", json!({"ids": [target.0, other.0]}));
        assert_eq!(out["warning"], json!("Expand Appearance left some objects as they were because a stroke is too complex to outline"));
        assert_eq!(node(&s, mask), mask_before);
        if whole {
            assert_eq!(out["ids"], json!([art.0, other.0]));
            assert!(node(&s, art).appearance.effects.is_empty());
        } else {
            assert_eq!(out["ids"], json!([other.0]));
            assert_eq!(node(&s, art), art_before);
        }
    }
}

/// The fills and strokes of a compound path's members do not draw, so their effects are not part of
/// the region, whether the compound path or only the member expands; the member's own effect is.
#[test]
fn a_compound_clipping_path_ignores_its_members_fill_and_stroke_effects_when_expanded() {
    for whole in [false, true] {
        for own_effect in [false, true] {
            let mut s = session();
            let (art, a, b) = (backdrop(&mut s), square(&mut s), small_square(&mut s, 70.0));
            let appearance = node(&s, a).appearance;
            run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
            let mask = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
            let g = clip(&mut s, mask, art);
            let basic = region(&node(&s, g));
            s.edit("Add member effects", |d, _| {
                let member = d.node_mut(a).unwrap();
                member.appearance = appearance;
                for item in &mut member.appearance.items {
                    item.effects_mut().push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 10})).unwrap());
                }
                if own_effect {
                    member.appearance.effects.push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 3})).unwrap());
                }
                Ok(())
            })
            .unwrap();
            let want = region(&node(&s, g));
            if own_effect {
                assert!(want.1 > basic.1);
            } else {
                assert_same_region("item effects are ignored", want, basic);
            }
            let target = if whole { mask } else { a };
            run(&mut s, "effect.expandAppearance", json!({"ids": [target.0]}));
            let n = node(&s, g);
            assert_same_region(&format!("whole {whole}, own effect {own_effect}"), region(&n), want);
            assert!(!vectorcraft_render::effects::clip_has_effects(n.clipping_path().unwrap()));
            if !whole {
                assert!(matches!(node(&s, a).kind, NodeKind::Path { .. }));
            }
        }
    }
}

/// The clip group's own fill paints inside the clip, and still does once a clipping type with a
/// stroke, which is drawn outside it, expands on its own.
#[test]
fn a_clip_groups_own_fill_stays_inside_the_region() {
    let mut s = session();
    let (art, t) = (small_square(&mut s, 70.0), type_at(&mut s, 120.0, "HI"));
    let g = clip(&mut s, t, art);
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(&mut s, "stroke.set", json!({"weight": 6}));
    apply(&mut s, t, OFFSET);
    s.edit("Fill the clip group", |d, _| {
        use vectorcraft_color::{Color, Paint};
        let n = d.node_mut(g).unwrap();
        n.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::from_hex("#00ff00").unwrap()), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({"ids": [t.0]}));
    let after = render(&s);
    assert!(differing(&before, &after, 24) < 60, "{} pixels differ", differing(&before, &after, 24));
    let n = node(&s, g);
    assert!(!n.clips() && n.appearance.items.is_empty());
    assert!(!first_clip(&n).unwrap().appearance.items.is_empty());
}

/// Type with no outline hides the art it clips. The art is still there, and still hidden, once the
/// type expands, whether or not the type has paint.
#[test]
fn a_clipping_type_without_an_outline_goes_on_hiding_the_art() {
    for painted in [false, true] {
        let mut s = session();
        let (art, t) = (backdrop(&mut s), type_at(&mut s, 120.0, " "));
        let g = clip(&mut s, t, art);
        if painted {
            run(&mut s, "select.set", json!({"ids": [t.0]}));
            run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
        }
        apply(&mut s, t, OFFSET);
        let before = render(&s);
        assert_eq!(before.pixel(100, 100), [255, 255, 255, 255], "painted {painted}: the art is hidden");
        run(&mut s, "effect.expandAppearance", json!({"ids": [g.0]}));
        assert_eq!(differing(&before, &render(&s), 0), 0, "painted {painted}");
        let n = node(&s, g);
        assert!(n.clips() && n.children().unwrap()[0].id == art, "painted {painted}: {n:?}");
        assert!(!vectorcraft_render::effects::clip_has_effects(n.clipping_path().unwrap()), "painted {painted}");
        assert!(!expandable(&s), "painted {painted}: nothing is left to expand");
    }
}

/// The painted frame of area type shows outside the clip. With no glyphs in it the frame becomes
/// art of its own, and the art the type hides stays in the document, hidden.
#[test]
fn an_empty_clipping_frame_keeps_its_paint_and_hides_the_art() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let art = backdrop(&mut s);
    let area = json!({"x": 50, "y": 50, "area": {"width": 60, "height": 40}, "text": " "});
    let t = NodeId(run(&mut s, "text.create", area)["id"].as_u64().unwrap());
    let g = clip(&mut s, t, art);
    s.edit("Paint the frame", |d, _| {
        let NodeKind::Text(text) = &mut d.node_mut(t).unwrap().kind else { panic!("area type") };
        text.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        Ok(())
    })
    .unwrap();
    apply(&mut s, t, OFFSET);
    let mut painted = node(&s, g);
    painted.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    painted.appearance.contents_index = Some(0);
    let separated = vectorcraft_render::effects::expand_clipping(&painted).unwrap();
    assert!(separated.appearance.items.is_empty() && separated.appearance.contents_index.is_none());
    assert_eq!(first_clip(&separated).unwrap().appearance, painted.appearance);
    let before = render(&s);
    assert_eq!((before.pixel(80, 70), before.pixel(150, 150)), ([0, 0, 0, 255], [255, 255, 255, 255]));
    run(&mut s, "effect.expandAppearance", json!({"ids": [g.0]}));
    assert!(differing(&before, &render(&s), 8) < 10);
    let inner = first_clip(&node(&s, g)).expect("a clip group in the group of both");
    let (_, clipped) = vectorcraft_doc::split_clipping_path(inner.children().unwrap()).unwrap();
    assert_eq!(clipped.map(|n| n.id).collect::<Vec<_>>(), [art]);
    assert!(!expandable(&s));
    assert!(!node(&s, g).extras().clip_wrapper && inner.extras().clip_wrapper);
    run(&mut s, "select.set", json!({"ids": [inner.id.0]}));
    run(&mut s, "object.clippingMask.release", json!({}));
    let d = &s.doc().unwrap().doc;
    assert!(d.node(inner.id).is_none());
    assert_eq!(d.parent_of(art), Some(g));
}

/// The art in a clip group that clips another is not part of the region: its effects stay.
#[test]
fn the_art_of_a_clip_group_that_clips_keeps_its_effects() {
    let mut s = session();
    let (art, inner_art, t) = (backdrop(&mut s), small_square(&mut s, 60.0), type_at(&mut s, 120.0, "HI"));
    let inner = clip(&mut s, t, inner_art);
    apply(&mut s, t, OFFSET);
    apply(&mut s, inner_art, SHADOW);
    let outer = inner.0 + 1000;
    s.edit("Clip by a clip group", |d, _| {
        d.wrap(&[art, inner], |mut children| {
            children.rotate_right(1);
            Node::new(NodeId(outer), NodeKind::Group { children, clip: true })
        })?;
        Ok(())
    })
    .unwrap();
    let want = region(&node(&s, NodeId(outer)));
    run(&mut s, "effect.expandAppearance", json!({"ids": [outer]}));
    assert_same_region("nested clip group", region(&node(&s, NodeId(outer))), want);
    assert_eq!(node(&s, inner_art).appearance.effects.len(), 1);
    assert!(node(&s, t).appearance.effects.is_empty());
}

/// Outlining clipping type preserves the glyph region and keeps frame paint outside it.
#[test]
fn outlining_empty_clipping_type_keeps_the_art_hidden() {
    use vectorcraft_color::{Color, Paint};

    for command in ["object.expand", "type.createOutlines"] {
        for (painted, text) in [(false, " "), (true, " "), (true, "HI")] {
            let mut s = session();
            let (art, other) = (backdrop(&mut s), small_square(&mut s, 70.0));
            let t = if painted {
                let area = json!({"x": 50, "y": 50, "area": {"width": 60, "height": 40}, "text": text, "size": 18});
                NodeId(run(&mut s, "text.create", area)["id"].as_u64().unwrap())
            } else {
                type_at(&mut s, 120.0, text)
            };
            let g = clip(&mut s, t, art);
            s.edit("Add clipped art", |d, _| {
                d.move_node(other, Some(g), 2)?;
                if painted {
                    let NodeKind::Text(t) = &mut d.node_mut(t).unwrap().kind else { panic!("area type") };
                    t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
                }
                Ok(())
            })
            .unwrap();
            if command == "type.createOutlines" {
                apply(&mut s, t, OFFSET);
            }
            let before = render(&s);
            let want = (text != " ").then(|| region(&node(&s, g)));
            run(&mut s, "select.set", json!({"ids": [g.0]}));
            let result = run(&mut s, command, if command == "object.expand" { json!({"fill": false, "stroke": false}) } else { json!({}) });
            let n = node(&s, g);
            let inner = first_clip(&n).unwrap();
            let (children, path) = (inner.children().unwrap(), inner.clipping_path().unwrap());
            if let Some(want) = want {
                assert_same_region("outlined area type", region(&inner), want);
            } else {
                assert!(path.path_data().is_some_and(|p| p.is_empty()));
            }
            if command == "type.createOutlines" {
                assert!(path.appearance.effects.iter().any(|e| e.id == OFFSET && e.visible));
                let ids = result["ids"].as_array().unwrap();
                assert!(ids.iter().any(|id| id.as_u64() == Some(path.id.0)));
                if painted {
                    assert!(ids.iter().any(|id| id.as_u64() == Some(n.children().unwrap()[0].id.0)));
                }
                let mut seen = std::collections::HashSet::new();
                n.walk(&mut |part| assert!(seen.insert(part.id)));
                assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
            }
            assert!(children.iter().any(|c| c.id == art));
            assert!(children.iter().any(|c| c.id == other));
            assert_eq!(n.clips(), !painted);
            if painted {
                assert_eq!(render(&s).pixel(80, 85), [0, 0, 0, 255]);
            }
            assert!(differing(&before, &render(&s), 8) < 10);
        }
    }
}

/// Locked clipping type without glyphs or frame paint stays locked as the empty clipping path that
/// takes its place.
#[test]
fn outlining_locked_empty_clipping_type_keeps_it_locked() {
    for command in ["object.expand", "type.createOutlines"] {
        let mut s = session();
        let art = backdrop(&mut s);
        let t = type_at(&mut s, 120.0, " ");
        let g = clip(&mut s, t, art);
        s.edit("Lock the type", |d, _| {
            d.node_mut(t).unwrap().locked = true;
            Ok(())
        })
        .unwrap();
        run(&mut s, "select.set", json!({"ids": [g.0]}));
        run(&mut s, command, if command == "object.expand" { json!({"fill": false, "stroke": false}) } else { json!({}) });
        let inner = first_clip(&node(&s, g)).unwrap();
        let path = inner.clipping_path().unwrap();
        assert!(path.path_data().is_some_and(|p| p.is_empty()), "{command}: {}", path.kind_label());
        assert!(path.locked, "{command}");
        assert!(!node(&s, art).locked, "{command}");
    }
}

/// Locked area type with frame paint and a geometry effect in a selected group stays locked as its
/// art, and the frame and outlines in that art are unlocked.
#[test]
fn expanding_locked_framed_type_locks_only_its_art() {
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let area = json!({"x": 50, "y": 50, "area": {"width": 60, "height": 40}, "text": "HI", "size": 18});
    let t = NodeId(run(&mut s, "text.create", area)["id"].as_u64().unwrap());
    apply(&mut s, t, OFFSET);
    let other = small_square(&mut s, 150.0);
    run(&mut s, "select.set", json!({"ids": [t.0, other.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    s.edit("Frame paint and lock", |d, _| {
        let n = d.node_mut(t).unwrap();
        n.locked = true;
        let NodeKind::Text(t) = &mut n.kind else { panic!("area type") };
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let art = node(&s, t);
    assert!(art.locked, "{}", art.kind_label());
    let mut leaves = 0;
    for c in art.children().unwrap() {
        c.walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::Text(_)), "the type is outlined");
            leaves += usize::from(c.children().is_none());
            assert!(!c.locked, "unlocking the art unlocks the frame and outlines");
        });
    }
    assert!(leaves >= 2, "{leaves} pieces");
}

/// The outlines of clipping type with a fill and a stroke go on painting them: the fill under the
/// clipped art, the stroke over it.
#[test]
fn outlining_painted_clipping_type_keeps_its_paint() {
    use vectorcraft_color::{Color, Paint};

    for (command, params) in [("type.createOutlines", json!({})), ("object.expand", json!({"fill": true, "stroke": true}))] {
        for (frame, uneven, offset) in [(false, false, false), (true, false, false), (false, true, false), (true, true, true)] {
            let mut s = session();
            let art = NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 85, "width": 200, "height": 20}))["id"].as_u64().unwrap());
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            let t = if frame {
                let area = json!({"x": 10, "y": 30, "area": {"width": 180, "height": 160}, "text": "HI", "size": 72});
                NodeId(run(&mut s, "text.create", area)["id"].as_u64().unwrap())
            } else {
                type_at(&mut s, 120.0, "HI")
            };
            let g = clip(&mut s, t, art);
            s.edit("Paint the type", |d, _| {
                let n = d.node_mut(t).unwrap();
                if offset {
                    n.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
                    n.appearance.items[0].effects_mut().push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 3})).unwrap());
                }
                let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
                if uneven {
                    t.xf *= craft_geom::Affine::scale_non_uniform(1.25, 0.8);
                }
                for r in &mut t.runs {
                    r.style.fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
                    (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 3.0);
                }
                if frame {
                    t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0)));
                }
                Ok(())
            })
            .unwrap();
            let before = render(&s);
            let want = region(&node(&s, g));
            run(&mut s, command, params.clone());
            let n = node(&s, g);
            let inner = first_clip(&n).unwrap();
            assert_same_region(command, region(&inner), want);
            n.walk(&mut |part| assert!(!matches!(part.kind, NodeKind::Text(_))));
            let moved = differing(&before, &render(&s), 8);
            // A stroke drawn as a filled outline antialiases its edges differently in a few pixels.
            assert!(moved < 40, "{command}, frame {frame}, uneven {uneven}, offset {offset}: {moved} pixels");
        }
    }
}

/// The outlines of clipping type with an Outline Stroke effect without a width keep the 6 pt strokes
/// that the effect takes, in the region and in the fill that covers it.
#[test]
fn outlining_clipping_type_keeps_the_strokes_that_outline_stroke_takes() {
    use craft_geom::Shape;
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let (art, t) = (backdrop(&mut s), type_at(&mut s, 120.0, "HI"));
    let g = clip(&mut s, t, art);
    apply(&mut s, t, "path.outlineStroke");
    s.edit("Paint the type", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(t).unwrap().kind else { panic!("type") };
        for r in &mut t.runs {
            r.style.fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
            (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 6.0);
        }
        Ok(())
    })
    .unwrap();
    let want = region(&node(&s, g));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "type.createOutlines", json!({}));
    let inner = first_clip(&node(&s, g)).unwrap();
    inner.walk(&mut |part| assert!(!matches!(part.kind, NodeKind::Text(_))));
    assert_same_region("the region", region(&inner), want);
    let (fill, _) = vectorcraft_render::effects::clip_outline(&inner.children().unwrap()[0]).unwrap();
    assert_same_region("the fill", (fill.bounding_box(), fill.area().abs()), want);
}

/// Clipping type's stroke stays outside its glyph region after geometry effects.
#[test]
fn outlining_uneven_clipping_type_with_offset_keeps_its_region() {
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let (art, t) = (backdrop(&mut s), type_at(&mut s, 120.0, "HI"));
    let g = clip(&mut s, t, art);
    apply(&mut s, t, OFFSET);
    s.edit("Scale and stroke the type", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(t).unwrap().kind else { panic!("type") };
        t.xf *= craft_geom::Affine::scale_non_uniform(1.25, 0.8);
        for r in &mut t.runs {
            (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 12.0);
        }
        Ok(())
    })
    .unwrap();
    let mut unstroked = node(&s, g);
    let at = unstroked.clipping_path_index().unwrap();
    let clipping = std::sync::Arc::make_mut(&mut unstroked.children_mut().unwrap()[at]);
    let NodeKind::Text(t) = &mut clipping.kind else { panic!("type") };
    for r in &mut t.runs {
        r.style.stroke = Paint::None;
    }
    let want = region(&unstroked);
    assert_same_region("live stroked type", region(&node(&s, g)), want);
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "type.createOutlines", json!({}));
    let outlined = first_clip(&node(&s, g)).unwrap();
    assert_same_region("outlined stroked type", region(&outlined), want);
}

/// Hidden type that clips paints nothing, and its outlines paint nothing either.
#[test]
fn outlining_hidden_clipping_type_paints_nothing() {
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let (art, t) = (small_square(&mut s, 70.0), type_at(&mut s, 120.0, "HI"));
    clip(&mut s, t, art);
    s.edit("Paint and hide the type", |d, _| {
        let n = d.node_mut(t).unwrap();
        n.visible = false;
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 12.0);
        }
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "type.createOutlines", json!({}));
    assert!(s.doc().unwrap().doc.node(t).is_none());
    let moved = differing(&before, &render(&s), 8);
    assert!(moved < 10, "{moved} pixels");
}

/// The stroke of type that clips a clip group used as a clipping path itself is not drawn, and its
/// outline does not join the region.
#[test]
fn outlining_type_in_a_nested_clip_group_keeps_the_outer_region() {
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let (outer_art, inner_art) = (backdrop(&mut s), backdrop(&mut s));
    let t = type_at(&mut s, 120.0, "HI");
    let inner = clip(&mut s, t, inner_art);
    run(&mut s, "select.set", json!({"ids": [outer_art.0, inner.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    s.edit("Clip by the clip group, and paint the type", |d, _| {
        d.move_node(inner, Some(g), 0)?;
        d.node_mut(g).unwrap().set_clips(true);
        let NodeKind::Text(t) = &mut d.node_mut(t).unwrap().kind else { panic!("type") };
        t.xf *= craft_geom::Affine::scale_non_uniform(1.25, 0.8);
        for r in &mut t.runs {
            (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 12.0);
        }
        Ok(())
    })
    .unwrap();
    let (before, want) = (render(&s), region(&node(&s, g)));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "type.createOutlines", json!({}));
    assert!(s.doc().unwrap().doc.node(t).is_none());
    assert_same_region("nested clip group", region(&node(&s, g)), want);
    assert!(differing(&before, &render(&s), 8) < 10);
}

/// A marked path inside a clipping region can expand when selected directly.
#[test]
fn marked_member_of_clipping_region_expands_directly() {
    let mut s = session();
    let (art, member) = (backdrop(&mut s), square(&mut s));
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    let mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let g = clip(&mut s, mask, art);
    apply(&mut s, member, OFFSET);
    s.edit("Mark clipping member", |d, _| {
        d.node_mut(member).unwrap().set_clipping_path(true);
        Ok(())
    })
    .unwrap();
    let want = region(&node(&s, g));
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    assert!(expandable(&s));
    run(&mut s, "effect.expandAppearance", json!({}));
    assert!(node(&s, member).appearance.effects.is_empty());
    assert_same_region("marked member", region(&node(&s, g)), want);
}

/// A marked clipping path's fill effects stay live and do not enable Object Expand.
#[test]
fn object_expand_info_ignores_kept_clipping_fill_effects() {
    let mut s = session();
    let (art, mask) = (backdrop(&mut s), backdrop(&mut s));
    let g = clip(&mut s, mask, art);
    s.edit("Add kept clipping fill effect", |d, _| {
        for id in [art, mask] {
            let n = d.node_mut(id).unwrap();
            if let NodeKind::Path { live, .. } = &mut n.kind {
                *live = None;
            }
        }
        let n = d.node_mut(mask).unwrap();
        n.set_clipping_path(true);
        n.appearance = vectorcraft_doc::Appearance::default_art().into();
        n.appearance.items.retain(|item| item.is_fill());
        n.appearance.items[0].effects_mut().push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 3})).unwrap());
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!(info["object"], json!(false));
    assert_eq!(info["appearance"], json!(false));
}

/// Object Expand counts a fill effect on a compound clipping path and keeps its region.
#[test]
fn object_expand_bakes_a_compound_clipping_fill_effect() {
    let mut s = session();
    let (art, a, b) = (backdrop(&mut s), square(&mut s), small_square(&mut s, 70.0));
    let appearance = node(&s, a).appearance;
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let mask = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    let g = clip(&mut s, mask, art);
    s.edit("Add clipping fill effect", |d, _| {
        let n = d.node_mut(mask).unwrap();
        n.appearance = appearance;
        n.appearance.items.retain(|item| item.is_fill());
        for item in &mut n.appearance.items {
            item.effects_mut().push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 3})).unwrap());
        }
        Ok(())
    })
    .unwrap();
    let want = region(&node(&s, g));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!(info["object"], json!(true));
    assert_eq!(info["appearance"], json!(true));
    run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
    let n = node(&s, g);
    assert_same_region("fill effect", region(&n), want);
    assert!(!vectorcraft_render::effects::clip_has_effects(n.clipping_path().unwrap()));
}

/// Expand Appearance of an object with two 3D effects gives the art of the first one alone, and the crop
/// marks listed before a Transform effect that makes a copy go around both copies of it.
#[test]
fn expanding_two_3d_effects_draws_the_first_and_marks_each_copy() {
    /// Adds the boxes of the crop mark lines in `n` to `marks`, and those of its other paths to `faces`.
    fn collect(n: &Node, marks: &mut Vec<craft_geom::Rect>, faces: &mut Vec<craft_geom::Rect>) {
        let is_marks = n.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME);
        if is_marks {
            marks.extend(n.children().into_iter().flatten().filter_map(|line| line.geometric_bounds()));
            return;
        }
        if matches!(n.kind, NodeKind::Path { .. }) {
            faces.extend(n.geometric_bounds());
        }
        n.children().into_iter().flatten().for_each(|c| collect(c, marks, faces));
    }

    let expanded = |depths: &[f64]| {
        let mut s = session();
        let id = square(&mut s);
        let solid = |depth: &f64| {
            let params = json!({"depth": depth, "rotationX": 0, "rotationY": 30, "rotationZ": 0, "render": {"mode": "shaded"}});
            ("threeD.extrude", params)
        };
        let mut effects = vec![("cropMarks", json!({}))];
        effects.extend(depths.iter().map(solid));
        effects.push(("distort.transform", json!({"moveV": 300, "copies": 1})));
        s.edit("Add the effects", |d, _| {
            for (effect, params) in &effects {
                d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_render::effects::new_effect(effect, params).unwrap());
            }
            Ok(())
        })
        .unwrap();
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        let (mut marks, mut faces, mut live) = (vec![], vec![], 0);
        for l in &s.doc().unwrap().doc.layers {
            l.walk(&mut |n| live += n.appearance.effects.len());
            collect(l, &mut marks, &mut faces);
        }
        assert_eq!(live, 0, "{depths:?}: no effect is left");
        (marks, faces)
    };
    let (_, first) = expanded(&[60.0]);
    // The front of the art, 104 pt wide with its stroke, and its 60 pt deep side, both turned by 30 degrees.
    let original = first.iter().filter(|r| r.y1 < 250.0).copied().reduce(|a, b| a.union(b)).unwrap();
    let turned = 30f64.to_radians();
    assert!((original.width() - 104.0 * turned.cos() - 60.0 * turned.sin()).abs() < 0.01, "the front and the side show: {original:?}");
    let (marks, faces) = expanded(&[60.0, 200.0]);
    assert_eq!(marks.len(), 16, "8 lines around each of the two copies: {marks:?}");
    // The last 8 lines are around the original, and the others are 300 pt below them.
    let (copy, original) = marks.split_at(8);
    let apart = copy.iter().zip(original).map(|(c, o)| c.origin() - o.origin() - craft_geom::Vec2::new(0.0, 300.0));
    assert_eq!(apart.filter(|by| by.hypot() > 1e-6).count(), 0, "{copy:?} {original:?}");
    assert_eq!(faces.len(), first.len(), "as many paths as with the first effect alone");
    let corners = |r: &craft_geom::Rect| [craft_geom::Point::new(r.x0, r.y0), craft_geom::Point::new(r.x1, r.y1)];
    let far = |a: &craft_geom::Rect, b: &craft_geom::Rect| corners(a).iter().zip(corners(b)).any(|(p, q)| (*p - q).hypot() > 1e-6);
    let differ = faces.iter().zip(&first).filter(|(a, b)| far(a, b));
    assert_eq!(differ.count(), 0, "{faces:?}, not {first:?}");
}
