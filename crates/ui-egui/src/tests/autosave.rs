//! Save Changes to File Automatically: the timer (driven by a fake clock) saves the document in
//! front to its own native file, and leaves alone the documents a save would have to ask about.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp, autosave, background, io};

include!("../tests/support/tests/autosave.rs");

/// A fresh folder for one test.
fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-ui-autosave-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rect(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
}

fn dirty(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.is_dirty())
}

/// A new document with one rectangle, saved as `name` in `d`, then changed again.
fn saved_then_changed(d: &std::path::Path, name: &str) -> (String, VectorcraftApp) {
    let path = d.join(name).to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    // Given options, an SVG save writes without asking for SVG Options.
    app.run("file.saveAs", json!({"path": path, "options": {}})).unwrap();
    background::wait_all(&mut app);
    // A native file's baseline is recorded once written, so the next save compares against it.
    let _ = io::save::wait_for_contents(&app);
    rect(&mut app);
    (path, app)
}

/// A round of the timer at `now`, then whatever save it started, to its end.
fn tick(app: &mut VectorcraftApp, now: f64) {
    app.saves.hold_answers = true;
    autosave::frame(app, now);
    io::save::wait_for_checks(app);
    background::wait_all(app);
}

#[test]
fn a_saved_native_document_is_saved_to_its_file_once_the_interval_passes() {
    let d = dir("interval");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    // Off by default: no timer, nothing written.
    tick(&mut app, 10.0);
    let off = (dirty(&app), std::fs::read(&path).unwrap() == before);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    // The first round starts the clock; nothing is written before the interval has passed.
    tick(&mut app, 100.0);
    tick(&mut app, 159.0);
    let early = (dirty(&app), std::fs::read(&path).unwrap() == before);
    tick(&mut app, 160.0);
    let after = std::fs::read(&path).unwrap();
    let saved = vectorcraft_format::load(&after).map(|doc| doc.node_count());
    let asked = app.any_dialog_open();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(off, (true, true), "nothing is saved while the preference is off");
    assert_eq!(early, (true, true), "nothing is saved before the interval has passed");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
    assert_ne!(after, before, "the file was written");
    assert_eq!(saved.ok(), Some(app.session.doc().unwrap().doc.node_count()), "the file holds the document's changes");
    assert!(!asked, "nothing was asked");
}

#[test]
fn documents_a_save_would_ask_about_are_left_for_file_save() {
    let d = dir("left-alone");
    // Saved as SVG: writing it back could lose what SVG does not keep.
    let (path, mut svg) = saved_then_changed(&d, "a.svg");
    let before = std::fs::read(&path).unwrap();
    // Never saved: a save would ask where.
    let mut untitled = app();
    untitled.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut untitled);
    for app in [&mut svg, &mut untitled] {
        app.session.prefs.save_to_file_automatically = true;
        app.session.prefs.save_to_file_interval = 1;
        tick(app, 0.0);
        tick(app, 61.0);
    }
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(dirty(&svg) && dirty(&untitled), "both keep their unsaved changes");
    assert_eq!(after, before, "the SVG file is not written");
    assert!(!svg.any_dialog_open() && !untitled.any_dialog_open(), "nothing was asked");
}

/// Puts `bytes` back at `path` as a new file with a later modification time, as a sync folder
/// does, so the next save in place compares the file before it writes.
fn put_back(path: &str, bytes: &[u8]) {
    let later = std::fs::metadata(path).unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
    let next = format!("{path}.sync");
    std::fs::write(&next, bytes).unwrap();
    std::fs::File::options().write(true).open(&next).unwrap().set_modified(later).unwrap();
    std::fs::rename(&next, path).unwrap();
}

