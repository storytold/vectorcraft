//! Outline Stroke (`object.path.outlineStroke`) and the live Outline Stroke effect produce the
//! stroke as the canvas paints it: dashes, arrowheads, width profiles, alignment, every stroke
//! item in order, with the stroke's opacity and blend mode moved to the new fill. Outline Stroke,
//! Expand's Stroke option and Flatten Transparency's Convert All Strokes to Outlines apply the
//! object's geometry effects and each stroke's own to the path before outlining that stroke.

use craft_geom::{PathData, Point, Rect, SubPath};
use serde_json::{Value, json};
use vectorcraft_doc::{AppearanceItem, ArrowAlign, Arrowhead, Node, NodeKind};

use crate::*;

include!("support/outlinestroke.rs");

/// Outline Stroke and Expand report a stroke past the sweep's budget and change nothing: the path
/// keeps its fill and stroke, and no undo step is added.
#[test]
fn a_stroke_too_complex_to_outline_leaves_the_filled_path_and_history_intact() {
    let (mut s, _) = filled_path_with_complex_stroke();
    assert_outlining_fails_without_changes(&mut s);
}

#[test]
fn an_inside_dash_too_complex_to_clip_leaves_both_paths_and_history_intact() {
    let mut s = session();
    let ordinary = line(&mut s, json!({"weight": 4}));
    let complex = line(&mut s, json!({"weight": 60, "cap": "butt", "join": "miter", "align": "inside", "dash": [20, 1_000_000]}));
    // The same alignment clip as an_alignment_clip_past_the_sweep_budget_is_an_error.
    let triangle = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    s.edit("Set the closed path", |d, _| {
        let NodeKind::Path { path, live, .. } = &mut d.node_mut(complex).unwrap().kind else { panic!("expected a path") };
        *path = PathData::single(SubPath::polyline(&triangle.repeat(1024), true));
        *live = None;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [ordinary.0, complex.0]})).unwrap();
    assert_outlining_fails_without_changes(&mut s);
}

fn assert_outlining_fails_without_changes(s: &mut Session) {
    let before = s.doc().unwrap();
    let doc = before.doc.clone();
    let history = (before.history.undo.len(), before.history.redo.len(), before.history.step());
    let selection = before.selection.clone();

    for (command, params) in [("object.path.outlineStroke", json!({})), ("object.expand", json!({"object": false, "fill": false, "stroke": true}))] {
        let error = s.execute(command, &params).expect_err(command);
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX, "{command}");
        let after = s.doc().unwrap();
        assert_eq!(after.doc, doc, "{command}");
        assert_eq!((after.history.undo.len(), after.history.redo.len(), after.history.step()), history, "{command}");
        assert_eq!(after.selection, selection, "{command}");
    }
}

