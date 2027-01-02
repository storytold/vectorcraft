//! The File menu around saving, in the app: Revert's confirmation, Show in Folder and documents
//! reopening at their saved view.

use serde_json::json;
use vectorcraft_engine::Session;

use super::panel_harness::Panel;
use super::picks::{self, answer_dialog, cancel_dialog, open_dialogs, scripted};
use crate::dialogs::confirm;
use crate::{Services, VectorcraftApp, io, menus};

include!("../tests/support/tests/save.rs");

#[test]
fn revert_shows_warnings_from_the_reloaded_file() {
    let folder = vectorcraft_testkit::TempDir::new("revert-warnings");
    let path = folder.join("damaged.pdf");
    let pdf = vectorcraft_testkit::ai::pdf(b"%AI12_CompressedData not zlib", "0 g 150 20 100 60 re f");
    std::fs::write(&path, pdf).unwrap();
    let mut app = app();
    io::open_path(&mut app, path.to_str().unwrap()).unwrap();
    rect(&mut app);
    app.status("Before Revert");

    let reply = app.run("file.revert", json!({"confirmed": true})).unwrap();
    let warnings = io::notes_of(&reply);
    assert!(warnings.iter().any(|note| note.contains("layers weren't read")), "{reply}");
    assert!(warnings.iter().all(|note| app.ui.status.contains(note)), "{}", app.ui.status);
}

/// The status bar and the reply of a save name an open document that places the file and could not be
/// updated to show it.
#[test]
fn a_save_shows_which_document_refused_the_new_version_of_a_placed_file() {
    let folder = vectorcraft_testkit::TempDir::new("save-refused");
    let path = folder.join("badge.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    let title = prepare_save_with_refused_placement(&mut app, &path);

    let reply = app.run("file.save", json!({})).unwrap();
    let warnings = io::notes_of(&reply);
    assert_eq!(warnings.len(), 1, "{reply}");
    assert!(warnings[0].contains(&title), "{reply}");
    assert!(app.ui.status.contains(&warnings[0]), "{}", app.ui.status);
}

#[test]
fn a_background_save_shows_its_placement_warning_when_it_finishes() {
    let folder = vectorcraft_testkit::TempDir::new("background-save-refused");
    let path = folder.join("badge.vectorcraft").to_string_lossy().to_string();
    let mut app = app_writing_in_line();
    let title = prepare_save_with_refused_placement(&mut app, &path);
    let warning = format!("the open document “{title}” could not be updated to show this version of the file");
    app.status("");

    let reply = app.run("file.save", json!({})).unwrap();
    assert_eq!(reply["background"], true, "{reply}");
    assert!(!app.ui.status.contains(&warning), "{}", app.ui.status);
    crate::background::wait_all(&mut app);
    assert!(app.ui.status.contains(&warning), "{}", app.ui.status);
}

/// A save in the background updates the documents that place the file with the file access of the request
/// that started it: one that may only write the file leaves them alone.
#[test]
fn a_background_save_keeps_the_file_access_of_its_request_when_it_updates_placements() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let folder = vectorcraft_testkit::TempDir::new("background-save-access");
    let path = folder.join("badge.vectorcraft").to_string_lossy().to_string();
    let mut app = app_writing_in_line();
    prepare_save_with_refused_placement(&mut app, &path);
    let write_only = AutomationRoots::new(&[], &[std::path::Path::new(&path).parent().unwrap()]).unwrap();

    let reply = confine(write_only.as_ref(), || app.run("file.save", json!({}))).unwrap();
    assert_eq!(reply["background"], true, "{reply}");
    crate::background::wait_all(&mut app);
    assert!(!app.session.doc().unwrap().is_dirty(), "the file is saved");
    assert!(!app.ui.status.contains("could not be updated"), "{}", app.ui.status);
}

/// Prepare a source save that would make its placement reach past the canvas.
fn prepare_save_with_refused_placement(app: &mut VectorcraftApp, path: &str) -> String {
    use vectorcraft_doc::{NodeKind, links::Preserve};

    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(app);
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(app);
    let source = app.session.active_index().unwrap();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("file.place", json!({"path": path, "link": true})).unwrap()["ids"][0].as_u64().unwrap();
    let st = app.session.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let Some(NodeKind::PlacedDocument(placed)) = doc.node_mut(vectorcraft_doc::NodeId(id)).map(|node| &mut node.kind) else {
        panic!("not a placed document")
    };
    placed.xf = craft_geom::Affine::scale(10_000.0);
    placed.placement.preserve = Preserve::Transforms;
    let title = st.title();

    app.session.set_active(source);
    app.run("artboard.setProps", json!({"index": 0, "width": 1200, "height": 800})).unwrap();
    title
}

#[test]
fn revert_asks_then_reloads_in_the_same_tab_keeping_every_zoom() {
    let d = dir("revert");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": path})).unwrap();
    assert!(!menus::enabled(&app, "file.revert"), "nothing changed since the save");
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    app.views[0].zoom = 2.0;
    app.views[1].zoom = 4.0;
    app.session.set_active(0);
    rect(&mut app);
    assert!(menus::enabled(&app, "file.revert"));
    let r = app.run("file.revert", json!({})).unwrap();
    assert_eq!(r["pending"], confirm::KIND);
    assert!(confirm::revert_question_open(&app));
    assert_eq!(objects(&app), 3, "nothing happens before OK");
    answer_top(&mut app, true);
    assert!(!app.any_dialog_open());
    assert_eq!((objects(&app), app.session.active_index(), app.session.documents().len()), (2, Some(0), 2));
    assert!(!app.session.active().unwrap().is_dirty());
    assert_eq!((app.views[0].zoom, app.views[1].zoom), (2.0, 4.0));
    // Cancel leaves the changes.
    rect(&mut app);
    app.run("file.revert", json!({})).unwrap();
    answer_top(&mut app, false);
    assert_eq!(objects(&app), 3);
    // An untitled document can't revert.
    app.session.set_active(1);
    rect(&mut app);
    assert!(app.run("file.revert", json!({})).is_err() && !app.any_dialog_open());
    let _ = std::fs::remove_dir_all(d);
}

