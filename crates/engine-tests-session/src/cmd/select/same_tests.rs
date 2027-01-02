//! Select > Same and Select by Color through [`walk_selectable_in`], which hands each object the
//! node that holds it, against copies of the walk and the tests that looked each object's parent up
//! by its id.

use crate::Session;
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_doc::{NodeId, NodeKind};

include!("../../../../engine/src/tests/support/cmd/select/same_tests.rs");

#[test]
fn reselect_reuses_the_active_appearance_row() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let reference = rect(&mut s, 10.0, 10.0, "#ff0000");
    let same_fill = rect(&mut s, 30.0, 10.0, "#ff0000");
    let other_fill = rect(&mut s, 50.0, 10.0, "#0000ff");
    sel(&mut s, &[reference]);
    run(&mut s, "effect.apply", json!({"effect": "distort.roughen"}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let expected = vec![reference, same_fill];
    run(&mut s, "select.same.appearanceAttribute", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, expected, "Select Same uses the active fill");

    for _ in 0..2 {
        run(&mut s, "select.none", json!({}));
        run(&mut s, "select.reselect", json!({}));
        assert_eq!(s.doc().unwrap().selection.objects, expected, "Reselect must use the original Appearance row");
    }

    sel(&mut s, &[other_fill]);
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [other_fill], "an existing selection is the current reference");
}

#[test]
fn reselect_drops_the_saved_row_when_the_reference_object_changes() {
    let mut s = Session::new();
    let (reference, reversed, _) = red_and_blue_with_strokes(&mut s);
    sel(&mut s, &[reference, reversed]);
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "select.same.appearanceAttribute", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [reference, reversed], "both have the red fill");

    sel(&mut s, &[reference]);
    run(&mut s, "object.hide", json!({}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    // The hidden reference is passed over, so the other object's row 0, its stroke, must not be used.
    assert_eq!(s.doc().unwrap().selection.objects, [reversed], "Reselect falls back to the new reference's fill");
}

#[test]
fn reselect_follows_the_saved_row_when_the_stack_is_reordered() {
    let mut s = Session::new();
    let (reference, reversed, blue) = red_and_blue_with_strokes(&mut s);
    sel(&mut s, &[reference]);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "select.same.appearanceAttribute", json!({}));
    let stroked = vec![reference, reversed, blue];
    assert_eq!(s.doc().unwrap().selection.objects, stroked, "the black stroke");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "appearance.moveItem", json!({"ids": [reference.0], "from": 1, "to": 0}));
    run(&mut s, "select.reselect", json!({}));
    // Without the row, Select Same would fall back to the red fill.
    assert_eq!(s.doc().unwrap().selection.objects, stroked, "Reselect still matches the stroke at its new place");
}

#[test]
fn reselect_keeps_a_saved_row_edited_in_place() {
    let mut s = Session::new();
    let (reference, ..) = red_and_blue_with_strokes(&mut s);
    sel(&mut s, &[reference]);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "select.same.appearanceAttribute", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 3, "every object has the black stroke");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "stroke.set", json!({"ids": [reference.0], "weight": 5}));
    run(&mut s, "select.reselect", json!({}));
    // The edited stroke is still the row; without it Select Same would fall back to the red fill.
    assert_eq!(s.doc().unwrap().selection.objects, [reference], "Reselect matches the edited stroke");
}

#[test]
fn reselect_drops_a_deleted_saved_row() {
    let mut s = Session::new();
    let (reference, reversed, blue) = red_and_blue_with_strokes(&mut s);
    let green = rect(&mut s, 70.0, 10.0, "#00ff00");
    run(&mut s, "appearance.addFill", json!({"ids": [reference.0]}));
    run(&mut s, "appearance.setItem", json!({"ids": [reference.0], "index": 2, "color": "#00ff00"}));
    run(&mut s, "appearance.addFill", json!({"ids": [reference.0]}));
    run(&mut s, "appearance.setItem", json!({"ids": [reference.0], "index": 3, "color": "#0000ff"}));
    run(&mut s, "appearance.moveItem", json!({"ids": [reference.0], "from": 1, "to": 3}));
    sel(&mut s, &[reference]);
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "select.same.appearanceAttribute", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [reference, reversed], "the red fill");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "appearance.removeItem", json!({"ids": [reference.0], "index": 0}));
    run(&mut s, "select.reselect", json!({}));
    // The green fill moved into the deleted red fill's place; it is not the saved row.
    let selected = &s.doc().unwrap().selection.objects;
    assert!(!selected.contains(&green), "Reselect must not match the green fill that moved into the deleted row's place");
    assert_eq!(selected.as_slice(), [reference, blue], "Reselect falls back to the topmost fill");
}

