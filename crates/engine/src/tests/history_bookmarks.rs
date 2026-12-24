//! History panel bookmarks (`history.addBookmark`, `history.editBookmark`, `history.removeBookmark`,
//! `history.bookmarks`): a name and a note on a state, kept through Undo and Redo, removed with
//! the state, and counted in the history's memory.

use serde_json::{Value, json};

use crate::history::Holds;
use crate::*;

/// A new document with `n` rectangles drawn, one step each.
fn session_with_steps(n: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    for i in 0..n {
        s.execute("shape.rectangle", &json!({"x": i * 10, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    s
}

/// `history.bookmarks`' list as (index, name, note).
fn listed(s: &mut Session) -> Vec<(u64, String, String)> {
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    r["bookmarks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| (b["index"].as_u64().unwrap(), b["name"].as_str().unwrap().to_owned(), b["note"].as_str().unwrap().to_owned()))
        .collect()
}

fn add(s: &mut Session, p: Value) -> u64 {
    s.execute("history.addBookmark", &p).unwrap()["id"].as_u64().unwrap()
}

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
fn a_bookmark_names_its_state_and_stays_on_it_through_undo_and_redo() {
    let mut s = session_with_steps(3);
    let id = add(&mut s, json!({ "index": 2, "note": " before the third " }));
    assert_eq!(listed(&mut s), [(2, "Rectangle".to_owned(), " before the third ".to_owned())], "the step's name, the note as entered");
    let current = add(&mut s, json!({ "name": "  Done  " }));
    assert_ne!(id, current);
    assert_eq!(listed(&mut s)[1], (3, "Done".to_owned(), String::new()), "the current state, the name trimmed");
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(listed(&mut s).iter().map(|b| b.0).collect::<Vec<_>>(), [2, 3], "undone states keep their rows");
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(listed(&mut s).iter().map(|b| b.0).collect::<Vec<_>>(), [2, 3]);
    let st = s.doc().unwrap();
    let doc = st.doc.clone();
    assert_eq!(st.history.bookmark_at(&doc, 2).map(|b| b.id), Some(id), "the current state is the bookmarked one");
    assert_eq!(s.doc().unwrap().history.undo.len(), 2, "bookmarks are not undo steps");
}

fn enter_symbol_editing_with_a_bookmarked_redo() -> (Session, u64) {
    let mut s = session_with_steps(1);
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let redo_row = s.doc().unwrap().history.undo.len() + 1;
    let bookmark = add(&mut s, json!({"index": redo_row, "name": "Rectangle"}));
    s.execute("symbol.edit", &json!({"id": instance["id"]})).unwrap();
    assert!(s.doc().unwrap().history.redo.is_empty());
    (s, bookmark)
}

#[test]
fn leaving_symbol_editing_without_a_change_restores_the_edited_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    assert!(listed(&mut s).is_empty());
    let edited = s.execute("history.editBookmark", &json!({"id": id, "note": "Saved for later"})).unwrap();
    assert_eq!(edited["changed"], json!(true));
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
    assert_eq!(r["bookmarks"][0]["note"], json!("Saved for later"));

    s.execute("edit.redo", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn undo_and_redo_of_symbol_edit_entry_preserve_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

/// Entering again after undoing the entry, then leaving without a change, keeps the bookmark on
/// the redo step the first entry saved: redoing that entry and leaving it gives the step back.
#[test]
fn entering_again_after_undoing_the_entry_keeps_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let instance = s.doc().unwrap().doc.symbol_edit.as_ref().and_then(|e| e.instance).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"id": instance.0})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

#[test]
fn trimming_parked_redo_removes_its_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let instance = s.doc().unwrap().doc.symbol_edit.as_ref().and_then(|e| e.instance).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"id": instance.0})).unwrap();

    let st = s.doc_mut().unwrap();
    assert!(st.history.bookmark(id).is_some());
    let undo_len = st.history.undo.len();
    st.history.byte_budget = st.history.undo.iter().chain(&st.history.redo).map(|e| e.bytes).sum();
    st.trim_history();

    assert_eq!(st.history.undo.len(), undo_len);
    assert!(st.history.bookmark(id).is_none());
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

#[test]
fn canceling_a_group_keeps_the_rebound_return_for_the_first_symbol_entry() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let instance = s.doc().unwrap().doc.symbol_edit.as_ref().and_then(|e| e.instance).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"id": instance.0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    let spacing = s.prefs.gridline_every + 10.0;
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": spacing}})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();

    s.execute("symbol.exitEditing", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    assert_eq!(s.doc().unwrap().history.redo.len(), 1);
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

#[test]
fn undo_and_redo_of_symbol_edit_entry_after_a_grid_change_preserve_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let spacing = s.prefs.gridline_every + 10.0;
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": spacing}})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().history.bookmark(id).is_some());

    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

#[test]
fn changing_the_grid_during_the_second_symbol_entry_preserves_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let instance = s.doc().unwrap().doc.symbol_edit.as_ref().and_then(|e| e.instance).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"id": instance.0})).unwrap();
    let spacing = s.prefs.gridline_every + 10.0;
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": spacing}})).unwrap();

    s.execute("symbol.exitEditing", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    assert_eq!(s.doc().unwrap().history.redo.len(), 1);
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

/// Adding a bookmark after a perspective grid toggle keeps the redo saved by symbol editing.
#[test]
fn bookmarking_after_a_grid_toggle_preserves_the_redo_saved_by_symbol_editing() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("perspective.grid.show", &json!({})).unwrap();
    let current = add(&mut s, json!({"name": "Before editing"}));
    assert!(s.doc().unwrap().history.bookmark(id).is_some());

    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
    assert_eq!(r["bookmarks"][1]["id"], json!(current));
    assert_eq!(r["bookmarks"][1]["index"], r["current"]);
}

