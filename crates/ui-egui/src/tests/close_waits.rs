//! A close, a Quit, a second save and an export asked for while a file is still being written: the
//! interface goes on drawing frames, and what was asked for follows once the file is written.

use std::sync::Arc;

use craft::quit::CloseAnswer;
use craft::ui::dialog::{HostedUnsavedChangesDialog, PromptChoice};
use craft::ui::shell::embed::CloseDecision;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
use vectorcraft_engine::font_install::Cancel;

use super::background::{Files, Gate, app, written};
use crate::unsaved::WaitPrompt;
use crate::{VectorcraftApp, background, export_progress};

include!("../tests/support/tests/close_waits.rs");

/// Makes the jobs in progress old enough for the prompt.
fn age(app: &mut VectorcraftApp) {
    for job in &mut app.background.jobs {
        job.started -= 2.0 * export_progress::DELAY;
    }
}

fn prompt_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.is_open::<WaitPrompt>())
}

/// The first line of the open prompt.
fn prompt_message(app: &VectorcraftApp) -> String {
    app.dialogs().unwrap().with(|h| h.get_mut::<WaitPrompt>().expect("the prompt is open").0.shown_message(&app.host))
}

/// Presses the prompt's button `choice` and draws the frame that reads it.
fn press(app: &mut VectorcraftApp, choice: PromptChoice) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<WaitPrompt>().expect("the prompt is open").0.set_choice(choice);
        assert!(h.confirm::<WaitPrompt>(&ctx));
    });
    frame(app);
}

/// Quit also follows a font that is being installed. When that takes long the prompt shows, whose Cancel gives up the
/// Quit and whose Quit Without Waiting quits before the font is installed.
#[test]
fn quit_follows_a_font_being_installed() {
    for choice in [None, Some(PromptChoice::Cancel), Some(PromptChoice::Alternate)] {
        let mut app = app(Gate::default()).0;
        app.now_override = Some(0.0);
        let (release, released) = std::sync::mpsc::channel::<()>();
        background::look_up_to_the_end(&mut app, "test-font-install", Box::new(|_| {}), Cancel::new(), move || {
            let _ = released.recv();
            Box::new(|_: &mut VectorcraftApp| {})
        });
        assert!(matches!(app.close_decision(), CloseDecision::Hold), "{choice:?}");
        frame(&mut app);
        assert!(!prompt_open(&app) && !app.quits(), "{choice:?}: not before the delay");
        app.now_override = Some(2.0 * export_progress::DELAY);
        frame(&mut app);
        assert_eq!(prompt_message(&app), "A font is still being installed or removed.", "{choice:?}");
        if let Some(choice) = choice {
            press(&mut app, choice);
        }
        assert_eq!(app.quits(), choice == Some(PromptChoice::Alternate), "{choice:?}: before the font is installed");
        release.send(()).unwrap();
        background::wait_lookups(&mut app);
        frame(&mut app);
        frame(&mut app);
        assert!(!prompt_open(&app), "{choice:?}");
        assert_eq!(app.quits(), choice != Some(PromptChoice::Cancel), "{choice:?}: once the font is installed");
    }
}

/// Quit Without Waiting does not apply the result of a font that was installed, which has no time limit.
#[test]
fn quit_without_waiting_drops_the_result_of_a_font() {
    let mut app = app(Gate::default()).0;
    let install = || -> background::Lookup { Box::new(|app: &mut VectorcraftApp| app.status("applied")) };
    background::look_up_to_the_end(&mut app, "test-font-install", Box::new(|_| {}), Cancel::new(), install);
    background::wait_awaited_within(&mut app, std::time::Duration::from_secs(60));
    assert!(app.background.idle(), "the font was installed");
    background::poll(&mut app);
    assert_ne!(app.ui.status, "applied");
}

/// Quit Without Waiting stops a change to the font store that has not begun, and waits for the end of one that has.
#[test]
fn quit_without_waiting_does_not_cut_a_font_write_short() {
    for writes in [false, true] {
        let mut app = app(Gate::default()).0;
        let stop = Cancel::with_commit_notification(|| {});
        assert!(!writes || stop.begin_commit());
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (report, reported) = std::sync::mpsc::channel();
        let flag = stop.clone();
        background::look_up_to_the_end(&mut app, "test-font-install", Box::new(|_| {}), stop, move || {
            let _ = released.recv();
            report.send(flag.begin_commit()).unwrap();
            Box::new(|_: &mut VectorcraftApp| {})
        });
        let goes_on = release.clone();
        background::ON_WAIT.set(Some(Box::new(move || goes_on.send(()).unwrap())));
        background::wait_awaited_within(&mut app, std::time::Duration::ZERO);
        let waited = background::ON_WAIT.take().is_none();
        assert_eq!((waited, app.background.idle()), (writes, writes), "the quit waits for the write only");
        if writes {
            assert_eq!(reported.try_recv(), Ok(true), "the write ended before the quit went on");
        } else {
            release.send(()).unwrap();
            assert_eq!(reported.recv(), Ok(false), "the font store is not written");
        }
    }
}

/// The prompt of a Quit that follows a file and a font names the font once the file is written.
#[test]
fn the_quit_prompt_names_the_font_once_the_file_is_written() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    let (release, released) = std::sync::mpsc::channel::<()>();
    background::look_up_to_the_end(&mut app, "test-font-install", Box::new(|_| {}), Cancel::new(), move || {
        let _ = released.recv();
        Box::new(|_: &mut VectorcraftApp| {})
    });
    assert!(matches!(app.close_decision(), CloseDecision::Hold));
    app.now_override = Some(2.0 * export_progress::DELAY);
    frame(&mut app);
    // The document has its new file's name once the file is written.
    let title = app.session.active().unwrap().title();
    assert!(prompt_message(&app).contains(&title), "{title:?} in {}", prompt_message(&app));
    gate.open();
    background::wait_until(&mut app, |_| false);
    frame(&mut app);
    frame(&mut app);
    assert!(!app.quits());
    assert_eq!(prompt_message(&app), "A font is still being installed or removed.");
    release.send(()).unwrap();
    background::wait_lookups(&mut app);
    frame(&mut app);
    frame(&mut app);
    assert!(app.quits() && !prompt_open(&app));
}

