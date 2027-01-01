//! A geometry effect that can't be applied in full keeps its object: Expand Appearance, Expand,
//! Outline Stroke, Expand Envelope, Flatten Transparency, Rasterize, Vector Halftone and the legacy
//! `.ai` writer report it instead of dropping the effect.

use serde_json::{Value, json};
use vectorcraft_doc::{Effect, Node, NodeKind};

use super::clip::{id_of, select};
use crate::*;

include!("../../../engine/src/tests/support/expand_incomplete_effects.rs");

const APPEARANCE_ERROR: &str = "Expand Appearance: a geometry effect could not be applied in full";

/// A Transform effect whose copies end past the farthest they may reach, with `more` params.
fn copies_out_of_reach(more: Value) -> Effect {
    let mut params = json!({"copies": 1000, "moveH": 10_000_000});
    params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    Effect { id: "distort.transform".into(), params, visible: true }
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

/// One object of `kind`.
fn object(s: &mut Session, kind: &str) -> NodeId {
    match kind {
        "path" => rect(s, 20),
        "compound path" => {
            let (a, b) = (rect(s, 20), rect(s, 50));
            select(s, &[a, b]);
            id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap())
        }
        "group" => {
            let (a, b) = (rect(s, 20), rect(s, 50));
            select(s, &[a, b]);
            id_of(&s.execute("object.group", &json!({})).unwrap())
        }
        "type" => id_of(&s.execute("text.create", &json!({"x": 20, "y": 60, "text": "AB", "size": 24})).unwrap()),
        "image" => super::adjust::red_image(s),
        "symbol instance" => {
            let a = rect(s, 20);
            select(s, &[a]);
            s.execute("symbol.new", &json!({"name": "Square"})).unwrap();
            id_of(&s.execute("symbol.place", &json!({"name": "Square", "x": 60, "y": 60})).unwrap())
        }
        "crop marks" => {
            let a = rect(s, 20);
            s.execute("effect.apply", &json!({"ids": [a.0], "effect": "cropMarks", "params": {}, "item": null})).unwrap();
            a
        }
        _ => panic!("no such kind: {kind}"),
    }
}

/// Makes a live rectangle a plain path, so that Expand has nothing to do to its shape.
fn plain_path(n: &mut Node) {
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = None;
    }
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// `command` fails with `message` and leaves the document and its undo history as they were.
fn refuses(s: &mut Session, command: &str, params: Value, message: &str, case: &str) {
    let before = s.doc().unwrap();
    let (doc, undo) = (before.doc.clone(), before.history.undo.len());
    let error = s.execute(command, &params).unwrap_err();
    assert_eq!(error.to_string(), message, "{case}: {command}");
    let after = s.doc().unwrap();
    assert_eq!(after.doc, doc, "{case}: {command}");
    assert_eq!(after.history.undo.len(), undo, "{case}: {command}");
}

/// Every kind of object keeps an effect of its own that fails or stops short, and the same object
/// expands once that effect is hidden.
#[test]
fn expand_appearance_keeps_each_kind_of_object_with_an_incomplete_effect() {
    for kind in ["path", "compound path", "group", "type", "image", "symbol instance", "crop marks"] {
        for (case, effect) in [("missing plug-in", missing_plugin()), ("copies", copies_out_of_reach(json!({})))] {
            let mut s = session();
            let id = object(&mut s, kind);
            add_effect(&mut s, id, effect);
            let case = format!("{kind}, {case}");
            refuses(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}), APPEARANCE_ERROR, &case);

            edit(&mut s, id, |n| {
                n.appearance.effects.last_mut().unwrap().visible = false;
                n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "copies": 1}), visible: true });
            });
            let out = s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
            assert_eq!(out.get("warning"), None, "{case}");
        }
    }
}

/// The image of a blurred group draws the group's members: one with an effect that can't be applied
/// (a missing plug-in, or an installed one that paints its pieces and fails) keeps the group as it
/// is, unless the member is hidden and the image leaves it out.
#[test]
fn expand_appearance_keeps_a_blurred_group_only_for_members_its_image_draws() {
    let plugin = "test.engine.expandtrap";
    let manifest = format!(r#"{{"id":"{plugin}","name":"Trap","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    vectorcraft_plugins::registry::install_bytes(&wat::parse_str(vectorcraft_plugins::wat::module(&manifest, "unreachable", "", 1)).unwrap())
        .unwrap();
    let failing = Effect { id: format!("plugin.{plugin}"), params: json!({}), visible: true };
    for (effect, hidden) in [(missing_plugin(), false), (missing_plugin(), true), (failing.clone(), false), (failing, true)] {
        let mut s = session();
        let (shown, member) = (rect(&mut s, 20), rect(&mut s, 50));
        add_effect(&mut s, member, effect);
        select(&mut s, &[shown, member]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("effect.apply", &json!({"ids": [group.0], "effect": "blur.gaussian", "params": {"radius": 2}, "item": null})).unwrap();
        edit(&mut s, member, |n| n.visible = !hidden);
        let case = format!("{}, hidden: {hidden}", node(&s, member).appearance.effects[0].id);
        if hidden {
            let out = s.execute("effect.expandAppearance", &json!({"ids": [group.0]})).unwrap();
            assert_eq!(out.get("warning"), None, "{case}");
        } else {
            refuses(&mut s, "effect.expandAppearance", json!({"ids": [group.0]}), APPEARANCE_ERROR, &case);
        }
    }
    vectorcraft_plugins::registry::remove(plugin);
}

/// So does a path whose fill has the effect, alone, after copies that make art of the fill, and with
/// the Transform options that make each copy an object.
#[test]
fn expand_appearance_keeps_a_path_whose_fill_has_an_incomplete_effect() {
    let copies = Effect { id: "distort.transform".into(), params: json!({"moveH": 30, "copies": 2, "strokes": true}), visible: true };
    for (case, effects) in [
        ("missing plug-in", vec![missing_plugin()]),
        ("missing plug-in after copies", vec![copies, missing_plugin()]),
        ("copies", vec![copies_out_of_reach(json!({}))]),
        ("copies that scale strokes", vec![copies_out_of_reach(json!({"strokes": true}))]),
    ] {
        let mut s = session();
        let id = rect(&mut s, 20);
        edit(&mut s, id, |n| {
            let fill = n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
            *fill.effects_mut() = effects;
        });
        refuses(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}), APPEARANCE_ERROR, case);
    }
}

/// An object of the path's own art can stop short too: copies with Scale Strokes & Effects on.
#[test]
fn expand_appearance_keeps_a_path_whose_scaled_copies_stop_short() {
    let mut s = session();
    let id = rect(&mut s, 20);
    add_effect(&mut s, id, copies_out_of_reach(json!({"strokes": true})));
    refuses(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}), APPEARANCE_ERROR, "scaled copies");
}

/// The image of a Rasterize effect placed on each copy stops short with the copies, alone and
/// after another Transform effect with copies.
#[test]
fn expand_appearance_keeps_a_path_whose_rasterized_copies_stop_short() {
    let twice = Effect { id: "distort.transform".into(), params: json!({"moveV": 30, "copies": 1}), visible: true };
    for (case, before) in [("one Transform", None), ("two Transforms", Some(twice))] {
        let mut s = session();
        let id = rect(&mut s, 20);
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "rasterize", "params": {}, "item": null})).unwrap();
        if let Some(e) = before {
            add_effect(&mut s, id, e);
        }
        add_effect(&mut s, id, copies_out_of_reach(json!({"copies": 400})));
        refuses(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}), APPEARANCE_ERROR, case);
    }
}

#[test]
fn expand_appearance_warns_about_an_incomplete_effect_when_another_object_expands() {
    let mut s = session();
    let kept = rect(&mut s, 20);
    add_effect(&mut s, kept, missing_plugin());
    let expanded = rect_with_offset(&mut s);
    let before = node(&s, kept);

    let out = s.execute("effect.expandAppearance", &json!({"ids": [kept.0, expanded.0]})).unwrap();

    assert_eq!(out["warning"], json!(APPEARANCE_WARNING));
    assert_eq!(out["warningDetails"], json!([APPEARANCE_WARNING]));
    assert_eq!(out["ids"], json!([expanded.0]));
    assert_eq!(node(&s, kept), before);
    assert!(node(&s, expanded).appearance.effects.is_empty());
}

