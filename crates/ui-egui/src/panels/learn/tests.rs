use egui::accesskit::Node;
use serde_json::json;
use vectorcraft_engine::Session;

use super::{ID, visible};
use crate::VectorcraftApp;

include!("../../tests/support/panels/learn/tests.rs");

/// One frame of the whole app with `events`: the shell draws the app bar and applies the panels' toggles.
fn shell_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Node> {
    frame(app, ctx, events, |app, ui| app.ui(ui))
}

/// Hide the panels as Tab does: `window.dock`, applied by one shell frame.
fn hide_panels(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.run("window.dock", json!({})).unwrap();
    shell_frame(app, ctx, vec![]);
}

/// With the dock hidden, Learn as the front panel is not visible: `window.learn` and Window › Learn
/// show the dock instead of closing the panel.
#[test]
fn window_learn_shows_a_hidden_dock() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    let (cmd, params) = window_learn(&app);
    assert_eq!(app.run("window.learn", json!({"show": true})).unwrap(), json!(true));
    hide_panels(&mut app, &ctx);
    assert_eq!(crate::menus::checked(&app, &cmd, &params), Some(false), "Window › Learn is unchecked");
    assert_eq!(app.run("window.learn", json!({"show": false})).unwrap(), json!(false));
    assert!(shown(&app) && !visible(&app), "hiding a panel that cannot be seen changes nothing");
    app.run(&cmd, params).unwrap();
    // The window's shell shows the dock in its next pass, as it hid it.
    shell_frame(&mut app, &ctx, vec![]);
    assert!(visible(&app), "Window › Learn shows the dock");
    // A full screen mode hides the panels: the panel stays the front one and shows when it ends.
    app.ui.screen_mode = 3;
    assert_eq!(app.run("window.learn", json!({})).unwrap(), json!(false));
    assert!(shown(&app));
    app.ui.screen_mode = 0;
    assert_eq!(app.run("window.learn", json!({})).unwrap(), json!(false));
    assert!(!shown(&app));
}

/// A missing, mistyped or unknown tool id is an error and changes nothing.
#[test]
fn learn_locate_tool_rejects_a_missing_or_unknown_tool() {
    let mut app = app();
    // PLAN: assumed `crate::toolbar::set_shown(app: &mut VectorcraftApp, shown: bool)` and `crate::toolbar::shown(ui: &UiState) -> bool` (ch.P4, chrome-w10).
    crate::toolbar::set_shown(&mut app, false);
    for (params, error) in [
        (json!({}), "tool (a tool id) is required"),
        (json!({"tool": null}), "tool (a tool id) is required"),
        (json!({"tool": 3}), "`tool` must be a string"),
        (json!({"tool": "nope"}), "unknown tool `nope`"),
    ] {
        assert_eq!(app.run("learn.locateTool", params).unwrap_err(), error);
        assert!(app.ui.learn_locate.is_none() && !crate::toolbar::shown(&app.ui) && !app.ui.tools_drawer);
    }
}

#[test]
fn learn_locate_tool_expands_a_minimized_toolbar_or_strip() {
    use crate::{custom_toolbars, panel_docking, toolbar};

    let mut app = app();
    app.run("file.new", json!({})).unwrap();
    app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    app.run("toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine"})).unwrap();

    let strip = toolbar::strip_id(&toolbar::Owner::Tools, "pen");
    let custom = custom_toolbars::panel_id(custom_toolbars::find(&app.ui, "Mine").unwrap().id);
    for (panel, tool, location) in [(toolbar::TOOLS, "gradient", "toolbar"), (&strip, "addAnchor", "strip"), (&custom, "artboard", "toolbar")] {
        app.run("window.panel.minimize", json!({"panel": panel, "minimized": true})).unwrap();
        assert!(panel_docking::group_minimized(panel_docking::layout_of(&app.ui), panel), "{panel}");
        let reply = app.run("learn.locateTool", json!({"tool": tool})).unwrap();
        assert_eq!(reply["location"], location, "{panel}");
        assert!(panel_docking::panel_body_shown(&app, panel), "{panel}");
    }
}

