use craft::color_ui::ui::{ScreenPickGesture, StillCapture};
use vectorcraft_engine::Session;

use super::*;
use crate::panels::color::printable_display;

fn app() -> (VectorcraftApp, egui::Context) {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui_ctx = Some(ctx.clone());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    (app, ctx)
}

fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let mut out = ctx.run_ui(Default::default(), |ui| super::pump(app, ui.ctx()));
    out.textures_delta.clear();
}

fn fill_hex(app: &VectorcraftApp) -> String {
    crate::panels::current_paints(app).0.color().unwrap().to_hex()
}

fn id(app: &VectorcraftApp) -> DialogId {
    app.color_dialogs.pickers.last().unwrap().id
}

/// `ui.dialog.set {field: "color"}` on the newest picker, then a pass.
fn set_hex(app: &mut VectorcraftApp, ctx: &egui::Context, hex: &str) {
    let id = id(app);
    app.dialogs().unwrap().with(|h| h.set_json_field(ctx, id, "color", json!(hex)).unwrap());
    frame(app, ctx);
}

fn ok(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let id = id(app);
    assert!(app.dialogs().unwrap().with(|h| h.confirm_by_id(ctx, id)));
    frame(app, ctx);
}

fn cancel(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let id = id(app);
    assert!(app.dialogs().unwrap().with(|h| h.cancel_by_id(ctx, id)));
    frame(app, ctx);
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn artboard_color(app: &VectorcraftApp) -> Option<Color> {
    app.session.doc().unwrap().doc.artboards[1].color
}

fn two_documents_with_artboards() -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = app();
    app.run("artboard.new", json!({})).unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    (app, ctx)
}

/// The fill (or stroke) colour of the active document's selection.
fn paint_hex(app: &VectorcraftApp, stroke: bool) -> Option<String> {
    let (fill, line) = crate::panels::current_paints(app);
    if stroke { line } else { fill }.color().map(|c| c.to_hex())
}

/// Two documents, each with a selected rectangle; the first is active.
fn two_documents_with_selected_art() -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    (app, ctx)
}

fn picker_params(stroke: bool) -> Value {
    json!({ "stroke": stroke })
}

#[test]
fn fill_and_stroke_pickers_preview_only_in_their_opening_document() {
    for stroke in [false, true] {
        let (mut app, ctx) = two_documents_with_selected_art();
        app.run("ui.colorPicker", picker_params(stroke)).unwrap();
        set_hex(&mut app, &ctx, "#ff0000");
        assert_eq!(paint_hex(&app, stroke).as_deref(), Some("#ff0000"), "the opening document previews");

        app.run("document.activate", json!({"index": 1})).unwrap();
        let other = app.session.doc().unwrap().doc.layers.clone();
        let before = undo_len(&app);
        set_hex(&mut app, &ctx, "#00ff00");
        assert_eq!(app.session.doc().unwrap().doc.layers, other, "the other document never previews the color");
        assert!(!app.session.in_interaction());
        assert_eq!(undo_len(&app), before);

        app.run("document.activate", json!({"index": 0})).unwrap();
        assert_ne!(paint_hex(&app, stroke).as_deref(), Some("#ff0000"), "leaving the source rolled its preview back");
        let before = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(paint_hex(&app, stroke).as_deref(), Some("#00ff00"), "OK back in the opening document applies");
        assert_eq!(undo_len(&app), before + 1);
    }
}

#[test]
fn confirming_a_fill_or_stroke_picker_in_another_document_leaves_both_unchanged() {
    for stroke in [false, true] {
        let (mut app, ctx) = two_documents_with_selected_art();
        let source = app.session.doc().unwrap().doc.layers.clone();
        let source_undo = undo_len(&app);
        app.run("ui.colorPicker", json!({"stroke": stroke, "color": "#00ff00"})).unwrap();
        frame(&mut app, &ctx);
        app.run("document.activate", json!({"index": 1})).unwrap();
        let destination = app.session.doc().unwrap().doc.layers.clone();
        let destination_undo = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(app.ui.status, "The active document changed while the Color Picker was open");
        assert_eq!(app.session.doc().unwrap().doc.layers, destination);
        assert_eq!(undo_len(&app), destination_undo);

        app.run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.layers, source);
        assert_eq!(undo_len(&app), source_undo);
    }
}

#[test]
fn canceling_a_fill_or_stroke_picker_preserves_the_other_documents_interaction() {
    for stroke in [false, true] {
        let (mut app, ctx) = two_documents_with_selected_art();
        app.run("ui.colorPicker", picker_params(stroke)).unwrap();
        set_hex(&mut app, &ctx, "#ff0000");
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.begin_interaction("Other edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#445566"})).unwrap();

        cancel(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the current document keeps its own interaction");
        assert_eq!(paint_hex(&app, false).as_deref(), Some("#445566"));
    }
}

#[test]
fn a_fill_or_stroke_picker_leaves_a_reverted_document_unchanged() {
    for stroke in [false, true] {
        let (mut app, ctx) = app();
        let dir = vectorcraft_testkit::TempDir::new("paint-picker-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("ui.colorPicker", picker_params(stroke)).unwrap();
        set_hex(&mut app, &ctx, "#abcdef");
        assert_eq!(paint_hex(&app, stroke).as_deref(), Some("#abcdef"));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let restored = app.session.doc().unwrap().doc.layers.clone();
        let steps = undo_len(&app);
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        assert!(app.ui.status.contains("document was reverted"));
        assert_eq!(app.session.doc().unwrap().doc.layers, restored);
        assert_eq!(undo_len(&app), steps);
    }
}

/// With no document open the picker's OK would have nothing to paint: `ui.colorPicker` is off and gives an error
/// without opening a picker. With a document it is on and opens one.
#[test]
fn with_no_document_the_picker_does_not_open() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui_ctx = Some(crate::testing::ui_context());
    assert!(!crate::menus::enabled(&app, "ui.colorPicker"));
    for params in [json!({}), json!({"color": "#00ff00", "stroke": true})] {
        assert_eq!(app.run("ui.colorPicker", params.clone()), Err("no document open".to_string()), "{params}");
    }
    assert!(app.color_dialogs.pickers.is_empty(), "no picker opens");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("app.home", json!({})).unwrap();
    assert!(crate::menus::enabled(&app, "ui.colorPicker"), "Home over a document leaves it on");
    app.ui.home = None;
    assert!(crate::menus::enabled(&app, "ui.colorPicker"));
    app.run("ui.colorPicker", json!({})).unwrap();
    assert_eq!(app.color_dialogs.pickers.len(), 1, "a picker opens");
}

/// The selected art takes each colour as it is picked; OK keeps the last as one undo step and
/// Cancel puts the art back.
#[test]
fn the_selection_shows_the_colour_live() {
    let (mut app, ctx) = app();
    let before = undo_len(&app);
    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    assert!(!app.session.in_interaction(), "nothing previews before the colour changes");
    for hex in ["#ff0000", "#00ff00"] {
        set_hex(&mut app, &ctx, hex);
        assert_eq!(fill_hex(&app), hex, "live, before OK");
    }
    ok(&mut app, &ctx);
    assert_eq!(fill_hex(&app), "#00ff00");
    assert_eq!(undo_len(&app), before + 1, "one step");
    app.run("ui.colorPicker", json!({})).unwrap();
    set_hex(&mut app, &ctx, "#0000ff");
    assert_eq!(fill_hex(&app), "#0000ff");
    cancel(&mut app, &ctx);
    assert_eq!(fill_hex(&app), "#00ff00");
    assert_eq!(undo_len(&app), before + 1);
}

/// Opened for an artboard, the picker shows each colour on its paper, with the art's fill unchanged.
#[test]
fn an_artboard_shows_its_background_color_live() {
    let (mut app, ctx) = app();
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    let art = app.session.doc().unwrap().doc.layers.clone();
    let before = undo_len(&app);
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    frame(&mut app, &ctx);
    assert!(!app.session.in_interaction(), "nothing previews before the color changes");
    for hex in ["#ff0000", "#00ff00"] {
        set_hex(&mut app, &ctx, hex);
        assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some(hex), "live, before OK");
    }
    ok(&mut app, &ctx);
    assert_eq!(undo_len(&app), before + 1, "one step");
    assert_eq!(app.session.doc().unwrap().doc.layers, art, "the art keeps its fill");
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#0000ff");
    cancel(&mut app, &ctx);
    assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#00ff00"));
    assert!(app.run("ui.colorPicker", json!({"artboard": 9})).is_err());
}

/// Deleting an artboard before the one the picker opened for moves its number: the picker keeps coloring its own
/// artboard. When that one is deleted too, OK colors none.
#[test]
fn an_artboard_picker_keeps_its_artboard_when_the_numbers_change() {
    let (mut app, ctx) = app();
    app.run("artboard.new", json!({})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    let own = app.session.doc().unwrap().doc.artboards[1].id;
    let colored = |app: &VectorcraftApp| -> Vec<(u32, String)> {
        app.session.doc().unwrap().doc.artboards.iter().filter_map(|board| Some((board.id, board.color?.to_hex()))).collect()
    };
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#ff0000");
    app.run("artboard.delete", json!({"indices": [0]})).unwrap();
    set_hex(&mut app, &ctx, "#00ff00");
    assert_eq!(colored(&app), [(own, "#00ff00".to_owned())], "the preview after the deletion");
    ok(&mut app, &ctx);
    assert_eq!(colored(&app), [(own, "#00ff00".to_owned())], "OK");

    app.run("ui.colorPicker", json!({"artboard": 0})).unwrap();
    set_hex(&mut app, &ctx, "#0000ff");
    app.run("artboard.delete", json!({"indices": [0]})).unwrap();
    ok(&mut app, &ctx);
    assert_eq!(colored(&app), [], "the artboard is gone");
    assert_eq!(app.session.doc().unwrap().doc.artboards.len(), 1);
    assert_eq!(app.ui.status, "This artboard was removed.");
}

#[test]
fn the_artboard_picker_previews_only_in_its_opening_document() {
    let (mut app, ctx) = two_documents_with_artboards();
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#ff0000");
    assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#ff0000"));

    app.run("document.activate", json!({"index": 1})).unwrap();
    let before = undo_len(&app);
    set_hex(&mut app, &ctx, "#00ff00");
    assert_eq!(artboard_color(&app), None, "the other document never previews the color");
    assert!(!app.session.in_interaction());
    assert_eq!(undo_len(&app), before);

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(artboard_color(&app), None, "leaving the source rolled its preview back");
    let before = undo_len(&app);
    ok(&mut app, &ctx);
    assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#00ff00"));
    assert_eq!(undo_len(&app), before + 1);
}

#[test]
fn confirming_an_artboard_picker_in_another_document_leaves_both_unchanged() {
    let (mut app, ctx) = two_documents_with_artboards();
    let source_undo = undo_len(&app);
    app.run("ui.colorPicker", json!({"artboard": 1, "color": "#00ff00"})).unwrap();
    frame(&mut app, &ctx);
    app.run("document.activate", json!({"index": 1})).unwrap();
    let destination_undo = undo_len(&app);
    ok(&mut app, &ctx);
    assert_eq!(app.ui.status, "The active document changed while the Color Picker was open");
    assert_eq!(artboard_color(&app), None);
    assert_eq!(undo_len(&app), destination_undo);

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(artboard_color(&app), None);
    assert_eq!(undo_len(&app), source_undo);
}

#[test]
fn canceling_an_artboard_picker_preserves_the_other_documents_interaction() {
    let (mut app, ctx) = two_documents_with_artboards();
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#ff0000");
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("artboard.setProps", &json!({"index": 1, "color": "#445566"})).unwrap();

    cancel(&mut app, &ctx);
    assert!(app.session.in_interaction(), "the current document keeps its own interaction");
    assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#445566"));
}

#[test]
fn artboard_pickers_for_the_same_index_in_different_documents_have_separate_instances() {
    let (mut app, _) = two_documents_with_artboards();
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    let first = id(&app);
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    assert_ne!(id(&app), first);
    assert_eq!(app.color_dialogs.pickers.len(), 2);
}

/// OK on an untouched picker for an artboard without a color leaves it without one and adds no
/// undo step; a white the opener passes as `color` is set.
#[test]
fn an_untouched_picker_leaves_an_artboard_without_a_color() {
    let (mut app, ctx) = app();
    app.run("artboard.new", json!({})).unwrap();
    let before = undo_len(&app);
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    assert_eq!(artboard_color(&app), None, "no color");
    assert_eq!(undo_len(&app), before, "no undo step");
    app.run("ui.colorPicker", json!({"artboard": 1, "color": "#ffffff"})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#ffffff"));
    assert_eq!(undo_len(&app), before + 1);
}

/// The same for an RGB color in a CMYK document: kept untouched, CMYK once a color is picked.
#[test]
fn an_untouched_picker_keeps_an_artboards_rgb_color_in_a_cmyk_document() {
    let (mut app, ctx) = app();
    app.run("artboard.new", json!({})).unwrap();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("artboard.setProps", json!({"index": 1, "color": "#ff0000"})).unwrap();
    let start = artboard_color(&app);
    assert!(matches!(start, Some(Color::Rgb { .. })), "set as RGB");
    let before = undo_len(&app);
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    assert_eq!(artboard_color(&app), start, "the RGB color is kept");
    assert_eq!(undo_len(&app), before, "no undo step");
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#00ff00");
    ok(&mut app, &ctx);
    assert!(matches!(artboard_color(&app), Some(Color::Cmyk { .. })), "a picked color is set as CMYK");
    assert_eq!(undo_len(&app), before + 1);
}

/// The opener's params reach the dialog and OK writes the fill or the stroke.
#[test]
fn open_set_hex_and_confirm_fills() {
    let (mut app, ctx) = app();
    app.run("ui.colorPicker", json!({})).unwrap();
    set_hex(&mut app, &ctx, "#00ff00");
    ok(&mut app, &ctx);
    assert_eq!(fill_hex(&app), "#00ff00");
    app.run("ui.colorPicker", json!({"stroke": true})).unwrap();
    set_hex(&mut app, &ctx, "#3366cc");
    ok(&mut app, &ctx);
    assert_eq!(crate::panels::current_paints(&app).1.color().unwrap().to_hex(), "#3366cc");
    assert!(app.run("ui.colorPicker", json!({"color": "nope"})).is_err());
    app.run("ui.colorPicker", json!({"stroke": false, "color": {"c": 0, "m": 100, "y": 100, "k": 0}})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    assert_eq!(crate::panels::current_paints(&app).0.color(), Some(Color::cmyk(0.0, 1.0, 1.0, 0.0)));
}

/// OK makes the picked fill or stroke color the Color Guide's base color; Cancel and an artboard's
/// color leave the base as it is.
#[test]
fn ok_makes_the_picked_color_the_color_guides_base() {
    let (mut app, ctx) = app();
    let base = |app: &VectorcraftApp| crate::panels::color_guide::base_color(app).to_hex();
    app.ui.color_guide_base = Some(Color::WHITE);
    app.run("ui.colorPicker", json!({})).unwrap();
    set_hex(&mut app, &ctx, "#2050a0");
    ok(&mut app, &ctx);
    assert_eq!(base(&app), "#2050a0");
    app.run("ui.colorPicker", json!({"stroke": true})).unwrap();
    set_hex(&mut app, &ctx, "#a02050");
    cancel(&mut app, &ctx);
    assert_eq!(base(&app), "#2050a0", "Cancel keeps the base");
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
    set_hex(&mut app, &ctx, "#00ff00");
    ok(&mut app, &ctx);
    assert_eq!(base(&app), "#2050a0", "an artboard's color leaves the base");
}

/// A confirmed colour in a CMYK document is CMYK.
#[test]
fn every_mode_draws_and_cmyk_documents_get_cmyk() {
    let (mut app, ctx) = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("ui.colorPicker", json!({"color": "#ff0000"})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    assert!(matches!(crate::panels::current_paints(&app).0.color(), Some(Color::Cmyk { .. })));
}

/// The pipette's pick reaches the dialog, previews on the art, and Cancel restores the original.
#[test]
fn sampler_above_the_field_previews_and_cancel_restores_the_original() {
    let (mut app, ctx) = app();
    app.run("ui.colorPicker", json!({})).unwrap();
    let original = fill_hex(&app);
    let owner = super::owner(id(&app));
    assert_eq!(screen_color::hold(&mut app, &ctx, owner, ScreenPickGesture::Clicked), None);
    assert!(app.screen_pick.busy());
    let green = Srgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    for _ in 0..2 {
        app.screen_pick.tick_with(&ctx, screen_color::target(&ctx), &|| Box::new(StillCapture::color(green)));
    }
    frame(&mut app, &ctx);
    assert_eq!(fill_hex(&app), "#00ff00");
    cancel(&mut app, &ctx);
    assert_eq!(fill_hex(&app), original);
}

#[test]
fn the_artboard_picker_leaves_restored_artboards_unchanged() {
    for accept in [true, false] {
        let (mut app, ctx) = app();
        app.run("artboard.new", json!({})).unwrap();
        app.run("artboard.setProps", json!({"index": 1, "color": "#123456"})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("artboard-picker-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("artboard.setProps", json!({"index": 1, "color": "#ff0000"})).unwrap();
        app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
        set_hex(&mut app, &ctx, "#abcdef");
        assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#abcdef"));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let restored = artboard_color(&app);
        assert_eq!(restored.map(|c| c.to_hex()).as_deref(), Some("#123456"));
        let steps = undo_len(&app);
        frame(&mut app, &ctx);
        assert_eq!(artboard_color(&app), restored);
        assert!(!app.session.in_interaction());
        if accept {
            ok(&mut app, &ctx);
            assert!(app.ui.status.contains("document was reverted"));
        } else {
            app.begin_interaction("New drawing edit").unwrap();
            cancel(&mut app, &ctx);
            assert!(app.session.in_interaction());
            app.session.cancel_interaction().unwrap();
        }
        assert_eq!(artboard_color(&app), restored);
        assert_eq!(undo_len(&app), steps);

        app.run("ui.colorPicker", json!({"artboard": 1})).unwrap();
        set_hex(&mut app, &ctx, "#abcdef");
        ok(&mut app, &ctx);
        assert_eq!(artboard_color(&app).map(|c| c.to_hex()).as_deref(), Some("#abcdef"));
    }
}

fn gradient_stop_hexes(app: &VectorcraftApp, stroke: bool) -> Vec<String> {
    let (fill, line) = crate::panels::current_paints(app);
    let paint = if stroke { line } else { fill };
    match paint {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color.to_hex()).collect(),
        other => panic!("expected gradient, got {other:?}"),
    }
}

#[test]
fn gradient_picker_edits_selected_stop_and_keeps_gradient() {
    for stroke in [false, true] {
        let (mut app, ctx) = app();
        let stops = json!([
            {"offset": 0, "color": "#ffffff"},
            {"offset": 1, "color": "#000000"},
        ]);
        let set_cmd = if stroke { "paint.setStroke" } else { "paint.setFill" };
        app.run(set_cmd, json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
        app.run("paint.toggleActive", json!({"fill": !stroke})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();

        let before = undo_len(&app);
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        // Opening on stop 1 starts with stop 1's colour (#000000), and OK without change is a no-op.
        assert_eq!(app.color_dialogs.pickers.last().unwrap().start, srgba(&Color::BLACK));
        set_hex(&mut app, &ctx, "#ff0000");
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#ff0000"], "live preview updates only stop 1");
        ok(&mut app, &ctx);
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#ff0000"], "OK keeps the gradient");
        assert_eq!(undo_len(&app), before + 1);

        // Cancel restores the stop colour.
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        set_hex(&mut app, &ctx, "#00ff00");
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#00ff00"]);
        cancel(&mut app, &ctx);
        assert_eq!(gradient_stop_hexes(&app, stroke), vec!["#ffffff", "#ff0000"]);
        assert_eq!(undo_len(&app), before + 1);
    }
}

#[test]
fn a_gradient_picker_rejects_a_change_to_solid_character_paint() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AAAA BBBB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    let pick = |app: &mut VectorcraftApp, anchor, caret| {
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
    };
    pick(&mut app, 5, 9);
    app.run("paint.setFill", json!({"color": "#8030c0"})).unwrap();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    let owner = app.session.proxy_source_id(false);
    assert!(matches!(target, Target::GradientStop { .. }));
    assert!(target.paint_row_problem(&app).is_none());

    pick(&mut app, 0, 4);
    assert!(target.paint_row_problem(&app).is_none(), "the original gradient still shows");

    pick(&mut app, 5, 9);
    assert_eq!(app.session.proxy_source_id(false), owner, "the object and row stay the same");
    assert_eq!(fill_hex(&app), "#8030c0");
    assert!(target.paint_row_problem(&app).is_some());
    let before = app.session.active().unwrap().doc.clone();
    let steps = undo_len(&app);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!(undo_len(&app), steps);
    assert_eq!(app.ui.status, "The gradient changed while the Color Picker was open. Reopen this dialog to continue.");
}

#[test]
fn a_gradient_picker_opened_on_characters_recolors_only_them() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABBCC"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 2, "fill": "#8030c0"})).unwrap();
    let pick = |app: &mut VectorcraftApp, anchor, caret| {
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
    };
    let runs = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        text.runs.iter().map(|run| (run.text.clone(), run.style.fill.clone())).collect::<Vec<_>>()
    };
    pick(&mut app, 2, 4);
    let before = runs(&app);
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { owner: None, characters: Some(_), defaults_only: false, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    pick(&mut app, 4, 6);
    assert!(target.paint_row_problem(&app).is_some(), "other characters with the same gradient");
    pick(&mut app, 2, 4);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let after = runs(&app);
    let texts: Vec<&str> = after.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(texts, ["AA", "BB", "CC"]);
    assert_eq!(after[0].1, before[0].1, "the solid characters");
    assert_eq!(after[2].1, before[1].1, "the other gradient characters");
    let Paint::Gradient(g) = &after[1].1 else { panic!("the selected characters keep a gradient") };
    assert!(g.gradient.stops.iter().any(|stop| stop.color.to_hex() == "#008000"));
}

#[test]
fn a_gradient_picker_targets_the_object_when_the_text_range_rounds_to_a_caret() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "Aé"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"id": id, "start": 1, "end": 2}));
    assert_eq!(app.session.proxy_text_selection(), Some((NodeId(id), 1, 2, false)));
    assert!(app.session.proxy_character_paints(false).is_empty());
    let (target, _, _) = proxy_target(&app, false, None);
    assert!(matches!(target, Target::GradientStop { owner: Some((owner, _)), characters: None, .. } if owner == NodeId(id)));
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(gradient_stop_hexes(&app, false)[0], "#008000");
}

#[test]
fn a_gradient_picker_recolors_one_stop_of_characters_with_different_gradients() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABBCC"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 4, "end": 6, "fill": "#8030c0"})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.25, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": stops})).unwrap();
    let fills = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        text.runs.iter().map(|run| run.style.fill.clone()).collect::<Vec<_>>()
    };
    let before = fills(&app);
    assert_eq!(before.len(), 3, "two gradients and a solid color");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 6}));
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let after = fills(&app);
    assert_eq!(after.len(), 3);
    for (was, now) in before.iter().zip(&after).take(2) {
        let (Paint::Gradient(was), Paint::Gradient(now)) = (was, now) else { panic!("the gradients stay") };
        assert_eq!(now.gradient.stops[0].color.to_hex(), "#008000");
        assert_eq!(now.gradient.stops[1..], was.gradient.stops[1..], "the other stops");
    }
    assert_eq!(after[2], before[2], "the solid color");
}

