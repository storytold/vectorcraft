//! Selection command results and validation for agent callers (#784).

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{EngineError, Session};

fn session() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let mut rectangle =
        |x| NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    let a = rectangle(0);
    let b = rectangle(20);
    (s, a, b)
}

#[test]
fn selection_commands_reject_invalid_ids_without_changing_state() {
    for command in ["select.set", "select.add", "select.toggle", "select.remove"] {
        let (mut s, a, b) = session();
        s.execute("select.set", &json!({"ids": [b.0, a.0]})).unwrap();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
        s.execute("select.key", &json!({"id": b.0})).unwrap();
        for invalid in [json!(999), json!(-1), json!(2.5), json!("2"), Value::Null, json!(true), json!(u64::MAX)] {
            let selection = s.active().unwrap().selection.clone();
            let revision = s.active().unwrap().revision;
            let journal = s.journal.clone();
            let error = s.execute(command, &json!({"ids": [b.0, invalid]})).unwrap_err();
            assert!(matches!(error, EngineError::BadParams { .. }), "{command}: {error}");
            assert!(error.to_string().contains(&invalid.to_string()), "the error must identify {invalid}: {error}");
            assert_eq!(s.active().unwrap().selection, selection, "{command}: {invalid}");
            assert_eq!(s.active().unwrap().revision, revision);
            assert_eq!(s.journal, journal);
        }
    }
}

#[test]
fn selection_commands_require_an_id_array() {
    for command in ["select.set", "select.add", "select.toggle", "select.remove"] {
        let (mut s, _, _) = session();
        for params in [json!({}), json!({"ids": null}), json!({"ids": 2}), json!({"ids": "2"}), json!({"ids": true})] {
            let selection = s.active().unwrap().selection.clone();
            assert!(matches!(s.execute(command, &params), Err(EngineError::BadParams { .. })), "{command}: {params}");
            assert_eq!(s.active().unwrap().selection, selection);
        }
    }
}

#[test]
fn a_child_selected_before_its_group_lists_the_group_rows_that_edits_reach() {
    let (mut s, other, child) = session();
    s.execute("select.set", &json!({"ids": [child.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [other.0, child.0], "effect": "distort.twist", "item": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [child.0, group, other.0]})).unwrap();
    assert_eq!(s.first_appearance_subject().map(|n| n.id), Some(NodeId(group)));
    let listed: Vec<_> = s.appearance_selection().map(|n| n.id).collect();
    assert_eq!(listed, [NodeId(group), other]);
    // The group has no rows of its own, so the child's row 0 cannot become the active row.
    let before = s.doc().unwrap().doc.clone();
    let revision = s.doc().unwrap().revision;
    let journal = s.journal.clone();
    let err = s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap_err();
    assert!(err.to_string().contains("no appearance item 0"), "{err}");
    assert_eq!(s.appearance_item(), None);
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().revision, revision);
    assert_eq!(s.journal, journal);
}

#[test]
fn selection_commands_report_the_resulting_selection() {
    let (mut s, a, b) = session();
    assert_eq!(s.execute("select.set", &json!({"ids": [b.0, a.0, b.0]})).unwrap(), json!({"count": 2, "ids": [b.0, a.0]}));
    assert_eq!(s.execute("select.set", &json!({"ids": []})).unwrap(), json!({"count": 0, "ids": []}));
    assert_eq!(s.execute("select.add", &json!({"ids": [a.0, a.0]})).unwrap(), json!({"count": 1, "ids": [a.0]}));
    assert_eq!(s.execute("select.add", &json!({"ids": [b.0]})).unwrap(), json!({"count": 2, "ids": [a.0, b.0]}));
    assert_eq!(s.execute("select.toggle", &json!({"id": a.0})).unwrap(), json!({"count": 1, "ids": [b.0]}));
    assert_eq!(s.execute("select.toggle", &json!({"ids": [b.0, a.0]})).unwrap(), json!({"count": 1, "ids": [a.0]}));
    for command in ["select.add", "select.toggle"] {
        assert_eq!(s.execute(command, &json!({"ids": []})).unwrap(), json!({"count": 1, "ids": [a.0]}));
    }
}

/// `select.add` leaves a partly selected path as it is, and with `whole` it selects it whole.
#[test]
fn add_with_whole_clears_the_picks_of_a_listed_path() {
    let (mut s, a, b) = session();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]]})).unwrap();
    s.execute("select.segments", &json!({"id": b.0, "segments": [[0, 1]], "mode": "add"})).unwrap();
    let before = s.active().unwrap().selection.clone();
    assert_eq!((before.anchors.len(), before.segments.len()), (2, 1));
    for params in [json!({"ids": [a.0, b.0]}), json!({"ids": [a.0, b.0], "whole": false}), json!({"ids": [], "whole": true})] {
        s.execute("select.add", &params).unwrap();
        assert_eq!(s.active().unwrap().selection, before, "{params}");
    }
    let error = s.execute("select.add", &json!({"ids": [a.0], "whole": 1})).unwrap_err().to_string();
    assert!(error.contains("`whole` must be true or false"), "{error}");
    assert_eq!(s.active().unwrap().selection, before);
    let result = s.execute("select.add", &json!({"ids": [b.0], "whole": true})).unwrap();
    assert_eq!(result, json!({"count": 2, "ids": [a.0, b.0]}));
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.anchors.get(&a), before.anchors.get(&a));
    assert!(!sel.anchors.contains_key(&b) && sel.segments.is_empty());
}

