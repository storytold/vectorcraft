//! Shape tools: the selection they keep on show moves by its centre point (Attributes › Show
//! Center) and turns from the rotate zone just outside a corner of its box, as the Selection
//! tool's do, through the whole engine (#5477).

use craft_geom::{Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/shapetools.rs");

/// A 100 × 80 pt rectangle drawn from (100, 100) to (200, 180) with the Rectangle tool, still
/// selected: its centre point is at (150, 140).
fn drawn_rect(s: &mut Session) -> NodeId {
    s.select_tool("rectangle", view()).unwrap();
    gesture(s, NONE, &[(PointerKind::Down, 100.0, 100.0), (PointerKind::Drag, 200.0, 180.0), (PointerKind::Up, 200.0, 180.0)]);
    *s.doc().unwrap().selection.objects.first().expect("the drawn rectangle is selected")
}

/// The geometric bounds of `id`.
fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.bounds_of(&[id], false).expect("bounds")
}

/// The angle of `id`'s bounding box, in degrees counter-clockwise: 0 for art square to the page.
fn angle(s: &Session, id: NodeId) -> f64 {
    s.doc().unwrap().doc.oriented_bounds(&[id], false).expect("oriented bounds").angle
}

/// How many undo steps the active document's history holds.
fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn basic_shape_drags_select_new_art_by_default_and_keep_prior_selection_when_disabled() {
    for real_time in [true, false] {
        for tool in ["rectangle", "lineSegment"] {
            for auto_select in [true, false] {
                let mut s = new_doc();
                s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
                if !auto_select {
                    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
                }
                let seed = NodeId(s.execute("shape.rectangle", &json!({"x":20,"y":20,"width":30,"height":25})).unwrap()["id"].as_u64().unwrap());
                assert_eq!(s.doc().unwrap().selection.objects, [seed], "programmatic creation always selects by default");
                s.select_tool(tool, view()).unwrap();
                let undo = undo_steps(&s);
                gesture(&mut s, NONE, &[(PointerKind::Down, 100.0, 100.0), (PointerKind::Drag, 200.0, 180.0)]);
                if !real_time && tool == "rectangle" {
                    assert!(!s.overlays(view()).is_empty(), "the deferred drag still shows feedback");
                }
                gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
                let doc = s.doc().unwrap();
                let art = doc.doc.layers[0].children().unwrap();
                assert_eq!(art.len(), 2, "the {tool} gesture still draws");
                let new_shape = art[1].id;
                assert_ne!(new_shape, seed);
                let picked = if auto_select { new_shape } else { seed };
                assert_eq!(doc.selection.objects, [picked], "{tool}: real time {real_time}, auto-select {auto_select}");
                assert_eq!(undo_steps(&s), undo + 1);
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(objects(&s), 1);
                assert_eq!(s.doc().unwrap().selection.objects, [seed]);
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(objects(&s), 2);
                assert_eq!(s.doc().unwrap().selection.objects, [picked]);
            }
        }
    }
}

#[test]
fn shape_creation_checks_canvas_bounds_even_when_the_new_shape_stays_unselected() {
    let mut s = new_doc();
    let prior = drawn_rect(&mut s);
    let count = objects(&s);
    let steps = undo_steps(&s);
    let boundary = vectorcraft_doc::MAX_COORD;
    for select in [true, false] {
        let params = json!({"x": boundary - 10.0, "y": 0, "width": 20, "height": 20, "select": select});
        let error = s.execute("shape.rectangle", &params).unwrap_err();
        assert!(error.to_string().contains("coordinates out of range"), "{error}");
        assert_eq!(objects(&s), count);
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(s.doc().unwrap().selection.objects, [prior]);
    }

    let valid = json!({"x": boundary - 30.0, "y": 0, "width": 20, "height": 20, "select": false});
    s.execute("shape.rectangle", &valid).unwrap();
    assert_eq!(objects(&s), count + 1);
    assert_eq!(s.doc().unwrap().selection.objects, [prior]);
}

#[test]
fn shape_creation_checks_canvas_bounds_after_pixel_snapping() {
    let mut s = new_doc();
    let prior = drawn_rect(&mut s);
    let boundary = vectorcraft_doc::MAX_COORD;
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    let count = objects(&s);
    let steps = undo_steps(&s);

    // The original bounds fit, but at the edge the thin rectangle snaps to a full pixel.
    for select in [true, false] {
        let params = json!({"x": boundary - 0.2, "y": 0, "width": 0.1, "height": 20, "select": select});
        let error = s.execute("shape.rectangle", &params).unwrap_err();
        assert!(error.to_string().contains("coordinates out of range"), "{error}");
        assert_eq!(objects(&s), count);
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(s.doc().unwrap().selection.objects, [prior]);
    }

    let valid = json!({"x": boundary - 1.2, "y": 0, "width": 0.1, "height": 20, "select": false});
    let id = NodeId(s.execute("shape.rectangle", &valid).unwrap()["id"].as_u64().unwrap());
    let snapped = bounds(&s, id);
    assert!(snapped.width() > 0.1 && snapped.x1 <= boundary, "{snapped:?}");
    assert_eq!(s.doc().unwrap().selection.objects, [prior]);
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn a_backtick_shape_drag_keeps_draw_behind_order_and_the_old_selection() {
    for real_time in [true, false] {
        for with_selection in [true, false] {
            let init = || {
                let mut s = new_doc();
                if with_selection {
                    s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 30, "height": 25})).unwrap();
                }
                s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
                s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
                s.select_tool("rectangle", view()).unwrap();
                s
            };
            let mut expected_order = vec![(110.0, 70.0), (90.0, 50.0), (70.0, 50.0)];
            if with_selection {
                expected_order.push((30.0, 25.0));
            }

            let mut default = init();
            trail(&mut default, 0.0, true);
            assert_eq!(sizes(&default), expected_order, "the default path stacks each rectangle below the previous one");

            let mut s = init();
            let prior = s.doc().unwrap().selection.objects.clone();
            let steps = undo_steps(&s);
            s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
            trail(&mut s, 0.0, true);
            assert_eq!(sizes(&s), expected_order, "Draw Behind stacks each rectangle below the previous one");
            assert_eq!(s.doc().unwrap().selection.objects, prior);
            assert_eq!(undo_steps(&s), steps + 1);
            let (cmd, params) = s.journal.last().unwrap().clone();
            assert_eq!(cmd, "shape.drawTrail", "a saved action must keep the whole trail together");

            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(objects(&s), usize::from(with_selection));
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(sizes(&s), expected_order);
            assert_eq!(s.doc().unwrap().selection.objects, prior);

            for in_batch in [true, false] {
                let mut replay = init();
                let prior = replay.doc().unwrap().selection.objects.clone();
                let baseline = undo_steps(&replay);
                if in_batch {
                    replay.replay("command.batch", &json!({"commands": [{"command": cmd, "params": params}]})).unwrap();
                } else {
                    replay.replay(&cmd, &params).unwrap();
                }
                assert_eq!(sizes(&replay), expected_order, "recorded playback keeps the same stacking");
                assert_eq!(replay.doc().unwrap().selection.objects, prior);
                assert_eq!(undo_steps(&replay), baseline + 1);
            }
        }
    }
}

#[test]
fn a_shape_trail_rolls_back_if_a_step_is_not_a_valid_shape() {
    let mut s = new_doc();
    let count = undo_steps(&s);
    let first = json!({"command": "shape.rectangle", "params": {"x": 20, "y": 20, "width": 40, "height": 40}});
    let not_shape = json!({"command": "file.new", "params": {"width": 100, "height": 100}});
    let no_geometry = json!({"command": "shape.rectangle", "params": {}});
    for second in [not_shape, no_geometry] {
        assert!(s.execute("shape.drawTrail", &json!({"commands": [first, second]})).is_err());
        assert_eq!(objects(&s), 0, "a rejected trail does not keep any preceding shape");
        assert_eq!(undo_steps(&s), count);
    }
}

#[test]
fn batch_preflights_shape_trail_children_before_saving() {
    let dir = vectorcraft_testkit::TempDir::new("batch-trail-preflight");
    let path = dir.join("trail.vectorcraft");
    let rectangle = json!({"command": "shape.rectangle", "params": {"x": 20, "y": 20, "width": 40, "height": 40}});
    let mut unknown_param = rectangle.clone();
    unknown_param["params"]["bogus"] = json!(true);
    let mut invalid_option = rectangle;
    invalid_option["standalonePaints"] = json!("invalid");
    for (child, invalid_key) in [(unknown_param, "bogus"), (invalid_option, "standalonePaints")] {
        let mut s = new_doc();
        let batch = json!({"commands": [
            {"command": "file.saveAs", "params": {"path": path, "modified": 2_000_000_100}},
            {"command": "shape.drawTrail", "params": {"commands": [child]}}
        ]});
        let error = s.execute("command.batch", &batch).unwrap_err().to_string();
        assert!(error.contains(invalid_key), "{error}");
        assert!(!path.exists());
    }
}

#[test]
fn a_failed_shape_trail_rolls_back_the_enclosing_batch() {
    let (mut s, seed) = seeded(true);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let moved = bounds(&s, seed);
    s.execute("edit.undo", &json!({})).unwrap();

    let st = s.doc().unwrap();
    let artwork = st.doc.layers.clone();
    let selection = st.selection.clone();
    let (undo, redo) = (st.history.undo.len(), st.history.redo.len());
    let batch = json!({"commands": [
        {"command": "object.move", "params": {"dx": 50, "dy": 0}},
        {"command": "shape.drawTrail", "params": {"commands": [
            {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 40, "height": 40}},
            {"command": "shape.rectangle", "params": {"x": vectorcraft_doc::MAX_COORD - 10.0, "y": 0, "width": 20, "height": 20}}
        ]}}
    ]});
    let error = s.execute("command.batch", &batch).unwrap_err().to_string();
    assert!(error.contains("batch step 1 (`shape.drawTrail`) failed: batch step 1 (`shape.rectangle`) failed:"), "{error}");
    assert!(error.contains("coordinates out of range"), "{error}");

    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers, artwork);
    assert_eq!(st.selection, selection);
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, redo));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(bounds(&s, seed), moved);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 0);
}

/// With the Rectangle tool still active, a drag from the shape's centre point moves it, in one
/// undo step; Alt-dragging it copies it; Escape turns a drag back.
#[test]
fn a_shape_tool_moves_the_shape_from_its_centre_point() {
    let mut s = new_doc();
    let id = drawn_rect(&mut s);
    let before = bounds(&s, id);
    let steps = undo_steps(&s);
    gesture(
        &mut s,
        NONE,
        &[(PointerKind::Down, 150.0, 140.0), (PointerKind::Drag, 170.0, 160.0), (PointerKind::Drag, 180.0, 170.0), (PointerKind::Up, 180.0, 170.0)],
    );
    assert_eq!(bounds(&s, id), before + Vec2::new(30.0, 30.0), "moved by the drag");
    assert_eq!(undo_steps(&s), steps + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(bounds(&s, id), before);
    // Alt-dragging from the centre leaves a copy where the original was, in one undo step.
    let steps = undo_steps(&s);
    gesture(
        &mut s,
        Mods { alt: true, ..NONE },
        &[(PointerKind::Down, 150.0, 140.0), (PointerKind::Drag, 200.0, 140.0), (PointerKind::Up, 200.0, 140.0)],
    );
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map(|c| c.len()).unwrap_or_default();
    assert_eq!(objects(&s), 2, "a copy");
    assert_eq!(undo_steps(&s), steps + 1, "one undo step for the copy");
    let copy = *s.doc().unwrap().selection.objects.first().expect("the copy is selected");
    assert_eq!(bounds(&s, id), before, "the original stays");
    assert_eq!(bounds(&s, copy), before + Vec2::new(50.0, 0.0), "the copy moved");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 1, "undone");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(objects(&s), 2, "redone");
    // Escape turns the drag back, and the release leaves the art alone.
    let steps = undo_steps(&s);
    let moved = s.doc().unwrap().selection.objects.clone();
    let copy = *moved.first().expect("the copy is selected");
    let at = bounds(&s, copy);
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 140.0), (PointerKind::Drag, 250.0, 190.0)]);
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 250.0, 190.0)]);
    assert_eq!(undo_steps(&s), steps, "no step");
    assert_eq!(s.doc().unwrap().selection.objects, moved);
    assert_eq!(bounds(&s, copy), at, "back where it was");
}

/// Alt pressed once the drag has begun turns the move into a copy, as the Selection tool's.
#[test]
fn alt_pressed_mid_drag_copies_the_shape() {
    let mut s = new_doc();
    let id = drawn_rect(&mut s);
    let before = bounds(&s, id);
    gesture(&mut s, NONE, &[(PointerKind::Down, 150.0, 140.0), (PointerKind::Drag, 170.0, 140.0)]);
    gesture(&mut s, Mods { alt: true, ..NONE }, &[(PointerKind::Drag, 200.0, 140.0), (PointerKind::Up, 200.0, 140.0)]);
    assert_eq!(s.doc().unwrap().doc.layers[0].children().map(|c| c.len()).unwrap_or_default(), 2, "a copy");
    assert_eq!(bounds(&s, id), before, "the original stays");
    let copy = *s.doc().unwrap().selection.objects.first().expect("the copy is selected");
    assert_eq!(bounds(&s, copy), before + Vec2::new(50.0, 0.0), "the copy moved by the whole drag");
}

/// In Draw Behind, an Alt-drag from the shape's centre point puts the copy directly below the
/// shape, as the Selection tool's Alt-drag does; in Draw Normal it goes above.
#[test]
fn a_shape_tool_alt_drag_copy_follows_draw_behind() {
    for mode in ["behind", "normal"] {
        let mut s = new_doc();
        let id = drawn_rect(&mut s);
        s.execute("view.drawMode", &json!({"mode": mode})).unwrap();
        gesture(
            &mut s,
            Mods { alt: true, ..NONE },
            &[(PointerKind::Down, 150.0, 140.0), (PointerKind::Drag, 200.0, 140.0), (PointerKind::Up, 200.0, 140.0)],
        );
        let copy = *s.doc().unwrap().selection.objects.first().expect("the copy is selected");
        assert_ne!(copy, id, "{mode}");
        let want = if mode == "behind" { vec![copy, id] } else { vec![id, copy] };
        assert_eq!(layer_ids(&s), want, "{mode}: the copy's place in the stack");
    }
}

/// A press in the rotate zone just outside a corner of the shape's box turns it about that box's
/// centre, as the Selection tool's does; a press on the corner itself still rounds it.
#[test]
fn a_shape_tool_turns_the_shape_from_just_outside_a_corner() {
    let mut s = new_doc();
    let id = drawn_rect(&mut s);
    // 8.49 pt outside the top-left corner (100, 100), past the handle's 5 pt square.
    gesture(
        &mut s,
        NONE,
        &[(PointerKind::Down, 94.0, 94.0), (PointerKind::Drag, 150.0, 70.0), (PointerKind::Drag, 150.0, 70.0), (PointerKind::Up, 150.0, 70.0)],
    );
    let turned = angle(&s, id);
    assert!(turned.abs() > 1.0, "turned: {turned}");
    let centre = bounds(&s, id).center();
    assert!((centre - Point::new(150.0, 140.0)).hypot() < 1e-6, "about its centre: {centre:?}");
    // One undo step for the turn, and Redo turns it again.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(angle(&s, id), 0.0, "undone");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!((angle(&s, id) - turned).abs() < 1e-9, "redone");
    s.execute("edit.undo", &json!({})).unwrap();
    // A press on a Live Corners widget rounds it, as before (#5477): the widget keeps the corner,
    // and sits 10 pt inside it.
    let mut s = new_doc();
    let id = drawn_rect(&mut s);
    gesture(&mut s, NONE, &[(PointerKind::Down, 110.0, 110.0), (PointerKind::Drag, 125.0, 125.0), (PointerKind::Up, 125.0, 125.0)]);
    let n = s.doc().unwrap().doc.node(id).expect("the rectangle");
    let NodeKind::Path { live: Some(live), .. } = &n.kind else { panic!("a live shape: {:?}", n.kind) };
    let LiveShape::Rectangle { radii, .. } = &**live else { panic!("a rectangle") };
    assert!(radii[0] > 0.0, "the corner rounded: {radii:?}");
    assert_eq!(angle(&s, id), 0.0, "rounding does not turn it");
}

/// The ids on the first layer, from the bottom of the stack up.
fn layer_ids(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().doc.layers[0].children().map(|c| c.iter().map(|n| n.id).collect()).unwrap_or_default()
}

/// Turns the selection with the active shape tool from just outside the top-left corner of its box:
/// the press with no modifier, a drag with `drag` held, and the release with `release`. Returns how
/// many objects the first layer held just before the release.
fn turn_shape(s: &mut Session, drag: Mods, release: Mods) -> usize {
    gesture(s, NONE, &[(PointerKind::Down, 94.0, 94.0)]);
    gesture(s, drag, &[(PointerKind::Drag, 150.0, 70.0)]);
    let during = objects(s);
    gesture(s, release, &[(PointerKind::Up, 150.0, 70.0)]);
    during
}

