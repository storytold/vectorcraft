//! File › Scripts lists the Scripts folder: its scripts and subfolders above Check Script… and
//! Other Script…, names shown as they are, a listed script run without the warning, a script that
//! is gone, the notes and the reads of the folder. A script's shortcut and its toolbar button name it
//! by its path below the folder.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use craft::host::{AppInfo, Host, ManualJobs, ThreadJobs};
use craft::menu::{CommandRef, Node};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::scripts::NOT_LISTED;

use crate::i18n::{Lang, LangExt as _};
use crate::tests::synthetic::key_frame;
use crate::{VectorcraftApp, menus, script_runs, scripts_menu, shortcut_editor};

include!("../tests/support/tests/scripts_menu.rs");

/// The row of `Tools/Draw.jsx`.
const ROW: &str = r#"ui.runInstalledScript {"script":"Tools/Draw.jsx"}"#;

/// Reads the folder again, waits for the listing and draws the frame that shows it.
fn read(app: &mut VectorcraftApp, ctx: &egui::Context) {
    scripts_menu::refresh(app, ctx);
    scripts_menu::finish();
    key_frame(app, ctx, vec![]);
}

/// The frame of a press, a repeat or a release of Shift+F11.
fn key(app: &mut VectorcraftApp, ctx: &egui::Context, pressed: bool, repeat: bool) {
    let key = egui::Key::F11;
    let modifiers = egui::Modifiers::SHIFT;
    let held = if pressed { modifiers } else { egui::Modifiers::NONE };
    key_frame(
        app,
        ctx,
        vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::Key { key, physical_key: Some(key), pressed, repeat, modifiers },
            egui::Event::ModifiersChanged(held),
        ],
    );
}

/// Presses and releases Shift+F11; returns the objects in the document once a script it started ends.
fn press(app: &mut VectorcraftApp, ctx: &egui::Context) -> usize {
    key(app, ctx, true, false);
    key(app, ctx, false, false);
    finish(app);
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

/// An app with the folder's `Tools/Draw.jsx` listed and Shift+F11 given to its row.
fn with_key(dir: &Path) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = (app(dir), ctx());
    write(dir, "Tools/Draw.jsx", DRAW);
    key_frame(&mut app, &ctx, vec![]);
    read(&mut app, &ctx);
    app.run("shortcuts.set", json!({"id": ROW, "shortcut": "Shift+F11", "force": true})).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

/// Runs `check` in an app started with the saved shortcut sets `sets`, whose first read of the folder
/// does not end. The app has a thread of its own, so it has listed nothing yet.
fn restarted(dir: &Path, sets: &Value, check: fn(&mut VectorcraftApp, &egui::Context)) {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let ctx = crate::testing::ui_context();
            Host::builder(AppInfo { id: "vectorcraft", name: "VectorCraft", version: "0" }).jobs(Arc::new(ManualJobs::new())).install(&ctx);
            let mut app = app(dir);
            *app.ui_ctx_mut() = Some(ctx.clone());
            app.ui.shortcut_sets = serde_json::from_value(sets.clone()).unwrap();
            shortcut_editor::use_active_set(&mut app);
            key_frame(&mut app, &ctx, vec![]);
            key_frame(&mut app, &ctx, vec![]);
            check(&mut app, &ctx);
        });
    });
}

/// The ids and groups of the rows `shortcuts.list` gives for the folder's scripts.
fn listed(app: &mut VectorcraftApp) -> Vec<(String, String)> {
    let rows = app.run("shortcuts.list", json!({"query": scripts_menu::COMMAND})).unwrap();
    let text = |row: &Value, field: &str| row[field].as_str().unwrap().to_string();
    rows.as_array().unwrap().iter().map(|row| (text(row, "id"), text(row, "group"))).collect()
}

