use craft::automation::actions::{ActionList, ActionStep};

use super::tests_support::*;
use super::*;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_files.rs");

/// Each built-in action plays on a selection it applies to (text for Outline Text, two
/// overlapping rectangles otherwise) and edits the drawing, so its commands and their
/// parameters are ones the engine accepts.
#[test]
fn built_in_actions_play_and_edit_the_drawing() {
    for (idx, a) in default_sets().actions.iter().enumerate() {
        let mut app = new_app();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let ids: Vec<Value> = if a.steps.iter().any(|s| s.command.starts_with("type.")) {
            vec![app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab"})).unwrap()["id"].clone()]
        } else {
            [10, 30].iter().map(|x| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone()).collect()
        };
        app.run("select.set", json!({ "ids": ids })).unwrap();
        app.ui.actions = default_list();
        let before = undo_steps(&app);
        play(&mut app, 0, idx).unwrap_or_else(|e| panic!("{}: {e}", a.name));
        assert!(undo_steps(&app) > before, "{} edits the drawing", a.name);
    }
}

/// The built-in Delete Unused Panel Items deletes the unused swatches, brushes, symbols and graphic
/// styles in one undo step, and played again records none.
#[test]
fn the_built_in_delete_unused_is_one_undo_step() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.ui.actions = default_list();
    let idx = default_sets().actions.iter().position(|a| a.name == "Delete Unused Panel Items").unwrap();
    let has_orange = |app: &VectorcraftApp| app.session.doc().unwrap().doc.swatches_iter().any(|w| w.name == "Orange");
    assert!(has_orange(&app));
    let before = undo_steps(&app);
    play(&mut app, 0, idx).unwrap();
    assert!(!has_orange(&app));
    assert_eq!(undo_steps(&app), before + 1);
    play(&mut app, 0, idx).unwrap();
    assert_eq!(undo_steps(&app), before + 1, "nothing unused is left");
}

