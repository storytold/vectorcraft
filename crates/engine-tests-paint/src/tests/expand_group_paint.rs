//! Object › Expand leaves the drawing as it was when a group has fills or strokes of its own, which paint
//! the shapes of its members, and when a blend, Repeat or Intertwine group has some, which do not draw.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Node, NodeKind, RepeatSpec, Symbol};

use crate::*;

include!("../../../engine/src/tests/support/objexpand.rs");

fn blue() -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0)
}

fn red_fill() -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0)
}

fn red_stroke() -> Appearance {
    Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 6.0)
}

/// A blue 30 × 30 square with its top left corner at (`x`, `y`).
fn square(id: u64, x: f64, y: f64) -> Arc<Node> {
    Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, y, x + 30.0, y + 30.0)), blue()))
}

/// An instance of `Dot`, a blue 30 × 30 square, at (`x`, `y`).
fn dot(id: u64, x: f64, y: f64) -> Arc<Node> {
    Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((x, y)) }))
}

fn blend(id: u64, keys: Vec<Arc<Node>>) -> Node {
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..BlendSpec::default() });
    Node::new(NodeId(id), NodeKind::Blend { children: keys, spec })
}

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A group with a red stroke of its own around `members`.
fn painted_group(id: u64, members: Vec<Arc<Node>>) -> Node {
    let mut group = Node::group(NodeId(id), members);
    group.appearance = red_stroke().into();
    group
}

/// A document with the symbol `Dot` that holds `nodes`, with `selected` selected.
fn holding(nodes: Vec<Node>, selected: &[u64]) -> Session {
    let mut s = session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: square(900, 0.0, 0.0) });
    let layer = doc.layers[0].id;
    for n in nodes {
        doc.insert(Some(layer), 0, n).unwrap();
    }
    doc.fix_next_id();
    s.select(|_, sel| sel.set(selected.iter().map(|id| NodeId(*id)))).unwrap();
    s
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Expand, with the strokes and fills left as they are, does not change the drawing, and Undo takes it
/// back in one step.
fn expand_keeps_look(s: &mut Session, what: &str) -> Value {
    let (before, layers, steps) = (render(s), s.doc().unwrap().doc.layers.clone(), undo_steps(s));
    let reply = run(s, "object.expand", json!({"fill": false, "stroke": false}));
    let changed = differing(&before, &render(s), 32);
    assert_eq!(changed, 0, "{what}: pixels that changed");
    assert_eq!(undo_steps(s), steps + 1, "{what}: one undo step");
    let expanded = s.doc().unwrap().doc.clone();
    run(s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.layers == layers, "{what}: Undo brings the art back");
    run(s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.layers == expanded.layers, "{what}: Redo expands it again");
    reply
}

/// The numbers of symbol instances and of blends, Repeats and Intertwine groups in the document.
fn live_objects(s: &Session) -> (usize, usize) {
    let (mut instances, mut live) = (0, 0);
    s.doc().unwrap().doc.walk(|c| {
        instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. }));
        live += usize::from(matches!(c.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. }));
    });
    (instances, live)
}

#[test]
fn a_painted_group_around_a_symbol_instance_keeps_its_look() {
    let group = painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]);
    let mut s = holding(vec![group], &[100]);
    let reply = expand_keeps_look(&mut s, "symbol instance");
    assert_eq!(live_objects(&s), (0, 0));
    assert!(reply["leftLive"].is_null() && reply["warning"].is_null(), "{reply}");
    let doc = &s.doc().unwrap().doc;
    for id in [100, 101, 102] {
        assert!(doc.node(NodeId(id)).is_some(), "object {id} keeps its id");
    }
}

/// The hidden fill of the group stays in the art, hidden.
#[test]
fn a_painted_group_keeps_a_hidden_fill_of_its_own() {
    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]);
    let green = Paint::solid(Color::rgb8(0, 255, 0));
    let mut hidden = Appearance::basic(green.clone(), Paint::None, 0.0).fill().unwrap().clone();
    hidden.visible = false;
    group.appearance.items.insert(0, AppearanceItem::Fill(hidden));
    let mut s = holding(vec![group], &[100]);
    expand_keeps_look(&mut s, "hidden fill");
    let mut kept = 0;
    s.doc().unwrap().doc.walk(|n| {
        kept += n.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Fill(f) if !f.visible && f.paint == green)).count();
    });
    assert_eq!((kept, live_objects(&s)), (1, (0, 0)));
}

