//! Edits of blend keys that Align to Path turns, with the coordinates where the canvas draws the
//! keys (`drawn`): the edited points land where they are sent, the others stay where they are
//! drawn, and each edit is one undo step.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_object;

use crate::*;

include!("support/turnedkeys.rs");

/// A preview's params take `drawn` when an object they name, or one of the selection when they name
/// none, is drawn turned. A command without the param and a `drawn` already given stay as they are.
#[test]
fn a_preview_is_marked_drawn_by_the_objects_it_edits() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let doc = s.doc().unwrap().doc.clone();
    let of = |id: NodeId| {
        let mut selection = Selection::default();
        selection.add(id);
        selection
    };
    for (cmd, params, selected, marked) in [
        ("object.transform", json!({}), bar, true),
        ("object.transform", json!({}), plain, false),
        ("object.transform", json!({"ids": [plain.0, bar.0]}), plain, true),
        ("object.transform", json!({"ids": [plain.0]}), bar, false),
        ("path.moveAnchor", json!({"id": bar.0}), plain, true),
        ("path.moveHandles", json!({"handles": [{"id": plain.0}, {"id": bar.0}]}), plain, true),
        ("path.moveAnchors", json!({"meshPoints": [{"id": plain.0}]}), bar, true),
        ("path.reshapeSegment", json!({"id": plain.0, "with": [{"id": bar.0}]}), plain, true),
        ("object.transform", json!({"drawn": false}), bar, false),
        ("object.transform", json!({"drawn": null}), bar, false),
        ("object.transform", json!([bar.0]), bar, false),
        ("shape.rectangle", json!({}), bar, false),
    ] {
        let mut p = params.clone();
        crate::cmd::oncanvas::mark_drawn(cmd, &mut p, &doc, &of(selected));
        let mut want = params;
        if marked {
            want["drawn"] = json!(true);
        }
        assert_eq!(p, want, "{cmd}");
    }
}

/// A command run while type is being typed first keeps the typing as its own step. The turned key it
/// edits still keeps its placement.
#[test]
fn an_edit_of_a_turned_key_during_typing_keeps_its_turn() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for real_time in [true, false] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let text = id_of(&s.execute("text.create", &json!({"x": 500, "y": 400, "text": "A", "size": 20})).unwrap());
        s.prefs.real_time_drawing = real_time;
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        let b = s.doc().unwrap().doc.bounds_of(&[text], false).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        s.tool_text("B", v).unwrap();
        assert!(crate::cmd::typing_in_progress(&s), "real time {real_time}");
        let at = drawn(&s, bar);
        let to = at[1] + craft_geom::Vec2::new(0.0, 30.0);
        s.execute("path.moveAnchor", &json!({"id": bar.0, "anchor": 1, "x": to.x, "y": to.y, "drawn": true})).unwrap();
        assert_at(&drawn(&s, bar), &with_moved(&at, &[1], (0.0, 30.0)), &format!("real time {real_time}"));
        let labels: Vec<_> = s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
        assert_eq!(labels[labels.len() - 2], "Typing", "real time {real_time}: {labels:?}");
    }
}
