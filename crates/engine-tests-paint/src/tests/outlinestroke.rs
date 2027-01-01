//! Outline Stroke (`object.path.outlineStroke`) and the live Outline Stroke effect produce the
//! stroke as the canvas paints it: dashes, arrowheads, width profiles, alignment, every stroke
//! item in order, with the stroke's opacity and blend mode moved to the new fill. Outline Stroke,
//! Expand's Stroke option and Flatten Transparency's Convert All Strokes to Outlines apply the
//! object's geometry effects and each stroke's own to the path before outlining that stroke.

use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, Node, NodeKind, PatternDef, StrokeLayer};

use crate::*;

include!("../../../engine/src/tests/support/outlinestroke.rs");

pub(super) fn path_of(n: &Node) -> PathData {
    match &n.kind {
        NodeKind::Path { path, .. } => path.clone(),
        NodeKind::Compound { children, .. } => PathData::new(children.iter().flat_map(|c| c.path_data().unwrap().subpaths.clone()).collect()),
        _ => panic!("not a path: {:?}", n.kind),
    }
}

fn area(n: &Node) -> f64 {
    craft_pathops::area(&path_of(n), FillRule::NonZero)
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn close(a: Rect, b: Rect, tol: f64) -> bool {
    near(a.x0, b.x0, tol) && near(a.y0, b.y0, tol) && near(a.x1, b.x1, tol) && near(a.y1, b.y1, tol)
}

#[test]
fn a_dashed_line_gives_one_subpath_per_dash() {
    let mut s = session();
    line(&mut s, json!({"weight": 4, "dash": [10, 10]}));
    let n = outline(&mut s);
    assert_eq!(path_of(&n).subpaths.len(), 5, "dashes at 0, 20, 40, 60 and 80");
    assert!(near(area(&n), 5.0 * 10.0 * 4.0, 0.5), "{}", area(&n));
    assert!(close(n.geometric_bounds().unwrap(), Rect::new(0.0, 48.0, 90.0, 52.0), 0.01));
}

#[test]
fn arrowheads_are_part_of_the_outline() {
    let mut s = session();
    line(&mut s, json!({"weight": 2, "endArrow": "Triangle"}));
    let n = outline(&mut s);
    // The 2 pt line plus an 8 × 8 triangle whose tip sits past the end point.
    let b = n.geometric_bounds().unwrap();
    assert!(b.x1 > 103.0 && near(b.height(), 8.0, 0.05), "{b:?}");
    assert!(area(&n) > 200.0 + 20.0, "{}", area(&n));
    assert_eq!(path_of(&n).subpaths.len(), 1, "line and head are one shape");
}

/// The anchors of the filled paths in `d` from the top left of their bounds, and the number of
/// subpaths they are in. A path whose stroke has paint fails.
fn filled_anchors(d: &vectorcraft_doc::Document) -> (Vec<craft_geom::Vec2>, usize) {
    let mut paths = vec![];
    let mut members = std::collections::BTreeSet::new();
    d.walk(|n| {
        // A compound path is read whole, not once more per member.
        if members.contains(&n.id) {
            return;
        }
        if let NodeKind::Compound { children, .. } = &n.kind {
            members.extend(children.iter().map(|c| c.id));
        }
        assert!(n.appearance.stroke().is_none_or(|s| s.paint.is_none()), "a stroke is left: {n:?}");
        // A clipping path paints nothing.
        if n.appearance.items.iter().any(|i| i.is_fill() && !i.paint().is_none()) {
            paths.push(path_of(n));
        }
    });
    let subpaths: Vec<_> = paths.into_iter().flat_map(|p| p.subpaths).collect();
    let at = PathData::new(subpaths.clone()).bounds().unwrap().origin();
    (subpaths.iter().flat_map(|s| &s.anchors).map(|a| a.p - at).collect(), subpaths.len())
}

/// The SVG and PDF files and the SVG that a copy puts on the clipboard hold the outline that
/// Expand and Outline Stroke make of a stroke with a width profile or a brush: the same subpaths
/// and anchors.
#[test]
fn exported_strokes_are_the_outline_that_expand_makes() {
    let star = json!({"cx": 200, "cy": 150, "radius1": 100, "radius2": 45, "points": 5});
    let line = json!({"x1": 50, "y1": 50, "x2": 250, "y2": 90});
    for (shape, params, stroke) in [
        ("shape.star", &star, json!({"weight": 30, "profile": "lens"})),
        ("shape.star", &star, json!({"weight": 30, "profile": "lens", "join": "round", "align": "inside"})),
        ("shape.star", &star, json!({"weight": 30, "profile": "taperEnd", "align": "outside"})),
        ("shape.line", &line, json!({"weight": 12, "profile": "lens", "endArrow": "Triangle"})),
        ("shape.star", &star, json!({"weight": 6})),
    ] {
        let mut s = session();
        s.execute(shape, params).unwrap();
        s.execute("paint.setFill", &json!({"none": true})).unwrap();
        s.execute("stroke.set", &stroke).unwrap();
        if stroke.get("profile").is_none() {
            s.execute("brush.apply", &json!({"name": "Tapered Stroke"})).unwrap();
        }
        s.execute("edit.copy", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let svg = vectorcraft_svg::export(doc, &Default::default());
        let pdf = vectorcraft_pdf::export(doc, &vectorcraft_pdf::PdfOptions::default()).unwrap();
        let written = [
            ("SVG", vectorcraft_svg::import(&svg).unwrap()),
            ("clipboard SVG", vectorcraft_svg::import(&s.clipboard_svg().unwrap()).unwrap()),
            ("PDF", vectorcraft_pdf::import(&pdf).unwrap()),
        ];
        for command in ["object.expand", "object.path.outlineStroke"] {
            s.execute(command, &json!({})).unwrap();
            let (expanded, subpaths) = filled_anchors(&s.doc().unwrap().doc);
            assert!(expanded.len() >= 8, "{command} {stroke}: {expanded:?}");
            for (format, back) in &written {
                let (anchors, count) = filled_anchors(back);
                assert_eq!((anchors.len(), count), (expanded.len(), subpaths), "{format} and {command}, {stroke}");
                let unmatched = |of: &[craft_geom::Vec2], to: &[craft_geom::Vec2]| -> Vec<craft_geom::Vec2> {
                    of.iter().copied().filter(|a| to.iter().all(|e| (*a - *e).hypot() > 0.02)).collect()
                };
                let far = unmatched(&anchors, &expanded);
                assert!(far.is_empty(), "{format} and {command}, {stroke}: {far:?} are not anchors of {expanded:?}");
                let missing = unmatched(&expanded, &anchors);
                assert!(missing.is_empty(), "{format} and {command}, {stroke}: {missing:?} are missing from {anchors:?}");
            }
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

/// Outline Stroke of a Lens-profile line covers 7/12 of the full-width rectangle.
#[test]
fn a_lens_profile_outlines_to_seven_twelfths_of_the_rectangle() {
    let mut s = session();
    line(&mut s, json!({"weight": 10, "profile": "lens"}));
    let n = outline(&mut s);
    // Each half of the lens swells on a cubic, flat at the middle (#5714).
    assert!(near(area(&n), 7.0 / 12.0 * 10.0 * 100.0, 2.0), "{}", area(&n));
}

#[test]
fn inside_alignment_keeps_the_outline_inside_the_path() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4, "align": "inside"})).unwrap();
    let g = outline(&mut s);
    let ring = &g.children().unwrap()[1];
    assert!(close(ring.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0), 0.01));
    assert!(near(area(ring), 100.0 * 100.0 - 92.0 * 92.0, 1.0), "{}", area(ring));
}

