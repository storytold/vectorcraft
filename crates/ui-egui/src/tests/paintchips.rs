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
use crate::{VectorcraftApp, panels};

include!("../tests/support/tests/paintchips.rs");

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