/// Shift+Tab hides the panels and leaves the toolbars, so a tool on one of them is found there.
#[test]
fn learn_locate_tool_finds_a_toolbar_that_shift_tab_leaves() {
    use craft::ui::runtime::frame::{ChromeToggle, request_chrome_toggle};

    for minimized in [false, true] {
        let mut app = app();
        let ctx = app.ui_ctx.clone().expect("a window");
        app.run("file.new", json!({})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine"})).unwrap();
        let mine = crate::custom_toolbars::panel_id(crate::custom_toolbars::find(&app.ui, "Mine").unwrap().id);
        app.run("window.panel.minimize", json!({"panel": mine, "minimized": minimized})).unwrap();
        request_chrome_toggle(&ctx, egui::ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
        shell_frame(&mut app, &ctx, vec![]);
        assert!(!crate::panel_docking::panels_shown(&app) && !crate::panel_docking::tab_hidden(&app));
        let reply = app.run("learn.locateTool", json!({"tool": "artboard"})).unwrap();
        assert_eq!(reply, json!({"tool": "artboard", "location": "toolbar", "toolbar": "Mine"}), "minimized: {minimized}");
        assert!(!crate::panel_docking::group_minimized(crate::panel_docking::layout_of(&app.ui), &mine));
        shell_frame(&mut app, &ctx, vec![]);
        assert!(!crate::panel_docking::panels_shown(&app), "the panels stay hidden, minimized: {minimized}");
    }
}

/// Marking a tool leaves the panels that Shift+Tab hides hidden, whether the tool is on a strip, on the Tools panel or in the
/// All Tools drawer. That also holds for a Shift+Tab that the window has still to apply.
#[test]
fn learn_locate_tool_leaves_the_panels_hidden_by_shift_tab() {
    for (tool, location) in [("addAnchor", "strip"), ("gradient", "toolbar"), ("rectangle", "allTools")] {
        for applied in [true, false] {
            let mut app = app();
            let ctx = app.ui_ctx.clone().expect("a window");
            app.run("file.new", json!({})).unwrap();
            app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
            app.run("toolbar.removeTool", json!({"tool": "rectangle"})).unwrap();
            shell_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.run("window.panels", json!({})).unwrap(), json!(false), "the panels hide");
            if applied {
                shell_frame(&mut app, &ctx, vec![]);
            }
            assert_eq!(app.run("learn.locateTool", json!({"tool": tool})).unwrap()["location"], location);
            shell_frame(&mut app, &ctx, vec![]);
            let panels_hidden = !crate::panel_docking::panels_shown(&app) && !crate::panel_docking::tab_hidden(&app);
            assert!(panels_hidden, "{tool}: the panels stay hidden, Shift+Tab applied before: {applied}");
        }
    }
}

/// Floating windows stay hidden while a panel's flyout is open, so the flyout closes for a tool on a strip or on a
/// floating Tools panel.
#[test]
fn learn_locate_tool_closes_a_flyout_that_hides_the_toolbar() {
    let mut app = app();
    app.run("file.new", json!({})).unwrap();
    app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
    app.run("window.panel.float", json!({"panel": crate::toolbar::TOOLS, "x": 200, "y": 200})).unwrap();
    for (tool, location) in [("addAnchor", "strip"), ("gradient", "toolbar")] {
        app.ui.open_panel = Some("color".into());
        assert_eq!(app.run("learn.locateTool", json!({"tool": tool})).unwrap()["location"], location);
        assert_eq!(app.ui.open_panel, None, "{tool}");
    }
}

/// With the toolbars hidden by Presentation Mode or by Tab, nothing can be marked: the reply says
/// so and the screen stays as it is.
#[test]
fn learn_locate_tool_is_unavailable_while_the_toolbars_are_hidden() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().expect("a window");
    app.ui.screen_mode = 3;
    let reply = app.run("learn.locateTool", json!({"tool": "pen"})).unwrap();
    assert_eq!((reply["location"].as_str(), reply["reason"].is_string()), (Some("unavailable"), true), "{reply}");
    assert!(app.ui.learn_locate.is_none());
    app.ui.screen_mode = 0;
    hide_panels(&mut app, &ctx);
    assert!(!crate::panel_docking::panels_shown(&app));
    let reply = app.run("learn.locateTool", json!({"tool": "pen"})).unwrap();
    assert_eq!(reply["location"], "unavailable", "{reply}");
    assert!(app.ui.learn_locate.is_none() && !crate::panel_docking::panels_shown(&app), "Tab's state stays");
}
