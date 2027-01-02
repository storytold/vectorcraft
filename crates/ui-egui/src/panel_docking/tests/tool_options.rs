//! A double-click on the button of a tool whose options are in a panel: the panel comes into view, wherever it is, and
//! the first of the tool's options takes the keyboard.

use egui::accesskit::Role;

use super::*;

const INSPECTOR: &str = crate::addons::pathtools::ID;
const CORNER: &str = vectorcraft_tools::addons::corner_tool::ID;

/// Puts `tool` in a slot of its own near the top of the Tools rail, in reach of [`double_click`], and leaves the
/// Selection tool active.
fn add_tool(h: &mut Harness, tool: &str) {
    h.app.run("toolbar.addTool", json!({"tool": tool, "slot": 0, "place": "after"})).unwrap();
    h.app.select_tool("selection");
    h.frames(3);
}

/// Double-clicks the button of `tool` in the Tools rail, then lets the dock settle.
fn double_click(h: &mut Harness, tool: &str) {
    double_click_after(h, tool, |_| {});
}

/// [`double_click`] with `prepare` run right before the pass that takes the second press, which the rail counts as the
/// double-click.
fn double_click_after(h: &mut Harness, tool: &str, prepare: impl FnOnce(&Harness)) {
    let label = vectorcraft_tools::tool_info(tool).map(|tool| tl!(tool.label)).expect("a known tool");
    let rail = h.app.dock_rt.columns.iter().find(|(panel, _)| panel == crate::toolbar::TOOLS).map(|(_, rect)| *rect).expect("the Tools rail");
    let at = h
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some(label) && node.toggled().is_some())
        .filter_map(|(_, node)| node.bounds())
        .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        .find(|at| rail.contains(*at))
        .unwrap_or_else(|| panic!("{tool} is on the rail"));
    h.frame(vec![Event::PointerMoved(at), button(at, true)]);
    h.frame(vec![button(at, false)]);
    prepare(h);
    h.frame(vec![button(at, true)]);
    h.frame(vec![button(at, false)]);
    h.frames(6);
    assert_eq!(h.app.session.tool_id(), tool, "the click chooses the tool");
}

/// The role and name of the control with the keyboard focus.
fn focused(h: &Harness) -> Option<(Role, String)> {
    h.focused_node().and_then(|node| Some((node.role(), node.label()?.to_owned())))
}

/// Whether the Corner Tool's Radius field shows whole in the window. A field scrolled out of its panel has no height.
fn radius_shows(h: &Harness) -> bool {
    h.named("Radius", Role::SpinButton).is_some_and(|field| field.height() > 10.0 && h.screen.contains_rect(field))
}

/// Asserts that the Radius field shows and has the keyboard focus.
fn assert_radius_focused(h: &Harness, case: &str) {
    assert_eq!(focused(h), Some((Role::SpinButton, "Radius".to_owned())), "{case}: the Radius field has the focus");
    assert!(radius_shows(h), "{case}: the Radius field shows");
}

/// Docks the Anchor Inspector in front of Layers in the expanded column.
fn dock_in_front(h: &mut Harness) {
    h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "anchor": "layers"})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": INSPECTOR})).unwrap();
    h.frames(3);
}

/// The Anchor Inspector is docked, in front and shows its Corners section already: the double-click gives the Radius
/// field the keyboard with its value selected, so what the user types replaces it.
#[test]
fn double_clicking_the_corner_tool_with_its_panel_in_view_selects_the_radius() {
    let mut h = Harness::new();
    // Tall enough for the whole inspector in its share of the column.
    h.screen = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 2600.0));
    add_tool(&mut h, CORNER);
    dock_in_front(&mut h);
    assert!(radius_shows(&h), "the Corners section is in view before");
    double_click(&mut h, CORNER);
    assert_radius_focused(&h, "in view");
    h.frame(vec![Event::Text("7".into())]);
    h.press(egui::Key::Enter, egui::Modifiers::NONE);
    let radius = h.app.session.tool_options_of(CORNER)["radius"].as_f64().unwrap();
    assert!((radius - 7.0).abs() < 1e-6, "typing replaces the 10 pt radius: {radius}");
}

/// The Anchor Inspector is in view, too short to reach down to its Corners section: the double-click scrolls the section
/// into view.
#[test]
fn double_clicking_the_corner_tool_scrolls_its_section_into_view() {
    let mut h = Harness::new();
    add_tool(&mut h, CORNER);
    h.app.run("window.panel.float", json!({"panel": INSPECTOR, "x": 500, "y": 200, "width": 300, "height": 200})).unwrap();
    h.frames(3);
    assert!(visible(&h.app, INSPECTOR), "the panel is in view");
    assert!(!radius_shows(&h), "its Corners section is not");
    double_click(&mut h, CORNER);
    assert_radius_focused(&h, "scrolled out of view");
}

