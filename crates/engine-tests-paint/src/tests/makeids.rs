//! The commands that move the objects named by id into a new object, or change them in place, refuse
//! one that is hidden or locked, or on a locked artboard, and change nothing. The commands that copy
//! the objects take it.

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
            ("symbol.new", json!({"name": "Mark"})),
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
    for (command, params) in [
        ("object.repeat.grid", json!({"ids": [new.0]})),
        ("livePaint.fill", json!({"ids": [new.0], "point": [340, 20], "color": "#00ff00"})),
        ("symbol.new", json!({"ids": [new.0], "name": "Mark"})),
        ("object.mesh.create", json!({"ids": [new.0]})),
    ] {
        run(&mut s, command, params);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().selection.objects, [new], "{command}: undone");
    }
    run(&mut s, "select.none", json!({}));
    refused(&mut s, "object.repeat.grid", &json!({"ids": [new.0]}), &refusal(new));
}

/// Select `id`, run `command` on the selection and deselect → the object the command made.
fn made_from(s: &mut Session, id: NodeId, command: &str, params: Value) -> NodeId {
    run(s, "select.set", json!({"ids": [id.0]}));
    let made = NodeId(run(s, command, params)["id"].as_u64().unwrap());
    run(s, "select.none", json!({}));
    made
}

/// New Symbol, Redefine Symbol, Create Gradient Mesh and the Live Paint and Image Trace commands
/// refuse an object named by id that cannot be edited.
#[test]
fn commands_that_change_a_named_object_refuse_one_that_cannot_be_edited() {
    for (command, key, params) in [
        ("symbol.new", "ids", json!({"name": "Mark"})),
        ("symbol.new", "id", json!({"name": "Mark"})),
        ("symbol.update", "ids", json!({"name": "Mark"})),
        ("object.mesh.create", "ids", json!({"rows": 2, "cols": 2})),
        ("livePaint.fill", "group", json!({"point": [320, 20], "color": "#00ff00"})),
        ("livePaint.strokeEdge", "group", json!({"point": [300, 20], "color": "#ff0000"})),
        ("livePaint.release", "ids", json!({})),
        ("livePaint.expand", "id", json!({})),
        ("imageTrace.make", "id", json!({})),
        ("imageTrace.makeAndExpand", "ids", json!({})),
        ("imageTrace.release", "ids", json!({})),
        ("imageTrace.expand", "id", json!({})),
    ] {
        let art = || {
            let (mut s, first, mut target) = two_rectangles();
            if command == "symbol.update" {
                run(&mut s, "symbol.new", json!({"ids": [first.0], "name": "Mark", "keepArt": true}));
                run(&mut s, "select.none", json!({}));
            } else if command.starts_with("livePaint.") {
                target = made_from(&mut s, target, "livePaint.make", json!({}));
            } else if command.starts_with("imageTrace.") {
                run(&mut s, "select.set", json!({"ids": [target.0]}));
                run(&mut s, "paint.setFill", json!({"color": "#000000"}));
                target = made_from(&mut s, target, "object.rasterize", json!({"ppi": 72}));
                if matches!(command, "imageTrace.release" | "imageTrace.expand") {
                    target = made_from(&mut s, target, "imageTrace.make", json!({}));
                }
            }
            let mut given = params.clone();
            given[key] = if key == "ids" { json!([target.0]) } else { json!(target.0) };
            (s, target, given)
        };
        for state in STATES {
            let (mut s, target, given) = art();
            protect(&mut s, target, state);
            refused(&mut s, command, &given, &refusal(target));
        }
        // With the object editable, the same call is one undo step.
        let (mut s, _, given) = art();
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, command, given);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
    }
}

