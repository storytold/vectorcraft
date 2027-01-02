//! Object → Slice, View → Hide/Lock Slices, Select → Object → Slices and `slice.list`.

use serde_json::{Value, json};
use vectorcraft_doc::SliceKind;

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    // Unstroked art: visual bounds are the geometry.
    s.paint.stroke = vectorcraft_color::Paint::None;
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> u64 {
    run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap()
}

/// `slice.list`'s slices.
fn slices(s: &mut Session) -> Vec<Value> {
    run(s, "slice.list", json!({}))["slices"].as_array().unwrap().clone()
}

/// The laid-out rectangle of slice `id` as [x, y, width, height].
fn rect_of(s: &mut Session, id: u64) -> [f64; 4] {
    let v = slices(s).into_iter().find(|v| v["id"] == json!(id)).unwrap();
    ["x", "y", "width", "height"].map(|k| v[k].as_f64().unwrap())
}

fn user_count(s: &Session) -> usize {
    s.doc().unwrap().doc.slices.len()
}

/// A user slice over `[x, y, w, h]`, made from a temporary rectangle.
fn user_slice(s: &mut Session, r: [f64; 4]) -> u64 {
    let tmp = rect(s, r[0], r[1], r[2], r[3]);
    let id = run(s, "object.slice.fromSelection", json!({"ids": [tmp]}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [tmp]}));
    run(s, "edit.clear", json!({}));
    id
}

#[test]
fn an_object_slice_follows_its_object_and_releases_back_to_it() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 40.0);
    let made = run(&mut s, "object.slice.make", json!({}));
    assert_eq!(made["ids"], json!([a]));
    assert_eq!(rect_of(&mut s, a), [100.0, 100.0, 50.0, 40.0]);
    let list = slices(&mut s);
    assert!(list.iter().any(|v| v["source"] == "auto"), "auto slices fill the artboard");
    let area: f64 = list.iter().map(|v| v["width"].as_f64().unwrap() * v["height"].as_f64().unwrap()).sum();
    assert_eq!(area, 300.0 * 300.0);
    // Moving the object moves its slice; one undo step brings it back.
    run(&mut s, "object.move", json!({"dx": 20, "dy": 10}));
    assert_eq!(rect_of(&mut s, a), [120.0, 110.0, 50.0, 40.0]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(rect_of(&mut s, a), [100.0, 100.0, 50.0, 40.0]);
    // Make again changes nothing; Release leaves the object.
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([]));
    assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([a]));
    assert!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().slice.is_none());
    assert!(slices(&mut s).is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().slice.is_some());
}

fn sliced(s: &Session, id: u64) -> bool {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().slice.is_some()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn slice_selection_is_resolved_per_document() {
    let mut s = session();
    let sliced = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    run(&mut s, "object.slice.make", json!({"ids": [sliced]}));
    run(&mut s, "select.set", json!({"ids": [sliced]}));

    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let unsliced = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [unsliced]}));

    assert_eq!(s.documents()[0].selected_slice_ids(), [NodeId(sliced)]);
    assert!(s.documents()[1].selected_slice_ids().is_empty());
    assert!(s.selected_slice_ids().is_empty());
}

/// Object › Slice › Make on a targeted layer slices the layer, and the Slice commands act on that
/// slice while the layer is the target.
#[test]
fn a_targeted_layer_is_sliced_itself_and_releases_back_to_its_target() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    run(&mut s, "object.slice.make", json!({}));
    let b = rect(&mut s, 150.0, 120.0, 30.0, 40.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "layer.target", json!({"id": layer}));
    // Without a slice of its own, a targeted layer stands for the slices of its art.
    assert_eq!(s.selected_slice_ids(), [NodeId(a)]);
    let steps = undo_steps(&s);
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([layer]));
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(!sliced(&s, b), "the art itself is not sliced");
    assert_eq!(rect_of(&mut s, layer), [100.0, 100.0, 80.0, 60.0]);
    assert_eq!(s.selected_slice_ids(), [NodeId(layer)]);
    run(&mut s, "object.slice.options", json!({"name": "page"}));
    let options = |s: &Session, id: u64| s.doc().unwrap().doc.slice_options(NodeId(id)).unwrap().name.clone();
    assert_eq!((options(&s, layer), options(&s, a)), ("page".to_string(), String::new()));
    // The slice follows the art, and the saved file keeps it.
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    assert_eq!(rect_of(&mut s, layer), [110.0, 100.0, 80.0, 60.0]);
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.slice_options(NodeId(layer)).unwrap().name, "page");
    assert_eq!(back.slice_bounds(NodeId(layer)), doc.slice_bounds(NodeId(layer)));
    // Make again changes nothing, and Release leaves the layer targeted.
    let steps = undo_steps(&s);
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([]));
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([layer]));
    assert_eq!((sliced(&s, layer), sliced(&s, a)), (false, true));
    let sel = &s.doc().unwrap().selection;
    assert_eq!((sel.target, sel.objects.clone()), (Some(NodeId(layer)), vec![NodeId(a), NodeId(b)]));
}

#[test]
fn slice_make_takes_layers_by_id_and_layers_selected_as_objects() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let first = s.doc().unwrap().doc.layers[0].id.0;
    let second = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.none", json!({}));
    // An object in a listed layer is left out, and an id listed twice counts once. An empty layer
    // is sliced and has no slice area.
    assert_eq!(run(&mut s, "object.slice.make", json!({"ids": [a, first, second, first]}))["ids"], json!([first, second]));
    assert!(!sliced(&s, a));
    let ids: Vec<Value> = slices(&mut s).into_iter().map(|v| v["id"].clone()).filter(|v| !v.is_null()).collect();
    assert_eq!(ids, [json!(first)]);
    run(&mut s, "object.slice.deleteAll", json!({}));
    assert_eq!((sliced(&s, first), sliced(&s, second)), (false, false));
    run(&mut s, "select.set", json!({"ids": [first, a]}));
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([first]));
}

/// The slice of a layer that shows no art has no area to copy or divide: the commands say so, keep
/// the slice and record nothing.
#[test]
fn a_layer_slice_without_an_area_is_not_duplicated_or_divided() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    run(&mut s, "object.setProps", json!({"ids": [a], "visible": false}));
    run(&mut s, "layer.target", json!({"id": layer}));
    assert_eq!(s.selected_slice_ids(), [NodeId(layer)]);
    let steps = undo_steps(&s);
    for (id, params) in [("object.slice.duplicate", json!({})), ("object.slice.divide", json!({"rows": 2}))] {
        let e = s.execute(id, &params).unwrap_err().to_string();
        assert!(e.contains("have no bounds"), "{id}: {e}");
    }
    assert_eq!((undo_steps(&s), user_count(&s), sliced(&s, layer)), (steps, 0, true));
}

/// Moving a layer's slice moves the art that moving the targeted layer moves, and each object once.
#[test]
fn moving_a_layer_slice_moves_its_editable_art_once() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let kept = rect(&mut s, 50.0, 50.0, 20.0, 20.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [a]}));
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    run(&mut s, "object.setProps", json!({"ids": [kept], "locked": true}));
    let left = |s: &Session, id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    run(&mut s, "object.slice.move", json!({"slices": [layer, a], "dx": 5, "dy": 0}));
    assert_eq!((left(&s, a), left(&s, kept)), (15.0, 50.0));
    // Nothing in a locked layer moves, and nothing is recorded.
    run(&mut s, "layer.setProps", json!({"ids": [layer], "locked": true}));
    let steps = undo_steps(&s);
    run(&mut s, "object.slice.move", json!({"slices": [layer], "dx": 5, "dy": 0}));
    assert_eq!((left(&s, a), undo_steps(&s)), (15.0, steps));
}

