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
