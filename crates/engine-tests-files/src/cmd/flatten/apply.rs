use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::{NodeId, NodeKind};

mod tests {
    use super::*;
    use crate::Session;
    use serde_json::json;

    /// The repeated text that Flatten Transparency must outline without changing the placement
    /// of any already visible copy.
    fn repeated_text_session(kind: &str, scaled: bool) -> (Session, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 340, "height": 290})).unwrap();
        let x = if kind == "object.repeat.radial" { 160.0 } else { 25.0 };
        s.execute("text.create", &json!({"x": x, "y": 65, "text": "Hi", "size": 38})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#d03020"})).unwrap();
        if scaled {
            s.execute("object.scale", &json!({"sx": 150, "sy": 80})).unwrap();
        }
        let params = match kind {
            "object.repeat.radial" => json!({"instances": 4, "radius": 45}),
            "object.repeat.mirror" => json!({"angle": 90}),
            _ => json!({"rows": 3, "cols": 3, "hSpacing": 16, "vSpacing": 12}),
        };
        let id = NodeId(s.execute(kind, &params).unwrap()["id"].as_u64().unwrap());
        if scaled && kind == "object.repeat.grid" {
            s.execute("object.repeat.options", &json!({"flipCols": true, "flipRows": true, "gridType": "brickByRow"})).unwrap();
        }
        (s, id)
    }

    fn repeat_source_selection(nested: bool, mirror: bool) -> (Session, NodeId, Vec<NodeId>) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 700, "height": 700})).unwrap();
        let mut selected = vec![];
        for (x, text) in [(25, "Hi"), (70, "Wo")] {
            let id = s.execute("text.create", &json!({"x": x, "y": 65, "text": text, "size": 38})).unwrap();
            selected.push(NodeId(id["id"].as_u64().unwrap()));
            s.execute("paint.setStroke", &json!({"color": "#d03020"})).unwrap();
        }
        let sibling = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 8, "height": 8})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#00bd40"})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let mut sources: Vec<_> = selected.iter().map(|id| id.0).collect();
        sources.push(sibling["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": sources})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let params = if mirror { json!({"angle": 90}) } else { json!({"rows": 2, "cols": 2, "hSpacing": 16, "vSpacing": 12}) };
        let kind = if mirror { "object.repeat.mirror" } else { "object.repeat.grid" };
        let result = s.execute(kind, &params).unwrap();
        let mut repeat = NodeId(result["id"].as_u64().unwrap());
        if nested {
            s.execute("object.group", &json!({})).unwrap();
            let result = s.execute("object.repeat.radial", &json!({"instances": 3, "radius": 180})).unwrap();
            repeat = NodeId(result["id"].as_u64().unwrap());
        }
        (s, repeat, selected)
    }

    fn check_repeat_source_selection(nested: bool, both: bool) {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let (mut actual, repeat, selected) = repeat_source_selection(nested, false);
        let (mut expected, expected_repeat, _) = repeat_source_selection(nested, false);
        expected.execute("object.repeat.expand", &json!({"ids": [expected_repeat.0]})).unwrap();
        if nested {
            let mut inner = vec![];
            expected.doc().unwrap().doc.node(expected_repeat).unwrap().walk(&mut |n| {
                if matches!(n.kind, NodeKind::Repeat(_)) {
                    inner.push(n.id.0);
                }
            });
            assert_eq!(inner.len(), 3, "the outer radial copy holds three independent grids");
            expected.execute("object.repeat.expand", &json!({"ids": inner})).unwrap();
        }
        let mut expected_ids = vec![];
        let mut before_siblings = vec![];
        let root = expected.doc().unwrap().doc.node(expected_repeat).unwrap();
        root.walk(&mut |node| {
            if let NodeKind::Text(t) = &node.kind {
                if both || t.plain_text() == "Hi" {
                    expected_ids.push(node.id.0);
                }
            } else if node.path_data().is_some() {
                before_siblings.push((node.path_data().cloned(), node.appearance.clone()));
            }
        });
        let selected = if both { &selected[..] } else { &selected[..1] };
        let picked: Vec<_> = selected.iter().map(|id| id.0).collect();
        expected.execute("object.flattenTransparency", &json!({"ids": expected_ids, "textToOutlines": true})).unwrap();
        let output = actual.execute("object.flattenTransparency", &json!({"ids": picked, "textToOutlines": true})).unwrap();
        let doc = &actual.doc().unwrap().doc;
        let count = if nested { 12 } else { 4 };
        assert_eq!(output["ids"].as_array().unwrap().len(), count * selected.len());
        let mut remaining_type = 0;
        let mut unchanged_siblings = 0;
        doc.node(repeat).unwrap().walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::Repeat(_)), "placement must be fixed");
            if matches!(n.kind, NodeKind::Text(_)) {
                remaining_type += 1;
            }
            if n.path_data().is_some()
                && before_siblings.iter().any(|(path, appearance)| &n.path_data().cloned() == path && &n.appearance == appearance)
            {
                unchanged_siblings += 1;
            }
        });
        assert_eq!(remaining_type, if both { 0 } else { count });
        assert_eq!(unchanged_siblings, count);
        let mut renderer = vectorcraft_render::Renderer::new();
        let region = Rect::new(0., 0., 700., 700.);
        let want = renderer.render_region(&expected.doc().unwrap().doc, region, 1.0, false);
        let got = renderer.render_region(doc, region, 1.0, false);
        let diff = want.pixels.as_chunks::<4>().0.iter().zip(got.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 0, "only selected repeated type should be outlined in place");
    }

    #[test]
    fn flatten_direct_repeat_source_type_preserves_unselected_siblings() {
        check_repeat_source_selection(false, false);
    }

    #[test]
    fn flatten_nested_repeat_source_type_places_all_affected_levels() {
        check_repeat_source_selection(true, false);
    }

    #[test]
    fn flatten_several_repeat_source_roots_places_their_common_repeat_once() {
        check_repeat_source_selection(false, true);
    }

    #[test]
    fn flatten_selected_repeat_type_and_translucent_sibling_keeps_both_selections() {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = |opacity| {
            let (mut s, repeat, selected) = repeat_source_selection(false, false);
            let mut sibling = None;
            s.doc().unwrap().doc.node(repeat).unwrap().walk(&mut |node| {
                if node.path_data().is_some() {
                    sibling = Some(node.id);
                }
            });
            let sibling = sibling.unwrap();
            s.edit("Translucent source", |d, _| {
                d.node_mut(sibling).unwrap().opacity = opacity;
                Ok(())
            })
            .unwrap();
            (s, repeat, selected[0], sibling)
        };
        for opacity in [0.5, 0.] {
            let (mut actual, repeat, text, sibling) = fixture(opacity);
            let (mut expected, expected_repeat, _, _) = fixture(opacity);
            expected.execute("object.repeat.expand", &json!({"ids": [expected_repeat.0]})).unwrap();
            let mut ids = vec![];
            expected.doc().unwrap().doc.node(expected_repeat).unwrap().walk(&mut |node| {
                if matches!(&node.kind, NodeKind::Text(t) if t.plain_text() == "Hi") || node.path_data().is_some() {
                    ids.push(node.id.0);
                }
            });
            let expected_result = expected.execute("object.flattenTransparency", &json!({"ids": ids, "textToOutlines": true})).unwrap();
            let result = actual.execute("object.flattenTransparency", &json!({"ids": [text.0, sibling.0], "textToOutlines": true})).unwrap();
            let doc = &actual.doc().unwrap().doc;
            assert!(!matches!(doc.node(repeat).unwrap().kind, NodeKind::Repeat(_)));
            let selected = result["ids"].as_array().unwrap();
            assert_eq!(selected.len(), expected_result["ids"].as_array().unwrap().len());
            assert!(selected.iter().all(|id| doc.node(NodeId(id.as_u64().unwrap())).is_some()));
            let region = Rect::new(0., 0., 700., 700.);
            let mut renderer = vectorcraft_render::Renderer::new();
            let want = renderer.render_region(&expected.doc().unwrap().doc, region, 1.0, false);
            let got = renderer.render_region(doc, region, 1.0, false);
            let diff = want.pixels.as_chunks::<4>().0.iter().zip(got.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
            assert_eq!(diff, 0, "sibling opacity {opacity}");
        }
    }

    #[test]
    fn flatten_overlapping_repeat_sources_keeps_unselected_paint_order() {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = || {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
            let text = NodeId(s.execute("text.create", &json!({"x": 40, "y": 90, "text": "Hi", "size": 48})).unwrap()["id"].as_u64().unwrap());
            s.edit("Translucent type", |d, _| {
                d.node_mut(text).unwrap().opacity = 0.5;
                Ok(())
            })
            .unwrap();
            let sibling = s.execute("shape.rectangle", &json!({"x": 45, "y": 56, "width": 18, "height": 40})).unwrap();
            s.execute("paint.setFill", &json!({"color": "#00bd40"})).unwrap();
            s.execute("paint.setStroke", &json!({"none": true})).unwrap();
            s.execute("select.set", &json!({"ids": [text.0, sibling["id"]]})).unwrap();
            s.execute("object.group", &json!({})).unwrap();
            let repeat = s.execute("object.repeat.grid", &json!({"rows": 1, "cols": 2, "hSpacing": -24})).unwrap();
            (s, NodeId(repeat["id"].as_u64().unwrap()), text)
        };
        let (mut reference, repeat, _) = fixture();
        reference.execute("object.repeat.expand", &json!({"ids": [repeat.0]})).unwrap();
        let mut copies = vec![];
        reference.doc().unwrap().doc.node(repeat).unwrap().walk(&mut |node| {
            if matches!(node.kind, NodeKind::Text(_)) {
                copies.push(node.id.0);
            }
        });
        assert_eq!(copies.len(), 2);
        for id in copies {
            reference.execute("object.flattenTransparency", &json!({"ids": [id], "textToOutlines": true})).unwrap();
        }
        let (mut actual, _, selected) = fixture();
        actual.execute("object.flattenTransparency", &json!({"ids": [selected.0], "textToOutlines": true})).unwrap();
        let region = Rect::new(0., 0., 300., 200.);
        let mut renderer = vectorcraft_render::Renderer::new();
        let expected = renderer.render_region(&reference.doc().unwrap().doc, region, 1., false);
        let got = renderer.render_region(&actual.doc().unwrap().doc, region, 1., false);
        assert_eq!(got.pixels, expected.pixels, "each selected copy remains below its unselected sibling");
    }

    #[test]
    fn flatten_repeat_source_does_not_detach_an_unselected_thread() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
        let story = "The quick brown fox jumps over the lazy dog. ".repeat(8);
        let first =
            s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 50, "height": 35}})).unwrap()["id"]
                .as_u64()
                .unwrap();
        let second = s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 50, "height": 35})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        let text = s.execute("text.create", &json!({"x": 160, "y": 50, "text": "Selected", "size": 24})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [second, text]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        s.execute("object.repeat.grid", &json!({"rows": 2, "cols": 2})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        assert!(before.text_threads.iter().flatten().any(|id| id.0 == second));
        let error = s.execute("object.flattenTransparency", &json!({"ids": [text], "textToOutlines": true})).unwrap_err();
        assert!(error.to_string().contains("unthread the text"));
        assert_eq!(s.doc().unwrap().doc, before, "the unrelated thread and its overset text stay intact");
    }

    #[test]
    fn flatten_direct_mirror_source_type_keeps_the_live_mirror() {
        let (mut s, repeat, selected) = repeat_source_selection(false, true);
        s.execute("object.flattenTransparency", &json!({"ids": [selected[0].0], "textToOutlines": true})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(matches!(doc.node(repeat).unwrap().kind, NodeKind::Repeat(_)));
        assert!(matches!(doc.node(selected[1]).unwrap().kind, NodeKind::Text(_)));
    }

    #[test]
    fn flatten_direct_repeat_source_rejects_hidden_or_locked_type() {
        for command in ["object.hide", "object.lock"] {
            let (mut s, repeat, selected) = repeat_source_selection(false, false);
            s.execute(command, &json!({"ids": [selected[0].0]})).unwrap();
            assert!(s.execute("object.flattenTransparency", &json!({"ids": [selected[0].0], "textToOutlines": true})).is_err());
            assert!(matches!(s.doc().unwrap().doc.node(repeat).unwrap().kind, NodeKind::Repeat(_)));
        }
    }

    #[test]
    fn flatten_repeat_text_outlines_keep_the_original_copy_placements() {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let region = Rect::new(0.0, 0.0, 340.0, 290.0);
        for (kind, scaled) in [("object.repeat.grid", false), ("object.repeat.grid", true), ("object.repeat.radial", false)] {
            let (mut actual, id) = repeated_text_session(kind, scaled);
            let (mut expected, expected_id) = repeated_text_session(kind, scaled);
            expected.execute("select.set", &json!({"ids": [expected_id.0]})).unwrap();
            expected.execute("object.repeat.expand", &json!({})).unwrap();
            expected.execute("object.flattenTransparency", &json!({"ids": [expected_id.0], "textToOutlines": true})).unwrap();
            let output = actual.execute("object.flattenTransparency", &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
            let id = NodeId(output["ids"][0].as_u64().unwrap());
            let doc = &actual.doc().unwrap().doc;
            doc.node(id).unwrap().walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_)), "text must be outlined"));
            let mut renderer = vectorcraft_render::Renderer::new();
            let want = renderer.render_region(&expected.doc().unwrap().doc, region, 1.0, false);
            let got = renderer.render_region(doc, region, 1.0, false);
            let diff = want.pixels.as_chunks::<4>().0.iter().zip(got.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
            assert_eq!(diff, 0, "{kind}, scaled {scaled}: copy placement changed");
        }
    }

    /// An ordinary repeated type and a repeat that serves as a clipping path flatten together:
    /// the former keeps its placed copies, and the latter becomes the single region that clips.
    #[test]
    fn flatten_repeat_text_preserves_placement_and_the_live_clipping_region() {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let mixed = || {
            let (mut s, ordinary) = repeated_text_session("object.repeat.grid", false);
            let id = |value: serde_json::Value| NodeId(value["id"].as_u64().unwrap());
            let art = id(s.execute("shape.rectangle", &json!({"x": 220, "y": 200, "width": 110, "height": 80})).unwrap());
            s.execute("paint.setFill", &json!({"ids": [art.0], "color": "#0000ff"})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [art.0], "none": true})).unwrap();
            s.execute("text.create", &json!({"x": 230, "y": 230, "text": "Hi", "size": 20})).unwrap();
            let repeat = id(s.execute("object.repeat.grid", &json!({"rows": 2, "cols": 2, "hSpacing": 8, "vSpacing": 8})).unwrap());
            // The clipping command creates a path for live objects. Install the live repeat as
            // a clipping path, as it can occur in an imported document.
            let stub = id(s.execute("shape.rectangle", &json!({"x": 220, "y": 200, "width": 10, "height": 10})).unwrap());
            let mask = id(s.execute("object.clippingMask.make", &json!({"ids": [art.0, stub.0]})).unwrap());
            s.edit("Live clipping repeat", |d, _| {
                let mut node = d.remove(repeat)?;
                Arc::make_mut(&mut node).set_clipping_path(true);
                let at = d.node(mask).unwrap().clipping_path_index().unwrap();
                d.node_mut(mask).unwrap().children_mut().unwrap()[at] = node;
                d.clipping_replacements.push((stub, repeat));
                Ok(())
            })
            .unwrap();
            (s, ordinary, mask)
        };
        let (mut actual, ordinary, mask) = mixed();
        let (mut expected, expected_ordinary, expected_mask) = mixed();
        expected.execute("select.set", &json!({"ids": [expected_ordinary.0]})).unwrap();
        expected.execute("object.repeat.expand", &json!({})).unwrap();
        expected.execute("object.flattenTransparency", &json!({"ids": [expected_ordinary.0, expected_mask.0], "textToOutlines": true})).unwrap();
        let result = actual.execute("object.flattenTransparency", &json!({"ids": [ordinary.0, mask.0], "textToOutlines": true})).unwrap();
        let doc = &actual.doc().unwrap().doc;
        assert_eq!(result["ids"], json!([ordinary.0, mask.0]));
        let ordinary = doc.node(ordinary).unwrap();
        ordinary.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Text(_)), "copies and type are expanded"));
        let clip = doc.node(mask).unwrap().clipping_path().unwrap();
        assert!(clip.is_clipping_path() && clip.path_data().is_some(), "the live clipping repeat becomes one marked path");
        let region = Rect::new(0.0, 0.0, 340.0, 290.0);
        let mut renderer = vectorcraft_render::Renderer::new();
        let want = renderer.render_region(&expected.doc().unwrap().doc, region, 1.0, false);
        let got = renderer.render_region(doc, region, 1.0, false);
        let diff = want.pixels.as_chunks::<4>().0.iter().zip(got.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 0, "ordinary copy placement and the clipping region both match the explicit placement");
    }

    #[test]
    fn flatten_repeat_without_outline_option_stays_live() {
        let (mut s, id) = repeated_text_session("object.repeat.grid", false);
        s.execute("object.flattenTransparency", &json!({"ids": [id.0], "textToOutlines": false})).unwrap();
        let n = s.doc().unwrap().doc.node(id).unwrap();
        assert!(matches!(n.kind, NodeKind::Repeat(_)));
        assert!(matches!(n.children().unwrap()[0].kind, NodeKind::Text(_)));
    }

    #[test]
    fn flatten_mirror_outlines_source_without_expanding() {
        let (mut s, id) = repeated_text_session("object.repeat.mirror", false);
        s.execute("object.flattenTransparency", &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
        let n = s.doc().unwrap().doc.node(id).unwrap();
        assert!(matches!(n.kind, NodeKind::Repeat(_)));
        n.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_)), "text must be outlined"));
    }

    #[test]
    fn flatten_nested_repeat_places_both_levels_before_outlining() {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let nested = || {
            let (mut s, _) = repeated_text_session("object.repeat.grid", false);
            s.execute("object.group", &json!({})).unwrap();
            let id = NodeId(s.execute("object.repeat.radial", &json!({"instances": 3, "radius": 35})).unwrap()["id"].as_u64().unwrap());
            (s, id)
        };
        let (mut actual, id) = nested();
        let (mut expected, expected_id) = nested();
        expected.execute("object.repeat.expand", &json!({"ids": [expected_id.0]})).unwrap();
        let mut inner = vec![];
        expected.doc().unwrap().doc.node(expected_id).unwrap().walk(&mut |n| {
            if matches!(n.kind, NodeKind::Repeat(_)) {
                inner.push(n.id.0);
            }
        });
        assert_eq!(inner.len(), 3);
        expected.execute("object.repeat.expand", &json!({"ids": inner})).unwrap();
        expected.execute("object.flattenTransparency", &json!({"ids": [expected_id.0], "textToOutlines": true})).unwrap();
        actual.execute("object.flattenTransparency", &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
        let doc = &actual.doc().unwrap().doc;
        doc.node(id).unwrap().walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Text(_))));
        let region = Rect::new(0.0, 0.0, 340.0, 290.0);
        let mut renderer = vectorcraft_render::Renderer::new();
        let want = renderer.render_region(&expected.doc().unwrap().doc, region, 1.0, false);
        let got = renderer.render_region(doc, region, 1.0, false);
        let diff = want.pixels.as_chunks::<4>().0.iter().zip(got.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 0, "nested Repeat copy placement changed");
    }

    #[test]
    fn flatten_repeat_text_keeps_object_effects() {
        let _lock = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let (mut actual, id) = repeated_text_session("object.repeat.grid", false);
        let (mut expected, expected_id) = repeated_text_session("object.repeat.grid", false);
        expected.execute("object.repeat.expand", &json!({"ids": [expected_id.0]})).unwrap();
        for (session, id) in [(&mut actual, id), (&mut expected, expected_id)] {
            session
                .execute("effect.apply", &json!({"ids":[id.0], "item": null, "effect":"distort.transform", "params":{"moveH":40,"moveV":25}}))
                .unwrap();
            session.execute("object.flattenTransparency", &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
        }
        let doc = &actual.doc().unwrap().doc;
        let root = doc.node(id).unwrap();
        assert_eq!(root.appearance.effects.len(), 1);
        assert_eq!(root.appearance.effects[0].id, "distort.transform");
        let region = Rect::new(0.0, 0.0, 340.0, 290.0);
        let mut renderer = vectorcraft_render::Renderer::new();
        let want = renderer.render_region(&expected.doc().unwrap().doc, region, 1.0, false);
        let got = renderer.render_region(doc, region, 1.0, false);
        let diff = want.pixels.as_chunks::<4>().0.iter().zip(got.pixels.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 0, "repeat object effect changed");
    }
}
