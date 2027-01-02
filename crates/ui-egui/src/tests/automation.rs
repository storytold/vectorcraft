//! `vectorcraft --control <port> --automation-read-root <dir> --automation-write-root <dir>` (#832):
//! control requests read and write only inside the roots; the person at the keyboard is not
//! confined.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::file_access::AutomationRoots;

use crate::background::SharedWriteFn;
use craft::automation::actions::ActionList;
use craft::automation::{ControlRequest, Reply};

use super::picks::{answer_dialog, open_dialogs};
use crate::dialogs::plugin::InstallOrigin;
use crate::{Services, VectorcraftApp};

include!("../tests/support/tests/automation.rs");

/// The Actions panel's list of the sets `sets` (`[{name, actions: [{name, steps}]}]`, as preferences
/// save them).
fn action_list(sets: Value) -> ActionList {
    crate::panels::actions::prefs::deserialize(sets).unwrap()
}

/// Every step of an action that a request plays stays inside the roots, also one that runs after the request: after a
/// person's OK of a step's dialog, or in a later frame. A step whose dialog a request answers stays inside them too,
/// when a person plays the action.
#[test]
fn the_steps_of_an_action_stay_inside_the_roots_after_the_request() {
    use crate::panels::actions::{CONTINUE_PLAYBACK, PLAY_AT, PlaybackOptions, PlaybackSpeed, STOP_STEP, tests_support};
    let (mut app, tx, base) = confined("action-steps");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let rectangle = json!(["shape.rectangle", {"x": 0, "y": 0, "width": 20, "height": 10}]);
    let outside = json!(["file.place", {"path": s(base.join("outside/b.svg")), "link": false}]);
    let stop = json!([STOP_STEP, {"message": "", "allowContinue": true}]);
    let one = |name: &str, steps: &[&Value], dialogs: &[usize]| json!({"name": name, "steps": steps, "dialog_steps": dialogs});
    app.ui.actions = action_list(json!([{"name": "set", "actions": [
        one("dialog", &[&rectangle, &outside], &[0]),
        one("paced", &[&rectangle, &outside], &[]),
        one("answered", &[&outside, &rectangle], &[0]),
        one("continued", &[&stop, &rectangle, &outside], &[]),
    ]}]));
    let play = |action: usize| json!({"set": 0, "action": action});
    let refused = |text: &str| assert!(text.contains("outside the read root"), "{text}");
    let objects = |app: &VectorcraftApp| app.session.active().unwrap().doc.node_count();

    let r = request(&mut app, &tx, "engine.execute", json!({"command": PLAY_AT, "params": play(0)}));
    assert_eq!(r["result"]["atDialog"], true, "{r}");
    let before = objects(&app);
    let top = open_dialogs(&app).pop().expect("the step's dialog").id;
    answer_dialog(&mut app, top, &[], true);
    refused(&app.ui.status);
    assert_eq!(objects(&app), before + 1, "only the rectangle");
    assert!(app.ui.action_playing.is_none());

    app.ui.status.clear();
    app.ui.action_playback = PlaybackOptions { speed: PlaybackSpeed::Step, ..Default::default() };
    let r = request(&mut app, &tx, "engine.execute", json!({"command": PLAY_AT, "params": play(1)}));
    assert_eq!(r["result"]["pending"], 1, "{r}");
    // The first frame shows the step before, and the next one runs the step after it.
    let play_on = |app: &mut VectorcraftApp| {
        app.ui.status.clear();
        tests_support::frame(app, 0.0);
        tests_support::frame(app, 0.0);
        refused(&app.ui.status);
        assert!(app.ui.action_playing.is_none());
    };
    play_on(&mut app);

    // A request that lets a person's action play on, at a step's dialog or at a stop, confines the steps after it.
    app.run(PLAY_AT, play(0)).unwrap();
    assert_eq!(request(&mut app, &tx, "ui.dialog.confirm", json!({}))["ok"], true);
    // The window's next pass closes the dialog whose OK the app accepted. Until then no other dialog of a playback opens.
    let accepted = open_dialogs(&app).pop().expect("the accepted dialog, which the next pass closes").id;
    answer_dialog(&mut app, accepted, &[], true);
    assert!(open_dialogs(&app).is_empty(), "the accepted dialog closed");
    play_on(&mut app);
    app.run(PLAY_AT, play(3)).unwrap();
    let r = request(&mut app, &tx, "engine.execute", json!({"command": CONTINUE_PLAYBACK, "params": {}}));
    assert_eq!(r["result"]["pending"], 1, "{r}");
    play_on(&mut app);
    // Continue in the stop's message box, as a request presses it, does the same.
    app.run(PLAY_AT, play(3)).unwrap();
    assert_eq!(request(&mut app, &tx, "ui.dialog.confirm", json!({"choice": "proceed"}))["ok"], true);
    play_on(&mut app);

    app.ui.action_playback = PlaybackOptions::default();
    app.run(PLAY_AT, play(2)).unwrap();
    let r = request(&mut app, &tx, "ui.dialog.confirm", json!({}));
    refused(r["error"].as_str().expect("the request's OK is refused"));
    let before = objects(&app);
    let top = open_dialogs(&app).pop().expect("the dialog stays open").id;
    answer_dialog(&mut app, top, &[], true);
    assert!(objects(&app) > before + 1, "the person's OK places the file and draws the rectangle: {}", app.ui.status);
    let _ = std::fs::remove_dir_all(base);
}

/// A request's OK that unlocks a PDF being placed succeeds, and the next request reaches the pages the dialog then shows.
/// A `path` outside the read root is refused as it is set, and the dialog stays locked.
#[test]
fn a_confirm_that_unlocks_a_placed_pdf_leaves_its_pages_to_the_next_request() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let (mut app, tx, base) = confined("unlock-pdf");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let pages = [PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), PdfPage::new(200.0, 100.0, "0 g 0 0 30 30 re f")];
    let [read, other, outside] = ["in/read.pdf", "in/other.pdf", "outside/c.pdf"].map(|name| s(base.join(name)));
    for (path, password) in [(&read, "first"), (&other, "second"), (&outside, "second")] {
        std::fs::write(path, pdf(&pages, Some(password))).unwrap();
    }
    crate::place::run_for_user(&mut app, &json!({"path": read})).unwrap();
    let before = objects(&app);
    let name = |app: &mut VectorcraftApp, path: &str| {
        let fields = json!([{"field": "path", "value": path}, {"field": "password", "value": "second"}]);
        request(app, &tx, "ui.dialog.set", json!({ "fields": fields }))
    };
    let r = name(&mut app, &outside);
    assert!(r["error"].as_str().is_some_and(|e| e.contains("outside the read root")), "{r}");
    let fields = dialog_fields(&app).unwrap();
    assert_eq!((&fields["__locked"], &fields["path"]), (&json!(true), &json!(read)));

    let r = name(&mut app, &other);
    assert_eq!(r["ok"], true, "{r}");
    let r = request(&mut app, &tx, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(objects(&app), before, "the dialog asks for the page first");
    let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "page", "value": 2}));
    assert_eq!(r["result"]["fields"]["page"], 2, "{r}");
    let r = request(&mut app, &tx, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(objects(&app), before + 1);
    let _ = std::fs::remove_dir_all(base);
}

/// A confirm's reply held on a dialog's OK, sent once the app answers it, shows a path outside the read root that the
/// request sent by its file name only, as a reply sent at once does.
#[test]
fn a_held_confirm_hides_the_paths_outside_the_read_root() {
    let (mut app, _tx, base) = confined("held-confirm");
    let outside = s(base.join("outside/b.svg"));
    let params = json!({"fields": [{"field": "file", "value": outside}], "action": "confirm"});
    let (mut req, reply) = ControlRequest::new("ui.dialog.set", params);
    let target = (egui::Id::unique("held-confirm"), 1);
    app.held_confirms.push(crate::control::HeldConfirm::hold(&mut req, target, None, crate::control::Hiding::default()));
    // The control channel answers the held confirm with the app's refusal.
    req.reply.send(json!({"ok": false, "error": format!("cannot read {outside}")})).unwrap();
    app.poll_held();
    let r = reply.try_recv().expect("the reply is sent once the answer has come");
    assert_eq!(r["ok"], false, "{r}");
    assert!(!r.to_string().contains(&s(base.join("outside"))), "{r}");
    assert!(r["error"].as_str().is_some_and(|e| e.contains("b.svg")), "{r}");
    assert!(app.held_confirms.is_empty(), "no confirm waits");
    let _ = std::fs::remove_dir_all(base);
}

/// A request can't name a file outside the read root in Import PDF, which a person's OK would then open.
#[test]
fn a_request_names_no_pdf_outside_the_read_root_to_open() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let (mut app, tx, base) = confined("import-pdf-path");
    let pages = pdf(&[PdfPage::new(100.0, 100.0, ""), PdfPage::new(200.0, 100.0, "")], None);
    let [read, other, outside] = ["in/read.pdf", "in/other.pdf", "outside/c.pdf"].map(|name| s(base.join(name)));
    for path in [&read, &other, &outside] {
        std::fs::write(path, &pages).unwrap();
    }
    crate::io::open_path(&mut app, &read).unwrap();
    let name = |path: &str| json!({"field": "path", "value": path});
    let r = request(&mut app, &tx, "ui.dialog.set", name(&outside));
    assert!(r["error"].as_str().is_some_and(|e| e.contains("outside the read root")), "{r}");
    assert_eq!(dialog_fields(&app).unwrap()["path"], json!(read));
    let r = request(&mut app, &tx, "ui.dialog.set", name(&other));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(dialog_fields(&app).unwrap()["path"], json!(other));
    let _ = std::fs::remove_dir_all(base);
}

/// In one session with a library loaded from outside the read root: the library keeps its file-name
/// id, a reply that names its path shows the file name, a save without a path leaves out the
/// document's file, and a save or export to a path the client gave in the write root keeps that path
/// in `path` and `files`, also in a `command.batch` step's result, as a batch's error log does in `errorLogPath`. A refused path outside the write root is still shown by its file name.
#[test]
fn control_saves_keep_the_given_path_beside_a_hidden_library() {
    let (mut app, tx, base) = confined("save-and-library");
    let library = s(base.join("outside/b.svg"));
    app.ui.color_guide_limit = format!("loaded/{library}");
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    let own = s(base.join("out/doc.vectorcraft"));
    app.run("file.saveAs", json!({"path": own})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let r = request(&mut app, &tx, "app.save", json!({}));
    assert!(r["result"].get("path").is_none() && !r.to_string().contains(&s(base.join("out"))), "{r}");
    let r = request(&mut app, &tx, "app.save", json!({"path": own}));
    assert_eq!(r["result"]["path"], json!(own), "{r}");
    let split = s(base.join("out/split.vectorcraft"));
    let r = request(&mut app, &tx, "engine.execute", json!({"command": "file.save", "params": {"path": split, "separateArtboards": true}}));
    assert_eq!(r["result"]["path"], json!(split), "{r}");
    assert_eq!(r["result"]["files"][0], json!(split), "{r}");
    let batched = s(base.join("out/batched.vectorcraft"));
    let steps = json!({"commands": [{"command": "document.save", "params": {"path": batched}}]});
    let r = request(&mut app, &tx, "engine.execute", json!({"command": "command.batch", "params": steps}));
    assert_eq!(r["result"]["results"][0]["path"], json!(batched), "{r}");
    let log = s(base.join("out/errors.txt"));
    let steps = json!([{"command": "object.unlockAll", "params": {}}]);
    let params = json!({"source": "folder", "folder": s(base.join("in")), "commands": steps, "errorLogPath": log});
    let r = request(&mut app, &tx, "engine.execute", json!({"command": "action.batch", "params": params}));
    assert_eq!(r["result"]["errorLogPath"], json!(log), "{r}");
    let svg = s(base.join("out/a.svg"));
    let r = request(&mut app, &tx, "app.export", json!({"path": svg, "wait": true}));
    assert_eq!(r["result"]["path"], json!(svg), "{r}");
    app.ui.status = format!("from {library}");
    let r = request(&mut app, &tx, "test.status", json!({}));
    assert_eq!(r["result"], "from b.svg", "{r}");
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    assert_eq!(r["result"]["ui"]["color_guide_limit"], "loaded/b.svg", "{r}");
    let refused = s(base.join("outside/c.vectorcraft"));
    let r = request(&mut app, &tx, "app.save", json!({"path": refused, "wait": true}));
    assert!(r["error"].as_str().is_some_and(|e| e.contains("outside the write root") && !e.contains(&refused)), "{r}");
    let _ = std::fs::remove_dir_all(base);
}

/// A shortcut set another app saved (`.kys`) is read only from inside the read root, whichever way a
/// control request names it: `shortcutSet.read`, Import Shortcut Set, Keyboard Shortcuts' Import…
/// and File › Open.
#[test]
fn shortcut_sets_are_read_only_inside_the_read_root() {
    let (mut app, tx, base) = confined("kys");
    let set = "/Menus {\n /Acme\\ Undo { /Modifiers 0 /Key 48 }\n}\n";
    std::fs::write(base.join("in/a.kys"), set).unwrap();
    std::fs::write(base.join("outside/b.kys"), set).unwrap();
    let execute = |command: &str, path: PathBuf| json!({"command": command, "params": {"path": s(path)}});
    let r = request(&mut app, &tx, "engine.execute", execute("shortcutSet.read", base.join("in/a.kys")));
    assert_eq!(r["result"]["entries"][0]["name"], "Acme Undo", "{r}");
    for (method, params) in [
        ("engine.execute", execute("shortcutSet.read", base.join("outside/b.kys"))),
        ("engine.execute", execute("ui.shortcutImportDialog", base.join("outside/b.kys"))),
        ("engine.execute", execute("shortcuts.import", base.join("outside/b.kys"))),
        ("app.open", json!({"path": s(base.join("outside/b.kys"))})),
    ] {
        let r = request(&mut app, &tx, method, params.clone());
        assert!(r["error"].as_str().is_some_and(|e| e.contains("outside the read root")), "{method} {params}: {r}");
        assert!(open_dialogs(&app).is_empty() && app.shortcuts_dialog.is_none(), "{method} {params}: no dialog opens");
    }
    let r = request(&mut app, &tx, "engine.execute", execute("ui.shortcutImportDialog", base.join("in/a.kys")));
    assert_eq!(r["ok"], true, "{r}");
    assert!(app.shortcuts_dialog.is_some(), "Keyboard Shortcuts opens to review the set");
    let _ = std::fs::remove_dir_all(base);
}

/// A control request whose file or folder is of the wrong type is an error. No dialog opens, and no document is opened or
/// saved.
#[test]
fn a_file_of_the_wrong_type_is_refused_and_opens_no_picker() {
    let (mut app, tx, base) = confined("path-types");
    let own = s(base.join("out/doc.vectorcraft"));
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    app.run("file.saveAs", json!({"path": own})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let list = json!([s(base.join("in/a.svg"))]);
    let execute = |command: &str, params: Value| ("engine.execute", json!({"command": command, "params": params}));
    let text = "`path` must be a string";
    for ((method, params), says) in [
        (execute("file.open", json!({"path": list})), text),
        (execute("file.save", json!({"path": list})), text),
        (execute("file.newFromTemplate", json!({"path": list})), text),
        (execute("file.export.png", json!({"path": list})), text),
        (execute("file.print", json!({"path": list})), text),
        (execute("docInfo.save", json!({"path": list})), text),
        (execute("ui.installPlugin", json!({"path": list})), text),
        (execute("ui.installPlugin", json!({"dataBase64": list})), "`dataBase64` must be a string"),
        (execute("ui.findFontsInFolder", json!({"folder": list})), "`folder` must be a string"),
        (execute("file.place", json!({"paths": s(base.join("in/a.svg"))})), "`paths` must be a list"),
        (execute("file.place", json!({"paths": [s(base.join("in/a.svg")), 5]})), "paths must be strings"),
        (execute("file.place", json!({"path": s(base.join("in/a.svg")), "paths": [5]})), "paths must be strings"),
        (execute("file.place", json!({"path": s(base.join("in/a.txt")), "name": 5})), "`name` must be a string"),
        (execute("file.place", json!({"pth": s(base.join("in/a.svg"))})), "unknown parameter `pth`"),
        (("app.open", json!({"path": list})), text),
        (("app.save", json!({"path": list})), text),
        (("ui.render", json!({"path": list})), text),
        (("ui.screenshot", json!({"path": list})), text),
    ] {
        let r = request(&mut app, &tx, method, params.clone());
        assert!(r["error"].as_str().is_some_and(|e| e.contains(says)), "{method} {params}: {r}");
        assert!(open_dialogs(&app).is_empty(), "{method} {params}: no dialog opens");
    }
    // Check file validation with full parameter checking disabled, then exercise the app entry point.
    for (command, params) in [("file.open", json!({"path": list})), ("file.save", json!({"path": list})), ("file.print", json!({"path": list}))] {
        let e = crate::menus::check_call(&app.session, command, &params, false).unwrap_err();
        assert_eq!(e, text, "{command}");
        assert!(crate::menus::check_call(&app.session, command, &json!({"path": null, "noSuchKey": 1}), false).is_ok(), "{command}");
        let error = app.run(command, params).unwrap_err();
        assert!(error.contains(text), "{command}: {error}");
        assert!(open_dialogs(&app).is_empty(), "{command}: no dialog opens");
    }
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.session.active().unwrap().is_dirty(), "nothing is saved over the document's own file");
    // A null list beside a path is one left out.
    let (method, params) = execute("file.place", json!({"path": s(base.join("in/a.svg")), "paths": null}));
    let r = request(&mut app, &tx, method, params);
    assert_eq!((&r["ok"], &r["result"]["format"]), (&json!(true), &json!("svg")), "{r}");
    let _ = std::fs::remove_dir_all(base);
}

/// The files that the app writes itself, such as a set of shortcuts or a picture of an artboard, do not
/// replace the open drawing through a link to it.
#[test]
fn a_file_the_app_writes_itself_keeps_the_open_drawing_behind_a_link() {
    let (mut app, tx, base) = confined("data-file-link");
    let (own, link) = (base.join("out/doc.vectorcraft"), base.join("out/notes.txt"));
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    app.run("file.saveAs", json!({"path": s(own.clone())})).unwrap();
    std::fs::hard_link(&own, &link).unwrap();
    let before = std::fs::read(&own).unwrap();
    let execute = |command: &str| ("engine.execute", json!({"command": command, "params": {"path": s(link.clone())}}));
    for (method, params) in
        [execute("docInfo.save"), execute("shortcuts.export"), execute("shortcuts.exportText"), ("ui.render", json!({"path": s(link.clone())}))]
    {
        let r = request(&mut app, &tx, method, params.clone());
        assert!(r["error"].as_str().is_some_and(|e| e.contains("the file of an open document")), "{method} {params}: {r}");
        assert_eq!(std::fs::read(&own).unwrap(), before, "{method} {params}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn note_recent_records_the_spelling_without_a_key_when_read_is_refused() {
    let (mut app, _, base) = confined("recent-key");
    let outside = s(base.join("outside/b.svg"));
    crate::io::note_recent(&mut app, &outside);
    assert!(app.ui.recent_keys.contains_key(&outside));

    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        assert!(vectorcraft_engine::file_access::check_read(&outside).is_err());
        crate::io::note_recent(&mut app, &outside);
    });
    assert!(!app.ui.recent_keys.contains_key(&outside));
    assert_eq!(app.ui.recent_files, [outside]);
    let _ = std::fs::remove_dir_all(base);
}

/// An Open Recent entry saved with no resolved path that a confined client may not read is left
/// for a later lookup that may read it, and that lookup still drops it as another spelling.
#[test]
fn note_recent_looks_up_an_entry_refused_to_a_confined_client_later() {
    let (mut app, _, base) = confined("recent-legacy");
    let (inside, outside) = (s(base.join("in/a.svg")), s(base.join("outside/a.svg")));
    std::fs::copy(&inside, &outside).unwrap();
    let alias = s(base.join("in").join("..").join("outside").join("a.svg"));
    app.ui.recent_files = vec![alias.clone()];

    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::io::note_recent(&mut app, &inside));
    crate::background::wait_lookups(&mut app);
    assert_eq!(app.ui.recent_files, [inside.clone(), alias]);
    assert!(app.ui.recent_keys.contains_key(&inside), "{:?}", app.ui.recent_keys);
    assert_eq!(app.ui.recent_keys.len(), 1, "{:?}", app.ui.recent_keys);

    crate::io::note_recent(&mut app, &outside);
    crate::background::wait_lookups(&mut app);
    assert_eq!(app.ui.recent_files, [outside, inside]);
    let _ = std::fs::remove_dir_all(base);
}

