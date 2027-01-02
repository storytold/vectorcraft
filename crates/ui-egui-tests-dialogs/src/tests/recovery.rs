//! Data Recovery in the app: the timer (driven by a fake clock), copies written in the background,
//! the Recover Documents dialog at launch, and quitting leaving no copies behind.

use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::dialog::{RecoveryDialog, StackDialog};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

use crate::{Services, VectorcraftApp, background, dialogs, recovery};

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

const CONTROL_RECOVERY: &str = "key null and one field, `choice`: `recover` (the default) or `discard`";

/// The Data Recovery question as docs/control-protocol.md describes it, answered with requests sent as an agent
/// sends them: listed with key null and the one field `choice`; confirm restores the copy, and `discard` then
/// confirm deletes it.
#[test]
fn the_documented_recovery_answers_restore_or_delete_the_copy() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &[CONTROL_RECOVERY]);
    for (requests, restored) in [
        (vec![("ui.dialog.confirm", json!({}))], true),
        (vec![("ui.dialog.set", json!({"field": "choice", "value": "discard"})), ("ui.dialog.confirm", json!({}))], false),
    ] {
        let store = Arc::new(MemoryStore::default());
        let mut crashed = app_with(&store, Services::default());
        crashed.run("file.recovery.save", json!({})).unwrap();
        drop(crashed);
        let mut app = launch(&store);
        assert!(recovery::offer(&mut app));
        frame(&mut app);
        let ctx = app.ui_ctx().clone().expect("an app with a window");
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the question is listed");
        assert_eq!((listed["key"].clone(), listed["fields"].clone()), (json!(null), json!({"choice": "recover"})), "{listed}");
        for (method, params) in requests {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
        }
        assert!(!is_open::<RecoveryDialog>(&app));
        assert_eq!((app.session.documents().len(), copies(&store)), if restored { (1, 1) } else { (0, 0) }, "restored: {restored}");
    }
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
fn a_second_app_never_asks_about_a_running_apps_copies() {
    let store = Arc::new(MemoryStore::default());
    let mut a = app_with(&store, Services::default());
    a.run("file.recovery.save", json!({})).unwrap();
    // B launches while A runs: no Recover Documents dialog, A's copy untouched.
    let mut b = launch(&store);
    recovery::frame(&mut b, 0.0);
    frame(&mut b);
    assert!(!b.any_dialog_open());
    assert_eq!(copies(&store), 1);
    // A crashes: the next launch asks.
    drop(a);
    let mut c = launch(&store);
    recovery::frame(&mut c, 0.0);
    frame(&mut c);
    assert!(is_open::<RecoveryDialog>(&c));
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

/// The end of a failed recovery round's status line: how to use another folder.
const TO_DO: &str = "; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)";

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

/// Hold the serial worker while the next copy is planned, then temporarily hide the marker.
/// The write itself must fail, not the planning step. Restore the marker and check that the
/// previous good draft and its details survived the failure.
fn fail_next_copy(app: &mut VectorcraftApp, folder: &std::path::Path, during: impl FnOnce(&mut VectorcraftApp)) {
    let name = app.session.doc().unwrap().recovery.as_ref().unwrap().file.clone();
    let copy = folder.join(format!("{name}.vectorcraft"));
    let details = folder.join(format!("{name}.json"));
    let before = (std::fs::read(&copy).unwrap(), std::fs::read(&details).unwrap());
    let marker = copy.parent().unwrap().join(".vectorcraft-recovery-area");
    let parked = marker.with_extension("parked");
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    super::background::threaded(app);
    let (release, wait) = std::sync::mpsc::channel();
    let queued = background::run(app, true, String::new(), None, move |_| wait.recv().map_err(|e| e.to_string()), |_, r| r).unwrap();
    assert_eq!(queued["background"], true);
    assert_eq!(recovery::tick(app, 240.0), 1);
    std::fs::rename(&marker, &parked).unwrap();
    during(app);
    release.send(json!(null)).unwrap();
    background::wait_all(app);
    std::fs::rename(&parked, &marker).unwrap();
    assert_eq!((std::fs::read(copy).unwrap(), std::fs::read(details).unwrap()), before);
    assert_eq!(app.session.doc().unwrap().recovery.as_ref().unwrap().file, name);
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

/// A copy that fails on the background worker is reported the same way, not as the job's own
/// "Saving recovery data for … failed" line.
#[test]
fn a_copy_that_fails_in_the_background_names_the_folder_and_what_to_do() {
    let dir = scratch("copy");
    let folder = dir.join("recovery");
    let shown = folder.to_string_lossy().into_owned();
    let services = Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    let mut app = app_in_folder(&shown, services);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    assert_eq!(app.background.jobs.len(), 1, "on the worker");
    background::wait_all(&mut app);
    assert_eq!(app.ui.status, "Saved recovery data for Untitled-1");
    fail_next_copy(&mut app, &folder, |app| {
        // A folder chosen while the copy runs isn't the one that failed.
        app.session.prefs.recovery_folder = dir.join("chosen-later").to_string_lossy().into_owned();
    });
    let end = format!(". Copies go to {shown}, the default recovery folder{TO_DO}");
    assert!(app.ui.status.starts_with("Couldn't save recovery data for Untitled-1: ") && app.ui.status.ends_with(&end), "{}", app.ui.status);
    // Kept for replies to automation clients, which hide it outside their read roots.
    assert_eq!(app.recovery.named, std::slice::from_ref(&shown));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store the host installed whose document copies can't be written (other entries, such as
/// locks, can).
struct Refusing(MemoryStore);

impl RecoveryStore for Refusing {
    fn list(&self) -> Result<Vec<String>, String> {
        self.0.list()
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.0.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if name.ends_with(".vectorcraft") { Err("the store is full".into()) } else { self.0.write(name, bytes) }
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.0.remove(name)
    }
    fn location(&self) -> String {
        self.0.location()
    }
    fn lock(&self, area: &str) -> Result<vectorcraft_engine::cmd::recovery::Lock, String> {
        self.0.lock(area)
    }
    fn now(&self) -> Option<i64> {
        self.0.now()
    }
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

/// A copy that fails after a newer message was shown leaves that message in the status bar, in a
/// store the host installed and in a recovery folder; the folder is still recorded.
#[test]
fn a_copy_that_fails_later_keeps_a_newer_status() {
    let store: Arc<dyn RecoveryStore> = Arc::new(Refusing(MemoryStore::default()));
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..on_the_worker() });
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    app.session.prefs.autosave_interval = 2;
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    app.status("Newer");
    background::wait_all(&mut app);
    assert_eq!(app.ui.status, "Newer");

    let dir = scratch("later");
    let folder = dir.join("recovery");
    let shown = folder.to_string_lossy().into_owned();
    let mut app = app_in_folder(&shown, on_the_worker());
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    background::wait_all(&mut app);
    fail_next_copy(&mut app, &folder, |app| app.status("Newer"));
    assert_eq!(app.ui.status, "Newer");
    assert_eq!(app.recovery.named, std::slice::from_ref(&shown));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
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

/// A heartbeat that finds a copy gone while none can be made (a plug-in run holds the documents)
/// has it written once one can.
#[test]
fn a_copy_found_gone_while_copies_wait_is_written_again_afterward() {
    use vectorcraft_plugins::wat as tpl;
    const FILTER: &str = "test.ui.recovery.filter";
    let store = Arc::new(MemoryStore::without_locks());
    let mut app = app_with(&store, Services::default());
    app.session.allow_plugin_grants_from_requests();
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{FILTER}","name":"Test","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    app.session.prefs.autosave_recovery = false;
    app.run("file.recovery.save", json!({})).unwrap();
    recovery::frame(&mut app, 0.0);
    store.set_now(1_000_000 + 400);
    let mut other = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    other.run("file.recovery.discard", json!({})).unwrap();
    store.set_now(1_000_000 + 410);
    vectorcraft_engine::cmd::plugin::FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": FILTER})).unwrap();
    recovery::frame(&mut app, 410.0);
    assert_eq!(copies(&store), 0, "the run holds the documents");
    app.session.end_plugin_calls();
    recovery::frame(&mut app, 411.0);
    assert_eq!(copies(&store), 1);
    vectorcraft_plugins::registry::remove(FILTER);
}

/// A copy found gone while its document is still being written is written again once that ends, not
/// left to the next round.
#[test]
fn a_copy_found_gone_while_its_document_is_written_is_written_again_afterward() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut app = app_with(&store, on_the_worker());
    app.session.prefs.autosave_recovery = false;
    app.run("file.recovery.save", json!({})).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1);
    recovery::frame(&mut app, 0.0);
    store.set_now(1_000_000 + 400);
    let mut other = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    other.run("file.recovery.discard", json!({})).unwrap();
    store.set_now(1_000_000 + 410);
    let uid = app.session.active().unwrap().uid;
    let (release, wait) = std::sync::mpsc::channel();
    let work = move |_: background::Writer| wait.recv().map_err(|e| e.to_string());
    background::run(&mut app, true, String::new(), Some(uid), work, |_, r| r).unwrap();
    recovery::frame(&mut app, 410.0);
    assert_eq!(app.background.jobs.len(), 1, "the document is still being written");
    release.send(json!(null)).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 0);
    recovery::frame(&mut app, 411.0);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1, "the copy found gone is written once the document can be");
}

