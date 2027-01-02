//! Smart Connectors in copies that commands make of art: pasted, stepped, duplicated and expanded art
//! keeps each connector attached to the objects copied with it.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, Point};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::connector::Route;
use vectorcraft_doc::pattern::{add_pattern, pattern_paint};
use vectorcraft_doc::{Appearance, Effect, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol};

use super::placed_connectors::{anchors, attached, close, connect, connectors, linked_nodes, moved_right, square};
use super::stored_connectors::{add_joints, assert_follows, assert_joined, assert_slanted, linked_objects};
use crate::Session;
use crate::tests_links::session;

fn node_ids(list: &serde_json::Value) -> Vec<NodeId> {
    list.as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect()
}

fn ids_of(reply: &serde_json::Value) -> Vec<NodeId> {
    node_ids(&reply["ids"])
}

/// `copies` are two squares and the connector between them, in that order for each copy.
fn assert_copies_joined(s: &Session, copies: &[NodeId]) {
    let doc = &s.doc().unwrap().doc;
    for copy in copies.chunks(3) {
        let art: Vec<Arc<Node>> = copy.iter().map(|id| Arc::new(doc.node(*id).unwrap().clone())).collect();
        assert_joined(&art);
    }
}

/// The attachments of the connectors in the art of `root`, whose squares are upright and whose
/// connectors go from a right port to a left one. Each attached end is at its port.
fn attachments(s: &Session, root: NodeId) -> Vec<[Option<NodeId>; 2]> {
    let doc = &s.doc().unwrap().doc;
    let side = |id: NodeId, right: bool| {
        let bounds = doc.node(id).expect("the object at an attached end").geometric_bounds().unwrap();
        Point::new(if right { bounds.x1 } else { bounds.x0 }, bounds.center().y)
    };
    let mut found = vec![];
    for (wire, connector) in connectors(s, root) {
        let ends = [connector.start, connector.end].map(|end| end.map(|end| end.object));
        let line = anchors(s, wire);
        for (id, end, right) in [(ends[0], line[0], true), (ends[1], line[line.len() - 1], false)] {
            if let Some(id) = id {
                assert!(close(side(id, right), end), "{wire:?} is attached to {id:?} away from its port: {line:?}");
            }
        }
        found.push(ends);
    }
    found
}

/// `found` has more than one connector, each attached to two objects that no other one is attached to.
fn assert_each_has_its_own(found: &[[Option<NodeId>; 2]]) {
    assert!(found.len() > 1, "{found:?}");
    let ends: HashSet<NodeId> = found.iter().flatten().map(|end| end.expect("an attached end")).collect();
    assert_eq!(ends.len(), found.len() * 2, "{found:?}");
}

#[test]
fn pasted_connectors_are_attached_to_the_objects_pasted_with_them() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    s.execute("artboard.new", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    for (command, copies) in [("edit.paste", 1), ("edit.pasteInFront", 1), ("edit.pasteOnAllArtboards", 2)] {
        let pasted = ids_of(&s.execute(command, &json!({})).unwrap());
        assert_eq!(pasted.len(), copies * 3, "{command}");
        assert_copies_joined(&s, &pasted);
        assert!(pasted.iter().all(|id| !ids.contains(id)), "{command}");
    }
}