/// A background save that automation confined to a folder started asks about the files it would
/// replace once its result arrives, outside the request; OK still runs the save again under that
/// folder and as automation.
#[test]
fn a_background_save_asks_about_replacing_files_under_the_access_of_the_request_that_started_it() {
    let d = dir("eps-artboards-confined");
    let path = d.join("Art.eps").to_string_lossy().to_string();
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    let mut other = app();
    other.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let _ = other.run("file.saveAs", json!({"path": path, "options": options}));
    let there = artboard_files(&d);
    assert_eq!(there.len(), 2, "{there:?}");
    std::fs::remove_file(&path).unwrap();
    let mut app = app();
    checks_files_there(&mut app);
    app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[d.as_path()], &[d.as_path()]).unwrap();
    let r = vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        crate::file_asks::as_automated(&mut app, true, |app| app.run("file.saveAs", json!({"path": path, "options": options})))
    })
    .unwrap();
    assert_eq!(r["background"], true, "{r}");
    // The save's result is applied outside the request, as the next frame does.
    crate::background::wait_all(&mut app);
    assert_eq!(confirm::open_replace_files(&app), Some(there.clone()));
    assert_eq!(confirm::open_replace_files_access(&app), Some((true, true)), "(confined, as automation)");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn revert_confirmation_never_discards_another_drawings_changes() {
    let d = dir("revert-drawing-switch");
    let mut app = app();
    for name in ["first.vectorcraft", "second.vectorcraft"] {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let path = d.join(name).to_string_lossy().to_string();
        app.run("file.saveAs", json!({"path": path})).unwrap();
        rect(&mut app);
    }
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.revert", json!({})).unwrap();
    assert!(confirm::revert_question_open(&app));
    app.run("document.activate", json!({"index": 1})).unwrap();
    let count = objects(&app);
    answer_top(&mut app, true);
    let result = (objects(&app), app.session.active().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(result, (count, true), "the second drawing must retain its unsaved edits");
}

/// An app with one document, saved with nothing in it and changed since, in the folder `tag` names.
fn changed_since_saved(tag: &str) -> (std::path::PathBuf, VectorcraftApp) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let d = dir(tag);
    let path = d.join("poster.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    rect(&mut app);
    (d, app)
}

/// File › Revert's question opens on Cancel, and no key but Revert's own takes the changes: Enter leaves the question
/// open, Escape and Space (on the focused Cancel) close it, and the Revert button reverts.
#[test]
fn only_the_revert_button_of_the_revert_question_discards_the_changes() {
    use egui::{Key, Modifiers};
    let (d, app) = changed_since_saved("revert-keys");
    let changed = objects(&app);
    let mut panel = Panel::new(app, picks::dialogs);
    panel.room(egui::vec2(800.0, 600.0));
    let ask = |panel: &mut Panel| {
        panel.app().run("file.revert", json!({})).unwrap();
        for _ in 0..3 {
            panel.frame();
        }
        assert!(panel.shows("Revert") && !panel.shows("OK"), "the button says what it does");
        assert!(panel.focused("Cancel"), "Cancel has the focus first");
    };
    let state = |panel: &Panel| {
        let app = panel.app();
        (confirm::revert_question_open(&app), objects(&app), app.session.active().unwrap().is_dirty())
    };
    ask(&mut panel);
    assert!(panel.texts().iter().any(|(text, _)| text.contains("poster.vectorcraft")), "the question names the document");
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_eq!(state(&panel), (true, changed, true), "Enter answers nothing");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert_eq!(state(&panel), (false, changed, true), "Escape keeps the changes");
    ask(&mut panel);
    panel.key(Key::Space, Modifiers::NONE);
    panel.frame();
    assert_eq!(state(&panel), (false, changed, true), "Space answers Cancel, which has the focus");
    ask(&mut panel);
    panel.click("Revert");
    panel.frame();
    let reverted = state(&panel);
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(reverted, (false, changed - 1, false), "Revert reloads the saved file");
}

/// Automation answers File › Revert's question: `choice` `cancel` keeps the changes, a value the question has no button
/// for is refused, and `ui.dialog.confirm`, on its own or with `choice` `proceed`, reverts.
#[test]
fn automation_answers_the_revert_question() {
    use crate::testing::control_reply;
    let (d, mut app) = changed_since_saved("revert-control");
    let changed = objects(&app);
    app.run("file.revert", json!({})).unwrap();
    let refused = control_reply(&mut app, "ui.dialog.set", json!({"field": "choice", "value": "save"}));
    assert_eq!(refused["ok"], false, "there is no Save answer: {refused}");
    let canceled = control_reply(&mut app, "ui.dialog.set", json!({"fields": [{"field": "choice", "value": "cancel"}], "action": "confirm"}));
    assert_eq!(canceled["ok"], true, "{canceled}");
    assert!(!confirm::revert_question_open(&app));
    assert_eq!(objects(&app), changed, "Cancel keeps the changes");
    for (method, params) in
        [("ui.dialog.confirm", json!({})), ("ui.dialog.set", json!({"fields": [{"field": "choice", "value": "proceed"}], "action": "confirm"}))]
    {
        app.run("file.revert", json!({})).unwrap();
        let fields = open_dialogs(&app).pop().and_then(|dialog| dialog.fields);
        assert_eq!(fields, Some(json!({"choice": "proceed"})), "the fields of every confirm dialog");
        let confirmed = control_reply(&mut app, method, params);
        assert_eq!(confirmed["ok"], true, "{method}: {confirmed}");
        assert!(!confirm::revert_question_open(&app), "{method}");
        assert_eq!(objects(&app), changed - 1, "{method} answers Revert");
        rect(&mut app);
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Another confirmation asked while File › Revert's is open takes its place, and its answer runs its own command.
#[test]
fn a_confirmation_replaces_the_revert_question() {
    let (d, mut app) = changed_since_saved("revert-replaced");
    let changed = objects(&app);
    app.run("file.revert", json!({})).unwrap();
    confirm::ask(&mut app, "Add a rectangle?", "", "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}));
    assert_eq!(open_dialogs(&app).len(), 1);
    assert!(confirm::open_question(&app).is_some() && !confirm::revert_question_open(&app));
    answer_top(&mut app, true);
    let result = (open_dialogs(&app).len(), objects(&app));
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(result, (0, changed + 1), "only the rectangle's command ran");
}

/// Puts `bytes` at `path` as a new file, as a cloud-sync folder puts a file back after uploading
/// it: the file gets a new inode and new change and modification times. Windows stamps files from a
/// clock that steps about every 15.6 ms by default, so a file created and written within one step
/// of the save that wrote the file it replaces gets the same creation and last-write times. The new
/// file is given a modification time one second after the old one's, so its stamp always differs.
fn put_back(path: &str, bytes: &[u8]) {
    let before = craft::platform::watch::FileStamp::at(std::path::Path::new(path));
    let later = std::fs::metadata(path).unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
    let next = format!("{path}.sync");
    std::fs::write(&next, bytes).unwrap();
    std::fs::File::options().write(true).open(&next).unwrap().set_modified(later).unwrap();
    std::fs::rename(&next, path).unwrap();
    assert_ne!(craft::platform::watch::FileStamp::at(std::path::Path::new(path)), before, "the file put back has another stamp");
}

/// Once its baseline digest is recorded, Save writes without asking while the file holds the
/// bytes the app last read or wrote (#10734), and asks once they differ, even at the same length.
#[test]
fn save_asks_about_a_changed_file_only_when_its_bytes_changed() {
    let d = dir("same-bytes");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut writer = app();
    writer.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut writer);
    writer.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut writer);
    let mut app = app();
    io::open_path(&mut app, &path).unwrap();
    assert!(io::save::wait_for_contents(&app).is_some(), "the opened file's baseline is recorded before sync");

    let saved = |app: &VectorcraftApp| vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap().node_count() == objects(app);
    // File › Save, once the file has been compared (on a thread when `on_thread`): did it ask?
    let save = |app: &mut VectorcraftApp, on_thread: bool| {
        rect(app);
        // The comparison stays pending until the test waits for it.
        app.saves.hold_answers = true;
        app.saves.held_from_thread = on_thread;
        assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
        io::save::wait_for_checks(app);
        crate::background::wait_all(app);
        if !app.any_dialog_open() {
            assert!(io::save::wait_for_contents(app).is_some(), "the written file's baseline is recorded before sync");
        }
        app.any_dialog_open()
    };

    // The unchanged stamp answers without a comparison thread.
    assert!(!save(&mut app, false));
    assert!(saved(&app));

    // Read from the file: the same bytes put back.
    put_back(&path, &std::fs::read(&path).unwrap());
    assert!(!save(&mut app, true));
    assert!(saved(&app));

    // Written by that save: the same bytes put back.
    put_back(&path, &std::fs::read(&path).unwrap());
    assert!(!save(&mut app, true));
    assert!(saved(&app));

    // Other bytes of the same length.
    let mut other = std::fs::read(&path).unwrap();
    let last = other.last_mut().unwrap();
    *last ^= 0xff;
    put_back(&path, &other);
    assert!(save(&mut app, true), "asks whether to replace the file");
    assert_eq!(std::fs::read(&path).unwrap(), other, "nothing is written before the answer");
    let _ = std::fs::remove_dir_all(d);
}

/// Opens a file saved by another app, with the file then put back (with other bytes of the same
/// length unless `same`), and one more object: File › Save compares the file before it writes, and
/// the comparison stays pending until the test waits for it or a pass collects it.
fn opened_then_put_back(tag: &str, same: bool) -> (std::path::PathBuf, String, VectorcraftApp) {
    let d = dir(tag);
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut writer = app();
    writer.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut writer);
    writer.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut writer);
    let mut app = app();
    io::open_path(&mut app, &path).unwrap();
    assert!(io::save::wait_for_contents(&app).is_some(), "the opened file's baseline is recorded");
    let mut other = std::fs::read(&path).unwrap();
    if !same {
        let last = other.last_mut().unwrap();
        *last ^= 0xff;
    }
    put_back(&path, &other);
    rect(&mut app);
    app.saves.hold_answers = true;
    // A new stamp at the same length, with the baseline digest taken: the comparison runs on a
    // thread, which may answer before the save's start returns.
    app.saves.held_from_thread = true;
    (d, path, app)
}

/// An automation save whose read roots leave out the document's file does not compare the file's
/// bytes: it asks about the changed file at once and writes nothing before the answer.
#[test]
fn a_save_whose_scope_may_not_read_the_file_asks_without_comparing() {
    let (d, path, mut app) = opened_then_put_back("compare-unreadable", true);
    // The save answers without a comparison: nothing to keep pending.
    app.saves.hold_answers = false;
    let before = std::fs::read(&path).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[d.as_path()]).unwrap();
    let out = vectorcraft_engine::file_access::confine(roots.as_ref(), || app.run("file.save", json!({})));
    let pending = io::save::checks_pending(&app);
    let asked = app.any_dialog_open();
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(out.unwrap()["pending"], "changedOnDisk", "the save asks without starting a comparison");
    assert!(!pending, "no comparison runs");
    assert!(asked, "the changed-on-disk question is open");
    assert_eq!(after, before, "nothing is written before the answer");
}

/// A save whose read roots leave out the file it writes takes no digest of the written file: the
/// digest would read the file outside the save's scope.
#[test]
fn a_save_whose_scope_may_not_read_the_file_takes_no_digest_of_it() {
    let d = dir("written-unreadable");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[d.as_path()]).unwrap();
    let out = vectorcraft_engine::file_access::confine(roots.as_ref(), || app.run("file.saveAs", json!({"path": path})));
    crate::background::wait_all(&mut app);
    let written = std::path::Path::new(&path).exists();
    let digest = io::save::wait_for_contents(&app);
    // Its stamp is recorded: another app's change is asked about by the next save in place.
    std::fs::write(&path, b"another app wrote this").unwrap();
    rect(&mut app);
    let next = vectorcraft_engine::file_access::confine(roots.as_ref(), || app.run("file.save", json!({})));
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(out.is_ok(), "the save starts: {out:?}");
    assert!(written, "the file is written");
    assert!(digest.is_none(), "no digest is taken of a file the save's scope may not read");
    assert_eq!(next.unwrap()["pending"], "changedOnDisk", "the next save asks about the changed file");
    assert_eq!(after, b"another app wrote this", "nothing is written before the answer");
}

