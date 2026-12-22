//! General › Transform Again Follows Undo History (`transformAgainFollowsHistory`). With it on, Undo
//! and Redo put back what Object › Transform › Transform Again repeats as it was on the side of the
//! step they go to. Off (the default), Transform Again repeats the last transformation made. On or
//! off, a canceled undo group or scope puts back the repeat that its journal plays back to.

use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::PerspectiveGrid;

use super::{rect, session};
use crate::*;

fn follow(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "transformAgainFollowsHistory", "value": on})).unwrap();
}

fn top_left(s: &Session, id: NodeId) -> (f64, f64) {
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    (b.x0, b.y0)
}

/// How far Transform Again moves the selected object `id`.
fn again_moves(s: &mut Session, id: NodeId) -> (f64, f64) {
    let (x0, y0) = top_left(s, id);
    s.execute("object.transformAgain", &json!({})).unwrap();
    let (x1, y1) = top_left(s, id);
    (x1 - x0, y1 - y0)
}

/// A square at (100, 100), moved 10 pt right and then 20 pt down.
fn moved_twice(on: bool) -> (Session, NodeId) {
    let mut s = session();
    follow(&mut s, on);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    (s, id)
}

#[test]
fn the_setting_is_off_by_default() {
    let s = Session::new();
    assert_eq!(s.prefs.to_json()["transformAgainFollowsHistory"], json!(false));
}

#[test]
fn off_undo_leaves_transform_again_on_the_last_transformation_made() {
    let (mut s, id) = moved_twice(false);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 100.0), "the move down is undone");
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0), "Transform Again still moves down");
}

#[test]
fn on_undo_makes_transform_again_repeat_the_step_the_history_ends_on() {
    let (mut s, id) = moved_twice(true);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0), "Transform Again moves right, as the step before");
}

#[test]
fn on_redo_brings_back_the_transformation_it_redoes() {
    let (mut s, id) = moved_twice(true);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 120.0), "the move down is redone");
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0), "Transform Again moves down again");
}

#[test]
fn on_undo_redo_and_undo_again_keep_each_side_of_every_step() {
    let (mut s, id) = moved_twice(true);
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 100.0));
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0), "back on the move right");
}

#[test]
fn on_a_step_that_transforms_nothing_keeps_the_transformation_before_it() {
    let (mut s, id) = moved_twice(true);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0), "undoing the fill leaves the move down");
}

#[test]
fn undoing_a_fill_after_a_zero_distance_move_respects_the_preference() {
    for (on, expected) in [(false, (0.0, 0.0)), (true, (0.0, 20.0))] {
        let (mut s, id) = moved_twice(on);
        s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(again_moves(&mut s, id), expected, "history following is {on}");
    }
}

#[test]
fn on_redo_restores_the_recorded_move_after_a_zero_distance_move() {
    let (mut s, id) = moved_twice(true);
    s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0));
}

#[test]
fn on_undoing_a_fill_keeps_the_last_recorded_perspective_move() {
    use super::persp_select::{persp_session, plane_pts};
    use vectorcraft_tools::distort::perspective::Plane;

    let (mut s, id) = persp_session();
    follow(&mut s, true);
    s.execute("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 7, 0]})).unwrap();
    s.execute("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 0, 0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();

    let before = plane_pts(&s, id, Plane::Right, 0.0);
    s.execute("object.transformAgain", &json!({})).unwrap();
    for (a, b) in before.iter().zip(plane_pts(&s, id, Plane::Right, 0.0)) {
        let moved = b - *a;
        assert!((moved.x - 7.0).abs() < 1e-6 && moved.y.abs() < 1e-6, "{moved:?}");
    }
}

#[test]
fn on_undoing_past_the_first_transformation_leaves_nothing_to_repeat() {
    let (mut s, id) = moved_twice(true);
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(top_left(&s, id), (100.0, 100.0));
    let err = s.execute("object.transformAgain", &json!({})).unwrap_err();
    assert!(err.to_string().contains("no previous transform"), "{err}");
    assert_eq!(top_left(&s, id), (100.0, 100.0), "nothing moved");
}

#[test]
fn on_undo_brings_back_a_perspective_move_and_off_leaves_the_plain_move() {
    let perspective = |on: bool| {
        let (mut s, _) = super::persp_select::persp_session();
        follow(&mut s, on);
        s.execute("perspective.transform", &json!({"matrix": [1, 0, 0, 1, 7, 0]})).unwrap();
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let st = s.doc().unwrap();
        (st.last_perspective.as_ref().map(|p| p["matrix"][4].clone()), st.last_transform.is_some())
    };
    assert_eq!(perspective(true), (Some(json!(7.0)), false), "the perspective move is back");
    assert_eq!(perspective(false), (None, true), "the plain move stays");
}

#[test]
fn turned_on_after_undoing_with_it_off_redo_brings_back_the_redone_step() {
    let (mut s, id) = moved_twice(false);
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    follow(&mut s, true);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0), "the redone move right, not the move down made last");
}

