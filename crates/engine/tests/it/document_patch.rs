//! `document.patch`: node-level changes in the document's own JSON, as one undo step.

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_doc::pattern::TileType;
use vectorcraft_doc::{NodeId, Scaling};
use vectorcraft_engine::Session;

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

/// A document with one layer holding three rectangles a, b, c (bottom first).
fn three_rectangles() -> (Session, u64, [u64; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let mut rectangle = |x| id(&s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap());
    let ids = [rectangle(10), rectangle(50), rectangle(90)];
    let layer = s.active().unwrap().doc.layers[0].id.0;
    (s, layer, ids)
}

fn children(s: &Session, parent: u64) -> Vec<u64> {
    s.active().unwrap().doc.node(NodeId(parent)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect()
}

fn node(s: &mut Session, id: u64) -> Value {
    s.execute("document.node", &json!({"id": id})).unwrap()
}

fn document(s: &mut Session) -> Value {
    s.execute("document.json", &json!({})).unwrap()
}

/// `params` with the base a patch names: `uid`, `revision` and `identity` from `base`, which is
/// `document.inspect`'s reply or a patch's.
fn based(mut params: Value, base: &Value) -> Value {
    for key in ["uid", "revision", "identity"] {
        params[key] = base[key].clone();
    }
    params
}

/// Sends `params` as `document.patch` made from the document as it is now.
fn patch(s: &mut Session, params: &Value) -> vectorcraft_engine::Result<Value> {
    let base = s.execute("document.inspect", &json!({}))?;
    s.execute("document.patch", &based(params.clone(), &base))
}

#[test]
fn inserts_replaces_orders_and_removes_as_one_undo_step() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let before = document(&mut s);

    // A copy of a, moved 100 to the right, as a new object; b's first anchor moved; c removed.
    let mut copy = node(&mut s, a);
    for anchor in copy["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
        anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 100.0);
    }
    let mut moved = node(&mut s, b);
    moved["kind"]["path"]["subpaths"][0]["anchors"][0]["p"] = json!([0.0, 0.0]);
    let result = patch(
        &mut s,
        &json!({
            "label": "Script",
            "insert": [{"parent": layer, "node": copy}],
            "replace": [moved],
            "order": [{"parent": layer, "children": [{"new": 0}, b, a]}],
            "remove": [c],
        }),
    )
    .unwrap();
    let new = result["ids"][0].as_u64().unwrap();
    assert!(![a, b, c].contains(&new), "the insert gets a new id");
    assert_eq!(children(&s, layer), [new, b, a], "the new object is placed by {{new: 0}}");
    let p0 = &s.active().unwrap().doc.node(NodeId(b)).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    assert_eq!((p0.x, p0.y), (0.0, 0.0));
    let new_x = s.active().unwrap().doc.node(NodeId(new)).unwrap().geometric_bounds().unwrap().x0;
    assert_eq!(new_x, 110.0);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&mut s), before, "one undo step undoes the whole patch");
}

#[test]
fn a_container_sent_without_children_keeps_them() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    let mut renamed = node(&mut s, group);
    renamed["name"] = json!("Pair");
    renamed["kind"].as_object_mut().unwrap().remove("children");
    patch(&mut s, &json!({"replace": [renamed]})).unwrap();
    let doc = &s.active().unwrap().doc;
    assert_eq!(doc.node(NodeId(group)).unwrap().name.as_deref(), Some("Pair"));
    assert_eq!(children(&s, group), [a, b]);
    assert!(children(&s, layer).contains(&group));
}

#[test]
fn order_moves_objects_from_other_parents() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    // c moves into the group, between a and b.
    patch(&mut s, &json!({"order": [{"parent": group, "children": [a, c, b]}]})).unwrap();
    assert_eq!(children(&s, group), [a, c, b]);
    assert_eq!(children(&s, layer), [group]);
}

/// As with insert and replace, only layers go in the layer list.
#[test]
fn order_moves_only_layers_into_the_layer_list() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let before = document(&mut s);
    assert!(patch(&mut s, &json!({"order": [{"parent": null, "children": [layer, a]}]})).is_err());
    assert_eq!(document(&mut s), before);
}

/// The art of an opacity mask is a plain group, so the layer it is edited on takes no layer. The object
/// with the mask does not go into its own mask.
#[test]
fn order_moves_no_layer_into_an_opacity_mask_being_edited() {
    let (mut s, _, [a, b, c]) = three_rectangles();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [a, b]})).unwrap();
    let other = id(&s.execute("layer.new", &json!({})).unwrap());
    let editing = s.execute("transparency.editOpacityMask", &json!({"id": a})).unwrap()["layer"].as_u64().unwrap();
    let art = children(&s, editing)[0];
    let before = document(&mut s);
    for moved in [other, a] {
        let e = patch(&mut s, &json!({"order": [{"parent": editing, "children": [art, moved]}]})).unwrap_err().to_string();
        assert!(e.contains(vectorcraft_engine::cmd::STOP_EDITING_OPACITY_MASK), "{e}");
        assert_eq!(document(&mut s), before);
    }
    patch(&mut s, &json!({"order": [{"parent": editing, "children": [art, c]}]})).unwrap();
    assert_eq!(children(&s, editing), [art, c]);
}

#[test]
fn a_failing_patch_changes_nothing() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let before = document(&mut s);
    let failures = [
        // b is left out of its parent's new order.
        json!({"remove": [c], "order": [{"parent": layer, "children": [a]}]}),
        // A path can't go in the layer list.
        json!({"insert": [{"parent": null, "node": node(&mut s, a)}]}),
        // No such object.
        json!({"remove": [a, 999_999]}),
        json!({"replace": [{"id": 999_999, "kind": {"type": "group", "children": []}}]}),
        // {new: k} past the inserts.
        json!({"order": [{"parent": layer, "children": [a, b, c, {"new": 0}]}]}),
        // Not an object.
        json!({"insert": [{"parent": layer, "node": {"kind": {"type": "nonsense"}}}]}),
    ];
    for params in failures {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
}

/// The objects a patch writes stay on the canvas, selected or not, as an edit's do: a file keeps
/// nothing beyond it.
#[test]
fn written_objects_stay_on_the_canvas() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    s.execute("select.none", &json!({})).unwrap();
    let before = document(&mut s);
    let mut far = node(&mut s, a);
    for anchor in far["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
        anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 1e7);
    }
    for params in [json!({"replace": [far]}), json!({"insert": [{"parent": layer, "node": far}]})] {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
}

/// A clipping group's bounds are its clip's, so what it holds is checked too: a child beyond the
/// canvas would be dropped when the document is opened again.
#[test]
fn what_written_objects_hold_stays_on_the_canvas() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let group = s.active().unwrap().doc.parent_of(NodeId(a)).unwrap().0;
    s.execute("select.none", &json!({})).unwrap();
    let before = document(&mut s);
    let mut far = node(&mut s, group);
    let child = far["kind"]["children"].as_array_mut().unwrap().iter_mut().find(|c| c["id"] == json!(a)).unwrap();
    for anchor in child["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
        anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 1e7);
    }
    for params in [json!({"replace": [far]}), json!({"insert": [{"parent": layer, "node": far}]})] {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
}

/// Extending a step is an edit: what was undone before it can't be redone over the patch.
#[test]
fn extend_drops_what_was_undone() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    let step = patch(&mut s, &json!({"remove": [b]})).unwrap()["step"].clone();
    // An edit undone again: the patch's step is the newest one, and the edit's is to redo.
    let d = id(&s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap());
    s.execute("edit.undo", &json!({})).unwrap();
    let mut renamed = node(&mut s, a);
    renamed["name"] = json!("script");
    let steps = s.active().unwrap().history.undo.len();
    patch(&mut s, &json!({"replace": [renamed], "extend": step})).unwrap();
    assert_eq!(s.active().unwrap().history.undo.len(), steps, "the patch extends the step");
    let _ = s.execute("edit.redo", &json!({}));
    assert_eq!(node(&mut s, a)["name"], "script", "a redo doesn't throw the patch away");
    assert!(!children(&s, layer).contains(&d));
}

/// A patch `keep` leaves all of out records no undo step, so what was undone can still be redone.
#[test]
fn a_patch_left_out_entirely_records_nothing() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let d = id(&s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap());
    s.execute("edit.undo", &json!({})).unwrap();
    let copy = s.active().unwrap().doc.clone();
    let params = json!({"replace": [renamed(&copy, a)], "keep": {"objects": [a], "lists": []}});
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skipped"], json!([a]));
    assert!(result.get("step").is_none(), "no step: {result}");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(children(&s, layer).contains(&d), "the undone edit is still there to redo");
}

/// Extending a patch's step closes only the group it opened for that: a group open in another
/// document stays open.
#[test]
fn extend_leaves_other_documents_undo_groups_open() {
    let (mut s, layer, _) = three_rectangles();
    s.begin_undo_group();
    let d = id(&s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap());
    let rectangle = node(&mut s, d);
    s.execute("file.new", &json!({})).unwrap();
    let other = s.active().unwrap().doc.layers[0].id.0;
    let insert = json!([{"parent": other, "node": rectangle}]);
    let step = patch(&mut s, &json!({"insert": insert})).unwrap()["step"].clone();
    patch(&mut s, &json!({"insert": insert, "extend": step})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.end_undo_group(true);
    assert!(!children(&s, layer).contains(&d), "canceling the first document's group takes back its edit");
}

/// As with deleting layers, the last one stays, but a patch may replace it with a new one.
#[test]
fn the_last_layer_stays() {
    let (mut s, layer, _) = three_rectangles();
    let before = document(&mut s);
    assert!(patch(&mut s, &json!({"remove": [layer]})).is_err());
    assert_eq!(document(&mut s), before);
    let new_layer = node(&mut s, layer);
    let result = patch(&mut s, &json!({"remove": [layer], "insert": [{"parent": null, "node": new_layer}]})).unwrap();
    let layers: Vec<u64> = s.active().unwrap().doc.layers.iter().map(|l| l.id.0).collect();
    assert_eq!(layers, [result["ids"][0].as_u64().unwrap()]);
}

#[test]
fn extend_adds_to_the_step_the_last_patch_recorded() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    let before = document(&mut s);
    let steps = s.active().unwrap().history.undo.len();
    let step = patch(&mut s, &json!({"label": "Script", "remove": [a]})).unwrap()["step"].clone();
    let step = patch(&mut s, &json!({"label": "Script", "remove": [b], "extend": step})).unwrap()["step"].clone();
    assert!(step.is_u64(), "an extended step is reported for the next patch");
    assert_eq!(s.active().unwrap().history.undo.len(), steps + 1, "the second patch extends the first one's step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&mut s), before, "one undo undoes both");
}

/// An edit made between two patches keeps its own undo step: the second patch records one.
#[test]
fn extend_leaves_an_edit_made_since_alone() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    let step = patch(&mut s, &json!({"remove": [a]})).unwrap()["step"].clone();
    let d = id(&s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap());
    patch(&mut s, &json!({"remove": [b], "extend": step})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(children(&s, layer).contains(&b) && children(&s, layer).contains(&d), "an undo takes back the second patch alone");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!children(&s, layer).contains(&d) && !children(&s, layer).contains(&a), "the edit in between is its own step");
}

/// Locked art stays as it was, apart from its Lock and Show flags, so a client can unlock it.
#[test]
fn locked_art_stays_as_it_was() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let mut locked = node(&mut s, b);
    locked["locked"] = json!(true);
    patch(&mut s, &json!({"replace": [locked.clone()]})).unwrap();
    let before = document(&mut s);
    let mut moved = locked.clone();
    moved["kind"]["path"]["subpaths"][0]["anchors"][0]["p"] = json!([0.0, 0.0]);
    let mut group = node(&mut s, a);
    group["kind"] = json!({"type": "group", "children": []});
    for params in [
        json!({"replace": [moved]}),
        json!({"remove": [b]}),
        json!({"insert": [{"parent": layer, "node": group}], "order": [{"parent": {"new": 0}, "children": [b]}]}),
    ] {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
    // Where it stacks is the objects around it's too: they can move over it.
    patch(&mut s, &json!({"order": [{"parent": layer, "children": [c, b, a]}]})).unwrap();
    assert_eq!(children(&s, layer), [c, b, a]);
    locked["visible"] = json!(false);
    patch(&mut s, &json!({"replace": [locked.clone()]})).unwrap();
    locked["locked"] = json!(false);
    locked["visible"] = json!(true);
    patch(&mut s, &json!({"replace": [locked]})).unwrap();
    patch(&mut s, &json!({"remove": [b]})).unwrap();
    assert!(!children(&s, layer).contains(&b), "unlocked, it can be removed");
}

