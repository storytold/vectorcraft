//! File › Scripts › Other Script… (`ui.runScript`): the chooser, the warning and its preference,
//! a run advanced frame by frame, Stop, and the questions a run and quitting ask.

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::script::folder::Clock;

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
