use super::*;
use vectorcraft_engine::Session;

#[test]
fn create_new_swatch_requires_a_drawing_but_copy_color_remains_available() {
    let enabled = |app: &VectorcraftApp, command| {
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        states.get(&CommandRef::from(command)).is_some_and(|state| state.is_enabled())
    };
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let new_swatch = CommandRef::from(ColorPanelCommand::NewSwatch).id;
    for _ in 0..2 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.session.fill_active = true;
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        assert!(enabled(&app, ColorPanelCommand::NewSwatch));
        assert!(enabled(&app, ColorPanelCommand::CopyHex));
        let before = app.session.active().unwrap().doc.swatches.len();
        app.run(&new_swatch, json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.swatches.len(), before + 1);
        app.session.execute("file.close", &json!({"index": 0})).unwrap();
        assert!(enabled(&app, ColorPanelCommand::CopyHex));
        assert!(!enabled(&app, ColorPanelCommand::NewSwatch));
        assert!(app.run(&new_swatch, json!({})).is_err());
    }
}

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app
}

fn paints_hex(app: &VectorcraftApp) -> (String, String) {
    let (f, s) = crate::panels::current_paints(app);
    (f.color().map(|c| c.to_hex()).unwrap_or_default(), s.color().map(|c| c.to_hex()).unwrap_or_default())
}

#[test]
fn color_panel_changes_hue_from_the_selected_characters_fill() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AAAA BBBB"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "color": "#ffffff"})).unwrap();
    app.select_tool("type");
    let select = |app: &mut VectorcraftApp, anchor, caret| {
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
    };
    select(&mut app, 5, 9);
    app.run("paint.setFill", json!({"color": "#8030c0"})).unwrap();
    select(&mut app, 0, 4);
    assert_eq!(target_now(&app).color(), Color::from_hex("#ffffff"));
    select(&mut app, 5, 9);

    let target = target_now(&app);
    let purple = Color::from_hex("#8030c0").unwrap();
    assert_eq!(target.color(), Some(purple));
    let [_, saturation, brightness] = purple.to_hsb();
    let new_color = Color::from_hsb(120.0, saturation, brightness);
    apply(&mut app, &target, new_color, Live::Released, false);

    let doc = &app.session.active().unwrap().doc;
    let vectorcraft_doc::NodeKind::Text(text) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("expected text") };
    let fills: Vec<_> = text.runs.iter().map(|run| (run.text.as_str(), run.style.fill.color())).collect();
    assert_eq!(fills, [("AAAA ", Color::from_hex("#ffffff")), ("BBBB", Some(new_color))]);
}

/// The fill's R, G and B from 0 to 1.
fn fill_rgb(app: &VectorcraftApp) -> [f32; 3] {
    working_rgb(&crate::panels::current_paints(app).0.color().expect("a solid fill"))
}

/// The mode the panel shows for the current target.
fn shown_mode(app: &VectorcraftApp) -> Option<ColorPanelMode> {
    match shown(app, &target_now(app)) {
        ColorPanelShown::Mode(m) => Some(m),
        _ => None,
    }
}

/// In a CMYK document the sliders keep the model picked in the panel for a gradient stop and a
/// freeform point, as they do for a solid fill.
#[test]
fn a_gradient_stop_and_a_freeform_point_keep_the_panels_model_in_a_cmyk_document() {
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let stops = json!([{"offset": 0, "color": {"c": 0, "m": 0, "y": 0, "k": 0}}, {"offset": 1, "color": {"c": 0, "m": 100, "y": 100, "k": 0}}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.select_tool("gradient");
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let orange = Color::rgb8(255, 128, 0);
    let tgt = target_with(&app, false);
    apply(&mut app, &tgt, orange, Live::Released, false);
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("still a gradient") };
    assert_eq!(g.gradient.stops[1].color, orange);
    app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
    let tgt = target_with(&app, false);
    assert!(matches!(tgt, Target::Point { index: 0, .. }), "a freeform point is the target");
    apply(&mut app, &tgt, orange, Live::Released, false);
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("still a gradient") };
    assert_eq!(g.freeform.map(|f| f.points[0].color), Some(orange));
}

/// With nothing selected, a freeform gradient fill is the default for new art: the panel edits its stops, since it
/// lies on no object.
#[test]
fn a_freeform_default_paints_stop_is_the_target() {
    let mut app = app();
    app.session.fill_active = true;
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
    let tgt = target_with(&app, false);
    assert!(matches!(tgt, Target::Stop { index: 0, .. }), "a stop is the target");
    apply(&mut app, &tgt, Color::rgb8(255, 128, 0), Live::Released, false);
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("still a gradient") };
    assert_eq!(g.gradient.stops[0].color, Color::rgb8(255, 128, 0));
}

/// In a CMYK document the menu's Create New Swatch saves the color the panel shows in that color's
/// model: an RGB object gives an RGB swatch, and CMYK, gray and spot colors give swatches of their
/// own colors.
#[test]
fn create_new_swatch_keeps_the_shown_colors_model_in_a_cmyk_document() {
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 60, "y": 90, "k": 0}, "spot": true})).unwrap();
    let newest = |app: &VectorcraftApp| app.session.doc().unwrap().doc.swatches.last().cloned().expect("a swatch");
    let ink = app.session.doc().unwrap().doc.swatch("Ink").and_then(|w| w.paint.color()).unwrap();
    for (fill, model) in [
        (json!({"color": "#336699", "keepModel": true}), vectorcraft_color::cms::Model::Rgb),
        (json!({"color": {"c": 10, "m": 20, "y": 30, "k": 5}}), vectorcraft_color::cms::Model::Cmyk),
        (json!({"color": {"gray": 0.4}}), vectorcraft_color::cms::Model::Gray),
        (json!({"swatch": "Ink"}), ink.model()),
    ] {
        app.run("paint.setFill", fill.clone()).unwrap();
        let shown = crate::panels::current_paints(&app).0.color().expect("a solid fill");
        assert_eq!(shown.model(), model, "{fill}");
        let count = app.session.doc().unwrap().doc.swatches.len();
        let tgt = target_now(&app);
        carry_out(&mut app, &tgt, ColorPanelAction::NewSwatch).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.swatches.len(), count + 1, "{fill}: one new swatch");
        let w = newest(&app);
        assert_eq!(w.paint.color(), Some(shown), "{fill}: the swatch has the shown color, {}", w.name);
    }
}

#[test]
fn a_color_panel_recent_chip_reapplies_its_cmyk_inks() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 25, "m": 75, "y": 50, "k": 12.5}})).unwrap();
    let ink = target_now(&app).color().unwrap();
    assert_eq!(ink, Color::cmyk(0.25, 0.75, 0.5, 0.125));
    app.run("paint.setFill", json!({"color": "#235bb0", "keepModel": true})).unwrap();
    let rgb = target_now(&app).color().unwrap();
    let receiver = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [receiver]})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_ne!(target_now(&app).color(), Some(ink));

    let mut panel = Panel::new(app, show);
    panel.click("C 25% M 75% Y 50% K 13%");
    assert_eq!(target_now(&panel.app()).color(), Some(ink));
    assert_eq!(shown_mode(&panel.app()), Some(ColorPanelMode::CmykSliders));
    panel.click(&srgba(&rgb).to_hex());
    assert_eq!(target_now(&panel.app()).color(), Some(rgb));
}

/// In a CMYK document a recent chip draws an out-of-gamut color as its nearest CMYK color. It stays the selected chip of
/// the edited color, and a click on it sets the stored color.
#[test]
fn a_cmyk_documents_recent_chip_draws_its_printable_color_and_sets_its_own() {
    use crate::tests::panel_harness::{Panel, previews_of};
    use craft::ui::contract::Role;

    let vivid = Color::rgb8(3, 7, 250);
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": vivid.to_hex(), "keepModel": true})).unwrap();
    let printable = indicator_color(&app, vivid);
    assert_ne!(printable.to_hex(), vivid.to_hex(), "the color is outside the CMYK gamut");
    let name = srgba(&vivid).to_hex();

    let mut panel = Panel::new(app, show);
    let chip = panel.rect_role(&name, Role::LIST_BOX_OPTION);
    let [r, g, b, _] = printable.to_rgba8(1.0);
    let drawn = panel.clipped_shapes().into_iter().any(|(_, shape)| {
        matches!(shape, egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_rgb(r, g, b) && chip.expand(0.5).contains_rect(rect.rect))
    });
    assert!(drawn, "the chip draws the printable color");
    assert_eq!(panel.selected_role(&name, Role::LIST_BOX_OPTION), Some(true), "the chip of the edited color is selected");

    panel.app().run("paint.setFill", json!({"color": "#808080"})).unwrap();
    panel.frame();
    assert_eq!(previews_of(&mut panel, vivid), 0, "nothing draws the stored color");
    panel.click_role(&name, Role::LIST_BOX_OPTION);
    assert_eq!(target_now(&panel.app()).color(), Some(vivid));
}

/// A Lab recent chip sets its own L*a*b* values, also for a color outside sRGB, on selected art's fill and stroke and on
/// the next object's paint.
#[test]
fn a_color_panel_recent_chip_reapplies_its_lab_values() {
    use crate::tests::panel_harness::Panel;

    let inside = Color::lab(51.0, 20.0, -25.0);
    let outside = Color::lab(65.0, 90.0, -75.0);
    for (selected, fill) in [(true, true), (true, false), (false, true), (false, false)] {
        let case = format!("selected: {selected}, fill: {fill}");
        let mut app = app();
        if !selected {
            app.run("select.none", json!({})).unwrap();
        }
        app.run("paint.toggleActive", json!({"fill": fill})).unwrap();
        let cmd = if fill { "paint.setFill" } else { "paint.setStroke" };
        for lab in [inside, outside] {
            app.run(cmd, json!({"color": color_json(&lab)})).unwrap();
            assert_eq!(target_now(&app).color(), Some(lab), "{case}");
        }
        app.run(cmd, json!({"color": "#22aa55", "keepModel": true})).unwrap();
        assert_eq!(shown_mode(&app), Some(ColorPanelMode::RgbSliders), "{case}");

        let mut panel = Panel::new(app, show);
        for lab in [inside, outside] {
            panel.click(&crate::panels::libraries::own_value(&lab));
            assert_eq!(target_now(&panel.app()).color(), Some(lab), "{case}");
            assert_eq!(shown_mode(&panel.app()), Some(ColorPanelMode::LabSliders), "{case}");
        }
    }
}

/// Each Recent Colors chip of the Color and Swatches panels is named by its color's values in the color's own model, and
/// hovering it shows them: hex only for an RGB color (#11408).
#[test]
fn a_recent_chip_shows_its_color_in_its_own_model() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (name, show) in [("Color", show as fn(&mut VectorcraftApp, &mut Ui)), ("Swatches", crate::panels::swatches::show)] {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("select.none", json!({})).unwrap();
        app.session.recent_colors.clear();
        let colors = [Color::rgb8(35, 91, 176), Color::Gray { k: 0.4 }, Color::lab(52.0, 70.0, -30.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)];
        for color in colors {
            app.run("paint.setFill", json!({"color": color_json(&color), "keepModel": true})).unwrap();
        }
        assert_eq!(app.session.recent_colors.iter().copied().rev().collect::<Vec<_>>(), colors, "{name}: the stored colors");

        let mut panel = Panel::new(app, show);
        for value in ["C 0% M 100% Y 0% K 0%", "K 40%", "L 52 a 70 b -30", "#235bb0"] {
            panel.frame();
            assert!(panel.shows_role(value, Role::LIST_BOX_OPTION), "{name}: a chip named {value}");
            assert!(panel.painted(value).is_empty(), "{name}: {value} is not painted before the chip is hovered");
            panel.hover(value);
            panel.advance(2.0);
            panel.frame();
            panel.frame();
            assert!(!panel.painted(value).is_empty(), "{name}: the tooltip shows {value}");
        }
    }
}

