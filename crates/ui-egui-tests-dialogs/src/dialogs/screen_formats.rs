use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::dialog::{DialogId, OpenDialog, dialog_id};
    use egui::{Key, Modifiers};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/screen_formats/tests.rs");

    /// Shows the Format Settings of `format` with `options` set in them.
    fn show_settings(panel: &mut Panel, format: &str, options: &[(&str, &str)]) {
        let mut all = fields(panel)["settings"].clone();
        for (key, value) in options {
            all[format][*key] = json!(value);
        }
        set(panel, "settings", all);
        set(panel, "__settings", json!(format));
        // The pump hands the dialog its drawn colors after the pass that shows the format.
        panel.frame();
        panel.frame();
    }

    fn press_swatch(panel: &mut Panel, label: &str) -> OpenDialog {
        let screens = dialog_id(super::super::export_for_screens::KIND);
        panel.click_role(label, Role::COLOR_WELL);
        panel.frame();
        crate::tests::picks::open_dialogs(&panel.app())
            .into_iter()
            .find(|dialog| dialog.parent == Some(screens))
            .expect("the swatch opens a color picker over the dialog")
    }

    fn answer_picker(panel: &mut Panel, picker: DialogId, color: Option<&str>, confirm: bool) {
        let ctx = panel.ctx().clone();
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| {
            if let Some(color) = color {
                host.set_json_field(&ctx, picker, "color", json!(color)).unwrap();
            }
            if confirm {
                assert!(host.confirm_by_id(&ctx, picker), "the picker takes OK");
            } else {
                assert!(host.cancel_by_id(&ctx, picker), "the picker takes Cancel");
            }
        });
        panel.frame();
    }

    /// The background picker writes to the format that asked, even if another format shows by then.
    /// The matte picker changes only the matte on OK and keeps both colors on Cancel.
    #[test]
    fn format_settings_color_swatch_opens_the_color_picker_and_takes_its_color() {
        let mut panel = export_panel();
        let ctx = panel.ctx().clone();
        show_settings(&mut panel, "png", &[("background", "#804020")]);
        let picker = press_swatch(&mut panel, "Background Color:").id;

        let screens = dialog_id(super::super::export_for_screens::KIND);
        let dialogs = panel.app().dialogs().unwrap();
        let jpg = fields_of_screens(&panel)["settings"]["jpg"].clone();
        dialogs.with(|host| host.set_json_field(&ctx, screens, "__settings", json!("jpg"))).unwrap();
        answer_picker(&mut panel, picker, Some("#204060"), true);
        let settings = fields_of_screens(&panel)["settings"].clone();
        assert_eq!(settings["png"]["background"], "#204060");
        assert_eq!(settings["jpg"], jpg, "the format that shows now keeps its settings");

        show_settings(&mut panel, "gif", &[("background", "#804020"), ("matte", "#406080")]);
        let mut expected = fields_of_screens(&panel)["settings"].clone();
        let picker = press_swatch(&mut panel, "Matte:").id;
        answer_picker(&mut panel, picker, Some("#204060"), false);
        assert_eq!(fields_of_screens(&panel)["settings"], expected);

        let picker = press_swatch(&mut panel, "Matte:").id;
        answer_picker(&mut panel, picker, Some("#204060"), true);
        expected["gif"]["matte"] = json!("#204060");
        assert_eq!(fields_of_screens(&panel)["settings"], expected);
    }

    /// The Scale of a format row sets the resolution, so Format Settings has no Resolution row beside it.
    #[test]
    fn format_settings_have_no_resolution_row() {
        let mut panel = export_panel();
        for format in ["png", "jpg", "tiff"] {
            show_settings(&mut panel, format, &[]);
            // The form names a choice row without its label's colon. A custom row's control keeps the colon.
            assert!(panel.shows_role("Anti-aliasing", Role::COMBO_BOX), "{format}: its raster options show");
            for name in ["Resolution:", "Resolution"] {
                assert!(!panel.shows_role(name, Role::COMBO_BOX), "{format}: {name}");
            }
        }
    }

    /// PLT is chosen from a row's format list, the gear opens on the options of a plot, and the file that
    /// is written has them.
    #[test]
    fn a_plot_is_chosen_from_the_format_list_with_its_own_settings() {
        let mut panel = export_panel();
        panel.app().run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap();
        set(&panel, "formats", json!([{"format": "dxf", "scale": "1x", "suffix": ""}]));
        panel.frame();
        panel.click_role("Format", Role::COMBO_BOX);
        // The list shows its first rows, and End scrolls it to the last ones.
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.click_role("PLT", Role::LIST_BOX_OPTION);
        assert_eq!(fields(&panel)["formats"], json!([{"format": "hpgl", "scale": "1x", "suffix": ""}]));
        assert_eq!(panel.value_role("Format", Role::COMBO_BOX).as_deref(), Some("PLT"));

        panel.click_role("Format Settings", Role::BUTTON);
        panel.frame();
        assert_eq!(fields(&panel)["__settings"], "hpgl");
        assert_eq!(panel.value_role("Origin", Role::COMBO_BOX).as_deref(), Some("Bottom Left"));
        panel.click_role("Draw Inner Paths First", Role::CHECK_BOX);
        panel.frame();
        let settings = fields(&panel)["settings"].clone();
        assert_eq!((&settings["hpgl"]["insideFirst"], &settings["hpgl"]["sortPaths"]), (&json!(true), &json!(false)));

        let params = json!({"formats": fields(&panel)["formats"], "settings": settings});
        let r = panel.app().run("document.exportForScreens", params).unwrap();
        assert_eq!((&r["files"][0]["name"], &r["warnings"]), (&json!("Artboard-1.plt"), &json!([])));
    }

    #[test]
    fn editing_plot_settings_keeps_the_pen_table() {
        let mut panel = export_panel();
        let pens = json!(["#0000ff", "#ff0000"]);
        set(&panel, "settings", json!({"hpgl": {"pens": pens}}));
        show_settings(&mut panel, "hpgl", &[]);
        panel.click_role("Draw Inner Paths First", Role::CHECK_BOX);
        panel.frame();
        let settings = fields(&panel)["settings"]["hpgl"].clone();
        assert_eq!(settings["insideFirst"], true);
        assert_eq!(settings["pens"], pens);
    }

    /// A value of another type than its row takes stays while other options change, so the export refuses it. A change
    /// of its own row replaces it.
    #[test]
    fn an_option_of_the_wrong_type_stays_until_its_own_row_changes() {
        let mut panel = export_panel();
        panel.app().run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap();
        set(&panel, "settings", json!({"hpgl": {"curveTolerance": "bad"}}));
        show_settings(&mut panel, "hpgl", &[]);
        panel.click_role("Draw Inner Paths First", Role::CHECK_BOX);
        panel.frame();
        let settings = fields(&panel)["settings"].clone();
        assert_eq!((&settings["hpgl"]["insideFirst"], &settings["hpgl"]["curveTolerance"]), (&json!(true), &json!("bad")));
        let params = json!({"formats": [{"format": "hpgl"}], "settings": settings});
        let refusal = panel.app().run("document.exportForScreens", params).unwrap_err().to_string();
        assert!(refusal.contains("`curveTolerance`"), "{refusal}");

        // The row shows blank, so its default is an edit too.
        panel.click_role("Curve Tolerance", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(&crate::tests::regional_text("0.1"));
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        let hpgl = fields(&panel)["settings"]["hpgl"].clone();
        assert_eq!((&hpgl["insideFirst"], hpgl["curveTolerance"].as_f64()), (&json!(true), Some(0.1)));
    }

    /// The Scale row of a drawing keeps a scale and a unit of another type when it is shown and when another option
    /// changes. An edit of the scale leaves the unit, which the export refuses. A `null` shows the default.
    #[test]
    fn a_drawing_scale_of_the_wrong_type_stays_until_its_own_control_changes() {
        let mut panel = export_panel();
        set(&panel, "settings", json!({"dxf": {"scale": "5mm", "unit": 5}}));
        show_settings(&mut panel, "dxf", &[]);
        let scale = |panel: &Panel| {
            let dxf = fields(panel)["settings"]["dxf"].clone();
            [dxf["scale"].clone(), dxf["unit"].clone()]
        };
        assert_eq!(scale(&panel), [json!("5mm"), json!(5)]);
        panel.click_role("Include Placed Images", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(fields(&panel)["settings"]["dxf"]["includeImages"], true);
        assert_eq!(scale(&panel), [json!("5mm"), json!(5)]);

        let edit_scale = |panel: &mut Panel| {
            panel.click_role("Scale", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("2");
            panel.key(Key::Tab, Modifiers::NONE);
            panel.frame();
        };
        edit_scale(&mut panel);
        assert_eq!(scale(&panel), [json!(2), json!(5)]);
        let refusal = fileio::dxf::options(&fields(&panel)["settings"]["dxf"]).unwrap_err();
        assert!(refusal.contains("DXF options"), "{refusal}");

        set(&panel, "settings", json!({"dxf": {"scale": "5mm", "unit": 5}}));
        panel.frame();
        panel.click_role("Unit", Role::COMBO_BOX);
        panel.click_role("Inches", Role::LIST_BOX_OPTION);
        panel.frame();
        assert_eq!(scale(&panel), [json!("5mm"), json!("Inches")]);

        set(&panel, "settings", json!({"dxf": {"scale": null, "unit": null}}));
        panel.frame();
        assert_eq!(panel.value_role("Unit", Role::COMBO_BOX).as_deref(), Some("Millimeters"));
        assert_eq!(scale(&panel), [Value::Null, Value::Null]);
        edit_scale(&mut panel);
        assert_eq!(scale(&panel), [json!(2), Value::Null]);
    }

    /// The text of a flag stays text while another option changes, and a choice in its own row writes the flag.
    #[test]
    fn the_text_of_a_flag_stays_until_its_own_row_changes() {
        let mut panel = export_panel();
        set(&panel, "settings", json!({"webp": {"lossless": "false"}}));
        show_settings(&mut panel, "webp", &[]);
        panel.click_role("Embed ICC Profile", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(fields(&panel)["settings"]["webp"]["lossless"], "false");
        panel.click_role("Lossy", Role::RADIO_BUTTON);
        panel.frame();
        assert_eq!(fields(&panel)["settings"]["webp"]["lossless"], false);
    }

    /// The preset of a drawing sets its options, and an option changed shows Custom, as DXF Options do.
    #[test]
    fn the_preset_of_a_drawing_sets_its_format_settings() {
        let mut panel = export_panel();
        show_settings(&mut panel, "dxf", &[]);
        let start = fields(&panel)["settings"]["dxf"].clone();
        assert_eq!((&start["dxfPreset"], &start["version"], &start["includeImages"]), (&json!("custom"), &json!("2018"), &json!(true)));
        let mut settings = fields(&panel)["settings"].clone();
        settings["dxf"]["unit"] = json!("Inches");
        settings["dxf"]["selectedOnly"] = json!(true);
        set(&panel, "settings", settings);
        panel.frame();
        panel.click_role("Preset", Role::COMBO_BOX);
        panel.click_role("CNC / CAM", Role::LIST_BOX_OPTION);
        panel.frame();
        let cnc = fields(&panel)["settings"]["dxf"].clone();
        assert_eq!((&cnc["dxfPreset"], &cnc["version"], &cnc["includeImages"]), (&json!("cnc"), &json!("2000"), &json!(false)));
        assert_eq!(cnc["unit"], "Millimeters");
        assert_eq!(cnc["selectedOnly"], true);
        assert_eq!(cnc.as_object().unwrap().len(), start.as_object().unwrap().len() + 1);
        panel.click_role("Include Placed Images", Role::CHECK_BOX);
        panel.frame();
        let changed = fields(&panel)["settings"]["dxf"].clone();
        assert_eq!((&changed["dxfPreset"], &changed["version"], &changed["includeImages"]), (&json!("custom"), &json!("2000"), &json!(true)));
    }

    /// An option of a drawing that its row can't read stays while another option changes, although the preset sets it.
    /// Another preset replaces it.
    #[test]
    fn a_drawing_option_of_the_wrong_type_stays_until_a_preset_is_picked() {
        let mut panel = export_panel();
        set(&panel, "settings", json!({"dxf": {"dxfPreset": "custom", "includeHatches": [1, 0, 0]}}));
        show_settings(&mut panel, "dxf", &[]);
        panel.click_role("Include Placed Images", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(fields(&panel)["settings"]["dxf"]["includeHatches"], json!([1, 0, 0]));
        panel.click_role("Preset", Role::COMBO_BOX);
        panel.click_role("CNC / CAM", Role::LIST_BOX_OPTION);
        panel.frame();
        assert_eq!(fields(&panel)["settings"]["dxf"]["includeHatches"], false);
    }

    /// A preset replaces a scale and a unit of another type, and a cleared scale is 1 in the same unit.
    #[test]
    fn a_drawing_preset_resets_scale_and_unit_and_clearing_scale_keeps_unit() {
        let mut panel = export_panel();
        set(&panel, "settings", json!({"dxf": {"dxfPreset": "custom", "scale": "5mm", "unit": 5}}));
        show_settings(&mut panel, "dxf", &[]);
        panel.click_role("Preset", Role::COMBO_BOX);
        panel.click_role("CNC / CAM", Role::LIST_BOX_OPTION);
        panel.frame();
        let cnc = fields(&panel)["settings"]["dxf"].clone();
        assert_eq!((&cnc["scale"], &cnc["unit"]), (&json!(1), &json!("Millimeters")));

        set(&panel, "settings", json!({"dxf": {"dxfPreset": "custom", "scale": 5, "unit": "Inches"}}));
        panel.frame();
        panel.click_role("Scale", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.key(Key::Backspace, Modifiers::NONE);
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        let cleared = fields(&panel)["settings"]["dxf"].clone();
        assert_eq!((&cleared["scale"], &cleared["unit"]), (&json!(1), &json!("Inches")));
    }

    /// Settings a script saved with a preset alone open on the options of that preset, and a saved scale is the drawing's.
    #[test]
    fn saved_settings_of_a_drawing_open_on_their_preset_and_scale() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let settings = json!({"dxf": {"dxfPreset": "cnc", "scale": 5, "suffix": "-x"}});
        app.run("document.exportForScreens", json!({"formats": [{"format": "dxf"}], "settings": settings})).unwrap();
        app.run("file.exportForScreens", json!({})).unwrap();
        let dxf = super::super::tests_export::fields(&app)["settings"]["dxf"].as_object().unwrap().clone();
        assert!(!dxf.contains_key("suffix"), "a row's own key is not a setting");
        assert_eq!((&dxf["version"], &dxf["includeHatches"], dxf["scale"].as_f64()), (&json!("2000"), &json!(false), Some(5.0)));
    }

    /// Either word for no color shows as the row's own word for it, without a swatch.
    #[test]
    fn transparent_format_settings_have_no_color_swatches() {
        let mut panel = export_panel();
        for value in ["NoNe", "TrAnSpArEnT"] {
            set(&panel, "settings", json!({"gif": {"background": value, "matte": value}}));
            show_settings(&mut panel, "gif", &[]);
            assert_eq!(panel.value_role("Background Color:", Role::COMBO_BOX).as_deref(), Some("Transparent"), "{value}");
            assert_eq!(panel.value_role("Matte:", Role::COMBO_BOX).as_deref(), Some("None"), "{value}");
            assert!(!panel.shows_role("Background Color:", Role::COLOR_WELL));
            assert!(!panel.shows_role("Matte:", Role::COLOR_WELL));
        }
    }

    /// A background in any form that the export reads, such as a color object with its inks in percent, opens the picker at
    /// the color that the export writes. An edit of another option and OK in the picker without an edit keep the form.
    #[test]
    fn png_background_in_other_color_forms_opens_the_picker_at_that_color() {
        use vectorcraft_color::Color;

        let (red, cyan) = (Color::rgb(1.0, 0.0, 0.0), Color::cmyk(0.5, 0.0, 0.0, 0.0));
        let inks = json!({"model": "cmyk", "c": 50, "m": 0, "y": 0, "k": 0});
        for (background, written) in [(json!([1, 0, 0]), red), (json!("#f00"), red), (inks, cyan)] {
            let mut panel = export_panel();
            set(&panel, "settings", json!({"png": {"background": background}}));
            show_settings(&mut panel, "png", &[]);

            panel.click_role("Interlaced", Role::CHECK_BOX);
            panel.frame();
            let png = fields(&panel)["settings"]["png"].clone();
            assert_eq!((&png["interlaced"], &png["background"]), (&json!(true), &background), "another option's edit keeps the color's form");

            let picker = press_swatch(&mut panel, "Background Color:");
            assert_eq!(picker.fields.unwrap()["color"], written.to_hex());
            assert_eq!(fields_of_screens(&panel)["settings"]["png"]["background"], background);
            answer_picker(&mut panel, picker.id, None, true);
            assert_eq!(fields_of_screens(&panel)["settings"]["png"]["background"], background, "OK without an edit");
            let picker = press_swatch(&mut panel, "Background Color:").id;
            answer_picker(&mut panel, picker, Some("#204060"), true);
            assert_eq!(fields_of_screens(&panel)["settings"]["png"]["background"], "#204060");
        }
    }

    /// Over a drawing whose working space is wider than sRGB, a color row of Format Settings shows the color that the
    /// export writes, and a picked color is stored in the numbers that show as it. The color of the other row stays.
    #[test]
    fn format_settings_show_and_store_colors_through_the_working_space() {
        use crate::tests::panel_harness::previews_of;
        use vectorcraft_color::{Color, cms, value::color_value};

        let name = "dialogs::screen_formats::tests::format_settings_show_and_store_colors_through_the_working_space";
        if !crate::testing::in_own_process(name) {
            return;
        }
        let mut panel = export_panel();
        panel.app().run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        let stored = Color::from_hex("#2a7b9d").unwrap();
        assert_ne!(stored.to_hex(), "#2a7b9d", "the stored numbers are not the numbers of the color on screen");
        show_settings(&mut panel, "gif", &[("background", "#2a7b9d"), ("matte", "#00ff00")]);
        assert_eq!(previews_of(&mut panel, stored), 1);

        let picker = press_swatch(&mut panel, "Matte:").id;
        answer_picker(&mut panel, picker, None, true);
        assert_eq!(fields(&panel)["settings"]["gif"]["matte"], "#00ff00", "a green outside sRGB that the picker shows and does not change");

        let picker = press_swatch(&mut panel, "Background Color:");
        assert_eq!(picker.fields.unwrap()["color"], stored.to_hex());
        answer_picker(&mut panel, picker.id, Some("#336699"), true);
        let gif = fields(&panel)["settings"]["gif"].clone();
        assert_eq!(color_value(&gif["background"]).expect("a color").to_rgba8(1.0), [0x33, 0x66, 0x99, 0xff]);
        assert_eq!(gif["matte"], "#00ff00");
    }

    /// The fields of Export for Screens, under a color picker too.
    fn fields_of_screens(panel: &Panel) -> Value {
        let open = crate::tests::picks::open_dialogs(&panel.app());
        let screens = open.into_iter().find(|dialog| dialog.key.as_deref() == Some(super::super::export_for_screens::KIND));
        screens.and_then(|dialog| dialog.fields).expect("Export for Screens is open")
    }

    /// Over a CMYK document, Format Settings draws a background outside the CMYK gamut as picked for a format that
    /// writes RGB, and as it prints for one that writes CMYK. The stored background stays as picked.
    #[test]
    fn format_settings_draw_the_printed_background_of_a_cmyk_format_only() {
        use crate::tests::panel_harness::previews_of;
        use vectorcraft_color::{Color, cms};

        const VIVID: &str = "#0307fa";
        let vivid = Color::from_hex(VIVID).unwrap();
        let assert_printed = |panel: &mut Panel| {
            let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
            let picked = [3.0 / 255.0, 7.0 / 255.0, 250.0 / 255.0];
            let ink = profiles.lab_to_cmyk(cms::lab::srgb_to_lab(picked), profiles.settings().intent);
            let bytes = ink.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
            let [c, m, y, k] = bytes.map(|byte| f32::from(byte) / 255.0);
            let [r, g, b] = profiles.display_rgb(&Color::cmyk(c, m, y, k));
            assert!(panel.shows_role("Background Color:", Role::COLOR_WELL));
            assert_eq!(previews_of(panel, vivid), 0, "CMYK cannot hold the picked color");
            assert_eq!(previews_of(panel, Color::rgb(r, g, b)), 1, "the swatch shows the printed color");
        };
        let mut panel = export_panel();
        show_settings(&mut panel, "tiff", &[("background", VIVID), ("colorModel", "cmyk")]);
        assert_printed(&mut panel);
        assert_eq!(fields(&panel)["settings"]["tiff"]["background"], VIVID);

        panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        show_settings(&mut panel, "png", &[("background", VIVID)]);
        assert_eq!(previews_of(&mut panel, vivid), 1, "PNG writes the picked color");
        show_settings(&mut panel, "jpg", &[("background", VIVID), ("colorModel", "cmyk")]);
        assert_printed(&mut panel);
        let picker = press_swatch(&mut panel, "Background Color:");
        assert_eq!(picker.fields.unwrap()["color"], VIVID);
        answer_picker(&mut panel, picker.id, None, false);
        show_settings(&mut panel, "jpg", &[("colorModel", "rgb")]);
        assert_eq!(previews_of(&mut panel, vivid), 1, "an RGB JPEG writes the picked color");
        assert_eq!(fields(&panel)["settings"]["jpg"]["background"], VIVID);
    }

    /// "Formats:" stands on the line of the platform buttons after it.
    #[test]
    fn the_formats_label_is_centered_on_its_buttons() {
        let panel = export_panel();
        let (label, button) = (panel.painted("Formats:")[0], panel.rect_role("iOS", Role::BUTTON));
        assert!((label.center().y - button.center().y).abs() <= 1.5, "the label {label:?}, the button {button:?}");
    }

    #[test]
    fn cancelled_scale_suffix_and_preset_name_typing_keep_the_opening_values() {
        for (label, role, key, typed) in [
            ("Scale", Role::COMBO_BOX, "scale", "2x"),
            ("Suffix", Role::TEXT_INPUT, "suffix", "-new"),
            ("Name:", Role::TEXT_INPUT, "__savePreset", "Changed"),
        ] {
            let mut panel = export_panel();
            set(&panel, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}]));
            set(&panel, "preset", json!("mobile"));
            if key == "__savePreset" {
                set(&panel, key, json!("Original"));
            }
            let before = fields(&panel);
            panel.click_role(label, role);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(Key::Escape, Modifiers::NONE);
            if key == "scale" {
                assert_eq!(fields(&panel), before, "Escape discards the Scale choice and its side effects");
            } else {
                assert!(fields(&panel).is_null(), "Escape from {label} cancels the current export dialog");
                panel.app().run("file.exportForScreens", json!({})).unwrap();
                panel.frame();
                set(&panel, "formats", before["formats"].clone());
                set(&panel, "preset", before["preset"].clone());
                if key == "__savePreset" {
                    set(&panel, key, before[key].clone());
                }
            }
            assert!(panel.app().session.prefs.screen_export_presets.is_empty(), "Escape never saves a preset");
            panel.click_role(label, role);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(Key::Tab, Modifiers::NONE);
            let after = fields(&panel);
            if key == "__savePreset" {
                assert_eq!(after[key], typed);
            } else {
                assert_eq!(after["formats"][0][key], typed);
                assert_eq!(after["preset"], "");
                if key == "scale" {
                    assert_eq!(after["formats"][0]["suffix"], "@2x");
                }
            }
        }
    }

    #[test]
    fn cancelled_settings_format_and_pdf_preset_choices_keep_all_options() {
        for pdf in [false, true] {
            let mut panel = export_panel();
            let presets = fileio::pdf::presets(&panel.app().session);
            assert!(presets.len() > 1);
            set(&panel, "settings", json!({"png": {"dpi": 144}, "pdf": {"preset": presets[0]}}));
            set(&panel, "__settings", json!(if pdf { "pdf" } else { "png" }));
            let before = fields(&panel);
            let label = if pdf { "PDF Preset:" } else { "Format:" };
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Escape, Modifiers::NONE);
            assert_eq!(fields(&panel), before);
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
            let after = fields(&panel);
            if pdf {
                assert_eq!(after["settings"]["pdf"]["preset"], presets[1]);
                assert_eq!(after["__settings"], "pdf");
            } else {
                assert_eq!(after["__settings"], "png8");
                assert_eq!(after["settings"], before["settings"]);
            }
        }
    }

    /// The PDF Preset list shows a preset given in another case, with spaces around it, or as `default` by its listed name.
    /// The settings keep the name they were given, also one that no preset has.
    #[test]
    fn the_pdf_preset_list_shows_a_preset_named_in_another_case() {
        let mut panel = export_panel();
        panel.app().run("pdf.preset.save", json!({"name": "Mine"})).unwrap();
        panel.frame();
        let default = vectorcraft_pdf::default_preset_name(vectorcraft_pdf::APP);
        let listed = [("Mine", "Mine"), ("mine", "Mine"), (" press QUALITY ", "Press Quality"), ("default", default.as_str())];
        for (given, shown) in listed {
            show_settings(&mut panel, "pdf", &[("preset", given)]);
            assert_eq!(panel.value_role("PDF Preset:", Role::COMBO_BOX).as_deref(), Some(shown), "{given:?}");
            assert_eq!(fields(&panel)["settings"]["pdf"]["preset"], given);
        }
        show_settings(&mut panel, "pdf", &[("preset", "No Such")]);
        let shown = panel.value_role("PDF Preset:", Role::COMBO_BOX).unwrap_or_default();
        assert!(!fileio::pdf::presets(&panel.app().session).contains(&shown), "{shown:?} is no preset's name");
        assert_eq!(fields(&panel)["settings"]["pdf"]["preset"], "No Such");
    }

    #[test]
    fn a_new_preset_name_can_be_saved_by_a_direct_click_without_tab() {
        let mut panel = export_panel();
        set(&panel, "__savePreset", json!(""));
        panel.click_role("Name:", Role::TEXT_INPUT);
        panel.type_text("Fleet");
        assert!(panel.enabled("Save"), "typing a name enables Save before the field loses focus");
        panel.click("Save");
        panel.frame();
        assert!(fields(&panel).get("__savePreset").is_none());
        assert_eq!(fields(&panel)["exportPreset"], "Fleet");
        let formats = fields(&panel)["formats"].clone();
        let app = panel.app();
        let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Fleet").expect("Save uses the name just typed");
        assert_eq!(saved.settings["formats"], formats);
    }
}
