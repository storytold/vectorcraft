//! The tool a plug-in adds, in the window: its place in the toolbars, the All Tools drawer, the
//! search and Keyboard Shortcuts while the plug-in is installed, and dialog `pluginTool` with its
//! parameters. Each test installs a plug-in of its own and removes it: plug-ins are process-wide.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use crate::{Services, VectorcraftApp};

include!("../tests/support/dialogs/tests_plugin_tool.rs");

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

/// Reset in the options of a plug-in's tool gives the defaults of its manifest and leaves the window open.
#[test]
fn reset_gives_a_plugin_tool_the_defaults_of_its_manifest() {
    let (id, tool) = ("test.ui.tool.reset", "plugin.test.ui.tool.reset");
    let app = app(id, "pen", json!({"size": {"type": "number", "default": 5, "min": 1, "max": 100}}));
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 900.0));
    let size = |panel: &crate::tests::panel_harness::Panel| super::tests::num(&panel.app(), "size");
    let press = |panel: &mut crate::tests::panel_harness::Panel, name: &str| {
        panel.click(name);
        panel.frame();
        panel.frame();
    };
    crate::toolbar::open_options(&mut panel.app(), tool).unwrap();
    super::tests::set(&mut panel.app(), "size", json!(44.0));
    panel.frame();
    press(&mut panel, "OK");
    crate::toolbar::open_options(&mut panel.app(), tool).unwrap();
    panel.frame();
    assert_eq!(size(&panel), 44.0);
    press(&mut panel, "Reset");
    assert_eq!(size(&panel), 5.0);
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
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
    *app.ui = serde_json::from_value::<crate::state::UiState>(saved).unwrap().sanitized();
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
