//! A close, a Quit, a second save and an export asked for while a file is still being written: the
//! interface goes on drawing frames, and what was asked for follows once the file is written.

use std::sync::Arc;

use craft::quit::CloseAnswer;
use craft::ui::dialog::{HostedUnsavedChangesDialog, PromptChoice};
use craft::ui::shell::embed::CloseDecision;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
use vectorcraft_engine::font_install::Cancel;

use super::background::{Files, Gate, app, controlled, failing, request, written};
use crate::unsaved::WaitPrompt;
use crate::{VectorcraftApp, background, export_progress};

const A: &str = "/docs/a.vectorcraft";
const B: &str = "/docs/b.vectorcraft";

/// Adds a modified document and starts its save to `path`, which the gate holds → its uid.
fn start_save(app: &mut VectorcraftApp, path: &str) -> u64 {
    app.now_override = Some(0.0);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(app);
    assert_eq!(app.run("file.save", json!({"path": path})).unwrap()["background"], true);
    app.session.active().unwrap().uid
}

fn rect(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
}

fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

/// Runs `f`, which must not wait for the file the gate holds.
fn at_once<R>(app: &mut VectorcraftApp, gate: &Gate, f: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
    let waited = gate.open_on_wait();
    let r = f(app);
    background::ON_WAIT.set(None);
    assert!(!waited.get(), "the interface waited for the file");
    r
}

/// Lets the files be written and applies the results, then draws the frames in which what waited goes on.
fn release(app: &mut VectorcraftApp, gate: &Gate) {
    gate.open();
    background::wait_until(app, |_| false);
    frame(app);
    frame(app);
}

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

fn asks_to_save(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.is_open::<HostedUnsavedChangesDialog>())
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

/// Answers the question about unsaved changes and draws the frame that reads the answer.
fn answer(app: &mut VectorcraftApp, answer: CloseAnswer) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question is open").set_answer(answer);
        h.confirm::<HostedUnsavedChangesDialog>(&ctx);
    });
    frame(app);
}

fn close_dialogs(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        for d in h.open_dialogs() {
            h.cancel_by_id(&ctx, d.id);
        }
    });
    frame(app);
}

/// Keeps recovery copies in memory.
fn recovery(app: &mut VectorcraftApp) -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    app.session.recovery.set_store(store.clone());
    store
}

fn copies(store: &MemoryStore) -> usize {
    store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count()
}

/// A modified document whose file [`A`] was written, and a gate that holds the files written next → the app, the
/// gate, the files and the document's uid.
fn modified() -> (VectorcraftApp, Gate, Files, u64) {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    let uid = start_save(&mut app, A);
    release(&mut app, &gate);
    let held = Gate::default();
    let (g, recorded) = (held.clone(), files.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    rect(&mut app);
    (app, held, files, uid)
}

/// The number of objects in each file, in the order they were written.
fn nodes(files: &Files) -> Vec<usize> {
    files.lock().unwrap().iter().map(|(_, bytes)| vectorcraft_format::load(bytes).unwrap().node_count()).collect()
}

/// A [`modified`] document, `command` asked for and answered with Save → the app, the gate that holds the file and the
/// document's uid.
fn answered_save(command: &str) -> (VectorcraftApp, Gate, u64) {
    let (mut app, held, _, saving) = modified();
    app.run(command, json!({})).unwrap();
    answer(&mut app, CloseAnswer::Save);
    assert!(app.background.busy_with(saving), "the file is being written: {}", app.ui.status);
    (app, held, saving)
}

fn uids(app: &VectorcraftApp) -> Vec<u64> {
    app.session.documents().iter().map(|d| d.uid).collect()
}

#[test]
fn a_document_being_saved_closes_once_its_file_is_written() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    let saving = start_save(&mut app, A);
    let r = at_once(&mut app, &gate, |app| {
        let r = app.run("file.close", json!({})).unwrap();
        frame(app);
        frame(app);
        r
    });
    assert_eq!(r, json!({"pending": "saving"}));
    assert_eq!(uids(&app), [saving], "the document stays while its file is written");
    assert!(written(&files).is_empty());
    release(&mut app, &gate);
    assert!(uids(&app).is_empty(), "it closed once its file was written");
    assert_eq!(written(&files), [A]);
}