/// A printable color is mapped once under the color settings in use, whatever asks for it, and again under others. RGB
/// and Lab colors with the same components are kept apart, and a document that is not CMYK maps nothing.
#[test]
fn printable_colors_are_mapped_once_for_each_color_settings() {
    // Another test that registers a profile changes the settings key.
    if !crate::testing::in_own_process("panels::color::tests::printable_colors_are_mapped_once_for_each_color_settings") {
        return;
    }
    let maps = |read: &dyn Fn()| {
        let before = GAMUT_MAPS.get();
        read();
        GAMUT_MAPS.get() - before
    };
    let settings = |cmyk: &str| std::sync::Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
    let (rgb, lab) = (Color::rgb(0.0, 0.0, 1.0), Color::lab(0.0, 0.0, 1.0));
    let (first, second) = (settings(cms::GENERIC_CMYK), settings(cms::FOGRA52_CMYK));
    let shown = cms::with_active(first.clone(), || {
        assert_eq!(maps(&|| assert_eq!(printable_color(false, rgb), rgb)), 0);
        assert_eq!(maps(&|| assert_ne!(printable_color(true, rgb), printable_color(true, lab))), 2);
        assert_eq!(maps(&|| assert_ne!(printable_color(true, rgb), printable_color(true, lab))), 0, "kept from the last read");
        printable_color(true, rgb)
    });
    cms::with_active(second, || {
        assert_eq!(maps(&|| assert_ne!(printable_color(true, rgb), shown, "the other profile prints it differently")), 1);
    });
    cms::with_active(first, || assert_eq!(printable_color(true, rgb), shown, "the first settings show it as before"));
}

#[test]
fn printable_display_preserves_alpha() {
    let shown = Srgba { a: 0.375, ..Srgba::rgb(0.0, 0.0, 1.0) };
    assert_eq!(printable_display(true, shown).a, shown.a);
}

/// A gray recent chip clicked in the RGB sliders sets its sRGB and keeps the RGB sliders (#11407).
#[test]
fn a_gray_recent_chip_keeps_the_rgb_sliders() {
    use crate::tests::panel_harness::Panel;

    let mut app = app();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": {"gray": 40}})).unwrap();
    let gray = target_now(&app).color().unwrap();
    assert!(matches!(gray, Color::Gray { .. }), "{gray:?}");
    let receiver = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [receiver]})).unwrap();
    app.run("paint.setFill", json!({"color": "#cc3344", "keepModel": true})).unwrap();
    app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::RgbSliders));

    let mut panel = Panel::new(app, show);
    panel.click("K 40%");
    assert!(matches!(target_now(&panel.app()).color(), Some(Color::Rgb { .. })), "{:?}", target_now(&panel.app()).color());
    assert_eq!(shown_mode(&panel.app()), Some(ColorPanelMode::RgbSliders));
}

#[test]
fn the_mode_follows_the_colours_model() {
    let mut app = app();
    app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
    app.run("paint.setFill", json!({"color": {"c": 0.1, "m": 0.2, "y": 0.3, "k": 0.4}})).unwrap();
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders), "a CMYK colour shows CMYK");
    app.run("paint.setFill", json!({"color": {"gray": 0.5}})).unwrap();
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::GrayscaleSlider));
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    app.ui.color_panel.mode = ColorPanelMode::HsbSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::HsbSliders), "HSB is remembered for RGB colours");
    app.ui.color_panel.mode = ColorPanelMode::CmykSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::RgbSliders), "the stored mode wins only when it holds the colour");
    app.ui.color_panel.mode = ColorPanelMode::HueCube;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::RgbSliders), "a mode off the menu is none picked");
    app.run("select.none", json!({})).unwrap();
    app.ui.color_panel.mode = ColorPanelMode::CmykSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders), "new art shows the mode picked last");
}

#[test]
fn web_safe_sliders_keep_the_color_picked_on_the_spectrum() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for selected in [true, false] {
        for fill in [true, false] {
            let mut picked = Vec::new();
            for mode in ["rgb", "websafe"] {
                let mut app = app();
                if !selected {
                    app.run("select.none", json!({})).unwrap();
                }
                app.run("paint.setFill", json!({"color": "#224466", "keepModel": true})).unwrap();
                app.run("paint.setStroke", json!({"color": "#aa5522", "keepModel": true})).unwrap();
                app.run("paint.toggleActive", json!({"fill": fill})).unwrap();
                app.run("ui.colorPanel", json!({"mode": mode})).unwrap();
                let before = paints_hex(&app);
                let mut panel = Panel::new(app, show);
                let bar = panel.part_rect_role("Color Ramp", Role::GROUP, craft::behavior::PartKey::new("bar")).unwrap();
                let from = bar.lerp_inside(egui::vec2(0.31, 0.57));
                let to = bar.lerp_inside(egui::vec2(0.37, 0.64));
                panel.drag_between(from, to, egui::Modifiers::NONE);
                let after = paints_hex(&panel.app());
                assert_ne!(after, before, "the spectrum drag changes the active paint");
                if fill {
                    assert_eq!(after.1, before.1);
                    picked.push(after.0);
                } else {
                    assert_eq!(after.0, before.0);
                    picked.push(after.1);
                }
                if mode == "websafe" {
                    assert_eq!(shown_mode(&panel.app()), Some(ColorPanelMode::WebColorSliders));
                }
            }
            let [r, g, b] = craft::color_ui::web_safe(working_rgb(&Color::from_hex(&picked[0]).unwrap()));
            let snapped = Color::rgb(r, g, b).to_hex();
            assert_ne!(picked[0], snapped, "the spectrum pick is outside the web-safe grid");
            assert_eq!(picked[0], picked[1], "both slider modes preserve the same spectrum pick");
        }
    }
}

/// #11407: a spectrum pick (sRGB, no model values) on a selected object keeps the CMYK sliders the panel shows: the
/// colour goes in as CMYK, so the sliders stay. In RGB sliders the same pick stays RGB.
#[test]
fn a_spectrum_pick_keeps_the_shown_cmyk_sliders() {
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
    app.ui.color_panel.mode = ColorPanelMode::CmykSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders));
    let spectrum = PickedColor::rgb(Srgba::rgb(0.2, 0.7, 0.3));
    let tgt = target_now(&app);
    let picked = picked_in(&app, shown_mode(&app), &spectrum);
    choose(&mut app, &tgt, picked, Live::Released, false);
    assert!(matches!(crate::panels::current_paints(&app).0.color(), Some(Color::Cmyk { .. })), "the pick goes in as CMYK");
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders), "the sliders stay CMYK");
    // RGB sliders: the pick stays RGB.
    app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    let tgt = target_now(&app);
    let picked = picked_in(&app, shown_mode(&app), &spectrum);
    choose(&mut app, &tgt, picked, Live::Released, false);
    assert!(matches!(crate::panels::current_paints(&app).0.color(), Some(Color::Rgb { .. })), "RGB sliders keep RGB");
    // Web Safe RGB sliders: the pick stays as picked, not snapped to a web-safe colour.
    app.ui.color_panel.mode = ColorPanelMode::WebColorSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::WebColorSliders));
    assert_eq!(picked_in(&app, shown_mode(&app), &spectrum), picked_color(&spectrum), "a Web Safe pick keeps its colour");
    // Grayscale sliders: a coloured pick keeps its colour rather than turning gray.
    app.ui.color_panel.mode = ColorPanelMode::GrayscaleSlider;
    assert_eq!(picked_in(&app, Some(ColorPanelMode::GrayscaleSlider), &spectrum), picked_color(&spectrum), "a Grayscale pick keeps its colour");
}

/// A CMYK document's RGB and HSB sliders still reach colours outside the CMYK gamut; the document
/// keeps their RGB values, only the colour indicators show the nearest printable colour.
#[test]
fn rgb_and_hsb_sliders_keep_out_of_gamut_values_in_a_cmyk_document() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (mode, start, slider, channel) in [("rgb", "#000000", "Red", 0usize), ("hsb", "#ffffff", "Saturation", 0usize)] {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("paint.toggleActive", json!({"fill": true})).unwrap();
        app.run("paint.setFill", json!({"color": start, "keepModel": true})).unwrap();
        app.run("ui.colorPanel", json!({"mode": mode, "rgbPercent": false})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.drag_hold_role(slider, Role::SLIDER, egui::vec2(400.0, 0.0));
        panel.release();
        let color = crate::panels::current_paints(&panel.app()).0.color().expect("a solid fill");
        assert!(matches!(color, Color::Rgb { .. }), "{mode}: the slider keeps the RGB model");
        assert!(gamut(&panel.app()).nearest(srgba(&color)).is_some(), "{mode}: the slider reaches an out-of-gamut colour");
        let raw = fill_rgb(&panel.app());
        assert!(raw[channel] > 0.99, "{mode}: the slider reaches the top of its range: {raw:?}");
        let shown = if mode == "rgb" { ColorPanelMode::RgbSliders } else { ColorPanelMode::HsbSliders };
        assert_eq!(shown_mode(&panel.app()), Some(shown), "{mode}: the sliders stay");
    }
}

/// A CMYK document's colour indicators show the nearest CMYK reproduction of an out-of-gamut RGB
/// fill, in the Color panel and the Tools proxy, while the fill itself stays RGB.
#[test]
fn color_indicators_show_the_nearest_cmyk_color_in_a_cmyk_document() {
    use crate::tests::panel_harness::Panel;

    let painted = || {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("paint.setFill", json!({"color": "#0000ff", "keepModel": true})).unwrap();
        app
    };
    let app = painted();
    let blue = crate::panels::current_paints(&app).0.color().expect("a solid fill");
    let shown = indicator_color(&app, blue);
    assert_ne!(shown, blue, "the indicator shows a different colour from the stored blue");
    let [r, g, b, _] = shown.to_rgba8(1.0);
    let want = egui::Color32::from_rgb(r, g, b);
    assert!(gamut(&app).nearest(srgba(&blue)).is_some(), "the stored blue is outside the CMYK gamut");
    assert!(gamut(&app).nearest(srgba(&shown)).is_none(), "the indicator's colour is inside the CMYK gamut");
    for (name, draw) in [("Color panel", show as fn(&mut VectorcraftApp, &mut Ui)), ("Tools proxy", crate::panels::proxy)] {
        let mut panel = Panel::new(painted(), draw);
        let (shapes, _) = panel.paint_at(1.0);
        let filled = shapes.iter().any(|shape| match shape {
            egui::Shape::Rect(rect) => rect.fill == want,
            _ => false,
        });
        assert!(filled, "{name} paints the fill well in the nearest CMYK colour");
        assert_eq!(crate::panels::current_paints(&panel.app()).0.color(), Some(blue), "{name}: the fill keeps its RGB value");
    }
}