#[test]
fn toggle_and_add_handle_each_listed_id_in_order() {
    let (mut s, a, b) = session();
    let c = NodeId(s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    // `a` goes off and back on at the end, `b` goes off, and `c` comes on.
    assert_eq!(s.execute("select.toggle", &json!({"ids": [a.0, b.0, c.0, a.0]})).unwrap(), json!({"count": 2, "ids": [c.0, a.0]}));
    assert_eq!(s.execute("select.add", &json!({"ids": [b.0, a.0, b.0]})).unwrap(), json!({"count": 3, "ids": [c.0, a.0, b.0]}));
    // Inverse selects the objects that were not selected, in document order.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("select.inverse", &json!({})).unwrap();
    assert_eq!(s.active().unwrap().selection.objects, [a, c]);
}

#[test]
fn single_id_toggle_validates_before_mutating() {
    let (mut s, a, _) = session();
    for command in ["select.toggle", "select.remove"] {
        for invalid in [json!(999), json!(-1), json!(2.5), json!("2"), Value::Null, json!(true)] {
            let selection = s.active().unwrap().selection.clone();
            assert!(matches!(s.execute(command, &json!({"id": invalid})), Err(EngineError::BadParams { .. })), "{command}: {invalid}");
            assert_eq!(s.active().unwrap().selection, selection);
        }
        // A malformed array must not silently fall back to a valid single id.
        assert!(s.execute(command, &json!({"ids": "bad", "id": a.0})).is_err());
    }
}

/// Direct Selection's Shift-click on a member of a selected group: `select.remove` deselects the
/// member and keeps the group's other objects selected, and `select.anchors` with mode toggle on
/// one of the member's anchors deselects only that anchor.
#[test]
fn remove_and_anchor_toggle_open_a_selected_group() {
    let (mut s, a, b) = session();
    let c = NodeId(s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let reset = |s: &mut Session| s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    reset(&mut s);
    assert_eq!(s.execute("select.remove", &json!({"id": b.0})).unwrap(), json!({"count": 2, "ids": [a.0, c.0]}));
    assert_eq!(s.execute("select.remove", &json!({"id": b.0})).unwrap(), json!({"count": 2, "ids": [a.0, c.0]}), "b is not selected");
    assert_eq!(s.execute("select.remove", &json!({"ids": [c.0]})).unwrap(), json!({"count": 1, "ids": [a.0]}));
    // A member selected beside its group (as Group Selection leaves it) leaves the selection with the group.
    s.execute("select.set", &json!({"ids": [group.0, b.0]})).unwrap();
    assert_eq!(s.execute("select.remove", &json!({"id": b.0})).unwrap(), json!({"count": 2, "ids": [a.0, c.0]}));
    reset(&mut s);
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "toggle"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.objects, [a, b, c]);
    assert_eq!(sel.partial(a), Some(&[(0, 0), (0, 2), (0, 3)].into()), "the other anchors of a stay selected");
    assert_eq!((sel.partial(b), sel.partial(c)), (None, None), "b and c stay selected whole");
    // A second Shift-click, on an anchor of b, deselects only that anchor of b.
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 2]], "mode": "toggle"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.objects, [a, b, c]);
    assert_eq!(sel.partial(a), Some(&[(0, 0), (0, 2), (0, 3)].into()));
    assert_eq!(sel.partial(b), Some(&[(0, 0), (0, 1), (0, 3)].into()), "the other anchors of b stay selected");
    assert_eq!(sel.partial(c), None);
    // A member whose own anchors were picked while its group stays selected keeps them: a
    // Shift-click on another of its anchors adds only that anchor.
    reset(&mut s);
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "toggle"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.partial(a), Some(&[(0, 0), (0, 1)].into()), "only the clicked anchor of a joins its picked one");
    assert_eq!((sel.objects.len(), sel.partial(b), sel.partial(c)), (3, None, None), "b and c stay selected whole");
    // An anchor of a path that is not selected joins the selection by itself.
    let d = NodeId(s.execute("shape.rectangle", &json!({"x": 60, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": d.0, "anchors": [[0, 1]], "mode": "toggle"})).unwrap();
    assert_eq!(s.active().unwrap().selection.partial(d), Some(&[(0, 1)].into()));
}

#[test]
fn remove_preserves_order_for_nested_targets() {
    let (mut s, a, b) = session();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());

    s.execute("select.remove", &json!({"ids": [a.0, group.0]})).unwrap();
    assert_eq!(s.active().unwrap().selection.objects, [b]);

    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("select.remove", &json!({"ids": [group.0, a.0]})).unwrap();
    assert!(s.active().unwrap().selection.objects.is_empty());
}

/// An Alt-drag of the Lasso round anchors of a group selected whole, and a Shift-drag of Direct
/// Selection's marquee round them: `select.anchorsMany` with mode subtract or toggle deselects
/// those anchors, and the rest of the group stays selected and moves without them.
#[test]
fn anchors_taken_out_of_a_selected_group_stay_in_place() {
    for mode in ["subtract", "toggle"] {
        let (mut s, a, b) = session();
        let c = NodeId(s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let many = |s: &mut Session, items: Value| s.execute("select.anchorsMany", &json!({"items": items, "mode": mode}));
        let every = json!([[0, 0], [0, 1], [0, 2], [0, 3]]);
        let at = |s: &Session, id: NodeId| {
            let path = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap();
            path.anchors().map(|(_, _, p)| (p.p.x, p.p.y)).collect::<Vec<_>>()
        };
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        // An item that names none of the path's anchors leaves the group selected.
        for none in [json!([]), json!([[0, 9], [3, 0]])] {
            many(&mut s, json!([{"id": a.0, "anchors": none}])).unwrap();
            assert_eq!(s.active().unwrap().selection.objects, [group], "{mode}");
        }
        // One anchor of a and two of b, then every anchor of c.
        many(&mut s, json!([{"id": a.0, "anchors": [[0, 0]]}, {"id": b.0, "anchors": [[0, 1], [0, 2]]}])).unwrap();
        let sel = &s.active().unwrap().selection;
        assert_eq!(sel.objects, [a, b, c], "{mode}");
        assert_eq!(sel.partial(a), Some(&[(0, 1), (0, 2), (0, 3)].into()), "{mode}");
        assert_eq!(sel.partial(b), Some(&[(0, 0), (0, 3)].into()), "{mode}");
        assert_eq!(sel.partial(c), None, "{mode}: c stays selected whole");
        let before = [a, b, c].map(|id| at(&s, id));
        s.execute("object.nudge", &json!({"dx": 5, "dy": 7})).unwrap();
        let picked = [[false, true, true, true], [true, false, false, true], [true; 4]];
        for ((id, was), picked) in [a, b, c].into_iter().zip(before).zip(picked) {
            let want: Vec<_> = was.into_iter().zip(picked).map(|((x, y), p)| if p { (x + 5.0, y + 7.0) } else { (x, y) }).collect();
            assert_eq!(at(&s, id), want, "{mode}: {id:?}");
        }
        // A member that loses every anchor leaves the selection.
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        many(&mut s, json!([{"id": b.0, "anchors": every}])).unwrap();
        assert_eq!(s.active().unwrap().selection.objects, [a, c], "{mode}");
        // A member selected beside its group leaves the group too.
        s.execute("select.set", &json!({"ids": [group.0, b.0]})).unwrap();
        many(&mut s, json!([{"id": b.0, "anchors": [[0, 0]]}])).unwrap();
        let sel = &s.active().unwrap().selection;
        assert_eq!((&sel.objects, sel.partial(b)), (&vec![a, c, b], Some(&[(0, 1), (0, 2), (0, 3)].into())), "{mode}");
        // Items for the group and for one of its members: the group leaves the selection whole.
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        many(&mut s, json!([{"id": group.0, "anchors": []}, {"id": b.0, "anchors": [[0, 0]]}])).unwrap();
        let left: &[NodeId] = if mode == "toggle" { &[b] } else { &[] };
        assert_eq!(s.active().unwrap().selection.objects, left, "{mode}");
        // `openGroups: false` leaves the group selected, and another value is an error.
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        let items = json!([{"id": b.0, "anchors": [[0, 0]]}]);
        assert!(s.execute("select.anchorsMany", &json!({"items": items, "mode": mode, "openGroups": "no"})).is_err(), "{mode}");
        assert_eq!(s.active().unwrap().selection.objects, [group], "{mode}");
        s.execute("select.anchorsMany", &json!({"items": items, "mode": mode, "openGroups": false})).unwrap();
        assert!(s.active().unwrap().selection.contains(group), "{mode}");
    }
}

/// An item of `select.anchorsMany` with mode replace takes `segments`, which it selects with their endpoints on a
/// selected path. A segment the path does not have, a value that is not a list of pairs, and another mode are errors that
/// change nothing.
#[test]
fn replacing_picked_anchors_takes_segments_too() {
    let (mut s, a, b) = session();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let many = |s: &mut Session, segments: Value, mode: &str| {
        let items = json!([{"id": a.0, "anchors": [[0, 0]], "segments": segments}, {"id": b.0, "anchors": [[0, 0]], "segments": [[0, 0]]}]);
        s.execute("select.anchorsMany", &json!({"items": items, "mode": mode}))
    };
    many(&mut s, json!([[0, 1]]), "replace").unwrap();
    let picked = s.active().unwrap().selection.clone();
    assert_eq!(picked.objects, [a], "a path that is not selected stays so");
    assert_eq!(picked.partial(a), Some(&[(0, 0), (0, 1), (0, 2)].into()));
    assert_eq!(picked.segments, [(a, [(0, 1)].into())].into());
    for (segments, mode) in [(json!([[0, 9]]), "replace"), (json!([0]), "replace"), (Value::Null, "replace"), (json!([[0, 1]]), "add")] {
        let error = many(&mut s, segments.clone(), mode).unwrap_err();
        assert!(matches!(error, EngineError::BadParams { .. }), "{segments} with {mode}: {error}");
        assert_eq!(s.active().unwrap().selection, picked, "{segments} with {mode}");
    }
    many(&mut s, json!([]), "replace").unwrap();
    let selection = &s.active().unwrap().selection;
    assert_eq!((selection.partial(a), selection.segments.is_empty()), (Some(&[(0, 0)].into()), true), "the anchors alone");
}

#[test]
fn subtracting_an_anchorless_path_takes_it_out_of_a_selected_group() {
    let (mut s, a, b) = session();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(a).unwrap().path_data_mut().unwrap().subpaths.clear();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("select.anchorsMany", &json!({"items": [{"id": a.0, "anchors": []}], "mode": "subtract"})).unwrap();
    assert_eq!(s.active().unwrap().selection.objects, [b]);
}

/// Deselecting an anchor of a path inside an envelope does not take a selected envelope apart, but
/// it opens a selected group inside the envelope.
#[test]
fn deselecting_an_anchor_opens_a_group_but_not_the_envelope_around_it() {
    let (mut s, a, b) = session();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let envelope = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
    let envelope = NodeId(envelope["id"].as_u64().unwrap());
    let params = json!({"items": [{"id": a.0, "anchors": [[0, 0]]}], "mode": "subtract"});
    s.execute("select.set", &json!({"ids": [envelope.0]})).unwrap();
    s.execute("select.anchorsMany", &params).unwrap();
    assert_eq!(s.active().unwrap().selection.objects, [envelope]);
    s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("select.anchorsMany", &params).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!((&sel.objects, sel.partial(a)), (&vec![a, b], Some(&[(0, 1), (0, 2), (0, 3)].into())));
}

#[test]
fn deselecting_an_anchor_keeps_objects_on_path_selected() {
    let (mut s, a, b) = session();
    let group = s.execute("object.objectsOnPath.attach", &json!({"path": a.0, "ids": [b.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("select.anchorsMany", &json!({"items": [{"id": a.0, "anchors": [[0, 0]]}], "mode": "subtract"})).unwrap();
    assert_eq!(s.active().unwrap().selection.objects, [NodeId(group)]);
}

#[test]
fn select_key_rejects_ids_it_cannot_use_and_keeps_the_key() {
    let (mut s, a, b) = session();
    let rectangle = |s: &mut Session, x: u64| {
        NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap())
    };
    let [c, d, e, f, unselected] = [40, 60, 80, 100, 120].map(|x| rectangle(&mut s, x));
    s.execute("select.set", &json!({"ids": [c.0, d.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let inner = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [inner.0, f.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    // c is a member of a compound path, and e is in a group inside the selected group.
    s.execute("select.set", &json!({"ids": [b.0, a.0, c.0, group.0, e.0]})).unwrap();
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    let invalid_ids =
        [json!(999), json!("x"), json!(-1), json!(2.5), Value::Null, json!(true), json!(u64::MAX), json!(unselected.0), json!(c.0), json!(e.0)];
    for invalid in invalid_ids {
        let selection = s.active().unwrap().selection.clone();
        let revision = s.active().unwrap().revision;
        let journal = s.journal.clone();
        let error = s.execute("select.key", &json!({"id": invalid})).unwrap_err();
        assert!(matches!(error, EngineError::BadParams { .. }), "{invalid}: {error}");
        assert!(error.to_string().contains(&invalid.to_string()), "the error must identify {invalid}: {error}");
        assert_eq!(s.active().unwrap().selection, selection, "{invalid}");
        assert_eq!(s.active().unwrap().selection.key, Some(b), "{invalid}");
        assert_eq!(s.active().unwrap().revision, revision);
        assert_eq!(s.journal, journal);
    }
    assert_eq!(s.execute("select.key", &json!({"id": group.0})).unwrap(), json!({"key": group.0}), "the group is top-level");
    // A selected layer is not a top-level object.
    let layer = s.active().unwrap().doc.layers[0].id;
    s.execute("select.add", &json!({"ids": [layer.0]})).unwrap();
    assert!(s.active().unwrap().selection.contains(layer));
    let error = s.execute("select.key", &json!({"id": layer.0})).unwrap_err();
    assert!(matches!(error, EngineError::BadParams { .. }), "{error}");
    assert_eq!(s.active().unwrap().selection.key, Some(group));
    // Inside the isolated group, f is top-level: the Selection tool's clicks there send its id.
    s.execute("object.isolate", &json!({"id": group.0})).unwrap();
    s.execute("select.set", &json!({"ids": [inner.0, f.0]})).unwrap();
    assert_eq!(s.execute("select.key", &json!({"id": f.0})).unwrap(), json!({"key": f.0}), "an object in an unselected group");
}

#[test]
fn select_key_and_document_inspect_report_the_key_object() {
    let (mut s, a, b) = session();
    let inspected = |s: &mut Session| s.execute("document.inspect", &json!({})).unwrap().get("key").cloned();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(inspected(&mut s), Some(Value::Null), "no key yet");
    assert_eq!(s.execute("select.key", &json!({"id": b.0})).unwrap(), json!({"key": b.0}));
    assert_eq!(inspected(&mut s), Some(json!(b.0)));
    assert_eq!(s.execute("select.key", &json!({})).unwrap(), json!({"key": null}));
    assert_eq!(inspected(&mut s), Some(Value::Null));
    // A single selected object is not a key object.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(s.execute("select.key", &json!({"id": b.0})).unwrap(), json!({"key": null}));
    assert_eq!(inspected(&mut s), Some(Value::Null));
}

#[test]
fn select_segments_mode_toggle_and_add() {
    let (mut s, a, _) = session();
    // Select segment 0 with mode set
    s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.segments.get(&a), Some(&[(0, 0)].into()));
    assert_eq!(sel.anchors.get(&a), Some(&[(0, 0), (0, 1)].into()));

    // Toggle segment 1 on (add)
    s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 1]], "mode": "toggle"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.segments.get(&a), Some(&[(0, 0), (0, 1)].into()));
    assert_eq!(sel.anchors.get(&a), Some(&[(0, 0), (0, 1), (0, 2)].into()));

    // Toggle segment 0 off
    s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]], "mode": "toggle"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert_eq!(sel.segments.get(&a), Some(&[(0, 1)].into()));
    assert_eq!(sel.anchors.get(&a), Some(&[(0, 1), (0, 2)].into()));

    // Toggle segment 1 off -> clears selection for this path
    s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 1]], "mode": "toggle"})).unwrap();
    let sel = &s.active().unwrap().selection;
    assert!(!sel.contains(a));
    assert!(sel.segments.is_empty());
    assert!(sel.anchors.is_empty());
}

