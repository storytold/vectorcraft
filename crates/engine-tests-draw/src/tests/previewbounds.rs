//! Use Preview Bounds: the Transform panel values, the bounding box, Align and Distribute measure
//! visual bounds (strokes, geometry, projected 3D and raster effects included) when it is on.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind, Symbol, SymbolOverride};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("../../../engine/src/tests/support/previewbounds.rs");

fn geometric(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

/// Two rectangles: one with a 10 pt stroke at x = 100, an unstroked one at x = 20; align left.
fn aligned_left(on: bool, p: Value) -> f64 {
    let mut s = session();
    let a = rect(&mut s, 100.0, 50.0, 10.0);
    rect(&mut s, 20.0, 50.0, 0.0);
    preview(&mut s, on);
    run(&mut s, "select.all", json!({}));
    let mut p = p;
    p["horizontal"] = json!("left");
    run(&mut s, "object.align", p);
    geometric(&s, a).x0
}

#[test]
fn align_left_differs_by_half_the_stroke() {
    assert_eq!(aligned_left(false, json!({})), 20.0);
    // The 10 pt stroke's outer edge lines up with the other object: the path sits 5 pt in.
    assert_eq!(aligned_left(true, json!({})), 25.0);
    // `bounds` overrides the preference either way.
    assert_eq!(aligned_left(true, json!({"bounds": "geometric"})), 20.0);
    assert_eq!(aligned_left(false, json!({"bounds": "preview"})), 25.0);
    let mut s = session();
    rect(&mut s, 0.0, 10.0, 0.0);
    assert!(s.execute("object.align", &json!({"horizontal": "left", "bounds": "visual"})).is_err());
}

#[test]
fn distribute_spacing_measures_preview_bounds() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 50.0, 10.0);
    let b = rect(&mut s, 200.0, 50.0, 10.0);
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.distributeSpacing", json!({"axis": "horizontal", "spacing": 0}));
    // The strokes touch: the paths are a stroke weight apart.
    assert_eq!(geometric(&s, b).x0 - geometric(&s, a).x1, 10.0);
}

/// Point type `text` (48 pt) at (`x`, 100) with Outline Object.
fn outlined_type(s: &mut Session, x: f64, text: &str) -> NodeId {
    let id = NodeId(run(s, "text.create", json!({"x": x, "y": 100, "text": text, "size": 48}))["id"].as_u64().unwrap());
    run(s, "effect.apply", json!({"effect": "path.outlineObject", "ids": [id.0], "item": null}));
    id
}

/// The box of the glyph outlines that type `id` with Outline Object is drawn as.
fn glyphs(s: &Session, id: NodeId) -> Rect {
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    vectorcraft_render::effects::reshape(None, &n, None).unwrap().geometric_bounds().unwrap()
}

fn near(a: Rect, b: Rect, tolerance: f64) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() <= tolerance)
}

const PREVIEW_3D: [&str; 4] = ["threeD.extrude", "threeD.revolve", "threeD.inflate", "threeD.rotate"];

/// A live projected rectangle, with the effect on the object or its painted fill.
fn projected_rect(s: &mut Session, effect: &str, item: bool) -> NodeId {
    let id = rect(s, 100.0, 80.0, 0.0);
    run(s, "effect.apply", json!({"ids": [id.0], "effect": effect, "params": params_3d(effect), "item": if item { json!(0) } else { Value::Null }}));
    id
}

/// Settings for `effect` that turn the art and give it depth.
fn params_3d(effect: &str) -> Value {
    let mut params = json!({"rotationX": -20, "rotationY": 35, "rotationZ": 15, "perspectiveAngle": 0, "shade": false});
    match effect {
        "threeD.revolve" => {
            params["segments"] = json!(8);
            params["angle"] = json!(240);
            params["offset"] = json!(12);
        }
        "threeD.extrude" => {
            params["depth"] = json!(40);
            params["bevel"] = json!("rounded");
        }
        "threeD.inflate" => params["depth"] = json!(20),
        _ => {}
    }
    params
}

/// Measure the renderer's projected vector art, including any geometry effects left after 3D.
fn projected(s: &Session, id: NodeId) -> Rect {
    let d = &s.doc().unwrap().doc;
    let n = d.node(id).unwrap();
    let art = vectorcraft_render::effects::revolve_art(n).or_else(|| vectorcraft_render::effects::solid_art(n)).unwrap();
    vectorcraft_render::effects::preview::visual_bounds(&d.symbol_boxes(), &art).unwrap()
}

/// All four projected effects contribute at object and item scope; off and hidden keep source bounds.
#[test]
fn preview_3d_measures_the_projected_art_at_object_and_item_scope() {
    for effect in PREVIEW_3D {
        for item in [false, true] {
            let mut s = session();
            let id = projected_rect(&mut s, effect, item);
            let expected = projected(&s, id);
            let source = geometric(&s, id);
            assert!(!near(expected, source, 1e-3), "the fixture must change its bounds: {effect}");
            preview(&mut s, true);
            assert!(near(s.transform_bounds(&[id]).unwrap(), expected, 1e-6), "{effect}, item={item}");
            preview(&mut s, false);
            assert_eq!(s.transform_bounds(&[id]), Some(source));
            preview(&mut s, true);
            run(&mut s, "effect.setParams", json!({"ids": [id.0], "index": 0, "item": if item { json!(0) } else { Value::Null }, "visible": false}));
            assert_eq!(s.transform_bounds(&[id]), Some(source), "hidden {effect}, item={item}");
        }
    }
}

/// Align and spacing use projected edges, with one undo step and no repeat-alignment edit.
#[test]
fn preview_3d_align_and_spacing_measure_projected_edges() {
    for effect in PREVIEW_3D {
        let mut s = session();
        let a = projected_rect(&mut s, effect, false);
        let b = rect(&mut s, 20.0, 30.0, 0.0);
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let before = s.doc().unwrap().doc.clone();
        let history = s.doc().unwrap().history.undo.len();
        run(&mut s, "object.align", json!({"horizontal": "left"}));
        assert!((projected(&s, a).x0 - geometric(&s, b).x0).abs() < 1e-6, "{effect}");
        assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
        let aligned = s.doc().unwrap().doc.clone();
        run(&mut s, "object.align", json!({"horizontal": "left"}));
        assert_eq!(s.doc().unwrap().history.undo.len(), history + 1, "already aligned {effect}");
        assert_eq!(s.doc().unwrap().doc, aligned);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before);
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc, aligned);

        let mut s = session();
        let a = projected_rect(&mut s, effect, false);
        let b = rect(&mut s, 350.0, 30.0, 0.0);
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let before = s.doc().unwrap().doc.clone();
        run(&mut s, "object.distributeSpacing", json!({"axis": "horizontal", "spacing": 0}));
        assert!((projected(&s, a).x1 - geometric(&s, b).x0).abs() < 1e-6, "{effect}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn optical_center_keeps_preview_bounds_for_projected_art() {
    let mut s = session();
    let id = projected_rect(&mut s, "threeD.extrude", false);
    assert!(projected(&s, id).center().distance(geometric(&s, id).center()) > 1.0);
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    preview(&mut s, true);
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let center = projected(&s, id).center();
    assert!(center.distance(Point::new(200.0, 200.0)) < 1e-6, "{center:?}");

    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard", "bounds": "geometric"}));
    let center = geometric(&s, id).center();
    assert!(center.distance(Point::new(200.0, 200.0)) < 1e-6, "{center:?}");
    assert!(projected(&s, id).center().distance(center) > 1.0);
    assert!(s.execute("object.align", &json!({"horizontal": "center", "bounds": "visual"})).is_err());
}

#[test]
fn optical_center_distribution_uses_preview_bounds_of_reshaped_art() {
    let mut s = session();
    let first = rect(&mut s, 0.0, 40.0, 0.0);
    let last = rect(&mut s, 360.0, 40.0, 0.0);
    let id = NodeId(run(&mut s, "path.create", json!({"d": "M80 0 H140 L80 90 Z"}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "ids": [id.0], "item": null}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    run(&mut s, "select.set", json!({"ids": [first.0, id.0, last.0]}));
    preview(&mut s, true);
    let mid = (geometric(&s, first).center().x + geometric(&s, last).center().x) / 2.0;
    let preview_center = s.transform_bounds(&[id]).unwrap().center().x;
    let centroid = |r: Rect| r.x0 + r.width() / 3.0;
    assert!((preview_center - centroid(geometric(&s, id))).abs() > 1.0);
    run(&mut s, "object.distribute", json!({"horizontal": "center"}));
    assert!((s.transform_bounds(&[id]).unwrap().center().x - mid).abs() < 1e-6);
    run(&mut s, "object.distribute", json!({"horizontal": "center", "bounds": "geometric"}));
    assert!((centroid(geometric(&s, id)) - mid).abs() < 1e-6);
}

/// A group's and a symbol's projected members are measured as art rather than flat source paths.
#[test]
fn preview_3d_measures_projected_group_and_symbol_members() {
    for effect in PREVIEW_3D {
        let mut source = session();
        let source_id = projected_rect(&mut source, effect, false);
        let expected = projected(&source, source_id);
        let mut d = Document::new(600.0, 400.0);
        let mut shape = source.doc().unwrap().doc.node(source_id).unwrap().clone();
        shape.id = d.alloc_id();
        let group = Node::group(d.alloc_id(), vec![Arc::new(shape.clone())]);
        let group_id = group.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        shape.id = d.alloc_id();
        d.symbols.push(Symbol { dynamic: false, name: "3D / Bounds".into(), art: Arc::new(shape) });
        let shift = Affine::translate((250.0, 0.0));
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "3D / Bounds".into(), xf: shift });
        let instance_id = instance.id;
        d.insert(Some(layer), 1, instance).unwrap();
        let mut s = Session::new();
        s.add_document(d, None);
        preview(&mut s, true);
        assert!(near(s.transform_bounds(&[group_id]).unwrap(), expected, 1e-6), "group {effect}");
        assert!(near(s.transform_bounds(&[instance_id]).unwrap(), shift.transform_rect_bbox(expected), 1e-6), "symbol {effect}");
    }
}

/// A symbol instance with a 3D effect of its own is measured by the art the renderer projects from its symbol.
#[test]
fn preview_3d_measures_an_instance_with_its_own_effect() {
    for effect in PREVIEW_3D {
        let mut d = Document::new(600.0, 400.0);
        let square = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(Symbol { dynamic: false, name: "3D / Own".into(), art: Arc::new(square) });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "3D / Own".into(), xf: Affine::translate((50.0, 40.0)) });
        let (layer, id) = (d.layers[0].id, instance.id);
        d.insert(Some(layer), 0, instance).unwrap();
        let mut s = Session::new();
        s.add_document(d, None);
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "params": params_3d(effect)}));
        let d = &s.doc().unwrap().doc;
        let n = d.node(id).unwrap();
        let art = vectorcraft_render::effects::revolve_art_in(Some(d), n).or_else(|| vectorcraft_render::effects::solid_art_in(Some(d), n)).unwrap();
        let expected = vectorcraft_render::effects::preview::visual_bounds(&d.symbol_boxes(), &art).unwrap();
        let source = geometric(&s, id);
        assert!(!near(expected, source, 1e-3), "the fixture must change its bounds: {effect}");
        preview(&mut s, true);
        assert!(near(s.transform_bounds(&[id]).unwrap(), expected, 1e-6), "{effect}");
    }
}

/// Dynamic instance overrides are applied before deciding which painted 3D surfaces remain.
#[test]
fn preview_3d_dynamic_symbol_overrides_precede_projection() {
    for effect in PREVIEW_3D {
        let mut source = session();
        let source_id = projected_rect(&mut source, effect, false);
        let full = projected(&source, source_id);
        let mut d = Document::new(600.0, 400.0);
        let mut art = source.doc().unwrap().doc.node(source_id).unwrap().clone();
        art.id = d.alloc_id();
        d.symbols.push(Symbol { dynamic: true, name: "3D / Dynamic".into(), art: Arc::new(art) });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "3D / Dynamic".into(), xf: Affine::IDENTITY });
        instance
            .extras_mut()
            .symbol_overrides
            .push(vectorcraft_doc::symbol_overrides::SymbolOverride { fill: Some(Paint::None), ..Default::default() });
        let id = instance.id;
        let changed = vectorcraft_doc::symbol_overrides::dynamic_art(&d.symbols[0].art, &instance);
        let expected = vectorcraft_render::effects::preview::visual_bounds(&d.symbol_boxes(), &changed);
        if effect == "threeD.extrude" {
            assert!(expected.is_some(), "the Extrude fixture must retain its source bounds");
        }
        assert!(expected.is_none_or(|b| !near(b, full, 1e-3)), "the override must remove the projected surface: {effect}");
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();
        let mut s = Session::new();
        s.add_document(d, None);
        preview(&mut s, true);
        let actual = s.transform_bounds(&[id]);
        assert!(
            match (actual, expected) {
                (Some(a), Some(b)) => near(a, b, 1e-6),
                (None, None) => true,
                _ => false,
            },
            "overridden {effect}: {actual:?}, expected {expected:?}"
        );
        run(&mut s, "symbol.instance.reset", json!({"ids": [id.0]}));
        assert!(near(s.transform_bounds(&[id]).unwrap(), full, 1e-6), "reset {effect}");
    }
}

/// Geometry after projection remains part of the measured stack at object and item scope.
#[test]
fn preview_3d_applies_geometry_after_the_projected_surface() {
    for effect in PREVIEW_3D {
        for item in [false, true] {
            let mut s = session();
            let id = projected_rect(&mut s, effect, item);
            run(
                &mut s,
                "effect.apply",
                json!({"ids": [id.0], "effect": "path.offsetPath", "params": {"offset": 5}, "item": if item { json!(0) } else { Value::Null }}),
            );
            let expected = projected(&s, id);
            preview(&mut s, true);
            assert!(near(s.transform_bounds(&[id]).unwrap(), expected, 1e-6), "{effect}, item={item}");
        }
    }
}

/// Typed width sizes the projected art and remains one undoable edit.
#[test]
fn preview_3d_set_bounds_sizes_the_projected_width() {
    for effect in PREVIEW_3D {
        let mut s = session();
        let id = projected_rect(&mut s, effect, false);
        let target = projected(&s, id).width() * 1.25;
        preview(&mut s, true);
        let before = s.doc().unwrap().doc.clone();
        let history = s.doc().unwrap().history.undo.len();
        run(&mut s, "object.setBounds", json!({"width": target, "reference": 0, "proportional": true, "strokes": false}));
        assert!((projected(&s, id).width() - target).abs() < 1e-4, "{effect}: {:?}, target {target}", projected(&s, id));
        assert_eq!(s.doc().unwrap().history.undo.len(), history + 1);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// A rotated selection measures the projected surface in its own bounding-box frame.
#[test]
fn preview_3d_oriented_box_follows_projected_art() {
    for effect in PREVIEW_3D {
        let mut s = session();
        let id = projected_rect(&mut s, effect, false);
        run(&mut s, "object.rotate", json!({"angle": 30}));
        let d = &s.doc().unwrap().doc;
        let angle = d.bbox_angle(&[id]);
        assert!(angle.abs() > 0.1);
        let n = d.node(id).unwrap();
        let art = vectorcraft_render::effects::revolve_art(n).or_else(|| vectorcraft_render::effects::solid_art(n)).unwrap();
        let frame = vectorcraft_doc::OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
        let expected = vectorcraft_render::effects::preview::bounds_in(&d.symbol_boxes(), &art, frame).unwrap();
        preview(&mut s, true);
        let measured = s.transform_box(&[id]).unwrap();
        assert_eq!(measured.angle, angle);
        assert!(near(measured.rect, expected, 1e-6), "{effect}: {measured:?} vs {expected:?}");
    }
}

/// A 100 pt square at (`x`, 100) without a stroke, with `effect` and `params` on the object
/// (`item` None) or on its fill (`item` Some(0)).
fn square_with(s: &mut Session, x: f64, effect: &str, params: Value, item: Option<usize>) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(s, "paint.setStroke", json!({"none": true}));
    run(s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0], "item": item}));
    id
}

fn shadow(x: f64, y: f64, blur: f64) -> Value {
    json!({"x": x, "y": y, "blur": blur})
}

#[test]
fn a_drop_shadow_is_measured_to_its_offset_copy_grown_by_its_blur() {
    let mut s = session();
    let a = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(7.0, 7.0, 5.0), None);
    let b = square_with(&mut s, 300.0, "stylize.dropShadow", shadow(-20.0, 0.0, 5.0), None);
    assert_eq!(s.transform_bounds(&[a]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0));
    preview(&mut s, true);
    // The shadow, moved 7 pt right and down, reaches 5 pt past its own edges.
    assert_eq!(s.transform_bounds(&[a]).unwrap(), Rect::new(100.0, 100.0, 212.0, 212.0));
    // Moved left, it reaches past the square's left edge and 5 pt above and below the square.
    assert_eq!(s.transform_bounds(&[b]).unwrap(), Rect::new(275.0, 95.0, 400.0, 205.0));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let info = run(&mut s, "info.readout", json!({}));
    assert_eq!((info["width"].as_f64(), info["height"].as_f64()), (Some(112.0), Some(112.0)), "{info}");
}

#[test]
fn glows_and_blurs_are_measured_and_inner_effects_are_not() {
    for (effect, params, grows) in [
        ("stylize.outerGlow", json!({"blur": 8}), 8.0),
        ("blur.gaussian", json!({"radius": 6}), 6.0),
        ("stylize.innerGlow", json!({"blur": 8}), 0.0),
        ("stylize.feather", json!({"radius": 6}), 0.0),
    ] {
        let mut s = session();
        let id = square_with(&mut s, 100.0, effect, params, None);
        preview(&mut s, true);
        assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0).inflate(grows, grows), "{effect}");
    }
}

#[test]
fn hidden_raster_effects_and_hidden_fills_are_not_measured() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(7.0, 7.0, 5.0), None);
    let fill = square_with(&mut s, 300.0, "stylize.dropShadow", shadow(7.0, 7.0, 5.0), Some(0));
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[fill]).unwrap(), Rect::new(300.0, 100.0, 412.0, 212.0));
    s.edit("Hide the shadow and the fill", |d, _| {
        d.node_mut(id).unwrap().appearance.effects[0].visible = false;
        for item in &mut d.node_mut(fill).unwrap().appearance.items {
            if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
                f.visible = false;
            }
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0));
    assert_eq!(s.transform_bounds(&[fill]).unwrap(), Rect::new(300.0, 100.0, 400.0, 200.0));
}

#[test]
fn a_fill_at_zero_opacity_casts_no_shadow_and_keeps_a_white_rasterize() {
    let mut s = session();
    let shadowed = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(40.0, 0.0, 0.0), Some(0));
    let white = json!({"addAround": 20, "useDocumentResolution": false, "resolution": 72, "background": "white"});
    let rasterized = square_with(&mut s, 300.0, "rasterize", white, Some(0));
    let flood = json!({"xml": r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##});
    let flooded = square_with(&mut s, 500.0, "svg.filter", flood, Some(0));
    let blurred = square_with(&mut s, 700.0, "blur.gaussian", json!({"radius": 30}), Some(0));
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[blurred]).unwrap(), Rect::new(670.0, 70.0, 830.0, 230.0));
    let opaque_flood = s.transform_bounds(&[flooded]).unwrap();
    assert!(opaque_flood.x0 < 500.0, "{opaque_flood:?}");
    preview(&mut s, false);
    s.edit("Clear the fills", |d, _| {
        for id in [shadowed, rasterized, flooded, blurred] {
            for item in &mut d.node_mut(id).unwrap().appearance.items {
                if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
                    f.opacity = 0.0;
                }
            }
        }
        Ok(())
    })
    .unwrap();
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[shadowed]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0));
    assert_eq!(s.transform_bounds(&[blurred]).unwrap(), Rect::new(700.0, 100.0, 800.0, 200.0));
    // The white background paints the whole image, and the flood paints its whole region.
    assert_eq!(s.transform_bounds(&[rasterized]).unwrap(), Rect::new(280.0, 80.0, 420.0, 220.0));
    assert_eq!(s.transform_bounds(&[flooded]).unwrap(), opaque_flood);
}

#[test]
fn a_fills_shadow_and_the_objects_glow_spread_in_stack_order() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(10.0, 0.0, 0.0), Some(0));
    run(&mut s, "effect.apply", json!({"effect": "stylize.outerGlow", "params": {"blur": 4}, "ids": [id.0], "item": null}));
    preview(&mut s, true);
    // The fill's shadow reaches 10 pt right; the object's glow grows all of it by 4 pt.
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(96.0, 96.0, 214.0, 204.0));
}

#[test]
fn a_fills_shadow_is_cast_by_what_the_fill_paints() {
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"weight": 40}));
    let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(20.0, 0.0, 0.0), "ids": [id.0], "item": fill}));
    preview(&mut s, true);
    // The fill's shadow ends at x 220, where the 40 pt stroke ends.
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(80.0, 80.0, 220.0, 220.0));
}

#[test]
fn shadows_and_glows_at_zero_opacity_are_not_measured() {
    for (effect, params) in
        [("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 0})), ("stylize.outerGlow", json!({"blur": 20, "opacity": 0}))]
    {
        let mut s = session();
        let id = square_with(&mut s, 100.0, effect, params, None);
        preview(&mut s, true);
        assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0), "{effect}");
    }
}

#[test]
fn a_blur_and_a_shadow_reach_apart() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "blur.gaussian", json!({"radius": 6}), None);
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(50.0, 0.0, 0.0), "ids": [id.0], "item": null}));
    preview(&mut s, true);
    // The blur reaches 6 pt round the square, and the blurred square casts the shadow 50 pt right of it.
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(94.0, 94.0, 256.0, 206.0));
    let id = square_with(&mut s, 400.0, "stylize.dropShadow", shadow(50.0, 0.0, 0.0), None);
    run(&mut s, "effect.apply", json!({"effect": "blur.gaussian", "params": {"radius": 6}, "ids": [id.0], "item": null}));
    // Listed after the shadow, the blur spreads the shadow with the square.
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(394.0, 94.0, 556.0, 206.0));
}

