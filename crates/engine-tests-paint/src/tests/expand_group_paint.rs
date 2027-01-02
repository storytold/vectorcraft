//! Object › Expand leaves the drawing as it was when a group has fills or strokes of its own, which paint
//! the shapes of its members, and when a blend, Repeat or Intertwine group has some, which do not draw.
//! So do Break Link, Delete Symbol, Blend and Repeat › Expand, Outline Stroke and Flatten Transparency for
//! objects in such a group, and Create Outlines and Envelope Distort › Expand.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::live::{BlendSpacing, BlendSpec, envelope_source};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Effect, ImageObject, Node, NodeKind, RepeatSpec, StrokeLayer, Symbol, SymbolOverride, TRACE_NAME,
    TextKind, TextObject,
};
use vectorcraft_flatten::own_paint::PAINTED_OVER;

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

/// `command` leaves the document of `s` as it is, with an error that names `around`.
fn stays_for(around: &str, s: &mut Session, command: &str, params: Value, what: &str) {
    let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(s));
    let error = s.execute(command, &params).unwrap_err().to_string();
    assert!(error.contains(around), "{what}: {error}");
    assert!(s.doc().unwrap().doc.layers == layers && undo_steps(s) == steps, "{what}: nothing changed");
}

/// `command` leaves the document of `s` as it is, with an error about the 3D effect around the objects.
fn stays_for_the_faces(s: &mut Session, command: &str, params: Value, what: &str) {
    stays_for("3D effect around", s, command, params, what);
}

/// Group 200 of `members`, back to front, with effect `id`.
fn group_with(id: &str, members: Vec<Arc<Node>>) -> Node {
    let mut group = Node::group(NodeId(200), members);
    group.appearance.effects.push(effect(id, json!({})));
    group
}

/// Object `n` beside a square in a group with 3D effect `id`, with `n` selected.
fn in_3d_group(n: Node, id: &str) -> Session {
    let selected = n.id.0;
    holding(vec![group_with(id, vec![Arc::new(n), square(201, 20.0, 150.0)])], &[selected])
}

/// Extrude & Bevel, Inflate and Revolve build the solids of a path from its top fill and its strokes
/// together. Expand Appearance would give each fill and stroke a solid of its own, so the path stays. Rotate
/// draws every fill and stroke, and the path expands.
#[test]
fn expand_appearance_keeps_the_solids_of_a_path_with_several_fills_and_strokes() {
    let mut two_fills = Node::clone(&square(100, 60.0, 60.0));
    two_fills.appearance.items.insert(0, red_fill().items[0].clone());
    let mut offset = Node::clone(&square(100, 60.0, 60.0));
    offset.appearance.items.extend(red_stroke().items.into_iter().filter(|i| !i.is_fill()));
    offset.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    for (what, n) in [("two fills", two_fills), ("a fill and a stroke with an effect", offset)] {
        for id in ["threeD.extrude", "threeD.inflate", "threeD.revolve"] {
            let mut s = in_3d_group(n.clone(), id);
            stays_for_the_faces(&mut s, "effect.expandAppearance", json!({}), &format!("{what}, {id}"));
        }
        let mut s = in_3d_group(n, "threeD.rotate");
        run(&mut s, "effect.expandAppearance", json!({}));
        assert_eq!(node(&s, NodeId(100)).children().map(Vec::len), Some(2), "{what}, Rotate: an object for each");
    }
}

/// Object › Expand keeps the gradient fill and the stroke of a path that a 3D effect builds its solids from
/// together, and expands them under Rotate and in a path that has one of them.
#[test]
fn expand_keeps_the_solids_of_a_path_with_a_fill_and_a_stroke() {
    let ramp = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let painted = |fill: &Paint, stroke: &Paint, width: f64| {
        let mut n = Node::clone(&square(100, 60.0, 60.0));
        n.appearance = Appearance::basic(fill.clone(), stroke.clone(), width).into();
        n
    };
    let both = painted(&ramp, &red, 6.0);
    for (what, params, alone) in [
        ("fill", json!({"object": false, "fill": true, "stroke": false, "steps": 4}), painted(&ramp, &Paint::None, 0.0)),
        ("stroke", json!({"object": false, "fill": false, "stroke": true}), painted(&Paint::None, &red, 6.0)),
    ] {
        stays_for_the_faces(&mut in_3d_group(both.clone(), "threeD.extrude"), "object.expand", params.clone(), what);
        for (n, id) in [(both.clone(), "threeD.rotate"), (alone, "threeD.extrude")] {
            let mut s = in_3d_group(n.clone(), id);
            let reply = run(&mut s, "object.expand", params.clone());
            assert!(reply["warning"].is_null(), "{what}, {id}: {reply}");
            assert!(s.doc().unwrap().doc.node(NodeId(100)).is_none_or(|made| *made != n), "{what}, {id}: expands");
        }
    }
}

/// A contour gradient that stays for the solids does not stop Object › Expand from expanding another gradient.
#[test]
fn expand_keeps_a_contour_fill_for_the_solids_and_expands_another_gradient() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};

    let mut held = Node::clone(&square(100, 60.0, 60.0));
    let contour = Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Default::default() })));
    held.appearance = Appearance::basic(contour, Paint::solid(Color::BLACK), 6.0).into();
    let mut around = Node::group(NodeId(200), vec![Arc::new(held.clone()), square(201, 20.0, 150.0)]);
    around.appearance.effects.push(effect("threeD.extrude", json!({})));

    let mut other = Node::clone(&square(300, 120.0, 120.0));
    other.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
    let mut s = holding(vec![around, other.clone()], &[100, 300]);
    let reply = run(&mut s, "object.expand", json!({"object": false, "fill": true, "stroke": false, "steps": 4}));
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("3D effect around")), "{reply}");
    assert!(node(&s, NodeId(100)) == held, "the contour fill stays");
    assert!(s.doc().unwrap().doc.node(NodeId(300)).is_none_or(|n| *n != other), "the other gradient expands");
}

/// Type "HiHi" with id `id`, its second half painted `second` and its first half red.
fn type_of_two_runs(id: u64, second: Color) -> Node {
    let run = |color| {
        let style = vectorcraft_doc::CharStyle { size: 40.0, fill: Paint::solid(color), stroke: Paint::None, ..Default::default() };
        vectorcraft_doc::TextRun::new("Hi", style)
    };
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(60.0, 100.0), "", Default::default());
    t.runs = vec![run(Color::rgb8(255, 0, 0)), run(second)];
    Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
}

/// The faces draw type in the color of its first characters. Object › Expand keeps type in two colors in a
/// group with a 3D effect, and makes outlines of type in one color and of type in a plain group.
#[test]
fn expand_keeps_type_whose_outlines_would_change_the_faces() {
    let is_type = |s: &Session| s.doc().unwrap().doc.node(NodeId(100)).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)));
    let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
    let mut s = in_3d_group(type_of_two_runs(100, blue), "threeD.rotate");
    stays_for_the_faces(&mut s, "object.expand", json!({}), "two colors");
    assert!(is_type(&s));

    let plain = Node::group(NodeId(200), vec![Arc::new(type_of_two_runs(100, blue))]);
    for (what, mut s) in [("one color", in_3d_group(type_of_two_runs(100, red), "threeD.rotate")), ("a plain group", holding(vec![plain], &[100]))] {
        run(&mut s, "object.expand", json!({}));
        assert!(!is_type(&s), "{what}: the type becomes outlines");
    }
}

/// A compound shape draws its members in its own fill, so type in two colors in one becomes outlines under a
/// 3D effect, and the drawing stays the same. So does type with paint below and above its characters.
#[test]
fn expand_outlines_type_in_a_compound_shape_that_3d_faces_read() {
    let two_colors = type_of_two_runs(101, Color::rgb8(0, 0, 255));
    let mut both_sides = two_colors.clone();
    both_sides.appearance = Appearance::default_art().into();
    both_sides.appearance.set_contents_at(1);
    for (what, text) in [("two colors", two_colors), ("paint on both sides", both_sides)] {
        for id in ["threeD.rotate", "threeD.extrude"] {
            let mut shape = Node::group(NodeId(100), vec![Arc::new(text.clone()), square(102, 75.0, 75.0)]);
            shape.extras_mut().compound_shape = true;
            shape.appearance = red_fill().into();
            let mut s = in_3d_group(shape, id);
            s.select(|_, sel| sel.set([NodeId(101)])).unwrap();
            let reply = expand_keeps_look(&mut s, &format!("{what}, {id}"));
            assert!(reply["warning"].is_null(), "{what}, {id}: {reply}");
            assert!(!s.doc().unwrap().doc.any_node(|n| matches!(n.kind, NodeKind::Text(_))), "{what}, {id}: the type becomes outlines");
            assert!(s.doc().unwrap().doc.any_node(Node::is_compound_shape), "{what}, {id}: the shape stays");
        }
    }
}

/// Under Rotate, Expand keeps type whose uneven scaling puts its stroke on a separate outline.
/// Evenly scaled type keeps its stroke on the glyph path and expands.
#[test]
fn expand_keeps_unevenly_scaled_type_with_a_character_stroke() {
    let _adding = vectorcraft_engine_test_support::adding_fonts();
    let style = vectorcraft_doc::CharStyle {
        size: 40.0,
        fill: Paint::solid(Color::rgb8(255, 0, 0)),
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 3.0,
        ..Default::default()
    };
    let mut text = vectorcraft_text::test_fonts::overlap_type(craft_geom::Point::new(60.0, 100.0), "H", style).unwrap();
    text.xf *= Affine::scale_non_uniform(1.5, 1.0);
    let n = Node::new(NodeId(100), NodeKind::Text(Box::new(text.clone())));
    let mut s = in_3d_group(n, "threeD.rotate");
    stays_for_the_faces(&mut s, "object.expand", json!({}), "uneven scaling");

    text.xf *= Affine::scale_non_uniform(1.0, 1.5);
    let n = Node::new(NodeId(100), NodeKind::Text(Box::new(text)));
    let mut s = in_3d_group(n, "threeD.rotate");
    let reply = run(&mut s, "object.expand", json!({}));
    assert!(reply["warning"].is_null(), "{reply}");
    assert!(!s.doc().unwrap().doc.any_node(|n| matches!(n.kind, NodeKind::Text(_))), "the type becomes outlines");
}

/// Under Extrude & Bevel, Expand keeps type whose own paint lies below and above its characters, as each side
/// would become a path. Type with its paint on one side becomes one path, also where its fill and its stroke
/// get a path each in a plain group.
#[test]
fn expand_keeps_type_with_paint_on_both_sides_of_its_characters_for_the_solids() {
    let _adding = vectorcraft_engine_test_support::adding_fonts();
    let mut text = type_of_two_runs(100, Color::BLACK);
    let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
    for run in &mut t.runs {
        run.style.fill = Paint::None;
    }
    text.appearance = Appearance::default_art().into();
    let params = json!({"object": true, "fill": false, "stroke": false});
    text.appearance.set_contents_at(1);
    let mut s = in_3d_group(text.clone(), "threeD.extrude");
    stays_for_the_faces(&mut s, "object.expand", params.clone(), "paint on both sides");

    text.appearance.set_contents_at(0);
    // The contours of these two letters run opposite ways, so a fill and a stroke follow different paths.
    let style = vectorcraft_doc::CharStyle { size: 40.0, fill: Paint::None, ..Default::default() };
    let crossed = vectorcraft_text::test_fonts::crossed_type(craft_geom::Point::new(60.0, 100.0), true, style).unwrap();
    let mut crossed = Node::new(NodeId(100), NodeKind::Text(Box::new(crossed)));
    crossed.appearance = text.appearance.clone();
    let plain = Node::group(NodeId(200), vec![Arc::new(crossed.clone())]);
    for (what, mut s, expected) in [
        ("one side", in_3d_group(text, "threeD.extrude"), 1),
        ("crossed letters", in_3d_group(crossed, "threeD.extrude"), 1),
        ("crossed letters in a plain group", holding(vec![plain], &[100]), 2),
    ] {
        let reply = run(&mut s, "object.expand", params.clone());
        assert!(reply["warning"].is_null(), "{what}: {reply}");
        let mut painted_paths = 0;
        node(&s, NodeId(200)).walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::Text(_)), "{what}: the type becomes outlines");
            if n.id != NodeId(201) && n.path_data().is_some() && n.appearance.items.iter().any(vectorcraft_render::effects::paints) {
                painted_paths += 1;
            }
        });
        assert_eq!(painted_paths, expected, "{what}");
    }
}

/// Object › Expand with Stroke on keeps the stroke of a compound shape with a fill in a group with Extrude &
/// Bevel, and outlines it under Rotate. A path in the shape gives no solid of its own, so its stroke is
/// outlined when the path is selected.
#[test]
fn expand_keeps_the_stroke_of_a_compound_shape_for_the_solids_and_not_that_of_its_member() {
    let params = || json!({"object": false, "fill": false, "stroke": true});
    let look = || Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(255, 0, 0)), 6.0);
    let mut member = Node::clone(&square(101, 60.0, 60.0));
    member.appearance = look().into();
    let mut shape = Node::group(NodeId(100), vec![Arc::new(member.clone()), square(102, 75.0, 75.0)]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = look().into();
    stays_for_the_faces(&mut in_3d_group(shape.clone(), "threeD.extrude"), "object.expand", params(), "a compound shape");

    let mut s = in_3d_group(shape.clone(), "threeD.rotate");
    run(&mut s, "object.expand", params());
    assert!(!s.doc().unwrap().doc.any_node(Node::is_compound_shape), "Rotate: the shape becomes art");

    let mut s = in_3d_group(shape, "threeD.extrude");
    s.select(|_, sel| sel.set([NodeId(101)])).unwrap();
    let reply = run(&mut s, "object.expand", params());
    assert!(reply["warning"].is_null(), "{reply}");
    assert!(s.doc().unwrap().doc.any_node(Node::is_compound_shape), "the shape stays");
    assert!(s.doc().unwrap().doc.node(NodeId(101)).is_none_or(|made| *made != member), "the member's stroke is outlined");
}

