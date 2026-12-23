//! Undo steps that move, transform, paint, delete or add art name the objects they acted on:
//! one object by its own name or its kind, several by count.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::history::{Acted, step_subject};
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap();
    NodeId(id)
}

fn select(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
}

/// The newest undo step's label and its English name.
fn last(s: &Session) -> (String, String) {
    let e = s.doc().unwrap().history.undo.last().unwrap();
    (e.label.clone(), e.described())
}

/// One object is named by its own name in quotes, or by its kind when it has none.
#[test]
fn one_object_is_named_by_its_kind_or_its_own_name() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "object.nudge", json!({"dx": 1, "dy": 0}));
    assert_eq!(last(&s), ("Move".into(), "Move Rectangle".into()));
    run(&mut s, "layer.setProps", json!({"ids": [a.0], "name": "Logo"}));
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    assert_eq!(last(&s), ("Move".into(), "Move “Logo”".into()));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    assert_eq!(last(&s), ("Fill Color".into(), "Fill Color “Logo”".into()));
    // A name of spaces is no name.
    run(&mut s, "layer.setProps", json!({"ids": [a.0], "name": "  "}));
    run(&mut s, "object.rotate", json!({"angle": 10}));
    assert_eq!(last(&s).1, "Rotate Rectangle");
}

/// A name longer than [`SUBJECT_NAME_CHARS`] is cut short and ends in an ellipsis.
#[test]
fn a_long_name_is_cut_short() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let long = "N".repeat(SUBJECT_NAME_CHARS + 5);
    run(&mut s, "layer.setProps", json!({"ids": [a.0], "name": long}));
    select(&mut s, &[a]);
    run(&mut s, "object.nudge", json!({"dx": 0, "dy": 1}));
    let Some(StepSubject::One { name, built_in: false }) = s.doc().unwrap().history.undo.last().unwrap().subject().cloned() else {
        panic!("one named object: {:?}", last(&s));
    };
    assert_eq!(name.chars().count(), SUBJECT_NAME_CHARS);
    assert!(name.ends_with('…') && long.starts_with(name.trim_end_matches('…')), "{name}");
}

/// Several objects are named by their count.
#[test]
fn several_objects_are_named_by_count() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 10.0), rect(&mut s, 50.0), rect(&mut s, 90.0));
    select(&mut s, &[a, b, c]);
    run(&mut s, "object.scale", json!({"sx": 150, "sy": 150}));
    assert_eq!(last(&s), ("Scale".into(), "Scale 3 Objects".into()));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    assert_eq!(last(&s).1, "Stroke Color 3 Objects");
    select(&mut s, &[a, b]);
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(last(&s), ("Clear".into(), "Clear 2 Objects".into()));
}

/// A fill step leaves its label plain when only one of two selected rectangles takes a new color.
#[test]
fn a_fill_step_checks_that_every_selected_object_changed() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    select(&mut s, &[a, b]);
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let after = &s.doc().unwrap().doc;
    assert_eq!(after.node(a), before.node(a));
    assert_ne!(after.node(b), before.node(b));
    assert_eq!(last(&s).1, "Fill Color");
}

/// A move with copying names the new rectangle and leaves the original untouched.
#[test]
fn a_move_with_copy_names_the_copied_rectangle() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0, "copy": true}));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(a), before.node(a));
    assert_eq!(st.selection.objects.len(), 1);
    assert!(before.node(st.selection.objects[0]).is_none());
    assert_eq!(last(&s), ("Move".into(), "Move Rectangle".into()));
}

/// A move with multiple copies counts them when insertion shifts an original's index path.
#[test]
fn a_move_with_copy_counts_the_copies_when_original_paths_shift() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0, "copy": true}));
    assert_eq!(last(&s), ("Move".into(), "Move 2 Objects".into()));
}

/// A move with copying counts both copies when their originals start without a lookup cache.
#[test]
fn a_move_with_copy_counts_copies_without_a_lookup_cache() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    let before = s.doc().unwrap().doc.clone();
    before.drop_lookup_cache();
    assert!(!before.has_lookup_cache());
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0, "copy": true}));
    assert_eq!(last(&s), ("Move".into(), "Move 2 Objects".into()));
    let st = s.doc().unwrap();
    let entry = st.history.undo.last().unwrap();
    assert!(!entry.doc.has_lookup_cache());
    assert_eq!(step_subject("Move", &entry.doc, &entry.selection, &st.doc, &st.selection), Some(("Move", StepSubject::Many(2), Acted::Added)));
}

