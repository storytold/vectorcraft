//! What's New: where it opens from, the dot, and what the buttons of its entries do.

use craft::ui::buttons::IconButton;
use craft::ui::contract::Role;
use craft::ui::patterns::whats_new::WhatsNewCommand;
use craft::ui::runtime::commands::resolve;
use egui::vec2;
use serde_json::json;

use super::*;
use crate::state::UiState;
use crate::tests::panel_harness::Panel;

/// An app that has run before, with a drawing, so its entries are news.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).expect("a new drawing");
    app.ui.first_start = false;
    app
}

/// The list alone in a window of `app`, opened by its command.
fn list_of(mut app: VectorcraftApp) -> Panel {
    crate::i18n::set_current(Lang::EN);
    app.run(COMMAND, json!({})).expect("the command opens the list");
    let mut panel = Panel::new(app, show);
    panel.exact_window(vec2(900.0, 1400.0));
    for _ in 0..4 {
        panel.frame();
    }
    panel
}

/// The entry that shows the setting `rotationLevelGuides`.
const GUIDES: &str = "Level Guides While Rotating";

#[test]
fn every_entry_opens_what_it_names() {
    for feature in FEATURES {
        let mut panel = list_of(app());
        panel.click(&format!("Show Me: {}", feature.name));
        let app = panel.app();
        assert!(!app.whats_new.open, "{}: the list is out of the way", feature.id);
        match feature.shows {
            Shows::Panel(id) => assert!(panel_docking::visible(&app, id), "{}: the panel shows", feature.id),
            Shows::Setting(_) => assert!(app.prefs.is_some(), "{}: Preferences is open", feature.id),
            Shows::Command("ui.threeDMaterials") => {
                assert!(panel_docking::visible(&app, panels::three_d::ID), "{}: the panel shows", feature.id);
            }
            Shows::Command(_) => {
                let open = app.dialogs().is_some_and(|host| host.with(|h| !h.open_dialogs().is_empty()));
                assert!(open, "{}: its dialog is open", feature.id);
            }
        }
    }
}

/// A panel that is open but minimized to its title bar shows none of the feature.
#[test]
fn show_me_opens_a_minimized_panel() {
    for (name, id) in [("Path Length Panel", panels::path_length::ID), ("3D Material Library", panels::three_d::ID)] {
        let mut app = app();
        app.run("window.panel", json!({"panel": id, "show": true})).expect("the panel shows");
        app.run("window.panel.minimize", json!({"panel": id, "minimized": true})).expect("the panel is minimized");
        assert!(!panel_docking::panel_body_shown(&app, id), "{name}: only the title bar shows");
        let mut panel = list_of(app);
        panel.click(&format!("Show Me: {name}"));
        assert!(panel_docking::panel_body_shown(&panel.app(), id), "{name}: the panel is open");
    }
}

