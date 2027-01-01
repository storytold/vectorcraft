use std::collections::BTreeSet;

use craft::automation::actions::{ActionList, ActionStep};
use craft::automation::ui::actions::ActionSelection;

use super::tests_support::*;
use super::*;
use crate::dialogs::action_batch::BatchDialog;

include!("../../tests/support/panels/actions/tests_files.rs");

#[test]
fn browser_picks_load_and_replace_action_sets_without_a_file_reader() {
    let native = json!({
        "format": "vcactions", "version": 1, "name": "Browser",
        "actions": [{"name": "Group", "steps": [{"command": "object.group", "params": {}}]}]
    })
    .to_string();
    let mut aia = aia_text("", &[("Group", &[("group", true)])]).into_bytes();
    // AIA's text encoding is not required to be UTF-8.
    aia.extend(b"/note (\xFF)\n");
    for command in [LOAD_SET, REPLACE_SET] {
        for (name, bytes) in [("Browser.vcactions", native.as_bytes()), ("Browser.aia", aia.as_slice())] {
            let mut app = app_with_sets();
            app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
            let picker = crate::tests::picks::scripted(&mut app);
            app.services.read = None;
            app.services.read_head = None;
            let before = saved_sets(&app);
            let undo = undo_steps(&app);
            app.run(command, json!({})).unwrap();
            picker.cancel();
            crate::file_asks::poll(&mut app);
            assert_eq!(saved_sets(&app), before, "cancel keeps the sets");
            for invalid in [vec![0xff], vec![b' '; files::MAX_SET_FILE + 1]] {
                app.run(command, json!({})).unwrap();
                picker.answer_contents(&[(name, &invalid)]);
                crate::file_asks::poll(&mut app);
                assert_eq!(saved_sets(&app), before, "invalid picked bytes keep the sets");
                assert!(!app.ui.status.is_empty(), "a rejected file reports why");
            }
            app.run(command, json!({})).unwrap();
            picker.answer_contents(&[(name, bytes)]);
            crate::file_asks::poll(&mut app);
            let names = set_names(&app);
            assert_eq!(names.last().map(String::as_str), Some("Browser"));
            if command == REPLACE_SET {
                assert_eq!(names, ["Browser"]);
            } else {
                assert!(names.len() > 1, "Load keeps existing sets");
            }
            assert_eq!(set_actions(&app, names.len() - 1)[0].steps, [ActionStep::new("object.group", json!({}))]);
            assert_eq!(undo_steps(&app), undo, "loading actions does not edit the drawing");
        }
    }
}

/// A set file saved by an older version, whose step gives an optional switch as null, still plays:
/// the null reads as the key left out. Run live, the same params are refused.
#[test]
fn a_saved_step_with_a_null_still_plays() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let id =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let params = json!({"dx": 5, "dy": 0, "copy": null});
    let x = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let before = x(&app);
    assert!(app.run("object.move", params.clone()).is_err(), "a live null is refused");
    assert_eq!(x(&app), before, "the refused move changes nothing");
    let file = json!({
        "format": "vcactions", "version": 1, "name": "Old",
        "actions": [{"name": "Move", "steps": [{"command": "object.move", "params": params}]}]
    })
    .to_string();
    let (_, actions) = files::read_set(&file, "Old").unwrap();
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Old", actions);
    play(&mut app, 0, 0).unwrap();
    assert!((x(&app) - before - 5.0).abs() < 1e-9, "the saved step moved the object");
}

#[test]
fn excluded_steps_do_not_play_and_survive_saved_sets() {
    let mut app = new_app();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let id =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut action = action("Move twice", &[("object.move", json!({"dx": 5, "dy": 0})), ("object.move", json!({"dx": 20, "dy": 0}))]);
    action.disabled.insert(1);
    assert_eq!(
        super::playback::included_commands(&action),
        [json!({"command": "object.move", "params": {"dx": 5, "dy": 0}})],
        "normal and Batch playback use the same included commands"
    );
    app.ui.actions = ActionList::new();
    push_set(&mut app, "Test", vec![action]);
    let x = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let before = x(&app);
    play(&mut app, 0, 0).unwrap();
    assert!((x(&app) - before - 5.0).abs() < 1e-9, "the excluded second move did not run");
    let saved = set_file(&app, 0);
    assert!(saved.contains("\"excluded\": true"), "the set file keeps the exclusion");
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["version"], json!(2), "older builds must refuse excluded steps");
    let (_, loaded) = files::read_set(&saved, "Test").unwrap();
    assert_eq!(loaded[0].disabled, BTreeSet::from([1]));
    let kept = model::prefs::deserialize(saved_sets(&app)).unwrap();
    assert_eq!(kept.actions()[0].disabled, BTreeSet::from([1]), "the preferences keep the exclusion");
    app.run(INCLUDE_STEPS, json!({"set": 0, "action": 0, "included": false})).unwrap();
    assert_eq!(play(&mut app, 0, 0).unwrap_err(), "the action has no included steps");
    assert_eq!(crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap_err(), "the action has no included steps");
}

/// `ui.actionSet.replace` makes the file's set current and selected, clears the panel's selected
/// action and step, its range of sets and expanded actions, closes a dialog that holds a set and
/// records no undo step. The same file again changes nothing. A set with no actions replaces the
/// sets too, an `.aia` file reports its left-out steps, and a file with an unknown command reports
/// it, as Load Actions… does; a set with no name takes the file's.
#[test]
fn replace_actions_clears_what_named_the_old_sets_and_reads_aia_files() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let undo = undo_steps(&app);
    app.ui.action_set = Some("Other".into());
    let nudge = model::flat(&app.ui.actions, 1, 1).unwrap();
    let panel = &mut app.ui.actions_panel;
    panel.selected_sets = vec!["Mine".into(), "Other".into()];
    panel.selected = Some(ActionSelection::Step(nudge, 0));
    panel.expanded = BTreeSet::from(["Nudge Again".to_string()]);
    crate::dialogs::action_batch::open(&mut app, 1, 1).unwrap();

    let text = set_file(&app, 1);
    let r = app.run(REPLACE_SET, json!({ "data": text })).unwrap();
    assert_eq!(r, json!({"changed": true, "set": 0, "name": "Mine", "actions": 2}));
    assert_eq!(set_names(&app), ["Mine"]);
    assert_eq!((app.ui.action_set.as_deref(), &app.ui.actions_panel.selected), (Some("Mine"), &Some(ActionSelection::Set("Mine".into()))));
    assert!(app.ui.actions_panel.selected_sets.is_empty());
    assert!(app.ui.actions_panel.expanded.is_empty());
    assert!(!is_open::<BatchDialog>(&app), "the Batch dialog of a replaced set closes");
    assert_eq!(undo_steps(&app), undo, "no undo step");

    let before = saved_sets(&app);
    assert_eq!(app.run(REPLACE_SET, json!({ "data": text })).unwrap()["changed"], false, "the same set, shown that way");
    assert_eq!(saved_sets(&app), before, "the set stays");

    let empty = json!({"format": "vcactions", "version": 1, "name": "Empty", "actions": []}).to_string();
    assert_eq!(app.run(REPLACE_SET, json!({ "data": empty })).unwrap(), json!({"changed": true, "set": 0, "name": "Empty", "actions": 0}));
    assert_eq!(set_names(&app), ["Empty"]);

    let aia = aia_text("Tidy Up", &[("Group Them", &[("group", true), ("Move", true)])]);
    let r = app.run(REPLACE_SET, json!({ "data": aia })).unwrap();
    let skipped = json!([{"action": "Group Them", "step": "Move"}]);
    assert_eq!(r, json!({"changed": true, "set": 0, "name": "Tidy Up", "actions": 1, "skipped": skipped, "leftOut": 1}));
    assert_eq!(set_names(&app), ["Tidy Up"]);
    assert_eq!(set_actions(&app, 0)[0].steps, [ActionStep::new("object.group", json!({}))]);
    assert_eq!(app.ui.status, "Loaded “Tidy Up”: 1 step was left out");

    let files = with_files(&mut app, "/sets/unused.vcactions");
    let odd = json!({"format": "vcactions", "version": 1, "name": "", "actions": [{"name": "A", "steps": [{"command": "example.unknown"}]}]});
    files.borrow_mut().insert("/sets/Print Jobs.vcactions".into(), odd.to_string().into_bytes());
    let r = app.run(REPLACE_SET, json!({"path": "/sets/Print Jobs.vcactions"})).unwrap();
    assert_eq!((r["name"].clone(), r["unknownCount"].clone(), r["changed"].clone()), (json!("Print Jobs"), json!(1), json!(true)));
    assert_eq!(set_names(&app), ["Print Jobs"]);
}