/// Trimming an undo step during a group keeps the bookmark that canceling the group can restore.
#[test]
fn canceling_a_group_at_the_history_state_limit_preserves_the_redo_saved_by_symbol_editing() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc_mut().unwrap();
    st.history.limit = st.history.undo.len();
    let oldest = st.history.undo.first().unwrap().serial();

    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 10, "height": 10})).unwrap();
    let st = s.doc().unwrap();
    assert_ne!(st.history.undo.first().unwrap().serial(), oldest, "the oldest step was trimmed");
    assert!(st.history.redo.is_empty());
    assert!(st.history.bookmark(id).is_some());

    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

#[test]
fn the_history_state_limit_discards_the_saved_redo_bookmark_when_it_trims_symbol_edit_entry() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.execute("prefs.set", &json!({"key": "historyStates", "value": 5})).unwrap();
    assert!(s.doc().unwrap().history.bookmark(id).is_some());

    for _ in 0..5 {
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    }

    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_some());
    assert_eq!(st.history.undo.len(), 5, "the limit keeps five steps");
    assert!(st.history.undo.iter().all(|e| e.doc.symbol_edit.is_some()));
    assert!(st.history.bookmark(id).is_none());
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
fn drawing_after_undoing_symbol_edit_entry_discards_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none());
    assert!(st.history.redo.iter().any(|e| e.doc.symbol_edit.is_some()));
    assert!(st.history.bookmark(id).is_some());

    s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 10, "height": 10})).unwrap();
    let st = s.doc().unwrap();
    let h = &st.history;
    assert!(st.doc.symbol_edit.is_none());
    assert!(h.undo.iter().chain(&h.redo).all(|e| e.doc.symbol_edit.is_none()));
    assert!(h.bookmark(id).is_none());
    assert_eq!(h.bytes(), h.undo.iter().chain(&h.redo).map(|e| e.bytes).sum::<usize>());
}

#[test]
fn canceling_deletion_of_the_symbol_editing_layer_preserves_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("layer.delete", &json!({"id": layer.0})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

/// An undo group that enters symbol editing and deletes the editing layer makes one step that no
/// longer enters the mode, so the redo bookmark that entering set aside goes.
#[test]
fn a_group_that_enters_and_leaves_symbol_editing_drops_the_saved_redo_bookmark() {
    let mut s = session_with_steps(1);
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let redo_row = s.doc().unwrap().history.undo.len() + 1;
    let id = add(&mut s, json!({"index": redo_row, "name": "Rectangle"}));
    let depth = s.doc().unwrap().history.undo.len();

    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"id": instance["id"]})).unwrap();
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    s.execute("layer.delete", &json!({"id": layer.0})).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();

    let st = s.doc().unwrap();
    let h = &st.history;
    assert!(st.doc.symbol_edit.is_none());
    assert_eq!(h.undo.len(), depth + 1, "the group made one step");
    assert!(h.undo.iter().chain(&h.redo).all(|e| e.doc.symbol_edit.is_none()));
    assert!(h.bookmark(id).is_none());
    assert_eq!(h.bytes(), h.undo.iter().chain(&h.redo).map(|e| e.bytes).sum::<usize>());
}

/// Leaving symbol editing without a change restores the state from before it and keeps a grid
/// setting changed while editing; the state's bookmark stays on it.
#[test]
fn leaving_symbol_editing_unchanged_keeps_the_restored_states_bookmark_after_a_grid_change() {
    let mut s = session_with_steps(1);
    let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    let id = add(&mut s, json!({"name": "Before editing"}));
    s.execute("symbol.edit", &json!({"id": instance["id"]})).unwrap();
    let spacing = s.prefs.gridline_every + 10.0;
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": spacing}})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();

    assert_eq!(s.doc().unwrap().doc.grid.spacing, spacing);
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"].as_array().unwrap().len(), 1);
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn leaving_symbol_editing_after_a_change_discards_the_saved_redo_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert!(s.doc().unwrap().history.bookmark(id).is_some(), "the saved state keeps its bookmark while editing");

    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.history.redo.is_empty());
    assert!(st.history.bookmark(id).is_none());
}

