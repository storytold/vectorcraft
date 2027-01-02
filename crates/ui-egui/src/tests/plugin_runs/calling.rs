//! A filter that calls commands on a thread of its own: the session holds the documents while it runs, and the frames
//! make its command calls.

use craft::host::InlineJobs;
use craft::ui::shell::embed::CloseDecision;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::EngineError;

use super::*;
use crate::background;

/// An app in which the run of filter `id`, which calls commands, holds the documents. Its thread starts once the test
/// runs the jobs.
fn holding(id: &str) -> (VectorcraftApp, Arc<ManualJobs>) {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    hold_documents(&mut app, id);
    (app, jobs)
}

/// Installs filter `id`, which calls commands, and starts its run, which then holds the documents.
pub(super) fn hold_documents(app: &mut VectorcraftApp, id: &str) {
    install_caller(app, id, TRIANGLE);
    plugin_runs::start(app, json!({"id": id})).unwrap();
    assert!(plugin_runs::holds_documents(app));
}

/// Starts a script that runs until [`stop_script`] ends it.
pub(super) fn run_script(app: &mut VectorcraftApp) {
    app.session.prefs.show_external_script_warning = false;
    crate::menus::run_ui_command(app, "ui.runScript", &json!({"source": "while (true) {}"})).unwrap().unwrap();
    assert!(app.session.script_running());
}

pub(super) fn stop_script(app: &mut VectorcraftApp) {
    app.run("script.stop", json!({})).unwrap();
    while app.session.script_running() {
        crate::script_runs::poll(app);
    }
}

/// An app, at time 0, whose document is being saved on a thread that never starts.
fn saving() -> (VectorcraftApp, egui::Context) {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    crate::testing::background::with_jobs(&mut app, jobs);
    app.now_override = Some(0.0);
    app.services.write_shared = Some(Arc::new(|_, _| Ok(())));
    assert_eq!(app.run("file.save", json!({"path": "/docs/held.vectorcraft"})).unwrap()["background"], true);
    let ctx = app.ui_ctx.clone().unwrap();
    (app, ctx)
}

/// The undo steps of the document.
fn steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// The command calls of a filter and its output are one undo step.
#[test]
fn the_calls_and_the_output_are_one_undo_step() {
    let mut app = app();
    let id = "test.ui.calling.step";
    install_caller(&mut app, id, r#"{"objects":[]}"#);
    let rect = |app: &mut VectorcraftApp, x: f64| {
        let made = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    };
    let (given, other) = (rect(&mut app, 10.0), rect(&mut app, 40.0));
    app.run("select.set", json!({"ids": [given.0]})).unwrap();
    let before = steps(&app);
    plugin_runs::start(&mut app, json!({"id": id})).unwrap();
    assert!(plugin_runs::holds_documents(&app));
    finish_runs(&mut app);
    assert!(!app.session.plugin_calls_open());
    assert_eq!(steps(&app), before + 1, "{}", app.ui.status);
    let doc = &app.session.doc().unwrap().doc;
    assert!(doc.node(given).is_none() && doc.node(other).is_some(), "the output takes the place of the object it was given");
}

/// A run whose output is refused fails: what its commands drew is taken back with their undo step and the selection they
/// made, and the documents are free.
#[test]
fn a_refused_output_takes_back_what_the_commands_drew() {
    let mut app = app();
    let id = "test.ui.calling.refused";
    install_calling(&mut app, id, "shape.rectangle", r#"{"x":0,"y":0,"width":5,"height":5}"#, r#"{"objects":5}"#);
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 10, "height": 10})).unwrap();
    let (before, rollbacks) = (state(&app), app.session.doc().unwrap().rollbacks);
    plugin_runs::start(&mut app, json!({"id": id})).unwrap();
    finish_runs(&mut app);
    assert!(!app.session.plugin_calls_open());
    let status = &app.ui.status;
    assert!(status.starts_with(&format!("“Test {id}” failed: ")) && status.contains("plug-in output"), "{status}");
    assert!(app.session.doc().unwrap().rollbacks > rollbacks, "the command drew its rectangle");
    assert_eq!(state(&app), before);
}