/// `ui.actionSet.replace` refuses params that are not an object, another key, a `path` or `data`
/// that is not text, a file that can't be read or that Load Actions… refuses (an empty one too),
/// a canceled pick, and a replace while an action records or plays, waiting at a stop included,
/// and then changes no set and keeps the current set. A picked file that can't be read says so
/// once its file dialog answers.
#[test]
fn replace_actions_refuses_bad_params_bad_files_and_a_running_action() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/missing.vcactions");
    files.borrow_mut().insert("/sets/empty.vcactions".into(), vec![]);
    app.ui.action_set = Some("Mine".into());
    let before = saved_sets(&app);
    let many = json!({"format": "vcactions", "version": 1, "name": "Many", "actions": vec![json!({"name": "A", "steps": []}); 1001]});
    let eof = "not an action set file (EOF while parsing a value at line 1 column 0)";
    for (p, error) in [
        (json!(1), "the params must be an object, not 1"),
        (json!([]), "the params must be an object, not []"),
        (json!({"set": 0}), "unknown parameter `set`; the command takes: path, data"),
        (json!({"path": 5}), "`path` must be a string"),
        (json!({"path": null}), "`path` must be a string"),
        (json!({"data": 42}), "`data` must be a string"),
        (json!({"data": ""}), eof),
        (json!({"data": "GIMP Palette"}), "not an action set file (expected value at line 1 column 1)"),
        (json!({"data": many.to_string()}), "the action set file holds more than 1,000 actions"),
        (json!({"data": " ".repeat(files::MAX_SET_FILE + 1)}), "the action set file is larger than 8 MiB"),
        (json!({"data": "/version\n"}), "not an action set file"),
        (json!({"path": "/sets/empty.vcactions"}), eof),
        (json!({"path": "/sets/nowhere.vcactions"}), "no such file"),
    ] {
        assert_eq!(app.run(REPLACE_SET, p.clone()).unwrap_err(), error, "{p}");
        assert_eq!(saved_sets(&app), before, "{p} changes nothing");
        assert_eq!(app.ui.action_set.as_deref(), Some("Mine"));
    }
    assert_eq!(app.run(REPLACE_SET, json!({})).unwrap()["pending"], "fileDialog");
    poll_picks(&mut app);
    assert_eq!(app.ui.status, "no such file");
    assert_eq!((saved_sets(&app), app.ui.action_set.as_deref()), (before.clone(), Some("Mine")), "a picked file that can't be read changes nothing");
    cancel_picks(&mut app);
    app.ui.status.clear();
    app.run(REPLACE_SET, Value::Null).unwrap();
    poll_picks(&mut app);
    assert_eq!(app.ui.status, "", "a canceled pick says nothing");
    assert_eq!(saved_sets(&app), before, "a canceled pick changes nothing");

    let text = set_file(&app, 1);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({"set": 1, "action": 0})).unwrap();
    assert_eq!(app.run(REPLACE_SET, json!({ "data": text })).unwrap_err(), "an action is already recording");
    assert_eq!(saved_sets(&app), before, "a recording keeps its set");
    app.run(STOP_RECORDING, json!({})).unwrap();

    let (mut app, _) = app_with_a_stop(true);
    let before = saved_sets(&app);
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app));
    assert_eq!(app.run(REPLACE_SET, json!({ "data": text })).unwrap_err(), "an action is already playing");
    assert_eq!(saved_sets(&app), before, "the playing set stays");
}

/// The panel menu's Save Actions… writes the current set with its actions to the file its dialog
/// picks, and Load Actions… adds the set it reads after the others, with the same steps; a set
/// named like one in the panel gets the next free number, and the other sets and the current set
/// stay as they are.
#[test]
fn save_actions_and_load_actions_round_trip_a_set() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/Mine.vcactions");
    assert_eq!(app.run(SAVE_SET, json!({})).unwrap_err(), "no action set to save");
    assert!(files.borrow().is_empty(), "no set is current: nothing to save");
    app.ui.action_set = Some("Mine".into());
    app.run(SAVE_SET, json!({})).unwrap();
    poll_picks(&mut app);
    let text = String::from_utf8(files.borrow()["/sets/Mine.vcactions"].clone()).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((v["format"].clone(), v["version"].clone(), v["name"].clone()), (json!("vcactions"), json!(1), json!("Mine")));
    assert_eq!(v["actions"][1], json!({"name": "Nudge Again", "steps": [{"command": "object.move", "params": {"dx": 1, "dy": 0}}]}));
    app.run(LOAD_SET, json!({})).unwrap();
    poll_picks(&mut app);
    assert_eq!(set_names(&app), ["Default Actions", "Mine", "Other", "Mine 2"], "added after the others, numbered");
    assert_eq!(app.ui.action_set.as_deref(), Some("Mine"), "the current set stays");
    // Action names are unique in the list, so the loaded actions take free names; the steps are the same.
    let steps = |set: usize| set_actions(&app, set).into_iter().map(|a| a.steps).collect::<Vec<_>>();
    assert_eq!(steps(3), steps(1), "the same actions and steps");
    assert_eq!(action_names(&app, 3), ["Nudge 2", "Nudge Again 2"]);
    let r = app.run(LOAD_SET, json!({"data": text})).unwrap();
    assert_eq!(r, json!({"set": 4, "name": "Mine 3", "actions": 2}));
    assert_eq!(action_names(&app, 4), ["Nudge 3", "Nudge Again 3"]);
}

/// A recording into an action of a set loaded twice goes into that action, and the action it was
/// loaded beside keeps its steps.
#[test]
fn a_recording_goes_into_the_action_of_the_set_loaded_twice() {
    let mut app = app_with_sets();
    let text = set_file(&app, 1);
    app.run(LOAD_SET, json!({"data": text})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(START_RECORDING, json!({"set": 3, "action": 0})).unwrap();
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(step_names(&app, 3, 0), ["object.move 1", "object.move 8"], "the recorded step is in the loaded action");
    assert_eq!(step_names(&app, 1, 0), ["object.move 1"], "the action of the first set stays");
}

/// Load Actions… and Replace Actions… count the numbers they give repeated action names in the size
/// of the set: a set that would save larger than 8 MiB with them is refused, and one that fits loads.
#[test]
fn load_and_replace_size_a_set_with_the_numbers_its_actions_get() {
    let data = |names: &[&str], pad: usize| {
        let action = |name: &&str| json!({"name": name, "steps": [{"command": "object.move", "params": {"pad": ""}}]});
        let mut actions: Vec<Value> = names.iter().map(action).collect();
        actions[0]["steps"][0]["params"]["pad"] = json!("x".repeat(pad));
        json!({"format": "vcactions", "version": 1, "name": "Big", "actions": actions}).to_string()
    };
    let too_large = "the action set would be larger than 8 MiB";
    let mut app = app_with_sets();
    app.run(REPLACE_SET, json!({"data": data(&["Nudge", "Nudge"], 0)})).unwrap();
    let room = files::MAX_SET_FILE - set_file(&app, 0).len();
    assert_eq!(app.run(REPLACE_SET, json!({"data": data(&["Nudge", "Nudge"], room + 1)})).unwrap_err(), too_large);
    app.run(REPLACE_SET, json!({"data": data(&["Nudge", "Nudge"], room)})).unwrap();
    assert_eq!(set_file(&app, 0).len(), files::MAX_SET_FILE);

    let mut app = app_with_sets();
    app.run(LOAD_SET, json!({"data": data(&["Nudge"], 0)})).unwrap();
    assert_eq!(action_names(&app, 3), ["Nudge 2"]);
    let room = files::MAX_SET_FILE - set_file(&app, 3).len();
    app.run(DELETE_SETS, json!({"names": ["Big"]})).unwrap();
    let before = set_names(&app);
    assert_eq!(app.run(LOAD_SET, json!({"data": data(&["Nudge"], room + 1)})).unwrap_err(), too_large);
    assert_eq!(set_names(&app), before, "no set added");
    app.run(LOAD_SET, json!({"data": data(&["Nudge"], room)})).unwrap();
    assert_eq!(set_file(&app, 3).len(), files::MAX_SET_FILE);
}

/// `ui.actionSet.save` saves the set at `set`, else the current one, and `ui.actionSet.load` of
/// a set no other set is named like keeps its name; one with no name takes the file's.
#[test]
fn load_actions_adds_a_set_and_keeps_the_others() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/Other.vcactions");
    assert_eq!(app.run(SAVE_SET, json!({})).unwrap_err(), "no action set to save");
    assert_eq!(app.run(SAVE_SET, json!({"set": 3})).unwrap_err(), "no such action set");
    assert_eq!(app.run(SAVE_SET, json!({"set": 1, "path": "/sets/kept.vcactions"})).unwrap(), json!({"path": "/sets/kept.vcactions"}));
    let text = String::from_utf8(files.borrow()["/sets/kept.vcactions"].clone()).unwrap();
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    assert_eq!(app.run(LOAD_SET, json!({"path": "/sets/kept.vcactions"})).unwrap(), json!({"set": 2, "name": "Mine", "actions": 2}));
    assert_eq!(set_names(&app), ["Default Actions", "Other", "Mine"]);
    let unnamed = text.replacen("\"name\": \"Mine\"", "\"name\": \"\"", 1);
    files.borrow_mut().insert("/sets/Print Jobs.vcactions".into(), unnamed.into_bytes());
    assert_eq!(app.run(LOAD_SET, json!({"path": "/sets/Print Jobs.vcactions"})).unwrap()["name"], json!("Print Jobs"));
    assert_eq!(app.run(SAVE_SET, json!({"set": 0, "path": "/sets/d.vcactions"})).unwrap(), json!({"path": "/sets/d.vcactions"}));
    assert_eq!(files::set_file_stem("a/b: c?."), "a-b- c-");
    for (name, stem) in
        [("CON", "CON-"), ("nul", "nul-"), ("Com1.print", "Com1-.print"), ("lpt²", "lpt²-"), ("COM10", "COM10"), ("Console", "Console")]
    {
        assert_eq!(files::set_file_stem(name), stem, "{name}");
    }
}