/// Rotate draws a brushed stroke as a plain one. Object › Expand with Stroke on keeps that stroke, whose
/// outlines are the art of its brush, and outlines a plain stroke.
#[test]
fn expand_keeps_a_brushed_stroke_that_faces_draw_plain() {
    let params = || json!({"object": false, "fill": false, "stroke": true});
    let mut n = Node::clone(&square(100, 60.0, 60.0));
    n.appearance = red_stroke().into();
    let mut s = in_3d_group(n.clone(), "threeD.rotate");
    run(&mut s, "object.expand", params());
    assert!(s.doc().unwrap().doc.node(NodeId(100)).is_none_or(|made| *made != n), "a plain stroke is outlined");

    n.appearance.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
    stays_for_the_faces(&mut in_3d_group(n, "threeD.rotate"), "object.expand", params(), "a brushed stroke");
}

/// Create Outlines keeps type in a group with a 3D effect when its outlines would change the faces: type in two
/// colors, and under Extrude & Bevel type with its own paint below and above its characters. It outlines type in one
/// color there, and other selected type.
#[test]
fn create_outlines_keeps_type_whose_outlines_would_change_the_faces() {
    const COMMAND: &str = "type.createOutlines";
    let red = Color::rgb8(255, 0, 0);
    let two_colors = || type_of_two_runs(100, Color::BLACK);
    stays_for_the_faces(&mut in_3d_group(two_colors(), "threeD.rotate"), COMMAND, json!({}), "two colors");

    let mut both_sides = type_of_two_runs(100, red);
    let NodeKind::Text(t) = &mut both_sides.kind else { panic!("type") };
    for run in &mut t.runs {
        run.style.fill = Paint::None;
    }
    both_sides.appearance = Appearance::default_art().into();
    both_sides.appearance.set_contents_at(1);
    stays_for_the_faces(&mut in_3d_group(both_sides, "threeD.extrude"), COMMAND, json!({}), "paint on both sides");

    // The faces leave out the graphics in type, and the outlines have an instance for each.
    let mut with_graphic = type_of_two_runs(100, red);
    let NodeKind::Text(t) = &mut with_graphic.kind else { panic!("type") };
    let style = t.runs[0].style.clone();
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Dot"), style));
    stays_for_the_faces(&mut in_3d_group(with_graphic, "threeD.rotate"), COMMAND, json!({}), "a graphic in the type");

    let mut s = in_3d_group(type_of_two_runs(100, red), "threeD.rotate");
    let reply = run(&mut s, COMMAND, json!({}));
    assert!(reply["warning"].is_null() && reply["leftLive"].is_null(), "{reply}");
    assert_eq!(text_objects(&s), 0, "type in one color is outlined");

    let mut around = Node::group(NodeId(200), vec![Arc::new(two_colors()), square(201, 20.0, 150.0)]);
    around.appearance.effects.push(effect("threeD.rotate", json!({})));
    let mut s = holding(vec![around, type_of_two_runs(110, Color::BLACK)], &[100, 110]);
    let steps = undo_steps(&s);
    let reply = run(&mut s, COMMAND, json!({}));
    assert_eq!(reply["leftLive"], json!([100]), "{reply}");
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("3D effect around")), "{reply}");
    assert!(node(&s, NodeId(100)) == two_colors(), "the type in the 3D group stays");
    assert_eq!((text_objects(&s), undo_steps(&s)), (1, steps + 1), "the other type is outlined in one undo step");
}

/// Create Outlines of type that has a 3D effect and fills or strokes of its own gives one path with those
/// fills and strokes, so the group draws the solid that the type drew: in no color of the characters, below
/// or above them, and of the painted frame too. Type without paint of its own keeps a path for each
/// character, and so does type with its own paint without a 3D effect.
#[test]
fn create_outlines_of_3d_type_keeps_its_one_solid_in_its_own_paint() {
    let (green, blue) = (Paint::solid(Color::rgb8(0, 255, 0)), Color::rgb8(0, 0, 255));
    let framed = |mut n: Node| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 260.0, 160.0)) };
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(blue), Paint::None, 0.0)));
        n
    };
    let own = |below: usize| {
        let mut n = type_of_two_runs(100, blue);
        n.appearance = Appearance { items: vec![AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(green.clone()))], ..Default::default() }.into();
        n.appearance.set_contents_at(below);
        n
    };
    let outlined = |mut n: Node, id: Option<&str>| {
        n.appearance.effects.extend(id.map(|id| effect(id, json!({}))));
        let mut s = holding(vec![n], &[100]);
        let reply = run(&mut s, "type.createOutlines", json!({}));
        let out = node(&s, NodeId(reply["ids"][0].as_u64().unwrap()));
        (s, out)
    };
    // The kinds of color on the solids of `n`: that of the characters or the frame, or the type's own.
    let painted = |s: &Session, n: &Node| {
        let doc = &s.doc().unwrap().doc;
        let art = vectorcraft_render::effects::solid_art_in(Some(doc), n).unwrap();
        let (mut characters, mut own) = (false, false);
        art.walk(&mut |c| {
            for color in c.appearance.items.iter().filter_map(|i| i.paint().color()) {
                let [r, g, b] = color.to_rgb();
                own |= g > r && g > b;
                characters |= r > g || b > g;
            }
        });
        (characters, own)
    };
    for id in ["threeD.extrude", "threeD.rotate"] {
        for (what, n) in [("below", own(1)), ("above", own(0)), ("with a frame", framed(own(1)))] {
            let (s, out) = outlined(n, Some(id));
            let [only] = out.children().unwrap().as_slice() else { panic!("{id}, {what}: one path") };
            assert_eq!(only.appearance.items.iter().map(AppearanceItem::paint).collect::<Vec<_>>(), [&green], "{id}, {what}");
            assert_eq!(painted(&s, &out), (false, true), "{id}, {what}: only the type's own color");
            let whole = only.geometric_bounds().unwrap();
            assert_eq!(whole.width() > 200.0, what == "with a frame", "{id}, {what}: {whole:?}");
        }
    }
    let (_, flat) = outlined(own(1), None);
    let (_, plain) = outlined(type_of_two_runs(100, blue), Some("threeD.rotate"));
    let [flat, plain] = [flat, plain].map(|n| n.children().unwrap().len());
    // "HiHi" and the outline that the own fill paints.
    assert_eq!((flat, plain), (5, 4));
}

/// A stroke on the characters of type that is scaled unevenly becomes a filled path. The one path that Create
/// Outlines makes of such type with a 3D effect covers that stroke too, once at its place in the document, in the
/// type's own paint.
#[test]
fn create_outlines_of_3d_type_covers_the_strokes_of_unevenly_scaled_characters() {
    let green = Paint::solid(Color::rgb8(0, 255, 0));
    let bounds = |stroke: Paint| {
        let mut n = type_of_two_runs(100, Color::rgb8(0, 0, 255));
        n.appearance = Appearance { items: vec![AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(green.clone()))], ..Default::default() }.into();
        n.appearance.effects.push(effect("threeD.rotate", json!({})));
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.xf *= Affine::scale_non_uniform(2.0, 1.0);
        for run in &mut t.runs {
            (run.style.stroke, run.style.stroke_width) = (stroke.clone(), 4.0);
        }
        let mut s = holding(vec![n], &[100]);
        let reply = run(&mut s, "type.createOutlines", json!({}));
        let out = node(&s, NodeId(reply["ids"][0].as_u64().unwrap()));
        let [only] = out.children().unwrap().as_slice() else { panic!("one path") };
        assert_eq!(only.appearance.items.iter().map(AppearanceItem::paint).collect::<Vec<_>>(), [&green]);
        only.geometric_bounds().unwrap()
    };
    let (letters, stroked) = (bounds(Paint::None), bounds(Paint::solid(Color::rgb8(255, 0, 0))));
    // Half of the 4 pt stroke is outside the letters: 2 pt up and down, and 4 pt left and right.
    let grown = [letters.x0 - stroked.x0, stroked.x1 - letters.x1, letters.y0 - stroked.y0, stroked.y1 - letters.y1];
    for (grown, want) in grown.into_iter().zip([4.0, 4.0, 2.0, 2.0]) {
        assert!((grown - want).abs() < 0.1, "{letters:?} {stroked:?}");
    }
}

/// The outlines that Create Outlines makes of "HiHi" with Rotate and the fills and strokes of `look`, and an
/// inline graphic of `art` after the letters: for each from the bottom up, whether it is the graphic.
fn graphics_among_3d_outlines(look: Appearance, art: Node) -> Vec<bool> {
    let mut n = type_of_two_runs(100, Color::rgb8(0, 0, 255));
    n.appearance = look.into();
    n.appearance.effects.push(effect("threeD.rotate", json!({})));
    let graphic = vectorcraft_doc::InlineArt { bounds: art.geometric_bounds(), ..vectorcraft_doc::InlineArt::new("Graphic") };
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    let style = t.runs[0].style.clone();
    t.runs.push(vectorcraft_doc::TextRun::inline(graphic, style));
    let mut s = holding(vec![n], &[100]);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.symbols.push(Symbol { dynamic: false, name: "Graphic".into(), art: Arc::new(art) });
    let reply = run(&mut s, "type.createOutlines", json!({}));
    let out = node(&s, NodeId(reply["ids"][0].as_u64().unwrap()));
    out.children().unwrap().iter().map(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })).collect()
}

/// The 3D effect on type leaves an inline graphic out. On the outlines it draws no solid beside a graphic with an
/// image in it, so they keep the paths of the characters.
#[test]
fn create_outlines_of_3d_type_keeps_its_characters_beside_an_image_in_a_graphic() {
    let picture = vectorcraft_doc::ImageObject {
        key: "picture".into(),
        width: 10,
        height: 10,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let picture = Node::new(NodeId(0), NodeKind::Image(Box::new(picture)));
    let green = || Appearance::basic(Paint::solid(Color::rgb8(0, 255, 0)), Paint::None, 0.0);
    // "HiHi", the graphic and the outline that the own fill paints.
    assert_eq!(graphics_among_3d_outlines(green(), picture), [false, false, false, false, true, false]);
    assert_eq!(graphics_among_3d_outlines(green(), Node::clone(&square(0, 0.0, 0.0))), [true, false], "one path for the letters");
}

/// The one path that Create Outlines makes of type with a 3D effect is below an inline graphic when all of its
/// paint is below the characters, also with a stroke of no paint above them, and above the graphic when some of
/// its paint is above the characters.
#[test]
fn create_outlines_of_3d_type_keeps_its_paint_below_or_above_a_graphic() {
    let (green, red) = (Paint::solid(Color::rgb8(0, 255, 0)), Paint::solid(Color::rgb8(255, 0, 0)));
    let cases = [
        ("a fill below", Paint::None, 1, [false, true]),
        ("a fill above", Paint::None, 0, [true, false]),
        ("a fill below and a stroke above", red.clone(), 1, [true, false]),
        ("a fill and a stroke below", red, 2, [false, true]),
    ];
    for (what, stroke, below, order) in cases {
        let mut look = Appearance::basic(green.clone(), stroke, 2.0);
        look.set_contents_at(below);
        assert_eq!(graphics_among_3d_outlines(look, Node::clone(&square(0, 0.0, 0.0))), order, "{what}");
    }
}

/// A blue square with a red stroke, or with `filled` off the stroke alone.
fn stroked_square(id: u64, filled: bool) -> Node {
    let mut n = Node::clone(&square(id, 60.0, 60.0));
    let fill = if filled { Paint::solid(Color::rgb8(0, 0, 255)) } else { Paint::None };
    n.appearance = Appearance::basic(fill, Paint::solid(Color::rgb8(255, 0, 0)), 6.0).into();
    n
}

/// Outline Stroke keeps the stroke of a path with a fill under a 3D effect that builds solids, a brushed stroke and a
/// stroke with a geometry effect of its own under any 3D effect, and any stroke under Revolve. It outlines the stroke of
/// a path without a fill under Extrude & Bevel, of one under Rotate, and of other selected paths.
#[test]
fn outline_stroke_keeps_the_strokes_that_faces_are_built_from() {
    const COMMAND: &str = "object.path.outlineStroke";
    for id in ["threeD.extrude", "threeD.inflate", "threeD.revolve"] {
        stays_for_the_faces(&mut in_3d_group(stroked_square(100, true), id), COMMAND, json!({}), id);
    }
    let mut brushed = stroked_square(100, false);
    brushed.appearance.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
    stays_for_the_faces(&mut in_3d_group(brushed, "threeD.rotate"), COMMAND, json!({}), "a brushed stroke");
    let mut moved = stroked_square(100, false);
    moved.appearance.stroke_mut().unwrap().effects.push(effect("distort.transform", json!({"moveH": 20})));
    stays_for_the_faces(&mut in_3d_group(moved, "threeD.rotate"), COMMAND, json!({}), "a stroke with an effect of its own");
    stays_for_the_faces(&mut in_3d_group(stroked_square(100, false), "threeD.revolve"), COMMAND, json!({}), "a turned path without a fill");

    for (filled, id) in [(false, "threeD.extrude"), (true, "threeD.rotate")] {
        let mut s = in_3d_group(stroked_square(100, filled), id);
        let reply = run(&mut s, COMMAND, json!({}));
        assert!(reply["warning"].is_null() && reply["leftLive"].is_null(), "{id}: {reply}");
        let outlined = s.doc().unwrap().doc.node(NodeId(100)).is_none_or(|made| *made != stroked_square(100, filled));
        assert!(outlined, "{id}: the stroke is outlined");
    }

    let mut around = Node::group(NodeId(200), vec![Arc::new(stroked_square(100, true)), square(201, 20.0, 150.0)]);
    around.appearance.effects.push(effect("threeD.extrude", json!({})));
    let mut s = holding(vec![around, stroked_square(110, true)], &[100, 110]);
    let steps = undo_steps(&s);
    let reply = run(&mut s, COMMAND, json!({}));
    assert_eq!(reply["leftLive"], json!([100]), "{reply}");
    assert!(reply["warning"].as_str().is_some_and(|w| w.contains("3D effect around")), "{reply}");
    assert!(node(&s, NodeId(100)) == stroked_square(100, true), "the path in the 3D group stays");
    assert_eq!(undo_steps(&s), steps + 1, "the other path is outlined in one undo step");
}

/// The options of Object › Expand… leave out what Expand keeps for the faces of a 3D effect around the selection.
/// Expand fails for a selection without any option, and the menu item is dimmed.
#[test]
fn expand_info_leaves_out_what_3d_faces_keep() {
    let ramp = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    let mut graded = stroked_square(100, true);
    graded.appearance.set_fill(ramp.clone());
    let mut moved = Node::clone(&square(100, 60.0, 60.0));
    moved.appearance = Appearance::basic(ramp, Paint::None, 0.0).into();
    moved.appearance.fill_mut().unwrap().effects.push(effect("distort.transform", json!({"moveH": 20})));
    // Type in one color, which is outlined in a group without effects. The faces leave out the group's own stroke.
    let of_type = || painted_group(100, vec![Arc::new(type_of_two_runs(101, Color::rgb8(255, 0, 0)))]);
    let mut held = of_type();
    held.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    // Type whose characters have a fill and a stroke, and type with a gradient and a stroke of its own.
    let type_with = |fill: Paint, stroke: Paint| {
        let mut n = type_of_two_runs(100, Color::BLACK);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        for run in &mut t.runs {
            (run.style.fill, run.style.stroke, run.style.stroke_width) = (fill.clone(), stroke.clone(), 2.0);
        }
        n
    };
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let outlined = type_with(Paint::solid(Color::BLACK), red);
    let mut own = type_with(Paint::None, Paint::None);
    own.appearance = graded.appearance.clone();
    let cases = [
        ("type with a stroke", outlined.clone(), "threeD.extrude", [true, false, false, false]),
        ("type with a stroke, turned", outlined.clone(), "threeD.rotate", [true, false, true, false]),
        ("type with a stroke, revolved", outlined, "threeD.revolve", [true, false, false, false]),
        ("type with a gradient of its own", own.clone(), "threeD.extrude", [true, false, false, false]),
        ("type with a gradient of its own, turned", own, "threeD.rotate", [true; 4]),
        ("a group with an effect", held, "threeD.extrude", [false; 4]),
        ("a group without effects", of_type(), "threeD.extrude", [true, false, false, false]),
        ("a fill and a stroke", stroked_square(100, true), "threeD.extrude", [false; 4]),
        ("a fill and a stroke, turned", stroked_square(100, true), "threeD.rotate", [false, false, true, false]),
        ("a stroke alone", stroked_square(100, false), "threeD.extrude", [false, false, true, false]),
        ("a gradient and a stroke", graded.clone(), "threeD.extrude", [false; 4]),
        ("a gradient and a stroke, turned", graded, "threeD.rotate", [false, true, true, true]),
        ("a gradient with an effect of its own", moved, "threeD.rotate", [false; 4]),
        ("a stroke alone, revolved", stroked_square(100, false), "threeD.revolve", [false; 4]),
        ("type in two colors", type_of_two_runs(100, Color::BLACK), "threeD.rotate", [false; 4]),
    ];
    for (what, n, id, expected) in cases {
        let mut s = in_3d_group(n, id);
        let info = run(&mut s, "object.expand.info", json!({}));
        let options = ["object", "fill", "stroke", "gradient"].map(|key| info[key] == json!(true));
        assert_eq!(options, expected, "{what}: {info}");
        let any = expected.contains(&true);
        assert_eq!(crate::cmd::expand::has_expandable(&s), any, "{what}");
        assert_eq!(s.execute("object.expand", &json!({"steps": 4})).is_ok(), any, "{what}: Expand");
    }

    // Expand Appearance makes art of the 3D effect of a selected group first.
    let mut s = in_3d_group(stroked_square(100, true), "threeD.extrude");
    s.select(|_, sel| sel.set([NodeId(200)])).unwrap();
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["stroke"], json!(true));
}

