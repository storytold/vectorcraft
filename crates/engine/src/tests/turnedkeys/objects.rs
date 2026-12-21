//! Align, Distribute Objects, Distribute Spacing and Push Together of whole objects in turned keys:
//! the objects are measured and moved where the canvas draws them.

use vectorcraft_color::Color;
use vectorcraft_doc::Appearance;

use super::*;

/// Runs `command` on the selection and asserts that each object of `moves` is drawn moved by its
/// offset, as one undo step that gives every object back as it was stored.
#[track_caller]
fn check(s: &mut Session, command: &str, params: &Value, moves: &[(NodeId, (f64, f64))]) {
    let before: Vec<(Vec<Point>, Node)> = moves.iter().map(|(id, _)| (drawn(s, *id), stored(s, *id))).collect();
    let steps = undo_steps(s);
    s.execute(command, params).unwrap();
    for ((id, by), (at, _)) in moves.iter().zip(&before) {
        assert_at(&drawn(s, *id), &with_moved(at, &[0, 1, 2, 3], *by), &format!("{command} {params}: object {}", id.0));
    }
    assert_eq!(undo_steps(s), steps + 1, "{command} {params}: undo steps");
    s.execute("edit.undo", &json!({})).unwrap();
    for ((id, _), (_, n)) in moves.iter().zip(&before) {
        assert_eq!(stored(s, *id), *n, "{command} {params}: object {} after undo", id.0);
    }
}

fn select(s: &mut Session, ids: &[NodeId], key: Option<NodeId>) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    if let Some(key) = key {
        s.execute("select.key", &json!({"id": key.0})).unwrap();
    }
}

/// Gives path `id` a white fill and a black stroke of `width`.
fn stroke(s: &mut Session, id: NodeId, width: f64) {
    let paint = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), width);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().appearance = paint.into();
}

/// A key drawn turned a quarter turn about (250, 250) that holds a square of 100 and a small one,
/// stored around (270, 250) and drawn around (250, 270). Returns the two squares.
fn squares_in_a_turned_key(s: &mut Session) -> (NodeId, NodeId) {
    let a = rect(s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(s, (250.0, 250.0), (100.0, 100.0));
    let small = rect(s, (270.0, 250.0), (10.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap());
    blend_round(s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    (large, small)
}

/// A turned key and an object outside the blend align to each other, to either as the key object and
/// to the artboard by the drawn edges of the key, with and without its stroke.
#[test]
fn align_lines_up_a_turned_key_where_it_is_drawn() {
    // Drawn, the bar spans 240 to 260 by 220 to 280, and its stroke 10 pt more on each side.
    for preview in [false, true] {
        let reach = if preview { 10.0 } else { 0.0 };
        for (params, key, bar_by, plain_by) in [
            (json!({"vertical": "top"}), None, (0.0, 0.0), (0.0, -60.0 - reach)),
            (json!({"vertical": "bottom", "to": "selection"}), None, (0.0, 40.0 - reach), (0.0, 0.0)),
            (json!({"horizontal": "left"}), Some(0), (0.0, 0.0), (-240.0 - reach, 0.0)),
            (json!({"vertical": "outsideTop", "to": "key"}), Some(0), (0.0, 0.0), (0.0, -100.0 - reach)),
            (json!({"vertical": "bottom"}), Some(1), (0.0, 40.0 - reach), (0.0, 0.0)),
            (json!({"vertical": "bottom", "to": "artboard"}), None, (0.0, 320.0 - reach), (0.0, 280.0)),
        ] {
            let mut s = session();
            s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
            let bar = quarter_turned_bar(&mut s);
            let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
            stroke(&mut s, bar, 20.0);
            stroke(&mut s, plain, 0.0);
            select(&mut s, &[bar, plain], key.map(|i: usize| [bar, plain][i]));
            check(&mut s, "object.align", &params, &[(bar, bar_by), (plain, plain_by)]);
        }
    }
}

/// An object inside a turned key aligns by where it is drawn, by its box or its optical center, and
/// the rest of the key stays in place.
#[test]
fn align_moves_an_object_inside_a_turned_key_on_the_canvas() {
    for (params, optical, by) in [
        (json!({"vertical": "center"}), false, (0.0, 20.0)),
        (json!({"vertical": "center"}), true, (0.0, 20.0)),
        (json!({"horizontal": "left", "vertical": "top"}), false, (-15.0, 5.0)),
    ] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "alignOpticalCenters", "value": optical})).unwrap();
        let (large, small) = squares_in_a_turned_key(&mut s);
        let plain = rect(&mut s, (250.0, 290.0), (40.0, 40.0));
        select(&mut s, &[small, plain], Some(plain));
        check(&mut s, "object.align", &params, &[(small, by), (large, (0.0, 0.0)), (plain, (0.0, 0.0))]);
    }
}

