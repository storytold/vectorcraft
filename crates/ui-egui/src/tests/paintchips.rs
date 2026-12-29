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

/// A red source square at (200, 200) and a selected square at (10, 10), with `fill` for the selected one.
fn source_and_target(fill: serde_json::Value) -> VectorcraftApp {
    let mut app = app();
    app.run("paint.setStroke", json!({"color": "#993366"})).unwrap();
    app.run("paint.setFill", json!({"color": "#cc2211"})).unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 50, "height": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", fill).unwrap();
    app
}

/// Clicks the canvas at (`x`, `y`) with the active tool.
fn click_art(app: &mut VectorcraftApp, x: f64, y: f64) {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let view = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        let requests = app.session.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
        crate::canvas::apply_requests(app, Ok(requests));
    }
}

/// #15774: the eyedropper in the Fill and Stroke popovers' Swatches and Color Mixer views closes the popover, and the
/// next click on the art gives its color to that paint of the selection, as one undo step, and brings the tool back.
#[test]
fn the_popover_eyedropper_samples_into_its_paint() {
    for (chip, mixer) in [("Fill", false), ("Fill", true), ("Stroke", false), ("Stroke", true)] {
        let mut panel = Panel::new(source_and_target(json!({"color": "#336699"})), chips_and_color_panel);
        let stroke = chip == "Stroke";
        if mixer {
            open_mixer(&mut panel, chip);
        } else {
            panel.click_role(chip, Role::COLOR_WELL);
        }
        let paints = panel.app().session.proxy_paints();
        panel.click(&format!("Eyedropper: click the art to sample the {}'s color", chip.to_lowercase()));
        panel.frame();
        assert!(panel.app().ui.paint_popover.is_none() && !panel.shows_role(chip, Role::DIALOG), "{chip}: the popover closes");
        assert_eq!(panel.app().session.tool_id(), "eyedropper");
        assert_eq!(panel.app().session.proxy_paints(), paints, "{chip}: nothing is painted before the pick");

        let steps = panel.app().session.doc().unwrap().history.undo.len();
        click_art(&mut panel.app(), 225.0, 225.0);
        let app = panel.app();
        assert_eq!(app.session.tool_id(), "selection", "{chip}: the tool comes back");
        let source = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].appearance.fill_paint().color();
        assert!(source.is_some(), "the source has a solid fill");
        let (fill, line) = app.session.proxy_paints();
        let (sampled, kept) = if stroke { ((line, fill), paints.0) } else { ((fill, line), paints.1) };
        assert_eq!(sampled.0.color(), source, "{chip}, mixer {mixer}: the sampled paint");
        assert_eq!(sampled.1, kept, "{chip}, mixer {mixer}: the other paint stays");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
    }
}

#[test]
fn the_popover_eyedropper_reports_a_failed_tool_choice_without_arming() {
    let mut app = source_and_target(json!({"color": "#336699"}));
    app.select_tool("eyedropper");
    let mut panel = Panel::new(app, chips_and_color_panel);
    panel.click_role("Fill", Role::COLOR_WELL);
    let error = "no eyedropper switch";
    panel.app().fail_next_tool_choice = Some(error.into());
    panel.click("Eyedropper: click the art to sample the fill's color");
    let app = panel.app();
    assert_eq!(app.session.tool_id(), "eyedropper");
    assert!(app.session.tool_options().get("paint").is_none());
    assert_eq!(app.ui.status, error);
}

/// The swatches a row of the Appearance panel opens have the same eyedropper, for that row alone.
#[test]
fn the_appearance_swatches_eyedropper_samples_into_its_row() {
    const FILL: &str = "Eyedropper: click the art to sample the fill's color";
    let fills = |app: &VectorcraftApp| {
        let node = panels::appearance::first_subject(app).unwrap();
        node.appearance.items.iter().filter(|item| item.is_fill()).map(|item| item.paint().color()).collect::<Vec<_>>()
    };
    let source = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].appearance.fill_paint().color();

    // Rows list the top fill first: the second one paints below it.
    let mut app = source_and_target(json!({"color": "#336699"}));
    app.run("appearance.addFill", json!({})).unwrap();
    let mut panel = Panel::new(app, panels::appearance::show);
    let before = fills(&panel.app());
    panel.app().run("paint.toggleActive", json!({"fill": false})).unwrap();
    panel.click_role_nth("Fill swatch", Role::COLOR_WELL, 1);
    panel.click(FILL);
    panel.frame();
    assert!(!panel.shows(FILL), "the swatches close");
    click_art(&mut panel.app(), 225.0, 225.0);
    let sampled = source(&panel.app());
    assert_ne!(before[0], sampled);
    assert_eq!(fills(&panel.app()), [sampled, before[1]], "the lower fill takes the color");
    assert_eq!(panel.app().session.tool_id(), "selection");

    // The Live Paint Bucket would take the sample as its own color.
    panel.app().select_tool("livePaintBucket");
    panel.click("Fill swatch");
    assert!(panel.app().ui.appearance_panel.swatches_for.is_some() && !panel.shows(FILL), "no eyedropper beside the bucket");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.app().select_tool("selection");

    // With nothing selected the row stands for new art.
    panel.app().run("select.set", json!({"ids": []})).unwrap();
    panel.app().run("paint.setStroke", json!({"color": "#336699"})).unwrap();
    panel.click("Stroke swatch");
    panel.click("Eyedropper: click the art to sample the stroke's color");
    click_art(&mut panel.app(), 225.0, 225.0);
    assert_eq!(panel.app().session.paint.stroke.color(), sampled, "the stroke for new art");

    // Type without a fill row of its own paints its characters; with one, the pick would go to that row.
    let id = panel.app().run("text.create", json!({"x": 20, "y": 120, "text": "Type"})).unwrap()["id"].as_u64().unwrap();
    panel.app().run("paint.setFill", json!({"color": "#336699"})).unwrap();
    panel.click("Characters fill swatch");
    panel.click(FILL);
    click_art(&mut panel.app(), 225.0, 225.0);
    assert_eq!(panel.app().session.proxy_paints().0.color(), sampled, "the characters' fill");
    panel.app().run("appearance.addFill", json!({})).unwrap();
    panel.click("Characters fill swatch");
    assert!(panel.app().ui.appearance_panel.swatches_for.is_some(), "the characters' swatches are open");
    assert!(!panel.shows(FILL), "no eyedropper for the characters under a fill row");

    panel.key(Key::Escape, Modifiers::NONE);
    panel.app().select_tool("type");
    panel.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
    panel.click("Fill swatch");
    assert!(matches!(panel.app().ui.appearance_panel.swatches_for, Some(panels::appearance::RowKey::Item(_))), "the fill row's swatches are open");
    assert!(!panel.shows(FILL), "no eyedropper for the fill row while characters are highlighted");
}

