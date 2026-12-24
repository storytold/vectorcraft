//! The tool a plug-in adds, in the window: its place in the toolbars, the All Tools drawer, the
//! search and Keyboard Shortcuts while the plug-in is installed, and dialog `pluginTool` with its
//! parameters. Each test installs a plug-in of its own and removes it: plug-ins are process-wide.

use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use super::tests_export::{cancel, fields, frame, kind, set, try_confirm, try_set};
use super::*;
use crate::{Services, VectorcraftApp};

/// An app with a window, where the dialogs open, and tool plug-in `id`, which joins `group` and has
/// the parameters `params`, installed.
fn app(id: &str, group: &str, params: Value) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    install(&mut app, id, group, params);
    app
}

fn install(app: &mut VectorcraftApp, id: &str, group: &str, params: Value) {
    let permissions = json!(["doc.write", "ui.tool"]);
    let manifest = json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool", "toolGroup": group, "permissions": permissions, "params": params,
    });
    app.session.allow_plugin_grants_from_requests();
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::tool(&manifest.to_string(), &[("down", "{}"), ("up", "{}")])).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
}

/// The toolbar slot that holds `tool`.
fn slot(app: &VectorcraftApp, tool: &str) -> Option<Vec<&'static str>> {
    crate::toolbar::slots(app).into_iter().map(|(_, s)| s).find(|s| s.contains(&tool))
}

/// Whether the All Tools drawer, the search and Keyboard Shortcuts list `tool`.
fn listed(tool: &str) -> [bool; 3] {
    [
        crate::edit_toolbar::sections().iter().any(|(head, tools)| *head == "Plug-ins" && tools.iter().any(|t| t.id == tool)),
        crate::palette::items().iter().any(|(_, id)| *id == format!("tool:{tool}")),
        crate::shortcut_editor::entries().iter().any(|e| e.key == format!("tool:{tool}")),
    ]
}

#[test]
fn an_installed_tool_joins_the_toolbars_and_a_removed_one_leaves_them() {
    let (id, tool) = ("test.ui.tool.joins", "plugin.test.ui.tool.joins");
    let mut app = app(id, "rectangle", json!({}));
    assert_eq!(listed(tool), [true; 3]);
    for advanced in [false, true] {
        app.ui.toolbar_advanced = advanced;
        // Without the tools another test's plug-ins may add to the same slot meanwhile.
        let others = |t: &&str| *t != tool && vectorcraft_tools::plugin_tool::plugin_id(t).is_some();
        let slot: Vec<_> = slot(&app, tool).unwrap().into_iter().filter(|t| !others(t)).collect();
        assert_eq!((slot.first(), slot.last()), (Some(&"rectangle"), Some(&tool)), "follows the Rectangle slot's own tools");
    }
    app.run("tool.select", json!({"tool": tool})).unwrap();
    assert_eq!(app.session.tool_id(), tool);
    app.run("plugin.remove", json!({"id": id})).unwrap();
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(listed(tool), [false; 3]);
    assert!(slot(&app, tool).is_none());
    assert!(app.run("tool.select", json!({"tool": tool})).is_err());
    app.ui.toolbar_advanced = false;
    // The Basic toolbar has no Perspective Grid tool: only the drawer lists a tool of its group.
    install(&mut app, id, "perspectiveGrid", json!({}));
    assert!(slot(&app, tool).is_none() && listed(tool)[0]);
    app.run("toolbar.addTool", json!({"tool": tool, "slot": 0})).unwrap();
    assert_eq!(slot(&app, tool).unwrap(), [tool]);
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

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

/// Letting go of a tool that stood in for a plug-in's, removed meanwhile, chooses the Selection tool.
#[test]
fn a_removed_tool_does_not_come_back_after_the_one_that_stood_in_for_it() {
    let (id, tool) = ("test.ui.tool.back", "plugin.test.ui.tool.back");
    let mut app = app(id, "rectangle", json!({}));
    app.select_tool("scale");
    app.return_to_tool(tool);
    assert_eq!(app.session.tool_id(), tool);
    app.select_tool("scale");
    app.run("plugin.remove", json!({"id": id})).unwrap();
    app.return_to_tool(tool);
    assert_eq!(app.session.tool_id(), "selection");
}

/// A strip torn off a group a plug-in's tool leads closes when a filter is installed over the plug-in.
#[test]
fn a_filter_installed_over_a_tool_closes_the_strip_it_led() {
    let (id, tool) = ("test.ui.tool.strip", "plugin.test.ui.tool.strip");
    let mut app = app(id, "pen", json!({}));
    app.run("toolbar.addTool", json!({"tool": tool, "slot": 0})).unwrap();
    let strip = crate::toolbar::strip_id(&crate::toolbar::Owner::Tools, tool);
    app.run("window.panel.dock", json!({"panel": strip, "side": "start"})).unwrap();
    let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&strip);
    install(&mut app, id, "pen", json!({}));
    assert!(open(&app), "a new version of the tool keeps it");
    let filter = tpl::returning(&tpl::manifest(id, "filter", "{}"), "{}");
    let data = vectorcraft_format::base64_encode(&wat::parse_str(filter).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "replace": true})).unwrap();
    assert!(!open(&app));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// An edited toolbar, and one made with New Toolbar, show the tool where the user put it once its