#[test]
fn a_gradient_picker_on_characters_rejects_a_gradient_without_its_stop() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"kind": "linear", "stroke": false, "stops": stops})).unwrap();
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { characters: Some(_), index: 2, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    app.run("paint.editGradient", json!({"stroke": false, "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ffff00"}]})).unwrap();
    assert!(target.paint_row_problem(&app).is_some(), "the stop is gone");
    app.run("paint.editGradient", json!({"stroke": false, "stops": stops})).unwrap();
    assert!(target.paint_row_problem(&app).is_none(), "the stop is back");
    app.run("paint.editGradient", json!({"stroke": false, "kind": "freeform"})).unwrap();
    assert!(target.paint_row_problem(&app).is_some(), "a freeform gradient has points");
}

#[test]
fn a_gradient_stop_picker_rejects_an_object_converted_to_freeform() {
    let (mut app, ctx) = app();
    let stops: Vec<_> = (0..4).map(|i| json!({"offset": f64::from(i) / 3.0, "color": "#ff0000", "opacity": 1.0})).collect();
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { owner: Some(_), index: 1, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    app.run("paint.editGradient", json!({"stroke": false, "kind": "freeform"})).unwrap();
    assert!(target.paint_row_problem(&app).is_some());
}

#[test]
fn a_freeform_point_picker_on_whole_type_keeps_its_owner_after_selecting_characters() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "freeform"}})).unwrap();
    let select_second_run = |app: &mut VectorcraftApp| {
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    };
    select_second_run(&mut app);
    app.run("paint.freeform.deletePoint", json!({"stroke": false, "index": 0})).unwrap();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let index = app.session.proxy_freeform(false).unwrap().0.points.len() - 1;
    app.run("paint.freeform.selectPoint", json!({"index": index})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::FreeformPoint { owner: Some(_), characters: None, index: picked, .. } if picked == index), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());

    select_second_run(&mut app);
    assert_eq!(app.session.proxy_freeform(false).unwrap().0.points.len(), index);
    assert!(target.paint_row_problem(&app).is_none());
}

#[test]
fn a_gradient_picker_checks_every_selected_run_after_a_preview_merge() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("type");
    let select = |app: &mut VectorcraftApp, start, end| {
        app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
    };
    select(&mut app, 0, 4);
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"kind": "linear", "stroke": false, "stops": stops})).unwrap();
    select(&mut app, 2, 4);
    app.run("paint.editGradient", json!({"stroke": false, "stop": {"index": 1, "color": "#8030c0"}})).unwrap();
    select(&mut app, 0, 4);
    let open = |app: &mut VectorcraftApp| {
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(app, &ctx);
        let target = app.color_dialogs.pickers.last().unwrap().target.clone();
        assert!(matches!(target, Target::GradientStop { characters: Some(_), index: 1, .. }), "{target:?}");
        assert_eq!(app.session.proxy_character_paints(false).len(), 2);
        assert!(target.paint_row_problem(app).is_none());
        target
    };
    let target = open(&mut app);
    set_hex(&mut app, &ctx, "#008000");
    assert_eq!(app.session.proxy_character_paints(false).len(), 1, "the preview merged the runs");
    assert!(target.paint_row_problem(&app).is_none());
    cancel(&mut app, &ctx);

    let target = open(&mut app);
    let selection = app.session.proxy_text_selection();
    app.session
        .edit("Remove stop", |doc, _| {
            let vectorcraft_doc::NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text fixture") };
            let Paint::Gradient(g) = &mut text.runs[1].style.fill else { panic!("gradient fixture") };
            g.gradient.stops.remove(1);
            Ok(())
        })
        .unwrap();
    assert_eq!(app.session.proxy_text_selection(), selection);
    assert!(target.paint_row_problem(&app).is_some(), "the second run lost its stop");
}

#[test]
fn a_gradient_stop_is_told_from_another_at_its_index() {
    let red = Color::from_hex("#ff0000").unwrap();
    let blue = Color::from_hex("#0000ff").unwrap();
    let green = Color::from_hex("#00ff00").unwrap();
    let opaque = |offset, color| -> StopLook { (offset, (color, 1.0, None, 1.0, None)) };
    let then = [opaque(0.0, red), opaque(1.0, blue)];
    assert!(stop_replaced(&then, &[opaque(0.0, blue), opaque(1.0, red)], 0), "the gradient was reversed");
    assert!(stop_replaced(&then, &[opaque(0.0, blue), opaque(1.0, green)], 0), "reversed after a preview");
    assert!(!stop_replaced(&then, &[opaque(0.0, blue), opaque(1.0, blue)], 0), "previewing another stop's color");
    assert!(!stop_replaced(&then, &[opaque(0.0, red), opaque(1.0, green)], 0), "another stop was recolored");
    assert!(!stop_replaced(&then, &then[..1], 0), "a later stop was removed");
    assert!(stop_replaced(&then, &then[..1], 1), "the stop was removed");
    assert!(
        stop_replaced(&then, &[opaque(0.0, green), then[0].clone(), then[1].clone()], 0),
        "a stop was inserted before the first at the same offset"
    );
    let shared = [opaque(0.0, red), opaque(0.0, red), opaque(1.0, blue)];
    assert!(stop_replaced(&shared, &shared[1..], 0), "the first stop at a shared offset was removed");
    assert!(!stop_replaced(&[], &[], 0), "neither snapshot has the stop");
    let transparent = |offset| (offset, (red, 0.0, None, 1.0, None));
    let fade = [opaque(0.0, red), transparent(1.0)];
    assert!(stop_replaced(&fade, &[transparent(0.0), opaque(1.0, red)], 0), "the fade was reversed");
    let linked = |offset, name: &str, tint| (offset, (red, 1.0, Some(name.to_owned()), tint, None));
    assert!(
        stop_replaced(&[linked(0.0, "A", 1.0), linked(1.0, "B", 1.0)], &[linked(0.0, "B", 1.0), linked(1.0, "A", 1.0)], 0),
        "the swatch links were reversed"
    );
    assert!(
        stop_replaced(&[linked(0.0, "A", 0.25), linked(1.0, "A", 0.75)], &[linked(0.0, "A", 0.75), linked(1.0, "A", 0.25)], 0),
        "the tints were reversed without changing the colors"
    );
}

#[test]
fn a_freeform_point_is_told_from_another_at_its_index() {
    let at = |xs: &[f64]| xs.iter().map(|x| Point::new(*x, 0.0)).collect::<Vec<_>>();
    let then = at(&[0.0, 10.0, 25.0]);
    assert!(!point_replaced(&then, &at(&[0.0, 15.0, 25.0]), 1), "only the point moved");
    assert!(!point_replaced(&then, &at(&[0.0, 10.0]), 1), "a later point was deleted");
    assert!(!point_replaced(&then, &at(&[10.0, 20.0, 35.0]), 1), "the art moved by the distance between two points");
    assert!(!point_replaced(&then, &at(&[1.0, 21.0, 51.0]), 1), "the art was scaled");
    assert!(!point_replaced(&then, &at(&[0.0, 20.0, 50.0]), 1), "the art was scaled about its first point");
    assert!(!point_replaced(&at(&[0.0, 10.0, 20.0, 35.0]), &at(&[0.0, 20.0, 40.0, 70.0]), 1), "the scaled point lands on an old point");
    assert!(point_replaced(&then, &at(&[0.0, 25.0]), 1), "the point was deleted");
    assert!(point_replaced(&then, &at(&[0.0, 25.0, 40.0]), 1), "the point was deleted and another one added");
    assert!(point_replaced(&then, &at(&[0.0, 10.0]), 2), "the last point was deleted");
    assert!(point_replaced(&at(&[0.0, 10.0, 10.0]), &at(&[0.0, 10.0]), 1), "one coincident point was deleted");
}

/// Two stops can share an offset: the second does not stand for the first once that is deleted.
#[test]
fn a_gradient_picker_does_not_recolor_a_stop_at_the_same_offset() {
    let (mut app, ctx) = app();
    let stop = |offset: f64, color: &str| json!({"offset": offset, "color": color});
    let stops = json!([stop(0.0, "#ff0000"), stop(0.5, "#00ff00"), stop(0.5, "#0000ff"), stop(1.0, "#ffff00")]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { index: 1, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    let fewer = json!([stop(0.0, "#ff0000"), stop(0.5, "#0000ff"), stop(1.0, "#ffff00")]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": fewer})).unwrap();
    assert!(target.paint_row_problem(&app).is_some());
}

#[test]
fn a_gradient_picker_does_not_recolor_a_reversed_gradient() {
    let (mut app, ctx) = app();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = app.color_dialogs.pickers.last().unwrap().target.clone();
    assert!(matches!(target, Target::GradientStop { index: 0, .. }), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());
    app.run("paint.editGradient", json!({"stroke": false, "reverse": true})).unwrap();
    assert!(target.paint_row_problem(&app).is_some());
    let (before, steps) = (app.session.doc().unwrap().doc.clone(), undo_len(&app));
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(undo_len(&app), steps);
}

/// A picker does not recolor the freeform point or stop that takes its index when the one it opened on is deleted, on
/// selected characters and on a whole object.
#[test]
fn a_gradient_picker_does_not_recolor_what_took_its_index() {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    let fewer = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ffff00"}]);
    for (characters, kind) in [(true, "freeform"), (false, "freeform"), (true, "linear"), (false, "linear")] {
        let case = format!("characters {characters}, {kind}");
        let (mut app, ctx) = app();
        if characters {
            let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
            app.select_tool("type");
            app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        }
        app.run("paint.setFill", json!({"gradient": {"kind": kind, "stops": stops.clone()}})).unwrap();
        let (select, delete, params) = match kind {
            "freeform" => ("paint.freeform.selectPoint", "paint.freeform.deletePoint", json!({"index": 1, "stroke": false})),
            _ => ("gradient.selectStop", "paint.editGradient", json!({"stops": fewer.clone(), "stroke": false})),
        };
        let open = |app: &mut VectorcraftApp| {
            app.run(select, json!({"index": 1})).unwrap();
            app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
            frame(app, &ctx);
            let target = app.color_dialogs.pickers.last().unwrap().target.clone();
            assert!(matches!(target, Target::FreeformPoint { index: 1, .. } | Target::GradientStop { index: 1, .. }), "{case}: {target:?}");
            assert!(target.paint_row_problem(app).is_none(), "{case}");
            target
        };
        let target = open(&mut app);
        set_hex(&mut app, &ctx, "#008000");
        assert!(target.paint_row_problem(&app).is_none(), "{case}: its own preview");
        cancel(&mut app, &ctx);

        let target = open(&mut app);
        app.run("object.move", json!({"dx": 7, "dy": 3})).unwrap();
        assert!(target.paint_row_problem(&app).is_none(), "{case}: the art moved with its gradient");
        app.run(delete, params).unwrap();
        assert!(target.paint_row_problem(&app).is_some(), "{case}");
        let (before, steps) = (app.session.doc().unwrap().doc.clone(), undo_len(&app));
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);
        assert_eq!(app.session.doc().unwrap().doc, before, "{case}");
        assert_eq!(undo_len(&app), steps, "{case}");
        assert_eq!(app.ui.status, "The gradient changed while the Color Picker was open. Reopen this dialog to continue.", "{case}");
    }
}

#[test]
fn a_gradient_picker_opened_on_type_keeps_its_gradient_when_characters_are_selected() {
    let (mut app, _) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    let owner = app.session.proxy_source_id(false);
    let original = current_gradient_stops(&app, false, owner, false).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    let stops = json!([{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"stops": stops})).unwrap();
    assert_ne!(current_gradient_stops(&app, false, None, false).unwrap(), original, "the proxy shows the selected characters");
    assert_eq!(current_gradient_stops(&app, false, owner, false).unwrap(), original, "the type object's own gradient");
}

fn area_type(app: &mut VectorcraftApp) -> Value {
    let text = json!({"x": 20, "y": 100, "area": {"width": 80, "height": 60}, "text": "Hi"});
    json!({"ids": [app.run("text.create", text).unwrap()["id"]]})
}

#[test]
fn a_gradient_picker_recolors_the_frame_with_solid_or_gradient_characters() {
    for (kind, paint) in [
        ("solid", json!({"color": "#8030c0"})),
        ("gradient", json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})),
    ] {
        let (mut app, ctx) = app();
        let object = area_type(&mut app);
        app.run("select.set", object.clone()).unwrap();
        app.run("paint.setFill", paint).unwrap();
        let characters = paint_of(&app, false);

        app.run("select.typePath", object.clone()).unwrap();
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        app.run("paint.editGradient", json!({"kind": "linear", "stops": stops, "stroke": false})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        let target = &app.color_dialogs.pickers.last().unwrap().target;
        assert!(
            matches!(target, Target::GradientStop { owner: Some((_, Some(0))), type_paths, index: 1, .. } if type_paths.len() == 1),
            "{kind}: {target:?}"
        );
        assert!(target.paint_row_problem(&app).is_none(), "{kind}");

        let steps = undo_len(&app);
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);
        assert_eq!(undo_len(&app), steps + 1, "{kind}");
        let Paint::Gradient(frame) = paint_of(&app, false) else { panic!("expected a frame gradient") };
        assert_eq!(frame.gradient.stops[0].color.to_hex(), "#ffffff", "{kind}");
        assert_eq!(frame.gradient.stops[1].color.to_hex(), "#008000", "{kind}");
        app.run("select.set", object).unwrap();
        assert_eq!(paint_of(&app, false), characters, "{kind}");
    }
}

