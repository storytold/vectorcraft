//! Pathfinder panel › compound shapes (`object.compoundShape.*`): Make Compound Shape in each
//! shape mode, a member's mode, Release, Expand, Undo, saving and exporting; blends, envelopes and
//! warped objects as members.

use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::{Node, ShapeMode};
use vectorcraft_render::effects;

use crate::*;

include!("support/compound_shape.rs");

/// The area a path or compound path fills.
fn node_area(n: &Node) -> f64 {
    area(&crate::cmd::pathops::node_path(n).unwrap().0)
}

/// A compound shape refuses a new clipping mask and can release one it already has.
#[test]
fn layer_clipping_toggle_refuses_to_mask_a_compound_shape_and_can_release_it() {
    let (mut s, _, front) = two_squares();
    let id = make(&mut s, "add");
    let params = json!({"id": id.0});
    let command = "layer.clippingMask.toggle";
    let paint = node(&s, front).appearance.items.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let err = s.execute(command, &params).unwrap_err();
    let message = format!("Cannot clip GroupItem {}: {} is a compound shape, which draws the shapes of its members only", id.0, id.0);
    assert_eq!(err.to_string(), message);
    let batch = json!({"commands": [{"command": command, "params": params}]});
    assert!(s.execute("command.batch", &batch).unwrap_err().to_string().contains(&message));
    assert!(!node(&s, id).clips());
    assert_eq!(node(&s, front).appearance.items, paint);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(front).unwrap().set_clipping_path(true);
    d.node_mut(id).unwrap().set_clips(true);
    assert_eq!(node(&s, id).clipping_path().map(|path| path.id), Some(front));
    assert_eq!(run(&mut s, command, params)["clip"], false);
    assert!(!node(&s, id).clips());
    assert!(!node(&s, front).is_clipping_path());
}

/// Make Compound Shape (Alt-clicking a Shape Mode gives its mode) keeps both squares as members in
/// the mode, takes the paint of the topmost member not subtracting, draws the area the modes make,
/// and Expand turns it into that area as one path; Undo brings each step back.
#[test]
fn make_and_expand_each_shape_mode() {
    for (mode, want, fill, kind) in [
        ("add", 15_000.0, Color::rgb(0.0, 0.0, 1.0), "Path"),
        ("subtract", 5_000.0, Color::rgb(1.0, 0.0, 0.0), "Path"),
        ("intersect", 5_000.0, Color::rgb(0.0, 0.0, 1.0), "Path"),
        ("exclude", 10_000.0, Color::rgb(0.0, 0.0, 1.0), "Compound Path"),
    ] {
        let (mut s, back, front) = two_squares();
        let before = s.doc().unwrap().doc.clone();
        let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": mode}))["id"].as_u64().unwrap());
        assert_eq!(selected(&s), vec![id]);
        let shape = node(&s, id);
        assert!(shape.is_compound_shape(), "{mode}");
        assert_eq!(shape.kind_label(), "Compound Shape");
        let members: Vec<NodeId> = shape.children().unwrap().iter().map(|m| m.id).collect();
        assert_eq!(members, vec![back, front], "the members, in their stacking order");
        assert!(shape.children().unwrap().iter().all(|m| m.extras().shape_mode.name() == mode));
        assert_eq!(shape.appearance.fill_paint().color(), Some(fill), "{mode}");
        let drawn = effects::compound_shape_area(None, &shape, None).unwrap();
        assert!((area(&drawn) - want).abs() < 0.5, "{mode}: {}", area(&drawn));
        // Expand: the path, or compound path, of the area, painted as the compound shape.
        let made = run(&mut s, "object.compoundShape.expand", json!({}));
        let path = NodeId(made["ids"][0].as_u64().unwrap());
        let n = node(&s, path);
        assert_eq!(n.kind_label(), kind, "{mode}");
        assert!((node_area(&n) - want).abs() < 0.5, "{mode}");
        assert_eq!(n.appearance.fill_paint().color(), Some(fill));
        assert_eq!(selected(&s), vec![path]);
        assert!(s.doc().unwrap().doc.node(back).is_none() && s.doc().unwrap().doc.node(id).is_none());
        run(&mut s, "edit.undo", json!({}));
        assert!(node(&s, id).is_compound_shape());
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc.layers, before.layers, "{mode}: Undo leaves the squares as they were");
    }
}

