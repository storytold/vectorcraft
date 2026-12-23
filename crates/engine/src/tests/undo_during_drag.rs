//! Undo and Redo while the button is held. The release leaves the steps to redo intact.

use craft_geom::Point;
use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, catalog};

use crate::*;

fn send(s: &mut Session, kind: PointerKind, x: f64) {
    s.pointer(&PointerEvent::new(kind, x, 100.0), ViewInfo::default()).unwrap();
}

/// Two overlapping selected rectangles, then a step that draws a third one away from them.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x: i32, y: i32| s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 80, "height": 40})).unwrap()["id"].clone();
    let pair = [rect(80, 80), rect(120, 80)];
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 500, "y": 500, "width": 40, "height": 40})).unwrap();
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    s
}

/// The undo and redo steps' labels, and the art.
type State = (Vec<String>, Vec<String>, Vec<std::sync::Arc<vectorcraft_doc::Node>>);

fn state(s: &Session) -> State {
    let st = s.doc().unwrap();
    let labels = |steps: &[HistoryEntry]| steps.iter().map(|e| e.label.clone()).collect();
    (labels(&st.history.undo), labels(&st.history.redo), st.doc.layers.clone())
}

/// Press at `from` with `tool` and drag, leaving the button held.
fn hold(s: &mut Session, tool: &str, from: f64) {
    s.select_tool(tool, ViewInfo::default()).unwrap();
    send(s, PointerKind::Move, from);
    s.tool_poll(ViewInfo::default(), true).unwrap();
    send(s, PointerKind::Down, from);
    for x in [from + 40.0, from + 80.0, from + 160.0] {
        send(s, PointerKind::Drag, x);
    }
}

#[test]
fn undo_during_any_tools_drag_keeps_the_steps_to_redo() {
    for tool in catalog::all_tools() {
        // From outside the rectangles, and from inside one.
        for from in [60.0, 100.0] {
            let mut s = session();
            hold(&mut s, tool.id, from);
            s.execute("edit.undo", &json!({})).unwrap();
            let undone = state(&s);
            assert!(!undone.1.is_empty());
            send(&mut s, PointerKind::Drag, from + 170.0);
            send(&mut s, PointerKind::Up, from + 170.0);
            s.tool_poll(ViewInfo::default(), true).unwrap();
            assert_eq!(state(&s), undone, "{} from {from}", tool.id);
        }
    }
}

/// A type frame dragged out while other type is being edited is dropped by Undo too.
#[test]
fn undo_during_a_type_frame_drag_keeps_the_steps_to_redo_while_editing() {
    let mut s = session();
    let view = ViewInfo::default();
    s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Apples", "size": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 600, "y": 500, "width": 40, "height": 40})).unwrap();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 101.0, 95.0), view).unwrap();
    }
    send(&mut s, PointerKind::Down, 300.0);
    s.pointer(&PointerEvent::new(PointerKind::Drag, 450.0, 200.0), view).unwrap();
    assert!(s.tool_busy() && s.tool_wants_text());

    s.execute("edit.undo", &json!({})).unwrap();
    let undone = state(&s);
    assert!(!undone.1.is_empty());
    s.pointer(&PointerEvent::new(PointerKind::Up, 450.0, 200.0), view).unwrap();
    assert_eq!(state(&s), undone);
}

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

/// A Measure drag edits nothing, so Undo leaves it going and its release measures as without the Undo.
#[test]
fn a_measure_drag_finishes_after_undo() {
    let mut baseline = session();
    hold(&mut baseline, "measure", 300.0);
    let held = baseline.tool_options()["distance"].as_f64().unwrap();
    send(&mut baseline, PointerKind::Up, 500.0);
    let measured = baseline.tool_options();
    assert!(measured["distance"].as_f64().unwrap() > held);

    let mut s = session();
    hold(&mut s, "measure", 300.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.tool_busy());
    send(&mut s, PointerKind::Up, 500.0);
    assert_eq!(s.tool_options(), measured);
}

/// A marquee selects from the restored document on release, even if the history command fails.
fn marquee_after_history(tool: &str) {
    for command in ["edit.undo", "edit.redo", "command.batch", "empty undo", "empty redo"] {
        let mut s = session();
        let expected: std::collections::BTreeSet<_> = s.doc().unwrap().selection.objects.iter().copied().collect();
        if command == "edit.redo" {
            s.execute("edit.undo", &json!({})).unwrap();
        } else if command.starts_with("empty") {
            s.execute("edit.clearHistory", &json!({})).unwrap();
        }
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool(tool, ViewInfo::default()).unwrap();
        for (kind, x, y) in [(PointerKind::Down, 60.0, 60.0), (PointerKind::Drag, 240.0, 150.0)] {
            s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
        }
        assert!(s.tool_busy());
        let result = match command {
            "command.batch" => s.execute(command, &json!({"commands": [{"command": "edit.undo"}]})),
            "empty undo" => s.execute("edit.undo", &json!({})),
            "empty redo" => s.execute("edit.redo", &json!({})),
            _ => s.execute(command, &json!({})),
        };
        assert_eq!(result.is_err(), command.starts_with("empty"), "{command}: {result:?}");
        let after = state(&s);
        assert!(s.tool_busy(), "{command} keeps the marquee");
        s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 160.0), ViewInfo::default()).unwrap();
        assert!(!s.tool_busy());
        let selected: std::collections::BTreeSet<_> = s.doc().unwrap().selection.objects.iter().copied().collect();
        assert_eq!(selected, expected, "{command}");
        assert_eq!(state(&s), after, "{command} records no edit on release");
    }
}