/// The built-in Reflect Horizontal reflects a rotated object across the page's axis, as the Reflect
/// dialog does. Its box turns the other way and its page bounds stay in place. A saved step without
/// a basis also reverses the angle. A saved step that names the box keeps its angle.
#[test]
fn the_built_in_reflect_follows_the_page() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = vectorcraft_doc::NodeId(app.run("path.create", json!({"d": "M100 40 L200 40 L100 90 Z"})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let angle = |app: &VectorcraftApp| app.session.active().unwrap().doc.bbox_angle(&[id]);
    let bounds = |app: &VectorcraftApp| {
        let rect = app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        [rect.x0, rect.y0, rect.x1, rect.y1]
    };
    let before = bounds(&app);
    let reflect = default_sets().actions.iter().position(|a| a.name == "Reflect Horizontal").unwrap();
    app.ui.actions = default_list();
    play(&mut app, 0, reflect).unwrap();
    assert!((angle(&app) + 30.0).abs() < 1e-6, "{}", angle(&app));
    let after = bounds(&app);
    for (side, (a, b)) in ["left", "top", "right", "bottom"].into_iter().zip(before.into_iter().zip(after)) {
        assert!((a - b).abs() < 1e-6, "{side}: {before:?} became {after:?}");
    }
    let step = |params: Value| action("Reflect", &[("object.reflect", params)]);
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Old", vec![step(json!({"axis": "vertical", "basis": "box"})), step(json!({"axis": "vertical"}))]);
    play(&mut app, 0, 0).unwrap();
    assert!((angle(&app) + 30.0).abs() < 1e-6, "along the box: {}", angle(&app));
    play(&mut app, 0, 1).unwrap();
    assert!((angle(&app) - 30.0).abs() < 1e-6, "without a basis: {}", angle(&app));
}

/// The current set is saved with the UI preferences: after a restart a recording goes into the
/// set current before it, not into Default Actions.
#[test]
fn a_recording_after_a_restart_goes_into_the_set_current_before_it() {
    let mut app = app_with_sets();
    app.ui.action_set = Some("Other".into());
    let saved = serde_json::to_value(&app.ui).unwrap();
    let mut app = new_app();
    app.ui = serde_json::from_value(saved).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    assert_eq!(app.ui.action_set.as_deref(), Some("Other"), "Other is current after the restart");
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(counts(&app), [7, 2, 1], "recorded into Other");
}

/// A saved current set that is not a set name (an earlier version's index) leaves no set current,
/// and the other preferences still load; with a name no set has, Begin Recording records into the
/// first set and makes it current.
#[test]
fn a_saved_current_set_that_is_gone_falls_back_to_the_first_set() {
    let app = app_with_sets();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    saved["action_set"] = json!(2);
    let restored = serde_json::from_value::<crate::state::UiState>(saved.clone()).unwrap();
    assert_eq!((restored.action_set, restored.actions.sets().len()), (None, 3), "not a name: no set current, the sets load");
    saved["action_set"] = json!("Gone");
    let mut app = new_app();
    app.ui = serde_json::from_value(saved).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    // PLAN: `actions_panel.selected_sets` holds only a Shift-click range of sets (mn.M41), so the base's "and the only selected set" has no field left to assert.
    assert_eq!(app.ui.action_set.as_deref(), Some("Default Actions"), "the set recorded into is current");
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(counts(&app), [8, 2, 0], "recorded into Default Actions");
}

/// Load Actions… and Replace Actions… number the action names a file repeats, and every name that
/// is free in the file and the list stays.
#[test]
fn load_and_replace_number_the_action_names_a_file_repeats() {
    let mut app = app_with_sets();
    let actions = ["A", "A", "A 2", "Nudge", "A"].map(|name| json!({"name": name, "steps": []}));
    let data = json!({"format": "vcactions", "version": 1, "name": "Again", "actions": actions}).to_string();
    app.run(LOAD_SET, json!({"data": data})).unwrap();
    assert_eq!(action_names(&app, 3), ["A", "A 3", "A 2", "Nudge 2", "A 4"]);
    app.run(REPLACE_SET, json!({"data": data})).unwrap();
    assert_eq!(action_names(&app, 0), ["A", "A 3", "A 2", "Nudge", "A 4"], "the replaced sets hold no name");
    assert_eq!(app.run(REPLACE_SET, json!({"data": data})).unwrap()["changed"], false, "the same file again changes nothing");
}

/// `ui.actionSet.save` refuses a set with a step that sets a folder preference to a folder, as
/// `{key, value}`, in `values` or in a batch step's commands at any depth, with an error that names
/// the action and the preference, and writes no file. An empty folder, a scratch disk choice and
/// other preferences save.
#[test]
fn save_actions_refuses_a_step_that_sets_a_folder_preference() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/x.vcactions");
    let step = |command: &str, params: Value| ActionStep::new(command, params);
    let nested = json!({"commands": [{"command": "command.batch", "params": {"commands": [
        {"command": "prefs.set", "params": {"values": {"fontsFolder": "fonts"}}},
    ]}}]});
    for (steps, key) in [
        (vec![step("prefs.set", json!({"key": "scratchPrimary", "value": "scratch"}))], "scratchPrimary"),
        (vec![step("prefs.set", json!({"values": {"uiAccent": "green", "templatesFolder": "/Users/me/Templates"}}))], "templatesFolder"),
        (
            vec![
                step("object.move", json!({"dx": 1, "dy": 0})),
                step(
                    "command.batch",
                    json!({"commands": [{"command": "prefs.set", "params": {"key": "scratchSecondary", "value": " /Volumes/Fast "}}]}),
                ),
            ],
            "scratchSecondary",
        ),
        (vec![step("command.batch", nested)], "fontsFolder"),
    ] {
        edit_set(&mut app, 2, |actions| *actions = vec![Action::new("Scratch", steps)]);
        let e = app.run(SAVE_SET, json!({"set": 2, "path": "/sets/x.vcactions"})).unwrap_err();
        assert_eq!(e, format!("the action “Scratch” sets the folder preference {key}; delete that step to save the set"));
        assert!(files.borrow().is_empty(), "no file is written for {key}");
    }
    let kept = vec![
        step("prefs.set", json!({"values": {"scratchPrimary": "None", "scratchSecondary": " Startup ", "fontsFolder": "", "uiAccent": "green"}})),
        step("prefs.set", json!({"key": "pluginsFolder", "value": ""})),
        step("x.y", json!({"key": "fontsFolder", "value": "fonts"})),
    ];
    edit_set(&mut app, 2, |actions| *actions = vec![Action::new("Scratch", kept)]);
    assert_eq!(app.run(SAVE_SET, json!({"set": 2, "path": "/sets/x.vcactions"})).unwrap(), json!({"path": "/sets/x.vcactions"}));
    assert!(files.borrow().contains_key("/sets/x.vcactions"));
}

