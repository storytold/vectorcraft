//! History panel bookmarks (`history.addBookmark`, `history.editBookmark`, `history.removeBookmark`,
//! `history.bookmarks`): a name and a note on a state, kept through Undo and Redo, removed with
//! the state, and counted in the history's memory.

use serde_json::{Value, json};

use crate::history::Holds;
use crate::*;

include!("support/history_bookmarks.rs");

fn assert_histories_unchanged(s: &Session, before: &[History]) {
    assert_eq!(s.docs.len(), before.len());
    for (st, before) in s.docs.iter().zip(before) {
        let after = &st.history;
        for (after, before) in [(&after.undo, &before.undo), (&after.redo, &before.redo)] {
            assert_eq!(after.len(), before.len());
            for (after, before) in after.iter().zip(before) {
                assert!(std::sync::Arc::ptr_eq(&after.doc, &before.doc));
                assert_eq!(after.label, before.label);
            }
        }
        assert_eq!(after.step(), before.step());
        assert_eq!(after.next_bookmark, before.next_bookmark);
        assert_eq!(after.bookmarks().len(), before.bookmarks().len());
        for (after, before) in after.bookmarks().iter().zip(before.bookmarks()) {
            assert_eq!((after.id, &after.name, &after.note), (before.id, &before.name, &before.note));
            assert!(after.marks(&before.state().unwrap()));
        }
    }
}

#[test]
fn canceling_a_group_restores_the_bookmark_on_trimmed_parked_redo() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let instance = s.doc().unwrap().doc.symbol_edit.as_ref().and_then(|e| e.instance).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"id": instance.0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();

    let history = &mut s.doc_mut().unwrap().history;
    let budget = history.byte_budget;
    assert!(!history.symbol_edit_return.outer.as_ref().unwrap().redo.is_empty());
    // The existing history fits. The grouped edit puts it over budget.
    history.byte_budget = history.bytes();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let history = &s.doc().unwrap().history;
    assert!(history.symbol_edit_return.outer.as_ref().unwrap().redo.is_empty());
    assert!(history.bookmark(id).is_some(), "the open group can still restore the bookmarked step");

    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    s.doc_mut().unwrap().history.byte_budget = budget;
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

/// A dialog's preview leaves symbol editing, which lets the saved redo steps go until Cancel. A command that runs beside the
/// dialog and trims the history keeps the bookmark on one of those steps.
#[test]
fn a_command_beside_a_preview_that_left_symbol_editing_keeps_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.begin_interaction("Preview").unwrap();
    let interaction = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    (interaction.dialog, interaction.dialog_preview) = (true, true);
    let moved = json!({"command": "object.move", "params": {"dx": 10, "dy": 0}});
    s.preview("command.batch", &json!({"commands": [moved, {"command": "symbol.exitEditing", "params": {}}]})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());

    // A new budget makes the command trim the history.
    s.history_budget += 1;
    s.execute("select.none", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.interaction.is_some(), "the dialog's preview goes on");
    assert!(st.history.held_preview_return.is_none(), "the preview has its return back");

    s.cancel_interaction().unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

#[test]
fn the_shared_history_budget_discards_the_saved_redo_bookmark_when_it_trims_symbol_edit_entry() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    for _ in 0..History::MIN_STEPS {
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    }
    assert!(s.doc().unwrap().history.bookmark(id).is_some());

    s.history_budget = 0;
    s.trim_histories();

    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_some());
    assert_eq!(st.history.undo.len(), History::MIN_STEPS, "the budget keeps the last steps");
    assert!(st.history.undo.iter().all(|e| e.doc.symbol_edit.is_some()));
    assert!(st.history.bookmark(id).is_none());
}

#[test]
fn trimming_symbol_edit_entry_counts_the_saved_redo_bookmark_toward_the_shared_budget() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let first_kept = s.doc().unwrap().history.undo.len();
    for _ in 0..=History::MIN_STEPS {
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    }

    let h = &s.doc().unwrap().history;
    assert!(h.bookmark(id).is_some());
    let kept = &h.undo[first_kept..];
    assert_eq!(kept.len(), History::MIN_STEPS + 1);
    let first_kept_doc = kept[0].doc.clone();
    s.history_budget = kept.iter().map(|e| e.bytes).sum();
    s.trim_histories();

    let h = &s.doc().unwrap().history;
    assert!(std::sync::Arc::ptr_eq(&h.undo[0].doc, &first_kept_doc));
    assert!(h.bookmark(id).is_none());
    assert_eq!(h.bytes(), s.history_budget);
}

