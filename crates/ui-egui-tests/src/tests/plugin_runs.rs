//! Heavy plug-in filters in the app ([`crate::plugin_runs`]): installing one asks first, its dialog
//! has no Preview, and it runs off the UI thread, its result applied as one undo step once it is
//! done, unless the document changed meanwhile. Cancel stops it; its progress window shows it. A
//! light filter that reports its progress runs there too.

use std::sync::Arc;
use std::time::{Duration, Instant};

use craft::host::{Host, ManualJobs};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::{registry, wat as tpl};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::{VectorcraftApp, plugin_runs};

include!("../../../ui-egui/src/tests/support/tests/plugin_runs.rs");

/// A document edited while the filter runs doesn't take its result: nothing changes, and the status
/// bar says to run it again.
#[test]
fn a_heavy_filter_s_result_needs_the_document_as_it_was() {
    let mut app = app();
    let id = "test.ui.heavy.stale";
    install(&mut app, id, 1, "{}");
    // Without parameters it runs at once, in the background.
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    // An edit made while it runs: its result no longer fits.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let doc = app.session.doc().unwrap().doc.clone();
    wait(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, doc, "nothing changed");
    assert_eq!(app.ui.status, format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again"));
}

/// A press that its tool does not count as a gesture yet holds a finished filter back too: the Dimension
/// tool's first point, and a Rotate press that has not dragged.
#[test]
fn a_finished_filter_waits_for_a_press_before_its_tool_is_busy() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    let id = "test.ui.heavy.firstpress";
    for tool in ["dimension", "rotate"] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        install(&mut app, id, 1, "{}");
        let undo = app.session.doc().unwrap().history.undo.len();
        app.run("plugin.dialog", json!({"id": id})).unwrap();
        app.select_tool(tool);
        point(&mut app, Down, 20.0);
        assert!(app.session.pointer_held() && !app.session.tool_busy(), "{tool}: held before the tool is busy");
        jobs.run_all();
        plugin_runs::poll(&mut app);
        assert_eq!(app.plugin_runs.running.len(), 1, "{tool}: it waits for the release: {}", app.ui.status);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "{tool}: nothing applied during the press");
        point(&mut app, Up, 20.0);
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty(), "{tool}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{tool}: {}", app.ui.status);
    }
}

/// A finished filter kept during a press ends at once when it is canceled or its document changes.
#[test]
fn a_filter_kept_during_a_press_ends_at_once_when_it_cannot_apply() {
    let id = "test.ui.heavy.presscancel";
    for cancel in [true, false] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        install(&mut app, id, 1, "{}");
        app.run("plugin.dialog", json!({"id": id})).unwrap();
        press(&mut app);
        jobs.run_all();
        plugin_runs::poll(&mut app);
        assert_eq!(app.plugin_runs.running.len(), 1, "cancel {cancel}: kept during the press");
        let status = if cancel {
            app.run("plugin.cancelRuns", json!({})).unwrap();
            vectorcraft_engine::EngineError::Cancelled.to_string()
        } else {
            app.session.select(|_, selection| selection.set(vec![])).unwrap();
            format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again")
        };
        let doc = app.session.doc().unwrap().doc.clone();
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty(), "cancel {cancel}");
        assert_eq!(app.ui.status, status, "cancel {cancel}");
        assert_eq!(app.session.doc().unwrap().doc, doc, "cancel {cancel}");
    }
}

