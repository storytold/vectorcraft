//! The Color Wheel panel's Show Opacity row drawn headless through the `Fixture`: the setting and
//! `ui.colorWheel`, the slider on a fill, a gradient stop and a freeform point, the keys, screen
//! readers, the percent field and the gray row.

use serde_json::json;

use super::color_wheel::Settings;

/// A value this build does not read keeps the rest of the preferences and reads as the default.
#[test]
fn saved_settings_read_leniently() {
    let mut saved = serde_json::to_value(crate::UiState::default()).unwrap();
    saved["color_panel"] = json!({"rgbPercent": true});
    for bad in [json!("box"), json!({"opacity": "yes"}), json!(7)] {
        saved["color_wheel"] = bad.clone();
        let ui: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(ui.color_wheel, Settings::default(), "{bad}");
        assert!(ui.color_panel.rgb_percent, "{bad}");
    }
    saved["color_wheel"] = json!({"opacity": true, "later": 1});
    let ui: crate::UiState = serde_json::from_value(saved).unwrap();
    assert!(ui.color_wheel.opacity);
}
