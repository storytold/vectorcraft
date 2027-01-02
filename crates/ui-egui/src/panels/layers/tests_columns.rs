//! The eye and lock columns as the panel draws them, and the key that locks and unlocks rows.

use craft::ui::contract::Role;
use egui::Modifiers;

use super::tests::{name_row, two_rects, undo_len};
use super::*;
use crate::tests::panel_harness::Panel;

include!("../../tests/support/panels/layers/tests_columns.rs");

/// The own lock of each of `rows`.
fn locks(panel: &Panel, rows: [NodeId; 3]) -> [bool; 3] {
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    rows.map(|id| doc.node(id).unwrap().locked)
}

/// Clicks the names of the rows `names`, the ones after the first with Shift, then presses [`LOCK_KEY`].
fn press_lock_key(panel: &mut Panel, names: &[&str]) {
    for (i, name) in names.iter().enumerate() {
        let mods = if i == 0 { Modifiers::NONE } else { Modifiers::SHIFT };
        panel.click_role_with(name, Role::TREE_ITEM, mods);
    }
    panel.key(egui::Key::Num2, Modifiers::COMMAND | Modifiers::SHIFT);
}

/// [`LOCK_KEY`] unlocks the one highlighted row, and every highlighted row together, in one undo step.
#[test]
fn the_lock_key_unlocks_the_highlighted_rows_in_one_step() {
    for (names, unlocked) in [(&["A"][..], [false, true, false]), (&["A", "B"][..], [false; 3])] {
        let (mut panel, rows) = rig([false, true, true]);
        let steps = undo_len(&panel.app());
        press_lock_key(&mut panel, names);
        assert_eq!(locks(&panel, rows), unlocked, "{names:?}");
        assert_eq!(undo_len(&panel.app()), steps + 1, "{names:?}: one undo step");
        panel.app().session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(locks(&panel, rows), [false, true, true], "{names:?}: one undo locks them again");
    }
}

/// Highlighted rows with different locks all take the new state of the row with the focus ring, the one clicked last.
#[test]
fn the_lock_key_gives_mixed_rows_one_state() {
    let (mut panel, rows) = rig([false, false, true]);
    let steps = undo_len(&panel.app());
    press_lock_key(&mut panel, &["A", "B"]);
    assert_eq!(locks(&panel, rows), [false, true, true], "B, clicked last, was unlocked");
    assert_eq!(undo_len(&panel.app()), steps + 1);
}

/// A command the user gives [`LOCK_KEY`] to has the key also while the rows have the keys.
#[test]
fn a_shortcut_on_the_lock_key_has_the_key() {
    let mut app = two_rects().0;
    let ctx = crate::testing::ui_context();
    crate::tests_synthetic::key_frame(&mut app, &ctx, vec![]);
    assert_eq!(lock_key(&ctx), Some(LOCK_KEY));
    app.run("shortcuts.set", json!({"id": "edit.duplicate", "shortcut": "Cmd+Shift+2"})).unwrap();
    crate::tests_synthetic::key_frame(&mut app, &ctx, vec![]);
    assert_eq!(lock_key(&ctx), None);
}

/// On an object inside a locked layer [`LOCK_KEY`] changes the object's own lock and leaves the layer locked; on the
/// layer's row it unlocks the layer and leaves the object's lock.
#[test]
fn the_lock_key_changes_only_the_rows_own_lock() {
    for (name, after) in [("A", [true, false, false]), ("Base", [false, false, true])] {
        let (mut panel, rows) = rig([true, false, true]);
        let steps = undo_len(&panel.app());
        press_lock_key(&mut panel, &[name]);
        assert_eq!(locks(&panel, rows), after, "{name}");
        assert_eq!(undo_len(&panel.app()), steps + 1, "{name}");
    }
}

/// Cmd/Ctrl-click on a layer's eye switches only between Preview and Outline: the sweep's closing
/// Commit must not also hide the layer; clicking again returns to Preview with the layer visible.
#[test]
fn ctrl_click_on_the_eye_toggles_only_outline() {
    let (mut panel, [base, _, _]) = rig([false; 3]);
    let state = |panel: &Panel| {
        let app = panel.app();
        let node = app.session.active().unwrap().doc.node(base).unwrap();
        (node.visible, !matches!(node.kind, NodeKind::Layer { preview: false, .. }))
    };
    assert_eq!(state(&panel), (true, true), "starts visible in preview");
    panel.click_with("Visibility Base", Modifiers::COMMAND);
    assert_eq!(state(&panel), (true, false), "Ctrl/Cmd-click switches to Outline, staying visible");
    panel.click_with("Visibility Base", Modifiers::COMMAND);
    assert_eq!(state(&panel), (true, true), "clicking again returns to Preview, still visible");
}
