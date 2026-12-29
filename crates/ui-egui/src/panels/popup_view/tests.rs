use craft::ui::contract::Role;
use egui::{Event, Key, Modifiers, Rect, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::panels::{self, popup_view};
use crate::tests::panel_harness::Panel;

include!("../../tests/support/panels/popup_view/tests.rs");

fn open_popup_menu(bar: &mut Panel, bar_menu: Rect) {
    let first = bar.rect_role("Panel menu", Role::BUTTON);
    let index = usize::from(first == bar_menu);
    bar.click_role_nth("Panel menu", Role::BUTTON, index);
}

#[test]
fn a_panic_in_a_popup_restores_the_docked_panels_options() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let mut app = app_with_rect();
    app.ui.character_hide_options = true;
    let panic = catch_unwind(AssertUnwindSafe(|| {
        popup_view::with(&mut app, |app| {
            assert!(!app.ui.character_hide_options, "the popup starts with its own options");
            app.ui.paragraph_hide_options = true;
            panic!("the popup body did not finish");
        });
    }));
    assert!(panic.is_err());
    assert!(app.ui.character_hide_options, "the docked panel keeps its options");
    assert!(!app.ui.paragraph_hide_options, "the popup does not change the docked panel's options");
    popup_view::with(&mut app, |app| assert!(app.ui.paragraph_hide_options, "the popup keeps its last options"));
}

/// Showing Font Height and Snap to Glyph in one Character view does not change the other view or enable snapping.
#[test]
fn character_pop_up_keeps_its_font_height_and_glyph_sections() {
    let mut app = app_with_rect();
    let options = ["fontHeight", "snapToGlyph"];
    let shown = |app: &VectorcraftApp| [app.ui.character_font_height, app.ui.snap_to_glyph_options, app.ui.snap_to_glyph_reveal];
    let toggle = |app: &mut VectorcraftApp| {
        for option in options {
            app.run("ui.character.show", json!({"option": option})).unwrap();
        }
    };
    toggle(&mut app);
    assert_eq!(shown(&app), [true, true, true]);
    popup_view::with(&mut app, |app| {
        assert_eq!(shown(app), [false, false, false], "the docked Character sections do not leak into the pop-up");
        toggle(app);
        assert_eq!(shown(app), [true, true, true]);
        app.ui.snap_to_glyph_reveal = false;
    });
    assert_eq!(shown(&app), [true, true, true], "the docked reveal is still pending");
    toggle(&mut app);
    assert_eq!(shown(&app), [false, false, false]);
    popup_view::with(&mut app, |app| {
        assert_eq!(shown(app), [true, true, false], "the pop-up remembers its own sections");
        assert!(!app.ui.view.snap_to_glyph);
    });
}

/// The menu of the Fill chip's Swatches pop-up sets the pop-up's own view, find field and Recent Colors row, and the
/// panel's menu sets the panel's alone.
#[test]
fn the_swatches_pop_up_has_its_own_view_and_recent_colors() {
    let mut app = app_with_rect();
    app.run("paint.setFill", json!({"color": "#2467b2"})).unwrap();
    let mut bar = control_bar(app);
    let bar_menu = bar.rect_role("Panel menu", Role::BUTTON);
    bar.click("Fill");
    assert!(bar.shows("Recent Colors"), "the pop-up starts with Recent Colors");
    for row in ["Small List View", "Show Recent Colors", "Show Find Field"] {
        open_popup_menu(&mut bar, bar_menu);
        click_popup_menu_item(&mut bar, row);
        bar.key(Key::Escape, Modifiers::NONE);
        if !bar.shows("Show Swatch Kinds") {
            bar.click("Fill");
        }
    }
    assert!(!bar.shows("Recent Colors"), "unchecked in the pop-up's menu");
    {
        let app = &mut *bar.app();
        assert_eq!(views(app, "swatches"), [json!("mediumThumb"), json!("smallList")]);
        assert!(app.ui.swatches_show_recent_colors && !app.ui.swatches_popup_show_recent_colors);
        popup_view::with(app, |app| assert!(!app.ui.swatches_show_recent_colors, "the pop-up's row is off"));
        app.run("ui.panelView", json!({"panel": "swatches", "view": "largeThumb"})).unwrap();
        app.run("ui.swatches.showRecent", Value::Null).unwrap();
        app.run("ui.swatches.showRecent", json!({"popup": true})).unwrap();
        assert_eq!(views(app, "swatches"), [json!("largeThumb"), json!("smallList")]);
    }
    bar.frame();
    assert!(bar.shows("Recent Colors"), "the panel's menu hides the panel's row alone");
}

