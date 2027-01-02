use std::sync::Arc;

use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::FireSource;
use serde_json::json;
use vectorcraft_engine::Session;

use super::super::tests::{Window, app_on_current, built_for, entry, fire, id_of, ranked};
use super::super::{Built, button_texts, refusal};
use super::*;
use crate::i18n::{Lang, LangExt as _};

const SCALE_STROKES: &str = "panel:transform#Scale Strokes & Effects";
const SCALE_CORNERS: &str = "panel:transform#Scale Corners";

/// The palette of `window`, open and drawn.
fn opened(window: &mut Window) -> Arc<Built> {
    window.app.ui.palette_open = true;
    window.frame(vec![]);
    window.built()
}

/// The state the row of result `id` shows.
fn state_of<'a>(built: &'a Built, id: &str) -> &'a str {
    entry(&built.rows, id).label().as_str().rsplit_once(": ").map_or("", |(_, state)| state)
}

/// Picks the row of result `id` of the open palette.
fn pick(window: &mut Window, id: &str) {
    let command = entry(&window.built().rows, id).command().clone();
    fire(&mut window.app, &window.ctx, command, FireSource::Palette);
}

/// The check boxes of the Transform panel and of More Options in Properties are found with the preferences as they are
/// at first. The row shows the state, and a pick reverses it and says what it is now.
#[test]
fn the_transform_check_boxes_are_found_and_a_pick_reverses_them() {
    type Read = fn(&VectorcraftApp) -> bool;
    let mut window = Window::new();
    assert!(!window.app.session.prefs.search_finds_settings);
    let options: [(&str, &str, &str, Read); 2] = [
        ("scale strokes", SCALE_STROKES, "Scale Strokes & Effects", |app| app.session.prefs.scale_strokes),
        ("scale corners", SCALE_CORNERS, "Scale Corners", |app| app.session.prefs.scale_corners),
    ];
    for (query, id, name, read) in options {
        for _ in 0..2 {
            let before = read(&window.app);
            let built = opened(&mut window);
            let row = entry(&built.rows, id);
            let panel = entry(&built.rows, "panel:transform");
            let state = if before { "On" } else { "Off" };
            assert_eq!(row.label().as_str(), format!("{name}, in Transform: {state}"));
            assert_eq!(row.home().map(|home| home.as_str()), panel.home().map(|home| home.as_str()));
            assert_eq!(ranked(&built, query).first().map(String::as_str), Some(id), "{query}");
            pick(&mut window, id);
            assert_eq!(read(&window.app), !before, "{id}: {}", window.app.ui.status);
            assert_eq!(window.app.ui.status, format!("{name}: {}", if before { "Off" } else { "On" }));
        }
    }
}

/// Enter on a typed query reverses the option.
#[test]
fn enter_on_an_option_reverses_it() {
    let mut window = Window::new();
    let before = window.app.session.prefs.scale_strokes;
    window.pick_typed("scale strokes", 0);
    assert_eq!(window.app.session.prefs.scale_strokes, !before, "{}", window.app.ui.status);
    assert_eq!(window.app.ui.recent_commands, [CommandRef::new("ui.transform.scaleStrokes")]);
}

/// The commands of `rows` and of their submenus.
fn commands_in(rows: Vec<PanelRow>, out: &mut Vec<CommandRef>) {
    for row in rows {
        match row {
            PanelRow::Command(command) | PanelRow::Labelled(_, command) | PanelRow::Shortcut(command, _) | PanelRow::Alternated(command, _) => {
                out.push(command);
            }
            PanelRow::Submenu(_, rows) | PanelRow::SubmenuEnabled(_, _, rows) => commands_in(rows, out),
            PanelRow::Keyed(_, row) | PanelRow::Tinted(_, row) => commands_in(vec![*row], out),
            _ => {}
        }
    }
}

