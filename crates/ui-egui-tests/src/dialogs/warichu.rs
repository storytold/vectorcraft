use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) mod driver {
    include!("../../../ui-egui/src/tests/support/dialogs/warichu/driver.rs");
}

mod tests {
    use super::driver;
    use super::*;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/dialogs/warichu/tests.rs");

    /// The Line Breaking Options fields step like Lines: a click and the Up Arrow key on the field,
    /// then OK, set the next whole number.
    #[test]
    fn warichu_line_breaking_options_step_on_ok() {
        let (app, id) = app();
        let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        panel.app().run("ui.warichuSettings", json!({})).unwrap();
        driver::step_number_and_ok(&mut panel, "Characters After Break");
        assert_eq!(breaks(&panel.app(), id), [(1, 2)]);
    }
}
