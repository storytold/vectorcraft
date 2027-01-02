//! Object › Expand on symbol instances: a selected instance without effects becomes its art, as
//! Break Link to Symbol places it, in one undo step. The instances that art holds stay instances.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn is_instance(s: &Session, id: NodeId) -> bool {
    matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::SymbolInstance { .. })
}

/// A 20 × 20 square at (50, 50) made into symbol `name`, its instance selected.
fn square_symbol(s: &mut Session, name: &str) -> NodeId {
    let r = rect(s, 50.0, 50.0, 20.0, 20.0);
    s.select(|_, sel| sel.set([r])).unwrap();
    NodeId(s.execute("symbol.new", &json!({"name": name})).unwrap()["id"].as_u64().unwrap())
}

/// A 20 × 20 square at (50, 50) with a 2 pt blue stroke and no fill, selected.
fn stroked_square(s: &mut Session) -> NodeId {
    let r = rect(s, 50.0, 50.0, 20.0, 20.0);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(0, 0, 255));
    doc.node_mut(r).unwrap().appearance = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, blue, 2.0).into();
    s.select(|_, sel| sel.set([r])).unwrap();
    r
}

/// The geometric boxes of the paths under `n`, in paint order. Each of them has to draw, except the
/// clipping path of a clip group, which is left out when it only clips.
fn path_boxes(n: &Node) -> Vec<Rect> {
    let draws = |c: &Node| c.appearance.has_drawn_fill() || c.appearance.has_drawn_stroke();
    let mut only_clip = std::collections::HashSet::new();
    let mut out = vec![];
    n.walk(&mut |c| {
        if c.clips() {
            only_clip.extend(c.children().and_then(|children| children.first()).filter(|clip| !draws(clip)).map(std::sync::Arc::as_ptr));
        }
        if let NodeKind::Path { path, .. } = &c.kind
            && !only_clip.contains(&std::ptr::from_ref(c))
        {
            assert!(draws(c), "a path draws nothing: {:?}", path.bounds());
            out.extend(path.bounds());
        }
    });
    out
}

/// How many symbol instances are in `n`, itself included.
fn instances_under(n: &Node) -> usize {
    let mut count = 0;
    n.walk(&mut |c| count += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
    count
}

fn close(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-6)
}

#[test]
fn expand_turns_a_symbol_instance_into_its_art() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = square_symbol(&mut s, "Square");
    s.execute("object.setBounds", &json!({"x": 50, "y": 50, "width": 40, "height": 30, "reference": 0})).unwrap();
    assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["object"], json!(true));
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    let art = d.node(id).expect("the art keeps the instance's id");
    assert!(!matches!(art.kind, NodeKind::SymbolInstance { .. }));
    let boxes = path_boxes(art);
    assert_eq!(boxes.len(), 1, "{boxes:?}");
    assert!(close(boxes[0], Rect::new(50.0, 50.0, 90.0, 80.0)), "{boxes:?}");
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), vec![id]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(is_instance(&s, id), "one undo step");
}

/// Expand goes one level deep: the instance that a symbol's art holds stays an instance.
#[test]
fn the_instances_in_the_art_stay_instances() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let inner = square_symbol(&mut s, "Inner");
    let other = rect(&mut s, 150.0, 50.0, 20.0, 20.0);
    s.select(|_, sel| sel.set([inner, other])).unwrap();
    let outer = NodeId(s.execute("symbol.new", &json!({"name": "Outer"})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let art = s.doc().unwrap().doc.node(outer).unwrap();
    assert!(matches!(art.kind, NodeKind::Group { .. }), "the selected instance expands: {}", art.kind_label());
    let mut instances = vec![];
    art.walk(&mut |c| {
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            instances.push(symbol.clone());
        }
    });
    assert_eq!(instances, vec!["Inner".to_string()], "the instance in its art stays an instance");
}