/// Load Actions… lists the first 1,000 steps with an unknown command and counts them all, and
/// the status bar shows an action name or command id with no control character and at most 80
/// characters, while the set and the answer keep them as they are. One step is named in the
/// singular.
#[test]
fn load_actions_bounds_what_it_reports_of_unknown_commands() {
    let mut app = app_with_sets();
    let steps = vec![json!({"command": "example.unknown"}); 1001];
    let many = json!({"format": "vcactions", "version": 1, "name": "Many", "actions": [{"name": "A", "steps": steps}]});
    let r = app.run(LOAD_SET, json!({"data": many.to_string()})).unwrap();
    assert_eq!((r["unknownCommands"].as_array().map(Vec::len), r["unknownCount"].clone()), (Some(1000), json!(1001)));
    assert_eq!(r["unknownCommands"][999], json!({"action": "A", "actionIndex": 0, "step": 1000, "stepIndex": 999, "command": "example.unknown"}));
    let (name, id) = ("Odd\u{1b}[31m\nname", format!("example.\r\n{}", "x".repeat(200)));
    let odd = json!({"format": "vcactions", "version": 1, "name": "Odd", "actions": [{"name": name, "steps": [{"command": id}]}]});
    let r = app.run(LOAD_SET, json!({"data": odd.to_string()})).unwrap();
    assert_eq!((r["unknownCommands"][0]["action"].clone(), r["unknownCommands"][0]["command"].clone()), (json!(name), json!(id)));
    assert_eq!(set_actions(&app, set_names(&app).len() - 1)[0].steps[0].command, id, "the set keeps the id");
    let shown_id = format!("example.\u{fffd}\u{fffd}{}…", "x".repeat(70));
    assert_eq!(
        app.ui.status,
        format!("Loaded “Odd”: 1 step has an unknown command and was kept: “Odd\u{fffd}[31m\u{fffd}name”, step 1, `{shown_id}`")
    );
}

/// Load Actions… reads an action set another app saved as text: its actions come in with the
/// steps with no recorded values whose label is a VectorCraft command's that takes no values and
/// has no dialog, a step that is off stays excluded from playback, the other steps are left out
/// and listed, and the status bar says how many. An action plays the steps that are on.
#[test]
fn load_actions_reads_another_apps_action_set() {
    let mut app = app_with_sets();
    let text =
        aia_text("Tidy Up", &[("Group Them", &[("group", true), ("Move", true), ("Ungroup", false)]), ("Nothing", &[]), ("", &[("Ungroup", true)])]);
    let r = app.run(LOAD_SET, json!({ "data": text })).unwrap();
    let skipped = json!([{"action": "Group Them", "step": "Move"}]);
    assert_eq!(r, json!({"set": 3, "name": "Tidy Up", "actions": 3, "skipped": skipped, "leftOut": 1}));
    let set = set_actions(&app, 3);
    assert_eq!(set[0].name, "Group Them");
    assert_eq!(set[0].steps, [ActionStep::new("object.group", json!({})), ActionStep::new("object.ungroup", json!({}))]);
    assert_eq!(set[0].disabled, [1].into());
    assert!(set[1].steps.is_empty());
    assert_eq!(set[2].name, "Action 3", "an action with no name");
    assert_eq!(app.ui.status, "Loaded “Tidy Up”: 1 step was left out");
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    for x in [0, 50] {
        app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    play(&mut app, 3, 0).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 1, "the action grouped the rectangles and did not ungroup them");
}

/// A step with no label, or a blank one, is left out and listed by its internal name, even when
/// that name is a command's label.
#[test]
fn a_step_with_no_label_is_left_out() {
    let set = "/version 3 /name [ 4 4e6f6e65 ] /action-1 { /name [ 1 41 ] \
                   /event-1 { /internalName (group) /parameterCount 0 } \
                   /event-2 { /internalName (Ungroup) /localizedName [ 1 20 ] /parameterCount 0 } \
                   /event-3 { /internalName (x) /localizedName [ 5 47726f7570 ] /parameterCount 0 } }";
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": set })).unwrap();
    assert_eq!(set_actions(&app, 3)[0].steps, [ActionStep::new("object.group", json!({}))]);
    assert_eq!(r["skipped"], json!([{"action": "A", "step": "group"}, {"action": "A", "step": "Ungroup"}]));
    assert_eq!(r["leftOut"], 2);
}

/// The steps left out are listed under the names Load Actions… and Replace Actions… give their
/// actions, also when the file repeats a name.
#[test]
fn left_out_steps_are_listed_under_the_names_their_actions_get() {
    let action = |n: usize, step: &str| format!("/action-{n} {{ /name [ 5 4e75646765 ] /event-1 {{ /internalName ({step}) /parameterCount 0 }} }} ");
    let set = format!("/version 3 /name [ 3 426967 ] {}{}", action(1, "first"), action(2, "second"));
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": set })).unwrap();
    assert_eq!(action_names(&app, 3), ["Nudge 2", "Nudge 3"]);
    assert_eq!(r["skipped"], json!([{"action": "Nudge 2", "step": "first"}, {"action": "Nudge 3", "step": "second"}]));
    let r = app.run(REPLACE_SET, json!({ "data": set })).unwrap();
    assert_eq!(action_names(&app, 0), ["Nudge", "Nudge 2"]);
    assert_eq!(r["skipped"], json!([{"action": "Nudge", "step": "first"}, {"action": "Nudge 2", "step": "second"}]));
}

