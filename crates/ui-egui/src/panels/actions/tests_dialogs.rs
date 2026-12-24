use std::collections::BTreeSet;

use craft::ui::dialog::StackDialog;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};

use super::tests_support::*;
use super::*;
use crate::dialogs::action_step::KEY;

/// Turns the dialog of step `step` of the first action on or off.
fn step_dialog(app: &mut VectorcraftApp, step: usize, on: bool) {
    app.run(STEP_DIALOGS, json!({"set": 0, "action": 0, "step": step, "dialog": on})).unwrap();
}

/// The steps whose dialog is on, of each action of set `set`.
fn dialogs(app: &VectorcraftApp, set: usize) -> Vec<BTreeSet<usize>> {
    set_actions(app, set).into_iter().map(|action| action.dialogs).collect()
}

/// Plays the first action → what `ui.action.play` returns.
fn play_first(app: &mut VectorcraftApp) -> Value {
    play(app, 0, 0).unwrap()
}

/// The number in `field` of the open step dialog.
fn shown(app: &VectorcraftApp, field: &str) -> Option<f64> {
    let fields = app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.json_fields()));
    fields.expect("the step's dialog is open")[field].as_f64()
}

#[test]
fn the_dialogs_of_a_set_an_action_and_a_step_turn_on_and_off() {
    let (mut app, _) = app_with_three_moves();
    let mixed = action("Mixed", &[("object.move", json!({"dx": 1, "dy": 0})), ("edit.copy", json!({})), (STOP_STEP, json!({"message": "Paint"}))]);
    app.ui.actions = ActionList::new();
    push_set(&mut app, "First", vec![mixed.clone(), action("Move", &[("object.move", json!({"dx": 2, "dy": 0}))])]);
    push_set(&mut app, "Second", vec![mixed]);

    let r = app.run(STEP_DIALOGS, json!({"set": 0, "action": 0, "dialog": true})).unwrap();
    assert_eq!(r, json!({"set": 0, "action": 0, "step": null, "dialog": true}));
    assert_eq!(dialogs(&app, 0), [BTreeSet::from([0]), BTreeSet::new()], "only the action's step with a dialog changes");
    app.run(STEP_DIALOGS, json!({"set": 0, "dialog": true})).unwrap();
    assert_eq!(dialogs(&app, 0), [BTreeSet::from([0]), BTreeSet::from([0])]);
    assert_eq!(dialogs(&app, 1), [BTreeSet::new()], "the other set keeps its dialogs");
    let on = app.ui.actions.revision();
    app.run(STEP_DIALOGS, json!({"set": 0, "dialog": true})).unwrap();
    assert_eq!(app.ui.actions.revision(), on, "turning on what is on changes nothing");
    app.run(STEP_DIALOGS, json!({"set": 0, "action": 1, "step": 0, "dialog": false})).unwrap();
    assert_eq!(dialogs(&app, 0), [BTreeSet::from([0]), BTreeSet::new()]);
}