/// A gradient between two spot inks shows them printed over each other in the indicators and on
/// the Gradient panel's ramp, which follows the stops being edited; the stored gradient is as it was.
#[test]
fn gradients_between_spot_inks_show_their_overprint() {
    use crate::panels::gradient::{app_stops, editor_stops, ramp_sampler};
    use vectorcraft_color::{Gradient, GradientKind, GradientStop, Swatch};
    let mut app = app();
    let colors = [("Warm", Color::rgb(1.0, 0.3, 0.0)), ("Ink", Color::BLACK)];
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    for (name, color) in colors {
        doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let stops = colors.into_iter().zip([0.0, 1.0]).map(|((name, c), at)| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, c) });
    let gradient = Gradient::new(GradientKind::Linear, stops.collect());
    let stored = Paint::Gradient(Box::new(GradientPaint::new(gradient.clone())));
    let near = |c: Color, want: [f32; 3]| c.to_rgb().into_iter().zip(want).all(|(a, b)| (a - b).abs() < 0.005);

    let Paint::Gradient(shown) = indicator_paint(&app, &stored) else { panic!("a gradient indicator") };
    assert!(near(shown.gradient.sample(0.5).0, [0.5, 0.325, 0.25]), "{:?}", shown.gradient.sample(0.5));

    let spots = vectorcraft_doc::inks::SpotInks::of(&app.session.active().unwrap().doc, &gradient);
    let mut edited = editor_stops(&gradient.stops);
    // A stop added in the middle takes the color the ramp has there.
    let mut with = edited.clone();
    with.color.insert(1, with.color[0]);
    (with.color[1].tag, with.color[1].location) = (0, 0.5);
    let added = app_stops(&gradient, &gradient.stops, &with, spots.as_ref())[1].color;
    assert!(near(added, [0.5, 0.325, 0.25]), "{added:?}");
    let ramp = ramp_sampler(gradient.clone(), &gradient.stops, gradient.stops.clone(), spots);
    assert!(near(ramp(&edited, 0.5).0, [0.5, 0.325, 0.25]), "{:?}", ramp(&edited, 0.5));
    // The midpoint moved to a quarter: the same mix is there.
    edited.color[0].midpoint = 0.25;
    assert!(near(ramp(&edited, 0.25).0, [0.5, 0.325, 0.25]), "{:?}", ramp(&edited, 0.25));

    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.swatches.iter_mut().filter(|w| w.name == "Ink").for_each(|w| w.spot = false);
    let Paint::Gradient(shown) = indicator_paint(&app, &stored) else { panic!("a gradient indicator") };
    assert_eq!(shown.gradient, gradient, "with a process color the stops mix evenly");
}

/// Beside a mix of two spot inks, a span to a process color shows display colors in an RGB document
/// and inks in a CMYK one, also when every stop is CMYK.
#[test]
fn mixed_gradient_process_span_samples_in_document_color_mode() {
    use crate::panels::gradient::{app_stops, editor_stops, ramp_sampler};
    use vectorcraft_color::gradient::Ramp;
    use vectorcraft_color::{Gradient, GradientKind, GradientStop, Swatch};
    use vectorcraft_doc::{ColorMode, inks::SpotInks};

    let mut app = app();
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let a = Color::cmyk(1.0, 0.2, 0.0, 0.0);
    let b = Color::cmyk(1.0, 0.0, 0.5, 0.0);
    let process = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    for (name, color) in [("A", a), ("B", b)] {
        doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let gradient = Gradient::new(
        GradientKind::Linear,
        vec![
            GradientStop { swatch: Some("A".into()), ..GradientStop::new(0.0, a) },
            GradientStop { swatch: Some("B".into()), ..GradientStop::new(0.5, b) },
            GradientStop::new(1.0, process),
        ],
    );
    let original = editor_stops(&gradient.stops);
    let mut edited = original.clone();
    edited.color.insert(2, edited.color[1]);
    (edited.color[2].tag, edited.color[2].location) = (0, 0.75);
    let ink_mix = b.lerp_keep_model(&process, 0.5);
    let [r, g, b, _] = Ramp::new(&gradient, &Color::to_rgb).at(0.75);
    let display_mix = Color::from_display_rgb([r, g, b]);

    for (mode, want) in [(ColorMode::Rgb, display_mix), (ColorMode::Cmyk, ink_mix)] {
        doc.color_mode = mode;
        let spots = SpotInks::of(doc, &gradient).unwrap();
        assert!(spots.mixed(&gradient).unwrap().mixes_as_inks(), "the shown stops are all CMYK");
        let added = app_stops(&gradient, &gradient.stops, &edited, Some(&spots));
        let matches = |got: Color| {
            assert_eq!(got.model(), want.model());
            match mode {
                ColorMode::Rgb => {
                    let ([r, g, b], [wr, wg, wb]) = (got.to_rgb(), want.to_rgb());
                    assert!((r - wr).abs() < 0.005 && (g - wg).abs() < 0.005 && (b - wb).abs() < 0.005, "{got:?} against {want:?}");
                }
                ColorMode::Cmyk => assert_eq!(got, want),
            }
        };
        matches(added[2].color);
        assert!(added[2].swatch.is_none());
        let ramp = ramp_sampler(gradient.clone(), &gradient.stops, gradient.stops.clone(), Some(spots));
        matches(ramp(&original, 0.75).0);
    }
}

/// In a CMYK document the ramp separates the stored colors of two spot inks, as the canvas does,
/// also for a stop inserted between them; without two spot inks it shows the colors given to show.
#[test]
fn cmyk_spot_ramp_mixes_stored_colors() {
    use crate::panels::gradient::{app_stops, editor_stops, ramp_sampler};
    use vectorcraft_color::{Gradient, GradientKind, GradientStop, Swatch};
    use vectorcraft_doc::ColorMode;
    use vectorcraft_doc::inks::{SpotInks, shown_gradient};

    let mut app = app();
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.color_mode = ColorMode::Cmyk;
    let colors = [("Spot Red", Color::rgb(1.0, 0.0, 0.0)), ("Spot Blue", Color::rgb(0.0, 0.0, 1.0))];
    for (name, color) in colors {
        doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let stops =
        colors.into_iter().zip([0.0, 1.0]).map(|((name, color), at)| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) });
    let gradient = Gradient::new(GradientKind::Linear, stops.collect());
    // Duller colors stand for the printable ones the slider shows, so their inks differ from the stored colors'.
    let mut shown = gradient.clone();
    (shown.stops[0].color, shown.stops[1].color) = (Color::rgb(0.7, 0.3, 0.3), Color::rgb(0.3, 0.3, 0.7));
    let edited = editor_stops(&shown.stops);
    let want = shown_gradient(doc, &gradient).unwrap().sample_keep_model(0.5);
    let spots = SpotInks::of(doc, &gradient);
    let ramp = ramp_sampler(gradient.clone(), &gradient.stops, shown.stops.clone(), spots.clone());
    assert_eq!(ramp(&edited, 0.5), want);

    let mut with = edited.clone();
    with.color.insert(1, with.color[0]);
    (with.color[1].tag, with.color[1].location) = (0, 0.5);
    let added = app_stops(&gradient, &gradient.stops, &with, spots.as_ref())[1].color;
    let shown_added = app_stops(&gradient, &shown.stops, &with, spots.as_ref())[1].color;
    assert_ne!(added, shown_added);
    assert!(ramp(&with, 0.5).0.to_rgb().into_iter().zip(added.to_rgb()).all(|(a, b)| (a - b).abs() < 0.005));

    doc.swatches.iter_mut().filter(|swatch| swatch.name == "Spot Blue").for_each(|swatch| swatch.spot = false);
    let spots = SpotInks::of(doc, &gradient);
    let ramp = ramp_sampler(gradient.clone(), &gradient.stops, shown.stops.clone(), spots);
    assert_eq!(ramp(&edited, 0.5), shown.sample(0.5));
}