/// A recovery store whose documents wait for the gate. Listing it opens the gate, so a test whose own thread uses the
/// store while a document waits fails instead of hanging.
struct HeldStore {
    memory: MemoryStore,
    gate: Gate,
    entered: std::sync::mpsc::SyncSender<()>,
    /// The store was listed after a document started to wait.
    listed: std::sync::atomic::AtomicBool,
    waiting: std::sync::atomic::AtomicBool,
}

impl RecoveryStore for HeldStore {
    fn list(&self) -> Result<Vec<String>, String> {
        use std::sync::atomic::Ordering::SeqCst;
        if self.waiting.load(SeqCst) {
            self.listed.store(true, SeqCst);
            self.gate.open();
        }
        self.memory.list()
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.memory.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if name.ends_with(".vectorcraft") {
            self.waiting.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = self.entered.try_send(());
            self.gate.wait();
            self.waiting.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        self.memory.write(name, bytes)
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.memory.remove(name)
    }
    fn location(&self) -> String {
        self.memory.location()
    }
    fn lock(&self, area: &str) -> Result<vectorcraft_engine::cmd::recovery::Lock, String> {
        self.memory.lock(area)
    }
}

/// A recovery copy that does not end holds neither the second close of a window without graphics nor Quit Without
/// Waiting, which asks about the document that has no copy.
#[test]
fn a_stuck_recovery_copy_does_not_hold_the_app() {
    for quit in [false, true] {
        let gate = Gate::default();
        let mut app = app(Gate::default()).0;
        let (entered, stores) = std::sync::mpsc::sync_channel(1);
        let store = Arc::new(HeldStore { memory: MemoryStore::default(), gate: gate.clone(), entered, listed: false.into(), waiting: false.into() });
        app.session.recovery.set_store(store.clone());
        // A frame does not look for copies left behind, which lists the store.
        crate::recovery::set_checked(&mut app, true);
        app.now_override = Some(0.0);
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        rect(&mut app);
        crate::recovery::tick(&mut app, 0.0);
        assert_eq!(crate::recovery::tick(&mut app, 1e6), 1);
        stores.recv().unwrap();
        if quit {
            app.run("app.quit", json!({})).unwrap();
            age(&mut app);
            frame(&mut app);
            press(&mut app, PromptChoice::Alternate);
            assert!(asks_to_save(&app) && !app.quits());
        } else {
            app.close_without_questions();
            app.close_without_questions();
            assert!(matches!(app.close_decision(), CloseDecision::Close));
        }
        assert!(!store.listed.load(std::sync::atomic::Ordering::SeqCst), "quit: {quit}");
        gate.open();
    }
}

/// A control client's close of another document does not take the place of a Quit whose Save answer is written, but
/// whose document's export asks about replacing files.
#[test]
fn a_control_clients_close_keeps_a_quit_that_a_replace_question_holds() {
    use crate::dialogs::confirm::{REPLACE_FILES, ask_replace_files};
    let (mut app, held, saving) = answered_save("app.quit");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    let other = app.session.active().unwrap().uid;
    let export = move |app: &mut VectorcraftApp| {
        ask_replace_files(app, saving, &["/docs/Box.usda".to_string()], &[], "", "edit.undo", json!({}));
        Ok(json!({}))
    };
    background::queue(&mut app, background::Waits::All, background::Kind::Export, "Exporting docs".into(), export).unwrap();
    held.open();
    app.ui.answering_control = true;
    let r = app.run("file.close", json!({})).unwrap();
    app.ui.answering_control = false;
    assert_eq!(r, json!({"pending": REPLACE_FILES}));
    super::picks::answer_replace(&mut app, false);
    frame(&mut app);
    frame(&mut app);
    assert_eq!(uids(&app), [other], "the Quit closed the saved document");
    assert!(asks_to_save(&app), "and went on to the next one");
}

/// A control client that answers a replace question can close the document before the next frame.
#[test]
fn a_control_clients_close_follows_its_answer_to_a_replace_question() {
    use crate::dialogs::confirm::{REPLACE_FILES, ReplaceFilesPrompt, ask_replace_files};
    let (mut app, _) = app(Gate::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let doc = app.session.active().unwrap().uid;
    ask_replace_files(&mut app, doc, &["/docs/Box.usda".to_string()], &[], "", "edit.undo", json!({}));
    app.ui.answering_control = true;
    assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending": REPLACE_FILES}));
    assert!(uids(&app).contains(&doc));
    let ctx = app.ui_ctx.clone().unwrap();
    assert!(app.dialogs().unwrap().with(|h| h.cancel::<ReplaceFilesPrompt>(&ctx)));
    app.run("file.close", json!({})).unwrap();
    app.ui.answering_control = false;
    assert!(!uids(&app).contains(&doc), "the question has its answer");
}

/// A control client's Close Others closes nothing while a document that it closes has a replace question. A question of the
/// document that it keeps does not hold it.
#[test]
fn a_control_clients_close_others_follows_the_replace_questions_of_what_it_closes() {
    use crate::dialogs::confirm::{REPLACE_FILES, ask_replace_files};
    for (kept, reply, left) in [(1, json!({"pending": REPLACE_FILES}), 2), (0, json!({"closed": 1}), 1)] {
        let (mut app, _) = app(Gate::default());
        for _ in 0..2 {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        }
        let asked = uids(&app)[0];
        ask_replace_files(&mut app, asked, &["/docs/Box.usda".to_string()], &[], "", "edit.undo", json!({}));
        app.ui.answering_control = true;
        assert_eq!(app.run("file.closeOthers", json!({"index": kept})).unwrap(), reply, "document {kept} stays");
        app.ui.answering_control = false;
        assert_eq!((uids(&app).len(), uids(&app)[0]), (left, asked), "document {kept} stays");
    }
}

/// The second of two replace questions opens in the frame after the first one's OK, and both run what they allow.
#[test]
fn each_of_two_replace_questions_keeps_its_answer() {
    use crate::dialogs::confirm::ask_replace_files_noting;
    use crate::tests::picks::{draw_dialogs, open_dialogs};
    let (mut app, _) = app(Gate::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let doc = app.session.active().unwrap().uid;
    let ran = Arc::new(std::sync::Mutex::new(vec![]));
    for name in ["first", "second"] {
        let ran = ran.clone();
        let then = move |_: &mut VectorcraftApp| {
            ran.lock().unwrap().push(name);
            Ok(Value::Null)
        };
        ask_replace_files_noting(&mut app, doc, &[format!("/docs/{name}.svg")], &[], "", Box::new(then));
    }
    let ctx = app.ui_ctx.clone().unwrap();
    for _ in 0..2 {
        let id = open_dialogs(&app).last().map(|d| d.id).expect("a question is open");
        assert!(app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id)));
        draw_dialogs(&mut app, &ctx);
    }
    assert_eq!(*ran.lock().unwrap(), ["first", "second"]);
}

/// Quit does not go through before the message about an export that failed under its prompt has shown.
#[test]
fn a_message_behind_the_prompt_shows_before_the_app_quits() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    let export = |app: &mut VectorcraftApp| {
        crate::dialogs::confirm::tell(app, "Can't export", "disk full");
        Ok(json!({}))
    };
    background::queue(&mut app, background::Waits::All, background::Kind::Export, "Exporting docs".into(), export).unwrap();
    app.run("app.quit", json!({})).unwrap();
    age(&mut app);
    frame(&mut app);
    assert!(prompt_open(&app));
    // The save's result starts the queued export in the frame that dismisses the prompt.
    gate.open();
    background::wait_until(&mut app, |_| false);
    frame(&mut app);
    frame(&mut app);
    assert!(app.dialogs().unwrap().with(|h| h.is_open::<crate::dialogs::confirm::Message>()));
    assert_ne!(app.ui.status, "quit");
    close_dialogs(&mut app);
    frame(&mut app);
    assert_eq!(app.ui.status, "quit");
}

