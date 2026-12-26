//! The commands that move the objects named in `ids` into a new object refuse one that is hidden or
//! locked, or on a locked artboard, and change nothing. The commands that copy the objects take it.

use serde_json::{Value, json};
use vectorcraft_doc::Node;

use crate::*;

include!("../../../engine/src/tests/support/compoundpaint.rs");

/// A rectangle on the first artboard, and one on a second artboard, in a layer of its own that is
/// above the first one's → (first, second). Nothing is selected.
fn two_rectangles() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "artboard.new", json!({"x": 300, "y": 0, "width": 100, "height": 100}));
    let first = rect(&mut s, 0.0);
    run(&mut s, "layer.new", json!({"name": "Upper"}));
    let second = rect(&mut s, 300.0);
    run(&mut s, "select.none", json!({}));
    assert_ne!(s.doc().unwrap().doc.parent_of(first), s.doc().unwrap().doc.parent_of(second));
    (s, first, second)
}

/// Change node `id` in place, without an undo step.
fn change(s: &mut Session, id: NodeId, set: impl FnOnce(&mut Node)) {
    set(Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap());
}

/// The ways an object can't be edited.
const STATES: [&str; 5] = ["locked", "hidden", "in a locked layer", "in a hidden layer", "on a locked artboard"];

/// Put the second rectangle of [`two_rectangles`] in one of [`STATES`].
fn protect(s: &mut Session, id: NodeId, state: &str) {
    let layer = s.doc().unwrap().doc.parent_of(id).unwrap();
    match state {
        "locked" => change(s, id, |n| n.locked = true),
        "hidden" => change(s, id, |n| n.visible = false),
        "in a locked layer" => change(s, layer, |n| n.locked = true),
        "in a hidden layer" => change(s, layer, |n| n.visible = false),
        _ => {
            run(s, "artboard.setProps", json!({"index": 1, "locked": true}));
        }
    }
    assert!(!s.doc().unwrap().doc.is_editable(id), "{state}");
}

fn refusal(id: NodeId) -> String {
    format!("object {} is hidden or locked, or on a locked artboard", id.0)
}

/// Run `command`, which must fail with `error` and leave the document and its undo steps as they are.
fn refused(s: &mut Session, command: &str, params: &Value, error: &str) {
    let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute(command, params).unwrap_err().to_string();
    assert!(e.ends_with(error), "{command} {params}: {e}");
    assert_eq!(s.doc().unwrap().doc, before, "{command} {params}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command} {params}");
}

#[test]
fn make_commands_refuse_an_object_in_ids_that_cannot_be_edited() {
    for (command, params) in [
        ("object.repeat.grid", json!({})),
        ("object.repeat.radial", json!({})),
        ("object.repeat.mirror", json!({})),
        ("object.blend.make", json!({"steps": 2})),
        ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20})),
        ("object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2})),
        ("object.envelope.makeWithTopObject", json!({})),
        ("livePaint.make", json!({})),
        ("livePaint.merge", json!({})),
        ("livePaint.fill", json!({"point": [20, 20], "color": "#00ff00"})),
        ("object.intertwine.make", json!({})),
        ("transparency.makeOpacityMask", json!({})),
    ] {
        let art = || {
            let (mut s, mut first, second) = two_rectangles();
            if command == "livePaint.merge" {
                first = NodeId(run(&mut s, "livePaint.make", json!({"ids": [first.0]}))["id"].as_u64().unwrap());
                run(&mut s, "select.none", json!({}));
            }
            let mut given = params.clone();
            given["ids"] = json!([first.0, second.0]);
            (s, second, given)
        };
        for state in STATES {
            let (mut s, second, given) = art();
            protect(&mut s, second, state);
            refused(&mut s, command, &given, &refusal(second));
        }
        // With both objects editable, the same call is one undo step.
        let (mut s, _, given) = art();
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, command, given);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
    }
}

