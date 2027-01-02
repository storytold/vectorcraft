//! Object → Expand (M3.84): the Object, Fill and Stroke options, gradient fills into solid strips,
//! concentric ellipses or a gradient mesh inside a clip group, freeform gradients into a mesh,
//! pattern fills into their tiles inside a clip group, and Create Gradient Mesh taking a gradient
//! fill's colours.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};

use crate::*;

include!("../../../engine/src/tests/support/objexpand.rs");

/// A selected rectangle filled with `gradient` (paint.setFill's), with no stroke unless `stroke`.
fn gradient_rect(s: &mut Session, r: Rect, gradient: Value, stroke: bool) -> NodeId {
    let id = run(s, "shape.rectangle", json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({ "gradient": gradient }));
    if stroke {
        run(s, "paint.setStroke", json!({"color": "#0000ff"}));
        run(s, "stroke.set", json!({"weight": 4}));
    } else {
        run(s, "paint.setStroke", json!({"none": true}));
    }
    NodeId(id)
}

/// A selected square `r` with a freeform fill whose four automatic points take `colors` in turn.
fn freeform_rect(s: &mut Session, r: Rect, colors: [Value; 4]) -> NodeId {
    let id = gradient_rect(s, r, json!({"kind": "freeform"}), false);
    for (i, c) in colors.into_iter().enumerate() {
        run(s, "paint.freeform.setPoint", json!({"index": i, "color": c, "stroke": false}));
    }
    id
}

/// A CMYK color's inks.
fn inks(c: Color) -> [f32; 4] {
    match c {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        c => panic!("a CMYK color expected: {c:?}"),
    }
}

fn close_inks(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
}

/// The one selected object after a command.
fn selected(s: &Session) -> Node {
    let sel = &s.doc().unwrap().selection.objects;
    assert_eq!(sel.len(), 1, "one object selected");
    node(s, sel[0])
}

/// A clip group's clipping path and contents.
fn clip_parts(n: &Node) -> (&Node, Vec<&Node>) {
    match n.children().filter(|_| n.clips()).and_then(|children| vectorcraft_doc::split_clipping_path(children)) {
        Some((clip, clipped)) => (&**clip, clipped.map(|c| &**c).collect()),
        None => panic!("expected a clip group, got {:?}", n.kind),
    }
}

fn fill_color(n: &Node) -> Color {
    n.appearance.fill_paint().color().unwrap_or_else(|| panic!("solid fill expected on {:?}", n.kind))
}

/// The mean difference of the colour channels of two renders.
fn mean_diff(a: &vectorcraft_render::Rendered, b: &vectorcraft_render::Rendered) -> f64 {
    let sum: u64 = a.pixels.iter().zip(b.pixels.iter()).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / a.pixels.len() as f64
}

/// Pattern "Dots" (a red 10×10 square with a black 1 pt stroke, centered in a 20×20 tile) and a
/// selected rectangle filled with it, with a blue 4 pt stroke when `stroke`.
fn pattern_rect(s: &mut Session, r: Rect, stroke: bool) -> NodeId {
    let dot = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"color": "#000000"}));
    run(s, "stroke.set", json!({"weight": 1}));
    run(s, "object.pattern.make", json!({"ids": [dot], "name": "Dots", "width": 20, "height": 20, "edit": false}));
    run(s, "select.set", json!({"ids": [dot]}));
    run(s, "edit.clear", json!({}));
    let id = run(s, "shape.rectangle", json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"swatch": "Dots"}));
    if stroke {
        run(s, "paint.setStroke", json!({"color": "#0000ff"}));
        run(s, "stroke.set", json!({"weight": 4}));
    } else {
        run(s, "paint.setStroke", json!({"none": true}));
    }
    NodeId(id)
}

/// `object.expand` with every option on, for a selected rectangle with a pattern fill only: the
/// one selected object is then the clip group of its tiles.
fn expand_to_tiles(s: &mut Session) {
    run(s, "object.expand", json!({}));
    let g = selected(s);
    assert!(!clip_parts(&g).1.is_empty(), "the pattern fill became tiles");
}

fn white_black() -> Value {
    json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]})
}

#[test]
fn a_placed_gradient_moved_by_a_transform_or_free_distort_expands_as_the_canvas_draws_it() {
    // The object's own effect, and the fill's (the first appearance item).
    let slant = json!({"corners": [[0.25, 0.0], [1.25, 0.0], [1.0, 1.0], [0.0, 1.0]]});
    for (effect, params, item) in [
        ("distort.transform", json!({"rotate": 90}), json!(null)),
        ("distort.transform", json!({"rotate": 30, "scaleH": 60}), json!(null)),
        ("distort.transform", json!({"rotate": 90}), json!(0)),
        ("distort.freeDistort", slant.clone(), json!(null)),
        ("distort.freeDistort", slant, json!(0)),
    ] {
        let mut s = session();
        let id = gradient_rect(&mut s, Rect::new(40.0, 70.0, 160.0, 130.0), white_black(), false);
        // Placed from a quarter of the way across to the right edge.
        run(&mut s, "paint.setGradientGeom", json!({"start": [70, 100], "end": [160, 100], "stroke": false}));
        let placed = s.doc().unwrap().doc.node(id).and_then(|n| match n.appearance.fill_paint() {
            vectorcraft_color::Paint::Gradient(g) => g.geom,
            _ => None,
        });
        assert!(placed.is_some(), "the fill's gradient is placed");
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0], "item": item}));
        let before = render(&s);
        // Fill alone: the gradient becomes strips inside the outline the effect makes.
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let after = render(&s);
        // The gradient moves with the rectangle on the canvas, and the strips follow it.
        let diff = mean_diff(&before, &after);
        assert!(diff < 1.0, "{effect} {params} on item {item}: mean difference {diff}");
    }
}

/// A gradient fitted to the object turns with a Transform effect on the canvas, and Object › Expand
/// of the fill makes strips that draw the same.
#[test]
fn a_fitted_gradient_turned_by_a_transform_expands_as_the_canvas_draws_it() {
    // The gray level at (x, y).
    let gray = |r: &vectorcraft_render::Rendered, x: usize, y: usize| r.pixels[(y * 200 + x) * 4] as i32;
    // The object's own effect, and the fill's (the first appearance item).
    for (params, item) in
        [(json!({"rotate": 90}), json!(null)), (json!({"rotate": 90}), json!(0)), (json!({"rotate": 30, "scaleH": 60}), json!(null))]
    {
        let mut s = session();
        let id = gradient_rect(&mut s, Rect::new(60.0, 60.0, 140.0, 140.0), white_black(), false);
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": params, "ids": [id.0], "item": item}));
        let before = render(&s);
        if params["rotate"] == 90 {
            // The white to black ramp runs up or down the turned square, not across it.
            let (top, bottom) = (gray(&before, 100, 70), gray(&before, 100, 130));
            let (left, right) = (gray(&before, 70, 100), gray(&before, 130, 100));
            assert!((top - bottom).abs() > 100 && (left - right).abs() < 20, "{params} on item {item}: {top} {bottom} {left} {right}");
        }
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let after = render(&s);
        let diff = mean_diff(&before, &after);
        assert!(diff < 1.0, "{params} on item {item}: mean difference {diff}");
    }
}

/// A Transform effect after a drop shadow, on the object or on the fill, scales and turns the
/// shadow on the canvas; Object › Expand of the gradient fill keeps the shadow the canvas drew.
#[test]
fn a_shadow_before_a_transform_expands_as_the_canvas_draws_it() {
    for item in [json!(null), json!(0)] {
        let mut s = session();
        let id = gradient_rect(&mut s, Rect::new(80.0, 80.0, 120.0, 120.0), white_black(), false);
        for (effect, params) in [
            ("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100})),
            ("distort.transform", json!({"scaleH": 200, "scaleV": 200, "rotate": 90})),
        ] {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0], "item": item}));
        }
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let after = render(&s);
        let diff = differing(&before, &after, 64);
        assert_eq!(diff, 0, "item {item}: {diff} pixels differ");
    }
}

/// The object's Transform effect scales and turns the drop shadow of its gradient fill on the
/// canvas; Object › Expand of the fill keeps the shadow the canvas drew.
#[test]
fn a_fills_shadow_under_the_objects_transform_expands_as_the_canvas_draws_it() {
    let mut s = session();
    let id = gradient_rect(&mut s, Rect::new(80.0, 80.0, 120.0, 120.0), white_black(), false);
    for (effect, params, item) in [
        ("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100}), json!(0)),
        ("distort.transform", json!({"scaleH": 200, "scaleV": 100, "rotate": 90}), json!(null)),
    ] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0], "item": item}));
    }
    let before = render(&s);
    run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
}

/// A group's Transform effect scales and turns its member's drop shadow on the canvas, and an
/// object's scales and turns its fill's, with Scale Strokes & Effects off or on; Expand Appearance
/// keeps the shadows the canvas drew.
#[test]
fn shadows_under_a_groups_or_an_objects_transform_expand_appearance_as_the_canvas_draws_them() {
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100});
    for strokes in [false, true] {
        let transform = json!({"scaleH": 200, "scaleV": 100, "rotate": 90, "strokes": strokes});
        for group in [false, true] {
            let mut s = session();
            let id = gradient_rect(&mut s, Rect::new(80.0, 80.0, 120.0, 120.0), white_black(), false);
            let item = if group { json!(null) } else { json!(0) };
            run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "ids": [id.0], "item": item}));
            if group {
                run(&mut s, "object.group", json!({}));
            }
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": transform}));
            let before = render(&s);
            run(&mut s, "effect.expandAppearance", json!({}));
            let after = render(&s);
            let diff = differing(&before, &after, 64);
            assert_eq!(diff, 0, "group {group}, Scale Strokes & Effects {strokes}: {diff} pixels differ");
        }
    }
}

/// Expand Appearance on a group with Trap and a Transform effect keeps the copy of a raised member of
/// an Intertwine in it, as the canvas draws it. In the document that copy is a clip group like any
/// other, which a later compound shape or Pathfinder effect takes.
#[test]
fn a_raised_member_under_trap_expands_to_a_plain_clip_group() {
    let mut s = session();
    let squares = [50, 70].map(|at| run(&mut s, "shape.rectangle", json!({"x": at, "y": 50, "width": 40, "height": 40}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": squares}));
    run(&mut s, "object.intertwine.make", json!({}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let area = craft_geom::shapes::rectangle(Rect::new(70.0, 30.0, 90.0, 90.0));
        d.node_mut(NodeId(squares[0])).unwrap().extras_mut().intertwine = Some(Box::new(area));
    }
    for (effect, params) in [("pathfinder.trap", json!({})), ("distort.transform", json!({"moveH": 20}))] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [group]}));
    }
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let (mut clips, mut marked) = (0, 0);
    let expanded = node(&s, NodeId(group));
    assert!(expanded.appearance.effects.is_empty());
    expanded.walk(&mut |c| {
        clips += usize::from(c.clips());
        marked += usize::from(c.extras().raised_copy);
    });
    assert_eq!((clips, marked), (1, 0));
    let diff = differing(&before, &render(&s), 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
}

/// A group with a Trap effect around an Intertwine of a yellow and a blue square, the yellow one raised:
/// the ids of the Intertwine and the group.
fn woven_under_trap(s: &mut Session) -> (u64, u64) {
    let squares = [(50, "#ffff00"), (70, "#0000ff")].map(|(at, color)| {
        let id = run(s, "shape.rectangle", json!({"x": at, "y": 50, "width": 40, "height": 40}))["id"].as_u64().unwrap();
        run(s, "paint.setFill", json!({ "color": color }));
        run(s, "paint.setStroke", json!({"none": true}));
        id
    });
    run(s, "select.set", json!({"ids": squares}));
    let woven = run(s, "object.intertwine.make", json!({}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [woven]}));
    let group = run(s, "object.group", json!({}))["id"].as_u64().unwrap();
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let area = craft_geom::shapes::rectangle(Rect::new(70.0, 30.0, 90.0, 70.0));
        d.node_mut(NodeId(squares[0])).unwrap().extras_mut().intertwine = Some(Box::new(area));
    }
    run(s, "effect.apply", json!({"effect": "pathfinder.trap", "params": {}, "ids": [group]}));
    (woven, group)
}

/// The live objects, clip groups and marked copies in the document.
fn live_clips_and_marked(s: &Session) -> (usize, usize, usize) {
    let (mut live, mut clips, mut marked) = (0, 0, 0);
    for layer in &s.doc().unwrap().doc.layers {
        layer.walk(&mut |c| {
            live += usize::from(vectorcraft_doc::live::is_live(c));
            clips += usize::from(c.clips());
            marked += usize::from(c.extras().raised_copy);
        });
    }
    (live, clips, marked)
}

/// Expand of an Intertwine in a group with a Trap effect, which stays, keeps the traps the canvas drew:
/// the copy of the raised member adds none of its own.
#[test]
fn an_intertwine_expands_under_trap_with_the_same_traps() {
    let mut s = session();
    let (woven, group) = woven_under_trap(&mut s);
    let before = render(&s);
    run(&mut s, "select.set", json!({"ids": [woven]}));
    run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
    assert_eq!(node(&s, NodeId(group)).appearance.effects.len(), 1);
    let counts = live_clips_and_marked;
    assert_eq!(counts(&s), (0, 1, 1));
    let diff = differing(&before, &render(&s), 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
    // The mark stays while the effect is hidden, and goes with the group: the copy is then a clip
    // group like any other.
    run(&mut s, "effect.setParams", json!({"index": 0, "visible": false, "ids": [group]}));
    assert_eq!(counts(&s), (0, 1, 1), "hidden");
    run(&mut s, "select.set", json!({"ids": [group]}));
    run(&mut s, "object.ungroup", json!({}));
    assert_eq!(counts(&s), (0, 1, 0), "ungrouped");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(counts(&s), (0, 1, 1), "undone");
}

/// Removing the Trap effect of a group while Global Edit is on removes it from the matching group, and
/// the copies of raised members in both are then clip groups like any other.
#[test]
fn removing_trap_in_global_edit_clears_the_marks_in_every_member() {
    let mut s = session();
    let (woven, group) = woven_under_trap(&mut s);
    run(&mut s, "select.set", json!({"ids": [woven]}));
    run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
    run(&mut s, "select.set", json!({"ids": [group]}));
    let peer = run(&mut s, "edit.duplicate", json!({"dy": 80}))["ids"][0].as_u64().unwrap();
    assert_eq!(live_clips_and_marked(&s), (0, 2, 2));
    run(&mut s, "select.set", json!({"ids": [group]}));
    assert_eq!(run(&mut s, "select.globalEdit", json!({}))["ids"], json!([group, peer]));
    run(&mut s, "effect.remove", json!({"index": 0}));
    assert!([group, peer].iter().all(|id| node(&s, NodeId(*id)).appearance.effects.is_empty()));
    assert_eq!(live_clips_and_marked(&s), (0, 2, 0));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(live_clips_and_marked(&s), (0, 2, 2), "undone");
}

/// While a symbol is edited, Expand of an envelope and Expand Appearance keep the mark of a raised
/// member's copy whose Trap effect is gone, as removing that effect does: an instance of the symbol can
/// be drawn inside a compound shape.
#[test]
fn expanding_in_symbol_editing_keeps_the_marks_of_raised_copies() {
    let counts = |n: &Node| {
        let (mut live, mut clips, mut marked) = (0, 0, 0);
        n.walk(&mut |c| {
            live += usize::from(vectorcraft_doc::live::is_live(c));
            clips += usize::from(c.clips());
            marked += usize::from(c.extras().raised_copy);
        });
        (live, clips, marked)
    };
    let mut s = session();
    let (woven, group) = woven_under_trap(&mut s);
    run(&mut s, "select.set", json!({"ids": [woven]}));
    run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
    run(&mut s, "select.set", json!({"ids": [group]}));
    run(&mut s, "symbol.new", json!({"name": "Woven"}));
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"name": "Woven"}))["layer"].as_u64().unwrap());
    assert_eq!(counts(&node(&s, layer)), (0, 1, 1), "edited");
    run(&mut s, "effect.remove", json!({"index": 0}));
    assert_eq!(counts(&node(&s, layer)), (0, 1, 1), "without Trap");

    let id = run(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20}))["id"].as_u64().unwrap();
    assert_eq!(counts(&node(&s, layer)), (1, 1, 1), "in an envelope");
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "object.envelope.expand", json!({}));
    assert_eq!(counts(&node(&s, layer)), (0, 1, 1), "envelope expanded");

    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 20}, "ids": [id]}));
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    assert!(node(&s, NodeId(id)).appearance.effects.is_empty());
    assert_eq!(counts(&node(&s, layer)), (0, 1, 1), "appearance expanded");

    run(&mut s, "symbol.exitEditing", json!({}));
    let art = s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Woven").unwrap().art.clone();
    assert_eq!(counts(&art), (0, 1, 1), "in the symbol");
}

/// Each copy of a Transform effect draws the drop shadow listed before the effect under itself,
/// scaled with it, and Expand Appearance keeps those shadows: the square (20..40) has its shadow
/// 20 pt to its right, and its copy scaled 200 % about the center of the square with its shadow and
/// moved 80 pt down (0..40 across, 90..130 down) has its own 40 pt to its right.
#[test]
fn each_copys_shadow_expands_as_the_canvas_draws_it() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1}}));
    let before = render(&s);
    assert_eq!(before.pixel(70, 110), [0, 255, 0, 255], "the copy's shadow");
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
}

/// Each copy of a fill's own Transform effect, and each copy of its object's Transform effect,
/// draws the fill's drop shadow under itself, scaled with it, and Expand Appearance keeps those
/// shadows: the copy (0..40 across for the fill's own Transform effect, which has the shadow in its
/// list, and 10..50 for the object's; 90..130 down) has its own shadow 40 pt to its right.
#[test]
fn each_copys_fill_shadow_expands_as_the_canvas_draws_it() {
    let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let copies = json!({"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1});
    for own in [true, false] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "item": 0}));
        let item = if own { json!(0) } else { json!(null) };
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "item": item}));
        let before = render(&s);
        assert_eq!(before.pixel(70, 110), [0, 255, 0, 255], "own {own}: the copy's shadow");
        run(&mut s, "effect.expandAppearance", json!({}));
        let after = render(&s);
        let diff = differing(&before, &after, 64);
        assert_eq!(diff, 0, "own {own}: {diff} pixels differ");
    }
}

/// Each copy of a group's Transform effect draws the drop shadow listed before the effect under
/// itself, of both its squares together and scaled with it, and Expand Appearance keeps those
/// shadows: the squares (20..40 together) have their shadow 20 pt to their right, and their copy
/// scaled 200 % about the center of the squares with their shadow and moved 80 pt down (0..40
/// across, 90..130 down) has its own 40 pt to its right. A copy moved 30 pt right (50..70) lies
/// under the squares' shadow (40..60), which still paints over it once expanded. The expanded art
/// has no effects left, and each object in it an id of its own.
#[test]
fn each_copys_shadow_on_a_group_expands_as_the_canvas_draws_it() {
    let cases = [
        (json!({"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1}), (70, 110), "the copy's shadow"),
        (json!({"moveH": 30, "copies": 1}), (55, 30), "the squares' shadow over the copy"),
    ];
    for (params, (x, y), what) in cases {
        let mut s = session();
        let mut ids = vec![];
        for x in [20, 30] {
            ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 10, "height": 20}))["id"].as_u64().unwrap());
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
        }
        run(&mut s, "select.set", json!({"ids": ids}));
        run(&mut s, "object.group", json!({}));
        let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": params}));
        let before = render(&s);
        assert_eq!(before.pixel(x, y), [0, 255, 0, 255], "{params}: {what}");
        run(&mut s, "effect.expandAppearance", json!({}));
        let after = render(&s);
        let diff = differing(&before, &after, 64);
        assert_eq!(diff, 0, "{params}: {diff} pixels differ");
        let doc = &s.doc().unwrap().doc;
        let (mut seen, mut count, mut effects) = (std::collections::HashSet::new(), 0, 0);
        for l in &doc.layers {
            l.walk(&mut |n| {
                seen.insert(n.id);
                count += 1;
                effects += n.appearance.effects.len();
            });
        }
        assert_eq!(seen.len(), count, "{params}: each object has an id of its own");
        assert_eq!(effects, 0, "{params}: no effects are left");
    }
}

/// Crop Marks listed before a Transform effect that makes copies are drawn around each copy of a
/// path and of a group, and those listed after it once around all the copies, with a shadow on each
/// copy: Expand Appearance keeps them where the canvas draws them. The square (40..60 across and
/// down) has a copy 80 pt below it (120..140 down). The marks beside the square's lower edge and the
/// copy's upper edge (60 and 120 down, 13..31 across) are drawn only when each copy has marks. An
/// adjustment that inverts colors recolors the squares and not their marks, which it would turn
/// white. No effects are left, and each object has an id of its own.
#[test]
fn crop_marks_around_copies_expand_as_the_canvas_draws_them() {
    let shadow = ("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = ("distort.transform", json!({"moveV": 80, "copies": 1}));
    let marks = ("cropMarks", json!({}));
    let invert = ("adjust.curves", json!({"points": "0,255 255,0"}));
    let (red, cyan) = ([255, 0, 0, 255], [0, 255, 255, 255]);
    let orders = [
        (vec![marks.clone(), shadow.clone(), copies.clone()], true, red),
        (vec![marks.clone(), copies.clone()], true, red),
        (vec![shadow, copies.clone(), marks.clone()], false, red),
        (vec![marks.clone(), invert.clone(), copies.clone()], true, cyan),
        (vec![invert, copies, marks], false, cyan),
    ];
    for (effects, on_each, color) in orders {
        for grouped in [false, true] {
            let ids: Vec<&str> = effects.iter().map(|(id, _)| *id).collect();
            let what = format!("{ids:?}, marks on each copy {on_each}, grouped {grouped}");
            let mut s = session();
            run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20}));
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            if grouped {
                run(&mut s, "object.group", json!({}));
            }
            for (effect, params) in &effects {
                run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "item": null}));
            }
            let before = render(&s);
            run(&mut s, "effect.expandAppearance", json!({}));
            let after = render(&s);
            for (state, image) in [("drawn", &before), ("expanded", &after)] {
                // A mark is a line 0.3 pt wide on a pixel edge: it tints the pixels on both sides.
                let drawn = |x: u32, y: u32| (y - 1..=y).any(|y| image.pixel(x, y) != [255, 255, 255, 255]);
                assert_eq!(image.pixel(50, 130), color, "{what}, {state}: the copy");
                assert!(drawn(20, 40), "{what}, {state}: the mark beside the square's upper edge");
                assert!(drawn(20, 140), "{what}, {state}: the mark beside the copy's lower edge");
                assert_eq!(drawn(20, 120), on_each, "{what}, {state}: the mark beside the copy's upper edge");
                assert_eq!(drawn(20, 60), on_each, "{what}, {state}: the mark beside the square's lower edge");
            }
            let diff = differing(&before, &after, 64);
            assert_eq!(diff, 0, "{what}: {diff} pixels differ");
            let (mut seen, mut count, mut left) = (std::collections::HashSet::new(), 0, 0);
            for l in &s.doc().unwrap().doc.layers {
                l.walk(&mut |n| {
                    seen.insert(n.id);
                    count += 1;
                    left += n.appearance.effects.len();
                });
            }
            assert_eq!(seen.len(), count, "{what}: each object has an id of its own");
            assert_eq!(left, 0, "{what}: no effects are left");
        }
    }
}

/// The color adjustment of a group recolors what the group's Offset Path or Pathfinder effect makes of a
/// symbol instance without effects of its own, and Expand Appearance keeps those colors. The instance shows
/// a red square (20..40 across) and the group has another beside it (100..120 across). A green drop shadow
/// listed with the effects keeps its color.
#[test]
fn a_groups_adjustment_recolors_reshaped_instances_when_expanded() {
    let invert = ("adjust.curves", json!({"points": "0,255 255,0"}));
    let shadow = ("stylize.dropShadow", json!({"x": 0, "y": 60, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = ("distort.transform", json!({"moveV": 100, "copies": 1}));
    let (cyan, green) = ([0, 255, 255, 255], [0, 255, 0, 255]);
    for effect in [("path.offsetPath", json!({"offset": 6})), ("pathfinder.trim", json!({}))] {
        for effects in [
            vec![invert.clone(), effect.clone()],
            vec![effect.clone(), invert.clone(), shadow.clone()],
            vec![effect.clone(), invert.clone(), shadow.clone(), copies.clone()],
        ] {
            let what = format!("{:?}", effects.iter().map(|(id, _)| *id).collect::<Vec<_>>());
            let mut s = session();
            let squares = [20, 100].map(|x| {
                let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 20, "height": 20}))["id"].as_u64().unwrap();
                run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
                run(&mut s, "paint.setStroke", json!({"none": true}));
                id
            });
            let instance = run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [squares[0]]}))["id"].as_u64().unwrap();
            assert!(matches!(node(&s, NodeId(instance)).kind, NodeKind::SymbolInstance { .. }));
            let group = run(&mut s, "object.group", json!({"ids": [instance, squares[1]]}))["id"].as_u64().unwrap();
            for (id, params) in &effects {
                run(&mut s, "effect.apply", json!({"effect": id, "params": params, "ids": [group], "item": null}));
            }
            let before = render(&s);
            run(&mut s, "effect.expandAppearance", json!({"ids": [group]}));
            let after = render(&s);
            for (state, image) in [("drawn", &before), ("expanded", &after)] {
                assert_eq!([30, 110].map(|x| image.pixel(x, 30)), [cyan; 2], "{what}, {state}: the squares");
                if effects.len() > 2 {
                    assert_eq!([30, 110].map(|x| image.pixel(x, 90)), [green; 2], "{what}, {state}: their shadows");
                }
            }
            let diff = differing(&before, &after, 64);
            assert_eq!(diff, 0, "{what}: {diff} pixels differ");
            assert!(node(&s, NodeId(group)).appearance.effects.is_empty(), "{what}: no effects are left on the group");
        }
    }
}

/// Vector Bevel makes no facets of an image, so Expand Appearance recolors its pixels: a red image with
/// inverted colors stays cyan and has no color adjustment left.
#[test]
fn an_adjusted_image_with_a_vector_bevel_is_recolored_when_expanded() {
    let mut s = session();
    let png = crate::tests_links::png(30, 30, [255, 0, 0]);
    let data = vectorcraft_format::base64_encode(&png);
    run(&mut s, "file.place", json!({"name": "red.png", "dataBase64": data, "at": [65, 35], "link": false}));
    let id = s.doc().unwrap().selection.objects[0];
    for (effect, params) in [("stylize.vectorBevel", json!({})), ("adjust.curves", json!({"points": "0,255 255,0"}))] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0], "item": null}));
    }
    assert_eq!(render(&s).pixel(65, 35), [0, 255, 255, 255], "drawn");
    run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
    assert_eq!(render(&s).pixel(65, 35), [0, 255, 255, 255], "expanded");
    let left: Vec<String> = node(&s, id).appearance.effects.iter().map(|e| e.id.clone()).collect();
    assert_eq!(left, ["stylize.vectorBevel"]);
}

/// Extrude draws no solids for an image. Expand Appearance inverts the pixels and applies the adjustment.
#[test]
fn an_adjusted_image_with_an_extrude_is_recolored_when_expanded() {
    let mut s = session();
    let png = crate::tests_links::png(30, 30, [255, 0, 0]);
    let data = vectorcraft_format::base64_encode(&png);
    run(&mut s, "file.place", json!({"name": "red.png", "dataBase64": data, "at": [65, 35], "link": false}));
    let id = s.doc().unwrap().selection.objects[0];
    // The fixture represents saved art that carries a 3D effect on an image.
    s.edit("Add saved Extrude effect", |d, _| {
        let effect = vectorcraft_render::effects::new_effect("threeD.extrude", &json!({"depth": 20})).unwrap();
        d.node_mut(id).unwrap().appearance.effects.push(effect);
        Ok(())
    })
    .unwrap();
    run(&mut s, "effect.apply", json!({"effect": "adjust.curves", "params": {"points": "0,255 255,0"}, "ids": [id.0], "item": null}));
    assert_eq!(render(&s).pixel(65, 35), [0, 255, 255, 255], "drawn");
    run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
    assert_eq!(render(&s).pixel(65, 35), [0, 255, 255, 255], "expanded");
    assert!(!node(&s, id).appearance.effects.iter().any(|e| e.id == "adjust.curves"));
}

