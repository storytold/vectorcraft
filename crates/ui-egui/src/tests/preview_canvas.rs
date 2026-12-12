//! Dialogs that preview on the canvas keep the canvas open under their modal layer (#10706): the scrim leaves it
//! undimmed, so the preview shows its true colors, and the wheel over it still scrolls the view.

use serde_json::{Map, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

fn step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
}

/// A window on a drawing of two squares, both selected, after the frames that lay out its canvas.
fn app() -> (VectorcraftApp, egui::Context) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    for x in [0, 200] {
        app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

/// Whether the wheel over the canvas scrolls the view while a dialog is open on top.
fn wheel_scrolls_the_view(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    for _ in 0..3 {
        step(app, ctx, vec![]);
    }
    assert!(crate::dialogs::host::top_dialog(app).is_some(), "a dialog is open");
    let at = app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    for _ in 0..3 {
        step(app, ctx, vec![egui::Event::PointerMoved(at)]);
    }
    let before = app.canvas_view().unwrap().center;
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::default(),
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..5 {
        step(app, ctx, vec![egui::Event::PointerMoved(at), wheel.clone()]);
    }
    app.canvas_view().unwrap().center != before
}

#[test]
fn blend_options_on_a_blend_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("object.blend.make", json!({"smooth": true})).unwrap();
    app.run("ui.blendOptions", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Blend Options");
}

/// With no blend selected, Blend Options sets the defaults and has nothing to preview, so the canvas stays covered.
#[test]
fn blend_options_for_the_defaults_leaves_the_canvas_covered() {
    let (mut app, ctx) = app();
    app.run("select.none", json!({})).unwrap();
    app.run("ui.blendOptions", json!({})).unwrap();
    assert!(!wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas does not reach the view");
}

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
fn the_effect_gallery_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("ui.effectGalleryDialog", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under the Effect Gallery");
}

#[test]
fn bullets_and_numbering_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("text.create", json!({"x": 100, "y": 150, "text": "One"})).unwrap();
    app.run("ui.bulletsAndNumbering", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Bullets and Numbering");
}

/// New Character Style does not preview, so the canvas stays covered.
#[test]
fn new_character_style_leaves_the_canvas_covered() {
    let (mut app, ctx) = app();
    app.run("ui.newCharStyle", json!({})).unwrap();
    assert!(!wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas does not reach the view");
}

#[test]
fn live_paint_gap_options_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("livePaint.make", json!({})).unwrap();
    app.run("ui.livePaintGapOptions", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Gap Options");
}

/// Tile Edge Color has no Preview box, so the canvas stays covered.
#[test]
fn tile_edge_color_leaves_the_canvas_covered() {
    let (mut app, ctx) = app();
    app.run("ui.tileEdgeColor", json!({})).unwrap();
    assert!(!wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas does not reach the view");
}

#[test]
fn adjust_colors_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("ui.colorBalanceDialog", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Adjust Colors");
}

#[test]
fn flatten_transparency_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("ui.flattenTransparencyDialog", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Flatten Transparency");
}

#[test]
fn convert_to_indexed_color_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    app.run("ui.indexedColorDialog", json!({})).unwrap();
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Convert to Indexed Color");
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

#[test]
fn transform_each_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    crate::dialogs::transform_each::open(&mut app);
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Transform Each");
}