/// A layer is not an object, so an object named together with its layer is checked too.
#[test]
fn a_locked_or_hidden_object_named_with_its_layer_is_refused() {
    for state in ["locked", "hidden"] {
        for (command, params) in [
            ("object.repeat.grid", json!({})),
            ("object.blend.make", json!({})),
            ("object.envelope.makeWithWarp", json!({})),
            ("object.envelope.makeWithMesh", json!({})),
            ("object.envelope.makeWithTopObject", json!({})),
            ("livePaint.make", json!({})),
            ("livePaint.merge", json!({})),
            ("livePaint.fill", json!({"point": [20, 20], "color": "#00ff00"})),
            ("object.intertwine.make", json!({})),
        ] {
            let (mut s, first, second) = two_rectangles();
            let layer = s.doc().unwrap().doc.parent_of(second).unwrap();
            protect(&mut s, second, state);
            let mut given = params;
            given["ids"] = json!([layer.0, first.0, second.0]);
            refused(&mut s, command, &given, &refusal(second));
        }
        let (mut s, first, second) = two_rectangles();
        let layer = s.doc().unwrap().doc.parent_of(second).unwrap();
        protect(&mut s, second, state);
        refused(&mut s, "object.objectsOnPath.attach", &json!({"path": first.0, "ids": [layer.0, second.0]}), &refusal(second));
    }
}

/// Attach Objects on Path moves the path into the group too, so it refuses the path as it refuses an
/// object.
#[test]
fn objects_on_path_refuses_a_path_or_an_object_that_cannot_be_edited() {
    for state in STATES {
        let (mut s, first, second) = two_rectangles();
        protect(&mut s, second, state);
        for (path, object) in [(first, second), (second, first)] {
            refused(&mut s, "object.objectsOnPath.attach", &json!({"path": path.0, "ids": [object.0]}), &refusal(second));
        }
    }
}

/// A hidden or locked path of a compound path is refused when `ids` names it without the compound
/// path. Named with the compound path, or with the group that holds it, it is not checked.
#[test]
fn a_hidden_or_locked_path_of_a_compound_path_is_refused_only_on_its_own() {
    let (repeat, blend) = ("object.repeat.grid", "object.blend.make");
    for (command, hidden) in [(repeat, true), (blend, true), (repeat, false), (blend, false)] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, "object.compoundPath.make", json!({}));
        let compound = s.doc().unwrap().selection.objects[0];
        let group = NodeId(run(&mut s, "object.group", json!({"ids": [compound.0]}))["id"].as_u64().unwrap());
        let loose = rect(&mut s, 100.0);
        run(&mut s, "select.none", json!({}));
        change(&mut s, b, |n| (n.visible, n.locked) = (!hidden, !hidden));
        refused(&mut s, command, &json!({"ids": [b.0, loose.0]}), &refusal(b));
        for holder in [compound, group] {
            let made = NodeId(run(&mut s, command, json!({"ids": [holder.0, b.0, loose.0]}))["id"].as_u64().unwrap());
            let d = &s.doc().unwrap().doc;
            let held: Vec<NodeId> = d.node(made).unwrap().children().unwrap().iter().map(|c| c.id).collect();
            assert_eq!(held, [holder, loose], "{command}, hidden: {hidden}");
            run(&mut s, "edit.undo", json!({}));
        }
    }
}

/// Art drawn on a locked artboard can be edited while it stays selected, so naming it is no error
/// until it is deselected.
#[test]
fn new_art_on_a_locked_artboard_is_taken_while_it_is_selected() {
    let (mut s, _, _) = two_rectangles();
    run(&mut s, "artboard.setProps", json!({"index": 1, "locked": true}));
    let new = rect(&mut s, 320.0);
    assert_eq!(s.doc().unwrap().selection.objects, [new]);
    for (command, params) in
        [("object.repeat.grid", json!({"ids": [new.0]})), ("livePaint.fill", json!({"ids": [new.0], "point": [340, 20], "color": "#00ff00"}))]
    {
        run(&mut s, command, params);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().selection.objects, [new], "{command}: undone");
    }
    run(&mut s, "select.none", json!({}));
    refused(&mut s, "object.repeat.grid", &json!({"ids": [new.0]}), &refusal(new));
}

/// Make Pattern and Replace Pattern Art copy the objects and leave them in place, so they take a
/// locked one.
#[test]
fn pattern_commands_copy_a_locked_object() {
    let (mut s, first, second) = two_rectangles();
    protect(&mut s, second, "locked");
    let layers = s.doc().unwrap().doc.layers.clone();
    run(&mut s, "object.pattern.make", json!({"ids": [first.0, second.0], "name": "Tile", "edit": false}));
    assert_eq!(s.doc().unwrap().doc.pattern("Tile").unwrap().art.len(), 2);
    run(&mut s, "object.pattern.replaceArt", json!({"ids": [second.0], "name": "Tile"}));
    assert_eq!(s.doc().unwrap().doc.pattern("Tile").unwrap().art.len(), 1);
    assert_eq!(s.doc().unwrap().doc.layers, layers, "the objects stay in place");
}
