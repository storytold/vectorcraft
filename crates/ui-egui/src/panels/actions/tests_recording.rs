use super::tests_support::*;
use super::*;
use craft::ui::dialog::StackDialog;
use std::collections::BTreeSet;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::toast::{Level, Toast};

use crate::dialogs::action_stop::RecordStopDialog;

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

/// A folder of its own for one test's files, empty.
fn scratch_folder(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vectorcraft-actions-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `app` writing and reading files on disk, as the desktop app does, also from a background save
/// or export.
fn with_disk(mut app: VectorcraftApp) -> VectorcraftApp {
    app.services.write = Some(Box::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.services.write_shared = Some(std::sync::Arc::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string())));
    app
}

/// The steps of the action the last recording made, the set's last action.
fn recorded_steps(app: &VectorcraftApp) -> Vec<ActionStep> {
    set_actions(app, 0).pop().map(|a| a.steps).unwrap_or_default()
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
        let mut params = json!({"path": path, "ppi": 72});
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
fn recorded_pdf_exports_and_saves_keep_the_resolved_preset() {
    let dir = scratch_folder("saved-pdf-preset");
    let mut app = with_disk(app_with_sets());
    app.session.prefs.background_save = false;
    app.session.prefs.background_export = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let invalid = dir.join("Invalid.pdf");
    assert!(app.run("file.export.pdf", json!({"path": invalid, "preset": 42})).is_err());
    assert!(!invalid.exists());
    app.run("pdf.preset.save", json!({"name": "Custom", "compatibility": "1.5", "preserveEditing": false})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    let destinations = [
        ("file.export.pdf", dir.join("Export.pdf")),
        ("file.exportAs", dir.join("Generic.pdf")),
        ("document.exportSelection", dir.join("Selection.pdf")),
        ("file.saveCopy", dir.join("Copy.pdf")),
    ];
    for (id, path) in &destinations {
        app.run(id, json!({"path": path, "preset": "Custom", "compression": {"compressText": false}})).unwrap();
    }
    let locked = dir.join("Locked.pdf");
    app.run("file.export.pdf", json!({"path": locked, "preset": "Custom", "security": {"openPassword": "secret"}})).unwrap();
    assert_eq!(app.ui.status, recording::PASSWORD_NOT_RECORDED);
    assert!(locked.is_file());
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.len(), destinations.len());
    for (step, (_, path)) in steps.iter().zip(&destinations) {
        let options = step.params.get("options").unwrap_or(&step.params);
        assert_eq!(options.get("preset"), None);
        assert_eq!(options["compatibility"], "1.5");
        assert_eq!(options["preserveEditing"], false);
        assert_eq!(options["compression"]["compressText"], false);
        assert!(std::fs::metadata(path).unwrap().len() < 1024 * 1024);
        assert!(std::fs::read(path).unwrap().starts_with(b"%PDF-1.5"));
    }
    app.run("pdf.preset.save", json!({"name": "Custom", "compatibility": "1.7"})).unwrap();
    let last = set_actions(&app, 0).len() - 1;
    for delete in [false, true] {
        if delete {
            app.run("pdf.preset.delete", json!({"name": "Custom"})).unwrap();
        }
        for (_, path) in &destinations {
            std::fs::remove_file(path).unwrap();
        }
        play(&mut app, 0, last).unwrap();
        for (_, path) in &destinations {
            assert!(std::fs::metadata(path).unwrap().len() < 1024 * 1024);
            assert!(std::fs::read(path).unwrap().starts_with(b"%PDF-1.5"));
        }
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
/// again.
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

#[test]
fn recorded_text_exports_write_the_same_text_as_export_as() {
    let dir = scratch_folder("text-selection");
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "Unselected"})).unwrap();
    let selected = app.run("text.create", json!({"x": 10, "y": 50, "text": "Selected"})).unwrap();
    app.run("select.set", json!({"ids": [selected["id"]]})).unwrap();

    let whole: &[u8] = b"Unselected\nSelected\n";
    let part: &[u8] = b"Selected\n";
    for (name, switches, command, expected) in [
        ("enabled.txt", json!({"selectionOnly": true, "selectedOnly": false}), "document.export", part),
        ("disabled.txt", json!({"selectionOnly": false}), "document.export", whole),
        ("default.txt", json!({}), "document.export", whole),
        ("generic.txt", json!({"selectionOnly": false, "selectedOnly": true}), "document.export", part),
        ("cropped.txt", json!({"selectionOnly": false, "exportSelection": true}), "document.exportSelection", part),
    ] {
        let path = dir.join(name);
        let mut params = switches.clone();
        params["path"] = json!(path.to_string_lossy());
        params["encoding"] = json!("utf8");
        params["lineEndings"] = json!("lf");
        app.run(START_RECORDING, json!({})).unwrap();
        app.run("file.exportAs", params).unwrap();
        app.run(STOP_RECORDING, json!({})).unwrap();

        let steps = recorded_steps(&app);
        assert_eq!(steps.len(), 1, "{name}");
        assert_eq!(steps[0].command, command, "{name}");
        assert_eq!(steps[0].params["format"], "txt", "{name}");
        assert_eq!(steps[0].params.get("selectionOnly"), switches.get("selectionOnly"), "{name}");
        assert_eq!(steps[0].params.get("selectedOnly"), switches.get("selectedOnly"), "{name}");
        assert!(steps[0].params.get("exportSelection").is_none(), "{name}");

        let written = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let last = set_actions(&app, 0).len() - 1;
        play(&mut app, 0, last).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), expected, "action playback with {switches}");
        assert_eq!(written, expected, "direct Export As with {switches}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_as_refuses_invalid_text_selection_without_writing_or_recording() {
    let dir = scratch_folder("invalid-text-selection");
    let path = dir.join("Art.txt");
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "Unselected"})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();

    for (selection_only, message) in [(json!("true"), "selectionOnly"), (json!(true), "select something to export")] {
        let error = app.run("file.exportAs", json!({"path": path.to_string_lossy(), "selectionOnly": selection_only})).unwrap_err();
        assert!(error.contains(message), "{error}");
        assert!(!path.exists());
        assert!(recorded_steps_now(&app).is_empty());
    }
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
    let ctx = app.ui_ctx.clone().expect("a window context");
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

