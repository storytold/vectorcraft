//! File › Scripts › Other Script… (`ui.runScript`): the chooser, the warning and its preference,
//! a run advanced frame by frame, Stop, and the questions a run and quitting ask.

use std::sync::{Arc, Mutex};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::SVG;
use vectorcraft_engine::script::folder::Clock;

use super::sysclip::{Board, fake, writes, written};
use crate::{VectorcraftApp, menus, script_runs};

include!("../../../ui-egui/src/tests/support/tests/script_run.rs");

#[test]
fn stop_puts_the_document_back_and_says_so() {
    let mut app = app();
    app.session.prefs.show_external_script_warning = false;
    let source = format!("{DRAW} while (true) {{}}");
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": source })).unwrap().unwrap();
    script_runs::poll(&mut app);
    assert!(app.session.script_running());
    assert!(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap_err().contains("a script is running"));
    app.run("script.stop", json!({})).unwrap();
    finish(&mut app);
    assert_eq!(objects(&app), 0);
    assert_eq!(app.ui.status, "The script was stopped and its changes were undone");
}

#[test]
fn set_active_artboard_index_shows_the_artboard_in_the_view() {
    let mut app = app();
    app.session.prefs.show_external_script_warning = false;
    app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 100, "height": 100})).unwrap();
    app.views[0].artboard = 0;
    let source = "app.activeDocument.artboards.setActiveArtboardIndex(1);";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": source })).unwrap().unwrap();
    finish(&mut app);
    assert_eq!(app.views[0].artboard, 1);
}

#[test]
fn the_artboard_tool_follows_the_artboard_a_script_makes_active() {
    let mut app = app();
    app.session.prefs.show_external_script_warning = false;
    app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 100, "height": 100})).unwrap();
    app.run("artboard.new", json!({"x": 2000, "y": 0, "width": 100, "height": 100})).unwrap();
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 2);
    // A run starts the tool afresh; it keeps the view's active artboard, then the one the script chose.
    for (source, active) in [("vc.log(1);", 2), ("app.activeDocument.artboards.setActiveArtboardIndex(1);", 1)] {
        menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": source })).unwrap().unwrap();
        finish(&mut app);
        assert_eq!(app.views[0].artboard, active, "{source}");
        assert_eq!(app.session.tool_options()["active"], json!(active), "{source}");
        assert_eq!(app.session.tool_options()["selected"], json!([active]), "{source}");
    }
}

/// Whether the app wrote the fake system clipboard since `seen` writes, once the formats it is making
/// are written. `seen` becomes the new count.
fn offered(app: &mut VectorcraftApp, board: &Arc<Mutex<Board>>, seen: &mut usize) -> bool {
    let _ = app.written_clipboard_text();
    let now = writes(board);
    std::mem::replace(seen, now) != now
}

#[test]
fn a_scripts_copy_is_offered_to_other_apps_when_the_run_ends() {
    let (fake, board) = fake();
    let services = crate::Services { clipboard: Some(Box::new(fake)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({})).unwrap();
    app.session.prefs.show_external_script_warning = false;
    let mut seen = writes(&board);
    let draw = "vc.run('shape.rectangle', {x:0,y:0,width:10,height:10});";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": draw })).unwrap().unwrap();
    finish(&mut app);
    assert!(!offered(&mut app, &board, &mut seen), "a run without a Copy offers nothing");
    let copy = "vc.run('select.all', {}); app.copy();";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": copy })).unwrap().unwrap();
    finish(&mut app);
    assert!(offered(&mut app, &board, &mut seen));
    assert!(written(&board).contains(&SVG), "{:?}", written(&board));
    // A Copy of what the clipboard already holds is offered again.
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": copy })).unwrap().unwrap();
    finish(&mut app);
    assert!(offered(&mut app, &board, &mut seen));
    // A Copy inside a batch of commands counts too, also of what the clipboard already holds.
    let batch = "vc.run('select.all', {}); vc.run('command.batch', {commands: [{command: 'edit.copy', params: {}}]});";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": batch })).unwrap().unwrap();
    finish(&mut app);
    assert!(offered(&mut app, &board, &mut seen));
    assert!(written(&board).contains(&SVG), "{:?}", written(&board));
    // A clipboard an import replaced after the Copy is not offered.
    let import =
        "app.copy(); vc.run('clipboard.importSvg', {svg: '<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"5\" height=\"5\"/></svg>'});";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": import })).unwrap().unwrap();
    finish(&mut app);
    assert_eq!(app.ui.status, "Ran script");
    assert!(!offered(&mut app, &board, &mut seen));
    // An import in a batch that fails and is rolled back leaves the copied clipboard to be offered.
    let rolled_back = "app.copy(); try { vc.run('command.batch', {commands: [{command: 'clipboard.importSvg', params: {svg: '<svg \
                       xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"5\" height=\"5\"/></svg>'}}, {command: 'no.such', params: {}}]}); } \
                       catch (e) {}";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": rolled_back })).unwrap().unwrap();
    finish(&mut app);
    assert_eq!(app.ui.status, "Ran script");
    assert!(offered(&mut app, &board, &mut seen));
    // A run that copies and then fails leaves the clipboard and what other apps were offered alone.
    let fails = "app.cut(); throw new Error('stop');";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": fails })).unwrap().unwrap();
    finish(&mut app);
    assert!(!offered(&mut app, &board, &mut seen));
    assert_eq!(objects(&app), 1);
    // A Copy with nothing selected copies nothing, and other apps keep what they were offered.
    let empty = "vc.run('select.none', {}); app.copy();";
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": empty })).unwrap().unwrap();
    finish(&mut app);
    assert_eq!(app.ui.status, "Ran script");
    assert!(!offered(&mut app, &board, &mut seen));
    // A run that automation takes to its end at once offers its Copy too.
    app.session.script_frames = false;
    let reply = app.run("script.run", json!({ "source": copy, "name": "t.js" })).unwrap();
    assert_eq!(reply["copied"], true);
    assert!(offered(&mut app, &board, &mut seen));
    assert!(written(&board).contains(&SVG), "{:?}", written(&board));
}

#[test]
fn a_script_sees_the_window_and_sets_its_zoom_centre_and_screen_mode() {
    let mut app = app();
    let before = {
        let v = app.view_mut().unwrap();
        v.rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(600.0, 400.0));
        v.fitted = true;
        v.zoom = 1.0;
        *v
    };
    app.session.script_frames = true;
    let source = "var v = app.activeDocument.views[0]; vc.log(v.bounds[2] - v.bounds[0]); v.zoom = 2;\
                  v.centerPoint = [10, 20]; v.screenMode = ScreenMode.FULLSCREEN;";
    app.run("script.run", json!({"source": source, "name": "v.js"})).unwrap();
    finish(&mut app);
    let report = app.session.script_report().cloned().unwrap();
    assert_eq!(report["log"][0].as_f64(), Some(600.0), "the bounds use the physical camera scale");
    let now = *app.view().unwrap();
    assert!(now.zoom > before.zoom && now.center != before.center);
    assert_eq!(app.ui.screen_mode, 2);
}
