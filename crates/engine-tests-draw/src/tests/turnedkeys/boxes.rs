//! The selection's box and the transforms of whole objects in turned keys: the box, the panels'
//! numbers and a transform with `drawn` go by the art where the canvas draws it.

use craft_geom::{Affine, Rect};
use vectorcraft_doc::OrientedBox;

use super::*;

/// The anchors of path `id` as stored.
fn stored_at(s: &Session, id: NodeId) -> Vec<Point> {
    stored(s, id).path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect()
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}

/// A blend whose last key, a group drawn a quarter turn round (250, 250), holds a 100 pt square,
/// which keeps the key's center in place, and a bar stored at (255, 245)–(285, 255) and drawn at
/// (245, 255)–(255, 285). Returns the group, the square and the bar.
pub(super) fn quarter_turned_group(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let a = rect(s, (50.0, 50.0), (20.0, 20.0));
    let square = rect(s, (250.0, 250.0), (100.0, 100.0));
    let bar = rect(s, (270.0, 250.0), (30.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [square.0, bar.0]})).unwrap());
    blend_round(s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    (key, square, bar)
}

#[track_caller]
fn assert_rect(got: Rect, want: Rect, why: &str) {
    let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() < 1e-6), "{why}: {got:?}, not {want:?}");
}

/// The page rectangle that holds a box that can be turned.
fn on_page(b: OrientedBox) -> Rect {
    b.to_doc().transform_rect_bbox(b.rect)
}

fn map(m: Affine, at: &[Point]) -> Vec<Point> {
    at.iter().map(|p| m * *p).collect()
}