/// A member selected (Direct Selection) takes the mode of the Shape Mode clicked; the area follows,
/// and Undo puts the mode back. Release and Expand act on the compound shape it is in.
#[test]
fn a_selected_member_takes_a_shape_mode() {
    let (mut s, _, front) = two_squares();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [front.0]}));
    assert_eq!(cmd::selected_member_modes(&s), vec![ShapeMode::Add]);
    run(&mut s, "object.compoundShape.setMode", json!({"mode": "intersect"}));
    assert_eq!(cmd::selected_member_modes(&s), vec![ShapeMode::Intersect]);
    assert!((area(&effects::compound_shape_area(None, &node(&s, id), None).unwrap()) - 5_000.0).abs() < 0.5);
    // The same mode again is no edit.
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.compoundShape.setMode", json!({"mode": "intersect"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(s.execute("object.compoundShape.setMode", &json!({"mode": "divide"})).is_err());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, front).extras().shape_mode, ShapeMode::Add);
    run(&mut s, "select.set", json!({"ids": [front.0]}));
    let made = run(&mut s, "object.compoundShape.expand", json!({}));
    assert!((node_area(&node(&s, NodeId(made["ids"][0].as_u64().unwrap()))) - 15_000.0).abs() < 0.5);
}

/// The Shape Modes and Pathfinders take a compound shape as the area it draws.
#[test]
fn pathfinder_operations_take_the_area() {
    let (mut s, _, _) = two_squares();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
    let r = NodeId(run(&mut s, "shape.rectangle", json!({"x": 200, "y": 0, "width": 50, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0, r.0]}));
    let out = run(&mut s, "object.pathfinder.unite", json!({}));
    let n = node(&s, NodeId(out["ids"][0].as_u64().unwrap()));
    assert!((node_area(&n) - 10_000.0).abs() < 0.5, "the 50 × 100 area and the 50 × 100 rectangle: {}", node_area(&n));
}

/// A compound shape made with another in front takes that one's fills and strokes, without the
/// stroke that an Outline effect on the front one gives its outlines. When a Crop effect leaves
/// nothing of the front one, the square behind it gives the paint.
#[test]
fn a_compound_shape_takes_the_paint_of_a_member_shape_with_a_pathfinder_effect() {
    let paints = |effect: Option<&str>| {
        let (mut s, _, _) = two_squares();
        let inner = make(&mut s, "add");
        if let Some(id) = effect {
            let effect = vectorcraft_doc::Effect { id: id.into(), params: json!({}), visible: true };
            std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(inner).unwrap().appearance.effects.push(effect);
        }
        let back = square(&mut s, 200.0, "#00ff00");
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [back.0, inner.0]}));
        let outer = make(&mut s, "add");
        [outer, inner, back].map(|id| node(&s, id).appearance.items.clone())
    };
    for effect in [None, Some("pathfinder.outline")] {
        let [outer, front, back] = paints(effect);
        assert_eq!(outer, front, "{effect:?}");
        assert_ne!(outer, back, "{effect:?}");
    }
    let [outer, _, back] = paints(Some("pathfinder.crop"));
    assert_eq!(outer, back);
}