/// On a path with a picked segment, `select.anchors` with toggle or add starts from the anchors
/// selected themselves: the segment is let go with its ends, and the other anchors stay.
#[test]
fn toggling_an_anchor_beside_a_picked_segment_keeps_the_other_anchors() {
    // Anchors 2 and 3 are selected, and segment 0 with its ends 0 and 1.
    for (mode, anchor, expected) in
        [("toggle", 3, vec![(0, 2)]), ("toggle", 0, vec![(0, 0), (0, 2), (0, 3)]), ("add", 1, vec![(0, 1), (0, 2), (0, 3)])]
    {
        let (mut s, a, _) = session();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 2], [0, 3]], "mode": "set"})).unwrap();
        s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]], "mode": "add"})).unwrap();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, anchor]], "mode": mode})).unwrap();
        let sel = &s.active().unwrap().selection;
        assert_eq!(sel.partial(a), Some(&expected.into_iter().collect()), "{mode} of anchor {anchor}");
        assert!(!sel.segments.contains_key(&a), "{mode} of anchor {anchor}");
    }
}

#[test]
fn one_point_brush_freehand_keeps_the_key_when_the_path_stays_selected() {
    for keep in [true, false] {
        let (mut s, _, _) = session();
        let id = NodeId(
            s.execute("brush.freehand", &json!({"points": [[0, 0], [100, 0]], "fit": false, "brush": "Charcoal"})).unwrap()["id"].as_u64().unwrap(),
        );
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
        let before = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        let selection = s.active().unwrap().selection.clone();
        assert_eq!(selection.key_anchor, Some((id, (0, 1))));
        let mut p = json!({"points": [[100, 0]], "extend": {"id": id.0}, "brush": "Dots", "keepSelected": keep});
        p["connect"] = json!({"id": id.0, "end": "start"});
        assert!(s.execute("brush.freehand", &p).is_err());
        assert_eq!(s.active().unwrap().selection, selection);
        assert_eq!(s.active().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().brush.as_deref(), Some("Charcoal"));
        p.as_object_mut().unwrap().remove("connect");
        s.execute("brush.freehand", &p).unwrap();
        let state = s.active().unwrap();
        let node = state.doc.node(id).unwrap();
        assert_eq!(node.path_data(), Some(&before), "a single point changes only the brush");
        assert_eq!(node.appearance.stroke().unwrap().brush.as_deref(), Some("Dots"));
        assert_eq!(state.selection.key_anchor, if keep { selection.key_anchor } else { None });
        assert_eq!(state.selection.objects.contains(&id), keep);
    }
}