/// Wherever the Anchor Inspector was and whatever its state, a double-click on the Corner Tool ends with the panel in
/// view and the keyboard in the Radius field.
#[test]
fn double_clicking_the_corner_tool_opens_its_panel_at_the_radius() {
    type Case = (&'static str, fn(&mut Harness));
    let cases: [Case; _] = [
        ("never opened", |_| {}),
        ("behind another tab of an expanded column", |h| {
            dock_in_front(h);
            h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
        }),
        ("closed from an expanded column", |h| {
            dock_in_front(h);
            h.app.run("window.panel.close", json!({"panel": INSPECTOR})).unwrap();
        }),
        ("minimized to its tabs", |h| {
            dock_in_front(h);
            h.app.run("window.panel.minimize", json!({"panel": INSPECTOR, "minimized": true})).unwrap();
        }),
        ("in a column collapsed to icons", |h| {
            h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "icon": true})).unwrap();
            h.app.ui.open_panel = None;
        }),
        ("closed from a column collapsed to icons", |h| {
            h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "icon": true})).unwrap();
            h.app.run("window.panel.close", json!({"panel": INSPECTOR})).unwrap();
        }),
        ("behind another tab of an open flyout", |h| {
            h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "onto": "color"})).unwrap();
            h.app.run("window.panel.activate", json!({"panel": "color"})).unwrap();
            h.app.ui.open_panel = Some("color".into());
        }),
        ("docked while Shift+Tab hides the panels", |h| {
            dock_in_front(h);
            h.hide_panels(ChromeToggle::PanelsKeepTools);
        }),
        ("in a column collapsed to icons while Shift+Tab hides the panels", |h| {
            h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "icon": true})).unwrap();
            h.app.ui.open_panel = None;
            h.frames(3);
            h.hide_panels(ChromeToggle::PanelsKeepTools);
        }),
        ("never opened while Shift+Tab hides the panels", |h| h.hide_panels(ChromeToggle::PanelsKeepTools)),
    ];
    for (name, place) in cases {
        let mut h = Harness::new();
        add_tool(&mut h, CORNER);
        place(&mut h);
        h.frames(3);
        assert!(!panel_body_shown(&h.app, INSPECTOR), "{name}: the panel's content is out of sight before");
        double_click(&mut h, CORNER);
        assert_radius_focused(&h, name);
    }
}

/// Shift+Tab that takes effect in the pass of the double-click closes the open flyout of the panel. The double-click shows
/// the panels again with that flyout open.
#[test]
fn double_clicking_the_corner_tool_opens_the_flyout_that_shift_tab_closes() {
    let mut h = Harness::new();
    add_tool(&mut h, CORNER);
    h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "icon": true})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": INSPECTOR})).unwrap();
    h.frames(3);
    assert!(panel_body_shown(&h.app, INSPECTOR), "the flyout is open before");
    double_click_after(&mut h, CORNER, |h| request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools));
    assert!(panels_shown(&h.app), "the panels show again");
    assert_radius_focused(&h, "in a flyout that Shift+Tab closes");
}

/// The other tools whose options are in a panel focus their first option too, here from a panel closed from a column
/// collapsed to icons, whose flyout opens. The Smart Pen's is the segment chosen, not the first of the two.
#[test]
fn double_clicking_a_tool_focuses_the_first_option_in_its_panel() {
    use vectorcraft_tools::addons::{parametric_shape, shared_edge, smart_pen};
    for (tool, options, panel, option) in [
        (shared_edge::ID, json!({}), INSPECTOR, (Role::SpinButton, "Diameter")),
        (parametric_shape::ID, json!({}), crate::addons::pathtools::shape::ID, (Role::ComboBox, "Shape")),
        (smart_pen::ID, json!({"next": "straight"}), crate::addons::pen::ID, (Role::RadioButton, "Straight")),
        (smart_pen::ID, json!({"next": "curved"}), crate::addons::pen::ID, (Role::RadioButton, "Curved")),
    ] {
        let mut h = Harness::new();
        h.app.run("tool.setOption", json!({"tool": tool, "values": options})).unwrap();
        add_tool(&mut h, tool);
        h.app.run("window.panel.dock", json!({"panel": panel, "icon": true})).unwrap();
        h.app.run("window.panel.close", json!({"panel": panel})).unwrap();
        h.frames(3);
        assert!(h.hidden(panel), "{panel} is closed");
        double_click(&mut h, tool);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some(panel), "{tool}: the flyout opens");
        assert_eq!(focused(&h), Some((option.0, option.1.to_owned())), "{tool}: the option has the focus");
    }
}

