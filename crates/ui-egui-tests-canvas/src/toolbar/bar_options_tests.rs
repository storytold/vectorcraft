//! The Control bar's settings of the tools whose options are otherwise in a dialog, a panel or the preferences.

use craft::ui::contract::Role;
use egui::{Key, Modifiers, vec2};
use serde_json::{Value, json};
use vectorcraft_ui_egui::testing::steps::AppSteps;
use vectorcraft_ui_egui::toolbar::control_bar_options;

use super::*;
use crate::tests::panel_harness::Panel;

fn bar_with(tool: &str) -> Panel {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("tool.select", json!({ "tool": tool })).unwrap();
    let mut panel = Panel::new(app, control_bar_options);
    panel.room(vec2(2200.0, 300.0));
    panel.frame();
    panel
}

fn option(panel: &Panel, key: &str) -> Value {
    panel.app().session.tool_options()[key].clone()
}

fn enter(panel: &mut Panel, name: &str, value: &str) {
    panel.click_role(name, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text(value);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
}

/// A number typed in the bar is the tool's option, in the unit the option keeps, and changes no document.
#[test]
fn a_number_in_the_bar_sets_the_tools_option() {
    for (tool, name, typed, key, stored) in [
        ("eraser", "Size", "24", "size", 24.0),
        ("blobBrush", "Roundness", "40", "roundness", 40.0),
        ("pencil", "Fidelity", "7", "fidelity", 7.0),
        ("warp", "Intensity", "35", "intensity", 0.35),
        ("symbolSprayer", "Diameter", "90", "diameter", 90.0),
        ("shapeBuilder", "Gap Length", "5", "gapLength", 5.0),
        ("arc", "Slope", "-20", "slope", -20.0),
    ] {
        let mut panel = bar_with(tool);
        if tool == "shapeBuilder" {
            panel.app().run("tool.setOption", json!({"key": "gapDetection", "value": true})).unwrap();
            panel.frame();
        }
        let before = panel.app().session.active().unwrap().doc.clone();
        assert_ne!(option(&panel, key), json!(stored), "{tool} starts with another value");
        enter(&mut panel, name, typed);
        assert_eq!(option(&panel, key).as_f64(), Some(stored), "{tool}: {name}");
        assert_eq!(panel.app().session.active().unwrap().doc, before, "{tool}: the document stays as it was");
    }
}

/// A switch in the bar flips the option, and one that another setting depends on dims that setting while it is off.
#[test]
fn a_switch_in_the_bar_sets_the_option_and_dims_what_needs_it() {
    let mut panel = bar_with("shapeBuilder");
    assert_eq!(option(&panel, "gapDetection"), json!(false));
    assert!(!panel.enabled_role("Gap Length", Role::SPIN_BUTTON), "Gap Length needs Gap Detection");
    panel.click("Gap Detection");
    panel.frame();
    assert_eq!(option(&panel, "gapDetection"), json!(true));
    assert!(panel.enabled_role("Gap Length", Role::SPIN_BUTTON));

    let mut panel = bar_with("warp");
    assert!(panel.enabled_role("Intensity", Role::SPIN_BUTTON));
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    panel.frame();
    assert!(!panel.enabled_role("Intensity", Role::SPIN_BUTTON), "the pen's pressure sets the intensity");
}

/// The settings that are preferences or options of a command are set where their dialogs and panels read them.
#[test]
fn settings_kept_outside_the_tool_are_set_where_their_dialogs_read_them() {
    let mut panel = bar_with("scale");
    let before = panel.app().session.prefs.scale_corners;
    panel.click("Scale Corners");
    panel.frame();
    assert_eq!(panel.app().session.prefs.scale_corners, !before);

    let mut panel = bar_with("magicWand");
    enter(&mut panel, "Tolerance", "12");
    let options = panel.app().session.execute("magicWand.options", &json!({})).unwrap();
    assert_eq!(options["fillTolerance"].as_f64(), Some(12.0));

    let mut panel = bar_with("eyedropper");
    let before = panel.app().session.prefs.eyedropper.sample_size;
    panel.click_role("Raster Sample Size", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_ne!(panel.app().session.prefs.eyedropper.sample_size, before);

    let mut panel = bar_with("blend");
    panel.app().run("object.blend.options", json!({"steps": 4, "defaults": true})).unwrap();
    panel.frame();
    enter(&mut panel, "Steps", "9");
    let saved = panel.app().session.prefs.blend_options.unwrap_or_default().spacing;
    assert_eq!(saved, vectorcraft_doc::BlendSpacing::Steps(9));
}

/// The button opens the tool's whole settings. A tool without settings, or with a one-time command on its double-click,
/// has no button.
#[test]
fn the_button_opens_the_tools_settings() {
    let mut panel = bar_with("eraser");
    panel.click("Eraser Tool Settings…");
    panel.frame();
    let dialogs = panel.app().dialogs().map(|host| host.with(|host| host.open_dialogs().len()));
    assert_eq!(dialogs, Some(1), "the Eraser Tool Options dialog is open");
    for tool in ["hand", "mesh", "scale", "knife"] {
        let panel = bar_with(tool);
        assert!(!panel.names().iter().any(|name| name.ends_with("Settings…")), "{tool}: {:?}", panel.names());
    }
}

/// A value typed for one tool and not finished goes when another tool with the same field is picked.
#[test]
fn an_unfinished_value_does_not_move_to_the_next_tool() {
    let mut panel = bar_with("eraser");
    panel.app().run("tool.setOption", json!({"tool": "blobBrush", "key": "size", "value": 14})).unwrap();
    panel.click_role("Size", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
    panel.app().run("tool.select", json!({"tool": "blobBrush"})).unwrap();
    panel.frame();
    panel.type_text("7");
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_eq!(option(&panel, "size").as_f64(), Some(7.0), "the Blob Brush takes 7, not the 3+ typed for the Eraser");
    assert_eq!(panel.app().session.tool_options_of("eraser")["size"].as_f64(), Some(10.0));
}