#[test]
fn stroke_opacity_and_blend_move_to_the_new_fill() {
    let mut s = session();
    line(&mut s, json!({"weight": 4}));
    s.execute("appearance.setItem", &json!({"index": 1, "opacity": 50, "blend": "multiply"})).unwrap();
    let n = outline(&mut s);
    let Some(AppearanceItem::Fill(f)) = n.appearance.items.first() else { panic!("{:?}", n.appearance) };
    assert!(near(f.opacity as f64, 0.5, 1e-6) && f.blend == BlendMode::Multiply, "{f:?}");
    assert!(n.opacity == 1.0 && n.blend == BlendMode::Normal);
}

#[test]
fn every_stroke_is_outlined_in_paint_order() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    // Items: fill, 1 pt stroke, then the new top stroke at 10 pt red.
    s.execute("appearance.setItem", &json!({"index": 2, "weight": 10, "color": "#ff0000"})).unwrap();
    let g = outline(&mut s);
    let ch = g.children().unwrap();
    assert_eq!(ch.len(), 3, "the fill, then both outlines");
    assert!(ch[0].appearance.items.iter().all(AppearanceItem::is_fill));
    assert!(close(ch[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0), 1e-9));
    assert!(close(ch[1].geometric_bounds().unwrap(), Rect::new(-0.5, -0.5, 100.5, 100.5), 0.01));
    assert!(close(ch[2].geometric_bounds().unwrap(), Rect::new(-5.0, -5.0, 105.0, 105.0), 0.01));
    assert_eq!(ch[2].appearance.fill().unwrap().paint.color().unwrap().to_hex(), "#ff0000");
    // One undo step restores the stroked rectangle.
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers[0].children().unwrap()[0].appearance.items.len(), 3);
}

/// The art that stands for an outlined path keeps the path's hidden, locked and knockout-shape
/// states, so a hidden member of a selected group stays hidden.
#[test]
fn outlined_art_keeps_the_hidden_locked_and_knockout_shape_states() {
    let mut s = session();
    // A filled and stroked square (a fill copy and an outline) and a stroked line (one outline).
    let sq = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let ln = line(&mut s, json!({"weight": 4}));
    s.execute("select.set", &json!({"ids": [sq.0, ln.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.edit("t", |d, _| {
        d.node_mut(sq).unwrap().visible = false;
        let l = d.node_mut(ln).unwrap();
        l.locked = true;
        l.knockout_shape = true;
        Ok(())
    })
    .unwrap();
    let g = outline(&mut s);
    let ch = g.children().unwrap();
    assert_eq!(ch.len(), 2);
    let (sq, ln) = (&ch[0], &ch[1]);
    assert!(!sq.visible && !sq.locked, "the square's art stays hidden: {sq:?}");
    assert_eq!(sq.children().unwrap().len(), 2, "a fill copy and the outline");
    assert!(sq.children().unwrap().iter().all(|c| c.visible && !c.locked), "showing it shows all of it: {sq:?}");
    assert!(ln.visible && ln.locked && ln.knockout_shape, "the line's outline stays locked: {ln:?}");
}

/// The live effect on a stroke item outlines that stroke (its own weight), not the top stroke.
#[test]
fn the_live_effect_outlines_the_stroke_it_sits_on() {
    let mut s = session();
    let id = line(&mut s, json!({"weight": 20}));
    // Items: the line's empty fill, its 20 pt stroke, then a new 2 pt top stroke.
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 2, "weight": 2})).unwrap();
    // The lower (20 pt) stroke gets the effect.
    s.execute("effect.apply", &json!({"effect": "path.outlineStroke", "item": 1})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let n = doc.node(id).unwrap();
    assert!(matches!(&n.appearance.items[1], AppearanceItem::Stroke(st) if st.width == 20.0 && st.effects.len() == 1), "{:?}", n.appearance.items);
    let baked = vectorcraft_render::effects::bake_document(doc).unwrap();
    let parts = baked.node(id).unwrap().children().unwrap().to_vec();
    assert!(near(parts[1].geometric_bounds().unwrap().height(), 20.0, 0.01), "{:?}", parts[1].geometric_bounds());
    assert!(near(parts[2].geometric_bounds().unwrap().height(), 0.0, 1e-9), "the top stroke keeps the line");
    // On the object's path, the effect outlines the top stroke.
    s.execute("effect.apply", &json!({"effect": "path.outlineStroke", "item": null, "params": {"onArt": false}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let n = doc.node(id).unwrap();
    let ctx = vectorcraft_render::effects::GeomContext::of(n);
    let g = vectorcraft_render::effects::apply_geometry_with(&n.appearance.effects, n.path_data().unwrap(), Rect::new(0.0, 50.0, 100.0, 50.0), &ctx);
    assert!(close(g.bounds().unwrap(), Rect::new(0.0, 49.0, 100.0, 51.0), 0.01), "{:?}", g.bounds());
    let area = craft_pathops::area(&g, FillRule::NonZero).abs();
    assert!(near(area, 200.0, 0.1), "the outline fills its box: {area}");
}

/// A 400 pt circle around (300, 300) with no fill and a black 20 pt stroke, selected, after five
/// passes of the Scallop tool (100 pt brush) along it: thousands of anchors whose curves cross
/// each other, too many overlapping turns for the stroke's outline to be united in one piece.
/// Returns the path's id and its spine.
fn scalloped_ring() -> (Session, NodeId, PathData) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let id = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 400, "height": 400})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 20})).unwrap();
    let ring: Vec<Value> = (0..=360)
        .map(|deg| {
            let (sin, cos) = f64::from(deg).to_radians().sin_cos();
            json!([300.0 + 200.0 * cos, 300.0 + 200.0 * sin])
        })
        .collect();
    for _ in 0..5 {
        s.execute("object.liquify", &json!({"tool": "scallop", "points": ring, "diameter": 100, "ids": [id.0]})).unwrap();
    }
    let spine = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    (s, id, spine)
}

/// Outline Stroke and Expand outline a 20 pt stroke along a heavily scalloped ring into a filled
/// shape that covers the ring's spine and leaves its center open.
#[test]
fn a_thick_stroke_on_a_heavily_scalloped_ring_is_outlined_and_expanded() {
    let (mut s, ring, spine) = scalloped_ring();
    let anchors: usize = spine.subpaths.iter().map(|sp| sp.anchors.len()).sum();
    assert!(anchors > 4000, "the ring is heavily scalloped: {anchors} anchors");
    for (command, params) in [("object.path.outlineStroke", json!({})), ("object.expand", json!({"object": false, "fill": false, "stroke": true}))] {
        s.execute("select.set", &json!({"ids": [ring.0]})).unwrap();
        let r = s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let n = s.doc().unwrap().doc.node(id).cloned().unwrap();
        assert!(
            matches!(n.appearance.items.as_slice(), [AppearanceItem::Fill(f)] if !f.paint.is_none()),
            "{command}: the stroke becomes a fill: {:?}",
            n.appearance.items
        );
        let shape = path_of(&n).to_bezpath();
        for a in spine.subpaths.iter().flat_map(|sp| sp.anchors.iter()).step_by(anchors / 40) {
            assert!(kurbo::Shape::contains(&shape, a.p), "{command}: the outline covers the spine at {:?}", a.p);
        }
        assert!(!kurbo::Shape::contains(&shape, (300.0, 300.0).into()), "{command}: the ring's center stays open");
        s.execute("edit.undo", &json!({})).unwrap();
        let back = s.doc().unwrap().doc.node(ring).and_then(|n| n.path_data().cloned());
        assert!(back.as_ref() == Some(&spine), "{command}: undo gives the ring back");
    }
}