/// An instance in a group expands too, and the group stays a group.
#[test]
fn expand_expands_an_instance_inside_a_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = square_symbol(&mut s, "Square");
    let other = rect(&mut s, 150.0, 50.0, 20.0, 20.0);
    s.select(|_, sel| sel.set([id, other])).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(matches!(d.node(group).unwrap().kind, NodeKind::Group { .. }));
    assert!(!is_instance(&s, id));
}

/// An instance that is a clipping path or in one adds nothing to the region it clips to, so Expand
/// leaves it an instance and the region stays the same. The clipped instances become their art, those
/// that a clip group in the clipping path clips included.
#[test]
fn an_instance_in_a_clipping_path_stays_an_instance() {
    use craft_geom::Shape;
    let square = Rect::new(90.0, 50.0, 110.0, 70.0);
    for how in ["alone", "in a group", "in a nested clip group", "of a layer"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let clipping = square_symbol(&mut s, "Square");
        let [clipped, inner] = [100, 200].map(|x| {
            let r = s.execute("symbol.place", &json!({"name": "Square", "x": x, "y": 60})).unwrap();
            NodeId(r["id"].as_u64().unwrap())
        });
        let holder = s
            .edit("Clip", |d, sel| {
                let layer = d.layers[0].id;
                let (instance, art, nested) = (d.remove(clipping)?, d.remove(clipped)?, d.remove(inner)?);
                let mut region = (*instance).clone();
                if how != "alone" {
                    let path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), Default::default());
                    region = Node::group(d.alloc_id(), vec![path.into(), region.into()]);
                }
                if how == "in a nested clip group" {
                    region = Node::group(d.alloc_id(), vec![region.into(), nested]);
                    region.set_clips(true);
                }
                if how == "of a layer" {
                    let region = d.insert(Some(layer), 0, region)?;
                    d.insert(Some(layer), 1, (*art).clone())?;
                    d.node_mut(layer).unwrap().set_clips(true);
                    sel.set([region, clipped]);
                    return Ok(layer);
                }
                let mut group = Node::group(d.alloc_id(), vec![region.into(), art]);
                group.set_clips(true);
                let id = d.insert(Some(layer), 0, group)?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();
        let clips_to = |s: &Session, want: Option<Rect>| {
            let path = &s.doc().unwrap().doc.node(holder).unwrap().children().unwrap()[0];
            let region = vectorcraft_render::effects::clip_outline(path).map(|(region, _)| region.bounding_box());
            match (region, want) {
                (Some(region), Some(want)) => close(region, want),
                (region, want) => region.is_none() && want.is_none(),
            }
        };
        let want = (how != "alone").then_some(square);
        assert!(clips_to(&s, want), "{how}: the instance adds nothing to the region");
        s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
        assert!(is_instance(&s, clipping), "{how}: the instance in the clipping path stays");
        assert!(!is_instance(&s, clipped), "{how}: the clipped instance expands");
        assert!(clips_to(&s, want), "{how}: the region stays the same");
        if how == "in a nested clip group" {
            assert!(!is_instance(&s, inner), "the instance that the nested clip group clips expands");
        }
        // Selected on its own, it leaves Object nothing to expand.
        s.select(|_, sel| sel.set([clipping])).unwrap();
        let info = s.execute("object.expand.info", &json!({})).unwrap();
        assert_eq!(info["object"], json!(false), "{how}: {info}");
        assert!(s.execute("object.expand", &json!({"fill": false, "stroke": false})).is_err(), "{how}");
        assert!(is_instance(&s, clipping), "{how}");
    }
}