/// A color adjustment recolors the shaded faces of a 3D effect or Vector Bevel on a path or a group, the art
/// of a symbol instance in an envelope with Offset Path, and the flat art of an instance with a Vector Bevel,
/// which makes no facets of it. Expand Appearance keeps the colors that are drawn.
#[test]
fn an_adjustment_of_shaded_and_reshaped_art_keeps_its_colors_when_expanded() {
    let make_square = |s: &mut Session, x: f64| {
        let id = run(s, "shape.rectangle", json!({"x": x, "y": 60, "width": 60, "height": 60}))["id"].as_u64().unwrap();
        run(s, "paint.setFill", json!({"color": "#c04010"}));
        run(s, "paint.setStroke", json!({"none": true}));
        id
    };
    let path = |s: &mut Session| make_square(s, 60.0);
    let gradient = |s: &mut Session| {
        gradient_rect(
            s,
            Rect::new(60.0, 60.0, 120.0, 120.0),
            json!({"kind": "linear", "stops": [{"offset": 0, "color": "#c04010"}, {"offset": 1, "color": "#803020"}]}),
            false,
        )
        .0
    };
    let group = |s: &mut Session| {
        let ids = [make_square(s, 30.0), make_square(s, 110.0)];
        run(s, "object.group", json!({"ids": ids}))["id"].as_u64().unwrap()
    };
    let instance = |s: &mut Session| {
        make_square(s, 60.0);
        run(s, "symbol.new", json!({"name": "Mark"}))["id"].as_u64().unwrap()
    };
    let envelope = |s: &mut Session| {
        instance(s);
        run(s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20}))["id"].as_u64().unwrap()
    };
    let extrude = ("threeD.extrude", json!({"depth": 20}));
    let rendered = ("threeD.extrude", json!({"depth": 20, "render": {"mode": "rendered", "quality": "low"}}));
    let bevel = ("stylize.vectorBevel", json!({}));
    let offset = ("path.offsetPath", json!({"offset": 6}));
    type Make<'a> = &'a dyn Fn(&mut Session) -> u64;
    let cases: [(&str, Make<'_>, _); _] = [
        ("path", &path, &extrude),
        ("gradient path", &gradient, &rendered),
        ("path", &path, &bevel),
        ("symbol instance", &instance, &bevel),
        ("group", &group, &extrude),
        ("group", &group, &bevel),
        ("envelope", &envelope, &offset),
    ];
    for (kind, make, (effect, params)) in cases {
        let what = format!("{effect} on {kind}");
        let mut s = session();
        let id = make(&mut s);
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id], "item": null}));
        let unadjusted = render(&s);
        run(&mut s, "effect.apply", json!({"effect": "adjust.curves", "params": {"points": "0,255 255,0"}, "ids": [id], "item": null}));
        let before = render(&s);
        assert!(differing(&unadjusted, &before, 8) > 1000, "{what}: the adjustment shows");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id]}));
        let after = render(&s);
        let diff = differing(&before, &after, 8);
        assert!(diff < 200, "{what}: {diff} pixels differ");
        assert!(node(&s, NodeId(id)).appearance.effects.is_empty(), "{what}: no effects are left on the object");
    }
}

/// One member of a group, or a group in it, has a color adjustment and the group has only a Vector Bevel. One
/// Expand Appearance recolors the facets of that member once and leaves no adjustment.
#[test]
fn members_with_an_adjustment_in_a_beveled_group_are_recolored_when_expanded() {
    for nested in [false, true] {
        let what = format!("the adjustment on a group in the group: {nested}");
        let mut s = session();
        let [adjusted, plain] = [30, 110].map(|x| {
            let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": 60, "width": 60, "height": 60}))["id"].as_u64().unwrap();
            run(&mut s, "paint.setFill", json!({"color": "#c04010"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            id
        });
        let adjusted = if nested { run(&mut s, "object.group", json!({"ids": [adjusted]}))["id"].as_u64().unwrap() } else { adjusted };
        run(&mut s, "effect.apply", json!({"effect": "adjust.curves", "params": {"points": "0,255 255,0"}, "ids": [adjusted], "item": null}));
        let group = run(&mut s, "object.group", json!({"ids": [adjusted, plain]}))["id"].as_u64().unwrap();
        run(&mut s, "effect.apply", json!({"effect": "stylize.vectorBevel", "params": {}, "ids": [group], "item": null}));
        let before = render(&s);
        run(&mut s, "effect.expandAppearance", json!({"ids": [group]}));
        let diff = differing(&before, &render(&s), 8);
        assert!(diff < 200, "{what}: {diff} pixels differ");
        let mut left: Vec<String> = vec![];
        node(&s, NodeId(group)).walk(&mut |n| left.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
        assert_eq!(left, Vec::<String>::new(), "{what}");
    }
}

/// A group with Transform and Invert Colors holds two red symbol instances. The first one (20..40 across)
/// turns its Rasterize image and stays an instance on the canvas. The second one (100..120 across) has Offset
/// Path. Both become cyan, and Expand Appearance keeps that color, also when the Transform effect makes
/// copies that each have a shadow.
#[test]
fn a_placed_image_of_an_instance_takes_the_adjustment_beside_a_reshaped_one_when_expanded() {
    let invert = ("adjust.curves", json!({"points": "0,255 255,0"}));
    let shadow = ("stylize.dropShadow", json!({"x": 60, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let moved = ("distort.transform", json!({"moveV": 100}));
    let copied = ("distort.transform", json!({"moveV": 100, "copies": 1}));
    let image = [("rasterize", json!({"useDocumentResolution": false, "resolution": 72})), ("distort.transform", json!({"rotate": 90}))];
    let offset = [("path.offsetPath", json!({"offset": 6}))];
    let cyan = [0, 255, 255, 255];
    for (what, effects, rows) in
        [("moved", vec![moved, invert.clone()], vec![130]), ("copies with shadows", vec![shadow, copied, invert], vec![30, 130])]
    {
        let mut s = session();
        let instances = [(20, "Image", &image[..]), (100, "Paths", &offset[..])].map(|(x, name, own)| {
            let square = run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 20, "height": 20}))["id"].as_u64().unwrap();
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            let id = run(&mut s, "symbol.new", json!({"name": name, "ids": [square]}))["id"].as_u64().unwrap();
            for (effect, params) in own {
                run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id], "item": null}));
            }
            id
        });
        let group = run(&mut s, "object.group", json!({ "ids": instances }))["id"].as_u64().unwrap();
        for (effect, params) in &effects {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [group], "item": null}));
        }
        let before = render(&s);
        run(&mut s, "effect.expandAppearance", json!({"ids": [group]}));
        let after = render(&s);
        for (state, image) in [("drawn", &before), ("expanded", &after)] {
            for y in &rows {
                assert_eq!([30, 110].map(|x| image.pixel(x, *y)), [cyan; 2], "{what}, {state}, at {y}");
            }
        }
        assert!(node(&s, NodeId(group)).appearance.effects.is_empty(), "{what}: no effects are left on the group");
    }
}

/// A group's shadow falls from its member's shadow too, and Expand Appearance keeps that part: the
/// square (20..40) has its shadow 20 pt to its right, and the group's shadow is 15 pt below both.
#[test]
fn a_groups_shadow_falls_from_its_members_shadow_when_expanded() {
    let green = |x: f64, y: f64| json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": green(20.0, 0.0)}));
    let id = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": green(0.0, 15.0), "ids": [id], "item": null}));
    let before = render(&s);
    assert_eq!(before.pixel(50, 47), [0, 255, 0, 255], "the shadow of the member's shadow");
    run(&mut s, "effect.expandAppearance", json!({"ids": [id]}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
}

/// Each copy of the solids of a 3D effect on a path or a group draws the drop shadow listed before
/// the Transform effect under itself, and Expand Appearance keeps those shadows: the square (20..40)
/// has its shadow 20 pt to its right, which paints over its copy moved 30 pt right (50..70), and the
/// copy has its own (70..90). The expanded art has no effects left.
#[test]
fn each_copied_solids_shadow_expands_as_the_canvas_draws_it() {
    for grouped in [false, true] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        if grouped {
            run(&mut s, "object.group", json!({}));
        }
        let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        for (effect, params) in [
            ("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0})),
            ("stylize.dropShadow", shadow),
            ("distort.transform", json!({"moveH": 30, "copies": 1})),
        ] {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params}));
        }
        let before = render(&s);
        assert_eq!(before.pixel(55, 30), [0, 255, 0, 255], "grouped {grouped}: the square's shadow over the copy");
        assert_eq!(before.pixel(80, 30), [0, 255, 0, 255], "grouped {grouped}: the copy's shadow");
        assert_eq!(before.pixel(100, 30), [255, 255, 255, 255], "grouped {grouped}: past the copy's shadow");
        run(&mut s, "effect.expandAppearance", json!({}));
        let after = render(&s);
        let diff = differing(&before, &after, 64);
        assert_eq!(diff, 0, "grouped {grouped}: {diff} pixels differ");
        let mut effects = 0;
        for l in &s.doc().unwrap().doc.layers {
            l.walk(&mut |n| effects += n.appearance.effects.len());
        }
        assert_eq!(effects, 0, "grouped {grouped}: no effects are left");
    }
}

/// Each copy of the Transform effect of a group, a symbol instance or an image draws the shadow of
/// the object's own fill under itself, moved and scaled with it, and Expand Appearance keeps those
/// shadows. The square (20..40) has its shadow 20 pt to its right. Its copy scaled 200 % and moved
/// 80 pt down (10..50 across, 90..130 down) has its own 40 pt to its right, and its copy moved 30 pt
/// to its right (50..70) has the square's shadow on it. Symbol art with a shadow of its own keeps
/// that one too, turned with the copy. The image's fill has the shape of its frame on each copy.
#[test]
fn each_copys_fill_shadow_on_a_group_an_instance_or_an_image_expands_as_the_canvas_draws_it() {
    let green = |x: f64, y: f64| json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let below = (json!({"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1}), Some((80, 110)));
    let over = (json!({"moveH": 30, "copies": 1}), Some((55, 30)));
    let turned = (json!({"rotate": 90, "moveV": 80, "copies": 1}), None);
    for make in ["object.group", "symbol.new", "own shadow", "object.rasterize"] {
        for (copies, pixel) in [&below, &over, &turned] {
            let what = format!("{make} {copies}");
            let mut s = session();
            run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20}));
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            let made = match make {
                "object.group" => run(&mut s, make, json!({})),
                "object.rasterize" => run(&mut s, make, json!({"ppi": 72, "padding": 0})),
                _ => {
                    if make == "own shadow" {
                        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": green(0.0, 15.0)}));
                    }
                    run(&mut s, "symbol.new", json!({"name": "Box"}))
                }
            };
            let id = made["id"].as_u64().unwrap();
            run(&mut s, "select.set", json!({"ids": [id]}));
            run(&mut s, "appearance.addFill", json!({"ids": [id]}));
            run(&mut s, "paint.setFill", json!({"ids": [id], "item": 0, "color": "#ff0000"}));
            if make == "object.rasterize" {
                let frame = json!({"relative": true, "extraW": 0, "extraH": 0});
                run(&mut s, "effect.apply", json!({"effect": "convertToShape.rectangle", "params": frame, "ids": [id], "item": 0}));
            }
            run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": green(20.0, 0.0), "ids": [id], "item": 0}));
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "ids": [id], "item": null}));
            let before = render(&s);
            // The image is drawn above its fill, so its copies cover the shadows of the ones above.
            if let Some((x, y)) = pixel.filter(|p| make != "object.rasterize" || *p == (80, 110)) {
                assert_eq!(before.pixel(x, y), [0, 255, 0, 255], "{what}: a copy's shadow");
            }
            run(&mut s, "effect.expandAppearance", json!({"ids": [id]}));
            let after = render(&s);
            let diff = differing(&before, &after, 64);
            assert_eq!(diff, 0, "{what}: {diff} pixels differ");
        }
    }
}

/// Outline Stroke on a path whose copies carry crop marks outlines the path's stroke in each copy
/// and keeps the marks as lines: 8 of them, open and stroked, around each copy.
#[test]
fn outline_stroke_keeps_the_crop_marks_on_copies_as_lines() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut s, "stroke.set", json!({"weight": 2}));
    for (effect, params) in [("cropMarks", json!({})), ("distort.transform", json!({"moveV": 80, "copies": 1}))] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "item": null}));
    }
    run(&mut s, "object.path.outlineStroke", json!({}));
    let strokes = |n: &vectorcraft_doc::Node| {
        n.appearance.items.iter().filter(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(st) if !st.paint.is_none() && st.visible)).count()
    };
    let (mut marks, mut lines, mut stroked) = (0, 0, 0);
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| {
            stroked += strokes(n);
            if n.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                marks += 1;
                n.walk(&mut |c| lines += strokes(c));
            }
        });
    }
    assert_eq!((marks, lines), (2, 16), "the marks of both copies are lines");
    assert_eq!(stroked, 16, "the strokes of both copies of the path are outlined");
}

/// Expand Appearance of a compound shape, and of a group with a Pathfinder effect, keeps the shadow
/// that each copy of its Transform effect carries: red squares 20..40 and 30..50 across intersect in
/// 30..40, and the copy scaled 200 % about the center of the intersection with its shadow and moved
/// 80 pt down (15..35 across, 90..130 down) has its own shadow 40 pt to its right. No effects are
/// left, and each object has an id of its own.
#[test]
fn each_copys_shadow_on_an_intersection_expands_as_the_canvas_draws_it() {
    for compound in [false, true] {
        let mut s = session();
        let mut ids = vec![];
        for x in [20, 30] {
            ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 20, "height": 20}))["id"].as_u64().unwrap());
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
        }
        run(&mut s, "select.set", json!({"ids": ids}));
        if compound {
            run(&mut s, "object.compoundShape.make", json!({"mode": "intersect"}));
        } else {
            run(&mut s, "object.group", json!({}));
            run(&mut s, "effect.apply", json!({"effect": "pathfinder.intersect"}));
        }
        let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "item": null}));
        let copies = json!({"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1});
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "item": null}));
        let before = render(&s);
        assert_eq!(before.pixel(25, 110), [255, 0, 0, 255], "compound {compound}: the copy");
        assert_eq!(before.pixel(40, 110), [255, 255, 255, 255], "compound {compound}: between the copy and its shadow");
        assert_eq!(before.pixel(65, 110), [0, 255, 0, 255], "compound {compound}: the copy's shadow");
        run(&mut s, "effect.expandAppearance", json!({}));
        let diff = differing(&before, &render(&s), 64);
        assert_eq!(diff, 0, "compound {compound}: {diff} pixels differ");
        let (mut seen, mut count, mut effects) = (std::collections::HashSet::new(), 0, 0);
        for l in &s.doc().unwrap().doc.layers {
            l.walk(&mut |n| {
                seen.insert(n.id);
                count += 1;
                effects += n.appearance.effects.len();
            });
        }
        assert_eq!(seen.len(), count, "compound {compound}: each object has an id of its own");
        assert_eq!(effects, 0, "compound {compound}: no effects are left");
    }
}

/// Expand Appearance and Flatten Transparency of a Shaper group keep the shadow that each copy of
/// its Transform effect carries. The scribble leaves the face 0..50 across, 50..150 down, of two
/// squares; its shadow is 60 pt to its right, and the copy scaled 40 % about the center of the face
/// with its shadow and moved 120 pt right (153..173 across, 80..120 down) has its own shadow 24 pt
/// to its right. The result is no Shaper group and holds none of the original shapes, and each
/// object has an id of its own.
#[test]
fn each_copys_shadow_on_a_shaper_group_expands_as_the_canvas_draws_it() {
    for command in ["effect.expandAppearance", "object.flattenTransparency"] {
        let mut s = session();
        let originals = [0, 50].map(|x| {
            let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap();
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            NodeId(id)
        });
        run(&mut s, "select.set", json!({"ids": originals.map(|id| id.0)}));
        let scribble = json!({"points": [[65, 70], [85, 90], [65, 110], [85, 130]]});
        let g = run(&mut s, "shaper.scribble", scribble)["id"].as_u64().unwrap();
        assert!(node(&s, NodeId(g)).extras().shaper.is_some());
        let shadow = json!({"x": 60, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "ids": [g], "item": null}));
        let copies = json!({"scaleH": 40, "scaleV": 40, "moveH": 120, "copies": 1});
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "ids": [g], "item": null}));
        run(&mut s, "select.set", json!({"ids": [g]}));
        let (red, green, white) = ([255, 0, 0, 255], [0, 255, 0, 255], [255, 255, 255, 255]);
        // The face, its shadow, an original shape beside the copy, the copy and its shadow.
        let want = [(25, red), (85, green), (145, white), (163, red), (187, green)];
        let before = render(&s);
        for (x, color) in want {
            assert_eq!(before.pixel(x, 100), color, "{command}, before, at {x}");
        }
        run(&mut s, command, json!({"ids": [g]}));
        let after = render(&s);
        for (x, color) in want {
            let got = after.pixel(x, 100);
            for (a, b) in got.iter().zip(color) {
                assert!(a.abs_diff(b) < 32, "{command}, after, at {x}: {got:?}");
            }
        }
        let doc = &s.doc().unwrap().doc;
        let (mut seen, mut count, mut shapers, mut effects) = (std::collections::HashSet::new(), 0, 0, 0);
        for l in &doc.layers {
            l.walk(&mut |n| {
                seen.insert(n.id);
                count += 1;
                shapers += usize::from(n.extras().shaper.is_some());
                effects += n.appearance.effects.len();
            });
        }
        assert_eq!(seen.len(), count, "{command}: each object has an id of its own");
        assert_eq!((shapers, effects), (0, 0), "{command}: no Shaper group and no effects are left");
        for id in originals {
            assert!(doc.node(id).is_none(), "{command}: an original shape is left");
        }
    }
}

/// Expand Appearance and Flatten Transparency of a group whose own fill has an Offset Path keep that
/// offset, and the shadow that each copy of the group's Transform effect carries. The red square
/// (30..50 across) lies on the group's blue fill, 5 pt larger on every side (25..55), whose shadow is
/// 60 pt to its right (85..115). The copy scaled 50 % about the center of the art with its shadow, 30
/// pt to the right of the square's, and moved 95 pt right (145..155) lies on a fill 5 pt larger
/// (140..160), whose shadow is 30 pt to its right (170..190). No effects are left, and each object
/// has an id of its own.
#[test]
fn each_copys_shadow_on_a_group_whose_own_fill_is_offset_expands_as_the_canvas_draws_it() {
    for command in ["effect.expandAppearance", "object.flattenTransparency"] {
        let mut s = session();
        let square = run(&mut s, "shape.rectangle", json!({"x": 30, "y": 90, "width": 20, "height": 20}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "select.set", json!({"ids": [square]}));
        let g = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        s.edit("Own fill", |d, _| {
            let n = d.node_mut(NodeId(g)).unwrap();
            let mut blue = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
            blue.effects = vec![vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true }];
            n.appearance.items = vec![AppearanceItem::Fill(blue)];
            n.appearance.set_contents_at(1);
            Ok(())
        })
        .unwrap();
        let shadow = json!({"x": 60, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "ids": [g], "item": null}));
        let copies = json!({"scaleH": 50, "scaleV": 50, "moveH": 95, "copies": 1});
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "ids": [g], "item": null}));
        run(&mut s, "select.set", json!({"ids": [g]}));
        let (red, green, blue, white) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]);
        // The fill, the square and their shadow, a gap, then the copy's fill, square and shadow.
        let want = [(27, blue), (40, red), (100, green), (127, white), (142, blue), (150, red), (165, white), (180, green)];
        let before = render(&s);
        for (x, color) in want {
            assert_eq!(before.pixel(x, 100), color, "{command}, before, at {x}");
        }
        run(&mut s, command, json!({"ids": [g]}));
        let after = render(&s);
        for (x, color) in want {
            let got = after.pixel(x, 100);
            for (a, b) in got.iter().zip(color) {
                assert!(a.abs_diff(b) < 32, "{command}, after, at {x}: {got:?}");
            }
        }
        let doc = &s.doc().unwrap().doc;
        let (mut seen, mut count, mut effects) = (std::collections::HashSet::new(), 0, 0);
        for l in &doc.layers {
            l.walk(&mut |n| {
                seen.insert(n.id);
                count += 1;
                effects += n.appearance.effects.len() + n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>();
            });
        }
        assert_eq!(seen.len(), count, "{command}: each object has an id of its own");
        assert_eq!(effects, 0, "{command}: no effects are left");
    }
}

/// A member's own Offset Path applies before the copying Transform effect of its group, which has
/// a stroke of its own, whether or not a shadow is listed before that Transform effect: the copy
/// scaled 200 % draws the offset square scaled, with or without a shadow at 0 % opacity.
#[test]
fn a_members_offset_path_applies_before_its_painted_groups_copies() {
    let draw = |shadow: bool| {
        let mut s = session();
        let mut ids = vec![];
        for x in [20, 40] {
            ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 10, "height": 10}))["id"].as_u64().unwrap());
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
        }
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 5}}));
        run(&mut s, "select.set", json!({"ids": ids}));
        let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "appearance.addStroke", json!({}));
        if shadow {
            let fx = json!({"x": 10, "y": 0, "blur": 0, "opacity": 0, "mode": "normal", "color": "#00ff00"});
            run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": fx}));
        }
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1}}));
        let n = node(&s, g);
        assert_eq!(vectorcraft_render::effects::outer_effects(&n).len() < n.appearance.effects.len(), shadow, "each copy carries the shadow");
        render(&s)
    };
    let diff = differing(&draw(false), &draw(true), 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
}

/// Each copy of type's Transform effect draws the drop shadow listed before the effect under
/// itself, scaled with it, and Expand Appearance keeps those shadows: the type's copy, scaled 200 %
/// and moved 80 pt down, has its shadow 40 pt to the right of its letters rather than the type's
/// own 20 pt.
#[test]
fn each_copys_shadow_on_type_expands_as_the_canvas_draws_it() {
    let mut s = session();
    let t = run(&mut s, "text.create", json!({"x": 20, "y": 60, "text": "I", "size": 40}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1}}));
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    let before = render(&s);
    assert!((0..100u32).any(|y| (0..200u32).any(|x| before.pixel(x, y) == [255, 0, 0, 255])), "the type draws in red");
    // The rightmost red pixel of the copy, below the type, and 38 pt right of it the copy's shadow.
    let red =
        (100..200u32).flat_map(|y| (0..200u32).map(move |x| (x, y))).filter(|&(x, y)| before.pixel(x, y) == [255, 0, 0, 255]).max_by_key(|p| p.0);
    let (x, y) = red.expect("the copy");
    assert_eq!(before.pixel(x + 38, y), [0, 255, 0, 255], "the copy's shadow, 40 pt to the right of ({x}, {y})");
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
}

/// The drop shadow of a stroke of type's own falls on the characters when the stroke is above them
/// and behind them, over a painted frame, when it is below. Expand Appearance keeps it there.
#[test]
fn the_shadow_of_types_own_stroke_expands_as_the_canvas_draws_it() {
    let mut s = session();
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    let shadow = json!({"x": 5, "y": 5, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"});
    let mut shown = vec![];
    for (below, framed) in [(false, false), (true, false), (true, true)] {
        let id = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "HI", "size": 120}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 3.0);
        stroke.effects.push(vectorcraft_render::effects::new_effect("stylize.dropShadow", &shadow).unwrap());
        s.edit("Stroke", |d, _| {
            let n = d.node_mut(id).unwrap();
            n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            n.appearance.set_contents_at(usize::from(below));
            if let NodeKind::Text(t) = &mut n.kind
                && framed
            {
                let frame = craft_geom::shapes::rectangle(Rect::new(-10.0, -110.0, 170.0, 70.0));
                t.kind = vectorcraft_doc::TextKind::Area { frame };
                let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
                t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(yellow, Paint::None, 0.0)));
            }
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        shown.push(before.pixels.as_chunks::<4>().0.iter().filter(|p| p[2] > 200 && p[0] < 60 && p[1] < 60).count());
        run(&mut s, "effect.expandAppearance", json!({}));
        let mut live = 0;
        selected(&s).walk(&mut |n| live += n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>());
        assert_eq!(live, 0, "below the characters {below}, framed {framed}: the shadow became an image");
        let diff = differing(&before, &render(&s), 64);
        assert!(diff < 50, "below the characters {below}, framed {framed}: {diff} pixels differ");
        run(&mut s, "edit.clear", json!({}));
    }
    assert!(shown[2] > 150, "the shadow falls on the painted frame: {shown:?}");
    assert!(shown[0] > shown[1] + 150, "the stroke above the characters casts its shadow on them: {shown:?}");
}

/// Expand Appearance keeps the whole shadow of a half-transparent fill of type's own below its
/// characters, the part that shows through the fill included.
#[test]
fn the_shadow_under_types_own_translucent_fill_expands_as_the_canvas_draws_it() {
    let mut s = session();
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    let id = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "HI", "size": 120}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    let shadow = json!({"x": 3, "y": 3, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"});
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.opacity = 0.5;
    fill.effects.push(vectorcraft_render::effects::new_effect("stylize.dropShadow", &shadow).unwrap());
    s.edit("Fill", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        n.appearance.set_contents_at(1);
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    // The fill alone is half red on white: green and blue alike. Over its shadow, blue is well above green.
    let through = before.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 130 && p[2] > p[1].saturating_add(30)).count();
    assert!(through > 300, "the shadow shows through the fill on {through} pixels");
    run(&mut s, "effect.expandAppearance", json!({}));
    let diff = differing(&before, &render(&s), 24);
    assert!(diff < 100, "{diff} pixels differ");
}

#[test]
fn reshaped_type_keeps_the_shadow_through_its_lowest_fill_when_expanded() {
    let mut s = session();
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    let id = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "HI", "size": 120}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 10}}));
    let shadow = json!({"x": 5, "y": 5, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"});
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.opacity = 0.5;
    fill.effects.push(vectorcraft_render::effects::new_effect("stylize.dropShadow", &shadow).unwrap());
    s.edit("Fill", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        n.appearance.set_contents_at(1);
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    let through_fill = |p: &[u8; 4]| (115..=140).contains(&p[2]) && p[2] > p[1].saturating_add(30);
    let through = before.pixels.as_chunks::<4>().0.iter().filter(|p| through_fill(p)).count();
    assert!(through > 300, "the shadow shows through the fill on {through} pixels");
    run(&mut s, "effect.expandAppearance", json!({}));
    let mut has_image = false;
    selected(&s).walk(&mut |n| {
        has_image |= matches!(n.kind, NodeKind::Image(_));
        for item in &n.appearance.items {
            assert!(item.effects().is_empty(), "the expanded fill or stroke has no live effects");
        }
    });
    assert!(has_image, "the expanded selection contains an image");
    let after = render(&s);
    assert_eq!(before.pixels.len(), after.pixels.len());
    let diff = before
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.pixels.as_chunks::<4>().0.iter())
        .filter(|(p, q)| through_fill(p) && (0..3).any(|i| p[i].abs_diff(q[i]) > 20))
        .count();
    assert!(diff < 100, "{diff} pixels differ");
}

/// A Transform effect listed after the drop shadow of type scales that shadow's offset on the canvas.
/// Expand Appearance keeps it, also when a fill below the characters casts a shadow of its own.
#[test]
fn a_types_shadow_beside_that_of_its_fill_expands_scaled_by_a_later_transform() {
    let mut s = session();
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    // The edges of the letters lie between whole pixels. Images that are finer than the canvas after the
    // Transform effect doubles their size keep them sharp.
    run(&mut s, "document.rasterEffectsSettings", json!({"resolution": 288}));
    let id = NodeId(run(&mut s, "text.create", json!({"x": 70, "y": 120, "text": "HI", "size": 60}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    let shadow = |x: f64, y: f64| json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"});
    let effect = |id: &str, params: Value| vectorcraft_render::effects::new_effect(id, &params).unwrap();
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.effects.push(effect("stylize.dropShadow", shadow(0.0, 3.0)));
    s.edit("Fill", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        n.appearance.set_contents_at(1);
        n.appearance.effects =
            vec![effect("stylize.dropShadow", shadow(8.0, 0.0)), effect("distort.transform", json!({"scaleH": 200, "scaleV": 200}))];
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let mut live = 0;
    selected(&s).walk(&mut |n| live += n.appearance.effects.len() + n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>());
    assert_eq!(live, 0, "the shadows became images");
    let after = render(&s);
    // The images are drawn between whole pixels, which changes the smoothed edges of the shadows. Each pixel
    // keeps a color between those that it and the pixels around it had. A shadow offset by half as much
    // would break that in a strip along the letters.
    let strays = |x: u32, y: u32| {
        let around: Vec<_> = (y - 1..=y + 1).flat_map(|v| (x - 1..=x + 1).map(move |u| (u, v))).map(|(u, v)| before.pixel(u, v)).collect();
        after.pixel(x, y).iter().enumerate().any(|(i, q)| {
            let least = around.iter().map(|p| p[i]).min().unwrap();
            let most = around.iter().map(|p| p[i]).max().unwrap();
            *q < least.saturating_sub(64) || *q > most.saturating_add(64)
        })
    };
    let diff = (1..199).flat_map(|y| (1..199).map(move |x| (x, y))).filter(|&(x, y)| strays(x, y)).count();
    assert_eq!(diff, 0, "{diff} pixels have a color that was not beside them");
}

#[test]
fn a_blurred_type_fill_expands_with_its_frame_when_it_multiplies() {
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    for blend in [BlendMode::Normal, BlendMode::Multiply] {
        let mut s = session();
        let id = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "HI", "size": 100}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "paint.setFill", json!({"none": true}));
        let blur = vectorcraft_render::effects::new_effect("blur.gaussian", &json!({"radius": 4})).unwrap();
        let frame_effect = if blend == BlendMode::Normal {
            vectorcraft_render::effects::new_effect("path.offsetPath", &json!({"offset": 5})).unwrap()
        } else {
            blur.clone()
        };
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
        fill.blend = blend;
        fill.effects.push(blur);
        let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
        let mut frame_paint = vectorcraft_doc::Appearance::basic(yellow.clone(), Paint::None, 0.0);
        frame_paint.effects.push(frame_effect);
        s.edit("Type appearance", |d, _| {
            let n = d.node_mut(id).unwrap();
            let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
            let frame = craft_geom::shapes::rectangle(Rect::new(-10.0, -110.0, 170.0, 70.0));
            t.kind = vectorcraft_doc::TextKind::Area { frame };
            t.type_path_paint = Some(Box::new(frame_paint));
            n.appearance.items = vec![AppearanceItem::Fill(fill)];
            n.appearance.set_contents_at(1);
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        run(&mut s, "effect.expandAppearance", json!({}));
        let expanded = selected(&s);
        if blend == BlendMode::Normal {
            let mut has_frame = false;
            let mut has_image = false;
            expanded.walk(&mut |n| {
                if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.appearance.fill_paint() == yellow {
                    assert!(n.appearance.effects.is_empty(), "Offset Path is baked into the frame");
                    has_frame = true;
                }
                has_image |= matches!(n.kind, NodeKind::Image(_));
            });
            assert!(has_frame, "the painted frame stays a vector path");
            assert!(has_image, "the blurred fill expands into an image");
        } else {
            let mut blends = vec![];
            expanded.walk(&mut |n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    blends.push(n.blend);
                }
            });
            assert_eq!(blends, [BlendMode::Normal, BlendMode::Multiply], "an image of the frame under one of the fill");
        }
        let diff = differing(&before, &render(&s), 24);
        assert!(diff < 100, "{blend:?}: {diff} pixels differ");
    }
}

/// Each copy of the Transform effect of a blend, repeat or Intertwine group draws the drop shadow
/// listed before the effect under itself, and Expand Appearance keeps those shadows: the red squares'
/// green shadow falls 20 pt to their right on the copy, 10 pt to the right and 5 pt down. The expanded
/// art has no effects left, and each object in it an id of its own.
#[test]
fn each_copys_shadow_on_a_live_object_expands_as_the_canvas_draws_it() {
    let grid = json!({"rows": 2, "cols": 1, "vSpacing": 60});
    for (command, params) in [("object.blend.make", json!({})), ("object.repeat.grid", grid), ("object.intertwine.make", json!({}))] {
        let mut s = session();
        let mut ids = vec![];
        for x in [20, 30] {
            ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 30, "height": 30}))["id"].as_u64().unwrap());
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
        }
        run(&mut s, "select.set", json!({"ids": ids}));
        run(&mut s, command, params);
        let shadow = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 10, "moveV": 5, "copies": 1}}));
        let before = render(&s);
        // The squares end at 60 pt and their copy at 70 pt: between them the squares' shadow is on
        // the copy, and below the shadow the copy shows.
        assert_eq!(before.pixel(40, 35), [255, 0, 0, 255], "{command}: the squares");
        assert_eq!(before.pixel(65, 35), [0, 255, 0, 255], "{command}: their shadow, on the copy");
        assert_eq!(before.pixel(65, 52), [255, 0, 0, 255], "{command}: the copy, below that shadow");
        run(&mut s, "effect.expandAppearance", json!({}));
        let diff = differing(&before, &render(&s), 64);
        assert_eq!(diff, 0, "{command}: {diff} pixels differ");
        let (mut seen, mut count, mut effects) = (std::collections::HashSet::new(), 0, 0);
        for l in &s.doc().unwrap().doc.layers {
            l.walk(&mut |n| {
                seen.insert(n.id);
                count += 1;
                effects += n.appearance.effects.len();
            });
        }
        assert_eq!(seen.len(), count, "{command}: each object has an id of its own");
        assert_eq!(effects, 0, "{command}: no effects are left");
    }
}