/// A Save As whose save options dialog follows the save panel records the options chosen there
/// with the picked path, once the file is written.
#[test]
fn a_save_as_records_the_options_its_dialog_chose() {
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx.clone().expect("a window context");
    with_files(&mut app, "");
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run("file.saveAs", json!({})).unwrap(), json!({"pending": "fileDialog"}));
    picker.answer_saved("/docs/Picked.vectorcraft", None);
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(recorded_steps_now(&app).is_empty(), "nothing is written while the options dialog is open");
    let options =
        crate::tests::picks::open_dialogs(&app).into_iter().rfind(|d| d.key.as_deref() == Some("saveOptions")).expect("the save options follow");
    crate::tests::picks::answer_dialog(&mut app, options.id, &[], true);
    crate::tests::picks::poll(&mut app, &ctx);
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.iter().map(|s| s.command.as_str()).collect::<Vec<_>>(), ["file.saveAs"]);
    assert_eq!(steps[0].params["path"], json!("/docs/Picked.vectorcraft"));
    assert!(steps[0].params.get("options").is_some_and(Value::is_object), "the dialog's options are in the step: {}", steps[0].params);
}

/// A save or an export recorded as the 10,001st step of an action writes nothing, and its
/// error and the status bar name the limit; the recording goes on.
#[test]
fn a_save_or_export_past_the_step_limit_writes_nothing() {
    let dir = scratch_folder("limit");
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    for _ in 0..files::MAX_ACTION_STEPS {
        app.session.journal.push(("object.group".to_string(), json!({})));
    }
    let journal = app.session.journal.len();
    let limit = "the action already has 10,000 steps";
    for (id, name) in [("file.saveAs", "Poster.vectorcraft"), ("file.exportAs", "Art.svg"), ("file.export.pdf", "Art.pdf")] {
        let path = dir.join(name).to_string_lossy().into_owned();
        assert_eq!(app.run(id, json!({"path": path})).unwrap_err(), limit, "{id}");
        assert!(!std::path::Path::new(&path).exists(), "{id} writes nothing");
        assert_eq!((app.session.journal.len(), app.ui.status.as_str()), (journal, limit), "{id}");
    }
    assert!(app.ui.recording.is_some(), "the recording goes on");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Save as PDF given a password while an action records writes the file, is not a step (an
/// action file would hold the password, and a step without it would write an unprotected PDF),
/// and the status bar says why.
#[test]
fn a_pdf_with_a_password_is_written_but_not_recorded() {
    let dir = scratch_folder("password");
    let pdf = dir.join("Locked.pdf").to_string_lossy().into_owned();
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.export.pdf", json!({"path": pdf, "security": {"openPassword": "secret"}})).unwrap();
    assert!(std::path::Path::new(&pdf).is_file(), "the PDF is written");
    assert_eq!(app.ui.status, recording::PASSWORD_NOT_RECORDED);
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert!(recorded_steps(&app).is_empty(), "{:?}", recorded_steps(&app));

    let unlocked = dir.join("Unlocked.pdf").to_string_lossy().into_owned();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.export.pdf", json!({"path": unlocked, "security": {"openPassword": null}})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.len(), 1, "a null password allows the export to be recorded");
    assert_eq!(steps[0].params["path"], json!(unlocked));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Bytes made before the save panel opened are written once a file is picked, but are not a step
/// when the document changed while the panel was open: the played step would export the changed
/// document. The status bar says why.
#[test]
fn an_export_whose_document_changed_while_its_panel_was_open_is_not_recorded() {
    stale_exports("stale", false);
}

/// An export whose step is left out because the document changed while its save panel was open
/// is written even when that change filled the action's last free step.
#[test]
fn a_stale_export_is_written_when_an_edit_fills_the_last_recording_slot() {
    stale_exports("stale-full", true);
}

/// Save as PDF while an action records, with an edit made while its save panel is open (with
/// `full`, into the action's last free step): the file the panel picks is written, it is not a
/// step, and the status bar says why.
fn stale_exports(test: &str, full: bool) {
    let dir = scratch_folder(test);
    let path = dir.join("Art.pdf").to_string_lossy().into_owned();
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx.clone().expect("a window context");
    with_files(&mut app, "");
    let mut app = with_disk(app);
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    if full {
        for _ in 0..files::MAX_ACTION_STEPS - 1 {
            app.session.journal.push(("object.group".to_string(), json!({})));
        }
    }
    app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let journal = app.session.journal.len();
    picker.answer_saved(&path, None);
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(std::path::Path::new(&path).is_file(), "the PDF made before the edit is written");
    assert_eq!(app.ui.status, recording::CHANGED_NOT_RECORDED);
    assert_eq!(app.session.journal.len(), journal, "the export is not journaled");
    app.run(STOP_RECORDING, json!({})).unwrap();
    if !full {
        let ids: Vec<String> = recorded_steps(&app).into_iter().map(|s| s.command).collect();
        assert_eq!(ids, ["shape.rectangle"]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save as PDF leaves a step out when canceling an undo group changes its artwork and preserves the journal length.
#[test]
fn a_pdf_export_is_not_recorded_after_a_same_length_journal_rewrite() {
    stale_rewritten_export("rewritten-pdf", "Art.pdf", |app| app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})));
}

/// Export As leaves a step out when canceling an undo group changes its snapshot and preserves the journal length.
#[test]
fn an_export_as_is_not_recorded_after_a_same_length_journal_rewrite() {
    stale_rewritten_export("rewritten-export-as", "Art.svg", |app| crate::io::export(app, Some("svg"), None, &json!({})));
}

/// Opens a save panel for an export, then replaces its source artwork without changing the journal length.
fn stale_rewritten_export(test: &str, name: &str, export: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>) {
    let dir = scratch_folder(test);
    let path = dir.join(name).to_string_lossy().into_owned();
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx.clone().expect("a window context");
    with_files(&mut app, "");
    let mut app = with_disk(app);
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(export(&mut app).unwrap(), json!({"pending": "fileDialog"}));
    let (rewrites, len) = (app.session.journal.rewrites(), app.session.journal.len());
    app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
    assert_ne!(app.session.journal.rewrites(), rewrites);
    if app.session.journal.len() < len {
        app.run("shape.rectangle", json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    assert_eq!(app.session.journal.len(), len, "the journal is back to the length it had when the panel opened");
    picker.answer_saved(&path, None);
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(std::path::Path::new(&path).is_file(), "the export is written");
    assert_eq!(app.ui.status, recording::CHANGED_NOT_RECORDED);
    assert_eq!(app.session.journal.len(), len, "the export is not journaled");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PDF prepared in one recording is written without adding a step to a later recording.
#[test]
fn a_pending_pdf_export_does_not_join_the_next_recording() {
    let dir = scratch_folder("next-recording");
    let path = dir.join("Art.pdf").to_string_lossy().into_owned();
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx.clone().expect("a window context");
    with_files(&mut app, "");
    let mut app = with_disk(app);
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    let start = recording::recording_start(&app);
    assert_eq!(app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})).unwrap(), json!({"pending": "fileDialog"}));
    app.run(STOP_RECORDING, json!({})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(recording::recording_start(&app), start);
    picker.answer_saved(&path, None);
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(std::path::Path::new(&path).is_file(), "the PDF is written");
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert!(recorded_steps(&app).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// An export waiting for permission to replace artboard files keeps its recording and journal marker.
#[test]
fn an_artboard_export_confirmation_keeps_its_recording_snapshot() {
    for next_recording in [false, true] {
        let mut app = crate::testing::windowed(app_with_sets());
        let files = with_files(&mut app, "");
        app.session.prefs.background_export = false;
        app.services.exists = Some(std::sync::Arc::new(|p: &str| p == "/tmp/Art-B.png"));
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        let r = app.run("file.exportAs", json!({"path": "/tmp/Art.png", "useArtboards": true})).unwrap();
        let key = crate::dialogs::confirm::REPLACE_FILES;
        assert_eq!(r["pending"], key);
        assert!(files.borrow().is_empty());
        let dialog = crate::tests::picks::open_dialogs(&app).into_iter().find(|d| d.key.as_deref() == Some(key)).unwrap();
        if next_recording {
            app.run(STOP_RECORDING, json!({})).unwrap();
            app.run(START_RECORDING, json!({})).unwrap();
        } else {
            app.run("shape.rectangle", json!({"x": 210, "y": 10, "width": 20, "height": 20})).unwrap();
        }
        let steps = recorded_steps_now(&app);
        crate::tests::picks::answer_dialog(&mut app, dialog.id, &[], true);
        assert!(files.borrow().contains_key("/tmp/Art-B.png"), "approval writes the artboard file");
        assert_eq!(recorded_steps_now(&app), steps);
        if !next_recording {
            assert_eq!(app.ui.status, recording::CHANGED_NOT_RECORDED);
        }
    }
}

/// Canceling another PDF export after it encodes its bytes preserves the first export's step.
#[test]
fn a_pending_pdf_export_is_recorded_after_another_export_is_canceled() {
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx.clone().unwrap();
    let files = with_files(&mut app, "");
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    for _ in 0..2 {
        assert_eq!(app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})).unwrap(), json!({"pending": "fileDialog"}));
    }
    picker.cancel();
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(recorded_steps_now(&app).is_empty());
    picker.answer_saved("/tmp/First.pdf", None);
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(files.borrow().contains_key("/tmp/First.pdf"));
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].command, "document.exportPdf");
    assert_eq!(steps[0].params["path"], "/tmp/First.pdf");
}

/// Two PDF exports whose save panels are open at once are both steps of the action that records,
/// in the order the files are written. When that recording stops in between, a later one gets no step.
#[test]
fn a_pending_pdf_export_is_recorded_after_another_export_is_written() {
    for next_recording in [false, true] {
        let mut app = crate::testing::windowed(app_with_sets());
        let ctx = app.ui_ctx.clone().unwrap();
        let files = with_files(&mut app, "");
        let picker = crate::tests::picks::scripted(&mut app);
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        for _ in 0..2 {
            assert_eq!(app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})).unwrap(), json!({"pending": "fileDialog"}));
        }
        picker.answer_saved("/tmp/First.pdf", None);
        crate::tests::picks::poll(&mut app, &ctx);
        if next_recording {
            app.run(STOP_RECORDING, json!({})).unwrap();
            assert_eq!(recorded_steps(&app).len(), 1);
            app.run(START_RECORDING, json!({})).unwrap();
        }
        picker.answer_saved("/tmp/Second.pdf", None);
        crate::tests::picks::poll(&mut app, &ctx);
        assert!(files.borrow().contains_key("/tmp/First.pdf") && files.borrow().contains_key("/tmp/Second.pdf"));
        assert_ne!(app.ui.status, recording::CHANGED_NOT_RECORDED);
        app.run(STOP_RECORDING, json!({})).unwrap();
        let steps = recorded_steps(&app);
        let paths: Vec<_> = steps.iter().map(|step| step.params["path"].as_str().unwrap()).collect();
        let want: &[&str] = if next_recording { &[] } else { &["/tmp/First.pdf", "/tmp/Second.pdf"] };
        assert_eq!(paths, want, "next recording: {next_recording}");
    }
}

