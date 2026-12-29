//! What's New: where it opens from, the dot, and what the buttons of its entries do.

use craft::color_ui::ui::StillCapture;
use craft::ui::buttons::IconButton;
use craft::ui::contract::Role;
use craft::ui::patterns::whats_new::{WhatsNewCommand, set_dot_enabled};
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
    // Tall enough for the entry of GUIDES to show without scrolling.
    panel.exact_window(vec2(900.0, 2400.0));
    for _ in 0..4 {
        panel.frame();
    }
    panel
}

/// The entry that shows the setting `rotationLevelGuides`, and the setting's row in Preferences.
const GUIDES: [&str; 2] = ["Smarter Guides", "Level Guides While Rotating"];

/// What the list has in a window that picks no color outside itself.
fn features() -> Vec<&'static Feature> {
    let avif = vectorcraft_engine::cmd::fileio::readable_format("avif").is_some();
    shown(MadeFor { lang: Lang::EN, screen_colors: false, avif }).map(|(_, feature)| feature).collect()
}

/// The entries name panels, commands, settings and tools by their ids, and one that no longer exists opens nothing.
#[test]
fn every_entry_opens_what_it_names() {
    crate::i18n::set_current(Lang::EN);
    for Feature { id: entry, shows, .. } in SECTIONS.iter().flat_map(|section| section.features) {
        let mut app = crate::testing::windowed(app());
        let shown = show_me(&mut app, *shows);
        assert!(shown.is_ok(), "{entry}: {shown:?}");
        let dialog = app.dialogs().is_some_and(|host| host.with(|h| !h.open_dialogs().is_empty()));
        let help = &app.ui.discover;
        let picked = help.selected.and_then(|at| help.results.get(at)).filter(|hit| !hit.path.is_empty());
        match *shows {
            Shows::Panel(id) => assert!(panel_docking::visible(&app, id), "{entry}: the panel shows"),
            Shows::Setting(_) => assert!(app.prefs.is_some(), "{entry}: Preferences is open"),
            Shows::Command("ui.threeDMaterials") => assert!(panel_docking::visible(&app, panels::three_d::ID), "{entry}: the panel shows"),
            Shows::Command(_) | Shows::ToolOptions(_) => assert!(dialog, "{entry}: its dialog is open"),
            Shows::Tool(id) => assert_eq!(app.session.tool_id(), id, "{entry}: the tool is chosen"),
            Shows::MenuRow(id) => {
                assert!(panel_docking::visible(&app, panels::discover::ID), "{entry}: the Help panel shows");
                assert_eq!(picked.map(|hit| hit.id.as_str()), Some(id), "{entry}: Help tells where the row is");
            }
            Shows::EffectRow(id) => {
                assert!(panel_docking::visible(&app, panels::discover::ID), "{entry}: the Help panel shows");
                let effect = vectorcraft_effects::effect_catalog().into_iter().find(|effect| effect.id == id).expect("the effect exists");
                assert_eq!(picked.map(|hit| hit.label.as_str()), Some(effect.label), "{entry}: Help tells where the row is");
            }
            Shows::CreateFont(tab) => {
                assert!(app.ui.font_studio.as_ref().is_some_and(|studio| studio.open), "{entry}: Create Font is open");
                assert_eq!(app.ui.font_studio_view.tab, tab, "{entry}");
            }
        }
    }
}

/// The first menu path `line` gives, with the text after it: "Type › Fit Text to Path and click a path."
fn from_menu_path(line: &str) -> Option<&str> {
    let title = line[..line.find(" › ")?].rfind(' ').map_or(0, |space| space + 1);
    Some(&line[title..])
}

/// A command that moves to another submenu leaves a wrong path in the line of its entry.
#[test]
fn the_menu_paths_in_the_lines_are_in_the_menus() {
    crate::i18n::set_current(Lang::EN);
    let menus = crate::menus::menu_entries(&app());
    let mut checked = 0;
    for feature in SECTIONS.iter().flat_map(|section| section.features) {
        let Some(text) = from_menu_path(feature.line) else { continue };
        let steps = text.matches(" › ").count();
        let given = |path: &[String]| path.len() == steps + 1 && text.starts_with(&path.join(" › "));
        // The line names the command or a submenu it is in.
        let names = |entry: &crate::menus::MenuEntry| {
            let label = entry.label.trim_end_matches('…').to_owned();
            given(&[entry.path.as_slice(), &[label]].concat()) || (2..=entry.path.len()).any(|depth| given(&entry.path[..depth]))
        };
        let found = menus.iter().any(|entry| match feature.shows {
            Shows::MenuRow(id) => entry.command.as_deref() == Some(id) && names(entry),
            _ => names(entry),
        });
        assert!(found, "{}: no menu has the path in {text:?}", feature.name);
        checked += 1;
    }
    assert!(checked > 0, "some lines give a menu path");
}

