use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::actions::*;

mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::{BUTTON_MODE, START_RECORDING, STOP_RECORDING};
    use crate::{UiState, VectorcraftApp};

    #[test]
    fn button_mode_switches_the_view_and_is_kept_with_the_preferences() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        assert!(!app.ui.actions_panel.settings.button_mode);
        assert_eq!(app.run(BUTTON_MODE, json!({})).unwrap(), json!({"enabled": true}));
        assert!(app.ui.actions_panel.settings.button_mode);
        // The saved key stays a bool, as earlier versions wrote it.
        let saved = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(saved["action_button_mode"], json!(true));
        let read: UiState = serde_json::from_value(saved.clone()).unwrap();
        assert!(read.actions_panel.settings.button_mode);
        // Preferences saved before the key existed read as off.
        let mut older = saved;
        older.as_object_mut().unwrap().remove("action_button_mode");
        assert!(!serde_json::from_value::<UiState>(older).unwrap().actions_panel.settings.button_mode);
        // Turning it on is refused while an action records, and the view stays.
        app.run(BUTTON_MODE, json!({"enabled": false})).unwrap();
        app.run(START_RECORDING, json!({})).unwrap();
        assert!(app.run(BUTTON_MODE, json!({"enabled": true})).is_err());
        assert!(!app.ui.actions_panel.settings.button_mode);
        app.run(STOP_RECORDING, json!({})).unwrap();
    }
}

mod tests_files;
mod tests_keys;
mod tests_playback;
mod tests_recorded;
mod tests_stops;
pub(crate) mod tests_support;