#[test]
fn rasterize_adds_its_image_unless_it_clips_it_to_the_art() {
    for (clip, expected) in [(false, Rect::new(80.0, 80.0, 220.0, 220.0)), (true, Rect::new(100.0, 100.0, 200.0, 200.0))] {
        let mut s = session();
        let params = json!({"addAround": 20, "useDocumentResolution": false, "resolution": 72, "clippingMask": clip});
        let id = square_with(&mut s, 100.0, "rasterize", params, None);
        preview(&mut s, true);
        assert_eq!(s.transform_bounds(&[id]).unwrap(), expected, "clipping mask {clip}");
    }
}

/// Create Clipping Mask cuts the image to all that the object paints: the art of a symbol instance, alone
/// or beside a path, at any depth, and the painted frame of type. A shadow after it falls from that art.
#[test]
fn rasterize_with_a_mask_clips_to_symbol_instances_and_type_frames() {
    use vectorcraft_doc::{CharStyle, EnvelopeKind, TextKind, TextObject};

    let square = |x: f64, y: f64| shapes::rectangle(Rect::new(x, y, x + 100.0, y + 100.0));
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let path = |id: u64, x: f64, y: f64| Node::path(NodeId(id), square(x, y), look.clone());
    let instance =
        |id: u64, name: &str, x: f64, y: f64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, y)) });
    let mut text = TextObject::point(Point::ZERO, "Ag", CharStyle::default());
    text.kind = TextKind::Area { frame: square(100.0, 100.0) };
    text.type_path_paint = Some(Box::new(look.clone()));
    let beside = vec![Arc::new(path(101, 100.0, 100.0)), Arc::new(instance(102, "Square", 300.0, 100.0))];
    // The art is around the symbol's origin, so that it covers the surface of the envelope: the 20 pt square
    // that stands for a symbol there, which is part of the bounds of the envelope.
    let bent = NodeKind::Envelope {
        content: vec![Arc::new(instance(5, "Centered", 250.0, 50.0))],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 50.0,
        editing: false,
    };
    let beside_bent = Node::group(NodeId(3), vec![Arc::new(path(4, 0.0, 0.0)), Arc::new(Node::new(NodeId(6), bent))]);
    for (what, object, right) in [
        ("a path", path(100, 100.0, 100.0), 200.0),
        ("an instance", instance(100, "Square", 100.0, 100.0), 200.0),
        ("an instance of an instance", instance(100, "Nested", 50.0, 50.0), 200.0),
        ("a path and an instance", Node::group(NodeId(100), beside), 400.0),
        ("a path and an envelope of an instance", instance(100, "Bent", 100.0, 100.0), 400.0),
        ("type with a painted frame", Node::new(NodeId(100), NodeKind::Text(Box::new(text))), 200.0),
    ] {
        let mut d = Document::new(600.0, 400.0);
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(path(1, 0.0, 0.0)) });
        d.symbols.push(Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(instance(2, "Square", 50.0, 50.0)) });
        d.symbols.push(Symbol { dynamic: false, name: "Centered".into(), art: Arc::new(path(7, -50.0, -50.0)) });
        d.symbols.push(Symbol { dynamic: false, name: "Bent".into(), art: Arc::new(beside_bent.clone()) });
        let layer = d.layers[0].id;
        let id = object.id;
        d.insert(Some(layer), 0, object).unwrap();
        let mut s = Session::new();
        s.add_document(d, None);
        preview(&mut s, true);
        rasterize(&mut s, id, json!({"clippingMask": true, "addAround": 20, "useDocumentResolution": false, "resolution": 72}));
        let clipped = Rect::new(100.0, 100.0, right, 200.0);
        let measured = s.transform_bounds(&[id]).unwrap();
        assert!(near(measured, clipped, 0.5), "{what}: {measured:?}");
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(40.0, 0.0, 0.0), "ids": [id.0]}));
        let measured = s.transform_bounds(&[id]).unwrap();
        assert!(near(measured, Rect::new(100.0, 100.0, right + 40.0, 200.0), 0.5), "{what} with a shadow: {measured:?}");
    }
}

#[test]
fn a_groups_transform_effect_moves_its_members_shadows() {
    let mut s = session();
    let a = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(0.0, 30.0, 0.0), None);
    let b = rect(&mut s, 250.0, 50.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [g.0], "item": null}));
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[g]).unwrap(), Rect::new(200.0, 100.0, 400.0, 230.0));
}

#[test]
fn a_shadow_on_a_clipping_paths_stroke_is_measured_past_the_clip() {
    let mut s = session();
    let art = rect(&mut s, 100.0, 50.0, 0.0);
    let clip = NodeId(run(&mut s, "shape.rectangle", json!({"x": 90, "y": 90, "width": 120, "height": 120}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [art.0, clip.0]}));
    let g = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [clip.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut s, "stroke.set", json!({"weight": 2}));
    let stroke = s.doc().unwrap().doc.node(clip).unwrap().appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(0.0, 40.0, 0.0), "ids": [clip.0], "item": stroke}));
    preview(&mut s, true);
    // The clipping path's 2 pt stroke paints over the clip, and its shadow 40 pt below it.
    assert_eq!(s.transform_bounds(&[g]).unwrap(), Rect::new(89.0, 89.0, 211.0, 251.0));
}

#[test]
fn a_path_that_paints_nothing_casts_no_shadow() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(40.0, 0.0, 0.0), None);
    run(&mut s, "paint.setFill", json!({"none": true}));
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0));
}

#[test]
fn a_groups_fill_shadow_is_cast_by_its_members_shapes() {
    let mut s = session();
    let a = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"weight": 40}));
    let b = rect(&mut s, 150.0, 20.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({}));
    let fill = s.doc().unwrap().doc.node(g).unwrap().appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(20.0, 0.0, 0.0), "ids": [g.0], "item": fill}));
    preview(&mut s, true);
    // The group's fill paints the members' shapes, so its shadow ends at x 220, where the
    // member's 40 pt stroke ends.
    assert_eq!(s.transform_bounds(&[g]).unwrap(), Rect::new(80.0, 80.0, 220.0, 220.0));
}

#[test]
fn transform_effect_copies_carry_their_own_shadows() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(30.0, 0.0, 0.0), None);
    run(
        &mut s,
        "effect.apply",
        json!({"effect": "distort.transform", "params": {"moveH": 200, "reflectX": true, "copies": 1}, "ids": [id.0], "item": null}),
    );
    preview(&mut s, true);
    // The copy, reflected about the center of the square with its shadow (100..230), is at 330..430;
    // its shadow falls to its left, inside the box.
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(100.0, 100.0, 430.0, 200.0), 1e-6), "{v:?}");
}

#[test]
fn a_rasterize_image_scaled_by_a_later_transform_effect_is_measured_scaled() {
    let mut s = session();
    let params = json!({"addAround": 10, "useDocumentResolution": false, "resolution": 72, "background": "white"});
    let id = square_with(&mut s, 100.0, "rasterize", params, None);
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 200, "scaleV": 200}, "ids": [id.0], "item": null}));
    preview(&mut s, true);
    // The 120 pt image, 10 pt round the square, is drawn twice as large.
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.width() - 240.0).abs() < 1e-6 && (v.height() - 240.0).abs() < 1e-6, "{v:?}");
}

#[test]
fn reflected_group_copies_carry_their_own_shadows() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 0.0);
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(30.0, 0.0, 0.0), "ids": [g.0]}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 200, "reflectX": true, "copies": 1}, "ids": [g.0]}));
    preview(&mut s, true);
    // Reflected about the center of the art with its 30 pt shadow, the copy is 30 pt further right.
    let art = geometric(&s, id).union(geometric(&s, id) + craft_geom::Vec2::new(230.0, 0.0));
    assert!(near(s.transform_bounds(&[g]).unwrap(), art, 1e-6));
}

#[test]
fn reflected_group_copies_carry_their_fills_shadows() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 0.0);
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
    run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(30.0, 0.0, 0.0), "ids": [g.0], "item": 0}));
    let copies = json!({"moveH": 200, "reflectX": true, "copies": 1});
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "ids": [g.0], "item": null}));
    preview(&mut s, true);
    // The reflected copy's shadow falls to its left, inside the box.
    let art = geometric(&s, id).union(geometric(&s, id) + craft_geom::Vec2::new(200.0, 0.0));
    let v = s.transform_bounds(&[g]).unwrap();
    assert!(near(v, art, 1e-6), "{v:?}");
}

#[test]
fn a_group_fill_shadow_follows_the_group_transform_and_its_own_offset_path() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 0.0);
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
    run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [g.0]}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "ids": [g.0], "item": 0}));
    preview(&mut s, true);
    let art = s.transform_bounds(&[g]).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(30.0, 0.0, 0.0), "ids": [g.0], "item": 0}));
    let expected = Rect::new(art.x0, art.y0, art.x1 + 30.0, art.y1);
    assert!(near(s.transform_bounds(&[g]).unwrap(), expected, 1e-6));
}

#[test]
fn a_clip_groups_own_fill_shadow_stays_inside_the_clip() {
    let mut s = session();
    let art = rect(&mut s, 100.0, 50.0, 0.0);
    let clip = rect(&mut s, 110.0, 30.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [art.0, clip.0]}));
    let g = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
    run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "color": "#000000"}));
    preview(&mut s, true);
    let clipped = s.transform_bounds(&[g]).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(40.0, 0.0, 0.0), "ids": [g.0], "item": 0}));
    assert_eq!(s.transform_bounds(&[g]).unwrap(), clipped);
}

#[test]
fn rasterize_with_a_mask_clips_earlier_shadows_before_later_shadows() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(40.0, 0.0, 0.0), None);
    run(&mut s, "effect.apply", json!({"effect": "rasterize", "params": {"clippingMask": true}, "ids": [id.0]}));
    preview(&mut s, true);
    let art = geometric(&s, id);
    assert_eq!(s.transform_bounds(&[id]).unwrap(), art);
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(-10.0, 0.0, 0.0), "ids": [id.0]}));
    assert_eq!(s.transform_bounds(&[id]).unwrap(), art.union(art + craft_geom::Vec2::new(-10.0, 0.0)));
}

/// A line from (100, 100) to (`x2`, `y2`) with a 20 pt stroke and no fill.
fn stroked_line(s: &mut Session, x2: f64, y2: f64) -> NodeId {
    let id = NodeId(run(s, "shape.line", json!({"x1": 100, "y1": 100, "x2": x2, "y2": y2}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"none": true}));
    run(s, "paint.setStroke", json!({"color": "#000000"}));
    run(s, "stroke.set", json!({"weight": 20}));
    id
}

fn rasterize(s: &mut Session, id: NodeId, params: Value) {
    run(s, "effect.apply", json!({"effect": "rasterize", "params": params, "ids": [id.0]}));
}

#[test]
fn a_rasterize_mask_to_an_outline_that_fills_nothing_leaves_later_shadows_nothing_to_cast() {
    for (x2, y2) in [(300.0, 100.0), (200.0, 200.0)] {
        let mut s = session();
        let id = stroked_line(&mut s, x2, y2);
        preview(&mut s, true);
        let stroked = s.transform_bounds(&[id]).unwrap();
        rasterize(&mut s, id, json!({"clippingMask": true}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(0.0, 40.0, 0.0), "ids": [id.0]}));
        // A straight line fills nothing, so the mask clears the image and the shadow casts nothing.
        assert_eq!(s.transform_bounds(&[id]).unwrap(), stroked, "line to ({x2}, {y2})");
    }
}

#[test]
fn a_pixel_filter_adds_no_reach_to_an_emptied_image_unless_it_can_paint_without_pixels() {
    let flood = json!({"xml": r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##});
    for (effect, params, paints) in [
        ("blur.smart", json!({"radius": 30}), false),
        ("blur.smart", json!({"radius": 30, "blurMode": "edgeOnly"}), false),
        ("pixelate.crystallize", json!({"cellSize": 30}), false),
        ("svg.filter", flood, true),
    ] {
        let mut s = session();
        let id = stroked_line(&mut s, 300.0, 100.0);
        preview(&mut s, true);
        let stroked = s.transform_bounds(&[id]).unwrap();
        rasterize(&mut s, id, json!({"clippingMask": true}));
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [id.0]}));
        let v = s.transform_bounds(&[id]).unwrap();
        assert_eq!(v != stroked, paints, "{effect} {params}: {v:?} vs {stroked:?}");
    }
}

#[test]
fn a_rasterize_mask_after_a_white_rasterize_clips_to_its_image() {
    let mut s = session();
    let id = stroked_line(&mut s, 300.0, 100.0);
    rasterize(&mut s, id, json!({"addAround": 20, "useDocumentResolution": false, "resolution": 72, "background": "white"}));
    rasterize(&mut s, id, json!({"clippingMask": true}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(0.0, 40.0, 0.0), "ids": [id.0]}));
    preview(&mut s, true);
    // The white image, 20 pt round the stroke, is what the mask keeps, and its shadow falls 40 pt below.
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(80.0, 70.0, 320.0, 170.0));
}

#[test]
fn a_white_rasterize_after_an_emptied_image_covers_every_image_before_it() {
    let mut s = session();
    let id = stroked_line(&mut s, 300.0, 100.0);
    rasterize(&mut s, id, json!({"clippingMask": true, "useDocumentResolution": false, "resolution": 72}));
    rasterize(&mut s, id, json!({"addAround": 20, "useDocumentResolution": false, "resolution": 72}));
    rasterize(&mut s, id, json!({"addAround": 10, "useDocumentResolution": false, "resolution": 72, "background": "white"}));
    preview(&mut s, true);
    // The transparent image adds 20 pt round the line's ends though it is empty; the white one adds 10 pt more.
    let v = s.transform_bounds(&[id]).unwrap();
    assert_eq!((v.x0, v.x1), (70.0, 330.0), "{v:?}");
}

#[test]
fn a_rasterized_fill_does_not_turn_the_other_fills_page_box() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 0.0);
    run(&mut s, "object.rotate", json!({"angle": 30}));
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    let items = &s.doc().unwrap().doc.node(id).unwrap().appearance.items;
    let outer = items.iter().position(|i| i.is_fill()).unwrap();
    let inner = items.iter().rposition(|i| i.is_fill()).unwrap();
    assert_ne!(outer, inner);
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 80}, "ids": [id.0], "item": outer}));
    preview(&mut s, true);
    let art = s.transform_box(&[id]).unwrap();
    assert!(art.angle.abs() > 0.1);
    run(&mut s, "effect.apply", json!({"effect": "rasterize", "params": {"background": "white", "addAround": 4}, "ids": [id.0], "item": inner}));
    let measured = s.transform_box(&[id]).unwrap();
    assert!(near(measured.rect, art.rect, 1e-6), "{measured:?} vs {art:?}");
}

#[test]
fn a_staged_rasterize_mask_turns_the_outline_without_adding_page_box_corners() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "rasterize", json!({"clippingMask": true, "addAround": 20}), None);
    run(&mut s, "object.rotate", json!({"angle": 30}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"rotate": 25}, "ids": [id.0]}));
    preview(&mut s, true);
    let doc = &s.doc().unwrap().doc;
    let art = vectorcraft_render::effects::preview::visual_bounds(&doc.symbol_boxes(), doc.node(id).unwrap()).unwrap();
    let measured = s.transform_bounds(&[id]).unwrap();
    assert!(near(measured, art, 1e-6), "{measured:?} vs {art:?}");
}

#[test]
fn zero_object_opacity_keeps_editing_bounds_without_raster_reach() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(40.0, 0.0, 0.0), None);
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"effect": "stylize.outerGlow", "params": {"blur": 20}, "ids": [g.0]}));
    preview(&mut s, true);
    assert!(s.transform_bounds(&[g]).unwrap().width() > geometric(&s, g).width());
    s.edit("Set object opacity to zero", |d, _| {
        d.node_mut(g).unwrap().opacity = 0.0;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.transform_bounds(&[g]).unwrap(), geometric(&s, g));
    s.edit("Set member opacity to zero", |d, _| {
        d.node_mut(id).unwrap().opacity = 0.0;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.transform_bounds(&[id]).unwrap(), geometric(&s, id));
}

#[test]
fn a_groups_shadow_is_not_measured_when_every_member_is_hidden() {
    // A group with a Drop Shadow 40 pt to the right holds a group of one 100 pt square. With the
    // square shown the shadow is measured; with it hidden the group is measured by its editing
    // bounds, as it is with Use Preview Bounds off.
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 0.0);
    let inner = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(40.0, 0.0, 0.0), "ids": [g.0]}));
    preview(&mut s, true);
    assert!(s.transform_bounds(&[g]).unwrap().width() > geometric(&s, g).width());
    run(&mut s, "object.hide", json!({"ids": [id.0]}));
    preview(&mut s, false);
    let editing = s.transform_bounds(&[g]).unwrap();
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[g]).unwrap(), editing);
    assert!(s.doc().unwrap().doc.node(inner).unwrap().visible);
}

#[test]
fn group_members_are_measured_with_their_shadows_and_clipped_members_are_not() {
    let mut s = session();
    let a = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(0.0, 30.0, 0.0), None);
    let b = rect(&mut s, 250.0, 50.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[g]).unwrap(), Rect::new(100.0, 100.0, 300.0, 230.0));
    // A clipping path over the square: its shadow paints only inside the clip.
    let mut s = session();
    let a = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(0.0, 30.0, 0.0), None);
    let clip = NodeId(run(&mut s, "shape.rectangle", json!({"x": 90, "y": 90, "width": 120, "height": 120}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [a.0, clip.0]}));
    let g = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[g]).unwrap(), Rect::new(90.0, 90.0, 210.0, 210.0));
}

#[test]
fn align_left_lines_up_the_shadows_edge() {
    let mut s = session();
    let a = square_with(&mut s, 200.0, "stylize.dropShadow", shadow(-20.0, 0.0, 5.0), None);
    rect(&mut s, 20.0, 50.0, 0.0);
    preview(&mut s, true);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "object.align", json!({"horizontal": "left"}));
    // The shadow reaches 25 pt left of the square.
    assert_eq!(geometric(&s, a).x0, 45.0);
    let history = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.align", json!({"horizontal": "left"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

#[test]
fn set_bounds_sizes_the_box_a_shadow_reaches() {
    for strokes in [false, true] {
        let mut s = session();
        let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(10.0, 10.0, 5.0), None);
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.setBounds", json!({"width": 200, "reference": 0, "strokes": strokes}));
        let v = s.transform_bounds(&[id]).unwrap();
        assert!((v.width() - 200.0).abs() < 1e-6, "strokes {strokes}: {v:?}");
        assert!((v.x0 - 100.0).abs() < 1e-6, "strokes {strokes}: {v:?}");
        // The shadow takes 15 pt of that width, 10 of offset and 5 of blur, and more when Scale
        // Strokes & Effects enlarges it.
        let shadow = 200.0 - geometric(&s, id).width();
        assert!(if strokes { shadow > 16.0 } else { (shadow - 15.0).abs() < 1e-6 }, "strokes {strokes}: {shadow}");
    }
}

#[test]
fn set_bounds_sizes_the_box_a_shadow_in_symbol_art_reaches() {
    let mut s = session();
    let square = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(10.0, 10.0, 5.0), None);
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Shadowed"}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[id]).unwrap(), Rect::new(100.0, 100.0, 215.0, 215.0));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.setBounds", json!({"width": 200, "reference": 0}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(100.0, 100.0, 300.0, 215.0), 1e-6), "{v:?}");
    // The shadow keeps its 10 pt offset and 5 pt blur.
    let width = geometric(&s, id).width();
    assert!((width - 185.0).abs() < 1e-6, "{width}");
}

#[test]
fn the_rotated_box_takes_in_the_turned_shadow() {
    let mut s = session();
    let id = square_with(&mut s, 100.0, "stylize.dropShadow", shadow(0.0, 0.0, 6.0), None);
    run(&mut s, "object.rotate", json!({"angle": 30}));
    let d = &s.doc().unwrap().doc;
    let angle = d.bbox_angle(&[id]);
    assert!(angle.abs() > 0.1);
    let frame = vectorcraft_doc::OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    let square = d.node(id).unwrap().bounds_in_frame(&d.symbol_boxes(), frame, true).unwrap();
    preview(&mut s, true);
    let measured = s.transform_box(&[id]).unwrap();
    assert_eq!(measured.angle, angle);
    assert!(near(measured.rect, square.inflate(6.0, 6.0), 1e-6), "{measured:?} vs {square:?}");
}

/// A click on a member of a layer with a 3D effect selects that member, with Use Preview Bounds on
/// or off, and the layer is still measured by its projected art.
#[test]
fn a_click_selects_the_member_of_a_layer_with_a_3d_effect() {
    for effect in PREVIEW_3D {
        for on in [false, true] {
            let mut s = session();
            let id = rect(&mut s, 100.0, 80.0, 0.0);
            run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
            let layer = s.doc().unwrap().doc.layers[0].id;
            run(&mut s, "effect.apply", json!({"ids": [layer.0], "effect": effect, "params": params_3d(effect), "item": null}));
            preview(&mut s, on);
            run(&mut s, "select.none", json!({}));
            let v = ViewInfo::default();
            s.select_tool("selection", v).unwrap();
            for k in [PointerKind::Down, PointerKind::Up] {
                s.pointer(&PointerEvent::new(k, 140.0, 125.0), v).unwrap();
            }
            assert_eq!(s.active().unwrap().selection.objects, [id], "{effect}, preview={on}");
            let d = &s.doc().unwrap().doc;
            let art =
                vectorcraft_render::effects::revolve_art(&d.layers[0]).or_else(|| vectorcraft_render::effects::solid_art(&d.layers[0])).unwrap();
            let expected = vectorcraft_render::effects::preview::visual_bounds(&d.symbol_boxes(), &art).unwrap();
            let measured = vectorcraft_render::effects::preview::bounds_of(d, &[layer], true).unwrap();
            assert!(near(measured, expected, 1e-6), "{effect}: {measured:?} vs {expected:?}");
        }
    }
}

