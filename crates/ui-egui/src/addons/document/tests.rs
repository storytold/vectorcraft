use serde_json::json;
use vectorcraft_engine::Session;

use crate::addons::dialogs::tests as host;
use crate::tests::panel_harness::Panel as Harness;
use crate::{VectorcraftApp, menus};

include!("../../tests/support/addons/document/tests.rs");

/// A window, a document of three 100 × 80 artboards with the second active, and a red fill.
fn boards() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 100, "height": 80, "artboards": 3})).unwrap();
    app.sync_views();
    if let Some(v) = app.view_mut() {
        v.artboard = 1;
    }
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app
}

/// The names of the document's top-level layers, bottom first.
fn layer_names(app: &VectorcraftApp) -> Vec<String> {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.display_name()).collect()
}

/// The bounds and fill of each object on the bottom layer.
fn bottom_art(app: &VectorcraftApp) -> Vec<(craft_geom::Rect, vectorcraft_color::Paint)> {
    let doc = &app.session.doc().unwrap().doc;
    let art = doc.layers[0].children().map(|c| c.to_vec()).unwrap_or_default();
    art.iter().map(|n| (n.geometric_bounds().unwrap(), n.appearance.fill_paint())).collect()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn flood_fill_typed_layer_name_previews_and_ok_applies_one_step() {
    let app = boards();
    let undo = undo_len(&app);
    let artboard = app.session.doc().unwrap().doc.artboards[1].rect;
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Flood Fill Artboards…");
    panel.frame();
    panel.click("Layer");
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("Paper");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::from_hex("#ff0000").unwrap());
    {
        let app = panel.app();
        assert_eq!(layer_names(&app)[0], "Paper", "the preview makes the typed layer at the bottom");
        assert_eq!(bottom_art(&app), [(artboard, red.clone())], "the active artboard, in the current fill");
        assert_eq!(undo_len(&app), undo, "the preview is still temporary");
    }
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert!(!app.any_dialog_open());
    assert_eq!(layer_names(&app), ["Paper", "Layer 1"]);
    assert_eq!(bottom_art(&app), [(artboard, red)]);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Flood Fill Artboards");
}

#[test]
fn flood_fill_active_artboard_records_a_relative_action_target() {
    let mut app = boards();
    let start = app.session.journal.len();
    let opening_board = app.session.doc().unwrap().doc.artboards[1].rect;
    click(&mut app, "Flood Fill Artboards…");
    let id = host::dialog_id(&app);
    let params = host::read(&app, id, super::flood_params);
    assert_eq!(params["activeArtboard"], json!(1));
    assert!(params.get("artboards").is_none());
    app.view_mut().unwrap().artboard = 2;
    host::set(&app, id, "layer", json!("Paper"));
    host::frame(&mut app);
    assert_eq!(bottom_art(&app)[0].0, opening_board);
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!(bottom_art(&app)[0].0, opening_board);
    let journal = app.session.journal.since(start);
    let (_, params) = journal.iter().find(|(cmd, _)| cmd == super::FLOOD_FILL).unwrap();
    assert_eq!(params["activeArtboard"], json!(1));
    let steps = app.session.journal_for_action(start);
    let (command, params) = steps.iter().find(|(cmd, _)| cmd == super::FLOOD_FILL).unwrap();
    assert!(params.get("activeArtboard").is_none());
    assert!(params.get("artboards").is_none());
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.sync_views();
    let playback_board = app.session.doc().unwrap().doc.artboards[0].rect;
    app.run(command, params.clone()).unwrap();
    assert_eq!(bottom_art(&app)[0].0, playback_board);
}

#[test]
fn flood_fill_cancel_rolls_the_preview_back() {
    let app = boards();
    let (undo, doc) = (undo_len(&app), app.session.doc().unwrap().doc.clone());
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Flood Fill Artboards…");
    panel.frame();
    assert_eq!(layer_names(&panel.app())[0], "Flood Fill", "previewed");
    panel.click("Cancel");
    panel.frame();
    let app = panel.app();
    assert!(!app.any_dialog_open());
    assert_eq!((*app.session.doc().unwrap().doc == *doc, undo_len(&app)), (true, undo), "nothing kept");
}

#[test]
fn flood_fill_all_artboards_in_a_chosen_color() {
    let srgb = std::sync::Arc::new(vectorcraft_color::cms::Cms::new(&Default::default()).unwrap());
    vectorcraft_color::cms::with_active(srgb, || {
        let mut app = boards();
        click(&mut app, "Flood Fill Artboards…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "artboards", json!("all"));
        assert_eq!(host::read(&app, id, |f| f.color("color")), Some([1.0, 0.0, 0.0]), "Color opens on the current fill's color");
        host::set(&app, id, "fill", json!("color"));
        host::set(&app, id, "color", json!([0.0, 0.0, 1.0]));
        let params = host::read(&app, id, super::flood_params);
        assert_eq!(params, json!({"all": true, "color": [0.0, 0.0, 1.0], "layer": "Flood Fill"}));
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::from_hex("#0000ff").unwrap());
        let artboards: Vec<_> = app.session.doc().unwrap().doc.artboards.iter().map(|a| (a.rect, blue.clone())).collect();
        assert_eq!(bottom_art(&app), artboards, "one rectangle per artboard, in the dialog's color");
    });
}

