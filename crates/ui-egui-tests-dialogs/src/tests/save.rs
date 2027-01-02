//! The File menu around saving, in the app: Revert's confirmation, Show in Folder and documents
//! reopening at their saved view.

use std::cell::RefCell;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft_geom::Point;
use serde_json::json;
use vectorcraft_engine::Session;

use super::picks::{self, answer_dialog, answer_replace, cancel_dialog, open_dialogs, scripted};
use crate::dialogs::confirm;
use crate::{Services, VectorcraftApp, io, menus};

include!("../../../ui-egui/src/tests/support/tests/save.rs");

#[test]
fn saving_the_covered_document_keeps_home_open() {
    let folder = vectorcraft_testkit::TempDir::new("save-under-home");
    let path = folder.join("covered.vectorcraft");
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("app.home", json!({})).unwrap();
    assert!(menus::enabled(&app, "file.save"));
    let before = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let modified = 1_234_567_890;

    app.run("file.save", json!({"path": path, "modified": modified})).unwrap();
    crate::background::wait_all(&mut app);
    let ctx = app.ui_ctx().clone().unwrap();
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());

    let st = app.session.active().unwrap();
    assert!(path.is_file(), "Save wrote the file without a dialog");
    assert_eq!(st.doc.metadata.modified, Some(modified));
    assert_ne!(before.metadata.modified, st.doc.metadata.modified);
    assert!(!std::sync::Arc::ptr_eq(&before, &st.doc));
    assert_eq!(st.history.undo.len(), undo);
    assert!(!st.is_dirty());
    assert!(app.ui.home.is_some(), "the date stamp leaves Home up");
}

/// With the Artboard tool, Revert keeps the active artboard, and the tool starts on it.
#[test]
fn revert_with_the_artboard_tool_keeps_the_active_artboard() {
    let d = dir("revert-artboard");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 2);
    rect(&mut app);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    assert_eq!((app.view().unwrap().artboard, app.session.tool_options()["selected"].clone()), (2, json!([2])));
    let _ = std::fs::remove_dir_all(d);
}

/// With the Artboard tool, a `command.batch` with a Revert step keeps the active artboard, and the
/// tool starts on it, as Revert on its own does. When a later step pastes an artboard, the pasted
/// one becomes active, as Paste on its own makes it.
#[test]
fn a_batch_that_reverts_with_the_artboard_tool_keeps_the_active_artboard() {
    let d = dir("revert-batch");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    let saved = objects(&app);
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 2);
    rect(&mut app);
    let revert = json!({"command": "file.revert", "params": {"confirmed": true}});
    app.run("command.batch", json!({"commands": [revert]})).unwrap();
    assert_eq!(objects(&app), saved, "the batch reverted");
    let active = |app: &VectorcraftApp| (app.view().unwrap().artboard, app.session.tool_options()["selected"].clone());
    assert_eq!(active(&app), (2, json!([2])));
    app.run("edit.copy", json!({})).unwrap();
    rect(&mut app);
    app.run("command.batch", json!({"commands": [revert, {"command": "edit.paste", "params": {}}]})).unwrap();
    assert_eq!(active(&app), (3, json!([3])), "the pasted Artboard 4");
    let _ = std::fs::remove_dir_all(d);
}