/// A file that is not an action set file, or is too large, is refused with a message, and no
/// set is added.
#[test]
fn load_actions_refuses_a_file_that_is_not_an_action_set() {
    let mut app = app_with_sets();
    let before = set_names(&app);
    let many = json!({"format": "vcactions", "version": 1, "name": "Many", "actions": vec![json!({"name": "A", "steps": []}); 1001]});
    let steps = vec![json!({"command": "object.move"}); 10_001];
    let long = json!({"format": "vcactions", "version": 1, "name": "Long", "actions": [{"name": "A", "steps": steps}]});
    let later = json!({"format": "vcactions", "version": files::MAX_SET_VERSION + 1, "name": "S", "actions": []});
    for (data, want) in [
        (json!("GIMP Palette"), "not an action set file (expected value at line 1 column 1)"),
        (json!("{\"format\": \"vcstyles\", \"version\": 1, \"name\": \"S\", \"actions\": []}"), "not an action set file"),
        (json!(42), "not an action set file"),
        (json!(many.to_string()), "the action set file holds more than 1,000 actions"),
        (json!(long.to_string()), "an action in the action set file has more than 10,000 steps"),
        (json!(" ".repeat(files::MAX_SET_FILE + 1)), "the action set file is larger than 8 MiB"),
        (json!(later.to_string()), "the action set file needs a later version of VectorCraft"),
    ] {
        assert_eq!(app.run(LOAD_SET, json!({ "data": data })).unwrap_err(), want);
    }
    with_files(&mut app, "/sets/missing.vcactions");
    app.run(LOAD_SET, json!({})).unwrap();
    poll_picks(&mut app);
    assert_eq!(app.ui.status, "no such file");
    assert_eq!(set_names(&app), before, "no set added");
}

/// A step whose command is not known loads as it is, excluded or not and in a `command.batch`
/// step too, from `data` and from `path`: the answer lists each one and the status bar names the
/// first and how many there are. A set whose commands are all known loads with neither.
#[test]
fn load_actions_reports_steps_with_unknown_commands() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/unused.vcactions");
    let batch = json!({"commands": [{"command": "object.move", "params": {"dx": 1, "dy": 0}}, {"command": "example.unknown.inner"}]});
    let export = json!([
        {"command": "object.move", "params": {"dx": 1, "dy": 0}},
        {"command": "view.zoomIn", "params": {}},
        {"command": STOP_STEP, "params": {"message": "", "allowContinue": false}},
        {"command": "example.unknown.finish", "params": {"x": [1, 2]}},
        {"command": "command.batch", "params": batch},
        {"command": "example.unknown.off", "params": {}, "excluded": true},
    ]);
    let tidy = json!({"name": "Tidy", "steps": [{"command": "object.move", "params": {"dx": 1, "dy": 0}}]});
    let file = json!({"format": "vcactions", "version": 6, "name": "Print", "actions": [tidy, {"name": "Export", "steps": export}]}).to_string();
    let want = |action: &str| {
        json!([
            {"action": action, "actionIndex": 1, "step": 4, "stepIndex": 3, "command": "example.unknown.finish"},
            {"action": action, "actionIndex": 1, "step": 5, "stepIndex": 4, "batchStep": 2, "command": "example.unknown.inner"},
            {"action": action, "actionIndex": 1, "step": 6, "stepIndex": 5, "command": "example.unknown.off"},
        ])
    };
    let r = app.run(LOAD_SET, json!({"data": file})).unwrap();
    assert_eq!(r, json!({"set": 3, "name": "Print", "actions": 2, "unknownCommands": want("Export"), "unknownCount": 3}));
    assert_eq!(app.ui.status, "Loaded “Print”: 3 steps have unknown commands and were kept; the first: “Export”, step 4, `example.unknown.finish`");
    let loaded = set_actions(&app, 3).remove(1);
    assert_eq!(loaded.steps.len(), 6, "every step is kept");
    assert_eq!(loaded.steps[3], ActionStep::new("example.unknown.finish", json!({"x": [1, 2]})), "with its params");
    assert_eq!(loaded.disabled, BTreeSet::from([5]));
    files.borrow_mut().insert("/sets/Print.vcactions".into(), file.into_bytes());
    let r = app.run(LOAD_SET, json!({"path": "/sets/Print.vcactions"})).unwrap();
    assert_eq!((r["name"].clone(), r["unknownCommands"].clone(), r["unknownCount"].clone()), (json!("Print 2"), want("Export 2"), json!(3)));
    assert_eq!(
        app.ui.status, "Loaded “Print 2”: 3 steps have unknown commands and were kept; the first: “Export 2”, step 4, `example.unknown.finish`",
        "the action under the name it got"
    );
    let saved = set_file(&app, 4);
    assert!(saved.contains("example.unknown.finish") && saved.contains("example.unknown.inner"), "Save Actions… writes them back");
    app.ui.status.clear();
    let known = set_file(&app, 1);
    assert_eq!(app.run(LOAD_SET, json!({"data": known})).unwrap(), json!({"set": 5, "name": "Mine 2", "actions": 2}));
    assert_eq!(app.ui.status, "", "no message for a set whose commands are all known");
    let empty = json!({"format": "vcactions", "version": 1, "name": "Empty", "actions": []}).to_string();
    assert_eq!(app.run(LOAD_SET, json!({"data": empty})).unwrap(), json!({"set": 6, "name": "Empty", "actions": 0}));
    assert_eq!(app.ui.status, "");
    let twice = json!([{"name": "A", "steps": []}, {"name": "A", "steps": [{"command": "example.unknown"}]}]);
    let twice = json!({"format": "vcactions", "version": 1, "name": "Twice", "actions": twice}).to_string();
    let r = app.run(REPLACE_SET, json!({"data": twice})).unwrap();
    assert_eq!(r["unknownCommands"][0]["action"], "A 2", "Replace Actions… reports the name the action got too");
}