/// Cancel frees the documents at once, also while the filter's thread has not answered, and what the thread does later
/// changes nothing.
#[test]
fn cancel_frees_the_documents_before_the_thread_ends() {
    let id = "test.ui.calling.cancel";
    let (mut app, jobs) = holding(id);
    let busy = EngineError::PluginBusy.to_string();
    assert_eq!(plugin_runs::start(&mut app, json!({"id": id})), Err(busy), "a second run");
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap(), json!({"cancelled": 1}));
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    assert_eq!(app.ui.status, EngineError::Cancelled.to_string());
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let (doc, before) = (app.session.doc().unwrap().doc.clone(), steps(&app));
    assert_eq!(jobs.run_all(), 1);
    app.poll_finished_work();
    assert_eq!(app.session.doc().unwrap().doc, doc);
    assert_eq!(steps(&app), before);
}

/// The output of another filter waits while a run holds the documents, and then applies as an undo step of its own.
#[test]
fn a_finished_filter_waits_for_the_run_that_holds_the_documents() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let (plain, caller) = ("test.ui.calling.plain", "test.ui.calling.holder");
    install(&mut app, plain, 1, "{}");
    install_caller(&mut app, caller, TRIANGLE);
    let before = steps(&app);
    plugin_runs::start(&mut app, json!({"id": plain, "ids": []})).unwrap();
    assert_eq!(jobs.run_all(), 1);
    plugin_runs::start(&mut app, json!({"id": caller, "ids": []})).unwrap();
    // The second frame finds the output the first one kept.
    for _ in 0..2 {
        plugin_runs::poll(&mut app);
        assert_eq!(app.plugin_runs.running.len(), 2, "{}", app.ui.status);
    }
    // `plugin.cancelRuns` would end the other run too.
    app.plugin_runs.running[1].progress.cancel();
    for _ in 0..2 {
        plugin_runs::poll(&mut app);
    }
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    assert_eq!(steps(&app), before + 1, "{}", app.ui.status);
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, format!("Test {plain}"));
}

/// Other work that ended off the UI thread waits while a run holds the documents, and changes them after it: a run that
/// is canceled puts them back as they were.
#[test]
fn other_finished_work_waits_for_the_run_that_holds_the_documents() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    crate::testing::background::with_jobs(&mut app, jobs.clone());
    let id = "test.ui.calling.work";
    install_caller(&mut app, id, TRIANGLE);
    let before = steps(&app);
    background::look_up(&mut app, "test-look-up", Box::new(|_| {}), || {
        Box::new(|app: &mut VectorcraftApp| {
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
        })
    });
    plugin_runs::start(&mut app, json!({"id": id})).unwrap();
    assert!(jobs.run_next(), "the look-up ends before the filter's thread starts");
    app.poll_finished_work();
    assert!(plugin_runs::holds_documents(&app));
    assert_eq!(steps(&app), before);
    app.run("plugin.cancelRuns", json!({})).unwrap();
    app.poll_finished_work();
    assert_eq!(steps(&app), before + 1, "{}", app.ui.status);
}

/// A filter that waits for type to be laid out holds the documents and shows Cancel once it starts.
#[test]
fn a_waiting_filter_holds_the_documents_once_it_starts() {
    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    let id = "test.ui.calling.layout";
    install_caller(&mut app, id, TRIANGLE);
    app.run("text.create", json!({"x": 20, "y": 120, "text": "Type"})).unwrap();
    hold_type_layout(&mut app);
    plugin_runs::start(&mut app, json!({"id": id, "ids": []})).unwrap();
    assert_still_waits(&mut app, &jobs, "started");
    assert!(!app.session.plugin_calls_open());
    assert_eq!(app.run("plugin.hideRuns", json!({})).unwrap(), json!({"hidden": 1}));
    app.select_tool("selection");
    plugin_runs::poll(&mut app);
    assert!(plugin_runs::holds_documents(&app), "{}", app.ui.status);
    assert_eq!(jobs.waiting(), 1);
    let shown = plugin_runs::shown(&app).unwrap();
    assert_eq!(shown.cancel, "plugin.cancelRuns");
    assert!(shown.hide.is_none());
    assert_eq!(plugin_runs::inspect(&app)[0]["hidden"], false);
    app.run("plugin.cancelRuns", json!({})).unwrap();
}