#[test]
fn a_square_with_offset_path_is_measured_by_the_offset_shape() {
    let mut s = session();
    let a = offset_square(&mut s, 100.0);
    preview(&mut s, true);
    assert!(near(s.transform_bounds(&[a]).unwrap(), Rect::new(90.0, 90.0, 210.0, 210.0), 1e-6), "{:?}", s.transform_bounds(&[a]));
    // Align left with an unstroked rectangle at x 20: the offset shape's left edge lines up with it.
    rect(&mut s, 20.0, 50.0, 0.0);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "object.align", json!({"horizontal": "left"}));
    assert!((geometric(&s, a).x0 - 30.0).abs() < 1e-6, "{:?}", geometric(&s, a));
    // Distribute Spacing 0: the offset shapes touch, so the squares are 20 pt apart.
    let mut s = session();
    let (a, b) = (offset_square(&mut s, 0.0), offset_square(&mut s, 300.0));
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.distributeSpacing", json!({"axis": "horizontal", "spacing": 0}));
    assert!((geometric(&s, b).x0 - geometric(&s, a).x1 - 20.0).abs() < 1e-6);
}

#[test]
fn a_stroke_with_offset_path_of_its_own_is_measured_where_it_paints() {
    // A 100 pt square with a 10 pt stroke whose own Offset Path 10 moves it 10 pt out: the stroke
    // paints from 15 pt outside the square to 5 pt outside it.
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"weight": 10}));
    let items = s.doc().unwrap().doc.node(id).unwrap().appearance.items.clone();
    let stroke = items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "ids": [id.0], "item": stroke}));
    preview(&mut s, true);
    assert!(near(s.transform_bounds(&[id]).unwrap(), Rect::new(85.0, 85.0, 215.0, 215.0), 1e-6), "{:?}", s.transform_bounds(&[id]));
}

#[test]
fn a_groups_own_stroke_with_offset_path_is_measured_where_it_paints() {
    // A group of an unstroked 100 pt square, with a 10 pt stroke of its own whose Offset Path 10
    // moves it 10 pt out: the stroke paints from 15 pt outside the square to 5 pt outside it.
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
    run(&mut s, "paint.setStroke", json!({"ids": [g.0], "item": 0, "color": "#000000"}));
    run(&mut s, "stroke.set", json!({"ids": [g.0], "item": 0, "weight": 10}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "ids": [g.0], "item": 0}));
    preview(&mut s, true);
    assert!(near(s.transform_bounds(&[g]).unwrap(), Rect::new(85.0, 85.0, 215.0, 215.0), 1e-6), "{:?}", s.transform_bounds(&[g]));
}

#[test]
fn a_groups_own_fill_is_measured_on_its_members_where_they_are() {
    // A group with a fill of its own around a 100 pt square whose fill a Transform effect moves
    // 100 pt right: the group's fill paints the square where it is, and the square's own fill
    // paints 100 pt to the right of it.
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let items = s.doc().unwrap().doc.node(id).unwrap().appearance.items.clone();
    let fill = items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [id.0], "item": fill}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
    run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "color": "#000000"}));
    preview(&mut s, true);
    assert!(near(s.transform_bounds(&[g]).unwrap(), Rect::new(100.0, 100.0, 300.0, 200.0), 1e-6), "{:?}", s.transform_bounds(&[g]));
}

#[test]
fn a_groups_own_contour_fill_is_measured_where_it_paints() {
    // A group of an unstroked 100 pt square, with no stroke and an outward contour fill of its own
    // 14 pt wide: the fill paints 14 pt past the square on every side.
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
    let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
    run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "gradient": gradient}));
    preview(&mut s, true);
    let painted = Rect::new(86.0, 86.0, 214.0, 214.0);
    assert!(near(s.transform_bounds(&[g]).unwrap(), painted, 1e-6), "{:?}", s.transform_bounds(&[g]));
    assert!(near(s.transform_box(&[g]).unwrap().rect, painted, 1e-6), "{:?}", s.transform_box(&[g]));
}

#[test]
fn a_clip_group_is_measured_where_its_clipping_paths_stroke_paints() {
    // A 200 pt square clipped by a 100 pt square at (100, 100) with Offset Path 20. The offset shape
    // clips the art, so the group is measured by it.
    let mut s = session();
    let content = NodeId(run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 200, "height": 200}))["id"].as_u64().unwrap());
    let path = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [content.0, path.0]}));
    let clip = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 20}, "ids": [path.0], "item": null}));
    preview(&mut s, true);
    let square = Rect::new(100.0, 100.0, 200.0, 200.0);
    let offset = Rect::new(80.0, 80.0, 220.0, 220.0);
    assert!(near(s.transform_bounds(&[clip]).unwrap(), offset, 1e-6), "{:?}", s.transform_bounds(&[clip]));
    // A 4 pt stroke on the clipping path paints along the offset shape, over the clipped art, from
    // 78 to 222.
    run(&mut s, "paint.setStroke", json!({"ids": [path.0], "color": "#000000"}));
    run(&mut s, "stroke.set", json!({"ids": [path.0], "weight": 4}));
    let stroked = Rect::new(78.0, 78.0, 222.0, 222.0);
    assert!(near(s.transform_bounds(&[clip]).unwrap(), stroked, 1e-6), "{:?}", s.transform_bounds(&[clip]));
    // A fill of the clip group's own keeps that box.
    run(&mut s, "appearance.addFill", json!({"ids": [clip.0]}));
    run(&mut s, "paint.setFill", json!({"ids": [clip.0], "item": 0, "color": "#000000"}));
    assert!(near(s.transform_bounds(&[clip]).unwrap(), stroked, 1e-6), "with a fill: {:?}", s.transform_bounds(&[clip]));
    // Turned 30°, the box keeps that size.
    run(&mut s, "select.set", json!({"ids": [clip.0]}));
    run(&mut s, "object.rotate", json!({"angle": 30}));
    let turned = s.transform_box(&[clip]).unwrap();
    assert!(
        (turned.angle - 30.0).abs() < 1e-9 && (turned.rect.width() - 144.0).abs() < 1e-6 && (turned.rect.height() - 144.0).abs() < 1e-6,
        "{turned:?}"
    );
    // In a group, the clip group is measured the same way.
    run(&mut s, "object.rotate", json!({"angle": -30}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    assert!(near(s.transform_bounds(&[group]).unwrap(), stroked, 1e-6), "{:?}", s.transform_bounds(&[group]));
    // Without Use Preview Bounds, the clipping path's geometry is measured.
    preview(&mut s, false);
    assert!(near(s.transform_bounds(&[clip]).unwrap(), square, 1e-6), "{:?}", s.transform_bounds(&[clip]));
}

#[test]
fn only_fills_and_strokes_that_paint_are_measured() {
    let item = |s: &Session, id: NodeId, fill: bool| {
        let items = s.doc().unwrap().doc.node(id).unwrap().appearance.items.clone();
        items.iter().position(|i| i.is_fill() == fill).unwrap()
    };
    // A 100 pt square without a stroke whose fill a Transform effect moves 100 pt right is measured
    // where the fill paints, not where the path is.
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let fill = item(&s, id, true);
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [id.0], "item": fill}));
    preview(&mut s, true);
    assert!(near(s.transform_bounds(&[id]).unwrap(), Rect::new(200.0, 100.0, 300.0, 200.0), 1e-6), "{:?}", s.transform_bounds(&[id]));
    // A hidden 10 pt stroke with Offset Path 10 of its own adds nothing to the box of the square,
    // which Offset Path 5 of the object's own takes 5 pt out.
    let mut s = session();
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"weight": 10}));
    let stroke = item(&s, id, false);
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "ids": [id.0], "item": stroke}));
    run(&mut s, "appearance.setItem", json!({"index": stroke, "visible": false, "ids": [id.0]}));
    preview(&mut s, true);
    assert!(near(s.transform_bounds(&[id]).unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0), 1e-6), "{:?}", s.transform_bounds(&[id]));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 5}, "ids": [id.0], "item": null}));
    assert!(near(s.transform_bounds(&[id]).unwrap(), Rect::new(95.0, 95.0, 205.0, 205.0), 1e-6), "{:?}", s.transform_bounds(&[id]));
}

#[test]
fn type_with_outline_object_aligns_by_its_glyphs() {
    // "ace" has no ascender or descender; "Tg" has a capital and a descender. Aligned top, their
    // glyph tops line up; aligned bottom, the bottom of the g lines up with the bottom of "ace".
    let edge = |vertical: &str| {
        let mut s = session();
        let a = outlined_type(&mut s, 20.0, "ace");
        let b = outlined_type(&mut s, 200.0, "Tg");
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, "object.align", json!({"vertical": vertical}));
        let (a, b) = (glyphs(&s, a), glyphs(&s, b));
        if vertical == "top" { (a.y0, b.y0) } else { (a.y1, b.y1) }
    };
    for vertical in ["top", "bottom"] {
        let (a, b) = edge(vertical);
        assert!((a - b).abs() < 1e-6, "{vertical}: {a} and {b}");
    }
}

#[test]
fn type_with_outline_object_measures_as_its_outlines() {
    let mut s = session();
    let id = outlined_type(&mut s, 40.0, "Outline");
    preview(&mut s, true);
    let measured = s.transform_bounds(&[id]).unwrap();
    assert!(near(measured, glyphs(&s, id), 1e-9), "{measured:?}");
    // The type's Create Outlines copy has the same visual box.
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let outlines: Vec<NodeId> =
        run(&mut s, "type.createOutlines", json!({}))["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    let copy = s.doc().unwrap().doc.bounds_of(&outlines, true).unwrap();
    assert!(near(measured, copy, 0.01), "{measured:?} {copy:?}");
}

#[test]
fn set_bounds_sizes_the_glyphs_of_type_with_outline_object() {
    let mut s = session();
    let id = outlined_type(&mut s, 40.0, "Outline");
    preview(&mut s, true);
    let before = glyphs(&s, id);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.setBounds", json!({"width": 100, "reference": 0}));
    let after = glyphs(&s, id);
    assert!((after.width() - 100.0).abs() < 1e-6, "{after:?}");
    assert!((after.x0 - before.x0).abs() < 1e-6 && (after.y0 - before.y0).abs() < 1e-6, "{before:?} {after:?}");
    assert!(near(s.transform_bounds(&[id]).unwrap(), after, 1e-9));
}

#[test]
fn set_bounds_sizes_the_offset_shape_of_a_square_with_offset_path() {
    // The offset shape is 120 pt wide. Set to 220 wide from its top-left corner, it is 220 wide and
    // stays 120 high, with Scale Strokes & Effects off (the offset stays 10 pt) and on (the offset
    // scales with the square).
    for strokes in [false, true] {
        let mut s = session();
        let id = offset_square(&mut s, 100.0);
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.setBounds", json!({"width": 220, "reference": 0, "strokes": strokes}));
        let v = s.transform_bounds(&[id]).unwrap();
        assert!(near(v, Rect::new(90.0, 90.0, 310.0, 210.0), 1e-6), "strokes {strokes}: {v:?}");
    }
    // Set to 10 x 10, smaller than the 20 pt the offset adds, with Scale Strokes & Effects on: the
    // offset shrinks with the square, and the offset shape is 10 x 10.
    let mut s = session();
    let id = offset_square(&mut s, 100.0);
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.setBounds", json!({"width": 10, "height": 10, "reference": 0, "strokes": true}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(90.0, 90.0, 100.0, 100.0), 1e-6), "{v:?}");
}

#[test]
fn set_bounds_sizes_art_that_a_transform_effect_turns() {
    // A 100 x 50 rectangle that a Transform effect turns 90° is drawn 50 wide and 100 high. Set to
    // 100 x 100, it is drawn 100 x 100: its width stays 100 and its height doubles.
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 0.0);
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"rotate": 90}, "ids": [id.0], "item": null}));
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.setBounds", json!({"width": 100, "height": 100}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.width() - 100.0).abs() < 1e-6 && (v.height() - 100.0).abs() < 1e-6, "{v:?}");
    let g = geometric(&s, id);
    assert!((g.width() - 100.0).abs() < 1e-6 && (g.height() - 100.0).abs() < 1e-6, "{g:?}");
}

#[test]
fn a_symbol_instance_is_measured_with_the_geometry_effects_in_its_art() {
    let mut s = session();
    offset_square(&mut s, 100.0);
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Offset"}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(90.0, 90.0, 210.0, 210.0), 1e-6), "{v:?}");
}

#[test]
fn blends_envelopes_and_repeats_are_measured_with_the_geometry_effects_of_their_objects() {
    // A grid repeat of a 100 pt square without a stroke, with Offset Path 10: each copy is drawn
    // 10 pt out from its square.
    let mut s = session();
    let a = offset_square(&mut s, 100.0);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let id = NodeId(run(&mut s, "object.repeat.grid", json!({}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    let (g, v) = (geometric(&s, id), s.transform_bounds(&[id]).unwrap());
    assert!(g.width() > 200.0 && near(v, g.inflate(10.0, 10.0), 1e-6), "{v:?} {g:?}");
    // A blend between two such squares, 100 pt apart.
    let mut s = session();
    let (a, b) = (offset_square(&mut s, 0.0), offset_square(&mut s, 200.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let id = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(-10.0, 90.0, 310.0, 210.0), 1e-6), "{v:?}");
    // An envelope around one, with a warp that leaves it as it is.
    let mut s = session();
    let a = offset_square(&mut s, 100.0);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let id = NodeId(run(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 0}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(90.0, 90.0, 210.0, 210.0), 1e-6), "{v:?}");
}

#[test]
fn blends_envelopes_and_repeats_are_measured_with_the_raster_effects_of_their_objects() {
    // Each 100 pt square casts a shadow without blur 30 pt below it.
    let shadowed = |s: &mut Session, x: f64| square_with(s, x, "stylize.dropShadow", shadow(0.0, 30.0, 0.0), None);
    let makes = [
        ("object.repeat.grid", json!({})),
        ("object.blend.make", json!({"steps": 1})),
        ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 0})),
    ];
    for (command, params) in makes {
        let mut s = session();
        let mut ids = vec![shadowed(&mut s, 0.0).0];
        if command == "object.blend.make" {
            ids.push(shadowed(&mut s, 200.0).0);
        }
        run(&mut s, "select.set", json!({"ids": ids}));
        let id = NodeId(run(&mut s, command, params)["id"].as_u64().unwrap());
        let plain = s.transform_bounds(&[id]).unwrap();
        preview(&mut s, true);
        let v = s.transform_bounds(&[id]).unwrap();
        assert!(near(v, Rect::new(plain.x0, plain.y0, plain.x1, plain.y1 + 30.0), 1e-6), "{command}: {v:?}, without the shadows {plain:?}");
    }
}

#[test]
fn an_object_has_the_art_of_at_most_4096_symbol_instances_drawn() {
    // Symbol S0 is a filled 10 pt square with Offset Path 1, drawn from -1 to 11. Each of S1 to S12
    // holds two instances of the symbol before it, the second 20 × 2^(k - 1) pt to the right, so an
    // instance of S12 shows 4,096 squares in a row, 20 pt apart, through 8,191 instances. The art of
    // the first 4,096 is drawn: the instance itself and the 4,095 in the left half. The squares in
    // the right half are measured without the offset.
    let mut d = Document::new(400.0, 400.0);
    let mut filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    filled.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), filled);
    d.symbols.push(Symbol { dynamic: false, name: "S0".into(), art: Arc::new(square) });
    for k in 1..=12 {
        let mut instance =
            |dx: f64| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("S{}", k - 1), xf: Affine::translate((dx, 0.0)) }));
        let pair = vec![instance(0.0), instance(20.0 * f64::from(1 << (k - 1)))];
        let art = Node::group(d.alloc_id(), pair);
        d.symbols.push(Symbol { dynamic: false, name: format!("S{k}"), art: Arc::new(art) });
    }
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S12".into(), xf: Affine::IDENTITY });
    let (layer, id) = (d.layers[0].id, instance.id);
    d.insert(Some(layer), 0, instance).unwrap();
    let mut s = Session::new();
    s.add_document(d, None);
    preview(&mut s, true);
    let v = s.transform_bounds(&[id]).unwrap();
    assert!(near(v, Rect::new(-1.0, -1.0, 81910.0, 11.0), 1e-6), "{v:?}");
}

#[test]
fn a_turned_type_objects_box_follows_its_glyphs() {
    let mut s = session();
    let id = outlined_type(&mut s, 40.0, "Outline");
    preview(&mut s, true);
    let before = s.transform_box(&[id]).unwrap();
    assert!(near(before.rect, glyphs(&s, id), 1e-9), "{before:?}");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.rotate", json!({"angle": 30}));
    let after = s.transform_box(&[id]).unwrap();
    assert!((after.angle - 30.0).abs() < 1e-9, "{after:?}");
    assert!(
        (after.rect.width() - before.rect.width()).abs() < 1e-6 && (after.rect.height() - before.rect.height()).abs() < 1e-6,
        "{before:?} {after:?}"
    );
    assert!(after.center().distance(before.center()) < 1e-6, "{before:?} {after:?}");
}