/// Expand forwards the warning, and its Fill step does not drop the effect either.
#[test]
fn expand_keeps_a_gradient_or_pattern_fill_under_an_incomplete_effect() {
    for paint in ["gradient", "pattern"] {
        let mut s = session();
        let kept = rect(&mut s, 20);
        s.execute("paint.setStroke", &json!({"ids": [kept.0], "none": true})).unwrap();
        if paint == "gradient" {
            s.execute("paint.setFill", &json!({"ids": [kept.0], "gradient": {"kind": "linear"}})).unwrap();
        } else {
            let tile = rect(&mut s, 80);
            s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Tiles", "edit": false})).unwrap();
            s.execute("paint.setFill", &json!({"ids": [kept.0], "swatch": "Tiles"})).unwrap();
        }
        let plain = node(&s, kept);
        add_effect(&mut s, kept, missing_plugin());
        let expanded = rect_with_offset(&mut s);
        s.execute("paint.setStroke", &json!({"ids": [expanded.0], "none": true})).unwrap();
        select(&mut s, &[kept, expanded]);
        edit(&mut s, kept, plain_path);
        let before = node(&s, kept);

        let out = s.execute("object.expand", &json!({})).unwrap();

        assert_eq!(out["warning"], json!(APPEARANCE_WARNING), "{paint}");
        assert_eq!(node(&s, kept), before, "{paint}");

        // The Fill step alone reports it too, and another path's fill still expands.
        let fill = json!({"object": false, "stroke": false});
        select(&mut s, &[kept]);
        refuses(&mut s, "object.expand", fill.clone(), "Expand: a geometry effect could not be applied in full", paint);
        let other = rect(&mut s, 150);
        edit(&mut s, other, |n| *n = Node { id: n.id, ..plain.clone() });
        select(&mut s, &[kept, other]);
        let out = s.execute("object.expand", &fill).unwrap();
        assert_eq!(
            out["warning"],
            json!("Expand left some gradient and pattern fills as they were because a geometry effect could not be applied in full"),
            "{paint}"
        );
        assert_eq!(node(&s, kept), before, "{paint}");

        // The fill is one that Expand turns into art without the effect.
        edit(&mut s, kept, |n| *n = plain);
        select(&mut s, &[kept]);
        s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap();
        assert!(s.doc().unwrap().doc.node(kept).is_none_or(|n| n.path_data().is_none()), "{paint}");
    }
}

/// The Fill step alone also keeps a gradient fill under an Outline Stroke effect whose outline can't
/// be made in full.
#[test]
fn the_fill_step_keeps_a_gradient_under_an_outline_too_complex_to_make() {
    let (mut s, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": {"kind": "linear"}})).unwrap();
    let outline = vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({})).unwrap();
    add_effect(&mut s, id, outline);
    select(&mut s, &[id]);
    let error = "Expand: a geometry effect could not be applied in full";
    refuses(&mut s, "object.expand", json!({"object": false, "stroke": false}), error, "outline effect");
}

/// `object.expand.info` reports no gradient for a gradient stroke that Outline Stroke with `onArt`
/// can't outline in full, as the Fill step leaves the path as it is.
#[test]
fn expand_info_reports_no_gradient_of_an_outline_too_complex_to_make() {
    let (mut s, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    let gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    edit(&mut s, id, |n| {
        if let Some(stroke) = n.appearance.stroke_mut() {
            stroke.paint = vectorcraft_color::Paint::Gradient(Box::new(gradient));
        }
    });
    let outline = vectorcraft_render::effects::new_effect("path.outlineStroke", &json!({"onArt": true})).unwrap();
    add_effect(&mut s, id, outline);
    select(&mut s, &[id]);
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!((&info["fill"], &info["gradient"]), (&json!(false), &json!(false)));
    let only_fill = s.execute("object.expand", &json!({"object": false, "stroke": false}));
    assert!(only_fill.is_err(), "{only_fill:?}");
}

/// The Fill step has nothing to do on a path whose painted plug-in draws plain colors, so another
/// effect of the path that can't be applied is not its reason to fail.
#[test]
fn the_fill_step_does_not_blame_an_effect_of_a_path_without_fills_to_expand() {
    let plugin = "test.engine.expandplain";
    let manifest = format!(r#"{{"id":"{plugin}","name":"Plain","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &json!({"objects": [{}]}).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let mut s = session();
    let id = rect(&mut s, 20);
    add_effect(&mut s, id, Effect { id: format!("plugin.{plugin}"), params: json!({}), visible: true });
    add_effect(&mut s, id, missing_plugin());
    select(&mut s, &[id]);
    let params = json!({"object": false, "stroke": false});
    refuses(&mut s, "object.expand", params, crate::cmd::expand::NOTHING_TO_EXPAND, "plain colors");
    vectorcraft_plugins::registry::remove(plugin);
}

/// With nothing else to do, Expand gives Expand Appearance's reason.
#[test]
fn expand_reports_an_incomplete_effect_when_it_changes_nothing() {
    let mut s = session();
    let id = object(&mut s, "crop marks");
    add_effect(&mut s, id, missing_plugin());
    edit(&mut s, id, plain_path);
    select(&mut s, &[id]);
    refuses(&mut s, "object.expand", json!({"stroke": false}), APPEARANCE_ERROR, "stroke off");
}

/// Outlining a stroke bakes the path's effects, so Outline Stroke and Expand's Stroke step fail.
#[test]
fn outline_stroke_refuses_an_incomplete_effect() {
    const ERROR: &str = "Outline Stroke: a geometry effect could not be applied in full";
    for on_stroke in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 20);
        edit(&mut s, id, |n| {
            if on_stroke {
                let stroke = n.appearance.items.iter_mut().find(|i| !i.is_fill()).unwrap();
                stroke.effects_mut().push(missing_plugin());
            } else {
                n.appearance.effects.push(missing_plugin());
            }
        });
        select(&mut s, &[id]);
        for command in ["object.path.outlineStroke", "object.expand"] {
            refuses(&mut s, command, json!({}), ERROR, if on_stroke { "stroke's effect" } else { "object's effect" });
        }
    }
}

/// So do they for a compound shape with a stroke whose member has such an effect: the area would lack it.
#[test]
fn outline_stroke_refuses_an_incomplete_effect_of_a_compound_shapes_member() {
    let mut s = session();
    let members = [rect(&mut s, 20), rect(&mut s, 30)];
    select(&mut s, &members);
    let shape = id_of(&s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap());
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    add_effect(&mut s, members[0], missing_plugin());
    select(&mut s, &[shape]);
    for command in ["object.path.outlineStroke", "object.expand"] {
        refuses(&mut s, command, json!({}), "Outline Stroke: a geometry effect could not be applied in full", "member's effect");
    }
}

/// An envelope with Distort Appearance on bakes its content's effects when it expands.
#[test]
fn expanding_an_envelope_refuses_an_incomplete_effect_of_its_content() {
    let mut s = session();
    let id = rect(&mut s, 20);
    add_effect(&mut s, id, missing_plugin());
    select(&mut s, &[id]);
    let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap());
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    select(&mut s, &[envelope]);
    let error = "Expand Envelope: a geometry effect could not be applied in full";
    for command in ["object.envelope.expand", "object.expand"] {
        refuses(&mut s, command, json!({}), error, "envelope");
    }
    // With an effect on the envelope that can't be applied either, Expand gives that step's reason.
    add_effect(&mut s, envelope, missing_plugin());
    refuses(&mut s, "object.expand", json!({}), APPEARANCE_ERROR, "envelope with an effect of its own");
}

