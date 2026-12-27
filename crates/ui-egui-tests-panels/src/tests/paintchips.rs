//! The Fill/Stroke chips (Control bar, Properties), their swatch and mixer popovers, the Transform
//! link and the Recolor quick action (M3.51).

use craft::ui::contract::Role;
use egui::{Key, Modifiers, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use super::panel_harness::{Panel, ROOM};
use crate::{VectorcraftApp, chrome, panels};

include!("../../../ui-egui/src/tests/support/tests/paintchips.rs");

fn fill_hex(app: &VectorcraftApp) -> String {
    panels::current_paints(app).0.color().map(|c| c.to_hex()).unwrap_or_default()
}

#[test]
fn red_text_shows_a_red_toolbar_fill() {
    let mut app = app();
    app.run("text.create", json!({"x": 20, "y": 60, "text": "Red"})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    assert_eq!(fill_hex(&app), "#ff0000", "the type's fill is what the Fill proxy shows");
}

#[test]
fn a_popover_tile_click_sets_the_fill() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.toggleActive", json!({"fill": false})).unwrap();
    let mut panel = Panel::new(app, chrome::control_bar);
    // The Control bar ranks its groups out of a panel's width; a window's width shows Fill and Stroke.
    panel.room(egui::vec2(2200.0, 200.0));
    panel.click("Fill");
    assert!(panel.app().session.fill_active, "the Fill chip brings its proxy forward");
    // A colour swatch is named by its name and value.
    panel.click(RED);
    assert_eq!(fill_hex(&panel.app()), "#ed1c24");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.last().unwrap().label, "Fill Color", "through paint.setFill");
    // The Stroke chip: its proxy comes forward; Shift-click shows the mixer instead of swatches.
    panel.key(Key::Escape, Modifiers::NONE);
    panel.click_with("Stroke", Modifiers::SHIFT);
    assert!(!panel.app().session.fill_active);
    assert!(!panel.shows(RED), "no swatches in the mixer");
    assert!(panel.shows("Recent Colors"), "the Color panel's body");
}

/// The Properties panel has the Control bar's Fill and Stroke chips, with nothing selected too,
/// where they set up the next object drawn (Discord feedback).
#[test]
fn the_properties_panel_has_the_control_bars_fill_and_stroke() {
    let mut panel = Panel::new(app(), panels::properties::show);
    for name in ["Document", "Appearance", "Fill", "Stroke"] {
        assert!(panel.shows(name), "{name}");
    }
    assert!(panel.rect("Stroke").top() > panel.rect("Fill").bottom(), "Fill above Stroke");
    panel.click("Fill");
    panel.click(RED);
    assert_eq!(fill_hex(&panel.app()), "#ed1c24", "the next object's fill");
    panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    assert_eq!(fill_hex(&panel.app()), "#ed1c24", "the new rectangle (selected) has it");
    // With the rectangle selected: the same chips, under the Transform section.
    panel.key(Key::Escape, Modifiers::NONE);
    panel.click("Fill");
    panel.click("Black, #000000");
    assert_eq!(fill_hex(&panel.app()), "#000000");
    assert_eq!(panel.app().session.doc().unwrap().history.undo.last().unwrap().label, "Fill Color");
}

/// The fill's gradient stop colors, or `None` when the fill is not a gradient.
fn fill_stops(app: &VectorcraftApp) -> Option<Vec<String>> {
    match panels::current_paints(app).0 {
        vectorcraft_color::Paint::Gradient(g) => Some(g.gradient.stops.iter().map(|s| s.color.to_hex()).collect()),
        _ => None,
    }
}

/// On a gradient fill the Fill chip opens the Gradient panel on its stops: a stop picked there is the one the mixer
/// recolors, and the gradient keeps its other stop. Opening and closing the popover changes nothing.
#[test]
fn a_gradient_fills_chip_edits_its_stops() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    let mut panel = Panel::new(app, panels::properties::show);
    panel.click("Fill");
    assert!(panel.shows("Color stop 2 of 2"), "the gradient's stops");
    assert!(!panel.shows(RED), "not the swatches");
    panel.click_at(outside());
    assert!(!panel.shows("Color stop 2 of 2"), "closed");
    assert_eq!(fill_stops(&panel.app()), Some(vec!["#ff0000".to_string(), "#0000ff".to_string()]));
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo, "no step for opening and closing it");

    panel.click("Fill");
    panel.click("Color stop 2 of 2");
    assert_eq!(panel.app().session.shown_stop(), Some(1));
    panel.click("Color Mixer (Shift-click the chip)");
    panel.click("Black");
    assert_eq!(fill_stops(&panel.app()), Some(vec!["#ff0000".to_string(), "#000000".to_string()]), "the second stop takes the color");
    // The toggle still reaches the swatches.
    panel.click("Swatches");
    assert!(panel.shows(RED));
}

/// A solid fill's chip still opens the swatches; its Gradient view applies a gradient only when asked.
#[test]
fn a_solid_fills_chip_opens_the_swatches() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let mut panel = Panel::new(app, panels::properties::show);
    panel.click("Fill");
    assert!(panel.shows(RED));
    panel.click("Gradient");
    assert_eq!(fill_hex(&panel.app()), "#336699", "showing the Gradient panel changes no paint");
}

/// The Fill chip's Color view reserves room for a full Recent Colors list before the first spectrum pick, so picking
/// colors keeps the pop-up's size and leaves every chip fully visible.
#[test]
fn the_color_mixer_keeps_its_size_while_recent_colors_fill() {
    let mut panel = Panel::new(app(), panels::properties::show);
    open_mixer(&mut panel, "Fill");
    panel.frame();
    assert!(panel.app().session.recent_colors.is_empty(), "the mixer starts without recent colors");
    let opened = panel.rect_role("Fill", Role::DIALOG);
    let full = Session::RECENT_MAX;
    for pick in 0..full {
        let spectrum = panel.rect("Color Ramp");
        let fraction = 0.04 + 0.92 * pick as f32 / (full - 1) as f32;
        panel.click_at(egui::pos2(spectrum.left() + spectrum.width() * fraction, spectrum.center().y));
        panel.frame();
        let colors = panel.app().session.recent_colors.clone();
        assert_eq!(colors.len(), pick + 1, "the spectrum picks a new color");
        let now = panel.rect_role("Fill", Role::DIALOG);
        assert!((now.size() - opened.size()).length() < 0.5, "the mixer keeps its size after {} colors: {opened:?} -> {now:?}", pick + 1);
        for color in colors {
            let name = color.to_hex();
            let chip = panel.rect_role(&name, Role::LIST_BOX_OPTION);
            let visible = panel.seen_rect_role(&name, Role::LIST_BOX_OPTION).expect("the chip has visible bounds");
            assert!(
                chip.is_positive() && now.contains_rect(chip) && visible.contains_rect(chip),
                "the entire {name} chip shows after {} colors: {chip:?}, visible {visible:?} in {now:?}",
                pick + 1
            );
        }
    }
}