#[test]
fn another_document_closes_at_once_while_a_file_is_written() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let r = at_once(&mut app, &gate, |app| app.run("file.close", json!({})).unwrap());
    assert!(r.get("pending").is_none(), "{r}");
    assert_eq!(uids(&app), [saving]);
    gate.open();
}

/// An edit made while the file is written is not in it, so the close that waited asks to save it.
#[test]
fn a_close_that_waited_asks_about_a_later_edit() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.close", json!({})).unwrap();
    rect(&mut app);
    release(&mut app, &gate);
    assert_eq!(uids(&app), [saving]);
    assert!(asks_to_save(&app));
}

/// A save that fails or is canceled leaves the document open with its changes, and the close asks about them.
#[test]
fn a_close_after_a_save_that_wrote_nothing_keeps_the_document_and_asks() {
    for cancel in [false, true] {
        let gate = Gate::default();
        let mut app = if cancel { app(gate.clone()).0 } else { failing(gate.clone(), "disk full") };
        if cancel {
            // Another document's save holds the worker, so Cancel comes before this one starts.
            start_save(&mut app, B);
        }
        let saving = start_save(&mut app, A);
        app.run("file.close", json!({})).unwrap();
        if cancel {
            app.run("file.cancelSave", json!({})).unwrap();
        }
        release(&mut app, &gate);
        // The message about the failure comes first.
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| {
            for d in h.open_dialogs() {
                if !h.is_open::<HostedUnsavedChangesDialog>() {
                    h.cancel_by_id(&ctx, d.id);
                }
            }
        });
        frame(&mut app);
        frame(&mut app);
        let st = app.session.documents().iter().find(|d| d.uid == saving).expect("the document stays open");
        assert!(st.is_dirty(), "canceled: {cancel}");
        assert!(asks_to_save(&app), "canceled: {cancel}");
    }
}

/// Close All and Quit wait too, and do not ask about the document whose file is being written.
#[test]
fn close_all_and_quit_go_on_once_the_files_are_written() {
    for command in ["file.closeAll", "app.quit"] {
        let gate = Gate::default();
        let (mut app, files) = app(gate.clone());
        start_save(&mut app, A);
        let r = at_once(&mut app, &gate, |app| {
            let r = app.run(command, json!({})).unwrap();
            frame(app);
            r
        });
        assert_eq!(r, json!({"pending": "saving"}), "{command}");
        assert_eq!(uids(&app).len(), 1, "{command}");
        assert!(!asks_to_save(&app) && app.ui.status != "quit", "{command}");
        release(&mut app, &gate);
        assert_eq!(written(&files), [A], "{command}");
        if command == "app.quit" {
            assert_eq!(app.ui.status, "quit");
        } else {
            assert!(uids(&app).is_empty());
        }
    }
}

/// The window's close button holds the window while a file is written, then the app quits.
#[test]
fn the_window_closes_once_the_files_are_written() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    let decision = at_once(&mut app, &gate, |app| app.close_decision());
    assert!(matches!(decision, CloseDecision::Hold));
    release(&mut app, &gate);
    assert_eq!(app.ui.status, "quit");
    assert!(matches!(app.close_decision(), CloseDecision::Close));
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

/// A window that lost its graphics device can't ask: its close follows the files, and a second request closes at once.
#[test]
fn a_window_without_graphics_closes_after_the_files_or_when_asked_again() {
    for again in [false, true] {
        let gate = Gate::default();
        let (mut app, _) = app(gate.clone());
        start_save(&mut app, A);
        at_once(&mut app, &gate, |app| app.close_without_questions());
        assert!(matches!(app.close_decision(), CloseDecision::Hold));
        if again {
            app.close_without_questions();
        } else {
            release(&mut app, &gate);
        }
        assert!(matches!(app.close_decision(), CloseDecision::Close), "asked again: {again}");
        gate.open();
    }
}

/// Such a close keeps a recovery copy of what was edited while it waited.
#[test]
fn a_window_without_graphics_keeps_copies_of_later_edits() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let store = recovery(&mut app);
    start_save(&mut app, A);
    assert!(app.graphics_lost("test"));
    app.close_without_questions();
    rect(&mut app);
    release(&mut app, &gate);
    assert!(matches!(app.close_decision(), CloseDecision::Close));
    let st = app.session.active().unwrap();
    let copy = st.recovery.as_ref().expect("the later edit has a copy");
    assert!(st.is_dirty() && st.same_content(&copy.doc));
    assert_eq!(copies(&store), 1);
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