#[test]
fn outline_stroke_reports_an_outline_failure_in_a_live_stroke_effect() {
    for (on_object, end_arrow) in [(false, None), (false, Some(Arrowhead::Triangle)), (true, None)] {
        let (mut s, id) = filled_path_with_complex_stroke();
        s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
        s.edit("Add a live Outline Stroke effect", |d, _| {
            let appearance = &mut d.node_mut(id).unwrap().appearance;
            let stroke = appearance.stroke_mut().unwrap();
            (stroke.end_arrow, stroke.arrow_align) = (end_arrow, ArrowAlign::Extend);
            let effect = vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap();
            if on_object {
                appearance.effects.push(effect);
            } else {
                stroke.effects.push(effect);
            }
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();

        let error = s.execute("object.path.outlineStroke", &json!({})).unwrap_err();

        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX, "on_object={on_object}");
        assert_eq!(s.doc().unwrap().doc, before, "on_object={on_object}");
    }
}

/// A copying Transform after the object's Outline Stroke makes the path become the art the canvas
/// draws; an Outline Stroke that fails on the path is still reported.
#[test]
fn outline_stroke_reports_an_outline_failure_before_a_copying_transform() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.edit("Add Outline Stroke and copying Transform effects", |d, _| {
        let effects = &mut d.node_mut(id).unwrap().appearance.effects;
        effects.push(vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap());
        effects.push(vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": 40, "copies": 1})).unwrap());
        Ok(())
    })
    .unwrap();
    assert!(vectorcraft_render::effects::has_transform_art(s.doc().unwrap().doc.node(id).unwrap()));
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("object.path.outlineStroke", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A Transform that makes no copies before the object's Outline Stroke does not end the check:
/// an Outline Stroke that fails on the path it leaves is still reported.
#[test]
fn outline_stroke_reports_an_outline_failure_after_a_transform_without_copies() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.edit("Add Transform, Outline Stroke and copying Transform effects", |d, _| {
        let effects = &mut d.node_mut(id).unwrap().appearance.effects;
        effects.push(vectorcraft_render::effects::new_effect("distort.transform", &json!({"copies": 0})).unwrap());
        effects.push(vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap());
        effects.push(vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": 40, "copies": 1})).unwrap());
        Ok(())
    })
    .unwrap();
    assert!(vectorcraft_render::effects::has_transform_art(s.doc().unwrap().doc.node(id).unwrap()));
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("object.path.outlineStroke", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn outline_stroke_reports_a_live_outline_failure_before_transforming_art() {
    for on_object in [true, false] {
        let (mut s, id) = filled_path_with_complex_stroke();
        s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
        s.edit("Add Outline Stroke and Transform effects", |d, _| {
            let appearance = &mut d.node_mut(id).unwrap().appearance;
            let effects = if on_object { &mut appearance.effects } else { &mut appearance.stroke_mut().unwrap().effects };
            effects.push(vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap());
            let scale = json!({"strokes": true, "scaleH": 200, "scaleV": 200});
            effects.push(vectorcraft_render::effects::new_effect("distort.transform", &scale).unwrap());
            Ok(())
        })
        .unwrap();

        assert_outlining_fails_without_changes(&mut s);

        let before = s.doc().unwrap().doc.clone();
        let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err();
        assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
        let error = s.execute("object.expand", &json!({"fill": false})).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
        assert_eq!(s.doc().unwrap().doc, before);

        // The same effects can outline a simple shape after the failure.
        s.edit("Simplify the source path", |d, _| {
            let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected a path") };
            *path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
            Ok(())
        })
        .unwrap();
        let outlined = outline(&mut s);
        let mut draws_fill = false;
        outlined.walk(&mut |n| draws_fill |= n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if !f.paint.is_none())));
        assert!(draws_fill);
    }
}

#[test]
fn expand_keeps_redo_when_a_live_shape_expands_before_a_stroke_fails() {
    let (mut s, id) = filled_path_with_complex_stroke();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [rect], "opacity": 60})).unwrap();
    let redone = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [rect, id.0]})).unwrap();
    let history = &mut s.doc_mut().unwrap().history;
    history.limit = history.undo.len();
    let before = s.doc().unwrap();
    assert!(matches!(before.doc.node(NodeId(rect)).unwrap().kind, NodeKind::Path { live: Some(_), .. }));
    let doc = before.doc.clone();
    let selection = before.selection.clone();
    let history = (before.history.undo.len(), before.history.redo.len(), before.history.bytes());
    assert!(history.1 > 0);

    let error = s.execute("object.expand", &json!({"fill": false})).unwrap_err();

    assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    let after = s.doc().unwrap();
    assert_eq!(after.doc, doc);
    assert_eq!(after.selection, selection);
    assert_eq!((after.history.undo.len(), after.history.redo.len(), after.history.bytes()), history);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, redone);
}

/// Flatten Transparency reports an outline failure and keeps the group, history, and selection intact.
#[test]
fn flatten_transparency_leaves_the_group_and_history_intact_when_stroke_outlining_fails() {
    let (mut s, _) = filled_path_with_complex_stroke();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [group], "opacity": 50})).unwrap();
    assert_flatten_reports_outline_failure(&mut s, json!({"ids": [group], "strokesToOutlines": false}));
}

