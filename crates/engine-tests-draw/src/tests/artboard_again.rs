//! Object › Transform › Transform Again after a move or copy of artboards (#8581).

use serde_json::{Value, json};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

const AGAIN: &str = "object.transformAgain";
const ALT: Mods = Mods { shift: false, alt: true, cmd: false, ctrl: false, space: false };

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

/// An 800 × 600 pt artboard with a square on it and nothing selected, and the square's id.
fn board_with_square() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    let square = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut s, "select.none", json!({}));
    (s, NodeId(square))
}

/// The top left corner of each artboard.
fn corners(s: &Session) -> Vec<(f64, f64)> {
    s.doc().unwrap().doc.artboards.iter().map(|a| (a.rect.x0, a.rect.y0)).collect()
}

/// The left edge of each object, from left to right.
fn object_lefts(s: &Session) -> Vec<f64> {
    let layer = &s.doc().unwrap().doc.layers[0];
    let mut lefts: Vec<f64> = layer.children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect();
    lefts.sort_by(f64::total_cmp);
    lefts
}

fn last_transform(s: &Session) -> Option<LastTransform> {
    s.doc().unwrap().last_transform.clone()
}

/// Drags with the Artboard tool from the first point through the others and releases at the last one.
fn drag(s: &mut Session, mods: Mods, points: &[(f64, f64)]) {
    s.select_tool("artboard", ViewInfo::default()).unwrap();
    let mut send = |kind, (x, y): (f64, f64)| {
        let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), view).unwrap();
    };
    send(PointerKind::Down, points[0]);
    for p in &points[1..] {
        send(PointerKind::Drag, *p);
    }
    send(PointerKind::Up, points[points.len() - 1]);
}

/// Plays the journal of `s` in a new session.
fn replayed(s: &Session) -> Session {
    let mut played = Session::new();
    for (id, p) in &s.journal {
        played.replay(id, p).unwrap();
    }
    played
}

#[test]
fn a_repeated_copy_makes_a_row_of_artboards_with_their_art() {
    // The Artboard tool's Alt-drag and the command.
    for by_drag in [true, false] {
        let (mut s, _) = board_with_square();
        if by_drag {
            drag(&mut s, ALT, &[(700.0, 500.0), (750.0, 500.0), (1600.0, 500.0)]);
        } else {
            run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0, "copy": true, "moveArt": true}));
        }
        run(&mut s, AGAIN, json!({}));
        run(&mut s, AGAIN, json!({}));
        assert_eq!(corners(&s), [(0.0, 0.0), (900.0, 0.0), (1800.0, 0.0), (2700.0, 0.0)], "by drag: {by_drag}");
        assert_eq!(object_lefts(&s), [100.0, 1000.0, 1900.0, 2800.0], "by drag: {by_drag}");
        let played = replayed(&s);
        assert_eq!((corners(&played), object_lefts(&played)), (corners(&s), object_lefts(&s)), "played, by drag: {by_drag}");
    }
}

#[test]
fn a_repeated_move_moves_the_same_artboard_again() {
    for by_drag in [true, false] {
        let (mut s, _) = board_with_square();
        run(&mut s, "artboard.new", json!({"x": 2000, "y": 0, "width": 100, "height": 100}));
        if by_drag {
            drag(&mut s, Mods::default(), &[(700.0, 500.0), (700.0, 520.0), (700.0, 700.0)]);
        } else {
            run(&mut s, "artboard.move", json!({"index": 0, "dx": 0, "dy": 200, "moveArt": true}));
        }
        // The repeat follows the artboard to its new place in the list.
        run(&mut s, "artboard.reorder", json!({"index": 0, "to": 1}));
        run(&mut s, AGAIN, json!({}));
        assert_eq!(corners(&s), [(2000.0, 0.0), (0.0, 400.0)], "by drag: {by_drag}");
    }
}

#[test]
fn duplicate_artboard_is_repeated_as_a_copy() {
    let (mut s, _) = board_with_square();
    run(&mut s, "artboard.duplicate", json!({"index": 0, "art": true}));
    run(&mut s, AGAIN, json!({}));
    assert_eq!(corners(&s), [(0.0, 0.0), (820.0, 0.0), (1640.0, 0.0)]);
    assert_eq!(object_lefts(&s), [100.0, 920.0, 1740.0]);
}

#[test]
fn an_artboard_move_by_zero_keeps_the_last_transform() {
    let (mut s, square) = board_with_square();
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let before = last_transform(&s);
    assert!(matches!(before, Some(LastTransform::Matrix(..))), "{before:?}");
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 0, "dy": 0}));
    assert_eq!(last_transform(&s), before, "the command");
    drag(&mut s, Mods::default(), &[(700.0, 500.0), (750.0, 500.0), (700.0, 500.0)]);
    assert_eq!(corners(&s), [(0.0, 0.0)]);
    assert_eq!(last_transform(&s), before, "a drag back to its start");
}

