use craft::ui::contract::Role;
use egui::{Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::panels::{self};
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/popup_view/tests.rs");

/// Whether `control` shows in the pop-up that a click on `opener` opens.
fn pop_up_shows(app: VectorcraftApp, opener: &str, control: &str) -> bool {
    let mut bar = control_bar(app);
    assert!(!shows_option(&bar, control), "{opener} {control}: shows before the pop-up opens");
    if bar.shows_role(opener, Role::LINK) {
        bar.click_role(opener, Role::LINK);
    } else {
        bar.click(opener);
    }
    bar.frame();
    shows_option(&bar, control)
}

fn shows_option(panel: &Panel, option: &str) -> bool {
    // The menu buttons of the number fields have the name of the Presets picker.
    if option == "Presets" { panel.shows_role(option, Role::COMBO_BOX) } else { panel.shows(option) }
}

/// Hide Options in a panel's menu leaves the options of that panel's Control bar pop-up, which has no Show Options,
/// in place, and hides them in the panel.
#[test]
fn hide_options_of_a_panel_leaves_its_pop_up_whole() {
    type Draw = fn(&mut VectorcraftApp, &mut Ui);
    type Case = (fn() -> VectorcraftApp, &'static str, Value, &'static str, &'static str, Draw);
    let type_app = || {
        let mut app = app_with_rect();
        app.run("text.create", json!({"x": 20, "y": 100, "text": "Type"})).unwrap();
        app
    };
    let gradient_app = || {
        let mut app = app_with_rect();
        app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
        app
    };
    let cases: [Case; _] = [
        (app_with_rect, "ui.transform.hideOptions", Value::Null, "Transform", "Scale Corners", panels::transform::show),
        (app_with_rect, "ui.stroke.options", Value::Null, "Stroke:", "Dashed line", panels::stroke::show),
        (app_with_rect, "ui.transparency.options", Value::Null, "Opacity:", "Isolate Blending", panels::transparency::show),
        (app_with_rect, "ui.transparency.thumbnails", Value::Null, "Opacity:", "Opacity Mask", panels::transparency::show),
        (type_app, "ui.character.show", json!({"option": "options"}), "Character:", "Baseline shift", panels::character::show),
        (type_app, "ui.paragraph.show", Value::Null, "Paragraph:", "Hyphenate", panels::paragraph::show),
        (gradient_app, "ui.gradient.toggleOptions", Value::Null, "Fill", "Edit Gradient", panels::gradient::show),
        (gradient_app, "ui.gradient.togglePresets", Value::Null, "Fill", "Presets", panels::gradient::show),
    ];
    for (app, hide, params, opener, option, draw) in cases {
        assert!(shows_option(&Panel::new(app(), draw), option), "{hide}: the panel shows {option} to start with");
        let mut hidden = app();
        hidden.run(hide, params.clone()).unwrap();
        assert!(!shows_option(&Panel::new(hidden, draw), option), "{hide}: the panel hides {option}");
        let mut hidden = app();
        hidden.run(hide, params).unwrap();
        assert!(pop_up_shows(hidden, opener, option), "{hide}: the {opener} pop-up keeps {option}");
    }
}

/// Show Swatch Kinds in the pop-up's footer filters the pop-up; the docked panel keeps every kind.
#[test]
fn show_swatch_kinds_in_the_pop_up_leaves_the_panel_unfiltered() {
    const RED: &str = "Red, #ed1c24";
    let mut bar = control_bar(app_with_rect());
    bar.click("Fill");
    assert!(bar.shows(RED));
    bar.click("Show Swatch Kinds");
    click_popup_menu_item(&mut bar, "Show Gradient Swatches");
    bar.frame();
    assert!(!bar.shows(RED), "the pop-up shows gradients alone");
    let app = bar.app().ui.clone();
    let mut docked = app_with_rect();
    docked.ui = app;
    docked.ui.paint_popover = None;
    let mut panel = Panel::new(docked, panels::swatches::show);
    panel.frame();
    assert!(panel.shows(RED), "the panel keeps its colors");
}

/// `ui.panelView` refuses a `popup` that is no switch, and one for the Symbols panel, which has no pop-up; neither
/// changes a view.
#[test]
fn a_bad_popup_param_changes_no_view() {
    let mut app = app_with_rect();
    let before = (views(&mut app, "swatches"), app.ui.symbols_view);
    for bad in [
        json!({"panel": "swatches", "view": "largeList", "popup": "yes"}),
        json!({"panel": "swatches", "view": "huge", "popup": true}),
        json!({"panel": "symbols", "view": "largeList", "popup": true}),
    ] {
        assert!(app.run("ui.panelView", bad.clone()).is_err(), "{bad}");
    }
    assert!(app.run("ui.swatches.showRecent", json!({"popup": 1})).is_err());
    assert!(app.run("ui.graphicStyles.text", json!({"popup": 1})).is_err());
    assert_eq!((views(&mut app, "swatches"), app.ui.symbols_view), before);
    assert!(app.ui.swatches_show_recent_colors && app.ui.swatches_popup_show_recent_colors);
}

/// Show Recent Colors of the pop-up is saved with the preferences apart from the panel's, and settings saved before it
/// existed show the row.
#[test]
fn the_pop_ups_recent_colors_are_saved_apart() {
    let mut app = app_with_rect();
    app.run("ui.swatches.showRecent", json!({"popup": true})).unwrap();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let load = |saved: &Value| {
        let ui: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
        (ui.swatches_show_recent_colors, ui.swatches_popup_show_recent_colors)
    };
    assert_eq!(load(&saved), (true, false));
    saved["swatches_show_recent_colors"] = json!(false);
    saved.as_object_mut().unwrap().remove("swatches_popup_show_recent_colors");
    assert_eq!(load(&saved), (false, true), "older settings");
}