/// The bounding box and the panels' numbers are those of the drawn art for a key alone, an object
/// inside a key, several keys, a key with a plain object, the whole blend, and a key's anchors.
#[test]
fn the_box_of_a_turned_key_is_where_the_canvas_draws_it() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let (_, _, inner) = quarter_turned_group(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    let drawn_bar = Rect::new(240.0, 220.0, 260.0, 280.0);
    let drawn_inner = Rect::new(245.0, 255.0, 255.0, 285.0);
    for (ids, want, why) in [
        (vec![bar], drawn_bar, "a key alone"),
        (vec![inner], drawn_inner, "an object inside a key"),
        (vec![bar, inner], drawn_bar.union(drawn_inner), "several keys"),
        (vec![bar, plain], drawn_bar.union(Rect::new(480.0, 280.0, 520.0, 320.0)), "a key and a plain object"),
        (vec![blend], drawn_bar.union(Rect::new(40.0, 40.0, 60.0, 60.0)), "the whole blend"),
        (vec![blend, bar], drawn_bar.union(Rect::new(40.0, 40.0, 60.0, 60.0)), "the blend and its selected key"),
    ] {
        select(&mut s, &ids);
        assert_rect(on_page(s.shown_box(&ids).unwrap()), want, why);
        assert_rect(s.selection_page_bounds().unwrap(), want, why);
    }
    pick(&mut s, &[(bar, &[1, 2])]);
    assert_rect(s.selection_page_bounds().unwrap(), Rect::new(240.0, 280.0, 260.0, 280.0), "the anchors of the drawn bottom edge");
    select(&mut s, &[blend]);
    s.execute("select.anchors", &json!({"id": bar.0, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [blend, bar]);
    assert_rect(s.selection_page_bounds().unwrap(), Rect::new(40.0, 40.0, 260.0, 280.0), "the blend and its selected key anchors");
    // What automation reads without `drawn` stays the stored place.
    assert_rect(on_page(s.transform_box(&[bar]).unwrap()), Rect::new(220.0, 240.0, 280.0, 260.0), "the stored box");
}

/// Each transform with `drawn` moves a turned key, an object inside one and a plain object by the
/// same transform on the canvas, in one undo step. The keys stay on the line the spine ends with,
/// so their blends turn them as before.
#[test]
fn a_transform_of_turned_keys_is_one_on_the_canvas() {
    let about = |m: Affine| Affine::translate((250.0, 250.0)) * m * Affine::translate((-250.0, -250.0));
    let quarter = Affine::rotate(-std::f64::consts::FRAC_PI_2);
    for (cmd, mut p, m) in [
        ("object.move", json!({"dx": 0, "dy": 9}), Affine::translate((0.0, 9.0))),
        ("object.nudge", json!({"dx": 0, "dy": 1, "interpolate": false}), Affine::translate((0.0, 1.0))),
        ("object.transform", json!({"matrix": [2, 0, 0, 1.2, -250, -50]}), Affine::new([2.0, 0.0, 0.0, 1.2, -250.0, -50.0])),
        ("object.scale", json!({"sx": 200, "sy": 100, "origin": [250, 250]}), about(Affine::scale_non_uniform(2.0, 1.0))),
        ("object.rotate", json!({"angle": 90, "origin": [250, 250]}), about(quarter)),
        ("object.reflect", json!({"axis": "vertical", "origin": [250, 250]}), about(Affine::scale_non_uniform(-1.0, 1.0))),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let (_, _, inner) = quarter_turned_group(&mut s);
        let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        let ids = [bar, inner, plain];
        let (before, at) = (ids.map(|id| stored(&s, id)), ids.map(|id| drawn(&s, id)));
        select(&mut s, &ids);
        let steps = undo_steps(&s);
        p["drawn"] = json!(true);
        s.execute(cmd, &p).unwrap();
        for ((id, at), why) in ids.iter().zip(&at).zip(["the key", "the object inside a key", "the plain object"]) {
            assert_at(&drawn(&s, *id), &map(m, at), &format!("{cmd}, {why}"));
        }
        assert_eq!(undo_steps(&s), steps + 1, "{cmd}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(ids.map(|id| stored(&s, id)), before, "{cmd}: one undo step");
    }
}

/// A key carried off the line its spine ends with lands where it is moved to, and its blend aligns
/// it to the spine again, which follows its keys.
#[test]
fn a_turned_key_moved_across_its_spine_lands_at_the_offset() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    select(&mut s, &[bar]);
    s.execute("object.move", &json!({"dx": 40, "dy": 0, "drawn": true})).unwrap();
    let center = s.selection_page_bounds().unwrap().center();
    assert_at(&[center], &[Point::new(290.0, 250.0)], "the drawn center");
}

/// Without `drawn` a transform is one of the stored coordinates, and a `drawn` that is not a
/// boolean is refused with nothing changed.
#[test]
fn a_transform_without_drawn_goes_by_the_stored_place() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    select(&mut s, &[bar]);
    let (before, at) = (stored(&s, bar), stored_at(&s, bar));
    for (cmd, p) in [
        ("object.move", json!({"dx": 5, "dy": 0})),
        ("object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0]})),
        ("object.setBounds", json!({"x": 5})),
        ("object.scale", json!({"sx": 50})),
        ("object.rotate", json!({"angle": 10})),
        ("object.reflect", json!({})),
        ("object.shear", json!({"angle": 10})),
        ("object.nudge", json!({"dx": 1, "dy": 0})),
        ("object.distort", json!({"corners": [[0, 0], [90, 0], [100, 100], [0, 100]]})),
    ] {
        let mut p = p;
        p["drawn"] = json!("yes");
        let why = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(why.contains("`drawn` must be true or false"), "{cmd}: {why}");
    }
    assert_eq!(stored(&s, bar), before);
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 12, 0]})).unwrap();
    assert_at(&stored_at(&s, bar), &map(Affine::translate((12.0, 0.0)), &at), "the stored anchors");
}