/// Every row with a check in the menu of any panel has a result: its own, or the command's.
#[test]
fn every_checked_panel_menu_row_is_a_result() {
    let mut window = Window::new();
    window.app.session.prefs.show_east_asian_options = true;
    window.app.session.prefs.show_indic_options = true;
    // A command run moves the menus' state key, so the states are read again.
    window.app.run("select.none", json!({})).unwrap();
    let built = opened(&mut window);
    let mut found = 0;
    for (panel, _) in crate::state::all_panels() {
        let mut commands = Vec::new();
        commands_in(crate::panels::panel_rows(&window.app, panel), &mut commands);
        for command in commands {
            if window.app.menus.states.get(&command).and_then(|state| state.is_checked()).is_none() {
                continue;
            }
            found += 1;
            let result = built.by_id.contains_key(&command.id) || built.rows.iter().any(|row| *row.command() == command);
            assert!(result, "{panel}: {} is no result", command.key());
        }
    }
    assert!(found > 0, "the panel menus have rows with checks");
    assert!(built.rows.iter().any(|row| id_of(row).ends_with("#JIS 78 Forms")), "a glyph form is an option");
    assert!(!built.rows.iter().any(|row| id_of(row).contains("Revert To Default Forms")), "an action has no state");
}

/// An open library's panel has its options listed under the library's name, and they are gone once it closes.
#[test]
fn the_options_of_an_open_library_are_results() {
    let mut window = Window::new();
    let opens = window.app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    let panel = opens["panel"].as_str().expect("the reply names the panel").to_string();
    let id = format!("panel:{panel}#Persistent");
    let built = opened(&mut window);
    let row = entry(&built.rows, &id);
    assert_eq!(row.label().as_str(), "Persistent, in Pastels: Off");
    assert!(row.home().is_none());
    pick(&mut window, &id);
    assert_eq!(window.app.ui.status, "Persistent: On");
    assert_eq!(state_of(&opened(&mut window), &id), "On");
    window.app.run("window.panel.close", json!({"panel": panel})).unwrap();
    assert!(!opened(&mut window).rows.iter().any(|row| id_of(row) == id));
}

/// Navigator's View Artboard Contents Only runs another command for each state it sets. It stays the same recent pick.
#[test]
fn an_option_stays_a_recent_pick_after_its_command_changes() {
    let mut window = Window::new();
    let id = "panel:navigator#View Artboard Contents Only";
    let before = entry(&opened(&mut window).rows, id).command().clone();
    window.pick_typed("View Artboard Contents Only", 0);
    let after = entry(&opened(&mut window).rows, id).command().clone();
    assert_ne!(before, after, "{}", window.app.ui.status);
    assert_eq!(window.app.ui.recent_commands, std::slice::from_ref(&after));
    // The picks a file of an earlier session has name either state.
    window.app.ui.recent_commands = vec![before, CommandRef::new("select.all"), after.clone()];
    window.app.canvas.palette = None;
    opened(&mut window);
    assert_eq!(window.app.ui.recent_commands, [after, CommandRef::new("select.all")]);
}

#[test]
fn an_option_counts_picks_of_both_commands_under_one_key() {
    let mut window = Window::new();
    let id = "panel:navigator#View Artboard Contents Only";
    let before = opened(&mut window);
    let first = entry(&before.rows, id).command();
    pick(&mut window, id);
    let after = opened(&mut window);
    let second = entry(&after.rows, id).command();
    assert_ne!(first, second);
    pick(&mut window, id);
    let uses = &window.app.ui.command_uses;
    let shared = "ui.navigatorPanelOptions {\"viewArtboardContentsOnly\":false}";
    assert_eq!(uses.count_of(shared), 2);
    assert_eq!(uses.count_of(&first.id), 0, "Panel Options… has a count of its own");
    for (built, command) in [(&before, first), (&after, second)] {
        assert_eq!(pick_keys(&built.options).get(command.key_text().as_ref()).map(String::as_str), Some(shared));
    }
}

#[test]
fn a_css_unit_counts_picks_under_the_same_key_after_its_result_id_changes() {
    let mut window = Window::new();
    let command = CommandRef::with_params("ui.cssProperties.units", json!({"units": "pt"}));
    let key = command.key_text();
    for (unit, count) in [("px", 1), ("pt", 2)] {
        let id = format!("panel:cssProperties#Units: {unit} › pt");
        let built = opened(&mut window);
        assert_eq!(entry(&built.rows, &id).command(), &command);
        assert!(!pick_keys(&built.options).contains_key(key.as_ref()));
        pick(&mut window, &id);
        assert_eq!(window.app.ui.command_uses.count_of(key.as_ref()), count);
    }
}