#[test]
fn a_dialog_edit_that_names_nothing_to_change_is_an_error() {
    let (mut app, _) = app_with_a_view_step();
    push_set(&mut app, "Plain", vec![action("Copy", &[("edit.copy", json!({}))])]);
    let batch = json!({"commands": [{"command": "object.move", "params": {"dx": 1, "dy": 0}}], "requireSavePath": true});
    push_set(&mut app, "Batch", vec![action("Batch", &[("command.batch", batch)])]);
    push_set(&mut app, "3D", vec![action("Extrude", &[("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}}))])]);
    let before = app.ui.actions.revision();
    for (params, error) in [
        (json!({"set": 0, "action": 0, "step": 0}), "dialog must be true or false"),
        (json!({"set": 0, "action": 0, "step": 0, "dialog": 1}), "dialog must be true or false"),
        (json!({"dialog": true}), "no such action set"),
        (json!({"set": 9, "dialog": true}), "no such action set"),
        (json!({"set": 0, "action": 1, "dialog": true}), "no such action"),
        (json!({"set": 0, "action": 0, "step": 4, "dialog": true}), "no such action step"),
        (json!({"set": 0, "step": 0, "dialog": true}), "no such action step"),
        (json!({"set": 0, "action": 0, "step": 1, "dialog": true}), "the step has no dialog"),
        (json!({"set": 1, "action": 0, "step": 0, "dialog": true}), "the step has no dialog"),
        (json!({"set": 2, "action": 0, "step": 0, "dialog": true}), "the step has no dialog"),
        (json!({"set": 3, "action": 0, "step": 0, "dialog": true}), "the step has no dialog"),
        (json!({"set": 1, "action": 0, "dialog": true}), "no step here has a dialog"),
        (json!({"set": 1, "dialog": false}), "no step here has a dialog"),
    ] {
        assert_eq!(app.run(STEP_DIALOGS, params.clone()).unwrap_err(), error, "{params}");
    }
    assert_eq!(app.ui.actions.revision(), before, "a refused edit changes nothing");
}

/// A param that says which object a step acts on is not shown, so a step with no other value has no dialog.
#[test]
fn a_step_whose_params_only_name_objects_has_no_dialog() {
    let (mut app, _) = app_with_three_moves();
    let rectangle = json!({"x": 1, "y": 2, "width": 30, "height": 40, "onLayer": 12});
    app.ui.actions = ActionList::new();
    let link = json!({"id": 3, "side": "next", "neighbor": 12});
    let symbol = ("symbol.place", json!({"name": "#abcdef"}));
    let steps = [
        ("select.set", json!({"ids": [3], "group": 4})),
        ("shape.rectangle", rectangle),
        ("text.thread.setNeighbor", link),
        symbol,
        ("graph.design", json!({"rename": "Mark", "to": "#abcdef"})),
        ("stroke.widthProfile.rename", json!({"name": "Mine", "to": "#abcdef"})),
        ("object.tag.set", json!({"id": 3, "tag": 0, "value": "#abcdef"})),
        ("object.tag.remove", json!({"id": 3, "tag": 0})),
        ("artboard.new", json!({"beside": 0, "side": "bottom"})),
        ("conceptVector.insert", json!({"job": 1, "variations": ["line"]})),
    ];
    push_set(&mut app, "Set", vec![action("A", &steps)]);
    app.run(STEP_DIALOGS, json!({"set": 0, "dialog": true})).unwrap();
    assert_eq!(dialogs(&app, 0), [BTreeSet::from([1])], "a linked frame, a name, a tag, an artboard and a job are no values to change either");
    app.run(INCLUDE_STEPS, json!({"set": 0, "action": 0, "step": 0, "included": false})).unwrap();
    play_first(&mut app);
    assert_eq!(shown(&app, "width"), Some(30.0));
    assert_eq!(shown(&app, "onLayer"), None, "the layer has no field");
}

/// Expand's Object is a switch and Symbol Set Density's from and to are numbers, though other commands name objects and
/// places with those params.
#[test]
fn a_value_named_like_a_reference_has_a_field() {
    let (mut app, _) = app_with_three_moves();
    app.ui.actions = ActionList::new();
    let steps = [("object.expand", json!({"object": true})), ("symbol.setDensity", json!({"from": 5, "to": 8}))];
    push_set(&mut app, "Set", vec![action("A", &steps)]);
    app.run(STEP_DIALOGS, json!({"set": 0, "dialog": true})).unwrap();
    assert_eq!(dialogs(&app, 0), [BTreeSet::from([0, 1])]);
}

/// A color recorded as its components, as the Color panel records it, has a field, and a color picked in its place keeps
/// the recorded color model.
#[test]
fn a_color_recorded_as_components_can_be_changed() {
    use vectorcraft_color::Color;
    let (mut app, _) = app_with_three_moves();
    app.ui.actions = ActionList::new();
    let fill = json!({"color": {"c": 0.0, "m": 1.0, "y": 0.5, "k": 0.0}, "keepModel": true});
    push_set(&mut app, "Set", vec![action("A", &[("paint.setFill", fill)])]);
    step_dialog(&mut app, 0, true);
    let color = |app: &VectorcraftApp| crate::panels::current_paints(app).0.color();
    play_first(&mut app);
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    assert_eq!(color(&app), Some(Color::cmyk(0.0, 1.0, 0.5, 0.0)), "an unchanged color stays exact");
    play_first(&mut app);
    set_dialog::<HostedParamDialog>(&mut app, "color", json!([0.0, 0.0, 1.0]));
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    let Some(Color::Cmyk { c, y, .. }) = color(&app) else { panic!("a CMYK fill: {:?}", color(&app)) };
    assert!(c > y, "the picked blue has more cyan than yellow: {:?}", color(&app));
}

/// A count takes whole numbers only, so OK runs the step with the count that the dialog shows. Blend Options' `value` is
/// a count of steps or, with the distance spacing, a distance.
#[test]
fn a_count_in_a_steps_dialog_takes_no_fraction() {
    let takes_fraction = |command: &'static str, params: Value, field: &str| {
        let (mut app, _) = app_with_three_moves();
        app.ui.actions = ActionList::new();
        push_set(&mut app, "Set", vec![action("A", &[(command, params)])]);
        step_dialog(&mut app, 0, true);
        play_first(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let write = |dialog: &mut HostedParamDialog| dialog.set_json_field(&ctx, field, json!(2.5)).is_ok();
        app.dialogs().unwrap().with(|host| host.get_mut::<HostedParamDialog>().map(write)).expect("the step's dialog is open")
    };
    let grid = json!({"rows": 3, "gutter": 4});
    assert!(!takes_fraction("object.path.splitIntoGrid", grid.clone(), "rows"));
    assert!(takes_fraction("object.path.splitIntoGrid", grid, "gutter"));
    assert!(!takes_fraction("object.blend.options", json!({"spacing": "steps", "value": 3}), "value"));
    assert!(takes_fraction("object.blend.options", json!({"spacing": "distance", "value": 3}), "value"));
    assert!(!takes_fraction("object.blend.options", json!({"spacing": "steps", "value": 3.0}), "value"), "3.0 is a count too");
    assert!(takes_fraction("object.blend.options", json!({"spacing": "distance", "value": 3.0}), "value"));
}

/// A count recorded as 3.0 opens as the whole number 3, which its field takes.
#[test]
fn a_count_recorded_as_a_decimal_opens_as_a_whole_number() {
    let (mut app, _) = app_with_three_moves();
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Set", vec![action("A", &[("object.blend.options", json!({"spacing": "steps", "value": 3.0}))])]);
    step_dialog(&mut app, 0, true);
    play_first(&mut app);
    let fields = app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.json_fields()));
    assert_eq!(fields.expect("the step's dialog is open")["value"].as_i64(), Some(3));
}

/// Text Flow of Area Type Options has its two choices in the step's dialog, also in a step that sets nothing else.
#[test]
fn a_step_that_sets_the_text_flow_has_a_dialog() {
    let (mut app, _) = app_with_three_moves();
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Set", vec![action("A", &[("text.areaOptions", json!({"flow": "columns"}))])]);
    step_dialog(&mut app, 0, true);
    play_first(&mut app);
    let fields = app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.json_fields()));
    assert_eq!(fields.expect("the step's dialog is open")["flow"], json!("columns"));
}

/// The numbers of a sequence are values to change, though other commands name places in the document `start` and `end`.
#[test]
fn a_number_sequence_shows_its_start_step_and_end() {
    let (mut app, _) = app_with_three_moves();
    app.ui.actions = ActionList::new();
    let sequence = json!({"start": 1, "step": 2, "end": 9, "replace": "numbers"});
    push_set(&mut app, "Set", vec![action("A", &[("addon.type.numbers", sequence)])]);
    step_dialog(&mut app, 0, true);
    play_first(&mut app);
    assert_eq!(["start", "step", "end"].map(|field| shown(&app, field)), [Some(1.0), Some(2.0), Some(9.0)]);
    let fields = app.dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().and_then(|dialog| dialog.json_fields()));
    assert_eq!(fields.expect("the step's dialog is open").get("replace"), None, "a word of the command has no text field");
}

