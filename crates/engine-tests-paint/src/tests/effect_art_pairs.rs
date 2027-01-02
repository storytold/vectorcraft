//! Two effects on one object that each draw other art in its place: Vector Bevel, Vector Halftone, Crop
//! Marks and the 3D effects. The canvas, the exports and Expand Appearance show the same art.

use serde_json::{Value, json};
use vectorcraft_doc::Node;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_render::effects;
use vectorcraft_render::effects::addons::halftone::HALFTONE;

use super::expand_knockout::render_document;
use crate::*;

include!("../../../engine/src/tests/support/objexpand.rs");

/// The pixels of a picture of 200 x 200 that can differ where the edges of the same shapes are drawn from
/// other paths.
const EDGES: usize = 300;

/// A selected red square without a stroke, from 30 to 170 both ways, or what `kind` says is made of it.
fn square(kind: &str) -> (Session, u64) {
    let mut s = session();
    let mut id = run(&mut s, "shape.rectangle", json!({"x": 30, "y": 30, "width": 140, "height": 140}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#c02020"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    if kind == "group" {
        id = run(&mut s, "object.group", json!({"ids": [id]}))["id"].as_u64().unwrap();
    }
    if kind == "layer" {
        id = s.doc().unwrap().doc.layers[0].id.0;
        run(&mut s, "layer.target", json!({"id": id}));
    }
    (s, id)
}

fn apply(s: &mut Session, id: u64, (effect, params): &(&str, Value)) {
    run(s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id], "item": null}));
}

/// Does an effect with this `id` draw other art in place of an object?
fn makes_art(id: &str) -> bool {
    !(effects::is_geometry(id) || effects::is_raster(id) || effects::is_adjustment(id) || effects::is_pathfinder(id))
}

/// What `s` draws as its exports are made from it: art without an effect that an export would leave out.
fn baked(s: &Session) -> vectorcraft_render::Rendered {
    let doc = effects::bake_document(&s.doc().unwrap().doc).expect("effects to bake");
    for layer in &doc.layers {
        layer.walk(&mut |n| {
            let live: Vec<&str> = n.appearance.effects.iter().filter(|e| e.visible && makes_art(&e.id)).map(|e| &*e.id).collect();
            assert!(live.is_empty(), "{live:?} left in the exported art");
        });
    }
    render_document(&doc)
}

/// How many pixels of `image` from `x0` to `x1` across and from 32 to 168 down are black and how many are white.
fn black_and_white(image: &vectorcraft_render::Rendered, x0: u32, x1: u32) -> (usize, usize) {
    let mut count = (0, 0);
    for (x, y) in (32..168).flat_map(|y| (x0..x1).map(move |x| (x, y))) {
        match image.pixel(x, y) {
            [0, 0, 0, _] => count.0 += 1,
            [255, 255, 255, _] => count.1 += 1,
            _ => {}
        }
    }
    count
}

/// A Vector Halftone beside a Vector Bevel or a 3D effect makes dots of the object with that effect, whichever
/// of the two is listed first: on the canvas, in the exports and after Expand Appearance.
#[test]
fn a_halftone_makes_dots_of_a_beveled_or_solid_object_in_either_order() {
    let halftone = (HALFTONE, json!({"frequency": 10}));
    let bevel = (effects::VECTOR_BEVEL, json!({}));
    let outside = (effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 20}));
    let extrude = ("threeD.extrude", json!({"depth": 20}));
    for (kind, other, past) in [
        ("path", &bevel, false),
        ("path", &outside, true),
        ("path", &extrude, false),
        ("group", &bevel, false),
        ("group", &outside, true),
        ("layer", &bevel, false),
    ] {
        let mut first = None;
        for order in [[other, &halftone], [&halftone, other]] {
            let what = format!("{kind}: {order:?}");
            let (mut s, id) = square(kind);
            for effect in order {
                apply(&mut s, id, effect);
            }
            let canvas = render(&s);
            let (black, white) = black_and_white(&canvas, 32, 168);
            assert!(black > 2000 && white > 1000, "{what}: {black} black and {white} white pixels");
            // The bevel to the outside goes from 10 to 30.
            let (black, _) = black_and_white(&canvas, 12, 24);
            assert_eq!(black > 200, past, "{what}: {black} black pixels beside the square");
            let other_order = differing(first.get_or_insert_with(|| render(&s)), &canvas, 8);
            assert_eq!(other_order, 0, "{what}: the order of the two changes nothing");
            let exported = differing(&canvas, &baked(&s), 24);
            assert!(exported < EDGES, "{what}: {exported} pixels of the exported art differ");
            run(&mut s, "effect.expandAppearance", json!({}));
            let expanded = differing(&canvas, &render(&s), 24);
            assert!(expanded < EDGES, "{what}: {expanded} pixels differ after Expand Appearance");
            assert!(node(&s, NodeId(id)).appearance.effects.is_empty(), "{what}: no effects are left");
        }
    }
}