/// A control client's close answers after the file is written, as it did.
#[test]
fn a_control_clients_quit_replies_once_the_file_is_written() {
    let gate = Gate::default();
    let (mut app, tx, files) = controlled(gate.clone(), None);
    app.run("file.save", json!({"path": A})).unwrap();
    let waited = gate.open_on_wait();
    let r = request(&mut app, &tx, "app.quit", json!({}));
    assert!(waited.get(), "the request waited for the file");
    assert_eq!(r["result"], Value::Null, "{r}");
    assert_eq!((app.ui.status.as_str(), written(&files)), ("quit", vec![A.to_string()]));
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

/// A document edited while the file of its Save answer is written is asked about again.
#[test]
fn a_save_answer_asks_again_about_a_later_edit() {
    for command in ["file.close", "app.quit"] {
        let (mut app, held, saving) = answered_save(command);
        rect(&mut app);
        release(&mut app, &held);
        assert_eq!(uids(&app), [saving], "{command}");
        assert!(asks_to_save(&app) && !app.quits(), "{command}: {}", app.ui.status);
        answer(&mut app, CloseAnswer::DontSave);
        frame(&mut app);
        assert!(uids(&app).is_empty(), "{command}");
        assert_eq!(app.quits(), command == "app.quit");
    }
}

/// A control client's close or Quit that finds that question replies that it is open, and follows its answer.
#[test]
fn a_control_close_leaves_the_question_about_a_later_edit_open() {
    for command in ["file.close", "app.quit"] {
        let (mut app, held, _) = answered_save("file.close");
        rect(&mut app);
        held.open();
        app.ui.answering_control = true;
        let r = app.run(command, json!({})).unwrap();
        app.ui.answering_control = false;
        assert_eq!(r, json!({"pending": crate::unsaved::KIND}), "{command}");
        frame(&mut app);
        assert!(asks_to_save(&app), "{command}");
        answer(&mut app, CloseAnswer::DontSave);
        frame(&mut app);
        frame(&mut app);
        assert!(uids(&app).is_empty(), "{command}: {}", app.ui.status);
        assert_eq!(app.quits(), command == "app.quit");
    }
}

/// Cancel in that question also ends the Quit that follows it.
#[test]
fn canceling_the_question_ends_the_quit_that_follows_it() {
    let (mut app, held, saving) = answered_save("file.close");
    rect(&mut app);
    held.open();
    app.ui.answering_control = true;
    app.run("app.quit", json!({})).unwrap();
    app.ui.answering_control = false;
    frame(&mut app);
    answer(&mut app, CloseAnswer::Cancel);
    frame(&mut app);
    frame(&mut app);
    assert!(!asks_to_save(&app) && !app.quits(), "{}", app.ui.status);
    assert_eq!(uids(&app), [saving]);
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

/// An edit that a Shape Builder merge still being computed makes counts as made after the Save answer.
#[test]
fn a_save_answer_asks_again_about_a_merge_still_computed() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut app, held, _, saving) = modified();
    // Enough segments for the merge to run on another thread.
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": 10 * k, "y": 100, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.select_tool("shapeBuilder");
    app.run("file.close", json!({})).unwrap();
    answer(&mut app, CloseAnswer::Save);
    assert!(app.background.busy_with(saving), "the file is being written: {}", app.ui.status);
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 110.0), view).unwrap();
    app.session.tool_poll(view, true).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 15.0, 110.0), view).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 15.0, 110.0), view).unwrap();
    assert!(app.session.tool_editing(), "the click starts a merge on another thread");
    held.open();
    background::wait_until(&mut app, |_| false);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::unsaved::pump(&mut app, &ctx);
    assert_eq!(uids(&app), [saving]);
    assert!(asks_to_save(&app), "{}", app.ui.status);
}

/// A document does not close under a dialog opened while the file of its Save answer is written.
#[test]
fn a_save_answer_waits_for_an_open_dialog() {
    let (mut app, held, saving) = answered_save("file.close");
    app.run("ui.fileInfoDialog", json!({})).unwrap();
    release(&mut app, &held);
    assert_eq!(uids(&app), [saving]);
    close_dialogs(&mut app);
    frame(&mut app);
    frame(&mut app);
    assert!(uids(&app).is_empty());
}

