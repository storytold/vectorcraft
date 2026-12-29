use super::*;
use serde_json::json;

include!("../../../ui-egui/src/tests/support/layout_migration/tests.rs");

/// The id of the workspace `name`.
fn id_of(ui: &UiState, name: &str) -> String {
    crate::workspaces::find(ui, name).expect("the workspace is kept").id.clone()
}

#[test]
fn legacy_help_bar_visibility_follows_each_layouts_status_bar() {
    let prefs = read(&json!({
        "status_bar": false,
        "custom_workspaces": [{"name":"Hidden", "statusBar": false}, {"name":"Shown", "statusBar":true}],
        "workspace_changes": [{"name":"Shown", "statusBar":false}]
    }));
    let ui = &prefs.ui;
    assert!(!ui.help_bar);
    assert!(!ui.workspaces.records[&id_of(ui, "Hidden")].help_bar);
    assert!(ui.workspaces.records[&id_of(ui, "Shown")].help_bar);
    assert!(!ui.workspaces.edited[&id_of(ui, "Shown")].help_bar, "the changes kept for a workspace follow their own status bar");
    assert!(read(&json!({})).ui.help_bar);
    for (status, help) in [(true, false), (false, true)] {
        let prefs = read(&json!({"status_bar":status, "help_bar":help,
            "custom_workspaces":[{"name":"Explicit", "statusBar":status, "helpBar":help}]}));
        assert_eq!(prefs.ui.help_bar, help);
        assert_eq!(prefs.ui.workspaces.records[&id_of(&prefs.ui, "Explicit")].help_bar, help);
    }
}