/// A document with an object on its second artboard that `command` changes → (the session, the object).
/// Nothing is selected.
fn art_for(command: &str) -> (Session, NodeId) {
    let (mut s, _, second) = two_rectangles();
    let ids = json!([second.0]);
    let id = |made: Value| NodeId(made["id"].as_u64().unwrap());
    let target = match command {
        "object.objectsOnPath.expand" => {
            let object = rect(&mut s, 340.0);
            id(run(&mut s, "object.objectsOnPath.attach", json!({"path": second.0, "ids": [object.0]})))
        }
        "effect.expandAppearance" => {
            run(&mut s, "effect.apply", json!({"ids": ids, "effect": "path.offsetPath", "params": {"offset": 2}, "item": null}));
            second
        }
        "effect.expandAsWireframes" => {
            run(&mut s, "effect.apply", json!({"ids": ids, "effect": "threeD.extrude", "params": {}, "item": null}));
            second
        }
        "object.expandBrush" => {
            run(&mut s, "brush.apply", json!({"ids": ids, "name": "3 pt. Round"}));
            second
        }
        "type.convertToAreaType" => id(run(&mut s, "text.create", json!({"x": 310, "y": 50, "text": "Hi"}))),
        "type.convertToPointType" => id(run(&mut s, "text.create", json!({"x": 310, "y": 20, "area": {"width": 60, "height": 40}, "text": "Hi"}))),
        "transparency.releaseOpacityMask" => {
            let mask = rect(&mut s, 320.0);
            id(run(&mut s, "transparency.makeOpacityMask", json!({"ids": [second.0, mask.0]})))
        }
        "shaper.release" | "shaper.expand" => id(run(&mut s, "shaper.scribble", json!({"points": [[310, 10], [325, 25]], "ids": ids}))),
        "livePaint.gapOptions" => made_from(&mut s, second, "livePaint.make", json!({})),
        "imageTrace.setView" => {
            run(&mut s, "paint.setFill", json!({"ids": ids, "color": "#000000"}));
            let image = made_from(&mut s, second, "object.rasterize", json!({"ppi": 72}));
            made_from(&mut s, image, "imageTrace.make", json!({}))
        }
        _ => panic!("no art for {command}"),
    };
    run(&mut s, "select.none", json!({}));
    (s, target)
}

/// The commands that expand, convert or release a named object, Gap Options and Image Trace View refuse
/// one that cannot be edited.
#[test]
fn expand_convert_and_release_commands_refuse_an_object_that_cannot_be_edited() {
    for (command, key, params) in [
        ("object.objectsOnPath.expand", "ids", json!({})),
        ("effect.expandAppearance", "ids", json!({})),
        ("effect.expandAppearance", "id", json!({})),
        ("effect.expandAsWireframes", "ids", json!({})),
        ("object.expandBrush", "ids", json!({})),
        ("type.convertToAreaType", "ids", json!({})),
        ("type.convertToPointType", "id", json!({})),
        ("transparency.releaseOpacityMask", "id", json!({})),
        ("shaper.release", "id", json!({})),
        ("shaper.expand", "id", json!({})),
        ("livePaint.gapOptions", "ids", json!({"detect": true, "size": 7})),
        ("imageTrace.setView", "id", json!({"view": "outlines"})),
    ] {
        let naming = |target: NodeId| {
            let mut given = params.clone();
            given[key] = if key == "ids" { json!([target.0]) } else { json!(target.0) };
            given
        };
        for state in STATES {
            let (mut s, target) = art_for(command);
            protect(&mut s, target, state);
            refused(&mut s, command, &naming(target), &refusal(target));
        }
        // With the object editable, the same call is one undo step.
        let (mut s, target) = art_for(command);
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, command, naming(target));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
    }
}

/// Convert To Area Type checks the point type inside a named group. The selected group converts whole.
#[test]
fn converting_type_checks_the_type_inside_a_named_group() {
    let (mut s, _, second) = two_rectangles();
    let texts = [10, 30].map(|y| run(&mut s, "text.create", json!({"x": 310, "y": y, "text": "Hi"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [second.0, texts[0], texts[1]]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.none", json!({}));
    change(&mut s, NodeId(texts[1]), |n| n.locked = true);
    refused(&mut s, "type.convertToAreaType", &json!({"ids": [group]}), &refusal(NodeId(texts[1])));
    run(&mut s, "select.set", json!({"ids": [group]}));
    assert_eq!(run(&mut s, "type.convertToAreaType", json!({}))["ids"], json!(texts));
}

/// The commands that expand a compound path refuse a locked or hidden path of it that is named on its own.
/// They skip the check for a path named with its compound path.
#[test]
fn expanding_a_compound_path_checks_a_path_of_it_named_on_its_own() {
    for command in ["object.expandBrush", "effect.expandAsWireframes", "effect.expandAppearance"] {
        for locked in [true, false] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 100}));
            let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 60.0));
            run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
            run(&mut s, "object.compoundPath.make", json!({}));
            let compound = s.doc().unwrap().selection.objects[0];
            if command == "object.expandBrush" {
                run(&mut s, "brush.apply", json!({"ids": [compound.0], "name": "3 pt. Round"}));
            } else {
                let effect = if command == "effect.expandAppearance" { "path.offsetPath" } else { "threeD.extrude" };
                run(&mut s, "effect.apply", json!({"ids": [compound.0], "effect": effect, "params": {}, "item": null}));
            }
            run(&mut s, "select.none", json!({}));
            change(&mut s, b, |n| (n.locked, n.visible) = (locked, locked));
            refused(&mut s, command, &json!({"ids": [b.0]}), &refusal(b));
            let steps = s.doc().unwrap().history.undo.len();
            run(&mut s, command, json!({"ids": [compound.0, b.0]}));
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}, locked: {locked}");
        }
    }
}