#[test]
fn a_selection_marquee_finishes_after_history_commands() {
    marquee_after_history("selection");
}

#[test]
fn a_direct_selection_marquee_finishes_after_history_commands() {
    marquee_after_history("directSelection");
}

#[test]
fn a_group_selection_marquee_finishes_after_history_commands() {
    marquee_after_history("groupSelection");
}

/// A frame drawn with loaded text is a document edit, even though it looks like a marquee.
#[test]
fn undo_during_loaded_text_placement_keeps_the_steps_to_redo() {
    for (tool, undo) in [("selection", false), ("selection", true), ("type", false), ("type", true)] {
        let mut s = session();
        let view = ViewInfo::default();
        let params = json!({
            "x": 50, "y": 50, "text": "Words that overflow the frame. ".repeat(4),
            "size": 20, "area": {"width": 100, "height": 40}
        });
        let text = s.execute("text.create", &params).unwrap()["id"].clone();
        s.execute("shape.rectangle", &json!({"x": 600, "y": 500, "width": 40, "height": 40})).unwrap();
        s.execute("select.set", &json!({"ids": [text]})).unwrap();
        s.select_tool(tool, view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 150.0, 90.0 - vectorcraft_tools::text::PORT_RISE_PX), view).unwrap();
        }
        assert_eq!(s.cursor(Point::new(300.0, 300.0), Mods::default(), view), vectorcraft_tools::Cursor::LoadedText, "{tool}");
        for (kind, x, y) in [(PointerKind::Down, 300.0, 300.0), (PointerKind::Drag, 450.0, 400.0)] {
            s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
        }
        assert!(s.tool_busy());
        if undo {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let after = state(&s);
        s.pointer(&PointerEvent::new(PointerKind::Up, 450.0, 400.0), view).unwrap();
        if undo {
            assert_eq!(state(&s), after, "{tool}: Undo drops the placement");
            assert!(s.doc().unwrap().doc.text_threads.is_empty());
        } else {
            assert_ne!(state(&s).2, after.2, "{tool}: the uninterrupted release places the text");
            assert!(!s.doc().unwrap().doc.text_threads.is_empty());
        }
    }
}

/// The stroke a Blob Brush drag was drawing goes with the Undo, and Redo brings back the step it
/// undid. The next stroke is drawn as ever.
#[test]
fn undo_during_a_blob_brush_stroke_drops_the_stroke() {
    let mut s = session();
    let before = state(&s);
    hold(&mut s, "blobBrush", 300.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.tool_busy(), "the stroke is dropped");
    send(&mut s, PointerKind::Up, 500.0);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&s), before);
    hold(&mut s, "blobBrush", 300.0);
    send(&mut s, PointerKind::Up, 500.0);
    assert_eq!(state(&s).0.len(), before.0.len() + 1);
}

/// Redo, and an Undo inside a batch, drop the stroke too; another command leaves it be.
#[test]
fn a_redo_or_a_batched_undo_drops_the_stroke_and_another_command_keeps_it() {
    let batch = json!({"commands": [{"command": "edit.undo"}]});
    for (id, params, dropped) in [("edit.redo", json!({}), true), ("command.batch", batch, true), ("layer.new", json!({}), false)] {
        let mut s = session();
        s.execute("edit.undo", &json!({})).unwrap();
        hold(&mut s, "blobBrush", 300.0);
        s.execute(id, &params).unwrap();
        let after = state(&s);
        send(&mut s, PointerKind::Up, 500.0);
        assert_eq!(state(&s) == after, dropped, "{id}");
    }
}

/// A canceled undo group puts back its own edits and leaves the stroke after them be; a `move`
/// sent while the button is held does not hide the stroke from Undo.
#[test]
fn a_canceled_undo_group_keeps_the_stroke_and_a_move_does_not_hide_it() {
    let mut s = session();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    hold(&mut s, "blobBrush", 300.0);
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.tool_busy(), "the stroke goes on");
    let mut s = session();
    hold(&mut s, "blobBrush", 300.0);
    send(&mut s, PointerKind::Move, 470.0);
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = state(&s);
    send(&mut s, PointerKind::Up, 480.0);
    assert_eq!(state(&s), undone);
}

/// With nothing to undo, the stroke goes on.
#[test]
fn an_undo_with_no_step_leaves_the_stroke() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    hold(&mut s, "blobBrush", 300.0);
    assert!(s.execute("edit.undo", &json!({})).is_err());
    send(&mut s, PointerKind::Up, 500.0);
    assert_eq!(state(&s).0.len(), 1);
}