/// In a clip group inside a repeat that is a clipping path, only the clipping path adds to the
/// region, so an instance there stays an instance and one among the art it clips expands.
#[test]
fn a_selected_instance_in_a_nested_clip_group_in_a_clipping_repeat() {
    use vectorcraft_doc::pattern::RepeatSpec;
    for select_clipping in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids = [rect(&mut s, 50.0, 50.0, 20.0, 20.0), rect(&mut s, 80.0, 50.0, 20.0, 20.0)];
        s.select(|_, sel| sel.set(ids)).unwrap();
        let clipping = NodeId(s.execute("symbol.new", &json!({"name": "Pair"})).unwrap()["id"].as_u64().unwrap());
        let clipped = NodeId(s.execute("symbol.place", &json!({"name": "Pair", "x": 200, "y": 60})).unwrap()["id"].as_u64().unwrap());
        s.edit("Clip", |d, sel| {
            let layer = d.layers[0].id;
            let (path, art) = (d.remove(clipping)?, d.remove(clipped)?);
            let mut source = Node::group(d.alloc_id(), vec![path, art]);
            source.set_clips(true);
            let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![source.into()], 90.0, 0.0)));
            let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Default::default());
            let mut group = Node::group(d.alloc_id(), vec![repeat.into(), art.into()]);
            group.set_clips(true);
            d.insert(Some(layer), 0, group)?;
            sel.set([if select_clipping { clipping } else { clipped }]);
            Ok(())
        })
        .unwrap();
        let result = s.execute("object.expand", &json!({"fill": false, "stroke": false}));
        if select_clipping {
            assert!(result.is_err());
            assert!(is_instance(&s, clipping));
        } else {
            result.unwrap();
            assert!(matches!(s.doc().unwrap().doc.node(clipped).unwrap().kind, NodeKind::Group { .. }));
        }
    }
}

/// The instances in an envelope that is a clipping path add nothing to the region. Expanding the
/// envelope keeps them instances, so the region stays the same, and the Stroke option does not count
/// the strokes in their art.
#[test]
fn an_instance_in_an_envelope_in_a_clipping_path_stays_an_instance() {
    use craft_geom::Shape;
    for command in ["object.expand", "object.envelope.expand"] {
        for with_path in [false, true] {
            let how = format!("{command}, with a path: {with_path}");
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            stroked_square(&mut s);
            let ring = NodeId(s.execute("symbol.new", &json!({"name": "Ring"})).unwrap()["id"].as_u64().unwrap());
            if with_path {
                s.edit("Add path", |d, sel| {
                    let path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(90.0, 50.0, 110.0, 70.0)), Default::default());
                    let path = d.insert(Some(d.layers[0].id), 0, path)?;
                    sel.set([ring, path]);
                    Ok(())
                })
                .unwrap();
            }
            let envelope = NodeId(s.execute("object.envelope.makeWithWarp", &json!({})).unwrap()["id"].as_u64().unwrap());
            let holder = s
                .edit("Clip", |d, sel| {
                    let layer = d.layers[0].id;
                    let clipping = d.remove(envelope)?;
                    let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Default::default());
                    let mut group = Node::group(d.alloc_id(), vec![clipping, art.into()]);
                    group.set_clips(true);
                    let id = d.insert(Some(layer), 0, group)?;
                    sel.set([id]);
                    Ok(id)
                })
                .unwrap();
            let region = |s: &Session| {
                let path = &s.doc().unwrap().doc.node(holder).unwrap().children().unwrap()[0];
                vectorcraft_render::effects::clip_outline(path).map(|(region, _)| region.bounding_box())
            };
            let info = s.execute("object.expand.info", &json!({})).unwrap();
            assert_eq!((info["object"].clone(), info["stroke"].clone()), (json!(true), json!(false)), "{how}: {info}");
            let before = region(&s);
            assert_eq!(before.is_some(), with_path, "{how}: only the path clips");
            if command == "object.envelope.expand" {
                s.select(|_, sel| sel.set([envelope])).unwrap();
            }
            s.execute(command, &json!({})).unwrap();
            let expanded = s.doc().unwrap().doc.node(envelope).unwrap();
            assert!(matches!(expanded.kind, NodeKind::Group { .. }), "{how}");
            assert_eq!(instances_under(expanded), 1, "{how}: the instance stays");
            match (before, region(&s)) {
                (Some(before), Some(after)) => assert!(close(before, after), "{how}: {before:?} became {after:?}"),
                (before, after) => assert!(before.is_none() && after.is_none(), "{how}: {before:?} became {after:?}"),
            }
        }
    }
}