/// The faces leave out the shadow of a group in a group with a 3D effect, so Expand Appearance leaves that group.
/// Object › Expand leaves blends and symbol instances in that group and expands them in a group without a shadow.
#[test]
fn expand_leaves_live_objects_in_a_group_that_3d_faces_read() {
    let of_member = |member: Arc<Node>, effects: &[Effect]| {
        let mut group = Node::group(NodeId(100), vec![member]);
        group.appearance.effects.extend_from_slice(effects);
        in_3d_group(group, "threeD.rotate")
    };
    let members =
        [("blend", Arc::new(blend(101, vec![square(102, 20.0, 60.0), square(103, 90.0, 60.0)]))), ("symbol instance", dot(101, 20.0, 60.0))];
    for (what, member) in members {
        let mut s = of_member(member.clone(), &[effect("stylize.dropShadow", json!({}))]);
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!(info["object"], json!(false), "{what}: {info}");
        stays_for_the_faces(&mut s, "object.expand", json!({}), what);

        let mut s = of_member(member, &[]);
        run(&mut s, "object.expand", json!({}));
        assert_eq!(live_objects(&s), (0, 0), "the {what} expands");
    }
}

/// The strokes in the art of a symbol instance count for the Stroke option unless Expand keeps them for the
/// faces of a 3D effect around the instance. An instance shows its art also when the root of the art is hidden.
#[test]
fn expand_info_leaves_out_the_strokes_of_symbol_art_that_3d_faces_keep() {
    let cases = [
        ("threeD.extrude", true, true, false),
        ("threeD.rotate", true, true, true),
        ("threeD.extrude", true, false, true),
        ("threeD.extrude", false, true, false),
    ];
    for (id, root, member, stroke) in cases {
        let mut s = in_3d_group(Node::clone(&dot(100, 60.0, 60.0)), id);
        put_stroked_art(&mut s, root, member);
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["object"], &info["stroke"]), (&json!(true), &json!(stroke)), "{id}, root {root}, member {member}: {info}");
    }
}

/// Makes the art of `Dot` a group of a square and of a square with a fill and a stroke. `root` and `member` tell
/// whether the group and the second square are visible.
fn put_stroked_art(s: &mut Session, root: bool, member: bool) {
    let mut stroked = stroked_square(901, true);
    stroked.visible = member;
    let mut art = Node::group(NodeId(900), vec![Arc::new(stroked), square(902, 0.0, 0.0)]);
    art.visible = root;
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.symbols.last_mut().unwrap().art = Arc::new(art);
}

/// Expand keeps the stroke in the art of an instance in a group with Extrude & Bevel, and not that of an instance of
/// the same symbol in another group. The Stroke option counts the second one, whichever comes first.
#[test]
fn expand_info_looks_at_a_symbol_for_each_place_of_its_instances() {
    let around = |group: u64, instance: u64, id: &str| {
        let mut n = Node::group(NodeId(group), vec![dot(instance, 60.0, 60.0)]);
        n.appearance.effects.push(effect(id, json!({})));
        n
    };
    for (selected, stroke) in [(vec![101], false), (vec![111], true), (vec![101, 111], true), (vec![111, 101], true), (vec![101, 121], false)] {
        let groups = vec![around(100, 101, "threeD.extrude"), around(110, 111, "threeD.rotate"), around(120, 121, "threeD.extrude")];
        let mut s = holding(groups, &selected);
        put_stroked_art(&mut s, true, true);
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["object"], &info["stroke"]), (&json!(true), &json!(stroke)), "{selected:?}: {info}");
    }
}

/// What a message says about objects that stay for a Pathfinder or Vector Bevel effect.
const OPERATION: &str = "Pathfinder or Vector Bevel effect around";

/// The commands that make art of the appearance of an object.
const EXPANDS: [&str; 2] = ["effect.expandAppearance", "object.expand"];

/// The Pathfinder effects that take the fills and strokes of the object in front or of each object, and Vector Bevel.
const TAKES_THE_FRONT: &[&str] = &[
    "pathfinder.add",
    "pathfinder.intersect",
    "pathfinder.exclude",
    "pathfinder.minusBack",
    "pathfinder.divide",
    "pathfinder.trim",
    "pathfinder.merge",
    "pathfinder.crop",
    "pathfinder.outline",
    "stylize.vectorBevel",
];

/// A green 30 × 30 square with its top left corner at (45, 45).
fn green_square(id: u64) -> Arc<Node> {
    let mut n = Node::clone(&square(id, 45.0, 45.0));
    n.appearance.set_fill(Paint::solid(Color::rgb8(0, 200, 0)));
    Arc::new(n)
}

/// Object `n` in front of a green square in group 200 with effect `id`, with `n` selected.
fn in_front(n: Node, id: &str) -> Session {
    let selected = n.id.0;
    holding(vec![group_with(id, vec![green_square(201), Arc::new(n)])], &[selected])
}

/// `n` with an Offset Path effect of 4 points.
fn grown(mut n: Node) -> Node {
    n.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    n
}

/// Blue square 100 with effect `id`.
fn square_with(id: &str, params: Value) -> Node {
    let mut n = Node::clone(&square(100, 60.0, 60.0));
    n.appearance.effects.push(effect(id, params));
    n
}

/// `command` changes the document of `s` in one undo step and leaves its picture. Returns the reply.
fn expands_with_the_same_look(s: &mut Session, command: &str, what: &str) -> Value {
    let (before, steps) = (render(s), undo_steps(s));
    let reply = run(s, command, json!({}));
    assert_eq!(differing(&before, &render(s), 8), 0, "{what}: pixels that changed");
    assert_eq!(undo_steps(s), steps + 1, "{what}: one undo step");
    reply
}

/// Does `reply` warn about objects that stay for a Pathfinder or Vector Bevel effect?
fn warns_of_operation(reply: &Value) -> bool {
    reply["warning"].as_str().is_some_and(|w| w.contains(OPERATION))
}

/// A path with a fill and a stroke takes part as one shape in the Pathfinder or Vector Bevel effect of a group or layer
/// around it. Its fill and its stroke as objects of their own would take part as two, so the path stays.
#[test]
fn a_path_with_a_fill_and_a_stroke_stays_one_shape_of_the_effect_around_it() {
    let path = grown(stroked_square(100, true));
    let part = |id: u64, fill: bool| {
        let mut n = grown(stroked_square(id, true));
        n.appearance.items.retain(|i| i.is_fill() == fill);
        Arc::new(n)
    };
    let parts = Node::group(NodeId(100), vec![part(101, true), part(102, false)]);
    for &id in TAKES_THE_FRONT {
        for command in EXPANDS {
            stays_for(OPERATION, &mut in_front(path.clone(), id), command, json!({}), &format!("{id}, {command}"));
        }
        // Outline draws thin lines, which cover few pixels.
        let changed = differing(&render(&in_front(path.clone(), id)), &render(&in_front(parts.clone(), id)), 8);
        assert!(changed > 50 || id == "pathfinder.outline", "{id}: two objects change {changed} pixels");
    }

    let mut s = holding(vec![path, Node::clone(&green_square(201))], &[100]);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    Arc::make_mut(&mut doc.layers[0]).appearance.effects.push(effect("pathfinder.add", json!({})));
    for command in EXPANDS {
        stays_for(OPERATION, &mut s, command, json!({}), &format!("a layer with the effect, {command}"));
    }
}

/// Subtract takes only the shape of an object in front, and Hard Mix and Soft Mix take the color of its top fill. A path
/// with a fill and a stroke expands there, and Object › Expand leaves the stroke a stroke.
#[test]
fn a_path_expands_where_the_effect_around_it_draws_the_same_from_its_parts() {
    let path = grown(stroked_square(100, true));
    for id in ["pathfinder.subtract", "pathfinder.hardMix", "pathfinder.softMix"] {
        for command in EXPANDS {
            let what = format!("{id}, {command}");
            let mut s = in_front(path.clone(), id);
            let reply = expands_with_the_same_look(&mut s, command, &what);
            assert_eq!(node(&s, NodeId(100)).children().map(Vec::len), Some(2), "{what}: an object for the fill and one for the stroke");
            assert_eq!(warns_of_operation(&reply), command == "object.expand", "{what}: {reply}");
        }
    }
    let at_the_back = group_with("pathfinder.subtract", vec![Arc::new(path), green_square(201)]);
    stays_for(OPERATION, &mut holding(vec![at_the_back], &[100]), EXPANDS[0], json!({}), "the object at the back in Subtract");
}

/// A path stays where the effect around it takes a fill in another way than the art of that fill, and expands where the
/// effect draws the same from both.
#[test]
fn a_path_stays_where_the_effect_around_it_takes_its_fill_in_another_way() {
    let filled = |change: fn(&mut Appearance)| {
        let mut n = Node::clone(&square(100, 60.0, 60.0));
        change(&mut n.appearance);
        n
    };
    let two_fills = filled(|a| a.items.insert(0, red_fill().items[0].clone()));
    let clear = filled(|a| a.fill_mut().unwrap().opacity = 0.5);
    let recolored = filled(|a| a.fill_mut().unwrap().effects.push(effect("adjust.hueSaturation", json!({"hue": 120}))));
    let larger = filled(|a| a.fill_mut().unwrap().effects.push(effect("path.offsetPath", json!({"offset": 4}))));
    let stroked = |change: fn(&mut StrokeLayer)| {
        let mut n = stroked_square(100, true);
        change(n.appearance.stroke_mut().unwrap());
        n
    };
    let recolored_stroke = stroked(|st| st.effects.push(effect("adjust.hueSaturation", json!({"hue": 120}))));
    let clear_stroke = stroked(|st| st.opacity = 0.5);
    let (hard, soft, bevel) = ("pathfinder.hardMix", "pathfinder.softMix", "stylize.vectorBevel");
    for (what, n, stays, expands) in [
        ("a recolored stroke", recolored_stroke, vec!["pathfinder.add"], vec![hard, soft]),
        ("a stroke at 50%", clear_stroke, vec![hard, soft], vec![]),
        ("two fills", two_fills, vec![hard, soft], vec!["pathfinder.subtract"]),
        ("a fill at 50%", clear, vec![hard, soft, bevel], vec!["pathfinder.add"]),
        ("a recolored fill", recolored, vec![hard, soft], vec!["pathfinder.add", bevel]),
        ("a larger fill", larger, vec![bevel], vec!["pathfinder.add", "pathfinder.divide", hard]),
    ] {
        for id in stays {
            stays_for(OPERATION, &mut in_front(n.clone(), id), EXPANDS[0], json!({}), &format!("{what}, {id}"));
        }
        for id in expands {
            let reply = expands_with_the_same_look(&mut in_front(n.clone(), id), EXPANDS[0], &format!("{what}, {id}"));
            assert!(reply["warning"].is_null(), "{what}, {id}: {reply}");
        }
    }
}