#[test]
fn a_key_given_to_a_script_runs_it_after_a_restart_too() {
    let dir = folder("key");
    let (mut app, ctx) = with_key(&dir);
    assert_eq!(listed(&mut app), [(ROW.to_string(), "File › Scripts › Tools".to_string())]);
    let row = menus::menu_entries(&app).into_iter().find(|entry| entry.command.as_deref() == Some(scripts_menu::COMMAND)).unwrap();
    let chord = crate::keymap::stored::parse_vc("Shift+F11").unwrap();
    assert_eq!(row.shortcut, chord.to_string(), "the menu item shows the key");
    assert_eq!(press(&mut app, &ctx), 2, "{}", app.ui.status);
    let sets = serde_json::to_value(&app.ui.shortcut_sets).unwrap();
    // The folder's own name, as JSON escapes the separators of a Windows path.
    let folder_name = dir.file_name().unwrap().to_string_lossy();
    assert!(!sets.to_string().contains(&*folder_name), "the set names no folder of this computer: {sets}");
    restarted(&dir, &sets, |app, ctx| {
        assert_eq!(listed(app).len(), 1, "the row is there before the first listing");
        assert_eq!(press(app, ctx), 2, "{}", app.ui.status);
    });
}

#[test]
fn the_key_of_a_renamed_script_runs_nothing_until_the_file_is_back() {
    use crate::custom_toolbars::items::{menu_bar_items, search_entries};

    let dir = folder("key-renamed");
    let (mut app, ctx) = with_key(&dir);
    let file = dir.join("Scripts").join("Tools").join("Draw.jsx");
    let renamed = file.with_file_name("Renamed.jsx");
    std::fs::rename(&file, &renamed).unwrap();
    read(&mut app, &ctx);
    let ids: Vec<String> = listed(&mut app).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [ROW.replace("Draw", "Renamed"), ROW.to_string()], "the row stays while it has a key");
    assert!(menu_bar_items().find(ROW).is_some());
    assert!(!search_entries(Lang::EN, false).iter().any(|entry| entry.command().key() == ROW));
    assert_eq!(press(&mut app, &ctx), 0);
    assert_eq!(app.ui.status, NOT_LISTED);
    std::fs::rename(&renamed, &file).unwrap();
    read(&mut app, &ctx);
    assert_eq!(press(&mut app, &ctx), 2, "{}", app.ui.status);
}

#[test]
fn a_script_that_is_away_shows_its_file_name_beside_one_with_its_label() {
    let dir = folder("key-label");
    let (mut app, ctx) = with_key(&dir);
    let label = || shortcut_editor::entry(ROW).unwrap().label;
    std::fs::remove_file(dir.join("Scripts").join("Tools").join("Draw.jsx")).unwrap();
    read(&mut app, &ctx);
    assert_eq!(label(), "Draw");
    write(&dir, "Tools/Draw.js", "");
    read(&mut app, &ctx);
    assert_eq!(label(), "Draw.jsx");
}

#[test]
fn a_held_key_runs_its_script_once() {
    let dir = folder("key-held");
    let (mut app, ctx) = with_key(&dir);
    key(&mut app, &ctx, true, false);
    finish(&mut app);
    key(&mut app, &ctx, true, true);
    finish(&mut app);
    assert_eq!(started(&app), ["Draw.jsx"]);
}

#[test]
fn a_shortcut_saved_with_a_scripts_whole_path_moves_to_its_row() {
    let dir = folder("key-path");
    let path = write(&dir, "Tools/Draw.jsx", DRAW);
    let (mut app, ctx) = (app(&dir), ctx());
    let mut set = craft::keymap::Overrides::new();
    let saved = CommandRef::with_params(scripts_menu::COMMAND, json!({ "path": path }));
    let both = CommandRef::with_params(scripts_menu::COMMAND, json!({ "path": path, "script": "Tools/Draw.jsx" })).key();
    assert!(set.insert(saved.key(), vec!["Shift+F11".to_string()]));
    assert!(set.insert(both.clone(), vec!["Shift+F12".to_string()]));
    app.ui.shortcut_sets.save_as("Mine", set, &shortcut_editor::BUILTINS).unwrap();
    shortcut_editor::use_active_set(&mut app);
    key_frame(&mut app, &ctx, vec![]);
    read(&mut app, &ctx);
    // The set in use, and the saved one that `shortcuts.export` writes.
    for set in [&*app.shortcut_overrides, app.ui.shortcut_sets.active_overrides(&shortcut_editor::BUILTINS)] {
        assert_eq!(set.get(ROW), Some(&["Shift+F11".to_string()][..]));
        assert!(set.get(&saved.key()).is_none());
        assert_eq!(set.get(&both), Some(&["Shift+F12".to_string()][..]));
    }
    assert_eq!(press(&mut app, &ctx), 2, "{}", app.ui.status);
}

