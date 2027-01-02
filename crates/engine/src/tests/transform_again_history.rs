//! General › Transform Again Follows Undo History (`transformAgainFollowsHistory`). With it on, Undo
//! and Redo put back what Object › Transform › Transform Again repeats as it was on the side of the
//! step they go to. Off (the default), Transform Again repeats the last transformation made. On or
//! off, a canceled undo group or scope puts back the repeat that its journal plays back to.

use serde_json::json;

use super::{rect, session};
use crate::*;

include!("support/transform_again_history.rs");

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
fn steps_after_one_transformation_share_one_copy_of_what_transform_again_repeats() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    for color in ["#ff0000", "#00ff00"] {
        s.execute("paint.setFill", &json!({"color": color})).unwrap();
    }
    s.execute("object.move", &json!({"dx": 0, "dy": 20})).unwrap();
    // Each step keeps what Transform Again repeated before it: the move right, for all three.
    let undo: Vec<_> = s.doc().unwrap().history.undo.iter().collect();
    let [.., red, green, move_down] = undo.as_slice() else { panic!("{} steps", undo.len()) };
    assert_ne!(red.transform_again, history::TransformAgain::default());
    assert!(green.transform_again.shares_with(&red.transform_again), "the second fill shares the first one's copy");
    assert!(move_down.transform_again.shares_with(&red.transform_again), "and so does the move down");
}