/// Expand Envelope with Distort Appearance in a clipping path keeps the symbol art that a 3D effect
/// maps onto a path as a graphic. An instance of the same symbol there stays an instance, also with
/// a 3D effect of its own.
#[test]
fn a_mapped_graphic_in_an_envelope_in_a_clipping_path_keeps_its_art() {
    let expanded = |mapped: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        stroked_square(&mut s);
        let ring = NodeId(s.execute("symbol.new", &json!({"name": "Ring"})).unwrap()["id"].as_u64().unwrap());
        let turned = rect(&mut s, 100.0, 50.0, 100.0, 100.0);
        let front = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
        for id in [ring, turned] {
            s.select(|_, sel| sel.set([id])).unwrap();
            s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null, "params": front})).unwrap();
        }
        if mapped {
            s.execute("threeD.mapGraphic", &json!({"symbol": "Ring", "ids": [turned.0]})).unwrap();
        }
        s.select(|_, sel| sel.set([ring, turned])).unwrap();
        let envelope = NodeId(s.execute("object.envelope.makeWithWarp", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
        s.edit("Clip", |d, sel| {
            let layer = d.layers[0].id;
            let clipping = d.remove(envelope)?;
            let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Default::default());
            let mut group = Node::group(d.alloc_id(), vec![clipping, art.into()]);
            group.set_clips(true);
            d.insert(Some(layer), 0, group)?;
            sel.set([envelope]);
            Ok(())
        })
        .unwrap();
        s.execute("object.envelope.expand", &json!({})).unwrap();
        s.doc().unwrap().doc.node(envelope).unwrap().clone()
    };
    let (plain, mapped) = (expanded(false), expanded(true));
    assert_eq!((instances_under(&plain), instances_under(&mapped)), (1, 1), "the instance stays");
    let paths = (path_boxes(&plain).len(), path_boxes(&mapped).len());
    assert!(paths.0 > 0 && paths.1 > paths.0, "the graphic's art stays: {paths:?}");
}

/// An instance that is the clipping path of a clip group in an envelope adds nothing to the region
/// there either, so the clipped art stays hidden after Expand, and the Stroke option does not count
/// the strokes in the instance's art.
#[test]
fn an_instance_that_clips_inside_an_envelope_stays_an_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    stroked_square(&mut s);
    let clipping = NodeId(s.execute("symbol.new", &json!({"name": "Ring"})).unwrap()["id"].as_u64().unwrap());
    s.edit("Clip", |d, sel| {
        let layer = d.layers[0].id;
        let clipping = d.remove(clipping)?;
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Default::default());
        let mut group = Node::group(d.alloc_id(), vec![clipping, art.into()]);
        group.set_clips(true);
        let id = d.insert(Some(layer), 0, group)?;
        sel.set([id]);
        Ok(())
    })
    .unwrap();
    let envelope = NodeId(s.execute("object.envelope.makeWithWarp", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.set([clipping])).unwrap();
    assert!(s.execute("object.expand", &json!({"fill": false, "stroke": false})).is_err());
    assert!(is_instance(&s, clipping));
    s.select(|_, sel| sel.set([envelope])).unwrap();
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!(info["stroke"], json!(false), "{info}");
    let before = s.doc().unwrap().doc.clone();
    let drawn = vectorcraft_render::effects::expand_live_deep(Some(&before), before.node(envelope).unwrap());
    assert_eq!(instances_under(&drawn), 1, "the canvas leaves the instance out of the region");
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let expanded = s.doc().unwrap().doc.node(envelope).unwrap();
    assert!(matches!(expanded.kind, NodeKind::Group { .. }));
    assert_eq!(instances_under(expanded), 1);
}