#[test]
fn a_painted_group_around_a_blend_keeps_the_effects_of_its_keys() {
    let mut key = Node::new(NodeId(110), NodeKind::Intertwine { children: vec![square(111, 20.0, 60.0), square(112, 30.0, 70.0)] });
    key.appearance.effects.push(effect("path.offsetPath", json!({"offset": 8})));
    let steps = blend(105, vec![Arc::new(key), square(113, 140.0, 60.0)]);
    let mut s = holding(vec![painted_group(100, vec![Arc::new(steps)])], &[100]);
    let reply = expand_keeps_look(&mut s, "blend");
    assert_eq!(live_objects(&s), (0, 0));
    assert!(reply["leftLive"].is_null(), "{reply}");
}

/// The canvas does not draw the fill of such an object, and the group it becomes does not have it.
#[test]
fn expand_drops_the_unused_fill_of_a_live_object() {
    let members = || vec![square(101, 20.0, 60.0), square(102, 120.0, 60.0)];
    let blended = blend(100, members());
    let intertwined = Node::new(NodeId(100), NodeKind::Intertwine { children: members() });
    for (what, mut n, command) in [
        ("blend", blended.clone(), "object.expand"),
        ("Intertwine group", intertwined, "object.expand"),
        ("blend on its own", blended, "object.blend.expand"),
    ] {
        n.appearance = red_fill().into();
        let mut s = holding(vec![n], &[100]);
        let before = render(&s);
        run(&mut s, command, json!({}));
        assert_eq!(differing(&before, &render(&s), 32), 0, "{what}: pixels that changed");
        let made = node(&s, NodeId(100));
        assert!(matches!(made.kind, NodeKind::Group { .. }) && made.appearance.items.is_empty(), "{what}: {:?}", made.appearance.items);
    }
}

#[test]
fn expand_drops_the_unused_fill_of_a_repeat() {
    let mut s = holding(vec![Node::clone(&square(100, 20.0, 60.0))], &[100]);
    run(&mut s, "object.repeat.grid", json!({"hSpacing": 10, "vSpacing": 10, "rows": 2, "cols": 2}));
    assert_eq!(live_objects(&s), (0, 1));
    let id = s.doc().unwrap().selection.objects[0];
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance = red_fill().into();
    expand_keeps_look(&mut s, "Repeat");
    let (mut red, mut blue) = (0, 0);
    s.doc().unwrap().doc.walk(|c| {
        let filled = |rgb: [u8; 3]| c.appearance.fill().is_some_and(|f| f.paint == Paint::solid(Color::rgb8(rgb[0], rgb[1], rgb[2])));
        red += usize::from(filled([255, 0, 0]));
        blue += usize::from(filled([0, 0, 255]));
    });
    assert_eq!((red, blue), (0, 4));
}

#[test]
fn expand_outlines_strokes_made_from_group_paint_in_repeat_copies() {
    for stroke in [false, true] {
        let mut sampled = Node::clone(&dot(102, 100.0, 20.0));
        sampled.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        let group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(sampled)]);
        let mut s = holding(vec![group], &[100]);
        run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["stroke"], &info["symbolArt"]["stroke"]), (&json!(true), &json!(true)), "Stroke reaches the group's with Object on");

        run(&mut s, "object.expand", json!({"fill": false, "stroke": stroke}));

        // A square has a stroke without a paint, which does not count.
        let mut red_strokes = false;
        s.doc().unwrap().doc.walk(|n| {
            let red = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.paint == Paint::solid(Color::rgb8(255, 0, 0)));
            red_strokes |= matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.appearance.items.iter().any(red);
        });
        assert_eq!(red_strokes, !stroke, "the group's stroke is on paths, and Stroke outlines it");
        assert_eq!(live_objects(&s), (0, 0));
    }
}

