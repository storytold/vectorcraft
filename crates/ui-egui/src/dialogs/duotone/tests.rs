use super::*;
use crate::VectorcraftApp;
use crate::panels::c32;
use crate::panels::color::printable_display;
use crate::panels::srgba;
use crate::tests::panel_harness::Panel;
use craft::ui::contract::Props as _;
use craft::ui::contract::Role;
use egui::{Key, Modifiers};
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::NodeId;
use vectorcraft_effects::addons::duotone::DUOTONE;

/// An app with a rectangle in a `mode` document, its Duotone effect's first tone on `color`.
fn tones_app(color: Value, mode: &str) -> (VectorcraftApp, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 50})).unwrap()["id"].as_u64().unwrap());
    app.run("swatch.new", json!({"name": "Ink", "color": "#e07020", "spot": true})).unwrap();
    app.run(
        "effect.apply",
        json!({"effect": DUOTONE, "item": null, "params": {"tones": [
            {"color": color, "curve": LINEAR, "active": true},
            {"color": "#654321", "curve": INVERSE, "active": false}
        ]}}),
    )
    .unwrap();
    (app, id)
}

fn panel(color: Value, mode: &str) -> (Panel, NodeId) {
    let (app, id) = tones_app(color, mode);
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 900.0));
    (panel, id)
}

fn fields(app: &VectorcraftApp) -> Value {
    let id = app.effect_dialogs.effect.as_ref().unwrap().id;
    super::super::tests_warp::json_fields(app, id)
}

fn open(panel: &mut Panel) {
    panel.app().run("effect.dialog", json!({"effect": DUOTONE, "index": 0, "item": null})).unwrap();
    panel.frame();
}

fn chip_count(shapes: &[egui::Shape], fill: egui::Color32) -> usize {
    shapes.iter().filter(|shape| matches!(shape, egui::Shape::Rect(rect) if rect.fill == fill)).count()
}

#[test]
fn tone_chip_draws_the_printable_color_in_cmyk() {
    let hex = "#0307fa";
    for mode in ["cmyk", "rgb"] {
        let (mut panel, id) = panel(json!(hex), mode);
        open(&mut panel);
        panel.frame();
        let color = Color::from_hex(hex).unwrap();
        let raw = c32(&color);
        let expected = if mode == "cmyk" {
            let printable = egui::Color32::from(printable_display(true, srgba(&color)));
            assert_ne!(printable, raw, "the process tone is outside the CMYK gamut");
            printable
        } else {
            raw
        };
        let (shapes, _) = panel.paint_at(1.0);
        assert_eq!(chip_count(&shapes, expected), 1, "the chip over a {mode} document");
        if mode == "cmyk" {
            assert_eq!(chip_count(&shapes, raw), 0, "the raw tone is absent from the painted chips");
        }
        assert_eq!(fields(&panel.app())["tones"][0]["color"], hex);
        let app = panel.app();
        let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
        assert_eq!(effect.params["tones"][0]["color"], hex);
    }
}

#[test]
fn open_tone_chip_follows_the_document_color_mode() {
    let hex = "#0307fa";
    let (mut panel, id) = panel(json!(hex), "rgb");
    let color = Color::from_hex(hex).unwrap();
    let raw = c32(&color);
    let printable = egui::Color32::from(printable_display(true, srgba(&color)));
    assert_ne!(raw, printable, "the process tone is outside the CMYK gamut");
    open(&mut panel);
    let (shapes, _) = panel.paint_at(1.0);
    assert_eq!(chip_count(&shapes, raw), 1, "the open dialog draws the RGB tone");

    panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    panel.frame();
    panel.frame();
    let (shapes, _) = panel.paint_at(1.0);
    assert_eq!(chip_count(&shapes, printable), 1, "the open dialog draws the printable tone");
    assert_eq!(chip_count(&shapes, raw), 0, "the RGB tone is absent from the painted chips");
    let app = panel.app();
    assert_eq!(fields(&app)["tones"][0]["color"], hex);
    let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
    assert_eq!(effect.params["tones"][0]["color"], hex);
}