/// An envelope that is the clipping path of a clip group in another envelope keeps its instance too.
#[test]
fn an_instance_in_a_clipping_envelope_in_an_envelope_stays_an_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    stroked_square(&mut s);
    let ring = NodeId(s.execute("symbol.new", &json!({"name": "Ring"})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.set([ring])).unwrap();
    let inner = NodeId(s.execute("object.envelope.makeWithWarp", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("Clip", |d, sel| {
        let layer = d.layers[0].id;
        let clipping = d.remove(inner)?;
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Default::default());
        let mut group = Node::group(d.alloc_id(), vec![clipping, art.into()]);
        group.set_clips(true);
        let id = d.insert(Some(layer), 0, group)?;
        sel.set([id]);
        Ok(())
    })
    .unwrap();
    s.execute("object.envelope.makeWithWarp", &json!({})).unwrap();
    s.select(|_, sel| sel.set([inner])).unwrap();
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let expanded = s.doc().unwrap().doc.node(inner).unwrap();
    assert!(matches!(expanded.kind, NodeKind::Group { .. }));
    assert_eq!(instances_under(expanded), 1);
}

/// An instance of a dynamic symbol keeps its own appearance changes when Object › Expand turns it
/// into its art.
#[test]
fn a_dynamic_instance_keeps_its_changes() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let ids = [rect(&mut s, 50.0, 50.0, 20.0, 20.0), rect(&mut s, 80.0, 50.0, 20.0, 20.0)];
    s.select(|_, sel| sel.set(ids)).unwrap();
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Pair", "type": "dynamic"})).unwrap()["id"].as_u64().unwrap());
    s.execute("symbol.instance.setAppearance", &json!({"id": id.0, "path": [1], "fill": "#ff0000"})).unwrap();
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut fills = vec![];
    d.node(id).unwrap().walk(&mut |c| {
        if matches!(c.kind, NodeKind::Path { .. }) {
            fills.push(c.appearance.fill_paint().color().map(|c| c.to_hex()));
        }
    });
    assert_eq!(fills.len(), 2, "{fills:?}");
    assert_eq!(fills[1].as_deref(), Some("#ff0000"), "{fills:?}");
    assert_ne!(fills[0].as_deref(), Some("#ff0000"), "only the changed object: {fills:?}");
}

/// The Stroke option counts the strokes in the art of the selected instances, so the Expand
/// dialog offers it, and Stroke outlines them in the same command.
#[test]
fn expand_options_count_the_art_of_instances() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    stroked_square(&mut s);
    s.execute("symbol.new", &json!({"name": "Ring"})).unwrap();
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!((info["object"].clone(), info["stroke"].clone()), (json!(true), json!(true)), "{info}");
    s.execute("object.expand", &json!({"fill": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (mut paths, mut strokes) = (0, 0);
    for n in s.doc().unwrap().selection.objects.iter().filter_map(|i| d.node(*i)) {
        n.walk(&mut |c| {
            paths += usize::from(matches!(c.kind, NodeKind::Path { .. }));
            strokes += usize::from(!c.appearance.stroke_paint().is_none());
        });
    }
    assert!(paths > 0, "the selection holds the outlined art");
    assert_eq!(strokes, 0, "the stroke is outlined");
}

/// The Fill and Stroke options read a dynamic instance's art with its own changes: an instance
/// that removes the symbol's only stroke has no stroke to expand.
#[test]
fn expand_options_read_a_dynamic_instances_changes() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    stroked_square(&mut s);
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Ring", "type": "dynamic"})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["stroke"], json!(true));
    s.execute("symbol.instance.setAppearance", &json!({"id": id.0, "path": [], "stroke": {"none": true}})).unwrap();
    s.select(|_, sel| sel.set([id])).unwrap();
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!(info["stroke"], json!(false), "{info}");
}

/// An instance whose opacity masks hold more than a million objects stays an instance under
/// Object › Expand, though the art outside the masks holds about a thousand. With nothing else
/// to expand, Expand reports it and adds no undo step.
#[test]
fn an_instance_whose_masks_hold_too_many_objects_stays_an_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = square_symbol(&mut s, "Masked");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let square = doc.symbols.iter().find(|s| s.name == "Masked").unwrap().art.clone();
    let mask_art = Node::group(doc.alloc_id(), vec![square.clone(); 1_000]);
    let mut masked = (*square).clone();
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
    let masked = std::sync::Arc::new(masked);
    let big = Node::group(doc.alloc_id(), vec![masked; 1_000]);
    assert!(big.count() < 1_000_000 && big.count_with_masks() > 1_000_000);
    doc.symbols.iter_mut().find(|s| s.name == "Masked").unwrap().art = std::sync::Arc::new(big);
    let steps = s.doc().unwrap().history.undo.len();
    assert!(s.execute("object.expand", &json!({"fill": false, "stroke": false})).is_err(), "nothing to expand");
    assert!(is_instance(&s, id), "Object › Expand leaves it an instance");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "no undo step");
}

