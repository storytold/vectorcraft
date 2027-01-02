use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::state::UiState;

include!("../../../../ui-egui/src/tests/support/custom_toolbars/items/tests.rs");

/// A toolbar saved with a Select Slices or Highlight Variable button loads without the button and
/// its label, and keeps its other buttons in order.
#[test]
fn a_saved_button_that_cleared_a_choice_is_dropped() {
    let mut app = app();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let held = ["object.group", "object.slice.select", "no.such", "variable.highlight", "object.lock"];
    let labels = json!({"object.slice.select": "Slices", "object.lock": "Keep"});
    saved["custom_toolbars"] = json!([{"id": 1, "name": "Mine", "slots": [["pen"]], "commands": held, "labels": labels}]);
    *app.ui = serde_json::from_value::<UiState>(saved).unwrap().sanitized();
    assert_eq!(commands(&app), ["object.group", "no.such", "object.lock"]);
    assert_eq!(app.ui.custom_toolbars[0].labels, [("object.lock".to_string(), "Keep".to_string())].into());
}
