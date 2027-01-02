use std::collections::BTreeSet;

use craft::ui::dialog::StackDialog;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};

use super::tests_support::*;
use super::*;
use crate::dialogs::action_step::KEY;

include!("../../tests/support/panels/actions/tests_dialogs.rs");

#[test]
fn a_set_keeps_its_dialogs_in_its_file_and_in_the_preferences() {
    let (mut app, _) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    let file = set_file(&app, 0);
    assert_eq!(serde_json::from_str::<Value>(&file).unwrap()["version"], json!(11), "older versions must refuse the file");
    assert_eq!(files::read_set(&file, "Moves").unwrap().1[0].dialogs, BTreeSet::from([1]));
    let kept = model::prefs::deserialize(saved_sets(&app)).unwrap();
    assert_eq!(kept.action(0).unwrap().dialogs, BTreeSet::from([1]));
    step_dialog(&mut app, 1, false);
    assert_eq!(serde_json::from_str::<Value>(&set_file(&app, 0)).unwrap()["version"], json!(1), "a set with no dialog on stays version 1");
}

#[test]
fn a_dialog_that_would_make_the_set_too_large_to_load_stays_off() {
    let (mut app, _) = app_with_three_moves();
    let sized = |note: usize| action("Big", &[("object.move", json!({"dx": 1, "dy": 0})), ("document.note", json!({"s": "x".repeat(note)}))]);
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Big", vec![sized(0)]);
    let room = files::MAX_SET_FILE - set_file(&app, 0).len();
    edit_set(&mut app, 0, |actions| *actions = vec![sized(room)]);
    assert_eq!(set_file(&app, 0).len(), files::MAX_SET_FILE);
    let params = json!({"set": 0, "action": 0, "step": 0, "dialog": true});
    assert_eq!(app.run(STEP_DIALOGS, params).unwrap_err(), "the action set would be larger than 8 MiB");
    assert_eq!(dialogs(&app, 0), [BTreeSet::new()]);
}

#[test]
fn accelerated_playback_waits_for_the_dialog_and_plays_its_values() {
    let (mut app, x) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    let before = undo_steps(&app);
    let r = play_first(&mut app);
    assert_eq!((&r["pending"], &r["atDialog"]), (&json!(2), &json!(true)), "{r}");
    assert_eq!(x(&app), 1.0, "only the step before the dialog played");
    assert_eq!(open_kind(&app).as_deref(), Some(KEY));
    assert_eq!(shown(&app, "dx"), Some(2.0), "the dialog opens with the recorded value");
    assert_eq!(frame(&mut app, 0.0), None, "the playback waits for the person");
    assert_eq!(x(&app), 1.0);
    assert!(app.run(CONTINUE_PLAYBACK, json!({})).is_err(), "no stop holds the playback");

    set_dialog::<HostedParamDialog>(&mut app, "dx", json!(20));
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    assert_eq!(x(&app), 25.0, "the step played with 20 in place of 2, and the step after it played");
    assert!(app.ui.action_playing.is_none());
    assert_eq!(open_kind(&app), None);
    assert_eq!(undo_steps(&app) - before, 3, "the steps before the dialog, its own step and the steps after it");
    assert_eq!(set_actions(&app, 0)[0].steps[1].params["dx"], json!(2), "the recorded step keeps its value");
}

/// What the open step dialog's Apply to Fills and Strokes box holds; none without the box.
fn on_art_box(app: &VectorcraftApp) -> Option<Value> {
    let fields = app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.json_fields()));
    fields.expect("the step's dialog is open").get("onArt").cloned()
}

/// The dialog of a recorded Convert to Shape shows the option the step plays with, off for a step saved without it,
/// and the effect takes what the box shows at OK. For a group the dialog has no box.
#[test]
fn an_effect_steps_dialog_has_the_on_art_box_for_a_path() {
    let effect = "convertToShape.ellipse";
    for (extra, opens) in
        [(json!({}), false), (json!({"defaultOnArt": true}), true), (json!({"defaultOnArt": true, "params": {"onArt": false}}), false)]
    {
        let (mut app, _) = app_with_three_moves();
        let path = app.session.active().unwrap().selection.objects[0];
        let mut params = json!({"effect": effect, "item": null});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        edit_set(&mut app, 0, |actions| *actions = vec![action("Shape", &[("effect.apply", params.clone())])]);
        step_dialog(&mut app, 0, true);
        play_first(&mut app);
        assert_eq!(on_art_box(&app), Some(json!(opens)), "{extra}");
        set_dialog::<HostedParamDialog>(&mut app, "onArt", json!(!opens));
        confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
        let applied = app.session.active().unwrap().doc.node(path).unwrap().appearance.effects[0].params.clone();
        assert_eq!(applied["onArt"], json!(!opens), "{extra}");

        if extra.get("params").is_none() {
            app.run("object.group", json!({"ids": [path.0]})).unwrap();
            play_first(&mut app);
            assert_eq!(on_art_box(&app), None, "{extra} on a group");
        }
    }
}