#[test]
fn text_that_reads_as_a_color_stays_text_in_the_steps_dialog() {
    let (mut app, _) = app_with_three_moves();
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Set", vec![action("A", &[("text.create", json!({"x": 1, "y": 2, "text": "#abcdef"}))])]);
    step_dialog(&mut app, 0, true);
    play_first(&mut app);
    set_dialog::<HostedParamDialog>(&mut app, "text", json!("plain words"));
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    let state = app.session.active().unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &state.doc.node(state.selection.objects[0]).unwrap().kind else { panic!("no type selected") };
    assert_eq!(text.plain_text(), "plain words");
}

/// The word that Change All of Check Spelling puts in is text, also when it reads as a color.
#[test]
fn the_word_that_change_all_puts_in_can_be_changed_to_any_text() {
    let (mut app, _) = app_with_three_moves();
    let id = app.run("text.create", json!({"x": 1, "y": 2, "text": "teh cat"})).unwrap()["id"].as_u64().unwrap();
    app.ui.actions = ActionList::new();
    let change = json!({"to": "#abcdef", "words": [{"id": id, "start": 0, "end": 3}]});
    push_set(&mut app, "Set", vec![action("A", &[("text.spelling.change", change)])]);
    step_dialog(&mut app, 0, true);
    play_first(&mut app);
    set_dialog::<HostedParamDialog>(&mut app, "to", json!("the"));
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    let state = app.session.active().unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &state.doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("not a type object") };
    assert_eq!(text.plain_text(), "the cat");
}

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

