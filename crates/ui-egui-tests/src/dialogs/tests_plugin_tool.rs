//! The tool a plug-in adds, in the window: its place in the toolbars, the All Tools drawer, the
//! search and Keyboard Shortcuts while the plug-in is installed, and dialog `pluginTool` with its
//! parameters. Each test installs a plug-in of its own and removes it: plug-ins are process-wide.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/dialogs/tests_plugin_tool.rs");

/// Help's results keep a tool with its current name while its plug-in is installed, and lose it when
/// the plug-in is removed.
#[test]
fn a_removed_tool_leaves_the_results_of_help() {
    let (id, tool) = ("test.ui.tool.help", "plugin.test.ui.tool.help");
    let mut app = app(id, "rectangle", json!({}));
    let hits = |found: &Value| found["results"].as_array().unwrap().iter().filter(|hit| hit["kind"] == "tool" && hit["id"] == tool).count();
    let found = app.run("help.discover.search", json!({"query": tool})).unwrap();
    assert_eq!(hits(&found), 1, "{found}");
    app.run("tool.select", json!({"tool": "pen"})).unwrap();
    assert_eq!(hits(&app.run("help.discover", json!({})).unwrap()), 1);
    app.run("plugin.remove", json!({"id": id})).unwrap();
    assert_eq!(hits(&app.run("help.discover", json!({})).unwrap()), 0);
}
