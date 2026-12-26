//! Undo steps that move, transform, paint, delete or add art name the objects they acted on:
//! one object by its own name or its kind, several by count.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::history::{Acted, step_subject};
use crate::*;

include!("support/step_subjects.rs");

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
