//! Runs that are given a file which a person chose: when they are refused, and how many there are at once.

use serde_json::Value;
use vectorcraft_engine::EngineError;
use vectorcraft_plugins::picked::PickedFiles;
use vectorcraft_testkit::TempDir;

use super::calling::{hold_documents, run_script, stop_script};
use super::*;

/// A light filter that returns what its file holds, and a folder with a file for it.
struct Reader {
    id: &'static str,
    dir: TempDir,
}

impl Reader {
    fn install(app: &mut VectorcraftApp, id: &'static str) -> Reader {
        Reader::install_with(app, id, false)
    }

    /// [`Reader::install`], for a filter that runs `select.all` before it reads its file when `calls` is set.
    fn install_with(app: &mut VectorcraftApp, id: &'static str, calls: bool) -> Reader {
        let mut grant = vec!["doc.read", "doc.write", "files.read"];
        let mut manifest = json!({
            "id": id, "name": format!("Test {id}"), "kind": "filter", "api": 8,
            "params": {"art": {"type": "file", "label": "Art"}}, "context": ["artboards"],
        });
        let mut first = "";
        if calls {
            grant.push("commands");
            manifest["commandAllowlist"] = json!(["select.all"]);
            first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
        }
        manifest["permissions"] = json!(grant);
        let mut source = tpl::returning_file(&manifest.to_string(), first, 4096, r#"{"objects":[]}"#);
        if calls {
            let call = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
            source = tpl::with_field(&source, call).unwrap();
        }
        let data = vectorcraft_format::base64_encode(&wat::parse_str(source).unwrap());
        app.run("plugin.install", json!({"dataBase64": data, "grant": grant})).unwrap();
        let dir = TempDir::new(id);
        std::fs::write(dir.join("art.json"), TRIANGLE).unwrap();
        Reader { id, dir }
    }

    /// Starts the filter with its file, as OK in its dialog does.
    fn start(&self, app: &mut VectorcraftApp) -> Result<Value, String> {
        let plugin = registry::get(self.id).unwrap();
        let file = Arc::new(app.session.open_plugin_file(&self.dir.join("art.json")).unwrap());
        let files = PickedFiles::new(&plugin, plugin.manifest(), vec![("art".to_string(), file)]).unwrap();
        app.session.hand_plugin_files("plugin.run", Arc::new(files));
        let started = plugin_runs::start(app, json!({"id": self.id}));
        app.session.clear_plugin_files();
        started
    }

    /// What [`Reader::start`] answers when the run starts.
    fn started(&self) -> Result<Value, String> {
        Ok(json!({"background": true, "status": format!("Running “Test {}”…", self.id)}))
    }

    /// Starts as many runs as there may be at once; one more is refused.
    fn start_all(&self, app: &mut VectorcraftApp) {
        for run in 0..plugin_runs::MAX_WITH_FILES {
            assert_eq!(self.start(app), self.started(), "run {run}");
        }
        assert_eq!(self.start(app), refused());
    }
}

/// What [`Reader::start`] answers when there are too many runs.
fn refused() -> Result<Value, String> {
    Err(plugin_runs::FILES_BUSY.to_string())
}

/// A script and a run that calls commands may still change the document or take their changes back, so a filter with a
/// file is not given the document meanwhile.
#[test]
fn a_run_with_a_file_does_not_start_while_a_script_or_another_run_has_the_documents() {
    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    let reader = Reader::install(&mut app, "test.ui.reading.busy");
    run_script(&mut app);
    assert_eq!(reader.start(&mut app), Err(EngineError::Busy.to_string()));
    assert_eq!((app.plugin_runs.running.len(), jobs.waiting()), (0, 0));
    stop_script(&mut app);
    hold_documents(&mut app, "test.ui.reading.holder");
    assert_eq!(reader.start(&mut app), Err(EngineError::PluginBusy.to_string()));
    assert_eq!((app.plugin_runs.running.len(), jobs.waiting()), (1, 1), "only the run that holds the documents");
    app.run("plugin.cancelRuns", json!({})).unwrap();
    assert_eq!(reader.start(&mut app), reader.started());
}

/// The output of a run with a file applies when the plug-in would still be given the same. When another artboard became
/// active meanwhile, the document stays as it is and the status bar says to run the filter again.
#[test]
fn a_run_with_a_file_applies_only_to_the_artboard_it_was_given() {
    for (id, switches) in [("test.ui.reading.artboard.same", false), ("test.ui.reading.artboard.other", true)] {
        let mut app = app();
        let jobs = hold_jobs(&mut app);
        let reader = Reader::install(&mut app, id);
        app.run("artboard.new", json!({"x": 300, "y": 0, "width": 100, "height": 100})).unwrap();
        // No command runs between the change of the active artboard and the start.
        app.view_mut().unwrap().artboard = 1;
        let (document, _, undo) = state(&app);
        assert_eq!(reader.start(&mut app), reader.started());
        app.view_mut().unwrap().artboard = usize::from(!switches);
        assert_eq!(jobs.run_all(), 1, "{}", app.ui.status);
        plugin_runs::poll(&mut app);
        let (now, _, steps) = state(&app);
        assert_eq!((steps, now == document), (undo + usize::from(!switches), switches), "switches: {switches}, {}", app.ui.status);
        let changed = format!("“Test {}” finished, but the document or the plug-in changed meanwhile: run it again", reader.id);
        assert_eq!(app.ui.status == changed, switches, "{}", app.ui.status);
    }
}

/// A canceled run with a file counts until its thread ends, which the system can hold up at a read. Runs without a file
/// do not count, and they start.
#[test]
fn a_canceled_run_with_a_file_counts_until_its_thread_ends() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let reader = Reader::install(&mut app, "test.ui.reading.canceled");
    reader.start_all(&mut app);
    app.run("plugin.cancelRuns", json!({})).unwrap();
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(reader.start(&mut app), refused(), "no thread has ended");
    assert_eq!(plugin_runs::start(&mut app, json!({"id": reader.id})), reader.started(), "a run without a file");
    assert!(jobs.run_next(), "the thread of the first run ends");
    assert_eq!(reader.start(&mut app), reader.started());
    assert_eq!(reader.start(&mut app), refused(), "the other threads have not ended");
}