/// A paste or a duplicate names the objects it added.
#[test]
fn pasted_and_duplicated_objects_are_named() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "edit.paste", json!({}));
    assert_eq!(last(&s), ("Paste".into(), "Paste Rectangle".into()));
    let pasted = s.doc().unwrap().selection.objects.clone();
    assert!(!pasted.contains(&a), "the paste selects the copy");
    select(&mut s, &[a]);
    run(&mut s, "edit.duplicate", json!({}));
    assert_eq!(last(&s), ("Duplicate".into(), "Duplicate Rectangle".into()));
}

/// Pasting a rectangle and a locked ruler guide keeps the plain step label.
#[test]
fn a_paste_with_a_deselected_guide_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 120}));
    select(&mut s, &[a]);
    run(&mut s, "guide.select", json!({"indexes": [0], "toggle": true}));
    assert_eq!(run(&mut s, "edit.copy", json!({}))["guides"], 1);
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    run(&mut s, "edit.paste", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.ruler_guides().len(), 2);
    assert_eq!(st.selection.objects.len(), 1);
    assert!(!st.selection.objects.contains(&a));
    assert!(st.selection.guides.is_empty());
    assert_eq!(last(&s), ("Paste".into(), "Paste".into()));
}

/// Pasting an artboard with its artwork keeps the plain step label.
#[test]
fn an_artboard_paste_keeps_a_plain_label() {
    let mut s = session();
    rect(&mut s, 10.0);
    let boards = s.doc().unwrap().doc.artboards.len();
    assert_eq!(run(&mut s, "artboard.copy", json!({"index": 0, "art": true}))["copied"], 1);
    run(&mut s, "edit.paste", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.artboards.len(), boards + 1);
    assert_eq!(st.selection.objects.len(), 1);
    assert_eq!(last(&s), ("Paste".into(), "Paste".into()));
}

/// A command given its objects by id leaves its step named by the command alone, even when the
/// selected objects are among them.
#[test]
fn a_step_on_objects_given_by_id_names_none() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    run(&mut s, "paint.setFill", json!({"id": b.0, "objectOnly": true, "color": "#00ff00"}));
    assert_eq!(s.doc().unwrap().selection.objects, [a], "the selection stays");
    assert_eq!(last(&s), ("Fill Color".into(), "Fill Color".into()));
    run(&mut s, "edit.clear", json!({"ids": [a.0, b.0]}));
    assert_eq!(last(&s), ("Clear".into(), "Clear".into()));
    // The same command on the selection names it.
    let c = rect(&mut s, 90.0);
    select(&mut s, &[c]);
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(last(&s).1, "Clear Rectangle");
}

/// When a command that a plug-in calls panics, later steps still name their objects.
#[test]
fn a_panicking_nested_command_leaves_later_steps_their_names() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    for (id, p) in [("object.transform", json!({"ids": [a.0], "matrix": [1, 0, 0, 1, 5, 0]})), ("document.inspect", json!({"ids": [a.0]}))] {
        // As `Session::plugin_call` does: nested, with the panic caught around the command.
        let depth = s.depth;
        s.depth += 1;
        let r = crate::guard::catch_panic(|| s.execute_with(id, &p, |_, _, _| panic!("boom")));
        s.depth = depth;
        assert!(matches!(&r, Err(msg) if msg == "boom"), "{id}: {r:?}");
        assert!(!s.suppress_step_subject, "{id}");
        assert!(!s.reading, "{id}");
    }
    run(&mut s, "object.nudge", json!({"dx": 1, "dy": 0}));
    assert_eq!(last(&s).1, "Move Rectangle");
}