/// A heavy filter that writes type, run while typing is in progress whose edit is not in the document
/// yet: the typing is kept before the run starts, so the plug-in is given the typed text and its result
/// applies once it is done. A run that can't start keeps no typing. Typing started while it runs isn't
/// in what it was given: nothing changes, and the status bar says to run it again.
#[test]
fn a_heavy_filter_is_given_the_typing_in_progress() {
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_engine::tools::{PointerEvent, PointerKind};
    let id = "test.ui.heavy.typing";
    let plain = |app: &VectorcraftApp, t: NodeId| match &app.session.doc().unwrap().doc.node(t).unwrap().kind {
        NodeKind::Text(x) => x.plain_text(),
        _ => panic!("type"),
    };
    // Clicks into the end of `t` with the Type tool and types `text`.
    let type_into = |app: &mut VectorcraftApp, t: NodeId, text: &str| {
        let v = ViewInfo::default();
        app.session.select_tool("type", v).unwrap();
        let b = app.session.doc().unwrap().doc.bounds_of(&[t], false).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(k, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        app.session.tool_text(text, v).unwrap();
    };
    let mut app = app();
    app.session.prefs.real_time_drawing = false;
    let t = NodeId(app.run("text.create", json!({"x": 100, "y": 100, "text": "A", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let style = match &app.session.doc().unwrap().doc.node(t).unwrap().kind {
        NodeKind::Text(x) => serde_json::to_value(&x.runs[0].style).unwrap(),
        _ => panic!("type"),
    };
    let retyped = |text: &str| json!({"objects": [{"id": t.0, "text": {"runs": [{"text": text, "style": style}]}}]}).to_string();
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","budget":"heavy","api":3,"permissions":["doc.read","doc.write"],"inputs":["type"],"writes":["type"]}}"#
    );
    // It adds "!" to the text it is given: "AB" or, given only "A", "A".
    let src = tpl::when_given_else(&manifest, tpl::Given::Input, r#""AB""#, &retyped("AB!"), &retyped("A!"));
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "allowHeavy": true, "grant": ["doc.read", "doc.write"]})).unwrap();
    type_into(&mut app, t, "B");
    super::synthetic::unapply_typing(&mut app);
    // A run that can't start leaves the typing in progress, out of the document.
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(plugin_runs::start(&mut app, json!({"id": "test.ui.heavy.missing", "ids": [t.0]})).is_err());
    assert_eq!(plain(&app, t), "A", "a run that can't start keeps no typing");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    assert!(app.session.in_interaction(), "the typing is still in progress");
    let p = json!({"id": id, "ids": [t.0]});
    assert_eq!(plugin_runs::start(&mut app, p.clone()).unwrap()["background"], true);
    assert_eq!(plain(&app, t), "AB", "the typing is kept before the run starts");
    finish_runs(&mut app);
    assert_eq!(plain(&app, t), "AB!", "{}", app.ui.status);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // Typing started while it runs.
    plugin_runs::start(&mut app, p).unwrap();
    type_into(&mut app, t, "C");
    super::synthetic::unapply_typing(&mut app);
    let doc = app.session.doc().unwrap().doc.clone();
    finish_runs(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, doc, "nothing changed");
    assert_eq!(app.ui.status, format!("“Test {id}” finished, but the document or the plug-in changed meanwhile: run it again"));
}

/// A light filter that may report its progress runs off the UI thread when it runs at once, as a
/// heavy one does: the status bar says so, and its result is one undo step named after it.
#[test]
fn a_light_filter_that_reports_progress_runs_off_the_ui_thread() {
    let mut app = app();
    let id = "test.ui.light.progress.run";
    install_light(&mut app, id, true, "{}", "(call $vc_progress (i64.const 1) (i64.const 2))");
    let undo = app.session.doc().unwrap().history.undo.len();
    let r = app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    assert_eq!(app.ui.status, format!("Running “Test {id}”…"));
    finish_runs(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step");
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
    assert_eq!(st.selection.objects.len(), 1, "the triangle it added, selected");
}

/// A light filter without the `progress` permission still runs at once, on the UI thread.
#[test]
fn a_light_filter_that_does_not_report_progress_runs_at_once() {
    let mut app = app();
    let id = "test.ui.light.plain";
    install_light(&mut app, id, false, "{}", "");
    let r = app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(r.get("background").is_none(), "{r}");
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1, "the triangle, added at once");
}

/// A refusal the status line shows while a run holds the documents, as a paint control's, is cleared once the run
/// ends.
#[test]
fn on_the_web_a_refusal_shown_while_a_run_holds_the_documents_clears_when_it_ends() {
    let (mut app, fake) = web_app();
    hold(&mut app);
    let busy = app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap_err();
    assert_eq!(busy, vectorcraft_engine::EngineError::PluginBusy.to_string());
    app.status(busy.clone());
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.ui.status, busy, "the run still holds the documents");
    fake.serve(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open(), "the run ended");
    assert_eq!(app.ui.status, "", "the refusal no longer applies");
}

/// On the web, typing started while a filter runs in a worker isn't in what it was given: its output is
/// discarded and the typing goes on, also where the typing's edit is not in the document yet.
#[test]
fn on_the_web_typing_discards_worker_output() {
    for applied in [true, false] {
        typing_discards_worker_output(applied);
    }
}

fn typing_discards_worker_output(applied: bool) {
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_engine::tools::{PointerEvent, PointerKind};

    let (mut app, fake) = web_app();
    app.session.prefs.real_time_drawing = false;
    let id = "test.ui.web.deferredtyping";
    let text = NodeId(app.run("text.create", json!({"x": 100, "y": 100, "text": "A", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":3,"inputs":["type"],"writes":["type"],"permissions":["doc.read","doc.write"]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, "{}")).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    let view = ViewInfo::default();
    app.session.select_tool("type", view).unwrap();
    let bounds = app.session.doc().unwrap().doc.bounds_of(&[text], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, bounds.x1 - 1.0, bounds.center().y), view).unwrap();
    }
    plugin_runs::start(&mut app, json!({"id": id, "ids": [text.0]})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    let revision = app.session.doc().unwrap().revision;
    app.session.tool_text("B", view).unwrap();
    if !applied {
        super::synthetic::unapply_typing(&mut app);
        assert_eq!(app.session.doc().unwrap().revision, revision, "the worker's document revision still stands");
    }
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(plugin_runs::in_workers(&app));
    assert!(app.session.in_interaction());
    assert!(matches!(&before.node(text).unwrap().kind, NodeKind::Text(value) if value.plain_text() == if applied { "AB" } else { "A" }));

    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(fake.worker(0).terminated.get());
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    assert!(app.session.in_interaction());
    assert!(app.ui.status.contains("the document or the plug-in changed meanwhile"), "{}", app.ui.status);
}

#[test]
fn on_the_web_a_filter_runs_in_a_worker_and_applies_as_one_undo_step() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.run";
    install_light(&mut app, id, false, "{}", "");
    let undo = app.session.doc().unwrap().history.undo.len();
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    plugin_runs::poll(&mut app);
    assert!(fake.worker(0).sent.borrow().is_empty(), "nothing is posted before the worker is ready");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(fake.worker(0).sent.borrow().len(), 1, "the run, once it is ready");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "nothing applied before the worker answers");
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
    assert_eq!(st.selection.objects.len(), 1, "the triangle it added");
    assert!(fake.worker(0).terminated.get(), "the worker ends with the run");
}

/// A worker that never answers is terminated once the run's time budget and the grace after it
/// have passed on the page's clock; until then the page goes on, and the run changes nothing.
#[test]
fn on_the_web_a_plugin_that_never_answers_is_ended_at_its_time_budget() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.hung";
    install_light(&mut app, id, false, "{}", "");
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    let budget = vectorcraft_plugins::Limits::default().wall_time_ms as f64;
    fake.clock.set(budget);
    plugin_runs::poll(&mut app);
    assert_eq!(app.plugin_runs.running.len(), 1, "still within its budget and grace");
    fake.clock.set(budget + plugin_runs::GRACE_MS);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(fake.worker(0).terminated.get());
    assert!(app.ui.status.contains("time budget"), "{}", app.ui.status);
    assert_eq!(app.session.doc().unwrap().doc, doc);
}

/// On the web a plug-in command runs in a worker too, and applies as the command: one undo step
/// named after it.
#[test]
fn on_the_web_a_plugin_command_runs_in_a_worker() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.command";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same"}}]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    let cmd = format!("plugin.{id}.same");
    assert_eq!(app.run(&cmd, json!({})).unwrap()["background"], true);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Same");
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1, "the triangle it added");
}

