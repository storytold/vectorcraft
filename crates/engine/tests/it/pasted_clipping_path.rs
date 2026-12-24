//! Clipping path commands preserve ordinary pasted paths, evaluated regions, and mask roles through conversions.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::{EngineError, Session};

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap()
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap())
}

fn clipping(s: &Session, id: NodeId) -> bool {
    matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Path { clipping: true, .. })
}

/// A rectangle clipped by a smaller one, and the clipping path's id.
fn clip_group(s: &mut Session) -> NodeId {
    run(s, "file.new", json!({"width": 400, "height": 400}));
    let art = rect(s, 20.0, 20.0, 200.0, 200.0);
    let mask = rect(s, 60.0, 60.0, 100.0, 100.0);
    run(s, "select.set", json!({"ids": [art.0, mask.0]}));
    run(s, "object.clippingMask.make", json!({}));
    assert!(clipping(s, mask));
    mask
}

#[test]
fn make_clipping_mask_with_explicit_ids_skips_locked_guides() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let art = rect(&mut s, 20.0, 20.0, 200.0, 200.0);
    let mask = rect(&mut s, 60.0, 60.0, 100.0, 100.0);
    let guide = rect(&mut s, 40.0, 40.0, 150.0, 150.0);
    let other_guide = rect(&mut s, 30.0, 30.0, 160.0, 160.0);
    let given = json!({"ids": [guide.0, art.0, other_guide.0, mask.0]});
    run(&mut s, "select.set", json!({"ids": [guide.0, other_guide.0]}));
    run(&mut s, "view.guides.make", json!({}));

    run(&mut s, "view.guides.lock", json!({"locked": false}));
    run(&mut s, "select.set", json!({"ids": [art.0, mask.0]}));
    let st = s.doc().unwrap();
    let before = (st.selection.clone(), st.active_layer, st.selections, st.history.undo.len());
    let error = s.execute("object.clippingMask.make", &given).unwrap_err();
    assert!(error.to_string().contains("top object"), "{error}");

    run(&mut s, "view.guides.lock", json!({"locked": true}));
    for ids in [vec![], vec![guide.0, other_guide.0], vec![art.0, guide.0, other_guide.0]] {
        let error = s.execute("object.clippingMask.make", &json!({"ids": ids})).unwrap_err();
        assert!(matches!(error, EngineError::Disabled(_, ref why) if why == "select at least two objects"), "{error}");
    }
    let st = s.doc().unwrap();
    assert_eq!((st.selection.clone(), st.active_layer, st.selections, st.history.undo.len()), before);
    let group = NodeId(run(&mut s, "object.clippingMask.make", given)["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let children = d.node(group).unwrap().children().unwrap();
    assert_eq!(children.iter().map(|n| n.id).collect::<Vec<_>>(), [art, mask]);
    assert!(clipping(&s, mask));
    for id in [guide, other_guide] {
        assert!(matches!(d.node(id).unwrap().kind, NodeKind::Path { guide: true, .. }));
    }
}

#[test]
fn offset_path_offsets_a_pasted_copy_of_a_clipping_path() {
    let mut s = Session::new();
    let mask = clip_group(&mut s);
    run(&mut s, "select.set", json!({"ids": [mask.0]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "select.none", json!({}));
    let pasted = run(&mut s, "edit.pasteInPlace", json!({}));
    let copy = NodeId(pasted["ids"][0].as_u64().unwrap());
    assert!(!clipping(&s, copy), "the pasted copy clips nothing, so it is not a clipping path");
    assert!(clipping(&s, mask), "the original still clips its group");

    run(&mut s, "select.set", json!({"ids": [copy.0]}));
    let out = s.execute("object.path.offsetPath", &json!({"offset": 5}));
    assert!(out.is_ok(), "Offset Path refuses the pasted copy: {out:?}");
}

#[test]
fn release_makes_a_lone_clipping_path_an_ordinary_path() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let lone = rect(&mut s, 60.0, 60.0, 100.0, 100.0);
    // As a paste made one before #9227, in a document saved then: flagged, outside any clip group.
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    if let NodeKind::Path { clipping, .. } = &mut d.node_mut(lone).unwrap().kind {
        *clipping = true;
    }
    run(&mut s, "select.set", json!({"ids": [lone.0]}));
    assert!(s.execute("object.path.offsetPath", &json!({"offset": 5})).is_err(), "the flagged path is skipped");

    run(&mut s, "object.clippingMask.release", json!({}));
    assert!(!clipping(&s, lone));
    let out = s.execute("object.path.offsetPath", &json!({"offset": 5}));
    assert!(out.is_ok(), "Offset Path refuses the released path: {out:?}");
}

/// Cleanup preserves a rotated clipping region and still unwraps a redundant plain rectangle.
#[test]
fn review_cleanup_keeps_a_rotated_rectangle_mask() {
    use craft_geom::{Affine, Point, Shape};
    for rotated in [false, true] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        let at = if rotated { 36.0 } else { 45.0 };
        let art = rect(&mut s, at, at, 2.0, 2.0);
        run(&mut s, "paint.setStroke", json!({"ids": [art.0], "none": true}));
        let mask = rect(&mut s, 40.0, 40.0, 20.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [art.0, mask.0]}));
        let group = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
        if rotated {
            run(
                &mut s,
                "effect.apply",
                json!({"effect": "distort.transform", "params": {"rotate": 45, "reference": 4}, "ids": [mask.0], "item": null}),
            );
            let (bp, rule) = vectorcraft_render::effects::clip_outline(s.doc().unwrap().doc.node(mask).unwrap()).unwrap();
            let center = Point::new(at + 1.0, at + 1.0);
            assert!(bp.bounding_box().contains(center), "the evaluated box contains the artwork");
            assert!(!craft_geom::hit::fill_contains(&bp, rule, center), "the evaluated clipping region excludes it");
        }
        let alpha = |s: &Session| {
            vectorcraft_render::Renderer::new()
                .render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default())
                .pixel(at as u32 + 1, at as u32 + 1)[3]
        };
        let before = alpha(&s);
        assert_eq!(before > 0, !rotated, "the plain mask shows the artwork and the rotated mask hides it");
        run(&mut s, "addon.cleanup.fix", json!({"scope": "document", "kinds": ["needlessClipGroups"]}));
        assert_eq!(alpha(&s), before, "cleanup preserves what is visible");
        assert_eq!(s.doc().unwrap().doc.node(group).is_some(), rotated, "only the redundant plain rectangle unwraps");
        assert!(s.doc().unwrap().doc.node(art).is_some(), "the artwork survives");
    }
}

