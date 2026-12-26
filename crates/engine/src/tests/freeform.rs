//! Freeform gradients through commands: the first application (M3.81), transforms and warps, and
//! the point and line commands (M3.82).

use serde_json::{Value, json};
use vectorcraft_color::{Freeform, GradientPaint, Paint};

use crate::*;

include!("support/freeform.rs");

/// History changes the selection cancellation must restore, in both directions. Failed history
/// commands leave the saved selection alone, and history without a held press starts no snapshot.
#[test]
fn history_during_a_move_keeps_the_restored_freeform_selection() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for redo in [false, true] {
        for deleted in [0, 1] {
            let (mut s, id) = freeform_rect();
            let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
            s.select_tool("selection", v).unwrap();
            run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
            let before = points(&s, id);
            s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 170.0, 150.0), v).unwrap();
            run(&mut s, "paint.freeform.deletePoint", json!({"index": deleted}));
            // Undo first settles and reverses the move, then reverses the deletion.
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.selected_freeform_point(), Some(1));
            if redo {
                run(&mut s, "edit.redo", json!({}));
            }
            let expected = if redo { if deleted == 0 { Some(0) } else { None } } else { Some(1) };
            assert_eq!(s.selected_freeform_point(), expected);
            s.drop_tool_press(v).unwrap();
            assert_eq!(s.selected_freeform_point(), expected, "redo: {redo}, deleted: {deleted}");
            let mut wanted = before;
            if redo {
                wanted.remove_point(deleted);
            }
            assert_eq!(points(&s, id), wanted);
            if let Some(i) = expected {
                let spread = points(&s, id).points[i].spread;
                run(&mut s, "paint.freeform.setPoint", json!({"spread": 0.4}));
                assert_ne!(points(&s, id).points[i].spread, spread);
            } else {
                assert!(s.execute("paint.freeform.setPoint", &json!({"spread": 0.4})).is_err());
            }
            assert!(s.press_point.is_none());
            run(&mut s, "edit.undo", json!({}));
            assert!(s.press_point.is_none(), "history without a press creates no snapshot");
        }
    }
    let (mut s, _) = freeform_rect();
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    run(&mut s, "paint.freeform.selectPoint", json!({"index": 1}));
    s.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 120.0), v).unwrap();
    let saved = s.press_point;
    assert!(s.execute("edit.redo", &json!({})).is_err());
    assert_eq!(s.press_point, saved);
    s.drop_tool_press(v).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(1));
}
