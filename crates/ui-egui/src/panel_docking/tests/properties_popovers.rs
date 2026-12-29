//! The Properties panel's popovers while the dock shows and hides the panel: one left open closes with the panel, and
//! one opened in a flyout or on a revealed edge stays open.

use egui::accesskit::Role;

use super::*;

/// The center of the node of `role` named `label` that is highest in the last frame: the Tools panel has a Fill chip
/// below the one in Properties.
fn center_of(h: &Harness, label: &str, role: Role) -> Pos2 {
    let named = h.nodes.iter().filter(|(_, node)| node.role() == role && node.label() == Some(label));
    let highest = named.filter_map(|(_, node)| node.bounds()).min_by(|a, b| a.y0.total_cmp(&b.y0));
    let bounds = highest.unwrap_or_else(|| panic!("{label} is drawn"));
    pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32)
}

/// Draws frames until a closed popover has faded out.
fn settle(h: &mut Harness) {
    h.frames(3);
    h.time += 1.0;
    h.frames(2);
}

fn open_grid_options(h: &mut Harness) {
    h.click(center_of(h, "Grid Options", Role::Button));
    settle(h);
    assert!(grid_options_open(h), "a click on the button opens the popover, and it stays open");
}

fn grid_options_open(h: &Harness) -> bool {
    h.node_named("Force Snap to Grid").is_some()
}

#[test]
fn transparency_grid_toggle_follows_the_default_while_properties_is_open() {
    use egui::accesskit::Toggled;

    let mut h = Harness::new();
    h.app.run("file.new", json!({"width": 400, "height": 300, "profile": null})).unwrap();
    h.frames(3);

    let grid_state = |h: &Harness| {
        h.nodes
            .iter()
            .map(|(_, node)| node)
            .find(|node| {
                node.role() == Role::Button && matches!(node.label(), Some("Show Transparency Grid" | "Hide Transparency Grid"))
            })
            .expect("the open Properties panel has a transparency grid button")
            .toggled()
    };

    assert_eq!(grid_state(&h), Some(Toggled::False));
    for (on, toggled) in [(true, Toggled::True), (false, Toggled::False)] {
        h.app.run("prefs.set", json!({"key": "transparencyGridByDefault", "value": on})).unwrap();
        h.frames(2);
        assert_eq!(grid_state(&h), Some(toggled));
    }
}

/// Grid Options left open closes when Properties goes out of view, and stays closed when the panel shows again.
#[test]
fn grid_options_stays_closed_after_properties_was_hidden() {
    let panel = || json!({"panel": "properties"});
    let ways = [
        ("closed", ("window.panel.close", panel()), ("window.panel", panel())),
        ("behind a tab", ("window.panel.activate", json!({"panel": "layers"})), ("window.panel.activate", panel())),
        (
            "minimized",
            ("window.panel.minimize", json!({"panel": "properties", "minimized": true})),
            ("window.panel.minimize", json!({"panel": "properties", "minimized": false})),
        ),
        ("hidden with the panels", ("window.dock", json!({})), ("window.dock", json!({}))),
    ];
    for (name, (hide, hide_params), (show, show_params)) in ways {
        let mut h = Harness::new();
        open_grid_options(&mut h);
        h.app.run(hide, hide_params).unwrap();
        settle(&mut h);
        assert!(h.node_named("Grid Options").is_none(), "{name}: Properties is out of view");
        h.app.run(show, show_params).unwrap();
        settle(&mut h);
        assert!(h.node_named("Grid Options").is_some(), "{name}: Properties shows again");
        assert!(!grid_options_open(&h), "{name}: the popover does not open by itself");
        open_grid_options(&mut h);
    }
}

/// Properties also shows in the flyout of a collapsed dock, and on the window edge that a peek reveals while Tab hides
/// the panels. Grid Options stays open there, and closes with the flyout or the peek.
#[test]
fn grid_options_stays_open_in_a_flyout_and_on_a_revealed_edge() {
    let flyout = |h: &mut Harness| h.app.run("window.panel", json!({"panel": "properties"})).unwrap();
    let mut h = Harness::new();
    h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    flyout(&mut h);
    h.frames(3);
    open_grid_options(&mut h);
    flyout(&mut h);
    settle(&mut h);
    assert_eq!(h.app.ui.open_panel, None, "the command puts the flyout away");
    flyout(&mut h);
    settle(&mut h);
    assert!(h.node_named("Grid Options").is_some() && !grid_options_open(&h), "the flyout shows without the popover");

    let peek = |h: &mut Harness, side: Value| h.app.run("window.panels.peek", json!({"side": side})).unwrap();
    let mut h = Harness::new();
    h.hide_panels(ChromeToggle::Panels);
    peek(&mut h, json!("right"));
    h.frames(3);
    open_grid_options(&mut h);
    peek(&mut h, Value::Null);
    settle(&mut h);
    assert!(h.node_named("Grid Options").is_none(), "the peek ends");
    peek(&mut h, json!("right"));
    settle(&mut h);
    assert!(h.node_named("Grid Options").is_some() && !grid_options_open(&h), "the next peek shows without the popover");
}

/// The popovers for a selection close with the panel too: More Options, the Global Edit Options, the Stroke link's and
/// the Fill chip's.
#[test]
fn a_selections_popovers_stay_closed_after_properties_was_hidden() {
    type Case = (&'static str, fn(&mut Harness), fn(&Harness) -> bool);
    let cases: [Case; 4] = [
        ("More Options", |h| h.app.ui.properties_panel.more_options_open = true, |h| h.app.ui.properties_panel.more_options_open),
        ("Global Edit Options", |h| h.app.ui.properties_panel.global_edit_open = true, |h| h.app.ui.properties_panel.global_edit_open),
        ("Stroke", |h| h.click(center_of(h, "Stroke", Role::Link)), |h| h.node_named("Stroke Options").is_some()),
        ("Fill", |h| h.click(center_of(h, "Fill", Role::ColorWell)), |h| h.app.ui.paint_popover.is_some()),
    ];
    for (name, open, is_open) in cases {
        let mut h = Harness::new();
        // The Control bar has a Fill chip of its own.
        h.app.ui.control_bar = false;
        h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 120, "height": 100})).unwrap();
        h.frames(3);
        open(&mut h);
        settle(&mut h);
        assert!(is_open(&h), "{name} is open");
        h.app.run("window.panel.close", json!({"panel": "properties"})).unwrap();
        settle(&mut h);
        h.app.run("window.panel", json!({"panel": "properties"})).unwrap();
        settle(&mut h);
        assert!(!is_open(&h), "{name} does not open by itself");
    }
}
