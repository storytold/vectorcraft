//! The journal replays to the same document whenever it runs: values a command takes from the
//! clock (File ▸ New's created date, a save's modified date) are recorded in its entry, and left out
//! of recorded actions.

use serde_json::json;

use crate::*;

include!("support/journal.rs");

/// Runs `p` as a `command.batch` whose `view.capsLock` step panics, and checks that the panic is returned as an
/// internal error.
fn panic_in_batch(s: &mut Session, p: &serde_json::Value) {
    crate::cmd::PANIC_IN.set(Some("view.capsLock"));
    let e = s.execute("command.batch", p).unwrap_err();
    assert!(matches!(&e, EngineError::Internal { msg, .. } if msg == "view.capsLock panicked"), "{e}");
}

/// A step that panics rolls the batch back as a failed step does: the documents its steps opened are closed, the ones
/// they closed are back, the clipboard holds what it held, and the batch is over, so the next one is one undo step.
#[test]
fn a_panic_in_a_batch_rolls_it_back_and_ends_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    let (before, active, journal, next) = (documents(&s), s.active_index(), s.journal.len(), s.peek_untitled());
    let steps = json!([
        rect_step(10),
        {"command": "edit.copy", "params": {}},
        {"command": "file.close", "params": {}},
        {"command": "file.new", "params": {}},
        rect_step(50),
        {"command": "view.capsLock", "params": {"on": true}},
    ]);
    panic_in_batch(&mut s, &json!({ "commands": steps }));
    assert!(s.batch_stash.is_none(), "no batch is running");
    assert_eq!(documents(&s), before);
    assert_eq!(s.active_index(), active);
    assert!(s.clipboard.nodes.is_empty(), "the step's copy is gone");
    assert_eq!(s.journal.len(), journal, "the batch isn't journaled");
    assert_eq!(s.peek_untitled(), next, "the next new document keeps its name");
    assert!(s.documents().iter().all(|d| d.interaction.is_none()));

    s.execute("command.batch", &json!({"label": "After", "commands": [rect_step(10), rect_step(40)]})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.last().map(|h| h.label.as_str()), Some("After"));
    assert_eq!(st.history.undo.len(), 2, "the ellipse and the batch");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(documents(&s), before);
}

/// The preview or a step of a batch with `discard: true` panics: the document, the clipboard and the journal go back, and
/// the session is no longer previewing, so the next batch is an undo step and is journaled.
#[test]
fn a_panic_in_a_discarding_batch_ends_its_preview() {
    let caps = json!({"command": "view.capsLock", "params": {"on": true}});
    for (preview, steps) in [(caps.clone(), json!([rect_step(10)])), (rect_step(10), json!([{"command": "edit.copy"}, caps]))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"created": null})).unwrap();
        let (before, journal) = (documents(&s), s.journal.len());
        panic_in_batch(&mut s, &json!({"discard": true, "preview": preview, "commands": steps}));
        assert_eq!(documents(&s), before);
        assert!(s.clipboard.nodes.is_empty());
        assert!(!s.previewing && s.doc().unwrap().interaction.is_none(), "the preview is over");
        assert_eq!(s.journal.len(), journal);

        s.execute("command.batch", &json!({"commands": [rect_step(30)]})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        assert_eq!(s.journal.len(), journal + 1);
    }
}

/// A command that runs a batch can catch its panic and go on: the session is back at the depth the batch ran at, the
/// notes for the command's journal entry are back, and a step's restored selection and its selection commands for a
/// document switch are over.
#[test]
fn a_panic_in_a_nested_batch_leaves_the_session_as_the_caller_had_it() {
    let left = [("file.new", json!({})), ("select.set", json!({"ids": []}))].map(|(id, params)| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"created": null})).unwrap();
        (s.depth, s.note_depth) = (1, 1);
        s.note_journal("noted", json!(true));
        crate::cmd::PANIC_IN.set(Some(id));
        let step = json!({"command": id, "params": params, "restoredSelection": id == "select.set"});
        let panicked = crate::guard::catch_panic(|| s.execute("command.batch", &json!({"commands": [step]})));
        assert!(panicked.is_err(), "{id}");
        assert_eq!((s.journal_note.contains_key("noted"), s.note_depth), (true, 1), "{id}");
        (s.depth, s.batch_stash.is_some(), s.batch_step_prefix.is_some(), s.restoring_selection)
    });
    // The batch command itself ran one level below its caller.
    assert_eq!(left, [(2, false, false, false); 2]);
}

/// A batch replayed only for the files it writes puts back the preferences when a step panics.
#[test]
fn a_panic_in_an_output_only_replay_puts_back_the_preferences() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let before = s.prefs.keyboard_increment;
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "keyboardIncrement", "value": before + 4.0}},
        {"command": "view.capsLock", "params": {"on": true}},
    ]);
    crate::cmd::PANIC_IN.set(Some("view.capsLock"));
    let batch = json!({"commands": steps, "discardedPreview": true, "previewOutputOnly": true});
    assert!(matches!(s.replay("command.batch", &batch), Err(EngineError::Internal { .. })));
    assert_eq!(s.prefs.keyboard_increment, before);
}