/// With the Artboard tool, the Actions panel menu's Batch (`action.batch`) keeps the active
/// artboard, and the tool starts on it: over a folder, whose files it opens and closes, and over
/// data sets with a Revert step.
#[test]
fn batch_with_the_artboard_tool_keeps_the_active_artboard() {
    let d = dir("batch-artboard");
    let src = d.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let mut other = app();
    other.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    other.run("file.saveAs", json!({"path": src.join("b.vectorcraft").to_string_lossy()})).unwrap();
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
    app.run("dataset.new", json!({"name": "a"})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    let saved = objects(&app);
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 2);
    let active = |app: &VectorcraftApp| (app.view().unwrap().artboard, app.session.tool_options()["selected"].clone());
    let unlock = json!([{"command": "object.unlockAll", "params": {}}]);
    let r = app.run("action.batch", json!({"folder": src.to_string_lossy(), "destination": "saveAndClose", "commands": unlock})).unwrap();
    assert_eq!((r["count"].clone(), r["failed"].clone(), app.session.documents().len()), (json!(1), json!(0), 1), "{r}");
    assert_eq!(active(&app), (2, json!([2])), "over a folder");
    rect(&mut app);
    let revert = json!([{"command": "file.revert", "params": {"confirmed": true}}]);
    let r = app.run("action.batch", json!({"source": "datasets", "commands": revert})).unwrap();
    assert_eq!((r["count"].clone(), r["failed"].clone(), objects(&app)), (json!(1), json!(0), saved), "{r}");
    assert_eq!(active(&app), (2, json!([2])), "over data sets, reverting");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn new_from_template_takes_bytes_from_agents() {
    let mut app = app();
    app.run("file.new", json!({})).unwrap();
    let bytes = app.session.execute("document.serialize", &json!({"format": "template"})).unwrap();
    let r = app.run("file.newFromTemplate", json!({"name": "flyer.vctemplate", "dataBase64": bytes["dataBase64"]})).unwrap();
    assert!(r["title"].as_str().is_some_and(|t| t.starts_with("Untitled-")), "{r}");
    assert_eq!((app.session.documents().len(), app.views.len()), (2, 2));
    assert_eq!(app.session.active().unwrap().path, None);
}

#[test]
fn new_from_template_opens_browser_bytes_and_desktop_paths_as_untitled_copies() {
    let folder = dir("new-from-template-pick");
    let name = "Source Drawing.svg";
    let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="60"><rect width="20" height="10"/></svg>"#;
    let path = folder.join(name);
    std::fs::write(&path, bytes).unwrap();
    for browser in [false, true] {
        let mut app = app();
        if browser {
            app.services.download = Some(Box::new(|_, _| Ok(())));
        }
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        rect(&mut app);
        let source = app.session.active().unwrap();
        let source_uid = source.uid;
        let source_undo = source.history.undo.len();
        let picker = scripted(&mut app);
        picks::asks(&mut app, "file.newFromTemplate");
        assert_eq!(picker.requests()[0].purpose, "template");
        if browser {
            picker.answer_contents(&[(name, bytes)]);
        } else {
            picker.answer(&[path.to_str().unwrap()]);
        }
        poll(&mut app);

        let opened = app.session.active().unwrap();
        assert!(opened.title().starts_with("Untitled-"), "browser={browser}: the template copy was named {:?}", opened.title());
        assert_eq!((app.session.documents().len(), app.views.len()), (2, 2));
        assert_eq!((opened.path.as_deref(), opened.history.undo.len()), (None, 0));
        assert_eq!(opened.doc.layers[0].children().unwrap().len(), 1);
        let source = &app.session.documents()[0];
        assert_eq!((source.uid, source.history.undo.len()), (source_uid, source_undo));
        if browser {
            picks::asks(&mut app, "file.newFromTemplate");
            picker.answer_contents(&[(name, b"not a drawing")]);
            poll(&mut app);
            assert_eq!(app.session.documents().len(), 2, "an invalid template opens no document");
            assert!(app.ui.status.contains("Couldn't open Source Drawing.svg"), "{}", app.ui.status);
        }
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn show_in_folder_needs_a_saved_document_and_a_file_manager() {
    let shown = Rc::new(RefCell::new(vec![]));
    let s = shown.clone();
    let mut app = app();
    app.run("file.new", json!({})).unwrap();
    assert!(!menus::enabled(&app, "file.reveal"));
    app.session.doc_mut().unwrap().path = Some("/art/a.vectorcraft".into());
    assert!(!menus::enabled(&app, "file.reveal"), "no file manager (web)");
    app.services.reveal = Some(Box::new(move |p: &str| {
        s.borrow_mut().push(p.to_string());
        Ok(())
    }));
    assert!(menus::enabled(&app, "file.reveal"));
    assert_eq!(app.run("file.reveal", json!({})).unwrap()["path"], "/art/a.vectorcraft");
    assert_eq!(*shown.borrow(), ["/art/a.vectorcraft"]);
    // `index` names a document that is not in front. One that was never saved or is not open shows nothing.
    app.run("file.new", json!({})).unwrap();
    assert_eq!(app.run("file.reveal", json!({"index": 0})).unwrap()["path"], "/art/a.vectorcraft");
    for (index, error) in [
        (json!(null), "the document has never been saved"),
        (json!(1), "the document has never been saved"),
        (json!(2), "no such document"),
        (json!("0"), "`index` must be a whole number of 0 or more"),
    ] {
        let said = app.run("file.reveal", json!({"index": index})).unwrap_err();
        assert!(said.contains(error), "{index}: {said}");
    }
    assert_eq!(*shown.borrow(), ["/art/a.vectorcraft", "/art/a.vectorcraft"]);
}

#[test]
fn a_document_reopens_at_its_saved_view() {
    let d = dir("view");
    let path = d.join("v.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    {
        let v = app.view_mut().unwrap();
        (v.zoom, v.center, v.rotation, v.fitted) = (3.0, Point::new(70.0, 40.0), 30.0, true);
    }
    app.run("file.saveAs", json!({"path": path})).unwrap();
    // Moving around afterwards isn't an edit.
    app.view_mut().unwrap().zoom = 0.5;
    assert!(!app.session.active().unwrap().is_dirty());
    // Reopened: an open file would only come to the front (#3455).
    app.run("file.close", json!({})).unwrap();
    io::open_path(&mut app, &path).unwrap();
    let v = *app.view().unwrap();
    assert_eq!((v.zoom, v.center, v.rotation, v.fitted), (3.0, Point::new(70.0, 40.0), 30.0, true));
    // A document without a saved view is fitted on first display.
    app.run("file.new", json!({})).unwrap();
    assert!(!app.view().unwrap().fitted);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_saved_ai_file_reopens_on_the_artboard_active_when_saved() {
    let d = dir("ai-artboard");
    let path = d.join("a.ai").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
    app.sync_views();
    app.view_mut().unwrap().artboard = 1;
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("file.close", json!({})).unwrap();
    let r = io::open_path(&mut app, &path).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert_eq!(app.view().map(|v| v.artboard), Some(1), "{r}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn replacing_a_file_that_opening_left_things_out_of_asks_first() {
    let d = dir("lossy");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": path})).unwrap();
    // As if reading the file had left out text it can't read yet.
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    let saved = std::fs::read(&path).unwrap();
    rect(&mut app);
    let r = app.run("file.save", json!({})).unwrap();
    assert_eq!(r["pending"], confirm::KIND);
    let (_, detail, _) = confirm::open_question(&app).expect("Save asks first");
    assert!(detail.contains("“hidden type”"), "{detail}");
    assert_eq!(std::fs::read(&path).unwrap(), saved, "nothing is written before OK");
    // Export As over it asks too; Cancel leaves the file.
    answer_top(&mut app, false);
    assert_eq!(app.run("file.exportAs", json!({"path": path, "format": "svg"})).unwrap()["pending"], confirm::KIND);
    answer_top(&mut app, false);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    // So does a PDF written by Save PDF's OK, and the question stays open when Save PDF closes.
    assert_eq!(app.run("file.export.pdf", json!({"path": path})).unwrap()["pending"], confirm::KIND);
    answer_top(&mut app, false);
    for artboards in [true, false] {
        app.run("ui.savePdfDialog", json!({"path": path, "useArtboards": artboards})).unwrap();
        answer_top(&mut app, true);
        assert!(confirm::open_question(&app).is_some(), "useArtboards {artboards}");
        answer_top(&mut app, false);
    }
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    // Also when File › Save as PDF… leaves the file to the save panel and the panel picks the PDF
    // the document was opened from.
    let pdf = d.join("a.pdf").to_string_lossy().to_string();
    std::fs::write(&pdf, b"%PDF-1.7 as opened").unwrap();
    app.session.doc_mut().unwrap().imported_from = Some(pdf.clone());
    let picker = scripted(&mut app);
    for artboards in [true, false] {
        app.run("ui.savePdfDialog", json!({"useArtboards": artboards})).unwrap();
        answer_top(&mut app, true);
        picker.answer_saved(&pdf, None);
        poll(&mut app);
        let asked = confirm::open_question(&app);
        assert!(asked.is_some_and(|(_, detail, _)| detail.contains("“hidden type”")), "picked, useArtboards {artboards}");
        answer_top(&mut app, false);
    }
    assert_eq!(std::fs::read(&pdf).unwrap(), b"%PDF-1.7 as opened");
    app.session.doc_mut().unwrap().imported_from = Some(path.clone());
    // Another name doesn't ask.
    let copy = d.join("b.svg").to_string_lossy().to_string();
    assert!(app.run("file.exportAs", json!({"path": copy, "format": "svg"})).unwrap().get("pending").is_none());
    crate::background::wait_all(&mut app);
    assert!(!app.any_dialog_open());
    // OK replaces it.
    app.run("file.save", json!({})).unwrap();
    answer_top(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(!app.any_dialog_open());
    assert_ne!(std::fs::read(&path).unwrap(), saved);
    assert!(!app.session.active().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(d);
}

/// The OK about the path of a save allows that file alone: a file per artboard that the document was
/// read from too is asked about next. Cancel writes no file of the set, and OK writes them all.
#[test]
fn the_answer_about_the_path_of_a_save_asks_about_the_files_beside_it() {
    let d = dir("lossy-beside-both");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let mut app = app();
    checks_files_there(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    let _ = app.run("file.saveAs", json!({"path": path, "options": options}));
    crate::background::wait_all(&mut app);
    let siblings = artboard_files(&d);
    assert_eq!(siblings.len(), 2, "{siblings:?}");
    let sibling = siblings[0].clone();
    let saved = [&path, &sibling].map(|file| std::fs::read(file).unwrap());
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    st.other_losses = serde_json::from_value(json!({"files": [{"file": sibling, "losses": ["a filter"]}]})).unwrap();
    rect(&mut app);
    for proceed in [false, true] {
        assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], confirm::KIND);
        let (_, detail, _) = confirm::open_question(&app).expect("the save asks first");
        assert!(detail.contains("“hidden type”"), "{detail}");
        answer_top(&mut app, true);
        crate::background::wait_all(&mut app);
        assert_eq!(confirm::open_replace_files(&app), Some(vec![sibling.clone()]));
        let note = confirm::open_replace_note(&app).expect("the question is open");
        assert!(note.contains("“a filter”"), "{note}");
        assert_eq!([&path, &sibling].map(|file| std::fs::read(file).unwrap()), saved, "nothing is written while it asks");
        answer_replace(&mut app, proceed);
        crate::background::wait_all(&mut app);
        assert!(!app.any_dialog_open(), "the answer asks nothing more");
        let written = [(&path, &saved[0]), (&sibling, &saved[1])].map(|(file, saved)| std::fs::read(file).unwrap() != *saved);
        assert_eq!((written, app.session.active().unwrap().is_dirty()), ([proceed; 2], !proceed));
    }
    // The files hold what the document has now, so the next save asks nothing.
    rect(&mut app);
    let _ = app.run("file.save", json!({}));
    crate::background::wait_all(&mut app);
    assert!(!app.any_dialog_open());
    assert!(!app.session.active().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_save_asks_before_it_replaces_the_file_read_from_with_a_file_written_beside_the_path() {
    let d = dir("lossy-beside");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let mut app = app();
    checks_files_there(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    let _ = app.run("file.saveAs", json!({"path": path, "options": options}));
    crate::background::wait_all(&mut app);
    let siblings = artboard_files(&d);
    assert_eq!(siblings.len(), 2, "{siblings:?}");
    let sibling = siblings[0].clone();
    let saved = std::fs::read(&sibling).unwrap();
    std::fs::remove_file(&path).unwrap();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(sibling.clone());
    st.import_losses = vec!["hidden type".into()];
    rect(&mut app);
    for proceed in [false, true] {
        let _ = app.run("file.saveAs", json!({"path": path, "options": options}));
        crate::background::wait_all(&mut app);
        // The document's last save wrote both files beside the path: the save asks only about the one
        // that the document was read from.
        assert_eq!(confirm::open_replace_files(&app), Some(vec![sibling.clone()]));
        let note = confirm::open_replace_note(&app).expect("the question is open");
        assert!(note.contains("“hidden type”"), "{note}");
        assert_eq!(std::fs::read(&sibling).unwrap(), saved);
        assert!(!std::path::Path::new(&path).exists(), "no file of the set is written while it asks");
        answer_replace(&mut app, proceed);
        crate::background::wait_all(&mut app);
        assert!(!app.any_dialog_open(), "the answer asks nothing more");
        assert_eq!(std::path::Path::new(&path).exists(), proceed);
        assert_eq!(std::fs::read(&sibling).unwrap() == saved, !proceed);
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn file_save_asks_before_it_replaces_the_file_read_from_with_a_file_written_beside_the_path() {
    let d = dir("lossy-beside-save");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let mut app = app();
    checks_files_there(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    let _ = app.run("file.saveAs", json!({"path": path, "options": options}));
    crate::background::wait_all(&mut app);
    let siblings = artboard_files(&d);
    assert_eq!(siblings.len(), 2, "{siblings:?}");
    let sibling = siblings[0].clone();
    let saved = [&path, &sibling].map(|file| std::fs::read(file).unwrap());
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(sibling.clone());
    st.import_losses = vec!["hidden type".into()];
    rect(&mut app);
    for proceed in [false, true] {
        // File > Save to the document's own file reuses its options, so it writes the artboard files
        // again, and asks about the one the document was read from, as Save As does.
        let _ = app.run("file.save", json!({}));
        crate::background::wait_all(&mut app);
        assert_eq!(confirm::open_replace_files(&app), Some(vec![sibling.clone()]));
        assert_eq!([&path, &sibling].map(|file| std::fs::read(file).unwrap()), saved, "no file of the set is written while it asks");
        answer_replace(&mut app, proceed);
        crate::background::wait_all(&mut app);
        assert!(!app.any_dialog_open(), "the answer asks nothing more");
        let written = [(&path, &saved[0]), (&sibling, &saved[1])].map(|(file, saved)| std::fs::read(file).unwrap() != *saved);
        assert_eq!((written, app.session.active().unwrap().is_dirty()), ([proceed; 2], !proceed));
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_eps_save_with_use_artboards_asks_before_replacing_an_artboard_file_that_is_there() {
    let d = dir("eps-artboards-there");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    let save_as = |app: &mut VectorcraftApp| {
        let r = app.run("file.saveAs", json!({"path": path, "options": options}));
        crate::background::wait_all(app);
        r
    };
    // Another document's save leaves files with the names of the artboard files.
    let mut other = app();
    other.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let _ = save_as(&mut other);
    let there = artboard_files(&d);
    assert_eq!(there.len(), 2, "{there:?}");
    std::fs::remove_file(&path).unwrap();
    for f in &there {
        std::fs::write(f, b"other").unwrap();
    }
    let mut app = app();
    checks_files_there(&mut app);
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    assert_eq!(save_as(&mut app).unwrap()["pending"], confirm::REPLACE_FILES);
    assert_eq!(confirm::open_replace_files(&app), Some(there.clone()));
    assert!(!std::path::Path::new(&path).exists(), "nothing is written while it asks");
    assert!(there.iter().all(|f| std::fs::read(f).unwrap() == b"other"));
    // Cancel writes nothing.
    answer_replace(&mut app, false);
    assert!(!std::path::Path::new(&path).exists());
    assert!(there.iter().all(|f| std::fs::read(f).unwrap() == b"other"));
    // OK writes every file.
    let _ = save_as(&mut app);
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(std::path::Path::new(&path).exists());
    assert!(there.iter().all(|f| std::fs::read(f).unwrap().starts_with(b"%!PS")));
    // The document's next save writes them again without asking.
    rect(&mut app);
    let _ = app.run("file.save", json!({}));
    crate::background::wait_all(&mut app);
    assert!(!app.any_dialog_open());
    assert!(!app.session.active().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(d);
}

/// Another program creates a file beside the picked one while the save writes the ones before it: the
/// save stops there and asks. Cancel leaves that file and the document as they were, and OK writes
/// every file. A finished file that changes while the question is open is asked about before that.
#[test]
fn a_save_asks_about_a_file_beside_it_created_while_it_writes() {
    let d = dir("eps-artboards-meanwhile");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    // The names of the artboard files, from another document's save.
    let mut other = app();
    other.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let _ = other.run("file.saveAs", json!({"path": path, "options": options}));
    crate::background::wait_all(&mut other);
    let there = artboard_files(&d);
    assert_eq!(there.len(), 2, "{there:?}");
    for f in there.iter().chain([&path]) {
        std::fs::remove_file(f).unwrap();
    }
    let mut app = app();
    checks_files_there(&mut app);
    let (first, late) = (path.clone(), there[1].clone());
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        if p == first && !std::path::Path::new(&late).exists() {
            std::fs::write(&late, b"other").map_err(|e| e.to_string())?;
        }
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    for (proceed, changed) in [(false, false), (true, true), (true, false)] {
        for f in there.iter().chain([&path]) {
            let _ = std::fs::remove_file(f);
        }
        let r = app.run("file.saveAs", json!({"path": path, "options": options})).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(confirm::open_replace_files(&app), Some(vec![there[1].clone()]), "{r}");
        assert_eq!(std::fs::read(&there[1]).unwrap(), b"other", "it is not replaced while it asks");
        if changed {
            // One finished file changes while this question is open, and the other while the next one is.
            for finished in [&path, &there[0]] {
                std::fs::write(finished, b"changed").unwrap();
                answer_replace(&mut app, true);
                crate::background::wait_all(&mut app);
                assert_eq!(confirm::open_replace_files(&app), Some(vec![finished.clone()]));
                assert_eq!(std::fs::read(finished).unwrap(), b"changed", "it is not replaced while it asks");
            }
            answer_replace(&mut app, false);
            assert!(app.session.active().unwrap().is_dirty());
            continue;
        }
        answer_replace(&mut app, proceed);
        crate::background::wait_all(&mut app);
        assert!(!app.any_dialog_open(), "OK asks nothing more");
        assert_eq!(std::fs::read(&there[1]).unwrap() == b"other", !proceed);
        assert_eq!(app.session.active().unwrap().is_dirty(), !proceed);
    }
    assert!(there.iter().chain([&path]).all(|f| std::fs::read(f).unwrap().starts_with(b"%!PS")));
    let _ = std::fs::remove_dir_all(d);
}

/// A file beside the picked one that comes so late that only its writer finds it is asked about too, with
/// either writer a save can have. Cancel keeps that file, and OK replaces it.
#[test]
fn a_save_asks_about_a_file_beside_it_that_only_its_writer_finds() {
    use vectorcraft_engine::cmd::fileio;

    for typed in [false, true] {
        let d = dir(&format!("eps-artboards-writer-{typed}"));
        let path = d.join("Art.eps").to_string_lossy().to_string();
        let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
        // The names of the artboard files, from another document's save.
        let mut other = app();
        other.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
        let _ = other.run("file.saveAs", json!({"path": path, "options": options}));
        crate::background::wait_all(&mut other);
        let there = artboard_files(&d);
        assert_eq!(there.len(), 2, "{there:?}");
        let mut app = app();
        checks_files_there(&mut app);
        let late = there[1].clone();
        let arrives = move |p: &str| {
            if p == late && !std::path::Path::new(p).exists() {
                std::fs::write(p, b"other").unwrap();
            }
        };
        if typed {
            app.services.save_write = Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
                arrives(p);
                fileio::write_save_file(p, b)
            }));
        } else {
            app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
                arrives(p);
                fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
            }));
        }
        app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
        rect(&mut app);
        for proceed in [false, true] {
            for f in there.iter().chain([&path]) {
                let _ = std::fs::remove_file(f);
            }
            let r = app.run("file.saveAs", json!({"path": path, "options": options})).unwrap();
            crate::background::wait_all(&mut app);
            assert_eq!(confirm::open_replace_files(&app), Some(vec![there[1].clone()]), "typed: {typed}, {r}");
            assert_eq!(std::fs::read(&there[1]).unwrap(), b"other", "it is not replaced while it asks");
            answer_replace(&mut app, proceed);
            crate::background::wait_all(&mut app);
            assert!(!app.any_dialog_open(), "the answer asks nothing more");
            assert_eq!(std::fs::read(&there[1]).unwrap() == b"other", !proceed, "typed: {typed}");
            assert_eq!(app.session.active().unwrap().is_dirty(), !proceed, "typed: {typed}");
        }
        for f in there.iter().chain([&path]) {
            assert!(std::fs::read(f).unwrap().starts_with(b"%!PS"), "{f}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A finished file that changes after the OK, while the save writes the files before it again, is asked
/// about once and kept until then.
#[test]
fn a_save_asks_about_a_finished_file_that_changes_while_it_writes_again() {
    let d = dir("eps-artboards-rewritten");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    // The names of the artboard files, from another document's save.
    let mut other = app();
    other.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let _ = other.run("file.saveAs", json!({"path": path, "options": options}));
    crate::background::wait_all(&mut other);
    let there = artboard_files(&d);
    assert_eq!(there.len(), 2, "{there:?}");
    for f in there.iter().chain([&path]) {
        std::fs::remove_file(f).unwrap();
    }
    let mut app = app();
    checks_files_there(&mut app);
    // The writes so far, and the finished file that changed while the other one was written again.
    let writes = std::sync::Arc::new(std::sync::Mutex::new((Vec::<String>::new(), None::<String>)));
    let (log, late) = (writes.clone(), there[1].clone());
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        std::fs::write(p, b).map_err(|e| e.to_string())?;
        let mut log = log.lock().unwrap();
        log.0.push(p.to_string());
        match log.0.len() {
            2 => std::fs::write(&late, b"other").map_err(|e| e.to_string())?,
            3 => {
                let next = log.0[1].clone();
                std::fs::write(&next, b"changed").map_err(|e| e.to_string())?;
                log.1 = Some(next);
            }
            _ => {}
        }
        Ok(())
    }));
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    let r = app.run("file.saveAs", json!({"path": path, "options": options})).unwrap();
    crate::background::wait_all(&mut app);
    assert_eq!(confirm::open_replace_files(&app), Some(vec![there[1].clone()]), "{r}");
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    let changed = writes.lock().unwrap().1.clone().expect("the first file is written again");
    assert_eq!(confirm::open_replace_files(&app), Some(vec![changed.clone()]));
    assert_eq!(std::fs::read(&changed).unwrap(), b"changed", "it is not replaced while it asks");
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(!app.any_dialog_open(), "OK asks nothing more");
    assert!(!app.session.active().unwrap().is_dirty());
    assert!(there.iter().chain([&path]).all(|f| std::fs::read(f).unwrap().starts_with(b"%!PS")));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn native_saves_stream_into_the_file() {
    let d = dir("stream");
    let streamed = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let log = streamed.clone();
    let mut app = app();
    app.services.stream_shared = Some(std::sync::Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        log.lock().unwrap().push(p.to_string());
        let mut f = std::fs::File::create(p).map_err(|e| e.to_string())?;
        fill(&mut f).map_err(|e| e.to_string())
    }));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    let native = d.join("a.vectorcraft").to_string_lossy().to_string();
    let r = app.run("file.saveAs", json!({"path": native, "compress": true})).unwrap();
    let bytes = std::fs::read(&native).unwrap();
    assert_eq!(r["bytes"], bytes.len(), "{r}");
    assert!(vectorcraft_format::is_compressed(&bytes));
    assert_eq!(vectorcraft_format::load(&bytes).unwrap().node_count(), objects(&app));
    assert!(!app.session.doc().unwrap().is_dirty(), "the file is the document's own");
    assert_eq!(*streamed.lock().unwrap(), [native]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn file_save_writes_opened_eps_back_without_another_save_as_dialog() {
    let d = dir("eps-original-format");
    let path = d.join("Artwork.eps").to_string_lossy().to_string();
    std::fs::write(&path, b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 100\n0 0 1 setrgbcolor 30 20 40 30 rectfill\nshowpage\n%%EOF\n").unwrap();
    let mut app = app();
    app.run("document.open", json!({"path":path})).unwrap();
    rect(&mut app);
    app.run("file.save", json!({})).unwrap();
    crate::background::wait_all(&mut app);
    assert!(!app.any_dialog_open(), "ordinary EPS Save does not require another format dialog");
    let bytes = std::fs::read(&path).unwrap();
    assert!(vectorcraft_eps::sections(&bytes).unwrap().0.starts_with(b"%!PS-Adobe-3.0 EPSF-3.0"));
    assert!(vectorcraft_eps::native(&bytes).is_some());
    assert_eq!(app.session.active().unwrap().format, "eps");
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(path.as_str()));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn acknowledging_import_loss_does_not_overwrite_the_source_with_another_drawing() {
    let d = dir("lossy-drawing-switch");
    let path = d.join("source.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    let saved = std::fs::read(&path).unwrap();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    rect(&mut app);

    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    rect(&mut app);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let params = json!({"path": path, "options": {"compress": true}});
    assert_eq!(app.run("file.saveAs", params.clone()).unwrap()["pending"], confirm::KIND);
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_top(&mut app, true);
    crate::background::wait_all(&mut app);
    let after_switch = std::fs::read(&path).unwrap();

    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.saveAs", params).unwrap();
    answer_top(&mut app, true);
    crate::background::wait_all(&mut app);
    let after_original = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(after_switch == saved, "drawing B must never overwrite A's file");
    assert!(after_original != saved, "approval in drawing A must still save A");
}