/// A host that keeps each job for the test to run.
#[derive(Default)]
struct HeldJobs(std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl craft::host::Jobs for HeldJobs {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

/// An open that may read an Open Recent entry looks it up even while a confined client's lookup of
/// it, which the client may not read, has not ended.
#[test]
fn note_recent_looks_up_an_entry_again_while_a_confined_lookup_of_it_runs() {
    let (mut app, _, base) = confined("recent-legacy-race");
    let held = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, held.clone());
    let (inside, outside) = (s(base.join("in/a.svg")), s(base.join("outside/a.svg")));
    std::fs::copy(&inside, &outside).unwrap();
    let alias = s(base.join("in").join("..").join("outside").join("a.svg"));
    app.ui.recent_files = vec![alias];

    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::io::note_recent(&mut app, &inside));
    crate::io::note_recent(&mut app, &outside);
    let jobs = std::mem::take(&mut *held.0.lock().unwrap());
    assert_eq!(jobs.len(), 2, "each open looks the entry up");
    jobs.into_iter().for_each(|job| job());
    crate::background::poll(&mut app);
    assert_eq!(app.ui.recent_files, [outside, inside]);
    let _ = std::fs::remove_dir_all(base);
}

/// An open under one read root looks an Open Recent entry up even while a lookup of it under another
/// read root, which may not read it, has not ended.
#[test]
fn note_recent_looks_up_an_entry_again_while_a_lookup_under_another_read_root_runs() {
    let (mut app, _, base) = confined("recent-legacy-two-roots");
    let held = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, held.clone());
    std::fs::create_dir_all(base.join("outside/x")).unwrap();
    let (inside, outside) = (s(base.join("in/a.svg")), s(base.join("outside/a.svg")));
    std::fs::copy(&inside, &outside).unwrap();
    let alias = s(base.join("outside").join("x").join("..").join("a.svg"));
    app.ui.recent_files = vec![alias];

    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::io::note_recent(&mut app, &inside));
    let others = AutomationRoots::new(&[&base.join("outside")], &[]).unwrap();
    vectorcraft_engine::file_access::confine(others.as_ref(), || crate::io::note_recent(&mut app, &outside));
    let jobs = std::mem::take(&mut *held.0.lock().unwrap());
    assert_eq!(jobs.len(), 2, "each open looks the entry up under its own roots");
    jobs.into_iter().for_each(|job| job());
    crate::background::poll(&mut app);
    assert_eq!(app.ui.recent_files, [outside, inside]);
    assert!(app.ui.recent_pending.is_empty(), "{:?}", app.ui.recent_pending);
    let _ = std::fs::remove_dir_all(base);
}

/// A lookup started before Clear Recent Files does not remove an entry noted after it: a lookup of
/// its own checks that entry.
#[test]
fn note_recent_after_a_clear_is_not_undone_by_a_lookup_from_before_it() {
    let (mut app, _, base) = confined("recent-legacy-clear");
    let held = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, held.clone());
    std::fs::create_dir_all(base.join("outside/x")).unwrap();
    let outside = s(base.join("outside/b.svg"));
    let alias = s(base.join("outside").join("x").join("..").join("b.svg"));
    app.ui.recent_files = vec![alias.clone()];
    crate::io::note_recent(&mut app, &outside);
    app.run("file.clearRecent", json!({})).unwrap();

    // Noted where it may not be read, the entry has no resolved path.
    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::io::note_recent(&mut app, &alias));
    crate::io::note_recent(&mut app, &outside);
    let mut jobs = std::mem::take(&mut *held.0.lock().unwrap());
    assert_eq!(jobs.len(), 2, "the entry noted after the clear has a lookup of its own");
    jobs.remove(0)();
    crate::background::poll(&mut app);
    assert_eq!(app.ui.recent_files, [outside.clone(), alias], "the lookup from before the clear changes nothing");
    jobs.into_iter().for_each(|job| job());
    crate::background::poll(&mut app);
    assert_eq!(app.ui.recent_files, [outside]);
    let _ = std::fs::remove_dir_all(base);
}

/// An entry that had a resolved path and lost it when it was noted again where it may not be read is
/// looked up by a later open that may read it.
#[test]
fn note_recent_looks_up_an_entry_whose_resolved_path_a_refusal_dropped() {
    let (mut app, _, base) = confined("recent-legacy-refused");
    std::fs::create_dir_all(base.join("outside/x")).unwrap();
    let outside = s(base.join("outside/b.svg"));
    let alias = s(base.join("outside").join("x").join("..").join("b.svg"));
    crate::io::note_recent(&mut app, &alias);
    assert!(app.ui.recent_keys.contains_key(&alias), "{:?}", app.ui.recent_keys);
    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::io::note_recent(&mut app, &alias));
    assert!(app.ui.recent_keys.is_empty(), "{:?}", app.ui.recent_keys);

    crate::io::note_recent(&mut app, &outside);
    crate::background::wait_lookups(&mut app);
    assert_eq!(app.ui.recent_files, [outside]);
    let _ = std::fs::remove_dir_all(base);
}

/// Two overlapping opens by a confined client: the second one's file is checked by a new lookup
/// under the same read roots once the first lookup ends, and the other spelling of it is dropped.
#[test]
fn note_recent_checks_a_confined_clients_later_open_under_its_roots() {
    let (mut app, _, base) = confined("recent-legacy-confined");
    let held = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, held.clone());
    for d in ["in/x", "in/other"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let (inside, other) = (s(base.join("in/a.svg")), s(base.join("in/other/a.svg")));
    std::fs::copy(&inside, &other).unwrap();
    let alias = s(base.join("in").join("x").join("..").join("a.svg"));
    // Neither spelling is the resolved path, so only the resolved paths match.
    let opened = s(base.join("in").join("other").join("..").join("a.svg"));
    app.ui.recent_files = vec![alias];

    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        assert!(vectorcraft_engine::file_access::check_read(&inside).is_ok());
        crate::io::note_recent(&mut app, &other);
        crate::io::note_recent(&mut app, &opened);
    });
    let mut ran = 0;
    loop {
        let jobs = std::mem::take(&mut *held.0.lock().unwrap());
        if jobs.is_empty() {
            break;
        }
        ran += jobs.len();
        jobs.into_iter().for_each(|job| job());
        crate::background::poll(&mut app);
    }
    assert_eq!(ran, 2, "the first lookup, then one for the later open");
    assert_eq!(app.ui.recent_files, [opened, other]);
    let _ = std::fs::remove_dir_all(base);
}

/// An open by the person at the keyboard that ends before a confined client's lookup of the same
/// entry still has a new lookup check a match noted after it started.
#[test]
fn note_recent_checks_again_while_only_a_confined_lookup_runs() {
    let (mut app, _, base) = confined("recent-legacy-mixed");
    let held = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, held.clone());
    for d in ["outside/x", "outside/other"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let inside = s(base.join("in/a.svg"));
    let (target, other) = (s(base.join("outside/a.svg")), s(base.join("outside/other/a.svg")));
    std::fs::copy(&inside, &target).unwrap();
    std::fs::copy(&inside, &other).unwrap();
    let alias = s(base.join("in").join("..").join("outside").join("a.svg"));
    let opened = s(base.join("outside").join("x").join("..").join("a.svg"));
    app.ui.recent_files = vec![alias];

    let roots = app.automation_roots.clone();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::io::note_recent(&mut app, &inside));
    crate::io::note_recent(&mut app, &other);
    crate::io::note_recent(&mut app, &opened);
    let mut jobs = std::mem::take(&mut *held.0.lock().unwrap());
    assert_eq!(jobs.len(), 2, "a confined lookup and one without roots");
    // The lookup without roots ends first.
    jobs.remove(1)();
    crate::background::poll(&mut app);
    jobs.into_iter().for_each(|job| job());
    crate::background::poll(&mut app);
    let jobs = std::mem::take(&mut *held.0.lock().unwrap());
    assert_eq!(jobs.len(), 1, "a new lookup checks the later open");
    jobs.into_iter().for_each(|job| job());
    crate::background::poll(&mut app);
    assert_eq!(app.ui.recent_files, [opened, other, inside]);
    let _ = std::fs::remove_dir_all(base);
}

/// `ui.inspect` leaves out the paths outside the read root that the person's work put in it: files
/// still opening, recent files, a library panel's file and folder preferences, saved and in the
/// Preferences dialog.
#[test]
fn ui_inspect_leaves_out_paths_outside_the_read_root() {
    let (mut app, tx, base) = confined("inspect");
    std::fs::copy(base.join("in/a.svg"), base.join("in/c.svg")).unwrap();
    let (a, b, c) = (s(base.join("in/a.svg")), s(base.join("outside/b.svg")), s(base.join("in/c.svg")));
    let svg = std::fs::read(&a).unwrap();
    for path in [&a, &b, &c] {
        assert_eq!(crate::opening::start(&mut app, path, svg.clone())["background"], true, "{path} opens off the UI thread");
    }
    app.ui.recent_files = vec![a.clone(), b.clone(), c.clone()];
    // Include a pair with both paths inside the root and a pair for each way one path can be outside.
    app.ui.recent_keys = [(a.clone(), a.clone()), (c.clone(), b.clone()), (b.clone(), a.clone())].into();
    let panel = |id: &str, path: &str| -> crate::panels::library_panel::LibraryPanel {
        serde_json::from_value(json!({"kind": "swatches", "id": id, "path": path})).unwrap()
    };
    let theirs = format!("loaded/{b}");
    app.ui.library_panels = vec![panel("mine", &a), panel(&theirs, &b)];
    app.ui.open_panel = Some(format!("library:swatches:{theirs}"));
    let (inside, outside) = (s(base.join("in")), s(base.join("outside")));
    app.ui.engine_prefs = json!({
        "fontsFolder": inside, "templatesFolder": outside, "recoveryFolder": outside, "scratchPrimary": "Startup",
        "scratchSecondary": "../private", "pluginsFolder": "",
        // The record of who chose a folder, which the no-path check at the end covers.
        "fontsFolderConfined": {"folder": outside, "real": outside},
    });
    crate::prefs_dialog::open(&mut app, None);
    // The person types the folders: their request is not confined.
    let (fill, _) = ControlRequest::new(
        "ui.dialog.set",
        json!({"fields": [{"field": "fontsFolder", "value": inside}, {"field": "templatesFolder", "value": outside}]}),
    );
    let Reply::Done(filled) = crate::control::handle(&mut app, &crate::testing::ui_context(), &fill) else { panic!("deferred") };
    assert_eq!(filled["ok"], true, "{filled}");

    // The person sees every path.
    let ctx = crate::testing::ui_context();
    let person = crate::control::inspect(&app, &ctx);
    assert_eq!(person["opening"], json!([a, b, c]));
    assert_eq!(person["ui"]["recent_files"], json!([a, b, c]));
    assert_eq!(person["ui"]["library_panels"][1]["path"], b);
    assert_eq!(person["ui"]["engine_prefs"]["templatesFolder"], outside);

    // The client sees the ones inside the read root, in the same order.
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    let ui = &r["result"]["ui"];
    assert_eq!(r["result"]["opening"], json!([a, c]), "{r}");
    assert_eq!(ui["recent_files"], json!([a, c]));
    assert_eq!(ui["recent_keys"], serde_json::Value::Object([(a.clone(), json!(a))].into_iter().collect()), "{r}");
    assert_eq!(crate::control::inspect(&app, &ctx)["ui"]["recent_keys"].as_object().map(|k| k.len()), Some(3), "the person sees all pairs");
    assert_eq!(ui["library_panels"][0]["path"], a);
    assert_eq!((ui["library_panels"][1]["id"].as_str(), ui["library_panels"][1].get("path")), (Some("loaded/b.svg"), None), "the panel stays");
    assert_eq!(ui["open_panel"], "library:swatches:loaded/b.svg");
    let prefs = ui["engine_prefs"].as_object().unwrap();
    assert_eq!(
        (prefs["fontsFolder"].as_str(), prefs["scratchPrimary"].as_str(), prefs["pluginsFolder"].as_str()),
        (Some(inside.as_str()), Some("Startup"), Some(""))
    );
    assert!(["templatesFolder", "recoveryFolder", "scratchSecondary"].iter().all(|k| !prefs.contains_key(*k)), "{prefs:?}");
    let fields = ui["dialog"]["fields"].as_object().unwrap();
    assert_eq!((fields["fontsFolder"].as_str(), fields.get("templatesFolder")), (Some(inside.as_str()), None), "the Preferences dialog's copy too");
    let hidden = json!(outside).to_string();
    assert!(!r.to_string().contains(hidden.trim_matches('"')), "no path outside the root: {r}");
    let r = request(&mut app, &tx, "ui.docking", json!({}));
    assert_eq!(r["result"]["flyout"], "library:swatches:loaded/b.svg", "{r}");
    assert_eq!(crate::panel_docking::inspect(&app, &ctx)["flyout"], json!(format!("library:swatches:{theirs}")), "the person's");
    assert_eq!(app.ui.recent_files, [a.clone(), b.clone(), c.clone()], "the UI state is not changed");
    assert_eq!(app.opening.pending.len(), 3, "and no open is canceled");

    // A write root alone lets the client read none of them.
    let write_only = AutomationRoots::new(&[], &[&base.join("out")]).unwrap();
    let listed = vectorcraft_engine::file_access::confine(write_only.as_ref(), || crate::control::inspect(&app, &ctx));
    assert_eq!((&listed["opening"], &listed["ui"]["recent_files"]), (&json!([]), &json!([])), "{listed}");
    let _ = std::fs::remove_dir_all(base);
}

/// `ui.inspect` leaves out of a recorded action's steps a path outside the read root under any path
/// param (`diffPath`, `file`, a name ending in `Files`), and an absolute path or a `file:` URL outside
/// it (the scheme in any case) under any other param or in any list. A `file:` URL inside it stays.
#[test]
fn ui_inspect_leaves_out_recorded_paths_under_any_key() {
    let (mut app, tx, base) = confined("inspect-action-keys");
    let (a, b) = (s(base.join("in/a.svg")), s(base.join("outside/b.svg")));
    let to_url = |p: &str| if p.starts_with('/') { format!("file://{p}") } else { format!("file:///{}", p.replace('\\', "/")) };
    let (url, url_in) = (to_url(&b), to_url(&a));
    app.ui.actions = action_list(json!([{
        "name": "set",
        "actions": [{"name": "files", "steps": [
            ["document.compare", {"diffPath": b, "target": a}],
            ["file.open", {"file": b}],
            ["type.fonts", {"fontFiles": [a, b, url_in]}],
            ["x.y", {"target": b, "url": url, "upper": url.replacen("file:", "FILE:", 1), "other": "keep"}],
            ["x.z", {"list": [b, "keep"]}],
            ["x.w", {"share": "file://other-host/share/b.svg", "other": "keep"}],
            ["x.v", {"file": url_in}],
        ]}],
    }]));
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    let steps = &r["result"]["ui"]["action_sets"][0]["actions"][0]["steps"];
    let want = json!([
        ["document.compare", {"target": a}],
        ["file.open", {}],
        ["type.fonts", {"fontFiles": [a, url_in]}],
        ["x.y", {"other": "keep"}],
        ["x.z", {"list": ["keep"]}],
        ["x.w", {"other": "keep"}],
        ["x.v", {"file": url_in}],
    ]);
    assert_eq!(steps, &want, "{r}");
    let outside = json!(s(base.join("outside"))).to_string();
    assert!(!r.to_string().contains(outside.trim_matches('"')), "no path outside the root: {r}");
    let _ = std::fs::remove_dir_all(base);
}

/// `ui.inspect` hides a library loaded from outside the read root in the steps of a recorded action
/// (its `library` and `panel` params) and in the action's name, also when nothing else names it.
#[test]
fn ui_inspect_hides_a_hidden_library_in_recorded_steps() {
    let (mut app, tx, base) = confined("inspect-action-steps");
    let theirs = format!("loaded/{}", s(base.join("outside/b.svg")));
    app.ui.actions = action_list(json!([{
        "name": "set",
        "actions": [{"name": theirs, "steps": [
            ["swatch.library.add", {"library": theirs}],
            ["window.panel", {"panel": format!("library:swatches:{theirs}")}],
        ]}],
    }]));
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    let action = &r["result"]["ui"]["action_sets"][0]["actions"][0];
    assert_eq!(action["name"], "loaded/b.svg", "{r}");
    assert_eq!(
        action["steps"],
        json!([["swatch.library.add", {"library": "loaded/b.svg"}], ["window.panel", {"panel": "library:swatches:loaded/b.svg"}]]),
        "{r}"
    );
    let _ = std::fs::remove_dir_all(base);
}

/// `ui.inspect` leaves out of a recorded action's steps the file paths (`path`, `folder`, a name ending
/// in `Folder`, `paths`) outside the read root, also in a batch step's commands, and keeps the ones
/// inside it.
#[test]
fn ui_inspect_leaves_out_recorded_paths_outside_the_read_root() {
    let (mut app, tx, base) = confined("inspect-action-paths");
    let (a, b) = (s(base.join("in/a.svg")), s(base.join("outside/b.svg")));
    app.ui.actions = action_list(json!([{
        "name": "set",
        "actions": [{"name": "files", "steps": [
            ["file.open", {"path": a}],
            ["file.open", {"path": b}],
            ["file.place", {"paths": [a, b]}],
            ["batch.run", {"folder": s(base.join("outside"))}],
            ["action.batch", {"destinationFolder": s(base.join("outside")), "errorLogPath": s(base.join("outside/errors.txt"))}],
            ["command.batch", {"commands": [{"command": "file.open", "params": {"path": b}}]}],
        ]}],
    }]));
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    let steps = &r["result"]["ui"]["action_sets"][0]["actions"][0]["steps"];
    let want = json!([
        ["file.open", {"path": a}],
        ["file.open", {}],
        ["file.place", {"paths": [a]}],
        ["batch.run", {}],
        ["action.batch", {}],
        ["command.batch", {"commands": [{"command": "file.open", "params": {}}]}],
    ]);
    assert_eq!(steps, &want, "{r}");
    assert_eq!(app.ui.actions.actions()[0].steps.len(), 6, "the UI state is not changed");
    let _ = std::fs::remove_dir_all(base);
}

