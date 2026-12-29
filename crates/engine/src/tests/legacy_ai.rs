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

/// EPS export expands pattern tile images once: flattening the expanded
/// document leaves the patterns the expansion kept, past its object limit, as they are.
#[test]
fn flattening_an_expanded_document_does_not_expand_patterns_again() {
    let s = colorized_pattern_over_blue();
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_expanded(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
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
