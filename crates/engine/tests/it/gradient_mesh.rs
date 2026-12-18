use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

#[test]
fn free_distort_transforms_a_global_edit_peers_independent_grid() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x| {
        let result = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
        NodeId(result["id"].as_u64().unwrap())
    };
    let (model, peer) = (rect(0), rect(200));
    s.execute("select.set", &json!({"ids": [model.0]})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": model.0, "x": 50, "y": 50})).unwrap();

    let grid = |s: &Session| {
        let NodeKind::Mesh(mesh) = &s.doc().unwrap().doc.node(peer).unwrap().kind else { panic!("expected a mesh") };
        mesh.clone()
    };
    let mut expected = grid(&s);
    s.execute("object.distort", &json!({"from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [140, 100], [40, 100]]})).unwrap();
    expected.transform(craft_geom::Affine::new([1.0, 0.0, 0.4, 1.0, 0.0, 0.0]));
    let actual = grid(&s);
    assert_eq!(actual.points.len(), expected.points.len());
    for (p, q) in actual.points.iter().zip(expected.points) {
        assert!(p.p.distance(q.p) < 1e-6, "{p:?} differs from {q:?}");
        assert!(p.handles.iter().zip(q.handles).all(|(h, k)| (*h - k).hypot() < 1e-6));
        assert_eq!((p.paint(), p.opacity), (q.paint(), q.opacity));
    }
}

#[test]
fn free_distort_transforms_a_global_edit_peers_own_expanded_pieces() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut rect = |x| {
        let result = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
        NodeId(result["id"].as_u64().unwrap())
    };
    let (model, peer) = (rect(0), rect(200));
    s.execute("paint.setFill", &json!({"ids": [peer.0], "color": "#1122ff"})).unwrap();
    s.execute("select.set", &json!({"ids": [model.0]})).unwrap();
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.mesh.addLine", &json!({"id": model.0, "x": 50, "y": 50})).unwrap();
    s.execute("object.mesh.expand", &json!({})).unwrap();

    let mut expected = s.doc().unwrap().doc.node(peer).unwrap().clone();
    let model_pieces = s.doc().unwrap().doc.node(model).unwrap().children().unwrap().len();
    assert_ne!(expected.children().unwrap().len(), model_pieces);
    expected.transform(craft_geom::Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]), false);
    s.execute("object.distort", &json!({"from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [150, 100], [50, 100]]})).unwrap();
    let actual = s.doc().unwrap().doc.node(peer).unwrap();
    let got = actual.geometric_bounds().unwrap();
    let want = expected.geometric_bounds().unwrap();
    assert!((got.size().to_vec2() - want.size().to_vec2()).hypot() < 1e-6, "{got:?} differs from {want:?}");
    assert!(got.origin().distance(want.origin()) < 1e-6);
    let (children, expected) = (actual.children().unwrap(), expected.children().unwrap());
    assert_eq!(children.len(), expected.len());
    for (actual, expected) in children.iter().zip(expected) {
        assert_eq!((actual.id, &actual.appearance), (expected.id, &expected.appearance));
    }

    let before = actual.clone();
    let piece = s.doc().unwrap().doc.node(model).unwrap().children().unwrap()[0].id;
    s.execute("select.set", &json!({"ids": [piece.0]})).unwrap();
    s.execute("object.distort", &json!({"ids": [piece.0], "from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [150, 100], [50, 100]]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(peer).unwrap(), &before);
}

#[test]
fn affine_free_distort_warps_a_mesh_groups_rounded_paths() {
    for expanded in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let [(model, mesh, rounded), (_, peer_mesh, peer_rounded)] = [0, 200].map(|x| {
            let first = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
            let second = s.execute("shape.rectangle", &json!({"x": x, "y": 120, "width": 80, "height": 40, "radius": 10})).unwrap();
            let (mesh, rounded) = (first["id"].as_u64().unwrap(), second["id"].as_u64().unwrap());
            if x != 0 {
                s.execute("paint.setFill", &json!({"ids": [rounded], "color": "#1122ff"})).unwrap();
            }
            s.execute("select.set", &json!({"ids": [mesh, rounded]})).unwrap();
            let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            (group, mesh, rounded)
        });
        s.execute("select.set", &json!({"ids": [model]})).unwrap();
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        s.execute("select.set", &json!({"ids": [mesh]})).unwrap();
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
        s.execute("object.mesh.addLine", &json!({"id": mesh, "x": 50, "y": 50})).unwrap();
        if expanded {
            s.execute("object.mesh.expand", &json!({})).unwrap();
        }
        let paint = s.doc().unwrap().doc.node(NodeId(peer_rounded)).unwrap().appearance.clone();
        let bounds = |s: &Session| s.doc().unwrap().doc.node(NodeId(peer_mesh)).unwrap().geometric_bounds().unwrap();
        let before = bounds(&s);
        s.execute("select.set", &json!({"ids": [model]})).unwrap();
        s.execute("object.distort", &json!({"from": [0, 0, 100, 160], "corners": [[0, 0], [200, 0], [200, 160], [0, 160]]})).unwrap();

        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.node(NodeId(peer_rounded)).unwrap().appearance, paint);
        let path = |id| {
            let NodeKind::Path { path, live: None, .. } = &doc.node(NodeId(id)).unwrap().kind else { panic!("expected a warped path") };
            &path.subpaths[0].anchors
        };
        let (model, peer) = (path(rounded), path(peer_rounded));
        assert_eq!(model.len(), peer.len());
        let offset = craft_geom::Vec2::new(200.0, 0.0);
        for (a, b) in model.iter().zip(peer) {
            for (source, target) in [(a.p, b.p), (a.h_in, b.h_in), (a.h_out, b.h_out)] {
                assert!((source + offset).distance(target) < 1e-6);
            }
        }
        assert!((bounds(&s).width() - 2.0 * before.width()).abs() < 1e-6);
    }
}

#[test]
fn affine_free_distort_refuses_to_collapse_a_peer_image() {
    for (grouped, mask_on_mesh, locked, mask_link) in [
        (true, false, false, None),
        (true, false, true, None),
        (true, false, false, Some(true)),
        (true, false, false, Some(false)),
        (true, true, false, Some(true)),
        (true, true, false, Some(false)),
        (false, true, false, Some(true)),
        (false, true, false, Some(false)),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let [(model, mesh), (peer, peer_mesh)] = [0, 200].map(|x| {
            let mesh = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            if !grouped {
                return (NodeId(mesh), mesh);
            }
            let path = s.execute("shape.rectangle", &json!({"x": x, "y": 120, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [mesh, path]})).unwrap();
            let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            (NodeId(group), mesh)
        });
        s.execute("select.set", &json!({"ids": [model.0]})).unwrap();
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        s.execute("select.set", &json!({"ids": [mesh]})).unwrap();
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
        let mask_owner = if mask_on_mesh { NodeId(peer_mesh) } else { peer };

        let image = s
            .edit("Insert a peer-only image", |d, sel| {
                sel.set([]);
                let id = d.alloc_id();
                let image = vectorcraft_doc::ImageObject {
                    key: "peer-image".into(),
                    width: 20,
                    height: 20,
                    xf: craft_geom::Affine::translate((210.0, 180.0)),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                let mut image = vectorcraft_doc::Node::new(id, NodeKind::Image(Box::new(image)));
                image.locked = locked;
                let owner = d.node_mut(mask_owner).unwrap();
                if let Some(linked) = mask_link {
                    let mut mask = vectorcraft_doc::OpacityMask::new(image, false);
                    mask.linked = linked;
                    owner.extras_mut().mask = Some(Box::new(mask));
                } else {
                    owner.children_mut().unwrap().push(std::sync::Arc::new(image));
                }
                Ok(id)
            })
            .unwrap();
        s.execute("select.set", &json!({"ids": [model.0]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let undo_count = s.doc().unwrap().history.undo.len();
        let global_edit = s.doc().unwrap().global_edit.clone();
        let result = s.execute("object.distort", &json!({"from": [0, 0, 100, 160], "corners": [[0, 0], [100, 0], [100, 0], [0, 0]]}));
        let st = s.doc().unwrap();
        let image_corners = |doc: &vectorcraft_doc::Document| {
            let image = if mask_link.is_some() {
                doc.node(mask_owner).unwrap().extras().mask.as_ref().unwrap().art.as_ref()
            } else {
                doc.node(image).unwrap()
            };
            image.image_corners().unwrap()
        };
        assert_eq!(image_corners(&st.doc), image_corners(&before));
        if locked || mask_link == Some(false) {
            result.unwrap();
            assert_ne!(st.doc.node(peer), before.node(peer));
        } else {
            let error = result.expect_err("collapsing an editable peer image must fail").to_string();
            assert!(error.contains(&format!("image {}", image.0)), "{error}");
            assert_eq!(st.doc, before);
            assert_eq!(st.selection.objects, [model]);
            assert_eq!(st.history.undo.len(), undo_count);
            // The rollback runs the usual history support check. A local image child or a
            // mask on an ordinary group makes that peer ineligible when the check runs.
            let x = if mask_on_mesh {
                assert_eq!(st.global_edit, global_edit);
                0
            } else {
                assert!(global_edit.is_some());
                assert!(st.global_edit.is_none());
                s.execute("select.set", &json!({"ids": [peer.0]})).unwrap();
                200
            };

            s.execute("object.distort", &json!({"from": [x, 0, x + 100, 160], "corners": [[x, 0], [x + 100, 0], [x + 100, 80], [x, 80]]})).unwrap();
            assert_ne!(image_corners(&s.doc().unwrap().doc), image_corners(&before));
        }
    }
}