#[test]
fn a_step_recorded_after_undoing_with_it_off_keeps_the_history_state() {
    let (mut s, id) = moved_twice(false);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    follow(&mut s, true);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0), "the state before the fill repeated the move right");
}

#[test]
fn a_transformation_after_undoing_with_it_off_is_what_its_state_repeats() {
    let (mut s, id) = moved_twice(false);
    s.execute("edit.undo", &json!({})).unwrap();
    // The same move down as the undone one.
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    follow(&mut s, true);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0));
}

#[test]
fn the_param_overrides_the_setting_and_the_journal_records_it() {
    let (mut s, id) = moved_twice(false);
    s.execute("edit.undo", &json!({"transformAgainFollowsHistory": true})).unwrap();
    assert_eq!(s.journal.last().unwrap(), &("edit.undo".to_string(), json!({"transformAgainFollowsHistory": true})));
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));

    let (mut s, id) = moved_twice(true);
    s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
    assert_eq!(s.journal.last().unwrap(), &("edit.undo".to_string(), json!({"transformAgainFollowsHistory": false})));
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0));
}

#[test]
fn a_param_that_is_not_true_or_false_is_refused_and_undoes_nothing() {
    for id in ["edit.undo", "edit.redo"] {
        let (mut s, rect_id) = moved_twice(true);
        if id == "edit.redo" {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let before = top_left(&s, rect_id);
        let err = s.execute(id, &json!({"transformAgainFollowsHistory": "yes"})).unwrap_err();
        assert!(err.to_string().contains("transformAgainFollowsHistory"), "{err}");
        assert_eq!(top_left(&s, rect_id), before, "{id} changed nothing");
    }
}

#[test]
fn array_params_are_refused_without_undoing_or_redoing() {
    let (mut s, id) = moved_twice(true);
    let moved = top_left(&s, id);
    let err = s.execute("edit.undo", &json!([])).unwrap_err();
    assert!(err.to_string().contains("edit.undo"), "{err}");
    assert_eq!(top_left(&s, id), moved);

    s.execute("edit.undo", &Value::Null).unwrap();
    let undone = top_left(&s, id);
    assert_ne!(undone, moved);
    let err = s.execute("edit.redo", &json!([])).unwrap_err();
    assert!(err.to_string().contains("edit.redo"), "{err}");
    assert_eq!(top_left(&s, id), undone);

    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(top_left(&s, id), moved);
}

#[test]
fn a_played_back_undo_follows_the_value_it_was_recorded_with() {
    for on in [true, false] {
        let mut s = session();
        follow(&mut s, on);
        rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        let start = s.journal.len();
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.transformAgain", &json!({})).unwrap();
        let steps = s.journal.since(start).to_vec();

        let mut s = session();
        follow(&mut s, !on);
        let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        for (cmd, p) in &steps {
            s.replay(cmd, p).unwrap();
        }
        assert_eq!(top_left(&s, id), if on { (120.0, 100.0) } else { (110.0, 120.0) }, "recorded with the setting {on}");
    }
}

#[test]
fn on_canceling_an_undo_group_brings_back_what_transform_again_repeated_before_it() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 100.0));
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));
}