/// Work that takes long shows the prompt. Cancel gives up the close while the save goes on.
#[test]
fn the_prompt_of_a_waiting_close_can_cancel_it() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.close", json!({})).unwrap();
    frame(&mut app);
    assert!(!prompt_open(&app), "not before the delay");
    age(&mut app);
    frame(&mut app);
    press(&mut app, PromptChoice::Cancel);
    assert!(!prompt_open(&app));
    release(&mut app, &gate);
    assert_eq!((uids(&app), written(&files)), (vec![saving], vec![A.to_string()]));
    assert!(!asks_to_save(&app));
}

/// Cancel in the prompt of a waiting Close Others keeps every tab open. Continue in Background hides the prompt, and the
/// other tabs close once the file is written.
#[test]
fn the_prompt_of_a_waiting_close_others_can_cancel_it_or_hide() {
    for choice in [PromptChoice::Cancel, PromptChoice::Proceed] {
        let gate = Gate::default();
        let (mut app, files) = app(gate.clone());
        start_save(&mut app, A);
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let kept = app.session.active().unwrap().uid;
        let open = uids(&app);
        assert_eq!(app.run("file.closeOthers", json!({})).unwrap(), json!({"pending": "saving"}));
        age(&mut app);
        frame(&mut app);
        press(&mut app, choice);
        frame(&mut app);
        assert!(!prompt_open(&app), "{choice:?}");
        assert_eq!(uids(&app), open, "{choice:?}");
        release(&mut app, &gate);
        frame(&mut app);
        let expected = if choice == PromptChoice::Cancel { open } else { vec![kept] };
        assert_eq!((uids(&app), written(&files)), (expected, vec![A.to_string()]), "{choice:?}");
    }
}

/// Cancel gives up a Close Others, in its question and in the prompt that waits for its Save answer. A Close to the Right
/// that waits to close other documents still closes them.
#[test]
fn canceling_close_others_keeps_a_waiting_close_to_the_right_of_other_documents() {
    for in_the_prompt in [false, true] {
        let (mut app, held, _, changed) = modified();
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let clean = app.session.active().unwrap().uid;
        start_save(&mut app, B);
        assert_eq!(app.run("file.closeToTheRight", json!({"index": 1})).unwrap(), json!({"pending": "saving"}));
        assert_eq!(app.run("file.closeOthers", json!({"index": 2})).unwrap(), json!({"pending": "saveChanges"}));
        if in_the_prompt {
            answer(&mut app, CloseAnswer::Save);
            age(&mut app);
            frame(&mut app);
            press(&mut app, PromptChoice::Cancel);
        } else {
            answer(&mut app, CloseAnswer::Cancel);
        }
        release(&mut app, &held);
        assert_eq!(uids(&app), [changed, clean], "canceled in the prompt: {in_the_prompt}");
        assert!(!asks_to_save(&app), "canceled in the prompt: {in_the_prompt}");
    }
}

/// Cancel in the prompt of a close keeps its document open, so it also gives up a Close Others that waits to close that
/// document: for a close that waits for a save, and for one whose own Save answer is written.
#[test]
fn cancel_in_the_prompt_of_a_close_gives_up_a_close_others_of_its_document() {
    for (asks, pending) in [(false, "saving"), (true, "saveChanges")] {
        let (mut app, held, _, saving) = modified();
        if !asks {
            app.run("file.save", json!({})).unwrap();
        }
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let kept = app.session.active().unwrap().uid;
        assert_eq!(app.run("file.close", json!({"index": 0})).unwrap(), json!({"pending": pending}));
        if asks {
            answer(&mut app, CloseAnswer::Save);
        }
        assert_eq!(app.run("file.closeOthers", json!({"index": 1})).unwrap(), json!({"pending": "saving"}), "asks: {asks}");
        age(&mut app);
        frame(&mut app);
        press(&mut app, PromptChoice::Cancel);
        release(&mut app, &held);
        assert_eq!(uids(&app), [saving, kept], "asks: {asks}");
    }
}