/// A client acting for the user, as a script does, may change locked art.
#[test]
fn edit_locked_changes_locked_art() {
    let (mut s, layer, [_, b, _]) = three_rectangles();
    let mut locked = node(&mut s, b);
    locked["locked"] = json!(true);
    patch(&mut s, &json!({"replace": [locked]})).unwrap();
    patch(&mut s, &json!({"remove": [b], "editLocked": true})).unwrap();
    assert!(!children(&s, layer).contains(&b));
}

/// What a locked layer holds is locked: nothing goes in, comes out or changes.
#[test]
fn a_locked_layers_contents_stay_as_they_were() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let mut locked = node(&mut s, layer);
    locked["kind"].as_object_mut().unwrap().remove("children");
    locked["locked"] = json!(true);
    let held = children(&s, layer);
    patch(&mut s, &json!({"replace": [locked]})).unwrap();
    assert_eq!(children(&s, layer), held, "sent without its children, it keeps them");
    let before = document(&mut s);
    let copy = node(&mut s, a);
    let mut renamed = node(&mut s, a);
    renamed["name"] = json!("script");
    for params in [json!({"replace": [renamed]}), json!({"remove": [a]}), json!({"insert": [{"parent": layer, "node": copy}]})] {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
}

/// A patch during an interaction (a script's animation frame while the user drags) applies
/// beneath it: the interaction's next preview keeps it, and what the interaction changed wins.
#[test]
fn a_patch_during_an_interaction_applies_beneath_it() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let x0 = |s: &Session, id: u64| s.active().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    // The user drags a 5 pt to the right.
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    // A script moves a and b 100 pt right, and adds an object on top.
    let moved = |s: &mut Session, id: u64| {
        let mut n = node(s, id);
        for anchor in n["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
            anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 100.0);
        }
        n
    };
    let (moved_a, moved_b, copy) = (moved(&mut s, a), moved(&mut s, b), node(&mut s, b));
    let result = patch(&mut s, &json!({"replace": [moved_a, moved_b], "insert": [{"parent": layer, "node": copy}], "order": [{"parent": layer, "children": [a, b, c, {"new": 0}]}]}),
        )
        .unwrap();
    let new = result["ids"][0].as_u64().unwrap();
    assert_eq!((x0(&s, a), x0(&s, b)), (15.0, 150.0), "the drag wins on a; the script moves b at once");
    // The drag goes on: its preview starts again from the snapshot, which has the script's changes.
    s.preview("object.move", &json!({"ids": [a], "dx": 20, "dy": 0})).unwrap();
    assert_eq!((x0(&s, a), x0(&s, b)), (30.0, 150.0));
    assert!(children(&s, layer).contains(&new), "the new object stays too");
    s.commit_interaction().unwrap();
    assert_eq!((x0(&s, a), x0(&s, b)), (30.0, 150.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((x0(&s, a), x0(&s, b)), (10.0, 150.0), "undoing the drag keeps the script's changes");
}

/// An object a patch beneath a drag removes is no longer selected, as after any edit.
#[test]
fn a_patch_beneath_a_drag_deselects_what_it_removes() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.begin_interaction("Opacity").unwrap();
    s.preview("object.setProps", &json!({"ids": [a], "opacity": 50})).unwrap();
    patch(&mut s, &json!({"remove": [b]})).unwrap();
    assert_eq!(s.active().unwrap().selection.objects, [NodeId(a)]);
}

/// A patch beneath a drag is an edit: what was undone before it can't be redone over it.
#[test]
fn a_patch_beneath_an_interaction_drops_what_was_undone() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    let copy = node(&mut s, b);
    patch(&mut s, &json!({"insert": [{"parent": layer, "node": copy}]})).unwrap();
    s.cancel_interaction().unwrap();
    let patched = document(&mut s);
    let _ = s.execute("edit.redo", &json!({}));
    assert_eq!(document(&mut s), patched, "a redo doesn't throw the patch away");
}

/// A patch beneath a drag drops the layer target that Reselect kept for a redo with what was undone: an
/// object the patch gives that layer's id isn't taken for it.
#[test]
fn a_patch_beneath_an_interaction_drops_the_layer_reselect_kept_for_a_redo() {
    let (mut s, parent, [a, b, _]) = three_rectangles();
    let target = |s: &Session| s.active().unwrap().last_selection_cmd.as_ref().unwrap().target;
    let layer = id(&s.execute("layer.new", &json!({"top": true})).unwrap());
    s.execute("layer.target", &json!({"id": layer})).unwrap();
    s.execute("select.color", &json!({"fill": "#123456"})).unwrap();
    assert_eq!(target(&s), Some(NodeId(layer)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.active().unwrap().doc.node(NodeId(layer)).is_none());
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    let copy = node(&mut s, b);
    let result = patch(&mut s, &json!({"insert": [{"parent": parent, "node": copy}]})).unwrap();
    assert_eq!(result["ids"][0], layer, "the new object has the undone layer's id");
    s.cancel_interaction().unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(target(&s), None);
}

/// Canceling a drag selects again what it had selected, but for what a patch beneath it removed.
#[test]
fn canceling_an_interaction_leaves_out_what_a_patch_removed() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &json!({"remove": [b]})).unwrap();
    s.cancel_interaction().unwrap();
    let selected = &s.active().unwrap().selection.objects;
    assert!(selected.contains(&NodeId(a)) && !selected.contains(&NodeId(b)));
}

/// A patch during a drag of the Selection tool (a script's frame as the user drags) applies beneath
/// the drag too: an object the script read as the drag had moved it, and wrote back, isn't moved by
/// the drag again.
#[test]
fn a_patch_during_a_tool_drag_applies_beneath_it() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let x0 = |s: &Session, id: u64| s.active().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    // In the middle of a, away from its corner widgets:
    let pointer = |s: &mut Session, kind, x| s.pointer(&PointerEvent::new(kind, x, 25.0), ViewInfo::default()).unwrap();
    pointer(&mut s, PointerKind::Down, 25.0);
    pointer(&mut s, PointerKind::Drag, 35.0);
    let dragged = x0(&s, a);
    assert!(dragged > 10.0, "the drag moves a");
    // The script read a as the drag has it, and writes it back with b, which it renamed:
    let mut renamed = node(&mut s, b);
    renamed["name"] = json!("script");
    let read = node(&mut s, a);
    patch(&mut s, &json!({"replace": [read, renamed]})).unwrap();
    assert_eq!(x0(&s, a), dragged, "a stays where the drag has it");
    assert_eq!(node(&mut s, b)["name"], "script", "the rest applies");
    pointer(&mut s, PointerKind::Drag, 45.0);
    pointer(&mut s, PointerKind::Up, 45.0);
    assert_eq!(x0(&s, a), 10.0 + (dragged - 10.0) * 2.0, "the drag goes on from where it was");
}

/// With Real-time Drawing off, a drag's move waits for the release: a patch beneath the drag
/// leaves it waiting, and the release still moves.
#[test]
fn a_patch_beneath_a_held_back_drag_keeps_the_drag() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let x0 = |s: &Session, id: u64| s.active().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    let pointer = |s: &mut Session, kind, x| s.pointer(&PointerEvent::new(kind, x, 25.0), ViewInfo::default()).unwrap();
    pointer(&mut s, PointerKind::Down, 25.0);
    pointer(&mut s, PointerKind::Drag, 35.0);
    assert_eq!(x0(&s, a), 10.0, "the move waits");
    let mut renamed = node(&mut s, b);
    renamed["name"] = json!("script");
    patch(&mut s, &json!({"replace": [renamed]})).unwrap();
    pointer(&mut s, PointerKind::Up, 35.0);
    assert!(x0(&s, a) > 10.0, "the release moves a");
    assert_eq!(node(&mut s, b)["name"], "script");
}

/// The bounding box a move carries is measured again when a patch moves the object beneath the drag.
#[test]
fn a_patch_that_moves_a_held_back_drags_object_moves_the_box_the_drag_carries() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, _, [a, ..]) = three_rectangles();
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    for (kind, x) in [(PointerKind::Down, 25.0), (PointerKind::Drag, 35.0)] {
        s.pointer(&PointerEvent::new(kind, x, 25.0), ViewInfo::default()).unwrap();
    }
    let carried = |s: &Session| s.move_drag_box().unwrap().rect.x0;
    let before = carried(&s);
    let mut moved = node(&mut s, a);
    for anchor in moved["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
        anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 100.0);
    }
    patch(&mut s, &json!({"replace": [moved]})).unwrap();
    assert_eq!(carried(&s), before + 100.0);
}

/// The box a waiting resize shows is measured again when a patch moves the object beneath the drag:
/// it is the box the release gives.
#[test]
fn a_patch_that_moves_a_held_back_drags_object_moves_the_box_of_its_resize() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    // A plain path, which has no width and height of its own as a live rectangle has.
    let corners = json!([{"x": 10, "y": 10}, {"x": 40, "y": 10}, {"x": 25, "y": 40}]);
    let a = id(&s.execute("path.create", &json!({"anchors": corners, "closed": true})).unwrap());
    // Without Use Preview Bounds the resize is a matrix, which goes by where the object is.
    for key in ["realTimeDrawing", "usePreviewBounds"] {
        s.execute("prefs.set", &json!({"key": key, "value": false})).unwrap();
    }
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let pointer = |s: &mut Session, kind, at: f64| s.pointer(&PointerEvent::new(kind, at, at), ViewInfo::default()).unwrap();
    pointer(&mut s, PointerKind::Down, 40.0);
    pointer(&mut s, PointerKind::Drag, 60.0);
    let shown = |s: &mut Session| s.deferred_transform_box().unwrap().0.rect;
    let before = shown(&mut s);
    let mut moved = node(&mut s, a);
    for anchor in moved["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
        anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 100.0);
    }
    patch(&mut s, &json!({"replace": [moved]})).unwrap();
    let after = shown(&mut s);
    assert!(after.x0 > before.x0 + 100.0, "{after:?}, after {before:?}: the matrix scales the patch's 100 pt move too");
    pointer(&mut s, PointerKind::Up, 60.0);
    let kept = s.active().unwrap().doc.node(NodeId(a)).unwrap().geometric_bounds().unwrap();
    assert!((kept.x0 - after.x0).abs() < 1e-6 && (kept.x1 - after.x1).abs() < 1e-6, "{kept:?}, not {after:?}");
}

/// Export assets let go of art a patch during a drag removes, as they do after an edit.
#[test]
fn assets_let_go_of_art_removed_beneath_a_drag() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.execute("assets.add", &json!({"ids": [b]})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &json!({"remove": [b]})).unwrap();
    assert!(s.active().unwrap().doc.assets.is_empty(), "the preview's asset lets go of b");
    s.commit_interaction().unwrap();
    assert!(s.active().unwrap().doc.assets.is_empty());
}