#[test]
fn objects_selected_whole_with_anchors_turn_about_the_box_of_their_offset_shape() {
    // A square with Offset Path 10 (drawn from 90 to 210) selected whole with the top-left anchor
    // of an unstroked square at (300, 100); a half turn about the center of the box around both.
    let center_after = |on: bool| {
        let mut s = session();
        let a = offset_square(&mut s, 100.0);
        let b = NodeId(run(&mut s, "shape.rectangle", json!({"x": 300, "y": 100, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setStroke", json!({"none": true}));
        preview(&mut s, on);
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        run(&mut s, "select.anchors", json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"}));
        let info = run(&mut s, "info.readout", json!({}));
        let units = run(&mut s, "addon.units.selectionSize", json!({}));
        let combined = if on { Rect::new(90.0, 90.0, 300.0, 210.0) } else { Rect::new(100.0, 100.0, 300.0, 200.0) };
        assert!((info["width"].as_f64().unwrap() - combined.width()).abs() < 1e-6, "{info}");
        assert!((info["height"].as_f64().unwrap() - combined.height()).abs() < 1e-6, "{info}");
        assert_eq!(info["width"], units["width"]["points"]);
        assert_eq!(info["height"], units["height"]["points"]);
        run(&mut s, "object.rotate", json!({"angle": 180}));
        geometric(&s, a).center()
    };
    // On, the box runs from (90, 90) to (300, 210); off, from (100, 100) to (300, 200).
    assert!(center_after(true).distance(craft_geom::Point::new(240.0, 150.0)) < 1e-6, "{:?}", center_after(true));
    assert!(center_after(false).distance(craft_geom::Point::new(250.0, 150.0)) < 1e-6, "{:?}", center_after(false));
}

#[test]
fn without_preview_bounds_geometry_effects_are_not_measured() {
    let mut s = session();
    let ids = [offset_square(&mut s, 100.0), outlined_type(&mut s, 40.0, "Outline")];
    let d = &s.doc().unwrap().doc;
    for id in ids {
        assert_eq!(s.transform_bounds(&[id]), d.bounds_of(&[id], false));
        assert_eq!(s.transform_box(&[id]), d.oriented_bounds(&[id], false));
    }
}

#[test]
fn the_w_field_sets_the_visual_width() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 10.0);
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[id]).unwrap().width(), 110.0);
    // Strokes scale: the whole visual box doubles, from its left edge.
    run(&mut s, "object.setBounds", json!({"width": 220, "reference": 0, "proportional": true, "strokes": true}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.width() - 220.0).abs() < 1e-9 && (v.x0 - 95.0).abs() < 1e-9, "{v:?}");
    assert!((geometric(&s, id).width() - 200.0).abs() < 1e-9);
    run(&mut s, "edit.undo", json!({}));
    // Strokes kept: the path takes the difference.
    run(&mut s, "object.setBounds", json!({"width": 220, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.width() - 220.0).abs() < 1e-9 && (v.x0 - 95.0).abs() < 1e-9, "{v:?}");
    assert!((geometric(&s, id).width() - 210.0).abs() < 1e-9);
    // X places the visual box's reference point.
    run(&mut s, "object.setBounds", json!({"x": 0, "reference": 0}));
    assert!((s.transform_bounds(&[id]).unwrap().x0).abs() < 1e-9);
    assert!((geometric(&s, id).x0 - 5.0).abs() < 1e-9);
}

#[test]
fn the_w_field_fits_a_group_whose_members_are_all_hidden_member_by_member() {
    // A 10 pt square with a 40 pt stroke paints from 80 to 130; a 20 pt unstroked square paints from
    // 100 to 120. Both are hidden, so the group is measured by its members' editing bounds. With
    // strokes kept, the wider square sets the right edge once the group is scaled up.
    let mut s = session();
    let a = rect(&mut s, 100.0, 10.0, 40.0);
    let b = rect(&mut s, 100.0, 20.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "object.hide", json!({"ids": [a.0, b.0]}));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[g]).unwrap().width(), 50.0);
    run(&mut s, "object.setBounds", json!({"width": 200, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[g]).unwrap();
    assert!((v.width() - 200.0).abs() < 1e-6 && (v.x0 - 80.0).abs() < 1e-6, "{v:?}");
}

/// The dots of a scatter brush keep their size and their distance, so a larger line has more of them. A size at
/// which they are too many to measure is refused and changes nothing, instead of being fitted to the line's
/// stroke. A smaller one is taken.
#[test]
fn a_size_with_too_much_brush_art_to_measure_is_refused() {
    let mut s = session();
    let dot = NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 500, "width": 1, "height": 1}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "select.set", json!({"ids": [dot.0]}));
    let brush = run(&mut s, "brush.new", json!({"type": "scatter", "name": "Fine squares", "params": {"spacing": [100, 100]}}));
    // 40 lines up and down, together about 4000 points long.
    let mut zigzag = String::from("M100 100");
    for i in 1..=40 {
        zigzag += &format!(" L{} {}", 100.0 + 2.5 * f64::from(i), if i % 2 == 0 { 100 } else { 200 });
    }
    let line = NodeId(run(&mut s, "path.create", json!({"d": zigzag}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [line.0]}));
    run(&mut s, "brush.apply", json!({"name": brush["name"]}));
    preview(&mut s, true);
    let before = s.doc().unwrap().doc.clone();
    let refused = s.execute("object.setBounds", &json!({"width": 3000, "height": 3000, "reference": 0, "strokes": false}));
    assert!(refused.is_err(), "{refused:?}");
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "nothing changed");
    run(&mut s, "object.setBounds", json!({"width": 150, "height": 150, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[line]).unwrap();
    assert!((v.width() - 150.0).abs() < 1.0 && (v.height() - 150.0).abs() < 1.0, "{v:?}");
}

#[test]
fn the_w_field_fits_a_hidden_nested_group_by_its_editing_bounds() {
    // A visible group holds only a hidden group of a shown 10 pt square at x = 100 and a hidden
    // 20 pt square at x = 200, both unstroked. The outer group is measured by its editing bounds,
    // 120 pt wide, which take in both squares.
    let mut s = session();
    let a = rect(&mut s, 100.0, 10.0, 0.0);
    let b = rect(&mut s, 200.0, 20.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let inner = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "object.hide", json!({"ids": [b.0]}));
    run(&mut s, "object.hide", json!({"ids": [inner.0]}));
    run(&mut s, "select.set", json!({"ids": [inner.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    preview(&mut s, true);
    assert_eq!(s.transform_bounds(&[g]).unwrap().width(), 120.0);
    run(&mut s, "object.setBounds", json!({"width": 240, "reference": 0, "proportional": false}));
    let v = s.transform_bounds(&[g]).unwrap();
    assert!((v.width() - 240.0).abs() < 1e-6 && (v.x0 - 100.0).abs() < 1e-6, "{v:?}");
}

/// Sets the width of the object `id` to `width` from the top left corner of its box, with strokes kept,
/// and says what differs from that: the width, the height or the corner.
fn width_misses(s: &mut Session, id: NodeId, width: f64) -> Option<String> {
    let corner = |b: vectorcraft_doc::OrientedBox| b.to_doc() * b.rect.origin();
    let before = s.transform_box(&[id]).unwrap();
    run(s, "object.setBounds", json!({"width": width, "reference": 0, "proportional": false, "strokes": false}));
    let after = s.transform_box(&[id]).unwrap();
    let met = (after.rect.width() - width).abs() < 1e-6
        && (after.rect.height() - before.rect.height()).abs() < 1e-6
        && corner(after).distance(corner(before)) < 1e-6;
    (!met).then(|| format!("{width} wide from {before:?}: {after:?}"))
}

#[test]
fn the_w_field_fits_a_hidden_group_with_effects_or_a_mask_by_all_its_members() {
    // A group holds only a hidden group of a shown and a hidden rectangle. The box of the outer group
    // takes in both. The far pair is 120 pt wide, and the shown rectangle alone is 10 pt wide. In the
    // thick pair the shown rectangle's 40 pt stroke sets both edges, from 80 to 130, and the hidden
    // one, 20 pt wide, sets the right edge once the group is wider.
    let mut wrong = vec![];
    for (pair, hidden_x, weight, width) in [("far", 200.0, 0.0, 120.0), ("thick", 100.0, 40.0, 50.0)] {
        for (shadowed, masked) in [(true, false), (false, true), (true, true)] {
            for angle in [0.0, 30.0] {
                let mut s = session();
                let a = rect(&mut s, 100.0, 10.0, weight);
                let b = rect(&mut s, hidden_x, 20.0, 0.0);
                run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
                let inner = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
                if shadowed {
                    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow(7.0, 7.0, 5.0), "ids": [inner.0]}));
                }
                if masked {
                    let mask = rect(&mut s, 90.0, 150.0, 0.0);
                    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [inner.0, mask.0]}));
                }
                run(&mut s, "object.hide", json!({"ids": [b.0]}));
                run(&mut s, "object.hide", json!({"ids": [inner.0]}));
                run(&mut s, "select.set", json!({"ids": [inner.0]}));
                let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
                run(&mut s, "select.set", json!({"ids": [g.0]}));
                if angle != 0.0 {
                    run(&mut s, "object.rotate", json!({"angle": angle}));
                }
                preview(&mut s, true);
                let node = |id: NodeId| s.doc().unwrap().doc.node(id).unwrap();
                assert_eq!([g, inner, a, b].map(|id| node(id).visible), [true, false, true, false]);
                assert_eq!((node(inner).appearance.effects.len(), node(inner).extras().mask.is_some()), (usize::from(shadowed), masked));
                let start = s.transform_box(&[g]).unwrap();
                assert!((start.rect.width() - width).abs() < 1e-6 && (start.angle != 0.0) == (angle != 0.0), "{pair}: {start:?}");
                if let Some(miss) = width_misses(&mut s, g, 4.0 * width) {
                    wrong.push(format!("{pair}, shadow {shadowed}, mask {masked}, turned {angle}: {miss}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_w_field_fits_a_turned_group_by_its_own_contour_fill() {
    // The group's contour fill paints 14 pt past its 100 pt square on every side, also in a turned box.
    for angle in [0.0, 30.0] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
        let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
        run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "gradient": gradient}));
        run(&mut s, "select.set", json!({"ids": [g.0]}));
        if angle != 0.0 {
            run(&mut s, "object.rotate", json!({"angle": angle}));
        }
        preview(&mut s, true);
        let start = s.transform_box(&[g]).unwrap();
        assert!((start.rect.width() - 128.0).abs() < 1e-6 && (start.angle != 0.0) == (angle != 0.0), "{start:?}");
        assert_eq!(width_misses(&mut s, g, 228.0), None, "turned {angle}");
    }
}

#[test]
fn the_w_and_h_fields_fit_a_contour_fill_whose_margin_does_not_follow_the_scale() {
    // The 100 pt square's contour reaches 14 pt past it at every size, also when strokes scale, so the
    // 120 pt square around it sets the edges once both are larger. The sharp tip of the triangle gets
    // blunter as the triangle gets higher, and its contour then reaches less far past the tip.
    let mut wrong = vec![];
    for (art, strokes, size) in [("squares", true, [240.0, 240.0]), ("triangle", false, [240.0, 500.0])] {
        for angle in [0.0, 30.0] {
            let mut s = session();
            let ids = if art == "squares" {
                let outer = run(&mut s, "shape.rectangle", json!({"x": 90, "y": 90, "width": 120, "height": 120}))["id"].clone();
                run(&mut s, "paint.setStroke", json!({"none": true}));
                let inner = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].clone();
                run(&mut s, "paint.setStroke", json!({"none": true}));
                let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
                run(&mut s, "paint.setFill", json!({"ids": [inner], "gradient": gradient}));
                json!([outer, inner])
            } else {
                let triangle = run(&mut s, "path.create", json!({"d": "M100 100 L200 150 L100 200 Z"}))["id"].clone();
                run(&mut s, "select.set", json!({"ids": [triangle]}));
                run(&mut s, "paint.setStroke", json!({"none": true}));
                json!([triangle])
            };
            run(&mut s, "select.set", json!({"ids": ids}));
            let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
            if art == "triangle" {
                run(&mut s, "appearance.addFill", json!({"ids": [g.0]}));
                let contour = json!({"direction": "outward", "distance": 14.0, "corners": "sharp"});
                run(&mut s, "paint.setFill", json!({"ids": [g.0], "item": 0, "gradient": {"kind": "contour", "contour": contour}}));
            }
            run(&mut s, "select.set", json!({"ids": [g.0]}));
            if angle != 0.0 {
                run(&mut s, "object.rotate", json!({"angle": angle}));
            }
            preview(&mut s, true);
            let start = s.transform_box(&[g]).unwrap();
            assert!(start.rect.width() > 125.0 && (start.angle != 0.0) == (angle != 0.0), "{art}: {start:?}");
            let [width, height] = size;
            run(&mut s, "object.setBounds", json!({"width": width, "height": height, "proportional": false, "strokes": strokes}));
            let b = s.transform_box(&[g]).unwrap().rect;
            if (b.width() - width).abs() > 1e-3 || (b.height() - height).abs() > 1e-3 {
                wrong.push(format!("{art}, turned {angle}: {b:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_w_field_fits_the_sibling_of_a_hidden_group_with_too_many_members_to_measure() {
    // At most 4,096 objects are measured one by one. A hidden group with a shadow holds that many
    // rectangles 20 pt wide, or one more. Beside it is a hidden 10 pt rectangle with the same left
    // edge and a 40 pt stroke.
    for count in [4096, 4097] {
        let mut d = Document::new(400.0, 400.0);
        let mut path = |w: f64, weight: f64| {
            let stroke = if weight > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
            let look = Appearance::basic(Paint::solid(Color::BLACK), stroke, weight);
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 100.0 + w, 150.0)), look)
        };
        let members = (0..count).map(|_| Arc::new(path(20.0, 0.0))).collect();
        let mut thick = path(10.0, 40.0);
        thick.visible = false;
        let mut many = Node::group(d.alloc_id(), members);
        many.visible = false;
        many.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow(7.0, 7.0, 5.0), visible: true });
        let outer = Node::group(d.alloc_id(), vec![Arc::new(many), Arc::new(thick)]);
        let (layer, id) = (d.layers[0].id, outer.id);
        d.insert(Some(layer), 0, outer).unwrap();
        let mut s = Session::new();
        s.add_document(d, None);
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        assert!((s.transform_box(&[id]).unwrap().rect.width() - 50.0).abs() < 1e-6);
        assert_eq!(width_misses(&mut s, id, 200.0), None, "{count} members");
    }
}

#[test]
fn the_w_and_h_fields_fit_a_sharp_contour_fill_in_a_symbol() {
    // The tip of the triangle gets blunter as the instance gets higher, and the contour then reaches
    // less far past it.
    for symbol_type in ["static", "dynamic"] {
        let mut s = session();
        let triangle = run(&mut s, "path.create", json!({"d": "M100 100 L200 150 L100 200 Z"}))["id"].clone();
        run(&mut s, "select.set", json!({"ids": [triangle]}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0, "corners": "sharp"}});
        if symbol_type == "static" {
            run(&mut s, "paint.setFill", json!({"ids": [triangle], "gradient": gradient}));
        } else {
            run(&mut s, "paint.setFill", json!({"ids": [triangle], "color": "#000000"}));
        }
        let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Triangle", "type": symbol_type}))["id"].as_u64().unwrap());
        if symbol_type == "dynamic" {
            run(&mut s, "symbol.instance.setAppearance", json!({"id": id.0, "path": [], "fill": {"gradient": gradient}}));
        }
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        preview(&mut s, true);
        assert!(s.transform_box(&[id]).unwrap().rect.width() > 125.0, "{symbol_type}");
        run(&mut s, "object.setBounds", json!({"width": 240, "height": 500, "proportional": false, "strokes": false}));
        let b = s.transform_box(&[id]).unwrap().rect;
        assert!((b.width() - 240.0).abs() < 1e-3 && (b.height() - 500.0).abs() < 1e-3, "{symbol_type}: {b:?}");
    }
}

#[test]
fn the_w_field_fits_a_stroke_that_an_instance_paints_on_the_art_of_its_symbol() {
    // The symbol holds a 100 pt wide rectangle and, in its middle, a 20 pt one whose 120 pt stroke has no
    // paint. The instance paints that stroke, so its box is 140 pt wide. The stroke sets the edges at
    // 145 pt, and the wide rectangle does at 400 pt.
    let mut wrong = vec![];
    for hidden in [false, true] {
        for width in [145.0, 400.0] {
            let mut d = Document::new(600.0, 400.0);
            let mut path = |x: f64, w: f64, weight: f64| {
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, weight);
                Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 100.0, x + w, 150.0)), look))
            };
            let members = vec![path(100.0, 100.0, 0.0), path(140.0, 20.0, 120.0)];
            let art = Node::group(d.alloc_id(), members);
            d.symbols.push(Symbol { dynamic: true, name: "Bars".into(), art: Arc::new(art) });
            let mut top = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Bars".into(), xf: Affine::IDENTITY });
            let stroke = Some(Paint::solid(Color::BLACK));
            top.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![1], stroke, ..Default::default() });
            if hidden {
                let mut inner = Node::group(d.alloc_id(), vec![Arc::new(top)]);
                inner.visible = false;
                inner.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow(7.0, 7.0, 5.0), visible: true });
                top = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            }
            let (layer, id) = (d.layers[0].id, top.id);
            d.insert(Some(layer), 0, top).unwrap();
            let mut s = Session::new();
            s.add_document(d, None);
            preview(&mut s, true);
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            let start = s.transform_box(&[id]).unwrap().rect;
            assert!((start.width() - 140.0).abs() < 1e-6, "hidden {hidden}: {start:?}");
            if let Some(miss) = width_misses(&mut s, id, width) {
                wrong.push(format!("hidden {hidden}: {miss}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_contour_that_an_instance_gives_to_type_scales_as_one_on_the_characters_does() {
    // The distance of a contour on type grows with the type. With the strokes in symbol art scaled too,
    // no part of the box stays, so a negative width adds nothing to its magnitude.
    let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
    let [(start, on_characters), (instance_start, on_instance)] = [false, true].map(|by_instance| {
        let mut s = session();
        let text = run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "HHH", "size": 48}))["id"].clone();
        if !by_instance {
            run(&mut s, "paint.setFill", json!({"ids": [text], "gradient": gradient}));
        }
        run(&mut s, "select.set", json!({"ids": [text]}));
        let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Type", "type": "dynamic"}))["id"].as_u64().unwrap());
        if by_instance {
            run(&mut s, "symbol.instance.setAppearance", json!({"id": id.0, "path": [], "fill": {"gradient": gradient}}));
        }
        let NodeKind::Text(art) = &s.doc().unwrap().doc.symbols[0].art.kind else { panic!("the art is type") };
        assert_eq!(art.runs[0].style.fill.contour().is_some(), !by_instance);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        preview(&mut s, true);
        let start = s.transform_box(&[id]).unwrap().rect;
        run(&mut s, "object.setBounds", json!({"width": -300, "proportional": false, "strokes": true, "symbolArtStrokes": true}));
        (start, s.transform_box(&[id]).unwrap().rect)
    });
    assert!(near(start, instance_start, 1e-6), "{start:?}, {instance_start:?}");
    assert!((on_characters.width() - 300.0).abs() < 1e-3, "{start:?}: {on_characters:?}");
    assert!(near(on_characters, on_instance, 1e-3), "{on_characters:?}, {on_instance:?}");
}

