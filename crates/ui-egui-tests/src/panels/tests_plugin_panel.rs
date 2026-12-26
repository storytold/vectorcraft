//! Plug-in panels in the panel harness: Window › Plug-ins lists panel plug-ins and shows and hides
//! their panels as it does the other panels, which draw the plug-in's answer, send their buttons'
//! clicks and show why an event failed, and ask afresh each time they open; a panel whose plug-in
//! is removed closes.

use serde_json::json;

use super::tests_appearance::app_with_rect;

/// A batch run through the app shows its first step warning just as a panel event does.
#[test]
fn a_command_batch_shows_its_commands_warning() {
    let mut app = app_with_rect();
    app.run("dataset.import", json!({"csv": "Name\nAnn\nBob\n"})).unwrap();
    assert!(!app.ui.status.contains("was applied"), "{}", app.ui.status);

    app.run(
        "command.batch",
        json!({"commands": [
            {"command": "select.all"},
            {"command": "dataset.select", "params": {"name": "Data Set 1"}},
            {"command": "dataset.select", "params": {"name": "Data Set 2"}},
        ]}),
    )
    .unwrap();

    assert!(app.ui.status.contains("was applied"), "{}", app.ui.status);
    assert!(app.ui.status.contains("Data Set 1"), "{}", app.ui.status);
}