/// Closing a document waits for its export, which reads it again when a file is there already.
#[test]
fn a_close_waits_for_the_documents_export() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let exported = app.session.active().unwrap().uid;
    assert_eq!(crate::io::export(&mut app, Some("svg"), Some("/out/a.svg".into()), &json!({})).unwrap()["background"], true);
    let r = at_once(&mut app, &gate, |app| app.run("file.close", json!({})).unwrap());
    assert_eq!((r, uids(&app)), (json!({"pending": "saving"}), vec![exported]));
    release(&mut app, &gate);
    assert!(uids(&app).is_empty());
    assert_eq!(written(&files), ["/out/a.svg"]);
}

/// A copy saved while a job of its document runs holds the artwork as it was when it was asked for.
#[test]
fn a_copy_holds_the_document_as_it_was() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let (uid, nodes) = (app.session.active().unwrap().uid, app.session.active().unwrap().doc.node_count());
    let g = gate.clone();
    let work = move |_: background::Writer| {
        g.wait();
        Ok(Value::Null)
    };
    background::run(&mut app, true, "Working".into(), Some(uid), work, |_, r| r).unwrap();
    let r = at_once(&mut app, &gate, |app| app.run("file.saveCopy", json!({"path": B})).unwrap());
    assert!(r["background"] == true && r.get("queued").is_none(), "{r}");
    rect(&mut app);
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [B]);
    assert_eq!(vectorcraft_format::load(&files.lock().unwrap()[0].1).unwrap().node_count(), nodes);
}

/// So does a copy asked for while an earlier save of the document waits in the queue.
#[test]
fn a_copy_behind_a_queued_save_holds_the_document_as_it_was() {
    const C: &str = "/docs/c.vectorcraft";
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({})).unwrap();
    app.run("file.save", json!({"path": B})).unwrap();
    let asked = app.session.active().unwrap().doc.node_count();
    app.run("file.saveCopy", json!({"path": C})).unwrap();
    rect(&mut app);
    held.open();
    background::wait_all(&mut app);
    let at = written(&files).iter().position(|path| path == C).expect("the copy was written");
    assert_eq!(nodes(&files)[at], asked);
}

/// So does a copy asked for with Background Save turned off while an earlier save is still written.
#[test]
fn a_copy_written_at_once_holds_the_document_as_it_was_when_it_waited() {
    const C: &str = "/docs/c.vectorcraft";
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({})).unwrap();
    app.session.prefs.background_save = false;
    let recorded = files.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let asked = app.session.active().unwrap().doc.node_count();
    let r = at_once(&mut app, &held, |app| app.run("file.saveCopy", json!({"path": C})).unwrap());
    assert_eq!((&r["queued"], &r["path"]), (&json!(true), &json!(C)));
    rect(&mut app);
    held.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, A, C], "{}", app.ui.status);
    assert_eq!(nodes(&files)[2], asked);
    assert!(app.session.active().unwrap().is_dirty(), "the copy leaves the later edit unsaved");
}

/// A copy asked for while the document's save in place waits in the queue follows that save and is not taken for it.
#[test]
fn a_copy_leaves_a_queued_save_in_place_its_result() {
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({"path": B})).unwrap();
    rect(&mut app);
    app.run("file.save", json!({})).unwrap();
    app.run("file.saveCopy", json!({"path": "/docs/c.vectorcraft"})).unwrap();
    held.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, B, B, "/docs/c.vectorcraft"]);
    assert!(!app.session.active().unwrap().is_dirty(), "the save in place reports its own result: {}", app.ui.status);
    app.run("file.save", json!({})).unwrap();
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