/// A live object of blue squares, by name, and the commands that expand it.
type Expandable = (&'static str, Node, &'static [&'static str]);

fn live_objects_of_squares() -> [Expandable; 3] {
    let members = || vec![square(101, 20.0, 60.0), square(102, 120.0, 60.0)];
    let intertwined = Node::new(NodeId(100), NodeKind::Intertwine { children: members() });
    let repeated = Node::new(NodeId(100), NodeKind::Repeat(RepeatSpec::radial(vec![square(101, 85.0, 20.0)], 3, Some(50.0))));
    [
        ("blend", blend(100, members()), &["object.blend.expand", "object.expand"]),
        ("Intertwine group", intertwined, &["object.expand"]),
        ("Repeat", repeated, &["object.repeat.expand", "object.expand"]),
    ]
}

/// `n` with `effects` and a red stroke of its own.
fn with_red_stroke(mut n: Node, effects: &[Effect]) -> Node {
    n.appearance = Appearance { effects: effects.to_vec(), ..red_stroke() }.into();
    n
}

/// Outline Stroke on a live object outlines the strokes of the paths that it draws, and not a stroke
/// of the object's own.
#[test]
fn expand_drops_an_own_stroke_that_outline_stroke_does_not_read() {
    let effects = [effect("path.outlineStroke", json!({}))];
    for (what, n, commands) in live_objects_of_squares() {
        for &command in commands {
            let mut bare = n.clone();
            bare.appearance.effects.extend_from_slice(&effects);
            let mut s = holding(vec![with_red_stroke(n.clone(), &effects)], &[100]);
            let before = render(&s);
            assert_eq!(differing(&render(&holding(vec![bare], &[100])), &before, 0), 0, "{what}: the canvas does not show the stroke");
            run(&mut s, command, json!({}));
            assert_eq!(differing(&before, &render(&s), 32), 0, "{what}: pixels that {command} changed");
            assert_eq!(live_objects(&s), (0, 0), "{what}: {command}");
        }
    }
}

/// With a 3D effect after it, Outline Stroke outlines the object's own stroke, and the faces show that.
#[test]
fn expand_keeps_an_own_stroke_that_shapes_the_faces_of_a_3d_effect() {
    let turn = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    let effects = [effect("path.outlineStroke", json!({})), effect("threeD.rotate", turn)];
    for (what, n, commands) in live_objects_of_squares() {
        for &command in commands {
            let mut bare = n.clone();
            bare.appearance.effects.extend_from_slice(&effects);
            let mut s = holding(vec![with_red_stroke(n.clone(), &effects)], &[100]);
            let before = render(&s);
            assert!(differing(&render(&holding(vec![bare], &[100])), &before, 32) > 100, "{what}: the faces follow the stroke");
            // Expand Blend and Expand Repeat take no parameters.
            let params = if command == "object.expand" { json!({"fill": false, "stroke": false}) } else { json!({}) };
            run(&mut s, command, params);
            let changed = differing(&before, &render(&s), 32);
            assert!(changed < 40, "{what}: {command} changed {changed} pixels");
            assert_eq!(live_objects(&s), (0, 0), "{what}: {command}");
        }
    }
}

/// Expand Appearance leaves a group or a live object as it is when a 3D effect on the group around it
/// builds its faces from the object's own stroke. Expanding the group with the 3D effect keeps the
/// drawing, and without the 3D effect the object expands.
#[test]
fn expand_appearance_keeps_the_faces_of_a_3d_effect_around_the_object() {
    let turn = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    let outline = [effect("path.outlineStroke", json!({}))];
    let mut objects: Vec<(&str, Node)> = live_objects_of_squares().into_iter().map(|(what, n, _)| (what, n)).collect();
    objects.push(("group", Node::group(NodeId(100), vec![square(101, 20.0, 60.0), square(102, 120.0, 60.0)])));
    objects.push(("symbol instance", Node::clone(&dot(100, 60.0, 60.0))));
    for (what, n) in objects {
        let art = |solid: bool, stroke: bool| {
            let mut n = n.clone();
            n.appearance = Appearance { effects: outline.to_vec(), ..if stroke { red_stroke() } else { Appearance::default() } }.into();
            let mut around = Node::group(NodeId(200), vec![Arc::new(n), square(201, 20.0, 150.0)]);
            if solid {
                around.appearance.effects.push(effect("threeD.rotate", turn.clone()));
            }
            vec![around]
        };
        let mut s = holding(art(true, true), &[100]);
        let before = render(&s);
        assert!(differing(&render(&holding(art(true, false), &[])), &before, 32) > 100, "{what}: the faces follow the stroke");
        let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
        let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err().to_string();
        assert!(error.contains("3D effect around"), "{what}: {error}");
        assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "{what}: nothing changed");

        // The other object expands, with a warning about this one.
        let mut other = Node::clone(&square(300, 150.0, 150.0));
        other.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
        let mut s = holding(art(true, true).into_iter().chain([other]).collect(), &[100, 300]);
        let before = render(&s);
        let reply = run(&mut s, "effect.expandAppearance", json!({}));
        assert!(reply["warning"].as_str().is_some_and(|w| w.contains("3D effect around")), "{what}: {reply}");
        assert_eq!(differing(&before, &render(&s), 32), 0, "{what}: pixels that changed");

        let effects_left = |s: &Session| {
            let mut left = 0;
            s.doc().unwrap().doc.walk(|c| left += c.appearance.effects.len());
            left
        };
        for (solid, selected) in [(true, 200), (false, 100)] {
            let mut s = holding(art(solid, true), &[selected]);
            let before = render(&s);
            run(&mut s, "effect.expandAppearance", json!({}));
            let changed = differing(&before, &render(&s), 32);
            assert!(changed < 40, "{what}, 3D effect: {solid}: {changed} pixels changed");
            assert_eq!(effects_left(&s), 0, "{what}, 3D effect: {solid}: the effects expand");
        }
    }
}

/// A 3D effect on a group leaves out the own paint of a group in it and most effects of its members, and
/// builds nothing from an image. Expand Appearance leaves such objects as they are in the group, and
/// makes art of them without the 3D effect.
#[test]
fn expand_appearance_keeps_what_the_faces_of_a_3d_effect_leave_out() {
    let turn = effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}));
    let members = || vec![square(101, 20.0, 60.0), square(102, 120.0, 60.0)];
    let with = |id: &str, params: Value| {
        let mut n = Node::clone(&square(100, 60.0, 60.0));
        n.appearance.effects.push(effect(id, params));
        n
    };
    let mut clipped = painted_group(100, vec![square(101, 60.0, 60.0), square(102, 70.0, 70.0)]);
    let NodeKind::Group { clip, .. } = &mut clipped.kind else { panic!("a group") };
    *clip = true;
    let mut combined = Node::group(NodeId(100), members());
    combined.appearance.effects.push(effect("pathfinder.add", json!({})));
    let mut offset_fill = Node::clone(&dot(100, 60.0, 60.0));
    offset_fill.appearance = red_fill().into();
    offset_fill.appearance.items[0].effects_mut().push(effect("path.offsetPath", json!({"offset": 6})));
    // Type whose second half is painted `second`, with a geometry effect.
    let typed = |second: Color| {
        let run = |color| {
            let style = vectorcraft_doc::CharStyle { size: 40.0, fill: Paint::solid(color), stroke: Paint::None, ..Default::default() };
            vectorcraft_doc::TextRun::new("Hi", style)
        };
        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(60.0, 100.0), "", Default::default());
        t.runs = vec![run(Color::rgb8(255, 0, 0)), run(second)];
        let mut n = Node::new(NodeId(100), NodeKind::Text(Box::new(t)));
        n.appearance.effects.push(effect("distort.transform", json!({"moveH": 10})));
        n
    };
    let mut around = Node::group(NodeId(200), vec![Arc::new(typed(Color::rgb8(255, 0, 0)))]);
    around.appearance.effects.push(turn.clone());
    let mut s = holding(vec![around], &[100]);
    let layers = s.doc().unwrap().doc.layers.clone();
    run(&mut s, "effect.expandAppearance", json!({}));
    assert!(s.doc().unwrap().doc.layers != layers, "type in one color expands in the 3D group");
    let mut framed = typed(Color::rgb8(255, 0, 0));
    framed.appearance.items = blue().items;
    let objects = [
        ("type in two colors", typed(Color::rgb8(0, 0, 255))),
        ("painted characters under a fill of the type", framed),
        ("a group with a stroke", painted_group(100, members())),
        ("a clipping group with a stroke", clipped),
        ("a group with a Pathfinder effect", combined),
        ("an instance with an effect on its fill", offset_fill),
        ("a shadow", with("stylize.dropShadow", json!({}))),
        ("a blur", with("blur.gaussian", json!({"radius": 4}))),
        ("a color adjustment", with("adjust.hueSaturation", json!({"hue": 120}))),
        ("crop marks", with("cropMarks", json!({}))),
        ("a 3D effect of its own", with("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 60.0, "rotationZ": 0.0}))),
    ];
    for (what, n) in objects {
        let mut around = Node::group(NodeId(200), vec![Arc::new(n), square(201, 20.0, 150.0)]);
        let mut flat = holding(vec![around.clone()], &[100]);
        let layers = flat.doc().unwrap().doc.layers.clone();
        flat.execute("effect.expandAppearance", &json!({})).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(flat.doc().unwrap().doc.layers != layers, "{what}: expands without the 3D effect");

        around.appearance.effects.push(turn.clone());
        let mut s = holding(vec![around], &[100]);
        let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
        let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err().to_string();
        assert!(error.contains("3D effect around"), "{what}: {error}");
        assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "{what}: nothing changed");
    }
}