/// When Expand Appearance and Expand Envelope stop for different reasons, Expand gives the one that
/// stopped it. Expand Appearance outlines a plain stroke in the envelope too, so both stop for it;
/// it leaves a stroke with a gradient along it to Expand Envelope.
#[test]
fn expand_gives_the_envelopes_own_reason_when_it_is_another_one() {
    for (along, message) in
        [(false, "Expand Appearance: the stroke is too complex to outline"), (true, "Expand Envelope: the stroke is too complex to outline")]
    {
        let (mut s, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
        if along {
            let gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
            edit(&mut s, id, |n| {
                let stroke = n.appearance.stroke_mut().unwrap();
                stroke.paint = vectorcraft_color::Paint::Gradient(Box::new(gradient));
                stroke.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
            });
        }
        select(&mut s, &[id]);
        let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap());
        s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
        add_effect(&mut s, envelope, missing_plugin());
        select(&mut s, &[envelope]);
        refuses(&mut s, "object.expand", json!({}), message, &format!("complex stroke inside, gradient along it: {along}"));
    }
}

#[test]
fn a_legacy_ai_save_notes_an_incomplete_effect() {
    let mut s = session();
    let id = rect(&mut s, 20);
    add_effect(&mut s, id, missing_plugin());
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w == APPEARANCE_WARNING), "{r}");
}

/// Create Outlines bakes the fills and strokes of type in perspective that move at random: it
/// refuses when another effect of such a fill can't be applied.
#[test]
fn outlining_perspective_type_refuses_an_incomplete_effect_of_a_random_fill() {
    let (mut s, _) = crate::tests_persp_select::persp_session();
    let id = id_of(&s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap());
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    let random = Effect { id: "distort.transform".into(), params: json!({"moveH": 40, "random": true}), visible: true };
    edit(&mut s, id, |n| *n.appearance.items.last_mut().unwrap().effects_mut() = vec![random, missing_plugin()]);
    select(&mut s, &[id]);
    let error = "Create Outlines: Perspective geometry effects could not be applied in full; text was left editable";
    refuses(&mut s, "type.createOutlines", json!({}), error, "random fill");
}

const FLATTEN: &str = "object.flattenTransparency";
const FLATTEN_ERROR: &str = "Flatten Transparency: a geometry effect could not be applied in full";

fn set_opacity(s: &mut Session, id: NodeId, percent: u32) {
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": percent})).unwrap();
}

/// Flatten Transparency changes nothing when a see-through object of any kind has an effect that
/// fails or stops short. The Flattener Preview and exports still draw the object, and it flattens
/// once the effect is hidden.
#[test]
fn flatten_transparency_refuses_each_kind_of_object_with_an_incomplete_effect() {
    for kind in ["path", "compound path", "group", "type", "symbol instance"] {
        for (case, effect) in [("missing plug-in", missing_plugin()), ("copies", copies_out_of_reach(json!({})))] {
            let mut s = session();
            let id = object(&mut s, kind);
            add_effect(&mut s, id, effect);
            set_opacity(&mut s, id, 50);
            let case = format!("{kind}, {case}");
            refuses(&mut s, FLATTEN, json!({"ids": [id.0]}), FLATTEN_ERROR, &case);

            let preview = s.execute("flattener.preview", &json!({"ids": [id.0]})).unwrap();
            assert_eq!(preview["counts"]["transparentObjects"], json!(1), "{case}: {preview}");
            s.execute("document.export", &json!({"format": "eps"})).unwrap();

            edit(&mut s, id, |n| n.appearance.effects.last_mut().unwrap().visible = false);
            let out = s.execute(FLATTEN, &json!({"ids": [id.0]})).unwrap();
            assert!(out["vector"].as_u64().unwrap() > 0, "{case}: {out}");
        }
    }
}

/// The effect can be on a fill, or run and fail in an installed plug-in that paints its pieces.
#[test]
fn flatten_transparency_refuses_an_incomplete_effect_of_a_fill_and_a_failing_plug_in() {
    let plugin = "test.engine.flattentrap";
    let manifest = format!(r#"{{"id":"{plugin}","name":"Trap","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    vectorcraft_plugins::registry::install_bytes(&wat::parse_str(vectorcraft_plugins::wat::module(&manifest, "unreachable", "", 1)).unwrap())
        .unwrap();
    let failing = Effect { id: format!("plugin.{plugin}"), params: json!({}), visible: true };
    for on_fill in [false, true] {
        for effect in [missing_plugin(), failing.clone()] {
            let case = format!("{}, on the fill: {on_fill}", effect.id);
            let mut s = session();
            let id = rect(&mut s, 20);
            edit(&mut s, id, |n| {
                if on_fill {
                    *n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap().effects_mut() = vec![effect];
                } else {
                    n.appearance.effects.push(effect);
                }
            });
            set_opacity(&mut s, id, 50);
            refuses(&mut s, FLATTEN, json!({"ids": [id.0]}), FLATTEN_ERROR, &case);
        }
    }
    vectorcraft_plugins::registry::remove(plugin);
}

/// The art a see-through object draws from elsewhere counts too: a member of a group, the art of a
/// symbol, the tile of a pattern and an opacity mask. Hidden members do not count. A visible member at
/// 0% opacity counts in a knockout group, where it removes the art below it, and in a group with a fill,
/// which paints its shape. A fill at 0% opacity does not count either, beside one that shows or on a page
/// that is a knockout group.
#[test]
fn flatten_transparency_refuses_an_incomplete_effect_in_the_art_of_an_object() {
    use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};

    for (case, refused) in [
        ("member", true),
        ("hidden member", false),
        ("clear member", false),
        ("clear member of a knockout group", true),
        ("clear member of a filled group", true),
        ("fill", true),
        ("clear fill", false),
        ("clear fill on a page knockout", false),
        ("symbol", true),
        ("clear member of a symbol", false),
        ("pattern", true),
        ("mask", true),
        ("clear member of a mask", false),
    ] {
        let mut s = session();
        let (shown, inner) = (rect(&mut s, 20), rect(&mut s, 30));
        add_effect(&mut s, inner, missing_plugin());
        let id = match case {
            "member" | "hidden member" | "clear member" | "clear member of a knockout group" | "clear member of a filled group" => {
                select(&mut s, &[shown, inner]);
                let group = id_of(&s.execute("object.group", &json!({})).unwrap());
                edit(&mut s, inner, |n| {
                    n.visible = case != "hidden member";
                    n.opacity = if case.starts_with("clear") { 0.0 } else { 1.0 };
                });
                if case.ends_with("knockout group") {
                    edit(&mut s, group, |n| n.knockout = vectorcraft_doc::Knockout::On);
                }
                if case.ends_with("filled group") {
                    edit(&mut s, group, |n| n.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK)));
                }
                group
            }
            "fill" | "clear fill" | "clear fill on a page knockout" => {
                if case.ends_with("page knockout") {
                    page_knockout(&mut s);
                }
                let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                let opacity = if case == "fill" { 1.0 } else { 0.0 };
                let row = FillLayer { opacity, effects: vec![missing_plugin()], ..FillLayer::new(paint) };
                edit(&mut s, shown, |n| n.appearance.items.push(AppearanceItem::Fill(row)));
                shown
            }
            "symbol" | "clear member of a symbol" => {
                if case == "symbol" {
                    select(&mut s, &[inner]);
                } else {
                    edit(&mut s, inner, |n| n.opacity = 0.0);
                    select(&mut s, &[shown, inner]);
                }
                s.execute("symbol.new", &json!({"name": "Square"})).unwrap();
                id_of(&s.execute("symbol.place", &json!({"name": "Square", "x": 100, "y": 100})).unwrap())
            }
            "pattern" => {
                s.execute("object.pattern.make", &json!({"ids": [inner.0], "name": "Tiles", "edit": false})).unwrap();
                s.execute("paint.setFill", &json!({"ids": [shown.0], "swatch": "Tiles"})).unwrap();
                shown
            }
            _ => {
                let mut mask = inner;
                if case != "mask" {
                    let white = rect(&mut s, 25);
                    edit(&mut s, inner, |n| n.opacity = 0.0);
                    select(&mut s, &[inner, white]);
                    mask = id_of(&s.execute("object.group", &json!({})).unwrap());
                }
                s.execute("transparency.makeOpacityMask", &json!({"ids": [shown.0, mask.0]})).unwrap();
                shown
            }
        };
        set_opacity(&mut s, id, 50);
        if refused {
            refuses(&mut s, FLATTEN, json!({"ids": [id.0]}), FLATTEN_ERROR, case);
        } else {
            let out = s.execute(FLATTEN, &json!({"ids": [id.0]})).unwrap_or_else(|e| panic!("{case}: {e}"));
            assert!(out["vector"].as_u64().unwrap() + out["rasterized"].as_u64().unwrap() > 0, "{case}: {out}");
        }
    }
}

