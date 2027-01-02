//! `file.close {index}`: closing a document tab other than the current one keeps the current
//! document current, and closing the current one makes its neighbor current.

use serde_json::json;

use crate::*;

include!("../../../engine/src/tests/support/document_close.rs");

fn order(s: &Session) -> String {
    s.documents().iter().map(DocState::title).collect::<Vec<_>>().join("")
}

fn current(s: &Session) -> String {
    s.active().map(DocState::title).unwrap_or_default()
}

#[test]
fn closing_a_tab_before_the_current_one_keeps_the_current_document() {
    let mut s = four();
    close(&mut s, 0);
    assert_eq!((order(&s), current(&s)), ("BCD".into(), "D".into()));
    assert_eq!(s.active_index(), Some(2));
    assert!(s.set_active(1));
    close(&mut s, 0);
    assert_eq!((order(&s), current(&s)), ("CD".into(), "C".into()));
    assert_eq!(s.active_index(), Some(0));
}

#[test]
fn closing_a_tab_after_the_current_one_keeps_the_current_document() {
    let mut s = four();
    assert!(s.set_active(1));
    close(&mut s, 3);
    assert_eq!((order(&s), current(&s)), ("ABC".into(), "B".into()));
    close(&mut s, 2);
    assert_eq!((order(&s), current(&s)), ("AB".into(), "B".into()));
    assert_eq!(s.active_index(), Some(1));
}

#[test]
fn closing_the_current_tab_makes_its_neighbor_current() {
    let mut s = four();
    assert!(s.set_active(1));
    close(&mut s, 1);
    assert_eq!((order(&s), current(&s)), ("ACD".into(), "C".into()), "the tab that took its place");
    assert!(s.set_active(2));
    close(&mut s, 2);
    assert_eq!((order(&s), current(&s)), ("AC".into(), "C".into()), "the last tab: the one before it");
    s.execute("file.close", &json!({})).unwrap();
    assert_eq!((order(&s), current(&s)), ("A".into(), "A".into()), "without an index, the current one closes");
    close(&mut s, 0);
    assert!(s.active().is_none());
    assert!(s.execute("file.close", &json!({"index": 0})).is_err(), "no document left");
}

/// [`Session::activations`] counts each switch to another document, inside a batch and in a batch that fails too.
#[test]
fn activations_count_each_switch_to_another_document() {
    let mut s = four();
    let switches = |s: &mut Session, id: &str, params: serde_json::Value| {
        let before = s.activations();
        let ok = s.execute(id, &params).is_ok();
        (ok, s.activations() - before)
    };
    let activate = |index: usize| json!({"command": "document.activate", "params": {"index": index}});
    assert_eq!(switches(&mut s, "document.activate", json!({"index": 0})), (true, 1));
    assert_eq!(switches(&mut s, "document.activate", json!({"index": 0})), (true, 0), "the current document again");
    assert_eq!(switches(&mut s, "document.activate", json!({"index": 9})), (false, 0), "no such document");
    assert_eq!(switches(&mut s, "command.batch", json!({"commands": [activate(1), activate(0)]})), (true, 2), "there and back");
    assert_eq!(switches(&mut s, "command.batch", json!({"commands": [activate(1), activate(9)]})), (false, 1), "a failed batch");
    assert_eq!(current(&s), "A", "the failed batch puts the current document back");
    assert_eq!(switches(&mut s, "file.close", json!({"index": 3})), (true, 0), "a document in the back closes");
    assert_eq!(switches(&mut s, "file.close", json!({"index": 0})), (true, 1), "the current document closes");
    assert_eq!(switches(&mut s, "file.new", json!({})), (true, 1), "a new document");
}

#[test]
fn a_bad_index_closes_nothing() {
    let mut s = four();
    assert!(s.set_active(2));
    assert!(s.execute("file.close", &json!({"index": 4})).is_err());
    assert!(!s.close_document(4));
    assert_eq!((order(&s), current(&s)), ("ABCD".into(), "C".into()));
}

/// Close Others keeps the document it is asked for, and Close to the Right keeps it and those before it. Without
/// `index` that is the current one. The current document stays current unless it closes: then the kept one is.
#[test]
fn close_others_and_close_to_the_right_keep_their_document() {
    let (others, right) = ("file.closeOthers", "file.closeToTheRight");
    let rows = [
        (others, json!({}), 1, "B", "B", 3),
        (others, json!({"index": 3}), 1, "D", "D", 3),
        (others, json!({"index": 0, "view": 1}), 0, "A", "A", 3),
        (right, json!({}), 1, "AB", "B", 2),
        (right, json!({"index": 1}), 0, "AB", "A", 2),
        (right, json!({"index": 1}), 3, "AB", "B", 2),
        (right, json!({"index": 3}), 0, "ABCD", "A", 0),
    ];
    for (command, params, active, left, front, closed) in rows {
        let case = format!("{command} {params} with document {active} current");
        let mut s = four();
        assert!(s.set_active(active), "{case}");
        assert_eq!(s.execute(command, &params).unwrap(), json!({"closed": closed}), "{case}");
        assert_eq!((order(&s), current(&s)), (left.into(), front.into()), "{case}");
    }

    let mut one = four();
    one.execute(others, &json!({})).unwrap();
    for command in [others, right] {
        assert_eq!(one.execute(command, &json!({})).unwrap(), json!({"closed": 0}), "{command} with one document");
        assert_eq!((order(&one), current(&one)), ("D".into(), "D".into()), "{command} with one document");
    }
}

/// A document or a view that is not open, and an `index` or a `view` of another type, close nothing.
#[test]
fn close_others_and_close_to_the_right_refuse_a_document_that_is_not_open() {
    for command in ["file.closeOthers", "file.closeToTheRight"] {
        for (params, message) in [
            (json!({"index": 4}), "no such document"),
            (json!({"index": 1, "view": 2}), "no such document"),
            (json!({"view": 0}), "no such document"),
            (json!({"index": "1"}), "`index` must be a non-negative integer"),
            (json!({"index": null}), "`index` must be a non-negative integer"),
            (json!({"view": 1.5}), "`view` must be a non-negative integer"),
        ] {
            let mut s = four();
            assert!(s.set_active(1), "{command} {params}");
            let error = s.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains(message), "{command} {params}: {error}");
            assert_eq!((order(&s), current(&s)), ("ABCD".into(), "B".into()), "{command} {params}");
        }
    }
}

/// In a saved step, a null `index` or `view` reads as left out: the step closes what it closes without them.
#[test]
fn a_null_in_a_saved_close_reads_as_left_out() {
    for (command, params, left) in [
        ("file.close", json!({"index": null}), "ACD"),
        ("file.closeOthers", json!({"index": null, "view": null}), "B"),
        ("file.closeToTheRight", json!({"index": null, "view": null}), "AB"),
    ] {
        let mut s = four();
        assert!(s.set_active(1), "{command}");
        s.replay(command, &params).unwrap();
        assert_eq!(order(&s), left, "{command}");
    }
}

/// A saved step whose params are not an object closes nothing.
#[test]
fn a_saved_close_without_an_object_closes_nothing() {
    for command in ["file.close", "file.closeOthers", "file.closeToTheRight"] {
        let mut s = four();
        assert!(s.set_active(1));
        let error = s.replay(command, &json!([1])).unwrap_err().to_string();
        assert!(error.contains("the params must be an object, not an array"), "{command}: {error}");
        assert_eq!((order(&s), current(&s)), ("ABCD".into(), "B".into()), "{command}");
    }
}
