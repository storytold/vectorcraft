//! Undo and Redo while the button is held. The release leaves the steps to redo intact.

use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("support/undo_during_drag.rs");

/// The same while characters typed into the other type are not yet kept as a step: Undo takes
/// the typing back, and the frame's release leaves it to redo.
#[test]
fn undo_during_a_type_frame_drag_keeps_the_typing_step_to_redo() {
    let mut s = session();
    let view = ViewInfo::default();
    s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Apples", "size": 20})).unwrap();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 101.0, 95.0), view).unwrap();
    }
    let original_art = state(&s).2;
    s.tool_typed_text("Green ", view).unwrap();
    let typed_art = state(&s).2;
    assert_ne!(typed_art, original_art);

    send(&mut s, PointerKind::Down, 300.0);
    s.pointer(&PointerEvent::new(PointerKind::Drag, 450.0, 200.0), view).unwrap();
    assert!(s.tool_busy() && cmd::typing_in_progress(&s));

    s.execute("edit.undo", &json!({})).unwrap();
    let undone = state(&s);
    assert_eq!(undone.2, original_art);
    s.pointer(&PointerEvent::new(PointerKind::Up, 450.0, 200.0), view).unwrap();
    assert_eq!(state(&s), undone);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&s).2, typed_art);
}