mod key_anchor_layout {
    use super::*;

    fn session() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s
    }

    fn pts(s: &Session, id: NodeId) -> Vec<(f64, f64)> {
        s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    }

    fn key_anchor(s: &Session) -> Option<(NodeId, (usize, usize))> {
        s.active().unwrap().selection.key_anchor
    }

    fn selected(s: &Session, id: NodeId) -> Vec<(usize, usize)> {
        s.active().unwrap().selection.anchors.get(&id).into_iter().flatten().copied().collect()
    }

    fn select_parts(s: &mut Session, id: NodeId, anchor: usize, segments: bool) {
        if segments {
            s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
        } else {
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, anchor]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, anchor]})).unwrap();
        }
    }

    #[test]
    fn polygon_rounding_modes_clear_direct_selection_only_when_the_layout_changes() {
        for segments in [false, true] {
            for (initial, rounded, keep) in [(0.0, 0.0, true), (0.0, 1.0, false), (1.0, 0.0, false), (1.0, 2.0, true)] {
                let mut s = session();
                let id = NodeId(s.execute("shape.polygon", &json!({"cx": 0, "cy": 0, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
                s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
                s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 0, "endAngle": 150, "arcMode": "pie"})).unwrap();
                s.execute("addon.shapes.configure", &json!({"ids": [id.0], "rounded": initial})).unwrap();
                select_parts(&mut s, id, 3, segments);
                let before = s.active().unwrap().selection.clone();
                let outline = pts(&s, id);
                assert!(s.execute("addon.shapes.configure", &json!({"ids": [id.0], "rounded": 11})).is_err());
                assert_eq!(s.active().unwrap().selection, before);
                assert_eq!(pts(&s, id), outline);
                s.execute("addon.shapes.configure", &json!({"ids": [id.0], "rounded": rounded})).unwrap();
                assert_eq!(pts(&s, id).len(), outline.len(), "equal counts can hide a different layout");
                if keep {
                    assert_eq!(s.active().unwrap().selection, before);
                } else {
                    assert_eq!(key_anchor(&s), None);
                    assert!(selected(&s, id).is_empty());
                    assert!(!s.active().unwrap().selection.segments.contains_key(&id));
                    assert!(s.active().unwrap().selection.objects.contains(&id));
                }
            }
        }
    }

    #[test]
    fn polygon_resizing_checks_the_drawn_corner_sources() {
        for segments in [false, true] {
            for radius in [80.0, 1e-10] {
                let mut s = session();
                let id = NodeId(s.execute("shape.polygon", &json!({"cx": 0, "cy": 0, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
                s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
                select_parts(&mut s, id, 3, segments);
                let before = s.active().unwrap().selection.clone();
                let outline = pts(&s, id);
                assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "polygonRadius": -1})).is_err());
                assert_eq!(s.active().unwrap().selection, before);
                assert_eq!(pts(&s, id), outline);
                s.execute("object.setLiveShape", &json!({"id": id.0, "polygonRadius": radius})).unwrap();
                if radius > 1.0 {
                    assert_eq!(s.active().unwrap().selection, before);
                } else {
                    assert_eq!(key_anchor(&s), None);
                    assert!(selected(&s, id).is_empty());
                    assert!(!s.active().unwrap().selection.segments.contains_key(&id));
                    assert!(s.active().unwrap().selection.objects.contains(&id));
                }
            }
        }
    }

    #[test]
    fn equivalent_partial_ellipse_angles_keep_direct_selection() {
        for segments in [false, true] {
            for (command, mode, start, sweep) in [
                ("object.setLiveShape", "pie", 0.0, 540.0),
                ("object.setLiveShape", "pie", 360.0, 540.0),
                ("addon.shapes.configure", "pie", 360.0, 540.0),
                ("addon.shapes.configure", "chord", 360.0, 540.0),
                ("addon.shapes.configure", "arc", 360.0, 540.0),
                ("addon.shapes.configure", "arc", 360.0, 720.0),
                ("object.setLiveShape", "pie", 360.1, 179.9),
                ("addon.shapes.configure", "pie", 360.1, 179.9),
                ("addon.shapes.configure", "chord", 360.1, 179.9),
                ("addon.shapes.configure", "arc", 360.1, 179.9),
            ] {
                let mut s = session();
                let id = NodeId(
                    s.execute(
                        "addon.shapes.ellipse",
                        &json!({"x": 0, "y": 0, "width": 100, "height": 60,
                            "startAngle": start, "endAngle": start + sweep, "arcMode": mode}),
                    )
                    .unwrap()["id"]
                        .as_u64()
                        .unwrap(),
                );
                select_parts(&mut s, id, 2, segments);
                let before = s.active().unwrap().selection.clone();
                let (new_start, new_end) = if start == 360.1 { (0.1, 180.0) } else { (0.0, sweep % 360.0) };
                let p = if command == "object.setLiveShape" {
                    json!({"ids": [id.0], "pieStart": new_start, "pieEnd": new_end})
                } else {
                    json!({"ids": [id.0], "startAngle": new_start, "endAngle": new_end})
                };
                let result = s.execute(command, &p).unwrap();
                let node = s.active().unwrap().doc.node(id).unwrap();
                let pie = if command == "object.setLiveShape" {
                    let Some(vectorcraft_doc::LiveShape::Ellipse { pie, .. }) = node.live_shape() else { panic!("expected live ellipse") };
                    *pie
                } else {
                    assert_eq!(result["updated"], json!(1));
                    let Some(vectorcraft_tools::addons::box3d::CustomShape::Ellipse { pie, .. }) =
                        vectorcraft_tools::addons::box3d::CustomShape::read(node)
                    else {
                        panic!("expected custom ellipse")
                    };
                    pie
                };
                assert_eq!(pie, (new_start, if new_end == 0.0 && command == "object.setLiveShape" { 360.0 } else { new_end }));
                assert_eq!(s.active().unwrap().selection, before, "{command}, {start}, {sweep}");
            }
        }
    }

    #[test]
    fn polygon_rounding_edits_within_one_mode_keep_direct_selection() {
        let mut s = session();
        let id = NodeId(
            s.execute("addon.shapes.polygon", &json!({"cx": 0, "cy": 0, "radius": 60, "sides": 6, "rounded": 1})).unwrap()["id"].as_u64().unwrap(),
        );
        select_parts(&mut s, id, 2, false);
        let before = s.active().unwrap().selection.clone();
        let outline = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "rounded": 2})).unwrap();
        assert_ne!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&outline));
        assert_eq!(s.active().unwrap().selection, before);
    }
}

