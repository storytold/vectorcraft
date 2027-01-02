use std::{collections::HashSet, sync::Arc};

use craft_geom::{Point, Rect};
use serde_json::json;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, pattern::RepeatSpec, swatches::walk_with_masks};
use vectorcraft_engine::Session;

mod expansion_tests {
    use super::*;
    use craft_geom::{Affine, PathData, SubPath, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::node::OpacityMask;
    use vectorcraft_doc::{Appearance, Symbol};

    include!("../../../engine/src/tests/support/cmd/patterncmds/expansion_tests.rs");

    /// The sampled copies of a repeat in a clipping path add nothing to the region, so they stay
    /// linked and the region stays the same.
    #[test]
    fn sampled_copies_in_a_clipping_path_stay_linked() {
        use craft_geom::Shape;

        for command in ["object.repeat.expand", "object.expand"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let (holder, id) = s
                .edit("Add clipping repeat", |doc, sel| {
                    let sampled = sampled_instance(doc);
                    let path = |doc: &mut Document, x| {
                        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default())
                    };
                    // The instance's art reaches farther from the mirror axis than the path does.
                    let source = vec![Arc::new(path(doc, 40.0)), Arc::new(sampled)];
                    let id = doc.alloc_id();
                    let repeat = Node::new(id, NodeKind::Repeat(RepeatSpec::mirror(source, 90.0, 0.0)));
                    let art = path(doc, 0.0);
                    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(repeat), Arc::new(art)]);
                    group.set_clips(true);
                    let holder = doc.insert(doc.default_layer(), 0, group)?;
                    sel.set([holder]);
                    Ok((holder, id))
                })
                .unwrap();
            let region = |s: &Session| {
                let clipping = &s.doc().unwrap().doc.node(holder).unwrap().children().unwrap()[0];
                vectorcraft_render::effects::clip_outline(clipping).expect("the path clips").0.bounding_box()
            };
            let before = region(&s);
            let params = if command == "object.expand" { json!({"stroke": false, "fill": false}) } else { json!({"ids": [id.0]}) };
            let reply = s.execute(command, &params).unwrap();
            let mut linked = vec![];
            s.doc().unwrap().doc.node(id).unwrap().walk(&mut |node| {
                if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                    linked.push(node.id.0);
                }
            });
            assert_eq!(linked.len(), 2, "{command}: the instance and its mirrored copy");
            assert_eq!(reply["linkedSampledSymbols"], json!(linked), "{command}");
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("clipping path")), "{command}: {reply}");
            let after = region(&s);
            assert!((before.x0 - after.x0).abs() < 1e-6 && (before.x1 - after.x1).abs() < 1e-6, "{command}: {before:?} became {after:?}");
        }
    }

    /// The sampled copies that stay linked because they are in a clipping path do not keep Expand
    /// from baking the effects there, and the reply lists the copies that a Transform effect makes
    /// of them too. A copy in perspective keeps the effects around it live.
    #[test]
    fn effects_in_a_clipping_path_are_baked_beside_sampled_copies() {
        use craft_geom::Shape;
        use vectorcraft_doc::Effect;

        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
        let transform = Effect { id: "distort.transform".into(), params: json!({"moveH": 150, "copies": 1}), visible: true };
        for (how, on_path, on_group, projected, copies) in [
            ("on a path", vec![offset], vec![], false, 2),
            ("on the group", vec![], vec![shadow.clone()], false, 2),
            ("copying the group", vec![], vec![shadow.clone(), transform], false, 4),
            ("beside a copy in perspective", vec![], vec![shadow], true, 2),
        ] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let holder = s
                .edit("Add clipping group", |doc, sel| {
                    let mut sampled = sampled_instance(doc);
                    if projected {
                        sampled.extras_mut().perspective = Some(Box::new(vectorcraft_doc::perspective::PerspectiveAttachment {
                            projection: Some([1.0, 0.1, 5.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]),
                            ..Default::default()
                        }));
                    }
                    let path = |doc: &mut Document, x| {
                        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default())
                    };
                    let source = vec![Arc::new(path(doc, 40.0)), Arc::new(sampled)];
                    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(source, 90.0, 0.0)));
                    let mut sibling = path(doc, 100.0);
                    sibling.appearance.effects = on_path;
                    let mut clipping = Node::group(doc.alloc_id(), vec![Arc::new(repeat), Arc::new(sibling)]);
                    clipping.appearance.effects = on_group;
                    let art = path(doc, 0.0);
                    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clipping), Arc::new(art)]);
                    group.set_clips(true);
                    let holder = doc.insert(doc.default_layer(), 0, group)?;
                    sel.set([holder]);
                    Ok(holder)
                })
                .unwrap();
            let clipping = |s: &Session| s.doc().unwrap().doc.node(holder).unwrap().clipping_path().unwrap().clone();
            let region = |s: &Session| vectorcraft_render::effects::clip_outline(&clipping(s)).expect("the paths clip").0.bounding_box();
            let before = region(&s);
            let reply = s.execute("object.expand", &json!({"stroke": false, "fill": false})).unwrap();
            let mut linked = HashSet::new();
            let (mut instances, mut effects) = (0, 0);
            clipping(&s).walk(&mut |node| {
                effects += node.appearance.effects.len();
                if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                    instances += 1;
                    linked.insert(node.id.0);
                }
            });
            assert_eq!(effects, usize::from(projected), "{how}");
            assert_eq!((instances, linked.len()), (copies, copies), "{how}: each copy has an id of its own");
            let reported: Vec<u64> = serde_json::from_value(reply["linkedSampledSymbols"].clone()).unwrap();
            assert_eq!(reported.len(), copies, "{how}: {reply}");
            assert_eq!(reported.into_iter().collect::<HashSet<_>>(), linked, "{how}");
            let after = region(&s);
            let same = [(before.x0, after.x0), (before.y0, after.y0), (before.x1, after.x1), (before.y1, after.y1)];
            assert!(same.iter().all(|(a, b)| (a - b).abs() < 1e-6), "{how}: {before:?} became {after:?}");
        }
    }

    #[test]
    fn expanding_a_repeat_keeps_the_stretched_blends_middle_step() {
        use vectorcraft_doc::blend::{blend_expand, blend_matches};
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

        let member_step = |keys: &[Arc<Node>], spec: &BlendSpec| blend_expand(keys, spec)[1].children().unwrap()[0].path_data().unwrap().clone();
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let (id, before) = s
            .edit("Add repeated blend", |doc, sel| {
                let keys: Vec<_> = [[(-4.0, 0.0), (4.0, -1.0), (0.0, 2.0)], [(0.0, -2.0), (2.0, 1.0), (-1.0, 1.0)]]
                    .into_iter()
                    .map(|points| {
                        let path = PathData::single(SubPath::polyline(&points.map(|(x, y)| Point::new(x, y)), true));
                        let member = Node::path(doc.alloc_id(), path, Appearance::default_art());
                        Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(member)]))
                    })
                    .collect();
                let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
                let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
                let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
                blend.transform(Affine::scale_non_uniform(1.0, 4.0), false);
                let NodeKind::Blend { children, spec } = &blend.kind else { panic!("expected a blend") };
                let before = member_step(children, spec);
                assert_ne!(before, member_step(children, &plain));

                let repeat = RepeatSpec::grid(vec![Arc::new(blend)], 0.0, 0.0);
                let id = doc.alloc_id();
                doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Repeat(repeat)))?;
                sel.set([id]);
                Ok((id, before))
            })
            .unwrap();

        s.execute("object.repeat.expand", &json!({})).unwrap();
        let expanded = s.doc().unwrap().doc.node(id).unwrap();
        // The first grid copy sits at the source position.
        let copy = &expanded.children().unwrap()[0].children().unwrap()[0];
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("expected an expanded blend copy") };
        assert_eq!(member_step(children, spec), before);
        assert_eq!(spec.matches[0].keys, [children[0].id, children[1].id]);
        assert_eq!(spec.matches[0].members, vec![[Some(children[0].children().unwrap()[0].id), Some(children[1].children().unwrap()[0].id)]]);
    }

    #[test]
    fn expand_commands_report_projected_sampled_symbols_in_copied_masks() {
        for (command, transform_copies) in [("object.repeat.expand", false), ("object.expand", false), ("object.expand", true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let (id, source_id, outer_mask_id, placed_count) = s
                .edit("Add masked repeat", |doc, sel| {
                    let mut projected = sampled_instance(doc);
                    projected.extras_mut().perspective = Some(Box::new(vectorcraft_doc::perspective::PerspectiveAttachment {
                        projection: Some([1.0, 0.1, 5.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]),
                        ..Default::default()
                    }));
                    assert!(projected.projection().is_some());
                    let source_id = projected.id;
                    let mut outer_mask = projected.clone();
                    outer_mask.id = doc.alloc_id();
                    let outer_mask_id = outer_mask.id;
                    let mut path = doc.symbols[0].art.as_ref().clone();
                    path.id = doc.alloc_id();
                    path.extras_mut().mask = Some(Box::new(OpacityMask::new(projected, true)));
                    let spec = RepeatSpec::mirror(vec![Arc::new(path)], 90.0, 0.0);
                    let copies = spec.expand(Some(doc));
                    assert!(!copies.is_empty());
                    for copy in &copies {
                        let mask = copy.children().unwrap()[0].extras().mask.as_ref().unwrap();
                        assert!(mask.art.projection().is_some());
                        assert!(mask.art.extras().repeater_color.is_some());
                    }
                    let id = doc.alloc_id();
                    let mut repeat = Node::new(id, NodeKind::Repeat(spec));
                    if !transform_copies {
                        repeat.extras_mut().mask = Some(Box::new(OpacityMask::new(outer_mask, true)));
                    }
                    doc.insert(doc.default_layer(), 0, repeat)?;
                    sel.set([id]);
                    Ok((id, source_id, outer_mask_id, copies.len()))
                })
                .unwrap();
            let root = if transform_copies {
                let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
                s.execute("effect.apply", &json!({"ids":[g], "effect":"distort.transform", "params":{"moveH":150,"copies":1}})).unwrap();
                NodeId(g)
            } else {
                id
            };
            let params = if command == "object.expand" { json!({"stroke":false,"fill":false}) } else { json!({}) };
            let reply = s.execute(command, &params).unwrap();
            let doc = &s.doc().unwrap().doc;
            let expanded = doc.node(root).unwrap();
            if !transform_copies {
                assert_eq!(expanded.extras().mask.as_ref().unwrap().art.id, outer_mask_id);
            }
            let mut linked = vec![];
            for child in expanded.children().unwrap() {
                walk_with_masks(child, &mut |node| {
                    if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                        assert_ne!(node.id, source_id);
                        assert!(node.projection().is_some());
                        linked.push(node.id.0);
                    }
                });
            }
            assert!(!linked.is_empty(), "{command} must retain the projected mask art");
            if transform_copies {
                assert!(linked.len() > placed_count, "the Transform effect must create more sampled mask copies");
                let ids: HashSet<_> = linked.iter().copied().collect();
                assert_eq!(ids.len(), linked.len(), "Transform copies must have distinct mask IDs");
                let reported: HashSet<u64> = serde_json::from_value(reply["linkedSampledSymbols"].clone()).unwrap();
                assert_eq!(reported, ids, "{command} must report the final mask IDs");
            } else {
                assert_eq!(reply["linkedSampledSymbols"], json!(linked), "{command}");
            }
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("perspective")), "{command} answered {reply}");
        }
    }

    /// Two paths of each copy share the mask that holds a linked symbol copy, which the reply lists once.
    #[test]
    fn expand_commands_report_sampled_symbols_in_a_shared_mask_once() {
        for command in ["object.repeat.expand", "object.expand"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let id = s
                .edit("Add masked repeat", |doc, sel| {
                    let mut projected = sampled_instance(doc);
                    projected.extras_mut().perspective = Some(Box::new(vectorcraft_doc::perspective::PerspectiveAttachment {
                        projection: Some([1.0, 0.1, 5.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]),
                        ..Default::default()
                    }));
                    let mask = OpacityMask::new(projected, true);
                    let paths = [0.0, 20.0].map(|x| {
                        let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
                        Arc::new(Node::path(doc.alloc_id(), path, Appearance::default_art()).with_mask(Some(Box::new(mask.clone()))))
                    });
                    let id = doc.alloc_id();
                    doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Repeat(RepeatSpec::mirror(paths.into(), 90.0, 0.0))))?;
                    sel.set([id]);
                    Ok(id)
                })
                .unwrap();
            let params = if command == "object.expand" { json!({"stroke":false,"fill":false}) } else { json!({}) };
            let reply = s.execute(command, &params).unwrap();
            let mut found = vec![];
            walk_with_masks(s.doc().unwrap().doc.node(id).unwrap(), &mut |node| {
                if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                    found.push(node.id.0);
                }
            });
            assert_eq!(found.len(), 4, "{command}: two paths in each of two copies");
            let mut seen = HashSet::new();
            found.retain(|id| seen.insert(*id));
            assert_eq!(found.len(), 2, "{command}: the paths of a copy share their mask");
            assert_eq!(reply["linkedSampledSymbols"], json!(found), "{command}");
        }
    }

    #[test]
    fn expand_commands_report_projected_sampled_copies() {
        for command in ["object.repeat.expand", "object.expand"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let (id, projection) = s
                .edit("Add projected repeat", |doc, sel| {
                    let flat = sampled_instance(doc);
                    let mut projected = flat.clone();
                    projected.id = doc.alloc_id();
                    projected.extras_mut().perspective = Some(Box::new(vectorcraft_doc::perspective::PerspectiveAttachment {
                        projection: Some([1.0, 0.1, 5.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]),
                        ..Default::default()
                    }));
                    let projection = projected.projection().unwrap();
                    let spec = RepeatSpec::mirror(vec![Arc::new(projected), Arc::new(flat)], 90.0, 0.0);
                    let id = doc.alloc_id();
                    doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Repeat(spec)))?;
                    sel.set([id]);
                    Ok((id, projection))
                })
                .unwrap();
            let params = if command == "object.expand" { json!({"stroke":false,"fill":false}) } else { json!({}) };
            let reply = s.execute(command, &params).unwrap();
            assert_eq!(reply["ids"], json!([id.0]));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("perspective")));
            let doc = &s.doc().unwrap().doc;
            let group = doc.node(id).unwrap();
            let mut linked = vec![];
            let mut editable = false;
            let mut original_projection = false;
            group.walk(&mut |node| {
                if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                    linked.push(node.id.0);
                    original_projection |= node.projection() == Some(projection);
                }
                editable |= matches!(node.kind, NodeKind::Path { .. });
            });
            assert!(!linked.is_empty() && editable && original_projection);
            assert_eq!(reply["linkedSampledSymbols"], json!(linked));
        }
    }
}