/// The material library lists a drawing's materials, so with no drawing open Show Me says to open one.
#[test]
fn show_me_for_the_material_library_with_no_drawing_says_to_open_one() {
    crate::i18n::set_current(Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(app.session.active().is_none());
    assert!(show_me(&mut app, Shows::Command("ui.threeDMaterials")).is_ok());
    let panel = Panel::new(app, panels::three_d::show);
    let texts = panel.texts();
    assert!(texts.iter().any(|(text, _)| text == "No document"), "{texts:?}");
}

/// Presentation Mode shows no panels, so Show Me ends it.
#[test]
fn show_me_ends_presentation_mode() {
    for (shows, id) in [(Shows::Panel(panels::path_length::ID), panels::path_length::ID), (Shows::Command("ui.threeDMaterials"), panels::three_d::ID)]
    {
        let mut app = app();
        app.ui.screen_mode = 3;
        assert!(show_me(&mut app, shows).is_ok(), "{id}");
        assert!(panel_docking::panel_body_shown(&app, id), "{id}");
    }
}

#[test]
fn show_me_opens_preferences_at_the_settings_page() {
    let mut panel = list_of(app());
    panel.click(&format!("Show Me: {GUIDES}"));
    assert_eq!(prefs_dialog::page(&panel.app()), Some("Smart Guides"));
}

#[test]
fn turn_on_sets_the_setting_and_leaves_the_list_open() {
    let mut panel = list_of(app());
    let on = |panel: &Panel| panel.app().session.prefs.to_json()["rotationLevelGuides"].as_bool();
    assert_eq!(on(&panel), Some(false), "it is off by default");
    for expected in [true, false] {
        panel.click_role("Turn On", Role::SWITCH);
        assert_eq!(on(&panel), Some(expected));
        assert!(panel.app().whats_new.open);
    }
}

#[test]
fn a_first_start_has_nothing_unread_and_a_later_one_has_the_new_entries() {
    let unread = |first_start: bool| {
        let mut app = app();
        app.ui.first_start = first_start;
        let panel = Panel::new(app, show);
        let app = panel.app();
        state_key(&app).map(|(unread, _)| unread)
    };
    assert_eq!(unread(true), Some(0), "every feature is new to a new user, so none is news");
    assert_eq!(unread(false), Some(FEATURES.len()));
}

/// The menus read the command's state again when its key changes. The state has no dot in the window's first pass, so the
/// key of that pass is not the one of the entries.
#[test]
fn the_first_pass_has_no_key_for_the_entries() {
    let mut app = app();
    app.ui_ctx = Some(egui::Context::default());
    assert!(!listed(&mut app).is_empty());
    assert_eq!(state_key(&app), None);
}

#[test]
fn only_an_interface_never_saved_is_a_first_start() {
    let first = UiState::default();
    assert!(first.first_start);
    let saved = serde_json::to_value(&first).expect("the state is written");
    let read: UiState = serde_json::from_value(saved).expect("the state is read");
    assert!(!read.first_start);
    for file in [json!({}), json!({"first_start": true})] {
        let read: UiState = serde_json::from_value(file.clone()).expect("the state is read");
        assert!(!read.first_start, "{file}");
    }
}

#[test]
fn a_setting_preferences_does_not_have_opens_nothing() {
    let mut app = app();
    assert!(show_me(&mut app, Shows::Setting("noSuchSetting")).is_err());
    assert!(app.prefs.is_none());
}

#[test]
fn the_bell_has_a_dot_until_the_list_has_shown() {
    crate::i18n::set_current(Lang::EN);
    let mut panel = Panel::showing(app(), |app, ui| app.ui(ui));
    panel.exact_window(vec2(1600.0, 1000.0));
    for _ in 0..3 {
        panel.frame();
    }
    // The state the window published for the bell and the menu row.
    let dot = |panel: &Panel| IconButton::shows_marker(&resolve(panel.ctx(), WhatsNewCommand::Open));
    assert!(dot(&panel), "there are unread entries");
    panel.click_role("What's New…", Role::BUTTON);
    assert!(panel.app().whats_new.open, "the bell opens the list");
    for _ in 0..4 {
        panel.frame();
    }
    assert!(!dot(&panel), "a shown list is read");
}

#[test]
fn home_offers_the_list() {
    crate::i18n::set_current(Lang::EN);
    let mut app = app();
    app.run("app.home", json!({})).expect("Home shows");
    let mut panel = Panel::showing(app, |app, ui| {
        crate::canvas::show(app, ui);
        show(app, ui);
    });
    panel.room(vec2(900.0, 1400.0));
    panel.frame();
    panel.click("What's New…");
    assert!(panel.app().whats_new.open);
}

#[test]
fn the_entries_follow_the_language() {
    let mut app = app();
    let made = |app: &mut VectorcraftApp| {
        listed(app);
        app.whats_new.listed.as_ref().map(|(lang, _)| *lang)
    };
    assert_eq!(made(&mut app), Some(Lang::EN));
    app.run("prefs.set", json!({"key": "interfaceLanguage", "value": "de"})).expect("the language is set");
    assert_eq!(made(&mut app), Some(Lang::DE));
}

#[test]
fn a_picture_that_does_not_decode_is_replaced() {
    assert!(Arc::ptr_eq(&pixels(b"not a picture"), &brand::image()));
    assert!(!Arc::ptr_eq(&pixels(FEATURES[0].light), &brand::image()));
}