/// An action whose function key or color in the file is not one loads without it: the answer of
/// Load Actions… and Replace Actions… lists each one, and the status bar names the first action and
/// how many there are, after the unknown commands. An action with no key or color, or with `null` or
/// an empty color, is not reported.
#[test]
fn load_and_replace_actions_report_unknown_function_keys_and_colors() {
    let file = |actions: Value| json!({"format": "vcactions", "version": 1, "name": "Print", "actions": actions}).to_string();
    let odd = file(json!([
        {"name": "Known", "steps": [], "key": {"key": 5, "shift": true}, "color": "green"},
        {"name": "None", "steps": [], "key": null, "color": null},
        {"name": "Empty", "steps": [], "color": ""},
        {"name": "Both", "steps": [], "key": {"key": 16}, "color": "te\nal"},
        {"name": "Types", "steps": [], "key": "F5", "color": 3},
    ]));
    let want = |both: &str, types: &str| {
        json!([
            {"action": both, "actionIndex": 3, "option": "key", "value": "{\"key\":16}"},
            {"action": both, "actionIndex": 3, "option": "color", "value": "te\u{fffd}al"},
            {"action": types, "actionIndex": 4, "option": "key", "value": "F5"},
            {"action": types, "actionIndex": 4, "option": "color", "value": "3"},
        ])
    };
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({"data": odd})).unwrap();
    assert_eq!(r, json!({"set": 3, "name": "Print", "actions": 5, "unknownOptions": want("Both", "Types"), "unknownOptionCount": 4}));
    assert_eq!(app.ui.status, "Loaded “Print”: 4 unknown function keys and colors were left out; the first: “Both”");
    let options = |app: &VectorcraftApp, set: usize| {
        set_actions(app, set).iter().map(|a| (model::function_key(a), a.color.name().to_string())).collect::<Vec<_>>()
    };
    let none = (None, String::new());
    let known = (Some(FunctionKey { key: 5, cmd: false, shift: true }), "green".to_string());
    let loaded = [known, none.clone(), none.clone(), none.clone(), none];
    assert_eq!(options(&app, 3), loaded);

    let r = app.run(LOAD_SET, json!({"data": odd})).unwrap();
    assert_eq!(r["unknownOptions"], want("Both 2", "Types 2"), "the actions under the names they got");
    let files = with_files(&mut app, "/sets/Print.vcactions");
    files.borrow_mut().insert("/sets/Print.vcactions".into(), odd.clone().into_bytes());
    app.run(LOAD_SET, json!({})).unwrap();
    poll_picks(&mut app);
    assert_eq!(
        app.ui.status, "Loaded “Print 3”: 4 unknown function keys and colors were left out; the first: “Both 3”",
        "a picked file is reported once its dialog answers"
    );
    let r = app.run(REPLACE_SET, json!({"data": odd})).unwrap();
    assert_eq!((r["unknownOptions"].clone(), r["unknownOptionCount"].clone()), (want("Both", "Types"), json!(4)));
    assert_eq!(options(&app, 0), loaded);

    app.ui.status.clear();
    let saved = set_file(&app, 0);
    let r = app.run(LOAD_SET, json!({"data": saved})).unwrap();
    assert_eq!(r, json!({"set": 1, "name": "Print 2", "actions": 5}), "a saved set holds no unknown key or color");
    assert_eq!(app.ui.status, "");

    let both = file(json!([{"name": "Export", "steps": [{"command": "example.unknown"}], "color": "teal"}]));
    let r = app.run(REPLACE_SET, json!({"data": both})).unwrap();
    assert_eq!((r["unknownCount"].clone(), r["unknownOptionCount"].clone()), (json!(1), json!(1)));
    let notes = [
        "Loaded “Print”: 1 step has an unknown command and was kept: “Export”, step 1, `example.unknown`",
        "Loaded “Print”: 1 unknown function key or color was left out: “Export”",
    ];
    assert_eq!(app.status_parts(), notes);

    let many = file(json!(vec![json!({"name": "A", "steps": [], "key": 0, "color": "teal"}); 501]));
    let r = app.run(REPLACE_SET, json!({"data": many})).unwrap();
    assert_eq!((r["unknownOptions"].as_array().map(Vec::len), r["unknownOptionCount"].clone()), (Some(1000), json!(1002)));

    let odd = file(json!([
        {"name": "A", "steps": [], "key": {"alt": true, "key": 5}, "color": "x".repeat(200)},
        {"name": "B", "steps": [], "key": [5, false, true]},
    ]));
    let r = app.run(REPLACE_SET, json!({"data": odd})).unwrap();
    assert_eq!(model::function_key(&set_actions(&app, 0)[0]), None, "a key with another modifier does not load as F5");
    assert_eq!(model::function_key(&set_actions(&app, 0)[1]), Some(FunctionKey { key: 5, cmd: false, shift: true }));
    assert_eq!(r["unknownOptions"][0]["value"], "{\"alt\":true,\"key\":5}");
    assert_eq!(r["unknownOptions"][1]["value"], json!(format!("{}…", "x".repeat(80))), "a long value is cut");
}

/// Where the host can read part of a file, Load Actions… reads one byte past 8 MiB: a larger
/// file is refused without reading all of it, and a smaller one loads.
#[test]
fn load_actions_reads_a_file_no_further_than_one_byte_past_its_limit() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/big.vcactions");
    app.run(SAVE_SET, json!({"set": 1, "path": "/sets/small.vcactions"})).unwrap();
    files.borrow_mut().insert("/sets/big.vcactions".into(), vec![b' '; files::MAX_SET_FILE + 100]);
    app.services.read = Some(Box::new(|_: &str| Err("the whole file was read".to_string())));
    let asked = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let (f, a) = (files.clone(), asked.clone());
    app.services.read_head = Some(Box::new(move |path: &str, max: usize| {
        a.borrow_mut().push(max);
        let bytes = f.borrow().get(path).cloned().ok_or_else(|| "no such file".to_string())?;
        Ok(bytes.into_iter().take(max).collect())
    }));
    let before = set_names(&app);
    assert_eq!(app.run(LOAD_SET, json!({"path": "/sets/big.vcactions"})).unwrap_err(), "the action set file is larger than 8 MiB");
    assert_eq!(set_names(&app), before, "no set added");
    assert_eq!(app.run(LOAD_SET, json!({"path": "/sets/small.vcactions"})).unwrap()["name"], json!("Mine 2"));
    assert_eq!(*asked.borrow(), [files::MAX_SET_FILE + 1; 2], "each read stops one byte past the limit");
}

