use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::{testing::steps::unsaved::pump, unsaved::*};

mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    include!("../../ui-egui/src/tests/support/unsaved/tests.rs");

    /// Closing and quitting start on Save: the first focus is not on the answer that throws the changes away.
    #[test]
    fn the_question_starts_on_save() {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        for command in ["file.close", "app.quit"] {
            let mut app = app();
            new_doc(&mut app, true);
            let mut panel = Panel::new(app, crate::tests_picks::dialogs);
            panel.room(egui::vec2(800.0, 600.0));
            assert_eq!(panel.app().run(command, json!({})).unwrap(), json!({ "pending": KIND }), "{command}");
            for _ in 0..3 {
                panel.frame();
            }
            assert!(panel.shows("Don't Save") && panel.shows("Cancel"), "{command}");
            assert!(panel.focused("Save"), "{command}: Save has the focus first");
        }
    }
}