/// Of two filters that wait for type to be laid out, the second starts once the first no longer holds the documents.
#[test]
fn a_second_filter_waits_for_the_first_to_release_the_documents() {
    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    let (first, second) = ("test.ui.calling.layout.first", "test.ui.calling.layout.second");
    install_caller(&mut app, first, TRIANGLE);
    install_caller(&mut app, second, TRIANGLE);
    app.run("text.create", json!({"x": 20, "y": 120, "text": "Type"})).unwrap();
    hold_type_layout(&mut app);
    for id in [first, second] {
        plugin_runs::start(&mut app, json!({"id": id, "ids": []})).unwrap();
    }
    let runs = plugin_runs::inspect(&app);
    assert_eq!(runs.as_array().unwrap().len(), 2);
    assert_eq!(runs[0]["waitsForFonts"], true);
    assert_eq!(runs[1]["waitsForFonts"], true);
    assert_eq!(jobs.waiting(), 0);

    app.select_tool("selection");
    plugin_runs::poll(&mut app);
    let runs = plugin_runs::inspect(&app);
    assert_eq!(runs.as_array().unwrap().len(), 2);
    assert_eq!(runs[0]["plugin"], first);
    assert_eq!(runs[0]["holdsDocuments"], true);
    assert_eq!(runs[0]["waitsForFonts"], false);
    assert_eq!(runs[1]["plugin"], second);
    assert_eq!(runs[1]["holdsDocuments"], false);
    assert_eq!(runs[1]["waitsForFonts"], true);
    assert_eq!(jobs.waiting(), 1);

    app.plugin_runs.running[0].progress.cancel();
    plugin_runs::poll(&mut app);
    let runs = plugin_runs::inspect(&app);
    assert_eq!(runs.as_array().unwrap().len(), 1);
    assert_eq!(runs[0]["plugin"], second);
    assert_eq!(runs[0]["holdsDocuments"], true);
    assert_eq!(runs[0]["waitsForFonts"], false);
    assert_eq!(jobs.waiting(), 2);
    app.run("plugin.cancelRuns", json!({})).unwrap();
}

/// While a script runs, a filter that calls commands is refused: nothing starts, and the script goes on.
#[test]
fn a_filter_that_calls_commands_does_not_start_while_a_script_runs() {
    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    let id = "test.ui.calling.script";
    install_caller(&mut app, id, TRIANGLE);
    run_script(&mut app);
    let before = steps(&app);
    assert_eq!(plugin_runs::start(&mut app, json!({"id": id})), Err(EngineError::Busy.to_string()));
    assert!(app.session.script_running() && !app.session.plugin_calls_open());
    assert_eq!((app.plugin_runs.running.len(), jobs.waiting(), steps(&app)), (0, 0, before));
    stop_script(&mut app);
}

/// The window stays open while a run holds the documents, and the status bar says why.
#[test]
fn the_window_does_not_close_while_a_run_holds_the_documents() {
    let (mut app, _jobs) = holding("test.ui.calling.close");
    assert_eq!(app.close_decision(), CloseDecision::Hold);
    assert_eq!(app.ui.status, EngineError::PluginBusy.to_string());
    app.run("plugin.cancelRuns", json!({})).unwrap();
    assert_eq!(app.close_decision(), CloseDecision::Close);
}

/// At the end of the session, and when an installer asks the app to close, a run that holds the documents ends first. The
/// recovery copies hold its document as it was before the run, and the other document with its SVG Source draft. What the
/// filter's thread does later changes nothing.
#[test]
fn the_end_of_the_session_takes_back_what_a_run_did_before_it_writes_the_copies() {
    use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore as _};
    for closes in [true, false] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        let store = Arc::new(MemoryStore::default());
        app.session.recovery.set_store(store.clone());
        app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
        crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let rect = json!({"x": 0, "y": 0, "width": 5, "height": 5});
        app.run("shape.rectangle", rect.clone()).unwrap();
        let (before, front) = (state(&app), app.session.doc().unwrap().uid);
        let id = "test.ui.calling.session";
        install_calling(&mut app, id, "shape.rectangle", "{}", TRIANGLE);
        plugin_runs::start(&mut app, json!({"id": id})).unwrap();
        assert!(plugin_runs::holds_documents(&app), "closes: {closes}");
        app.session.plugin_call("shape.rectangle", &rect).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.node_count(), before.0.node_count() + 1, "closes: {closes}: the run drew");

        app.session_ends(closes);
        assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open(), "closes: {closes}");
        assert_eq!((app.session.doc().unwrap().uid, app.quits()), (front, closes));
        assert_eq!(state(&app), before, "closes: {closes}");
        let names = store.list().unwrap();
        let copies = names.iter().filter(|n| n.ends_with(".vectorcraft")).map(|n| vectorcraft_format::load(&store.read(n).unwrap()).unwrap());
        let (drafted, others): (Vec<_>, Vec<_>) = copies.partition(|doc| vectorcraft_svg::source::project(doc).source.contains("L70 10"));
        let others: Vec<_> = others.iter().map(|doc| doc.node_count()).collect();
        assert_eq!((drafted.len(), others), (1, vec![before.0.node_count()]), "closes: {closes}");

        assert_eq!(jobs.run_all(), 1, "closes: {closes}");
        app.poll_finished_work();
        assert_eq!(state(&app), before, "closes: {closes}: after the thread");
    }
}

