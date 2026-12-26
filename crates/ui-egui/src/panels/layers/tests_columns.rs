//! The eye and lock columns as the panel draws them, and the key that locks and unlocks rows.

use craft::behavior::Mixed;
use craft::ui::contract::Role;
use egui::{Modifiers, Rect, Shape, TextureId};

use super::tests::{name_row, two_rects, undo_len};
use super::*;
use crate::tests::panel_harness::Panel;

/// The panel over the layer "Base" that holds, top down, the rectangles "B" and "A", with `locked` of [Base, B, A]
/// locked → (panel, [Base, B, A]).
fn rig(locked: [bool; 3]) -> (Panel, [NodeId; 3]) {
    let (mut app, base, [a, b]) = two_rects();
    let rows = [base, b, a];
    for ((id, name), locked) in rows.into_iter().zip(["Base", "B", "A"]).zip(locked) {
        name_row(&mut app, id, name);
        if locked {
            app.session.execute("layer.setProps", &json!({"ids": [id.0], "locked": true})).unwrap();
        }
    }
    (Panel::new(app, show), rows)
}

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

/// The icons drawn inside `rect`: each one's texture and the part of it the icon shows.
fn icons_in(shapes: &[Shape], rect: Rect) -> Vec<(TextureId, Rect)> {
    let icon = |shape: &Shape| match shape {
        Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() && rect.contains_rect(mesh.calc_bounds()) => {
            let uv: Vec<egui::Pos2> = mesh.vertices.iter().map(|v| v.uv).collect();
            Some((mesh.texture_id, Rect::from_points(&uv)))
        }
        _ => None,
    };
    shapes.iter().filter_map(icon).collect()
}

/// How many outlined squares are drawn inside `rect`.
fn squares_in(shapes: &[Shape], rect: Rect) -> usize {
    let square = |shape: &&Shape| matches!(shape, Shape::Rect(r) if r.stroke.width > 0.0 && rect.contains_rect(r.rect));
    shapes.iter().filter(square).count()
}

/// The eye cell of a hidden layer and of a hidden object draws neither a square nor an icon, and a visible row's draws its
/// eye. The blank cell still says that it is off, and a click on it shows its row in one undo step.
#[test]
fn a_hidden_rows_eye_cell_is_blank_and_still_shows_the_row() {
    let (mut panel, [_, b, _]) = rig([false; 3]);
    {
        let mut app = panel.app();
        app.session.execute("layer.new", &json!({"name": "Empty"})).unwrap();
        let empty = app.session.active().unwrap().current_layer().unwrap();
        app.session.execute("layer.setProps", &json!({"ids": [empty.0, b.0], "visible": false})).unwrap();
    }
    panel.frame();
    let (shapes, _) = panel.paint_at(1.0);
    for name in ["Visibility Empty", "Visibility B"] {
        let cell = panel.rect(name);
        assert_eq!(squares_in(&shapes, cell), 0, "{name} draws no square");
        assert_eq!(icons_in(&shapes, cell), vec![], "{name} draws no icon");
        assert_eq!(panel.toggled(name), Some(Mixed::Same(false)), "{name} says that it is off");
    }
    assert_eq!(icons_in(&shapes, panel.rect("Visibility A")).len(), 1, "a visible row draws its eye");

    let steps = undo_len(&panel.app());
    panel.click("Visibility B");
    let app = panel.app();
    assert!(app.session.active().unwrap().doc.node(b).unwrap().visible, "a click on the blank cell shows the row");
    assert_eq!(undo_len(&app), steps + 1);
}

/// A locked row draws its lock once, in the lock column, so its target circle stays in line with the other rows'. An
/// object inside a locked layer draws no lock while it has none of its own.
#[test]
fn a_locked_row_draws_one_lock() {
    let (mut panel, _) = rig([true, false, true]);
    let (shapes, _) = panel.paint_at(1.0);
    let drawn = icons_in(&shapes, panel.rect("Lock A"));
    let [lock] = drawn[..] else { panic!("one lock in the lock column of A: {drawn:?}") };
    for (name, own) in [("Base", 1), ("B", 0), ("A", 1)] {
        // The whole width of the panel at the row's height.
        let row = panel.rect_role(name, Role::TREE_ITEM);
        let row = icons_in(&shapes, Rect::EVERYTHING.with_min_y(row.top()).with_max_y(row.bottom()));
        assert_eq!(row.iter().filter(|icon| **icon == lock).count(), own, "locks on the row of {name}");
        assert!(!panel.shows(&format!("Unlock {name}")), "{name} has no second lock control");
    }
    assert_eq!(panel.rect("Target A").center().x, panel.rect("Target B").center().x, "the target circles are in line");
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
