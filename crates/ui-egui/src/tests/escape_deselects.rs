//! General › Escape Deselects (#11352, off by default): a plain Escape that has nothing else to end deselects.

use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::synthetic::key_frame;
use crate::VectorcraftApp;

/// A document with one selected rectangle and the Selection tool. `on` turns Escape Deselects on; otherwise the
/// preference keeps its default.
fn app_with_selection(on: bool) -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    if on {
        app.run("prefs.set", json!({"key": "escapeDeselects", "value": true})).unwrap();
    }
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn escape_event(pressed: bool, modifiers: Modifiers, repeat: bool) -> egui::Event {
    egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat, modifiers }
}

fn escape_with(app: &mut VectorcraftApp, ctx: &egui::Context, modifiers: Modifiers, repeat: bool) {
    key_frame(app, ctx, vec![escape_event(true, modifiers, repeat)]);
    key_frame(app, ctx, vec![escape_event(false, modifiers, repeat)]);
}

fn escape(app: &mut VectorcraftApp, ctx: &egui::Context) {
    escape_with(app, ctx, Modifiers::NONE, false);
}

fn selected(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().selection.objects.len()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn journal_len(app: &VectorcraftApp) -> usize {
    app.session.journal_for_action(0).len()
}

/// The left edge of the first selected object.
fn left(app: &VectorcraftApp) -> f64 {
    let st = app.session.doc().unwrap();
    st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().x0
}

#[test]
fn escape_deselects_only_with_the_preference_on() {
    let (mut app, ctx) = app_with_selection(false);
    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 1, "off by default: Escape keeps the selection");

    let (mut app, ctx) = app_with_selection(true);
    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 0, "on: Escape deselects");
    let (undo, journal) = (undo_len(&app), journal_len(&app));
    escape(&mut app, &ctx);
    assert_eq!((selected(&app), undo_len(&app)), (0, undo), "Escape with nothing selected adds no undo step");
    assert_eq!(journal_len(&app), journal, "and runs no command");
}

#[test]
fn escape_deselects_a_selected_slice() {
    let (mut app, ctx) = app_with_selection(true);
    app.run("object.slice.create", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.select_tool("sliceSelection");
    let slices = |app: &VectorcraftApp| app.session.doc().unwrap().selection.slices.len();
    assert_eq!((selected(&app), slices(&app)), (0, 1), "only the slice is selected");
    escape(&mut app, &ctx);
    assert_eq!(slices(&app), 0, "Escape deselects the slice");
}

#[test]
fn escape_deselects_a_selected_guide_and_a_targeted_empty_layer() {
    let (mut app, ctx) = app_with_selection(true);
    app.run("guide.add", json!({"vertical": true, "pos": 50})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    let guides = |app: &VectorcraftApp| app.session.doc().unwrap().selection.guides.len();
    assert_eq!((selected(&app), guides(&app)), (0, 1), "only the guide is selected");
    escape(&mut app, &ctx);
    assert_eq!(guides(&app), 0, "Escape deselects the guide");

    let layer = app.run("layer.new", json!({})).unwrap()["id"].clone();
    app.run("layer.target", json!({"id": layer})).unwrap();
    let target = |app: &VectorcraftApp| app.session.doc().unwrap().selection.target;
    assert!(target(&app).is_some() && selected(&app) == 0, "the empty layer is targeted with no art selected");
    escape(&mut app, &ctx);
    assert_eq!(target(&app), None, "Escape clears the target");
}

#[test]
fn a_modified_or_repeated_escape_keeps_the_selection() {
    let (mut app, ctx) = app_with_selection(true);
    for modifiers in [Modifiers::SHIFT, Modifiers::ALT] {
        escape_with(&mut app, &ctx, modifiers, false);
        assert_eq!(selected(&app), 1, "{modifiers:?}");
    }
    escape_with(&mut app, &ctx, Modifiers::NONE, true);
    assert_eq!(selected(&app), 1, "a key repeat");
}

#[test]
fn escape_with_a_button_held_keeps_the_selection() {
    let (mut app, ctx) = app_with_selection(true);
    // A button pressed outside the window's controls, so no component or tool takes the press.
    let at = egui::pos2(900.0, 900.0);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    key_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    key_frame(&mut app, &ctx, vec![button(true), escape_event(true, Modifiers::NONE, false)]);
    key_frame(&mut app, &ctx, vec![escape_event(false, Modifiers::NONE, false)]);
    assert_eq!(selected(&app), 1, "Escape with a button held");
    key_frame(&mut app, &ctx, vec![button(false)]);
    key_frame(&mut app, &ctx, vec![]);
    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 0, "the next Escape deselects");
}

#[test]
fn isolation_and_a_full_screen_mode_take_escape_before_it_deselects() {
    let (mut app, ctx) = app_with_selection(true);
    app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("object.isolate", json!({})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let inside = selected(&app);
    assert!(inside > 0);
    escape(&mut app, &ctx);
    assert!(app.session.active().unwrap().isolation.is_none(), "Escape leaves isolation");
    assert!(selected(&app) > 0, "and keeps the selection");

    app.ui.screen_mode = 1;
    escape(&mut app, &ctx);
    assert_eq!(app.ui.screen_mode, 0, "Escape leaves the full screen mode");
    assert!(selected(&app) > 0, "and keeps the selection");

    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 0, "the next Escape deselects");
}

/// With the Selection tool, the first Escape on a rotated view deselects and leaves the angle; the second in a row
/// resets the view.
#[test]
fn a_rotated_view_resets_on_the_escape_after_the_one_that_deselects() {
    let (mut app, ctx) = app_with_selection(true);
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    escape(&mut app, &ctx);
    assert_eq!((selected(&app), app.view().unwrap().rotation), (0, 30.0), "the first Escape deselects");
    escape(&mut app, &ctx);
    assert_eq!(app.view().unwrap().rotation, 0.0, "the second resets the rotated view");
}

/// The Tools panel floating in its own OS window counts the Escapes pressed there.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn two_escapes_in_the_floating_tools_window_reset_the_view() {
    let mut h = crate::panel_docking::native_tests::Harness::new();
    h.app.select_tool("selection");
    h.app.run("prefs.set", json!({"key": "escapeDeselects", "value": true})).unwrap();
    let id = h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    h.app.run("select.set", json!({"ids": [id]})).unwrap();
    h.app.run("view.rotate", json!({"angle": 30})).unwrap();
    let tools = h.float("tools");
    assert_eq!((selected(&h.app), h.app.view().unwrap().rotation), (1, 30.0), "opening the tools window keeps the selection and view");
    h.key_in(tools, Key::Escape);
    assert_eq!((selected(&h.app), h.app.view().unwrap().rotation), (0, 30.0), "the first Escape deselects");
    h.key_in(tools, Key::Escape);
    assert_eq!(h.app.view().unwrap().rotation, 0.0, "the second Escape resets the view");
}

