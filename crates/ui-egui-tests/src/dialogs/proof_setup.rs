use serde_json::json;

pub(crate) use vectorcraft_ui_egui::dialogs::proof_setup::*;

mod tests {
    use super::*;

    /// A saved setup whose name ends in an ellipsis still loads when its menu item is chosen.
    #[test]
    fn a_saved_setup_named_with_an_ellipsis_loads() {
        let p = json!({ "path": "Press….vcproof" });
        assert_eq!(crate::menus::click_target("Press…", LOAD, &p), (LOAD.to_string(), p.clone()));
    }
}