#[test]
fn a_picker_recolors_one_stop_on_each_selected_frame() {
    for item in [None, Some(0)] {
        let (mut app, ctx) = app();
        let frames = [area_type(&mut app), area_type(&mut app)];
        let other_colors = ["#ff0000", "#0000ff"];
        for (frame, color) in frames.iter().zip(other_colors) {
            app.run("select.typePath", frame.clone()).unwrap();
            let stops = json!([{"offset": 0, "color": color}, {"offset": 1, "color": "#ffffff"}]);
            app.run("paint.editGradient", json!({"kind": "linear", "stops": stops, "stroke": false})).unwrap();
        }

        app.run("select.typePath", json!({"ids": [frames[0]["ids"][0], frames[1]["ids"][0]]})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": item})).unwrap();
        assert_eq!(app.session.proxy_source_id(false).unwrap().1, item);
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);

        for (frame, color) in frames.into_iter().zip(other_colors) {
            app.run("select.typePath", frame).unwrap();
            let Paint::Gradient(gradient) = paint_of(&app, false) else { panic!("expected a frame gradient") };
            assert_eq!(gradient.gradient.stops[0].color.to_hex(), color);
            assert_eq!(gradient.gradient.stops[1].color.to_hex(), "#008000");
        }
    }
}

#[test]
fn a_point_picker_detects_a_point_deleted_from_the_second_frame() {
    let (mut app, _) = app();
    let first = area_type(&mut app);
    let second = area_type(&mut app);
    let both = json!({"ids": [first["ids"][0], second["ids"][0]]});
    app.run("select.typePath", both.clone()).unwrap();
    app.run("paint.editGradient", json!({"kind": "freeform", "stroke": false})).unwrap();
    let index = app.session.proxy_freeform(false).unwrap().0.points.len() - 1;
    app.run("paint.freeform.selectPoint", json!({"index": index})).unwrap();
    let (target, _, _) = proxy_target(&app, false, None);
    assert!(matches!(&target, Target::FreeformPoint { index: picked, .. } if *picked == index));
    assert!(target.paint_row_problem(&app).is_none());

    app.run("select.typePath", second).unwrap();
    app.run("paint.freeform.deletePoint", json!({"index": index, "stroke": false})).unwrap();
    app.run("select.typePath", both).unwrap();
    assert_eq!(app.session.proxy_freeform(false).unwrap().0.points.len(), index + 1);
    assert!(target.paint_row_problem(&app).is_some());
}

#[test]
fn a_frame_gradient_picker_rejects_selecting_the_whole_type_object() {
    let (mut app, _) = app();
    let second = area_type(&mut app);
    let object = area_type(&mut app);
    app.run("select.set", object.clone()).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    let edit = json!({"kind": "linear", "stops": stops, "stroke": false});
    app.run("paint.editGradient", edit.clone()).unwrap();
    app.run("select.typePath", object.clone()).unwrap();
    app.run("paint.editGradient", edit).unwrap();
    let owner = app.session.proxy_source_id(false);
    let (target, _, _) = proxy_target(&app, false, None);
    assert!(matches!(&target, Target::GradientStop { type_paths, .. } if type_paths.len() == 1), "{target:?}");
    assert!(target.paint_row_problem(&app).is_none());

    app.run("select.typePath", json!({"ids": second["ids"], "mode": "add"})).unwrap();
    assert_eq!(app.session.proxy_source_id(false), owner);
    assert!(target.paint_row_problem(&app).is_some());

    app.run("select.set", object).unwrap();
    assert_eq!(app.session.proxy_source_id(false), owner);
    assert!(target.paint_row_problem(&app).is_some());
}

/// The paint shown by the fill (or stroke) proxy.
fn paint_of(app: &VectorcraftApp, stroke: bool) -> Paint {
    let (fill, line) = crate::panels::current_paints(app);
    if stroke { line } else { fill }
}

fn set_cmd(stroke: bool) -> &'static str {
    if stroke { "paint.setStroke" } else { "paint.setFill" }
}

/// [`app`] with global swatch "Ink" (a spot color with `spot`).
fn app_with_ink(spot: bool) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = app();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0066cc", "global": true, "spot": spot})).unwrap();
    (app, ctx)
}

/// OK with the color left as it opened keeps a fill's or stroke's global or spot swatch, its tint
/// and the document's undo history, and the paint still follows its swatch.
#[test]
fn unchanged_picker_ok_keeps_the_swatch_link_and_tint() {
    for (spot, stroke, tint) in [(false, false, 100), (false, true, 40), (true, false, 40), (true, true, 100)] {
        let (mut app, ctx) = app_with_ink(spot);
        app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": tint})).unwrap();
        let (paint, before) = (paint_of(&app, stroke), undo_len(&app));
        assert!(matches!(&paint, Paint::Solid { swatch: Some(n), .. } if n == "Ink"));
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, stroke), paint, "spot {spot} stroke {stroke} tint {tint}");
        assert_eq!(undo_len(&app), before);
        assert_eq!(app.ui.color_guide_spot.is_some(), spot, "the Color Guide's base is the spot color's tint");
        app.run("swatch.edit", json!({"name": "Ink", "color": "#cc2200"})).unwrap();
        assert_ne!(paint_of(&app, stroke).color(), paint.color(), "the paint follows its swatch");
        if spot {
            assert_eq!(crate::panels::color_guide::base_color(&app), paint_of(&app, stroke).color().unwrap());
        }
    }
}

/// OK with the color left as it opened keeps an unlinked paint's own color model: gray, and RGB in
/// a CMYK document.
#[test]
fn unchanged_picker_ok_keeps_the_color_model() {
    for stroke in [false, true] {
        let (mut app, ctx) = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        for color in [Color::gray(0.4), Color::rgb(1.0, 0.5, 0.0)] {
            app.run(set_cmd(stroke), json!({"color": color_json(&color), "keepModel": true})).unwrap();
            assert_eq!(paint_of(&app, stroke), Paint::solid(color));
            let before = undo_len(&app);
            app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
            frame(&mut app, &ctx);
            ok(&mut app, &ctx);
            assert_eq!(paint_of(&app, stroke), Paint::solid(color), "stroke {stroke}");
            assert_eq!(undo_len(&app), before);
        }
    }
}

/// A color changed and then set back to the one the picker opened with is unchanged: OK rolls the
/// preview back, and the swatch link of the fill, the stroke or the gradient stop stays.
#[test]
fn a_color_set_back_before_ok_keeps_the_swatch_link() {
    let gradient = json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]}});
    for (stroke, params) in [(false, json!({"swatch": "Ink"})), (true, json!({"swatch": "Ink"})), (false, gradient)] {
        let (mut app, ctx) = app_with_ink(true);
        app.run(set_cmd(stroke), params).unwrap();
        let (paint, before) = (paint_of(&app, stroke), undo_len(&app));
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        set_hex(&mut app, &ctx, "#ff0000");
        assert_ne!(paint_of(&app, stroke), paint, "the preview shows the new color");
        set_hex(&mut app, &ctx, "#0066cc");
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, stroke), paint);
        assert_eq!(undo_len(&app), before);
        assert!(!app.session.in_interaction());
    }
}

/// CMYK inks picked over an RGB fill are a change, also when they show the fill's own color.
#[test]
fn ok_writes_inks_that_show_the_color_it_opened_with() {
    let (mut app, ctx) = app();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let (id, start) = (id(&app), app.color_dialogs.pickers.last().unwrap().start);
    let inks = PickedColor::cmyk(start, [0.0, 0.0, 0.0, 100.0]);
    app.dialogs().unwrap().with(|h| h.get_mut_by_id::<ColorPickerDialog>(id).unwrap().set_color(inks));
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false).color(), Some(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
}

/// With several objects of different fills, OK on the color shown gives them all that paint, its
/// swatch and tint included.
#[test]
fn unchanged_picker_ok_gives_a_mixed_selection_the_whole_paint() {
    let (mut app, ctx) = app_with_ink(true);
    let a = app.session.doc().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    let paint = paint_of(&app, false);
    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
    let b = app.session.doc().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(paint_of(&app, false), paint, "the proxy shows the first object's fill");
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    let doc = &app.session.doc().unwrap().doc;
    for id in [a, b] {
        assert_eq!(doc.node(id).unwrap().appearance.paint_at(None, true), Some(&paint));
    }
}

/// Objects of one color that differ in their swatch link or tint take the whole paint too.
#[test]
fn unchanged_picker_ok_links_an_object_of_the_same_color_to_the_swatch() {
    let (mut app, ctx) = app_with_ink(false);
    let a = app.session.doc().unwrap().selection.objects[0];
    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
    let b = app.session.doc().unwrap().selection.objects[0];
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    for stroke in [false, true] {
        app.run(set_cmd(stroke), json!({"ids": [a.0], "swatch": "Ink"})).unwrap();
        app.run(set_cmd(stroke), json!({"ids": [b.0], "color": "#0066cc"})).unwrap();
        let paint = paint_of(&app, stroke);
        assert!(matches!(&paint, Paint::Solid { swatch: Some(n), .. } if n == "Ink"));
        let before = undo_len(&app);
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        for id in [a, b] {
            assert_eq!(app.session.doc().unwrap().doc.node(id).unwrap().appearance.paint_at(None, !stroke), Some(&paint));
        }
        assert_eq!(undo_len(&app), before + 1);
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        assert_eq!(undo_len(&app), before + 1, "both objects have the paint now");
    }
}

/// An empty group can put the defaults behind the proxy while later objects remain paint targets.
/// Both paint kinds assign a differing complete paint and skip an edit once every target matches.
/// Uses two fresh documents and dialog confirmation passes to check assignment and undo history.
#[test]
fn unchanged_picker_ok_compares_targets_with_the_shown_default() {
    for stroke in [false, true] {
        let (mut app, ctx) = app_with_ink(true);
        let rect = app.session.doc().unwrap().selection.objects[0];
        app.run(set_cmd(stroke), json!({"color": "#ff0000"})).unwrap();
        let group = app
            .session
            .edit("Empty group", |doc, _| {
                let id = doc.alloc_id();
                doc.insert(doc.default_layer(), 0, vectorcraft_doc::Node::group(id, vec![]))?;
                Ok(id)
            })
            .unwrap();
        app.run("select.set", json!({"ids": [group.0, rect.0]})).unwrap();
        app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40, "defaultsOnly": true})).unwrap();
        let paint = paint_of(&app, stroke);
        assert_eq!(app.session.proxy_source_id(stroke), None);
        assert!(!app.session.proxy_shows_all(stroke));
        let before = undo_len(&app);
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        assert_eq!(app.session.doc().unwrap().doc.node(rect).unwrap().appearance.paint_at(None, !stroke), Some(&paint));
        assert_eq!(undo_len(&app), before + 1);
        assert!(app.session.proxy_shows_all(stroke));
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        ok(&mut app, &ctx);
        assert_eq!(undo_len(&app), before + 1, "matching targets add no undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_ne!(app.session.doc().unwrap().doc.node(rect).unwrap().appearance.paint_at(None, !stroke), Some(&paint));
    }
}

/// Each target resolves the active row independently. Missing and wrong-kind rows paint all
/// characters; an existing aligned row leaves differing characters alone. Both paint kinds also
/// keep matching rows and runs without an undo step. Uses eight documents and two confirmations each.
#[test]
fn unchanged_picker_ok_resolves_each_text_appearance_row() {
    use vectorcraft_doc::{AppearanceItem, FillLayer, NodeId, NodeKind, StrokeLayer};
    for stroke in [false, true] {
        for row in ["missing", "wrong kind", "aligned", "matching runs"] {
            let (mut app, ctx) = app_with_ink(true);
            let rect = app.session.doc().unwrap().selection.objects[0];
            let text = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "AB"})).unwrap()["id"].as_u64().unwrap());
            app.run("select.set", json!({"ids": [rect.0]})).unwrap();
            app.run(if stroke { "appearance.addStroke" } else { "appearance.addFill" }, json!({})).unwrap();
            let index =
                app.session.doc().unwrap().doc.node(rect).unwrap().appearance.items.iter().rposition(|item| item.is_fill() != stroke).unwrap();
            app.run("appearance.setActiveItem", json!({"index": index})).unwrap();
            app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
            let paint = paint_of(&app, stroke);
            let stack = app.session.doc().unwrap().doc.node(rect).unwrap().appearance.clone();
            let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            let n = doc.node_mut(text).unwrap();
            if row == "aligned" {
                n.appearance = stack;
                // An extra row shifts the matching row away from its index in the rectangle.
                n.appearance.items.insert(
                    0,
                    if stroke {
                        AppearanceItem::Fill(FillLayer::new(Paint::None))
                    } else {
                        AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0))
                    },
                );
            } else {
                n.appearance.items.clear();
                if row == "wrong kind" {
                    n.appearance.items.resize(
                        index + 1,
                        if stroke {
                            AppearanceItem::Fill(FillLayer::new(Paint::None))
                        } else {
                            AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0))
                        },
                    );
                }
            }
            let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
            let mut second = t.runs[0].clone();
            t.runs[0].text = "A".into();
            second.text = "B".into();
            *if stroke { &mut t.runs[0].style.stroke } else { &mut t.runs[0].style.fill } = paint.clone();
            *if stroke { &mut second.style.stroke } else { &mut second.style.fill } =
                if row == "matching runs" { paint.clone() } else { Paint::solid(Color::BLACK) };
            t.runs.push(second);
            let original = t.runs.clone();
            app.run("select.set", json!({"ids": [rect.0, text.0]})).unwrap();
            app.run("appearance.setActiveItem", json!({"index": index})).unwrap();
            let changes = row == "missing" || row == "wrong kind";
            assert_eq!(app.session.proxy_shows_all(stroke), !changes, "{row}, stroke={stroke}");
            let before = undo_len(&app);
            for _ in 0..2 {
                app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
                frame(&mut app, &ctx);
                ok(&mut app, &ctx);
                let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(text).unwrap().kind else { panic!("expected type") };
                assert_eq!(t.runs.len(), original.len());
                if changes {
                    assert!(t.runs.iter().all(|r| (if stroke { &r.style.stroke } else { &r.style.fill }) == &paint));
                } else {
                    assert_eq!(t.runs, original, "row edits leave character paints alone");
                }
                assert_eq!(undo_len(&app), before + usize::from(changes));
                assert!(app.session.proxy_shows_all(stroke));
            }
            if changes {
                app.run("edit.undo", json!({})).unwrap();
                let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(text).unwrap().kind else { panic!("expected type") };
                assert_eq!(t.runs, original);
            }
        }
    }
}

/// Synthetic two-run type in a dynamic symbol. The runs look alike but may differ in link or tint.
fn symbol_type_picker(stroke: bool, second_tint: Option<f32>) -> (VectorcraftApp, egui::Context, vectorcraft_doc::NodeId) {
    use vectorcraft_doc::{NodeId, NodeKind};
    let (mut app, ctx) = app();
    let text = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "AB"})).unwrap()["id"].as_u64().unwrap());
    app.run("swatch.new", json!({"name": "Ink", "color": "#ffffff", "spot": true})).unwrap();
    app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(text).unwrap().kind else { panic!("expected type") };
    let mut second = t.runs[0].clone();
    t.runs[0].text = "A".into();
    second.text = "B".into();
    let paint = if stroke { &mut second.style.stroke } else { &mut second.style.fill };
    *paint = second_tint.map_or_else(|| Paint::solid(Color::WHITE), |tint| Paint::Solid { color: Color::WHITE, swatch: Some("Ink".into()), tint });
    t.runs.push(second);
    let instance = NodeId(app.run("symbol.new", json!({"name": "Type", "type": "dynamic"})).unwrap()["id"].as_u64().unwrap());
    app.run("symbol.instance.selectPart", json!({"id": instance.0, "path": []})).unwrap();
    (app, ctx, instance)
}

/// Unchanged OK assigns the complete first paint to every symbol text run, but matching runs add no edit.
/// Uses six fresh documents and dialog confirmation passes to cover both paint kinds and link/tint differences.
#[test]
fn unchanged_picker_ok_compares_all_symbol_text_runs() {
    use vectorcraft_doc::{NodeKind, symbol_overrides};
    for stroke in [false, true] {
        for second_tint in [None, Some(0.8), Some(0.4)] {
            let (mut app, ctx, instance) = symbol_type_picker(stroke, second_tint);
            let paint = paint_of(&app, stroke);
            let matches = second_tint == Some(0.4);
            assert_eq!(app.session.proxy_shows_all(stroke), matches);
            let art = app.session.doc().unwrap().doc.symbols[0].art.clone();
            let NodeKind::Text(original) = &art.kind else { panic!("expected symbol type") };
            let before = undo_len(&app);
            app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
            frame(&mut app, &ctx);
            ok(&mut app, &ctx);
            let doc = &app.session.doc().unwrap().doc;
            let resolved = symbol_overrides::dynamic_art(&art, doc.node(instance).unwrap());
            let NodeKind::Text(t) = &resolved.kind else { panic!("expected resolved type") };
            assert_eq!(t.runs.len(), original.runs.len(), "all original text runs survive");
            assert!(t.runs.iter().all(|r| (if stroke { &r.style.stroke } else { &r.style.fill }) == &paint));
            assert_eq!(doc.symbols[0].art, art, "the definition keeps its original runs");
            assert_eq!(undo_len(&app), before + usize::from(!matches));
            assert!(app.session.proxy_shows_all(stroke), "existing overrides count");
            app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
            frame(&mut app, &ctx);
            ok(&mut app, &ctx);
            assert_eq!(undo_len(&app), before + usize::from(!matches), "matching resolved runs add no undo step");
            if !matches {
                app.run("edit.undo", json!({})).unwrap();
                assert!(!app.session.proxy_shows_all(stroke), "Undo restores the differing runs");
            }
        }
    }
}