/// A caller whose copy of the document is older says what changed since (`keep`): its patch
/// leaves those objects out, so the newer change stays.
#[test]
fn keep_leaves_out_what_changed_since_the_callers_copy() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    let copy = s.active().unwrap().doc.clone();
    s.execute("object.move", &json!({"ids": [a], "dx": 100, "dy": 0})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    assert_eq!(keep, json!({"objects": [a], "lists": [], "patterns": [], "symbols": []}));
    let mut old_a = serde_json::to_value(copy.node(NodeId(a)).unwrap()).unwrap();
    old_a["name"] = json!("script");
    let mut old_b = serde_json::to_value(copy.node(NodeId(b)).unwrap()).unwrap();
    old_b["name"] = json!("script");
    let result = patch(&mut s, &json!({"replace": [old_a, old_b], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([a]));
    assert_eq!(node(&mut s, b)["name"], "script", "the rest applies");
    assert_ne!(node(&mut s, a)["name"], "script", "the newer move stays");
    assert_eq!(children(&s, layer).len(), 3);
}

/// An object the patch would remove that changed since the caller's copy stays, and so does the
/// order of its parent, which would otherwise leave it out.
#[test]
fn keep_leaves_out_the_order_of_a_parent_that_keeps_a_removed_object() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let copy = s.active().unwrap().doc.clone();
    s.execute("object.move", &json!({"ids": [b], "dx": 100, "dy": 0})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let params = json!({"remove": [b], "order": [{"parent": layer, "children": [c, a]}], "replace": [renamed(&copy, a)], "keep": keep});
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skipped"], json!([b, layer]));
    assert_eq!(children(&s, layer), [a, b, c]);
    assert_eq!(node(&mut s, a)["name"], "script", "the rest applies");
}

/// An order left out moves nothing in, so the parents the objects it listed are in keep their
/// order too, instead of failing on the objects that stay.
#[test]
fn keep_leaves_out_the_order_an_object_would_have_left() {
    let (mut s, [a, b, c], group) = grouped();
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let copy = s.active().unwrap().doc.clone();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    // b moves from the group to the layer, whose order changed meanwhile:
    let params = json!({
        "order": [{"parent": group, "children": [a]}, {"parent": layer, "children": [group, b, c]}],
        "replace": [renamed(&copy, a)],
        "keep": keep,
    });
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skipped"], json!([layer, group]));
    assert_eq!(children(&s, group), [a, b]);
    assert_eq!(children(&s, layer), [c, group], "the newer order stays");
    assert_eq!(node(&mut s, a)["name"], "script", "the rest applies");
}

/// A new object an order left out would have moved stays where it went in, so the order of that
/// parent is left out too.
#[test]
fn keep_leaves_out_the_order_a_new_object_would_have_left() {
    let (mut s, [a, b, c], group) = grouped();
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let copy = s.active().unwrap().doc.clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    // A copy of c goes into the layer, and from there into the group, whose order changed
    // meanwhile:
    let copy_of_c = serde_json::to_value(copy.node(NodeId(c)).unwrap()).unwrap();
    let params = json!({
        "insert": [{"parent": layer, "node": copy_of_c}],
        "order": [{"parent": group, "children": [a, b, {"new": 0}]}, {"parent": layer, "children": [group, c]}],
        "replace": [renamed(&copy, c)],
        "keep": keep,
    });
    let result = patch(&mut s, &params).unwrap();
    let new = result["ids"][0].as_u64().unwrap();
    assert_eq!(result["skipped"], json!([group, layer]));
    assert_eq!(children(&s, group), [b, a], "the newer order stays");
    assert_eq!(children(&s, layer), [group, c, new], "the new object stays on top of the layer");
    assert_eq!(node(&mut s, c)["name"], "script", "the rest applies");
}

/// A layer order left out is reported apart from the objects, as the layer list has no id.
#[test]
fn keep_reports_a_layer_order_left_out() {
    let (mut s, first, [a, ..]) = three_rectangles();
    s.execute("layer.new", &json!({})).unwrap();
    let layers = |s: &Session| s.active().unwrap().doc.layers.iter().map(|l| l.id.0).collect::<Vec<_>>();
    let second = layers(&s).into_iter().find(|l| *l != first).unwrap();
    let copy = s.active().unwrap().doc.clone();
    s.execute("layer.new", &json!({})).unwrap();
    let now = layers(&s);
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let params = json!({"order": [{"parent": null, "children": [second, first]}], "replace": [renamed(&copy, a)], "keep": keep});
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skipped"], json!([]));
    assert_eq!(result["skippedLayers"], true);
    assert_eq!(layers(&s), now, "the newer layer stays");
    assert_eq!(node(&mut s, a)["name"], "script", "the rest applies");
}

/// A container made a path since the caller's copy holds nothing more: what it held counts as
/// deleted.
#[test]
fn keep_leaves_out_what_a_container_held_before_it_became_a_path() {
    let (mut s, [a, _, c], group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    let mut path = node(&mut s, c);
    path["id"] = json!(group);
    patch(&mut s, &json!({"replace": [path]})).unwrap();
    assert!(s.active().unwrap().doc.node(NodeId(group)).unwrap().children().is_none(), "a path now");
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let result = patch(&mut s, &json!({"replace": [renamed(&copy, a), renamed(&copy, c)], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([a]));
    assert_eq!(node(&mut s, c)["name"], "script", "the rest applies");
}

/// An object that moved to another parent since the caller's copy counts as changed with what
/// changed inside it.
#[test]
fn keep_follows_objects_into_their_new_parent() {
    let (mut s, [a, ..], group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    // A new layer takes the group, and a moves inside it:
    let mut layer = node(&mut s, copy.layers[0].id.0);
    layer["kind"]["children"] = json!([]);
    let mut moved = node(&mut s, a);
    for anchor in moved["kind"]["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap() {
        anchor["p"][0] = json!(anchor["p"][0].as_f64().unwrap() + 100.0);
    }
    let params = json!({"insert": [{"parent": null, "node": layer}], "replace": [moved], "order": [{"parent": {"new": 0}, "children": [group]}]});
    patch(&mut s, &params).unwrap();
    let moved = node(&mut s, a);
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let result = patch(&mut s, &json!({"replace": [renamed(&copy, a)], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([a]));
    assert_eq!(node(&mut s, a), moved, "the newer move stays");
}

/// Rectangles a and b grouped, c beside the group, and the group.
fn grouped() -> (Session, [u64; 3], u64) {
    let (mut s, _, ids) = three_rectangles();
    s.execute("select.set", &json!({"ids": [ids[0], ids[1]]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    (s, ids, group)
}

/// Groups may swap nesting, whichever order the lists come in; an object still can't go into
/// itself.
#[test]
fn groups_swap_nesting() {
    let (mut s, [a, b, c], inner) = grouped();
    s.execute("select.set", &json!({"ids": [inner, c]})).unwrap();
    let outer = id(&s.execute("object.group", &json!({})).unwrap());
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let before = document(&mut s);
    let cycle = json!({"order": [{"parent": inner, "children": [a, b, outer]}]});
    assert!(patch(&mut s, &cycle).is_err());
    assert_eq!(document(&mut s), before);
    let swapped = json!({"order": [{"parent": inner, "children": [a, b, outer]}, {"parent": layer, "children": [inner]}]});
    patch(&mut s, &swapped).unwrap();
    assert_eq!(children(&s, layer), [inner]);
    assert_eq!(children(&s, inner), [a, b, outer]);
    assert_eq!(children(&s, outer), [c]);
}

/// `object` in `doc` as `document.node` gives it, named "script".
fn renamed(doc: &vectorcraft_doc::Document, object: u64) -> Value {
    let mut node = serde_json::to_value(doc.node(NodeId(object)).unwrap()).unwrap();
    node["name"] = json!("script");
    node
}

/// A container's own fields count as a change, though its children are the same.
#[test]
fn keep_leaves_out_a_container_whose_own_fields_changed() {
    let (mut s, _, group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    s.execute("object.setProps", &json!({"ids": [group], "visible": false})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let mut stale = renamed(&copy, group);
    stale["kind"].as_object_mut().unwrap().remove("children");
    let result = patch(&mut s, &json!({"replace": [stale], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([group]));
    assert_eq!(node(&mut s, group)["visible"], false, "the newer change stays");
}

/// A remove, or a container sent with its children, would write over what changed inside it:
/// the patch leaves it out. Sent without its children, the container still takes its fields.
#[test]
fn keep_leaves_out_a_container_sent_whole_when_what_it_holds_changed() {
    let (mut s, [a, b, _], group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    s.execute("object.move", &json!({"ids": [a], "dx": 100, "dy": 0})).unwrap();
    let moved = node(&mut s, a);
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    for params in [json!({"replace": [renamed(&copy, group)]}), json!({"remove": [group]})] {
        let mut params = params;
        params["keep"] = keep.clone();
        let result = patch(&mut s, &params).unwrap();
        assert_eq!(result["skipped"], json!([group]), "{params}");
        assert_eq!(node(&mut s, a), moved, "{params}");
    }
    // Its children in a newer order:
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let result = patch(&mut s, &json!({"replace": [renamed(&copy, group)], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([group]));
    assert_eq!(children(&s, group), [b, a], "the newer order stays");
    let mut fields = renamed(&copy, group);
    fields["kind"].as_object_mut().unwrap().remove("children");
    let result = patch(&mut s, &json!({"replace": [fields], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([]));
    assert_eq!(node(&mut s, group)["name"], "script");
    assert_eq!(children(&s, group), [b, a]);
}

/// An order of a container whose replacement is left out would miss the children the replacement
/// would have removed: it's left out too, and the rest applies.
#[test]
fn keep_leaves_out_the_order_of_a_container_it_keeps_whole() {
    let (mut s, [a, b, c], group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    s.execute("object.setProps", &json!({"ids": [b], "name": "newer"})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let mut stale = renamed(&copy, group);
    stale["kind"]["children"].as_array_mut().unwrap().retain(|child| child["id"] == json!(a));
    let params = json!({"replace": [stale, renamed(&copy, c)], "order": [{"parent": group, "children": [a]}], "keep": keep});
    patch(&mut s, &params).unwrap();
    assert_eq!(children(&s, group), [a, b]);
    assert_eq!(node(&mut s, b)["name"], "newer");
    assert_eq!(node(&mut s, c)["name"], "script", "the rest applies");
}

/// A `keep` that isn't an object would protect nothing: it's an error.
#[test]
fn keep_is_an_object() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    assert!(patch(&mut s, &json!({"remove": [a], "keep": [a]})).is_err());
    assert!(children(&s, layer).contains(&a));
}

/// Objects deleted since the caller's copy, and what they held, are left out, not an error that
/// fails the rest of the patch.
#[test]
fn keep_leaves_out_deleted_objects() {
    let (mut s, [a, _, c], group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let params = json!({"replace": [renamed(&copy, a), renamed(&copy, c)], "remove": [group], "keep": keep});
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skipped"], json!([group, a]));
    assert_eq!(node(&mut s, c)["name"], "script", "the rest applies");
}

/// An order that moves a deleted object is left out, and the rest applies. Without `keep` it's an
/// error.
#[test]
fn keep_leaves_out_an_order_of_a_deleted_object() {
    let (mut s, [a, b, c], group) = grouped();
    let copy = s.active().unwrap().doc.clone();
    let layer = copy.layers[0].id.0;
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let mut params = json!({"replace": [renamed(&copy, a)], "order": [{"parent": group, "children": [c, a, b]}]});
    assert!(patch(&mut s, &params).is_err());
    params["keep"] = keep;
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skipped"], json!([group]));
    assert_eq!(node(&mut s, a)["name"], "script", "the rest applies");
    assert_eq!(children(&s, layer), [group]);
}

/// A container sent with its children holds only objects it held: an object from elsewhere
/// would be in the document twice.
#[test]
fn a_container_sent_whole_holds_only_what_it_held() {
    let (mut s, [_, _, c], group) = grouped();
    let before = document(&mut s);
    let mut whole = node(&mut s, group);
    whole["kind"]["children"].as_array_mut().unwrap().push(node(&mut s, c));
    assert!(patch(&mut s, &json!({"replace": [whole]})).is_err());
    assert_eq!(document(&mut s), before);
    // Its own children, in another order, are fine:
    let mut whole = node(&mut s, group);
    whole["kind"]["children"].as_array_mut().unwrap().reverse();
    patch(&mut s, &json!({"replace": [whole]})).unwrap();
}

/// A container sent with its children keeps the objects the same patch inserts into it.
#[test]
fn a_container_sent_whole_keeps_what_the_patch_inserts() {
    let (mut s, [a, b, c], group) = grouped();
    let mut whole = node(&mut s, group);
    whole["name"] = json!("Pair");
    let copy = node(&mut s, c);
    let result = patch(&mut s, &json!({"insert": [{"parent": group, "node": copy}], "replace": [whole]})).unwrap();
    let new = result["ids"][0].as_u64().unwrap();
    assert_eq!(children(&s, group), [a, b, new]);
    assert_eq!(node(&mut s, group)["name"], "Pair");
}

/// A new group gets its new and its existing children in one patch: an insert or an order list
/// names it as `{new: k}`. Existing objects keep their ids.
#[test]
fn new_parents_take_new_and_existing_children() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let mut group = node(&mut s, layer);
    group["kind"] = json!({"type": "group", "children": []});
    group["name"] = json!("Group");
    let copy = node(&mut s, a);
    let result = patch(
        &mut s,
        &json!({
            "insert": [{"parent": layer, "node": group}, {"parent": {"new": 0}, "node": copy}],
            "order": [
                {"parent": layer, "children": [a, {"new": 0}]},
                {"parent": {"new": 0}, "children": [b, {"new": 1}, c]},
            ],
        }),
    )
    .unwrap();
    let ids: Vec<u64> = result["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(children(&s, layer), [a, ids[0]]);
    assert_eq!(children(&s, ids[0]), [b, ids[1], c], "b and c moved in, keeping their ids");
    let again = node(&mut s, a);
    assert!(patch(&mut s, &json!({"insert": [{"parent": {"new": 0}, "node": again}]})).is_err(), "only an earlier insert");
}

/// Area type frames `a` (with more text than it holds), `b` and `c` (empty), side by side, and the
/// layer they're on.
fn three_frames() -> (Session, u64, [u64; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 400})).unwrap();
    let text = "Text in an area breaks into lines that fit it. ".repeat(12);
    let mut frame = |x, text: &str| {
        id(&s.execute("text.create", &json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": 100, "height": 120}})).unwrap())
    };
    let ids = [frame(10, &text), frame(150, ""), frame(290, "")];
    let layer = s.active().unwrap().doc.layers[0].id.0;
    (s, layer, ids)
}

fn threads(s: &Session) -> Vec<Vec<u64>> {
    s.active().unwrap().doc.text_threads.iter().map(|t| t.iter().map(|id| id.0).collect()).collect()
}

fn text(s: &Session, id: u64) -> String {
    match &s.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => panic!("{id} isn't text"),
    }
}

/// `threads` makes each list of frames one thread, which the threads they were in lose; a list of
/// one frame takes it out of its thread. The stories flow across the frames again, in one undo step.
#[test]
fn threads_link_frames_and_take_them_out() {
    let (mut s, _, [a, b, c]) = three_frames();
    let story = text(&s, a);
    patch(&mut s, &json!({"threads": [[a, b]]})).unwrap();
    assert_eq!(threads(&s), [[a, b]]);
    assert!(!text(&s, b).is_empty(), "the story flows on into b");
    assert_eq!(text(&s, a) + &text(&s, b), story);

    // c takes a's place in front of b: a's thread loses it.
    patch(&mut s, &json!({"threads": [[c, b]]})).unwrap();
    assert_eq!(threads(&s), [[c, b]]);

    patch(&mut s, &json!({"threads": [[b]]})).unwrap();
    assert!(threads(&s).is_empty(), "a thread of one frame is none");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(threads(&s), [[c, b]], "one undo step");
}

/// A frame inserted by the same patch can be threaded, as `{new: k}`.
#[test]
fn threads_take_new_frames() {
    let (mut s, layer, [a, b, _]) = three_frames();
    let copy = node(&mut s, b);
    let result = patch(&mut s, &json!({"insert": [{"parent": layer, "node": copy}], "threads": [[a, {"new": 0}]]})).unwrap();
    let new = result["ids"][0].as_u64().unwrap();
    assert_eq!(threads(&s), [[a, new]]);
    assert!(!text(&s, new).is_empty(), "the story flows into the new frame");
}

/// A patch during a drag settles as an edit does: a thread it makes flows in the drag's preview
/// and in the document the drag goes on from.
#[test]
fn threads_flow_beneath_a_drag() {
    let (mut s, _, [a, b, c]) = three_frames();
    let story = text(&s, a);
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [c], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &json!({"threads": [[a, b]]})).unwrap();
    assert!(!text(&s, b).is_empty(), "the story flows on into b");
    assert_eq!(text(&s, a) + &text(&s, b), story);
    s.preview("object.move", &json!({"ids": [c], "dx": 10, "dy": 0})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(text(&s, a) + &text(&s, b), story, "and stays flowed");
}

/// A connector bound to an object that a patch during a drag moves follows it, in the drag's
/// preview and in the document the drag goes on from.
#[test]
fn connectors_follow_beneath_a_drag() {
    let (mut s, _, [a, _, c]) = three_rectangles();
    let wire = id(&s.execute("connector.create", &json!({"start": [10, 200], "end": {"object": a, "port": "bottom"}})).unwrap());
    let end = |s: &mut Session| s.execute("connector.get", &json!({"id": wire})).unwrap()["points"][1].clone();
    assert_eq!(end(&mut s), json!([25.0, 40.0]));
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [c], "dx": 5, "dy": 0})).unwrap();
    let mut moved = s.active().unwrap().doc.node(NodeId(a)).unwrap().clone();
    moved.transform(Affine::translate((100.0, 0.0)), Scaling::default());
    patch(&mut s, &json!({"replace": [moved]})).unwrap();
    assert_eq!(end(&mut s), json!([125.0, 40.0]), "it follows at once");
    s.preview("object.move", &json!({"ids": [c], "dx": 10, "dy": 0})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(end(&mut s), json!([125.0, 40.0]), "and undoing the drag keeps it there");
}

/// A connector that replaces an object follows what it's bound to, also as the document's first.
#[test]
fn a_connector_put_in_by_replace_follows() {
    let (mut s, _, [a, _, c]) = three_rectangles();
    let wire = id(&s.execute("connector.create", &json!({"start": [10, 200], "end": {"object": a, "port": "bottom"}})).unwrap());
    let mut connector = node(&mut s, wire);
    s.execute("edit.undo", &json!({})).unwrap();
    connector["id"] = json!(c);
    patch(&mut s, &json!({"replace": [connector]})).unwrap();
    s.execute("object.move", &json!({"ids": [a], "dx": 100, "dy": 0})).unwrap();
    assert_eq!(s.execute("connector.get", &json!({"id": c})).unwrap()["points"][1], json!([125.0, 40.0]));
}

/// Isolation ends when a patch beneath a drag removes the isolated object, in the preview and once
/// the drag is canceled.
#[test]
fn isolation_ends_with_an_object_removed_beneath_a_drag() {
    let (mut s, [_, _, c], group) = grouped();
    s.execute("object.isolate", &json!({"id": group})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [c], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &json!({"remove": [group]})).unwrap();
    assert_eq!(s.active().unwrap().isolation, None);
    s.cancel_interaction().unwrap();
    assert_eq!(s.active().unwrap().isolation, None, "canceling doesn't bring it back");
}

/// A compound path draws its paths alone, and layers go only in layers: anything else is refused,
/// also inside an object that comes whole.
#[test]
fn containers_hold_only_what_they_can() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = children(&s, layer).into_iter().find(|id| *id != c).unwrap();
    let text = id(&s.execute("text.create", &json!({"x": 10, "y": 300, "text": "Point"})).unwrap());
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    let (text_node, path, layer_node) = (node(&mut s, text), node(&mut s, c), node(&mut s, layer));
    let mut compound_with_text = node(&mut s, compound);
    compound_with_text["kind"]["children"].as_array_mut().unwrap().push(text_node.clone());
    let mut group_to_compound = compound_with_text.clone();
    group_to_compound["id"] = json!(group);
    group_to_compound["kind"].as_object_mut().unwrap().remove("children");
    let mut group_with_layer = node(&mut s, group);
    group_with_layer["kind"]["children"] = json!([layer_node]);
    let before = document(&mut s);
    for params in [
        json!({"insert": [{"parent": compound, "node": text_node}]}),
        json!({"insert": [{"parent": layer, "node": compound_with_text}]}),
        json!({"replace": [group_to_compound]}),
        json!({"insert": [{"parent": group, "node": layer_node}]}),
        json!({"insert": [{"parent": layer, "node": group_with_layer}]}),
    ] {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
    patch(&mut s, &json!({"insert": [{"parent": compound, "node": path}]})).unwrap();
    assert_eq!(children(&s, compound).len(), 3);
}

/// An order that takes a path out of a compound path leaves the path's own appearance, which the
/// patch does not name. Replaced in the same patch with the compound path's appearance, the path has
/// that one. Undo puts it back in the compound path.
#[test]
fn a_path_an_order_takes_out_of_a_compound_path_has_the_appearance_the_patch_gives() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let compound = id(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let drawn = node(&mut s, compound)["appearance"].clone();
    let member = node(&mut s, b);
    assert_ne!(member["appearance"], drawn, "the compound path holds the paint");
    let mut painted = member.clone();
    painted["appearance"].clone_from(&drawn);
    let before = document(&mut s);
    let order = json!([{"parent": layer, "children": [compound, c, b]}]);
    let cases = [(json!({ "order": order }), &member["appearance"]), (json!({"order": order, "replace": [painted]}), &drawn)];
    for (params, expected) in cases {
        patch(&mut s, &params).unwrap();
        assert_eq!(children(&s, layer), [compound, c, b]);
        assert_eq!(children(&s, compound), [a]);
        assert_eq!(&node(&mut s, b)["appearance"], expected);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(document(&mut s), before);
    }
}

/// A patch made from an older copy of the document is refused once the user changed it, unless
/// it names what changed since (`keep`), and always after a revert: it would undo their changes.
#[test]
fn a_patch_from_an_older_copy_is_refused() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    // The user moves a after the client read the document.
    s.execute("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    let before = document(&mut s);
    let remove = based(json!({"remove": [a]}), &base);
    assert!(s.execute("document.patch", &remove).is_err());
    assert_eq!(document(&mut s), before, "the user's move stays");
    // Named as changed, a is left out, and the rest of the patch applies.
    let insert = based(json!({"insert": [{"parent": layer, "node": node(&mut s, a)}], "keep": {"objects": [a], "lists": []}}), &base);
    let result = s.execute("document.patch", &insert).unwrap();
    assert_eq!(children(&s, layer).len(), 4);
    // What it returns is the base of the next patch.
    s.execute("document.patch", &based(json!({"remove": [result["ids"][0]]}), &result)).unwrap();
    assert_eq!(children(&s, layer).len(), 3);
}

/// After File › Revert the document is another one: a patch from before is refused, `keep` or
/// not.
#[test]
fn a_patch_from_before_a_revert_is_refused() {
    let (mut s, _, [a, ..]) = three_rectangles();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    // The same drawing again, as a revert loads it.
    let reverted = (*s.active().unwrap().doc).clone();
    assert!(s.replace_document(0, reverted));
    let before = document(&mut s);
    let params = based(json!({"remove": [a], "keep": {"objects": [], "lists": []}}), &base);
    assert!(s.execute("document.patch", &params).is_err());
    assert_eq!(document(&mut s), before);
}

/// What a client sends is kept within the ranges a file's is: type values in range, mask art and
/// tags with ids of their own, so the document saves and reopens as it is.
#[test]
fn sent_objects_are_kept_in_range_as_a_file_is() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let text = id(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Hi"})).unwrap());
    let mut sent = s.active().unwrap().doc.node(NodeId(text)).unwrap().clone();
    let vectorcraft_doc::NodeKind::Text(t) = &mut sent.kind else { panic!("type") };
    t.runs[0].style.size = -5.0;
    // Mask art with the id of rectangle a, and a tag without an id:
    let art = s.active().unwrap().doc.node(NodeId(a)).unwrap().clone();
    sent.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    sent.edit_attrs(|attrs| attrs.tags.push(vectorcraft_doc::ObjectTag { id: 0, name: "role".into(), value: "title".into() }));
    patch(&mut s, &json!({"replace": [serde_json::to_value(&sent).unwrap()]})).unwrap();

    let doc = &s.active().unwrap().doc;
    let kept = doc.node(NodeId(text)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &kept.kind else { panic!("type") };
    assert!(t.runs[0].style.size > 0.0, "a size out of range is put back in it");
    let mask = kept.extras().mask.as_ref().unwrap().art.id.0;
    let mut ids = vec![];
    doc.layers.iter().for_each(|l| l.walk(&mut |n| ids.push(n.id.0)));
    assert!(!ids.contains(&mask), "the mask art gets an id of its own");
    let tag = kept.extras().attrs.as_ref().unwrap().tags[0].id;
    assert!(tag != 0 && tag < doc.peek_next_id(), "the tag gets an id of its own");
    assert_eq!(children(&s, layer).len(), 4);

    let reopened = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    let saved = |d: &vectorcraft_doc::Document| serde_json::to_value(d.node(NodeId(text)).unwrap()).unwrap();
    assert_eq!(saved(&reopened), saved(doc), "it saves and reopens as it is");
}

/// A patch that replaces an object with an opacity mask gives repeated ids in masks new ones, as opening a file does.
/// A mask that two other objects share gets them for the second one, and its random effect keeps the value it had.
#[test]
fn a_patch_keeps_the_random_look_of_an_opacity_mask_that_other_objects_share() {
    use vectorcraft_doc::{Effect, OpacityMask, random_transform::share};
    let (mut s, _, [a, b, c]) = three_rectangles();
    s.edit("Masks", |d, _| {
        let mut plain = d.node(NodeId(c)).unwrap().clone();
        plain.id = d.alloc_id();
        let mut random = plain.clone();
        random.id = d.alloc_id();
        random.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"random": true, "moveH": 100}), visible: true });
        let shared = OpacityMask::new(random, true);
        for (id, mask) in [(a, shared.clone()), (b, shared), (c, OpacityMask::new(plain, true))] {
            d.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(mask));
        }
        Ok(())
    })
    .unwrap();
    let mask_of = |s: &Session, id: u64| s.active().unwrap().doc.node(NodeId(id)).unwrap().extras().mask.as_ref().unwrap().art.clone();
    let before = mask_of(&s, a);
    let mut sent = node(&mut s, c);
    sent["opacity"] = json!(0.5);
    patch(&mut s, &json!({"replace": [sent]})).unwrap();
    assert_eq!(s.active().unwrap().doc.node(NodeId(c)).unwrap().opacity, 0.5);
    let [first, second] = [a, b].map(|id| mask_of(&s, id));
    assert_eq!(first, before, "the first object has the mask as it was");
    assert_ne!(second.id, before.id);
    let params = &second.appearance.effects[0].params;
    assert_eq!((&params["random"], &params["moveH"]), (&json!(false), &json!(100.0 * share(before.id.0, 2))));
}

/// A Repeater's last object is its boundary: an order can't put a group there, but may reorder the
/// rest.
#[test]
fn a_repeater_keeps_a_path_as_its_boundary() {
    let (mut s, [a, b, c], group) = grouped();
    let boundary = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 300, "height": 300})).unwrap());
    let params = json!({"ids": [group, c, boundary], "boundary": boundary});
    let repeater = id(&s.execute("object.repeater.make", &params).unwrap());
    let before = document(&mut s);
    let order = |children: [u64; 3]| json!({"order": [{"parent": repeater, "children": children}]});
    assert!(patch(&mut s, &order([boundary, c, group])).is_err());
    assert_eq!(document(&mut s), before);
    patch(&mut s, &order([c, group, boundary])).unwrap();
    assert_eq!(children(&s, repeater), [c, group, boundary]);
    assert_eq!(children(&s, group), [a, b]);
}

/// An order may make type or an image the boundary of a Repeater, which then fills its letters or its frame.
#[test]
fn a_repeater_takes_text_and_an_image_as_its_boundary() {
    let (mut s, [a, ..]) = {
        let (s, _, ids) = three_rectangles();
        (s, ids)
    };
    let text = id(&s.execute("text.create", &json!({"x": 10, "y": 90, "text": "HI", "size": 60, "font": "Inter"})).unwrap());
    let mut png = Vec::new();
    let pixels = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [20, 20]})).unwrap();
    let picture = s.active().unwrap().selection.objects[0].0;
    let boundary = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 300, "height": 300})).unwrap());
    let params = json!({"ids": [a, text, picture, boundary], "boundary": boundary});
    let repeater = id(&s.execute("object.repeater.make", &params).unwrap());
    for order in [[a, boundary, picture, text], [a, boundary, text, picture]] {
        patch(&mut s, &json!({"order": [{"parent": repeater, "children": order}]})).unwrap();
        assert_eq!(children(&s, repeater), order);
        let doc = &s.active().unwrap().doc;
        let vectorcraft_doc::NodeKind::Repeat(spec) = &doc.node(NodeId(repeater)).unwrap().kind else { panic!("a Repeat") };
        let area = spec.boundary_area().unwrap().geometric_bounds().unwrap();
        assert!(area.width() > 0.0 && area.height() > 0.0, "{area:?}");
        assert_eq!(spec.boundary().unwrap().id, NodeId(order[3]));
    }
}

/// Ruler guides stay above a layer's art, wherever an order lists them.
#[test]
fn ruler_guides_stay_above_the_art() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    s.execute("guide.add", &json!({"vertical": true, "pos": 20})).unwrap();
    let guide = *children(&s, layer).last().unwrap();
    assert_ne!(guide, c);
    patch(&mut s, &json!({"order": [{"parent": layer, "children": [guide, c, b, a]}]})).unwrap();
    assert_eq!(children(&s, layer), [c, b, a, guide]);
}

/// A connector in an inserted group follows the copy of its target in that group.
#[test]
fn a_connector_inserted_with_its_target_follows_it() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let wire = id(&s.execute("connector.create", &json!({"start": [10, 200], "end": {"object": a, "port": "bottom"}})).unwrap());
    s.execute("select.set", &json!({"ids": [a, wire]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    let group = node(&mut s, group);
    let copy = patch(&mut s, &json!({"insert": [{"parent": layer, "node": group}]})).unwrap()["ids"][0].as_u64().unwrap();
    let [target, wire]: [u64; 2] = children(&s, copy).try_into().unwrap();
    let end = |s: &mut Session| s.execute("connector.get", &json!({"id": wire})).unwrap()["points"][1].clone();
    let before = end(&mut s);
    s.execute("object.move", &json!({"ids": [target], "dx": 100, "dy": 0})).unwrap();
    assert_ne!(end(&mut s), before);
}

/// A patch of what the document has already records nothing, so what was undone can be redone.
#[test]
fn a_patch_that_changes_nothing_records_nothing() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let d = id(&s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap());
    s.execute("edit.undo", &json!({})).unwrap();
    let same = json!({"replace": [node(&mut s, a)], "order": [{"parent": layer, "children": [a, b, c]}]});
    assert!(patch(&mut s, &same).unwrap().get("step").is_none());
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [c], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &same).unwrap();
    s.cancel_interaction().unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(children(&s, layer).contains(&d));
}

/// Canceling an undo group doesn't bring back a redo that would throw away a patch made in it
/// beneath a drag, which the cancel keeps.
#[test]
fn canceling_a_group_brings_back_no_redo_over_a_patch() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let copy = node(&mut s, b);
    s.begin_undo_group();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &json!({"insert": [{"parent": layer, "node": copy}]})).unwrap();
    s.cancel_interaction().unwrap();
    s.end_undo_group(true);
    let patched = document(&mut s);
    assert_eq!(children(&s, layer).len(), 4);
    let _ = s.execute("edit.redo", &json!({}));
    assert_eq!(document(&mut s), patched);
}

/// Sending a thread as it is changes no locked frame's, though the document then lists it last.
#[test]
fn an_unchanged_thread_passes_the_lock_check() {
    let (mut s, _, [a, b, c]) = three_frames();
    let d = id(&s.execute("text.create", &json!({"x": 430, "y": 10, "text": "", "size": 12, "area": {"width": 100, "height": 120}})).unwrap());
    patch(&mut s, &json!({"threads": [[a, b], [c, d]]})).unwrap();
    s.execute("object.setProps", &json!({"ids": [a, c], "locked": true})).unwrap();
    patch(&mut s, &json!({"threads": [[a, b]]})).unwrap();
    assert!(threads(&s).contains(&vec![a, b]) && threads(&s).contains(&vec![c, d]));
    assert!(patch(&mut s, &json!({"threads": [[b, a]]})).is_err(), "another order is a change");
    assert!(patch(&mut s, &json!({"remove": [b]})).is_err(), "so is a frame that goes");
}

/// Only area type threads, and a frame is in one thread: a patch that says otherwise changes
/// nothing.
#[test]
fn threads_take_area_type_once() {
    let (mut s, _, [a, b, c]) = three_frames();
    let point = id(&s.execute("text.create", &json!({"x": 10, "y": 300, "text": "Point"})).unwrap());
    let before = document(&mut s);
    assert!(patch(&mut s, &json!({"threads": [[a, point]]})).is_err());
    assert!(patch(&mut s, &json!({"threads": [[a, b], [b, c]]})).is_err());
    assert_eq!(document(&mut s), before);
}

/// Rectangle a as a pattern "Tiles" 40 × 20, of grid tiles with Size Tile to Art off.
fn tiles() -> (Session, [u64; 3]) {
    let (mut s, _, ids) = three_rectangles();
    s.execute("object.pattern.make", &json!({"ids": [ids[0]], "name": "Tiles", "width": 40, "height": 20, "edit": false})).unwrap();
    (s, ids)
}

fn tile(s: &Session, name: &str) -> [f64; 4] {
    let tile = s.active().unwrap().doc.pattern(name).unwrap().tile;
    [tile.x0, tile.y0, tile.width(), tile.height()]
}

#[test]
fn patterns_are_made_with_their_swatch() {
    let (mut s, _, [a, ..]) = three_rectangles();
    let art = node(&mut s, a);
    patch(&mut s, &json!({"patterns": [{"name": "Dots", "art": [art]}]})).unwrap();
    let doc = &s.active().unwrap().doc;
    assert_eq!(doc.pattern("Dots").unwrap().art.len(), 1);
    assert_ne!(doc.pattern("Dots").unwrap().art[0].id.0, a, "the art gets new ids");
    assert!(doc.swatch_name_taken("Dots"), "as Make does, it gets a swatch");
    assert_eq!(tile(&s, "Dots"), [10.0, 10.0, 30.0, 30.0], "without a tile, the art's bounds");
}

/// A connector sent in a pattern's art is attached to the copies of the objects it names there.
#[test]
fn a_connector_in_pattern_art_is_attached_to_the_art_sent_with_it() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    let ends = json!({"start": {"object": a, "port": "right"}, "end": {"object": b, "port": "left"}});
    let wire = id(&s.execute("connector.create", &ends).unwrap());
    let art = [a, b, wire].map(|id| node(&mut s, id));
    patch(&mut s, &json!({"patterns": [{"name": "Joined", "art": art}]})).unwrap();
    let art = &s.active().unwrap().doc.pattern("Joined").unwrap().art;
    let connector = art[2].extras().connector.unwrap();
    assert_eq!([connector.start, connector.end].map(|end| end.unwrap().object), [art[0].id, art[1].id]);
    assert_ne!(art[0].id.0, a);
}