/// In a working RGB space other than sRGB, switching from Current Fill to Color without editing the
/// color fills the artboards in the current fill's color.
#[test]
fn flood_fill_color_keeps_the_current_fill_in_a_non_srgb_working_space() {
    use vectorcraft_color::{Color, cms};
    let settings = cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() };
    let wide = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
    cms::with_active(wide, || {
        assert!(!cms::active().rgb_is_srgb());
        let mut app = boards();
        app.run("paint.setFill", json!({"color": [0.6, 0.5, 0.4]})).unwrap();
        click(&mut app, "Flood Fill Artboards…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "fill", json!("color"));
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        let art = bottom_art(&app);
        assert_eq!(art.len(), 1);
        let Some(Color::Rgb { r, g, b }) = art[0].1.color() else { panic!("an RGB fill: {:?}", art[0].1) };
        for (got, want) in [(r, 0.6), (g, 0.5), (b, 0.4)] {
            assert!((got - want).abs() < 1e-3, "{:?} is the current fill [0.6, 0.5, 0.4]", [r, g, b]);
        }
    });
}

/// A current fill outside the sRGB gamut, whose shown color does not convert back to it, keeps its
/// working components when Color is picked without editing the color.
#[test]
fn flood_fill_color_keeps_an_out_of_srgb_current_fill() {
    use vectorcraft_color::cms;
    let settings = cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() };
    let wide = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
    cms::with_active(wide, || {
        let shown = vectorcraft_color::Color::rgb(0.0, 1.0, 0.0).to_rgb();
        assert_ne!(super::working_rgb(shown), json!([0.0, 1.0, 0.0]), "{shown:?} does not convert back to the fill");
        let mut app = boards();
        app.run("paint.setFill", json!({"color": [0.0, 1.0, 0.0]})).unwrap();
        click(&mut app, "Flood Fill Artboards…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "fill", json!("color"));
        let params = host::read(&app, id, super::flood_params);
        assert_eq!(params["color"], json!([0.0, 1.0, 0.0]));
    });
}

/// In a CMYK document, an RGB current fill kept by picking Color without editing it stays RGB.
#[test]
fn flood_fill_color_keeps_an_rgb_current_fill_in_a_cmyk_document() {
    use vectorcraft_color::Color;
    let mut app = boards();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"color": [0.6, 0.5, 0.4], "keepModel": true})).unwrap();
    click(&mut app, "Flood Fill Artboards…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "fill", json!("color"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    let art = bottom_art(&app);
    assert_eq!(art.len(), 1);
    let Some(Color::Rgb { r, g, b }) = art[0].1.color() else { panic!("an RGB fill: {:?}", art[0].1) };
    for (got, want) in [(r, 0.6), (g, 0.5), (b, 0.4)] {
        assert!((got - want).abs() < 1e-3, "{:?} is the current fill [0.6, 0.5, 0.4]", [r, g, b]);
    }
}

/// The color the Flood Fill Artboards color row tests pick: a blue outside the CMYK gamuts they use.
const FLOOD_FILL_PICK: [f32; 3] = [3.0 / 255.0, 7.0 / 255.0, 250.0 / 255.0];

