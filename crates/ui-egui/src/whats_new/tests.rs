//! What's New: where it opens from, the dot, and what the buttons of its entries do.

use craft::ui::buttons::IconButton;
use craft::ui::contract::Role;
use craft::ui::patterns::whats_new::WhatsNewCommand;
use craft::ui::runtime::commands::resolve;
use egui::vec2;
use serde_json::json;

use super::*;
use crate::i18n::LangExt as _;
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

/// Every feature of the list.
fn features() -> impl Iterator<Item = &'static Feature> {
    SECTIONS.iter().flat_map(|section| section.features)
}

/// The entries name panels, commands, settings and tools by their ids, and one that no longer exists opens nothing.
#[test]
fn every_entry_opens_what_it_names() {
    crate::i18n::set_current(Lang::EN);
    for Feature { id: entry, shows, .. } in features() {
        let mut app = crate::testing::windowed(app());
        let shown = show_me(&mut app, *shows);
        assert!(shown.is_ok(), "{entry}: {shown:?}");
        let dialog = app.dialogs().is_some_and(|host| host.with(|h| !h.open_dialogs().is_empty()));
        match *shows {
            Shows::Panel(id) => assert!(panel_docking::visible(&app, id), "{entry}: the panel shows"),
            Shows::Setting(_) | Shows::PanelWithSetting { .. } => assert!(app.prefs.is_some(), "{entry}: Preferences is open"),
            Shows::Command("ui.threeDMaterials") => assert!(panel_docking::visible(&app, panels::three_d::ID), "{entry}: the panel shows"),
            Shows::Command(_) | Shows::ToolOptions(_) => assert!(dialog, "{entry}: its dialog is open"),
            Shows::Tool(id) => assert_eq!(app.session.tool_id(), id, "{entry}: the tool is chosen"),
            Shows::BarTool(id) => {
                assert_eq!(app.session.tool_id(), id, "{entry}: the tool is chosen");
                assert!(app.ui.control_bar, "{entry}: the bar with its options shows");
            }
            Shows::ArtboardTool { .. } => {
                assert_eq!(app.session.tool_id(), "artboard", "{entry}: the tool is chosen");
                assert!(panel_docking::visible(&app, "properties"), "{entry}: the panel with its options shows");
            }
            Shows::MenuRow(id) => {
                assert!(panel_docking::visible(&app, panels::discover::ID), "{entry}: the Help panel shows");
                let help = &app.ui.discover;
                let picked = help.selected.and_then(|at| help.results.get(at));
                assert!(picked.is_some_and(|hit| hit.id == id && !hit.path.is_empty()), "{entry}: Help tells where the row is: {picked:?}");
            }
            Shows::CreateFont(tab) => {
                assert!(app.ui.font_studio.as_ref().is_some_and(|studio| studio.open), "{entry}: Create Font is open");
                assert_eq!(app.ui.font_studio_view.tab, tab, "{entry}");
            }
        }
    }
}

#[test]
fn show_me_closes_the_list_and_opens_the_feature() {
    let mut panel = list_of(app());
    panel.click("Show Me: Path Length Panel");
    let app = panel.app();
    assert!(!app.whats_new.open, "the list is out of the way");
    assert!(panel_docking::visible(&app, panels::path_length::ID));
}

/// The list is drawn before Preferences. Preferences stays scrolled to its setting when the list closes.
#[test]
fn preferences_stays_at_its_setting_when_the_list_closes() {
    crate::i18n::set_current(Lang::EN);
    let mut app = app();
    app.run(COMMAND, json!({})).expect("the command opens the list");
    prefs_dialog::open_at(&mut app, "rotationLevelGuides").expect("Preferences opens");
    let mut panel = Panel::showing(app, |app, ui| {
        show(app, ui);
        prefs_dialog::show(app, ui);
    });
    panel.exact_window(vec2(900.0, 1400.0));
    for _ in 0..60 {
        panel.frame();
    }
    // The list names the feature too, so the row is found by its role.
    let row_in_view = |panel: &Panel| panel.seen_rect_role(GUIDES, Role::CHECK_BOX).is_some_and(|rect| rect.is_positive());
    assert!(row_in_view(&panel), "Preferences scrolls to the row");
    panel.app().whats_new.open = false;
    for _ in 0..60 {
        panel.frame();
    }
    assert!(row_in_view(&panel), "the row stays in view");
}

