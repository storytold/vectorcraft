//! Save Changes to File Automatically: the timer (driven by a fake clock) saves the document in
//! front to its own native file, and leaves alone the documents a save would have to ask about.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp, autosave, background, io};

/// An app that reads and writes real files.
fn app() -> VectorcraftApp {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

/// A fresh folder for one test.
fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-ui-autosave-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rect(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
}

fn dirty(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.is_dirty())
}

/// A new document with one rectangle, saved as `name` in `d`, then changed again.
fn saved_then_changed(d: &std::path::Path, name: &str) -> (String, VectorcraftApp) {
    let path = d.join(name).to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    // Given options, an SVG save writes without asking for SVG Options.
    app.run("file.saveAs", json!({"path": path, "options": {}})).unwrap();
    background::wait_all(&mut app);
    // A native file's baseline is recorded once written, so the next save compares against it.
    let _ = io::save::wait_for_contents(&app);
    rect(&mut app);
    (path, app)
}

/// A round of the timer at `now`, then whatever save it started, to its end.
fn tick(app: &mut VectorcraftApp, now: f64) {
    app.saves.hold_answers = true;
    autosave::frame(app, now);
    io::save::wait_for_checks(app);
    background::wait_all(app);
}

#[test]
fn a_saved_native_document_is_saved_to_its_file_once_the_interval_passes() {
    let d = dir("interval");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    // Off by default: no timer, nothing written.
    tick(&mut app, 10.0);
    let off = (dirty(&app), std::fs::read(&path).unwrap() == before);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    // The first round starts the clock; nothing is written before the interval has passed.
    tick(&mut app, 100.0);
    tick(&mut app, 159.0);
    let early = (dirty(&app), std::fs::read(&path).unwrap() == before);
    tick(&mut app, 160.0);
    let after = std::fs::read(&path).unwrap();
    let saved = vectorcraft_format::load(&after).map(|doc| doc.node_count());
    let asked = app.any_dialog_open();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(off, (true, true), "nothing is saved while the preference is off");
    assert_eq!(early, (true, true), "nothing is saved before the interval has passed");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
    assert_ne!(after, before, "the file was written");
    assert_eq!(saved.ok(), Some(app.session.doc().unwrap().doc.node_count()), "the file holds the document's changes");
    assert!(!asked, "nothing was asked");
}

#[test]
fn documents_a_save_would_ask_about_are_left_for_file_save() {
    let d = dir("left-alone");
    // Saved as SVG: writing it back could lose what SVG does not keep.
    let (path, mut svg) = saved_then_changed(&d, "a.svg");
    let before = std::fs::read(&path).unwrap();
    // Never saved: a save would ask where.
    let mut untitled = app();
    untitled.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut untitled);
    for app in [&mut svg, &mut untitled] {
        app.session.prefs.save_to_file_automatically = true;
        app.session.prefs.save_to_file_interval = 1;
        tick(app, 0.0);
        tick(app, 61.0);
    }
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(dirty(&svg) && dirty(&untitled), "both keep their unsaved changes");
    assert_eq!(after, before, "the SVG file is not written");
    assert!(!svg.any_dialog_open() && !untitled.any_dialog_open(), "nothing was asked");
}

/// Puts `bytes` back at `path` as a new file with a later modification time, as a sync folder
/// does, so the next save in place compares the file before it writes.
fn put_back(path: &str, bytes: &[u8]) {
    let later = std::fs::metadata(path).unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
    let next = format!("{path}.sync");
    std::fs::write(&next, bytes).unwrap();
    std::fs::File::options().write(true).open(&next).unwrap().set_modified(later).unwrap();
    std::fs::rename(&next, path).unwrap();
}

