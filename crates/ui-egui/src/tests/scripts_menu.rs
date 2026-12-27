//! File › Scripts lists the Scripts folder: its scripts and subfolders above Check Script… and
//! Other Script…, names shown as they are, a listed script run without the warning, a script that
//! is gone, the notes and the reads of the folder.

use std::sync::Arc;
use std::time::Duration;

use craft::host::{AppInfo, Host, ThreadJobs};
use craft::menu::Node;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::menus;
use crate::{VectorcraftApp, script_runs, scripts_menu};

include!("../tests/support/tests/scripts_menu.rs");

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