/// Repeated even-odd mask contours remain necessary geometry during duplicate cleanup.
#[test]
fn review_cleanup_preserves_compound_mask_contours() {
    use craft_geom::Affine;
    for scope in ["document", "selection"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        let art = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0);
        let b = rect(&mut s, 20.0, 20.0, 60.0, 60.0);
        run(&mut s, "select.set", json!({"ids": [a.0,b.0]}));
        run(&mut s, "object.compoundPath.make", json!({}));
        let compound = s.doc().unwrap().selection.objects[0];
        s.edit("even-odd mask", |d, _| {
            // Repeated contours in a saved mask can retain the same winding direction.
            let mut repeated = d.node(a).unwrap().clone();
            repeated.id = b;
            *d.node_mut(b).unwrap() = repeated;
            if let NodeKind::Compound { rule, .. } = &mut d.node_mut(compound).unwrap().kind {
                *rule = craft_geom::FillRule::EvenOdd;
            }
            Ok(())
        })
        .unwrap();
        let cover = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        run(&mut s, "select.set", json!({"ids": [compound.0,cover.0]}));
        run(&mut s, "object.group", json!({}));
        let mask = s.doc().unwrap().selection.objects[0];
        run(&mut s, "select.set", json!({"ids": [art.0,mask.0]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        let loose_a = rect(&mut s, 1.0, 1.0, 2.0, 2.0);
        let loose_b = rect(&mut s, 1.0, 1.0, 2.0, 2.0);
        let alpha = |s: &Session| {
            vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default()).pixel(50, 50)[3]
        };
        assert_eq!(alpha(&s), 0, "the repeated even-odd contours hide the artwork");
        run(&mut s, "select.set", json!({"ids": [a.0,b.0,loose_a.0,loose_b.0]}));
        run(&mut s, "addon.cleanup.fix", json!({"scope": scope,"kinds": ["duplicateObjects"]}));
        let d = &s.doc().unwrap().doc;
        assert!(d.node(a).is_some() && d.node(b).is_some(), "both mask contours survive in {scope}");
        assert!(d.node(loose_a).is_some() && d.node(loose_b).is_none(), "ordinary duplicate objects still clean up");
        assert_eq!(alpha(&s), 0, "cleanup preserves the hidden artwork");
        run(&mut s, "select.none", json!({}));
        s.edit("remove a necessary contour", |d, _| {
            d.remove(b)?;
            Ok(())
        })
        .unwrap();
        assert!(alpha(&s) > 0, "removing either contour would reveal the artwork");
    }
}

/// An open mask clips by its implicitly closed fill, including picks across the closing edge.
#[test]
fn theme_picker_keeps_art_across_an_open_masks_closing_edge() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 20, "height": 20}));
    let art = rect(&mut s, 2.0, 3.0, 2.0, 2.0);
    run(&mut s, "paint.setFill", json!({"ids": [art.0], "color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"ids": [art.0], "none": true}));
    let mask = NodeId(
        run(&mut s, "path.create", json!({"closed": false, "anchors": [{"x": 0, "y": 0}, {"x": 10, "y": 0}, {"x": 10, "y": 10}]}))["id"]
            .as_u64()
            .unwrap(),
    );
    run(&mut s, "select.set", json!({"ids": [art.0, mask.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    assert!(!s.doc().unwrap().doc.node(mask).unwrap().path_data().unwrap().subpaths[0].closed, "the closing edge is implicit");
    let pick = |s: &mut Session, rect: [f64; 4]| run(s, "recolor.pickTheme", json!({"picks": [{"rect": rect}]}))["colors"].clone();
    assert_eq!(
        pick(&mut s, [2.0, 3.0, 4.0, 5.0]),
        json!(["rgb 255 0 0"]),
        "the closing edge crosses visible art although the pick center is outside"
    );
    assert_eq!(pick(&mut s, [2.0, 4.0, 2.5, 4.5]), json!([]), "a pick wholly outside the filled triangle reads nothing");
    assert!(!s.doc().unwrap().doc.node(mask).unwrap().path_data().unwrap().subpaths[0].closed, "picking leaves the document path open");
    s.edit("stroke beside the closing edge", |d, _| {
        *d.node_mut(art).unwrap().path_data_mut().unwrap() =
            craft_geom::PathData::single(craft_geom::SubPath::polyline(&[craft_geom::Point::new(2.0, 2.1), craft_geom::Point::new(4.0, 4.1)], false));
        Ok(())
    })
    .unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [art.0], "none": true}));
    run(&mut s, "paint.setStroke", json!({"ids": [art.0], "color": "#ff0000", "width": 0.4}));
    assert_eq!(pick(&mut s, [1.0, 1.0, 5.0, 5.0]), json!(["rgb 255 0 0"]), "the stroke reaches the fill across the implicit closing edge");
    s.edit("empty mask", |d, _| {
        *d.node_mut(mask).unwrap().path_data_mut().unwrap() = craft_geom::PathData::default();
        Ok(())
    })
    .unwrap();
    assert_eq!(pick(&mut s, [1.0, 1.0, 5.0, 5.0]), json!([]), "an empty mask reads nothing");
}

fn replace_with_bitmap(s: &mut Session, source: NodeId) {
    // Synthetic source pixels, used as ordinary artwork or as a mask.
    let raster = vectorcraft_trace::Raster::from_fn(16, 16, |x, y| {
        let (dx, dy) = (x as f64 + 0.5 - 8.0, y as f64 + 0.5 - 8.0);
        if dx * dx + dy * dy <= 36.0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }
    });
    s.edit("Bitmap clipping fixture", |d, _| {
        d.images.insert("clip-trace".into(), vectorcraft_doc::ImageBlob::new("image/png", raster.encode_png()));
        d.node_mut(source).unwrap().kind = NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "clip-trace".into(),
            width: 16,
            height: 16,
            xf: craft_geom::Affine::translate((60.0, 60.0)) * craft_geom::Affine::scale(100.0 / 16.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        }));
        Ok(())
    })
    .unwrap();
}