/// A turn from the rotate zone with Alt down at the release turns a copy and leaves the shape where
/// it was, in one undo step, as the Selection tool's does: whether Alt went down during the drag
/// (the preview shows the copy) or only once the pointer had stopped. The copy goes above the
/// shape, or directly below it in Draw Behind. A turn without Alt, and one with Alt let go before
/// the release, turn the shape itself.
#[test]
fn a_shape_tool_turn_with_alt_turns_a_copy() {
    let alt = Mods { alt: true, ..NONE };
    for (alt_during_drag, mode) in [(true, "normal"), (false, "normal"), (true, "behind")] {
        let mut s = new_doc();
        let id = drawn_rect(&mut s);
        s.execute("view.drawMode", &json!({"mode": mode})).unwrap();
        let before = bounds(&s, id);
        let n = undo_steps(&s);
        let during = turn_shape(&mut s, if alt_during_drag { alt } else { NONE }, alt);
        let what = format!("Alt during the drag: {alt_during_drag}, {mode}");
        assert_eq!(during, if alt_during_drag { 2 } else { 1 }, "{what}: the preview copies only with Alt");
        let copy = *s.doc().unwrap().selection.objects.first().expect("the copy is selected");
        assert_ne!(copy, id, "{what}");
        let want = if mode == "behind" { vec![copy, id] } else { vec![id, copy] };
        assert_eq!(layer_ids(&s), want, "{what}: the copy's place in the stack");
        assert_eq!(bounds(&s, id), before, "{what}: the shape stays");
        assert_eq!(angle(&s, id), 0.0, "{what}: the shape is not turned");
        assert!(angle(&s, copy).abs() > 1.0, "{what}: the copy is turned: {}", angle(&s, copy));
        assert_eq!(undo_steps(&s), n + 1, "{what}: one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(layer_ids(&s), vec![id], "{what}: undo removes the copy");
        // The next turn, with no Alt, turns the shape itself.
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        turn_shape(&mut s, NONE, NONE);
        assert_eq!(layer_ids(&s), vec![id], "{what}: no copy without Alt");
        assert!(angle(&s, id).abs() > 1.0, "{what}: the shape turned: {}", angle(&s, id));
    }
    // Alt let go before the release: the shape itself turns.
    let mut s = new_doc();
    let id = drawn_rect(&mut s);
    assert_eq!(turn_shape(&mut s, alt, NONE), 2, "the preview copies while Alt is down");
    assert_eq!(layer_ids(&s), vec![id], "no copy");
    assert!(angle(&s, id).abs() > 1.0, "the shape turned: {}", angle(&s, id));
}

/// With Preferences › Selection & Anchor Display › Alt-Drag Keeps the Copy When Alt Is Released
/// First on, a shape tool's move from the center point and its turn from the rotate zone keep the
/// copy they have shown once Alt is let go, during the drag or only as the mouse button comes up;
/// the next one, without Alt, copies nothing.
#[test]
fn with_the_preference_on_a_shape_tool_keeps_the_copy_once_alt_is_released() {
    let alt = Mods { alt: true, ..NONE };
    for (from, to) in [((150.0, 140.0), (200.0, 140.0)), ((94.0, 94.0), (150.0, 70.0))] {
        for release_during_drag in [false, true] {
            let what = format!("from {from:?}, Alt let go during the drag: {release_during_drag}");
            let mut s = new_doc();
            s.execute("prefs.set", &json!({"key": "altDragKeepsCopy", "value": true})).unwrap();
            let id = drawn_rect(&mut s);
            let (before, steps) = (bounds(&s, id), undo_steps(&s));
            gesture(&mut s, NONE, &[(PointerKind::Down, from.0, from.1)]);
            gesture(&mut s, alt, &[(PointerKind::Drag, to.0, to.1)]);
            if release_during_drag {
                gesture(&mut s, NONE, &[(PointerKind::Drag, to.0, to.1)]);
            }
            gesture(&mut s, NONE, &[(PointerKind::Up, to.0, to.1)]);
            assert_eq!(objects(&s), 2, "{what}: a copy");
            assert_eq!((bounds(&s, id), angle(&s, id)), (before, 0.0), "{what}: the original stays");
            assert_eq!(undo_steps(&s), steps + 1, "{what}: one undo step");
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            gesture(&mut s, NONE, &[(PointerKind::Down, from.0, from.1), (PointerKind::Drag, to.0, to.1), (PointerKind::Up, to.0, to.1)]);
            assert_eq!(objects(&s), 1, "{what}: no copy without Alt");
            assert_ne!(bounds(&s, id), before, "{what}: the shape itself moved or turned");
        }
    }
}

/// Feed the pointer events `(kind, x, y, backtick held)` to the active tool, with no modifier.
fn quote_gesture(s: &mut Session, events: &[(PointerKind, f64, f64, bool)]) {
    for (k, x, y, held) in events {
        s.pointer(&PointerEvent { backquote: *held, ..PointerEvent::new(*k, *x, *y) }, view()).unwrap();
    }
}

/// A Rectangle tool drag from (50, 50) with Backtick held from (100, 100) to (140, 100), let go
/// before (160, 120), all moved by `o` along both axes: two copies, 70 × 50 and 90 × 50 pt, and
/// the 110 × 70 pt rectangle it ends with. With `release`, the drag is let go; without, it is
/// still in progress.
fn trail(s: &mut Session, o: f64, release: bool) {
    use PointerKind::{Down, Drag, Up};
    quote_gesture(
        s,
        &[
            (Down, 50.0 + o, 50.0 + o, false),
            (Drag, 100.0 + o, 100.0 + o, true),
            (Drag, 120.0 + o, 100.0 + o, true),
            (Drag, 140.0 + o, 100.0 + o, true),
        ],
    );
    quote_gesture(s, &[(Drag, 160.0 + o, 120.0 + o, false)]);
    if release {
        quote_gesture(s, &[(Up, 160.0 + o, 120.0 + o, false)]);
    }
}

/// The sizes of the first layer's objects, back to front.
fn sizes(s: &Session) -> Vec<(f64, f64)> {
    let ids: Vec<NodeId> = s.doc().unwrap().doc.layers[0].children().map(|c| c.iter().map(|n| n.id).collect()).unwrap_or_default();
    ids.into_iter().map(|id| bounds(s, id)).map(|r| (r.width(), r.height())).collect()
}

/// Backtick held while a rectangle is dragged out leaves copies of it along the drag: each its own
/// object, and the release keeps them with the last rectangle as one undo step, with Real-time
/// Drawing and Editing on or off. Escape takes the copies back with the shape being drawn.
#[test]
fn a_backtick_drag_leaves_copies_of_the_shape_as_one_undo_step() {
    for real_time in [true, false] {
        let mut s = new_doc();
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        s.select_tool("rectangle", view()).unwrap();
        let steps = undo_steps(&s);
        trail(&mut s, 0.0, true);
        assert_eq!(sizes(&s), vec![(70.0, 50.0), (90.0, 50.0), (110.0, 70.0)], "real time {real_time}");
        assert_eq!(undo_steps(&s), steps + 1, "one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(objects(&s), 0, "Undo takes all three back");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(objects(&s), 3, "Redo puts all three back");
        // Escape takes back the copies and the shape being drawn, away from the selection.
        let steps = undo_steps(&s);
        trail(&mut s, 200.0, false);
        s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
        quote_gesture(&mut s, &[(PointerKind::Up, 360.0, 320.0, false)]);
        assert_eq!(objects(&s), 3, "real time {real_time}: nothing new");
        assert_eq!(undo_steps(&s), steps, "no step");
    }
}

/// The Selection tool takes the centre point of an unfilled shape too: a drag there moves it
/// instead of starting a marquee.
#[test]
fn the_selection_tool_moves_an_unfilled_shape_from_its_centre_point() {
    let mut s = new_doc();
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("selection", view()).unwrap();
    let before = bounds(&s, id);
    gesture(&mut s, NONE, &[(PointerKind::Down, 150.0, 140.0), (PointerKind::Drag, 170.0, 160.0), (PointerKind::Up, 170.0, 160.0)]);
    assert_eq!(bounds(&s, id), before + Vec2::new(20.0, 20.0));
    // Away from it, a drag is still a marquee.
    let steps = undo_steps(&s);
    gesture(&mut s, NONE, &[(PointerKind::Down, 300.0, 300.0), (PointerKind::Drag, 350.0, 350.0), (PointerKind::Up, 350.0, 350.0)]);
    assert_eq!(undo_steps(&s), steps, "a marquee changes no art");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the marquee took nothing");
}

fn rectangle_drag_in_a_panel_preview(s: &mut Session) -> NodeId {
    use PointerKind::{Down, Drag};
    s.prefs.real_time_drawing = true;
    s.select_tool("rectangle", view()).unwrap();
    s.begin_interaction("Transform").unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    gesture(s, NONE, &[(Down, 100.0, 100.0), (Drag, 200.0, 180.0)]);
    newest(s)
}

/// Action Studio records what `draw` draws, picked by hand, and a move of it. The group of the two
/// plays with the seed rectangle selected. `picked` tells what is selected after the drawing, from the
/// seed and the drawn object. Returns the bounds of all objects, back to front.
fn played_drawing_and_move(select_new: bool, draw: impl Fn(&mut Session), picked: fn(NodeId, NodeId) -> Vec<NodeId>) -> Vec<Rect> {
    let (mut s, seed) = seeded(select_new);
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    draw(&mut s);
    let drawn = newest(&s);
    assert_eq!(selected(&s), picked(seed, drawn), "select new: {select_new}");
    s.execute("select.set", &json!({"ids": [drawn.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 40, "dy": 60})).unwrap();
    s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
    s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();

    let nodes = s.doc().unwrap().action_studio.nodes.iter().map(vectorcraft_doc::LiveNode::id).collect::<Vec<_>>();
    assert_eq!(nodes.len(), 2, "the drawing and the move");
    let group = s.execute("actionStudio.group", &json!({"id": nodes[1], "target": nodes[0]})).unwrap()["group"].as_u64().unwrap();
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_ne!(newest(&s), drawn, "playback draws again");
    assert_eq!(selected(&s), [newest(&s)], "select new: {select_new}");
    let ids: Vec<NodeId> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    ids.into_iter().map(|id| bounds(&s, id)).collect()
}

/// The steps after a drawing in Action Studio act on the new art with Select Newly Drawn Objects
/// off as they do with it on (#16012).
#[test]
fn action_studio_plays_a_drawing_alike_with_select_newly_drawn_objects_on_and_off() {
    type Draw = (&'static str, fn(&mut Session));
    let draws: [Draw; _] = [
        ("a drag", |s| {
            s.select_tool("rectangle", view()).unwrap();
            gesture(s, NONE, &[(PointerKind::Down, 100.0, 100.0), (PointerKind::Drag, 200.0, 180.0), (PointerKind::Up, 200.0, 180.0)]);
        }),
        ("a drag with a command run on its preview", |s| {
            rectangle_drag_in_a_panel_preview(s);
            s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
            gesture(s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
        }),
        ("a trail", |s| {
            s.select_tool("rectangle", view()).unwrap();
            trail(s, 0.0, true);
        }),
        ("a click that draws at once", |s| {
            s.select_tool("flare", view()).unwrap();
            gesture(s, Mods { alt: true, ..NONE }, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
        }),
    ];
    for (what, draw) in draws {
        let off = played_drawing_and_move(false, draw, |seed, _| vec![seed]);
        assert_eq!(off, played_drawing_and_move(true, draw, |_, drawn| vec![drawn]), "{what}");
        let copies = off.len().div_ceil(2);
        assert_eq!(off.last(), off.get(copies - 1), "{what}: the art drawn by hand stays, and playback moves its own copy as far");
    }
}

/// A stroke of `tool` from (100, `y`) to (200, `y` + 10), with Keep Selected as `keep`.
fn stroke_with(s: &mut Session, tool: &str, keep: bool, y: f64) {
    s.select_tool(tool, view()).unwrap();
    s.set_tool_option("keepSelected", &json!(keep));
    gesture(s, NONE, &[(PointerKind::Down, 100.0, y), (PointerKind::Drag, 150.0, y + 5.0), (PointerKind::Up, 200.0, y + 10.0)]);
}

/// The steps after a stroke in Action Studio act on the stroke with Keep Selected off as they do with
/// it on, whatever Select Newly Drawn Objects is.
#[test]
fn action_studio_plays_a_stroke_alike_with_keep_selected_on_and_off() {
    type Picked = fn(NodeId, NodeId) -> Vec<NodeId>;
    let prior: Picked = |seed, _| vec![seed];
    let tools: [(&str, Option<&str>, Picked); _] = [
        ("pencil", None, |_, _| vec![]),
        ("paintbrush", None, |_, _| vec![]),
        ("paintbrush", Some("3 pt. Round"), |_, _| vec![]),
        ("blobBrush", None, prior),
    ];
    for real_time in [true, false] {
        for (tool, brush, picked) in tools {
            let draw = |s: &mut Session, keep| {
                s.prefs.real_time_drawing = real_time;
                if let Some(name) = brush {
                    s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
                    s.execute("brush.setCurrent", &json!({"name": name})).unwrap();
                    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
                }
                stroke_with(s, tool, keep, 100.0);
                if let Some(name) = brush {
                    let live = &s.doc().unwrap().action_studio;
                    let entry = live.find_entry(live.nodes[0].id()).unwrap();
                    assert_eq!(entry.command, "brush.freehand");
                    assert_eq!(entry.params["brush"], name);
                }
            };
            let kept = played_drawing_and_move(true, |s| draw(s, true), |_, drawn| vec![drawn]);
            assert_eq!(kept.len(), 3, "{tool}: the seed, the stroke and its played copy");
            for (select_new, picked) in [(true, picked), (false, prior)] {
                let unkept = played_drawing_and_move(select_new, |s| draw(s, false), picked);
                assert_eq!(unkept, kept, "{tool}, brush {brush:?}, real-time {real_time}, select new {select_new}");
            }
        }
    }
}

/// Blob Brush strokes drawn with Merge Only with Selection on and Keep Selected off stay apart at
/// playback as they did by hand, and one that merged into the selection still merges into it.
#[test]
fn action_studio_plays_blob_strokes_merging_only_with_the_selection_as_drawn() {
    for select_new in [true, false] {
        let (mut s, _) = seeded(select_new);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        s.select_tool("blobBrush", view()).unwrap();
        s.set_tool_option("mergeOnlySelection", &json!(true));
        stroke_with(&mut s, "blobBrush", false, 100.0);
        stroke_with(&mut s, "blobBrush", false, 104.0);
        assert_eq!(objects(&s), 3, "select new {select_new}: the seed and two strokes");
        let nodes = s.doc().unwrap().action_studio.nodes.iter().map(vectorcraft_doc::LiveNode::id).collect::<Vec<_>>();
        assert_eq!(nodes.len(), 2, "one entry a stroke");
        let group = s.execute("actionStudio.group", &json!({"id": nodes[1], "target": nodes[0]})).unwrap()["group"].as_u64().unwrap();
        s.execute("actionStudio.play", &json!({"id": group})).unwrap();
        assert_eq!(objects(&s), 5, "select new {select_new}: playback draws two strokes");

        let last = newest(&s);
        s.execute("select.set", &json!({"ids": [last.0]})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 102.0);
        // With the preference off the stroke leaves the selection as it was.
        let picked = if select_new { vec![] } else { vec![last] };
        assert_eq!((objects(&s), selected(&s)), (5, picked.clone()), "select new {select_new}: the stroke merged into the selected one");
        let entry = s.doc().unwrap().action_studio.nodes.last().map(vectorcraft_doc::LiveNode::id).unwrap();
        s.execute("select.set", &json!({"ids": [last.0]})).unwrap();
        s.execute("actionStudio.play", &json!({"id": entry})).unwrap();
        assert_eq!((objects(&s), selected(&s)), (5, picked), "select new {select_new}: playback merges into the selected one");
    }
}

/// The Action Studio group containing the two recorded commands, in order.
fn group_recorded_pair(s: &mut Session) -> u64 {
    let nodes = &s.doc().unwrap().action_studio.nodes;
    assert_eq!(nodes.len(), 2);
    let (first, second) = (nodes[0].id(), nodes[1].id());
    s.execute("actionStudio.group", &json!({"id": second, "target": first})).unwrap()["group"].as_u64().unwrap()
}

/// Two strokes that merged in one undo group also merge during playback.
#[test]
fn action_studio_merges_picked_blob_strokes_drawn_in_the_same_undo_group() {
    let mut s = new_doc();
    s.select_tool("blobBrush", view()).unwrap();
    s.set_tool_option("mergeOnlySelection", &json!(true));
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    let first = newest(&s);
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 104.0);
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!((objects(&s), newest(&s)), (1, first));

    let group = group_recorded_pair(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_eq!(objects(&s), 2, "the played strokes merge into one copy");
    assert_eq!(bounds(&s, newest(&s)), bounds(&s, first));
}

/// Canceling a second stroke lets the next move link to the first stroke again.
#[test]
fn action_studio_plays_the_move_of_a_stroke_after_canceling_another_stroke() {
    let mut s = new_doc();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    let first = newest(&s);
    let original_bounds = bounds(&s, first);
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 200.0);
    assert_eq!(objects(&s), 2);
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!((objects(&s), newest(&s)), (1, first));
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 60})).unwrap();
    assert_ne!(bounds(&s, first), original_bounds);

    let group = group_recorded_pair(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_eq!(objects(&s), 2);
    assert_eq!(selected(&s), [newest(&s)]);
    assert_eq!(bounds(&s, newest(&s)), bounds(&s, first));
}

/// A color dragged through several values on a picked stroke leaves one entry, linked to the stroke.
#[test]
fn action_studio_links_the_last_of_several_colors_to_the_stroke() {
    let mut s = new_doc();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    s.execute("select.set", &json!({"ids": [newest(&s).0]})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    let live = &s.doc().unwrap().action_studio;
    assert_eq!(live.nodes.len(), 2, "the stroke and one color");
    let color = live.find_entry(live.nodes[1].id()).unwrap();
    assert_eq!((&color.params["color"], color.ran_on_stroke), (&json!("#0000ff"), Some(live.nodes[0].id())));
}

/// A linked move before its stroke leaves the stroke's recorded selection setting in the playback steps.
#[test]
fn action_studio_keeps_stroke_selection_settings_after_reordering_its_move() {
    let mut s = new_doc();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    s.execute("select.set", &json!({"ids": [newest(&s).0]})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 60})).unwrap();
    let live = &s.doc().unwrap().action_studio;
    let stroke = live.nodes[0].id();
    let moved = live.nodes[1].id();
    assert_eq!(live.find_entry(moved).unwrap().ran_on_stroke, Some(stroke));

    let group = group_recorded_pair(&mut s);
    let reply = s.execute("actionStudio.move", &json!({"id": moved, "parent": group, "index": 0})).unwrap();
    assert_eq!(reply["moved"], true);
    let steps = s.execute("actionStudio.steps", &json!({"id": group})).unwrap();
    assert_eq!(steps["steps"][0]["command"], "object.move");
    assert_eq!(steps["steps"][1]["command"], "path.blob");
    assert_eq!(steps["steps"][1]["params"]["keepSelected"], false);
}

/// A move that a canceled undo group takes out of the list leaves the stroke ready for the next one.
#[test]
fn action_studio_plays_the_move_recorded_after_a_canceled_one_on_the_stroke() {
    let mut s = new_doc();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    let drawn = newest(&s);
    s.execute("select.set", &json!({"ids": [drawn.0]})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(selected(&s), [drawn], "canceling keeps the pick");
    s.execute("object.move", &json!({"dx": 0, "dy": 60})).unwrap();

    let stroke = s.doc().unwrap().action_studio.nodes[0].id();
    let alone = s.execute("actionStudio.steps", &json!({"id": stroke})).unwrap();
    assert_eq!(alone["steps"][0]["params"]["keepSelected"], false);

    let group = group_recorded_pair(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_eq!(objects(&s), 2);
    assert_eq!(selected(&s), [newest(&s)]);
    assert_eq!(bounds(&s, newest(&s)), bounds(&s, drawn));
}

/// A color chosen with nothing selected after a stroke does not recolor the stroke at playback.
#[test]
fn action_studio_plays_a_color_chosen_after_an_unselected_stroke_for_new_art_only() {
    let mut s = new_doc();
    let color = |s: &mut Session, hex: &str| s.execute("paint.setStroke", &json!({"color": hex})).unwrap();
    color(&mut s, "#ff0000");
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    assert!(selected(&s).is_empty(), "the stroke is not selected");
    color(&mut s, "#0000ff");
    s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
    let group = group_recorded_pair(&mut s);

    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    color(&mut s, "#ff0000");
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_eq!((objects(&s), selected(&s)), (1, vec![]));
    let art = s.doc().unwrap().doc.node(newest(&s)).unwrap();
    assert_eq!(art.appearance.fill_paint().color().map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
    assert!(art.appearance.stroke_paint().is_none());
    assert_eq!(s.paint.stroke.color().map(|c| c.to_hex()).as_deref(), Some("#0000ff"));
}

/// With two blobs selected and Merge Only with Selection on, a stroke merges at playback into the one
/// it merged into by hand.
#[test]
fn action_studio_preserves_the_merge_target_when_two_blobs_were_selected() {
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    let a = newest(&s);
    s.set_tool_option("mergeOnlySelection", &json!(true));
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 130.0);
    let b = newest(&s);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 104.0);
    assert_eq!(objects(&s), 2, "the last stroke merged into A");

    let group = group_recorded_pair(&mut s);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_eq!((objects(&s), selected(&s)), (3, vec![a]), "playback adds a copy of B and merges into A");
}

/// A command after a stroke, alone or as a step of a batch, links to it when it runs on it: on the
/// selection, or on the objects that `ids` or `id` names. One that changes only the paint for new art
/// does not.
#[test]
fn action_studio_links_a_command_to_the_stroke_it_ran_on() {
    let (_, seed) = seeded(true);
    for (command, params, on_stroke, linked) in [
        ("object.move", json!({"dx": 0, "dy": 60, "ids": [seed.0]}), true, false),
        ("command.batch", json!({"commands": [{"command": "object.move", "params": {"dx": 0, "dy": 60}}]}), true, true),
        ("command.batch", json!({"commands": [{"command": "object.move", "params": {"dx": 0, "dy": 60, "ids": [seed.0]}}]}), true, false),
        ("paint.setFill", json!({"color": "#ff0000", "defaultsOnly": true}), true, false),
        ("paint.setFill", json!({"color": "#ff0000", "id": seed.0}), true, false),
        ("paint.setFill", json!({"color": "#ff0000"}), false, false),
    ] {
        let (mut s, same_seed) = seeded(true);
        assert_eq!(same_seed, seed);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let picked = if on_stroke { newest(&s) } else { seed };
        s.execute("select.set", &json!({"ids": [picked.0]})).unwrap();
        s.execute(command, &params).unwrap();
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2);
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "{command} {params}, stroke picked: {on_stroke}");
    }
}

/// A batch links to the stroke when one of its steps runs on it: on the selection as the steps before left it, or by
/// `ids`. A step that only picks objects runs on none.
#[test]
fn action_studio_links_a_batch_by_the_objects_its_steps_run_on() {
    type Steps = fn(NodeId, NodeId) -> [serde_json::Value; 2];
    fn moved() -> serde_json::Value {
        json!({"command": "object.move", "params": {"dx": 40, "dy": 60}})
    }
    fn pick(command: &str, id: NodeId) -> serde_json::Value {
        json!({"command": command, "params": {"ids": [id.0]}})
    }
    let cases: [(&str, bool, bool, Steps); _] = [
        ("the seed moves, then the stroke is selected", false, false, |stroke, _| [moved(), pick("select.set", stroke)]),
        ("the seed moves, then the stroke is added", false, false, |stroke, _| [moved(), pick("select.add", stroke)]),
        ("the stroke is selected, then moves", false, true, |stroke, _| [pick("select.set", stroke), moved()]),
        ("the stroke is added, then both move", false, true, |stroke, _| [pick("select.add", stroke), moved()]),
        ("the stroke moves, then the seed is selected", true, true, |_, seed| [moved(), pick("select.set", seed)]),
        ("the seed is selected, then moves", true, false, |_, seed| [pick("select.set", seed), moved()]),
        ("the seed is added, then both move", true, true, |_, seed| [pick("select.add", seed), moved()]),
        ("no text is being edited to select, then the stroke moves", true, true, |_, _| {
            [json!({"command": "select.all", "params": {"editing": true}}), moved()]
        }),
        ("nothing is selected, then the stroke moves by its id", true, true, |stroke, _| {
            [json!({"command": "select.none", "params": {}}), json!({"command": "object.move", "params": {"dx": 40, "dy": 60, "ids": [stroke.0]}})]
        }),
        ("the selection is saved, then cleared", true, true, |_, _| {
            [json!({"command": "select.save", "params": {"name": "Stroke"}}), json!({"command": "select.none", "params": {}})]
        }),
        ("a pick of art that is gone is skipped, then the stroke moves", true, true, |_, _| {
            [json!({"command": "select.set", "params": {"ids": [999_999]}, "restoredSelection": true}), moved()]
        }),
    ];
    for (what, on_stroke, linked, steps) in cases {
        let (mut s, seed) = seeded(true);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        s.execute("select.set", &json!({"ids": [if on_stroke { stroke.0 } else { seed.0 }]})).unwrap();
        s.execute("command.batch", &json!({"commands": steps(stroke, seed)})).unwrap();
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{what}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "{what}");
    }
}

