//! Dialogs that preview on the canvas keep the canvas open under their modal layer (#10706): the wheel over it still
//! scrolls the view.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/preview_canvas.rs");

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
fn transform_each_keeps_the_canvas_open() {
    let (mut app, ctx) = app();
    crate::dialogs::transform_each::open(&mut app);
    assert!(wheel_scrolls_the_view(&mut app, &ctx), "the wheel over the canvas scrolls the view under Transform Each");
}