/// A step saved with an `onArt` or `defaultOnArt` that is not true or false has no box.
#[test]
fn an_effect_steps_dialog_omits_the_box_for_an_invalid_on_art_switch() {
    for extra in [json!({"params": {"onArt": 1}}), json!({"defaultOnArt": "true"})] {
        let (mut app, _) = app_with_three_moves();
        let mut params = json!({"effect": "convertToShape.ellipse", "item": null});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        edit_set(&mut app, 0, |actions| *actions = vec![action("Shape", &[("effect.apply", params)])]);
        step_dialog(&mut app, 0, true);

        play_first(&mut app);
        assert_eq!(on_art_box(&app), None, "{extra}");
    }
}

/// The box follows the object that an earlier step of this playback made, in place of the recorded id.
#[test]
fn an_effect_steps_dialog_has_the_on_art_box_for_art_made_in_playback() {
    let (mut app, _) = app_with_three_moves();
    let steps = [
        ("shape.rectangle", json!({"x": 50, "y": 10, "width": 20, "height": 20, "madeArt": ["rectangle"]})),
        ("effect.apply", json!({"effect": "convertToShape.ellipse", "ids": [u64::MAX], "pickedArt": {"/ids/0": "rectangle:0/1"}, "item": null})),
    ];
    edit_set(&mut app, 0, |actions| *actions = vec![action("Shape", &steps)]);
    step_dialog(&mut app, 1, true);

    play_first(&mut app);
    assert_eq!(on_art_box(&app), Some(json!(false)));
}

#[test]
fn a_step_that_fails_keeps_its_dialog_open_and_can_be_tried_again() {
    let (mut app, x) = app_with_three_moves();
    let selected = app.session.active().unwrap().selection.objects[0].0;
    step_dialog(&mut app, 1, true);
    play_first(&mut app);
    app.run("select.set", json!({"ids": []})).unwrap();
    assert_names_step(&confirm_dialog::<HostedParamDialog>(&mut app).unwrap_err(), 2, "object.move");
    assert_eq!(open_kind(&app).as_deref(), Some(KEY));
    assert!(app.ui.action_playing.is_some());
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    assert_eq!(x(&app), 7.0);
}

/// A color picked in a step's dialog plays as the numbers that show as it in the document's RGB space at OK, also when
/// the document got another profile after the dialog opened. A color that was not picked plays with its recorded numbers.
#[test]
fn a_color_picked_in_a_steps_dialog_plays_through_the_profile_the_document_has_at_ok() {
    use vectorcraft_color::{Color, cms};

    if !crate::testing::in_own_process(
        "panels::actions::tests_dialogs::a_color_picked_in_a_steps_dialog_plays_through_the_profile_the_document_has_at_ok",
    ) {
        return;
    }
    // The fill after the step plays with `picked` in its dialog, and the color that the fill shows as.
    let played = |recorded: &Value, picked: Option<Value>| {
        let (mut app, _) = app_with_three_moves();
        let path = app.session.active().unwrap().selection.objects[0];
        edit_set(&mut app, 0, |actions| *actions = vec![action("Fill", &[("paint.setFill", json!({"color": recorded}))])]);
        step_dialog(&mut app, 0, true);
        play_first(&mut app);
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        if let Some(rgb) = picked {
            set_dialog::<HostedParamDialog>(&mut app, "color", rgb);
        }
        confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
        let fill = app.session.active().unwrap().doc.node(path).unwrap().appearance.fill_paint().color().unwrap();
        (fill, fill.to_rgba8(1.0))
    };
    for (recorded, numbers) in [(json!([0.5, 0.25, 0.75]), Color::rgb(0.5, 0.25, 0.75)), (json!("#8040c0"), Color::from_hex("#8040c0").unwrap())] {
        assert_eq!(played(&recorded, None).0, numbers);
        let (_, [r, g, b, _]) = played(&recorded, Some(json!([0.2, 0.4, 0.6])));
        let apart = r.abs_diff(0x33).max(g.abs_diff(0x66)).max(b.abs_diff(0x99));
        assert!(apart <= 2, "{recorded}: the fill shows as {r}, {g}, {b}");
    }
}

#[test]
fn transform_action_step_dialog_applies_picked_above_and_below() {
    for order in ["above", "below"] {
        let mut app = new_app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let node = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.ui.actions = ActionList::new();
        push_set(
            &mut app,
            "Transform",
            vec![action("Apply", &[("effect.apply", json!({"effect": "distort.transform", "params": {"copies": 2, "moveH": 10}}))])],
        );
        step_dialog(&mut app, 0, true);
        let r = play_first(&mut app);
        assert_eq!(r["atDialog"], json!(true), "{order}: {r}");
        assert_eq!(open_kind(&app).as_deref(), Some(KEY));

        set_dialog::<HostedParamDialog>(&mut app, "stackOrder", json!(order));
        confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
        let stored = &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params;
        assert_eq!(stored.get("stackOrder"), Some(&json!(order)), "{order}: {stored}");
        assert!(stored.get(crate::dialogs::effect_rows::STACK_ORDER_CHOSEN).is_none(), "{order}: {stored}");
    }
}