/// Cancel terminates the worker at once, and an edit made while it runs stops it too: neither
/// changes the document.
#[test]
fn on_the_web_cancel_and_an_edit_end_the_worker_at_once() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.cancel";
    install_light(&mut app, id, false, "{}", "");
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    assert!(fake.worker(0).terminated.get());
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().doc, doc);
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(1);
    plugin_runs::poll(&mut app);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    plugin_runs::poll(&mut app);
    assert!(fake.worker(1).terminated.get(), "stopped once the document changed");
    assert_eq!(app.ui.status, format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again"));
}

/// A run that ends while another run holds the documents waits for it, and doesn't end it.
#[test]
fn on_the_web_a_run_that_ends_while_another_holds_the_documents_waits() {
    let (mut app, fake) = web_app();
    let (plain, caller) = ("test.ui.web.waits", "test.ui.web.holds");
    install_light(&mut app, plain, false, "{}", "");
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest =
        format!(r#"{{"id":"{caller}","name":"Test {caller}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, TRIANGLE)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    app.run("plugin.dialog", json!({"id": plain})).unwrap();
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    assert!(app.session.plugin_calls_open());
    fake.ready(0);
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.session.plugin_calls_open(), "the other run's end leaves the holder running");
    fake.serve(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    let labels: Vec<String> = app.session.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    assert!(labels.contains(&format!("Test {caller}")), "{labels:?}");
}

/// Install Plug-in on the web checks the module in a worker first: the page installs it once the
/// worker has read its manifest, and a module that fails there is not installed, the status bar
/// saying why.
#[test]
fn on_the_web_a_module_is_checked_in_a_worker_before_it_installs() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.install";
    let manifest = tpl::manifest(id, "filter", "{}");
    let good = wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap();
    let r = app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&good)})).unwrap();
    assert_eq!(r, json!({"pending": true}));
    assert!(registry::get(id).is_none(), "not before the worker checked it");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_some());
    assert!(fake.worker(0).terminated.get());
    let bad_id = "test.ui.web.badinstall";
    let traps = wat::parse_str(tpl::module(&tpl::manifest(bad_id, "filter", "{}"), tpl::ECHO, "(start $s) (func $s unreachable)", 1)).unwrap();
    app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&traps)})).unwrap();
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    assert!(registry::get(bad_id).is_none());
    assert!(app.ui.status.contains("trapped"), "{}", app.ui.status);
    registry::remove(id);
}