/// A hidden instance and a locked one inside a selected group expand into art that stays hidden
/// and locked.
#[test]
fn hidden_and_locked_instances_expand_into_hidden_and_locked_art() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let hidden = square_symbol(&mut s, "Square");
    let locked = NodeId(s.execute("symbol.place", &json!({"name": "Square", "x": 200, "y": 60})).unwrap()["id"].as_u64().unwrap());
    let other = rect(&mut s, 150.0, 150.0, 20.0, 20.0);
    s.select(|_, sel| sel.set([hidden, locked, other])).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(hidden).unwrap().visible = false;
    doc.node_mut(locked).unwrap().locked = true;
    s.select(|_, sel| sel.set([group])).unwrap();
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(!is_instance(&s, hidden) && !is_instance(&s, locked), "both expand");
    assert!(!d.node(hidden).unwrap().visible, "the hidden instance's art stays hidden");
    assert!(d.node(locked).unwrap().locked, "the locked instance's art stays locked");
}

/// Break Link and Expand give visible art for an instance of a symbol whose art's root is hidden,
/// which the canvas draws, and hidden art for a hidden instance of it. A hidden object inside the
/// art stays hidden.
#[test]
fn an_instance_of_a_symbol_whose_root_is_hidden_becomes_visible_art() {
    for command in ["symbol.breakLink", "object.expand"] {
        for shown in [true, false] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let pair = [rect(&mut s, 50.0, 50.0, 20.0, 20.0), rect(&mut s, 80.0, 50.0, 20.0, 20.0)];
            s.select(|_, sel| sel.set(pair)).unwrap();
            let id = NodeId(s.execute("symbol.new", &json!({"name": "Pair"})).unwrap()["id"].as_u64().unwrap());
            let other = rect(&mut s, 150.0, 150.0, 20.0, 20.0);
            s.select(|_, sel| sel.set([id, other])).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let art = std::sync::Arc::make_mut(&mut doc.symbols[0].art);
            art.visible = false;
            std::sync::Arc::make_mut(&mut art.children_mut().unwrap()[1]).visible = false;
            doc.node_mut(id).unwrap().visible = shown;
            s.select(|_, sel| sel.set([group])).unwrap();
            let params = if command == "symbol.breakLink" { json!({"ids": [id.0]}) } else { json!({"fill": false, "stroke": false}) };
            s.execute(command, &params).unwrap();
            let d = &s.doc().unwrap().doc;
            let art = d.node(group).unwrap().children().unwrap().iter().find(|c| c.id != other).unwrap();
            assert!(!matches!(art.kind, NodeKind::SymbolInstance { .. }), "{command}: the instance becomes art");
            assert_eq!(art.visible, shown, "{command}: the art shows as its instance does");
            let inside: Vec<bool> = art.children().unwrap().iter().map(|c| c.visible).collect();
            assert_eq!(inside, [true, false], "{command}: objects inside keep their visibility");
        }
    }
}