/// File › Save a Copy written over the document's own file records that file's new version: the
/// next File › Save writes without asking whether the file changed on disk.
#[test]
fn a_copy_over_the_documents_own_file_is_not_a_change_on_disk() {
    let d = dir("copy-own-file");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut writer = app();
    writer.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut writer);
    writer.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut writer);
    let mut app = app();
    io::open_path(&mut app, &path).unwrap();
    assert!(io::save::wait_for_contents(&app).is_some(), "the opened file's baseline is recorded");
    rect(&mut app);
    let copy = app.run("file.saveCopy", json!({"path": path, "format": "vectorcraft"}));
    crate::background::wait_all(&mut app);
    assert!(copy.is_ok(), "the copy is written: {copy:?}");
    rect(&mut app);
    let copy_path = d.join(".").join("a.vectorcraft").to_string_lossy().to_string();
    let copy = app.run("file.saveCopy", json!({"path": copy_path, "format": "vectorcraft"}));
    crate::background::wait_all(&mut app);
    assert!(copy.is_ok(), "the copy is written: {copy:?}");
    // A path through `..`, which path equality does not resolve.
    std::fs::create_dir_all(d.join("sub")).unwrap();
    rect(&mut app);
    let copy_path = d.join("sub").join("..").join("a.vectorcraft").to_string_lossy().to_string();
    let copy = app.run("file.saveCopy", json!({"path": copy_path, "format": "vectorcraft"}));
    crate::background::wait_all(&mut app);
    let copied = objects(&app);
    rect(&mut app);
    let save = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let asked = app.any_dialog_open();
    let written = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap().node_count();
    let saved = objects(&app);
    let _ = std::fs::remove_dir_all(d);
    assert!(copy.is_ok(), "the copy is written: {copy:?}");
    assert!(save.is_ok(), "the save starts: {save:?}");
    assert!(!asked, "no changed-on-disk question about the app's own copy");
    assert_ne!(written, copied, "the save replaced the copy");
    assert_eq!(written, saved, "the save wrote the document");
}

/// An app that reads and writes real files and writes each save as a background job that runs in
/// line: the job has written its file when the save's command returns, and the app takes the job's
/// result at the next wait.
fn app_writing_in_line() -> VectorcraftApp {
    let mut app = app();
    app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    super::background::with_jobs(&mut app, std::sync::Arc::new(craft::host::InlineJobs));
    app
}

/// A background Save As records the version it wrote: another app's change made after the write
/// and before the app takes the save's result is asked about by the next File › Save.
#[test]
fn a_change_after_a_background_save_as_wrote_the_file_is_asked_about() {
    let d = dir("changed-after-save-as");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app_writing_in_line();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    let out = app.run("file.saveAs", json!({"path": path}));
    let wrote = std::path::Path::new(&path).exists();
    std::fs::write(&path, b"another app wrote this").unwrap();
    crate::background::wait_all(&mut app);
    rect(&mut app);
    let save = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let asked = app.any_dialog_open();
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(out.unwrap()["background"], true, "the save runs as a background job");
    assert!(wrote, "the job wrote the file before the app took its result");
    assert!(save.is_ok(), "the save starts: {save:?}");
    assert!(asked, "the changed-on-disk question is open");
    assert_eq!(after, b"another app wrote this", "nothing is written before the answer");
}

/// The same for a File › Save of the document's own file, which the save flow runs and which is
/// reported to the flow by its write's id.
#[test]
fn a_change_after_a_background_save_wrote_the_file_is_asked_about() {
    let d = dir("changed-after-save");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app_writing_in_line();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut app);
    assert!(io::save::wait_for_contents(&app).is_some(), "the saved file's baseline is recorded");
    rect(&mut app);
    let saving = objects(&app);
    let first = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    let wrote = objects_in(&path);
    std::fs::write(&path, b"another app wrote this").unwrap();
    crate::background::wait_all(&mut app);
    rect(&mut app);
    let save = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let asked = app.any_dialog_open();
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(first.is_ok(), "the first save starts: {first:?}");
    assert_eq!(wrote, Some(saving), "the job wrote the file before the app took its result");
    assert!(save.is_ok(), "the save starts: {save:?}");
    assert!(asked, "the changed-on-disk question is open");
    assert_eq!(after, b"another app wrote this", "nothing is written before the answer");
}

/// An app that saves its document to `name` in `folder` again after another app wrote [`OTHER`] there. The question about
/// that is open while a run of the filter `id` holds the documents → the app, the file's path and the question.
fn asking_while_held(folder: &std::path::Path, name: &str, id: &str) -> (VectorcraftApp, String, craft::ui::dialog::DialogId) {
    use vectorcraft_engine::cmd::plugin::FilterRun;
    use vectorcraft_engine::file_access::check_write;

    let path = folder.join(name).to_string_lossy().to_string();
    let mut app = app();
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| {
        check_write(p)?;
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut app);
    assert!(io::save::wait_for_contents(&app).is_some(), "the saved file's baseline is recorded");
    rect(&mut app);
    std::fs::write(&path, OTHER).unwrap();
    app.session.allow_plugin_grants_from_requests();
    super::plugin_runs::install_calling(&mut app, id, "select.all", "{}", r#"{"objects":[]}"#);
    app.run("file.save", json!({})).unwrap();
    io::save::wait_for_checks(&mut app);
    let question = open_dialogs(&app).pop().expect("the changed-on-disk question is open").id;
    FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": id})).unwrap();
    (app, path, question)
}

/// Answers the changed-on-disk `question` with Replace.
fn answer_replace(app: &mut VectorcraftApp, question: craft::ui::dialog::DialogId) {
    answer_dialog(app, question, &[("choice", json!("proceed"))], true);
}

/// Replace allows the version of the file that was there as the question opened. One that another app writes while the
/// answer waits for a plug-in run is asked about again, and the next Replace allows that one.
#[test]
fn a_version_written_while_the_answer_waits_is_asked_about_again() {
    const LATER: &[u8] = b"another app wrote this later";

    let folder = vectorcraft_testkit::TempDir::new("answer-waits-version");
    let id = "test.ui.save.version";
    let (mut app, path, question) = asking_while_held(&folder, "a.vectorcraft", id);
    answer_replace(&mut app, question);
    std::fs::write(&path, LATER).unwrap();

    app.session.end_plugin_calls();
    poll(&mut app);
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    assert_eq!(std::fs::read(&path).unwrap(), LATER, "the later version is still there");
    let again = open_dialogs(&app).pop().expect("the later version is asked about").id;
    answer_replace(&mut app, again);
    crate::background::wait_all(&mut app);
    assert_eq!(objects_in(&path), Some(objects(&app)), "{}", app.ui.status);
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// An answer about a changed file that waits for a plug-in run holds the save to the access of the caller that gave it,
/// also when a pass of another caller comes before the run ends.
#[test]
fn a_waiting_answer_about_a_changed_file_keeps_the_access_of_the_caller_that_gave_it() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    use vectorcraft_testkit::TempDir;

    let (folder, elsewhere) = (TempDir::new("answer-waits"), TempDir::new("answer-waits-elsewhere"));
    let roots = AutomationRoots::new(&[elsewhere.as_path()], &[elsewhere.as_path()]).unwrap();
    let id = "test.ui.save.access";
    for by_client in [true, false] {
        let (mut app, path, question) = asking_while_held(&folder, &format!("client-{by_client}.vectorcraft"), id);
        if by_client {
            confine(roots.as_ref(), || answer_replace(&mut app, question));
            poll(&mut app);
        } else {
            answer_replace(&mut app, question);
            confine(roots.as_ref(), || poll(&mut app));
        }
        assert_eq!(std::fs::read(&path).unwrap(), OTHER, "the answer waits");

        app.session.end_plugin_calls();
        poll(&mut app);
        crate::background::wait_all(&mut app);
        let refused = std::fs::read(&path).unwrap() == OTHER;
        assert_eq!(refused, by_client, "a confined client answered: {by_client}, {}", app.ui.status);
        assert_eq!(app.session.active().unwrap().is_dirty(), by_client, "a confined client answered: {by_client}");
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}

/// Another app that puts back the same bytes a File › Save wrote, after the write and before the
/// app takes the save's result, does not make the next File › Save ask: the save records the digest
/// of the bytes it wrote.
#[test]
fn the_same_bytes_put_back_after_a_background_save_are_not_asked_about() {
    same_bytes_put_back("same-after-save", app_writing_in_line());
}

/// The same when the save streams the file as it encodes it, as the desktop's native saves do.
#[test]
fn the_same_bytes_put_back_after_a_streamed_save_are_not_asked_about() {
    let mut app = app_writing_in_line();
    app.services.save_stream = Some(std::sync::Arc::new(|p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        let mut file = std::fs::File::create(p).map_err(|e| vectorcraft_engine::EngineError::Other(e.to_string()))?;
        fill(&mut file).map_err(|e| vectorcraft_engine::EngineError::Other(e.to_string()))
    }));
    same_bytes_put_back("same-after-streamed-save", app);
}

/// Saves the document in place, puts the bytes it wrote back as a new file with a later
/// modification time before the app takes the save's result, and saves again.
fn same_bytes_put_back(name: &str, mut app: VectorcraftApp) {
    let d = dir(name);
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut app);
    rect(&mut app);
    let first = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    let wrote = std::fs::read(&path).unwrap();
    let stamp = craft::platform::watch::FileStamp::at(std::path::Path::new(&path));
    // Another app writes the same bytes as a new file.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, &wrote).unwrap();
    let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
    let restamped = craft::platform::watch::FileStamp::at(std::path::Path::new(&path));
    crate::background::wait_all(&mut app);
    rect(&mut app);
    let saving = objects(&app);
    let save = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let asked = app.any_dialog_open();
    let after = objects_in(&path);
    let _ = std::fs::remove_dir_all(d);
    assert!(first.is_ok(), "the first save starts: {first:?}");
    assert_ne!(restamped, stamp, "the file put back has another stamp");
    assert!(save.is_ok(), "the save starts: {save:?}");
    assert!(!asked, "no changed-on-disk question for the same bytes");
    assert_eq!(after, Some(saving), "the save writes the file");
}