#[test]
fn expand_appearance_checks_transformed_symbol_art_before_adjusting_colors() {
    let (mut s, _) = filled_path_with_complex_stroke();
    s.execute("effect.apply", &json!({"effect": "path.outlineStroke", "item": 1})).unwrap();
    let instance = NodeId(s.execute("symbol.new", &json!({"name": "Outlined"})).unwrap()["id"].as_u64().unwrap());
    s.execute(
        "effect.apply",
        &json!({"ids": [instance.0], "effect": "distort.transform", "params": {"scaleH": 200, "scaleV": 200, "strokes": true}}),
    )
    .unwrap();
    s.execute("effect.apply", &json!({"ids": [instance.0], "effect": "adjust.hueSaturation", "params": {"hue": 45}})).unwrap();
    let before = s.doc().unwrap();
    let doc = before.doc.clone();
    let undo = before.history.undo.len();
    let selection = before.selection.clone();

    let error = s.execute("effect.expandAppearance", &json!({"ids": [instance.0]})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    let after = s.doc().unwrap();
    assert_eq!(after.doc, doc);
    assert_eq!(after.history.undo.len(), undo);
    assert_eq!(after.selection, selection);

    s.edit("Hide the symbol's live outline", |d, _| {
        let mut member = None;
        d.symbols.iter().find(|s| s.name == "Outlined").unwrap().art.walk(&mut |n| {
            if n.appearance.stroke().is_some_and(|s| !s.effects.is_empty()) {
                member = Some(n.id);
            }
        });
        d.stored_node_mut(member.unwrap()).unwrap().appearance.stroke_mut().unwrap().effects[0].visible = false;
        Ok(())
    })
    .unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [instance.0]})).unwrap();
    assert!(!matches!(s.doc().unwrap().doc.node(instance).unwrap().kind, NodeKind::SymbolInstance { .. }));
}

#[test]
fn expand_appearance_checks_live_outlines_before_raster_replacement() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("effect.apply", &json!({"effect": "path.outlineStroke", "item": 1})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "item": null, "params": {"radius": 3}})).unwrap();
    let before = s.doc().unwrap();
    let doc = before.doc.clone();
    let undo = before.history.undo.len();
    let selection = before.selection.clone();

    let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    let after = s.doc().unwrap();
    assert_eq!(after.doc, doc);
    assert_eq!(after.history.undo.len(), undo);
    assert_eq!(after.selection, selection);

    s.execute("effect.setParams", &json!({"index": 0, "item": 1, "visible": false})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Image(_)));
}

#[test]
fn expand_appearance_checks_live_outlines_in_halftone_art() {
    for raster_parent in [false, true] {
        let (mut s, id) = filled_path_with_complex_stroke();
        s.execute("effect.apply", &json!({"effect": "path.outlineStroke", "item": 1})).unwrap();
        let sibling = translucent_rectangle(&mut s);
        s.execute("select.set", &json!({"ids": [id.0, sibling]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "params": {"frequency": 6, "clip": false}})).unwrap();
        let selected = if raster_parent {
            let parent = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
            parent
        } else {
            group
        };
        let before = render(&s).pixels;
        let doc = s.doc().unwrap().doc.clone();

        let error = s.execute("effect.expandAppearance", &json!({"ids": [selected]})).unwrap_err();
        assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
        assert_eq!(s.doc().unwrap().doc, doc);
        assert!(render(&s).pixels == before);

        s.execute("effect.setParams", &json!({"ids": [id.0], "index": 0, "item": 1, "visible": false})).unwrap();
        s.execute("effect.expandAppearance", &json!({"ids": [selected]})).unwrap();
    }
}

/// Expand Appearance reports a stroke that an envelope with Distort Appearance cannot outline
/// completely, and leaves the blurred envelope as it was.
#[test]
fn expand_appearance_checks_strokes_an_envelope_outlines() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    s.execute("effect.apply", &json!({"ids": [envelope], "effect": "blur.gaussian", "item": null, "params": {"radius": 3}})).unwrap();
    let before = s.doc().unwrap();
    let doc = before.doc.clone();
    let undo = before.history.undo.len();
    let node = doc.node(NodeId(envelope)).unwrap().clone();
    let evaluated = vectorcraft_render::effects::try_live_outlines(|| vectorcraft_render::effects::expand_live(Some(&doc), &node));
    assert!(evaluated.is_err(), "the envelope's evaluation reports the failed outline");

    let error = s.execute("effect.expandAppearance", &json!({"ids": [envelope]})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    for (command, params, expected) in [
        ("object.envelope.expand", json!({}), "Expand Envelope: the stroke is too complex to outline"),
        ("object.expand", json!({"object": true, "fill": false, "stroke": false}), "Expand Appearance: the stroke is too complex to outline"),
    ] {
        s.execute("select.set", &json!({"ids": [envelope]})).unwrap();
        assert_eq!(s.execute(command, &params).unwrap_err().to_string(), expected, "{command}");
        let after = s.doc().unwrap();
        assert_eq!(after.doc, doc, "{command}");
        assert_eq!(after.history.undo.len(), undo, "{command}");
    }
}

/// A hidden envelope whose stroke cannot be outlined does not keep Expand Appearance from making
/// the image of the blurred group that holds it.
#[test]
fn expand_appearance_skips_a_hidden_envelope_in_a_blurred_group() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    let sibling = translucent_rectangle(&mut s);
    s.execute("select.set", &json!({"ids": [envelope, sibling]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.edit("Hide the envelope", |d, _| {
        d.node_mut(NodeId(envelope)).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "blur.gaussian", "item": null, "params": {"radius": 3}})).unwrap();
    let before = render(&s);

    let out = s.execute("effect.expandAppearance", &json!({"ids": [group]})).unwrap();

    assert_eq!(out["ids"], json!([group]));
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(NodeId(group)).unwrap().kind, NodeKind::Image(_)), "the blurred group is an image");
    assert!(doc.node(NodeId(envelope)).is_none(), "the hidden envelope is gone");
    // The image shows the rectangle as the canvas did, and nothing where the envelope is.
    let after = render(&s);
    assert_eq!(after.pixel(5, 5), [255; 4]);
    assert_ne!(after.pixel(120, 120), [255; 4]);
    assert_eq!(after.pixel(120, 120), before.pixel(120, 120));
}

#[test]
fn expand_appearance_skips_a_zero_opacity_envelope_in_a_blurred_group() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    let sibling = translucent_rectangle(&mut s);
    s.execute("select.set", &json!({"ids": [envelope, sibling]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [envelope], "opacity": 0})).unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "blur.gaussian", "item": null, "params": {"radius": 3}})).unwrap();

    s.execute("effect.expandAppearance", &json!({"ids": [group]})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(NodeId(group)).unwrap().kind, NodeKind::Image(_)));
}