/// Save of a document that has no file yet, or was converted from another format, asks for one at once after Cancel
/// Save, also while the canceled write has not ended.
#[test]
fn a_save_after_a_canceled_first_save_asks_for_a_file() {
    for converted in [false, true] {
        let gate = Gate::default();
        let (mut app, _) = app(gate.clone());
        start_save(&mut app, A);
        app.run("file.cancelSave", json!({})).unwrap();
        if converted {
            let st = app.session.doc_mut().unwrap();
            (st.path, st.converted) = (Some("/docs/old.vectorcraft".into()), true);
        }
        let picker = super::picks::scripted(&mut app);
        let r = at_once(&mut app, &gate, |app| app.run("file.save", json!({})).unwrap());
        assert_eq!(r, json!({"pending": "fileDialog"}), "converted: {converted}");
        assert_eq!(picker.requests().len(), 1, "converted: {converted}");
        gate.open();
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

/// Cancel Save ends the save in place whose write waited for another save, so the document can be saved again.
#[test]
fn cancel_save_frees_a_save_in_place_that_waited() {
    let (mut app, held, files, _) = modified();
    app.run("file.save", json!({"path": B})).unwrap();
    app.run("file.save", json!({})).unwrap();
    assert_eq!(app.run("file.cancelSave", json!({})).unwrap()["cancelled"], 2);
    release(&mut app, &held);
    app.run("file.save", json!({})).unwrap();
    background::wait_all(&mut app);
    frame(&mut app);
    background::wait_all(&mut app);
    assert_eq!(written(&files).last().map(String::as_str), Some(A));
    assert!(!app.session.active().unwrap().is_dirty(), "{}", app.ui.status);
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

/// Typing in another document does not hold back the queued save a Quit waits for.
#[test]
fn a_quit_ends_typing_that_holds_the_queued_save() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    start_save(&mut app, A);
    rect(&mut app);
    app.run("file.save", json!({"path": B})).unwrap();
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Ab", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    let view = app.view_info();
    app.session.tool_text("Cd", view).unwrap();
    assert!(app.session.active().unwrap().interaction.as_ref().is_some_and(|it| it.label == "Typing"));
    app.run("app.quit", json!({})).unwrap();
    release(&mut app, &gate);
    background::wait_all(&mut app);
    assert_eq!(written(&files), [A, B]);
    frame(&mut app);
    assert!(asks_to_save(&app), "the document with the text has changes");
}

/// Quit closes the window also when another message comes to the status bar in the same frame.
#[test]
fn a_finished_quit_stands_when_the_status_changes() {
    let mut app = app(Gate::default()).0;
    app.run("app.quit", json!({})).unwrap();
    app.status("Fonts changed");
    assert!(app.quits());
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
        if queued {
            start_save(&mut app, A);
        } else {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        }
        rect(&mut app);
        let params = json!({"path": "/docs/view.pdf", "viewAfterSaving": true});
        let r = crate::io::save_pdf(&mut app, vectorcraft_engine::cmd::fileio::SaveMode::Save, params).unwrap();
        assert_eq!((r["background"] == true, r["queued"] == true), (true, queued), "{r}");
        assert!(app.pending_url.is_none(), "the file is not written yet");
        gate.open();
        background::wait_all(&mut app);
        assert_eq!(written(&files).last().map(String::as_str), Some("/docs/view.pdf"));
        assert!(app.pending_url.as_deref().is_some_and(|url| url.ends_with("/docs/view.pdf")), "queued: {queued}");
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

/// The document in front when a person asked for Close All is listed first, also when a saved step's close of it goes on
/// before the Close All does.
#[test]
fn a_close_all_that_waits_lists_the_front_document_first() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let behind = app.session.active().unwrap().uid;
    let front = start_save(&mut app, A);
    assert_eq!(app.run("file.closeAll", json!({})).unwrap(), json!({"pending": "saving"}));
    assert_eq!(app.replay("file.close", json!({"index": 1})).unwrap(), json!({"pending": "saving"}));
    release(&mut app, &gate);
    assert!(uids(&app).is_empty());
    let listed: Vec<_> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
    assert_eq!(listed, [front, behind]);
}

/// The document in front that the person closes on its own while their Close All waits is listed first too.
#[test]
fn a_close_beside_a_waiting_close_all_keeps_its_place() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let front = app.session.active().unwrap().uid;
    assert_eq!(app.run("file.closeAll", json!({})).unwrap(), json!({"pending": "saving"}));
    app.run("file.close", json!({"index": 1})).unwrap();
    assert_eq!(uids(&app), [saving]);
    release(&mut app, &gate);
    let listed: Vec<_> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
    assert_eq!(listed, [front, saving]);
}

/// A document opened while a Close All waits counts as in front of the others, and each goes back to the place its tab
/// had when they closed.
#[test]
fn a_close_all_that_waits_takes_the_tabs_as_they_are_when_it_goes_on() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let first = app.session.active().unwrap().uid;
    let saving = start_save(&mut app, A);
    assert_eq!(app.run("file.closeAll", json!({})).unwrap(), json!({"pending": "saving"}));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let opened = app.session.active().unwrap().uid;
    app.run("document.move", json!({"from": 0, "to": 1})).unwrap();
    assert_eq!(uids(&app), [saving, first, opened]);
    release(&mut app, &gate);
    assert!(uids(&app).is_empty());
    let listed: Vec<_> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
    assert_eq!(listed, [opened, saving, first]);
    for _ in 0..3 {
        app.run("file.reopenClosed", json!({})).unwrap();
    }
    assert_eq!(uids(&app), [saving, first, opened]);
}

