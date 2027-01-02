//! Select by Artboards.

use serde_json::json;
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../../tests/support/cmd/addons/select/tests.rs");

/// Edit Points Only.
mod edit_points_only {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::{Value, json};
    use vectorcraft_doc::NodeId;

    use super::rect;
    use crate::Session;

    const C: &str = "addon.select.editPointsOnly";

    /// A document with two rectangles, `a` and `b` (four anchors each, anchor 0 first).
    fn two() -> (Session, NodeId, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
        let b = rect(&mut s, 100.0, 10.0, 50.0, 50.0);
        (s, a, b)
    }

    /// Anchors 0 and 1 of `a`, anchor 3 of `b`, and then segment 1 of `b` (its ends are anchors 1 and 2).
    fn mixed(s: &mut Session, a: NodeId, b: NodeId) {
        let items = json!([{"id": a.0, "anchors": [[0, 0], [0, 1]]}, {"id": b.0, "anchors": [[0, 3]]}]);
        s.execute("select.anchorsMany", &json!({"items": items})).unwrap();
        s.execute("select.segments", &json!({"id": b.0, "segments": [[0, 1]], "mode": "add"})).unwrap();
    }

    fn refs(v: &[(usize, usize)]) -> BTreeSet<(usize, usize)> {
        v.iter().copied().collect()
    }

    /// Selected objects, with the selected anchors of those selected in part.
    type Picked = (Vec<NodeId>, BTreeMap<NodeId, BTreeSet<(usize, usize)>>);

    /// The selected objects and their selected anchors.
    fn picked(s: &Session) -> Picked {
        let sel = &s.doc().unwrap().selection;
        (sel.objects.clone(), sel.anchors.clone())
    }