/// A copied connector without one of its squares has that end loose.
#[test]
fn a_pasted_connector_is_loose_where_its_object_was_not_copied() {
    let mut s = session();
    let [a, _, wire] = linked_objects(&mut s);
    s.execute("select.set", &json!({"ids": [a, wire]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let pasted = ids_of(&s.execute("edit.paste", &json!({})).unwrap());
    let [start, copy] = pasted[..] else { panic!("a square and a connector: {pasted:?}") };
    let connector = s.doc().unwrap().doc.node(copy).unwrap().extras().connector.unwrap();
    assert_eq!([connector.start, connector.end].map(|end| end.map(|end| end.object)), [Some(start), None]);
}

#[test]
fn rows_copied_in_the_layers_panel_keep_their_connector_attached() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    let layer = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    let copies = ids_of(&s.execute("layer.move", &json!({"ids": ids, "target": layer, "copy": true})).unwrap());
    assert_eq!(copies.len(), 3);
    assert!(copies.iter().all(|id| !ids.contains(id)));
    assert_copies_joined(&s, &copies);
}

#[test]
fn stepped_and_replaced_copies_keep_their_connector_attached() {
    let mut s = session();
    let place = square(&mut s, 400.0, 400.0);
    let ids = linked_objects(&mut s);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let cells = ids_of(&s.execute("object.stepAndRepeat", &json!({"columns": 2, "rows": 2, "gap": 10})).unwrap());
    assert_eq!(cells.len(), 4);
    for cell in &cells {
        assert_follows(&mut s, *cell);
    }

    // The top cell takes the place of the square. A move selects the object it moves.
    s.execute("select.set", &json!({"ids": cells})).unwrap();
    let top = s.doc().unwrap().selection.in_paint_order(&s.doc().unwrap().doc).last().copied().unwrap();
    s.execute("select.set", &json!({"ids": [place, top]})).unwrap();
    let replaced = ids_of(&s.execute("addon.arrange.replace", &json!({})).unwrap());
    assert_eq!(replaced.len(), 1);
    assert_follows(&mut s, replaced[0]);
}

#[test]
fn each_stepped_connector_stays_attached_to_its_cut_on_the_cut_layer() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let repeated = s.execute("object.stepAndRepeat", &json!({"rows": 2, "columns": 2, "gap": 20, "cutId": ids[0], "cutLayer": "Cuts"})).unwrap();
    let cells = ids_of(&repeated);
    let cuts = node_ids(&repeated["cutIds"]);
    assert_eq!(cells.len(), 4);
    assert_eq!(cuts.len(), cells.len());
    assert_eq!(cuts[0], ids[0]);
    let doc = &s.doc().unwrap().doc;
    let cut_layer = doc.parent_of(cuts[0]).unwrap();
    assert_ne!(doc.parent_of(cells[0]), Some(cut_layer));
    for (cell, cut) in cells.into_iter().zip(cuts) {
        assert_eq!(doc.parent_of(cut), Some(cut_layer));
        let found = attachments(&s, cell);
        let [[start, Some(end)]] = found[..] else { panic!("one connector with its end attached: {found:?}") };
        assert_eq!(start, Some(cut));
        assert_eq!(doc.parent_of(end), Some(cell));
    }
}

#[test]
fn replacement_scaled_to_bounds_keeps_the_curved_connector_handles() {
    let mut s = session();
    let target = square(&mut s, 310.0, 230.0);
    let a = square(&mut s, 40.0, 40.0);
    let b = square(&mut s, 240.0, 100.0);
    let wire = connect(&mut s, a, b, "curved");
    s.execute("select.set", &json!({"ids": [a, b, wire]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [target.0, group]})).unwrap();
    let replaced = ids_of(&s.execute("addon.arrange.replace", &json!({"fit": "bounds"})).unwrap());
    assert_eq!(replaced.len(), 1);
    square(&mut s, 5.0, 5.0);

    let (copy, ends) = attached(&s, replaced[0]);
    assert!(!ends.contains(&a) && !ends.contains(&b));
    let doc = &s.doc().unwrap().doc;
    let copied = doc.node(copy).unwrap();
    assert_eq!(copied.extras().connector.unwrap().route, Route::Curved);
    let before = &doc.node(wire).unwrap().path_data().unwrap().subpaths[0].anchors;
    let after = &copied.path_data().unwrap().subpaths[0].anchors;
    let (before, after) = (before.to_vec(), after.to_vec());
    let ([a, b], [c, d]) = (before.as_slice(), after.as_slice()) else { panic!("two curved paths: {before:?}, {after:?}") };
    let sx = (d.p.x - c.p.x) / (b.p.x - a.p.x);
    let sy = (d.p.y - c.p.y) / (b.p.y - a.p.y);
    assert!((sx - sy).abs() > 1e-6, "different horizontal and vertical scales");
    for (was, now, end) in [(a.h_out - a.p, c.h_out, c.p), (b.h_in - b.p, d.h_in, d.p)] {
        assert!(close(now, Point::new(end.x + sx * was.x, end.y + sy * was.y)), "{before:?}, {after:?}");
    }
}

/// Puts a copy of two squares and their connector in the place of `target` → the copy. The squares are pixel-aligned
/// and the connector is not. The move of the copy is no whole number of points, so the squares snap.
fn replaced_on_the_pixel_grid(s: &mut Session, target: NodeId, [a, b, wire]: [NodeId; 3]) -> NodeId {
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b, wire]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [target, group]})).unwrap();
    let replaced = ids_of(&s.execute("addon.arrange.replace", &json!({})).unwrap());
    assert_eq!(replaced.len(), 1);
    replaced[0]
}