/// The dots of a beveled or solid object have the colors that its color adjustment gives the shaded faces, also
/// inside crop marks. An inverting curve tells them from the faces of a recolored object.
#[test]
fn the_dots_of_a_beveled_or_solid_object_take_its_adjustment_everywhere() {
    let halftone = (HALFTONE, json!({"frequency": 10, "mode": "cmyk"}));
    let invert = ("adjust.curves", json!({"points": "0,255 255,0"}));
    let others = [(effects::VECTOR_BEVEL, json!({})), ("threeD.extrude", json!({"depth": 20}))];
    for (other, marks) in others.iter().flat_map(|other| [(other, false), (other, true)]) {
        let what = format!("{other:?}, crop marks {marks}");
        let (mut s, id) = square("path");
        apply(&mut s, id, other);
        apply(&mut s, id, &halftone);
        let plain = render(&s);
        apply(&mut s, id, &invert);
        if marks {
            apply(&mut s, id, &(effects::CROP_MARKS, json!({})));
        }
        let canvas = render(&s);
        assert!(differing(&plain, &canvas, 24) > 2000, "{what}: the adjustment shows");
        let exported = differing(&canvas, &baked(&s), 24);
        assert!(exported < EDGES, "{what}: {exported} pixels of the exported art differ");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id]}));
        let expanded = differing(&canvas, &render(&s), 24);
        assert!(expanded < EDGES, "{what}: {expanded} pixels differ after Expand Appearance");
    }
}

/// Clip to Art keeps the dots of a group in the facets of a member with a bevel to the outside, also when the
/// group has a color adjustment. A curve that darkens the facets makes larger dots.
#[test]
fn the_dots_of_a_group_cover_the_outside_bevel_of_a_member() {
    let darker = ("adjust.curves", json!({"points": "0,0 255,128"}));
    let mut plain = 0;
    for adjustment in [None, Some(&darker)] {
        let (mut s, id) = square("path");
        apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 20})));
        let group = run(&mut s, "object.group", json!({"ids": [id]}))["id"].as_u64().unwrap();
        apply(&mut s, group, &(HALFTONE, json!({"frequency": 10})));
        if let Some(adjustment) = adjustment {
            apply(&mut s, group, adjustment);
        }
        let canvas = render(&s);
        let (black, _) = black_and_white(&canvas, 12, 24);
        assert!(black > 200, "{adjustment:?}: {black} black pixels beside the square");
        assert!(black > plain, "{adjustment:?}: {black} black pixels beside the square after {plain}");
        plain = black;
        let exported = differing(&canvas, &baked(&s), 24);
        assert!(exported < EDGES, "{adjustment:?}: {exported} pixels of the exported art differ");
    }
}