/// With Lock Guides on, a layer that holds a path made into a guide can be targeted and sliced, and
/// moving its slice leaves the guide where it is.
#[test]
fn a_layer_with_a_locked_guide_is_sliced_and_its_guide_stays_put() {
    let mut s = session();
    let guide = rect(&mut s, 10.0, 200.0, 20.0, 20.0);
    run(&mut s, "view.guides.make", json!({}));
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "layer.target", json!({"id": layer}));
    let sel = &s.doc().unwrap().selection;
    assert_eq!((sel.target, sel.objects.clone()), (Some(NodeId(layer)), vec![NodeId(a)]));
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([layer]));
    assert_eq!(rect_of(&mut s, layer), [10.0, 10.0, 20.0, 20.0]);
    run(&mut s, "object.slice.move", json!({"slices": [layer], "dx": 5, "dy": 0}));
    let left = |s: &Session, id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    assert_eq!((left(&s, a), left(&s, guide)), (15.0, 10.0));
}

/// With Lock Guides on, a group moves whole with the layer's slice, the paths made into guides in it
/// too, as `object.move` moves the group.
#[test]
fn moving_a_layer_slice_moves_a_group_with_the_guide_in_it() {
    let mut s = session();
    let guide = rect(&mut s, 10.0, 200.0, 20.0, 20.0);
    run(&mut s, "view.guides.make", json!({}));
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [guide, a]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    let left = |s: &Session, id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    run(&mut s, "object.slice.move", json!({"slices": [layer], "dx": 5, "dy": 0}));
    assert_eq!((left(&s, a), left(&s, guide)), (15.0, 15.0));
    run(&mut s, "select.set", json!({"ids": [group]}));
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    assert_eq!((left(&s, a), left(&s, guide)), (20.0, 20.0));
}

/// Make acts on a targeted layer whose art is all locked, though its target selects no object.
#[test]
fn a_targeted_layer_with_only_locked_art_can_be_sliced() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.setProps", json!({"ids": [a], "locked": true}));
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("object.slice.make", &json!({})).is_err(), "nothing is selected or targeted");
    run(&mut s, "layer.target", json!({"id": layer}));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 0);
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([layer]));
    assert_eq!(rect_of(&mut s, layer), [10.0, 10.0, 20.0, 20.0]);
}

/// Releasing the slice of a layer while a group in it is isolated selects no art outside the group.
#[test]
fn releasing_a_layer_slice_keeps_the_selection_inside_the_isolated_group() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    let (a, b) = (rect(&mut s, 10.0, 10.0, 20.0, 20.0), rect(&mut s, 50.0, 10.0, 20.0, 20.0));
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "object.isolate", json!({"id": group}));
    assert_eq!(s.doc().unwrap().isolation, Some(NodeId(group)));
    run(&mut s, "object.slice.select", json!({"slices": [layer]}));
    assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([layer]));
    assert!(!sliced(&s, layer));
    let sel = &s.doc().unwrap().selection;
    assert_eq!((sel.target, sel.objects.len()), (None, 0));
}

/// With a group isolated, Release takes the slices off the group itself and off an object outside it
/// too, and selects only what lies in the group: an object there and the rectangle made from a user slice.
#[test]
fn releasing_object_slices_selects_only_what_lies_in_the_isolated_group() {
    let mut s = session();
    let outside = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    let user = user_slice(&mut s, [200.0, 200.0, 20.0, 20.0]);
    let (a, b) = (rect(&mut s, 10.0, 10.0, 20.0, 20.0), rect(&mut s, 50.0, 10.0, 20.0, 20.0));
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    for id in [outside, group, a] {
        assert_eq!(run(&mut s, "object.slice.make", json!({"ids": [id]}))["ids"], json!([id]));
    }
    run(&mut s, "object.isolate", json!({"id": group}));
    assert_eq!(s.doc().unwrap().isolation, Some(NodeId(group)));

    run(&mut s, "object.slice.select", json!({"slices": [group]}));
    assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([group]));
    assert_eq!((sliced(&s, group), s.doc().unwrap().selection.objects.clone()), (false, vec![]));

    run(&mut s, "object.slice.select", json!({"slices": [outside, a, user]}));
    let released = run(&mut s, "object.slice.release", json!({}))["ids"].clone();
    let made = released[2].as_u64().unwrap();
    assert_eq!(released, json!([outside, a, made]));
    assert_eq!((sliced(&s, outside), sliced(&s, a)), (false, false));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.parent_of(NodeId(made)), Some(NodeId(group)));
    assert_eq!((st.isolation, st.selection.objects.clone()), (Some(NodeId(group)), vec![NodeId(a), NodeId(made)]));
}

/// Release leaves hidden and locked objects unselected, so the next command does not act on them.
#[test]
fn releasing_the_slices_of_hidden_and_locked_objects_leaves_them_unselected() {
    let mut s = session();
    let ids = [0.0, 30.0, 60.0].map(|x| rect(&mut s, x, 10.0, 20.0, 20.0));
    let [hidden, locked, shown] = ids;
    run(&mut s, "object.slice.make", json!({"ids": ids}));
    run(&mut s, "object.setProps", json!({"ids": [hidden], "visible": false}));
    run(&mut s, "object.setProps", json!({"ids": [locked], "locked": true}));
    run(&mut s, "object.slice.select", json!({"slices": ids}));
    assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!(ids));
    assert_eq!(ids.map(|id| sliced(&s, id)), [false; 3]);
    assert_eq!(s.doc().unwrap().selection.objects, vec![NodeId(shown)]);
}

/// Combine Slices leaves the slice of a hidden layer alone, and needs two slices with an area.
#[test]
fn combining_keeps_a_hidden_layers_slice() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    let one = user_slice(&mut s, [100.0, 100.0, 20.0, 20.0]);
    let two = user_slice(&mut s, [150.0, 100.0, 20.0, 20.0]);
    run(&mut s, "layer.setProps", json!({"ids": [layer], "visible": false}));
    run(&mut s, "object.slice.select", json!({"slices": [layer, one]}));
    let steps = undo_steps(&s);
    let e = s.execute("object.slice.combine", &json!({})).unwrap_err().to_string();
    assert!(e.contains("two or more slices"), "{e}");
    assert_eq!(undo_steps(&s), steps);
    run(&mut s, "object.slice.select", json!({"slices": [layer, one, two]}));
    let made = run(&mut s, "object.slice.combine", json!({}))["id"].as_u64().unwrap();
    assert_eq!((user_count(&s), sliced(&s, layer)), (1, true));
    assert_eq!(rect_of(&mut s, made), [100.0, 100.0, 70.0, 20.0]);
}

#[test]
fn moving_an_object_slice_off_the_canvas_is_refused() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [a]}));
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    run(&mut s, "select.none", json!({}));
    let steps = undo_steps(&s);
    for id in [a, layer] {
        let e = s.execute("object.slice.move", &json!({"slices": [id], "dx": 1e9, "dy": 0})).unwrap_err().to_string();
        assert!(e.contains("would leave the canvas"), "{e}");
    }
    assert_eq!((rect_of(&mut s, a), undo_steps(&s)), ([10.0, 10.0, 20.0, 20.0], steps));
}