/// The radius of the blurs that the tests below compare on the canvas and in expanded images. [`render`]
/// draws a point in one pixel, where a 1 pt blur is too narrow to show, and an expanded image is drawn
/// larger and averaged, so it holds that blur.
const VISIBLE_BLUR: f64 = 4.0;

/// A type fill with a blur and a Multiply shadow after it expands into one image with the frame that the
/// shadow blends with.
#[test]
fn a_blurred_type_fills_multiply_shadow_expands_blended_with_its_frame() {
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    let mut s = session();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "HI", "size": 100}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    let blur = vectorcraft_render::effects::new_effect("blur.gaussian", &json!({"radius": VISIBLE_BLUR})).unwrap();
    let shadow = json!({"x": 25, "y": 8, "blur": 0, "opacity": 100, "mode": "multiply", "color": "#00ffff"});
    let shadow = vectorcraft_render::effects::new_effect("stylize.dropShadow", &shadow).unwrap();
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
    fill.effects = vec![blur.clone(), shadow];
    let mut frame_paint = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0);
    frame_paint.effects.push(blur);
    s.edit("Type appearance", |d, _| {
        let n = d.node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
        let frame = craft_geom::shapes::rectangle(Rect::new(-10.0, -110.0, 170.0, 70.0));
        t.kind = vectorcraft_doc::TextKind::Area { frame };
        t.type_path_paint = Some(Box::new(frame_paint));
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        n.appearance.set_contents_at(1);
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    assert!(matches!(selected(&s).kind, NodeKind::Image(_)), "the fill and frame expand into one image");
    let diff = differing(&before, &render(&s), 40);
    assert!(diff < 150, "{diff} pixels differ");
}

/// A fill or stroke with a raster effect of type or of a path blends with the art behind the object
/// after Expand Appearance as on the canvas: with its own blend mode when the effect changes it, and
/// with that of its shadow.
#[test]
fn a_fill_with_a_raster_effect_expands_blended_with_the_art_behind_it() {
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        eprintln!("skipped: built without a font that draws the type");
        return;
    }
    let cyan = || Paint::solid(Color::rgb(0.0, 1.0, 1.0));
    let blur = vectorcraft_render::effects::new_effect("blur.gaussian", &json!({"radius": VISIBLE_BLUR})).unwrap();
    let shadow = json!({"x": 25, "y": 8, "blur": 0, "opacity": 100, "mode": "multiply", "color": "#00ffff"});
    let shadow = vectorcraft_render::effects::new_effect("stylize.dropShadow", &shadow).unwrap();
    let mut blurred = vectorcraft_doc::FillLayer::new(cyan());
    blurred.blend = BlendMode::Multiply;
    blurred.effects.push(blur.clone());
    let blurred = AppearanceItem::Fill(blurred);
    let mut plain_blur = vectorcraft_doc::FillLayer::new(cyan());
    plain_blur.effects.push(blur);
    let plain_blur = AppearanceItem::Fill(plain_blur);
    let mut cast = vectorcraft_doc::StrokeLayer::new(cyan(), 6.0);
    cast.effects.push(shadow.clone());
    let cast = AppearanceItem::Stroke(cast);
    let cases = [
        ("a blurred Multiply fill", vec![blurred.clone()], vec![]),
        ("a stroke's Multiply shadow over a blurred fill", vec![blurred.clone(), cast.clone()], vec![]),
        ("the object's Multiply shadow under a blurred fill", vec![plain_blur], vec![shadow.clone()]),
        // The object's shadow falls from the stroke's shadow too.
        ("the Multiply shadows of the object and of a stroke under a blurred fill", vec![cast, blurred], vec![shadow]),
    ];
    for on_type in [true, false] {
        for (what, items, own) in &cases {
            let mut s = session();
            run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 180, "height": 180}));
            run(&mut s, "paint.setFill", json!({"color": "#ffff00"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            let made = if on_type {
                // The letters' top is at a whole point, so that the images' pixels line up with those
                // of the canvas.
                run(&mut s, "text.create", json!({"x": 30, "y": 129.6, "text": "HI", "size": 100}))
            } else {
                run(&mut s, "shape.rectangle", json!({"x": 40, "y": 50, "width": 50, "height": 70}))
            };
            let id = NodeId(made["id"].as_u64().unwrap());
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            run(&mut s, "paint.setFill", json!({"none": true}));
            s.edit("Appearance", |d, _| {
                let n = d.node_mut(id).unwrap();
                n.appearance.items.clone_from(items);
                n.appearance.effects.clone_from(own);
                n.appearance.set_contents_at(0);
                Ok(())
            })
            .unwrap();
            let before = render(&s);
            let green = before.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] < 40 && p[1] > 215 && p[2] < 40).count();
            assert!(green > 300, "type {on_type}, {what}: cyan multiplies with the yellow square on {green} pixels");
            let out = run(&mut s, "effect.expandAppearance", json!({}));
            assert!(out.get("warning").is_none(), "type {on_type}, {what}: {out}");
            let mut live = 0;
            selected(&s).walk(&mut |n| live += n.appearance.effects.len() + n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>());
            assert_eq!(live, 0, "type {on_type}, {what}: the effects became images");
            let diff = differing(&before, &render(&s), 40);
            assert!(diff < 150, "type {on_type}, {what}: {diff} pixels differ");
        }
    }
}

#[test]
fn a_path_with_a_blurred_multiply_fill_expands_as_one_knockout_element() {
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 50, "width": 80, "height": 70}))["id"].as_u64().unwrap());
    let group = run(&mut s, "object.group", json!({}))["id"].clone();
    run(&mut s, "object.setProps", json!({"id": group, "knockout": "on"}));
    let mut blurred = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
    blurred.blend = BlendMode::Multiply;
    blurred.effects.push(vectorcraft_render::effects::new_effect("blur.gaussian", &json!({"radius": VISIBLE_BLUR})).unwrap());
    let base = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
    s.edit("Appearance", |d, _| {
        d.raster_effects_ppi = 72.0;
        d.node_mut(id).unwrap().appearance.items = vec![AppearanceItem::Fill(base), AppearanceItem::Fill(blurred)];
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    assert_eq!(node(&s, id).knockout, vectorcraft_doc::Knockout::Off);
    let diff = differing(&before, &render(&s), 40);
    assert!(diff < 150, "{diff} pixels differ");
}

/// A fill with a blur and a Multiply shadow after it stays in one image with the fill under it, which the
/// shadow blends with.
#[test]
fn a_blurred_fills_multiply_shadow_expands_blended_with_the_fill_under_it() {
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 50, "width": 80, "height": 70}))["id"].as_u64().unwrap());
    let blur = vectorcraft_render::effects::new_effect("blur.gaussian", &json!({"radius": 1})).unwrap();
    let shadow = json!({"x": 0, "y": 0, "blur": 0, "opacity": 100, "mode": "multiply", "color": "#00ffff"});
    let shadow = vectorcraft_render::effects::new_effect("stylize.dropShadow", &shadow).unwrap();
    let lower = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
    // The shadow shows through the translucent fill that casts it.
    let mut upper = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
    upper.opacity = 0.5;
    upper.effects = vec![blur, shadow];
    s.edit("Appearance", |d, _| {
        d.node_mut(id).unwrap().appearance.items = vec![AppearanceItem::Fill(lower), AppearanceItem::Fill(upper)];
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    assert!(matches!(selected(&s).kind, NodeKind::Image(_)), "the fills expand into one image");
    let diff = differing(&before, &render(&s), 40);
    assert!(diff < 150, "{diff} pixels differ");
}

/// The opacity of a fill does not fade the white that its Rasterize effect paints under it.
#[test]
fn a_translucent_fill_rasterized_on_white_expands_with_opaque_white() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 180, "height": 180}));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 80, "height": 80}))["id"].as_u64().unwrap());
    let raster = json!({"background": "white", "useDocumentResolution": false, "resolution": 72});
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.opacity = 0.5;
    fill.blend = BlendMode::Multiply;
    fill.effects.push(vectorcraft_render::effects::new_effect("rasterize", &raster).unwrap());
    s.edit("Appearance", |d, _| {
        d.node_mut(id).unwrap().appearance.items = vec![AppearanceItem::Fill(fill)];
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    // Half red on white is pink, and pink multiplies with blue to half blue.
    let half_blue = |p: &[u8; 4]| p[0] < 16 && p[1] < 16 && (112..=144).contains(&p[2]);
    let count = before.pixels.as_chunks::<4>().0.iter().filter(|p| half_blue(p)).count();
    assert!(count > 1000, "the pink image multiplies with the blue on {count} pixels");
    run(&mut s, "effect.expandAppearance", json!({}));
    let diff = differing(&before, &render(&s), 24);
    assert!(diff < 150, "{diff} pixels differ");
}

/// The image of a Multiply fill's Rasterize effect, moved by a Transform effect of the fill or of the
/// object, expands blended with the art behind the object, whose opacity stays. An image that also
/// holds another fill does not blend, and the result says so.
#[test]
fn a_moved_rasterize_image_expands_blended_with_the_art_behind_it() {
    let effect = |id: &str, params: Value| vectorcraft_render::effects::new_effect(id, &params).unwrap();
    let rasterize = || effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72}));
    let moved = || effect("distort.transform", json!({"moveH": 10}));
    let cyan = |effects: Vec<vectorcraft_doc::Effect>| {
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
        (fill.blend, fill.effects) = (BlendMode::Multiply, effects);
        AppearanceItem::Fill(fill)
    };
    let under = || AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0))));
    for (what, items, own, opacity, lost) in [
        ("moved by the fill", vec![cyan(vec![rasterize(), moved()])], vec![], 1.0, false),
        ("moved by the object", vec![cyan(vec![rasterize()])], vec![moved()], 1.0, false),
        ("on a translucent object", vec![cyan(vec![rasterize(), moved()])], vec![], 0.5, false),
        ("with a fill under it", vec![under(), cyan(vec![rasterize(), moved()])], vec![], 1.0, true),
    ] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 180, "height": 180}));
        run(&mut s, "paint.setFill", json!({"color": "#ffff00"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 50, "width": 80, "height": 70}))["id"].as_u64().unwrap());
        s.edit("Appearance", |d, _| {
            let n = d.node_mut(id).unwrap();
            (n.opacity, n.appearance.items, n.appearance.effects) = (opacity, items, own);
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        // Cyan multiplies with yellow to green, half of it at half the opacity.
        let red = if opacity < 1.0 { 112..=144 } else { 0..=16 };
        let green = before.pixels.as_chunks::<4>().0.iter().filter(|p| red.contains(&p[0]) && p[1] > 239 && p[2] < 16).count();
        assert!(green > 1000, "{what}: {green} pixels are green");
        let out = run(&mut s, "effect.expandAppearance", json!({}));
        assert_eq!(out.get("warning").is_some(), lost, "{what}: {out}");
        // Beside the fill under it, the moved image no longer multiplies with the yellow square.
        let diff = differing(&before, &render(&s), 40);
        assert_eq!(diff >= 150, lost, "{what}: {diff} pixels differ");
    }
}

const BLEND_LOSS_WARNING: &str =
    "raster effects made some objects into images: the blend modes of their fills, strokes and shadows don't reach the art behind them";

/// An image can hold one blend mode: Expand Appearance says so once when a fill has a blur and a
/// Multiply shadow after it, on however many objects. A blur after the shadow takes it into its
/// pixels on the canvas too, so nothing is lost.
#[test]
fn a_shadows_blend_mode_lost_in_an_image_warns_once() {
    let shadow = ("stylize.dropShadow", json!({"x": 6, "y": 6, "blur": 0, "opacity": 75, "mode": "multiply"}));
    let blur = ("blur.gaussian", json!({"radius": 3}));
    for (effects, warning) in [([blur.clone(), shadow.clone()], json!([BLEND_LOSS_WARNING])), ([shadow, blur], Value::Null)] {
        let mut s = session();
        let mut ids = vec![];
        for x in [20, 110] {
            ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 40, "width": 50, "height": 50}))["id"].clone());
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "paint.setFill", json!({"color": "#2255cc"}));
            for (effect, params) in &effects {
                run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "item": 0}));
            }
        }
        run(&mut s, "select.set", json!({"ids": ids}));
        let out = run(&mut s, "effect.expandAppearance", json!({}));
        assert_eq!(out["warningDetails"], warning, "{effects:?}");
    }
}

/// The image of a group with a Multiply Inner Glow does not blend the glow with the art behind a
/// half-transparent member.
#[test]
fn a_groups_inner_glow_over_a_translucent_member_warns_when_expanded() {
    for (opacity, warning) in [(1.0, Value::Null), (0.5, json!([BLEND_LOSS_WARNING]))] {
        let mut s = session();
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"color": "#2255cc"}));
        s.edit("Opacity", |d, _| {
            d.node_mut(id).unwrap().opacity = opacity;
            Ok(())
        })
        .unwrap();
        run(&mut s, "object.group", json!({}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.innerGlow", "params": {"mode": "multiply", "color": "#888888", "blur": 4}}));
        let out = run(&mut s, "effect.expandAppearance", json!({}));
        assert_eq!(out["warningDetails"], warning, "opacity {opacity}: {out}");
    }
}

/// Two shadows with different modes share one image. Nothing is lost when only one of them shows, or
/// when the object isolates its blending.
#[test]
fn shadows_with_two_modes_warn_only_when_a_blend_is_lost() {
    let shadow = |mode: &str, opacity: f64| json!({"x": 6, "y": 6, "blur": 0, "opacity": opacity, "mode": mode});
    for (hidden, isolate, warns) in [(false, false, true), (true, false, false), (false, true, false)] {
        let mut s = session();
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        let multiply = shadow("multiply", if hidden { 0.0 } else { 75.0 });
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": multiply, "item": null}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow("normal", 75.0), "item": null}));
        s.edit("Isolate", |d, _| {
            let n = d.node_mut(id).unwrap();
            assert_eq!(n.appearance.effects.len(), 2, "both shadows");
            n.isolate = isolate;
            Ok(())
        })
        .unwrap();
        let out = run(&mut s, "effect.expandAppearance", json!({}));
        let expected = warns.then(|| json!([BLEND_LOSS_WARNING]));
        assert_eq!(out.get("warningDetails"), expected.as_ref(), "hidden {hidden}, isolated {isolate}: {out}");
        let (mut images, mut live) = (0, 0);
        selected(&s).walk(&mut |n| {
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
            live += n.appearance.effects.len() + n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>();
        });
        assert_eq!((images, live), (1, 0), "hidden {hidden}, isolated {isolate}: the shadows expand into one image");
    }
}

/// A group's Transform effect runs after its member's own Offset Path in Expand Appearance as on
/// the canvas: the 100 pt square offset to 120 pt and scaled by half expands 60 pt wide.
#[test]
fn a_groups_effects_after_its_members_own_expand_as_the_canvas_draws_them() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}}));
    run(&mut s, "object.group", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}}));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
    let doc = &s.doc().unwrap().doc;
    let w = doc.node(doc.layers[0].id).and_then(|l| l.geometric_bounds()).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

/// Expand Appearance preserves the placed file's image in each copy and preserves shadows between copies.
#[test]
fn expanding_copies_of_a_placed_document_with_raster_effects_keeps_its_embedded_image() {
    let mut source = session();
    let red = [255, 0, 0, 255].repeat(40 * 40);
    let pixels =
        craft_image_codecs::Image::from_raw(40, 40, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, red).unwrap();
    let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    run(&mut source, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [65, 100], "link": false}));
    let dir = vectorcraft_testkit::TempDir::new("expand-placed-image");
    let path = dir.join("image.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&source.doc().unwrap().doc)).unwrap();

    for (effect, params, transform) in [
        ("blur.gaussian", json!({"radius": 3}), json!({"moveH": 70, "copies": 1})),
        (
            "stylize.dropShadow",
            json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}),
            json!({"moveH": 30, "moveV": 10, "copies": 1}),
        ),
    ] {
        let mut s = session();
        let placed = run(&mut s, "file.place", json!({"path": path, "at": [100, 100], "link": true}));
        let id = NodeId(placed["ids"][0].as_u64().unwrap());
        assert!(matches!(node(&s, id).kind, NodeKind::PlacedDocument(_)));
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "params": params}));
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "distort.transform", "params": transform}));
        let before = render(&s);
        let red_pixels = if effect == "stylize.dropShadow" {
            let [r, g, b, _] = before.pixel(95, 100);
            assert!(r < 60 && g > 200 && b < 60, "the original's shadow covers the copy at (95, 100)");
            [(55, 100), (95, 125)]
        } else {
            [(65, 100), (135, 100)]
        };
        for (x, y) in red_pixels {
            let [r, g, b, _] = before.pixel(x, y);
            assert!(r > 200 && g < 60 && b < 60, "{effect}: the image is visible at ({x}, {y})");
        }

        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        assert!(matches!(node(&s, id).kind, NodeKind::Image(_)), "{effect}: the object becomes an image");
        let diff = differing(&before, &render(&s), 64);
        assert!(diff < 100, "{effect}: {diff} pixels differ");
    }
}

/// A group's Transform effect runs after the own Offset Path of an image in it in Expand Appearance
/// as on the canvas: the 100 pt image cut to 80 pt and scaled by half shows 40 pt.
#[test]
fn a_groups_effects_after_its_images_own_expand_as_the_canvas_draws_them() {
    let mut s = session();
    let red = [255, 0, 0, 255].repeat(100 * 100);
    let pixels =
        craft_image_codecs::Image::from_raw(100, 100, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, red).unwrap();
    let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    run(&mut s, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [100, 100]}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": -10}}));
    run(&mut s, "object.group", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}}));
    let before = render(&s);
    // The image shows from 80 to 120 pt.
    let shown: Vec<bool> = [70, 85, 100, 115, 130].map(|x| before.pixel(x, 100) == [255, 0, 0, 255]).to_vec();
    assert_eq!(shown, [false, true, true, true, false]);
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
    let doc = &s.doc().unwrap().doc;
    let w = doc.node(doc.layers[0].id).and_then(|l| l.geometric_bounds()).unwrap().width();
    assert!((w - 40.0).abs() < 1e-6, "{w}");
}

/// A group's Transform effect runs after the own Offset Path of a symbol instance in it in Expand
/// Appearance as on the canvas: the 100 pt square offset to 120 pt and scaled by half is 60 pt wide.
/// The symbol keeps its art.
#[test]
fn a_groups_effects_after_its_symbol_instances_own_expand_as_the_canvas_draws_them() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "symbol.new", json!({"name": "Square"}));
    let symbol_art = |s: &Session| s.doc().unwrap().doc.symbols.iter().find(|symbol| symbol.name == "Square").unwrap().art.clone();
    let art = symbol_art(&s);
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}}));
    run(&mut s, "object.group", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}}));
    let before = render(&s);
    // The square shows from 70 to 130 pt.
    let shown: Vec<bool> = [66, 73, 100, 127, 134].map(|x| before.pixel(x, 100) == [255, 0, 0, 255]).to_vec();
    assert_eq!(shown, [false, true, true, true, false]);
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
    let doc = &s.doc().unwrap().doc;
    let w = doc.node(doc.layers[0].id).and_then(|l| l.geometric_bounds()).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "{w}");
    assert_eq!(symbol_art(&s), art, "the symbol keeps its art");
}

/// A group's Transform effect scales the 3D art of a member, depth included, in Expand Appearance as on
/// the canvas, and undo puts the member's 3D effect back.
#[test]
fn a_groups_effects_after_its_members_3d_effects_expand_as_the_canvas_draws_them() {
    let mut s = session();
    let square = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30}}));
    let solid = vectorcraft_render::effects::solid_art(&node(&s, NodeId(square))).and_then(|art| art.geometric_bounds()).unwrap();
    run(&mut s, "object.group", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}}));
    let before = render(&s);
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
    let doc = &s.doc().unwrap().doc;
    let drawn = doc.node(doc.layers[0].id).and_then(|l| l.geometric_bounds()).unwrap();
    // The narrow strokes that close the seams between the faces can add to the size.
    assert!((drawn.width() - solid.width() / 2.0).abs() < 1.0, "{drawn:?} from {solid:?}");
    assert!((drawn.height() - solid.height() / 2.0).abs() < 1.0, "{drawn:?} from {solid:?}");
    run(&mut s, "edit.undo", json!({}));
    let effects: Vec<String> = node(&s, NodeId(square)).appearance.effects.iter().map(|e| e.id.clone()).collect();
    assert_eq!(effects, ["threeD.extrude"]);
}

/// Expand Appearance of a symbol instance with a Transform effect keeps the rendered image of an extruded
/// member of a group in the symbol whose own Transform effect scales it.
#[test]
fn an_instances_expanded_art_keeps_the_rendered_3d_images_in_its_symbols_groups() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let params = json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": params}));
    run(&mut s, "object.group", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}}));
    run(&mut s, "symbol.new", json!({"name": "Solid"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 10}}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let (mut images, mut instances) = (0, 0);
    s.doc().unwrap().doc.walk(|n| {
        images += usize::from(matches!(n.kind, NodeKind::Image(_)));
        instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
    });
    assert_eq!((images, instances), (1, 0));
}

/// A group's Transform effect runs after the own Offset Path of a member with a linked opacity mask
/// in Expand Appearance as on the canvas. The mask covers part of the member, so the expanded art
/// has to keep it.
#[test]
fn a_groups_effects_after_its_masked_members_own_expand_as_the_canvas_draws_them() {
    let draw = |masked: bool| {
        let mut s = session();
        let square = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"color": "#000000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}}));
        if masked {
            let mask = run(&mut s, "shape.rectangle", json!({"x": 60, "y": 60, "width": 60, "height": 60}))["id"].as_u64().unwrap();
            run(&mut s, "paint.setFill", json!({"color": "#ffffff"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "transparency.makeOpacityMask", json!({"ids": [square, mask]}));
            assert!(node(&s, NodeId(square)).extras().mask.as_ref().is_some_and(|m| m.linked));
        }
        run(&mut s, "select.set", json!({"ids": [square]}));
        run(&mut s, "object.group", json!({}));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}}));
        s
    };
    let mut s = draw(true);
    let before = render(&s);
    assert_ne!(differing(&before, &render(&draw(false)), 64), 0, "the mask hides part of the square");
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    let diff = differing(&before, &after, 64);
    assert_eq!(diff, 0, "{diff} pixels differ");
    let doc = &s.doc().unwrap().doc;
    let w = doc.node(doc.layers[0].id).and_then(|l| l.geometric_bounds()).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

#[test]
fn a_placed_gradient_moved_by_a_warp_expands_as_the_canvas_draws_it() {
    // The object's own effect, and the fill's (the first appearance item).
    for (effect, params, item) in [
        ("warp.arc", json!({"bend": 40}), json!(null)),
        ("warp.bulge", json!({"bend": 40, "orientation": "vertical"}), json!(null)),
        ("warp.inflate", json!({"bend": 40}), json!(0)),
    ] {
        let mut s = session();
        let id = gradient_rect(&mut s, Rect::new(40.0, 70.0, 160.0, 130.0), white_black(), false);
        // Placed from a quarter of the way across to the right edge.
        run(&mut s, "paint.setGradientGeom", json!({"start": [70, 100], "end": [160, 100], "stroke": false}));
        let placed = s.doc().unwrap().doc.node(id).and_then(|n| match n.appearance.fill_paint() {
            vectorcraft_color::Paint::Gradient(g) => g.geom,
            _ => None,
        });
        assert!(placed.is_some(), "the fill's gradient is placed");
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0], "item": item}));
        let before = render(&s);
        // Fill alone: the gradient becomes strips inside the outline the warp makes.
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let after = render(&s);
        let diff = mean_diff(&before, &after);
        assert!(diff < 1.0, "{effect} {params} on item {item}: mean difference {diff}");
        // The ramp's midpoint, 115 pt before the warp, moves and scales with the warped bounds.
        let doc = &s.doc().unwrap().doc;
        let b = doc.node(doc.layers[0].id).and_then(|l| l.geometric_bounds()).unwrap();
        let want = b.x0 + (115.0 - 40.0) / 120.0 * b.width();
        assert!((want - 115.0).abs() > 2.0, "{effect} {params}: the warp moves the midpoint ({b:?})");
        let red = |x: usize| f64::from(after.pixels[(100 * 200 + x) * 4]);
        // White turns dark once on row 100, and gradually, so the crossing is the ramp's midpoint
        // and not an edge of the outline.
        let crossings: Vec<usize> =
            (b.x0.ceil() as usize + 3..b.x1.floor() as usize - 4).filter(|&x| red(x) >= 127.5 && red(x + 1) < 127.5).collect();
        assert_eq!(crossings.len(), 1, "{effect} {params}: white turns dark once on row 100: {crossings:?}");
        let x = crossings[0];
        assert!(red(x - 2) - red(x + 3) < 100.0, "{effect} {params}: the ramp, not an edge: {} to {}", red(x - 2), red(x + 3));
        let half = x as f64 + 0.5 + (red(x) - 127.5) / (red(x) - red(x + 1));
        assert!((half - want).abs() < 1.0, "{effect} {params} on item {item}: the midpoint is at {half}, want {want}");
    }
}