#[test]
fn a_contour_on_type_in_perspective_keeps_its_distance() {
    // In perspective the 14 pt of the contour don't grow with the type, as on a path. So a negative
    // width adds twice the 28 pt that stay to its magnitude.
    let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
    let mut wrong = vec![];
    for contour_on in ["the characters", "the characters in symbol art", "the instance"] {
        let mut s = session();
        run(&mut s, "perspective.grid.show", json!({"visible": true}));
        let text = run(&mut s, "text.create", json!({"x": 220, "y": 200, "text": "HHH", "size": 48}))["id"].clone();
        run(&mut s, "perspective.attach", json!({"ids": [text], "plane": "right"}));
        if contour_on != "the instance" {
            run(&mut s, "paint.setFill", json!({"ids": [text], "gradient": gradient}));
        }
        run(&mut s, "select.set", json!({"ids": [text]}));
        let mut id = NodeId(text.as_u64().unwrap());
        if contour_on != "the characters" {
            id = NodeId(run(&mut s, "symbol.new", json!({"name": "Type", "type": "dynamic"}))["id"].as_u64().unwrap());
            assert!(s.doc().unwrap().doc.symbols[0].art.projection().is_some(), "the art stays in perspective");
        }
        if contour_on == "the instance" {
            run(&mut s, "symbol.instance.setAppearance", json!({"id": id.0, "path": [], "fill": {"gradient": gradient}}));
        }
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        preview(&mut s, true);
        let start = s.transform_box(&[id]).unwrap().rect;
        run(&mut s, "object.setBounds", json!({"width": -300, "proportional": false, "strokes": true, "symbolArtStrokes": true}));
        let b = s.transform_box(&[id]).unwrap().rect;
        if (b.width() - 356.0).abs() > 1e-3 || (b.height() - start.height()).abs() > 1e-3 {
            wrong.push(format!("{contour_on}: {start:?} became {b:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_contour_on_type_in_an_instance_in_perspective_keeps_its_distance() {
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint};

    // The art of the symbols is flat, and the instance alone is in perspective. What the contour adds to
    // the box stays, so a negative width adds twice that to its magnitude.
    let mut paint = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Gradient::default() });
    paint.contour = Some(ContourGradient { direction: ContourDirection::Outward, distance: 14.0, ..ContourGradient::default() });
    let contour = Paint::Gradient(Box::new(paint));
    let mut wrong = vec![];
    for (symbols, contour_on) in [(1, "the characters"), (2, "the characters"), (1, "the instance")] {
        let mut s = session();
        run(&mut s, "perspective.grid.show", json!({"visible": true}));
        let mut id = NodeId(run(&mut s, "text.create", json!({"x": 220, "y": 200, "text": "HHH", "size": 48}))["id"].as_u64().unwrap());
        for name in ["Type", "Outer"].into_iter().take(symbols) {
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            id = NodeId(run(&mut s, "symbol.new", json!({"name": name, "type": "dynamic"}))["id"].as_u64().unwrap());
        }
        run(&mut s, "perspective.attach", json!({"ids": [id.0], "plane": "right"}));
        let attached = Document::clone(&s.doc().unwrap().doc);
        assert!(attached.node(id).unwrap().projection().is_some());
        let in_perspective: Vec<bool> = attached.symbols.iter().map(|symbol| symbol.art.projection().is_some()).collect();
        assert_eq!(in_perspective, vec![false; symbols], "the art stays flat");
        let [(plain_start, plain), (start, end)] = [false, true].map(|with_contour| {
            let mut d = attached.clone();
            if with_contour && contour_on == "the instance" {
                let fill = Some(contour.clone());
                d.node_mut(id).unwrap().extras_mut().symbol_overrides.push(SymbolOverride { path: vec![], fill, ..Default::default() });
            } else if with_contour {
                let symbol = d.symbols.iter_mut().find(|symbol| symbol.name == "Type").unwrap();
                let NodeKind::Text(text) = &mut Arc::make_mut(&mut symbol.art).kind else { panic!("the art is type") };
                text.runs.iter_mut().for_each(|run| run.style.fill = contour.clone());
            }
            let mut s = Session::new();
            s.add_document(d, None);
            preview(&mut s, true);
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            let start = s.transform_box(&[id]).unwrap().rect.width();
            run(&mut s, "object.setBounds", json!({"width": -300, "proportional": false, "strokes": true, "symbolArtStrokes": true}));
            (start, s.transform_box(&[id]).unwrap().rect.width())
        });
        let stays = start - plain_start;
        assert!(stays > 1.0, "{symbols} symbols, {contour_on}: the contour widens {plain_start} to {start}");
        assert!((plain - 300.0).abs() < 1e-3, "{symbols} symbols: nothing stays without a contour, {plain}");
        if (end - (300.0 + 2.0 * stays)).abs() > 1e-3 {
            wrong.push(format!("{symbols} symbols, {contour_on}: {start} became {end}, and {stays} stay"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_negative_width_adds_twice_the_contour_distance_that_stays() {
    // The contour reaches 14 pt past each side of the 100 pt square. A negative width adds twice the
    // 28 pt that stay to its magnitude, whether strokes scale or not.
    for strokes in [true, false] {
        let mut s = session();
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": gradient}));
        preview(&mut s, true);
        run(&mut s, "object.setBounds", json!({"width": -100, "proportional": false, "strokes": strokes}));
        let b = s.transform_box(&[id]).unwrap().rect;
        assert!((b.width() - 156.0).abs() < 1e-3 && (b.height() - 128.0).abs() < 1e-3, "strokes scale {strokes}: {b:?}");
    }
}

#[test]
fn a_size_below_what_a_kept_stroke_adds_gives_the_path_its_least_width_or_height() {
    // The 10 pt stroke adds 10 pt to the width and the height. With strokes kept, a width or height
    // of 0 to 10 pt gives the path the least width or height, 0.001 pt, and the visual box is the
    // stroke's 10 pt around it: the path does not turn over. A larger size scales the path to it,
    // and a negative size turns the path over.
    let mut wrong = vec![];
    for (key, size, path, visual) in [
        ("width", 5.0, 0.001, 10.001),
        ("width", 0.0, 0.001, 10.001),
        ("width", 10.0, 0.001, 10.001),
        ("width", 30.0, 20.0, 30.0),
        ("width", -10.0, 20.0, 30.0),
        ("height", 5.0, 0.001, 10.001),
        ("height", 0.0, 0.001, 10.001),
        ("height", 10.0, 0.001, 10.001),
        ("height", 30.0, 20.0, 30.0),
        ("height", -10.0, 20.0, 30.0),
    ] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 10.0);
        preview(&mut s, true);
        run(&mut s, "object.setBounds", json!({key: size, "reference": 0, "strokes": false}));
        let (g, v) = (geometric(&s, id), s.transform_bounds(&[id]).unwrap());
        let (g, v) = if key == "width" { (g.width(), v.width()) } else { (g.height(), v.height()) };
        if (g - path).abs() > 1e-9 || (v - visual).abs() > 1e-9 {
            wrong.push(format!("{key} {size}: path {g}, visual box {v}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn set_bounds_gives_one_path_sizes_out_of_proportion_when_strokes_scale() {
    // The 100 × 50 rectangle with a 10 pt stroke: its visual box runs from (95, 95) to (205, 155).
    // The stroke scales by the square root of the product of the two scales, so the width it adds
    // depends on the height too. Set from the top-left corner, the visual box is 220 × 60, and
    // 5 × 1000 with the path the same way round.
    let mut wrong = vec![];
    for (width, height) in [(220.0, 60.0), (5.0, 1000.0)] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 10.0);
        preview(&mut s, true);
        run(&mut s, "object.setBounds", json!({"width": width, "height": height, "reference": 0, "strokes": true}));
        let v = s.transform_bounds(&[id]).unwrap();
        let Some(vectorcraft_doc::LiveShape::Rectangle { xf, .. }) = s.doc().unwrap().doc.node(id).unwrap().live_shape() else {
            panic!("the rectangle")
        };
        if !close(v, Rect::new(95.0, 95.0, 95.0 + width, 95.0 + height)) || xf.as_coeffs()[0] <= 0.0 {
            wrong.push(format!("{width} × {height}: {v:?}, {xf:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

fn close(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-9)
}

/// Two rectangles 50 pt high at y 100, both selected with Use Preview Bounds on: one from x 0 to
/// 10 with a 2 pt stroke, which sets the left edge of the paths, and one from x 3 to 10 with a
/// 10 pt stroke, which sets every edge of the visual box, (-2, 95) to (15, 155).
fn thin_and_thick() -> (Session, [NodeId; 2]) {
    let mut s = session();
    let ids = [rect(&mut s, 0.0, 10.0, 2.0), rect(&mut s, 3.0, 7.0, 10.0)];
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [ids[0].0, ids[1].0]}));
    assert!(close(s.transform_bounds(&ids).unwrap(), Rect::new(-2.0, 95.0, 15.0, 155.0)));
    (s, ids)
}

#[test]
fn set_bounds_measures_the_margins_on_each_side_object_by_object() {
    // Set to 37 wide from the left edge with strokes kept, the paths scale by 3.1, and the left edge
    // of the visual box stays at -2.
    let (mut s, ids) = thin_and_thick();
    run(&mut s, "object.setBounds", json!({"width": 37, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&ids).unwrap();
    assert!(close(v, Rect::new(-2.0, 95.0, 35.0, 155.0)), "{v:?}");
    assert!(close(geometric(&s, ids[0]), Rect::new(-1.0, 100.0, 30.0, 150.0)), "{:?}", geometric(&s, ids[0]));
    assert!(close(geometric(&s, ids[1]), Rect::new(8.3, 100.0, 30.0, 150.0)), "{:?}", geometric(&s, ids[1]));
}

#[test]
fn set_bounds_scales_both_ways_at_once_when_strokes_scale_and_the_sizes_are_out_of_proportion() {
    // Each stroke scales by the square root of the product of the two scales, so the width it
    // adds depends on the height too. The visual box is 40 × 100.
    let (mut s, ids) = thin_and_thick();
    run(&mut s, "object.setBounds", json!({"width": 40, "height": 100, "reference": 0, "strokes": true}));
    let v = s.transform_bounds(&ids).unwrap();
    assert!(close(v, Rect::new(-2.0, 95.0, 38.0, 195.0)), "{v:?}");
}

#[test]
fn set_bounds_measures_paths_turned_together_square_to_their_box() {
    // Turned 30° together, the paths are measured square to their turned box: it is 37 wide, and
    // its top-left corner stays where it was.
    let (mut s, ids) = thin_and_thick();
    run(&mut s, "object.rotate", json!({"angle": 30}));
    let before = s.transform_box(&ids).unwrap();
    run(&mut s, "object.setBounds", json!({"width": 37, "reference": 0, "strokes": false}));
    let after = s.transform_box(&ids).unwrap();
    assert!((after.angle - 30.0).abs() < 1e-9 && (after.rect.width() - 37.0).abs() < 1e-9, "{after:?}");
    assert!((after.rect.height() - 60.0).abs() < 1e-9, "{after:?}");
    assert!(after.reference_point(0).distance(before.reference_point(0)) < 1e-9, "{before:?} {after:?}");
}

#[test]
fn a_size_below_what_the_kept_strokes_of_several_paths_add_gives_them_the_least_width() {
    // At their least width, 0.001 pt together, the paths scale by 1e-4 and have a visual box that is
    // the 10 pt thick stroke around the thicker path, 0.0007 pt wide. A width of 0 or more below 10
    // gives both paths that scale, and the left edge of the visual box stays at -2. A negative width
    // turns the paths over, as it does one path: the visual box is 37 pt and twice the 7 pt the
    // strokes add to the width, 51 pt.
    let least = [Rect::new(2.9997, 100.0, 3.0007, 150.0), Rect::new(3.0, 100.0, 3.0007, 150.0)];
    let mut wrong = vec![];
    for (width, paths, visual) in [
        (8.0, least, Rect::new(-2.0, 95.0, 8.0007, 155.0)),
        (0.0, least, Rect::new(-2.0, 95.0, 8.0007, 155.0)),
        (-37.0, [Rect::new(-45.0, 100.0, 0.0, 150.0), Rect::new(-45.0, 100.0, -13.5, 150.0)], Rect::new(-50.0, 95.0, 1.0, 155.0)),
    ] {
        let (mut s, ids) = thin_and_thick();
        run(&mut s, "object.setBounds", json!({"width": width, "reference": 0, "strokes": false}));
        let (g, v) = (ids.map(|id| geometric(&s, id)), s.transform_bounds(&ids).unwrap());
        if !close(g[0], paths[0]) || !close(g[1], paths[1]) || !close(v, visual) {
            wrong.push(format!("width {width}: paths {g:?}, visual box {v:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The x and y scales of the live rectangle `id`.
fn rectangle_scales(s: &Session, id: NodeId) -> [f64; 2] {
    let Some(vectorcraft_doc::LiveShape::Rectangle { xf, .. }) = s.doc().unwrap().doc.node(id).unwrap().live_shape() else { panic!("the rectangle") };
    let [a, _, _, d, ..] = xf.as_coeffs();
    [a, d]
}

#[test]
fn a_negative_size_gives_the_visual_box_that_size_when_strokes_scale() {
    // The 60 × 50 rectangle with a 4 pt stroke has a 64 × 54 visual box. The stroke scales with the
    // path, so each size given is the size of the turned visual box, and a side not given keeps its size.
    let mut wrong = vec![];
    for basis in ["box", "page"] {
        for interaction in [false, true] {
            for (params, size) in [
                (json!({"width": -108}), [108.0, 54.0]),
                (json!({"width": -3}), [3.0, 54.0]),
                (json!({"height": -108}), [64.0, 108.0]),
                (json!({"width": -108, "height": -27}), [108.0, 27.0]),
                (json!({"width": -108, "height": 27}), [108.0, 27.0]),
                (json!({"width": 32, "height": -108}), [32.0, 108.0]),
                (json!({"width": -128, "proportional": true}), [128.0, 108.0]),
                (json!({"height": -108, "proportional": true}), [128.0, 108.0]),
            ] {
                let mut s = session();
                let id = rect(&mut s, 100.0, 60.0, 4.0);
                preview(&mut s, true);
                let mut p = params;
                p["basis"] = json!(basis);
                p["strokes"] = json!(true);
                if interaction {
                    s.begin_interaction("Set Bounds").unwrap();
                    s.preview("object.setBounds", &p).unwrap();
                    s.commit_interaction().unwrap();
                } else {
                    run(&mut s, "object.setBounds", p.clone());
                }
                let v = s.transform_bounds(&[id]).unwrap();
                // A proportional size turns both sides, as a uniform scale does.
                let turned = |key: &str| p[key].as_f64().is_some_and(|size| size < 0.0) || p["proportional"] == json!(true);
                let scales = rectangle_scales(&s, id);
                if (v.width() - size[0]).abs() > 1e-6
                    || (v.height() - size[1]).abs() > 1e-6
                    || (scales[0] < 0.0) != turned("width")
                    || (scales[1] < 0.0) != turned("height")
                    || v.center().distance(Point::new(130.0, 125.0)) > 1e-6
                {
                    wrong.push(format!("{p}, interaction {interaction}: {} × {} at {:?}, scales {scales:?}", v.width(), v.height(), v.center()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_negative_size_fits_several_paths_with_different_strokes() {
    // The visual box is 17 × 60. With scaling strokes a negative size is the size of the turned box.
    // With strokes kept, the 7 pt that the strokes add to the width, and the 10 pt that they add to
    // the height, are added twice.
    let mut wrong = vec![];
    for basis in ["box", "page"] {
        for (params, size) in [
            (json!({"width": -40, "strokes": true}), [40.0, 60.0]),
            (json!({"height": -90, "strokes": true}), [17.0, 90.0]),
            (json!({"width": -40, "height": -90, "strokes": true}), [40.0, 90.0]),
            (json!({"width": -37, "strokes": false}), [51.0, 60.0]),
            (json!({"height": -90, "strokes": false}), [17.0, 110.0]),
            (json!({"width": -37, "height": 90, "strokes": false}), [51.0, 90.0]),
        ] {
            let (mut s, ids) = thin_and_thick();
            let mut p = params;
            p["basis"] = json!(basis);
            run(&mut s, "object.setBounds", p.clone());
            let v = s.transform_bounds(&ids).unwrap();
            if (v.width() - size[0]).abs() > 1e-6 || (v.height() - size[1]).abs() > 1e-6 {
                wrong.push(format!("{p}: {} × {}, not {size:?}", v.width(), v.height()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_negative_size_measures_art_with_effects_as_drawn() {
    // Scaled to 50% by its effect, the 100 × 50 rectangle has a 50 × 25 visual box.
    let mut wrong = vec![];
    for basis in ["box", "page"] {
        for (key, size) in [("width", [80.0, 25.0]), ("height", [50.0, 80.0])] {
            for strokes in [false, true] {
                let mut s = session();
                let id = rect(&mut s, 100.0, 100.0, 0.0);
                run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 50, "scaleV": 50}, "item": null}));
                preview(&mut s, true);
                let before = s.transform_bounds(&[id]).unwrap();
                assert!((before.width() - 50.0).abs() < 1e-6 && (before.height() - 25.0).abs() < 1e-6, "{before:?}");
                run(&mut s, "object.setBounds", json!({key: -80, "strokes": strokes, "basis": basis}));
                let v = s.transform_bounds(&[id]).unwrap();
                let turned = rectangle_scales(&s, id).map(|k| k < 0.0);
                if (v.width() - size[0]).abs() > 1e-6 || (v.height() - size[1]).abs() > 1e-6 || turned != [key == "width", key == "height"] {
                    wrong.push(format!("{basis}, {key}, strokes {strokes}: {v:?}, turned {turned:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_negative_size_no_scale_reaches_still_turns_the_art_over() {
    // A 4 pt path with a 40 pt stroke inside an unstroked 100 pt one. The strokes kept add nothing to
    // the visual box, and no scale makes it narrower than 40 pt, so -5 can't be reached.
    let mut s = session();
    let inner = rect(&mut s, 148.0, 4.0, 40.0);
    let outer = rect(&mut s, 100.0, 100.0, 0.0);
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [outer.0, inner.0]}));
    run(&mut s, "object.setBounds", json!({"width": -5, "strokes": false}));
    let v = s.transform_bounds(&[outer, inner]).unwrap();
    assert!(v.width() > 40.0, "{v:?}");
    assert!(rectangle_scales(&s, outer)[0] < 0.0, "{:?}", rectangle_scales(&s, outer));
    assert!(geometric(&s, outer).width() > 1e-6, "{:?}", geometric(&s, outer));
}

#[test]
fn set_bounds_leaves_the_height_of_lines_with_no_height() {
    // Horizontal lines at y 100 with square caps, from x 0 to 10 with a 2 pt stroke and from x 3 to
    // 10 with a 10 pt stroke: the visual box is (-2, 95) to (15, 105). They have no height to
    // scale, so the height stays 10; the width becomes 37 from the left edge.
    let mut s = session();
    let mut ids = vec![];
    for (x, weight) in [(0.0, 2.0), (3.0, 10.0)] {
        ids.push(NodeId(run(&mut s, "shape.line", json!({"x1": x, "y1": 100, "x2": 10, "y2": 100}))["id"].as_u64().unwrap()));
        run(&mut s, "stroke.set", json!({"weight": weight, "cap": "square"}));
    }
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [ids[0].0, ids[1].0]}));
    assert!(close(s.transform_bounds(&ids).unwrap(), Rect::new(-2.0, 95.0, 15.0, 105.0)), "{:?}", s.transform_bounds(&ids));
    run(&mut s, "object.setBounds", json!({"width": 37, "height": 30, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&ids).unwrap();
    assert!(close(v, Rect::new(-2.0, 95.0, 35.0, 105.0)), "{v:?}");
    assert!(close(geometric(&s, ids[1]), Rect::new(8.3, 100.0, 30.0, 100.0)), "{:?}", geometric(&s, ids[1]));
}

/// A line with a 2 pt stroke and butt caps, selected, with Use Preview Bounds on.
fn butt_line(s: &mut Session, from: (f64, f64), to: (f64, f64)) -> NodeId {
    let id = NodeId(run(s, "shape.line", json!({"x1": from.0, "y1": from.1, "x2": to.0, "y2": to.1}))["id"].as_u64().unwrap());
    run(s, "stroke.set", json!({"weight": 2, "cap": "butt"}));
    preview(s, true);
    run(s, "select.set", json!({"ids": [id.0]}));
    id
}

#[test]
fn set_bounds_gives_a_butt_line_the_whole_height() {
    // A butt cap ends at the anchor, so 10 mm (28.3465 pt) is the length of the line itself.
    let mut s = session();
    let id = butt_line(&mut s, (100.0, 100.0), (100.0, 140.0));
    assert!(close(s.transform_bounds(&[id]).unwrap(), Rect::new(99.0, 100.0, 101.0, 140.0)), "{:?}", s.transform_bounds(&[id]));
    run(&mut s, "object.setBounds", json!({"height": 28.3465, "reference": 0, "strokes": false}));
    assert!(close(geometric(&s, id), Rect::new(100.0, 100.0, 100.0, 128.3465)), "{:?}", geometric(&s, id));
    assert!(close(s.transform_bounds(&[id]).unwrap(), Rect::new(99.0, 100.0, 101.0, 128.3465)), "{:?}", s.transform_bounds(&[id]));
}

#[test]
fn page_bounds_can_scale_an_unlinked_axis_made_only_by_a_stroke() {
    for (side, to, size) in [("width", (100.0, 200.0), (20.0, 100.0)), ("height", (200.0, 100.0), (100.0, 20.0))] {
        let mut s = session();
        let id = butt_line(&mut s, (100.0, 100.0), to);
        run(&mut s, "stroke.set", json!({"weight": 10}));
        let before = s.transform_bounds(&[id]).unwrap();
        let mut params = json!({"basis": "page", "proportional": false, "strokes": false});
        params[side] = json!(20);
        run(&mut s, "object.setBounds", params.clone());
        assert!(close(s.transform_bounds(&[id]).unwrap(), before));

        params["strokes"] = json!(true);
        run(&mut s, "object.setBounds", params);
        let fitted = s.transform_bounds(&[id]).unwrap();
        assert!((fitted.width() - size.0).abs() < 1e-6 && (fitted.height() - size.1).abs() < 1e-6, "{side}: {fitted:?}");
    }
}

#[test]
fn a_fixed_linked_stroke_axis_cannot_resize_the_other_axis() {
    let mut s = session();
    let id = butt_line(&mut s, (100.0, 100.0), (100.0, 200.0));
    run(&mut s, "stroke.set", json!({"weight": 10}));
    let before = s.transform_bounds(&[id]).unwrap();
    let mut params = json!({"basis": "page", "width": 20, "proportional": true, "strokes": false});
    let error = s.execute("object.setBounds", &params).unwrap_err().to_string();
    assert!(error.contains("linked width cannot change"), "{error}");
    assert!(close(s.transform_bounds(&[id]).unwrap(), before));

    params["strokes"] = json!(true);
    run(&mut s, "object.setBounds", params);
    let fitted = s.transform_bounds(&[id]).unwrap();
    assert!((fitted.width() - 20.0).abs() < 1e-6 && (fitted.height() - 200.0).abs() < 1e-6, "{fitted:?}");
}

#[test]
fn mirrored_preview_clamps_only_in_page_basis_unless_numeric_sizing_opts_out() {
    for proportional in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 100.0, 0.0);
        preview(&mut s, false);
        for (basis, clamp, expected) in [("page", true, 0.01), ("page", false, 0.001), ("box", true, 0.001), ("box", false, 0.001)] {
            let params = json!({"basis": basis, "width": -0.001, "proportional": proportional, "clampPreview": clamp});
            s.begin_interaction("Set Bounds").unwrap();
            s.preview("object.setBounds", &params).unwrap();
            let fitted = s.transform_bounds(&[id]).unwrap();
            assert!((fitted.width() - expected).abs() < 1e-7, "{params:?}: {fitted:?}");
            s.cancel_interaction().unwrap();
        }
    }
}

#[test]
fn transform_review_rejects_a_preview_floor_that_would_put_area_type_out_of_range() {
    let mut s = session();
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    let area = json!({"x": 0, "y": 0, "size": 12, "area": {"width": 100, "height": 100}, "text": "Area type"});
    let id = NodeId(run(&mut s, "text.create", area)["id"].as_u64().unwrap());
    preview(&mut s, false);
    let before = s.doc().unwrap().doc.node(id).unwrap().clone();
    let mut params = json!({"basis": "page", "width": -0.001, "typeAreas": true, "origin": [999_950_000, 0]});
    s.begin_interaction("Set Bounds").unwrap();
    let err = s.preview("object.setBounds", &params).unwrap_err();
    assert!(err.to_string().contains("outside its allowed range"), "{err}");
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap(), &before, "failed preview changed the frame");

    params["clampPreview"] = json!(false);
    s.begin_interaction("Set Bounds").unwrap();
    s.preview("object.setBounds", &params).unwrap();
    let result = s.transform_bounds(&[id]).unwrap();
    assert!((result.width() - 0.001).abs() < 1e-7, "{result:?}");
    s.cancel_interaction().unwrap();
}

#[test]
fn transform_review_page_size_includes_the_rebuilt_repeat_gap() {
    let mut s = session();
    rect(&mut s, 0.0, 10.0, 0.0);
    let id = NodeId(run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 5}))["id"].as_u64().unwrap());
    preview(&mut s, false);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert!((s.transform_bounds(&[id]).unwrap().width() - 25.0).abs() < 1e-9);
    run(&mut s, "object.setBounds", json!({"basis": "page", "width": 100, "proportional": false}));
    let result = s.transform_bounds(&[id]).unwrap();
    assert!((result.width() - 100.0).abs() < 1e-6 && (result.height() - 50.0).abs() < 1e-6, "{result:?}");
}

#[test]
fn page_bounds_measure_the_transformed_triangle_inside_a_symbol() {
    let mut s = session();
    let anchors = json!([{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 0, "y": 100}]);
    run(&mut s, "path.create", json!({"anchors": anchors, "closed": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Triangle"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.transform", json!({"matrix": Affine::rotate(std::f64::consts::FRAC_PI_4).as_coeffs()}));
    preview(&mut s, false);
    let initial = s.transform_bounds(&[id]).unwrap();
    assert!((initial.height() - 100.0 / 2.0_f64.sqrt()).abs() < 1e-6, "{initial:?}");

    run(&mut s, "object.setBounds", json!({"basis": "page", "height": 100}));
    let measured = s.transform_bounds(&[id]).unwrap();
    assert!((measured.height() - 100.0).abs() < 1e-6, "{measured:?}");
    let doc = &s.doc().unwrap().doc;
    let NodeKind::SymbolInstance { symbol, xf } = &doc.node(id).unwrap().kind else { panic!("expected a symbol instance") };
    let symbols = doc.symbol_boxes();
    let actual = symbols.measure_art(symbol, |art| art.bounds_in(&symbols, *xf, false)).flatten().unwrap();
    assert!(close(measured, actual), "{measured:?} versus {actual:?}");
}

fn square_grid(s: &mut Session) -> NodeId {
    run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(s, "paint.setStroke", json!({"none": true}));
    NodeId(run(s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 5}))["id"].as_u64().unwrap())
}

fn grid_symbol(s: &mut Session) -> NodeId {
    let grid = square_grid(s);
    run(s, "select.set", json!({"ids": [grid.0]}));
    let id = NodeId(run(s, "symbol.new", json!({"name": "Grid"}))["id"].as_u64().unwrap());
    run(s, "select.set", json!({"ids": [id.0]}));
    id
}

#[test]
fn aligned_symbol_measures_a_grid_rebuilt_under_nonuniform_scale() {
    let mut s = session();
    let id = grid_symbol(&mut s);
    preview(&mut s, false);
    let initial = s.selection_page_bounds().unwrap();
    run(&mut s, "object.transform", json!({"matrix": [2, 0, 0, 1, 0, 0]}));
    let scaled = s.selection_page_bounds().unwrap();
    assert!(close(scaled, s.transform_bounds(&[id]).unwrap()));
    assert!((scaled.width() - (40.0 + 5.0 * 2.0_f64.sqrt())).abs() < 1e-6, "{initial:?} to {scaled:?}");
    assert!((scaled.height() - initial.height()).abs() < 1e-6);
}

#[test]
fn preview_sizing_fits_the_drawn_grid_in_direct_and_nested_symbols() {
    for nested in [false, true] {
        for basis in ["page", "box"] {
            let mut s = session();
            grid_symbol(&mut s);
            if nested {
                run(&mut s, "symbol.new", json!({"name": "Wrapped grid"}));
            }
            preview(&mut s, true);
            let before = s.selection_page_bounds().unwrap();
            let width = before.width() * 2.0;
            run(&mut s, "object.setBounds", json!({"basis": basis, "width": width, "reference": 0}));
            let readout = s.selection_page_bounds().unwrap();
            preview(&mut s, false);
            let art = s.selection_page_bounds().unwrap();
            assert!((art.width() - width).abs() < 1e-6, "{basis}, nested {nested}: {art:?}, expected width {width}");
            assert!(close(readout, art), "{readout:?} versus {art:?}");
            assert!((art.height() - before.height()).abs() < 1e-6 && art.origin().distance(before.origin()) < 1e-6);
        }
    }
}

#[test]
fn linked_preview_sizing_fits_an_inset_stroke_in_a_grid_symbol() {
    for basis in ["page", "box"] {
        let mut s = session();
        // A square grid stays uniformly scaled through symbol normalization.
        run(&mut s, "shape.rectangle", json!({"x": 0, "y": 100, "width": 50, "height": 100}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 0}));
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 115, "width": 10, "height": 20}));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        run(&mut s, "stroke.set", json!({"weight": 10}));
        run(&mut s, "select.all", json!({}));
        let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Grid with inset stroke"}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        preview(&mut s, true);

        let before = s.selection_page_bounds().unwrap();
        let width = before.width() / 5.0;
        run(&mut s, "object.setBounds", json!({"basis": basis, "width": width, "reference": 0, "proportional": true, "strokes": false}));
        let after = s.selection_page_bounds().unwrap();
        assert!((after.width() - width).abs() < 1e-6, "{basis}: {after:?}, expected width {width}");
        assert!(after.origin().distance(before.origin()) < 1e-6, "{basis}: {before:?} to {after:?}");
        preview(&mut s, false);
        assert!(after.width() > s.selection_page_bounds().unwrap().width(), "the inset stroke now sets the width");
    }
}

#[test]
fn proportional_sizing_refits_grids_at_the_pitch_floor() {
    let mut d = Document::new(400.0, 400.0);
    let tile =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut repeat = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(tile)], -0.998, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, .. } = &mut repeat.kind {
        *rows = 1;
    }
    let grid = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
    d.symbols.push(Symbol { dynamic: false, name: "Tight grid".into(), art: Arc::new(grid.clone()) });
    let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tight grid".into(), xf: Affine::IDENTITY });
    let scaled = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tight grid".into(), xf: Affine::scale(2.0) });
    d.symbols.push(Symbol { dynamic: false, name: "Scaled tight grid".into(), art: Arc::new(scaled) });
    let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Scaled tight grid".into(), xf: Affine::IDENTITY });
    for (placement, node) in [("direct", grid), ("symbol", placed), ("nested symbol", nested)] {
        for basis in ["page", "box"] {
            let mut doc = d.clone();
            doc.insert(Some(doc.layers[0].id), 0, node.clone()).unwrap();
            let mut s = Session::new();
            s.add_document(doc, None);
            run(&mut s, "select.set", json!({"ids": [node.id.0]}));
            preview(&mut s, false);
            let before = s.selection_page_bounds().unwrap();
            let width = before.width() / 8.0;
            run(&mut s, "object.setBounds", json!({"basis": basis, "width": width, "proportional": true, "reference": 0}));
            let after = s.selection_page_bounds().unwrap();
            assert!((after.width() - width).abs() < 1e-8, "{basis}, {placement}: {after:?}, expected width {width}");
            assert!(after.height() < before.height() / 8.0, "{basis}, {placement}: {before:?} to {after:?}");
            assert!(after.origin().distance(before.origin()) < 1e-8, "{before:?} to {after:?}");

            run(&mut s, "object.setBounds", json!({"basis": basis, "width": before.width(), "proportional": true, "reference": 0}));
            let restored = s.selection_page_bounds().unwrap();
            assert!(
                (restored.width() - before.width()).abs() < 1e-8
                    && (restored.height() - before.height()).abs() < 1e-8
                    && restored.origin().distance(before.origin()) < 1e-8,
                "{basis}, {placement}: {restored:?} versus {before:?}"
            );
        }
    }
}

/// Place each symbol in document space as the renderer does, then project the expanded copies.
fn expanded_grid_box(doc: &Document, node: &Node, to_box: Affine) -> Rect {
    match &node.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            let art = &doc.symbols.iter().find(|def| def.name == *symbol).unwrap().art;
            expanded_grid_box(doc, &doc.place_symbol_art(symbol, art, *xf).unwrap(), to_box)
        }
        NodeKind::Group { children, .. } => children.iter().map(|n| expanded_grid_box(doc, n, to_box)).reduce(|a, b| a.union(b)).unwrap(),
        NodeKind::Repeat(repeat) => repeat.expand(Some(doc)).iter().map(|n| expanded_grid_box(doc, n, to_box)).reduce(|a, b| a.union(b)).unwrap(),
        NodeKind::Path { path, .. } => path.transformed(to_box).bounds().unwrap(),
        _ => panic!("unexpected grid artwork"),
    }
}

#[test]
fn box_sizing_refits_the_rebuilt_symbol_grid_in_its_own_frame() {
    for (angle, nesting) in [(0, 0), (30, 0), (30, 1), (30, 2)] {
        for use_preview in [false, true] {
            let mut s = session();
            let mut id = if nesting == 0 { square_grid(&mut s) } else { grid_symbol(&mut s) };
            if nesting == 2 {
                id = NodeId(run(&mut s, "symbol.new", json!({"name": "Wrapped grid"}))["id"].as_u64().unwrap());
            }
            preview(&mut s, use_preview);
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            run(&mut s, "object.rotate", json!({"angle": angle}));
            let frame = s.transform_box(&[id]).unwrap();
            let measure = |s: &Session| {
                let doc = &s.doc().unwrap().doc;
                expanded_grid_box(doc, doc.node(id).unwrap(), frame.to_doc().inverse())
            };
            let before = measure(&s);
            let width = before.width() * 2.0;
            run(&mut s, "object.setBounds", json!({"width": width, "reference": 0}));
            let after = measure(&s);
            assert!((after.width() - width).abs() < 1e-6, "{angle}°, nesting {nesting}, preview {use_preview}: {before:?} to {after:?}");
            assert!((after.height() - before.height()).abs() < 1e-6, "{before:?} to {after:?}");
            assert!(after.origin().distance(before.origin()) < 1e-6, "{before:?} to {after:?}");
            assert!(close(s.transform_box(&[id]).unwrap().rect, after), "{after:?}");
        }
    }
}

#[test]
fn linked_sizing_refits_legacy_rounded_corners_inside_nested_symbols() {
    let mut d = Document::new(400.0, 400.0);
    // Model a saved definition directly. Creating a new symbol would normalize its art.
    let shape = vectorcraft_doc::LiveShape::Rectangle {
        w: 100.0,
        h: 60.0,
        radii: [22.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::rotate(std::f64::consts::FRAC_PI_6) * Affine::scale_non_uniform(1.5, 0.7),
    };
    let mut art = Node::path(d.alloc_id(), shape.to_path(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let NodeKind::Path { live, .. } = &mut art.kind else { panic!("expected a path") };
    *live = Some(Box::new(shape));
    d.symbols.push(Symbol { dynamic: false, name: "Legacy rectangle".into(), art: Arc::new(art) });
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Legacy rectangle".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Wrapped rectangle".into(), art: Arc::new(inner) });
    let outer = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wrapped rectangle".into(), xf: Affine::IDENTITY });
    let id = outer.id;
    d.insert(Some(d.layers[0].id), 0, outer).unwrap();
    for basis in ["box", "page"] {
        let mut s = Session::new();
        s.add_document(d.clone(), None);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        preview(&mut s, false);
        let bounds = |s: &Session| {
            if basis == "box" { s.transform_box(&[id]).unwrap().rect } else { s.selection_page_bounds().unwrap() }
        };
        let before = bounds(&s);
        let width = before.width() * 1.7;
        run(&mut s, "object.setBounds", json!({"basis": basis, "width": width, "proportional": true, "corners": true, "reference": 0}));
        let after = bounds(&s);
        assert!((after.width() - width).abs() < 1e-6, "{basis}: {before:?} to {after:?}, expected width {width}");
        assert!(after.origin().distance(before.origin()) < 1e-6, "{basis}: {before:?} to {after:?}");
    }
}

#[test]
fn page_sizing_refits_a_rotated_grid_inside_nested_symbols() {
    let mut s = session();
    grid_symbol(&mut s);
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Wrapped grid"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    preview(&mut s, false);
    run(&mut s, "object.transform", json!({"matrix": Affine::rotate(std::f64::consts::FRAC_PI_4).as_coeffs()}));
    let before = s.selection_page_bounds().unwrap();
    run(&mut s, "object.setBounds", json!({"basis": "page", "width": before.width() * 2.0}));
    let after = s.selection_page_bounds().unwrap();
    assert!((after.width() - before.width() * 2.0).abs() < 1e-6, "{before:?} to {after:?}");
    assert!((after.height() - before.height()).abs() < 1e-6);
    assert!(after.center().distance(before.center()) < 1e-6);
}

#[test]
fn mixed_page_sizing_refits_the_grid_and_only_moves_selected_anchors() {
    let mut s = session();
    let grid = square_grid(&mut s);
    let line = NodeId(run(&mut s, "path.create", json!({"d": "M5 4 L100 80"}))["id"].as_u64().unwrap());
    preview(&mut s, false);
    run(&mut s, "select.set", json!({"ids": [grid.0]}));
    run(&mut s, "select.anchors", json!({"id": line.0, "anchors": [[0, 0]], "mode": "add"}));
    let before = s.selection_page_bounds().unwrap();
    let anchor_box = |s: &Session| {
        let st = s.doc().unwrap();
        st.selection.anchors_box(&st.doc).unwrap()
    };
    let initial_anchor = anchor_box(&s);
    let width = 100.0;
    let params = json!({"basis": "page", "width": width, "reference": 0});
    let check = |s: &Session| {
        let after = s.selection_page_bounds().unwrap();
        // The measured fit stops within 1e-9 of the larger requested dimension.
        let fit_tolerance = 1e-9 * width;
        assert!((after.width() - width).abs() <= fit_tolerance, "{before:?} to {after:?}");
        assert_eq!(after.origin(), before.origin());
        assert!((after.height() - before.height()).abs() <= fit_tolerance, "{before:?} to {after:?}");
        let changed = anchor_box(s);
        assert!(changed.x0 > initial_anchor.x0 && (changed.y0 - initial_anchor.y0).abs() <= fit_tolerance, "{changed:?}");
        let path = s.doc().unwrap().doc.node(line).unwrap().path_data().unwrap();
        assert_eq!(path.subpaths[0].anchors[1].p, Point::new(100.0, 80.0));
    };
    run(&mut s, "object.setBounds", params.clone());
    check(&s);
    run(&mut s, "edit.undo", json!({}));
    s.begin_interaction("Transform").unwrap();
    s.preview("object.setBounds", &params).unwrap();
    s.commit_interaction().unwrap();
    check(&s);
}

fn nested_rotated_triangle() -> (Document, NodeId, [Point; 3], Affine) {
    let mut d = Document::new(400.0, 400.0);
    let vertices = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&vertices, true));
    let triangle = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Triangle".into(), art: Arc::new(triangle) });
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    let rotated = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: turn });
    d.symbols.push(Symbol { dynamic: false, name: "Turned".into(), art: Arc::new(rotated) });
    let next = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Turned".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Wrapped".into(), art: Arc::new(next) });
    let outer = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wrapped".into(), xf: Affine::IDENTITY });
    let id = outer.id;
    d.insert(Some(d.layers[0].id), 0, outer).unwrap();
    (d, id, vertices, turn)
}

#[test]
fn sizing_an_aligned_symbol_measures_its_nested_rotated_triangle() {
    let (d, id, vertices, turn) = nested_rotated_triangle();
    for basis in ["page", "box"] {
        let mut s = Session::new();
        s.add_document(d.clone(), None);
        preview(&mut s, false);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let readout = if basis == "box" { s.transform_box(&[id]).unwrap().rect } else { s.selection_page_bounds().unwrap() };
        let original = s.doc().unwrap().doc.node(id).unwrap().clone();
        run(&mut s, "object.setBounds", json!({"basis": basis, "height": readout.height()}));
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap(), &original, "{basis}: {readout:?}");
        let target = 100.0;
        run(&mut s, "object.setBounds", json!({"basis": basis, "height": target}));
        let doc = &s.doc().unwrap().doc;
        let NodeKind::SymbolInstance { xf, .. } = &doc.node(id).unwrap().kind else { panic!("expected the outer symbol instance") };
        let [a, b, c] = vertices.map(|p| *xf * turn * p);
        let actual = Rect::from_points(a, b).union_pt(c);
        assert!((actual.height() - target).abs() < 1e-6, "{basis}: {actual:?}");
    }
}

#[test]
fn transform_review_mixed_page_sizing_agrees_with_the_nested_symbol_readout() {
    let (d, id, _, _) = nested_rotated_triangle();
    let mut s = Session::new();
    s.add_document(d, None);
    let anchor = NodeId(run(&mut s, "path.create", json!({"anchors": [{"x": 0, "y": 20}, {"x": 20, "y": 30}]}))["id"].as_u64().unwrap());
    preview(&mut s, false);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "select.anchors", json!({"id": anchor.0, "anchors": [[0, 0]], "mode": "add"}));
    let before = s.selection_page_readout().unwrap();
    assert!(!before.approximate && (before.rect.height() - 100.0 / 2.0_f64.sqrt()).abs() < 1e-6, "{before:?}");
    run(&mut s, "object.setBounds", json!({"basis": "page", "height": before.rect.height()}));
    let after = s.selection_page_readout().unwrap();
    assert!(close(after.rect, before.rect), "{before:?} to {after:?}");
    let NodeKind::SymbolInstance { xf, .. } = s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected the selected symbol") };
    assert_eq!(xf, Affine::IDENTITY);
}

fn expensive_symbol_group() -> (Document, NodeId) {
    let mut d = Document::new(400.0, 400.0);
    let triangle = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)], true));
    // The clip limits how much geometry the fixture has to measure at each placement.
    // The work meter still counts the symbol's full subtree.
    let art = (0..7_999).map(|_| Arc::new(Node::path(d.alloc_id(), triangle.clone(), Appearance::default_art()))).collect();
    let art = Node::new(d.alloc_id(), NodeKind::Group { children: art, clip: true });
    d.symbols.push(Symbol { dynamic: false, name: "Triangle clip".into(), art: Arc::new(art) });
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    let instances = (1..=2_001)
        .map(|i| {
            let scale = if i == 2_001 { 1.0 } else { f64::from(i) / 100_000.0 };
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle clip".into(), xf: turn * Affine::scale(scale) }))
        })
        .collect();
    let mut group = Node::group(d.alloc_id(), instances);
    group.bbox_angle = 15.0;
    let id = group.id;
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    (d, id)
}