/// A CMYK document's gradient indicators show the nearest printable colour for each RGB or Lab
/// stop while the stored gradient keeps its own colours.
#[test]
fn gradient_stops_show_the_nearest_cmyk_color_in_a_cmyk_document() {
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let blue_lab = cms::lab::srgb_to_lab([0.0, 0.0, 1.0]);
    let stops = json!([{"offset": 0.0, "color": {"c": 0, "m": 0, "y": 0, "k": 0}}, {"offset": 1.0, "color": {"c": 1, "m": 1, "y": 0, "k": 0}}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.select_tool("gradient");
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let tgt = target_with(&app, false);
    apply(&mut app, &tgt, Color::rgb8(0, 0, 255), Live::Released, false);
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let tgt = target_with(&app, false);
    apply(&mut app, &tgt, Color::lab(blue_lab.l, blue_lab.a, blue_lab.b), Live::Released, false);
    let stored = crate::panels::current_paints(&app).0;
    let Paint::Gradient(gradient) = &stored else { panic!("a gradient fill") };
    assert!(matches!(gradient.gradient.stops[0].color, Color::Rgb { .. }), "the first stop keeps its RGB model");
    assert!(matches!(gradient.gradient.stops[1].color, Color::Lab { .. }), "the second stop keeps its Lab model");
    for stop in &gradient.gradient.stops {
        assert!(gamut(&app).nearest(srgba(&stop.color)).is_some(), "the stop colour {:?} is outside the CMYK gamut", stop.color);
    }
    let Paint::Gradient(shown) = indicator_paint(&app, &stored) else { panic!("a gradient indicator") };
    assert_eq!(shown.gradient.stops.len(), gradient.gradient.stops.len(), "every stop stays in the indicator");
    for (shown_stop, stored_stop) in shown.gradient.stops.iter().zip(&gradient.gradient.stops) {
        assert_ne!(shown_stop.color, stored_stop.color, "the indicator maps the stop colour");
        assert!(gamut(&app).nearest(srgba(&shown_stop.color)).is_none(), "the mapped stop is inside the CMYK gamut");
    }
    let lab = gradient.gradient.stops[1].color;
    let shown_lab = indicator_color(&app, lab);
    assert_ne!(shown_lab, lab, "a Lab color is mapped too");
    assert!(gamut(&app).nearest(srgba(&shown_lab)).is_none(), "the mapped Lab colour is inside the CMYK gamut");
    assert_eq!(crate::panels::current_paints(&app).0, stored, "the stored gradient is unchanged");
}

/// #1675: the mode picked last is kept with the UI state, which the app saves with its
/// preferences. The old four-key `ui` table still reads, and a saved value that isn't a menu mode
/// reads as none, with the rest of the state still loading.
#[test]
fn the_picked_mode_comes_back_after_a_restart() {
    let read = |v: Value| legacy_panel_state(v.as_object().unwrap());
    let old = read(json!({"color_mode": "websafe", "color_hide_options": true, "color_show_recent_colors": false, "color_rgb_percent": true}));
    assert_eq!(picked_mode(old.mode), Some(ColorPanelMode::WebColorSliders));
    assert!(old.hide_options && !old.recent_colors && old.rgb_percent);
    for (id, mode) in MODE_IDS {
        assert_eq!(picked_mode(read(json!({"color_mode": id})).mode), Some(mode), "{id}");
    }
    for v in [json!("lab"), json!("CMYK"), json!(3), Value::Null] {
        assert_eq!(picked_mode(read(json!({"color_mode": v})).mode), None, "{v}");
    }
    for v in [json!(7), json!("hide"), Value::Null] {
        let s = read(json!({"color_hide_options": v, "color_show_recent_colors": v, "color_rgb_percent": v}));
        assert!(!s.hide_options && s.recent_colors && !s.rgb_percent, "{v}");
    }
    assert_eq!(read(json!({})), ColorPanelState::default());
    // The new section reads leniently too: junk gives the default and never fails.
    let mut app = app();
    app.run("ui.colorPanel", json!({"mode": "cmyk", "options": false})).unwrap();
    let saved = serde_json::to_value(app.ui.color_panel).unwrap();
    assert_eq!(deserialize_panel_state(saved).unwrap(), app.ui.color_panel);
    for v in [json!(7), json!("hide"), json!({"hideOptions": "yes"}), Value::Null] {
        assert_eq!(deserialize_panel_state(v).unwrap(), ColorPanelState::default());
    }
    assert!(deserialize_lenient_bool(json!(true)).unwrap());
    assert!(!deserialize_lenient_bool(json!("yes")).unwrap());
}

/// `ui.colorPanel {popup: true}` reads and sets the pop-ups' Hide Options and Show Recent Colors, and without it the
/// Color panel's. The mode and the RGB units are the same for both.
#[test]
fn ui_color_panel_sets_the_panel_or_the_pop_ups() {
    let mut app = app();
    let read = |app: &mut VectorcraftApp, p: Value| {
        let r = app.run("ui.colorPanel", p).unwrap();
        (r["options"].as_bool().unwrap(), r["recentColors"].as_bool().unwrap())
    };
    assert_eq!(read(&mut app, json!({"popup": true, "options": false, "rgbPercent": true, "mode": "hsb"})), (false, true));
    assert_eq!(read(&mut app, json!({})), (true, true), "the panel keeps its view");
    assert_eq!((picked_mode(app.ui.color_panel.mode), app.ui.color_panel.rgb_percent), (Some(ColorPanelMode::HsbSliders), true));
    assert_eq!(read(&mut app, json!({"popup": false, "recentColors": false})), (true, false));
    assert_eq!(read(&mut app, json!({"popup": true})), (false, true), "the pop-ups keep theirs");
    let before = (app.ui.color_panel, app.ui.color_popup);
    let toggle = CommandRef::from(ColorPanelCommand::ToggleOptions).id;
    for command in ["ui.colorPanel", toggle.as_str()] {
        assert_eq!(app.run(command, json!({"popup": "yes", "options": true})).unwrap_err(), "`popup` must be true or false");
    }
    assert_eq!((app.ui.color_panel, app.ui.color_popup), before, "an error changes nothing");
}

/// Show Recent Colors in a pop-up's menu is checked by the pop-ups' setting, and in the Color panel's by the panel's.
#[test]
fn each_menus_check_follows_its_own_place() {
    let mut app = app();
    app.run("ui.colorPanel", json!({"popup": true, "recentColors": false})).unwrap();
    let mut states = CommandStates::new();
    menu_states(&app, &mut states);
    let mut expected = CommandStates::new();
    for (place, checked) in [(Place::Panel, true), (Place::Popup, false)] {
        let row = place.command(ColorPanelCommand::ShowRecentColors);
        let state = states.get(&row).expect("the menu has the row").clone();
        expected.set(row.clone(), state.clone().checked(checked));
        assert_eq!(states.get(&row), expected.get(&row), "{place:?}");
    }
}

/// The panel's view and the pop-ups' come back after a restart. Preferences saved without the pop-ups' view, or with
/// one that does not read, show the pop-ups' options and Recent Colors whatever the panel's view is.
#[test]
fn the_pop_ups_view_comes_back_after_a_restart() {
    let restart = |saved: &Value| {
        let bytes = serde_json::to_vec(saved).unwrap();
        crate::UiState::read_preferences(&bytes).expect("the preferences read").ui
    };
    let mut app = app();
    app.run("ui.colorPanel", json!({"options": false})).unwrap();
    app.run("ui.colorPanel", json!({"popup": true, "recentColors": false})).unwrap();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let back = restart(&saved);
    assert!(back.color_panel.hide_options && back.color_panel.recent_colors);
    assert_eq!(back.color_popup, PopupView { hide_options: false, recent_colors: false });
    for junk in [json!("hidden"), json!({"hideOptions": 1, "recentColors": "no"}), Value::Null] {
        saved["color_popup"] = junk;
        let back = restart(&saved);
        assert_eq!(back.color_popup, PopupView::default());
        assert!(back.color_panel.hide_options, "the rest of the preferences still load");
    }
    saved.as_object_mut().unwrap().remove("color_popup");
    assert_eq!(restart(&saved).color_popup, PopupView::default());
}

#[test]
fn lab_colours_show_lab_sliders_with_signed_ranges() {
    let lab = Color::lab(50.0, -20.0, 30.0);
    let v = model_values(&lab);
    assert_eq!((v.model, v.values[..3].to_vec()), ("lab", vec![50.0, -20.0, 30.0]));
    assert_eq!(color_of_values(&v), lab);
    let mut wild = v;
    wild.values[..3].copy_from_slice(&[150.0, -300.0, f32::NAN]);
    assert_eq!(color_of_values(&wild), Color::lab(100.0, -128.0, 0.0), "clamped");
    let mut app = app();
    app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
    app.run("paint.setFill", json!({"color": {"l": 50, "a": -20, "b": 30}})).unwrap();
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::LabSliders));
    assert!(picked_mode(ColorPanelMode::LabSliders).is_none(), "not a panel menu mode");
}

#[test]
fn pure_blue_is_out_of_gamut_in_rgb() {
    let app = app();
    let g = gamut(&app);
    let fix = g.nearest(Srgba::rgb(0.0, 0.0, 1.0)).expect("pure blue can't be printed");
    assert!(!Color::rgb(fix.r, fix.g, fix.b).out_of_gamut(), "{fix:?}");
    assert_eq!(g.nearest(Srgba::rgb(0.5, 0.5, 0.5)), None);
}

/// The gamut follows the active colour settings with no key: device CMYK has none to fall outside
/// of, and the generic profile brings it back. Colour settings are process-wide, so it runs alone.
#[test]
fn gamut_follows_a_profile_change() {
    const CHILD: &str = "VECTORCRAFT_TEST_GAMUT_PROFILE_CHANGE";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "panels::color::tests::gamut_follows_a_profile_change", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated gamut test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let app = app();
    let g = gamut(&app);
    let blue = Srgba::rgb(0.0, 0.0, 1.0);
    let fix = g.nearest(blue);
    assert!(fix.is_some(), "pure blue is out of the default CMYK gamut");
    let set = |cmyk: &str| cms::set_active(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap();
    set(cms::DEVICE_CMYK);
    assert_eq!(g.nearest(blue), None, "the same gamut follows the new settings");
    set(cms::GENERIC_CMYK);
    assert_eq!(g.nearest(blue), fix);
}

/// The printable test reads the panel's display colors as display colors: a wide working RGB space gives the same
/// verdict and the same nearest printable color as sRGB. Colour settings are process-wide, so it runs alone.
#[test]
fn gamut_reads_display_colors_in_a_wide_working_space() {
    const CHILD: &str = "VECTORCRAFT_TEST_GAMUT_WIDE_WORKING_SPACE";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "panels::color::tests::gamut_reads_display_colors_in_a_wide_working_space", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated gamut test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let app = app();
    let g = gamut(&app);
    let colors = [Srgba::rgb(0.0, 0.6, 0.3), Srgba::rgb(0.8, 0.3, 0.1), Srgba::rgb(0.2, 0.4, 0.8), Srgba::rgb(0.0, 0.0, 1.0)];
    let in_srgb: Vec<_> = colors.iter().map(|&c| g.nearest(c)).collect();
    for profile in [cms::DISPLAY_P3, cms::PROPHOTO_RGB] {
        cms::set_active(&cms::ColorSettings { rgb: profile.into(), ..Default::default() }).unwrap();
        for (&c, srgb) in colors.iter().zip(&in_srgb) {
            let wide = g.nearest(c);
            assert_eq!(wide.is_some(), srgb.is_some(), "{profile}: {c:?} gives {wide:?}, sRGB {srgb:?}");
            if let (Some(wide), Some(srgb)) = (wide, srgb) {
                let off = [wide.r - srgb.r, wide.g - srgb.g, wide.b - srgb.b].map(f32::abs).into_iter().fold(0.0_f32, f32::max);
                assert!(off < 2.0 / 255.0, "{profile}: {c:?} suggests {wide:?}, sRGB {srgb:?}");
            }
        }
    }
}

/// After Undo of a step that moved the selected gradient stop past its neighbor, a picked color
/// recolors that stop, not the neighbor at the index the step left selected.
#[test]
fn a_color_picked_after_undoing_a_stop_move_recolors_the_moved_stop() {
    let mut app = app();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops, "start": [10, 35], "end": [60, 35]}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    // The 40 % stop moves to 80 %, past the 60 % stop, and stays selected at its new index.
    let moved = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#808080"},
        {"offset": 1, "color": "#000000"},
    ]);
    app.run("paint.editGradient", json!({"stops": moved})).unwrap();
    app.run("gradient.selectStop", json!({"index": 2})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    let tgt = target_now(&app);
    choose(&mut app, &tgt, Color::rgb8(255, 0, 0), Live::Released, false);
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("still a gradient") };
    let hexes: Vec<String> = g.gradient.stops.iter().map(|s| s.color.to_hex()).collect();
    assert_eq!(hexes, ["#ffffff", "#ff0000", "#404040", "#000000"], "the 40 % stop takes the color");
}

/// What the panel reports runs the app's commands: a picked colour recolours the selected gradient
/// stop and becomes the Color Guide's base, and a recolour click recolours the stop in place.
#[test]
fn color_panel_events_run_their_commands() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops, "start": [10, 35], "end": [60, 35]}})).unwrap();
    app.select_tool("gradient");
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let stop_hexes = |app: &VectorcraftApp| {
        let Paint::Gradient(g) = crate::panels::current_paints(app).0 else { panic!("still a gradient") };
        g.gradient.stops.iter().map(|s| s.color.to_hex()).collect::<Vec<String>>()
    };
    // A picked colour (a recent colour's click, a released pick).
    let tgt = target_now(&app);
    choose(&mut app, &tgt, Color::rgb8(255, 0, 0), Live::Released, false);
    assert_eq!(stop_hexes(&app), ["#ffffff", "#ff0000"], "the stop, not the whole gradient");
    assert_eq!(crate::panels::color_guide::base_color(&app).to_hex(), "#ff0000");
    // A recolour click: Invert on the selected stop.
    let tgt = target_now(&app);
    recolor(&mut app, &tgt, true, false).unwrap();
    assert_eq!(stop_hexes(&app), ["#ffffff", "#00ffff"]);
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    // A pick for the inactive proxy leaves the fill alone.
    let fill = paints_hex(&app).0;
    let tgt = target_now(&app);
    choose(&mut app, &tgt, Color::rgb8(0, 255, 0), Live::Released, true);
    assert_eq!(paints_hex(&app), (fill, "#00ff00".into()));
}

#[test]
fn a_global_colour_shows_the_tint_row_and_the_t_row_sets_its_tint() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "spot": true})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 50})).unwrap();
    let tgt = target_now(&app);
    assert!(matches!(shown(&app, &tgt), ColorPanelShown::Tint(_)), "a swatch-linked colour shows Tint");
    let tint = tgt.tint().expect("the tint");
    apply_tint(&mut app, &tgt, tint, 0.4, Live::Released).unwrap();
    let Paint::Solid { swatch, tint, .. } = crate::panels::current_paints(&app).0 else { panic!("still solid") };
    assert_eq!(swatch.as_deref(), Some("Ink"), "the link stays");
    assert!((tint - 0.4).abs() < 1e-3, "{tint}");
}