/// The number of objects in the document file at `path`; `None` when it can't be read.
fn objects_in(path: &str) -> Option<usize> {
    vectorcraft_format::load(&std::fs::read(path).ok()?).ok().map(|d| d.node_count())
}

/// The test waits for a comparison's own wake: wakes from the test's thread or another watcher
/// thread are not counted, so they cannot end the wait before the comparison's thread wakes.
#[test]
fn only_a_comparisons_thread_counts_as_its_wake() {
    let app = app();
    let start = io::save::wake_from(&app, "craft-file-compare");
    assert_eq!(io::save::wake_from(&app, "craft-file-watch"), start, "a watcher thread's wake is not a comparison's");
    assert_eq!(io::save::wake_from(&app, "test"), start, "another thread's wake is not a comparison's");
    assert_eq!(io::save::wake_from(&app, io::save::COMPARE_THREAD), start + 1, "a comparison's thread wake counts");
}

/// The message of the panic `failed` caught, or an empty string when it did not panic with text.
fn panic_text(failed: std::thread::Result<()>) -> String {
    let Err(payload) = failed else { return String::new() };
    payload.downcast_ref::<String>().cloned().or_else(|| payload.downcast_ref::<&str>().map(|m| (*m).to_string())).unwrap_or_default()
}

fn held_save_failure(app: &mut VectorcraftApp) -> String {
    panic_text(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = app.run("file.save", json!({}));
        io::save::wait_for_checks(app);
    })))
}

/// A wait for a comparison's wake that no comparison owes fails at once instead of waiting.
#[test]
fn a_wait_for_a_wake_no_comparison_owes_fails_at_once() {
    let app = app();
    let start = io::save::wake_from(&app, "test");
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| io::save::wait_for_compare_wakes(&app, start + 1)));
    let text = panic_text(failed);
    assert!(text.contains("no thread is left to give the rest"), "the wait fails at once: {text:?}");
}

/// A test that says a save compares its file on a thread, while the file keeps the stamp the app
/// recorded, fails at the save: the save answers at once, so no comparison's wake would come.
#[test]
fn a_save_said_to_compare_on_a_thread_fails_when_the_file_kept_its_stamp() {
    let d = dir("thread-without-change");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut app);
    let baseline = io::save::wait_for_contents(&app);
    rect(&mut app);
    app.saves.hold_answers = true;
    app.saves.held_from_thread = true;
    let text = held_save_failure(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(baseline, Some(()), "the saved file's baseline is recorded");
    assert!(text.contains("held_from_thread is set"), "the save fails at once: {text:?}");
}