#[test]
fn an_automatic_save_overtaken_by_another_document_is_cancelled_not_resumed() {
    let (d, path, before, mut app) = held_behind("front");
    let a = app.session.documents()[0].uid;
    let front = app.session.active().unwrap().uid;
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let held = (app.session.active().unwrap().uid, std::fs::read(&path).unwrap() == before);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    // Back in front, the old comparison is not used: nothing is written until the next round.
    app.run("document.activate", json!({"index": 0})).unwrap();
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let not_resumed = (std::fs::read(&path).unwrap() == before, dirty(&app));
    app.saves.held_from_thread = false;
    tick(&mut app, 121.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(held, (front, true), "the new document stays in front and the file is not written");
    assert!(cancelled, "the overtaken save is cancelled");
    assert_eq!(not_resumed, (true, true), "the cancelled save is not resumed once its document is in front again");
    assert_ne!(after, before, "the next round compares the file again and writes it");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
}

#[test]
fn canceling_an_automatic_save_during_comparison_clears_saving() {
    let (d, _, _, mut app) = held_behind("cancel-clears-saving");
    let uid = app.session.documents()[0].uid;

    assert!(io::save::checking(&app, uid));
    assert!(autosave::saving(&app, uid));
    io::save::cancel_unasked(&mut app, uid);
    let _ = std::fs::remove_dir_all(d);

    assert!(!autosave::saving(&app, uid));
}

#[test]
fn turning_the_preference_off_cancels_a_waiting_automatic_save() {
    let (d, path, before, mut app) = held_behind("off");
    let a = app.session.documents()[0].uid;
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.session.prefs.save_to_file_automatically = false;
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let _ = std::fs::remove_dir_all(d);
    assert!(cancelled, "the waiting save is cancelled once the preference is off");
    assert!(unwritten, "the file is not written");
    assert!(dirty(&app), "the document keeps its unsaved changes");
}

/// Writing the document would end the typing, to lay its type out in the changed fonts.
#[test]
fn fonts_that_change_during_typing_cancel_a_waiting_automatic_save() {
    let (d, path, before, mut app) = held_behind("typing-fonts");
    let a = app.session.documents()[0].uid;
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.session.begin_interaction("Typing").unwrap();
    app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    Session::new().execute("text.rescanFonts", &json!({})).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let _ = std::fs::remove_dir_all(d);
    assert!(cancelled, "the waiting save is cancelled");
    assert!(unwritten, "the file is not written");
    assert!(app.session.typing_in_progress(), "the typing goes on");
}

/// Document `a.vectorcraft`'s automatic save compares its file while a new document comes to the
/// front, so the save is held → the folder, the file's path, its bytes before and the app.
fn held_behind(tag: &str) -> (std::path::PathBuf, String, Vec<u8>, VectorcraftApp) {
    let d = dir(tag);
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    put_back(&path, &std::fs::read(&path).unwrap());
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    app.saves.hold_answers = true;
    app.saves.held_from_thread = true;
    autosave::frame(&mut app, 0.0);
    autosave::frame(&mut app, 60.0);
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    io::save::wait_for_answers(&mut app);
    (d, path, before, app)
}

#[test]
fn an_overtaken_automatic_save_leaves_other_documents_saving() {
    let (d, path, before, mut app) = held_behind("per-document");
    let a = app.session.documents()[0].uid;
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    // The document in front gets a file of its own and changes again.
    let other = d.join("b.vectorcraft").to_string_lossy().to_string();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": other, "options": {}})).unwrap();
    background::wait_all(&mut app);
    let _ = io::save::wait_for_contents(&app);
    rect(&mut app);
    let other_before = std::fs::read(&other).unwrap();
    autosave::frame(&mut app, 120.0);
    io::save::wait_for_answers(&mut app);
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let other_after = std::fs::read(&other).unwrap();
    let a_unwritten = (io::save::checking(&app, a), std::fs::read(&path).unwrap() == before);
    let _ = std::fs::remove_dir_all(d);
    assert_ne!(other_after, other_before, "the document in front is saved while the other one's save waits");
    assert!(!dirty(&app), "the document in front has no unsaved changes once saved");
    assert_eq!(a_unwritten, (false, true), "the first document's save was cancelled, its file not written");
}

#[test]
fn close_asking_cancels_a_held_automatic_save() {
    let (d, path, before, mut app) = held_behind("close");
    let a = app.session.documents()[0].uid;
    app.run("document.activate", json!({"index": 0})).unwrap();
    // Close asks about the document: the automatic save gives way to the answer.
    crate::unsaved::saving_for_test(&mut app, a);
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    autosave::frame(&mut app, 61.0);
    let cancelled = !io::save::checking(&app, a);
    app.closing = None;
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let unwritten = std::fs::read(&path).unwrap() == before;
    let _ = std::fs::remove_dir_all(d);
    assert!(cancelled, "the automatic save is cancelled while Close asks");
    assert!(unwritten, "the file is not written");
    assert!(dirty(&app), "the document keeps its unsaved changes for the answer");
}

#[test]
fn file_save_takes_over_a_waiting_automatic_save() {
    let (d, path, before, mut app) = held_behind("takeover");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.saves.held_from_thread = false;
    let a = app.session.active().unwrap().uid;
    let r = app.run("file.save", json!({}));
    // The new comparison is the user's: turning the preference off doesn't cancel it.
    let users = !autosave::started(&app, a);
    app.session.prefs.save_to_file_automatically = false;
    autosave::frame(&mut app, 61.0);
    io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(r.is_ok(), "File › Save is not refused as a save in progress: {r:?}");
    assert!(users, "the timer no longer owns the document once File › Save takes it over");
    assert_ne!(after, before, "the file is written");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
}

#[test]
fn automatic_saves_wait_only_while_an_agent_request_runs() {
    let d = dir("agents");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    // Agents may control the window, but none is acting: the round saves.
    let (_requests, rx) = std::sync::mpsc::channel();
    app.channel = Some(craft::automation::ControlChannel::new(rx));
    tick(&mut app, 0.0);
    rect(&mut app);
    tick(&mut app, 60.0);
    let saved_with_channel = std::fs::read(&path).unwrap() != before;
    let between = std::fs::read(&path).unwrap();
    // While a request is answered, the round waits, and the status bar says so once.
    rect(&mut app);
    app.ui.answering_control = true;
    tick(&mut app, 120.0);
    let waited = (std::fs::read(&path).unwrap() == between, dirty(&app));
    let line = app.ui.status.clone();
    app.ui.status.clear();
    tick(&mut app, 121.0);
    let said_once = app.ui.status.is_empty();
    app.ui.answering_control = false;
    tick(&mut app, 122.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(saved_with_channel, "an open channel alone doesn't stop automatic saves");
    assert_eq!(waited, (true, true), "nothing is written while an agent's request runs");
    assert!(line.contains("agent"), "the status bar says why: {line:?}");
    assert!(said_once, "the line is shown once, not every retry");
    assert_ne!(after, between, "the save goes on once the request ends");
}

/// A round that finds `hold` under way on the document in front writes nothing and waits.
fn round_waits_for(tag: &str, hold: impl FnOnce(&mut VectorcraftApp), release: impl FnOnce(&mut VectorcraftApp)) {
    let d = dir(tag);
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    hold(&mut app);
    tick(&mut app, 60.0);
    let held = std::fs::read(&path).unwrap() == before;
    release(&mut app);
    tick(&mut app, 61.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(held, "{tag}: nothing is written while it is under way");
    assert_ne!(after, before, "{tag}: the round saves once it ends");
}

#[test]
fn an_open_undo_group_holds_a_round() {
    round_waits_for(
        "undo-group",
        |app| app.session.begin_undo_group(),
        |app| {
            app.run("edit.undoGroup.end", json!({})).unwrap();
        },
    );
}

#[test]
fn a_drag_in_progress_holds_a_round() {
    round_waits_for("drag", |app| app.session.begin_interaction("Move").unwrap(), |app| app.session.cancel_interaction().unwrap());
}

/// Saving would keep the typing to lay the type out in the changed fonts, and so end it.
#[test]
fn typing_while_the_fonts_changed_holds_a_round() {
    round_waits_for(
        "typing",
        |app| {
            app.session.begin_interaction("Typing").unwrap();
            app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            Session::new().execute("text.rescanFonts", &json!({})).unwrap();
        },
        |app| app.session.cancel_interaction().unwrap(),
    );
}

#[test]
fn a_file_another_app_changed_is_asked_about_and_cancel_leaves_it() {
    let d = dir("changed");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let mut other = std::fs::read(&path).unwrap();
    if let Some(last) = other.last_mut() {
        *last ^= 0xff;
    }
    put_back(&path, &other);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    app.saves.held_from_thread = true;
    tick(&mut app, 0.0);
    tick(&mut app, 60.0);
    let asked = !super::picks::open_dialogs(&app).is_empty();
    let unwritten = std::fs::read(&path).unwrap() == other;
    if let Some(top) = super::picks::open_dialogs(&app).pop() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(asked, "the changed-on-disk question opens");
    assert!(unwritten, "nothing is written before the answer");
    assert_eq!(after, other, "Cancel leaves the other app's file as it is");
    assert!(dirty(&app), "the document keeps its changes");
}

/// `bytes` with their last byte flipped, as another app's edit of the file.
fn edited(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some(last) = bytes.last_mut() {
        *last ^= 0xff;
    }
    bytes
}

/// Whether the timer's round at `now` opens a question, which is then canceled. With `compared`,
/// a save's comparison reads the file on the comparison thread (a file of the same length).
fn round_asks_and_cancel(app: &mut VectorcraftApp, now: f64, compared: bool) -> bool {
    app.saves.held_from_thread = compared;
    tick(app, now);
    let open = super::picks::open_dialogs(app);
    for top in open.iter().rev() {
        super::picks::cancel_dialog(app, top.id);
    }
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(app, &ctx);
    background::wait_all(app);
    app.saves.held_from_thread = false;
    !open.is_empty()
}

#[test]
fn a_canceled_changed_on_disk_question_is_not_asked_again_until_the_file_changes_again() {
    let d = dir("changed-canceled");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let other = edited(std::fs::read(&path).unwrap());
    put_back(&path, &other);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    let first = round_asks_and_cancel(&mut app, 60.0, true);
    // The same version of the file: the next rounds leave the document alone.
    let second = round_asks_and_cancel(&mut app, 120.0, true);
    rect(&mut app);
    let third = round_asks_and_cancel(&mut app, 180.0, true);
    let kept = std::fs::read(&path).unwrap() == other;
    // Another app changes the file again (flipping the last byte back would restore the saved bytes):
    // that newer version is asked about.
    let mut newer = other.clone();
    newer.push(b'\n');
    put_back(&path, &newer);
    let after_newer = round_asks_and_cancel(&mut app, 240.0, false);
    let newer_kept = std::fs::read(&path).unwrap() == newer;
    let _ = std::fs::remove_dir_all(d);
    assert!(first, "the changed-on-disk question opens");
    assert!(!second, "a canceled question isn't asked again for the same version of the file");
    assert!(!third, "nor after further changes to the document");
    assert!(kept, "the other app's file is left as it is");
    assert!(after_newer, "a newer version of the file is asked about");
    assert!(newer_kept, "Cancel leaves the newer file as it is");
    assert!(dirty(&app), "the document keeps its changes");
}

/// The timer asks before it replaces a data file that a command wrote over the document's own file. File › Save
/// replaces that file without a question.
#[test]
fn an_automatic_save_asks_before_it_replaces_a_data_file() {
    let d = dir("data-file");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    app.run("prefs.export", json!({"path": path})).unwrap();
    let data = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    let asked = round_asks_and_cancel(&mut app, 60.0, false);
    let kept = std::fs::read(&path).unwrap() == data;
    app.run("file.save", json!({})).unwrap();
    io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let questions = super::picks::open_dialogs(&app).len();
    let replaced = std::fs::read(&path).unwrap() != data;
    let _ = std::fs::remove_dir_all(d);
    assert!(asked, "the timer asks");
    assert!(kept, "Cancel leaves the data file");
    assert_eq!((questions, replaced, dirty(&app)), (0, true, false), "File › Save: (questions, file replaced, unsaved)");
}

/// The timer also asks when a command writes the data file while the automatic save compares the drawing.
#[test]
fn an_automatic_save_asks_about_a_data_file_written_while_it_compares() {
    let d = dir("data-file-meanwhile");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    app.saves.hold_answers = true;
    autosave::frame(&mut app, 60.0);
    let comparing = io::save::checks_pending(&app);
    app.run("prefs.export", json!({"path": path})).unwrap();
    let data = std::fs::read(&path).unwrap();
    io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let questions = super::picks::open_dialogs(&app).len();
    let kept = std::fs::read(&path).unwrap() == data;
    let _ = std::fs::remove_dir_all(d);
    assert!(comparing, "the automatic save compares the file");
    assert_eq!((questions, kept, dirty(&app)), (1, true, true), "(questions, data file kept, unsaved)");
}

#[test]
fn a_question_canceled_on_file_save_is_not_asked_again_by_the_timer() {
    let d = dir("changed-canceled-save");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let other = edited(std::fs::read(&path).unwrap());
    put_back(&path, &other);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    // File › Save asks about the changed file, and is canceled.
    app.saves.hold_answers = true;
    app.saves.held_from_thread = true;
    let r = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    let users = super::picks::open_dialogs(&app);
    for top in users.iter().rev() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    app.saves.held_from_thread = false;
    let again = round_asks_and_cancel(&mut app, 60.0, true);
    let kept = std::fs::read(&path).unwrap() == other;
    let _ = std::fs::remove_dir_all(d);
    assert!(r.is_ok(), "File › Save starts: {r:?}");
    assert!(!users.is_empty(), "File › Save asks about the changed file");
    assert!(!again, "the timer doesn't ask again about the version File › Save's question was canceled for");
    assert!(kept, "the other app's file is left as it is");
    assert!(dirty(&app), "the document keeps its changes");
}

/// File › Save As picks the document's own file, which another app changed to `other`, and the
/// question is canceled → whether the question opened, and whether the timer asks again. With
/// `compared`, the pick starts a comparison that reads the file (a file of the same length).
fn save_as_over_its_own_file_then_round(tag: &str, other: impl Fn(Vec<u8>) -> Vec<u8>, compared: bool) -> (bool, bool) {
    let d = dir(tag);
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    let picker = super::picks::scripted(&mut app);
    super::picks::asks(&mut app, "file.saveAs");
    // Another app changes the file while the save panel is open.
    let other = other(std::fs::read(&path).unwrap());
    put_back(&path, &other);
    app.saves.hold_answers = true;
    app.saves.held_from_thread = compared;
    picker.answer_saved(&path, None);
    let ctx = app.ui_ctx.clone().expect("a window context");
    super::picks::poll(&mut app, &ctx);
    io::save::wait_for_checks(&mut app);
    let asked = super::picks::open_dialogs(&app);
    for top in asked.iter().rev() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    app.saves.held_from_thread = false;
    let again = round_asks_and_cancel(&mut app, 60.0, compared);
    let kept = std::fs::read(&path).unwrap() == other;
    let _ = std::fs::remove_dir_all(d);
    assert!(kept, "the other app's file is left as it is");
    (!asked.is_empty(), again)
}

#[test]
fn a_question_canceled_after_save_as_picks_the_documents_own_file_is_not_asked_again() {
    let same_length = save_as_over_its_own_file_then_round("changed-picked", edited, true);
    let longer = |mut bytes: Vec<u8>| {
        bytes.push(b'\n');
        bytes
    };
    let other_length = save_as_over_its_own_file_then_round("changed-picked-longer", longer, false);
    assert_eq!(same_length, (true, false), "asked once about a file of the same length, and not again by the timer");
    assert_eq!(other_length, (true, false), "asked once about a file of another length, and not again by the timer");
}

#[test]
fn a_file_changed_during_the_comparison_is_asked_about_again_after_cancel() {
    let d = dir("changed-while-compared");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let other = edited(std::fs::read(&path).unwrap());
    put_back(&path, &other);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    // The round's comparison has started when another app changes the file again.
    app.saves.hold_answers = true;
    autosave::frame(&mut app, 60.0);
    let mut newer = other.clone();
    newer.push(b'\n');
    put_back(&path, &newer);
    io::save::wait_for_checks(&mut app);
    let asked = super::picks::open_dialogs(&app);
    for top in asked.iter().rev() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    background::wait_all(&mut app);
    // The version the question opened on may not be the one compared: it is not remembered.
    let again = round_asks_and_cancel(&mut app, 120.0, false);
    let kept = std::fs::read(&path).unwrap() == newer;
    let _ = std::fs::remove_dir_all(d);
    assert!(!asked.is_empty(), "the changed-on-disk question opens");
    assert!(again, "the next round asks about the file again");
    assert!(kept, "the other app's file is left as it is");
}

/// Another app writes the file while an automatic save writes it: that version stays there and is asked about, and after
/// Cancel the timer does not ask about it again.
#[test]
fn a_file_written_while_an_automatic_save_writes_it_is_asked_about_once() {
    const OTHER: &[u8] = b"another app wrote this meanwhile";
    let d = dir("written-while-writing");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let written = std::sync::atomic::AtomicBool::new(false);
    app.services.save_stream = Some(std::sync::Arc::new(move |path, fill| {
        vectorcraft_engine::cmd::fileio::write_save_file_with(path, &mut |w| {
            fill(w)?;
            if written.swap(true, std::sync::atomic::Ordering::SeqCst) { Ok(()) } else { std::fs::write(path, OTHER) }
        })
    }));
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    tick(&mut app, 60.0);
    // The file is compared again once the write has ended.
    io::save::wait_for_checks(&mut app);
    let asked = super::picks::open_dialogs(&app);
    for top in asked.iter().rev() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    let ctx = app.ui_ctx.clone().expect("a window context");
    io::save::pump(&mut app, &ctx);
    let again = round_asks_and_cancel(&mut app, 120.0, false);
    let kept = std::fs::read(&path).unwrap() == OTHER;
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(asked.len(), 1, "the changed-on-disk question opens: {}", app.ui.status);
    assert!(!again, "the next round does not ask about the same version");
    assert!(kept && dirty(&app), "the other app's file is left as it is, and the document keeps its changes");
}

#[cfg(unix)]
#[test]
fn a_permissions_change_keeps_a_canceled_question_from_coming_back() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = dir("changed-canceled-mode");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let other = edited(std::fs::read(&path).unwrap());
    put_back(&path, &other);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    let first = round_asks_and_cancel(&mut app, 60.0, true);
    // Only the file's change time moves: its bytes and modification time stay.
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode ^ 0o004)).unwrap();
    let again = round_asks_and_cancel(&mut app, 120.0, true);
    let kept = std::fs::read(&path).unwrap() == other;
    let _ = std::fs::remove_dir_all(d);
    assert!(first, "the changed-on-disk question opens");
    assert!(!again, "a permissions change alone doesn't bring the question back");
    assert!(kept, "the other app's file is left as it is");
}

