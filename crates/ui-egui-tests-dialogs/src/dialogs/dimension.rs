use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::dimension::*;

mod tests {
    use super::*;

    #[test]
    fn canceled_properties_choices_preserve_the_dimension_and_undo_history() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        for name in ["Units", "Precision", "Arrow Style"] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let id = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0]})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let revision = app.session.active().unwrap().revision;
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, properties_section);
            panel.room(egui::vec2(600.0, 1000.0));
            panel.click_role(name, Role::COMBO_BOX);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original);
                assert_eq!(state.revision, revision);
                assert_eq!(state.history.undo.len(), undo);
            }
            panel.click_role(name, Role::COMBO_BOX);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            assert_ne!(panel.app().session.active().unwrap().doc, original, "an accepted {name} choice changes the dimension");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }
}