/// A batch that recalls a saved selection and then runs a step on it links to the stroke when that selection holds the
/// stroke as the step runs.
#[test]
fn action_studio_links_a_batch_by_the_saved_selection_it_recalls() {
    for (saves_stroke, saves_seed_again, linked) in [(true, false, true), (false, false, false), (true, true, false)] {
        let (mut s, seed) = seeded(true);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
        s.execute("select.set", &json!({"ids": [if saves_stroke { stroke.0 } else { seed.0 }]})).unwrap();
        s.execute("select.save", &json!({"name": "Kept"})).unwrap();
        s.execute("select.set", &json!({"ids": [stroke.0]})).unwrap();
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        let mut steps = if saves_seed_again {
            vec![json!({"command": "select.set", "params": {"ids": [seed.0]}}), json!({"command": "select.save", "params": {"name": "Kept"}})]
        } else {
            vec![json!({"command": "select.none", "params": {}})]
        };
        steps.push(json!({"command": "select.recall", "params": {"name": "Kept"}}));
        steps.push(json!({"command": "object.move", "params": {"dx": 40, "dy": 60}}));
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{steps:?}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "stroke saved: {saves_stroke}, {steps:?}");
    }
}

/// After `select.remove` or `select.toggle` in a batch, a step on the selection links to the stroke when the stroke is
/// still selected, by itself or in its group.
#[test]
fn action_studio_links_a_batch_by_what_a_removal_leaves_selected() {
    #[derive(Clone, Copy)]
    enum Pick {
        Stroke,
        Group,
        Seed,
    }
    use Pick::{Group, Seed, Stroke};
    let cases: &[(&[Pick], &str, &[Pick], bool)] = &[
        (&[Stroke, Seed], "select.remove", &[Stroke], false),
        (&[Stroke, Seed], "select.remove", &[Seed], true),
        (&[Group, Seed], "select.remove", &[Stroke], false),
        (&[Stroke, Seed], "select.remove", &[Group], true),
        (&[Group, Stroke, Seed], "select.remove", &[Group], true),
        (&[Stroke, Seed], "select.toggle", &[Stroke], false),
        (&[Stroke, Seed], "select.toggle", &[Stroke, Stroke], true),
        (&[Stroke, Seed], "select.toggle", &[Seed], true),
        (&[Group, Seed], "select.toggle", &[Group], false),
        (&[Seed], "select.toggle", &[Stroke], true),
    ];
    for &(picked, command, named, linked) in cases {
        let (mut s, seed) = seeded(true);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
        let group = s.execute("object.group", &json!({"ids": [stroke.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        let ids = |picks: &[Pick]| -> Vec<u64> {
            let id = |pick: &Pick| match pick {
                Stroke => stroke.0,
                Group => group,
                Seed => seed.0,
            };
            picks.iter().map(id).collect()
        };
        let steps = json!([
            {"command": "select.set", "params": {"ids": ids(picked)}},
            {"command": command, "params": {"ids": ids(named)}},
            {"command": "object.move", "params": {"dx": 40, "dy": 60}},
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{steps}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "group {group}, stroke {}: {steps}", stroke.0);
    }
}

/// A batch follows the objects that `select.remove` or a toggle of anchors leaves when it opens a group, and a Blob
/// Brush step that merges only with the selection links to the stroke when the stroke alone is left.
#[test]
fn action_studio_links_a_batch_by_what_an_opened_group_leaves_selected() {
    #[derive(Clone, Copy)]
    enum Pick {
        Stroke,
        /// In the stroke's group.
        Sibling,
        Group,
        /// In the other group, with the seed.
        Third,
        OtherGroup,
        Seed,
    }
    use Pick::{Group, OtherGroup, Seed, Sibling, Stroke, Third};
    type Picks<'a> = &'a [(&'a str, &'a [Pick])];
    let cases: &[(Picks<'_>, bool, bool)] = &[
        // The steps that pick, whether a move after them links, and whether a merge does.
        (&[("select.set", &[Group]), ("select.remove", &[Sibling]), ("select.remove", &[Group])], true, true),
        (&[("select.set", &[Group]), ("select.remove", &[Sibling, Group])], true, true),
        (&[("select.set", &[Group]), ("select.remove", &[Stroke]), ("select.remove", &[Group])], false, false),
        // A toggle of the sibling's anchors opens the group too, and leaves the sibling partly selected.
        (&[("select.set", &[Group]), ("select.anchors", &[Sibling]), ("select.remove", &[Group])], true, false),
        (&[("select.set", &[Group, Seed]), ("select.remove", &[Sibling]), ("select.toggle", &[Stroke])], false, false),
        (&[("select.set", &[Stroke, Seed]), ("select.remove", &[Seed])], true, true),
        (&[("select.set", &[Stroke, Seed]), ("select.toggle", &[Seed])], true, true),
        (&[("select.set", &[Stroke, Seed, Sibling]), ("select.remove", &[Seed])], true, false),
        // The third object stays selected when the seed's group opens.
        (&[("select.set", &[Stroke, OtherGroup]), ("select.remove", &[Seed]), ("select.remove", &[OtherGroup])], true, false),
        (&[("select.set", &[Stroke, OtherGroup, Seed]), ("select.remove", &[Seed]), ("select.remove", &[OtherGroup])], true, false),
        // The sibling's copy, made in the same group, stays selected with the stroke.
        (&[("object.move", &[Sibling]), ("select.set", &[Group]), ("select.remove", &[Sibling])], true, false),
        // A copy may be selected in place of the objects picked before it.
        (&[("select.set", &[Stroke, Seed]), ("object.move", &[Seed]), ("select.add", &[Stroke]), ("select.remove", &[Seed])], true, false),
        (&[("select.all", &[]), ("select.remove", &[Third]), ("select.add", &[Stroke])], true, false),
    ];
    for &(picks, moves, merges) in cases {
        for (step, linked) in [
            (json!({"command": "object.move", "params": {"dx": 40, "dy": 60}}), moves),
            (json!({"command": "path.blob", "params": {"points": [[120, 500], [220, 510]], "size": 10, "mergeOnlySelection": true}}), merges),
        ] {
            let (mut s, seed) = seeded(true);
            s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
            let [sibling, third] = [300.0, 400.0].map(|y| {
                stroke_with(&mut s, "blobBrush", false, y);
                newest(&s)
            });
            assert_ne!(sibling, third);
            s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
            stroke_with(&mut s, "blobBrush", false, 100.0);
            let stroke = newest(&s);
            s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
            let [group, other_group] = [[stroke.0, sibling.0], [seed.0, third.0]]
                .map(|ids| s.execute("object.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap());
            s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
            let id = |pick: &Pick| match pick {
                Stroke => stroke.0,
                Sibling => sibling.0,
                Group => group,
                Third => third.0,
                OtherGroup => other_group,
                Seed => seed.0,
            };
            let mut steps: Vec<_> = picks
                .iter()
                .map(|&(command, picked)| {
                    let ids: Vec<u64> = picked.iter().map(id).collect();
                    let params = match command {
                        "select.all" => json!({}),
                        "object.move" => json!({"ids": ids, "dx": 0, "dy": 50, "copy": true}),
                        "select.anchors" => json!({"id": ids[0], "anchors": [[0, 0]], "mode": "toggle"}),
                        _ => json!({"ids": ids}),
                    };
                    json!({"command": command, "params": params})
                })
                .collect();
            steps.push(step);
            s.execute("command.batch", &json!({"commands": steps})).unwrap();
            let live = &s.doc().unwrap().action_studio;
            assert_eq!(live.nodes.len(), 2, "{steps:?}");
            let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
            assert_eq!(link, linked.then(|| live.nodes[0].id()), "group {group}, stroke {}: {steps:?}", stroke.0);
        }
    }
}

/// A batch follows the anchors and segments that its steps pick: an object left without any is no longer selected, and
/// one that keeps some is.
#[test]
fn action_studio_links_a_batch_by_what_picks_of_anchors_and_segments_leave_selected() {
    #[derive(Clone, Copy, Debug)]
    enum Pick {
        Set(&'static [Of]),
        Add(Of),
        /// The command, the mode, and whether it names all the anchors or only the first anchor or segment.
        Parts(&'static str, &'static str, Of, bool),
        /// Anchors in mode set, with none named.
        NoAnchors(Of),
        /// Anchors in mode add, with none named.
        AddNone(Of),
        /// The first anchor, in the replace mode of `select.anchorsMany`.
        First(Of),
        /// Moves the object by its id, which selects it alone.
        Move(Of),
        /// Fills the object by its id, which leaves the selection as it is.
        Paint(Of),
        /// Adds an anchor to the path, which leaves the selection as it is when the path is selected.
        Insert(Of),
    }
    #[derive(Clone, Copy, Debug)]
    enum Of {
        Stroke,
        /// In the stroke's group.
        Sibling,
        Group,
        /// In no group.
        Seed,
    }
    use Of::{Group, Seed, Sibling, Stroke};
    use Pick::{Add, AddNone, First, Insert, Move, NoAnchors, Paint, Parts, Set};
    const ANCHORS: &str = "select.anchors";
    const SEGMENTS: &str = "select.segments";
    // What is picked before the batch, the steps that pick, whether a move after them links, and whether a merge does.
    let cases: &[(&[Pick], &[Pick], bool, bool)] = &[
        // All the anchors of the sibling or of the stroke, which is selected whole in the opened group.
        (&[], &[Set(&[Group]), Parts(ANCHORS, "toggle", Sibling, true)], true, true),
        (&[], &[Set(&[Group]), Parts(ANCHORS, "toggle", Stroke, true)], false, false),
        (&[], &[Set(&[Stroke, Seed]), Parts(ANCHORS, "toggle", Stroke, true)], false, false),
        // One anchor twice leaves the sibling with all of them.
        (&[], &[Set(&[Group]), Parts(ANCHORS, "toggle", Sibling, false), Parts(ANCHORS, "toggle", Sibling, false)], true, false),
        // An object in no group that is selected whole beside others starts from none of its anchors.
        (&[], &[Set(&[Stroke, Seed]), Parts(ANCHORS, "toggle", Seed, true)], true, false),
        (&[], &[Set(&[Stroke, Seed]), Parts(ANCHORS, "toggle", Seed, true), Parts(ANCHORS, "toggle", Seed, true)], true, true),
        // Alone, it starts from all of them.
        (&[], &[Set(&[Seed]), Parts(ANCHORS, "toggle", Seed, true), Add(Stroke)], true, true),
        // The sibling, or nothing, is selected before the batch.
        (&[Set(&[Sibling])], &[Add(Stroke)], true, false),
        (&[NoAnchors(Seed)], &[Add(Stroke)], true, true),
        // Anchors picked before the batch.
        (&[Parts(ANCHORS, "set", Sibling, false)], &[Add(Stroke), Parts(ANCHORS, "toggle", Sibling, false)], true, true),
        (&[Parts(ANCHORS, "set", Sibling, true)], &[Add(Stroke), Parts(ANCHORS, "toggle", Sibling, false)], true, false),
        (&[Parts(SEGMENTS, "set", Sibling, false)], &[Add(Stroke), Parts(SEGMENTS, "toggle", Sibling, false)], true, true),
        // The ends of a segment are not selected anchors, so a toggle of one of them selects it alone, and another one
        // leaves nothing.
        (&[], &[Set(&[Stroke]), Parts(SEGMENTS, "add", Sibling, false), Parts(ANCHORS, "toggle", Sibling, false)], true, false),
        (
            &[Parts(SEGMENTS, "set", Sibling, false)],
            &[Add(Stroke), Parts(ANCHORS, "toggle", Sibling, false), Parts(ANCHORS, "toggle", Sibling, false)],
            true,
            true,
        ),
        (&[], &[Set(&[Seed]), Parts(SEGMENTS, "add", Stroke, false), Parts(SEGMENTS, "toggle", Stroke, false)], false, false),
        (&[], &[Set(&[Seed]), Parts(SEGMENTS, "add", Stroke, false), Parts(SEGMENTS, "add", Stroke, false)], true, false),
        (&[], &[Set(&[Stroke]), NoAnchors(Stroke), Add(Seed)], false, false),
        // After an edit of another object, a path selected whole still starts from all its anchors.
        (&[], &[Move(Seed), Set(&[Stroke]), Parts(ANCHORS, "toggle", Stroke, false), Parts(ANCHORS, "toggle", Stroke, false)], true, true),
        // The path keeps an anchor that the toggle does not name: all but the first, and the one that a step added.
        (&[], &[Set(&[Stroke]), First(Stroke), Parts(ANCHORS, "toggle", Stroke, true)], true, true),
        (&[], &[Insert(Sibling), Set(&[Stroke, Sibling]), Parts(ANCHORS, "toggle", Sibling, true)], true, false),
        // The picked anchors stay picked after an edit.
        (&[], &[Set(&[Seed]), Parts(ANCHORS, "add", Stroke, false), Insert(Seed), Parts(ANCHORS, "toggle", Stroke, false)], false, false),
        // A move of another object by its id leaves that object selected in place of the stroke and its anchors.
        (&[], &[Set(&[Stroke]), Move(Seed)], false, false),
        (&[], &[Set(&[Seed]), Parts(ANCHORS, "add", Stroke, false), Move(Sibling), Parts(ANCHORS, "toggle", Stroke, false)], true, false),
        (&[Set(&[Stroke])], &[Move(Seed), AddNone(Stroke)], false, false),
        // An addition to a path that is selected alone starts from all its anchors, also after an edit of another object
        // and when it names none. A group has no anchors of its own, so it is no longer selected.
        (&[Set(&[Stroke])], &[Paint(Seed), AddNone(Stroke)], true, true),
        (&[Set(&[Stroke])], &[Paint(Seed), Parts(ANCHORS, "add", Stroke, false), Parts(ANCHORS, "toggle", Stroke, false)], true, true),
        (&[Set(&[Group])], &[Paint(Seed), AddNone(Group), Add(Seed)], false, false),
        // Beside another object, a path starts from none of its anchors.
        (&[Set(&[Stroke, Seed])], &[Paint(Seed), AddNone(Stroke)], false, false),
    ];
    for &(before, picks, moves, merges) in cases {
        for (step, linked) in [
            (json!({"command": "object.move", "params": {"dx": 40, "dy": 60}}), moves),
            (json!({"command": "path.blob", "params": {"points": [[120, 500], [220, 510]], "size": 10, "mergeOnlySelection": true}}), merges),
        ] {
            let (mut s, seed) = seeded(true);
            s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
            stroke_with(&mut s, "blobBrush", false, 300.0);
            let sibling = newest(&s);
            s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
            stroke_with(&mut s, "blobBrush", false, 100.0);
            let stroke = newest(&s);
            s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
            let group = s.execute("object.group", &json!({"ids": [stroke.0, sibling.0]})).unwrap()["id"].as_u64().unwrap();
            let id = |of: Of| match of {
                Stroke => stroke.0,
                Sibling => sibling.0,
                Group => group,
                Seed => seed.0,
            };
            let doc = s.doc().unwrap().doc.clone();
            let anchors = |of: Of| -> Vec<(usize, usize)> {
                let path = doc.node(vectorcraft_doc::NodeId(id(of))).and_then(|n| n.path_data()).unwrap();
                path.anchors().map(|(subpath, anchor, _)| (subpath, anchor)).collect()
            };
            let command = |pick: &Pick| match *pick {
                Set(picked) => ("select.set", json!({"ids": picked.iter().map(|of| id(*of)).collect::<Vec<_>>()})),
                Add(of) => ("select.add", json!({"ids": [id(of)]})),
                Parts(command, mode, of, all) => {
                    let refs = if all { anchors(of) } else { vec![(0, 0)] };
                    let key = if command == ANCHORS { "anchors" } else { "segments" };
                    (command, json!({"id": id(of), key: refs, "mode": mode}))
                }
                NoAnchors(of) => (ANCHORS, json!({"id": id(of), "anchors": []})),
                AddNone(of) => (ANCHORS, json!({"id": id(of), "anchors": [], "mode": "add"})),
                First(of) => ("select.anchorsMany", json!({"items": [{"id": id(of), "anchors": [[0, 0]]}], "mode": "replace"})),
                Move(of) => ("object.move", json!({"ids": [id(of)], "dx": 0, "dy": 50})),
                Paint(of) => ("paint.setFill", json!({"id": id(of), "color": "#ff0000"})),
                Insert(of) => ("path.insertAnchor", json!({"id": id(of), "subpath": 0, "segment": 0, "t": 0.5})),
            };
            for (command, params) in before.iter().map(command) {
                s.execute(command, &params).unwrap();
            }
            s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
            let mut steps: Vec<_> = picks.iter().map(command).map(|(command, params)| json!({"command": command, "params": params})).collect();
            steps.push(step);
            s.execute("command.batch", &json!({"commands": steps})).unwrap();
            let live = &s.doc().unwrap().action_studio;
            assert_eq!(live.nodes.len(), 2, "{before:?}, {picks:?}");
            let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
            assert_eq!(link, linked.then(|| live.nodes[0].id()), "{before:?}, {picks:?}, {}", steps[steps.len() - 1]);
            if steps[steps.len() - 1]["command"] == "object.move" {
                let selection = &s.doc().unwrap().selection;
                let alone = selection.objects == [stroke];
                assert_eq!((selection.contains(stroke), alone), (moves, merges), "{before:?}, {picks:?}: what is selected");
            }
        }
    }
}

/// `select.remove` does not open a group with selected anchors, so a batch that then takes the group out leaves
/// nothing of the stroke selected.
#[test]
fn action_studio_does_not_open_a_partly_selected_group() {
    // Whether the anchors are selected before the batch, what a step adds as a whole after that, and the link.
    let cases =
        [(true, "none", false), (false, "none", false), (true, "group", true), (false, "group", true), (true, "outer", true), (false, "outer", true)];
    for (picks_before, whole, linked) in cases {
        let (mut s, seed) = seeded(true);
        s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 300.0);
        let sibling = newest(&s);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
        let group = s.execute("object.group", &json!({"ids": [stroke.0, sibling.0]})).unwrap()["id"].as_u64().unwrap();
        let outer = s.execute("object.group", &json!({"ids": [group]})).unwrap()["id"].as_u64().unwrap();
        assert_ne!(outer, group);
        let anchors = json!({"id": group, "anchors": [[0, 0]]});
        let mut steps = Vec::new();
        if picks_before {
            s.execute("select.anchors", &anchors).unwrap();
        } else {
            steps.push(json!({"command": "select.anchors", "params": anchors}));
        }
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        let added = if whole == "outer" { outer } else { group };
        steps.push(json!({"command": "select.add", "params": {"ids": [added, seed.0], "whole": whole != "none"}}));
        if whole == "outer" {
            // The group in it stays selected.
            steps.push(json!({"command": "select.toggle", "params": {"id": outer}}));
        }
        steps.extend([
            json!({"command": "select.remove", "params": {"id": sibling.0}}),
            json!({"command": "select.remove", "params": {"id": group}}),
            json!({"command": "object.move", "params": {"dx": 40, "dy": 60}}),
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!((selection.contains(stroke), selection.contains(seed)), (linked, true), "{steps:?}");
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{steps:?}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "group {group}, stroke {}: {steps:?}", stroke.0);
    }
}

/// Selecting anchors starts a new selection unless the step adds to it, so a step after it runs on the stroke only when
/// its own anchors were picked or it stayed selected.
#[test]
fn action_studio_links_a_batch_by_the_anchors_it_selects() {
    for (of_stroke, mode, linked) in [(false, None, false), (false, Some("add"), true), (true, None, true), (true, Some("set"), true)] {
        let (mut s, seed) = seeded(true);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        let picked = if of_stroke { stroke } else { seed };
        let mut anchors = json!({"id": picked.0, "anchors": [[0, 0]]});
        if let Some(mode) = mode {
            anchors["mode"] = json!(mode);
        }
        let steps = json!([
            {"command": "select.set", "params": {"ids": [stroke.0]}},
            {"command": "select.anchors", "params": anchors},
            {"command": "object.move", "params": {"dx": 40, "dy": 60}},
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{steps}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "{steps}");
    }
}

/// After `select.all`, also one that a saved selection brings back, and after a step that selects the art it draws,
/// pastes or copies, an addition of no anchors takes the stroke out of a selection that has other objects, so a move of
/// those does not run on the stroke. After a step that selects nothing new, the stroke is added alone and keeps all its
/// anchors, so the move runs on it.
#[test]
fn action_studio_links_a_batch_that_adds_no_anchors_by_what_else_is_selected() {
    let (_, seed) = seeded(true);
    let step = |command: &str, params: Value| json!({"command": command, "params": params});
    let all = step("select.all", json!({}));
    let save = step("select.save", json!({"name": "Everything"}));
    let recall = step("select.recall", json!({"name": "Everything"}));
    let none = step("select.none", json!({}));
    let set = step("select.set", json!({"ids": [seed.0]}));
    let remove = step("select.remove", json!({"ids": [seed.0]}));
    let shape = step("shape.rectangle", json!({"x": 300, "y": 300, "width": 40, "height": 30}));
    let unselected_shape = step("shape.rectangle", json!({"x": 300, "y": 300, "width": 40, "height": 30, "select": false}));
    let duplicate = step("edit.duplicate", json!({"ids": [seed.0]}));
    let transform = |copy: bool| step("object.transform", json!({"ids": [seed.0], "matrix": [1, 0, 0, 1, 10, 0], "copy": copy}));
    let paste = step("edit.paste", json!({}));
    let blob = step("path.blob", json!({"points": [[120, 600], [220, 610]], "size": 10, "merge": false}));
    let kept_blob = step("path.blob", json!({"points": [[120, 600], [220, 610]], "size": 10, "merge": false, "keepSelected": true}));
    for (mut steps, linked) in [
        (vec![set.clone(), kept_blob, remove.clone()], false),
        (vec![set.clone(), blob, remove.clone()], true),
        (vec![all.clone()], false),
        (vec![all, save, recall], false),
        (vec![none.clone(), shape.clone()], false),
        (vec![set.clone(), shape, remove.clone()], false),
        (vec![none.clone(), duplicate], false),
        (vec![none.clone(), transform(true)], false),
        (vec![set.clone(), paste, remove.clone()], false),
        (vec![set, unselected_shape, remove], true),
        (vec![none, transform(false)], true),
    ] {
        let (mut s, same_seed) = seeded(true);
        assert_eq!(same_seed, seed);
        s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        steps.extend([
            json!({"command": "select.add", "params": {"ids": [stroke.0]}}),
            json!({"command": "select.anchors", "params": {"id": stroke.0, "anchors": [], "mode": "add"}}),
            json!({"command": "object.move", "params": {"dx": 40, "dy": 60}}),
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!((selection.contains(stroke), selection.objects.is_empty()), (linked, false), "{steps:?}");
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{steps:?}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "{steps:?}");
    }
}

/// A copy of another object is selected in place of the stroke, so a move after it does not run on the stroke. A
/// transform that makes no copy leaves the stroke selected.
#[test]
fn action_studio_does_not_link_a_move_of_a_copy_that_replaces_the_picked_stroke() {
    let (_, seed) = seeded(true);
    for (ids, copy, linked) in [(vec![seed.0], true, false), (vec![seed.0], false, true), (vec![], true, true)] {
        let (mut s, same_seed) = seeded(true);
        assert_eq!(same_seed, seed);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        stroke_with(&mut s, "blobBrush", false, 100.0);
        let stroke = newest(&s);
        let steps = json!([
            {"command": "select.set", "params": {"ids": [stroke.0]}},
            {"command": "object.transform", "params": {"ids": ids, "matrix": [1, 0, 0, 1, 10, 0], "copy": copy}},
            {"command": "object.move", "params": {"dx": 40, "dy": 60}},
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(s.doc().unwrap().selection.contains(stroke), linked, "{steps}");
        let live = &s.doc().unwrap().action_studio;
        assert_eq!(live.nodes.len(), 2, "{steps}");
        let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
        assert_eq!(link, linked.then(|| live.nodes[0].id()), "{steps}");
    }
}

/// A Blob Brush step that merges only with the selection does not link its batch to the stroke when a step before it
/// picked the stroke with other objects: it may merge with one of those.
#[test]
fn action_studio_does_not_link_a_merge_with_other_objects_a_batch_picks() {
    type Steps<'a> = &'a dyn Fn(&[u64]) -> Vec<serde_json::Value>;
    let recall = |_: &[u64]| vec![json!({"command": "select.recall", "params": {"name": "Kept"}})];
    let set = |ids: &[u64]| vec![json!({"command": "select.set", "params": {"ids": ids}})];
    // The objects are added to the stroke selected before the batch, or to nothing. Playback starts with the stroke
    // selected and adds them again.
    let add = |ids: &[u64]| vec![json!({"command": "select.add", "params": {"ids": ids}})];
    // A step before that draws another blob, which is not selected.
    let draw_and_add = |ids: &[u64]| {
        let blob = json!({"points": [[120, 600], [220, 610]], "size": 10, "merge": false, "keepSelected": false});
        vec![json!({"command": "path.blob", "params": blob}), json!({"command": "select.add", "params": {"ids": ids}})]
    };
    // The steps, whether the stroke is selected before them, and whether they link when they pick another object too.
    let picks: [(&str, Steps<'_>, bool, bool); _] = [
        ("select.recall", &recall, true, false),
        ("select.set", &set, true, false),
        ("select.add", &add, true, true),
        ("select.add to nothing", &add, false, true),
        ("a blob, then select.add to nothing", &draw_and_add, false, true),
    ];
    for (what, steps, on_stroke, links_with_others) in picks {
        for with_others in [false, true] {
            let (mut s, _) = seeded(true);
            s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
            stroke_with(&mut s, "blobBrush", false, 300.0);
            let other = newest(&s);
            s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
            stroke_with(&mut s, "blobBrush", false, 100.0);
            let stroke = newest(&s);
            assert_ne!(stroke, other);
            let kept = if with_others { vec![stroke.0, other.0] } else { vec![stroke.0] };
            s.execute("actionStudio.setRecording", &json!({"paused": true})).unwrap();
            s.execute("select.set", &json!({"ids": kept})).unwrap();
            s.execute("select.save", &json!({"name": "Kept"})).unwrap();
            s.execute("select.none", &json!({})).unwrap();
            if on_stroke {
                s.execute("select.set", &json!({"ids": [stroke.0]})).unwrap();
            }
            s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
            let mut steps = steps(&kept);
            steps.push(json!({"command": "path.blob", "params": {"points": [[120, 300], [220, 310]], "size": 10, "mergeOnlySelection": true}}));
            s.execute("command.batch", &json!({"commands": steps})).unwrap();
            let live = &s.doc().unwrap().action_studio;
            assert_eq!(live.nodes.len(), 2, "{what}");
            let link = live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke;
            let linked = !with_others || links_with_others;
            assert_eq!(link, linked.then(|| live.nodes[0].id()), "{what}, with others: {with_others}");
        }
    }
}

/// `ids` that name the stroke link a command to it while another object is selected.
#[test]
fn action_studio_links_a_command_given_the_stroke_by_id() {
    let (mut s, _) = seeded(true);
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    let drawn = newest(&s);
    s.execute("object.move", &json!({"dx": 0, "dy": 60, "ids": [drawn.0]})).unwrap();
    let live = &s.doc().unwrap().action_studio;
    assert_eq!(live.find_entry(live.nodes[1].id()).unwrap().ran_on_stroke, Some(live.nodes[0].id()));
}

/// A stroke drawn and cleared in one undo group is cleared at playback too.
#[test]
fn action_studio_plays_a_clear_of_the_stroke_in_the_same_undo_group() {
    let mut s = new_doc();
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({"label": "Draw and clear"})).unwrap();
    stroke_with(&mut s, "blobBrush", false, 100.0);
    s.execute("select.set", &json!({"ids": [newest(&s).0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!(objects(&s), 0);

    let group = group_recorded_pair(&mut s);
    s.execute("actionStudio.play", &json!({"id": group})).unwrap();
    assert_eq!(objects(&s), 0, "playback clears its own stroke");
}

/// A drag that a batch ends before its release is recorded as a released one is.
#[test]
fn action_studio_records_a_drag_ended_by_a_batch_selecting_its_art() {
    let (mut s, _) = seeded(false);
    s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    s.select_tool("rectangle", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 100.0, 100.0), (PointerKind::Drag, 200.0, 180.0)]);
    s.execute("command.batch", &json!({"commands": [{"command": "paint.setFill", "params": {"color": "#c03020"}}]})).unwrap();
    let list = s.execute("actionStudio.list", &json!({})).unwrap();
    let drawing = &list["actionStudio"]["nodes"][0];
    assert_eq!(drawing["command"], "shape.rectangle");
    assert_eq!(drawing["params"].as_object().unwrap().get("select"), None);
}

#[test]
fn releasing_a_rectangle_drag_keeps_a_command_run_on_its_preview() {
    for select_new in [true, false] {
        let (mut s, seed) = seeded(select_new);
        let undo = undo_steps(&s);
        let start = s.journal.len();
        let drawn = rectangle_drag_in_a_panel_preview(&mut s);
        assert_ne!(drawn, seed);
        let before = bounds(&s, drawn);
        s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 30, 0]})).unwrap();
        let moved = bounds(&s, drawn);
        assert!((moved.x0 - before.x0 - 30.0).abs() < 1e-6);
        gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
        let expected = [if select_new { drawn } else { seed }];
        assert_eq!(bounds(&s, newest(&s)), moved, "select new: {select_new}");
        assert_eq!(selected(&s), expected);
        assert_eq!(undo_steps(&s), undo + 1);
        assert!(!s.in_interaction());
        let fill = s.paint.fill.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((objects(&s), selected(&s)), (1, vec![seed]));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(selected(&s), expected);
        assert_eq!(bounds(&s, drawn), moved);

        let (mut replay, _) = seeded(select_new);
        let (cmd, params) = s.journal.get(start).unwrap();
        replay.replay(cmd, params).unwrap();
        assert_eq!(selected(&replay), expected);
        assert_eq!(bounds(&replay, drawn), moved);
        assert_eq!(replay.paint.fill, fill);
    }
}

#[test]
fn releasing_a_rectangle_drag_keeps_an_explicit_pick_of_its_preview() {
    let (mut s, _) = seeded(false);
    let start = s.journal.len();
    let drawn = rectangle_drag_in_a_panel_preview(&mut s);
    let before = s.doc().unwrap().selection.clone();
    assert_eq!(before.objects, [drawn]);
    s.execute("select.set", &json!({"ids": [drawn.0]})).unwrap();
    assert_eq!(s.doc().unwrap().selection, before);
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(selected(&s), [drawn]);

    let (mut replay, _) = seeded(false);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(selected(&replay), [drawn]);
}

#[test]
fn releasing_a_rectangle_drag_leaves_hidden_or_locked_opening_art_unselected() {
    for (ancestor, locked) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut s, seed) = seeded(false);
        let layer = s.doc().unwrap().active_layer.unwrap();
        let group = NodeId(s.execute("object.group", &json!({"ids": [seed.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
        s.execute("layer.target", &json!({"id": layer.0, "preserveSelection": true})).unwrap();
        let drawn = rectangle_drag_in_a_panel_preview(&mut s);
        let id = if ancestor { group } else { seed };
        let props = if locked { json!({"id": id.0, "locked": true}) } else { json!({"id": id.0, "visible": false}) };
        s.execute("layer.setProps", &props).unwrap();
        assert_eq!(selected(&s), [drawn]);
        gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
        assert!(selected(&s).is_empty(), "{props}");
        assert_eq!(s.doc().unwrap().selection.target, Some(layer));
    }
}

#[test]
fn replay_of_a_rectangle_drag_keeps_anchor_picks_on_an_object_target() {
    let (mut s, seed) = seeded(false);
    s.execute("layer.target", &json!({"id": seed.0})).unwrap();
    s.execute("select.anchorsMany", &json!({"items": [{"id": seed.0, "anchors": [[0, 0]]}], "mode": "replace"})).unwrap();
    let opening = s.doc().unwrap().selection.clone();
    assert_eq!(opening.target, Some(seed));
    assert_eq!(opening.anchors[&seed], std::collections::BTreeSet::from([(0, 0)]));

    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(s.doc().unwrap().selection, opening);

    let (mut replay, _) = seeded(false);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.doc().unwrap().selection, opening);
}

#[test]
fn replay_of_a_rectangle_drag_drops_ineligible_opening_objects_and_points() {
    let setup = || {
        let (mut s, seed) = seeded(false);
        let group = s.execute("object.group", &json!({"ids": [seed.0]})).unwrap()["id"].as_u64().unwrap();
        (s, seed, group)
    };
    for points in [
        None,
        Some(("select.anchors", json!({"anchors": [[0, 0], [0, 1], [0, 2], [0, 3]]}))),
        Some(("select.anchors", json!({"anchors": [[0, 0], [0, 1]]}))),
        Some(("select.segments", json!({"segments": [[0, 0]]}))),
    ] {
        let (mut s, seed, _) = setup();
        s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
        if let Some((cmd, mut params)) = points {
            params["id"] = json!(seed.0);
            s.execute(cmd, &params).unwrap();
        }
        let opening = s.doc().unwrap().selection.clone();
        let start = s.journal.len();
        rectangle_drag_in_a_panel_preview(&mut s);
        s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
        let released = &s.doc().unwrap().selection;
        assert_eq!(released.objects, [seed]);
        assert_eq!(released.anchors, opening.anchors);
        assert_eq!(released.segments, opening.segments);
        let (cmd, params) = s.journal.get(start).unwrap();
        let (mut replay, _, _) = setup();
        replay.replay(cmd, params).unwrap();
        assert_eq!(&replay.doc().unwrap().selection, released);

        for lock_ancestor in [false, true] {
            let (mut replay, seed, group) = setup();
            let props = if lock_ancestor { json!({"id": group, "locked": true}) } else { json!({"id": seed.0, "visible": false}) };
            replay.execute("layer.setProps", &props).unwrap();
            replay.replay(cmd, params).unwrap();
            let selection = &replay.doc().unwrap().selection;
            assert!(selection.objects.is_empty(), "{props}: {selection:?}");
            assert!(selection.anchors.is_empty() && selection.segments.is_empty());
        }
    }
}

#[test]
fn replay_of_a_rectangle_drag_preserves_layers_when_the_last_pick_is_filtered() {
    let setup = || {
        let (mut s, first) = seeded(false);
        let parent = s.doc().unwrap().active_layer.unwrap();
        let layer = s.execute("layer.newSublayer", &json!({"parent": parent.0})).unwrap()["id"].as_u64().unwrap();
        s.execute("layer.setCurrent", &json!({"id": layer})).unwrap();
        let last = s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [first.0, last]})).unwrap();
        s.execute("layer.highlight", &json!({"ids": [parent.0, layer]})).unwrap();
        (s, first, NodeId(last))
    };
    let (mut s, first, last) = setup();
    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(selected(&s), [first, last]);
    let (cmd, params) = s.journal.get(start).unwrap();

    for props in [None, Some(json!({"id": last.0, "visible": false})), Some(json!({"id": last.0, "locked": true}))] {
        let (mut replay, _, _) = setup();
        let expected = if let Some(props) = props {
            replay.execute("layer.setProps", &props).unwrap();
            vec![first]
        } else {
            vec![first, last]
        };
        let st = replay.doc().unwrap();
        let (layer, rows) = (st.active_layer, st.highlighted_rows());
        assert_eq!(rows.len(), 2);
        replay.replay(cmd, params).unwrap();
        let st = replay.doc().unwrap();
        assert_eq!(st.selection.objects, expected);
        assert_eq!(st.highlighted_rows(), rows);
        assert_eq!(st.active_layer, layer);
    }
}

#[test]
fn replay_of_a_rectangle_drag_restores_surviving_objects_and_anchors_after_deletion() {
    let setup = || {
        let (mut s, first) = seeded(false);
        let last = s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap();
        let items = json!([{"id": first.0, "anchors": [[0, 0]]}, {"id": last, "anchors": [[0, 1]]}]);
        s.execute("select.anchorsMany", &json!({"items": items})).unwrap();
        (s, first, last, items)
    };
    let (mut s, first, last, items) = setup();
    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    let (cmd, params) = s.journal.get(start).unwrap();

    let (mut replay, _, _, _) = setup();
    replay.execute("edit.clear", &json!({"ids": [last]})).unwrap();
    assert!(replay.execute("select.set", &json!({"ids": [first.0, last]})).is_err());
    assert!(replay.execute("select.anchorsMany", &json!({"items": items})).is_err());
    replay.replay(cmd, params).unwrap();
    let selection = &replay.doc().unwrap().selection;
    assert_eq!(selection.objects, [first]);
    assert_eq!(selection.anchors.len(), 1);
    assert_eq!(selection.anchors.get(&first), s.doc().unwrap().selection.anchors.get(&first));
    assert!(selection.anchors.contains_key(&first));
}

#[test]
fn replay_of_a_rectangle_drag_clears_selection_after_all_opening_objects_are_deleted() {
    let (mut s, seed) = seeded(false);
    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(selected(&s), [seed]);

    let (mut replay, _) = seeded(true);
    replay.execute("edit.clear", &json!({"ids": [seed.0]})).unwrap();
    let (cmd, params) = s.journal.get(start).unwrap();
    replay.replay(cmd, params).unwrap();
    assert_eq!(objects(&replay), 1);
    assert!(selected(&replay).is_empty());
}

#[test]
fn replay_of_a_rectangle_drag_only_restores_recorded_polygon_anchors() {
    let setup = |sides| {
        let mut s = new_doc();
        s.prefs.select_newly_drawn_objects = false;
        let polygon = s.execute("shape.polygon", &json!({"cx": 40, "cy": 40, "radius": 15, "sides": sides})).unwrap()["id"].as_u64().unwrap();
        (s, NodeId(polygon))
    };
    for (command, refs) in [
        ("select.anchors", json!({"anchors": [[0, 1]]})),
        ("select.anchors", json!({"anchors": [[0, 0], [0, 1], [0, 2]]})),
        ("select.segments", json!({"segments": [[0, 2]]})),
    ] {
        let (mut s, polygon) = setup(3);
        let mut picks = refs.clone();
        picks["id"] = json!(polygon.0);
        s.execute(command, &picks).unwrap();
        let opening = s.doc().unwrap().selection.clone();
        let start = s.journal.len();
        rectangle_drag_in_a_panel_preview(&mut s);
        s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
        let released = &s.doc().unwrap().selection;
        assert_eq!(released.objects, [polygon]);
        assert_eq!(released.anchors, opening.anchors);
        assert_eq!(released.segments, opening.segments);
        let (cmd, params) = s.journal.get(start).unwrap();

        for sides in [3, 4] {
            let (mut replay, _) = setup(sides);
            replay.replay(cmd, params).unwrap();
            let selection = &replay.doc().unwrap().selection;
            if sides == 4 && command == "select.segments" {
                assert!(selection.objects.is_empty(), "the former closing segment has a new endpoint");
                assert!(selection.anchors.is_empty() && selection.segments.is_empty());
            } else {
                assert_eq!(selection.objects, [polygon]);
                assert_eq!(selection.anchors, opening.anchors, "{sides} sides, recorded {refs}");
                assert_eq!(selection.segments, opening.segments);
            }
        }
    }
}

/// A segment restored on a changed path must still join the anchors it joined when recorded,
/// even when an independently picked anchor covers its new endpoint.
#[test]
fn replay_of_a_rectangle_drag_drops_a_segment_whose_endpoints_changed() {
    let setup = |sides| {
        let mut s = new_doc();
        s.prefs.select_newly_drawn_objects = false;
        let polygon = s.execute("shape.polygon", &json!({"cx": 40, "cy": 40, "radius": 15, "sides": sides})).unwrap()["id"].as_u64().unwrap();
        (s, NodeId(polygon))
    };
    let (mut s, polygon) = setup(4);
    s.execute("select.anchors", &json!({"id": polygon.0, "anchors": [[0, 0]]})).unwrap();
    s.execute("select.segments", &json!({"id": polygon.0, "segments": [[0, 2]], "mode": "add"})).unwrap();
    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    let expected = s.doc().unwrap().selection.clone();
    assert_eq!(expected.segments.get(&polygon).map(|refs| refs.len()), Some(1));
    let (cmd, params) = s.journal.get(start).unwrap();

    let (mut same, _) = setup(4);
    same.replay(cmd, params).unwrap();
    let selection = &same.doc().unwrap().selection;
    assert_eq!(selection.anchors, expected.anchors);
    assert_eq!(selection.segments, expected.segments);

    let (mut triangle, _) = setup(3);
    triangle.replay(cmd, params).unwrap();
    let selection = &triangle.doc().unwrap().selection;
    assert!(selection.segments.is_empty(), "the triangle's segment 2 joins anchors 2 and 0, not 2 and 3");
    assert!(!selection.objects.contains(&polygon));

    let (mut pentagon, _) = setup(5);
    let result = pentagon.replay(cmd, params).unwrap();
    let selection = &pentagon.doc().unwrap().selection;
    assert!(!selection.objects.contains(&polygon), "segment 2 still joins indices 2 and 3 on the five-sided path");
    assert!(selection.anchors.is_empty() && selection.segments.is_empty());
    assert!(result["results"].as_array().unwrap().iter().any(|step| step["skipped"] == true));
}

/// `select.anchorsMany` in replace mode changes only the listed paths' point picks.
#[test]
fn replacing_anchor_picks_keeps_a_listed_group_selected() {
    let mut s = new_doc();
    let a = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let path = NodeId(s.execute("shape.rectangle", &json!({"x": 90, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    s.execute("select.set", &json!({"ids": [group.0, path.0]})).unwrap();
    s.execute(
        "select.anchorsMany",
        &json!({"mode": "replace", "items": [{"id": group.0, "anchors": [[0, 0]]}, {"id": path.0, "anchors": [[0, 1]]}]}),
    )
    .unwrap();
    let selection = &s.doc().unwrap().selection;
    assert!(selection.objects.contains(&group), "a listed group stays selected");
    assert_eq!(selection.anchors.get(&path).cloned(), Some([(0, 1)].into_iter().collect()));

    // Playback of a recorded point pick on an object that is now a group drops the group.
    s.execute("select.none", &json!({})).unwrap();
    let restore = json!({"commands": [
        {"command": "select.set", "params": {"ids": [group.0, path.0]}, "restoredSelection": true},
        {"command": "select.anchorsMany", "params": {"mode": "replace", "items": [{"id": group.0, "anchors": [[0, 0]]}, {"id": path.0, "anchors": [[0, 1]]}]}, "restoredSelection": true},
    ]});
    s.replay("command.batch", &restore).unwrap();
    let selection = &s.doc().unwrap().selection;
    assert!(!selection.objects.contains(&group), "a recorded point pick does not select a group whole");
    assert_eq!(selection.anchors.get(&path).cloned(), Some([(0, 1)].into_iter().collect()));
}

#[test]
fn releasing_a_rectangle_drag_keeps_explicit_new_art_paint_in_live_use_and_replay() {
    let setup = |basic| {
        let (mut s, seed) = seeded(false);
        s.execute("paint.setFill", &json!({"ids": [seed.0], "color": "#c03020"})).unwrap();
        s.execute("appearance.setNewArtBasic", &json!({"on": basic})).unwrap();
        (s, seed)
    };
    for (basic, command, params) in [
        (true, "appearance.setNewArt", json!({"fill": {"color": "#2080c0"}})),
        (true, "paint.setFill", json!({"defaultsOnly": true, "color": "#2080c0"})),
        (false, "paint.setFill", json!({"defaultsOnly": true, "color": "#2080c0"})),
    ] {
        let (mut s, seed) = setup(basic);
        let start = s.journal.len();
        rectangle_drag_in_a_panel_preview(&mut s);
        let previous = s.paint.fill.clone();
        s.execute(command, &params).unwrap();
        let fill = s.paint.fill.clone();
        assert_ne!(fill, previous);
        gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);

        let (mut replay, _) = setup(basic);
        let (cmd, params) = s.journal.get(start).unwrap();
        replay.replay(cmd, params).unwrap();
        for session in [&mut s, &mut replay] {
            assert_eq!(selected(session), [seed]);
            assert_eq!(session.paint.fill, fill, "{command}");
            let result = session.execute("shape.rectangle", &json!({"x": 250, "y": 250, "width": 30, "height": 25})).unwrap();
            let id = NodeId(result["id"].as_u64().unwrap());
            let node = session.doc().unwrap().doc.node(id).unwrap();
            assert_eq!(node.appearance.fill().unwrap().paint, fill);
        }
    }
}

#[test]
fn replay_of_a_rectangle_drag_restores_opening_new_art_on_a_locked_board() {
    let setup = || {
        let mut s = new_doc();
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let seed = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap());
        assert!(s.doc().unwrap().selection.new_art.contains(&seed));
        s.prefs.select_newly_drawn_objects = false;
        (s, seed)
    };
    let (mut s, seed) = setup();
    let start = s.journal.len();
    let drawn = rectangle_drag_in_a_panel_preview(&mut s);
    assert_eq!(selected(&s), [drawn]);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    let expected = s.doc().unwrap().selection.clone();
    assert_eq!(expected.objects, [seed]);
    assert!(expected.new_art.contains(&seed));

    let (cmd, params) = s.journal.get(start).unwrap();
    for lock_object in [false, true] {
        let (mut replay, _) = setup();
        if lock_object {
            replay.execute("layer.setProps", &json!({"id": seed.0, "locked": true})).unwrap();
        }
        replay.replay(cmd, params).unwrap();
        if lock_object {
            assert!(selected(&replay).is_empty());
        } else {
            assert_eq!(replay.doc().unwrap().selection, expected);
            replay.execute("transparency.set", &json!({"opacity": 45})).unwrap();
            let doc = &replay.doc().unwrap().doc;
            assert!(doc.node(seed).unwrap().opacity < doc.node(drawn).unwrap().opacity);
            replay.execute("select.none", &json!({})).unwrap();
            replay.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
            assert!(selected(&replay).is_empty());
        }
    }
}

#[test]
fn replay_of_a_rectangle_drag_restores_a_fresh_symbol_part_on_a_locked_board() {
    let setup = || {
        let (mut s, _) = seeded(false);
        s.execute("symbol.new", &json!({"name": "Example", "type": "dynamic"})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let instance = s.execute("symbol.place", &json!({"name": "Example", "x": 40, "y": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("symbol.instance.selectPart", &json!({"id": instance, "path": []})).unwrap();
        assert!(s.doc().unwrap().selection.new_art.contains(&NodeId(instance)));
        (s, instance)
    };
    let (mut s, instance) = setup();
    let start = s.journal.len();
    s.prefs.real_time_drawing = true;
    s.select_tool("rectangle", view()).unwrap();
    s.begin_interaction("Transform").unwrap();
    s.preview("object.transform", &json!({"ids": [instance], "matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 100.0, 100.0), (PointerKind::Drag, 200.0, 180.0)]);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    let expected = &s.doc().unwrap().selection;
    assert_eq!(expected.symbol_part.as_ref().unwrap().instance, NodeId(instance));

    let (mut replay, _) = setup();
    let (cmd, params) = s.journal.get(start).unwrap();
    replay.replay(cmd, params).unwrap();
    assert_eq!(&replay.doc().unwrap().selection, expected);
    assert_eq!(replay.paint.fill, s.paint.fill);
}

#[test]
fn replay_of_a_rectangle_drag_clears_a_missing_symbol_part_selection() {
    let setup = || {
        let (mut s, _) = seeded(false);
        let id = s.execute("symbol.new", &json!({"name": "Example", "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
        s.execute("symbol.instance.selectPart", &json!({"id": id, "path": []})).unwrap();
        assert!(s.doc().unwrap().selection.new_art.is_empty());
        (s, id)
    };
    let (mut s, id) = setup();
    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(s.doc().unwrap().selection.symbol_part.as_ref().unwrap().instance, NodeId(id));

    let (cmd, params) = s.journal.get(start).unwrap();
    let (mut replay, _) = setup();
    replay.replay(cmd, params).unwrap();
    assert_eq!(replay.doc().unwrap().selection, s.doc().unwrap().selection);
    let (mut replay, _) = setup();
    replay.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    replay.replay(cmd, params).unwrap();
    assert!(selected(&replay).is_empty());
    assert_eq!(objects(&replay), 1);
}

#[test]
fn replay_of_a_rectangle_drag_clears_a_missing_type_path_selection() {
    let setup = || {
        let mut s = new_doc();
        s.prefs.select_newly_drawn_objects = false;
        let id = s.execute("text.create", &json!({"x": 20, "y": 20, "text": "Frame", "area": {"width": 50, "height": 50}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("select.typePath", &json!({"ids": [id]})).unwrap();
        (s, id)
    };
    let (mut s, id) = setup();
    let start = s.journal.len();
    rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert!(s.doc().unwrap().selection.is_type_paths());

    let (cmd, params) = s.journal.get(start).unwrap();
    let (mut replay, _) = setup();
    replay.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    replay.replay(cmd, params).unwrap();
    assert!(selected(&replay).is_empty());
    assert_eq!(objects(&replay), 1);
}

#[test]
fn replay_of_a_rectangle_drag_keeps_highlighted_rows_with_a_parent_layer_target() {
    for highlight_sublayer in [Some(false), Some(true), None] {
        let setup = || {
            let mut s = new_doc();
            s.prefs.select_newly_drawn_objects = false;
            let parent = s.doc().unwrap().active_layer.unwrap();
            let sub = NodeId(s.execute("layer.newSublayer", &json!({"parent": parent.0})).unwrap()["id"].as_u64().unwrap());
            s.execute("layer.setCurrent", &json!({"id": sub.0})).unwrap();
            let seed = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap());
            let rows: Vec<_> = highlight_sublayer.map(|sub_row| if sub_row { sub } else { parent }).into_iter().collect();
            s.execute("layer.highlight", &json!({"ids": rows.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
            s.execute("layer.target", &json!({"id": parent.0, "preserveSelection": true})).unwrap();
            (s, parent, rows, seed)
        };
        let (mut s, parent, rows, seed) = setup();
        let start = s.journal.len();
        rectangle_drag_in_a_panel_preview(&mut s);
        s.execute("paint.setFill", &json!({"color": "#c03020"})).unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
        let (mut replay, _, _, _) = setup();
        let (cmd, params) = s.journal.get(start).unwrap();
        replay.replay(cmd, params).unwrap();
        for st in [s.doc().unwrap(), replay.doc().unwrap()] {
            assert_eq!(st.selection.objects, [seed]);
            assert_eq!(st.selection.target, Some(parent));
            assert_eq!(st.active_layer, Some(parent));
            assert_eq!(st.highlighted_rows(), rows);
        }
    }
}

#[test]
fn releasing_a_rectangle_drag_drops_picks_on_paths_reshaped_in_its_preview() {
    let (mut s, seed) = seeded(false);
    s.execute("select.segments", &json!({"id": seed.0, "segments": [[0, 0]]})).unwrap();
    let drawn = rectangle_drag_in_a_panel_preview(&mut s);
    let before = s.doc().unwrap().doc.node(seed).unwrap().path_data().unwrap().subpaths.clone();
    assert_eq!(s.execute("path.reverse", &json!({"ids": [seed.0]})).unwrap()["changed"], 1);
    assert_eq!(selected(&s), [drawn]);
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    let st = s.doc().unwrap();
    assert_ne!(st.doc.node(seed).unwrap().path_data().unwrap().subpaths, before);
    assert_eq!(st.selection.objects, [seed]);
    assert!(st.selection.anchors.is_empty());
    assert!(st.selection.segments.is_empty());
}

#[test]
fn releasing_a_rectangle_drag_keeps_a_deliberate_selection_change() {
    let (mut s, _) = seeded(false);
    let drawn = rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [drawn.0]})).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(selected(&s), [drawn]);
}

/// Select All of the text being edited (`editing: true`), with no text being edited, leaves the
/// art selection as it is, so releasing the drag still brings back the prior selection.
#[test]
fn releasing_a_rectangle_drag_restores_the_selection_after_select_all_of_text() {
    let (mut s, seed) = seeded(false);
    let drawn = rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("select.all", &json!({"editing": true})).unwrap();
    assert_eq!(selected(&s), [drawn]);
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(selected(&s), [seed]);
}

#[test]
fn a_failed_edit_during_a_rectangle_drag_leaves_its_selection_restoration_intact() {
    let (mut s, seed) = seeded(false);
    let drawn = rectangle_drag_in_a_panel_preview(&mut s);
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 30, 0]})).unwrap();
    assert!(s.execute("select.set", &json!({"ids": [999_999]})).is_err());
    let moved = bounds(&s, drawn);
    gesture(&mut s, NONE, &[(PointerKind::Up, 200.0, 180.0)]);
    assert_eq!(bounds(&s, drawn), moved);
    assert_eq!(selected(&s), [seed]);
}

/// The Spiral, Arc, Pencil, Blob Brush and Rectangular Grid tools (drags that preview a drawing command, a
/// freehand stroke, a stroke that runs its command at the release, and a drag that previews a group) select
/// what they draw by default; with Select Newly Drawn Objects off the selection from before stays,
/// in one undo step whose Undo and Redo keep it, with Real-time Drawing and Editing on or off.
#[test]
fn drawing_tools_keep_the_prior_selection_when_select_newly_drawn_objects_is_off() {
    use PointerKind::{Down, Drag, Up};
    let stroke = [(Down, 100.0, 100.0), (Drag, 130.0, 120.0), (Drag, 160.0, 150.0), (Drag, 200.0, 180.0), (Up, 200.0, 180.0)];
    for real_time in [true, false] {
        for tool in ["spiral", "arc", "pencil", "blobBrush", "rectangularGrid"] {
            for select_new in [true, false] {
                let (mut s, seed) = seeded(select_new);
                s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
                s.select_tool(tool, view()).unwrap();
                if tool == "blobBrush" {
                    // Its own Keep Selected option is off by default; the preference off wins over it on.
                    s.set_tool_option("keepSelected", &json!(true));
                }
                let steps = undo_steps(&s);
                gesture(&mut s, NONE, &stroke);
                let what = format!("{tool}: real time {real_time}, select new {select_new}");
                assert_eq!(objects(&s), 2, "{what}: the gesture draws");
                let drawn = newest(&s);
                let picked = if select_new { drawn } else { seed };
                assert_eq!(selected(&s), [picked], "{what}");
                assert_eq!(undo_steps(&s), steps + 1, "{what}");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!((objects(&s), selected(&s)), (1, vec![seed]), "{what}: Undo");
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!((objects(&s), selected(&s)), (2, vec![picked]), "{what}: Redo");
            }
        }
    }
}

/// A Flare tool Alt-click runs `shape.flare` at once: with the preference off the flare is left
/// unselected, on it is selected.
#[test]
fn a_flare_alt_click_follows_select_newly_drawn_objects() {
    let alt = Mods { alt: true, ..NONE };
    for select_new in [true, false] {
        let (mut s, seed) = seeded(select_new);
        s.select_tool("flare", view()).unwrap();
        gesture(&mut s, alt, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
        assert_eq!(objects(&s), 2, "select new {select_new}: the click draws a flare");
        let flare = newest(&s);
        assert_eq!(selected(&s), [if select_new { flare } else { seed }], "select new {select_new}");
    }
}

/// A Smart Connector drag runs `connector.create` at the release: with the preference off the
/// connector is left unselected in one undo step whose Undo and Redo keep the selection, on it is
/// selected.
#[test]
fn a_smart_connector_drag_follows_select_newly_drawn_objects() {
    use PointerKind::{Down, Drag, Up};
    for select_new in [true, false] {
        let (mut s, seed) = seeded(select_new);
        s.select_tool("smartConnector", view()).unwrap();
        let steps = undo_steps(&s);
        gesture(&mut s, NONE, &[(Down, 200.0, 200.0), (Drag, 260.0, 240.0), (Up, 300.0, 260.0)]);
        let what = format!("select new {select_new}");
        assert_eq!(objects(&s), 2, "{what}: the drag draws a connector");
        let connector = newest(&s);
        assert!(s.doc().unwrap().doc.node(connector).is_some_and(|n| n.extras().connector.is_some()), "{what}");
        let picked = if select_new { connector } else { seed };
        assert_eq!(selected(&s), [picked], "{what}");
        assert_eq!(undo_steps(&s), steps + 1, "{what}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((objects(&s), selected(&s)), (1, vec![seed]), "{what}: Undo");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!((objects(&s), selected(&s)), (2, vec![picked]), "{what}: Redo");
    }
}

/// The Ellipse tool's three Shift-clicks and a Curvature Circle tool click draw a circle at once:
/// with the preference off the circle is left unselected in one undo step whose Undo and Redo keep
/// the selection, on it is selected.
#[test]
fn circle_clicks_follow_select_newly_drawn_objects() {
    use PointerKind::{Down, Move, Up};
    let shift = Mods { shift: true, ..NONE };
    for tool in ["ellipse", "curvatureCircle"] {
        for select_new in [true, false] {
            let (mut s, seed) = seeded(select_new);
            // A circle for the Curvature Circle tool to touch, drawn without changing the selection.
            s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200, "select": false})).unwrap();
            assert_eq!(selected(&s), [seed]);
            s.select_tool(tool, view()).unwrap();
            let steps = undo_steps(&s);
            let (mods, clicks): (Mods, &[(f64, f64)]) =
                if tool == "ellipse" { (shift, &[(400.0, 400.0), (480.0, 400.0), (400.0, 460.0)]) } else { (NONE, &[(301.0, 200.0)]) };
            for (x, y) in clicks {
                gesture(&mut s, mods, &[(Move, *x, *y), (Down, *x, *y), (Up, *x, *y)]);
            }
            let what = format!("{tool}: select new {select_new}");
            assert_eq!(objects(&s), 3, "{what}: the clicks draw a circle");
            let circle = newest(&s);
            let picked = if select_new { circle } else { seed };
            assert_eq!(selected(&s), [picked], "{what}");
            assert_eq!(undo_steps(&s), steps + 1, "{what}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!((objects(&s), selected(&s)), (2, vec![seed]), "{what}: Undo");
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!((objects(&s), selected(&s)), (3, vec![picked]), "{what}: Redo");
        }
    }
}

#[test]
fn curvature_circle_skips_its_unselected_circles_until_selection_changes() {
    use PointerKind::{Down, Move, Up};
    let (mut s, other) = seeded(false);
    let result = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
    let source = NodeId(result["id"].as_u64().unwrap());
    s.select_tool("curvatureCircle", view()).unwrap();
    assert_eq!(selected(&s), [source]);

    let shift = Mods { shift: true, ..NONE };
    gesture(&mut s, shift, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 3);
    let first = newest(&s);
    assert_eq!(selected(&s), [source]);

    // Both outlines are in reach here, with the first circle closer to the pointer.
    let click = [(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)];
    gesture(&mut s, NONE, &click);
    assert_eq!(objects(&s), 4);
    let (cmd, params) = s.journal.last().unwrap();
    assert_eq!(cmd, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(source.0));
    assert_eq!(selected(&s), [source]);

    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    assert_eq!(selected(&s), [other]);
    gesture(&mut s, NONE, &click);
    assert_eq!(objects(&s), 5);
    let (cmd, params) = s.journal.last().unwrap();
    assert_eq!(cmd, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(first.0));
}

/// With the preference off, selecting a circle the tool drew and then the objects selected while
/// drawing lets the pointer reach the circle.
#[test]
fn curvature_circles_are_reachable_after_selecting_one_then_returning_to_the_prior_selection() {
    use PointerKind::{Down, Move, Up};
    let (mut s, _) = seeded(false);
    let result = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
    let source = NodeId(result["id"].as_u64().unwrap());
    s.select_tool("curvatureCircle", view()).unwrap();
    assert_eq!(selected(&s), [source]);

    let shift = Mods { shift: true, ..NONE };
    gesture(&mut s, shift, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 3);
    let first = newest(&s);
    assert_eq!(selected(&s), [source]);
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [source.0]})).unwrap();

    let click = [(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)];
    gesture(&mut s, NONE, &click);
    assert_eq!(objects(&s), 4);
    let (cmd, params) = s.journal.last().unwrap();
    assert_eq!(cmd, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(first.0));
}

#[test]
fn deselect_makes_curvature_circles_reachable_with_an_empty_selection() {
    use PointerKind::{Down, Move, Up};
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    let result = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200, "select": false})).unwrap();
    let source = NodeId(result["id"].as_u64().unwrap());
    s.select_tool("curvatureCircle", view()).unwrap();
    assert!(selected(&s).is_empty());

    let shift = Mods { shift: true, ..NONE };
    gesture(&mut s, shift, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 2);
    let first = newest(&s);

    let click = [(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)];
    gesture(&mut s, NONE, &click);
    assert_eq!(objects(&s), 3);
    let (cmd, params) = s.journal.last().unwrap();
    assert_eq!(cmd, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(source.0));
    assert!(selected(&s).is_empty());

    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, NONE, &click);
    assert_eq!(objects(&s), 4);
    let (cmd, params) = s.journal.last().unwrap();
    assert_eq!(cmd, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(first.0));
}

#[test]
fn deselect_reaches_curvature_circle_while_selection_is_lent() {
    use PointerKind::{Down, Move, Up};
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200, "select": false})).unwrap();
    s.select_tool("curvatureCircle", view()).unwrap();
    gesture(&mut s, Mods { shift: true, ..NONE }, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 2);
    let circle = newest(&s);
    assert!(selected(&s).is_empty());

    let cmd = Mods { cmd: true, ..NONE };
    gesture(&mut s, cmd, &[(Down, 395.0, 395.0)]);
    assert_eq!(s.tool_id(), "selection");
    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, cmd, &[(Up, 395.0, 395.0)]);
    assert_eq!(s.tool_id(), "curvatureCircle");
    assert!(selected(&s).is_empty());

    gesture(&mut s, NONE, &[(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)]);
    assert_eq!(objects(&s), 3);
    let (command, params) = s.journal.last().unwrap();
    assert_eq!(command, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(circle.0));
}

#[test]
fn a_blank_cmd_click_makes_curvature_circles_reachable() {
    use PointerKind::{Down, Move, Up};
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200, "select": false})).unwrap();
    s.select_tool("curvatureCircle", view()).unwrap();
    gesture(&mut s, Mods { shift: true, ..NONE }, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 2);
    let circle = newest(&s);
    assert!(selected(&s).is_empty());

    gesture(&mut s, Mods { cmd: true, ..NONE }, &[(Down, 395.0, 395.0), (Up, 395.0, 395.0)]);
    assert_eq!(s.tool_id(), "curvatureCircle");
    assert!(selected(&s).is_empty());

    gesture(&mut s, NONE, &[(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)]);
    assert_eq!(objects(&s), 3);
    let (command, params) = s.journal.last().unwrap();
    assert_eq!(command, "shape.curvatureCircle");
    assert_eq!(params["id"], json!(circle.0));
}

#[test]
fn only_a_kept_deselect_preview_makes_curvature_circles_reachable() {
    use PointerKind::{Down, Move, Up};
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    let result = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200, "select": false})).unwrap();
    let source = NodeId(result["id"].as_u64().unwrap());
    s.select_tool("curvatureCircle", view()).unwrap();
    let shift = Mods { shift: true, ..NONE };
    gesture(&mut s, shift, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 2);
    let first = newest(&s);
    let click = [(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)];
    let hit = |s: &mut Session| {
        gesture(s, NONE, &click);
        let (cmd, params) = s.journal.last().unwrap();
        assert_eq!(cmd, "shape.curvatureCircle");
        params["id"].as_u64().unwrap()
    };

    for (id, params) in [("select.none", json!({})), ("select.set", json!({"ids": [source.0]}))] {
        s.begin_interaction("Selection Preview").unwrap();
        s.preview(id, &params).unwrap();
        gesture(&mut s, NONE, &click[..1]);
        s.cancel_interaction().unwrap();
        assert_eq!(hit(&mut s), source.0, "canceled {id}");
    }
    s.begin_interaction("Selection Preview").unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(hit(&mut s), source.0, "canceled direct Deselect");

    s.begin_interaction("Selection Preview").unwrap();
    s.preview("select.none", &json!({})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(hit(&mut s), first.0, "committed Deselect");
}

/// A successful batch with Deselect lets the pointer reach the circles the tool drew.
/// A failed batch or a discarded preview leaves those circles skipped.
#[test]
fn only_a_successful_batch_deselect_makes_curvature_circles_reachable() {
    for preview in [false, true] {
        check_batch_deselect_hit(preview);
    }
}

fn check_batch_deselect_hit(preview: bool) {
    use PointerKind::{Down, Move, Up};
    let mut s = new_doc();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    let result = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200, "select": false})).unwrap();
    let source = result["id"].as_u64().unwrap();
    s.select_tool("curvatureCircle", view()).unwrap();
    assert!(selected(&s).is_empty());

    let shift = Mods { shift: true, ..NONE };
    gesture(&mut s, shift, &[(Move, 301.0, 200.0), (Down, 301.0, 200.0), (Up, 301.0, 200.0)]);
    assert_eq!(objects(&s), 2);
    let first = newest(&s).0;
    let click = [(Move, 301.0, 220.0), (Down, 301.0, 220.0), (Up, 301.0, 220.0)];
    let hit = |s: &mut Session| {
        let before = objects(s);
        gesture(s, NONE, &click);
        assert_eq!(objects(s), before + 1);
        let (cmd, params) = s.journal.last().unwrap();
        assert_eq!(cmd, "shape.curvatureCircle");
        params["id"].as_u64().unwrap()
    };
    let deselect = json!({"command": "select.none"});
    let failed = json!({"commands": [deselect, {"command": "shape.rectangle", "params": {}}]});
    let error = s.execute("command.batch", &failed).unwrap_err();
    assert!(error.to_string().contains("batch step 1"), "{error}");
    assert_eq!(hit(&mut s), source);

    let batch = json!({"commands": [deselect]});
    s.begin_interaction("Batch Preview").unwrap();
    s.preview("command.batch", &batch).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(hit(&mut s), source);

    for (command, params, fails) in [("select.set", json!({"ids": []}), false), ("command.batch", failed, true)] {
        s.begin_interaction("Batch Preview").unwrap();
        s.preview("command.batch", &batch).unwrap();
        assert_eq!(s.preview(command, &params).is_err(), fails);
        s.commit_interaction().unwrap();
        assert_eq!(hit(&mut s), source);
    }
    if preview {
        s.begin_interaction("Batch Preview").unwrap();
        s.preview("command.batch", &batch).unwrap();
        s.commit_interaction().unwrap();
    } else {
        s.execute("command.batch", &batch).unwrap();
    }
    assert_eq!(hit(&mut s), first);
}

/// `connector.create` with `select: false` keeps the selection; a `select` that is not true or
/// false is an error, and nothing is drawn.
#[test]
fn connector_create_takes_select_false_and_refuses_other_values() {
    let (mut s, seed) = seeded(true);
    let connector = |select: Value| json!({"start": [200, 200], "end": [300, 260], "select": select});
    s.execute("connector.create", &connector(json!(false))).unwrap();
    assert_eq!((objects(&s), selected(&s)), (2, vec![seed]));
    assert!(s.execute("connector.create", &connector(json!("no"))).is_err());
    assert_eq!(objects(&s), 2, "a bad select draws nothing");
}

/// With nothing selected and the preference off, a drawing tool leaves nothing selected; the
/// journal records the command with `select: false`, and playing it back draws it the same way.
#[test]
fn a_drawing_tool_with_nothing_selected_leaves_nothing_selected_and_replays_the_same() {
    let (mut s, _) = seeded(false);
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("spiral", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Drag, 260.0, 230.0), (PointerKind::Up, 260.0, 230.0)]);
    assert_eq!(objects(&s), 2);
    assert!(selected(&s).is_empty(), "the new spiral is left unselected");
    let (cmd, params) = s.journal.last().unwrap().clone();
    assert_eq!((cmd.as_str(), &params["select"]), ("shape.spiral", &json!(false)));

    let (mut replay, seed) = seeded(true);
    replay.replay(&cmd, &params).unwrap();
    assert_eq!((objects(&replay), selected(&replay)), (2, vec![seed]), "playback keeps the selection whatever the preference");
}