/// `object.setLength` with `drawn` scales an object inside a turned key about a point of the canvas,
/// also the copy it makes there.
#[test]
fn set_length_scales_an_object_in_a_turned_key_as_it_is_drawn() {
    for copy in [false, true] {
        let mut s = session();
        let (_, _, bar) = quarter_turned_group(&mut s);
        select(&mut s, &[bar]);
        let corner = Point::new(245.0, 255.0);
        let double = Affine::translate(corner.to_vec2()) * Affine::scale(2.0) * Affine::translate(-corner.to_vec2());
        let (before, want) = (drawn(&s, bar), map(double, &drawn(&s, bar)));
        let params = json!({"length": 160, "origin": [corner.x, corner.y], "drawn": true, "copy": copy});
        let reply = s.execute("object.setLength", &params).unwrap();
        let scaled = NodeId(reply["ids"][0].as_u64().unwrap());
        assert_eq!(scaled != bar, copy);
        assert_at(&drawn(&s, scaled), &want, "scaled about its drawn corner");
        if copy {
            assert_at(&drawn(&s, bar), &before, "the original stays");
        }
    }
}

/// Set Length checks the corrected placement of a turned key or its copy against the canvas edge.
#[test]
fn set_length_holds_a_turned_key_near_the_canvas_edge() {
    for copy in [false, true] {
        let mut s = session();
        let limit = s.doc().unwrap().doc.coord_limit();
        let x = limit - 70.0;
        let a = rect(&mut s, (x - 200.0, 50.0), (20.0, 20.0));
        let bar = rect(&mut s, (x, 250.0), (60.0, 20.0));
        blend_round(&mut s, (a, Point::new(x - 200.0, 50.0)), (bar, Point::new(x, 250.0)), &[Point::new(x, 50.0)]);
        select(&mut s, &[bar]);
        // Doubling about this pivot moves the center 100 pt down on the canvas. In the key's
        // original frame the move is 100 pt right, which takes the uncorrected bar past the limit.
        let params = json!({"length": 320, "origin": [x, 150], "drawn": true, "copy": copy});
        let reply = s.execute("object.setLength", &params).unwrap();
        let scaled = NodeId(reply["ids"][0].as_u64().unwrap());
        assert_eq!(scaled != bar, copy);
        assert!((reply["length"].as_f64().unwrap() - 320.0).abs() < 1e-6);
        let bounds = stored(&s, scaled).geometric_bounds().unwrap();
        assert_rect(bounds, Rect::new(x - 60.0, 330.0, x + 60.0, 370.0), "the corrected key");
    }
}

/// `object.setBounds` with `drawn` gives the selection the drawn size and place it asks for.
#[test]
fn set_bounds_sizes_a_turned_key_as_it_is_drawn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let (_, _, inner) = quarter_turned_group(&mut s);
    for (ids, p, want) in [
        (vec![bar], json!({"width": 50, "reference": 4}), Rect::new(225.0, 220.0, 275.0, 280.0)),
        (vec![inner], json!({"x": 260, "y": 250, "reference": 0}), Rect::new(260.0, 250.0, 270.0, 280.0)),
        (vec![bar, inner], json!({"height": 130, "reference": 4}), Rect::new(240.0, 187.5, 260.0, 317.5)),
    ] {
        select(&mut s, &ids);
        let steps = undo_steps(&s);
        let mut p = p;
        (p["basis"], p["drawn"]) = (json!("page"), json!(true));
        s.execute("object.setBounds", &p).unwrap();
        assert_rect(s.selection_page_bounds().unwrap(), want, &p.to_string());
        assert_eq!(undo_steps(&s), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Transform Again repeats a transform on the canvas as one, after a command and after a drag, and
/// on a plain object too.
#[test]
fn transform_again_repeats_a_transform_of_a_turned_key_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let (at, plain_at) = (drawn(&s, bar), drawn(&s, plain));
    // 1.5 times as wide about x = 250, on the canvas, and 20 pt down.
    let wider = |by: f64, dy: f64| Affine::new([by, 0.0, 0.0, 1.0, 250.0 * (1.0 - by), dy]);
    let p = json!({"matrix": [1.5, 0, 0, 1, -125, 20], "drawn": true});
    select(&mut s, &[bar]);
    s.execute("object.transform", &p).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, bar), &map(wider(2.25, 40.0), &at), "after a command");
    s.begin_interaction("Scale").unwrap();
    s.preview("object.transform", &p).unwrap();
    s.commit_interaction().unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, bar), &map(wider(5.0625, 80.0), &at), "after a drag");
    select(&mut s, &[plain]);
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, plain), &map(wider(1.5, 20.0), &plain_at), "the plain object");
}