/// Expand Appearance takes a named group that holds a locked object, which stays locked. With
/// `target: "contents"` it expands each object in the group on its own and refuses the locked one.
#[test]
fn expanding_a_named_group_keeps_a_locked_object_in_it_locked() {
    let (mut s, second) = art_for("effect.expandAppearance");
    let other = rect(&mut s, 350.0);
    run(&mut s, "select.set", json!({"ids": [second.0, other.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.none", json!({}));
    change(&mut s, second, |n| n.locked = true);
    refused(&mut s, "effect.expandAppearance", &json!({"ids": [group.0], "target": "contents"}), &refusal(second));
    run(&mut s, "effect.expandAppearance", json!({"ids": [group.0]}));
    let members = s.doc().unwrap().doc.node(group).unwrap().children().unwrap().clone();
    assert_eq!(members.iter().map(|m| m.locked).collect::<Vec<_>>(), [true, false]);
    assert!(members[0].appearance.effects.is_empty(), "the locked object expands with the group");

    // A locked object with nothing to expand does not stop the others.
    let (mut s, second) = art_for("effect.expandAppearance");
    let plain = rect(&mut s, 350.0);
    run(&mut s, "select.none", json!({}));
    change(&mut s, plain, |n| n.locked = true);
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "effect.expandAppearance", json!({"ids": [second.0, plain.0]}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

    // With plain contents, a locked group's own effect stays in place while the other object expands.
    let (mut s, second) = art_for("effect.expandAppearance");
    let (plain, other) = (rect(&mut s, 345.0), rect(&mut s, 350.0));
    run(&mut s, "select.set", json!({"ids": [plain.0, other.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [group.0], "effect": "path.offsetPath", "params": {"offset": 2}, "item": null}));
    run(&mut s, "select.none", json!({}));
    change(&mut s, group, |n| n.locked = true);
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "effect.expandAppearance", json!({"ids": [group.0, second.0], "target": "contents"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert_eq!(s.doc().unwrap().doc.node(group), Some(&before));
}

/// With `keepArt` the objects stay where they are, so New Symbol and Redefine Symbol take one that
/// cannot be edited.
#[test]
fn a_symbol_that_keeps_its_art_takes_an_object_that_cannot_be_edited() {
    for state in STATES {
        let (mut s, first, second) = two_rectangles();
        protect(&mut s, second, state);
        let layers = s.doc().unwrap().doc.layers.clone();
        run(&mut s, "symbol.new", json!({"ids": [first.0, second.0], "name": "Mark", "keepArt": true}));
        run(&mut s, "symbol.update", json!({"ids": [second.0], "name": "Mark", "keepArt": true}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.symbols.len(), 1, "{state}");
        assert_eq!(d.layers, layers, "{state}: the objects stay in place");
    }
}

/// A rectangle on the perspective grid's right plane, or one that is not in perspective yet, with a
/// second artboard under it. Nothing is selected.
fn in_perspective(attached: bool) -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    run(&mut s, "artboard.new", json!({"x": 440, "y": 370, "width": 80, "height": 80}));
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60}))["id"].as_u64().unwrap());
    if attached {
        run(&mut s, "perspective.attach", json!({"ids": [id.0], "plane": "right"}));
    }
    run(&mut s, "select.none", json!({}));
    (s, id)
}

#[test]
fn perspective_commands_refuse_an_object_that_cannot_be_edited() {
    for (command, attached, params) in [
        ("perspective.attach", false, json!({"plane": "right"})),
        ("perspective.release", true, json!({})),
        ("perspective.move", true, json!({"from": [450, 380], "to": [460, 380], "snap": false})),
        ("perspective.transform", true, json!({"matrix": [1, 0, 0, 1, 5, 0]})),
    ] {
        let given = |id: NodeId| {
            let mut given = params.clone();
            given["ids"] = json!([id.0]);
            given
        };
        for state in STATES {
            let (mut s, id) = in_perspective(attached);
            protect(&mut s, id, state);
            refused(&mut s, command, &given(id), &refusal(id));
        }
        // An object named with its layer is checked too.
        let (mut s, id) = in_perspective(attached);
        protect(&mut s, id, "locked");
        let mut with_layer = given(id);
        with_layer["ids"] = json!([s.doc().unwrap().doc.parent_of(id).unwrap().0, id.0]);
        refused(&mut s, command, &with_layer, &refusal(id));
        // With the object editable, the same call is one undo step.
        let (mut s, id) = in_perspective(attached);
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, command, given(id));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
    }
}

#[test]
fn perspective_commands_check_the_objects_in_a_named_layer() {
    for (command, attached, params) in [
        ("perspective.attach", false, json!({"plane": "right"})),
        ("perspective.move", true, json!({"from": [450, 380], "to": [460, 380], "snap": false})),
        ("perspective.transform", true, json!({"matrix": [1, 0, 0, 1, 5, 0]})),
    ] {
        for state in ["locked", "hidden", "on a locked artboard"] {
            let (mut s, id) = in_perspective(attached);
            let d = &s.doc().unwrap().doc;
            let layer = d.parent_of(id).unwrap();
            let mut given = params.clone();
            given["ids"] = json!([layer.0]);
            protect(&mut s, id, state);
            assert!(s.doc().unwrap().doc.is_editable(layer));
            refused(&mut s, command, &given, &refusal(id));
        }
    }
}

#[test]
fn perspective_release_checks_the_named_layer_itself() {
    let (mut s, id) = in_perspective(false);
    let layer = s.doc().unwrap().doc.parent_of(id).unwrap();
    run(&mut s, "perspective.attach", json!({"ids": [layer.0], "plane": "right"}));
    protect(&mut s, id, "locked");

    let params = json!({"ids": [layer.0]});
    change(&mut s, layer, |n| n.locked = true);
    refused(&mut s, "perspective.release", &params, &refusal(layer));
    change(&mut s, layer, |n| n.locked = false);

    let before = s.doc().unwrap();
    let object = before.doc.node(id).unwrap().clone();
    let steps = before.history.undo.len();
    assert!(before.doc.node(layer).unwrap().extras().perspective.is_some());
    run(&mut s, "perspective.release", params);
    let after = s.doc().unwrap();
    assert!(after.doc.node(layer).unwrap().extras().perspective.is_none());
    assert_eq!(after.doc.node(id).unwrap(), &object);
    assert_eq!(after.history.undo.len(), steps + 1);
}

#[test]
fn perspective_attach_can_take_a_named_object_on_a_locked_artboard() {
    let (mut s, id) = in_perspective(false);
    protect(&mut s, id, "on a locked artboard");
    let params = json!({"ids": [id.0], "plane": "right", "onLockedArtboard": true});
    let mut invalid = params.clone();
    invalid["onLockedArtboard"] = json!("true");
    refused(&mut s, "perspective.attach", &invalid, "`onLockedArtboard` must be true or false");
    invalid["from"] = json!([450, 380]);
    invalid["to"] = json!([460, 380]);
    refused(&mut s, "perspective.move", &invalid, "`onLockedArtboard` must be true or false");
    change(&mut s, id, |n| n.locked = true);
    refused(&mut s, "perspective.attach", &params, &refusal(id));
    change(&mut s, id, |n| n.locked = false);
    let steps = s.doc().unwrap().history.undo.len();
    assert_eq!(run(&mut s, "perspective.attach", params)["ids"], json!([id.0]));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// Copies in perspective can come from locked objects because the originals stay in place.
#[test]
fn copying_in_perspective_takes_a_locked_object() {
    for (command, params) in [
        ("perspective.move", json!({"from": [450, 380], "to": [460, 380], "snap": false, "copy": true})),
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 5, 0], "copy": true})),
    ] {
        for state in ["locked", "on a locked artboard"] {
            let (mut s, id) = in_perspective(true);
            protect(&mut s, id, state);
            let before = s.doc().unwrap().doc.node(id).unwrap().clone();
            let mut given = params.clone();
            given["ids"] = json!([id.0]);
            let copies = run(&mut s, command, given)["ids"].clone();
            assert_eq!(copies.as_array().unwrap().len(), 1, "{command}, {state}");
            assert_ne!(copies[0], json!(id.0), "{command}, {state}");
            assert_eq!(s.doc().unwrap().doc.node(id), Some(&before), "{command}, {state}: the object stays as it is");
        }
    }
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