#[test]
fn mixed_preview_bounds_flag_exhaustion_and_reject_sizing() {
    let (d, group) = expensive_symbol_group();
    let mut s = Session::new();
    s.add_document(d, None);
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let repeat = NodeId(run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2}))["id"].as_u64().unwrap());
    let line = NodeId(run(&mut s, "path.create", json!({"d": "M0 0 L100 80"}))["id"].as_u64().unwrap());
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [repeat.0]}));
    run(&mut s, "select.anchors", json!({"id": line.0, "anchors": [[0, 0]], "mode": "add"}));
    let before = s.selection_page_readout().unwrap();
    assert!(before.approximate, "{before:?}");
    let msg = s.execute("object.setBounds", &json!({"basis": "page", "width": before.rect.width() * 2.0})).unwrap_err().to_string();
    assert!(msg.contains("exact bounds exceed the work limit"), "{msg}");
    assert_eq!(s.selection_page_readout(), Some(before));

    let x = before.rect.center().x + 15.0;
    run(&mut s, "object.setBounds", json!({"basis": "page", "x": x}));
    let moved = s.selection_page_readout().unwrap();
    assert!(moved.approximate && (moved.rect.center().x - x).abs() < 1e-6, "{moved:?}");
}

#[test]
fn transform_review_requires_exact_symbol_sizing_but_allows_a_move() {
    let (d, id) = expensive_symbol_group();
    let mut s = Session::new();
    s.add_document(d, None);
    preview(&mut s, false);
    run(&mut s, "select.set", json!({"ids": [id.0]}));

    let readout = s.transform_box(&[id]).unwrap();
    let err = s.execute("object.setBounds", &json!({"height": readout.rect.height() * 2.0})).unwrap_err();
    assert!(err.to_string().contains("exact bounds exceed the work limit"), "{err}");
    assert_eq!(s.transform_box(&[id]).unwrap(), readout, "the rejected resize changed the box");
    let info = run(&mut s, "info.readout", json!({}));
    assert_eq!(info["boundsApproximate"], true, "{info}");
    assert!(info["height"].as_f64().is_some_and(|height| height >= 100.0 / 2.0_f64.sqrt()), "{info}");

    let target = readout.center().x + 12.0;
    run(&mut s, "object.setBounds", json!({"x": target}));
    let moved = s.transform_box(&[id]).unwrap();
    assert!((moved.center().x - target).abs() < 1e-6, "{moved:?}");
}

/// Replace with Top Object, Match Objects and Swap Objects refuse to size an object by an estimated
/// box, under their own name and before anything changes. A copy that keeps its size and a match of the rotation alone still work.
#[test]
fn arrange_commands_do_not_size_objects_by_an_estimated_box() {
    let (d, estimated) = expensive_symbol_group();
    let mut s = Session::new();
    s.add_document(d, None);
    preview(&mut s, false);
    let top = rect(&mut s, 250.0, 50.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [estimated.0, top.0]}));
    let was = (s.transform_box(&[estimated]).unwrap(), s.transform_box(&[top]).unwrap());
    let steps = s.active().unwrap().history.undo.len();
    for (cmd, params) in [
        ("addon.arrange.replace", json!({"fit": "bounds"})),
        ("addon.arrange.replace", json!({"fit": "proportional", "keep": true})),
        ("addon.arrange.match", json!({"size": "both", "source": "bottom"})),
        ("addon.arrange.match", json!({"size": "width", "source": "bottom", "rotate": true})),
        ("addon.arrange.match", json!({"size": "both", "source": "top"})),
        ("addon.arrange.swap", json!({"size": true})),
    ] {
        let err = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(err.contains(cmd) && err.contains("exact bounds exceed the work limit"), "{cmd} {params}: {err}");
        assert_eq!((s.transform_box(&[estimated]).unwrap(), s.transform_box(&[top]).unwrap()), was, "{cmd} {params}");
        assert_eq!(s.active().unwrap().history.undo.len(), steps, "{cmd} {params}");
    }

    run(&mut s, "addon.arrange.match", json!({"rotate": true, "source": "bottom"}));
    assert!((s.doc().unwrap().doc.bbox_angle(&[top]) - 15.0).abs() < 1e-6);
    run(&mut s, "edit.undo", json!({}));

    let ids = run(&mut s, "addon.arrange.replace", json!({"fit": "keep"}))["ids"].clone();
    let copy = NodeId(ids[0].as_u64().unwrap());
    let copied = s.transform_box(&[copy]).unwrap();
    assert!((copied.rect.width() - 50.0).abs() < 1e-6 && (copied.rect.height() - 50.0).abs() < 1e-6, "{copied:?}");
    assert!((copied.center() - was.0.center()).hypot() < 1e-6, "{copied:?} at {:?}", was.0);
    assert!(s.doc().unwrap().doc.node(estimated).is_none(), "the copy replaces the object");
}

/// Match Objects checks the size it gives with the measurement that gave it. The stroke of the small
/// square stays inside the wide one's sides, so the Repeat is no wider for it.
#[test]
fn match_objects_gives_a_repeat_the_size_that_its_strokes_reach() {
    let mut s = session();
    let small = rect(&mut s, 90.0, 20.0, 10.0);
    let wide = rect(&mut s, 50.0, 100.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [small.0, wide.0]}));
    let repeat = NodeId(run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 5}))["id"].as_u64().unwrap());
    let source = rect(&mut s, 400.0, 300.0, 0.0);
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [repeat.0, source.0]}));
    run(&mut s, "addon.arrange.match", json!({"size": "both", "source": "top", "scaleStrokes": false}));
    let matched = s.transform_box(&[repeat]).unwrap().rect;
    assert!((matched.width() - 300.0).abs() < 1e-6 && (matched.height() - 50.0).abs() < 1e-6, "{matched:?}");
}

#[test]
fn transform_review_nested_repeater_estimate_allows_position_edits() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_doc::RepeatSpec;

    let mut d = Document::new(400.0, 400.0);
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    // A valid boundary dense enough that preparing its segment index exhausts exact measurement.
    let segments = 140_000;
    for i in 1..=segments {
        path.line_to((100.0 * f64::from(i) / f64::from(segments), 0.0));
    }
    path.line_to((100.0, 100.0));
    path.line_to((0.0, 100.0));
    path.close_path();
    let dense = Arc::new(Node::path(d.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art()));
    let tile = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let boundary = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 100.0)), Appearance::default_art()));
    let inner = RepeatSpec::repeater(vec![tile.clone()], dense);
    let mut outer = RepeatSpec::repeater(vec![tile], boundary);
    outer.source[0] = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(inner)));
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Repeat(outer))).unwrap();
    let mut s = Session::new();
    s.add_document(d, None);
    preview(&mut s, false);
    run(&mut s, "select.set", json!({"ids": [id.0]}));

    let before = s.selection_page_readout().expect("estimated bounds");
    assert!(before.approximate && before.rect.width() > 0.0, "{before:?}");
    let resize = s.execute("object.setBounds", &json!({"basis": "page", "width": before.rect.width() * 2.0})).unwrap_err();
    assert!(resize.to_string().contains("exact bounds exceed the work limit"), "{resize}");

    let target = before.rect.center().x + 12.0;
    run(&mut s, "object.setBounds", json!({"basis": "page", "x": target}));
    let after = s.selection_page_readout().expect("estimated bounds after the move");
    assert!(after.approximate && (after.rect.center().x - target).abs() < 1e-6, "{after:?}");
}

#[test]
fn default_box_size_keeps_the_geometrically_empty_axis_fixed() {
    let mut s = session();
    let id = butt_line(&mut s, (100.0, 100.0), (100.0, 200.0));
    run(&mut s, "stroke.set", json!({"weight": 10}));
    run(&mut s, "object.setBounds", json!({"height": 200, "strokes": true}));
    let fitted = s.transform_bounds(&[id]).unwrap();
    assert!((fitted.width() - 10.0 * 2.0_f64.sqrt()).abs() < 1e-6 && (fitted.height() - 200.0).abs() < 1e-6, "{fitted:?}");
}

#[test]
fn page_preview_clamps_a_stroke_only_axis_unless_numeric_sizing_opts_out() {
    let mut s = session();
    let id = butt_line(&mut s, (100.0, 100.0), (100.0, 200.0));
    run(&mut s, "stroke.set", json!({"weight": 10}));
    let params = json!({"width": 0.05, "basis": "page", "strokes": true});
    s.begin_interaction("Set Bounds").unwrap();
    s.preview("object.setBounds", &params).unwrap();
    let clamped = s.transform_bounds(&[id]).unwrap();
    assert!((clamped.width() - 0.1).abs() < 1e-6 && (clamped.height() - 100.0).abs() < 1e-6, "{clamped:?}");
    s.cancel_interaction().unwrap();

    let mut params = params;
    params["clampPreview"] = json!(false);
    s.begin_interaction("Set Bounds").unwrap();
    s.preview("object.setBounds", &params).unwrap();
    let numeric = s.transform_bounds(&[id]).unwrap();
    assert!((numeric.width() - 0.05).abs() < 1e-6 && (numeric.height() - 100.0).abs() < 1e-6, "{numeric:?}");
}