/// A stale symbol part cannot establish that all paints match or silently accept an unchanged OK.
/// Checks both paint kinds through dialog confirmation so a command error cannot update history or the guide.
#[test]
fn unchanged_picker_ok_refuses_a_missing_symbol_part() {
    for stroke in [false, true] {
        let (mut app, ctx, _) = symbol_type_picker(stroke, None);
        app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        frame(&mut app, &ctx);
        let selection = &mut app.session.doc_mut().unwrap().selection;
        selection.symbol_part.as_mut().unwrap().instance = vectorcraft_doc::NodeId(u64::MAX);
        assert!(!app.session.proxy_shows_all(stroke));
        let doc = app.session.doc().unwrap().doc.clone();
        let before = undo_len(&app);
        let base = app.ui.color_guide_base;
        ok(&mut app, &ctx);
        assert_eq!(app.session.doc().unwrap().doc, doc);
        assert_eq!(undo_len(&app), before);
        assert_eq!(app.ui.color_guide_base, base);
        assert!(app.ui.status.contains("no such object"), "{}", app.ui.status);
    }
}

/// When the swatch is edited while the picker is open, OK with the color unchanged keeps the fill
/// in the swatch's new color, which becomes the Color Guide's base.
#[test]
fn unchanged_picker_ok_follows_a_swatch_edited_meanwhile() {
    let (mut app, ctx) = app_with_ink(false);
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    let opened = paint_of(&app, false);
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    app.run("swatch.edit", json!({"name": "Ink", "color": "#cc2200"})).unwrap();
    let (edited, before) = (paint_of(&app, false), undo_len(&app));
    assert_ne!(edited, opened);
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), edited);
    assert_eq!(undo_len(&app), before);
    assert_eq!(app.ui.color_guide_base, edited.color());
}

/// Renames keep the opening color for comparison while OK resolves the current linked paint.
/// Twelve fresh documents exercise both paint kinds and swatch kinds through three command routes.
#[test]
fn unchanged_picker_ok_follows_committed_swatch_renames() {
    for stroke in [false, true] {
        for spot in [false, true] {
            for route in ["command", "batch", "session"] {
                let (mut app, ctx) = app_with_ink(spot);
                app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
                app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
                frame(&mut app, &ctx);
                let start = app.color_dialogs.pickers.last().unwrap().start;
                let params = json!({"name": "Ink", "newName": "Renamed", "color": "#cc2200"});
                match route {
                    "batch" => {
                        app.run(
                            "command.batch",
                            json!({"commands": [
                                {"command": "swatch.edit", "params": params},
                                {"command": "swatch.edit", "params": {"name": "Renamed", "newName": "Final"}}
                            ]}),
                        )
                        .unwrap();
                    }
                    "session" => {
                        app.session.execute("swatch.edit", &params).unwrap();
                        frame(&mut app, &ctx);
                    }
                    _ => {
                        app.run("swatch.edit", params).unwrap();
                    }
                }
                let expected = paint_of(&app, stroke);
                let before = undo_len(&app);
                assert_ne!(expected.color().map(|c| srgba(&c)), Some(start));
                assert_eq!(app.color_dialogs.pickers.last().unwrap().start, start);
                ok(&mut app, &ctx);
                assert_eq!(paint_of(&app, stroke), expected, "{route}, stroke {stroke}, spot {spot}");
                assert_eq!(app.ui.color_guide_base, expected.color());
                assert_eq!(undo_len(&app), before);
            }
        }
    }
}

/// Unrelated and rolled-back renames must not redirect the remembered link.
/// Three fresh picker confirmations cover name isolation, document isolation and batch rollback.
#[test]
fn unchanged_picker_ok_ignores_unrelated_and_failed_swatch_renames() {
    for scenario in ["other swatch", "other document", "failed batch"] {
        let (mut app, ctx) = app_with_ink(true);
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        let expected = paint_of(&app, false);
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        match scenario {
            "other document" => {
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
                app.run("swatch.new", json!({"name": "Ink", "color": "#112233", "global": true})).unwrap();
                app.run("swatch.edit", json!({"name": "Ink", "newName": "Renamed"})).unwrap();
                app.run("document.activate", json!({"index": 0})).unwrap();
            }
            "failed batch" => {
                assert!(
                    app.run(
                        "command.batch",
                        json!({"commands": [
                            {"command": "swatch.edit", "params": {"name": "Ink", "newName": "Renamed"}},
                            {"command": "swatch.edit", "params": {"name": "Missing", "newName": "Never"}}
                        ]})
                    )
                    .is_err()
                );
            }
            _ => {
                app.run("swatch.new", json!({"name": "Other", "color": "#112233", "global": true})).unwrap();
                app.run("swatch.edit", json!({"name": "Other", "newName": "Renamed"})).unwrap();
            }
        }
        let before = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, false), expected, "{scenario}");
        assert_eq!(app.ui.color_guide_base, expected.color());
        assert_eq!(undo_len(&app), before);
    }
}

/// History restores the swatch's former name without detaching an unchanged picker.
/// Five fresh confirmations cover Undo, Redo, a partial chain, a batch and direct session edits.
#[test]
fn unchanged_picker_ok_follows_swatch_rename_history() {
    for route in ["undo", "redo", "chain", "batch", "session"] {
        let (mut app, ctx) = app_with_ink(true);
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        let opened = paint_of(&app, false);
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        let rename = json!({"name": "Ink", "newName": "Renamed", "color": "#cc2200"});
        if route == "batch" {
            app.run(
                "command.batch",
                json!({"commands": [
                    {"command": "swatch.edit", "params": rename},
                    {"command": "edit.undo", "params": {}}
                ]}),
            )
            .unwrap();
        } else {
            app.run("swatch.edit", rename).unwrap();
            if route == "chain" {
                app.run("swatch.edit", json!({"name": "Renamed", "newName": "Final"})).unwrap();
            }
            if route == "session" {
                app.session.execute("edit.undo", &json!({})).unwrap();
            } else {
                app.run("edit.undo", json!({})).unwrap();
            }
            if route == "redo" {
                app.run("edit.redo", json!({})).unwrap();
            }
        }
        let current = paint_of(&app, false);
        // Here Undo cancels the batch's pending rename and removes the earlier paint assignment.
        // OK must reapply the whole opening paint to the now-differing target.
        let expected = if route == "batch" {
            assert_ne!(current, opened);
            opened
        } else {
            current.clone()
        };
        let before = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, false), expected, "{route}");
        assert_eq!(app.ui.color_guide_base, expected.color());
        assert_eq!(undo_len(&app), before + usize::from(current != expected));
    }
}

/// Deletion is not an Undo: reusing an earlier name must not reconnect the captured paint.
#[test]
fn unchanged_picker_ok_does_not_relink_a_deleted_renamed_swatch() {
    let (mut app, ctx) = app_with_ink(true);
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    let opened = paint_of(&app, false).color();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    app.run("swatch.edit", json!({"name": "Ink", "newName": "Renamed"})).unwrap();
    app.run("swatch.delete", json!({"name": "Renamed"})).unwrap();
    // Restoring unrelated art cannot find a former swatch name or reconnect the paint.
    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert!(matches!(paint_of(&app, false), Paint::Solid { swatch: None, .. }));
    app.run("swatch.new", json!({"name": "Ink", "color": "#cc2200", "spot": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false).color(), opened);
    assert!(matches!(paint_of(&app, false), Paint::Solid { swatch: None, .. }));
    assert!(app.ui.color_guide_spot.is_none());
}

/// Undo and Redo of a replacement swatch cannot restore the deleted swatch's identity.
/// Both paint kinds and both the last and an intermediate name exercise unchanged confirmation.
#[test]
fn unchanged_picker_ok_does_not_relink_a_redone_replacement_swatch() {
    for (stroke, grouped) in [(false, false), (true, false), (false, true), (true, true)] {
        for (reused, replacement) in [("Middle", "#cc2200"), ("Final", "#cc2200"), ("Final", "#0066cc")] {
            let (mut app, ctx) = app_with_ink(true);
            if grouped {
                app.run("swatch.newGroup", json!({"name": "Palette", "swatches": ["Ink"]})).unwrap();
            }
            app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
            let color = paint_of(&app, stroke).color();
            app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
            frame(&mut app, &ctx);
            app.run("swatch.edit", json!({"name": "Ink", "newName": "Middle"})).unwrap();
            app.run("swatch.edit", json!({"name": "Middle", "newName": "Final"})).unwrap();
            app.run("swatch.delete", json!({"name": "Final"})).unwrap();
            app.run("swatch.new", json!({"name": reused, "color": replacement, "spot": true})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.redo", json!({})).unwrap();
            ok(&mut app, &ctx);
            assert_eq!(paint_of(&app, stroke).color(), color, "{reused}, stroke {stroke}");
            assert!(matches!(paint_of(&app, stroke), Paint::Solid { swatch: None, .. }));
            assert_eq!(app.ui.color_guide_base, color);
            assert!(app.ui.color_guide_spot.is_none());
        }
    }
}

/// Each confirmation checks that a batch's intermediate removal survives name reuse, including
/// group deletion and merging. Undo restores the original; Redo restores only the replacement.
#[test]
fn unchanged_picker_ok_tracks_swatch_removal_inside_batches() {
    check_swatch_removal_inside_batches(&["delete", "group", "merge", "unrenamed", "identical"]);
}

/// Both truncating a group and explicitly removing its swatch must end the captured identity.
#[test]
fn unchanged_picker_ok_tracks_edit_group_removal_inside_batches() {
    check_swatch_removal_inside_batches(&["editGroup empty", "editGroup null"]);
}

/// Recolor's group rewrite must deliver the same removal events as direct group edits.
#[test]
fn unchanged_picker_ok_tracks_recolor_group_removal_inside_batches() {
    check_swatch_removal_inside_batches(&["recolor empty", "recolor null"]);
}

fn check_swatch_removal_inside_batches(removals: &[&str]) {
    for stroke in [false, true] {
        for &removal in removals {
            for route in ["app", "session"] {
                for history in ["current", "undo", "redo", "failed"] {
                    let (mut app, ctx) = app_with_ink(true);
                    if matches!(removal, "group" | "editGroup empty" | "editGroup null" | "recolor empty" | "recolor null") {
                        app.run("swatch.newGroup", json!({"name": "Palette", "swatches": ["Ink"]})).unwrap();
                    }
                    app.run("swatch.new", json!({"name": "Other", "color": "#00cc66", "spot": true})).unwrap();
                    app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
                    let opened = paint_of(&app, stroke);
                    app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
                    frame(&mut app, &ctx);
                    let name = if removal == "unrenamed" { "Ink" } else { "Renamed" };
                    let replacement = if removal == "identical" { "#0066cc" } else { "#cc2200" };
                    let remove = match removal {
                        "group" => json!({"command": "swatch.delete", "params": {"name": "Palette"}}),
                        "merge" => json!({"command": "swatch.merge", "params": {"names": ["Other", "Renamed"]}}),
                        "editGroup empty" => json!({"command": "swatch.editGroup", "params": {"group": "Palette", "colors": []}}),
                        "editGroup null" => json!({"command": "swatch.editGroup", "params": {"group": "Palette", "colors": [null]}}),
                        "recolor empty" => json!({"command": "recolor.apply", "params": {"map": [], "group": "Palette", "groupColors": []}}),
                        "recolor null" => json!({"command": "recolor.apply", "params": {"map": [], "group": "Palette", "groupColors": [null]}}),
                        _ => json!({"command": "swatch.delete", "params": {"name": name}}),
                    };
                    let mut steps = vec![];
                    if removal != "unrenamed" {
                        steps.push(json!({"command": "swatch.edit", "params": {"name": "Ink", "newName": name}}));
                    }
                    steps.extend([remove, json!({"command": "swatch.new", "params": {"name": name, "color": replacement, "spot": true}})]);
                    if history == "redo" {
                        // A rename of the replacement must not make it the captured swatch either.
                        steps.push(json!({"command": "swatch.edit", "params": {"name": name, "newName": "Replacement"}}));
                    }
                    if history == "failed" {
                        steps.push(json!({"command": "swatch.edit", "params": {"name": "Missing", "newName": "Nope"}}));
                    }
                    let params = json!({"commands": steps});
                    let result = if route == "app" {
                        app.run("command.batch", params)
                    } else {
                        app.session.execute("command.batch", &params).map_err(|e| e.to_string())
                    };
                    assert_eq!(result.is_err(), history == "failed");
                    if history == "undo" || history == "redo" {
                        app.run("edit.undo", json!({})).unwrap();
                    }
                    if history == "redo" {
                        app.run("edit.redo", json!({})).unwrap();
                    }
                    ok(&mut app, &ctx);
                    let expected = if history == "undo" || history == "failed" { opened } else { Paint::solid(opened.color().unwrap()) };
                    assert_eq!(paint_of(&app, stroke), expected, "{removal}, {route}, {history}, stroke {stroke}");
                    assert_eq!(app.ui.color_guide_base, expected.color());
                    assert_eq!(app.ui.color_guide_spot.is_some(), history == "undo" || history == "failed");
                }
            }
        }
    }
}

/// A real Undo between session commands restores identity before a later rename is delivered.
#[test]
fn unchanged_picker_ok_follows_a_restored_swatch_before_the_next_frame() {
    let (mut app, ctx) = app_with_ink(true);
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Middle"})).unwrap();
    app.session.execute("swatch.delete", &json!({"name": "Middle"})).unwrap();
    app.session.execute("swatch.new", &json!({"name": "Middle", "color": "#cc2200", "spot": true})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Restored", "color": "#00cc66"})).unwrap();
    let expected = paint_of(&app, false);
    let before = undo_len(&app);
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), expected);
    assert_eq!(app.ui.color_guide_base, expected.color());
    assert_eq!(undo_len(&app), before);
}

/// Undo, Redo and canceled groups restore a link before an unrelated edit changes collection identity.
#[test]
fn unchanged_picker_ok_tracks_history_before_unrelated_swatch_edits() {
    for stroke in [false, true] {
        for restore in ["undo rename", "redo rename", "undo deletion", "cancel group", "cancel scope"] {
            for unrelated in ["new", "edit", "group"] {
                let (mut app, ctx) = app_with_ink(true);
                app.run("swatch.new", json!({"name": "Other", "color": "#cc2200"})).unwrap();
                app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
                app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
                frame(&mut app, &ctx);
                if matches!(restore, "cancel group" | "cancel scope") {
                    app.session.begin_undo_group();
                }
                let scope = (restore == "cancel scope").then(|| app.session.begin_undo_scope().unwrap());
                app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Temporary"})).unwrap();
                match restore {
                    "cancel group" => app.session.end_undo_group(true),
                    "cancel scope" => app.session.end_undo_scope(scope.unwrap(), true),
                    "undo deletion" => {
                        app.session.execute("swatch.delete", &json!({"name": "Temporary"})).unwrap();
                        app.session.execute("edit.undo", &json!({})).unwrap();
                    }
                    _ => {
                        app.session.execute("edit.undo", &json!({})).unwrap();
                        if restore == "redo rename" {
                            app.session.execute("edit.redo", &json!({})).unwrap();
                        }
                    }
                }
                let expected = paint_of(&app, stroke);
                assert!(matches!(&expected, Paint::Solid { swatch: Some(_), .. }));
                let (command, params) = match unrelated {
                    "new" => ("swatch.new", json!({"name": "Unrelated", "color": "#00cc66"})),
                    "edit" => ("swatch.edit", json!({"name": "Other", "color": "#00cc66"})),
                    _ => ("swatch.newGroup", json!({"name": "Unrelated", "swatches": ["Other"]})),
                };
                app.session.execute(command, &params).unwrap();
                let before = undo_len(&app);
                ok(&mut app, &ctx);
                assert_eq!(paint_of(&app, stroke), expected, "{restore}, {unrelated}, stroke {stroke}");
                assert_eq!(app.ui.color_guide_base, expected.color());
                assert!(app.ui.color_guide_spot.is_some());
                assert_eq!(undo_len(&app), before);
            }
        }
    }
}

/// Removal events queued before opening belong to older dialogs, not a picker on the replacement.
#[test]
fn unchanged_picker_ok_keeps_a_replacement_link_when_opened_after_session_edits() {
    let (mut app, ctx) = app_with_ink(true);
    app.session.execute("swatch.delete", &json!({"name": "Ink"})).unwrap();
    app.session.execute("swatch.new", &json!({"name": "Ink", "color": "#cc2200", "spot": true})).unwrap();
    app.session.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 40})).unwrap();
    let expected = paint_of(&app, false);
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let before = undo_len(&app);
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), expected);
    assert_eq!(app.ui.color_guide_base, expected.color());
    assert!(app.ui.color_guide_spot.is_some());
    assert_eq!(undo_len(&app), before);
}

/// A real history restore reattaches the original, including after a replacement used its name.
#[test]
fn unchanged_picker_ok_restores_the_original_after_undoing_name_reuse() {
    for (reuse, grouped) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut app, ctx) = app_with_ink(true);
        if grouped {
            app.run("swatch.newGroup", json!({"name": "Palette", "swatches": ["Ink"]})).unwrap();
        }
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        app.run("swatch.edit", json!({"name": "Ink", "newName": "Middle"})).unwrap();
        app.run("swatch.edit", json!({"name": "Middle", "newName": "Final"})).unwrap();
        let original = paint_of(&app, false);
        app.run("swatch.delete", json!({"name": "Final"})).unwrap();
        if reuse {
            app.run("swatch.new", json!({"name": "Middle", "color": "#cc2200", "spot": true})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.redo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
        }
        app.run("edit.undo", json!({})).unwrap();
        // Cross both rename directions while the original exists again.
        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.redo", json!({})).unwrap();
        let before = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, false), original);
        assert_eq!(app.ui.color_guide_base, original.color());
        assert_eq!(undo_len(&app), before);
    }
}