/// An app whose document has a path and an SVG Source draft that moves the path's end, with a run that holds the document
/// and has drawn in it → also the document's node count before the run.
fn drawing_over_a_draft(id: &str) -> (VectorcraftApp, Arc<ManualJobs>, usize) {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let nodes = app.session.doc().unwrap().doc.node_count();
    install_calling(&mut app, id, "shape.rectangle", "{}", TRIANGLE);
    plugin_runs::start(&mut app, json!({"id": id})).unwrap();
    assert!(plugin_runs::holds_documents(&app));
    app.session.plugin_call("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.node_count(), nodes + 1, "the run drew");
    (app, jobs, nodes)
}

/// The recovery copy of the document that a run changed holds the document's SVG Source draft, without what the run drew.
#[test]
fn the_end_of_the_session_keeps_the_draft_of_the_document_that_a_run_changed() {
    use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore as _};
    for closes in [true, false] {
        let (mut app, _jobs, nodes) = drawing_over_a_draft("test.ui.calling.sessiondraft");
        let store = Arc::new(MemoryStore::default());
        app.session.recovery.set_store(store.clone());

        app.session_ends(closes);
        assert_eq!(app.quits(), closes);
        let names = store.list().unwrap();
        let copies = names.iter().filter(|n| n.ends_with(".vectorcraft")).map(|n| vectorcraft_format::load(&store.read(n).unwrap()).unwrap());
        let copies: Vec<_> = copies.map(|doc| (vectorcraft_svg::source::project(&doc).source.contains("L70 10"), doc.node_count())).collect();
        assert_eq!(copies, [(true, nodes)], "closes: {closes}");
    }
}

/// An SVG Source draft typed before a run still applies to its document after the run is canceled.
#[test]
fn a_canceled_run_leaves_the_draft_of_its_document() {
    let (mut app, _jobs, nodes) = drawing_over_a_draft("test.ui.calling.canceldraft");
    app.run("plugin.cancelRuns", json!({})).unwrap();
    plugin_runs::poll(&mut app);
    assert!(!plugin_runs::holds_documents(&app));
    assert_eq!(crate::panels::svg_source::prepare_for_save(&mut app, |_| Ok(())).unwrap(), None);
    let doc = &app.session.doc().unwrap().doc;
    assert_eq!((vectorcraft_svg::source::project(doc).source.contains("L70 10"), doc.node_count()), (true, nodes));
}

/// Only the run that holds the documents ends when they are released. The output of another run still applies.
#[test]
fn releasing_the_documents_leaves_the_other_runs() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let (plain, caller) = ("test.ui.calling.stays", "test.ui.calling.released");
    install(&mut app, plain, 1, "{}");
    install_caller(&mut app, caller, TRIANGLE);
    let before = steps(&app);
    plugin_runs::start(&mut app, json!({"id": plain, "ids": []})).unwrap();
    plugin_runs::release_documents(&mut app);
    assert_eq!(app.plugin_runs.running.len(), 1, "no run holds the documents");
    plugin_runs::start(&mut app, json!({"id": caller, "ids": []})).unwrap();
    assert!(plugin_runs::holds_documents(&app));
    plugin_runs::release_documents(&mut app);
    assert!(!app.session.plugin_calls_open());
    assert_eq!(app.plugin_runs.running.len(), 1);
    assert_eq!(jobs.run_all(), 2);
    finish_runs(&mut app);
    assert_eq!(steps(&app), before + 1, "{}", app.ui.status);
}