/// A key that its blend does not turn aligns and distributes as an object outside a blend does.
#[test]
fn a_key_that_is_not_turned_aligns_by_its_stored_place() {
    for (command, params, by) in [
        ("object.align", json!({"vertical": "bottom"}), 60.0),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": 10}), 10.0),
        ("object.pushTogether", json!({"axis": "vertical", "bounds": "geometric"}), 20.0),
    ] {
        let mut s = session();
        let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
        let bar = rect(&mut s, (250.0, 250.0), (60.0, 20.0));
        s.execute("object.blend.make", &json!({"ids": [a.0, bar.0], "steps": 1})).unwrap();
        let plain = rect(&mut s, (250.0, 300.0), (40.0, 40.0));
        select(&mut s, &[bar, plain], Some(plain));
        let mut want = stored(&s, bar);
        want.transform(craft_geom::Affine::translate((0.0, by)), false);
        s.execute(command, &params).unwrap();
        assert_eq!(stored(&s, bar), want, "{command}");
    }
}

/// Both Distribute commands space a turned key with objects outside the blend by its drawn edges:
/// evenly, across the artboard, and from a key object.
#[test]
fn distribute_spaces_a_turned_key_where_it_is_drawn() {
    // The drawn tops are at 20, 220 and 500, and the heights are 20, 60 and 40.
    for (command, params, key, [above_by, bar_by, below_by]) in [
        ("object.distribute", json!({"vertical": "top"}), false, [0.0, 40.0, 0.0]),
        ("object.distribute", json!({"vertical": "top", "to": "artboard"}), false, [-20.0, 60.0, 60.0]),
        ("object.distribute", json!({"vertical": "top", "spacing": 100}), true, [100.0, 0.0, -180.0]),
        ("object.distributeSpacing", json!({"axis": "vertical"}), false, [0.0, 20.0, 0.0]),
        ("object.distributeSpacing", json!({"axis": "vertical", "to": "artboard"}), false, [-20.0, 40.0, 60.0]),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": 10}), true, [170.0, 0.0, -210.0]),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let above = rect(&mut s, (500.0, 30.0), (20.0, 20.0));
        let below = rect(&mut s, (600.0, 520.0), (40.0, 40.0));
        select(&mut s, &[above, bar, below], key.then_some(bar));
        check(&mut s, command, &params, &[(above, (0.0, above_by)), (bar, (0.0, bar_by)), (below, (0.0, below_by))]);
    }
}

/// Push Together slides objects until they touch the drawn outline of a turned key, and slides a
/// turned key until its drawn outline touches the key object.
#[test]
fn push_together_meets_the_drawn_outline_of_a_turned_key() {
    for (params, at, key, bar_by, plain_by) in [
        (json!({"axis": "vertical", "bounds": "geometric"}), (250.0, 400.0), false, (0.0, 0.0), (0.0, -100.0)),
        (json!({"axis": "vertical", "bounds": "geometric"}), (250.0, 400.0), true, (0.0, 100.0), (0.0, 0.0)),
        (json!({"axis": "vertical", "bounds": "preview"}), (250.0, 400.0), false, (0.0, 0.0), (0.0, -90.0)),
        // Level with the lower end of the drawn bar, and past the stored one.
        (json!({"axis": "horizontal", "bounds": "geometric"}), (400.0, 275.0), false, (0.0, 0.0), (-120.0, 0.0)),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let size = if at.0 > 300.0 { (40.0, 5.0) } else { (5.0, 40.0) };
        let plain = rect(&mut s, at, size);
        stroke(&mut s, bar, 20.0);
        stroke(&mut s, plain, 0.0);
        select(&mut s, &[bar, plain], key.then_some(plain));
        check(&mut s, "object.pushTogether", &params, &[(bar, bar_by), (plain, plain_by)]);
    }
}