fn envelope_with_hidden_complex_stroke() -> (Session, u64) {
    let (mut s, id) = filled_path_with_complex_stroke();
    let sibling = translucent_rectangle(&mut s);
    s.execute("select.set", &json!({"ids": [id.0, sibling]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    s.edit("Hide the complex path", |d, _| {
        d.node_mut(id).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    (s, envelope)
}

/// Expand Appearance makes an image of a blurred envelope with a hidden stroke that cannot be outlined.
#[test]
fn expand_appearance_skips_hidden_members_of_a_visible_envelope() {
    let (mut s, envelope) = envelope_with_hidden_complex_stroke();
    s.execute("effect.apply", &json!({"ids": [envelope], "effect": "blur.gaussian", "item": null, "params": {"radius": 3}})).unwrap();

    s.execute("effect.expandAppearance", &json!({"ids": [envelope]})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(NodeId(envelope)).unwrap().kind, NodeKind::Image(_)));
}

/// Expand Appearance makes an image of a blurred group containing an envelope with a hidden stroke that cannot be outlined.
#[test]
fn expand_appearance_skips_hidden_members_of_an_envelope_in_a_blurred_group() {
    let (mut s, envelope) = envelope_with_hidden_complex_stroke();
    let sibling = translucent_rectangle(&mut s);
    s.execute("select.set", &json!({"ids": [envelope, sibling]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "blur.gaussian", "item": null, "params": {"radius": 3}})).unwrap();

    s.execute("effect.expandAppearance", &json!({"ids": [group]})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(NodeId(group)).unwrap().kind, NodeKind::Image(_)));
}

/// Expanding a Transform effect on an envelope with Distort Appearance reports a stroke in it that
/// cannot be outlined, and leaves the envelope as it was; a hidden one does not stop it and stays a
/// stroke.
#[test]
fn expand_appearance_checks_the_visible_strokes_of_an_envelope_with_a_transform_effect() {
    let (mut s, envelope) = envelope_with_hidden_complex_stroke();
    s.execute("effect.apply", &json!({"ids": [envelope], "effect": "distort.transform", "item": null, "params": {"moveH": 10}})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [envelope]})).unwrap();
    let mut hidden_strokes = 0;
    s.doc().unwrap().doc.node(NodeId(envelope)).unwrap().walk(&mut |n| {
        hidden_strokes += usize::from(!n.visible && n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(_))));
    });
    assert_eq!(hidden_strokes, 1, "the hidden stroke stays a stroke");

    s.execute("edit.undo", &json!({})).unwrap();
    s.edit("Show the complex path", |d, _| {
        fn show(n: &mut Node) {
            n.visible = true;
            n.children_mut().into_iter().flatten().for_each(|c| show(Arc::make_mut(c)));
        }
        show(d.node_mut(NodeId(envelope)).unwrap());
        Ok(())
    })
    .unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let error = s.execute("effect.expandAppearance", &json!({"ids": [envelope]})).unwrap_err();
    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, doc);

    // In a hidden group the envelope does not draw, though it is visible itself.
    s.execute("select.set", &json!({"ids": [envelope]})).unwrap();
    let hidden = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "distort.transform", "item": null, "params": {"moveH": 10}})).unwrap();
    s.edit("Hide the inner group", |d, _| {
        d.node_mut(NodeId(hidden)).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [group]})).unwrap();
}

#[test]
fn expand_appearance_refuses_incomplete_pattern_renders() {
    for (effect, params) in [("blur.gaussian", json!({"radius": 3})), ("addon.color.halftone", json!({"frequency": 6, "clip": false}))] {
        let mut s = session();
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 72, "height": 72})).unwrap()["id"].as_u64().unwrap());
        s.edit("Create five nested pattern tiles", |d, _| {
            let pattern = |depth| Paint::Pattern { pattern: format!("Tile {depth}"), xf: craft_geom::Affine::IDENTITY };
            let tile = Rect::new(0.0, 0.0, 12.0, 12.0);
            for depth in (1..=5).rev() {
                let paint = if depth == 5 { Paint::solid(Color::BLACK) } else { pattern(depth + 1) };
                let member = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0));
                d.patterns.push(PatternDef::new(&format!("Tile {depth}"), vec![Arc::new(member)]));
            }
            d.node_mut(id).unwrap().appearance = Appearance::basic(pattern(1), Paint::None, 0.0).into();
            Ok(())
        })
        .unwrap();
        s.execute("effect.apply", &json!({"effect": effect, "params": params})).unwrap();
        let before = s.doc().unwrap();
        let doc = before.doc.clone();
        let undo = before.history.undo.len();

        let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err();

        assert_eq!(error.to_string(), "Expand Appearance: the pattern nesting limit prevented a complete render", "{effect}");
        let after = s.doc().unwrap();
        assert_eq!(after.doc, doc);
        assert_eq!(after.history.undo.len(), undo);

        let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 20, "width": 24, "height": 24})).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"ids": [other], "effect": "path.offsetPath", "params": {"offset": 2}, "item": null})).unwrap();
        let result = s.execute("effect.expandAppearance", &json!({"ids": [id.0, other]})).unwrap();
        assert_eq!(result["ids"], json!([other]));
        assert_eq!(
            result["warning"],
            json!("Expand Appearance left some objects as they were because the pattern nesting limit prevented a complete render")
        );
        assert_eq!(s.doc().unwrap().doc.node(id), doc.node(id));

        s.edit("Remove one level of pattern nesting", |d, _| {
            d.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint =
                Paint::Pattern { pattern: "Tile 2".into(), xf: craft_geom::Affine::IDENTITY };
            Ok(())
        })
        .unwrap();
        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    }
}

#[test]
fn outline_stroke_checks_a_live_stroke_effect_after_its_rectangle_effect() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
    s.edit("Add rectangle and Outline Stroke effects", |d, _| {
        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        for effect in ["convertToShape.rectangle", "path.outlineStroke"] {
            stroke.effects.push(vectorcraft_render::effects::new_effect(effect, &json!({})).unwrap());
        }
        Ok(())
    })
    .unwrap();

    let n = outline(&mut s);

    assert!(matches!(n.appearance.items.as_slice(), [AppearanceItem::Fill(f)] if !f.paint.is_none()));
    assert!(!path_of(&n).is_empty());
}

fn rectangle_with_complex_pattern(brush: Option<&str>, random_transform: bool, random_brush: bool) -> (Session, NodeId) {
    let (mut s, id) = filled_path_with_complex_stroke();
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap();
    let rect = NodeId(rect["id"].as_u64().unwrap());
    s.edit("Fill the rectangle with a pattern", |d, _| {
        let mut tile = d.remove(id).unwrap();
        let appearance = &mut Arc::make_mut(&mut tile).appearance;
        appearance.stroke_mut().unwrap().brush = brush.map(str::to_owned);
        if random_brush {
            let brushed = StrokeLayer { brush: Some("Confetti".into()), ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            appearance.items.push(AppearanceItem::Stroke(brushed));
        }
        if random_transform {
            let params = json!({"moveH": 4, "random": true});
            appearance.effects.push(vectorcraft_render::effects::new_effect("distort.transform", &params).unwrap());
        }
        let pattern = "Complex stroke";
        d.patterns.push(PatternDef::new(pattern, vec![tile]));
        // Translation alone leaves strokes live unless the brush needs baking.
        let xf = if random_brush { craft_geom::Affine::translate((2.0, 1.0)) } else { craft_geom::Affine::scale_non_uniform(2.0, 1.0) };
        d.node_mut(rect).unwrap().appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: pattern.into(), xf };
        Ok(())
    })
    .unwrap();
    (s, rect)
}

