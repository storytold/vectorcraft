//! Load Actions… on the steps of an `.aia` action set that were recorded with values
//! ([`super::recorded`]). Every set here is written for the test, from the layout the engine's
//! `actionSet.read` module describes.

use craft::automation::actions::ActionStep;

use super::tests_support::*;
use super::*;

include!("../../tests/support/panels/actions/tests_recorded.rs");

/// Load Actions… brings in each step recorded with values that has a reader, found by its internal
/// name whatever its label, as the command and params that its values stand for. The set saves to
/// VectorCraft's own file and loads back the same.
#[test]
fn recorded_steps_come_in_with_their_values() {
    let full_stroke = vec![
        measure("wdth", "2.5", POINTS),
        choice("cap.", 2),
        choice("join", 1),
        real("mter", "4.0"),
        choice("algn", 2),
        whole("dlen", 0),
        flag("dadj", 1),
        text("ahd1", "[None]"),
        text("ahd2", "[なし]"),
        real("asc1", "100.0"),
        real("asc2", "100.0"),
        choice("ahal", 0),
    ];
    let full_stroke_params = json!({
        "weight": 2.5, "cap": "square", "join": "round", "miterLimit": 4.0, "align": "outside", "dash": null,
        "startArrow": null, "endArrow": null, "arrowAlign": "tip",
    });
    let cases: Vec<(&str, Vec<String>, &str, Value)> = vec![
        ("adobe_move", move_values("12.5", "-3", 1), "object.move", json!({"dx": 12.5, "dy": 3.0, "copy": true})),
        (
            "adobe_scale",
            scale_values(0, "50.0", "-150"),
            "object.scale",
            json!({
                "sx": 50.0, "sy": -150.0, "basis": "page", "pivot": "page", "strokes": true, "copy": false,
                "guideBox": true, "guideLines": true,
            }),
        ),
        ("ai_plugin_pathfinder", vec![choice("name", 0)], "object.pathfinder.unite", json!({})),
        ("ai_plugin_pathfinder", vec![choice("name", 3)], "object.pathfinder.minusFront", json!({})),
        ("ai_plugin_pathfinder", vec![choice("name", 9)], "object.pathfinder.crop", json!({})),
        ("ai_plugin_alignPalette", vec![choice("type", 1)], "object.align", json!({"horizontal": "left", "to": "auto"})),
        ("ai_plugin_alignPalette", vec![choice("type", 6)], "object.align", json!({"vertical": "bottom", "to": "auto"})),
        ("ai_plugin_expand", expand_values(1, 0, 1, 0), "object.expand", json!({"object": true, "fill": false, "stroke": true})),
        ("ai_plugin_changeCase", vec![choice("type", 3)], "type.changeCase", json!({"case": "sentence"})),
        ("ai_plugin_planetx", vec![choice("menu", 1)], "livePaint.make", json!({})),
        ("ai_plugin_planetx", vec![choice("menu", 4)], "livePaint.expand", json!({})),
        ("ai_plugin_Layer", vec![whole("muid", 18), text("name", "Shown")], "layer.clippingMask.toggle", json!({})),
        ("ai_plugin_liveblend", blend_values(5, 1000, 1), "object.blend.options", json!({"spacing": "steps", "steps": 1000, "orientation": "path"})),
        ("ai_plugin_transparency", vec![flag("clip", 0)], "transparency.setOpacityMask", json!({"clip": false})),
        ("ai_plugin_appearance", vec![choice("menu", 6)], "appearance.clear", json!({})),
        ("ai_release_compound_shape", vec![whole("rlse", 0)], "object.compoundShape.release", json!({})),
        ("ai_plugin_setStroke", vec![measure("wdth", "0", POINTS)], "stroke.set", json!({"weight": 0.0})),
        ("ai_plugin_setStroke", full_stroke, "stroke.set", full_stroke_params),
    ];
    let steps: Vec<Step> = cases.iter().enumerate().map(|(i, (name, values, ..))| (*name, ["", "Group"][i % 2], values.clone())).collect();
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": set_of(&steps) })).unwrap();
    assert_eq!((r["leftOut"].clone(), r["skipped"].clone()), (json!(0), json!([])));
    let expected: Vec<ActionStep> = cases.iter().map(|(.., command, params)| ActionStep::new(*command, params.clone())).collect();
    assert_eq!(set_actions(&app, 3)[0].steps, expected);

    let saved = set_file(&app, 3);
    app.run(LOAD_SET, json!({ "data": saved })).unwrap();
    assert_eq!(set_actions(&app, 4)[0].steps, expected, "the saved set");
}
