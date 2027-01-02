use std::sync::Arc;

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::RecoveryStore;
use vectorcraft_engine::plugin_events::Notice;

use super::*;
use crate::Services;
use crate::chrome::status_bar::status_hover;
use crate::chrome::status_message;
use crate::i18n::{Lang, LangExt as _};
use crate::opening::tests::with_threads;

/// Notices with a German text, in the order the status bar shows them.
const NOTICES: [&str; 2] = ["fonts not copied: Example Sans", "Sent to Office"];

/// An app that shows and keeps the start's [`NOTICES`], whose files read as `file`.
fn started(file: Result<Vec<u8>, String>) -> VectorcraftApp {
    started_with(file, Services::default())
}

/// [`started`] with the host's other `services`.
fn started_with(file: Result<Vec<u8>, String>, services: Services) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.services.read = Some(Box::new(move |_: &str| file.clone()));
    for notice in NOTICES.iter().rev() {
        app.status_first(*notice);
    }
    keep(&mut app);
    app
}

/// A document's bytes.
fn document() -> Vec<u8> {
    vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false)
}

/// The notices with `message` after them.
fn before(message: &str) -> String {
    format!("{}; {message}", NOTICES.join("; "))
}

/// The notices stay before the line that says a file is opening and are alone once it has opened. The next message
/// replaces them.
#[test]
fn the_notices_stay_while_a_file_opens() {
    with_threads(|| {
        let mut app = started(Ok(document()));
        crate::io::open_reporting(&mut app, "/art/first.vectorcraft").unwrap();
        files_asked(&mut app);
        poll(&mut app);
        assert_eq!(status_message(&app), before("Opening first.vectorcraft…"));
        crate::opening::tests::open_ready(&mut app);
        poll(&mut app);
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(status_message(&app), NOTICES.join("; "));
        poll(&mut app);
        assert_eq!(status_message(&app), NOTICES.join("; "), "they stay until another message");
        app.status("Later");
        assert_eq!(status_message(&app), "Later");
        poll(&mut app);
        assert!(app.ui.start_notices.is_none());
    });
}

/// The app's frame ends the start's work, and the notices that no message followed are the status text until the next
/// one.
#[test]
fn a_frame_ends_the_start_that_set_no_message() {
    let mut app = started(Ok(document()));
    let ctx = crate::testing::ui_context();
    files_asked(&mut app);
    app.tick(&ctx);
    assert_eq!(status_message(&app), NOTICES.join("; "));
    app.status("Later");
    assert_eq!(status_message(&app), "Later");
    app.tick(&ctx);
    assert!(app.ui.start_notices.is_none());
}

/// A warning that the app gives by itself goes after the notices that still show, during the start's work and after it,
/// with and without a message between. The next such warning replaces it. Notices that another message replaced do not
/// come back.
#[test]
fn a_warning_the_app_gives_by_itself_goes_after_the_notices() {
    let warn = |app: &mut VectorcraftApp, warning: &str| beside(app, |app| app.status(warning));
    for (message, ended) in [(None, false), (Some("Opened"), false), (None, true), (Some("Opened"), true)] {
        let mut app = started(Ok(document()));
        if let Some(message) = message {
            app.status(message);
        }
        if ended {
            files_asked(&mut app);
            poll(&mut app);
        }
        for warning in ["A warning", "Another warning"] {
            warn(&mut app, warning);
            assert_eq!(status_message(&app), before(warning), "{message:?}, ended {ended}");
            poll(&mut app);
            assert_eq!(status_message(&app), before(warning), "{message:?}, ended {ended}, a frame later");
        }

        files_asked(&mut app);
        poll(&mut app);
        app.status("Later");
        assert_eq!(status_message(&app), "Later", "{message:?}, ended {ended}");
        warn(&mut app, "A warning");
        assert_eq!(status_message(&app), "A warning", "{message:?}, ended {ended}");
    }
}