#[test]
fn on_canceling_an_already_undone_group_restores_the_repeat_after_an_undo_override() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();

    assert_eq!(top_left(&s, id), (110.0, 100.0));
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));
}

#[test]
fn canceling_a_group_with_no_undo_step_leaves_what_its_move_by_0_set() {
    // The journal keeps such a group's entries, so playback repeats the move by 0 too.
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(again_moves(&mut s, id), (0.0, 0.0));
}

#[test]
fn on_canceling_a_group_after_a_move_by_0_in_it_plays_back_as_it_ran() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let start = s.journal.len();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    let live = top_left(&s, id);
    assert_eq!(live, (120.0, 100.0), "the journal drops the move by 0 with the group");
    let steps = s.journal.since(start).to_vec();

    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    for (cmd, p) in &steps {
        s.replay(cmd, p).unwrap();
    }
    assert_eq!(top_left(&s, id), live);
}

#[test]
fn on_a_played_back_group_cancel_repeats_what_it_did_live() {
    for undone_first in [false, true] {
        let mut s = session();
        follow(&mut s, true);
        let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        let start = s.journal.len();
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
        // Undo kept Transform Again on the move down while the history state repeats the move right.
        s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
        if undone_first {
            s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
        }
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        s.execute("object.transformAgain", &json!({})).unwrap();
        let live = top_left(&s, id);
        assert_eq!(live, (110.0, 100.0), "undone first {undone_first}: the move by 0 from before the group");
        let steps = s.journal.since(start).to_vec();

        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        for (cmd, p) in &steps {
            s.replay(cmd, p).unwrap();
        }
        assert_eq!(top_left(&s, id), live, "undone first {undone_first}");
    }
}

#[test]
fn on_canceling_a_group_keeps_an_older_step_undone_in_it_and_what_that_state_repeats() {
    let (mut s, id) = moved_twice(true);
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 100.0), "the move down stays undone");
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));
}

#[test]
fn on_canceling_a_group_edit_after_undoing_an_older_step_plays_back_as_it_ran() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let start = s.journal.len();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 100.0));
    s.execute("object.transformAgain", &json!({})).unwrap();
    let live = top_left(&s, id);
    assert_eq!(live, (120.0, 100.0), "Transform Again repeats the move right");

    let steps = s.journal.since(start).to_vec();
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    for (cmd, p) in &steps {
        s.replay(cmd, p).unwrap();
    }
    assert_eq!(top_left(&s, id), live);
}

#[test]
fn canceling_a_group_after_undoing_an_older_step_with_follow_off_plays_back_as_it_ran() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let start = s.journal.len();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": -30, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
    s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    let (x, y) = top_left(&s, id);
    assert_eq!((x, y), (110.0, 100.0));
    s.execute("object.transformAgain", &json!({})).unwrap();
    let live = top_left(&s, id);
    assert_eq!(live, (x, y + 20.0), "Transform Again repeats the move down");

    let steps = s.journal.since(start).to_vec();
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    for (cmd, p) in &steps {
        s.replay(cmd, p).unwrap();
    }
    assert_eq!(top_left(&s, id), live);
}

#[test]
fn undo_during_a_drag_that_real_time_drawing_left_unapplied_journals_the_setting() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = session();
    follow(&mut s, true);
    s.prefs.real_time_drawing = false;
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("select.none", &json!({})).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("rectangle", view).unwrap();
    let start = s.journal.len();
    for (kind, x, y) in [(PointerKind::Down, 300.0, 300.0), (PointerKind::Drag, 350.0, 340.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    s.execute("edit.undo", &json!({})).unwrap();
    let undo = s.journal.since(start).iter().find(|(cmd, _)| cmd == "edit.undo").cloned();
    assert_eq!(undo.map(|(_, p)| p["transformAgainFollowsHistory"].clone()), Some(json!(true)));
}

#[test]
fn canceling_a_scope_puts_back_exactly_what_transform_again_repeated_before_it() {
    // An Undo that kept Transform Again on the move down, then a canceled scope (a panel scrub):
    // the journal drops the scope's entries, so the move down is what playback repeats too.
    let (mut s, id) = moved_twice(true);
    s.execute("edit.undo", &json!({"transformAgainFollowsHistory": false})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!(top_left(&s, id), (110.0, 100.0), "the scope's move is taken back");
    assert_eq!(again_moves(&mut s, id), (0.0, 20.0));
}

#[test]
fn on_canceling_a_scope_inside_an_undo_group_brings_back_what_transform_again_repeated_before_it() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!(top_left(&s, id), (110.0, 100.0), "the scope's move down is taken back");
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));
}