/// A connector whose stroke has a fitted gradient swatch follows squares that snap to the pixel grid, and its
/// gradient fits it there and after a square moves.
#[test]
fn a_replacement_that_snaps_to_the_pixel_grid_keeps_the_gradient_of_its_connector_fitted() {
    let mut s = session();
    let target = square(&mut s, 440.4, 310.4);
    let linked = linked_objects(&mut s);
    let glow = json!({"kind": "radial", "start": [0, 0], "end": [50, 0], "aspect": 50,
        "stops": [{"offset": 0, "color": "#3080ff"}, {"offset": 1, "color": "#ffffff"}]});
    s.execute("swatch.new", &json!({"name": "Glow", "gradient": glow})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [linked[2]], "swatch": "Glow"})).unwrap();
    let copy = replaced_on_the_pixel_grid(&mut s, target, linked);
    let (wire, [start, _]) = attached(&s, copy);

    // The distances of the gradient's center and radius from those that fit the stroke, and the middle of the path.
    let off = |s: &Session| {
        let n = s.doc().unwrap().doc.node(wire).unwrap();
        let bounds = n.geometric_bounds().unwrap();
        let Paint::Gradient(g) = n.appearance.stroke_paint() else { panic!("a gradient stroke") };
        assert_eq!(g.swatch.as_deref(), Some("Glow"));
        let geom = g.geom.expect("a placed gradient");
        let radius = (bounds.width().max(bounds.height()) + n.appearance.stroke_width()) / 2.0;
        (geom.start.distance(bounds.center()), (geom.length() - radius).abs(), bounds.center())
    };
    let (center, radius, before) = off(&s);
    assert!(center < 1e-6 && radius < 1e-6, "after the snap: {center} and {radius}");
    moved_right(&mut s, start, 5.0);
    let (center, radius, after) = off(&s);
    assert!((after.x - before.x - 2.5).abs() < 1e-6, "the connector follows the square: {before:?}, {after:?}");
    assert!(center < 1e-6 && radius < 1e-6, "after the move: {center} and {radius}");
}

#[test]
fn a_replacement_that_snaps_to_the_pixel_grid_keeps_its_connector_attached() {
    let mut s = session();
    let target = square(&mut s, 440.4, 310.4);
    let [a, b, wire] = linked_objects(&mut s);
    let copy = replaced_on_the_pixel_grid(&mut s, target, [a, b, wire]);

    let found = attachments(&s, copy);
    let [[Some(start), Some(end)]] = found[..] else { panic!("one connector with both ends attached: {found:?}") };
    let doc = &s.doc().unwrap().doc;
    for (copy, original) in [(start, a), (end, b)] {
        let left = |id: NodeId| doc.node(id).unwrap().geometric_bounds().unwrap().x0;
        let moved = left(copy) - left(original);
        assert!((moved - moved.round()).abs() < 1e-6, "{copy:?} moved {moved} and is on the pixel grid");
    }
}

#[test]
fn object_expand_keeps_each_grid_connector_attached_to_its_own_squares() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    let repeat = s.execute("object.repeat.grid", &json!({"ids": ids, "rows": 2, "cols": 2})).unwrap();
    let repeat = NodeId(repeat["id"].as_u64().unwrap());
    s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})).unwrap();
    let found = attachments(&s, repeat);
    assert_eq!(found.len(), 4);
    assert_each_has_its_own(&found);
}