/// A kept preview that acted on objects given by id names none.
#[test]
fn a_preview_on_objects_given_by_id_keeps_a_plain_label_when_committed() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Transform").unwrap();
    s.preview("object.transform", &json!({"ids": [a.0, b.0], "matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    s.commit_interaction().unwrap();
    let st = s.doc().unwrap();
    assert_ne!(st.doc.node(a), before.node(a));
    assert_ne!(st.doc.node(b), before.node(b));
    assert_eq!(st.selection.objects, [a]);
    assert_eq!(last(&s), ("Transform".into(), "Transform".into()));
}

/// A move preview names the rectangle it moved.
#[test]
fn a_move_preview_names_its_rectangle() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.commit_interaction().unwrap();
    assert_ne!(s.doc().unwrap().doc.node(a), before.node(a));
    assert_eq!(last(&s), ("Move".into(), "Move Rectangle".into()));
}

/// A move preview that moves the original and selects a new copy keeps the plain label.
#[test]
fn a_move_preview_that_moves_and_copies_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview(
        "command.batch",
        &json!({"commands": [
            {"command": "object.move", "params": {"dx": 5, "dy": 0}},
            {"command": "object.move", "params": {"dx": 10, "dy": 0, "copy": true}}
        ]}),
    )
    .unwrap();
    s.commit_interaction().unwrap();
    let st = s.doc().unwrap();
    assert_ne!(st.doc.node(a), before.node(a));
    assert_eq!(st.selection.objects.len(), 1);
    assert!(before.node(st.selection.objects[0]).is_none());
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
}

/// Two pastes separated by a deselection in one preview keep the plain label.
#[test]
fn a_preview_that_pastes_twice_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "select.none", json!({}));
    s.begin_interaction("Paste").unwrap();
    s.preview(
        "command.batch",
        &json!({"commands": [
            {"command": "edit.paste", "params": {}},
            {"command": "select.none", "params": {}},
            {"command": "edit.paste", "params": {}}
        ]}),
    )
    .unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), ("Paste".into(), "Paste".into()));
}

/// A paste preview that keeps only one of two pasted rectangles selected keeps the plain label.
#[test]
fn a_paste_preview_with_only_one_copy_selected_keeps_a_plain_label() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "select.none", json!({}));
    let first = s.doc().unwrap().doc.peek_next_id();
    s.begin_interaction("Paste").unwrap();
    let reply = s
        .preview(
            "command.batch",
            &json!({"commands": [
                {"command": "edit.paste", "params": {}},
                {"command": "select.set", "params": {"ids": [first]}}
            ]}),
        )
        .unwrap();
    let pasted = reply["results"][0]["ids"].as_array().unwrap();
    assert_eq!(pasted.len(), 2);
    assert_eq!(pasted[0].as_u64(), Some(first));
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(first)]);
    assert_eq!(last(&s), ("Paste".into(), "Paste".into()));
}

/// A matrix preview names the rectangle changed or copied by the gesture.
#[test]
fn affine_gestures_name_their_rectangle() {
    for (label, matrix) in [
        ("Move", [1, 0, 0, 1, 5, 0]),
        ("Rotate", [0, 1, -1, 0, 100, 0]),
        ("Scale", [2, 0, 0, 2, 0, 0]),
        ("Reflect", [-1, 0, 0, 1, 100, 0]),
        ("Shear", [1, 0, 1, 1, 0, 0]),
        ("Transform", [2, 0, 0, 2, 5, 0]),
        ("Copy", [1, 0, 0, 1, 50, 0]),
    ] {
        let mut s = session();
        let a = rect(&mut s, 10.0);
        select(&mut s, &[a]);
        s.begin_interaction(label).unwrap();
        s.preview("object.transform", &json!({"matrix": matrix, "copy": label == "Copy"})).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(last(&s), (label.into(), format!("{label} Rectangle")));
    }
}

/// A move preview that also draws a rectangle keeps the plain label.
#[test]
fn a_move_preview_that_draws_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    let reply = s
        .preview(
            "command.batch",
            &json!({"commands": [
                {"command": "object.move", "params": {"dx": 5, "dy": 0}},
                {"command": "shape.rectangle", "params": {"x": 50, "y": 10, "width": 20, "height": 20, "select": false}}
            ]}),
        )
        .unwrap();
    let b = NodeId(reply["results"][1]["id"].as_u64().unwrap());
    s.commit_interaction().unwrap();
    let st = s.doc().unwrap();
    assert_ne!(st.doc.node(a), before.node(a));
    assert!(st.doc.node(b).is_some());
    assert_eq!(st.selection.objects, [a]);
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
    run(&mut s, "edit.undo", json!({}));
    let after = &s.doc().unwrap().doc;
    assert_eq!(after.node(a), before.node(a));
    assert!(after.node(b).is_none());
}