#[test]
fn eight_strips_match_the_gradient_samples() {
    let mut s = session();
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 120.0), white_black(), false);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.expand", json!({"steps": 8}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let g = selected(&s);
    let (clip, strips) = clip_parts(&g);
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }));
    assert_eq!(clip.geometric_bounds().unwrap(), Rect::new(20.0, 20.0, 180.0, 120.0));
    assert_eq!(strips.len(), 8);
    for (k, strip) in strips.iter().enumerate() {
        // Band k starts at its eighth of the width (and runs on under the next bands, so no
        // seams show) and shows the gradient at its middle.
        let b = strip.geometric_bounds().unwrap();
        assert!((b.x0 - (20.0 + 20.0 * k as f64)).abs() < 1e-9, "strip {k} starts at {}", b.x0);
        assert!((b.x1 - 180.0).abs() < 1e-9 && (b.y0 - 20.0).abs() < 1e-9 && (b.y1 - 120.0).abs() < 1e-9);
        let gray = 1.0 - (k as f32 + 0.5) / 8.0;
        let [r, g, bl] = fill_color(strip).to_rgb();
        assert!((r - gray).abs() < 1e-4 && (g - gray).abs() < 1e-4 && (bl - gray).abs() < 1e-4, "strip {k}: {r} {g} {bl} vs {gray}");
    }
    run(&mut s, "edit.undo", json!({}));
    assert!(matches!(selected(&s).appearance.fill_paint(), Paint::Gradient(_)));
}

#[test]
fn expanding_a_group_keeps_its_hidden_and_locked_members_hidden_and_locked() {
    // A hidden stroked square with a gradient fill, a locked square with a pattern fill and a
    // plain square, grouped.
    let mut s = session();
    let pat = pattern_rect(&mut s, Rect::new(20.0, 100.0, 80.0, 160.0), false);
    let grad = gradient_rect(&mut s, Rect::new(20.0, 20.0, 80.0, 80.0), white_black(), true);
    let plain = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 20, "width": 40, "height": 40}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [pat.0, grad.0, plain.0]}));
    run(&mut s, "object.group", json!({}));
    s.edit("t", |d, _| {
        d.node_mut(grad).unwrap().visible = false;
        d.node_mut(pat).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    run(&mut s, "object.expand", json!({}));
    let g = selected(&s);
    let ch = g.children().unwrap();
    assert_eq!(ch.len(), 3);
    assert!(!clip_parts(&ch[0]).1.is_empty() && ch[0].locked && ch[0].visible, "the pattern's tiles stay locked: {:?}", ch[0]);
    assert!(!ch[1].visible && !ch[1].locked, "the gradient square's art stays hidden: {:?}", ch[1]);
    assert!(ch[2].visible && !ch[2].locked);
    // Showing or unlocking the new art shows or unlocks all of it.
    for c in ch[..2].iter().flat_map(|c| c.children().unwrap().iter()) {
        c.walk(&mut |n| assert!(n.visible && !n.locked, "{n:?}"));
    }
}

#[test]
fn a_radial_gradient_becomes_concentric_ellipses() {
    let mut s = session();
    gradient_rect(&mut s, Rect::new(50.0, 50.0, 150.0, 150.0), json!({"kind": "radial"}), false);
    run(&mut s, "object.expand", json!({"steps": 4}));
    let g = selected(&s);
    let (_, rings) = clip_parts(&g);
    assert_eq!(rings.len(), 4);
    // Largest first, all centred on the gradient's centre; the largest reaches the box's corners.
    let reach = 50.0 * 2f64.sqrt();
    for (i, ring) in rings.iter().enumerate() {
        let b = ring.geometric_bounds().unwrap();
        assert!((b.center().x - 100.0).abs() < 1e-6 && (b.center().y - 100.0).abs() < 1e-6);
        let r = reach * (4 - i) as f64 / 4.0;
        assert!((b.width() / 2.0 - r).abs() < 1e-6 && (b.height() / 2.0 - r).abs() < 1e-6, "ring {i}: {b:?} vs radius {r}");
    }
    // The centre disc shows the gradient at the middle of the first band (white → black).
    let t = (reach / 8.0 / 50.0) as f32;
    let [r, ..] = fill_color(rings[3]).to_rgb();
    assert!((r - (1.0 - t)).abs() < 1e-4, "{r} vs {}", 1.0 - t);
    // Translucent stops: rings with holes instead of stacked discs.
    let mut s = session();
    let gr = json!({"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000", "opacity": 0.5}, {"offset": 1, "color": "#0000ff"}]});
    gradient_rect(&mut s, Rect::new(50.0, 50.0, 150.0, 150.0), gr, false);
    run(&mut s, "object.expand", json!({"steps": 4}));
    let g = selected(&s);
    let (_, rings) = clip_parts(&g);
    let subpaths = |n: &Node| n.path_data().unwrap().subpaths.len();
    assert_eq!(rings.iter().map(|r| subpaths(r)).collect::<Vec<_>>(), [2, 2, 2, 1]);
    let Some(vectorcraft_doc::AppearanceItem::Fill(f)) = rings[3].appearance.items.first() else { panic!() };
    assert!(f.opacity < 1.0 && f.opacity > 0.5, "the centre band is translucent: {}", f.opacity);
}

/// Three opaque stops sweeping once around the center.
fn conic_stops() -> Value {
    json!({"kind": "conic", "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 0.5, "color": "#ff00ff"}, {"offset": 1, "color": "#004080"}]})
}

#[test]
fn a_conic_gradient_becomes_wedges_or_a_mesh_that_paint_it() {
    // Objects: a wedge per step from the center, together painting what the canvas painted.
    let mut s = session();
    gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), conic_stops(), false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 180}));
    let g = selected(&s);
    let (_, wedges) = clip_parts(&g);
    assert_eq!(wedges.len(), 180);
    let first = wedges[0].path_data().unwrap().subpaths[0].anchors[0].p;
    assert!(first.distance(craft_geom::Point::new(100.0, 100.0)) < 1e-9, "wedges start at the center: {first:?}");
    let after = render(&s);
    assert!(differing(&before, &after, 48) < 200, "{}", differing(&before, &after, 48));
    assert!(mean_diff(&before, &after) < 2.0, "{}", mean_diff(&before, &after));
    // Translucent stops: each wedge is just its share of the turn, ending where the next starts,
    // so none doubles up (only the anti-aliased seams between them differ from the canvas).
    let mut s = session();
    let gr = json!({"kind": "conic", "stops": [{"offset": 0, "color": "#ff0000", "opacity": 0.5}, {"offset": 1, "color": "#0000ff"}]});
    gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gr, false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 36}));
    let g = selected(&s);
    let (_, wedges) = clip_parts(&g);
    let outline = |n: &Node| n.path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>();
    for pair in wedges.windows(2) {
        let (a, b) = (outline(pair[0]), outline(pair[1]));
        assert!(a.last().unwrap().distance(b[1]) < 1e-6, "{a:?} then {b:?}");
    }
    assert!(mean_diff(&before, &render(&s)) < 4.0, "{}", mean_diff(&before, &render(&s)));
    // Mesh: columns around the center.
    let mut s = session();
    gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), conic_stops(), false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"gradient": "mesh"}));
    let g = selected(&s);
    let (_, content) = clip_parts(&g);
    let NodeKind::Mesh(m) = &content[0].kind else { panic!("a mesh node: {:?}", content[0].kind) };
    assert!(m.is_valid());
    let after = render(&s);
    assert!(differing(&before, &after, 48) < 200, "{}", differing(&before, &after, 48));
    assert!(mean_diff(&before, &after) < 2.5, "{}", mean_diff(&before, &after));
}

/// A mirrored conic, and one whose extent ellipse is flat (as a file can hold it), expand as the
/// canvas draws them.
#[test]
fn a_mirrored_or_flat_conic_expands_as_the_canvas_draws_it() {
    for aspect in [-0.6, 0.0] {
        for how in [json!({"steps": 180}), json!({"gradient": "mesh"})] {
            let mut s = session();
            let id = gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), conic_stops(), false);
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let n = d.node_mut(id).unwrap();
            let Paint::Gradient(mut g) = n.appearance.fill_paint().clone() else { panic!("a gradient fill") };
            let (start, end) = (craft_geom::Point::new(90.0, 110.0), craft_geom::Point::new(130.0, 80.0));
            g.geom = Some(vectorcraft_color::GradientGeom { start, end, aspect, focal: None });
            n.appearance.set_fill(Paint::Gradient(g));
            let before = render(&s);
            run(&mut s, "object.expand", how.clone());
            let after = render(&s);
            assert!(differing(&before, &after, 48) < 200, "{aspect} {how}: {}", differing(&before, &after, 48));
            assert!(mean_diff(&before, &after) < 2.5, "{aspect} {how}: {}", mean_diff(&before, &after));
        }
    }
}

/// Three opaque stops running from the center out to the square.
fn diamond_stops() -> Value {
    json!({"kind": "diamond", "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 0.5, "color": "#ff00ff"}, {"offset": 1, "color": "#004080"}]})
}

#[test]
fn a_diamond_gradient_becomes_nested_squares_or_a_mesh_that_paint_it() {
    // Objects: nested squares about the center, largest first, together painting what the
    // canvas painted.
    let mut s = session();
    gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), diamond_stops(), false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 120}));
    let g = selected(&s);
    let (_, squares) = clip_parts(&g);
    assert_eq!(squares.len(), 120);
    let corners = |n: &Node| n.path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>();
    let (outer, inner) = (corners(squares[0]), corners(squares[119]));
    assert_eq!((outer.len(), inner.len()), (4, 4));
    let reach = |pts: &[craft_geom::Point]| pts.iter().map(|p| p.distance(craft_geom::Point::new(100.0, 100.0))).fold(0.0, f64::max);
    assert!(reach(&outer) > reach(&inner) * 100.0, "largest first: {outer:?} then {inner:?}");
    let after = render(&s);
    assert!(differing(&before, &after, 48) < 200, "{}", differing(&before, &after, 48));
    assert!(mean_diff(&before, &after) < 2.0, "{}", mean_diff(&before, &after));
    // Translucent stops: each square is a ring with the next one cut out, so none doubles up.
    let mut s = session();
    let gr = json!({"kind": "diamond", "stops": [{"offset": 0, "color": "#ff0000", "opacity": 0.5}, {"offset": 1, "color": "#0000ff"}]});
    gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gr, false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 60}));
    let g = selected(&s);
    let (_, squares) = clip_parts(&g);
    assert!(squares[..59].iter().all(|n| n.path_data().unwrap().subpaths.len() == 2), "rings");
    assert!(mean_diff(&before, &render(&s)) < 4.0, "{}", mean_diff(&before, &render(&s)));
    // Mesh: rings of patches about the center.
    let mut s = session();
    gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), diamond_stops(), false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"gradient": "mesh"}));
    let g = selected(&s);
    let (_, content) = clip_parts(&g);
    let NodeKind::Mesh(m) = &content[0].kind else { panic!("a mesh node: {:?}", content[0].kind) };
    assert!(m.is_valid());
    let after = render(&s);
    assert!(differing(&before, &after, 48) < 200, "{}", differing(&before, &after, 48));
    assert!(mean_diff(&before, &after) < 2.5, "{}", mean_diff(&before, &after));
}

/// A turned, squashed diamond, and one whose square is flat (as a file can hold it), expand as
/// the canvas draws them.
#[test]
fn a_turned_or_flat_diamond_expands_as_the_canvas_draws_it() {
    for aspect in [0.6, 0.0] {
        for how in [json!({"steps": 120}), json!({"gradient": "mesh"})] {
            let mut s = session();
            let id = gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), diamond_stops(), false);
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let n = d.node_mut(id).unwrap();
            let Paint::Gradient(mut g) = n.appearance.fill_paint().clone() else { panic!("a gradient fill") };
            let (start, end) = (craft_geom::Point::new(90.0, 110.0), craft_geom::Point::new(130.0, 80.0));
            g.geom = Some(vectorcraft_color::GradientGeom { start, end, aspect, focal: None });
            n.appearance.set_fill(Paint::Gradient(g));
            let before = render(&s);
            run(&mut s, "object.expand", how.clone());
            let after = render(&s);
            assert!(differing(&before, &after, 48) < 200, "{aspect} {how}: {}", differing(&before, &after, 48));
            assert!(mean_diff(&before, &after) < 2.5, "{aspect} {how}: {}", mean_diff(&before, &after));
        }
    }
}

/// A pattern fill whose tiles would hold more than 10,000,000 objects and points stays a pattern fill,
/// however few objects the tiles are, and Expand reports why.
#[test]
fn a_pattern_fill_with_too_many_points_in_its_tiles_stays() {
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(0.0, 0.0, 220.0, 200.0), false);
    let points: Vec<_> = (0..99_999).map(|i| craft_geom::Point::new(f64::from(i) / 1e4, 5.0)).collect();
    let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = Node::path(NodeId(1), line, vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.patterns.iter_mut().find(|p| p.name == "Dots").unwrap().art = vec![std::sync::Arc::new(art)];
    let undo = s.doc().unwrap().history.undo.len();
    let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
    assert_eq!(error.to_string(), crate::cmd::expand::TILES_OVER_LIMIT);
    assert!(matches!(node(&s, id).appearance.fill_paint(), Paint::Pattern { .. }));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A gradient that repeats or reflects expands, into objects or a mesh, as the canvas paints it:
/// its stops repeated across the box, for each kind.
#[test]
fn a_spread_gradient_expands_as_the_canvas_paints_it() {
    for kind in ["linear", "radial", "conic", "diamond"] {
        for spread in ["repeat", "reflect"] {
            for to in [json!({"steps": 240}), json!({"gradient": "mesh"})] {
                let mut s = session();
                let gr = json!({"kind": kind, "spread": spread, "repeats": 3, "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]});
                gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gr, false);
                let before = render(&s);
                run(&mut s, "object.expand", to.clone());
                let after = render(&s);
                // Where Repeat starts the stops again, the hard edge may land a pixel off.
                assert!(mean_diff(&before, &after) < 4.0, "{kind} {spread} {to}: {}", mean_diff(&before, &after));
            }
        }
    }
}

/// A gradient that repeats or reflects expands into the same whole number of objects in each run,
/// so each run starts on an object's edge: a sharp step in the middle of each of 7 runs, expanded
/// into about 15 objects (2 a run), lands where the canvas paints it.
#[test]
fn a_spread_gradient_expands_into_whole_bands_for_each_run() {
    let stops = json!([
        {"offset": 0, "color": "#ffff00"}, {"offset": 0.5, "color": "#ffff00"},
        {"offset": 0.5, "color": "#004080"}, {"offset": 1, "color": "#004080"}
    ]);
    for kind in ["linear", "conic"] {
        for spread in ["repeat", "reflect"] {
            let mut s = session();
            // A conic gradient turns about the box's center.
            let start = if kind == "conic" { [100, 100] } else { [30, 100] };
            let gr = json!({"kind": kind, "spread": spread, "repeats": 7, "start": start, "end": [170, 100], "stops": stops});
            gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gr, false);
            let before = render(&s);
            run(&mut s, "object.expand", json!({"steps": 15}));
            let after = render(&s);
            assert!(mean_diff(&before, &after) < 2.0, "{kind} {spread}: {}", mean_diff(&before, &after));
        }
    }
}

/// Outline Stroke with `onArt` paints the area of a gradient stroke as a gradient fill, which
/// `object.expand.info` reports and Expand with only Fill on expands. Without `onArt` the outline takes
/// the solid fill of the object, and neither has a gradient.
#[test]
fn expand_info_reports_the_gradient_of_a_stroke_outlined_on_the_art() {
    for on_art in [true, false] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 100, "height": 100}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"gradient": white_black()}));
        run(&mut s, "stroke.set", json!({"weight": 10}));
        run(&mut s, "effect.apply", json!({"effect": "path.outlineStroke", "item": null, "params": {"onArt": on_art}}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["fill"], &info["gradient"]), (&json!(on_art), &json!(on_art)), "onArt {on_art}");
        let only_fill = s.execute("object.expand", &json!({"object": false, "stroke": false}));
        assert_eq!(only_fill.is_ok(), on_art, "onArt {on_art}: {only_fill:?}");
    }
}

/// The stroke of a line without length has no area under a butt cap, so Outline Stroke with `onArt`
/// makes a piece without an outline of it. `object.expand.info` reports no gradient for that piece, and
/// Expand has nothing to expand.
#[test]
fn expand_info_leaves_out_the_gradient_of_a_piece_without_an_outline() {
    let mut s = session();
    let id = NodeId(run(&mut s, "path.create", json!({"d": "M50 50 L90 50"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"gradient": white_black()}));
    run(&mut s, "stroke.set", json!({"weight": 10, "cap": "butt"}));
    run(&mut s, "effect.apply", json!({"effect": "path.outlineStroke", "item": null, "params": {"onArt": true}}));
    let reported = |s: &mut Session| {
        let info = run(s, "object.expand.info", json!({}));
        [info["fill"].clone(), info["gradient"].clone()]
    };
    assert_eq!(reported(&mut s), [json!(true), json!(true)], "the line with a length");
    s.edit("Set up", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind {
            let at = craft_geom::Point::new(50.0, 50.0);
            *path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[at, at], false));
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(reported(&mut s), [json!(false), json!(false)], "the line without length");
    let only_fill = s.execute("object.expand", &json!({"object": false, "stroke": false}));
    assert!(only_fill.is_err(), "{only_fill:?}");
}

/// A gradient that repeats across a box in more runs than are written (700 runs of 0.2 pt) is not
/// expanded into its first runs and a flat last color: the fill stays a gradient, and the rest of
/// the object (its stroke) still expands. `object.expand.info` reports no gradient or fill to
/// expand, and Expand with only Fill on reports nothing to expand; the same gradient in 70 runs
/// (10 repeats) reports both.
#[test]
fn a_spread_gradient_with_more_runs_than_written_stays_a_gradient() {
    let gradient = |repeats: u32| {
        json!({"kind": "linear", "spread": "repeat", "repeats": repeats, "start": [30, 100], "end": [50, 100],
            "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]})
    };
    for (repeats, expands) in [(10, true), (100, false)] {
        let mut s = session();
        gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gradient(repeats), true);
        let info = s.execute("object.expand.info", &json!({})).unwrap();
        assert_eq!(
            (info["gradient"].clone(), info["fill"].clone(), info["stroke"].clone()),
            (json!(expands), json!(expands), json!(true)),
            "{repeats}"
        );
        let only_fill = s.execute("object.expand", &json!({"object": false, "stroke": false}));
        assert_eq!(only_fill.is_ok(), expands, "{repeats}: {only_fill:?}");
    }
    for to in [json!({"steps": 240}), json!({"gradient": "mesh"})] {
        let mut s = session();
        gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gradient(100), true);
        let before = render(&s);
        run(&mut s, "object.expand", to.clone());
        let after = render(&s);
        assert!(mean_diff(&before, &after) < 2.0, "{to}: {}", mean_diff(&before, &after));
        let mut gradients = 0;
        s.doc().unwrap().doc.walk(|n| gradients += usize::from(matches!(n.appearance.fill_paint(), Paint::Gradient(_))));
        assert_eq!(gradients, 1, "{to}");
    }
}

/// The runs of a gradient expand along the curve of its Smooth midpoints between two swatches even
/// when they hold more of them (300) than one gradient draws Smooth, side by side or around a turn.
/// Mixed Straight, they would be about 23 levels lighter.
#[test]
fn many_runs_between_two_swatches_expand_along_the_curve() {
    let stops: Vec<Value> = (0..6)
        .map(|i| json!({"offset": f64::from((i + 1) / 2) / 3.0, "swatch": if i % 2 == 0 { "Dark" } else { "Light" }, "midpoint": 0.8}))
        .collect();
    let level = |s: &Session| {
        let r = render(s);
        // Every fourth byte from the first is a pixel's red; rows 40 to 160, columns 30 to 170.
        let reds: Vec<f64> =
            (40..160).flat_map(|y| (30..170).map(move |x| (y * 200 + x) * 4)).filter_map(|i| r.pixels.get(i).copied()).map(f64::from).collect();
        reds.iter().sum::<f64>() / reds.len() as f64
    };
    for kind in ["linear", "conic"] {
        let mut s = session();
        for (name, color) in [("Dark", "#000000"), ("Light", "#e0e0e0")] {
            run(&mut s, "swatch.new", json!({"name": name, "color": color, "global": true}));
        }
        let gradient = json!({"kind": kind, "spread": "repeat", "repeats": 100, "midpoints": "smooth", "stops": stops});
        gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gradient, false);
        let before = level(&s);
        run(&mut s, "object.expand", json!({"gradient": "mesh"}));
        let after = level(&s);
        assert!((before - after).abs() < 8.0, "{kind}: {before} became {after}");
    }
}

/// Selected type "Hi" at 48 pt, its characters filled with a gradient that repeats 100 times along
/// a vector `len` pt long.
fn spread_gradient_type(s: &mut Session, len: f64) -> u64 {
    let t = run(s, "text.create", json!({"x": 50, "y": 100, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [t]}));
    run(
        s,
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "spread": "repeat", "repeats": 100, "start": [50, 100], "end": [50.0 + len, 100],
            "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]}}),
    );
    t
}

/// How many objects in the document have a gradient fill, and how many are type.
fn gradients_and_type(s: &Session) -> (usize, usize) {
    let (mut gradients, mut texts) = (0, 0);
    s.doc().unwrap().doc.walk(|n| {
        gradients += usize::from(matches!(n.appearance.fill_paint(), Paint::Gradient(_)));
        texts += usize::from(matches!(n.kind, NodeKind::Text(_)));
    });
    (gradients, texts)
}

/// Type is outlined before its fills expand, and each glyph's gradient fits that glyph's own box:
/// `object.expand.info` reports a gradient (and a fill) only when a glyph's box needs no more runs
/// than are written, so Expand turns it into art. Both Expand Gradient To options leave the
/// glyphs whose gradient needs more runs with their gradient, and Object still outlines the type.
/// The query leaves the document and its history as they are.
#[test]
fn type_whose_gradient_needs_more_runs_than_written_reports_no_gradient() {
    // 0.2 pt runs (100 repeats over 20 pt) across glyphs about 30 pt wide: under the limit.
    // 0.02 pt runs (over 2 pt): far over it.
    for (len, expands) in [(20.0, true), (2.0, false)] {
        let mut s = session();
        spread_gradient_type(&mut s, len);
        let before = (s.doc().unwrap().revision, s.doc().unwrap().history.undo.len(), s.doc().unwrap().doc.layers.clone());
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((info["gradient"].clone(), info["fill"].clone(), info["object"].clone()), (json!(expands), json!(expands), json!(true)), "{len}");
        assert!(
            before == (s.doc().unwrap().revision, s.doc().unwrap().history.undo.len(), s.doc().unwrap().doc.layers.clone()),
            "{len}: the query changed the document"
        );
        for to in [json!({}), json!({"gradient": "mesh"})] {
            let mut s = session();
            spread_gradient_type(&mut s, len);
            run(&mut s, "object.expand", to.clone());
            let (gradients, texts) = gradients_and_type(&s);
            assert_eq!(texts, 0, "{len} {to}: outlined");
            assert_eq!(gradients == 0, expands, "{len} {to}: {gradients} gradient fills left");
        }
    }
}