/// The Control bar is off by default, and its panel menu can leave out the tool options.
#[test]
fn show_me_shows_the_tool_options_of_a_hidden_control_bar() {
    let mut app = app();
    app.ui.control_bar = false;
    app.run("window.control.options", json!({"group": "toolOptions", "visible": false})).expect("the group is off");
    assert!(show_me(&mut app, Shows::BarTool("pen")).is_ok());
    assert_eq!(app.session.tool_id(), "pen");
    assert!(app.ui.control_bar);
    assert!(app.ui.control_bar_hidden_groups.is_empty());
}

/// The Home screen covers the drawing, where the tool works.
#[test]
fn show_me_for_a_tool_leaves_the_home_screen() {
    let mut app = app();
    app.run("app.home", json!({})).expect("the Home screen shows");
    assert!(app.ui.home.is_some());
    assert!(show_me(&mut app, Shows::Tool("eyedropper")).is_ok());
    assert!(app.ui.home.is_none());
    assert_eq!(app.session.tool_id(), "eyedropper");
}

/// A dialog drawn before the list that opens while the list is open leaves the list where the user scrolled it.
#[test]
fn a_dialog_that_opens_beside_the_list_leaves_its_scroll_position() {
    crate::i18n::set_current(Lang::EN);
    let mut app = app();
    app.run(COMMAND, json!({})).expect("the command opens the list");
    let mut panel = Panel::showing(app, |app, ui| {
        font_studio::show(app, ui);
        show(app, ui);
    });
    panel.exact_window(vec2(900.0, 700.0));
    for _ in 0..4 {
        panel.frame();
    }
    let last = "Show Me: Grid, Artboard and Angle Controls";
    assert!(!panel.in_view(last));
    panel.key(egui::Key::End, egui::Modifiers::NONE);
    for _ in 0..60 {
        panel.frame();
    }
    assert!(panel.in_view(last), "End scrolls to the last entry");
    font_studio::open_at(&mut panel.app(), font_studio::SettingsTab::Kerning);
    for _ in 0..4 {
        panel.frame();
    }
    assert!(panel.in_view(last), "the list stays at its end");
}

/// The buttons of the feature show in the panel only while its setting is on, so Show Me opens Preferences until then.
#[test]
fn show_me_opens_the_panel_once_the_setting_that_shows_its_buttons_is_on() {
    let shows = features().find(|feature| feature.name == "Ruby Text").expect("the list has the entry").shows;
    let mut app = app();
    app.ui.character_hide_options = true;
    assert!(!panel_docking::visible(&app, "character"));
    assert!(show_me(&mut app, shows).is_ok());
    assert!(app.prefs.take().is_some() && !panel_docking::visible(&app, "character"), "off: Preferences");
    app.run("prefs.set", json!({"key": "showEastAsianOptions", "value": true})).expect("the setting is set");
    assert!(show_me(&mut app, shows).is_ok());
    assert!(app.prefs.is_none() && panel_docking::visible(&app, "character"), "on: the panel");
    assert!(!app.ui.character_hide_options, "Hide Options ends");
}

/// Without the Control bar, only the Properties panel shows the Artboard tool's Include Locked and Hidden.
#[test]
fn show_me_opens_the_panel_with_the_artboard_tools_options() {
    let shows = features().find(|feature| feature.name == "Grid, Artboard and Angle Controls").expect("the list has the entry").shows;
    let mut app = app();
    app.ui.control_bar = false;
    app.run("window.panel.close", json!({"panel": "properties"})).expect("the panel closes");
    assert!(!panel_docking::visible(&app, "properties"));
    assert!(show_me(&mut app, shows).is_ok());
    assert_eq!(app.session.tool_id(), "artboard");
    assert!(panel_docking::visible(&app, "properties"));
    assert!(app.prefs.is_none());

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(show_me(&mut app, shows).is_ok());
    assert!(app.prefs.is_some(), "with no document open, Preferences has the setting");
}