#[test]
fn a_refused_write_is_reported_once_and_the_document_is_skipped_until_file_save() {
    let d = dir("refused");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    app.services.write = Some(Box::new(|_: &str, _: &[u8]| Err("the disk refused the write".to_string())));
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    tick(&mut app, 60.0);
    let first = super::picks::open_dialogs(&app).len();
    while let Some(top) = super::picks::open_dialogs(&app).pop() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    rect(&mut app);
    tick(&mut app, 120.0);
    tick(&mut app, 180.0);
    let again = super::picks::open_dialogs(&app).len();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(first, 1, "the refused write is reported");
    assert_eq!(again, 0, "it isn't reported again: the document is skipped");
    assert!(dirty(&app), "the document keeps its changes");
    assert!(std::fs::read(&path).map(|b| b == before).unwrap_or(true), "the file is as it was");
}

/// An automatic save that would replace a file beside the document's own that the document was read from with losses is
/// refused without a question about it, and the timer then skips the document. File › Save asks.
#[test]
fn an_automatic_save_does_not_ask_about_a_file_read_from_with_losses() {
    let d = dir("lossy-beside");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    rect(&mut app);
    app.run("file.saveAs", json!({"path": path, "options": {"separateArtboards": true}})).unwrap();
    background::wait_all(&mut app);
    let _ = io::save::wait_for_contents(&app);
    let files = || {
        let mut files: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().path().to_string_lossy().into_owned()).collect();
        files.sort();
        files.into_iter().map(|file| (std::fs::read(&file).unwrap(), file)).collect::<Vec<_>>()
    };
    let before = files();
    let source = before.iter().map(|(_, file)| file).find(|file| **file != path).expect("a file per artboard").clone();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(source.clone());
    st.import_losses = vec!["hidden layers".into()];
    rect(&mut app);
    // As if the files beside the document's own came from another program, so a save asks about each of them.
    app.saves.written_beside.clear();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    for now in [60.0, 120.0] {
        tick(&mut app, now);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), None);
        assert!(files() == before && dirty(&app), "nothing is written");
        while let Some(top) = super::picks::open_dialogs(&app).pop() {
            assert_eq!(now, 60.0, "the refusal is reported once");
            super::picks::cancel_dialog(&mut app, top.id);
        }
    }
    let _ = app.run("file.save", json!({}));
    io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let mut asked = crate::dialogs::confirm::open_replace_files(&app).expect("File › Save asks");
    asked.sort();
    let beside: Vec<_> = before.iter().map(|(_, file)| file.clone()).filter(|file| *file != path).collect();
    assert_eq!(asked, beside);
    let _ = std::fs::remove_dir_all(&d);
}