/// Make the page a knockout group.
fn page_knockout(s: &mut Session) {
    s.edit("Page knockout", |d, _| {
        d.page_knockout = true;
        Ok(())
    })
    .unwrap();
}

/// Art at 0% opacity counts when what is around the flattened objects uses its shape: a group with a fill
/// or with an effect that takes its members together, or a page whose layers knock each other out. The
/// art can be in a flattened group or be flattened itself. The fill of a clip group paints the region of
/// its clipping path instead, so clipped art does not count for it, and a blur takes only what the art
/// paints.
#[test]
fn flatten_transparency_counts_clear_art_whose_shape_shows_around_it() {
    let copies = || Effect { id: "distort.transform".into(), params: json!({"moveH": 30, "copies": 1}), visible: true };
    for (around, refused) in [
        ("plain group", false),
        ("filled group", true),
        ("filled clip group", false),
        ("group with copies", true),
        ("page knockout", true),
        ("clear group on a page knockout", true),
        ("page knockout that the group turns off", false),
        ("page knockout with the shape of the opacity", false),
        ("blurred group", false),
        ("group on a white bitmap", true),
    ] {
        for direct in [false, true] {
            let case = format!("{around}, the art itself: {direct}");
            let mut s = session();
            let (shown, clear) = (rect(&mut s, 20), rect(&mut s, 25));
            add_effect(&mut s, clear, missing_plugin());
            edit(&mut s, clear, |n| (n.opacity, n.knockout_shape) = (0.0, around.ends_with("the opacity")));
            select(&mut s, &[shown, clear]);
            let mut outer = id_of(&s.execute("object.group", &json!({})).unwrap());
            if around.ends_with("turns off") {
                edit(&mut s, outer, |n| n.knockout = vectorcraft_doc::Knockout::Off);
            }
            let mut ids = vec![shown.0, clear.0];
            if direct {
                set_opacity(&mut s, shown, 50);
            } else {
                set_opacity(&mut s, outer, 50);
                ids = vec![outer.0];
                let other = rect(&mut s, 120);
                select(&mut s, &[outer, other]);
                outer = id_of(&s.execute("object.group", &json!({})).unwrap());
            }
            if around == "filled clip group" {
                let clip = rect(&mut s, 10);
                outer = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [outer.0, clip.0]})).unwrap());
            }
            match around {
                "filled group" | "filled clip group" => {
                    edit(&mut s, outer, |n| {
                        n.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
                        let fill = n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
                        fill.effects_mut().push(copies());
                    });
                }
                "group with copies" => add_effect(&mut s, outer, copies()),
                "group on a white bitmap" => {
                    let params = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
                    add_effect(&mut s, outer, Effect { id: "rasterize".into(), params, visible: true });
                }
                "blurred group" => {
                    add_effect(&mut s, outer, Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
                }
                _ if around.contains("page knockout") => page_knockout(&mut s),
                _ => {}
            }
            if around.starts_with("clear group") {
                edit(&mut s, outer, |n| n.opacity = 0.0);
            }
            let params = json!({"ids": ids});
            if refused {
                refuses(&mut s, FLATTEN, params, FLATTEN_ERROR, &case);
            } else {
                let out = s.execute(FLATTEN, &params).unwrap_or_else(|e| panic!("{case}: {e}"));
                assert!(out["vector"].as_u64().unwrap() > 0, "{case}: {out}");
            }
        }
    }
}

/// A placed file's pattern tile with see-through art is taken apart into regions: an effect in it that
/// can't be applied counts.
#[test]
fn flatten_transparency_refuses_an_incomplete_effect_in_the_tile_of_a_placed_file() {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, PatternDef};

    let dir = crate::tests_links::Folder::new("flatten-incomplete-tile");
    for case in ["whole", "incomplete", "incomplete at 0% opacity"] {
        let mut d = Document::new(80.0, 40.0);
        let look = |blue: f32| Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, blue)), Paint::None, 0.0);
        let mut pale = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0)), look(1.0));
        pale.opacity = 0.5;
        let mut other = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 10.0, 20.0, 20.0)), look(0.5));
        if case != "whole" {
            other.appearance.effects.push(missing_plugin());
        }
        if case.ends_with("0% opacity") {
            other.opacity = 0.0;
        }
        d.patterns.push(PatternDef::new("Pale", vec![Arc::new(pale), Arc::new(other)]));
        d.patterns[0].tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        let fill = Appearance::basic(Paint::Pattern { pattern: "Pale".into(), xf: Default::default() }, Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 40.0)), fill);
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        let path = dir.file(&format!("tile-{}.vectorcraft", case.len()));
        crate::tests_links::write(&path, &vectorcraft_format::save_file(&d));

        let mut s = session();
        let placed = s.execute("file.place", &json!({"path": path, "at": [100, 100]})).unwrap()["ids"][0].clone();
        let params = json!({"ids": [placed], "balance": 100});
        if case == "incomplete" {
            refuses(&mut s, FLATTEN, params, FLATTEN_ERROR, case);
        } else {
            let out = s.execute(FLATTEN, &params).unwrap();
            assert!(out["vector"].as_u64().unwrap() > 0, "{case}: {out}");
        }
    }
}

/// The flat art of an object in a clip group is cut to the clipping path, so an effect of that path
/// that can't be applied counts.
#[test]
fn flatten_transparency_refuses_an_incomplete_effect_of_the_clipping_path_around_an_object() {
    let mut s = session();
    let (art, clip) = (rect(&mut s, 20), rect(&mut s, 30));
    s.execute("object.clippingMask.make", &json!({"ids": [art.0, clip.0]})).unwrap();
    add_effect(&mut s, clip, missing_plugin());
    set_opacity(&mut s, art, 50);
    refuses(&mut s, FLATTEN, json!({"ids": [art.0]}), FLATTEN_ERROR, "clipping path");

    edit(&mut s, clip, |n| n.appearance.effects.clear());
    let out = s.execute(FLATTEN, &json!({"ids": [art.0]})).unwrap();
    assert!(out["vector"].as_u64().unwrap() > 0, "{out}");
}

/// See-through art outside the clipping path around it is removed, unless an effect of the art or of
/// the clipping path that can't be applied could bring the art inside.
#[test]
fn flatten_transparency_keeps_art_outside_its_clipping_path_with_an_incomplete_effect() {
    for on_clip in [false, true] {
        let mut s = session();
        let (art, clip) = (rect(&mut s, 20), rect(&mut s, 120));
        s.execute("object.clippingMask.make", &json!({"ids": [art.0, clip.0]})).unwrap();
        let with_effect = if on_clip { clip } else { art };
        add_effect(&mut s, with_effect, missing_plugin());
        set_opacity(&mut s, art, 50);
        refuses(&mut s, FLATTEN, json!({"ids": [art.0]}), FLATTEN_ERROR, &format!("on the clipping path: {on_clip}"));

        edit(&mut s, with_effect, |n| n.appearance.effects.clear());
        s.execute(FLATTEN, &json!({"ids": [art.0]})).unwrap();
        assert!(s.doc().unwrap().doc.node(art).is_none(), "on the clipping path: {on_clip}");
    }
}