/// A step recorded with values that has no internal name is left out even when a command has its
/// label: a step that set an opacity does not select by opacity, and values that read like a menu
/// item do not make it one. The status bar counts the steps left out.
#[test]
fn recorded_values_keep_a_step_out() {
    let hex = |t: &str| format!("[ {} {} ]", t.len(), t.bytes().map(|b| format!("{b:02x}")).collect::<String>());
    let text = |t: &str| format!("/type (ustring) /value {}", hex(t));
    let number = || "/type (real) /value 60.0".to_string();
    let menu = |shown: &str| vec![text("some_command"), text(shown), number()];
    let steps = [
        ("Opacity", vec![number()]),
        ("Stroke Weight", vec![number()]),
        ("A Menu Step", menu("Group")),
        ("A Menu Step", vec![text("some_command"), text("Ungroup")]),
        ("Rename", vec![text("OldLayer"), text("Group")]),
        ("Group", vec![number(), text("Group"), number()]),
        ("Group", vec![]),
    ];
    let events: String = steps
        .iter()
        .enumerate()
        .map(|(i, (label, values))| {
            let params: String = values.iter().enumerate().map(|(n, v)| format!("/parameter-{} {{ {v} }} ", n + 1)).collect();
            format!("/event-{} {{ /localizedName {} /parameterCount {} {params} }} ", i + 1, hex(label), values.len())
        })
        .collect();
    let set = format!("/version 3 /name {} /action-1 {{ /name {} {events} }}", hex("Values"), hex("A"));
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": set })).unwrap();
    assert_eq!(set_actions(&app, 3)[0].steps, [ActionStep::new("object.group", json!({}))]);
    assert_eq!(r["leftOut"], 6);
    let left_out: Vec<&str> = r["skipped"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect();
    assert_eq!(left_out, ["Opacity", "Stroke Weight", "A Menu Step", "A Menu Step", "Rename", "Group"]);
    assert_eq!(app.ui.status, "Loaded “Values”: 6 steps were left out");
}

/// Load Actions… reads an `.aia` Set Selection step, found by its internal name whatever its
/// label, as a Select Object step with its note (trimmed), Case Sensitive and Whole Word, in any
/// order; a step that is off stays excluded. The set saves to VectorCraft's own file and loads
/// back the same, and playing it selects the objects with that note.
#[test]
fn load_actions_reads_set_selection_steps_as_select_object() {
    let mut reordered = set_selection_values("Größe ✓".as_bytes(), 1, 0);
    reordered.reverse();
    let events = [
        set_selection_event(1, "Set Selection", true, &set_selection_values(b" Badge front ", 0, 1)),
        set_selection_event(2, "Auswahl festlegen", true, &reordered),
        set_selection_event(3, "", false, &set_selection_values(b"Off", 1, 1)),
    ]
    .concat();
    let text = format!("/version 3 /name [ 5 4e6f746573 ] /actionCount 1 /action-1 {{ /name [ 1 41 ] /eventCount 3 {events}}}");
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": text })).unwrap();
    assert_eq!((r["leftOut"].clone(), r["skipped"].clone()), (json!(0), json!([])));
    let step = |note: &str, case_sensitive: bool, whole_word: bool| {
        ActionStep::new(SELECT_OBJECT_STEP, json!({"note": note, "caseSensitive": case_sensitive, "wholeWord": whole_word}))
    };
    let expected = [step("Badge front", true, false), step("Größe ✓", false, true), step("Off", true, true)];
    assert_eq!(set_actions(&app, 3)[0].steps, expected);
    assert_eq!(set_actions(&app, 3)[0].disabled, [2].into());

    let saved = set_file(&app, 3);
    assert!(saved.contains("\"version\": 4"), "{saved}");
    app.run(LOAD_SET, json!({ "data": saved })).unwrap();
    assert_eq!(set_actions(&app, 4)[0].steps, expected);
    assert_eq!(set_actions(&app, 4)[0].disabled, [2].into());

    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let mut ids = vec![];
    for x in [0, 50] {
        ids.push(app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    }
    app.run("attributes.set", json!({"ids": [ids[1]], "note": "Badge front"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    edit_set(&mut app, 3, |actions| actions[0].disabled = [1, 2].into());
    play(&mut app, 3, 0).unwrap();
    let selected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
    assert_eq!(selected, [ids[1]], "the step selected the object with the note");
}

/// Load Actions… picks action set files of both kinds, and a set another app saved without a
/// name takes the file's name, or `Actions` when there is no file; one named like a set in the
/// panel gets the next free number. A file that isn't UTF-8 still reads. A set past the reader's
/// caps, one whose text ends inside a block, one whose counts differ from what follows and one
/// with a damaged name are refused, and text that isn't an action set is not read.
#[test]
fn load_actions_names_another_apps_set_after_its_file() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/Mine.aia");
    let mut bytes = aia_text("", &[("One", &[("Ungroup", true)])]).into_bytes();
    bytes.extend(b"/note (\xFF)\n");
    files.borrow_mut().insert("/sets/Mine.aia".into(), bytes);
    app.run(LOAD_SET, json!({})).unwrap();
    poll_picks(&mut app);
    assert_eq!((set_names(&app)[3].as_str(), app.ui.status.as_str()), ("Mine 2", ""), "nothing was left out");
    assert_eq!(set_actions(&app, 3)[0].steps, [ActionStep::new("object.ungroup", json!({}))]);
    let actions = vec![("A", [("Group", true)].as_slice()); 1001];
    let r = app.run(LOAD_SET, json!({ "data": aia_text("Big", &actions) }));
    assert_eq!(r.unwrap_err(), "the action set file can't be read in full");
    let cut = aia_text("Cut", &[("A", &[("Group", true)])]);
    let cut = cut.trim_end().strip_suffix('}').unwrap().to_string();
    assert_eq!(app.run(LOAD_SET, json!({ "data": cut })).unwrap_err(), "the action set file can't be read in full");
    let counts = aia_text("Counts", &[("A", &[]), ("B", &[])]).replace("/actionCount 2", "/actionCount 1");
    assert_eq!(app.run(LOAD_SET, json!({ "data": counts })).unwrap_err(), "the action set file can't be read in full");
    for damaged in ["/version 3 /action-1 { /name [ 3 41 ] }", "/version 3 /name [ 3 41 ]"] {
        assert_eq!(app.run(LOAD_SET, json!({ "data": damaged })).unwrap_err(), "the action set file can't be read in full");
    }
    for not_a_set in ["/version three", "/versionX 3"] {
        assert_eq!(app.run(LOAD_SET, json!({ "data": not_a_set })).unwrap_err(), "not an action set file");
    }
    assert_eq!(set_names(&app).len(), 4, "no set added");
    let r = app.run(LOAD_SET, json!({ "data": aia_text("", &[]) })).unwrap();
    assert_eq!(r["name"], "Actions");
}

/// A step stands for a command only when no other menu command has its label, and the command is
/// recordable, runs with no values, has no dialog and sits directly in a top menu. The item of a
/// submenu stands for nothing: its label alone does not say which command it is.
#[test]
fn steps_stand_for_commands_that_run_with_no_values() {
    assert_eq!(files::step_command("Group"), Some("object.group"));
    assert_eq!(files::step_command(" GROUP... "), Some("object.group"));
    for label in ["Move", "Move…", "", "No Such Command"] {
        assert_eq!(files::step_command(label), None, "{label}");
    }
    let submenu_items = ["Opacity", "Stroke Weight", "Fill Color", "Blending Mode", "Grid", "Radial", "Create", "Delete All"];
    let matched: Vec<&str> = submenu_items.into_iter().filter(|label| files::step_command(label).is_some()).collect();
    assert!(matched.is_empty(), "{matched:?}");
    // The menu bar's Crop Image item runs another command, which opens the crop tool.
    let not_on_the_menu_bar = ["Crop Image", "Expand Gradient Mesh", "Duplicate"];
    let matched: Vec<&str> = not_on_the_menu_bar.into_iter().filter(|label| files::step_command(label).is_some()).collect();
    assert!(matched.is_empty(), "{matched:?}");
}

/// A step does not stand for a command that closes, reverts or writes documents, for Paste, for
/// Undo or Redo, or for an add-on's command: such a step is left out, and nothing is closed on
/// playback.
#[test]
fn steps_do_not_stand_for_file_commands_paste_undo_or_add_ons() {
    let labels = ["Close", "Close All", "Revert", "Export for Screens", "Paste", "Undo", "Redo", "Close Path", "Save a Timestamped Copy"];
    let matched: Vec<&str> = labels.into_iter().filter(|label| files::step_command(label).is_some()).collect();
    assert!(matched.is_empty(), "{matched:?}");
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": aia_text("Closes", &[("A", &[("Close", true), ("Group", true)])]) })).unwrap();
    assert_eq!(r["leftOut"], 1);
    assert_eq!(set_actions(&app, 3)[0].steps, [ActionStep::new("object.group", json!({}))]);
}

/// A set loaded from another app's file saves to VectorCraft's own file with its excluded steps,
/// and loads back the same.
#[test]
fn another_apps_set_saves_and_loads_back_with_its_excluded_steps() {
    let mut app = app_with_sets();
    let text = aia_text("Tidy", &[("A", &[("Group", true), ("Ungroup", false)])]);
    app.run(LOAD_SET, json!({ "data": text })).unwrap();
    let saved = set_file(&app, 3);
    let r = app.run(LOAD_SET, json!({ "data": saved })).unwrap();
    assert_eq!(r, json!({"set": 4, "name": "Tidy 2", "actions": 1}));
    assert_eq!(set_actions(&app, 4)[0].disabled, [1].into());
}

/// `ui.actionSet.save` with the set name the panel menu passes saves that set after another set
/// took its index and the current set changed, as when its file dialog answers later, through the
/// file dialog's answer; a name that no set has saves nothing, and `set` is not read.
#[test]
fn save_actions_saves_the_set_it_was_chosen_for() {
    let mut app = app_with_sets();
    let files = with_files(&mut app, "/sets/x.vcactions");
    app.run(SAVE_SET, json!({"name": "Other"})).unwrap();
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    push_set(&mut app, "Third", vec![]);
    app.ui.action_set = Some("Third".into());
    poll_picks(&mut app);
    let v: Value = serde_json::from_slice(&files.borrow()["/sets/x.vcactions"]).unwrap();
    assert_eq!(v["name"], json!("Other"), "the set chosen, not the current one");
    assert_eq!(app.run(SAVE_SET, json!({"name": "Mine", "set": 0, "path": "/sets/y.vcactions"})).unwrap_err(), "no such action set");
}

#[test]
fn a_saved_mesh_point_removal_requires_version_9() {
    let params = json!({"meshPoints": [{"id": 12, "index": 1}]});
    let nested = json!({"commands": [{"command": "edit.clear", "params": params}]});
    let preview = json!({"preview": {"command": "edit.clear", "params": params}});
    for (command, params, excluded, pointer) in [
        ("edit.clear", params, false, ""),
        ("command.batch", nested.clone(), false, "/commands/0/params"),
        ("action.batch", nested, true, "/commands/0/params"),
        ("command.batch", preview, true, "/preview/params"),
    ] {
        let mut a = action("A", &[(command, params)]);
        if excluded {
            a.disabled.insert(0);
        }
        let saved = files::write_set("Remove Points", &[a.clone()]);
        let file = serde_json::from_str::<Value>(&saved).unwrap();
        assert_eq!(file["version"], json!(9), "{command}");
        let (_, loaded) = files::read_set(&saved, "Test").unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].steps, a.steps);
        assert_eq!(loaded[0].disabled, a.disabled);
        *a.steps[0].params.pointer_mut(pointer).unwrap() = json!({"points": [{"id": 12, "index": 1}]});
        let legacy = files::write_set("Remove Points", &[a.clone()]);
        assert_eq!(serde_json::from_str::<Value>(&legacy).unwrap()["version"], json!(8), "{command}");
        let (_, loaded) = files::read_set(&legacy, "Test").unwrap();
        assert_eq!(loaded[0].steps, a.steps, "{command} at {pointer}");
    }
    let set = [action("A", &[("edit.clear", json!({"points": []}))])];
    assert_eq!(serde_json::from_str::<Value>(&files::write_set("Whole", &set)).unwrap()["version"], json!(1));
}

/// A saved Repeater make with data requires version 10, including a make in a batch preview.
#[test]
fn a_saved_repeater_make_with_data_requires_version_10() {
    let make = "object.repeater.make";
    let params = json!({
        "data": {"format": "vectorcraft.repeater.geometry", "geometry": {"extentW": 20, "extentH": 10, "spaceX": 7}}
    });
    let step = json!({"command": make, "params": params});
    let nested = json!({"commands": [step]});
    let preview = json!({"discard": true, "commands": [{"command": "select.all", "params": {}}], "preview": step});
    for (command, params, excluded) in [
        (make, params.clone(), false),
        (make, params, true),
        ("command.batch", nested.clone(), false),
        ("command.batch", preview, false),
        ("action.batch", nested, true),
    ] {
        let mut a = action("A", &[(command, params)]);
        if excluded {
            a.disabled.insert(0);
        }
        let saved = files::write_set("Repeat", std::slice::from_ref(&a));
        assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["version"], json!(10), "{command}");
        let (_, loaded) = files::read_set(&saved, "Test").unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].steps, a.steps);
        assert_eq!(loaded[0].disabled, a.disabled);
    }
    for params in [json!({}), json!({"data": null})] {
        let set = [action("A", &[(make, params)])];
        assert_eq!(serde_json::from_str::<Value>(&files::write_set("Repeat", &set)).unwrap()["version"], json!(1));
    }
}