/// Another document or view does not come to the front while a run holds the documents, and the status bar says why.
#[test]
fn the_current_view_stays_while_a_run_holds_the_documents() {
    use crate::doc_windows::{current, show_window};

    let mut app = crate::testing::windowed(app());
    let _jobs = hold_jobs(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    let front = (1, 2);
    assert_eq!(current(&app), Some(front));
    hold_documents(&mut app, "test.ui.calling.view");

    for window in [(0, 1), (1, 1)] {
        app.ui.status.clear();
        show_window(&mut app, window);
        assert_eq!(current(&app), Some(front));
        assert!(plugin_runs::holds_documents(&app));
        assert!(app.session.in_interaction());
        assert_eq!(app.ui.status, EngineError::PluginBusy.to_string());
    }
    app.ui.status.clear();
    show_window(&mut app, front);
    assert!(app.ui.status.is_empty());
    assert!(plugin_runs::holds_documents(&app) && app.session.in_interaction());

    app.run("plugin.cancelRuns", json!({})).unwrap();
    show_window(&mut app, (0, 1));
    assert_eq!(current(&app), Some((0, 1)));
}

/// Another document does not close while a run holds the documents. Once the run has ended, closing it asks to save it.
#[test]
fn another_document_does_not_close_while_a_run_holds_the_documents() {
    use craft::ui::dialog::HostedUnsavedChangesDialog;

    let mut app = crate::testing::windowed(app());
    let _jobs = hold_jobs(&mut app);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let front = crate::doc_windows::current(&app);
    assert_eq!(front, Some((1, 1)));
    hold_documents(&mut app, "test.ui.calling.closetab");

    assert_eq!(crate::doc_windows::close_window(&mut app, (0, 1)), Err(EngineError::PluginBusy.to_string()));
    assert!(none_open(&app));
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(crate::doc_windows::current(&app), front);
    assert!(plugin_runs::holds_documents(&app) && app.session.in_interaction());

    app.run("plugin.cancelRuns", json!({})).unwrap();
    crate::doc_windows::close_window(&mut app, (0, 1)).unwrap();
    assert!(app.dialogs().unwrap().with(|h| h.is_open::<HostedUnsavedChangesDialog>()));
}

/// Files dropped on a canvas or elsewhere are refused while a run holds the documents: nothing is placed, opened or
/// asked, and the status bar says why. A text file dropped after the run opens its import options.
#[test]
fn a_drop_is_refused_while_a_run_holds_the_documents() {
    use crate::place::{DropAt, DropFile, DropTarget};

    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    app.placing.off_the_ui_thread = true;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    hold_documents(&mut app, "test.ui.calling.drop");
    let docs = app.session.documents();
    let before = [docs[0].doc.clone(), docs[1].doc.clone()];
    let at = craft_geom::Point::new(20.0, 20.0);
    let on = |i: usize| DropTarget::Place(DropAt { doc: docs[i].uid, reverts: docs[i].reverts, at, embed: true });
    let (first, second) = (on(0), on(1));
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;
    let art: DropFile = ("art.svg".into(), None, svg.to_vec());
    let notes: DropFile = ("notes.txt".into(), None, b"Notes".to_vec());
    for (target, file) in [(first, art.clone()), (second, art.clone()), (second, notes.clone()), (DropTarget::Open, art)] {
        app.ui.status.clear();
        crate::place::drop_files(&mut app, vec![(target, file)]);
        assert!(none_open(&app));
        assert_eq!(jobs.waiting(), 1);
        let docs = app.session.documents();
        assert_eq!(docs.len(), 2);
        assert_eq!((&docs[0].doc, &docs[1].doc), (&before[0], &before[1]));
        assert_eq!(app.session.active_index(), Some(1));
        assert!(plugin_runs::holds_documents(&app) && app.session.in_interaction());
        assert_eq!(app.ui.status, EngineError::PluginBusy.to_string());
    }
    app.run("plugin.cancelRuns", json!({})).unwrap();
    crate::place::drop_files(&mut app, vec![(second, notes)]);
    assert!(!none_open(&app));
}

/// The view in front does not close while a run holds the documents. Once the run has ended it closes, and the
/// document's other view comes to the front.
#[test]
fn the_front_view_does_not_close_while_a_run_holds_the_documents() {
    use crate::doc_windows::{close_window, current, views::numbers};

    let mut app = crate::testing::windowed(app());
    let _jobs = hold_jobs(&mut app);
    app.run("window.newWindow", json!({})).unwrap();
    let front = (0, 2);
    assert_eq!(current(&app), Some(front));
    let uid = app.session.active().unwrap().uid;
    hold_documents(&mut app, "test.ui.calling.closeview");

    assert_eq!(close_window(&mut app, front), Err(EngineError::PluginBusy.to_string()));
    assert_eq!(numbers(&app, 0), [1, 2]);
    assert_eq!(current(&app), Some(front));
    assert!(app.session.plugin_calls_open());

    app.run("plugin.cancelRuns", json!({})).unwrap();
    close_window(&mut app, front).unwrap();
    assert_eq!(numbers(&app, 0), [1]);
    assert_eq!(current(&app), Some((0, 1)));
    assert_eq!(app.session.active().unwrap().uid, uid);
}

/// A file picked in a dialog that was open before the run is used once the run no longer holds the documents.
#[test]
fn a_file_pick_waits_while_a_run_holds_the_documents() {
    use crate::file_asks::{Owner, ask};
    use crate::testing::picks;
    use craft::host::PickRequest;

    let mut app = crate::testing::windowed(app());
    let _jobs = hold_jobs(&mut app);
    let picker = picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let undo = steps(&app);
    let nodes = app.session.doc().unwrap().doc.node_count();
    ask(&mut app, PickRequest::open("art"), Owner::Document, |app, picked| {
        assert_eq!(picked.paths(), [std::path::PathBuf::from("/art/a.svg")]);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))
    });
    hold_documents(&mut app, "test.ui.calling.pick");
    picker.answer(&["/art/a.svg"]);

    picks::poll(&mut app, &ctx);
    assert_eq!(app.session.doc().unwrap().doc.node_count(), nodes);
    assert_eq!(steps(&app), undo);
    assert!(app.file_asks.waiting_for_pick());
    assert_ne!(app.ui.status, EngineError::PluginBusy.to_string());

    app.run("plugin.cancelRuns", json!({})).unwrap();
    picks::poll(&mut app, &ctx);
    assert!(!app.file_asks.waiting_for_pick());
    assert_eq!(app.session.doc().unwrap().doc.node_count(), nodes + 1);
    assert_eq!(steps(&app), undo + 1);
}