/// A live-effect plug-in on a blend is given the blend's own stroke in the faces of a 3D effect around
/// the blend, and the paint of each path in the art.
#[test]
fn expand_appearance_keeps_a_plugin_effect_that_reads_other_paint_in_3d_faces() {
    let plugin = "test.engine.facestroke";
    let manifest = vectorcraft_plugins::wat::manifest(plugin, "effect", "{}");
    let large = shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 190.0));
    let output = json!({"objects": [{"path": large}]}).to_string();
    let module = vectorcraft_plugins::wat::when_given(&manifest, vectorcraft_plugins::wat::Given::Input, r#""width":6.0"#, &output);
    vectorcraft_plugins::registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
    let art = |solid: bool, stroke: bool| {
        let mut n = blend(100, vec![square(101, 20.0, 60.0), square(102, 120.0, 60.0)]);
        if stroke {
            n.appearance = red_stroke().into();
        }
        n.appearance.effects.push(effect(&format!("plugin.{plugin}"), json!({})));
        let mut around = Node::group(NodeId(200), vec![Arc::new(n)]);
        if solid {
            around.appearance.effects.push(effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0})));
        }
        vec![around]
    };
    let mut s = holding(art(true, true), &[100]);
    assert!(differing(&render(&holding(art(true, false), &[])), &render(&s), 32) > 100, "the faces follow the stroke");
    let layers = s.doc().unwrap().doc.layers.clone();
    let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err().to_string();
    assert!(error.contains("3D effect around"), "{error}");
    assert!(s.doc().unwrap().doc.layers == layers, "nothing changed");

    let mut flat = holding(art(false, true), &[100]);
    let before = render(&flat);
    run(&mut flat, "effect.expandAppearance", json!({}));
    assert_eq!(live_objects(&flat), (0, 0), "the blend expands without the 3D effect");
    assert_eq!(differing(&before, &render(&flat), 32), 0, "pixels that changed");
    vectorcraft_plugins::registry::remove(plugin);
}