#[test]
fn bookmarks_are_renamed_noted_and_removed_without_an_undo_step() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({}));
    let revision = s.doc().unwrap().revision;
    let r = s.execute("history.editBookmark", &json!({ "id": id, "name": "Logo", "note": "first pass" })).unwrap();
    assert_eq!((r["changed"].as_bool(), r["name"].as_str(), r["note"].as_str()), (Some(true), Some("Logo"), Some("first pass")));
    let r = s.execute("history.editBookmark", &json!({ "id": id, "name": "Logo" })).unwrap();
    assert_eq!((r["changed"].as_bool(), r["note"].as_str()), (Some(false), Some("first pass")), "the note left out stays");
    s.execute("history.editBookmark", &json!({ "id": id, "note": "" })).unwrap();
    assert_eq!(listed(&mut s), [(1, "Logo".to_owned(), String::new())], "an empty note removes it");
    assert_eq!(s.execute("history.removeBookmark", &json!({ "id": id })).unwrap(), json!({ "removed": id }));
    assert!(listed(&mut s).is_empty());
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.revision), (1, revision), "no step, and the document is as it was");
}

#[test]
fn bad_bookmark_params_are_errors_that_change_nothing() {
    let mut s = session_with_steps(2);
    let id = add(&mut s, json!({ "index": 1, "name": "Kept" }));
    let long = "x".repeat(cmd::bookmarks::MAX_NAME_CHARS + 1);
    let long_note = "x".repeat(cmd::bookmarks::MAX_NOTE_CHARS + 1);
    let padded_note = format!(" {} ", "x".repeat(cmd::bookmarks::MAX_NOTE_CHARS));
    let refused = [
        ("history.addBookmark", json!({ "index": 9 })),
        ("history.addBookmark", json!({ "index": "1" })),
        ("history.addBookmark", json!({ "index": 0.5 })),
        ("history.addBookmark", json!({ "index": -1 })),
        ("history.addBookmark", json!({ "index": 1 })),
        ("history.addBookmark", json!({ "name": "   " })),
        ("history.addBookmark", json!({ "name": 5 })),
        ("history.addBookmark", json!({ "name": null })),
        ("history.addBookmark", json!({ "note": null })),
        ("history.addBookmark", json!({ "name": long })),
        ("history.addBookmark", json!({ "note": false })),
        ("history.addBookmark", json!({ "note": long_note })),
        ("history.addBookmark", json!({ "note": padded_note })),
        ("history.editBookmark", json!({ "id": id + 1, "name": "X" })),
        ("history.editBookmark", json!({ "id": id, "name": "" })),
        ("history.editBookmark", json!({ "id": id, "name": null })),
        ("history.editBookmark", json!({ "id": id, "note": null })),
        ("history.editBookmark", json!({ "id": id, "note": 1 })),
        ("history.editBookmark", json!({ "id": id, "note": padded_note })),
        ("history.editBookmark", json!({ "name": "X" })),
        ("history.removeBookmark", json!({ "id": id + 1 })),
        ("history.removeBookmark", json!({ "id": -1 })),
    ];
    for (cmd, p) in refused {
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
    }
    assert_eq!(listed(&mut s), [(1, "Kept".to_owned(), String::new())]);
    assert_eq!(s.doc().unwrap().history.undo.len(), 2);
}

#[test]
fn bookmark_commands_refuse_params_that_are_not_an_object() {
    let mut s = session_with_steps(1);
    for cmd in ["history.addBookmark", "history.editBookmark", "history.removeBookmark", "history.bookmarks"] {
        for p in [json!([]), json!("Name"), json!(1), json!(true)] {
            let error = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(error.contains("params must be an object or null"), "{cmd} {p}: {error}");
        }
    }
    assert!(listed(&mut s).is_empty());
    s.execute("history.addBookmark", &Value::Null).unwrap();
    assert_eq!(s.execute("history.bookmarks", &Value::Null).unwrap()["bookmarks"].as_array().unwrap().len(), 1);
}

#[test]
fn canceling_a_second_symbol_edit_keeps_the_first_returns_bookmark() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let symbol = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().symbol.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().history.bookmark(id).is_some(), "the step that entered symbol editing can be redone");

    s.begin_undo_group();
    s.execute("symbol.edit", &json!({"name": symbol})).unwrap();
    s.end_undo_group(true);
    assert!(s.doc().unwrap().history.bookmark(id).is_some(), "the canceled edit did not end the first one");

    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(r["current"].as_u64().unwrap() + 1));
}

#[test]
fn deleting_the_symbol_editing_layer_keeps_the_saved_redo_bookmark_for_undo() {
    let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    s.execute("layer.delete", &json!({"ids": [layer.0]})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());
    assert!(s.doc().unwrap().history.bookmark(id).is_some(), "Undo goes back into symbol editing");

    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    assert!(s.doc().unwrap().history.bookmark(id).is_some());
}