#[test]
fn the_steps_dialog_waits_for_a_dialog_already_open() {
    use super::tests_playback::{host_frame, on_host};
    use crate::dialogs::action_playback::PlaybackDialog;
    let (mut app, _) = app_with_three_moves();
    step_dialog(&mut app, 0, true);
    crate::dialogs::action_playback::open(&mut app);
    // A dialog is open while the window shows its layer.
    host_frame(&mut app, false);
    assert_eq!(play_first(&mut app)["atDialog"], json!(true));
    host_frame(&mut app, false);
    let step_shown = |app: &VectorcraftApp| app.dialogs().unwrap().with(|host| host.is_open::<HostedParamDialog>());
    assert!(!step_shown(&app), "the step's dialog waits");
    on_host(&mut app, |host, ctx| host.cancel::<PlaybackDialog>(ctx));
    host_frame(&mut app, false);
    host_frame(&mut app, false);
    assert!(step_shown(&app), "it opens once the other one closes");
}

#[test]
fn canceling_a_steps_dialog_ends_the_playback() {
    let (mut app, x) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    play_first(&mut app);
    cancel_dialog::<HostedParamDialog>(&mut app);
    assert!(app.ui.action_playing.is_none());
    assert_eq!(app.ui.status, "the action stopped playing: the dialog of its step was canceled");
    assert_eq!(x(&app), 1.0, "the step before the dialog stays done, and the others do not play");
}

#[test]
fn stop_closes_the_dialog_that_the_playback_waits_for() {
    let (mut app, x) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    play_first(&mut app);
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": true}));
    assert_eq!(open_kind(&app), None);
    assert!(app.ui.action_playing.is_none());
    assert_eq!(x(&app), 1.0);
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

#[test]
fn a_step_does_not_play_on_another_document_than_its_action() {
    let (mut app, x) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    play_first(&mut app);
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let refused = confirm_dialog::<HostedParamDialog>(&mut app).unwrap_err();
    assert_eq!(refused, "the step did not run: activate the document the action plays on, then try again");
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(x(&app), 1.0);
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    assert_eq!(x(&app), 7.0, "back on the action's document, OK plays on");
}

#[test]
fn step_by_step_playback_goes_on_after_the_dialog_one_step_at_a_time() {
    let (mut app, x) = app_with_three_moves();
    app.run(PLAYBACK_OPTIONS, json!({"speed": "step"})).unwrap();
    step_dialog(&mut app, 0, true);
    step_dialog(&mut app, 2, true);
    let r = play_first(&mut app);
    assert_eq!((&r["pending"], &r["atDialog"]), (&json!(3), &json!(true)), "{r}");
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    assert_eq!(x(&app), 1.0, "the next step waits until the window has drawn this one");
    for now in 0..4 {
        frame(&mut app, f64::from(now));
    }
    assert_eq!(x(&app), 3.0, "the second step played, and the third waits for its dialog");
    assert_eq!(shown(&app, "dx"), Some(4.0));
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    assert_eq!(x(&app), 7.0);
    assert!(app.ui.action_playing.is_none());
}

#[test]
fn an_excluded_step_shows_no_dialog() {
    let (mut app, x) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    app.run(INCLUDE_STEPS, json!({"set": 0, "action": 0, "step": 1, "included": false})).unwrap();
    play_first(&mut app);
    assert_eq!(open_kind(&app), None);
    assert_eq!(x(&app), 5.0);
}

#[test]
fn an_action_with_a_dialog_does_not_play_without_a_window() {
    let (mut app, x) = app_with_three_moves();
    step_dialog(&mut app, 1, true);
    app.ui_ctx = None;
    assert_eq!(play(&mut app, 0, 0).unwrap_err(), "step 2 of “Three Moves” shows a dialog, and there is no window");
    assert_eq!(x(&app), 0.0);
    assert!(app.ui.action_playing.is_none());
}

#[test]
fn an_effect_step_shows_the_settings_of_its_effect() {
    let (mut app, _) = app_with_three_moves();
    let step = ("effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 5.0, "miterLimit": 7.0}}));
    edit_set(&mut app, 0, |actions| *actions = vec![action("Offset", &[step])]);
    step_dialog(&mut app, 0, true);
    play_first(&mut app);
    assert_eq!(shown(&app, "offset"), Some(5.0));
    set_dialog::<HostedParamDialog>(&mut app, "offset", json!(12));
    confirm_dialog::<HostedParamDialog>(&mut app).unwrap();
    let doc = &app.session.active().unwrap();
    let id = doc.selection.objects[0];
    let applied = doc.doc.node(id).unwrap().appearance.effects.last().expect("the effect was applied").params.clone();
    assert_eq!((applied["offset"].as_f64(), applied["miterLimit"].as_f64()), (Some(12.0), Some(7.0)));
}