/// Clip to Art keeps the dots of a group in the outside bevel of a member also when the group moves it with a
/// Transform effect or has a fill of its own, and when such a group is in the group with the halftone.
#[test]
fn the_dots_of_a_group_that_moves_or_paints_its_members_cover_their_outside_bevel() {
    let beveled_in_group = || {
        let (mut s, id) = square("path");
        apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 20})));
        let group = run(&mut s, "object.group", json!({"ids": [id]}))["id"].as_u64().unwrap();
        (s, group)
    };
    // The facet beside the square is dark, so its dots leave little white between them.
    let plain = {
        let (mut s, group) = beveled_in_group();
        apply(&mut s, group, &(HALFTONE, json!({"frequency": 10})));
        black_and_white(&render(&s), 12, 24)
    };
    assert!(plain.0 > 200 && plain.1 > 20, "{plain:?} black and white pixels beside the square in the plain group");
    for (moves, fills, nested) in [(true, false, false), (false, true, false), (true, true, false), (true, false, true), (false, true, true)] {
        let what = format!("Transform {moves}, fill {fills}, nested {nested}");
        let (mut s, inner) = beveled_in_group();
        if moves {
            apply(&mut s, inner, &("distort.transform", json!({"moveH": 6})));
        }
        if fills {
            s.edit("Fill", |d, _| {
                let fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
                d.node_mut(NodeId(inner)).unwrap().appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
                Ok(())
            })
            .unwrap();
        }
        let group = if nested { run(&mut s, "object.group", json!({"ids": [inner]}))["id"].as_u64().unwrap() } else { inner };
        // The bevel goes from 10 to 30, and the Transform effect moves it by 6.
        let x = if moves { 18 } else { 12 };
        let beveled = render(&s);
        let painted = (x..x + 12).filter(|&x| beveled.pixel(x, 100) != [255, 255, 255, 255]).count();
        assert_eq!(painted, 12, "{what}: the bevel without the halftone");
        apply(&mut s, group, &(HALFTONE, json!({"frequency": 10})));
        let canvas = render(&s);
        let (black, white) = black_and_white(&canvas, x, x + 12);
        assert!(
            black * 2 > plain.0 && white * 2 > plain.1,
            "{what}: {black} black and {white} white pixels beside the square, and {plain:?} in the plain group"
        );
        let exported = differing(&canvas, &baked(&s), 24);
        assert!(exported < EDGES, "{what}: {exported} pixels of the exported art differ");
    }
}

/// The dots of a layer leave out the art of a template sublayer, whether the bevel is on the object in the
/// sublayer, on the sublayer or on the whole layer. The art of an ordinary sublayer makes dots.
#[test]
fn a_beveled_template_sublayer_makes_no_dots() {
    let bevel = || vectorcraft_doc::Effect { id: effects::VECTOR_BEVEL.into(), params: json!({"size": 4}), visible: true };
    for (beveled, template) in ["object", "sublayer", "layer"].into_iter().flat_map(|beveled| [(beveled, true), (beveled, false)]) {
        let what = format!("bevel on the {beveled}, template {template}");
        let (mut s, id) = square("layer");
        s.edit("Sublayer", |d, _| {
            let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
            if let vectorcraft_doc::NodeKind::Layer { template: is_template, .. } = &mut notes.kind {
                *is_template = template;
            }
            // Left of the red square, which starts at 30.
            let area = craft_geom::shapes::rectangle(craft_geom::Rect::new(2.0, 60.0, 24.0, 140.0));
            let black = Paint::solid(Color::BLACK);
            let mut object = Node::path(d.alloc_id(), area, vectorcraft_doc::Appearance::basic(black, Paint::None, 0.0));
            match beveled {
                "object" => object.appearance.effects.push(bevel()),
                "sublayer" => notes.appearance.effects.push(bevel()),
                _ => {}
            }
            let notes = d.insert(Some(NodeId(id)), usize::MAX, notes).unwrap();
            d.insert(Some(notes), usize::MAX, object).unwrap();
            Ok(())
        })
        .unwrap();
        if beveled == "layer" {
            apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({"size": 4})));
        }
        apply(&mut s, id, &(HALFTONE, json!({"frequency": 10})));
        for (way, picture) in [("canvas", render(&s)), ("export", baked(&s))] {
            let (black, _) = black_and_white(&picture, 2, 24);
            if template {
                assert_eq!(black, 0, "{what}, {way}: black pixels in the sublayer");
            } else {
                assert!(black > 200, "{what}, {way}: {black} black pixels in the sublayer");
            }
        }
    }
}