/// `ui.colorPanel {rgbPercent}` sets the panel's units, and `ui.colorRgbPercent` switches them.
#[test]
fn rgb_percent_switches_the_units_through_the_commands() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({"rgbPercent": true})).unwrap()["rgbPercent"], true);
    assert!(app.ui.color_panel.rgb_percent);
    assert_eq!(paints_hex(&app).0, "#336699", "the color does not change");
    assert_eq!(app.run("ui.colorRgbPercent", json!({})).unwrap(), json!(false));
    assert!(!app.ui.color_panel.rgb_percent);
    // Typed percents reach the colour as working 0 to 255 values: 50 % is 127.5.
    let mut v = model_values(&Color::rgb(0.2, 0.4, 0.6));
    v.values[0] = 50.0 * 255.0 / 100.0;
    let c = color_of_values(&v);
    let Color::Rgb { r, g, b } = c else { panic!("RGB") };
    assert!((r - 0.5).abs() < 1e-6 && (g - 0.4).abs() < 1e-6 && (b - 0.6).abs() < 1e-6, "{r} {g} {b}");
    app.run("paint.setFill", json!({"color": "#803366"})).unwrap();
    assert!((fill_rgb(&app)[0] - 128.0 / 255.0).abs() < 1e-6);
}

/// `ui.colorPanel {mode}` picks a mode as the panel menu does: HSB shows an RGB fill as H, S and
/// B, and CMYK shows it as inks without editing it.
#[test]
fn ui_color_panel_picks_a_mode_as_the_menu_does() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let r = app.run("ui.colorPanel", json!({"mode": "hsb"})).unwrap();
    assert_eq!(r, json!({"mode": "hsb", "options": true, "recentColors": true, "rgbPercent": false, "shown": "hsb"}));
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::HsbSliders));
    assert_eq!(app.ui.color_panel.mode, ColorPanelMode::HsbSliders);
    assert_eq!(paints_hex(&app).0, "#336699", "HSB keeps the RGB color");
    let (paints, undo) = (crate::panels::current_paints(&app), undo_len(&app));
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    assert_eq!((crate::panels::current_paints(&app), undo_len(&app)), (paints, undo), "CMYK only shows the color");
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "cmyk", "the mode stays for this color");
    // `{}` reads the settings: CMYK stays picked, and another RGB fill shows in its own model.
    app.run("paint.setFill", json!({"color": "#996633"})).unwrap();
    assert_eq!(
        app.run("ui.colorPanel", json!({})).unwrap(),
        json!({"mode": "cmyk", "options": true, "recentColors": true, "rgbPercent": false, "shown": "rgb"})
    );
    // A tint of a global swatch shows Tint mode.
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "spot": true})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 50})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "tint");
}

/// A mode the panel menu doesn't list, Lab included, and an options value that isn't true or
/// false answer an error, and the command then changes nothing.
#[test]
fn ui_color_panel_answers_an_error_for_a_mode_off_the_menu() {
    let mut app = app();
    for m in [json!("lab"), json!("oklch"), json!("hsl"), json!("future"), json!("RGB"), json!(3)] {
        let e = app.run("ui.colorPanel", json!({"mode": m})).unwrap_err();
        assert_eq!(e, "`mode` must be grayscale, rgb, hsb, cmyk or websafe", "{m}");
    }
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk", "options": "no"})).unwrap_err(), "`options` must be true or false");
    assert_eq!((picked_mode(app.ui.color_panel.mode), app.ui.color_panel.hide_options), (None, false));
}

/// `ui.colorPanel` answers every junk parameter, with and without a document, without a panic.
#[test]
fn ui_color_panel_answers_junk_params_without_a_panic() {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == "ui.colorPanel").expect("registered").3;
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    for p in vectorcraft_testkit::strategies::junk_params(doc, "/nonexistent").into_iter().chain(vectorcraft_testkit::strategies::junk_values()) {
        let _ = app.run("ui.colorPanel", p);
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["mode"], "cmyk");
}

/// A stop of a symbol instance's part takes no color edit, and a mode still shows its color.
#[test]
fn ui_color_panel_shows_a_mode_for_a_symbol_part_that_takes_no_edit() {
    let mut app = app();
    app.run("paint.editGradient", json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]})).unwrap();
    app.run("shape.rectangle", json!({"x": 90, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let instance = app.run("symbol.new", json!({"name": "Sample", "type": "dynamic"})).unwrap()["id"].clone();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    assert!(matches!(target_now(&app), Target::Stop { .. }));
    app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
    let before = crate::panels::current_paints(&app);
    let undo = undo_len(&app);
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "grayscale"})).unwrap()["shown"], "grayscale");
    assert_eq!(crate::panels::current_paints(&app), before);
    assert_eq!(undo_len(&app), undo);
}

/// The values the panel's rows show for the current target.
fn values_now(app: &VectorcraftApp) -> ModelValues {
    let tgt = target_now(app);
    shown_values(app, &shown(app, &tgt), &tgt.color().expect("a color"))
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// `c` in `model`, as the document's color settings convert it.
fn converted(app: &VectorcraftApp, c: &Color, model: cms::Model) -> Color {
    let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&app.session.active().unwrap().doc);
    profiles.convert(c, model, profiles.settings().intent)
}

/// Switching the sliders between RGB and CMYK edits nothing, however often: each mode shows the same values every time,
/// and the CMYK ones are what the document's color settings give.
#[test]
fn switching_modes_there_and_back_keeps_the_color_and_its_values() {
    for (color, own, other) in [("#0000ff", "rgb", "cmyk"), ("#336699", "rgb", "grayscale"), ("#336699", "rgb", "websafe")] {
        let mut app = app();
        app.run("paint.setFill", json!({"color": color, "keepModel": true})).unwrap();
        app.run("ui.colorPanel", json!({"mode": own})).unwrap();
        let stored = target_now(&app).color().unwrap();
        let (paints, undo, first) = (crate::panels::current_paints(&app), undo_len(&app), values_now(&app));
        assert_eq!(first, model_values(&stored), "{color}");
        let mut seen = None;
        for _ in 0..3 {
            assert_eq!(app.run("ui.colorPanel", json!({"mode": other})).unwrap()["shown"], other);
            let there = values_now(&app);
            assert_eq!(*seen.get_or_insert(there), there, "{color} in {other} shows the same values each time");
            assert_eq!(app.run("ui.colorPanel", json!({"mode": own})).unwrap()["shown"], own);
            assert_eq!(values_now(&app), first, "{color} is back in {own}");
        }
        assert_eq!((crate::panels::current_paints(&app), undo_len(&app)), (paints, undo), "{color} in {other} edits nothing");
        let there = match other {
            "cmyk" => model_values(&converted(&app, &stored, cms::Model::Cmyk)),
            "grayscale" => model_values(&converted(&app, &stored, cms::Model::Gray)),
            _ => first,
        };
        assert_eq!(seen, Some(there), "{color} in {other}");
    }
}

/// A CMYK color goes to the RGB sliders and back with its own inks, which a conversion would not give back.
#[test]
fn a_cmyk_color_keeps_its_inks_through_the_rgb_sliders() {
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 10, "m": 90, "y": 70, "k": 40}})).unwrap();
    let ink = target_now(&app).color().unwrap();
    let undo = undo_len(&app);
    let rgb = converted(&app, &ink, cms::Model::Rgb);
    assert_ne!(converted(&app, &rgb, cms::Model::Cmyk), ink, "the round trip through RGB changes the inks");
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "rgb"})).unwrap()["shown"], "rgb");
    assert_eq!(values_now(&app), model_values(&rgb));
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    assert_eq!(values_now(&app), model_values(&ink));
    assert_eq!((target_now(&app).color(), undo_len(&app)), (Some(ink), undo));
}

/// A slider moved after a mode pick sets the color from the values the sliders show, as one undo step, and undoing it
/// shows the same sliders again.
#[test]
fn a_slider_edit_after_a_mode_pick_starts_from_the_shown_inks() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    let stored = target_now(&app).color().unwrap();
    app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap();
    let (inks, undo) = (values_now(&app), undo_len(&app));
    let mut panel = Panel::new(app, show);
    let black = panel.part_rect_role("Black", Role::SLIDER, craft::behavior::PartKey::new("groove")).unwrap();
    panel.drag_between(black.lerp_inside(egui::vec2(0.1, 0.5)), black.lerp_inside(egui::vec2(0.7, 0.5)), egui::Modifiers::NONE);
    let mut app = panel.app();
    let edited = target_now(&app).color().unwrap();
    assert!(matches!(edited, Color::Cmyk { .. }), "{edited:?}");
    let now = model_values(&edited);
    for i in 0..3 {
        assert!((now.values[i] - inks.values[i]).abs() < 0.01, "ink {i} keeps its shown value: {:?} from {:?}", now.values, inks.values);
    }
    assert!((now.values[3] - inks.values[3]).abs() > 1.0, "black changes");
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(target_now(&app).color(), Some(stored));
    assert_eq!((shown_mode(&app), values_now(&app)), (Some(ColorPanelMode::CmykSliders), inks));
}

/// Invert and Complement keep the picked mode, on a fill and on a gradient stop, and change the color in its own model.
#[test]
fn invert_and_complement_keep_the_picked_mode() {
    let stops = json!([{"offset": 0, "color": "#336699"}, {"offset": 1, "color": "#ffffff"}]);
    for (paint, stop) in [(json!({"color": "#336699", "keepModel": true}), false), (json!({"gradient": {"stops": stops}}), true)] {
        for invert in [true, false] {
            let mut app = app();
            app.run("paint.setFill", paint.clone()).unwrap();
            if stop {
                app.run("gradient.selectStop", json!({"index": 0})).unwrap();
            }
            app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap();
            let tgt = target_now(&app);
            assert_eq!(matches!(tgt, Target::Stop { .. }), stop);
            let before = tgt.color().unwrap();
            recolor(&mut app, &tgt, invert, false).unwrap();
            let after = target_now(&app).color().unwrap();
            assert_ne!(after, before, "stop {stop}, invert {invert}");
            assert!(matches!(after, Color::Rgb { .. }), "{after:?}");
            assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders), "stop {stop}, invert {invert}");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(target_now(&app).color(), Some(before));
            assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders), "undone: stop {stop}, invert {invert}");
        }
    }
}

