use vectorcraft_doc::VariableKind;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::variables::*;

mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/variables/tests.rs");

    fn type_in(panel: &mut crate::tests::panel_harness::Panel, label: &str, value: &str) {
        panel.click_role(label, craft::ui::contract::Role::TEXT_INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(value);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    }

    #[test]
    fn the_typed_variable_name_renames_the_opening_variable() {
        use crate::tests::panel_harness::Panel;

        let mut panel = Panel::new(app_with_variables(), crate::tests::picks::dialogs);
        assert!(open(&mut *panel.app(), "variable.rename", Some("Badge")));
        panel.frame();
        type_in(&mut panel, "Name", "Logo");
        panel.click("OK");
        panel.frame();

        let app = panel.app();
        assert_eq!(kind_of(&app, "Logo"), Some(VariableKind::Visibility), "the typed name applies to the highlighted variable");
        assert_eq!(kind_of(&app, "Badge"), None);
        assert_eq!(kind_of(&app, "Title"), Some(VariableKind::Text));
    }

    #[test]
    fn real_data_set_edits_keep_the_opening_row_and_preserve_cancel() {
        use crate::tests::panel_harness::Panel;
        use craft::behavior::Mixed;
        use craft::ui::contract::Role;

        let mut app = app_with_variables();
        app.run("dataset.new", json!({"name": "First", "values": {"Title": "Unchanged", "Badge": true}})).unwrap();
        app.run("dataset.new", json!({"name": "Second", "values": {"Title": "Original", "Badge": false}})).unwrap();
        app.run("dataset.select", json!({"name": "Second"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);

        assert!(open(&mut *panel.app(), "dataset.set", None));
        panel.frame();
        assert_eq!(panel.value_role("Title", Role::TEXT_INPUT).as_deref(), Some("Original"), "the editor displays the active row's text");
        assert_eq!(panel.toggled("Badge"), Some(Mixed::Same(false)));
        type_in(&mut panel, "Title", "Approved");
        panel.click_role("Badge", Role::CHECK_BOX);
        panel.click("OK");
        panel.frame();
        let accepted = panel.app().run("dataset.list", json!({})).unwrap();
        assert_eq!(accepted["datasets"][0]["values"]["Title"], json!({"text": "Unchanged"}));
        assert_eq!(accepted["datasets"][1]["values"]["Title"], json!({"text": "Approved"}));
        assert_eq!(accepted["datasets"][1]["values"]["Badge"], json!({"visible": true}));

        assert!(open(&mut *panel.app(), "dataset.set", None));
        panel.frame();
        type_in(&mut panel, "Title", "Discarded");
        panel.click("Cancel");
        panel.frame();
        assert_eq!(panel.app().run("dataset.list", json!({})).unwrap(), accepted);
    }
}