/// When the file of a Close Others' Save answer can't be written, the documents that are still open stay. A Close Others
/// that waits to close the same document is given up.
#[test]
fn a_save_answer_that_fails_stops_close_others_and_one_that_waits_for_the_document() {
    let (mut app, held, _, _) = modified();
    let gate = held.clone();
    app.services.write_shared = Some(Arc::new(move |_: &str, _: &[u8]| {
        gate.wait();
        Err("disk full".into())
    }));
    for _ in 0..2 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    let open = uids(&app);
    assert_eq!(app.run("file.closeOthers", json!({"index": 1})).unwrap(), json!({"pending": "saveChanges"}));
    answer(&mut app, CloseAnswer::Save);
    assert_eq!(app.run("file.closeOthers", json!({"index": 2})).unwrap(), json!({"pending": "saving"}));
    release(&mut app, &held);
    // What waits goes on once the message about the failure is closed.
    close_dialogs(&mut app);
    frame(&mut app);
    frame(&mut app);
    assert_eq!(uids(&app), open);
    assert!(app.session.documents()[0].is_dirty() && !asks_to_save(&app) && !app.close_waits.any());
}

/// A window that opens while the Save answer of a Close Others is written keeps its document open. The rest closes.
#[test]
fn a_window_opened_while_close_others_saves_keeps_its_document() {
    use crate::doc_windows::views::windows;
    let (mut app, held, _, saving) = modified();
    for _ in 0..2 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    let kept = uids(&app)[1];
    assert_eq!(app.run("file.closeOthers", json!({"index": 1})).unwrap(), json!({"pending": "saveChanges"}));
    answer(&mut app, CloseAnswer::Save);
    assert_eq!(app.session.active().unwrap().uid, saving);
    app.run("window.newWindow", json!({})).unwrap();
    release(&mut app, &held);
    assert_eq!((uids(&app), windows(&app)), (vec![saving, kept], vec![(0, 1), (1, 1)]));
    assert!(!asks_to_save(&app));
}

/// Continue in Background hides the prompt and the document still closes; closing it again shows the prompt again.
#[test]
fn continue_in_background_keeps_the_close_waiting() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    app.run("file.close", json!({})).unwrap();
    age(&mut app);
    frame(&mut app);
    press(&mut app, PromptChoice::Proceed);
    frame(&mut app);
    assert!(!prompt_open(&app));
    app.run("file.close", json!({})).unwrap();
    frame(&mut app);
    assert!(prompt_open(&app), "closing it again shows the prompt");
    release(&mut app, &gate);
    assert!(!prompt_open(&app), "the prompt goes once the file is written");
    frame(&mut app);
    assert!(uids(&app).is_empty());
}

/// Quit Without Waiting quits while a file never finishes, asking about the other modified documents only.
#[test]
fn quit_without_waiting_leaves_the_file_being_written() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    let store = recovery(&mut app);
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("app.quit", json!({})).unwrap();
    age(&mut app);
    frame(&mut app);
    at_once(&mut app, &gate, |app| press(app, PromptChoice::Alternate));
    assert!(asks_to_save(&app), "the other document has changes");
    assert_ne!(app.session.active().unwrap().uid, saving);
    at_once(&mut app, &gate, |app| answer(app, CloseAnswer::DontSave));
    assert_eq!(app.ui.status, "quit");
    assert!(matches!(app.close_decision(), CloseDecision::Close));
    assert!(written(&files).is_empty());
    assert_eq!(copies(&store), 1, "the document whose file may never be written has a recovery copy");
    gate.open();
}

/// Quit Without Waiting asks about a document edited since its save started, whose file won't hold the edits, and
/// about one that has no recovery copy.
#[test]
fn quit_without_waiting_asks_about_changes_that_may_be_lost() {
    for edited in [true, false] {
        let gate = Gate::default();
        let (mut app, _) = app(gate.clone());
        start_save(&mut app, A);
        if edited {
            recovery(&mut app);
            rect(&mut app);
        }
        app.run("app.quit", json!({})).unwrap();
        age(&mut app);
        frame(&mut app);
        at_once(&mut app, &gate, |app| press(app, PromptChoice::Alternate));
        assert!(asks_to_save(&app) && !app.quits(), "edited: {edited}");
        gate.open();
    }
}

/// After Quit Without Waiting the window closes whatever a file that is written meanwhile puts in the status bar.
#[test]
fn quit_without_waiting_stands_when_the_status_changes() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    recovery(&mut app);
    start_save(&mut app, A);
    app.run("app.quit", json!({})).unwrap();
    age(&mut app);
    frame(&mut app);
    assert!(!app.quits());
    press(&mut app, PromptChoice::Alternate);
    app.status("Saved another file");
    assert!(app.quits());
    gate.open();
}

/// The prompt goes once no file is being written, so the save queued behind the one it was about starts, with
/// another document in front too, and that document stays in front.
#[test]
fn the_prompt_does_not_hold_the_queued_save() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    start_save(&mut app, A);
    rect(&mut app);
    app.run("file.save", json!({"path": B})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let front = app.session.active().unwrap().uid;
    app.run("app.quit", json!({})).unwrap();
    age(&mut app);
    frame(&mut app);
    assert!(prompt_open(&app));
    release(&mut app, &gate);
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, B]);
    assert_eq!(app.session.active().unwrap().uid, front);
    frame(&mut app);
    frame(&mut app);
    assert_eq!(app.ui.status, "quit");
}