#[test]
fn a_scripts_own_row_wins_over_its_whole_path_with_spaces_in_the_key() {
    let dir = folder("key-path-spaces");
    let path = write(&dir, "Tools/Draw.jsx", DRAW);
    let (mut app, ctx) = (app(&dir), ctx());
    read(&mut app, &ctx);
    let saved = CommandRef::with_params(scripts_menu::COMMAND, json!({ "path": path })).key();
    let spaced = r#"ui.runInstalledScript { "script": "Tools/Draw.jsx" }"#;
    for texts in [vec!["Shift+F12".to_string()], vec![]] {
        let mut set = craft::keymap::Overrides::new();
        assert!(set.insert(saved.clone(), vec!["Shift+F11".to_string()]));
        assert!(set.insert(spaced, texts.clone()));
        assert!(shortcut_editor::move_script_paths(&mut set));
        assert_eq!(set.iter().collect::<Vec<_>>(), [(spaced, texts.as_slice())]);
    }
}

#[test]
fn a_script_is_asked_for_by_its_path_below_the_folder_only() {
    let dir = folder("script-param");
    let (mut app, _) = with_key(&dir);
    let outside = dir.join("outside.jsx");
    std::fs::write(&outside, DRAW).unwrap();
    let whole = outside.to_string_lossy().into_owned();
    for script in ["../outside.jsx", "Tools/../../outside.jsx", "", "Tools//Draw.jsx", "/Tools/Draw.jsx", ".hidden/Draw.jsx", whole.as_str()] {
        let params = json!({ "script": script });
        assert_eq!(scripts_menu::script_of(scripts_menu::COMMAND, &params), None, "{script}");
        assert!(menus::run_ui_command(&mut app, scripts_menu::COMMAND, &params).unwrap().is_err(), "{script}");
    }
    let both = json!({ "script": "Tools/Draw.jsx", "path": whole });
    assert!(menus::run_ui_command(&mut app, scripts_menu::COMMAND, &both).unwrap().is_err());
    assert!(started(&app).is_empty());
}

#[test]
fn the_shortcut_list_under_a_read_root_leaves_out_scripts_outside_it() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = folder("key-read-root");
    let (mut app, _) = with_key(&dir);
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let outside = AutomationRoots::new(&[&work], &[]).unwrap().unwrap();
    assert!(confine(Some(&outside), || listed(&mut app)).is_empty());
    let inside = AutomationRoots::new(&[&dir], &[]).unwrap().unwrap();
    assert_eq!(confine(Some(&inside), || listed(&mut app)).len(), 1);
}

#[test]
fn shortcut_text_and_csv_under_a_read_root_leave_out_scripts_outside_it() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let dir = folder("key-export-read-root");
    let (mut app, _) = with_key(&dir);
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let outside = AutomationRoots::new(&[&work], &[&work]).unwrap().unwrap();
    let inside = AutomationRoots::new(&[&dir], &[&work]).unwrap().unwrap();
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    for (format, extension, row) in [("text", "txt", "Draw\t"), ("csv", "csv", "Scripts › Tools › Draw,")] {
        let path = work.join(format!("shortcuts.{extension}"));
        for (roots, visible) in [(&outside, false), (&inside, true)] {
            confine(Some(roots), || app.run("shortcuts.exportText", json!({ "format": format, "path": path }))).unwrap();
            let exported = std::fs::read_to_string(&path).unwrap();
            assert_eq!(exported.contains(row), visible, "{format}");
        }
    }
}

