//! Object › Repeat › Convert to Symbol Set: a Repeater as symbol instances that draw as its copies did.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::pattern::RepeatKind;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_engine::Session;

const CONVERT: &str = "object.repeater.toSymbolSet";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn id_of(value: &Value) -> NodeId {
    NodeId(value["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap())
}

/// A Repeater of a 10 × 8 rectangle in a 100 × 100 one, with `options`: its id, and the ids of the boundary and the shape.
fn repeater(s: &mut Session, options: &Value) -> (NodeId, NodeId, NodeId) {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let shape = rect(s, 0.0, 0.0, 10.0, 8.0);
    s.execute("select.set", &json!({"ids": [boundary.0, shape.0]})).unwrap();
    let id = id_of(&s.execute("object.repeater.make", options).unwrap());
    (id, boundary, shape)
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

/// The one symbol set that converting the selected Repeater gives.
fn convert(s: &mut Session) -> NodeId {
    let ids = s.execute(CONVERT, &json!({})).unwrap()["ids"].clone();
    let [id] = &ids.as_array().unwrap()[..] else { panic!("one set, not {ids}") };
    let id = NodeId(id.as_u64().unwrap());
    assert!(vectorcraft_engine::cmd::is_symbol_set(node(s, id)));
    assert_eq!(s.doc().unwrap().selection.objects, [id], "the set is selected");
    id
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn pixels(s: &Session) -> Vec<u8> {
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, Affine::IDENTITY, &Default::default()).pixels
}

/// Whether two renders are the same to within the rounding of the art's edges.
fn draw_alike(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3)
}

/// The centers of the paths in the copies that Expand makes, in paint order.
fn expanded_centers(s: &Session, id: NodeId, clipped: bool) -> Vec<Point> {
    let copies = &node(s, id).children().unwrap()[usize::from(clipped)..];
    copies.iter().flat_map(|copy| copy.children().unwrap()).map(|art| art.geometric_bounds().unwrap().center()).collect()
}

fn instance_centers(s: &Session, set: NodeId) -> Vec<Point> {
    let symbols = s.doc().unwrap().doc.symbol_boxes();
    node(s, set).children().unwrap().iter().map(|n| n.geometric_bounds_with(&symbols).unwrap().center()).collect()
}

/// The set has an instance where Expand puts each copy, in the same paint order. The drawing stays the same, the
/// boundary is kept, and one undo gives the Repeater back.
#[test]
fn the_instances_are_where_expand_puts_the_copies() {
    for clipped in [false, true] {
        for layout in [json!({"shiftX": 50, "angle": 20}), json!({"geometry": "concentric", "radialOptions": {"gap": 12}})] {
            let mut s = session();
            let (id, boundary, _) = repeater(&mut s, &json!({}));
            let mut options = layout.clone();
            options["clipped"] = json!(clipped);
            s.execute("object.repeater.options", &options).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let drawn = pixels(&s);
            s.execute("object.repeat.expand", &json!({})).unwrap();
            let expected = expanded_centers(&s, id, clipped);
            assert!(expected.len() > 5, "{layout}: {} copies", expected.len());
            s.execute("edit.undo", &json!({})).unwrap();

            let steps = undo_steps(&s);
            let set = convert(&mut s);
            assert_eq!(undo_steps(&s), steps + 1, "one undo step");
            let centers = instance_centers(&s, set);
            assert_eq!(centers.len(), expected.len(), "clipped {clipped}, {layout}");
            for (at, expected) in centers.iter().zip(&expected) {
                assert!(at.distance(*expected) < 1e-6, "clipped {clipped}, {layout}: {at:?} is not at {expected:?}");
            }
            assert!(draw_alike(&pixels(&s), &drawn), "clipped {clipped}, {layout}: the drawing changed");

            let doc = &s.doc().unwrap().doc;
            if clipped {
                assert!(node(&s, id).clips(), "the Repeater is a clip group");
                assert_eq!(doc.parent_of(set), Some(id));
                assert!(node(&s, id).children().unwrap()[0].path_data().is_some(), "the boundary clips the set");
            } else {
                assert_eq!(set, id, "the set keeps the Repeater's id");
                let (at, kept) = (doc.position(set).unwrap(), doc.position(boundary).unwrap());
                assert_eq!((kept.0, kept.1 + 1), (at.0, at.1), "the boundary is directly behind the set");
                assert!(!node(&s, boundary).visible, "the Repeater did not draw its boundary");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

/// The symbolism tools and Symbol Set Density change the set as they change a sprayed one.
#[test]
fn the_symbolism_tools_change_the_set() {
    for clipped in [false, true] {
        let mut s = session();
        repeater(&mut s, &json!({"clipped": clipped}));
        let set = convert(&mut s);
        let spread = |s: &Session| {
            let centers = instance_centers(s, set);
            centers.iter().map(|c| c.distance(centers[0])).fold(0.0, f64::max)
        };
        let sized = s.execute("symbol.adjust", &json!({"tool": "size", "points": [[50, 50]], "radius": 100})).unwrap();
        assert!(sized["count"].as_u64().unwrap() > 0, "clipped {clipped}: the Symbol Sizer changes instances");
        let before = spread(&s);
        // The recorded density counts, not `from`: from 5, 5 would leave the instances where they are.
        s.execute("symbol.setDensity", &json!({"from": 10, "to": 5})).unwrap();
        assert!((spread(&s) - before).abs() < 1e-6, "clipped {clipped}: the set has the density the sprayer gives");
        s.execute("symbol.setDensity", &json!({"from": 5, "to": 9})).unwrap();
        assert!(spread(&s) < before, "clipped {clipped}: a higher density packs the instances closer");
    }
}

/// A shape becomes one new symbol under its name, and a symbol instance keeps its symbol, however many copies there are.
#[test]
fn shapes_become_symbols_and_instances_keep_theirs() {
    let mut s = session();
    let dot = rect(&mut s, 40.0, 0.0, 6.0, 6.0);
    s.execute("symbol.new", &json!({"name": "Tile", "ids": [dot.0], "keepArt": true})).unwrap();
    s.execute("edit.clear", &json!({"ids": [dot.0]})).unwrap();
    let (id, _, shape) = repeater(&mut s, &json!({}));
    s.execute("object.repeater.editSources", &json!({"id": id.0, "action": "add", "symbol": "Tile"})).unwrap();
    s.edit("Name the Shape", |d, _| {
        d.node_mut(shape).unwrap().name = Some("Tile".into());
        Ok(())
    })
    .unwrap();
    s.execute("object.repeater.options", &json!({"sourceSelection": "cycle", "clipped": false})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let drawn = pixels(&s);

    let made = s.execute(CONVERT, &json!({})).unwrap();
    assert_eq!(made["symbols"], json!(["Tile 2"]), "the shape's name, numbered past the symbol that has it");
    let doc = &s.doc().unwrap().doc;
    let names: Vec<_> = doc.symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    assert_eq!(names, ["Tile", "Tile 2"]);
    let used: Vec<_> = node(&s, id)
        .children()
        .unwrap()
        .iter()
        .map(|n| match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => symbol.as_str(),
            other => panic!("a symbol instance, not {other:?}"),
        })
        .collect();
    assert_eq!(used[..4], ["Tile 2", "Tile", "Tile 2", "Tile"], "the sources take turns");
    assert!(doc.node(shape).is_none(), "the shape is in its symbol only");
    assert!(draw_alike(&pixels(&s), &drawn));
}

/// With Distorted on, the boundary's effects stay live on the set, or on the clip group around it.
#[test]
fn a_distorted_repeater_keeps_its_distortion() {
    for clipped in [false, true] {
        let mut s = session();
        let (id, boundary, _) = repeater(&mut s, &json!({}));
        s.edit("Boundary Effect", |d, _| {
            d.node_mut(boundary).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: json!({"moveH": 1000, "moveV": 1000, "random": true}),
                visible: true,
            });
            Ok(())
        })
        .unwrap();
        s.execute("object.repeater.options", &json!({"ids": [id.0], "distorted": true, "clipped": clipped})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.repeat.expand", &json!({})).unwrap();
        let bounds = |s: &Session| vectorcraft_render::painted_bounds(&s.doc().unwrap().doc, node(s, id)).unwrap();
        let expected = bounds(&s);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        convert(&mut s);
        let actual = bounds(&s);
        assert_eq!(node(&s, id).appearance.effects.len(), 1, "clipped {clipped}: one live effect");
        let moved = [(actual.x0, expected.x0), (actual.y0, expected.y0), (actual.x1, expected.x1), (actual.y1, expected.y1)];
        assert!(moved.iter().all(|(a, b)| (a - b).abs() < 1e-3), "clipped {clipped}: {actual:?}, not {expected:?}");
    }
}

/// Colors sampled from the boundary carry over: as a stain the Symbol Stainer changes when a stain colors the whole
/// symbol, otherwise as the sampled color.
#[test]
fn sampled_colors_carry_over() {
    for art in ["solid", "mesh", "gradient"] {
        let gradient = art == "gradient";
        let mut s = session();
        let (id, boundary, shape) = repeater(&mut s, &json!({"clipped": false}));
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#ff0000"})).unwrap();
        if art == "mesh" {
            s.edit("Mesh", |d, _| {
                let outline = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 8.0));
                let mesh = GradientMesh::for_path(&outline, 1, 1, vectorcraft_color::Color::WHITE, MeshAppearance::Flat, 0.0).unwrap();
                let shape = d.node_mut(shape).unwrap();
                shape.kind = NodeKind::Mesh(mesh);
                shape.appearance = Default::default();
                Ok(())
            })
            .unwrap();
        }
        if gradient {
            s.edit("Gradient", |d, _| {
                let paint = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
                d.node_mut(shape).unwrap().appearance.fill_mut().unwrap().paint = vectorcraft_color::Paint::Gradient(Box::new(paint));
                Ok(())
            })
            .unwrap();
        }
        s.execute("object.repeater.options", &json!({"ids": [id.0], "colorizer": "backdropContent"})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let drawn = pixels(&s);
        let set = convert(&mut s);
        assert!(draw_alike(&pixels(&s), &drawn), "{art}: the copies keep the sampled color");
        let copy = node(&s, set).children().unwrap()[0].clone();
        assert_eq!(copy.extras().repeater_color.is_some(), gradient, "{art}");
        assert_eq!(copy.appearance.fill().is_some(), !gradient, "{art}");
        if !gradient {
            let stain = json!({"tool": "stain", "shift": true, "color": "#0000ff", "points": [[50, 50]], "radius": 100, "intensity": 10});
            assert!(s.execute("symbol.adjust", &stain).unwrap()["count"].as_u64().unwrap() > 0);
            assert!(!draw_alike(&pixels(&s), &drawn), "the Symbol Stainer changes the color of the copies");
        }
    }
}

/// The color of an instance would replace the colors that an inner Repeater samples, so a Repeater that samples colors
/// too is refused, without an undo step. One of the two alone keeps its colors.
#[test]
fn sampled_colors_in_sampled_colors_are_refused() {
    for (inner_samples, outer_samples) in [(true, true), (true, false), (false, true)] {
        let colorizer = |samples: bool| if samples { "backdropContent" } else { "none" };
        let mut s = session();
        let inner = inner_repeater(&mut s, (60.0, 20.0), (4.0, 4.0), &json!({"clipped": false}));
        let boundary = node(&s, inner).children().unwrap().last().unwrap().id;
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#ff0000"})).unwrap();
        s.execute("object.repeater.options", &json!({"ids": [inner.0], "colorizer": colorizer(inner_samples)})).unwrap();
        let outer = repeater_of(&mut s, &[inner], (100.0, 100.0));
        let boundary = node(&s, outer).children().unwrap().last().unwrap().id;
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#00ff00"})).unwrap();
        s.execute("object.repeater.options", &json!({"ids": [outer.0], "colorizer": colorizer(outer_samples)})).unwrap();
        s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
        let drawn = pixels(&s);
        let steps = undo_steps(&s);
        if inner_samples && outer_samples {
            let error = s.execute(CONVERT, &json!({})).unwrap_err().to_string();
            assert!(error.contains("samples colors"), "{error}");
            assert_eq!(undo_steps(&s), steps);
        } else {
            convert(&mut s);
        }
        assert!(draw_alike(&pixels(&s), &drawn), "inner {inner_samples}, outer {outer_samples}");
    }
}

/// A symbol instance that has a stain of its own keeps it, and draws the sampled color over it.
#[test]
fn a_stained_source_keeps_its_stain_under_the_sampled_color() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#ff0000"})).unwrap();
    let dot = rect(&mut s, 0.0, 0.0, 10.0, 8.0);
    s.execute("select.set", &json!({"ids": [dot.0]})).unwrap();
    let source = id_of(&s.execute("symbol.new", &json!({"name": "Dot"})).unwrap());
    s.execute("symbol.adjust", &json!({"tool": "stain", "color": "#0000ff", "points": [[5, 4]], "intensity": 10})).unwrap();
    let stain = node(&s, source).appearance.fill().cloned();
    assert!(stain.is_some(), "the source is stained");
    s.execute("select.set", &json!({"ids": [boundary.0, source.0]})).unwrap();
    s.execute("object.repeater.make", &json!({"clipped": false, "colorizer": "backdropContent"})).unwrap();
    let drawn = pixels(&s);
    let set = convert(&mut s);
    assert!(draw_alike(&pixels(&s), &drawn));
    for copy in node(&s, set).children().unwrap() {
        assert_eq!(copy.appearance.fill().cloned(), stain);
        assert!(copy.extras().repeater_color.is_some());
    }
}

/// A shape without bounds makes no symbol and no instances.
#[test]
fn a_shape_without_bounds_is_left_out() {
    let mut s = session();
    let (id, ..) = repeater(&mut s, &json!({"clipped": false}));
    s.edit("Empty Group", |d, _| {
        let empty = Arc::new(Node::group(d.alloc_id(), vec![]));
        let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("a Repeater") };
        spec.source.insert(0, empty);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let copies = {
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("a Repeater") };
        spec.transforms(Some(doc)).len()
    };
    let set = convert(&mut s);
    assert_eq!(node(&s, set).children().unwrap().len(), copies, "one instance per copy");
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 1);
}

/// The new symbols get a copy of an opacity mask for each object that shares it. Too many of them are an error, and the
/// Repeater stays. A shape without bounds makes no symbol, so its masks do not count.
#[test]
fn a_shape_whose_paths_share_a_large_opacity_mask_is_refused() {
    for (tiles, refused) in [(252, true), (2, false)] {
        let mut s = session();
        let (id, _, shape) = repeater(&mut s, &json!({"clipped": false}));
        s.edit("Shared Mask", |d, _| {
            let members = (0..999).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]))).collect();
            let mask = vectorcraft_doc::OpacityMask::new(Node::group(d.alloc_id(), members), true);
            let tile = d.node(shape).unwrap().clone().with_mask(Some(Box::new(mask.clone())));
            let children = (0..tiles).map(|_| Arc::new(Node { id: d.alloc_id(), ..tile.clone() })).collect();
            *d.node_mut(shape).unwrap() = Node::group(shape, children);
            let empty = Node::group(NodeId(0), vec![]).with_mask(Some(Box::new(mask)));
            let members = (0..252).map(|_| Arc::new(Node { id: d.alloc_id(), ..empty.clone() })).collect();
            let without_bounds = Arc::new(Node::group(d.alloc_id(), members));
            let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("a Repeater") };
            spec.source.insert(0, without_bounds);
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        if !refused {
            convert(&mut s);
            assert_eq!(s.doc().unwrap().doc.symbols.len(), 1);
            continue;
        }
        let (before, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
        let error = s.execute(CONVERT, &json!({})).unwrap_err().to_string();
        assert!(error.contains("opacity mask for these objects would hold too many objects"), "{error}");
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before));
        assert_eq!(undo_steps(&s), steps);
    }
}