#[test]
fn an_automatic_save_overtaken_by_another_document_is_cancelled_not_resumed() {
    let (d, path, before, mut app) = held_behind("front");
    let a = app.session.documents()[0].uid;
    let front = app.session.active().unwrap().uid;
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let held = (app.session.active().unwrap().uid, std::fs::read(&path).unwrap() == before);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    // Back in front, the old comparison is not used: nothing is written until the next round.
    app.run("document.activate", json!({"index": 0})).unwrap();
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let not_resumed = (std::fs::read(&path).unwrap() == before, dirty(&app));
    app.saves.held_from_thread = false;
    tick(&mut app, 121.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(held, (front, true), "the new document stays in front and the file is not written");
    assert!(cancelled, "the overtaken save is cancelled");
    assert_eq!(not_resumed, (true, true), "the cancelled save is not resumed once its document is in front again");
    assert_ne!(after, before, "the next round compares the file again and writes it");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
}

#[test]
fn turning_the_preference_off_cancels_a_waiting_automatic_save() {
    let (d, path, before, mut app) = held_behind("off");
    let a = app.session.documents()[0].uid;
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.session.prefs.save_to_file_automatically = false;
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let _ = std::fs::remove_dir_all(d);
    assert!(cancelled, "the waiting save is cancelled once the preference is off");
    assert!(unwritten, "the file is not written");
    assert!(dirty(&app), "the document keeps its unsaved changes");
}

/// Document `a.vectorcraft`'s automatic save compares its file while a new document comes to the
/// front, so the save is held → the folder, the file's path, its bytes before and the app.
fn held_behind(tag: &str) -> (std::path::PathBuf, String, Vec<u8>, VectorcraftApp) {
    let d = dir(tag);
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    put_back(&path, &std::fs::read(&path).unwrap());
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    app.saves.hold_answers = true;
    app.saves.held_from_thread = true;
    autosave::frame(&mut app, 0.0);
    autosave::frame(&mut app, 60.0);
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    io::save::wait_for_answers(&mut app);
    (d, path, before, app)
}

#[test]
fn an_overtaken_automatic_save_leaves_other_documents_saving() {
    let (d, path, before, mut app) = held_behind("per-document");
    let a = app.session.documents()[0].uid;
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    // The document in front gets a file of its own and changes again.
    let other = d.join("b.vectorcraft").to_string_lossy().to_string();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": other, "options": {}})).unwrap();
    background::wait_all(&mut app);
    let _ = io::save::wait_for_contents(&app);
    rect(&mut app);
    let other_before = std::fs::read(&other).unwrap();
    autosave::frame(&mut app, 120.0);
    io::save::wait_for_answers(&mut app);
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let other_after = std::fs::read(&other).unwrap();
    let a_unwritten = (io::save::checking(&app, a), std::fs::read(&path).unwrap() == before);
    let _ = std::fs::remove_dir_all(d);
    assert_ne!(other_after, other_before, "the document in front is saved while the other one's save waits");
    assert!(!dirty(&app), "the document in front has no unsaved changes once saved");
    assert_eq!(a_unwritten, (false, true), "the first document's save was cancelled, its file not written");
}

#[test]
fn close_asking_cancels_a_held_automatic_save() {
    let (d, path, before, mut app) = held_behind("close");
    let a = app.session.documents()[0].uid;
    app.run("document.activate", json!({"index": 0})).unwrap();
    // Close asks about the document: the automatic save gives way to the answer.
    crate::unsaved::saving_for_test(&mut app, a);
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    app.closing = None;
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let _ = std::fs::remove_dir_all(d);
    assert!(cancelled, "the automatic save is cancelled while Close asks");
    assert!(unwritten, "the file is not written");
    assert!(dirty(&app), "the document keeps its unsaved changes for the answer");
}

#[test]
fn file_save_takes_over_a_waiting_automatic_save() {
    let (d, path, before, mut app) = held_behind("takeover");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.saves.held_from_thread = false;
    let a = app.session.active().unwrap().uid;
    let r = app.run("file.save", json!({}));
    // The new comparison is the user's: turning the preference off doesn't cancel it.
    let users = !autosave::started(&app, a);
    app.session.prefs.save_to_file_automatically = false;
    autosave::frame(&mut app, 61.0);
    io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(r.is_ok(), "File › Save is not refused as a save in progress: {r:?}");
    assert!(users, "the timer no longer owns the document once File › Save takes it over");
    assert_ne!(after, before, "the file is written");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
}

#[test]
fn automatic_saves_pause_while_agents_can_control_the_window() {
    let d = dir("agents");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    let (_requests, rx) = std::sync::mpsc::channel();
    app.channel = Some(craft::automation::ControlChannel::new(rx));
    tick(&mut app, 0.0);
    tick(&mut app, 60.0);
    let paused = (std::fs::read(&path).unwrap() == before, dirty(&app));
    app.channel = None;
    tick(&mut app, 61.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(paused, (true, true), "nothing is written while agents can control the window");
    assert_ne!(after, before, "the save goes on once they can't");
}