/// Release to Layers (Build): the connector is attached in the top layer, which keeps the objects, and
/// in the layer below it, which holds copies of them.
#[test]
fn built_layers_keep_the_connector_in_each_attached() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    square(&mut s, 0.0, 300.0);
    let layer = s.doc().unwrap().doc.layers[0].id;
    let layers = ids_of(&s.execute("layer.releaseToLayers", &json!({"id": layer, "build": true})).unwrap());
    assert_eq!(layers.len(), 4);
    let (_, copied) = attached(&s, layers[2]);
    assert!(!ids.contains(&copied[0]) && !ids.contains(&copied[1]), "{copied:?}");
    let (_, kept) = attached(&s, layers[3]);
    assert_eq!(kept, [ids[0], ids[1]]);
}

#[test]
fn the_connector_in_each_tile_of_an_expanded_pattern_fill_is_attached_in_that_tile() {
    let mut s = session();
    add_joints(&mut s);
    let filled = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap();
    let filled = NodeId(filled["id"].as_u64().unwrap());
    s.edit("Fill", |d, _| {
        d.node_mut(filled).unwrap().appearance = Appearance::basic(pattern_paint("Joints"), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [filled]})).unwrap();
    s.execute("object.expand", &json!({"fill": true, "stroke": false})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    assert_each_has_its_own(&attachments(&s, layer));
}

#[test]
fn an_unevenly_scaled_pattern_tile_connects_to_the_baked_squares_fill_paths() {
    let mut s = session();
    let filled = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 240})).unwrap();
    let filled = NodeId(filled["id"].as_u64().unwrap());
    s.edit("Fill", |d, sel| {
        let mut tile = linked_nodes(d);
        for square in &mut tile[..2] {
            Arc::make_mut(square).appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 4.0).into();
        }
        // The unpainted connector keeps its path while the squares' strokes become outlines.
        Arc::make_mut(&mut tile[2]).appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        add_pattern(d, PatternDef::new("Joints", tile));
        let fill = Paint::Pattern { pattern: "Joints".into(), xf: Affine::scale_non_uniform(2.0, 1.0) };
        d.node_mut(filled).unwrap().appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        sel.set([filled]);
        Ok(())
    })
    .unwrap();
    s.execute("object.expand", &json!({"fill": true, "stroke": false})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let found = attachments(&s, doc.layers[0].id);
    assert_each_has_its_own(&found);
    for id in found.into_iter().flatten().flatten() {
        let group = doc.node(doc.parent_of(id).unwrap()).unwrap();
        assert_eq!(group.children().unwrap().len(), 2, "the square has a fill path and a stroke outline");
    }
}

#[test]
fn the_connector_in_each_copy_of_expanded_brush_art_is_attached_in_that_copy() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Scattered", "ids": ids})).unwrap();
    let line = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 600, "height": 600})).unwrap()["id"].clone();
    s.execute("brush.apply", &json!({"name": "Scattered", "ids": [line]})).unwrap();
    let expanded = ids_of(&s.execute("object.expandBrush", &json!({"ids": [line]})).unwrap());
    assert_eq!(expanded.len(), 1);
    assert_each_has_its_own(&attachments(&s, expanded[0]));
}