/// The pattern tiles of an object inside a turned key, and those of its linked opacity mask, move
/// with it on the canvas.
#[test]
fn align_moves_the_pattern_of_an_object_inside_a_turned_key() {
    let mut s = session();
    let (_, small) = squares_in_a_turned_key(&mut s);
    let plain = rect(&mut s, (250.0, 290.0), (40.0, 40.0));
    let tiles = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(small).unwrap();
    n.appearance.set_fill(tiles);
    let mask = vectorcraft_doc::OpacityMask { linked: true, ..vectorcraft_doc::OpacityMask::new(n.clone(), true) };
    n.extras_mut().mask = Some(Box::new(mask));
    select(&mut s, &[small, plain], Some(plain));
    s.execute("object.align", &json!({"vertical": "center", "patterns": true})).unwrap();
    let n = stored(&s, small);
    let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("not a pattern") };
    assert_at(&[xf * Point::ZERO], &[Point::new(0.0, 20.0)], "its tiles");
    let art = n.extras().mask.clone().unwrap().art;
    let Paint::Pattern { xf, .. } = art.appearance.fill_paint() else { panic!("not a pattern in the mask") };
    assert_at(&[xf * Point::ZERO], &[Point::new(0.0, 20.0)], "the tiles of its linked mask");
}

/// The pattern tiles of a pixel-aligned object inside a turned key end up moved as far as its art
/// is drawn moved after the pixel grid snaps it.
#[test]
fn pattern_tiles_follow_the_pixel_snap_inside_a_turned_key() {
    let mut s = session();
    let (_, small) = squares_in_a_turned_key(&mut s);
    let plain = rect(&mut s, (250.0, 290.25), (40.0, 40.0));
    let tiles = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(small).unwrap();
    n.appearance.set_fill(tiles);
    n.extras_mut().pixel_aligned = true;
    let before = drawn(&s, small)[0];
    select(&mut s, &[small, plain], Some(plain));
    s.execute("object.align", &json!({"vertical": "center", "patterns": true})).unwrap();
    let moved = drawn(&s, small)[0] - before;
    assert!((moved.y - 20.25).abs() > 1e-6, "the grid snaps the move of 20.25: {moved:?}");
    let Paint::Pattern { xf, .. } = stored(&s, small).appearance.fill_paint() else { panic!("not a pattern") };
    assert_at(&[xf * Point::ZERO], &[moved.to_point()], "its tiles");
}

/// Two objects outside the blend that are level within rounding keep their exact order when a
/// turned key is also selected: away from the key, and level with it.
#[test]
fn objects_outside_the_blend_keep_their_exact_order_beside_a_turned_key() {
    // Drawn, the bar starts at 240; at 250, both squares start level with it.
    for x in [400.0, 250.0] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let first = rect(&mut s, (x + 1e-10, 250.0), (20.0, 20.0));
        let second = rect(&mut s, (x, 250.0), (20.0, 20.0));
        // `first` is first in the stack but starts later, so the exact order puts `second` against
        // the bar and `first` 20 pt to its right.
        select(&mut s, &[first, second, bar], Some(bar));
        s.execute("object.pushTogether", &json!({"axis": "horizontal", "bounds": "geometric"})).unwrap();
        let left = |s: &Session, id| drawn(s, id).iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        assert!(left(&s, first) > left(&s, second) + 10.0, "at {x}: {} {}", left(&s, first), left(&s, second));
    }
}

/// A turned key and an object outside the blend that are drawn level keep their order in the stack,
/// whichever way the turn rounds their edges.
#[test]
fn objects_drawn_level_with_a_turned_key_keep_their_order() {
    for nudge in [-1e-12, 0.0, 1e-12] {
        for (command, params, plain_by) in [
            ("object.pushTogether", json!({"axis": "horizontal", "bounds": "geometric"}), 20.0 - nudge),
            ("object.distributeSpacing", json!({"axis": "horizontal", "spacing": 0, "bounds": "geometric"}), 20.0 - nudge),
        ] {
            let mut s = session();
            let bar = quarter_turned_bar(&mut s);
            let plain = rect(&mut s, (260.0 + nudge, 250.0), (40.0, 20.0));
            select(&mut s, &[bar, plain], None);
            check(&mut s, command, &params, &[(bar, (0.0, 0.0)), (plain, (plain_by, 0.0))]);
        }
    }
}