/// A slider in the Web Color mode gives a web-safe color, also from a color that was not one and when it passes a
/// recent color.
#[test]
fn a_web_color_slider_gives_a_web_safe_color() {
    let mut app = app();
    for color in ["#666598", "#996598", "#cc6598", "#326598"] {
        app.run("paint.setFill", json!({"color": color})).unwrap();
    }
    app.run("ui.colorPanel", json!({"mode": "websafe"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    let red = panel.part_rect_role("Red", craft::ui::contract::Role::SLIDER, craft::behavior::PartKey::new("groove")).unwrap();
    panel.drag_between(red.lerp_inside(egui::vec2(0.2, 0.5)), red.lerp_inside(egui::vec2(0.6, 0.5)), egui::Modifiers::NONE);
    let hex = target_now(&panel.app()).color().unwrap().to_hex();
    assert!(hex.ends_with("6699"), "green and blue snap too: {hex}");
    assert!(["#666699", "#996699", "#cc6699"].contains(&hex.as_str()), "red moved to a web level: {hex}");
}

/// A Recent Colors chip clicked in the Web Color mode sets its own color, which is not made web-safe.
#[test]
fn a_recent_chip_keeps_its_color_in_the_web_color_mode() {
    let mut app = app();
    for color in [json!({"c": 25, "m": 75, "y": 50, "k": 12.5}), json!("#326598"), json!("#cc3344")] {
        app.run("paint.setFill", json!({"color": color, "keepModel": true})).unwrap();
    }
    app.run("ui.colorPanel", json!({"mode": "websafe"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.click("#326598");
    assert_eq!(target_now(&panel.app()).color().unwrap().to_hex(), "#326598");
    panel.app().run("ui.colorPanel", json!({"mode": "websafe"})).unwrap();
    panel.frame();
    panel.click("C 25% M 75% Y 50% K 13%");
    assert_eq!(target_now(&panel.app()).color(), Some(Color::cmyk(0.25, 0.75, 0.5, 0.125)));
}

/// A Shift-click on the spectrum moves on from the mode the panel shows, also to the mode picked last.
#[test]
fn a_shift_click_on_the_spectrum_picks_the_mode_after_the_shown_one() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": {"c": 10, "m": 90, "y": 70, "k": 40}, "keepModel": true})).unwrap();
    app.ui.color_panel.mode = ColorPanelMode::WebColorSliders;
    assert_eq!(shown_mode(&app), Some(ColorPanelMode::CmykSliders), "the color shows in its own model");
    let (paints, undo) = (crate::panels::current_paints(&app), undo_len(&app));
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    let bar = panel.part_rect_role("Color Ramp", craft::ui::contract::Role::GROUP, craft::behavior::PartKey::new("bar")).unwrap();
    for next in [ColorPanelMode::WebColorSliders, ColorPanelMode::GrayscaleSlider] {
        panel.click_at_with(bar.lerp_inside(egui::vec2(0.4, 0.5)), egui::Modifiers::SHIFT);
        panel.frame();
        assert_eq!(shown_mode(&panel.app()), Some(next));
        assert_eq!(panel.app().ui.color_panel.mode, next);
    }
    let app = panel.app();
    assert_eq!((crate::panels::current_paints(&app), undo_len(&app)), (paints, undo), "and edits nothing");
}

/// The picked mode lasts while the selection stays, also when what is selected is selected again, and ends once a
/// command leaves another selection, also when no window pass runs before the objects are selected again. A batch that
/// ends with the selection it began with keeps it.
#[test]
fn a_picked_mode_ends_when_the_selection_was_left_and_made_again() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    let object = app.session.active().unwrap().selection.objects[0];
    let select = json!({"ids": [object.0]});
    let pick = |app: &mut VectorcraftApp| assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");

    pick(&mut app);
    app.run("select.set", select.clone()).unwrap();
    app.run("paint.setFill", json!({"color": "#cc3344", "keepModel": true})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "cmyk", "the selection stayed");
    let steps = json!({"commands": [{"command": "select.none"}, {"command": "select.set", "params": select}]});
    app.run("command.batch", steps).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "cmyk", "a batch that ends with the same selection");

    app.run("select.none", json!({})).unwrap();
    app.run("select.set", select).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [object]);
    assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "rgb", "two commands");
}

/// Another object of the same dynamic symbol instance is another selection, although the instance stays selected.
#[test]
fn a_picked_mode_ends_at_another_object_of_a_symbol_instance() {
    let mut app = app();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let instance = app.run("symbol.new", json!({"name": "Pair", "ids": [a, b], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    for path in [1, 0] {
        app.run("symbol.instance.selectPart", json!({"id": instance, "path": [path]})).unwrap();
        assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "rgb", "object {path}");
    }
}

/// The type path of a type object is another selection than the type itself, although the object is the same.
#[test]
fn a_picked_mode_ends_when_the_type_path_is_selected_instead_of_the_type() {
    let mut app = app();
    let text = json!({"x": 10, "y": 80, "area": {"width": 80, "height": 60}, "text": "Hi"});
    let object = json!({"ids": [app.run("text.create", text).unwrap()["id"]]});
    for select in ["select.typePath", "select.set"] {
        app.run(select, object.clone()).unwrap();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    }
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    for select in ["select.typePath", "select.set"] {
        app.run(select, object.clone()).unwrap();
        assert_eq!(crate::panels::current_paints(&app).0.color().map(|c| c.to_hex()).as_deref(), Some("#336699"), "{select}");
        assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], "rgb", "{select}");
    }
}

/// The picked mode goes with the color: another stop of the gradient that has it shows the same sliders, and one with
/// another color shows its own model.
#[test]
fn a_picked_mode_shows_on_every_stop_of_that_color() {
    let mut app = app();
    let stops = json!([{"offset": 0, "color": "#336699"}, {"offset": 0.5, "color": "#336699"}, {"offset": 1, "color": "#ffffff"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap();
    for (index, mode) in [(1, ColorPanelMode::CmykSliders), (2, ColorPanelMode::RgbSliders), (0, ColorPanelMode::CmykSliders)] {
        app.run("gradient.selectStop", json!({"index": index})).unwrap();
        assert!(matches!(target_now(&app), Target::Stop { .. }));
        assert_eq!(shown_mode(&app), Some(mode), "stop {index}");
    }
}

/// A tint of a global swatch shows its values in the picked mode and keeps its link. The Tint row comes back when the
/// object is selected again, and an edit in the sliders makes it a process color.
#[test]
fn a_mode_pick_keeps_a_tints_swatch_link_until_an_edit() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "global": true})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 50})).unwrap();
    let object = app.session.active().unwrap().selection.objects[0].0;
    let (paints, undo) = (crate::panels::current_paints(&app), undo_len(&app));
    assert!(matches!(shown(&app, &target_now(&app)), ColorPanelShown::Tint(_)));
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "rgb"})).unwrap()["shown"], "rgb");
    assert_eq!((crate::panels::current_paints(&app), undo_len(&app)), (paints, undo), "the link and the tint stay");

    app.run("select.none", json!({})).unwrap();
    app.run("select.set", json!({"ids": [object]})).unwrap();
    assert!(matches!(shown(&app, &target_now(&app)), ColorPanelShown::Tint(_)), "selected again, it is a tint");

    app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap();
    let tgt = target_now(&app);
    let mut values = values_now(&app);
    values.values[3] = 25.0;
    apply(&mut app, &tgt, color_of_values(&values), Live::Released, false);
    let Paint::Solid { color, swatch, .. } = crate::panels::current_paints(&app).0 else { panic!("a solid fill") };
    assert_eq!(swatch, None, "an edit makes it a process color");
    assert_eq!(model_values(&color).values[3], 25.0);
}

/// With Show CMYK and Gray Percents as Whole Numbers on, the CMYK sliders show a converted color in whole percents and
/// the color stays as it is.
#[test]
fn whole_ink_percents_round_the_shown_inks_only() {
    let mut app = app();
    app.run("prefs.set", json!({"key": "wholeInkPercents", "value": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    let stored = target_now(&app).color().unwrap();
    let exact = model_values(&converted(&app, &stored, cms::Model::Cmyk));
    assert!(exact.values[..4].iter().any(|v| (v - v.round()).abs() > 0.05), "the inks are not whole: {:?}", exact.values);
    app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap();
    for (shown, exact) in values_now(&app).values[..4].iter().zip(exact.values) {
        assert!((shown - exact.round()).abs() < 1e-3, "{shown} for {exact}");
    }
    assert_eq!(target_now(&app).color(), Some(stored));
}

#[test]
fn dragging_a_stop_without_a_document_reports_the_preview_setup_error() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let setup = app.begin_interaction("Gradient").unwrap_err();
    let drag = crate::panels::gradient::edit_stop(&mut app, 0, json!({"opacity": 0.25}), false, None, Live::Dragging);
    assert_eq!(drag, Err(setup));
    let release = crate::panels::gradient::edit_stop(&mut app, 0, json!({"opacity": 0.25}), false, None, Live::Released);
    assert!(release.unwrap_err().contains("paint.editGradient"));
}

#[test]
fn a_mixed_selection_has_no_colour_to_edit() {
    let mut app = app();
    let ctx = crate::testing::ui_context();
    let b = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.all", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [b]})).unwrap();
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (true, false));
    ctx.run_ui(Default::default(), |ui| assert_eq!(target(&app, ui).color(), None)).textures_delta.clear();
    // The Eyedropper armed for a stop of the Live Paint Bucket's gradient shows the bucket's color.
    app.select_tool("eyedropper");
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (true, false));
    app.session.set_tool_option("stop", &json!("livePaintBucket"));
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (false, false), "arming the pick recomputes it");
    app.session.set_tool_option("stop", &serde_json::Value::Null);
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (false, false), "a new revision recomputes it");
}

/// With gradient mesh points picked, the panel edits and shows their color (a solid fill
/// recolors just them), not the mesh object's fill, so the sliders keep the value they set,
/// through a drag too; "?" when the picked points differ, which picking alone (no new revision)
/// updates. The Control bar's opacity is the picked point's.
#[test]
fn picked_mesh_points_are_the_color_the_panel_shows_and_edits() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = app();
    let ctx = crate::testing::ui_context();
    let id = app.session.active().unwrap().selection.objects[0];
    app.run("paint.setFill", json!({"color": "#ff8500"})).unwrap();
    app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
    app.run("object.mesh.setPointColor", json!({"id": id.0, "index": 0, "color": "#0000ff", "opacity": 0.5})).unwrap();
    let v = ViewInfo::default();
    app.session.select_tool("mesh", v).unwrap();
    let click = |app: &mut VectorcraftApp, x: f64, y: f64, shift: bool| {
        for k in [PointerKind::Down, PointerKind::Up] {
            let mut ev = PointerEvent::new(k, x, y);
            ev.mods.shift = shift;
            app.session.pointer(&ev, v).unwrap();
        }
    };
    let picked = |app: &VectorcraftApp| app.session.fill_mesh_points().into_iter().flat_map(|(_, v)| v).collect::<Vec<_>>();
    // The top-left corner point (index 0).
    click(&mut app, 10.0, 10.0, false);
    assert_eq!(picked(&app), vec![0], "the click picks the top-left point");
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (false, false));
    let tgt = target_with(&app, false);
    assert_eq!(tgt.color().map(|c| c.to_hex()), Some("#0000ff".into()), "the picked point's color, not the object's fill");
    assert_eq!(crate::panels::current_transparency(&app).map(|t| t.0), Some(0.5), "the picked point's opacity");
    // A slider drag: each step shows the color it set, and the release keeps it.
    for c in [Color::rgb8(250, 0, 120), Color::rgb8(240, 10, 140)] {
        let tgt = target_with(&app, false);
        apply(&mut app, &tgt, c, Live::Dragging, false);
        assert_eq!(target_with(&app, false).color(), Some(c), "the drag shows the color it set");
    }
    let orange = Color::rgb8(255, 128, 0);
    let tgt = target_with(&app, false);
    apply(&mut app, &tgt, orange, Live::Released, false);
    assert_eq!(target_with(&app, false).color(), Some(orange), "the panel keeps the color it set");
    let NodeKind::Mesh(m) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("still a gradient mesh") };
    assert_eq!(m.points[0].color, orange);
    let middle = m.idx(0, 1);
    assert_ne!(m.points[middle].color, orange, "only the picked point");
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (false, false));
    // Shift-click the top middle point (still the object's color): the two differ.
    click(&mut app, 35.0, 10.0, true);
    assert_eq!(picked(&app), vec![0, middle], "the Shift-click adds the top middle point");
    assert_eq!(crate::panels::mixed_paints(&app, &ctx), (true, false), "picking recomputes it");
}

/// The panel's Fill and Stroke wells show a gradient and None as the Tools panel's proxy does,
/// not as black.
#[test]
fn the_wells_show_a_gradient_and_none_as_the_tools_proxy_does() {
    use crate::tests::panel_harness::Panel;
    let painted = || {
        let mut app = app();
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        app
    };
    let color = Panel::new(painted(), show);
    let tools = Panel::new(painted(), crate::panels::proxy);
    // The wells are unnamed parts of the pair, so they are found by the value each one reads as.
    let wells = tools.values();
    assert_eq!(wells.len(), 2, "the Tools proxy's two wells read as {wells:?}");
    assert_ne!(wells[0], wells[1], "a gradient and None read differently");
    for well in &wells {
        assert!(color.shows_value(well), "the Color panel shows a well that reads as {well:?}");
    }
}