#[test]
fn an_object_transform_after_an_artboard_move_is_the_one_repeated() {
    let (mut s, square) = board_with_square();
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0}));
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, AGAIN, json!({}));
    assert_eq!((corners(&s), object_lefts(&s)), (vec![(900.0, 0.0)], vec![120.0]));
}

/// With Transform Again Follows Undo History on, Undo brings back the transform of objects before the copy of the
/// artboard, and Redo the copy.
#[test]
fn undo_and_redo_bring_back_what_was_repeated() {
    let (mut s, square) = board_with_square();
    run(&mut s, "prefs.set", json!({"key": "transformAgainFollowsHistory", "value": true}));
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let moved = last_transform(&s);
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0, "copy": true}));
    let copied = last_transform(&s);
    assert_ne!(copied, moved);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(last_transform(&s), moved);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(last_transform(&s), copied);
    run(&mut s, AGAIN, json!({}));
    assert_eq!(corners(&s), [(0.0, 0.0), (900.0, 0.0), (1800.0, 0.0)]);
}

#[test]
fn a_repeat_of_deleted_artboards_is_an_error() {
    let (mut s, _) = board_with_square();
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0, "copy": true}));
    run(&mut s, "artboard.delete", json!({"index": 1}));
    let err = s.execute(AGAIN, &json!({})).unwrap_err().to_string();
    assert!(err.contains("Transform Again"), "{err}");
    assert_eq!(corners(&s), [(0.0, 0.0)]);
}

/// The repeat uses the options of the move, whatever the preferences are by then.
#[test]
fn a_repeat_keeps_the_locked_art_choice_of_the_move() {
    let (mut s, square) = board_with_square();
    run(&mut s, "object.setProps", json!({"ids": [square.0], "locked": true}));
    run(&mut s, "prefs.set", json!({"key": "moveLockedWithArtboard", "value": true}));
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0, "moveArt": true}));
    run(&mut s, "prefs.set", json!({"key": "moveLockedWithArtboard", "value": false}));
    run(&mut s, AGAIN, json!({}));
    assert_eq!((corners(&s), object_lefts(&s)), (vec![(1800.0, 0.0)], vec![1900.0]));
}

/// A step saved before artboard moves were repeated has no `artboards` and transforms the selected objects.
#[test]
fn a_saved_repeat_without_artboards_transforms_the_objects() {
    let (mut s, square) = board_with_square();
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0}));
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0}));
    s.replay(AGAIN, &json!({})).unwrap();
    assert_eq!((corners(&s), object_lefts(&s)), (vec![(1800.0, 0.0)], vec![120.0]));
}

/// `artboards` names what to repeat: without it to repeat, nothing changes and the call fails.
#[test]
fn a_repeat_of_the_kind_that_is_missing_is_an_error() {
    let (mut s, square) = board_with_square();
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    assert!(s.execute(AGAIN, &json!({"artboards": true})).is_err(), "the last transform moved an object");
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0}));
    run(&mut s, "select.none", json!({}));
    let before = last_transform(&s);
    assert!(s.execute(AGAIN, &json!({"artboards": false})).is_err(), "nothing is selected");
    assert_eq!((corners(&s), object_lefts(&s)), (vec![(900.0, 0.0)], vec![110.0]));
    assert_eq!(last_transform(&s), before);
}

/// Options given to Transform Again replace those of the move, and a value that is not true or false is refused.
#[test]
fn given_options_replace_those_of_the_move() {
    let (mut s, square) = board_with_square();
    run(&mut s, "object.setProps", json!({"ids": [square.0], "locked": true}));
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0, "copy": true, "moveArt": true, "lockedAndHidden": true}));
    assert_eq!(object_lefts(&s), [100.0, 1000.0]);
    for key in ["artboards", "lockedAndHidden", "copy"] {
        let err = s.execute(AGAIN, &json!({key: "no"})).unwrap_err().to_string();
        assert!(err.contains(key), "{err}");
    }
    run(&mut s, AGAIN, json!({"copy": false, "lockedAndHidden": false}));
    assert_eq!(corners(&s), [(0.0, 0.0), (1800.0, 0.0)], "the copy moves");
    assert_eq!(object_lefts(&s), [100.0, 1000.0], "the locked art stays");
}

#[test]
fn a_repeat_moves_the_artboards_that_are_left_unless_one_is_locked() {
    let (mut s, _) = board_with_square();
    run(&mut s, "artboard.new", json!({"x": 2000, "y": 0, "width": 100, "height": 100}));
    run(&mut s, "artboard.move", json!({"indices": [0, 1], "dx": 0, "dy": 700}));
    run(&mut s, "artboard.delete", json!({"index": 0}));
    run(&mut s, AGAIN, json!({}));
    assert_eq!(corners(&s), [(2000.0, 1400.0)]);
    let before = last_transform(&s);
    run(&mut s, "artboard.setProps", json!({"index": 0, "locked": true}));
    assert!(s.execute(AGAIN, &json!({})).is_err(), "the artboard is locked");
    assert_eq!((corners(&s), last_transform(&s)), (vec![(2000.0, 1400.0)], before));
}