/// An Outline Stroke effect that works on the art of a path paints the stroke as a fill. In a group with an Add effect
/// the path keeps a gradient in that fill, and Object › Expand tells so, alone and beside a gradient that expands. A
/// plain color leaves nothing to expand.
#[test]
fn expand_tells_when_an_effect_around_a_path_keeps_the_gradient_that_its_own_effect_paints() {
    let gradient = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let outlined = |stroke: Paint| {
        let mut n = stroked_square(100, true);
        n.appearance.stroke_mut().unwrap().paint = stroke;
        n.appearance.effects.push(effect("path.outlineStroke", json!({"onArt": true, "width": 10.0})));
        n
    };
    let params = || json!({"object": false, "fill": true, "stroke": false, "steps": 4});
    stays_for(OPERATION, &mut in_front(outlined(gradient()), "pathfinder.add"), "object.expand", params(), "a gradient");
    let plain = outlined(Paint::solid(Color::rgb8(255, 0, 0)));
    stays_for("nothing to expand", &mut in_front(plain, "pathfinder.add"), "object.expand", params(), "a plain color");

    let mut other = Node::clone(&square(300, 140.0, 140.0));
    other.appearance.set_fill(gradient());
    let group = group_with("pathfinder.add", vec![green_square(201), Arc::new(outlined(gradient()))]);
    let mut s = holding(vec![group, other.clone()], &[100, 300]);
    let held = node(&s, NodeId(200));
    let reply = run(&mut s, "object.expand", params());
    assert!(warns_of_operation(&reply), "{reply}");
    assert!(node(&s, NodeId(200)) == held, "the path in the group stays");
    assert!(s.doc().unwrap().doc.node(NodeId(300)).is_none_or(|n| *n != other), "the other gradient expands");
}

/// The other selected objects expand beside one that stays for the effect around it.
#[test]
fn the_other_objects_expand_beside_one_that_the_effect_around_it_keeps() {
    for command in EXPANDS {
        let group = group_with("pathfinder.add", vec![green_square(201), Arc::new(grown(stroked_square(100, true)))]);
        let mut s = holding(vec![group, grown(Node::clone(&square(300, 140.0, 140.0)))], &[100, 300]);
        let held = node(&s, NodeId(200));
        let reply = expands_with_the_same_look(&mut s, command, command);
        assert!(warns_of_operation(&reply), "{command}: {reply}");
        assert!(node(&s, NodeId(200)) == held, "{command}: the path in the group stays");
        assert!(node(&s, NodeId(300)).appearance.effects.is_empty(), "{command}: the other path expands");
    }
}

/// An object stays in a group with an Add effect when its art has other shapes, or other fills and strokes, than the
/// effect takes from it.
#[test]
fn objects_whose_art_has_other_shapes_or_paint_stay_for_the_effect_around_them() {
    let filled = || Node::clone(&square(100, 60.0, 60.0));
    let mut shaded_fill = filled();
    shaded_fill.appearance.fill_mut().unwrap().effects.push(effect("stylize.dropShadow", json!({})));
    let mut brushed = stroked_square(100, false);
    brushed.appearance.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
    let mut two_sizes = filled();
    let mut red = red_fill().items[0].clone();
    red.effects_mut().push(effect("path.offsetPath", json!({"offset": 8})));
    two_sizes.appearance.items.insert(0, red);
    let objects = [
        ("a group with a stroke", painted_group(100, vec![square(101, 60.0, 60.0)])),
        ("a blur", square_with("blur.gaussian", json!({"radius": 4}))),
        ("a color adjustment", square_with("adjust.hueSaturation", json!({"hue": 120}))),
        ("crop marks", square_with("cropMarks", json!({}))),
        ("a 3D effect", square_with("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 60.0, "rotationZ": 0.0}))),
        ("a shadow of the fill", shaded_fill),
        ("a brushed stroke", brushed),
        ("two fills of different sizes", two_sizes),
    ];
    for (what, n) in objects {
        stays_for(OPERATION, &mut in_front(n, "pathfinder.add"), EXPANDS[0], json!({}), what);
    }
}

/// An object expands in any group with a Pathfinder or Vector Bevel effect when its art is one path with the fill and the
/// shape that the effect takes from it. The shadow of an object takes no part in a Pathfinder effect, before and after.
#[test]
fn objects_whose_art_gives_the_effect_around_them_the_same_expand() {
    let moved = square_with("distort.transform", json!({"moveH": 10}));
    let mut joined = Node::group(NodeId(100), vec![square(101, 60.0, 60.0), square(102, 75.0, 75.0)]);
    joined.appearance.effects.push(effect("pathfinder.add", json!({})));
    let shaded = square_with("stylize.dropShadow", json!({}));
    let all = TAKES_THE_FRONT.iter().copied().chain(["pathfinder.subtract", "pathfinder.hardMix", "pathfinder.softMix"]);
    let cases = all
        .flat_map(|id| [("a moved path", &moved, id), ("a group with a Pathfinder effect", &joined, id)])
        .chain(["pathfinder.add", "pathfinder.divide"].map(|id| ("a shadow", &shaded, id)));
    for (what, n, id) in cases {
        let what = format!("{what}, {id}");
        let reply = expands_with_the_same_look(&mut in_front(n.clone(), id), EXPANDS[0], &what);
        assert!(reply["warning"].is_null(), "{what}: {reply}");
    }
}

/// An image has no shape or paint for a Pathfinder or Vector Bevel effect. Its color adjustment goes into its pixels beside
/// the two overlapping paths that the effect takes.
#[test]
fn a_recolored_image_expands_beside_the_paths_that_an_effect_takes() {
    for id in ["pathfinder.hardMix", "pathfinder.softMix", "pathfinder.add", "pathfinder.divide", "stylize.vectorBevel"] {
        let mut s = holding(vec![Node::clone(&square(100, 60.0, 60.0))], &[100]);
        let image = NodeId(run(&mut s, "object.rasterize", json!({"ppi": 72}))["id"].as_u64().unwrap());
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut picture = Arc::unwrap_or_clone(doc.remove(image).unwrap());
        assert!(matches!(picture.kind, NodeKind::Image(_)));
        picture.appearance.effects.push(effect("adjust.hueSaturation", json!({"hue": 120})));
        let group = group_with(id, vec![green_square(201), square(202, 30.0, 30.0), Arc::new(picture)]);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, group).unwrap();
        doc.fix_next_id();
        s.select(|_, sel| sel.set([image])).unwrap();
        let reply = expands_with_the_same_look(&mut s, EXPANDS[0], id);
        assert!(reply["warning"].is_null(), "{id}: {reply}");
        let made = node(&s, NodeId(reply["ids"][0].as_u64().unwrap()));
        assert!(matches!(made.kind, NodeKind::Image(_)) && made.appearance.effects.is_empty(), "{id}: the adjustment is in the pixels");
    }
}

/// Add takes the fill and stroke of the front object in a group inside the group with the effect. That object stays, and
/// the one behind it expands.
#[test]
fn a_group_in_an_add_effect_keeps_only_the_object_that_paints_the_result() {
    let mut behind = grown(stroked_square(101, true));
    behind.kind = square(101, 80.0, 50.0).kind.clone();
    let front = grown(stroked_square(100, true));
    let nested = Node::group(NodeId(150), vec![Arc::new(behind), Arc::new(front.clone())]);
    let mut s = in_front(nested, "pathfinder.add");
    let reply = expands_with_the_same_look(&mut s, EXPANDS[0], "a group");
    assert!(warns_of_operation(&reply), "{reply}");
    assert!(node(&s, NodeId(100)) == front, "the object in front stays");
    assert_eq!(node(&s, NodeId(101)).children().map(Vec::len), Some(2), "the object behind it expands");
}

/// The options of Object › Expand… leave out the stroke, the gradient and the pattern of a path in a group with a
/// Pathfinder or Vector Bevel effect, and Expand leaves them. They count while the effect is hidden.
#[test]
fn expand_info_leaves_out_what_the_effect_around_a_path_keeps() {
    let filled = |fill: Paint| {
        let mut n = Node::clone(&square(100, 60.0, 60.0));
        n.appearance.set_fill(fill);
        n
    };
    let paths = [
        ("a fill and a stroke", stroked_square(100, true)),
        ("a stroke", stroked_square(100, false)),
        ("a gradient", filled(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))))),
        ("a pattern", filled(Paint::Pattern { pattern: "Dots".into(), xf: Default::default() })),
    ];
    let in_group = |n: &Node, id: &str, visible: bool| {
        let mut s = in_front(n.clone(), id);
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![square(910, 0.0, 0.0)]));
        doc.node_mut(NodeId(200)).unwrap().appearance.effects[0].visible = visible;
        doc.fix_next_id();
        s
    };
    let options = |s: &mut Session| {
        let info = run(s, "object.expand.info", json!({}));
        ["object", "fill", "stroke", "gradient"].map(|key| info[key] == json!(true))
    };
    for (what, n) in &paths {
        for id in ["pathfinder.add", "pathfinder.hardMix", "stylize.vectorBevel"] {
            let what = format!("{what}, {id}");
            let mut s = in_group(n, id, true);
            assert_eq!(options(&mut s), [false; 4], "{what}");
            assert!(!crate::cmd::expand::has_expandable(&s), "{what}");
            stays_for(OPERATION, &mut s, "object.expand", json!({"steps": 4}), &what);

            let mut s = in_group(n, id, false);
            assert!(options(&mut s).contains(&true), "{what}, hidden");
            let group = node(&s, NodeId(200));
            run(&mut s, "object.expand", json!({"steps": 4}));
            assert!(node(&s, NodeId(200)) != group, "{what}, hidden: the path expands");
        }
    }
}

/// Expand makes art of a symbol instance in a group with an Add effect and leaves the stroke in that art a stroke. The
/// Stroke option does not count it.
#[test]
fn expand_keeps_the_stroke_in_symbol_art_for_the_effect_around_the_instance() {
    let mut s = in_front(Node::clone(&dot(100, 60.0, 60.0)), "pathfinder.add");
    put_stroked_art(&mut s, true, true);
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((&info["object"], &info["stroke"]), (&json!(true), &json!(false)), "{info}");

    let reply = expands_with_the_same_look(&mut s, "object.expand", "a symbol instance");
    assert!(warns_of_operation(&reply), "{reply}");
    assert_eq!(live_objects(&s), (0, 0), "the instance becomes art");
    let mut strokes = 0;
    s.doc().unwrap().doc.walk(|n| strokes += usize::from(n.appearance.stroke_width() > 0.0));
    assert_eq!(strokes, 1, "the stroke stays a stroke");
}

/// A path with a fill and a stroke expands in a compound shape, which gives an effect around it only its area, under a
/// hidden effect, under Trap, which takes only fills, and with the group that has the effect.
#[test]
fn objects_expand_where_no_effect_takes_their_shapes() {
    let path = || grown(stroked_square(100, true));
    let mut shape = Node::group(NodeId(150), vec![Arc::new(path())]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = red_fill().into();
    let mut in_shape = in_front(shape, "pathfinder.add");
    in_shape.select(|_, sel| sel.set([NodeId(100)])).unwrap();
    let mut hidden = group_with("pathfinder.add", vec![green_square(201), Arc::new(path())]);
    hidden.appearance.effects[0].visible = false;
    let mut whole = in_front(path(), "pathfinder.add");
    whole.select(|_, sel| sel.set([NodeId(200)])).unwrap();
    let cases = [
        ("a compound shape", in_shape),
        ("a hidden effect", holding(vec![hidden], &[100])),
        ("Trap", in_front(path(), "pathfinder.trap")),
        ("the group with the effect", whole),
    ];
    for (what, mut s) in cases {
        let reply = expands_with_the_same_look(&mut s, EXPANDS[0], what);
        assert!(reply["warning"].is_null(), "{what}: {reply}");
    }
}

/// An instance stays when the stroke of a group around it can't become art, which is so in a group with a 3D effect
/// and when the group is not selected. The options do not count the instance, and Expand fails for it alone.
#[test]
fn expand_info_leaves_out_instances_that_group_paint_keeps() {
    let group = || painted_group(100, vec![square(102, 20.0, 20.0), dot(101, 60.0, 60.0)]);
    let cases = [
        ("a group in a 3D group", in_3d_group(group(), "threeD.rotate"), false),
        ("an instance in a group", holding(vec![group()], &[101]), false),
        ("with another instance", holding(vec![group(), Node::clone(&dot(103, 100.0, 120.0))], &[101, 103]), true),
        ("a group", holding(vec![group()], &[100]), true),
    ];
    for (what, mut s, any) in cases {
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["object"], &info["symbolArt"].is_null()), (&json!(any), &!any), "{what}: {info}");
        assert_eq!(crate::cmd::expand::has_expandable(&s), any, "{what}");
        assert_eq!(s.execute("object.expand", &json!({})).is_ok(), any, "{what}: Expand");
    }
}

/// The options also leave out type, envelopes and strokes that Expand leaves because an effect keeps the stroke of the
/// group around them live. Without that effect the stroke becomes a path, and they count. Plain letters become
/// outlines in both groups, and the outlines keep the stroke of the letters.
#[test]
fn expand_info_leaves_out_type_envelopes_and_strokes_that_group_paint_keeps() {
    let in_group = |member: &Node, reshaped: bool| {
        let mut group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(member.clone())]);
        group.appearance.effects.extend(reshaped.then(|| effect("path.offsetPath", json!({"offset": 4}))));
        holding(vec![group], &[102])
    };
    let options = |s: &mut Session| {
        let info = run(s, "object.expand.info", json!({}));
        ["object", "fill", "stroke"].map(|key| info[key] == json!(true))
    };
    let members = type_with_more_than_letters(102).into_iter().chain(envelopes(102)).chain([("stroked path", stroked_square(102, true))]);
    for (what, member) in members {
        let mut s = in_group(&member, true);
        assert_eq!(options(&mut s), [false; 3], "{what}");
        assert!(!crate::cmd::expand::has_expandable(&s), "{what}");
        assert!(s.execute("object.expand", &json!({})).is_err(), "{what}: Expand");

        let mut s = in_group(&member, false);
        assert!(options(&mut s).contains(&true), "{what}: the group's stroke becomes a path");
        assert!(crate::cmd::expand::has_expandable(&s), "{what}: the group's stroke becomes a path");
        run(&mut s, "object.expand", json!({}));
    }

    let [_, (_, mut letters)] = type_with_more_than_letters(102);
    let NodeKind::Text(t) = &mut letters.kind else { panic!("type") };
    t.xf = Affine::IDENTITY;
    for (reshaped, stroke) in [(true, false), (false, true)] {
        let mut s = in_group(&letters, reshaped);
        assert_eq!(options(&mut s), [true, false, stroke], "stroked letters, reshaped: {reshaped}");
        run(&mut s, "object.expand", json!({}));
        assert_eq!(text_objects(&s), 0, "stroked letters, reshaped: {reshaped}");
    }
}

