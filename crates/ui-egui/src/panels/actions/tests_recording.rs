use super::tests_support::*;
use super::*;

include!("../../tests/support/panels/actions/tests_recording.rs");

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