/// The panel's Stroke well shows a solid stroke as a ring, as the Tools panel's proxy does: a band
/// of the stroke's color round an open middle, not a square filled with it.
#[test]
fn the_stroke_well_is_a_ring_as_in_the_tools_proxy() {
    use crate::tests::panel_harness::Panel;
    let stroke = egui::Color32::from_rgb(0xcc, 0x33, 0x11);
    let painted = || {
        let mut app = app();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        app.run("paint.setStroke", json!({"color": "#cc3311"})).unwrap();
        // A recent colour chip would paint the stroke's colour as a filled square too.
        app.session.recent_colors.clear();
        app
    };
    // How `draw` paints the stroke's color: as a band (a wide outline) and as a filled rectangle.
    let looks = |draw: fn(&mut VectorcraftApp, &mut Ui)| {
        let mut panel = Panel::new(painted(), draw);
        let (shapes, _) = panel.paint_at(1.0);
        let rects: Vec<_> = shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = s { Some(r.clone()) } else { None }).collect();
        let band = rects.iter().any(|r| r.stroke.color == stroke && r.stroke.width > 1.0);
        let filled = rects.iter().any(|r| r.fill == stroke);
        (band, filled)
    };
    assert_eq!(looks(crate::panels::proxy), (true, false), "the Tools proxy paints the stroke as a ring");
    assert_eq!(looks(show), (true, false), "the Color panel paints the stroke as a ring, not a filled square");
}

/// Two selected objects whose fills and strokes both differ: the Fill and the Stroke each show "?", and the Stroke keeps
/// its ring, so the two are told apart (#14303). When only the strokes differ, only the Stroke shows "?".
#[test]
fn mixed_wells_show_a_question_mark_and_the_stroke_keeps_its_ring() {
    use crate::tests::panel_harness::{Panel, assert_mixed_fill_and_ring, assert_only_the_stroke_mixed};
    let selected = |second_fill: &str| {
        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0].0;
        let second = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        for (id, fill, stroke) in [(first, "#336699", "#cc3311"), (second, second_fill, "#118833")] {
            app.run("paint.setFill", json!({"ids": [id], "color": fill})).unwrap();
            app.run("paint.setStroke", json!({"ids": [id], "color": stroke})).unwrap();
        }
        app.run("select.set", json!({"ids": [first, second]})).unwrap();
        app
    };
    let check = |view: &str, draw: fn(&mut VectorcraftApp, &mut Ui)| {
        let (both, _) = Panel::new(selected("#ffcc00"), draw).paint_at(1.0);
        assert_mixed_fill_and_ring(&both, view);
        let (strokes, _) = Panel::new(selected("#336699"), draw).paint_at(1.0);
        assert_only_the_stroke_mixed(&strokes, &both, view);
    };
    check("the Tools proxy", crate::panels::proxy);
    check("the Color panel", show);
    check("the Control bar's chips", |app, ui| {
        crate::panels::paint_chip(app, ui, false);
        crate::panels::paint_chip(app, ui, true);
    });
}

/// With the Color or the Gradient panel open as a pop-out, each frame at rest runs one pass of the window: no frame
/// runs a second pass that egui discards.
#[test]
fn an_open_color_or_gradient_pop_out_runs_one_pass_a_frame() {
    for panel in ["color", "gradient"] {
        let mut app = app();
        app.run("window.panel", json!({"panel": panel})).unwrap();
        let ctx = crate::testing::ui_context();
        let mut time = 0.0;
        let mut passes = |app: &mut VectorcraftApp| {
            time += 1.0 / 60.0;
            let raw = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
                focused: true,
                ..Default::default()
            };
            let before = ctx.cumulative_pass_nr();
            let _ = crate::testing::app_frame(app, &ctx, raw);
            ctx.cumulative_pass_nr() - before
        };
        for _ in 0..4 {
            passes(&mut app);
        }
        assert_eq!(app.ui.open_panel.as_deref(), Some(panel), "the {panel} pop-out is open");
        let counted: Vec<u64> = (0..10).map(|_| passes(&mut app)).collect();
        assert_eq!(counted, vec![1; 10], "the {panel} pop-out: one pass in each of 10 frames at rest");
    }
}

#[test]
fn the_color_panel_edits_the_selected_stroke_well_without_changing_fill() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("paint.setFill", json!({"color": "#224466"})).unwrap();
    app.run("paint.setStroke", json!({"color": "#aa5522"})).unwrap();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    let mut panel = Panel::new(app, show);
    let (fill, stroke) = paints_hex(&panel.app());
    let fill_well = panel.rect_role_with_value(Role::RADIO_BUTTON, &fill);
    let stroke_well = panel.rect_role_with_value(Role::RADIO_BUTTON, &stroke);
    let stroke_hit = egui::pos2(stroke_well.center().x, (fill_well.bottom() + stroke_well.bottom()) / 2.0);
    assert!(stroke_well.contains(stroke_hit) && !fill_well.contains(stroke_hit), "click the exposed part of Stroke");
    panel.click_at(stroke_hit);
    assert!(!panel.app().session.fill_active, "the Color panel made Stroke active");
    panel.click("Black");
    assert_eq!(paints_hex(&panel.app()), (fill.clone(), "#000000".into()));
    assert_ne!(stroke, "#000000");

    panel.click_with("White", egui::Modifiers::ALT);
    assert_eq!(paints_hex(&panel.app()), ("#ffffff".into(), "#000000".into()));
    assert!(!panel.app().session.fill_active, "Alt edits Fill without activating it");

    panel.click("None");
    assert_eq!(paints_hex(&panel.app()), ("#ffffff".into(), String::new()));

    let fill_hit = egui::pos2(fill_well.center().x, (fill_well.top() + stroke_well.top()) / 2.0);
    assert!(fill_well.contains(fill_hit) && !stroke_well.contains(fill_hit), "click the exposed part of Fill");
    panel.click_at(fill_hit);
    assert!(panel.app().session.fill_active);
    panel.click("Black");
    assert_eq!(paints_hex(&panel.app()), ("#000000".into(), String::new()));
}

/// A double click in the units cell right of the R field switches the RGB rows between 0 to 255 and percent, as
/// `ui.colorRgbPercent` does, without changing the paint or recording an undo step. A single click switches nothing.
#[test]
fn a_double_click_right_of_r_switches_the_rgb_units() {
    use crate::tests::panel_harness::Panel;
    use craft::theme::Tokens;
    use craft::ui::contract::Role;
    use craft::ui::runtime::env::Env;

    let mut tokens = None;
    crate::testing::ui_context().run_ui(Default::default(), |ui| tokens = Some(Tokens::clone(Env::of(ui).tokens.tokens()))).textures_delta.clear();
    let tokens = tokens.expect("the pass ran");

    let mut app = app();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    app.run("ui.colorPanel", json!({"mode": "rgb", "rgbPercent": false})).unwrap();
    let paints = paints_hex(&app);
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, show);
    let range_end = |panel: &Panel| *panel.numeric_role("Red", Role::SPIN_BUTTON).expect("the R field's value and range").range.end();
    assert!(range_end(&panel) > 100.0, "R counts 0 to 255 to begin with");

    // The units cell follows the R field after the row's tight gap and is a small glyph wide.
    let field = panel.rect_role("Red", Role::SPIN_BUTTON);
    let cell = egui::pos2(field.right() + tokens.space.gap.tight + tokens.size.icon.glyph_sm / 2.0, field.center().y);

    panel.click_at(cell);
    panel.advance(1.0);
    panel.frame();
    assert!(!panel.app().ui.color_panel.rgb_percent, "a single click switches nothing");

    panel.double_click_at(cell);
    assert!(panel.app().ui.color_panel.rgb_percent, "a double click right of R switches the rows to percent");
    panel.frame();
    assert!(range_end(&panel) <= 100.0, "R counts percent after the switch");
    assert_eq!(paints_hex(&panel.app()), paints, "the switch leaves the paints as they were");
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "the switch records no undo step");

    panel.advance(1.0);
    panel.double_click_at(cell);
    assert!(!panel.app().ui.color_panel.rgb_percent, "a second double click switches back to 0 to 255");
}

/// Every RGB units button exposes its current units and switches them through keyboard and accessibility actions.
#[test]
fn rgb_units_buttons_switch_from_the_keyboard_and_accessibility() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let mut app = app();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    app.run("ui.colorPanel", json!({"mode": "rgb", "rgbPercent": false})).unwrap();
    let paints = paints_hex(&app);
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, show);
    for (channel, units) in [("Red", "Red units"), ("Green", "Green units"), ("Blue", "Blue units")] {
        assert_eq!(panel.value_role(units, Role::BUTTON).as_deref(), Some("0 to 255"));
        panel.access_role(channel, Role::SPIN_BUTTON, AccessActionKind::Focus);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert!(panel.focused_role(units, Role::BUTTON), "Tab from {channel} reaches its units button");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(panel.app().ui.color_panel.rgb_percent, "Enter switches to percent");
        for name in ["Red units", "Green units", "Blue units"] {
            assert_eq!(panel.value_role(name, Role::BUTTON).as_deref(), Some("Percent"));
        }
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        assert!(!panel.app().ui.color_panel.rgb_percent, "Space switches back");
        panel.access_role(units, Role::BUTTON, AccessActionKind::Click);
        assert!(panel.app().ui.color_panel.rgb_percent, "accessibility activation switches to percent");
        panel.access_role(units, Role::BUTTON, AccessActionKind::Click);
        assert!(!panel.app().ui.color_panel.rgb_percent, "accessibility activation switches back");
    }
    assert_eq!(paints_hex(&panel.app()), paints, "units activation leaves the paints unchanged");
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "units activation adds no undo step");
}

/// A mixed selection has no editable color, so its units buttons reject pointer and accessibility activation.
#[test]
fn disabled_rgb_units_buttons_reject_activation() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let mut app = app();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    let second = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.all", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [second]})).unwrap();
    app.run("ui.colorPanel", json!({"mode": "rgb", "rgbPercent": false})).unwrap();
    let mut panel = Panel::new(app, show);
    for name in ["Red units", "Green units", "Blue units"] {
        assert!(!panel.enabled_role(name, Role::BUTTON), "{name} is disabled for mixed paints");
        let cell = panel.rect_role(name, Role::BUTTON).center();
        panel.advance(1.0);
        panel.double_click_at(cell);
        assert!(!panel.app().ui.color_panel.rgb_percent, "disabled pointer activation changes nothing");
        panel.access_role(name, Role::BUTTON, AccessActionKind::Click);
        assert!(!panel.app().ui.color_panel.rgb_percent, "disabled accessibility activation changes nothing");
    }
}

