use serde_json::json;
use vectorcraft_doc::live::BlendSpineMode;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::blend::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        app.run("object.blend.createSpine", json!({"mode": "always"})).unwrap();
        for x in [10, 200] {
            app.run("shape.rectangle", json!({"x": x, "y": 30, "width": 30, "height": 30})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("object.blend.make", json!({})).unwrap();
        app.run("object.blend.options", json!({"spacing": "smooth", "orientation": "path", "easingType": "easeIn", "ramp": 50})).unwrap();
        app
    }

    #[test]
    fn canceled_dropdown_choices_leave_blend_options_and_defaults_unchanged() {
        for label in ["Spacing:", "Type:", "Create Spine:"] {
            let app = app();
            let original = app.session.active().unwrap().doc.clone();
            let revision = app.session.active().unwrap().revision;
            let undo = app.session.active().unwrap().history.undo.len();
            let prefs = serde_json::to_value(app.session.prefs.blend_options).unwrap();
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(400.0, 900.0));
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original, "canceling {label} keeps the blend");
                assert_eq!(state.revision, revision);
                assert_eq!(state.history.undo.len(), undo);
                assert_eq!(serde_json::to_value(app.session.prefs.blend_options).unwrap(), prefs);
            }
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            let info = panel.app().run("object.blend.info", json!({})).unwrap();
            if label == "Create Spine:" {
                assert_eq!(panel.app().session.prefs.blend_options.unwrap().create_spine, BlendSpineMode::Never);
                assert_eq!(panel.app().session.active().unwrap().doc, original);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            } else {
                assert_eq!(
                    if label == "Spacing:" { &info["spacing"] } else { &info["easingType"] },
                    if label == "Spacing:" { "steps" } else { "easeOut" }
                );
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, original);
            }
        }
    }

    #[test]
    fn canceled_step_and_distance_typing_leaves_the_blend_and_history_unchanged() {
        for (mode, label, key, typed, value) in [("steps", "Steps:", "steps", "12", 12.0), ("distance", "Distance:", "distance", "24 pt", 24.0)] {
            let mut app = app();
            app.run("object.blend.options", json!({"spacing": mode, "steps": 5, "distance": 10})).unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(400.0, 900.0));
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(typed);
            assert_eq!(panel.app().run("object.blend.info", json!({})).unwrap()[key], value, "the blend shows {label} as it is typed");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original, "canceling {label} keeps the blend");
                assert!(state.interaction.is_none(), "canceling {label} ends its preview");
                assert_eq!(state.history.undo.len(), undo);
            }
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            assert_eq!(panel.app().run("object.blend.info", json!({})).unwrap()[key], value);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }
}
