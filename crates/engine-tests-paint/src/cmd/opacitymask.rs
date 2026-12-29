use vectorcraft_doc::{Node, NodeId};
use vectorcraft_engine::Session;

mod tests {
    use super::*;
    use serde_json::json;

    include!("../../../engine/src/tests/support/cmd/opacitymask/tests.rs");

    /// Selecting compound members edits the opacity the compound draws, once for both selected paths.
    #[test]
    fn transparency_of_selected_members_lives_on_the_compound() {
        for make in ["object.compoundPath.make", "object.compoundShape.make"] {
            let (mut s, a, b) = session_with_two();
            select(&mut s, &[a, b]);
            let compound = s.execute(make, &json!({})).unwrap()["id"].as_u64().unwrap();
            select(&mut s, &[a, b]);
            s.execute("transparency.set", &json!({"opacity": 50})).unwrap();

            let opacity = |s: &Session, id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().opacity;
            assert_eq!(opacity(&s, compound), 0.5, "{make}: the drawn compound takes the edit");
            assert_eq!((opacity(&s, a), opacity(&s, b)), (1.0, 1.0), "{make}: both member paths keep their stored opacity");
            let info = s.execute("transparency.info", &json!({})).unwrap();
            assert_eq!(info["ids"], json!([compound]), "{make}: one target represents both selected paths");
            assert_eq!(info["opacity"], json!(50.0), "{make}: the panel reads the drawn opacity");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(opacity(&s, compound), 1.0, "{make}: one Undo restores the compound");
        }
    }

    /// An opacity mask created on a compound member remains accessible by selection and by ID.
    #[test]
    fn a_compound_members_opacity_mask_remains_editable() {
        for make in ["object.compoundPath.make", "object.compoundShape.make"] {
            let (mut s, a, b) = session_with_two();
            select(&mut s, &[a, b]);
            s.execute(make, &json!({})).unwrap();
            let created = s.execute("transparency.makeOpacityMask", &json!({"ids": [a]})).unwrap();
            assert_eq!(created["id"], json!(a), "{make}: the mask belongs to the named member");
            s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
            select(&mut s, &[a]);
            for target in [json!({}), json!({"id": a})] {
                let info = s.execute("transparency.opacityMaskInfo", &target).unwrap();
                assert_eq!(info[0]["id"], json!(a), "{make}: the member's mask remains visible");
            }
            s.execute("transparency.disableOpacityMask", &json!({"id": a})).unwrap();
            let info = s.execute("transparency.opacityMaskInfo", &json!({"id": a})).unwrap();
            assert_eq!(info[0]["disabled"], json!(true));
            s.execute("transparency.releaseOpacityMask", &json!({"id": a})).unwrap();
            let info = s.execute("transparency.opacityMaskInfo", &json!({"id": a})).unwrap();
            assert_eq!(info, json!([]));
        }
    }