/// Hidden type gives the 3D effect around it no faces, so Object › Expand makes outlines of it.
#[test]
fn expand_outlines_hidden_type_in_a_3d_group() {
    let mut hidden = type_of_two_runs(100, Color::rgb8(0, 0, 255));
    hidden.visible = false;
    let inner = Node::group(NodeId(150), vec![Arc::new(hidden), square(151, 60.0, 60.0)]);
    let mut s = in_3d_group(inner, "threeD.rotate");
    run(&mut s, "object.expand", json!({}));
    let mut types = 0;
    s.doc().unwrap().doc.walk(|n| types += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(types, 0, "the type becomes outlines");
}

/// Object › Expand leaves an envelope and type inside a group that Expand Appearance leaves for the faces
/// around it, and expands another selected path.
#[test]
fn expand_keeps_an_envelope_and_type_in_an_object_that_3d_faces_read() {
    let mut s = holding(vec![Node::clone(&square(101, 20.0, 60.0))], &[101]);
    let made = run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}));
    let envelope = node(&s, NodeId(made["id"].as_u64().unwrap()));
    assert!(matches!(envelope.kind, NodeKind::Envelope { .. }));
    let mut group = Node::group(NodeId(100), vec![Arc::new(envelope), Arc::new(type_of_two_runs(102, Color::rgb8(255, 0, 0)))]);
    group.appearance = red_stroke().into();
    group.appearance.effects.push(effect("path.outlineStroke", json!({})));
    let mut around = Node::group(NodeId(200), vec![Arc::new(group)]);
    around.appearance.effects.push(effect("threeD.rotate", json!({})));
    let mut other = Node::clone(&square(300, 120.0, 120.0));
    other.appearance = red_stroke().into();

    stays_for_the_faces(&mut holding(vec![around.clone()], &[100]), "object.expand", json!({}), "alone");
    let mut s = holding(vec![around, other.clone()], &[100, 300]);
    let held = node(&s, NodeId(100));
    let reply = run(&mut s, "object.expand", json!({}));
    let warnings = reply["warning"].as_str().unwrap_or_default().matches("3D effect around").count();
    assert_eq!(warnings, 1, "one warning: {reply}");
    assert!(node(&s, NodeId(100)) == held, "the group stays as it was");
    assert!(s.doc().unwrap().doc.node(NodeId(300)).is_none_or(|n| *n != other), "the other path expands");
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

/// `command` with `params` does not change the drawing, and Undo takes it back in one step.
fn command_keeps_look(s: &mut Session, command: &str, params: Value, what: &str) -> Value {
    let (before, layers, steps) = (render(s), s.doc().unwrap().doc.layers.clone(), undo_steps(s));
    let reply = run(s, command, params);
    assert_eq!(differing(&before, &render(s), 32), 0, "{what}: pixels that {command} changed");
    assert_eq!(undo_steps(s), steps + 1, "{what}: one undo step");
    let changed = s.doc().unwrap().doc.clone();
    run(s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.layers == layers, "{what}: Undo brings the art back");
    run(s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.layers == changed.layers, "{what}: Redo makes the same art");
    reply
}

/// The colors of the visible strokes of the paths in the document.
fn stroke_colors(s: &Session) -> Vec<Paint> {
    let mut out = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            out.extend(n.appearance.items.iter().filter_map(|i| match i {
                AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() => Some(st.paint.clone()),
                _ => None,
            }));
        }
    });
    out
}

/// The group's stroke goes around the square and not around the instance, also when the instance's art
/// takes its place. A group in between and a painted layer count as well.
#[test]
fn breaking_a_link_in_a_painted_group_keeps_its_look() {
    let members = || vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)];
    let nested = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(Node::group(NodeId(103), vec![dot(102, 100.0, 20.0)]))]);
    for (what, group) in [("member", painted_group(100, members())), ("in a group in the group", nested)] {
        for command in ["symbol.breakLink", "symbol.delete"] {
            let params = if command == "symbol.delete" { json!({"name": "Dot"}) } else { json!({}) };
            let mut s = holding(vec![group.clone()], &[102]);
            let reply = command_keeps_look(&mut s, command, params, what);
            assert_eq!(live_objects(&s), (0, 0), "{what}: {command}");
            assert_eq!(stroke_colors(&s), [Paint::solid(Color::rgb8(255, 0, 0))], "{what}: {command} makes a path of the group's stroke");
            assert!(reply["leftLive"].is_null(), "{reply}");
            for id in [100, 101] {
                assert!(s.doc().unwrap().doc.node(NodeId(id)).is_some(), "{what}: object {id} keeps its id");
            }
        }
    }

    let mut s = holding(members().iter().map(|n| Node::clone(n)).collect(), &[102]);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = doc.layers[0].id;
    doc.node_mut(layer).unwrap().appearance = red_stroke().into();
    command_keeps_look(&mut s, "symbol.breakLink", json!({}), "layer");
    assert_eq!(live_objects(&s), (0, 0));
}

/// The faces of a 3D effect around an instance follow the instance's own stroke, which its Outline Stroke effect
/// outlines. The group of its art keeps that stroke there, and has none where no 3D effect reads it, as an instance
/// does not draw it.
#[test]
fn breaking_a_link_in_a_3d_group_keeps_the_own_stroke_of_the_instance() {
    let turn = effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}));
    let around = |solid: bool, own: Appearance| {
        let mut instance = Node::clone(&dot(100, 60.0, 60.0));
        instance.appearance = Appearance { effects: vec![effect("path.outlineStroke", json!({}))], ..own }.into();
        let mut group = Node::group(NodeId(200), vec![Arc::new(instance), square(201, 20.0, 150.0)]);
        group.appearance.effects.extend(solid.then(|| turn.clone()));
        holding(vec![group], &[100])
    };
    for solid in [true, false] {
        for (command, params) in [("symbol.breakLink", json!({})), ("symbol.delete", json!({"name": "Dot"}))] {
            let mut s = around(solid, red_stroke());
            let before = render(&s);
            let follows = differing(&render(&around(solid, Appearance::default())), &before, 32) > 100;
            assert_eq!(follows, solid, "{command}: the faces follow the stroke");
            run(&mut s, command, params);
            let changed = differing(&before, &render(&s), 32);
            assert!(changed < 40, "{command} changed {changed} pixels, with a 3D effect: {solid}");
            let group = node(&s, NodeId(200));
            let art = &group.children().unwrap()[0];
            assert!(matches!(art.kind, NodeKind::Group { .. }), "{command}: a group of the art");
            let own = if solid { red_stroke().items } else { vec![] };
            assert_eq!(art.appearance.items, own, "{command}, with a 3D effect: {solid}");
        }
    }
}

/// Delete Symbol expands the instances in the art of the other symbols too. The instances of a dynamic
/// symbol can change the stroke of a group in it, so there it stays the group's.
#[test]
fn deleting_a_symbol_keeps_the_look_of_painted_groups_in_other_symbols() {
    for dynamic in [false, true] {
        let shown = Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
        let mut s = holding(vec![shown], &[]);
        let card = painted_group(910, vec![square(911, 20.0, 20.0), dot(912, 100.0, 20.0)]);
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.symbols.push(Symbol { dynamic, name: "Card".into(), art: Arc::new(card) });
        doc.fix_next_id();
        let before = render(&s);
        let reply = run(&mut s, "symbol.delete", json!({"name": "Dot"}));
        let art = s.doc().unwrap().doc.symbols.iter().find(|sym| sym.name == "Card").unwrap().art.clone();
        assert_eq!(art.appearance.items.is_empty(), !dynamic, "dynamic {dynamic}: the stroke on the group");
        if dynamic {
            assert_eq!(reply["warning"], json!(PAINTED_OVER));
        } else {
            assert_eq!(differing(&before, &render(&s), 32), 0);
            assert!(reply["warning"].is_null(), "{reply}");
        }
    }
}

#[test]
fn breaking_a_link_in_edited_symbol_art_keeps_a_group_with_overridden_paint() {
    for overridden in [false, true] {
        let mut shown = Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
        if overridden {
            shown.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..SymbolOverride::default() });
        }
        let mut s = holding(vec![shown], &[]);
        let card = painted_group(910, vec![square(911, 20.0, 20.0), dot(912, 100.0, 20.0)]);
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.symbols.push(Symbol { dynamic: true, name: "Card".into(), art: Arc::new(card) });
        doc.fix_next_id();
        let reply = run(&mut s, "symbol.edit", json!({"name": "Card"}));
        let layer = node(&s, NodeId(reply["layer"].as_u64().unwrap()));
        let group = &layer.children().unwrap()[0];
        let group_id = group.id;
        let instance = group.children().unwrap()[1].id;
        let result = s.execute("symbol.breakLink", &json!({"ids": [instance.0]}));
        if overridden {
            assert!(result.unwrap_err().to_string().contains("fill or stroke of a group"));
            assert!(matches!(node(&s, instance).kind, NodeKind::SymbolInstance { .. }));
            assert!(node(&s, group_id).appearance.stroke().is_some());
        } else {
            result.unwrap();
            assert!(node(&s, group_id).appearance.items.is_empty());
        }
    }
}

/// An instance of a symbol that the document lacks has no art to take its place.
#[test]
fn breaking_a_link_to_a_missing_symbol_leaves_the_group_as_it_is() {
    let missing = Node::new(NodeId(102), NodeKind::SymbolInstance { symbol: "Gone".into(), xf: Affine::IDENTITY });
    let group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(missing)]);
    let mut s = holding(vec![group], &[102]);
    let layers = s.doc().unwrap().doc.layers.clone();
    // Whether the command fails is not the point here.
    let _ = s.execute("symbol.breakLink", &json!({}));
    assert!(s.doc().unwrap().doc.layers == layers, "the group keeps its stroke");
}

/// The group's stroke goes around the letter and not around the graphic in the text.
#[test]
fn flattening_type_with_a_graphic_in_a_painted_group_keeps_its_look() {
    use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 60.0, ..CharStyle::default() };
    let mut text = TextObject::point(craft_geom::Point::new(30.0, 120.0), "H", style.clone());
    text.runs.push(TextRun::inline(InlineArt::new("Dot"), style));
    let text = Node::new(NodeId(101), NodeKind::Text(Box::new(text)));
    let mut s = holding(vec![painted_group(100, vec![Arc::new(text)])], &[100]);
    let before = render(&s);
    run(&mut s, "object.flattenTransparency", json!({"textToOutlines": true}));
    let mut live_type = 0;
    node(&s, NodeId(100)).walk(&mut |n| live_type += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(live_type, 0, "the type is outlined");
    let changed = differing(&before, &render(&s), 32);
    assert!(changed < 100, "{changed} pixels changed");
}

/// A stroke of no weight draws when its Rasterize effect has a white background, over the shapes of the
/// members.
#[test]
fn breaking_a_link_keeps_the_background_of_a_weightless_group_stroke() {
    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]);
    let stroke = group.appearance.stroke_mut().unwrap();
    stroke.width = 0.0;
    stroke.effects.push(effect("rasterize", json!({"background": "white"})));
    let mut s = holding(vec![group], &[102]);
    let bare = holding(vec![Node::group(NodeId(100), vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)])], &[]);
    assert!(differing(&render(&bare), &render(&s), 32) > 100, "the background shows");
    command_keeps_look(&mut s, "symbol.breakLink", json!({}), "weightless stroke");
    assert_eq!(live_objects(&s), (0, 0));
}

/// The effect moves the group's stroke with its members, so the stroke can't be a path in the group.
#[test]
fn breaking_a_link_in_a_reshaped_painted_group_leaves_the_instance() {
    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]);
    group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let art = || vec![group.clone(), Node::clone(&dot(103, 100.0, 120.0))];
    let mut s = holding(art(), &[102]);
    let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    assert!(s.execute("symbol.breakLink", &json!({})).is_err());
    assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "nothing changed");

    // An instance of a symbol that the document lacks can't be broken either.
    let missing = Node::new(NodeId(104), NodeKind::SymbolInstance { symbol: "Gone".into(), xf: Affine::IDENTITY });
    let mut s = holding(vec![group.clone(), missing], &[102, 104]);
    let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    let error = s.execute("symbol.breakLink", &json!({})).unwrap_err().to_string();
    assert!(error.contains("fill or stroke of a group"), "{error}");
    assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "nothing changed beside a missing symbol");

    let mut s = holding(art(), &[102, 103]);
    let reply = command_keeps_look(&mut s, "symbol.breakLink", json!({}), "two instances");
    assert_eq!((&reply["leftLive"], reply["warning"].is_string()), (&json!([102]), true), "{reply}");
    assert_eq!(live_objects(&s), (1, 0), "the other instance is broken");

    // Delete Symbol replaces every instance, as the definition goes.
    let mut s = holding(art(), &[]);
    let reply = run(&mut s, "symbol.delete", json!({"name": "Dot"}));
    assert_eq!(live_objects(&s), (0, 0));
    assert_eq!(reply["warning"], json!(PAINTED_OVER));
}

/// A Shaper group makes its members again from its shapes, and the steps of a blend are made of the paint of its
/// keys, so the stroke of such a group stays its own.
#[test]
fn breaking_a_link_in_a_shaper_group_or_a_blend_key_leaves_the_instance() {
    let group = || painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]);
    let mut shaper = group();
    shaper.extras_mut().shaper = Some(Box::default());
    let keys = blend(105, vec![Arc::new(group()), square(106, 20.0, 140.0)]);
    for (what, holder) in [("Shaper group", shaper), ("blend key", keys)] {
        let mut s = holding(vec![holder], &[102]);
        let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
        let error = s.execute("symbol.breakLink", &json!({})).unwrap_err().to_string();
        assert!(error.contains("fill or stroke of a group"), "{what}: {error}");
        assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "{what}: nothing changed");
    }
}