/// Where the object `id` is, and how far Transform Again moves it (`None`: nothing to repeat).
fn place_and_repeat(s: &mut Session, id: NodeId) -> ((f64, f64), Option<(f64, f64)>) {
    let (x0, y0) = top_left(s, id);
    let repeated = s.execute("object.transformAgain", &json!({})).is_ok();
    let (x1, y1) = top_left(s, id);
    ((x0, y0), repeated.then_some((x1 - x0, y1 - y0)))
}

/// Run `steps` on a square at (100, 100) with the preference `on`, then check that the square and what
/// Transform Again repeats end as `expected`, both live and when the journal plays back. `Begin`
/// and `Cancel` open and cancel an undo scope, as a panel's scrubbed field does.
fn ends_live_and_played_back_as(on: bool, steps: &[Step], expected: ((f64, f64), Option<(f64, f64)>)) {
    let mut s = session();
    follow(&mut s, on);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let start = s.journal.len();
    let mut scopes = vec![];
    for step in steps {
        match step {
            Step::Begin => scopes.push(s.begin_undo_scope().unwrap()),
            Step::Cancel => s.end_undo_scope(scopes.pop().unwrap(), true),
            Step::Run(cmd, p) => {
                s.execute(cmd, p).unwrap();
            }
        }
    }
    let entries = s.journal.since(start).to_vec();
    let mut played = session();
    let played_id = rect(&mut played, 100.0, 100.0, 50.0, 50.0);
    for (cmd, p) in &entries {
        played.replay(cmd, p).unwrap();
    }
    assert_eq!(place_and_repeat(&mut s, id), expected, "live, with the setting {on}: {steps:?}");
    assert_eq!(place_and_repeat(&mut played, played_id), expected, "played back, with the setting {on}: {entries:?}");
}