/// A batch that fails or panics after a step drew advances `rollbacks`, as the object's ID is free again; one whose steps
/// left the document as it was keeps the count.
#[test]
fn a_failed_batch_advances_rollbacks_only_when_its_steps_changed_the_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    for panics in [false, true] {
        for draws in [false, true] {
            let mut steps = if draws { vec![rect_step(10)] } else { vec![] };
            steps.push(json!({"command": if panics { "view.capsLock" } else { "no.such.command" }, "params": {}}));
            let batch = json!({ "commands": steps });
            let rollbacks = s.doc().unwrap().rollbacks;
            if panics {
                panic_in_batch(&mut s, &batch);
            } else {
                assert!(s.execute("command.batch", &batch).is_err());
            }
            assert_eq!(s.doc().unwrap().rollbacks > rollbacks, draws, "panics: {panics}");
        }
    }
    // A document a step drew in and the next one closed is back with the count advanced too.
    let rollbacks = s.doc().unwrap().rollbacks;
    let steps = json!([rect_step(10), {"command": "file.close", "params": {}}, {"command": "no.such.command"}]);
    assert!(s.execute("command.batch", &json!({ "commands": steps })).is_err());
    assert!(s.doc().unwrap().rollbacks > rollbacks, "the closed document");
}

/// A batch whose step cancels an undo group and whose next step fails or panics gives back the group with its journal
/// entries: the ones the cancel drops, and the batch shared with another document that it rewrites. A recording is held
/// from the entry it started at. The group can then end either way, and the journal replays to the same documents.
#[test]
fn a_failed_batch_gives_back_the_journal_entries_of_the_undo_group_its_step_canceled() {
    for panics in [false, true] {
        for cancel in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"created": null})).unwrap();
            s.execute("file.new", &json!({"created": null})).unwrap();
            s.execute("edit.undoGroup.begin", &json!({})).unwrap();
            s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
            let shared = json!([rect_step(40), {"command": "document.activate", "params": {"index": 0}}, rect_step(70)]);
            s.execute("command.batch", &json!({ "commands": shared })).unwrap();
            s.execute("document.activate", &json!({"index": 1})).unwrap();
            let held = s.journal.len() - 1;
            s.journal.hold(Some(held));
            let (before, journal, rewrites) = (documents(&s), s.journal.clone(), s.journal.rewrites());

            let end = json!({"command": "edit.undoGroup.end", "params": {"cancel": true}});
            if panics {
                panic_in_batch(&mut s, &json!({"commands": [end, {"command": "view.capsLock", "params": {"on": true}}]}));
            } else {
                assert!(s.execute("command.batch", &json!({"commands": [end, {"command": "no.such.command"}]})).is_err());
            }
            assert_eq!(documents(&s), before, "panics: {panics}");
            assert_eq!(s.journal, journal, "panics: {panics}");
            assert_eq!(s.journal.held(), Some(held), "panics: {panics}");
            assert!(s.journal.rewrites() > rewrites, "a reader of the journal sees that it changed");
            assert_eq!(documents(&replayed(&s)), before, "panics: {panics}");

            s.execute("edit.undoGroup.end", &json!({ "cancel": cancel })).unwrap();
            assert_eq!(documents(&s) == before, !cancel);
            assert_eq!(documents(&replayed(&s)), documents(&s), "panics: {panics}, cancel: {cancel}");
        }
    }
}

/// An undo group that a failed batch began and canceled itself stays gone, and the journal is as it was.
#[test]
fn a_failed_batch_leaves_no_undo_group_that_its_own_steps_began_and_canceled() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let (before, journal) = (documents(&s), s.journal.clone());
    let end = json!({"command": "edit.undoGroup.end", "params": {"cancel": true}});
    let steps = json!([{"command": "edit.undoGroup.begin"}, rect_step(10), end, {"command": "no.such.command"}]);
    assert!(s.execute("command.batch", &json!({ "commands": steps })).is_err());
    assert_eq!(documents(&s), before);
    assert_eq!(s.journal, journal);
    assert!(s.doc().unwrap().undo_group.is_none() && s.explicit_undo_group.is_none());
}