/// Rename operation states remain identifiable when several session edits run before a frame.
#[test]
fn unchanged_picker_ok_follows_unpumped_rename_history() {
    let (mut app, ctx) = app_with_ink(true);
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Middle"})).unwrap();
    app.session.execute("swatch.edit", &json!({"name": "Middle", "newName": "Final"})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    let expected = paint_of(&app, false);
    let before = undo_len(&app);
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), expected);
    assert_eq!(app.ui.color_guide_base, expected.color());
    assert_eq!(undo_len(&app), before);
}

/// A paint already unlinked by deletion remains completely unchanged when its picker opens later.
#[test]
fn unchanged_picker_ok_keeps_a_paint_unlinked_before_opening() {
    let (mut app, ctx) = app_with_ink(true);
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    app.run("swatch.delete", json!({"name": "Ink"})).unwrap();
    let expected = paint_of(&app, false);
    let before = undo_len(&app);
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), expected);
    assert_eq!(undo_len(&app), before);
    assert_eq!(app.ui.color_guide_base, expected.color());
}

/// A deleted swatch cannot be reapplied by an unchanged OK; its visible color becomes an unlinked base.
/// Uses a fresh document and dialog confirmation to delete the swatch between opening and OK.
#[test]
fn unchanged_picker_ok_keeps_the_color_after_its_swatch_is_deleted() {
    let (mut app, ctx) = app_with_ink(true);
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    let color = paint_of(&app, false).color();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    app.run("swatch.delete", json!({"name": "Ink"})).unwrap();
    ok(&mut app, &ctx);
    let paint = paint_of(&app, false);
    assert_eq!(paint.color(), color);
    assert!(matches!(paint, Paint::Solid { swatch: None, .. }));
    assert_eq!(app.ui.color_guide_base, color);
    assert!(app.ui.color_guide_spot.is_none());
    assert!(app.color_dialogs.pickers.is_empty(), "the missing swatch does not leave a failed confirmation open");
}

#[test]
fn unchanged_gradient_picker_ok_leaves_gradient_unchanged() {
    let (mut app, ctx) = app();
    let stops = json!([
        {"offset": 0, "color": "#112233"},
        {"offset": 1, "color": "#445566"},
    ]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = undo_len(&app);

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);

    assert_eq!(gradient_stop_hexes(&app, false), vec!["#112233", "#445566"]);
    assert_eq!(undo_len(&app), before);
}

#[test]
fn freeform_gradient_picker_edits_selected_point() {
    let (mut app, ctx) = app();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    app.run("paint.freeform.addPoint", json!({"at": [35, 35], "color": "#123456"})).unwrap();
    let before = undo_len(&app);

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#abcdef");
    ok(&mut app, &ctx);

    let (fill, _) = crate::panels::current_paints(&app);
    let Paint::Gradient(g) = fill else { panic!("expected freeform gradient") };
    let pts = crate::panels::gradient::shown_points(&g);
    let sel = app.session.selected_freeform_point().unwrap();
    assert_eq!(pts.points[sel].color.to_hex(), "#abcdef");
    assert_eq!(undo_len(&app), before + 1);
}

#[test]
fn freeform_gradient_picker_edits_point_six_on_wide_art() {
    let (mut app, ctx) = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 70, "width": 120, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    let mut expected = app.session.proxy_freeform(false).unwrap().0.points;
    assert_eq!(expected.len(), 8);
    app.run("paint.freeform.selectPoint", json!({"index": 6})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    let target = &app.color_dialogs.pickers.last().unwrap().target;
    assert!(matches!(target, Target::FreeformPoint { index: 6, .. }), "{target:?}");

    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let actual = app.session.proxy_freeform(false).unwrap().0.points;
    assert_eq!(actual[6].color.to_hex(), "#008000");
    expected[6].color = actual[6].color;
    assert_eq!(actual, expected);
}

/// Recolors a white and black freeform default for the fill or stroke through the picker and checks that its first stop
/// takes the color.
fn recolor_freeform_default(app: &mut VectorcraftApp, ctx: &egui::Context, stroke: bool) {
    app.run("paint.toggleActive", json!({"fill": !stroke})).unwrap();
    let before = undo_len(app);
    app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
    frame(app, ctx);
    assert_eq!(app.color_dialogs.pickers.last().unwrap().start, srgba(&Color::WHITE), "opens on the first stop");
    set_hex(app, ctx, "#123456");
    ok(app, ctx);
    assert_eq!(gradient_stop_hexes(app, stroke), vec!["#123456", "#000000"], "the default's first stop takes the color");
    assert_eq!(undo_len(app), before, "a default is not a document edit");
}

/// With nothing selected, the picker recolors a freeform gradient that is the default for new art, and the next object is
/// drawn with the color.
#[test]
fn freeform_default_takes_the_picked_color() {
    for stroke in [false, true] {
        let (mut app, ctx) = app();
        app.run("select.set", json!({"ids": []})).unwrap();
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        let cmd = if stroke { "paint.setStroke" } else { "paint.setFill" };
        app.run(cmd, json!({"gradient": {"kind": "freeform", "stops": stops}})).unwrap();
        recolor_freeform_default(&mut app, &ctx, stroke);

        app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
        let st = app.session.doc().unwrap();
        let drawn = st.doc.node(st.selection.objects[0]).unwrap().appearance.paint_at(None, !stroke).cloned();
        let Some(Paint::Gradient(g)) = drawn else { panic!("expected a gradient, got {drawn:?}") };
        assert_eq!(g.gradient.kind, vectorcraft_color::GradientKind::Freeform);
        let hexes: Vec<_> = crate::panels::gradient::shown_points(&g).points.iter().map(|p| p.color.to_hex()).collect();
        assert!(hexes.contains(&"#123456".to_string()) && !hexes.contains(&"#ffffff".to_string()), "drawn with {hexes:?}");
    }
}

/// A targeted layer without art leaves the default for new art behind the proxy, and the picker recolors it.
#[test]
fn freeform_default_behind_an_empty_layer_takes_the_picked_color() {
    let (mut app, ctx) = app();
    app.run("select.set", json!({"ids": []})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform", "stops": stops}})).unwrap();
    app.run("layer.new", json!({})).unwrap();
    let layer = app.session.doc().unwrap().active_layer.unwrap();
    app.run("layer.target", json!({"id": layer.0})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.subjects(), [layer], "the empty layer is targeted");
    recolor_freeform_default(&mut app, &ctx, false);
}

#[test]
fn freeform_default_behind_an_empty_group_leaves_the_selected_rectangle_unchanged() {
    let (mut app, ctx) = app();
    let rect = app.session.doc().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
    let group = app
        .session
        .edit("Empty group", |doc, _| {
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, vectorcraft_doc::Node::group(id, vec![]))?;
            Ok(id)
        })
        .unwrap();
    app.run("select.set", json!({"ids": [group.0, rect.0]})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform", "stops": stops}, "defaultsOnly": true})).unwrap();
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects, [group, rect]);
    assert_eq!(app.session.proxy_source_id(false), None);
    let before = st.doc.node(rect).unwrap().appearance.clone();
    let steps = undo_len(&app);

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    assert!(matches!(app.color_dialogs.pickers.last().unwrap().target, Target::GradientStop { owner: None, index: 0, .. }));
    set_hex(&mut app, &ctx, "#123456");
    assert!(!app.session.in_interaction());
    assert_eq!(gradient_stop_hexes(&app, false), vec!["#ffffff", "#000000"]);
    ok(&mut app, &ctx);

    assert_eq!(gradient_stop_hexes(&app, false), vec!["#123456", "#000000"]);
    assert_eq!(app.session.doc().unwrap().doc.node(rect).unwrap().appearance, before);
    assert_eq!(undo_len(&app), steps);
}

/// A picker opened on a gradient default closes without a change when a selection puts art behind the proxy.
#[test]
fn a_gradient_default_picker_leaves_art_selected_later_unchanged() {
    for kind in ["linear", "freeform"] {
        let (mut app, ctx) = app();
        let id = app.session.doc().unwrap().selection.objects[0];
        app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        app.run("paint.setFill", json!({"gradient": {"kind": kind}})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
        frame(&mut app, &ctx);
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        let before = app.session.doc().unwrap().doc.node(id).unwrap().appearance.clone();
        let steps = undo_len(&app);
        set_hex(&mut app, &ctx, "#ff0000");
        ok(&mut app, &ctx);
        assert_eq!(app.session.doc().unwrap().doc.node(id).unwrap().appearance, before, "{kind}: the art is as it was");
        assert_eq!(undo_len(&app), steps, "{kind}");
        assert_eq!(app.ui.status, "The gradient changed while the Color Picker was open. Reopen this dialog to continue.");
    }
}

/// The picker for the proxy behind opens on its gradient's first stop, whichever stop of the active proxy's is selected.
#[test]
fn the_active_proxys_selected_stop_is_not_the_other_proxys() {
    let (mut app, ctx) = app();
    app.run("select.set", json!({"ids": []})).unwrap();
    for cmd in ["paint.setFill", "paint.setStroke"] {
        app.run(cmd, json!({"gradient": {"kind": "freeform"}})).unwrap();
    }
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": true})).unwrap();
    frame(&mut app, &ctx);
    assert!(matches!(app.color_dialogs.pickers.last().unwrap().target, Target::GradientStop { stroke: true, index: 0, .. }));
}

#[test]
fn gradient_picker_leaves_other_selected_gradients_unchanged() {
    let (mut app, ctx) = app();
    let id_a = app.session.doc().unwrap().selection.objects[0];
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}),
    )
    .unwrap();

    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
    let id_b = app.session.doc().unwrap().selection.objects[0];
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#00ff00"}]}}),
    )
    .unwrap();

    app.run("select.all", json!({})).unwrap();
    assert_eq!(app.session.proxy_source_id(false), Some((id_a, None)), "A is the first selected object (proxy owner)");
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#ff0000");
    ok(&mut app, &ctx);

    let stop_hexes = |id: NodeId| -> Vec<String> {
        let doc = &app.session.doc().unwrap().doc;
        let Paint::Gradient(g) = doc.node(id).unwrap().appearance.paint_at(None, true).unwrap() else {
            panic!("expected gradient");
        };
        g.gradient.stops.iter().map(|s| s.color.to_hex()).collect()
    };
    assert_eq!(stop_hexes(id_a), vec!["#ffffff", "#ff0000"]);
    assert_eq!(stop_hexes(id_b), vec!["#0000ff", "#00ff00"]);
}

#[test]
fn gradient_picker_edits_active_appearance_fill_row() {
    let (mut app, ctx) = app();
    let id = app.session.doc().unwrap().selection.objects[0];
    // Lower fill (item 0): [#112233, #445566]; upper fill (item 2 after Stroke at 1): [#0000ff, #00ff00].
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#112233"}, {"offset": 1, "color": "#445566"}]}}),
    )
    .unwrap();
    app.run("appearance.addFill", json!({})).unwrap();
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#00ff00"}]}}),
    )
    .unwrap();

    // Select the lower fill row (item 0) and stop 1.
    app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#ff0000");
    ok(&mut app, &ctx);

    let row_hexes = |item: usize| -> Vec<String> {
        let doc = &app.session.doc().unwrap().doc;
        let Paint::Gradient(g) = doc.node(id).unwrap().appearance.paint_at(Some(item), true).unwrap() else {
            panic!("expected gradient at item {item}");
        };
        g.gradient.stops.iter().map(|s| s.color.to_hex()).collect()
    };
    assert_eq!(row_hexes(0), vec!["#112233", "#ff0000"], "lower active fill row updated");
    assert_eq!(row_hexes(2), vec!["#0000ff", "#00ff00"], "topmost fill row stayed untouched");
}

#[test]
fn gradient_picker_preserves_other_stops_changed_while_open() {
    let (mut app, ctx) = app();
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}),
    )
    .unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();

    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);

    // Another edit changes stop 0 while the picker stays open.
    app.run("paint.editGradient", json!({"stops": [{"offset": 0, "color": "#223344"}, {"offset": 1, "color": "#000000"}]})).unwrap();

    set_hex(&mut app, &ctx, "#ff0000");
    assert_eq!(gradient_stop_hexes(&app, false), vec!["#223344", "#ff0000"], "preview keeps stop 0's new colour");
    ok(&mut app, &ctx);
    assert_eq!(gradient_stop_hexes(&app, false), vec!["#223344", "#ff0000"], "OK keeps stop 0's new colour");
}

#[test]
fn returning_to_the_opening_stop_color_keeps_its_swatch_after_another_stop_changes() {
    let (mut app, ctx) = app_with_ink(false);
    let stops = json!([{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    set_hex(&mut app, &ctx, "#ff0000");
    assert_eq!(gradient_stop_hexes(&app, false)[0], "#ff0000");
    app.run("paint.editGradient", json!({"stroke": false, "stop": {"index": 1, "color": "#223344"}})).unwrap();
    set_hex(&mut app, &ctx, "#0066cc");
    assert!(app.session.in_interaction());
    ok(&mut app, &ctx);
    let Paint::Gradient(g) = paint_of(&app, false) else { panic!("expected a gradient") };
    assert_eq!(g.gradient.stops[0].swatch.as_deref(), Some("Ink"));
    assert_eq!(g.gradient.stops[1].color.to_hex(), "#223344");
}

#[test]
fn returning_to_the_opening_stop_color_keeps_its_renamed_swatch() {
    let (mut app, ctx) = app_with_ink(false);
    let stops = json!([{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    app.run("swatch.edit", json!({"name": "Ink", "newName": "Renamed"})).unwrap();

    set_hex(&mut app, &ctx, "#ff0000");
    assert_eq!(gradient_stop_hexes(&app, false)[0], "#ff0000");
    set_hex(&mut app, &ctx, "#0066cc");
    assert!(app.session.in_interaction());
    ok(&mut app, &ctx);

    let Paint::Gradient(g) = paint_of(&app, false) else { panic!("expected a gradient") };
    assert_eq!(g.gradient.stops[0].swatch.as_deref(), Some("Renamed"));
}

#[test]
fn freeform_gradient_with_no_points_stays_a_gradient_on_unchanged_ok() {
    let (mut app, ctx) = app();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    ok(&mut app, &ctx);
    let (fill, _) = crate::panels::current_paints(&app);
    assert!(matches!(fill, Paint::Gradient(ref g) if g.gradient.kind == vectorcraft_color::GradientKind::Freeform));
}

/// The picker keeps the document's canvas open under its modal layer (#10639): the canvas is not dimmed, so the live
/// preview shows the true color, and the wheel over the canvas still scrolls the view.
#[test]
fn the_canvas_stays_open_under_the_picker() {
    let step = |app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
        crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
    };
    let (mut app, ctx) = app();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    app.run("ui.colorPicker", json!({})).unwrap();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    assert!(!app.color_dialogs.pickers.is_empty(), "the picker is open");
    let at = app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    for _ in 0..3 {
        step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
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
        step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), wheel.clone()]);
    }
    assert_ne!(app.canvas_view().unwrap().center, before, "the wheel over the canvas scrolls the view under the picker");
    // The dialog owns clicks on the canvas, so they do not clear the selection.
    let selected = app.session.doc().unwrap().selection.clone();
    let press =
        |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
    step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), press(true)]);
    step(&mut app, &ctx, vec![press(false)]);
    step(&mut app, &ctx, vec![]);
    assert_eq!(app.session.doc().unwrap().selection, selected, "the click under the picker leaves the selection");
}

#[test]
fn the_color_picker_samples_exposed_artboard_paper_without_screen_capture() {
    let (mut app, ctx) = app();
    app.run("artboard.setProps", json!({"index": 0, "color": "#336699"})).unwrap();
    app.run("view.setZoom", json!({"zoom": 1200, "center": [100, 100]})).unwrap();
    let step = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
        crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
    };
    for _ in 0..3 {
        step(&mut app, vec![]);
    }
    let before = fill_hex(&app);
    assert_ne!(before, "#336699");
    let selected = app.session.doc().unwrap().selection.clone();
    let canvas = app.canvas_view().unwrap();
    let at = canvas.rect.left_bottom() + egui::vec2(30.0, -40.0);
    let on_art = at + egui::vec2(72.0, 0.0);
    let point = canvas.to_doc(on_art);
    app.run("shape.rectangle", json!({"x": point.x - 2.0, "y": point.y - 2.0, "width": 4, "height": 4})).unwrap();
    app.run("paint.setFill", json!({"color": "#bf5544"})).unwrap();
    let ids: Vec<_> = selected.objects.iter().map(|id| id.0).collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    app.run("ui.colorPicker", json!({})).unwrap();
    for _ in 0..3 {
        step(&mut app, vec![]);
    }
    let point = canvas.to_doc(at);
    assert!(app.session.doc().unwrap().doc.artboards[0].rect.contains(point) && point.y > 60.0, "on blank paper: {point:?}");
    let click = |app: &mut VectorcraftApp, pos| {
        let press =
            |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
        step(app, vec![egui::Event::PointerMoved(pos)]);
        step(app, vec![press(true)]);
        step(app, vec![press(false)]);
        step(app, vec![]);
    };
    click(&mut app, at);
    assert_eq!(fill_hex(&app), "#336699", "the selected fill previews the sampled paper");
    click(&mut app, on_art);
    assert_eq!(fill_hex(&app), "#bf5544", "art takes precedence over the paper under it");
    assert_eq!(app.session.doc().unwrap().selection, selected);
    cancel(&mut app, &ctx);
    assert_eq!(fill_hex(&app), before);
}

fn canvas_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
}