/// An effect of a clipping path in a see-through group or in the art of a symbol counts when the path
/// clips art that shows, removes art below it in a knockout group or paints something itself. One that
/// does none of these keeps nothing from flattening.
#[test]
fn flatten_transparency_counts_an_incomplete_effect_of_a_clipping_path_only_where_it_shows() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Knockout};

    let cases = [
        ("shown art", true),
        ("a painted path around hidden art", true),
        ("hidden art", false),
        ("art without paint", false),
        ("art with a clear fill", false),
        ("art with a clear fill on white", true),
        ("art with a clear fill in a knockout group", true),
        ("art at 0% opacity", false),
        ("art at 0% opacity in a knockout group", true),
    ];
    for in_symbol in [false, true] {
        for (clipped, refused) in cases {
            let case = format!("{clipped}, in a symbol: {in_symbol}");
            let mut s = session();
            let (shown, art, clip) = (rect(&mut s, 20), rect(&mut s, 60), rect(&mut s, 65));
            let mask = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [art.0, clip.0]})).unwrap());
            edit(&mut s, art, |n| {
                n.visible = !clipped.ends_with("hidden art");
                n.opacity = if clipped.contains("0% opacity") { 0.0 } else { 1.0 };
                if clipped.ends_with("without paint") {
                    n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
                }
                if clipped.contains("clear fill") {
                    n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
                    let fill = n.appearance.fill_mut().unwrap();
                    fill.opacity = 0.0;
                    if clipped.ends_with("on white") {
                        fill.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
                    }
                }
            });
            edit(&mut s, clip, |n| {
                if clipped.starts_with("a painted path") {
                    n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
                }
                n.appearance.effects.push(missing_plugin());
            });
            select(&mut s, &[shown, mask]);
            let mut id = id_of(&s.execute("object.group", &json!({})).unwrap());
            if clipped.ends_with("knockout group") {
                edit(&mut s, id, |n| n.knockout = Knockout::On);
            }
            if in_symbol {
                s.execute("symbol.new", &json!({"name": "Clip"})).unwrap();
                id = id_of(&s.execute("symbol.place", &json!({"name": "Clip", "x": 100, "y": 100})).unwrap());
            }
            set_opacity(&mut s, id, 50);
            if refused {
                refuses(&mut s, FLATTEN, json!({"ids": [id.0]}), FLATTEN_ERROR, &case);
            } else {
                let out = s.execute(FLATTEN, &json!({"ids": [id.0]})).unwrap_or_else(|e| panic!("{case}: {e}"));
                assert!(out["vector"].as_u64().unwrap() > 0, "{case}: {out}");
            }
        }
    }
}

/// Convert All Strokes to Outlines puts outlines in the place of an opaque path and its effects. A
/// hidden path and one in a group at 0% opacity keep their strokes instead.
#[test]
fn flatten_transparency_outlines_strokes_only_without_dropping_an_effect() {
    for hidden in [true, false] {
        let mut s = session();
        let id = rect(&mut s, 20);
        add_effect(&mut s, id, missing_plugin());
        refuses(&mut s, FLATTEN, json!({"ids": [id.0], "strokesToOutlines": true}), FLATTEN_ERROR, "strokes");

        let other = rect(&mut s, 120);
        select(&mut s, &[id, other]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        let ids = if hidden { vec![group.0] } else { vec![id.0, other.0] };
        if hidden {
            edit(&mut s, id, |n| n.visible = false);
        } else {
            edit(&mut s, group, |n| n.opacity = 0.0);
            // A fill of a group around them paints their shapes. A random effect on the fill keeps it from
            // becoming paths, so it would paint the outlines.
            select(&mut s, &[group]);
            let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
            let mut fill = vectorcraft_doc::Appearance::basic(
                vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                vectorcraft_color::Paint::None,
                0.0,
            );
            let random = Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "random": true}), visible: true };
            fill.fill_mut().unwrap().effects.push(random);
            edit(&mut s, outer, |n| n.appearance = fill.into());
            refuses(&mut s, FLATTEN, json!({"ids": ids, "strokesToOutlines": true}), FLATTEN_ERROR, "in a painted group");
            edit(&mut s, outer, |n| n.opacity = 0.0);
        }
        let before = node(&s, id);
        s.execute(FLATTEN, &json!({"ids": ids, "strokesToOutlines": true})).unwrap();
        assert_eq!(node(&s, id), before, "hidden: {hidden}");
        assert!(s.doc().unwrap().doc.node(other).is_none(), "the other path is outlined");
    }
}

/// The fill of a group around a group at 0% opacity paints the shapes of the paths without their own
/// effects. Convert All Strokes to Outlines makes paths of that fill first, so a path in the group at 0%
/// opacity shows nowhere and keeps its strokes and its effect.
#[test]
fn flatten_transparency_makes_paths_of_a_group_fill_around_a_clear_path_with_an_incomplete_effect() {
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let (id, other) = (rect(&mut s, 20), rect(&mut s, 120));
    add_effect(&mut s, id, missing_plugin());
    select(&mut s, &[id, other]);
    let clear = id_of(&s.execute("object.group", &json!({})).unwrap());
    edit(&mut s, clear, |n| n.opacity = 0.0);
    select(&mut s, &[clear]);
    let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    edit(&mut s, outer, |n| n.appearance = vectorcraft_doc::Appearance::basic(red.clone(), Paint::None, 0.0).into());
    let before = node(&s, id);
    let shapes = [id, other].map(|id| node(&s, id).path_data().unwrap().bounds());

    let out = s.execute(FLATTEN, &json!({"ids": [id.0, other.0], "strokesToOutlines": true})).unwrap();

    assert!(out["warning"].is_null(), "{out}");
    assert_eq!(node(&s, id), before);
    assert!(s.doc().unwrap().doc.node(other).is_none(), "the other path is outlined");
    let outer = node(&s, outer);
    assert!(outer.appearance.items.is_empty(), "the group's fill is on paths");
    let mut painted = vec![];
    outer.walk(&mut |n| {
        if n.appearance.fill_paint() == red {
            painted.push(n.path_data().unwrap().bounds());
        }
    });
    assert_eq!(painted, shapes, "the fill has the shapes of the paths");
}

/// In a knockout group, a group at 0% opacity removes the art below it, so the effect of a path in it
/// counts, unless its opacity defines its knockout shape: it then draws and removes nothing, and the path
/// keeps its strokes.
#[test]
fn flatten_transparency_outlines_strokes_only_where_a_clear_group_knocks_out() {
    for opacity_shapes in [false, true] {
        let mut s = session();
        let (id, other) = (rect(&mut s, 20), rect(&mut s, 120));
        add_effect(&mut s, id, missing_plugin());
        select(&mut s, &[id, other]);
        let clear = id_of(&s.execute("object.group", &json!({})).unwrap());
        edit(&mut s, clear, |n| (n.opacity, n.knockout_shape) = (0.0, opacity_shapes));
        select(&mut s, &[clear]);
        let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
        edit(&mut s, outer, |n| n.knockout = vectorcraft_doc::Knockout::On);

        let params = json!({"ids": [id.0, other.0], "strokesToOutlines": true});
        if opacity_shapes {
            let before = node(&s, id);
            s.execute(FLATTEN, &params).unwrap();
            assert_eq!(node(&s, id), before);
            assert!(s.doc().unwrap().doc.node(other).is_none(), "the other path is outlined");
        } else {
            refuses(&mut s, FLATTEN, params, FLATTEN_ERROR, "a group that knocks out");
        }
    }
}