/// An export whose files a step written meanwhile would change when both play is not journaled: a save
/// that gives the document a file names them, and an Export for Screens leaves its settings to an asset
/// export, whose 3D half is left out with it, and to a package. An in-place Save changes neither.
#[test]
fn exports_that_a_written_step_would_change_are_not_journaled() {
    let (save, screens, assets, meshes) = ("document.save", "document.exportForScreens", "assets.export", "assets.export3D");
    let (named, in_place) = (json!({"path": "/docs/a.vectorcraft"}), json!({}));
    let folder = json!({"folder": "/out"});
    let cases: [(&str, &Value, &[&str], bool); 13] = [
        (save, &named, &[meshes], false),
        (screens, &folder, &[meshes], true),
        (save, &named, &["file.package"], false),
        (save, &in_place, &["file.package"], true),
        (screens, &folder, &["file.package"], false),
        (save, &named, &["document.export"], true),
        (save, &named, &[screens], false),
        (save, &named, &[meshes, assets], false),
        (save, &in_place, &[screens], true),
        (save, &in_place, &[meshes, assets], true),
        (screens, &folder, &[screens], true),
        (screens, &folder, &[meshes, assets], false),
        (assets, &folder, &[meshes, assets], true),
    ];
    for (first, first_params, exports, kept) in cases {
        let mut app = app_with_sets();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        let made_at = recording::WriteSnapshot::capture(&app);
        let start = app.session.journal.len();
        recording::WrittenStep::save(&mut app, first, first_params.clone(), false).unwrap().journal(&mut app);
        let steps = exports.iter().map(|id| recording::WrittenStep::new(&mut app, id, folder.clone(), made_at).unwrap()).collect();
        recording::WrittenStep::journal_together(&mut app, steps);
        let journaled: Vec<&str> = app.session.journal.since(start).iter().map(|(id, _)| id.as_str()).collect();
        let mut want = vec![first];
        if kept {
            want.extend(exports);
        }
        assert_eq!(journaled, want, "{first} {first_params}, {exports:?}");
    }
}