/// Quit asked for twice, the second time while the Save answer of the first is written: Cancel ends both.
#[test]
fn cancel_ends_a_quit_asked_for_twice() {
    let (mut app, held, saving) = answered_save("app.quit");
    let r = at_once(&mut app, &held, |app| app.run("app.quit", json!({})).unwrap());
    assert_eq!(r, json!({"pending": "saving"}));
    age(&mut app);
    frame(&mut app);
    press(&mut app, PromptChoice::Cancel);
    release(&mut app, &held);
    assert_eq!(uids(&app), [saving]);
    assert!(!app.quits());
}

/// A Save asked for after a revert is made, also when the same Save waited since before it.
#[test]
fn a_save_after_a_revert_is_not_taken_for_the_one_before_it() {
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({})).unwrap();
    for queued in 1..3 {
        rect(&mut app);
        app.run("file.save", json!({})).unwrap();
        assert_eq!(app.background.queued_labels().count(), queued);
        app.session.doc_mut().unwrap().reverts = 1;
    }
    release(&mut app, &held);
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, A, A], "the save before the revert is not made: {}", app.ui.status);
}

/// A save that waited does not write a document that was reverted since to the file it was asked for.
#[test]
fn a_queued_save_does_not_write_a_reverted_document() {
    for command in ["file.save", "file.saveAs"] {
        let gate = Gate::default();
        let (mut app, files) = app(gate.clone());
        start_save(&mut app, A);
        rect(&mut app);
        assert_eq!(app.run(command, json!({"path": B})).unwrap()["queued"], true, "{command}");
        app.session.doc_mut().unwrap().reverts += 1;
        release(&mut app, &gate);
        assert_eq!(written(&files), [A], "{command}");
        assert_eq!(app.ui.status, crate::io::save::REVERTED, "{command}");
        // The next save starts.
        app.run(command, json!({"path": B})).unwrap();
        background::wait_until(&mut app, |_| false);
        assert_eq!(written(&files), [A, B], "{command}: {}", app.ui.status);
    }
}

/// Save goes to the file a Save As that is still being written gives the document, also for a control client, whose
/// request waits for that file, and for the save of a package or a close.
#[test]
fn a_save_during_a_save_as_goes_to_the_new_file() {
    for asked in ["person", "client", "package"] {
        let (mut app, held, files, _) = modified();
        app.run("file.saveAs", json!({"path": B})).unwrap();
        rect(&mut app);
        if asked == "client" {
            let waited = held.open_on_wait();
            app.ui.answering_control = true;
            app.run("file.save", json!({})).unwrap();
            app.ui.answering_control = false;
            assert!(waited.get(), "the request waited for the file");
        } else {
            let r = at_once(&mut app, &held, |app| {
                if asked == "person" {
                    app.run("file.save", json!({})).unwrap()
                } else {
                    crate::io::save(app, vectorcraft_engine::cmd::fileio::SaveMode::Save, &json!({}), false).unwrap()
                }
            });
            assert_eq!(r, json!({"background": true, "queued": true}), "{asked}");
            assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving a.vectorcraft"], "{asked}");
            held.open();
        }
        background::wait_all(&mut app);
        assert_eq!(written(&files), [A, B, B], "{asked}");
        let st = app.session.active().unwrap();
        assert!(!st.is_dirty() && st.path.as_deref() == Some(B), "{asked}: {}", app.ui.status);
        let nodes = nodes(&files);
        assert_eq!(nodes[2], nodes[1] + 1, "{asked}: the last file holds the later rectangle");
    }
}

/// A person's Save is made as well as the same Save a control client asked for, which keeps the client's file access.
#[test]
fn a_persons_save_is_not_taken_for_a_control_clients() {
    let (mut app, held, ..) = modified();
    app.run("file.save", json!({"path": B})).unwrap();
    let save = |app: &mut VectorcraftApp| {
        let (waits, kind) = (background::Waits::Document, background::Kind::Save);
        background::queue_once(app, waits, kind, "Saving".into(), "file.save".into(), |_| Ok(Value::Null)).unwrap();
        app.background.queued_labels().count()
    };
    assert_eq!(crate::file_asks::as_automated(&mut app, true, save), 1);
    assert_eq!(save(&mut app), 2);
    assert_eq!(save(&mut app), 2, "the person's second Save is the first one");
    held.open();
}

/// A copy replaces the file that an export asked for before it writes, whichever waits in the queue.
#[test]
fn a_copy_follows_the_export_queued_before_it() {
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({})).unwrap();
    let write = |app: &mut VectorcraftApp| {
        app.services.write_shared.as_ref().unwrap()("/docs/c.vectorcraft", b"export").unwrap();
        Ok(Value::Null)
    };
    background::queue(&mut app, background::Waits::All, background::Kind::Export, "Exporting".into(), write).unwrap();
    let r = app.run("file.saveCopy", json!({"path": "/docs/c.vectorcraft"})).unwrap();
    assert_eq!((&r["queued"], &r["path"]), (&json!(true), &json!("/docs/c.vectorcraft")));
    held.open();
    background::wait_all(&mut app);
    let files = files.lock().unwrap();
    let copies: Vec<bool> = files.iter().filter(|(path, _)| path == "/docs/c.vectorcraft").map(|(_, bytes)| bytes == b"export").collect();
    assert_eq!(copies, [true, false], "the export, then the copy");
}

/// Work that queued work puts back in the queue keeps its turn before the work asked for later.
#[test]
fn work_queued_again_keeps_its_turn() {
    let gate = Gate::default();
    let mut app = app(gate.clone()).0;
    start_save(&mut app, A);
    let order = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let note = |name: &'static str| {
        let order = order.clone();
        move |_: &mut VectorcraftApp| {
            order.borrow_mut().push(name);
            Ok(Value::Null)
        }
    };
    let (waits, kind) = (background::Waits::Document, background::Kind::Export);
    let first = note("first");
    let again = move |app: &mut VectorcraftApp| background::queue(app, waits, kind, "Again".into(), first);
    background::queue(&mut app, waits, kind, "First".into(), again).unwrap();
    background::queue(&mut app, waits, kind, "Second".into(), note("second")).unwrap();
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(*order.borrow(), ["first", "second"]);
}

