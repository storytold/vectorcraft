//! Save As › `.ai` with `aiVersion: "7"`: legacy `.ai` files of version 7, one per artboard, that open with
//! their layers and groups (#868).

use serde_json::{Value, json};

use crate::*;

include!("support/legacy_ai.rs");

#[test]
fn a_stroke_too_complex_to_expand_is_noted() {
    use crate::cmd::effectcmd::{STROKES_LEFT, tests::path_with_a_missing_brush};

    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();

    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();

    assert!(warnings(&r).iter().any(|w| w == STROKES_LEFT), "{r}");
}

#[test]
fn a_colorized_grayscale_image_pattern_fill_is_expanded() {
    let mut s = colorized_pattern_over_blue();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let keys = crate::cmd::flatten::see_through_images(d);
    assert!(keys.is_empty());
    let layer = d.layers[0].id;
    assert_eq!(crate::cmd::expand::expand_transparent_image_patterns(d, layer, &keys, &|_, _| true).unwrap(), 1);
    let mut patterns = 0;
    let mut tile_images = 0;
    d.walk(|n| {
        patterns += n
            .appearance
            .items
            .iter()
            .filter(
                |i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(f) if matches!(f.paint, vectorcraft_color::Paint::Pattern { .. })),
            )
            .count();
        tile_images += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
    });
    assert_eq!(patterns, 0);
    assert!(tile_images > 0);
}

/// Copies of a half transparent pattern fill, made by a Transform effect, expand one by one: where two of
/// them overlap, the image in the tiles paints twice, as on the canvas.
#[test]
fn copies_of_a_colorized_image_pattern_fill_expand_one_by_one() {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let n = d.node_mut(square).unwrap();
    for item in &mut n.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Fill(fill) = item {
            fill.opacity = 0.5;
        }
    }
    let params = json!({"moveH": 24, "copies": 1});
    n.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
    // In the middle of two red squares of the pattern: under the first copy alone, and under both.
    let colors = |d: &vectorcraft_doc::Document| [colour_at(d, 56.0, 56.0), colour_at(d, 88.0, 56.0)];
    let before = colors(d);
    assert!(before[1][0] > before[0][0] + 40, "the copies overlap: {before:?}");
    let layer = d.layers[0].id;

    assert_eq!(crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap(), 1);

    let after = colors(d);
    let off = before.as_flattened().iter().zip(after.as_flattened()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(off <= 4, "before {before:?}, after {after:?}");
}

/// #3666: expanding the transparent image patterns of a shape with two pattern fills expands only
/// the fill that paints a transparent image; the opaque image pattern stays a pattern fill.
#[test]
fn only_the_transparent_pattern_fill_of_a_leaf_is_expanded() {
    let mut s = two_pattern_fills();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let keys = crate::cmd::flatten::see_through_images(d);
    let layer = d.layers[0].id;
    assert_eq!(crate::cmd::expand::expand_transparent_image_patterns(d, layer, &keys, &|_, _| true).unwrap(), 1);
    let mut patterns = vec![];
    let mut images = 0;
    d.walk(|n| {
        for i in &n.appearance.items {
            if let vectorcraft_doc::appearance::AppearanceItem::Fill(f) = i
                && let vectorcraft_color::Paint::Pattern { pattern, .. } = &f.paint
            {
                patterns.push(pattern.clone());
            }
        }
        images += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
    });
    assert_eq!(patterns.len(), 1, "{patterns:?}");
    assert!(images > 0);
}

/// A pattern fill whose expanded art would hold more objects than the budget stays a pattern fill:
/// the 32 pt tiles over the 128 pt square are 25 copies of the tile art's 3 objects, which are not
/// made with a smaller budget, and the clip group around them counts too.
#[test]
fn a_transparent_image_pattern_past_the_budget_stays() {
    let expand = |budget: usize| {
        let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
        assert_eq!(s.doc().unwrap().doc.patterns[0].art.iter().map(|a| a.count_with_masks()).sum::<usize>(), 3);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let keys = crate::cmd::flatten::see_through_images(d);
        let layer = d.layers[0].id;
        let before = d.layers[0].count_with_masks();
        let n = crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &keys, &|_, _| true, budget).unwrap();
        // The objects the expansion made, with the square it replaced.
        (n, images(d).0, d.layers[0].count_with_masks() + 1 - before)
    };
    let (n, tiles, made) = expand(usize::MAX);
    assert_eq!((n, tiles), (1, 25));
    assert!(made > 75, "{made}");
    assert_eq!(expand(made), (1, 25, made));
    assert_eq!(expand(made - 1).0, 0);
    assert_eq!(expand(74).0, 0);
}

/// On a shape with two transparent image pattern fills, both expand with a budget their tiles and
/// the group around them fit, and one expands with one object less.
#[test]
fn two_transparent_image_pattern_fills_expand_within_the_budget() {
    let expand = |budget: usize| {
        let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut square = None;
        d.walk(|n| {
            if n.appearance.items.iter().any(
                |i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(f) if matches!(f.paint, vectorcraft_color::Paint::Pattern { .. })),
            ) {
                square = Some(n.id);
            }
        });
        let n = d.node_mut(square.unwrap()).unwrap();
        assert_eq!(n.appearance.items.len(), 1);
        let fill = n.appearance.items[0].clone();
        n.appearance.items.push(fill);
        let keys = crate::cmd::flatten::see_through_images(d);
        let layer = d.layers[0].id;
        let before = d.layers[0].count_with_masks();
        let n = crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &keys, &|_, _| true, budget).unwrap();
        (n, images(d).0, d.layers[0].count_with_masks() + 1 - before)
    };
    let (n, tiles, made) = expand(usize::MAX);
    assert_eq!((n, tiles), (1, 50));
    assert_eq!(expand(made), (1, 50, made));
    assert_eq!(expand(made - 1).1, 25);
}

fn with_refused_placed_pattern_fill(fills: usize, refused_at: usize) -> (Session, vectorcraft_color::Paint) {
    use vectorcraft_color::Paint;
    use vectorcraft_flatten::expand::{image_at, item_images};
    use vectorcraft_render::effects::new_effect;

    let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let n = d.node_mut(square).unwrap();
    assert_eq!(n.appearance.items.len(), 1);
    let fill = n.appearance.items[0].clone();
    n.appearance.items.resize(fills, fill);
    let refused = &mut n.appearance.items[refused_at];
    let Paint::Pattern { xf, .. } = refused.paint_mut() else { panic!("expected a pattern fill") };
    *xf = craft_geom::Affine::scale(0.001);
    refused.effects_mut().push(new_effect("rasterize", &json!({})).unwrap());
    refused.effects_mut().push(new_effect("distort.transform", &json!({"moveH": 10})).unwrap());
    let paint = refused.paint().clone();
    assert!(image_at(&item_images(n, |i| i.is_fill()), refused_at).is_some());
    (s, paint)
}