/// A panel that is open but minimized to its title bar shows none of the feature.
#[test]
fn show_me_opens_a_minimized_panel() {
    for (shows, id) in [(Shows::Panel(panels::path_length::ID), panels::path_length::ID), (Shows::Command("ui.threeDMaterials"), panels::three_d::ID)]
    {
        let mut app = app();
        app.run("window.panel", json!({"panel": id})).expect("the panel shows");
        app.run("window.panel.minimize", json!({"panel": id, "minimized": true})).expect("the panel is minimized");
        assert!(!panel_docking::panel_body_shown(&app, id), "{id}: only the title bar shows");
        assert!(show_me(&mut app, shows).is_ok(), "{id}");
        assert!(panel_docking::panel_body_shown(&app, id), "{id}: the panel is open");
    }
}

/// A floating panel does not show while a flyout of the icon column is open.
#[test]
fn show_me_closes_a_flyout_that_hides_the_floating_help_panel() {
    let mut app = app();
    app.run("window.panel.float", json!({"panel": panels::discover::ID})).expect("the Help panel floats");
    app.ui.open_panel = Some("layers".into());
    assert!(show_me(&mut app, Shows::MenuRow("file.open")).is_ok());
    assert_eq!(app.ui.open_panel, None);
}

/// Image Trace has no AI Enlarge where the build has no model service or ArtCraft is turned off.
#[test]
fn ai_enlarge_is_listed_only_while_the_window_offers_it() {
    let mut app = app();
    let without = listed(&mut app).entries().len();
    crate::artcraft_account::stand_in::person(&mut app, false);
    let _service = ai_enlarge::tests::stand(&mut app, ai_enlarge::tests::Does::Enlarges);
    assert!(ai_enlarge::offered(&app));
    assert_eq!(listed(&mut app).entries().len(), without + 1);
}

#[test]
fn a_command_no_menu_has_opens_nothing() {
    let mut app = app();
    assert!(show_me(&mut app, Shows::MenuRow("no.such.command")).is_err());
    assert_eq!(app.ui.discover.query, "", "the search in the Help panel stays as it was");
}

#[test]
fn the_command_takes_no_parameters() {
    let mut app = app();
    assert!(app.run(COMMAND, json!({"section": "Files"})).is_err());
    assert!(!app.whats_new.open);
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
    let mut app = app();
    prefs_dialog::open_at(&mut app, "alignPushTogether").expect("Preferences has the setting");
    let mut panel = list_of(app);
    let on = |panel: &Panel| panel.app().session.prefs.to_json()["alignPushTogether"].as_bool();
    let in_window = |panel: &Panel| prefs_dialog::fields(&panel.app()).and_then(|fields| fields["alignPushTogether"].as_bool());
    assert_eq!(on(&panel), Some(false), "it is off by default");
    for expected in [true, false] {
        // Push Together is the first entry with a switch.
        panel.click_role_nth("Turn On", Role::SWITCH, 0);
        assert_eq!(on(&panel), Some(expected));
        assert_eq!(in_window(&panel), Some(expected), "the open Preferences window shows it");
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
    assert_eq!(unread(false), Some(listed(&mut app()).entries().len()));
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

/// A context that keeps its settings in memory, as in the browser, has no record of the entries seen. A new one after
/// the graphics were lost has none unread if the last one had none.
#[test]
fn entries_seen_before_the_graphics_were_lost_stay_seen() {
    let mut app = app();
    for (first_start, unread) in [(true, false), (false, false)] {
        app.ui.first_start |= first_start;
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| show(&mut app, ui)).textures_delta.clear();
        }
        assert_eq!(state_key(&app).map(|(count, _)| count > 0), Some(unread), "first start: {first_start}");
    }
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
        app.whats_new.listed.as_ref().map(|(made, _)| made.lang)
    };
    assert_eq!(made(&mut app), Some(Lang::EN));
    app.run("prefs.set", json!({"key": "interfaceLanguage", "value": "de"})).expect("the language is set");
    assert_eq!(made(&mut app), Some(Lang::from_pref("de")));
}

#[test]
fn a_picture_that_does_not_decode_is_replaced() {
    assert!(Arc::ptr_eq(&pixels(b"not a picture"), &brand::image()));
    let [light, _] = features().next().expect("the list has entries").pictures;
    assert!(!Arc::ptr_eq(&pixels(light), &brand::image()));
}
