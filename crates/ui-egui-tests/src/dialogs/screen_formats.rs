use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    include!("../../../ui-egui/src/tests/support/dialogs/screen_formats/tests.rs");

    /// "Formats:" stands on the line of the platform buttons after it.
    #[test]
    fn the_formats_label_is_centered_on_its_buttons() {
        let panel = export_panel();
        let (label, button) = (panel.painted("Formats:")[0], panel.rect_role("iOS", Role::BUTTON));
        assert!((label.center().y - button.center().y).abs() <= 1.5, "the label {label:?}, the button {button:?}");
    }
}
