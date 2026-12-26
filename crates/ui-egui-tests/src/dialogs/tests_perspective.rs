//! Perspective Grid dialogs: Define Grid, the presets manager and the tool options.

use craft::ui::contract::Role;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../../../ui-egui/src/tests/support/dialogs/tests_perspective.rs");

/// In each Define Grid section the labels share one column, so every control starts at the same x whatever the length
/// of its own label.
#[test]
fn define_grid_controls_start_at_one_left_edge_in_each_section() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    panel.frame();
    let settings = [
        ("Type:", Role::COMBO_BOX),
        ("Units:", Role::COMBO_BOX),
        ("Scale:", Role::COMBO_BOX),
        ("Gridline every:", Role::SPIN_BUTTON),
        ("Viewing Angle:", Role::SPIN_BUTTON),
        ("Viewing Distance:", Role::SPIN_BUTTON),
        ("Horizon Height:", Role::SPIN_BUTTON),
    ];
    let colors = [("Left Grid:", Role::COLOR_WELL), ("Right Grid:", Role::COLOR_WELL), ("Horizontal Grid:", Role::COLOR_WELL)];
    for section in [&settings[..], &colors[..]] {
        let lefts: Vec<(&str, f32)> = section.iter().map(|(name, role)| (*name, panel.rect_role(name, *role).left())).collect();
        let (first, x) = lefts[0];
        for (name, left) in &lefts {
            assert!((left - x).abs() < 0.5, "{name} starts at x {left}, {first} at x {x}");
        }
    }
}

#[test]
fn perspective_preset_menus_list_the_views_of_each_type() {
    let app = app();
    let entries = crate::menus::menu_entries(&app);
    let under = |sub: &str| entries.iter().filter(|e| e.path.iter().any(|p| p == sub)).map(|e| e.label.clone()).collect::<Vec<_>>();
    assert_eq!(under("One Point Perspective"), ["[1P-Normal View]", "[1P-Low View]", "[1P-High View]"]);
    assert_eq!(under("Three Point Perspective"), ["[3P-Normal View]", "[3P-Low View]"]);
    let presets = entries.iter().find(|e| e.command.as_deref() == Some("ui.perspectivePresetsDialog")).unwrap();
    assert_eq!((presets.label.as_str(), presets.path.first().map(String::as_str)), ("Perspective Grid Presets…", Some("Edit")));
}

#[test]
fn perspective_grid_view_toggles_flip_their_labels_and_checks() {
    use crate::menus::{checked, dynamic_label};
    let mut app = app();
    assert_eq!(dynamic_label(&app, "perspective.grid.show", ""), "Show Grid");
    assert_eq!(checked(&app, "perspective.grid.snap", &Value::Null), Some(true), "Snap to Grid is on by default");
    app.run("perspective.grid.show", json!({})).unwrap();
    app.run("perspective.grid.rulers", json!({})).unwrap();
    app.run("perspective.grid.lock", json!({})).unwrap();
    app.run("perspective.grid.lockStation", json!({})).unwrap();
    app.run("perspective.grid.snap", json!({})).unwrap();
    assert_eq!(
        ["perspective.grid.show", "perspective.grid.rulers", "perspective.grid.lock"].map(|id| dynamic_label(&app, id, "")),
        ["Hide Grid", "Hide Rulers", "Unlock Grid"]
    );
    assert_eq!(checked(&app, "perspective.grid.lockStation", &Value::Null), Some(true));
    assert_eq!(checked(&app, "perspective.grid.snap", &Value::Null), Some(false));
    let entries = crate::menus::menu_entries(&app);
    let labels: Vec<&str> = entries.iter().filter(|e| e.path.last().is_some_and(|p| p == "Perspective Grid")).map(|e| e.label.as_str()).collect();
    assert_eq!(&labels[..6], ["Hide Grid", "Hide Rulers", "Snap to Grid", "Unlock Grid", "Lock Station Point", "Define Grid…"]);
}
