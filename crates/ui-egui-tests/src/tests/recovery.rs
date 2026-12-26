//! Data Recovery in the app: the timer (driven by a fake clock), copies written in the background,
//! the Recover Documents dialog at launch, and quitting leaving no copies behind.

use std::sync::Arc;

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

use crate::{Services, VectorcraftApp, background, recovery};

include!("../../../ui-egui/src/tests/support/tests/recovery.rs");

#[test]
fn the_timer_writes_modified_documents_every_interval() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, Services::default());
    app.session.prefs.autosave_interval = 2;
    // The first tick starts the clock; nothing before the interval has passed.
    assert_eq!(recovery::tick(&mut app, 10.0), 0);
    assert_eq!(recovery::tick(&mut app, 129.0), 0);
    assert_eq!(copies(&store), 0);
    assert_eq!(recovery::tick(&mut app, 130.0), 1);
    assert_eq!(copies(&store), 1);
    assert_eq!(app.ui.status, "Saved recovery data for Untitled-1");
    // Unchanged: the next round writes nothing.
    assert_eq!(recovery::tick(&mut app, 250.0), 0);
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 300.0), 0, "the interval runs from the last round");
    assert_eq!(recovery::tick(&mut app, 370.0), 1);
    assert_eq!(copies(&store), 1, "the same copy, rewritten");
    // Turned off: no copies, and the clock starts again when turned back on.
    app.session.prefs.autosave_recovery = false;
    app.run("shape.ellipse", json!({"x": 150, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 1000.0), 0);
    app.session.prefs.autosave_recovery = true;
    assert_eq!(recovery::tick(&mut app, 1001.0), 0);
    assert_eq!(recovery::tick(&mut app, 1121.0), 1);
    // A clock that goes back restarts the interval instead of writing.
    app.run("shape.ellipse", json!({"x": 10, "y": 50, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 5.0), 0);
    assert_eq!(recovery::tick(&mut app, 125.0), 1);
}

#[test]
fn copies_are_written_in_the_background_and_go_on_save() {
    let store = Arc::new(MemoryStore::default());
    let services = Services {
        write: Some(Box::new(|_: &str, _: &[u8]| Ok(()))),
        write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))),
        ..Default::default()
    };
    let mut app = app_with(&store, services);
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    assert_eq!(app.background.jobs.len(), 1, "on the worker");
    assert!(app.ui.status.starts_with("Saving recovery data for Untitled-1"), "{}", app.ui.status);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1);
    assert!(app.session.doc().unwrap().recovery.is_some());
    // Saving (in the background too) removes it.
    app.run("file.save", json!({"path": "/docs/a.vectorcraft"})).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 0);
}

#[test]
fn quitting_with_nothing_unsaved_leaves_no_copies() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, Services::default());
    app.run("file.recovery.save", json!({})).unwrap();
    assert_eq!(copies(&store), 1);
    // Undone back to the saved state, then quit: the copy goes.
    app.run("edit.undo", json!({})).unwrap();
    app.run("app.quit", json!({})).unwrap();
    assert_eq!(app.ui.status, "quit");
    assert_eq!(copies(&store), 0);
}

#[test]
fn the_timer_asks_for_frames_while_idle() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut app = app_with(&store, Services::default());
    app.session.prefs.autosave_interval = 2;
    // The interval and the heartbeat each want a frame on time, even with no input.
    let wait = recovery::frame(&mut app, 0.0).unwrap();
    assert!((1.0..=60.0).contains(&wait), "{wait}");
    app.session.prefs.autosave_recovery = false;
    assert!(recovery::frame(&mut app, 1.0).is_none());
}