/// `select: false` on a drawing command keeps the selection; `select` that is not true or false is an
/// error, and nothing is drawn or recorded.
#[test]
fn drawing_commands_take_select_false_and_refuse_other_values() {
    let (mut s, seed) = seeded(true);
    let spiral = |select: Value| json!({"cx": 200, "cy": 200, "radius": 40, "select": select});
    s.execute("shape.spiral", &spiral(json!(false))).unwrap();
    assert_eq!((objects(&s), selected(&s)), (2, vec![seed]));
    let steps = undo_steps(&s);
    for bad in [json!("no"), json!(0), json!(null)] {
        assert!(s.execute("shape.spiral", &spiral(bad.clone())).is_err(), "{bad}");
        assert_eq!((objects(&s), undo_steps(&s), selected(&s)), (2, steps, vec![seed]), "{bad}");
    }
    let grid = json!({"x": 100, "y": 100, "width": 80, "height": 60, "select": false});
    s.execute("shape.rectangularGrid", &grid).unwrap();
    assert_eq!((objects(&s), selected(&s)), (3, vec![seed]));
    s.execute("shape.rectangularGrid", &json!({"x": 100, "y": 200, "width": 80, "height": 60})).unwrap();
    assert_eq!(selected(&s), [newest(&s)], "select is true when left out");
    s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
    s.execute("brush.freehand", &json!({"points": [[100, 300], [150, 320], [200, 300]], "select": false})).unwrap();
    assert_eq!((objects(&s), selected(&s)), (5, vec![seed]), "brush.freehand takes it as path.freehand does");
}