#[test]
fn implicit_corner_picks_follow_the_original_outline_through_a_resize() {
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::LiveCorners;
    for (sides, explicit, expected) in [(6, false, Some(2)), (3, false, None), (6, true, Some(2))] {
        let (mut s, _, _) = session();
        let id = NodeId(s.execute("shape.polygon", &json!({"cx": 0, "cy": 0, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
        // Anchor 6 belongs to corner 5, which disappears when the side count drops.
        let anchor = if sides == 3 { 6 } else { 3 };
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, anchor]], "mode": "set"})).unwrap();
        let before = s.active().unwrap().doc.node(id).unwrap().clone();
        let selection = s.active().unwrap().selection.clone();
        assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "polygonRadius": -1, "kind": "chamfer"})).is_err());
        assert_eq!(s.active().unwrap().doc.node(id).unwrap(), &before);
        assert_eq!(s.active().unwrap().selection, selection);
        assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "polygonRadius": 80, "corners": [99], "kind": "chamfer"})).is_err());
        assert_eq!(s.active().unwrap().doc.node(id).unwrap(), &before);
        assert_eq!(s.active().unwrap().selection, selection);
        let mut p = json!({"id": id.0, "polygonRadius": 1e-10, "sides": sides, "kind": "chamfer"});
        if explicit {
            p["corners"] = json!([2]);
        }
        s.execute("object.setLiveShape", &p).unwrap();
        let corners = LiveCorners::of(s.active().unwrap().doc.node(id).unwrap()).unwrap();
        for k in 0..sides {
            assert_eq!(corners.kind(k), if Some(k) == expected { CornerKind::Chamfer } else { CornerKind::Round }, "sides {sides}, corner {k}");
        }
    }
}

#[test]
fn corner_recuts_expand_independent_anchors_alongside_selected_segments() {
    use vectorcraft_doc::LiveCorners;
    for command in ["object.setLiveShape", "addon.pathtools.cornerSet"] {
        for corner in [0, 1] {
            for cut_segment_start in [false, true] {
                let (mut s, id, _) = session();
                let segment = (corner + 1) % 4;
                s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, corner]], "mode": "set"})).unwrap();
                s.execute("select.segments", &json!({"id": id.0, "segments": [[0, segment]], "mode": "add"})).unwrap();
                let cuts = if cut_segment_start { vec![corner, segment] } else { vec![corner] };
                let p = if command == "object.setLiveShape" {
                    json!({"id": id.0, "corners": cuts, "radius": 2})
                } else {
                    json!({"ids": [id.0], "anchors": cuts, "radius": 2})
                };
                s.execute(command, &p).unwrap();
                let st = s.active().unwrap();
                let node = st.doc.node(id).unwrap();
                let c = LiveCorners::of(node).unwrap();
                let independent = c.anchors_of(&[corner].into());
                assert!(independent.len() > 1, "the selected corner was cut");
                let mut expected = independent.clone();
                let segments = st.selection.segments.get(&id).cloned().unwrap_or_default();
                let expected_segment = segment + usize::from(corner > 0 && corner <= segment) + usize::from(cut_segment_start && segment > 0);
                assert_eq!(segments, [(0, expected_segment)].into(), "{command}, corner {corner}");
                let n = node.path_data().unwrap().subpaths[0].anchors.len();
                expected.extend([(0, expected_segment), (0, (expected_segment + 1) % n)]);
                assert_eq!(st.selection.anchors.get(&id), Some(&expected), "{command}, corner {corner}, cut edge start {cut_segment_start}");
                let after = st.selection.clone();
                s.execute(command, &p).unwrap();
                assert_eq!(s.active().unwrap().selection, after, "an unchanged cut keeps the mixed selection");
            }
        }
    }
}

#[test]
fn corner_recuts_keep_edges_between_incoming_and_outgoing_corner_ends() {
    for command in ["object.setLiveShape", "addon.pathtools.cornerSet"] {
        for corner in [0, 1] {
            for segment in [0, 1, 2, 3] {
                let (mut s, id, _) = session();
                s.execute("select.segments", &json!({"id": id.0, "segments": [[0, segment]], "mode": "set"})).unwrap();
                let before = s.active().unwrap().selection.clone();
                let p = if command == "object.setLiveShape" {
                    json!({"id": id.0, "corners": [corner], "radius": 2})
                } else {
                    json!({"ids": [id.0], "anchors": [corner], "radius": 2})
                };
                let mut invalid = p.clone();
                invalid["radius"] = json!("invalid");
                assert!(s.execute(command, &invalid).is_err());
                assert_eq!(s.active().unwrap().selection, before);
                s.execute(command, &p).unwrap();
                let sel = &s.active().unwrap().selection;
                let expected = if corner == 0 {
                    Some(segment)
                } else {
                    match segment {
                        0 => Some(0),
                        1 => Some(2),
                        2 => Some(3),
                        _ => Some(4),
                    }
                };
                assert_eq!(
                    sel.segments.get(&id).cloned().unwrap_or_default(),
                    expected.map(|k| [(0, k)].into()).unwrap_or_default(),
                    "{command}, corner {corner}, segment {segment}"
                );
                let endpoints = expected.map(|k| [(0, k), (0, (k + 1) % 5)].into()).unwrap_or_default();
                assert_eq!(sel.anchors.get(&id).cloned().unwrap_or_default(), endpoints);
                let after = sel.clone();
                s.execute(command, &p).unwrap();
                assert_eq!(s.active().unwrap().selection, after, "an unchanged cut keeps selection");
                let mut sharp = p.clone();
                sharp["radius"] = json!(0);
                s.execute(command, &sharp).unwrap();
                let sel = &s.active().unwrap().selection;
                assert_eq!(sel.segments.get(&id), Some(&[(0, segment)].into()), "sharpening keeps the original edge");
                assert_eq!(sel.anchors.get(&id), Some(&[(0, segment), (0, (segment + 1) % 4)].into()));
            }
        }
    }
}

