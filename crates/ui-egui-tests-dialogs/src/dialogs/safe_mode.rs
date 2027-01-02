//! Safe Mode in the app: the choice after a launch that stopped while a plug-in was loading
//! (Disable and Continue, Start Normally, Start in Safe Mode), Help › Safe Mode with Enable on
//! Re-launch, and Safe Mode in the window title. Safe Mode and installed plug-ins are
//! process-wide, so each test runs in a process of its own. The dialogs are answered through the
//! control channel, the way agents do.

use std::path::{Path, PathBuf};

use craft::automation::{ControlRequest, Reply};
use craft::ui::shell::embed;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::safe_mode::{self, Item};
use vectorcraft_plugins::{registry, wat as tpl};
use vectorcraft_ui_egui::control::handle;
use vectorcraft_ui_egui::dialogs::safe_mode as ui;
use vectorcraft_ui_egui::panels::appearance;
use vectorcraft_ui_egui::testing::in_own_process;
use vectorcraft_ui_egui::{Services, VectorcraftApp, chrome};

fn filter(id: &str) -> Vec<u8> {
    wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()
}

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vc-ui-safe-mode-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A plug-in folder holding x and y, as `plugin.install` keeps them.
fn store_with_two(tag: &str) -> PathBuf {
    let dir = tmp_dir(tag);
    let mut s = Session::new();
    s.attach_plugin_store(dir.clone());
    for id in ["test.ui.x", "test.ui.y"] {
        s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&filter(id))})).unwrap();
    }
    dir
}

/// A launch of the app after one that stopped while `stopped` was loading (none: Safe Mode from
/// `--safe-mode` when `flag`), with the plug-in folder `dir` and the launch marker folder `launch`.
fn launch(dir: &Path, launch: &Path, flag: bool) -> VectorcraftApp {
    for p in registry::list() {
        registry::remove(p.id());
    }
    let stopped = ui::begin_launch(Some(launch), flag);
    let mut session = Session::new();
    session.attach_plugin_store(dir.to_path_buf());
    let mut app = VectorcraftApp::new(session, Services::default());
    ui::after_start(&mut app, stopped);
    app
}

/// A marker left by a launch that stopped while the stored plug-in x was loading.
fn stopped_while_loading_x(launch: &Path, dir: &Path) {
    let x = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("test_ui_x")).unwrap();
    let item = json!({"format": "vectorcraft-launch", "version": 1, "item": {"file": x.display().to_string()}});
    std::fs::create_dir_all(launch).unwrap();
    std::fs::write(launch.join("launch-1-dead.json"), item.to_string()).unwrap();
}

/// A window for one launch, with the interface runtime and the app's fonts: dialogs are the window's, so a launch
/// after another opens its own.
fn window() -> egui::Context {
    let ctx = egui::Context::default();
    embed::install(&ctx, craft::ui::testing::install_spec(), &vectorcraft_ui_egui::ui_fonts()).unwrap();
    ctx
}

/// One headless frame of the app: its dialogs open and their answers are read.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    embed::before_input(ctx, |out| app.frame_input(out));
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.tick(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
}

/// The first frames of a launch that asks about a stopped plug-in: the first frame puts the choice on the dialog host
/// after its pass and asks for another frame, which opens it.
fn asking_frames(app: &mut VectorcraftApp, ctx: &egui::Context) {
    frame(app, ctx);
    assert!(ui::choosing(app) && ctx.has_requested_repaint(), "the choice asks for the frame that opens it");
    frame(app, ctx);
}

/// A control request, then one frame; the reply says whether it was done.
fn control(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value) -> Value {
    let (req, _rx) = ControlRequest::new(method, params);
    let Reply::Done(reply) = handle(app, ctx, &req) else { panic!("{method}: not done") };
    frame(app, ctx);
    reply
}