#[test]
fn patterns_keep_what_isnt_given() {
    let (mut s, [_, b, _]) = tiles();
    s.execute("pattern.options", &json!({"name": "Tiles", "tileType": "brickByRow", "hSpacing": 4})).unwrap();
    let before = document(&mut s);
    let art = node(&mut s, b);
    patch(&mut s, &json!({"patterns": [{"name": "Tiles", "art": [art]}]})).unwrap();
    let def = s.active().unwrap().doc.pattern("Tiles").unwrap().clone();
    assert_eq!(def.art[0].geometric_bounds().unwrap().x0, 50.0, "the art is b's");
    assert_eq!((def.tile_type.id(), def.h_spacing), ("brickByRow", 4.0));
    patch(&mut s, &json!({"patterns": [{"name": "Tiles", "tile": [0, 0, 60, 30]}]})).unwrap();
    assert_eq!(tile(&s, "Tiles"), [0.0, 0.0, 60.0, 30.0]);
    assert_eq!(s.active().unwrap().doc.pattern("Tiles").unwrap().art, def.art, "the art stays");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&mut s), before);
}

#[test]
fn patterns_take_their_options() {
    let (mut s, _) = tiles();
    let tiling = json!({"type": "brickByColumn", "offset": 0.25});
    let entry = json!({"name": "Tiles", "tileType": tiling, "overlap": {"rightInFront": true}, "hSpacing": 4, "vSpacing": 2, "sizeTileToArt": true});
    patch(&mut s, &json!({"patterns": [entry]})).unwrap();
    let def = s.active().unwrap().doc.pattern("Tiles").unwrap().clone();
    assert_eq!(def.tile_type, TileType::BrickByColumn { offset: 0.25 });
    assert!(def.overlap.right_in_front && !def.overlap.bottom_in_front);
    assert_eq!(tile(&s, "Tiles"), [8.0, 9.0, 34.0, 32.0], "the art's bounds and the spacing");
    assert!(patch(&mut s, &json!({"patterns": [{"name": "Tiles", "tileType": "brick"}]})).is_err());
    // Too small to add up to its edges:
    assert!(patch(&mut s, &json!({"patterns": [{"name": "Tiles", "tile": [1e16, 0, 1, 10]}]})).is_err());
}