/// An instance with an opacity mask expands into art that keeps the mask, as Break Link gives it.
#[test]
fn an_instance_with_an_opacity_mask_keeps_it_on_its_art() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let masked = square_symbol(&mut s, "Square");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 60.0, 60.0)), Default::default());
    let mask = Box::new(vectorcraft_doc::OpacityMask::new(art, true));
    doc.node_mut(masked).unwrap().extras_mut().mask = Some(mask.clone());
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    assert!(!is_instance(&s, masked), "the instance expands");
    assert_eq!(s.doc().unwrap().doc.node(masked).unwrap().extras().mask, Some(mask), "the art keeps the mask");
}

/// An instance with an effect on its fill stays an instance under Object › Expand and keeps the
/// effect, beside an instance that expands.
#[test]
fn an_instance_with_an_effect_on_its_fill_stays_an_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let plain = square_symbol(&mut s, "Square");
    let filled = NodeId(s.execute("symbol.place", &json!({"name": "Square", "x": 200, "y": 60})).unwrap()["id"].as_u64().unwrap());
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    let mut look = vectorcraft_doc::Appearance::basic(red, vectorcraft_color::Paint::None, 0.0);
    look.items[0].effects_mut().push(vectorcraft_render::effects::new_effect("stylize.dropShadow", &json!({"x": 4, "y": 0})).unwrap());
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(filled).unwrap().appearance = look.into();
    s.select(|_, sel| sel.set([plain, filled])).unwrap();
    let _ = s.execute("object.expand", &json!({"fill": false, "stroke": false}));
    assert!(!is_instance(&s, plain), "the plain instance expands");
    assert!(is_instance(&s, filled), "the instance with an effect on its fill stays an instance");
    let n = s.doc().unwrap().doc.node(filled).unwrap().clone();
    assert_eq!(n.appearance.items[0].effects().len(), 1, "it keeps the effect");
}

/// An instance in perspective stays an instance under Object › Expand, beside an instance that
/// expands.
#[test]
fn an_instance_in_perspective_stays_an_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1000, "height": 800})).unwrap();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let flat = square_symbol(&mut s, "Square");
    let projected = NodeId(s.execute("symbol.place", &json!({"name": "Square", "x": 500, "y": 350})).unwrap()["id"].as_u64().unwrap());
    s.execute("perspective.attach", &json!({"ids": [projected.0], "plane": "right"})).unwrap();
    assert!(s.doc().unwrap().doc.node(projected).unwrap().projection().is_some(), "the instance is in perspective");
    s.select(|_, sel| sel.set([flat, projected])).unwrap();
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    assert!(!is_instance(&s, flat), "the flat instance expands");
    assert!(is_instance(&s, projected), "the instance in perspective stays an instance");
}

/// A blend between two instances, the second turned 90°, still expands into the steps it draws:
/// Expand leaves the instances in a blend alone, and the blend's steps stay instances.
#[test]
fn a_blend_of_instances_expands_into_the_steps_it_draws() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = square_symbol(&mut s, "Dot");
    let b = NodeId(s.execute("symbol.place", &json!({"name": "Dot", "x": 210, "y": 60})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.set([b])).unwrap();
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let g = NodeId(s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "steps": 1})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.set([g])).unwrap();
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (mut blends, mut instances) = (0, 0);
    for id in &s.doc().unwrap().selection.objects {
        d.node(*id).unwrap().walk(&mut |c| {
            blends += usize::from(matches!(c.kind, NodeKind::Blend { .. }));
            instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. }));
        });
    }
    assert_eq!((blends, instances), (0, 3), "the steps stay instances");
}