/// The menu of the Control bar's Graphic Styles pop-up sets the pop-up's own view and previews.
#[test]
fn the_graphic_styles_pop_up_has_its_own_view_and_previews() {
    let mut app = app_with_rect();
    app.run("ui.panelView", json!({"panel": "graphicStyles", "view": "largeList"})).unwrap();
    let mut bar = control_bar(app);
    let bar_menu = bar.rect_role("Panel menu", Role::BUTTON);
    bar.click_role("Style:", Role::LINK);
    assert!(bar.shows("Break Link to Graphic Style"), "the Graphic Styles pop-up opens");
    open_popup_menu(&mut bar, bar_menu);
    click_popup_menu_item(&mut bar, "Small List View");
    assert_eq!(views(&mut bar.app(), "graphicStyles"), [json!("largeList"), json!("smallList")]);
    let checked = |app: &VectorcraftApp, popup: bool| {
        let mut states = Default::default();
        panels::graphic_styles::menu_states(app, &mut states);
        let row = craft::keymap::CommandRef::new("ui.graphicStyles.text");
        let row = if popup { popup_view::command(row) } else { row };
        states.get(&row).and_then(|state| state.is_checked())
    };
    let mut app = bar.app();
    let before = (checked(&app, false), checked(&app, true));
    app.run("ui.graphicStyles.text", json!({"popup": true})).unwrap();
    assert_eq!(checked(&app, false), before.0, "the panel keeps its previews");
    assert_ne!(checked(&app, true), before.1, "the pop-up's previews change");
}

/// A dash scrubbed in a Stroke pop-up keeps its gesture while the docked Stroke panel, with its options hidden, draws
/// in the same frames.
#[test]
fn a_scrub_in_the_stroke_pop_up_outlives_a_docked_panel_with_hidden_options() {
    fn both(app: &mut VectorcraftApp, ui: &mut Ui) {
        use craft::ui::runtime::env::{ScrubDrags, with_env};
        ui.push_id("docked", |ui| panels::stroke::show(app, ui));
        with_env(
            ui,
            |env| {
                env.values.set(ScrubDrags::FieldAndLabel);
            },
            |ui| popup_view::show(app, ui, panels::stroke::show),
        );
    }
    let mut app = app_with_rect();
    app.run("select.none", json!({})).unwrap();
    app.run("stroke.set", json!({"dash": [12, 12]})).unwrap();
    app.run("ui.stroke.options", Value::Null).unwrap();
    let dash = |panel: &Panel| panels::current_stroke(&panel.app()).unwrap().dash.unwrap().pattern[0];
    let mut panel = Panel::new(app, both);
    let before = dash(&panel);
    panel.drag_hold_role("Dash 1", Role::SPIN_BUTTON, vec2(12.0, 0.0));
    let first = dash(&panel);
    assert!(first > before, "the scrub starts: {before} to {first}");
    let at = panel.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    panel.frame_with(vec![Event::PointerMoved(at + vec2(24.0, 0.0))]);
    assert!(dash(&panel) > first, "the scrub goes on");
}

/// The Control bar's Character popup keeps the docked panel's two-column layout for the scale fields.
#[test]
fn character_link_uses_the_docked_character_layout() {
    let mut app = app_with_rect();
    app.run("text.create", json!({"x": 20, "y": 100, "text": "Type"})).unwrap();
    let mut docked_app = app_with_rect();
    docked_app.run("text.create", json!({"x": 20, "y": 100, "text": "Type"})).unwrap();
    let mut docked = Panel::new(docked_app, panels::character::show);
    docked.room(vec2(500.0, 1200.0));
    docked.frame();
    let mut bar = control_bar(app);
    bar.click_role("Character:", Role::LINK);
    bar.frame();
    for panel in [&docked, &bar] {
        let horizontal = panel.rect("Horizontal scale");
        let vertical = panel.rect("Vertical scale");
        assert!(vertical.center().x < horizontal.center().x, "scale fields share a row");
        assert!((vertical.center().y - horizontal.center().y).abs() < 4.0);
    }
}