/// An overlap given with one side keeps the other.
#[test]
fn patterns_keep_the_overlap_side_not_given() {
    let (mut s, _) = tiles();
    patch(&mut s, &json!({"patterns": [{"name": "Tiles", "overlap": {"rightInFront": true, "bottomInFront": true}}]})).unwrap();
    patch(&mut s, &json!({"patterns": [{"name": "Tiles", "overlap": {"rightInFront": false}}]})).unwrap();
    let overlap = s.active().unwrap().doc.pattern("Tiles").unwrap().overlap;
    assert!(!overlap.right_in_front && overlap.bottom_in_front);
}

/// A tile given is the caller's own, so Size Tile to Art turns off; art alone refits the tile.
#[test]
fn patterns_sized_to_their_art_follow_it() {
    let (mut s, [_, b, c]) = tiles();
    s.execute("pattern.options", &json!({"name": "Tiles", "sizeTileToArt": true})).unwrap();
    let art = node(&mut s, b);
    patch(&mut s, &json!({"patterns": [{"name": "Tiles", "art": [art]}]})).unwrap();
    assert_eq!(tile(&s, "Tiles"), [50.0, 10.0, 30.0, 30.0], "fitted to the new art");
    let art = node(&mut s, c);
    patch(&mut s, &json!({"patterns": [{"name": "Tiles", "tile": [0, 0, 60, 30], "art": [art]}]})).unwrap();
    assert_eq!(tile(&s, "Tiles"), [0.0, 0.0, 60.0, 30.0]);
    assert!(!s.active().unwrap().doc.pattern("Tiles").unwrap().size_tile_to_art);
}

#[test]
fn failing_definitions_change_nothing() {
    let (mut s, [a, ..]) = tiles();
    s.execute("swatch.new", &json!({"name": "Red", "color": "#ff0000"})).unwrap();
    let art = node(&mut s, a);
    let before = document(&mut s);
    let failures = [
        // A new pattern needs its art.
        json!({"patterns": [{"name": "Dots", "tile": [0, 0, 10, 10]}]}),
        // Its swatch's name is taken.
        json!({"patterns": [{"name": "Red", "art": [art]}]}),
        json!({"patterns": [{"name": "Tiles", "tile": [0, 0, 0, 10]}]}),
        json!({"patterns": [{"tile": [0, 0, 10, 10]}]}),
        json!({"symbols": [{"name": "Box"}]}),
        json!({"symbols": [{"name": " ", "art": art}]}),
    ];
    for params in failures {
        assert!(patch(&mut s, &params).is_err(), "{params}");
        assert_eq!(document(&mut s), before, "{params}");
    }
}