#[test]
fn reselect_keeps_type_that_can_no_longer_have_a_type_path() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let frame = id(&run(&mut s, "text.create", json!({"x": 20, "y": 20, "size": 12, "area": {"width": 160, "height": 120}, "text": "Hi"})));
    run(&mut s, "select.typePath", json!({"ids": [frame.0]}));
    run(&mut s, "select.color", json!({"fill": "#ff0000"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "perspective.attach", json!({"ids": [frame.0], "plane": "left"}));
    let node = s.doc().unwrap().doc.node(frame).unwrap();
    assert!(matches!(node.kind, NodeKind::Text(_)) && node.extras().perspective.is_some());

    run(&mut s, "select.reselect", json!({}));
    let last = s.doc().unwrap().last_selection_cmd.as_ref().unwrap();
    assert_eq!(last.objects, [frame], "the type object is still the reference");
    assert!(!last.type_paths);
}

#[test]
fn reselect_keeps_type_paths_when_only_a_hidden_one_lost_its_type_path() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let area = json!({"width": 160, "height": 120});
    let first = id(&run(&mut s, "text.create", json!({"x": 20, "y": 20, "size": 12, "area": area, "text": "Hi"})));
    let second = id(&run(&mut s, "text.create", json!({"x": 220, "y": 20, "size": 12, "area": area, "text": "Hi"})));
    run(&mut s, "select.typePath", json!({"ids": [first.0, second.0]}));
    run(&mut s, "select.color", json!({"fill": "#ff0000"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "perspective.attach", json!({"ids": [second.0], "plane": "left"}));
    sel(&mut s, &[second]);
    run(&mut s, "object.hide", json!({}));
    run(&mut s, "select.none", json!({}));

    run(&mut s, "select.reselect", json!({}));
    // The hidden frame is left out before Reselect decides whether the others come back as type paths.
    let last = s.doc().unwrap().last_selection_cmd.as_ref().unwrap();
    assert_eq!(last.objects, [first]);
    assert!(last.type_paths, "the visible frame still comes back as its type path");
}

#[test]
fn reselect_source_restores_a_type_path_and_a_targeted_layer() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let frame = id(&run(&mut s, "text.create", json!({"x": 20, "y": 20, "size": 12, "area": {"width": 160, "height": 120}, "text": "Hi"})));
    run(&mut s, "select.typePath", json!({"ids": [frame.0]}));
    run(&mut s, "select.color", json!({"fill": "#ff0000"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    let from_path = s.doc().unwrap().last_selection_cmd.as_ref().unwrap();
    assert_eq!(from_path.objects, [frame]);
    assert!(from_path.type_paths);

    let layer = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the targeted layer has no art");
    run(&mut s, "select.color", json!({"fill": "#ff0000"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().last_selection_cmd.as_ref().unwrap().target, Some(layer));

    run(&mut s, "select.none", json!({}));
    run(&mut s, "layer.setProps", json!({"id": layer.0, "locked": true}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().last_selection_cmd.as_ref().unwrap().target, None);
}

#[test]
fn reselect_graphic_style_ignores_a_layer_id_reused_after_undo() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let first = rect(&mut s, 20.0, 20.0, "#ff0000");
    run(&mut s, "graphicStyle.new", json!({"id": first.0, "name": "Red"}));
    let second = rect(&mut s, 40.0, 20.0, "#0000ff");
    run(&mut s, "graphicStyle.new", json!({"id": second.0, "name": "Blue"}));

    let layer = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "graphicStyle.apply", json!({"id": layer.0, "name": "Red"}));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    run(&mut s, "select.same.graphicStyle", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().last_selection_cmd.as_ref().unwrap().target, Some(layer));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(layer).is_none());

    let replacement = id(&run(&mut s, "layer.new", json!({"top": true})));
    assert_eq!(replacement, layer);
    run(&mut s, "graphicStyle.apply", json!({"id": replacement.0, "name": "Blue"}));
    for command in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
        run(&mut s, command, json!({}));
    }
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("select.reselect", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().selection, Default::default());
}

fn graphic_style_with_targeted_layer() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let first = rect(&mut s, 20.0, 20.0, "#ff0000");
    run(&mut s, "graphicStyle.new", json!({"id": first.0, "name": "Red"}));

    let layer = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "graphicStyle.apply", json!({"id": layer.0, "name": "Red"}));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    assert!(s.doc().unwrap().selection.objects.is_empty());
    run(&mut s, "select.same.graphicStyle", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);
    (s, first, layer)
}

#[test]
fn reselect_graphic_style_restores_the_targeted_layer_after_redo() {
    let (mut s, first, layer) = graphic_style_with_targeted_layer();
    for command in ["edit.undo", "edit.undo"] {
        run(&mut s, command, json!({}));
    }
    assert!(s.doc().unwrap().doc.node(layer).is_none());
    for command in ["edit.redo", "edit.redo"] {
        run(&mut s, command, json!({}));
    }
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);
}