/// A clipping group measures as its clipping path. A slice move that would put the art it clips off
/// the canvas is refused too, for a slice of the group and for one of its layer.
#[test]
fn moving_the_clipped_art_of_a_slice_off_the_canvas_is_refused() {
    let mut s = session();
    let far = rect(&mut s, vectorcraft_doc::MAX_COORD - 40.0, 10.0, 20.0, 20.0);
    let near = rect(&mut s, vectorcraft_doc::MAX_COORD - 60.0, 10.0, 20.0, 20.0);
    let mask = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [far, near, mask]}));
    let group = run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "object.slice.make", json!({"ids": [group]}));
    run(&mut s, "object.slice.make", json!({"ids": [layer]}));
    run(&mut s, "select.none", json!({}));
    let lefts = |s: &Session| [far, near, mask].map(|id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0);
    let (before, steps) = (lefts(&s), undo_steps(&s));
    for id in [group, layer] {
        let e = s.execute("object.slice.move", &json!({"slices": [id], "dx": 30, "dy": 0})).unwrap_err().to_string();
        assert!(e.contains("would leave the canvas"), "{e}");
        assert_eq!((lefts(&s), undo_steps(&s)), (before, steps));
    }
    // A move that keeps the clipped art on the canvas is taken.
    for id in [group, layer] {
        run(&mut s, "object.slice.move", json!({"slices": [id], "dx": 5, "dy": 0}));
    }
    assert_eq!(lefts(&s), before.map(|x| x + 10.0));
    // Clipped art that is off the canvas already does not keep the slice from moving.
    s.edit("Move", |d, _| {
        d.node_mut(NodeId(far)).unwrap().transform(craft_geom::Affine::translate((60.0, 0.0)), vectorcraft_doc::Scaling::default());
        Ok(())
    })
    .unwrap();
    for id in [group, layer] {
        run(&mut s, "object.slice.move", json!({"slices": [id], "dx": -5, "dy": 0}));
    }
    let now = [before[0] + 60.0, before[1], before[2]];
    assert_eq!(lefts(&s), now);
    // The other clipped object is still kept on the canvas.
    for id in [group, layer] {
        let e = s.execute("object.slice.move", &json!({"slices": [id], "dx": 50, "dy": 0})).unwrap_err().to_string();
        assert!(e.contains("would leave the canvas"), "{e}");
        assert_eq!(lefts(&s), now);
    }
}

#[test]
fn releasing_a_user_slice_leaves_an_unpainted_rectangle() {
    let mut s = session();
    let id = user_slice(&mut s, [10.0, 20.0, 30.0, 40.0]);
    run(&mut s, "select.object.slices", json!({}));
    let r = run(&mut s, "object.slice.release", json!({}));
    assert_eq!(s.doc().unwrap().doc.slice(NodeId(id)), None);
    let rid = r["ids"][0].as_u64().unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.slices.is_empty());
    let n = d.node(NodeId(rid)).unwrap();
    assert_eq!(n.geometric_bounds().unwrap(), craft_geom::Rect::new(10.0, 20.0, 40.0, 60.0));
    assert!(matches!(n.appearance.fill_paint(), vectorcraft_color::Paint::None));
    assert_eq!(s.doc().unwrap().selection.objects, vec![NodeId(rid)]);
}

/// Guides cutting more pieces than a document takes are refused before the grid is made.
#[test]
fn too_many_guide_pieces_are_refused() {
    let mut s = session();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for i in 1..3000 {
        for vertical in [true, false] {
            doc.add_ruler_guide(&vectorcraft_doc::Guide::new(vertical, f64::from(i) * 0.1));
        }
    }
    assert!(s.execute("object.slice.fromGuides", &json!({})).unwrap_err().to_string().contains("more than"));
}

#[test]
fn guides_give_nine_slices() {
    let mut s = session();
    for (vertical, pos) in [(true, 100.0), (true, 200.0), (false, 50.0), (false, 250.0), (true, 400.0)] {
        run(&mut s, "guide.add", json!({"vertical": vertical, "pos": pos}));
    }
    user_slice(&mut s, [0.0, 0.0, 10.0, 10.0]);
    let ids = run(&mut s, "object.slice.fromGuides", json!({}))["ids"].as_array().unwrap().len();
    assert_eq!(ids, 9, "the guide off the artboard cuts nothing");
    assert_eq!(user_count(&s), 9, "the earlier slice is replaced");
    let list = slices(&mut s);
    assert_eq!(list.len(), 9, "the grid covers the artboard: no auto slices");
    assert_eq!(list[4]["x"], 100.0);
    assert_eq!(list[4]["width"], 100.0);
    assert_eq!(list[4]["height"], 200.0);
    assert_eq!(list.iter().map(|v| v["number"].as_u64().unwrap()).collect::<Vec<_>>(), (1..=9).collect::<Vec<_>>());
    // One undo step takes the grid back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(user_count(&s), 1);
}

#[test]
fn divide_two_by_three_and_by_size() {
    let mut s = session();
    user_slice(&mut s, [0.0, 0.0, 90.0, 60.0]);
    run(&mut s, "select.object.slices", json!({}));
    run(&mut s, "object.slice.options", json!({"name": "hero", "url": "https://example.com"}));
    let pieces = run(&mut s, "object.slice.divide", json!({"rows": 2, "columns": 3}))["ids"].as_array().unwrap().clone();
    assert_eq!(pieces.len(), 6);
    let d = &s.doc().unwrap().doc;
    let rects: Vec<_> = d.slices.iter().map(|sl| (sl.rect.x0, sl.rect.y0, sl.rect.width(), sl.rect.height())).collect();
    assert_eq!(
        rects,
        [
            (0.0, 0.0, 30.0, 30.0),
            (30.0, 0.0, 30.0, 30.0),
            (60.0, 0.0, 30.0, 30.0),
            (0.0, 30.0, 30.0, 30.0),
            (30.0, 30.0, 30.0, 30.0),
            (60.0, 30.0, 30.0, 30.0)
        ]
    );
    assert!(d.slices.iter().all(|sl| sl.options.url == "https://example.com"));
    assert_eq!(d.slices.iter().filter(|sl| sl.options.name == "hero").count(), 1, "only the first piece keeps the name");
    assert_eq!(s.doc().unwrap().selection.slices.len(), 6, "the pieces are selected");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(user_count(&s), 1);
    // By size: 25 pt rows of a 60 pt slice: 25, 25 and 10.
    run(&mut s, "select.object.slices", json!({}));
    run(&mut s, "object.slice.divide", json!({"rowHeight": 25}));
    let hs: Vec<f64> = s.doc().unwrap().doc.slices.iter().map(|sl| sl.rect.height()).collect();
    assert_eq!(hs, [25.0, 25.0, 10.0]);
    assert!(s.execute("object.slice.divide", &json!({"rows": 0})).is_err());
    assert!(s.execute("object.slice.divide", &json!({"columns": 5000})).is_err());
    // A 32-bit build read 2^32 + 2 as 2, passed the check and went on to list 2^32 + 3 cuts.
    let e = s.execute("object.slice.divide", &json!({"rows": (1u64 << 32) + 2})).unwrap_err().to_string();
    assert!(e.contains("divide into 1 to"), "{e}");
    assert!(s.execute("object.slice.divide", &json!({})).is_err(), "nothing to divide by");
}