/// A matrix preview with a same-named effect edit keeps the plain label.
#[test]
fn an_effect_in_a_transform_preview_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    s.begin_interaction("Transform").unwrap();
    s.preview(
        "command.batch",
        &json!({"commands": [
            {"command": "object.transform", "params": {"matrix": [1, 0, 0, 1, 5, 0]}},
            {"command": "effect.apply", "params": {"effect": "distort.transform"}}
        ]}),
    )
    .unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), ("Transform".into(), "Transform".into()));
}

/// A kept preview whose edits started from different selections names none.
#[test]
fn a_preview_that_moves_different_selections_keeps_a_plain_label() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview(
        "command.batch",
        &json!({"commands": [
            {"command": "object.move", "params": {"dx": 5, "dy": 0}},
            {"command": "select.set", "params": {"ids": [b.0]}},
            {"command": "object.move", "params": {"dx": 5, "dy": 0}}
        ]}),
    )
    .unwrap();
    s.commit_interaction().unwrap();
    let st = s.doc().unwrap();
    assert_ne!(st.doc.node(a), before.node(a));
    assert_ne!(st.doc.node(b), before.node(b));
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
}

/// A whole-path selection followed by a previewed anchor move keeps the plain label.
#[test]
fn a_preview_that_switches_to_an_anchor_keeps_a_plain_label() {
    let mut s = session();
    let path = run(&mut s, "path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 50, "y": 20}]}));
    let id = NodeId(path["id"].as_u64().unwrap());
    select(&mut s, &[id]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview(
        "command.batch",
        &json!({"commands": [
            {"command": "select.anchors", "params": {"id": id.0, "anchors": [[0, 0]]}},
            {"command": "object.move", "params": {"dx": 5, "dy": 0}}
        ]}),
    )
    .unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [id]);
    assert!(s.doc().unwrap().selection.anchors.contains_key(&id));
    s.commit_interaction().unwrap();
    assert_ne!(s.doc().unwrap().doc.node(id), before.node(id));
    assert_eq!(last(&s).1, "Move");
}

/// An explicit paint command keeps its own label plain while a resumed move names its rectangle.
#[test]
fn a_resumed_move_names_its_rectangle_after_an_explicit_paint_command() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "prefs.set", json!({"key": "realTimeDrawing", "value": true}));
    s.begin_interaction("Move").unwrap();
    s.active_mut().unwrap().interaction.as_mut().unwrap().tool = true;
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    run(&mut s, "paint.setFill", json!({"id": a.0, "objectOnly": true, "color": "#ff0000"}));
    assert_eq!(last(&s).1, "Fill Color");
    s.commit_interaction().unwrap();
    assert_eq!(last(&s).1, "Move Rectangle");
}

/// A move that shifts only pattern tiles keeps the plain label as a command or a preview.
#[test]
fn a_pattern_only_move_keeps_a_plain_label() {
    let mut s = session();
    let tile = rect(&mut s, 10.0);
    select(&mut s, &[tile]);
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let a = rect(&mut s, 50.0);
    select(&mut s, &[a]);
    run(&mut s, "paint.setFill", json!({"swatch": "Dots"}));
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Move").unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0], "objects": false, "patterns": true})).unwrap();
    s.commit_interaction().unwrap();
    let (was, now) = (before.node(a).unwrap(), s.doc().unwrap().doc.node(a).unwrap());
    assert_eq!(was.kind, now.kind);
    assert_ne!(was.appearance.fill_paint(), now.appearance.fill_paint());
    assert_eq!(last(&s).1, "Move");
    let paint = now.appearance.fill_paint();
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0, "objects": false, "patterns": true}));
    assert_ne!(s.doc().unwrap().doc.node(a).unwrap().appearance.fill_paint(), paint);
    assert_eq!(last(&s).1, "Move");
}

/// Painting a character range leaves the text object's name out of the step.
#[test]
fn a_fill_on_selected_characters_keeps_a_plain_label() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hello"}))["id"].as_u64().unwrap());
    run(&mut s, "layer.setProps", json!({"ids": [t.0], "name": "Headline"}));
    select(&mut s, &[t]);
    s.select_tool("type", crate::tooling::ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": t.0, "anchor": 2, "caret": 5}));
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "paint.setFill", json!({"color": "#800080"}));
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, [t]);
    assert_ne!(st.doc.node(t), before.node(t));
    assert_eq!(last(&s).1, "Fill Color");
}