/// An object that stays because of the group next to it leaves the paint of the groups further out alone.
#[test]
fn a_group_around_an_object_that_stays_keeps_its_own_stroke() {
    let stroked = |id, x, y| {
        let mut path = Node::clone(&square(id, x, y));
        path.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 128, 0)), 10.0).into();
        Arc::new(path)
    };
    for (command, member, beside) in [
        ("symbol.breakLink", dot(102, 100.0, 20.0), dot(104, 100.0, 150.0)),
        ("object.path.outlineStroke", stroked(102, 100.0, 20.0), stroked(104, 100.0, 150.0)),
    ] {
        let mut inner = painted_group(103, vec![member]);
        inner.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
        let group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(inner)]);
        let mut s = holding(vec![group, Node::clone(&beside)], &[102, 104]);
        let before = node(&s, NodeId(100));
        let reply = command_keeps_look(&mut s, command, json!({}), "beside another object");
        assert_eq!(reply["leftLive"], json!([102]), "{command}: {reply}");
        assert!(node(&s, NodeId(100)) == before, "{command}: the outer group stays as it is");
    }
}

/// A key's Offset Path shapes what the live object draws, and the group's stroke goes around that.
#[test]
fn expanding_a_live_object_in_a_painted_group_keeps_its_look() {
    let key = || {
        let mut key = Node::new(NodeId(110), NodeKind::Intertwine { children: vec![square(111, 20.0, 60.0), square(112, 30.0, 70.0)] });
        key.appearance.effects.push(effect("path.offsetPath", json!({"offset": 8})));
        Arc::new(key)
    };
    let repeated = Node::new(NodeId(105), NodeKind::Repeat(RepeatSpec::radial(vec![key()], 3, Some(40.0))));
    for (command, live) in [("object.blend.expand", blend(105, vec![key(), square(113, 140.0, 60.0)])), ("object.repeat.expand", repeated)] {
        let mut s = holding(vec![painted_group(100, vec![Arc::new(live)])], &[105]);
        let reply = command_keeps_look(&mut s, command, json!({}), "in a painted group");
        assert!(matches!(node(&s, NodeId(105)).kind, NodeKind::Group { .. }), "{command}");
        assert!(node(&s, NodeId(100)).appearance.items.is_empty(), "{command}: the group's stroke is a path");
        assert!(reply["leftLive"].is_null(), "{reply}");
    }
}

#[test]
fn outlining_selected_repeat_type_warns_when_group_paint_stays() {
    use vectorcraft_doc::{CharStyle, TextObject};

    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 30.0, ..CharStyle::default() };
    let text = TextObject::point(craft_geom::Point::new(30.0, 120.0), "H", style);
    let text = Node::new(NodeId(106), NodeKind::Text(Box::new(text)));
    let mut key = Node::new(NodeId(110), NodeKind::Intertwine { children: vec![square(111, 20.0, 60.0), square(112, 30.0, 70.0)] });
    key.appearance.effects.push(effect("path.offsetPath", json!({"offset": 8})));
    let repeat = Node::new(NodeId(105), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(text), Arc::new(key)], 3, Some(40.0))));
    let mut group = painted_group(100, vec![Arc::new(repeat)]);
    group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let mut s = holding(vec![group], &[106]);

    let reply = run(&mut s, "object.flattenTransparency", json!({"ids": [106], "textToOutlines": true}));
    assert!(reply["warningDetails"].as_array().is_some_and(|all| all.contains(&json!(PAINTED_OVER))), "{reply}");
    assert!(matches!(node(&s, NodeId(105)).kind, NodeKind::Group { .. }));
    node(&s, NodeId(105)).walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_))));
}

/// The outline of the member's stroke is no shape that the group's stroke goes around.
#[test]
fn outlining_a_stroke_in_a_painted_group_keeps_its_look() {
    let (red, green) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 128, 0)));
    let mut member = Node::clone(&square(101, 60.0, 60.0));
    member.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), green.clone(), 20.0).into();
    let group = || painted_group(100, vec![Arc::new(member.clone())]);
    let flatten = json!({"strokesToOutlines": true});
    for (what, selected, command, params, strokes) in [
        ("the member", 101, "object.path.outlineStroke", json!({}), vec![red.clone()]),
        ("the group", 100, "object.path.outlineStroke", json!({}), vec![]),
        ("the group", 100, "object.expand", json!({"object": false, "fill": false}), vec![]),
        ("the group", 100, "object.flattenTransparency", flatten, vec![]),
    ] {
        let mut s = holding(vec![group()], &[selected]);
        assert_eq!(stroke_colors(&s), std::slice::from_ref(&green));
        command_keeps_look(&mut s, command, params, what);
        assert_eq!(stroke_colors(&s), strokes, "{command} of {what}");
        assert!(node(&s, NodeId(100)).appearance.items.is_empty(), "{command} of {what}: the group's stroke is a path");
    }

    // A compound shape counts as the path of its area.
    let mut shape = Node::group(NodeId(101), vec![square(102, 60.0, 60.0), square(103, 75.0, 60.0)]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = member.appearance.clone();
    let mut s = holding(vec![painted_group(100, vec![Arc::new(shape)])], &[101]);
    command_keeps_look(&mut s, "object.path.outlineStroke", json!({}), "a compound shape");
    let made = node(&s, NodeId(100));
    assert!(made.appearance.items.is_empty(), "the group's stroke is a path");
    made.walk(&mut |n| assert!(!n.is_compound_shape(), "the compound shape is outlined"));

    let mut reshaped = group();
    reshaped.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let mut s = holding(vec![reshaped], &[101]);
    let layers = s.doc().unwrap().doc.layers.clone();
    for (command, params) in [("object.path.outlineStroke", json!({})), ("object.expand", json!({"object": false, "fill": false}))] {
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains("fill or stroke of a group"), "{command}: the group's stroke can't be a path: {error}");
        assert!(s.doc().unwrap().doc.layers == layers, "{command}");
    }

    // The path keeps its strokes when Expand's Object step changes another object, or the command another path.
    let reshaped = s.doc().unwrap().doc.node(NodeId(100)).unwrap().clone();
    let mut other = member.clone();
    other.id = NodeId(104);
    for (command, beside) in [("object.expand", Node::clone(&dot(104, 100.0, 150.0))), ("object.path.outlineStroke", other)] {
        let mut s = holding(vec![reshaped.clone(), beside], &[101, 104]);
        let reply = command_keeps_look(&mut s, command, json!({}), "beside another object");
        assert_eq!((&reply["leftLive"], reply["warning"].is_string()), (&json!([101]), true), "{command}: {reply}");
        assert_eq!(stroke_colors(&s), std::slice::from_ref(&green), "{command}");
    }

    // Flatten Transparency makes the outlines that its option asks for all the same, with a warning.
    let mut s = holding(vec![reshaped], &[100]);
    let reply = run(&mut s, "object.flattenTransparency", json!({"strokesToOutlines": true}));
    assert!(reply["warningDetails"].as_array().is_some_and(|all| all.contains(&json!(PAINTED_OVER))), "{reply}");
    assert_eq!(stroke_colors(&s), Vec::<Paint>::new());
}

/// The own stroke of a beveled group is drawn where its Offset Path effect puts it, 20 pt outside the
/// square, and stays there after Expand Appearance.
#[test]
fn the_own_stroke_of_a_beveled_group_draws_with_its_effects() {
    let mut group = painted_group(100, vec![square(101, 80.0, 80.0)]);
    for item in group.appearance.items.iter_mut().filter(|i| !i.is_fill()) {
        item.effects_mut().push(effect("path.offsetPath", json!({"offset": 20})));
    }
    group.appearance.effects.push(effect("stylize.vectorBevel", json!({"size": 6})));
    let mut s = holding(vec![group], &[100]);
    let image = render(&s);
    let pixel = |x: usize| image.pixels[(95 * 200 + x) * 4..][..3].to_vec();
    assert_eq!([pixel(60), pixel(70)], [vec![255, 0, 0], vec![255; 3]], "the stroke and the page beside it");
    command_keeps_look(&mut s, "effect.expandAppearance", json!({}), "a beveled group");
}

/// Expand Appearance of a beveled group gives the facets of an adjusted member the colors that its
/// adjustment makes.
#[test]
fn a_beveled_group_expands_the_adjustment_of_its_member() {
    let mut member = square(101, 80.0, 80.0);
    Arc::make_mut(&mut member).appearance.effects.push(effect("addon.color.invert", json!({})));
    let mut group = Node::group(NodeId(100), vec![member]);
    group.appearance.effects.push(effect("stylize.vectorBevel", json!({"size": 6})));
    let mut s = holding(vec![group], &[100]);
    command_keeps_look(&mut s, "effect.expandAppearance", json!({}), "an adjusted member of a beveled group");
    let mut left = vec![];
    for layer in &s.doc().unwrap().doc.layers {
        layer.walk(&mut |n| left.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
    }
    assert_eq!(left, Vec::<String>::new());
}

/// Making paths of the group's stroke leaves the effects that are hidden on the group.
#[test]
fn a_painted_group_keeps_its_hidden_effects() {
    let hidden = |id: &str, params: Value| Effect { visible: false, ..effect(id, params) };
    let effects = [hidden("path.offsetPath", json!({"offset": 4})), hidden("pathfinder.add", json!({}))];
    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), dot(102, 100.0, 20.0)]);
    group.appearance.effects.extend_from_slice(&effects);
    let mut s = holding(vec![group], &[102]);
    command_keeps_look(&mut s, "symbol.breakLink", json!({}), "hidden effects");
    let made = node(&s, NodeId(100));
    assert!(made.appearance.items.is_empty(), "the group's stroke is a path");
    assert_eq!(made.appearance.effects.as_slice(), effects);
}

/// `command` changes at most the edges of what is drawn, and the groups in `converted` have their paint
/// as paths then.
fn command_keeps_shapes(s: &mut Session, command: &str, params: Value, converted: &[NodeId], what: &str) -> Value {
    let before = render(s);
    let reply = run(s, command, params);
    let changed = differing(&before, &render(s), 64);
    assert!(changed < 100, "{what}: {command} changed {changed} pixels");
    for id in converted {
        assert!(node(s, *id).appearance.items.is_empty(), "{what}: {command} makes paths of the group's stroke");
    }
    assert!(reply["leftLive"].is_null(), "{what}: {reply}");
    reply
}

/// Type whose outlines hold more than its letters, at (90, 100): a painted frame, or character strokes that
/// an uneven scale stretches.
fn type_with_more_than_letters(id: u64) -> [(&'static str, Node); 2] {
    let green = Paint::solid(Color::rgb8(0, 128, 0));
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 40.0, ..CharStyle::default() };
    let mut framed = TextObject::point(Point::new(90.0, 100.0), "HE", style.clone());
    framed.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 70.0)) };
    framed.type_path_paint = Some(Box::new(Appearance::basic(green.clone(), Paint::None, 0.0)));
    let mut stretched = TextObject::point(Point::new(90.0, 100.0), "HE", CharStyle { stroke: green, stroke_width: 8.0, ..style });
    stretched.xf *= Affine::scale_non_uniform(1.0, 1.6);
    [("frame", framed), ("stretched stroke", stretched)].map(|(what, t)| (what, Node::new(NodeId(id), NodeKind::Text(Box::new(t)))))
}

/// The group's stroke goes around the letters, and not around the paths that the type's frame and its
/// stretched strokes become.
#[test]
fn outlining_type_in_a_painted_group_keeps_its_look() {
    for (what, text) in type_with_more_than_letters(102) {
        let group = || painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(text.clone())]);
        let mut s = holding(vec![group()], &[102]);
        command_keeps_shapes(&mut s, "type.createOutlines", json!({}), &[NodeId(100)], what);
        assert_eq!(text_objects(&s), 0, "{what}");

        // Expand outlines the group's stroke too, once it is a path.
        let mut s = holding(vec![group()], &[100]);
        command_keeps_shapes(&mut s, "object.expand", json!({}), &[NodeId(100)], what);
        assert_eq!((text_objects(&s), stroke_colors(&s)), (0, vec![]), "{what}");

        let mut s = holding(vec![group()], &[100]);
        let options = json!({"textToOutlines": true});
        command_keeps_shapes(&mut s, "object.flattenTransparency", options, &[], what);
        assert_eq!(text_objects(&s), 0, "{what}");
    }
}

/// The letters of plain type are the shapes that the group paints before and after, so its stroke stays.
/// Stretched type whose only strokes are on spaces has no outlines of strokes either.
#[test]
fn outlining_plain_type_leaves_the_groups_stroke() {
    let [(_, mut plain), (_, mut spaced)] = type_with_more_than_letters(102);
    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    t.type_path_paint = None;
    let NodeKind::Text(t) = &mut spaced.kind else { panic!("type") };
    let mut spaces = t.runs[0].clone();
    spaces.text = "  ".into();
    t.runs[0].style.stroke = Paint::None;
    t.runs.push(spaces);
    for (what, text) in [("plain type", plain), ("stroked spaces", spaced)] {
        let mut s = holding(vec![painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(text)])], &[102]);
        command_keeps_shapes(&mut s, "type.createOutlines", json!({}), &[], what);
        assert_eq!(node(&s, NodeId(100)).appearance.items, red_stroke().items, "{what}");
    }
}

/// The effect on the group moves its stroke with the members, so the stroke can't be a path and the type
/// stays.
#[test]
fn outlining_type_in_a_reshaped_painted_group_leaves_it() {
    for (what, text) in type_with_more_than_letters(102) {
        let mut group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(text)]);
        group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
        let mut s = holding(vec![group.clone()], &[102]);
        let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
        let error = s.execute("type.createOutlines", &json!({})).unwrap_err().to_string();
        assert!(error.contains("fill or stroke of a group"), "{what}: {error}");
        assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "{what}: nothing changed");

        let [(_, beside), _] = type_with_more_than_letters(104);
        let mut s = holding(vec![group, beside], &[102, 104]);
        let reply = run(&mut s, "type.createOutlines", json!({}));
        assert_eq!((&reply["leftLive"], reply["warning"].is_string()), (&json!([102]), true), "{what}: {reply}");
        assert_eq!(text_objects(&s), 1, "{what}: the other type is outlined");
    }
}

fn text_objects(s: &Session) -> usize {
    let mut count = 0;
    s.doc().unwrap().doc.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Text(_))));
    count
}

/// Envelopes with Distort Appearance that hold a stroked square and an instance of `Dot`.
fn envelopes(id: u64) -> [(&'static str, Node); 2] {
    let mut stroked = Node::clone(&square(id + 1, 90.0, 20.0));
    stroked.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(0, 128, 0)), 12.0).into();
    [("stroked square", stroked), ("symbol instance", Node::clone(&dot(id + 1, 90.0, 20.0)))]
        .map(|(what, content)| (what, envelope_around(id, content)))
}