/// A Transform effect listed after a 3D effect scales the whole solid made of a beveled object, its depth too.
#[test]
fn a_transform_after_the_solid_of_a_bevel_scales_the_solid() {
    let (mut s, id) = square("path");
    run(&mut s, "object.setBounds", json!({"x": 80, "y": 80, "width": 40, "height": 40}));
    apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({})));
    let flat = render(&s);
    apply(&mut s, id, &("threeD.extrude", json!({"depth": 40})));
    let turned = differing(&flat, &render(&s), 24);
    assert!(turned > 200, "{turned} pixels differ between the solid and the flat bevel");
    let drawn = |s: &Session| vectorcraft_render::drawn_bounds(&s.doc().unwrap().doc, &node(s, NodeId(id))).unwrap();
    let solid = drawn(&s);
    apply(&mut s, id, &("distort.transform", json!({"scaleH": 150, "scaleV": 150})));
    let scaled = drawn(&s);
    for (was, is) in [(solid.width(), scaled.width()), (solid.height(), scaled.height())] {
        assert!((is - 1.5 * was).abs() < 1.0, "{was} becomes {is}");
    }
    let canvas = render(&s);
    let exported = differing(&canvas, &baked(&s), 24);
    assert!(exported < EDGES, "{exported} pixels of the exported art differ");
}

/// A bevel with more facets than a 3D effect takes is drawn and measured as its flat facets.
#[test]
fn a_bevel_with_too_many_facets_for_a_solid_stays_flat() {
    let mut s = session();
    let id = run(&mut s, "shape.ellipse", json!({"x": 50, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap();
    let fine = json!({"direction": "outside", "join": "round", "size": 20, "profile": "ruffleFrame4", "steps": 32});
    apply(&mut s, id, &(effects::VECTOR_BEVEL, fine));
    let drawn = |s: &Session| vectorcraft_render::drawn_bounds(&s.doc().unwrap().doc, &node(s, NodeId(id))).unwrap();
    let (flat, flat_bounds) = (render(&s), drawn(&s));
    apply(&mut s, id, &("threeD.extrude", json!({"depth": 40})));
    assert_eq!(differing(&flat, &render(&s), 8), 0, "on the canvas");
    assert_eq!(drawn(&s), flat_bounds);
    assert!(flat_bounds.width() > 130.0, "{flat_bounds:?} holds the bevel");
    // A halftone too fine for dots leaves those facets with their color adjustment.
    apply(&mut s, id, &("adjust.curves", json!({"points": "0,255 255,0"})));
    let inverted = render(&s);
    assert!(differing(&flat, &inverted, 24) > 2000, "the adjustment shows");
    apply(&mut s, id, &(HALFTONE, json!({"frequency": 300})));
    assert_eq!(differing(&inverted, &render(&s), 8), 0, "with the halftone");
}

/// A member of a knockout group with a bevel and a see-through stroke is one element in the dots: they are those
/// of the group that holds its expanded art.
#[test]
fn the_dots_of_a_knockout_group_take_a_beveled_member_as_one_element() {
    let (mut s, id) = square("path");
    run(&mut s, "paint.setStroke", json!({"color": "#2020c0"}));
    s.edit("Stroke", |d, _| {
        for item in &mut d.node_mut(NodeId(id)).unwrap().appearance.items {
            if let vectorcraft_doc::AppearanceItem::Stroke(stroke) = item {
                (stroke.width, stroke.opacity) = (24.0, 0.4);
            }
        }
        Ok(())
    })
    .unwrap();
    apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({})));
    let group = run(&mut s, "object.group", json!({"ids": [id]}))["id"].as_u64().unwrap();
    apply(&mut s, group, &(HALFTONE, json!({"frequency": 10})));
    let plain = render(&s);
    run(&mut s, "transparency.set", json!({"ids": [group], "knockout": "on"}));
    assert_eq!(differing(&plain, &render(&s), 8), 0, "one member has nothing to knock out");
}

/// The dots on the rim of a bevel that a Transform effect scales are drawn in a view that shows nothing else.
#[test]
fn a_view_of_a_scaled_outside_bevel_alone_shows_its_dots() {
    let (mut s, id) = square("path");
    apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 30})));
    apply(&mut s, id, &("distort.transform", json!({"scaleH": 200, "scaleV": 200})));
    apply(&mut s, id, &(HALFTONE, json!({"frequency": 10})));
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    // The square goes to 240 and its bevel to 300.
    let view = Affine::translate((-284.0, 0.0));
    let picture = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 200, view, &opts);
    let (black, _) = black_and_white(&picture, 0, 14);
    assert!(black > 50, "{black} black pixels in the bevel");
}