/// A saved Repeater make with a Create Mode requires version 13, excluded and in a recorded batch too, and loads back.
/// A null one does not.
#[test]
fn a_saved_repeater_create_mode_requires_version_13() {
    let make = "object.repeater.make";
    let params = json!({"createMode": "all", "resizeChangesCount": false});
    let nested = json!({"commands": [{"command": make, "params": params}]});
    for (command, params) in [(make, params), ("command.batch", nested)] {
        let mut a = action("A", &[(command, params)]);
        a.disabled.insert(0);
        assert_eq!(saved_version(std::slice::from_ref(&a)), json!(13), "{command}");
        let (_, loaded) = files::read_set(&files::write_set("Repeat", std::slice::from_ref(&a)), "Test").unwrap();
        assert_eq!(loaded[0].steps, a.steps, "{command}");
    }
    assert_eq!(saved_version(&[action("A", &[(make, json!({"createMode": null}))])]), json!(1));
}

/// A saved effect step with an SVG filter's origin in four numbers, or a transform with such a pivot, requires version
/// 14, also in a recorded batch, and loads back. One in two numbers does not.
#[test]
fn a_saved_origin_of_four_numbers_requires_version_14() {
    for (origin, version) in [(json!([-0.5, 0.25, 0.0, 0.0]), 14), (json!([-0.5, 0.0, null, 0.0]), 14), (json!([-0.5, 0.25]), 1)] {
        let steps = [
            ("effect.setParams", json!({"index": 0, "params": {"originRel": origin}})),
            ("object.rotate", json!({"angle": 90, "originRel": origin})),
            ("object.scale", json!({"sx": 50, "sy": 200, "originRel": origin})),
            ("object.reflect", json!({"axis": "vertical", "originRel": origin})),
            ("object.shear", json!({"angle": 30, "axis": "horizontal", "originRel": origin})),
            ("object.transform", json!({"matrix": [2, 0, 0, 1, 0, 0], "originRel": origin})),
        ];
        for (command, params) in steps {
            let nested = json!({"commands": [{"command": command, "params": params}]});
            for (step, params) in [(command, params), ("command.batch", nested)] {
                let a = action("A", &[(step, params)]);
                assert_eq!(saved_version(std::slice::from_ref(&a)), json!(version), "{origin} of {command} in {step}");
                let (_, loaded) = files::read_set(&files::write_set("Origin", std::slice::from_ref(&a)), "Test").unwrap();
                assert_eq!(loaded[0].steps, a.steps, "{origin} of {command} in {step}");
            }
        }
    }
}

/// A saved step that says which gradient mesh points take a color or an opacity requires version 14, also excluded, in
/// a recorded batch and with an empty list, and loads back. A null list does not.
#[test]
fn a_saved_step_that_paints_mesh_points_requires_version_14() {
    let points = json!([{"id": 12, "points": [1, 4]}]);
    let steps = [
        ("paint.setFill", points.clone()),
        ("paint.sampleColor", points.clone()),
        ("paint.lastColor", json!([])),
        ("library.use", points.clone()),
        ("swatch.library.add", json!([])),
        ("transparency.set", points),
    ];
    for (command, meshes) in steps {
        let params = json!({"opacity": 40, "meshPoints": meshes});
        let nested = json!({"commands": [{"command": command, "params": params}]});
        for (step, params) in [(command, params), ("command.batch", nested)] {
            let mut a = action("A", &[(step, params)]);
            a.disabled.insert(0);
            assert_eq!(saved_version(std::slice::from_ref(&a)), json!(14), "{command} in {step}");
            let (_, loaded) = files::read_set(&files::write_set("Points", std::slice::from_ref(&a)), "Test").unwrap();
            assert_eq!(loaded[0].steps, a.steps, "{command} in {step}");
        }
        assert_eq!(saved_version(&[action("A", &[(command, json!({"meshPoints": null}))])]), json!(1), "{command}");
    }
}

/// A saved step that edits selected or named type paths requires the version that reads its mark. This also applies to
/// excluded steps and steps in a recorded batch, a batch preview, or a recorded Batch run. Each step loads back.
/// A mark that is false or null needs no special version.
#[test]
fn a_saved_step_on_type_paths_requires_the_version_that_reads_its_mark() {
    let steps = [
        ("paint.editGradient", "typePath", 8),
        ("paint.setFill", "recordedTypePath", 10),
        ("transparency.set", "recordedTypePath", 10),
        ("paint.editGradient", "recordedTypePath", 14),
        ("attributes.set", "recordedTypePath", 14),
        ("object.setOverprint", "recordedTypePath", 14),
        ("paint.setFill", "typePaths", 14),
        ("object.setOverprint", "typePaths", 14),
    ];
    for (command, mark, version) in steps {
        let mut params = json!({"item": null, mark: true});
        if mark == "typePaths" {
            params["ids"] = json!([42]);
        }
        let step = json!({"command": command, "params": params});
        let nested = json!({"commands": [step]});
        let preview = json!({"discard": true, "commands": [{"command": "select.all", "params": {}}], "preview": step});
        for (outer, params) in [(command, params), ("command.batch", nested.clone()), ("command.batch", preview), ("action.batch", nested)] {
            let mut a = action("A", &[(outer, params)]);
            a.disabled.insert(0);
            assert_eq!(saved_version(std::slice::from_ref(&a)), json!(version), "{mark} of {command} in {outer}");
            let (_, loaded) = files::read_set(&files::write_set("Type Paths", std::slice::from_ref(&a)), "Test").unwrap();
            assert_eq!(loaded[0].steps, a.steps, "{mark} of {command} in {outer}");
        }
        for unmarked in [json!(false), json!(null)] {
            assert_eq!(saved_version(&[action("A", &[(command, json!({mark: unmarked}))])]), json!(1), "{mark} of {command}");
        }
    }
    // The newer of the two versions a step needs.
    let points = json!({"recordedTypePath": true, "meshPoints": []});
    assert_eq!(saved_version(&[action("A", &[("paint.setFill", points)])]), json!(14));
}

/// A saved `text.setFormat` step that puts an indent marker at a place on the ruler requires version 15, also excluded
/// and in a recorded batch, and loads back. One with indents and a null position does not.
#[test]
fn a_saved_indent_marker_position_requires_version_15() {
    let positions = [
        json!({"typeSelection": true, "firstLinePosition": 70.0}),
        json!({"typeSelection": true, "leftIndentPosition": 50.0, "moveFirstLine": true}),
    ];
    for params in positions {
        let nested = json!({"commands": [{"command": "text.setFormat", "params": params}]});
        for (outer, params) in [("text.setFormat", params), ("command.batch", nested)] {
            let mut a = action("A", &[(outer, params)]);
            a.disabled.insert(0);
            assert_eq!(saved_version(std::slice::from_ref(&a)), json!(15), "{:?}", a.steps);
            let (_, loaded) = files::read_set(&files::write_set("Markers", std::slice::from_ref(&a)), "Test").unwrap();
            assert_eq!(loaded[0].steps, a.steps);
        }
    }
    let indents = json!({"leftIndent": 24, "firstLineIndent": 12, "leftIndentPosition": null});
    assert_eq!(saved_version(&[action("A", &[("text.setFormat", indents)])]), json!(1));
}