#[test]
fn leaving_symbol_editing_at_the_byte_budget_drops_the_redo_bookmark_before_trimming() {
    // Deleting the symbol on the editing layer leaves the mode in the same step.
    for (leave, p) in [("symbol.exitEditing", json!({})), ("symbol.delete", json!({"name": "Box"}))] {
        let run = |budget: Option<usize>| {
            let (mut s, id) = enter_symbol_editing_with_a_bookmarked_redo();
            for dx in 0..History::MIN_STEPS {
                s.execute("object.move", &json!({"dx": dx + 1, "dy": 0})).unwrap();
            }
            if let Some(budget) = budget {
                s.doc_mut().unwrap().history.byte_budget = budget;
            }
            s.execute(leave, &p).unwrap();
            let h = &s.doc().unwrap().history;
            assert!(h.bookmark(id).is_none(), "{leave}");
            (h.undo.len(), h.bytes())
        };
        let (steps, bytes) = run(None);
        assert_eq!(run(Some(bytes + BOOKMARK_THUMBNAIL_BYTES / 2)), (steps, bytes), "{leave}");
    }
}

#[test]
fn a_new_edit_drops_the_bookmark_of_an_undone_symbol_edit_before_trimming() {
    let run = |budget: Option<usize>| {
        let mut s = session_with_steps(History::MIN_STEPS + 1);
        let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let redo_row = s.doc().unwrap().history.undo.len() + 1;
        let id = add(&mut s, json!({"index": redo_row}));
        s.execute("symbol.edit", &json!({"id": instance["id"]})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().history.bookmark(id).is_some());
        if let Some(budget) = budget {
            s.doc_mut().unwrap().history.byte_budget = budget;
        }
        s.execute("shape.rectangle", &json!({"x": 80, "y": 40, "width": 10, "height": 10})).unwrap();
        let h = &s.doc().unwrap().history;
        assert!(h.bookmark(id).is_none());
        (h.undo.len(), h.bytes())
    };
    let (steps, bytes) = run(None);
    assert_eq!(run(Some(bytes + BOOKMARK_THUMBNAIL_BYTES / 2)), (steps, bytes));
}

#[test]
fn trimming_keeps_the_current_states_bookmark_after_a_canceled_symbol_edit() {
    for previewing in [false, true] {
        let mut s = session_with_steps(1);
        let instance = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let row = s.doc().unwrap().history.undo.len() + 1;
        let id = add(&mut s, json!({"index": row, "name": "Now"}));
        s.begin_undo_group();
        s.execute("symbol.edit", &json!({"id": instance["id"]})).unwrap();
        s.end_undo_group(true);

        // The step set aside by the canceled edit is the current state now, or a preview's start.
        if previewing {
            s.execute("edit.redo", &json!({})).unwrap();
            s.execute("select.all", &json!({})).unwrap();
            s.begin_interaction("Move").unwrap();
            s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        }
        let st = s.doc_mut().unwrap();
        st.history.limit = 1;
        if previewing {
            st.trim_history();
        } else {
            s.execute("edit.redo", &json!({})).unwrap();
        }
        assert!(s.doc().unwrap().history.bookmark(id).is_some(), "previewing: {previewing}");
        if previewing {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(listed(&mut s), [(1, "Now".to_owned(), String::new())], "previewing: {previewing}");
    }
}

#[test]
fn a_bookmark_goes_when_its_state_leaves_the_history() {
    // Trimmed by the History States limit.
    let mut s = session_with_steps(3);
    add(&mut s, json!({ "index": 0, "name": "Oldest" }));
    add(&mut s, json!({ "index": 3, "name": "Newest" }));
    s.doc_mut().unwrap().history.limit = 2;
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 5, "height": 5})).unwrap();
    assert_eq!(listed(&mut s), [(1, "Newest".to_owned(), String::new())], "the oldest state was trimmed");
    assert_eq!(s.doc().unwrap().history.bookmarks().len(), 1, "and its bookmark is gone, not only unlisted");

    // Cleared from the redo steps by a new edit.
    let mut s = session_with_steps(2);
    add(&mut s, json!({ "index": 2, "name": "Undone" }));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(listed(&mut s).len(), 1);
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 5, "height": 5})).unwrap();
    assert!(s.doc().unwrap().history.bookmarks().is_empty());

    // Clear History keeps the current state's bookmark only.
    let mut s = session_with_steps(2);
    add(&mut s, json!({ "index": 0, "name": "Start" }));
    add(&mut s, json!({ "name": "Now" }));
    s.execute("edit.clearHistory", &json!({})).unwrap();
    assert_eq!(listed(&mut s), [(0, "Now".to_owned(), String::new())]);
    assert_eq!(s.doc().unwrap().history.bookmarks().len(), 1);
}