#[test]
fn the_appearance_fill_swatches_hide_the_eyedropper_for_different_stacks() {
    let mut app = source_and_target(json!({"color": "#cc2211"}));
    app.run("appearance.addFill", json!({})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut panel = Panel::new(app, panels::appearance::show);
    assert!(panel.shows("Mixed Appearances"));
    panel.click_role("Fill swatch", Role::COLOR_WELL);
    assert!(matches!(panel.app().ui.appearance_panel.swatches_for, Some(panels::appearance::RowKey::Item(_))));
    assert!(!panel.shows("Eyedropper: click the art to sample the fill's color"));
}

/// On a gradient the Color Mixer edits a stop, and its eyedropper samples into that stop; the Swatches view's replaces
/// the whole fill, as a swatch does, and the Gradient view keeps to the eyedropper of its stop row.
#[test]
fn the_mixers_eyedropper_samples_into_the_gradient_stop_it_edits() {
    let gradient = json!({"gradient": {"kind": "linear"}});
    let mut panel = Panel::new(source_and_target(gradient.clone()), chips_and_color_panel);
    let stops = |app: &VectorcraftApp| match app.session.proxy_paints().0 {
        vectorcraft_color::Paint::Gradient(g) => g.gradient.stops.iter().map(|stop| stop.color).collect::<Vec<_>>(),
        other => panic!("the fill is no gradient: {other:?}"),
    };
    let before = stops(&panel.app());
    open_mixer(&mut panel, "Fill");
    panel.click("Eyedropper: click the art to sample the stop's colour");
    click_art(&mut panel.app(), 225.0, 225.0);
    let after = stops(&panel.app());
    assert_ne!(after[0], before[0], "the first stop, which the mixer shows, takes the color");
    assert_eq!(after[1..], before[1..], "the other stops stay");
    assert_eq!(panel.app().session.tool_id(), "selection");

    let fill_dropper = "Eyedropper: click the art to sample the fill's color";
    let mut panel = Panel::new(source_and_target(gradient), chips_and_color_panel);
    panel.click_role("Fill", Role::COLOR_WELL);
    assert!(!panel.shows(fill_dropper), "the Gradient view");
    panel.click("Swatches");
    panel.click(fill_dropper);
    click_art(&mut panel.app(), 225.0, 225.0);
    assert!(matches!(panel.app().session.proxy_paints().0, vectorcraft_color::Paint::Solid { .. }), "the whole fill is replaced");
}

#[test]
fn the_mixers_eyedropper_samples_into_the_selected_or_first_freeform_point() {
    for clear_selection in [false, true] {
        let mut app = source_and_target(json!({"color": "#336699"}));
        let source = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].appearance.fill_paint().color().unwrap();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [35, 35], "color": "#0000ff"})).unwrap();
        let mut index = app.session.selected_freeform_point().unwrap();
        assert!(index > 0);
        if clear_selection {
            app.run("paint.freeform.selectPoint", json!({"index": null})).unwrap();
            assert_eq!(app.session.selected_freeform_point(), None);
            index = 0;
        }
        let mut expected = app.session.proxy_freeform(false).unwrap().0.points;
        assert_ne!(expected[index].color, source);
        expected[index].color = source;

        let mut panel = Panel::new(app, chips_and_color_panel);
        open_mixer(&mut panel, "Fill");
        panel.click("Eyedropper: click the art to sample the point's colour");
        click_art(&mut panel.app(), 225.0, 225.0);
        let app = panel.app();
        assert_eq!(app.session.proxy_freeform(false).unwrap().0.points, expected, "clear selection: {clear_selection}");
        assert_eq!(app.session.tool_id(), "selection");
    }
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
