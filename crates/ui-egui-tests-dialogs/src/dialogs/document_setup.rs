use vectorcraft_ui_egui::testing::steps::dialogs::document_setup::json_map;

pub(crate) use vectorcraft_ui_egui::testing::steps::dialogs::document_setup::KIND;

mod tests {
    use craft::ui::contract::Role;
    use craft::ui::dialog::{DialogId, HeldOk, dialog_id};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedPropertiesDialog};
    use egui::{Key, Modifiers, Pos2, Rect, vec2};
    use serde_json::{Value, json};
    use vectorcraft_color::{Color, Paint, cms};
    use vectorcraft_doc::setup::{GRID_COLOR_PRESETS, LANGUAGES};
    use vectorcraft_doc::{ColorMode, NodeId, Quotes};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    include!("../../../ui-egui/src/tests/support/dialogs/document_setup/tests.rs");

    /// The bleed fields show a length with the document unit's decimals, four in millimeters.
    #[test]
    fn the_bleed_shows_the_document_units_decimals() {
        let mut panel = setup_panel("General");
        set(&panel.app(), panel.ctx(), "units", json!("Millimeters"));
        set(&panel.app(), panel.ctx(), "bleed", json!([10, 10, 10, 10]));
        panel.frame();
        assert!(panel.shows_value("3.5278 mm"), "{:?}", panel.values());
    }

    #[test]
    fn dont_fill_open_paths_follows_the_document_and_ok_sets_it() {
        let (mut app, ctx) = setup_open();
        assert_eq!(super::json_map(&fields(&app))["dontFillOpenPaths"], json!(false));
        set(&app, &ctx, "dontFillOpenPaths", json!(true));
        settle(&app, &ctx);
        let steps = undo_steps(&app);
        assert!(press_ok(&mut app, &ctx));
        assert!(app.session.active().unwrap().doc.setup.dont_fill_open_paths);
        assert_eq!(undo_steps(&app), steps + 1);
    }

    /// In a translated interface the Units, Grid Size, Grid Colors, flattener Preset and Color Mode menus show their
    /// choices in that language, and a unit or preset picked is stored under its English name.
    #[test]
    fn menus_show_their_choices_in_the_interface_language() {
        use crate::i18n::LangExt as _;
        let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
        let words = ["Points", "Medium", "RGB Color", "Units", "Light", "Low Resolution"];
        let [points, medium, rgb, units, light, low] = words.map(|w| crate::i18n::tr(pt, w));
        assert_eq!(words.map(|w| crate::i18n::tr(pt, w) != w), [true; 6], "pt-br translates {words:?}");
        crate::i18n::set_current(pt);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1280.0, 1100.0));
        panel.app().run("file.documentSetup", json!({})).unwrap();
        let tab = |panel: &mut Panel, tab: &str| {
            set(&panel.app(), panel.ctx(), "tab", json!(tab));
            panel.frame();
            panel.frame();
        };
        tab(&mut panel, "General");
        let units_shown = (panel.shows_value(points), panel.shows_value("Points"));
        panel.click_role(units, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        let picked = panel_values(&panel)["units"].clone();
        set(&panel.app(), panel.ctx(), "flattenerPreset", json!("Low Resolution"));
        tab(&mut panel, "Transparency");
        let size_shown = (panel.shows_value(medium), panel.shows_value("Medium"));
        let grid_colors_shown = (panel.shows_value(light), panel.shows_value("Light"));
        let preset_shown = (panel.shows_value(low), panel.shows_value("Low Resolution"));
        tab(&mut panel, "Color");
        let mode_shown = (panel.shows_value(rgb), panel.shows_value("RGB Color"));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(
            [units_shown, size_shown, grid_colors_shown, preset_shown, mode_shown],
            [(true, false); 5],
            "Units, Grid Size, Grid Colors, Preset and Color Mode: {:?}",
            panel.values()
        );
        assert_eq!(panel_values(&panel)["flattenerPreset"], json!("Low Resolution"), "the field keeps the preset's English name");
        assert_eq!(picked, json!("Picas"), "the field keeps the English unit name");
    }

    /// A language change while the dialog is open redraws its rows and choices in the new language.
    #[test]
    fn an_open_dialog_follows_a_language_change() {
        use crate::i18n::LangExt as _;
        let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
        let points = crate::i18n::tr(pt, "Points");
        assert_ne!(points, "Points", "pt-br translates Points");
        let mut panel = setup_panel("General");
        let english = (panel.shows_value("Points"), panel.shows_value(points));
        crate::i18n::set_current(pt);
        panel.frame();
        panel.frame();
        let translated = (panel.shows_value(points), panel.shows_value("Points"));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!([english, translated], [(true, false); 2], "{:?}", panel.values());
    }

    /// Choosing an interface-language color mode still submits the original mode ID.
    #[test]
    fn color_mode_choices_use_the_interface_language_and_keep_their_ids() {
        use crate::i18n::{self, LangExt as _};

        // The interface language is process-wide.
        if !crate::testing::in_own_process("dialogs::document_setup::tests::color_mode_choices_use_the_interface_language_and_keep_their_ids") {
            return;
        }
        i18n::set_current(i18n::Lang::from_code("cs").expect("cs registered"));
        let mut panel = setup_panel("Color");
        let field = "Barevný režim";
        let convert = "Převést na CMYK";
        assert_eq!(panel.value_role(field, Role::COMBO_BOX).as_deref(), Some("Barvy RGB"));
        assert_eq!(panel_values(&panel)["colorMode"], json!("rgb"));
        assert!(!panel.enabled_role(convert, Role::CHECK_BOX));

        panel.click_role(field, Role::COMBO_BOX);
        panel.key(Key::End, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(panel.value_role(field, Role::COMBO_BOX).as_deref(), Some("Barvy CMYK"));
        let values = panel_values(&panel);
        assert_eq!(values["colorMode"], json!("cmyk"));
        assert_eq!(values["convertColors"], json!(true));
        assert!(panel.enabled_role(convert, Role::CHECK_BOX));

        panel.click_role(field, Role::COMBO_BOX);
        panel.key(Key::Home, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(panel.value_role(field, Role::COMBO_BOX).as_deref(), Some("Barvy RGB"));
        assert_eq!(panel_values(&panel)["colorMode"], json!("rgb"));
        assert!(!panel.enabled_role(convert, Role::CHECK_BOX));
        i18n::set_current(i18n::Lang::EN);
    }

    /// A language highlighted in the Language menu changes neither the language nor the quotes, and
    /// Escape closes the menu with the dialog open and its values as they were.
    #[test]
    fn a_highlighted_language_changes_nothing_until_it_is_chosen() {
        let mut panel = setup_panel("Type");
        let before = panel_values(&panel);
        panel.click_role("Language", Role::COMBO_BOX);
        panel.key(Key::End, Modifiers::NONE);
        assert_eq!(panel_values(&panel), before, "a highlighted language changes no field");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(is_open(&panel.app()), "Escape closes the menu, not the dialog");
        assert_eq!(panel_values(&panel), before, "Escape leaves the language and quotes as they were");
        panel_ok(&mut panel);
        let setup = panel.app().session.active().unwrap().doc.setup.clone();
        assert_eq!((setup.language.as_str(), setup.quotes), (LANGUAGES[0].0, Quotes::ENGLISH));
    }

    /// A language chosen with Enter brings its quotes, and OK applies both.
    #[test]
    fn a_language_chosen_with_enter_brings_its_quotes() {
        let mut panel = setup_panel("Type");
        let (language, _, quotes) = LANGUAGES[LANGUAGES.len() - 1];
        panel.click_role("Language", Role::COMBO_BOX);
        panel.key(Key::End, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        let values = panel_values(&panel);
        assert_eq!(values["language"], json!(language));
        assert_eq!(values["quotes.double"], json!(quotes.double.iter().collect::<String>()));
        assert_eq!(values["quotes.single"], json!(quotes.single.iter().collect::<String>()));
        panel_ok(&mut panel);
        let setup = panel.app().session.active().unwrap().doc.setup.clone();
        assert_eq!((setup.language.as_str(), setup.quotes), (language, quotes));
    }

    /// The Canvas choice opens on the document's canvas and OK changes it in one undo step; back to
    /// standard is refused, with the dialog kept open, while art lies past the standard limit.
    #[test]
    fn the_canvas_choice_changes_the_canvas_and_ok_refuses_a_standard_canvas_with_far_art() {
        let mut panel = setup_panel("General");
        assert_eq!(panel_values(&panel)["canvas"], json!("standard"));
        let before = undo_steps(&panel.app());
        panel.click_role("Canvas", Role::COMBO_BOX);
        panel.key(Key::End, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(panel_values(&panel)["canvas"], json!("infinite"));
        panel_ok(&mut panel);
        assert!(panel.app().session.active().unwrap().doc.canvas.is_infinite());
        assert_eq!(undo_steps(&panel.app()), before + 1, "one undo step");
        let far = vectorcraft_doc::MAX_COORD * 3.0;
        panel.app().run("shape.rectangle", json!({"x": far, "y": 0, "width": 10, "height": 10})).unwrap();
        panel.app().run("file.documentSetup", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(panel_values(&panel)["canvas"], json!("infinite"));
        set(&panel.app(), panel.ctx(), "canvas", json!("standard"));
        panel.frame();
        panel.click("OK");
        let app = panel.app();
        assert!(is_open(&app), "OK is refused while art lies past the standard limit");
        assert!(app.session.active().unwrap().doc.canvas.is_infinite());
    }

    /// A preset highlighted in the Grid Colors menu changes no color, and Escape closes the menu with
    /// the dialog open and the grid colors as they were.
    #[test]
    fn a_highlighted_grid_colors_preset_changes_nothing_until_it_is_chosen() {
        let mut panel = setup_panel("Transparency");
        let before = panel_values(&panel);
        panel.click_role("Grid Colors:", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(panel_values(&panel), before, "a highlighted preset changes no field");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(is_open(&panel.app()), "Escape closes the menu, not the dialog");
        assert_eq!(panel_values(&panel), before, "Escape leaves the grid colors as they were");
        panel_ok(&mut panel);
        assert_eq!(panel.app().session.active().unwrap().doc.setup.grid_colors, LIGHT.map(hex));
    }

    /// A Grid Colors preset chosen with Enter sets both colors, and OK applies them.
    #[test]
    fn a_grid_colors_preset_chosen_with_enter_sets_both_colors() {
        let mut panel = setup_panel("Transparency");
        panel.click_role("Grid Colors:", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        let medium = GRID_COLOR_PRESETS[1].1;
        assert_eq!(dialog_grid(&panel.app()), medium.to_vec());
        panel_ok(&mut panel);
        assert_eq!(panel.app().session.active().unwrap().doc.setup.grid_colors, medium);
    }

    /// A hex code typed into a grid color's field changes no color while it is a draft; Tab commits
    /// it, and OK applies it.
    #[test]
    fn a_grid_color_hex_draft_applies_once_committed() {
        let mut panel = setup_panel("Transparency");
        let before = panel_values(&panel);
        panel.click_role("Grid Colors: 1", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("123456");
        assert_eq!(panel_values(&panel), before, "the typed draft changes no field");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(dialog_grid(&panel.app()), ["#123456", LIGHT[1]].map(hex).to_vec());
        panel_ok(&mut panel);
        assert_eq!(panel.app().session.active().unwrap().doc.setup.grid_colors, ["#123456", LIGHT[1]].map(hex));
    }

    /// The Transparency tab of a Display P3 document whose first grid color is `first`, drawn in the panel harness.
    fn wide_space_grid(first: &str) -> Panel {
        let mut panel = undrawn_wide_space_grid(first);
        panel.frame();
        panel.frame();
        panel
    }

    /// When the drawing the dialog opened on closes, even before the dialog's first pass, the grid color keeps showing
    /// through that drawing's profile, and a picker opened from it reads its RGB numbers through the same profile.
    #[test]
    fn a_grid_colors_picker_keeps_the_closed_drawings_profile() {
        use crate::tests::panel_harness::behind_an_srgb_drawing;
        use craft::color_ui::ui::ColorPickerDialog;

        if !crate::testing::in_own_process("dialogs::document_setup::tests::a_grid_colors_picker_keeps_the_closed_drawings_profile") {
            return;
        }
        let mut panel = undrawn_wide_space_grid("#608090");
        let [own, _] = behind_an_srgb_drawing(&mut panel.app(), hex("#608090"));
        panel.app().run("swatch.new", json!({"name": "Front blue", "color": "#336699"})).unwrap();
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
        assert_eq!(panel.app().session.documents().len(), 1, "only the front drawing is left");
        panel.frame();
        panel.frame();
        assert_eq!(first_grid_hex(&panel), Some(own), "the dialog keeps the closed drawing's color");

        panel.click_role("Grid Colors: 1", Role::COLOR_WELL);
        panel.frame();
        let channels = ["Red", "Green", "Blue"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
        assert_eq!(channels, ["96", "128", "144"], "the grid color's numbers in the closed drawing's RGB space");

        let picker = panel.app().dialogs().unwrap().with(|h| h.get::<ColorPickerDialog>().map(craft::ui::dialog::StackDialog::id));
        let picker = picker.expect("the grid color opens the Color Picker");
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker, "swatches", json!(true))).unwrap();
        panel.frame();
        assert!(!panel.shows("Front blue"), "the picker omits the front drawing's swatches");
    }

    /// A Color Picker open on a grid color keeps its RGB numbers when another drawing comes in front, and once the
    /// dialog's drawing has closed.
    #[test]
    fn an_open_grid_color_picker_keeps_its_own_drawings_numbers() {
        use crate::tests::panel_harness::behind_an_srgb_drawing;

        if !crate::testing::in_own_process("dialogs::document_setup::tests::an_open_grid_color_picker_keeps_its_own_drawings_numbers") {
            return;
        }
        let mut panel = wide_space_grid("#608090");
        panel.click_role("Grid Colors: 1", Role::COLOR_WELL);
        panel.frame();
        let channels = |panel: &Panel| ["Red", "Green", "Blue"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default());
        assert_eq!(channels(&panel), ["96", "128", "144"], "its drawing is in front");
        behind_an_srgb_drawing(&mut panel.app(), hex("#608090"));
        panel.frame();
        panel.frame();
        assert_eq!(channels(&panel), ["96", "128", "144"], "behind another drawing");
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(channels(&panel), ["96", "128", "144"], "once its drawing has closed");
    }

    /// A grid color's picker fills its CMYK fields through the CMYK profile of the dialog's drawing: the same inks whether
    /// it opens with that drawing in front, behind another one, or once the drawing has closed. An open one follows a
    /// profile assigned to the drawing.
    #[test]
    fn a_grid_colors_picker_reads_inks_through_its_own_drawings_cmyk_profile() {
        use craft::color_ui::ui::ColorPickerDialog;

        if !crate::testing::in_own_process("dialogs::document_setup::tests::a_grid_colors_picker_reads_inks_through_its_own_drawings_cmyk_profile") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(vec2(1280.0, 1100.0));
        panel.app().run("file.documentSetup", json!({})).unwrap();
        set(&panel.app(), panel.ctx(), "tab", json!("Transparency"));
        panel.frame();
        panel.frame();
        // The inks a picker opened from the first grid color gives one color, after `assigned` becomes the drawing's
        // profile while it is open.
        let inks = |panel: &mut Panel, assigned: Option<&str>| {
            panel.click_role("Grid Colors: 1", Role::COLOR_WELL);
            panel.frame();
            if let Some(profile) = assigned {
                panel.app().run("edit.assignProfile", json!({"cmyk": profile})).unwrap();
                panel.frame();
            }
            let dialogs = panel.app().dialogs().unwrap();
            let picker = dialogs.with(|h| h.get::<ColorPickerDialog>().map(craft::ui::dialog::StackDialog::id)).expect("the Color Picker opens");
            let ctx = panel.ctx().clone();
            dialogs.with(|h| h.set_json_field(&ctx, picker, "color", json!("#8a9a78"))).unwrap();
            panel.frame();
            panel.frame();
            let inks = ["Cyan", "Magenta", "Yellow", "Black"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).expect("a CMYK field"));
            dialogs.with(|h| h.cancel_by_id(&ctx, picker));
            panel.frame();
            panel.frame();
            inks
        };
        let generic = inks(&mut panel, None);
        let open = inks(&mut panel, Some(cms::FOGRA52_CMYK));
        assert_ne!(open, generic, "an open picker follows the assigned profile");
        let front = inks(&mut panel, None);
        assert_eq!(open, front, "in front");
        panel.app().run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
        panel.frame();
        assert_eq!(inks(&mut panel, None), front, "behind another drawing");
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
        panel.frame();
        assert_eq!(inks(&mut panel, None), front, "once its drawing has closed");
    }

    /// A hex code typed into a grid color's field is the color the field then shows, also where the document's RGB space
    /// gives those numbers another color.
    #[test]
    fn a_typed_grid_color_is_the_color_it_shows() {
        if !crate::testing::in_own_process("dialogs::document_setup::tests::a_typed_grid_color_is_the_color_it_shows") {
            return;
        }
        let mut panel = wide_space_grid("#ffffff");
        panel.click_role("Grid Colors: 1", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2a7b9d");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(dialog_grid(&panel.app())[0].to_hex(), "#2a7b9d");
        panel_ok(&mut panel);
        assert_eq!(panel.app().session.active().unwrap().doc.setup.grid_colors[0].to_hex(), "#2a7b9d");
    }

    /// The bleed fields line up in their two columns whatever their captions' widths: Bottom starts where Top does,
    /// and Right where Left does.
    #[test]
    fn the_bleed_fields_line_up_in_their_columns() {
        let panel = setup_panel("General");
        for (first, second) in [("Top", "Bottom"), ("Left", "Right")] {
            let (a, b) = (panel.rect(first), panel.rect(second));
            assert!((a.left() - b.left()).abs() <= 0.5, "{second} at {b:?} starts where {first} at {a:?} does");
        }
    }

    /// A bleed draft still in the focused field when OK is clicked is applied.
    #[test]
    fn ok_applies_the_focused_bleed_draft() {
        let mut panel = setup_panel("General");
        panel.click("Top");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("3");
        panel_ok(&mut panel);
        assert_eq!(panel.app().session.active().unwrap().doc.setup.bleed, [3.0; 4]);
    }

    /// Document Setup opened on a tab other than General still shows that tab after its first frames, which
    /// measure the dialog before its body runs.
    #[test]
    fn a_later_tab_picked_before_the_first_frame_stays_shown() {
        for tab in ["Transparency", "Type", "Color"] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let ctx = app.ui_ctx().clone().unwrap();
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 900.0));
            let mut time = 0.0;
            let mut frame = |app: &mut VectorcraftApp| {
                time += 0.25;
                crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), screen_rect: Some(screen), ..Default::default() });
            };
            frame(&mut app);
            app.run("file.documentSetup", json!({})).unwrap();
            set(&app, &ctx, "tab", json!(tab));
            for _ in 0..5 {
                frame(&mut app);
            }
            let shown = app.dialogs().unwrap().with(|h| {
                use craft::ui::dialog::StackDialog as _;
                h.get_by_id::<HostedPropertiesDialog>(id()).and_then(|d| d.json_fields())
            });
            assert_eq!(shown.map(|f| f["tab"].clone()), Some(json!(tab)), "Document Setup left {tab}");
        }
    }

    #[test]
    fn every_tab_draws_and_ok_is_one_undo_step() {
        let (mut app, ctx) = setup_open();
        for tab in ["General", "Transparency", "Type", "Color"] {
            set(&app, &ctx, "tab", json!(tab));
            settle(&app, &ctx);
        }
        let f = fields(&app);
        assert_eq!((f.text("flattenerPreset"), f.bool("bleedLinked")), (Some("Medium Resolution"), Some(true)));
        for (k, v) in [
            ("bleed", json!([9, 9, 9, 9])),
            ("gridColors", json!("Blue")),
            ("language", json!("German")),
            ("quotes.double", json!("„“")),
            ("units", json!("Millimeters")),
        ] {
            set(&app, &ctx, k, v);
        }
        assert!(press_ok(&mut app, &ctx));
        assert!(!is_open(&app));
        let st = app.session.active().unwrap();
        assert_eq!((st.doc.setup.bleed, st.doc.setup.grid_colors_name()), ([9.0; 4], "Blue"));
        assert_eq!((st.doc.setup.quotes.double, st.doc.units), (['„', '“'], vectorcraft_doc::Unit::Millimeters));
        assert_eq!(st.history.undo.len(), 1);
        // A bad value keeps the dialog open.
        app.run("file.documentSetup", json!({})).unwrap();
        set(&app, &ctx, "bleed", json!(500));
        assert!(!press_ok(&mut app, &ctx));
        assert!(is_open(&app));
    }

    /// OK with a larger bleed shows how many objects reach the trim edge but stop short of it; a
    /// smaller bleed, or a larger one that no object falls short of, shows no such note.
    #[test]
    fn ok_with_a_larger_bleed_counts_the_art_short_of_it() {
        let short = |app: &VectorcraftApp| app.ui.status.contains("short of the bleed");
        let ok_with_sides = |app: &mut VectorcraftApp, ctx: &egui::Context, bleed: [f64; 4]| {
            app.status("");
            app.run("file.documentSetup", json!({})).unwrap();
            set(app, ctx, "bleed", json!(bleed));
            assert!(press_ok(app, ctx));
        };
        let (mut app, ctx) = new_app();
        // A background that fills a 4 pt bleed on the top, left and right.
        let id = app.run("shape.rectangle", json!({"x": -4, "y": -4, "width": 208, "height": 50})).unwrap()["id"].clone();
        app.run("paint.setStroke", json!({"ids": [id], "none": true})).unwrap();
        ok_with_sides(&mut app, &ctx, [4.0; 4]);
        assert!(!short(&app), "{}", app.ui.status);
        ok_with_sides(&mut app, &ctx, [9.0; 4]);
        assert!(short(&app), "{}", app.ui.status);
        ok_with_sides(&mut app, &ctx, [6.0; 4]);
        assert!(!short(&app), "{}", app.ui.status);
        // Only the sides whose bleed grows count: a larger bottom bleed alone shows no note, and a
        // larger top bleed does.
        ok_with_sides(&mut app, &ctx, [6.0, 12.0, 6.0, 6.0]);
        assert!(!short(&app), "{}", app.ui.status);
        ok_with_sides(&mut app, &ctx, [12.0, 12.0, 6.0, 6.0]);
        assert!(short(&app), "{}", app.ui.status);
        // Art inside the trim falls short of no bleed.
        let (mut app, ctx) = new_app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        ok_with_sides(&mut app, &ctx, [9.0; 4]);
        assert!(!short(&app), "{}", app.ui.status);
        assert_eq!(app.session.active().unwrap().doc.setup.bleed, [9.0; 4]);
        // A bleed that isn't a number, as a file can hold, counts as none before OK, as in the PDF.
        let (mut app, ctx) = new_app();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 50})).unwrap();
        std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).setup.bleed = [f64::NAN; 4];
        ok_with_sides(&mut app, &ctx, [9.0; 4]);
        assert!(short(&app), "{}", app.ui.status);
    }

    /// OK with a new mode converts the colors as File › Document Color Mode does, together with the
    /// dialog's other changes, in one undo step.
    #[test]
    fn ok_converts_the_color_mode_with_the_other_changes_in_one_undo_step() {
        let (mut app, ctx, id) = red_square();
        let (mut menu, _, menu_id) = red_square();
        menu.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        let steps = undo_steps(&app);
        color_tab(&mut app, &ctx, json!({"colorMode": "cmyk", "bleed": [9, 9, 9, 9]}));
        assert!(press_ok(&mut app, &ctx));
        let st = app.session.active().unwrap();
        assert_eq!((st.doc.color_mode, st.doc.setup.bleed), (ColorMode::Cmyk, [9.0; 4]));
        assert_eq!(fill(&app, id), fill(&menu, menu_id));
        assert!(matches!(fill(&app, id), Paint::Solid { color: Color::Cmyk { .. }, .. }), "{:?}", fill(&app, id));
        assert_eq!(undo_steps(&app), steps + 1);
        app.run("edit.undo", json!({})).unwrap();
        let st = app.session.active().unwrap();
        assert_eq!((st.doc.color_mode, st.doc.setup.bleed), (ColorMode::Rgb, [0.0; 4]));
        assert_eq!(fill(&app, id), Paint::solid(Color::from_hex("ff0000").unwrap()));
    }

    /// With Convert unchecked the mode changes and the colors keep their numbers.
    #[test]
    fn ok_without_convert_keeps_the_color_numbers() {
        let (mut app, ctx, id) = red_square();
        let before = fill(&app, id);
        let steps = undo_steps(&app);
        color_tab(&mut app, &ctx, json!({"colorMode": "cmyk", "convertColors": false}));
        assert!(press_ok(&mut app, &ctx));
        assert_eq!(app.session.active().unwrap().doc.color_mode, ColorMode::Cmyk);
        assert_eq!(fill(&app, id), before);
        assert_eq!(undo_steps(&app), steps + 1);
    }

    /// OK assigns the RGB profile picked, in one undo step.
    #[test]
    fn ok_assigns_the_rgb_profile() {
        let (mut app, ctx, _) = red_square();
        let working = cms::active_settings().rgb;
        let steps = undo_steps(&app);
        color_tab(&mut app, &ctx, json!({"rgbProfile": working}));
        assert!(press_ok(&mut app, &ctx));
        let st = app.session.active().unwrap();
        assert_eq!((st.doc.color_profiles.rgb.clone(), st.doc.color_profiles.cmyk.clone()), (Some(working), None));
        assert_eq!(undo_steps(&app), steps + 1);
    }

    /// With a list in Grid Colors that is not two colors, a cancelled picker leaves that list as it
    /// was, and Document Setup's OK still refuses it.
    #[test]
    fn grid_color_picker_cancel_keeps_a_short_list() {
        let (mut app, ctx) = transparency_tab();
        set(&app, &ctx, "gridColors", json!(["#ff0000"]));
        settle(&app, &ctx);
        // The Color Picker's Cancel: the request goes unanswered.
        app.dialogs().unwrap().with(|h| h.take_color_request());
        settle(&app, &ctx);
        assert_eq!(super::json_map(&fields(&app))["gridColors"], json!(["#ff0000"]));
        assert!(!press_ok(&mut app, &ctx));
        assert_eq!(app.session.active().unwrap().doc.setup.grid_colors, LIGHT.map(hex));
    }

    /// The grid preview starts under the Grid Size menu, where the tab's controls start, and is as high as the
    /// theme's medium sample.
    #[test]
    fn the_grid_preview_stands_under_the_grid_settings_at_the_sample_size() {
        let panel = setup_panel("Transparency");
        let preview = panel.rect_role("Transparency Grid", Role::IMAGE);
        let size = panel.rect_role("Grid Size", Role::COMBO_BOX);
        let side = craft::ui::runtime::env::Env::of_root(panel.ctx()).tokens.size.thumb.sample.md;
        assert!((preview.height() - side).abs() <= 1.0, "the preview {preview:?} is {side} high");
        assert!((preview.left() - size.left()).abs() <= 0.5, "the preview {preview:?} starts at Grid Size's menu {size:?}");
    }
}