    #[test]
    fn make_moves_top_object_into_mask() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        let r = s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        assert_eq!(r["id"].as_u64(), Some(a));
        assert_eq!(r["editing"], false);
        let d = &s.doc().unwrap().doc;
        assert!(d.node(NodeId(b)).is_none(), "mask art left the layer tree");
        let m = d.node(NodeId(a)).unwrap().extras().mask.as_deref().unwrap();
        assert!(m.clip && m.linked && !m.invert && !m.disabled);
        assert_eq!(m.art.id, NodeId(b));
    }

    #[test]
    fn make_groups_several_objects() {
        let (mut s, a, b) = session_with_two();
        let c = s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        select(&mut s, &[a, b, c]);
        let g = s.execute("transparency.makeOpacityMask", &json!({"clip": false})).unwrap()["id"].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        let n = d.node(NodeId(g)).unwrap();
        assert_eq!(n.children().unwrap().len(), 2);
        assert!(!n.extras().mask.as_ref().unwrap().clip);
    }

    #[test]
    fn make_masks_the_art_of_layers_under_a_mask_object() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = |s: &mut Session, x: u64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let l1 = s.doc().unwrap().doc.layers[0].id.0;
        let (a, a2) = (rect(&mut s, 0), rect(&mut s, 30));
        let l2 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let (b, b2) = (rect(&mut s, 60), rect(&mut s, 90));
        s.execute("layer.new", &json!({})).unwrap();
        let top = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 150, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let layer_ids = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.id.0).collect::<Vec<_>>();
        let before = s.doc().unwrap().doc.layers.clone();
        // Two layers, and a layer with an object of another layer: the masked group takes the
        // layers' art, and the layers stay where they are.
        for (ids, grouped, left) in [(vec![l1, l2, top], vec![a, a2, b, b2], vec![]), (vec![l1, b, top], vec![a, a2, b], vec![b2])] {
            let g = s.execute("transparency.makeOpacityMask", &json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap();
            let d = &s.doc().unwrap().doc;
            assert_eq!(layer_ids(&s), before.iter().map(|l| l.id.0).collect::<Vec<_>>(), "{ids:?}: no layer moved");
            let n = d.node(NodeId(g)).unwrap();
            assert!(!n.is_layer() && n.extras().mask.is_some(), "{ids:?}");
            assert!(d.parent_of(NodeId(g)).and_then(|p| d.node(p)).is_some_and(Node::is_layer), "{ids:?}: the group is in a layer");
            assert_eq!(n.children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), grouped, "{ids:?}");
            for id in left {
                assert_eq!(d.parent_of(NodeId(id)), Some(NodeId(l2)), "{ids:?}: {id} stays in its layer");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.layers, before, "{ids:?}: undo");
        }
        // A hidden layer gives none of its art.
        s.execute("layer.setProps", &json!({"id": l2, "visible": false})).unwrap();
        let g = s.execute("transparency.makeOpacityMask", &json!({ "ids": [l1, l2, top] })).unwrap()["id"].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.node(NodeId(g)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), vec![a, a2]);
        assert_eq!((d.parent_of(NodeId(b)), d.parent_of(NodeId(b2))), (Some(NodeId(l2)), Some(NodeId(l2))));
    }

    #[test]
    fn make_takes_the_mask_from_the_art_of_a_layer_on_top() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = |s: &mut Session, x: u64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let l1 = s.doc().unwrap().doc.layers[0].id.0;
        let (a, a2) = (rect(&mut s, 0), rect(&mut s, 30));
        let l2 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let (b, b2) = (rect(&mut s, 60), rect(&mut s, 90));
        let l3 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let top = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 150, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        let layer_ids: Vec<u64> = before.iter().map(|l| l.id.0).collect();
        // The topmost object of the top layer is the mask, and the rest of that layer's art is
        // masked with the art below it. No layer leaves the layer tree.
        for (ids, mask, grouped) in [(vec![a, l3], top, None), (vec![l1, l2], b2, Some(vec![a, a2, b])), (vec![a, l2], b2, Some(vec![a, b]))] {
            let r = s.execute("transparency.makeOpacityMask", &json!({ "ids": ids })).unwrap();
            let id = NodeId(r["id"].as_u64().unwrap());
            assert_eq!(r["editing"], false, "{ids:?}");
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.layers.iter().map(|l| l.id.0).collect::<Vec<_>>(), layer_ids, "{ids:?}: every layer stays");
            assert!(d.node(NodeId(mask)).is_none(), "{ids:?}: the mask art left the layer tree");
            let n = d.node(id).unwrap();
            assert_eq!(n.extras().mask.as_ref().unwrap().art.id, NodeId(mask), "{ids:?}");
            match grouped {
                Some(g) => assert_eq!(n.children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), g, "{ids:?}"),
                None => assert_eq!(id, NodeId(a), "{ids:?}"),
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.layers, before, "{ids:?}: undo");
        }
        // A top layer without art gives no mask, and nothing changes.
        s.execute("layer.setProps", &json!({"id": l3, "visible": false})).unwrap();
        let hidden = s.doc().unwrap().doc.layers.clone();
        assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": [a, l3] })).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, hidden);
    }

    #[test]
    fn make_leaves_out_layer_art_that_cannot_be_edited() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = |s: &mut Session, x: u64, y: u64| {
            s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let a = rect(&mut s, 300, 10);
        // A visible sublayer of a hidden layer holds no art that can be edited.
        let l2 = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        let sub = s.execute("layer.newSublayer", &json!({"parent": l2})).unwrap()["id"].as_u64().unwrap();
        let inner = rect(&mut s, 300, 40);
        assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(inner)), Some(NodeId(sub)));
        s.execute("layer.setProps", &json!({"id": l2, "visible": false})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": [a, sub] })).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, before, "the hidden layer's art stays");
        // Art on a locked artboard acts as locked: the topmost object off it is the mask.
        let l3 = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
        let off = rect(&mut s, 300, 70);
        let on = rect(&mut s, 10, 10);
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let r = s.execute("transparency.makeOpacityMask", &json!({ "ids": [a, l3] })).unwrap();
        let d = &s.doc().unwrap().doc;
        let n = d.node(NodeId(r["id"].as_u64().unwrap())).unwrap();
        assert_eq!(n.id, NodeId(a));
        assert_eq!(n.extras().mask.as_ref().unwrap().art.id, NodeId(off));
        assert_eq!(d.parent_of(NodeId(on)), Some(NodeId(l3)), "the object on the locked artboard stays");
    }

    #[test]
    fn make_refuses_objects_given_by_ids_that_cannot_be_edited() {
        let (mut s, a, b) = session_with_two();
        let off = s.execute("shape.rectangle", &json!({"x": 300, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let inner = s.execute("shape.rectangle", &json!({"x": 300, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        select(&mut s, &[inner]);
        s.execute("object.lock", &json!({})).unwrap();
        select(&mut s, &[b]);
        s.execute("object.lock", &json!({})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        // A locked object is neither the mask, nor masked, nor given an empty mask, also when it is
        // named with the group that holds it.
        for ids in [vec![a, b], vec![b, off], vec![b], vec![a, g, inner]] {
            assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": ids })).is_err(), "{ids:?}");
            assert_eq!(s.doc().unwrap().doc.layers, before, "{ids:?}: nothing changes");
        }
        // Art on a locked artboard acts as locked.
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let before = s.doc().unwrap().doc.layers.clone();
        assert!(s.execute("transparency.makeOpacityMask", &json!({ "ids": [off, a] })).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, before, "the object on the locked artboard stays");
    }

    #[test]
    fn release_restores_mask_art_and_undo_restores_mask() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        s.execute("transparency.releaseOpacityMask", &json!({})).unwrap();
        let st = s.doc().unwrap();
        assert!(st.doc.node(NodeId(a)).unwrap().extras().mask.is_none());
        assert_eq!(st.selection.len(), 2);
        assert_eq!(st.doc.layers[0].children().unwrap().len(), 2);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.is_some());
    }

    #[test]
    fn flags_and_linking() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        s.execute("transparency.setOpacityMask", &json!({"invert": true, "clip": false})).unwrap();
        s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
        s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
        let info = s.execute("transparency.opacityMaskInfo", &json!({})).unwrap();
        assert_eq!(info[0]["invert"], true);
        assert_eq!(info[0]["clip"], false);
        assert_eq!(info[0]["disabled"], true);
        assert_eq!(info[0]["linked"], false);
        // Unlinked: moving the object leaves the mask art where it was.
        let before = s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().art.clone();
        s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
        let after = s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().art.clone();
        assert_eq!(before.geometric_bounds(), after.geometric_bounds());
        s.execute("transparency.linkOpacityMask", &json!({})).unwrap();
        s.execute("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
        let moved = s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().art.clone();
        assert!((moved.geometric_bounds().unwrap().x0 - after.geometric_bounds().unwrap().x0 - 30.0).abs() < 1e-9);
    }

    #[test]
    fn new_masks_clipping_toggle() {
        let (mut s, a, b) = session_with_two();
        assert_eq!(s.execute("transparency.toggleNewMasksClipping", &json!({})).unwrap()["value"], false);
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        assert!(!s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.as_ref().unwrap().clip);
        s.execute("transparency.toggleNewMasksInverted", &json!({})).unwrap();
        assert_eq!(s.new_mask_defaults(), (false, true));
    }

    #[test]
    fn masks_survive_native_round_trip() {
        let (mut s, a, b) = session_with_two();
        select(&mut s, &[a, b]);
        s.execute("transparency.makeOpacityMask", &json!({"invert": true})).unwrap();
        let d = s.doc().unwrap().doc.clone();
        let bytes = vectorcraft_format::save(&d, false);
        let back = vectorcraft_format::load(&bytes).unwrap();
        assert_eq!(back.node(NodeId(a)).unwrap().extras().mask, d.node(NodeId(a)).unwrap().extras().mask);
    }
}