/// A screen too fine to make dots of the object leaves its bevel.
#[test]
fn a_halftone_too_fine_for_dots_leaves_the_bevel() {
    let bevel = (effects::VECTOR_BEVEL, json!({}));
    let fine = (HALFTONE, json!({"frequency": 300}));
    let (mut s, id) = square("path");
    apply(&mut s, id, &bevel);
    let alone = render(&s);
    apply(&mut s, id, &fine);
    assert_eq!(differing(&alone, &render(&s), 0), 0, "on the canvas");
    // The halftone that makes no dots can stay on the exported facets.
    let exported = differing(&alone, &render_document(&effects::bake_document(&s.doc().unwrap().doc).expect("effects to bake")), 24);
    assert!(exported < EDGES, "{exported} pixels of the exported art differ");
}

/// A color adjustment beside a halftone that is too fine to make dots recolors the shaded faces of a bevel or a
/// solid on the canvas, in the exports and after Expand Appearance. Without an adjustment the faces keep their
/// colors in all three.
#[test]
fn an_adjustment_beside_a_halftone_without_dots_recolors_the_shaded_faces_everywhere() {
    let bevel = (effects::VECTOR_BEVEL, json!({}));
    let extrude = ("threeD.extrude", json!({"depth": 20}));
    for (others, adjusted) in
        [(vec![&bevel], true), (vec![&bevel], false), (vec![&extrude], true), (vec![&extrude], false), (vec![&bevel, &extrude], true)]
    {
        let (mut s, id) = square("path");
        for other in &others {
            apply(&mut s, id, other);
        }
        let plain = render(&s);
        if adjusted {
            apply(&mut s, id, &("adjust.curves", json!({"points": "0,255 255,0"})));
        }
        let inverted = render(&s);
        assert_eq!(differing(&plain, &inverted, 24) > 2000, adjusted, "{others:?}: the adjustment shows");
        apply(&mut s, id, &(HALFTONE, json!({"frequency": 300})));
        assert_eq!(differing(&inverted, &render(&s), 8), 0, "{others:?}: on the canvas");
        let exported = render_document(&effects::bake_document(&s.doc().unwrap().doc).expect("effects to bake"));
        let exported = differing(&inverted, &exported, 24);
        assert!(exported < EDGES, "{others:?}: {exported} pixels of the exported art differ");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id]}));
        let expanded = differing(&inverted, &render(&s), 24);
        assert!(expanded < EDGES, "{others:?}: {expanded} pixels differ after Expand Appearance");
        assert!(node(&s, NodeId(id)).appearance.effects.is_empty(), "{others:?}: no effects are left");
    }
}

