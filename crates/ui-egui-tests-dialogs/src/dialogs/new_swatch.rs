use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::new_swatch::*;

mod tests {
    use craft::ui::dialog::dialog_id;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/new_swatch/tests.rs");

    #[test]
    fn a_tint_opens_as_a_named_tint_swatch() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        open(&mut app, false, false, None).unwrap();
        ok(&mut app, &ctx);
        let w = app.session.doc().unwrap().doc.swatch("Ink 40%").cloned().unwrap();
        assert_eq!(w.tint_of(), Some(("Ink", 0.4)));
    }

    #[test]
    fn the_library_list_follows_the_check_box() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app(), false, false, None).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.shows("Add To My Library"));
        assert!(!panel.enabled_role("Library", Role::COMBO_BOX), "off until the box is checked");
        assert!(!panel.shows("Library Name"), "an existing library is picked");

        panel.click("Add To My Library");
        panel.frame();
        assert!(panel.enabled_role("Library", Role::COMBO_BOX));
        panel.click_role("Library", Role::COMBO_BOX);
        // Create New Library ends the list.
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        assert!(panel.enabled_role("Library Name", Role::TEXT_INPUT));
        panel.click("OK");
        panel.frame();
        panel.frame();
        let app = panel.app();
        let name = app.session.doc().unwrap().doc.swatches.last().unwrap().name.clone();
        assert_eq!(library_items(&app, "My Library"), [name]);
        assert_eq!(library_items(&app, "Brand"), Vec::<String>::new());
    }
}