#[test]
fn a_perspective_transform_is_repeated_when_it_came_last_or_is_asked_for() {
    let (mut s, _) = super::persp_select::persp_session();
    run(&mut s, "perspective.transform", json!({"matrix": [1, 0, 0, 1, 7, 0]}));
    let start = corners(&s);
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 0, "dy": 50}));
    let moved = corners(&s);
    assert_ne!(moved, start);
    let perspective = |s: &Session| s.doc().unwrap().last_perspective.as_ref().map(|p| p["matrix"][4].clone());
    assert_eq!(perspective(&s), None);
    // The second one follows the perspective transform that the first one repeated.
    for p in [json!({"artboards": false}), json!({})] {
        run(&mut s, AGAIN, p);
        assert_eq!((corners(&s), perspective(&s).and_then(|x| x.as_f64())), (moved.clone(), Some(7.0)));
    }
}

/// Only the last preview of an interaction is repeated, not a perspective transform that it replaced.
#[test]
fn a_replaced_perspective_preview_is_not_repeated() {
    let (mut s, _) = super::persp_select::persp_session();
    let start = corners(&s);
    s.begin_interaction("Move Artboard").unwrap();
    s.preview("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 7, 0]})).unwrap();
    s.preview("artboard.move", &json!({"index": 0, "dx": 0, "dy": 50})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().last_perspective, None);
    run(&mut s, AGAIN, json!({}));
    assert_eq!(corners(&s)[0], (start[0].0, start[0].1 + 100.0));
}

/// A canceled drag leaves the repeat before it, live and played back, also when a command ran inside the drag.
#[test]
fn a_canceled_drag_keeps_the_repeat_before_it() {
    let (mut s, square) = board_with_square();
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0}));
    s.begin_interaction("Move Artboard").unwrap();
    s.preview("artboard.move", &json!({"index": 0, "dx": 0, "dy": 50})).unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#ff0000"}));
    s.cancel_interaction().unwrap();
    let mut played = replayed(&s);
    for s in [&mut s, &mut played] {
        assert_eq!(corners(s), [(900.0, 0.0)]);
        run(s, AGAIN, json!({}));
        assert_eq!(corners(s), [(1800.0, 0.0)]);
    }
}

/// The art that the move took by its id goes along again only while it is on the artboard.
#[test]
fn a_repeat_leaves_matched_art_that_has_left_the_artboard() {
    for leaves in [false, true] {
        let (mut s, _) = board_with_square();
        // Its center is on the tall artboard, so only its id takes it along with the first one.
        let art = run(&mut s, "shape.rectangle", json!({"x": 700, "y": 0, "width": 400, "height": 600}))["id"].clone();
        run(&mut s, "artboard.new", json!({"x": 850, "y": 0, "width": 100, "height": 3000}));
        run(&mut s, "artboard.move", json!({"index": 0, "dx": 0, "dy": 900, "moveArt": true, "matchedArt": art}));
        let top = |s: &Session| s.doc().unwrap().doc.node(NodeId(art.as_u64().unwrap())).unwrap().geometric_bounds().unwrap().y0;
        assert_eq!(top(&s), 900.0);
        if leaves {
            let square = [[5000, 900], [5100, 900], [5100, 1000], [5000, 1000]].map(|[x, y]| json!({"x": x, "y": y}));
            run(&mut s, "path.setAnchors", json!({"id": art, "subpaths": [{"anchors": square, "closed": true}]}));
        }
        run(&mut s, AGAIN, json!({"artboards": true}));
        assert_eq!(top(&s), if leaves { 900.0 } else { 1800.0 }, "leaves: {leaves}");
    }
}

/// A committed preview of Transform Again is what the next one repeats, live and played back.
#[test]
fn a_previewed_repeat_is_repeated_from_its_own_copy() {
    let (mut s, _) = board_with_square();
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 900, "dy": 0, "copy": true}));
    s.begin_interaction("Transform Again").unwrap();
    s.preview(AGAIN, &json!({})).unwrap();
    s.commit_interaction().unwrap();
    let mut played = replayed(&s);
    for s in [&mut s, &mut played] {
        run(s, AGAIN, json!({}));
        assert_eq!(corners(s), [(0.0, 0.0), (900.0, 0.0), (1800.0, 0.0), (2700.0, 0.0)]);
    }
}

/// A drag that a command ran inside is journaled as a batch, and its replay repeats the drag too.
#[test]
fn a_replayed_drag_with_a_command_inside_it_is_repeated() {
    let (mut s, square) = board_with_square();
    s.begin_interaction("Move Artboard").unwrap();
    s.preview("artboard.move", &json!({"index": 0, "dx": 900, "dy": 0})).unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#ff0000"}));
    // A move by zero inside the drag leaves what the drag repeats.
    run(&mut s, "artboard.move", json!({"index": 0, "dx": 0, "dy": 0}));
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.last().unwrap().0, "command.batch");
    let mut played = replayed(&s);
    for s in [&mut s, &mut played] {
        run(s, AGAIN, json!({}));
        assert_eq!(corners(s), [(1800.0, 0.0)]);
    }
}