/// An opacity mask whose art is a group and `objects` - 1 empty groups in it.
fn mask_of(d: &mut Document, objects: usize) -> OpacityMask {
    let members = (1..objects).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]))).collect();
    OpacityMask::new(Node::group(d.alloc_id(), members), true)
}

/// How many copies Repeater `id` places.
fn placed_copies(s: &Session, id: NodeId) -> usize {
    let NodeKind::Repeat(spec) = &node(s, id).kind else { panic!("a Repeater") };
    spec.transforms(Some(&s.doc().unwrap().doc)).len()
}

/// Converting the selected Repeater fails with an error that contains `message`, and the document and its undo steps stay.
fn refused_without_a_change(s: &mut Session, message: &str) {
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo_steps(s));
    let error = s.execute(CONVERT, &json!({})).unwrap_err().to_string();
    assert!(error.contains(message), "{error}");
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(undo_steps(s), steps);
}

/// Each copy of a nested Repeater has its own copy of the shape's opacity mask in the symbol. The copies after the first
/// hold at most 250,000 objects, over all the shapes that share the mask, also when each Repeater is in an envelope.
#[test]
fn the_mask_copies_of_nested_repeaters_count_together() {
    for (shapes, enveloped) in [(1, false), (2, false), (2, true)] {
        for over in [0, 1] {
            let mut s = session();
            let inner: Vec<NodeId> = (0..shapes).map(|_| inner_repeater(&mut s, (60.0, 20.0), (10.0, 8.0), &json!({"clipped": false}))).collect();
            let copies: usize = inner.iter().map(|id| placed_copies(&s, *id)).sum();
            assert!(copies > 2 * shapes, "{copies} copies in {shapes} Repeaters");
            let masked: Vec<NodeId> = inner.iter().map(|id| node(&s, *id).children().unwrap()[0].id).collect();
            let mut sources = inner;
            if enveloped {
                for id in &mut sources {
                    let warp = json!({"ids": [id.0], "style": "arc", "bend": 50});
                    *id = id_of(&s.execute("object.envelope.makeWithWarp", &warp).unwrap());
                }
            }
            let outer = repeater_of(&mut s, &sources, (100.0, 100.0));
            s.edit("Shared Mask", |d, _| {
                let mask = mask_of(d, 250_000 / (copies - 1) + over);
                for id in &masked {
                    d.node_mut(*id).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
                }
                Ok(())
            })
            .unwrap();
            s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
            if over == 0 {
                convert(&mut s);
                assert_eq!(s.doc().unwrap().doc.symbols.len(), shapes);
            } else {
                refused_without_a_change(&mut s, "opacity mask for these objects would hold too many objects");
            }
        }
    }
}

