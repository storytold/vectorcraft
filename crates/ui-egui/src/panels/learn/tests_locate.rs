//! The app's locate rules: where a tool is found, what the app shows for it, which rail wears the
//! mark, and when the locate ends. The mark's drawing and the reveal are the rails' own.

use serde_json::json;
use vectorcraft_engine::Session;

use super::locate::{Home, LIFETIME, Target, take_reveal, tidy, wanted};
use crate::VectorcraftApp;
use crate::toolbar::{self, Owner};

fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn locate(app: &mut VectorcraftApp, tool: &str) -> serde_json::Value {
    app.run("learn.locateTool", json!({"tool": tool})).unwrap()
}

/// One pass at `time`, then `tidy`.
fn pass(app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>) {
    let ctx = app.ui_ctx.clone().expect("a window");
    crate::testing::part_frame(app, &ctx, egui::RawInput { time: Some(time), events, ..Default::default() }, |app, ui| tidy(app, ui.ctx()));
}

#[test]
fn a_learn_link_respects_floating_tools_hidden_by_home() {
    let mut a = app();
    a.run("file.new", json!({})).unwrap();
    a.run("window.panel.float", json!({"panel": "tools", "x": 200, "y": 200})).unwrap();
    a.run("app.home", json!({})).unwrap();

    let unavailable = locate(&mut a, "pen");
    assert_eq!(unavailable["location"], "unavailable");
    assert!(a.ui.learn_locate.is_none());
    super::run(&mut a, "learn.locateTool", json!({"tool": "pen"}));
    assert_eq!(a.ui.status, unavailable["reason"].as_str().unwrap());

    a.run("window.panel.close", json!({"panel": "tools"})).unwrap();
    assert!(!crate::toolbar::shown(&a.ui));
    assert_eq!(locate(&mut a, "pen"), unavailable, "restoring the closed palette would also float it on Home");
    assert!(!crate::toolbar::shown(&a.ui), "an unavailable locate does not reopen Tools");
    assert!(a.ui.learn_locate.is_none());

    a.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    a.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
    assert_eq!(locate(&mut a, "pen")["toolbar"], "Mine");

    a.run("file.new", json!({})).unwrap();
    assert_eq!(locate(&mut a, "pen"), json!({"tool": "pen", "location": "toolbar", "toolbar": null}));
}

#[test]
fn a_learn_link_finds_reveals_and_marks_the_tool() {
    let mut a = app();
    assert_eq!(locate(&mut a, "pen"), json!({"tool": "pen", "location": "toolbar", "toolbar": null}));
    let home = Home::Rail(&Owner::Tools);
    assert_eq!(wanted(&a.ui, &home).as_deref(), Some("pen"));
    assert_eq!(take_reveal(&mut a.ui, &home, |_| true).as_deref(), Some("pen"));
    assert_eq!(take_reveal(&mut a.ui, &home, |_| true), None, "the reveal is taken once");
    assert_eq!(wanted(&a.ui, &home).as_deref(), Some("pen"), "the mark stays");
    assert_eq!(wanted(&a.ui, &Home::Drawer), None);
    assert_eq!(a.session.tool_id(), "selection", "no tool chosen");
    pass(&mut a, 1.0, vec![]);
    pass(&mut a, 1.0 + LIFETIME - 0.1, vec![]);
    assert!(a.ui.learn_locate.is_some(), "still marked");
    pass(&mut a, 1.0 + LIFETIME + 0.01, vec![]);
    assert!(a.ui.learn_locate.is_none(), "the mark has gone");
}

#[test]
fn a_learn_link_leaves_the_collapsed_groups_shown_tool_as_it_was() {
    let mut a = app();
    let pencil_slot = toolbar::slot_id("pencil");
    a.ui.tools_last_used.set(pencil_slot, "pathEraser".into());
    for tool in ["smooth", "pencil"] {
        assert_eq!(locate(&mut a, tool)["location"], "flyout", "{tool}");
    }
    assert_eq!(a.ui.tools_last_used.get(pencil_slot).map(String::as_str), Some("pathEraser"));
}

#[test]
fn a_learn_link_reveals_the_tool_on_its_torn_off_strip() {
    let mut a = app();
    a.run("window.floatTools", json!({"tool": "pen"})).unwrap();
    assert_eq!(locate(&mut a, "addAnchor")["location"], "strip");
    let strip = Owner::Strip(Box::new(Owner::Tools), "pen".into());
    assert!(crate::panel_docking::showing(&a.ui, &toolbar::strip_id(&Owner::Tools, "pen")));
    assert_eq!(wanted(&a.ui, &Home::Rail(&strip)).as_deref(), Some("addAnchor"));
    assert_eq!(take_reveal(&mut a.ui, &Home::Rail(&Owner::Tools), |_| false), None, "a rail without the tool leaves the request");
    assert_eq!(take_reveal(&mut a.ui, &Home::Rail(&strip), |_| true).as_deref(), Some("addAnchor"));
}