/// Writes refused, then allowed again (`writes`).
fn refusing(app: &mut VectorcraftApp) {
    app.services.write = Some(Box::new(|_: &str, _: &[u8]| Err("the disk refused the write".to_string())));
}

fn writes(app: &mut VectorcraftApp) {
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
}

/// A saved document whose automatic save was refused: the timer skips it → the folder, the file's
/// path and the app, with writes still refused.
fn refused(tag: &str) -> (std::path::PathBuf, String, VectorcraftApp) {
    let d = dir(tag);
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    refusing(&mut app);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    tick(&mut app, 60.0);
    while let Some(top) = super::picks::open_dialogs(&app).pop() {
        super::picks::cancel_dialog(&mut app, top.id);
    }
    (d, path, app)
}

/// After `save` writes the refused document's file, the next change is saved automatically.
fn saves_again_after(tag: &str, save: impl FnOnce(&mut VectorcraftApp) -> Result<serde_json::Value, String>) {
    let (d, path, mut app) = refused(tag);
    writes(&mut app);
    let r = save(&mut app);
    background::wait_all(&mut app);
    let saved = !dirty(&app);
    rect(&mut app);
    let between = std::fs::read(&path).unwrap();
    tick(&mut app, 120.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(r.is_ok(), "{tag}: the save succeeds: {r:?}");
    assert!(saved, "{tag}: the save wrote the document's changes");
    assert_ne!(after, between, "{tag}: the next round saves the document automatically again");
    assert!(!dirty(&app), "{tag}: the document has no unsaved changes once saved");
}

#[test]
fn an_agents_save_lets_a_refused_document_save_automatically_again() {
    saves_again_after("agent-save", |app| {
        app.ui.answering_control = true;
        let r = app.run("file.save", json!({}));
        background::wait_all(app);
        app.ui.answering_control = false;
        r
    });
}

#[test]
fn the_engines_document_save_lets_a_refused_document_save_automatically_again() {
    saves_again_after("engine-save", |app| app.run("document.save", json!({})));
}

#[test]
fn a_batchs_document_save_lets_a_refused_document_save_automatically_again() {
    saves_again_after("batch-save", |app| app.run("command.batch", json!({"commands": [{"command": "document.save", "params": {}}]})));
}

/// Another app replaces the file after the engine wrote it and before the app takes the save in: the
/// next round asks about that version and does not write over it.
#[test]
fn a_file_replaced_right_after_an_engine_save_is_asked_about() {
    let d = dir("engine-save-replaced");
    let (path, mut app) = saved_then_changed(&d, "a.vectorcraft");
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    // The session's own call: the app takes the save in at its next command or frame.
    app.session.execute("document.save", &json!({})).unwrap();
    std::fs::write(&path, b"another app's version").unwrap();
    rect(&mut app);
    tick(&mut app, 60.0);
    let after = std::fs::read(&path).unwrap();
    let asked = super::picks::open_dialogs(&app).len();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(after, b"another app's version", "the other app's version is not written over");
    assert_eq!(asked, 1, "the round asks about the changed file");
    assert!(dirty(&app), "the document keeps its changes for the answer");
}

#[test]
fn an_engine_save_whose_reply_leaves_out_the_path_lets_a_refused_document_save_automatically_again() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    saves_again_after("engine-save-unnamed", |app| {
        // The agent may write the document's folder and read none.
        let path = std::path::PathBuf::from(app.session.active().and_then(|st| st.path.clone()).unwrap());
        let roots = AutomationRoots::new(&[], &[path.parent().unwrap()]).unwrap();
        let r = confine(roots.as_ref(), || app.run("document.save", json!({})));
        assert!(r.as_ref().is_ok_and(|r| r["path"].is_null() && r["bytes"].is_u64()), "the reply leaves out the path: {r:?}");
        r
    });
}