/// The version of the file that Save Actions… writes for a set with `actions`.
fn saved_version(actions: &[Action]) -> Value {
    serde_json::from_str::<Value>(&files::write_set("Repeat", actions)).unwrap()["version"].clone()
}

/// A saved step that holds a Repeater's Resize Changes Copy Count choice requires version 12: on or off, in copied
/// geometry, excluded, in a recorded batch, and in a set that also has a step whose dialog playback shows. A step
/// without a choice does not, and neither does one whose `repeaterExtent`, which older builds read, decides instead.
#[test]
fn a_saved_repeater_resize_choice_requires_version_12() {
    let stretch = json!({"sx": 200, "sy": 100, "repeaterExtentDefault": true});
    let geometry = json!({"format": "vectorcraft.repeater.geometry", "geometry": {"extentW": 20, "resizeChangesCount": false}});
    let nested = json!({"commands": [{"command": "object.scale", "params": stretch}]});
    let preview = json!({"commands": [], "preview": {"command": "object.scale", "params": stretch}});
    for (command, params) in [
        ("object.scale", stretch),
        ("object.repeater.make", json!({"resizeChangesCount": false})),
        ("object.repeater.options", json!({"angle": 10, "resizeChangesCountDefault": true})),
        ("object.repeater.geometry.paste", json!({"data": geometry})),
        ("command.batch", nested.clone()),
        ("command.batch", preview),
        ("action.batch", nested),
    ] {
        let mut a = action("A", &[("object.move", json!({"dx": 1, "dy": 0})), (command, params)]);
        assert_eq!(saved_version(std::slice::from_ref(&a)), json!(12), "{command}");
        a.disabled.insert(1);
        a.dialogs.insert(0);
        let saved = files::write_set("Repeat", std::slice::from_ref(&a));
        assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["version"], json!(12), "{command}, excluded, with a dialog");
        let (_, loaded) = files::read_set(&saved, "Test").unwrap();
        assert_eq!((&loaded[0].steps, &loaded[0].disabled, &loaded[0].dialogs), (&a.steps, &a.disabled, &a.dialogs), "{command}");
    }
    for (command, params) in [
        ("object.scale", json!({"sx": 200, "sy": 100, "repeaterExtentDefault": null})),
        ("object.scale", json!({"sx": 200, "sy": 100, "repeaterExtent": true, "repeaterExtentDefault": false})),
        ("object.repeater.options", json!({"angle": 10})),
    ] {
        assert_eq!(saved_version(&[action("A", &[(command, params)])]), json!(1), "{command}");
    }
}