/// Mesh files and pictures exported together are both steps of the action, or neither is when the pictures
/// include a PDF with a password. The limit on an action's steps then keeps neither from being written.
#[test]
fn meshes_exported_beside_a_pdf_with_a_password_are_not_recorded_alone() {
    let folder = json!({"folder": "/out"});
    for (password, full) in [(json!(null), false), (json!("secret"), false), (json!("secret"), true)] {
        let mut app = app_with_sets();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        if full {
            for _ in 0..files::MAX_ACTION_STEPS {
                app.session.journal.push(("object.group".into(), json!({})));
            }
        }
        let made_at = recording::WriteSnapshot::capture(&app);
        let start = app.session.journal.len();
        let pictures = json!({"folder": "/out", "settings": {"pdf": {"security": {"openPassword": password}}}});
        let commands = [("assets.export3D", folder.clone()), ("document.exportForScreens", pictures)];
        let steps = recording::WrittenStep::together(&mut app, commands, made_at).unwrap();
        recording::WrittenStep::journal_together(&mut app, steps);
        let journaled: Vec<&str> = app.session.journal.since(start).iter().map(|(id, _)| id.as_str()).collect();
        if password.is_null() {
            assert_eq!(journaled, ["assets.export3D", "document.exportForScreens"]);
        } else {
            assert!(journaled.is_empty(), "{journaled:?}, full: {full}");
            assert_eq!(app.ui.status, recording::PASSWORD_NOT_RECORDED, "full: {full}");
        }
    }
}

