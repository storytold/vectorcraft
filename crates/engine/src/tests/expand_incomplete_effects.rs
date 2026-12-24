//! A geometry effect that can't be applied in full keeps its object: Expand Appearance, Expand,
//! Outline Stroke, Expand Envelope and the legacy `.ai` writer report it instead of dropping the
//! effect.

use serde_json::{Value, json};
use vectorcraft_doc::{Effect, Node, NodeKind};

use super::clip::{id_of, select};
use crate::*;

const APPEARANCE_ERROR: &str = "Expand Appearance: a geometry effect could not be applied in full";
const APPEARANCE_WARNING: &str = "Expand Appearance left some objects as they were because a geometry effect could not be applied in full";

/// The effect of a live-effect plug-in that is not installed.
fn missing_plugin() -> Effect {
    Effect { id: "plugin.test.engine.expandabsent".into(), params: json!({}), visible: true }
}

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

fn rect(s: &mut Session, x: i32) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 20, "height": 20})).unwrap())
}

/// A rectangle that Expand Appearance expands in full.
fn rect_with_offset(s: &mut Session) -> NodeId {
    let id = rect(s, 120);
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "path.offsetPath", "params": {"offset": 4}, "item": null})).unwrap();
    id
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

fn edit(s: &mut Session, id: NodeId, change: impl FnOnce(&mut Node)) {
    s.edit("Set up", |d, _| {
        change(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

fn add_effect(s: &mut Session, id: NodeId, effect: Effect) {
    edit(s, id, |n| n.appearance.effects.push(effect));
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

/// An object with a stroke too complex to outline and an effect that can't be applied is named
/// under both reasons.
#[test]
fn expand_appearance_gives_both_reasons_for_one_object() {
    let (mut s, kept) = crate::cmd::effectcmd::tests::path_with_a_missing_brush();
    add_effect(&mut s, kept, missing_plugin());
    let expanded = rect_with_offset(&mut s);
    let out = s.execute("effect.expandAppearance", &json!({"ids": [kept.0, expanded.0]})).unwrap();
    assert_eq!(out["warningDetails"], json!([crate::cmd::effectcmd::STROKES_LEFT, APPEARANCE_WARNING]));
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