#[test]
fn expand_keeps_a_pattern_fill_when_a_tile_stroke_cannot_be_outlined() {
    for (brush, random_transform, random_brush) in
        [(Some("Missing brush"), false, false), (None, false, false), (None, true, false), (None, false, true)]
    {
        let (mut s, _) = rectangle_with_complex_pattern(brush, random_transform, random_brush);
        let before = s.doc().unwrap().doc.clone();

        assert!(s.execute("object.expand", &json!({"object": false, "fill": true, "stroke": false})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn expand_keeps_the_failing_pattern_and_expands_the_fill_above_it() {
    let (mut s, rect) = rectangle_with_complex_pattern(None, false, false);
    s.edit("Add a pattern fill above the complex pattern", |d, _| {
        let square = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        // Few tiles are over no limit, so that only the stroke that cannot be outlined keeps the fill.
        d.patterns.iter_mut().find(|p| p.name == "Complex stroke").unwrap().tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(PatternDef::new("Square", vec![Arc::new(square)]));
        let paint = Paint::Pattern { pattern: "Square".into(), xf: craft_geom::Affine::scale_non_uniform(2.0, 1.0) };
        d.node_mut(rect).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(paint)));
        Ok(())
    })
    .unwrap();

    let result = s.execute("object.expand", &json!({"object": false, "fill": true, "stroke": false})).unwrap();

    assert_eq!(result["warningDetails"], json!([crate::cmd::expand::TILE_ART_LEFT]));
    let id = NodeId(result["ids"][0].as_u64().unwrap());
    let mut patterns = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
        for item in &n.appearance.items {
            if let AppearanceItem::Fill(fill) = item
                && let Paint::Pattern { pattern, .. } = &fill.paint
            {
                patterns.push(pattern.as_str());
            }
        }
    });
    assert_eq!(patterns, ["Complex stroke"]);
}

#[test]
fn flatten_transparency_skips_outline_failure_at_zero_object_opacity() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    let error = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap_err();
    assert_eq!(error.to_string(), "Outline Stroke: the stroke is too complex to outline", "at 50%");
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 0})).unwrap();

    assert_flattening_keeps_unseen(&mut s, id);
}

/// Flatten Transparency keeps the object `id`, which draws nothing, as it is, and the page shows nothing.
fn assert_flattening_keeps_unseen(s: &mut Session, id: NodeId) {
    let before = s.doc().unwrap().doc.node(id).unwrap().clone();

    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();

    assert_eq!(s.doc().unwrap().doc.node(id), Some(&before));
    assert!(render(s).pixels == vec![255; 400 * 300 * 4], "the page stays white");
}

/// A 0% opacity group hides a knockout group inside it, so the failure inside is ignored.
#[test]
fn flatten_transparency_skips_outline_failure_in_a_knockout_group_inside_a_zero_opacity_group() {
    let (mut s, _) = filled_path_with_complex_stroke();
    let knockout = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [knockout], "knockout": "on"})).unwrap();
    let outer = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [outer], "opacity": 50, "knockout": "off"})).unwrap();
    let error = s.execute("object.flattenTransparency", &json!({"ids": [outer]})).unwrap_err();
    assert_eq!(error.to_string(), "Outline Stroke: the stroke is too complex to outline", "at 50%");
    s.execute("transparency.set", &json!({"ids": [outer], "opacity": 0})).unwrap();

    assert_flattening_keeps_unseen(&mut s, NodeId(outer));
}

#[test]
fn flatten_transparency_flattens_the_fill_under_a_transparent_complex_stroke() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.edit("Make the stroke transparent", |d, _| {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().opacity = 0.0;
        Ok(())
    })
    .unwrap();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();

    let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "strokesToOutlines": false})).unwrap();

    assert!(result["vector"].as_u64().unwrap() + result["rasterized"].as_u64().unwrap() > 0);
}

#[test]
fn flatten_transparency_keeps_a_disjoint_path_with_a_complex_stroke() {
    let (mut s, id) = filled_path_with_complex_stroke();
    let rect = translucent_rectangle(&mut s);
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let node = s.doc().unwrap().doc.node(id).unwrap().clone();

    let r = s.execute("object.flattenTransparency", &json!({"strokesToOutlines": false})).unwrap();

    assert!(r["vector"].as_u64().unwrap() > 0);
    assert_eq!(s.doc().unwrap().doc.node(id), Some(&node));
}

#[test]
fn flatten_transparency_keeps_a_hidden_path_with_a_complex_stroke() {
    for through_ancestor in [false, true] {
        let (mut s, id) = filled_path_with_complex_stroke();
        let hidden = if through_ancestor { s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap() } else { id.0 };
        let visible = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [visible], "color": "#000000"})).unwrap();
        s.execute("select.set", &json!({"ids": [hidden, visible]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.edit("Hide the complex stroke's art", |d, _| {
            d.node_mut(NodeId(hidden)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        let rect = translucent_rectangle(&mut s);
        let node = s.doc().unwrap().doc.node(id).unwrap().clone();

        let out = s.execute("object.flattenTransparency", &json!({"ids": [group, rect], "strokesToOutlines": true})).unwrap();

        assert!(out["vector"].as_u64().unwrap() > 0);
        assert_eq!(s.doc().unwrap().doc.node(id), Some(&node));
    }
}

/// With every stroke outlined, a path at 0% opacity in a kept group stays as it is when its stroke cannot be
/// outlined, and the stroke of the path that shows beside it becomes an outline.
#[test]
fn flatten_transparency_outlines_the_strokes_beside_a_kept_path_at_zero_opacity() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 0})).unwrap();
    let visible = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [visible], "color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [visible], "weight": 4})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, visible]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let node = s.doc().unwrap().doc.node(id).unwrap().clone();
    let before = render(&s);
    assert_eq!(before.pixel(40, 20), [0, 0, 0, 255], "the stroke shows");

    let out = s.execute("object.flattenTransparency", &json!({"ids": [group], "strokesToOutlines": true})).unwrap();

    assert_eq!(out["ids"], json!([group]), "the group is kept");
    assert_eq!(differing(&before, &render(&s), 8), 0, "the outline looks like the stroke");
    assert_eq!(s.doc().unwrap().doc.node(id), Some(&node));
    let mut stroked = vec![];
    s.doc().unwrap().doc.node(NodeId(group)).unwrap().walk(&mut |n| {
        if n.appearance.stroke().is_some_and(|stroke| !stroke.paint.is_none()) {
            stroked.push(n.id);
        }
    });
    assert_eq!(stroked, [id], "the other stroke is an outline");
}

#[test]
fn flatten_transparency_keeps_an_opaque_fill_with_a_transparent_complex_stroke() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.edit("Make the stroke transparent", |d, _| {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().opacity = 0.0;
        Ok(())
    })
    .unwrap();
    let rect = translucent_rectangle(&mut s);
    let node = s.doc().unwrap().doc.node(id).unwrap().clone();

    let out = s.execute("object.flattenTransparency", &json!({"ids": [id.0, rect], "strokesToOutlines": true})).unwrap();

    assert!(out["vector"].as_u64().unwrap() > 0);
    assert_eq!(s.doc().unwrap().doc.node(id), Some(&node));
}

#[test]
fn flatten_transparency_retries_kept_art_without_the_transparent_complex_stroke() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.edit("Hide the complex stroke and add an ordinary stroke", |d, _| {
        let appearance = &mut d.node_mut(id).unwrap().appearance;
        appearance.stroke_mut().unwrap().opacity = 0.0;
        appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.5)));
        Ok(())
    })
    .unwrap();
    let rect = translucent_rectangle(&mut s);

    let out = s.execute("object.flattenTransparency", &json!({"ids": [id.0, rect], "strokesToOutlines": true})).unwrap();

    assert!(out["vector"].as_u64().unwrap() > 0);
    let kept = NodeId(out["ids"][0].as_u64().unwrap());
    let kept = s.doc().unwrap().doc.node(kept).unwrap();
    assert!(kept.children().is_some_and(|children| children.len() > 1));
    kept.walk(&mut |n| assert!(!n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(_)))));
}