/// With another drawing in front, a tone's chip and hex field keep showing its color through its own drawing's
/// profile.
#[test]
fn tones_show_through_their_own_drawings_profile() {
    use crate::tests::panel_harness::{behind_an_srgb_drawing, previews_of, shows_hex};
    use vectorcraft_color::cms;

    if !crate::testing::in_own_process("dialogs::duotone::tests::tones_show_through_their_own_drawings_profile") {
        return;
    }
    let tone = "#2a7b9d";
    let (mut panel, _) = panel(json!(tone), "rgb");
    panel.app().run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    open(&mut panel);
    let [own, front] = behind_an_srgb_drawing(&mut panel.app(), Color::from_hex(tone).unwrap());
    panel.frame();
    panel.frame();
    assert_eq!([own, front].map(|color| previews_of(&mut panel, color)), [1, 0], "the tone's chip");
    assert_eq!([own, front].map(|color| shows_hex(&panel, color)), [true, false], "the tone's hex field");
}

/// A hex code typed in the window's first frame after another drawing came in front is read through the tone's own
/// drawing.
#[test]
fn a_tone_typed_right_after_a_switch_reads_through_its_own_drawing() {
    use crate::tests::panel_harness::behind_an_srgb_drawing;
    use vectorcraft_color::cms;

    if !crate::testing::in_own_process("dialogs::duotone::tests::a_tone_typed_right_after_a_switch_reads_through_its_own_drawing") {
        return;
    }
    let mut panel = Panel::new(tones_app(json!("#123456"), "rgb").0, |app, ui| app.ui(ui));
    panel.room(egui::vec2(1440.0, 900.0));
    panel.app().run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    open(&mut panel);
    let own = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
    panel.click_role("Tone 1", Role::TEXT_INPUT);
    panel.key(Key::A, Modifiers::COMMAND);
    let typed = Color::from_hex("#2a7b9d").unwrap();
    behind_an_srgb_drawing(&mut panel.app(), typed);
    panel.frame_with(vec![egui::Event::Text("2a7b9d".into())]);
    let tone = tone_color(&fields(&panel.app())["tones"][0]);
    assert_eq!(cms::with_active(own, || tone.to_hex()), "#2a7b9d");
}

