//! Slices on the canvas and in the menus.

use egui::{Pos2, vec2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::VectorcraftApp;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.session.paint.stroke = vectorcraft_color::Paint::None;
    app
}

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
fn slice_menu_items_follow_the_state() {
    let mut app = app();
    let en = |app: &VectorcraftApp, id: &str| crate::menus::enabled(app, id);
    assert!(!en(&app, "object.slice.make") && !en(&app, "object.slice.release") && !en(&app, "object.slice.deleteAll"));
    assert!(en(&app, "object.slice.fromGuides"));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    assert!(en(&app, "object.slice.make") && !en(&app, "object.slice.release"));
    app.run("object.slice.make", json!({})).unwrap();
    for id in ["object.slice.release", "object.slice.duplicate", "object.slice.divide", "object.slice.options", "object.slice.deleteAll"] {
        assert!(en(&app, id), "{id}");
    }
    assert!(app.session.execute("object.slice.combine", &json!({})).is_err(), "one slice can't be combined");
    assert_eq!(crate::menus::checked(&app, "object.slice.clipToArtboard", &json!({})), Some(true));
    app.run("object.slice.clipToArtboard", json!({})).unwrap();
    assert_eq!(crate::menus::checked(&app, "object.slice.clipToArtboard", &json!({})), Some(false));
    assert_eq!(crate::menus::dynamic_label(&app, "view.slices.hide", "Hide Slices"), "Hide Slices");
    app.run("view.slices.hide", json!({})).unwrap();
    assert_eq!(crate::menus::dynamic_label(&app, "view.slices.hide", "Hide Slices"), "Show Slices");
    assert_eq!(crate::menus::checked(&app, "view.slices.lock", &json!({})), Some(false));
    app.run("view.slices.lock", json!({})).unwrap();
    assert_eq!(crate::menus::checked(&app, "view.slices.lock", &json!({})), Some(true));
}

/// With Clip to Artboard off, the canvas draws the auto slices over all of the art Save for Web
/// draws, a drop shadow included, and lays them out again when stroke trimming changes.
#[test]
fn the_canvas_lays_out_the_slices_web_output_saves() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;
    let mut app = app();
    let ctx = crate::testing::ui_context();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 30, "y": 0, "blur": 0}})).unwrap();
    app.run("object.slice.create", json!({"x": 110, "y": 110, "width": 10, "height": 10})).unwrap();
    app.run("object.slice.clipToArtboard", json!({"on": false})).unwrap();
    let mut laid_out = |trim: bool| {
        with_trim_inner_lobes(trim, || frame_texts(&mut app, &ctx));
        let (key, layout) = app.canvas.slices.clone().unwrap();
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(*layout, vectorcraft_render::encode::slice_layout(doc));
        let right = layout.iter().map(|a| a.rect.x1).fold(0.0, f64::max);
        assert!(right > 175.0, "the shadow ends 30 pt right of the rectangle: {right}");
        // The part of the key that counts stroke trimming, not the placed files read meanwhile.
        key.inputs[0]
    };
    assert_ne!(laid_out(false), laid_out(true));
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