#[test]
fn equivalent_outline_cut_angles_preserve_selection_for_rectangles_and_polygons() {
    use vectorcraft_tools::addons::box3d::CustomShape;
    for create in ["addon.shapes.rectangle", "addon.shapes.polygon"] {
        for mode in ["pie", "chord", "arc"] {
            let (mut s, _, _) = session();
            let mut p = if create == "addon.shapes.rectangle" {
                json!({"x": 0, "y": 0, "width": 100, "height": 60})
            } else {
                json!({"cx": 50, "cy": 30, "radius": 60, "sides": 6})
            };
            p["startAngle"] = json!(360.1);
            p["endAngle"] = json!(540);
            p["arcMode"] = json!(mode);
            let id = NodeId(s.execute(create, &p).unwrap()["id"].as_u64().unwrap());
            s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
            let before = s.active().unwrap().selection.clone();
            let outline = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
            assert!(s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": "invalid"})).is_err());
            assert_eq!(s.active().unwrap().selection, before);
            assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&outline));
            let result = s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 0.1, "endAngle": 180})).unwrap();
            assert_eq!(result["updated"], json!(1));
            let stored = CustomShape::read(s.active().unwrap().doc.node(id).unwrap()).unwrap();
            let (CustomShape::Rectangle { pie, .. } | CustomShape::Polygon { pie, .. }) = stored else { panic!("expected outline shape") };
            assert_eq!(pie, (0.1, 180.0));
            assert_eq!(s.active().unwrap().selection, before, "{create}, {mode}");
            s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 90, "endAngle": 270})).unwrap();
            assert!(!s.active().unwrap().selection.segments.contains_key(&id), "{create}, {mode}: a shifted cut clears selection");
        }
    }
}

fn near_equal_pie_piece_count(command: &str) {
    let (mut s, _, _) = session();
    let id = NodeId(
        s.execute(
            "addon.shapes.ellipse",
            &json!({"x": 0, "y": 0, "width": 100, "height": 60,
            "startAngle": 0, "endAngle": 180.0 - 1e-10, "arcMode": "pie"}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let before = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count();
    let p = if command == "object.setLiveShape" {
        json!({"id": id.0, "pieEnd": 180.0 + 1e-10})
    } else {
        json!({"ids": [id.0], "endAngle": 180.0 + 1e-10})
    };
    s.execute(command, &p).unwrap();
    let st = s.active().unwrap();
    assert!(st.doc.node(id).unwrap().path_data().unwrap().anchor_count() > before);
    assert_eq!(st.selection.key_anchor, None);
    assert!(!st.selection.anchors.contains_key(&id));
    assert!(st.selection.contains(id));
}

#[test]
fn near_equal_live_pie_angles_clear_selection_when_the_curve_piece_count_changes() {
    near_equal_pie_piece_count("object.setLiveShape");
}

#[test]
fn near_equal_custom_pie_angles_clear_selection_when_the_curve_piece_count_changes() {
    near_equal_pie_piece_count("addon.shapes.configure");
}

#[test]
fn alignment_after_a_whole_path_refit_uses_its_surviving_key_anchor() {
    let pts = |s: &Session, id: NodeId| -> Vec<(f64, f64)> {
        s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    };
    for command in ["object.path.simplify", "path.smoothRegion"] {
        let (mut s, _, _) = session();
        let other = NodeId(s.execute("path.create", &json!({"d": "M400 300 L500 300"})).unwrap()["id"].as_u64().unwrap());
        let anchors: Vec<_> =
            (0..=40).map(|i| json!({"x": 100 + i * 5, "y": if command == "object.path.simplify" || i % 2 == 0 { 200 } else { 205 }})).collect();
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
        let p =
            if command == "object.path.simplify" { json!({"tolerance": 10, "wholePaths": true}) } else { json!({"points": [[90, 200], [310, 200]]}) };
        s.execute(command, &p).unwrap();
        assert!(pts(&s, id).len() < 41, "{command} refits the path");
        assert!(s.active().unwrap().selection.anchors.is_empty());
        let st = s.active().unwrap();
        assert_eq!(st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y)), Some((100.0, 200.0)));
        // Add another whole path without resetting the preserved key.
        s.doc_mut().unwrap().selection.objects.push(other);
        let before = pts(&s, id);
        s.execute("object.align", &json!({"horizontal": "center", "to": "auto", "bounds": "geometric"})).unwrap();
        assert_eq!(pts(&s, id), before.iter().map(|&(_, y)| (100.0, y)).collect::<Vec<_>>());
        let st = s.active().unwrap();
        assert_eq!(st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y)), Some((100.0, 200.0)));
        assert_eq!(pts(&s, other), vec![(100.0, 300.0), (100.0, 300.0)]);
    }
}

#[test]
fn a_smooth_implicit_pick_keeps_the_original_all_corners_fallback() {
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::LiveCorners;
    let (mut s, _, _) = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 L50 0 L100 0 L100 100 L0 100 Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let selection = s.active().unwrap().selection.clone();
    assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "kind": "unknown"})).is_err());
    assert_eq!(s.active().unwrap().selection, selection);
    s.execute("object.setLiveShape", &json!({"id": id.0, "kind": "chamfer"})).unwrap();
    let c = LiveCorners::of(s.active().unwrap().doc.node(id).unwrap()).unwrap();
    for k in 0..5 {
        assert_eq!(c.kind(k), if k == 1 { CornerKind::Round } else { CornerKind::Chamfer });
    }
    assert_eq!(s.active().unwrap().selection, selection);
}

#[test]
fn whole_path_distribution_uses_the_preserved_key_anchor_as_a_point() {
    let pts = |s: &Session, id: NodeId| -> Vec<(f64, f64)> {
        s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    };
    for command in ["object.distribute", "object.distributeSpacing"] {
        for target in ["key", "selection"] {
            let (mut s, _, _) = session();
            let id = NodeId(s.execute("path.create", &json!({"d": "M100 0 L200 0"})).unwrap()["id"].as_u64().unwrap());
            let other = NodeId(s.execute("path.create", &json!({"d": "M300 0 L400 0"})).unwrap()["id"].as_u64().unwrap());
            s.doc_mut().unwrap().selection.objects = vec![id, other];
            s.doc_mut().unwrap().selection.key_anchor = Some((id, (0, 0)));
            let selection = s.active().unwrap().selection.clone();
            let mut p = json!({"spacing": 10, "to": target, "bounds": "geometric"});
            if command == "object.distribute" {
                p["horizontal"] = json!("center");
            }
            let mut invalid = p.clone();
            invalid["spacing"] = json!("invalid");
            assert!(s.execute(command, &invalid).is_err());
            assert_eq!(s.active().unwrap().selection, selection);
            assert_eq!(pts(&s, id), vec![(100.0, 0.0), (200.0, 0.0)]);
            assert_eq!(pts(&s, other), vec![(300.0, 0.0), (400.0, 0.0)]);
            s.execute(command, &p).unwrap();
            let st = s.active().unwrap();
            assert_eq!(st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y)), Some((100.0, 0.0)));
            if target == "key" {
                assert_eq!(pts(&s, id), vec![(100.0, 0.0), (110.0, 0.0)], "{command}");
                assert_eq!(pts(&s, other), vec![(120.0, 0.0), (130.0, 0.0)], "{command}");
            } else if command == "object.distribute" {
                assert_eq!(pts(&s, id), vec![(100.0, 0.0), (200.0, 0.0)]);
                assert_eq!(pts(&s, other), vec![(300.0, 0.0), (400.0, 0.0)]);
            } else {
                assert_eq!(pts(&s, id), vec![(100.0, 0.0), (110.0, 0.0)]);
                assert_eq!(pts(&s, other), vec![(120.0, 0.0), (130.0, 0.0)]);
            }
        }
    }
}