#[test]
fn escape_cancels_a_move_and_keeps_the_selection() {
    let (mut app, ctx) = app_with_selection(true);
    let view = app.view_info();
    let start = left(&app);
    for (kind, x, y) in [(PointerKind::Down, 150.0, 150.0), (PointerKind::Drag, 170.0, 160.0), (PointerKind::Drag, 190.0, 170.0)] {
        app.session.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    assert!(app.session.tool_busy());
    assert!(left(&app) > start, "the drag moves the rectangle");
    escape(&mut app, &ctx);
    assert!(!app.session.tool_busy(), "Escape cancels the move");
    assert_eq!(left(&app), start, "and puts the rectangle back");
    assert_eq!(selected(&app), 1, "and keeps the selection");
}

fn start_pen_path(app: &mut VectorcraftApp) {
    app.select_tool("pen");
    let view = app.view_info();
    let clicks =
        [(PointerKind::Down, 300.0, 300.0), (PointerKind::Up, 300.0, 300.0), (PointerKind::Down, 350.0, 320.0), (PointerKind::Up, 350.0, 320.0)];
    for (kind, x, y) in clicks {
        app.session.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    assert!(app.session.tool_ends_on_escape(app.view_info()), "a path is being drawn");
}

/// Sends Escape to the app as a floating panel's window does, without the canvas.
fn panel_escape(app: &mut VectorcraftApp, ctx: &egui::Context) {
    for pressed in [true, false] {
        let raw = egui::RawInput { events: vec![escape_event(pressed, Modifiers::NONE, false)], focused: true, ..Default::default() };
        crate::testing::part_frame(app, ctx, raw, |app, ui| crate::shortcuts::palette_window_keys(app, ui.ctx()));
    }
}

/// A floating panel's window passes its leftover Escape to the app without the canvas, so a path the Pen is drawing
/// is still being drawn there: that Escape keeps the selection.
#[test]
fn escape_from_a_floating_panel_keeps_the_selection_while_the_pen_draws() {
    let (mut app, ctx) = app_with_selection(true);
    start_pen_path(&mut app);
    let before = selected(&app);
    assert!(before > 0);
    panel_escape(&mut app, &ctx);
    assert_eq!(selected(&app), before, "the Escape keeps the selection");
    assert!(app.session.tool_ends_on_escape(app.view_info()), "and the path is still being drawn");

    // With no path being drawn, the same Escape from the panel's window deselects.
    app.select_tool("selection");
    assert!(!app.session.tool_ends_on_escape(app.view_info()) && selected(&app) > 0);
    panel_escape(&mut app, &ctx);
    assert_eq!(selected(&app), 0, "an Escape from the panel's window deselects with nothing else to end");
}

/// Two Escapes a floating panel's window passes to the app while the Pen draws a path keep a rotated view, as they
/// keep the selection.
#[test]
fn two_escapes_from_a_floating_panel_keep_the_rotation_while_the_pen_draws() {
    let (mut app, ctx) = app_with_selection(false);
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    start_pen_path(&mut app);
    panel_escape(&mut app, &ctx);
    panel_escape(&mut app, &ctx);
    assert_eq!(app.view().unwrap().rotation, 30.0, "two Escapes from the panel's window keep the rotation");
    assert!(app.session.tool_ends_on_escape(app.view_info()), "the path is still being drawn");
}
