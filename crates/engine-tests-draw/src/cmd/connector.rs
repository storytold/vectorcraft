use std::sync::Arc;

use craft_geom::{Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{
    Appearance, Document, Node, NodeId,
    connector::{Binding, Connector, Route},
};
use vectorcraft_engine::Session;

mod tests {
    use super::*;
    use vectorcraft_doc::connector::Port;

    include!("../../../engine/src/tests/support/cmd/connector/tests.rs");

    #[test]
    fn envelope_ports_suspend_existing_links_and_reject_new_ones() {
        use craft_geom::{Affine, Rect};
        use vectorcraft_doc::NodeKind;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, grid_points};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let envelope = s
            .edit("Envelope fixture", |doc, _| {
                let rect = doc.node(target).unwrap().clone();
                doc.remove(target)?;
                let id = doc.alloc_id();
                doc.insert(
                    Some(doc.layers[0].id),
                    0,
                    Node::new(
                        id,
                        NodeKind::Envelope {
                            content: vec![Arc::new(rect)],
                            kind: Box::new(EnvelopeKind::Mesh {
                                rows: 1,
                                cols: 1,
                                points: grid_points(Rect::new(300.0, 300.0, 400.0, 400.0), 1, 1),
                                handles: vec![],
                            }),
                            fidelity: 50.0,
                            editing: false,
                            options: EnvelopeOptions::NEW,
                            frame: Box::new(Affine::IDENTITY),
                        },
                    ),
                )?;
                Ok(id)
            })
            .unwrap();
        let params = json!({"start": [20, 20], "end": {"object": target.0, "port": "right"}});
        assert!(s.execute("connector.create", &params).is_err());
        s.select(|_, selection| selection.set([envelope])).unwrap();
        s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
        let wire = s.execute("connector.create", &params).unwrap()["id"].clone();
        let query = json!({"id": wire});
        let before = s.execute("connector.get", &query).unwrap();
        s.select(|_, selection| selection.set([envelope])).unwrap();
        s.execute("object.envelope.editContents", &json!({"editing": false})).unwrap();
        assert_eq!(s.execute("connector.get", &query).unwrap(), before);
        assert!(s.execute("connector.create", &params).is_err());
        s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
        s.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        assert_ne!(s.execute("connector.get", &query).unwrap()["points"], before["points"]);
        s.select(|_, selection| selection.set([envelope])).unwrap();
        s.execute("object.envelope.editContents", &json!({"editing": false})).unwrap();
        s.edit("Remove hidden source", |doc, _| {
            doc.remove(target)?;
            Ok(())
        })
        .unwrap();
        assert!(s.execute("connector.get", &query).unwrap()["end"].is_null());
        assert!(s.execute("connector.create", &params).is_err());
        assert!(s.execute("connector.create", &json!({"start": [20, 20], "end": {"object": 999999, "port": "right"}})).is_err());
    }

    #[test]
    fn revision_mask_stores_final_dimension_route() {
        let (mut s, obj) = revision_editing_mask();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = s
            .execute(
                "dimension.create",
                &json!({"source": {"kind": "extent", "node": target}, "orientation": "horizontal", "options": {"units": "pt"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let line = horizontal_dimension_line(&s.doc().unwrap().doc, NodeId(dimension));
        let wire =
            s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": line, "port": "center"}})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let live = doc.node(NodeId(wire)).unwrap().path_data().unwrap();
        let mut stored = None;
        doc.node(obj).unwrap().extras().mask.as_ref().unwrap().art.walk(&mut |n| {
            if n.id == NodeId(wire) {
                stored = n.path_data().cloned();
            }
        });
        assert_eq!(stored.as_ref(), Some(live));
    }

    #[test]
    fn mask_release_remaps_only_internal_links() {
        let (mut s, obj) = revision_editing_mask();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire =
            s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": target, "port": "right"}})).unwrap()["id"].as_u64().unwrap();
        s.edit("External binding fixture", |doc, _| {
            doc.node_mut(NodeId(wire)).unwrap().extras_mut().connector.as_mut().unwrap().start = Some(Binding { object: obj, port: Port::Right });
            Ok(())
        })
        .unwrap();
        s.execute("transparency.releaseOpacityMask", &json!({"id": obj})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut released = None;
        doc.walk(|node| {
            if let Some(connector) = node.extras().connector {
                released = Some((node.id, connector));
            }
        });
        let (copy, connector) = released.expect("released connector");
        assert_ne!(copy, NodeId(wire));
        assert!(connector.start.is_none());
        let binding = connector.end.expect("internal binding");
        assert_ne!(json!(binding.object), target);
        let old = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        s.execute("object.move", &json!({"ids": [binding.object], "dx": 25, "dy": 0})).unwrap();
        assert_eq!(s.execute("connector.get", &json!({"id": copy})).unwrap()["points"][1], json!([old.x + 25.0, old.y]));
    }

    #[test]
    fn revision_mask_reentry_keeps_internal_bindings() {
        let (mut s, obj) = revision_editing_mask();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": target, "port": "right"}})).unwrap();
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut wire = None;
        doc.node(doc.mask_edit.unwrap().layer).unwrap().walk(&mut |n| {
            if n.extras().connector.is_some() {
                wire = Some(n.id);
            }
        });
        let wire = wire.expect("reopened connector");
        let binding = doc.node(wire).unwrap().extras().connector.unwrap().end.unwrap();
        let old = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        s.execute("object.move", &json!({"ids": [binding.object.0], "dx": 25, "dy": 0})).unwrap();
        assert_eq!(s.execute("connector.get", &json!({"id": wire.0})).unwrap()["points"][1], json!([old.x + 25.0, old.y]));
    }

    #[test]
    fn revision_symbol_creation_update_and_duplicate_keep_bindings() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire = s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Bound", "ids": [target, wire]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let art = &doc.symbols.iter().find(|x| x.name == "Bound").unwrap().art;
        let mut binding = None;
        art.walk(&mut |n| {
            if let Some(c) = n.extras().connector {
                binding = c.end;
            }
        });
        let binding = binding.expect("stored binding");
        let mut found = false;
        art.walk(&mut |n| found |= n.id == binding.object);
        assert!(found);
        s.execute("symbol.edit", &json!({"name": "Bound"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut count = 0;
        doc.node(doc.symbol_edit.as_ref().unwrap().layer).unwrap().walk(&mut |n| {
            count += usize::from(n.extras().connector.is_some());
        });
        assert_eq!(count, 1);
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        s.execute("symbol.duplicate", &json!({"name": "Bound", "newName": "Copy"})).unwrap();
        let target = s.execute("shape.rectangle", &json!({"x": 200, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire = s.execute("connector.create", &json!({"start": [240, 350], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        s.execute("symbol.update", &json!({"name": "Bound", "ids": [target, wire]})).unwrap();
        for name in ["Bound", "Copy"] {
            let doc = &s.doc().unwrap().doc;
            let art = &doc.symbols.iter().find(|x| x.name == name).unwrap().art;
            let mut binding = None;
            art.walk(&mut |n| {
                if let Some(c) = n.extras().connector {
                    binding = c.end;
                }
            });
            let binding = binding.expect("retained definition binding");
            let mut found = false;
            art.walk(&mut |n| found |= n.id == binding.object);
            assert!(found);
        }
    }

    #[test]
    fn a_connector_follows_its_bound_port_and_undo_restores_both() {
        for route in ["straight", "curved", "elbow"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
            let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
            let id = session
                .execute(
                    "connector.create",
                    &json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": route}),
                )
                .unwrap()["id"]
                .clone();
            let query = json!({"id": id});
            let before = session.execute("connector.get", &query).unwrap();
            assert_eq!(before["points"], json!([[140.0, 130.0], [340.0, 130.0]]), "{route}");

            session.execute("object.move", &json!({"ids": [left], "dx": 15, "dy": 20})).unwrap();
            let moved = session.execute("connector.get", &query).unwrap();
            assert_eq!(moved["points"], json!([[155.0, 150.0], [340.0, 130.0]]), "{route}");
            assert_eq!((&moved["start"], &moved["end"]), (&before["start"], &before["end"]));

            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), before, "{route}");
        }
    }

    fn two_boxes(session: &mut Session) -> (Value, Value) {
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
        let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 240, "width": 60, "height": 60})).unwrap()["id"].clone();
        (left, right)
    }

    #[test]
    fn reversing_a_connector_reverses_both_live_bindings_and_undo_restores_them() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute(
                "connector.create",
                &json!({"start":{"object":left,"port":"bottom"},"end":{"object":right,"port":"top"},"arrow":true,"route":"elbow"}),
            )
            .unwrap()["id"]
            .clone();
        let query = json!({"id": id});
        let before = session.execute("connector.get", &query).unwrap();
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        assert_eq!(session.execute("path.reverse", &json!({})).unwrap()["changed"], 1);
        let reversed = session.execute("connector.get", &query).unwrap();
        assert_eq!(reversed["start"], before["end"]);
        assert_eq!(reversed["end"], before["start"]);
        assert_eq!(reversed["points"], json!([before["points"][1], before["points"][0]]));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap(), before);
    }

    #[test]
    fn a_detached_elbow_end_stays_selected_when_the_route_loses_a_corner() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute("connector.create", &json!({"start":{"object":left,"port":"bottom"},"end":{"object":right,"port":"top"},"route":"elbow"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let node = NodeId(id);
        session.execute("select.anchors", &json!({"id": id, "mode": "set", "anchors": [[0, 3]]})).unwrap();
        session.execute("object.move", &json!({"dx": 30, "dy": 15})).unwrap();
        let query = json!({"id": id});
        let detached = session.execute("connector.get", &query).unwrap();
        assert!(detached["end"].is_null());
        assert_eq!(detached["points"], json!([[110.0, 160.0], [400.0, 255.0]]));
        assert_eq!(session.doc().unwrap().selection.anchors.get(&node).map(|items| items.iter().copied().collect::<Vec<_>>()), Some(vec![(0, 2)]));
        session.execute("object.move", &json!({"dx": 8, "dy": 7})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"], json!([[110.0, 160.0], [408.0, 262.0]]));
    }

    fn attach_members(session: &mut Session, path: &Value) -> [NodeId; 2] {
        let members = [90, 280].map(|x| {
            let id = session.execute("shape.rectangle", &json!({"x": x, "y": 320, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            NodeId(id)
        });
        session.execute("object.objectsOnPath.attach", &json!({"path": path, "ids": members.map(|id| id.0)})).unwrap();
        members
    }

    fn member_center(session: &Session, id: NodeId) -> Point {
        session.doc().unwrap().doc.bounds_of(&[id], false).unwrap().center()
    }

    #[test]
    fn objects_on_a_connector_follow_an_ordinary_port_move() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let path =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let [first, last] = attach_members(&mut session, &path);
        assert_eq!(member_center(&session, last), Point::new(400.0, 270.0));

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        assert_eq!(member_center(&session, first), Point::new(100.0, 270.0));
        assert_eq!(member_center(&session, last), Point::new(420.0, 270.0));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), Point::new(400.0, 270.0));
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), Point::new(420.0, 270.0));
    }

    #[test]
    fn a_connector_bound_to_an_object_on_another_connector_follows_in_the_same_edit() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let guide =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let [first, last] = attach_members(&mut session, &guide);
        let binding = Binding { object: last, port: Port::Right };
        let wire = session.execute("connector.create", &json!({"start": [320, 220], "end": binding})).unwrap()["id"].clone();
        let query = json!({"id": wire});
        let original_wire = session.execute("connector.get", &query).unwrap();
        let original_last = member_center(&session, last);
        assert_eq!(original_wire["points"][1], json!([original_last.x + 10.0, original_last.y]));

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        let moved_last = member_center(&session, last);
        assert_eq!(moved_last, original_last + Vec2::new(20.0, 0.0));
        assert_eq!(member_center(&session, first), Point::new(100.0, 270.0));
        let moved = session.execute("connector.get", &query).unwrap();
        assert_eq!(moved["start"], original_wire["start"]);
        assert_eq!(moved["points"][0], original_wire["points"][0]);
        assert_eq!(moved["end"], original_wire["end"]);
        assert_eq!(moved["points"][1], json!([moved_last.x + 10.0, moved_last.y]));

        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), original_last);
        assert_eq!(session.execute("connector.get", &query).unwrap(), original_wire);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), moved_last);
        assert_eq!(session.execute("connector.get", &query).unwrap(), moved);
    }

    #[test]
    fn a_nested_member_port_updates_the_next_two_connectors_in_order() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let guide =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let rect = |session: &mut Session, x: i64| {
            session.execute("shape.rectangle", &json!({"x": x, "y": 320, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let first = rect(&mut session, 90);
        let port_shape = rect(&mut session, 280);
        let same_group = rect(&mut session, 305);
        session.execute("select.set", &json!({"ids": [port_shape, same_group]})).unwrap();
        let nested = session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        session.execute("object.objectsOnPath.attach", &json!({"path": guide, "ids": [first, nested], "pivot": 4, "rotate": 0})).unwrap();
        let next =
            session.execute("connector.create", &json!({"start": [320, 270], "end": {"object": port_shape, "port": "right"}})).unwrap()["id"].clone();
        let [_, end_member] = attach_members(&mut session, &next);
        let last =
            session.execute("connector.create", &json!({"start": [320, 220], "end": {"object": end_member, "port": "right"}})).unwrap()["id"].clone();
        let initial = session.execute("connector.get", &json!({"id": last})).unwrap();
        let origin = initial["points"][1][0].as_f64().unwrap();

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        for (connector, member) in [(&next, NodeId(port_shape)), (&last, end_member)] {
            let center = member_center(&session, member);
            let wire = session.execute("connector.get", &json!({"id": connector})).unwrap();
            assert_eq!(wire["points"][1], json!([center.x + 10.0, center.y]));
        }
        let moved = session.execute("connector.get", &json!({"id": last})).unwrap();
        assert_eq!(moved["points"][1][0].as_f64().unwrap(), origin + 20.0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &json!({"id": last})).unwrap(), initial);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &json!({"id": last})).unwrap(), moved);
    }

    #[test]
    fn a_connector_bound_to_its_own_path_member_does_not_drift_on_unrelated_edits() {
        let mut session = Session::new();
        let (unrelated, _) = two_boxes(&mut session);
        let right = session.execute("shape.rectangle", &json!({"x": 390, "y": 260, "width": 20, "height": 20})).unwrap()["id"].clone();
        let left = session.execute("shape.rectangle", &json!({"x": 90, "y": 250, "width": 20, "height": 20})).unwrap()["id"].clone();
        let wire =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": right, "port": "right"}})).unwrap()["id"].clone();
        session.execute("object.objectsOnPath.attach", &json!({"path": wire, "ids": [left, right], "pivot": 4, "rotate": 0})).unwrap();
        let query = json!({"id": wire});
        let previous = session.execute("connector.get", &query).unwrap();
        let member = NodeId(right.as_u64().unwrap());
        let center = member_center(&session, member);
        assert_eq!(previous["end"], json!({"object": right, "port": "right"}));
        for dx in [4, 6] {
            session.execute("object.move", &json!({"ids": [unrelated], "dx": dx, "dy": 0})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), previous);
            assert_eq!(member_center(&session, member), center);
        }
        session.execute("object.objectsOnPath.detach", &json!({"member": right})).unwrap();
        let restored = session.execute("connector.get", &query).unwrap();
        assert_eq!(restored["end"], previous["end"]);
        assert_eq!(restored["points"][1], json!([center.x + 10.0, center.y]));
    }

    #[test]
    fn dependent_art_follows_a_connector_while_its_symbol_is_being_edited() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let text = session
            .execute("text.create", &json!({"x": 32, "y": 28, "text": "words ".repeat(250), "size": 14, "area": {"width": 450, "height": 300}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let shape = session.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 40, "height": 40})).unwrap()["id"].clone();
        session.execute("symbol.new", &json!({"name": "Source", "ids": [shape]})).unwrap();
        let instance = session.execute("symbol.place", &json!({"name": "Source", "x": 290, "y": 210})).unwrap()["id"].as_u64().unwrap();
        let binding = Binding { object: NodeId(instance), port: Port::Right };
        let id = session.execute("connector.create", &json!({"start": [100, 210], "end": binding})).unwrap()["id"].clone();
        let query = json!({"id": id});
        let source = json!({"source": {"kind": "extent", "node": id}, "options": {"units": "pt"}});
        let dimension = session.execute("dimension.create", &source).unwrap()["id"].as_u64().unwrap();
        let [_, last] = attach_members(&mut session, &id);
        let elbow = session.execute("connector.create", &json!({"start": [90, 60], "end": binding, "route": "elbow"})).unwrap()["id"].clone();
        session.execute("object.textWrap.make", &json!({"ids": [elbow], "offset": 6})).unwrap();
        let measure = |session: &Session| {
            let doc = &session.doc().unwrap().doc;
            doc.node(NodeId(dimension)).unwrap().extras().dimension.as_deref().unwrap().b
        };
        let wrap = |session: &Session| {
            let node = session.doc().unwrap().doc.node(NodeId(text)).unwrap();
            let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected area text") };
            text.wrap.clone()
        };
        let before_measure = measure(&session);
        assert_eq!(before_measure, Point::new(310.0, 210.0));
        assert_eq!(member_center(&session, last), before_measure);
        session.execute("symbol.edit", &json!({"id": instance})).unwrap();
        let before = session.execute("connector.get", &query).unwrap()["points"][1].clone();
        let before_wrap = wrap(&session);
        assert!(!before_wrap.is_empty());
        let doc = &session.doc().unwrap().doc;
        let editing = doc.symbol_edit.as_ref().unwrap().layer;
        let art = doc.node(editing).unwrap().children().unwrap()[0].id;
        session.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
        let doc = &session.doc().unwrap().doc;
        assert!(doc.symbol_edit.is_some());
        let (port, _) = binding.resolve(doc, &doc.symbol_boxes()).unwrap();
        let expected = json!([port.x, port.y]);
        assert_ne!(expected, before);
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"][1], expected);
        assert_eq!(measure(&session), port, "the dimension follows the updated connector in the same edit");
        assert_eq!(member_center(&session, last), port);
        let widened_wrap = wrap(&session);
        assert!(widened_wrap != before_wrap && !widened_wrap.is_empty());
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"][1], before);
        assert_eq!(measure(&session), before_measure);
        assert_eq!(member_center(&session, last), before_measure);
        assert_eq!(wrap(&session), before_wrap);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(measure(&session), port);
        assert_eq!(member_center(&session, last), port);
        assert_eq!(wrap(&session), widened_wrap);
    }

    #[test]
    fn shaper_art_follows_a_connector_while_its_symbol_is_being_edited() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let seed = session.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 40, "height": 40})).unwrap()["id"].clone();
        session.execute("symbol.new", &json!({"name": "Port", "ids": [seed]})).unwrap();
        let symbol = session.execute("symbol.place", &json!({"name": "Port", "x": 290, "y": 300})).unwrap()["id"].clone();
        let shape = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [shape], "color": "#54c97c"})).unwrap();
        let wire = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": symbol, "port": "right"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let shaper =
            session.execute("shaper.scribble", &json!({"ids": [shape, wire], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap();
        let check_fill_edge = |session: &Session, left: f64| {
            let doc = &session.doc().unwrap().doc;
            let children = doc.node(NodeId(shaper)).unwrap().children().unwrap();
            let mut fills =
                children.iter().filter(|node| node.name.as_deref().is_some_and(|name| name.starts_with(vectorcraft_doc::shaper::FILL_PREFIX)));
            let fill = fills.next().unwrap();
            assert!(fills.next().is_none());
            let bounds = fill.geometric_bounds().unwrap();
            assert!((bounds.min_x() - left).abs() < 1e-6 && (bounds.max_x() - 250.0).abs() < 1e-6, "{bounds:?}");
        };
        session.execute("symbol.edit", &json!({"id": symbol})).unwrap();
        check_fill_edge(&session, 205.0);
        let doc = &session.doc().unwrap().doc;
        let layer = doc.symbol_edit.as_ref().unwrap().layer;
        let art = doc.node(layer).unwrap().children().unwrap()[0].id;
        session.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
        check_fill_edge(&session, 215.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check_fill_edge(&session, 205.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check_fill_edge(&session, 215.0);
    }

    #[test]
    fn a_connector_follows_the_fill_rebuilt_after_editing_a_shaper_original() {
        let (mut session, group, original, fill) = shaper_original_move_case();
        let binding = json!({"object": fill, "port": "left"});
        let wire = session.execute("connector.create", &json!({"start": [250, 150], "end": binding})).unwrap()["id"].clone();
        let check = |session: &mut Session, expected_x: f64| {
            let doc = &session.doc().unwrap().doc;
            let port = Binding { object: fill, port: Port::Left }.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            assert!((port.x - expected_x).abs() < 1e-6, "{port:?}");
            let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
            assert_eq!(connector["end"], binding);
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        enter_shaper_construction(&mut session, group, original);
        check(&mut session, 0.0);
        session.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        check(&mut session, 10.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&mut session, 0.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&mut session, 10.0);
    }

    #[test]
    fn a_dimension_measures_the_fill_rebuilt_after_editing_a_shaper_original() {
        let (mut session, group, original, fill) = shaper_original_move_case();
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": fill}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let check = |session: &Session, expected_width: f64| {
            let doc = &session.doc().unwrap().doc;
            let width = doc.node(fill).unwrap().geometric_bounds().unwrap().width();
            assert!((width - expected_width).abs() < 1e-6, "fill width is {width}");
            let measured = doc.node(dimension).unwrap().extras().dimension.as_deref().unwrap();
            assert_eq!(measured.source.as_ref().unwrap().nodes(), vec![fill]);
            assert!((measured.length - width).abs() < 1e-6, "dimension measures {}; fill width is {width}", measured.length);
        };
        enter_shaper_construction(&mut session, group, original);
        check(&session, 150.0);
        session.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        check(&session, 140.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&session, 150.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&session, 140.0);
    }

    #[test]
    fn a_connector_follows_a_redrawn_dimension_line_in_the_same_edit() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": target}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let doc = &session.doc().unwrap().doc;
        let binding = Binding { object: horizontal_dimension_line(doc, dimension), port: Port::Center };
        let initial = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        let wire = session.execute("connector.create", &json!({"start": [300, 280], "end": binding})).unwrap()["id"].clone();
        let check = |session: &mut Session, dx: f64| {
            let doc = &session.doc().unwrap().doc;
            let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            assert!(port.distance(initial + Vec2::new(dx, 0.0)) < 1e-6, "{port:?}");
            let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
            assert_eq!(connector["end"], json!(binding));
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        check(&mut session, 0.0);
        session.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        check(&mut session, 25.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&mut session, 0.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&mut session, 25.0);
    }

    /// A connector in a blend key is routed again after the dimension it follows is redrawn. The
    /// edit stores the match of its final path, whose other end the closed shape now folds from.
    #[test]
    fn a_blend_stores_the_match_of_a_key_rerouted_by_a_redrawn_dimension() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        check_rerouted_blend_key(session, |_| None);
    }

    /// The symbol being edited keeps the match too.
    #[test]
    fn an_edited_symbol_stores_the_match_of_a_rerouted_blend_key() {
        check_rerouted_blend_key(editing_symbol(), |doc| Some(doc.symbols.iter().find(|x| x.name == "Test").unwrap().art.clone()));
    }

    /// The opacity mask being edited keeps the match too.
    #[test]
    fn an_edited_opacity_mask_stores_the_match_of_a_rerouted_blend_key() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let object = session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 700, "height": 500})).unwrap()["id"].as_u64().unwrap();
        let mask = session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
        session.execute("select.set", &json!({"ids": [object, mask]})).unwrap();
        session.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        session.execute("transparency.editOpacityMask", &json!({})).unwrap();
        check_rerouted_blend_key(session, |doc| Some(doc.node(NodeId(object)).unwrap().extras().mask.as_ref().unwrap().art.clone()));
    }

    /// Blends a connector that follows a dimension, moves what the dimension measures, and checks
    /// the blend's stored match. `saved` returns the art that the layer being edited is kept as.
    fn check_rerouted_blend_key(mut session: Session, saved: impl Fn(&Document) -> Option<Arc<Node>>) {
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        let target = id(session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap());
        let source = json!({"kind": "extent", "node": target});
        let dimension =
            id(session.execute("dimension.create", &json!({"source": source, "orientation": "horizontal", "options": {"units": "pt"}})).unwrap());
        let line = horizontal_dimension_line(&session.doc().unwrap().doc, dimension);
        let wire =
            id(session.execute("connector.create", &json!({"start": [300, 280], "end": Binding { object: line, port: Port::Center }})).unwrap());
        // A diamond that starts at its right corner.
        let diamond = id(session.execute("path.create", &json!({"d": "M440 400 L400 440 L360 400 L400 360 Z"})).unwrap());
        let mut grouped = |child: NodeId| {
            session.execute("select.set", &json!({"ids": [child]})).unwrap();
            id(session.execute("object.group", &json!({})).unwrap())
        };
        let keys = [grouped(wire), grouped(diamond)];
        let blend = id(session.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
        let stored = |session: &Session| {
            let doc = &session.doc().unwrap().doc;
            let vectorcraft_doc::NodeKind::Blend { children, spec } = &doc.node(blend).unwrap().kind else { panic!("expected a blend") };
            let drawn = vectorcraft_doc::blend::blend_matches(children, spec);
            assert_eq!(spec.matches, drawn, "the stored match describes the final keys");
            if let Some(art) = saved(doc) {
                let mut kept = None;
                art.walk(&mut |n| {
                    if let vectorcraft_doc::NodeKind::Blend { spec, .. } = &n.kind {
                        kept = Some(spec.matches.iter().map(|pair| pair.contours.clone()).collect::<Vec<_>>());
                    }
                });
                assert_eq!(kept, Some(drawn.iter().map(|pair| pair.contours.clone()).collect()), "the saved art keeps the match");
            }
            drawn[0].contours[0].fold
        };
        let first = stored(&session);
        assert!(first.is_some(), "the open connector folds to pair with the diamond");
        session.execute("object.move", &json!({"ids": [target], "dx": 400, "dy": 0})).unwrap();
        let moved = stored(&session);
        assert_ne!(moved, first, "the connector now folds from its other end");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(stored(&session), first);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(stored(&session), moved);
    }

    #[test]
    fn a_connector_in_a_dimension_feedback_cycle_keeps_its_endpoints_and_binding() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let wire = NodeId(session.execute("connector.create", &json!({"start": [100, 100], "end": [260, 100]})).unwrap()["id"].as_u64().unwrap());
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": wire}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let doc = &session.doc().unwrap().doc;
        let binding = Binding { object: horizontal_dimension_line(doc, dimension), port: Port::Center };
        let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        assert!(port.distance(Point::new(260.0, 100.0)) > 1.0);
        session
            .edit("Bind connector", |doc, _| {
                doc.node_mut(wire).unwrap().extras_mut().connector.as_mut().unwrap().end = Some(binding);
                Ok(())
            })
            .unwrap();
        session.execute("shape.rectangle", &json!({"x": 410, "y": 100, "width": 10, "height": 20})).unwrap();
        let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
        assert_eq!(connector["end"], json!(binding));
        assert_eq!(connector["points"], json!([[100.0, 100.0], [260.0, 100.0]]));
    }

    fn shaper_original_move_case() -> (Session, NodeId, NodeId, NodeId) {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [left], "color": "#ff0000"})).unwrap();
        let right = session.execute("shape.rectangle", &json!({"x": 50, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [right], "color": "#0000ff"})).unwrap();
        let group = NodeId(
            session
                .execute("shaper.scribble", &json!({"ids": [left, right], "points": [[25, 20], [75, 35], [30, 50], [125, 65], [75, 80], [125, 85]]}))
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let fill = only_shaper_fill(&session, group);
        (session, group, NodeId(left.as_u64().unwrap()), fill)
    }

    fn enter_shaper_construction(session: &mut Session, group: NodeId, original: NodeId) {
        use crate::ViewInfo;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        session.execute("select.set", &json!({"ids": [group]})).unwrap();
        let view = ViewInfo { smart_guides: false, ..Default::default() };
        session.select_tool("shaper", view).unwrap();
        session.pointer(&PointerEvent::new(PointerKind::DoubleClick, 25.0, 50.0), view).unwrap();
        session.select_tool("selection", view).unwrap();
        assert_eq!(session.doc().unwrap().selection.objects, vec![original]);
    }

    #[test]
    fn connector_stays_bound_to_a_flattened_live_line() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].clone();
        let start = json!({"object": line, "port": "right"});
        let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [2, 0, 0, 0, 0, 40]})).unwrap();
        let info = s.execute("connector.get", &connector).unwrap();
        assert_eq!(info["start"], start);
        assert_eq!(info["points"][0], json!([280.0, 40.0]));
    }

    #[test]
    fn edited_flattened_line_keeps_its_port_endpoint_through_shear() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].clone();
        let start = json!({"object": line, "port": "right"});
        let wire = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 0, 0, 0, 0, 20]})).unwrap();
        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 40})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap()["points"][0], json!([140.0, 60.0]));
        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 0, -2, 1, 100, 0]})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap()["points"][0], json!([120.0, 60.0]));
        s.execute("path.reverse", &json!({"ids": [line]})).unwrap();
        let info = s.execute("connector.get", &wire).unwrap();
        assert_eq!(info["start"], start);
        assert_eq!(info["points"][0], json!([120.0, 60.0]));
    }

    #[test]
    fn subdividing_a_flattened_line_keeps_its_binding() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].clone();
        let end = json!({"object": line, "port": "right"});
        let wire = s.execute("connector.create", &json!({"start": [350, 350], "end": end})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 2, 0, 0, 0, 0]})).unwrap();
        let before = s.execute("connector.get", &wire).unwrap();
        for segment in [0, 1] {
            s.execute("path.insertAnchor", &json!({"id": line, "segment": segment, "t": 0.37})).unwrap();
            assert_eq!(s.execute("connector.get", &wire).unwrap(), before);
        }
        s.execute("path.reverse", &json!({"ids": [line]})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap(), before);
        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 1, "dy": 0})).unwrap();
        assert!(s.execute("connector.get", &wire).unwrap()["end"].is_null());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap(), before);
        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 100, "dy": 200})).unwrap();
        assert!(s.execute("connector.get", &wire).unwrap()["end"].is_null());
    }

    #[test]
    fn singular_shear_preserves_the_port_position() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 40})).unwrap()["id"].as_u64().map(NodeId).unwrap();
        let start = json!({"object": line, "port": "top"});
        let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        let before = s.execute("connector.get", &connector).unwrap();
        let x = before["points"][0][0].as_f64().unwrap();
        let y = before["points"][0][1].as_f64().unwrap();

        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 0, 1, 0, 0, 0]})).unwrap();
        let after = s.execute("connector.get", &connector).unwrap();
        assert_eq!(after["start"], start);
        assert_eq!(after["points"][0], json!([x + y, 0.0]));

        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        s.execute("object.expandShape", &json!({})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [0, 1, -1, 0, 160, 0]})).unwrap();
        let after = s.execute("connector.get", &connector).unwrap();
        assert_eq!(after["start"], start);
        assert_eq!(after["points"][0], json!([160.0, x + y]));

        let saved = serde_json::to_value(&s.doc().unwrap().doc).unwrap();
        let loaded: Document = serde_json::from_value(saved).unwrap();
        let top = Binding { object: line, port: Port::Top };
        assert_eq!(top.resolve(&loaded, &loaded.symbol_boxes()), Some((Point::new(160.0, x + y), Vec2::new(0.0, -1.0))));

        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 60})).unwrap();
        let resized = s.execute("connector.get", &connector).unwrap();
        assert_eq!(resized["start"], start);
        assert_eq!(resized["points"][0], json!([160.0, 120.0 + 2.0 * (x + y - 120.0)]));
    }

    #[test]
    fn rebuilt_live_line_has_usable_ports_after_collapse() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].as_u64().map(NodeId).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [0, 0, 0, 0, 100, 20]})).unwrap();
        s.execute("object.setLiveShape", &json!({"ids": [line], "lineLength": 40})).unwrap();

        let start = json!({"object": line, "port": "right"});
        let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        let info = s.execute("connector.get", &connector).unwrap();
        assert_eq!(info["points"][0], json!([140.0, 20.0]));
        let doc = &s.doc().unwrap().doc;
        let top = Binding { object: line, port: Port::Top };
        assert_eq!(top.resolve(doc, &doc.symbol_boxes()), Some((Point::new(120.0, 20.0), Vec2::new(0.0, -1.0))));
    }

    #[test]
    fn flattening_keeps_the_reflected_line_port() {
        for (end, port, reflection, flatten) in
            [((140, 20), "right", [-1, 0, 0, 1, 240, 0], [1, 0, 0, 0, 0, 20]), ((100, 60), "bottom", [1, 0, 0, -1, 0, 80], [0, 0, 0, 1, 100, 0])]
        {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": end.0, "y2": end.1})).unwrap()["id"].clone();
            let start = json!({"object": line, "port": port});
            let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
            s.execute("object.transform", &json!({"ids": [line], "matrix": reflection})).unwrap();
            let reflected = s.execute("connector.get", &connector).unwrap();
            assert_eq!(reflected["points"][0], json!([100.0, 20.0]));

            s.execute("object.transform", &json!({"ids": [line], "matrix": flatten})).unwrap();
            let flattened = s.execute("connector.get", &connector).unwrap();
            assert_eq!(flattened["start"], start);
            assert_eq!(flattened["points"][0], reflected["points"][0], "{port} port");
        }
    }

    #[test]
    fn expanding_a_flattened_line_keeps_its_connector_bound() {
        for (command, options) in [("object.expand", json!({"object": true, "stroke": false, "fill": false})), ("object.expandShape", json!({}))] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].as_u64().map(NodeId).unwrap();
            let start = json!({"object": line, "port": "right"});
            let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
            s.execute("object.transform", &json!({"ids": [line], "matrix": [2, 0, 0, 0, 0, 40]})).unwrap();
            let before = s.doc().unwrap().doc.node(line).unwrap().path_data().unwrap().clone();

            s.execute("select.set", &json!({"ids": [line]})).unwrap();
            s.execute(command, &options).unwrap();
            let expanded = s.doc().unwrap().doc.node(line).unwrap();
            assert!(expanded.live_shape().is_none());
            assert_eq!(expanded.path_data(), Some(&before));
            let info = s.execute("connector.get", &connector).unwrap();
            assert_eq!(info["start"], start, "{command}");
            assert_eq!(info["points"][0], json!([280.0, 40.0]));

            s.execute("object.transform", &json!({"ids": [line], "matrix": [0, 1, -1, 0, 160, 0]})).unwrap();
            let moved = s.execute("connector.get", &connector).unwrap();
            assert_eq!(moved["start"], start);
            assert_eq!(moved["points"][0], json!([120.0, 280.0]));
        }
    }

    #[test]
    fn command_binds_only_visible_shaper_art() {
        let (mut s, group, original, fill) = shaper_original_move_case();
        let to = |id| json!({"start": [350, 350], "end": {"object": id, "port": "center"}});
        assert!(s.execute("connector.create", &to(original)).is_err());
        assert!(s.execute("connector.create", &to(fill)).is_ok());
        enter_shaper_construction(&mut s, group, original);
        assert!(s.execute("connector.create", &to(fill)).is_err());
        assert!(s.execute("connector.create", &to(original)).is_ok());
        s.execute("object.exitIsolation", &json!({})).unwrap();
        assert!(s.execute("connector.create", &to(original)).is_err());
    }

    #[test]
    fn command_binds_an_individually_isolated_shaper_original() {
        let (mut s, _, original, _) = shaper_original_move_case();
        let other = {
            let doc = &s.doc().unwrap().doc;
            let originals = doc.node(doc.parent_of(original).unwrap()).unwrap();
            originals.children().unwrap().iter().find(|node| node.id != original).unwrap().id
        };
        let to = |id| json!({"start": [350, 350], "end": {"object": id, "port": "center"}});
        s.execute("object.isolate", &json!({"id": original})).unwrap();
        assert_eq!(s.doc().unwrap().isolation, Some(original));
        assert!(s.execute("connector.create", &to(other)).is_err());
        let connector = s.execute("connector.create", &to(original)).unwrap();
        assert_eq!(s.execute("connector.get", &connector).unwrap()["end"], to(original)["end"]);
        s.execute("object.exitIsolation", &json!({})).unwrap();
        assert!(s.execute("connector.create", &to(original)).is_err());
    }

    #[test]
    fn an_ordinary_connector_move_updates_the_dimension_of_a_rebuilt_shaper_fill() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = session.execute("shape.rectangle", &json!({"x": 270, "y": 280, "width": 40, "height": 40})).unwrap()["id"].clone();
        let shape = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [shape], "color": "#54c97c"})).unwrap();
        let wire = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": target, "port": "right"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let shaper =
            session.execute("shaper.scribble", &json!({"ids": [shape, wire], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap();
        let fill = only_shaper_fill(&session, NodeId(shaper));
        let binding = json!({"object": fill, "port": "left"});
        let outgoing = session.execute("connector.create", &json!({"start": [350, 130], "end": binding})).unwrap()["id"].clone();
        let dimension = session
            .execute(
                "dimension.create",
                &json!({"source": {"kind": "extent", "node": fill}, "orientation": "horizontal", "options": {"units": "pt"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let check_fill_and_measurement = |session: &mut Session, expected_left: f64| {
            let doc = &session.doc().unwrap().doc;
            let bounds = doc.node(fill).unwrap().geometric_bounds().unwrap();
            assert!((bounds.min_x() - expected_left).abs() < 1e-6 && (bounds.max_x() - 250.0).abs() < 1e-6, "{bounds:?}");
            let d = doc.node(NodeId(dimension)).unwrap().extras().dimension.as_deref().unwrap();
            assert_eq!(d.source.as_ref().unwrap().nodes(), vec![fill]);
            assert!((d.length - bounds.width()).abs() < 1e-6, "dimension measures {}; fill width is {}", d.length, bounds.width());
            let port = Binding { object: fill, port: Port::Left }.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            let connector = session.execute("connector.get", &json!({"id": outgoing})).unwrap();
            assert_eq!(connector["end"], binding);
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        check_fill_and_measurement(&mut session, 205.0);
        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        check_fill_and_measurement(&mut session, 215.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check_fill_and_measurement(&mut session, 205.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check_fill_and_measurement(&mut session, 215.0);
    }
    #[test]
    fn review_compound_port_waits_for_connector_children() {
        let mut session = Session::new();
        let (left, _) = two_boxes(&mut session);
        let wire = session.execute("connector.create", &json!({"start": [200, 180], "end": {"object": left, "port": "right"}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let compound = session
            .edit("Compound fixture", |doc, _| {
                let child = doc.remove(NodeId(wire))?;
                let id = doc.alloc_id();
                doc.insert(
                    Some(doc.layers[0].id),
                    0,
                    Node::new(id, vectorcraft_doc::NodeKind::Compound { children: vec![child], rule: craft_geom::FillRule::NonZero }),
                )?;
                Ok(id)
            })
            .unwrap();
        let binding = Binding { object: compound, port: Port::Left };
        let outer = session.execute("connector.create", &json!({"start": [400, 300], "end": binding})).unwrap()["id"].clone();
        session.execute("object.move", &json!({"ids": [left], "dx": -50, "dy": 0})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        assert_eq!(session.execute("connector.get", &json!({"id": outer})).unwrap()["points"][1], json!([port.x, port.y]));
    }

    fn editing_symbol() -> Session {
        let mut s = Session::new();
        let (left, _) = two_boxes(&mut s);
        s.execute("symbol.new", &json!({"name": "Test", "ids": [left]})).unwrap();
        s.execute("symbol.edit", &json!({"name": "Test"})).unwrap();
        s
    }

    #[test]
    fn review_symbol_reentry_remaps_internal_connector_bindings() {
        let mut s = editing_symbol();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire =
            s.execute("connector.create", &json!({"start": [300, 280], "end": {"object": target, "port": "right"}})).unwrap()["id"].as_u64().unwrap();
        let external = s.doc().unwrap().doc.layers[0]
            .children()
            .unwrap()
            .iter()
            .find(|node| matches!(node.kind, vectorcraft_doc::NodeKind::Path { .. }))
            .unwrap()
            .id;
        s.edit("External binding fixture", |doc, _| {
            doc.node_mut(NodeId(wire)).unwrap().extras_mut().connector.as_mut().unwrap().start =
                Some(Binding { object: external, port: Port::Right });
            Ok(())
        })
        .unwrap();
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        // A file reopened with connectors only in stored symbol art has no live routes yet.
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).connectors = false;
        s.execute("symbol.edit", &json!({"name": "Test"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let layer = doc.symbol_edit.as_ref().unwrap().layer;
        let mut found = None;
        doc.node(layer).unwrap().walk(&mut |n| {
            if let Some(c) = n.extras().connector {
                assert!(c.start.is_none(), "targets outside the copied artwork are detached");
                found = Some((n.id, c.end.unwrap()));
            }
        });
        let (wire, binding) = found.expect("reentry keeps the connector");
        let old = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        s.execute("object.move", &json!({"ids": [binding.object], "dx": 25, "dy": 0})).unwrap();
        assert_eq!(s.execute("connector.get", &json!({"id": wire})).unwrap()["points"][1], json!([old.x + 25.0, old.y]));
    }

    #[test]
    fn review_symbol_stores_final_dimension_connector_route() {
        let mut s = editing_symbol();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = s
            .execute(
                "dimension.create",
                &json!({"source": {"kind": "extent", "node": target}, "orientation": "horizontal", "options": {"units": "pt"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let line = horizontal_dimension_line(&s.doc().unwrap().doc, NodeId(dimension));
        let wire =
            s.execute("connector.create", &json!({"start": [140, 800], "end": {"object": line, "port": "center"}, "route": "curved"})).unwrap()["id"]
                .as_u64()
                .unwrap();
        // Keep an outside instance and its connector off the symbol editing layer.
        let (outer, outside_binding) = s
            .edit("Outside symbol connector fixture", |doc, _| {
                let layer = doc.layers[0].id;
                let instance = doc.alloc_id();
                doc.insert(
                    Some(layer),
                    usize::MAX,
                    Node::new(
                        instance,
                        vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Test".into(), xf: craft_geom::Affine::translate((300.0, 100.0)) },
                    ),
                )?;
                let binding = Binding { object: instance, port: Port::Left };
                let (end, direction) = binding.resolve(doc, &doc.symbol_boxes()).unwrap();
                let outer = doc.alloc_id();
                let mut node =
                    Node::path(outer, Route::Straight.path(Point::new(450.0, 80.0), end, Vec2::ZERO, direction), Appearance::default_art());
                node.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: Some(binding), keep_copied_route: false });
                doc.insert(Some(layer), usize::MAX, node)?;
                Ok((outer, binding))
            })
            .unwrap();
        s.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let live = doc.node(NodeId(wire)).unwrap().path_data().unwrap();
        let mut stored = None;
        doc.symbols.iter().find(|s| s.name == "Test").unwrap().art.walk(&mut |n| {
            if n.id == NodeId(wire) {
                stored = Some(n.path_data().unwrap().clone());
            }
        });
        let expected = live.transformed(doc.symbol_edit.as_ref().unwrap().xf.inverse());
        assert_eq!(stored.as_ref(), Some(&expected));
        let port = outside_binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        assert_eq!(s.execute("connector.get", &json!({"id": outer})).unwrap()["points"][1], json!([port.x, port.y]));
    }

    #[test]
    fn compound_connector_cycle_keeps_geometry_and_links_stable() {
        let mut session = Session::new();
        two_boxes(&mut session);
        let wire = session.execute("connector.create", &json!({"start": [200, 180], "end": [300, 180]})).unwrap()["id"].as_u64().unwrap();
        let original_points = session.execute("connector.get", &json!({"id": wire})).unwrap()["points"].clone();
        session
            .edit("Compound cycle fixture", |doc, _| {
                let mut child = doc.remove(NodeId(wire))?;
                let compound = doc.alloc_id();
                Arc::make_mut(&mut child).extras_mut().connector.as_mut().unwrap().end = Some(Binding { object: compound, port: Port::Left });
                doc.insert(
                    Some(doc.layers[0].id),
                    0,
                    Node::new(compound, vectorcraft_doc::NodeKind::Compound { children: vec![child], rule: craft_geom::FillRule::NonZero }),
                )?;
                Ok(())
            })
            .unwrap();
        let before = session.execute("connector.get", &json!({"id": wire})).unwrap();
        assert_eq!(before["points"], original_points, "a cycle retains its explicit endpoints");
        for _ in 0..2 {
            session.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 10, "height": 10})).unwrap();
            assert_eq!(session.execute("connector.get", &json!({"id": wire})).unwrap(), before);
        }
    }
}