#[test]
fn every_entry_has_two_decodable_pictures_at_the_expected_size() {
    for feature in SECTIONS.iter().flat_map(|section| section.features) {
        for (theme, png) in ["light", "dark"].into_iter().zip(feature.pictures) {
            let picture = brand::decoded(png).unwrap_or_else(|| panic!("{}: failed to decode the {theme} picture", feature.name));
            assert_eq!(picture.size, [432, 288], "{}: the {theme} picture", feature.name);
        }
    }
}

/// A Turn On switch shows only for a setting that is on or off, and an entry has one only for a setting that starts off.
#[test]
fn the_turn_on_switches_set_settings_that_start_off() {
    let mut app = app();
    let switches: Vec<&str> = features().iter().filter_map(|feature| feature.turn_on).collect();
    assert!(!switches.is_empty());
    for key in switches {
        assert_eq!(app.session.prefs.to_json().get(key), Some(&json!(false)), "{key}");
        assert_eq!(option_rows::set_setting(&mut app, key, true), Ok(()), "{key}");
        assert_eq!(app.session.prefs.to_json().get(key), Some(&json!(true)), "{key}");
    }
}

/// What a window does not offer leaves its entry out, or the entry tells of the other features in it. An id shows once.
#[test]
fn the_entries_are_of_what_the_window_offers() {
    for screen_colors in [false, true] {
        for avif in [false, true] {
            let list: Vec<&str> = shown(MadeFor { lang: Lang::EN, screen_colors, avif }).map(|(_, feature)| feature.id).collect();
            let ids: std::collections::HashSet<&str> = list.iter().copied().collect();
            assert_eq!(ids.len(), list.len());
            assert_eq!(list.len(), features().len());
        }
    }
    for screen_colors in [false, true] {
        let mut colors = shown(MadeFor { lang: Lang::EN, screen_colors, avif: false }).filter(|(_, feature)| feature.name == "Colors Close at Hand");
        let (_, feature) = colors.next().expect("the colors have an entry");
        assert_eq!(feature.line.contains("Eyedropper"), screen_colors);
        // A drawn picture is kept under the entry's id, so each of the two has its own.
        assert_eq!(feature.id == "0.28.colorsAtHand", screen_colors);
        assert!(colors.next().is_none(), "there is one entry about the colors");
    }
    for avif in [false, true] {
        let mut images = shown(MadeFor { lang: Lang::EN, screen_colors: false, avif }).filter(|(_, feature)| feature.id == "0.28.avifAndJpegXl");
        let (_, feature) = images.next().expect("the image formats have an entry");
        assert_eq!(feature.name.contains("AVIF"), avif);
        assert!(images.next().is_none(), "there is one entry about the image formats");
    }
}

#[test]
fn show_me_closes_the_list_and_opens_the_feature() {
    let mut panel = list_of(app());
    panel.click("Show Me: Repeater");
    let app = panel.app();
    assert!(!app.whats_new.open, "the list is out of the way");
    assert!(panel_docking::visible(&app, panels::repeater::ID));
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
    let row_in_view = |panel: &Panel| panel.seen_rect_role(GUIDES[1], Role::CHECK_BOX).is_some_and(|rect| rect.is_positive());
    assert!(row_in_view(&panel), "Preferences scrolls to the row");
    panel.app().whats_new.open = false;
    for _ in 0..60 {
        panel.frame();
    }
    assert!(row_in_view(&panel), "the row stays in view");
}