#[test]
fn combine_and_duplicate() {
    let mut s = session();
    user_slice(&mut s, [0.0, 0.0, 20.0, 20.0]);
    run(&mut s, "select.object.slices", json!({}));
    assert!(s.execute("object.slice.combine", &json!({})).is_err(), "two or more");
    let b = rect(&mut s, 50.0, 40.0, 10.0, 10.0);
    run(&mut s, "object.slice.make", json!({}));
    run(&mut s, "select.object.slices", json!({}));
    let c = run(&mut s, "object.slice.combine", json!({}))["id"].as_u64().unwrap();
    assert_eq!(rect_of(&mut s, c), [0.0, 0.0, 60.0, 50.0]);
    assert_eq!(user_count(&s), 1);
    assert!(s.doc().unwrap().doc.node(NodeId(b)).unwrap().extras().slice.is_none(), "the object slice was released");
    assert_eq!(s.doc().unwrap().selection.slices, vec![NodeId(c)]);
    let dup = run(&mut s, "object.slice.duplicate", json!({}))["ids"][0].as_u64().unwrap();
    assert_eq!(rect_of(&mut s, dup), [10.0, 10.0, 60.0, 50.0]);
    assert_eq!(s.doc().unwrap().selection.slices, vec![NodeId(dup)]);
}

#[test]
fn slice_options_set_read_and_undo_in_one_step() {
    let mut s = session();
    user_slice(&mut s, [0.0, 0.0, 50.0, 50.0]);
    run(&mut s, "select.object.slices", json!({}));
    let o = run(&mut s, "object.slice.options", json!({}));
    assert_eq!((o["kind"].clone(), o["htmlText"].clone()), (json!("image"), json!(false)));
    let undo = s.doc().unwrap().history.undo.len();
    let o = run(
        &mut s,
        "object.slice.options",
        json!({"kind": "No Image", "name": " cell ", "text": " <b>Hi</b>", "background": "#FF0000", "hAlign": "center", "vAlign": "bottom"}),
    );
    assert_eq!(
        o,
        json!({"kind": "noImage", "name": "cell", "url": "", "target": "", "message": "", "alt": "", "text": " <b>Hi</b>", "background": "#ff0000", "hAlign": "center", "vAlign": "bottom", "htmlText": false})
    );
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(slices(&mut s)[0]["name"], "cell");
    assert!(s.execute("object.slice.options", &json!({"kind": "htmlText"})).is_err(), "HTML Text is for type");
    assert!(s.execute("object.slice.options", &json!({"background": "pink-ish"})).is_err());
    assert!(s.execute("object.slice.options", &json!({"background": "#00ff0080"})).is_err(), "a hex color with an alpha part");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.slices[0].options, Default::default());
    // An object slice of type can be HTML Text.
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 100, "text": "Hello"}))["id"].as_u64().unwrap();
    run(&mut s, "object.slice.make", json!({"ids": [t]}));
    run(&mut s, "select.set", json!({"ids": [t]}));
    let o = run(&mut s, "object.slice.options", json!({"kind": "htmlText"}));
    assert_eq!((o["kind"].clone(), o["htmlText"].clone()), (json!("htmlText"), json!(true)));
    assert_eq!(s.doc().unwrap().doc.node(NodeId(t)).unwrap().extras().slice.as_ref().unwrap().kind, SliceKind::HtmlText);
}

#[test]
fn clip_to_artboard_hide_lock_select_and_delete_all() {
    let mut s = session();
    let id = user_slice(&mut s, [250.0, 250.0, 100.0, 100.0]);
    assert_eq!(rect_of(&mut s, id), [250.0, 250.0, 50.0, 50.0], "clipped to the artboard");
    assert_eq!(run(&mut s, "object.slice.clipToArtboard", json!({}))["on"], false);
    assert_eq!(rect_of(&mut s, id), [250.0, 250.0, 100.0, 100.0]);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.slices_clip_to_artboard);
    assert_eq!(run(&mut s, "object.slice.clipToArtboard", json!({"on": true}))["on"], true);

    assert_eq!(run(&mut s, "view.slices.hide", json!({}))["hidden"], true);
    assert!(s.slices_hidden());
    assert_eq!(run(&mut s, "view.slices.lock", json!({"locked": true}))["locked"], true);
    let l = run(&mut s, "slice.list", json!({}));
    assert_eq!((l["hidden"].clone(), l["locked"].clone(), l["clipToArtboard"].clone()), (json!(true), json!(true), json!(true)));
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    assert!(!s.slices_hidden());
    run(&mut s, "view.slices.lock", json!({"locked": false}));

    let a = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    run(&mut s, "object.slice.make", json!({}));
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 2);
    let sel = &s.doc().unwrap().selection;
    assert_eq!((sel.slices.clone(), sel.objects.is_empty()), (vec![NodeId(id), NodeId(a)], true));
    assert!(slices(&mut s).iter().filter(|v| v["selected"] == true).count() == 2);
    // Selecting objects drops the slice selection.
    run(&mut s, "select.all", json!({}));
    assert!(s.doc().unwrap().selection.slices.is_empty());

    assert_eq!(run(&mut s, "object.slice.deleteAll", json!({}))["count"], 2);
    assert_eq!(user_count(&s), 0);
    assert!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().slice.is_none());
    assert!(s.execute("object.slice.deleteAll", &json!({})).is_err(), "nothing to delete");
}

/// The slices selected with the Slice Selection tool or a slice command.
fn picked(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.slices.clone()
}

/// View → Lock Slices deselects the slices in every open document, and while it is on nothing
/// selects one, so the commands that act on the selected slices leave them alone. Turning it off
/// leaves them deselected.
#[test]
fn lock_slices_deselects_the_slices_and_keeps_them_unselected() {
    let mut s = session();
    let id = user_slice(&mut s, [0.0, 0.0, 50.0, 50.0]);
    run(&mut s, "select.object.slices", json!({}));
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    assert!(picked(&s).is_empty(), "after Lock Slices");
    let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
    let _ = s.execute("object.slice.options", &json!({"name": "hero"}));
    assert_eq!(rect_of(&mut s, id), [0.0, 0.0, 50.0, 50.0]);
    assert_eq!(s.doc().unwrap().doc.slices[0].options.name, "");
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 0);
    assert_eq!(run(&mut s, "object.slice.select", json!({"slices": [id]}))["selected"], json!([]));
    run(&mut s, "object.slice.create", json!({"x": 100, "y": 100, "width": 20, "height": 20}));
    assert!(picked(&s).is_empty(), "after Create Slice");
    // Locking from another document deselects this one's slices too.
    run(&mut s, "view.slices.lock", json!({"locked": false}));
    assert!(picked(&s).is_empty(), "after turning Lock Slices off");
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 2);
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    run(&mut s, "document.activate", json!({"index": 0}));
    assert!(picked(&s).is_empty(), "in the other document");
}

/// View → Hide Slices deselects the slices in every open document, and while they are hidden
/// nothing selects one, so the commands that act on the selected slices leave them alone. Turning
/// it off leaves them deselected.
#[test]
fn hide_slices_deselects_the_slices_and_keeps_them_unselected() {
    let mut s = session();
    let id = user_slice(&mut s, [0.0, 0.0, 50.0, 50.0]);
    run(&mut s, "select.object.slices", json!({}));
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    assert!(picked(&s).is_empty(), "after Hide Slices");
    let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
    let _ = s.execute("object.slice.options", &json!({"name": "hero"}));
    assert_eq!(rect_of(&mut s, id), [0.0, 0.0, 50.0, 50.0]);
    assert_eq!(s.doc().unwrap().doc.slices[0].options.name, "");
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 0);
    assert_eq!(run(&mut s, "object.slice.select", json!({"slices": [id]}))["selected"], json!([]));
    run(&mut s, "object.slice.create", json!({"x": 100, "y": 100, "width": 20, "height": 20}));
    assert!(picked(&s).is_empty(), "after Create Slice");
    // Hiding from another document deselects this one's slices too.
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    assert!(picked(&s).is_empty(), "after turning Hide Slices off");
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 2);
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    run(&mut s, "document.activate", json!({"index": 0}));
    assert!(picked(&s).is_empty(), "in the other document");
}