#[test]
fn a_script_with_a_long_key_runs_from_the_menu() {
    let dir = folder("long-key");
    // Three bytes a character: over the key's limit in bytes, under the path limit Windows counts in characters.
    let script = format!("{}/{}/Draw.jsx", "あ".repeat(40), "い".repeat(40));
    write(&dir, &script, DRAW);
    let (mut app, ctx) = (app(&dir), ctx());
    read(&mut app, &ctx);
    let item = menus::menu_entries(&app).into_iter().find(|item| item.command.as_deref() == Some(scripts_menu::COMMAND)).unwrap();
    assert_eq!(&item.path[..2], ["File", "Scripts"]);
    assert_eq!(item.params, json!({ "script": script }));
    let id = CommandRef::with_params(scripts_menu::COMMAND, item.params.clone()).key();
    assert!(id.len() > 256);
    assert!(shortcut_editor::entry(&id).is_none());
    app.run("window.toolbar.new", json!({ "name": "Mine" })).unwrap();
    assert!(app.run("toolbar.addCommand", json!({ "command": id, "toolbar": "Mine" })).is_err());
    menus::invoke(&mut app, scripts_menu::COMMAND, item.params);
    finish(&mut app);
    assert_eq!(started(&app), ["Draw.jsx"]);
}

#[test]
fn a_toolbar_button_runs_its_script_and_stays_while_the_file_is_away() {
    use crate::custom_toolbars::items::{Row, button_text, menu_bar_items, search_entries};

    fn holds(rows: &[Row], at: usize) -> bool {
        rows.iter().any(|row| match row {
            Row::Item(index, _) => *index == at,
            Row::Menu(_, children) => holds(children, at),
            Row::Divider | Row::Heading(_) => false,
        })
    }

    let dir = folder("button");
    let file = write(&dir, "Tools/Draw….jsx", DRAW);
    let id = r#"ui.runInstalledScript {"script":"Tools/Draw….jsx"}"#;
    let (mut app, ctx) = (app(&dir), ctx());
    read(&mut app, &ctx);
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    app.run("toolbar.addCommand", json!({"command": id, "toolbar": "Mine"})).unwrap();
    assert_eq!(button_text(id, None, false).unwrap().label, "Draw…");
    let in_add_menu = || {
        let items = menu_bar_items();
        let at = items.items.iter().position(|item| item.command.key() == id).expect("the button's item");
        holds(&items.rows, at)
    };
    let in_search = |app: &mut VectorcraftApp, visible| {
        assert_eq!(search_entries(Lang::EN, false).iter().any(|entry| entry.command().key() == id), visible);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let found = crate::palette::command_matches(app, ui, "Draw", 100);
            assert_eq!(found.iter().any(|(key, _)| key == id), visible);
        });
        out.textures_delta.clear();
    };
    let click = |app: &mut VectorcraftApp| {
        let items = menu_bar_items();
        let run = items.find(id).expect("the button's item").run();
        menus::invoke(app, &run.id, run.params);
        finish(app);
    };
    let listed = scripts_menu::rows();
    assert!(in_add_menu());
    in_search(&mut app, true);
    click(&mut app);
    assert_eq!(started(&app), ["Draw….jsx"]);
    std::fs::remove_file(file).unwrap();
    read(&mut app, &ctx);
    assert_eq!(shape(&scripts_menu::items()), FIXED);
    assert!(!in_add_menu());
    in_search(&mut app, false);
    assert_ne!(scripts_menu::rows(), listed);
    click(&mut app);
    assert_eq!(app.ui.status, NOT_LISTED);
    assert_eq!(started(&app), ["Draw….jsx"]);
    write(&dir, "Tools/Draw….jsx", DRAW);
    read(&mut app, &ctx);
    assert!(in_add_menu());
    in_search(&mut app, true);
}