#[test]
fn only_web_colors_keeps_the_fill_picker_preview_after_pointer_release() {
    let (mut app, ctx) = app();
    ctx.enable_accesskit();
    app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    app.run("ui.colorPicker", json!({})).unwrap();
    let picker = id(&app);
    app.dialogs().unwrap().with(|host| {
        host.set_json_field(&ctx, picker, "mode", json!("s")).unwrap();
        host.set_json_field(&ctx, picker, "webColors", json!(true)).unwrap();
    });
    for _ in 0..3 {
        canvas_frame(&mut app, &ctx, vec![]);
    }
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
    let output = crate::testing::app_frame(&mut app, &ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() });
    let field = output
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Hue and brightness"))
        .and_then(|(_, node)| node.bounds())
        .expect("the Saturation mode color field");
    let pos = egui::pos2((field.x0 + 0.09 * (field.x1 - field.x0)) as f32, (field.y0 + 0.27 * (field.y1 - field.y0)) as f32);
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let before = fill_hex(&app);
    canvas_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos), button(true)]);
    let preview = fill_hex(&app);
    assert_ne!(preview, before, "the selected fill previews the chosen color");
    let rgb = u32::from_str_radix(preview.strip_prefix('#').unwrap(), 16).unwrap();
    assert!([16, 8, 0].into_iter().all(|shift| ((rgb >> shift) & 255).is_multiple_of(51)));
    for _ in 0..2 {
        canvas_frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(fill_hex(&app), preview, "the preview survives the web-safe snap while held");
    canvas_frame(&mut app, &ctx, vec![button(false)]);
    canvas_frame(&mut app, &ctx, vec![]);
    assert_eq!(fill_hex(&app), preview, "the preview survives pointer release");
    ok(&mut app, &ctx);
    assert_eq!(fill_hex(&app), preview, "confirmation keeps the preview on the selected fill");
}

fn click_canvas(app: &mut VectorcraftApp, ctx: &egui::Context, pos: egui::Pos2) {
    let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
    canvas_frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
    canvas_frame(app, ctx, vec![press(true)]);
    canvas_frame(app, ctx, vec![press(false)]);
    canvas_frame(app, ctx, vec![]);
}

#[test]
fn the_color_picker_samples_screen_checker_cells_with_pixel_preview() {
    for (angle, colors) in [(0, ["#884422", "#cceeff"]), (90, ["#cceeff", "#884422"])] {
        let (mut app, ctx) = app();
        app.run(
            "prefs.set",
            json!({"values": {
                "canvasColor": "darkGray",
                "displayPrintSize": false,
                "transparencyGridOverride": true, "transparencyGridSize": "medium",
                "transparencyGridColor1": "#cceeff", "transparencyGridColor2": "#884422"
            }}),
        )
        .unwrap();
        app.run("view.transparencyGrid", json!({"on": true})).unwrap();
        app.run("view.pixelPreview", json!({})).unwrap();
        app.run("view.rotate", json!({"angle": angle})).unwrap();
        app.run("view.setZoom", json!({"zoom": 1200})).unwrap();
        canvas_frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let origin = app.session.doc().unwrap().doc.artboards[0].rect.abs().origin();
        let exposed = view.rect.left_center() + egui::vec2(90.0, 0.0);
        let center = origin + view.unmap_vec(view.rect.center() - exposed);
        app.run("view.setZoom", json!({"zoom": 1200, "center": [center.x, center.y]})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
        for _ in 0..3 {
            canvas_frame(&mut app, &ctx, vec![]);
        }
        let view = app.canvas_view().unwrap();
        // Both clicks lie in the same document pixel but on opposite sides of a screen checker edge.
        for (x, expected) in [1.05, 1.5].into_iter().zip(colors) {
            let pos = view.to_screen(origin + craft_geom::Vec2::new(x, 1.4));
            assert!(view.rect.contains(pos), "the checker cell is visible at {angle} degrees");
            click_canvas(&mut app, &ctx, pos);
            assert_eq!(fill_hex(&app), expected, "checker cell at x={x}, view rotation {angle}");
        }
        let outside = view.to_screen(origin + craft_geom::Vec2::new(-0.25, 1.4));
        click_canvas(&mut app, &ctx, outside);
        assert_eq!(fill_hex(&app), "#5a5a5a", "the checker stops at the artboard edge");
    }
}

#[test]
fn a_script_picker_shows_cmyk_in_the_scripts_document_profile() {
    // The front document keeps the working CMYK profile; the script's document is assigned another.
    let (mut app, _ctx) = app();
    assert_ne!(cms::active().settings().cmyk, cms::FOGRA52_CMYK, "the front document uses another CMYK profile");
    let color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
    open_for_script(&mut app, color, true, (None, Some(cms::FOGRA52_CMYK.to_string())), None);
    let open = app.color_dialogs.pickers.last().unwrap();
    let inks = script_inks(&(None, Some(cms::FOGRA52_CMYK.to_string())));
    let shown = |cms: &cms::Cms| {
        let [r, g, b] = working_cmyk(cms).unwrap().to_srgb([1.0, 0.0, 0.0, 0.0]);
        Srgba::rgb(r, g, b)
    };
    assert_eq!(open.start, shown(&inks), "the picker shows the color through the script document's profile");
    assert_ne!(open.start, shown(&cms::active()), "the front document's profile shows the color differently");
    assert_eq!(inks.settings().cmyk, cms::FOGRA52_CMYK, "the CMYK fields and gamut use the script document's profile");
}

#[test]
fn a_script_picker_in_an_rgb_document_fills_cmyk_fields_in_the_scripts_profile() {
    // An RGB document can carry its own CMYK profile; the picker's CMYK fields convert through it.
    let inks = script_inks(&(None, Some(cms::FOGRA52_CMYK.to_string())));
    let fields = picker_cmyk(false, Some(&inks)).map(|c| c.settings().cmyk.clone());
    assert_eq!(fields.as_deref(), Some(cms::FOGRA52_CMYK), "the script document's CMYK profile, in an RGB document too");
    assert!(picker_cmyk(false, None).is_none(), "the front RGB document keeps the built-in CMYK fields");
}

#[test]
fn a_script_picker_opens_an_rgb_color_as_its_rgb_fields_read_it() {
    // The RGB fields read channel values in the working RGB profile, so the opening swatch matches them.
    let inks = script_inks(&(Some(cms::WIDE_GAMUT_RGB.to_string()), None));
    let color = Color::rgb(0.5, 0.3, 0.2);
    let [r, g, b] = inks.display_rgb(&color);
    assert_ne!(Srgba::rgb(r, g, b), srgba(&color), "the two RGB profiles show the color differently");
    assert_eq!(srgba_in(&color, Some(&inks)), srgba(&color), "the opening color and the RGB fields use one profile");
}

/// A CMYK fill or stroke opens with its own inks in the CMYK fields, in a CMYK and in an RGB document, and a value typed
/// into one field changes that ink alone: the others are not worked out again from the color's RGB.
#[test]
fn a_cmyk_color_opens_with_its_inks_and_a_typed_ink_keeps_the_others() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;
    for (mode, stroke) in [("cmyk", false), ("cmyk", true), ("rgb", false)] {
        let (app, _) = app();
        let mut panel = Panel::new(crate::testing::windowed(app), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        let inks = json!({"c": 0, "m": 100, "y": 0, "k": 0});
        let paint = if stroke { "paint.setStroke" } else { "paint.setFill" };
        panel.app().run("file.documentColorMode", json!({"mode": mode})).unwrap();
        panel.app().run(paint, json!({"color": inks})).unwrap();
        panel.app().run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
        panel.frame();
        panel.frame();
        let fields = |panel: &Panel| ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
        assert_eq!(fields(&panel), ["0", "100", "0", "0"], "{mode} stroke {stroke}: the fields show the stored inks");
        let [r, g, b] = working_cmyk(&cms::active()).unwrap().to_srgb([0.0, 1.0, 0.0, 0.0]);
        let start = panel.app().color_dialogs.pickers.last().unwrap().start;
        assert_eq!(start, Srgba::rgb(r, g, b), "{mode} stroke {stroke}: the inks show through the document's CMYK profile");
        panel.click_role("Yellow", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("20");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(fields(&panel), ["0", "100", "20", "0"], "{mode} stroke {stroke}: the typed ink changes alone");
        let (ctx, id) = (panel.ctx().clone(), id(&panel.app()));
        assert!(panel.app().dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id)));
        panel.frame();
        let (fill, line) = crate::panels::current_paints(&panel.app());
        let got = if stroke { line } else { fill }.color();
        assert_eq!(got, Some(Color::cmyk(0.0, 1.0, 0.2, 0.0)), "{mode} stroke {stroke}: OK keeps the inks as shown");
    }
}

/// In a CMYK document, C0 M100 Y0 K0 typed into the picker's four CMYK fields paints exactly those inks, and the picker
/// opened again on them shows them and answers OK without changing them.
#[test]
fn typed_cmyk_inks_stay_as_typed_through_ok_and_reopening() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;
    let (app, _) = app();
    let mut panel = Panel::new(crate::testing::windowed(app), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    panel.app().run("paint.setFill", json!({"color": {"c": 50, "m": 0, "y": 0, "k": 0}})).unwrap();
    let names = ["Cyan", "Magenta", "Yellow", "Black"];
    let fields = |panel: &Panel| names.map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
    let confirm = |panel: &mut Panel| {
        let (ctx, id) = (panel.ctx().clone(), id(&panel.app()));
        assert!(panel.app().dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id)));
        panel.frame();
    };
    let fill = |panel: &Panel| crate::panels::current_paints(&panel.app()).0.color();
    panel.app().run("ui.colorPicker", json!({})).unwrap();
    panel.frame();
    panel.frame();
    for (name, value) in names.into_iter().zip(["0", "100", "0", "0"]) {
        panel.click_role(name, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(value);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    }
    assert_eq!(fields(&panel), ["0", "100", "0", "0"], "the fields show the typed inks");
    confirm(&mut panel);
    assert_eq!(fill(&panel), Some(Color::cmyk(0.0, 1.0, 0.0, 0.0)), "OK paints the typed inks");
    panel.app().run("ui.colorPicker", json!({})).unwrap();
    panel.frame();
    panel.frame();
    assert_eq!(fields(&panel), ["0", "100", "0", "0"], "the picker opens again on the typed inks");
    confirm(&mut panel);
    assert_eq!(fill(&panel), Some(Color::cmyk(0.0, 1.0, 0.0, 0.0)), "OK with nothing typed keeps the inks");
}

#[test]
fn a_gradient_picker_closes_over_another_row_instead_of_editing_it() {
    // The picker edits stop 1 of the first object's gradient by index. A new selection puts another
    // object (with no gradient) in the proxy, so OK must not write that stop onto it, or anywhere.
    let (mut app, ctx) = app();
    let id_a = app.session.doc().unwrap().selection.objects[0];
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
    let id_b = app.session.doc().unwrap().selection.objects[0];
    assert_ne!(app.session.proxy_source_id(false), Some((id_a, None)), "the proxy now shows the new object");
    // A new shape takes the current fill as its default, so compare B's paint with what it had.
    let fill_of = |app: &VectorcraftApp, id: NodeId| app.session.doc().unwrap().doc.node(id).unwrap().appearance.paint_at(None, true).cloned();
    let b_before = fill_of(&app, id_b);
    let before = undo_len(&app);
    set_hex(&mut app, &ctx, "#ff0000");
    ok(&mut app, &ctx);
    assert_eq!(undo_len(&app), before, "a picker over another object's paint writes nothing");
    assert_eq!(fill_of(&app, id_b), b_before, "B's paint is as it was");
    let doc = &app.session.doc().unwrap().doc;
    let Paint::Gradient(a) = doc.node(id_a).unwrap().appearance.paint_at(None, true).unwrap() else { panic!("A keeps its gradient") };
    let hexes: Vec<_> = a.gradient.stops.iter().map(|s| s.color.to_hex()).collect();
    assert_eq!(hexes, vec!["#ffffff", "#000000"], "A's stops are as they were");
}

#[test]
fn cancel_after_a_selection_change_rolls_back_the_gradient_pickers_preview() {
    let (mut app, ctx) = app();
    let id_a = app.session.doc().unwrap().selection.objects[0];
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#ff0000");
    let stop_hexes = |app: &VectorcraftApp| -> Vec<String> {
        let doc = &app.session.doc().unwrap().doc;
        let Paint::Gradient(g) = doc.node(id_a).unwrap().appearance.paint_at(None, true).unwrap() else { panic!("A is a gradient") };
        g.gradient.stops.iter().map(|s| s.color.to_hex()).collect()
    };
    assert_eq!(stop_hexes(&app), vec!["#ffffff", "#ff0000"], "the live preview recolours stop 1");
    app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap();
    cancel(&mut app, &ctx);
    assert!(!app.session.in_interaction(), "Cancel ends the preview interaction");
    let doc = &app.session.doc().unwrap().doc;
    if let Some(Paint::Gradient(g)) = doc.node(id_a).and_then(|n| n.appearance.paint_at(None, true)) {
        let hexes: Vec<_> = g.gradient.stops.iter().map(|s| s.color.to_hex()).collect();
        assert_eq!(hexes, vec!["#ffffff", "#000000"], "Cancel puts A's stop 1 back");
    }
}

/// History made before opening must deliver identity in both directions.
#[test]
fn unchanged_picker_ok_tracks_rename_before_opening() {
    for stroke in [false, true] {
        for finish in ["rename", "redo"] {
            let (mut app, ctx) = app_with_ink(true);
            app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
            app.run("swatch.edit", json!({"name": "Ink", "newName": "Renamed"})).unwrap();
            app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
            frame(&mut app, &ctx);
            app.run("edit.undo", json!({})).unwrap();
            if finish == "redo" {
                app.session.execute("edit.redo", &json!({})).unwrap();
            } else {
                app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Renamed"})).unwrap();
            }
            let expected = paint_of(&app, stroke);
            let before = undo_len(&app);
            ok(&mut app, &ctx);
            assert_eq!(paint_of(&app, stroke), expected, "{finish}, stroke {stroke}");
            assert_eq!(app.ui.color_guide_base, expected.color());
            assert!(app.ui.color_guide_spot.is_some());
            assert_eq!(undo_len(&app), before);
        }
    }
}

/// The same step can cross the picker boundary, with or without a draw between changes.
/// Fresh documents and confirmation frames isolate the history paths and check the resulting paint.
#[test]
fn unchanged_picker_ok_tracks_identity_steps_across_opening() {
    for stroke in [false, true] {
        for operation in ["rename", "delete", "merge", "editGroup", "recolor"] {
            for timing in ["before", "after"] {
                for draw in [false, true] {
                    let (mut app, ctx) = app_with_ink(true);
                    app.run("swatch.new", json!({"name": "Other", "color": "#cc2200", "spot": true})).unwrap();
                    app.run("swatch.newGroup", json!({"name": "Palette", "swatches": ["Ink"]})).unwrap();
                    app.run(set_cmd(stroke), json!({"swatch": "Ink", "tint": 40})).unwrap();
                    let (command, params) = match operation {
                        "rename" => ("swatch.edit", json!({"name": "Ink", "newName": "Renamed"})),
                        "delete" => ("swatch.delete", json!({"name": "Ink"})),
                        "merge" => ("swatch.merge", json!({"names": ["Other", "Ink"]})),
                        "editGroup" => ("swatch.editGroup", json!({"group": "Palette", "colors": [null]})),
                        _ => ("recolor.apply", json!({"map": [], "group": "Palette", "groupColors": []})),
                    };
                    if timing == "before" {
                        app.session.execute(command, &params).unwrap();
                        app.session.execute("edit.undo", &json!({})).unwrap();
                    }
                    app.run("ui.colorPicker", json!({"stroke": stroke})).unwrap();
                    frame(&mut app, &ctx);
                    if timing == "before" {
                        app.session.execute("edit.redo", &json!({})).unwrap();
                    } else {
                        app.session.execute(command, &params).unwrap();
                    }
                    if draw {
                        frame(&mut app, &ctx);
                    }
                    app.session.execute("edit.undo", &json!({})).unwrap();
                    // Reusing the removed name and undoing that creation must not change its identity.
                    app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Final"})).unwrap();
                    app.session.execute("swatch.new", &json!({"name": "Ink", "color": "#00cc66", "spot": true})).unwrap();
                    app.session.execute("edit.undo", &json!({})).unwrap();
                    let expected = paint_of(&app, stroke);
                    let before = undo_len(&app);
                    ok(&mut app, &ctx);
                    assert_eq!(paint_of(&app, stroke), expected, "{operation}, {timing}, draw {draw}, stroke {stroke}");
                    assert_eq!(app.ui.color_guide_base, expected.color());
                    assert!(app.ui.color_guide_spot.is_some());
                    assert_eq!(undo_len(&app), before);
                }
            }
        }
    }
}

/// Group extensions and nested scope cancellation must keep the surviving step's identity edits.
/// Each case confirms a fresh picker so group state cannot leak between the cancellation paths.
#[test]
fn unchanged_picker_ok_tracks_joined_identity_steps() {
    for route in ["group", "cancel group", "scope", "joined scope", "empty scope", "batch"] {
        for draw in [false, true] {
            let (mut app, ctx) = app_with_ink(true);
            app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
            app.session.begin_undo_group();
            if route != "empty scope" {
                app.session.execute("swatch.edit", &json!({"name": "Ink", "newName": "Middle"})).unwrap();
            }
            app.run("ui.colorPicker", json!({})).unwrap();
            frame(&mut app, &ctx);
            let scope = matches!(route, "scope" | "joined scope" | "empty scope").then(|| app.session.begin_undo_scope().unwrap());
            let name = if route == "empty scope" { "Ink" } else { "Middle" };
            if route == "batch" {
                app.session
                    .execute(
                        "command.batch",
                        &json!({"commands": [
                            {"command": "swatch.edit", "params": {"name": name, "newName": "Final"}},
                            {"command": "swatch.delete", "params": {"name": "Final"}}
                        ]}),
                    )
                    .unwrap();
            } else {
                app.session.execute("swatch.edit", &json!({"name": name, "newName": "Final"})).unwrap();
                app.session.execute("swatch.delete", &json!({"name": "Final"})).unwrap();
            }
            if draw {
                frame(&mut app, &ctx);
            }
            if let Some(scope) = scope {
                app.session.end_undo_scope(scope, true);
                if route == "joined scope" {
                    app.session.execute("swatch.edit", &json!({"name": "Middle", "newName": "Survivor"})).unwrap();
                }
            }
            app.session.end_undo_group(route == "cancel group");
            if !matches!(route, "cancel group" | "empty scope") {
                app.session.execute("edit.undo", &json!({})).unwrap();
                app.session.execute("edit.redo", &json!({})).unwrap();
                app.session.execute("edit.undo", &json!({})).unwrap();
            }
            let expected = paint_of(&app, false);
            let before = undo_len(&app);
            ok(&mut app, &ctx);
            assert_eq!(paint_of(&app, false), expected, "{route}, draw {draw}");
            assert_eq!(app.ui.color_guide_base, expected.color());
            assert!(app.ui.color_guide_spot.is_some());
            assert_eq!(undo_len(&app), before);
        }
    }
}