#[test]
fn flatten_transparency_reports_an_outline_failure_at_zero_balance_without_clipping() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();

    assert_flatten_reports_outline_failure(&mut s, json!({"ids": [id.0], "balance": 0, "clipComplexRegions": false}));
}

/// With the default balance, a translucent path with only a stroke still reports an outline
/// failure. The failed command leaves the document, history, and selection intact.
#[test]
fn flatten_transparency_reports_an_outline_failure_for_a_stroke_only_path() {
    let (mut s, id) = filled_path_with_complex_stroke();
    s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    assert_flatten_reports_outline_failure(&mut s, json!({"ids": [id.0], "strokesToOutlines": false}));
}

#[test]
fn flatten_transparency_reports_outline_failure_for_a_zero_opacity_knockout_member() {
    let (mut s, _) = filled_path_with_complex_stroke();
    let inner = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [inner], "opacity": 0, "knockout": "off"})).unwrap();
    let backdrop = s.execute("shape.rectangle", &json!({"x": -5, "y": -5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [backdrop], "color": "#000000"})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [backdrop, inner]})).unwrap();
    let outer = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [outer], "knockout": "on"})).unwrap();

    assert_flatten_reports_outline_failure(&mut s, json!({"ids": [outer]}));
}

/// With every stroke outlined, a group flattens without its member at 0% opacity, whose stroke cannot be
/// outlined. As a knockout group it uses the shape of that member, so it reports the failure.
#[test]
fn flatten_transparency_outlines_the_strokes_of_a_group_without_its_zero_opacity_member() {
    let (mut s, stroke) = filled_path_with_complex_stroke();
    let inner = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [inner], "opacity": 0, "knockout": "off"})).unwrap();
    let backdrop = s.execute("shape.rectangle", &json!({"x": -5, "y": -5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [backdrop], "color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"ids": [backdrop], "opacity": 50})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [backdrop, inner]})).unwrap();
    let outer = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [outer], "knockout": "on"})).unwrap();
    let params = json!({"ids": [outer], "strokesToOutlines": true});
    assert_flatten_reports_outline_failure(&mut s, params.clone());
    s.execute("transparency.set", &json!({"ids": [outer], "knockout": "off"})).unwrap();

    let out = s.execute("object.flattenTransparency", &params).unwrap();

    assert!(out["vector"].as_u64().unwrap() > 0);
    assert!(s.doc().unwrap().doc.node(stroke).is_none(), "the member is not in the flat art");
}

/// Selected alone, a 0% opacity member of a knockout group stays as it is, as it keeps the art below it
/// knocked out. Its stroke, which cannot be outlined, is no failure then.
#[test]
fn flatten_transparency_leaves_a_selected_zero_opacity_knockout_member_as_it_is() {
    let (mut s, _) = filled_path_with_complex_stroke();
    let inner = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [inner], "opacity": 0, "knockout": "off"})).unwrap();
    let backdrop = s.execute("shape.rectangle", &json!({"x": -5, "y": -5, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [backdrop], "color": "#000000"})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [backdrop, inner]})).unwrap();
    let outer = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [outer], "knockout": "on"})).unwrap();

    let doc = s.doc().unwrap().doc.clone();

    let out = s.execute("object.flattenTransparency", &json!({"ids": [inner]})).unwrap();

    assert_eq!([&out["ids"], &out["vector"], &out["rasterized"]], [&json!([inner]), &json!(0), &json!(0)]);
    assert_eq!(s.doc().unwrap().doc, doc);
}

fn assert_flatten_reports_outline_failure(s: &mut Session, params: Value) {
    let before = s.doc().unwrap();
    let doc = before.doc.clone();
    let history = (before.history.undo.len(), before.history.redo.len());
    let selection = before.selection.clone();

    let error = s.execute("object.flattenTransparency", &params).unwrap_err();

    assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    let after = s.doc().unwrap();
    assert_eq!(after.doc, doc);
    assert_eq!((after.history.undo.len(), after.history.redo.len()), history);
    assert_eq!(after.selection, selection);
}