/// A worker's inbox keeps its latest progress report and a few other messages; one more, a message
/// the page can't read, or a worker of another protocol ends what it is doing.
#[test]
fn a_worker_inbox_is_bounded() {
    use vectorcraft_plugins::worker::FromWorker;
    let mut inbox = plugin_runs::Inbox::default();
    for done in 0..10_000 {
        inbox.push(&FromWorker::Progress { done, total: 0 }.encode());
    }
    for _ in 0..plugin_runs::MAX_QUEUED {
        inbox.push(&FromWorker::Call { command: "select.all".into(), args: json!({}) }.encode());
    }
    assert!(!inbox.failed(), "progress reports replace each other");
    inbox.push(&FromWorker::Call { command: "select.all".into(), args: json!({}) }.encode());
    assert!(inbox.failed());
    let (mut app, fake) = web_app();
    let id = "test.ui.web.flood";
    install_light(&mut app, id, false, "{}", "");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    let w = fake.worker(0);
    for _ in 0..=plugin_runs::MAX_QUEUED {
        w.inbox.borrow_mut().push(&FromWorker::Ready { protocol: vectorcraft_plugins::worker::PROTOCOL }.encode());
    }
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && w.terminated.get());
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.worker(1).inbox.borrow_mut().push(&FromWorker::Ready { protocol: 0 }.encode());
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(1).terminated.get(), "another protocol");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.worker(2).inbox.borrow_mut().push(b"junk");
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(2).terminated.get(), "a message it can't read");
}