/// One glyph whose box needs more runs than are written does not hide another that Expand turns
/// into art: the 200 pt "H" keeps its gradient, the 48 pt "i" expands, and the query reports it.
#[test]
fn type_reports_a_gradient_when_any_glyph_expands() {
    let mut s = session();
    let t = spread_gradient_type(&mut s, 20.0);
    run(&mut s, "text.setRangeStyle", json!({"id": t, "start": 0, "end": 1, "size": 200}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((info["gradient"].clone(), info["fill"].clone()), (json!(true), json!(true)));
    run(&mut s, "object.expand", json!({}));
    assert_eq!(gradients_and_type(&s), (1, 0), "the large glyph keeps its gradient");
}

/// Type scaled unevenly outlines its characters' stroke as a filled path, so a gradient on that
/// stroke becomes a gradient fill: the query reports it, and Expand turns it into art.
#[test]
fn type_reports_a_stroke_gradient_its_uneven_scale_turns_into_a_fill() {
    let mut s = session();
    let t = run(&mut s, "text.create", json!({"x": 50, "y": 100, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(
        &mut s,
        "paint.setStroke",
        json!({"gradient": {"kind": "linear", "spread": "repeat", "repeats": 100, "start": [50, 100], "end": [70, 100],
            "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]}}),
    );
    run(&mut s, "stroke.set", json!({"weight": 4}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!(info["gradient"], json!(false), "a live stroke's gradient is not a fill");
    run(&mut s, "object.scale", json!({"ids": [t], "sx": 300, "sy": 100}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((info["gradient"].clone(), info["fill"].clone()), (json!(true), json!(true)));
    run(&mut s, "object.expand", json!({}));
    assert_eq!(gradients_and_type(&s), (0, 0), "the filled strokes' gradients became art");
}

/// The same rule for type in the art of a symbol instance that Object expands. The symbol's art
/// is the type scaled down (its "i" about 2.5 pt wide), so its glyphs need more runs than are
/// written with 0.002 pt runs (over a 0.2 pt vector).
#[test]
fn type_in_symbol_art_reports_a_gradient_only_when_it_expands() {
    for (len, expands) in [(20.0, true), (0.2, false)] {
        let mut s = session();
        spread_gradient_type(&mut s, len);
        let inst = run(&mut s, "symbol.new", json!({"name": "Hi"}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [inst]}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!(info["gradient"], json!(expands), "{len}");
        assert_eq!((info["symbolArt"]["gradient"].clone(), info["symbolArt"]["fill"].clone()), (json!(expands), json!(expands)), "{len}: {info}");
    }
}

/// Selected type "Hi" at 64 pt whose characters have no paint, with fills and strokes of its own:
/// each of `items` is an `appearance.setItem` edit of a new object-level stroke when it has a
/// `weight`, else of a new object-level fill; the first `below` of them paint below the characters.
fn type_with_own_paint(s: &mut Session, items: &[Value], below: usize) -> NodeId {
    let t = run(s, "text.create", json!({"x": 25, "y": 110, "text": "Hi", "size": 64}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [t]}));
    run(s, "paint.setFill", json!({"none": true}));
    run(s, "paint.setStroke", json!({"none": true}));
    for (i, item) in items.iter().enumerate() {
        let add = if item.get("weight").is_some() { "appearance.addStroke" } else { "appearance.addFill" };
        run(s, add, json!({"target": "object"}));
        let mut p = item.clone();
        p["index"] = json!(i);
        run(s, "appearance.setItem", p);
    }
    run(s, "appearance.moveItem", json!({"from": "contents", "to": below}));
    NodeId(t)
}

fn blue_stroke() -> Value {
    json!({"color": "#0000ff", "weight": 5})
}

fn red_blue() -> Value {
    json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})
}

/// Create Outlines draws what the type drew: a gradient fill of the type object's own, below its
/// characters, keeps one gradient across both glyphs over the layout's box, and its stroke stays
/// over them.
#[test]
fn create_outlines_draws_the_type_objects_own_paint() {
    let mut s = session();
    type_with_own_paint(&mut s, &[red_blue(), blue_stroke()], 1);
    let before = render(&s);
    run(&mut s, "type.createOutlines", json!({}));
    let after = render(&s);
    let n = differing(&before, &after, 24);
    assert!(n < 40, "{n} pixels differ");
    assert!(differing(&before, &render(&session()), 24) > 1000, "the type paints something");
}

/// Create Outlines draws what the type drew with effects of its own: a drop shadow of the whole
/// type and a Transform effect that scales and turns it, over fills and strokes of the object's
/// own around its Characters row.
#[test]
fn create_outlines_draws_the_type_objects_own_effects() {
    let mut s = session();
    type_with_own_paint(&mut s, &[red_blue(), blue_stroke()], 1);
    let plain = render(&s);
    let shadow = json!({"x": 6, "y": 6, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "item": null}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 80, "scaleV": 80, "rotate": 10}, "item": null}));
    let before = render(&s);
    assert!(differing(&plain, &before, 24) > 500, "the effects change what the type draws");
    run(&mut s, "type.createOutlines", json!({}));
    let after = render(&s);
    let n = differing(&before, &after, 24);
    assert!(n < 40, "{n} pixels differ");
}

/// A Warp effect of the type object's own bends one gradient across the whole type on the canvas,
/// and the group Create Outlines makes keeps it across the whole outline rather than one per
/// glyph, so the outlines draw what the type drew.
#[test]
fn create_outlines_keeps_a_warped_character_gradient_across_the_type() {
    let mut s = session();
    let t = run(&mut s, "text.create", json!({"x": 20, "y": 110, "text": "HIH", "size": 60}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let down = json!({"kind": "linear", "angle": 90, "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    run(&mut s, "paint.setFill", json!({"gradient": down}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "effect.apply", json!({"effect": "warp.arc", "params": {"bend": 50}, "item": null}));
    let before = render(&s);
    run(&mut s, "type.createOutlines", json!({}));
    let after = render(&s);
    let n = differing(&before, &after, 24);
    assert!(n < 40, "{n} pixels differ");
}

/// Selected type "HIH" at 40 pt with ruby, underlined and struck through, its characters filled
/// with `fill` (a `paint.setFill` param) and stroked 2 pt wide, then scaled to 150% and rotated 20
/// degrees (the stroke keeps its 2 pt, which is 4/3 pt in text space).
fn transformed_gradient_type(s: &mut Session, fill: Value) -> NodeId {
    let t = run(s, "text.create", json!({"x": 30, "y": 110, "text": "HIH", "size": 40}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [t]}));
    run(s, "type.ruby", json!({"text": "ab"}));
    run(s, "text.setFormat", json!({"ids": [t], "underline": true, "strikethrough": true}));
    run(s, "paint.setFill", fill);
    run(s, "paint.setStroke", json!({"color": "#008000"}));
    run(s, "stroke.set", json!({"weight": 2}));
    run(s, "object.scale", json!({"ids": [t], "sx": 150, "sy": 150}));
    run(s, "object.rotate", json!({"ids": [t], "angle": 20}));
    NodeId(t)
}

/// Create Outlines draws what the type drew: a gradient on the characters that has no vector of
/// its own keeps one gradient across every glyph, ruby glyph and bar, fitted to the layout's box,
/// and one with a vector keeps it where it was, both with the type's scale and rotation. The
/// characters' stroke keeps the weight it was drawn at.
#[test]
fn create_outlines_keeps_a_character_gradient_across_the_type() {
    let placed = json!({"gradient": {"kind": "linear", "start": [40, 100], "end": [110, 100],
        "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}});
    for fill in [red_blue(), placed] {
        let mut s = session();
        let t = transformed_gradient_type(&mut s, fill.clone());
        let NodeKind::Text(text) = &node(&s, t).kind else { panic!("not type") };
        assert!(!text.ruby.is_empty() && text.runs.iter().all(|r| r.style.underline && r.style.strikethrough), "{fill}");
        // The characters' stroke is kept in text space and drawn scaled by the type's transform.
        let weight = text.runs[0].style.stroke_layer().width;
        let drawn = weight * vectorcraft_doc::Scaling::factor(text.xf).unwrap_or(1.0);
        assert!((drawn - weight).abs() > 0.1, "the type's transform scales: {weight} {drawn}");
        let before = render(&s);
        let g = run(&mut s, "type.createOutlines", json!({}))["ids"][0].as_u64().unwrap();
        let after = render(&s);
        let n = differing(&before, &after, 24);
        assert!(n < 60, "{fill}: {n} pixels differ");
        assert!(differing(&before, &render(&session()), 24) > 1000, "the type paints something");
        // Every glyph, ruby glyph and bar takes the same gradient, placed, and the stroke at the
        // weight it was drawn at.
        let mut gradients = vec![];
        let mut widths = vec![];
        node(&s, NodeId(g)).walk(&mut |c: &Node| {
            if let Paint::Gradient(gr) = c.appearance.fill_paint() {
                gradients.push(gr.clone());
            }
            widths.extend(c.appearance.stroke().map(|st| st.width));
        });
        assert!(gradients.len() >= 6, "{fill}: three glyphs, ruby and two bars: {}", gradients.len());
        assert!(gradients.iter().all(|gr| gr.is_placed() && *gr == gradients[0]), "{fill}: {gradients:?}");
        assert!(widths.len() == gradients.len() && widths.iter().all(|w| (w - drawn).abs() < 1e-9), "{fill}: {drawn} {widths:?}");
    }
}

/// Expand outlines the type before its fills expand, so a gradient on its characters that has no
/// vector of its own expands across the whole type, as the canvas draws it, and the query reports
/// it.
#[test]
fn expand_keeps_a_character_gradient_across_the_type() {
    let mut s = session();
    transformed_gradient_type(&mut s, red_blue());
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((info["gradient"].clone(), info["fill"].clone(), info["object"].clone()), (json!(true), json!(true), json!(true)), "{info}");
    let before = render(&s);
    run(&mut s, "object.expand", json!({}));
    let after = render(&s);
    assert_eq!(gradients_and_type(&s), (0, 0), "outlined and expanded");
    let d = mean_diff(&before, &after);
    assert!(d < 0.5, "{d}");
}

/// `object.expand.info` reports the type object's own stroke, pattern fill and gradient fill, which
/// Object turns into paths of its whole outline: a gradient only when that outline's box needs no
/// more runs than are written.
#[test]
fn type_objects_own_stroke_pattern_and_gradient_are_reported() {
    let mut s = session();
    type_with_own_paint(&mut s, &[blue_stroke()], 0);
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((info["object"].clone(), info["stroke"].clone(), info["fill"].clone()), (json!(true), json!(true), json!(false)), "{info}");

    let mut s = session();
    pattern_rect(&mut s, Rect::new(150.0, 150.0, 190.0, 190.0), false);
    let t = type_with_own_paint(&mut s, &[json!({"swatch": "Dots"})], 0);
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((info["fill"].clone(), info["gradient"].clone(), info["stroke"].clone()), (json!(true), json!(false), json!(false)), "{info}");

    // 0.4 pt runs across about 80 pt: under the limit; 0.02 pt runs: far over it.
    for (len, expands) in [(40.0, true), (2.0, false)] {
        let mut s = session();
        let gradient = json!({"gradient": {"kind": "linear", "spread": "repeat", "repeats": 100, "start": [25, 100], "end": [25.0 + len, 100],
            "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]}});
        type_with_own_paint(&mut s, &[gradient], 0);
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((info["gradient"].clone(), info["fill"].clone()), (json!(expands), json!(expands)), "{len}: {info}");
        run(&mut s, "object.expand", json!({}));
        let (gradients, texts) = gradients_and_type(&s);
        assert_eq!(texts, 0, "{len}: outlined");
        assert_eq!(gradients == 0, expands, "{len}: {gradients} gradient fills left");
    }
}

/// Type with only spaces has no outline for its own stroke or pattern fill to go on, so
/// `object.expand.info` reports neither.
#[test]
fn type_without_an_outline_reports_no_own_stroke_or_fill() {
    let mut s = session();
    pattern_rect(&mut s, Rect::new(150.0, 150.0, 190.0, 190.0), false);
    let t = run(&mut s, "text.create", json!({"x": 25, "y": 110, "text": "   ", "size": 64}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    for (i, item) in [json!({"swatch": "Dots"}), blue_stroke()].into_iter().enumerate() {
        let add = if item.get("weight").is_some() { "appearance.addStroke" } else { "appearance.addFill" };
        run(&mut s, add, json!({"target": "object"}));
        let mut p = item;
        p["index"] = json!(i);
        run(&mut s, "appearance.setItem", p);
    }
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!(
        (info["object"].clone(), info["stroke"].clone(), info["fill"].clone(), info["gradient"].clone()),
        (json!(true), json!(false), json!(false), json!(false)),
        "{info}"
    );
}

/// How many objects in the document have a visible stroke with paint and weight.
fn painted_strokes(s: &Session) -> usize {
    let mut n = 0;
    s.doc().unwrap().doc.walk(|c| {
        n += usize::from(
            c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() && st.width > 0.0)),
        );
    });
    n
}

/// A visible stroke under a topmost stroke with no paint still has something for Stroke to
/// outline, on type's own appearance and on a path: `object.expand.info` reports it, and Expand
/// outlines it.
#[test]
fn a_stroke_under_an_unpainted_stroke_is_reported_and_outlined() {
    let mut s = session();
    type_with_own_paint(&mut s, &[blue_stroke(), json!({"none": true, "weight": 1})], 0);
    let mut r = session();
    run(&mut r, "shape.rectangle", json!({"x": 40, "y": 40, "width": 100, "height": 80}));
    run(&mut r, "paint.setStroke", json!({"color": "#0000ff"}));
    run(&mut r, "stroke.set", json!({"weight": 4}));
    run(&mut r, "appearance.addStroke", json!({"target": "object"}));
    let top = node(&r, selected(&r).id).appearance.items.len() - 1;
    run(&mut r, "appearance.setItem", json!({"index": top, "none": true}));
    for (what, s) in [("type", &mut s), ("path", &mut r)] {
        let info = run(s, "object.expand.info", json!({}));
        assert_eq!(info["stroke"], json!(true), "{what}: {info}");
        run(s, "object.expand", json!({}));
        assert_eq!(painted_strokes(s), 0, "{what}: the stroke is outlined");
    }
}

/// Expand keeps the type object's own stroke and gradient fill through Object: Stroke outlines the
/// stroke and Fill expands the gradient, and with those options off they stay live on the path of
/// the whole outline. The picture stays the same either way.
#[test]
fn expand_keeps_the_type_objects_own_paint() {
    for (opts, live) in [(json!({}), false), (json!({"fill": false, "stroke": false}), true)] {
        let mut s = session();
        type_with_own_paint(&mut s, &[red_blue(), blue_stroke()], 1);
        let before = render(&s);
        run(&mut s, "object.expand", opts.clone());
        let after = render(&s);
        assert!(mean_diff(&before, &after) < 2.0, "{opts}: {}", mean_diff(&before, &after));
        let (gradients, texts) = gradients_and_type(&s);
        assert_eq!(texts, 0, "{opts}: outlined");
        assert_eq!(gradients == 1, live, "{opts}: {gradients} gradient fills");
        let mut strokes = 0;
        s.doc().unwrap().doc.walk(|n| strokes += usize::from(!n.appearance.stroke_paint().is_none()));
        assert_eq!(strokes == 1, live, "{opts}: {strokes} strokes");
    }
}

#[test]
fn the_mesh_option_makes_a_mesh_that_paints_the_gradient() {
    for gradient in [
        json!({"kind": "linear", "angle": 30, "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 0.4, "color": "#00ff00", "midpoint": 0.3}, {"offset": 1, "color": "#0000ff"}]}),
        json!({"kind": "radial", "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 0.5, "color": "#ff00ff"}, {"offset": 1, "color": "#004080"}]}),
        // Smooth: columns along the curve through the midpoint.
        json!({"kind": "linear", "midpoints": "smooth", "stops": [{"offset": 0, "color": "#000000", "midpoint": 0.8}, {"offset": 1, "color": "#ffffff"}]}),
        // Perceptual: the mesh follows the OKLab curve between the stops, not a straight RGB mix.
        json!({"kind": "linear", "method": "perceptual", "stops": [{"offset": 0, "color": "#2050f0"}, {"offset": 1, "color": "#f5d020"}]}),
    ] {
        let mut s = session();
        gradient_rect(&mut s, Rect::new(30.0, 40.0, 170.0, 160.0), gradient.clone(), false);
        let before = render(&s);
        run(&mut s, "object.expand", json!({"gradient": "mesh"}));
        let g = selected(&s);
        let (_, content) = clip_parts(&g);
        assert_eq!(content.len(), 1);
        let NodeKind::Mesh(m) = &content[0].kind else { panic!("a mesh node: {:?}", content[0].kind) };
        assert!(m.is_valid());
        // The mesh is drawn as small flat pieces, so it is close but not identical.
        let after = render(&s);
        assert_eq!(differing(&before, &after, 48), 0, "{gradient}");
        assert!(mean_diff(&before, &after) < 2.5, "{gradient}: {}", mean_diff(&before, &after));
    }
}

#[test]
fn a_hard_stop_keeps_its_edge_in_the_mesh() {
    let mut s = session();
    let gr = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#0000ff"}]});
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), gr, false);
    run(&mut s, "object.expand", json!({"gradient": "mesh"}));
    let g = selected(&s);
    let (_, content) = clip_parts(&g);
    let NodeKind::Mesh(m) = &content[0].kind else { panic!() };
    // Columns at 0, 0.5 (red), 0.5 (blue), 1: the middle patch has no width.
    assert_eq!(m.cols, 3);
    let (a, b) = (&m.points[m.idx(0, 1)], &m.points[m.idx(0, 2)]);
    assert!(a.p.distance(b.p) < 1e-9);
    assert_eq!((a.color.to_hex(), b.color.to_hex()), ("#ff0000".into(), "#0000ff".into()));
}

#[test]
fn a_freeform_gradient_expands_to_a_mesh_shaped_like_the_object() {
    let mut s = session();
    let gr = json!({"kind": "freeform", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]});
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), gr, false);
    let before = render(&s);
    // Even with Specify … Objects.
    run(&mut s, "object.expand", json!({"gradient": "objects"}));
    let n = selected(&s);
    let NodeKind::Mesh(m) = &n.kind else { panic!("a mesh: {:?}", n.kind) };
    assert!(m.rows > 1 && m.cols > 1);
    let b = m.outline().bounds().unwrap();
    assert!((b.x0 - 20.0).abs() < 1e-6 && (b.y0 - 20.0).abs() < 1e-6 && (b.x1 - 180.0).abs() < 1e-6 && (b.y1 - 180.0).abs() < 1e-6, "{b:?}");
    let after = render(&s);
    assert!(mean_diff(&before, &after) < 2.5, "{}", mean_diff(&before, &after));
}

/// The tiles of an overprinting pattern fill overprint in a group that is not isolated, since an
/// isolated group knocks out. Tiles with art that blends, and those of another fill, stay as they are
/// in an isolated group.
#[test]
fn the_tiles_of_an_overprinting_pattern_fill_overprint() {
    for (overprint, blends) in [(true, false), (true, true), (false, false)] {
        let marked = overprint && !blends;
        let mut s = session();
        let id = pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), false);
        run(&mut s, "attributes.set", json!({"ids": [id.0], "overprintFill": overprint}));
        if blends {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let dots = d.patterns.iter_mut().find(|p| p.name == "Dots").unwrap();
            std::sync::Arc::make_mut(&mut dots.art[0]).blend = BlendMode::Multiply;
        }
        run(&mut s, "object.expand", json!({"stroke": false}));
        let g = selected(&s);
        let (clip, tiles) = clip_parts(&g);
        let painted: Vec<bool> = tiles.iter().filter_map(|t| t.appearance.fill()).map(|f| f.overprint).collect();
        assert!(!painted.is_empty() && painted.iter().all(|o| *o == marked), "overprint {overprint}, blends {blends}: {painted:?}");
        // A clipping path keeps a fill and a stroke row of None.
        let clip_paints = clip.appearance.items.iter().filter(|i| !i.paint().is_none()).count();
        assert_eq!(clip_paints, 0, "the clipping path paints nothing");
        assert_eq!(g.isolate, !marked, "overprint {overprint}, blends {blends}");
    }
}

/// A pattern fill overprints as one: the colors of its tiles don't mix with each other in the
/// expanded art, in every tile alike. The tile is 20 points wide and high.
#[test]
fn the_colors_of_overprinting_tiles_do_not_mix() {
    let cyan = [1.0, 0.0, 0.0, 0.0];
    let yellow = [0.0, 0.0, 1.0, 0.0];
    let blue = [1.0, 0.5, 0.0, 0.0];
    let apart = vec![
        (Rect::new(2.0, 2.0, 12.0, 12.0), cyan, true),
        // Yellow over cyan would print green; a blue with all of the cyan in it looks the same.
        (Rect::new(4.0, 4.0, 6.0, 6.0), yellow, false),
        (Rect::new(8.0, 4.0, 10.0, 6.0), blue, true),
        (Rect::new(14.0, 14.0, 18.0, 18.0), yellow, true),
    ];
    // The cyan of a tile lies over the yellow of the next one.
    let across = vec![(Rect::new(0.0, 2.0, 8.0, 8.0), yellow, false), (Rect::new(10.0, 2.0, 28.0, 8.0), cyan, false)];
    let one_color = vec![(Rect::new(10.0, 2.0, 28.0, 8.0), cyan, true)];
    for art in [apart, across, one_color] {
        let mut s = session();
        let id = pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), false);
        run(&mut s, "attributes.set", json!({"ids": [id.0], "overprintFill": true}));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let dots = d.patterns.iter_mut().find(|p| p.name == "Dots").unwrap();
        let origin = dots.tile.origin().to_vec2();
        let path = |(r, [c, m, y, k], _): &(Rect, [f32; 4], bool)| {
            let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(*c, *m, *y, *k)), Paint::None, 0.0);
            std::sync::Arc::new(Node::path(NodeId(0), craft_geom::shapes::rectangle(*r + origin), look))
        };
        dots.art = art.iter().map(path).collect();
        run(&mut s, "object.expand", json!({"stroke": false}));
        let g = selected(&s);
        let (_, tiles) = clip_parts(&g);
        assert!(tiles.len() > art.len() && tiles.len() % art.len() == 0, "several whole tiles: {}", tiles.len());
        let expected: Vec<bool> = art.iter().map(|a| a.2).collect();
        for tile in tiles.chunks(art.len()) {
            let overprints: Vec<bool> = tile.iter().map(|t| t.appearance.fill().unwrap().overprint).collect();
            assert_eq!(overprints, expected);
        }
    }
}

/// What the art of a symbol in a tile blends with is not known, so its tiles stay isolated.
#[test]
fn overprinting_tiles_with_a_symbol_stay_isolated() {
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), false);
    run(&mut s, "attributes.set", json!({"ids": [id.0], "overprintFill": true}));
    let mark = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 6, "height": 6}))["id"].as_u64().unwrap();
    // New art takes the pattern fill, and a pattern can't hold a symbol that is filled with the same pattern.
    run(&mut s, "paint.setFill", json!({"ids": [mark], "color": "#00ff00"}));
    run(&mut s, "transparency.set", json!({"ids": [mark], "blend": "multiply"}));
    run(&mut s, "symbol.new", json!({"ids": [mark], "name": "Mark"}));
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    assert!(d.symbols.iter().any(|s| s.name == "Mark"), "the symbol was made");
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() });
    d.patterns.iter_mut().find(|p| p.name == "Dots").unwrap().art = vec![std::sync::Arc::new(instance)];
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
    let g = selected(&s);
    let (_, tiles) = clip_parts(&g);
    assert!(!tiles.is_empty() && tiles.iter().all(|t| matches!(t.kind, NodeKind::SymbolInstance { .. })), "the tiles hold the symbol");
    assert!(g.isolate);
}

#[test]
fn a_pattern_fill_becomes_its_tiles_clipped_by_the_object() {
    let mut s = session();
    pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), false);
    // Fill expands the pattern; Expand Gradient To has no gradient fill to apply to.
    assert_eq!(
        run(&mut s, "object.expand.info", json!({})),
        json!({"object": true, "fill": true, "stroke": false, "gradient": false, "appearance": false})
    );
    let before = render(&s);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.expand", json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let g = selected(&s);
    let (clip, tiles) = clip_parts(&g);
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, live: None, .. }));
    assert_eq!(clip.geometric_bounds().unwrap(), Rect::new(25.0, 25.0, 85.0, 65.0));
    // The 20 pt tile is centered on the square, so the squares sit at 5 + 20k; the tiles that reach
    // the rectangle are 4 across and 3 down.
    assert_eq!(tiles.len(), 12);
    for t in &tiles {
        let b = t.geometric_bounds().unwrap();
        assert!((b.x0 - 5.0) % 20.0 == 0.0 && (b.y0 - 5.0) % 20.0 == 0.0 && b.width() == 10.0 && b.height() == 10.0, "{b:?}");
        assert_eq!(fill_color(t).to_hex(), "#ff0000");
    }
    let mut ids = std::collections::HashSet::new();
    g.walk(&mut |n| assert!(ids.insert(n.id), "fresh ids: {:?}", n.id));
    assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
    // The tiles are the pattern's art as it is (a stroked live rectangle that Object and Stroke can
    // expand).
    assert_eq!(
        run(&mut s, "object.expand.info", json!({})),
        json!({"object": true, "fill": false, "stroke": true, "gradient": false, "appearance": false})
    );
    run(&mut s, "edit.undo", json!({}));
    assert!(matches!(selected(&s).appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Dots"));
    // Fill off: the pattern stays live.
    run(&mut s, "object.expand", json!({"fill": false}));
    assert!(matches!(selected(&s).appearance.fill_paint(), Paint::Pattern { .. }));
}

#[test]
fn the_tiles_of_a_scaled_pattern_keep_the_stroke_weight_the_canvas_draws() {
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
    run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [2, 0, 0, 2, 0, 0]}));
    let before = render(&s);
    run(&mut s, "object.expand", json!({}));
    let g = selected(&s);
    let (_, tiles) = clip_parts(&g);
    assert!(!tiles.is_empty());
    for t in &tiles {
        assert_eq!(t.geometric_bounds().unwrap().width(), 20.0);
        let Some(AppearanceItem::Stroke(st)) = t.appearance.items.iter().find(|i| matches!(i, AppearanceItem::Stroke(_))) else { panic!() };
        assert_eq!(st.width, 2.0, "the 1 pt stroke drawn at 200%");
    }
    assert!(mean_diff(&before, &render(&s)) < 1.0, "{}", mean_diff(&before, &render(&s)));
}

#[test]
fn the_tiles_of_a_stretched_pattern_draw_their_strokes_stretched() {
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
    // Twice as wide: the 1 pt stroke draws 2 pt wide on the sides and 1 pt on the top and bottom.
    run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [2, 0, 0, 1, 0, 0]}));
    let before = render(&s);
    run(&mut s, "object.expand", json!({}));
    let g = selected(&s);
    let (_, tiles) = clip_parts(&g);
    assert!(!tiles.is_empty());
    let mut strokes = 0;
    for t in &tiles {
        t.walk(&mut |n| strokes += n.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count());
    }
    assert_eq!(strokes, 0, "the strokes became filled outlines");
    assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
}

#[test]
fn the_rounded_corners_of_a_stretched_pattern_stay_stretched() {
    let mut s = session();
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 16, "height": 16, "radius": 6}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Round", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "edit.clear", json!({}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Round"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [3, 0, 0, 1, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    // The canvas draws the tile as an image stretched 3×, so the edges differ a little; round
    // corners would differ by far more.
    assert_eq!(differing(&before, &render(&s), 64), 0, "corners stretched as the canvas draws them");
}

#[test]
fn a_gradient_along_a_tile_stroke_follows_the_stroke_in_a_stretched_pattern() {
    let mut s = session();
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 14, "height": 14}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    run(&mut s, "paint.editGradient", json!({"stroke": true, "strokeMode": "along"}));
    run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Along", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "edit.clear", json!({}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Along"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [2, 0, 0, 1, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    // The meshes are drawn as small flat pieces and the canvas stretches the tile image, so the
    // pictures are close but not identical; a gradient across the outline's box differs almost
    // everywhere on the strokes.
    let after = render(&s);
    assert!(mean_diff(&before, &after) < 2.0, "{}", mean_diff(&before, &after));
    assert!(differing(&before, &after, 64) < 500, "{}", differing(&before, &after, 64));
}

#[test]
fn a_brushed_tile_stroke_draws_its_brush_stretched() {
    let mut s = session();
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 12, "height": 12}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut s, "brush.apply", json!({"name": "6 pt. Flat"}));
    run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Brushed", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "edit.clear", json!({}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Brushed"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [2, 0, 0, 1, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    // The canvas stretches the tile image, so edges differ a little.
    assert_eq!(differing(&before, &render(&s), 64), 0, "the brush draws stretched as on the canvas");
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some());
    let mut left = 0;
    selected(&s).walk(&mut |n| left += n.appearance.items.iter().filter(|i| brushed(i)).count());
    assert_eq!(left, 0, "the brush strokes became brush art");
}

#[test]
fn a_flat_brush_in_a_rotated_pattern_turns_with_it() {
    let mut s = session();
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 12, "height": 12}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut s, "brush.apply", json!({"name": "6 pt. Flat"}));
    run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Flat", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "edit.clear", json!({}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Flat"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    // A quarter turn: the nib's thick and thin sides swap with the tile.
    run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [0, 1, -1, 0, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    assert_eq!(differing(&before, &render(&s), 64), 0, "the brush turns with the tiles as on the canvas");
}

#[test]
fn an_unlinked_opacity_mask_in_the_tile_art_moves_with_each_tile() {
    let mut s = session();
    let red = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    // A white mask over the square's left half, unlinked from it.
    let mask = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 10}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ffffff"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [red, mask]}));
    run(&mut s, "transparency.unlinkOpacityMask", json!({"id": red}));
    run(&mut s, "object.pattern.make", json!({"ids": [red], "name": "Half", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [red]}));
    run(&mut s, "edit.clear", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}));
    run(&mut s, "paint.setFill", json!({"swatch": "Half"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    assert_eq!(differing(&before, &render(&s), 2), 0, "each tile keeps its half mask");
}

#[test]
fn a_rounded_mask_in_a_stretched_pattern_stays_stretched() {
    let mut s = session();
    let red = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 16, "height": 16}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    // A white rounded square masks the red one.
    let mask = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 16, "height": 16, "radius": 6}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ffffff"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [red, mask]}));
    run(&mut s, "object.pattern.make", json!({"ids": [red], "name": "Masked", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [red]}));
    run(&mut s, "edit.clear", json!({}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Masked"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [3, 0, 0, 1, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    // As for rounded tiles: the canvas stretches the tile image, so edges differ a little.
    assert_eq!(differing(&before, &render(&s), 64), 0, "the mask's corners stretched as on the canvas");
}

#[test]
fn a_turned_pattern_whose_tiles_have_effects_it_cannot_bake_stays_live() {
    // A drop shadow on the square, and an Offset Path on a group around it: the canvas draws both
    // turned with each tile.
    for group in [false, true] {
        let mut s = session();
        let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
        run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [0, 1, -1, 0, 0, 0]}));
        let square = s.doc().unwrap().doc.pattern("Dots").unwrap().art[0].clone();
        let art = if group {
            let mut g = Node::group(NodeId(0), vec![square]);
            g.appearance.effects.push(vectorcraft_render::effects::new_effect("path.offsetPath", &json!({"offset": 2})).unwrap());
            g
        } else {
            let mut a = (*square).clone();
            a.appearance.effects.push(vectorcraft_render::effects::new_effect("stylize.dropShadow", &json!({"x": 4, "y": 0})).unwrap());
            a
        };
        s.edit("Effect", |d, _| {
            d.pattern_mut("Dots").unwrap().art = vec![std::sync::Arc::new(art)];
            Ok(())
        })
        .unwrap();
        let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::expand::TILE_ART_UNPLACED, "group {group}");
        assert!(matches!(node(&s, id).appearance.fill_paint(), Paint::Pattern { .. }));
    }
}

#[test]
fn a_random_transform_in_the_tile_art_draws_every_tile_alike() {
    // The canvas draws the pattern's art once, so each tile shows the same random move and turn:
    // on the square as the pattern is, then turned a quarter, and on a group around the square,
    // which Expand cannot bake and leaves live.
    for (turned, group) in [(false, false), (true, false), (false, true)] {
        let mut s = session();
        let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
        let square = s.doc().unwrap().doc.pattern("Dots").unwrap().art[0].clone();
        let mut art = if group { Node::group(NodeId(0), vec![square]) } else { (*square).clone() };
        let fx = json!({"moveH": 4, "rotate": 40, "random": true});
        art.appearance.effects.push(vectorcraft_render::effects::new_effect("distort.transform", &fx).unwrap());
        s.edit("Effect", |d, _| {
            d.pattern_mut("Dots").unwrap().art = vec![std::sync::Arc::new(art)];
            Ok(())
        })
        .unwrap();
        if turned {
            run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [0, 1, -1, 0, 0, 0]}));
        }
        if group {
            assert!(s.execute("object.expand", &json!({"object": false, "stroke": false})).is_err(), "nothing to expand");
            assert!(matches!(node(&s, id).appearance.fill_paint(), Paint::Pattern { .. }));
            continue;
        }
        let before = render(&s);
        expand_to_tiles(&mut s);
        // The turned squares' edges differ a little.
        assert_eq!(differing(&before, &render(&s), 64), 0, "turned {turned}: every tile as on the canvas");
    }
}

/// Makes `art` the art of pattern `name`.
fn set_pattern_art(s: &mut Session, name: &str, art: Node) {
    s.edit("Art", |d, _| {
        d.pattern_mut(name).unwrap().art = vec![std::sync::Arc::new(art)];
        Ok(())
    })
    .unwrap();
}

/// How many pixels of `r` are red.
fn red_pixels(r: &vectorcraft_render::Rendered) -> usize {
    r.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 200 && p[1] < 50 && p[2] < 50).count()
}