/// Flatten Transparency replaces the translucent rectangle even when an unused pattern tile
/// contains a path with a stroke too complex to outline.
#[test]
fn flatten_transparency_ignores_a_complex_stroke_in_an_unused_pattern() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.edit("Add an unused pattern", |d, _| {
        let mut tile = d.remove(id).unwrap();
        let paint = tile.appearance.stroke().unwrap().paint.clone();
        // A brushed stroke makes pattern preparation try to outline the path's strokes.
        let brushed = StrokeLayer { brush: Some("3 pt. Round".into()), ..StrokeLayer::new(paint, 1.0) };
        Arc::make_mut(&mut tile).appearance.items.push(AppearanceItem::Stroke(brushed));
        d.patterns.push(PatternDef::new("Unused", vec![tile]));
        Ok(())
    })
    .unwrap();
    let rect = translucent_rectangle(&mut s);

    let r = s.execute("object.flattenTransparency", &json!({"ids": [rect], "strokesToOutlines": false})).unwrap();

    assert!(r["vector"].as_u64().unwrap() > 0);
}

fn render(s: &Session) -> vectorcraft_render::Rendered {
    let doc = s.doc().unwrap().doc.clone();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&doc, 400, 300, craft_geom::Affine::IDENTITY, &opts)
}

/// Pixels whose color differs by more than `tol` in any channel.
fn differing(a: &vectorcraft_render::Rendered, b: &vectorcraft_render::Rendered, tol: u8) -> usize {
    a.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > tol))
        .count()
}

/// Does `n` or anything in it have a geometry effect, its own or a fill's or stroke's?
fn has_geometry_effects(n: &Node) -> bool {
    let geometry = |e: &vectorcraft_doc::Effect| vectorcraft_render::effects::is_geometry(&e.id);
    let mut found = false;
    n.walk(&mut |m| found |= m.appearance.effects.iter().any(geometry) || m.appearance.items.iter().any(|i| i.effects().iter().any(geometry)));
    found
}

/// A selected 100 pt square at (150, 100) with a 4 pt black stroke and fill `fill` (paint.setFill's),
/// and `effects` (effect.apply's `effect` and `params`) on appearance item `item` (`null`: on the
/// object).
fn square_with(s: &mut Session, fill: Value, item: Value, effects: &[(&str, Value)]) {
    s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &fill).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    for (effect, params) in effects {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "item": item})).unwrap();
    }
}

#[test]
fn outlining_keeps_the_width_used_by_a_live_outline_on_a_fill() {
    for (command, params) in [("object.path.outlineStroke", json!({})), ("object.expand", json!({"object": false, "fill": false, "stroke": true}))] {
        for fill_on_top in [false, true] {
            let mut s = session();
            square_with(&mut s, json!({"color": "#ff0000"}), json!(0), &[("path.outlineStroke", json!({}))]);
            s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
            s.execute("stroke.set", &json!({"weight": 20})).unwrap();
            s.execute("appearance.setItem", &json!({"index": 1, "opacity": 50})).unwrap();
            if fill_on_top {
                s.execute("appearance.moveItem", &json!({"from": 0, "to": 1})).unwrap();
            }
            let before = render(&s);
            let result = s.execute(command, &params).unwrap();
            let id = NodeId(result["ids"][0].as_u64().unwrap());
            let outlined = s.doc().unwrap().doc.node(id).unwrap();
            assert!(!has_geometry_effects(outlined));
            assert_eq!(differing(&before, &render(&s), 1), 0, "{command}, fill on top: {fill_on_top}");
        }
    }
}

#[test]
fn expand_reports_out_of_canvas_stroke_and_rolls_back_the_object_stage() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": vectorcraft_doc::MAX_COORD - 20.0, "y": 70, "width": 10, "height": 30})).unwrap();
    s.execute("stroke.set", &json!({"weight": 40})).unwrap();
    let before = s.doc().unwrap();
    let doc = before.doc.clone();
    let history = (before.history.undo.len(), before.history.redo.len(), before.history.step());
    let selection = before.selection.clone();
    let error = s.execute("object.path.outlineStroke", &json!({})).unwrap_err();
    assert!(error.to_string().contains("coordinates out of range"), "{error}");
    let error = s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": true})).unwrap_err();
    assert!(error.to_string().contains("coordinates out of range"), "{error}");
    let after = s.doc().unwrap();
    assert_eq!(after.doc, doc);
    assert_eq!((after.history.undo.len(), after.history.redo.len(), after.history.step()), history);
    assert_eq!(after.selection, selection);
}

/// The geometry effects the tests put on the stroke or on the object.
fn geometry_effects() -> [(&'static str, Value); 2] {
    [("path.offsetPath", json!({"offset": 10})), ("distort.zigZag", json!({"size": 6, "ridges": 3}))]
}

/// The commands that outline strokes: Outline Stroke, Expand with Stroke alone, and Flatten
/// Transparency with Convert All Strokes to Outlines.
fn outlining() -> [(&'static str, Value); 3] {
    [
        ("object.path.outlineStroke", json!({})),
        ("object.expand", json!({"object": false, "fill": false, "stroke": true})),
        ("object.flattenTransparency", json!({"strokesToOutlines": true})),
    ]
}

/// What `command` with `params` leaves in place of the selected object.
fn outlined_by(s: &mut Session, command: &str, params: &Value) -> Node {
    let r = s.execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

/// For each command in [`outlining`] and each of [`geometry_effects`] on `item` of a square filled
/// with `fill`: the pixels that differ by more than 64 from the canvas before, and whether a
/// geometry effect is left on the result.
fn outlined_as_drawn(fill: Value, item: Value) -> Vec<(&'static str, &'static str, usize, bool)> {
    let mut results = vec![];
    for (command, p) in outlining() {
        for (effect, params) in geometry_effects() {
            let mut s = session();
            square_with(&mut s, fill.clone(), item.clone(), &[(effect, params)]);
            let before = render(&s);
            let n = outlined_by(&mut s, command, &p);
            results.push((command, effect, differing(&before, &render(&s), 64), has_geometry_effects(&n)));
        }
    }
    results
}

/// What [`outlined_as_drawn`] gives when every outline looks as the canvas drew the object.
fn as_drawn() -> Vec<(&'static str, &'static str, usize, bool)> {
    outlining().iter().flat_map(|(command, _)| geometry_effects().map(|(effect, _)| (*command, effect, 0, false))).collect()
}

/// A stroke's own geometry effects reshape the path it strokes, as on the canvas: the outline is
/// the stroke of the offset or zig-zagged path, not the stroke's outline offset or zig-zagged.
#[test]
fn a_geometry_effect_on_the_stroke_shapes_the_path_it_outlines() {
    assert_eq!(outlined_as_drawn(json!({"none": true}), json!(1)), as_drawn());
    // The stroke of the square offset by 10: 4 pt wide around a 120 pt square.
    let mut s = session();
    square_with(&mut s, json!({"none": true}), json!(1), &[("path.offsetPath", json!({"offset": 10}))]);
    let n = outline(&mut s);
    assert!(close(n.geometric_bounds().unwrap(), Rect::new(138.0, 88.0, 262.0, 212.0), 0.01), "{:?}", n.geometric_bounds());
    assert!(near(area(&n), 124.0 * 124.0 - 116.0 * 116.0, 2.0), "{}", area(&n));
}

/// A stroke whose geometry effect leaves no path paints nothing on the canvas, and outlining it
/// replaces the live stroke with an empty group.
#[test]
fn a_stroke_its_effects_empty_is_outlined_to_nothing() {
    for (command, p) in outlining() {
        let mut s = session();
        square_with(&mut s, json!({"none": true}), json!(1), &[("path.offsetPath", json!({"offset": -60}))]);
        let before = render(&s);
        let n = outlined_by(&mut s, command, &p);
        assert!(matches!(&n.kind, NodeKind::Group { children, .. } if children.is_empty()), "{command}: {n:?}");
        let mut stroked = false;
        for layer in &s.doc().unwrap().doc.layers {
            layer.walk(&mut |m| stroked |= m.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_))));
        }
        assert!(!stroked, "{command} left a live stroke");
        assert_eq!(differing(&before, &render(&s), 64), 0, "{command}");
    }
}