#[test]
fn a_pattern_being_edited_is_refused() {
    let (mut s, [_, b, _]) = tiles();
    s.execute("object.pattern.edit", &json!({"name": "Tiles"})).unwrap();
    let art = node(&mut s, b);
    let error = patch(&mut s, &json!({"patterns": [{"name": "Tiles", "art": [art]}]})).unwrap_err();
    assert!(error.to_string().contains("being edited"), "{error}");
}

/// Unlike Redefine Symbol, the art goes in as it is, in the symbol's space, and the instances
/// keep their transforms.
/// A symbol being edited keeps its art on the editing layer, which would write it back over the
/// patch: the patch is refused, as for a pattern.
#[test]
fn a_symbol_being_edited_is_refused() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.execute("symbol.new", &json!({"name": "Box", "ids": [a]})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Box"})).unwrap();
    let art = node(&mut s, b);
    let error = patch(&mut s, &json!({"symbols": [{"name": "Box", "art": art}]})).unwrap_err();
    assert!(error.to_string().contains("being edited"), "{error}");
}

#[test]
fn symbols_take_art_as_it_is() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.execute("symbol.new", &json!({"name": "Box", "ids": [a]})).unwrap();
    let instance = |s: &Session| {
        let mut found = None;
        s.active().unwrap().doc.walk(|n| {
            if let vectorcraft_doc::NodeKind::SymbolInstance { xf, .. } = &n.kind {
                found = Some(*xf);
            }
        });
        found.unwrap()
    };
    let xf = instance(&s);
    let art = node(&mut s, b);
    patch(&mut s, &json!({"symbols": [{"name": "Box", "art": art}, {"name": "Fresh", "art": art}]})).unwrap();
    let doc = &s.active().unwrap().doc;
    for name in ["Box", "Fresh"] {
        let bounds = doc.symbol(name).unwrap().art.geometric_bounds().unwrap();
        assert_eq!([bounds.x0, bounds.y0, bounds.width(), bounds.height()], [50.0, 10.0, 30.0, 30.0], "{name}");
    }
    assert_eq!(instance(&s), xf);
    let list = s.execute("symbol.list", &json!({})).unwrap();
    assert_eq!(list["symbols"][1]["size"], json!([20.0, 20.0]), "a new symbol's natural size is unset, so its art places at 100%");
}

/// Ruler guides are a layer's, so the art of a symbol and of a pattern is stored without those a patch
/// sends: on a sublayer, in opacity-mask art and as the art itself. Editing that symbol and leaving
/// then brings no guide into the document and adds no undo step.
#[test]
fn symbols_and_patterns_are_stored_without_ruler_guides() {
    use vectorcraft_doc::{LayerColor, Node, NodeKind, OpacityMask};
    let (mut s, _, [a, ..]) = three_rectangles();
    let guide = |id| Node::new(NodeId(id), NodeKind::RulerGuide { vertical: true, pos: 20.0, angle: 0.0, artboard: None });
    let mut masked = s.active().unwrap().doc.node(NodeId(a)).unwrap().clone();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(guide(903), true)));
    let mut sub = Node::layer(NodeId(902), "Sub", LayerColor::Preset(0));
    sub.children_mut().unwrap().extend([masked, guide(904)].map(Into::into));
    let layered = serde_json::to_value(Node::group(NodeId(901), vec![sub.into()])).unwrap();
    let guide = serde_json::to_value(guide(905)).unwrap();
    let guides = |art: &Value| art.to_string().matches(r#""type":"rulerguide""#).count();
    assert_eq!((guides(&layered), guides(&guide)), (2, 1));
    let definitions = json!({
        "symbols": [{"name": "Layered", "art": layered}, {"name": "Lone", "art": guide}],
        "patterns": [{"name": "Tiles", "tile": [0, 0, 60, 30], "art": [layered, guide]}],
    });
    patch(&mut s, &definitions).unwrap();
    let doc = &s.active().unwrap().doc;
    let pattern = &doc.pattern("Tiles").unwrap().art;
    let symbols = ["Layered", "Lone"].map(|name| doc.symbol(name).unwrap().art.clone());
    assert_eq!(pattern.len(), 1, "a guide among a pattern's objects is left out");
    for stored in symbols.iter().chain(pattern) {
        assert_eq!(guides(&serde_json::to_value(stored.as_ref()).unwrap()), 0, "{stored:?}");
    }
    assert!(symbols[0].geometric_bounds().is_some(), "the art itself stays");

    let steps = s.active().unwrap().history.undo.len();
    s.execute("symbol.edit", &json!({"name": "Layered"})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let st = s.active().unwrap();
    assert_eq!((st.doc.ruler_guides().len(), st.history.undo.len()), (0, steps));
}

/// A patch in the undo group that entered symbol editing reorders a layer's ruler guides. Leaving
/// after the group keeps the new order as a step of its own; leaving in the group joins its step,
/// and one Undo takes back all of it.
#[test]
fn leaving_symbol_editing_keeps_the_guide_order_of_the_group_that_entered_it() {
    for in_group in [false, true] {
        let (mut s, layer, [a, ..]) = three_rectangles();
        s.execute("guide.add", &json!({"vertical": true, "pos": 20})).unwrap();
        s.execute("guide.add", &json!({"vertical": true, "pos": 60})).unwrap();
        s.execute("select.set", &json!({"ids": [a]})).unwrap();
        s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
        let before = children(&s, layer);
        let mut order = before.clone();
        let last = order.len() - 1;
        order.swap(last - 1, last);
        let steps = s.active().unwrap().history.undo.len();

        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        s.execute("symbol.edit", &json!({"name": "Box"})).unwrap();
        patch(&mut s, &json!({"order": [{"parent": layer, "children": order}]})).unwrap();
        assert_eq!(children(&s, layer), order, "the patch swaps the guides");
        if in_group {
            s.execute("symbol.exitEditing", &json!({})).unwrap();
        }
        s.execute("edit.undoGroup.end", &json!({})).unwrap();
        if !in_group {
            s.execute("symbol.exitEditing", &json!({})).unwrap();
        }
        assert!(s.active().unwrap().doc.symbol_edit.is_none());
        assert_eq!(children(&s, layer), order, "the guides keep their new order; left in the group: {in_group}");
        let added = s.active().unwrap().history.undo.len() - steps;
        assert_eq!(added, if in_group { 1 } else { 2 }, "left in the group: {in_group}");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.symbol_edit.is_some(), !in_group, "Undo goes back into the mode only after the group");
        assert_eq!(children(&s, layer), if in_group { before } else { order }, "left in the group: {in_group}");
    }
}

/// A patch beneath a drag of the edited symbol's art stays in the document without a step of its own when
/// the drag is canceled, and so does one in an undo group that is canceled after the drag, also when the
/// group had left symbol editing. Leaving keeps it.
#[test]
fn leaving_symbol_editing_keeps_a_patch_beneath_a_canceled_drag() {
    for group in ["no undo group", "a canceled undo group", "a canceled undo group that left"] {
        let (mut s, _, [a, b, _]) = three_rectangles();
        s.execute("symbol.new", &json!({"name": "Box", "ids": [a]})).unwrap();
        s.execute("symbol.edit", &json!({"name": "Box"})).unwrap();
        let grouped = group != "no undo group";
        if grouped {
            s.begin_undo_group();
        }
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        patch(&mut s, &json!({"remove": [b]})).unwrap();
        s.cancel_interaction().unwrap();
        if group == "a canceled undo group that left" {
            s.execute("symbol.exitEditing", &json!({})).unwrap();
        }
        if grouped {
            s.end_undo_group(true);
        }
        let removed = |s: &Session| s.active().unwrap().doc.node(NodeId(b)).is_none();
        assert!(s.active().unwrap().doc.symbol_edit.is_some(), "{group}: the symbol is still edited");
        assert!(removed(&s), "{group}: the patch outlives the drag");

        s.execute("symbol.exitEditing", &json!({})).unwrap();
        assert!(s.active().unwrap().doc.symbol_edit.is_none(), "{group}");
        assert!(removed(&s), "{group}: leaving keeps the patch");
    }
}

/// A patch in the undo group that entered symbol editing gives an image outside the symbol its missing
/// pixels, which changes no object. Leaving keeps the pixels.
#[test]
fn leaving_symbol_editing_keeps_the_pixels_from_a_patch_of_the_group_that_entered_it() {
    let (mut s, _, [a, ..]) = three_rectangles();
    s.execute("symbol.new", &json!({"name": "Box", "ids": [a]})).unwrap();
    let red = vectorcraft_format::base64_encode(&png([255, 0, 0, 255]));
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": red})).unwrap();
    let st = s.active_mut().unwrap();
    let pixels = std::mem::take(&mut std::sync::Arc::make_mut(&mut st.doc).images);
    assert_eq!(pixels.len(), 1, "the placed image");
    let steps = st.history.undo.len();

    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Box"})).unwrap();
    patch(&mut s, &json!({"images": [{"mime": "image/png", "dataBase64": red}]})).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let st = s.active().unwrap();
    assert!(st.doc.symbol_edit.is_none());
    assert!(st.doc.images == pixels, "the image has its pixels");
    assert_eq!(st.history.undo.len(), steps + 2);
}

/// `keep` names the patterns and symbols that changed since the caller's copy, and the patch
/// leaves them out.
#[test]
fn keep_leaves_out_definitions_changed_since_the_callers_copy() {
    let (mut s, [a, b, _]) = tiles();
    s.execute("symbol.new", &json!({"name": "Box", "ids": [a]})).unwrap();
    let copy = s.active().unwrap().doc.clone();
    s.execute("pattern.options", &json!({"name": "Tiles", "width": 80})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    assert_eq!((&keep["patterns"], &keep["symbols"]), (&json!(["Tiles"]), &json!([])));
    let art = node(&mut s, b);
    let result =
        patch(&mut s, &json!({"patterns": [{"name": "Tiles", "tile": [0, 0, 10, 10]}], "symbols": [{"name": "Box", "art": art}], "keep": keep}))
            .unwrap();
    assert_eq!(result["skippedPatterns"], json!(["Tiles"]));
    assert!(result.get("skippedSymbols").is_none());
    assert_eq!(tile(&s, "Tiles")[2], 80.0, "the newer change stays");
    assert_eq!(s.active().unwrap().doc.symbol("Box").unwrap().art.geometric_bounds().unwrap().x0, 50.0, "the rest applies");
}

/// A PNG of one pixel of `rgba`.
fn png(rgba: [u8; 4]) -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

#[test]
fn images_go_in_under_their_content_keys() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let placed =
        s.execute("file.place", &json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png([255, 0, 0, 255]))})).unwrap();
    let id = placed["ids"][0].as_u64().unwrap();
    let before = document(&mut s);
    let blue = png([0, 0, 255, 255]);
    let key = vectorcraft_doc::ImageBlob::png(blue.clone()).content_key();
    let mut image = node(&mut s, id);
    image["kind"]["key"] = json!(key);
    let images = json!([{"mime": "image/png", "dataBase64": vectorcraft_format::base64_encode(&blue)}]);
    patch(&mut s, &json!({"replace": [image], "images": images})).unwrap();
    assert_eq!(node(&mut s, id)["kind"]["key"], json!(key));
    assert_eq!(*s.active().unwrap().doc.images[&key].bytes, blue);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&mut s), before, "one undo step");
    assert!(!s.active().unwrap().doc.images.contains_key(&key));
    // An image the document has changes nothing: no step, and what was undone can be redone.
    let red = json!([{"mime": "image/png", "dataBase64": vectorcraft_format::base64_encode(&png([255, 0, 0, 255]))}]);
    assert!(patch(&mut s, &json!({"images": red})).unwrap().get("step").is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(node(&mut s, id)["kind"]["key"], json!(key));
    for images in [json!([{"dataBase64": "AAAA"}]), json!([{"mime": "text/plain", "dataBase64": "AAAA"}]), json!([{"mime": "image/png"}])] {
        assert!(patch(&mut s, &json!({"images": images})).is_err(), "{images}");
    }
}

/// An order that takes an object out of a list `keep` names is left out: the list keeps it.
#[test]
fn keep_leaves_out_an_order_that_takes_an_object_out_of_a_kept_list() {
    let (mut s, [a, b, _], group) = grouped();
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let copy = s.active().unwrap().doc.clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let (before_group, mut layer_children) = (children(&s, group), children(&s, layer));
    // b moves from the group, whose order changed, to the layer, whose order didn't:
    layer_children.push(b);
    let result = patch(&mut s, &json!({"order": [{"parent": layer, "children": layer_children}], "keep": keep})).unwrap();
    assert_eq!(result["skipped"], json!([layer]));
    assert_eq!(children(&s, group), before_group, "b stays in the group");
}

