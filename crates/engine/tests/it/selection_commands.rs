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
                ("object.setLiveShape", "pie", 0, 540),
                ("object.setLiveShape", "pie", 360, 540),
                ("addon.shapes.configure", "pie", 360, 540),
                ("addon.shapes.configure", "chord", 360, 540),
                ("addon.shapes.configure", "arc", 360, 540),
                ("addon.shapes.configure", "arc", 360, 720),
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
                let p = if command == "object.setLiveShape" {
                    json!({"ids": [id.0], "pieStart": 0, "pieEnd": sweep % 360})
                } else {
                    json!({"ids": [id.0], "startAngle": 0, "endAngle": sweep % 360})
                };
                s.execute(command, &p).unwrap();
                assert_eq!(s.active().unwrap().selection, before, "{command}");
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