#[test]
fn set_bounds_gives_a_diagonal_butt_line_the_size_out_of_proportion() {
    // The stroke's corners follow the line's slope, which a scale out of proportion changes.
    let mut s = session();
    let id = butt_line(&mut s, (100.0, 100.0), (130.0, 140.0));
    let before = s.transform_bounds(&[id]).unwrap();
    // The stroke's corners reach 0.8 pt across x and 0.6 pt across y at this 3-4-5 slope.
    assert!(close(before, Rect::new(99.2, 99.4, 130.8, 140.6)), "{before:?}");
    run(&mut s, "object.setBounds", json!({"height": 100, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.height() - 100.0).abs() < 1e-6, "{v:?}");
}

#[test]
fn set_bounds_gives_a_butt_path_with_slanted_corners_the_size_out_of_proportion() {
    // Square ends, but the bevel join at the apex sets the top edge by the slanted segments'
    // corners, which a scale out of proportion moves.
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 150}, {"x": 100, "y": 140}, {"x": 110, "y": 100}, {"x": 120, "y": 140}, {"x": 120, "y": 150}]);
    let id = NodeId(run(&mut s, "path.create", json!({"anchors": anchors}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"weight": 2, "cap": "butt", "join": "bevel"}));
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.setBounds", json!({"width": 60, "height": 20, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.width() - 60.0).abs() < 1e-6 && (v.height() - 20.0).abs() < 1e-6, "{v:?}");
}

/// Shrinking a broad curve can introduce an inner lobe without changing the stroke weight.
#[test]
fn set_bounds_refits_a_curve_that_becomes_tight() {
    use vectorcraft_render::effects::{preview as bounds, stroke};

    stroke::with_trim_inner_lobes(true, || {
        let mut d = Document::new(1200.0, 700.0);
        let mut path = craft_geom::BezPath::new();
        path.move_to((200.0, 100.0));
        path.curve_to((200.0 + 640.0 / 3.0, 100.0), (200.0 + 640.0 / 3.0, 420.0), (200.0, 420.0));
        // Set the right edge far from the curve so a small change in scale cannot hide a miss
        // on the left by moving the curve out of its tight range.
        path.move_to((900.0, 220.0));
        path.line_to((900.0, 300.0));
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        let pen = appearance.stroke_mut().unwrap();
        pen.cap = vectorcraft_doc::LineCap::Butt;
        pen.join = vectorcraft_doc::LineJoin::Round;
        let id = d.alloc_id();
        let n = Node::path(id, craft_geom::PathData::from_bezpath(&path), appearance);
        let mut shrunk = n.clone();
        shrunk.transform(Affine::scale(0.25), false);
        let symbols = d.symbol_boxes();
        assert!(!bounds::draws_geometry(&symbols, &n));
        assert!(bounds::draws_geometry(&symbols, &shrunk));
        let target = bounds::visual_bounds(&symbols, &shrunk).unwrap();
        d.insert(Some(d.layers[0].id), 0, n).unwrap();

        let mut s = Session::new();
        s.add_document(d, None);
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.setBounds", json!({"width": target.width(), "height": target.height(), "reference": 0, "strokes": false}));
        let v = s.transform_bounds(&[id]).unwrap();
        assert!((v.width() - target.width()).abs() < 0.05 && (v.height() - target.height()).abs() < 0.05, "{v:?}, target {target:?}");
    });
}

#[test]
fn set_bounds_gives_a_closed_path_with_beveled_or_mitered_corners_the_size_out_of_proportion() {
    // The bevel at the triangle's tip, the miter the limit bevels there and the miter spikes it
    // keeps reach past the path by margins that follow the slanted segments' directions, which a
    // scale out of proportion changes. The miter spikes of a stroke whose dashes have round or
    // projecting caps reach past the path too.
    let mut wrong = vec![];
    for (join, limit, cap, dash) in [
        ("bevel", 10.0, "round", Value::Null),
        ("miter", 2.0, "round", Value::Null),
        ("miter", 10.0, "round", Value::Null),
        ("miter", 10.0, "round", json!([6, 3])),
        ("miter", 10.0, "projecting", json!([6, 3])),
    ] {
        let mut s = session();
        let anchors = json!([{"x": 100, "y": 150}, {"x": 110, "y": 100}, {"x": 120, "y": 150}]);
        let id = NodeId(run(&mut s, "path.create", json!({"anchors": anchors, "closed": true}))["id"].as_u64().unwrap());
        run(&mut s, "stroke.set", json!({"weight": 2, "cap": cap, "join": join, "miterLimit": limit, "dash": dash}));
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.setBounds", json!({"width": 60, "height": 20, "reference": 0, "strokes": false}));
        let v = s.transform_bounds(&[id]).unwrap();
        if (v.width() - 60.0).abs() > 1e-6 || (v.height() - 20.0).abs() > 1e-6 {
            wrong.push(format!("{join} {limit} {cap} {dash}: {v:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn set_bounds_gives_a_group_whose_own_stroke_miters_a_slanted_corner_the_size_out_of_proportion() {
    // The group's own beveled or mitered stroke paints along the unstroked triangle in it, so its
    // margins at the tip follow the slanted segments' directions too.
    let mut wrong = vec![];
    for (join, limit) in [("bevel", 10.0), ("miter", 2.0), ("miter", 10.0)] {
        let mut s = session();
        let anchors = json!([{"x": 100, "y": 150}, {"x": 110, "y": 100}, {"x": 120, "y": 150}]);
        let path = NodeId(run(&mut s, "path.create", json!({"anchors": anchors, "closed": true}))["id"].as_u64().unwrap());
        let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "appearance.addStroke", json!({"ids": [group.0]}));
        run(&mut s, "stroke.set", json!({"weight": 2, "join": join, "miterLimit": limit}));
        run(&mut s, "select.set", json!({"ids": [path.0]}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let doc = &s.doc().unwrap().doc;
        let painted = |id: NodeId| doc.node(id).unwrap().appearance.painted_strokes().count();
        assert_eq!((painted(path), painted(group)), (0, 1), "only the group has a stroke");
        preview(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [group.0]}));
        run(&mut s, "object.setBounds", json!({"width": 60, "height": 20, "reference": 0, "strokes": false}));
        let v = s.transform_bounds(&[group]).unwrap();
        if (v.width() - 60.0).abs() > 1e-6 || (v.height() - 20.0).abs() > 1e-6 {
            wrong.push(format!("{join} {limit}: {v:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn set_bounds_gives_a_stroked_group_with_a_hidden_subgroup_the_requested_width() {
    // The outer group's stroke paints only along the visible rectangle. Its hidden subgroup
    // stays out of the bounds while the square corners keep the resize in the span solver.
    let mut s = session();
    let shown = rect(&mut s, 100.0, 50.0, 0.0);
    rect(&mut s, 200.0, 50.0, 0.0);
    let hidden = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [shown.0, hidden.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [group.0]}));
    run(&mut s, "paint.setStroke", json!({"ids": [group.0], "item": 0, "color": "#000000"}));
    run(&mut s, "stroke.set", json!({"weight": 10, "join": "miter"}));
    run(&mut s, "object.hide", json!({"ids": [hidden.0]}));
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let before = s.transform_bounds(&[group]).unwrap();
    assert!(close(before, Rect::new(95.0, 95.0, 155.0, 155.0)), "{before:?}");
    run(&mut s, "object.setBounds", json!({"width": 300, "reference": 0, "strokes": false}));
    let after = s.transform_bounds(&[group]).unwrap();
    assert!((after.width() - 300.0).abs() < 1e-6, "{after:?}");
    let visible = geometric(&s, shown);
    assert!((visible.width() - 290.0).abs() < 1e-6, "{visible:?}");
    assert!(!s.doc().unwrap().doc.node(hidden).unwrap().visible);
}

#[test]
fn set_bounds_gives_a_symbol_instance_of_a_diagonal_butt_line_the_size_out_of_proportion() {
    let mut s = session();
    butt_line(&mut s, (100.0, 100.0), (130.0, 140.0));
    let id = NodeId(run(&mut s, "symbol.new", json!({"name": "Line"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.setBounds", json!({"width": 20, "height": 100, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[id]).unwrap();
    assert!((v.width() - 20.0).abs() < 1e-6 && (v.height() - 100.0).abs() < 1e-6, "{v:?}");
}

#[test]
fn align_places_a_vertical_butt_line_by_its_end_points() {
    // With Use Preview Bounds on, a butt line's ends line up with the top of a rectangle without
    // a stroke.
    let mut s = session();
    rect(&mut s, 20.0, 50.0, 0.0);
    let id = butt_line(&mut s, (200.0, 160.0), (200.0, 190.0));
    run(&mut s, "select.all", json!({}));
    run(&mut s, "object.align", json!({"vertical": "top"}));
    assert!(close(geometric(&s, id), Rect::new(200.0, 100.0, 200.0, 130.0)), "{:?}", geometric(&s, id));
}

/// The rectangles of [`thin_and_thick`] in a group, the thick one in a group of its own inside it
/// when `nested`, selected with an unstroked rectangle from x 100 to 110 when `plain`. Returns the
/// selected objects.
fn grouped(nested: bool, plain: bool) -> (Session, Vec<NodeId>) {
    let (mut s, [thin, thick]) = thin_and_thick();
    let mut members = vec![thin.0, thick.0];
    if nested {
        run(&mut s, "select.set", json!({"ids": [thick.0]}));
        members[1] = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    }
    run(&mut s, "select.set", json!({"ids": members}));
    let mut ids = vec![NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap())];
    if plain {
        ids.push(rect(&mut s, 100.0, 10.0, 0.0));
    }
    run(&mut s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    (s, ids)
}

#[test]
fn set_bounds_measures_the_members_of_groups_one_by_one() {
    // With the unstroked rectangle, the visual box runs from (-2, 95) to (110, 155). Set to 224 wide
    // from its left edge, it is 224 wide and its left edge stays at -2, with strokes kept or
    // scaling, and with the thick rectangle in a group of its own. The group alone, (-2, 95) to
    // (15, 155), set to 37 wide is 37 wide.
    let mut wrong = vec![];
    for (nested, plain, width, strokes) in
        [(false, true, 224.0, false), (false, true, 224.0, true), (true, true, 224.0, false), (false, false, 37.0, false)]
    {
        let (mut s, ids) = grouped(nested, plain);
        run(&mut s, "object.setBounds", json!({"width": width, "reference": 0, "strokes": strokes}));
        let v = s.transform_bounds(&ids).unwrap();
        if !close(v, Rect::new(-2.0, 95.0, width - 2.0, 155.0)) {
            wrong.push(format!("nested {nested}, plain {plain}, strokes {strokes}: {v:?}"));
        }
    }
    // The group with a 20 pt miter-joined stroke of its own, which paints 10 pt past each member's
    // corners, not the 100 pt its miter limit of 10 could reach: the visual box runs from (-10, 90)
    // to (110, 160). Set to 224 wide from its left edge, it is 224 wide and its left edge stays at
    // -10, with strokes kept or scaling.
    for strokes in [false, true] {
        let (mut s, _) = thin_and_thick();
        let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "appearance.addStroke", json!({"ids": [group.0]}));
        run(&mut s, "stroke.set", json!({"weight": 20}));
        let ids = [group, rect(&mut s, 100.0, 10.0, 0.0)];
        run(&mut s, "select.set", json!({"ids": [ids[0].0, ids[1].0]}));
        assert!(close(s.transform_bounds(&ids).unwrap(), Rect::new(-10.0, 90.0, 110.0, 160.0)), "{:?}", s.transform_bounds(&ids));
        run(&mut s, "object.setBounds", json!({"width": 224, "reference": 0, "strokes": strokes}));
        let v = s.transform_bounds(&ids).unwrap();
        if !close(v, Rect::new(-10.0, 90.0, 214.0, 160.0)) {
            wrong.push(format!("the group with a stroke, strokes {strokes}: {v:?}"));
        }
    }
    // A group of a rectangle from x 0 to 100 with a 2 pt stroke and one from x 40 to 60 with a 10 pt
    // stroke: its visual box, (-1, 95) to (101, 155), set to 11 wide is 11 wide.
    let mut s = session();
    let ids = [rect(&mut s, 0.0, 100.0, 2.0), rect(&mut s, 40.0, 20.0, 10.0)];
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [ids[0].0, ids[1].0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "object.setBounds", json!({"width": 11, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[group]).unwrap();
    if !close(v, Rect::new(-1.0, 95.0, 10.0, 155.0)) {
        wrong.push(format!("the 0 to 100 and 40 to 60 group: {v:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn set_bounds_measures_clip_groups_and_groups_with_effects_as_one_object() {
    // A clip group is measured by its clipping path, a rectangle from x 0 to 10, though its content
    // with a 10 pt stroke reaches past it: with the unstroked rectangle from x 100 to 110, set to
    // 224 wide from the left edge, the visual box runs from x 0 to 224.
    let mut s = session();
    let content = rect(&mut s, 3.0, 17.0, 10.0);
    let path = rect(&mut s, 0.0, 10.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [content.0, path.0]}));
    let clip = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
    let plain = rect(&mut s, 100.0, 10.0, 0.0);
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [clip.0, plain.0]}));
    run(&mut s, "object.setBounds", json!({"width": 224, "reference": 0, "strokes": false}));
    let v = s.transform_bounds(&[clip, plain]).unwrap();
    assert!(close(v, Rect::new(0.0, 100.0, 224.0, 150.0)), "the clip group: {v:?}");
    // A group with a drop shadow of its own is measured as one object, as before, and its box takes
    // in the shadow (7 pt right and down, 5 pt Blur): each size tried is measured as drawn, so the
    // visual box is 224 wide and reaches 12 pt below the group.
    for expand in [false, true] {
        let (mut s, ids) = grouped(false, true);
        if expand {
            let group = s.doc().unwrap().doc.node(ids[0]).unwrap();
            let children: Vec<_> = group.children().unwrap().iter().map(|child| child.id.0).collect();
            run(&mut s, "select.set", json!({"ids": children}));
            run(&mut s, "object.expandShape", json!({}));
        }
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [ids[0].0]}));
        run(&mut s, "select.set", json!({"ids": [ids[0].0, ids[1].0]}));
        run(&mut s, "object.setBounds", json!({"width": 224, "reference": 0, "strokes": false}));
        let v = s.transform_bounds(&ids).unwrap();
        assert!(close(v, Rect::new(-2.0, 95.0, 222.0, 167.0)), "the group with a shadow, expanded paths {expand}: {v:?}");
    }
}

#[test]
fn the_bounding_box_handles_sit_on_the_preview_bounds() {
    // Drag from the visual right edge (10 pt outside the path) 100 pt to the right.
    let drag = |on: bool| {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 20.0);
        preview(&mut s, on);
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        for (k, x) in [(PointerKind::Down, 210.0), (PointerKind::Drag, 310.0), (PointerKind::Up, 310.0)] {
            s.pointer(&PointerEvent::new(k, x, 125.0), v).unwrap();
        }
        geometric(&s, id)
    };
    assert!(drag(true).width() > 150.0, "a scale from the visual edge");
    assert_eq!(drag(false).width(), 100.0, "off, the point is no handle");
}

#[test]
fn the_bounding_box_handles_sit_on_the_offset_shape() {
    // Drag from the right edge of the offset shape (10 pt outside the square) 100 pt to the right.
    let drag = |on: bool| {
        let mut s = session();
        let id = offset_square(&mut s, 100.0);
        preview(&mut s, on);
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        for (k, x) in [(PointerKind::Down, 210.0), (PointerKind::Drag, 310.0), (PointerKind::Up, 310.0)] {
            s.pointer(&PointerEvent::new(k, x, 150.0), v).unwrap();
        }
        geometric(&s, id)
    };
    assert!(drag(true).width() > 150.0, "a scale from the edge of the offset shape");
    assert_eq!(drag(false).width(), 100.0, "off, the point is no handle");
}

/// The box `id` is drawn in (strokes and geometry effects included) and its geometric box after a
/// Selection tool drag from `from` to `to` with `mods`, with Smart Guides off.
fn drag_box(s: &mut Session, id: NodeId, from: (f64, f64), to: (f64, f64), mods: Mods) -> (Rect, Rect) {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    for (k, (x, y)) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent { mods, ..PointerEvent::new(k, x, y) }, v).unwrap();
    }
    let drawn = vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[id], true).unwrap();
    (drawn, geometric(s, id))
}

/// Drags of `make`'s object with Use Preview Bounds on, and Scale Strokes & Effects off and on: from
/// the handle at the first point to the second point, with the modifiers, giving the visual box.
type HandleDrags = [((f64, f64), (f64, f64), Mods, Rect); 4];

fn assert_handle_drags(make: fn(&mut Session) -> NodeId, drags: HandleDrags) {
    for strokes in [false, true] {
        for (from, to, mods, want) in drags {
            let mut s = session();
            let id = make(&mut s);
            preview(&mut s, true);
            s.prefs.scale_strokes = strokes;
            let (v, _) = drag_box(&mut s, id, from, to, mods);
            assert!(near(v, want, 1e-6), "strokes {strokes}, {from:?} to {to:?}, {mods:?}: {v:?}");
        }
    }
}

const SHIFT: Mods = Mods { shift: true, alt: false, cmd: false, ctrl: false, space: false };
const ALT: Mods = Mods { shift: false, alt: true, cmd: false, ctrl: false, space: false };

#[test]
fn a_handle_drag_keeps_the_opposite_visual_edge_of_a_stroked_path() {
    // A 100 x 50 rectangle at (100, 100) with a 20 pt stroke, drawn from (90, 90) to (210, 160): the
    // opposite edge of the visual box stays and the dragged edge goes to the pointer, with Shift in
    // proportion, with Alt about the center.
    let make = |s: &mut Session| rect(s, 100.0, 100.0, 20.0);
    let projected_scale = 344.0 / 193.0;
    assert_handle_drags(
        make,
        [
            ((210.0, 125.0), (310.0, 125.0), Mods::default(), Rect::new(90.0, 90.0, 310.0, 160.0)),
            ((210.0, 160.0), (260.0, 200.0), Mods::default(), Rect::new(90.0, 90.0, 260.0, 200.0)),
            ((210.0, 160.0), (330.0, 170.0), SHIFT, Rect::new(90.0, 90.0, 90.0 + 120.0 * projected_scale, 90.0 + 70.0 * projected_scale)),
            ((210.0, 125.0), (260.0, 125.0), ALT, Rect::new(40.0, 90.0, 260.0, 160.0)),
        ],
    );
    // Off, the handles sit on the path, and the path scales from its own opposite edge.
    for strokes in [false, true] {
        let mut s = session();
        let id = make(&mut s);
        s.prefs.scale_strokes = strokes;
        let (_, g) = drag_box(&mut s, id, (200.0, 125.0), (300.0, 125.0), Mods::default());
        assert_eq!(g, Rect::new(100.0, 100.0, 300.0, 150.0), "strokes {strokes}");
        let (_, g) = drag_box(&mut s, id, (300.0, 150.0), (350.0, 200.0), Mods::default());
        assert_eq!(g, Rect::new(100.0, 100.0, 350.0, 200.0), "strokes {strokes}");
    }
}

#[test]
fn a_handle_drag_with_scaled_strokes_lands_the_paths_edge_on_a_smart_guide() {
    // A 100 x 50 rectangle at (100, 100) with a 20 pt stroke. At a visual width of 311.25 its path
    // gets 2.8125 times its width and 0.8 of its height, so the stroke is 1.5 times as wide and the
    // path ends 15 pt inside the visual edge, on the left edge of the other rectangle. In a symbol
    // the stroke keeps its weight, and the path ends 10 pt inside.
    for (symbol, lefts, to) in [
        (false, vec![386.25], 400.0),
        // Two edges about as near: the path lands on one of them.
        (false, vec![385.26, 387.25], 401.25),
        (true, vec![386.25], 395.0),
    ] {
        let mut s = session();
        let mut id = rect(&mut s, 100.0, 100.0, 20.0);
        if symbol {
            id = NodeId(run(&mut s, "symbol.new", json!({"name": "Frame"}))["id"].as_u64().unwrap());
        }
        for x in &lefts {
            rect(&mut s, *x, 50.0, 0.0);
        }
        preview(&mut s, true);
        s.prefs.scale_strokes = true;
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let v = ViewInfo { smart_guides: true, ..ViewInfo::default() };
        s.select_tool("selection", v).unwrap();
        for (k, x) in [(PointerKind::Down, 210.0), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(k, x, 125.0), v).unwrap();
        }
        let g = vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[id], false).unwrap();
        assert!(lefts.iter().any(|x| (g.x1 - x).abs() < 1e-6), "symbol {symbol}, {lefts:?}: {g:?}");
    }
}

#[test]
fn transform_again_repeats_the_transform_of_a_handle_drag_with_preview_bounds() {
    // The drag takes the visual right edge of the stroked rectangle from 210 to 310, so the path,
    // with its stroke kept, goes from 100..200 to 100..300: x becomes 2x - 100.
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 20.0);
    preview(&mut s, true);
    s.prefs.scale_strokes = false;
    let (_, g) = drag_box(&mut s, id, (210.0, 125.0), (310.0, 125.0), Mods::default());
    assert!(near(g, Rect::new(100.0, 100.0, 300.0, 150.0), 1e-6), "{g:?}");
    run(&mut s, "object.transformAgain", json!({}));
    assert!(near(geometric(&s, id), Rect::new(100.0, 100.0, 500.0, 150.0), 1e-6), "{:?}", geometric(&s, id));
}

#[test]
fn a_handle_drag_with_preview_bounds_scales_a_compound_paths_member_alone() {
    // A ring: a 100 pt square at (100, 100) with a 20 pt square hole at (140, 140), the hole selected
    // alone in the isolated compound path.
    let mut s = session();
    let square = |s: &mut Session, at: f64, size: f64| {
        NodeId(run(s, "shape.rectangle", json!({"x": at, "y": at, "width": size, "height": size}))["id"].as_u64().unwrap())
    };
    let (outer, hole) = (square(&mut s, 100.0, 100.0), square(&mut s, 140.0, 20.0));
    run(&mut s, "select.set", json!({"ids": [outer.0, hole.0]}));
    let c = run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "object.isolate", json!({"id": c}));
    run(&mut s, "select.set", json!({"ids": [hole.0]}));
    preview(&mut s, true);
    let (b, around) = (s.transform_bounds(&[hole]).unwrap(), s.transform_bounds(&[outer]));
    let (v, _) = drag_box(&mut s, hole, (b.x1, b.center().y), (b.x1 + 10.0, b.center().y), Mods::default());
    assert_eq!(s.transform_bounds(&[outer]), around, "the square around the hole stays");
    assert!(near(v, Rect::new(b.x0, b.y0, b.x1 + 10.0, b.y1), 1e-6), "the hole: {v:?} from {b:?}");
}