#[test]
fn reselect_graphic_style_restores_a_layer_deleted_again_by_redo() {
    let (mut s, first, layer) = graphic_style_with_targeted_layer();
    run(&mut s, "layer.delete", json!({"id": layer.0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.node(layer).is_none());
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);
}

#[test]
fn canceled_undo_group_preserves_the_reselect_layer_for_redo() {
    let (mut s, first, layer) = graphic_style_with_targeted_layer();
    for command in ["edit.undo", "edit.undo"] {
        run(&mut s, command, json!({}));
    }

    s.begin_undo_group();
    let replacement = id(&run(&mut s, "layer.new", json!({"top": true})));
    assert_eq!(replacement, layer);
    s.end_undo_group(true);
    let st = s.doc().unwrap();
    assert!(st.doc.node(layer).is_none());
    // The steps are searched for the layer without a lookup table for each of them.
    assert!(!st.history.undo.is_empty() && !st.history.redo.is_empty());
    for e in st.history.undo.iter().chain(&st.history.redo) {
        assert!(!e.doc.has_lookup_cache(), "step {} keeps a lookup table", e.label);
    }

    for command in ["edit.redo", "edit.redo"] {
        run(&mut s, command, json!({}));
    }
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);
}

#[test]
fn canceled_undo_group_does_not_rebind_a_new_reselect_layer() {
    let (mut s, first, layer) = graphic_style_with_targeted_layer();
    for command in ["edit.undo", "edit.undo"] {
        run(&mut s, command, json!({}));
    }

    s.begin_undo_group();
    let replacement = id(&run(&mut s, "layer.new", json!({"top": true, "name": "Replacement"})));
    assert_eq!(replacement, layer);
    run(&mut s, "graphicStyle.apply", json!({"id": replacement.0, "name": "Red"}));
    run(&mut s, "layer.target", json!({"id": replacement.0}));
    run(&mut s, "select.same.graphicStyle", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(replacement).is_none());
    s.end_undo_group(true);

    for command in ["edit.redo", "edit.redo"] {
        run(&mut s, command, json!({}));
    }
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("select.reselect", &json!({})).is_err());
    assert!(s.doc().unwrap().selection.objects.is_empty());
}

#[test]
fn canceled_undo_group_keeps_a_new_reselect_query_on_an_existing_layer() {
    let (mut s, first, layer) = graphic_style_with_targeted_layer();
    s.begin_undo_group();
    run(&mut s, "layer.target", json!({"id": layer.0}));
    run(&mut s, "select.same.graphicStyle", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);

    run(&mut s, "layer.delete", json!({"id": layer.0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.node(layer).is_none());
    s.end_undo_group(true);
    assert!(s.doc().unwrap().doc.node(layer).is_some());

    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [first]);
}

#[test]
fn reselect_reads_a_targeted_layer_row_from_the_layer_stack() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let layer = s.doc().unwrap().doc.layers[0].id;
    // Green comes first, so Select Same without the restored row falls back to its green fill.
    let green = rect(&mut s, 30.0, 10.0, "#00ff00");
    let red = rect(&mut s, 10.0, 10.0, "#ff0000");
    run(&mut s, "appearance.addFill", json!({"ids": [layer.0]}));
    run(&mut s, "appearance.setItem", json!({"ids": [layer.0], "index": 0, "color": "#ff0000"}));
    run(&mut s, "appearance.addStroke", json!({"ids": [layer.0]}));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    assert_eq!(s.doc().unwrap().selection.objects, [green, red], "targeting the layer selects its art");
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "select.same.appearanceAttribute", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [red], "the layer's red fill");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "appearance.moveItem", json!({"ids": [layer.0], "from": 0, "to": 1}));
    run(&mut s, "select.reselect", json!({}));
    // The green rectangle's row 1 is its stroke, which both rectangles have.
    assert_eq!(s.doc().unwrap().selection.objects, [red], "Reselect matches the layer's red fill at its new place");
}

/// In a damaged document that holds an id twice, the parent that decides whether an object is a
/// member of a compound path or a face of a Live Paint group is the one that holds the object the
/// walk is at, not the one that holds the id's first place in the tree.
#[test]
fn select_same_reads_the_parent_of_the_object_it_is_at() {
    for in_live_paint in [false, true] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 800, "height": 600}));
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (_, inner) = if in_live_paint { live_paint(&mut s, 300.0) } else { compound(&mut s, 0.0, "#0000ff") };
        let from = rect(&mut s, 0.0, 0.0, "#ff0000");
        // A red rectangle above the others that has the id of a face or member path.
        let mut copy = s.doc().unwrap().doc.node(from).unwrap().clone();
        copy.id = inner[0];
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).insert(Some(layer), usize::MAX, copy).unwrap();
        let mut commands = vec![("select.same.fillColor", json!({})), ("select.same.fillAndStroke", json!({}))];
        // Select by Color takes the red faces of a Live Paint group too, so it is tried on the
        // compound path only.
        if !in_live_paint {
            commands.push(("select.color", json!({"fill": "#ff0000"})));
        }
        for (cmd, p) in commands {
            sel(&mut s, &[from]);
            let reply = run(&mut s, cmd, p);
            assert_eq!(reply["count"], 2, "{cmd}, Live Paint: {in_live_paint}");
        }
    }
}
