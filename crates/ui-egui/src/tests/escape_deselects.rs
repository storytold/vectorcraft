//! General › Escape Deselects (#11352, off by default): a plain Escape that has nothing else to end deselects.

use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::synthetic::key_frame;
use crate::VectorcraftApp;

/// A document with one selected rectangle, the Selection tool, and Escape Deselects set to `on`.
fn app_with_selection(on: bool) -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    app.run("prefs.set", json!({"key": "escapeDeselects", "value": on})).unwrap();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn escape_with(app: &mut VectorcraftApp, ctx: &egui::Context, modifiers: Modifiers, repeat: bool) {
    let ev = |pressed| egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat, modifiers };
    key_frame(app, ctx, vec![ev(true)]);
    key_frame(app, ctx, vec![ev(false)]);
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

#[test]
fn escape_deselects_only_with_the_preference_on() {
    let (mut app, ctx) = app_with_selection(false);
    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 1, "off: Escape keeps the selection");

    let (mut app, ctx) = app_with_selection(true);
    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 0, "on: Escape deselects");
    let undo = undo_len(&app);
    escape(&mut app, &ctx);
    assert_eq!((selected(&app), undo_len(&app)), (0, undo), "Escape with nothing selected adds no undo step");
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
fn isolation_and_a_rotated_view_take_escape_before_it_deselects() {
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

    app.run("view.rotate", json!({"angle": 30})).unwrap();
    escape(&mut app, &ctx);
    assert_eq!(app.view().unwrap().rotation, 0.0, "Escape resets the rotated view");
    assert!(selected(&app) > 0, "and keeps the selection");
    escape(&mut app, &ctx);
    assert_eq!(selected(&app), 0, "the next Escape deselects");
}

#[test]
fn escape_cancels_a_move_and_keeps_the_selection() {
    let (mut app, ctx) = app_with_selection(true);
    let view = app.view_info();
    for (kind, x, y) in [(PointerKind::Down, 150.0, 150.0), (PointerKind::Drag, 170.0, 160.0), (PointerKind::Drag, 190.0, 170.0)] {
        app.session.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    assert!(app.session.tool_busy());
    escape(&mut app, &ctx);
    assert!(!app.session.tool_busy(), "Escape cancels the move");
    assert_eq!(selected(&app), 1, "and keeps the selection");
}