#[test]
fn branching_at_the_byte_budget_keeps_the_undo_steps_when_a_redo_bookmark_goes() {
    let steps = History::MIN_STEPS + 1;
    let branch = json!({"x": 100, "y": 100, "width": 5, "height": 5});
    let mut control = session_with_steps(steps);
    control.execute("edit.undo", &json!({})).unwrap();
    control.execute("shape.rectangle", &branch).unwrap();
    let control = &control.doc().unwrap().history;
    assert_eq!(control.undo.len(), steps);

    let mut s = session_with_steps(steps);
    s.execute("edit.undo", &json!({})).unwrap();
    add(&mut s, json!({"index": steps, "name": "Redo state"}));
    s.doc_mut().unwrap().history.byte_budget = control.bytes() + BOOKMARK_THUMBNAIL_BYTES / 2;
    s.execute("shape.rectangle", &branch).unwrap();

    let h = &s.doc().unwrap().history;
    assert!(h.redo.is_empty());
    assert!(h.bookmarks().is_empty());
    assert_eq!(h.undo.len(), control.undo.len());
    assert!(h.bytes() <= h.byte_budget);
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
fn the_current_states_bookmark_follows_a_change_made_without_an_undo_step() {
    let mut s = session_with_steps(1);
    add(&mut s, json!({ "name": "Now" }));
    let before = s.doc().unwrap().doc.clone();
    let on = s.execute("perspective.grid.snap", &json!({})).unwrap()["on"].as_bool().unwrap();
    let st = s.doc().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&before, &st.doc), "the setting made a new document");
    assert_eq!(st.history.undo.len(), 1, "without an undo step");
    assert_eq!(listed(&mut s), [(1, "Now".to_owned(), String::new())]);
    s.execute("perspective.grid.snap", &json!({ "on": !on })).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 5, "height": 5})).unwrap();
    assert_eq!(listed(&mut s), [(1, "Now".to_owned(), String::new())], "the next step keeps it on the state before it");
}

#[test]
fn a_bookmark_follows_the_current_document_replaced_outside_a_command() {
    let mut s = session_with_steps(1);
    let added = s.execute("history.addBookmark", &json!({"name": "Now"})).unwrap();
    let id = added["id"].as_u64().unwrap();
    let st = s.doc_mut().unwrap();
    let before = st.doc.clone();
    std::sync::Arc::make_mut(&mut st.doc).metadata.modified = Some(1_900_000_000);
    st.revision += 1;
    assert!(!std::sync::Arc::ptr_eq(&before, &st.doc));

    let error = s.execute("history.addBookmark", &json!({})).unwrap_err();
    assert!(error.to_string().contains(&format!("that state already has bookmark {id}")));
    assert_eq!(s.execute("history.bookmarks", &json!({})).unwrap(), json!({"current": 1, "bookmarks": [added]}));
}

#[test]
fn a_bookmark_stays_current_when_preferences_trim_history_and_change_the_grid() {
    let mut s = session_with_steps(6);
    let id = add(&mut s, json!({"name": "Now"}));
    let spacing = s.prefs.gridline_every + 10.0;
    s.execute("prefs.set", &json!({"values": {"historyStates": 5, "gridlineEvery": spacing}})).unwrap();
    assert_eq!(s.doc().unwrap().doc.grid.spacing, spacing);

    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["current"], json!(5));
    assert_eq!(r["bookmarks"].as_array().unwrap().len(), 1);
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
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
fn a_bookmark_stays_on_a_state_undo_brings_back_with_a_setting_changed_since() {
    let mut s = session_with_steps(1);
    add(&mut s, json!({ "name": "Before" }));
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 5, "height": 5})).unwrap();
    // A setting a step does not record: Undo keeps it, in a new document for the state.
    s.execute("perspective.grid.snap", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(listed(&mut s), [(1, "Before".to_owned(), String::new())]);
    s.execute("perspective.grid.snap", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(listed(&mut s), [(1, "Before".to_owned(), String::new())], "and again after a redo");
}

#[test]
fn an_edit_in_progress_is_not_kept_or_cleared_by_adding_a_bookmark() {
    let mut s = session_with_steps(2);
    s.execute("edit.undo", &json!({})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    for index in [json!(2), json!(0), Value::Null] {
        let p = if index.is_null() { json!({}) } else { json!({ "index": index }) };
        assert!(s.execute("history.addBookmark", &p).is_err(), "{p}");
    }
    let st = s.doc().unwrap();
    assert!(st.interaction.is_some(), "the edit is still in progress");
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (1, 1), "the step to redo stays");
    assert!(st.history.bookmarks().is_empty());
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
fn a_pending_shape_builder_edit_is_not_applied_by_adding_a_bookmark() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 200})).unwrap();
    for x in (0..400).step_by(10) {
        s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    s.execute("select.all", &json!({})).unwrap();
    let st = s.doc_mut().unwrap();
    st.history.limit = 2;
    st.trim_history();
    let oldest = st.history.undo[0].doc.clone();
    let view = ViewInfo::default();
    s.select_tool("shapeBuilder", view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), view).unwrap();
    s.tool_poll(view, true).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 15.0, 10.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 15.0, 10.0), view).unwrap();
    assert!(s.tool_waiting());
    let revision = s.doc().unwrap().revision;
    let error = s.execute("history.addBookmark", &json!({"index": 0})).unwrap_err();
    assert!(error.to_string().contains("keep or cancel the edit in progress first"));
    assert!(s.tool_waiting());
    let st = s.doc().unwrap();
    assert_eq!(st.revision, revision);
    assert!(std::sync::Arc::ptr_eq(&st.history.undo[0].doc, &oldest));
    assert!(st.history.bookmarks().is_empty());
}