#[test]
fn pruning_a_saved_redo_bookmark_after_undo_trimming_preserves_another_documents_redo() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    for _ in 0..History::MIN_STEPS {
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    }

    let redo_steps = History::MIN_STEPS + 1;
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    for i in 0..redo_steps {
        s.execute("shape.rectangle", &json!({"x": i * 10, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    for _ in 0..redo_steps {
        s.execute("edit.undo", &json!({})).unwrap();
    }

    let symbol_history = &s.docs[0].history;
    assert!(symbol_history.bookmark(id).is_some());
    assert_eq!(s.docs[1].history.redo.len(), redo_steps);
    let kept_undo_bytes = symbol_history.undo.iter().rev().take(History::MIN_STEPS).map(|e| e.bytes).sum::<usize>();
    s.history_budget = kept_undo_bytes + s.docs[1].history.bytes();
    s.trim_histories();

    assert_eq!(s.docs[0].history.undo.len(), History::MIN_STEPS);
    assert!(s.docs[0].history.bookmark(id).is_none());
    assert_eq!(s.docs[1].history.redo.len(), redo_steps);
}

#[test]
fn releasing_a_held_branch_drops_the_redo_bookmark_before_trimming() {
    let steps = History::MIN_STEPS + 1;
    let run = |with_bookmark: bool, budget: Option<usize>| {
        let mut s = session_with_steps(steps);
        s.execute("edit.undo", &json!({})).unwrap();
        let bookmark = with_bookmark.then(|| add(&mut s, json!({"index": steps, "name": "Redo state"})));
        let h = &mut s.doc_mut().unwrap().history;
        if let Some(budget) = budget {
            h.byte_budget = budget;
        }
        let mark = h.mark();

        // Run the shape as a nested command, as perspective drawing does.
        s.depth += 1;
        s.execute_step("shape.rectangle", &json!({"x": 100, "y": 100, "width": 5, "height": 5})).unwrap();
        s.depth -= 1;
        let st = s.doc_mut().unwrap();
        let h = &mut st.history;
        assert_eq!(h.set_aside.as_ref().unwrap().len(), 1);
        assert!(h.redo.is_empty());
        if let Some(id) = bookmark {
            assert!(h.bookmark(id).unwrap().marks(&h.set_aside.as_ref().unwrap()[0].doc));
            assert!(h.bytes() > budget.unwrap());
        }

        h.release(&mark, Holds::new(&st.doc, st.interaction.as_ref(), st.undo_group.as_ref()));
        (h.undo.len(), h.bytes(), h.bookmarks().len())
    };

    let (control_steps, control_bytes, _) = run(false, None);
    assert_eq!(control_steps, steps);
    let budget = control_bytes + BOOKMARK_THUMBNAIL_BYTES / 2;
    let (kept, bytes, bookmarks) = run(true, Some(budget));
    assert_eq!(kept, control_steps);
    assert_eq!(bookmarks, 0);
    assert!(bytes <= budget);
}

#[test]
fn a_bookmark_follows_a_document_replacement_after_trimming_undo() {
    let [oldest, previous, before] = [100.0, 110.0, 120.0].map(|width| Arc::new(Document::new(width, 100.0)));
    let selection = Arc::new(Selection::default());
    let mut history = History { limit: 2, ..History::default() };
    history.undo.push(HistoryEntry::kept("First".into(), oldest, selection.clone(), &previous));
    history.undo.push(HistoryEntry::kept("Second".into(), previous, selection, &before));
    let id = history.add_bookmark(&before, "Now".into(), String::new());
    history.remember_current(&before);

    for limit in [1, 0] {
        let mut history = history.clone();
        history.limit = limit;
        history.trim(Holds::new(&before, None, None));
        assert_eq!(history.undo.len(), limit);

        let mut now = before.clone();
        Arc::make_mut(&mut now).metadata.modified = Some(1_900_000_000);
        history.follow_current(&now);
        let bookmark = history.bookmark(id).unwrap();
        assert!(bookmark.marks(&now));
        assert!(!bookmark.marks(&before));
    }
}

#[test]
fn an_undo_group_in_another_document_prevents_bookmark_adds_and_edits() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({"name": "Kept"}));
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert!(s.doc().unwrap().undo_group.is_none());
    assert!(s.docs[1].undo_group.is_some());

    let before: Vec<_> = s.docs.iter().map(|d| d.history.clone()).collect();
    for (cmd, params) in [
        ("history.addBookmark", json!({"index": 0})),
        ("history.editBookmark", json!({"id": id, "note": "A longer note"})),
        ("history.editBookmark", json!({"id": id, "name": "Kept"})),
        ("history.editBookmark", json!({"id": id})),
    ] {
        let error = s.execute(cmd, &params).unwrap_err();
        assert!(error.to_string().contains(cmd::bookmarks::CHANGE_BLOCKED), "{error}");
        assert_histories_unchanged(&s, &before);
    }
}

#[test]
fn a_script_waiting_for_a_dialog_prevents_bookmark_adds_and_edits() {
    let mut s = session_with_steps(2);
    s.execute("edit.undo", &json!({})).unwrap();
    let id = add(&mut s, json!({"name": "Kept"}));
    s.script_frames = true;
    let run = s.execute("script.run", &json!({"source": "confirm('Continue?');", "name": "bookmarks.js"})).unwrap();
    assert_eq!(run["running"], true);
    assert!(s.script_pump().is_none());
    assert!(s.script_dialog().is_some());
    assert!(s.script_running());
    assert!(!s.script_in_run);

    let before = [s.doc().unwrap().history.clone()];
    for (cmd, params) in [("history.addBookmark", json!({"index": 0})), ("history.editBookmark", json!({"id": id, "note": "A longer note"}))] {
        let error = s.execute(cmd, &params).unwrap_err();
        assert!(error.to_string().contains(cmd::bookmarks::CHANGE_BLOCKED), "{error}");
        assert_histories_unchanged(&s, &before);
    }
    assert!(s.script_abandon());
}

#[test]
fn a_bookmark_added_near_the_shared_budget_trims_the_oldest_step() {
    let mut s = session_with_steps(12);
    let bytes = s.doc().unwrap().history.bytes();
    s.history_budget = bytes + BOOKMARK_THUMBNAIL_BYTES / 2;
    s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), 12, "within the budget");
    let r = s.execute("history.addBookmark", &json!({ "index": 12, "name": "Now" })).unwrap();
    let h = &s.doc().unwrap().history;
    // The steps are small next to the bookmark's picture: they go down to the last few kept.
    assert_eq!(h.undo.len(), History::MIN_STEPS, "the bookmark's memory took the old steps");
    assert_eq!(h.bookmarks().len(), 1, "the new bookmark stays");
    assert_eq!(r["index"], json!(History::MIN_STEPS), "its row after the old steps went");

    // An add on the furthest redo state would trim undo steps in both documents first.
    let extra = History::MIN_STEPS + 1;
    let mut s = session_with_steps(extra);
    add(&mut s, json!({"name": "First document", "note": "Keep this"}));
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    for i in 0..2 * extra {
        s.execute("shape.rectangle", &json!({"x": i * 10, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    for _ in 0..extra {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    add(&mut s, json!({"name": "Second document", "note": "Keep this too"}));
    assert!(s.docs.iter().map(|d| d.history.undo[0].bytes).sum::<usize>() < BOOKMARK_THUMBNAIL_BYTES);
    s.history_budget = s.docs.iter().map(|d| d.history.bytes()).sum();
    let before: Vec<_> = s.docs.iter().map(|d| d.history.clone()).collect();
    let error = s.execute("history.addBookmark", &json!({"index": 2 * extra})).unwrap_err();
    assert!(error.to_string().contains("memory budget"));
    assert_histories_unchanged(&s, &before);
}

#[test]
fn editing_a_bookmark_that_would_lose_its_state_preserves_the_history() {
    let mut s = session_with_steps(History::MIN_STEPS + 1);
    let id = add(&mut s, json!({"index": 0, "name": "Original", "note": "Keep this"}));
    add(&mut s, json!({"name": "Current"}));
    s.history_budget = s.doc().unwrap().history.bytes();
    let before = [s.doc().unwrap().history.clone()];
    let note = "x".repeat(cmd::bookmarks::MAX_NOTE_CHARS);
    let error = s.execute("history.editBookmark", &json!({"id": id, "name": "Renamed", "note": note})).unwrap_err();
    assert!(error.to_string().contains("memory budget"));
    assert_histories_unchanged(&s, &before);
}

#[test]
fn scripts_and_plug_ins_cannot_run_the_bookmark_commands() {
    for id in ["history.addBookmark", "history.editBookmark", "history.removeBookmark", "history.bookmarks"] {
        assert!(script::refused_to_scripts(id), "{id}");
        let Some(spec) = cmd::find_command(id) else { panic!("no command {id}") };
        assert!(cmd::plugin_call::denied(spec).is_some(), "{id}");
    }
}

#[test]
fn discarded_batches_refuse_bookmark_changes_before_ending_an_open_preview() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({"name": "Kept", "note": "Original"}));
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let shown = s.doc().unwrap().doc.clone();
    let interaction = s.doc().unwrap().interaction.as_ref().unwrap().id;
    let before = vec![s.doc().unwrap().history.clone()];
    let clipboard = s.clipboard.clone();
    let start = s.journal.len();
    let mut refused = |batch: Value, command: &str| {
        let error = s.execute("command.batch", &batch).unwrap_err();
        assert!(error.to_string().contains(command), "{error}");
        assert_histories_unchanged(&s, &before);
        let st = s.doc().unwrap();
        assert_eq!(st.interaction.as_ref().unwrap().id, interaction);
        assert!(std::sync::Arc::ptr_eq(&st.doc, &shown));
        assert_eq!(s.journal.len(), start);
        assert!(s.clipboard == clipboard);
    };
    let copy = json!({"command": "edit.copy", "params": {}});
    let mut check = |command: &str, params: Value| {
        let change = json!({"command": command, "params": params});
        refused(json!({"discard": true, "commands": [copy, change]}), command);
        refused(json!({"discard": true, "commands": [copy], "preview": change}), command);
        let preview = json!({"command": "command.batch", "params": {"commands": [copy, change]}});
        refused(json!({"discard": true, "commands": [copy], "preview": preview}), command);
    };
    check("history.addBookmark", json!({"index": 0}));
    check("history.editBookmark", json!({"id": id, "name": "Changed"}));
    check("history.removeBookmark", json!({"id": id}));
}
