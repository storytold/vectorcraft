//! A close, a Quit, a second save and an export asked for while a file is still being written: the
//! interface goes on drawing frames, and what was asked for follows once the file is written.

use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::quit::CloseAnswer;
use craft::ui::dialog::HostedUnsavedChangesDialog;
use craft::ui::shell::embed::CloseDecision;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

use super::background::{Files, Gate, app, controlled, failing, request, written};
use crate::{VectorcraftApp, background};

include!("../../../ui-egui/src/tests/support/tests/close_waits.rs");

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
        let ctx = app.ui_ctx().clone().unwrap();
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
    let ctx = app.ui_ctx().clone().unwrap();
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

/// Close Others waits for the files of the documents it closes. It closes the documents that were open when it was asked
/// for: one opened while it waits stays open and in front.
#[test]
fn close_others_goes_on_once_the_files_are_written() {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let kept = app.session.active().unwrap().uid;
    let r = at_once(&mut app, &gate, |app| {
        let r = app.run("file.closeOthers", json!({})).unwrap();
        frame(app);
        r
    });
    assert_eq!(r, json!({"pending": "saving"}));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let opened = app.session.active().unwrap().uid;
    assert_eq!(uids(&app), [saving, kept, opened]);
    release(&mut app, &gate);
    assert_eq!(uids(&app), [kept, opened]);
    assert_eq!(app.session.active().unwrap().uid, opened);
    assert_eq!((written(&files), listed(&app)), (vec![A.to_owned()], vec![saving]));
}

/// Close to the Right does not wait for the file of a document it leaves open.
#[test]
fn close_to_the_right_closes_at_once_beside_a_document_that_is_saved() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let r = at_once(&mut app, &gate, |app| app.run("file.closeToTheRight", json!({"index": 0})).unwrap());
    assert_eq!(r, json!({"closed": 1}));
    assert_eq!(uids(&app), [saving]);
    gate.open();
}

/// A saved step's close of a document that a person's waiting Close Others closes too is theirs: the document can be
/// reopened.
#[test]
fn a_saved_steps_close_counts_for_a_close_others_that_waits() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let other = app.session.active().unwrap().uid;
    let saving = start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let kept = app.session.active().unwrap().uid;
    assert_eq!(app.run("file.closeOthers", json!({})).unwrap(), json!({"pending": "saving"}));
    app.replay("file.close", json!({"index": 0})).unwrap();
    assert_eq!((uids(&app), listed(&app)), (vec![saving, kept], vec![other]));
    release(&mut app, &gate);
    assert_eq!(uids(&app), [kept]);
    let mut closed = listed(&app);
    closed.sort_unstable();
    let mut both = [other, saving];
    both.sort_unstable();
    assert_eq!(closed, both);
}

/// Cancel in the question about one document also gives up a waiting Close Others that would ask about it again.
#[test]
fn cancel_gives_up_a_waiting_close_others_that_would_ask_again() {
    let gate = Gate::default();
    let (mut app, _) = app(gate.clone());
    start_save(&mut app, A);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let open = uids(&app);
    assert_eq!(app.run("file.close", json!({"index": 1})).unwrap(), json!({"pending": "saveChanges"}));
    assert_eq!(app.run("file.closeOthers", json!({"index": 2})).unwrap(), json!({"pending": "saveChanges"}));
    answer(&mut app, CloseAnswer::Cancel);
    release(&mut app, &gate);
    assert_eq!(uids(&app), open);
    assert!(!asks_to_save(&app));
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