/// Outline Stroke of a scatter brush on art that effects make into separate objects: a path and a compound
/// shape under a Transform effect that scales strokes, and a path whose Rasterize image is copied.
#[test]
fn outlined_brush_art_stays_attached_where_effects_make_separate_objects() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let halved = || effect("distort.transform", json!({"scaleH": 50, "scaleV": 50, "strokes": true}));
    let image = effect("rasterize", json!({"background": "white", "addAround": 20, "useDocumentResolution": false, "resolution": 72}));
    let copied = effect("distort.transform", json!({"moveH": 700, "copies": 1}));
    for (compound, effects) in [(false, vec![halved()]), (true, vec![halved()]), (false, vec![image, copied])] {
        let mut s = session();
        let ids = linked_objects(&mut s);
        s.execute("brush.new", &json!({"type": "scatter", "name": "Scattered", "ids": ids})).unwrap();
        let line = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 600, "height": 600})).unwrap();
        let mut brushed = NodeId(line["id"].as_u64().unwrap());
        s.execute("brush.apply", &json!({"name": "Scattered", "ids": [brushed]})).unwrap();
        let look = s.doc().unwrap().doc.node(brushed).unwrap().appearance.clone();
        if compound {
            let inside = square(&mut s, 100.0, 100.0);
            s.execute("select.set", &json!({"ids": [brushed, inside]})).unwrap();
            let shape = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
            brushed = NodeId(shape["id"].as_u64().unwrap());
        }
        s.edit("Effects", |d, sel| {
            let node = d.node_mut(brushed).unwrap();
            node.appearance = look;
            node.appearance.effects = effects;
            sel.set([brushed]);
            Ok(())
        })
        .unwrap();
        s.execute("object.path.outlineStroke", &json!({})).unwrap();
        let open = s.doc().unwrap();
        let outlined = open.selection.in_paint_order(&open.doc);
        assert_eq!(outlined.len(), 1, "compound {compound}");
        assert_each_has_its_own(&attachments(&s, outlined[0]));
    }
}

/// The columns and the markers of a graph are copies of a design: each has its connector attached.
#[test]
fn the_connector_in_each_copy_of_a_graph_design_is_attached_in_that_copy() {
    for (kind, command) in [("column", "graph.column"), ("line", "graph.marker")] {
        let mut s = session();
        let ids = linked_objects(&mut s);
        s.execute("graph.design", &json!({"new": "Links", "ids": ids})).unwrap();
        let data = json!({"type": kind, "x": 100, "y": 100, "width": 300, "height": 200, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4"});
        let graph = NodeId(s.execute("graph.create", &data).unwrap()["id"].as_u64().unwrap());
        s.execute(command, &json!({"id": graph, "seriesIndexes": [0], "design": "Links"})).unwrap();
        assert_each_has_its_own(&attachments(&s, graph));
    }
}

/// Expand of an envelope that bends the squares away from the ends of their connector leaves both ends
/// attached to nothing.
#[test]
fn a_connector_bent_off_its_ports_is_loose_after_the_envelope_is_expanded() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 40})).unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let found = attachments(&s, NodeId(envelope["id"].as_u64().unwrap()));
    assert_eq!(found, [[None, None]]);
}

/// Expand Appearance of two turned instances of one symbol: each connector is attached to the squares
/// of its own instance and keeps the slant of its legs, and the symbol keeps its art.
#[test]
fn expanded_instances_of_one_symbol_each_have_their_own_attached_connector() {
    let mut s = session();
    s.edit("Symbol", |d, sel| {
        let art = linked_nodes(d);
        let art = Arc::new(Node::group(d.alloc_id(), art));
        d.symbols.push(Symbol { name: "Joined".into(), art, dynamic: false });
        let layer = d.layers[0].id;
        let mut placed = vec![];
        for x in [100.0, 250.0] {
            let xf = craft_geom::Affine::translate((x, 100.0)) * craft_geom::rotate_deg(30.0);
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Joined".into(), xf });
            instance.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
            // On the object: an effect of the fill would move the squares away from the connector, which has no fill.
            instance.appearance.effects.push(moved);
            placed.push(d.insert(Some(layer), 0, instance)?);
        }
        sel.set(placed);
        Ok(())
    })
    .unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let symbol = Arc::clone(&doc.symbols[0].art);
    assert_joined(symbol.children().unwrap());
    let roots: Vec<NodeId> = doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(roots.len(), 2);
    let mut squares: HashSet<NodeId> = symbol.children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(squares.len(), 3);
    for root in roots {
        let (wire, ends) = attached(&s, root);
        assert_slanted(&s, wire);
        squares.extend(ends);
    }
    assert_eq!(squares.len(), 7, "the instances and the symbol share no square: {squares:?}");
}