/// A drop shadow on a stroke with a geometry effect stays on the outline, which draws as the
/// stroke did.
#[test]
fn the_outline_of_a_reshaped_stroke_keeps_its_drop_shadow() {
    let mut s = session();
    square_with(&mut s, json!({"none": true}), json!(1), &[("path.offsetPath", json!({"offset": 10})), ("stylize.dropShadow", json!({}))]);
    let before = render(&s);
    let n = outline(&mut s);
    let kept: Vec<&str> = n.appearance.items.iter().flat_map(|i| i.effects()).map(|e| e.id.as_str()).collect();
    assert_eq!(kept, ["stylize.dropShadow"]);
    assert_eq!(differing(&before, &render(&s), 64), 0, "the shadowed outline draws as the stroke did");
}

/// A Transform effect after a drop shadow, on the object or on the stroke (brushed or not), turns
/// and scales the shadow on the canvas; outlining the stroke keeps the shadow the canvas drew.
#[test]
fn a_shadow_before_a_transform_outlines_as_the_canvas_draws_it() {
    let effects = [
        ("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100})),
        ("distort.transform", json!({"scaleH": 50, "scaleV": 50, "rotate": 90})),
    ];
    for (item, brush) in [(Value::Null, false), (json!(1), false), (json!(1), true)] {
        // Flatten Transparency draws a brushed stroke's drop shadow differently with or without a
        // Transform effect, so the brushed stroke is checked with the other two commands.
        for (command, p) in outlining().into_iter().filter(|(command, _)| !(brush && *command == "object.flattenTransparency")) {
            let mut s = session();
            square_with(&mut s, json!({"color": "#ff0000"}), item.clone(), &effects);
            if brush {
                s.execute("brush.apply", &json!({"name": "Tapered Stroke"})).unwrap();
            }
            let before = render(&s);
            outlined_by(&mut s, command, &p);
            assert_eq!(differing(&before, &render(&s), 64), 0, "{command}, item {item}, brush {brush}");
        }
    }
}

/// The object's Transform effect turns and scales the drop shadow of its stroke (brushed or not)
/// on the canvas; outlining the stroke keeps the shadow the canvas drew.
#[test]
fn a_strokes_shadow_under_the_objects_transform_outlines_as_the_canvas_draws_it() {
    for brush in [false, true] {
        for (command, p) in outlining().into_iter().filter(|(command, _)| !(brush && *command == "object.flattenTransparency")) {
            let mut s = session();
            square_with(
                &mut s,
                json!({"color": "#ff0000"}),
                json!(1),
                &[("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100}))],
            );
            s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 100, "rotate": 90}})).unwrap();
            if brush {
                s.execute("brush.apply", &json!({"name": "Tapered Stroke"})).unwrap();
            }
            let before = render(&s);
            outlined_by(&mut s, command, &p);
            assert_eq!(differing(&before, &render(&s), 64), 0, "{command}, brush {brush}");
        }
    }
}