/// Object › Expand leaves the gradient fill and the stroke of a path in a group that Expand Appearance
/// leaves, with a warning, and expands those of another path.
#[test]
fn expand_keeps_the_fills_and_strokes_in_an_object_that_3d_faces_read() {
    let ramp = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    let painted = |id: u64, x: f64, y: f64| {
        let mut n = Node::clone(&square(id, x, y));
        n.appearance = Appearance::basic(ramp.clone(), Paint::solid(Color::rgb8(255, 0, 0)), 6.0).into();
        Arc::new(n)
    };
    for (what, params) in [
        ("fills", json!({"object": true, "fill": true, "stroke": false, "steps": 4})),
        ("strokes", json!({"object": true, "fill": false, "stroke": true})),
    ] {
        let mut group = Node::group(NodeId(100), vec![painted(101, 20.0, 60.0)]);
        group.appearance.effects.push(effect("path.outlineStroke", json!({})));
        let mut around = Node::group(NodeId(200), vec![Arc::new(group), square(201, 20.0, 150.0)]);
        around.appearance.effects.push(effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0})));
        let mut s = holding(vec![around, Node::clone(&painted(300, 120.0, 120.0))], &[100, 300]);
        let (held, other) = (node(&s, NodeId(100)), node(&s, NodeId(300)));

        let reply = run(&mut s, "object.expand", params);
        assert!(reply["warning"].as_str().is_some_and(|w| w.contains("3D effect around")), "{what}: {reply}");
        assert!(node(&s, NodeId(100)) == held, "{what}: the group stays as it was");
        assert!(s.doc().unwrap().doc.node(NodeId(300)).is_none_or(|n| *n != other), "{what}: the other path expands");
    }
}