/// A compound shape with an Outline effect in the art of a symbol instance also gives its own fills
/// and strokes, without the stroke of the outlines. One that Crop leaves nothing of gives none there,
/// nor in an envelope.
#[test]
fn a_compound_shape_takes_the_own_paint_of_a_shape_in_a_symbol() {
    for (effect, wrap, emptied) in [
        ("pathfinder.outline", "symbol.new", false),
        ("pathfinder.crop", "symbol.new", true),
        ("pathfinder.crop", "object.envelope.makeWithMesh", true),
    ] {
        let (mut s, _, _) = two_squares();
        let inner = make(&mut s, "add");
        let e = vectorcraft_doc::Effect { id: effect.into(), params: json!({}), visible: true };
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(inner).unwrap().appearance.effects.push(e);
        let own = node(&s, inner).appearance.items.clone();
        run(&mut s, wrap, json!({}));
        let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        let back = square(&mut s, 200.0, "#00ff00");
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [back.0, group.0]}));
        let outer = make(&mut s, "add");
        let want = if emptied { node(&s, back).appearance.items.clone() } else { own };
        assert_eq!(node(&s, outer).appearance.items, want, "{effect} inside {wrap}");
    }
}

/// Make Compound Shape takes the same paint from a front compound shape in a symbol instance as from
/// the shape itself: no fill or stroke when it has none, and a gradient that has no place of its own.
#[test]
fn a_compound_shape_in_a_symbol_gives_the_paint_it_gives_outside() {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};
    let gradient = AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))));
    let paint = |items: &[AppearanceItem], effect: &str, in_operation: bool, in_symbol: bool| {
        // Two squares apart, so that the effect leaves several shapes. Their box is a square: a new symbol
        // stretches its art to one, and an uneven stretch gives a gradient a place.
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300}));
        let squares = [square(&mut s, 0.0, "#ff0000"), rect(&mut s, 150.0, 150.0, 100.0, 100.0)];
        run(&mut s, "select.set", json!({"ids": squares.map(|id| id.0)}));
        let add_effect = |s: &mut Session, id: NodeId, effect: &str| {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.node_mut(id).unwrap().appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
        };
        let group = |s: &mut Session| NodeId(run(s, "object.group", json!({}))["id"].as_u64().unwrap());
        let mut front = make(&mut s, "add");
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(front).unwrap().appearance.items = items.to_vec();
        add_effect(&mut s, front, effect);
        if in_operation {
            front = group(&mut s);
            add_effect(&mut s, front, "pathfinder.divide");
        }
        if in_symbol {
            run(&mut s, "symbol.new", json!({}));
            front = group(&mut s);
        }
        let back = square(&mut s, 300.0, "#00ff00");
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
        let outer = make(&mut s, "add");
        node(&s, outer).appearance.items.clone()
    };
    for effect in ["pathfinder.divide", "pathfinder.outline"] {
        for items in [vec![], vec![gradient.clone()]] {
            for in_symbol in [false, true] {
                assert_eq!(paint(&items, effect, false, in_symbol), items, "{effect}, in a symbol: {in_symbol}");
            }
        }
        // So it does when the shape is in a group with a Pathfinder effect.
        let items = [gradient.clone()];
        let outside = paint(&items, effect, true, false);
        assert_eq!(paint(&items, effect, true, true), outside, "{effect}, in a group and a symbol");
    }
}

/// A bar (0–100 across, 10–30 down) behind a blend of two 20 pt squares at 0 and 80 (0–20 down)
/// with one step between them, both selected → (session, bar, blend).
fn bar_and_blend() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 80.0, 0.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
    (s, bar, blend)
}