/// A store of recovery copies that can't be listed, so no round of copies can start.
struct Unlistable;

impl RecoveryStore for Unlistable {
    fn list(&self) -> Result<Vec<String>, String> {
        Err("the store can't be listed".into())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        Err(format!("no entry {name}"))
    }
    fn write(&self, _name: &str, _bytes: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn remove(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn location(&self) -> String {
        "a store".into()
    }
}

/// A warning of Data Recovery's or the automatic saves' timer, or of a plug-in that reacts to a change, goes after the
/// notices once the start has ended, with a changed document open. The next message replaces them.
#[test]
fn warnings_of_timers_and_plugin_handlers_go_after_the_notices() {
    fn recovery_round(app: &mut VectorcraftApp) {
        for now in [0.0, 120.0] {
            crate::recovery::tick(app, now);
        }
    }
    fn automatic_save(app: &mut VectorcraftApp) {
        app.session.prefs.save_to_file_automatically = true;
        app.session.prefs.save_to_file_interval = 1;
        app.ui.answering_control = true;
        for now in [0.0, 60.0] {
            crate::autosave::frame(app, now);
        }
        app.ui.answering_control = false;
    }
    fn plugin_handler(app: &mut VectorcraftApp) {
        let notice = Notice {
            plugin: "test.example".into(),
            name: "Example".into(),
            event: "document.changed",
            level: vectorcraft_plugins::LogLevel::Warn,
            text: "nothing to measure".into(),
            failure: None,
        };
        assert!(app.show_event_notices(vec![notice]));
    }
    type Give = fn(&mut VectorcraftApp);
    let cases: [(&str, Give); 3] = [
        ("Couldn't save recovery data: the store can't be listed", recovery_round),
        ("Saving changes to the file automatically waits until the agent's request ends.", automatic_save),
        ("Example: nothing to measure", plugin_handler),
    ];
    for (warning, give) in cases {
        let mut app = started_with(Ok(document()), Services { recovery_store: Some(Arc::new(Unlistable)), ..Services::default() });
        crate::io::open_reporting(&mut app, "/art/first.vectorcraft").unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        files_asked(&mut app);
        poll(&mut app);
        assert!(app.ui.start_notices.as_ref().is_some_and(|kept| kept.settled.is_some()), "{warning}: the start has ended");

        give(&mut app);
        assert_eq!(status_message(&app), before(warning));
        poll(&mut app);
        assert_eq!(status_message(&app), before(warning), "a frame later");
        app.status("Later");
        assert_eq!(status_message(&app), "Later", "{warning}");
    }
}

/// A file that can't be opened leaves its error after the notices, each translated as it is alone.
#[test]
fn an_open_error_goes_after_the_notices() {
    let mut app = started(Err("read failed".into()));
    assert!(crate::io::open_reporting(&mut app, "/art/first.vectorcraft").is_err());
    let error = app.ui.status.clone();
    files_asked(&mut app);
    poll(&mut app);
    assert_eq!(status_message(&app), before(&error));

    let de = Lang::from_code("de").unwrap();
    crate::i18n::set_current(de);
    let shown = status_message(&app);
    crate::i18n::set_current(Lang::EN);
    let parts = [NOTICES[0], NOTICES[1], &error].map(|part| crate::i18n::message(de, part));
    assert_ne!(parts[0], NOTICES[0], "the fixture has a translated notice");
    assert_eq!(shown, parts.join("; "));
}

/// The notes of startup scripts that could not start stay in the hover after the notices, and the script's name is
/// shown as it is.
#[test]
fn startup_script_notes_go_after_the_notices() {
    let mut app = started(Ok(document()));
    let name = "script file read refused: demo.js";
    let error = "line 1, column 1: SyntaxError (syntax)";
    crate::script_runs::reply_notes(&mut app, &json!({"failed": [{"name": name, "error": error}], "truncated": true}));
    files_asked(&mut app);
    poll(&mut app);
    let hover = status_hover(&app).unwrap();
    let script = format!("{name}: {error}");
    assert_eq!(hover, [NOTICES[0], NOTICES[1], &script, crate::script_runs::STARTUP_TRUNCATED].map(|note| format!("• {note}")).join("\n"));

    crate::i18n::set_current(Lang::from_code("sv").unwrap());
    let shown = status_message(&app);
    crate::i18n::set_current(Lang::EN);
    assert!(shown.contains(&format!("; {name}")) && !shown.contains(&script), "{shown}");
}

/// The hover lists an open's whole message with its notes, since the list takes the place of the status line, and many
/// notices leave room for them.
#[test]
fn the_hover_keeps_an_open_message_and_its_notes() {
    let mut app = started(Ok(document()));
    for i in 0..40 {
        app.status_first(format!("notice {i}"));
    }
    keep(&mut app);
    crate::io::show_opened(&mut app, Some("1 linked file changed".into()), vec!["a note".into(), "another note".into()]);
    let hover = status_hover(&app).unwrap();
    let lines: Vec<&str> = hover.lines().collect();
    let message = format!("• {}", app.ui.status);
    assert!(message.contains("1 linked file changed"), "{message}");
    assert_eq!(lines[0], "• notice 39");
    assert_eq!(lines[lines.len() - 4..], ["… (+27)", &message, "• a note", "• another note"]);
}

/// The notices stay until the start's files have been asked for and its work has ended, and the next message replaces
/// them, also when none was set over them before.
#[test]
fn the_notices_stay_until_the_start_has_ended() {
    let mut app = started(Ok(document()));
    for message in ["Opened", "Opened again"] {
        app.status(message);
        poll(&mut app);
        assert_eq!(status_message(&app), before(message), "files are still held back");
    }
    files_asked(&mut app);
    poll(&mut app);
    assert_eq!(status_message(&app), before("Opened again"));
    app.status("Later");
    assert_eq!(status_message(&app), "Later");

    let mut app = started(Ok(document()));
    files_asked(&mut app);
    for _ in 0..2 {
        poll(&mut app);
        assert_eq!(status_message(&app), NOTICES.join("; "), "the status text is the notices themselves");
    }
    assert!(beside_progress(&app.ui).is_empty(), "later progress hides them as it hides any status text");
    app.status("Later");
    assert_eq!(status_message(&app), "Later");

    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    keep(&mut app);
    app.status("Opened");
    assert_eq!(status_message(&app), "Opened", "a start without notices adds none");
}

/// A notice that says something else later changes where it stands: in the status text, and before the message of a file
/// that the start opened. That message stays.
#[test]
fn a_notice_is_reworded_where_it_stands() {
    let (old, new) = ("not copied", "copied later");
    let reworded = NOTICES.map(|notice| notice.replace(old, new)).join("; ");
    let mut app = started(Ok(document()));
    assert!(!reword(&mut app, "another notice", new));
    assert_eq!(status_message(&app), NOTICES.join("; "));
    assert!(reword(&mut app, old, new));
    assert_eq!(status_message(&app), reworded, "the status text is the notices themselves");
    assert_eq!(app.status_parts().len(), NOTICES.len(), "each notice is still translated as it is alone");
    app.status("Opened");
    assert_eq!(status_message(&app), format!("{reworded}; Opened"));

    let mut app = started(Ok(document()));
    app.status("Opened");
    files_asked(&mut app);
    poll(&mut app);
    assert!(reword(&mut app, old, new));
    poll(&mut app);
    assert_eq!(app.ui.status, "Opened");
    assert_eq!(status_message(&app), format!("{reworded}; Opened"), "after the start's work too");
    app.status("Later");
    assert_eq!(status_message(&app), "Later");
}

/// Keeps the notices while a script, a question, or an activation queued behind a question is the only work left.
#[test]
fn the_notices_wait_for_scripts_questions_and_activations() {
    use crate::tests::picks::{close_shown, show_question};

    for work in ["script", "question", "activation"] {
        let mut app = started(Ok(document()));
        let path = "/art/first.vectorcraft";
        let question = match work {
            "script" => {
                app.session.script_frames = true;
                app.run("script.run", json!({"source": "1", "name": "startup.js"})).unwrap();
                assert!(app.session.script_running());
                None
            }
            "activation" => {
                crate::io::open_path(&mut app, path).unwrap();
                app.run("file.new", json!({})).unwrap();
                let question = show_question(&mut app);
                assert_eq!(crate::io::open_reporting(&mut app, path).unwrap(), serde_json::Value::Null);
                close_shown(&mut app, question);
                assert!(crate::opening::may_switch(&mut app));
                assert_eq!(app.opening.activate.len(), 1);
                None
            }
            _ => Some(show_question(&mut app)),
        };

        files_asked(&mut app);
        poll(&mut app);
        app.status("While working");
        poll(&mut app);
        assert_eq!(status_message(&app), before("While working"), "{work}");

        if let Some(question) = question {
            close_shown(&mut app, question);
        }
        for _ in 0..10_000 {
            if !app.session.script_running() {
                break;
            }
            crate::script_runs::poll(&mut app);
        }
        assert!(!app.session.script_running());
        assert!(crate::opening::drain_activations(&mut app));
        assert!(!at_work(&mut app), "{work}");
        poll(&mut app);
        assert_eq!(status_message(&app), before(&app.ui.status), "{work}");
        app.status("Later");
        assert_eq!(status_message(&app), "Later", "{work}");
        poll(&mut app);
        assert!(app.ui.start_notices.is_none(), "{work}");
    }
}

/// A command's error that repeats the message the start ended with replaces the notices too.
#[test]
fn a_repeated_command_error_replaces_the_notices() {
    let mut app = started(Ok(document()));
    let error = app.run("document.node", json!({"id": 999_999})).unwrap_err();
    files_asked(&mut app);
    poll(&mut app);
    assert_eq!(status_message(&app), before(&crate::i18n::msg(&error)));
    assert_eq!(app.run("document.node", json!({"id": 999_999})).unwrap_err(), error);
    assert_eq!(status_message(&app), crate::i18n::msg(&error));
}

/// The error of a command that the app runs by itself goes after the notices, also when it repeats the one before it.
#[test]
fn an_error_of_a_command_the_app_runs_by_itself_goes_after_the_notices() {
    let mut app = started(Ok(document()));
    files_asked(&mut app);
    poll(&mut app);
    for times in [1, 2] {
        let mut error = String::new();
        beside(&mut app, |app| error = app.run("document.node", json!({"id": 999_999})).unwrap_err());
        for _ in 0..2 {
            assert_eq!(status_message(&app), before(&crate::i18n::msg(&error)), "failed {times} times");
            poll(&mut app);
        }
    }
    app.status("Later");
    assert_eq!(status_message(&app), "Later");
}

/// A message written to the status text without a new write count follows the notices while the start works and
/// replaces them afterward.
#[test]
fn status_replacements_without_a_new_count_follow_the_notices_until_the_start_settles() {
    let mut app = started(Ok(document()));
    let sets = app.ui.status_sets;
    assert_eq!(status_message(&app), NOTICES.join("; "));

    app.ui.status = "Starting a script".into();
    poll(&mut app);
    assert_eq!(status_message(&app), before("Starting a script"));
    files_asked(&mut app);
    poll(&mut app);
    assert_eq!(status_message(&app), before("Starting a script"));

    let error = app.run("document.node", json!({"id": 999_999})).unwrap_err();
    assert_eq!(app.ui.status_sets, sets);
    assert_eq!(status_message(&app), crate::i18n::msg(&error));
    poll(&mut app);
    assert!(app.ui.start_notices.is_none());
}