/// An order left out keeps a new object where it went in, also in a container the same patch
/// makes, so that container's order is left out too.
#[test]
fn keep_leaves_out_the_order_of_a_new_container_a_new_object_stays_in() {
    let (mut s, [_, _, c], group) = grouped();
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let copy = s.active().unwrap().doc.clone();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let mut empty = node(&mut s, group);
    empty["kind"] = json!({"type": "group", "children": []});
    let mut layer_children: Vec<Value> = children(&s, layer).into_iter().map(Value::from).collect();
    layer_children.extend([json!({"new": 0}), json!({"new": 1})]);
    let params = json!({
        "insert": [{"parent": layer, "node": empty}, {"parent": {"new": 0}, "node": node(&mut s, c)}],
        "order": [{"parent": layer, "children": layer_children}, {"parent": {"new": 0}, "children": []}],
        "keep": keep,
    });
    let result = patch(&mut s, &params).unwrap();
    let (container, inside) = (result["ids"][0].as_u64().unwrap(), result["ids"][1].as_u64().unwrap());
    assert_eq!(children(&s, container), [inside], "the new object stays in the new container");
}

/// A thread through a frame that changed since the caller's copy is left out, and reported.
#[test]
fn keep_leaves_out_a_thread_through_a_changed_frame() {
    let (mut s, _, [a, b, _]) = three_frames();
    let result = patch(&mut s, &json!({"threads": [[a, b]], "keep": {"objects": [b], "lists": []}})).unwrap();
    assert!(threads(&s).is_empty(), "b isn't linked");
    assert_eq!(result["skipped"], json!([a, b]));
}

/// During a drag, an insert into a container only the drag's preview has is left out, as is an
/// order for it; the rest of the patch applies, and the other inserts keep their `{new: k}`.
#[test]
fn a_patch_beneath_a_drag_leaves_out_what_goes_into_the_drags_new_container() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.begin_interaction("Group").unwrap();
    s.preview("object.group", &json!({})).unwrap();
    let group = *children(&s, layer).iter().find(|id| ![a, b, c].contains(id)).unwrap();
    let params = json!({
        "insert": [{"parent": group, "node": node(&mut s, c)}, {"parent": layer, "node": node(&mut s, c)}],
        "order": [{"parent": group, "children": [b, a]}],
        "replace": [renamed(&s.active().unwrap().doc.clone(), c)],
    });
    let result = patch(&mut s, &params).unwrap();
    assert_eq!(result["skippedInserts"], json!([0]));
    assert!(result["ids"][0].is_null() && result["ids"][1].is_u64(), "{result}");
    assert_eq!(node(&mut s, c)["name"], "script", "the rest applies");
}

/// A frame that leaves a thread starts its own story: its first paragraph continues no other.
#[test]
fn a_frame_taken_out_of_a_thread_continues_no_paragraph() {
    let (mut s, _, [a, b, _]) = three_frames();
    let continues = |s: &Session, id: u64| match &s.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.first_para_continues,
        _ => panic!("{id} isn't text"),
    };
    patch(&mut s, &json!({"threads": [[a, b]]})).unwrap();
    assert!(continues(&s, b), "b goes on with a's paragraph");
    patch(&mut s, &json!({"threads": [[a]]})).unwrap();
    assert!(!continues(&s, b));
}

/// A pattern a patch adds beneath a drag stays when the drag is undone, and goes with the step
/// before it, which tells the swatches' subscribers.
#[test]
fn undoing_the_step_before_a_drag_tells_swatch_subscribers_of_a_pattern_added_beneath_it() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.subscribe_swatch_changes();
    let art = node(&mut s, a);
    s.execute("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [b], "dx": 5, "dy": 0})).unwrap();
    patch(&mut s, &json!({"patterns": [{"name": "Dots", "art": [art]}]})).unwrap();
    s.commit_interaction().unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.active().unwrap().doc.pattern("Dots").is_some(), "the drag's undo keeps it");
    s.take_swatch_notifications();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.active().unwrap().doc.pattern("Dots").is_none());
    assert!(!s.take_swatch_notifications().0.is_empty());
}

/// A patch beneath a drag is journaled with what the drag changed in its `keep`, so a replay,
/// which runs it before the drag, leaves out what the live run left out.
#[test]
fn a_patch_beneath_a_drag_journals_what_the_drag_changed() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"ids": [a], "dx": 5, "dy": 0})).unwrap();
    let start = s.journal.len();
    let result = patch(&mut s, &json!({"remove": [a, b]})).unwrap();
    assert_eq!(result["skipped"], json!([a]));
    let journaled = s.journal.since(start).iter().find(|(id, _)| id == "document.patch").unwrap();
    assert!(journaled.1["keep"]["objects"].as_array().unwrap().contains(&json!(a)), "{}", journaled.1);
}

/// An insert at an index into a list that changed since the caller's copy goes on top: the
/// index counts children that are no longer where they were.
#[test]
fn keep_puts_an_insert_into_a_changed_list_on_top() {
    let (mut s, layer, [a, ..]) = three_rectangles();
    let copy = s.active().unwrap().doc.clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let keep = vectorcraft_engine::cmd::patch::changes_between(&copy, &s.active().unwrap().doc);
    let copy_of_a = node(&mut s, a);
    let result = patch(&mut s, &json!({"insert": [{"parent": layer, "index": 0, "node": copy_of_a}], "keep": keep})).unwrap();
    assert_eq!(children(&s, layer).last().copied(), result["ids"][0].as_u64());
}

/// The id of the member that clips `group`.
fn clipping_path(s: &Session, group: u64) -> Option<u64> {
    s.active().unwrap().doc.node(NodeId(group)).unwrap().clipping_path().map(|n| n.id.0)
}

/// A clip group of the first rectangle and a clipping path that JSON holds no mark for: a compound
/// path or type. Gives the layer, the group, the art and the clipping path.
fn clipped_by(kind: &str) -> (Session, u64, [u64; 3]) {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let mask = if kind == "compound path" {
        s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
        id(&s.execute("object.compoundPath.make", &json!({})).unwrap())
    } else {
        id(&s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Clip"})).unwrap())
    };
    s.execute("select.set", &json!({"ids": [a, mask]})).unwrap();
    let group = id(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    (s, layer, [group, a, mask])
}

/// The full JSON of a clip lists its clipping path first, so a reader finds a compound path or type
/// that clips, and it comes back from a patch as the clipping path on top of the art.
#[test]
fn a_clip_keeps_its_clipping_path_through_its_json() {
    for kind in ["compound path", "type"] {
        let (mut s, layer, [group, art, mask]) = clipped_by(kind);
        assert_eq!(children(&s, group), [art, mask], "{kind}");
        let json = node(&mut s, group);
        let read: vectorcraft_doc::Node = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(read.children().unwrap().iter().map(|n| n.id.0).collect::<Vec<_>>(), [mask, art], "{kind}");
        assert_eq!(read.clipping_path().map(|n| n.id.0), Some(mask), "{kind}");

        let mut renamed = json.clone();
        renamed["name"] = json!("Window");
        patch(&mut s, &json!({"replace": [renamed]})).unwrap();
        assert_eq!((children(&s, group), clipping_path(&s, group)), (vec![art, mask], Some(mask)), "{kind}");

        let mut renamed = node(&mut s, mask);
        renamed["name"] = json!("Mask");
        patch(&mut s, &json!({"replace": [renamed]})).unwrap();
        assert_eq!((children(&s, group), clipping_path(&s, group)), (vec![art, mask], Some(mask)), "{kind}: the mask alone");

        let copy = patch(&mut s, &json!({"insert": [{"parent": layer, "node": json}]})).unwrap()["ids"][0].as_u64().unwrap();
        let copied = children(&s, copy);
        assert_eq!((copied.len(), clipping_path(&s, copy)), (2, copied.last().copied()), "{kind}: on top in a new clip");
    }
}

/// A clip sent back as it was read changes nothing, wherever its clipping path is among its members.
#[test]
fn an_unchanged_clip_records_nothing() {
    for kind in ["compound path", "type"] {
        for below in [false, true] {
            let (mut s, _, [group, art, mask]) = clipped_by(kind);
            if below {
                s.execute("select.set", &json!({"ids": [mask]})).unwrap();
                s.execute("object.arrange.sendToBack", &json!({})).unwrap();
            }
            let members = if below { [mask, art] } else { [art, mask] };
            assert_eq!(children(&s, group), members, "{kind}");
            let same = json!({"replace": [node(&mut s, group), node(&mut s, mask)]});
            assert!(patch(&mut s, &same).unwrap().get("step").is_none(), "{kind}, below the art: {below}");
            assert_eq!(children(&s, group), members, "{kind}");
        }
    }
}

/// A clip sent with another of its objects first clips by that one, and the old clipping path stays
/// as art.
#[test]
fn a_clip_sent_with_another_object_first_clips_by_it() {
    for kind in ["compound path", "type", "path"] {
        let (mut s, group, [a, mask, first]) = if kind == "path" {
            let (mut s, _, [a, b, c]) = three_rectangles();
            let group = id(&s.execute("object.clippingMask.make", &json!({"ids": [a, b, c]})).unwrap());
            (s, group, [a, c, b])
        } else {
            let (s, _, [group, a, mask]) = clipped_by(kind);
            (s, group, [a, mask, a])
        };
        // Type's clip is sent in its layer.
        let layer = s.active().unwrap().doc.parent_of(NodeId(group)).unwrap().0;
        let mut json = node(&mut s, if kind == "type" { layer } else { group });
        let clip = if kind == "type" {
            json["kind"]["children"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == json!(group)).unwrap()
        } else {
            &mut json
        };
        let list = clip["kind"]["children"].as_array_mut().unwrap();
        assert_eq!(list[0]["id"], json!(mask), "{kind}");
        if kind == "path" {
            list[0]["kind"]["clipping"] = json!(false);
        }
        let at = list.iter().position(|n| n["id"] == json!(first)).unwrap();
        let chosen = list.remove(at);
        list.insert(0, chosen);
        patch(&mut s, &json!({"replace": [json]})).unwrap();
        assert_eq!(clipping_path(&s, group), Some(first), "{kind}");
        let expected = if kind == "path" { vec![mask, a, first] } else { vec![mask, first] };
        assert_eq!(children(&s, group), expected, "{kind}: on top");
        assert!(!s.active().unwrap().doc.node(NodeId(mask)).unwrap().is_clipping_path(), "{kind}");
    }
    // Without the old clipping path too.
    let (mut s, _, [group, a, mask]) = clipped_by("compound path");
    let mut json = node(&mut s, group);
    json["kind"]["children"].as_array_mut().unwrap().remove(0);
    patch(&mut s, &json!({"replace": [json]})).unwrap();
    assert_eq!((children(&s, group), clipping_path(&s, group)), (vec![a], Some(a)));
    assert!(s.active().unwrap().doc.node(NodeId(mask)).is_none());
}

/// A clip sent with the clipping path of a clip inside it as its own, and that clip with another:
/// each clips by the one it was sent with.
#[test]
fn a_clip_takes_the_clipping_path_of_a_clip_inside_it() {
    let (mut s, _, [a, b, c]) = three_rectangles();
    let outer_mask = id(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 20})).unwrap());
    let inner = id(&s.execute("object.clippingMask.make", &json!({"ids": [a, b, c]})).unwrap());
    let outer = id(&s.execute("object.clippingMask.make", &json!({"ids": [inner, outer_mask]})).unwrap());
    assert_eq!((clipping_path(&s, inner), clipping_path(&s, outer)), (Some(c), Some(outer_mask)));

    // The full JSON lists each clipping path first.
    let mut json = node(&mut s, outer);
    let list = json["kind"]["children"].as_array_mut().unwrap();
    assert_eq!((&list[0]["id"], &list[1]["id"]), (&json!(outer_mask), &json!(inner)));
    let members = list[1]["kind"]["children"].as_array_mut().unwrap();
    assert_eq!(members.iter().map(|n| n["id"].as_u64().unwrap()).collect::<Vec<_>>(), [c, a, b]);
    let taken = members.remove(0);
    members.swap(0, 1);
    list[0] = taken;
    patch(&mut s, &json!({"replace": [json]})).unwrap();
    assert_eq!((children(&s, outer), clipping_path(&s, outer)), (vec![inner, c], Some(c)));
    assert_eq!((children(&s, inner), clipping_path(&s, inner)), (vec![a, b], Some(b)));
}