/// A preview that replaced one on objects given by id names the selection it acted on.
#[test]
fn replacing_a_preview_discards_its_subject_suppression() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    s.begin_interaction("Transform").unwrap();
    s.preview("object.transform", &json!({"ids": [a.0, b.0], "matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 10, 0]})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().doc.node(b), before.node(b));
    assert_eq!(last(&s), ("Transform".into(), "Transform Rectangle".into()));
}

/// An object deleted from inside a group is named, as one deleted from a layer is.
#[test]
fn an_object_cleared_from_a_group_is_named() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    run(&mut s, "object.group", json!({}));
    select(&mut s, &[a]);
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(last(&s), ("Clear".into(), "Clear Rectangle".into()));
}

/// Moving or clearing a group selected with one of its members keeps the plain label.
#[test]
fn a_group_selected_with_its_member_keeps_a_plain_label() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    run(&mut s, "object.group", json!({}));
    let group = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[a, group]);
    assert_eq!(s.doc().unwrap().selection.objects, [a, group]);
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    assert_ne!(s.doc().unwrap().doc.node(a), before.node(a));
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
    select(&mut s, &[group, a]);
    run(&mut s, "edit.clear", json!({}));
    assert!(s.doc().unwrap().doc.node(group).is_none());
    assert_eq!(last(&s), ("Clear".into(), "Clear".into()));
}

/// Canceling a scope that joined an undo group puts back the objects the group's step named.
#[test]
fn a_canceled_joined_scope_keeps_the_objects_the_step_named() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    s.begin_undo_group();
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    let scope = s.begin_undo_scope().expect("a document");
    select(&mut s, &[b]);
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    assert_eq!(last(&s).1, "Move", "the group's step moved two objects");
    s.end_undo_scope(scope, true);
    s.end_undo_group(false);
    assert_eq!(last(&s), ("Move".into(), "Move Rectangle".into()));
}

/// Steps outside the families keep their plain names, and so does a step renamed after it was
/// recorded.
#[test]
fn other_and_renamed_steps_keep_their_names() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    assert_eq!(last(&s).0, last(&s).1, "a new shape is named by its tool");
    select(&mut s, &[a]);
    run(&mut s, "object.nudge", json!({"dx": 1, "dy": 0}));
    let e = s.doc_mut().unwrap().history.undo.last_mut().unwrap();
    e.label = "Something Else".into();
    assert_eq!((e.subject(), e.described()), (None, "Something Else".to_string()));
}

/// A step that applies an effect named like a step of the families keeps the effect's name.
#[test]
fn an_effect_step_keeps_the_effect_name() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "effect.apply", json!({"effect": "distort.transform"}));
    let e = s.doc().unwrap().history.undo.last().unwrap();
    assert_eq!((e.label.as_str(), e.effect()), ("Transform", Some("distort.transform")));
    assert_eq!(last(&s), ("Transform".into(), "Transform".into()));
}

/// Editing a group's own fill row names the group and leaves its members untouched.
#[test]
fn a_fill_step_names_the_group_whose_own_fill_changed() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let st = s.doc().unwrap();
    assert_ne!(st.doc.node(group).unwrap().appearance, before.node(group).unwrap().appearance);
    for id in [a, b] {
        assert_eq!(st.doc.node(id), before.node(id));
    }
    assert_eq!(last(&s), ("Fill Color".into(), "Fill Color Group".into()));
}

/// A group with no change of its own is named only when all of its members changed.
#[test]
fn a_group_is_named_only_when_the_step_changed_all_of_it() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a, b]);
    run(&mut s, "object.group", json!({}));
    let group = s.doc().unwrap().selection.objects.clone();
    assert_eq!(group.len(), 1, "the group is selected");
    run(&mut s, "object.move", json!({"dx": 2, "dy": 0}));
    assert_eq!(last(&s).1, "Move Group");
    let doc = s.doc().unwrap().doc.clone();
    let sel = s.doc().unwrap().selection.clone();
    let mut one = (*doc).clone();
    one.node_mut(a).expect("a member").opacity = 0.5;
    assert_eq!(step_subject("Move", &doc, &sel, &one, &sel), None, "one member changed");
    one.node_mut(b).expect("a member");
    assert_eq!(step_subject("Move", &doc, &sel, &one, &sel), None, "one member was copied without a change");
    one.node_mut(b).expect("a member").opacity = 0.5;
    assert_eq!(
        step_subject("Move", &doc, &sel, &one, &sel),
        Some(("Move", StepSubject::One { name: "Group".into(), built_in: true }, Acted::Changed))
    );
}