/// A blend is a member as its steps: the area takes each step in its shape mode, follows a change
/// of the blend's steps, survives a save, and Expand turns it into that area; Release gives the
/// blend back as a blend.
#[test]
fn a_blend_is_a_member_as_its_steps() {
    // Each square covers 20 × 10 of the bar; five squares 20 apart cover all 100 of it.
    for (mode, want, more) in [("add", 2_600.0, 3_000.0), ("subtract", 1_400.0, 1_000.0)] {
        let (mut s, bar, blend) = bar_and_blend();
        let id = make(&mut s, mode);
        let members: Vec<NodeId> = node(&s, id).children().unwrap().iter().map(|m| m.id).collect();
        assert_eq!(members, vec![bar, blend]);
        assert!((drawn(&s, id) - want).abs() < 0.5, "{mode}: {}", drawn(&s, id));
        run(&mut s, "select.set", json!({"ids": [blend.0]}));
        run(&mut s, "object.blend.options", json!({"spacing": "steps", "value": 3}));
        assert!((drawn(&s, id) - more).abs() < 0.5, "{mode}, three steps: {}", drawn(&s, id));
        let doc = s.doc().unwrap().doc.clone();
        let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
        assert_eq!(back.node(id), doc.node(id));
        assert!((area(&effects::compound_shape_area(None, back.node(id).unwrap(), None).unwrap()) - more).abs() < 0.5);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let made = run(&mut s, "object.compoundShape.expand", json!({}));
        assert!((node_area(&node(&s, NodeId(made["ids"][0].as_u64().unwrap()))) - more).abs() < 0.5, "{mode}");
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.compoundShape.release", json!({}));
        assert_eq!(selected(&s), vec![bar, blend]);
        assert!(matches!(node(&s, blend).kind, NodeKind::Blend { .. }), "{mode}: still a blend");
    }
}

/// An object with a warp is a member as it draws: the area follows the warp's bend, and Release
/// gives the object back with its warp.
#[test]
fn a_warped_object_is_a_member_as_it_draws() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let r = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "effect.apply", json!({"effect": "warp.bulge", "params": {"bend": 50}}));
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [r.0, dot.0]}));
    let id = make(&mut s, "add");
    // The rectangle as the canvas draws it.
    let warped = |s: &Session| {
        let n = node(s, r);
        let (path, _) = crate::cmd::pathops::node_path(&n).unwrap();
        let bounds = craft_geom::Shape::bounding_box(&path.to_bezpath());
        area(&effects::apply_geometry_with(&n.appearance.effects, &path, bounds, &effects::GeomContext::of(&n)))
    };
    let bulged = warped(&s);
    assert!((bulged - 5_000.0).abs() > 100.0, "the warp changes the area: {bulged}");
    assert!((drawn(&s, id) - (bulged + 100.0)).abs() < 1.0, "{} vs {}", drawn(&s, id), bulged + 100.0);
    run(&mut s, "effect.setParams", json!({"ids": [r.0], "index": 0, "item": null, "params": {"bend": -50}}));
    let pinched = warped(&s);
    assert!((pinched - bulged).abs() > 100.0, "{pinched} vs {bulged}");
    assert!((drawn(&s, id) - (pinched + 100.0)).abs() < 1.0, "{} vs {}", drawn(&s, id), pinched + 100.0);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.compoundShape.release", json!({}));
    assert_eq!(selected(&s), vec![r, dot]);
    assert_eq!(node(&s, r).appearance.effects.first().map(|e| e.id.as_str()), Some("warp.bulge"), "it keeps its warp");
}