/// A recovery round that can't start names the recovery folder in use, whether the preference or
/// the app set it, the error, and what to do.
#[test]
fn a_round_that_fails_names_the_folder_in_use_and_what_to_do() {
    let dir = scratch("round");
    let file = dir.join("not-a-folder");
    std::fs::write(&file, b"").unwrap();
    let shown = file.to_string_lossy().into_owned();
    let mut app = app_in_folder(&shown, Services::default());
    assert_eq!(recovery::tick(&mut app, 120.0), 0);
    let start = format!("Couldn't save recovery data: {shown} is not a folder: ");
    let end = format!(". Copies go to {shown}, the default recovery folder{TO_DO}");
    assert!(app.ui.status.starts_with(&start) && app.ui.status.ends_with(&end), "{}", app.ui.status);
    // A preference of spaces is no preference.
    app.session.prefs.recovery_folder = "  ".into();
    assert_eq!(recovery::tick(&mut app, 240.0), 0);
    assert!(app.ui.status.starts_with(&start) && app.ui.status.ends_with(&end), "{}", app.ui.status);
    app.session.prefs.recovery_folder = format!(" {shown} ");
    assert_eq!(recovery::tick(&mut app, 360.0), 0);
    let end = format!(". Copies go to {shown}, the folder set in Preferences{TO_DO}");
    assert!(app.ui.status.starts_with(&start) && app.ui.status.ends_with(&end), "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A collision known before planning no longer causes a worker failure. The worker must save
/// to a different name, preserve the obstructing folder and leave the edited draft restorable.
#[test]
fn a_preexisting_folder_collision_preserves_its_contents_and_saves_the_edited_draft() {
    let dir = scratch("preexisting");
    let folder = dir.join("recovery");
    let shown = folder.to_string_lossy().into_owned();
    let mut app = app_in_folder(&shown, on_the_worker());
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    background::wait_all(&mut app);
    let name = app.session.doc().unwrap().recovery.as_ref().unwrap().file.clone();
    let copy = folder.join(format!("{name}.vectorcraft"));
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join("in-the-way"), b"keep me").unwrap();
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 240.0), 1);
    background::wait_all(&mut app);
    let next = app.session.doc().unwrap();
    let fresh = next.recovery.as_ref().unwrap().file.clone();
    assert_ne!(name, fresh);
    assert!(folder.join(format!("{fresh}.vectorcraft")).is_file());
    let count = next.doc.node_count();
    assert_eq!(app.ui.status, "Saved recovery data for Untitled-1");
    drop(app);
    let mut launch = Session::new();
    launch.recovery.set_default_folder(Some(shown));
    let r = launch.execute("file.recovery.restore", &json!({"file":fresh})).unwrap();
    assert_eq!(r["restored"].as_array().unwrap().len(), 1);
    assert_eq!(launch.doc().unwrap().doc.node_count(), count);
    assert!(copy.is_dir());
    assert_eq!(std::fs::read(copy.join("in-the-way")).unwrap(), b"keep me");
    drop(launch);
    std::fs::remove_dir_all(dir).unwrap();
}

/// With a store the host installed there is no folder to name: a copy that fails shows the job's
/// own line with the document's title, both on the worker and when it is written right away.
#[test]
fn a_copy_that_fails_in_a_host_store_names_the_document() {
    let worker = Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    for services in [worker, Services::default()] {
        let store: Arc<dyn RecoveryStore> = Arc::new(Refusing(MemoryStore::default()));
        let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..services });
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app.session.prefs.autosave_interval = 2;
        recovery::tick(&mut app, 0.0);
        assert_eq!(recovery::tick(&mut app, 120.0), 1);
        background::wait_all(&mut app);
        assert_eq!(app.ui.status, "Saving recovery data for Untitled-1 failed: the store is full");
    }
}

/// Of two copies started in one round, the first one to finish leaves the second one's
/// "Saving…" line, and the second one reports.
#[test]
fn a_copy_that_finishes_leaves_the_line_of_a_copy_started_after_it() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, on_the_worker());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 2);
    let second = app.ui.status.clone();
    let Some(title) = second.strip_prefix("Saving recovery data for ").and_then(|s| s.strip_suffix('…')) else {
        panic!("{second}");
    };
    let title = title.to_string();
    background::wait_until(&mut app, |app| app.background.jobs.len() == 1);
    assert_eq!(app.ui.status, second);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 2);
    assert_eq!(app.ui.status, format!("Saved recovery data for {title}"));
}

/// Issue #367: a tab whose timers were paused (in the background) long enough for another tab to
/// take it for gone and discard its copy writes the copy again on its first heartbeat after it
/// resumes, even with the timer off (the copy was written by hand).
#[test]
fn a_resumed_tab_writes_again_the_copies_another_tab_discarded() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut a = app_with(&store, Services::default());
    a.session.prefs.autosave_recovery = false;
    a.run("file.recovery.save", json!({})).unwrap();
    recovery::frame(&mut a, 0.0);
    store.set_now(1_000_000 + 400);
    let mut b = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    b.run("file.recovery.discard", json!({})).unwrap();
    assert_eq!(copies(&store), 0);
    store.set_now(1_000_000 + 410);
    recovery::frame(&mut a, 30.0);
    assert_eq!(copies(&store), 0, "the store is looked at with the heartbeat, not every frame");
    recovery::frame(&mut a, 410.0);
    assert_eq!(copies(&store), 1);
    assert_eq!(a.ui.status, "Saved recovery data for Untitled-1");
}