/// A copy of an object inside a turned key lands at the offset on the canvas, and the original stays.
#[test]
fn a_copy_of_an_object_inside_a_turned_key_lands_at_the_offset() {
    let mut s = session();
    let (_, _, bar) = quarter_turned_group(&mut s);
    let at = drawn(&s, bar);
    select(&mut s, &[bar]);
    let steps = undo_steps(&s);
    s.execute("object.move", &json!({"dx": 15, "dy": 0, "copy": true, "drawn": true})).unwrap();
    let copy = s.doc().unwrap().selection.objects[0];
    assert_ne!(copy, bar);
    assert_at(&drawn(&s, copy), &map(Affine::translate((15.0, 0.0)), &at), "the copy");
    assert_at(&drawn(&s, bar), &at, "the original");
    assert_eq!(undo_steps(&s), steps + 1);
}

/// Free Distort puts the corners of the drawn box of a turned key where they are sent.
#[test]
fn a_distort_of_a_turned_key_takes_its_drawn_corners() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    select(&mut s, &[bar]);
    let steps = undo_steps(&s);
    // The drawn box (240, 220)–(260, 280) with its top corners 5 pt farther out.
    s.execute("object.distort", &json!({"corners": [[235, 220], [265, 220], [260, 280], [240, 280]], "drawn": true})).unwrap();
    let want = [Point::new(265.0, 220.0), Point::new(260.0, 280.0), Point::new(240.0, 280.0), Point::new(235.0, 220.0)];
    assert_at(&drawn(&s, bar), &want, "the drawn corners");
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn drawn_distort_applies_a_small_move_to_unturned_art() {
    let mut s = session();
    let plain = rect(&mut s, (50.0, 50.0), (100.0, 100.0));
    select(&mut s, &[plain]);
    let before = stored_at(&s, plain);
    let steps = undo_steps(&s);
    let d = 5e-8;
    let params = json!({"from": [0, 0, 100, 100], "corners": [[d, 0], [100.0 + d, 0], [100.0 + d, 100], [d, 100]], "drawn": true});
    s.execute("object.distort", &params).unwrap();
    let after = stored_at(&s, plain);
    assert_eq!(before.len(), 4);
    assert_eq!(after.len(), 4);
    assert!(after.iter().zip(before).all(|(after, before)| (after.x - before.x - d).abs() < 1e-10));
    assert_eq!(undo_steps(&s), steps + 1);
}

/// Area type inside a turned key, resized on the canvas: the frame changes as it is drawn, and the
/// pattern tiles of the frame's fill take the same transform.
#[test]
fn area_type_in_a_turned_key_resizes_its_frame_and_tiles_on_the_canvas() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let square = rect(&mut s, (250.0, 250.0), (200.0, 200.0));
    let area = json!({"x": 220, "y": 240, "size": 12, "area": {"width": 60, "height": 20}, "text": "Hi"});
    let text = id_of(&s.execute("text.create", &area).unwrap());
    let key = id_of(&s.execute("object.group", &json!({"ids": [square.0, text.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let tiled = |xf| Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf }, Paint::None, 0.0)));
    s.edit("Fill", |d, _| {
        if let Some(NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) {
            t.type_path_paint = tiled(Affine::IDENTITY);
        }
        Ok(())
    })
    .unwrap();
    select(&mut s, &[text]);
    let wide = Affine::new([2.0, 0.0, 0.0, 1.0, -250.0, 0.0]);
    let p = json!({"matrix": [2, 0, 0, 1, -250, 0], "typeAreas": true, "patterns": true, "drawn": true});
    s.execute("object.transform", &p).unwrap();
    let NodeKind::Text(t) = stored(&s, text).kind else { panic!("the type") };
    assert_eq!(t.type_path_paint, tiled(wide), "the tiles");
    let shown = drawn_object(&s.doc().unwrap().doc, text).unwrap().type_path_shape().unwrap().geometric_bounds().unwrap();
    assert_rect(shown, Rect::new(230.0, 220.0, 270.0, 280.0), "the drawn frame");
}