/// Object > Vector Halftone makes the dots that the effect draws, also in a bevel to the outside of the selected
/// object or of a member of the selected group.
#[test]
fn the_halftone_command_makes_dots_in_an_outside_bevel() {
    for grouped in [false, true] {
        let (mut s, mut id) = square("path");
        apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 20})));
        if grouped {
            id = run(&mut s, "object.group", json!({"ids": [id]}))["id"].as_u64().unwrap();
        }
        apply(&mut s, id, &(HALFTONE, json!({"frequency": 10})));
        let live = render(&s);
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "select.set", json!({"ids": [id]}));
        run(&mut s, "object.vectorHalftone", json!({"frequency": 10}));
        let made = render(&s);
        let (black, _) = black_and_white(&made, 12, 24);
        assert!(black > 200, "grouped {grouped}: {black} black pixels beside the square");
        let other = differing(&live, &made, 24);
        assert!(other < EDGES, "grouped {grouped}: {other} pixels differ from the effect");
    }
}

/// The shadow of a beveled object, which Clip to Art cuts off, does not count toward the most dots that Object >
/// Vector Halftone makes.
#[test]
fn a_far_shadow_leaves_the_halftone_command_its_dots() {
    let (mut s, id) = square("path");
    run(&mut s, "object.setBounds", json!({"x": 30, "y": 30, "width": 40, "height": 40}));
    apply(&mut s, id, &(effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 2})));
    let params = json!({"frequency": 100});
    let plain = run(&mut s, "object.vectorHalftone", params.clone())["dots"].as_u64().unwrap();
    assert!(plain > 0);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.set", json!({"ids": [id]}));
    apply(&mut s, id, &("stylize.dropShadow", json!({"x": 300, "y": 300})));
    let shadowed = run(&mut s, "object.vectorHalftone", params)["dots"].as_u64().unwrap();
    assert_eq!(shadowed, plain);
}

/// The box of what an object draws holds the facets of a bevel to the outside, and the dots made of them that
/// Clip to Art does not cut.
#[test]
fn the_drawn_bounds_hold_an_outside_bevel_and_its_dots() {
    let outside = (effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 20}));
    for halftone in [None, Some((HALFTONE, json!({"frequency": 10, "clip": false})))] {
        let (mut s, id) = square("path");
        apply(&mut s, id, &outside);
        if let Some(halftone) = &halftone {
            apply(&mut s, id, halftone);
        }
        let canvas = render(&s);
        let painted = |x: u32, y: u32| canvas.pixel(x, y) != [255, 255, 255, 255];
        let past_square = (0..200).flat_map(|y| (0..28).map(move |x| (x, y))).filter(|&(x, y)| painted(x, y)).count();
        assert!(past_square > 200, "{halftone:?}: {past_square} pixels painted beside the square");
        let area = vectorcraft_render::drawn_bounds(&s.doc().unwrap().doc, &node(&s, NodeId(id))).unwrap();
        // A pixel that the edge of the art crosses can lie partly outside.
        let held = area.inflate(1.0, 1.0);
        let inside = |x: u32, y: u32| held.contains(craft_geom::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
        let missed = (0..200).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|&(x, y)| painted(x, y) && !inside(x, y)).count();
        assert_eq!(missed, 0, "{halftone:?}: painted pixels outside {area:?}");
    }
}

/// The pixels of a picture of 200 x 200 that are not white.
fn painted(picture: &vectorcraft_render::Rendered) -> Vec<(u32, u32)> {
    (0..200).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|&(x, y)| picture.pixel(x, y) != [255, 255, 255, 255]).collect()
}

/// The pixels that `marked` paints more than 2 pixels outside the box of what `art` paints: its crop marks, when
/// `art` is the same object without them.
fn crop_mark_pixels(marked: &vectorcraft_render::Rendered, art: &vectorcraft_render::Rendered) -> Vec<(u32, u32)> {
    let art = painted(art);
    let span = |side: fn(&(u32, u32)) -> u32| art.iter().map(side).min().unwrap().saturating_sub(2)..=art.iter().map(side).max().unwrap() + 2;
    let (across, down) = (span(|p| p.0), span(|p| p.1));
    painted(marked).into_iter().filter(|(x, y)| !across.contains(x) || !down.contains(y)).collect()
}

