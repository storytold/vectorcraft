//! Swatches panel commands: moving swatches between colour groups, the panel menu's Add Used
//! Colors, Select All Unused, Merge, Ungroup and Sort by Kind, and colours following the
//! document's colour mode.

use serde_json::{Value, json};

use crate::*;

include!("support/swatchcmds.rs");

/// A run that finds no new color, while the Type tool is typing, still ends the typing session: the
/// typing is its own undo step.
#[test]
fn add_used_colors_with_no_new_color_ends_the_typing() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let v = ViewInfo::default();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Hello"}))["id"].as_u64().unwrap());
    run(&mut s, "swatch.addUsedColors", json!({}));
    s.select_tool("type", v).unwrap();
    let b = doc(&s).bounds_of(&[t], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
    }
    s.tool_text("!", v).unwrap();
    assert!(crate::cmd::typing_in_progress(&s));
    let steps = undo_len(&s);
    assert_eq!(run(&mut s, "swatch.addUsedColors", json!({})), json!({"added": [], "linked": 0}));
    assert!(!crate::cmd::typing_in_progress(&s));
    let labels: Vec<String> = s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    assert_eq!((labels.len(), labels.last().map(String::as_str)), (steps + 1, Some("Typing")));
}