#[test]
fn a_placed_pattern_fill_over_the_tile_limit_leaves_room_for_the_fill_above() {
    use vectorcraft_color::Paint;

    let (mut s, lower_paint) = with_refused_placed_pattern_fill(2, 0);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let keys = crate::cmd::flatten::see_through_images(d);
    let layer = d.layers[0].id;
    assert_eq!(crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &keys, &|_, _| true, 1000).unwrap(), 1);
    assert!(images(d).0 > 0);
    let mut fills = vec![];
    d.walk(|n| {
        fills.extend(n.appearance.items.iter().map(|i| i.paint()).filter(|paint| matches!(paint, Paint::Pattern { .. })).cloned());
    });
    assert_eq!(fills, vec![lower_paint]);
}

#[test]
fn a_refused_placed_pattern_fill_between_two_expanded_fills_counts_toward_the_budget() {
    let expand = |budget: usize| {
        let (mut s, _) = with_refused_placed_pattern_fill(3, 1);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let keys = crate::cmd::flatten::see_through_images(d);
        let layer = d.layers[0].id;
        let before = d.layers[0].count_with_masks();
        let n = crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &keys, &|_, _| true, budget).unwrap();
        (n, images(d).0, d.layers[0].count_with_masks() + 1 - before)
    };
    let (n, tiles, made) = expand(usize::MAX);
    assert_eq!((n, tiles), (1, 50));
    assert_eq!(expand(made), (1, 50, made));
    assert_eq!(expand(made - 1).1, 25);
}

#[test]
fn flattening_that_keeps_colorize_leaves_colorized_pattern_tile_images_alone() {
    let s = colorized_pattern_over_blue();
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some());
    let o = crate::cmd::FlattenOptions { keeps_colorize: true, ..Default::default() };
    assert!(crate::cmd::flatten::flatten_document(d, &o).unwrap().is_none(), "the pattern isn't expanded for a colorize paint alone");
}

/// A colorized grayscale tile image that fades out stays in its pattern too: EPS writes it in its
/// ink. Without the color it is expanded.
#[test]
fn flattening_over_white_leaves_fading_colorized_pattern_tile_images_alone() {
    let layout = craft_image_codecs::ChannelLayout::GrayA;
    let half = craft_image_codecs::Image::from_raw(32, 32, layout, craft_image_codecs::SampleType::U8, [0, 128].repeat(32 * 32)).unwrap();
    let half = craft_image_codecs::encode(&half, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    for (mut s, expands) in [(colorized_pattern_over_blue(), false), (pattern_over_blue(&half, 1.0), true)] {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.images.values_mut().for_each(|b| *b = vectorcraft_doc::ImageBlob::png(half.clone()));
        let over_white = Some(crate::cmd::flatten::OverWhite::of(d, true).unwrap());
        let o = crate::cmd::FlattenOptions { keeps_colorize: true, over_white, ..Default::default() };
        assert_eq!(crate::cmd::flatten::has_transparent_tile_images(d, &o), expands);
    }
}

/// EPS export expands pattern tile images once. Flattening the expanded document also flattens the pattern
/// fills that the expansion kept.
#[test]
fn flattening_an_expanded_document_flattens_the_pattern_fills_left_in_it() {
    let s = colorized_pattern_over_blue();
    let d = &s.doc().unwrap().doc;

    let flat = crate::cmd::flatten::flatten_expanded(d, &crate::cmd::FlattenOptions::default()).unwrap().expect("the fill is flattened");

    assert_eq!(filling_patterns(&flat), Vec::<String>::new());
    let (before, after) = (tile_halves(d), tile_halves(&flat));
    assert!(same_halves(after, before), "{after:?}, not {before:?}");
}

#[test]
fn opaque_pattern_tile_images_do_not_change_during_export_flattening() {
    let s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 230, 0, 255]), 1.0);
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
    let o = crate::cmd::FlattenOptions { no_transparency: Some(crate::cmd::flatten::see_through_images(d)), ..Default::default() };
    assert!(crate::cmd::flatten::flatten_document(d, &o).unwrap().is_none());
}

#[test]
fn pdf13_flattens_colorized_pattern_tile_images_in_a_repeat() {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    s.execute("object.repeat.grid", &json!({"ids": [square.0]})).unwrap();
    assert!(s.doc().unwrap().doc.layers[0].count() > 3);
    let d = &s.doc().unwrap().doc;
    let mut repeats = 0;
    d.walk(|n| repeats += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Repeat(_))));
    assert_eq!(repeats, 1);
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some());
    assert_pdf13_draws_pattern_square_as_canvas(&mut s);
}

/// A repeat whose art would take the expanded art past the budget stays live.
#[test]
fn a_repeat_past_the_budget_stays_live() {
    for (budget, live) in [(1, 1), (usize::MAX, 0)] {
        let mut s = colorized_pattern_over_blue();
        let square = pattern_square(&s);
        s.execute("object.repeat.grid", &json!({"ids": [square.0]})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = d.layers[0].id;
        crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &Default::default(), &|_, _| true, budget).unwrap();
        let mut repeats = 0;
        d.walk(|n| repeats += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Repeat(_))));
        assert_eq!(repeats, live, "budget {budget}");
    }
}

