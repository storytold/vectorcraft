//! Copying, deleting and restacking the keys of a blend with an edited spine: the other keys stay on
//! their points of the spine, and turned as they were.

use craft_geom::Vec2;

use super::*;

/// A Mockup that its blend draws a quarter turn round takes the corners of `object.mockup.set` with
/// `drawn` where the canvas shows them. Artwork moved past the photo moves the middle that the blend
/// turns the key about, and the photo and the corners stay where they are drawn. The same values again
/// record nothing.
#[test]
fn a_mockup_in_a_quarter_turned_key_is_set_where_it_is_drawn() {
    use vectorcraft_doc::hit::drawn_transform;
    use vectorcraft_doc::mockup::parts;
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let png = vectorcraft_trace::Raster::from_fn(100, 100, |_, _| [128, 128, 128, 255]).encode_png();
    s.execute("file.place", &json!({"name": "wall.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let photo = s.doc().unwrap().selection.objects[0];
    s.execute("object.setBounds", &json!({"x": 150, "y": 150, "width": 200, "height": 200, "reference": 0})).unwrap();
    let square = rect(&mut s, (250.0, 250.0), (100.0, 100.0));
    let key = id_of(&s.execute("object.mockup.make", &json!({"photo": photo.0, "ids": [square.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);

    // Where the canvas draws the photo's top left corner and the surface's top right one.
    let drawn_at = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let (image, _, spec) = parts(d.node(key).unwrap()).unwrap();
        let NodeKind::Image(im) = &image.kind else { panic!("no photo") };
        let corner = Point::new(spec.corners[1].x * f64::from(im.width), spec.corners[1].y * f64::from(im.height));
        [Point::ORIGIN, corner].map(|p| drawn_transform(d, key) * im.xf * p)
    };
    let before = drawn_at(&s);
    let to = before[1] + Vec2::new(-10.0, 5.0);
    let steps = undo_steps(&s);
    let corners = json!({"id": key.0, "corners": [null, [to.x, to.y], null, null], "drawn": true});
    s.execute("object.mockup.set", &corners).unwrap();
    assert_at(&drawn_at(&s), &[before[0], to], "a corner");
    s.execute("object.mockup.set", &corners).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);

    let stored_middle = |s: &Session| s.doc().unwrap().doc.node(key).unwrap().geometric_bounds().unwrap().center();
    let middle = stored_middle(&s);
    s.execute("object.mockup.set", &json!({"id": key.0, "placement": {"x": 180}, "drawn": true})).unwrap();
    assert!(stored_middle(&s).distance(middle) > 5.0, "the artwork does not reach past the photo");
    assert_at(&drawn_at(&s), &[before[0], to], "the artwork past the photo");
    assert!(s.execute("object.mockup.set", &json!({"id": key.0, "drawn": "yes"})).is_err());
    assert_eq!(undo_steps(&s), steps + 2);
}

fn select(s: &mut Session, id: NodeId) {
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
}

/// The keys of the blend that holds `key`, and the points of its spine they sit on.
fn keys_on_spine(s: &Session, key: NodeId) -> (Vec<NodeId>, Vec<Point>) {
    let d = &s.doc().unwrap().doc;
    let blend = d.node(d.parent_of(key).unwrap()).unwrap();
    let NodeKind::Blend { children, spec } = &blend.kind else { panic!("not a blend") };
    let (path, anchors) = vectorcraft_doc::live::blend_spine(children, spec).unwrap();
    let at = anchors.unwrap().iter().map(|a| path.subpaths[0].anchors[*a].p).collect();
    (children.iter().map(|k| k.id).collect(), at)
}

fn shifted(at: &[Point], by: (f64, f64)) -> Vec<Point> {
    at.iter().map(|p| *p + Vec2::new(by.0, by.1)).collect()
}

/// A copy of the last key, made on the canvas or stored, goes on from the end of the spine: the key
/// stays as it is drawn, on its point, in one undo step.
#[test]
fn a_copied_key_goes_on_from_the_end_of_the_spine() {
    for (cmd, params, by) in [
        ("object.move", json!({"dx": 0, "dy": 80, "copy": true, "drawn": true}), (0.0, 80.0)),
        ("object.move", json!({"dx": 60, "dy": 0, "copy": true, "drawn": true}), (60.0, 0.0)),
        ("object.transform", json!({"matrix": [1, 0, 0, 1, -30, -40], "copy": true, "drawn": true}), (-30.0, -40.0)),
        ("edit.duplicate", json!({"dx": 60, "dy": 0}), (60.0, 0.0)),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let at = drawn(&s, bar);
        select(&mut s, bar);
        let (before, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
        s.execute(cmd, &params).unwrap();
        let copy = s.doc().unwrap().selection.objects[0];
        assert_at(&drawn(&s, bar), &at, &format!("the key, {cmd} {params}"));
        let (keys, on) = keys_on_spine(&s, bar);
        assert_eq!(keys[1..], [bar, copy], "{cmd} {params}");
        assert_at(&on, &[Point::new(50.0, 50.0), Point::new(250.0, 250.0), Point::new(250.0 + by.0, 250.0 + by.1)], &format!("{cmd} {params}"));
        if by.0 == 0.0 {
            assert_at(&drawn(&s, copy), &shifted(&at, by), "the copy goes on the way the spine runs, turned like the key");
        }
        assert_eq!(undo_steps(&s), steps + 1, "{cmd} {params}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.layers, before, "{cmd} {params}");
    }
}

/// A copy below its key sits between that key and the one before it: it gets a point on the stretch
/// of the spine between the two. On the line the spine runs along there, both are turned alike.
#[test]
fn a_copy_below_a_key_joins_the_spine_before_it() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let at = drawn(&s, bar);
    select(&mut s, bar);
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let steps = undo_steps(&s);
    let p = json!({"matrix": [1, 0, 0, 1, 0, -80], "copy": true, "drawn": true, "drawBehind": true});
    s.execute("object.transform", &p).unwrap();
    let copy = s.doc().unwrap().selection.objects[0];
    let (keys, on) = keys_on_spine(&s, bar);
    assert_eq!(keys[1..], [copy, bar]);
    assert_at(&on, &[Point::new(50.0, 50.0), Point::new(250.0, 170.0), Point::new(250.0, 250.0)], "the keys' points");
    assert_at(&drawn(&s, bar), &at, "the key");
    assert_at(&drawn(&s, copy), &shifted(&at, (0.0, -80.0)), "the copy");
    assert_eq!(undo_steps(&s), steps + 1);
}

/// Deleting a key between two others, and sending a key to the bottom, leaves the other keys on
/// their points of the spine, in one undo step each.
#[test]
fn deleting_and_restacking_keys_leaves_the_others_as_drawn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let at = drawn(&s, bar);
    select(&mut s, bar);
    let (before, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let (keys, on) = keys_on_spine(&s, bar);
    assert_eq!(keys[0], bar, "the bar is the bottom key");
    assert_at(&on, &[Point::new(250.0, 250.0), Point::new(50.0, 50.0)], "each key keeps its point");
    assert_at(&drawn(&s, bar), &at, "sent to the bottom");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers, before);

    select(&mut s, bar);
    s.execute("object.move", &json!({"dx": 0, "dy": 80, "copy": true, "drawn": true})).unwrap();
    let copy = s.doc().unwrap().selection.objects[0];
    let (copy_at, steps) = (drawn(&s, copy), undo_steps(&s));
    select(&mut s, bar);
    s.execute("edit.clear", &json!({})).unwrap();
    let (keys, on) = keys_on_spine(&s, copy);
    assert_eq!(keys[1..], [copy]);
    assert_at(&on, &[Point::new(50.0, 50.0), Point::new(250.0, 330.0)], "the keys left");
    assert_at(&drawn(&s, copy), &copy_at, "the last key");
    assert_eq!(undo_steps(&s), steps + 1);
}