#[test]
fn the_save_close_and_quit_make_lets_a_refused_document_save_automatically_again() {
    // Save Changes on Close or Quit, and Package, save the document in place without asking.
    saves_again_after("close-save", |app| io::save(app, vectorcraft_engine::cmd::fileio::SaveMode::Save, &json!({}), false));
}

#[test]
fn a_copy_saved_over_the_documents_own_file_lets_it_save_automatically_again() {
    let (d, path, mut app) = refused("copy-own");
    // The same file reached through another folder and `..`.
    std::fs::create_dir_all(d.join("sub")).unwrap();
    let alias = d.join("sub").join("..").join("a.vectorcraft").to_string_lossy().to_string();
    writes(&mut app);
    let r = app.run("file.saveCopy", json!({"path": alias, "options": {}}));
    background::wait_all(&mut app);
    rect(&mut app);
    let between = std::fs::read(&path).unwrap();
    tick(&mut app, 120.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(r.is_ok(), "Save a Copy succeeds: {r:?}");
    assert_ne!(after, between, "the next round saves the document automatically again");
    assert!(!dirty(&app), "the document has no unsaved changes once saved");
}

#[test]
fn a_failed_save_leaves_a_refused_document_skipped() {
    let (d, path, mut app) = refused("failed-save");
    let before = std::fs::read(&path).unwrap();
    app.ui.answering_control = true;
    let _ = app.run("file.save", json!({}));
    background::wait_all(&mut app);
    app.ui.answering_control = false;
    let failed = dirty(&app);
    writes(&mut app);
    tick(&mut app, 120.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(failed, "the agent's save wrote nothing");
    assert_eq!(after, before, "the document is still skipped: the file is not written");
    assert!(dirty(&app), "the document keeps its changes");
}

#[test]
fn a_copy_saved_to_another_file_leaves_a_refused_document_skipped() {
    let (d, path, mut app) = refused("copy-save");
    let before = std::fs::read(&path).unwrap();
    let copy = d.join("copy.vectorcraft").to_string_lossy().to_string();
    writes(&mut app);
    let r = app.run("file.saveCopy", json!({"path": copy, "options": {}}));
    background::wait_all(&mut app);
    let copied = std::fs::metadata(&copy).is_ok();
    tick(&mut app, 120.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(r.is_ok(), "Save a Copy succeeds: {r:?}");
    assert!(copied, "the copy is written");
    assert_eq!(after, before, "the document is still skipped: its own file is not written");
    assert!(dirty(&app), "the document keeps its changes");
}

/// A new document with one open path, saved as `name` in `d`, with nothing left unsaved.
fn saved_clean(d: &std::path::Path, name: &str) -> (String, VectorcraftApp) {
    let path = d.join(name).to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    app.run("file.saveAs", json!({"path": path, "options": {}})).unwrap();
    background::wait_all(&mut app);
    let _ = io::save::wait_for_contents(&app);
    assert!(!dirty(&app), "the document starts with nothing unsaved");
    (path, app)
}

#[test]
fn a_pending_svg_source_draft_is_saved_while_the_panel_is_hidden() {
    let d = dir("svg-draft");
    let (path, mut app) = saved_clean(&d, "a.vectorcraft");
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    app.ui.status.clear();
    tick(&mut app, 60.0);
    let clean = (std::fs::read(&path).unwrap() == before, app.ui.status.starts_with("Saved"));
    // The draft is typed and the panel is closed before it is applied: nothing draws it again.
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let uid = app.session.active().unwrap().uid;
    tick(&mut app, 120.0);
    let after = std::fs::read(&path).unwrap();
    let saved = vectorcraft_format::load(&after).map(|doc| vectorcraft_svg::source::project(&doc).source);
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(clean, (true, false), "a document with nothing unsaved is not saved");
    assert!(saved.unwrap().contains("L70 10"), "the file holds the draft's geometry");
    assert!(!app.ui.svg_source_editor.dirty_for(uid), "the draft was applied");
    assert!(!dirty(&app), "the document has nothing unsaved once saved");
}

#[test]
fn an_svg_source_draft_that_fails_to_apply_writes_nothing_and_is_not_tried_again() {
    let d = dir("svg-draft-failed");
    let (path, mut app) = saved_clean(&d, "a.vectorcraft");
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
    let uid = app.session.active().unwrap().uid;
    let before = std::fs::read(&path).unwrap();
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    app.ui.status.clear();
    tick(&mut app, 60.0);
    let failed = (app.ui.svg_source_editor.dirty_for(uid), app.ui.svg_source_editor.pending_for(uid));
    let first = app.ui.status.clone();
    app.ui.status = "before the next round".into();
    tick(&mut app, 120.0);
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(failed, (true, false), "the draft's apply failed: the panel keeps it, and it is no longer pending");
    assert!(!first.starts_with("Saved"), "no automatic save ran: {first}");
    assert!(!first.contains("SVG Source draft"), "no automatic save reported the draft: {first}");
    assert_eq!(app.ui.status, "before the next round", "the next round did not try the draft again");
    assert_eq!(after, before, "the file is as it was");
    assert!(!dirty(&app), "the document still has nothing unsaved");
}

#[test]
fn an_automatic_save_of_other_changes_tries_a_failed_svg_source_draft_as_file_save_does() {
    let d = dir("svg-draft-other-changes");
    let path = d.join("a.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let line = app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    app.run("file.saveAs", json!({"path": path, "options": {}})).unwrap();
    background::wait_all(&mut app);
    let _ = io::save::wait_for_contents(&app);
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let uid = app.session.active().unwrap().uid;
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    // The line is locked: the draft's apply fails, and the lock is saved without it.
    app.run("object.lock", json!({"ids": [line["id"]]})).unwrap();
    tick(&mut app, 60.0);
    let failed = (app.ui.svg_source_editor.dirty_for(uid), app.ui.svg_source_editor.pending_for(uid), dirty(&app));
    // With nothing else changed, the failed draft does not start a round.
    app.ui.status.clear();
    tick(&mut app, 120.0);
    let idle = app.ui.status.is_empty();
    // The unlock is a change of its own: its save tries the draft again, as File › Save does.
    app.run("object.unlockAll", json!({})).unwrap();
    tick(&mut app, 180.0);
    let saved = vectorcraft_format::load(&std::fs::read(&path).unwrap()).map(|doc| vectorcraft_svg::source::project(&doc).source);
    let _ = std::fs::remove_dir_all(d);
    assert_eq!(failed, (true, false, false), "the first round saved the lock and kept the failed draft");
    assert!(idle, "no round ran for the failed draft alone: {}", app.ui.status);
    assert!(saved.unwrap().contains("L70 10"), "the save of the unlock applied the draft");
    assert!(!app.ui.svg_source_editor.dirty_for(uid), "the draft was applied");
    assert!(!dirty(&app), "the unlock and the draft were saved");
}

#[test]
fn a_pending_svg_source_draft_does_not_bring_a_canceled_changed_on_disk_question_back() {
    let d = dir("svg-draft-changed-canceled");
    let (path, mut app) = saved_clean(&d, "a.vectorcraft");
    let uid = app.session.active().unwrap().uid;
    let other = edited(std::fs::read(&path).unwrap());
    put_back(&path, &other);
    app.session.prefs.save_to_file_automatically = true;
    app.session.prefs.save_to_file_interval = 1;
    tick(&mut app, 0.0);
    // The first draft is the only change: its round asks about the other app's file.
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let first = round_asks_and_cancel(&mut app, 60.0, true);
    assert!(first, "a pending draft counts as a change: the changed-on-disk question opens");
    // Back to nothing unsaved, so the next draft is again the only change.
    app.run("edit.undo", json!({})).unwrap();
    let clean = !dirty(&app);
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L80 10"));
    let second = round_asks_and_cancel(&mut app, 120.0, true);
    let kept = std::fs::read(&path).unwrap() == other;
    let _ = std::fs::remove_dir_all(d);
    assert!(clean, "undo leaves nothing unsaved");
    assert!(!second, "the next draft doesn't ask again about the same version of the file");
    assert!(app.ui.svg_source_editor.pending_for(uid) && !dirty(&app), "the draft waits, not applied");
    assert!(kept, "the other app's file is left as it is");
}

#[test]
fn a_mail_attachments_temporary_copy_is_left_for_file_save() {
    assert!(!craft::dialogs::save::is_mail_temp_copy(std::path::Path::new("/home/a/b.vectorcraft")));
    let temp = std::env::temp_dir().join("INetCache").join("Content.Outlook").join("X1Y2").join("a.vectorcraft");
    assert!(craft::dialogs::save::is_mail_temp_copy(&temp), "{temp:?} is an Outlook attachment's copy");
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    if let Some(st) = app.session.active_mut() {
        st.path = Some(temp.to_string_lossy().to_string());
        st.format = "vectorcraft";
    }
    app.session.prefs.save_to_file_automatically = true;
    assert!(io::save::save_in_place_unasked(&mut app).is_err(), "the unasked save refuses it");
    assert!(!autosave::save_front(&mut app), "the timer leaves it");
}