/// The brush art of a brushed stroke with a geometry effect follows the path the effect makes.
#[test]
fn a_brush_draws_along_the_path_the_stroke_effects_make() {
    let mut s = session();
    square_with(&mut s, json!({"none": true}), json!(1), &[("path.offsetPath", json!({"offset": 10}))]);
    s.execute("brush.apply", &json!({"name": "Tapered Stroke"})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let st = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().cloned().unwrap();
    assert!(st.brush.is_some() && st.effects.len() == 1, "{st:?}");
    let before = render(&s);
    let n = outline(&mut s);
    assert!(!vectorcraft_brush::has_brush(&n) && !has_geometry_effects(&n), "brush art: {n:?}");
    assert_eq!(differing(&before, &render(&s), 64), 0, "the brush art draws as the brushed stroke did");
}

/// The object's geometry effects reshape the path its fills paint and its strokes outline, as on
/// the canvas, and do not stay on the result.
#[test]
fn a_geometry_effect_on_the_object_shapes_the_path_it_outlines() {
    assert_eq!(outlined_as_drawn(json!({"color": "#33aa55"}), Value::Null), as_drawn());
}

/// The canvas paints a gradient fill or stroke on each copy that the object's Transform effect
/// makes by itself; the outlined result draws the same, with the gradient fitted to each copy.
#[test]
fn each_transform_copy_keeps_its_own_gradient() {
    let mut differ = vec![];
    for on_stroke in [false, true] {
        for (command, p) in outlining() {
            let mut s = session();
            let fill = if on_stroke { json!({"none": true}) } else { json!({"gradient": {"kind": "linear"}}) };
            square_with(&mut s, fill, Value::Null, &[("distort.transform", json!({"moveH": 120, "copies": 1}))]);
            if on_stroke {
                s.execute("paint.setStroke", &json!({"gradient": {"kind": "linear"}})).unwrap();
                s.execute("stroke.set", &json!({"weight": 12})).unwrap();
            }
            let before = render(&s);
            outlined_by(&mut s, command, &p);
            differ.push((on_stroke, command, differing(&before, &render(&s), 64)));
        }
    }
    let none_differ: Vec<_> = [false, true].into_iter().flat_map(|on_stroke| outlining().map(|(command, _)| (on_stroke, command, 0))).collect();
    assert_eq!(differ, none_differ);
}

/// With Scale Strokes & Effects on, the canvas draws the stroke of a solid square that its
/// Transform effect scales to 200% at 8 pt; the outlined result draws the same.
#[test]
fn a_transform_that_scales_strokes_outlines_the_scaled_stroke() {
    let scale = json!({"scaleH": 200, "scaleV": 200, "strokes": true});
    let mut differ = vec![];
    for (command, p) in outlining() {
        let mut s = session();
        square_with(&mut s, json!({"color": "#33aa55"}), Value::Null, &[("distort.transform", scale.clone())]);
        let before = render(&s);
        outlined_by(&mut s, command, &p);
        differ.push((command, differing(&before, &render(&s), 64)));
    }
    let none_differ: Vec<_> = outlining().map(|(command, _)| (command, 0)).into_iter().collect();
    assert_eq!(differ, none_differ);
}

/// Random in a Transform effect takes its seed from the object's id. The outline draws as the
/// canvas drew the object with Random in a Transform effect that copies a gradient square, in a
/// Transform effect on the stroke of such a square, and in a Transform effect on the fill of a
/// plain square.
#[test]
fn outlines_keep_the_random_transforms_the_canvas_drew() {
    let random = json!({"moveH": 30, "moveV": 30, "rotate": 40, "random": true});
    let cases = [
        ("random copies", json!({"gradient": {"kind": "linear"}}), json!({"moveH": 120, "rotate": 30, "copies": 1, "random": true}), None),
        ("copies, random stroke", json!({"gradient": {"kind": "linear"}}), json!({"moveH": 120, "copies": 1}), Some(1)),
        ("random fill", json!({"color": "#33aa55"}), json!({}), Some(0)),
    ];
    let mut differ = vec![];
    for (case, fill, object, item) in &cases {
        for (command, p) in outlining() {
            let mut s = session();
            square_with(&mut s, fill.clone(), Value::Null, &[]);
            if object != &json!({}) {
                s.execute("effect.apply", &json!({"effect": "distort.transform", "params": object})).unwrap();
            }
            s.execute("stroke.set", &json!({"weight": 12})).unwrap();
            if let Some(item) = item {
                s.execute("effect.apply", &json!({"effect": "distort.transform", "params": random, "item": item})).unwrap();
            }
            let before = render(&s);
            outlined_by(&mut s, command, &p);
            differ.push((*case, command, differing(&before, &render(&s), 64)));
        }
    }
    let none_differ: Vec<_> = cases.iter().flat_map(|(case, ..)| outlining().map(|(command, _)| (*case, command, 0))).collect();
    assert_eq!(differ, none_differ);
}

/// For each command in [`outlining`] on a stroke-only square with `effects` on appearance item
/// `item`: the pixels that differ by more than 64 from the canvas before, whether a geometry
/// effect is left on the result, and (for Outline Stroke) the outline's box and area.
fn outlined_square(item: Value, effects: &[(&str, Value)], hide: bool) -> (Vec<(&'static str, usize, bool)>, Rect, f64) {
    let mut results = vec![];
    let mut shape = (Rect::ZERO, 0.0);
    for (command, p) in outlining() {
        let mut s = session();
        square_with(&mut s, json!({"none": true}), item.clone(), effects);
        if hide {
            for index in 0..effects.len() {
                s.execute("effect.setParams", &json!({"index": index, "visible": false, "item": item})).unwrap();
            }
        }
        let before = render(&s);
        let n = outlined_by(&mut s, command, &p);
        if command == "object.path.outlineStroke" {
            shape = (n.geometric_bounds().unwrap(), area(&n));
        }
        results.push((command, differing(&before, &render(&s), 64), has_geometry_effects(&n)));
    }
    (results, shape.0, shape.1)
}

/// What [`outlined_square`] gives for each command when the outline draws as the canvas did and
/// keeps no geometry effect.
fn drawn_plain() -> Vec<(&'static str, usize, bool)> {
    outlining().map(|(command, _)| (command, 0, false)).into_iter().collect()
}

/// A path with no effects outlines its own stroke: 4 pt wide around the 100 pt square.
#[test]
fn a_path_without_effects_outlines_its_own_stroke() {
    let (results, bounds, a) = outlined_square(Value::Null, &[], false);
    assert_eq!(results, drawn_plain());
    assert!(close(bounds, Rect::new(148.0, 98.0, 252.0, 202.0), 0.01), "{bounds:?}");
    assert!(near(a, 104.0 * 104.0 - 96.0 * 96.0, 0.5), "{a}");
}

/// Round Corners on the object rounds the path whose stroke is outlined, with the radius in
/// points as the canvas draws it: corners of radius 12 outside and 8 inside.
#[test]
fn round_corners_on_the_object_round_the_stroke_it_outlines() {
    let (results, bounds, a) = outlined_square(Value::Null, &[("stylize.roundCorners", json!({"radius": 10}))], false);
    assert_eq!(results, drawn_plain());
    assert!(close(bounds, Rect::new(148.0, 98.0, 252.0, 202.0), 0.01), "{bounds:?}");
    let rounded = 104.0 * 104.0 - 96.0 * 96.0 - (4.0 - std::f64::consts::PI) * (12.0 * 12.0 - 8.0 * 8.0);
    assert!(near(a, rounded, 2.0), "{a}, rounded {rounded}");
}

/// A hidden geometry effect, on the object or on the stroke, does not draw on the canvas and does
/// not shape the outline.
#[test]
fn a_hidden_geometry_effect_does_not_shape_the_outline() {
    for item in [Value::Null, json!(1)] {
        let (results, bounds, a) = outlined_square(item.clone(), &geometry_effects(), true);
        let drawn: Vec<_> = results.iter().map(|(command, differ, _)| (*command, *differ)).collect();
        assert_eq!(drawn, drawn_plain().into_iter().map(|(command, differ, _)| (command, differ)).collect::<Vec<_>>(), "item {item}");
        assert!(close(bounds, Rect::new(148.0, 98.0, 252.0, 202.0), 0.01), "item {item}: {bounds:?}");
        assert!(near(a, 104.0 * 104.0 - 96.0 * 96.0, 0.5), "item {item}: {a}");
    }
}

/// An effect on the object that is not a geometry effect, such as a Gaussian Blur, stays on the
/// result of Outline Stroke and Expand while the geometry effect shapes the path. Flatten
/// Transparency renders raster effects into an image instead.
#[test]
fn an_effect_that_is_not_geometry_stays_on_the_result() {
    for (command, p) in outlining().into_iter().filter(|(command, _)| *command != "object.flattenTransparency") {
        let mut s = session();
        square_with(
            &mut s,
            json!({"color": "#33aa55"}),
            Value::Null,
            &[("distort.zigZag", json!({"size": 6, "ridges": 3})), ("blur.gaussian", json!({}))],
        );
        let n = outlined_by(&mut s, command, &p);
        let kept: Vec<&str> = n.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(kept, ["blur.gaussian"], "{command}");
        assert!(!has_geometry_effects(&n), "{command}: {n:?}");
    }
}

/// Undo after outlining a path with geometry effects on the object and on its stroke gives back
/// the path as it was, effects included, and its selection.
#[test]
fn undo_gives_back_the_path_with_its_effects() {
    for (command, p) in outlining() {
        let mut s = session();
        square_with(&mut s, json!({"color": "#33aa55"}), Value::Null, &[("distort.zigZag", json!({"size": 6, "ridges": 3}))]);
        s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": 10}, "item": 1})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        let selected = s.doc().unwrap().selection.objects.clone();
        outlined_by(&mut s, command, &p);
        assert_ne!(s.doc().unwrap().doc.layers, before, "{command} changed nothing");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.layers, before, "{command}");
        assert_eq!(s.doc().unwrap().selection.objects, selected, "{command}");
    }
}

#[test]
fn brushed_strokes_outline_to_their_brush_art() {
    let mut s = session();
    line(&mut s, json!({"weight": 2}));
    s.execute("brush.apply", &json!({"name": "Tapered Stroke"})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 1, "opacity": 50})).unwrap();
    let n = outline(&mut s);
    let doc = &s.doc().unwrap().doc;
    let mut fills = 0;
    n.walk(&mut |m| fills += m.appearance.items.iter().filter(|i| i.is_fill()).count());
    assert!(fills > 0 && n.appearance.stroke().is_none(), "brush art: {n:?}");
    assert!(near(n.opacity as f64, 0.5, 1e-6), "the stroke opacity stays on the art");
    assert!(!doc.layers[0].children().unwrap().iter().any(|c| vectorcraft_brush::has_brush(c)));
}

#[test]
fn a_brushed_stroke_keeps_its_effects_on_its_brush_art() {
    let mut s = session();
    line(&mut s, json!({"weight": 2}));
    s.execute("brush.apply", &json!({"name": "Tapered Stroke"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": 1})).unwrap();
    s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": 3}, "item": 1})).unwrap();
    let n = outline(&mut s);
    let count = |id: &str| {
        let mut k = 0;
        n.walk(&mut |m| k += m.appearance.effects.iter().filter(|e| e.id == id).count());
        k
    };
    assert_eq!(count("stylize.dropShadow"), 1, "the drop shadow is on the brush art: {n:?}");
    // A geometry effect changes the path the brush follows; it is not applied to the brush art.
    assert_eq!(count("path.offsetPath"), 0);
}