/// How many of the pixels `marks` have nothing painted on them or beside them in `picture`.
fn unpainted(marks: &[(u32, u32)], picture: &vectorcraft_render::Rendered) -> usize {
    let painted: std::collections::HashSet<(u32, u32)> = painted(picture).into_iter().collect();
    let near = |&&(x, y): &&(u32, u32)| (x.saturating_sub(1)..=x + 1).any(|x| (y.saturating_sub(1)..=y + 1).any(|y| painted.contains(&(x, y))));
    marks.iter().filter(|mark| !near(mark)).count()
}

/// Every two effects that draw other art in place of an object look the same on the canvas, in the exports and
/// after Expand Appearance, in both orders. Crop marks are thinner than the tolerance for edges, so their pixels
/// are also looked up one by one. An effect of a new kind is in the list by itself.
#[test]
fn two_effects_that_make_art_expand_as_the_canvas_draws_them() {
    let makers: Vec<&str> = effects::effect_catalog().into_iter().map(|e| e.id).filter(|id| makes_art(id)).collect();
    for known in [effects::VECTOR_BEVEL, HALFTONE, effects::CROP_MARKS, "threeD.extrude", "threeD.revolve"] {
        assert!(makers.contains(&known), "{known} makes art");
    }
    let params = |id: &str| if id == HALFTONE { json!({"frequency": 10}) } else { json!({}) };
    let small_square = |with: &[&str]| {
        let (mut s, id) = square("path");
        // Its center. A revolved square goes 60 past its left side, and the crop marks go 27 past the art.
        run(&mut s, "object.setBounds", json!({"x": 130, "y": 100, "width": 60, "height": 60}));
        for effect in with {
            apply(&mut s, id, &(*effect, params(effect)));
        }
        (s, id)
    };
    let plain = render(&small_square(&[]).0);
    let mut differ = vec![];
    for (first, second) in makers.iter().flat_map(|a| makers.iter().map(move |b| (*a, *b))) {
        // An object has one 3D effect at most.
        if first == second || (effects::is_three_d(first) && effects::is_three_d(second)) {
            continue;
        }
        let (mut s, id) = small_square(&[first, second]);
        let canvas = render(&s);
        assert!(differing(&plain, &canvas, 24) > 200, "{first}, {second}: the effects show");
        let export = baked(&s);
        run(&mut s, "effect.expandAppearance", json!({"ids": [id]}));
        let expansion = render(&s);
        let (exported, expanded) = (differing(&canvas, &export, 24), differing(&canvas, &expansion, 24));
        if exported >= EDGES || expanded >= EDGES {
            differ.push(format!("{first}, {second}: {exported} pixels exported, {expanded} expanded"));
        }
        let Some(marked) = [(first, second), (second, first)].into_iter().find_map(|(a, b)| (a == effects::CROP_MARKS).then_some(b)) else {
            continue;
        };
        let unmarked = render(&small_square(&[marked]).0);
        let marks = crop_mark_pixels(&canvas, &unmarked);
        assert!(marks.len() > 150, "{first}, {second}: {} pixels of crop marks", marks.len());
        // One of the eight marks is twice this share of their pixels.
        for (way, picture) in [("exported", &export), ("expanded", &expansion)] {
            let (lost, added) = (unpainted(&marks, picture), unpainted(&crop_mark_pixels(picture, &unmarked), &canvas));
            if lost.max(added) * 16 > marks.len() {
                differ.push(format!("{first}, {second}: {lost} of {} pixels of crop marks not {way}, {added} added", marks.len()));
            }
        }
    }
    assert!(differ.is_empty(), "other art than on the canvas:\n{}", differ.join("\n"));
}