/// A Transform effect moves the square of a tile into the next tile or into the fifth one. The tiles
/// beside the filled square then draw squares in it, and Expand keeps them, also where the pattern is
/// scaled or turned and Expand makes plain paths of the squares.
#[test]
fn expand_keeps_art_that_an_effect_moves_into_another_tile() {
    for by in [30, 90, -90] {
        for matrix in [None, Some([2, 0, 0, 2, 0, 0]), Some([0, 1, -1, 0, 0, 0])] {
            let mut s = session();
            let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
            let mut art = (*s.doc().unwrap().doc.pattern("Dots").unwrap().art[0]).clone();
            art.appearance.effects.push(vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": by})).unwrap());
            set_pattern_art(&mut s, "Dots", art);
            if let Some(matrix) = matrix {
                run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": matrix}));
            }
            let before = render(&s);
            assert!(red_pixels(&before) > 3_000, "moved by {by} pt under {matrix:?}: {} red pixels", red_pixels(&before));
            expand_to_tiles(&mut s);
            let after = render(&s);
            // The canvas scales the image of a tile, so edges differ a little. A missing column of
            // squares has more pixels.
            assert!(differing(&before, &after, 64) < 100, "moved by {by} pt under {matrix:?}: every square as on the canvas");
        }
    }
}

/// The art of a symbol lies in another tile than the instance. Expand keeps the squares that the
/// tiles beside the filled square draw in it.
#[test]
fn expand_keeps_symbol_art_that_lies_in_another_tile() {
    for by in [30.0, 90.0, -90.0] {
        let mut s = session();
        make_symbol_pattern(&mut s);
        s.edit("Symbol", |d, _| {
            let symbol = d.symbols.iter_mut().find(|symbol| symbol.name == "Box").unwrap();
            std::sync::Arc::make_mut(&mut symbol.art).transform(craft_geom::Affine::translate((by, 0.0)), false);
            Ok(())
        })
        .unwrap();
        run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}));
        run(&mut s, "paint.setFill", json!({"swatch": "Boxes"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let before = render(&s);
        let red = red_pixels(&before);
        assert!(red > 3_000, "moved by {by} pt, {red} red pixels");
        expand_to_tiles(&mut s);
        assert_eq!(differing(&before, &render(&s), 64), 0, "moved by {by} pt: every square as on the canvas");
    }
}

/// The tiles over the filled square fit the limit on points, and those with the tiles beside it,
/// whose art an effect moves into it, do not. Expand keeps the pattern fill.
#[test]
fn a_pattern_fill_stays_when_the_tiles_beside_it_are_past_the_limit() {
    let filled = Rect::new(20.0, 20.0, 1020.0, 1020.0);
    for (points, fits) in [(20, true), (3_800, false)] {
        let mut s = session();
        let id = pattern_rect(&mut s, filled, false);
        let zigzag: Vec<_> =
            (0..points).map(|i| craft_geom::Point::new(f64::from(i) / f64::from(points) * 10.0, if i % 2 == 0 { 2.0 } else { 8.0 })).collect();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&zigzag, true));
        let mut art = Node::path(NodeId(1), path, vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.effects.push(vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": 300})).unwrap());
        set_pattern_art(&mut s, "Dots", art);
        let over_the_square = {
            let def = s.doc().unwrap().doc.pattern("Dots").unwrap();
            let count = def.offsets_covering(filled).len();
            assert!(def.copies_fit(count), "the {count} tiles over the square fit");
            count
        };
        if fits {
            expand_to_tiles(&mut s);
            let tiles = clip_parts(&selected(&s)).1.len();
            assert!(tiles > over_the_square, "{tiles} tiles, {over_the_square} of them over the square");
        } else {
            let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
            assert_eq!(error.to_string(), crate::cmd::expand::TILES_OVER_LIMIT);
            assert!(matches!(node(&s, id).appearance.fill_paint(), Paint::Pattern { .. }));
        }
    }
}

/// Expanding a gradient or pattern fill leaves the fill below it, with a shadow and a random
/// Transform effect of its own, where the canvas drew it: the effect takes its shares from the
/// object's id, so the fill's new object has the effect with those shares as its values and Random
/// off, with or without a Transform effect on the object.
#[test]
fn a_fill_with_a_random_transform_stays_put_beside_an_expanded_fill() {
    use vectorcraft_render::effects::new_effect;
    for (pattern, turned) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = session();
        let r = Rect::new(80.0, 80.0, 120.0, 120.0);
        let id = if pattern { pattern_rect(&mut s, r, false) } else { gradient_rect(&mut s, r, white_black(), false) };
        s.edit("Effects", |d, _| {
            let n = d.node_mut(id).unwrap();
            let mut below = vectorcraft_doc::appearance::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            below.effects = vec![
                new_effect("stylize.dropShadow", &json!({"x": 12, "y": 4, "blur": 0, "opacity": 100})).unwrap(),
                new_effect("distort.transform", &json!({"scaleH": 300, "scaleV": 200, "rotate": 60, "random": true})).unwrap(),
            ];
            n.appearance.items.insert(0, AppearanceItem::Fill(below));
            // The canvas ignores Knockout Group on a path.
            n.knockout = vectorcraft_doc::Knockout::On;
            if turned {
                n.appearance.effects = vec![new_effect("distort.transform", &json!({"scaleV": 150, "rotate": 30})).unwrap()];
            }
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let what = format!("pattern {pattern}, turned {turned}");
        let mut kept = vec![];
        selected(&s).walk(&mut |n| {
            let effects = n.appearance.items.iter().flat_map(|i| i.effects());
            kept.extend(effects.filter(|e| e.id == "distort.transform").map(vectorcraft_render::effects::is_id_seeded));
            assert!(!n.knocks_out(false), "{what}: the path's pieces do not knock each other out");
        });
        assert_eq!(kept, [false], "{what}: the fill keeps its Transform effect with Random off");
        let diff = mean_diff(&before, &render(&s));
        assert!(diff < 1.0, "{what}: mean difference {diff}");
    }
}

/// A stroke of no weight over an expanded gradient or pattern fill keeps its white Rasterize
/// background when its Transform effect has Random on, alone or between two fills.
#[test]
fn a_weightless_stroke_with_a_random_transform_keeps_its_background_beside_an_expanded_fill() {
    use vectorcraft_render::effects::new_effect;
    for (pattern, between) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = session();
        let r = Rect::new(80.0, 80.0, 120.0, 120.0);
        let id = if pattern { pattern_rect(&mut s, r, false) } else { gradient_rect(&mut s, r, white_black(), false) };
        s.edit("Effects", |d, _| {
            let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
            stroke.effects = vec![
                new_effect("rasterize", &json!({"background": "white", "addAround": 10})).unwrap(),
                new_effect("distort.transform", &json!({"scaleH": 50, "scaleV": 50, "moveH": 8, "random": true})).unwrap(),
            ];
            let n = d.node_mut(id).unwrap();
            n.knockout = vectorcraft_doc::Knockout::On;
            let items = &mut n.appearance.items;
            let fill = || AppearanceItem::Fill(vectorcraft_doc::appearance::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
            if between {
                items.push(fill());
            }
            items.push(AppearanceItem::Stroke(stroke));
            if between {
                let mut above = fill();
                *above.effects_mut() = vec![new_effect("distort.transform", &json!({"scaleH": 10, "scaleV": 10})).unwrap()];
                items.push(above);
            }
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let what = format!("pattern {pattern}, between fills {between}");
        let mut kept = vec![];
        selected(&s).walk(&mut |n| {
            let strokes = n.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(st) if st.width == 0.0 && !st.paint.is_none()));
            let seeded = vectorcraft_render::effects::is_id_seeded;
            kept.extend(strokes.map(|i| i.effects().iter().map(|e| (e.id.clone(), seeded(e))).collect::<Vec<_>>()));
            assert!(!n.knocks_out(false), "{what}: the path's pieces do not knock each other out");
        });
        let effects = [("rasterize".to_owned(), false), ("distort.transform".to_owned(), false)];
        assert_eq!(kept, [effects], "{what}: the stroke stays with its effects, Random off");
        let diff = mean_diff(&before, &render(&s));
        assert!(diff < 1.0, "{what}: mean difference {diff}");
    }
}

/// The white image that a Rasterize effect makes of a stroke of no weight stays in its place, at its
/// size, when the gradient or pattern fill over it expands: a Transform effect listed after the
/// Rasterize, the stroke's own with Random on or the object's, scales the image with the space that
/// Rasterize adds around the art. One undo step brings the object back.
#[test]
fn an_image_that_a_transform_scales_keeps_its_place_and_size_beside_an_expanded_fill() {
    use vectorcraft_render::effects::new_effect;
    for (pattern, own, object) in
        [(false, true, false), (false, false, true), (false, true, true), (true, true, false), (true, false, true), (true, true, true)]
    {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}));
        run(&mut s, "paint.setFill", json!({"color": "#000000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let r = Rect::new(80.0, 80.0, 120.0, 120.0);
        let id = if pattern { pattern_rect(&mut s, r, false) } else { gradient_rect(&mut s, r, white_black(), false) };
        s.edit("Effects", |d, _| {
            let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
            stroke.effects = vec![new_effect("rasterize", &json!({"background": "white", "addAround": 20})).unwrap()];
            if own {
                stroke.effects.push(new_effect("distort.transform", &json!({"scaleH": 20, "scaleV": 20, "random": true})).unwrap());
            }
            let n = d.node_mut(id).unwrap();
            n.appearance.items.insert(0, AppearanceItem::Stroke(stroke));
            if object {
                n.appearance.effects = vec![new_effect("distort.transform", &json!({"scaleH": 50, "scaleV": 150})).unwrap()];
            }
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let after = render(&s);
        let what = format!("pattern {pattern}, own Transform {own}, the object's {object}");
        // Outside the box of the expanded fill, whose edges can differ a little.
        let outside = |a: &vectorcraft_render::Rendered, b: &vectorcraft_render::Rendered| {
            let pixels = a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0).enumerate();
            let beside = pixels.filter(|(i, _)| !(78..122).contains(&(i % 200)) || !(68..132).contains(&(i / 200)));
            beside.filter(|(_, (p, q))| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count()
        };
        assert_eq!(outside(&before, &after), 0, "{what}: the image as on the canvas");
        let mut transforms = vec![];
        selected(&s).walk(&mut |n| {
            let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
            transforms.extend(effects.filter(|e| e.id == "distort.transform").map(vectorcraft_render::effects::is_id_seeded));
        });
        assert_eq!(transforms, vec![false; usize::from(own) + usize::from(object)], "{what}: the Transform effects stay, Random off");
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc().unwrap().doc.node(id).is_some(), "{what}: one undo step");
        assert_eq!(differing(&before, &render(&s), 0), 0, "{what}: the object is back");
    }
}

/// The white image that a Rasterize effect makes of a fill, or of a stroke of no weight, stays in its
/// place, at its size, when Outline Stroke or Expand outlines the stroke over it. The Transform effect
/// listed after the Rasterize is the fill's own with Random on, which scales the 80 pt image to 75 %,
/// the object's, which scales it to 50 % by 150 %, or both. With Scale Strokes & Effects on, the
/// object's scales the outlined stroke too.
#[test]
fn an_image_that_a_transform_scales_keeps_its_place_and_size_beside_an_outlined_stroke() {
    use vectorcraft_doc::random_transform::share;
    use vectorcraft_render::effects::new_effect;
    let on_object = |strokes: bool| Some(json!({"scaleH": 50, "scaleV": 150, "strokes": strokes}));
    let effects = [(true, None), (false, on_object(false)), (true, on_object(false)), (false, on_object(true)), (true, on_object(true))];
    let commands = [("object.path.outlineStroke", json!({})), ("object.expand", json!({"object": false, "steps": 64}))];
    for (own, object) in &effects {
        for (of_a_fill, (command, params)) in [true, false].into_iter().flat_map(|fill| commands.iter().map(move |c| (fill, c))) {
            let mut s = session();
            run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}));
            run(&mut s, "paint.setFill", json!({"color": "#000000"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            let id = gradient_rect(&mut s, Rect::new(80.0, 80.0, 120.0, 120.0), white_black(), true);
            s.edit("Effects", |d, _| {
                let mut effects = vec![new_effect("rasterize", &json!({"background": "white", "addAround": 20})).unwrap()];
                if *own {
                    // The object takes 25 % off by its share of this scale.
                    let scale = |axis: u64| 100.0 - 25.0 / share(id.0, axis);
                    let params = json!({"scaleH": scale(0), "scaleV": scale(1), "random": true});
                    effects.push(new_effect("distort.transform", &params).unwrap());
                }
                let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
                let item = if of_a_fill {
                    AppearanceItem::Fill(vectorcraft_doc::FillLayer { effects, ..vectorcraft_doc::FillLayer::new(green) })
                } else {
                    let mut stroke = vectorcraft_doc::StrokeLayer::new(green, 0.0);
                    stroke.effects = effects;
                    AppearanceItem::Stroke(stroke)
                };
                let n = d.node_mut(id).unwrap();
                n.appearance.items.insert(0, item);
                n.appearance.effects = object.iter().map(|params| new_effect("distort.transform", params).unwrap()).collect();
                Ok(())
            })
            .unwrap();
            let before = render(&s);
            run(&mut s, command, params.clone());
            let what = format!("{command}, of a fill {of_a_fill}, own Transform {own}, the object's {object:?}");
            // Outside the box of the gradient fill and its stroke, whose edges can differ a little.
            let after = render(&s);
            let pixels = before.pixels.as_chunks::<4>().0.iter().zip(after.pixels.as_chunks::<4>().0).enumerate();
            let beside: Vec<_> = pixels.filter(|(i, _)| !(77..123).contains(&(i % 200)) || !(65..135).contains(&(i / 200))).map(|(_, p)| p).collect();
            assert!(beside.iter().filter(|(p, _)| p[..3] == [255; 3]).count() > 300, "{what}: the image is white around the fill");
            let off = beside.iter().filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count();
            assert_eq!(off, 0, "{what}: the image as on the canvas");
            let mut transforms = vec![];
            let mut stroked = false;
            selected(&s).walk(&mut |n| {
                let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
                transforms.extend(effects.filter(|e| e.id == "distort.transform").map(vectorcraft_render::effects::is_id_seeded));
                stroked |= n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.width > 0.0));
            });
            let kept = usize::from(*own) + usize::from(object.is_some());
            assert_eq!(transforms, vec![false; kept], "{what}: the Transform effects stay, Random off");
            assert!(!stroked, "{what}: the stroke is outlined");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().doc.node(id).is_some(), "{what}: one undo step");
            assert_eq!(differing(&before, &render(&s), 0), 0, "{what}: the object is back");
        }
    }
}

/// What [`image_object`] paints.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Painted {
    Stroke,
    Gradient,
    Pattern,
}

/// A white 72 ppi Rasterize effect with 20 pt around the art.
fn white_image() -> vectorcraft_doc::Effect {
    let params = json!({"background": "white", "addAround": 20, "useDocumentResolution": false, "resolution": 72});
    vectorcraft_render::effects::new_effect("rasterize", &params).unwrap()
}

/// On a black page, the selected square from 80 to 120 with an 8 pt blue stroke, a gradient fill or a
/// pattern fill, the effects `own` on that stroke or fill and `object` on the square.
fn image_object(painted: Painted, own: &[vectorcraft_doc::Effect], object: &[vectorcraft_doc::Effect]) -> (Session, NodeId) {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}));
    run(&mut s, "paint.setFill", json!({"color": "#000000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let r = Rect::new(80.0, 80.0, 120.0, 120.0);
    let id = if painted == Painted::Pattern { pattern_rect(&mut s, r, false) } else { gradient_rect(&mut s, r, white_black(), false) };
    s.edit("Effects", |d, _| {
        let n = d.node_mut(id).unwrap();
        if painted == Painted::Stroke {
            let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 8.0);
            n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
        }
        n.appearance.items.retain(|i| !i.paint().is_none());
        for item in &mut n.appearance.items {
            *item.effects_mut() = own.to_vec();
        }
        n.appearance.effects = object.to_vec();
        Ok(())
    })
    .unwrap();
    (s, id)
}

/// Outline Stroke and Expand of a stroke, and Expand of a gradient or pattern fill, keep the look of the
/// Rasterize image that a Transform effect listed after the Rasterize places: both effects on the
/// stroke or fill, both on the object, or the Rasterize on the stroke or fill and the Transform on the
/// object. The Transform scales the image to 50 % with the room around the art, or makes one copy of it
/// at that size beside it. A Transform listed before the Rasterize scales the art and not that room. One
/// undo step brings the object back.
#[test]
fn a_transform_places_the_image_of_the_stroke_or_fill_that_becomes_art() {
    use vectorcraft_render::effects::new_effect;
    let outline = ("object.path.outlineStroke", json!({}));
    let expand = ("object.expand", json!({"object": false, "steps": 64}));
    let commands = [(Painted::Stroke, outline), (Painted::Stroke, expand.clone()), (Painted::Gradient, expand.clone()), (Painted::Pattern, expand)];
    let half = json!({"scaleH": 50, "scaleV": 50});
    let transforms = [half.clone(), json!({"scaleH": 50, "scaleV": 50, "moveH": 50, "copies": 1})];
    for (painted, (command, params)) in &commands {
        let mut lists = vec![];
        for transform in &transforms {
            let placing = new_effect("distort.transform", transform).unwrap();
            lists.push((vec![white_image(), placing.clone()], vec![]));
            lists.push((vec![], vec![white_image(), placing.clone()]));
            lists.push((vec![white_image()], vec![placing]));
        }
        let first = new_effect("distort.transform", &half).unwrap();
        lists.push((vec![first.clone(), white_image()], vec![]));
        lists.push((vec![], vec![first, white_image()]));
        for (own, object) in &lists {
            let (mut s, id) = image_object(*painted, own, object);
            let before = render(&s);
            run(&mut s, command, params.clone());
            let after = render(&s);
            let what = format!("{painted:?}, {command}, own effects {own:?}, the object's {object:?}");
            let white = before.pixels.as_chunks::<4>().0.iter().filter(|p| p[..3] == [255; 3]).count();
            assert!(white > 300, "{what}: the image is white around the art");
            // The edges of the art in the image can differ a little.
            let off = differing(&before, &after, 64);
            assert!(off < 100, "{what}: {off} pixels off the canvas");
            let stays = |i: &&AppearanceItem| match painted {
                Painted::Stroke => !i.is_fill(),
                Painted::Gradient => matches!(i.paint(), Paint::Gradient(_)),
                Painted::Pattern => matches!(i.paint(), Paint::Pattern { .. }),
            };
            let mut left = 0;
            selected(&s).walk(&mut |n| left += n.appearance.items.iter().filter(stays).count());
            assert_eq!(left, 0, "{what}: the stroke or fill is art");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().doc.node(id).is_some(), "{what}: one undo step");
            assert_eq!(differing(&before, &render(&s), 0), 0, "{what}: the object is back");
        }
    }
}

/// Expand keeps a gradient fill when placing its expanded art would exceed the Rasterize room limit.
#[test]
fn expand_keeps_a_gradient_whose_placed_image_needs_too_much_room() {
    use vectorcraft_render::effects::new_effect;
    let mut rasterize = white_image();
    rasterize.params["addAround"] = json!(600);
    let scale = new_effect("distort.transform", &json!({"scaleH": 200, "scaleV": 200})).unwrap();
    let (mut s, id) = image_object(Painted::Gradient, &[], &[rasterize, scale]);
    let error = s.execute("object.expand", &json!({"object": false, "stroke": false, "steps": 64})).unwrap_err();
    assert_eq!(error.to_string(), "Expand: a geometry effect could not be applied in full");
    let mut left = 0;
    node(&s, id).walk(&mut |n| left += n.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Gradient(_))).count());
    assert_eq!(left, 1, "the gradient fill stays on the original object");
}

/// The staged art counts its surrounding image and copies until it is placed in the document.
#[test]
fn a_placed_image_keeps_its_marks_while_its_art_is_staged() {
    use vectorcraft_render::effects::{PlacedImage, new_effect};
    let copies = new_effect("distort.transform", &json!({"moveH": 50, "copies": 1})).unwrap();
    let (s, id) = image_object(Painted::Gradient, &[], &[white_image(), copies]);
    let image = PlacedImage::of(&node(&s, id)).unwrap();
    let marks = image.art.extras().image_marks.as_deref().unwrap();
    assert_eq!((marks.images, marks.draws), (1, 2));
    let mut doc = (*s.doc().unwrap().doc).clone();
    let first = doc.peek_next_id();
    let placed = image.placed(&mut doc, image.art.clone(), first, usize::MAX).unwrap();
    assert!(placed.extras().image_marks.is_none());
}

/// A symbol set that a command made of the art of an image has its Symbol Set Density in each place of the image.
#[test]
fn the_places_of_an_image_keep_the_density_of_a_set_made_for_it() {
    use vectorcraft_render::effects::{PlacedImage, new_effect};
    let copies = new_effect("distort.transform", &json!({"moveH": 50, "copies": 1})).unwrap();
    let (s, id) = image_object(Painted::Gradient, &[], &[white_image(), copies]);
    let image = PlacedImage::of(&node(&s, id)).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let first = doc.peek_next_id();
    let mut set = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(image.art.clone())]);
    set.name = Some(vectorcraft_doc::SYMBOL_SET.into());
    let key = vectorcraft_doc::Document::SYMBOL_SET_DENSITY_KEY;
    doc.unknown.insert(key.into(), json!({ set.id.0.to_string(): 2.0 }));
    let made = set.id;
    let placed = image.placed(&mut doc, set, first, usize::MAX).unwrap();
    let mut densities = vec![];
    placed.walk(&mut |n| {
        if vectorcraft_doc::is_symbol_set(n) {
            assert_ne!(n.id, made);
            densities.push(doc.unknown[key].get(n.id.0.to_string()).and_then(Value::as_f64));
        }
    });
    assert_eq!(densities, [Some(2.0), Some(2.0)]);
}

/// Outline Stroke keeps the look of an image of copies that each carry a Drop Shadow, which a Transform
/// effect listed after the Rasterize scales to 50 % with the room around the art.
#[test]
fn an_outlined_stroke_keeps_the_scaled_image_of_copies_with_shadows() {
    use vectorcraft_render::effects::new_effect;
    let shadow = json!({"x": 0, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let effects = [
        new_effect("stylize.dropShadow", &shadow).unwrap(),
        new_effect("distort.transform", &json!({"moveH": 30, "copies": 1})).unwrap(),
        white_image(),
        new_effect("distort.transform", &json!({"scaleH": 50, "scaleV": 50})).unwrap(),
    ];
    let (mut s, _) = image_object(Painted::Stroke, &[], &effects);
    let before = render(&s);
    run(&mut s, "object.path.outlineStroke", json!({}));
    let off = differing(&before, &render(&s), 64);
    assert!(off < 100, "{off} pixels off the canvas");
    let mut strokes = 0;
    selected(&s).walk(&mut |n| strokes += n.appearance.items.iter().filter(|i| !i.is_fill()).count());
    assert_eq!(strokes, 0);
}

/// How many gradient and pattern fills the selected art has.
fn live_fills(s: &Session) -> usize {
    let mut fills = 0;
    let live = |i: &&AppearanceItem| i.is_fill() && matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. });
    selected(s).walk(&mut |n| fills += n.appearance.items.iter().filter(live).count());
    fills
}

/// Expand of the fills alone makes art of each copy that a Transform effect makes, as the canvas paints
/// them: every copy has the whole gradient, copies that are partly transparent show through one another,
/// and each copy carries the shadow listed before the Transform. One undo step brings the object back.
#[test]
fn copies_of_a_gradient_or_pattern_fill_expand_one_by_one() {
    use vectorcraft_render::effects::new_effect;
    let shadow = json!({"x": 0, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let copies = |dx: i32| new_effect("distort.transform", &json!({"moveH": dx, "copies": 1})).unwrap();
    let shaded = || vec![new_effect("stylize.dropShadow", &shadow).unwrap(), copies(20)];
    let cases = [
        (Painted::Gradient, vec![copies(50)], 1.0),
        (Painted::Gradient, vec![copies(20)], 0.5),
        (Painted::Gradient, shaded(), 1.0),
        (Painted::Pattern, vec![copies(20)], 0.5),
        (Painted::Pattern, shaded(), 1.0),
    ];
    for (painted, object, opacity) in cases {
        let what = format!("{painted:?}, opacity {opacity}, {object:?}");
        let (mut s, id) = image_object(painted, &[], &object);
        s.edit("Opacity", |d, _| {
            d.node_mut(id).unwrap().appearance.items.iter_mut().for_each(|i| {
                if let AppearanceItem::Fill(fill) = i {
                    fill.opacity = opacity;
                }
            });
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let off = differing(&before, &render(&s), 64);
        assert!(off < 100, "{what}: {off} pixels off the canvas");
        assert_eq!(live_fills(&s), 0, "{what}");
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc().unwrap().doc.node(id).is_some(), "{what}: one undo step");
        assert_eq!(differing(&before, &render(&s), 0), 0, "{what}: the object is back");
    }
}

/// A gradient fill that its own Transform effect copies with a shadow on each copy expands copy by copy
/// beside a stroke whose Rasterize image a Transform effect scales: the stroke stays with its effects.
#[test]
fn copies_of_a_gradient_fill_expand_beside_the_placed_image_of_a_stroke() {
    use vectorcraft_render::effects::new_effect;
    let shadow = json!({"x": 0, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let own = [new_effect("stylize.dropShadow", &shadow).unwrap(), new_effect("distort.transform", &json!({"moveH": 50, "copies": 1})).unwrap()];
    let (mut s, id) = image_object(Painted::Gradient, &own, &[]);
    s.edit("Stroke", |d, _| {
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 8.0);
        stroke.effects = vec![white_image(), new_effect("distort.transform", &json!({"scaleH": 50, "scaleV": 50})).unwrap()];
        d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Stroke(stroke));
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
    let off = differing(&before, &render(&s), 64);
    assert!(off < 100, "{off} pixels off the canvas");
    assert_eq!(live_fills(&s), 0);
    let mut kept = vec![];
    selected(&s).walk(&mut |n| {
        // The pieces of the expanded fill have a stroke that paints nothing.
        let strokes = n.appearance.items.iter().filter(|i| !i.is_fill() && vectorcraft_render::effects::paints(i));
        kept.extend(strokes.map(|i| i.effects().iter().map(|e| e.id.clone()).collect::<Vec<_>>()));
    });
    assert_eq!(kept, [["rasterize", "distort.transform"]]);
}

/// A solid fill with a random Transform effect of its own stays where the canvas drew it in each copy
/// beside the expanded gradient, with the values it had as its own and Random off. The art of an opacity
/// mask with such an effect stays in its place too.
#[test]
fn a_random_fill_stays_put_in_each_copy_beside_an_expanded_gradient() {
    use vectorcraft_render::effects::{is_id_seeded, new_effect};
    for masked in [false, true] {
        let copies = new_effect("distort.transform", &json!({"moveH": 60, "copies": 1})).unwrap();
        let (mut s, id) = image_object(Painted::Gradient, &[], &[copies]);
        s.edit("Fill", |d, _| {
            let mut below = vectorcraft_doc::appearance::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            below.effects = vec![new_effect("distort.transform", &json!({"scaleV": 300, "rotate": 60, "random": true})).unwrap()];
            let white = vectorcraft_doc::Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let mut art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(60.0, 60.0, 200.0, 85.0)), white);
            art.appearance.effects = vec![new_effect("distort.transform", &json!({"moveV": 60, "random": true})).unwrap()];
            let n = d.node_mut(id).unwrap();
            n.appearance.items.insert(0, AppearanceItem::Fill(below));
            if masked {
                let mask = vectorcraft_doc::OpacityMask { linked: false, ..vectorcraft_doc::OpacityMask::new(art, true) };
                n.extras_mut().mask = Some(Box::new(mask));
            }
            Ok(())
        })
        .unwrap();
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let off = differing(&before, &render(&s), 64);
        assert!(off < 100, "masked {masked}: {off} pixels off the canvas");
        let mut seeded = vec![];
        selected(&s).walk(&mut |n| {
            let effects = n.appearance.items.iter().flat_map(|i| i.effects());
            seeded.extend(effects.filter(|e| e.id == "distort.transform").map(is_id_seeded));
        });
        assert_eq!(seeded, [false, false], "masked {masked}");
    }
}

/// The art of an opacity mask that moves by a random Transform effect.
#[derive(Clone, Copy, Debug)]
enum RandomMask {
    RepeaterBoundary,
    RepeatSource,
    BlendKeys,
}

/// White mask art of `kind` over the squares of [`image_object`] and their copies 60 pt to the right.
fn random_mask_art(d: &mut vectorcraft_doc::Document, kind: RandomMask) -> Node {
    use std::sync::Arc;
    use vectorcraft_doc::repeater::BoundaryDistortion;
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

    let random = vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveV": 24, "random": true})).unwrap();
    let mut white_path = |rect, effects| {
        let mut n = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        n.appearance.effects = effects;
        Arc::new(n)
    };
    let art = match kind {
        RandomMask::RepeaterBoundary => {
            let tile = white_path(Rect::new(65.0, 68.0, 89.0, 92.0), vec![]);
            let boundary = white_path(Rect::new(65.0, 68.0, 190.0, 105.0), vec![]);
            let mut spec = RepeatSpec::repeater(vec![tile], boundary);
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("expected a Repeater") };
            grid.distorted = true;
            grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![random] }));
            NodeKind::Repeat(spec)
        }
        RandomMask::RepeatSource => {
            let source = white_path(Rect::new(85.0, 75.0, 110.0, 95.0), vec![random]);
            NodeKind::Repeat(RepeatSpec::mirror(vec![source], 90.0, 20.0))
        }
        RandomMask::BlendKeys => {
            let keys = [70.0, 150.0].map(|x| white_path(Rect::new(x, 75.0, x + 25.0, 95.0), vec![random.clone()]));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) }
        }
    };
    Node::new(d.alloc_id(), art)
}