#[test]
fn a_preset_named_custom_has_its_own_result_and_state() {
    let mut window = Window::new();
    window.app.run("document.exportPresets.save", json!({"name": "Custom", "settings": {"formats": [{"format": "png"}]}})).unwrap();
    let built = opened(&mut window);
    let custom = entry(&built.rows, "panel:assetExport#Custom");
    let preset = "panel:assetExport#Custom (2)";
    let preset_row = entry(&built.rows, preset);
    assert_ne!(custom.command(), preset_row.command());
    assert_eq!(custom.label().as_str(), "Custom, in Asset Export: On");
    assert_eq!(preset_row.label().as_str(), "Custom (2), in Asset Export: Off");
    assert_eq!(english_of(preset_row), "Custom (2), in Asset Export");
    pick(&mut window, preset);
    assert_eq!(window.app.ui.status, "Custom: On");
}

/// A row that a panel's menu gets while the palette is closed is found at the next opening, also when no state changes.
#[test]
fn a_new_menu_row_is_found_at_the_next_opening() {
    let mut window = Window::new();
    let id = "panel:colorThemes#Show Find Field";
    let has = |built: &Built| built.rows.iter().any(|row| id_of(row) == id);
    for (tab, listed) in [(0, false), (1, true), (0, false)] {
        window.app.ui.palette_open = false;
        window.app.ui.color_themes_panel.tab = tab;
        window.frame(vec![]);
        let built = opened(&mut window);
        assert_eq!(has(&built), listed, "tab {tab}");
        assert_eq!(ranked(&built, "Show Find Field, in Color Themes").contains(&id.to_string()), listed, "tab {tab}");
    }
}

/// Each panel with options is a result itself, which names the panel in their results.
#[test]
fn every_panel_with_options_is_a_result() {
    let mut window = Window::new();
    let built = opened(&mut window);
    for option in menu_options::all(&window.app, &window.ctx) {
        assert!(built.by_id.contains_key(&format!("panel:{}", option.panel)), "{}", option.panel);
    }
}

/// The Color Guide's rows take their labels from the catalog of commands.
#[test]
fn an_option_without_a_title_of_its_own_is_found_by_its_command_label() {
    let mut window = Window::new();
    let built = opened(&mut window);
    let id = "panel:colorGuide#Show Tints/Shades";
    let state = state_of(&built, id);
    assert!(matches!(state, "On" | "Off"));
    assert_eq!(entry(&built.rows, id).label().as_str(), format!("Show Tints/Shades, in Color Guide: {state}"));
}

/// With the settings inside windows listed too, an option has one result, which runs the option and does not only open
/// its panel.
#[test]
fn an_option_is_listed_once_while_settings_are_listed() {
    let mut window = Window::new();
    window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    let built = opened(&mut window);
    let rows: Vec<_> = built.rows.iter().filter(|row| id_of(row) == SCALE_STROKES).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(*rows[0].command(), CommandRef::new("ui.transform.scaleStrokes"));
    assert!(built.rows.iter().any(|row| id_of(row) == "panel:transform#Rotate"), "the other settings stay");
}

/// While settings are listed, a Preferences check box shows its state, which follows a change while the palette is open.
/// A pick reverses it, says what it is now and opens no window.
#[test]
fn a_pick_of_a_preferences_check_box_reverses_it() {
    let mut window = Window::new();
    window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    let id = "preferences:General#Show Tool Tips";
    for before in [true, false] {
        let built = opened(&mut window);
        assert_eq!(window.app.session.prefs.show_tool_tips, before);
        assert_eq!(state_of(&built, id), state_text(before));
        assert_eq!(built.rows.iter().filter(|row| id_of(row) == id).count(), 1);
        assert!(ranked(&built, "show tool tips").iter().any(|found| found == id));
        pick(&mut window, id);
        assert_eq!(window.app.session.prefs.show_tool_tips, !before, "{}", window.app.ui.status);
        assert_eq!(window.app.ui.status, format!("Show Tool Tips: {}", state_text(!before)));
        assert!(window.app.take_prefs_changed(), "the host is asked to save it");
        assert!(!crate::prefs_dialog::is_open(&window.app));
    }
}