/// `select: false` keeps the current layer the command drew on, though the selection it gives back
/// is on another layer, and a direct selection of anchors comes back as it was.
#[test]
fn select_false_keeps_the_current_layer_and_the_selected_anchors() {
    let (mut s, seed) = seeded(true);
    s.execute("select.anchors", &json!({"id": seed.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let anchors = s.doc().unwrap().selection.clone();
    let layer = NodeId(s.execute("layer.new", &json!({"name": "Front"})).unwrap()["id"].as_u64().unwrap());
    s.execute("layer.setCurrent", &json!({"id": layer.0})).unwrap();
    s.doc_mut().unwrap().selection = anchors.clone();
    let spiral = NodeId(s.execute("shape.spiral", &json!({"cx": 200, "cy": 200, "radius": 40, "select": false})).unwrap()["id"].as_u64().unwrap());
    let st = s.doc().unwrap();
    assert_eq!(st.doc.layer_containing(spiral), Some(layer), "drawn on the current layer");
    assert_eq!(st.active_layer, Some(layer), "the current layer stays");
    assert_eq!(st.selection.objects, anchors.objects);
    assert_eq!(st.selection.anchors, anchors.anchors, "the anchors come back");
}

/// A blob reshaped by a `select: false` stroke stays selected whole and loses its key anchor.
#[test]
fn select_false_drops_the_key_anchor_of_a_reshaped_whole_path() {
    let mut s = new_doc();
    let blob = s.execute("path.blob", &json!({"points": [[100, 100], [150, 100]], "keepSelected": true})).unwrap()["id"].clone();
    let id = NodeId(blob.as_u64().unwrap());
    s.doc_mut().unwrap().selection.key_anchor = Some((id, (0, 0)));
    assert!(s.doc().unwrap().selection.anchors.is_empty());
    let before = bounds(&s, id);
    let stroke = json!({"points": [[125, 100], [200, 100]], "mergeOnlySelection": true, "keepSelected": true, "select": false});
    assert_eq!(s.execute("path.blob", &stroke).unwrap()["id"], blob, "the stroke merges into the selected blob");
    assert!(bounds(&s, id).x1 > before.x1, "the merge extends the blob");
    assert_eq!(selected(&s), [id]);
    let sel = &s.doc().unwrap().selection;
    assert!(sel.anchors.is_empty());
    assert_eq!(sel.key_anchor, None);
}

/// A blob that `select: false` merged into and stretched onto a locked artboard does not come back
/// selected: the selection filters apply to the selection given back.
#[test]
fn select_false_does_not_restore_a_blob_extended_onto_a_locked_artboard() {
    let mut s = new_doc();
    s.execute("artboard.new", &json!({"x": 450, "y": 0, "width": 200, "height": 400})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let blob = s.execute("path.blob", &json!({"points": [[300, 100], [350, 100]], "keepSelected": true})).unwrap()["id"].clone();
    let id = NodeId(blob.as_u64().unwrap());
    assert_eq!(selected(&s), [id]);
    let stroke = json!({"points": [[325, 100], [500, 100]], "mergeOnlySelection": true, "keepSelected": true, "select": false});
    assert_eq!(s.execute("path.blob", &stroke).unwrap()["id"], blob, "the stroke merges into the selected blob");
    assert!(s.doc().unwrap().doc.on_locked_artboard(id));
    assert!(selected(&s).is_empty());
}

/// Draws `first` with `cmd`, near the right edge of the canvas, then a stroke that changes the object
/// it made: `stroke` with the points `(from, 100)` to `(end, 100)`, all x relative to that edge. One
/// that ends past the edge is refused whether or not the changed object stays selected, and the
/// artwork, the selection and the undo steps stay as they were. One that ends inside it goes through.
fn refuses_to_reach_past_the_canvas(first: (&str, Value), cmd: &str, from: f64, stroke: impl Fn(NodeId) -> Value) {
    let edge = vectorcraft_doc::MAX_COORD;
    for (keep, select) in [(true, true), (true, false), (false, true), (false, false)] {
        let what = format!("keepSelected {keep}, select {select}");
        let mut s = new_doc();
        let id = NodeId(s.execute(first.0, &first.1).unwrap()["id"].as_u64().unwrap());
        let before = bounds(&s, id);
        let steps = undo_steps(&s);
        let params = |end: f64| {
            let mut p = stroke(id);
            p["points"] = json!([[edge + from, 100], [edge + end, 100]]);
            p["keepSelected"] = json!(keep);
            p["select"] = json!(select);
            p
        };

        let error = s.execute(cmd, &params(20.0)).expect_err(&what);
        assert!(error.to_string().contains("coordinates out of range"), "{what}: {error}");
        assert_eq!((bounds(&s, id), selected(&s), undo_steps(&s)), (before, vec![id], steps), "{what}");

        assert_eq!(s.execute(cmd, &params(-20.0)).unwrap()["id"], json!(id.0), "{what}: the stroke changes the object");
        assert!(bounds(&s, id).x1 > before.x1, "{what}");
    }
}

/// The path [`refuses_to_reach_past_the_canvas`] continues or redraws, from 100 to 50 pt inside the edge.
fn path_by_the_edge() -> (&'static str, Value) {
    let edge = vectorcraft_doc::MAX_COORD;
    ("path.create", json!({"anchors": [{"x": edge - 100.0, "y": 100}, {"x": edge - 50.0, "y": 100}]}))
}

#[test]
fn a_blob_merge_past_the_canvas_is_refused_when_the_blob_leaves_the_selection() {
    let edge = vectorcraft_doc::MAX_COORD;
    let blob = json!({"points": [[edge - 100.0, 100], [edge - 50.0, 100]], "size": 10, "keepSelected": true});
    refuses_to_reach_past_the_canvas(("path.blob", blob), "path.blob", -60.0, |_| json!({"size": 10}));
}

#[test]
fn continuing_a_path_past_the_canvas_is_refused_when_the_path_leaves_the_selection() {
    refuses_to_reach_past_the_canvas(path_by_the_edge(), "path.freehand", -50.0, |id| json!({"extend": {"id": id.0}}));
}

#[test]
fn redrawing_a_path_past_the_canvas_is_refused_when_the_path_leaves_the_selection() {
    refuses_to_reach_past_the_canvas(path_by_the_edge(), "path.freehand", -50.0, |id| json!({"redraw": {"id": id.0}}));
}

/// The Pen keeps the path it draws selected while it draws it, so the next click goes on with it.
/// With the preference off, ending the path with Escape, or closing it, selects again what was
/// selected before it; with the preference on the path stays selected. A path the Pen goes on with
/// was not new, and stays selected. Escape and switching tools also restore an open path selected
/// before a deferred Pen click.
#[test]
fn the_pen_selects_the_prior_selection_again_when_a_new_path_is_finished() {
    for select_new in [true, false] {
        for finish in ["escape", "reselect", "close"] {
            let (mut s, seed) = seeded(select_new);
            s.select_tool("pen", view()).unwrap();
            pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
            let path = newest(&s);
            assert_eq!(selected(&s), [path], "select new {select_new}: the path being drawn is selected");
            pen_clicks(&mut s, &[(200.0, 200.0)]);
            assert_eq!(s.doc().unwrap().doc.node(path).and_then(|n| n.path_data()).map(|p| p.anchor_count()), Some(3), "the path goes on");
            match finish {
                "close" => pen_clicks(&mut s, &[(100.0, 100.0)]),
                "reselect" => s.select_tool("pen", view()).unwrap(),
                _ => {
                    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
                }
            }
            let picked = if select_new { path } else { seed };
            assert_eq!(selected(&s), [picked], "select new {select_new}, finish {finish}");
            assert_eq!(objects(&s), 2);
        }
    }
    // Going on with an open path selected before: Escape leaves it selected.
    let (mut s, _) = seeded(false);
    let open = NodeId(s.execute("path.create", &json!({"anchors": [{"x": 100, "y": 300}, {"x": 200, "y": 300}]})).unwrap()["id"].as_u64().unwrap());
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(200.0, 300.0), (250.0, 350.0)]);
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!(selected(&s), [open]);
    // Anchors selected before the new path come back as anchors.
    let (mut s, seed) = seeded(false);
    s.execute("select.anchors", &json!({"id": seed.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let anchors = s.doc().unwrap().selection.anchors.clone();
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 200.0), (200.0, 250.0)]);
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!((selected(&s), &s.doc().unwrap().selection.anchors), (vec![seed], &anchors));
    // With Real-time Drawing and Editing off, the release still sees the previously selected open path.
    for switch_tool in [false, true] {
        let (mut s, _) = seeded(false);
        let path = json!({"anchors": [{"x": 100, "y": 300}, {"x": 200, "y": 300}]});
        let open = NodeId(s.execute("path.create", &path).unwrap()["id"].as_u64().unwrap());
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 200.0)]);
        assert_eq!(objects(&s), 3, "the click makes a path");
        assert_eq!(selected(&s), [newest(&s)], "the new path is selected while drawing");
        if switch_tool {
            s.select_tool("selection", view()).unwrap();
        } else {
            s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
        }
        assert_eq!(selected(&s), [open]);
    }
}