#[test]
fn a_save_said_to_compare_on_a_thread_fails_when_the_length_changed() {
    let (d, path, mut app) = opened_then_put_back("compare-length-changed", true);
    let mut other = std::fs::read(&path).unwrap();
    other.push(0);
    put_back(&path, &other);
    let text = held_save_failure(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(text.contains("held_from_thread is set"), "the different length answers without a worker: {text:?}");
}

#[test]
fn a_save_said_to_compare_on_a_thread_fails_without_a_baseline_digest() {
    let (d, path, mut app) = opened_then_put_back("compare-no-digest", true);
    assert_eq!(io::save::record_stamp_only(&mut app, std::path::Path::new(&path)), Some(()));
    assert_eq!(io::save::wait_for_contents(&app), None, "the watcher now has only the file stamp");
    put_back(&path, &std::fs::read(&path).unwrap());
    let text = held_save_failure(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(text.contains("held_from_thread is set"), "the missing digest leaves no worker: {text:?}");
}

#[test]
fn a_save_said_to_compare_on_a_thread_fails_after_an_inline_comparison() {
    let (d, path, mut app) = opened_then_put_back("compare-inline", true);
    io::save::use_inline_watch(&mut app);
    let uid = app.session.active().unwrap().uid;
    app.saves.known_now(uid, std::path::Path::new(&path));
    assert_eq!(io::save::wait_for_contents(&app), Some(()), "the watcher recorded a digest");
    let mut other = std::fs::read(&path).unwrap();
    *other.last_mut().unwrap() ^= 0xff;
    put_back(&path, &other);
    let text = held_save_failure(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(text.contains("held_from_thread is set"), "a synchronous changed answer has no worker wake: {text:?}");
}

/// A comparison that answers after the document took another file does not ask about the old one.
#[test]
fn a_comparison_for_a_file_the_document_no_longer_uses_asks_nothing() {
    let (d, path, mut app) = opened_then_put_back("compare-retargeted", false);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    let other = d.join("b.vectorcraft").to_string_lossy().to_string();
    app.session.doc_mut().unwrap().path = Some(other.clone());
    let before = std::fs::read(&path).unwrap();
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let asked = app.any_dialog_open();
    let pending = io::save::checks_pending(&app);
    let after = std::fs::read(&path).unwrap();
    // The dropped save freed the flow: the next File › Save writes the new file.
    let next = app.run("file.save", json!({}));
    crate::background::wait_all(&mut app);
    let wrote_new = std::path::Path::new(&other).exists();
    let _ = std::fs::remove_dir_all(d);
    assert!(next.is_ok(), "the next save starts: {next:?}");
    assert!(wrote_new, "the next save writes the document's new file");
    assert!(!asked, "no changed-on-disk question about a file the document no longer uses");
    assert!(!pending, "the comparison is dropped");
    assert_eq!(after, before, "the old file is not written");
}

/// A comparison that answers while a dialog is open over another document waits for it to close,
/// so the save does not activate its own document under the dialog.
#[test]
fn a_comparison_waits_while_a_dialog_is_open_over_another_document() {
    let (d, path, mut app) = opened_then_put_back("compare-under-dialog", true);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let prompt = craft::ui::dialog::StandardPrompt::changed_on_disk("other");
    app.dialogs().unwrap().with(|h| h.open(prompt));
    io::save::wait_for_answers(&mut app);
    let ctx = egui::Context::default();
    io::save::pump(&mut app, &ctx);
    let active = app.session.active_index();
    let pending = io::save::checks_pending(&app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    // Once the dialog closes, the save goes on and writes the file.
    answer_top(&mut app, false);
    io::save::pump(&mut app, &ctx);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(active, Some(1), "the document under the dialog stays active");
    assert!(!pending, "no frames are asked for while the save waits for the dialog");
    assert!(unwritten, "nothing is written while the dialog is open");
    assert!(written, "the save finishes once the dialog closes");
}

/// The opened document of [`opened_then_put_back`] (`same` as there) saved with File › Save while a new document is the
/// current one and a panel shows in its icon column's flyout, and one whole app frame after the comparison answers.
/// No pass runs between the save's start and the answer, since a pass would collect the answer. → the folder, the file,
/// its bytes before the save, the saved document's uid, the app and its frame runner.
fn saved_under_a_flyout(tag: &str, same: bool) -> (std::path::PathBuf, String, Vec<u8>, u64, VectorcraftApp, impl FnMut(&mut VectorcraftApp)) {
    let (d, path, app) = opened_then_put_back(tag, same);
    let before = std::fs::read(&path).unwrap();
    let (mut app, mut frame) = crate::opening::tests::panel_in_flyout(app);
    let uid = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    frame(&mut app);
    crate::opening::tests::assert_only_the_flyout(&app);
    crate::chrome::show_document(&mut app, 0);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    crate::chrome::show_document(&mut app, 1);
    io::save::wait_for_answers(&mut app);
    frame(&mut app);
    crate::background::wait_all(&mut app);
    (d, path, before, uid, app, frame)
}

/// A comparison that answers while a panel shows in its icon column's flyout over another document does not wait for
/// the flyout to close: the panel asks nothing, so the save goes on, writes the file and leaves the flyout open.
#[test]
fn a_comparison_goes_on_while_a_panel_shows_in_its_flyout_over_another_document() {
    let (d, path, _, uid, mut app, mut frame) = saved_under_a_flyout("compare-under-flyout", true);
    let saved = objects_in(&path);
    let checking = io::save::checking(&app, uid);
    let want = app.session.documents().iter().find(|st| st.uid == uid).map(|st| st.doc.node_count());
    frame(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(saved, want, "the save writes the document while the flyout shows");
    assert!(!checking, "the comparison is used");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    crate::opening::tests::assert_only_the_flyout(&app);
}

/// A comparison that finds the file changed on disk while a panel shows in its icon column's flyout over another
/// document asks whether to replace it, over the flyout, and writes nothing before the answer.
#[test]
fn a_changed_file_is_asked_about_while_a_panel_shows_in_its_flyout_over_another_document() {
    let (d, path, before, uid, app, _) = saved_under_a_flyout("changed-under-flyout", false);
    let asked = app.dialog_has_keys();
    let checking = io::save::checking(&app, uid);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let _ = std::fs::remove_dir_all(d);
    assert!(asked, "the changed-on-disk question is open");
    assert!(!checking, "the comparison is used");
    assert!(unwritten, "nothing is written before the answer");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}

/// A context whose first frames have run, so it asks for no more frames of its own.
fn settled() -> egui::Context {
    let ctx = egui::Context::default();
    for _ in 0..10 {
        if !ctx.has_requested_repaint() {
            break;
        }
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint(), "the context settled");
    ctx
}

/// A save that waited for a dialog asks for a frame in the pass whose UI closes the dialog, since
/// its pump ran earlier in that pass and an idle app draws no other frame.
#[test]
fn a_comparison_held_by_a_dialog_asks_for_a_frame_once_the_dialog_closes() {
    let (d, _path, mut app) = opened_then_put_back("compare-wake", true);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let prompt = craft::ui::dialog::StandardPrompt::changed_on_disk("other");
    app.dialogs().unwrap().with(|h| h.open(prompt));
    io::save::wait_for_answers(&mut app);
    io::save::pump(&mut app, &egui::Context::default());
    let open = settled();
    io::save::after_ui(&mut app, &open);
    let while_open = open.has_requested_repaint();
    // The dialog's own pump, which runs after the save's, takes its answer.
    let id = open_dialogs(&app).pop().map(|d| d.id).expect("a dialog is open");
    let window = app.ui_ctx.clone().expect("a window context");
    app.dialogs().unwrap().with(|h| {
        assert!(h.cancel_by_id(&window, id));
        let _ = h.take_by_id::<craft::ui::dialog::StandardPrompt>(id);
    });
    let closed = settled();
    io::save::after_ui(&mut app, &closed);
    let after_close = closed.has_requested_repaint();
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(!while_open, "no frame is asked for while the dialog is open");
    assert!(after_close, "a frame is asked for once the dialog has closed");
}

/// A comparison that answers while a drag goes on in another document waits for the drag to end,
/// so making the save's document active does not cancel the drag.
#[test]
fn a_comparison_waits_while_a_drag_goes_on_in_another_document() {
    let (d, path, mut app) = opened_then_put_back("compare-under-drag", true);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.begin_interaction("drag").unwrap();
    io::save::wait_for_answers(&mut app);
    let ctx = egui::Context::default();
    io::save::pump(&mut app, &ctx);
    let active = app.session.active_index();
    let dragging = app.session.active().is_some_and(|d| d.interaction.is_some());
    let unwritten = std::fs::read(&path).unwrap() == before;
    // Once the drag ends, the save goes on and writes the file.
    app.session.commit_interaction().unwrap();
    io::save::pump(&mut app, &ctx);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(active, Some(1), "the document with the drag stays active");
    assert!(dragging, "the drag is not canceled");
    assert!(unwritten, "nothing is written while the drag goes on");
    assert!(written, "the save finishes once the drag ends");
}

/// Starts a run of filter `id`, which calls commands. Its undo step is labeled “Typing”, as an edit of the Type tool is.
fn begin_filter_named_typing(app: &mut VectorcraftApp, id: &str) {
    use vectorcraft_engine::cmd::plugin::FilterRun;
    use vectorcraft_plugins::wat as tpl;

    app.session.allow_plugin_grants_from_requests();
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = json!({
        "id": id,
        "name": "Typing",
        "kind": "filter",
        "api": 2,
        "permissions": grant,
        "commandAllowlist": ["shape.rectangle"],
    });
    let wasm = wat::parse_str(tpl::returning(&manifest.to_string(), r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": id})).unwrap();
    assert_eq!(app.session.active().unwrap().interaction.as_ref().unwrap().label, "Typing");
}

/// A comparison that answers while a filter that calls commands runs waits for the run to end, so the file never holds
/// what a run drew that ends without a result. The label of the run's undo step does not matter.
#[test]
fn a_comparison_waits_for_a_calling_filter_named_typing() {
    let (d, path, mut app) = opened_then_put_back("compare-filter-typing", true);
    let before = std::fs::read(&path).unwrap();
    let uid = app.session.active().unwrap().uid;
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    let id = "test.ui.save.typing";
    begin_filter_named_typing(&mut app, id);
    let original = app.session.active().unwrap().doc.clone();
    app.session.plugin_call("shape.rectangle", &json!({"x": 50, "y": 50, "width": 5, "height": 5})).unwrap();
    assert_ne!(app.session.active().unwrap().doc, original);

    let ctx = egui::Context::default();
    io::save::wait_for_answers(&mut app);
    io::save::pump(&mut app, &ctx);
    assert!(io::save::checking(&app, uid));
    assert!(!app.background.writes_for(uid));
    assert_eq!(std::fs::read(&path).unwrap(), before);

    app.session.end_plugin_calls();
    assert_eq!(app.session.active().unwrap().doc, original);
    io::save::pump(&mut app, &ctx);
    crate::background::wait_all(&mut app);
    assert!(!io::save::checking(&app, uid));
    assert_ne!(std::fs::read(&path).unwrap(), before);
    let _ = std::fs::remove_dir_all(d);
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// The place picked in a save panel that was open before a filter that calls commands runs is used once the run has
/// ended: the file is written then, and not while the run holds the document.
#[test]
fn a_picked_place_waits_for_a_calling_filter() {
    let d = vectorcraft_testkit::TempDir::new("save-picked-filter");
    let path = d.join("after-filter.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    let picker = scripted(&mut app);
    picks::asks(&mut app, "file.save");
    let id = "test.ui.save.picked";
    begin_filter_named_typing(&mut app, id);
    picker.answer_saved(&path, None);

    poll(&mut app);
    assert!(picker.written().is_empty());
    assert!(!std::path::Path::new(&path).exists());

    app.session.end_plugin_calls();
    poll(&mut app);
    crate::background::wait_all(&mut app);
    assert!(std::path::Path::new(&path).is_file());
    assert_eq!(picker.written(), [path]);
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// A close that waited for a save closes the document once no run of a filter that calls commands holds it.
#[test]
fn a_close_with_a_finished_save_waits_for_a_calling_filter_named_typing() {
    let (d, _path, mut app) = opened_then_put_back("compare-close-filter-typing", true);
    let uid = app.session.active().unwrap().uid;
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    crate::unsaved::saving_for_test(&mut app, uid);
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    assert!(!app.session.active().unwrap().is_dirty());

    let id = "test.ui.close.typing";
    begin_filter_named_typing(&mut app, id);
    let ctx = egui::Context::default();
    crate::unsaved::pump(&mut app, &ctx);
    assert!(app.closing.is_some());
    assert_eq!(app.session.active().unwrap().uid, uid);

    app.session.end_plugin_calls();
    crate::unsaved::pump(&mut app, &ctx);
    assert!(app.closing.is_none());
    assert!(app.session.documents().is_empty());
    let _ = std::fs::remove_dir_all(d);
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// A comparison's thread asks for a frame once it answers: a save started from the UI comes after
/// that frame's repaint decision, and an idle app draws no other frame.
#[test]
fn a_comparison_asks_for_a_frame_once_it_answers() {
    let (d, _path, mut app) = opened_then_put_back("compare-answer-wake", true);
    let ctx = settled();
    app.ui_ctx = Some(ctx.clone());
    // The same bytes at the same length under a new stamp: the comparison runs on its own thread,
    // which may answer before the save's start returns. The test waits for that thread's wake.
    let before = io::save::wake_from(&app, "test");
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    io::save::wait_for_answers(&mut app);
    io::save::wait_for_compare_wakes(&app, before + 1);
    let woke = ctx.has_requested_repaint();
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(woke, "the answer asks for a frame");
}

/// A comparison that answers while a dialog previews a change in the save's own document waits for
/// the preview to end, so the file never holds a change the dialog's Cancel takes back.
#[test]
fn a_comparison_waits_while_its_own_document_shows_a_preview() {
    let (d, path, mut app) = opened_then_put_back("compare-own-preview", true);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.begin_interaction("Move").unwrap();
    io::save::wait_for_answers(&mut app);
    let ctx = egui::Context::default();
    io::save::pump(&mut app, &ctx);
    crate::background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let previewing = app.session.active().is_some_and(|d| d.interaction.is_some());
    // Once the preview is canceled, the save goes on and writes the file.
    app.session.cancel_interaction().unwrap();
    io::save::pump(&mut app, &ctx);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert!(previewing, "the preview stays open");
    assert!(unwritten, "nothing is written while the preview is shown");
    assert!(written, "the save finishes once the preview ends");
}

/// A save with an explicit path that ends while a comparison is pending drops the comparison: its
/// answer would ask about the file with no save left to apply the answer.
#[test]
fn a_save_that_ends_first_drops_the_pending_comparison() {
    let (d, path, mut app) = opened_then_put_back("compare-overtaken", true);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut app);
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let asked = app.any_dialog_open();
    let pending = io::save::checks_pending(&app);
    rect(&mut app);
    let next = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(!asked, "no changed-on-disk question without a save to answer it");
    assert!(!pending, "the comparison is dropped");
    assert!(next.is_ok(), "the next save starts: {next:?}");
}

/// A copy saved to another file while File › Save still compares the document's file does not end that save.
#[test]
fn a_copy_saved_meanwhile_leaves_the_pending_comparison() {
    let (d, path, mut app) = opened_then_put_back("compare-copied", true);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    let copy = d.join("copy.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveCopy", json!({"path": copy, "format": "vectorcraft"})).unwrap();
    crate::background::wait_all(&mut app);
    let copied = std::path::Path::new(&copy).is_file();
    let unwritten = std::fs::read(&path).unwrap() == before;
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&path).unwrap() != before;
    let dirty = app.session.active().unwrap().is_dirty();
    let _ = std::fs::remove_dir_all(d);
    assert!(copied, "the copy is written: {}", app.ui.status);
    assert!(unwritten, "the save still waits for the comparison");
    assert!(written && !dirty, "the save goes on after the copy: {}", app.ui.status);
}

/// A copy saved over the document's own file while File › Save still compares that file is not another app's change:
/// the save goes on without a question. It still asks when another app writes the file after the copy.
#[test]
fn a_copy_over_the_own_file_answers_the_pending_comparison() {
    for changed in [false, true] {
        let (d, path, mut app) = opened_then_put_back(if changed { "own-copy-changed" } else { "own-copy" }, false);
        assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
        app.run("file.saveCopy", json!({"path": path, "format": "vectorcraft"})).unwrap();
        crate::background::wait_all(&mut app);
        if changed {
            put_back(&path, b"another app wrote this");
        }
        rect(&mut app);
        io::save::wait_for_checks(&mut app);
        crate::background::wait_all(&mut app);
        let asked = app.any_dialog_open();
        let dirty = app.session.active().unwrap().is_dirty();
        let kept = std::fs::read(&path).unwrap() == b"another app wrote this";
        let _ = std::fs::remove_dir_all(d);
        assert_eq!((asked, dirty, kept), (changed, changed, changed), "changed after the copy {changed}: {}", app.ui.status);
    }
}

/// Another app's file, written as soon as a copy is over the document's own file, is not taken for that copy: the save that
/// compared the file meanwhile asks before it replaces it.
#[test]
fn a_file_written_right_after_a_copy_is_asked_about() {
    const OTHER: &[u8] = b"another app wrote this";
    let (d, path, mut app) = opened_then_put_back("written-after-copy", false);
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).and_then(|()| std::fs::write(p, OTHER)).map_err(|e| e.to_string())));
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.saveCopy", json!({"path": path, "format": "vectorcraft"})).unwrap();
    crate::background::wait_all(&mut app);
    // The first answer is about the file before the copy, so the file is compared again.
    io::save::wait_for_checks(&mut app);
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let (asked, dirty) = (app.any_dialog_open(), app.session.active().unwrap().is_dirty());
    let kept = std::fs::read(&path).unwrap() == OTHER;
    let _ = std::fs::remove_dir_all(d);
    assert!(asked && dirty && kept, "asked {asked}, unsaved {dirty}, the other file kept {kept}: {}", app.ui.status);
}

/// A save whose comparison found the bytes it knows compares the file again when another app writes it before the save
/// goes on.
#[test]
fn a_file_written_after_its_comparison_is_asked_about() {
    let (d, path, mut app) = opened_then_put_back("written-after-comparison", true);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    io::save::wait_for_answers(&mut app);
    put_back(&path, b"another app wrote this");
    io::save::wait_for_checks(&mut app);
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let (asked, dirty) = (app.any_dialog_open(), app.session.active().unwrap().is_dirty());
    let kept = std::fs::read(&path).unwrap() == b"another app wrote this";
    let _ = std::fs::remove_dir_all(d);
    assert!(asked && dirty && kept, "asked {asked}, unsaved {dirty}, the other file kept {kept}: {}", app.ui.status);
}

/// What another app writes over the document's file, before a save or while one is under way.
const OTHER: &[u8] = b"another app wrote this meanwhile";

/// A document saved as `name` in a fresh folder and changed since, in an app that writes its files on the worker with the
/// engine's writer, as the desktop does. `before` runs on the worker before each file is written, with its path.
fn saved_then_changed(tag: &str, name: &str, before: impl Fn(&str) + Send + Sync + 'static) -> (std::path::PathBuf, String, VectorcraftApp) {
    let d = dir(tag);
    let path = d.join(name).to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    // Given options, an SVG save writes without asking for SVG Options.
    app.run("file.saveAs", json!({"path": path, "options": {}})).unwrap();
    let _ = io::save::wait_for_contents(&app);
    rect(&mut app);
    app.services.write_shared = Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
        before(p);
        vectorcraft_engine::cmd::fileio::write_save_file(p, b).map_err(|e| e.to_string())
    }));
    (d, path, app)
}

/// Writes [`OTHER`] to a path the first time it runs, as another app does once.
fn other_app_once() -> impl Fn(&str) + Send + Sync + 'static {
    let written = std::sync::atomic::AtomicBool::new(false);
    move |path| {
        if !written.swap(true, std::sync::atomic::Ordering::SeqCst) {
            std::fs::write(path, OTHER).unwrap();
        }
    }
}

/// Lets a save that was started go on to its end or to its question. A write that found another version has the file
/// compared again.
fn finish_saving(app: &mut VectorcraftApp) {
    for _ in 0..2 {
        io::save::wait_for_checks(app);
        crate::background::wait_all(app);
    }
}

/// Presses Replace in the changed-on-disk question and lets the save go on.
fn replace_changed(app: &mut VectorcraftApp) {
    let question = open_dialogs(app).pop().expect("the changed-on-disk question").id;
    answer_replace(app, question);
    finish_saving(app);
}

/// Whether the document in front has the changed-on-disk question open, has unsaved changes, and `path` holds [`OTHER`].
fn asks_and_leaves(app: &VectorcraftApp, path: &str) -> (bool, bool, bool) {
    let front = app.session.active().unwrap();
    (io::save::asks(app, front.uid), front.is_dirty(), std::fs::read(path).unwrap() == OTHER)
}

/// [`saved_then_changed`] whose save by `command` has started and waits for the worker, which writes another document's file
/// until the gate opens.
fn save_behind_another(tag: &str, command: &str) -> (std::path::PathBuf, String, VectorcraftApp, super::background::Gate) {
    let gate = super::background::Gate::default();
    let held = gate.clone();
    let (d, path, mut app) = saved_then_changed(tag, "own.vectorcraft", move |path| {
        if path.ends_with("first.vectorcraft") {
            held.wait();
        }
    });
    let picker = scripted(&mut app);
    let own = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": d.join("first.vectorcraft").to_string_lossy()})).unwrap();
    crate::background::bring_to_front(&mut app, own);
    app.run(command, json!({})).unwrap();
    if command == "file.saveAs" {
        picker.answer_saved(&path, None);
        poll(&mut app);
        io::save::wait_for_checks(&mut app);
        answer_top(&mut app, true);
    }
    (d, path, app, gate)
}

/// Another app edits the document's file in place while its save waits for the worker, and keeps the length and the time of
/// the file. The save asks about that version as about any other.
#[cfg(unix)]
#[test]
fn an_edit_that_keeps_the_time_of_a_file_whose_save_waits_is_asked_about() {
    let (d, path, mut app, gate) = save_behind_another("edited-while-waiting", "file.save");
    let uid = app.session.active().unwrap().uid;
    let waits = app.background.writes_for(uid);
    let compared = std::fs::metadata(&path).unwrap();
    let edited = vec![b'x'; usize::try_from(compared.len()).unwrap()];
    let moved = vectorcraft_testkit::edit_until_change_time_moves(std::path::Path::new(&path), || {
        std::fs::write(&path, &edited).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(compared.modified().unwrap()).unwrap();
    });
    gate.open();
    assert!(moved, "the file system gives a changed file another change time");
    finish_saving(&mut app);
    let asked = io::save::asks(&app, uid);
    let kept = std::fs::read(&path).unwrap() == edited;
    let _ = std::fs::remove_dir_all(d);
    assert!(waits, "the save waits for the worker");
    assert!(asked && kept, "asked {asked}, the edited file kept {kept}: {}", app.ui.status);
}

/// Another app writes the document's file while its save waits for the worker, which still writes another document's file.
/// The save leaves that version there and asks about it, also when the save panel named the file, and Replace writes the
/// document.
#[test]
fn a_file_written_while_its_save_waits_for_the_worker_is_asked_about() {
    for command in ["file.save", "file.saveAs"] {
        let (d, path, mut app, gate) = save_behind_another("written-while-waiting", command);
        let waits = app.background.writes_for(app.session.active().unwrap().uid);
        std::fs::write(&path, OTHER).unwrap();
        gate.open();
        finish_saving(&mut app);
        let asked = asks_and_leaves(&app, &path);
        replace_changed(&mut app);
        let saved = objects_in(&path) == Some(objects(&app)) && !app.session.active().unwrap().is_dirty();
        let _ = std::fs::remove_dir_all(d);
        assert!(waits, "{command}: the save waits for the worker");
        assert_eq!(asked, (true, true, true), "{command}: (asked, unsaved, the other file kept): {}", app.ui.status);
        assert!(saved, "{command}: Replace writes the document: {}", app.ui.status);
    }
}

/// Another app writes the document's file once the save has encoded the document, just before the writer replaces the
/// file: with the desktop's typed writer, on the worker and at once, and with a writer that gives its errors as text.
#[test]
fn a_file_written_while_its_save_writes_is_asked_about() {
    for (typed, background) in [(true, true), (true, false), (false, true)] {
        let (d, path, mut app) = if typed {
            let (d, path, mut app) = saved_then_changed("written-while-writing", "own.vectorcraft", |_| {});
            let write = other_app_once();
            app.services.save_stream = Some(std::sync::Arc::new(move |path, fill| {
                vectorcraft_engine::cmd::fileio::write_save_file_with(path, &mut |w| {
                    fill(w)?;
                    write(path);
                    Ok(())
                })
            }));
            (d, path, app)
        } else {
            saved_then_changed("written-while-writing", "own.vectorcraft", other_app_once())
        };
        app.session.prefs.background_save = background;
        app.run("file.save", json!({})).unwrap();
        finish_saving(&mut app);
        let asked = asks_and_leaves(&app, &path);
        replace_changed(&mut app);
        let saved = objects_in(&path) == Some(objects(&app)) && !app.session.active().unwrap().is_dirty();
        let _ = std::fs::remove_dir_all(d);
        let case = format!("typed writer {typed}, background {background}: {}", app.ui.status);
        assert_eq!(asked, (true, true, true), "(asked, unsaved, the other file kept), {case}");
        assert!(saved, "Replace writes the document, {case}");
    }
}

/// Another app writes the document's file while the options of a Save As over that file are open. The OK asks about that
/// version and leaves it there, also when automation wrote a copy to another file meanwhile.
#[test]
fn a_file_written_while_the_options_of_its_save_as_are_open_is_asked_about() {
    let (d, path, mut app) = saved_then_changed("written-during-options", "own.svg", |_| {});
    let picker = scripted(&mut app);
    app.run("file.saveAs", json!({})).unwrap();
    picker.answer_saved(&path, None);
    poll(&mut app);
    finish_saving(&mut app);
    let options = (open_dialogs(&app).len(), io::save::asks(&app, app.session.active().unwrap().uid));
    let copy = d.join("copy.vectorcraft").to_string_lossy().into_owned();
    crate::file_asks::as_automated(&mut app, true, |app| app.run("file.saveCopy", json!({"path": copy}))).unwrap();
    finish_saving(&mut app);
    let copied = objects_in(&copy) == Some(objects(&app));
    std::fs::write(&path, OTHER).unwrap();
    answer_top(&mut app, true);
    finish_saving(&mut app);
    let asked = asks_and_leaves(&app, &path);
    replace_changed(&mut app);
    let (_, unsaved, kept) = asks_and_leaves(&app, &path);
    let _ = std::fs::remove_dir_all(d);
    assert!(copied, "the copy has the document");
    assert_eq!(options, (1, false), "SVG Options is open and nothing is asked yet");
    assert_eq!(asked, (true, true, true), "(asked, unsaved, the other file kept): {}", app.ui.status);
    assert!(!unsaved && !kept, "Replace writes the document: {}", app.ui.status);
}

/// Replace allows the version that was there as the question opened. One that another app writes while the question is
/// open is asked about as well, and the next Replace writes over that one.
#[test]
fn a_file_written_while_the_question_is_open_is_asked_about_again() {
    let (d, path, mut app) = opened_then_put_back("written-while-asked", false);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    finish_saving(&mut app);
    let first = io::save::asks(&app, app.session.active().unwrap().uid);
    put_back(&path, OTHER);
    replace_changed(&mut app);
    let second = asks_and_leaves(&app, &path);
    replace_changed(&mut app);
    let saved = objects_in(&path) == Some(objects(&app)) && !app.session.active().unwrap().is_dirty();
    let _ = std::fs::remove_dir_all(d);
    assert!(first, "the changed file is asked about");
    assert_eq!(second, (true, true, true), "(asked again, unsaved, the later file kept): {}", app.ui.status);
    assert!(saved, "the second Replace writes the document: {}", app.ui.status);
}

/// Close with Save whose write finds a version that another app wrote meanwhile keeps the document open and asks about the
/// file. Replace writes the document and closes it.
#[test]
fn close_with_save_asks_about_a_file_written_while_its_save_writes() {
    let (d, path, mut app) = saved_then_changed("close-written-while-writing", "own.vectorcraft", other_app_once());
    let ctx = app.ui_ctx.clone().unwrap();
    let want = objects(&app);
    app.run("file.close", json!({})).unwrap();
    let prompt = open_dialogs(&app).pop().expect("Save Changes").id;
    answer_dialog(&mut app, prompt, &[("choice", json!("save"))], true);
    finish_saving(&mut app);
    crate::unsaved::pump(&mut app, &ctx);
    let asked = asks_and_leaves(&app, &path);
    replace_changed(&mut app);
    crate::unsaved::pump(&mut app, &ctx);
    let (saved, open) = (objects_in(&path), app.session.documents().len());
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(asked, (true, true, true), "(asked, unsaved, the other file kept): {}", app.ui.status);
    assert_eq!((saved, open), (Some(want), 0), "Replace writes the document and closes it: {}", app.ui.status);
}

/// Cancel Save during a copy's write also ends the document's File › Save that still compares the file.
#[test]
fn cancel_save_ends_a_save_that_still_compares_beside_a_copy() {
    let (d, path, mut app) = opened_then_put_back("cancel-comparing", true);
    let before = std::fs::read(&path).unwrap();
    let gate = super::background::Gate::default();
    let held = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    app.session.prefs.background_save = true;
    let copy = d.join("copy.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveCopy", json!({"path": copy, "format": "vectorcraft"})).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    let canceled = app.run("file.cancelSave", json!({})).unwrap();
    let status = app.ui.status.clone();
    let pending = io::save::checks_pending(&app);
    gate.open();
    crate::background::wait_all(&mut app);
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let dirty = app.session.active().unwrap().is_dirty();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(canceled["cancelled"], 2, "the copy and the save");
    assert_eq!(status, io::SAVE_CANCELED);
    assert!(!pending, "the comparison is dropped");
    assert!(unwritten && dirty, "the document's file stays as it was: {}", app.ui.status);
}

/// A comparison dropped by a save with an explicit path still wakes the window from its thread:
/// that wake is awaited too, so it cannot stand in for the wake of a later save's comparison.
#[test]
fn a_dropped_comparisons_wake_is_awaited() {
    let (d, path, mut app) = opened_then_put_back("compare-dropped-wake", true);
    let start = io::save::awaited_wakes(&app);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.saveAs", json!({"path": path})).unwrap();
    crate::background::wait_all(&mut app);
    let awaited = io::save::awaited_wakes(&app);
    io::save::wait_for_answers(&mut app);
    let woke = io::save::wake_from(&app, "test");
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(awaited, start + 1, "the dropped comparison's wake is awaited");
    assert!(woke >= awaited, "its thread woke the window");
}

/// A comparison that answers while a script runs waits for the script to end, since writing
/// activates the save's document and the engine refuses that while a script runs.
#[test]
fn a_comparison_waits_while_a_script_runs() {
    let (d, path, mut app) = opened_then_put_back("compare-under-script", true);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("script.run", &json!({"source": "1", "name": "t.js"})).unwrap();
    io::save::wait_for_answers(&mut app);
    let ctx = egui::Context::default();
    io::save::pump(&mut app, &ctx);
    let running = app.session.script_running();
    let pending = io::save::checks_pending(&app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    // Once the script ends, the save goes on and writes the file.
    for _ in 0..10_000 {
        if app.session.script_pump().is_some() {
            break;
        }
    }
    let ended = !app.session.script_running();
    io::save::pump(&mut app, &ctx);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert!(running, "the script runs while the comparison answers");
    assert!(!pending, "no frames are asked for while the save waits for the script");
    assert!(unwritten, "nothing is written while the script runs");
    assert!(ended, "the script ended");
    assert!(written, "the save finishes once the script ends");
}

/// Close with Save of a document whose file another app changed asks before it writes over that file. Cancel leaves the
/// file as it is and the document open; Replace writes the document and closes it.
#[test]
fn close_with_save_asks_before_it_replaces_a_changed_file() {
    let (d, path, app) = opened_then_put_back("close-changed", false);
    let mut app = crate::testing::windowed(app);
    let other = std::fs::read(&path).unwrap();
    let mut outcomes = Vec::new();
    for replace in [false, true] {
        app.run("file.close", json!({})).unwrap();
        let prompt = open_dialogs(&app).pop().expect("Save Changes").id;
        answer_dialog(&mut app, prompt, &[("choice", json!("save"))], true);
        io::save::wait_for_checks(&mut app);
        let asked = open_dialogs(&app).pop();
        let unwritten = std::fs::read(&path).unwrap() == other;
        if let Some(question) = asked.as_ref().map(|q| q.id) {
            if replace {
                answer_dialog(&mut app, question, &[("choice", json!("proceed"))], true);
            } else {
                cancel_dialog(&mut app, question);
            }
        }
        crate::background::wait_all(&mut app);
        poll(&mut app);
        let kept = std::fs::read(&path).unwrap() == other;
        outcomes.push((asked.is_some(), unwritten, kept, app.session.documents().len(), app.closing.is_some()));
    }
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(outcomes[0], (true, true, true, 1, false), "Cancel: (asked, unwritten before, unwritten after, open, still closing)");
    assert_eq!(outcomes[1], (true, true, false, 0, false), "Replace: (asked, unwritten before, unwritten after, open, still closing)");
}

/// While the save that a Save answer started compares the document's file, closing again waits for it without a second
/// question, and a prompt says what a slow comparison holds up. Once the file is written the document closes.
#[test]
fn closing_again_while_the_save_compares_the_file_waits_for_it() {
    let (d, path, app) = opened_then_put_back("close-compare-again", true);
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    let before = std::fs::read(&path).unwrap();
    app.now_override = Some(0.0);
    app.run("file.close", json!({})).unwrap();
    let prompt = open_dialogs(&app).pop().expect("Save Changes").id;
    answer_dialog(&mut app, prompt, &[("choice", json!("save"))], true);
    let again = app.run("file.close", json!({})).unwrap();
    let questions = open_dialogs(&app).len();
    app.now_override = Some(2.0 * crate::export_progress::DELAY);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    let waiting = open_dialogs(&app).len();
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    crate::unsaved::pump(&mut app, &ctx);
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(again["pending"], "saving", "closing again waits for the first close");
    assert_eq!(questions, 0, "and asks nothing");
    assert_eq!(waiting, 1, "the prompt says that the document is still being saved");
    assert!(written, "the save writes the file");
    assert_eq!((app.session.documents().len(), open_dialogs(&app).len()), (0, 0), "the document and the prompt close");
}

/// Quit Without Waiting, pressed while the Save answer's file is still compared, quits without asking about the document
/// again: a recovery copy holds its changes.
#[test]
fn quit_without_waiting_leaves_a_file_being_compared() {
    use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
    let (d, path, app) = opened_then_put_back("quit-compare", true);
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    let store = std::sync::Arc::new(MemoryStore::default());
    app.session.recovery.set_store(store.clone());
    let before = std::fs::read(&path).unwrap();
    app.now_override = Some(0.0);
    app.run("app.quit", json!({})).unwrap();
    let prompt = open_dialogs(&app).pop().expect("Save Changes").id;
    answer_dialog(&mut app, prompt, &[("choice", json!("save"))], true);
    app.now_override = Some(2.0 * crate::export_progress::DELAY);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    // Only the prompt is read: a whole pass would also take the comparison's answer and write the file.
    app.dialogs().unwrap().with(|h| {
        let prompt = &mut h.get_mut::<crate::unsaved::WaitPrompt>().expect("the prompt about the save").0;
        prompt.set_choice(craft::ui::dialog::PromptChoice::Alternate);
        assert!(h.confirm::<crate::unsaved::WaitPrompt>(&ctx));
    });
    crate::unsaved::pump_waiting(&mut app, &ctx);
    let (questions, status) = (open_dialogs(&app).len(), app.ui.status.clone());
    let unwritten = std::fs::read(&path).unwrap() == before;
    let copies = store.list().unwrap().iter().filter(|name| name.ends_with(".vectorcraft")).count();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!((questions, status.as_str()), (0, "quit"), "the app quits without another question");
    assert!(unwritten, "the file is not written");
    assert_eq!(copies, 1, "a recovery copy holds the changes");
}

/// A control client that closes again while the Save answer's file is compared gets its reply once the file is written and
/// the document is closed.
#[test]
fn a_clients_close_waits_for_the_comparison_of_the_save_before_it() {
    let (d, path, app) = opened_then_put_back("client-close-compare", true);
    let mut app = crate::testing::windowed(app);
    let before = std::fs::read(&path).unwrap();
    let uid = app.session.active().unwrap().uid;
    app.run("file.close", json!({})).unwrap();
    let prompt = open_dialogs(&app).pop().expect("Save Changes").id;
    answer_dialog(&mut app, prompt, &[("choice", json!("save"))], true);
    let compared = io::save::checking(&app, uid);
    let _ = crate::background::in_foreground(&mut app, |app| app.run("file.close", json!({ "index": 0 })));
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert!(compared, "the first close compares the file");
    assert!(written, "the file is written when the reply comes: {}", app.ui.status);
    assert!(app.session.documents().is_empty(), "and the document is closed");
}

/// Continue in Background, pressed while the save still compares the file, also hides the write that follows.
#[test]
fn continue_in_background_during_the_comparison_hides_the_write_after_it() {
    let (d, _, app) = opened_then_put_back("close-compare-hidden", true);
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.now_override = Some(0.0);
    app.run("file.close", json!({})).unwrap();
    let prompt = open_dialogs(&app).pop().expect("Save Changes").id;
    answer_dialog(&mut app, prompt, &[("choice", json!("save"))], true);
    app.now_override = Some(2.0 * crate::export_progress::DELAY);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    let prompt = open_dialogs(&app).pop().expect("the prompt about the save").id;
    answer_dialog(&mut app, prompt, &[("choice", json!("proceed"))], true);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    io::save::wait_for_checks(&mut app);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    let hidden: Vec<bool> = app.background.jobs.iter().map(|job| job.hidden).collect();
    crate::background::wait_all(&mut app);
    crate::unsaved::pump(&mut app, &ctx);
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(hidden, [true], "the write runs out of sight");
    assert!(app.session.documents().is_empty(), "the document closes: {}", app.ui.status);
}

/// Close with Save takes the place of another save of the document that is under way: a Save As whose panel is still open,
/// or a copy over the document's own file, which would leave the document modified. The file is written and the document
/// closes.
#[test]
fn close_with_save_takes_the_place_of_a_save_under_way() {
    for command in ["file.saveAs", "file.saveCopy"] {
        let (d, path, app) = opened_then_put_back("close-over-save", true);
        let mut app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        let copies = command == "file.saveCopy";
        // The copy's comparison stays pending until the close, however soon its thread answers.
        app.saves.hold_answers = copies;
        app.saves.held_from_thread = copies;
        let picker = scripted(&mut app);
        let before = std::fs::read(&path).unwrap();
        app.run(command, json!({})).unwrap();
        let asked = picker.requests().len();
        let uid = app.session.active().unwrap().uid;
        if copies {
            picker.answer_saved(&path, None);
            poll(&mut app);
        }
        let compares = io::save::checking(&app, uid);
        app.run("file.close", json!({})).unwrap();
        // Only the prompt about the changes is read: a whole pass would take the copy's answer first and write it.
        app.dialogs().unwrap().with(|h| {
            h.get_mut::<craft::ui::dialog::HostedUnsavedChangesDialog>().expect("Save Changes").set_answer(craft::quit::CloseAnswer::Save);
            assert!(h.confirm::<craft::ui::dialog::HostedUnsavedChangesDialog>(&ctx));
        });
        crate::unsaved::pump(&mut app, &ctx);
        io::save::wait_for_checks(&mut app);
        crate::background::wait_all(&mut app);
        crate::unsaved::pump(&mut app, &ctx);
        let changed = std::fs::read(&path).unwrap() != before;
        let _ = std::fs::remove_dir_all(d);
        assert_eq!((asked, compares), (1, copies), "{command} is under way");
        assert!(changed, "{command}: the document's own file is written: {}", app.ui.status);
        assert_eq!(picker.written(), [path], "{command}: only the close's save writes");
        assert!(app.session.documents().is_empty(), "{command}: the document closes: {}", app.ui.status);
    }
}

/// A held comparison stays pending after the pick that names the document's own file, also when its answer comes with the
/// pick. The copy is written once the test waits for it.
#[test]
fn a_held_comparison_of_a_picked_file_stays_pending_when_it_answers_at_once() {
    let (d, path, mut app) = opened_then_put_back("compare-picked-at-once", true);
    io::save::use_inline_watch(&mut app);
    let uid = app.session.active().unwrap().uid;
    app.saves.known_now(uid, std::path::Path::new(&path));
    assert_eq!(io::save::wait_for_contents(&app), Some(()), "the watcher recorded a digest");
    put_back(&path, &std::fs::read(&path).unwrap());
    // The inline watcher compares without a thread.
    app.saves.held_from_thread = false;
    let picker = scripted(&mut app);
    app.run("file.saveCopy", json!({})).unwrap();
    picker.answer_saved(&path, None);
    poll(&mut app);
    let (pending, early) = (io::save::checking(&app, uid), picker.written());
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    let _ = std::fs::remove_dir_all(d);
    assert!(pending, "the copy waits for its comparison");
    assert_eq!(early, Vec::<String>::new(), "nothing is written before the test takes the answer");
    assert_eq!(picker.written(), [path], "the copy is written after it");
}

/// Print and Save As in the app refuse a switch that is not true or false and write no file. A saved Save As step
/// uses the default, and the next save works.
#[test]
fn print_and_save_refuse_a_switch_that_is_not_true_or_false() {
    let d = dir("wrong-switch");
    let (pdf, path) = (d.join("job.pdf"), d.join("a.vectorcraft"));
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    for value in [json!("true"), json!(null)] {
        let error = app.run("file.print", json!({"path": pdf, "forPrinter": value})).unwrap_err();
        assert!(error.contains("`forPrinter` must be true or false"), "{error}");
    }
    let params = json!({"path": path, "separateArtboards": "false"});
    let error = app.run("file.saveAs", params.clone()).unwrap_err();
    assert!(error.contains("`separateArtboards` must be true or false"), "{error}");
    assert!(!pdf.exists() && !path.exists(), "nothing was written");

    app.replay("file.saveAs", params).unwrap();
    assert!(path.exists(), "the saved step writes the file");
    rect(&mut app);
    app.run("file.save", json!({})).unwrap();
    assert!(!app.session.doc().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(d);
}

/// Close with Save waits while the save compares the document's file, then closes the document
/// once the save has written it.
#[test]
fn close_waits_while_its_save_compares_the_file() {
    let (d, path, mut app) = opened_then_put_back("compare-close", true);
    let before = std::fs::read(&path).unwrap();
    let uid = app.session.active().unwrap().uid;
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile");
    crate::unsaved::saving_for_test(&mut app, uid);
    let ctx = egui::Context::default();
    crate::unsaved::pump(&mut app, &ctx);
    let waiting = app.closing.is_some();
    let open = app.session.documents().len();
    io::save::wait_for_checks(&mut app);
    crate::background::wait_all(&mut app);
    crate::unsaved::pump(&mut app, &ctx);
    let closed = app.session.documents().is_empty();
    let written = std::fs::read(&path).unwrap() != before;
    let _ = std::fs::remove_dir_all(d);
    assert!(waiting, "Close waits for the comparison");
    assert_eq!(open, 1, "the document stays open while its file is compared");
    assert!(written, "the save writes the file");
    assert!(closed, "the document closes once it is saved");
}
