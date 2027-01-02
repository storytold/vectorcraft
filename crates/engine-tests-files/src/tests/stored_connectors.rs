//! Smart Connectors in the art of patterns, opacity masks, brushes and graph designs: the copies made
//! when that art is stored, edited, recolored or placed stay attached to the copies of their objects.

use std::sync::Arc;

use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::{add_pattern, pattern_paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, OpacityMask, PatternDef};

use super::placed_connectors::{anchors, attached, close, connect, linked_nodes, moved_right, square};
use crate::Session;
use crate::tests_links::{Folder, save, session};

/// `art` is two squares and a connector from the first to the second.
pub(super) fn assert_joined(art: &[Arc<Node>]) {
    let [a, b, wire] = art else { panic!("two squares and a connector: {art:?}") };
    let connector = wire.extras().connector.expect("a connector");
    assert_eq!([connector.start, connector.end].map(|end| end.map(|end| end.object)), [Some(a.id), Some(b.id)]);
}

/// Pattern "Joints" of `s`, whose tile is two squares and an elbow connector between them.
pub(super) fn add_joints(s: &mut Session) {
    s.edit("Pattern", |d, _| {
        let tile = linked_nodes(d);
        add_pattern(d, PatternDef::new("Joints", tile));
        Ok(())
    })
    .unwrap();
}

/// Two squares of `s` and an elbow connector between them.
pub(super) fn linked_objects(s: &mut Session) -> [NodeId; 3] {
    let (a, b) = (square(s, 40.0, 40.0), square(s, 240.0, 180.0));
    [a, b, connect(s, a, b, "elbow")]
}

/// The connector in the art of `root` starts at a square that takes its end along.
pub(super) fn assert_follows(s: &mut Session, root: NodeId) {
    let (wire, [start, _]) = attached(s, root);
    let before = anchors(s, wire);
    moved_right(s, start, 5.0);
    let after = anchors(s, wire);
    assert!((after[0].x - before[0].x - 5.0).abs() < 1e-6, "{before:?} {after:?}");
    assert!(close(after[after.len() - 1], before[before.len() - 1]), "{before:?} {after:?}");
}