/// The documents File › Reopen Closed Document lists.
fn listed(app: &VectorcraftApp) -> Vec<u64> {
    app.session.closed_documents().iter().map(|c| c.uid()).collect()
}

/// A person's Close or Close All while the Save answer of a saved step's close is written counts too: the document can be
/// reopened.
#[test]
fn a_persons_close_counts_during_the_save_of_a_saved_steps_close() {
    for command in [None, Some("file.close"), Some("file.closeAll")] {
        let (mut app, held, _, saving) = modified();
        app.replay("file.close", json!({"index": 0})).unwrap();
        answer(&mut app, CloseAnswer::Save);
        assert!(app.background.busy_with(saving), "the file is being written: {}", app.ui.status);
        if let Some(command) = command {
            assert_eq!(app.run(command, json!({})).unwrap(), json!({"pending": "saving"}));
        }
        release(&mut app, &held);
        assert!(uids(&app).is_empty(), "{command:?}: {}", app.ui.status);
        assert_eq!(listed(&app), if command.is_some() { vec![saving] } else { vec![] }, "{command:?}");
    }
}

/// While a saved step's Close All waits for a Save answer, a document that the person closes is listed, and the others are
/// not.
#[test]
fn a_persons_close_counts_for_its_document_during_a_saved_steps_close_all() {
    let (mut app, held, _, saving) = modified();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let other = app.session.active().unwrap().uid;
    app.replay("file.closeAll", json!({})).unwrap();
    answer(&mut app, CloseAnswer::Save);
    assert_eq!(uids(&app), [saving, other]);
    assert_eq!(app.run("file.close", json!({"index": 1})).unwrap(), json!({"pending": "saving"}));
    release(&mut app, &held);
    assert!(uids(&app).is_empty(), "{}", app.ui.status);
    assert_eq!(listed(&app), [other]);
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

/// A Close All that waits for a Save answer takes the tabs as they are once the file is written, with a document opened
/// meanwhile.
#[test]
fn a_close_all_takes_the_tabs_as_they_are_after_its_save_answer() {
    let (mut app, held, _, saving) = modified();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let other = app.session.active().unwrap().uid;
    app.run("file.closeAll", json!({})).unwrap();
    answer(&mut app, CloseAnswer::Save);
    app.run("document.move", json!({"from": 0, "to": 1})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let opened = app.session.active().unwrap().uid;
    assert_eq!(uids(&app), [other, saving, opened]);
    release(&mut app, &held);
    assert!(uids(&app).is_empty(), "{}", app.ui.status);
    assert_eq!(listed(&app), [opened, other, saving]);
    for _ in 0..3 {
        app.run("file.reopenClosed", json!({})).unwrap();
    }
    assert_eq!(uids(&app), [other, saving, opened]);
}

/// Cancel Save drops the save that waits, too, and the document can be saved again.
#[test]
fn cancel_save_drops_the_queued_save() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    start_save(&mut app, A);
    rect(&mut app);
    app.run("file.save", json!({"path": B})).unwrap();
    assert_eq!(app.run("file.cancelSave", json!({})).unwrap()["cancelled"], 2);
    gate.open();
    background::wait_all(&mut app);
    assert!(!written(&files).contains(&B.to_string()));
    assert!(app.session.active().unwrap().is_dirty());
    app.run("file.save", json!({"path": B})).unwrap();
    background::wait_all(&mut app);
    assert_eq!(written(&files).last().map(String::as_str), Some(B));
}