/// A script and a folder named like the app's own menus keep their names in Keyboard Shortcuts and on a button.
#[test]
fn a_scripts_row_and_button_keep_its_names_in_another_language() {
    let dir = folder("row-names");
    write(&dir, "File/Export.jsx", "");
    let (mut app, ctx) = (app(&dir), ctx());
    key_frame(&mut app, &ctx, vec![]);
    read(&mut app, &ctx);
    let id = r#"ui.runInstalledScript {"script":"File/Export.jsx"}"#;
    let de = Lang::from_code("de").unwrap();
    let menus = ["File", "Scripts"].map(|title| crate::i18n::tr(de, title));
    assert_ne!(menus[0], "File");
    let items = crate::custom_toolbars::items::menu_bar_items();
    let item = items.find(id).unwrap();
    assert_eq!((item.shown_label(de), item.shown_path(de)), ("Export".to_string(), vec![menus[0].to_string(), menus[1].to_string(), "File".into()]));
    let entry = shortcut_editor::entry(id).unwrap();
    crate::i18n::set_current(de);
    let shown = shortcut_editor::shown_name(&entry);
    crate::i18n::set_current(Lang::EN);
    assert_eq!(shown, format!("{} › {} › File › Export", menus[0], menus[1]));
}

/// Each subfolder is one part of a script's menu path in Keyboard Shortcuts, also when its name has ` › ` in it, and the
/// parts after File › Scripts are marked as names of the user's own.
#[test]
fn a_scripts_row_has_a_part_for_each_of_its_folders() {
    let dir = folder("row-parts");
    write(&dir, "Batch › Output/Web/Export.jsx", "");
    let (mut app, ctx) = (app(&dir), ctx());
    key_frame(&mut app, &ctx, vec![]);
    read(&mut app, &ctx);
    let script = CommandRef::with_params(scripts_menu::COMMAND, json!({"script": "Batch › Output/Web/Export.jsx"}));
    let defs = crate::keymap::catalog_defs(crate::keymap::platform(), &shortcut_editor::snapshot());
    let def = defs.iter().find(|def| def.command == script).unwrap();
    assert_eq!(def.paths, [["File", "Scripts", "Batch › Output", "Web", "Export"].map(String::from).to_vec()]);
    assert_eq!(def.own_names, [(0, 2), (0, 3), (0, 4)]);
}

/// The Keyboard Shortcuts window in German shows the subfolder File and the script Export with the names they have on
/// disk, after the translated titles of File › Scripts.
#[test]
fn the_keyboard_shortcuts_window_shows_a_scripts_folder_as_written_in_another_language() {
    let dir = folder("dialog-names");
    write(&dir, "File/Export.jsx", "");
    let (mut app, ctx) = (app(&dir), ctx());
    let de = Lang::from_code("de").unwrap();
    app.run("app.language", json!({"lang": de.code()})).unwrap();
    read(&mut app, &ctx);
    shortcut_editor::open(&mut app);
    let script = CommandRef::with_params(scripts_menu::COMMAND, json!({"script": "File/Export.jsx"}));
    app.shortcuts_dialog.as_mut().unwrap().state.select(&script);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
    let mut painted = String::new();
    for _ in 0..4 {
        let raw = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        painted = crate::tests_labels::shapes_text(&crate::testing::app_frame(&mut app, &ctx, raw));
    }
    crate::i18n::set_current(Lang::EN);
    let [file, scripts, export] = ["File", "Scripts", "Export"].map(|s| crate::i18n::tr(de, s));
    assert_ne!((file, export), ("File", "Export"), "German translates both names as text of the app");
    let place = format!("{file} › {scripts} › File › Export · {}", scripts_menu::COMMAND);
    assert!(painted.contains(&place), "{place} is not in:\n{painted}");
}