#[test]
fn joining_a_new_pen_path_restores_the_unrelated_selection() {
    let (mut s, other) = seeded(false);
    let open = json!({"anchors": [{"x": 100, "y": 300}, {"x": 200, "y": 300}]});
    let destination = NodeId(s.execute("path.create", &open).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [destination.0, other.0]})).unwrap();
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
    let drawn = newest(&s);
    assert_eq!(selected(&s), [drawn]);

    pen_clicks(&mut s, &[(200.0, 300.0)]);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(destination).is_none());
    assert_eq!(doc.node(drawn).and_then(|n| n.path_data()).map(|p| p.anchor_count()), Some(4));
    assert_eq!(selected(&s), [other]);
}

/// Escape preserves a Pen path targeted in the Layers panel while drawing.
#[test]
fn finishing_a_new_pen_path_keeps_its_explicit_target() {
    let (mut s, _) = seeded(false);
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
    let path = newest(&s);
    s.execute("layer.target", &json!({"id": path.0})).unwrap();
    assert_eq!(selected(&s), [path]);

    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

    let selection = &s.doc().unwrap().selection;
    assert_eq!(selection.objects, [path]);
    assert_eq!(selection.target, Some(path));
}

#[test]
fn finishing_a_new_pen_path_keeps_explicit_anchor_and_segment_picks() {
    for (command, mut pick) in [
        ("select.anchors", json!({"anchors": [[0, 0]]})),
        ("select.anchors", json!({"anchors": [[0, 0], [0, 1]]})),
        ("select.segments", json!({"segments": [[0, 0]]})),
    ] {
        let (mut s, _) = seeded(false);
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
        let path = newest(&s);
        pick["id"] = json!(path.0);
        s.execute(command, &pick).unwrap();
        let selection = s.doc().unwrap().selection.clone();
        assert_eq!(selection.objects, [path]);

        s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

        assert_eq!(s.doc().unwrap().selection, selection);
    }
}

#[test]
fn finishing_a_new_pen_path_keeps_an_explicit_pick_of_its_endpoint() {
    for (command, deselect) in [("select.anchors", true), ("select.anchorsMany", false)] {
        let (mut s, _) = seeded(false);
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
        let path = newest(&s);
        if deselect {
            s.execute("select.none", &json!({})).unwrap();
        }
        let item = json!({"id": path.0, "anchors": [[0, 1]]});
        let params = if command == "select.anchors" { item } else { json!({"items": [item]}) };
        s.execute(command, &params).unwrap();
        let explicit = s.doc().unwrap().selection.clone();
        assert_eq!(explicit.objects, [path]);
        assert_eq!(explicit.anchors[&path], std::collections::BTreeSet::from([(0, 1)]));

        s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
        assert_eq!(s.doc().unwrap().selection, explicit);
    }
}

#[test]
fn pen_history_preserves_endpoint_provenance_for_identical_picks() {
    let (mut s, seed) = seeded(false);
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
    let path = newest(&s);
    let automatic = s.doc().unwrap().selection.clone();
    assert_eq!(automatic.pen_endpoint.0, Some((path, (0, 1))));
    for name in ["First name", "Second name"] {
        s.execute("object.setProps", &json!({"id": seed.0, "name": name})).unwrap();
    }
    let pick = json!({"id": path.0, "anchors": [[0, 1]], "mode": "set"});
    s.execute("select.anchors", &pick).unwrap();
    let explicit = s.doc().unwrap().selection.clone();
    assert_eq!(explicit, automatic);
    assert_eq!(explicit.pen_endpoint.0, None);

    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.pen_endpoint.0, automatic.pen_endpoint.0);

    s.execute("select.anchors", &pick).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.pen_endpoint.0, explicit.pen_endpoint.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.pen_endpoint.0, explicit.pen_endpoint.0);

    pen_clicks(&mut s, &[(200.0, 200.0)]);
    assert_eq!(s.doc().unwrap().selection.pen_endpoint.0, Some((path, (0, 2))));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.pen_endpoint.0, explicit.pen_endpoint.0);
}

/// Closing a targeted Pen path keeps it selected in both drawing modes.
#[test]
fn closing_a_new_pen_path_keeps_it_selected_when_explicitly_targeted() {
    for real_time in [true, false] {
        let (mut s, _) = seeded(false);
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0), (200.0, 200.0)]);
        let path = newest(&s);
        s.execute("layer.target", &json!({"id": path.0})).unwrap();
        assert_eq!(s.doc().unwrap().selection.target, Some(path));

        pen_clicks(&mut s, &[(100.0, 100.0)]);

        let st = s.doc().unwrap();
        assert!(st.doc.node(path).and_then(|n| n.path_data()).is_some_and(|p| p.subpaths[0].closed), "real time {real_time}: the path closes");
        assert_eq!(st.selection.objects, [path], "real time {real_time}");
    }
}