    #[test]
    fn selected_segments_drop_out_and_the_anchor_points_stay() {
        let (mut s, a, b) = two();
        mixed(&mut s, a, b);
        let before = s.doc().unwrap().selection.clone();
        assert_eq!(before.anchors[&b], refs(&[(0, 1), (0, 2), (0, 3)]), "a segment's ends move with it");
        let undo = s.doc().unwrap().history.undo.len();
        let r = s.execute(C, &json!({})).unwrap();
        assert_eq!(r, json!({"changed": true, "count": 2, "points": 3}));
        let sel = &s.doc().unwrap().selection;
        assert_eq!(sel.objects, vec![a, b]);
        assert_eq!(sel.anchors[&a], refs(&[(0, 0), (0, 1)]));
        assert_eq!(sel.anchors[&b], refs(&[(0, 3)]), "the segment's ends leave the selection");
        assert!(sel.segments.is_empty(), "no segment stays selected");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "only the selection changes");
    }

    #[test]
    fn segment_ends_stay_as_anchor_points_when_asked() {
        let (mut s, a, b) = two();
        mixed(&mut s, a, b);
        let r = s.execute(C, &json!({"segmentEnds": true})).unwrap();
        assert_eq!(r, json!({"changed": true, "count": 2, "points": 5}));
        let sel = &s.doc().unwrap().selection;
        assert_eq!(sel.anchors[&b], refs(&[(0, 1), (0, 2), (0, 3)]));
        assert!(sel.segments.is_empty());
        // With the default, a path holding only a selected segment leaves the selection.
        s.execute("select.segments", &json!({"id": b.0, "segments": [[0, 0]]})).unwrap();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
        let r = s.execute(C, &json!({"segmentEnds": false})).unwrap();
        assert_eq!(r, json!({"changed": true, "count": 1, "points": 1}));
        assert_eq!(picked(&s), (vec![a], BTreeMap::from([(a, refs(&[(0, 2)]))])));
    }

    #[test]
    fn a_selection_of_anchor_points_alone_is_left_as_it_is() {
        let (mut s, a, b) = two();
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 2]]})).unwrap();
        let before = picked(&s);
        assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": false, "count": 1, "points": 2}));
        assert_eq!(picked(&s), before);
        // Paths selected whole keep all their points.
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": false, "count": 2, "points": 8}));
        assert_eq!(picked(&s), (vec![a, b], BTreeMap::new()));
    }

    /// A targeted layer is no longer the target, so a later change goes to the paths.
    #[test]
    fn a_targeted_layer_is_let_go_when_only_whole_paths_are_selected() {
        let (mut s, a, b) = two();
        let layer = s.doc().unwrap().doc.layers[0].id;
        s.execute("layer.target", &json!({"id": layer.0})).unwrap();
        assert_eq!(s.doc().unwrap().selection.target, Some(layer));
        assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": true, "count": 2, "points": 8}));
        assert_eq!(s.doc().unwrap().selection.target, None);
        assert_eq!(picked(&s), (vec![a, b], BTreeMap::new()));
        assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": false, "count": 2, "points": 8}));
    }

    /// With New Art Has Basic Appearance off, new art takes the look of the path left selected.
    #[test]
    fn new_art_takes_the_look_of_the_paths_left_selected() {
        let (mut s, a, b) = two();
        s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#0000ff"})).unwrap();
        s.execute("prefs.set", &json!({"key": "newArtBasic", "value": false})).unwrap();
        s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]]})).unwrap();
        s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
        s.execute(C, &json!({})).unwrap();
        assert_eq!(picked(&s).0, [b]);
        let fill = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
        assert_eq!(s.paint.fill, fill(&s, b));
    }

    #[test]
    fn explicit_anchor_picks_override_group_expansion_in_either_order() {
        for group_first in [true, false] {
            let (mut s, a, b) = two();
            s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            s.select(|_, sel| {
                sel.set(if group_first { vec![group, a] } else { vec![a, group] });
                sel.anchors.insert(a, refs(&[(0, 0)]));
            })
            .unwrap();
            let before = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().clone();
            assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": true, "count": 2, "points": 5}));
            assert_eq!(s.doc().unwrap().selection.anchors[&a], refs(&[(0, 0)]));
            s.execute("object.move", &json!({"dx": 10, "dy": 20})).unwrap();
            let after = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap();
            for ((_, i, old), (_, _, new)) in before.anchors().zip(after.anchors()) {
                if i == 0 {
                    assert_ne!(new.p, old.p);
                } else {
                    assert_eq!(new.p, old.p, "unselected anchors stay in place");
                }
            }
        }
    }

    #[test]
    fn hidden_or_locked_selected_nodes_and_their_ancestors_are_left_out() {
        for locked in [false, true] {
            for target in ["path", "group", "ancestor", "layer"] {
                let (mut s, a, b) = two();
                let good = rect(&mut s, 200.0, 10.0, 20.0, 20.0);
                s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
                let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
                let blocked = match target {
                    "path" => a,
                    "layer" => s.doc().unwrap().doc.layers[0].id,
                    _ => group,
                };
                let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let node = doc.node_mut(blocked).unwrap();
                if locked {
                    node.locked = true;
                } else {
                    node.visible = false;
                }
                let selected = if matches!(target, "path" | "ancestor") { a } else { group };
                s.execute("select.set", &json!({"ids": [good.0, selected.0]})).unwrap();
                if target == "layer" {
                    let before = s.doc().unwrap().selection.clone();
                    assert!(s.execute(C, &json!({})).is_err());
                    assert_eq!(s.doc().unwrap().selection, before);
                } else {
                    s.execute(C, &json!({})).unwrap();
                    assert_eq!(picked(&s), (vec![good], BTreeMap::new()), "{target}, locked: {locked}");
                }
            }
        }
    }

    #[test]
    fn group_expansion_selects_each_descendant_path() {
        let (mut s, _, _) = two();
        let mut groups = vec![];
        let mut paths = vec![];
        for x in [10.0, 100.0, 200.0] {
            let a = rect(&mut s, x, 100.0, 20.0, 20.0);
            let b = rect(&mut s, x, 150.0, 20.0, 20.0);
            s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
            groups.push(NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()));
            paths.extend([a, b]);
        }
        s.select(|_, sel| sel.set(groups)).unwrap();
        s.execute(C, &json!({})).unwrap();
        assert_eq!(picked(&s), (paths, BTreeMap::new()));
    }

    #[test]
    fn appearance_row_commands_survive_preview_replacement_and_cancel() {
        for index in [json!(1), Value::Null] {
            for selection_preview in [false, true] {
                let (mut s, a, b) = two();
                mixed(&mut s, a, b);
                s.execute("appearance.addFill", &json!({})).unwrap();
                s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
                s.begin_interaction("Drag").unwrap();
                s.doc_mut().unwrap().interaction.as_mut().unwrap().tool = !selection_preview;
                if selection_preview {
                    s.preview(C, &json!({})).unwrap();
                    assert_eq!(s.appearance_item(), None);
                } else {
                    s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
                }
                s.execute("appearance.setActiveItem", &json!({"index": index})).unwrap();
                let expected = index.as_u64().map(|i| i as usize);
                s.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
                assert_eq!(s.appearance_item(), expected, "replacement preserves the explicit row command");
                s.cancel_interaction().unwrap();
                assert_eq!(s.appearance_item(), expected, "cancel preserves the explicit row command");
            }
        }
    }

    #[test]
    fn cancel_preserves_an_appearance_row_command_without_another_preview() {
        for index in [json!(1), Value::Null] {
            let (mut s, a, b) = two();
            mixed(&mut s, a, b);
            s.execute("appearance.addFill", &json!({})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
            s.begin_interaction("Drag").unwrap();
            s.doc_mut().unwrap().interaction.as_mut().unwrap().tool = true;
            s.preview(C, &json!({})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": index})).unwrap();
            s.cancel_interaction().unwrap();
            assert_eq!(s.appearance_item(), index.as_u64().map(|i| i as usize));
        }
    }

    #[test]
    fn canceling_a_selection_preview_restores_the_active_appearance_item() {
        let (mut s, a, b) = two();
        mixed(&mut s, a, b);
        s.execute("appearance.addFill", &json!({})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let before = s.doc().unwrap().doc.node(a).unwrap().appearance.items.clone();
        s.begin_interaction("Edit Points Only").unwrap();
        s.preview(C, &json!({})).unwrap();
        assert_eq!(s.appearance_item(), None);
        s.preview(C, &json!({"segmentEnds": true})).unwrap();
        assert_eq!(s.appearance_item(), None);
        s.cancel_interaction().unwrap();
        assert_eq!(s.appearance_item(), Some(0));
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let after = &s.doc().unwrap().doc.node(a).unwrap().appearance.items;
        assert_ne!(after[0], before[0]);
        assert_eq!(&after[1..], &before[1..]);
    }

    #[test]
    fn whole_paths_keep_object_transforms_and_stroke_scaling() {
        let (mut s, a, _) = two();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        let before = s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width();
        s.execute(C, &json!({})).unwrap();
        assert!(!s.doc().unwrap().selection.anchors.contains_key(&a));
        s.execute("object.transform", &json!({"matrix": [2, 0, 0, 2, 0, 0], "strokes": true})).unwrap();
        assert!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width() > before);
    }

    #[test]
    fn groups_and_compound_paths_give_way_to_their_paths_and_other_objects_leave() {
        let (mut s, a, b) = two();
        let c = rect(&mut s, 200.0, 10.0, 20.0, 20.0);
        let hidden = rect(&mut s, 200.0, 100.0, 20.0, 20.0);
        let text = NodeId(s.execute("text.create", &json!({"x": 20, "y": 200, "text": "Points"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [b.0, c.0, hidden.0, text.0]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [hidden.0]})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
        let d = rect(&mut s, 20.0, 20.0, 10.0, 10.0);
        s.execute("select.set", &json!({"ids": [a.0, d.0]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        let compound = s.doc().unwrap().selection.objects.clone();
        assert_eq!(compound.len(), 1);
        let members: Vec<NodeId> = s.doc().unwrap().doc.node(compound[0]).unwrap().children().unwrap().iter().map(|m| m.id).collect();
        assert_eq!(members.len(), 2);
        s.execute("select.set", &json!({"ids": [compound[0].0, group]})).unwrap();
        let r = s.execute(C, &json!({})).unwrap();
        assert_eq!(r, json!({"changed": true, "count": 4, "points": 16}), "{r}");
        let mut want = members;
        want.extend([b, c]);
        assert_eq!(picked(&s), (want, BTreeMap::new()), "the hidden path and the type are left out");
    }

    #[test]
    fn guide_paths_in_a_group_are_left_out_while_guides_are_locked() {
        let (mut s, a, b) = two();
        s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        let text = NodeId(s.execute("text.create", &json!({"x": 20, "y": 200, "text": "Points"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [b.0, text.0]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        let e = s.execute(C, &json!({})).unwrap_err().to_string();
        assert!(e.contains("no anchor points are selected"), "{e}");
        assert_eq!(s.doc().unwrap().selection, before);
        s.execute("select.set", &json!({"ids": [a.0, group]})).unwrap();
        assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": true, "count": 1, "points": 4}));
        assert_eq!(picked(&s), (vec![a], BTreeMap::new()));
        // Unlocked, the guide path is a path like any other.
        s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        assert_eq!(s.execute(C, &json!({})).unwrap(), json!({"changed": true, "count": 1, "points": 4}));
        assert_eq!(picked(&s), (vec![b], BTreeMap::new()));
    }

    #[test]
    fn nothing_to_keep_is_an_error_that_leaves_the_selection() {
        let (mut s, a, b) = two();
        let text = NodeId(s.execute("text.create", &json!({"x": 20, "y": 200, "text": "Points"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.none", &json!({})).unwrap();
        assert!(s.execute(C, &json!({})).is_err(), "nothing selected");
        s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]]})).unwrap();
        s.execute("select.add", &json!({"ids": [text.0]})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        let e = s.execute(C, &json!({})).unwrap_err().to_string();
        assert!(e.contains("no anchor points are selected"), "{e}");
        assert_eq!(s.doc().unwrap().selection, before);
        for p in [
            json!({"segmentEnds": null}),
            json!({"segmentEnds": "yes"}),
            json!({"segmentEnds": 1}),
            json!({"segmentEnds": [true]}),
            json!({"segmentEnd": true}),
        ] {
            s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]]})).unwrap();
            s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]], "mode": "add"})).unwrap();
            let before = s.doc().unwrap().selection.clone();
            assert!(s.execute(C, &p).is_err(), "{p}");
            assert_eq!(s.doc().unwrap().selection, before, "{p}");
        }
        assert!(Session::new().execute(C, &Value::Null).is_err(), "without a document");
    }
}