#[test]
fn flatten_transparency_reports_a_complex_stroke_only_on_its_output_page() {
    use crate::cmd::flatten::{FlattenOptions, flatten_expanded_noting_in};

    let (mut s, id) = filled_path_with_complex_stroke();
    translucent_rectangle(&mut s);
    let rectangle_page = Rect::new(90.0, 90.0, 150.0, 150.0);
    let complex_page = Rect::new(-20.0, -20.0, 20.0, 20.0);
    for (opacity, strokes_to_outlines) in [(50, false), (100, true)] {
        s.execute("transparency.set", &json!({"ids": [id.0], "opacity": opacity})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let options = FlattenOptions { strokes_to_outlines, ..Default::default() };

        assert!(flatten_expanded_noting_in(doc, &options, &[rectangle_page]).unwrap().0.is_some());
        let error = flatten_expanded_noting_in(doc, &options, &[complex_page]).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    }
}

/// Flatten Transparency reports a stroke that an envelope with Distort Appearance cannot outline
/// completely, also when other contents of the envelope have a geometry effect.
#[test]
fn flatten_transparency_reports_a_complex_stroke_in_an_envelope_beside_an_effect() {
    use crate::cmd::flatten::{FlattenOptions, flatten_expanded_noting_in};

    for effect in [false, true] {
        let (mut s, stroke) = filled_path_with_complex_stroke();
        let rectangle = translucent_rectangle(&mut s);
        if effect {
            s.execute("effect.apply", &json!({"ids": [rectangle], "effect": "distort.transform", "params": {"moveH": 5}})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [stroke.0, rectangle]})).unwrap();
        s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 0})).unwrap();
        s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();

        let page = Rect::new(-40.0, -40.0, 160.0, 160.0);
        let error = flatten_expanded_noting_in(&s.doc().unwrap().doc, &FlattenOptions::default(), &[page]).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX, "an effect beside it: {effect}");
    }
}