/// Cancel frees the documents that a run with a file holds and takes the run off the list. The run counts until its
/// thread ends too.
#[test]
fn a_canceled_run_that_held_the_documents_counts_until_its_thread_ends() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let reader = Reader::install_with(&mut app, "test.ui.reading.calling", true);
    for run in 0..plugin_runs::MAX_WITH_FILES {
        assert_eq!(reader.start(&mut app), reader.started(), "run {run}");
        assert!(plugin_runs::holds_documents(&app), "run {run}");
        assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap(), json!({"cancelled": 1}), "run {run}");
        assert!(!app.session.plugin_calls_open(), "run {run}");
        assert_eq!(plugin_runs::inspect(&app), json!([]), "run {run}");
    }
    assert_eq!(jobs.waiting(), plugin_runs::MAX_WITH_FILES);
    assert_eq!(reader.start(&mut app), refused(), "no thread has ended");
    assert!(jobs.run_next(), "the thread of the first run ends");
    assert_eq!(reader.start(&mut app), reader.started());
}

/// A run with a file that waits for type to be laid out counts too, until Cancel.
#[test]
fn a_waiting_run_with_a_file_counts_until_cancel() {
    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    let reader = Reader::install(&mut app, "test.ui.reading.waiting");
    app.run("text.create", json!({"x": 20, "y": 120, "text": "Type"})).unwrap();
    hold_type_layout(&mut app);
    reader.start_all(&mut app);
    assert_eq!((app.plugin_runs.running.len(), jobs.waiting()), (plugin_runs::MAX_WITH_FILES, 0), "every run waits");
    app.run("plugin.cancelRuns", json!({})).unwrap();
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(reader.start(&mut app), reader.started());
}