#[test]
fn a_preserved_key_enables_distribution_on_one_whole_path() {
    for command in ["object.distribute", "object.distributeSpacing"] {
        for key in [false, true] {
            let (mut s, _, _) = session();
            let id = NodeId(s.execute("path.create", &json!({"d": "M100 0 L200 0 L300 0"})).unwrap()["id"].as_u64().unwrap());
            s.doc_mut().unwrap().selection.set([id]);
            s.doc_mut().unwrap().selection.key_anchor = key.then_some((id, (0, 0)));
            let before = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
            let selection = s.active().unwrap().selection.clone();
            let mut p = json!({"spacing": 10, "to": "key"});
            if command == "object.distribute" {
                p["horizontal"] = json!("center");
            }
            if !key {
                assert!(matches!(s.execute(command, &p), Err(EngineError::Disabled(..))));
                assert_eq!(s.active().unwrap().selection, selection);
                assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&before));
                continue;
            }
            let mut invalid = p.clone();
            invalid["spacing"] = json!("invalid");
            assert!(s.execute(command, &invalid).is_err());
            assert_eq!(s.active().unwrap().selection, selection);
            assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&before));
            s.execute(command, &p).unwrap();
            let points: Vec<_> = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect();
            assert_eq!(points, vec![(100.0, 0.0), (110.0, 0.0), (120.0, 0.0)], "{command}");
            let st = s.active().unwrap();
            assert_eq!(st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y)), Some((100.0, 0.0)));
        }
    }
}

#[test]
fn implicit_all_corners_includes_vertices_added_by_the_same_shape_edit() {
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::LiveCorners;
    let (mut s, _, _) = session();
    let id = NodeId(s.execute("shape.polygon", &json!({"cx": 0, "cy": 0, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "sides": 7, "kind": "chamfer"})).unwrap();
    let c = LiveCorners::of(s.active().unwrap().doc.node(id).unwrap()).unwrap();
    assert!(c.base.anchor_count() > 6);
    for k in 0..c.base.anchor_count() {
        assert_eq!(c.kind(k), CornerKind::Chamfer, "corner {k}, including newly added corners");
    }
}

#[test]
fn distribution_without_spacing_fixes_the_key_rank_in_the_original_span() {
    for command in ["object.distribute", "object.distributeSpacing"] {
        for whole in [false, true] {
            for target in ["key", "selection", "auto"] {
                for vertical in [false, true] {
                    for key in 0..3 {
                        let (mut s, _, _) = session();
                        let id = NodeId(s.execute("path.create", &json!({"d": "M100 100 L110 110 L180 180"})).unwrap()["id"].as_u64().unwrap());
                        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
                        s.execute("select.key", &json!({"id": id.0, "anchor": [0, key]})).unwrap();
                        if whole {
                            s.doc_mut().unwrap().selection.anchors.clear();
                        }
                        let before = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
                        let selection = s.active().unwrap().selection.clone();
                        let mut p = if target == "auto" { json!({}) } else { json!({"to": target}) };
                        if command == "object.distribute" {
                            p[if vertical { "vertical" } else { "horizontal" }] = json!("center");
                        } else {
                            p["axis"] = json!(if vertical { "vertical" } else { "horizontal" });
                        }
                        let mut invalid = p.clone();
                        invalid["spacing"] = json!("invalid");
                        assert!(s.execute(command, &invalid).is_err());
                        assert_eq!(s.active().unwrap().selection, selection);
                        assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&before));
                        s.execute(command, &p).unwrap();
                        let st = s.active().unwrap();
                        let path = st.doc.node(id).unwrap().path_data().unwrap();
                        let original = [100.0, 110.0, 180.0];
                        assert_eq!(path.anchor_count(), original.len(), "distribution preserves every anchor");
                        let origin = if target != "selection" { original[key] - 40.0 * key as f64 } else { 100.0 };
                        for (i, a) in path.subpaths[0].anchors.iter().enumerate() {
                            let (along, across) = if vertical { (a.p.y, a.p.x) } else { (a.p.x, a.p.y) };
                            assert_eq!(along, origin + 40.0 * i as f64, "{command}, {target}, whole {whole}, key {key}, vertical {vertical}");
                            assert_eq!(across, original[i]);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn sharpening_a_corner_drops_its_removed_curve_selection() {
    for command in ["object.setLiveShape", "addon.pathtools.cornerSet"] {
        for corner in [0, 1] {
            let (mut s, id, _) = session();
            let mut p = if command == "object.setLiveShape" {
                json!({"id": id.0, "corners": [corner], "radius": 2})
            } else {
                json!({"ids": [id.0], "anchors": [corner], "radius": 2})
            };
            s.execute(command, &p).unwrap();
            let st = s.active().unwrap();
            let node = st.doc.node(id).unwrap();
            let c = vectorcraft_doc::LiveCorners::of(node).unwrap();
            let sources = &c.sources()[0];
            let sp = &node.path_data().unwrap().subpaths[0];
            let curve = (0..sp.segment_count()).find(|&k| sources[k] == corner && sources[(k + 1) % sources.len()] == corner).unwrap();
            s.execute("select.segments", &json!({"id": id.0, "segments": [[0, curve]], "mode": "set"})).unwrap();
            let before = s.active().unwrap().selection.clone();
            let mut invalid = p.clone();
            invalid["radius"] = json!("invalid");
            assert!(s.execute(command, &invalid).is_err());
            assert_eq!(s.active().unwrap().selection, before);
            p["radius"] = json!(0);
            s.execute(command, &p).unwrap();
            let st = s.active().unwrap();
            assert!(!st.selection.segments.contains_key(&id));
            assert!(!st.selection.anchors.contains_key(&id));
            assert_eq!(st.doc.node(id).unwrap().path_data().unwrap().anchor_count(), 4);
        }
    }
}

#[test]
fn distribution_without_spacing_rejects_a_key_relative_span_outside_the_canvas() {
    for command in ["object.distribute", "object.distributeSpacing"] {
        let (mut s, _, _) = session();
        let limit = vectorcraft_engine::MAX_COORD;
        let d = format!("M{} 0 L{} 0 L{} 0", -limit * 0.9, limit * 0.8, limit * 0.9);
        let id = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
        let before = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        let selection = s.active().unwrap().selection.clone();
        let revision = s.active().unwrap().revision;
        let journal = s.journal.clone();
        let p = if command == "object.distribute" { json!({"to": "key", "horizontal": "center"}) } else { json!({"to": "key"}) };
        assert!(s.execute(command, &p).is_err(), "the translated span exceeds the coordinate limit");
        assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&before));
        assert_eq!(s.active().unwrap().selection, selection);
        assert_eq!(s.active().unwrap().revision, revision);
        assert_eq!(s.journal, journal);
    }
}

#[test]
fn randomized_polygon_edits_compare_corner_sources_before_retaining_selection() {
    for star in [false, true] {
        for randomized in [0.9372107057024852, 0.7328382653884729] {
            for segments in [false, true] {
                let (mut s, _, _) = session();
                let id = NodeId(s.execute("shape.polygon", &json!({"cx": 0, "cy": 0, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
                s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10})).unwrap();
                s.execute(
                    "addon.shapes.configure",
                    &json!({"ids": [id.0], "isStar": star, "rounded": if star { 1 } else { 0 }, "randomized": 0.9372107057024852}),
                )
                .unwrap();
                if segments {
                    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
                } else {
                    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 4]], "mode": "set"})).unwrap();
                    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 4]})).unwrap();
                }
                let before = s.active().unwrap().selection.clone();
                let outline = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
                assert!(s.execute("addon.shapes.configure", &json!({"ids": [id.0], "randomized": 11})).is_err());
                assert_eq!(s.active().unwrap().selection, before);
                assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data(), Some(&outline));
                s.execute("addon.shapes.configure", &json!({"ids": [id.0], "randomized": randomized})).unwrap();
                if randomized == 0.9372107057024852 || star {
                    assert_eq!(s.active().unwrap().selection, before);
                } else {
                    assert_eq!(s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count(), outline.anchor_count());
                    assert_eq!(s.active().unwrap().selection.key_anchor, None);
                    assert!(!s.active().unwrap().selection.anchors.contains_key(&id));
                    assert!(!s.active().unwrap().selection.segments.contains_key(&id));
                }
            }
        }
    }
}

