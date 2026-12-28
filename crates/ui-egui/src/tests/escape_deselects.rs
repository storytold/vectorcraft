//! General › Escape Deselects (#11352, off by default): a plain Escape that has nothing else to end deselects.

use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::synthetic::key_frame;
use crate::VectorcraftApp;

include!("../tests/support/tests/escape_deselects.rs");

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