/// Flood Fill Artboards opened on a document in color mode `mode`, with Color set to [`FLOOD_FILL_PICK`], after two frames.
fn flood_fill_color_row(mode: &str) -> (Harness, craft::ui::dialog::DialogId) {
    let mut panel = Harness::new(boards(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 700.0));
    let id = {
        let mut app = panel.app();
        app.run("file.documentColorMode", json!({"mode": mode})).unwrap();
        click(&mut app, "Flood Fill Artboards…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "fill", json!("color"));
        host::set(&app, id, "color", json!(FLOOD_FILL_PICK));
        id
    };
    panel.frame();
    panel.frame();
    (panel, id)
}

/// Flood Fill Artboards' color row follows the drawing it opened on while another drawing is active. Over an RGB drawing
/// the row draws the picked color, and over a CMYK drawing it draws the nearest color that drawing prints.
#[test]
fn flood_fill_color_row_follows_the_opening_drawing() {
    use crate::panels::color::gamut_of;
    use crate::tests::panel_harness::{assert_shown_printable, previews_of};
    use craft::theme::Srgba;
    use vectorcraft_color::Color;
    use vectorcraft_engine::cmd::colormgmt::doc_cms;

    let raw = Color::rgb8(3, 7, 250);
    for (opening_mode, front_mode) in [("rgb", "cmyk"), ("cmyk", "rgb")] {
        let (mut panel, id) = flood_fill_color_row(opening_mode);
        let expected = if opening_mode == "cmyk" {
            assert_shown_printable(&mut panel, raw, 1);
            let [r, g, b] = FLOOD_FILL_PICK;
            let profiles = doc_cms(&panel.app().session.doc().unwrap().doc);
            let shown = gamut_of(profiles).nearest(Srgba::rgb(r, g, b)).expect("the picked color is outside the drawing's CMYK gamut");
            Color::from_hex(&shown.to_hex()).unwrap()
        } else {
            assert_eq!(previews_of(&mut panel, raw), 1);
            raw
        };

        panel.app().run("file.new", json!({"width": 200, "height": 200, "colorMode": front_mode})).unwrap();
        panel.app().run("document.activate", json!({"index": 1})).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(previews_of(&mut panel, expected), 1, "the row follows the {opening_mode} drawing behind the {front_mode} drawing");
        if opening_mode == "cmyk" {
            assert_eq!(previews_of(&mut panel, raw), 0, "the CMYK drawing's row does not draw the picked color");
        }
        assert_eq!(host::read(&panel.app(), id, |fields| fields.color("color")), Some(FLOOD_FILL_PICK));
    }
}

/// Flood Fill Artboards' color row, opened on a CMYK drawing without an assigned CMYK profile, follows a change of the
/// working CMYK profile while a drawing with its own CMYK profile is active.
#[test]
fn flood_fill_background_color_row_follows_the_working_cmyk_profile() {
    use crate::panels::color::gamut_of;
    use crate::tests::panel_harness::previews_of;
    use craft::theme::Srgba;
    use vectorcraft_color::{Color, cms};

    if !crate::testing::in_own_process("addons::document::tests::flood_fill_background_color_row_follows_the_working_cmyk_profile") {
        return;
    }
    cms::set_active(&Default::default()).unwrap();
    let (mut panel, id) = flood_fill_color_row("cmyk");
    assert!(panel.app().session.doc().unwrap().doc.color_profiles.cmyk.is_none());
    {
        let mut app = panel.app();
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
    }
    let printable = || {
        let [r, g, b] = FLOOD_FILL_PICK;
        let shown = gamut_of(cms::working()).nearest(Srgba::rgb(r, g, b)).expect("the picked color is outside the working CMYK gamut");
        Color::from_hex(&shown.to_hex()).unwrap()
    };
    panel.frame();
    panel.frame();
    let old = printable();
    assert_eq!(previews_of(&mut panel, old), 1, "the background row uses the original working CMYK profile");

    let front_key = crate::panels::color_key();
    panel.app().run("edit.colorSettings", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    let new = printable();
    assert_ne!(old.to_hex(), new.to_hex(), "the working profiles print the picked color differently");
    panel.frame();
    panel.frame();
    assert_eq!(crate::panels::color_key(), front_key, "the active drawing keeps its assigned CMYK profile");
    assert_eq!(previews_of(&mut panel, new), 1, "the background row uses the new working CMYK profile");
    assert_eq!(previews_of(&mut panel, old), 0, "the original printable color is gone");
    assert_eq!(host::read(&panel.app(), id, |fields| fields.color("color")), Some(FLOOD_FILL_PICK));
}

/// Flood Fill Artboards' color row follows a CMYK profile assigned to the drawing it opened on when a command batch brings
/// that drawing to the front, assigns the profile and sends it back between two frames.
#[test]
fn flood_fill_background_color_row_follows_the_owners_assigned_profile() {
    use crate::panels::color::gamut_of;
    use crate::tests::panel_harness::previews_of;
    use craft::theme::Srgba;
    use vectorcraft_color::{Color, cms};
    use vectorcraft_engine::cmd::colormgmt::doc_cms;

    if !crate::testing::in_own_process("addons::document::tests::flood_fill_background_color_row_follows_the_owners_assigned_profile") {
        return;
    }
    cms::set_active(&Default::default()).unwrap();
    let (mut panel, id) = flood_fill_color_row("cmyk");
    assert!(panel.app().session.doc().unwrap().doc.color_profiles.is_empty());
    {
        let mut app = panel.app();
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
    }
    let printable = |app: &VectorcraftApp| {
        let doc = &app.session.documents()[0].doc;
        let [r, g, b] = FLOOD_FILL_PICK;
        let shown = gamut_of(doc_cms(doc)).nearest(Srgba::rgb(r, g, b)).expect("the picked color is outside the owner's CMYK gamut");
        Color::from_hex(&shown.to_hex()).unwrap()
    };
    panel.frame();
    panel.frame();
    let old = printable(&panel.app());
    assert_eq!(previews_of(&mut panel, old), 1, "the background row uses the owner's original CMYK gamut");

    {
        let mut app = panel.app();
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("edit.assignProfile", json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
        app.run("document.activate", json!({"index": 1})).unwrap();
    }
    panel.frame();
    panel.frame();
    let new = printable(&panel.app());
    assert_ne!(old, new, "the owner's profiles print the picked color differently");
    assert_eq!(previews_of(&mut panel, new), 1, "the background row uses the owner's assigned CMYK profile");
    assert_eq!(previews_of(&mut panel, old), 0, "the original printable color is gone");
    assert_eq!(host::read(&panel.app(), id, |fields| fields.color("color")), Some(FLOOD_FILL_PICK));
}

#[test]
fn flood_fill_layer_name_limit_counts_characters_after_trimming() {
    let mut app = boards();
    click(&mut app, "Flood Fill Artboards…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "layer", json!("é".repeat(256)));
    assert!(!host::confirm(&app, id));
    host::frame(&mut app);
    assert!(app.any_dialog_open());
    let name = "é".repeat(255);
    host::set(&app, id, "layer", json!(format!("  {name}  ")));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(!app.any_dialog_open());
    assert_eq!(layer_names(&app)[0], name);
}

#[test]
fn flood_fill_rejects_a_layer_with_a_clipping_mask_and_keeps_the_dialog_open() {
    let mut app = boards();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let layer = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.clippingMask.toggle", json!({"id": layer.0})).unwrap();
    assert!(app.session.doc().unwrap().doc.node(layer).unwrap().clips());
    let name = app.session.doc().unwrap().doc.node(layer).unwrap().name.clone().unwrap();
    click(&mut app, "Flood Fill Artboards…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "layer", json!(format!("  {name}  ")));
    assert!(!host::confirm(&app, id));
    host::frame(&mut app);
    assert!(app.any_dialog_open());
    assert_eq!(host::read(&app, id, |f| f.text("layer").map(str::to_owned)), Some(format!("  {name}  ")));
    host::set(&app, id, "layer", json!("Paper"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(!app.any_dialog_open());
    assert_eq!(layer_names(&app)[0], "Paper");
}

#[test]
fn flood_fill_current_fill_without_a_fill_keeps_the_dialog_open() {
    let mut app = boards();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    let before = app.session.doc().unwrap().history.undo.len();
    click(&mut app, "Flood Fill Artboards…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "layer", json!("Paper"));
    host::set(&app, id, "fill", json!("current"));
    assert!(!host::confirm(&app, id));
    host::frame(&mut app);
    assert!(app.any_dialog_open());
    assert_eq!(host::read(&app, id, |f| f.text("layer").map(str::to_owned)), Some("Paper".to_owned()));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before);
    host::set(&app, id, "fill", json!("color"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(!app.any_dialog_open());
    assert_eq!(layer_names(&app)[0], "Paper");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), before + 1);
}

#[test]
fn flood_fill_menu_dialog_is_refused_without_a_document() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    assert!(app.run("ui.menuDialog", json!({"command": super::FLOOD_FILL})).is_err(), "the command is off without a document");
    assert!(!app.any_dialog_open());
}

/// With New Art Has Basic Appearance off and no fill, reopening the dialog while a Color preview is
/// showing opens it on the fill from before the preview, not on the previewed rectangles' fill.
#[test]
fn flood_fill_reopened_during_a_color_preview_reads_the_fill_before_it() {
    let mut app = boards();
    app.run("appearance.setNewArtBasic", json!({"on": false})).unwrap();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    app.run("ui.menuDialog", json!({"command": super::FLOOD_FILL})).unwrap();
    let id = host::dialog_id(&app);
    host::set(&app, id, "color", json!([0.0, 0.0, 1.0]));
    host::frame(&mut app);
    assert_eq!(layer_names(&app)[0], "Flood Fill", "previewed");
    app.run("ui.menuDialog", json!({"command": super::FLOOD_FILL})).unwrap();
    let id = host::dialog_id(&app);
    assert_eq!(host::read(&app, id, |f| f.text("fill").map(str::to_owned)), Some("color".to_owned()));
}

#[test]
fn flood_fill_opens_on_color_without_a_fill_and_needs_a_layer_name() {
    let mut app = boards();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    click(&mut app, "Flood Fill Artboards…");
    let id = host::dialog_id(&app);
    assert_eq!(host::read(&app, id, |f| f.text("fill").map(str::to_owned)), Some("color".to_owned()));
    host::set(&app, id, "layer", json!("  "));
    assert!(!host::confirm(&app, id), "OK is off without a layer name");
    host::set(&app, id, "layer", json!("Back"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!(layer_names(&app)[0], "Back");
}