/// The opacity mask of a path stays as it is, with the ids and the random Transform effects of its art,
/// when the copies that another Transform effect makes of the path become art: the canvas goes on
/// drawing the same mask.
#[test]
fn a_mask_with_random_effects_stays_when_the_copies_under_it_become_art() {
    let expand = json!({"object": false, "stroke": false, "steps": 64});
    for (painted, command, params) in [(Painted::Gradient, "object.expand", expand), (Painted::Stroke, "object.path.outlineStroke", json!({}))] {
        for kind in [RandomMask::RepeaterBoundary, RandomMask::RepeatSource, RandomMask::BlendKeys] {
            let copies = vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": 60, "copies": 1})).unwrap();
            let (mut s, id) = image_object(painted, &[], &[copies]);
            s.edit("Opacity Mask", |d, _| {
                let art = random_mask_art(d, kind);
                let n = d.node_mut(id).unwrap();
                // The canvas paints partly transparent copies one by one.
                if let Some(AppearanceItem::Stroke(stroke)) = n.appearance.items.first_mut() {
                    stroke.opacity = 0.5;
                }
                let mask = vectorcraft_doc::OpacityMask { linked: false, ..vectorcraft_doc::OpacityMask::new(art, true) };
                n.extras_mut().mask = Some(Box::new(mask));
                Ok(())
            })
            .unwrap();
            let mask = node(&s, id).extras().mask.clone();
            let before = render(&s);
            run(&mut s, command, params.clone());
            let art = selected(&s);
            assert_ne!(art.id, id, "{command}, {kind:?}");
            assert_eq!(art.extras().mask, mask, "{command}, {kind:?}");
            let off = differing(&before, &render(&s), 64);
            assert!(off < 100, "{command}, {kind:?}: {off} pixels differ");
        }
    }
}

/// A path in a knockout group is one element of it also after its gradient fill expands: a partly
/// transparent stroke above the fill still shows the fill under it.
#[test]
fn an_expanded_gradient_shows_through_its_stroke_in_a_knockout_group() {
    let (mut s, id) = image_object(Painted::Gradient, &[], &[]);
    s.edit("Stroke", |d, _| {
        let stroke =
            vectorcraft_doc::StrokeLayer { opacity: 0.5, ..vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 20.0) };
        d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Stroke(stroke));
        Ok(())
    })
    .unwrap();
    let group = run(&mut s, "object.group", json!({}))["id"].clone();
    run(&mut s, "object.setProps", json!({"id": group, "knockout": "on"}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let before = render(&s);
    run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
    let off = differing(&before, &render(&s), 64);
    assert!(off < 100, "{off} pixels off the canvas");
    assert_eq!(live_fills(&s), 0);
}

/// Expand of a gradient or pattern fill keeps the look of an image of copies that each carry a Drop Shadow
/// and paint the whole fill, with the effects on the object or on the fill.
#[test]
fn an_expanded_fill_keeps_the_scaled_image_of_copies_with_shadows() {
    use vectorcraft_render::effects::new_effect;
    let shadow = json!({"x": 0, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    let effects = [
        new_effect("stylize.dropShadow", &shadow).unwrap(),
        new_effect("distort.transform", &json!({"moveH": 50, "copies": 1})).unwrap(),
        white_image(),
        new_effect("distort.transform", &json!({"scaleH": 50, "scaleV": 50})).unwrap(),
    ];
    for (painted, on_fill) in [(Painted::Gradient, false), (Painted::Gradient, true), (Painted::Pattern, false), (Painted::Pattern, true)] {
        let (own, object) = if on_fill { (&effects[..], &[][..]) } else { (&[][..], &effects[..]) };
        let (mut s, _) = image_object(painted, own, object);
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
        let off = differing(&before, &render(&s), 64);
        assert!(off < 100, "{painted:?}, on the fill: {on_fill}: {off} pixels off the canvas");
        assert_eq!(live_fills(&s), 0, "{painted:?}, on the fill: {on_fill}");
    }
}

/// The outline of a stroke keeps the Transform effect that places its Rasterize image live, here one
/// that turns the image about the top left corner of the path. It turns the outline about the same
/// point, also after the outline is moved.
#[test]
fn an_outlined_stroke_keeps_the_transform_that_turns_its_image() {
    use vectorcraft_render::effects::new_effect;
    let turn = new_effect("distort.transform", &json!({"rotate": 30, "scaleH": 50, "reference": 0})).unwrap();
    for on_object in [false, true] {
        let effects = [white_image(), turn.clone()];
        let (own, object) = if on_object { (vec![], effects.to_vec()) } else { (effects.to_vec(), vec![]) };
        let (mut s, _) = image_object(Painted::Stroke, &own, &object);
        let before = render(&s);
        run(&mut s, "object.path.outlineStroke", json!({}));
        let after = render(&s);
        let what = format!("effects on the object {on_object}");
        let off = differing(&before, &after, 64);
        assert!(off < 40, "{what}: {off} pixels off the canvas");
        let outlined = selected(&s);
        let (mut transforms, mut strokes) = (0, 0);
        outlined.walk(&mut |n| {
            transforms += n.appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform").count();
            strokes += n.appearance.items.iter().filter(|i| !i.is_fill()).count();
        });
        assert_eq!((transforms, strokes), (1, 0), "{what}: the outline has the Transform effect");
        s.edit("Move", |d, _| {
            d.node_mut(outlined.id).unwrap().transform(craft_geom::Affine::translate((10.0, 0.0)), false);
            Ok(())
        })
        .unwrap();
        let moved = render(&s);
        let (from, to) = (after.pixels.as_chunks::<4>().0, moved.pixels.as_chunks::<4>().0);
        let shifted = (0..200 * 200).filter(|i| i % 200 < 190);
        let off = shifted.filter(|&i| from[i].iter().zip(&to[i + 10]).any(|(a, b)| a.abs_diff(*b) > 64)).count();
        assert!(off < 40, "{what}: {off} pixels off the image once moved");
    }
}

/// The white background that an object's Rasterize effect gives its image stays opaque when the object's
/// one fill, at 50 % opacity, expands.
#[test]
fn the_background_of_an_object_image_stays_opaque_around_an_expanded_fill_with_opacity() {
    let (mut s, id) = image_object(Painted::Gradient, &[], &[white_image()]);
    s.edit("Opacity", |d, _| {
        for item in &mut d.node_mut(id).unwrap().appearance.items {
            if let AppearanceItem::Fill(f) = item {
                f.opacity = 0.5;
            }
        }
        Ok(())
    })
    .unwrap();
    let before = render(&s);
    run(&mut s, "object.expand", json!({"object": false, "stroke": false, "steps": 64}));
    let off = differing(&before, &render(&s), 64);
    assert!(off < 40, "{off} pixels off the canvas");
}

#[test]
fn a_random_brush_in_the_tile_art_draws_every_tile_alike() {
    // Confetti scatters its art at random from the path's points; the canvas draws the pattern's
    // art once, so each tile shows the same confetti, as the pattern is and turned a quarter.
    for turned in [false, true] {
        let mut s = session();
        let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 12, "height": 12}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"none": true}));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        run(&mut s, "brush.apply", json!({"name": "Confetti"}));
        run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Confetti", "width": 60, "height": 60, "edit": false}));
        run(&mut s, "select.set", json!({"ids": [tile]}));
        run(&mut s, "edit.clear", json!({}));
        let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"swatch": "Confetti"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        if turned {
            run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [0, 1, -1, 0, 0, 0]}));
        }
        let before = render(&s);
        expand_to_tiles(&mut s);
        assert_eq!(differing(&before, &render(&s), 64), 0, "turned {turned}: every tile as on the canvas");
    }
}

#[test]
fn a_path_set_to_random_by_its_own_brush_options_draws_every_tile_alike() {
    // The brush scatters at fixed values; the tile path's own settings (Options of Selected
    // Object) make it scatter at random, so the expanded tiles must still match the canvas.
    let mut s = session();
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 12, "height": 12}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut s, "brush.apply", json!({"name": "Confetti"}));
    run(&mut s, "brush.options", json!({"name": "Confetti", "params": {"modes": ["fixed", "fixed", "fixed", "fixed"]}}));
    run(&mut s, "brush.objectOptions", json!({"ids": [tile], "params": {"modes": ["random", "random", "random", "random"]}}));
    run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Confetti", "width": 60, "height": 60, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "edit.clear", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}));
    run(&mut s, "paint.setFill", json!({"swatch": "Confetti"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    assert_eq!(differing(&before, &render(&s), 64), 0, "every tile as on the canvas");
}

#[test]
fn roughen_in_the_tile_art_of_a_scaled_pattern_keeps_its_detail() {
    // Roughen's detail is per inch: the canvas roughens the 10 pt square and scales the tile, so
    // the expanded square has as many points as the canvas draws, not twice as many.
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
    let mut art = (*s.doc().unwrap().doc.pattern("Dots").unwrap().art[0]).clone();
    let fx = json!({"size": 2, "relative": false, "detail": 20, "points": "corner", "seed": 3});
    art.appearance.effects.push(vectorcraft_render::effects::new_effect("distort.roughen", &fx).unwrap());
    s.edit("Effect", |d, _| {
        d.pattern_mut("Dots").unwrap().art = vec![std::sync::Arc::new(art)];
        Ok(())
    })
    .unwrap();
    run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [2, 0, 0, 2, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    let mut live = 0;
    selected(&s).walk(&mut |n| live += n.appearance.effects.len());
    assert_eq!(live, 0, "Roughen became filled art");
    // The canvas scales the tile image 2×, so edges differ a little.
    let after = render(&s);
    assert!(mean_diff(&before, &after) < 1.0 && differing(&before, &after, 64) < 100, "every tile as on the canvas");
}

fn make_symbol_pattern(s: &mut Session) {
    run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"color": "#000000"}));
    run(s, "stroke.set", json!({"weight": 1}));
    let inst = run(s, "symbol.new", json!({"name": "Box"}))["id"].as_u64().unwrap();
    run(s, "object.pattern.make", json!({"ids": [inst], "name": "Boxes", "width": 20, "height": 20, "edit": false}));
    run(s, "select.set", json!({"ids": [inst]}));
    run(s, "edit.clear", json!({}));
}

#[test]
fn a_scaled_pattern_whose_tiles_hold_a_symbol_stays_live() {
    // The canvas draws the tile scaled, the symbol's 1 pt stroke included; a scaled instance keeps
    // its stroke weight. A pattern that only moves expands.
    for scaled in [false, true] {
        let mut s = session();
        make_symbol_pattern(&mut s);
        let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"swatch": "Boxes"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        if scaled {
            run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [2, 0, 0, 2, 0, 0]}));
            let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
            assert_eq!(error.to_string(), crate::cmd::expand::TILE_ART_UNPLACED);
            assert!(matches!(node(&s, NodeId(id)).appearance.fill_paint(), Paint::Pattern { .. }));
            // At a tiny scale the pattern exceeds the tile limit. At zero scale it draws nothing.
            for (scale, reason) in [(1e-20_f64, crate::cmd::expand::TILES_OVER_LIMIT), (0.0, crate::cmd::expand::NOTHING_TO_EXPAND)] {
                run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [scale, 0, 0, scale, 0, 0]}));
                let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
                assert_eq!(error.to_string(), reason);
            }
            continue;
        }
        let before = render(&s);
        expand_to_tiles(&mut s);
        assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
    }
}

#[test]
fn expanding_symbol_pattern_fills_reports_both_reasons_fills_stay_live() {
    use crate::cmd::expand::{TILE_ART_LEFT, TILES_LEFT};

    let mut s = session();
    make_symbol_pattern(&mut s);
    let ids = [20, 70, 120].map(|x| {
        let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"swatch": "Boxes"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        id
    });
    for (id, scale) in [(ids[0], 1e-20), (ids[1], 2.0)] {
        run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [scale, 0, 0, scale, 0, 0]}));
    }
    run(&mut s, "select.set", json!({"ids": ids}));
    let out = run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
    assert_eq!(out["warningDetails"], json!([TILES_LEFT, TILE_ART_LEFT]));
    for id in &ids[..2] {
        assert!(matches!(node(&s, NodeId(*id)).appearance.fill_paint(), Paint::Pattern { .. }));
    }
    assert!(s.doc().unwrap().selection.objects.iter().any(|id| node(&s, *id).clips()));
}

#[test]
fn a_pattern_inside_a_stretched_pattern_moves_with_each_tile() {
    let mut s = session();
    // "Inner": a 4 pt red square in an 8 pt tile; "Outer": a 10 pt square filled with Inner, in a
    // 20 pt tile, so each Outer tile starts 4 pt into Inner's period from the one before it.
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.pattern.make", json!({"ids": [dot], "name": "Inner", "width": 8, "height": 8, "edit": false}));
    let sq = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Inner"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.pattern.make", json!({"ids": [sq], "name": "Outer", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [dot, sq]}));
    run(&mut s, "edit.clear", json!({}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Outer"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "pattern.transform", json!({"ids": [id], "matrix": [2, 0, 0, 1, 0, 0]}));
    let before = render(&s);
    expand_to_tiles(&mut s);
    assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
}

#[test]
fn a_fill_effect_stays_on_the_expanded_fill() {
    let has_effect = |n: &Node| {
        let mut found = false;
        n.walk(&mut |c| found |= matches!(c.kind, NodeKind::Group { clip: true, .. }) && !c.appearance.effects.is_empty());
        found
    };
    // A pattern fill and a gradient fill, each the object's only item, with a drop shadow.
    let kept = [true, false].map(|pattern| {
        let mut s = session();
        if pattern {
            pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), false);
        } else {
            gradient_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), white_black(), false);
        }
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "item": 0}));
        run(&mut s, "object.expand", json!({"steps": 4}));
        has_effect(&selected(&s))
    });
    assert_eq!(kept, [true, true], "the fill's drop shadow is on its clip group");
}

#[test]
fn a_geometry_effect_shapes_the_clip_of_an_expanded_pattern_and_not_its_tiles() {
    // Offset Path on the pattern fill, then on the object: either grows the area the fill paints by
    // 6 pt on each side, and the canvas lays the tiles over that area unchanged.
    for item in [true, false] {
        let mut s = session();
        pattern_rect(&mut s, Rect::new(40.0, 40.0, 160.0, 160.0), false);
        let mut p = json!({"effect": "path.offsetPath", "params": {"offset": 6}});
        if item {
            p["item"] = json!(0);
        }
        run(&mut s, "effect.apply", p);
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
        let g = selected(&s);
        assert!(g.appearance.effects.is_empty(), "item {item}: the offset is not left on the tiles: {:?}", g.appearance.effects);
        let (clip, tiles) = clip_parts(&g);
        let b = clip.geometric_bounds().unwrap();
        assert!((b.x0 - 34.0).abs() < 0.01 && (b.x1 - 166.0).abs() < 0.01, "item {item}: the clip is the offset outline: {b:?}");
        assert!(tiles.iter().all(|t| t.geometric_bounds().is_some_and(|b| (b.width() - 10.0).abs() < 0.01)), "item {item}: tiles keep their size");
        assert_eq!(differing(&before, &render(&s), 2), 0, "item {item}: looks the same");
    }
}

#[test]
fn a_geometry_effect_shapes_the_clip_of_an_expanded_gradient_and_not_its_strips() {
    // As for patterns: the canvas fits the gradient to the offset outline and fills it.
    for item in [true, false] {
        let mut s = session();
        gradient_rect(&mut s, Rect::new(40.0, 40.0, 160.0, 160.0), white_black(), false);
        let mut p = json!({"effect": "path.offsetPath", "params": {"offset": 6}});
        if item {
            p["item"] = json!(0);
        }
        run(&mut s, "effect.apply", p);
        let before = render(&s);
        run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
        let g = selected(&s);
        assert!(g.appearance.effects.is_empty(), "item {item}: the offset is not left on the strips: {:?}", g.appearance.effects);
        let b = clip_parts(&g).0.geometric_bounds().unwrap();
        assert!((b.x0 - 34.0).abs() < 0.01 && (b.x1 - 166.0).abs() < 0.01, "item {item}: the clip is the offset outline: {b:?}");
        assert_eq!(differing(&before, &render(&s), 2), 0, "item {item}: looks the same");
    }
}

#[test]
fn tiles_that_blend_blend_only_with_each_other() {
    let mut s = session();
    // A blue backdrop under a rectangle filled with a pattern whose square multiplies.
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200}));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "transparency.set", json!({"blend": "multiply"}));
    run(&mut s, "object.pattern.make", json!({"ids": [dot], "name": "Multiply", "width": 20, "height": 20, "edit": false}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "edit.clear", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 160, "height": 160}));
    run(&mut s, "paint.setFill", json!({"swatch": "Multiply"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let before = render(&s);
    run(&mut s, "object.expand", json!({}));
    assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
    assert!(selected(&s).isolate, "the tiles' clip group isolates their blending");
}

#[test]
fn a_pattern_fill_that_lays_no_tiles_stays_live() {
    // A 0.1 pt tile over a 160 pt square needs more instances than a pattern lays.
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
    run(&mut s, "pattern.options", json!({"name": "Dots", "width": 0.1, "height": 0.1}));
    // Fill alone changes nothing, and the live rectangle is left as it was.
    let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
    assert_eq!(error.to_string(), crate::cmd::expand::TILES_OVER_LIMIT);
    assert!(matches!(node(&s, id).kind, NodeKind::Path { live: Some(_), .. }));
    let out = run(&mut s, "object.expand", json!({}));
    assert_eq!(out["warningDetails"], json!([crate::cmd::expand::TILES_LEFT]));
    let n = selected(&s);
    assert!(matches!(n.kind, NodeKind::Path { live: None, .. }), "Object still expands the rectangle");
    assert!(matches!(n.appearance.fill_paint(), Paint::Pattern { .. }), "the fill is kept");
    // A pattern scaled by 1e-20 covers the square with more tile positions than can be counted.
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), false);
    run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [1e-20, 0, 0, 1e-20, 0, 0]}));
    let error = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
    assert_eq!(error.to_string(), crate::cmd::expand::TILES_OVER_LIMIT);
    assert!(matches!(node(&s, id).appearance.fill_paint(), Paint::Pattern { .. }), "the fill is kept");
}

/// The tiles of a stretched pattern keep the corners of a live rectangle in it as the canvas draws them:
/// stretched with the pattern.
#[test]
fn a_stretched_pattern_expands_with_stretched_corners() {
    let mut s = session();
    let id = pattern_rect(&mut s, Rect::new(20.0, 20.0, 140.0, 100.0), false);
    let shape = vectorcraft_doc::LiveShape::Rectangle {
        w: 10.0,
        h: 8.0,
        radii: [2.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: Default::default(),
    };
    let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut card = Node::path(NodeId(0), shape.to_path(), red);
    let NodeKind::Path { live, .. } = &mut card.kind else { panic!("not a path") };
    *live = Some(Box::new(shape));
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.patterns.iter_mut().find(|p| p.name == "Dots").unwrap().art = vec![std::sync::Arc::new(card)];
    run(&mut s, "pattern.transform", json!({"ids": [id.0], "matrix": [3, 0, 0, 1, 0, 0]}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
    let g = selected(&s);
    let (_, tiles) = clip_parts(&g);
    let mut corners = vec![];
    for tile in tiles {
        tile.walk(&mut |n| {
            if let Some(path) = n.path_data() {
                assert!(n.live_shape().is_none(), "the shape would cut circular corners");
                let anchors = &path.subpaths[0].anchors;
                let corner = anchors[2].p - anchors[1].p;
                corners.push((corner.x.abs(), corner.y.abs()));
            }
        });
    }
    assert!(!corners.is_empty(), "the tiles hold the rectangle");
    assert!(corners.iter().all(|(w, h)| (w - 6.0).abs() < 1e-6 && (h - 2.0).abs() < 1e-6), "{corners:?}");
}

#[test]
fn type_filled_with_a_pattern_expands_to_outlines_holding_the_tiles() {
    let mut s = session();
    pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), false);
    run(&mut s, "edit.clear", json!({}));
    let t = run(&mut s, "text.create", json!({"x": 50, "y": 100, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "paint.setFill", json!({"swatch": "Dots"}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["fill"], json!(true));
    run(&mut s, "object.expand", json!({}));
    let (mut clips, mut patterns) = (0, 0);
    for id in s.doc().unwrap().selection.objects.clone() {
        node(&s, id).walk(&mut |n| {
            clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. }));
            patterns += n.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Pattern { .. })).count();
        });
    }
    assert!(clips > 0 && patterns == 0, "{clips} clip groups, {patterns} pattern paints left");
}

#[test]
fn an_expanded_pattern_fill_keeps_its_transparency_and_the_stroke_on_top() {
    let mut s = session();
    pattern_rect(&mut s, Rect::new(25.0, 25.0, 85.0, 65.0), true);
    // [Fill (pattern), Stroke, Fill (green, on top)], the pattern fill at 50% in Multiply.
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "paint.setFill", json!({"item": 2, "color": "#00ff00"}));
    run(&mut s, "transparency.set", json!({"item": 2, "opacity": 30}));
    run(&mut s, "transparency.set", json!({"item": 0, "opacity": 50, "blend": "multiply"}));
    let before = render(&s);
    run(&mut s, "object.expand", json!({"stroke": false}));
    let g = selected(&s);
    let NodeKind::Group { children, clip: false } = &g.kind else { panic!("{:?}", g.kind) };
    assert_eq!(children.len(), 2);
    assert_eq!((children[0].opacity, children[0].blend), (0.5, BlendMode::Multiply));
    assert_eq!(clip_parts(&children[0]).1.len(), 12);
    // The stroke and the top fill stay on a copy above, in paint order.
    let items = &children[1].appearance.items;
    assert_eq!(items.len(), 2);
    assert_eq!(children[1].appearance.stroke_paint().color().unwrap().to_hex(), "#0000ff");
    assert!(matches!(&items[1], AppearanceItem::Fill(f) if f.paint.color().unwrap().to_hex() == "#00ff00"));
    assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
    // Stroke on as well: the stroke becomes a filled outline over the tiles.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "object.expand", json!({}));
    let g = selected(&s);
    let NodeKind::Group { children, clip: false } = &g.kind else { panic!("{:?}", g.kind) };
    assert_eq!(clip_parts(&children[0]).1.len(), 12);
    assert_eq!(fill_color(&children[1]).to_hex(), "#0000ff", "the stroke became a filled outline");
}

#[test]
fn a_gradient_that_cannot_be_expanded_leaves_the_object_as_it_was() {
    // A freeform gradient on a path of one anchor has no outline to shape a mesh to.
    for mut s in [session(), cmyk_session()] {
        let id = NodeId(run(&mut s, "path.create", json!({"anchors": [{"x": 50, "y": 50}]}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "paint.setFill", json!({"gradient": {"kind": "freeform"}, "keepModel": true}));
        let before = node(&s, id);
        assert!(s.execute("object.expand", &json!({"object": false, "stroke": false})).is_err(), "nothing to expand");
        assert_eq!(node(&s, id), before);
    }
}

#[test]
fn create_gradient_mesh_takes_its_colours_from_the_gradient() {
    let mut s = session();
    let id = gradient_rect(&mut s, Rect::new(0.0, 0.0, 100.0, 50.0), white_black(), false);
    run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 2}));
    let NodeKind::Mesh(m) = &node(&s, id).kind else { panic!() };
    let hex = |r: usize, c: usize| m.points[m.idx(r, c)].color.to_hex();
    for r in 0..=1 {
        assert_eq!(hex(r, 0), "#ffffff", "left column white");
        assert_eq!(hex(r, 2), "#000000", "right column black");
        assert_eq!(hex(r, 1), "#808080", "middle grey");
    }
    // A solid fill still gives one colour, the highlight still lightens.
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 50}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "object.mesh.create", json!({"rows": 2, "cols": 2, "appearance": "center", "highlight": 100}));
    let NodeKind::Mesh(m) = &node(&s, id).kind else { panic!() };
    assert_eq!(m.points[m.idx(0, 0)].color.to_hex(), "#ff0000");
    assert_eq!(m.points[m.idx(1, 1)].color.to_hex(), "#ffffff");
}

#[test]
fn create_gradient_mesh_keeps_the_inks_of_freeform_points() {
    let mut s = session();
    let one = json!({"c": 0.5, "m": 0.2, "y": 0.0, "k": 0.1});
    let id = freeform_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), [one.clone(), one.clone(), one.clone(), one]);
    run(&mut s, "object.mesh.create", json!({"rows": 2, "cols": 2}));
    let NodeKind::Mesh(m) = &node(&s, id).kind else { panic!() };
    for p in &m.points {
        assert!(close_inks(inks(p.color), [0.5, 0.2, 0.0, 0.1]), "{:?}", p.color);
    }
}

/// In a CMYK document, Create Gradient Mesh mixes freeform points in different models as inks, as
/// the canvas draws them: cyan and a Gray (black ink) give mesh points of cyan and black ink only,
/// with both inks in the middle.
#[test]
fn create_gradient_mesh_mixes_points_in_different_models_as_inks() {
    let mut s = cmyk_session();
    let (cyan, gray) = (json!({"c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0}), json!({"gray": 0.5}));
    let id = freeform_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), [cyan.clone(), cyan, gray.clone(), gray]);
    run(&mut s, "object.mesh.create", json!({"rows": 2, "cols": 2}));
    let NodeKind::Mesh(m) = &node(&s, id).kind else { panic!() };
    assert!(!m.points.is_empty());
    let mixed = m.points.iter().map(|p| inks(p.color)).filter(|[c, _, _, k]| *c > 0.05 && *k > 0.05).count();
    assert!(mixed > 0, "a point between cyan and the Gray carries both inks");
    for p in &m.points {
        let [_, m, y, _] = inks(p.color);
        assert!(m.abs() < 1e-5 && y.abs() < 1e-5, "{:?}", p.color);
    }
}

#[test]
fn expanded_colours_keep_the_stops_colour_model() {
    let mut s = session();
    let gr = json!({"kind": "linear", "stops": [{"offset": 0, "color": {"c": 1, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 1, "y": 0, "k": 0}}]});
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 120.0), gr, false);
    run(&mut s, "object.expand", json!({"steps": 4}));
    let g = selected(&s);
    let (_, strips) = clip_parts(&g);
    let Color::Cmyk { c, m, .. } = fill_color(strips[1]) else { panic!("CMYK strip expected: {:?}", fill_color(strips[1])) };
    assert!((c - 0.625).abs() < 1e-5 && (m - 0.375).abs() < 1e-5, "interpolated in CMYK: {c} {m}");
}

/// A new 200 × 200 CMYK document.
fn cmyk_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s
}

/// The selection's freeform gradient expanded: the mesh's colors, after checking that it draws
/// within `most` (mean channel difference) of the gradient.
fn expanded(s: &mut Session, most: f64) -> Vec<Color> {
    let before = render(s);
    run(s, "object.expand", json!({}));
    let diff = mean_diff(&before, &render(s));
    assert!(diff < most, "looks the same: {diff}");
    let NodeKind::Mesh(m) = selected(s).kind else { panic!("a mesh: {:?}", selected(s).kind) };
    m.points.into_iter().map(|p| p.color).collect()
}

/// Cyan and black points mix as inks: cyan and black only, adding up to one. The gradient and the
/// mesh both mix inks, so the two draw alike.
fn cyan_and_black_points_expand_as_they_draw(mut s: Session) {
    let (cyan, black) = (json!({"c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0}), json!({"c": 0.0, "m": 0.0, "y": 0.0, "k": 1.0}));
    freeform_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), [cyan.clone(), cyan, black.clone(), black]);
    for c in expanded(&mut s, 2.5) {
        let [c, m, y, k] = inks(c);
        assert!(m.abs() < 1e-5 && y.abs() < 1e-5 && (c + k - 1.0).abs() < 1e-5, "C{c} M{m} Y{y} K{k}");
    }
}

#[test]
fn cyan_and_black_freeform_points_expand_as_they_draw_in_an_rgb_document() {
    cyan_and_black_points_expand_as_they_draw(session());
}

#[test]
fn cyan_and_black_freeform_points_expand_as_they_draw_in_a_cmyk_document() {
    cyan_and_black_points_expand_as_they_draw(cmyk_session());
}

#[test]
fn a_freeform_gradient_expands_with_the_inks_of_its_points() {
    let ink = |c: f32, m: f32, y: f32, k: f32| json!({"c": c, "m": m, "y": y, "k": k});
    // Points of one ink set give every mesh point that ink set.
    let mut s = session();
    let one = ink(0.5, 0.2, 0.0, 0.1);
    freeform_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), [one.clone(), one.clone(), one.clone(), one]);
    for c in expanded(&mut s, 1.0) {
        assert!(close_inks(inks(c), [0.5, 0.2, 0.0, 0.1]), "{c:?}");
    }
    // Points in different models in a CMYK document mix as inks, as the canvas draws them: cyan and
    // a Gray (black ink) give cyan and black ink only.
    let (cyan, gray) = (ink(1.0, 0.0, 0.0, 0.0), json!({"gray": 0.5}));
    let mut s = cmyk_session();
    freeform_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), [cyan.clone(), cyan, gray.clone(), gray]);
    for c in expanded(&mut s, 2.5) {
        let [_, m, y, _] = inks(c);
        assert!(m.abs() < 1e-5 && y.abs() < 1e-5, "{c:?}");
    }
}