/// A Preferences check box follows a change that only the preferences hold, and the index is not made again for it.
#[test]
fn a_changed_preference_shows_while_the_palette_is_open() {
    let _steady = crate::testing::steady_inputs();
    let mut window = Window::new();
    window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    let id = "preferences:General#Show Tool Tips";
    let before = opened(&mut window);
    assert_eq!(state_of(&before, id), state_text(true));
    window.app.session.prefs.show_tool_tips = false;
    window.frame(vec![]);
    let after = window.built();
    assert_eq!(state_of(&after, id), state_text(false));
    assert!(Arc::ptr_eq(&before.index, &after.index));
}

/// A change of an option's state shows on its row, and the index is not made again for it.
#[test]
fn a_changed_state_shows_without_a_new_index() {
    let _steady = crate::testing::steady_inputs();
    for listed in [false, true] {
        let mut window = Window::new();
        window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": listed})).unwrap();
        let before = opened(&mut window);
        let on = window.app.session.prefs.scale_strokes;
        window.app.run("prefs.set", json!({"key": "scaleStrokes", "value": !on})).unwrap();
        window.frame(vec![]);
        let after = window.built();
        assert_ne!(state_of(&before, SCALE_STROKES), state_of(&after, SCALE_STROKES), "settings listed: {listed}");
        assert!(Arc::ptr_eq(&before.index, &after.index), "settings listed: {listed}");
        assert_eq!(before.rows.len(), after.rows.len(), "settings listed: {listed}");
    }
}

/// With no document, the option that needs one says it is not available by its name, and the others can run.
#[test]
fn an_option_that_cannot_run_says_so_by_its_name() {
    let mut window = Window::on(Session::new());
    let built = opened(&mut window);
    let command = |id: &str| entry(&built.rows, id).command().clone();
    let align = command("panel:transform#Align New Objects to Pixel Grid");
    let why = "command `Align New Objects to Pixel Grid` is not available right now";
    assert_eq!(refusal(&window.app, &align).as_deref(), Some(why));
    assert_eq!(refusal(&window.app, &command(SCALE_CORNERS)), None);
    pick(&mut window, SCALE_CORNERS);
    assert!(window.app.ui.status.starts_with("Scale Corners: "), "{}", window.app.ui.status);
}

/// A toolbar's command button cannot hold an option.
#[test]
fn a_toolbar_takes_no_option() {
    let mut window = Window::new();
    let built = opened(&mut window);
    assert!(!built.entries.iter().any(|e| id_of(e) == SCALE_CORNERS));
    let ids = [SCALE_CORNERS.to_string()];
    let mut texts = Vec::new();
    let ctx = crate::testing::ui_context();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| texts = button_texts(&mut window.app, ui, &ids));
    out.textures_delta.clear();
    assert_eq!(texts, [None]);
}

/// In another language the row shows that language, and the English name still finds it.
#[test]
fn an_option_is_named_in_the_interface_language_and_found_in_english() {
    let german = Lang::from_code("de").unwrap();
    crate::i18n::set_current(german);
    let built = built_for(&app_on_current(Session::new()));
    crate::i18n::set_current(Lang::EN);
    let translated = tr(german, "Scale Corners");
    assert_ne!(translated, "Scale Corners");
    let row = entry(&built.rows, SCALE_CORNERS);
    assert!(row.label().as_str().contains(translated), "{}", row.label().as_str());
    assert_eq!(state_of(&built, SCALE_CORNERS), tr(german, "Off"));
    for query in ["scale corners", translated] {
        assert!(ranked(&built, query).iter().any(|id| id == SCALE_CORNERS), "{query}");
    }
}

#[test]
fn a_glyph_category_in_a_translated_window_is_found_in_english() {
    let mut window = Window::new();
    window.app.session.prefs.interface_language = "de".into();
    window.frame(vec![]);
    let built = opened(&mut window);
    crate::i18n::set_current(Lang::EN);
    let id = "panel:glyphs#Entire Font";
    let row = entry(&built.rows, id);
    let translated = tr(Lang::from_code("de").unwrap(), "Entire Font");
    assert_ne!(translated, "Entire Font");
    assert!(row.label().as_str().contains(translated), "{}", row.label().as_str());
    assert_eq!(english_of(row), "Entire Font, in Glyphs");
    assert!(ranked(&built, "Entire Font").iter().any(|found| found == id));
}
