//! The tool a plug-in adds, in the window: its place in the toolbars, the All Tools drawer, the
//! search and Keyboard Shortcuts while the plug-in is installed, and dialog `pluginTool` with its
//! parameters. Each test installs a plug-in of its own and removes it: plug-ins are process-wide.

use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use super::tests_export::{cancel, fields, frame, kind, set, try_confirm, try_set};
use super::*;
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

#[test]
fn a_tools_parameters_open_as_its_options() {
    let (id, tool) = ("test.ui.tool.options", "plugin.test.ui.tool.options");
    let params = json!({"rays": {"type": "int", "min": 1, "max": 100, "default": 10}});
    let mut app = app(id, "rectangle", params.clone());
    let rays = |app: &VectorcraftApp| app.session.tool_options_of(tool)["params"]["rays"].as_f64();
    crate::toolbar::open_options(&mut app, tool).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(plugin::TOOL_KIND));
    assert_eq!(fields(&app)["rays"].as_f64(), Some(10.0));
    frame(&mut app);
    assert!(try_set(&mut app, "rays", json!(500)).is_err());
    set(&mut app, "rays", json!(20));
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(rays(&app), Some(20.0));
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    assert_eq!(fields(&app)["rays"].as_f64(), Some(20.0), "opens with the values in use");
    set(&mut app, "rays", json!(30));
    cancel(&mut app);
    assert_eq!(rays(&app), Some(20.0));
    // The plug-in dialogs of filters and generators aren't a tool's.
    assert!(app.run("plugin.dialog", json!({"id": id})).unwrap_err().contains("is a tool"));
    install(&mut app, id, "rectangle", json!({}));
    assert!(!crate::toolbar::has_options_dialog(tool) && crate::toolbar::open_options(&mut app, tool).is_err(), "no parameters");
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// The options dialog lists the presets saved for the tool, and OK keeps the values of the one applied.
#[test]
fn a_saved_preset_sets_a_tools_parameters() {
    let (id, tool) = ("test.ui.tool.preset", "plugin.test.ui.tool.preset");
    let mut app = app(id, "rectangle", json!({"rays": {"type": "int", "min": 1, "max": 100, "default": 10}}));
    let values = Map::from_iter([("rays".to_owned(), json!(40))]);
    app.ui.plugin_presets.entry(format!("{}/{id}", plugin::TOOL_KIND)).or_default().insert("Many".into(), values);
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    set(&mut app, "preset", json!("Many"));
    assert_eq!(fields(&app)["rays"].as_f64(), Some(40.0));
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options_of(tool)["params"], json!({"rays": 40}));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// OK in the options dialog keeps the edits another version of the tool, installed meanwhile, still
/// takes: one of a parameter it lost, or whose type changed, is dropped, and one past a new range is
/// brought into it.
#[test]
fn options_open_while_the_tool_is_replaced_keep_what_the_new_one_takes() {
    let (id, tool) = ("test.ui.tool.replaced", "plugin.test.ui.tool.replaced");
    let int = |max: i32| json!({"type": "int", "min": 1, "max": max, "default": 10});
    let mut app = app(id, "rectangle", json!({"rays": int(100), "size": int(100), "turns": int(100), "gone": int(100)}));
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    for name in ["rays", "size", "turns", "gone"] {
        set(&mut app, name, json!(40));
    }
    let turns = json!({"type": "bool", "default": true});
    install(&mut app, id, "rectangle", json!({"rays": int(100), "size": int(30), "turns": turns, "added": int(100)}));
    assert_eq!(kind(&app).as_deref(), Some(plugin::TOOL_KIND), "the dialog stays open");
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(app.session.tool_options_of(tool)["params"], json!({"rays": 40, "size": 30, "turns": true, "added": 10}));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}