/// A blend and a repeat of squares with a colorized image pattern fill keep their attributes and
/// stored shape mode when the pattern fills are expanded.
#[test]
fn live_objects_keep_their_attributes_and_shape_mode_when_their_patterns_are_expanded() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Node, NodeKind, RepeatSpec, ShapeMode};

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let square = d.node(square).unwrap().clone();
    let keys = vec![Arc::new(d.reid(&square)), Arc::new(d.reid(&square))];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = NodeKind::Blend { children: keys, spec };
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(d.reid(&square))], 5.0, 5.0));
    let mut members = vec![Arc::new(d.reid(&square))];
    for (kind, name) in [(blend, "blend"), (repeat, "repeat")] {
        let mut n = Node::new(d.alloc_id(), kind);
        n.edit_attrs(|a| {
            a.url = format!("https://example.com/{name}");
            a.svg_id = Some(format!("the-{name}"));
            a.classes = vec![format!("kind-{name}")];
            a.data = vec![("part".into(), name.into())];
            a.events = vec![("onclick".into(), format!("show('{name}')"))];
        });
        n.extras_mut().shape_mode = ShapeMode::Subtract;
        members.push(Arc::new(n));
    }
    let attrs = [members[1].extras().attrs.clone(), members[2].extras().attrs.clone()];
    let group = Node::group(d.alloc_id(), members);
    let id = d.insert(Some(layer), 0, group).unwrap();

    crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

    let [_, blend, repeat] = d.node(id).unwrap().children().unwrap().as_slice() else { panic!("three members") };
    for (member, attrs) in [blend, repeat].into_iter().zip(attrs) {
        assert!(matches!(member.kind, NodeKind::Group { .. }), "{member:?}");
        assert!(attrs.is_some());
        assert_eq!(member.extras().attrs, attrs);
        assert_eq!(member.extras().shape_mode, ShapeMode::Subtract);
    }
}

/// A path with a colorized image pattern fill, set to Subtract in a compound shape: the hole it cuts stays
/// the size of the path when the pattern fills are expanded, with tiles that reach outside the path.
#[test]
fn a_subtracted_path_keeps_its_hole_when_pattern_fills_are_expanded() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeKind, ShapeMode};

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let square = d.node(square).unwrap().clone();
    let mut hole = d.reid(&square);
    let NodeKind::Path { path, live, .. } = &mut hole.kind else { panic!("a path") };
    (*path, *live) = (craft_geom::shapes::rectangle(craft_geom::Rect::new(70.0, 70.0, 110.0, 110.0)), None);
    hole.extras_mut().shape_mode = ShapeMode::Subtract;
    let green = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
    let area = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 180.0, 180.0));
    let base = Node::path(d.alloc_id(), area, green.clone());
    let mut shape = Node::group(d.alloc_id(), vec![Arc::new(base), Arc::new(hole)]);
    shape.appearance = green.into();
    shape.extras_mut().compound_shape = true;
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().clear();
    d.insert(Some(layer), 0, shape).unwrap();
    // In the hole, and between its edge and that of the 32 pt tile at (64, 64).
    let drawn = |d: &vectorcraft_doc::Document| [colour_at(d, 90.0, 90.0), colour_at(d, 67.0, 90.0)];
    assert_eq!(drawn(d), [[255, 255, 255], [0, 255, 0]]);

    crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

    assert_eq!(drawn(d), [[255, 255, 255], [0, 255, 0]]);
}

#[test]
fn a_blend_in_a_compound_shape_stays_live_when_pattern_fills_are_expanded() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Node, NodeKind};

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let square = d.remove(square).unwrap();
    let children = vec![Arc::new(d.reid(&square)), Arc::new(d.reid(&square))];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children, spec }));
    let mut shape = Node::group(d.alloc_id(), vec![square, Arc::clone(&blend)]);
    shape.extras_mut().compound_shape = true;
    d.insert(Some(layer), 0, shape).unwrap();

    let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

    assert_eq!(changed, 0);
    assert!(std::ptr::eq(d.node(blend.id).unwrap(), blend.as_ref()));
}

/// A blend with an effect and a colorized image pattern fill: expanding the pattern applies Offset Path to
/// the shapes, so the tiles cover them as drawn, and leaves a drop shadow live on the group of the steps.
#[test]
fn a_blend_keeps_its_effects_when_its_patterns_are_expanded() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, Node, NodeKind};

    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true };
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 30, "y": 0, "blur": 0}), visible: true };
    for (effect, live) in [(offset, vec![]), (shadow.clone(), vec![shadow])] {
        let mut s = colorized_pattern_over_blue();
        let id = pattern_square(&s);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let square = d.node(id).unwrap().clone();
        let children = vec![Arc::new(d.reid(&square)), Arc::new(d.reid(&square))];
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let mut blend = Node::new(id, NodeKind::Blend { children, spec });
        blend.appearance.effects.push(effect);
        *d.node_mut(id).unwrap() = blend;
        // Outside the squares (40 to 168), in a colored part of the tiles.
        let before = colour_at(d, 34.0, 100.0);
        let layer = d.layers[0].id;

        let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

        assert!(changed > 1, "the blend and its patterns are expanded: {changed}");
        assert_eq!(d.node(id).unwrap().appearance.effects, live);
        assert_eq!(colour_at(d, 34.0, 100.0), before);
        assert_eq!(before, if live.is_empty() { [255, 0, 0] } else { [255, 255, 255] });
    }
}

/// [`colorized_pattern_over_blue`] with the square filled with a pattern named `outer` whose tile
/// art is a 32 pt square filled with the colorized image pattern.
fn nested_colorized_pattern_over_blue() -> Session {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 32, "height": 32})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let inner = d.patterns[0].name.clone();
    let rect = d.layers[0].children().unwrap().last().unwrap().id;
    let mut tile = d.remove(rect).unwrap();
    let paint = vectorcraft_color::Paint::Pattern { pattern: inner, xf: Default::default() };
    let tile_node = std::sync::Arc::make_mut(&mut tile);
    tile_node.appearance.items.retain(|i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(_)));
    for i in &mut tile_node.appearance.items {
        if let vectorcraft_doc::appearance::AppearanceItem::Fill(f) = i {
            f.paint = paint.clone();
        }
    }
    let mut outer = d.patterns[0].clone();
    outer.name = "outer".into();
    outer.art = vec![tile];
    d.patterns.push(outer);
    for i in &mut d.node_mut(square).unwrap().appearance.items {
        if let vectorcraft_doc::appearance::AppearanceItem::Fill(f) = i {
            f.paint = vectorcraft_color::Paint::Pattern { pattern: "outer".into(), xf: Default::default() };
        }
    }
    s
}

#[test]
fn pdf13_flattens_colorized_image_in_a_pattern_nested_in_tile_art() {
    let mut s = nested_colorized_pattern_over_blue();
    assert_eq!(colour_at(&s.doc().unwrap().doc, 72.0, 72.0), [255, 0, 0]);
    assert!(crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &crate::cmd::FlattenOptions::default()).unwrap().is_some());
    assert_pdf13_draws_pattern_square_as_canvas(&mut s);
}