/// Crop Marks stay where the canvas draws them around a hidden member whose effect can't be applied: the
/// marks go around the hidden members of a group too.
#[test]
fn flatten_transparency_keeps_crop_marks_around_a_hidden_member_with_an_incomplete_effect() {
    let flat_bounds = |incomplete: bool| {
        let mut s = session();
        let (shown, hidden) = (rect(&mut s, 20), rect(&mut s, 120));
        if incomplete {
            add_effect(&mut s, hidden, missing_plugin());
        }
        edit(&mut s, hidden, |n| n.visible = false);
        select(&mut s, &[shown, hidden]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("effect.apply", &json!({"ids": [group.0], "effect": "cropMarks", "params": {}, "item": null})).unwrap();
        set_opacity(&mut s, group, 50);
        s.execute(FLATTEN, &json!({"ids": [group.0]})).unwrap();
        s.doc().unwrap().doc.layers[0].visual_bounds().unwrap()
    };
    let (expected, bounds) = (flat_bounds(false), flat_bounds(true));
    assert!(expected.x1 > 140.0, "the marks go around the hidden member: {expected:?}");
    let far = [bounds.x0 - expected.x0, bounds.y0 - expected.y0, bounds.x1 - expected.x1, bounds.y1 - expected.y1];
    assert!(far.iter().all(|d| d.abs() < 1e-6), "{bounds:?} instead of {expected:?}");
}

/// An opaque object that nothing see-through reaches is not flattened: it keeps its effect, and the
/// other objects flatten.
#[test]
fn flatten_transparency_leaves_an_opaque_object_with_an_incomplete_effect() {
    let mut s = session();
    let (kept, flattened) = (rect(&mut s, 20), rect(&mut s, 120));
    add_effect(&mut s, kept, missing_plugin());
    set_opacity(&mut s, flattened, 50);
    let before = node(&s, kept);

    let out = s.execute(FLATTEN, &json!({"ids": [kept.0, flattened.0]})).unwrap();

    assert!(out["vector"].as_u64().unwrap() > 0, "{out}");
    assert_eq!(node(&s, kept), before);
    assert!(s.doc().unwrap().doc.node(flattened).is_none_or(|n| n.opacity == 1.0));
}

/// Convert All Text to Outlines keeps the effects of flat type on its outlines, and refuses type in
/// perspective, whose outlines are drawn with its effects. Hidden type in perspective stays type, and
/// so does type in perspective in a group at 0% opacity.
#[test]
fn flatten_transparency_outlines_type_only_without_dropping_its_effect() {
    for (projected, hidden) in [(false, false), (true, true), (true, false)] {
        let (mut s, _) = crate::tests_persp_select::persp_session();
        let id = id_of(&s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap());
        if projected {
            s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        }
        add_effect(&mut s, id, missing_plugin());
        let params = json!({"ids": [id.0], "textToOutlines": true});
        if projected {
            refuses(&mut s, FLATTEN, params, FLATTEN_ERROR, "type in perspective");

            let other = id_of(&s.execute("text.create", &json!({"x": 430, "y": 500, "text": "B", "size": 48})).unwrap());
            select(&mut s, &[id, other]);
            let group = id_of(&s.execute("object.group", &json!({})).unwrap());
            let ids = if hidden { vec![group.0] } else { vec![id.0, other.0] };
            if hidden {
                edit(&mut s, id, |n| n.visible = false);
            } else {
                edit(&mut s, group, |n| n.opacity = 0.0);
            }
            let before = node(&s, id);
            s.execute(FLATTEN, &json!({"ids": ids, "textToOutlines": true})).unwrap();
            assert_eq!(node(&s, id), before, "hidden: {hidden}");
            assert!(s.doc().unwrap().doc.node(other).is_none(), "the other type is outlined");
        } else {
            s.execute(FLATTEN, &params).unwrap();
            let mut keeps = false;
            s.doc().unwrap().doc.walk(|n| {
                assert!(!matches!(n.kind, NodeKind::Text(_)), "the type is outlined");
                keeps |= n.appearance.effects.contains(&missing_plugin());
            });
            assert!(keeps, "the outlines keep the effect");
        }
    }
}

/// When all the clipped art is hidden, Convert All Text to Outlines counts an incomplete effect on
/// clipping type that paints. At 0% opacity its paint does not count.
#[test]
fn flatten_transparency_counts_paint_on_clipping_type_when_outlining_it() {
    use vectorcraft_color::{Color, Paint};

    for fill in [true, false] {
        let mut s = session();
        let art = rect(&mut s, 20);
        let text = id_of(&s.execute("text.create", &json!({"x": 20, "y": 40, "text": "O", "size": 24})).unwrap());
        let group = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [art.0, text.0]})).unwrap());
        edit(&mut s, art, |n| n.visible = false);
        edit(&mut s, text, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("a text clipping path") };
            for run in &mut t.runs {
                if fill {
                    run.style.fill = Paint::solid(Color::BLACK);
                } else {
                    run.style.stroke = Paint::solid(Color::BLACK);
                    run.style.stroke_width = 2.0;
                }
            }
            n.appearance.effects.push(missing_plugin());
        });
        let params = json!({"ids": [group.0], "textToOutlines": true});
        refuses(&mut s, FLATTEN, params.clone(), FLATTEN_ERROR, if fill { "fill" } else { "stroke" });

        edit(&mut s, text, |n| n.opacity = 0.0);
        s.execute(FLATTEN, &params).unwrap();
    }
}

/// Convert All Text to Outlines puts the art drawn for a symbol instance in the place of the instance
/// when it opens the placed file that holds it.
#[test]
fn flatten_transparency_refuses_an_incomplete_effect_of_an_instance_in_a_placed_file_it_opens() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Appearance;

    let dir = crate::tests_links::Folder::new("flatten-incomplete-instance");
    for incomplete in [false, true] {
        let mut file = session();
        let square = rect(&mut file, 20);
        if incomplete {
            add_effect(&mut file, square, missing_plugin());
        }
        select(&mut file, &[square]);
        let envelope = id_of(&file.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap());
        file.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
        let text = id_of(&file.execute("text.create", &json!({"x": 20, "y": 90, "text": "AB", "size": 24})).unwrap());
        select(&mut file, &[envelope, text]);
        let instance = id_of(&file.execute("symbol.new", &json!({"name": "Label"})).unwrap());
        edit(&mut file, instance, |n| {
            *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
            n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
        });
        let path = dir.file(&format!("label-{incomplete}.vectorcraft"));
        crate::tests_links::write(&path, &vectorcraft_format::save_file(&file.doc().unwrap().doc));

        let mut s = session();
        let placed = s.execute("file.place", &json!({"path": path, "at": [100, 100]})).unwrap()["ids"][0].clone();
        let params = json!({"ids": [placed], "textToOutlines": true});
        if incomplete {
            refuses(&mut s, FLATTEN, params, FLATTEN_ERROR, "instance");
        } else {
            s.execute(FLATTEN, &params).unwrap();
            s.doc().unwrap().doc.walk(|n| assert!(!matches!(n.kind, NodeKind::PlacedDocument(_)), "the file is opened"));
        }
    }
}