#[test]
fn tracing_a_bitmap_keeps_its_clipping_role() {
    for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        for convert_mask in [false, true] {
            let mut s = Session::new();
            let mask = clip_group(&mut s);
            let group = s.doc().unwrap().doc.parent_of(mask).unwrap();
            let art = s.doc().unwrap().doc.node(group).unwrap().children().unwrap().iter().find(|n| n.id != mask).unwrap().id;
            let source = if convert_mask { mask } else { art };
            replace_with_bitmap(&mut s, source);
            let reply = run(&mut s, command, json!({"id":source.0,"params":{"ignoreWhite":true}}));
            assert!(reply["paths"].as_u64().unwrap() > 0, "the fixture must produce vector art");
            let replacement = NodeId(reply["id"].as_u64().unwrap());
            let expected = if convert_mask { replacement } else { mask };
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.node(group).unwrap().clipping_path().map(|n| n.id), Some(expected), "{command}");
            assert_eq!(d.node(replacement).unwrap().is_clipping_path(), convert_mask);
            if command == "imageTrace.make" {
                let retained = d.node(source).unwrap();
                assert!(!retained.visible && !retained.is_clipping_path(), "hidden source art has no mask role");
                assert!(d.node(replacement).unwrap().extras().trace.is_some(), "the result remains an actual tracing");
            } else {
                assert!(d.node(source).is_none(), "expansion removes the source image");
            }
            if convert_mask {
                let image = vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
                assert_eq!(image.pixel(30, 30)[3], 0, "tracing must not expose exterior art");
                assert!(image.pixel(110, 110)[3] > 0, "the traced mask keeps visible interior art");
            }
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(mask));
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(expected));
        }
    }
}