/// A hex code typed for a tone is the color the field and the chip then show, also where the document's RGB space
/// gives those numbers another color.
#[test]
fn a_typed_tone_is_the_color_it_shows() {
    use vectorcraft_color::cms;

    if !crate::testing::in_own_process("dialogs::duotone::tests::a_typed_tone_is_the_color_it_shows") {
        return;
    }
    for profile in [cms::SRGB, cms::DISPLAY_P3] {
        let (mut panel, id) = panel(json!("#123456"), "rgb");
        panel.app().run("edit.assignProfile", json!({"rgb": profile})).unwrap();
        open(&mut panel);
        panel.click_role("Tone 1", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2a7b9d");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(tone_color(&fields(&panel.app())["tones"][0]).to_hex(), "#2a7b9d", "{profile}: in the dialog");
        panel.click("OK");
        panel.frame();
        let app = panel.app();
        let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
        assert_eq!(tone_color(&effect.params["tones"][0]).to_hex(), "#2a7b9d", "{profile}: in the effect");
    }
}

#[test]
fn canceled_swatch_and_curve_choices_preserve_the_process_tone() {
    for commit in [false, true] {
        let (mut panel, id) = panel(json!("#123456"), "rgb");
        let original = panel.app().session.active().unwrap().doc.clone();
        let undo = panel.app().session.active().unwrap().history.undo.len();
        open(&mut panel);
        let opening = fields(&panel.app());
        let tones = fields(&panel.app())["tones"].clone();
        panel.click_role("Tone 1", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Escape, Modifiers::NONE);
        assert_eq!(fields(&panel.app())["tones"], tones, "canceled swatch navigation preserves the original process color");
        panel.click_role("Curve", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Escape, Modifiers::NONE);
        assert_eq!(fields(&panel.app())[TONE], opening[TONE], "the curve remains on Tone 1 without adding a field");
        assert_eq!(fields(&panel.app())["tones"], tones);
        if commit {
            panel.click_role("Tone 1", Role::COMBO_BOX);
            panel.click_role("Ink", Role::LIST_BOX_OPTION);
            panel.click_role("Curve", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
            assert_eq!(fields(&panel.app())[TONE], 1);
        }
        panel.click("OK");
        panel.frame();
        assert!(panel.app().effect_dialogs.effect.is_none());
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + usize::from(commit));
        if commit {
            {
                let app = panel.app();
                let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
                assert_eq!(effect.params["tones"][0]["swatch"], "Ink");
                assert_eq!(tone_color(&effect.params["tones"][0]), Color::from_hex("#e07020").unwrap());
            }
            panel.app().run("edit.undo", json!({})).unwrap();
        }
        assert_eq!(panel.app().session.active().unwrap().doc, original);
    }
}

/// The tone rows' menus start at one x and their hex fields at another, whatever the widths of the tones' names. A
/// tone with a swatch has no hex field and leaves the others where they are.
#[test]
fn tone_controls_stand_in_columns() {
    let (mut panel, _) = panel(json!("#123456"), "rgb");
    open(&mut panel);
    panel.frame();
    let aligned = |panel: &Panel, role: Role, names: &[&str]| {
        let lefts: Vec<(&str, f32)> = names.iter().map(|name| (*name, panel.rect_role(name, role).left())).collect();
        let (first, x) = lefts[0];
        for (name, left) in &lefts {
            assert!((left - x).abs() < 0.5, "{name}'s {role:?} starts at x {left}, {first}'s at x {x}");
        }
    };
    let names = tone_labels();
    aligned(&panel, Role::COMBO_BOX, &names);
    aligned(&panel, Role::TEXT_INPUT, &names);
    panel.click_role("Tone 2", Role::COMBO_BOX);
    panel.click_role("Ink", Role::LIST_BOX_OPTION);
    panel.frame();
    assert_eq!(fields(&panel.app())["tones"][1]["swatch"], "Ink");
    aligned(&panel, Role::COMBO_BOX, &names);
    aligned(&panel, Role::TEXT_INPUT, &["Tone 1", "Tone 3", "Tone 4"]);
}

#[test]
fn hex_escape_discards_the_modal_preview_for_each_color_representation() {
    for color in [json!("#123456"), json!(Color::rgb(0.1, 0.2, 0.3)), json!(Color::cmyk(0.1, 0.2, 0.3, 0.4))] {
        let (mut panel, id) = panel(color, "rgb");
        let original = panel.app().session.active().unwrap().doc.clone();
        let undo = panel.app().session.active().unwrap().history.undo.len();
        open(&mut panel);
        let opening = fields(&panel.app());
        let live = panel.app().session.active().unwrap().doc.node(id).unwrap().appearance.effects[0].params.clone();
        panel.click_role("Tone 1", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("abcdef");
        assert_ne!(fields(&panel.app()), opening, "the typed hex changes the color preview");
        assert_eq!(tone_color(&fields(&panel.app())["tones"][0]), Color::from_hex("#abcdef").unwrap());
        {
            let app = panel.app();
            let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
            assert_ne!(effect.params, live, "the effect previews the typed color");
        }
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(panel.app().effect_dialogs.effect.is_none(), "Escape discards the modal dialog");
        assert_eq!(panel.app().session.active().unwrap().doc, original);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        open(&mut panel);
        panel.click_role("Tone 1", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("abcdef");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(tone_color(&fields(&panel.app())["tones"][0]), Color::from_hex("#abcdef").unwrap());
        panel.click("OK");
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, original);
    }
}