/// An envelope of type in a clipping path becomes the region it clips to, without its effects, also
/// when the type has an inline graphic.
#[test]
fn flatten_transparency_refuses_an_incomplete_effect_of_an_envelope_of_type_that_clips() {
    let mut s = session();
    let dot = rect(&mut s, 20);
    select(&mut s, &[dot]);
    s.execute("symbol.new", &json!({"name": "Dot"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x": 20, "y": 60, "text": "AB", "size": 24})).unwrap());
    s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Dot"})).unwrap();
    select(&mut s, &[text]);
    let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap());
    let art = rect(&mut s, 20);
    select(&mut s, &[envelope, art]);
    let mask = id_of(&s.execute("object.group", &json!({})).unwrap());
    // Make Clipping Mask takes no envelope, which a file can hold as a clipping path.
    edit(&mut s, mask, |n| n.set_clips(true));
    edit(&mut s, envelope, |n| n.set_clipping_path(true));
    add_effect(&mut s, envelope, missing_plugin());
    let params = json!({"ids": [mask.0], "textToOutlines": true});
    refuses(&mut s, FLATTEN, params.clone(), FLATTEN_ERROR, "envelope");
    edit(&mut s, envelope, |n| n.visible = false);
    refuses(&mut s, FLATTEN, params.clone(), FLATTEN_ERROR, "hidden envelope");

    edit(&mut s, envelope, |n| {
        n.visible = true;
        n.appearance.effects.clear();
    });
    s.execute(FLATTEN, &params).unwrap();
    assert!(s.doc().unwrap().doc.node(envelope).is_none_or(|n| n.path_data().is_some()), "the envelope is outlined");
}

const RASTERIZE: &str = "object.rasterize";
const RASTERIZE_ERROR: &str = "Rasterize: a geometry effect could not be applied in full";

/// Rasterizes object `id`, which an image then replaces.
fn rasterizes(s: &mut Session, id: NodeId, case: &str) {
    let out = s.execute(RASTERIZE, &json!({"ids": [id.0], "ppi": 72})).unwrap();
    let image = NodeId(out["imageId"].as_u64().unwrap());
    assert!(matches!(node(s, image).kind, NodeKind::Image(_)), "{case}: {out}");
    assert!(s.doc().unwrap().doc.node(id).is_none(), "{case}: the image replaces the object");
}

/// Rasterize changes nothing when an object of any kind has an effect that fails, from the selection
/// too, or a path has one that stops short. The object rasterizes once the effect is hidden.
#[test]
fn rasterize_refuses_each_kind_of_object_with_an_incomplete_effect() {
    for (kind, effect) in [
        ("path", missing_plugin()),
        ("path", copies_out_of_reach(json!({}))),
        ("compound path", missing_plugin()),
        ("group", missing_plugin()),
        ("type", missing_plugin()),
        ("symbol instance", missing_plugin()),
    ] {
        let case = format!("{kind}, {}", effect.id);
        let mut s = session();
        let id = object(&mut s, kind);
        add_effect(&mut s, id, effect);
        // Only the artboard's part, as an image of all the copies would be too large.
        let area = [0, 0, 200, 200];
        refuses(&mut s, RASTERIZE, json!({"ids": [id.0], "ppi": 72, "clipBounds": area}), RASTERIZE_ERROR, &case);
        select(&mut s, &[id]);
        refuses(&mut s, RASTERIZE, json!({"ppi": 72, "clipBounds": area}), RASTERIZE_ERROR, &case);

        edit(&mut s, id, |n| n.appearance.effects.last_mut().unwrap().visible = false);
        rasterizes(&mut s, id, &case);
    }
}

/// The image draws a selected object that is hidden, so its effect counts.
#[test]
fn rasterize_refuses_an_incomplete_effect_of_a_hidden_selected_object() {
    let mut s = session();
    let id = rect(&mut s, 20);
    add_effect(&mut s, id, missing_plugin());
    select(&mut s, &[id]);
    edit(&mut s, id, |n| n.visible = false);
    refuses(&mut s, RASTERIZE, json!({"ppi": 72}), RASTERIZE_ERROR, "hidden object");
}

/// The CMYK image of a CMYK document needs whole effects as well.
#[test]
fn rasterize_refuses_an_incomplete_effect_in_a_cmyk_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let id = rect(&mut s, 20);
    add_effect(&mut s, id, missing_plugin());
    refuses(&mut s, RASTERIZE, json!({"ids": [id.0], "ppi": 72}), RASTERIZE_ERROR, "CMYK");
}

/// An effect in the art that an object draws from elsewhere counts: a member of a group, a fill, the
/// art of a symbol, the tile of a pattern and an opacity mask. A member that is hidden or at 0% opacity
/// counts only where it still removes the art below it, in a knockout group. A fill at 0% opacity does
/// not count either.
#[test]
fn rasterize_refuses_an_incomplete_effect_in_the_art_of_an_object() {
    use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};

    for (case, refused) in [
        ("member", true),
        ("hidden member", false),
        ("clear member", false),
        ("clear member of a knockout group", true),
        ("fill", true),
        ("clear fill", false),
        ("symbol", true),
        ("pattern", true),
        ("mask", true),
    ] {
        let mut s = session();
        let (shown, inner) = (rect(&mut s, 20), rect(&mut s, 30));
        add_effect(&mut s, inner, missing_plugin());
        let id = match case {
            "fill" | "clear fill" => {
                let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                let opacity = if case == "fill" { 1.0 } else { 0.0 };
                let row = FillLayer { opacity, effects: vec![missing_plugin()], ..FillLayer::new(paint) };
                edit(&mut s, shown, |n| n.appearance.items.push(AppearanceItem::Fill(row)));
                shown
            }
            "symbol" => {
                select(&mut s, &[inner]);
                s.execute("symbol.new", &json!({"name": "Square"})).unwrap();
                id_of(&s.execute("symbol.place", &json!({"name": "Square", "x": 100, "y": 100})).unwrap())
            }
            "pattern" => {
                s.execute("object.pattern.make", &json!({"ids": [inner.0], "name": "Tiles", "edit": false})).unwrap();
                s.execute("paint.setFill", &json!({"ids": [shown.0], "swatch": "Tiles"})).unwrap();
                shown
            }
            "mask" => {
                s.execute("transparency.makeOpacityMask", &json!({"ids": [shown.0, inner.0]})).unwrap();
                shown
            }
            _ => {
                select(&mut s, &[shown, inner]);
                let group = id_of(&s.execute("object.group", &json!({})).unwrap());
                edit(&mut s, inner, |n| {
                    n.visible = case != "hidden member";
                    n.opacity = if case.starts_with("clear") { 0.0 } else { 1.0 };
                });
                if case.ends_with("knockout group") {
                    edit(&mut s, group, |n| n.knockout = vectorcraft_doc::Knockout::On);
                }
                group
            }
        };
        if refused {
            refuses(&mut s, RASTERIZE, json!({"ids": [id.0], "ppi": 72}), RASTERIZE_ERROR, case);
        } else {
            rasterizes(&mut s, id, case);
        }
    }
}

/// Art at 0% opacity gives a blank image whatever its effects do, but Create Clipping Mask still clips
/// to its shape: an effect of a clear object, or of a clear member of a group, then counts.
#[test]
fn rasterize_refuses_an_incomplete_effect_of_clear_art_only_with_a_clipping_mask() {
    for grouped in [false, true] {
        let mut s = session();
        let (other, clear) = (rect(&mut s, 20), rect(&mut s, 60));
        add_effect(&mut s, clear, missing_plugin());
        edit(&mut s, clear, |n| n.opacity = 0.0);
        let id = if grouped {
            select(&mut s, &[other, clear]);
            id_of(&s.execute("object.group", &json!({})).unwrap())
        } else {
            clear
        };
        let case = format!("grouped: {grouped}");
        let params = json!({"ids": [id.0], "ppi": 72, "clippingMask": true});
        refuses(&mut s, RASTERIZE, params, RASTERIZE_ERROR, &case);
        rasterizes(&mut s, id, &case);
    }
}

/// A clear fill in an opacity mask contributes neither to the pixels nor to the clipping outline.
#[test]
fn rasterize_with_a_clipping_mask_allows_an_incomplete_effect_of_a_clear_opacity_mask_fill() {
    use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};

    let mut s = session();
    let (art, mask) = (rect(&mut s, 20), rect(&mut s, 30));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let row = FillLayer { opacity: 0.0, effects: vec![missing_plugin()], ..FillLayer::new(paint) };
    edit(&mut s, mask, |n| n.appearance.items.push(AppearanceItem::Fill(row)));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art.0, mask.0]})).unwrap();

    let out = s.execute(RASTERIZE, &json!({"ids": [art.0], "ppi": 72, "clippingMask": true})).unwrap();
    let image = NodeId(out["imageId"].as_u64().unwrap());
    assert!(matches!(node(&s, id_of(&out)).kind, NodeKind::Group { clip: true, .. }), "{out}");
    assert!(matches!(node(&s, image).kind, NodeKind::Image(_)), "{out}");
}