/// The Home screen covers the drawing, where the tool works.
#[test]
fn show_me_for_a_tool_leaves_the_home_screen() {
    let mut app = app();
    app.run("app.home", json!({})).expect("the Home screen shows");
    app.fail_next_tool_choice = Some("no switch".into());
    assert!(show_me(&mut app, Shows::Tool("eyedropper")).is_err());
    assert!(app.ui.home.is_some(), "a tool that was not chosen leaves the Home screen up");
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
    // Its name depends on whether the build reads AVIF.
    let last = &format!("Show Me: {}", features().last().expect("the list has entries").name);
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

/// A capture that says the screen cannot be read takes picking outside the window from the Eyedropper, and the list is
/// made again without it. A list the user has read stays read.
#[test]
fn the_list_follows_what_the_window_offers() {
    let screen_colors = |app: &mut VectorcraftApp| {
        listed(app);
        app.whats_new.listed.as_ref().map(|(made, _)| made.screen_colors)
    };
    for read in [false, true] {
        let mut app = crate::testing::windowed(app());
        let ctx = app.ui_ctx.clone().expect("the app is in a window");
        assert_eq!(screen_colors(&mut app), Some(true));
        if read {
            listed(&mut app).mark_seen(&ctx);
        }
        app.run("ui.sampleScreenColor", json!({})).expect("the pick starts");
        for _ in 0..2 {
            app.screen_pick
                .tick_with(&ctx, screen_color::target(&ctx), &|| Box::new(StillCapture::new(Err(craft::platform::screen::ScreenError::Unsupported))));
        }
        assert_eq!(screen_colors(&mut app), Some(false));
        let entries = listed(&mut app);
        assert_eq!(entries.unread(&ctx), if read { 0 } else { entries.entries().len() }, "read before: {read}");
    }
}

#[test]
fn a_command_no_menu_has_opens_nothing() {
    let mut app = app();
    assert!(show_me(&mut app, Shows::MenuRow("no.such.command")).is_err());
    assert!(show_me(&mut app, Shows::EffectRow("no.such.effect")).is_err());
    assert_eq!(app.ui.discover.query, "", "the search in the Help panel stays as it was");
}

#[test]
fn the_command_takes_no_parameters() {
    let mut app = app();
    for params in [json!({"section": "Files"}), json!([]), json!("Files"), json!(1)] {
        assert!(app.run(COMMAND, params.clone()).is_err(), "{params}");
        assert!(!app.whats_new.open, "{params}");
    }
    assert!(app.run(COMMAND, Value::Null).is_ok());
    assert!(app.whats_new.open);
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
    panel.click(&format!("Show Me: {}", GUIDES[0]));
    assert_eq!(prefs_dialog::page(&panel.app()), Some("Smart Guides"));
}

#[test]
fn turn_on_sets_the_setting_and_leaves_the_list_open() {
    let mut app = app();
    prefs_dialog::open_at(&mut app, "alignPushTogether").expect("Preferences has the setting");
    app.run("ui.align.hideOptions", json!({})).expect("the Align panel hides its options");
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
        assert!(!panels::align::options_hidden(&panel.app()), "the Align panel shows the options the buttons are in");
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
    assert_eq!(unread(false), Some(marked_new(&mut app())));
}

/// How many entries of the list in `app` have a New mark until the list has shown them.
fn marked_new(app: &mut VectorcraftApp) -> usize {
    listed(app);
    let made = app.whats_new.listed.as_ref().expect("the list was made").0;
    shown(made).filter(|(_, feature)| feature.marked_new).count()
}

/// Centerline and Autosave are in the list, but the version before had them.
#[test]
fn features_of_the_version_before_have_no_new_mark() {
    let known: Vec<_> =
        SECTIONS.iter().flat_map(|section| section.features).filter(|feature| !feature.marked_new).map(|feature| feature.name).collect();
    assert_eq!(known, ["Centerline", "Autosave"]);
    let mut panel = list_of(app());
    // Tall enough for every entry to show without scrolling.
    panel.exact_window(vec2(900.0, 12_000.0));
    for _ in 0..4 {
        panel.frame();
    }
    let texts = panel.texts();
    let count = |wanted: &str| texts.iter().filter(|(text, _)| text == wanted).count();
    for name in known {
        assert_eq!(count(name), 1, "{name} is in the list");
    }
    let mut app = panel.app();
    let entries = listed(&mut app).entries().len();
    assert_eq!(marked_new(&mut app), entries - 2);
    assert_eq!(count("New"), entries - 2);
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

/// Replacing a context preserves whether the entries were seen.
#[test]
fn entries_seen_before_the_graphics_were_lost_stay_seen() {
    for first_start in [true, false] {
        let mut app = app();
        app.ui.first_start = first_start;
        for context in 1..=2 {
            let ctx = crate::testing::ui_context();
            app.adopt_context(&ctx);
            for _ in 0..2 {
                ctx.run_ui(egui::RawInput::default(), |ui| show(&mut app, ui)).textures_delta.clear();
            }
            assert!(!app.whats_new.open);
            let entries = marked_new(&mut app);
            assert!(entries > 0);
            let expected = if first_start { 0 } else { entries };
            assert_eq!(state_key(&app).map(|(count, _)| count), Some(expected), "first start: {first_start}, context: {context}");
        }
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
fn turning_off_the_dot_keeps_the_unread_count() {
    crate::i18n::set_current(Lang::EN);
    let mut panel = Panel::showing(app(), |app, ui| {
        set_dot_enabled(ui.ctx(), false);
        app.ui(ui);
    });
    panel.exact_window(vec2(1600.0, 1000.0));
    panel.frame();
    let unread = marked_new(&mut panel.app());
    assert!(unread > 0);
    assert_eq!(state_key(&panel.app()), Some((unread, false)));
    assert!(!IconButton::shows_marker(&resolve(panel.ctx(), WhatsNewCommand::Open)));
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
    let [light, _] = features().first().expect("the list has entries").pictures;
    assert!(!Arc::ptr_eq(&pixels(light), &brand::image()));
}