#[test]
fn bookmark_changes_are_refused_as_batch_steps() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({"name": "Kept", "note": "Original"}));
    let start = s.journal.len();
    let original = listed(&mut s);
    let mut refused = |command, params| {
        let error = s.execute("command.batch", &json!({"commands": [{"command": command, "params": params}]})).unwrap_err();
        assert!(error.to_string().contains("bookmark changes cannot run as batch steps"));
        assert_eq!(listed(&mut s), original);
        assert_eq!(s.journal.len(), start);
    };
    refused("history.addBookmark", json!({"index": 0}));
    refused("history.editBookmark", json!({"id": id, "name": "Changed"}));
    refused("history.removeBookmark", json!({"id": id}));
}

#[test]
fn the_current_bookmark_stays_listed_during_a_preview() {
    let mut s = session_with_steps(1);
    add(&mut s, json!({"name": "Before"}));
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(listed(&mut s), [(1, "Before".to_owned(), String::new())]);
}

/// Undo during a preview keeps the preview as a step and takes it back; the bookmark stays on the
/// state the preview started from, now current again, and not on the redo row.
#[test]
fn undo_during_a_preview_keeps_the_bookmark_on_the_restored_state() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({"name": "Before"}));
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();

    let st = s.doc().unwrap();
    assert!(st.interaction.is_none());
    assert!(std::sync::Arc::ptr_eq(&st.doc, &before), "Undo brought back the state before the preview");
    assert_eq!(st.history.redo.len(), 1, "the preview is the redo step");
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn a_save_stamp_keeps_the_current_bookmark_during_and_after_a_preview() {
    let mut s = session_with_steps(1);
    let added = s.execute("history.addBookmark", &json!({"name": "Before"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    cmd::fileio::stamp_save_dates(s.doc_mut().unwrap(), 1_900_000_000);
    let stamped = s.doc().unwrap().history_document().clone();
    assert!(!std::sync::Arc::ptr_eq(&before, &stamped));
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &stamped));

    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &stamped));
    let expected = json!({"current": 1, "bookmarks": [added]});
    assert_eq!(s.execute("history.bookmarks", &json!({})).unwrap(), expected);
    s.cancel_interaction().unwrap();
    assert_eq!(s.execute("history.bookmarks", &json!({})).unwrap(), expected);
}

#[test]
fn a_bookmark_follows_a_change_without_a_step_made_in_a_batch_that_then_draws() {
    let mut s = session_with_steps(1);
    add(&mut s, json!({ "name": "Before" }));
    let rect = json!({"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 5, "height": 5}});
    s.execute("command.batch", &json!({"commands": [{"command": "perspective.grid.snap", "params": {}}, rect]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), 2);
    assert_eq!(listed(&mut s), [(1, "Before".to_owned(), String::new())]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(listed(&mut s), [(1, "Before".to_owned(), String::new())], "Undo goes back to the bookmarked state");
}

#[test]
fn clearing_history_in_a_batch_keeps_the_bookmark_on_the_current_state() {
    let mut s = session_with_steps(1);
    add(&mut s, json!({"index": 0, "name": "Start"}));
    let id = add(&mut s, json!({"name": "Now"}));
    let batch = json!({"commands": [
        {"command": "perspective.grid.snap", "params": {}},
        {"command": "edit.clearHistory", "params": {}}
    ]});
    s.execute("command.batch", &batch).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["current"], json!(0));
    assert_eq!(r["bookmarks"].as_array().unwrap().len(), 1);
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn undo_and_redo_in_a_batch_keep_the_bookmark_on_the_current_state() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({"name": "Now"}));
    let batch = json!({"commands": [
        {"command": "perspective.grid.snap", "params": {}},
        {"command": "edit.undo", "params": {}},
        {"command": "edit.redo", "params": {}}
    ]});
    s.execute("command.batch", &batch).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["current"], json!(1));
    assert_eq!(r["bookmarks"].as_array().unwrap().len(), 1);
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn undo_in_a_batch_keeps_the_bookmark_on_the_state_changed_without_a_step() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({}));
    let batch = json!({"commands": [
        {"command": "perspective.grid.show", "params": {}},
        {"command": "edit.undo", "params": {}}
    ]});
    s.execute("command.batch", &batch).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    let current = r["current"].as_u64().unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], json!(current + 1), "Redo reaches the bookmarked row");

    s.execute("edit.redo", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn redo_in_a_batch_keeps_the_bookmark_on_the_state_changed_without_a_step() {
    let mut s = session_with_steps(1);
    s.execute("edit.undo", &json!({})).unwrap();
    let id = add(&mut s, json!({}));
    let batch = json!({"commands": [
        {"command": "perspective.grid.show", "params": {}},
        {"command": "edit.redo", "params": {}}
    ]});
    s.execute("command.batch", &batch).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    let current = r["current"].as_u64().unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"].as_u64().unwrap() + 1, current, "Undo reaches the bookmarked row");

    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"][0]["id"], json!(id));
    assert_eq!(r["bookmarks"][0]["index"], r["current"]);
}

#[test]
fn a_bookmark_follows_the_state_before_a_batch_step_when_history_is_full() {
    let mut s = session_with_steps(2);
    s.doc_mut().unwrap().history.limit = 2;
    let id = add(&mut s, json!({"name": "Before"}));
    let rect = json!({"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 5, "height": 5}});
    s.execute("command.batch", &json!({"commands": [{"command": "perspective.grid.snap", "params": {}}, rect]})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (2, 0));
    assert_eq!(st.history.bookmark_at(&st.doc, 1).map(|b| b.id), Some(id));
    assert!(st.history.bookmark_at(&st.doc, 2).is_none());
}

#[test]
fn a_bookmark_follows_the_state_before_a_batch_step_with_a_one_step_limit() {
    let mut s = session_with_steps(1);
    s.doc_mut().unwrap().history.limit = 1;
    let id = add(&mut s, json!({"name": "Before"}));
    let rect = json!({"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 5, "height": 5}});
    s.execute("command.batch", &json!({"commands": [{"command": "perspective.grid.snap", "params": {}}, rect]})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), 1);
    assert_eq!(st.history.bookmark_at(&st.doc, 0).map(|b| b.id), Some(id));
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.history.bookmark_at(&st.doc, st.history.undo.len()).map(|b| b.id), Some(id));
}

#[test]
fn a_long_batch_label_is_cut_to_a_valid_default_bookmark_name() {
    let mut s = session_with_steps(0);
    let max = cmd::bookmarks::MAX_NAME_CHARS;
    let prefix = "é".repeat(max - 1) + "🟣";
    let label = prefix.clone() + " extra";
    let rect = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 5, "height": 5}});
    s.execute("command.batch", &json!({"label": label, "commands": [rect]})).unwrap();
    let bookmark = s.execute("history.addBookmark", &json!({})).unwrap();
    assert_eq!(bookmark["name"], json!(prefix));
}