/// Answers the top dialog with its default button.
fn confirm(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let reply = control(app, ctx, "ui.dialog.confirm", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
}

fn done(launch: &Path) {
    ui::end_launch();
    safe_mode::set_active(None);
    safe_mode::forget_previous();
    safe_mode::set_disabled(vec![]);
    let _ = std::fs::remove_dir_all(launch);
}

#[test]
fn disable_and_continue_loads_every_plug_in_but_the_one_that_was_loading() {
    if !in_own_process("dialogs::safe_mode::disable_and_continue_loads_every_plug_in_but_the_one_that_was_loading") {
        return;
    }
    let dir = store_with_two("disable");
    let launch_dir = dir.join("Launch");
    stopped_while_loading_x(&launch_dir, &dir);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    asking_frames(&mut app, &ctx);
    assert!(ui::choosing(&app));
    assert!(safe_mode::active() && registry::list().is_empty(), "nothing loads until the user chooses");
    assert!(chrome::window_title(&app).ends_with("(Safe Mode)"));
    confirm(&mut app, &ctx);
    assert!(!safe_mode::active() && !ui::choosing(&app));
    assert!(registry::get("test.ui.x").is_none() && registry::get("test.ui.y").is_some(), "only the one that was loading is off");
    assert_eq!(chrome::window_title(&app), "VectorCraft");
    assert!(dir.join("disabled.json").is_file(), "kept off at later launches");
    ui::end_launch();

    // The next launch, which quit normally before: nothing is asked, and x stays off.
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(!ui::choosing(&app) && !safe_mode::active());
    assert!(registry::get("test.ui.x").is_none() && registry::get("test.ui.y").is_some());
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A marker left by a launch that stopped while the stored plug-ins x and y were both loading.
fn stopped_while_loading_both(launch: &Path, dir: &Path) {
    let file = |tag: &str| {
        let p = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains(tag)).unwrap();
        json!({"file": p.display().to_string()})
    };
    let (x, y) = (file("test_ui_x"), file("test_ui_y"));
    let marker = json!({"format": "vectorcraft-launch", "version": 1, "item": x, "items": [x, y]});
    std::fs::create_dir_all(launch).unwrap();
    std::fs::write(launch.join("launch-1-dead.json"), marker.to_string()).unwrap();
}

#[test]
fn a_launch_that_stopped_while_two_plug_ins_loaded_offers_to_disable_both() {
    if !in_own_process("dialogs::safe_mode::a_launch_that_stopped_while_two_plug_ins_loaded_offers_to_disable_both") {
        return;
    }
    let dir = store_with_two("both");
    let launch_dir = dir.join("Launch");
    stopped_while_loading_both(&launch_dir, &dir);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(ui::choosing(&app));
    let listed = |app: &VectorcraftApp| app.ui.stopped_plugin.as_ref().and_then(|f| f["items"].as_array().map(Vec::len));
    assert_eq!(listed(&app), Some(2), "both are listed");
    let state = app.run("plugin.safeMode", json!({})).unwrap();
    assert_eq!(state["pendingItems"].as_array().map(Vec::len), Some(2), "{state}");
    assert_eq!(state["pendingItem"], state["pendingItems"][0]);
    // Start in Safe Mode leaves both to the next launch.
    let reply = control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(!ui::choosing(&app) && registry::list().is_empty());
    ui::end_launch();
    safe_mode::set_active(None);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    assert_eq!(listed(&app), Some(2), "both asked again");
    confirm(&mut app, &ctx);
    assert!(!safe_mode::active() && safe_mode::previous().is_empty());
    assert!(registry::get("test.ui.x").is_none() && registry::get("test.ui.y").is_none(), "both are off");
    assert_eq!(safe_mode::disabled().len(), 2, "both kept off at later launches");
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn startup_scripts_wait_for_the_choice_and_disable_and_continue_leaves_out_the_one_that_was_running() {
    if !in_own_process("dialogs::safe_mode::startup_scripts_wait_for_the_choice_and_disable_and_continue_leaves_out_the_one_that_was_running") {
        return;
    }
    let dir = tmp_dir("startup");
    let scripts = dir.join("Startup Scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    let a = scripts.join("a.jsx");
    std::fs::write(&a, "vc.log('a');").unwrap();
    std::fs::write(scripts.join("b.jsx"), "vc.log('b');").unwrap();
    let launch_dir = dir.join("Launch");
    std::fs::create_dir_all(&launch_dir).unwrap();
    let item = json!({"format": "vectorcraft-launch", "version": 1, "item": {"file": a.display().to_string(), "name": "a.jsx"}});
    std::fs::write(launch_dir.join("launch-1-dead.json"), item.to_string()).unwrap();
    let stopped = ui::begin_launch(Some(&launch_dir), false);
    let mut session = Session::new();
    session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(std::time::Duration::ZERO));
    session.attach_startup_scripts_dir(scripts);
    session.prefs.run_startup_scripts = true;
    let mut app = VectorcraftApp::new(session, Services::default());
    ui::after_start(&mut app, stopped);
    let ctx = window();
    asking_frames(&mut app, &ctx);
    assert!(ui::choosing(&app));
    vectorcraft_ui_egui::script_runs::run_at_launch(&mut app);
    assert!(!app.session.script_running(), "nothing runs while Safe Mode waits for the choice");
    confirm(&mut app, &ctx);
    assert!(!safe_mode::active() && !ui::choosing(&app));
    for _ in 0..10_000 {
        if !app.session.script_running() {
            break;
        }
        vectorcraft_ui_egui::script_runs::poll(&mut app);
    }
    let lines = app.session.script_console().to_json();
    let started: Vec<&str> = lines["lines"].as_array().unwrap().iter().filter(|l| l["kind"] == "start").filter_map(|l| l["name"].as_str()).collect();
    assert_eq!(started, ["b.jsx"], "the startup scripts run once Safe Mode ends, without the disabled one");
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn start_normally_loads_everything_and_start_in_safe_mode_loads_nothing() {
    if !in_own_process("dialogs::safe_mode::start_normally_loads_everything_and_start_in_safe_mode_loads_nothing") {
        return;
    }
    let dir = store_with_two("normal");
    let launch_dir = dir.join("Launch");
    stopped_while_loading_x(&launch_dir, &dir);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    asking_frames(&mut app, &ctx);
    let reply = control(&mut app, &ctx, "ui.dialog.set", json!({"field": "choice", "value": "alternate"}));
    assert_eq!(reply["ok"], true, "{reply}");
    confirm(&mut app, &ctx);
    assert!(!ui::choosing(&app) && !ui::staying_on(&app), "Start Normally ends Safe Mode");
    assert!(registry::get("test.ui.x").is_some() && registry::get("test.ui.y").is_some());
    assert!(safe_mode::disabled().is_empty() && !dir.join("disabled.json").exists(), "Start Normally changes no setting");
    ui::end_launch();

    stopped_while_loading_x(&launch_dir, &dir);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    asking_frames(&mut app, &ctx);
    assert!(ui::choosing(&app) && !ui::staying_on(&app), "Safe Mode until the user chooses");
    let reply = control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(!ui::choosing(&app) && ui::staying_on(&app), "Safe Mode for the rest of the launch");
    assert!(safe_mode::active() && registry::list().is_empty(), "Start in Safe Mode");
    assert_eq!(safe_mode::source(), Some(safe_mode::Source::Startup));
    assert!(safe_mode::disabled().is_empty(), "nothing turned off");
    ui::end_launch();
    safe_mode::set_active(None);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(ui::choosing(&app), "Start in Safe Mode leaves the choice to the next launch");
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_disabled_list_that_cannot_be_saved_says_so() {
    if !in_own_process("dialogs::safe_mode::a_disabled_list_that_cannot_be_saved_says_so") {
        return;
    }
    let dir = store_with_two("unsaved");
    let launch_dir = dir.join("Launch");
    stopped_while_loading_x(&launch_dir, &dir);
    // A later version's list, which a save keeps as it is.
    let later = r#"{"format": "vectorcraft-disabled-plugins", "version": 2, "items": []}"#;
    std::fs::write(dir.join("disabled.json"), later).unwrap();
    let unsaved = "Couldn't save the disabled plug-ins for the next launch";
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    asking_frames(&mut app, &ctx);
    confirm(&mut app, &ctx);
    assert_eq!(app.ui.status, unsaved, "Disable and Continue");
    assert!(!safe_mode::previous().is_empty(), "the next launch asks again");
    assert!(registry::get("test.ui.x").is_none(), "this launch still skips it");
    app.ui.status.clear();
    app.run("help.safeMode", json!({})).unwrap();
    frame(&mut app, &ctx);
    let reply = control(&mut app, &ctx, "ui.dialog.set", json!({"field": "enable-0", "value": true}));
    assert_eq!(reply["ok"], true, "{reply}");
    confirm(&mut app, &ctx);
    assert_eq!(app.ui.status, unsaved, "Enable on Re-launch");
    assert_eq!(std::fs::read_to_string(dir.join("disabled.json")).unwrap(), later);
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dialog_that_replaces_the_choice_leaves_it_waiting() {
    if !in_own_process("dialogs::safe_mode::a_dialog_that_replaces_the_choice_leaves_it_waiting") {
        return;
    }
    let dir = store_with_two("replaced");
    let launch_dir = dir.join("Launch");
    stopped_while_loading_x(&launch_dir, &dir);
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    // Help › Safe Mode (or any other dialog) takes the choice's place before it is answered.
    frame(&mut app, &ctx);
    app.run("help.safeMode", json!({})).unwrap();
    frame(&mut app, &ctx);
    assert!(ui::choosing(&app) && !ui::staying_on(&app), "still waiting for the choice");
    let reply = control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(ui::choosing(&app) && registry::list().is_empty(), "the choice is open again once Help is closed");
    confirm(&mut app, &ctx);
    assert!(!ui::choosing(&app) && !safe_mode::active());
    assert!(registry::get("test.ui.x").is_none() && registry::get("test.ui.y").is_some());
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Safe Mode notice goes before a notice the start already shows, such as one about the saved preferences.
#[test]
fn the_safe_mode_notice_keeps_an_earlier_start_notice() {
    if !in_own_process("dialogs::safe_mode::the_safe_mode_notice_keeps_an_earlier_start_notice") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let launch_dir = temp.path().join("Launch");
    let stopped = ui::begin_launch(Some(&launch_dir), true);
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.status("an earlier notice");
    ui::after_start(&mut app, stopped);
    assert_eq!(app.ui.status, format!("{}; an earlier notice", vectorcraft_plugins::Error::SafeMode));
    done(&launch_dir);
}

#[test]
fn the_safe_mode_flag_asks_nothing_and_loads_nothing() {
    if !in_own_process("dialogs::safe_mode::the_safe_mode_flag_asks_nothing_and_loads_nothing") {
        return;
    }
    let dir = store_with_two("flag");
    let launch_dir = dir.join("Launch");
    let mut app = launch(&dir, &launch_dir, true);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(!ui::choosing(&app) && ui::staying_on(&app));
    let reply = control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    assert_eq!(reply["ok"], false, "no dialog is open: {reply}");
    assert_eq!((safe_mode::source(), registry::list().len()), (Some(safe_mode::Source::Flag), 0));
    assert_eq!(app.ui.status, vectorcraft_plugins::Error::SafeMode.to_string());
    assert!(chrome::window_title(&app).ends_with("(Safe Mode)"));
    // An object's plug-in effect stays in its Appearance list, marked as skipped.
    assert!(appearance::effect_row_label("plugin.org.example.glow").ends_with("(Safe Mode)"));
    assert!(!appearance::effect_row_label("stylize.dropShadow").contains("Safe Mode"), "built-in effects still draw");
    // Two plug-ins' effects with the same row name: the tooltip names each one's plug-in.
    let (a, b) = (appearance::skipped_effect_tip("plugin.com.a.blur").unwrap(), appearance::skipped_effect_tip("plugin.com.b.blur").unwrap());
    assert!(a.ends_with("\ncom.a.blur") && b.ends_with("\ncom.b.blur"), "{a:?} {b:?}");
    assert_eq!(appearance::skipped_effect_tip("stylize.dropShadow"), None);
    safe_mode::set_active(None);
    assert!(!appearance::effect_row_label("plugin.org.example.glow").contains("Safe Mode"));
    assert_eq!(appearance::skipped_effect_tip("plugin.com.a.blur"), None);
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_safe_mode_flag_launch_leaves_the_stopped_plug_in_to_the_next_launch() {
    if !in_own_process("dialogs::safe_mode::a_safe_mode_flag_launch_leaves_the_stopped_plug_in_to_the_next_launch") {
        return;
    }
    let dir = store_with_two("flag-pending");
    let launch_dir = dir.join("Launch");
    stopped_while_loading_x(&launch_dir, &dir);
    let mut app = launch(&dir, &launch_dir, true);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(!ui::choosing(&app) && registry::list().is_empty(), "--safe-mode asks nothing");
    assert!(!safe_mode::previous().is_empty(), "the plug-in is still pending");
    ui::end_launch();
    safe_mode::set_active(None);

    // The next launch, without the flag, asks about it before anything loads.
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    asking_frames(&mut app, &ctx);
    assert!(ui::choosing(&app));
    assert!(registry::list().is_empty());
    confirm(&mut app, &ctx);
    assert!(registry::get("test.ui.x").is_none() && registry::get("test.ui.y").is_some());
    ui::end_launch();

    // A launch after the choice asks nothing.
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(!ui::choosing(&app) && !safe_mode::active());
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn help_safe_mode_enables_a_plug_in_for_the_next_launch_only() {
    if !in_own_process("dialogs::safe_mode::help_safe_mode_enables_a_plug_in_for_the_next_launch_only") {
        return;
    }
    let dir = store_with_two("help");
    let launch_dir = dir.join("Launch");
    let x = Item { id: Some("test.ui.x".into()), name: Some("X\u{202E}gnp".into()), file: None };
    let mut s = Session::new();
    s.attach_plugin_store(dir.clone());
    assert!(safe_mode::set_enabled(&x, false));
    assert!(s.store_disabled_plugins());
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    assert!(registry::get("test.ui.x").is_none());
    // The dialog shows a name through this, so a name can't reorder its text.
    assert_eq!(safe_mode::display_name(&x.label()), "Xgnp");
    app.run("help.safeMode", json!({})).unwrap();
    frame(&mut app, &ctx);
    // Close keeps everything as it was.
    let reply = control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(safe_mode::disabled(), std::slice::from_ref(&x));
    app.run("help.safeMode", json!({})).unwrap();
    frame(&mut app, &ctx);
    let reply = control(&mut app, &ctx, "ui.dialog.set", json!({"field": "enable-0", "value": true}));
    assert_eq!(reply["ok"], true, "{reply}");
    confirm(&mut app, &ctx);
    assert!(safe_mode::disabled().is_empty());
    assert!(registry::get("test.ui.x").is_none(), "not loaded during this launch");
    ui::end_launch();
    launch(&dir, &launch_dir, false);
    assert!(registry::get("test.ui.x").is_some(), "loaded at the next launch");
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn help_safe_mode_lists_a_plug_in_found_under_several_files_once() {
    if !in_own_process("dialogs::safe_mode::help_safe_mode_lists_a_plug_in_found_under_several_files_once") {
        return;
    }
    let dir = store_with_two("help-files");
    let launch_dir = dir.join("Launch");
    let mut app = launch(&dir, &launch_dir, false);
    let ctx = window();
    frame(&mut app, &ctx);
    let x = |file: &str| Item { id: Some("test.ui.x".into()), file: Some(file.into()), name: Some("X".into()) };
    let y = Item { id: Some("test.ui.y".into()), file: None, name: Some("Y".into()) };
    let z = Item { id: None, file: Some("z.wasm".into()), name: None };
    // x is turned off by its id, then found under two files, as loading a folder finds it.
    let x_by_id = Item { file: None, ..x("") };
    for item in [&x_by_id, &y, &z] {
        assert!(safe_mode::set_enabled(item, false));
    }
    assert!(safe_mode::disable_file_of(&x("a.wasm")));
    assert!(safe_mode::disable_file_of(&x("b.wasm")));
    assert!(app.session.store_disabled_plugins());
    assert_eq!(safe_mode::disabled().len(), 4, "an entry for each of x's files");
    app.run("help.safeMode", json!({})).unwrap();
    frame(&mut app, &ctx);
    // One row for each plug-in: x, y and z, not an entry for each of x's files.
    let row = |app: &mut VectorcraftApp, k: usize| {
        control(app, &ctx, "ui.dialog.set", json!({"field": format!("enable-{k}"), "value": false}))["ok"].clone()
    };
    assert_eq!((row(&mut app, 2), row(&mut app, 3)), (json!(true), json!(false)), "three rows");
    let reply = control(&mut app, &ctx, "ui.dialog.set", json!({"field": "enable-0", "value": true}));
    assert_eq!(reply["ok"], true, "{reply}");
    confirm(&mut app, &ctx);
    assert_eq!(safe_mode::disabled(), [y, z], "every entry with x's id is turned on");
    done(&launch_dir);
    let _ = std::fs::remove_dir_all(&dir);
}
