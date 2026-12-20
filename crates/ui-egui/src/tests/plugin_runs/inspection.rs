//! Existing manually driven workers make inspection deterministic without real sleeps or threads.
use super::*;
use serde_json::Value;
use vectorcraft_plugins::worker::FromWorker;

fn inspected(app: &VectorcraftApp) -> Value {
    crate::control::inspect(app, app.ui_ctx.as_ref().expect("windowed fixture"))["pluginRuns"].clone()
}

/// Inspection describes current runs independently, never applies their output, and follows existing completion/cancel.
#[test]
fn ui_inspection_tracks_existing_plugin_run_progress_and_retirement() {
    let (mut app, fake) = web_app();
    let id = "test.ui.inspected.runs";
    install_light(&mut app, id, true, "{}", "");
    let before = app.session.doc().unwrap().history.undo.len();
    for _ in 0..2 {
        assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    }
    fake.ready(0);
    fake.ready(1);
    plugin_runs::poll(&mut app);
    assert_eq!(app.plugin_runs.running.len(), 2, "two actual pending runs, not synthetic inspector rows");
    assert_eq!(fake.worker(0).sent.borrow().len(), 1);
    assert_eq!(fake.worker(1).sent.borrow().len(), 1);
    two_runs_are_inspected_separately(&mut app, &fake, id, before);
    a_completed_run_retires(&mut app, &fake, id, before);
    a_document_holding_run_is_inspected(&mut app, &fake);
}

/// Two pending runs of one module: progress, hiding and cancellation are reported per run.
fn two_runs_are_inspected_separately(app: &mut VectorcraftApp, fake: &Fake, id: &str, before: usize) {
    let value = inspected(app);
    let runs = value.as_array().expect("live plug-in filter runs must be present in UI inspection");
    assert_eq!(runs.len(), 2, "separate runs of the same module are not collapsed");
    for run in runs {
        assert_eq!(run["plugin"], json!(id));
        assert_eq!(run["label"], app.plugin_runs.running[0].label);
        assert!(run["progress"].is_null(), "unknown progress is not reported as zero or done");
        assert_eq!(run["hidden"], false);
        assert_eq!(run["cancelRequested"], false);
        assert_eq!(run["holdsDocuments"], false);
    }
    fake.worker(0).inbox.borrow_mut().push(&FromWorker::Progress { done: 1, total: 4 }.encode());
    plugin_runs::poll(app);
    let progress = inspected(app);
    assert_eq!(progress[0]["progress"].as_f64(), Some(0.25), "the first worker's own progress is observed");
    assert!(progress[1]["progress"].is_null(), "another run of the same module keeps its own progress");
    assert_eq!(app.run("plugin.hideRuns", json!({})).unwrap()["hidden"], 2);
    assert!(inspected(app).as_array().unwrap().iter().all(|run| run["hidden"] == true));
    app.plugin_runs.running[0].progress.cancel();
    let cancelling = inspected(app);
    assert_eq!(cancelling[0]["cancelRequested"], true, "a cancellation request is visible before the backend retires");
    assert_eq!(cancelling[1]["cancelRequested"], false);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before, "inspection never applies a run's pending output");
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1, "existing global cancellation still stops the remaining run");
    assert!(inspected(app).as_array().unwrap().is_empty());
    assert!(fake.worker(0).terminated.get() && fake.worker(1).terminated.get());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before, "cancelled output was not applied");
}

/// A run that completes leaves the inspection and applies its one edit.
fn a_completed_run_retires(app: &mut VectorcraftApp, fake: &Fake, id: &str, before: usize) {
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(2);
    plugin_runs::poll(app);
    assert_eq!(inspected(app).as_array().unwrap().len(), 1);
    fake.serve(2);
    plugin_runs::poll(app);
    assert!(inspected(app).as_array().unwrap().is_empty(), "a completed run is no longer pending");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before + 1, "only the actual successful completion applies one edit");
    assert!(fake.worker(2).terminated.get());
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// A run that calls commands holds the documents, and inspection says so until it is cancelled.
fn a_document_holding_run_is_inspected(app: &mut VectorcraftApp, fake: &Fake) {
    hold(app);
    assert!(plugin_runs::holds_documents(app), "the command-calling worker really holds the document");
    let holding = inspected(app);
    assert_eq!(holding.as_array().unwrap().len(), 1);
    assert_eq!(holding[0]["holdsDocuments"], true);
    assert_eq!(holding[0]["hidden"], false);
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    assert!(inspected(app).as_array().unwrap().is_empty());
    assert!(!plugin_runs::holds_documents(app));
    assert!(fake.worker(3).terminated.get());
    app.run("plugin.remove", json!({"id": "test.ui.web.holds.documents"})).unwrap();
}