/// An error from a panic hides a hidden library's path, also when the request stopped referring to
/// the library before it panicked.
#[test]
fn a_panic_reply_hides_a_library_hidden_before_the_request() {
    let (mut app, tx, base) = confined("panic-hidden");
    let path = s(base.join("outside/b.svg"));
    app.ui.color_guide_limit = format!("loaded/{path}");
    app.ui.status = format!("Loaded {path}");
    let r = request(&mut app, &tx, "test.panic", json!({"forget": true}));
    assert_eq!(r["error"], "internal error: failed on Loaded b.svg (please report this bug)", "{r}");
    let _ = std::fs::remove_dir_all(base);
}

/// An error shows a path outside the read root that the request sent by its file name, whether or not
/// a hidden library was loaded from that path, so that it reads the same either way. A path the
/// request sends does not show the app's own text that holds it, in an error or a result, and a result
/// shows that path by its file name as an error does.
#[test]
fn an_error_hides_a_sent_path_whether_or_not_a_library_was_loaded_from_it() {
    let (mut app, tx, base) = confined("client-echo");
    let path = s(base.join("outside/b.svg"));
    // Another hidden library with the same file name comes first, so this one shows as `b.svg (2)`.
    let first = format!("loaded/{}", s(base.join("outside/a/b.svg")));
    let panel: crate::panels::library_panel::LibraryPanel = serde_json::from_value(json!({"kind": "swatches", "id": first})).unwrap();
    app.ui.library_panels = vec![panel];
    app.ui.color_guide_limit = format!("loaded/{path}");
    app.ui.status = format!("Loaded {path}");
    let unloaded = [(s(base.join("outside/y/b.svg")), "b.svg"), (s(base.join("outside/c.svg")), "c.svg")];
    for (sent, name) in [(path.clone(), "b.svg")].into_iter().chain(unloaded) {
        let r = request(&mut app, &tx, "app.open", json!({"path": sent}));
        assert!(r["error"].as_str().is_some_and(|e| e.ends_with(&format!(": {name}"))), "{r}");
    }
    let r = request(&mut app, &tx, "test.status", json!({"guess": path}));
    assert_eq!(r["result"], "Loaded b.svg", "{r}");
    let r = request(&mut app, &tx, "test.panic", json!({"guess": path}));
    assert_eq!(r["error"], "internal error: failed on Loaded b.svg (please report this bug)", "{r}");
    let _ = std::fs::remove_dir_all(base);
}

/// A screenshot's error, sent after its request was handled, hides a hidden library's path and the path outside the
/// read root that the request sent, as the capture's writer hides it.
#[test]
fn a_screenshot_reply_hides_paths_like_any_reply() {
    let (mut app, _tx, base) = confined("deferred-reply");
    let path = s(base.join("outside/b.svg"));
    app.ui.color_guide_limit = format!("loaded/{path}");
    let sent = s(base.join("outside/shot.png"));
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap();
    let sent_path = json!({"path": sent});
    // The app holds its roots for the whole process, so its hiding is read with them in force.
    let (library, failed) = vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        let hiding = crate::control::deferred_hiding(&app);
        (hiding.hide_error(&format!("from {path}"), &sent_path), hiding.hide_error(&format!("could not write {sent}"), &sent_path))
    });
    assert_eq!(library, "from b.svg");
    assert_eq!(failed, "could not write shot.png");
    let _ = std::fs::remove_dir_all(base);
}

/// A reply whose only trace of a hidden library's path is a `file:` URL with every separator escaped
/// shows the file name alone.
#[test]
fn a_reply_hides_a_path_with_escaped_separators() {
    let (mut app, tx, base) = confined("escaped-separators");
    let path = s(base.join("outside/b.svg"));
    app.ui.color_guide_limit = format!("loaded/{path}");
    app.ui.status = format!("from file:{}", path.replace('/', "%2F").replace('\\', "%5C"));
    let r = request(&mut app, &tx, "test.status", json!({}));
    assert_eq!(r["result"], "from b.svg", "{r}");
    let _ = std::fs::remove_dir_all(base);
}

/// `ui.inspect` leaves out of a recorded action's steps a path that starts with `./` or `../`, `~` and
/// a path under `~` outside the read root under any param, as a key too, and in any list. A URL and
/// other text with a separator stay.
#[test]
fn ui_inspect_leaves_out_relative_paths_in_recorded_steps() {
    let (mut app, tx, base) = confined("inspect-relative");
    app.ui.actions = action_list(json!([{
        "name": "set",
        "actions": [{"name": "files", "steps": [
            ["x.y", {"target": "~/b.svg", "rel": "../outside/b.svg", "home": "~", "text": "a/b", "url": "https://example.com/a"}],
            ["x.z", {"list": [".\\b.svg", "a/b"], "../k": 1}],
        ]}],
    }]));
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    let steps = &r["result"]["ui"]["action_sets"][0]["actions"][0]["steps"];
    let want = json!([["x.y", {"text": "a/b", "url": "https://example.com/a"}], ["x.z", {"list": ["a/b"]}]]);
    assert_eq!(steps, &want, "{r}");
    let _ = std::fs::remove_dir_all(base);
}

/// `ui.inspect` leaves out of a recorded `prefs.set` step the value of a folder preference outside the
/// read root, given as `{key, value}` or in `values`, also in a batch step's commands at any depth: a
/// bare name or a subfolder (in the working folder, outside the root), a path with spaces around it and
/// a `file:` URL. A folder inside the root, an empty value, a scratch disk choice, other preferences and
/// another command's params stay, and the UI state is not changed.
#[test]
fn ui_inspect_leaves_out_folder_preferences_in_recorded_prefs_steps() {
    let (mut app, tx, base) = confined("inspect-prefs-steps");
    let (inside, outside) = (s(base.join("in")), s(base.join("outside")));
    let url = if outside.starts_with('/') { format!("file://{outside}") } else { format!("file:///{}", outside.replace('\\', "/")) };
    let folders = ["fontsFolder", "pluginsFolder", "scratchPrimary", "scratchSecondary", "recoveryFolder", "templatesFolder"];
    let mut steps: Vec<Value> = folders.iter().map(|k| json!(["prefs.set", {"key": k, "value": "scratch"}])).collect();
    steps.push(json!(["prefs.set", {"values": folders.iter().map(|k| (k.to_string(), json!("tmp/scratch"))).collect::<serde_json::Map<_, _>>()}]));
    steps.push(json!(["prefs.set", {"values": {
        "scratchPrimary": format!(" {outside} "), "fontsFolder": url, "pluginsFolder": format!(" {url}"), "recoveryFolder": "Startup",
        "templatesFolder": inside, "scratchSecondary": " None ", "uiAccent": "green",
    }}]));
    steps.push(json!(["prefs.set", {"key": "scratchPrimary", "value": "Startup"}]));
    steps.push(json!(["prefs.set", {"key": "recoveryFolder", "value": ""}]));
    steps.push(json!(["prefs.set", {"key": "fontsFolder", "value": inside}]));
    let batch = |commands: Value| json!({"commands": commands});
    let inner = batch(json!([{"command": "prefs.set", "params": {"values": {"scratchSecondary": "tmp/scratch", "uiAccent": "red"}}}]));
    steps.push(json!([
        "command.batch",
        batch(json!([
            {"command": "prefs.set", "params": {"key": "scratchPrimary", "value": "scratch"}},
            {"command": "command.batch", "params": inner},
        ]))
    ]));
    steps.push(json!(["x.y", {"key": "scratchPrimary", "value": "scratch"}]));
    app.ui.actions = action_list(json!([{"name": "set", "actions": [{"name": "prefs", "steps": steps}]}]));
    let r = request(&mut app, &tx, "ui.inspect", json!({}));
    let shown = &r["result"]["ui"]["action_sets"][0]["actions"][0]["steps"];
    let mut want: Vec<Value> = folders.iter().map(|k| json!(["prefs.set", {"key": k}])).collect();
    want.push(json!(["prefs.set", {"values": {}}]));
    want.push(json!(["prefs.set", {"values": {"templatesFolder": inside, "scratchSecondary": " None ", "uiAccent": "green"}}]));
    want.push(json!(["prefs.set", {"key": "scratchPrimary", "value": "Startup"}]));
    want.push(json!(["prefs.set", {"key": "recoveryFolder", "value": ""}]));
    want.push(json!(["prefs.set", {"key": "fontsFolder", "value": inside}]));
    let inner = batch(json!([{"command": "prefs.set", "params": {"values": {"uiAccent": "red"}}}]));
    want.push(json!([
        "command.batch",
        batch(json!([
            {"command": "prefs.set", "params": {"key": "scratchPrimary"}},
            {"command": "command.batch", "params": inner},
        ]))
    ]));
    want.push(json!(["x.y", {"key": "scratchPrimary", "value": "scratch"}]));
    assert_eq!(shown, &json!(want), "{r}");
    assert!(!r.to_string().contains("tmp/scratch") && !r.to_string().contains(&outside.replace('\\', "\\\\")), "{r}");
    assert_eq!(app.ui.actions.actions()[0].steps[0].params, json!({"key": "fontsFolder", "value": "scratch"}), "the UI state is not changed");
    let _ = std::fs::remove_dir_all(base);
}

/// A plug-in's permissions are approved only by a person who asked for the install. A control
/// request (or MCP, which comes through it) can't pass `grant`, can't answer the approval dialog or
/// set what it installs, and the question it asked keeps OK disabled for the person too: they start
/// Install Plug-in… themselves, which asks again, and its OK installs.
#[test]
fn automation_cannot_approve_a_plugin_install() {
    use super::plugins::{approve, at, ok_enabled, waiting, window};
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Default::default()).with_control(rx);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut h = window(app);
    let id = "test.ui.approval.automation";
    let (bytes, data) = approval_module(id);
    let refused = |r: &Value| assert_eq!(r["ok"], false, "{r}");

    let r = request_drawn(&mut h, &tx, "engine.execute", json!({"command": "plugin.install", "params": {"dataBase64": data, "grant": ["doc.read"]}}));
    assert!(r["error"].as_str().is_some_and(|e| e.contains("--allow-plugin-grants")), "{r}");
    assert!(open_dialogs(h.state()).is_empty());

    let r = request_drawn(&mut h, &tx, "engine.execute", json!({"command": "ui.installPlugin", "params": {"dataBase64": data}}));
    assert_eq!(r["result"]["pending"], crate::dialogs::plugin::INSTALL_KIND, "{r}");
    assert_eq!(r["result"]["approval"], crate::dialogs::plugin::PERSON_MUST_START_INSTALL, "{r}");
    refused(&request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({})));
    assert!(waiting(h.state(), id), "the refused answer leaves it open");

    // What the question installs isn't among its fields, and no field can be set: alone, or as MCP's
    // `answer_dialog` sends it, `ui.dialog.set {fields}` then `ui.dialog.confirm`.
    refused(&request_drawn(&mut h, &tx, "ui.dialog.set", json!({"field": "__params", "value": {"dataBase64": "AAAA"}})));
    refused(&request_drawn(&mut h, &tx, "ui.dialog.set", json!({"fields": [{"field": "__params", "value": {"dataBase64": "AAAA"}}]})));
    refused(&request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({})));
    assert!(waiting(h.state(), id));
    // Shown for long enough for a person's OK, it still refuses automation, and the person too.
    let time = h.input_mut().time.unwrap_or(0.0);
    at(&mut h, time + 1.0);
    at(&mut h, time + 2.0);
    refused(&request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({})));
    assert!(!ok_enabled(&h), "a person's OK on automation's question");
    assert!(waiting(h.state(), id));
    // Automation may still close its question.
    assert_eq!(request_drawn(&mut h, &tx, "ui.dialog.cancel", json!({}))["ok"], true);
    assert!(open_dialogs(h.state()).is_empty() && h.state().pending_plugin_install.is_none());

    // The person starts Install Plug-in… with the file: a new question, which a person's OK approves
    // once it was shown for the delay, and which automation still can't.
    let r = h.state_mut().run("ui.installPlugin", json!({"dataBase64": data})).unwrap();
    assert_eq!(r, json!({"pending": crate::dialogs::plugin::INSTALL_KIND}), "the person's question");
    refused(&request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({})));
    assert!(waiting(h.state(), id));
    approve(&mut h);
    assert_eq!(vectorcraft_plugins::registry::granted(id).map(|g| g.hash), Some(vectorcraft_plugins::permissions::sha256_hex(&bytes)));
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Runs what the saves and the dialogs still have to do, as the next frames would.
fn later_frames(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    for _ in 0..3 {
        crate::io::save::wait_for_checks(app);
        crate::background::wait_all(app);
        crate::dialogs::host::pump(app, &ctx);
    }
}

/// A new document that the person saved at `path` and has changed since.
fn changed_document(app: &mut VectorcraftApp, path: &Path) {
    let rect = json!({"x": 10, "y": 10, "width": 20, "height": 20});
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    app.run("shape.rectangle", rect.clone()).unwrap();
    let mut save = json!({"path": s(path.to_path_buf())});
    if path.extension().is_some_and(|ext| ext == "svg") {
        // With an option given, the save doesn't ask for them.
        save["svg"] = json!({"preserveEditing": true});
    }
    app.run("file.saveAs", save).unwrap();
    later_frames(app);
    app.run("shape.rectangle", rect).unwrap();
}

/// The person's OK of the top dialog with `fields` set.
fn person_confirms(app: &mut VectorcraftApp, fields: &[(&str, Value)]) {
    let top = open_dialogs(app).pop().expect("an open dialog").id;
    answer_dialog(app, top, fields, true);
    later_frames(app);
}

/// Closes the messages that tell why a save was refused, if any.
fn close_messages(app: &mut VectorcraftApp) {
    while let Some(message) = open_dialogs(app).pop() {
        answer_dialog(app, message.id, &[], true);
        later_frames(app);
    }
}

/// What a waiting command may reach once it goes on: whether it is confined to automation roots, and whether it runs as
/// automation.
type Access = std::sync::Arc<std::sync::Mutex<Vec<(bool, bool)>>>;

/// A continuation that records its access in `seen`.
fn record(seen: &Access) -> impl FnOnce(&mut VectorcraftApp) -> Result<Value, String> + Send + use<> {
    let seen = seen.clone();
    move |app| {
        seen.lock().unwrap().push((vectorcraft_engine::file_access::current().is_some(), app.automation_asked()));
        Ok(Value::Null)
    }
}

