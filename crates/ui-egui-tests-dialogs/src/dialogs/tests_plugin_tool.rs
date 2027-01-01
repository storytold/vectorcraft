//! The tool a plug-in adds, in the window: its place in the toolbars, the All Tools drawer, the
//! search and Keyboard Shortcuts while the plug-in is installed, and dialog `pluginTool` with its
//! parameters. Each test installs a plug-in of its own and removes it: plug-ins are process-wide.

use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;
use vectorcraft_ui_egui::testing::steps::AppSteps;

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

/// The options dialog lists the presets saved for the tool, and OK keeps the values of the one applied, also after an edit
/// of another row. A CMYK color of the preset keeps its inks.
#[test]
fn a_saved_preset_sets_a_tools_parameters() {
    let (id, tool) = ("test.ui.tool.preset", "plugin.test.ui.tool.preset");
    let int = json!({"type": "int", "min": 1, "max": 100, "default": 10});
    let mut app = app(id, "rectangle", json!({"rays": int, "size": int, "ink": {"type": "color", "default": "#000000"}}));
    let ink = json!({"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.5, "k": 0.25});
    let values = Map::from_iter([("rays".to_owned(), json!(40)), ("ink".to_owned(), ink.clone())]);
    app.ui.plugin_presets.entry(format!("{}/{id}", plugin::TOOL_KIND)).or_default().insert("Many".into(), values);
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    set(&mut app, "preset", json!("Many"));
    assert_eq!(fields(&app)["rays"].as_f64(), Some(40.0));
    set(&mut app, "size", json!(20));
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options_of(tool)["params"], json!({"rays": 40, "size": 20, "ink": ink}));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// OK gives the tool the color of the preset applied last, or of Reset, also when the row showed the same color before.
#[test]
fn a_tools_color_follows_the_last_preset_or_reset() {
    let (id, tool) = ("test.ui.tool.same_look", "plugin.test.ui.tool.same_look");
    let (no_ink, lab) = (json!({"model": "cmyk", "c": 0.0, "m": 0.0, "y": 0.0, "k": 0.0}), json!({"model": "lab", "l": 100.0, "a": 0.0, "b": 0.0}));
    let mut app = app(id, "rectangle", json!({"ink": {"type": "color", "default": "#ffffff"}}));
    let presets = app.ui.plugin_presets.entry(format!("{}/{id}", plugin::TOOL_KIND)).or_default();
    for (name, ink) in [("Paper", no_ink), ("Lab White", lab.clone())] {
        presets.insert(name.into(), Map::from_iter([("ink".to_owned(), ink)]));
    }
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    let opened = fields(&app)["ink"].clone();
    for name in ["Paper", "Lab White"] {
        set(&mut app, "preset", json!(name));
        let shown = fields(&app);
        assert_eq!((&shown["ink"], &shown["preset"]), (&opened, &json!(name)), "each preset shows as white, and by its name");
    }
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options_of(tool)["params"]["ink"], lab);

    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    let (ctx, dialogs) = (app.ui_ctx().clone().unwrap(), app.dialogs().unwrap());
    let options = dialogs.with(|host| host.open_dialogs().last().expect("the options dialog").id);
    assert!(dialogs.with(|host| host.reset_by_id(&ctx, options)), "Reset changes the color, which shows as the same");
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options_of(tool)["params"]["ink"], json!({"model": "rgb", "r": 1.0, "g": 1.0, "b": 1.0}));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// OK in the options dialog keeps a color that nobody edits in its own color model, and so does Reset with the color that
/// the plug-in declares. In a drawing whose working space is wider than sRGB, a picked color is the color that the tool
/// gets.
#[test]
fn a_tools_dialog_keeps_an_unedited_color_and_takes_a_picked_one() {
    use vectorcraft_color::{cms, value::color_value};

    let name = "dialogs::tests_plugin_tool::a_tools_dialog_keeps_an_unedited_color_and_takes_a_picked_one";
    if !crate::testing::in_own_process(name) {
        return;
    }
    let (id, tool) = ("test.ui.tool.colors", "plugin.test.ui.tool.colors");
    let ink = json!({"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.5, "k": 0.25});
    let color = |default: Value| json!({"type": "color", "default": default});
    let mut app = app(id, "rectangle", json!({"ink": color(ink.clone()), "tint": color(json!("#2a7b9d"))}));
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    set(&mut app, "tint", json!([0.2, 0.4, 0.6]));
    try_confirm(&mut app).unwrap();
    let params = app.session.tool_options_of(tool)["params"].clone();
    assert_eq!(params["ink"], ink);
    assert_eq!(color_value(&params["tint"]).expect("a color").to_rgba8(1.0), [0x33, 0x66, 0x99, 0xff]);

    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    set(&mut app, "ink", json!([0.2, 0.4, 0.6]));
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options_of(tool)["params"]["ink"], params["tint"]);
    crate::toolbar::open_options(&mut app, tool).unwrap();
    frame(&mut app);
    let (ctx, dialogs) = (app.ui_ctx().clone().unwrap(), app.dialogs().unwrap());
    let options = dialogs.with(|host| host.open_dialogs().last().expect("the options dialog").id);
    assert!(dialogs.with(|host| host.reset_by_id(&ctx, options)), "Reset changes the rows");
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options_of(tool)["params"]["ink"], ink, "Reset gives the declared color");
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