/// A clip group sent back as a plain group no longer has a clipping path: the path that was one, still
/// marked in the JSON, is a plain path.
#[test]
fn a_clip_sent_back_as_a_plain_group_leaves_no_clipping_path() {
    let (mut s, _, [a, b, _]) = three_rectangles();
    let group = id(&s.execute("object.clippingMask.make", &json!({"ids": [a, b]})).unwrap());
    let mut plain = node(&mut s, group);
    assert_eq!(plain["kind"]["clip"], json!(true));
    plain["kind"]["clip"] = json!(false);
    patch(&mut s, &json!({"replace": [plain]})).unwrap();
    let doc = &s.active().unwrap().doc;
    assert!(!doc.node(NodeId(group)).unwrap().clips());
    assert!(!doc.node(NodeId(b)).unwrap().is_clipping_path());
}

/// An override in a dynamic instance of a symbol that holds a clip names the same object in
/// `document.node` as in `document.json`, whose clips list their clipping paths first, and goes on
/// naming it when the instance comes back from a patch.
#[test]
fn an_override_of_an_object_in_a_clip_comes_back_from_its_json() {
    let (mut s, layer, [a, b, c]) = three_rectangles();
    let group = id(&s.execute("object.clippingMask.make", &json!({"ids": [a, b, c]})).unwrap());
    let instance = id(&s.execute("symbol.new", &json!({"name": "Box", "ids": [group], "type": "dynamic"})).unwrap());
    let path = |s: &Session, id: u64| s.active().unwrap().doc.node(NodeId(id)).unwrap().extras().symbol_overrides[0].path.clone();
    // The second object of the clip, over the first and under the clipping path.
    let clip_is_root = s.active().unwrap().doc.symbol("Box").unwrap().art.clips();
    let (picked, listed) = if clip_is_root { (vec![1], vec![2]) } else { (vec![0, 1], vec![0, 2]) };
    s.execute("symbol.instance.selectPart", &json!({"id": instance, "path": picked})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    assert_eq!(path(&s, instance), picked);

    let json = node(&mut s, instance);
    let read: vectorcraft_doc::Node = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(read.extras().symbol_overrides[0].path, listed);
    let whole: vectorcraft_doc::Document = serde_json::from_value(document(&mut s)).unwrap();
    assert_eq!(whole.node(NodeId(instance)).unwrap().extras().symbol_overrides[0].path, listed);

    assert!(patch(&mut s, &json!({"replace": [json]})).unwrap().get("step").is_none(), "nothing changed");
    let mut renamed = json.clone();
    renamed["name"] = json!("Box 1");
    patch(&mut s, &json!({"replace": [renamed]})).unwrap();
    assert_eq!(path(&s, instance), picked);
    let copy = patch(&mut s, &json!({"insert": [{"parent": layer, "node": json}]})).unwrap()["ids"][0].as_u64().unwrap();
    assert_eq!(path(&s, copy), picked);

    // Sent with new art for the symbol in which the clip is a plain group, the paths count from that
    // art: once for a pattern's instance and once for one the patch leaves alone.
    let mut art = document(&mut s)["symbols"][0]["art"].clone();
    let clip = if clip_is_root { &mut art } else { &mut art["kind"]["children"][0] };
    clip["kind"]["clip"] = json!(false);
    patch(&mut s, &json!({"symbols": [{"name": "Box", "art": art}], "patterns": [{"name": "Tiles", "art": [json]}]})).unwrap();
    assert_eq!(path(&s, instance), listed, "the first object of the old clip's JSON is its clipping path");
    let tile = &s.active().unwrap().doc.patterns.iter().find(|p| p.name == "Tiles").unwrap().art[0];
    assert_eq!(tile.extras().symbol_overrides[0].path, listed);
}

/// A container sent back without its children records nothing when its opacity mask is a dynamic
/// instance whose override names an object in a clip, which the JSON names by its place in a file.
#[test]
fn an_unchanged_container_masked_by_an_instance_records_nothing() {
    let (mut s, _, [a, b, c]) = three_rectangles();
    let clip = id(&s.execute("object.clippingMask.make", &json!({"ids": [b, c]})).unwrap());
    let instance = id(&s.execute("symbol.new", &json!({"name": "Box", "ids": [clip], "type": "dynamic"})).unwrap());
    // The object under the clipping path.
    let clip_is_root = s.active().unwrap().doc.symbol("Box").unwrap().art.clips();
    let at = |member: u32| if clip_is_root { vec![member] } else { vec![0, member] };
    s.execute("symbol.instance.selectPart", &json!({"id": instance, "path": at(0)})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();

    let d = id(&s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 30, "height": 30})).unwrap());
    s.execute("select.set", &json!({"ids": [a, d]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let group = id(&s.execute("transparency.makeOpacityMask", &json!({"ids": [group, instance]})).unwrap());

    let path = |n: &vectorcraft_doc::Node| n.extras().mask.as_ref().unwrap().art.extras().symbol_overrides[0].path.clone();
    let mut same = node(&mut s, group);
    let read: vectorcraft_doc::Node = serde_json::from_value(same.clone()).unwrap();
    assert_eq!((path(s.active().unwrap().doc.node(NodeId(group)).unwrap()), path(&read)), (at(0), at(1)));
    same["kind"].as_object_mut().unwrap().remove("children");
    assert!(patch(&mut s, &json!({"replace": [same]})).unwrap().get("step").is_none(), "nothing changed");
}

/// A locked clip whose clipping path is under its art can be sent back and unlocked, its clipping
/// path staying where it is, and is still refused with other changes.
#[test]
fn a_locked_clip_with_its_clipping_path_under_the_art_unlocks() {
    let (mut s, layer, [group, art, mask]) = clipped_by("compound path");
    s.execute("select.set", &json!({"ids": [mask]})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [group], "locked": true})).unwrap();
    let mut json = node(&mut s, group);
    assert_eq!(children(&s, group), [mask, art]);
    // Sent back as it was read, with another object added.
    let added = node(&mut s, art);
    patch(&mut s, &json!({"replace": [json], "insert": [{"parent": layer, "node": added}]})).unwrap();
    assert_eq!(children(&s, layer).len(), 2, "the clip and the added object");
    assert_eq!(children(&s, group), [mask, art]);
    json["locked"] = json!(false);
    let mut faded = json.clone();
    faded["opacity"] = json!(0.5);
    assert!(patch(&mut s, &json!({"replace": [faded]})).is_err());
    patch(&mut s, &json!({"replace": [json]})).unwrap();
    assert!(!s.active().unwrap().doc.node(NodeId(group)).unwrap().locked);
    assert_eq!(clipping_path(&s, group), Some(mask));
    assert_eq!(children(&s, group), [mask, art]);
}

/// An `order` entry that moves the clipping path of a locked clip among its members is refused, and
/// one that lists them as they are is not. With `editLocked` it moves.
#[test]
fn an_order_does_not_move_the_clipping_path_of_a_locked_clip() {
    let (mut s, _, [group, _, mask]) = clipped_by("compound path");
    s.execute("object.setProps", &json!({"ids": [group], "locked": true})).unwrap();
    let members =
        |s: &Session| -> Vec<u64> { s.active().unwrap().doc.node(NodeId(group)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect() };
    let before = members(&s);
    assert_eq!(before.last(), Some(&mask), "on top");
    let mut moved = before.clone();
    moved.rotate_right(1);
    let order = |children: &[u64]| json!([{"parent": group, "children": children}]);
    let error = patch(&mut s, &json!({"order": order(&moved)})).unwrap_err().to_string();
    assert!(error.contains("is locked"), "{error}");
    assert_eq!(members(&s), before);
    patch(&mut s, &json!({"order": order(&before)})).unwrap();
    assert_eq!(members(&s), before);
    patch(&mut s, &json!({"order": order(&moved), "editLocked": true})).unwrap();
    assert_eq!(members(&s), moved);
    assert_eq!(clipping_path(&s, group), Some(mask));
}

/// Symbol art sent back as it was read moves its clipping path on top. The overrides of a locked
/// instance follow, which is no change to the locked instance; another change to it is refused.
#[test]
fn a_locked_instance_follows_the_clipping_path_in_its_symbols_art() {
    let (mut s, _, [a, b, c]) = three_rectangles();
    let group = id(&s.execute("object.clippingMask.make", &json!({"ids": [a, b, c]})).unwrap());
    // The clipping path between the art: [a, c, b], and [c, a, b] in the JSON.
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.arrange.sendBackward", &json!({})).unwrap();
    assert_eq!((children(&s, group), clipping_path(&s, group)), (vec![a, c, b], Some(c)));
    let instance = id(&s.execute("symbol.new", &json!({"name": "Box", "ids": [group], "type": "dynamic"})).unwrap());
    let path = |s: &Session| s.active().unwrap().doc.node(NodeId(instance)).unwrap().extras().symbol_overrides[0].path.clone();
    let clip_is_root = s.active().unwrap().doc.symbol("Box").unwrap().art.clips();
    let at = |member: u32| if clip_is_root { vec![member] } else { vec![0, member] };
    s.execute("symbol.instance.selectPart", &json!({"id": instance, "path": at(2)})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    assert_eq!(path(&s), at(2));
    s.execute("object.setProps", &json!({"ids": [instance], "locked": true})).unwrap();

    let art = document(&mut s)["symbols"][0]["art"].clone();
    let sent = json!([{"name": "Box", "art": art}]);
    let mut faded = node(&mut s, instance);
    faded["opacity"] = json!(0.5);
    let error = patch(&mut s, &json!({"symbols": sent, "replace": [faded]})).unwrap_err();
    assert!(error.to_string().contains("is locked"), "{error}");
    patch(&mut s, &json!({"symbols": sent})).unwrap();
    assert_eq!(path(&s), at(1), "the same object, now under the clipping path");
}

/// A blend sent with an explicit start keeps starting from the same anchor when the patch also puts
/// the members of that key in another order.
#[test]
fn a_replaced_blends_start_follows_the_member_an_order_moves() {
    let (mut s, _, [art, mask, other]) = three_rectangles();
    let key = id(&s.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap());
    let blend = id(&s.execute("object.blend.make", &json!({"ids": [key, other], "steps": 1})).unwrap());
    // Sends the blend starting from the second of the four anchors of `member`, and `order` for its key.
    // Gives the start it has then.
    let mut start_from = |member: u64, order: [u64; 2]| {
        let mut sent = node(&mut s, blend);
        let members = sent["kind"]["children"][0]["kind"]["children"].as_array().unwrap();
        let place = members.iter().position(|m| m["id"] == json!(member)).unwrap();
        sent["kind"]["spec"]["starts"] = json!([place * 4 + 1, null]);
        patch(&mut s, &json!({"replace": [sent], "order": [{"parent": key, "children": order}]})).unwrap();
        assert_eq!(children(&s, key), order);
        let doc = &s.active().unwrap().doc;
        let vectorcraft_doc::NodeKind::Blend { spec, .. } = &doc.node(NodeId(blend)).unwrap().kind else { panic!("a blend") };
        spec.starts[0]
    };
    assert_eq!(start_from(art, [mask, art]), Some(5), "after the four anchors of the clipping path");
    assert_eq!(start_from(art, [art, mask]), Some(1), "back at the bottom");
    // The start has the number it had, for another member.
    assert_eq!(start_from(mask, [mask, art]), Some(1), "the clipping path's own");
}

/// A distortion of an image or matched points of a blend that can't be used refuse the whole patch.
#[test]
fn settings_that_cannot_be_used_are_refused() {
    let (mut s, layer, [a, b, _]) = three_rectangles();
    let blend = id(&s.execute("object.blend.make", &json!({"ids": [a, b], "steps": 1})).unwrap());
    let mut sent = node(&mut s, blend);
    sent["kind"]["spec"]["matches"] = json!([{"keys": "none"}]);
    let before = document(&mut s);
    let error = patch(&mut s, &json!({"replace": [sent]})).unwrap_err();
    assert!(error.to_string().contains("replace: the matched points of a blend can't be used"), "{error}");
    assert_eq!(document(&mut s), before);

    let data = vectorcraft_format::base64_encode(&png([255, 0, 0, 255]));
    let placed = s.execute("file.place", &json!({"name": "red.png", "dataBase64": data, "link": false})).unwrap();
    let before = document(&mut s);
    let mut sent = node(&mut s, placed["ids"][0].as_u64().unwrap());
    // The sides cross.
    sent["image_quad"] = json!([[0, 0], [10, 0], [0, 10], [10, 10]]);
    let error = patch(&mut s, &json!({"insert": [{"parent": layer, "node": sent}]})).unwrap_err();
    assert!(error.to_string().contains("insert: the distortion of an image can't be used"), "{error}");
    assert_eq!(document(&mut s), before);
}

/// An empty thread list names no frame: a patch of only that changes nothing and records no step.
#[test]
fn an_empty_thread_list_changes_nothing() {
    let (mut s, ..) = three_frames();
    let result = patch(&mut s, &json!({"threads": [[]]})).unwrap();
    assert!(result.get("step").is_none(), "{result}");
}