/// Switching tools during a live Pen close keeps the path targeted at the press selected.
#[test]
fn switching_tools_during_a_pen_close_keeps_the_explicitly_targeted_path_selected() {
    let (mut s, _) = seeded(false);
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": true})).unwrap();
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0), (200.0, 200.0)]);
    let path = newest(&s);
    s.execute("layer.target", &json!({"id": path.0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.target, Some(path));

    gesture(&mut s, NONE, &[(PointerKind::Down, 100.0, 100.0)]);
    assert_eq!(s.doc().unwrap().selection.target, None);
    s.select_tool("selection", view()).unwrap();

    let st = s.doc().unwrap();
    assert!(st.doc.node(path).and_then(|n| n.path_data()).is_some_and(|p| p.subpaths[0].closed));
    assert_eq!(st.selection.objects, [path]);
}

#[test]
fn finishing_a_pen_close_keeps_an_anchor_picked_after_the_press() {
    for switch_tool in [false, true] {
        let (mut s, _) = seeded(false);
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": true})).unwrap();
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0), (200.0, 200.0)]);
        let path = newest(&s);

        // The Pen joins the open interaction, so the anchor pick applies to the live preview.
        s.begin_interaction("Close Path").unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Down, 100.0, 100.0)]);
        s.execute("select.anchors", &json!({"id": path.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
        let picked = s.doc().unwrap().selection.clone();
        assert_eq!(picked.objects, [path]);
        assert!(picked.anchors[&path].contains(&(0, 0)));

        if switch_tool {
            s.select_tool("selection", view()).unwrap();
        } else {
            gesture(&mut s, NONE, &[(PointerKind::Up, 100.0, 100.0)]);
        }

        let st = s.doc().unwrap();
        assert!(st.doc.node(path).and_then(|n| n.path_data()).is_some_and(|p| p.subpaths[0].closed));
        assert_eq!(st.selection, picked, "switch tool: {switch_tool}");
    }
}

/// Finishing a new Pen path restores only the prior picks that are still editable.
#[test]
fn finishing_a_new_pen_path_leaves_out_hidden_or_locked_prior_picks() {
    for mut props in [json!({"visible": false}), json!({"locked": true})] {
        let (mut s, seed) = seeded(false);
        let other = s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.segments", &json!({"id": other, "segments": [[0, 0]]})).unwrap();
        s.execute("select.anchors", &json!({"id": seed.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
        s.execute("select.key", &json!({"id": other})).unwrap();
        assert_eq!(s.doc().unwrap().selection.key, Some(NodeId(other)));
        let seed_anchors = s.doc().unwrap().selection.anchors[&seed].clone();

        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
        let path = newest(&s);
        props["id"] = json!(other);
        s.execute("object.setProps", &props).unwrap();
        assert_eq!(selected(&s), [path]);
        s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

        let sel = &s.doc().unwrap().selection;
        assert_eq!(sel.objects, [seed]);
        assert_eq!(sel.anchors.len(), 1);
        assert_eq!(sel.anchors.get(&seed), Some(&seed_anchors));
        assert!(sel.segments.is_empty());
        assert_eq!(sel.key, None);
    }
}

/// Finishing a new Pen path restores reshaped paths as whole objects.
#[test]
fn finishing_a_new_pen_path_drops_picks_on_reshaped_paths() {
    let (mut s, seed) = seeded(false);
    let other = s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.segments", &json!({"id": other, "segments": [[0, 0]]})).unwrap();
    s.execute("select.anchors", &json!({"id": seed.0, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": seed.0, "anchor": [0, 1]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.key_anchor, Some((seed, (0, 1))));
    assert!(s.doc().unwrap().selection.segments.contains_key(&NodeId(other)));

    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
    let path = newest(&s);
    // Reversing the paths leaves the picked indices in range but changes what they refer to.
    assert_eq!(s.execute("path.reverse", &json!({"ids": [seed.0, other]})).unwrap()["changed"], 2);
    assert_eq!(selected(&s), [path]);
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.objects, [NodeId(other), seed]);
    assert!(sel.anchors.is_empty());
    assert!(sel.segments.is_empty());
    assert_eq!(sel.key_anchor, None);
}

/// A selected compound's open child does not interrupt a new deferred Pen path.
#[test]
fn a_deferred_pen_path_restores_the_selected_compound_when_finished() {
    let (mut s, seed) = seeded(false);
    let path = json!({"anchors": [{"x": 100, "y": 300}, {"x": 200, "y": 300}]});
    let open = s.execute("path.create", &path).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [seed.0, open]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(selected(&s), [compound]);
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    s.select_tool("pen", view()).unwrap();

    pen_clicks(&mut s, &[(100.0, 100.0)]);
    let drawn = newest(&s);
    assert_ne!(drawn, compound);
    assert_eq!(selected(&s), [drawn]);
    pen_clicks(&mut s, &[(200.0, 100.0)]);
    assert_eq!(objects(&s), 2, "the second click continues the new path");
    assert_eq!(s.doc().unwrap().doc.node(drawn).and_then(|n| n.path_data()).map(|p| p.anchor_count()), Some(2));
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!(selected(&s), [compound]);
}

/// With Real-time Drawing and Editing off, choosing another tool while the first Pen press is held
/// makes the path, and with the preference off the selection from before comes back.
#[test]
fn switching_tools_during_the_first_deferred_pen_press_restores_the_prior_selection() {
    for select_new in [false, true] {
        let (mut s, seed) = seeded(select_new);
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
        s.select_tool("pen", view()).unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Down, 100.0, 200.0)]);
        assert_eq!(objects(&s), 1, "the first press is still queued");
        s.select_tool("selection", view()).unwrap();
        assert_eq!(objects(&s), 2, "switching tools commits the path");
        assert_eq!(selected(&s), [if select_new { newest(&s) } else { seed }]);
    }
}

#[test]
fn switching_tools_after_a_deferred_pen_click_preserves_an_explicit_pick() {
    for pick_other in [false, true] {
        let (mut s, seed) = seeded(false);
        let path = json!({"anchors": [{"x": 100, "y": 300}, {"x": 200, "y": 300}]});
        let other = NodeId(s.execute("path.create", &path).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
        s.select_tool("pen", view()).unwrap();

        pen_clicks(&mut s, &[(100.0, 200.0)]);
        assert_eq!(objects(&s), 3);
        assert_eq!(selected(&s), [newest(&s)]);
        if pick_other {
            s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
            assert_eq!(selected(&s), [other]);
        }
        s.select_tool("selection", view()).unwrap();

        assert_eq!(selected(&s), [if pick_other { other } else { seed }], "explicit pick: {pick_other}");
    }
}

/// Switching documents ends the new Pen path; the journal records the selection given back in the
/// document left, so a recorded action plays back the same selection there.
#[test]
fn switching_documents_records_the_pen_reselection_in_the_departing_document() {
    let (mut s, seed) = seeded_two_documents(false);
    let start = s.journal.len();
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 100.0)]);
    assert_eq!(selected(&s), [newest(&s)]);
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!(s.documents()[0].selection.objects, [seed]);

    let (mut replay, seed) = seeded_two_documents(true);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.active_index(), Some(1));
    assert_eq!(replay.documents()[0].selection.objects, [seed]);
    assert!(selected(&replay).is_empty(), "the arriving document's selection stays empty");
}

#[test]
fn a_batch_records_the_finished_path_selection_before_switching_documents() {
    for (tool, select_new) in [("pen", false), ("pen", true), ("curvature", false), ("type", false)] {
        let (mut s, seed) = seeded_two_documents(select_new);
        let start = s.journal.len();
        s.select_tool(tool, view()).unwrap();
        if tool == "type" {
            gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
            s.tool_text("Hi", view()).unwrap();
        } else {
            pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
        }
        let art = newest(&s);
        assert_eq!(selected(&s), [art]);

        let steps = json!([
            {"command": "document.activate", "params": {"index": 1}},
            {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}}
        ]);
        let reply = s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(reply["results"].as_array().unwrap().len(), steps.as_array().unwrap().len());
        let expected = [if select_new { art } else { seed }];
        assert_eq!(s.documents()[0].selection.objects, expected);

        let (mut replay, _) = seeded_two_documents(true);
        let action = s.journal_for_action(start);
        assert_eq!(action.last().unwrap().0, "command.batch");
        let recorded = action.last().unwrap().1["commands"].clone();
        if select_new {
            assert_eq!(recorded, steps);
        }
        for (cmd, params) in action {
            replay.replay(&cmd, &params).unwrap();
        }
        assert_eq!(replay.active_index(), Some(1));
        assert_eq!(replay.documents()[0].selection.objects, expected, "{tool}, select new {select_new}");
        assert_eq!(selected(&replay), selected(&s));
        if !select_new {
            let recorded = recorded.as_array().unwrap();
            assert_eq!(recorded[0], json!({"command": "select.set", "params": {"ids": [seed.0]}, "restoredSelection": true}));
            assert_eq!(&recorded[1..], steps.as_array().unwrap().as_slice());
        }
    }
}

#[test]
fn a_batch_records_the_finished_path_selection_before_creating_a_document() {
    let (mut s, seed) = seeded(false);
    let start = s.journal.len();
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);
    assert_ne!(selected(&s), [seed]);

    let steps = json!([{"command": "file.new", "params": {"width": 400, "height": 400}}]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(s.documents()[0].selection.objects, [seed]);

    let (mut replay, _) = seeded(true);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.active_index(), s.active_index());
    assert_eq!(replay.documents()[0].selection.objects, s.documents()[0].selection.objects);
}

#[test]
fn a_batch_restores_selection_when_creating_a_document_from_history() {
    for params in [json!({}), json!({"index": 1})] {
        let (mut s, seed) = seeded(false);
        let start = s.journal.len();
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);
        assert_ne!(selected(&s), [seed]);
        s.execute("command.batch", &json!({"commands": [{"command": "edit.newDocumentFromState", "params": params}]})).unwrap();
        assert_eq!(s.documents()[0].selection.objects, [seed]);

        let (mut replay, _) = seeded(true);
        for (cmd, params) in s.journal_for_action(start) {
            replay.replay(&cmd, &params).unwrap();
        }
        assert_eq!(replay.active_index(), s.active_index());
        assert_eq!(replay.documents()[0].selection.objects, [seed]);
        assert_eq!(replay.doc().unwrap().doc.layers, s.doc().unwrap().doc.layers);
    }
}

#[test]
fn a_batch_replays_the_symbol_chosen_while_editing_new_text() {
    let setup = |select_new| {
        let (mut s, _) = seeded(select_new);
        let instance = s.execute("symbol.new", &json!({"name": "Selected"})).unwrap()["id"].as_u64().unwrap();
        s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap();
        s.execute("symbol.new", &json!({"name": "Current"})).unwrap();
        s.execute("symbol.setCurrent", &json!({"name": "Current"})).unwrap();
        s.execute("select.set", &json!({"ids": [instance]})).unwrap();
        s
    };
    let mut s = setup(false);
    let start = s.journal.len();
    s.select_tool("type", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
    s.tool_text("Hi", view()).unwrap();

    let reply = s.execute("command.batch", &json!({"commands": [{"command": "symbol.edit"}]})).unwrap();
    assert_eq!(reply["results"][0]["name"], "Current");

    let mut replay = setup(true);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    let edit = replay.doc().unwrap().doc.symbol_edit.as_ref().unwrap();
    assert_eq!(edit.symbol, "Current");
    assert!(edit.instance.is_none());
}

#[test]
fn canceling_a_drawing_group_removes_its_batch_selection_restoration() {
    let (mut s, _) = seeded_two_documents(false);
    let start = s.journal.len();
    s.begin_undo_group();
    let rect = json!({"x": 60, "y": 20, "width": 30, "height": 25});
    s.execute("shape.rectangle", &rect).unwrap();
    let seed = newest(&s);
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);

    let source = s.doc().unwrap().doc.clone();
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "realTimeDrawing", "value": false}},
        {"command": "document.activate", "params": {"index": 1}},
        {"command": "shape.rectangle", "params": rect}
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert!(std::sync::Arc::ptr_eq(&s.documents()[0].doc, &source));
    assert_eq!(s.documents()[0].selection.objects, [seed]);
    assert_eq!(s.journal.since(start).last().unwrap().1["commands"][1]["command"], "select.set");
    s.end_undo_group(true);

    assert!(s.documents()[0].doc.node(seed).is_none());
    let batch = s.journal.since(start).last().unwrap();
    assert_eq!(batch.0, "command.batch");
    assert_eq!(batch.1["commands"], steps);
    assert_eq!(objects(&s), 1, "the incoming document keeps its batch edit");
}

#[test]
fn canceling_a_scope_removes_explicit_selection_before_a_batch_switch() {
    let (mut s, _) = seeded_two_documents(true);
    let start = s.journal.len();
    s.begin_undo_group();
    let scope = s.begin_undo_scope().unwrap();
    let rect = json!({"x": 60, "y": 20, "width": 30, "height": 25});
    s.execute("shape.rectangle", &rect).unwrap();
    let shape = newest(&s);
    s.execute("select.none", &json!({})).unwrap();
    let activate = json!({"command": "document.activate", "params": {"index": 1}});
    s.execute("command.batch", &json!({"commands": [{"command": "select.set", "params": {"ids": [shape.0]}}, activate]})).unwrap();
    assert_eq!(s.documents()[0].selection.objects, [shape]);

    s.end_undo_scope(scope, true);
    assert!(s.documents()[0].doc.node(shape).is_none());
    assert_eq!(s.journal.last().unwrap().1["commands"], json!([activate]));
    let (mut replay, _) = seeded_two_documents(true);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.active_index(), Some(1));
    assert_eq!(replay.documents()[0].selection, s.documents()[0].selection);
}

#[test]
fn a_recorded_batch_switch_skips_missing_restoration_targets() {
    for batch in [true, false] {
        let (mut recorded, seed) = seeded_two_documents(false);
        recorded.select_tool("pen", view()).unwrap();
        pen_clicks(&mut recorded, &[(100.0, 100.0), (200.0, 150.0)]);
        let start = recorded.journal.len();
        let activate = json!({"command": "document.activate", "params": {"index": 1}});
        if batch {
            recorded.execute("command.batch", &json!({"commands": [activate]})).unwrap();
        } else {
            recorded.execute("document.activate", &activate["params"]).unwrap();
        }
        assert_eq!(recorded.documents()[0].selection.objects, [seed]);

        let (mut replay, _) = seeded_two_documents(true);
        replay.execute("edit.clear", &json!({"ids": [seed.0]})).unwrap();
        let rect = json!({"x": 60, "y": 20, "width": 30, "height": 25});
        replay.execute("shape.rectangle", &rect).unwrap();
        let other = newest(&replay);
        assert_ne!(seed, other);
        let explicit = json!({"commands": [{"command": "select.set", "params": {"ids": [seed.0]}}, activate]});
        assert!(replay.replay("command.batch", &explicit).is_err());
        assert_eq!(replay.active_index(), Some(0));

        for (cmd, params) in recorded.journal_for_action(start) {
            let result = replay.replay(&cmd, &params).unwrap();
            if cmd == "command.batch" {
                assert_eq!(result["results"][0]["skipped"], true);
                assert_eq!(result["results"].as_array().unwrap().len(), 2);
            }
        }
        assert_eq!(replay.active_index(), Some(1));
        assert_eq!(replay.documents()[0].selection.objects, [other]);
    }
}

#[test]
fn a_recorded_switch_skips_a_locked_restoration_target() {
    for batch in [false, true] {
        let (mut recorded, seed) = seeded_two_documents(false);
        recorded.select_tool("pen", view()).unwrap();
        pen_clicks(&mut recorded, &[(100.0, 100.0), (200.0, 150.0)]);
        let start = recorded.journal.len();
        let activate = json!({"command": "document.activate", "params": {"index": 1}});
        if batch {
            recorded.execute("command.batch", &json!({"commands": [activate]})).unwrap();
        } else {
            recorded.execute("document.activate", &activate["params"]).unwrap();
        }
        assert_eq!(recorded.documents()[0].selection.objects, [seed]);

        let (mut replay, _) = seeded_two_documents(true);
        replay.execute("layer.setProps", &json!({"id": seed.0, "locked": true})).unwrap();
        replay.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap();
        let other = newest(&replay);
        assert_eq!(selected(&replay), [other]);
        for (cmd, params) in recorded.journal_for_action(start) {
            let result = replay.replay(&cmd, &params).unwrap();
            if cmd == "command.batch" {
                assert_eq!(result["results"][0]["skipped"], true);
            }
        }
        assert_eq!(replay.active_index(), Some(1));
        assert_eq!(replay.documents()[0].selection.objects, [other]);
    }
}

#[test]
fn canceling_a_group_inside_a_batch_drops_its_pending_selection_restoration() {
    for restored_selection in [None, Some(true), Some(false)] {
        let (mut s, _) = seeded_two_documents(false);
        let start = s.journal.len();
        s.begin_undo_group();
        let rect = json!({"x": 60, "y": 20, "width": 30, "height": 25});
        s.execute("shape.rectangle", &rect).unwrap();
        let shape = newest(&s);
        let mut steps = vec![];
        if let Some(restored) = restored_selection {
            let mut select = json!({"command": "select.set", "params": {"ids": [shape.0]}});
            if restored {
                select["restoredSelection"] = json!(true);
            }
            steps.push(select);
        } else {
            s.select_tool("pen", view()).unwrap();
            pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);
        }
        steps.extend([
            json!({"command": "document.activate", "params": {"index": 1}}),
            json!({"command": "edit.undoGroup.end", "params": {"cancel": true}}),
            json!({"command": "shape.rectangle", "params": rect}),
        ]);
        let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(result["results"].as_array().unwrap().len(), steps.len());
        assert!(s.documents()[0].doc.node(shape).is_none());
        assert_eq!(s.journal.last().unwrap().1["commands"][0]["command"], "document.activate");

        let (mut replay, _) = seeded_two_documents(false);
        for (cmd, params) in s.journal_for_action(start) {
            replay.replay(&cmd, &params).unwrap();
        }
        assert_eq!(replay.active_index(), s.active_index());
        assert_eq!(replay.documents()[0].selection, s.documents()[0].selection);
        assert_eq!(objects(&replay), 1);
    }
}

#[test]
fn canceling_a_group_inside_a_batch_keeps_layer_view_changes() {
    let setup = || {
        let mut s = new_doc();
        let first = s.doc().unwrap().doc.layers[0].id;
        let second = NodeId(s.execute("layer.new", &json!({"name": "Other"})).unwrap()["id"].as_u64().unwrap());
        s.execute("layer.setCurrent", &json!({"id": first.0})).unwrap();
        (s, second)
    };
    for command in ["layer.setCurrent", "layer.highlight"] {
        let (mut s, layer) = setup();
        let start = s.journal.len();
        let rect = json!({"x": 60, "y": 20, "width": 30, "height": 25});
        s.begin_undo_group();
        let canceled = NodeId(s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap());
        let params = if command == "layer.setCurrent" { json!({"id": layer.0}) } else { json!({"ids": [layer.0]}) };
        s.execute(
            "command.batch",
            &json!({"commands": [
                {"command": command, "params": params},
                {"command": "edit.undoGroup.end", "params": {"cancel": true}},
            ]}),
        )
        .unwrap();
        let st = s.doc().unwrap();
        assert!(st.doc.node(canceled).is_none());
        assert_eq!(st.active_layer, Some(layer));
        assert_eq!(st.highlighted_rows(), [layer]);
        s.execute("shape.rectangle", &rect).unwrap();

        let (mut replay, _) = setup();
        let ((cmd, params), before_shape) = s.journal.since(start).split_last().unwrap();
        for (cmd, params) in before_shape {
            replay.replay(cmd, params).unwrap();
        }
        assert_eq!(replay.doc().unwrap().highlighted_rows(), [layer], "{command}");
        assert_eq!(cmd, "shape.rectangle");
        let drawn = NodeId(replay.replay(cmd, params).unwrap()["id"].as_u64().unwrap());
        assert_eq!(replay.doc().unwrap().doc.layer_containing(drawn), Some(layer), "{command}");
    }
}

#[test]
fn a_joined_paint_scope_replays_after_canceling_a_selection_only_batch() {
    let (mut s, seed) = seeded(true);
    s.begin_undo_group();
    let scope = s.begin_undo_scope().unwrap();
    let start = s.journal.len();
    let paint = ("paint.setFill".to_string(), json!({"color": "#00ff00", "ids": [seed.0]}));
    s.execute(&paint.0, &paint.1).unwrap();
    let selection = json!({"command": "select.set", "params": {"ids": [seed.0]}, "restoredSelection": true});
    s.replay("command.batch", &json!({"commands": [selection]})).unwrap();

    assert!(s.replay_paint_scope(scope, std::slice::from_ref(&paint), |_, before, after| before != after));
    assert_eq!(s.journal.since(start), [paint]);
}

#[test]
fn canceling_a_group_removes_selection_restored_by_a_replayed_batch() {
    let (mut recorded, _) = seeded_two_documents(false);
    let rect = json!({"x": 60, "y": 20, "width": 30, "height": 25});
    recorded.execute("shape.rectangle", &rect).unwrap();
    recorded.select_tool("pen", view()).unwrap();
    pen_clicks(&mut recorded, &[(100.0, 100.0), (200.0, 150.0)]);
    let steps = json!([{"command": "document.activate", "params": {"index": 1}}]);
    recorded.execute("command.batch", &json!({"commands": steps})).unwrap();
    let (cmd, params) = recorded.journal.last().unwrap();

    let (mut s, _) = seeded_two_documents(true);
    let start = s.journal.len();
    s.begin_undo_group();
    s.execute("shape.rectangle", &rect).unwrap();
    let shape = newest(&s);
    s.replay(cmd, params).unwrap();
    assert_eq!(s.documents()[0].selection.objects, [shape]);
    s.end_undo_group(true);
    assert!(s.documents()[0].doc.node(shape).is_none());

    let (mut replay, _) = seeded_two_documents(true);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.active_index(), s.active_index());
    assert_eq!(replay.documents()[0].selection, s.documents()[0].selection);
}