/// Outline Stroke outlines the same default stroke in the faces and in the art when no shown object has
/// a stroke, so a group in a group with a 3D effect expands. A hidden object with a stroke does not count.
#[test]
fn expand_appearance_makes_art_of_a_group_whose_faces_stay_the_same() {
    for hidden in [false, true] {
        let mut stroked = Node::clone(&square(102, 120.0, 60.0));
        stroked.appearance = red_stroke().into();
        stroked.visible = !hidden;
        let mut group = Node::group(NodeId(100), vec![square(101, 20.0, 60.0), Arc::new(stroked)]);
        group.appearance.effects.push(effect("path.outlineStroke", json!({})));
        let mut around = Node::group(NodeId(200), vec![Arc::new(group)]);
        around.appearance.effects.push(effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0})));
        let mut s = holding(vec![around], &[100]);
        let before = render(&s);
        let expanded = s.execute("effect.expandAppearance", &json!({}));
        assert_eq!(expanded.is_ok(), hidden, "hidden: {hidden}: {expanded:?}");
        let changed = differing(&before, &render(&s), 32);
        assert!(changed < 40, "hidden: {hidden}: {changed} pixels changed");
    }
}

/// The step between an Intertwine group and a square is one square, also after Expand. Steps between a
/// group and a square have an object for each member of the group.
#[test]
fn a_blend_of_an_intertwine_group_expands_to_the_steps_it_draws() {
    let steps = || {
        let key = Node::new(NodeId(110), NodeKind::Intertwine { children: vec![square(111, 20.0, 60.0), square(112, 30.0, 70.0)] });
        blend(105, vec![Arc::new(key), square(113, 140.0, 60.0)])
    };
    let nested = Node::new(NodeId(100), NodeKind::Intertwine { children: vec![Arc::new(steps()), square(114, 20.0, 140.0)] });
    for (what, n, squares) in [("blend", steps(), 4), ("blend in an Intertwine group", nested, 5)] {
        let id = n.id.0;
        let mut s = holding(vec![n], &[id]);
        expand_keeps_look(&mut s, what);
        let mut paths = 0;
        s.doc().unwrap().doc.walk(|c| paths += usize::from(matches!(c.kind, NodeKind::Path { .. })));
        assert_eq!((paths, live_objects(&s)), (squares, (0, 0)), "{what}");
    }
}

/// The group is not selected, so its stroke stays, and the instance stays with it.
#[test]
fn an_instance_in_a_painted_group_that_is_not_selected_stays_live() {
    let art = || vec![painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]), Node::clone(&dot(103, 100.0, 120.0))];
    let mut s = holding(art(), &[102]);
    let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    let error = s.execute("object.expand", &json!({})).unwrap_err().to_string();
    assert!(error.contains("left some objects live"), "{error}");
    assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "nothing changed");

    let mut s = holding(art(), &[102, 103]);
    let reply = expand_keeps_look(&mut s, "instances");
    assert_eq!(reply["leftLive"], json!([102]), "{reply}");
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("left some objects live")), "{reply}");
    assert_eq!(live_objects(&s), (1, 0), "the other instance is expanded");
}