#[test]
fn a_handle_drag_with_preview_bounds_leaves_the_art_some_width() {
    // Dragging the visual right edge of the rectangle with a kept 20 pt stroke (drawn from 90 to 210)
    // to 95 asks for less width than the stroke adds: the path keeps 1e-4 of its width.
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 20.0);
    preview(&mut s, true);
    s.prefs.scale_strokes = false;
    let (_, g) = drag_box(&mut s, id, (210.0, 125.0), (95.0, 125.0), Mods::default());
    assert!((g.width() - 0.01).abs() < 1e-9, "{g:?}");
}

#[test]
fn a_handle_drag_keeps_the_opposite_edge_of_the_offset_shape() {
    // A 100 pt square at (100, 100) with Offset Path 10, drawn from (90, 90) to (210, 210).
    let make = |s: &mut Session| offset_square(s, 100.0);
    assert_handle_drags(
        make,
        [
            ((210.0, 150.0), (310.0, 150.0), Mods::default(), Rect::new(90.0, 90.0, 310.0, 210.0)),
            ((210.0, 210.0), (260.0, 250.0), Mods::default(), Rect::new(90.0, 90.0, 260.0, 250.0)),
            ((210.0, 210.0), (330.0, 220.0), SHIFT, Rect::new(90.0, 90.0, 275.0, 275.0)),
            ((210.0, 150.0), (260.0, 150.0), ALT, Rect::new(40.0, 90.0, 260.0, 210.0)),
        ],
    );
    // Off, the handles sit on the square, and the square scales from its own opposite edge.
    for strokes in [false, true] {
        let mut s = session();
        let id = make(&mut s);
        s.prefs.scale_strokes = strokes;
        let (_, g) = drag_box(&mut s, id, (200.0, 150.0), (300.0, 150.0), Mods::default());
        assert_eq!(g, Rect::new(100.0, 100.0, 300.0, 200.0), "strokes {strokes}");
        let (_, g) = drag_box(&mut s, id, (300.0, 200.0), (350.0, 250.0), Mods::default());
        assert_eq!(g, Rect::new(100.0, 100.0, 350.0, 250.0), "strokes {strokes}");
    }
}

#[test]
fn exact_page_queries_measure_mirror_copies_by_their_outlines() {
    let mut d = Document::new(400.0, 400.0);
    let vertices = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&vertices, true));
    let triangle = Arc::new(Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 22.5, center: Point::ZERO };
    let repeat = vectorcraft_doc::RepeatSpec { kind, source: vec![triangle] };
    let id = d.alloc_id();
    let node = Node::new(id, NodeKind::Repeat(repeat));
    d.symbols.push(Symbol { dynamic: false, name: "Mirror".into(), art: Arc::new(node.clone()) });
    d.insert(Some(d.layers[0].id), 0, node).unwrap();
    let instance = d.alloc_id();
    let placed = Node::new(instance, NodeKind::SymbolInstance { symbol: "Mirror".into(), xf: Affine::translate((150.0, 0.0)) });
    d.insert(Some(d.layers[0].id), 1, placed).unwrap();

    for id in [id, instance] {
        let quick = d.bounds_of(&[id], false).unwrap();
        for preview in [false, true] {
            let how = vectorcraft_render::effects::preview::Measure { preview, glyphs: false };
            let measured = vectorcraft_render::effects::preview::checked_bounds_of_with(&d, &[id], how).unwrap().unwrap();
            assert!((measured.width() - 100.0).abs() < 1e-9, "{measured:?}");
            assert!(quick.width() > measured.width(), "{quick:?} vs {measured:?}");
        }
    }
}

#[test]
fn checked_preview_refuses_bounds_after_skipping_instance_effects() {
    use vectorcraft_render::effects::preview::{Measure, checked_bounds_of_with, checked_oriented_bounds_with, page_bounds_readout_with};

    let mut d = Document::new(400.0, 400.0);
    let mut art =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true });
    d.symbols.push(Symbol { dynamic: false, name: "Offset square".into(), art: Arc::new(art) });
    let instances = (0..=4096)
        .map(|i| {
            let x = if i == 4096 { 100.0 } else { 0.0 };
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Offset square".into(), xf: Affine::translate((x, 0.0)) }))
        })
        .collect();
    let id = d.alloc_id();
    let mut group = Node::group(id, instances);
    group.bbox_angle = 15.0;
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    let drawn = Measure { preview: true, glyphs: false };
    assert!(checked_bounds_of_with(&d, &[id], drawn).is_err());
    assert!(checked_oriented_bounds_with(&d, &[id], drawn).is_err());
    assert!(page_bounds_readout_with(&d, &[id], drawn).unwrap().approximate);
    assert!(checked_bounds_of_with(&d, &[id], Measure { preview: false, ..drawn }).unwrap().is_some());

    d.node_mut(id).unwrap().children_mut().unwrap().pop();
    let exact = page_bounds_readout_with(&d, &[id], drawn).unwrap();
    assert!(!exact.approximate);
    assert!(exact.rect.width() > 10.0, "{exact:?}");
}

#[test]
fn page_sizing_uses_the_same_nested_outline_for_spans_and_margins() {
    let mut d = Document::new(400.0, 400.0);
    let points = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
    let art = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Triangle".into(), art: Arc::new(art) });
    let shear = Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: shear });
    d.symbols.push(Symbol { dynamic: false, name: "Wrapper".into(), art: Arc::new(inner) });
    let id = d.alloc_id();
    let node = Node::new(id, NodeKind::SymbolInstance { symbol: "Wrapper".into(), xf: shear.inverse() });
    d.insert(Some(d.layers[0].id), 0, node).unwrap();

    let mut s = Session::new();
    s.add_document(d, None);
    preview(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let before = s.selection_page_bounds().unwrap();
    assert!((before.width() - 100.0).abs() < 1e-6, "{before:?}");
    let requested = before.width() * 2.0;
    run(&mut s, "object.setBounds", json!({"basis": "page", "width": requested, "strokes": false, "reference": 0}));
    let after = s.selection_page_bounds().unwrap();
    assert!((after.width() - requested).abs() < 1e-6, "{after:?}");
    assert!((after.height() - before.height()).abs() < 1e-6 && after.origin().distance(before.origin()) < 1e-6);
}

#[test]
fn distort_requires_a_source_box_when_implicit_measurement_exhausts_its_budget() {
    let (d, id) = expensive_symbol_group();
    let mut s = Session::new();
    s.add_document(d, None);
    let frame = vectorcraft_doc::OrientedBox { angle: 15.0, rect: Rect::new(-100.0, -100.0, 100.0, 100.0) };
    let corners = frame.corners().map(|p| [p.x, p.y]);
    let mut params = json!({"angle": frame.angle, "corners": corners, "ids": [id.0]});
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("object.distort", &params).unwrap_err();
    assert!(err.to_string().contains("Provide from"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);

    params["from"] = json!([frame.rect.x0, frame.rect.y0, frame.rect.x1, frame.rect.y1]);
    run(&mut s, "object.distort", params);
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn mixed_page_sizing_compares_snapped_candidates_with_only_selected_art() {
    for (basis, width, expect) in [(None, 11.2, 11.0), (Some("box"), 11.2, 11.0), (Some("page"), 11.2, 11.0), (Some("page"), 11.8, 12.0)] {
        let mut s = session();
        let box_id = rect(&mut s, 100.0, 10.0, 0.0);
        run(&mut s, "object.setPixelAligned", json!({"id": box_id.0}));
        let line = run(&mut s, "path.create", json!({"d": "M105 110 L180 180"}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [box_id.0]}));
        run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
        let mut params = json!({"reference": 0, "x": 99.4, "width": width});
        if let Some(basis) = basis {
            params["basis"] = json!(basis);
        }
        let result = run(&mut s, "object.setBounds", params);
        if basis == Some("page") {
            assert!(result["warning"].is_string(), "{result}");
        }
        let bounds = s.selection_page_bounds().unwrap();
        assert!((bounds.width() - expect).abs() < 1e-9 && (bounds.x0 - 99.0).abs() < 1e-9, "{basis:?}: {bounds:?}");
        assert!((geometric(&s, NodeId(line)).x1 - 180.0).abs() < 1e-9);
    }
}

#[test]
fn box_sizing_compares_snapped_copies_in_their_placed_axes() {
    let mut s = session();
    let original = NodeId(run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 10, "height": 8}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.setPixelAligned", json!({"id": original.0}));
    let path = run(&mut s, "path.create", json!({"d": "M105.2 105.2 H205.2 V205.2"}))["id"].as_u64().unwrap();
    run(&mut s, "object.objectsOnPath.attach", json!({"path": path, "ids": [original.0]}));
    run(&mut s, "select.set", json!({"ids": [original.0]}));
    let before = geometric(&s, original);

    // The first fit snaps to 11 pt along the path tangent. The 12 pt retry is
    // nearer the request, although its page width is the same after the turn.
    run(&mut s, "object.setBounds", json!({"reference": 0, "x": 100.6, "width": 11.8, "copy": true}));
    let copy = s.selection_page_bounds().unwrap();
    assert!((copy.height() - 12.0).abs() < 1e-9 && (copy.width() - before.height()).abs() < 1e-9, "{copy:?}");
    assert!(copy.center().distance(Point::new(205.2, 205.2)) <= 1.0, "{copy:?}");
    assert_eq!(geometric(&s, original), before);
}

#[test]
fn page_sizing_compares_snapped_copies_at_their_own_path_stops() {
    let mut s = session();
    let original = NodeId(run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 10, "height": 10}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.setPixelAligned", json!({"id": original.0}));
    let path = run(&mut s, "path.create", json!({"d": "M105.2 105.2 H205.2 V205.2"}))["id"].as_u64().unwrap();
    run(&mut s, "object.objectsOnPath.attach", json!({"path": path, "ids": [original.0]}));
    run(&mut s, "select.set", json!({"ids": [original.0]}));
    let before = geometric(&s, original);

    // The first proportional fit snaps to 11 by 12 before placement. The duplicate turns at
    // the far stop, so the 12 pt side becomes its width and the rounded fit is closer.
    let params = json!({"basis": "page", "reference": 0, "x": 100, "y": 100.4, "width": 11.2, "proportional": true, "copy": true});
    run(&mut s, "object.setBounds", params);
    let copy = s.selection_page_bounds().unwrap();
    assert!((copy.width() - 11.0).abs() < 1e-9, "{copy:?}");
    assert!(copy.center().distance(Point::new(205.2, 205.2)) <= 1.0, "{copy:?}");
    assert_eq!(geometric(&s, original), before);
}

#[test]
fn page_sizing_compares_snapped_candidates_after_connectors_return_to_their_ports() {
    for (mixed, copy) in [(true, false), (false, false), (false, true)] {
        let mut s = session();
        let port = rect(&mut s, 90.0, 10.0, 0.0);
        let aligned = rect(&mut s, 101.0, 9.0, 0.0);
        run(&mut s, "object.setPixelAligned", json!({"id": aligned.0}));
        let wire = run(&mut s, "connector.create", json!({"start": {"object": port.0, "port": "right"}, "end": [105, 125]}))["id"].as_u64().unwrap();
        let line = mixed.then(|| run(&mut s, "path.create", json!({"d": "M105 110 L180 180"}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [aligned.0, wire]}));
        if let Some(line) = line {
            run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
        }
        // The first fit snaps the right edge to 112. The port holds the left edge at 100,
        // so retrying for 11 gives a width closer to 11.2.
        run(&mut s, "object.setBounds", json!({"basis": "page", "reference": 0, "x": 100.4, "width": 11.2, "copy": copy}));
        let bounds = s.selection_page_bounds().unwrap();
        // A copy releases the port, so the first fit is already within half a point.
        let (left, width) = if copy { (100.4, 11.6) } else { (100.0, 11.0) };
        assert!((bounds.x0 - left).abs() < 1e-9 && (bounds.width() - width).abs() < 1e-9, "mixed={mixed}, copy={copy}: {bounds:?}");
        assert!((geometric(&s, NodeId(wire)).x0 - geometric(&s, port).x1).abs() < 1e-9);
    }
}

#[test]
fn page_sizing_compares_snapped_candidates_after_linked_dimensions_rebuild() {
    for mixed in [false, true] {
        let mut s = session();
        let source = run(&mut s, "path.create", json!({"d": "M100 120 H105"}))["id"].as_u64().unwrap();
        let dim = run(
            &mut s,
            "dimension.create",
            json!({
                "source": {"kind": "extent", "node": source},
                "offset": 0,
                "options": {"fontSize": 1, "hideUnits": true, "arrowStyle": "none", "hideExtensions": true}
            }),
        )["id"]
            .as_u64()
            .unwrap();
        let aligned = rect(&mut s, 101.0, 9.0, 0.0);
        run(&mut s, "object.setPixelAligned", json!({"id": aligned.0}));
        let line = mixed.then(|| run(&mut s, "path.create", json!({"d": "M105 110 L180 180"}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [aligned.0, dim]}));
        if let Some(line) = line {
            run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
        }
        // The first fit puts the right edge at 112. The rebuilt dimension holds the
        // left edge at 100, so the retry's right edge at 111 is closer to 11.2 pt wide.
        run(&mut s, "object.setBounds", json!({"basis": "page", "reference": 0, "x": 100.4, "width": 11.2}));
        let bounds = s.selection_page_bounds().unwrap();
        assert!((bounds.x0 - 100.0).abs() < 1e-9 && (bounds.width() - 11.0).abs() < 1e-9, "mixed={mixed}: {bounds:?}");
    }
}

#[test]
fn transform_review_preview_floor_preserves_the_free_dimension() {
    for (short, long) in [("width", "height"), ("height", "width")] {
        for (target, clamp, rectangle) in [(0.1, true, false), (0.1, false, false), (10.0, true, false), (0.1, true, true)] {
            let mut s = session();
            let end = if short == "width" { (100.0, 200.0) } else { (200.0, 100.0) };
            let id = if rectangle {
                preview(&mut s, true);
                NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap())
            } else {
                butt_line(&mut s, (100.0, 100.0), end)
            };
            run(&mut s, "stroke.set", json!({"weight": 100, "cap": "round"}));
            let before = s.transform_bounds(&[id]).unwrap();
            s.begin_interaction("Set Bounds").unwrap();
            s.preview("object.setBounds", &json!({short: target, long: 200, "basis": "page", "strokes": true, "clampPreview": clamp})).unwrap();
            let after = s.transform_bounds(&[id]).unwrap();
            let (small, large) = if short == "width" { (after.width(), after.height()) } else { (after.height(), after.width()) };
            assert!((large - 200.0).abs() < 1e-6, "{after:?}");
            if target < 1.0 && clamp {
                assert!(small > target, "{after:?}");
            } else {
                assert!((small - target).abs() < 1e-6, "{after:?}");
            }
            assert!(after.center().distance(before.center()) < 1e-6);
        }
    }
}

#[test]
fn transform_review_nonfinite_bounds_transform_leaves_pattern_untouched() {
    let mut s = session();
    let tile = rect(&mut s, 0.0, 4.0, 0.0);
    run(&mut s, "select.set", json!({"ids": [tile.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let id = rect(&mut s, 100.0, 10.0, 0.0);
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [id.0]}));
    preview(&mut s, false);
    let placement = |s: &Session| {
        let n = s.doc().unwrap().doc.node(id).unwrap();
        n.appearance
            .items
            .iter()
            .find_map(|item| match item.paint() {
                Paint::Pattern { xf, .. } => Some(*xf),
                _ => None,
            })
            .unwrap()
    };
    let before = placement(&s);
    let before_geometry = geometric(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    for basis in ["box", "page"] {
        let p = json!({"basis": basis, "width": 100, "origin": [1e308, 0], "objects": false, "patterns": true});
        let err = s.execute("object.setBounds", &p).unwrap_err().to_string();
        assert!(err.contains("nonfinite transform"), "{err}");
        assert_eq!(placement(&s), before);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    }
    run(&mut s, "object.setBounds", json!({"basis": "page", "width": 100, "origin": [105, 125], "objects": false, "patterns": true}));
    assert_ne!(placement(&s), before);
    assert!(placement(&s).is_finite());
    assert_eq!(geometric(&s, id), before_geometry);
}

#[test]
fn transform_review_mirrored_pixel_retry_keeps_the_reflection() {
    for (basis, width, expected) in [("page", -11.2, 11.0), ("page", -11.8, 12.0), ("box", -11.2, 12.0)] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 10.0, 0.0);
        run(&mut s, "object.setPixelAligned", json!({"id": id.0}));
        let anchor = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Path { path, .. } => path.subpaths[0].anchors[0].p.x,
            _ => panic!("expected a path"),
        };
        let first = anchor(&s);
        run(&mut s, "object.setBounds", json!({"basis": basis, "width": width, "origin": [105.5, 125]}));
        let after = geometric(&s, id);
        assert!((after.width() - expected).abs() < 1e-9, "{basis} {width}: {after:?}");
        assert!(anchor(&s) > first, "the left anchor moved to the right");
    }
}

#[test]
fn transform_review_mirrored_pixel_retry_keeps_opposite_sign_sizes_independent() {
    for (short, long) in [("width", "height"), ("height", "width")] {
        for interaction in [false, true] {
            let mut s = session();
            let shape = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, short: 10, long: 100}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "object.setPixelAligned", json!({"id": shape["id"]}));

            // The short side first snaps to 12 pt. Its 11 pt retry should keep the other side at 114 pt.
            let position = if short == "width" { "x" } else { "y" };
            let id = NodeId(shape["id"].as_u64().unwrap());
            let diagonal = |s: &Session| {
                let path = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap();
                let anchors = &path.subpaths[0].anchors;
                anchors[2].p - anchors[0].p
            };
            let before = diagonal(&s);
            let params = json!({"basis": "page", "reference": 0, position: 100.2, short: -11.4, long: 114, "proportional": false});
            if interaction {
                s.begin_interaction("Set Bounds").unwrap();
                s.preview("object.setBounds", &params).unwrap();
            } else {
                run(&mut s, "object.setBounds", params);
            }

            let bounds = s.selection_page_bounds().unwrap();
            let (mirrored, other) = if short == "width" { (bounds.width(), bounds.height()) } else { (bounds.height(), bounds.width()) };
            assert!((mirrored - 11.4).abs() <= 0.5 && (other - 114.0).abs() < 1e-9, "{short}, interaction={interaction}: {bounds:?}");
            let after = diagonal(&s);
            let (x, y) = (before.x * after.x, before.y * after.y);
            if short == "width" {
                assert!(x < 0.0 && y > 0.0, "the retry must reflect only x: {before:?} to {after:?}");
            } else {
                assert!(x > 0.0 && y < 0.0, "the retry must reflect only y: {before:?} to {after:?}");
            }
        }
    }
}

#[test]
fn transform_review_mirrored_pixel_retry_uses_the_fitted_visual_size() {
    for axis in ["width", "height"] {
        for proportional in [false, true] {
            // At 105.8 the first visual fit is already closer. At 79.85 the first
            // visual fit misses, and the rounded trial is the closer one.
            for (use_preview, magnitude, origin) in [(true, 11.4, 105.8), (true, 11.17, 79.85), (false, 11.4, 105.8)] {
                let mut s = session();
                let shape = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10}));
                run(&mut s, "stroke.set", json!({"weight": 0.5}));
                run(&mut s, "object.setPixelAligned", json!({"id": shape["id"]}));
                preview(&mut s, use_preview);

                let params = json!({
                    "basis": "page", axis: -magnitude, "origin": [origin, origin], "strokes": false, "proportional": proportional
                });
                run(&mut s, "object.setBounds", params);

                // The fixed stroke adds a point to the reflected visual target.
                let target = if use_preview { magnitude + 1.0 } else { magnitude };
                let bounds = s.selection_page_bounds().unwrap();
                let side = if axis == "width" { bounds.width() } else { bounds.height() };
                assert!((side - target).abs() <= 0.5, "{axis}, preview={use_preview}, proportional={proportional}: {side} vs {target}");
            }
        }
    }
}

#[test]
fn transform_review_mirrored_pixel_preview_uses_the_fitted_visual_size_with_or_without_anchors() {
    for mixed in [false, true] {
        let mut s = session();
        let shape = rect(&mut s, 100.0, 10.0, 0.5);
        run(&mut s, "object.setPixelAligned", json!({"id": shape.0}));
        if mixed {
            let line = run(&mut s, "path.create", json!({"d": "M105 125 L180 180"}))["id"].as_u64().unwrap();
            run(&mut s, "select.set", json!({"ids": [shape.0]}));
            run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
        }
        preview(&mut s, true);
        s.begin_interaction("Set Bounds").unwrap();
        s.preview("object.setBounds", &json!({"basis": "page", "width": -11.4, "x": 100.45, "reference": 0, "strokes": false})).unwrap();
        let bounds = s.selection_page_bounds().unwrap();
        assert!((bounds.width() - 12.4).abs() <= 0.5, "mixed={mixed}: {bounds:?}");
    }
}

#[test]
fn transform_review_page_pixel_retry_rounds_geometry_under_fractional_fixed_strokes() {
    for axis in ["width", "height"] {
        for (mirror, mixed, proportional, interaction) in
            [(true, false, false, false), (true, true, false, true), (true, false, true, true), (false, false, false, true)]
        {
            let mut s = session();
            let id = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 11, "height": 11}))["id"].clone();
            run(&mut s, "stroke.set", json!({"weight": 0.25}));
            run(&mut s, "object.setPixelAligned", json!({"id": id}));
            if mixed {
                let line = run(&mut s, "path.create", json!({"d": "M105.5 105.5 L180 180"}))["id"].clone();
                run(&mut s, "select.set", json!({"ids": [id]}));
                run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
            }
            preview(&mut s, true);
            let request = if mirror { -11.5 } else { 12.0 };
            let params = json!({"basis": "page", axis: request, "strokes": false, "proportional": proportional});
            if interaction {
                s.begin_interaction("Set Bounds").unwrap();
                s.preview("object.setBounds", &params).unwrap();
            } else {
                run(&mut s, "object.setBounds", params);
            }
            let b = s.selection_page_bounds().unwrap();
            let side = if axis == "width" { b.width() } else { b.height() };
            // The first 11.75 pt geometry fit snaps inward. A 12 pt geometry trial
            // leaves a quarter-point visual miss instead of three quarters.
            assert!((side - 12.0).abs() <= 0.5, "{axis}, mirror={mirror}, mixed={mixed}, proportional={proportional}: {side}");
        }
    }
}