#[test]
fn a_blank_batch_label_defaults_to_bookmark() {
    let mut s = session_with_steps(0);
    let rect = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 5, "height": 5}});
    s.execute("command.batch", &json!({"label": "   ", "commands": [rect]})).unwrap();
    let bookmark = s.execute("history.addBookmark", &json!({})).unwrap();
    assert_eq!(bookmark["name"], json!("Bookmark"));
}

#[test]
fn a_default_bookmark_name_says_which_object_the_step_acted_on() {
    let mut s = session_with_steps(1);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let bookmark = s.execute("history.addBookmark", &json!({})).unwrap();
    assert_eq!(bookmark["name"], json!("Move Rectangle"));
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
fn the_current_bookmark_follows_a_change_without_an_undo_step_after_shared_trimming() {
    let mut s = session_with_steps(12);
    s.history_budget = s.doc().unwrap().history.bytes() + BOOKMARK_THUMBNAIL_BYTES / 2;
    // Call the command's handler directly so trimming at the end of execute cannot refresh tracking a second time.
    let add_bookmark = cmd::find_command("history.addBookmark").unwrap().run;
    let added = add_bookmark(&mut s, &json!({"name": "Now"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), History::MIN_STEPS, "adding the bookmark trimmed old steps");

    s.execute("perspective.grid.snap", &json!({})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["current"], json!(History::MIN_STEPS), "the setting added no undo step");
    assert_eq!(r["bookmarks"], json!([added]), "the bookmark stayed on the current row");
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
fn bookmarks_are_not_journaled() {
    let mut s = session_with_steps(1);
    let start = s.journal.len();
    let id = add(&mut s, json!({}));
    s.execute("history.editBookmark", &json!({ "id": id, "name": "X" })).unwrap();
    s.execute("history.removeBookmark", &json!({ "id": id })).unwrap();
    assert_eq!(s.journal.len(), start, "an action would name this document's bookmark");
}

/// Clear History removes the bookmarks of the steps it removes at once, before a later step of
/// the same batch trims, and keeps the current state's.
#[test]
fn clear_history_lets_go_of_the_cleared_steps_bookmarks_at_once() {
    let mut s = session_with_steps(3);
    add(&mut s, json!({ "index": 1, "name": "Old" }));
    add(&mut s, json!({ "name": "Now" }));
    // The command's own handler: the session's trimming at the end of `execute` would prune too.
    let clear = cmd::find_command("edit.clearHistory").unwrap().run;
    clear(&mut s, &json!({})).unwrap();
    let names: Vec<_> = s.doc().unwrap().history.bookmarks().iter().map(|b| b.name.clone()).collect();
    assert_eq!(names, ["Now"]);
}

#[test]
fn bookmarks_count_in_the_historys_memory_and_go_first_with_their_step() {
    let mut s = session_with_steps(12);
    let bare = s.doc().unwrap().history.bytes();
    let id = add(&mut s, json!({ "index": 0, "name": "Oldest", "note": "n" }));
    let h = &s.doc().unwrap().history;
    let mark = h.bookmark(id).unwrap().bytes();
    assert!(mark >= BOOKMARK_THUMBNAIL_BYTES);
    assert_eq!(h.bytes(), bare + mark);
    // A budget that only dropping the oldest step meets once its bookmark counts with it.
    let oldest = h.undo[0].bytes;
    let st = s.doc_mut().unwrap();
    st.history.byte_budget = bare + mark - oldest - mark / 2;
    st.trim_history();
    let h = &s.doc().unwrap().history;
    assert_eq!(h.undo.len(), 11, "one step went");
    assert!(h.bookmarks().is_empty(), "with its bookmark");
    assert!(h.bytes() <= h.byte_budget);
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
fn a_save_stamp_without_an_interaction_keeps_the_current_bookmark() {
    let mut s = session_with_steps(1);
    let id = add(&mut s, json!({"name": "Before"}));
    let before = s.doc().unwrap().doc.clone();

    cmd::fileio::stamp_save_dates(s.doc_mut().unwrap(), 1_900_000_000);
    let st = s.doc().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&before, &st.doc));
    assert_eq!(st.history.bookmark_row(st.history_document(), st.history.bookmark(id).unwrap()), Some(st.history.undo.len()));
}

#[test]
fn enlarging_a_bookmark_note_trims_older_steps_to_fit_the_shared_budget() {
    let mut s = session_with_steps(History::MIN_STEPS + 2);
    let id = add(&mut s, json!({}));
    let h = &s.doc().unwrap().history;
    let depth = h.undo.len();
    let note = "x".repeat(h.undo[0].bytes.min(cmd::bookmarks::MAX_NOTE_CHARS));
    s.history_budget = h.bytes();

    s.execute("history.editBookmark", &json!({"id": id, "note": note})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.history.undo.len() < depth);
    assert!(st.history.bytes() <= s.history_budget);
    let bookmark = st.history.bookmark(id).unwrap();
    assert_eq!(bookmark.note, note);
    assert_eq!(st.history.bookmark_row(st.history_document(), bookmark), Some(st.history.undo.len()));
}

#[test]
fn a_bookmark_removed_during_an_undo_group_stays_removed_on_cancel() {
    let mut s = session_with_steps(2);
    let id = add(&mut s, json!({}));
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(s.execute("history.removeBookmark", &json!({"id": id})).unwrap()["removed"], json!(id));
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();

    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers, before.layers);
    assert!(st.history.bookmark(id).is_none());
}

#[test]
fn a_bookmark_removed_during_a_script_stays_removed_on_cancel() {
    let mut s = session_with_steps(2);
    let id = add(&mut s, json!({}));
    let before = s.doc().unwrap().doc.clone();
    s.script_frames = true;
    let source = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5}); confirm('Continue?');";
    let run = s.execute("script.run", &json!({"source": source, "name": "bookmarks.js"})).unwrap();
    assert_eq!(run["running"], true);
    assert!(s.script_pump().is_none());
    assert!(s.script_dialog().is_some());
    assert_eq!(s.execute("history.removeBookmark", &json!({"id": id})).unwrap()["removed"], json!(id));
    assert!(s.script_abandon());
    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers, before.layers);
    assert!(st.history.bookmark(id).is_none());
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