/// Flatten Transparency replaces the translucent rectangle and keeps the disjoint opaque path
/// with its too-complex stroke intact.
#[test]
fn flatten_transparency_checks_the_failing_childs_output_page() {
    use crate::cmd::flatten::{FlattenOptions, flatten_expanded_noting_in};

    let (mut s, id) = filled_path_with_complex_stroke();
    let rectangle = translucent_rectangle(&mut s);
    s.execute("transparency.set", &json!({"ids": [rectangle], "opacity": 100})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rectangle]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let rectangle_page = Rect::new(90.0, 90.0, 150.0, 150.0);
    let complex_page = Rect::new(-20.0, -20.0, 20.0, 20.0);

    for (opacity, strokes_to_outlines) in [(50, false), (100, true)] {
        s.execute("transparency.set", &json!({"ids": [group], "opacity": opacity})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let options = FlattenOptions { strokes_to_outlines, ..Default::default() };

        assert!(flatten_expanded_noting_in(doc, &options, &[rectangle_page]).is_ok(), "group opacity {opacity}");
        let error = flatten_expanded_noting_in(doc, &options, &[complex_page]).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    }
}

#[test]
fn flatten_transparency_checks_failed_strokes_inside_their_clip() {
    use crate::cmd::flatten::{FlattenOptions, flatten_expanded_noting_in};

    let (mut s, stroke) = filled_path_with_complex_stroke();
    let rectangle = translucent_rectangle(&mut s);
    s.execute("transparency.set", &json!({"ids": [rectangle], "opacity": 100})).unwrap();
    let clip = s.execute("shape.rectangle", &json!({"x": 90, "y": 90, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [stroke.0, rectangle, clip]})).unwrap();
    let group = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let page = Rect::new(-20.0, -20.0, 160.0, 160.0);

    for (opacity, strokes_to_outlines) in [(100, true), (50, false)] {
        s.execute("transparency.set", &json!({"ids": [group], "opacity": opacity})).unwrap();
        let options = FlattenOptions { strokes_to_outlines, ..Default::default() };
        flatten_expanded_noting_in(&s.doc().unwrap().doc, &options, &[page]).unwrap();
    }

    s.execute("select.set", &json!({"ids": [clip]})).unwrap();
    s.execute("object.move", &json!({"dx": -110, "dy": -110})).unwrap();
    let error = flatten_expanded_noting_in(&s.doc().unwrap().doc, &FlattenOptions::default(), &[page]).unwrap_err();
    assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
}

/// The command leaves out a failed stroke that the clipping path around it hides, in a group it
/// flattens and in an opaque one it keeps with its strokes outlined.
#[test]
fn flatten_transparency_ignores_an_outline_failure_that_a_clipping_path_hides() {
    for (opacity, strokes_to_outlines) in [(100, true), (50, false)] {
        for hidden in [true, false] {
            let (mut s, stroke) = filled_path_with_complex_stroke();
            let rectangle = translucent_rectangle(&mut s);
            s.execute("transparency.set", &json!({"ids": [rectangle], "opacity": 100})).unwrap();
            let clip = s.execute("shape.rectangle", &json!({"x": 90, "y": 90, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
            if !hidden {
                s.execute("object.move", &json!({"ids": [clip], "dx": -110, "dy": -110})).unwrap();
            }
            s.execute("select.set", &json!({"ids": [stroke.0, rectangle, clip]})).unwrap();
            let group = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
            s.execute("transparency.set", &json!({"ids": [group], "opacity": opacity})).unwrap();
            let apart = translucent_rectangle(&mut s);
            s.execute("object.move", &json!({"ids": [apart], "dx": 100, "dy": 100})).unwrap();
            let params = json!({"ids": [group, apart], "strokesToOutlines": strokes_to_outlines});

            if hidden {
                let out = s.execute("object.flattenTransparency", &params).unwrap();
                assert!(out["vector"].as_u64().unwrap() > 0, "group opacity {opacity}");
            } else {
                assert_flatten_reports_outline_failure(&mut s, params);
            }
        }
    }
}

#[test]
fn eps_keeps_a_fully_clipped_failed_stroke_outside_the_layer_blur() {
    let (mut s, stroke) = filled_path_with_complex_stroke();
    let clip = s.execute("shape.rectangle", &json!({"x": 90, "y": 90, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [stroke.0, clip]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    translucent_rectangle(&mut s);
    let layer = s.doc().unwrap().doc.layer_containing(stroke).unwrap();
    s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    s.execute("artboard.new", &json!({"x": 90, "y": 90, "width": 60, "height": 60})).unwrap();
    let export = json!({
        "format": "eps", "useArtboards": true, "artboard": 1,
        "previewFormat": "none", "thumbnails": false, "flattener": {"strokesToOutlines": true},
    });

    let result = s.execute("document.export", &export).unwrap();
    assert!(!result["dataBase64"].as_str().unwrap().is_empty());

    s.execute("select.set", &json!({"ids": [clip]})).unwrap();
    s.execute("object.move", &json!({"dx": -110, "dy": -110})).unwrap();
    let mut export = export;
    s.execute("artboard.new", &json!({"x": -20, "y": -20, "width": 40, "height": 40})).unwrap();
    export["artboard"] = json!(2);
    let error = s.execute("document.export", &export).unwrap_err();
    assert!(error.to_string().contains(crate::cmd::pathops::OUTLINE_TOO_COMPLEX), "{error}");
}

#[test]
fn eps_checks_the_failed_stroke_after_the_layer_transform() {
    let (mut s, stroke) = filled_path_with_complex_stroke();
    let rectangle = translucent_rectangle(&mut s);
    s.execute("transparency.set", &json!({"ids": [rectangle], "opacity": 100})).unwrap();
    let layer = s.doc().unwrap().doc.layer_containing(stroke).unwrap();
    s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "distort.transform", "params": {"moveH": 120}})).unwrap();
    s.execute("artboard.new", &json!({"x": 210, "y": 90, "width": 60, "height": 60})).unwrap();
    s.execute("artboard.new", &json!({"x": 115, "y": -10, "width": 10, "height": 20})).unwrap();

    for (opacity, strokes_to_outlines) in [(50, false), (100, true)] {
        s.execute("transparency.set", &json!({"ids": [stroke.0], "opacity": opacity})).unwrap();
        let export = |artboard| {
            json!({
                "format": "eps", "useArtboards": true, "artboard": artboard,
                "previewFormat": "none", "thumbnails": false,
                "flattener": {"strokesToOutlines": strokes_to_outlines},
            })
        };
        let result = s.execute("document.export", &export(1)).unwrap();
        assert!(!result["dataBase64"].as_str().unwrap().is_empty());
        let error = s.execute("document.export", &export(2)).unwrap_err();
        assert!(error.to_string().contains(crate::cmd::pathops::OUTLINE_TOO_COMPLEX), "{error}");
    }
}

#[test]
fn eps_checks_each_translated_layer_copy_on_its_own_page() {
    let (mut s, stroke) = filled_path_with_complex_stroke();
    let middle = translucent_rectangle(&mut s);
    s.execute("transparency.set", &json!({"ids": [middle], "opacity": 100})).unwrap();
    let layer = s.doc().unwrap().doc.layer_containing(stroke).unwrap();
    s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "distort.transform", "params": {"moveH": 400, "copies": 2}})).unwrap();
    for (x, width) in [(90, 60), (-20, 40), (380, 40), (780, 40)] {
        s.execute("artboard.new", &json!({"x": x, "y": -20, "width": width, "height": 170})).unwrap();
    }
    for (opacity, strokes_to_outlines) in [(100, true), (50, false)] {
        s.execute("transparency.set", &json!({"ids": [stroke.0], "opacity": opacity})).unwrap();
        let export = |artboard| {
            json!({
                "format": "eps", "useArtboards": true, "artboard": artboard,
                "previewFormat": "none", "thumbnails": false,
                "flattener": {"strokesToOutlines": strokes_to_outlines},
            })
        };
        let result = s.execute("document.export", &export(1)).unwrap();
        assert!(!result["dataBase64"].as_str().unwrap().is_empty());
        for page in 2..=4 {
            let error = s.execute("document.export", &export(page)).unwrap_err();
            assert!(error.to_string().contains(crate::cmd::pathops::OUTLINE_TOO_COMPLEX), "page {page}: {error}");
        }
    }
}

#[test]
fn flatten_transparency_keeps_per_stroke_reach_under_color_adjustments() {
    use crate::cmd::flatten::{FlattenOptions, flatten_expanded_noting_in};

    let (mut s, stroke) = filled_path_with_complex_stroke();
    let sibling = translucent_rectangle(&mut s);
    s.execute("transparency.set", &json!({"ids": [sibling], "opacity": 100})).unwrap();
    let layer = s.doc().unwrap().doc.layer_containing(stroke).unwrap();
    s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "distort.transform", "params": {"moveH": 30}})).unwrap();
    let sibling_page = Rect::new(125.0, 95.0, 175.0, 145.0);
    let stroke_page = Rect::new(15.0, -15.0, 45.0, 15.0);

    for (opacity, strokes_to_outlines) in [(100, true), (50, false)] {
        s.execute("transparency.set", &json!({"ids": [stroke.0], "opacity": opacity})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let options = FlattenOptions { strokes_to_outlines, ..Default::default() };
        flatten_expanded_noting_in(doc, &options, &[sibling_page]).unwrap();
        let error = flatten_expanded_noting_in(doc, &options, &[stroke_page]).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    }
}