#[test]
fn canceling_a_joined_scope_keeps_a_batch_shared_with_another_document() {
    for (replay_paints, return_to_source) in [(true, false), (true, true), (false, false)] {
        let (mut s, seed) = seeded_two_documents(false);
        s.begin_undo_group();
        let scope = s.begin_undo_scope().unwrap();
        s.select_tool("pen", view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);
        let path = newest(&s);
        let mut steps = vec![
            json!({"command": "document.activate", "params": {"index": 1}}),
            json!({"command": "shape.rectangle", "params": {"x": 60, "y": 20, "width": 30, "height": 25}}),
        ];
        if return_to_source {
            steps.push(json!({"command": "document.activate", "params": {"index": 0}}));
        }
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(s.documents()[0].selection.objects, [seed]);
        let journal = s.journal.clone();
        if replay_paints {
            assert!(!s.replay_paint_scope(scope, &[], |_, _, _| true));
            assert_eq!(s.journal, journal);
            assert!(s.documents()[0].doc.node(path).is_some());
        } else {
            s.end_undo_scope(scope, true);
            assert!(s.documents()[0].doc.node(path).is_none());
            assert_eq!(s.journal.last().unwrap().1["commands"], json!(steps));
        }
        assert_eq!(s.documents()[1].doc.layers[0].children().unwrap().len(), 1);
    }
}

#[test]
fn canceling_a_drawing_group_keeps_all_batch_tab_switches() {
    let (mut s, _) = seeded_two_documents(false);
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let start = s.journal.len();
    s.begin_undo_group();
    s.select_tool("pen", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);
    let steps = json!([
        {"command": "document.activate", "params": {"index": 1}},
        {"command": "document.activate", "params": {"index": 2}}
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    s.end_undo_group(true);

    let (mut replay, _) = seeded_two_documents(true);
    replay.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    replay.execute("document.activate", &json!({"index": 0})).unwrap();
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.front_order(), s.front_order());
    assert_eq!(s.journal.since(start).last().unwrap().1["commands"], steps);
}

#[test]
fn canceling_a_drawing_group_keeps_a_batch_preference_change_before_switching_documents() {
    let (mut s, _) = seeded_two_documents(true);
    let start = s.journal.len();
    s.begin_undo_group();
    s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 30, "height": 25})).unwrap();
    let shape = newest(&s);

    let steps = json!([
        {"command": "prefs.set", "params": {"key": "selectNewlyDrawnObjects", "value": false}},
        {"command": "document.activate", "params": {"index": 1}}
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    s.end_undo_group(true);
    assert!(s.documents()[0].doc.node(shape).is_none());
    assert!(!s.prefs.select_newly_drawn_objects);

    let (mut replay, _) = seeded_two_documents(true);
    for (cmd, params) in s.journal_for_action(start) {
        replay.replay(&cmd, &params).unwrap();
    }
    assert_eq!(replay.active_index(), s.active_index());
    assert_eq!(replay.prefs.select_newly_drawn_objects, s.prefs.select_newly_drawn_objects);
}

/// The Curvature tool: Enter, or a click on the first point that closes the path, ends the path;
/// with the preference off the selection from before it comes back.
#[test]
fn the_curvature_tool_selects_the_prior_selection_again_when_a_new_path_is_finished() {
    for select_new in [true, false] {
        for close in [false, true] {
            let (mut s, seed) = seeded(select_new);
            s.select_tool("curvature", view()).unwrap();
            pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
            let path = newest(&s);
            assert_eq!(selected(&s), [path], "select new {select_new}: the path being drawn is selected");
            if close {
                pen_clicks(&mut s, &[(100.0, 100.0)]);
                assert!(s.doc().unwrap().doc.node(path).and_then(|n| n.path_data()).is_some_and(|p| p.subpaths[0].closed), "the path closes");
            } else {
                s.tool_key(ToolKey::Enter, NONE, view()).unwrap();
            }
            assert_eq!(selected(&s), [if select_new { path } else { seed }], "select new {select_new}, close {close}");
        }
    }
}

/// With the preference off, Undo of the click that closed a Curvature path selects the path again and
/// goes on drawing it, and Enter then selects what was selected before the path.
#[test]
fn undo_of_closing_a_curvature_path_keeps_the_prior_selection_for_its_end() {
    let (mut s, seed) = seeded(false);
    s.select_tool("curvature", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
    let path = newest(&s);
    pen_clicks(&mut s, &[(100.0, 100.0)]);
    assert_eq!(selected(&s), [seed], "closing ends the path");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selected(&s), [path], "the path is drawn again");
    s.tool_key(ToolKey::Enter, NONE, view()).unwrap();
    assert_eq!(selected(&s), [seed]);
}

/// Escape while a point of a new Curvature path is dragged puts the point back and ends the path. A
/// path targeted in the Layers panel before the press, or after it and before the drag, stays
/// selected and targeted; one that was not gives way to the selection from before it. (A target set
/// during the drag goes with it: a tool drag keeps the selection it began with.)
#[test]
fn escape_during_a_curvature_drag_keeps_the_explicitly_targeted_path_selected() {
    for real_time in [true, false] {
        for when in ["before the press", "during the press", "never"] {
            let (mut s, seed) = seeded(false);
            s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
            s.select_tool("curvature", view()).unwrap();
            pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
            let path = newest(&s);
            let before = bounds(&s, path);
            let target = |s: &mut Session, now: &str| {
                if when == now {
                    s.execute("layer.target", &json!({"id": path.0})).unwrap();
                }
            };

            target(&mut s, "before the press");
            gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 150.0)]);
            target(&mut s, "during the press");
            gesture(&mut s, NONE, &[(PointerKind::Drag, 200.0, 250.0)]);
            assert_eq!(bounds(&s, path) != before, real_time, "only a live preview moves the path");
            s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

            let targeted = when != "never";
            let what = format!("real time {real_time}, targeted {when}");
            assert_eq!(bounds(&s, path), before, "{what}: the point goes back");
            assert_eq!(selected(&s), [if targeted { path } else { seed }], "{what}");
            assert_eq!(s.doc().unwrap().selection.target, targeted.then_some(path), "{what}");
        }
    }
}

/// Choosing another tool while a point is dragged keeps the drag, and a path targeted before it
/// stays selected.
#[test]
fn switching_tools_during_a_curvature_drag_keeps_the_explicitly_targeted_path_selected() {
    let (mut s, _) = seeded(false);
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": true})).unwrap();
    s.select_tool("curvature", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
    let path = newest(&s);
    let before = bounds(&s, path);
    s.execute("layer.target", &json!({"id": path.0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.target, Some(path));

    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 150.0), (PointerKind::Drag, 200.0, 250.0)]);
    let moved = bounds(&s, path);
    assert_ne!(moved, before);
    assert_eq!(s.doc().unwrap().selection.target, None);
    s.select_tool("selection", view()).unwrap();

    assert!(!s.in_interaction());
    assert_eq!(bounds(&s, path), moved);
    assert_eq!(selected(&s), [path]);
}

/// A ruler guide selected with the path being drawn keeps the path selected when the path ends. One
/// locked during the drag does not: Escape deselects it, and the selection from before the path
/// comes back.
#[test]
fn escape_during_a_curvature_drag_restores_the_prior_selection_when_the_guide_is_locked() {
    let (mut s, seed) = seeded(false);
    s.execute("guide.add", &json!({"vertical": true, "pos": 350.0})).unwrap();
    s.select_tool("curvature", view()).unwrap();
    pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
    let path = selected(&s)[0];
    let point = |s: &Session| s.doc().unwrap().doc.node(path).unwrap().path_data().unwrap().subpaths[0].anchors[1].p;
    let before = point(&s);
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    assert_eq!((selected(&s), super::selected_guides(&s)), (vec![path], vec![0]));

    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 150.0), (PointerKind::Drag, 200.0, 250.0)]);
    assert_ne!(point(&s), before);
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

    assert_eq!(selected(&s), [seed]);
    assert!(s.doc().unwrap().selection.guides.is_empty());
    assert_eq!(point(&s), before);
}

/// Finishing a new path preserves a ruler guide added to the selection while drawing.
#[test]
fn finishing_a_new_path_keeps_a_guide_selected_while_drawing() {
    for (tool, finish) in [("pen", ToolKey::Escape), ("curvature", ToolKey::Enter)] {
        let (mut s, _) = seeded(false);
        s.execute("guide.add", &json!({"vertical": true, "pos": 350.0})).unwrap();
        s.select_tool(tool, view()).unwrap();
        pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0), (300.0, 100.0)]);
        let st = s.doc().unwrap();
        let [path] = st.selection.objects.as_slice() else { panic!("{tool}: expected one selected path") };
        let path = *path;
        assert!(st.doc.node(path).and_then(|n| n.path_data()).is_some(), "{tool}: the selected object is a path");
        s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
        assert_eq!((selected(&s), super::selected_guides(&s)), (vec![path], vec![0]), "{tool}: while drawing");

        s.tool_key(finish, NONE, view()).unwrap();
        assert_eq!((selected(&s), super::selected_guides(&s)), (vec![path], vec![0]), "{tool}: after finishing");
    }
}

/// Ending a new type edit with Escape or switching to the Eyedropper with no highlighted range
/// restores the prior selection when the preference is off.
#[test]
fn type_tools_select_the_prior_selection_again_when_new_type_is_finished() {
    for select_new in [true, false] {
        for eyedropper in [false, true] {
            let (mut s, seed) = seeded(select_new);
            s.select_tool("type", view()).unwrap();
            gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
            s.tool_text("Hi", view()).unwrap();
            let text = newest(&s);
            assert!(matches!(s.doc().unwrap().doc.node(text).map(|n| &n.kind), Some(NodeKind::Text(_))));
            assert_eq!(selected(&s), [text], "select new {select_new}: the type being typed is selected");
            if eyedropper {
                s.select_tool("eyedropper", view()).unwrap();
            } else {
                s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
            }
            assert_eq!(objects(&s), 2, "the type stays");
            assert_eq!(selected(&s), [if select_new { text } else { seed }], "select new {select_new}, eyedropper {eyedropper}");
        }
    }
    // Point type left empty is discarded; with the preference off the selection from before comes back.
    let (mut s, seed) = seeded(false);
    s.select_tool("type", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!((objects(&s), selected(&s)), (1, vec![seed]));
}

/// Split Text ends editing and leaves the replacement pieces selected.
#[test]
fn splitting_new_type_keeps_the_pieces_selected_when_auto_selection_is_off() {
    let (mut s, _) = seeded(false);
    s.select_tool("type", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
    s.tool_text("Hi there", view()).unwrap();
    let text = newest(&s);
    s.set_tool_option("select", &json!({"start": 3, "end": 3}));

    let split = s.execute("addon.cleanup.splitText", &json!({})).unwrap();

    let pieces: Vec<u64> = serde_json::from_value(split["ids"].clone()).unwrap();
    assert_eq!(pieces.len(), 2);
    assert!(s.doc().unwrap().doc.node(text).is_none());
    assert!(!s.tool_wants_text());
    s.select_tool("selection", view()).unwrap();
    assert_eq!(selected(&s), pieces.into_iter().map(NodeId).collect::<Vec<_>>());
}

/// Finishing Area Type restores the layer target after its selected path is consumed.
#[test]
fn finishing_area_type_restores_the_target_of_the_consumed_paths_layer() {
    let (mut s, path) = seeded(false);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.target", &json!({"id": layer.0})).unwrap();
    assert_eq!(selected(&s), [path]);
    assert_eq!(s.doc().unwrap().selection.target, Some(layer));

    let start = s.journal.len();
    let frame = bounds(&s, path);
    let (x, y) = (frame.center().x, frame.y0);
    s.select_tool("areaType", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, x, y), (PointerKind::Up, x, y)]);
    let st = s.doc().unwrap();
    assert!(st.doc.node(path).is_none());
    assert!(matches!(st.doc.node(newest(&s)).map(|n| &n.kind), Some(NodeKind::Text(_))));

    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

    let selection = &s.doc().unwrap().selection;
    assert!(selection.objects.is_empty());
    assert_eq!(selection.target, Some(layer));

    let (mut replay, _) = seeded(false);
    replay.execute("layer.target", &json!({"id": layer.0})).unwrap();
    for (command, params) in s.journal_for_action(start) {
        replay.replay(&command, &params).unwrap();
    }
    assert_eq!(replay.doc().unwrap().selection.target, Some(layer));
    assert!(selected(&replay).is_empty());
    assert!(matches!(replay.doc().unwrap().doc.node(newest(&replay)).map(|n| &n.kind), Some(NodeKind::Text(_))));
}

#[test]
fn finishing_new_area_type_keeps_its_explicit_outline_pick() {
    let (mut s, seed) = seeded(false);
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 100, "height": 80})).unwrap();
    let frame = bounds(&s, newest(&s));
    s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
    s.select_tool("areaType", view()).unwrap();
    let (x, y) = (frame.center().x, frame.y0);
    gesture(&mut s, NONE, &[(PointerKind::Down, x, y), (PointerKind::Up, x, y)]);
    s.tool_text("Hi", view()).unwrap();
    let text = newest(&s);
    s.execute("select.typePath", &json!({"ids": [text.0]})).unwrap();
    assert!(s.tool_wants_text());
    assert!(s.doc().unwrap().selection.is_type_paths());

    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();

    assert!(!s.tool_wants_text());
    assert_eq!(selected(&s), [text]);
    assert!(s.doc().unwrap().selection.is_type_paths());
}

#[test]
fn targeting_a_layer_can_preserve_existing_object_and_anchor_picks() {
    let (mut s, path) = seeded(false);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("select.anchors", &json!({"id": path.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let before = s.doc().unwrap().selection.clone();
    for params in [
        json!({"id": path.0, "preserveSelection": true}),
        json!({"id": layer.0, "add": true, "preserveSelection": true}),
        json!({"range": [layer.0], "preserveSelection": true}),
        json!({"id": layer.0, "preserveSelection": "yes"}),
    ] {
        assert!(s.execute("layer.target", &params).is_err(), "{params}");
        assert_eq!(s.doc().unwrap().selection, before);
    }
    s.execute("layer.target", &json!({"id": layer.0, "preserveSelection": true})).unwrap();
    let actual = &s.doc().unwrap().selection;
    assert_eq!(actual.objects, before.objects);
    assert_eq!(actual.anchors, before.anchors);
    assert_eq!(actual.target, Some(layer));
    s.execute("layer.target", &json!({"id": layer.0, "preserveSelection": false})).unwrap();
    assert!(s.doc().unwrap().selection.anchors.is_empty());
}

#[test]
fn targeting_a_layer_ends_part_editing_and_transparency_changes_the_layer() {
    let (mut s, _) = seeded(false);
    let layer = s.doc().unwrap().active_layer.unwrap();
    let symbol = s.execute("symbol.new", &json!({"name": "Example", "type": "dynamic"})).unwrap();
    let instance = NodeId(symbol["id"].as_u64().unwrap());
    let part = json!({"id": instance.0, "path": []});
    s.execute("symbol.instance.selectPart", &part).unwrap();
    s.execute("layer.target", &json!({"id": layer.0, "preserveSelection": true})).unwrap();
    assert_eq!(selected(&s), [instance]);
    s.execute("transparency.set", &json!({"opacity": 45})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(layer).unwrap().opacity < doc.node(instance).unwrap().opacity);
    assert!(doc.node(instance).unwrap().extras().symbol_overrides.is_empty());
    s.execute("symbol.instance.selectPart", &part).unwrap();
    s.execute("transparency.set", &json!({"opacity": 60})).unwrap();
    assert!(!s.doc().unwrap().doc.node(instance).unwrap().extras().symbol_overrides.is_empty());
    s.execute("layer.target", &json!({"id": layer.0, "preserveSelection": true})).unwrap();
    assert_eq!(s.execute("transparency.makeOpacityMask", &json!({})).unwrap()["id"], layer.0);
}

#[test]
fn targeting_a_layer_takes_precedence_over_a_selected_type_path() {
    let (mut s, _) = seeded(false);
    let layer = s.doc().unwrap().active_layer.unwrap();
    let text =
        s.execute("text.create", &json!({"x": 20, "y": 20, "area": {"width": 160, "height": 120}, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.typePath", &json!({"ids": [text]})).unwrap();
    s.execute("layer.target", &json!({"id": layer.0, "preserveSelection": true})).unwrap();
    assert_eq!(selected(&s), [NodeId(text)]);
    s.execute("transparency.set", &json!({"opacity": 45})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(layer).unwrap().opacity < doc.node(NodeId(text)).unwrap().opacity);
}

/// The Eyedropper samples into new type's highlighted range, and the resumed edit restores the
/// prior selection when it ends with Select Newly Drawn Objects off.
#[test]
fn new_type_keeps_its_highlighted_range_when_handed_to_the_eyedropper() {
    for select_new in [false, true] {
        let (mut s, seed) = seeded(select_new);
        let source = s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Source"})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.setStyle", &json!({"size": 30, "fill": "#00ff00"})).unwrap();
        s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
        s.select_tool("type", view()).unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
        s.tool_text("Hi there", view()).unwrap();
        let text = newest(&s);
        s.set_tool_option("select", &json!({"start": 0, "end": 2}));

        s.select_tool("eyedropper", view()).unwrap();
        assert_eq!(selected(&s), [text]);
        s.execute("appearance.copyFrom", &json!({"source": source})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(text).unwrap().kind else { panic!("expected text") };
        assert_eq!(t.runs.len(), 2);
        assert_eq!(t.runs[0].text, "Hi");
        assert_eq!(t.runs[0].style.fill.color().unwrap().to_hex(), "#00ff00");
        assert_eq!(t.runs[1].text, " there");
        let range = s.tool_options();
        assert_eq!((range["editing"].as_u64(), range["start"].as_u64(), range["end"].as_u64()), (Some(text.0), Some(0), Some(2)));

        s.select_tool("type", view()).unwrap();
        assert_eq!(selected(&s), [text]);
        assert!(s.tool_wants_text());
        let range = s.tool_options();
        assert_eq!((range["editing"].as_u64(), range["start"].as_u64(), range["end"].as_u64()), (Some(text.0), Some(0), Some(2)));
        s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
        assert_eq!(selected(&s), [if select_new { text } else { seed }]);
    }
}

/// Leaving the Eyedropper for Selection restores the prior selection only when the preference
/// is off and the new type is still the sole selection.
#[test]
fn leaving_the_eyedropper_for_selection_finishes_new_type() {
    for (select_new, add_to_selection) in [(false, false), (true, false), (false, true)] {
        let (mut s, seed) = seeded(select_new);
        s.select_tool("type", view()).unwrap();
        gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
        s.tool_text("Hi there", view()).unwrap();
        let text = newest(&s);
        s.set_tool_option("select", &json!({"start": 0, "end": 2}));

        s.select_tool("eyedropper", view()).unwrap();
        assert_eq!(selected(&s), [text]);
        let range = s.tool_options();
        assert_eq!((range["editing"].as_u64(), range["start"].as_u64(), range["end"].as_u64()), (Some(text.0), Some(0), Some(2)));
        if add_to_selection {
            s.execute("select.add", &json!({"ids": [seed.0]})).unwrap();
            assert_eq!(selected(&s), [text, seed]);
        }
        let expected = if select_new || add_to_selection { selected(&s) } else { vec![seed] };
        s.select_tool("selection", view()).unwrap();
        assert_eq!(selected(&s), expected, "select new {select_new}, add to selection {add_to_selection}");
    }
}

/// A dropped press on other type puts the edit of the new type back with the selection it is to
/// give back, so Escape then selects what was selected before the type was made.
#[test]
fn dropping_a_press_on_other_type_keeps_the_prior_selection_for_the_resumed_edit() {
    let (mut s, seed) = seeded(false);
    let other = s.execute("text.create", &json!({"x": 80, "y": 100, "text": "Other text", "size": 20})).unwrap();
    let other = NodeId(other["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [seed.0]})).unwrap();
    let at = {
        let NodeKind::Text(target) = &s.doc().unwrap().doc.node(other).unwrap().kind else { panic!("expected text") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), target);
        let (a, b) = vectorcraft_text::caret_position(&layout, 3);
        target.xf * a.midpoint(b)
    };
    s.select_tool("type", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
    s.tool_text("Hi", view()).unwrap();
    let text = newest(&s);
    assert_eq!(selected(&s), [text]);

    gesture(&mut s, NONE, &[(PointerKind::Down, at.x + 0.1, at.y)]);
    assert_eq!(selected(&s), [other]);
    s.drop_tool_press(view()).unwrap();
    assert_eq!(selected(&s), [text]);
    assert!(s.tool_wants_text());
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!((objects(&s), selected(&s)), (3, vec![seed]));
}