/// A nested group keeps the plain label when one of its descendants stays unchanged.
#[test]
fn a_nested_group_checks_changes_to_its_descendants() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 10.0), rect(&mut s, 50.0), rect(&mut s, 90.0));
    select(&mut s, &[a, b]);
    run(&mut s, "object.group", json!({}));
    let inner = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[inner, c]);
    run(&mut s, "object.group", json!({}));
    let st = s.doc().unwrap();
    let mut after = (*st.doc).clone();
    after.node_mut(a).unwrap().opacity = 0.5;
    after.node_mut(c).unwrap().opacity = 0.5;
    assert_eq!(step_subject("Move", &st.doc, &st.selection, &after, &st.selection), None);
    after.node_mut(b).unwrap().opacity = 0.5;
    assert!(step_subject("Move", &st.doc, &st.selection, &after, &st.selection).is_some());

    let members = after.node_mut(inner).unwrap().children_mut().unwrap();
    members.swap(0, 1);
    assert_eq!(step_subject("Move", &st.doc, &st.selection, &after, &st.selection), None, "members changed positions");
    after.node_mut(inner).unwrap().children_mut().unwrap().pop().unwrap();
    assert_eq!(step_subject("Move", &st.doc, &st.selection, &after, &st.selection), None, "a member is missing");
}

/// A masked leaf keeps the plain label when checking it would compare mask artwork.
#[test]
fn a_masked_leaf_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    let st = s.doc().unwrap();
    let mut before = (*st.doc).clone();
    let node = before.node_mut(a).unwrap();
    let mask = vectorcraft_doc::OpacityMask::new(node.clone(), true);
    node.extras_mut().mask = Some(Box::new(mask));
    let mut after = before.clone();
    after.node_mut(a).unwrap().opacity = 0.5;
    assert_eq!(step_subject("Move", &before, &st.selection, &after, &st.selection), None);
}

/// A selection of up to 16 objects is counted; a larger one is not looked up, and its step keeps
/// the command's name.
#[test]
fn a_large_selection_is_not_looked_up() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..17).map(|i| rect(&mut s, f64::from(i) * 2.0)).collect();
    select(&mut s, &ids[..16]);
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    assert_eq!(last(&s).1, "Move 16 Objects");
    select(&mut s, &ids);
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
}

/// An undo group keeps naming its objects while each of its edits acts on the same ones, and names
/// none once an edit acts on others.
#[test]
fn an_undo_group_names_its_objects_while_its_edits_agree() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[a]);
    s.begin_undo_group();
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    assert_eq!(last(&s), ("Move".into(), "Move Rectangle".into()));
    select(&mut s, &[b]);
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    s.end_undo_group(false);
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
}

/// An undo group that moves and recolors the same rectangle keeps the plain label.
#[test]
fn an_undo_group_with_different_actions_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    s.begin_undo_group();
    run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    s.end_undo_group(false);
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
}

/// An undo group that moves an original and creates a copy keeps the plain label.
#[test]
fn an_undo_group_with_a_move_and_a_copy_keeps_a_plain_label() {
    for copy_first in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 10.0);
        select(&mut s, &[a]);
        s.begin_undo_group();
        run(&mut s, "object.move", json!({"dx": 5, "dy": 0, "copy": copy_first}));
        assert_eq!(last(&s).1, "Move Rectangle");
        select(&mut s, &[a]);
        run(&mut s, "object.move", json!({"dx": 5, "dy": 0, "copy": !copy_first}));
        s.end_undo_group(false);
        assert_eq!(last(&s).1, "Move");
    }
}