/// A module checked while a run holds the documents installs once the run ends, without asking
/// for it again.
#[test]
fn on_the_web_a_checked_install_waits_for_the_run_that_holds_the_documents() {
    let (mut app, fake) = web_app();
    let (id, caller) = ("test.ui.web.installwaits", "test.ui.web.installwaits.caller");
    install_caller(&mut app, caller, TRIANGLE);
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE)).unwrap();
    let r = app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    assert_eq!(r, json!({"pending": true}));
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    assert!(app.session.plugin_calls_open());
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_none(), "not while the run holds the documents");
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_some(), "{}", app.ui.status);
    registry::remove(id);
}

/// A check that fails while a run holds the documents ends at once: its worker is terminated and
/// the status bar says why, while the run goes on holding them.
#[test]
fn on_the_web_a_failed_check_ends_while_a_run_holds_the_documents() {
    let (mut app, fake) = web_app();
    let (bad_id, caller) = ("test.ui.web.failswhileheld", "test.ui.web.failswhileheld.caller");
    install_caller(&mut app, caller, TRIANGLE);
    let traps = wat::parse_str(tpl::module(&tpl::manifest(bad_id, "filter", "{}"), tpl::ECHO, "(start $s) (func $s unreachable)", 1)).unwrap();
    app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&traps)})).unwrap();
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(fake.worker(0).terminated.get(), "the check's worker ends");
    assert!(app.ui.status.contains("trapped"), "{}", app.ui.status);
    assert!(app.session.plugin_calls_open(), "the run still holds the documents");
    assert!(registry::get(bad_id).is_none());
    app.run("plugin.cancelRuns", json!({})).unwrap();
}

/// An edit the active tool computes on another thread (a Shape Builder merge) is applied before a
/// worker run is given the document, so the run sees it and its output still applies.
#[test]
fn on_the_web_a_worker_run_starts_after_the_tool_edit_in_progress() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.tooledit";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same"}}]}}"#
    );
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    point_at_overlap(&mut app);
    click_overlap(&mut app);
    let unmerged = app.session.doc().unwrap().doc.clone();
    assert_eq!(app.run(&format!("plugin.{id}.same"), json!({})).unwrap()["background"], true);
    assert!(!app.session.tool_editing(), "the merge is no longer in progress");
    assert_ne!(app.session.doc().unwrap().doc, unmerged, "the merge applied before the run was given the document");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Same", "{}", app.ui.status);
}

/// One that starts while a worker runs goes before the worker's output, which was made without it
/// and does not apply.
#[test]
fn on_the_web_a_worker_s_output_does_not_apply_after_the_tool_edit_in_progress() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.tooledit.during";
    install_light(&mut app, id, false, "{}", "");
    point_at_overlap(&mut app);
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    click_overlap(&mut app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert!(!app.session.tool_editing(), "the merge applied");
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Shape Builder", "nothing after the merge");
    assert_eq!(app.ui.status, format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again"));
}

/// A recovery round waits while a run holds the documents, since a run that fails or is canceled
/// undoes its edits, and runs once the run ends.
#[test]
fn recovery_copies_wait_for_the_run_that_holds_the_documents() {
    let store = std::sync::Arc::new(vectorcraft_engine::cmd::recovery::MemoryStore::default());
    let services = crate::Services { recovery_store: Some(store), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let id = "test.ui.recovery.holds";
    install_caller(&mut app, id, r#"{"objects":[]}"#);
    app.session.prefs.autosave_interval = 2;
    assert_eq!(crate::recovery::tick(&mut app, 10.0), 0);
    vectorcraft_engine::cmd::plugin::FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": id})).unwrap();
    assert_eq!(crate::recovery::tick(&mut app, 130.0), 0, "not while the run holds the documents");
    app.session.end_plugin_calls();
    assert_eq!(crate::recovery::tick(&mut app, 131.0), 1);
    registry::remove(id);
}