#[test]
fn a_connector_in_pattern_art_stays_attached_when_the_pattern_is_edited_and_placed() {
    let mut s = session();
    add_joints(&mut s);
    let placed = s.execute("pattern.placeArt", &json!({"name": "Joints"})).unwrap();
    assert_follows(&mut s, NodeId(placed["id"].as_u64().unwrap()));

    s.execute("object.pattern.edit", &json!({"name": "Joints"})).unwrap();
    let layer = s.doc().unwrap().doc.pattern_edit.as_ref().unwrap().layer;
    assert_follows(&mut s, layer);
    s.execute("object.pattern.saveCopy", &json!({"name": "Copied"})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();

    let ids = linked_objects(&mut s);
    s.execute("object.pattern.make", &json!({"ids": ids, "name": "Made", "edit": false})).unwrap();
    for name in ["Joints", "Copied", "Made"] {
        assert_joined(&s.doc().unwrap().doc.pattern(name).unwrap().art);
    }
}

#[test]
fn a_connector_in_a_recolored_pattern_stays_attached() {
    let mut s = session();
    add_joints(&mut s);
    let filled = square(&mut s, 10.0, 10.0);
    s.edit("Fill", |d, _| {
        d.node_mut(filled).unwrap().appearance = Appearance::basic(pattern_paint("Joints"), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [filled]})).unwrap();
    s.execute("edit.colors.invert", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let Paint::Pattern { pattern, .. } = doc.node(filled).unwrap().appearance.fill_paint() else { panic!("a pattern fill") };
    assert_ne!(pattern, "Joints");
    assert_joined(&doc.pattern(&pattern).unwrap().art);
}

/// The first leg of the connector `wire`, which has four corners, slants by 30°.
pub(super) fn assert_slanted(s: &Session, wire: NodeId) {
    let legs = anchors(s, wire);
    assert_eq!(legs.len(), 4, "{legs:?}");
    let first = legs[1] - legs[0];
    assert!(((first.y / first.x).abs() - 30f64.to_radians().tan()).abs() < 1e-6, "{legs:?}");
}

/// The connector in tile art that was turned as a whole keeps the slant of its legs when the pattern
/// is placed or opened for editing.
#[test]
fn a_connector_in_turned_pattern_art_keeps_its_drawn_route() {
    let mut s = session();
    s.edit("Pattern", |d, _| {
        let art = linked_nodes(d);
        let mut tile = Node::group(d.alloc_id(), art);
        tile.transform(craft_geom::rotate_deg(30.0), false);
        add_pattern(d, PatternDef::new("Turned", vec![Arc::new(tile)]));
        Ok(())
    })
    .unwrap();
    let placed = s.execute("pattern.placeArt", &json!({"name": "Turned"})).unwrap();
    let (wire, _) = attached(&s, NodeId(placed["id"].as_u64().unwrap()));
    assert_slanted(&s, wire);
    s.execute("object.pattern.edit", &json!({"name": "Turned"})).unwrap();
    let layer = s.doc().unwrap().doc.pattern_edit.as_ref().unwrap().layer;
    let (wire, _) = attached(&s, layer);
    assert_slanted(&s, wire);
}

/// Opening a pattern for editing and leaving it as it is keeps its tile the same, so the pattern of a library is
/// still found in the document.
#[test]
fn a_turned_connector_is_stored_as_it_was_after_an_edit_that_changes_nothing() {
    let mut s = session();
    s.edit("Pattern", |d, _| {
        let art = linked_nodes(d);
        let mut tile = Node::group(d.alloc_id(), art);
        tile.transform(craft_geom::rotate_deg(30.0), false);
        add_pattern(d, PatternDef::new("Turned", vec![Arc::new(tile)]));
        Ok(())
    })
    .unwrap();
    let kept = |s: &Session| {
        let art = &s.doc().unwrap().doc.pattern("Turned").unwrap().art;
        let mut kept = vec![];
        art[0].walk(&mut |n| kept.extend(n.extras().connector.map(|c| c.keep_copied_route)));
        kept
    };
    assert_eq!(kept(&s), [false]);
    s.execute("object.pattern.edit", &json!({"name": "Turned"})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    assert_eq!(kept(&s), [false]);
}

/// Placing a file again shares its brush, and a brush drawn the same whose line is attached to
/// nothing is not shared.
#[test]
fn placed_brushes_are_shared_only_with_the_same_attachments() {
    let dir = Folder::new("placed-connector-brushes");
    let file = |name: &str, joined: bool| {
        let path = dir.file(name);
        let mut s = session();
        let ids = linked_objects(&mut s);
        if !joined {
            s.edit("Detach", |d, _| {
                d.node_mut(ids[2]).unwrap().extras_mut().connector = None;
                Ok(())
            })
            .unwrap();
        }
        s.execute("brush.new", &json!({"type": "scatter", "name": "Scattered", "ids": ids})).unwrap();
        s.execute("brush.apply", &json!({"name": "Scattered", "ids": [ids[0]]})).unwrap();
        save(&mut s, &path);
        path
    };
    let (joined, loose) = (file("joined.vectorcraft", true), file("loose.vectorcraft", false));
    let mut s = session();
    let mut count = |path: &str| {
        s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
        vectorcraft_brush::library(&s.doc().unwrap().doc).iter().filter(|b| b.name.starts_with("Scattered")).count()
    };
    assert_eq!([count(&joined), count(&joined), count(&loose)], [1, 1, 2]);
}

/// The connector in the mask of a turned object keeps the slant of its legs when the mask is edited
/// or released, until a square it is attached to moves.
#[test]
fn a_connector_in_a_turned_opacity_mask_keeps_its_drawn_route() {
    for command in ["transparency.editOpacityMask", "transparency.releaseOpacityMask"] {
        let mut s = session();
        let masked = square(&mut s, 0.0, 0.0);
        s.edit("Mask", |d, _| {
            let art = linked_nodes(d);
            let art = Node::group(d.alloc_id(), art);
            d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        s.execute("object.rotate", &json!({"ids": [masked], "angle": 30})).unwrap();
        s.execute(command, &json!({"id": masked})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let layer = doc.mask_edit.map_or(doc.layers[0].id, |edit| edit.layer);
        let (wire, [start, _]) = attached(&s, layer);
        assert_slanted(&s, wire);
        moved_right(&mut s, start, 10.0);
        let after = anchors(&s, wire);
        assert!((after[1].y - after[0].y).abs() < 1e-6, "{command}: {after:?}");
    }
}

/// Both tiles of the pattern brush are made of the same art, whose connector is attached in each tile
/// that is placed.
#[test]
fn connectors_in_placed_brush_art_are_attached_in_each_tile() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    let art = s.execute("brush.selectionArt", &json!({"ids": ids})).unwrap()["art"].clone();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Scattered", "ids": ids})).unwrap();
    s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "params": {"side": art, "start": art}})).unwrap();
    let mut place = |name: &str| NodeId(s.execute("brush.placeArt", &json!({"name": name})).unwrap()["id"].as_u64().unwrap());
    let (scattered, tiled) = (place("Scattered"), place("Tiled"));
    let tiles: Vec<NodeId> = s.doc().unwrap().doc.node(tiled).unwrap().children().unwrap().iter().map(|tile| tile.id).collect();
    assert_eq!(tiles.len(), 2);
    for root in [scattered, tiles[0], tiles[1]] {
        assert_follows(&mut s, root);
    }
}

/// A connector in the art of a pattern brush is attached in the placed tile, also when the tile has a frame of its
/// own and when the object it starts at has the ID 0.
#[test]
fn a_connector_in_a_placed_brush_tile_is_attached_beside_a_frame_and_to_any_id() {
    for (what, framed, zero) in [("a tile with a frame", true, false), ("an object with the ID 0", false, true), ("both", true, true)] {
        let mut s = session();
        let mut nodes = linked_nodes(&mut Document::new(400.0, 300.0));
        if zero {
            Arc::make_mut(&mut nodes[0]).id = NodeId(0);
            let mut extras = Arc::make_mut(&mut nodes[2]).extras_mut();
            let start = extras.connector.as_mut().and_then(|connector| connector.start.as_mut());
            start.expect("an attached start").object = NodeId(0);
        }
        let mut params = json!({"side": vectorcraft_brush::art_json(Node::group(NodeId(90), nodes))});
        if framed {
            params["side_frame"] = json!(craft_geom::Rect::new(-10.0, -10.0, 90.0, 90.0));
        }
        s.execute("brush.new", &json!({"type": "pattern", "name": "Linked", "params": params})).unwrap();
        let placed = s.execute("brush.placeArt", &json!({"name": "Linked"})).unwrap()["id"].as_u64().unwrap();
        let tiles: Vec<NodeId> = s.doc().unwrap().doc.node(NodeId(placed)).unwrap().children().unwrap().iter().map(|tile| tile.id).collect();
        let [tile] = tiles[..] else { panic!("{what}: one tile: {tiles:?}") };
        assert_follows(&mut s, tile);
    }
}

#[test]
fn a_connector_in_a_graph_design_stays_attached_when_it_is_pasted_and_added_from_a_library() {
    let mut s = session();
    let ids = linked_objects(&mut s);
    s.execute("graph.design", &json!({"new": "Links", "ids": ids})).unwrap();
    let pasted = s.execute("graph.design", &json!({"paste": "Links"})).unwrap();
    assert_follows(&mut s, NodeId(pasted["id"].as_u64().unwrap()));

    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    let mut target = session();
    let data = json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Links.vectorcraft"});
    let library = target.execute("swatch.library.load", &data).unwrap()["library"].clone();
    target.execute("graph.design", &json!({"library": library, "add": "Links"})).unwrap();
    for s in [&s, &target] {
        let designs = &s.doc().unwrap().doc.graph_designs;
        assert_eq!(designs.len(), 1);
        assert_joined(designs[0].art.children().unwrap());
    }
}
