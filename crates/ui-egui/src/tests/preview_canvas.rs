//! Dialogs that preview on the canvas keep the canvas open under their modal layer (#10706): the wheel over it still
//! scrolls the view.

use serde_json::{Map, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../tests/support/tests/preview_canvas.rs");

#[test]
fn an_add_on_dialog_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    crate::addons::dialogs::open_from_menu(&mut app, crate::addons::select::points_only::COMMAND).unwrap().unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Edit Points Only");
}

#[test]
fn a_previewing_command_dialog_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    crate::dialogs::command::open(&mut app, crate::addons::pathtools::BOUNDING_RECTANGLE, "Bounding Rectangle", Map::new()).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under the command's dialog");
}

#[test]
fn vector_halftone_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    crate::dialogs::halftone::open(&mut app).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Vector Halftone");
}

#[test]
fn step_and_repeat_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    crate::dialogs::step_repeat::open(&mut app);
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Step and Repeat");
}
