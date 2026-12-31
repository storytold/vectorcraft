//! The eye and lock columns as the panel draws them, and the key that locks and unlocks rows.

use craft::behavior::Mixed;
use craft::ui::contract::Role;
use egui::{Rect, Shape, TextureId};

use super::tests::{name_row, two_rects, undo_len};
use super::*;
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/layers/tests_columns.rs");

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