/// A store with an area that can't be listed, where document copies can't be written while `full`.
struct Unlistable {
    inner: Arc<MemoryStore>,
    full: bool,
    /// Whether it has records of the entries it wrote.
    records: bool,
}

impl RecoveryStore for Unlistable {
    fn list(&self) -> Result<Vec<String>, String> {
        self.inner.list()
    }
    fn areas(&self) -> Result<Vec<String>, String> {
        let mut areas = self.inner.areas()?;
        areas.push("unreadable".into());
        Ok(areas)
    }
    fn list_area(&self, area: &str) -> Result<Vec<String>, String> {
        if area == "unreadable" { Err("the area is unreadable".into()) } else { self.inner.list_area(area) }
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if self.full && name.ends_with(".vectorcraft") { Err("the store is full".into()) } else { self.inner.write(name, bytes) }
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.inner.remove(name)
    }
    fn location(&self) -> String {
        self.inner.location()
    }
    fn lock(&self, area: &str) -> Result<vectorcraft_engine::cmd::recovery::Lock, String> {
        self.inner.lock(area)
    }
    fn owns(&self, _name: &str) -> bool {
        self.records
    }
    fn wrote(&self, _name: &str) -> bool {
        self.records
    }
    fn now(&self) -> Option<i64> {
        self.inner.now()
    }
}