/// A save that gives the document a file leaves out a PDF export with the page information mark that was
/// prepared before it: the mark shows the file's name. A print shows the document's own title and keeps
/// its step, and an in-place Save leaves none out.
#[test]
fn a_save_that_names_the_document_leaves_out_exports_that_show_its_name() {
    let cases = [
        ("document.exportPdf", json!({"marks": {"pageInfo": true}}), true),
        ("document.exportPdf", json!({"marks": {"trim": true, "pageInfo": false}}), false),
        ("document.export", json!({"format": "pdf", "options": {"marks": {"pageInfo": true}}}), true),
        ("file.print", json!({"settings": {"marks": {"pageInfo": true}}}), false),
    ];
    for (id, params, shows_name) in cases {
        for in_place in [false, true] {
            let mut app = app_with_sets();
            app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
            let start = app.session.journal.len();
            let made_at = recording::WriteSnapshot::capture(&app);
            let step = recording::WrittenStep::new(&mut app, id, params.clone(), made_at).unwrap();
            let path = json!({"path": "/docs/a.vectorcraft"});
            recording::WrittenStep::save(&mut app, "document.save", path, in_place).unwrap().journal(&mut app);
            step.journal(&mut app);
            let journaled: Vec<&str> = app.session.journal.since(start).iter().map(|(id, _)| id.as_str()).collect();
            let want: &[&str] = if shows_name && !in_place { &["document.save"] } else { &["document.save", id] };
            assert_eq!(journaled, want, "{id} {params}, in place: {in_place}");
        }
    }
}