/// Shared RGB and Lab points keep their authoring model, including in a CMYK document.
#[test]
fn freeform_points_in_a_shared_model_expand_as_the_canvas_draws_them() {
    let parts = |c: Color| match c {
        Color::Rgb { r, g, b } => [r, g, b],
        Color::Lab { l, a, b } => [l, a, b],
        c => panic!("an RGB or Lab color expected: {c:?}"),
    };
    for cmyk in [false, true] {
        for (a, b) in [(Color::rgb(0.1, 0.8, 0.9), Color::rgb(0.9, 0.2, 0.1)), (Color::lab(60.0, -30.0, -20.0), Color::lab(45.0, 50.0, 30.0))] {
            for create in [false, true] {
                let mut s = if cmyk { cmyk_session() } else { session() };
                let id = gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 180.0), json!({"kind": "freeform"}), false);
                for (i, color) in [a, a, b, b].into_iter().enumerate() {
                    run(&mut s, "paint.freeform.setPoint", json!({"index": i, "color": color, "keepModel": true, "stroke": false}));
                }
                let before = render(&s);
                if create {
                    run(&mut s, "object.mesh.create", json!({"rows": 16, "cols": 16}));
                } else {
                    run(&mut s, "object.expand", json!({}));
                }
                let result = if create { node(&s, id) } else { selected(&s) };
                let NodeKind::Mesh(m) = &result.kind else { panic!("a mesh: {:?}", result.kind) };
                assert!(!m.points.is_empty());
                for p in &m.points {
                    assert_eq!(p.color.model(), a.model(), "shared authoring model");
                    for ((v, a), b) in parts(p.color).into_iter().zip(parts(a)).zip(parts(b)) {
                        assert!(v >= a.min(b) - 1e-5 && v <= a.max(b) + 1e-5, "a mix between the sources: {:?}", p.color);
                    }
                }
                let diff = mean_diff(&before, &render(&s));
                assert!(diff < 2.5, "{a:?}, cmyk={cmyk}, create={create}: mean channel difference {diff}");
            }
        }
    }
}

/// A CMYK document with a selected rectangle filled with a linear gradient through `stops`, RGB
/// stops kept as RGB.
fn cmyk_gradient(stops: Value) -> (Session, NodeId) {
    let mut s = cmyk_session();
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 140, "height": 120}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}, "keepModel": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    (s, NodeId(id))
}

fn cyan_to_rgb_red() -> Value {
    json!([{"offset": 0, "color": {"c": 1, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": "#ff0000"}])
}

/// Native stops with an off-center midpoint expand to inks: black alone between two grays.
#[test]
fn native_gradient_midpoints_expand_as_the_canvas_draws_them() {
    for (a, b) in [(json!({"c": 1, "m": 0, "y": 0, "k": 0}), json!({"c": 0, "m": 0, "y": 0, "k": 1})), (json!({"gray": 0}), json!({"gray": 1}))] {
        for command in ["objects", "mesh", "create"] {
            let (mut s, id) = cmyk_gradient(json!([{"offset": 0, "midpoint": 0.3, "color": a}, {"offset": 1, "color": b}]));
            let check = |c: Color| {
                if a.get("gray").is_some() {
                    assert!(c.black_ink().is_some(), "{command}: black ink alone between two grays, not {c:?}");
                } else {
                    inks(c);
                }
            };
            let before = render(&s);
            match command {
                "objects" => {
                    run(&mut s, "object.expand", json!({"steps": 255}));
                }
                "mesh" => {
                    run(&mut s, "object.expand", json!({"gradient": "mesh"}));
                }
                _ => {
                    run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 16}));
                }
            }
            let diff = mean_diff(&before, &render(&s));
            let limit = if command == "objects" { 0.5 } else { 1.5 };
            assert!(diff < limit, "{a}, {command}: mean channel difference {diff}");
            let result = if command == "create" { node(&s, id) } else { selected(&s) };
            if command == "objects" {
                let (_, strips) = clip_parts(&result);
                assert!(!strips.is_empty());
                for strip in strips {
                    check(fill_color(strip));
                }
            } else {
                let mesh = if command == "create" { &result } else { clip_parts(&result).1[0] };
                let NodeKind::Mesh(m) = &mesh.kind else { panic!("a mesh: {:?}", mesh.kind) };
                assert!(!m.points.is_empty());
                for p in &m.points {
                    check(p.color);
                }
            }
        }
    }
}

/// A midpoint outside 0.01..=0.99, as a file can hold it, expands to a mesh column where the canvas
/// draws the two stops mixed half and half.
#[test]
fn a_midpoint_out_of_range_expands_to_a_mesh_column_where_it_is_drawn() {
    for (midpoint, x) in [(0.0, 41.2), (1.0, 158.8)] {
        let mut s = session();
        let stops = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]});
        let id = gradient_rect(&mut s, Rect::new(40.0, 70.0, 160.0, 130.0), stops, false);
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let Paint::Gradient(mut g) = n.appearance.fill_paint().clone() else { panic!("a gradient fill") };
        g.gradient.stops[0].midpoint = midpoint;
        n.appearance.set_fill(Paint::Gradient(g));
        run(&mut s, "object.expand", json!({"gradient": "mesh"}));
        let g = selected(&s);
        let (_, content) = clip_parts(&g);
        let NodeKind::Mesh(m) = &content[0].kind else { panic!("a mesh: {:?}", content[0].kind) };
        let column: Vec<_> = m.points.iter().filter(|p| (p.p.x - x).abs() < 1e-3).collect();
        assert_eq!(column.len(), 2, "midpoint {midpoint}: a column at {x}: {:?}", m.points);
        assert!(column.iter().all(|p| (p.color.to_rgb()[0] - 0.5).abs() < 0.01), "midpoint {midpoint}: {column:?}");
    }
}

/// A Perceptual or hue gradient's stops and midpoints are on its curve already: the mesh has one
/// column at each, not two in one place.
#[test]
fn a_curved_gradient_expands_to_a_mesh_with_one_column_at_each_place() {
    for method in ["perceptual", "hue-clockwise"] {
        for midpoint in [0.0, 0.3, 1.0] {
            let mut s = session();
            let stops = json!([{"offset": 0, "color": "#2050f0"}, {"offset": 0.5, "color": "#f5d020"}, {"offset": 1, "color": "#c02040"}]);
            let id = gradient_rect(&mut s, Rect::new(40.0, 70.0, 160.0, 130.0), json!({"kind": "linear", "method": method, "stops": stops}), false);
            let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
            let Paint::Gradient(mut g) = n.appearance.fill_paint().clone() else { panic!("a gradient fill") };
            g.gradient.stops[0].midpoint = midpoint;
            n.appearance.set_fill(Paint::Gradient(g));
            run(&mut s, "object.expand", json!({"gradient": "mesh"}));
            let g = selected(&s);
            let (_, content) = clip_parts(&g);
            let NodeKind::Mesh(m) = &content[0].kind else { panic!("a mesh: {:?}", content[0].kind) };
            let xs: Vec<f64> = (0..=m.cols as usize).map(|c| m.points[m.idx(0, c)].p.x).collect();
            assert!(xs.len() > 4, "{method}, midpoint {midpoint}: columns along the curve, {xs:?}");
            assert!(xs.is_sorted_by(|a, b| b - a > 1e-6), "{method}, midpoint {midpoint}: {xs:?}");
        }
    }
}

#[test]
fn a_gradient_with_rgb_stops_expands_as_its_inks_draw_in_a_cmyk_document() {
    let (mut s, _) = cmyk_gradient(cyan_to_rgb_red());
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 255}));
    let diff = mean_diff(&before, &render(&s));
    assert!(diff < 0.5, "the strips draw as the gradient did: {diff}");
    let g = selected(&s);
    let (_, strips) = clip_parts(&g);
    for strip in strips {
        inks(fill_color(strip));
    }
}

#[test]
fn a_cyan_to_gray_gradient_expands_to_a_mesh_as_its_inks_draw_in_a_cmyk_document() {
    let stops = json!([{"offset": 0, "color": {"c": 1, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"gray": 0.6}}]);
    let (mut s, _) = cmyk_gradient(stops);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"gradient": "mesh"}));
    let diff = mean_diff(&before, &render(&s));
    assert!(diff < 1.5, "the mesh draws as the gradient did: {diff}");
    let g = selected(&s);
    let (_, content) = clip_parts(&g);
    let NodeKind::Mesh(m) = &content[0].kind else { panic!("a mesh: {:?}", content[0].kind) };
    for p in &m.points {
        let [_, m, y, _] = inks(p.color);
        assert!(m.abs() < 1e-5 && y.abs() < 1e-5, "cyan and black ink only: {:?}", p.color);
    }
}

#[test]
fn create_gradient_mesh_takes_a_mixed_gradient_as_its_inks_draw_in_a_cmyk_document() {
    let (mut s, id) = cmyk_gradient(cyan_to_rgb_red());
    let before = render(&s);
    run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 16}));
    let diff = mean_diff(&before, &render(&s));
    assert!(diff < 1.5, "the mesh draws as the gradient did: {diff}");
    let NodeKind::Mesh(m) = &node(&s, id).kind else { panic!("a mesh: {:?}", node(&s, id).kind) };
    for p in &m.points {
        inks(p.color);
    }
}

#[test]
fn a_hue_gradient_of_cmyk_stops_expands_to_inks_in_a_cmyk_document() {
    let mut s = cmyk_session();
    let stops = json!([{"offset": 0, "color": {"c": 1, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 1, "y": 0, "k": 0}}]);
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 160.0, 140.0), json!({"kind": "linear", "method": "hue-clockwise", "stops": stops}), false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 255}));
    let diff = mean_diff(&before, &render(&s));
    assert!(diff < 0.5, "the strips draw as the gradient did: {diff}");
    let g = selected(&s);
    let (_, strips) = clip_parts(&g);
    assert_eq!(strips.len(), 255);
    for strip in strips {
        inks(fill_color(strip));
    }
}

/// In an RGB document the canvas mixes the stops' display colors, and the strips are those mixes,
/// in display RGB.
#[test]
fn a_gradient_with_rgb_stops_expands_to_display_mixes_in_an_rgb_document() {
    let mut s = session();
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 160.0, 140.0), json!({"kind": "linear", "stops": cyan_to_rgb_red()}), false);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"steps": 255}));
    let diff = mean_diff(&before, &render(&s));
    assert!(diff < 0.5, "the strips draw as the gradient did: {diff}");
    let g = selected(&s);
    let (_, strips) = clip_parts(&g);
    assert_eq!(strips.len(), 255);
    assert!(strips.iter().all(|n| matches!(fill_color(n), Color::Rgb { .. })), "mixed in display RGB");
}

#[test]
fn fill_off_leaves_the_fill_live_and_stroke_off_keeps_the_stroke() {
    // Fill unchecked: the stroke is outlined, the gradient fill stays a gradient.
    let mut s = session();
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 120.0), white_black(), true);
    run(&mut s, "object.expand", json!({"fill": false}));
    let g = selected(&s);
    let NodeKind::Group { children, clip: false } = &g.kind else { panic!("fill + outlined stroke group: {:?}", g.kind) };
    assert_eq!(children.len(), 2);
    assert!(matches!(children[0].appearance.fill_paint(), Paint::Gradient(_)), "the fill is still live");
    assert_eq!(fill_color(&children[1]).to_hex(), "#0000ff", "the stroke became a filled outline");
    // Stroke unchecked: the gradient is expanded and the stroke stays a stroke on a copy above.
    let mut s = session();
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 120.0), white_black(), true);
    let before = render(&s);
    run(&mut s, "object.expand", json!({"stroke": false, "steps": 255}));
    let g = selected(&s);
    let NodeKind::Group { children, clip: false } = &g.kind else { panic!("{:?}", g.kind) };
    assert_eq!(clip_parts(&children[0]).1.len(), 255);
    assert_eq!(children[1].appearance.stroke_paint().color().unwrap().to_hex(), "#0000ff");
    assert!(children[1].appearance.fill_paint().is_none());
    assert_eq!(differing(&before, &render(&s), 2), 0, "looks the same");
}

#[test]
fn defaults_match_the_dialog_and_info_tells_what_applies() {
    let mut s = session();
    gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 120.0), white_black(), true);
    assert_eq!(
        run(&mut s, "object.expand.info", json!({})),
        json!({"object": true, "fill": true, "stroke": true, "gradient": true, "appearance": false})
    );
    let r = run(&mut s, "object.expand", json!({}));
    assert_eq!(r["ids"].as_array().unwrap().len(), 1);
    // Object, Fill and Stroke on; 255 objects: the live rectangle, its stroke and its gradient.
    let g = selected(&s);
    let NodeKind::Group { children, .. } = &g.kind else { panic!("{:?}", g.kind) };
    let (clip, strips) = clip_parts(&children[0]);
    assert!(matches!(clip.kind, NodeKind::Path { live: None, .. }));
    assert_eq!(strips.len(), 255);
    assert!(children[1].appearance.stroke_paint().is_none(), "outlined stroke");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Expand");
    assert_eq!(
        run(&mut s, "object.expand.info", json!({})),
        json!({"object": false, "fill": false, "stroke": false, "gradient": false, "appearance": false})
    );
    assert!(s.execute("object.expand", &json!({})).is_err(), "nothing left to expand");
    // Bad options are refused before anything changes.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.execute("object.expand", &json!({"gradient": "rings"})).is_err());
    assert!(s.execute("object.expand", &json!({"steps": 0})).is_err());
    assert!(matches!(selected(&s).kind, NodeKind::Path { live: Some(_), .. }));
}

/// Expand refuses an option of the wrong type with an error naming it, and leaves the art, the
/// selection and the undo history as they were. Null counts as an option left out, which keeps its
/// default.
#[test]
fn expand_refuses_an_option_of_the_wrong_type() {
    let mut s = session();
    let id = gradient_rect(&mut s, Rect::new(20.0, 20.0, 180.0, 120.0), white_black(), true);
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.revision, st.history.undo.len(), st.history.redo.len(), st.selection.objects.clone())
    };
    let before = (state(&s), node(&s, id));
    let switch = |k: &str| format!("`{k}` must be true or false");
    for (p, want) in [
        (json!({"object": "yes"}), switch("object")),
        (json!({"object": 0}), switch("object")),
        (json!({"fill": "false"}), switch("fill")),
        (json!({"stroke": 1}), switch("stroke")),
        (json!({"gradient": 3}), "`gradient` must be a string".to_string()),
        (json!({"gradient": true}), "`gradient` must be a string".to_string()),
        (json!({"steps": "16"}), "`steps` must be a number, not \"16\"".to_string()),
        (json!({"steps": [16]}), "`steps` must be a number, not [16]".to_string()),
        (json!({"object": null}), "`object` must be true or false".to_string()),
        (json!({"steps": null}), "`steps` must be a number, not null".to_string()),
    ] {
        let r = s.execute("object.expand", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{p}: {r:?}");
        assert_eq!((state(&s), node(&s, id)), before, "{p}");
    }
    // Options left out take their defaults: Object, Fill and Stroke on, 255 solid strips.
    run(&mut s, "object.expand", json!({}));
    let g = selected(&s);
    let NodeKind::Group { children, .. } = &g.kind else { panic!("{:?}", g.kind) };
    let (clip, strips) = clip_parts(&children[0]);
    assert!(matches!(clip.kind, NodeKind::Path { live: None, .. }));
    assert_eq!(strips.len(), 255);
    assert!(children[1].appearance.stroke_paint().is_none(), "outlined stroke");
}

/// A selected open line with a 2 pt black stroke, no fill and a Zig Zag effect (#3089).
fn zig_zag_line(s: &mut Session) -> NodeId {
    let id = NodeId(run(s, "path.create", json!({"d": "M 20 100 L 180 100"}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"none": true}));
    run(s, "paint.setStroke", json!({"color": "#000000"}));
    run(s, "stroke.set", json!({"weight": 2}));
    run(s, "effect.apply", json!({"effect": "distort.zigZag", "params": {"size": 10, "ridges": 6, "relative": false}}));
    id
}

#[test]
fn expand_info_says_when_expand_appearance_comes_first() {
    let mut s = session();
    zig_zag_line(&mut s);
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["appearance"], json!(true), "Zig Zag is an appearance attribute");
    // Expand Appearance bakes the zig-zag into the line, which keeps its stroke and gets no fill.
    run(&mut s, "effect.expandAppearance", json!({}));
    let line = selected(&s);
    assert!(matches!(line.kind, NodeKind::Path { .. }), "a path: {:?}", line.kind);
    assert!(line.path_data().unwrap().anchors().count() > 6, "the zig-zag is baked");
    assert!(line.appearance.effects.is_empty());
    assert!(!line.appearance.stroke_paint().is_none(), "still a stroked line");
    assert!(line.appearance.fill().is_none_or(|f| f.paint.is_none()), "no fill");
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["appearance"], json!(false));
    // Then Expand outlines the stroke into a filled shape.
    run(&mut s, "object.expand", json!({}));
    let outline = selected(&s);
    assert!(!outline.appearance.fill_paint().is_none(), "a filled outline");
    assert!(outline.appearance.stroke_paint().is_none());
}

/// The paths under `n` (itself included): (how many have a stroke, how many are filled black).
fn strokes_and_black_fills(n: &Node) -> (usize, usize) {
    let (mut stroked, mut black) = (0, 0);
    n.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            stroked += usize::from(!c.appearance.stroke_paint().is_none());
            black += usize::from(c.appearance.fill_paint() == Paint::solid(Color::BLACK));
        }
    });
    (stroked, black)
}

#[test]
fn object_expand_outlines_a_stroked_line_with_an_effect_in_one_step() {
    let mut s = session();
    zig_zag_line(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.expand", json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let n = selected(&s);
    assert!(n.appearance.effects.is_empty(), "the zig-zag is baked");
    assert_eq!(strokes_and_black_fills(&n), (0, 1), "the stroke is outlined: {n:?}");
}

#[test]
fn object_expand_outlines_the_stroke_a_groups_appearance_expands_to() {
    // A group of two red squares without strokes; the group has a black stroke and a Transform
    // effect of its own, so Stroke has nothing to outline until Expand Appearance has run.
    let mut s = session();
    let a = NodeId(run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].as_u64().unwrap());
    let b = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 20, "width": 40, "height": 40}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.group", json!({}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "weight": 2, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 50}}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["stroke"], json!(false), "no stroked path yet");
    run(&mut s, "object.expand", json!({}));
    let g = selected(&s);
    assert!(g.appearance.items.is_empty() && g.appearance.effects.is_empty(), "the appearance is expanded");
    let (stroked, black) = strokes_and_black_fills(&g);
    assert_eq!(stroked, 0, "no stroke is left: {g:?}");
    assert_eq!(black, 2, "each square's copy of the group's stroke is outlined: {g:?}");
}

#[test]
fn expand_info_counts_two_fills_but_not_a_plain_rectangle() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 60}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["appearance"], json!(false), "a basic appearance");
    run(&mut s, "appearance.addFill", json!({}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["appearance"], json!(true), "two fills");
}

/// A selected `rows` × `cols` gradient mesh on the square `r`, its points shading from dark to light along both sides.
fn mesh_square(s: &mut Session, r: Rect, rows: u32, cols: u32) -> NodeId {
    let id = run(s, "shape.rectangle", json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()}))["id"].as_u64().unwrap();
    run(s, "paint.setStroke", json!({"none": true}));
    run(s, "object.mesh.create", json!({"rows": rows, "cols": cols}));
    for row in 0..=rows {
        for col in 0..=cols {
            let color = format!("#{:02x}{:02x}80", col * 255 / cols, row * 255 / rows);
            run(s, "object.mesh.setPointColor", json!({"id": id, "index": row * (cols + 1) + col, "color": color}));
        }
    }
    NodeId(id)
}

/// How many gradient meshes the document holds.
fn meshes(s: &Session) -> usize {
    let mut count = 0;
    for layer in &s.doc().unwrap().doc.layers {
        layer.walk(&mut |c| count += usize::from(matches!(c.kind, NodeKind::Mesh(_))));
    }
    count
}

#[test]
fn object_expand_turns_a_mesh_into_flat_pieces_in_its_place() {
    let mut s = session();
    let below = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60}))["id"].as_u64().unwrap();
    let mesh = mesh_square(&mut s, Rect::new(40.0, 40.0, 160.0, 160.0), 3, 3);
    let above = run(&mut s, "shape.rectangle", json!({"x": 130, "y": 130, "width": 60, "height": 60}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [mesh.0]}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["object"], json!(true), "Object has the mesh to expand");
    assert!(crate::cmd::expand::has_expandable(&s));
    let place = s.doc().unwrap().doc.position(mesh).map(|(parent, index, _)| (parent, index));
    let before = render(&s);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.expand", json!({}));
    let g = node(&s, mesh);
    let NodeKind::Group { children, .. } = &g.kind else { panic!("a group of pieces: {:?}", g.kind) };
    assert!(children.len() > 9, "the shaded patches are cut into pieces: {}", children.len());
    for c in children {
        assert!(matches!(c.kind, NodeKind::Path { .. }), "{:?}", c.kind);
        assert!(matches!(c.appearance.fill_paint(), Paint::Solid { .. }), "a flat fill");
    }
    assert_eq!(meshes(&s), 0, "the mesh is gone");
    assert_eq!(s.doc().unwrap().doc.position(mesh).map(|(parent, index, _)| (parent, index)), place, "the group takes the mesh's place");
    for other in [below, above] {
        assert!(matches!(node(&s, NodeId(other)).kind, NodeKind::Path { .. }), "the unselected objects stay as they are");
    }
    assert_eq!(s.doc().unwrap().selection.objects, vec![mesh]);
    let after = render(&s);
    // Inside the mesh's square the pieces paint what the mesh painted; the canvas draws a live mesh's
    // edge pixels a little wider than its outline, so the band of pixels on the outline is left out.
    let off = (42..158u32)
        .flat_map(|y| (42..158u32).map(move |x| (x, y)))
        .filter(|&(x, y)| before.pixel(x, y).iter().zip(after.pixel(x, y)).any(|(p, q)| p.abs_diff(q) > 24))
        .count();
    assert_eq!(off, 0, "the expanded pieces paint the mesh's colors");
    assert!(mean_diff(&before, &after) < 1.5, "{}", mean_diff(&before, &after));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert!(matches!(node(&s, mesh).kind, NodeKind::Mesh(_)), "undo brings the mesh back");
}

#[test]
fn object_expand_covers_the_seams_of_an_opaque_mesh() {
    let mut s = session();
    let bounds = Rect::from_origin_size((40.3, 40.7), (101.3, 101.3));
    mesh_square(&mut s, bounds, 1, 1);
    let before = render(&s);
    run(&mut s, "object.expand", json!({}));
    assert_eq!(meshes(&s), 0);
    let after = render(&s);
    let inside = bounds.inflate(-2.0, -2.0);
    let columns = inside.x0.ceil() as u32..inside.x1.floor() as u32;
    let rows = inside.y0.ceil() as u32..inside.y1.floor() as u32;
    assert!(!columns.is_empty() && !rows.is_empty(), "sampled mesh interior contains pixels");
    for y in rows {
        for x in columns.clone() {
            let (live, expanded) = (before.pixel(x, y), after.pixel(x, y));
            let worst = live.into_iter().zip(expanded).map(|(a, b)| a.abs_diff(b)).max().expect("a pixel has four channels");
            assert!(worst <= 24, "pixel ({x}, {y}): largest channel difference {worst}, {live:?} vs {expanded:?}");
        }
    }
}

fn assert_mesh_expands_without_new_knockout(command: &str) {
    let render_mesh = |command, knockout| {
        let mut s = session();
        let mesh = mesh_square(&mut s, Rect::new(40.0, 40.0, 160.0, 160.0), 1, 2);
        // The translucent second patch folds back over the first. Its pieces should composite
        // over the first patch without erasing any of it.
        for (index, y) in [(2, 40.0), (5, 160.0)] {
            run(&mut s, "object.mesh.movePoint", json!({"id": mesh.0, "index": index, "x": 70.0, "y": y}));
        }
        run(&mut s, "object.mesh.setPointColor", json!({"id": mesh.0, "points": [0, 1, 2, 3, 4, 5], "opacity": 0.45}));
        run(&mut s, "object.setProps", json!({"id": mesh.0, "knockout": knockout}));
        assert!(!node(&s, mesh).knocks_out(false), "the live mesh is a leaf");
        let before = render(&s);
        run(&mut s, command, json!({}));
        let expanded = node(&s, mesh);
        assert!(matches!(expanded.kind, NodeKind::Group { .. }));
        (before, render(&s), expanded.knocks_out(false))
    };

    let (mesh_neutral, expanded_neutral, _) = render_mesh(command, "neutral");
    let (mesh_on, expanded_on, pieces_knock_out) = render_mesh(command, "on");
    assert_eq!(differing(&mesh_neutral, &mesh_on, 0), 0, "knockout is inert on the live mesh");
    assert_eq!(differing(&expanded_neutral, &expanded_on, 0), 0, "{command} should preserve compositing");
    assert!(!pieces_knock_out, "{command} must not activate an inert knockout flag");
}

#[test]
fn object_expand_does_not_enable_knockout_between_mesh_pieces() {
    assert_mesh_expands_without_new_knockout("object.expand");
}

#[test]
fn expand_gradient_mesh_does_not_enable_knockout_between_its_pieces() {
    assert_mesh_expands_without_new_knockout("object.mesh.expand");
}

#[test]
fn object_expand_keeps_the_middle_of_a_wrapping_mesh_covered() {
    let mut s = session();
    let text = NodeId(
        run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Area type", "area": {"width": 180, "height": 180}}))["id"].as_u64().unwrap(),
    );
    let bounds = Rect::new(40.0, 40.0, 160.0, 160.0);
    let mesh = mesh_square(&mut s, bounds, 1, 1);
    run(&mut s, "object.textWrap.make", json!({"offset": 0}));
    run(&mut s, "select.set", json!({"ids": [mesh.0]}));
    run(&mut s, "object.expand", json!({}));

    let NodeKind::Text(t) = node(&s, text).kind else { panic!("expected area type") };
    let [wrap] = t.wrap.as_slice() else { panic!("expected one wrap shape") };
    assert!(wrap.path.subpaths.len() > 1, "the wrap shape follows the group's pieces");
    // Sample inside a quad near the middle, where overlap from the left and above would cancel.
    let p = bounds.center() + craft_geom::Vec2::new(bounds.width() / 16.0, bounds.height() / 16.0);
    assert!(craft_geom::hit::fill_contains(&wrap.path.to_bezpath(), craft_geom::FillRule::EvenOdd, t.xf.inverse() * p));
}

#[test]
fn object_expand_reaches_meshes_in_groups_and_blends() {
    let mut s = session();
    let a = mesh_square(&mut s, Rect::new(10.0, 10.0, 40.0, 40.0), 1, 1);
    let b = mesh_square(&mut s, Rect::new(150.0, 10.0, 180.0, 40.0), 1, 1);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let blend = run(&mut s, "object.blend.make", json!({"steps": 2}))["id"].as_u64().unwrap();
    let c = mesh_square(&mut s, Rect::new(60.0, 100.0, 140.0, 180.0), 2, 2);
    let path = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 120, "width": 30, "height": 30}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [c.0, path]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [blend, group]}));
    assert!(meshes(&s) >= 3);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.expand", json!({}));
    assert_eq!(meshes(&s), 0, "the blend's steps and the grouped mesh are expanded too");
    assert!(matches!(node(&s, c).kind, NodeKind::Group { .. }), "the grouped mesh keeps its id");
    let steps = node(&s, NodeId(blend));
    let steps = steps.children().expect("the blend became a group");
    assert_eq!(steps.len(), 4, "both keys and two steps");
    assert!(steps.iter().all(|n| n.children().is_some_and(|c| !c.is_empty())), "each a group of pieces");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
}

#[test]
fn object_expand_reaches_meshes_in_repeats_and_envelopes() {
    for (command, params, copies) in
        [("object.repeat.radial", json!({"instances": 3, "radius": 45}), 3), ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 25}), 1)]
    {
        let mut s = session();
        mesh_square(&mut s, Rect::new(70.0, 70.0, 120.0, 120.0), 1, 1);
        let root = NodeId(run(&mut s, command, params)["id"].as_u64().unwrap());
        assert_eq!(meshes(&s), 1, "{command} keeps a live mesh as its source");
        run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
        let expanded = node(&s, root);
        assert_eq!(expanded.children().unwrap().len(), copies, "{command}");
        let mut filled_paths = 0;
        expanded.walk(&mut |child| {
            if matches!(child.kind, NodeKind::Path { .. }) && matches!(child.appearance.fill_paint(), Paint::Solid { .. }) {
                filled_paths += 1;
            }
        });
        assert!(filled_paths > copies, "{command} preserves the mesh artwork as flat pieces");
        assert_eq!(meshes(&s), 0, "{command}");
    }
}

#[test]
fn object_expand_without_object_leaves_a_mesh() {
    let mut s = session();
    let path = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 120, "width": 30, "height": 30}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    let mesh = mesh_square(&mut s, Rect::new(60.0, 100.0, 140.0, 180.0), 1, 1);
    run(&mut s, "select.set", json!({"ids": [path, mesh.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.expand", json!({"object": false, "stroke": true}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "the path's stroke was expanded");
    assert!(matches!(node(&s, mesh).kind, NodeKind::Mesh(_)));
}
