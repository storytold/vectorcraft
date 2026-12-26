//! The Contextual Task Bar's offer for each kind of selection and tool, and what its controls do.
//! The offer rule is asserted on `task_bar::offered`, in three tables (selection kinds, type, tools);
//! the controls are driven by name through the framework's `Fixture`: open paths offer Join and Edit
//! Path, compound paths and clipping masks their Release, type converts between point and area type,
//! a basic shape shows its properties in place of Lock, the Smooth tool its Fidelity, and Type and
//! the Type tools the font controls.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/taskbar.rs");

/// An action the bar does not have, a missing one, or a `visible` that is not true, false or null is an
/// error and changes nothing.
#[test]
fn bar_actions_refuse_bad_params() {
    let mut app = app();
    show_action(&mut app, "group", false);
    for p in [json!({"action": "teleport"}), json!({}), json!({"action": 3}), json!({"action": "unite", "visible": "yes"})] {
        assert!(app.run("window.taskBar.actions", p.clone()).is_err(), "{p}");
    }
    let err = app.run("window.taskBar.actions", json!({"action": "teleport"})).unwrap_err();
    assert!(err.contains("imageTrace") && err.contains("shapeProperties"), "{err}");
    assert_eq!(app.ui.task_bar_hidden_actions.iter().map(String::as_str).collect::<Vec<_>>(), ["group"]);
    assert_eq!(crate::menus::checked(&app, "window.taskBar.actions", &json!({"action": "teleport"})), Some(false));
}

/// The actions that are off are kept with the preferences. Ids the bar does not have are dropped, a
/// value that is not a list turns none off, and older preferences without it show every action.
#[test]
fn bar_actions_are_kept_with_the_preferences() {
    let mut app = app();
    show_action(&mut app, "unite", false);
    show_action(&mut app, "recolor", false);
    let mut prefs = serde_json::to_value(&app.ui).unwrap();
    let back: crate::state::UiState = serde_json::from_value(prefs.clone()).unwrap();
    let ids = |ui: &crate::state::UiState| ui.task_bar_hidden_actions.iter().cloned().collect::<Vec<_>>();
    assert_eq!(ids(&back), ["recolor", "unite"]);
    prefs["task_bar_hidden_actions"] = json!(["unite", "teleport", 7, "fill"]);
    assert_eq!(ids(&serde_json::from_value(prefs.clone()).unwrap()), ["fill", "unite"], "ids the bar does not have are dropped");
    prefs["task_bar_hidden_actions"] = json!("unite");
    assert!(ids(&serde_json::from_value(prefs.clone()).unwrap()).is_empty(), "a value that is not a list turns none off");
    prefs.as_object_mut().unwrap().remove("task_bar_hidden_actions");
    assert!(ids(&serde_json::from_value(prefs).unwrap()).is_empty(), "older preferences show every action");
    app.run("window.taskBar.resetActions", json!({})).unwrap();
    assert_eq!(serde_json::to_value(&app.ui).unwrap()["task_bar_hidden_actions"], json!([]), "none off");
}