/// The document keeps the settings of the Export for Screens prepared last, whichever is written
/// first, so the step of one written after a newer one is left out: it would play last and leave its
/// own settings.
#[test]
fn an_export_for_screens_written_after_a_newer_one_is_not_journaled() {
    const SCREENS: &str = "document.exportForScreens";
    for newer_first in [false, true] {
        let mut app = app_with_sets();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        let start = app.session.journal.len();
        let mut exports = ["old-", "new-"].map(|prefix| {
            let params = json!({"folder": "/out", "prefix": prefix, "formats": [{"format": "svg"}]});
            let mut export = app.session.prepare_screen_export(SCREENS, &params).unwrap();
            let (id, params, made_at) = crate::io::export::take_back_step(&mut app, start, SCREENS, None).unwrap();
            (export.take_settings().unwrap(), recording::WrittenStep::new(&mut app, &id, params, made_at).unwrap())
        });
        if newer_first {
            exports.reverse();
        }
        for (settings, step) in exports {
            settings.remember(&mut app.session);
            step.journal(&mut app);
        }
        assert_eq!(app.session.active().unwrap().doc.export_settings["prefix"], "new-");
        let journaled: Vec<&str> = app.session.journal.since(start).iter().map(|(_, p)| p["prefix"].as_str().unwrap()).collect();
        let want: &[&str] = if newer_first { &["new-"] } else { &["old-", "new-"] };
        assert_eq!(journaled, want, "newer first: {newer_first}");
    }
}