/// The opacity masks of a nested Repeater that draws no copies are not in the symbol, so they do not count for its limit.
#[test]
fn the_masks_of_a_nested_repeater_without_copies_do_not_count() {
    let mut s = session();
    let inner = inner_repeater(&mut s, (60.0, 20.0), (4.0, 4.0), &json!({"clipped": false}));
    s.execute("object.repeater.options", &json!({"ids": [inner.0], "geometry": "concentric", "radialOptions": {"innerRadius": 75}})).unwrap();
    let tile = rect(&mut s, 0.0, 0.0, 10.0, 8.0);
    s.execute("select.set", &json!({"ids": [inner.0, tile.0]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let outer = repeater_of(&mut s, &[group], (100.0, 100.0));
    let shape = node(&s, inner).children().unwrap()[0].id;
    s.edit("Shared Mask", |d, _| {
        let mask = mask_of(d, 1000);
        let tile = d.node(shape).unwrap().clone().with_mask(Some(Box::new(mask)));
        let children = (0..252).map(|_| Arc::new(Node { id: d.alloc_id(), ..tile.clone() })).collect();
        *d.node_mut(shape).unwrap() = Node::group(shape, children);
        Ok(())
    })
    .unwrap();
    assert_eq!(placed_copies(&s, inner), 0);
    s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
    convert(&mut s);
    let [symbol] = &s.doc().unwrap().doc.symbols[..] else { panic!("one symbol") };
    assert_eq!(symbol.art.count_with_masks(), symbol.art.count(), "no mask is in the symbol");
}

/// Ruler guides in the art of a shared opacity mask count for the limit, because each copy of the mask in the symbol has them.
#[test]
fn guides_in_a_shared_opacity_mask_count() {
    for over in [0, 1] {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 10.0, 8.0);
        let outer = repeater_of(&mut s, &[tile], (100.0, 100.0));
        let shape = node(&s, outer).children().unwrap()[0].id;
        s.edit("Shared Mask", |d, _| {
            let guide = NodeKind::RulerGuide { vertical: true, pos: 2.0, angle: 0.0, artboard: None };
            let guides = (0..999 + over).map(|_| Arc::new(Node::new(d.alloc_id(), guide.clone()))).collect();
            let mask = OpacityMask::new(Node::group(d.alloc_id(), guides), true);
            let tile = d.node(shape).unwrap().clone().with_mask(Some(Box::new(mask)));
            let children = (0..251).map(|_| Arc::new(Node { id: d.alloc_id(), ..tile.clone() })).collect();
            *d.node_mut(shape).unwrap() = Node::group(shape, children);
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
        if over == 0 {
            convert(&mut s);
            assert_eq!(s.doc().unwrap().doc.symbols.len(), 1);
        } else {
            refused_without_a_change(&mut s, "opacity mask for these objects would hold too many objects");
        }
    }
}

/// An unlinked opacity mask of a shape goes with each copy, as it does in the Repeater.
#[test]
fn unlinked_masks_go_with_the_copies() {
    let mut s = session();
    let (id, _, shape) = repeater(&mut s, &json!({"clipped": false}));
    s.execute("paint.setFill", &json!({"ids": [shape.0], "color": "#000000"})).unwrap();
    s.edit("Mask", |d, _| {
        let mut art = d.node(shape).unwrap().clone();
        art.id = d.alloc_id();
        art.appearance.fill_mut().unwrap().paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE);
        art.transform(Affine::scale_non_uniform(0.5, 1.0), false);
        let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
        mask.linked = false;
        d.node_mut(shape).unwrap().extras_mut().mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let drawn = pixels(&s);
    convert(&mut s);
    assert!(draw_alike(&pixels(&s), &drawn));
}

/// The centers of the paths that `n` draws, in paint order, with live art as the art it draws and symbol instances as
/// the art of their symbols.
fn drawn_centers(s: &Session, n: &Node) -> Vec<Point> {
    fn add(s: &Session, n: &Node, to_page: Affine, centers: &mut Vec<Point>) {
        match &n.kind {
            NodeKind::Path { .. } => centers.push(to_page * n.geometric_bounds().unwrap().center()),
            NodeKind::SymbolInstance { symbol, xf } => {
                let symbols = &s.doc().unwrap().doc.symbols;
                let art = &symbols.iter().find(|made| made.name == *symbol).unwrap().art;
                add(s, &vectorcraft_doc::live::expand_deep(art, None), to_page * *xf, centers);
            }
            _ => n.children().into_iter().flatten().for_each(|child| add(s, child, to_page, centers)),
        }
    }
    let mut centers = vec![];
    add(s, &vectorcraft_doc::live::expand_deep(n, None), Affine::IDENTITY, &mut centers);
    centers
}

/// A black rectangle of `shape` in a Repeater with a boundary of `size`, and `options`.
fn inner_repeater(s: &mut Session, size: (f64, f64), shape: (f64, f64), options: &Value) -> NodeId {
    let boundary = rect(s, 0.0, 0.0, size.0, size.1);
    let shape = rect(s, 0.0, 0.0, shape.0, shape.1);
    s.execute("paint.setFill", &json!({"ids": [shape.0], "color": "#000000"})).unwrap();
    let mut params = options.clone();
    params["ids"] = json!([boundary.0, shape.0]);
    params["boundary"] = json!(boundary.0);
    id_of(&s.execute("object.repeater.make", &params).unwrap())
}

/// A Repeater of `shapes` in a boundary of `size`, drawn whole and selected.
fn repeater_of(s: &mut Session, shapes: &[NodeId], size: (f64, f64)) -> NodeId {
    let around = rect(s, 0.0, 0.0, size.0, size.1);
    let ids: Vec<u64> = shapes.iter().map(|id| id.0).chain([around.0]).collect();
    id_of(&s.execute("object.repeater.make", &json!({"ids": ids, "boundary": around.0, "clipped": false})).unwrap())
}

/// A shape that is a Repeater, wider than it is high, draws its copies in its symbol where they were: a turned grid, a
/// round layout, and waves with a gap that a scale to the size of a symbol's art would make shorter than a gap may be.
#[test]
fn a_repeater_in_a_shape_keeps_its_layout_in_its_symbol() {
    let waves = json!({"geometry": "waves", "clipped": false, "pathOptions": {"fixedSegmentGap": true, "gap": 0.15}});
    for (size, shape, options) in [
        ((60.0, 20.0), (4.0, 4.0), json!({"angle": 45})),
        ((60.0, 20.0), (4.0, 4.0), json!({"geometry": "concentric", "clipped": false, "radialOptions": {"gap": 6}})),
        ((4000.0, 20.0), (40.0, 4.0), waves),
    ] {
        let mut s = session();
        let inner = inner_repeater(&mut s, size, shape, &options);
        let outer = repeater_of(&mut s, &[inner], size);
        let expected = drawn_centers(&s, node(&s, outer));
        assert!(expected.len() > 5, "{options}: {} copies", expected.len());
        let set = convert(&mut s);
        let centers = drawn_centers(&s, node(&s, set));
        assert_eq!(centers.len(), expected.len(), "{options}");
        for (at, expected) in centers.iter().zip(&expected) {
            assert!(at.distance(*expected) < 1e-6, "{options}: {at:?} is not at {expected:?}");
        }
    }
}

/// The symbol of a shape that is a Repeater has the size of the art, so its registration point is on the art.
#[test]
fn a_symbol_of_a_repeater_is_placed_by_its_registration_point() {
    let mut s = session();
    let inner = inner_repeater(&mut s, (60.0, 20.0), (4.0, 4.0), &json!({"angle": 45, "clipped": false}));
    repeater_of(&mut s, &[inner], (100.0, 100.0));
    let made = s.execute(CONVERT, &json!({})).unwrap();
    let name = &made["symbols"][0];
    s.execute("symbol.options", &json!({"name": name, "registration": 0})).unwrap();
    let placed = id_of(&s.execute("symbol.place", &json!({"name": name, "x": 30, "y": 40})).unwrap());
    let bounds = node(&s, placed).geometric_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
    assert!(bounds.width() > bounds.height(), "{bounds:?} is wider than it is high");
    assert!(Point::new(bounds.x0, bounds.y0).distance(Point::new(30.0, 40.0)) < 1e-6, "{bounds:?} starts at the registration point");
}

/// A Repeater in the opacity mask of a shape, and one that is a key of a blend, draw in the symbol as they did.
#[test]
fn repeaters_in_masks_and_blends_draw_as_before() {
    for masked in [false, true] {
        let mut s = session();
        let inner = inner_repeater(&mut s, (60.0, 20.0), (4.0, 4.0), &json!({"angle": 45}));
        let other = rect(&mut s, 0.0, 30.0, 60.0, 20.0);
        s.execute("paint.setFill", &json!({"ids": [other.0], "color": "#000000"})).unwrap();
        let shape = if masked {
            s.edit("Mask", |d, _| {
                let mut art = d.node(inner).unwrap().clone();
                d.remove(inner)?;
                art.transform(Affine::translate((0.0, 30.0)), false);
                d.node_mut(other).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
                Ok(())
            })
            .unwrap();
            other
        } else {
            id_of(&s.execute("object.blend.make", &json!({"ids": [inner.0, other.0], "steps": 2})).unwrap())
        };
        repeater_of(&mut s, &[shape], (100.0, 100.0));
        let drawn = pixels(&s);
        convert(&mut s);
        assert!(draw_alike(&pixels(&s), &drawn), "masked {masked}");
    }
}

/// A ring of circles, whose box is larger while it is a Repeat than the box of its copies, draws in the symbol as it did
/// in an envelope, which maps from the box, and in a group with a gradient of its own, which fits the box.
#[test]
fn turned_repeats_in_envelopes_and_painted_groups_draw_as_before() {
    for painted in [false, true] {
        let mut s = session();
        let circle = id_of(&s.execute("shape.ellipse", &json!({"x": 42, "y": 12, "width": 16, "height": 16})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [circle.0], "color": "#000000"})).unwrap();
        let ring = id_of(&s.execute("object.repeat.radial", &json!({"ids": [circle.0], "instances": 5, "radius": 25})).unwrap());
        s.execute("select.set", &json!({"ids": [ring.0]})).unwrap();
        let shape = if painted {
            let group = id_of(&s.execute("object.group", &json!({})).unwrap());
            let gradient = json!({"kind": "linear", "angle": 0, "dither": false, "stops": [
                {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
            ]});
            s.execute("appearance.addFill", &json!({"ids": [group.0], "target": "object"})).unwrap();
            s.execute("appearance.setItem", &json!({"ids": [group.0], "target": "object", "index": 0, "gradient": gradient})).unwrap();
            group
        } else {
            id_of(&s.execute("object.envelope.makeWithWarp", &json!({"ids": [ring.0], "style": "arc", "bend": 50})).unwrap())
        };
        repeater_of(&mut s, &[shape], (100.0, 100.0));
        let drawn = pixels(&s);
        convert(&mut s);
        assert!(draw_alike(&pixels(&s), &drawn), "painted {painted}");
        let art = &s.doc().unwrap().doc.symbols.last().unwrap().art;
        assert!(matches!(art.kind, NodeKind::Group { .. }), "the symbol holds the copies in a group");
    }
}

/// In a symbol being edited, the boundary is not kept, because it would count in the size of the symbol's art.
#[test]
fn no_boundary_is_kept_in_an_edited_symbol() {
    let mut s = session();
    let dot = rect(&mut s, 40.0, 40.0, 6.0, 6.0);
    s.execute("symbol.new", &json!({"name": "Art", "ids": [dot.0]})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Art"})).unwrap();
    let (id, boundary, _) = repeater(&mut s, &json!({"clipped": false}));
    let layer = s.doc().unwrap().doc.parent_of(id);
    assert_eq!(layer, s.doc().unwrap().doc.symbol_edit.as_ref().map(|edit| edit.layer));
    let objects = node(&s, layer.unwrap()).children().unwrap().len();
    let set = convert(&mut s);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.parent_of(set), layer);
    assert!(doc.node(boundary).is_none());
    assert_eq!(node(&s, layer.unwrap()).children().unwrap().len(), objects);
}

/// A Grid Repeat keeps its rows level in a turned copy, and a Radial Repeat its start angle, which one symbol can't draw.
/// So turned copies of them are refused without an undo step. Copies that only move convert.
#[test]
fn grid_and_radial_repeats_in_turned_copies_are_refused() {
    let grid = ("object.repeat.grid", json!({"rows": 1, "cols": 3, "hSpacing": 2, "vSpacing": 2}));
    let radial = ("object.repeat.radial", json!({"instances": 3, "radius": 10}));
    for (command, options, rotation) in [(grid.0, &grid.1, 0), (grid.0, &grid.1, 90), (radial.0, &radial.1, 0), (radial.0, &radial.1, 90)] {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 6.0, 3.0);
        s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#000000"})).unwrap();
        let mut params = options.clone();
        params["ids"] = json!([tile.0]);
        let shape = id_of(&s.execute(command, &params).unwrap());
        let outer = repeater_of(&mut s, &[shape], (100.0, 100.0));
        s.execute("object.repeater.options", &json!({"ids": [outer.0], "copyRotation": rotation})).unwrap();
        s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
        let drawn = pixels(&s);
        let steps = undo_steps(&s);
        if rotation == 0 {
            convert(&mut s);
        } else {
            let error = s.execute(CONVERT, &json!({})).unwrap_err().to_string();
            assert!(error.contains("Grid or Radial Repeat"), "{error}");
            assert_eq!(undo_steps(&s), steps);
        }
        assert!(draw_alike(&pixels(&s), &drawn), "{command}, copies turned by {rotation}");
    }
}

/// The steps between a Repeater and another key fit the page boxes of the keys, which one symbol can't draw in turned
/// copies.
#[test]
fn a_blend_of_a_repeater_in_turned_copies_is_refused() {
    let mut s = session();
    let inner = inner_repeater(&mut s, (20.0, 10.0), (4.0, 4.0), &json!({}));
    let other = rect(&mut s, 30.0, 0.0, 10.0, 10.0);
    let blend = id_of(&s.execute("object.blend.make", &json!({"ids": [inner.0, other.0], "steps": 1})).unwrap());
    let outer = repeater_of(&mut s, &[blend], (100.0, 100.0));
    s.execute("object.repeater.options", &json!({"ids": [outer.0], "copyRotation": 45})).unwrap();
    s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
    let error = s.execute(CONVERT, &json!({})).unwrap_err().to_string();
    assert!(error.contains("a blend of a Repeat"), "{error}");
}

/// Turned copies of a Repeater that was stretched are skewed, which a Repeat in the shape follows only in part.
#[test]
fn a_repeat_in_skewed_copies_is_refused() {
    for aspect in [1.0, 4.0] {
        let mut s = session();
        let inner = inner_repeater(&mut s, (20.0, 10.0), (4.0, 4.0), &json!({"clipped": false}));
        let outer = repeater_of(&mut s, &[inner], (100.0, 100.0));
        s.edit("Skew the Copies", |d, _| {
            let NodeKind::Repeat(spec) = &mut d.node_mut(outer).unwrap().kind else { panic!("a Repeater") };
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            (grid.copy_rotation, grid.backdrop.tone_aspect) = (45.0, aspect);
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
        if aspect == 1.0 {
            convert(&mut s);
        } else {
            let error = s.execute(CONVERT, &json!({})).unwrap_err().to_string();
            assert!(error.contains("stretches or skews"), "{error}");
        }
    }
}

/// A shape that is a Repeater without copies draws nothing, so it makes no symbol.
#[test]
fn a_repeater_without_copies_in_a_shape_is_left_out() {
    let mut s = session();
    let inner = inner_repeater(&mut s, (60.0, 20.0), (4.0, 4.0), &json!({}));
    s.execute("object.repeater.options", &json!({"geometry": "concentric", "radialOptions": {"innerRadius": 75}})).unwrap();
    let tile = rect(&mut s, 0.0, 0.0, 10.0, 8.0);
    repeater_of(&mut s, &[inner, tile], (100.0, 100.0));
    let made = s.execute(CONVERT, &json!({})).unwrap();
    assert_eq!(made["symbols"].as_array().unwrap().len(), 1);
}

/// Shapes without a name become symbols numbered past the names that symbols have.
#[test]
fn unnamed_shapes_are_numbered_past_the_symbols() {
    let mut s = session();
    let first = rect(&mut s, 120.0, 0.0, 5.0, 5.0);
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "New Symbol 3"})).unwrap();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let shapes = [10.0, 11.0, 12.0].map(|width| rect(&mut s, 0.0, 0.0, width, 8.0).0);
    let ids: Vec<u64> = shapes.into_iter().chain([boundary.0]).collect();
    s.execute("object.repeater.make", &json!({"ids": ids, "boundary": boundary.0})).unwrap();
    let made = s.execute(CONVERT, &json!({})).unwrap();
    assert_eq!(made["symbols"], json!(["New Symbol", "New Symbol 2", "New Symbol 4"]));
}

/// A hidden or locked shape gives hidden or locked instances of a symbol whose art is neither, so other instances of it show.
#[test]
fn a_hidden_or_locked_shape_gives_hidden_or_locked_instances() {
    let mut s = session();
    let (id, _, shape) = repeater(&mut s, &json!({"clipped": false}));
    s.edit("Hide and Lock", |d, _| {
        let n = d.node_mut(shape).unwrap();
        (n.visible, n.locked) = (false, true);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let set = convert(&mut s);
    let copy = &node(&s, set).children().unwrap()[0];
    assert_eq!((copy.visible, copy.locked), (false, true));
    let art = &s.doc().unwrap().doc.symbols[0].art;
    assert_eq!((art.visible, art.locked), (true, false));
}

/// A threaded text frame that becomes a symbol leaves its thread.
#[test]
fn threaded_text_leaves_its_thread() {
    let mut s = session();
    let text = json!({"x": 10, "y": 10, "text": "One two three", "area": {"width": 30, "height": 20}});
    let first = id_of(&s.execute("text.create", &text).unwrap());
    let second = rect(&mut s, 60.0, 10.0, 30.0, 20.0);
    s.execute("select.set", &json!({"ids": [first.0, second.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.text_threads.len(), 1);
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let id = id_of(&s.execute("object.repeater.make", &json!({"ids": [first.0, boundary.0], "boundary": boundary.0, "clipped": false})).unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.text_threads.len(), 1, "the frame is still threaded in the Repeater");
    convert(&mut s);
    assert!(s.doc().unwrap().doc.text_threads.is_empty(), "one frame is left, which is no thread");
}

/// A blend, a group or another Repeater that holds the Repeater holds the set in its place, with the bounds it had. The
/// boundary, which reaches past the copies, goes behind that outermost object.
#[test]
fn the_boundary_goes_behind_the_object_that_holds_the_repeater() {
    for (holder, params, size) in
        [("object.blend.make", json!({}), 5.0), ("object.group", json!({}), 5.0), ("object.repeater.make", json!({"clipped": false}), 300.0)]
    {
        let mut s = session();
        let (id, boundary, _) = repeater(&mut s, &json!({"clipped": false}));
        s.execute("object.repeater.options", &json!({"geometry": "concentric", "radialOptions": {"gap": 30}})).unwrap();
        let other = rect(&mut s, 40.0, 40.0, size, size);
        s.execute("select.set", &json!({"ids": [id.0, other.0]})).unwrap();
        let outer = id_of(&s.execute(holder, &params).unwrap());
        let bounds = |s: &Session| node(s, outer).geometric_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
        let (before, parts) = (bounds(&s), node(&s, outer).editing_children().len());
        let ids = s.execute(CONVERT, &json!({"ids": [id.0]})).unwrap()["ids"].clone();
        assert_eq!(ids, json!([id.0]), "{holder}");
        assert_eq!(node(&s, outer).editing_children().len(), parts, "{holder}: the set is one part");
        let after = bounds(&s);
        let moved = [(after.x0, before.x0), (after.y0, before.y0), (after.x1, before.x1), (after.y1, before.y1)];
        assert!(moved.iter().all(|(a, b)| (a - b).abs() < 1e-6), "{holder}: {after:?}, not {before:?}");
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.parent_of(id), Some(outer), "{holder}");
        let (at, kept) = (doc.position(outer).unwrap(), doc.position(boundary).unwrap());
        assert_eq!((kept.0, kept.1 + 1), (at.0, at.1), "{holder}: the boundary is directly behind it");
        assert!(!node(&s, boundary).visible, "{holder}");
    }
}

/// A Template Repeater places its shapes by name, so the set of a named Repeater in one stays under that name and is
/// still drawn.
#[test]
fn a_template_repeater_still_places_a_converted_shape() {
    let mut s = session();
    let (inner, ..) = repeater(&mut s, &json!({"clipped": false}));
    let area = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
    s.edit("Name", |doc, _| {
        for id in [inner, area] {
            doc.node_mut(id).unwrap().name = Some("Tile".into());
        }
        Ok(())
    })
    .unwrap();
    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    let boundary = rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let params = json!({
        "ids": [inner.0, template.0, boundary.0], "boundary": boundary.0,
        "geometry": "template", "templateId": template.0, "clipped": false
    });
    let outer = id_of(&s.execute("object.repeater.make", &params).unwrap());
    let copies = |s: &Session| {
        let NodeKind::Repeat(spec) = &node(s, outer).kind else { panic!("a Repeater") };
        spec.transforms(Some(&s.doc().unwrap().doc)).len()
    };
    let before = copies(&s);
    assert!(before > 0);
    let made = s.execute(CONVERT, &json!({"ids": [inner.0]})).unwrap();
    assert_eq!(made["ids"], json!([inner.0]));
    assert_eq!(copies(&s), before);
    let holder = s.doc().unwrap().doc.parent_of(inner).unwrap();
    assert_eq!(node(&s, holder).name.as_deref(), Some("Tile"));
    assert_eq!(s.doc().unwrap().doc.parent_of(holder), Some(outer));
}

/// Two Repeaters in one group are converted in one step, and both boundaries go behind the group.
#[test]
fn repeaters_in_one_group_are_converted_together() {
    let mut s = session();
    let (first, first_boundary, _) = repeater(&mut s, &json!({"clipped": false}));
    let (second, second_boundary, _) = repeater(&mut s, &json!({"clipped": false}));
    s.execute("select.set", &json!({"ids": [first.0, second.0]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let steps = undo_steps(&s);
    let made = s.execute(CONVERT, &json!({"ids": [first.0, second.0]})).unwrap();
    assert_eq!(made["ids"], json!([first.0, second.0]));
    assert_eq!(made["symbols"].as_array().unwrap().len(), 2);
    assert_eq!(undo_steps(&s), steps + 1);
    let doc = &s.doc().unwrap().doc;
    let at = doc.position(group).unwrap().1;
    let kept = [first_boundary, second_boundary].map(|b| doc.position(b).unwrap());
    assert_eq!(kept.map(|k| (k.0, k.1)), [(doc.parent_of(group), at - 2), (doc.parent_of(group), at - 1)]);
}

/// What the command cannot convert is an error that changes nothing: no target, a target that is no Repeater, a
/// locked or hidden one, one in another, one that draws no copies, alone or after one that does, and the clipping path of a
/// clip group.
#[test]
fn refusals_change_nothing() {
    let refuse = |s: &mut Session, params: Value, why: &str| {
        let (before, steps) = (s.doc().unwrap().doc.clone(), undo_steps(s));
        let error = s.execute(CONVERT, &params).unwrap_err().to_string();
        assert!(error.contains(why), "{params}: {error}");
        assert_eq!(s.doc().unwrap().doc, before, "{params}");
        assert_eq!(undo_steps(s), steps, "{params}");
    };
    let mut s = session();
    let (id, _, shape) = repeater(&mut s, &json!({"clipped": false}));
    refuse(&mut s, json!({"ids": []}), "select a Repeater");
    refuse(&mut s, json!({"ids": [shape.0]}), "is not a Repeater");
    refuse(&mut s, json!({"ids": "all"}), "must be an array");

    let outline = rect(&mut s, 0.0, 0.0, 300.0, 300.0);
    let outer = id_of(&s.execute("object.repeater.make", &json!({"ids": [id.0, outline.0], "boundary": outline.0})).unwrap());
    refuse(&mut s, json!({"ids": [outer.0, id.0]}), "must not contain one another");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.repeater.options", &json!({"geometry": "concentric", "radialOptions": {"innerRadius": 75}})).unwrap();
    refuse(&mut s, json!({"ids": [id.0]}), "draws no copies");
    // The Repeater before it in the list stays a Repeater, and its shape makes no symbol.
    let (first, ..) = repeater(&mut s, &json!({}));
    refuse(&mut s, json!({"ids": [first.0, id.0]}), "draws no copies");

    let set_state = |s: &mut Session, visible: bool, locked: bool| {
        let n = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(first).unwrap();
        (n.visible, n.locked) = (visible, locked);
    };
    for (visible, locked) in [(true, true), (false, false)] {
        set_state(&mut s, visible, locked);
        refuse(&mut s, json!({"ids": [first.0]}), "must be editable");
    }
    set_state(&mut s, true, false);

    let clipped = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    s.edit("Clip", |d, _| {
        let group = d.alloc_id();
        d.wrap(&[first, clipped], |children| Node::new(group, NodeKind::Group { children, clip: true }))?;
        Ok(())
    })
    .unwrap();
    refuse(&mut s, json!({"ids": [first.0]}), "a clipping path can't become a symbol set");
}