/// Fill the pattern square of `d` with a pattern that has one 32 pt tile filled with the square's
/// pattern, `times` over.
fn nest_square_pattern(d: &mut vectorcraft_doc::Document, square: vectorcraft_doc::NodeId, times: usize) {
    use vectorcraft_doc::pattern::pattern_paint;

    let tile = craft_geom::Rect::new(0.0, 0.0, 32.0, 32.0);
    for i in 0..times {
        let paint = d.node(square).unwrap().appearance.items[0].paint().clone();
        let vectorcraft_color::Paint::Pattern { pattern, .. } = paint else { panic!("a pattern fill") };
        let look = vectorcraft_doc::Appearance::basic(pattern_paint(&pattern), vectorcraft_color::Paint::None, 0.0);
        let art = vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(tile), look);
        let name = format!("Level {i}");
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(&name, vec![std::sync::Arc::new(art)]) });
        *d.node_mut(square).unwrap().appearance.items[0].paint_mut() = pattern_paint(&name);
    }
}

/// [`colorized_pattern_over_blue`] with the square filled five patterns deep: the last has a tile whose
/// left half is green, with a fill at `opacity`. The canvas draws that one as green all over.
fn five_patterns_deep(opacity: f32) -> (Session, vectorcraft_doc::NodeId) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::appearance::AppearanceItem;

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let left = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 16.0, 32.0));
    let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
    let mut art = vectorcraft_doc::Node::path(d.alloc_id(), left, look);
    if let AppearanceItem::Fill(f) = &mut art.appearance.items[0] {
        f.opacity = opacity;
    }
    let tile = craft_geom::Rect::new(0.0, 0.0, 32.0, 32.0);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Half", vec![std::sync::Arc::new(art)]) });
    *d.node_mut(square).unwrap().appearance.items[0].paint_mut() = vectorcraft_doc::pattern::pattern_paint("Half");
    nest_square_pattern(d, square, 4);
    (s, square)
}

/// The colors `d` shows in the left and the right half of a tile of the pattern square.
fn tile_halves(d: &vectorcraft_doc::Document) -> [[u8; 3]; 2] {
    [colour_at(d, 72.0, 72.0), colour_at(d, 88.0, 72.0)]
}

/// Whether two results of [`tile_halves`] are the same up to rounding.
fn same_halves(a: [[u8; 3]; 2], b: [[u8; 3]; 2]) -> bool {
    let [left, right] = [0, 1].map(|i| [0, 1, 2].map(|c| a[i][c].abs_diff(b[i][c])));
    left.into_iter().chain(right).max() <= Some(4)
}

/// The names of the patterns that fill the objects of `d`, in paint order.
fn filling_patterns(d: &vectorcraft_doc::Document) -> Vec<String> {
    let mut names = vec![];
    d.walk(|n| {
        names.extend(n.appearance.items.iter().filter_map(|i| match i.paint() {
            vectorcraft_color::Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    names
}

#[test]
fn pdf13_flattens_a_colorized_image_in_the_fourth_pattern_tile() {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    nest_square_pattern(d, square, 3);
    let halves = tile_halves(d);
    assert!(same_halves(halves, [[255, 0, 0], [0, 0, 255]]), "the image over the blue square: {halves:?}");
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some());

    assert_pdf13_draws_pattern_square_as_canvas(&mut s);
}

#[test]
fn flattening_skips_a_colorized_image_in_the_fifth_pattern() {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    nest_square_pattern(d, square, 4);

    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
}

#[test]
fn pdf13_skips_a_colorized_image_in_a_singular_pattern_tile() {
    use vectorcraft_color::Paint;

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    nest_square_pattern(d, square, 3);
    let inner = std::sync::Arc::make_mut(&mut d.pattern_mut("Level 0").unwrap().art[0]);
    let Paint::Pattern { xf, .. } = inner.appearance.items[0].paint_mut() else { panic!("a pattern fill") };
    *xf = craft_geom::Affine::scale(0.0);

    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
}

/// The fifth pattern is drawn in one paint, and stays in it once the four tiles around it are expanded.
/// The opacity is that of the square, or of the paint itself, which then is what the search finds.
#[test]
fn expanded_tiles_keep_the_one_paint_of_a_fifth_pattern() {
    for (shape, paint) in [(0.5, 1.0), (1.0, 0.5)] {
        let (mut s, square) = five_patterns_deep(paint);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(square).unwrap().opacity = shape;
        let before = tile_halves(d);
        assert!(same_halves(before, [before[0]; 2]), "one paint: {before:?}");
        let layer = d.layers[0].id;

        let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

        assert!(changed >= 4, "a tile at each level: {changed}");
        assert_eq!(filling_patterns(d), Vec::<String>::new());
        let after = tile_halves(d);
        assert!(same_halves(after, before), "shape {shape}, paint {paint}: {after:?}, not {before:?}");
    }
}

#[test]
fn expanded_tile_strokes_keep_the_one_paint_of_a_fifth_pattern() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, pattern::pattern_paint};

    let (mut s, _) = five_patterns_deep(0.5);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    // The stroke covers 4 to 12 pt from each side of the tile.
    let frame = craft_geom::shapes::rectangle(craft_geom::Rect::new(8.0, 8.0, 24.0, 24.0));
    let look = Appearance::basic(Paint::None, pattern_paint("Half"), 8.0);
    let art = vectorcraft_doc::Node::path(d.alloc_id(), frame, look);
    d.pattern_mut("Level 0").unwrap().art = vec![std::sync::Arc::new(art)];

    let before = colour_at(d, 72.0, 72.0);
    assert!(before[1] > 0 && before[2] > 0, "the green stroke over blue: {before:?}");
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some());

    let layer = d.layers[0].id;
    let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

    assert!(changed >= 4, "a tile at each level: {changed}");
    let after = colour_at(d, 72.0, 72.0);
    assert!(before.into_iter().zip(after).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?}, after {after:?}");
}

#[test]
fn expanded_rotated_tiles_keep_the_one_paint_of_a_fifth_pattern() {
    use vectorcraft_color::Paint;

    let (mut s, square) = five_patterns_deep(0.5);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Paint::Pattern { xf, .. } = d.node_mut(square).unwrap().appearance.items[0].paint_mut() else { panic!("a pattern fill") };
    *xf = craft_geom::rotate_deg(90.0);
    let before = tile_halves(d);
    let layer = d.layers[0].id;

    let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

    assert!(changed >= 4, "a tile at each level: {changed}");
    assert!(filling_patterns(d).is_empty());
    let after = tile_halves(d);
    assert!(same_halves(after, before), "{after:?}, not {before:?}");
}

/// An opaque pattern fill beside transparent art in a tile stays a pattern fill, one tile less deep. The
/// patterns nested in it are drawn as they were, by copies that every shape shares.
#[test]
fn a_pattern_fill_left_in_expanded_tiles_keeps_its_depth() {
    use vectorcraft_doc::{Appearance, Node};

    let (mut s, square) = five_patterns_deep(1.0);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let strip = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 28.0, 32.0, 32.0));
    let black = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
    let mut strip = Node::path(d.alloc_id(), strip, black);
    strip.opacity = 0.5;
    d.pattern_mut("Level 3").unwrap().art.push(std::sync::Arc::new(strip));
    let layer = d.layers[0].id;
    let copy = d.node(square).unwrap().clone();
    let copy = d.reid(&copy);
    d.insert(Some(layer), 0, copy).unwrap();
    let (before, patterns) = (tile_halves(d), d.patterns.len());

    let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

    assert_eq!(changed, 2);
    let after = tile_halves(d);
    assert!(same_halves(after, before), "{after:?}, not {before:?}");
    let left: std::collections::BTreeSet<String> = filling_patterns(d).into_iter().collect();
    let [copy] = left.iter().collect::<Vec<_>>()[..] else { panic!("the same copy fills every tile: {left:?}") };
    assert_ne!(copy, "Level 2");
    assert!(d.swatch(copy).is_some());
    assert_eq!(d.patterns.len(), patterns + 3, "a copy of each pattern around the fifth");
}