/// A Set Selection step whose recorded values are not exactly the note (UTF-8 text, not empty
/// once trimmed, at most 1,024 bytes) and the two options (each 0 or 1), with the right types and
/// no other value, is left out, listed by its label (else its internal name) and counted; no step
/// comes in with a missing option filled in. A value whose byte count is wrong refuses the file.
#[test]
fn set_selection_steps_with_bad_values_are_left_out() {
    let good = || set_selection_values(b"Badge", 0, 0);
    let with = |i: usize, value: &str| {
        let mut v = good();
        v[i] = value.to_string();
        v
    };
    let mut extra = good();
    extra.push("/key 1 /type (boolean) /value 0".into());
    let mut duplicate = good();
    duplicate[0] = good()[2].clone();
    let bad: Vec<Vec<String>> = vec![
        good()[1..].to_vec(),
        vec![good()[0].clone(), good()[1].clone()],
        extra,
        duplicate,
        with(0, "/key 1952807028 /type (ustring) /value [ 2 c328 ]"),
        with(0, "/key 1952807028 /type (ustring) /value [ 3 202020 ]"),
        with(0, &format!("/key 1952807028 /type (ustring) /value [ 1025 {} ]", "61".repeat(1025))),
        with(0, "/key 1952807028 /type (text) /value [ 5 4261646765 ]"),
        with(0, "/key 1952807028 /type (ustring) /value 5"),
        with(1, "/key 2003792484 /type (boolean) /value 2"),
        with(1, "/key 2003792484 /type (integer) /value 1"),
        with(2, "/key 1667330917 /type (boolean) /value 1.0"),
        with(2, "/key 1667330917 /type (boolean)"),
        with(2, "/key 1 /type (boolean) /value 1"),
    ];
    let events: String = bad.iter().enumerate().map(|(i, values)| set_selection_event(i + 1, "Set Selection", true, values)).collect();
    let events = events + &set_selection_event(bad.len() + 1, "", true, &[]) + &set_selection_event(bad.len() + 2, "Group", true, &[]);
    let text = format!("/version 3 /name [ 3 426164 ] /action-1 {{ /name [ 1 41 ] {events}}}");
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": text })).unwrap();
    assert!(set_actions(&app, 3)[0].steps.is_empty(), "{:?}", set_actions(&app, 3)[0].steps);
    assert_eq!(r["leftOut"], bad.len() + 2);
    let names: Vec<&str> = r["skipped"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect();
    let mut expected = vec!["Set Selection"; bad.len()];
    expected.extend(["adobe_setSelection", "Group"]);
    assert_eq!(names, expected);
    assert_eq!(app.ui.status, format!("Loaded “Bad”: {} steps were left out", bad.len() + 2));

    let wrong_count = set_selection_event(1, "Set Selection", true, &with(0, "/key 1952807028 /type (ustring) /value [ 6 4261646765 ]"));
    let text = format!("/version 3 /action-1 {{ {wrong_count}}}");
    assert_eq!(app.run(LOAD_SET, json!({ "data": text })).unwrap_err(), "the action set file can't be read in full");
    assert_eq!(set_names(&app).len(), 4, "no set added");
}

/// Save Actions… does not write a set that Load Actions… would refuse: more than 1,000 actions.
#[test]
fn save_actions_does_not_write_a_set_load_actions_refuses() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/none.vcactions");
    edit_set(&mut app, 2, |actions| *actions = empty_actions(1001));
    let r = app.run(SAVE_SET, json!({"set": 2, "path": "/sets/big.vcactions"}));
    assert_eq!(r.unwrap_err(), "the action set file holds more than 1,000 actions");
    assert!(files.borrow().is_empty(), "nothing written");
}

/// A saved `automaticAlignTo` that is not true or false loads as false, and the rest of the
/// preferences still load.
#[test]
fn loaded_preferences_read_a_damaged_automatic_align_to_as_off() {
    let app = app_with_sets();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    saved["action_sets"][0]["actions"][0]["automaticAlignTo"] = json!(true);
    saved["action_sets"][0]["actions"][1]["automaticAlignTo"] = Value::Null;
    saved["action_sets"][0]["actions"][2]["automaticAlignTo"] = json!("yes");
    let ui = serde_json::from_value::<crate::UiState>(saved).unwrap();
    let list = &ui.actions;
    let on = model::members(list, "Default Actions").into_iter().filter_map(|i| list.action(i)).map(model::automatic_align_to).collect::<Vec<_>>();
    assert_eq!(on[..3], [true, false, false]);
    assert_eq!(ui.actions.sets().len(), app.ui.actions.sets().len());
}
