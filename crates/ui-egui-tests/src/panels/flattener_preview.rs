use egui::vec2;
use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::flattener_preview::*;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/flattener_preview/tests.rs");

    #[test]
    fn the_flattener_selectors_and_preview_fit_a_narrow_dock() {
        use craft::ui::contract::Role;

        let mut panel = crate::tests::panel_harness::Panel::new(app(), show);
        let width = 100.0;
        panel.room(vec2(width, 520.0)).frame();
        panel.frame();
        for name in ["Highlight", "Overprints", "Preset:"] {
            let rect = panel.rect_role(name, Role::COMBO_BOX);
            assert!(rect.left() >= 0.0 && rect.right() <= width, "{name} overflows the dock at {rect:?}");
        }
        let pane = panel.rect("Flattener Preview");
        assert!(pane.left() >= 0.0 && pane.right() <= width, "preview overflows the dock at {pane:?}");
    }

    #[test]
    fn the_flattener_selectors_keep_their_caption_rows_when_the_panel_is_wide() {
        use craft::ui::contract::Role;

        let mut panel = crate::tests::panel_harness::Panel::new(app(), show);
        panel.room(vec2(440.0, 600.0)).frame();
        panel.frame();
        for (caption, role, picker) in
            [("Refresh", Role::BUTTON, "Highlight"), ("Overprints:", Role::LABEL, "Overprints"), ("Preset:", Role::LABEL, "Preset:")]
        {
            let row = panel.rect_role(caption, role);
            let field = panel.rect_role(picker, Role::COMBO_BOX);
            assert!(field.left() >= row.right() && field.center().y >= row.top() && field.center().y <= row.bottom(), "{picker} is below {caption}");
        }
    }
}
