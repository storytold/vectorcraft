use super::tests_support::*;
use super::*;
use craft::ui::dialog::StackDialog;
use std::collections::BTreeSet;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::toast::{Level, Toast};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::dialogs::action_stop::RecordStopDialog;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_recording.rs");

/// A recording keeps its steps when a canceled undo group drops journal entries made before the
/// recording began.
#[test]
fn a_recording_keeps_its_steps_when_a_canceled_undo_group_drops_earlier_entries() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let rect = |x: i32| json!({"x": x, "y": 10, "width": 20, "height": 20});
    for (id, p) in [
        ("file.new", json!({"width": 200, "height": 100})),
        ("file.new", json!({"width": 200, "height": 100})),
        ("document.activate", json!({"index": 0})),
        ("edit.undoGroup.begin", json!({})),
        ("shape.rectangle", rect(10)),
    ] {
        app.run(id, p).unwrap();
    }
    app.run(START_RECORDING, json!({})).unwrap();
    for (id, p) in [("document.activate", json!({"index": 1})), ("shape.rectangle", rect(50)), ("edit.undoGroup.end", json!({"cancel": true}))] {
        app.run(id, p).unwrap();
    }
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = set_actions(&app, 0).last().map(|a| a.steps.iter().map(|s| s.command.clone()).collect::<Vec<_>>());
    assert_eq!(steps, Some(vec!["document.activate".to_string(), "shape.rectangle".into(), "edit.undoGroup.end".into()]));
}

/// A recording that New Action started goes into its action wherever the action is when Stop
/// is pressed, under the name the action has then, and is dropped when the action was deleted
/// meanwhile.
#[test]
fn a_new_actions_recording_follows_its_action() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(NEW_ACTION, json!({"set": 2, "name": "Box"})).unwrap();
    app.run(DELETE_SETS, json!({"names": ["Mine"]})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(RENAME_ACTION, json!({"set": 1, "action": 0, "name": "Crate"})).unwrap();
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": true}));
    assert_eq!((action_names(&app, 1), set_actions(&app, 1)[0].steps.len()), (vec!["Crate".to_string()], 1), "the renamed action keeps the steps");
    app.run(NEW_ACTION, json!({"set": 1, "name": "Gone"})).unwrap();
    let gone = model::flat(&app.ui.actions, 1, 1).unwrap();
    app.ui.actions.delete_action(gone).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(action_names(&app, 1), ["Crate"], "the deleted action is not made again");
    assert!(app.ui.recording.is_none() && app.ui.recording_into.is_none());
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": false}), "nothing recording");
    app.run(NEW_ACTION, json!({"set": 1, "name": "Remote"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": true}));
    assert_eq!((action_names(&app, 1), set_actions(&app, 1)[1].steps.len()), (vec!["Crate".to_string(), "Remote".into()], 1));
    assert!(app.ui.recording.is_none());
}

#[test]
fn insert_menu_item_goes_into_the_recording() {
    let (mut app, _) = app_with_three_moves();
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run(INSERT_MENU_ITEM, json!({"command": "object.group"})).unwrap(), json!({"recording": true}));
    assert_eq!(app.run(INSERT_MENU_ITEM, json!({"command": "file.save"})).unwrap_err(), "no menu item that can be inserted runs this command");
    app.run(STOP_RECORDING, json!({})).unwrap();
    let recorded = set_actions(&app, 0).pop().unwrap();
    assert_eq!(recorded.steps, [ActionStep::new("object.group", json!({}))]);
}

#[test]
fn insert_select_path_goes_into_the_recording() {
    let (mut app, _, [first, _]) = app_with_two_rectangles();
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run(INSERT_SELECT_PATH, json!({})).unwrap(), json!({"recording": true}));
    assert_eq!(app.session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(first)]);
    app.run(STOP_RECORDING, json!({})).unwrap();
    let recorded = set_actions(&app, 0).pop().unwrap();
    assert_eq!(recorded.steps.len(), 1);
    assert_eq!((recorded.steps[0].command.as_str(), &recorded.steps[0].params["id"]), (SELECT_PATH_STEP, &json!(first)));
}