/// Undoing creation detaches the original until that exact creation is redone.
#[test]
fn unchanged_picker_ok_tracks_undo_of_linked_swatch_creation() {
    for restore in [false, true] {
        let (mut app, ctx) = app();
        app.run(
            "command.batch",
            json!({"commands": [
                {"command": "swatch.new", "params": {"name": "Ink", "color": "#0066cc", "spot": true}},
                {"command": "paint.setFill", "params": {"swatch": "Ink", "tint": 40}}
            ]}),
        )
        .unwrap();
        let opened = paint_of(&app, false);
        app.run("ui.colorPicker", json!({})).unwrap();
        frame(&mut app, &ctx);
        app.session.execute("edit.undo", &json!({})).unwrap();
        frame(&mut app, &ctx);
        if restore {
            app.session.execute("edit.redo", &json!({})).unwrap();
        } else {
            app.session.execute("swatch.new", &json!({"name": "Ink", "color": "#cc2200", "spot": true})).unwrap();
        }
        ok(&mut app, &ctx);
        let expected = if restore { opened.clone() } else { Paint::solid(opened.color().unwrap()) };
        assert_eq!(paint_of(&app, false), expected, "restore {restore}");
        assert_eq!(app.ui.color_guide_base, expected.color());
        assert_eq!(app.ui.color_guide_spot.is_some(), restore);
    }
}

/// A batch history restore includes the pending interaction, even when it made no step of its own.
#[test]
fn unchanged_picker_ok_tracks_both_batch_history_edges() {
    for direction in ["edit.undo", "edit.redo"] {
        let (mut app, ctx) = app_with_ink(true);
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        if direction == "edit.redo" {
            app.run("swatch.edit", json!({"name": "Ink", "newName": "Future"})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
        }
        app.run("ui.colorPicker", json!({})).unwrap();
        frame(&mut app, &ctx);
        app.session
            .execute(
                "command.batch",
                &json!({"commands": [
                    {"command": "swatch.edit", "params": {"name": "Ink", "newName": "Pending"}},
                    {"command": direction, "params": {}}
                ]}),
            )
            .unwrap();
        if direction == "edit.redo" {
            app.session.execute("edit.undo", &json!({})).unwrap();
        }
        app.session.execute("edit.redo", &json!({})).unwrap();
        let expected = paint_of(&app, false);
        let before = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, false), expected, "{direction}");
        assert_eq!(app.ui.color_guide_base, expected.color());
        assert!(app.ui.color_guide_spot.is_some());
        assert_eq!(undo_len(&app), before);
    }
}

/// Reusing a generated name inside one rewrite is replacement, including across history.
/// Fresh confirmations cover both rewrite callers and each final history state.
#[test]
fn unchanged_picker_ok_tracks_group_name_reuse_in_one_edit() {
    for route in ["swatch.editGroup", "recolor.apply"] {
        for history in ["current", "undo", "redo"] {
            let (mut app, ctx) = app_with_ink(true);
            let swatch = app.run("swatch.new", json!({"color": "#0066cc", "spot": true})).unwrap();
            let name = swatch["name"].as_str().unwrap();
            app.run("swatch.newGroup", json!({"name": "Palette", "swatches": [name]})).unwrap();
            app.run("paint.setFill", json!({"swatch": name, "tint": 40})).unwrap();
            let opened = paint_of(&app, false);
            app.run("ui.colorPicker", json!({})).unwrap();
            frame(&mut app, &ctx);
            let params = if route == "swatch.editGroup" {
                json!({"group": "Palette", "colors": [null, "#0066cc"]})
            } else {
                json!({"map": [], "group": "Palette", "groupColors": [null, "#0066cc"]})
            };
            app.session.execute(route, &params).unwrap();
            app.session.execute("swatch.edit", &json!({"name": name, "spot": true})).unwrap();
            if history != "current" {
                app.session.execute("edit.undo", &json!({})).unwrap();
                app.session.execute("edit.undo", &json!({})).unwrap();
                if history == "redo" {
                    app.session.execute("edit.redo", &json!({})).unwrap();
                    app.session.execute("edit.redo", &json!({})).unwrap();
                }
            }
            ok(&mut app, &ctx);
            let expected = if history == "undo" { opened.clone() } else { Paint::solid(opened.color().unwrap()) };
            assert_eq!(paint_of(&app, false), expected, "{route}, {history}");
            assert_eq!(app.ui.color_guide_base, expected.color());
            assert_eq!(app.ui.color_guide_spot.is_some(), history == "undo");
        }
    }
}

/// Runs a generated plug-in and confirms the dialog to cover rollback end to end.
#[test]
fn unchanged_picker_ok_keeps_its_link_after_a_failed_plugin_call() {
    check_picker_link_after_plugin_call(true);
}

/// A rejected status must not reach the fixture's intentional trap.
#[test]
fn rejected_swatch_delete_does_not_reach_the_rollback_fixture_trap() {
    check_picker_link_after_plugin_call(false);
}

fn check_picker_link_after_plugin_call(delete: bool) {
    use vectorcraft_plugins::wat as tpl;

    let (mut app, ctx) = app_with_ink(true);
    app.session.allow_plugin_grants_from_requests();
    let plugin = if delete { "test.picker.rollback" } else { "test.picker.rejected" };
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = json!({"id": plugin, "name": "Picker rollback", "kind": "filter", "api": 2,
        "permissions": grant, "commandAllowlist": ["swatch.delete"]});
    let args = r#"{"name":"Ink"}"#;
    let imports = if delete {
        format!(
            r#"(import "env" "vc_call" (func $call (param i32 i32 i32 i32) (result i32)))
            (data (i32.const 8192) "swatch.delete") (data (i32.const 8448) "{}")"#,
            tpl::string(args)
        )
    } else {
        // A real failed call overrides any later trap in the reported error. Return its status
        // from a local stub so this case observes whether the fixture itself reaches the trap.
        format!("(func $call (param i32 i32 i32 i32) (result i32) i32.const {})", vectorcraft_plugins::host::CALL_BAD_JSON)
    };
    let first = format!(
        "(if (i32.eq (call $call (i32.const 8192) (i32.const 13) (i32.const 8448) (i32.const {})) (i32.const {})) (then unreachable))",
        args.len(),
        vectorcraft_plugins::host::CALL_OK
    );
    let run = format!("{first} {}", tpl::ECHO);
    let wasm = wat::parse_str(tpl::module(&manifest.to_string(), &run, &imports, 1)).unwrap();
    app.session.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
    let expected = paint_of(&app, false);
    app.run("ui.colorPicker", json!({})).unwrap();
    frame(&mut app, &ctx);
    let result = app.session.execute("plugin.run", &json!({"id": plugin}));
    if delete {
        let error = result.unwrap_err().to_string();
        assert!(error.contains("unreachable"), "expected the intentional trap after deletion: {error}");
    } else {
        assert!(result.is_ok(), "a rejected call must return before the intentional trap: {result:?}");
    }
    assert!(app.session.doc().unwrap().doc.swatch("Ink").is_some());
    ok(&mut app, &ctx);
    assert_eq!(paint_of(&app, false), expected);
    app.session.execute("plugin.remove", &json!({"id": plugin})).unwrap();
}

/// Real edits exceed the delivery window before a dialog frame drains it.
#[test]
fn unchanged_picker_ok_drops_unverified_links_after_notification_overflow() {
    for reuse in [false, true] {
        let (mut app, ctx) = app_with_ink(true);
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        let color = paint_of(&app, false).color().unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
        frame(&mut app, &ctx);
        if reuse {
            app.session.execute("swatch.delete", &json!({"name": "Ink"})).unwrap();
            app.session.execute("swatch.new", &json!({"name": "Ink", "color": "#cc2200", "spot": true})).unwrap();
        }
        let names = import_unrelated_palette(&mut app, 4097);
        app.session.execute("swatch.delete", &json!({"names": names})).unwrap();
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, false), Paint::solid(color), "reuse: {reuse}");
        assert_eq!(app.ui.color_guide_base, Some(color));
        assert!(app.ui.color_guide_spot.is_none());
    }
}

/// A script's consolidated step must replay each identity edit in order.
#[test]
fn unchanged_picker_ok_tracks_script_swatch_history() {
    for (source, final_name) in [
        ("vc.run('swatch.edit', {name:'Ink', newName:'Final'});", Some("Final")),
        (
            "vc.run('swatch.edit', {name:'Ink', newName:'Final'}); for (var i=0; i<40; i++) { vc.run('shape.rectangle', {x:i,y:0,width:1,height:1}); }",
            Some("Final"),
        ),
        ("for (var i=0; i<600; i++) { vc.run('swatch.edit', {name:i ? 'Ink '+i : 'Ink', newName:'Ink '+(i+1)}); }", Some("Ink 600")),
        (
            "vc.run('swatch.edit', {name:'Ink', newName:'Final'}); for (var i=0; i<40; i++) { vc.run('shape.rectangle', {x:i,y:0,width:1,height:1}); } \
         vc.run('swatch.edit', {name:'Final', newName:'Later'}); vc.run('edit.undo'); \
         try { vc.run('command.batch', {commands:[{command:'swatch.edit', params:{name:'Final', newName:'Wrong'}}, {command:'no.such', params:{}}]}); } catch(e) {} \
         vc.run('edit.redo'); vc.run('edit.undo'); vc.run('shape.rectangle', {x:50,y:0,width:1,height:1});",
            Some("Final"),
        ),
        ("vc.run('swatch.delete', {name:'Ink'});", None),
        (
            "vc.run('swatch.edit', {name:'Ink', newName:'Middle'}); vc.run('swatch.delete', {name:'Middle'}); vc.run('swatch.new', {name:'Ink', color:'#cc2200', spot:true});",
            None,
        ),
    ] {
        for redo in [false, true] {
            let (mut app, ctx) = app_with_ink(true);
            app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
            let original = *app.session.doc().unwrap().selection.objects.first().unwrap();
            let opened = paint_of(&app, false);
            app.run("ui.colorPicker", json!({})).unwrap();
            frame(&mut app, &ctx);
            app.session.doc_mut().unwrap().history.limit = 8;
            app.session.script_frames = false;
            app.session.execute("script.run", &json!({"source": source})).unwrap();
            frame(&mut app, &ctx);
            app.session.execute("edit.undo", &json!({})).unwrap();
            frame(&mut app, &ctx);
            if redo {
                app.session.execute("edit.redo", &json!({})).unwrap();
            }
            let name = if redo { final_name } else { Some("Ink") };
            let mut expected = opened.clone();
            if let Paint::Solid { swatch, tint, .. } = &mut expected {
                *swatch = name.map(str::to_owned);
                if name.is_none() {
                    *tint = 1.0;
                }
            }
            assert_eq!(app.session.doc().unwrap().doc.node(original).unwrap().appearance.fill_paint(), expected, "{source}, redo {redo}");
            app.session.execute("select.set", &json!({"ids": [original.0]})).unwrap();
            let linked = name.is_some();
            let before = undo_len(&app);
            ok(&mut app, &ctx);
            assert_eq!(paint_of(&app, false), expected, "{source}, redo {redo}");
            assert_eq!(app.ui.color_guide_spot.is_some(), linked);
            assert_eq!(undo_len(&app), before);
        }
    }
}

/// A blue outside the CMYK gamut that no library has.
const VIVID: Color = Color::Rgb { r: 3.0 / 255.0, g: 7.0 / 255.0, b: 250.0 / 255.0 };

/// The picker `open` opens, showing its Color Swatches view over a document in `mode` that holds [`VIVID`] as the swatch
/// "Vivid".
fn swatch_view_panel(mode: &str, open: impl FnOnce(&mut VectorcraftApp)) -> crate::tests::panel_harness::Panel {
    let (mut app, _) = app();
    app.run("file.documentColorMode", json!({"mode": mode})).unwrap();
    app.run("swatch.new", json!({"name": "Vivid", "color": VIVID.to_hex(), "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        pump(app, ui.ctx());
    });
    panel.room(egui::vec2(900.0, 700.0));
    open(&mut panel.app());
    let (picker, ctx) = (id(&panel.app()), panel.ctx().clone());
    panel.app().dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker, "swatches", json!(true))).unwrap();
    panel.frame();
    panel
}

/// Clicks the swatch "Vivid" and gives the color the picker then holds.
fn pick_vivid(panel: &mut crate::tests::panel_harness::Panel) -> Srgba {
    panel.click("Vivid");
    let picker = id(&panel.app());
    let picked = panel.app().dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(ColorPickerDialog::current));
    picked.expect("the picker holds a color").color
}

/// Over a CMYK document the Color Swatches view draws an out-of-gamut swatch as its nearest CMYK color, and a pick takes
/// the swatch's own color; over an RGB document the view draws the swatch's own color.
#[test]
fn a_cmyk_documents_swatch_view_draws_printable_colors_and_picks_stored_ones() {
    use crate::tests::panel_harness::{assert_shown_printable, previews_of};

    let open_fill = |app: &mut VectorcraftApp| drop(app.run("ui.colorPicker", json!({})).unwrap());
    let mut panel = swatch_view_panel("cmyk", open_fill);
    let printable = assert_shown_printable(&mut panel, VIVID, 1);
    // The picker shows its drawing's colors, whatever settings are active as it draws.
    let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
    cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
        assert_ne!(crate::panels::color::printable_color(true, VIVID).to_hex(), printable.to_hex(), "the profile reads the color differently");
        assert_eq!(previews_of(&mut panel, printable), 1, "the swatch draws the color a pick takes");
    });
    assert_eq!(pick_vivid(&mut panel), srgba(&VIVID), "the pick is the swatch's own color");

    let mut panel = swatch_view_panel("rgb", open_fill);
    assert_eq!(previews_of(&mut panel, VIVID), 1, "an RGB document's view shows the swatch itself");
}

/// A CMYK document's picker draws screen colors raw and art colors as they print.
#[test]
fn dialog_swatch_views_follow_the_use_of_the_color() {
    use crate::dialogs::{artboard_options, layer_options};
    use crate::tests::panel_harness::{assert_shown_printable, previews_of};
    use craft::color_ui::ui::ColorChoice;
    use craft::ui::runtime::requests::ColorRequest;

    for (artboard, key, printed) in
        [(false, ColorChoice::CUSTOM_KEY, false), (true, artboard_options::GUIDE_LABEL, false), (true, artboard_options::BACKGROUND, true)]
    {
        let mut panel = swatch_view_panel("cmyk", |app| {
            let request = ColorRequest::new(key, srgba(&Color::WHITE));
            if artboard {
                app.run("tool.options", json!({"tool": "artboard"})).unwrap();
                app.dialogs().unwrap().with(|h| {
                    h.get_mut::<artboard_options::ArtboardOptionsDialog>().unwrap().requests.request_color(request);
                });
            } else {
                let layer = app.session.doc().unwrap().doc.layers[0].id;
                app.run(layer_options::KEY, json!({"id": layer.0})).unwrap();
                app.dialogs().unwrap().with(|h| {
                    h.get_mut::<layer_options::LayerOptionsDialog>().unwrap().color_request = Some(request);
                });
            }
            let ctx = app.ui_ctx.clone().unwrap();
            frame(app, &ctx);
        });
        if printed {
            assert_shown_printable(&mut panel, VIVID, 1);
        } else {
            let printable = crate::panels::color::indicator_color(&panel.app(), VIVID);
            assert_ne!(printable.to_hex(), VIVID.to_hex());
            assert_eq!((previews_of(&mut panel, VIVID), previews_of(&mut panel, printable)), (1, 0), "{key}");
        }
    }
}

#[test]
fn artboard_color_picker_follows_the_opening_drawing() {
    use crate::dialogs::artboard_options::{ArtboardOptionsDialog, BACKGROUND};
    use crate::tests::panel_harness::previews_of;
    use craft::ui::runtime::requests::ColorRequest;
    use vectorcraft_engine::cmd::colormgmt::doc_cms;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::artboard_color_picker_follows_the_opening_drawing") {
        return;
    }
    for (opening_mode, front_mode) in [("cmyk", "rgb"), ("rgb", "cmyk")] {
        let mut printable = VIVID;
        let mut panel = swatch_view_panel(opening_mode, |app| {
            app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
            let profiles = doc_cms(&app.session.doc().unwrap().doc);
            let shown = gamut_of(profiles).nearest(srgba(&VIVID)).expect("outside the owner's gamut");
            printable = Color::from_hex(&shown.to_hex()).unwrap();
            assert_ne!(printable.to_hex(), VIVID.to_hex());

            app.run("tool.options", json!({"tool": "artboard"})).unwrap();
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": front_mode})).unwrap();
            app.run("document.activate", json!({"index": 1})).unwrap();
            let front_printable = printable_display(true, srgba(&VIVID));
            assert_ne!(shown.to_hex(), front_printable.to_hex(), "the two profiles print the color differently");
            app.run("swatch.new", json!({"name": "Front drawing only", "color": "#17683F", "keepModel": true})).unwrap();
            let ctx = app.ui_ctx.clone().unwrap();
            app.dialogs().unwrap().with(|h| {
                let parent = h.get_mut::<ArtboardOptionsDialog>().unwrap();
                parent.requests.request_color(ColorRequest::new(BACKGROUND, srgba(&Color::WHITE)));
            });
            frame(app, &ctx);
        });

        assert!(panel.shows("Vivid"), "the opening drawing's swatch is listed");
        assert!(!panel.shows("Front drawing only"), "the active drawing's swatch is absent");
        let previews = [printable, VIVID].map(|color| previews_of(&mut panel, color));
        let expected = if opening_mode == "cmyk" { [1, 0] } else { [0, 1] };
        assert_eq!(previews, expected, "{opening_mode} owner with {front_mode} in front");
    }
}