/// Undo and leaving an empty text free the node IDs of what they take back, and a later undo of another step frees none.
#[test]
fn a_freed_node_id_is_told_apart_from_a_kept_one() {
    for (command, params, take_back) in [
        ("shape.rectangle", rect_step(60)["params"].clone(), "edit.undo"),
        ("text.create", json!({"x": 10, "y": 40, "text": ""}), "text.discardEmpty"),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let made = |s: &mut Session, command: &str, params: &serde_json::Value| NodeId(s.execute(command, params).unwrap()["id"].as_u64().unwrap());
        let kept = made(&mut s, "shape.rectangle", &rect_step(10)["params"]);
        let freed = made(&mut s, command, &params);
        let before = s.doc().unwrap().id_frees();
        let args = if take_back == "edit.undo" { json!({}) } else { json!({"id": freed.0}) };
        s.execute(take_back, &args).unwrap();
        // Another object has the ID now.
        assert_eq!(made(&mut s, "shape.rectangle", &rect_step(60)["params"]), freed, "{take_back}");
        let st = s.doc().unwrap();
        assert!(st.id_freed_since(freed, before), "{take_back}");
        assert!(!st.id_freed_since(kept, before), "{take_back}");

        let before = st.id_frees();
        s.execute("object.setProps", &json!({"ids": [freed.0], "opacity": 40})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!s.doc().unwrap().id_freed_since(freed, before), "{take_back}: the object is older than the undone step");
    }
}

#[test]
fn undo_counts_each_allocator_rewind_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let before = s.doc().unwrap().id_frees();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().id_frees(), before + 1);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().id_frees(), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().id_frees(), before + 2);
}

/// A command that panics after changing a document advances that document's `rollbacks` when the document is put
/// back; one that panics before changing it leaves the count as it is.
#[test]
fn a_panicking_command_advances_rollbacks_only_when_it_changed_the_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = NodeId(s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap()["id"].as_u64().unwrap());
    for changed in [false, true] {
        let rollbacks = s.doc().unwrap().rollbacks;
        let r = s.run_guarded("test.panic", |s| {
            if changed {
                let st = s.doc_mut()?;
                std::sync::Arc::make_mut(&mut st.doc).remove(a)?;
            }
            s.run_nested(|_| panic!("boom"))
        });
        assert!(matches!(r, Err(EngineError::Internal { .. })), "the panic is returned as an internal error");
        if changed {
            assert!(s.doc().unwrap().rollbacks > rollbacks, "putting back the changed document advances the rollback count");
        } else {
            assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "a panic before any change keeps the rollback count");
        }
    }
}

/// A command run during a tool interaction sets the preview aside and can reuse the node IDs the
/// preview allocated, so it advances `rollbacks`; with no IDs allocated by the preview it does not.
#[test]
fn a_command_outside_a_tool_interaction_advances_rollbacks_only_when_the_preview_allocated_ids() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.begin_interaction("Rectangle").unwrap();
    // A tool interaction routes the command through outside_interaction.
    s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
    let preview_id = s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap()["id"].clone();
    let rollbacks = s.doc().unwrap().rollbacks;
    let command_id = s.execute("shape.rectangle", &rect_step(30)["params"]).unwrap()["id"].clone();
    assert_eq!(command_id, preview_id, "a command outside a tool interaction reuses the rectangle preview's node ID");
    assert_eq!(s.doc().unwrap().rollbacks, rollbacks + 1, "setting aside a preview that allocated IDs advances the rollback count");
    s.cancel_interaction().unwrap();

    for previewed in [true, false] {
        s.begin_interaction("Rectangle").unwrap();
        s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
        if previewed {
            s.preview("select.none", &json!({})).unwrap();
        }
        let rollbacks = s.doc().unwrap().rollbacks;
        s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
        assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "a command with no preview IDs keeps the rollback count, previewed: {previewed}");
        s.cancel_interaction().unwrap();
    }
}

/// Unsupported commands must be refused before rollback or execution, with the original scope
/// still usable. An accepted replay may be rejected by its caller without losing the original edit.
#[test]
fn paint_scope_replay_keeps_its_checkpoint_on_refusal() {
    for scenario in ["unsupported", "rejected", "elsewhere"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let original = s.doc().unwrap().doc.clone();
        let scope = s.begin_undo_scope().unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        let command = if scenario == "unsupported" { "object.move" } else { "paint.setFill" };
        let params = if scenario == "unsupported" { json!({"dx": 7, "dy": 0}) } else { json!({"color": "#ff0000"}) };
        s.execute(command, &params).unwrap();
        let entry = s.journal.last().unwrap().clone();
        let edited = s.doc().unwrap().doc.clone();
        let journal = s.journal.clone();
        let history = format!("{:?}", s.doc().unwrap().history);
        if scenario == "elsewhere" {
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        }
        let journal = if scenario == "elsewhere" { s.journal.clone() } else { journal };
        let mut checked = false;
        assert!(!s.replay_paint_scope(scope.clone(), &[entry], |_, _, _| {
            checked = true;
            false
        }));
        assert_eq!(checked, scenario == "rejected", "unsupported commands and other documents are refused before execution");
        if scenario == "elsewhere" {
            assert_eq!(s.active, Some(1), "the replay does not switch documents");
            s.set_active(0);
        }
        assert_eq!(s.doc().unwrap().doc, edited, "a refused split retains all edits");
        assert_eq!(s.journal, journal, "no attempted replay stays journaled");
        assert_eq!(format!("{:?}", s.doc().unwrap().history), history, "both history stacks survive");
        s.end_undo_scope(scope, true);
        assert_eq!(s.doc().unwrap().doc, original, "the restored scope can still cancel");
    }
}