#[derive(Debug)]
enum Step {
    Begin,
    Cancel,
    Run(&'static str, Value),
}

fn moves(dx: i32, dy: i32) -> Step {
    Step::Run("object.move", json!({"dx": dx, "dy": dy}))
}

fn undo(follow: bool) -> Step {
    Step::Run("edit.undo", json!({"transformAgainFollowsHistory": follow}))
}

fn redo(follow: bool) -> Step {
    Step::Run("edit.redo", json!({"transformAgainFollowsHistory": follow}))
}

fn begin_group() -> Step {
    Step::Run("edit.undoGroup.begin", json!({}))
}

fn cancel_group() -> Step {
    Step::Run("edit.undoGroup.end", json!({"cancel": true}))
}

#[test]
fn a_canceled_move_is_not_repeated_with_the_setting_on_or_off() {
    for on in [false, true] {
        let right = ((110.0, 100.0), Some((10.0, 0.0)));
        ends_live_and_played_back_as(on, &[moves(10, 0), begin_group(), moves(0, 20), cancel_group()], right);
        ends_live_and_played_back_as(on, &[moves(10, 0), Step::Begin, moves(0, 20), Step::Cancel], right);
        ends_live_and_played_back_as(on, &[moves(10, 0), begin_group(), Step::Begin, moves(0, 20), Step::Cancel], right);
        let in_group = [moves(10, 0), begin_group(), moves(3, 0), Step::Begin, moves(0, 20), Step::Cancel];
        ends_live_and_played_back_as(on, &in_group, ((113.0, 100.0), Some((3.0, 0.0))));
        ends_live_and_played_back_as(on, &[Step::Begin, moves(0, 20), Step::Cancel], ((100.0, 100.0), None));
    }
}

#[test]
fn a_canceled_scope_repeats_what_an_undo_and_redo_of_an_older_step_in_it_left() {
    for on in [false, true] {
        let steps = [moves(10, 0), begin_group(), Step::Begin, undo(true), redo(false), moves(0, 20), Step::Cancel];
        ends_live_and_played_back_as(on, &steps, ((110.0, 100.0), None));
        // The history state before the group repeats the move right, not the move by 0 made after it.
        let steps = [moves(10, 0), moves(0, 0), begin_group(), Step::Begin, undo(false), redo(true), moves(0, 20), Step::Cancel];
        ends_live_and_played_back_as(on, &steps, ((110.0, 100.0), Some((10.0, 0.0))));
        // An Undo and Redo before the scope have already changed what it puts back.
        let steps = [moves(10, 0), begin_group(), undo(true), redo(false), moves(0, 0), Step::Begin, moves(0, 20), Step::Cancel];
        ends_live_and_played_back_as(on, &steps, ((110.0, 100.0), Some((0.0, 0.0))));
    }
}

#[test]
fn a_canceled_scope_keeps_an_older_step_undone_in_it() {
    for on in [false, true] {
        let steps = |follow| [moves(10, 0), moves(3, 0), begin_group(), Step::Begin, undo(follow), moves(0, 20), Step::Cancel];
        ends_live_and_played_back_as(on, &steps(true), ((110.0, 100.0), Some((10.0, 0.0))));
        ends_live_and_played_back_as(on, &steps(false), ((110.0, 100.0), Some((3.0, 0.0))));
        let batch = Step::Run(
            "command.batch",
            json!({"commands": [
                {"command": "edit.undo", "params": {"transformAgainFollowsHistory": true}},
                {"command": "object.move", "params": {"dx": 0, "dy": 20}},
            ]}),
        );
        let steps = [moves(10, 0), moves(3, 0), begin_group(), Step::Begin, batch, Step::Cancel];
        ends_live_and_played_back_as(on, &steps, ((110.0, 100.0), Some((10.0, 0.0))));
    }
}

#[test]
fn a_canceled_scope_selects_what_the_undo_and_redo_it_keeps_play_back_to() {
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        let b = rect(&mut s, 300.0, 100.0, 50.0, 50.0);
        for dx in [10, 10] {
            s.execute("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
        }
        (s, a, b)
    };
    // What the scope does before its canceled move, where `None` selects the other object, and how far
    // its Undos and Redos leave the second object moved.
    let (undo, redo) = (Some("edit.undo"), Some("edit.redo"));
    let scopes: [(&[Option<&str>], f64); 6] = [
        (&[undo, None], 10.0),
        (&[None, undo], 10.0),
        (&[None, undo, redo], 20.0),
        (&[undo, None, undo, redo], 10.0),
        (&[undo, undo, None, redo], 10.0),
        (&[undo, undo, redo, None, undo, redo, redo], 20.0),
    ];
    for (commands, left) in scopes {
        let (mut s, a, b) = setup();
        let start = s.journal.len();
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        let scope = s.begin_undo_scope().unwrap();
        for cmd in commands {
            match cmd {
                Some(cmd) => s.execute(cmd, &json!({})).unwrap(),
                None => s.execute("select.set", &json!({"ids": [a.0]})).unwrap(),
            };
        }
        s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
        s.end_undo_scope(scope, true);
        let entries = s.journal.since(start).to_vec();

        let (mut played, ..) = setup();
        for (cmd, p) in &entries {
            played.replay(cmd, p).unwrap();
        }
        for mut s in [s, played] {
            assert_eq!(s.doc().unwrap().selection.objects, [b], "{entries:?}");
            // The steps on both sides select it as well.
            for (there, back) in [("edit.undo", "edit.redo"), ("edit.redo", "edit.undo")] {
                if s.execute(there, &json!({})).is_ok() {
                    assert_eq!(s.doc().unwrap().selection.objects, [b], "{there}: {entries:?}");
                    s.execute(back, &json!({})).unwrap();
                }
            }
            s.execute("object.transformAgain", &json!({})).unwrap();
            assert_eq!((top_left(&s, a), top_left(&s, b)), ((100.0, 100.0), (310.0 + left, 100.0)), "{entries:?}");
        }
    }
}

#[test]
fn a_canceled_scope_drops_an_undo_and_redo_that_went_past_the_groups_own_step() {
    for on in [false, true] {
        let past = |cancel_all: bool| {
            let mut steps = vec![moves(10, 0), begin_group(), moves(3, 0), Step::Begin];
            steps.extend([undo(true), undo(true), redo(false), redo(false), moves(0, 20), Step::Cancel]);
            if cancel_all {
                steps.push(cancel_group());
            }
            steps
        };
        ends_live_and_played_back_as(on, &past(false), ((113.0, 100.0), Some((3.0, 0.0))));
        ends_live_and_played_back_as(on, &past(true), ((110.0, 100.0), Some((10.0, 0.0))));
        // The same Undo and Redo of the older step as steps of a batch.
        let batch = Step::Run(
            "command.batch",
            json!({"commands": [
                {"command": "edit.undo", "params": {"transformAgainFollowsHistory": true}},
                {"command": "edit.redo", "params": {"transformAgainFollowsHistory": false}},
            ]}),
        );
        let steps = [moves(10, 0), begin_group(), moves(3, 0), Step::Begin, undo(true), batch, redo(false), moves(0, 20), Step::Cancel];
        ends_live_and_played_back_as(on, &steps, ((113.0, 100.0), Some((3.0, 0.0))));
    }
}

#[test]
fn a_canceled_scope_drops_what_it_changed_without_an_undo_step() {
    let shown = |s: &Session| PerspectiveGrid::current(&s.doc().unwrap().doc).visible;
    for toggled_at in 0..3 {
        let mut s = session();
        follow(&mut s, true);
        let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        for dx in [10, 3] {
            s.execute("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
        }
        let before = shown(&s);
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        let scope = s.begin_undo_scope().unwrap();
        for step in 0..3 {
            if step == toggled_at {
                s.execute("perspective.grid.show", &json!({})).unwrap();
            }
            if step < 2 {
                s.execute("edit.undo", &json!({})).unwrap();
            }
        }
        s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
        s.end_undo_scope(scope, true);
        assert_eq!((shown(&s), top_left(&s, a)), (before, (100.0, 100.0)), "toggled before step {toggled_at}");
    }
    // The Undo takes back a step that showed the grid, which the scope has hidden already.
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("perspective.grid.preset", &json!({"kind": 1})).unwrap();
    assert_eq!((shown(&s), s.doc().unwrap().history.undo.len()), (true, steps + 1));
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!((shown(&s), top_left(&s, a)), (false, (100.0, 100.0)));
}

/// The first Undo goes to a document without the current brush, so none stays current, also when the
/// next Undo brings back a brush of that name.
#[test]
fn a_canceled_scope_leaves_the_current_brush_that_its_undos_left() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let ink = json!({"type": "calligraphic", "name": "Ink"});
    s.execute("brush.new", &ink).unwrap();
    s.execute("brush.setCurrent", &json!({"name": null})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("brush.delete", &json!({"name": "Ink"})).unwrap();
    s.execute("brush.new", &ink).unwrap();
    s.execute("brush.setCurrent", &json!({"name": "Ink"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "the deletion and the new brush are the steps");
    let current = |s: &mut Session| s.execute("brush.list", &json!({})).unwrap()["current"].clone();
    assert_eq!(current(&mut s), json!("Ink"));
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(current(&mut s), Value::Null);
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!((current(&mut s), top_left(&s, a)), (Value::Null, (100.0, 100.0)));
}

#[test]
fn an_undo_group_keeps_what_undos_left_only_while_a_joined_scope_is_open() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    let kept = |s: &Session| s.doc().unwrap().undo_group.as_ref().map(|g| g.moved_states.len());
    let undo_redo = |s: &mut Session| {
        for cmd in ["edit.undo", "edit.redo"] {
            s.execute(cmd, &json!({})).unwrap();
        }
    };
    undo_redo(&mut s);
    assert_eq!(kept(&s), Some(0), "no scope is open");
    let outer = s.begin_undo_scope().unwrap();
    undo_redo(&mut s);
    let inner = s.begin_undo_scope().unwrap();
    undo_redo(&mut s);
    s.end_undo_scope(inner, true);
    assert_eq!(kept(&s), Some(4), "the outer scope can still be canceled");
    s.end_undo_scope(outer, false);
    assert_eq!(kept(&s), Some(0), "no scope is open any more");
    undo_redo(&mut s);
    assert_eq!(kept(&s), Some(0));
}

#[test]
fn ending_a_scope_leaves_a_later_undo_group_alone() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    let old = s.begin_undo_scope().unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.end_undo_scope(old, true);
    assert_eq!(top_left(&s, a), (113.0, 100.0), "the old scope's group has closed");
    let scopes = s.doc().unwrap().undo_group.as_ref().map(|g| g.joined_scopes.len());
    assert_eq!(scopes, Some(1), "the later group's own scope is still open");
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!(top_left(&s, a), (113.0, 100.0));
}

#[test]
fn ending_a_scope_that_opened_a_group_leaves_a_later_group_open() {
    for cancel in [true, false] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        let old = s.begin_undo_scope().unwrap();
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("edit.undoGroup.end", &json!({})).unwrap();
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
        s.end_undo_scope(old, cancel);
        assert_eq!(top_left(&s, a), (113.0, 100.0), "the old scope's group has closed");
        assert!(s.doc().unwrap().undo_group.is_some(), "the later group is still open");
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        assert_eq!(top_left(&s, a), (110.0, 100.0), "the later group cancels its own edit only");
    }
}

#[test]
fn a_canceled_scope_puts_back_the_selection_of_the_steps_it_undid_and_redid() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let b = rect(&mut s, 300.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    // Redo keeps the selection it leaves in the step, here the other object.
    for cmd in ["edit.undo", "edit.undo", "select", "edit.redo", "select", "edit.redo"] {
        let (cmd, p) = if cmd == "select" { ("select.set", json!({"ids": [a.0]})) } else { (cmd, json!({})) };
        s.execute(cmd, &p).unwrap();
    }
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    s.end_undo_scope(scope, true);
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    for left in [310.0, 300.0] {
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((s.doc().unwrap().selection.objects.clone(), top_left(&s, b)), (vec![b], (left, 100.0)));
    }
}

/// The other document's entries come first in the journal, so dropping them moves the scope's entries.
#[test]
fn a_canceled_scope_drops_its_undos_and_redos_after_another_document_cancels_its_own_scope() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let other = s.begin_undo_scope().unwrap();
    for _ in 0..2 {
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    }
    s.execute("file.new", &json!({})).unwrap();
    let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.begin_undo_group();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    for cmd in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
        s.execute(cmd, &json!({})).unwrap();
    }
    let entries = s.journal.len();
    s.end_undo_scope(other, true);
    assert_eq!(s.journal.len(), entries - 2, "the other document's moves left the journal");
    s.end_undo_scope(scope, true);
    s.end_undo_group(false);
    assert_eq!(top_left(&s, b), (113.0, 100.0));
    let left: Vec<_> = s.journal.since(0).iter().filter(|(cmd, _)| matches!(cmd.as_str(), "edit.undo" | "edit.redo")).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_canceled_scope_keeps_the_tab_switch_of_a_batch_whose_undo_and_redo_it_drops() {
    let setup = || {
        let mut s = session();
        follow(&mut s, true);
        let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        (s, a, b)
    };
    let run = |s: &mut Session, steps: &[Step]| {
        for step in steps {
            let Step::Run(cmd, p) = step else { panic!("{step:?} is not a command") };
            s.execute(cmd, p).unwrap();
        }
    };
    let (mut s, a, b) = setup();
    let start = s.journal.len();
    run(&mut s, &[Step::Run("document.activate", json!({"index": 0})), begin_group(), moves(3, 0)]);
    let scope = s.begin_undo_scope().unwrap();
    // The batch undoes and redoes the older step, then leaves the other document active.
    let batch = json!({"commands": [
        {"command": "edit.undo", "params": {"transformAgainFollowsHistory": true}},
        {"command": "edit.redo", "params": {"transformAgainFollowsHistory": false}},
        {"command": "document.activate", "params": {"index": 1}},
    ]});
    run(&mut s, &[undo(true), Step::Run("command.batch", batch), moves(0, 7)]);
    run(&mut s, &[Step::Run("document.activate", json!({"index": 0})), redo(false), moves(0, 20)]);
    s.end_undo_scope(scope, true);
    let entries = s.journal.since(start).to_vec();

    let (mut played, played_a, played_b) = setup();
    for (cmd, p) in &entries {
        played.replay(cmd, p).unwrap();
    }
    for (mut s, a, b) in [(s, a, b), (played, played_a, played_b)] {
        assert_eq!(s.active_index(), Some(0), "{entries:?}");
        assert_eq!(place_and_repeat(&mut s, a), ((113.0, 100.0), Some((3.0, 0.0))), "{entries:?}");
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        assert_eq!(place_and_repeat(&mut s, b), ((105.0, 107.0), Some((0.0, 7.0))), "{entries:?}");
    }
    assert!(entries.iter().all(|(cmd, _)| !matches!(cmd.as_str(), "edit.undo" | "edit.redo" | "command.batch")), "{entries:?}");
}