/// The step of another document's file leaves out an export prepared before it, also when a step of the
/// export's own document follows that step. An export prepared after the other document's step keeps
/// its own.
#[test]
fn an_export_is_not_journaled_after_steps_of_another_document_and_then_its_own() {
    for prepared_first in [true, false] {
        let mut app = app_with_sets();
        let [other, own] = [(); 2].map(|()| {
            app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
            app.session.active_index().unwrap()
        });
        assert_ne!(own, other);
        let start = app.session.journal.len();
        let save = |app: &mut VectorcraftApp, document: usize| {
            assert!(app.session.set_active(document));
            recording::WrittenStep::save(app, "document.save", json!({}), true).unwrap().journal(app);
        };
        let mut made_at = recording::WriteSnapshot::capture(&app);
        save(&mut app, other);
        assert!(app.session.set_active(own));
        if !prepared_first {
            made_at = recording::WriteSnapshot::capture(&app);
        }
        save(&mut app, own);
        recording::WrittenStep::new(&mut app, "document.export", json!({"path": "/out/a.svg"}), made_at).unwrap().journal(&mut app);
        let journaled: Vec<&str> = app.session.journal.since(start).iter().map(|(id, _)| id.as_str()).collect();
        let want: &[&str] = if prepared_first { &["document.save"; 2] } else { &["document.save", "document.save", "document.export"] };
        assert_eq!(journaled, want, "prepared first: {prepared_first}");
    }
}

/// A PDF export keeps its recording when the destination requires an overwrite warning.
#[test]
fn a_pdf_export_overwrite_warning_keeps_its_recording_snapshot() {
    let mut app = crate::testing::windowed(app_with_sets());
    let ctx = app.ui_ctx.clone().unwrap();
    let path = "/tmp/Imported.pdf";
    let files = with_files(&mut app, "");
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let st = app.session.active_mut().unwrap();
    st.imported_from = Some(path.into());
    st.import_losses = vec!["hidden type".into()];
    app.run(START_RECORDING, json!({})).unwrap();
    assert_eq!(app.run("file.export.pdf", json!({"preset": "VectorCraft Default"})).unwrap(), json!({"pending": "fileDialog"}));
    picker.answer_saved(path, None);
    crate::tests::picks::poll(&mut app, &ctx);
    let key = crate::dialogs::confirm::KIND;
    let dialog = crate::tests::picks::open_dialogs(&app).into_iter().find(|d| d.key.as_deref() == Some(key)).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    crate::tests::picks::answer_dialog(&mut app, dialog.id, &[], true);
    assert!(files.borrow().contains_key(path));
    assert!(recorded_steps_now(&app).is_empty());
}