#[test]
fn removing_a_neighbor_clears_a_rounded_key_only_when_its_drawn_end_disappears() {
    for d in ["M0 0 L100 0 L100 80", "M0 0 L100 0 L100 80 L200 80"] {
        for end in [1, 2] {
            let (mut s, _, _) = session();
            let id = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
            s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, end]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, end]})).unwrap();
            let selection = s.active().unwrap().selection.clone();
            let at = selection.key_anchor_point(&s.active().unwrap().doc);
            assert!(s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": "bad"})).is_err());
            assert_eq!(s.active().unwrap().selection, selection);
            s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 0})).unwrap();
            assert_eq!(s.active().unwrap().selection.key_anchor, None, "a rounded corner became an endpoint");
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": if d.ends_with("200 80") { 4 } else { 2 }})).unwrap();
            if d.ends_with("200 80") {
                assert_eq!(s.active().unwrap().selection.key_anchor, selection.key_anchor, "both rounded ends survive");
                let st = s.active().unwrap();
                assert_eq!(st.selection.key_anchor_point(&st.doc), at);
            }
        }
    }
}

#[test]
fn distribution_preserves_live_shapes_for_stationary_anchors() {
    for command in ["object.distribute", "object.distributeSpacing"] {
        for spacing in [None, Some(20)] {
            for key_moves in [false, true] {
                let (mut s, _, _) = session();
                let id = NodeId(s.execute("shape.rectangle", &json!({"x": 0.1, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
                let other = NodeId(s.execute("path.create", &json!({"d": "M0 0 L40 0"})).unwrap()["id"].as_u64().unwrap());
                s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
                s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
                s.execute("select.key", &json!({"id": if key_moves { other.0 } else { id.0 }, "anchor": [0, 0]})).unwrap();
                let before = s.active().unwrap().selection.clone();
                let mut p = json!({"to": "key"});
                if command == "object.distribute" {
                    p["horizontal"] = json!("center");
                }
                if let Some(gap) = spacing {
                    p["spacing"] = json!(gap);
                }
                let mut invalid = p.clone();
                invalid["spacing"] = json!("bad");
                assert!(s.execute(command, &invalid).is_err());
                assert_eq!(s.active().unwrap().selection, before);
                assert!(s.active().unwrap().doc.node(id).unwrap().live_shape().is_some());
                s.execute(command, &p).unwrap();
                assert_eq!(s.active().unwrap().doc.node(id).unwrap().live_shape().is_some(), !key_moves);
                assert_eq!(
                    s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p.x,
                    if key_moves { 20.0 } else { 0.1 }
                );
            }
        }
    }
}

#[test]
fn alignment_preserves_a_live_shape_when_its_selected_anchor_is_stationary() {
    for target in ["key", "selection"] {
        let (mut s, _, _) = session();
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
        let other = NodeId(s.execute("path.create", &json!({"d": "M0 0 L40 0"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
        s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
        let selection = s.active().unwrap().selection.clone();
        assert!(s.execute("object.align", &json!({"to": target, "horizontal": "invalid"})).is_err());
        assert_eq!(s.active().unwrap().selection, selection);
        assert!(s.active().unwrap().doc.node(id).unwrap().live_shape().is_some());
        s.execute("object.align", &json!({"to": target, "horizontal": "center", "bounds": "geometric"})).unwrap();
        assert_eq!(s.active().unwrap().doc.node(id).unwrap().live_shape().is_some(), target == "key");
        let points: Vec<_> = s.active().unwrap().doc.node(other).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p.x).collect();
        assert_eq!(points, if target == "key" { vec![10.0, 10.0] } else { vec![20.0, 20.0] });
    }
}

#[test]
fn wrapped_fractional_pie_angles_clear_selection_if_the_piece_count_changes() {
    let (mut s, _, _) = session();
    let id = NodeId(
        s.execute(
            "addon.shapes.ellipse",
            &json!({"x": 0, "y": 0, "width": 100, "height": 60, "startAngle": 0.2, "endAngle": 180.2, "arcMode": "pie"}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let count = s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count();
    s.execute("object.setLiveShape", &json!({"id": id.0, "pieStart": 360.2, "pieEnd": 540.2})).unwrap();
    let st = s.active().unwrap();
    assert!(st.doc.node(id).unwrap().path_data().unwrap().anchor_count() > count);
    assert_eq!(st.selection.key_anchor, None);
    assert!(!st.selection.anchors.contains_key(&id));
}

#[test]
fn distribution_preserves_an_unkeyed_stationary_live_endpoint() {
    for command in ["object.distribute", "object.distributeSpacing"] {
        let (mut s, _, _) = session();
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
        let other = NodeId(s.execute("path.create", &json!({"d": "M10 0 L40 0"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
        s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
        let before = s.active().unwrap().doc.node(id).unwrap().clone();
        let mut p = json!({"to": "selection"});
        if command == "object.distribute" {
            p["horizontal"] = json!("center");
        }
        s.execute(command, &p).unwrap();
        assert_eq!(s.active().unwrap().doc.node(id), Some(&before));
        let points: Vec<_> = s.active().unwrap().doc.node(other).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p.x).collect();
        assert_eq!(points, vec![20.0, 40.0]);
    }
}
