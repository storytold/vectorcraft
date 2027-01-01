//! The file rows of a plug-in filter's dialog: a person chooses files in the app's file dialog, the
//! run OK starts reads them in the background, and no other run does. The test filters return the
//! contents of their first file, so a file holding a filter's output shows in the document that the
//! run read it. The automation tests are in `crate::tests::automation`.

use std::path::PathBuf;
use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::host::{Host, ManualJobs, PickKind};
use craft::ui::dialog::HeldOk;
use serde_json::{Value, json};
use vectorcraft_engine::{EngineError, Session};
use vectorcraft_plugins::wat as tpl;

use super::plugin;
use super::tests_export::{fields, kind};
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use crate::tests_picks::{self, Picker};

/// A filter's output that adds a triangle.
const TRIANGLE: &str = r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;

/// What a run without a file returns.
const NOTHING: &str = r#"{"objects":[]}"#;

/// One file row.
const ONE: &str = r#"{"art":{"type":"file","label":"Art","extensions":["json","svg"]}}"#;

/// A test's own folder with `art.json` and `more.json`, files that add a triangle.
struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Files {
        let dir = std::env::temp_dir().join(format!("vc-ui-plugin-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("settings")).unwrap();
        for file in ["art.json", "more.json", "settings/own.json"] {
            std::fs::write(dir.join(file), TRIANGLE).unwrap();
        }
        Files(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs filter `id`, named Reader, with parameters `params` and the permissions `more` besides
/// the ones every reader here has, as a person who granted them does.
fn install(app: &mut VectorcraftApp, id: &str, params: &str, more: &[&str]) {
    install_with(app, id, &format!(r#""params":{params}"#), more, |manifest| tpl::returning_file(manifest, "", 4096, NOTHING));
}

/// [`install`] with the manifest fields `fields` in place of the parameters alone, and with the module that
/// `module` writes for the manifest.
fn install_with(app: &mut VectorcraftApp, id: &str, fields: &str, more: &[&str], module: impl FnOnce(&str) -> String) {
    let grant = json!([&["doc.read", "doc.write", "files.read"], more].concat());
    let manifest = format!(r#"{{"id":"{id}","name":"Reader","kind":"filter","api":8,"permissions":{grant},{fields}}}"#);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(module(&manifest)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// A window over a new document, its app set up by `prepare`, and the file dialogs it opens.
fn window(prepare: impl FnOnce(&mut VectorcraftApp)) -> (Panel, Picker) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    prepare(&mut app);
    let picker = tests_picks::scripted(&mut app);
    (Panel::new(app, tests_picks::dialogs), picker)
}

/// Keeps the threads that `app` starts from now on as `jobs`, which the test runs.
fn run_by_hand(app: &mut VectorcraftApp, jobs: &Arc<ManualJobs>) {
    app.host = Arc::new(Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
}

/// The dialog of filter `id` with parameters `params`, over a new document.
fn opened(id: &str, params: &str, more: &[&str]) -> (Panel, Picker) {
    let (mut panel, picker) = window(|app| install(app, id, params, more));
    open(&mut panel, id);
    (panel, picker)
}

fn open(panel: &mut Panel, id: &str) {
    panel.app().run("plugin.dialog", json!({"id": id})).unwrap();
    panel.frame();
    panel.frame();
}

/// Opens one of the dialogs of the filter that has the given id.
type Open = fn(&mut Panel, &str);

/// Opens the dialog of the plug-in command Load of filter `id`.
fn open_load(panel: &mut Panel, id: &str) {
    assert!(plugin::open_command(&mut panel.app(), &format!("plugin.{id}.load"), &Value::Null));
    panel.frame();
    panel.frame();
}

/// Applies the run that OK started once it has ended, as the window's frames do.
fn finish_run(panel: &Panel) {
    vectorcraft_testkit::wait_until("the run to end", || {
        let mut app = panel.app();
        crate::plugin_runs::poll(&mut app);
        app.plugin_runs.running.is_empty()
    });
}

/// The file dialog has answered: what waited on it runs, and the dialog is drawn again.
fn answered(panel: &mut Panel) {
    let ctx = panel.ctx().clone();
    tests_picks::poll(&mut panel.app(), &ctx);
    panel.frame();
    panel.frame();
}

/// Clicks `button` and answers its file dialog with `paths`.
fn choose(panel: &mut Panel, picker: &Picker, button: &str, paths: &[&str]) {
    panel.click(button);
    picker.answer(paths);
    answered(panel);
}

/// The undo steps of the document.
fn steps(panel: &Panel) -> usize {
    panel.app().session.doc().unwrap().history.undo.len()
}

fn shown(panel: &Panel) -> Value {
    fields(&panel.app())["art"].clone()
}

/// Why the open dialog refused OK, if it did.
fn refusal(panel: &Panel) -> Option<String> {
    let held = panel.app().dialogs()?.with(|host| {
        let id = host.open_dialogs().last()?.id;
        host.held_state(id)
    });
    if let Some(HeldOk::Refused(why)) = held { Some(why.as_str().to_owned()) } else { None }
}

/// The app asks for the file under a title that names the plug-in, offering the parameter's
/// extensions, and OK's run reads it as one undo step. Nothing keeps the file: the next dialog, Apply
/// Last Filter and `plugin.run` start without one.
#[test]
fn a_chosen_file_is_read_by_the_run_ok_starts() {
    let files = Files::new("chosen");
    let id = "test.ui.files.chosen";
    let (mut panel, picker) = opened(id, ONE, &[]);
    assert!(!panel.shows("Clear") && !panel.shows("Preview"), "nothing is chosen, and no preview would read a file");
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let asked = picker.requests().pop().unwrap();
    assert_eq!((asked.kind, asked.title.as_deref()), (PickKind::Open, Some("Choose the file “Reader” may read")));
    assert_eq!(
        asked.filters.iter().map(|f| (f.name.as_str(), f.extensions.clone())).collect::<Vec<_>>(),
        [("JSON, SVG", vec!["json".to_string(), "svg".to_string()])]
    );
    assert!(panel.shows("art.json"));
    assert_eq!(shown(&panel), json!(["art.json"]), "the value is the name, not where the file is");
    let before = steps(&panel);
    panel.click("OK");
    assert_eq!(kind(&panel.app()), None);
    finish_run(&panel);
    assert_eq!(steps(&panel), before + 1);

    // The run's triangle is selected, and a run that returns nothing would delete it.
    panel.app().run("select.none", json!({})).unwrap();
    panel.app().run("plugin.run", json!({"id": id})).unwrap();
    assert_eq!(steps(&panel), before + 1, "a run nobody chose files for is given none");
    let answer = panel.app().run(plugin::APPLY_LAST, json!({})).unwrap();
    assert_eq!(answer, Value::Null, "it opened the dialog and ran nothing");
    panel.frame();
    assert_eq!(kind(&panel.app()).as_deref(), Some(plugin::KIND), "Apply Last Filter asks for the files again");
    assert_eq!(shown(&panel), json!([]));
    panel.click("OK");
    assert_eq!(steps(&panel), before + 1);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Cancel in the file dialog, and an answer with a file that is refused, leave the files chosen
/// before; the row says why a file was refused.
#[test]
fn a_canceled_or_refused_choice_keeps_the_files() {
    let files = Files::new("refused");
    let id = "test.ui.files.refused";
    let (mut panel, picker) = opened(id, r#"{"art":{"type":"file","label":"Art","maxFiles":2}}"#, &[]);
    panel.app().session.keep_from_plugins(files.0.join("settings"));
    let (art, more, own) = (files.path("art.json"), files.path("more.json"), files.path("settings/own.json"));
    choose(&mut panel, &picker, "Choose Files…", &[&art]);
    assert_eq!(picker.requests().last().map(|r| r.kind), Some(PickKind::OpenMany));
    panel.click("Choose Files…");
    picker.cancel();
    answered(&mut panel);
    assert_eq!(shown(&panel), json!(["art.json"]));
    for (paths, says) in [
        (vec![more.as_str(), own.as_str()], "“own.json” can't be chosen: it is one of VectorCraft's own files, which plug-ins can't read"),
        (vec![art.as_str(), more.as_str(), art.as_str()], "Choose at most 2 files"),
        (vec![files.0.to_str().unwrap()], "only a plain file can be chosen, not a folder, a link or a device"),
    ] {
        choose(&mut panel, &picker, "Choose Files…", &paths);
        assert!(panel.read_out().iter().any(|text| text.contains(says)), "{says}: {:?}", panel.read_out());
        assert_eq!(shown(&panel), json!(["art.json"]), "{says}");
    }
    panel.click("Choose Files…");
    picker.fail("the disk is gone");
    answered(&mut panel);
    assert!(panel.read_out().iter().any(|text| text.contains("the disk is gone")));
    let before = steps(&panel);
    // Both files are opened, in place of the one before.
    choose(&mut panel, &picker, "Choose Files…", &[&more, &art]);
    assert_eq!(shown(&panel), json!(["more.json", "art.json"]));
    assert!(!panel.read_out().iter().any(|text| text.contains("the disk is gone")), "a choice that is taken ends the refusal");
    panel.click("OK");
    finish_run(&panel);
    assert_eq!(steps(&panel), before + 1);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Clear, and an empty list set from outside, drop the files, so the run reads none. Nothing else can
/// be set from outside.
#[test]
fn cleared_files_are_not_read() {
    let files = Files::new("cleared");
    let id = "test.ui.files.cleared";
    let (mut panel, picker) = opened(id, ONE, &[]);
    let before = steps(&panel);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    panel.click("Clear");
    assert_eq!(shown(&panel), json!([]));
    panel.click("OK");
    assert_eq!(kind(&panel.app()), None);
    assert_eq!(steps(&panel), before);

    open(&mut panel, id);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let set = |panel: &Panel, value: Value| {
        let app = panel.app();
        app.dialogs().unwrap().with(|host| {
            let id = host.open_dialogs().last().unwrap().id;
            host.set_json_field(panel.ctx(), id, "art", value)
        })
    };
    for value in [json!([files.path("more.json")]), json!(["art.json"]), json!("art.json")] {
        assert!(set(&panel, value.clone()).is_err(), "{value}");
    }
    set(&panel, json!([])).unwrap();
    panel.frame();
    assert!(!panel.shows("art.json"));
    panel.click("OK");
    assert_eq!(kind(&panel.app()), None);
    assert_eq!(steps(&panel), before);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// A preset is saved while a file is chosen, without the file, and saving and applying one leaves the chosen file
/// for the run. A dialog with only file rows has no presets.
#[test]
fn a_parameter_preset_leaves_the_chosen_files() {
    let files = Files::new("preset");
    let id = "test.ui.files.preset";
    let params = r#"{"size":{"type":"int","min":1,"max":20,"default":4,"label":"Size"},"art":{"type":"file","label":"Art"}}"#;
    let (mut panel, picker) = opened(id, params, &[]);
    panel.room(egui::vec2(900.0, 800.0));
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    panel.click("New…");
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("Four");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(json!(panel.app().ui.plugin_presets), json!({format!("plugin/{id}"): {"Four": {"size": 4}}}));
    assert_eq!(fields(&panel.app())["preset"], "Four", "a chosen file does not stop the preset from being the current one");
    super::tests_export::set(&mut panel.app(), "size", json!(9));
    super::tests_export::set(&mut panel.app(), "preset", json!("Four"));
    panel.frame();
    assert_eq!(fields(&panel.app())["size"].as_f64(), Some(4.0));
    assert_eq!(shown(&panel), json!(["art.json"]));
    let before = steps(&panel);
    panel.click("OK");
    finish_run(&panel);
    assert_eq!(steps(&panel), before + 1, "the run read the file");

    install(&mut panel.app(), id, ONE, &[]);
    open(&mut panel, id);
    assert!(!panel.shows("New…"));
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// A row that is hidden when OK is pressed gives the run no file.
#[test]
fn a_hidden_rows_files_are_not_read() {
    let files = Files::new("hidden");
    let id = "test.ui.files.hidden";
    let params = r#"{"load":{"type":"bool","default":true,"label":"Load"},"art":{"type":"file","label":"Art","visibleWhen":{"load":[true]}}}"#;
    let (mut panel, picker) = opened(id, params, &[]);
    let before = steps(&panel);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    panel.click("Load");
    assert!(!panel.shows("Choose File…"));
    panel.click("OK");
    assert_eq!(kind(&panel.app()), None);
    assert_eq!(steps(&panel), before);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// The files are for the installation the dialog opened for: another module in its place closes the
/// dialog, and an answer that comes after a dialog closed goes to no later one.
#[test]
fn a_dialog_closes_when_its_plugin_is_replaced() {
    let files = Files::new("replaced");
    let id = "test.ui.files.replaced";
    let (mut panel, picker) = opened(id, ONE, &[]);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    install(&mut panel.app(), id, ONE, &["progress"]);
    panel.frame();
    assert_eq!(kind(&panel.app()), None);
    open(&mut panel, id);
    panel.click("Choose File…");
    panel.click("Cancel");
    assert_eq!(kind(&panel.app()), None);
    open(&mut panel, id);
    panel.click("Choose File…");
    assert_eq!(picker.requests().len(), 2, "no second file dialog opens while one waits");
    picker.answer(&[&files.path("art.json")]);
    answered(&mut panel);
    assert_eq!(shown(&panel), json!([]), "the answer was for the dialog that closed");
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// The run of a filter that reports its progress reads the files too, and applies as one undo step.
#[test]
fn a_run_that_reports_progress_reads_the_chosen_file() {
    let files = Files::new("progress");
    let id = "test.ui.files.progress";
    let (mut panel, picker) = opened(id, ONE, &["progress"]);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let before = steps(&panel);
    panel.click("OK");
    finish_run(&panel);
    let status = panel.app().ui.status.clone();
    assert_eq!(steps(&panel), before + 1, "{status}");
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// OK closes the dialog of a filter and that of a plug-in command before the file is read, so a file that the
/// system holds up does not stop the window.
#[test]
fn a_chosen_file_is_read_off_the_ui_thread() {
    let files = Files::new("offthread");
    let id = "test.ui.files.offthread";
    let jobs = Arc::new(ManualJobs::new());
    let fields = format!(r#""params":{ONE},"commands":[{{"id":"load","label":"Load","params":{ONE}}}]"#);
    let (mut panel, picker) = window(|app| {
        run_by_hand(app, &jobs);
        install_with(app, id, &fields, &[], |manifest| tpl::returning_file(manifest, "", 4096, NOTHING));
    });
    let dialogs: [(Open, &str); _] = [(open, "Reader"), (open_load, "Load")];
    for (open, label) in dialogs {
        let before = steps(&panel);
        open(&mut panel, id);
        choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
        panel.click("OK");
        assert_eq!(kind(&panel.app()), None, "{label}");
        assert!(crate::plugin_runs::any_running(&panel.app()), "{label}");
        assert_eq!(steps(&panel), before, "{label}: OK waited for the file");
        jobs.run_all();
        finish_run(&panel);
        let app = panel.app();
        let undo = &app.session.doc().unwrap().history.undo;
        assert_eq!(undo.len(), before + 1, "{label}: {}", app.ui.status);
        assert_eq!(undo.last().unwrap().label, label);
    }
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// OK with a chosen file is refused while another edit is in progress, as OK without one is. The edit goes on, and the
/// dialog keeps the file for the next OK.
#[test]
fn a_run_with_a_chosen_file_does_not_start_during_another_edit() {
    let files = Files::new("edit");
    let id = "test.ui.files.edit";
    let (mut panel, picker) = opened(id, ONE, &[]);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let before = steps(&panel);
    panel.app().session.begin_interaction("Move").unwrap();
    panel.click("OK");
    assert_eq!(refusal(&panel).as_deref(), Some("Finish the active edit first."));
    assert!(panel.app().session.in_interaction(), "the edit ended");
    assert!(!crate::plugin_runs::any_pending(&panel.app()), "a run started");
    assert_eq!(shown(&panel), json!(["art.json"]));
    panel.app().session.cancel_interaction().unwrap();
    panel.click("OK");
    assert_eq!(kind(&panel.app()), None);
    finish_run(&panel);
    assert_eq!(steps(&panel), before + 1);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// The dialog shows in the interface language why OK started no run. Here a script runs.
#[test]
fn a_refused_ok_says_why_in_the_interface_language() {
    use crate::i18n::{Lang, LangExt as _, message, set_current};

    let polish = Lang::from_code("pl").unwrap();
    let english = EngineError::Busy.to_string();
    let translated = message(polish, &english);
    assert_ne!(translated, english, "Polish has a row for the message");
    let files = Files::new("language");
    let id = "test.ui.files.language";
    let (mut panel, picker) = opened(id, ONE, &[]);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    panel.app().session.script_frames = true;
    panel.app().session.execute("script.run", &json!({"source": "while (true) {}", "name": "running.js"})).unwrap();
    assert!(panel.app().session.script_running());
    panel.app().session.prefs.interface_language = "pl".into();
    set_current(polish);
    panel.frame();
    panel.click("OK");
    let refused = refusal(&panel);
    set_current(Lang::EN);

    assert_eq!(refused.as_deref(), Some(translated.as_str()));
    assert!(!crate::plugin_runs::any_pending(&panel.app()), "a run started");
    assert!(panel.app().session.script_abandon());
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Cancel ends the run of a filter with a chosen file before its thread has read the file, and what the thread hands back
/// later changes nothing.
#[test]
fn cancel_does_not_wait_for_a_chosen_file() {
    let files = Files::new("cancel");
    let id = "test.ui.files.cancel";
    let jobs = Arc::new(ManualJobs::new());
    let (mut panel, picker) = window(|app| {
        run_by_hand(app, &jobs);
        install(app, id, ONE, &[]);
    });
    open(&mut panel, id);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let before = steps(&panel);
    panel.click("OK");
    assert_eq!(panel.app().run("plugin.cancelRuns", json!({})).unwrap(), json!({"cancelled": 1}));
    assert!(!crate::plugin_runs::any_pending(&panel.app()), "the run waited for its thread");
    assert_eq!(panel.app().ui.status, EngineError::Cancelled.to_string());
    assert!(jobs.run_all() >= 1, "the thread reads the file after the Cancel");
    crate::plugin_runs::poll(&mut panel.app());
    assert_eq!(steps(&panel), before);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// A filter that calls commands reads its file in the background too. The session holds the documents until the run
/// ends: it refuses other commands, and the calls and the output are one undo step.
#[test]
fn a_filter_that_calls_commands_holds_the_documents_while_it_reads_its_file() {
    let files = Files::new("calls");
    let id = "test.ui.files.calls";
    let fields = format!(r#""params":{ONE},"commandAllowlist":["shape.rectangle"]"#);
    let call = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "shape.rectangle")
  (data (i32.const 0x2100) "{\22x\22:0,\22y\22:0,\22width\22:5,\22height\22:5}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 15) (i32.const 0x2100) (i32.const 34)))";
    let (mut panel, picker) = window(|app| {
        install_with(app, id, &fields, &["commands"], |manifest| {
            tpl::with_field(&tpl::returning_file(manifest, first, 4096, NOTHING), call).unwrap()
        });
    });
    open(&mut panel, id);
    choose(&mut panel, &picker, "Choose File…", &[&files.path("art.json")]);
    let before = steps(&panel);
    panel.click("OK");
    assert_eq!(kind(&panel.app()), None);
    assert!(crate::plugin_runs::holds_documents(&panel.app()));
    let refused = panel.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}));
    assert_eq!(refused, Err(EngineError::PluginBusy.to_string()));
    finish_run(&panel);
    let status = panel.app().ui.status.clone();
    assert_eq!(steps(&panel), before + 1, "{status}");
    let objects: usize = panel.app().session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum();
    assert_eq!(objects, 2, "the rectangle that it drew and the triangle in the file");
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}

/// On the web a file row says that plug-ins read no files there, and no file dialog opens.
#[test]
fn the_web_says_that_plugins_read_no_files() {
    let id = "test.ui.files.web";
    let (mut panel, picker) = opened(id, ONE, &[]);
    panel.app().services.download = Some(Box::new(|_, _| Ok(())));
    panel.click("Choose File…");
    panel.frame();
    assert!(panel.read_out().iter().any(|text| text.contains("Plug-ins can't read files here")), "{:?}", panel.read_out());
    assert!(picker.requests().is_empty());
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
}