/// When nothing is asked at the start, the status line shows the first warning, and its notes have every one.
#[test]
fn every_startup_warning_is_kept_when_nothing_is_asked() {
    let inner = Arc::new(MemoryStore::default());
    let mut crashed = app_with(&inner, Services::default());
    crashed.run("file.recovery.save", json!({})).unwrap();
    drop(crashed);
    let document = inner.list().unwrap().into_iter().find(|name| name.ends_with(".vectorcraft")).unwrap();
    inner.write(&document, b"").unwrap();
    let store: Arc<dyn RecoveryStore> = Arc::new(Unlistable { inner, full: false, records: false });
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..Default::default() });
    app.adopt_context(&crate::testing::ui_context());
    assert!(!recovery::offer(&mut app));
    let (shown, notes) = app.ui.status_notes.clone().expect("the warnings are kept");
    let damaged =
        format!("The file {document} in the Data Recovery folder can't be opened. Move it to another folder, or delete it if you don't need it.");
    assert_eq!(notes, [damaged.clone(), "Some recovery data could not be checked. Check access to the Data Recovery folder.".into()]);
    assert_eq!([shown, app.ui.status.clone()], [damaged.clone(), damaged]);
}

/// The warning that some recovery data couldn't be checked stays in the status line's notes after a
/// discard, which opens nothing, and after a restore that fails.
#[test]
fn a_discard_and_a_failed_restore_keep_the_startup_warning() {
    const WARNING: &str = "Some recovery data could not be checked. Check access to the Data Recovery folder.";
    for (choice, full) in [("discard", false), ("recover", true)] {
        let inner = Arc::new(MemoryStore::default());
        let mut crashed = app_with(&inner, Services::default());
        crashed.run("file.recovery.save", json!({})).unwrap();
        drop(crashed);
        let store: Arc<dyn RecoveryStore> = Arc::new(Unlistable { inner: inner.clone(), full, records: true });
        let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..Default::default() });
        app.adopt_context(&crate::testing::ui_context());
        assert!(recovery::offer(&mut app));
        frame(&mut app);
        answer::<RecoveryDialog>(&mut app, Some(choice));
        assert!(app.session.documents().is_empty());
        let status = app.ui.status.clone();
        let (shown, notes) = app.ui.status_notes.clone().expect("the warning is kept");
        assert_eq!(shown, status);
        if choice == "discard" {
            assert_eq!(status, format!("Discarded 1 recovered document: {WARNING}"));
            assert_eq!(notes, [WARNING]);
            assert_eq!(copies(&inner), 0);
        } else {
            assert!(status.contains("the store is full"), "{status}");
            assert_eq!(notes, [status.as_str(), WARNING]);
            assert_eq!(copies(&inner), 1);
        }
    }
}

/// Even an error cleaning up a sibling must not silence the one startup offer. A committed
/// destination still opens if the source cannot be unlinked, with the warning in the UI.
#[cfg(unix)]
#[test]
fn startup_recovery_shows_a_cleanup_warning_without_losing_the_document() {
    use std::os::unix::fs::PermissionsExt as _;
    use vectorcraft_engine::cmd::recovery::FolderStore;
    let root = scratch("cleanup-warning");
    let mut crashed = app_in_folder(&root.to_string_lossy(), Services::default());
    crashed.run("file.recovery.save", json!({})).unwrap();
    let source = root.join(crashed.session.recovery.own_area().unwrap());
    drop(crashed);
    let store = FolderStore::new(&root);
    drop(store.lock("100-1").unwrap());
    store.write("100-1/old-1.json", b"{}").unwrap();
    let stale = root.join("100-1");
    let mode = |dir: &std::path::Path, m| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(&stale, 0o500);
    mode(&source, 0o500);
    if std::fs::write(stale.join("writable"), b"").is_ok() {
        // Root is not subject to these permissions.
        mode(&stale, 0o700);
        mode(&source, 0o700);
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.recovery.set_default_folder(Some(root.to_string_lossy().into_owned()));
    app.adopt_context(&crate::testing::ui_context());
    recovery::frame(&mut app, 0.0);
    frame(&mut app);
    assert!(app.ui.status.contains("clean up"), "{}", app.ui.status);
    answer::<RecoveryDialog>(&mut app, None);
    mode(&stale, 0o700);
    mode(&source, 0o700);
    assert!(source.join("Untitled-1-1.vectorcraft").exists());
    assert!(stale.join("old-1.json").exists());
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.views.len(), 1);
    assert!(app.ui.status.contains("Restored") && app.ui.status.contains("clean up"), "{}", app.ui.status);
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