/// The end of a run that held the documents asks for a frame: an idle window draws no other one, and the answers of
/// file dialogs that waited for the run are used in it.
#[test]
fn releasing_the_documents_requests_a_frame() {
    let (mut app, _jobs) = holding("test.ui.calling.repaint");
    let ctx = egui::Context::default();
    app.ui_ctx = Some(ctx.clone());
    for _ in 0..3 {
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
    }
    app.plugin_runs.running[0].progress.cancel();
    assert!(!ctx.has_requested_repaint());
    plugin_runs::poll(&mut app);
    assert!(!app.session.plugin_calls_open());
    assert!(ctx.has_requested_repaint());
}

/// Installs filter `id` (named "Test `id`"), which runs `first` and returns `output`, with the command Route → that
/// command's id. With `calls` the filter may call commands.
fn install_route(app: &mut VectorcraftApp, id: &str, calls: bool, first: &str, output: &str) -> String {
    let mut grant = vec!["doc.read", "doc.write"];
    let mut manifest = json!({
        "id": id, "name": format!("Test {id}"), "kind": "filter", "api": 2,
        "commands": [{"id": "route", "label": "Route"}],
    });
    if calls {
        grant.push("commands");
        manifest["commandAllowlist"] = json!(["select.all"]);
    }
    manifest["permissions"] = json!(grant);
    let wasm = wat::parse_str(tpl::with_imports(&manifest.to_string(), "", first, output)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    format!("plugin.{id}.route")
}

/// Runs a plug-in command that fails on a thread of its own, without and with command calls: the status bar says what
/// running the command at once says, and the plug-in's name is in it once. The plug-in runs `first` and returns
/// `output`, and `case` is a part of its id. `meanwhile` is given that id between the start of the run and its thread's.
fn assert_named_command_failure(case: &str, first: &str, output: &str, meanwhile: fn(&str)) {
    for calls in [false, true] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        let id = format!("test.ui.command.{case}.{calls}");
        let name = format!("Test {id}");
        let command = install_route(&mut app, &id, calls, first, output);
        let expected = app.run(&command, json!({})).unwrap_err();
        let prefix = format!("“{name}” › Route: ");
        assert!(expected.starts_with(&prefix), "{expected}");

        assert_eq!(plugin_runs::start_command(&mut app, &command, json!({})).unwrap()["background"], true);
        meanwhile(&id);
        assert!(jobs.run_next());
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty());
        assert_eq!(app.ui.status, expected);
        assert_eq!(app.ui.status.matches(name.as_str()).count(), 1);
    }
}