/// The write of a document's save goes before the document's saves that waited for it. A copy asked for earlier, which
/// holds an older version, and the work of another document keep their turn.
#[test]
fn the_write_of_a_save_goes_before_the_saves_that_waited_for_it() {
    let gate = Gate::default();
    let mut app = app(gate.clone()).0;
    start_save(&mut app, A);
    let (waits, kind) = (background::Waits::Document, background::Kind::Save);
    let save = |app: &mut VectorcraftApp, label: &str| {
        background::queue_once(app, waits, kind, label.into(), label.into(), |_| Ok(Value::Null)).unwrap();
    };
    save(&mut app, "Next save");
    save(&mut app, "Last save");
    background::queue(&mut app, waits, kind, "Copy".into(), |_| Ok(Value::Null)).unwrap();
    app.background.queued_copy();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    save(&mut app, "Other document");
    app.session.set_active(0);
    background::queue(&mut app, waits, kind, "Write".into(), |_| Ok(Value::Null)).unwrap();
    app.background.queued_flow();
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Copy", "Other document", "Write", "Next save", "Last save"]);
    gate.open();
}

/// Quit chosen while a close waits for its save offers Quit Without Waiting.
#[test]
fn a_quit_during_a_waiting_close_shows_its_own_choices() {
    let (mut app, held, _) = answered_save("file.close");
    let _store = recovery(&mut app);
    app.run("app.quit", json!({})).unwrap();
    age(&mut app);
    frame(&mut app);
    press(&mut app, PromptChoice::Alternate);
    assert!(app.quits(), "the app quits while the file is still held");
    release(&mut app, &held);
}

/// Queued work that a dialog holds keeps its turn: a control client's save or export comes after it.
#[test]
fn a_control_client_does_not_overtake_held_work() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    rect(&mut app);
    app.run("file.save", json!({"path": B})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("ui.fileInfoDialog", json!({})).unwrap();
    gate.open();
    let queues = |app: &mut VectorcraftApp| crate::file_asks::as_automated(app, true, |app| background::queues(app, background::Waits::All));
    assert!(queues(&mut app));
    assert_eq!(app.background.queued_labels().count(), 1);
    // A request that has to write its file before it replies is refused instead of queued.
    let export =
        |app: &mut VectorcraftApp| background::queue(app, background::Waits::All, background::Kind::Export, "Exporting".into(), |_| Ok(Value::Null));
    assert!(background::in_foreground(&mut app, export).is_err());
    assert_eq!(app.background.queued_labels().count(), 1);
    close_dialogs(&mut app);
    frame(&mut app);
    assert!(!queues(&mut app));
}

/// A document whose queued save a dialog holds back still gets a recovery copy of its later edits.
#[test]
fn a_held_save_does_not_hold_the_recovery_copy() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let store = recovery(&mut app);
    crate::recovery::set_checked(&mut app, true);
    start_save(&mut app, A);
    rect(&mut app);
    app.run("file.save", json!({"path": B})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("ui.fileInfoDialog", json!({})).unwrap();
    gate.open();
    background::wait_until(&mut app, |_| false);
    crate::recovery::tick(&mut app, 0.0);
    crate::recovery::tick(&mut app, 1e6);
    background::wait_until(&mut app, |_| false);
    assert_eq!(app.background.queued_labels().count(), 1, "the dialog holds the save");
    assert_eq!(copies(&store), 1, "{}", app.ui.status);
}

/// A control client's save writes its own document, also when the queued work of another document, which it waits
/// for, asks something and stays in front.
#[test]
fn a_control_clients_save_keeps_its_document_in_front() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    let asks = |_: &mut VectorcraftApp| Ok(json!({"pending": "fileDialog"}));
    background::queue(&mut app, background::Waits::Document, background::Kind::Save, "Saving".into(), asks).unwrap();
    let own = start_save(&mut app, B);
    gate.open();
    assert!(!crate::file_asks::as_automated(&mut app, true, |app| background::queues(app, background::Waits::Document)));
    assert!(app.background.idle());
    assert_eq!(app.session.active().unwrap().uid, own);
}

/// A queued Save a Copy waits while the save before it still compares its file.
#[test]
fn a_queued_save_waits_for_the_comparison_of_the_one_before_it() {
    let (mut app, held, ..) = modified();
    app.run("file.save", json!({})).unwrap();
    rect(&mut app);
    app.run("file.save", json!({})).unwrap();
    app.run("file.saveCopy", json!({})).unwrap();
    assert_eq!(app.background.queued_labels().count(), 2);
    app.saves.hold_answers = true;
    held.open();
    background::wait_until(&mut app, |_| false);
    background::poll(&mut app);
    assert_eq!(app.background.queued_labels().count(), 1, "{}", app.ui.status);
}

/// A panic while queued work starts leaves the recording and the document in front as they were.
#[test]
fn queued_work_that_panics_keeps_the_recording() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    let start = |_: &mut VectorcraftApp| panic!("the queued work failed");
    background::queue(&mut app, background::Waits::All, background::Kind::Export, "Exporting".into(), start).unwrap();
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let front = app.session.active().unwrap().uid;
    app.ui.recording = Some((0, "Take".into(), app.session.journal.len()));
    gate.open();
    background::wait_until(&mut app, |_| false);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| background::poll(&mut app)));
    assert!(r.is_err() && app.ui.recording.is_some() && !app.background.unrecorded);
    assert_eq!(app.session.active().unwrap().uid, front, "the document in front stays in front");
}