#[test]
fn on_undoing_a_script_run_brings_back_what_transform_again_repeated_before_it() {
    let mut s = session();
    follow(&mut s, true);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("script.run", &json!({"source": "vc.run('object.move', {dx: 0, dy: 20});", "name": "t.js"})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 120.0), "the script moved down");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));
}

#[test]
fn on_undoing_transform_again_brings_back_what_it_repeated() {
    let (mut s, id) = moved_twice(true);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(top_left(&s, id), (110.0, 100.0));
    assert_eq!(again_moves(&mut s, id), (10.0, 0.0));
}

#[test]
fn on_a_played_back_group_cancel_with_another_document_active_repeats_what_it_did_live() {
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
        s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 0})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        (s, a, b)
    };

    let (mut s, a, b) = setup();
    follow(&mut s, true);
    let start = s.journal.len();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 30})).unwrap();
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    let steps = s.journal.since(start).to_vec();

    let (mut played, played_a, played_b) = setup();
    for (cmd, p) in &steps {
        played.replay(cmd, p).unwrap();
    }

    for (mut s, a, b) in [(s, a, b), (played, played_a, played_b)] {
        assert_eq!(s.active_index(), Some(1));
        assert_eq!(top_left(&s, b), (100.0, 120.0));
        assert_eq!(again_moves(&mut s, b), (0.0, 0.0), "the active document still repeats the move by 0");
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        assert_eq!(top_left(&s, a), (110.0, 100.0));
        assert_eq!(again_moves(&mut s, a), (0.0, 0.0), "the canceled document repeats the move by 0 from before the group");
    }
}

#[test]
fn steps_after_one_transformation_share_one_copy_of_what_transform_again_repeats() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    for color in ["#ff0000", "#00ff00"] {
        s.execute("paint.setFill", &json!({"color": color})).unwrap();
    }
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    // Each step keeps what Transform Again repeated before it: the move right, for all three.
    let undo = &s.doc().unwrap().history.undo;
    let [.., red, green, move_down] = undo.as_slice() else { panic!("{} steps", undo.len()) };
    assert_ne!(red.transform_again, history::TransformAgain::default());
    assert!(green.transform_again.shares_with(&red.transform_again), "the second fill shares the first one's copy");
    assert!(move_down.transform_again.shares_with(&red.transform_again), "and so does the move down");
}
