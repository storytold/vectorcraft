use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    #[test]
    fn saved_presets_persist_with_the_ui_state_and_preferences_still_apply() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("flattener.presets.save", json!({"name": "Kept", "lineArtPpi": 600})).unwrap();
        // Preferences OK with saved presets around (they aren't preference fields).
        app.run("edit.preferences", json!({})).unwrap();
        crate::prefs_dialog::confirm(&mut app).unwrap();
        crate::prefs_dialog::snapshot(&mut app);
        let saved = serde_json::to_vec(&app.ui).unwrap();
        let mut back = VectorcraftApp::new(Session::new(), Default::default());
        back.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
        crate::prefs_dialog::restore(&mut back);
        assert_eq!(back.session.prefs.flattener_presets, app.session.prefs.flattener_presets);
        assert_eq!(back.session.flatten_options(&json!({"preset": "Kept"})).unwrap().line_art_ppi, 600.0);
    }
}