/// Undo and Redo bring back a selection without the slices that Lock Slices has locked since, so
/// a move after them leaves the slice where it is.
#[test]
fn undo_and_redo_leave_locked_slices_deselected() {
    let mut s = session();
    let id = run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    run(&mut s, "edit.undo", json!({}));
    assert!(picked(&s).is_empty(), "after Undo");
    let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(rect_of(&mut s, id)[0], 0.0);
    // Undone with the slice selected, redone once it is locked.
    run(&mut s, "view.slices.lock", json!({"locked": false}));
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    run(&mut s, "edit.redo", json!({}));
    assert!(picked(&s).is_empty(), "after Redo");
    let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(rect_of(&mut s, id)[0], 10.0);
}

/// Undo and Redo bring back a selection without the slices that Hide Slices has hidden since, so
/// a move after them leaves the slice where it is.
#[test]
fn undo_and_redo_leave_hidden_slices_deselected() {
    let mut s = session();
    let id = run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    run(&mut s, "edit.undo", json!({}));
    assert!(picked(&s).is_empty(), "after Undo");
    let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(rect_of(&mut s, id)[0], 0.0);
    // Undone with the slice selected, redone once it is hidden.
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    run(&mut s, "edit.redo", json!({}));
    assert!(picked(&s).is_empty(), "after Redo");
    let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
    assert_eq!(rect_of(&mut s, id)[0], 10.0);
}

/// A failed batch, a canceled undo group, a failed drag preview and a canceled drag bring back the
/// selection from before them, without the slices that Lock Slices locked inside them.
#[test]
fn a_failed_batch_a_canceled_undo_group_and_a_canceled_drag_leave_locked_slices_deselected() {
    let mut s = session();
    let id = run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let steps = json!([{"command": "view.slices.lock", "params": {"locked": true}}, {"command": "object.isolate", "params": {}}]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert!(s.slices_locked());
    assert!(picked(&s).is_empty(), "after the failed batch");
    run(&mut s, "view.slices.lock", json!({"locked": false}));
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    assert_eq!(rect_of(&mut s, id)[0], 0.0);
    assert!(picked(&s).is_empty(), "after the canceled undo group");
    run(&mut s, "view.slices.lock", json!({"locked": false}));
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    s.begin_interaction("Move Slice").unwrap();
    s.preview("object.slice.move", &json!({"dx": 10, "dy": 0})).unwrap();
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    // A preview that fails puts back the snapshot, without the locked slice.
    assert!(s.preview("object.slice.move", &json!({"dx": "far", "dy": 0})).is_err());
    assert!(picked(&s).is_empty(), "after a failed preview");
    s.cancel_interaction().unwrap();
    assert_eq!(rect_of(&mut s, id)[0], 0.0);
    assert!(picked(&s).is_empty(), "after the canceled drag");
}

/// A failed batch, a canceled undo group, a failed drag preview and a canceled drag bring back the
/// selection from before them, without the slices that Hide Slices hid inside them.
#[test]
fn a_failed_batch_a_canceled_undo_group_and_a_canceled_drag_leave_hidden_slices_deselected() {
    let mut s = session();
    let id = run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let steps = json!([{"command": "view.slices.hide", "params": {"hidden": true}}, {"command": "object.isolate", "params": {}}]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert!(s.slices_hidden());
    assert!(picked(&s).is_empty(), "after the failed batch");
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    assert_eq!(rect_of(&mut s, id)[0], 0.0);
    assert!(picked(&s).is_empty(), "after the canceled undo group");
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    s.begin_interaction("Move Slice").unwrap();
    s.preview("object.slice.move", &json!({"dx": 10, "dy": 0})).unwrap();
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    // A preview that fails puts back the snapshot, without the hidden slice.
    assert!(s.preview("object.slice.move", &json!({"dx": "far", "dy": 0})).is_err());
    assert!(picked(&s).is_empty(), "after a failed preview");
    s.cancel_interaction().unwrap();
    assert_eq!(rect_of(&mut s, id)[0], 0.0);
    assert!(picked(&s).is_empty(), "after the canceled drag");
}

/// A canceled undo scope that joined an open undo group brings back the selection from when the
/// scope began, without the slices that Lock Slices or Hide Slices took out inside it.
#[test]
fn a_canceled_undo_scope_leaves_locked_or_hidden_slices_deselected() {
    for (command, key) in [("view.slices.lock", "locked"), ("view.slices.hide", "hidden")] {
        let mut s = session();
        let id = run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
        run(&mut s, "object.slice.select", json!({"slices": [id]}));
        run(&mut s, "edit.undoGroup.begin", json!({}));
        run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
        let scope = s.begin_undo_scope().unwrap();
        run(&mut s, command, json!({ key: true }));
        s.end_undo_scope(scope, true);
        assert!(picked(&s).is_empty(), "{command}: after the canceled scope");
        let _ = s.execute("object.slice.move", &json!({"dx": 10, "dy": 0}));
        assert_eq!(rect_of(&mut s, id)[0], 10.0, "{command}");
    }
}

/// Select slice `id` and the first ruler guide together, through [`Session::select`].
fn pick_slice_and_guide(s: &mut Session, id: u64) {
    s.select(|d, sel| {
        sel.slices = vec![NodeId(id)];
        sel.guides = d.ruler_guides().first().and_then(|g| g.id).into_iter().collect();
    })
    .unwrap();
}

/// With Lock Guides, Lock Slices and Hide Slices all on, Undo and a selection deselect both the
/// guide and the slice, which is locked and hidden at once, and the slices stay deselected until
/// both Lock Slices and Hide Slices are off.
#[test]
fn locked_guides_and_a_locked_hidden_slice_are_deselected_together() {
    let mut s = session();
    let id = user_slice(&mut s, [0.0, 0.0, 50.0, 50.0]);
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 100}));
    pick_slice_and_guide(&mut s, id);
    // A step whose selection before it holds the guide and the slice, for Undo to bring back.
    rect(&mut s, 200.0, 200.0, 10.0, 10.0);
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    let none = |s: &Session| {
        let sel = &s.doc().unwrap().selection;
        sel.slices.is_empty() && sel.guides.is_empty()
    };
    run(&mut s, "edit.undo", json!({}));
    assert!(none(&s), "after Undo");
    pick_slice_and_guide(&mut s, id);
    assert!(none(&s), "after a selection");
    // Shown while still locked, or unlocked while still hidden, the slices stay out.
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 0);
    run(&mut s, "view.slices.hide", json!({"hidden": true}));
    run(&mut s, "view.slices.lock", json!({"locked": false}));
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 0);
    run(&mut s, "view.slices.hide", json!({"hidden": false}));
    assert_eq!(run(&mut s, "select.object.slices", json!({}))["count"], 1);
}

/// `slice.list` reports an object slice as selected while its object is selected: the Object →
/// Slice commands act on it then, and the canvas draws it as selected.
#[test]
fn slice_list_reports_an_object_slice_selected_with_its_object() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    run(&mut s, "object.slice.make", json!({}));
    rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    run(&mut s, "object.slice.make", json!({}));
    let selected = |s: &mut Session| slices(s).into_iter().filter(|v| v["selected"] == true).map(|v| v["id"].clone()).collect::<Vec<_>>();
    run(&mut s, "select.set", json!({"ids": [a]}));
    assert_eq!(selected(&mut s), [json!(a)]);
    run(&mut s, "select.none", json!({}));
    assert!(selected(&mut s).is_empty());
}

