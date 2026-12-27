use crate::panels::artboards;
use craft::behavior::Mixed;
use egui::Ui;
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../../ui-egui/src/tests/support/panels/properties/artboard_sections/tests.rs");

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        crate::panels::properties::show(app, ui);
        crate::tests::picks::dialogs(app, ui);
    }

    #[test]
    fn artboard_name_keyboard_drafts_cancel_or_commit_once() {
        for commit in [egui::Key::Enter, egui::Key::Tab] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3, "colorMode": "rgb"})).unwrap();
            app.select_tool("artboard");
            artboards::select(&mut app, 0);
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 900.0));
            assert_eq!(artboards::picked(&panel.app(), 3), vec![0]);
            let original = panel.app().session.active().unwrap().doc.clone();
            let revision = panel.app().session.active().unwrap().revision;
            let undo = panel.app().session.active().unwrap().history.undo.len();
            let name = panel.value_role("Name", Role::TEXT_INPUT);

            panel.click_role("Name", Role::TEXT_INPUT);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("Discarded name");
            assert_eq!(panel.value_role("Name", Role::TEXT_INPUT).as_deref(), Some("Discarded name"));
            assert_eq!(panel.app().session.active().unwrap().doc, original, "typing only changes the field's draft");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            assert_eq!(panel.value_role("Name", Role::TEXT_INPUT), name);
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(panel.app().session.active().unwrap().revision, revision);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

            panel.click_role("Name", Role::TEXT_INPUT);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("Renamed board");
            panel.key(commit, egui::Modifiers::NONE);
            let renamed = panel.app().session.active().unwrap().doc.clone();
            assert_eq!(renamed.artboards[0].name, "Renamed board");
            assert_eq!(&renamed.artboards[1..], &original.artboards[1..], "other artboards retain their names and properties");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            panel.frame();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }

    /// Proposing a Fill changes neither the backgrounds nor history. A committed choice applies
    /// once to the selected artboards; Color Picker likewise opens only after a committed pick.
    #[test]
    fn artboard_fill_keyboard_proposals_wait_for_a_committed_choice() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3, "colorMode": "rgb"})).unwrap();
        app.select_tool("artboard");
        artboards::select(&mut app, 0);
        app.session.set_tool_option("selected", &json!([0, 2]));
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        assert_eq!(artboards::picked(&panel.app(), 3), vec![0, 2]);
        let original = panel.app().session.active().unwrap().doc.clone();
        let revision = panel.app().session.active().unwrap().revision;
        let undo = panel.app().session.active().unwrap().history.undo.len();
        let fill = panel.value_role("Fill", Role::COMBO_BOX);
        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc, original, "a White proposal does not edit the backgrounds");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc, original);
        assert_eq!(panel.app().session.active().unwrap().revision, revision);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        assert_eq!(panel.value_role("Fill", Role::COMBO_BOX), fill);

        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            panel.app().session.active().unwrap().doc.artboards.iter().map(|artboard| artboard.color).collect::<Vec<_>>(),
            vec![Some(Color::WHITE), None, Some(Color::WHITE)]
        );
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().doc, original);

        let color_picker_open =
            |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.get::<craft::color_ui::ui::ColorPickerDialog>().is_some());
        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        assert!(!color_picker_open(&panel), "a Color Picker proposal does not launch a dialog");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!color_picker_open(&panel));
        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(color_picker_open(&panel));
        panel.click("Cancel");
        assert!(!color_picker_open(&panel));
        assert_eq!(panel.app().session.active().unwrap().doc, original);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }

    const RATIO: &str = "Video Ruler Pixel Aspect Ratio:";

    fn undo_steps(panel: &Panel) -> usize {
        panel.app().session.active().unwrap().history.undo.len()
    }

    /// A display mark goes to the selected artboards in one undo step.
    #[test]
    fn a_display_mark_goes_to_the_selected_artboards_in_one_undo_step() {
        let mut panel = Panel::new(three_boards(&[0, 2]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        assert_eq!(panel.toggled("Show Center Mark"), Some(Mixed::Same(false)));
        for (at, name) in ["Show Center Mark", "Show Cross Hairs", "Show Video Safe Areas"].into_iter().enumerate() {
            panel.click(name);
            assert_eq!(undo_steps(&panel), undo + at + 1, "{name} is one undo step");
            assert_eq!(panel.toggled(name), Some(Mixed::Same(true)), "{name}");
        }
        let marks: Vec<_> = doc(&panel).artboards.iter().map(|a| (a.show_center_mark, a.show_cross_hairs, a.show_video_safe_areas)).collect();
        assert_eq!(marks, [(true, true, true), (false, false, false), (true, true, true)]);
        for _ in 0..3 {
            panel.app().run("edit.undo", json!({})).unwrap();
        }
        panel.frame();
        assert_eq!(doc(&panel), original);
        assert_eq!(panel.toggled("Show Center Mark"), Some(Mixed::Same(false)), "the check box follows Undo");
    }

    /// Settings that differ between the selected artboards show as mixed. A click on a mixed mark turns it on for all of
    /// them and changes no other setting; the active artboard's own ratio, typed, goes to all of them.
    #[test]
    fn settings_that_differ_show_as_mixed_and_a_change_makes_them_agree() {
        let mut app = three_boards(&[0, 2]);
        app.run("artboard.setProps", json!({"index": 2, "showCrossHairs": true, "videoRulerPixelAspectRatio": 1.5})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        assert_eq!(panel.toggled("Show Cross Hairs"), Some(Mixed::Mixed));
        assert_eq!(panel.toggled("Show Center Mark"), Some(Mixed::Same(false)));
        assert_eq!(panel.numeric_role(RATIO, Role::SPIN_BUTTON).and_then(|number| number.value), None, "the ratios differ");
        panel.click("Show Cross Hairs");
        let settings = |panel: &Panel| {
            doc(panel).artboards.iter().map(|a| (a.show_center_mark, a.show_cross_hairs, a.video_ruler_pixel_aspect_ratio)).collect::<Vec<_>>()
        };
        assert_eq!(settings(&panel), [(false, true, 1.0), (false, false, 1.0), (false, true, 1.5)]);
        let undo = undo_steps(&panel);
        panel.click_role(RATIO, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("1");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(settings(&panel), [(false, true, 1.0), (false, false, 1.0), (false, true, 1.0)]);
        assert_eq!(undo_steps(&panel), undo + 1);
    }

    /// The ratio waits for Enter, Escape drops it, and Enter on the value shown adds no undo step.
    #[test]
    fn the_video_ruler_ratio_commits_once_for_the_selected_artboards() {
        let mut panel = Panel::new(three_boards(&[0, 2]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let typed = crate::tests::regional_text("1.75");
        for key in [egui::Key::Escape, egui::Key::Enter] {
            panel.click_role(RATIO, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(&typed);
            assert_eq!(doc(&panel), original, "a typed ratio is a draft");
            panel.key(key, egui::Modifiers::NONE);
            if key == egui::Key::Escape {
                assert_eq!(doc(&panel), original);
                assert_eq!(undo_steps(&panel), undo);
            }
        }
        let ratios = |panel: &Panel| doc(panel).artboards.iter().map(|a| a.video_ruler_pixel_aspect_ratio).collect::<Vec<_>>();
        assert_eq!(ratios(&panel), [1.75, 1.0, 1.75]);
        assert_eq!(undo_steps(&panel), undo + 1);

        panel.click_role(RATIO, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&typed);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(undo_steps(&panel), undo + 1, "the value shown adds no undo step");
    }

    #[test]
    fn clicking_a_mark_also_commits_the_typed_ratio() {
        let mut panel = Panel::new(three_boards(&[0, 2]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let settings =
            |panel: &Panel| doc(panel).artboards.iter().map(|a| (a.video_ruler_pixel_aspect_ratio, a.show_cross_hairs)).collect::<Vec<_>>();
        panel.click_role(RATIO, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&crate::tests::regional_text("1.75"));
        assert_eq!(doc(&panel), original);

        // The press commits the ratio. The release toggles the check box.
        panel.click("Show Cross Hairs");
        assert_eq!(settings(&panel), [(1.75, true), (1.0, false), (1.75, true)]);
        assert_eq!(undo_steps(&panel), undo + 2);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(settings(&panel), [(1.75, false), (1.0, false), (1.75, false)]);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(doc(&panel), original);
    }

    /// A ratio typed for the selected artboards is dropped when another becomes active or joins the selection, or when
    /// another document or the reverted one takes the panel.
    #[test]
    fn a_ratio_typed_before_the_selected_artboards_change_does_not_reach_another() {
        type Change = fn(&mut VectorcraftApp);
        let changes: [(&str, Change); 4] = [
            ("another artboard became active", |app| artboards::select(app, 1)),
            ("another artboard was selected too", |app| {
                app.session.set_tool_option("selected", &json!([0, 1]));
            }),
            ("File Revert", |app| {
                let uid = app.session.active().unwrap().uid;
                app.session.document_mut(uid).unwrap().reverts += 1;
            }),
            ("another document became active", |app| {
                app.run("document.activate", json!({"index": 0})).unwrap();
            }),
        ];
        let ratios = |panel: &Panel| -> Vec<f64> {
            let app = panel.app();
            app.session.documents().iter().flat_map(|st| st.doc.artboards.iter().map(|a| a.video_ruler_pixel_aspect_ratio)).collect()
        };
        let typed = crate::tests::regional_text("1.75");
        for (what, change) in changes {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            for _ in 0..2 {
                app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
            }
            app.select_tool("artboard");
            artboards::select(&mut app, 0);
            let original_document = app.session.active_index().unwrap();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 900.0));
            let shown_ratio = panel.value_role(RATIO, Role::SPIN_BUTTON);
            panel.click_role(RATIO, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(&typed);
            assert!(panel.shows_value(&typed), "the field holds the draft");
            change(&mut panel.app());
            panel.frame();
            assert_eq!(panel.value_role(RATIO, Role::SPIN_BUTTON), shown_ratio, "{what}: the ratio field drops the draft");
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            if panel.app().session.active_index() != Some(original_document) {
                panel.app().run("document.activate", json!({"index": original_document})).unwrap();
                panel.frame();
                assert_eq!(panel.value_role(RATIO, Role::SPIN_BUTTON), shown_ratio, "the draft stays gone upon returning to the original document");
            }
            assert_eq!(ratios(&panel), [1.0; 4], "{what}");
        }
    }

    /// The Global check boxes set the application preferences without an undo step, and follow a change made elsewhere.
    #[test]
    fn the_global_check_boxes_set_the_preferences() {
        let mut panel = Panel::new(three_boards(&[0]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let prefs = |panel: &Panel| {
            let app = panel.app();
            (app.session.prefs.fade_region_outside_artboard, app.session.prefs.artboard_update_while_dragging)
        };
        assert_eq!(prefs(&panel), (true, true));
        panel.click("Fade Region Outside Artboard");
        assert_eq!(prefs(&panel), (false, true));
        panel.click("Update While Dragging");
        assert_eq!(prefs(&panel), (false, false));
        assert_eq!(doc(&panel), original);
        assert_eq!(undo_steps(&panel), undo);
        panel.app().run("prefs.set", json!({"values": {"fadeRegionOutsideArtboard": true}})).unwrap();
        panel.frame();
        assert_eq!(panel.toggled("Fade Region Outside Artboard"), Some(Mixed::Same(true)));
        assert_eq!(panel.toggled("Update While Dragging"), Some(Mixed::Same(false)));
    }

    /// Include Locked and Hidden, between Move and Scale Artwork with Artboard, sets the preference without an undo step
    /// and follows a change made elsewhere. It works while either of the two is on. While both are off it is dimmed and
    /// its description gives the reason.
    #[test]
    fn include_locked_and_hidden_sets_the_preference_while_the_art_moves_or_scales() {
        let name = "Include Locked and Hidden";
        let mut panel = Panel::new(three_boards(&[0]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let on = |panel: &Panel| panel.app().session.prefs.move_locked_with_artboard;
        let [before, own, after] = ["Move Artwork with Artboard", name, "Scale Artwork with Artboard"].map(|n| panel.rect(n));
        assert!(before.bottom() <= own.top() + 0.5 && own.bottom() <= after.top() + 0.5, "{before:?} {own:?} {after:?}");
        assert_eq!(panel.toggled(name), Some(Mixed::Same(false)));
        panel.click(name);
        assert!(on(&panel));
        assert_eq!(panel.toggled(name), Some(Mixed::Same(true)));
        assert_eq!(doc(&panel), original);
        assert_eq!(undo_steps(&panel), undo);
        panel.app().run("prefs.set", json!({"key": "moveLockedWithArtboard", "value": false})).unwrap();
        panel.frame();
        assert_eq!(panel.toggled(name), Some(Mixed::Same(false)), "the box follows a change made elsewhere");

        let reason = "Turn on Move Artwork with Artboard or Scale Artwork with Artboard to use this option.";
        for (moves, scales) in [(true, false), (true, true), (false, true), (false, false)] {
            for (key, value) in [("moveArt", moves), ("scaleArt", scales)] {
                panel.app().run("tool.setOption", json!({"key": key, "value": value})).unwrap();
            }
            panel.frame();
            let (works, was) = (moves || scales, on(&panel));
            assert_eq!(panel.enabled(name), works, "move {moves}, scale {scales}");
            assert_eq!(panel.description(name).as_deref() == Some(reason), !works, "move {moves}, scale {scales}");
            panel.click(name);
            assert_eq!(on(&panel) != was, works, "a click with move {moves}, scale {scales}");
        }
    }

    /// The Convert to Artboards Offset under Global shows the preference in the General unit. A typed length is a draft
    /// until Enter, which sets the preference without an undo step, and the next Convert to Artboards uses it.
    #[test]
    fn the_convert_to_artboards_offset_sets_the_preference_in_the_general_unit() {
        const OFFSET: &str = "Convert to Artboards Offset:";
        let mut app = three_boards(&[0]);
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        let undo = undo_steps(&panel);
        let offset = |panel: &Panel| panel.app().session.prefs.convert_to_artboards_offset;
        assert!(panel.value_role(OFFSET, Role::SPIN_BUTTON).unwrap().ends_with("mm"));
        for (key, points) in [(egui::Key::Escape, 0.0), (egui::Key::Enter, -72.0)] {
            panel.click_role(OFFSET, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(&crate::tests::regional_text("-25.4"));
            assert_eq!(offset(&panel), 0.0, "a typed offset is a draft");
            panel.key(key, egui::Modifiers::NONE);
            assert!((offset(&panel) - points).abs() < 1e-6, "{key:?}: {}", offset(&panel));
        }
        assert_eq!(undo_steps(&panel), undo);

        // A draft typed in one unit is dropped, not read in another, when the unit changes.
        panel.click_role(OFFSET, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("10");
        panel.app().run("document.setUnits", json!({"units": "Inches"})).unwrap();
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!((offset(&panel) + 72.0).abs() < 1e-6, "{}", offset(&panel));

        panel.app().run("shape.rectangle", json!({"x": 0, "y": 300, "width": 200, "height": 180})).unwrap();
        panel.app().run("artboard.convertToArtboards", json!({})).unwrap();
        let board = doc(&panel).artboards.last().unwrap().rect;
        assert!((board.width() - 56.0).abs() < 1e-6 && (board.height() - 36.0).abs() < 1e-6, "{board:?}");
    }

    /// The Preset menu fits each selected artboard to the art on it, and the active one to the selected art.
    #[test]
    fn the_preset_menu_fits_artboards_to_art() {
        let mut app = three_boards(&[0]);
        let art = |app: &mut VectorcraftApp, x: f64| {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap();
            app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
        };
        art(&mut app, 10.0);
        let third = app.session.active().unwrap().doc.artboards[2].rect;
        art(&mut app, third.x0 + 5.0);
        app.session.execute("select.none", &json!({})).unwrap();
        app.session.set_tool_option("selected", &json!([0, 2]));
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        panel.click("Custom");
        assert!(!panel.menu_item_enabled("Fit to Selected Art"), "nothing is selected");
        panel.click_menu_item("Fit to Artwork Bounds");
        let rect = craft_geom::Rect::new;
        let boards = |panel: &Panel| doc(panel).artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
        let (first, last) = (rect(10.0, 10.0, 40.0, 30.0), rect(third.x0 + 5.0, 10.0, third.x0 + 35.0, 30.0));
        assert_eq!(boards(&panel), [first, original.artboards[1].rect, last]);
        assert_eq!(undo_steps(&panel), undo + 1);

        panel.app().session.execute("select.all", &json!({})).unwrap();
        artboards::select(&mut panel.app(), 1);
        panel.frame();
        panel.click("Custom");
        panel.click_menu_item("Fit to Selected Art");
        assert_eq!(boards(&panel), [first, first.union(last), last], "only the active artboard fits the selection");
    }

    /// A fit the engine refuses changes nothing, and the status bar says why: no artwork for Fit to Artwork Bounds, and
    /// a locked active artboard for Fit to Selected Art.
    #[test]
    fn a_refused_fit_reports_the_reason() {
        for (item, reason) in [("Fit to Artwork Bounds", "no artwork"), ("Fit to Selected Art", "locked")] {
            let mut app = three_boards(&[0]);
            if reason == "locked" {
                // On the second artboard: locking the first deselects the art on it.
                let x = app.session.active().unwrap().doc.artboards[1].rect.x0 + 10.0;
                app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap();
                app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
            }
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 900.0));
            let (original, undo) = (doc(&panel), undo_steps(&panel));
            panel.app().ui.status.clear();
            panel.click("Custom");
            panel.click_menu_item(item);
            assert_eq!(doc(&panel), original, "{item}");
            assert_eq!(undo_steps(&panel), undo, "{item}");
            assert!(panel.app().ui.status.contains(reason), "{item}: {}", panel.app().ui.status);
        }
    }

    #[test]
    fn a_refused_orientation_change_reports_the_reason() {
        let mut app = three_boards(&[0]);
        app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        panel.app().ui.status.clear();
        panel.click("Portrait");
        assert_eq!(doc(&panel), original);
        assert_eq!(undo_steps(&panel), undo);
        assert!(panel.app().ui.status.contains("locked"), "{}", panel.app().ui.status);
    }

    /// At the narrowest panel, at 1 and 2 pixels per point (UI Scaling 100% and 200% on a standard display), every label
    /// is whole, the controls stay in the panel and the rows run down it in the dialog's order.
    #[test]
    fn the_artboard_options_fit_the_narrowest_panel() {
        let width = crate::panel_docking::PANEL_MIN_WIDTH;
        for scale in [1.0, 2.0] {
            let mut panel = Panel::new(three_boards(&[0]), draw);
            panel.room(egui::vec2(width, 1200.0));
            panel.paint_at(scale);
            let checks = ["Show Center Mark", "Show Cross Hairs", "Show Video Safe Areas"];
            let global = ["Fade Region Outside Artboard", "Update While Dragging"];
            let art = ["Move Artwork with Artboard", "Include Locked and Hidden", "Scale Artwork with Artboard"];
            panel.assert_whole(&art, width);
            panel.assert_whole(&checks, width);
            panel.assert_whole(&global, width);
            panel.assert_whole(&["Guide Label:", RATIO], width);
            let mut rows: Vec<_> = art.iter().chain(&checks).map(|name| (*name, panel.rect_role(name, Role::CHECK_BOX))).collect();
            rows.push((RATIO, panel.rect_role(RATIO, Role::SPIN_BUTTON)));
            rows.extend(global.iter().map(|name| (*name, panel.rect_role(name, Role::CHECK_BOX))));
            for (name, rect) in &rows {
                assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{name} at scale {scale} stays in the panel: {rect:?}");
            }
            for pair in rows.windows(2) {
                assert!(pair[0].1.bottom() <= pair[1].1.top() + 0.5, "at scale {scale} the rows do not overlap: {pair:?}");
            }
        }
    }
}
