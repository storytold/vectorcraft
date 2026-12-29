//! Slices on the canvas and in the menus.

use egui::{Pos2, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../tests/support/tests/slices.rs");

/// One headless canvas frame on an 800 × 600 window; the texts it painted.
fn frame_texts(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<String> {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::text_shapes(&out).into_iter().map(|(shape, _)| shape.galley.text().to_string()).collect()
}

#[test]
fn the_canvas_numbers_slices_until_they_are_hidden() {
    let mut app = app();
    let ctx = crate::testing::ui_context();
    assert!(!frame_texts(&mut app, &ctx).iter().any(|t| t == "01"), "no slices, no numbers");
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    app.run("object.slice.make", json!({})).unwrap();
    let texts = frame_texts(&mut app, &ctx);
    // The object slice and the four auto slices around it.
    for n in ["01", "02", "03", "04", "05"] {
        assert!(texts.iter().any(|t| t == n), "slice {n} numbered: {texts:?}");
    }
    let cached = app.canvas.slices.as_ref().map(|(_, s)| s.len());
    assert_eq!(cached, Some(5));
    // Show Slice Numbers off: outlines only.
    app.run("prefs.set", json!({"key": "showSliceNumbers", "value": false})).unwrap();
    assert!(!frame_texts(&mut app, &ctx).iter().any(|t| t == "01"));
    app.run("prefs.set", json!({"key": "showSliceNumbers", "value": true})).unwrap();
    app.run("view.slices.hide", json!({})).unwrap();
    assert!(!frame_texts(&mut app, &ctx).iter().any(|t| t == "01"), "hidden");
}

#[test]
fn the_slice_tools_are_real_tools() {
    let mut app = app();
    for t in ["slice", "sliceSelection"] {
        app.run("tool.select", json!({"tool": t})).unwrap();
        assert_eq!(app.session.tool_id(), t);
    }
    // Double-clicking a slice opens Slice Options.
    let id = app.run("object.slice.create", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let view = app.view_info();
    let ev = vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::DoubleClick, 20.0, 20.0);
    crate::canvas::dispatch(&mut app, &ev, view);
    assert!(app.dialogs().unwrap().with(|h| h.is_open::<craft::draw::ui::slice::SliceOptionsDialog>()));
    assert_eq!(app.session.active().unwrap().selection.slices, vec![vectorcraft_doc::NodeId(id)]);
}