/// A Color drag of the stop a preview shows moved past its neighbor keeps recoloring that stop on every update,
/// not the stop at index 0 once the first update changed the previewed stops.
#[test]
fn a_color_drag_keeps_recoloring_the_stop_a_preview_shows() {
    let mut app = app();
    app.session.fill_active = true;
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    let before = crate::panels::current_paints(&app).0;
    let undo = app.session.active().unwrap().history.undo.len();
    app.begin_interaction("Gradient").unwrap();
    let moved = json!([{"offset": 0.5, "color": "#808080"}, {"offset": 0.75, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": moved})).unwrap();
    assert!(app.session.preview_stop(Some(1)));
    for (hex, phase) in [("#ff0000", Live::Dragging), ("#00ff00", Live::Dragging), ("#0000ff", Live::Released)] {
        let tgt = target_now(&app);
        assert!(matches!(tgt, Target::Stop { index: 1, .. }), "the drag targets the previewed stop before {hex}");
        apply(&mut app, &tgt, Color::from_hex(hex).unwrap(), phase, false);
    }
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("the fill is not a gradient") };
    let hexes: Vec<String> = g.gradient.stops.iter().map(|s| s.color.to_hex()).collect();
    assert_eq!(hexes, ["#808080", "#0000ff", "#000000"], "stop 0 keeps its color and the moved stop takes the final color");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(crate::panels::current_paints(&app).0, before);
}

/// A slider drag in the Color panel while a dialog previews takes the preview's interaction over: the drag's step is
/// named Color in Undo, commands from outside run inside the drag, and the dialog previews again after the drag,
/// with Cancel keeping the drag's color.
#[test]
fn a_color_drag_over_a_dialog_preview_records_its_own_step() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for marked in [false, true] {
        let mut app = app();
        app.run("paint.toggleActive", json!({"fill": true})).unwrap();
        app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
        app.run("ui.colorPanel", json!({"mode": "rgb", "rgbPercent": false})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut preview = crate::dialogs::preview::LivePreview::default();
        let moved = json!({"dx": 10, "dy": 0});
        assert!(matches!(preview.run(&mut app, true, "Move", "object.move", &moved), Some(Ok(_))), "marked: {marked}");
        if marked {
            preview.keep_outside_edits(&mut app);
        }

        let mut panel = Panel::new(app, show);
        panel.drag_hold_role("Red", Role::SLIDER, egui::vec2(-60.0, 0.0));
        {
            let app = panel.app();
            let it = app.session.active().unwrap().interaction.as_ref().expect("the drag is in progress");
            assert_eq!(it.label, "Color", "marked: {marked}");
            assert!(!it.dialog, "commands from outside run inside the drag, marked: {marked}");
        }
        preview.clone().cancel(&mut *panel.app());
        assert!(panel.app().session.in_interaction(), "the dialog's Cancel leaves the drag running, marked: {marked}");
        panel.release();
        let dragged = paints_hex(&panel.app()).0;
        assert_ne!(dragged, "#336699", "marked: {marked}");
        {
            let app = panel.app();
            let history = &app.session.active().unwrap().history;
            assert_eq!(history.undo.len(), undo + 1, "marked: {marked}");
            assert_eq!(history.undo.last().unwrap().label, "Color", "marked: {marked}");
        }

        let mut app = panel.app();
        assert!(matches!(preview.run(&mut *app, true, "Move", "object.move", &moved), Some(Ok(_))), "the dialog previews again, marked: {marked}");
        preview.cancel(&mut *app);
        assert!(!app.session.in_interaction(), "marked: {marked}");
        assert_eq!(paints_hex(&app).0, dragged, "Cancel keeps the drag's color, marked: {marked}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "marked: {marked}");
    }
}

/// A CMYK percent typed with two decimals keeps them: the fill takes 74.61% cyan and the field shows "74.61". A third
/// decimal goes to the nearest hundredth.
#[test]
fn a_cmyk_percent_typed_with_decimals_keeps_two() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 10, "m": 20, "y": 30, "k": 0}})).unwrap();
    let mut panel = Panel::new(app, show);
    assert_eq!(shown_mode(&panel.app()), Some(ColorPanelMode::CmykSliders));
    for (typed, kept, text) in [("74.61", 0.7461_f32, "74.61"), ("40.257", 0.4026, "40.26")] {
        panel.click_role("Cyan", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(typed);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        let cyan = target_now(&panel.app()).color().expect("a solid fill").to_cmyk()[0];
        assert!((cyan - kept).abs() < 2e-6, "{typed} keeps {kept}, got {cyan}");
        let shown = panel.value_role("Cyan", Role::SPIN_BUTTON).unwrap_or_default();
        let number: String = shown.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
        assert_eq!(number, text, "{typed} shows as {text}: {shown}");
    }
}

/// With no document open the panel has nothing to paint, so its Fill well and its menu's Invert and Complement are
/// dimmed; a new document turns them on.
#[test]
fn with_no_document_the_color_panel_is_dimmed() {
    use crate::tests::panel_harness::Panel;
    let recolors = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        [ColorPanelCommand::Invert, ColorPanelCommand::Complement]
            .map(|command| states.get(&CommandRef::from(command)).is_some_and(|state| state.is_enabled()))
    };
    let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
    panel.frame();
    let fill = crate::panels::proxy_names(panel.ctx())[0].clone();
    assert!(!panel.enabled(&fill), "no document: the Fill well is dimmed");
    assert_eq!(recolors(&panel.app()), [false, false], "no document: Invert and Complement are off");
    let invert = CommandRef::from(ColorPanelCommand::Invert).id;
    let refused = panel.app().run(&invert, json!({}));
    assert!(refused.as_ref().is_err_and(|e| e.ends_with("no document open")), "no document: Invert gives an error, {refused:?}");
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    panel.frame();
    assert!(panel.enabled(&fill), "a document: the Fill well takes input");
    assert_eq!(recolors(&panel.app()), [true, true], "a document: Invert and Complement are on");
    // A None fill left behind by the last document closed gives the same error.
    panel.app().run("paint.setFill", json!({"none": true})).unwrap();
    panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
    let refused = panel.app().run(&invert, json!({}));
    assert!(refused.as_ref().is_err_and(|e| e.ends_with("no document open")), "a None fill: Invert gives an error, {refused:?}");
}

/// A color the panel can't apply, as with no document open, does not become the Color Guide's base, and its error
/// shows in the status line; with a document the same pick becomes the base.
#[test]
fn a_pick_that_fails_leaves_the_color_guide_base() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let red = Color::rgb8(255, 0, 0);
    choose(&mut app, &Target::Paint(Some(Color::BLACK), None), red, Live::Released, false);
    assert_eq!(app.ui.color_guide_base, None, "the failed pick is not the base");
    assert!(app.ui.status.ends_with("no document open"), "{}", app.ui.status);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    choose(&mut app, &Target::Paint(Some(Color::BLACK), None), red, Live::Released, false);
    assert_eq!(app.ui.color_guide_base, Some(red), "the applied pick is the base");
}

/// A tint the panel can't apply, once its document has closed, does not become the Color Guide's base; in a
/// document the same tint does.
#[test]
fn a_tint_that_fails_leaves_the_color_guide_base() {
    let mut app = app();
    app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "spot": true})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Ink", "tint": 50})).unwrap();
    let tgt = target_now(&app);
    let tint = tgt.tint().expect("the tint");
    app.ui.color_guide_base = None;
    choose_tint(&mut app, &tgt, tint, 0.4, Live::Released);
    assert!(app.ui.color_guide_base.is_some(), "the applied tint is the base");
    app.ui.color_guide_base = None;
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    choose_tint(&mut app, &tgt, tint, 0.3, Live::Released);
    assert_eq!(app.ui.color_guide_base, None, "the failed tint is not the base");
}

/// While a plug-in run holds the documents, a color or tint picked in the panel is refused: the refusal shows in the
/// status line, the fill keeps its paint and the pick does not become the Color Guide's base.
#[test]
fn a_pick_refused_while_a_run_holds_the_documents_shows_its_error() {
    let busy = vectorcraft_engine::EngineError::PluginBusy.to_string();
    let mut app = crate::tests::plugin_runs::held_by_a_run(|app| {
        app.run("swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 1, "y": 0, "k": 0}, "spot": true})).unwrap();
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 50})).unwrap();
    });
    let tgt = target_now(&app);
    let fill = app.session.paint.fill.clone();
    app.ui.color_guide_base = None;
    for phase in [Live::Dragging, Live::Released] {
        app.status("");
        choose(&mut app, &tgt, Color::rgb8(255, 0, 0), phase, false);
        assert_eq!(app.ui.status, busy, "{phase:?}: the refused pick shows why");
        app.status("");
        choose_tint(&mut app, &tgt, tgt.tint().expect("the tint"), 0.3, phase);
        assert_eq!(app.ui.status, busy, "{phase:?}: the refused tint shows why");
    }
    assert_eq!(app.session.paint.fill, fill, "the fill keeps its paint");
    assert_eq!(app.ui.color_guide_base, None, "a refused pick is not the base");
}

/// The number the Cyan field of `panel` shows, without its unit.
fn shown_cyan(panel: &crate::tests::panel_harness::Panel) -> String {
    let shown = panel.value_role("Cyan", craft::ui::contract::Role::SPIN_BUTTON).unwrap_or_default();
    shown.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect()
}

/// #12438: with Show CMYK and Gray Percents as Whole Numbers on, the Cyan field shows 74.61% cyan as "75" without
/// changing the stored color, and a typed 40.26 goes in as 40. Off, the same fill shows "74.61".
#[test]
fn whole_ink_percents_show_and_take_whole_numbers() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.toggleActive", json!({"fill": true})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 74.61, "m": 20, "y": 30, "k": 0}})).unwrap();
    let mut panel = Panel::new(app, show);
    assert_eq!(shown_mode(&panel.app()), Some(ColorPanelMode::CmykSliders));
    assert_eq!(shown_cyan(&panel), "74.61", "off: two decimals");

    panel.app().run("prefs.set", json!({"key": "wholeInkPercents", "value": true})).unwrap();
    panel.frame();
    assert_eq!(shown_cyan(&panel), "75", "on: the nearest whole percent");
    let cyan = target_now(&panel.app()).color().expect("a solid fill").to_cmyk()[0];
    assert!((cyan - 0.7461).abs() < 2e-6, "showing it whole keeps the stored 74.61%, got {cyan}");

    panel.click_role("Cyan", Role::SPIN_BUTTON);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("40.26");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    let cyan = target_now(&panel.app()).color().expect("a solid fill").to_cmyk()[0];
    assert!((cyan - 0.40).abs() < 2e-6, "a typed 40.26 goes in as 40, got {cyan}");
    assert_eq!(shown_cyan(&panel), "40");
}

/// #12438: a spectrum pick in the CMYK sliders goes in with whole percents while Show CMYK and Gray Percents as Whole
/// Numbers is on, and with the converted inks unrounded while it is off. A pick in the RGB sliders stays RGB either way.
#[test]
fn a_cmyk_spectrum_pick_takes_whole_percents_with_the_preference_on() {
    let mut app = app();
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
    app.ui.color_panel.mode = ColorPanelMode::CmykSliders;
    let spectrum = PickedColor::rgb(Srgba::rgb(0.2, 0.7, 0.3));
    let is_whole = |inks: [f32; 4]| inks.iter().all(|v| ((v * 100.0) - (v * 100.0).round()).abs() < 1e-4);

    let off = picked_in(&app, shown_mode(&app), &spectrum);
    assert!(matches!(off, Color::Cmyk { .. }), "the pick goes in as CMYK: {off:?}");
    assert!(!is_whole(off.to_cmyk()), "off: the converted inks keep their fractions: {:?}", off.to_cmyk());

    app.run("prefs.set", json!({"key": "wholeInkPercents", "value": true})).unwrap();
    let on = picked_in(&app, shown_mode(&app), &spectrum);
    assert!(is_whole(on.to_cmyk()), "on: whole percents: {:?}", on.to_cmyk());
    for (whole, exact) in on.to_cmyk().into_iter().zip(off.to_cmyk()) {
        assert!((whole - exact).abs() <= 0.005 + 1e-6, "each ink goes to its nearest whole percent: {whole} from {exact}");
    }
    let tgt = target_now(&app);
    choose(&mut app, &tgt, on, Live::Released, false);
    assert_eq!(crate::panels::current_paints(&app).0.color(), Some(on), "the fill takes the whole percents");

    app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
    assert_eq!(picked_in(&app, Some(ColorPanelMode::RgbSliders), &spectrum), picked_color(&spectrum), "an RGB pick stays as picked");
}