/// A picker opened from Artboard Options while its drawing is in the background shows that drawing's swatches through
/// its assigned RGB profile, not the front drawing's.
#[test]
fn artboard_color_picker_displays_swatches_through_the_opening_drawings_rgb_profile() {
    use crate::dialogs::artboard_options::{ArtboardOptionsDialog, BACKGROUND};
    use crate::dialogs::color_context::ColorContext;
    use crate::tests::panel_harness::previews_of;
    use craft::ui::runtime::requests::ColorRequest;

    if !crate::testing::in_own_process(
        "dialogs::color_picker::tests::artboard_color_picker_displays_swatches_through_the_opening_drawings_rgb_profile",
    ) {
        return;
    }
    let mut expected = None;
    let mut panel = swatch_view_panel("rgb", |app| {
        app.run("swatch.new", json!({"name": "Profile blue", "color": "#336699", "keepModel": true})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        let owner = &app.session.doc().unwrap().doc;
        let color = owner.swatches.iter().find(|s| s.name == "Profile blue").unwrap().paint.color().unwrap();
        let [r, g, b] = ColorContext::new(owner).profiles.display_rgb(&color);
        let owner_shown = Srgba::rgb(r, g, b);

        app.run("tool.options", json!({"tool": "artboard"})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"})).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
        let front_shown = srgba(&color);
        assert_ne!(owner_shown.to_hex(), front_shown.to_hex(), "the fixture must display differently in the two profiles");
        expected = Some([owner_shown, front_shown].map(|shown| Color::from_hex(&shown.to_hex()).unwrap()));

        app.dialogs().unwrap().with(|h| {
            let parent = h.get_mut::<ArtboardOptionsDialog>().unwrap();
            parent.requests.request_color(ColorRequest::new(BACKGROUND, srgba(&Color::WHITE)));
        });
        let ctx = app.ui_ctx.clone().unwrap();
        frame(app, &ctx);
    });

    assert!(panel.shows("Profile blue"));
    assert_eq!(expected.unwrap().map(|color| previews_of(&mut panel, color)), [1, 0]);
}

/// The fill's picker keeps the numbers of the drawing it opened on when another one comes in front.
#[test]
fn a_fill_picker_keeps_the_numbers_of_its_own_drawing() {
    use crate::tests::panel_harness::{Panel, behind_an_srgb_drawing};

    if !crate::testing::in_own_process("dialogs::color_picker::tests::a_fill_picker_keeps_the_numbers_of_its_own_drawing") {
        return;
    }
    let (mut app, _) = app();
    app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("paint.setFill", json!({"color": "#608090"})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 700.0));
    panel.app().run("ui.colorPicker", json!({"stroke": false})).unwrap();
    panel.frame();
    panel.frame();
    let channels = |panel: &Panel| ["Red", "Green", "Blue"].map(|name| panel.value_role(name, craft::ui::contract::Role::SPIN_BUTTON).unwrap());
    assert_eq!(channels(&panel), ["96", "128", "144"], "its drawing is in front");
    behind_an_srgb_drawing(&mut panel.app(), Color::from_hex("#608090").unwrap());
    panel.frame();
    panel.frame();
    assert_eq!(channels(&panel), ["96", "128", "144"], "behind another drawing");
}

/// When a command assigns the drawing of an open picker another CMYK profile, the picker shows its swatches and fills its
/// CMYK fields through the new one. It keeps the color it holds, the swatch that was picked and the library it shows,
/// and OK with nothing changed keeps the fill.
#[test]
fn an_open_picker_follows_a_profile_assigned_to_its_drawing() {
    use crate::tests::panel_harness::{Panel, previews_of};
    use craft::ui::contract::Role;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::an_open_picker_follows_a_profile_assigned_to_its_drawing") {
        return;
    }
    let ink = Color::cmyk(0.7, 0.1, 0.4, 0.0);
    let mut panel = swatch_view_panel("cmyk", |app| {
        app.run("swatch.new", json!({"name": "Teal ink", "color": {"c": 70, "m": 10, "y": 40, "k": 0}})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
    });
    let shown = || [srgba(&ink), printable_display(true, srgba(&VIVID))].map(|color| Color::from_hex(&color.to_hex()).unwrap());
    let drawn = |panel: &mut Panel, colors: [Color; 2]| colors.map(|color| previews_of(panel, color));
    let set = |panel: &Panel, field: &str, value: Value| {
        let (ctx, picker) = (panel.ctx().clone(), id(&panel.app()));
        panel.app().dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker, field, value)).unwrap();
    };
    let held = |panel: &Panel| {
        let picker = id(&panel.app());
        panel.app().dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(StackDialog::json_fields)).unwrap()
    };
    let assign = |panel: &mut Panel, profile: &str| {
        panel.app().run("edit.assignProfile", json!({"cmyk": profile})).unwrap();
        panel.frame();
        panel.frame();
    };
    // The inks the CMYK fields give one color, in the Color Models view.
    let inks = |panel: &mut Panel| {
        set(panel, "swatches", json!(false));
        set(panel, "color", json!("#8a9a78"));
        panel.frame();
        panel.frame();
        ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).expect("a CMYK field"))
    };

    let before = shown();
    assert_eq!(drawn(&mut panel, before), [1, 1], "the ink and the printable color as the drawing opened");
    assign(&mut panel, cms::FOGRA52_CMYK);
    let after = shown();
    assert!(before.iter().zip(&after).all(|(before, after)| before.to_hex() != after.to_hex()), "the profiles show the colors differently");
    assert_eq!((drawn(&mut panel, before), drawn(&mut panel, after)), ([0, 0], [1, 1]), "after the drawing takes another profile");
    panel.click("Teal ink");
    assert_eq!(held(&panel)["color"], srgba(&ink).to_hex(), "a pick is the color the swatch shows");

    set(&panel, "library", json!(1));
    let kept = held(&panel);
    assert!(kept["swatch"].is_array(), "{kept}");
    assign(&mut panel, cms::GENERIC_CMYK);
    assert_eq!(held(&panel), kept, "the color, the picked swatch and the library stay");

    let generic = inks(&mut panel);
    assign(&mut panel, cms::FOGRA52_CMYK);
    let followed = inks(&mut panel);
    assert_ne!(followed, generic, "the two profiles give the color other inks");
    let (ctx, picker) = (panel.ctx().clone(), id(&panel.app()));
    panel.app().dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, picker));
    panel.frame();
    panel.app().run("ui.colorPicker", json!({})).unwrap();
    panel.frame();
    assert_eq!(followed, inks(&mut panel), "the inks a picker opened now gives");
    let picker = id(&panel.app());
    panel.app().dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, picker));
    panel.frame();

    panel.app().run("paint.setFill", json!({"color": {"c": 20, "m": 60, "y": 10, "k": 5}})).unwrap();
    panel.app().run("ui.colorPicker", json!({})).unwrap();
    panel.frame();
    assign(&mut panel, cms::GENERIC_CMYK);
    let picker = id(&panel.app());
    assert!(panel.app().dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, picker)));
    panel.frame();
    assert_eq!(crate::panels::current_paints(&panel.app()).0.color(), Some(Color::cmyk(0.2, 0.6, 0.1, 0.05)), "OK keeps the fill's inks");
}

/// An open picker of an RGB drawing shows its swatches through the RGB profile a command assigns the drawing.
#[test]
fn an_open_picker_of_an_rgb_drawing_follows_its_rgb_profile() {
    use crate::tests::panel_harness::previews_of;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::an_open_picker_of_an_rgb_drawing_follows_its_rgb_profile") {
        return;
    }
    let stored = Color::from_hex("#2a7b9d").unwrap();
    let mut panel = swatch_view_panel("rgb", |app| {
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        app.run("swatch.new", json!({"name": "Blue", "color": "#2a7b9d"})).unwrap();
        app.run("ui.colorPicker", json!({})).unwrap();
    });
    assert_eq!(previews_of(&mut panel, stored), 1, "in Display P3");
    let before = stored.to_hex();
    panel.app().run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    panel.frame();
    panel.frame();
    assert_ne!(before, stored.to_hex(), "the two profiles show the swatch differently");
    let before = Color::from_hex(&before).unwrap();
    assert_eq!([before, stored].map(|color| previews_of(&mut panel, color)), [0, 1], "in sRGB");
}

/// The gamut warning of the fill's picker offers the nearest printable color of the drawing it opened on, also when
/// another one with other inks comes in front.
#[test]
fn a_fill_pickers_gamut_warning_keeps_its_own_drawings_inks() {
    use crate::tests::panel_harness::Panel;

    if !crate::testing::in_own_process("dialogs::color_picker::tests::a_fill_pickers_gamut_warning_keeps_its_own_drawings_inks") {
        return;
    }
    let (mut app, _) = app();
    app.run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    app.run("paint.setFill", json!({"color": VIVID.to_hex()})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 700.0));
    panel.app().run("ui.colorPicker", json!({"stroke": false})).unwrap();
    panel.frame();
    let printable = |app: &VectorcraftApp| gamut(app).nearest(srgba(&VIVID)).expect("outside the gamut").to_hex();
    let own = printable(&panel.app());
    panel.app().run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
    assert_ne!(printable(&panel.app()), own, "the two profiles print the color differently");
    panel.click("Out of gamut for printing: click for the nearest printable color");
    let picker = id(&panel.app());
    let picked = panel.app().dialogs().unwrap().with(|h| h.get_by_id::<ColorPickerDialog>(picker).and_then(ColorPickerDialog::current));
    assert_eq!(picked.expect("the picker holds a color").color.to_hex(), own);
}

/// A script's picker for a CMYK document draws the view through that document's CMYK profile, also while an RGB document
/// is in front.
#[test]
fn a_script_pickers_swatch_view_draws_through_the_scripts_profile() {
    use crate::panels::color::GAMUT_MAPS;
    use crate::tests::panel_harness::previews_of;

    let profiles = (None, Some(cms::FOGRA52_CMYK.to_string()));
    let shown = |color: Srgba| Color::from_hex(&color.to_hex()).unwrap();
    let own = shown(gamut_of(script_inks(&profiles)).nearest(srgba(&VIVID)).expect("outside the script's gamut"));
    let front = shown(printable_display(true, srgba(&VIVID)));
    assert_ne!(own.to_hex(), front.to_hex(), "the two profiles print the color differently");

    let before = GAMUT_MAPS.get();
    let mut panel = swatch_view_panel("rgb", |app| {
        let doc = app.session.active().map(|state| state.doc.clone());
        open_for_script(app, Color::WHITE, true, profiles.clone(), doc.as_deref());
    });
    let mapped = GAMUT_MAPS.get();
    assert!(mapped > before, "the first frame maps the swatches");
    let previews = [own, front, VIVID].map(|color| previews_of(&mut panel, color));
    assert_eq!(previews, [1, 0, 0], "previews through the script's profile, the front one and as stored");
    panel.frame();
    assert_eq!(GAMUT_MAPS.get(), mapped, "later frames reuse the mapped swatches");
    assert_eq!(pick_vivid(&mut panel), srgba(&VIVID));
}

fn import_unrelated_palette(app: &mut VectorcraftApp, count: usize) -> Value {
    let mut data = String::from("GIMP Palette\nName: Unrelated\n");
    for i in 0..count {
        data.push_str(&format!("10 20 30 Unrelated {i}\n"));
    }
    let library = app.session.execute("swatch.library.load", &json!({"data": data, "name": "unrelated.gpl"})).unwrap()["library"].clone();
    app.session.execute("swatch.library.add", &json!({"library": library})).unwrap()["added"].clone()
}

/// Undoing an unrelated palette import must leave the open picker's link verified.
#[test]
fn unchanged_picker_ok_keeps_link_after_large_swatch_import_undo() {
    for count in [300, 700, 4096] {
        let (mut app, ctx) = app_with_ink(true);
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        let expected = paint_of(&app, false);
        app.run("ui.colorPicker", json!({})).unwrap();
        frame(&mut app, &ctx);
        let names = import_unrelated_palette(&mut app, count);
        assert_eq!(names.as_array().unwrap().len(), count);
        app.session.execute("edit.undo", &json!({})).unwrap();
        let before = undo_len(&app);
        ok(&mut app, &ctx);
        assert_eq!(paint_of(&app, false), expected, "palette size {count}");
        assert!(app.ui.color_guide_spot.is_some());
        assert_eq!(undo_len(&app), before);
    }
}

#[test]
fn a_script_picker_lists_swatches_from_its_document() {
    let (mut app, _ctx) = app();
    app.run("swatch.new", json!({"name": "Script document only", "color": "#112233"})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    app.run("file.new", json!({})).unwrap();
    app.run("swatch.new", json!({"name": "Front document only", "color": "#3366cc"})).unwrap();

    open_for_script(&mut app, Color::BLACK, false, (None, None), Some(&doc));
    let open = app.color_dialogs.pickers.last().unwrap();
    let (.., swatches) = open.view.iter().find(|(key, ..)| key == swatchlib::DOCUMENT_SWATCHES).expect("the document's swatches");
    assert!(swatches.iter().any(|swatch| swatch.name == "Script document only"));
    assert!(!swatches.iter().any(|swatch| swatch.name == "Front document only"));
}

/// A form dialog's color row draws an out-of-gamut color as it was picked over an RGB document and, once the document
/// turns CMYK, as its nearest CMYK color, keeping the picked value. A dialog of screen colors draws it as picked in
/// both modes.
#[test]
fn form_dialog_color_rows_draw_as_a_cmyk_document_prints() {
    use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};
    use craft::ui::contract::Bind;
    use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};

    let picked = [3.0 / 255.0, 7.0 / 255.0, 250.0 / 255.0];
    for (key, printed) in [("tintRows", true), (super::super::document_setup::KIND, false), ("jpgOptions", false)] {
        let (app, _) = app();
        let mut panel = Panel::new(app, |app, ui| {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            pump(app, ui.ctx());
        });
        panel.room(egui::vec2(900.0, 700.0));
        let ctx = panel.ctx().clone();
        let fields = DialogFields::from_pairs([("tint", FieldValue::Color(picked)), ("colorModel", FieldValue::Text("rgb".into()))]);
        let dialog = HostedParamDialog::new(&ctx, key, fields, move |fields| {
            let rows = vec![Param::new("tint", "Tint", ParamKind::color(None)), Param::new("colorModel", "Output", ParamKind::text("rgb"))];
            ParamDialog::new(key, "Tint", rows).values(Bind::bound(fields))
        });
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|h| h.open(dialog));
        panel.frame();
        panel.frame();
        assert_eq!(previews_of(&mut panel, VIVID), 1, "an RGB document's row draws the picked color for {key}");

        panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        panel.frame();
        panel.frame();
        if printed {
            assert_shown_printable(&mut panel, VIVID, 1);
        } else {
            assert_eq!(previews_of(&mut panel, VIVID), 1, "a screen color draws as picked over a CMYK document");
        }
        if key == "jpgOptions" {
            dialogs.with(|h| h.set_json_field(&ctx, dialog_id(key), "colorModel", json!("cmyk"))).unwrap();
            panel.frame();
            panel.frame();
            let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
            let ink = profiles.lab_to_cmyk(cms::lab::srgb_to_lab(picked), profiles.settings().intent);
            let samples = ink.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
            let [c, m, y, k] = samples.map(|sample| f32::from(sample) / 255.0);
            let [r, g, b] = profiles.display_rgb(&Color::cmyk(c, m, y, k));
            let expected = Color::from_hex(&Srgba::rgb(r, g, b).to_hex()).unwrap();
            assert_eq!(previews_of(&mut panel, expected), 1, "the row switches to the selected CMYK output profile");
        }
        let kept = dialogs.with(|h| h.get::<HostedParamDialog>().and_then(|d| d.fields().color("tint")));
        assert_eq!(kept, Some(picked), "the row keeps the picked value for {key}");
    }
}

/// The raster options Export As shows draw their custom background as the chosen format writes it, not as the CMYK
/// document prints it, and their colors belong to the drawing that opened Export As while another one is in front.
#[test]
fn export_as_raster_options_draw_colors_for_the_chosen_format_and_drawing() {
    use crate::tests::panel_harness::{Panel, previews_of};

    if !crate::testing::in_own_process("dialogs::color_picker::tests::export_as_raster_options_draw_colors_for_the_chosen_format_and_drawing") {
        return;
    }
    let (app, _) = app();
    let mut panel = Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        pump(app, ui.ctx());
    });
    panel.room(egui::vec2(1280.0, 1100.0));
    let ctx = panel.ctx().clone();
    // What the front drawing's profiles make of the picked color in a CMYK file.
    let in_inks = |panel: &Panel| {
        let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
        Color::from_hex(&raster_background_preview(&profiles, srgba(&VIVID)).to_hex()).unwrap()
    };
    panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    panel.app().run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    let source_inks = in_inks(&panel);
    panel.app().run("prefs.set", json!({"key": "exportAsRasterOptions", "value": true})).unwrap();
    panel.app().run("file.exportAs", json!({"format": "png"})).unwrap();
    let dialogs = panel.app().dialogs().unwrap();
    let export_as = dialog_id(super::super::export_as::KIND);
    let set = |field: &str, value: Value| dialogs.with(|h| h.set_json_field(&ctx, export_as, field, value)).unwrap();
    // Whether the background row draws the color as picked, and whether it draws it in the source drawing's inks.
    let drawn = |panel: &mut Panel| {
        panel.frame();
        panel.frame();
        [VIVID, source_inks].map(|color| previews_of(panel, color) > 0)
    };

    set("background", json!(VIVID.to_hex()));
    assert_eq!(drawn(&mut panel), [true, false], "PNG writes screen colors, so the background draws as picked");
    set("format", json!("jpg"));
    set("background", json!(VIVID.to_hex()));
    set("colorModel", json!("rgb"));
    assert_eq!(drawn(&mut panel), [true, false], "an RGB JPEG draws the background as picked");
    set("colorModel", json!("cmyk"));
    assert_eq!(drawn(&mut panel), [false, true], "a CMYK JPEG draws the background in its inks");

    panel.app().run("file.new", json!({"width": 50, "height": 50, "colorMode": "cmyk"})).unwrap();
    assert_ne!(in_inks(&panel).to_hex(), source_inks.to_hex(), "the drawing now in front prints the color differently");
    assert_eq!(drawn(&mut panel), [false, true], "the background keeps the inks of the drawing that opened Export As");
}