/// On a page that is a knockout group, an object at 0% opacity removes the art below it, so its effect
/// counts. It removes nothing when its knockout shape follows its opacity.
#[test]
fn rasterize_refuses_an_incomplete_effect_of_clear_art_on_a_knockout_page() {
    let mut s = session();
    let (shown, clear) = (rect(&mut s, 20), rect(&mut s, 30));
    add_effect(&mut s, clear, missing_plugin());
    edit(&mut s, clear, |n| n.opacity = 0.0);
    page_knockout(&mut s);
    let params = json!({"ids": [shown.0, clear.0], "ppi": 72});
    refuses(&mut s, RASTERIZE, params.clone(), RASTERIZE_ERROR, "knockout page");
    edit(&mut s, clear, |n| n.knockout_shape = true);
    s.execute(RASTERIZE, &params).unwrap();
}

/// A clipping path clips by the shapes its fills' effects give, also where a fill paints nothing.
#[test]
fn rasterize_refuses_an_incomplete_effect_of_an_unpainted_fill_of_a_clipping_path() {
    use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};

    let mut s = session();
    let (art, clip) = (rect(&mut s, 20), rect(&mut s, 30));
    let group = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [art.0, clip.0]})).unwrap());
    let row = FillLayer { effects: vec![missing_plugin()], ..FillLayer::new(vectorcraft_color::Paint::None) };
    edit(&mut s, clip, |n| n.appearance.items = vec![AppearanceItem::Fill(row)]);
    refuses(&mut s, RASTERIZE, json!({"ids": [group.0], "ppi": 72}), RASTERIZE_ERROR, "clipping path");

    edit(&mut s, clip, |n| n.appearance.items.clear());
    rasterizes(&mut s, group, "clipping path without the fill");
}

/// An effect that can't be applied in clear art does not change what the image covers, nor the part of
/// the art that `clipBounds` can ask for.
#[test]
fn rasterize_covers_clear_art_with_an_incomplete_effect() {
    let image = |incomplete: bool, clip: Value| {
        let mut s = session();
        let (shown, clear) = (rect(&mut s, 20), rect(&mut s, 120));
        if incomplete {
            add_effect(&mut s, clear, missing_plugin());
        }
        edit(&mut s, clear, |n| n.opacity = 0.0);
        let mut params = json!({"ids": [shown.0, clear.0], "ppi": 72});
        params.as_object_mut().unwrap().extend(clip.as_object().unwrap().clone());
        let out = s.execute(RASTERIZE, &params).unwrap();
        (out["width"].clone(), out["height"].clone())
    };
    for clip in [json!({}), json!({"clipBounds": [125, 25, 135, 35]})] {
        assert_eq!(image(true, clip.clone()), image(false, clip.clone()), "{clip}");
    }
}

const HALFTONE: &str = "object.vectorHalftone";
const HALFTONE_ERROR: &str = "Vector Halftone: a geometry effect could not be applied in full";

/// Makes object `id` into dots, which then replace it.
fn halftones(s: &mut Session, id: NodeId, params: Value, case: &str) {
    select(s, &[id]);
    let out = s.execute(HALFTONE, &params).unwrap();
    assert!(out["dots"].as_u64().unwrap() > 0, "{case}: {out}");
    assert!(s.doc().unwrap().doc.node(id).is_none(), "{case}: the dots replace the object");
}

/// Vector Halftone changes nothing when a path, compound path, group, type or symbol instance has an
/// effect that fails, with mono and CMYK screens. The object becomes dots once the effect is hidden.
#[test]
fn vector_halftone_refuses_each_kind_of_object_with_an_incomplete_effect() {
    for kind in ["path", "compound path", "group", "type", "symbol instance"] {
        for mode in ["mono", "cmyk"] {
            let case = format!("{kind}, {mode}");
            let mut s = session();
            let id = object(&mut s, kind);
            add_effect(&mut s, id, missing_plugin());
            select(&mut s, &[id]);
            refuses(&mut s, HALFTONE, json!({"mode": mode}), HALFTONE_ERROR, &case);

            edit(&mut s, id, |n| n.appearance.effects.last_mut().unwrap().visible = false);
            halftones(&mut s, id, json!({"mode": mode}), &case);
        }
    }
}

/// An effect in the art that an object draws from elsewhere counts, and one of a hidden member does
/// not. A member or fill at 0% opacity counts only with Clip to Art, whose outline takes in its shape.
#[test]
fn vector_halftone_refuses_an_incomplete_effect_in_the_art_of_an_object() {
    use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};

    for (case, clip, refused) in [
        ("member", false, true),
        ("hidden member", false, false),
        ("hidden member", true, false),
        ("clear member", false, false),
        ("clear member", true, true),
        ("clear fill", false, false),
        ("clear fill", true, true),
        ("symbol", true, true),
        ("pattern", true, true),
        ("mask", true, true),
    ] {
        let mut s = session();
        let (shown, inner) = (rect(&mut s, 20), rect(&mut s, 30));
        let id = match case {
            "clear fill" => {
                let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                let row = FillLayer { opacity: 0.0, effects: vec![missing_plugin()], ..FillLayer::new(paint) };
                edit(&mut s, shown, |n| n.appearance.items.push(AppearanceItem::Fill(row)));
                shown
            }
            "symbol" => {
                add_effect(&mut s, inner, missing_plugin());
                select(&mut s, &[inner]);
                s.execute("symbol.new", &json!({"name": "Square"})).unwrap();
                id_of(&s.execute("symbol.place", &json!({"name": "Square", "x": 100, "y": 100})).unwrap())
            }
            "pattern" => {
                add_effect(&mut s, inner, missing_plugin());
                s.execute("object.pattern.make", &json!({"ids": [inner.0], "name": "Tiles", "edit": false})).unwrap();
                s.execute("paint.setFill", &json!({"ids": [shown.0], "swatch": "Tiles"})).unwrap();
                shown
            }
            "mask" => {
                add_effect(&mut s, inner, missing_plugin());
                s.execute("transparency.makeOpacityMask", &json!({"ids": [shown.0, inner.0]})).unwrap();
                shown
            }
            _ => {
                select(&mut s, &[shown, inner]);
                let group = id_of(&s.execute("object.group", &json!({})).unwrap());
                edit(&mut s, inner, |n| {
                    n.appearance.effects.push(missing_plugin());
                    n.visible = case != "hidden member";
                    n.opacity = if case == "clear member" { 0.0 } else { 1.0 };
                });
                group
            }
        };
        let (params, case) = (json!({"clip": clip}), format!("{case}, clip: {clip}"));
        if refused {
            select(&mut s, &[id]);
            refuses(&mut s, HALFTONE, params, HALFTONE_ERROR, &case);
        } else {
            halftones(&mut s, id, params, &case);
        }
    }
}

/// With Keep Original the object stays with its effect, so its dots are made of what the canvas draws,
/// with a warning.
#[test]
fn vector_halftone_beside_the_original_warns_of_an_incomplete_effect() {
    let mut s = session();
    // The group reaches from 20 to 70 and draws from 80 to 130, over the area of the selection.
    let id = object(&mut s, "group");
    let far = rect(&mut s, 160);
    add_effect(&mut s, id, missing_plugin());
    add_effect(&mut s, id, Effect { id: "distort.transform".into(), params: json!({"moveH": 60}), visible: true });
    let before = node(&s, id);
    select(&mut s, &[id, far]);
    let out = s.execute(HALFTONE, &json!({"keepOriginal": true})).unwrap();
    assert!(out["dots"].as_u64().unwrap() > 0, "{out}");
    assert_eq!(out["warningDetails"], json!(["the dots were made with a geometry effect that could not be applied in full"]));
    assert_eq!(node(&s, id), before);
    // The canvas still applies the Transform effect after the one that is missing.
    let dots = node(&s, id_of(&out)).geometric_bounds().unwrap();
    assert!((75.0..85.0).contains(&dots.x0), "{dots:?}");

    edit(&mut s, id, |n| n.appearance.effects[0].visible = false);
    select(&mut s, &[id, far]);
    let out = s.execute(HALFTONE, &json!({"keepOriginal": true})).unwrap();
    assert_eq!(out.get("warning"), None, "{out}");
}