/// plug-in is back, also after the preferences are saved and loaded without it.
#[test]
fn a_toolbar_keeps_the_place_of_a_tool_whose_plugin_is_away() {
    let (id, tool) = ("test.ui.tool.kept", "plugin.test.ui.tool.kept");
    let mut app = app(id, "pen", json!({}));
    app.run("toolbar.addTool", json!({"tool": tool, "slot": 0})).unwrap();
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    app.run("toolbar.addTool", json!({"tool": tool, "toolbar": "Mine"})).unwrap();
    app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
    let first = |app: &VectorcraftApp| crate::toolbar::slots(app)[0].1.clone();
    assert_eq!(first(&app), [tool]);
    app.run("plugin.remove", json!({"id": id})).unwrap();
    assert_eq!(first(&app), ["selection"]);
    let saved = serde_json::to_value(&app.ui).unwrap();
    app.ui = serde_json::from_value::<crate::state::UiState>(saved).unwrap().sanitized();
    // Slot numbers count the slots that show, which are the ones listed.
    assert_eq!(app.run("window.toolbar.list", json!({})).unwrap()[0]["slots"], json!([["pen"]]));
    app.run("toolbar.addTool", json!({"tool": "artboard", "slot": 0})).unwrap();
    assert_eq!(first(&app), ["artboard"]);
    let shown = app.run("toolbar.addTool", json!({"tool": "curvature", "toolbar": "Mine", "slot": 0})).unwrap();
    assert_eq!(shown, json!([["curvature"], ["pen"]]));
    install(&mut app, id, "pen", json!({}));
    assert_eq!(slot(&app, tool).unwrap(), [tool]);
    let mine = crate::custom_toolbars::find(&app.ui, "Mine").unwrap();
    assert_eq!(mine.slots, [vec![tool.to_string()], vec!["curvature".into()], vec!["pen".into()]]);
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// A slot led by a plug-in's tool has an id of its own, the same in each session and apart from the
/// built-in tools'.
#[test]
fn a_slot_led_by_a_plugin_tool_has_a_lasting_id() {
    let of = |id: &str| crate::toolbar::saved_slot_id(id).unwrap();
    let (a, b) = (of("plugin.test.ui.tool.a"), of("plugin.test.ui.tool.b"));
    assert!(a != b && a == of("plugin.test.ui.tool.a"));
    let built_in: Vec<_> = vectorcraft_tools::catalog::all_tools().filter_map(|t| crate::toolbar::saved_slot_id(t.id)).collect();
    assert!(!built_in.is_empty(), "the built-in tools have slot ids");
    assert!(built_in.iter().all(|&s| s < a && s < b), "{built_in:?} against {a} and {b}");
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