/// The pattern tiles of a linked opacity mask's art take the transform on the canvas, with the
/// tiles of the art it masks: in a turned key, and with Transform Patterns alone on a plain object.
#[test]
fn mask_tiles_in_a_turned_key_take_the_transform_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let tiled = |xf| vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf }, Paint::None, 0.0);
    s.edit("Mask", |d, _| {
        for id in [bar, plain] {
            let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 800.0, 600.0)), tiled(Affine::IDENTITY));
            if let Some(n) = d.node_mut(id) {
                n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            }
        }
        Ok(())
    })
    .unwrap();
    let scale = Affine::new([1.5, 0.0, 0.0, 1.5, -125.0, -125.0]);
    let mask_tiles = |s: &Session, id| stored(s, id).extras().mask.as_ref().unwrap().art.appearance.items.clone();
    for (id, p) in [
        (bar, json!({"matrix": [1.5, 0, 0, 1.5, -125, -125], "patterns": true, "drawn": true})),
        (plain, json!({"matrix": [1.5, 0, 0, 1.5, -125, -125], "patterns": true, "objects": false})),
    ] {
        select(&mut s, &[id]);
        s.execute("object.transform", &p).unwrap();
        assert_eq!(mask_tiles(&s, id), tiled(scale).items.clone(), "{p}");
    }
}

#[test]
fn tiles_follow_the_snap_of_a_drawn_move() {
    for mixed in [false, true] {
        let mut s = session();
        let (_, _, bar) = quarter_turned_group(&mut s);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = doc.node_mut(bar).unwrap();
        n.appearance.set_fill(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY });
        // The bar's centered 1 pt stroke puts its edges on half points, off the whole points it is
        // made at. The command snaps both axes now, so each move below snaps only the axis it changes.
        s.execute("object.setPixelAligned", &json!({"ids": [bar.0]})).unwrap();
        let before = drawn(&s, bar)[0];
        let plain = if mixed {
            let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
            pick(&mut s, &[(plain, &[0])]);
            s.doc_mut().unwrap().selection.add(bar);
            Some((plain, stored_at(&s, plain)))
        } else {
            select(&mut s, &[bar]);
            None
        };
        let params = json!({"matrix": [1, 0, 0, 1, 0, 3.25], "patterns": true, "drawn": true, "anchors": mixed});
        for (cmd, params, requested) in [("object.transform", params, 3.25), ("object.transformAgain", json!({}), 6.5)] {
            let previous = drawn(&s, bar)[0];
            s.execute(cmd, &params).unwrap();
            let after = drawn(&s, bar)[0];
            let step = after - previous;
            assert!(step.x.abs() < 1e-6 && step.y > 0.0, "{cmd}: {step:?}");
            let moved = after - before;
            assert!((moved.y - requested).abs() > 1e-6, "{moved:?}");
            assert!((step.y - 3.0).abs() < 1e-6, "{cmd}: a move of 3.25 snaps to 3: {step:?}");
            let n = stored(&s, bar);
            let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("not a pattern") };
            assert_at(&[xf * Point::ZERO], &[moved.to_point()], "the tiles follow the snapped art");
            if let Some((id, original)) = &plain {
                let actual = stored_at(&s, *id);
                assert_at(&actual[..1], &[original[0] + craft_geom::Vec2::new(0.0, requested)], "the selected anchor");
                assert_eq!(&actual[1..], &original[1..], "unselected anchors stay put");
            }
        }
    }
}

