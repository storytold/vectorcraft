use serde_json::json;

use super::*;

include!("../../../../../ui-egui/src/tests/support/panels/properties/quick_actions/tests.rs");

/// Saved Quick Actions read leniently: an unknown kind, a list that is not one, commands that are not text, repeated
/// commands and the rest of the preferences. A list with no command that reads is left out, and an empty one is kept.
#[test]
fn saved_quick_actions_read_what_they_can() {
    let saved = json!({"quick_actions": {
        "path": ["object.lock", 7, "object.lock", "", SEND_TO_BACK],
        "group": "object.group",
        "shape": ["object.lock"],
        "type": [7, null, ""],
        "blend": [],
    },"recent_fonts": ["Inter"]});
    let read = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    assert_eq!(read.recent_fonts, vec!["Inter".to_string()], "the rest still reads");
    let expected: BTreeMap<String, Vec<String>> =
        [("blend".to_string(), vec![]), ("path".to_string(), vec!["object.lock".to_string(), SEND_TO_BACK.to_string()])].into();
    assert_eq!(read.quick_actions, expected);
}

/// A saved list of 65 distinct commands keeps its first 64 in order.
#[test]
fn saved_quick_actions_keep_the_first_64_commands() {
    let ids: Vec<_> = (0..65).map(|i| format!("command.{i}")).collect();
    let saved = json!({"quick_actions": {"path": ids}});
    let read = crate::state::UiState::read_preferences(&serde_json::to_vec(&saved).unwrap()).expect("the preferences read").ui;
    assert_eq!(read.quick_actions["path"].as_slice(), &ids[..64]);
}
