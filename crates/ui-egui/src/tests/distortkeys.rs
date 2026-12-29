//! Delete and Backspace through shortcut routing: Artboard editing protects selected artwork,
//! including when no artboard can be deleted. Width points and Puppet Warp pins take the keys
//! while selected, then leave them to Clear. Escape deselects the selected width points before it
//! leaves isolation mode.

use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;

use super::synthetic::key_frame;
use crate::VectorcraftApp;

include!("../tests/support/tests/distortkeys.rs");

#[test]
fn artboard_keys_keep_first_of_all_selected_boards() {
    for key in [Key::Delete, Key::Backspace] {
        delete_artboards_with_key(key, true);
    }
}

fn delete_artboards_with_key(key: Key, select_all: bool) {
    let (mut app, id) = artboard_keys_app(3);
    // Reorder so the first board is neither the original lowest-ID board nor the active last one.
    app.run("artboard.reorder", json!({"index": 2, "to": 0})).unwrap();
    let selected = if select_all { json!([2, 1, 0]) } else { json!([2, 0]) };
    crate::panels::artboards::select(&mut app, 2);
    app.session.set_tool_option("selected", &selected);
    app.session.active_mut().unwrap().mark_saved();
    let st = app.session.doc().unwrap();
    let before = st.doc.clone();
    let selection = st.selection.clone();
    let survivor = if select_all { 0 } else { 1 };
    let undo = st.history.undo.len();

    press(&mut app, key);

    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.artboards, vec![before.artboards[survivor].clone()], "the correct original board record survives");
    assert_eq!(st.selection, selection);
    assert_eq!(st.doc.node(vectorcraft_doc::NodeId(id)), before.node(vectorcraft_doc::NodeId(id)), "artwork is unchanged");
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Delete Artboard");
    assert!(st.history.redo.is_empty());
    assert!(st.is_dirty());
    let after = st.doc.clone();
    assert_eq!(app.session.tool_options()["selected"], json!([0]));
    assert_eq!(app.session.tool_options()["active"], json!(0));
    assert_eq!(app.view().unwrap().artboard, 0);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(*app.session.doc().unwrap().doc, *before);
    assert!(!app.session.doc().unwrap().is_dirty());
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(*app.session.doc().unwrap().doc, *after);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn artboard_keys_remove_partial_selection_in_one_step() {
    for key in [Key::Delete, Key::Backspace] {
        delete_artboards_with_key(key, false);
    }
}

/// Keyboard-only history sequences must not need a canvas event to align the navigator and tool.
fn artboard_keys_history_sequence(redo_before_delete: bool) {
    for key in [Key::Delete, Key::Backspace] {
        for select_all in [false, true] {
            let (mut app, id) = artboard_keys_app(3);
            app.run("artboard.reorder", json!({"index": 2, "to": 0})).unwrap();
            // Match the panel's selection: both the navigator and tool start on the last board.
            crate::panels::artboards::select(&mut app, 2);
            app.session.set_tool_option("selected", &if select_all { json!([2, 1, 0]) } else { json!([2, 0]) });
            assert_eq!(app.view().unwrap().artboard, 2);
            assert_eq!(app.session.tool_options()["active"], json!(2));
            app.session.active_mut().unwrap().mark_saved();
            let st = app.session.doc().unwrap();
            let before = st.doc.clone();
            let selection = st.selection.clone();
            let undo = st.history.undo.len();
            let survivor = if select_all { 0 } else { 1 };
            let check = |app: &VectorcraftApp, indices: &[usize], undo: usize, redo: usize, dirty: bool| {
                let st = app.session.doc().unwrap();
                let expected: Vec<_> = indices.iter().map(|&i| before.artboards[i].clone()).collect();
                assert_eq!(st.doc.artboards, expected, "{key:?}: survivor IDs, order and full records");
                assert_eq!(st.doc.node(vectorcraft_doc::NodeId(id)), before.node(vectorcraft_doc::NodeId(id)), "selected artwork stays unchanged");
                assert_eq!(st.selection, selection);
                assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, redo));
                assert_eq!(st.is_dirty(), dirty);
                assert_eq!(app.view().unwrap().artboard, 0, "navigator must follow the surviving active board without a canvas event");
                assert_eq!(app.session.tool_options()["active"], json!(0));
                assert_eq!(app.session.tool_options()["selected"], json!([0]));
            };

            press(&mut app, key);
            check(&app, &[survivor], undo + 1, 0, true);
            assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Delete Artboard");
            let deleted = app.session.doc().unwrap().doc.clone();
            app.run("edit.undo", json!({})).unwrap();
            check(&app, &[0, 1, 2], undo, 1, false);
            assert_eq!(*app.session.doc().unwrap().doc, *before);

            if redo_before_delete {
                app.run("edit.redo", json!({})).unwrap();
                check(&app, &[survivor], undo + 1, 0, true);
                assert_eq!(*app.session.doc().unwrap().doc, *deleted);
                press(&mut app, key);
                check(&app, &[survivor], undo + 1, 0, true);
                assert_eq!(*app.session.doc().unwrap().doc, *deleted, "deleting the final board is a protected no-op");
            } else {
                // Undo restores the boards, not the old multi-selection: the next key deletes
                // the board both the navigator and tool now show, replacing the Redo branch.
                press(&mut app, key);
                check(&app, &[1, 2], undo + 1, 0, true);
                assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Delete Artboard");
                let repeated = app.session.doc().unwrap().doc.clone();
                app.run("edit.undo", json!({})).unwrap();
                check(&app, &[0, 1, 2], undo, 1, false);
                assert_eq!(*app.session.doc().unwrap().doc, *before);
                app.run("edit.redo", json!({})).unwrap();
                check(&app, &[1, 2], undo + 1, 0, true);
                assert_eq!(*app.session.doc().unwrap().doc, *repeated);
            }
        }
    }
}

#[test]
fn artboard_keys_keep_navigator_in_sync_through_undo_redo_delete() {
    artboard_keys_history_sequence(true);
}

#[test]
fn artboard_keys_keep_navigator_in_sync_when_deleting_after_undo() {
    artboard_keys_history_sequence(false);
}