/// Mark Size Reference takes the size of the box the canvas draws around the keys of a blend, not
/// of the keys where they are stored.
#[test]
fn a_size_reference_is_the_drawn_size_of_a_blend_s_keys() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let ids = [bar, plain];
    select(&mut s, &ids);
    let (drawn, stored) = (s.shown_box(&ids).unwrap().rect, s.transform_box(&ids).unwrap().rect);
    assert!((drawn.width() - stored.width()).abs() > 1.0, "{drawn:?} and {stored:?}");
    let marked = s.execute("select.markSizeReference", &json!({})).unwrap();
    let [width, height] = ["width", "height"].map(|k| marked[k].as_f64().unwrap());
    assert!((width - drawn.width()).abs() < 1e-6 && (height - drawn.height()).abs() < 1e-6, "{marked}, not {drawn:?}");
}

/// Reset Bounding Box squares a turned key's box where the canvas draws it, and Rotate Bounding Box
/// turns it to and by angles on the canvas; a box already there adds no undo step.
#[test]
fn bounding_box_commands_turn_a_turned_key_s_box_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    select(&mut s, &[bar]);
    let shown_angle = |s: &Session| s.shown_box(&[bar]).unwrap().angle;
    let near = |a: f64, want: f64| craft_geom::normalize_deg(a - want).abs() < 1e-6;
    assert!(!near(shown_angle(&s), 0.0), "the stored square box is drawn turned: {}", shown_angle(&s));
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    assert!(near(shown_angle(&s), 0.0), "squared on the canvas: {}", shown_angle(&s));
    assert_rect(on_page(s.shown_box(&[bar]).unwrap()), Rect::new(240.0, 220.0, 260.0, 280.0), "the drawn box");
    let steps = undo_steps(&s);
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 0);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.rotateBoundingBox", &json!({"angle": 30, "absolute": true})).unwrap();
    assert!(near(shown_angle(&s), 30.0), "turned to 30° on the canvas: {}", shown_angle(&s));
    let r = s.execute("object.rotateBoundingBox", &json!({"angle": 10})).unwrap();
    assert!(near(shown_angle(&s), 40.0) && near(r["angle"].as_f64().unwrap(), 40.0), "turned by 10° on the canvas: {r}");
}

/// `selectionRotation` is the angle of the selection's box: that of a blend selected with its key,
/// whose own angle differs, and 0 with anchors selected. A key alone counts at its stored angle.
#[test]
fn the_selection_rotation_of_a_blend_with_its_key_is_the_blend_s() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    select(&mut s, &[bar]);
    s.execute("object.rotateBoundingBox", &json!({"angle": 15})).unwrap();
    select(&mut s, &[blend]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let rotation = |s: &mut Session| s.execute("document.inspect", &json!({})).unwrap()["selectionRotation"].as_f64().unwrap();
    let near = |a: f64, want: f64| craft_geom::normalize_deg(a - want).abs() < 1e-6;
    for (ids, want, why) in [(vec![bar], 45.0, "the key alone"), (vec![blend, bar], 30.0, "the blend and its key")] {
        select(&mut s, &ids);
        let got = rotation(&mut s);
        assert!(near(got, want), "{why}: {got}");
    }
    let boxed = s.shown_box(&[blend, bar]).unwrap().angle;
    assert!(near(boxed, 30.0), "the box of the blend and its key: {boxed}");
    select(&mut s, &[blend]);
    s.execute("select.anchors", &json!({"id": bar.0, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    assert_eq!(rotation(&mut s), 0.0, "the box around anchors is square to the page");
}

/// Reset Bounding Box on a whole blend squares the box of a key it turns where the canvas draws it.
#[test]
fn reset_bounding_box_on_a_whole_blend_squares_a_turned_key_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    select(&mut s, &[blend]);
    let changed = s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"].as_u64().unwrap();
    assert!(changed >= 1, "the key's box is reset: {changed}");
    let angle = s.shown_box(&[bar]).unwrap().angle;
    assert!(craft_geom::normalize_deg(angle).abs() < 1e-6, "the key's box is square on the canvas: {angle}");
}

/// A pattern-only nudge moves the tiles of a linked opacity mask's art when nothing else has a
/// pattern, in one undo step.
#[test]
fn a_pattern_only_nudge_moves_the_tiles_of_a_linked_mask() {
    let mut s = session();
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let tiled = |xf| vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf }, Paint::None, 0.0);
    s.edit("Mask", |d, _| {
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 800.0, 600.0)), tiled(Affine::IDENTITY));
        if let Some(n) = d.node_mut(plain) {
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        }
        Ok(())
    })
    .unwrap();
    select(&mut s, &[plain]);
    let steps = undo_steps(&s);
    s.execute("object.nudge", &json!({"dx": 1, "objects": false, "patterns": true})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert_ne!(stored(&s, plain).extras().mask.as_ref().unwrap().art.appearance.items, tiled(Affine::IDENTITY).items, "the mask's tiles moved");
}