#[test]
fn a_failed_perspective_drawing_keeps_bookmarks_through_a_change_without_an_undo_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let g = vectorcraft_tools::distort::perspective::PerspectiveGrid::effective(&s.doc().unwrap().doc);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let row = s.doc().unwrap().history.undo.len();
    add(&mut s, json!({"name": "Current"}));
    add(&mut s, json!({"index": row + 1, "name": "Redo"}));
    let before = listed(&mut s);
    let revision = s.doc().unwrap().revision;
    // The shape is created, but its left edge lies on the plane's vanishing line.
    let rect = json!({"x": g.vp_left, "y": g.horizon + 100.0, "width": 20, "height": 10});
    let params = json!({"command": "shape.rectangle", "params": rect, "plane": "left", "snap": false});
    let error = s.execute("perspective.draw", &params).unwrap_err();
    assert!(error.to_string().contains("beyond the plane's horizon"), "{error}");
    assert!(s.doc().unwrap().revision > revision, "the drawing reached its rollback");
    // Do not list the bookmarks until after this edit, since listing also tracks the current state.
    let restored = s.doc().unwrap().doc.clone();
    s.execute("perspective.grid.snap", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&st.doc, &restored));
    assert_eq!(st.history.undo.len(), row);
    assert_eq!(st.history.redo.len(), 1);
    assert_eq!(listed(&mut s), before);
}

#[test]
fn a_finished_script_keeps_the_bookmark_before_it_and_drops_the_cleared_redo_bookmark() {
    let mut s = session_with_steps(2);
    s.execute("edit.undo", &json!({})).unwrap();
    let current = add(&mut s, json!({"name": "Before"}));
    let redo = add(&mut s, json!({"index": 2, "name": "Redo"}));
    let source = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5}); vc.run('shape.rectangle', {x: 30, y: 0, width: 5, height: 5});";
    s.execute("script.run", &json!({"source": source, "name": "bookmarks.js"})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), 2);
    assert!(st.history.redo.is_empty());
    assert!(st.history.bookmark(redo).is_none());
    assert!(st.history.bookmark(current).unwrap().marks(&st.history.undo[1].doc));
    assert_eq!(listed(&mut s), [(1, "Before".to_owned(), String::new())]);
}