/// A fill whose tiles fit in the object limit without the group around them stays, and adds no pattern.
#[test]
fn a_refused_fill_leaves_no_copies_of_its_patterns() {
    let (mut s, square) = five_patterns_deep(0.5);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let (patterns, swatches) = (d.patterns.len(), d.swatches.len());
    let whole = {
        let mut d = d.clone();
        let tiles = d.pattern("Level 3").unwrap().instances_in(craft_geom::Affine::IDENTITY, d.node(square).unwrap().geometric_bounds().unwrap());
        assert!(crate::cmd::expand::expand_transparent_image_patterns(&mut d, layer, &Default::default(), &|_, _| true).unwrap() > 0);
        tiles.len()
    };

    let changed = crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &Default::default(), &|_, _| true, whole).unwrap();

    assert_eq!(changed, 0);
    assert_eq!((d.patterns.len(), d.swatches.len()), (patterns, swatches));
}

#[test]
fn expand_keeps_the_one_paint_of_a_fifth_pattern() {
    let (mut s, square) = five_patterns_deep(1.0);
    let before = tile_halves(&s.doc().unwrap().doc);
    s.execute("select.set", &json!({"ids": [square.0]})).unwrap();

    s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap();

    let d = &s.doc().unwrap().doc;
    let left = filling_patterns(d);
    assert!(!left.is_empty() && !left.iter().any(|name| name.starts_with("Level 3")), "the outermost pattern is expanded: {left:?}");
    let after = tile_halves(d);
    assert!(same_halves(after, before), "{after:?}, not {before:?}");
}

/// [`colorized_pattern_over_blue`] with the square filled with a pattern whose 32 pt tile holds only a
/// green "H", as `edit` changes it.
fn type_pattern_over_blue(edit: impl FnOnce(&mut vectorcraft_doc::Node)) -> (Session, vectorcraft_doc::NodeId) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, Node, NodeKind, PatternDef, TextObject};

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let style = CharStyle { font_style: "Bold".into(), size: 40.0, fill: Paint::solid(Color::rgb(0.0, 1.0, 0.0)), ..Default::default() };
    let text = TextObject::point(craft_geom::Point::new(2.0, 30.0), "H", style);
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    edit(&mut text);
    let tile = craft_geom::Rect::new(0.0, 0.0, 32.0, 32.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Type", vec![std::sync::Arc::new(text)]) });
    *d.node_mut(square).unwrap().appearance.items[0].paint_mut() = vectorcraft_doc::pattern::pattern_paint("Type");
    (s, square)
}

/// Type at 50% opacity as the only see-through art in a pattern tile, and in the fourth of nested tiles.
#[test]
fn pdf13_flattens_see_through_type_in_a_pattern_tile() {
    for around in [0, 3] {
        let (mut s, square) = type_pattern_over_blue(|text| text.opacity = 0.5);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        nest_square_pattern(d, square, around);
        let tile = craft_geom::Rect::new(64.0, 64.0, 96.0, 96.0);
        let canvas = vectorcraft_render::Renderer::new().render_region(d, tile, 1.0, true);
        // Half green over blue, away from the edges of the letter.
        let mixed = |p: [u8; 4]| p[0] <= 4 && p[1].abs_diff(128) <= 4 && p[2].abs_diff(128) <= 4;
        let inside = (0..32).flat_map(|y| (1..31).map(move |x| (x, y))).find(|&(x, y)| (x - 1..=x + 1).all(|x| mixed(canvas.pixel(x, y))));
        let (x, y) = inside.unwrap_or_else(|| panic!("{around} patterns around: the letter shows the blue square below it"));
        assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some(), "{around} patterns around");

        let r = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();

        let page = vectorcraft_pdf::import(&vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
        let written = vectorcraft_render::Renderer::new().render_region(&page, tile, 1.0, true).pixel(x, y);
        assert!(mixed(written), "{around} patterns around: {written:?}, not {:?}", canvas.pixel(x, y));
    }
}