#[test]
fn flatten_transparency_checks_kept_strokes_in_the_ancestor_transform() {
    let (mut s, stroke) = filled_path_with_complex_stroke();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "distort.transform", "params": {"moveH": 120}})).unwrap();

    assert_flatten_reports_stroke_on_effect_page(&s, stroke, group, true);
}

#[test]
fn flatten_transparency_checks_strokes_casting_an_on_page_group_shadow() {
    let (mut s, stroke) = filled_path_with_complex_stroke();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "stylize.dropShadow", "params": {"x": 120, "y": 0, "blur": 0}})).unwrap();

    assert_flatten_reports_stroke_on_effect_page(&s, stroke, group, false);
}

fn assert_flatten_reports_stroke_on_effect_page(s: &Session, stroke: NodeId, group: u64, strokes_to_outlines: bool) {
    use crate::cmd::flatten::{FlattenOptions, flatten_expanded_noting_in};

    let doc = &s.doc().unwrap().doc;
    let options = FlattenOptions { strokes_to_outlines, ..Default::default() };
    let effect_page = Rect::new(115.0, -10.0, 125.0, 10.0);
    let away_page = Rect::new(300.0, 300.0, 320.0, 320.0);
    let group = doc.node(NodeId(group)).unwrap();
    let stroke = doc.node(stroke).unwrap();
    assert_eq!(vectorcraft_render::painted_bounds(doc, stroke).unwrap().intersect(effect_page).area(), 0.0);
    assert!(vectorcraft_render::painted_bounds(doc, group).unwrap().intersect(effect_page).area() > 0.0);
    assert!(flatten_expanded_noting_in(doc, &options, &[away_page]).is_ok());

    let error = flatten_expanded_noting_in(doc, &options, &[effect_page]).unwrap_err();
    assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
}