// PLAN: the local `stop_and_record` (and menus-w14's `stop_and_new_action` in `tests_support.rs`) lost their last callers when Record and Stop moved to `ui.action.record`/`ui.action.stop`; this file drops `stop_and_record`, menus-w14 owns the other.
#[test]
fn begin_recording_selected_action_adds_steps_without_new_action() {
    let (mut app, _) = app_with_three_moves();
    app.run(START_RECORDING, json!({"set": 0, "action": 0})).unwrap();
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(set_actions(&app, 0).len(), 1, "no new action");
    assert_eq!(step_names(&app, 0, 0), ["object.move 1", "object.move 2", "object.move 4", "object.move 8"], "added at the end");

    // With a step selected, the recorded steps go after it.
    app.run(START_RECORDING, json!({"set": 0, "action": 0, "after": 0})).unwrap();
    app.run("object.move", json!({"dx": 16, "dy": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(step_names(&app, 0, 0), ["object.move 1", "object.move 16", "object.move 2", "object.move 4", "object.move 8"]);

    // With no action selected, Begin Recording still adds a new action.
    app.run(START_RECORDING, json!({"set": 0})).unwrap();
    app.run("object.move", json!({"dx": 32, "dy": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(action_names(&app, 0), ["Three Moves", "Action 2"]);
    assert_eq!(step_names(&app, 0, 1), ["object.move 32"]);
}

#[test]
fn begin_recording_after_selected_step_preserves_order_and_exclusions() {
    let (mut app, _) = app_with_three_moves();
    let at = model::flat(&app.ui.actions, 0, 0).unwrap();
    for step in [0, 2] {
        app.ui.actions.set_step(at, step, false).unwrap();
    }
    for (params, want) in [
        (json!({"action": 0}), "no such action"),
        (json!({"set": 0, "after": 0}), "no such action"),
        (json!({"set": 1, "action": 0}), "no such action"),
        (json!({"set": 0, "action": 1}), "no such action"),
        (json!({"set": 0, "action": "0"}), "no such action"),
        (json!({"set": 0, "action": 0, "after": 3}), "no such action step"),
        (json!({"set": 0, "action": 0, "after": null}), "no such action step"),
        (json!({"set": 0, "action": 0, "after": -1}), "no such action step"),
    ] {
        assert_eq!(app.run(START_RECORDING, params.clone()).unwrap_err(), want, "{params}");
        assert!(app.ui.recording.is_none(), "{params}");
    }
    assert_eq!(app.run(START_RECORDING, json!({"set": 0, "action": 0, "after": 0})).unwrap(), json!({"set": 0, "action": 0, "name": "Three Moves"}));
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    app.run("object.move", json!({"dx": 16, "dy": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(set_actions(&app, 0).len(), 1, "no new action");
    assert_eq!(step_names(&app, 0, 0), ["object.move 1", "object.move 8", "object.move 16", "object.move 2", "object.move 4"]);
    assert_eq!(set_actions(&app, 0)[0].disabled, BTreeSet::from([0, 4]), "the steps keep whether they are excluded");
}

#[test]
fn steps_recorded_into_the_middle_of_an_action_keep_the_selected_step_and_dialog_on_their_steps() {
    let (mut app, _) = app_with_three_moves();
    let at = model::flat(&app.ui.actions, 0, 0).unwrap();
    app.run(START_RECORDING, json!({"set": 0, "action": 0, "after": 0})).unwrap();
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    app.run("object.move", json!({"dx": 16, "dy": 0})).unwrap();
    app.ui.actions_panel.selected = Some(ActionSelection::Step(at, 2));
    crate::dialogs::action_stop::open_record(&mut app, Some((0, 0)), Some(1));
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(step_names(&app, 0, 0), ["object.move 1", "object.move 8", "object.move 16", "object.move 2", "object.move 4"]);
    assert_eq!(app.ui.actions_panel.selected, Some(ActionSelection::Step(at, 4)), "the move by 4 stays selected");
    // PLAN: assumed menus-w20's `RecordStopDialog::json_fields` names the stop's place `step`, as the base dialog's field did.
    let fields = app.dialogs().and_then(|dialogs| dialogs.with(|host| host.get::<RecordStopDialog>().and_then(|d| d.json_fields())));
    assert_eq!(fields.map(|f| f["step"].clone()), Some(json!(3)), "Record Stop stays after the move by 2");
}

#[test]
fn step_edits_while_recording_into_an_action_keep_the_recording_in_place() {
    let (mut app, _) = app_with_three_moves();
    // The recording goes between the moves by 2 and 4.
    app.run(START_RECORDING, json!({"set": 0, "action": 0, "after": 1})).unwrap();
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    app.run(INSERT_STOP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    app.run(MOVE_STEP, json!({"set": 0, "action": 0, "step": 2, "before": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(step_names(&app, 0, 0), ["object.move 4", "object.move 2", STOP_STEP, "object.move 8"]);

    let (mut app, _) = app_with_three_moves();
    app.run(START_RECORDING, json!({"set": 0, "action": 0, "after": 1})).unwrap();
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    app.run(DELETE_STEP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(step_names(&app, 0, 0), ["object.move 2", "object.move 8", "object.move 4"], "a step deleted before the place");
}

#[test]
fn a_stop_inserted_while_recording_goes_at_the_recording_position() {
    let (mut app, _) = app_with_three_moves();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("object.move", json!({"dx": 1, "dy": 0})).unwrap();
    assert_eq!(app.run(INSERT_STOP, json!({"message": "Now", "allowContinue": true})).unwrap(), json!({"recording": true}));
    app.run("object.move", json!({"dx": 2, "dy": 0})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let recorded = set_actions(&app, 0).pop().unwrap();
    let ids: Vec<&str> = recorded.steps.iter().map(|s| s.command.as_str()).collect();
    assert_eq!(ids, ["object.move", STOP_STEP, "object.move"]);
    assert_eq!(recorded.steps[1].params, json!({"message": "Now", "allowContinue": true}));
}

/// A message step recorded into an action shows the message again when the action plays, and
/// adds no undo step.
#[test]
fn an_action_records_a_message_and_shows_it_again_when_played() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("app.toast", json!({"message": "Step done", "level": "success"})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    // The recording is the set's last action.
    let actions = set_actions(&app, 0);
    let last = actions.len() - 1;
    assert_eq!(actions[last].steps, [ActionStep::new("app.toast", json!({"message": "Step done", "level": "success"}))]);
    app.session.take_toasts();
    let undo = undo_steps(&app);
    play(&mut app, 0, last).unwrap();
    assert_eq!(app.session.take_toasts(), vec![Toast::new("Step done", Level::Success)]);
    assert_eq!(undo_steps(&app), undo, "a message adds no undo step");
}

#[test]
fn recorded_raster_exports_keep_the_black_output_used_to_write_them() {
    let dir = scratch_folder("black-output");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_export = false;
    app.run("file.new", json!({"width": 20, "height": 20, "colorMode": "cmyk"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let pixel = |path: &std::path::Path| {
        assert!(std::fs::metadata(path).unwrap().len() < 1024 * 1024);
        let png = image::load_from_memory(&std::fs::read(path).unwrap()).unwrap().to_rgba8();
        png.get_pixel(10, 10).0
    };
    for (id, name, format) in [
        ("file.export.png", "Art.png", "png"),
        ("file.exportAs", "Art.bmp", "bmp"),
        ("document.exportSelection", "Selection.png", "png"),
        ("document.exportForOffice", "Office.png", "png"),
        ("file.saveForWeb", "Web.png", "png24"),
    ] {
        let path = dir.join(name);
        let mut params = json!({"path": path});
        // Save for Web has no resolution setting: it writes a pixel for each point.
        if id != "file.saveForWeb" {
            params["ppi"] = json!(72);
        }
        if matches!(id, "file.exportAs" | "document.exportSelection" | "file.saveForWeb") {
            params["format"] = json!(format);
        }
        for (before, after, rich) in [("rich", "accurate", true), ("accurate", "rich", false)] {
            app.session.prefs.black_output = before.into();
            app.run(START_RECORDING, json!({})).unwrap();
            app.run(id, params.clone()).unwrap();
            app.run(STOP_RECORDING, json!({})).unwrap();
            assert_eq!(recorded_steps(&app)[0].params["richBlack"], rich);
            let original = pixel(&path);
            assert_eq!(original[..3] == [0, 0, 0], rich, "{id}");
            std::fs::remove_file(&path).unwrap();
            app.session.prefs.black_output = after.into();
            let last = set_actions(&app, 0).len() - 1;
            play(&mut app, 0, last).unwrap();
            assert_eq!(pixel(&path), original, "{id}");
            std::fs::remove_file(&path).unwrap();
        }
    }
    let path = dir.join("Explicit.png");
    for id in ["file.export.png", "file.saveForWeb"] {
        assert!(app.run(id, json!({"path": path, "richBlack": "false"})).is_err(), "{id}");
    }
    app.run("file.export.png", json!({"path": path, "ppi": 72, "richBlack": false})).unwrap();
    assert_ne!(pixel(&path)[..3], [0, 0, 0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recorded_non_pdf_exports_ignore_an_unavailable_pdf_preset() {
    let dir = scratch_folder("unused-pdf-preset");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_export = false;
    app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let png = dir.join("Art.png");
    let svg = dir.join("Art.svg");
    let selection = dir.join("Selection.png");
    app.run(START_RECORDING, json!({})).unwrap();
    app.ui.answering_control = true;
    for path in [&png, &svg] {
        let result = app.run("file.exportAs", json!({"path": path, "preset": "Unavailable"})).unwrap();
        assert!(
            result["warnings"].as_array().unwrap().iter().any(|note| note.as_str().is_some_and(|note| note.starts_with("`preset` was not used")))
        );
    }
    app.run("document.exportSelection", json!({"path": selection, "preset": "Unavailable"})).unwrap();
    app.ui.answering_control = false;
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(recorded_steps(&app).len(), 3);
    for path in [&png, &svg, &selection] {
        std::fs::remove_file(path).unwrap();
    }
    let last = set_actions(&app, 0).len() - 1;
    play(&mut app, 0, last).unwrap();
    for path in [&png, &svg, &selection] {
        assert!(path.is_file(), "{}", path.display());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recorded_native_copies_keep_the_compression_preference_used_to_write_them() {
    let dir = scratch_folder("save-compression");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_save = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    for compress in [false, true] {
        let path = dir.join("Copy.vectorcraft");
        app.session.prefs.use_compression = compress;
        app.run(START_RECORDING, json!({})).unwrap();
        app.run("file.saveCopy", json!({"path": path})).unwrap();
        app.run(STOP_RECORDING, json!({})).unwrap();
        let gzip = || {
            assert!(std::fs::metadata(&path).unwrap().len() < 1024 * 1024);
            std::fs::read(&path).unwrap().starts_with(&[0x1f, 0x8b])
        };
        assert_eq!(gzip(), compress);
        std::fs::remove_file(&path).unwrap();
        app.session.prefs.use_compression = !compress;
        let last = set_actions(&app, 0).len() - 1;
        play(&mut app, 0, last).unwrap();
        assert_eq!(gzip(), compress);
        std::fs::remove_file(&path).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replayed_save_as_remembers_only_explicit_compression() {
    let dir = scratch_folder("save-as-compression");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_save = false;
    for explicit in [false, true] {
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        let path = dir.join(if explicit { "Explicit.vectorcraft" } else { "Preference.vectorcraft" });
        let gzip = || {
            assert!(std::fs::metadata(&path).unwrap().len() < 1024 * 1024);
            std::fs::read(&path).unwrap().starts_with(&[0x1f, 0x8b])
        };
        let invalid = json!({"path": path, "compress": true, "rememberCompression": "false"});
        assert!(app.run("file.saveAs", invalid).unwrap_err().contains("`rememberCompression` must be true or false"));
        assert!(!path.exists());
        let mut params = json!({"path": path});
        if explicit {
            params["compress"] = json!(true);
        }
        app.session.prefs.use_compression = true;
        app.run(START_RECORDING, json!({})).unwrap();
        app.run("file.saveAs", params).unwrap();
        app.run(STOP_RECORDING, json!({})).unwrap();
        assert!(gzip());
        std::fs::remove_file(&path).unwrap();
        let last = set_actions(&app, 0).len() - 1;
        play(&mut app, 0, last).unwrap();
        assert!(gzip());
        app.session.prefs.use_compression = false;
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.ui.answering_control = true;
        let saved = app.run("file.save", json!({})).unwrap();
        app.ui.answering_control = false;
        assert_eq!(saved["path"], json!(path));
        assert_eq!(gzip(), explicit);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save As, Save a Copy and Save given while an action records are its steps, as the engine
/// commands they stand for with their paths (none for a Save of the document's own file), in the
/// order they were given, also with Background Save on, and playing the action writes the files
/// again. While the recorded document is open, playing the action on another one stops at the
/// Save As and writes nothing: the file is the recorded document's.
#[test]
fn saves_while_recording_are_steps_that_write_the_files_again() {
    let dir = scratch_folder("saves");
    let (poster, copy) = (dir.join("Poster.vectorcraft"), dir.join("Copy.vectorcraft"));
    let (poster, copy) = (poster.to_string_lossy().into_owned(), copy.to_string_lossy().into_owned());
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_save = true;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.saveAs", json!({"path": poster})).unwrap();
    app.run("file.saveCopy", json!({"path": copy})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("file.save", json!({})).unwrap();
    // A Save that automation asks for resolves the document's own file as its path.
    app.run("shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20})).unwrap();
    app.ui.answering_control = true;
    app.run("file.save", json!({})).unwrap();
    app.ui.answering_control = false;
    app.run(STOP_RECORDING, json!({})).unwrap();
    let ids: Vec<String> = recorded_steps(&app).iter().map(|s| s.command.clone()).collect();
    assert_eq!(ids, ["file.saveAs", "file.saveCopy", "shape.rectangle", "document.save", "shape.rectangle", "document.save"]);
    let steps = recorded_steps(&app);
    assert_eq!((&steps[0].params["path"], &steps[1].params["path"]), (&json!(poster), &json!(copy)));
    for save in [&steps[3], &steps[5]] {
        assert_eq!(save.params.get("path"), None, "a Save of the document's own file saves the document it plays on");
    }
    for file in [&poster, &copy] {
        std::fs::remove_file(file).unwrap();
    }
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let last = set_actions(&app, 0).len() - 1;
    let refused = play(&mut app, 0, last).unwrap_err();
    assert!(refused.starts_with("action step 1 (`file.saveAs`) failed"), "{refused}");
    assert!(!std::path::Path::new(&poster).exists() && !std::path::Path::new(&copy).exists(), "the refused action writes nothing");
    assert_eq!(app.session.doc().unwrap().path, None, "the document keeps no file");
    let recorded = app.session.documents().iter().position(|d| d.path.as_ref() == Some(&poster)).expect("the recorded document is open");
    app.session.execute("file.close", &json!({"index": recorded})).unwrap();
    play(&mut app, 0, last).unwrap();
    assert!(std::path::Path::new(&poster).is_file() && std::path::Path::new(&copy).is_file(), "playing the action writes both files");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export As, the PNG export, Save as PDF and Export Selection given while an action records are
/// steps that name their files and the formats they wrote, in the order they were given, also with
/// Background Export on, and playing the action writes the files again.
#[test]
fn exports_while_recording_are_steps_that_write_the_files_again() {
    let dir = scratch_folder("exports");
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let (svg, png, pdf, sel) = (file("Art.svgz"), file("Art.png"), file("Art.pdf"), file("Selection.png"));
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_export = true;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.exportAs", json!({"path": svg, "format": "svg"})).unwrap();
    app.run("file.export.png", json!({"path": png, "ppi": 72})).unwrap();
    app.run("file.export.pdf", json!({"path": pdf})).unwrap();
    app.run("document.exportSelection", json!({"path": sel, "format": "png"})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps: Vec<(String, Value, Value)> =
        recorded_steps(&app).into_iter().map(|s| (s.command, s.params["path"].clone(), s.params["format"].clone())).collect();
    assert_eq!(
        steps,
        [
            ("document.export".to_string(), json!(svg), json!("svgz")),
            ("document.export".into(), json!(png), json!("png")),
            ("document.exportPdf".into(), json!(pdf), Value::Null),
            ("document.exportSelection".into(), json!(sel), json!("png")),
        ]
    );
    assert_eq!(recorded_steps(&app)[1].params["ppi"], json!(72), "the step keeps the export's options");
    for f in [&svg, &png, &pdf, &sel] {
        std::fs::remove_file(f).unwrap();
    }
    let last = set_actions(&app, 0).len() - 1;
    play(&mut app, 0, last).unwrap();
    for f in [&svg, &png, &pdf, &sel] {
        assert!(std::path::Path::new(f).is_file(), "playing the action writes {f}");
    }
    assert!(std::fs::read(&svg).unwrap().starts_with(&[0x1f, 0x8b]), "the played step writes the SVG compressed");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A recorded Save As and PNG export played by Batch with Override Save and Override Export write
/// each source file's copy and image into the destination folder, under the source file's name.
#[test]
fn recorded_saves_and_exports_play_in_batch_into_the_destination_folder() {
    let dir = scratch_folder("batch");
    let (src, dest) = (dir.join("src"), dir.join("dest"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let mut app = with_disk(app_with_sets());
    // The source file is on disk before the batch reads the folder.
    app.session.prefs.background_save = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": src.join("One.vectorcraft").to_string_lossy()})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.saveAs", json!({"path": file("Recorded.vectorcraft")})).unwrap();
    app.run("file.export.png", json!({"path": file("Recorded.png"), "ppi": 72})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let commands: Vec<Value> = recorded_steps(&app).into_iter().map(|s| json!({"command": s.command, "params": s.params})).collect();
    assert_eq!(commands.len(), 2, "{commands:?}");
    let r = app
        .session
        .execute(
            "action.batch",
            &json!({
                "folder": src.to_string_lossy(),
                "destination": "none",
                "destinationFolder": dest.to_string_lossy(),
                "overrideSave": true,
                "overrideExport": true,
                "commands": commands
            }),
        )
        .unwrap();
    assert_eq!(r["failed"], 0, "{r}");
    let mut written: Vec<String> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    written.sort();
    assert_eq!(written, ["One.png", "One.vectorcraft"], "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A save or a Save as PDF whose save panel is canceled while an action records writes nothing
/// and is not a step; one whose panel is answered is a step with the picked path.
#[test]
fn a_save_panel_records_only_the_file_it_picks() {
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx().clone().expect("a window context");
    with_files(&mut app, "");
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run("file.saveCopy", json!({})).unwrap(), json!({"pending": "fileDialog"}));
    picker.cancel();
    crate::tests::picks::poll(&mut app, &ctx);
    app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})).unwrap();
    picker.cancel();
    crate::tests::picks::poll(&mut app, &ctx);
    assert_eq!(app.run("file.saveCopy", json!({})).unwrap(), json!({"pending": "fileDialog"}));
    picker.answer_saved("/docs/Picked.vectorcraft", None);
    crate::tests::picks::poll(&mut app, &ctx);
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.iter().map(|s| s.command.as_str()).collect::<Vec<_>>(), ["file.saveCopy"], "the canceled panels are no steps");
    assert_eq!(steps[0].params["path"], json!("/docs/Picked.vectorcraft"));
}

/// A Save As to a name without a known extension and without a `format` records the format the
/// save resolved and wrote, so playing it on another document writes that format again.
#[test]
fn a_save_without_a_recognized_extension_records_its_resolved_format() {
    let dir = scratch_folder("resolved-format");
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let path = file("Copy.unknown");
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": file("Original.svg"), "format": "svg", "svg": {"decimals": 3}})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.saveAs", json!({"path": path, "svg": {"decimals": 3}})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps[0].params["format"], json!("vectorcraft"), "{}", steps[0].params);
    assert_eq!(steps[0].params["path"], json!(path));
    let written = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    // The recorded document, whose file this is, closes before the action saves another one there.
    app.session.execute("file.close", &json!({})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let last = set_actions(&app, 0).len() - 1;
    play(&mut app, 0, last).unwrap();
    let played = std::fs::read(&path).unwrap();
    assert_eq!(played.get(..4), written.get(..4), "playback writes the format the save wrote");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Save naming the document's own file and format plays as a plain Save on another saved document.
#[test]
fn an_in_place_save_plays_on_a_document_saved_in_another_format() {
    let dir = scratch_folder("play-in-place");
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let original = file("Original.vectorcraft");
    let playback = file("Playback.svg");
    let mut app = with_disk(app_with_sets());
    // The saves outside the recording make their files the documents' own before they return.
    app.session.prefs.background_save = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": original})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.save", json!({"path": original, "format": "vectorcraft", "options": {"version": 3}})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let before = std::fs::read(&original).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": playback, "svg": {"decimals": 3}})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    std::fs::remove_file(&playback).unwrap();
    let last = set_actions(&app, 0).len() - 1;
    play(&mut app, 0, last).unwrap();
    assert!(std::fs::read_to_string(&playback).unwrap().contains("<svg"));
    assert_eq!(std::fs::read(&original).unwrap(), before);
    assert_eq!(recorded_steps(&app)[0].params, json!({}));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Action playback stops at an in-place Save when the active document has no file to save to.
#[test]
fn an_in_place_save_fails_playback_without_a_file_of_its_own() {
    let dir = scratch_folder("play-without-file");
    let original = dir.join("Original.vectorcraft");
    let export = dir.join("Later.png");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_save = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": original.to_string_lossy()})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.save", json!({"path": original.to_string_lossy()})).unwrap();
    app.run("file.export.png", json!({"path": export.to_string_lossy(), "ppi": 72})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    std::fs::remove_file(&export).unwrap();
    assert_eq!(recorded_steps(&app)[0].params, json!({}));
    let last = set_actions(&app, 0).len() - 1;
    for (converted, recovered) in [(false, false), (true, false), (false, true)] {
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        if converted || recovered {
            let st = app.session.active_mut().unwrap();
            st.path = Some(original.to_string_lossy().into_owned());
            st.converted = converted;
            st.recovered = recovered;
        }
        let reply = app.session.execute("document.save", &json!({})).unwrap();
        assert!(reply.get("path").is_none() && reply["dataBase64"].is_string());
        assert_eq!(play(&mut app, 0, last).unwrap_err(), "action step 1 (`document.save`) failed: the document has no file of its own to save to");
        assert!(!export.exists(), "playback stops before the export");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A recorded PDF copy made with defaults ignores the PDF options remembered by the playback document.
#[test]
fn a_fixed_save_with_default_options_ignores_playback_documents_options() {
    let dir = scratch_folder("fixed-save-default-options");
    let copy = dir.join("Copy.pdf");
    let playback = dir.join("Playback.pdf");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_save = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.saveCopy", json!({"path": copy.to_string_lossy()})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let encrypted = |path: &std::path::Path| {
        assert!(std::fs::metadata(path).unwrap().len() < 1024 * 1024);
        std::fs::read(path).unwrap().windows(b"/Encrypt".len()).any(|bytes| bytes == b"/Encrypt")
    };
    assert!(!encrypted(&copy));
    app.run("file.saveAs", json!({"path": playback.to_string_lossy(), "security": {"openPassword": "secret"}})).unwrap();
    assert!(encrypted(&playback));
    std::fs::remove_file(&copy).unwrap();
    let last = set_actions(&app, 0).len() - 1;
    play(&mut app, 0, last).unwrap();
    assert!(!encrypted(&copy), "playback writes the copy with the original default security settings");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Save to the document's own file in another format keeps its path in the step: a Save without
/// a path in that format would not write the file when played.
#[test]
fn a_save_to_its_own_file_in_another_format_keeps_the_path() {
    let dir = scratch_folder("own-format");
    let poster = dir.join("Poster.vectorcraft").to_string_lossy().into_owned();
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": poster})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.save", json!({"path": poster, "format": "vectorcraft"})).unwrap();
    app.run("file.save", json!({"path": poster, "format": "svg"})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.iter().map(|s| s.command.as_str()).collect::<Vec<_>>(), ["document.save", "document.save"]);
    assert_eq!(steps[0].params.get("path"), None, "its own format saves the document it plays on");
    assert_eq!(steps[1].params["path"], json!(poster), "another format keeps the path");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Save to the document's own file without a `format` compares the format the save resolves
/// from the name with the document's own before it leaves the path out of the step.
#[test]
fn a_save_to_its_own_file_resolves_the_extension_before_removing_the_path() {
    let dir = scratch_folder("own-extension");
    let poster = dir.join("Poster.vectorcraft").to_string_lossy().into_owned();
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": poster, "format": "svg", "svg": {"decimals": 3}})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.save", json!({"path": poster})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps[0].params["path"], json!(poster));
    assert_eq!(steps[0].params["format"], json!("vectorcraft"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_screen_export_downloads_are_not_recorded() {
    check_multi_file_export_download(|app| {
        app.run("file.exportForScreens", json!({"formats": [{"format": "png"}]})).unwrap();
    });
}

#[test]
fn web_asset_export_downloads_are_not_recorded() {
    check_multi_file_export_download(|app| {
        let assets = app.run("assets.list", json!({})).unwrap();
        let id = assets["assets"][0]["id"].as_u64().unwrap();
        crate::panels::asset_export::export(app, vec![id]);
    });
}

fn check_multi_file_export_download(export: impl FnOnce(&mut VectorcraftApp)) {
    let downloads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let received = downloads.clone();
    let mut app = app_with_sets();
    app.services.download = Some(Box::new(move |name, bytes| {
        received.borrow_mut().push((name.to_string(), bytes.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap();
    app.run("assets.add", json!({"multiple": false})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 3, "y": 3, "width": 5, "height": 5})).unwrap();
    export(&mut app);
    let downloads = downloads.borrow();
    let [(name, bytes)] = downloads.as_slice() else { panic!("expected one download, got {}", downloads.len()) };
    assert!(name.ends_with(".png"), "{name}");
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{name}");
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert_eq!(recorded_steps(&app).iter().map(|step| step.command.as_str()).collect::<Vec<_>>(), ["shape.rectangle"]);
}

#[test]
fn single_export_downloads_are_not_recorded() {
    let downloads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let received = downloads.clone();
    let mut app = app_with_sets();
    app.services.download = Some(Box::new(move |name, bytes| {
        received.borrow_mut().push((name.to_string(), bytes.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.exportAs", json!({"path": "Art.svg", "format": "svg"})).unwrap();
    app.run("file.export.png", json!({"path": "Art.png", "ppi": 72})).unwrap();
    app.run("file.export.pdf", json!({"path": "Art.pdf"})).unwrap();
    app.run("document.exportSelection", json!({"path": "Selection.svg", "format": "svg"})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert!(recorded_steps(&app).is_empty());
    let downloads = downloads.borrow();
    assert_eq!(downloads.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Art.svg", "Art.png", "Art.pdf", "Selection.svg"]);
    assert!(downloads.iter().all(|(_, bytes)| !bytes.is_empty()));
}
