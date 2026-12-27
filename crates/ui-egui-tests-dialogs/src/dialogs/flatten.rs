use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    /// The row menu in the open preset list renames and deletes a saved preset.
    #[test]
    fn the_preset_list_renames_and_deletes_a_saved_preset() {
        for (command, left) in [("Rename…", vec![("Proofs", 30.0)]), ("Delete", vec![])] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap();
            app.run("flattener.presets.save", json!({"name": "Thirty", "balance": 30})).unwrap();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(900.0, 800.0));
            panel.app().run("ui.flattenTransparencyDialog", json!({})).unwrap();
            panel.frame();
            panel.click("Preset");
            panel.secondary_click("Thirty");
            panel.click_menu_item(command);
            if command == "Rename…" {
                panel.key(egui::Key::A, egui::Modifiers::COMMAND);
                panel.type_text("Proofs");
                panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            }
            panel.frame();
            let app = panel.app();
            let saved = &app.session.prefs.flattener_presets;
            let saved: Vec<_> = saved.iter().map(|p| (p.name.as_str(), p.options.balance)).collect();
            assert_eq!(saved, left, "{command} reaches the saved presets and keeps their options");
        }
    }
}
