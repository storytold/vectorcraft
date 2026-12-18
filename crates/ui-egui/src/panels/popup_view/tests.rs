use craft::ui::contract::Role;
use egui::{Event, Key, Modifiers, Rect, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::panels::{self, popup_view};
use crate::tests::panel_harness::Panel;

/// An app with a rectangle selected.
fn app_with_rect() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app
}

/// The Control bar over `app`, in a room wide enough for every group and tall enough for its pop-ups.
fn control_bar(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::new(app, crate::chrome::control_bar);
    panel.room(vec2(2400.0, 1200.0));
    panel.frame();
    panel
}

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
    if option == "Presets:" { panel.count_named(option) > 0 } else { panel.shows(option) }
}

fn click_popup_menu_item(bar: &mut Panel, name: &str) {
    let role = [Role::MENU_ITEM, Role::MENU_ITEM_CHECK_BOX, Role::MENU_ITEM_RADIO]
        .into_iter()
        .find(|role| bar.shows_role(name, *role))
        .unwrap_or_else(|| panic!("no popup menu item {name:?}"));
    bar.click_role(name, role);
}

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
    let cases: [Case; 8] = [
        (app_with_rect, "ui.transform.hideOptions", Value::Null, "Transform", "Scale Corners", panels::transform::show),
        (app_with_rect, "ui.stroke.options", Value::Null, "Stroke:", "Dashed line", panels::stroke::show),
        (app_with_rect, "ui.transparency.options", Value::Null, "Opacity:", "Isolate Blending", panels::transparency::show),
        (app_with_rect, "ui.transparency.thumbnails", Value::Null, "Opacity:", "Opacity Mask", panels::transparency::show),
        (type_app, "ui.character.show", json!({"option": "options"}), "Character:", "Baseline shift", panels::character::show),
        (type_app, "ui.paragraph.show", Value::Null, "Paragraph:", "Hyphenate", panels::paragraph::show),
        (gradient_app, "ui.gradient.toggleOptions", Value::Null, "Fill", "Edit Gradient", panels::gradient::show),
        (gradient_app, "ui.gradient.togglePresets", Value::Null, "Fill", "Presets:", panels::gradient::show),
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

/// The views of the panel and of its pop-up, as `ui.panelView` answers them.
fn views(app: &mut VectorcraftApp, panel: &str) -> [Value; 2] {
    [false, true].map(|popup| app.run("ui.panelView", json!({"panel": panel, "popup": popup})).unwrap()["view"].clone())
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

/// The Control bar's Character popup lays out scale fields side by side and keeps lower rows available.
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
        assert!(vertical.center().x > horizontal.center().x, "scale fields share a row");
        assert!((vertical.center().y - horizontal.center().y).abs() < 4.0);
        assert!(panel.shows("Baseline shift"));
        assert!(panel.shows("Tracking"));
    }
}