/// The corners of the drawn box of a whole blend, or of a key, are where its art already stands, for
/// the selection and for `ids` while the whole blend is selected. A blend needs no `drawn` for it.
#[test]
fn a_distort_to_the_drawn_box_changes_nothing() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    let (whole, key) = (json!([[40, 40], [260, 40], [260, 280], [40, 280]]), json!([[240, 220], [260, 220], [260, 280], [240, 280]]));
    for (selected, p) in [
        (blend, json!({"corners": whole, "drawn": true})),
        (blend, json!({"corners": whole})),
        (bar, json!({"corners": key, "drawn": true})),
        (blend, json!({"corners": key, "drawn": true, "ids": [bar.0]})),
    ] {
        select(&mut s, &[selected]);
        let (before, steps) = (stored(&s, blend), undo_steps(&s));
        s.execute("object.distort", &p).unwrap();
        assert_eq!((stored(&s, blend), undo_steps(&s)), (before, steps), "{p}");
    }
}

/// A blend is mapped about the center of the art its keys draw. A quarter turn about the 20 pt
/// square of a symbol instance swings art that lies away from the symbol's origin to another place.
#[test]
fn a_distort_of_a_blend_of_instances_is_about_the_art_its_turned_keys_draw() {
    let mut s = session();
    let keys = [Point::new(50.0, 50.0), Point::new(250.0, 250.0)];
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let square = craft_geom::shapes::rectangle(Rect::new(200.0, 300.0, 300.0, 340.0));
    let art = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: std::sync::Arc::new(art) });
    let layer = d.layers[0].id;
    let [first, last] = keys.map(|at| {
        let xf = Affine::translate(at.to_vec2());
        let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf });
        let id = n.id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        id
    });
    let blend = blend_round(&mut s, (first, keys[0]), (last, keys[1]), &[Point::new(250.0, 50.0)]);
    let place = |s: &Session| match stored(s, last).kind {
        NodeKind::SymbolInstance { xf, .. } => xf,
        kind => panic!("{kind:?} is not an instance"),
    };
    let doc = s.doc().unwrap().doc.clone();
    let center = |n: &Node| n.geometric_bounds_with(&doc.symbol_boxes()).unwrap().center();
    let drawn_center = center(&drawn_object(&doc, blend).unwrap());
    assert!(drawn_center.distance(center(&stored(&s, blend))) > 100.0, "the turn moves the art");

    // A perspective warp of a 200 × 80 box around that center. The center goes to where the
    // diagonals of the corners cross.
    let corner = drawn_center - craft_geom::Vec2::new(100.0, 40.0);
    let at = |x: f64, y: f64| [corner.x + x, corner.y + y];
    let p = json!({
        "ids": [blend.0],
        "from": [corner.x, corner.y, corner.x + 200.0, corner.y + 80.0],
        "corners": [at(0.0, 0.0), at(200.0, 20.0), at(180.0, 90.0), at(10.0, 80.0)],
    });
    let (before, steps) = (place(&s), undo_steps(&s));
    s.execute("object.distort", &p).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let map = place(&s) * before.inverse();
    let want = corner + craft_geom::Vec2::new(3160.0 / 31.0, 1580.0 / 31.0);
    assert!((map * drawn_center).distance(want) < 1e-6, "{:?}, not {want:?}", map * drawn_center);
}