#[test]
fn flatten_transparency_reports_an_outline_failure_when_converting_disjoint_opaque_art() {
    let (mut s, id) = filled_path_with_complex_stroke();
    let rect = translucent_rectangle(&mut s);

    assert_flatten_reports_outline_failure(&mut s, json!({"ids": [id.0, rect], "strokesToOutlines": true}));
}

/// The Flattener Preview gives the error of Flatten Transparency for opaque art it keeps, and only
/// when the options outline that art where it shows.
#[test]
fn flattener_preview_reports_the_outline_failure_of_kept_art() {
    let (mut s, id) = filled_path_with_complex_stroke();
    let rect = translucent_rectangle(&mut s);
    let ids = [id.0, rect];
    assert_flatten_reports_outline_failure(&mut s, json!({"ids": ids, "strokesToOutlines": true}));
    let before = s.doc().unwrap().doc.clone();

    // Those objects, and the whole document.
    for params in [json!({"ids": ids, "strokesToOutlines": true}), json!({"strokesToOutlines": true})] {
        let error = s.execute("flattener.preview", &params).unwrap_err();
        assert_eq!(error.to_string(), crate::cmd::pathops::OUTLINE_TOO_COMPLEX);
    }
    assert_eq!(s.doc().unwrap().doc, before);

    // One object by `id` leaves the others out.
    let one = s.execute("flattener.preview", &json!({"id": rect, "strokesToOutlines": true})).unwrap();
    assert_eq!(one["counts"]["allAffected"], 1);

    let kept = s.execute("flattener.preview", &json!({"ids": ids, "strokesToOutlines": false})).unwrap();
    assert_eq!((&kept["counts"]["allAffected"], &kept["counts"]["outlinedStrokes"]), (&json!(1), &json!(0)));

    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.edit("Hide the complex stroke", |d, _| {
        d.node_mut(id).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    let hidden = s.execute("flattener.preview", &json!({"ids": [group, rect], "strokesToOutlines": true})).unwrap();
    assert_eq!(hidden["counts"]["outlinedStrokes"], 0);
}

#[test]
fn flatten_transparency_reports_an_outline_failure_in_overlapping_opaque_art() {
    let (mut s, id) = filled_path_with_complex_stroke();
    let rect = translucent_rectangle(&mut s);
    s.execute("object.move", &json!({"ids": [rect], "dx": -100, "dy": -100})).unwrap();

    assert_flatten_reports_outline_failure(&mut s, json!({"ids": [id.0, rect], "strokesToOutlines": false}));
}
