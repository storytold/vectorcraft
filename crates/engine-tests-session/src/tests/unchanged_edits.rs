//! A command that leaves the document as it was records no undo step: the undo and redo steps and the
//! saved state stay as they are.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::*;

include!("../../../engine/src/tests/support/step_subjects.rs");

/// How many undo and redo steps the document has.
fn steps(s: &Session) -> (usize, usize) {
    let h = &s.doc().unwrap().history;
    (h.undo.len(), h.redo.len())
}

/// The object `command` made, which it leaves selected.
fn made(s: &mut Session, command: &str, p: Value) -> NodeId {
    run(s, command, p);
    s.doc().unwrap().selection.objects[0]
}

/// Convert Anchor Points to the points a live shape already has leaves it live and records no undo step.
#[test]
fn convert_anchor_points_to_what_a_live_shape_has_records_nothing() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    let round = made(&mut s, "shape.ellipse", json!({"x": 60, "y": 10, "width": 40, "height": 40}));
    for (id, to, other) in [(square, "corner", "smooth"), (round, "smooth", "corner")] {
        select(&mut s, &[id]);
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        run(&mut s, "path.convertAnchors", json!({ "to": to }));
        assert!(s.doc().unwrap().same_content(&before), "{to}");
        assert_eq!(steps(&s), count, "{to}");

        run(&mut s, "path.convertAnchors", json!({ "to": other }));
        assert_eq!(steps(&s), (count.0 + 1, 0), "{other} changes the shape");
        assert_eq!(last(&s).0, "Convert Anchor Points");
    }
}

/// Commands of several panels, each run on what an earlier run of it left: the second run keeps the
/// document, its undo steps and the step that Redo brings back.
#[test]
fn a_command_that_changes_nothing_keeps_the_undo_and_redo_steps() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    let line = made(&mut s, "path.create", json!({"d": "M 10 80 L 60 90"}));
    let text = made(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "Type"}));
    rect(&mut s, 60.0);
    let envelope = made(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let blurred = rect(&mut s, 110.0);
    run(&mut s, "effect.apply", json!({"ids": [blurred.0], "effect": "blur.gaussian", "params": {"radius": 1}}));
    let cases = [
        (square, "path.convertAnchors", json!({"to": "corner"})),
        (square, "layer.flatten", json!({})),
        (square, "object.makePixelPerfect", json!({})),
        (square, "graphicStyle.breakLink", json!({})),
        (square, "graphicStyle.sortByName", json!({})),
        (square, "swatch.resetDefaults", json!({})),
        (square, "swatch.sortByKind", json!({})),
        (line, "path.quickPen", json!({"id": line.0})),
        (text, "type.resetTracking", json!({})),
        (text, "type.resetHorizontalScale", json!({})),
        (envelope, "object.envelope.options", json!({})),
        (envelope, "object.envelope.resetWithWarp", json!({})),
        (blurred, "effect.setParams", json!({"index": 0})),
    ];
    for (id, command, params) in cases {
        select(&mut s, &[id]);
        run(&mut s, command, params.clone());
        run(&mut s, "object.nudge", json!({"dx": 3, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        assert_eq!(count.1, 1, "{command}: the nudge can be redone");
        run(&mut s, command, params);
        assert!(s.doc().unwrap().same_content(&before), "{command}");
        assert_eq!(steps(&s), count, "{command}");
    }
}

/// OK in a dialog, or the end of a panel's edit, whose preview left the document as it was records no undo
/// step, and one whose preview changed it does.
#[test]
fn a_preview_that_changes_nothing_records_nothing() {
    let mut s = session();
    rect(&mut s, 10.0);
    made(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    for (params, dialog, added) in [(json!({}), true, 0), (json!({}), false, 0), (json!({"fidelity": 20}), true, 1)] {
        s.begin_interaction("Envelope Options").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = dialog;
        s.preview("object.envelope.options", &params).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(steps(&s), (count.0 + added, 0), "{params}, dialog: {dialog}");
        assert_eq!(s.doc().unwrap().same_content(&before), added == 0, "{params}, dialog: {dialog}");
    }
}

/// A document saved in a batch after a command that changes nothing is saved when the batch ends.
#[test]
fn a_save_in_a_batch_that_changes_nothing_leaves_the_document_saved() {
    let dir = vectorcraft_testkit::TempDir::new("unchanged-batch-save");
    let path = dir.join("drawing.vectorcraft").to_string_lossy().into_owned();
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "file.saveAs", json!({"path": path, "modified": 100}));
    let count = steps(&s);
    let corner = json!({"command": "path.convertAnchors", "params": {"to": "corner"}});
    let save = json!({"command": "file.saveAs", "params": {"path": path, "modified": 200}});
    run(&mut s, "command.batch", json!({ "commands": [corner, save] }));
    assert_eq!((steps(&s), s.doc().unwrap().is_dirty()), (count, false));
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(200));
}

/// Switching color modes without conversion and then switching back keeps the redo step.
#[test]
fn a_batch_that_switches_color_modes_back_keeps_redo() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "object.move", json!({"dx": 3, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    assert_eq!(count.1, 1);
    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "file.documentColorMode", "params": {"mode": "cmyk", "convert": false}},
            {"command": "file.documentColorMode", "params": {"mode": "rgb", "convert": false}},
        ]}),
    );
    assert!(s.doc().unwrap().same_content(&before));
    assert_eq!(steps(&s), count);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(steps(&s), (count.0 + 1, 0));
}