#[test]
fn a_pattern_tile_counts_the_transparency_that_its_type_draws() {
    use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeKind, TextKind, TextObject};

    fn text(n: &mut Node) -> &mut TextObject {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t
    }
    fn frame(n: &mut Node, look: Appearance) {
        let t = text(n);
        t.runs[0].text.clear();
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, -20.0, 20.0, 0.0)) };
        t.type_path_paint = Some(Box::new(look));
    }
    fn filled_frame(n: &mut Node, opacity: f32) {
        let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        look.fill_mut().unwrap().opacity = opacity;
        frame(n, look);
    }
    fn weightless_frame(n: &mut Node) {
        n.opacity = 0.5;
        frame(n, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0));
    }
    fn effect(id: &str, params: Value) -> vectorcraft_doc::Effect {
        vectorcraft_doc::Effect { id: id.into(), params, visible: true }
    }
    fn unpainted_frame(n: &mut Node, effect: vectorcraft_doc::Effect) {
        n.opacity = 0.5;
        let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
        look.effects.push(effect);
        frame(n, look);
    }
    fn blurred_type(n: &mut Node) {
        filled_frame(n, 1.0);
        n.appearance.effects.push(effect("blur.gaussian", json!({"radius": 2})));
    }
    fn without_ink(n: &mut Node) {
        n.opacity = 0.5;
        let t = text(n);
        t.cached_bounds = Some(craft_geom::Rect::ZERO);
        t.cached_ink = Some((craft_geom::Rect::ZERO, None));
    }
    fn fade(n: &mut Node) {
        let clear = GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) };
        let stops = vec![GradientStop::new(0.0, Color::BLACK), clear];
        text(n).runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    }
    fn empty(n: &mut Node) {
        n.opacity = 0.5;
        text(n).runs[0].text.clear();
    }
    type Edit = fn(&mut Node);
    let cases: [(&str, Edit, bool); _] = [
        ("opaque type", |_| {}, false),
        ("opacity", |n| n.opacity = 0.5, true),
        ("a blending mode", |n| n.blend = BlendMode::Multiply, true),
        ("a fading character fill", fade, true),
        ("a see-through frame without characters", |n| filled_frame(n, 0.5), true),
        ("an opaque frame without characters", |n| filled_frame(n, 1.0), false),
        ("opacity on a frame stroke of no weight", weightless_frame, false),
        (
            "opacity on the white an effect draws in an unpainted frame",
            |n| unpainted_frame(n, effect("rasterize", json!({"background": "white"}))),
            true,
        ),
        ("opacity on the crop marks of an unpainted frame", |n| unpainted_frame(n, effect("cropMarks", json!({}))), true),
        ("an effect of the type on an opaque frame", blurred_type, true),
        ("opacity on empty type", empty, false),
        ("opacity on type that measures no ink", without_ink, false),
        ("hidden type", |n| (n.opacity, n.visible) = (0.5, false), false),
    ];
    for (case, edit, counts) in cases {
        let (s, _) = type_pattern_over_blue(edit);
        let d = &s.doc().unwrap().doc;
        assert_eq!(crate::cmd::expand::has_transparent_image_patterns(d, &Default::default(), &|_, _| true), counts, "{case}");
    }
}

/// [`colorized_pattern_over_blue`] with the square filled with a pattern placed by `xf`, whose 32 pt tile
/// has only a green path over its top half, as `edit` changes it.
fn green_pattern_over_blue(xf: craft_geom::Affine, edit: impl FnOnce(&mut vectorcraft_doc::Node)) -> (Session, vectorcraft_doc::NodeId) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, PatternDef};

    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let top = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 32.0, 16.0));
    let mut top = Node::path(d.alloc_id(), top, Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0));
    edit(&mut top);
    let tile = craft_geom::Rect::new(0.0, 0.0, 32.0, 32.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Green", vec![std::sync::Arc::new(top)]) });
    *d.node_mut(square).unwrap().appearance.items[0].paint_mut() = Paint::Pattern { pattern: "Green".into(), xf };
    (s, square)
}

/// Blur `n` a little.
fn blur(n: &mut vectorcraft_doc::Node) {
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
}

/// The tiles of a rotated pattern cannot be placed one by one when their art is blurred. The fill is
/// flattened all the same, also as the only see-through art of the document.
#[test]
fn pdf13_flattens_a_rotated_pattern_fill_with_a_blurred_path_in_its_tile() {
    let (mut s, _) = green_pattern_over_blue(craft_geom::rotate_deg(90.0), blur);
    let d = &s.doc().unwrap().doc;
    let halves = tile_halves(d);
    assert!(same_halves(halves, [[0, 0, 255], [0, 255, 0]]), "the tile over the blue square: {halves:?}");
    let flat = crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().expect("the fill is flattened");
    assert_eq!(filling_patterns(&flat), Vec::<String>::new());

    assert_pdf13_draws_pattern_square_as_canvas(&mut s);

    let r = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/SMask"));
}

/// EPS flattens a fill whose tiles cannot be placed one by one. One of more tiles than a fill places stays a
/// pattern fill, which the writer draws in one paint and says so.
#[test]
fn eps_flattens_unexpanded_pattern_fills_that_it_writes_as_tiles() {
    for (xf, flattened) in [(craft_geom::rotate_deg(90.0), true), (craft_geom::Affine::scale(1e-3), false)] {
        let (s, _) = green_pattern_over_blue(xf, blur);
        let d = &s.doc().unwrap().doc;

        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(d, "eps", &json!({})).unwrap();

        assert_eq!(warnings.iter().any(|w| w.contains("flattened")), flattened, "{xf:?}: {warnings:?}");
        assert_eq!(warnings.iter().any(|w| w.ends_with("written as one color")), !flattened, "{xf:?}: {warnings:?}");
    }
}