/// View PDF after Saving opens the file once it is written, also when its save waited for an earlier one.
#[test]
fn a_pdf_opens_in_the_viewer_once_it_is_written() {
    for queued in [false, true] {
        let gate = Gate::default();
        let (mut app, files) = app(gate.clone());
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        app.services.open_file = Some(Box::new(move |path| {
            seen.borrow_mut().push(path.to_owned());
            Ok(())
        }));
        if queued {
            start_save(&mut app, A);
        } else {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        }
        rect(&mut app);
        let params = json!({"path": "/docs/view.pdf", "viewAfterSaving": true});
        let r = crate::io::save_pdf(&mut app, vectorcraft_engine::cmd::fileio::SaveMode::Save, params).unwrap();
        assert_eq!((r["background"] == true, r["queued"] == true), (true, queued), "{r}");
        assert!(opened.borrow().is_empty() && app.pending_url.is_none(), "the file is not written yet");
        gate.open();
        background::wait_all(&mut app);
        assert_eq!(written(&files).last().map(String::as_str), Some("/docs/view.pdf"));
        assert_eq!(*opened.borrow(), [std::path::absolute("/docs/view.pdf").unwrap().to_string_lossy().into_owned()], "queued: {queued}");
        assert!(app.pending_url.is_none(), "no browser URL");
    }
}

/// A save asked for while the document's last one is written follows it and holds the later edits.
#[test]
fn a_second_save_follows_the_first() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    start_save(&mut app, A);
    rect(&mut app);
    let r = at_once(&mut app, &gate, |app| app.run("file.save", json!({"path": B})).unwrap());
    assert_eq!(r, json!({"background": true, "queued": true}));
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving b.vectorcraft"]);
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, B]);
    let nodes = nodes(&files);
    assert_eq!(nodes[1], nodes[0] + 1, "the second file holds the later rectangle");
    let st = app.session.active().unwrap();
    assert!(!st.is_dirty() && st.path.as_deref() == Some(B));
}

/// A save asked for after Cancel Save, while the canceled one is still held by its file, waits in the queue: the window
/// draws on, the document stays with its changes, and the queued save is listed.
#[test]
fn a_save_after_a_canceled_one_that_does_not_end_waits_in_the_queue() {
    let (mut app, held, files, uid) = modified();
    let (entered, writing) = std::sync::mpsc::sync_channel(1);
    let write = app.services.write_shared.take().unwrap();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        let _ = entered.try_send(());
        write(p, b)
    }));
    app.run("file.saveCopy", json!({"path": "/docs/c.vectorcraft"})).unwrap();
    // A save canceled before it writes its file ends at once.
    writing.recv().unwrap();
    assert_eq!(app.run("file.cancelSave", json!({})).unwrap()["cancelled"], 1);
    let r = at_once(&mut app, &held, |app| {
        let r = app.run("file.saveAs", json!({"path": B})).unwrap();
        frame(app);
        frame(app);
        r
    });
    assert_eq!(r, json!({"background": true, "queued": true}));
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving b.vectorcraft"]);
    assert_eq!(uids(&app), [uid]);
    assert!(app.session.active().unwrap().is_dirty());
    held.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files).last().map(String::as_str), Some(B));
    assert!(!app.session.active().unwrap().is_dirty(), "{}", app.ui.status);
}

/// Save pressed again and again while the document's file is written saves it once more, with the last edit.
#[test]
fn save_pressed_twice_during_a_save_runs_once_more() {
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({})).unwrap();
    for _ in 0..2 {
        rect(&mut app);
        let r = at_once(&mut app, &held, |app| app.run("file.save", json!({})).unwrap());
        assert_eq!(r, json!({"background": true, "queued": true}));
    }
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving a.vectorcraft"]);
    release(&mut app, &held);
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, A, A]);
    let nodes = nodes(&files);
    assert_eq!(nodes[2], nodes[1] + 2);
    assert!(!app.session.active().unwrap().is_dirty(), "{}", app.ui.status);
}

/// A person's Close All counts for a document that a saved step closes too, whichever came first: the document can be
/// reopened. Once the person cancels it, the document closes for the step alone.
#[test]
fn a_persons_close_all_counts_beside_a_saved_steps_close() {
    for (person_first, cancel) in [(false, false), (true, false), (false, true), (true, true)] {
        let gate = Gate::default();
        let (mut app, _) = app(gate.clone());
        let saving = start_save(&mut app, A);
        let mut waits = |by_person: bool| {
            let r = if by_person { app.run("file.closeAll", json!({})) } else { app.replay("file.close", json!({"index": 0})) };
            assert_eq!(r.unwrap(), json!({"pending": "saving"}));
        };
        waits(person_first);
        waits(!person_first);
        if cancel {
            // The prompt is about the Close All first.
            age(&mut app);
            frame(&mut app);
            press(&mut app, PromptChoice::Cancel);
        }
        release(&mut app, &gate);
        assert!(uids(&app).is_empty());
        let listed: Vec<_> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
        let kept = if cancel { vec![] } else { vec![saving] };
        assert_eq!(listed, kept, "person first: {person_first}, canceled: {cancel}");
    }
}

/// A Close Others that waits for a saved step becomes the person's once they ask for the same one: the document it closes
/// is listed for reopening.
#[test]
fn a_persons_close_others_takes_over_the_same_one_of_a_saved_step() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let kept = app.session.active().unwrap().uid;
    let params = json!({"index": 1});
    assert_eq!(app.replay("file.closeOthers", params.clone()).unwrap(), json!({"pending": "saving"}));
    assert_eq!(app.run("file.closeOthers", params).unwrap(), json!({"pending": "saving"}));
    assert_eq!(uids(&app), [saving, kept]);
    release(&mut app, &gate);
    assert_eq!(uids(&app), [kept]);
    assert_eq!(listed(&app), [saving]);
}