/// A stretch recorded while new and older Repeaters change their copy count saves as version 12.
#[test]
fn a_recorded_stretch_that_notes_the_repeater_preference_saves_as_version_12() {
    let (mut app, _, _) = app_with_two_rectangles();
    app.run("prefs.set", json!({"key": "repeaterResizeChangesCount", "value": true})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("object.scale", json!({"sx": 200, "sy": 100})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let recorded = set_actions(&app, 0).pop().unwrap();
    assert_eq!(recorded.steps.len(), 1);
    assert_eq!(recorded.steps[0].params["repeaterExtentDefault"], json!(true));
    assert_eq!(saved_version(&[recorded]), json!(12));
}

/// An action set with a View menu step saves as version 6 and loads back with the step; one whose
/// View menu step has params that are not an object is not an action set file. A View menu step
/// in a recorded batch counts too, since playback runs it as its own step.
#[test]
fn a_saved_view_step_survives_as_version_6() {
    let (app, _) = app_with_a_view_step();
    let saved = set_file(&app, 0);
    let file: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(file["version"], json!(6), "older builds must refuse a View menu step");
    let (_, loaded) = files::read_set(&saved, "Test").unwrap();
    assert_eq!(loaded[0].steps, set_actions(&app, 0)[0].steps);
    for params in [json!(5), json!([1]), json!(null)] {
        let step = json!({"command": "view.zoomIn", "params": params});
        for step in [step.clone(), json!({"command": "command.batch", "params": {"commands": [step]}})] {
            let bad = json!({"format": "vcactions", "version": 6, "name": "Bad", "actions": [{"name": "A", "steps": [step]}]});
            assert_eq!(files::read_set(&bad.to_string(), "Test").unwrap_err(), "not an action set file", "{step}");
        }
    }
    let nested = json!({"commands": [{"command": "view.outline", "params": {}}]});
    let set = [action("A", &[("command.batch", nested)])];
    assert_eq!(serde_json::from_str::<Value>(&files::write_set("Nested", &set)).unwrap()["version"], json!(6), "a step in a recorded batch counts");
}

/// An action set with a Window menu step saves as version 12, excluded, in a recorded batch or next to
/// a step that shows its dialog too, and loads back with the step and no unknown command; one whose Window menu step has params that
/// are not an object is not an action set file.
#[test]
fn a_saved_window_step_survives_as_version_12() {
    let layers = json!({"panel": "layers", "toggle": true});
    let mut excluded = action("Excluded", &[("window.panel", layers.clone())]);
    excluded.disabled.insert(0);
    let nested = action("Nested", &[("command.batch", json!({"commands": [{"command": "window.workspace", "params": {"name": "Painting"}}]}))]);
    let mut asks = action("Asks", &[("object.move", json!({"dx": 1, "dy": 0})), ("window.panel", layers.clone())]);
    asks.dialogs.insert(0);
    let plain = action("Plain", &[("window.panel", layers), ("view.outline", json!({}))]);
    for a in [plain, excluded, nested, asks] {
        let saved = files::write_set("Windows", std::slice::from_ref(&a));
        assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["version"], json!(12), "older builds must refuse the step: {}", a.name);
        let (_, loaded) = files::read_set(&saved, "Test").unwrap();
        assert_eq!((&loaded[0].steps, &loaded[0].disabled, &loaded[0].dialogs), (&a.steps, &a.disabled, &a.dialogs), "{}", a.name);
        let r = new_app().run(LOAD_SET, json!({"data": saved})).unwrap();
        assert!(r.get("unknownCommands").is_none(), "{r}");
    }
    // A file saved before Window menu commands were steps can hold one with no params.
    let old = json!({"format": "vcactions", "version": 1, "name": "Old", "actions": [{"name": "A", "steps": [{"command": "window.control"}]}]});
    let mut app = new_app();
    app.run("file.new", json!({})).unwrap();
    let set = app.run(LOAD_SET, json!({"data": old.to_string()})).unwrap()["set"].as_u64().unwrap() as usize;
    let shown = app.ui.control_bar;
    play(&mut app, set, 0).unwrap();
    assert_eq!(app.ui.control_bar, !shown, "the step plays as the item runs");
    files::read_set(&set_file(&app, set), "Test").expect("and the set loads again after a save");
    for params in [json!(5), json!(["layers"])] {
        let steps = json!([{"command": "window.panel", "params": params}]);
        let bad = json!({"format": "vcactions", "version": 12, "name": "Bad", "actions": [{"name": "A", "steps": steps}]});
        assert_eq!(files::read_set(&bad.to_string(), "Test").unwrap_err(), "not an action set file", "{steps}");
    }
}

#[test]
fn a_saved_select_path_step_survives_and_a_damaged_one_is_refused() {
    let (mut app, _, _) = app_with_two_rectangles();
    app.run(INSERT_SELECT_PATH, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    let saved = set_file(&app, 0);
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["version"], json!(5), "older builds must refuse a Select Path step");
    let (_, loaded) = files::read_set(&saved, "Test").unwrap();
    assert_eq!(loaded[0].steps, set_actions(&app, 0)[0].steps);
    let step = set_actions(&app, 0)[0].steps[1].clone();
    let nested = json!({"commands": [{"command": SELECT_PATH_STEP, "params": step.params}]});
    let set = [action("A", &[("command.batch", nested)])];
    assert_eq!(serde_json::from_str::<Value>(&files::write_set("Nested", &set)).unwrap()["version"], json!(5), "a step in a recorded batch counts");
    let mut both = set_actions(&app, 0);
    both[0].steps.push(ActionStep::new(SELECT_OBJECT_STEP, json!({"note": "a", "caseSensitive": false, "wholeWord": false})));
    assert_eq!(serde_json::from_str::<Value>(&files::write_set("Moves", &both)).unwrap()["version"], json!(5), "with a Select Object step too");
    for params in
        [json!({"id": 3}), json!({"id": -1, "fingerprint": step.params["fingerprint"]}), json!({"id": 3, "fingerprint": "v1:xyz"}), json!(42)]
    {
        let bad = json!({"command": SELECT_PATH_STEP, "params": params});
        for s in [bad.clone(), json!({"command": "command.batch", "params": {"commands": [bad]}})] {
            let file = json!({"format": "vcactions", "version": 5, "name": "Bad", "actions": [{"name": "A", "steps": [s]}]});
            assert_eq!(files::read_set(&file.to_string(), "Test").unwrap_err(), "not an action set file", "{s}");
        }
    }
}

/// `files::step_bytes` is what a step adds to the file after another step, and
/// `files::FIRST_STEP_BYTES` less than it adds as an action's first step, with quotes,
/// backslashes, control characters, text outside ASCII, nested params, a stop that changes the
/// file's version and empty params. Excluding a step adds `files::EXCLUDED_BYTES`.
#[test]
fn step_bytes_count_what_a_step_adds_to_an_action_set_file() {
    let steps = [
        ("object.move", json!({"dx": 1, "dy": 0})),
        ("type.set", json!({"text": "say \"hi\" \\ back\tslash\nline \u{1} é 日本 🎨 </script>"})),
        ("command.batch", json!({"label": "B", "commands": [{"command": "object.move", "params": {"dx": 1, "n": {"a": [1, 2.5, {"b": null}]}}}]})),
        (STOP_STEP, json!({"message": "Paint it", "allowContinue": false})),
        ("object.group", json!({})),
        ("object.group", json!([])),
        ("object.group", Value::Null),
    ];
    for (command, params) in steps {
        for first in [true, false] {
            let group = ActionStep::new("object.group", json!({}));
            let before = if first { vec![] } else { vec![group.clone()] };
            let mut set = vec![Action::new("A", before), Action::new("B", vec![group])];
            let len = files::write_set("Set", &set).len();
            set[0].steps.push(ActionStep::new(command, params.clone()));
            let added = files::write_set("Set", &set).len() - len;
            let counted = files::step_bytes(command, &params);
            let first_bytes = if first { files::FIRST_STEP_BYTES } else { 0 };
            assert_eq!(counted + first_bytes, added, "{command} {params}, first: {first}");
        }
    }
    let mut set = vec![Action::new("A", vec![ActionStep::new("object.group", json!({"n": "日本"})); 3])];
    let len = files::write_set("Set", &set).len();
    set[0].disabled = BTreeSet::from([0, 2]);
    assert_eq!(files::write_set("Set", &set).len(), len + 2 * files::EXCLUDED_BYTES);
}

/// A step inserted from the menu saves and loads as the command and params it holds, with its
/// place and exclusion.
#[test]
fn an_inserted_menu_item_saves_and_loads() {
    let (mut app, _) = app_with_three_moves();
    app.run(INSERT_MENU_ITEM, json!({"set": 0, "action": 0, "step": 1, "command": "type.changeCase", "params": {"case": "title"}})).unwrap();
    edit_set(&mut app, 0, |actions| actions[0].disabled = BTreeSet::from([2]));
    let (_, loaded) = files::read_set(&set_file(&app, 0), "Test").unwrap();
    let action = &loaded[0];
    assert_eq!(action.steps, set_actions(&app, 0)[0].steps);
    assert_eq!(action.steps[2], ActionStep::new("type.changeCase", json!({"case": "title"})));
    assert_eq!(action.disabled, BTreeSet::from([2]));
}

#[test]
fn a_saved_stop_survives_and_older_files_still_load() {
    let (mut app, _) = app_with_a_stop(true);
    let saved = set_file(&app, 0);
    let file: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(file["version"], json!(3), "older builds must refuse a stop");
    let steps = file["actions"][0]["steps"].clone();
    assert_eq!(steps[1], json!({"command": "action.stop", "params": {"message": "Paint it", "allowContinue": true}}));
    let (_, loaded) = files::read_set(&saved, "Test").unwrap();
    assert_eq!(loaded[0].steps, set_actions(&app, 0)[0].steps);
    let mut kept = new_app();
    push_set(&mut kept, "Kept", loaded);
    let kept = model::prefs::deserialize(saved_sets(&kept)).unwrap();
    let kept = kept.actions().iter().find(|a| a.name == "Three Moves").unwrap();
    assert_eq!(kept.steps[1].params, json!({"message": "Paint it", "allowContinue": true}), "the preferences keep it too");
    edit_set(&mut app, 0, |actions| {
        actions[0].steps.remove(1);
    });
    let without = set_file(&app, 0);
    assert_eq!(serde_json::from_str::<Value>(&without).unwrap()["version"], json!(1), "a set with no stop stays version 1");
    for version in [1, 2] {
        let old =
            json!({"format": "vcactions", "version": version, "name": "Old", "actions": [{"name": "A", "steps": [{"command": "object.move"}]}]});
        assert_eq!(files::read_set(&old.to_string(), "Test").unwrap().1[0].steps.len(), 1, "version {version}");
    }
    let later = json!({"format": "vcactions", "version": files::MAX_SET_VERSION + 1, "name": "New", "actions": []});
    assert_eq!(files::read_set(&later.to_string(), "Test").unwrap_err(), "the action set file needs a later version of VectorCraft");
    for params in [json!({"message": 5}), json!({"allowContinue": "yes"}), json!(42)] {
        let stop = json!({"command": "action.stop", "params": params});
        for step in [stop.clone(), json!({"command": "command.batch", "params": {"commands": [stop]}})] {
            let bad = json!({"format": "vcactions", "version": 3, "name": "Bad", "actions": [{"name": "A", "steps": [step]}]});
            assert_eq!(files::read_set(&bad.to_string(), "Test").unwrap_err(), "not an action set file", "{step}");
        }
    }
    let bare = json!({"format": "vcactions", "version": 3, "name": "Bare", "actions": [{"name": "A", "steps": [{"command": "action.stop"}]}]});
    assert!(files::read_set(&bare.to_string(), "Test").is_ok(), "a stop may leave its params out");
    let nested = json!({"commands": [{"command": "action.stop", "params": {"message": "Inner"}}]});
    let set = [action("A", &[("command.batch", nested)])];
    assert_eq!(serde_json::from_str::<Value>(&files::write_set("Nested", &set)).unwrap()["version"], json!(3), "a stop in a recorded batch counts");
}

/// A saved Select Object step loads back as it was, in a version 4 file that older builds refuse;
/// a file whose Select Object step has bad params is refused, also inside a recorded batch.
#[test]
fn a_saved_select_object_step_survives_and_bad_ones_are_refused() {
    let (mut app, _, _) = app_with_a_noted_rect();
    app.run(INSERT_SELECT_OBJECT, json!({"set": 0, "action": 0, "note": "Badge", "wholeWord": true})).unwrap();
    let saved = set_file(&app, 0);
    let file: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(file["version"], json!(4), "older builds must refuse a Select Object step");
    assert_eq!(
        file["actions"][0]["steps"][3],
        json!({"command": "select.byNote", "params": {"note": "Badge", "caseSensitive": false, "wholeWord": true}})
    );
    let (_, loaded) = files::read_set(&saved, "Test").unwrap();
    assert_eq!(loaded[0].steps, set_actions(&app, 0)[0].steps);
    edit_set(&mut app, 0, |actions| actions[0].steps.push(ActionStep::new("action.stop", json!({"message": ""}))));
    let file: Value = serde_json::from_str(&set_file(&app, 0)).unwrap();
    assert_eq!(file["version"], json!(4), "with a stop too");
    for params in [json!({}), json!({"note": "  "}), json!({"note": 5}), json!({"note": "a", "caseSensitive": 1}), json!(null), json!(42)] {
        let step = json!({"command": "select.byNote", "params": params});
        for step in [step.clone(), json!({"command": "command.batch", "params": {"commands": [step]}})] {
            let bad = json!({"format": "vcactions", "version": 4, "name": "Bad", "actions": [{"name": "A", "steps": [step]}]});
            assert_eq!(files::read_set(&bad.to_string(), "Test").unwrap_err(), "not an action set file", "{step}");
        }
    }
    let nested = json!({"commands": [{"command": "select.byNote", "params": {"note": "Inner"}}]});
    let set = [action("A", &[("command.batch", nested)])];
    assert_eq!(serde_json::from_str::<Value>(&files::write_set("Nested", &set)).unwrap()["version"], json!(4), "a step in a recorded batch counts");
}
