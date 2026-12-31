//! Perspective Grid definition, presets and view options (`perspective.grid.get` / `define`,
//! `perspective.presets.*`, View → Perspective Grid toggles, the grid widgets).

use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::PerspectiveGrid;

use crate::*;

include!("support/perspgrid.rs");

/// A failed projection rolls back the shape and keeps the typing in progress as its own edit, with Real-time Drawing
/// and Editing off too.
#[test]
fn a_refused_drawing_in_perspective_keeps_the_typing() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    // The flat rectangle's left edge lies on the left plane's vanishing line.
    let rect = json!({"x": g.vp_left, "y": g.horizon + 100.0, "width": 20, "height": 10});
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "Original", "size": 20}))["id"].as_u64().unwrap());
    let text = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("the object should be text"),
    };
    let view = ViewInfo::default();
    s.prefs.real_time_drawing = false;
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id.0, "start": 0, "end": "Original".len()}));
    s.tool_text("Pending", view).unwrap();
    assert!(crate::cmd::typing_in_progress(&s));
    assert_eq!(text(&s), "Pending");
    let steps = undo_len(&s);

    let params = json!({"command": "shape.rectangle", "params": rect, "plane": "left", "snap": false});
    let error = s.execute("perspective.draw", &params).unwrap_err();
    assert!(error.to_string().contains("beyond the plane's horizon"), "{error}");
    assert!(!s.in_interaction());
    assert_eq!(text(&s), "Pending");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
    assert_eq!(undo_len(&s), steps + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(text(&s), "Original");
}

#[test]
fn a_refused_edit_preflight_preserves_the_outer_journal_notes() {
    let mut s = session();
    s.note_depth = s.depth;
    s.note_journal("outer", json!(true));
    let error = s.check_before_edit(|s| {
        s.note_journal("outer", json!(false));
        s.note_journal("preflight", json!(true));
        Err(crate::EngineError::Other("refused before editing".into()))
    });
    assert!(error.is_err());
    assert_eq!(s.journal_note, serde_json::from_value(json!({"outer": true})).unwrap());
}

/// A malformed drawing request is refused before it commits the typing in progress.
#[test]
fn a_malformed_drawing_request_leaves_typing_in_progress() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "Original", "size": 20}))["id"].as_u64().unwrap());
    let view = ViewInfo::default();
    s.prefs.real_time_drawing = false;
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id.0, "start": 0, "end": "Original".len()}));
    s.tool_text("Pending", view).unwrap();
    let steps = undo_len(&s);

    let params = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 20, "height": 10}, "plane": "sideways"});
    assert!(s.execute("perspective.draw", &params).is_err());
    assert!(s.execute("perspective.draw", &json!({"command": "text.create", "plane": "left"})).is_err());
    for (command, shape) in [
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10, "select": "no"})),
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10, "sides": 3})),
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 20})),
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": "wide", "height": 10})),
        ("shape.ellipse", json!({"x": 0, "y": 0, "width": 20, "height": 10, "anchors": 1})),
    ] {
        let params = json!({"command": command, "params": shape, "plane": "left"});
        assert!(s.execute("perspective.draw", &params).is_err(), "{params}");
        assert!(crate::cmd::typing_in_progress(&s), "{params}: the typing is still in progress");
    }

    assert_eq!(undo_len(&s), steps);
}

/// A script's savepoint can roll back a successful draw and restore all pending redo steps.
#[test]
fn a_perspective_drawing_keeps_redo_for_the_enclosing_script_savepoint() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 3}));
    let g = grid(&s);
    let at = [0.5 * (g.vp_left + g.vp_right), g.horizon + 100.0];
    let ids = [10, 40].map(|x| NodeId(run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap()));
    for _ in 0..ids.len() {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(s.doc().unwrap().history.redo.len(), ids.len());
    let save = crate::script::Savepoint::take(&mut s, "perspective.draw");
    let rect = json!({"x": at[0], "y": at[1], "width": 100, "height": 10});
    let params = json!({"command": "shape.rectangle", "params": rect, "plane": "left", "at": at, "snap": false});
    let drawn = NodeId(run(&mut s, "perspective.draw", params)["id"].as_u64().unwrap());
    assert!(s.doc().unwrap().doc.node(drawn).is_some());

    // Reject the result after the draw, as the script does when it exceeds its growth budget.
    assert!(save.restore(&mut s));
    assert!(s.doc().unwrap().doc.node(drawn).is_none());
    for id in ids {
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().selection.objects, [id]);
    }
}

/// Inside a script's savepoint, a refused projection leaves the undo and redo steps as they were
/// and the savepoint still holds the history.
#[test]
fn a_refused_drawing_inside_a_script_savepoint_leaves_its_history_as_it_was() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let g = grid(&s);
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "edit.undo", json!({}));
    let (undo, redo) = (undo_len(&s), s.doc().unwrap().history.redo.len());
    assert_eq!(redo, 1);
    let save = crate::script::Savepoint::take(&mut s, "perspective.draw");
    // The flat rectangle's left edge lies on the left plane's vanishing line.
    let rect = json!({"x": g.vp_left, "y": g.horizon + 100.0, "width": 20, "height": 10});
    let params = json!({"command": "shape.rectangle", "params": rect, "plane": "left", "snap": false});
    let error = s.execute("perspective.draw", &params).unwrap_err();
    assert!(error.to_string().contains("beyond the plane's horizon"), "{error}");

    let history = &s.doc().unwrap().history;
    assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));
    assert!(history.held, "the savepoint keeps its hold");
    save.keep(&mut s);
    assert!(!s.doc().unwrap().history.held);
}