#[test]
fn a_slow_first_read_says_so_until_its_listing_comes() {
    let dir = folder("slow");
    let app = app(&dir);
    write(&dir, "first.js", "");
    let asked = craft::platform::clock::monotonic_ms() / 1000.0;
    scripts_menu::refresh(&app, &ctx());
    let started = craft::platform::clock::monotonic_ms() / 1000.0;
    // The read started between `asked` and `started`, and its result is not taken in yet.
    let before = scripts_menu::revision();
    assert_eq!(shape(&scripts_menu::items_at(asked + scripts_menu::SLOW_SECS / 2.0)), format!("({}), -, {FIXED}", scripts_menu::LOADING));
    assert_eq!(shape(&scripts_menu::items_at(started + 1.5 * scripts_menu::SLOW_SECS)), format!("({}), -, {FIXED}", scripts_menu::SLOW));
    assert_eq!(scripts_menu::revision(), before, "the note follows the clock, not a flag");
    scripts_menu::finish();
    assert_eq!(shape(&scripts_menu::items_at(started + 10.0 * scripts_menu::SLOW_SECS)), format!("first, -, {FIXED}"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn with_run_startup_scripts_on_other_script_with_a_missing_file_fails_before_the_startup_scripts() {
    let dir = folder("startup-missing");
    let mut app = app(&dir);
    startup_folder(&mut app, &dir);
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    let missing = dir.join("gone.jsx").to_string_lossy().into_owned();
    let alone = app.run("script.run", json!({ "path": missing })).unwrap_err();
    app.session.prefs.show_external_script_warning = false;
    let e = menus::run_ui_command(&mut app, "ui.runScript", &json!({ "path": missing })).unwrap().unwrap_err();
    assert_eq!(e, alone, "the error script.run gives");
    assert!(!app.session.script_running());
    assert!(started(&app).is_empty(), "no startup script ran");
    // The warning opens first; its Run button shows the error.
    app.session.prefs.show_external_script_warning = true;
    app.status("before");
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "path": missing })).unwrap().unwrap();
    assert!(super::script_dialogs::is_open::<crate::dialogs::script_run::RunQuestion>(&app));
    assert!(super::script_dialogs::confirm(&mut app, crate::dialogs::script_run::KIND));
    assert_eq!(app.ui.status, alone, "the error script.run gives, after the warning");
    assert!(!app.session.script_running());
    assert!(started(&app).is_empty(), "no startup script ran after the warning");
}

#[test]
fn a_menu_run_with_a_startup_scripts_folder_that_cannot_be_read_says_so_and_runs_the_chosen_script() {
    let dir = folder("startup-menu-unreadable");
    let mut app = app(&dir);
    let startup = dir.join("Startup Scripts");
    std::fs::write(&startup, "not a folder").unwrap();
    app.session.attach_startup_scripts_dir(startup);
    app.session.prefs.show_external_script_warning = false;
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    app.status("before");
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": DRAW, "name": "chosen" })).unwrap().unwrap();
    let note = script_runs::STARTUP_UNREADABLE.to_string();
    assert_eq!(app.ui.status, note);
    finish(&mut app);
    assert_eq!(started(&app), ["chosen"]);
    assert_eq!(app.ui.status, note, "the note stays in sight when the chosen script ends");
    assert_eq!(app.ui.status_notes, Some((note.clone(), vec![note, "Ran chosen".to_string()])));
}

#[test]
fn startup_scripts_that_cannot_start_and_a_folder_not_read_in_full_all_stay_in_the_status_bar() {
    let dir = folder("startup-notes");
    let mut app = app(&dir);
    app.status("before");
    let reply = json!({
        "failed": [{"name": "0.jsx", "error": "too large"}, {"name": "1.jsx", "error": "cannot be read"}],
        "truncated": true,
        "unreadable": false,
    });
    script_runs::reply_notes(&mut app, &reply);
    let notes = vec!["0.jsx: too large".to_string(), "1.jsx: cannot be read".to_string(), script_runs::STARTUP_TRUNCATED.to_string()];
    assert_eq!(app.ui.status, "0.jsx: too large", "the first note shows");
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)), "the hover lists every note");
    // A reply with nothing left out keeps the message.
    script_runs::reply_notes(&mut app, &json!({"failed": [], "truncated": false, "unreadable": false}));
    assert_eq!(app.ui.status, "0.jsx: too large");
}