/// Expand Appearance makes a group of a sliced object and its crop marks. The slice still covers the
/// object without its marks, and the group stands for it in the Slice commands.
#[test]
fn the_group_of_a_sliced_object_and_its_crop_marks_stands_for_the_slice() {
    let mut s = session();
    let group = rect(&mut s, 100.0, 100.0, 50.0, 40.0);
    run(&mut s, "object.slice.make", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "cropMarks", "item": null}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let list = slices(&mut s);
    let own: Vec<&Value> = list.iter().filter(|v| v["source"] == "object").collect();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0]["selected"], true, "the selected group stands for the slice");
    let object = own[0]["id"].as_u64().unwrap();
    assert_ne!(object, group);
    assert_eq!(rect_of(&mut s, object), [100.0, 100.0, 50.0, 40.0]);
    assert_eq!(s.selected_slice_ids(), [NodeId(object)]);

    // Make adds no second slice, and Slice Options sets the one there is.
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([]));
    run(&mut s, "object.slice.options", json!({"name": "card"}));
    assert_eq!(s.doc().unwrap().doc.slice_options(NodeId(object)).unwrap().name, "card");

    // Moved by either id, the slice takes the marks along.
    let bounds = |s: &Session| s.doc().unwrap().doc.node(NodeId(group)).unwrap().geometric_bounds().unwrap();
    for id in [group, object] {
        let (steps, was, slice) = (undo_steps(&s), bounds(&s), rect_of(&mut s, object));
        run(&mut s, "object.slice.move", json!({"slices": [id], "dx": 10, "dy": 0}));
        let now = bounds(&s);
        assert!((now.x0 - was.x0 - 10.0).abs() < 1e-6 && (now.x1 - was.x1 - 10.0).abs() < 1e-6, "{was:?} to {now:?}");
        assert_eq!(rect_of(&mut s, object), [slice[0] + 10.0, slice[1], slice[2], slice[3]]);
        assert_eq!(undo_steps(&s), steps + 1);
    }

    // Release selects the group. Delete by the group's id removes the slice options of the object.
    assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([group]));
    assert!(slices(&mut s).is_empty());
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(group)]);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "object.slice.delete", json!({"slices": [group]}));
    assert!(slices(&mut s).is_empty());
    assert!(!sliced(&s, object));
}

/// Crop marks around an object with crop marks: the outer group stands for the slice too, and moves with it.
#[test]
fn the_outer_group_of_two_sets_of_crop_marks_stands_for_the_slice() {
    let mut s = session();
    let group = rect(&mut s, 100.0, 100.0, 50.0, 40.0);
    run(&mut s, "object.slice.make", json!({}));
    for _ in 0..2 {
        run(&mut s, "select.set", json!({"ids": [group]}));
        run(&mut s, "effect.apply", json!({"effect": "cropMarks", "item": null}));
        run(&mut s, "effect.expandAppearance", json!({}));
    }
    let slice = s.selected_slice_ids();
    assert_eq!(slice.len(), 1);
    assert_eq!(s.doc().unwrap().doc.slice_group(slice[0]), Some(NodeId(group)));
    assert_eq!(rect_of(&mut s, slice[0].0), [100.0, 100.0, 50.0, 40.0]);
    let bounds = |s: &Session| s.doc().unwrap().doc.node(NodeId(group)).unwrap().geometric_bounds().unwrap();
    let was = bounds(&s);
    run(&mut s, "object.slice.move", json!({"slices": [slice[0].0], "dx": 10, "dy": 0}));
    let now = bounds(&s);
    assert!((now.x0 - was.x0 - 10.0).abs() < 1e-6 && (now.x1 - was.x1 - 10.0).abs() < 1e-6, "{was:?} to {now:?}");
}

/// With a group of an object and its crop marks isolated, Release selects what lies in it: the inner group
/// when the outer one is isolated, and the object when the inner one is.
#[test]
fn releasing_a_slice_with_crop_marks_selects_inside_the_isolated_group() {
    for isolate_inner in [false, true] {
        let mut s = session();
        let outer = rect(&mut s, 100.0, 100.0, 50.0, 40.0);
        run(&mut s, "object.slice.make", json!({}));
        for _ in 0..2 {
            run(&mut s, "select.set", json!({"ids": [outer]}));
            run(&mut s, "effect.apply", json!({"effect": "cropMarks", "item": null}));
            run(&mut s, "effect.expandAppearance", json!({}));
        }
        let object = s.selected_slice_ids()[0];
        let inner = s.doc().unwrap().doc.parent_of(object).unwrap();
        assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(NodeId(outer)));
        let (isolated, expected) = if isolate_inner { (inner, object) } else { (NodeId(outer), inner) };
        run(&mut s, "object.isolate", json!({"id": isolated.0}));
        run(&mut s, "select.set", json!({"ids": [object.0]}));
        assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([expected.0]), "inner: {isolate_inner}");
        assert!(!sliced(&s, object.0));
        let st = s.doc().unwrap();
        assert_eq!((st.isolation, st.selection.objects.clone()), (Some(isolated), vec![expected]), "inner: {isolate_inner}");
    }
}

/// A slice moved while the inner of two groups with crop marks is isolated leaves the outer crop marks where
/// they are. With the outer group isolated, or none, they move along.
#[test]
fn a_moved_slice_leaves_the_crop_marks_outside_the_isolated_group() {
    for isolated in [None, Some("outer"), Some("inner")] {
        let mut s = session();
        let outer = rect(&mut s, 100.0, 100.0, 50.0, 40.0);
        run(&mut s, "object.slice.make", json!({}));
        for _ in 0..2 {
            run(&mut s, "select.set", json!({"ids": [outer]}));
            run(&mut s, "effect.apply", json!({"effect": "cropMarks", "item": null}));
            run(&mut s, "effect.expandAppearance", json!({}));
        }
        let object = s.selected_slice_ids()[0];
        let inner = s.doc().unwrap().doc.parent_of(object).unwrap();
        let marks = |s: &Session, group: NodeId| s.doc().unwrap().doc.node(group).unwrap().children().unwrap()[1].geometric_bounds().unwrap().x0;
        if let Some(group) = isolated {
            let id = if group == "outer" { outer } else { inner.0 };
            run(&mut s, "object.isolate", json!({ "id": id }));
        }
        let was = [marks(&s, NodeId(outer)), marks(&s, inner)];
        run(&mut s, "object.slice.move", json!({"slices": [object.0], "dx": 10, "dy": 0}));
        assert_eq!(rect_of(&mut s, object.0), [110.0, 100.0, 50.0, 40.0], "{isolated:?}");
        let [outer_by, inner_by] = [marks(&s, NodeId(outer)) - was[0], marks(&s, inner) - was[1]];
        let expected = if isolated == Some("inner") { 0.0 } else { 10.0 };
        assert!((outer_by - expected).abs() < 1e-6, "{isolated:?}: the outer marks moved by {outer_by}");
        assert!((inner_by - 10.0).abs() < 1e-6, "{isolated:?}: the inner marks moved by {inner_by}");
    }
}