/// Both Export Selection routes refuse a null format without writing or recording anything.
#[test]
fn a_selection_export_with_a_null_format_is_refused_without_writing_or_recording() {
    let dir = scratch_folder("selection-null-format");
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    for (id, name) in [("file.exportAs", "Selection.svg"), ("document.exportSelection", "SelectionBytes.svg")] {
        let path = dir.join(name).to_string_lossy().into_owned();
        let mut params = json!({"path": path, "format": null});
        if id == "file.exportAs" {
            params["exportSelection"] = json!(true);
        }
        app.run(START_RECORDING, json!({})).unwrap();
        let journal = app.session.journal.len();
        let error = app.run(id, params).unwrap_err();
        assert!(error.contains("`format` must be a string"), "{id}: {error}");
        assert!(!std::path::Path::new(&path).exists(), "{id} writes no file");
        assert_eq!(app.session.journal.len(), journal, "{id} journals no step");
        assert!(recorded_steps_now(&app).is_empty(), "{id} records no step");
        app.run(STOP_RECORDING, json!({})).unwrap();
        assert!(recorded_steps(&app).is_empty(), "{id} leaves no recorded step");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An Export Selection that writes an image map beside its image writes both files and is not a
/// step, since a played `document.exportSelection` writes one file; the status bar says why.
#[test]
fn a_selection_export_with_an_image_map_is_written_but_not_recorded() {
    let dir = scratch_folder("selection-map");
    let jpg = dir.join("Selection.jpg").to_string_lossy().into_owned();
    let mut app = with_disk(app_with_sets());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("attributes.set", json!({"url": "https://example.com/", "imageMap": "rectangle"})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.exportAs", json!({"path": jpg, "format": "jpg", "exportSelection": true, "imageMap": "client"})).unwrap();
    assert!(std::path::Path::new(&jpg).is_file());
    assert!(dir.join("Selection.html").is_file());
    assert_eq!(app.ui.status, crate::io::export::SIDECARS_NOT_RECORDED);
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert!(recorded_steps(&app).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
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

/// Fixed saves record remembered format options and leave out a step when those options contain a PDF password.
#[test]
fn saves_to_fixed_paths_use_remembered_options_for_recording() {
    let dir = scratch_folder("remembered-save-options");
    let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let mut app = with_disk(app_with_sets());
    // The saves outside the recording remember their options before they return.
    app.session.prefs.background_save = false;
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": file("Original.vectorcraft"), "options": {"version": 3}})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    app.run("file.saveAs", json!({"path": file("New.vectorcraft")})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let steps = recorded_steps(&app);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].params["options"]["version"], json!(3));

    app.run("file.saveAs", json!({"path": file("Locked.pdf"), "security": {"openPassword": "secret"}})).unwrap();
    app.run(START_RECORDING, json!({})).unwrap();
    let copy = file("Copy.pdf");
    app.run("file.saveCopy", json!({"path": copy})).unwrap();
    assert!(std::fs::read(&copy).unwrap().starts_with(b"%PDF"));
    assert_eq!(app.ui.status, recording::PASSWORD_NOT_RECORDED);
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert!(recorded_steps(&app).is_empty());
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

/// The steps the recording in progress has journaled so far.
fn recorded_steps_now(app: &VectorcraftApp) -> Vec<(String, Value)> {
    recording::recording_start(app).map(|start| app.session.journal_for_action(start)).unwrap_or_default()
}

#[test]
fn multi_file_exports_finish_before_recording_and_leave_out_failed_writes() {
    for id in ["document.exportForScreens", "assets.export"] {
        let dir = scratch_folder(if id == "assets.export" { "record-assets" } else { "record-screens" });
        let mut app = with_disk(app_with_sets());
        app.session.prefs.background_export = true;
        app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
        app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap();
        app.run("assets.add", json!({"multiple": false})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        std::fs::write(dir.join("blocked"), b"blocked").unwrap();
        let mut params = json!({"folder": dir.join("blocked/exports").to_string_lossy(), "formats": [{"format": "svg"}]});
        let result = crate::io::export_files(&mut app, id, params.clone());
        crate::background::wait_all(&mut app);
        let error = result.expect_err("a recorded export returns its write failure");
        assert!(error.contains("blocked"), "{id}: {error}");
        assert!(recorded_steps_now(&app).is_empty(), "a failed write is not recorded");
        params["folder"] = json!(dir.to_string_lossy());
        let result = crate::io::export_files(&mut app, id, params).unwrap();
        assert!(result.get("background").is_none(), "{result}");
        let files: Vec<_> = result["files"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
        assert!(!files.is_empty());
        for file in &files {
            assert!(std::path::Path::new(file).is_file());
            std::fs::remove_file(file).unwrap();
        }
        app.run(STOP_RECORDING, json!({})).unwrap();
        assert_eq!(recorded_steps(&app).iter().map(|step| step.command.as_str()).collect::<Vec<_>>(), [id]);
        let last = set_actions(&app, 0).len() - 1;
        play(&mut app, 0, last).unwrap();
        for file in &files {
            assert!(std::path::Path::new(file).is_file(), "playback writes {file}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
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