/// The status bar names the plug-in and its command when the plug-in stops with an error.
#[test]
fn a_background_trap_names_the_plugin_command() {
    assert_named_command_failure("trap", "unreachable", r#"{"objects":[]}"#, |_| {});
}

/// The status bar names the plug-in and its command also when the plug-in was removed before its run failed.
#[test]
fn a_background_trap_names_the_command_of_a_removed_plugin() {
    let remove = |id: &str| assert!(registry::remove(id), "{id} was installed");
    assert_named_command_failure("removed", "unreachable", r#"{"objects":[]}"#, remove);
}

/// A run in a worker that fails says the same in the status bar whether its plug-in is still installed or not.
#[test]
fn on_the_web_a_trap_names_the_command_of_a_removed_plugin() {
    let (mut app, fake) = web_app();
    let id = "test.ui.command.web.removed";
    let command = install_route(&mut app, id, true, "unreachable", r#"{"objects":[]}"#);
    let statuses = [false, true].map(|removed| {
        let run = usize::from(removed);
        assert_eq!(plugin_runs::start_command(&mut app, &command, json!({})).unwrap()["background"], true);
        fake.ready(run);
        plugin_runs::poll(&mut app);
        if removed {
            assert!(registry::remove(id), "the plug-in was installed");
        }
        fake.serve(run);
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open(), "removed: {removed}");
        app.ui.status.clone()
    });
    assert!(statuses[0].starts_with(&format!("“Test {id}” › Route: ")), "{}", statuses[0]);
    assert_eq!(statuses[1], statuses[0]);
}

/// The status bar names the plug-in and its command once when the app refuses the output.
#[test]
fn a_refused_background_output_names_the_plugin_command_once() {
    assert_named_command_failure("output", "", r#"{"objects":5}"#, |_| {});
}

/// A Quit that waits for a save shows its question once no run holds the documents: an open question would hide the run's
/// Cancel, and the window could close under the run.
#[test]
fn a_quit_that_waits_for_a_save_asks_after_the_run_that_holds_the_documents() {
    let (mut app, ctx) = saving();
    assert_eq!(app.run("app.quit", json!({})).unwrap(), json!({"pending": "saving"}));
    hold_documents(&mut app, "test.ui.calling.quit");
    app.now_override = Some(2.0 * export_progress::DELAY);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    assert!(none_open(&app));
    app.run("plugin.cancelRuns", json!({})).unwrap();
    crate::unsaved::pump_waiting(&mut app, &ctx);
    assert!(app.dialogs().unwrap().with(|h| h.is_open::<crate::unsaved::WaitPrompt>()));
}

/// The progress window shows the run that holds the documents, and not a save that started before it.
#[test]
fn the_progress_window_shows_the_run_that_holds_the_documents_before_a_save() {
    let (mut app, ctx) = saving();
    hold_documents(&mut app, "test.ui.calling.window");
    let mut draw = || crate::tests_labels::shapes_text(&crate::testing::part_frame(&mut app, &ctx, Default::default(), export_progress::show));
    draw(); // a new window measures itself unseen first
    let texts = draw();
    assert!(texts.contains("The plug-in is computing…"), "{texts}");
    app.run("plugin.cancelRuns", json!({})).unwrap();
}

/// Where a job runs inside `spawn`, no thread could wait for the answers to the command calls: the session runs the
/// filter at once.
#[test]
fn without_threads_the_filter_runs_at_once() {
    let mut app = app();
    app.host = Arc::new(Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(Arc::new(InlineJobs)).build());
    let id = "test.ui.calling.inline";
    install_caller(&mut app, id, TRIANGLE);
    let before = steps(&app);
    assert_eq!(plugin_runs::start(&mut app, json!({"id": id})).unwrap()["plugin"], id);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(steps(&app), before + 1);
}