/// Release selects no group of a hidden or locked object and its crop marks, as a move of the group would move
/// the object too.
#[test]
fn releasing_the_slice_of_a_protected_object_does_not_select_its_group() {
    for protect in ["nothing", "hidden", "locked"] {
        let mut s = session();
        let group = rect(&mut s, 100.0, 100.0, 50.0, 40.0);
        run(&mut s, "object.slice.make", json!({}));
        run(&mut s, "effect.apply", json!({"effect": "cropMarks", "item": null}));
        run(&mut s, "effect.expandAppearance", json!({}));
        let object = s.selected_slice_ids()[0];
        s.edit("Protect", |d, _| {
            let n = d.node_mut(object).unwrap();
            n.visible = protect != "hidden";
            n.locked = protect == "locked";
            Ok(())
        })
        .unwrap();
        run(&mut s, "select.set", json!({"ids": [group]}));
        assert_eq!(s.selected_slice_ids(), [object], "{protect}: the group stands for the slice");
        assert_eq!(run(&mut s, "object.slice.release", json!({}))["ids"], json!([group]), "{protect}");
        assert!(!sliced(&s, object.0), "{protect}");
        let selected = &s.doc().unwrap().selection.objects;
        let expected: &[NodeId] = if protect == "nothing" { &[NodeId(group)] } else { &[] };
        assert_eq!(selected, expected, "{protect}");

        // Released together with the slice of its layer, whose art is selected.
        let plain = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let layer = s.doc().unwrap().doc.default_layer().unwrap();
        s.edit("Slices", |d, _| {
            for id in [layer, object] {
                d.node_mut(id).unwrap().extras_mut().slice = Some(Box::default());
            }
            Ok(())
        })
        .unwrap();
        run(&mut s, "object.slice.select", json!({"slices": [layer.0, object.0]}));
        run(&mut s, "object.slice.release", json!({}));
        assert!(!sliced(&s, layer.0) && !sliced(&s, object.0), "{protect}: both are released");
        let mut selected = s.doc().unwrap().selection.objects.clone();
        selected.sort_unstable();
        let mut expected = if protect == "nothing" { vec![NodeId(group), NodeId(plain)] } else { vec![NodeId(plain)] };
        expected.sort_unstable();
        assert_eq!(selected, expected, "{protect}: with the layer");
    }
}

/// A group of two objects of which one is sliced does not stand for that slice.
#[test]
fn a_plain_group_does_not_stand_for_the_slice_of_an_object_in_it() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    run(&mut s, "object.slice.make", json!({}));
    let b = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    assert!(s.selected_slice_ids().is_empty());
    assert!(s.execute("object.slice.move", &json!({"slices": [group], "dx": 10, "dy": 0})).is_err());
    assert_eq!(run(&mut s, "object.slice.make", json!({}))["ids"], json!([group]));
}

#[test]
fn slices_survive_a_native_round_trip() {
    let mut s = session();
    user_slice(&mut s, [100.0, 100.0, 40.0, 40.0]);
    run(&mut s, "select.object.slices", json!({}));
    run(&mut s, "object.slice.options", json!({"kind": "noImage", "text": "x"}));
    let a = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    run(&mut s, "object.slice.make", json!({}));
    run(&mut s, "object.slice.options", json!({"alt": "logo"}));
    run(&mut s, "object.slice.clipToArtboard", json!({"on": false}));
    let doc = s.doc().unwrap().doc.clone();
    vectorcraft_testkit::invariants::check_native_roundtrip_exact(&doc).unwrap();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.slices, doc.slices);
    assert_eq!(back.node(NodeId(a)).unwrap().extras().slice.as_ref().unwrap().alt, "logo");
    assert!(!back.slices_clip_to_artboard);
    // A copy of an object slice is an object slice too, under its own id.
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "edit.duplicate", json!({}));
    assert_eq!(s.doc().unwrap().doc.object_slices().len(), 2);
}

/// Both corners of a drawn slice land on locked ruler guides and follow the pointer with Allow
/// Snapping off.
#[test]
fn a_drawn_slice_lands_on_a_locked_guide_until_allow_snapping_is_off() {
    use vectorcraft_tools::{PointerEvent, PointerKind as K};
    let mut s = session();
    let view = ViewInfo { smart_guides: false, ..Default::default() };
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 17}));
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 113}));
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    s.select_tool("slice", view).unwrap();
    for (allowed, expected) in [(true, [17.0, 10.0, 96.0, 50.0]), (false, [20.0, 10.0, 90.0, 50.0])] {
        run(&mut s, "prefs.set", json!({"key": "allowSnapping", "value": allowed}));
        for (k, x, y) in [(K::Down, 20.0, 10.0), (K::Drag, 50.0, 30.0), (K::Drag, 110.0, 60.0), (K::Up, 110.0, 60.0)] {
            s.pointer(&PointerEvent::new(k, x, y), view).unwrap();
        }
        let id = s.doc().unwrap().doc.slices.last().unwrap().id;
        assert_eq!(rect_of(&mut s, id.0), expected, "Allow Snapping {allowed}");
    }
}

#[test]
fn slice_tool_gestures_are_one_undo_step_each() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind as K, ToolKey};
    let mut s = session();
    let view = ViewInfo { smart_guides: false, ..Default::default() };
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let gesture = |s: &mut Session, pts: &[(K, f64, f64)]| {
        for (k, x, y) in pts {
            s.pointer(&PointerEvent::new(*k, *x, *y), view).unwrap();
        }
    };
    s.select_tool("slice", view).unwrap();
    let n = undo(&s);
    gesture(&mut s, &[(K::Down, 10.0, 10.0), (K::Drag, 50.0, 30.0), (K::Drag, 110.0, 60.0), (K::Up, 110.0, 60.0)]);
    assert_eq!(undo(&s), n + 1);
    let id = s.doc().unwrap().doc.slices[0].id;
    assert_eq!(s.doc().unwrap().doc.slices.len(), 1, "the previews left one slice");
    assert_eq!(rect_of(&mut s, id.0), [10.0, 10.0, 100.0, 50.0]);
    assert_eq!(s.doc().unwrap().selection.slices, vec![id]);

    // Slice Selection: drag the slice, then its bottom-right handle, then Delete.
    s.select_tool("sliceSelection", view).unwrap();
    gesture(&mut s, &[(K::Down, 20.0, 20.0), (K::Drag, 30.0, 40.0), (K::Drag, 40.0, 50.0), (K::Up, 40.0, 50.0)]);
    assert_eq!(undo(&s), n + 2);
    assert_eq!(rect_of(&mut s, id.0), [30.0, 40.0, 100.0, 50.0]);
    gesture(&mut s, &[(K::Down, 130.0, 90.0), (K::Drag, 140.0, 95.0), (K::Drag, 150.0, 100.0), (K::Up, 150.0, 100.0)]);
    assert_eq!(undo(&s), n + 3);
    assert_eq!(rect_of(&mut s, id.0), [30.0, 40.0, 120.0, 60.0]);
    assert!(s.tool_claims_key(ToolKey::Delete, view));
    s.tool_key(ToolKey::Delete, Mods::default(), view).unwrap();
    assert!(s.doc().unwrap().doc.slices.is_empty());
    assert_eq!(undo(&s), n + 4);
    // Undo walks the gestures back one at a time.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(rect_of(&mut s, id.0), [30.0, 40.0, 120.0, 60.0]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(rect_of(&mut s, id.0), [30.0, 40.0, 100.0, 50.0]);

    // An object slice moves its object; locked slices stay put.
    let a = rect(&mut s, 200.0, 200.0, 40.0, 40.0);
    run(&mut s, "object.slice.make", json!({}));
    gesture(&mut s, &[(K::Down, 220.0, 220.0), (K::Drag, 230.0, 220.0), (K::Drag, 240.0, 230.0), (K::Up, 240.0, 230.0)]);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().geometric_bounds().unwrap().x0, 220.0);
    run(&mut s, "view.slices.lock", json!({"locked": true}));
    let before = undo(&s);
    gesture(&mut s, &[(K::Down, 250.0, 240.0), (K::Drag, 280.0, 260.0), (K::Up, 280.0, 260.0)]);
    assert_eq!(undo(&s), before);
    // The journal replays the gestures as commands.
    let journal: Vec<String> = s.journal.iter().map(|(c, _)| c.clone()).collect();
    for c in ["object.slice.create", "object.slice.move", "object.slice.setRect", "object.slice.delete", "object.slice.select"] {
        assert!(journal.iter().any(|j| j == c), "{c} journaled: {journal:?}");
    }
}

