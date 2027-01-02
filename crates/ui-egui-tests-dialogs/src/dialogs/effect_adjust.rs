use egui::Ui;

mod tests {
    use super::*;
    use egui::{Key, Modifiers};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    #[test]
    fn brightness_slider_escape_restores_hosted_fields_and_the_live_effect() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use serde_json::json;
        use vectorcraft_doc::NodeId;

        fn draw(app: &mut crate::VectorcraftApp, ui: &mut Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            super::super::host::pump(app, ui.ctx());
        }

        fn brightness(app: &crate::VectorcraftApp, id: NodeId) -> f64 {
            app.session
                .active()
                .unwrap()
                .doc
                .node(id)
                .unwrap()
                .appearance
                .effects
                .iter()
                .find(|effect| effect.id == "adjust.brightnessContrast")
                .unwrap()
                .params["brightness"]
                .as_f64()
                .unwrap()
        }

        let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let original = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 600.0));
        panel.app().run("effect.dialog", json!({"effect": "adjust.brightnessContrast", "item": null})).unwrap();
        panel.frame();
        let dialog = panel.app().effect_dialog_id().unwrap();
        assert_eq!(brightness(&panel.app(), id), 0.0, "the default live effect starts at zero brightness");
        panel.drag_hold_role("Brightness", Role::SLIDER, egui::vec2(35.0, 0.0));
        let proposed = brightness(&panel.app(), id);
        assert_ne!(proposed, 0.0, "dragging updates the live preview");
        assert_eq!(super::super::tests_warp::json_fields(&panel.app(), dialog)["brightness"], proposed);
        panel.key(Key::Escape, Modifiers::NONE);
        panel.release();
        assert_eq!(super::super::tests_warp::json_fields(&panel.app(), dialog)["brightness"], 0.0);
        assert_eq!(brightness(&panel.app(), id), 0.0, "Escape restores the previous preview");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

        panel.click_role("Brightness", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("25");
        panel.key(Key::Enter, Modifiers::NONE);
        assert!(panel.app().effect_dialog_id().is_none(), "Enter confirms the valid brightness and closes the dialog");
        assert_eq!(brightness(&panel.app(), id), 25.0);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, original);
    }
}