/// A Reflect drag that draws its axis outlines a turned key where the canvas draws it: the key as it
/// was while the drag moves it, and with Real-time Drawing off the key as the release leaves it.
#[test]
fn a_reflect_drag_outlines_a_turned_key_where_it_is_drawn() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let around = |at: &[Point]| at.iter().fold(Rect::from_points(at[0], at[0]), |b, p| b.union_pt(*p));
    for live in [true, false] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        select(&mut s, &[bar]);
        let before = around(&drawn(&s, bar));
        s.execute("prefs.set", &json!({"values": {"reflectDragDrawsAxis": true, "realTimeDrawing": live}})).unwrap();
        s.select_tool("reflect", v).unwrap();
        for (kind, y) in [(PointerKind::Down, 50.0), (PointerKind::Drag, 20.0)] {
            s.pointer(&PointerEvent::new(kind, 400.0, y), v).unwrap();
        }
        // The other solid paths are the ring of the target on the pressed point.
        let boxes: Vec<Rect> = s
            .overlays(v)
            .iter()
            .flat_map(|o| match o {
                Overlay::Outlines { paths, .. } => paths.iter().map(craft_geom::Shape::bounding_box).collect(),
                Overlay::Path { path, color, .. } if *color == vectorcraft_tools::draw2::FEEDBACK => vec![craft_geom::Shape::bounding_box(path)],
                _ => vec![],
            })
            .collect();
        assert_eq!(boxes.len(), 1, "live: {live}, {boxes:?}");
        s.pointer(&PointerEvent::new(PointerKind::Up, 400.0, 20.0), v).unwrap();
        let after = around(&drawn(&s, bar));
        assert!(after.x0 > 400.0, "the key is on the other side: {after:?}");
        assert_rect(boxes[0], if live { before } else { after }, &format!("live: {live}"));
    }
}

#[test]
fn a_reflect_drag_outlines_a_selected_blend_once_when_its_turned_key_is_also_selected() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    for live in [true, false] {
        let outlines = |with_key| {
            let mut s = session();
            let bar = quarter_turned_bar(&mut s);
            let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
            let ids = [blend, bar];
            let ids = if with_key { &ids[..] } else { &ids[..1] };
            select(&mut s, ids);
            assert_eq!(s.doc().unwrap().selection.objects.as_slice(), ids);
            s.prefs.reflect_drag_draws_axis = true;
            s.prefs.real_time_drawing = live;
            s.select_tool("reflect", v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Down, 400.0, 50.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 400.0, 20.0), v).unwrap();
            s.overlays(v)
                .into_iter()
                .flat_map(|o| match o {
                    Overlay::Outlines { paths, .. } if live => paths.iter().map(craft_geom::Shape::bounding_box).collect(),
                    Overlay::Path { path, color, .. } if !live && color == vectorcraft_tools::draw2::FEEDBACK => {
                        vec![craft_geom::Shape::bounding_box(&path)]
                    }
                    _ => vec![],
                })
                .collect::<Vec<_>>()
        };
        let blend_only = outlines(false);
        assert!(!blend_only.is_empty(), "live: {live}");
        assert_eq!(outlines(true), blend_only, "live: {live}");
    }
}

#[test]
fn replaying_a_distort_preserves_inferred_box_rounding() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let blend = s.doc().unwrap().doc.parent_of(bar).unwrap();
    let shift = 5e-8;
    for (id, [x0, y0, x1, y1]) in [(bar, [240., 220., 260., 280.]), (blend, [40., 40., 260., 280.])] {
        select(&mut s, &[id]);
        let (before, steps) = (stored(&s, blend), undo_steps(&s));
        let mut params = json!({"corners": [[x0 + shift, y0], [x1 + shift, y0], [x1 + shift, y1], [x0 + shift, y1]], "drawn": true});
        s.execute("object.distort", &params).unwrap();
        assert_eq!((stored(&s, blend), undo_steps(&s)), (before.clone(), steps));
        params["resolvedFrom"] = json!([x0, y0, x1, y1]);
        s.replay("object.distort", &params).unwrap();
        assert_eq!((stored(&s, blend), undo_steps(&s)), (before, steps));
    }
}