#[test]
fn slice_commands_check_their_params() {
    let mut s = session();
    assert!(s.execute("object.slice.create", &json!({"x": 0, "y": 0, "width": 0, "height": 10})).is_err(), "no area");
    assert!(s.execute("object.slice.create", &json!({"x": 1e9, "y": 0, "width": 10, "height": 10})).is_err(), "off the canvas");
    let id = run(&mut s, "object.slice.create", json!({"x": 50, "y": 60, "width": -20, "height": 10}))["id"].as_u64().unwrap();
    assert_eq!(rect_of(&mut s, id), [30.0, 60.0, 20.0, 10.0], "a negative size draws the other way");
    run(&mut s, "object.slice.setRect", json!({"id": id, "x": 0, "y": 0, "width": 5, "height": 5}));
    assert_eq!(rect_of(&mut s, id), [0.0, 0.0, 5.0, 5.0]);
    let a = rect(&mut s, 100.0, 100.0, 10.0, 10.0);
    run(&mut s, "object.slice.make", json!({}));
    assert!(
        s.execute("object.slice.setRect", &json!({"id": a, "x": 0, "y": 0, "width": 5, "height": 5})).is_err(),
        "object slices follow their object"
    );
    assert!(s.execute("object.slice.move", &json!({"slices": [12345], "dx": 1, "dy": 1})).is_err(), "not a slice");
    assert_eq!(run(&mut s, "object.slice.select", json!({"slices": [id, a]}))["selected"], json!([id, a]));
    assert_eq!(run(&mut s, "object.slice.select", json!({"slices": [a], "toggle": true}))["selected"], json!([id]));
    assert_eq!(run(&mut s, "object.slice.delete", json!({"slices": [a]}))["count"], 1);
    assert!(s.doc().unwrap().doc.node(NodeId(a)).is_some(), "deleting an object slice keeps its object");
    assert_eq!(run(&mut s, "object.slice.select", json!({}))["selected"], json!([]));
}

/// A slice moved or resized to where it already is, by a command or by a drag that comes back to
/// where it began, records no undo step.
#[test]
fn a_slice_left_where_it_was_records_no_undo_step() {
    use vectorcraft_tools::{PointerEvent, PointerKind as K};
    let mut s = session();
    let r = [10.0, 10.0, 100.0, 50.0];
    let id = user_slice(&mut s, r);
    run(&mut s, "object.slice.select", json!({"slices": [id]}));
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = undo(&s);
    assert_eq!(run(&mut s, "object.slice.move", json!({"dx": 0, "dy": 0}))["ids"], json!([id]));
    assert_eq!(run(&mut s, "object.slice.setRect", json!({"id": id, "x": 10, "y": 10, "width": 100, "height": 50}))["id"], id);
    assert_eq!(undo(&s), n, "commands");
    let view = ViewInfo { smart_guides: false, snap_to_point: false, ..Default::default() };
    s.select_tool("sliceSelection", view).unwrap();
    // A move pressed inside the slice, and a resize by its bottom-right handle.
    for (x, y) in [(30.0, 30.0), (110.0, 60.0)] {
        for (k, dx) in [(K::Down, 0.0), (K::Drag, 20.0), (K::Drag, 0.0), (K::Up, 0.0)] {
            s.pointer(&PointerEvent::new(k, x + dx, y), view).unwrap();
        }
        assert_eq!(rect_of(&mut s, id), r);
        assert_eq!(undo(&s), n, "a drag from ({x}, {y})");
    }
    run(&mut s, "object.slice.move", json!({"dx": 5, "dy": 0}));
    assert_eq!(undo(&s), n + 1, "a real move is a step");
}

/// Object slices inside one another (a path, its group and the group around that) each move by the
/// offset once, whatever the order of the ids and however often one is listed, given or selected.
#[test]
fn object_slices_inside_one_another_move_once() {
    let mut s = session();
    let group = |s: &mut Session, ids: [u64; 2]| {
        run(s, "select.set", json!({"ids": ids}));
        run(s, "object.group", json!({}))["id"].as_u64().unwrap()
    };
    let [a, b, c] = [10.0, 40.0, 70.0].map(|x| rect(&mut s, x, 10.0, 20.0, 20.0));
    let inner = group(&mut s, [a, b]);
    let outer = group(&mut s, [inner, c]);
    let user = user_slice(&mut s, [10.0, 100.0, 50.0, 50.0]);
    for id in [a, inner, outer] {
        run(&mut s, "object.slice.make", json!({"ids": [id]}));
    }
    let lefts = |s: &Session, ids: &[u64]| ids.iter().map(|id| s.doc().unwrap().doc.slice_bounds(NodeId(*id)).unwrap().x0).collect::<Vec<_>>();
    let all = [a, inner, outer, user];
    assert_eq!(lefts(&s, &all), [10.0; 4]);
    for ids in [vec![outer, inner, a, user], vec![a, user, inner, outer], vec![a, outer, a, user, outer, inner]] {
        let moved = run(&mut s, "object.slice.move", json!({"slices": ids, "dx": 10, "dy": 0}));
        assert_eq!(moved["ids"].as_array().unwrap().len(), 4, "{ids:?}");
        assert_eq!(lefts(&s, &all), [20.0; 4], "{ids:?}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(lefts(&s, &all), [10.0; 4], "{ids:?} undone");
    }
    // With the outer group left out, the path and its group still move once.
    run(&mut s, "object.slice.select", json!({"slices": [a, inner]}));
    run(&mut s, "object.slice.move", json!({"dx": 10, "dy": 0}));
    assert_eq!(lefts(&s, &[a, inner, user]), [20.0, 20.0, 10.0], "the selected slices");
}

#[test]
fn invalid_slice_toggle_flags_do_not_change_state_or_selection() {
    for (command, params) in [
        ("object.slice.clipToArtboard", json!({"on": "false"})),
        ("view.slices.hide", json!({"hidden": 0})),
        ("view.slices.lock", json!({"locked": 1})),
    ] {
        let mut s = session();
        let id = user_slice(&mut s, [10.0, 10.0, 20.0, 20.0]);
        run(&mut s, "select.object.slices", json!({}));
        let before_undo = s.doc().unwrap().history.undo.len();
        assert!(s.execute(command, &params).is_err(), "{command} accepted {params}");
        assert!(s.doc().unwrap().doc.slices_clip_to_artboard, "{command} changed the document");
        assert!(!s.slices_hidden(), "{command} hid slices");
        assert!(!s.slices_locked(), "{command} locked slices");
        assert_eq!(s.doc().unwrap().selection.slices, vec![NodeId(id)], "{command} cleared the selection");
        assert_eq!(s.doc().unwrap().history.undo.len(), before_undo, "{command} recorded an undo step");
    }
    // Left out, the flag toggles; a null is refused.
    let mut s = session();
    assert_eq!(run(&mut s, "view.slices.hide", Value::Null)["hidden"], true);
    assert_eq!(run(&mut s, "view.slices.hide", json!({}))["hidden"], false);
    assert!(s.execute("view.slices.hide", &json!({"hidden": null})).is_err());
    assert!(!s.slices_hidden());
}
