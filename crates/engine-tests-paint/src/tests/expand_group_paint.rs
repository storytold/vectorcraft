//! Object › Expand leaves the drawing as it was when a group has fills or strokes of its own, which paint
//! the shapes of its members, and when a blend, Repeat or Intertwine group has some, which do not draw.
//! So do Break Link, Delete Symbol, Blend and Repeat › Expand, Outline Stroke and Flatten Transparency for
//! objects in such a group, and Create Outlines and Envelope Distort › Expand.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Effect, Node, NodeKind, RepeatSpec, Symbol, SymbolOverride, TextKind, TextObject};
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
    stretched.xf = stretched.xf * Affine::scale_non_uniform(1.0, 1.6);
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

/// The live ellipse and the type in an envelope that stays are as they were, while Expand outlines the type
/// beside it.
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
    let mut s = holding(vec![Node::group(NodeId(103), vec![Arc::new(ellipse), Arc::new(letters(105, 90.0))])], &[103]);
    let made = run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}));
    let mut envelope = node(&s, NodeId(made["ids"][0].as_u64().or(made["id"].as_u64()).unwrap()));
    envelope.id = NodeId(102);

    let mut group = painted_group(100, vec![square(101, 20.0, 20.0), Arc::new(envelope)]);
    group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 4})));
    let mut s = holding(vec![group, letters(110, 180.0)], &[102, 110]);
    let before = node(&s, NodeId(102));
    let reply = run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
    assert_eq!(reply["leftLive"], json!([102]), "{reply}");
    assert!(node(&s, NodeId(102)) == before, "the envelope and its contents are as they were");
    assert_eq!(text_objects(&s), 1, "the type beside the envelope is outlined");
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