/// Which unexpanded pattern fills need flattening for a file without transparency, and for EPS, which draws
/// a fill of too many or too detailed tiles in one paint.
#[test]
fn unexpanded_pattern_fills_count_when_their_tiles_are_drawn_see_through() {
    use crate::cmd::flatten::{FlattenOptions, OverWhite, unexpanded_tiles_show_transparency};
    use std::sync::Arc;

    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::{AppearanceItem, Node, NodeKind};

    fn copied(n: &mut Node) {
        n.opacity = 0.5;
        let params = json!({"moveH": 0.01, "copies": 900});
        let copies = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
        n.appearance.effects.extend([copies.clone(), copies]);
    }
    /// Many copies of a see-through path in its own tile, and all of them again ten tiles beside it.
    fn copied_beside(n: &mut Node) {
        n.opacity = 0.5;
        for params in [json!({"moveH": 0.01, "copies": 900}), json!({"moveH": 0.01, "copies": 300}), json!({"moveH": 320, "copies": 1})] {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
    }
    /// A Transform effect that makes the pattern of what it is on a thousand times as large.
    fn scaling() -> vectorcraft_doc::Effect {
        let params = json!({"scaleH": 100_000, "scaleV": 100_000, "patterns": true});
        vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }
    }
    fn clip(n: &mut Node) {
        n.set_clipping_path(true);
    }
    fn compound_clip(n: &mut Node) {
        compound(n);
        clip(n);
    }
    fn guide(n: &mut Node) {
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("a path") };
        *guide = true;
    }
    fn empty(n: &mut Node) {
        let NodeKind::Path { path, live, .. } = &mut n.kind else { panic!("a path") };
        (*path, *live) = (Default::default(), None);
    }
    /// A group of a see-through path and an edited path that has [`copied`]'s copies.
    fn with_copies(n: &mut Node, edit: fn(&mut Node)) {
        let mut other = n.clone();
        copied(&mut other);
        edit(&mut other);
        n.opacity = 0.5;
        *n = Node::group(vectorcraft_doc::NodeId(9001), vec![Arc::new(n.clone()), Arc::new(other)]);
    }
    /// A compound path without paint, whose member has the fill of `n`.
    fn compound_member(n: &mut Node) {
        let member = Node { id: vectorcraft_doc::NodeId(9002), ..n.clone() };
        n.appearance = Default::default();
        n.kind = NodeKind::Compound { children: vec![Arc::new(member)], rule: Default::default() };
    }
    type Edit = fn(&mut Node);
    /// What the case is, where the pattern is placed, its tile, its shape, the page, and whether the fill
    /// counts for a file without transparency and for EPS.
    type Case = (&'static str, Affine, Edit, Edit, Rect, [bool; 2]);
    let see_through: Edit = |n| n.opacity = 0.5;
    // The whole square, and part of one tile.
    let (whole, part) = (Rect::new(0.0, 0.0, 200.0, 200.0), Rect::new(72.0, 72.0, 73.0, 73.0));
    let cases: [Case; _] = [
        ("see-through tiles", Affine::IDENTITY, see_through, |_| {}, whole, [true, true]),
        ("opaque tiles", Affine::IDENTITY, |_| {}, |_| {}, whole, [false, false]),
        ("more tiles than a fill places", Affine::scale(1e-3), see_through, |_| {}, whole, [true, false]),
        ("tiles whose effects make too many copies", Affine::IDENTITY, copied, |_| {}, whole, [true, false]),
        ("such tiles with one on the page", Affine::IDENTITY, copied, |_| {}, part, [true, true]),
        // The writers place no tile for the copies that reach the page from the tiles beside it.
        ("one tile on the page, with copies of the tiles beside it", Affine::IDENTITY, copied_beside, |_| {}, part, [true, true]),
        ("a placement that cannot be inverted", Affine::scale(0.0), see_through, |_| {}, whole, [false, false]),
        ("a hidden shape", Affine::IDENTITY, see_through, |n| n.visible = false, whole, [false, false]),
        ("too many copies of hidden art only", Affine::IDENTITY, |n| with_copies(n, |n| n.visible = false), |_| {}, whole, [true, true]),
        ("too many copies of clear art only", Affine::IDENTITY, |n| with_copies(n, |n| n.opacity = 0.0), |_| {}, whole, [true, true]),
        ("too many copies on a guide", Affine::IDENTITY, |n| with_copies(n, guide), |_| {}, whole, [true, true]),
        (
            "too many copies on a hidden fill row",
            Affine::IDENTITY,
            |n| {
                with_copies(n, |n| {
                    n.opacity = 1.0;
                    let mut fill = n.appearance.fill().unwrap().clone();
                    fill.visible = false;
                    fill.effects = std::mem::take(&mut n.appearance.effects);
                    n.appearance.items.push(AppearanceItem::Fill(fill));
                });
            },
            |_| {},
            whole,
            [true, true],
        ),
        (
            "too many copies on a fill row without paint",
            Affine::IDENTITY,
            |n| {
                with_copies(n, |n| {
                    n.opacity = 1.0;
                    let mut fill = n.appearance.fill().unwrap().clone();
                    fill.paint = vectorcraft_color::Paint::None;
                    fill.effects = std::mem::take(&mut n.appearance.effects);
                    n.appearance.items.push(AppearanceItem::Fill(fill));
                });
            },
            |_| {},
            whole,
            [true, true],
        ),
        (
            "too many copies on a stroke row without width",
            Affine::IDENTITY,
            |n| {
                with_copies(n, |n| {
                    n.opacity = 1.0;
                    let mut stroke = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 0.0);
                    stroke.effects = std::mem::take(&mut n.appearance.effects);
                    n.appearance.items.push(AppearanceItem::Stroke(stroke));
                });
            },
            |_| {},
            whole,
            [true, true],
        ),
        (
            "too many copies on a member of a compound path",
            Affine::IDENTITY,
            |n| {
                compound(n);
                n.opacity = 0.5;
                copied(Arc::make_mut(&mut n.children_mut().unwrap()[0]));
            },
            |_| {},
            whole,
            [true, true],
        ),
        (
            "more tiles than a fill places, scaled by an effect of the shape",
            Affine::scale(1e-3),
            see_through,
            |n| n.appearance.effects.push(scaling()),
            whole,
            [true, true],
        ),
        (
            "more tiles than a fill places, scaled by an effect of the fill",
            Affine::scale(1e-3),
            see_through,
            |n| n.appearance.items[0].effects_mut().push(scaling()),
            whole,
            [true, true],
        ),
        (
            "more tiles than a fill places, scaled by an effect of the group",
            Affine::scale(1e-3),
            see_through,
            |n| {
                *n = Node::group(vectorcraft_doc::NodeId(9001), vec![Arc::new(n.clone())]);
                n.appearance.effects.push(scaling());
            },
            whole,
            [true, true],
        ),
        (
            "a see-through guide in the tiles",
            Affine::IDENTITY,
            |n| {
                n.opacity = 0.5;
                guide(n);
            },
            |_| {},
            whole,
            [false, false],
        ),
        ("a clipping path", Affine::IDENTITY, see_through, clip, whole, [false, false]),
        ("a compound clipping path", Affine::IDENTITY, see_through, compound_clip, whole, [false, false]),
        ("a guide", Affine::IDENTITY, see_through, guide, whole, [false, false]),
        ("a path without points", Affine::IDENTITY, see_through, empty, whole, [false, false]),
        ("a compound path", Affine::IDENTITY, see_through, compound, whole, [true, true]),
        ("a member of a compound path", Affine::IDENTITY, see_through, compound_member, whole, [false, false]),
    ];
    for (case, xf, tile, shape, page, counts) in cases {
        let (mut s, square) = green_pattern_over_blue(xf, tile);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        shape(d.node_mut(square).unwrap());
        let eps = FlattenOptions { over_white: Some(OverWhite::of(d, true).unwrap()), ..Default::default() };

        let found = [FlattenOptions::default(), eps].map(|o| unexpanded_tiles_show_transparency(d, &o, &[page]));

        assert_eq!(found, counts, "{case}");
    }
}