/// In a batch, a command that changes nothing leaves the step to the commands that do.
#[test]
fn a_batch_records_its_step_for_the_command_that_changes_the_document() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    let corner = json!({"command": "path.convertAnchors", "params": {"to": "corner"}});
    run(&mut s, "command.batch", json!({ "commands": [corner] }));
    assert!(s.doc().unwrap().same_content(&before));
    assert_eq!(steps(&s), count);

    let nudge = json!({"command": "object.nudge", "params": {"dx": 3, "dy": 0}});
    run(&mut s, "command.batch", json!({ "commands": [corner, nudge, corner] }));
    assert_eq!(steps(&s), (count.0 + 1, 0));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().same_content(&before));
}

/// Renaming a recalled selection back to its original name keeps redo and the recall.
#[test]
fn a_batch_that_renames_a_recalled_selection_back_keeps_redo() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "select.save", json!({"name": "Saved"}));
    run(&mut s, "object.move", json!({"dx": 3, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.recall", json!({"name": "Saved"}));
    let count = steps(&s);
    assert_eq!(count.1, 1);
    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "select.editSaved", "params": {"name": "Saved", "newName": "Temporary"}},
            {"command": "select.editSaved", "params": {"name": "Temporary", "newName": "Saved"}},
        ]}),
    );
    assert_eq!(steps(&s), count);
    assert_eq!(run(&mut s, "select.update", json!({})), json!({"name": "Saved"}));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(steps(&s), (count.0 + 1, 0));
}

/// Replacing a saved selection with the same objects records its new identity. Update Selection finds it until
/// Undo restores the earlier saved selection.
#[test]
fn a_recalled_selection_can_be_updated_after_an_unchanged_batch() {
    let mut s = session();
    let first = rect(&mut s, 10.0);
    select(&mut s, &[first]);
    run(&mut s, "select.save", json!({"name": "Saved"}));
    let count = steps(&s);
    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "select.editSaved", "params": {"name": "Saved", "delete": true}},
            {"command": "select.save", "params": {"name": "Saved"}},
            {"command": "select.recall", "params": {"name": "Saved"}},
        ]}),
    );
    assert_eq!(steps(&s), (count.0 + 1, 0));

    assert_eq!(run(&mut s, "select.update", json!({})), json!({"name": "Saved"}));
    assert_eq!(steps(&s), (count.0 + 1, 0));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.saved_selections[0].objects, [first]);
    let error = s.execute("select.update", &json!({})).unwrap_err().to_string();
    assert!(error.contains("no saved selection recalled"), "{error}");
}

/// A move too small for the pixel grid updates Transform Again without an undo step. Undo and redo with
/// Transform Again Follows Undo History restore the earlier recorded move.
#[test]
fn a_move_that_snaps_back_sets_transform_again_without_an_undo_step() {
    let mut s = session();
    let path = made(&mut s, "path.create", json!({"d": "M 10 10 H 30 V 30 H 10 Z"}));
    select(&mut s, &[path]);
    run(&mut s, "object.setPixelAligned", json!({"on": true}));
    run(&mut s, "object.move", json!({"dx": 4, "dy": 0}));
    let recorded_repeat = s.doc().unwrap().last_transform.clone();
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    let params = json!({"matrix": [1, 0, 0, 1, 0.25, 0], "copy": false, "typeAreas": false, "patterns": false, "objects": true});

    s.begin_interaction("Move").unwrap();
    s.preview("object.transform", &params).unwrap();
    s.commit_interaction().unwrap();
    assert!(s.doc().unwrap().doc.unchanged_since(&before));
    assert_eq!(steps(&s), count);
    // The options also hold values that a move does not use, and a preview and a command keep different ones.
    let repeated = |s: &Session| match &s.doc().unwrap().last_transform {
        Some(LastTransform::Matrix(matrix, _)) => matrix.as_coeffs(),
        other => panic!("not a matrix: {other:?}"),
    };
    let small_move = [1.0, 0.0, 0.0, 1.0, 0.25, 0.0];
    assert_eq!(repeated(&s), small_move);

    run(&mut s, "object.transform", params);
    assert!(s.doc().unwrap().doc.unchanged_since(&before));
    assert_eq!(steps(&s), count);
    assert_eq!(repeated(&s), small_move);
    run(&mut s, "edit.undo", json!({"transformAgainFollowsHistory": true}));
    run(&mut s, "edit.redo", json!({"transformAgainFollowsHistory": true}));
    assert_eq!(s.doc().unwrap().last_transform, recorded_repeat);
}