/// An undo group named like a step of the families names no objects when its edit was another step.
#[test]
fn a_named_undo_group_keeps_a_plain_label_when_its_edit_has_a_different_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    s.begin_named_undo_group(Some("Move".into()));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    s.end_undo_group(false);
    assert_eq!(last(&s), ("Move".into(), "Move".into()));
}

/// A named undo group that applies the Transform effect keeps the plain label.
#[test]
fn a_named_undo_group_with_the_transform_effect_keeps_a_plain_label() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    s.begin_named_undo_group(Some("Transform".into()));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform"}));
    s.end_undo_group(false);
    assert_eq!(last(&s), ("Transform".into(), "Transform".into()));
}

/// `document.inspect`, `edit.undo` and `edit.redo` give the step's name with its objects next to
/// the plain label.
#[test]
fn automation_reports_raw_labels_and_described_names_through_undo_and_redo() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    select(&mut s, &[a]);
    run(&mut s, "object.nudge", json!({"dx": 1, "dy": 0}));
    let before = run(&mut s, "document.inspect", json!({}));
    assert_eq!(before["history"], json!(["Rectangle", "Move"]));
    assert_eq!(before["historyNames"], json!(["Rectangle", "Move Rectangle"]));
    let undo = run(&mut s, "edit.undo", json!({}));
    assert_eq!(undo, json!({"undone": "Move", "name": "Move Rectangle"}));
    let after = run(&mut s, "document.inspect", json!({}));
    assert_eq!(after["redo"], json!(["Move"]));
    assert_eq!(after["redoNames"], json!(["Move Rectangle"]));
    let redo = run(&mut s, "edit.redo", json!({}));
    assert_eq!(redo, json!({"redone": "Move", "name": "Move Rectangle"}));
    assert_eq!(last(&s).1, "Move Rectangle");
}

/// Partial selections, an empty selection, and objects the step did not change, remove or add
/// name no objects.
#[test]
fn partial_selections_and_untouched_objects_name_none() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let st = s.doc().unwrap();
    let doc = st.doc.clone();
    let mut moved = (*doc).clone();
    let mut sel = vectorcraft_doc::Selection::default();
    sel.objects.push(a);
    // The same document before and after: nothing changed.
    assert_eq!(step_subject("Move", &doc, &sel, &doc, &sel), None);
    assert_eq!(step_subject("Clear", &doc, &sel, &doc, &sel), None, "nothing removed");
    assert_eq!(step_subject("Paste", &doc, &sel, &doc, &sel), None, "nothing added");
    moved.node_mut(a).expect("the rectangle").opacity = 0.5;
    assert_eq!(
        step_subject("Move", &doc, &sel, &moved, &sel),
        Some(("Move", StepSubject::One { name: "Rectangle".into(), built_in: true }, Acted::Changed))
    );
    assert_eq!(step_subject("Rectangle", &doc, &sel, &moved, &sel), None, "not a step that names objects");
    let mut anchors = sel.clone();
    anchors.anchors.insert(a, [(0, 0)].into());
    assert_eq!(step_subject("Move", &doc, &anchors, &moved, &anchors), None);
    let mut segments = sel.clone();
    segments.segments.insert(a, [(0, 0)].into());
    assert_eq!(step_subject("Move", &doc, &segments, &moved, &segments), None);
    let mut symbol_part = sel.clone();
    symbol_part.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: a, path: vec![0] });
    assert_eq!(step_subject("Fill Color", &doc, &symbol_part, &moved, &symbol_part), None);
    let mut type_path = sel.clone();
    type_path.type_paths.insert(a);
    assert_eq!(step_subject("Stroke Color", &doc, &type_path, &moved, &type_path), None);
    let mut on_path = sel.clone();
    on_path.on_path_member = Some(NodeId(a.0 + 1));
    assert_eq!(step_subject("Move", &doc, &on_path, &moved, &on_path), None);
    // Selected ruler guides or slices move or go with the objects.
    let mut guides = sel.clone();
    guides.guides.push(NodeId(a.0 + 1));
    assert_eq!(step_subject("Move", &doc, &guides, &moved, &guides), None);
    let mut slices = sel.clone();
    slices.slices.push(a);
    assert_eq!(step_subject("Move", &doc, &slices, &moved, &slices), None);
    let none = vectorcraft_doc::Selection::default();
    assert_eq!(step_subject("Move", &doc, &none, &moved, &none), None);
}