/// Envelope `id` with a mesh around `content`.
fn envelope_around(id: u64, content: Node) -> Node {
    let inside = content.id.0;
    let mut s = holding(vec![content], &[inside]);
    let made = run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}));
    let mut envelope = node(&s, NodeId(made["ids"][0].as_u64().or(made["id"].as_u64()).unwrap()));
    envelope.id = NodeId(id);
    envelope
}

#[test]
fn expand_info_counts_group_strokes_that_type_and_envelope_expansion_make_into_paths() {
    let [(_, framed), _] = type_with_more_than_letters(102);
    let [_, (_, mut envelope)] = envelopes(102);
    // A hidden effect keeps the instance out of the direct symbol expansion pass.
    let instance = Arc::make_mut(&mut envelope.children_mut().unwrap()[0]);
    instance.appearance.effects.push(Effect { visible: false, ..effect("path.offsetPath", json!({"offset": 4})) });

    let with_member = |member| holding(vec![painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(member)])], &[100]);
    let framed = with_member(framed);
    let mut plain = node(&framed, NodeId(102));
    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    t.type_path_paint = None;

    let cases = [("painted frame", framed, true), ("envelope", with_member(envelope), true), ("plain type", with_member(plain), false)];
    for (what, mut s, stroke) in cases {
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!(info["stroke"], json!(stroke), "{what}: {info}");
        if stroke {
            assert_eq!(info["symbolArt"]["stroke"], json!(true), "{what}: the stroke requires Object");
        }
    }
}

/// An envelope of type with a painted frame draws the frame before and after it expands, so the type alone
/// is no reason to count the group's stroke: the Stroke option is reported when Expand makes a path of it.
#[test]
fn expand_info_counts_the_group_stroke_around_type_in_an_envelope_as_expand_does() {
    let [(_, framed), _] = type_with_more_than_letters(103);
    let group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope_around(102, framed))]);
    let mut s = holding(vec![group], &[100]);
    let info = run(&mut s, "object.expand.info", json!({}));
    run(&mut s, "object.expand", json!({"stroke": false}));
    assert_eq!((envelope_objects(&s), text_objects(&s)), (0, 0), "the envelope is expanded with its type");
    let made_path = node(&s, NodeId(100)).appearance.items.is_empty();
    assert_eq!(info["stroke"], json!(made_path), "{info}");
}

/// The group's stroke goes around the square that the envelope bends, and not around the outline of the square's
/// stroke or the instance's art, which expanding makes.
#[test]
fn expanding_an_envelope_in_a_painted_group_keeps_its_look() {
    for (what, envelope) in envelopes(102) {
        let group = || painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope.clone())]);
        for (command, selected) in [("object.envelope.expand", 102), ("object.expand", 100)] {
            let mut s = holding(vec![group()], &[selected]);
            command_keeps_shapes(&mut s, command, json!({}), &[NodeId(100)], what);
            assert_eq!(envelope_objects(&s), 0, "{what}: {command}");
            if command == "object.expand" {
                assert_eq!(stroke_colors(&s), Vec::<Paint>::new(), "{what}: the group's stroke is outlined");
            }
        }
    }
}

/// An envelope maps an instance from the square that stands for it, in which `Dot` has another place and size, so
/// its art is bent together with the envelope. The copies of an instance with a sampled color do so too.
#[test]
fn expanding_an_envelope_of_instances_keeps_its_look() {
    let mut sampled = Node::clone(&dot(103, 90.0, 20.0));
    sampled.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let mut s = holding(vec![sampled], &[103]);
    run(&mut s, "object.repeat.grid", json!({"hSpacing": 20, "rows": 1, "cols": 2}));
    let repeated = node(&s, s.doc().unwrap().selection.objects[0]);
    assert!(matches!(repeated.kind, NodeKind::Repeat(_)));
    for (what, content) in [("instance", Node::clone(&dot(103, 90.0, 20.0))), ("Repeat", repeated)] {
        let envelope = envelope_around(102, content);
        let group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope.clone())]);
        for (art, selected, converted) in [(envelope, 102, vec![]), (group, 100, vec![NodeId(100)])] {
            let mut s = holding(vec![art], &[selected]);
            assert!(differing(&render(&holding(vec![], &[])), &render(&s), 64) > 500, "{what}: the art shows");
            command_keeps_shapes(&mut s, "object.expand", json!({}), &converted, what);
            assert_eq!((envelope_objects(&s), live_objects(&s)), (0, (0, 0)), "{what}: expanded");
        }
    }
}

/// The art that takes the place of an instance in an envelope that stays has the place and size that the envelope gave the
/// instance, also with a second envelope around that one. Native files hold the box that the envelope maps from.
#[test]
fn breaking_a_link_in_an_envelope_keeps_its_look() {
    let envelope = envelope_around(102, Node::clone(&dot(103, 90.0, 20.0)));
    let nested = envelope_around(110, Node::group(NodeId(109), vec![Arc::new(envelope.clone())]));
    for (what, art, envelopes) in [("an envelope", envelope, 1), ("nested envelopes", nested, 2)] {
        for command in ["symbol.breakLink", "object.expand", "symbol.delete"] {
            let params = if command == "symbol.delete" { json!({"name": "Dot"}) } else { json!({}) };
            let mut s = holding(vec![art.clone()], &[103]);
            assert!(differing(&render(&holding(vec![], &[])), &render(&s), 64) > 500, "{what}: the art shows");
            command_keeps_shapes(&mut s, command, params, &[], what);
            assert_eq!((envelope_objects(&s), live_objects(&s)), (envelopes, (0, 0)), "{what}: {command} leaves the envelopes live");
            let drawn = render(&s);
            let saved = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
            *Arc::make_mut(&mut s.doc_mut().unwrap().doc) = saved;
            assert_eq!(differing(&drawn, &render(&s), 0), 0, "{what}: {command}, saved and opened");
        }
    }
}

/// The art of an effect and the outline of a stroke reach past the object they are made from, and have the place and
/// size that an envelope around it gave them.
#[test]
fn expanding_effects_and_strokes_in_an_envelope_keeps_their_look() {
    let mut offset = Node::clone(&dot(103, 90.0, 20.0));
    offset.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let [(_, stroked), _] = envelopes(102);
    for (what, envelope, commands) in [
        ("instance with an effect", envelope_around(102, offset), ["object.expand", "effect.expandAppearance"]),
        ("stroked square", stroked, ["object.expand", "object.path.outlineStroke"]),
    ] {
        for command in commands {
            let mut s = holding(vec![envelope.clone()], &[103]);
            assert!(differing(&render(&holding(vec![], &[])), &render(&s), 64) > 500, "{what}: the art shows");
            command_keeps_shapes(&mut s, command, json!({}), &[], what);
            assert_eq!((envelope_objects(&s), live_objects(&s)), (1, (0, 0)), "{what}: {command} leaves the envelope live");
        }
    }
}

/// Commands that replace an object by art with other bounds leave the box that the envelope around it maps from.
#[test]
fn replacing_an_object_by_its_art_keeps_the_box_of_its_envelope() {
    let [(_, stroked), _] = envelopes(102);
    let mut shaded = Node::clone(&square(103, 90.0, 20.0));
    shaded.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
    shaded.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let [(_, framed), _] = type_with_more_than_letters(103);
    let inner = envelope_around(103, Node::clone(&dot(104, 90.0, 20.0)));
    let painted = painted_group(103, vec![square(104, 90.0, 20.0), dot(105, 60.0, 60.0)]);
    // The steps are between the ends of the spine, and the spine turns to both sides of them.
    let mut around = blend(103, vec![square(104, 90.0, 20.0), square(105, 90.0, 80.0)]);
    let NodeKind::Blend { spec, .. } = &mut around.kind else { panic!("a blend") };
    let turns = [(105.0, 35.0), (180.0, 50.0), (105.0, 65.0), (30.0, 80.0), (105.0, 95.0)].map(Point::from);
    spec.spine.insert(PathData::default()).subpaths.push(SubPath::polyline(&turns, false));

    let mut clear = Node::clone(&square(103, 90.0, 20.0));
    clear.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 6.0).into();
    clear.opacity = 0.5;

    let fills = json!({"object": false, "stroke": false, "fill": true});
    let outlines = json!({"strokesToOutlines": true});
    let cases = [
        ("stroke that flattening outlines", stroked.clone(), 103, "object.flattenTransparency", outlines),
        ("see-through stroke", envelope_around(102, clear), 103, "object.flattenTransparency", json!({})),
        ("stroke", stroked, 103, "object.rasterize", json!({})),
        ("gradient fill with an effect", envelope_around(102, shaded), 103, "object.expand", fills),
        ("type with a painted frame", envelope_around(102, framed), 103, "type.createOutlines", json!({})),
        ("envelope", envelope_around(102, inner), 103, "object.envelope.expand", json!({})),
        ("painted group", envelope_around(102, painted), 105, "symbol.breakLink", json!({})),
        ("blend", envelope_around(102, around.clone()), 103, "object.blend.expand", json!({})),
        ("blend that Expand makes its steps of", envelope_around(102, around), 103, "object.expand", json!({})),
    ];
    for (what, envelope, selected, command, params) in cases {
        command_keeps_box(what, envelope, selected, command, params);
    }
}

/// `command` on object `selected`, which `envelope` 102 is or holds, puts art with other bounds in the envelope,
/// which maps from the same box as before.
fn command_keeps_box(what: &str, envelope: Node, selected: u64, command: &str, params: Value) {
    let before = envelope_source(&envelope).unwrap().bounds;
    let mut s = holding(vec![envelope], &[selected]);
    run(&mut s, command, params);
    let made = node(&s, NodeId(102));
    let NodeKind::Envelope { options, .. } = &made.kind else { panic!("{what}: the envelope stays") };
    assert_ne!(options.bounds_shift, [0.0; 4], "{what}: the art has other bounds than the object");
    let after = envelope_source(&made).unwrap().bounds;
    let moved = [after.x0 - before.x0, after.y0 - before.y0, after.x1 - before.x1, after.y1 - before.y1];
    assert!(moved.iter().fold(0.0, |most: f64, side| most.max(side.abs())) < 1e-6, "{what}: {before:?} became {after:?}");
}

/// The one object that `command` makes of `nodes` or changes them to.
fn made_by(nodes: Vec<Node>, command: &str, params: Value) -> Node {
    let selected: Vec<u64> = nodes.iter().map(|n| n.id.0).collect();
    let mut s = holding(nodes, &selected);
    run(&mut s, command, params);
    let objects = s.doc().unwrap().selection.objects.clone();
    let [id] = objects[..] else { panic!("{command}: {objects:?}") };
    node(&s, id)
}

/// The commands that expand one kind of object, whose art covers less or more than the object, keep the box of the
/// envelope around it.
#[test]
fn expanding_an_object_of_its_own_kind_keeps_the_box_of_its_envelope() {
    let line = || {
        let slope = PathData::single(SubPath::polyline(&[Point::new(90.0, 20.0), Point::new(150.0, 60.0)], false));
        Node::path(NodeId(103), slope, red_stroke())
    };
    let small = |id, r| Node::path(NodeId(id), shapes::rectangle(r), blue());

    // The one dash is at the start of the line.
    let dashed = made_by(vec![line()], "stroke.set", json!({"dash": [30, 60]}));
    let brushed = made_by(vec![line()], "brush.apply", json!({"name": "Charcoal"}));
    let squares = || vec![Node::clone(&square(103, 110.0, 20.0)), Node::clone(&square(104, 90.0, 20.0))];
    let cut = made_by(squares(), "object.compoundShape.make", json!({"mode": "subtract"}));
    let mut unpainted = Node::clone(&square(104, 130.0, 40.0));
    unpainted.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let painted = made_by(vec![Node::clone(&square(103, 90.0, 20.0)), unpainted], "livePaint.make", json!({}));

    let image = ImageObject {
        key: "synthetic".into(),
        width: 60,
        height: 60,
        xf: Affine::translate((90.0, 20.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut source = Node::new(NodeId(104), NodeKind::Image(Box::new(image)));
    source.visible = false;
    let mut traced = Node::group(NodeId(103), vec![Arc::new(source), square(105, 100.0, 30.0)]);
    traced.name = Some(TRACE_NAME.into());
    traced.extras_mut().trace = Some(Box::new(json!({"view": "sourceImage"})));

    // An instance counts as a box at least 1 pt high, so the set of so thin a shape is higher than the Repeater. A
    // shape of 1 pt or more on both sides gives a set with the bounds of the Repeater, and no box to keep.
    let shapes = vec![small(103, Rect::new(90.0, 20.0, 120.0, 20.5)), small(104, Rect::new(90.0, 20.0, 150.0, 80.0))];
    let filled = made_by(shapes, "object.repeater.make", json!({"boundary": 104}));
    let repeater = made_by(vec![filled], "object.repeater.options", json!({"clipped": false}));

    let mut solid = Node::clone(&square(103, 90.0, 20.0));
    solid.appearance.effects.push(effect("threeD.rotate", json!({"rotationX": 0.0, "rotationY": 60.0, "rotationZ": 0.0})));

    for (what, object, command) in [
        ("object with a 3D effect", solid, "effect.expandAsWireframes"),
        ("dashed line", dashed, "addon.pathtools.expandDashes"),
        ("brushed line", brushed, "object.expandBrush"),
        ("compound shape", cut, "object.compoundShape.expand"),
        ("Live Paint group", painted, "livePaint.expand"),
        ("trace that shows its source image", traced, "imageTrace.expand"),
        ("Repeater", repeater, "object.repeater.toSymbolSet"),
    ] {
        let id = object.id.0;
        command_keeps_box(what, envelope_around(102, object), id, command, json!({}));
    }
}

/// Flatten Transparency outlines the type in an envelope, which is selected itself or holds the selected type. The
/// envelope keeps its box when it gets the outlines, and when it gets the copies of a Repeat before that.
#[test]
fn flattening_type_in_an_envelope_keeps_the_box_of_the_envelope() {
    let [(_, framed), _] = type_with_more_than_letters(103);
    let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 40.0, ..CharStyle::default() };
    let letters = Node::new(NodeId(103), NodeKind::Text(Box::new(TextObject::point(Point::new(60.0, 100.0), "HE", style))));
    let repeated = envelope_around(102, made_by(vec![letters], "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 20})));
    for (what, envelope, selected) in [
        ("type with a painted frame", envelope_around(102, framed), 102),
        ("Repeat of type", repeated.clone(), 102),
        ("type in a Repeat", repeated, 103),
    ] {
        command_keeps_box(what, envelope, selected, "object.flattenTransparency", json!({"ids": [selected], "textToOutlines": true}));
    }
}

/// The image of an object in an envelope and one outside it goes into the envelope, which maps from the box of all of
/// the image. Another envelope around both objects keeps its box.
#[test]
fn rasterizing_objects_in_and_beside_an_envelope_maps_the_whole_image() {
    let inner = Arc::new(envelope_around(102, Node::clone(&square(103, 90.0, 20.0))));
    let outer = envelope_around(110, Node::group(NodeId(109), vec![square(101, 20.0, 20.0), inner]));
    let before = envelope_source(&outer).unwrap().bounds;
    let mut s = holding(vec![outer], &[101, 103]);
    run(&mut s, "object.rasterize", json!({}));
    let inner = envelope_source(&node(&s, NodeId(102))).unwrap().bounds;
    assert!(inner.x0 < 25.0 && inner.x1 > 115.0, "the image reaches from one square to the other: {inner:?}");
    let after = envelope_source(&node(&s, NodeId(110))).unwrap().bounds;
    assert!((after.x0 - before.x0).abs() < 1e-6 && (after.x1 - before.x1).abs() < 1e-6, "{before:?} became {after:?}");
}

/// The box of a turned Repeat is larger than that of its copies, so an envelope around it keeps the box it maps from
/// when Repeat Expand or Expand puts the copies there, in the copies of another Repeat too.
#[test]
fn expanding_a_turned_repeat_in_an_envelope_keeps_its_look() {
    let blue = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
    let disk = Node::path(NodeId(104), shapes::ellipse(Rect::new(40.0, 60.0, 80.0, 100.0)), blue);
    let mut turned = Node::new(NodeId(103), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(disk)], 90.0, 5.0)));
    turned.transform(Affine::translate((60.0, -40.0)) * craft_geom::rotate_deg(30.0), true);
    let envelope = envelope_around(102, turned);
    for command in ["object.repeat.expand", "object.expand"] {
        let mut s = holding(vec![envelope.clone()], &[103]);
        assert!(differing(&render(&holding(vec![], &[])), &render(&s), 64) > 500, "the art shows");
        command_keeps_shapes(&mut s, command, json!({}), &[], "in an envelope");
        assert_eq!((envelope_objects(&s), live_objects(&s)), (1, (0, 0)), "{command} leaves the envelope live");
    }
    let mut s = holding(vec![envelope.clone()], &[102]);
    command_keeps_shapes(&mut s, "object.expand", json!({}), &[], "the envelope");
    assert_eq!((envelope_objects(&s), live_objects(&s)), (0, (0, 0)), "the envelope is expanded too");

    let around = Node::new(NodeId(110), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(envelope)], 0.0, 5.0)));
    let mut s = holding(vec![around], &[110]);
    command_keeps_shapes(&mut s, "object.expand", json!({}), &[], "in a Repeat around the envelope");
    assert_eq!(live_objects(&s), (0, 0), "both Repeats are expanded");
}