/// A floating options panel that another floating panel covers comes in front of it.
#[test]
fn double_clicking_a_tool_brings_its_covered_floating_panel_in_front() {
    let mut h = Harness::new();
    add_tool(&mut h, CORNER);
    let at = pos2(700.0, 400.0);
    let float = |h: &mut Harness, panel: &str| {
        h.app.run("window.panel.float", json!({"panel": panel, "x": 500, "y": 200, "width": 300, "height": 500})).unwrap();
        h.frames(3);
        h.ctx.layer_id_at(at)
    };
    let inspector = float(&mut h, INSPECTOR);
    assert_ne!(float(&mut h, "swatches"), inspector, "Swatches covers the inspector");
    double_click(&mut h, CORNER);
    assert_eq!(h.ctx.layer_id_at(at), inspector, "the inspector is in front");
    assert_radius_focused(&h, "floating");
}

/// The Window menu's command and the add-ons' menu item show the Anchor Inspector and leave the keyboard where it is.
#[test]
fn the_menus_show_the_panel_without_taking_the_focus() {
    for (command, params) in [("window.panel", json!({"panel": INSPECTOR})), (crate::addons::pathtools::corner::COMMAND, json!({}))] {
        let mut h = Harness::new();
        h.app.run(command, params).unwrap();
        h.frames(6);
        assert!(panel_body_shown(&h.app, INSPECTOR), "{command} shows the panel");
        assert_ne!(focused(&h), Some((Role::SpinButton, "Radius".to_owned())), "{command} leaves the focus");
    }
}

/// `tool.options` asks for the focus of the panel it shows. A panel closed before it is drawn, or shown with no document
/// open, does not take the keyboard when it shows its options later.
#[test]
fn a_panel_shown_later_does_not_take_the_focus() {
    let radius = Some((Role::SpinButton, "Radius".to_owned()));
    for (frames, command) in [(2, "window.panel"), (0, "window.panel"), (0, "window.panel.activate")] {
        let mut h = Harness::new();
        h.app.run("tool.options", json!({"tool": CORNER})).unwrap();
        h.app.run("window.panel.close", json!({"panel": INSPECTOR})).unwrap();
        h.frames(frames);
        h.app.run(command, json!({"panel": INSPECTOR})).unwrap();
        h.frames(6);
        assert!(panel_body_shown(&h.app, INSPECTOR), "the panel shows again");
        assert_ne!(focused(&h), radius, "closed before it was drawn, then {command} after {frames} frames");
    }

    let mut h = Harness::new();
    h.app.session.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(h.app.session.active().is_none(), "no document is open");
    h.app.run("tool.options", json!({"tool": CORNER})).unwrap();
    h.frames(2);
    h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    h.frames(6);
    assert!(panel_body_shown(&h.app, INSPECTOR), "the panel shows the new document's options");
    assert_ne!(focused(&h), radius, "shown with no document open");
}

/// Of two panels that commands show while the dock draws, the last is the one in view: a closed panel, which waits for
/// its change to apply, gives way to one shown after it, whether the later command opens a flyout, activates a tab or
/// shows the options of a tool in a panel that is in view already.
#[test]
fn the_last_panel_shown_during_a_pass_is_the_one_in_view() {
    type Shown = fn(&mut Harness);
    let show_gradient: [(&str, Shown); 2] = [
        ("docked", |h| {
            h.app.run("window.panel.dock", json!({"panel": "gradient", "anchor": "layers"})).unwrap();
            h.app.run("window.panel.activate", json!({"panel": "gradient"})).unwrap();
        }),
        ("floating", |h| {
            h.app.run("window.panel.float", json!({"panel": "gradient", "x": 500, "y": 200})).unwrap();
        }),
    ];
    for (place, show) in show_gradient {
        let mut h = Harness::new();
        show(&mut h);
        h.frames(3);
        craft::ui::docking::open_requests::<String>(&h.ctx);
        h.app.run("window.panel", json!({"panel": INSPECTOR})).unwrap();
        assert_eq!(h.app.dock_rt.reveal.as_deref(), Some(INSPECTOR), "the closed panel waits for its change");
        h.app.run("tool.options", json!({"tool": "gradient"})).unwrap();
        craft::ui::docking::close_requests::<String>(&h.ctx);
        assert_eq!(h.app.dock_rt.reveal, None, "the Gradient panel is in view already, {place}");
    }
    for (command, params) in [("window.panel", json!({"panel": "color"})), ("window.panel.activate", json!({"panel": "color"}))] {
        let mut h = Harness::new();
        h.app.run("window.panel.dock", json!({"panel": INSPECTOR, "icon": true})).unwrap();
        h.app.run("window.panel.close", json!({"panel": INSPECTOR})).unwrap();
        h.frames(3);
        craft::ui::docking::open_requests::<String>(&h.ctx);
        h.app.run("window.panel", json!({"panel": INSPECTOR})).unwrap();
        assert_eq!(h.app.dock_rt.reveal.as_deref(), Some(INSPECTOR), "the closed panel waits for its change");
        h.app.run(command, params).unwrap();
        craft::ui::docking::close_requests::<String>(&h.ctx);
        assert_eq!((h.app.ui.open_panel.as_deref(), h.app.dock_rt.reveal.as_deref()), (Some("color"), None), "{command}");
    }
}