/// A see-through symbol in the tiles of a fill that EPS draws in one paint does not count. It does when an
/// effect scales the fill, as the tiles are not measured where they are drawn.
#[test]
fn see_through_symbols_in_tiles_count_for_eps_unless_the_fill_is_drawn_in_one_paint() {
    use crate::cmd::flatten::{FlattenOptions, OverWhite, drawn_art_shows_transparency};
    use std::sync::Arc;

    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::{Effect, Node, NodeId, NodeKind};

    fn scaling(params: serde_json::Value) -> Effect {
        Effect { id: "distort.transform".into(), params, visible: true }
    }
    fn hold(n: &mut Node) {
        *n = Node::group(NodeId(9001), vec![Arc::new(n.clone())]);
    }
    type Edit = fn(&mut Node);
    let tiny = Affine::scale(1e-3);
    let cases: [(&str, Affine, Edit, bool); _] = [
        ("tiles that are written", Affine::IDENTITY, |_| {}, true),
        ("more tiles than a fill places", tiny, |_| {}, false),
        ("such tiles in a group", tiny, hold, false),
        ("with an effect that leaves the pattern", tiny, |n| n.appearance.effects.push(scaling(json!({"scaleH": 50}))), false),
        ("with an effect that scales the pattern", tiny, |n| n.appearance.effects.push(scaling(json!({"patterns": true}))), true),
        (
            "in a group that an effect scales",
            tiny,
            |n| {
                hold(n);
                n.appearance.effects.push(scaling(json!({"scaleH": 50})));
            },
            true,
        ),
    ];
    for (case, xf, shape, counts) in cases {
        let (mut s, square) = green_pattern_over_blue(xf, |_| {});
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let tile = &mut d.patterns.last_mut().unwrap().art[0];
        let instance = Node::new(NodeId(9003), NodeKind::SymbolInstance { symbol: "clear".into(), xf: Affine::IDENTITY });
        let mut art = std::mem::replace(tile, Arc::new(instance));
        Arc::make_mut(&mut art).opacity = 0.5;
        d.symbols.push(vectorcraft_doc::Symbol { name: "clear".into(), art, dynamic: false });
        shape(d.node_mut(square).unwrap());
        let eps = FlattenOptions { over_white: Some(OverWhite::of(d, true).unwrap()), ..Default::default() };

        let found = drawn_art_shows_transparency(d, &eps, &[Rect::new(0.0, 0.0, 200.0, 200.0)]);

        assert_eq!(found, counts, "{case}");
    }
}

/// A compound path of `n`, which has the fill.
fn compound(n: &mut vectorcraft_doc::Node) {
    use vectorcraft_doc::{Node, NodeId, NodeKind};

    let member = Node { id: NodeId(9002), appearance: Default::default(), ..n.clone() };
    n.kind = NodeKind::Compound { children: vec![std::sync::Arc::new(member)], rule: Default::default() };
}

#[test]
fn transparent_pattern_expansion_keeps_a_compound_clipping_path() {
    for marked in [true, false] {
        let (mut s, square) = green_pattern_over_blue(craft_geom::Affine::IDENTITY, |n| n.opacity = 0.5);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let clip = d.node_mut(square).unwrap();
        compound(clip);
        clip.set_clipping_path(marked);

        // The group of the two squares, with the pattern square at the bottom.
        let group_id = d.parent_of(square).unwrap();
        let group = d.node_mut(group_id).unwrap();
        group.children_mut().unwrap().sort_by_key(|n| n.id != square);
        group.set_clips(true);
        let layer = d.layers[0].id;

        let changed = crate::cmd::expand::expand_transparent_image_patterns(d, layer, &Default::default(), &|_, _| true).unwrap();

        assert_eq!(changed, 0, "marked {marked}");
        let clip = d.node(group_id).unwrap().clipping_path().unwrap();
        assert_eq!(clip.id, square);
        assert_eq!(clip.is_clipping_path(), marked);
        assert!(!crate::cmd::expand::has_transparent_image_patterns(d, &Default::default(), &|_, _| true), "marked {marked}");
        assert!(!crate::cmd::flatten::unexpanded_tiles_show_transparency(d, &crate::cmd::FlattenOptions::default(), &[]), "marked {marked}");
    }
}

#[test]
fn flattening_skips_a_pattern_nested_in_hidden_tile_art() {
    let mut s = nested_colorized_pattern_over_blue();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let outer = d.pattern_mut("outer").unwrap();
    std::sync::Arc::make_mut(&mut outer.art[0]).visible = false;
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
}

/// A flattening for a file without transparency expands a pattern with colorized tile images on a layer at 0%
/// opacity only when Knockout Group is on for the page, where the tiles remove the art below them. Any other
/// flattening leaves the pattern as it is.
#[test]
fn a_layer_at_no_opacity_expands_its_pattern_tile_images_only_on_a_knockout_page_without_transparency() {
    let expanded = |knockout: bool, no_transparency: bool| {
        let mut s = colorized_pattern_over_blue();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        std::sync::Arc::make_mut(&mut d.layers[0]).opacity = 0.0;
        d.page_knockout = knockout;
        let options = crate::cmd::FlattenOptions { no_transparency: no_transparency.then(Default::default), ..Default::default() };
        vectorcraft_flatten::expand_tiles_noting(d, &options).unwrap().map(|expanded| images(&expanded.doc).0)
    };
    assert_eq!([expanded(false, true), expanded(true, true)], [None, Some(25)], "without transparency");
    assert_eq!([expanded(false, false), expanded(true, false)], [None, None], "with transparency");
}

/// An object at 0% opacity with colorized tile images in its pattern fill does not expand, so it uses none of
/// the copies its layer can make. On a page with Knockout Group on, its tiles remove the art below them.
#[test]
fn an_object_at_no_opacity_expands_its_pattern_tile_images_only_on_a_knockout_page() {
    let expanded = |knockout: bool| {
        let mut s = colorized_pattern_over_blue();
        let square = pattern_square(&s);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(square).unwrap().opacity = 0.0;
        d.page_knockout = knockout;
        vectorcraft_flatten::expand_tiles_noting(d, &Default::default()).unwrap().map(|expanded| images(&expanded.doc).0)
    };
    assert_eq!([expanded(false), expanded(true)], [None, Some(25)]);
}

#[test]
fn flattening_skips_pattern_tile_images_on_hidden_and_template_layers() {
    for template in [false, true] {
        let mut s = colorized_pattern_over_blue();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
        match &mut layer.kind {
            vectorcraft_doc::NodeKind::Layer { template: t, .. } if template => *t = true,
            _ => layer.visible = false,
        }
        let d = &s.doc().unwrap().doc;
        assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none(), "template {template}");
    }
}