/// Symbol instances count as their symbols' art: a blend of two instances is a member as its
/// steps and gives the compound shape their paint, an envelope around an instance is a member as
/// its distorted art, and an instance inside a group as its art; Expand makes the same area.
#[test]
fn symbol_instances_in_members_count_as_their_art() {
    for (mode, want) in [("add", 2_600.0), ("subtract", 1_400.0)] {
        let (mut s, a) = dot_symbol();
        let b = NodeId(run(&mut s, "symbol.place", json!({"name": "Dot", "x": 90, "y": 10}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
        let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [bar.0]}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
        let id = make(&mut s, mode);
        assert!((drawn(&s, id) - want).abs() < 0.5, "blend, {mode}: {}", drawn(&s, id));
        if mode == "add" {
            assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "the blend's paint");
        }
        assert!((expanded(&mut s, id) - want).abs() < 0.5, "expanded, {mode}");
    }
    let (mut s, _) = dot_symbol();
    let env = NodeId(run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [env.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "envelope: {}", drawn(&s, id));
    // The corner at (20, 20) moved 20 to the right: a trapezoid of (20 + 40) / 2 × 20.
    let NodeKind::Envelope { kind, .. } = node(&s, env).kind else { panic!("an envelope") };
    let vectorcraft_doc::live::EnvelopeKind::Mesh { points, .. } = *kind else { panic!("a mesh envelope") };
    let index = points.iter().position(|p| (p.x - 20.0).abs() < 1e-6 && (p.y - 20.0).abs() < 1e-6).unwrap();
    run(&mut s, "object.envelope.setMeshPoint", json!({"id": env.0, "index": index, "x": 40, "y": 20}));
    assert!((drawn(&s, id) - 700.0).abs() < 1.0, "envelope, distorted: {}", drawn(&s, id));
    assert!((expanded(&mut s, id) - 700.0).abs() < 1.0, "envelope, expanded");
    let (mut s, _) = dot_symbol();
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "group: {}", drawn(&s, id));
    assert!((expanded(&mut s, id) - 500.0).abs() < 1.0, "group, expanded");
}

/// The 20 pt square symbol "Dot", a symbol "Ring" whose art is an instance of "Dot" and a symbol
/// "Halo" whose art is an instance of "Ring", with an instance of "Halo" in the square's place →
/// (session, the instance of "Halo").
fn halo_symbol() -> (Session, NodeId) {
    let (mut s, dot) = dot_symbol();
    let ring = NodeId(run(&mut s, "symbol.new", json!({"name": "Ring", "ids": [dot.0]}))["id"].as_u64().unwrap());
    let halo = NodeId(run(&mut s, "symbol.new", json!({"name": "Halo", "ids": [ring.0]}))["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    for (outer, inner) in [("Halo", "Ring"), ("Ring", "Dot")] {
        let Some(sym) = d.symbols.iter().find(|x| x.name == outer) else { panic!("the symbol {outer}") };
        let mut holds = false;
        sym.art.walk(&mut |c| holds |= matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == inner));
        assert!(holds, "{outer} holds an instance of {inner}");
    }
    (s, halo)
}

/// Instances of a symbol whose art holds instances of other symbols, nested three deep, count as
/// the innermost symbol's art: in a blend and inside a group.
#[test]
fn nested_symbol_instances_in_members_count_as_their_art() {
    for (mode, want) in [("add", 2_600.0), ("subtract", 1_400.0)] {
        let (mut s, a) = halo_symbol();
        let b = NodeId(run(&mut s, "symbol.place", json!({"name": "Halo", "x": 90, "y": 10}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
        let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [bar.0]}));
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
        let id = make(&mut s, mode);
        assert!((drawn(&s, id) - want).abs() < 0.5, "blend, {mode}: {}", drawn(&s, id));
        assert!((expanded(&mut s, id) - want).abs() < 0.5, "blend, expanded, {mode}");
    }
    let (mut s, halo) = halo_symbol();
    run(&mut s, "select.set", json!({"ids": [halo.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "group: {}", drawn(&s, id));
    assert!((expanded(&mut s, id) - 500.0).abs() < 1.0, "group, expanded");
}

/// A symbol instance with a warp is a member as it draws: its symbol's art reshaped by the warp,
/// inside a group and as the shapes the instance gives alone.
#[test]
fn a_warped_symbol_instance_is_a_member_as_it_draws() {
    let (mut s, a) = dot_symbol();
    run(&mut s, "effect.apply", json!({"effect": "warp.bulge", "params": {"bend": 50}}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    let d = &s.doc().unwrap().doc;
    let Some(sym) = d.symbols.iter().find(|x| x.name == "Dot") else { panic!("the symbol Dot") };
    let Some(art) = effects::reshape(Some(d), &node(&s, a), Some(&sym.art)) else { panic!("the warped art") };
    let mut warped = 0.0;
    art.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Path { .. }) {
            warped += node_area(c);
        }
    });
    assert!((warped - 400.0).abs() > 10.0, "the warp changes the area: {warped}");
    assert!((drawn(&s, id) - (warped + 100.0)).abs() < 1.0, "{} vs {}", drawn(&s, id), warped + 100.0);
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    let alone: f64 = effects::member_leaves(None, &node(&s, a), Some(&hook)).iter().map(node_area).sum();
    assert!((alone - warped).abs() < 1.0, "the instance alone: {alone} vs {warped}");
}

/// The area the paths and compound paths in `art` fill, at every depth of its groups.
fn art_area(art: &Node) -> f64 {
    match &art.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => node_area(art),
        _ => art.children().map_or(0.0, |ch| ch.iter().map(|c| art_area(c)).sum()),
    }
}

/// A session with the type "Hello bo" made into the symbol "Word", its instance selected →
/// (session, instance).
fn word_symbol() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Hello bo", "size": 36}));
    let a = NodeId(run(&mut s, "symbol.new", json!({"name": "Word"}))["id"].as_u64().unwrap());
    let Some(sym) = s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Word").cloned() else { panic!("the symbol Word") };
    let mut holds = false;
    sym.art.walk(&mut |c| holds |= matches!(c.kind, NodeKind::Text(_)));
    assert!(holds, "Word holds type");
    (s, a)
}

/// Type inside a symbol's art counts as its outlines: an instance in a group gives the area of the
/// glyphs, and a warped instance the area of the glyphs reshaped by the warp.
#[test]
fn type_in_symbol_art_counts_as_its_outlines() {
    let (mut s, a) = word_symbol();
    let unwarped = {
        let d = &s.doc().unwrap().doc;
        let hook = |c: &Node| effects::outline_object(Some(d), c);
        effects::member_leaves(None, &node(&s, a), Some(&hook)).iter().map(node_area).sum::<f64>()
    };
    assert!(unwarped > 200.0, "the glyphs: {unwarped}");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - (unwarped + 100.0)).abs() < 1.0, "group: {} vs {}", drawn(&s, id), unwarped + 100.0);

    let (mut s, a) = word_symbol();
    run(&mut s, "effect.apply", json!({"effect": "warp.bulge", "params": {"bend": 50}}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    let d = &s.doc().unwrap().doc;
    let Some(sym) = d.symbols.iter().find(|x| x.name == "Word") else { panic!("the symbol Word") };
    let Some(art) = effects::reshape(Some(d), &node(&s, a), Some(&sym.art)) else { panic!("the warped art") };
    let warped = art_area(&art);
    assert!((warped - unwarped).abs() > 10.0, "the warp changes the area: {warped} vs {unwarped}");
    assert!((drawn(&s, id) - (warped + 100.0)).abs() < 1.0, "warped: {} vs {}", drawn(&s, id), warped + 100.0);
}

/// The Pathfinder panel counts a compound shape of two blends by its members, so the operations
/// that take one shape (Outline, Divide) are available for it.
#[test]
fn a_compound_shape_of_blends_counts_its_members() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let mut blends = vec![];
    for y in [0.0, 50.0] {
        let a = rect(&mut s, 0.0, y, 20.0, 20.0);
        let b = rect(&mut s, 80.0, y, 20.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        blends.push(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
    }
    run(&mut s, "select.set", json!({"ids": blends}));
    let id = make(&mut s, "add");
    assert_eq!(crate::cmd::operand_count(&s.doc().unwrap().doc, &[id], crate::cmd::OperandTaker::ShapeMode), 2);
}

/// Expand compound shape `id` → the area of the path it makes.
fn expanded(s: &mut Session, id: NodeId) -> f64 {
    run(s, "select.set", json!({"ids": [id.0]}));
    let made = run(s, "object.compoundShape.expand", json!({}));
    node_area(&node(s, NodeId(made["ids"][0].as_u64().unwrap())))
}
