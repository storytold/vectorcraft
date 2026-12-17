//! The Fill/Stroke chips (Control bar, Properties), their swatch and mixer popovers, the Transform
//! link and the Recolor quick action (M3.51).

use craft::color_ui::ui::{ColorPanelCommand, ColorPanelMode};
use craft::keymap::CommandRef;
use craft::ui::contract::{LeastWidth, Role, ShowContainer as _};
use craft::ui::layout_components::{Row, Stack};
use egui::{Key, Modifiers, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use super::panel_harness::{Panel, ROOM};
use crate::panels::color::PopupView;
use crate::{VectorcraftApp, chrome, panels};

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

fn fill_hex(app: &VectorcraftApp) -> String {
    panels::current_paints(app).0.color().map(|c| c.to_hex()).unwrap_or_default()
}

/// The Red swatch's name in the swatch popover.
const RED: &str = "Red, #ed1c24";

/// A point of the panel's room that holds no control.
fn outside() -> Pos2 {
    Pos2::new(ROOM.x - 5.0, ROOM.y - 5.0)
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

/// The Fill and Stroke chips above the docked Color panel.
fn chips_and_color_panel(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    Row::new().show(ui, |ui, _| {
        panels::paint_chip(app, ui, false);
        panels::paint_chip(app, ui, true);
    });
    Stack::new().width(LeastWidth::DockColumn).show(ui, |ui, _| panels::color::show(app, ui));
}

/// [`chips_and_color_panel`] on an RGB fill with recent colors, the Fill chip's Color Mixer open.
fn mixer_beside_the_color_panel() -> Panel {
    let mut app = app();
    app.run("paint.setStroke", json!({"color": "#993366", "keepModel": true})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
    let mut panel = Panel::new(app, chips_and_color_panel);
    open_mixer(&mut panel, "Fill");
    panel
}

/// Shift-clicks the chip named `chip`, which opens its Color Mixer. The chips come before the Color panel's wells of
/// the same names.
fn open_mixer(panel: &mut Panel, chip: &str) {
    panel.click_role_with(chip, Role::COLOR_WELL, Modifiers::SHIFT);
    assert!(panel.shows("Panel menu") && panel.shows_role(chip, Role::DIALOG), "the {chip} chip's Color Mixer is open");
}

/// How many Color panels show their options, and how many show Recent Colors.
fn options_and_recents(panel: &Panel) -> (usize, usize) {
    (panel.count_named("Red units"), panel.count_named("Recent Colors"))
}

/// Picks `item`, a plain, checked or radio row, in the menu of the open Color Mixer.
fn pick_in_mixer_menu(panel: &mut Panel, item: &str) {
    panel.click("Panel menu");
    let role = [Role::MENU_ITEM, Role::MENU_ITEM_CHECK_BOX, Role::MENU_ITEM_RADIO].into_iter().find(|role| panel.shows_role(item, *role));
    panel.click_role(item, role.unwrap_or_else(|| panic!("the menu has no {item:?}")));
}

/// Hide Options and Show Recent Colors picked in the Color Mixer's menu change the mixer alone, the menu's title
/// follows the mixer, and the Stroke chip's mixer shows the same view.
#[test]
fn the_color_mixers_view_is_its_own() {
    let mut panel = mixer_beside_the_color_panel();
    let one_recent = options_and_recents(&panel).1 / 2;
    assert_eq!(options_and_recents(&panel), (2, 2 * one_recent));
    assert!(one_recent > 0, "both show Recent Colors");
    pick_in_mixer_menu(&mut panel, "Show Recent Colors");
    assert_eq!(options_and_recents(&panel), (2, one_recent), "one row of the two is left");
    pick_in_mixer_menu(&mut panel, "Show Recent Colors");
    pick_in_mixer_menu(&mut panel, "Hide Options");
    assert_eq!(options_and_recents(&panel), (1, one_recent), "the mixer is compact");
    {
        let app = panel.app();
        assert!(!app.ui.color_panel.hide_options && app.ui.color_panel.recent_colors, "the Color panel keeps its view");
        assert!(app.ui.color_popup.hide_options && app.ui.color_popup.recent_colors);
    }
    panel.key(Key::Escape, Modifiers::NONE);
    open_mixer(&mut panel, "Stroke");
    assert_eq!(options_and_recents(&panel).0, 1, "the Stroke chip's mixer is compact too");
    pick_in_mixer_menu(&mut panel, "Show Options");
    assert_eq!(options_and_recents(&panel), (2, 2 * one_recent));
}

/// The Color panel's own menu commands leave the Color Mixer's view alone, and the color mode picked in the mixer is
/// the mode of both.
#[test]
fn the_color_panels_view_leaves_the_mixers_alone() {
    let mut panel = mixer_beside_the_color_panel();
    let hide = CommandRef::from(ColorPanelCommand::ToggleOptions);
    let recent = CommandRef::from(ColorPanelCommand::ShowRecentColors);
    panel.app().run(&hide.id, hide.params.clone()).unwrap();
    panel.app().run(&recent.id, recent.params.clone()).unwrap();
    panel.frame();
    assert_eq!(options_and_recents(&panel).0, 1, "the Color panel is compact, the mixer is not");
    {
        let app = panel.app();
        assert!(app.ui.color_panel.hide_options && !app.ui.color_panel.recent_colors);
        assert_eq!(app.ui.color_popup, PopupView::default());
    }
    panel.app().run(&hide.id, hide.params).unwrap();
    pick_in_mixer_menu(&mut panel, "HSB Sliders");
    assert_eq!(panel.app().ui.color_panel.mode, ColorPanelMode::HsbSliders);
    assert_eq!(options_and_recents(&panel).0, 0, "neither shows the RGB rows");
}

/// Hiding the Color Mixer's options keeps the pop-up's width, so its buttons stay under the pointer.
#[test]
fn the_color_mixer_keeps_its_width_when_its_options_hide() {
    let mut panel = mixer_beside_the_color_panel();
    let frame = |panel: &Panel| panel.rect_role("Fill", Role::DIALOG);
    let (shown, menu) = (frame(&panel), panel.rect("Panel menu"));
    pick_in_mixer_menu(&mut panel, "Hide Options");
    let hidden = frame(&panel);
    assert!((hidden.width() - shown.width()).abs() < 0.5, "{} then {}", shown.width(), hidden.width());
    assert!(hidden.height() < shown.height(), "the options are hidden");
    assert!((panel.rect("Panel menu").min - menu.min).length() < 0.5, "the menu button did not move");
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

/// Hide Options changed while the Swatches view is open leaves the popover's edges alone; the Color Mixer takes the
/// new height when it is shown next.
#[test]
fn mixer_options_do_not_resize_the_open_swatches_view() {
    let mut panel = mixer_beside_the_color_panel();
    {
        let mut app = panel.app();
        app.ui.swatches_panel.show_find = true;
        app.ui.swatches_panel.state.browser.filter = "No matching swatch".into();
    }
    panel.click("Swatches");
    panel.frame();
    assert_eq!(options_and_recents(&panel).0, 1, "only the docked Color panel shows its options");
    let before = panel.rect_role("Fill", Role::DIALOG);

    panel.app().ui.color_popup.hide_options = true;
    for _ in 0..2 {
        panel.frame();
        let after = panel.rect_role("Fill", Role::DIALOG);
        assert!(
            (before.min - after.min).length() < 0.5 && (before.max - after.max).length() < 0.5,
            "hiding mixer options moves the Swatches popover's edges: {before:?} -> {after:?}"
        );
    }

    panel.click("Color Mixer (Shift-click the chip)");
    panel.frame();
    assert!(panel.rect_role("Fill", Role::DIALOG).height() < before.height(), "the mixer applies the pending height change");
}

/// A Fill chip popover keeps its size when it changes between Swatches, Color Mixer and Gradient, and when a search
/// narrows the swatches, so its edges do not move under the pointer.
#[test]
fn the_chip_popover_keeps_its_size_across_views_and_searches() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    let mut panel = Panel::new(app, panels::properties::show);
    panel.click("Fill");
    assert!(panel.shows(RED), "the Swatches view is open");
    let frame = |panel: &Panel| panel.rect_role("Fill", Role::DIALOG);
    let views = ["Color Mixer (Shift-click the chip)", "Gradient", "Swatches"];
    for view in views {
        panel.click(view);
    }
    let first = frame(&panel);
    let same = |a: egui::Rect, b: egui::Rect| (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5;
    for view in views {
        panel.click(view);
        panel.frame();
        assert!(same(first, frame(&panel)), "{view} moves the popover's edges: {first:?} -> {:?}", frame(&panel));
    }
    panel.app().ui.swatches_panel.show_find = true;
    panel.frame();
    panel.frame();
    let found = frame(&panel);
    panel.app().ui.swatches_panel.state.browser.filter = "No matching swatch".into();
    panel.frame();
    panel.frame();
    assert!(same(found, frame(&panel)), "a search moves the popover's edges: {found:?} -> {:?}", frame(&panel));
}

#[test]
fn the_transform_link_opens_the_transform_panel() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let mut panel = Panel::new(app, panels::transform::link);
    assert!(!panel.shows("Scale Corners"));
    panel.click("Transform");
    assert!(panel.app().ui.transform_panel.popover, "the link opens the popover");
    for name in ["Scale Corners", "Scale Strokes & Effects", "Rotate"] {
        assert!(panel.shows(name), "the popover shows {name}");
    }
    // A click outside closes it.
    panel.click_at(outside());
    assert!(!panel.app().ui.transform_panel.popover);
    assert!(!panel.shows("Scale Corners"));
}
