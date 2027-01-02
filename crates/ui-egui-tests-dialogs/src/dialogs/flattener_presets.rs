use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use craft::host::PickKind;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    use crate::tests::panel_harness::Panel;

    /// Transparency Flattener Presets on the saved preset "Kept", in a window of `size`.
    fn manager(size: egui::Vec2) -> Panel {
        let app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.exact_window(size);
        panel.app().run("flattener.presets.save", json!({"name": "Kept", "lineArtPpi": 600})).unwrap();
        panel.app().run("ui.flattenerPresetsDialog", json!({"selected": "Kept"})).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        panel
    }

    /// Whether all of the check box `name` can be seen.
    fn is_whole(panel: &Panel, name: &str) -> bool {
        let whole = panel.rect_role(name, Role::CHECK_BOX);
        panel.seen_rect_role(name, Role::CHECK_BOX).is_some_and(|seen| (seen.size() - whole.size()).length() < 1.0)
    }

    /// A manager's details stand beside the list and under it in a narrow window, and in a short one the dialog
    /// scrolls to them.
    #[test]
    fn the_details_go_under_the_list_in_a_narrow_window() {
        let last = "Preserve Overprints and Spot Colors";
        for (width, beside) in [(1200.0, true), (420.0, false)] {
            let panel = manager(egui::vec2(width, 1200.0));
            let list = panel.rect_role("Presets", Role::LIST);
            let name = panel.rect_role("Name", Role::TEXT_INPUT);
            assert!(is_whole(&panel, last), "a window {width} wide");
            assert_eq!(name.left() >= list.right(), beside, "a window {width} wide: {list:?} {name:?}");
            assert_eq!(name.top() >= list.bottom(), !beside, "a window {width} wide: {list:?} {name:?}");
        }

        let mut panel = manager(egui::vec2(420.0, 360.0));
        assert!(!is_whole(&panel, last), "the option is below the short window");
        panel.reveal(last);
        panel.frame();
        assert!(is_whole(&panel, last), "the dialog scrolls to the option");
    }

    /// The buttons under a manager's list go on in a second line in a narrow window, and work there.
    #[test]
    fn the_last_button_wraps_and_exports_in_a_narrow_window() {
        for command in ["ui.printPresetsDialog", "ui.perspectivePresetsDialog"] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            let picker = crate::tests::picks::scripted(&mut app);
            app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.exact_window(egui::vec2(420.0, 1200.0));
            panel.app().run(command, json!({})).unwrap();
            for _ in 0..4 {
                panel.frame();
            }
            let (first, last) = (panel.rect_role("New…", Role::BUTTON), panel.rect_role("Export…", Role::BUTTON));
            assert!(last.top() >= first.bottom(), "{command}: {first:?} {last:?}");
            panel.click_role("Export…", Role::BUTTON);
            panel.frame();
            let kinds: Vec<PickKind> = picker.requests().into_iter().map(|request| request.kind).collect();
            assert_eq!(kinds, [PickKind::Save], "{command}");
        }
    }

    #[test]
    fn saved_presets_persist_with_the_ui_state_and_preferences_still_apply() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("flattener.presets.save", json!({"name": "Kept", "lineArtPpi": 600})).unwrap();
        // Preferences OK with saved presets around (they aren't preference fields).
        app.run("edit.preferences", json!({})).unwrap();
        crate::prefs_dialog::confirm(&mut app).unwrap();
        crate::prefs_dialog::snapshot(&mut app);
        let saved = serde_json::to_vec(&app.ui).unwrap();
        let mut back = VectorcraftApp::new(Session::new(), Default::default());
        *back.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
        crate::prefs_dialog::restore(&mut back);
        assert_eq!(back.session.prefs.flattener_presets, app.session.prefs.flattener_presets);
        assert_eq!(back.session.flatten_options(&json!({"preset": "Kept"})).unwrap().line_art_ppi, 600.0);
    }
}
