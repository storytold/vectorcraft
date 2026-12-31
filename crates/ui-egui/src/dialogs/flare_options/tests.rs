use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::DialogId;
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::doc::NodeKind;

include!("../../tests/support/dialogs/flare_options/tests.rs");

#[test]
fn a_pending_flare_click_waits_for_its_original_drawing() {
    let mut app = app();
    open(&mut app, Some(Point::new(100.0, 110.0)));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    pump(&mut app);
    assert_eq!(count(&app), 0, "the other drawing never shows the flare preview");
    press_ok(&mut app);
    assert_eq!(count(&app), 0, "the other drawing never keeps the flare");
    assert!(app.object_dialogs.flare.is_some());
    app.run("document.activate", json!({"index": 0})).unwrap();
    press_ok(&mut app);
    assert_eq!(count(&app), 1);
    assert!(!flare_parts(&app).is_empty());
}

/// With a flare selected, the toolbar's Flare Tool Options show its settings, and OK draws it
/// again with the settings changed, as one undo step, leaving the tool's options.
#[test]
fn with_a_flare_selected_the_options_show_its_settings_and_ok_draws_it_again() {
    let mut app = app();
    let flare = json!({"cx": 200, "cy": 200, "diameter": 60, "rays": 0, "rings": 4, "x2": 200, "y2": 0, "largest": 80, "seed": 5});
    app.run("shape.flare", flare).unwrap();
    app.run("object.move", json!({"dx": 30, "dy": 0})).unwrap();
    let options = app.session.tool_options_of("flare");
    app.run("tool.options", json!({"tool": "flare"})).unwrap();
    let shown = fields(&app);
    let n = |key: &str| shown[key].as_f64().unwrap_or(f64::NAN);
    assert_eq!((n("diameter"), shown["raysOn"].as_bool(), n("rays"), n("rings"), n("largest")), (60.0, Some(false), 15.0, 4.0, 80.0));
    assert!((n("pathLength") - 200.0).abs() < 1e-9 && (n("direction") - 90.0).abs() < 1e-9);
    set(&app, "rings", json!(7));
    set(&app, "raysOn", json!(true));
    let depth = app.session.doc().unwrap().history.undo.len();
    pump(&mut app);
    press_ok(&mut app);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), depth + 1);
    let parts = flare_parts(&app);
    assert_eq!((parts.iter().filter(|p| *p == "Ring").count(), parts.iter().any(|p| p == "Rays")), (7, true), "{parts:?}");
    // Still where it was moved to.
    let doc = &app.session.doc().unwrap().doc;
    let id = app.session.doc().unwrap().selection.objects[0];
    assert!(vectorcraft_engine::flare_settings(doc, id).unwrap().center().unwrap().distance(Point::new(230.0, 200.0)) < 1e-9);
    assert_eq!(app.session.tool_options_of("flare"), options);
    // With nothing selected, the dialog shows the tool's options again.
    app.run("select.none", json!({})).unwrap();
    app.run("tool.options", json!({"tool": "flare"})).unwrap();
    assert_eq!(fields(&app)["diameter"].as_f64(), Some(100.0));
    assert!(app.object_dialogs.flare.as_ref().is_some_and(|open| open.edit.is_none()));
}

/// A diameter of 0 typed for a selected flare draws it 1 pt across, the smallest a flare is.
#[test]
fn a_diameter_of_zero_is_the_smallest_flare() {
    let mut app = app();
    app.run("shape.flare", json!({"cx": 200, "cy": 200})).unwrap();
    app.run("tool.options", json!({"tool": "flare"})).unwrap();
    set(&app, "diameter", json!(0.0));
    pump(&mut app);
    press_ok(&mut app);
    let state = app.session.doc().unwrap();
    let spec = vectorcraft_engine::flare_settings(&state.doc, state.selection.objects[0]).unwrap();
    assert_eq!(spec.params["diameter"].as_f64(), Some(1.0));
}

#[test]
fn a_pending_flare_does_not_draw_on_restored_art() {
    let mut app = app();
    let dir = vectorcraft_testkit::TempDir::new("flare-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    open(&mut app, Some(Point::new(100.0, 110.0)));
    pump(&mut app);
    assert_eq!(count(&app), 2, "the original art and the flare preview");

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    pump(&mut app);
    assert_eq!(count(&app), 0, "the old preview leaves the restored art alone");
    let options = app.session.tool_options_of("flare");
    press_ok(&mut app);
    assert_eq!(count(&app), 0, "the old approval leaves the restored art alone");
    assert_eq!(app.session.tool_options_of("flare"), options);
    assert!(app.object_dialogs.flare.is_some());

    press_cancel(&mut app);
    open(&mut app, Some(Point::new(100.0, 110.0)));
    press_ok(&mut app);
    assert_eq!(count(&app), 1);
}