/// The envelopes in the copies of a Repeat map from the squares that stand for the instances in them too. Expand
/// makes art of all of it, and Repeat Expand leaves the instances in the envelopes linked.
#[test]
fn expanding_a_repeat_around_an_envelope_of_instances_keeps_its_look() {
    let mut sampled = Node::clone(&dot(103, 70.0, 20.0));
    sampled.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let repeated = Node::new(NodeId(104), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(sampled.clone())], 90.0, 5.0)));
    for (what, content, live) in [("instance", sampled, (2, 0)), ("Repeat", repeated, (2, 2))] {
        let envelope = Arc::new(envelope_around(102, content));
        let repeat = || Node::new(NodeId(110), NodeKind::Repeat(RepeatSpec::mirror(vec![envelope.clone()], 90.0, 15.0)));
        let group = painted_group(100, vec![square(101, 20.0, 120.0), Arc::new(repeat())]);
        for (art, selected, converted) in [(repeat(), 110, vec![]), (group, 100, vec![NodeId(100)])] {
            let mut s = holding(vec![art], &[selected]);
            assert!(differing(&render(&holding(vec![], &[])), &render(&s), 64) > 500, "{what}: the art shows");
            let reply = command_keeps_shapes(&mut s, "object.expand", json!({}), &converted, what);
            assert_eq!((envelope_objects(&s), live_objects(&s)), (0, (0, 0)), "{what}: expanded");
            assert!(reply["linkedSampledSymbols"].is_null(), "{what}: {reply}");
        }

        let mut s = holding(vec![repeat()], &[110]);
        let reply = command_keeps_shapes(&mut s, "object.repeat.expand", json!({}), &[], what);
        assert_eq!((envelope_objects(&s), live_objects(&s)), (2, live), "{what}: the envelopes keep what they hold");
        // A Repeat in a copy is left as it is, and what is in it is not reported.
        let linked = reply["linkedSampledSymbols"].as_array().map_or(0, Vec::len);
        assert_eq!(linked, if live.1 == 0 { 2 } else { 0 }, "{what}: {reply}");

        // The stroke of a group in the copies reaches no object that changes, so it stays on the group.
        let group = painted_group(100, vec![square(101, 20.0, 120.0), envelope.clone()]);
        let repeat = Node::new(NodeId(110), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(group)], 90.0, 15.0)));
        let mut s = holding(vec![repeat], &[110]);
        command_keeps_shapes(&mut s, "object.repeat.expand", json!({}), &[], what);
        assert_eq!(group_strokes(&s), 2, "{what}: both copies of the group keep their stroke");
    }
}

/// The visible strokes that groups have of their own.
fn group_strokes(s: &Session) -> usize {
    let mut count = 0;
    let stroked = |n: &Node| n.appearance.stroke().is_some_and(|st| st.visible && !st.paint.is_none());
    s.doc().unwrap().doc.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Group { .. }) && stroked(n)));
    count
}

/// The copies of a Repeat in an envelope that does not expand with it stay instances, so the stroke of the group
/// around them stays, also where an effect keeps it from becoming paths.
#[test]
fn expanding_a_repeat_in_an_envelope_leaves_the_stroke_of_the_group_around_it() {
    let mut sampled = Node::clone(&dot(103, 70.0, 20.0));
    sampled.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let repeat = Arc::new(Node::new(NodeId(104), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(sampled)], 90.0, 5.0))));
    for (what, effects) in [("plain group", vec![]), ("offset group", vec![effect("path.offsetPath", json!({"offset": 4}))])] {
        let mut group = painted_group(100, vec![square(101, 20.0, 120.0), repeat.clone()]);
        group.appearance.effects.extend(effects);
        let envelope = envelope_around(102, group);
        for command in ["object.repeat.expand", "object.expand"] {
            let mut s = holding(vec![envelope.clone()], &[104]);
            let reply = command_keeps_shapes(&mut s, command, json!({}), &[], what);
            assert_eq!((envelope_objects(&s), live_objects(&s)), (1, (2, 0)), "{what}: {command} places the copies");
            assert_eq!(reply["linkedSampledSymbols"].as_array().map(Vec::len), Some(2), "{what}: {command}: {reply}");
            assert_eq!(group_strokes(&s), 1, "{what}: {command} leaves the group's stroke");
        }
    }
}

#[test]
fn expanding_an_envelope_in_a_reshaped_painted_group_leaves_it() {
    for (what, envelope) in envelopes(102) {
        let mut group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope)]);
        group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
        let mut s = holding(vec![group.clone()], &[102]);
        let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
        for command in ["object.envelope.expand", "object.expand"] {
            let error = s.execute(command, &json!({})).unwrap_err().to_string();
            assert!(error.contains("fill or stroke of a group"), "{what}: {command}: {error}");
            assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "{what}: {command} changes nothing");
        }

        let [(_, beside), _] = envelopes(110);
        let mut s = holding(vec![group, beside], &[102, 110]);
        let reply = run(&mut s, "object.envelope.expand", json!({}));
        assert_eq!((&reply["leftLive"], reply["warning"].is_string()), (&json!([102]), true), "{what}: {reply}");
        assert_eq!(envelope_objects(&s), 1, "{what}: the other envelope is expanded");
    }
}

/// The live ellipse, the type, the symbol instance and the Repeat of an instance with a sampled color in an
/// envelope that stays are as they were, while Expand outlines the type beside it.
#[test]
fn expand_leaves_what_an_envelope_that_stays_holds() {
    let mut s = holding(vec![], &[]);
    let made = run(&mut s, "shape.ellipse", json!({"x": 90.0, "y": 20.0, "width": 40.0, "height": 30.0}));
    let mut ellipse = node(&s, NodeId(made["id"].as_u64().unwrap()));
    ellipse.id = NodeId(104);
    ellipse.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(0, 128, 0)), 6.0).into();
    let letters = |id, y| {
        let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 30.0, ..CharStyle::default() };
        Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(90.0, y), "HE", style))))
    };
    let mut sampled = Node::clone(&dot(107, 90.0, 100.0));
    sampled.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
    let repeat = Node::new(NodeId(108), NodeKind::Repeat(RepeatSpec::mirror(vec![Arc::new(sampled)], 90.0, 5.0)));
    let content = vec![Arc::new(ellipse), Arc::new(letters(105, 90.0)), dot(106, 40.0, 100.0), Arc::new(repeat)];
    let envelope = envelope_around(102, Node::group(NodeId(103), content));

    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope)]);
    group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let mut s = holding(vec![group, letters(110, 180.0)], &[102, 110]);
    let before = node(&s, NodeId(102));
    let reply = run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
    assert_eq!(reply["leftLive"], json!([108, 102]), "{reply}");
    assert!(node(&s, NodeId(102)) == before, "the envelope and its contents are as they were");
    assert_eq!(text_objects(&s), 1, "the type beside the envelope is outlined");
}

/// An envelope that stays keeps the effect and the blend in it. Expand fails when only that envelope is selected,
/// and outlines the type beside it when that is selected too.
#[test]
fn expand_leaves_the_effects_and_blends_in_an_envelope_that_stays() {
    let mut stroked = Node::clone(&square(104, 90.0, 20.0));
    stroked.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(0, 128, 0)), 6.0).into();
    stroked.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let blended = blend(106, vec![square(107, 90.0, 80.0), square(108, 150.0, 80.0)]);
    let content = Node::group(NodeId(103), vec![Arc::new(stroked), Arc::new(blended)]);
    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope_around(102, content))]);
    group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let params = json!({"fill": false, "stroke": false});

    let mut s = holding(vec![group.clone()], &[102]);
    let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    let error = s.execute("object.expand", &params).unwrap_err().to_string();
    assert!(error.contains("fill or stroke of a group"), "{error}");
    assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "nothing changes");

    let mut s = holding(vec![group, type_of_two_runs(110, Color::BLACK)], &[102, 110]);
    let before = node(&s, NodeId(102));
    let reply = run(&mut s, "object.expand", params);
    assert!(reply["leftLive"].as_array().is_some_and(|left| left.contains(&json!(102))), "{reply}");
    assert!(node(&s, NodeId(102)) == before, "the envelope and its contents are as they were");
    assert_eq!(text_objects(&s), 0, "the type beside the envelope is outlined");
}

fn envelope_objects(s: &Session) -> usize {
    let mut count = 0;
    s.doc().unwrap().doc.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Envelope { .. })));
    count
}

/// A compound shape draws its area and none of its members' strokes, so a member's stroke has no outline to
/// draw, and one would join the area.
#[test]
fn outlining_strokes_leaves_those_of_a_compound_shapes_members() {
    let stroked = |id, x, y| {
        let mut path = Node::clone(&square(id, x, y));
        path.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::rgb8(0, 128, 0)), 10.0).into();
        path
    };
    let compound = || {
        let mut shape = Node::group(NodeId(100), vec![square(101, 20.0, 20.0), Arc::new(stroked(102, 40.0, 40.0))]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = red_fill().into();
        shape
    };
    let mut s = holding(vec![compound()], &[100]);
    assert!(!can_outline_stroke(s.doc().unwrap()));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!(info["stroke"], json!(false), "{info}");
    let (layers, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    let error = s.execute("object.path.outlineStroke", &json!({})).unwrap_err().to_string();
    assert!(error.contains("no stroked paths"), "{error}");
    assert!(s.doc().unwrap().doc.layers == layers && undo_steps(&s) == steps, "nothing changed");
    for (command, params) in [("object.path.outlineStroke", json!({})), ("object.flattenTransparency", json!({"strokesToOutlines": true}))] {
        let mut s = holding(vec![compound(), stroked(104, 100.0, 120.0)], &[100, 104]);
        command_keeps_look(&mut s, command, params, "a compound shape beside a stroked path");
        assert_eq!(node(&s, NodeId(102)).appearance.items, stroked(102, 40.0, 40.0).appearance.items, "{command}: the member keeps its stroke");
        assert_eq!(stroke_colors(&s).len(), 1, "{command}: the other stroke is an outline");
    }
}

/// A line adds no area to a compound shape. Selected on its own in the shape, it is outlined, and the shape
/// then draws the outline with its red fill.
#[test]
fn outlining_a_selected_line_in_a_compound_shape_adds_its_area() {
    for command in ["object.path.outlineStroke", "object.expand"] {
        let stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 128, 0)), 10.0);
        let line = Node::path(NodeId(102), shapes::line(Point::new(35.0, 35.0), Point::new(120.0, 35.0)), stroke);
        let mut shape = Node::group(NodeId(100), vec![square(101, 20.0, 20.0), Arc::new(line)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = red_fill().into();
        let mut s = holding(vec![shape], &[102]);
        assert!(can_outline_stroke(s.doc().unwrap()), "{command}");
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!(info["stroke"], json!(true), "{command}: {info}");
        assert_eq!(render(&s).pixel(100, 35), [255, 255, 255, 255], "{command}: the line adds no area");
        run(&mut s, command, json!({}));
        assert_eq!(render(&s).pixel(100, 35), [255, 0, 0, 255], "{command}: the outline is in the area");
        assert_eq!(stroke_colors(&s), vec![], "{command}: no stroke is left");
        assert!(node(&s, NodeId(100)).is_compound_shape(), "{command}: the shape stays a compound shape");
    }
}