/// Package's OK, given by a request, writes no package outside the write root. The person's OK of the same dialog does so
/// only once the person has put another folder in place of the one the request gave.
#[test]
fn a_package_a_request_fills_stays_inside_the_write_root_until_the_person_gives_the_folder() {
    for by_person in [false, true] {
        let (mut app, tx, base) = confined("confirm-package");
        changed_document(&mut app, &base.join("out/doc.vectorcraft"));
        app.run("file.save", json!({})).unwrap();
        later_frames(&mut app);
        app.run("ui.packageDialog", json!({})).unwrap();
        let fields = json!([{"field": "folder", "value": s(base.join("outside"))}, {"field": "name", "value": "pack"}]);
        let r = request(&mut app, &tx, "ui.dialog.set", json!({"fields": fields, "action": "confirm"}));
        assert!(!base.join("outside/pack").exists(), "no package outside the write root: {r}");
        assert!(r.to_string().contains("outside the write root"), "{r}");
        assert_eq!(open_dialogs(&app).len(), 1, "Package stays open with the reason");

        let own = base.join("outside/own");
        std::fs::create_dir_all(&own).unwrap();
        let folder = [("folder", json!(s(own.clone())))];
        person_confirms(&mut app, if by_person { &folder[..] } else { &[] });
        assert!(!base.join("outside/pack").exists(), "the request's folder stays unwritten, by the person: {by_person}");
        assert_eq!(own.join("pack/doc.vectorcraft").is_file(), by_person, "the person's folder is not confined");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// Batch's OK, given by a request, saves nothing outside the write root. The person's OK of the same dialog does so only
/// once the person has put other folders in place of those the request gave.
#[test]
fn a_batch_a_request_fills_stays_inside_the_write_root_until_the_person_gives_the_folders() {
    for by_person in [false, true] {
        let (mut app, tx, base) = confined("confirm-batch");
        let step = json!(["shape.rectangle", {"x": 1, "y": 1, "width": 5, "height": 5}]);
        app.ui.actions = action_list(json!([{"name": "Set", "actions": [{"name": "Draw", "steps": [step]}]}]));
        crate::dialogs::action_batch::open(&mut app, 0, 0).unwrap();
        let fields = json!([
            {"field": "folder", "value": s(base.join("in"))},
            {"field": "destination", "value": "folder"},
            {"field": "destinationFolder", "value": s(base.join("outside/batch"))},
        ]);
        let r = request(&mut app, &tx, "ui.dialog.set", json!({"fields": fields, "action": "confirm"}));
        assert!(!base.join("outside/batch").exists(), "nothing saved outside the write root: {r}");
        assert!(r.to_string().contains("outside the write root"), "{r}");

        std::fs::create_dir_all(base.join("person")).unwrap();
        std::fs::copy(base.join("in/a.svg"), base.join("person/a.svg")).unwrap();
        let folders = [("folder", json!(s(base.join("person")))), ("destinationFolder", json!(s(base.join("outside/own"))))];
        person_confirms(&mut app, if by_person { &folders[..] } else { &[] });
        assert!(!base.join("outside/batch").exists(), "the request's folder stays unwritten, by the person: {by_person}");
        assert_eq!(base.join("outside/own").is_dir(), by_person, "the person's folder is not confined");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// A path from automation confines the answer to its dialog and follows the path into a new dialog.
#[test]
fn a_path_automation_gave_a_dialog_confines_the_persons_answer_until_it_is_replaced() {
    use craft::ui::dialog::HeldOk;
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};

    let (mut app, tx, base) = confined("given-path");
    changed_document(&mut app, &base.join("out/doc.vectorcraft"));
    app.run("file.save", json!({})).unwrap();
    later_frames(&mut app);
    let confined_now = |app: &mut VectorcraftApp| {
        let mut seen = false;
        app.with_dialog_origin(|_| seen = vectorcraft_engine::file_access::current().is_some());
        seen
    };
    let top = |app: &VectorcraftApp| open_dialogs(app).pop().expect("an open dialog").id;
    let person_types = |app: &mut VectorcraftApp, folder: &str| {
        let id = top(app);
        answer_dialog(app, id, &[("folder", json!(s(base.join(folder))))], false);
    };
    let request_sets = |app: &mut VectorcraftApp, field: &str, value: String| {
        let r = request(app, &tx, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(r["ok"], true, "{r}");
    };
    let r = request(&mut app, &tx, "engine.execute", json!({"command": "ui.packageDialog", "params": {}}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(!confined_now(&mut app), "the folder is the app's own");

    person_types(&mut app, "outside/person");
    request_sets(&mut app, "name", "pack".into());
    assert!(!confined_now(&mut app), "the request gave no path");

    request_sets(&mut app, "folder", s(base.join("outside")));
    assert!(confined_now(&mut app), "the dialog still holds the request's folder");
    assert!(confined_now(&mut app), "a later pump can still act on the request's folder");
    let (ctx, host) = (app.ui_ctx.clone().unwrap(), app.dialogs().unwrap());
    let package = top(&app);
    let other = HostedParamDialog::new(&ctx, "testOtherAnswer", DialogFields::new(), |_| ParamDialog::new("testOtherAnswer", "Other dialog", vec![]))
        .held_ok();
    let other = host.with(|h| h.open(other));
    assert_eq!(top(&app), other);
    host.with(|h| h.confirm_by_id(&ctx, other));
    assert_eq!(host.with(|h| h.held_state(other)), Some(HeldOk::Waiting));
    assert!(!confined_now(&mut app), "the other dialog's held OK uses the person's access");
    assert!(host.with(|h| h.cancel_by_id(&ctx, other)));
    assert!(!confined_now(&mut app), "the other dialog's closing answer uses the person's access");
    assert!(confined_now(&mut app), "the underlying dialog still holds the request's folder");

    host.with(|h| h.confirm_by_id(&ctx, package));
    assert_eq!(host.with(|h| h.held_state(package)), Some(HeldOk::Waiting));
    assert!(confined_now(&mut app), "the dialog's own held OK uses the roots");
    host.with(|h| h.get_mut_by_id::<HostedParamDialog>(package).unwrap().answer_ok(Err("Try again".into())));
    let mut save_confined = true;
    app.with_dialog_origin(|app| save_confined = app.answered_access().0.is_confined());
    assert!(!save_confined, "the answer to a save's own question is the person's");
    person_types(&mut app, "outside/person");
    assert!(!confined_now(&mut app), "the person's folder took its place");

    app.ui.answering_control = true;
    person_types(&mut app, "outside/typed");
    app.ui.answering_control = false;
    assert!(confined_now(&mut app), "injected input typed the folder");

    assert!(host.with(|h| h.cancel_by_id(&ctx, package)));
    let mut question = None;
    app.with_dialog_origin(|_| {
        assert!(vectorcraft_engine::file_access::current().is_some(), "the closed dialog's answer uses the roots");
        let mut fields = DialogFields::new();
        fields.set("folder", s(base.join("outside/typed")));
        let dialog = HostedParamDialog::new(&ctx, "testFollowUp", fields, |_| ParamDialog::new("testFollowUp", "Continue?", vec![]));
        question = Some(host.with(|h| h.open(dialog)));
    });
    let question = question.expect("the follow-up question opened");
    assert_eq!(top(&app), question);
    app.with_dialog_origin(|_| {
        assert!(vectorcraft_engine::file_access::current().is_some(), "the follow-up question keeps the roots");
        assert!(host.with(|h| h.confirm_by_id(&ctx, question)));
    });
    assert!(!confined_now(&mut app), "the previous pump finished the follow-up answer");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn preferences_confine_the_folders_a_request_supplied() {
    use crate::prefs_dialog;

    let (mut app, tx, base) = confined("preferences-folders");
    let before = app.session.prefs.to_json();
    let outside = s(base.join("outside"));
    let mine = base.join("outside/mine");
    std::fs::create_dir(&mine).unwrap();
    let mine = s(mine);
    let inside = s(base.join("in"));
    prefs_dialog::open(&mut app, Some("File Handling"));
    let set = |app: &mut VectorcraftApp, fields: Value| request(app, &tx, "ui.dialog.set", json!({"dialog": "preferences", "fields": fields}));
    let reply = set(
        &mut app,
        json!([
            {"field": "templatesFolder", "value": outside},
            {"field": "fontsFolder", "value": inside},
            {"field": "pluginsFolder", "value": inside},
        ]),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let error = prefs_dialog::confirm(&mut app).unwrap_err();
    assert!(error.contains("outside the write root"), "{error}");
    assert_eq!(app.session.prefs.to_json()["templatesFolder"], before["templatesFolder"]);
    assert_eq!(app.session.prefs.to_json()["fontsFolder"], before["fontsFolder"]);
    assert_eq!(app.session.prefs.to_json()["pluginsFolder"], before["pluginsFolder"]);
    assert_eq!(prefs_dialog::fields(&app).unwrap()["templatesFolder"], json!(outside));

    prefs_dialog::set_field(&mut app, "templatesFolder", json!(mine)).unwrap();
    prefs_dialog::confirm(&mut app).unwrap();
    let saved = app.session.prefs.to_json();
    assert_eq!(saved["templatesFolder"], json!(mine));
    for key in ["fontsFolderConfined", "pluginsFolderConfined"] {
        assert_eq!(saved[key]["folder"], json!(inside));
        assert_eq!(saved[key]["lifted"], Value::Null);
    }
    let _ = std::fs::remove_dir_all(base);
}

/// Save in the Save Changes question, given by a request, does not write a document outside the write root, which stays
/// open with its changes. The person's Save writes and closes it.
#[test]
fn save_changes_a_request_answers_stays_inside_the_write_root() {
    let (mut app, tx, base) = confined("confirm-save-changes");
    crate::io::save::use_inline_watch(&mut app);
    let path = base.join("outside/doc.vectorcraft");
    changed_document(&mut app, &path);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(app.run("file.close", json!({"index": 0})).unwrap()["pending"], crate::unsaved::KIND);
    let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "choice", "value": "save", "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    later_frames(&mut app);
    assert!(std::fs::read(&path).unwrap() == before, "the file outside the write root is not written");
    assert_eq!(app.session.active().map(|d| d.is_dirty()), Some(true), "the document stays open with its changes");
    close_messages(&mut app);

    app.run("file.close", json!({"index": 0})).unwrap();
    person_confirms(&mut app, &[("choice", json!("save"))]);
    assert!(app.session.documents().is_empty(), "the person's Save closes the document");
    assert!(std::fs::read(&path).unwrap() != before, "and writes its file");
    let _ = std::fs::remove_dir_all(base);
}

/// A request's Save with Apply to All also holds the documents that Close All goes on to in a later frame: the first
/// save waits on a question the person answers, and the second document is outside the write root.
#[test]
fn save_changes_for_all_keeps_the_later_documents_inside_the_write_root() {
    let (mut app, tx, base) = confined("confirm-save-all");
    crate::io::save::use_inline_watch(&mut app);
    let (first, second) = (base.join("out/a.vectorcraft"), base.join("outside/b.vectorcraft"));
    changed_document(&mut app, &first);
    changed_document(&mut app, &second);
    let before = std::fs::read(&second).unwrap();
    std::fs::write(&first, "changed by another app").unwrap();
    assert_eq!(app.run("file.closeAll", json!({})).unwrap()["pending"], crate::unsaved::KIND);
    let fields = json!([{"field": "choice", "value": "save"}, {"field": "applyToAll", "value": true}]);
    let r = request(&mut app, &tx, "ui.dialog.set", json!({"fields": fields, "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(open_dialogs(&app).len(), 1, "the first save asks about the file that changed on disk");

    person_confirms(&mut app, &[("choice", json!("proceed"))]);
    assert!(std::fs::read(&first).unwrap() != b"changed by another app", "the first document is saved");
    assert!(std::fs::read(&second).unwrap() == before, "the file outside the write root is not written");
    assert_eq!(app.session.documents().len(), 1, "the second document stays open");
    let _ = std::fs::remove_dir_all(base);
}

/// The save that a request's answer to Save Changes starts can fail after the request had its reply, once the person lets
/// it replace a changed file: a message tells the person why, and the document stays open.
#[test]
fn a_save_that_fails_after_a_request_answered_save_changes_is_told_to_the_person() {
    let (mut app, tx, base) = confined("confirm-save-fails");
    crate::io::save::use_inline_watch(&mut app);
    let path = base.join("out/a.vectorcraft");
    changed_document(&mut app, &path);
    std::fs::write(&path, "changed by another app").unwrap();
    assert_eq!(app.run("file.close", json!({"index": 0})).unwrap()["pending"], crate::unsaved::KIND);
    let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "choice", "value": "save", "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    app.services.write = Some(Box::new(|_, _| Err("disk full".into())));
    app.services.write_shared = Some(std::sync::Arc::new(|_, _| Err("disk full".into())));
    person_confirms(&mut app, &[("choice", json!("proceed"))]);
    let message = crate::dialogs::confirm::open_message(&app).map(|(message, _)| message);
    let kept = std::fs::read(&path).unwrap() == b"changed by another app";
    let _ = std::fs::remove_dir_all(base);
    assert_eq!(message.as_deref(), Some("Can't save “a.vectorcraft”."), "{}", app.ui.status);
    assert!(kept && app.session.active().is_some_and(|d| d.is_dirty()), "the document stays open with its changes");
}

/// The person's Save with Apply to All goes on inside the write root once a request answers what the first save asks: the
/// second document, outside the write root, is not written. When the person answers that question too, it is.
#[test]
fn a_request_that_answers_a_save_holds_the_documents_the_close_goes_on_to() {
    for by_person in [false, true] {
        let (mut app, tx, base) = confined("confirm-save-all-question");
        crate::io::save::use_inline_watch(&mut app);
        let (first, second) = (base.join("out/a.vectorcraft"), base.join("outside/b.vectorcraft"));
        changed_document(&mut app, &first);
        changed_document(&mut app, &second);
        let before = std::fs::read(&second).unwrap();
        std::fs::write(&first, "changed by another app").unwrap();
        assert_eq!(app.run("file.closeAll", json!({})).unwrap()["pending"], crate::unsaved::KIND);
        person_confirms(&mut app, &[("choice", json!("save")), ("applyToAll", json!(true))]);
        assert_eq!(open_dialogs(&app).len(), 1, "the first save asks about the file that changed on disk");

        if by_person {
            person_confirms(&mut app, &[("choice", json!("proceed"))]);
        } else {
            let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "choice", "value": "proceed", "action": "confirm"}));
            assert_eq!(r["ok"], true, "{r}");
            later_frames(&mut app);
        }
        assert!(std::fs::read(&first).unwrap() != b"changed by another app", "the first document is saved");
        assert_eq!(std::fs::read(&second).unwrap() != before, by_person, "only the person's answer saves the second document");
        assert_eq!(app.session.documents().len(), usize::from(!by_person), "a document that was not saved stays open");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// While a close waits for a save that asks about its file, a `document.save` of that document by a request holds the
/// documents after it to the write root; the person's does not.
#[test]
fn an_engine_save_by_a_request_holds_the_documents_the_close_goes_on_to() {
    for by_person in [false, true] {
        let (mut app, tx, base) = confined("engine-save-in-close");
        crate::io::save::use_inline_watch(&mut app);
        let (first, second) = (base.join("out/a.vectorcraft"), base.join("outside/b.vectorcraft"));
        changed_document(&mut app, &first);
        changed_document(&mut app, &second);
        let (saved, before) = (std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap());
        std::fs::write(&first, "changed by another app").unwrap();
        app.run("file.closeAll", json!({})).unwrap();
        person_confirms(&mut app, &[("choice", json!("save")), ("applyToAll", json!(true))]);
        let question = open_dialogs(&app).pop().expect("the first save asks about the file that changed on disk").id;

        // The other app puts the saved version back, which the engine's save replaces.
        std::fs::write(&first, saved).unwrap();
        app.session.set_active(0);
        if by_person {
            app.run("document.save", json!({})).unwrap();
        } else {
            let r = request(&mut app, &tx, "engine.execute", json!({"command": "document.save", "params": {}}));
            assert_eq!(r["ok"], true, "{r}");
        }
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, question));
        later_frames(&mut app);
        assert_eq!(std::fs::read(&second).unwrap() != before, by_person, "only the person's save lets the close write the second document");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// The question about a file that changed on disk, asked by the person's own save, writes nothing outside the write root
/// when a request answers Replace. The person's Replace writes the file.
#[test]
fn a_changed_file_a_request_replaces_stays_inside_the_write_root() {
    let (mut app, tx, base) = confined("confirm-changed-file");
    crate::io::save::use_inline_watch(&mut app);
    let path = base.join("outside/doc.vectorcraft");
    changed_document(&mut app, &path);
    let other = "changed by another app";
    std::fs::write(&path, other).unwrap();
    app.run("file.save", json!({})).unwrap();
    later_frames(&mut app);
    assert_eq!(open_dialogs(&app).len(), 1, "the save asks first");
    let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "choice", "value": "proceed", "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    later_frames(&mut app);
    assert!(std::fs::read(&path).unwrap() == other.as_bytes(), "the file outside the write root is not written");
    close_messages(&mut app);

    app.run("file.save", json!({})).unwrap();
    later_frames(&mut app);
    person_confirms(&mut app, &[("choice", json!("proceed"))]);
    assert!(std::fs::read(&path).unwrap() != other.as_bytes(), "the person's Replace writes the file");
    let _ = std::fs::remove_dir_all(base);
}

/// A hidden window runs no dialog pump, so the save takes the answer to its question in the tick: Replace, given by a
/// request, writes nothing outside the write root there either.
#[test]
fn a_changed_file_a_request_replaces_in_a_hidden_window_stays_inside_the_write_root() {
    let (mut app, tx, base) = confined("confirm-changed-file-hidden");
    crate::io::save::use_inline_watch(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let path = base.join("outside/doc.vectorcraft");
    changed_document(&mut app, &path);
    let other = "changed by another app";
    std::fs::write(&path, other).unwrap();
    app.run("file.save", json!({})).unwrap();
    later_frames(&mut app);
    assert_eq!(open_dialogs(&app).len(), 1, "the save asks first");
    let (req, reply) = ControlRequest::new("ui.dialog.set", json!({"field": "choice", "value": "proceed", "action": "confirm"}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    let r = reply.try_recv().expect("the question is answered at once");
    assert_eq!(r["ok"], true, "{r}");
    app.tick(&ctx);
    crate::background::wait_all(&mut app);
    assert!(std::fs::read(&path).unwrap() == other.as_bytes(), "the file outside the write root is not written");
    close_messages(&mut app);
    let again = app.run("file.save", json!({}));
    assert!(again.is_ok(), "the tick took the answer, so that save is over: {again:?}");
    let _ = std::fs::remove_dir_all(base);
}

/// The commands the person's own questions wait with (a confirmation, a replaced file, several replaced files) go on
/// inside the roots and as automation when a request answers, and with the person's access when the person does.
#[test]
fn a_question_the_person_asked_goes_on_confined_when_a_request_answers_it() {
    let (mut app, tx, base) = confined("confirm-question");
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    let doc = app.session.active().unwrap().uid;
    let copy = base.join("outside/copy.vectorcraft");
    let ask_copy = |app: &mut VectorcraftApp| {
        crate::dialogs::confirm::ask(app, "Save a copy?", "", "file.saveCopy", json!({"path": s(copy.clone())}));
    };
    ask_copy(&mut app);
    request(&mut app, &tx, "ui.dialog.confirm", json!({}));
    later_frames(&mut app);
    assert!(!copy.exists(), "no copy outside the write root");
    // The refused save tells why in a dialog of its own, or in the status bar.
    close_messages(&mut app);
    ask_copy(&mut app);
    person_confirms(&mut app, &[]);
    assert!(copy.is_file(), "the person's OK is not confined");

    let seen = Access::default();
    for by_person in [false, true] {
        for files in [false, true] {
            if files {
                let then = Box::new(record(&seen));
                crate::dialogs::confirm::ask_replace_files_noting(&mut app, doc, &[s(copy.clone())], &[], "", then);
            } else {
                crate::file_asks::ask_replace(&mut app, &s(copy.clone()), "copy.vectorcraft", record(&seen));
            }
            if by_person {
                person_confirms(&mut app, &[("choice", json!("proceed"))]);
            } else {
                let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "choice", "value": "proceed", "action": "confirm"}));
                assert_eq!(r["ok"], true, "{r}");
            }
            assert_eq!(seen.lock().unwrap().pop(), Some((!by_person, !by_person)), "files: {files}, by the person: {by_person}");
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

/// An OK that a request gave and the app answers only after several frames keeps the dialog pumps confined until it is
/// answered. One the person gave does not.
#[test]
fn a_held_ok_from_a_request_stays_confined_until_it_is_answered() {
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
    const KEY: &str = "testHeldAcrossFrames";
    let (mut app, tx, base) = confined("held-frames");
    let ctx = app.ui_ctx.clone().unwrap();
    let access = |app: &mut VectorcraftApp| {
        let mut seen = None;
        app.with_dialog_origin(|app| seen = Some((vectorcraft_engine::file_access::current().is_some(), app.automation_asked())));
        seen
    };
    for by_person in [false, true] {
        let host = app.dialogs().unwrap();
        let dialog = HostedParamDialog::new(&ctx, KEY, DialogFields::new(), |_| ParamDialog::new(KEY, "Test dialog", vec![])).held_ok();
        let id = host.with(|h| h.open(dialog));
        assert_eq!(access(&mut app), Some((false, false)), "nothing was answered yet");
        if by_person {
            host.with(|h| h.confirm_by_id(&ctx, id));
        } else {
            let (req, _reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
            tx.send(req).unwrap();
            app.run_control(&ctx);
        }
        for frame in 0..3 {
            assert_eq!(access(&mut app), Some((!by_person, !by_person)), "frame {frame}, by the person: {by_person}");
        }
        host.with(|h| h.get_mut_by_id::<HostedParamDialog>(id).unwrap().answer_ok(Err("Try again".into())));
        access(&mut app);
        assert_eq!(access(&mut app), Some((false, false)), "a refused OK is over");
        host.with(|h| h.cancel_by_id(&ctx, id));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A pump that closes the dialog whose held OK a request gave and then stops with a panic did not do all that the OK left:
/// the next pump is confined as well, and the one after it is not.
#[test]
fn a_pump_that_panics_after_closing_a_requests_held_dialog_confines_the_next_one() {
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
    const KEY: &str = "testHeldThenPanic";
    let (mut app, tx, base) = confined("held-then-panic");
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    let dialog = HostedParamDialog::new(&ctx, KEY, DialogFields::new(), |_| ParamDialog::new(KEY, "Test dialog", vec![])).held_ok();
    let id = host.with(|h| h.open(dialog));
    let (req, _reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    app.with_dialog_origin(|_| {});
    // The app goes on after the panic; in a test it stops there again, which this takes.
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        app.with_dialog_origin(|_| {
            assert!(host.with(|h| h.cancel_by_id(&ctx, id)));
            panic!("the rest of the pump does not run");
        });
    }));
    assert!(stopped.is_err(), "the pump stopped with a panic");
    for (pump, confined) in [("next", true), ("one after", false)] {
        app.with_dialog_origin(|_| assert_eq!(vectorcraft_engine::file_access::current().is_some(), confined, "the {pump} pump"));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A person's pump that stops with a panic after it closed a dialog with a request's path leaves the next pump confined,
/// and none after that.
#[test]
fn a_persons_pump_that_panics_keeps_the_given_path_for_the_next_one() {
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};
    const KEY: &str = "testGivenPathPanic";
    let (mut app, _tx, base) = confined("given-path-panic");
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    let mut fields = DialogFields::new();
    fields.set("folder", String::new());
    let rows = || vec![Param::new("folder", "Folder", ParamKind::text(""))];
    let id = host.with(|h| h.open(HostedParamDialog::new(&ctx, KEY, fields, move |_| ParamDialog::new(KEY, "Test dialog", rows()))));
    answer_dialog(&mut app, id, &[], false);
    app.ui.answering_control = true;
    answer_dialog(&mut app, id, &[("folder", json!(s(base.join("outside"))))], false);
    app.ui.answering_control = false;
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        app.with_dialog_origin(|_| {
            assert!(host.with(|h| h.cancel_by_id(&ctx, id)));
            panic!("the rest of the pump does not run");
        });
    }));
    assert!(stopped.is_err(), "the pump stopped with a panic");
    assert!(!app.answered_access().0.is_confined(), "the person's own access is back");
    for (pump, confined) in [("next", true), ("one after", false)] {
        app.with_dialog_origin(|_| assert_eq!(vectorcraft_engine::file_access::current().is_some(), confined, "the {pump} pump"));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A parameter dialog that a request opened with a file in its fixed parameters writes that file only inside the roots,
/// also when the person answers it. The person's own dialog writes where the person wants.
#[test]
fn a_file_in_a_requests_fixed_parameters_stays_inside_the_write_root() {
    for by_request in [true, false] {
        let (mut app, tx, base) = confined("fixed-params");
        app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
        let copy = base.join("outside/copy.vectorcraft");
        let params = json!({"command": "file.saveCopy", "label": "Save a Copy", "params": {"__params": {"path": s(copy.clone())}}});
        if by_request {
            let r = request(&mut app, &tx, "engine.execute", json!({"command": "ui.paramDialog", "params": params}));
            assert_eq!(r["ok"], true, "{r}");
        } else {
            app.run("ui.paramDialog", params).unwrap();
        }
        person_confirms(&mut app, &[]);
        assert_eq!(copy.is_file(), !by_request, "opened by a request: {by_request}");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// A dialog request that is refused leaves nothing for a pump, so what the person answers next keeps the person's access,
/// also when the window drew no frame in between.
#[test]
fn a_refused_dialog_request_does_not_confine_the_persons_next_answer() {
    let (mut app, tx, base) = confined("refused-request");
    let ctx = app.ui_ctx.clone().unwrap();
    let copy = base.join("outside/copy.vectorcraft");
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    crate::dialogs::confirm::ask(&mut app, "Save a copy?", "", "file.saveCopy", json!({"path": s(copy.clone())}));
    for (method, params) in [
        ("ui.dialog.set", json!({"field": "missing", "value": 1})),
        ("ui.dialog.confirm", json!({"dialog": "missing"})),
        ("ui.dialog.cancel", json!({"dialog": "missing"})),
    ] {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        app.run_control(&ctx);
        let r = reply.try_recv().expect("the request is answered at once");
        assert_eq!(r["ok"], false, "{method}: {r}");
    }
    person_confirms(&mut app, &[]);
    assert!(copy.is_file(), "the person's OK is not confined");
    let _ = std::fs::remove_dir_all(base);
}

/// A `ui.dialog.set` whose `action` is neither confirm nor cancel is refused before it sets a field, so it leaves nothing
/// for a pump. One whose `action` answers may have set its fields before its answer is refused, so it does.
#[test]
fn a_dialog_set_with_an_unknown_action_does_not_confine_the_next_pump() {
    let (mut app, tx, base) = confined("unknown-action");
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    crate::dialogs::confirm::ask(&mut app, "Draw?", "", "shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5}));
    for (action, confined) in [(json!("apply"), false), (json!(1), false), (json!(null), false), (json!("confirm"), true), (json!("cancel"), true)] {
        let params = json!({"field": "missing", "value": 1, "action": action});
        let (req, reply) = ControlRequest::new("ui.dialog.set", params.clone());
        tx.send(req).unwrap();
        app.run_control(&ctx);
        let r = reply.try_recv().expect("the request is answered at once");
        assert_eq!(r["ok"], false, "{params}: {r}");
        app.with_dialog_origin(|_| assert_eq!(vectorcraft_engine::file_access::current().is_some(), confined, "the pump after {params}"));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A pump that stops with a panic has not taken everything a request left, so the next pump is confined too, until one
/// finishes.
#[test]
fn a_pump_that_panics_leaves_the_next_one_confined() {
    let (mut app, tx, base) = confined("panicked-pump");
    let ctx = app.ui_ctx.clone().unwrap();
    // Any dialog request that is not refused, or stops with a panic, leaves work for the next pump.
    let (req, _reply) = ControlRequest::new("ui.dialog.testPanic", json!({}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    let stopped = vectorcraft_engine::guard::catch_panic(|| app.with_dialog_origin(|_| panic!("a pump that fails")));
    assert!(stopped.is_err_and(|e| e.contains("a pump that fails")), "the test build passes the panic on");
    for (pump, confined) in [("next", true), ("one after", false)] {
        app.with_dialog_origin(|_| assert_eq!(vectorcraft_engine::file_access::current().is_some(), confined, "the {pump} pump"));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// What goes on from a request's answer runs as automation's only until it ends, also when it ends with a panic that the
/// tick's guard catches: what the person does next is the person's.
#[test]
fn a_panic_after_a_requests_answer_leaves_no_automation_flag_behind() {
    let (mut app, _tx, base) = confined("panic-after-reply");
    let r = vectorcraft_engine::guard::catch_panic(|| {
        app.after_reply(true, |app| {
            assert!(app.automation_asked() && app.dialog_work.after_reply(), "it goes on as automation's");
            panic!("a continuation that fails")
        })
    });
    assert_eq!(r, Err::<(), _>("a continuation that fails".to_owned()));
    assert!(!app.automation_asked(), "the person's next action is not taken for automation's");
    assert!(!app.dialog_work.after_reply(), "nothing goes on from a reply");

    let r = vectorcraft_engine::guard::catch_panic(|| {
        crate::file_asks::as_automated(&mut app, true, |app| {
            assert!(app.automation_asked(), "it goes on as automation's");
            panic!("a file dialog's continuation that fails")
        })
    });
    assert_eq!(r, Err::<(), _>("a file dialog's continuation that fails".to_owned()));
    assert!(!app.automation_asked(), "nor after a file dialog's continuation");
    let _ = std::fs::remove_dir_all(base);
}

/// The person's save of a file that changed on disk goes on when Replace is answered, in the background, and finds that
/// its location takes no writes. Answered by a request, it opens no save panel once the request is over and says why in a
/// message, also when the write waits in the queue behind a copy of the document. Answered by the person, it asks where to
/// save instead.
#[test]
fn a_save_a_request_let_go_on_opens_no_save_panel_later() {
    for (by_person, behind_copy) in [(false, false), (false, true), (true, false)] {
        let shared: SharedWriteFn = std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()));
        let (mut app, tx, base) = confined_with("read-only-answered", Some(shared));
        crate::io::save::use_inline_watch(&mut app);
        let picker = super::picks::scripted(&mut app);
        let path = base.join("out/doc.vectorcraft");
        changed_document(&mut app, &path);
        std::fs::write(&path, "changed by another app").unwrap();
        app.services.save_write = Some(std::sync::Arc::new(|p, b| {
            if p.ends_with("doc.vectorcraft") {
                return Err(vectorcraft_engine::EngineError::ReadOnlyLocation("injected refusal".into()));
            }
            vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| vectorcraft_engine::EngineError::Other(e.to_string()))
        }));
        app.run("file.save", json!({})).unwrap();
        later_frames(&mut app);
        assert_eq!(open_dialogs(&app).len(), 1, "the save asks first");
        if behind_copy {
            let copy = app.run("file.saveCopy", json!({"path": s(base.join("out/copy.vectorcraft"))})).unwrap();
            assert_eq!(copy["background"], true, "the copy is still written: {copy}");
        }

        if by_person {
            person_confirms(&mut app, &[("choice", json!("proceed"))]);
        } else {
            let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "choice", "value": "proceed", "action": "confirm"}));
            assert_eq!(r["ok"], true, "{r}");
            let uid = app.session.active().unwrap().uid;
            assert!(app.background.writes_for(uid), "the write ends after the request");
            assert_eq!(app.background.queued_for(uid), behind_copy, "the write waits only behind the copy");
            later_frames(&mut app);
        }
        assert_eq!(picker.requests().len(), usize::from(by_person), "only the person's answer opens a save panel");
        let told: Vec<&str> = app.told.0.iter().map(|(_, detail)| detail.as_str()).collect();
        assert_eq!(told, if by_person { vec![] } else { vec!["injected refusal"] }, "the message gives the reason alone");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// Requests in the window leave a version of the document's file that another program wrote as it is,
/// whichever command writes it. The app's own writes, in the background too, are no such version.
#[test]
fn requests_keep_another_programs_version_of_the_documents_file() {
    let shared: SharedWriteFn = std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()));
    let (mut app, tx, base) = confined_with("other-version", Some(shared));
    let own = base.join("out/doc.svg");
    changed_document(&mut app, &own);
    let engine = |id: &str, params: Value| ("engine.execute", json!({"command": id, "params": params}));
    let path = json!({"path": own});
    let writes = [
        ("app.save", json!({"wait": true})),
        ("app.save", json!({"path": base.join("in/../out/doc.svg"), "wait": true})),
        ("app.export", json!({"path": own, "wait": true})),
        engine("document.save", json!({})),
        engine("document.export", path.clone()),
        engine("document.exportPdf", path.clone()),
        engine("file.exportAs", path.clone()),
        engine("document.exportForWeb", path.clone()),
        engine("file.saveForWeb", path),
    ];
    for background in [false, true] {
        app.session.prefs.background_save = background;
        app.session.prefs.background_export = background;
        // Each write replaces the one before.
        for (method, params) in &writes {
            let r = request(&mut app, &tx, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params}: {r}");
        }
        crate::background::wait_all(&mut app);
        std::fs::write(&own, "another program's version").unwrap();
        // The refusal comes before the question whether to replace a file.
        let exists = app.services.exists.replace(std::sync::Arc::new(|path: &str| Path::new(path).exists()));
        for (method, params) in &writes {
            let r = request(&mut app, &tx, method, params.clone());
            assert!(r["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{method} {params}: {r}");
            assert_eq!(std::fs::read_to_string(&own).unwrap(), "another program's version", "{method} {params}");
        }
        app.services.exists = exists;
        std::fs::remove_file(&own).unwrap();
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_streamed_save_keeps_a_version_written_during_encoding() {
    use std::io::Write;

    const OTHER: &[u8] = b"another program's version";

    struct ChangesDestination<'a> {
        destination: Option<&'a str>,
        staged: &'a mut std::fs::File,
    }

    impl Write for ChangesDestination<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if let Some(path) = self.destination.take() {
                std::fs::write(path, OTHER)?;
            }
            self.staged.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.staged.flush()
        }
    }

    let (mut app, tx, base) = confined("streamed-other-version");
    let path = base.join("out/doc.vectorcraft");
    changed_document(&mut app, &path);
    app.services.stream_shared = Some(std::sync::Arc::new(|path, fill| {
        vectorcraft_format::write_atomic_with(Path::new(path), |staged| fill(&mut ChangesDestination { destination: Some(path), staged }))
            .map_err(|e| e.to_string())
    }));
    let reply = request(&mut app, &tx, "app.save", json!({"wait": true}));
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{reply}");
    assert_eq!(std::fs::read(path).unwrap(), OTHER);
    std::fs::remove_dir_all(base).unwrap();
}

/// The typed writer that the desktop saves with tells of a version written during the encoding by the documented prefix.
#[test]
fn a_save_that_meets_another_version_during_encoding_fails_with_the_stable_prefix() {
    let (mut app, tx, base) = confined("typed-other-version");
    let path = base.join("out/doc.vectorcraft");
    changed_document(&mut app, &path);
    app.services.save_stream = Some(std::sync::Arc::new(|path, fill| {
        fileio::write_save_file_with(path, &mut |w| {
            std::fs::write(path, "another program's version")?;
            fill(w)
        })
    }));
    let reply = request(&mut app, &tx, "app.save", json!({"wait": true}));
    assert!(reply["error"].as_str().is_some_and(|e| e.starts_with(vectorcraft_engine::CHANGED_ON_DISK)), "{reply}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "another program's version");
    std::fs::remove_dir_all(base).unwrap();
}

/// Another program writes the file once the bytes are encoded and compared, while they are flushed to the disk: a save and
/// an export, streamed or not, leave its version as it is.
#[test]
fn requests_keep_a_version_written_just_before_the_file_is_replaced() {
    const OTHER: &str = "another program's version";

    fn written_late(path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<(), String> {
        let written = fileio::write_file_with(path, &mut |w| {
            fill(w)?;
            std::fs::write(path, OTHER)
        });
        written.map_err(|e| e.to_string())
    }

    let shared: SharedWriteFn = std::sync::Arc::new(|p, b| written_late(p, &mut |w| w.write_all(b)));
    let (mut app, tx, base) = confined_with("late-other-version", None);
    let engine = |id: &str, params: Value| ("engine.execute", json!({"command": id, "params": params}));
    for name in ["doc.vectorcraft", "doc.svg"] {
        let own = base.join("out").join(name);
        app.services.write_shared = None;
        app.services.stream_shared = None;
        changed_document(&mut app, &own);
        // Each request finds the saved version again, with its time.
        let (saved, time) = (std::fs::read(&own).unwrap(), std::fs::metadata(&own).unwrap().modified().unwrap());
        let direct = shared.clone();
        app.services.write = Some(Box::new(move |p, b| direct(p, b)));
        app.services.write_shared = Some(shared.clone());
        app.services.stream_shared = Some(std::sync::Arc::new(written_late));
        for (method, params) in [
            ("app.save", json!({"wait": true})),
            ("app.export", json!({"path": own, "wait": true})),
            engine("document.exportSelection", json!({"path": own})),
            engine("file.export.pdf", json!({"path": own})),
        ] {
            std::fs::write(&own, &saved).unwrap();
            std::fs::File::options().write(true).open(&own).unwrap().set_modified(time).unwrap();
            let reply = request(&mut app, &tx, method, params);
            assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{name} {method}: {reply}");
            assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER, "{name} {method}");
            close_messages(&mut app);
        }
        let write: SharedWriteFn = std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()));
        app.services.write = Some(Box::new(move |p, b| write(p, b)));
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// An export that is in place when its writer fails is the app's own version: the next save replaces it.
#[test]
fn an_export_that_fails_once_it_is_in_place_is_no_other_programs_version() {
    fn fails_late(written: vectorcraft_engine::Result<()>) -> Result<(), String> {
        written.unwrap();
        Err("the folder could not be flushed".into())
    }

    let (mut app, tx, base) = confined("export-in-place");
    let engine = |id: &str, params: Value| ("engine.execute", json!({"command": id, "params": params}));
    for (name, id) in [("a.vectorcraft", "document.exportSelection"), ("a.svg", "document.exportSelection"), ("b.svg", "file.export.pdf")] {
        let own = base.join("out").join(name);
        changed_document(&mut app, &own);
        let saved = std::fs::read(&own).unwrap();
        let write = app.services.write.replace(Box::new(|p, b| fails_late(fileio::write_file_with(p, &mut |w| w.write_all(b)))));
        app.services.stream_shared = Some(std::sync::Arc::new(|p, fill| fails_late(fileio::write_file_with(p, fill))));
        let (method, params) = engine(id, json!({"path": own}));
        let reply = request(&mut app, &tx, method, params);
        assert_eq!(reply["ok"], false, "{name}: {reply}");
        assert_ne!(std::fs::read(&own).unwrap(), saved, "{name}");
        close_messages(&mut app);
        app.services.write = write;
        app.services.stream_shared = None;
        let reply = request(&mut app, &tx, "app.save", json!({"wait": true}));
        assert_eq!(reply["ok"], true, "{name}: {reply}");
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// A save and exports through a hard link to the document's file leave the file that another program puts
/// in the link's place as the writing starts.
#[test]
fn writes_through_a_hard_link_keep_another_programs_file_in_its_place() {
    const OTHER: &str = "another program's version";

    let (mut app, tx, base) = confined("replaced-hard-link");
    let own = base.join("out/doc.vectorcraft");
    changed_document(&mut app, &own);
    let saved = std::fs::read(&own).unwrap();
    app.services.stream_shared = Some(std::sync::Arc::new(|path, fill| {
        let path = Path::new(path);
        std::fs::remove_file(path).and_then(|()| std::fs::write(path, OTHER)).map_err(|e| e.to_string())?;
        vectorcraft_format::write_atomic_with(path, |staged| fill(staged)).map_err(|e| e.to_string())
    }));
    let link = base.join("out/link.vectorcraft");
    let engine = |id: &str| ("engine.execute", json!({"command": id, "params": {"path": link, "format": "vectorcraft"}}));
    for (method, params) in [
        engine("document.exportSelection"),
        engine("file.exportAs"),
        ("app.export", json!({"path": link, "wait": true})),
        ("app.save", json!({"path": link, "wait": true})),
    ] {
        let _ = std::fs::remove_file(&link);
        std::fs::hard_link(&own, &link).unwrap();
        let reply = request(&mut app, &tx, method, params.clone());
        assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{method} {params}: {reply}");
        assert_eq!(std::fs::read_to_string(&link).unwrap(), OTHER, "{method} {params}");
        assert_eq!(std::fs::read(&own).unwrap(), saved, "{method} {params}");
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// Exports whose files are encoded before the host's writer runs leave the file that another program puts in the
/// place of a hard link to the document's file while that writer runs. The link can also have a name that the
/// export gives an artboard's file or a page's image. A person's export replaces the file.
#[test]
fn encoded_exports_keep_another_programs_file_in_the_place_of_a_hard_link() {
    const OTHER: &str = "another program's version";

    fn put_other(path: &str) -> Result<(), String> {
        let path = Path::new(path);
        if path.exists() { std::fs::remove_file(path).and_then(|()| std::fs::write(path, OTHER)).map_err(|e| e.to_string()) } else { Ok(()) }
    }

    fn write_late(path: &str, bytes: &[u8]) -> Result<(), String> {
        put_other(path)?;
        fileio::write_atomic(Path::new(path), bytes).map_err(|e| e.to_string())
    }

    /// A link to the drawing takes an export in another format only when reading the drawing left something out
    /// and the export accepts that loss.
    fn left_out(app: &mut VectorcraftApp, own: &Path, what: &[&str]) {
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(own.to_string_lossy().into_owned());
        st.import_losses = what.iter().map(ToString::to_string).collect();
    }

    let (mut app, tx, base) = confined("replaced-encoded-link");
    app.session.prefs.background_export = false;
    app.session.prefs.background_save = false;
    let own = base.join("out/doc.svg");
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("file.saveAs", json!({"path": own, "options": {}})).unwrap();
    later_frames(&mut app);
    let boards = json!({"path": base.join("out/sheet.png"), "format": "png", "useArtboards": true, "range": "all"});
    let files = app.run("file.exportAs", boards.clone()).unwrap()["files"].clone();
    let board = PathBuf::from(files[1].as_str().expect("a file per artboard"));
    std::fs::create_dir_all(base.join("out/images")).unwrap();
    let saved = std::fs::read(&own).unwrap();
    app.services.write = Some(Box::new(write_late));
    app.services.write_shared = Some(std::sync::Arc::new(write_late));
    app.services.stream_shared = Some(std::sync::Arc::new(|path, fill| {
        put_other(path)?;
        fileio::write_file_with(path, fill).map_err(|e| e.to_string())
    }));
    let at = |name: &str| base.join("out").join(name);
    let exports = [
        ("file.exportAs", json!({"path": at("link.png"), "format": "png"}), at("link.png")),
        ("file.exportAs", boards, board),
        ("document.exportSelection", json!({"path": at("part.png"), "format": "png"}), at("part.png")),
        ("file.export.pdf", json!({"path": at("link.pdf")}), at("link.pdf")),
        ("file.saveForWeb", json!({"path": at("link.gif")}), at("link.gif")),
        ("file.saveForWeb", json!({"path": at("page.html"), "output": "html"}), at("images/page.gif")),
    ]
    .map(|(id, mut params, link)| {
        params["acknowledgeLoss"] = json!(true);
        (id, params, link)
    });
    let mut replaced = Vec::new();
    left_out(&mut app, &own, &["hidden layers"]);
    for (id, params, link) in &exports {
        let _ = std::fs::remove_file(link);
        std::fs::hard_link(&own, link).unwrap();
        let reply = request(&mut app, &tx, "engine.execute", json!({"command": id, "params": params}));
        close_messages(&mut app);
        let refused = reply["error"].as_str().is_some_and(|e| {
            if *id == "file.saveForWeb" {
                e.starts_with(vectorcraft_engine::CHANGED_ON_DISK)
            } else {
                e.contains(vectorcraft_engine::CHANGED_ON_DISK)
            }
        });
        if !refused || std::fs::read(link).unwrap() != OTHER.as_bytes() {
            replaced.push(format!("{id} {params}: {reply}"));
        }
        assert_eq!(std::fs::read(&own).unwrap(), saved, "{id} {params}");
    }
    assert_eq!(replaced, Vec::<String>::new(), "these exports replaced the file");
    left_out(&mut app, &own, &[]);
    let reply = request(&mut app, &tx, "app.save", json!({"wait": true}));
    assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "an encoded save: {reply}");
    assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER, "an encoded save");
    close_messages(&mut app);
    std::fs::write(&own, &saved).unwrap();
    left_out(&mut app, &own, &["hidden layers"]);
    for (id, params, link) in &exports {
        std::fs::remove_file(link).unwrap();
        std::fs::hard_link(&own, link).unwrap();
        app.run(id, params.clone()).unwrap();
        let written = std::fs::read(link).unwrap();
        assert!(written != OTHER.as_bytes() && written != saved, "{id} {params}: a person's export");
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// A new document with two artboards, and the names an export to `out/doc.svg` in `base` gives their files.
fn two_artboards(app: &mut VectorcraftApp, base: &Path) -> [PathBuf; 2] {
    app.run("file.new", json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let names = fileio::artboard_file_names(&app.session.active().unwrap().doc, &[0, 1]);
    <[String; 2]>::try_from(names).unwrap().map(|name| base.join(format!("out/doc-{name}.svg")))
}

/// An export of several artboards checks the files it writes, not the path that names them. One that writes the file at the
/// path is refused, whichever option picks its artboard.
#[test]
fn an_export_of_several_artboards_checks_the_files_it_writes() {
    const OTHER: &str = "another program's version";

    let (mut app, tx, base) = confined("own-artboards");
    let own = base.join("out/doc.svg");
    let files = two_artboards(&mut app, &base);
    app.run("file.saveAs", json!({"path": own, "options": {}})).unwrap();
    later_frames(&mut app);
    assert!(app.session.active().unwrap().own_file().is_some(), "the document has the file");
    std::fs::write(&own, OTHER).unwrap();
    let export = |params: Value| json!({"command": "file.exportAs", "params": params});
    for params in [json!({"path": own}), json!({"path": own, "artboards": [1]}), json!({"path": own, "useArtboards": true})] {
        let reply = request(&mut app, &tx, "engine.execute", export(params.clone()));
        assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{params}: {reply}");
        close_messages(&mut app);
    }
    assert_eq!(files.each_ref().map(|file| file.exists()), [false, false]);
    let reply = request(&mut app, &tx, "engine.execute", export(json!({"path": own, "artboards": [0, 1]})));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(files.each_ref().map(|file| file.exists()), [true, true]);
    assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER);
    std::fs::remove_dir_all(base).unwrap();
}

/// A file of an automated export that is the document's own and that another program changed: the export writes no file while
/// nobody can be asked. The person's OK of the question replaces the file, but not a version written after the OK.
#[test]
fn an_approved_file_of_an_export_is_replaced_and_a_later_version_is_kept() {
    const OTHER: &str = "another program's version";
    const LATER: &str = "a later version of the other program";

    for (asks, later) in [(false, false), (true, false), (true, true)] {
        let (mut app, tx, base) = confined("own-approved");
        let [first, own] = two_artboards(&mut app, &base);
        app.run("file.saveAs", json!({"path": own, "options": {}})).unwrap();
        later_frames(&mut app);
        assert!(app.session.active().unwrap().own_file().is_some(), "the document has the file");
        std::fs::write(&own, OTHER).unwrap();
        if asks {
            app.services.exists = Some(std::sync::Arc::new(|p: &str| Path::new(p).exists()));
        }
        if later {
            let (first, own) = (first.clone(), own.clone());
            app.services.write = Some(Box::new(move |p, b| {
                vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string())?;
                if Path::new(p) == first { std::fs::write(&own, LATER).map_err(|e| e.to_string()) } else { Ok(()) }
            }));
        }
        let params = json!({"path": base.join("out/doc.svg"), "artboards": [0, 1]});
        let reply = request(&mut app, &tx, "engine.execute", json!({"command": "file.exportAs", "params": params}));
        assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER, "{reply}");
        assert!(!first.exists(), "no part of the export is written: {reply}");
        if asks {
            assert_eq!(reply["result"]["pending"], crate::dialogs::confirm::REPLACE_FILES, "{reply}");
            person_confirms(&mut app, &[]);
            assert!(first.exists(), "{}", app.ui.status);
            let there = std::fs::read_to_string(&own).unwrap();
            assert_eq!((there == LATER, there == OTHER), (later, false), "{there}");
        } else {
            assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{reply}");
        }
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// An engine save waits for a job that still writes the document's file, a save as well as a copy or an export over it, and
/// not for an export to another file.
#[test]
fn an_engine_save_follows_the_background_write_of_its_file() {
    let shared: SharedWriteFn = std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()));
    let (mut app, _tx, base) = confined_with("own-write-running", Some(shared));
    let [_, own] = two_artboards(&mut app, &base);
    app.run("file.saveAs", json!({"path": own, "options": {}})).unwrap();
    later_frames(&mut app);
    app.session.prefs.background_save = true;
    app.session.prefs.background_export = true;
    let uid = app.session.active().unwrap().uid;
    for (id, params, over_own) in [
        ("file.save", json!({}), true),
        ("file.saveCopy", json!({"path": own, "options": {}}), true),
        ("file.exportAs", json!({"path": own}), true),
        ("file.exportAs", json!({"path": base.join("out/doc.svg"), "artboards": [0, 1]}), true),
        ("file.exportAs", json!({"path": base.join("out/other.svg"), "artboards": [0, 1]}), false),
    ] {
        let reply = crate::file_asks::as_automated(&mut app, true, |app| app.run(id, params.clone())).unwrap();
        assert_eq!(reply["background"], true, "{id} {params}: {reply}");
        assert_eq!(app.background.writes_own_file(uid), over_own, "{id} {params}");
        app.run("document.save", json!({})).unwrap();
        // A job counts as running until its result is applied, which only the wait does here.
        assert_eq!(app.background.writes_for(uid), !over_own, "{id} {params}");
        crate::background::wait_all(&mut app);
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// An automated export to the file that a running Save As makes the document's own waits for that save and compares the
/// version it wrote: one that another program put there since stays, and no other file of the export is written.
#[test]
fn an_export_to_the_file_of_a_running_save_as_keeps_a_later_version() {
    const OTHER: &str = "another program's version";

    for (background_export, several) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("in the background: {background_export}, several files: {several}");
        let shared: SharedWriteFn = std::sync::Arc::new(|p, b| {
            vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string())?;
            std::fs::write(p, OTHER).map_err(|e| e.to_string())
        });
        let (mut app, _tx, base) = confined_with("own-save-as-running", Some(shared));
        let [first, next] = two_artboards(&mut app, &base);
        app.run("file.saveAs", json!({"path": first, "options": {}})).unwrap();
        later_frames(&mut app);
        let saved = std::fs::read(&first).unwrap();
        std::fs::write(&next, "an earlier file").unwrap();
        app.session.prefs.background_save = true;
        app.session.prefs.background_export = background_export;
        let saving = crate::file_asks::as_automated(&mut app, true, |app| app.run("file.saveAs", json!({"path": next, "options": {}}))).unwrap();
        assert_eq!(saving["background"], true, "{what}: {saving}");
        let uid = app.session.active().unwrap().uid;
        assert!(app.background.own_files().any(|(saved, file)| saved == uid && Path::new(file) == next), "{what}");

        let params = if several { json!({"path": base.join("out/doc.svg"), "artboards": [0, 1]}) } else { json!({"path": next}) };
        let exported = crate::file_asks::as_automated(&mut app, true, |app| app.run("file.exportAs", params));
        crate::background::wait_all(&mut app);
        let refused = exported.map_or_else(|refused| refused, |_| app.ui.status.clone());
        assert!(refused.contains(vectorcraft_engine::CHANGED_ON_DISK), "{what}: {refused}");
        assert_eq!(std::fs::read_to_string(&next).unwrap(), OTHER, "{what}");
        assert_eq!(std::fs::read(&first).unwrap(), saved, "{what}");
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// A file of an automated export of several artboards is a hard link to the document's file. Another program puts its file
/// in the link's place while the file before it is written: that file stays.
#[test]
fn an_export_of_several_artboards_keeps_a_file_put_in_the_place_of_a_hard_link() {
    const OTHER: &str = "another program's version";

    let (mut app, tx, base) = confined("own-artboard-link");
    let [first, link] = two_artboards(&mut app, &base);
    let own = base.join("out/own.svg");
    app.run("file.saveAs", json!({"path": own, "options": {}})).unwrap();
    later_frames(&mut app);
    std::fs::hard_link(&own, &link).unwrap();
    let saved = std::fs::read(&own).unwrap();
    let (written, replaced) = (first.clone(), link.clone());
    app.services.write = Some(Box::new(move |p, b| {
        fileio::write_atomic(Path::new(p), b).map_err(|e| e.to_string())?;
        if Path::new(p) == written {
            std::fs::remove_file(&replaced).and_then(|()| std::fs::write(&replaced, OTHER)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }));
    let params = json!({"path": base.join("out/doc.svg"), "artboards": [0, 1]});
    let reply = request(&mut app, &tx, "engine.execute", json!({"command": "file.exportAs", "params": params}));
    assert!(reply["error"].as_str().is_some_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{reply}");
    assert!(first.exists(), "the export wrote the file before the link");
    assert_eq!(std::fs::read_to_string(&link).unwrap(), OTHER);
    assert_eq!(std::fs::read(&own).unwrap(), saved);
    std::fs::remove_dir_all(base).unwrap();
}

/// An automated export stops at a file that another program just created, and asks. The answer is about that file: a
/// version of the document's file that another program wrote before the answer stays, although an earlier answer
/// allowed the export to replace that file. The refused export does not replace the new file either.
#[test]
fn an_answer_about_another_file_does_not_replace_a_later_version() {
    const CREATED: &str = "another program's new file";
    const LATER: &str = "a later version of the other program";

    for changed in [false, true] {
        let (mut app, tx, base) = confined("own-approved-late");
        let [first, own] = two_artboards(&mut app, &base);
        app.run("file.saveAs", json!({"path": own, "options": {}})).unwrap();
        later_frames(&mut app);
        let saved = std::fs::read(&own).unwrap();
        app.services.exists = Some(std::sync::Arc::new(|p: &str| Path::new(p).exists()));
        let created = first.clone();
        app.services.write = Some(Box::new(move |p, b| {
            if Path::new(p) == created && !created.exists() {
                std::fs::write(&created, CREATED).map_err(|e| e.to_string())?;
            }
            fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
        }));
        let params = json!({"path": base.join("out/doc.svg"), "artboards": [0, 1]});
        let reply = request(&mut app, &tx, "engine.execute", json!({"command": "file.exportAs", "params": params}));
        assert_eq!(reply["result"]["pending"], crate::dialogs::confirm::REPLACE_FILES, "{reply}");
        assert!(!first.exists(), "the first question is about the document's file");
        person_confirms(&mut app, &[]);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), CREATED, "the export stops at the new file");
        assert_eq!(std::fs::read(&own).unwrap(), saved, "the document's file is not written yet");
        if changed {
            std::fs::write(&own, LATER).unwrap();
        }
        person_confirms(&mut app, &[]);
        assert_eq!(std::fs::read_to_string(&first).unwrap() == CREATED, changed, "{}", app.ui.status);
        let there = std::fs::read(&own).unwrap();
        assert_eq!((there == LATER.as_bytes(), there == saved), (changed, false), "{}", app.ui.status);
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// Queued work of another document that asks something comes to the front while a command waits for the files of its own
/// document. The command still runs for the document that was in front.
#[test]
fn a_command_that_waits_for_its_files_keeps_its_document_in_front() {
    use crate::background::{Kind, Waits, queue_for};
    const OTHER: &str = "another program's version";

    let (mut app, _tx, base) = confined("own-wait-front");
    app.run("file.new", json!({"width": 100, "height": 50})).unwrap();
    let asking = app.session.active().unwrap().uid;
    let own = base.join("out/doc.vectorcraft");
    changed_document(&mut app, &own);
    let front = app.session.active().unwrap().uid;
    std::fs::write(&own, OTHER).unwrap();
    queue_for(&mut app, asking, Waits::Document, Kind::Save, String::new(), |_| Ok(json!({"pending": "question"})));
    queue_for(&mut app, front, Waits::Document, Kind::Save, String::new(), |_| Ok(json!({})));
    let saved = app.run("document.save", json!({}));
    assert!(!app.background.writes_for(front), "the command waited");
    assert_eq!(app.session.active().unwrap().uid, front);
    assert!(saved.as_ref().is_err_and(|e| e.contains(vectorcraft_engine::CHANGED_ON_DISK)), "{saved:?}");
    assert_eq!(std::fs::read_to_string(&own).unwrap(), OTHER);
    std::fs::remove_dir_all(base).unwrap();
}

/// A dialog request that has nothing to do with the person's save does not make the save the request's: when the pump
/// after the request starts the write and the location refuses it, the person is still asked where to save instead.
#[test]
fn a_request_about_something_else_leaves_the_persons_save_its_save_panel() {
    let shared: SharedWriteFn = std::sync::Arc::new(|p, b| vectorcraft_format::write_atomic(Path::new(p), b).map_err(|e| e.to_string()));
    let (mut app, tx, base) = confined_with("read-only-unrelated", Some(shared));
    let ctx = app.ui_ctx.clone().unwrap();
    crate::io::save::use_inline_watch(&mut app);
    let picker = super::picks::scripted(&mut app);
    changed_document(&mut app, &base.join("out/doc.vectorcraft"));
    app.services.save_write = Some(std::sync::Arc::new(|_, _| Err(vectorcraft_engine::EngineError::ReadOnlyLocation("injected refusal".into()))));
    app.saves.hold_answers = true;
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "checkingFile", "the save waits for its comparison");

    // A request that stops with a panic leaves the next pump confined, with no dialog open.
    let (req, _reply) = ControlRequest::new("ui.dialog.testPanic", json!({}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    app.with_dialog_origin(|app| {
        assert!(app.automation_asked(), "the pump after a request runs as automation's");
        crate::io::save::wait_for_checks(app);
    });
    let uid = app.session.active().unwrap().uid;
    assert!(app.background.writes_for(uid), "the write ends after the pump");
    later_frames(&mut app);
    assert_eq!(picker.requests().len(), 1, "the person's save asks where to save instead");
    assert!(app.told.0.is_empty(), "and tells no failure");
    let _ = std::fs::remove_dir_all(base);
}

/// A dialog request that stops with a panic may have answered a dialog already, so the next pump is confined.
#[test]
fn a_dialog_request_that_panics_confines_the_next_pump() {
    let (mut app, tx, base) = confined("panicked-dialog-request");
    let ctx = app.ui_ctx.clone().unwrap();
    let (req, reply) = ControlRequest::new("ui.dialog.testPanic", json!({}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    let r = reply.try_recv().expect("the request is answered at once");
    assert!(r["error"].as_str().is_some_and(|e| e.starts_with("internal error: ")), "{r}");
    for (pump, confined) in [("next", true), ("one after", false)] {
        app.with_dialog_origin(|_| assert_eq!(vectorcraft_engine::file_access::current().is_some(), confined, "the {pump} pump"));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// The person's OK of one dialog, first seen after a request answered another, keeps the person's access. A write
/// that fails in the pump of a request's answer is told in a message, since the request may have its reply already.
#[test]
fn a_request_on_another_dialog_does_not_confine_the_persons_held_ok() {
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
    const KEY: &str = "testHeldByThePerson";
    let (mut app, tx, base) = confined("held-by-person");
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    let dialog = |key: &'static str| HostedParamDialog::new(&ctx, key, DialogFields::new(), move |_| ParamDialog::new(key, "Test dialog", vec![]));
    let other = host.with(|h| h.open(dialog("testAnsweredByARequest")));
    let id = host.with(|h| h.open(dialog(KEY).held_ok()));
    let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({"dialog": other.value().to_string()}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    let r = reply.try_recv().expect("the request is answered at once");
    assert_eq!(r["ok"], true, "{r}");
    host.with(|h| h.confirm_by_id(&ctx, id));
    app.with_dialog_origin(|app| {
        assert!(vectorcraft_engine::file_access::current().is_some(), "the pump after a request is confined");
        crate::io::report_write_error(app, false, "/docs/Poster.vectorcraft", "the disk is full");
    });
    assert_eq!(app.told.0.len(), 1, "a message waits for the dialog to close");
    app.with_dialog_origin(|app| {
        assert!(vectorcraft_engine::file_access::current().is_none(), "the person's held OK is not confined");
        assert!(!app.automation_asked(), "nor taken for automation's");
    });
    let _ = std::fs::remove_dir_all(base);
}

/// The generic parameter dialog runs its command with its fixed parameters: `ui.dialog.set` can
/// change the parameters it shows, not the command, its fixed parameters or its heading.
#[test]
fn dialog_set_cannot_redirect_parameter_dialog() {
    let (mut app, tx) = controlled();
    let params = json!({"__params": {"x": 10, "y": 10}, "width": 20, "height": 20}).as_object().cloned().unwrap();
    crate::dialogs::command::open(&mut app, "shape.rectangle", "Rectangle", params).unwrap();
    refused_sets(
        &mut app,
        &tx,
        &[
            json!({"field": "__command", "value": "file.close"}),
            json!({"field": "__params", "value": {"x": 500, "y": 500}}),
            json!({"field": "__label", "value": "Close"}),
            json!({"fields": [{"field": "width", "value": 30}, {"field": "__command", "value": "file.close"}], "action": "confirm"}),
        ],
    );
    let id = open_dialogs(&app).pop().expect("the parameter dialog").id;
    let r = request(&mut app, &tx, "ui.dialog.set", json!({"field": "width", "value": 30, "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    // The dialog holds its OK for the pump; the OK the pump accepted closes it in the dialog's next pass, which
    // `request`'s bare frames don't draw.
    let (ctx, host) = (app.ui_ctx.clone().expect("a window context"), app.dialogs().expect("the window's dialog host"));
    if host.with(|h| h.held_state(id) == Some(craft::ui::dialog::HeldOk::Accepted) && h.confirm_by_id(&ctx, id)) {
        crate::dialogs::host::pump(&mut app, &ctx);
    }
    assert!(open_dialogs(&app).is_empty() && objects(&app) == 1, "OK ran the dialog's command");
    assert_eq!(first_object(&app), (10.0, 30.0), "with its fixed x and the width set");
}

/// The refusal docs/control-protocol.md and docs/mcp.md (`answer_dialog`) give for a field a dialog does not list.
const CONTROL_UNKNOWN_FIELD: &str = "\"unknown field `<field>`\"";

/// The `__command` and `__params` of a question and of the parameter dialog, sent as docs/control-protocol.md and
/// docs/mcp.md's `answer_dialog` describe, are refused as fields the dialog does not list, alone and with
/// `action: "confirm"`, and OK does not run.
#[test]
fn the_documented_refusal_of_a_command_field_is_unknown_field() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &[CONTROL_UNKNOWN_FIELD]);
    crate::testing::assert_documented("docs/mcp.md", include_str!("../../../../docs/mcp.md"), &[CONTROL_UNKNOWN_FIELD]);
    let (mut app, tx) = controlled();
    let rect = json!({"x": 10, "y": 10, "width": 20, "height": 20});
    crate::dialogs::confirm::ask(&mut app, "Add a rectangle?", "", "shape.rectangle", rect);
    for field in ["__command", "__params"] {
        for set in [json!({"field": field, "value": "file.close"}), json!({"fields": [{"field": field, "value": "file.close"}], "action": "confirm"})]
        {
            let r = request(&mut app, &tx, "ui.dialog.set", set.clone());
            assert_eq!(r["error"], format!("unknown field `{field}`"), "confirm: {set}: {r}");
        }
    }
    assert_eq!(objects(&app), 0, "OK did not run");
    let r = request(&mut app, &tx, "ui.dialog.cancel", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    let fixed = json!({"__params": {"x": 10, "y": 10}, "width": 20, "height": 20}).as_object().cloned().unwrap();
    crate::dialogs::command::open(&mut app, "shape.rectangle", "Rectangle", fixed).unwrap();
    for field in ["__command", "__params"] {
        let set = json!({"fields": [{"field": "width", "value": 30}, {"field": field, "value": "file.close"}], "action": "confirm"});
        let r = request(&mut app, &tx, "ui.dialog.set", set.clone());
        assert_eq!(r["error"], format!("unknown field `{field}`"), "parameter dialog: {set}: {r}");
    }
    assert_eq!(objects(&app), 0, "OK did not run");
}

/// What the install question automation asked says instead of taking an OK.
const ASKED: &str = "Automation asked to install this plug-in. To install it, choose Object › Plug-ins › Install Plug-in… yourself.";

/// The approval module `id` that lists `doc.read`, and its bytes as base64.
fn approval_module(id: &str) -> (Vec<u8>, String) {
    let manifest = format!(r#"{{"id":"{id}","name":"Approval","version":"1","kind":"filter","permissions":["doc.read"]}}"#);
    let bytes = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    let data = vectorcraft_format::base64_encode(&bytes);
    (bytes, data)
}

/// Who asked the install question waiting for an answer.
fn install_origin(app: &VectorcraftApp) -> Option<InstallOrigin> {
    app.pending_plugin_install.as_ref().map(|pending| pending.origin)
}

/// An install question that a control request asked keeps OK disabled in the person's window, even
/// once it was shown for the delay: a person's click, Enter or Space install nothing, and the dialog
/// says to start Install Plug-in…. Cancel still closes it at once.
#[test]
fn a_person_cannot_approve_an_install_question_automation_asked() {
    use super::plugins::{at, click_ok, ok_enabled, waiting, window};
    use egui_kittest::kittest::Queryable;
    let id = "test.ui.approval.asked";
    let (tx, rx) = std::sync::mpsc::channel();
    let app = VectorcraftApp::new(Session::new(), Default::default()).with_control(rx);
    let mut h = window(app);
    let (_, data) = approval_module(id);
    let r = request_drawn(&mut h, &tx, "engine.execute", json!({"command": "ui.installPlugin", "params": {"dataBase64": data}}));
    assert_eq!(r["result"]["approval"], crate::dialogs::plugin::PERSON_MUST_START_INSTALL, "{r}");
    at(&mut h, 10.0);
    at(&mut h, 10.0);
    at(&mut h, 10.6);
    assert!(!ok_enabled(&h), "OK stays disabled past the delay");
    assert!(h.query_by_label(ASKED).is_some(), "the dialog says what to do");
    click_ok(&mut h, 10.7);
    at(&mut h, 10.8);
    assert!(waiting(h.state(), id), "a person's click");
    for (key, time) in [(egui::Key::Enter, 10.9), (egui::Key::Space, 11.0)] {
        h.key_press(key);
        at(&mut h, time);
        assert!(waiting(h.state(), id), "{key:?}");
    }
    let r = request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], false, "a confirm that skips the button: {r}");
    assert!(waiting(h.state(), id));
    h.get_by_label("Cancel").click();
    at(&mut h, 11.1);
    assert!(open_dialogs(h.state()).is_empty() && h.state().pending_plugin_install.is_none(), "Cancel");
    assert!(vectorcraft_plugins::registry::get(id).is_none() && vectorcraft_plugins::registry::granted(id).is_none());
}

/// A question automation asks in place of the one a person asked can't be approved: it keeps
/// automation's origin, though the person's question was shown and ready.
#[test]
fn automation_replacing_a_persons_install_question_does_not_take_its_approval() {
    let (mut app, tx) = controlled();
    let (mine, theirs) = ("test.ui.approval.mine", "test.ui.approval.theirs");
    app.run("ui.installPlugin", json!({"dataBase64": approval_module(mine).1})).unwrap();
    assert_eq!(install_origin(&app), Some(InstallOrigin::Person));
    let install = |data: String| json!({"command": "ui.installPlugin", "params": {"dataBase64": data}});
    let r = request(&mut app, &tx, "engine.execute", install(approval_module(theirs).1));
    assert_eq!(r["result"]["approval"], crate::dialogs::plugin::PERSON_MUST_START_INSTALL, "{r}");
    assert_eq!(install_origin(&app), Some(InstallOrigin::Automation), "the question is automation's");
    // Asked again by automation with the person's file, it is still automation's.
    let r = request(&mut app, &tx, "engine.execute", install(approval_module(mine).1));
    assert_eq!(r["result"]["approval"], crate::dialogs::plugin::PERSON_MUST_START_INSTALL, "{r}");
    assert_eq!(install_origin(&app), Some(InstallOrigin::Automation));
    assert_eq!(request(&mut app, &tx, "ui.dialog.confirm", json!({}))["ok"], false);
    for id in [mine, theirs] {
        assert!(vectorcraft_plugins::registry::get(id).is_none() && vectorcraft_plugins::registry::granted(id).is_none(), "{id}");
    }
}

/// A file a person picks in the file dialog that a control request opened (Install Plug-in… or
/// File › Open with no path) is automation's request: its question can't be approved. The file
/// dialog a person opens asks a question they can approve. A file a person drops is theirs; one the
/// web page's script hands over is automation's.
#[test]
fn a_file_picked_in_a_dialog_automation_opened_stays_automations() {
    use super::plugins::waiting;
    let base = std::env::temp_dir().join(format!("vc-ui-approval-picked-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let picked = "test.ui.approval.picked";
    let wasm = base.join("picked.wasm");
    std::fs::write(&wasm, approval_module(picked).0).unwrap();
    let services = Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), services).with_control(rx);
    let picker = super::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().expect("the picker's window");
    let pick = |app: &mut VectorcraftApp| {
        picker.answer(&[&s(wasm.clone())]);
        super::picks::poll(app, &ctx);
    };
    for command in ["ui.installPlugin", "file.open"] {
        let r = request(&mut app, &tx, "ui.menu.invoke", json!({"command": command, "params": {}}));
        assert!(app.file_dialog_open(), "{command}: {r}");
        pick(&mut app);
        assert!(waiting(&app, picked), "{command}: {:?}", app.ui.status);
        assert_eq!(install_origin(&app), Some(InstallOrigin::Automation), "{command}");
        assert_eq!(request(&mut app, &tx, "ui.dialog.cancel", json!({}))["ok"], true, "{command}");
    }
    let _ = app.run("ui.installPlugin", json!({}));
    assert!(app.file_dialog_open());
    pick(&mut app);
    assert!(waiting(&app, picked));
    assert_eq!(install_origin(&app), Some(InstallOrigin::Person), "the person's file dialog");

    let (dropped, page) = <(crate::services::Inbox, crate::services::Inbox)>::default();
    let services = Services { inbox: Some(dropped.clone()), page_inbox: Some(page.clone()), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    for (inbox, id, origin) in
        [(&dropped, "test.ui.approval.picked.dropped", InstallOrigin::Person), (&page, "test.ui.approval.picked.page", InstallOrigin::Automation)]
    {
        inbox.lock().unwrap().push((format!("{id}.wasm"), approval_module(id).0));
        app.drain_inbox();
        assert!(waiting(&app, id), "{id}");
        assert_eq!(install_origin(&app), Some(origin), "{id}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// Files picked together in the File › Open dialog automation opened stay automation's while they
/// wait their turn: the second plug-in, opened after the first one's question is answered, asks a
/// question that can't be approved either. An unconsumed cancellation and a later read error hold
/// the remaining files until they are settled (#11373).
#[test]
fn files_picked_together_in_a_dialog_automation_opened_stay_automations() {
    use super::plugins::waiting;
    let base = std::env::temp_dir().join(format!("vc-ui-approval-picked-many-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let (first, second) = ("test.ui.approval.many.first", "test.ui.approval.many.second");
    let (one, two) = (base.join("first.wasm"), base.join("second.wasm"));
    std::fs::write(&one, approval_module(first).0).unwrap();
    std::fs::write(&two, approval_module(second).0).unwrap();
    let services = Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), services).with_control(rx);
    let picker = super::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().expect("the picker's window");
    let r = request(&mut app, &tx, "ui.menu.invoke", json!({"command": "file.open", "params": {}}));
    assert!(app.file_dialog_open(), "{r}");
    picker.answer(&[&s(one.clone()), &s(base.join("missing.wasm")), &s(two.clone())]);
    super::picks::poll(&mut app, &ctx);
    // The approval asks about the first file; the later files are still queued.
    assert!(waiting(&app, first));
    assert_eq!(app.opening.queued.len(), 2, "later files wait for the first one's question");
    let question = app.pending_plugin_install.as_ref().unwrap().question.unwrap();
    assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, question)));
    crate::opening::poll(&mut app);
    assert_eq!(app.opening.queued.len(), 2, "the closed approval still waits for its answer to be consumed");
    assert_eq!(app.pending_plugin_install.as_ref().unwrap().question, Some(question));
    crate::dialogs::host::pump(&mut app, &ctx);
    crate::opening::poll(&mut app);
    assert!(app.pending_plugin_install.is_none(), "the canceled request is retired");
    assert_eq!(app.opening.queued.len(), 1, "the failed file's message holds the second plug-in");
    assert!(crate::dialogs::confirm::open_message(&app).is_some_and(|(title, _)| title.contains("missing.wasm")));
    assert_eq!(request(&mut app, &tx, "ui.dialog.cancel", json!({}))["ok"], true);
    crate::opening::poll(&mut app);
    assert!(app.opening.queued.is_empty(), "the remaining file starts after the approval and error are settled");
    assert!(waiting(&app, second), "{:?}", app.ui.status);
    assert_eq!(install_origin(&app), Some(InstallOrigin::Automation), "the file that waited is still automation's");
    let _ = std::fs::remove_dir_all(base);
}

/// Losing the graphics context cancels its install question, including an answer the old host
/// has not delivered. Both completed reads and queued files can then open without installing it.
#[test]
fn replaced_graphics_context_retires_plugin_approvals_and_releases_files() {
    for closed in [false, true] {
        for pump_first in [false, true] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            let ctx = app.ui_ctx.clone().unwrap();
            app.adopt_context(&ctx);
            let id = format!("test.ui.approval.context.{closed}.{pump_first}");
            let (module, _) = approval_module(&id);
            crate::io::open_bytes(&mut app, "approval.wasm", &module, None).unwrap();
            let question = app.pending_plugin_install.as_ref().unwrap().question.unwrap();
            let old_host = app.dialogs().unwrap();
            if closed {
                assert!(old_host.with(|host| host.cancel_by_id(&ctx, question)));
            }
            let bytes = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
            let before = app.session.documents().len();
            crate::opening::queue(&mut app, [("queued.vectorcraft".into(), Some(bytes.clone()))]);
            crate::opening::start(&mut app, "ready.vectorcraft", bytes);
            crate::opening::tests::open_ready(&mut app);
            app.adopt_context(&ctx);
            if !closed {
                crate::dialogs::host::pump(&mut app, &ctx);
            }
            crate::opening::poll(&mut app);
            assert_eq!(app.session.documents().len(), before, "the same context keeps the question or its unconsumed answer");
            assert_eq!(app.pending_plugin_install.as_ref().and_then(|pending| pending.question), Some(question));
            let fresh = crate::testing::ui_context();
            app.adopt_context(&fresh);
            if pump_first {
                crate::dialogs::host::pump(&mut app, &fresh);
                assert!(app.pending_plugin_install.is_none(), "the pump retires the lost question");
            }
            crate::opening::tests::open_ready(&mut app);
            crate::opening::open_queued(&mut app);
            crate::opening::tests::open_ready(&mut app);
            assert_eq!(app.session.documents().len(), before + 2, "context replacement releases completed reads and queued files");
            assert!(app.pending_plugin_install.is_none());
            assert!(vectorcraft_plugins::registry::get(&id).is_none(), "losing the approval never installs the plug-in");
        }
    }
}

/// A `.wasm` that a control request opens by path (`app.open`) asks a question that can't be
/// approved; one the person opens can be.
#[test]
fn a_plugin_automation_opened_by_path_asks_a_question_no_one_approves() {
    let base = std::env::temp_dir().join(format!("vc-ui-approval-open-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let id = "test.ui.approval.opened";
    let wasm = base.join("opened.wasm");
    std::fs::write(&wasm, approval_module(id).0).unwrap();
    let services = Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services).with_control(rx));
    let r = request(&mut app, &tx, "app.open", json!({"path": s(wasm.clone())}));
    assert!(r.get("error").is_none(), "{r}");
    assert!(super::plugins::waiting(&app, id));
    assert_eq!(install_origin(&app), Some(InstallOrigin::Automation));
    assert_eq!(request(&mut app, &tx, "ui.dialog.confirm", json!({}))["ok"], false);
    assert_eq!(request(&mut app, &tx, "ui.dialog.cancel", json!({}))["ok"], true);
    crate::io::open_path(&mut app, &s(wasm.clone())).unwrap();
    assert!(super::plugins::waiting(&app, id));
    assert_eq!(install_origin(&app), Some(InstallOrigin::Person), "the person's open");
    let _ = std::fs::remove_dir_all(base);
}

/// A module that takes the place of another with its id, and asks for nothing else: automation's
/// `replace: true` doesn't skip the question and its question can't be approved. The question a
/// person asked keeps what it installs out of reach of `ui.dialog.set`, refuses a control confirm,
/// and the person's own OK replaces.
#[test]
fn automation_cannot_approve_replacing_a_plugin() {
    use super::plugins::{approve, window};
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Default::default()).with_control(rx);
    let id = "test.ui.approval.replaced";
    let plain = |output: &str| {
        wat::parse_str(vectorcraft_plugins::wat::returning(&format!(r#"{{"id":"{id}","name":"Plain","kind":"filter"}}"#), output)).unwrap()
    };
    let (first, other) = (plain(r#"{"objects":[]}"#), plain(r#"{"objects":[],"error":null}"#));
    let installed = || vectorcraft_plugins::registry::get(id).map(|p| p.hash().to_string());
    let first_hash = vectorcraft_plugins::permissions::sha256_hex(&first);
    let data = vectorcraft_format::base64_encode(&other);
    app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&first)})).unwrap();
    assert_eq!(installed(), Some(first_hash.clone()));
    let mut h = window(app);

    for params in [json!({"dataBase64": data}), json!({"dataBase64": data, "replace": true})] {
        let r = request_drawn(&mut h, &tx, "engine.execute", json!({"command": "ui.installPlugin", "params": params}));
        assert_eq!(r["result"]["pending"], crate::dialogs::plugin::INSTALL_KIND, "{params}: {r}");
        assert_eq!(r["result"]["approval"], crate::dialogs::plugin::PERSON_MUST_START_INSTALL, "{params}: {r}");
        let pending = h.state().pending_plugin_install.as_ref().unwrap();
        assert_eq!(pending.message, "Install “Plain” in place of the plug-in with the same ID?");
        assert_eq!(install_origin(h.state()), Some(InstallOrigin::Automation), "{params}");
        let r = request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({}));
        assert_eq!(r["ok"], false, "{params}: {r}");
        assert_eq!(request_drawn(&mut h, &tx, "ui.dialog.cancel", json!({}))["ok"], true, "{params}");
        assert_eq!(installed(), Some(first_hash.clone()), "{params}");
    }

    // The person's question: a control request can't point its OK at other bytes, nor press it.
    let r = h.state_mut().run("ui.installPlugin", json!({"dataBase64": data})).unwrap();
    assert_eq!(r, json!({"pending": crate::dialogs::plugin::INSTALL_KIND}));
    let evil = vectorcraft_format::base64_encode(&plain(r#"{"objects":[{"name":"x"}]}"#));
    let r = request_drawn(&mut h, &tx, "ui.dialog.set", json!({"fields": [{"field": "__params", "value": {"dataBase64": evil, "replace": true}}]}));
    assert_eq!(r["ok"], false, "{r}");
    let r = request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(installed(), Some(first_hash.clone()));
    approve(&mut h);
    assert_eq!(installed(), Some(vectorcraft_plugins::permissions::sha256_hex(&other)), "the bytes the question showed");
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
    // A module that asks for nothing still installs at once when automation asks.
    let free = "test.ui.approval.free";
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&format!(r#"{{"id":"{free}","name":"Free","kind":"filter"}}"#), "{}")).unwrap();
    let params = json!({"dataBase64": vectorcraft_format::base64_encode(&module)});
    let r = request_drawn(&mut h, &tx, "engine.execute", json!({"command": "ui.installPlugin", "params": params}));
    assert!(r["result"]["pending"].is_null() && open_dialogs(h.state()).is_empty(), "{r}");
    assert!(vectorcraft_plugins::registry::get(free).is_some());
    h.state_mut().run("plugin.remove", json!({"id": free})).unwrap();
}

/// [`request`] for an app the window draws: its passes take the injected input and answer the
/// dialogs, and the reply comes once they have.
fn request_drawn(h: &mut super::plugins::Window, tx: &std::sync::mpsc::Sender<ControlRequest>, method: &str, params: Value) -> Value {
    let ctx = h.ctx.clone();
    let (req, reply) = ControlRequest::new(method, params);
    tx.send(req).unwrap();
    for _ in 0..64 {
        h.state_mut().run_control(&ctx);
        h.step();
        if let Ok(r) = reply.try_recv() {
            return r;
        }
    }
    reply.try_recv().unwrap()
}

/// Keys and pointer input sent through the control path approve nothing at the install approval a
/// person asked for: Enter and Space press nothing with no button focused, and with OK focused they
/// and a `ui.click` on it press it and are refused. `ui.pointer` drives the canvas. A person's click
/// on the same button approves.
#[test]
fn injected_keys_and_pointer_input_cannot_approve_a_plugin_install() {
    use super::plugins::{approve, at, waiting, window};
    use egui_kittest::kittest::{NodeT, Queryable};
    let refusal = "Only the person at the keyboard";
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Default::default()).with_control(rx);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let id = "test.ui.approval.injected";
    let (bytes, data) = approval_module(id);
    let mut h = window(app);
    let r = h.state_mut().run("ui.installPlugin", json!({"dataBase64": data})).unwrap();
    assert_eq!(r, json!({"pending": crate::dialogs::plugin::INSTALL_KIND}), "the person's question");
    // Shown past the delay, so its OK takes input.
    let time = h.input_mut().time.unwrap_or(0.0);
    at(&mut h, time + 1.0);
    at(&mut h, time + 2.0);

    for key in ["Enter", "Space"] {
        assert!(!h.get_by_label("OK").accesskit_node().is_focused(), "no button has the focus yet");
        h.state_mut().ui.status.clear();
        let r = request_drawn(&mut h, &tx, "ui.key", json!({"key": key}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(waiting(h.state(), id), "{key}");
        assert_eq!(h.state().ui.status, "", "{key} presses nothing");
    }

    for key in ["Enter", "Space"] {
        h.get_by_label("OK").focus();
        h.run_steps(2);
        assert!(h.get_by_label("OK").accesskit_node().is_focused());
        h.state_mut().ui.status.clear();
        let r = request_drawn(&mut h, &tx, "ui.key", json!({"key": key}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(waiting(h.state(), id), "{key} on a focused OK");
        assert!(h.state().ui.status.contains(refusal), "{key} pressed OK and was refused: {:?}", h.state().ui.status);
    }

    let at_ok = h.get_by_label("OK").rect().center();
    h.state_mut().ui.status.clear();
    let r = request_drawn(&mut h, &tx, "ui.click", json!({"x": at_ok.x, "y": at_ok.y}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(waiting(h.state(), id), "ui.click");
    assert!(h.state().ui.status.contains(refusal), "ui.click pressed OK and was refused: {:?}", h.state().ui.status);

    let events = json!([{"kind": "down", "x": at_ok.x, "y": at_ok.y}, {"kind": "up", "x": at_ok.x, "y": at_ok.y}]);
    let r = request_drawn(&mut h, &tx, "ui.pointer", json!({"events": events}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(waiting(h.state(), id), "ui.pointer");

    approve(&mut h);
    assert!(open_dialogs(h.state()).is_empty(), "{:?}", h.state().ui.status);
    assert_eq!(vectorcraft_plugins::registry::granted(id).map(|g| g.hash), Some(vectorcraft_plugins::permissions::sha256_hex(&bytes)));
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Automation neither chooses files for a plug-in nor runs it with the ones a person chose: a click
/// it injects on Choose File… opens no file dialog, a value it sets names no file, and its confirm
/// and its click on OK are refused, which leaves the dialog and the files to the person. The
/// person's own OK runs the filter with them.
#[test]
fn automation_neither_chooses_a_plugins_files_nor_runs_it_with_them() {
    use super::plugins::{at, window};
    use egui_kittest::kittest::Queryable;
    let refusal = "Only the person at the keyboard";
    let output = r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
    let file = std::env::temp_dir().join(format!("vc-ui-automation-files-{}.json", std::process::id()));
    std::fs::write(&file, output).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Default::default()).with_control(rx);
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let id = "test.ui.files.automation";
    let grant = json!(["doc.read", "doc.write", "files.read"]);
    let manifest = format!(
        r#"{{"id":"{id}","name":"Reader","kind":"filter","api":8,"permissions":{grant},"params":{{"art":{{"type":"file","label":"Art"}}}}}}"#
    );
    let wasm = wat::parse_str(vectorcraft_plugins::wat::returning_file(&manifest, "", 4096, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    let mut h = window(app);
    let picker = super::picks::scripted(h.state_mut());
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    // A whole frame of the window: the app's pass, then the pump of the dialogs' answers.
    let frame = |h: &mut super::plugins::Window| {
        let time = h.input_mut().time.unwrap_or(0.0) + 1.0;
        at(h, time);
        let ctx = h.ctx.clone();
        crate::dialogs::host::pump(h.state_mut(), &ctx);
    };
    frame(&mut h);
    frame(&mut h);

    let choose = h.get_by_label("Choose File…").rect().center();
    request_drawn(&mut h, &tx, "ui.click", json!({"x": choose.x, "y": choose.y}));
    assert!(picker.requests().is_empty(), "no file dialog opens for an injected click");
    assert!(h.state().ui.status.contains(refusal), "{:?}", h.state().ui.status);
    let r = request_drawn(&mut h, &tx, "ui.dialog.set", json!({"field": "art", "value": [s(file.clone())]}));
    assert_eq!(r["ok"], false, "{r}");

    h.get_by_label("Choose File…").click();
    frame(&mut h);
    frame(&mut h);
    assert_eq!(picker.requests().len(), 1, "the person's own click");
    picker.answer(&[&s(file.clone())]);
    crate::file_asks::poll(h.state_mut());
    frame(&mut h);
    assert_eq!(dialog_fields(h.state()).unwrap()["art"], json!([file.file_name().unwrap().to_string_lossy()]));

    request_drawn(&mut h, &tx, "ui.dialog.confirm", json!({}));
    assert_eq!((objects(h.state()), open_dialogs(h.state()).len()), (0, 1), "a confirm runs nothing");
    let ok = h.get_by_label("OK").rect().center();
    request_drawn(&mut h, &tx, "ui.click", json!({"x": ok.x, "y": ok.y}));
    assert_eq!((objects(h.state()), open_dialogs(h.state()).len()), (0, 1), "an injected click on OK runs nothing");

    h.get_by_label("OK").click();
    frame(&mut h);
    frame(&mut h);
    assert_eq!((objects(h.state()), open_dialogs(h.state()).len()), (1, 0), "{:?}", h.state().ui.status);
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
    let _ = std::fs::remove_file(&file);
}

/// Runs `command` with `params` as a control request.
fn execute(app: &mut VectorcraftApp, tx: &std::sync::mpsc::Sender<ControlRequest>, command: &str, params: Value) -> Value {
    request(app, tx, "engine.execute", json!({"command": command, "params": params}))
}

/// A square whose left edge is at `x`, as `shape.rectangle` takes it.
fn square(x: u32) -> Value {
    json!({"x": x, "y": 10, "width": 20, "height": 20})
}

/// How many steps Undo can take back in the active document.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// The undo group that a control client began with an owner ends a minute after the last request, and its edits stay one
/// undo step. A group that was begun without an owner stays open.
#[test]
fn an_undo_group_with_an_owner_ends_a_minute_after_the_last_request() {
    for (begin, queued, steps) in
        [(json!({"owner": "client"}), false, 2), (json!({"owner": "client"}), true, 2), (json!({"label": "Mine"}), false, 1)]
    {
        let (mut app, tx) = controlled();
        let ctx = app.ui_ctx().clone().expect("the app's window");
        let before = undo_steps(&app);
        app.now_override = Some(0.0);
        execute(&mut app, &tx, "edit.undoGroup.begin", begin.clone());
        // Each request starts the minute again.
        app.now_override = Some(50.0);
        execute(&mut app, &tx, "shape.rectangle", square(10));
        app.now_override = Some(109.0);
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), begin["owner"].as_str(), "{begin}: 59 seconds after the last request");
        app.now_override = Some(110.0);
        if queued {
            let r = execute(&mut app, &tx, "shape.rectangle", square(40));
            assert_eq!(r["ok"], true, "{r}");
        } else {
            app.run_control(&ctx);
            app.run("shape.rectangle", square(40)).unwrap();
        }
        assert_eq!(app.session.undo_group_owner(), None, "{begin}");
        app.run("edit.undoGroup.end", json!({})).unwrap();
        assert_eq!(undo_steps(&app) - before, steps, "{begin}");
    }
}

/// A control request that begins an undo group for another owner ends the group that an earlier owner left open once no
/// request ran for ten seconds. Until then the earlier owner's batch may still run, and its group stays open. A begin that
/// is refused, one that only asks about a step, and one for the owner of the open group leave it open too.
#[test]
fn a_begin_for_another_owner_ends_the_undo_group_that_was_left_open() {
    let (mut app, tx) = controlled();
    let before = undo_steps(&app);
    for (now, begin, began, owner) in [
        (0.0, json!({"owner": "a"}), json!(true), "a"),
        (9.0, json!({"owner": "b"}), json!(false), "a"),
        (19.0, json!({"owner": "b", "label": ""}), Value::Null, "a"),
        (29.0, json!({"owner": "a"}), json!(false), "a"),
        (39.0, json!({"joined": 1}), json!(false), "a"),
        (49.0, json!({"owner": "b"}), json!(true), "b"),
    ] {
        app.now_override = Some(now);
        let r = execute(&mut app, &tx, "edit.undoGroup.begin", begin);
        assert_eq!((&r["result"]["began"], app.session.undo_group_owner()), (&began, Some(owner)), "{now}: {r}");
        let r = execute(&mut app, &tx, "shape.rectangle", square(10));
        assert_eq!(r["ok"], true, "{now}: {r}");
    }
    let r = execute(&mut app, &tx, "edit.undoGroup.end", json!({"owner": "b"}));
    assert_eq!(r["result"]["ended"], true, "{r}");
    assert_eq!(undo_steps(&app), before + 2, "the squares of each group are an undo step");
}

/// The times in which a control client counts as idle go by when a request arrived, and not by when the app reads it. A
/// request that arrived in time runs in the open undo group, and the begin of another owner leaves that group open.
#[test]
fn a_request_that_waited_in_the_queue_counts_from_its_arrival() {
    // The group of `a` is last used at 0 seconds, and each request is read at 68 seconds, before its deadline.
    for (arrived, command, params, owner) in [
        (59.0, "shape.rectangle", square(40), Some("a")),
        (60.0, "shape.rectangle", square(40), None),
        (9.0, "edit.undoGroup.begin", json!({"owner": "b"}), Some("a")),
        (10.0, "edit.undoGroup.begin", json!({"owner": "b"}), Some("b")),
        (60.0, "edit.undoGroup.begin", json!({"owner": "b"}), Some("b")),
    ] {
        let case = format!("{command} that arrived at {arrived}");
        let (mut app, tx) = controlled();
        let ctx = app.ui_ctx().clone().expect("the app's window");
        app.now_override = Some(0.0);
        execute(&mut app, &tx, "edit.undoGroup.begin", json!({"owner": "a"}));
        app.now_override = Some(arrived);
        let (mut req, reply) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
        req.deadline = Some(app.instant() + craft::automation::control::REPLY_DEADLINE);
        tx.send(req).unwrap();
        app.now_override = Some(68.0);
        app.run_control(&ctx);
        let r = reply.try_recv().expect("the request has its reply");
        assert_eq!(r["ok"], true, "{case}: {r}");
        assert_eq!(app.session.undo_group_owner(), owner, "{case}");
    }
}

/// A request that waits for a frame counts as idle time what passed before it arrived. The wait itself neither hides that
/// time nor adds to it, also for a request without a deadline, and the next request that waits counts from the one that ran
/// before it.
#[test]
fn a_request_that_waits_for_a_frame_counts_the_idle_time_before_it() {
    let begin = ("edit.undoGroup.begin", json!({"owner": "b"}));
    let draw = ("shape.rectangle", square(40));
    // The group of `a` is last used at 0 seconds. Each request arrives and waits at its first time and runs at its second.
    for (requests, owner) in [
        (vec![(20.0, 25.0, &begin)], Some("b")),
        (vec![(10.0, 11.0, &begin)], Some("b")),
        (vec![(9.0, 24.0, &begin)], Some("a")),
        (vec![(60.0, 65.0, &draw)], None),
        (vec![(59.0, 70.0, &draw)], Some("a")),
        (vec![(9.0, 15.0, &draw), (24.0, 30.0, &begin)], Some("a")),
        (vec![(9.0, 15.0, &draw), (25.0, 30.0, &begin)], Some("b")),
    ] {
        for deadline in [true, false] {
            let case = format!("{requests:?}, deadline: {deadline}");
            let (mut app, tx) = controlled();
            let ctx = app.ui_ctx().clone().expect("the app's window");
            app.now_override = Some(0.0);
            execute(&mut app, &tx, "edit.undoGroup.begin", json!({"owner": "a"}));
            for (arrived, run, (command, params)) in &requests {
                app.now_override = Some(*arrived);
                let (mut req, reply) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
                req.deadline = deadline.then(|| app.instant() + craft::automation::control::REPLY_DEADLINE);
                tx.send(req).unwrap();
                app.menus.set_behind(true);
                app.run_control(&ctx);
                assert!(reply.try_recv().is_err(), "{case}: the request waits for a frame");
                assert_eq!(app.session.undo_group_owner(), Some("a"), "{case}: the group stays open during the wait");
                app.menus.set_behind(false);
                app.now_override = Some(*run);
                app.run_control(&ctx);
                let r = reply.try_recv().expect("the request has its reply");
                assert_eq!(r["ok"], true, "{case}: {r}");
            }
            assert_eq!(app.session.undo_group_owner(), owner, "{case}");
        }
    }
}

/// A begin of another owner that arrives while the user drags a value in the undo group, and runs once the drag is over,
/// joins the group: the drag kept it in use when the begin arrived.
#[test]
fn a_begin_that_waits_during_a_drag_leaves_the_undo_group_open() {
    for (drags, owner) in [(true, "a"), (false, "b")] {
        let (mut app, tx) = controlled();
        let ctx = app.ui_ctx().clone().expect("the app's window");
        app.now_override = Some(0.0);
        execute(&mut app, &tx, "edit.undoGroup.begin", json!({"owner": "a"}));
        let scope = drags.then(|| app.session.begin_undo_scope().unwrap());
        app.now_override = Some(20.0);
        let (req, reply) = ControlRequest::new("engine.execute", json!({"command": "edit.undoGroup.begin", "params": {"owner": "b"}}));
        tx.send(req).unwrap();
        app.menus.set_behind(true);
        app.run_control(&ctx);
        assert!(reply.try_recv().is_err(), "drags: {drags}: the begin waits for a frame");
        if let Some(scope) = scope {
            app.session.end_undo_scope(scope, false);
        }
        app.menus.set_behind(false);
        app.now_override = Some(21.0);
        app.run_control(&ctx);
        let r = reply.try_recv().expect("the begin has its reply");
        assert_eq!((&r["result"]["began"], app.session.undo_group_owner()), (&json!(!drags), Some(owner)), "drags: {drags}: {r}");
    }
}

/// While the user drags a value in the undo group of a control client, neither a minute without a request nor a request that
/// ran past its deadline ends the group, so a cancel of the drag still takes its edits back. The group ends a minute later.
#[test]
fn an_undo_group_stays_open_while_a_value_is_dragged_in_it() {
    for late in [false, true] {
        let (mut app, _tx) = controlled();
        let ctx = app.ui_ctx().clone().expect("the app's window");
        app.now_override = Some(0.0);
        app.run("edit.undoGroup.begin", json!({"owner": "client"})).unwrap();
        app.run_control(&ctx);
        let nodes = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node_count();
        let before = nodes(&app);
        // What a drag in a panel opens.
        let scope = app.session.begin_undo_scope().unwrap();
        app.run("shape.rectangle", square(10)).unwrap();
        assert_eq!(nodes(&app), before + 1, "late: {late}");
        app.now_override = Some(60.0);
        if late {
            let (req, _reply) = ControlRequest::new("engine.execute", json!({}));
            let req = req.with_deadline();
            let deadline = req.deadline.expect("the request has a deadline");
            app.settle_control(req, Reply::Done(json!({"ok": true})), None, 0.0, deadline);
        }
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), Some("client"), "late: {late}");
        app.session.end_undo_scope(scope, true);
        assert_eq!(nodes(&app), before, "late: {late}: the canceled drag leaves no square");
        app.now_override = Some(120.0);
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), None, "late: {late}");
    }
}

/// Keys and pointer moves that a control request queued and that no pass has taken yet keep the undo group of a control client
/// open, because the edits that they make belong to it. The group ends a minute after the last one.
#[test]
fn an_undo_group_stays_open_while_queued_input_waits() {
    let (mut app, _tx) = controlled();
    let ctx = app.ui_ctx().clone().expect("the app's window");
    app.now_override = Some(0.0);
    app.run("edit.undoGroup.begin", json!({"owner": "client"})).unwrap();
    app.run_control(&ctx);
    let host = craft::ui::runtime::windows::WindowHost::of(&ctx);
    host.inject_move(egui::ViewportId::ROOT, egui::pos2(20.0, 20.0), Default::default(), 0.0);
    for now in [60.0, 150.0] {
        app.now_override = Some(now);
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), Some("client"), "{now}: the move waits");
    }
    // Another client's begin does not end the group while the move waits, also ten seconds after the last request.
    app.now_override = Some(160.0);
    let begun = app.run_for_client("edit.undoGroup.begin", json!({"owner": "other"})).unwrap();
    assert_eq!((&begun["began"], app.session.undo_group_owner()), (&json!(false), Some("client")), "{begun}");
    host.end_injection();
    for (now, owner) in [(209.0, Some("client")), (210.0, None)] {
        app.now_override = Some(now);
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), owner, "{now}: no input waits");
    }
}

/// A request that runs past its deadline ends the undo group with an owner, because its client got an error in place of the
/// reply. A request that ends in time leaves the group open.
#[test]
fn a_request_that_runs_past_its_deadline_ends_the_undo_group_with_an_owner() {
    let (mut app, _tx) = controlled();
    app.run("edit.undoGroup.begin", json!({"owner": "client"})).unwrap();
    let second = std::time::Duration::from_secs(1);
    for (late, owner) in [(false, Some("client")), (true, None)] {
        let (req, _reply) = ControlRequest::new("engine.execute", json!({}));
        let req = req.with_deadline();
        let deadline = req.deadline.expect("the request has a deadline");
        let now = if late { deadline + second } else { deadline - second };
        app.settle_control(req, Reply::Done(json!({"ok": true})), None, 0.0, now);
        assert_eq!(app.session.undo_group_owner(), owner, "late: {late}");
    }
}