#[test]
fn tracing_release_and_expand_keep_the_mask_role() {
    for command in ["imageTrace.release", "imageTrace.expand"] {
        for release_mask in [false, true] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width":400,"height":400}));
            let source = rect(&mut s, 60.0, 60.0, 100.0, 100.0);
            replace_with_bitmap(&mut s, source);
            let tracing = NodeId(run(&mut s, "imageTrace.make", json!({"id":source.0,"params":{"ignoreWhite":true}}))["id"].as_u64().unwrap());
            let art = rect(&mut s, 20.0, 20.0, 200.0, 200.0);
            let mask = if release_mask { tracing } else { rect(&mut s, 60.0, 60.0, 100.0, 100.0) };
            let members = if release_mask { vec![art, tracing] } else { vec![art, tracing, mask] };
            let group = s
                .edit("Tracing mask fixture", |d, _| {
                    d.node_mut(mask).unwrap().set_clipping_path(true);
                    let id = d.alloc_id();
                    d.wrap(&members, |children| vectorcraft_doc::Node::new(id, NodeKind::Group { children, clip: true }))?;
                    Ok(id)
                })
                .unwrap();
            let expected = if release_mask && command == "imageTrace.release" { source } else { mask };
            run(&mut s, command, json!({"id":tracing.0}));
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.node(group).unwrap().clipping_path().map(|n| n.id), Some(expected), "{command}");
            if command == "imageTrace.release" {
                assert!(d.node(tracing).is_none());
                assert!(d.node(source).unwrap().visible);
                assert_eq!(d.node(source).unwrap().is_clipping_path(), release_mask);
            } else {
                assert!(d.node(source).is_none());
                assert!(d.node(tracing).unwrap().extras().trace.is_none());
            }
            let image = vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
            assert_eq!(image.pixel(30, 30)[3], 0, "the parent must keep clipping after conversion");
            assert!(image.pixel(110, 110)[3] > 0);
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(mask));
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(expected));
        }
    }
}