#[test]
fn a_learn_link_marks_a_tool_in_the_drawer_until_it_closes() {
    let mut a = app();
    a.run("toolbar.removeTool", json!({"tool": "rectangle"})).unwrap();
    let before = toolbar::slots(&a);
    assert_eq!(locate(&mut a, "rectangle")["location"], "allTools");
    assert!(a.ui.tools_drawer);
    assert_eq!(wanted(&a.ui, &Home::Drawer).as_deref(), Some("rectangle"));
    assert_eq!(toolbar::slots(&a), before, "no tool added to the toolbar");
    pass(&mut a, 1.0, vec![]);
    assert!(a.ui.learn_locate.is_some());
    a.ui.tools_drawer = false;
    pass(&mut a, 1.1, vec![]);
    assert!(a.ui.learn_locate.is_none(), "the locate ends once the drawer is closed");
}

#[test]
fn a_learn_link_marks_the_tool_on_its_custom_toolbar() {
    let mut a = app();
    a.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    a.run("toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine"})).unwrap();
    assert_eq!(locate(&mut a, "artboard"), json!({"tool": "artboard", "location": "toolbar", "toolbar": "Mine"}));
    let id = crate::custom_toolbars::find(&a.ui, "Mine").unwrap().id;
    assert_eq!(wanted(&a.ui, &Home::Rail(&Owner::Toolbar(id))).as_deref(), Some("artboard"));
    assert_eq!(wanted(&a.ui, &Home::Rail(&Owner::Tools)), None);
    a.run("toolbar.addTool", json!({"tool": "slice", "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
    assert_eq!(locate(&mut a, "slice"), json!({"tool": "slice", "location": "flyout", "toolbar": "Mine"}));
}

#[test]
fn a_learn_link_shows_the_hidden_tools_panel() {
    let mut a = app();
    toolbar::set_shown(&mut a, false);
    assert_eq!(locate(&mut a, "gradient")["location"], "toolbar");
    assert!(toolbar::shown(&a.ui));
}

/// A link clicked while the dock draws asks for the panel to open once: a second request would fail with the first.
#[test]
fn a_learn_link_clicked_while_the_dock_draws_reopens_a_floating_tools_panel() {
    use craft::ui::docking::{close_requests, open_requests};

    let mut a = app();
    a.run("file.new", json!({})).unwrap();
    a.run("window.panel.float", json!({"panel": "tools", "x": 200, "y": 200})).unwrap();
    a.run("window.panel.close", json!({"panel": "tools"})).unwrap();
    let ctx = a.ui_ctx.clone().expect("a window");
    open_requests::<String>(&ctx);
    assert_eq!(locate(&mut a, "gradient")["location"], "toolbar");
    let requested = close_requests::<String>(&ctx);
    assert!(!toolbar::shown(&a.ui), "the panel waits for the dock");
    crate::panel_docking::apply(&mut a, None, requested).expect("the dock takes the requests");
    assert!(toolbar::shown(&a.ui));
}

#[test]
fn a_learn_link_shows_the_panel_of_the_custom_toolbar() {
    let mut a = app();
    a.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    a.run("toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine"})).unwrap();
    locate(&mut a, "artboard");
    let id = crate::custom_toolbars::find(&a.ui, "Mine").unwrap().id;
    assert!(crate::panel_docking::showing(&a.ui, &crate::custom_toolbars::panel_id(id)));
    assert_eq!(a.ui.learn_locate.as_ref().map(|l| l.target.clone()), Some(Target::Custom("Mine".into())));
}

#[test]
fn a_second_learn_link_replaces_the_mark_and_escape_removes_it() {
    let mut a = app();
    locate(&mut a, "pen");
    locate(&mut a, "curvature");
    let home = Home::Rail(&Owner::Tools);
    assert_eq!(wanted(&a.ui, &home).as_deref(), Some("curvature"), "only the second tool is wanted");
    pass(&mut a, 0.5, vec![]);
    assert!(a.ui.learn_locate.is_some());
    let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    pass(&mut a, 1.0, vec![escape]);
    assert!(a.ui.learn_locate.is_none(), "an Escape no component took ends the locate");
}