/// The connector in a pattern's opacity-mask art is attached to the squares of each tile's own mask.
#[test]
fn the_connector_in_the_mask_of_each_expanded_tile_is_attached_in_that_mask() {
    let mut s = session();
    let filled = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap();
    let filled = NodeId(filled["id"].as_u64().unwrap());
    s.edit("Fill", |d, sel| {
        let mut art = linked_nodes(d);
        let mask = Node::group(d.alloc_id(), linked_nodes(d));
        Arc::make_mut(&mut art[0]).extras_mut().mask =
            Some(Box::new(OpacityMask { art: Arc::new(mask), clip: true, invert: false, disabled: false, linked: true }));
        art.truncate(1);
        add_pattern(d, PatternDef::new("Masked", art));
        d.node_mut(filled).unwrap().appearance = Appearance::basic(pattern_paint("Masked"), Paint::None, 0.0).into();
        sel.set([filled]);
        Ok(())
    })
    .unwrap();
    s.execute("object.expand", &json!({"fill": true, "stroke": false})).unwrap();
    let mut masks = vec![];
    s.doc().unwrap().doc.layers[0].walk(&mut |n| masks.extend(n.extras().mask.as_ref().map(|mask| Arc::clone(&mask.art))));
    assert!(masks.len() > 1, "a mask in each tile");
    for mask in &masks {
        assert_joined(mask.children().unwrap());
    }
}

/// Between two matching groups, the connector in a step is attached to the squares of that step.
#[test]
fn a_connector_between_two_matching_keys_is_attached_in_the_step() {
    let mut s = session();
    let first = linked_objects(&mut s);
    let (a, b) = (square(&mut s, 40.0, 340.0), square(&mut s, 240.0, 480.0));
    let second = [a, b, connect(&mut s, a, b, "elbow")];
    let keys = [first, second].map(|ids| {
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("object.group", &json!({})).unwrap()["id"].clone()
    });
    s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap();
    let expanded = ids_of(&s.execute("object.blend.expand", &json!({})).unwrap());
    assert_eq!(expanded.len(), 1);
    let found = attachments(&s, expanded[0]);
    assert_eq!(found.len(), 3, "one in each key and one in the step: {found:?}");
    assert_each_has_its_own(&found);
}

/// A blend between a clip group and a plain group copies the plain group into the step. Each
/// connector stays attached to the squares in its own group.
#[test]
fn expanded_blend_connectors_attach_to_the_squares_in_their_own_step_or_key() {
    let object_only = json!({"object": true, "fill": false, "stroke": false});
    for (command, params) in [("object.blend.expand", json!({})), ("object.expand", object_only)] {
        let mut s = session();
        let clipped = [square(&mut s, 0.0, 400.0), square(&mut s, 10.0, 410.0)];
        s.execute("select.set", &json!({"ids": clipped})).unwrap();
        let clip = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].clone();
        let ids = linked_objects(&mut s);
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let key = s.execute("object.group", &json!({})).unwrap()["id"].clone();
        let blend = s.execute("object.blend.make", &json!({"ids": [clip, key], "steps": 1})).unwrap();
        let blend = NodeId(blend["id"].as_u64().unwrap());
        s.execute(command, &params).unwrap();

        let doc = &s.doc().unwrap().doc;
        let children = doc.node(blend).unwrap().children().unwrap();
        let [_, step, key] = children.as_slice() else { panic!("two keys and one step: {children:?}") };
        let found = attachments(&s, blend);
        assert_eq!(found.len(), 2, "one connector in the step and one in the key: {found:?}");
        assert_each_has_its_own(&found);
        let (_, ends) = attached(&s, step.id);
        assert_eq!(ends.map(|id| doc.parent_of(id)), [Some(step.id); 2]);
        assert_eq!(ends.map(|id| doc.node(id).unwrap().path_data().is_some()), [true; 2]);
        assert_eq!(attached(&s, key.id).1, [ids[0], ids[1]]);
    }
}