/// A document that nothing holds closes at once for a saved step, and it is listed when a person's Close All that waits
/// for another one would close it too. Once the person cancels the Close All, the step's close is the step's.
#[test]
fn a_saved_steps_close_at_once_counts_as_a_waiting_close_alls() {
    for cancel in [false, true] {
        let gate = Gate::default();
        let (mut app, _) = app(gate.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let free = app.session.active().unwrap().uid;
        let saving = start_save(&mut app, A);
        assert_eq!(app.run("file.closeAll", json!({})).unwrap(), json!({"pending": "saving"}));
        if cancel {
            age(&mut app);
            frame(&mut app);
            press(&mut app, PromptChoice::Cancel);
        }
        let closed = app.replay("file.close", json!({"index": 0})).unwrap();
        assert!(closed.get("pending").is_none(), "{closed}");
        assert_eq!(uids(&app), [saving]);
        release(&mut app, &gate);
        let listed: Vec<_> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
        assert_eq!(listed, if cancel { vec![] } else { vec![saving, free] }, "canceled: {cancel}");
    }
}

/// Of the documents that a control request's close closes, those that a person's waiting close closes too are listed for
/// reopening, and the others are not. The reply counts them all.
#[test]
fn a_requests_close_lists_what_a_persons_waiting_close_closes_too() {
    let [all, others, right, one] = ["file.closeAll", "file.closeOthers", "file.closeToTheRight", "file.close"];
    let at = |index: usize| json!({"index": index});
    // The person's close, the request's, its reply, and which of the three documents are listed then. The first is being
    // saved.
    let rows: [(_, _, _, &[usize]); _] = [
        ((others, at(2)), (all, json!({})), json!({"closed": 3}), &[1, 0]),
        ((others, at(2)), (right, at(0)), json!({"closed": 2}), &[1]),
        ((one, at(0)), (all, json!({})), json!({"closed": 3}), &[0]),
        ((one, at(0)), (others, at(1)), json!({"closed": 2}), &[0]),
        ((one, at(0)), (one, at(0)), Value::Null, &[0]),
    ];
    for (person, request, reply, expected) in rows {
        let case = format!("{person:?}, then {request:?}");
        let gate = Gate::default();
        let (mut app, _) = app(gate.clone());
        start_save(&mut app, A);
        for _ in 0..2 {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        }
        let open = uids(&app);
        assert_eq!(app.run(person.0, person.1).unwrap(), json!({"pending": "saving"}), "{case}");
        gate.open();
        assert_eq!(crate::file_asks::as_automated(&mut app, true, |app| app.run(request.0, request.1)).unwrap(), reply, "{case}");
        let closed = reply["closed"].as_u64().unwrap_or(1) as usize;
        assert_eq!(uids(&app).len(), open.len() - closed, "{case}");
        let expected: Vec<u64> = expected.iter().map(|i| open[*i]).collect();
        assert_eq!(listed(&app), expected, "{case}");
    }
}

/// A control request's Close All waits for the files and closes everything before a person's Close All goes on. The
/// documents are listed as the person's.
#[test]
fn a_requests_close_all_counts_as_a_waiting_close_alls() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let free = app.session.active().unwrap().uid;
    let saving = start_save(&mut app, A);
    assert_eq!(app.run("file.closeAll", json!({})).unwrap(), json!({"pending": "saving"}));
    gate.open();
    crate::file_asks::as_automated(&mut app, true, |app| app.run("file.closeAll", json!({}))).unwrap();
    assert!(uids(&app).is_empty());
    let listed: Vec<_> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
    assert_eq!(listed, [saving, free]);
}

/// The same when the Close All then waits for that document's own file.
#[test]
fn a_persons_close_counts_when_a_saved_steps_close_all_waits_again() {
    let (mut app, held, files, saving) = modified();
    let second = Gate::default();
    let (first, other_gate) = (held.clone(), second.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        let gate = if p == B { &other_gate } else { &first };
        gate.wait();
        files.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let other = app.session.active().unwrap().uid;
    app.replay("file.closeAll", json!({})).unwrap();
    answer(&mut app, CloseAnswer::Save);
    app.session.set_active(1);
    rect(&mut app);
    app.run("file.save", json!({"path": B})).unwrap();
    assert_eq!(app.run("file.close", json!({"index": 1})).unwrap(), json!({"pending": "saving"}));
    held.open();
    background::wait_until(&mut app, |app| !app.background.writes_for(saving));
    frame(&mut app);
    assert_eq!(uids(&app), [other], "{}", app.ui.status);
    release(&mut app, &second);
    release(&mut app, &second);
    assert!(uids(&app).is_empty(), "{}", app.ui.status);
    assert_eq!(listed(&app), [other]);
}

/// A person asks for the Close Others that a saved step waits with, and then opens another window of a document it closes.
/// That document stays open, also when the close waits for a second file.
#[test]
fn a_new_view_keeps_its_document_when_close_others_waits_again() {
    let (mut app, held, files, saving) = modified();
    let second = Gate::default();
    let (first, other_gate) = (held.clone(), second.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        let gate = if p == B { &other_gate } else { &first };
        gate.wait();
        files.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    for _ in 0..3 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    let open = uids(&app);
    let target = json!({"index": 3});
    assert_eq!(app.replay("file.closeOthers", target.clone()).unwrap(), json!({"pending": "saveChanges"}));
    answer(&mut app, CloseAnswer::Save);
    app.run("document.activate", json!({"index": 2})).unwrap();
    rect(&mut app);
    assert_eq!(app.run("file.save", json!({"path": B})).unwrap()["background"], true);
    assert_eq!(app.run("file.closeOthers", target).unwrap(), json!({"pending": "saving"}));
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();

    held.open();
    background::wait_until(&mut app, |app| !app.background.writes_for(saving));
    frame(&mut app);
    release(&mut app, &second);
    release(&mut app, &second);
    assert_eq!(uids(&app), [open[1], open[3]], "{}", app.ui.status);
}
