//! Trim at Crossings: the stretch at a point, the stretches a rectangle touches or a line crosses,
//! one undo step, and what takes no part.

use craft_geom::{PathData, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind, Selection};
use vectorcraft_tools::addons::trim::plan::{self, Limits, Stretches};

use crate::Session;

const TRIM: &str = "addon.pathtools.trim";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn line(s: &mut Session, pts: &[(f64, f64)], closed: bool) -> NodeId {
    let anchors: Vec<Value> = pts.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": closed})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    id
}

/// A line across at y = 100 from x = 0 to 300, and two uprights across it at x = 100 and x = 200.
fn across_and_uprights(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let h = line(s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let v1 = line(s, &[(100.0, 50.0), (100.0, 150.0)], false);
    let v2 = line(s, &[(200.0, 50.0), (200.0, 150.0)], false);
    (h, v1, v2)
}

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

fn exists(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).is_some()
}

/// The first and last anchor of the path's only subpath.
fn ends(s: &Session, id: NodeId) -> (Point, Point) {
    let p = path(s, id);
    assert_eq!(p.subpaths.len(), 1);
    (p.subpaths[0].anchors.first().unwrap().p, p.subpaths[0].anchors.last().unwrap().p)
}

fn near(p: Point, x: f64, y: f64) -> bool {
    p.distance(Point::new(x, y)) < 1e-6
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|x| NodeId(x.as_u64().unwrap())).collect()
}

/// The ids of the first layer's objects, bottom to top.
fn stack(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

fn set_flags(s: &mut Session, id: NodeId, locked: bool, visible: bool) {
    s.edit("flags", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.locked = locked;
        n.visible = visible;
        Ok(())
    })
    .unwrap();
}

/// A rectangle from one side of the canvas to the other is wider than the farthest coordinate: its
/// corner and its size have their own limits.
#[test]
fn a_rectangle_takes_a_size_that_spans_the_canvas() {
    for (canvas, reach) in [("standard", vectorcraft_doc::MAX_COORD), ("infinite", 0.8 * vectorcraft_doc::MAX_COORD_INFINITE)] {
        let mut s = session();
        s.execute("document.setup", &json!({"canvas": canvas})).unwrap();
        across_and_uprights(&mut s);
        let r = s.execute(TRIM, &json!({"rect": [-reach, 99.0, 2.0 * reach, 2.0]})).unwrap();
        assert!(r["removed"].as_u64().unwrap() >= 3, "{canvas}: {r}");
        // A corner or a size past what the canvas holds is still an error.
        let far = 1.1 * vectorcraft_doc::MAX_COORD_INFINITE;
        for rect in [json!([far, 99, 10, 2]), json!([0, 99, 2.0 * far, 2]), json!([0, 99, 10, -2.0 * far])] {
            assert!(s.execute(TRIM, &json!({"rect": rect})).is_err(), "{canvas}: {rect}");
        }
    }
}

#[test]
fn a_point_between_two_crossings_removes_that_stretch_and_splits_the_path() {
    let mut s = session();
    let (h, v1, v2) = across_and_uprights(&mut s);
    let look = s.doc().unwrap().doc.node(h).unwrap().appearance.clone();
    let (before, n) = (stack(&s), steps(&s));
    let r = s.execute(TRIM, &json!({"at": [150, 101]})).unwrap();
    assert_eq!(r["removed"], json!(1));
    let made = ids(&r);
    assert_eq!(made.len(), 2, "{r}");
    assert_eq!(made[0], h, "the first piece keeps the id");
    let (a, b) = (ends(&s, made[0]), ends(&s, made[1]));
    assert!(near(a.0, 0.0, 100.0) && near(a.1, 100.0, 100.0), "{a:?}");
    assert!(near(b.0, 200.0, 100.0) && near(b.1, 300.0, 100.0), "{b:?}");
    // Both pieces look as the path did and stand where it stood, under the uprights.
    assert!(made.iter().all(|id| s.doc().unwrap().doc.node(*id).unwrap().appearance == look));
    assert_eq!(stack(&s), [made[0], made[1], v1, v2]);
    assert_eq!(before, [h, v1, v2]);
    // The uprights are as they were, nothing got selected, and it is one undo step.
    assert_eq!((path(&s, v1).anchor_count(), path(&s, v2).anchor_count()), (2, 2));
    assert!(s.doc().unwrap().selection.is_empty());
    assert_eq!(steps(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stack(&s), before);
    assert!(near(ends(&s, h).1, 300.0, 100.0));
}

#[test]
fn an_end_stretch_runs_to_the_open_end_and_the_rest_stays_one_path() {
    let mut s = session();
    let (h, ..) = across_and_uprights(&mut s);
    let r = s.execute(TRIM, &json!({"at": [40, 100]})).unwrap();
    assert_eq!((ids(&r), r["removed"].clone()), (vec![h], json!(1)));
    let e = ends(&s, h);
    assert!(near(e.0, 100.0, 100.0) && near(e.1, 300.0, 100.0), "{e:?}");
    // No anchor is added at the crossing the rest runs through.
    assert_eq!(path(&s, h).anchor_count(), 2);
    // A point on no path within the tolerance removes nothing and makes no step.
    let n = steps(&s);
    assert_eq!(s.execute(TRIM, &json!({"at": [250, 110]})).unwrap(), json!({"ids": [], "removed": 0}));
    assert_eq!(s.execute(TRIM, &json!({"at": [250, 110], "tolerance": 0})).unwrap()["removed"], json!(0));
    assert_eq!(steps(&s), n);
    assert_eq!(s.execute(TRIM, &json!({"at": [250, 110], "tolerance": 12})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, h).1, 200.0, 100.0));
}

#[test]
fn a_closed_path_that_loses_a_stretch_opens() {
    let mut s = session();
    let sq = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    line(&mut s, &[(50.0, 150.0), (250.0, 150.0)], false);
    // The top half of the square's outline, between the two places the line crosses it.
    let r = s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    assert_eq!((ids(&r), r["removed"].clone()), (vec![sq], json!(1)));
    let p = path(&s, sq);
    assert_eq!(p.subpaths.len(), 1);
    assert!(!p.subpaths[0].closed);
    let pts: Vec<Point> = p.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(pts.len(), 4, "{pts:?}");
    assert!(pts.iter().all(|q| q.y >= 150.0 - 1e-6), "only the lower half is left: {pts:?}");
    assert!(pts.iter().any(|q| near(*q, 100.0, 200.0)) && pts.iter().any(|q| near(*q, 200.0, 200.0)));
    // It is a plain path now.
    assert!(matches!(&s.doc().unwrap().doc.node(sq).unwrap().kind, NodeKind::Path { live: None, .. }));
}

#[test]
fn a_rectangle_removes_every_stretch_it_touches_as_one_step() {
    let mut s = session();
    let (h, v1, v2) = across_and_uprights(&mut s);
    let h2 = line(&mut s, &[(0.0, 120.0), (300.0, 120.0)], false);
    let n = steps(&s);
    // Over the middle of both lines across, touching neither upright.
    let r = s.execute(TRIM, &json!({"rect": [140, 90, 20, 40]})).unwrap();
    assert_eq!(r["removed"], json!(2));
    assert_eq!(ids(&r).len(), 4);
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert!(near(ends(&s, h).1, 100.0, 100.0) && near(ends(&s, h2).1, 100.0, 120.0));
    assert_eq!((path(&s, v1).anchor_count(), path(&s, v2).anchor_count()), (2, 2));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(ends(&s, h).1, 300.0, 100.0) && near(ends(&s, h2).1, 300.0, 120.0));
    // A rectangle given from its far corner is the same one; one over empty space removes nothing.
    assert_eq!(s.execute(TRIM, &json!({"rect": [160, 130, -20, -40]})).unwrap()["removed"], json!(2));
    let n = steps(&s);
    assert_eq!(s.execute(TRIM, &json!({"rect": [300, 200, 50, 50]})).unwrap()["removed"], json!(0));
    assert_eq!(steps(&s), n);
    // An upright's stretches: above the upper line, between the two, below the lower. A rectangle
    // over its top end takes the first only.
    assert_eq!(s.execute(TRIM, &json!({"rect": [95, 45, 10, 10]})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, v1).0, 100.0, 100.0) && near(ends(&s, v1).1, 100.0, 150.0));
}

#[test]
fn a_line_through_points_removes_the_stretches_it_crosses() {
    let mut s = session();
    let (h, v1, v2) = across_and_uprights(&mut s);
    let n = steps(&s);
    // Down through the middle of the line across, then right through the lower end of the second upright.
    let r = s.execute(TRIM, &json!({"points": [[150, 80], [150, 130], [250, 130]]})).unwrap();
    assert_eq!(r["removed"], json!(2));
    assert_eq!(steps(&s), n + 1);
    assert!(near(ends(&s, h).1, 100.0, 100.0));
    assert!(near(ends(&s, v2).0, 200.0, 50.0) && near(ends(&s, v2).1, 200.0, 100.0));
    assert_eq!(path(&s, v1).anchor_count(), 2);
}

#[test]
fn locked_and_hidden_paths_are_not_trimmed_and_do_not_count_as_crossing() {
    let mut s = session();
    let (h, v1, v2) = across_and_uprights(&mut s);
    set_flags(&mut s, v1, true, true);
    set_flags(&mut s, v2, false, false);
    let n = steps(&s);
    // On the locked upright, and a rectangle over the hidden one's top end: nothing goes.
    assert_eq!(s.execute(TRIM, &json!({"at": [100, 60]})).unwrap()["removed"], json!(0));
    assert_eq!(s.execute(TRIM, &json!({"rect": [195, 45, 10, 10]})).unwrap()["removed"], json!(0));
    assert_eq!(steps(&s), n);
    assert_eq!((path(&s, v1).anchor_count(), path(&s, v2).anchor_count()), (2, 2));
    // Neither marks a place on the line across: with nothing else crossing it, it goes whole.
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 100]})).unwrap(), json!({"ids": [], "removed": 1}));
    assert!(!exists(&s, h) && exists(&s, v1) && exists(&s, v2));
    // A guide doesn't count either.
    s.execute("edit.undo", &json!({})).unwrap();
    set_flags(&mut s, v1, false, true);
    s.execute("select.set", &json!({"ids": [v1.0]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    assert!(!exists(&s, h));
}

#[test]
fn a_path_of_two_subpaths_loses_the_stretch_on_the_subpath_under_the_point() {
    let mut s = session();
    // Lines of different lengths, so the places on one fall at other parameters than on the other.
    let line_at = |x0: f64, x1: f64, y: f64| craft_geom::SubPath::polyline(&[Point::new(x0, y), Point::new(x1, y)], false);
    let two = s
        .edit("two", |d, _| {
            let layer = d.layers[0].id;
            let id = d.alloc_id();
            let both = PathData::new(vec![line_at(0.0, 300.0, 100.0), line_at(50.0, 250.0, 120.0)]);
            d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, both, Default::default()))?;
            Ok(id)
        })
        .unwrap();
    line(&mut s, &[(100.0, 50.0), (100.0, 150.0)], false);
    line(&mut s, &[(200.0, 50.0), (200.0, 150.0)], false);
    // The middle of the lower subpath goes; the upper one stays whole, both in the one path.
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 120]})).unwrap()["removed"], json!(1));
    let p = path(&s, two);
    let spans: Vec<(Point, Point)> = p.subpaths.iter().map(|sp| (sp.anchors[0].p, sp.anchors.last().unwrap().p)).collect();
    assert_eq!(spans.len(), 3, "{spans:?}");
    assert!(near(spans[0].0, 0.0, 100.0) && near(spans[0].1, 300.0, 100.0), "{spans:?}");
    assert!(near(spans[1].0, 50.0, 120.0) && near(spans[1].1, 100.0, 120.0), "{spans:?}");
    assert!(near(spans[2].0, 200.0, 120.0) && near(spans[2].1, 250.0, 120.0), "{spans:?}");
}

#[test]
fn a_clipping_path_is_not_trimmed_and_does_not_count_as_crossing() {
    let mut s = session();
    let (h, v1, _) = across_and_uprights(&mut s);
    s.edit("clip", |d, _| {
        d.node_mut(v1).unwrap().set_clipping_path(true);
        let id = d.alloc_id();
        d.wrap(&[v1], |children| Node::new(id, NodeKind::Group { children, clip: true }))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.execute(TRIM, &json!({"at": [100, 60]})).unwrap()["removed"], json!(0));
    assert_eq!(path(&s, v1).anchor_count(), 2);
    // The line across is crossed by the second upright only: its stretch from the start goes.
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 100]})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, h).0, 200.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
    // Type over the rest of it takes no part either: nothing crosses the rest, and it goes whole.
    let t = NodeId(s.execute("text.create", &json!({"x": 220, "y": 115, "text": "HHHH", "size": 40})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute(TRIM, &json!({"rect": [215, 70, 70, 50]})).unwrap(), json!({"ids": [], "removed": 1}));
    assert!(!exists(&s, h) && exists(&s, t));
}

#[test]
fn the_members_of_a_compound_clipping_path_are_not_trimmed_and_do_not_count_as_crossing() {
    let mut s = session();
    let (h, v1, _) = across_and_uprights(&mut s);
    let extra = line(&mut s, &[(250.0, 250.0), (260.0, 260.0)], false);
    s.execute("select.set", &json!({"ids": [v1.0, extra.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [h.0, compound.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let n = steps(&s);
    // A click on the clipping path's member changes nothing, and the rectangle over it neither.
    assert_eq!(s.execute(TRIM, &json!({"at": [100, 60]})).unwrap()["removed"], json!(0));
    assert_eq!(s.execute(TRIM, &json!({"rect": [245, 245, 20, 20]})).unwrap()["removed"], json!(0));
    assert_eq!((steps(&s), path(&s, v1).anchor_count(), path(&s, extra).anchor_count()), (n, 2, 2));
    // The clipped line across is crossed by the second upright only: its stretch from the start goes.
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 100]})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, h).0, 200.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
}

#[test]
fn in_isolation_mode_only_the_isolated_objects_paths_are_trimmed() {
    let mut s = session();
    let (h, v1, v2) = across_and_uprights(&mut s);
    s.execute("select.set", &json!({"ids": [v1.0, v2.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    // The line across is outside the group: a click or a rectangle on it leaves it whole.
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 100]})).unwrap()["removed"], json!(0));
    assert_eq!(s.execute(TRIM, &json!({"rect": [140, 90, 20, 20]})).unwrap()["removed"], json!(0));
    assert!(near(ends(&s, h).0, 0.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
    // It still crosses the uprights: a rectangle over the tops of both removes them down to it.
    assert_eq!(s.execute(TRIM, &json!({"rect": [90, 40, 120, 20]})).unwrap()["removed"], json!(2));
    assert!(near(ends(&s, v1).0, 100.0, 100.0) && near(ends(&s, v2).0, 200.0, 100.0));
    assert!(near(ends(&s, h).0, 0.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
    // An isolated path is trimmed itself.
    s.execute("object.exitIsolation", &json!({})).unwrap();
    s.execute("object.isolate", &json!({"id": h.0})).unwrap();
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 100]})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, h).1, 100.0, 100.0));
}

#[test]
fn a_rectangle_over_too_many_paths_to_check_is_refused() {
    let mut s = session();
    // 7,072 short lines apart from each other: each of them against every other is past the limit.
    s.edit("many", |d, _| {
        let layer = d.layers[0].id;
        for i in 0..7072 {
            let (x, y) = ((i % 100) as f64 * 3.0, (i / 100) as f64 * 3.0);
            let sp = craft_geom::SubPath::polyline(&[Point::new(x, y), Point::new(x + 1.0, y)], false);
            let id = d.alloc_id();
            let top = d.node(layer).unwrap().children().unwrap().len();
            d.insert(Some(layer), top, vectorcraft_doc::Node::path(id, PathData::single(sp), Default::default()))?;
        }
        Ok(())
    })
    .unwrap();
    let n = steps(&s);
    let err = s.execute(TRIM, &json!({"rect": [-10, -10, 400, 300]})).unwrap_err().to_string();
    assert!(err.contains("too many paths"), "{err}");
    assert_eq!((steps(&s), stack(&s).len()), (n, 7072));
    // A rectangle over a few of them is checked.
    assert_eq!(s.execute(TRIM, &json!({"rect": [-1, -1, 5, 2]})).unwrap()["removed"], json!(2));
}

#[test]
fn a_path_too_large_to_search_is_refused_only_when_touched() {
    let mut s = session();
    let (h, ..) = across_and_uprights(&mut s);
    // A border of 10,001 segments round all of them, more than a path to trim may have.
    let mut border: Vec<(f64, f64)> = (0..=10_001).map(|i| (-500.0 + i as f64 * 0.2, -500.0)).collect();
    border.push((-500.0, 1500.0));
    let b = line(&mut s, &border, true);
    // A rectangle and a line over the middle of the line across reach inside the border's box only.
    assert_eq!(s.execute(TRIM, &json!({"rect": [140, 90, 20, 20]})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, h).1, 100.0, 100.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute(TRIM, &json!({"points": [[150, 80], [150, 120]]})).unwrap()["removed"], json!(1));
    // A rectangle on the border is refused, and changes nothing.
    let n = steps(&s);
    let err = s.execute(TRIM, &json!({"rect": [-510, 0, 20, 20]})).unwrap_err().to_string();
    assert!(err.contains("too many or too tangled"), "{err}");
    assert_eq!((steps(&s), path(&s, b).anchor_count()), (n, 10_003));
}

#[test]
fn a_path_nothing_crosses_goes_whole_open_or_closed() {
    let mut s = session();
    let open = line(&mut s, &[(0.0, 10.0), (50.0, 10.0), (50.0, 40.0)], false);
    let closed = line(&mut s, &[(100.0, 10.0), (150.0, 10.0), (150.0, 40.0)], true);
    let n = steps(&s);
    assert_eq!(s.execute(TRIM, &json!({"at": [25, 10]})).unwrap(), json!({"ids": [], "removed": 1}));
    assert_eq!(s.execute(TRIM, &json!({"at": [125, 10]})).unwrap(), json!({"ids": [], "removed": 1}));
    assert!(!exists(&s, open) && !exists(&s, closed));
    assert_eq!(steps(&s), n + 2);
}

#[test]
fn a_path_that_ends_on_another_marks_a_place_and_paths_along_each_other_do_not() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let stub = line(&mut s, &[(150.0, 100.0), (150.0, 160.0)], false);
    // The stub ends on the line: the line's stretch stops there, and the stub is one stretch.
    s.execute(TRIM, &json!({"at": [50, 100]})).unwrap();
    assert!(near(ends(&s, h).0, 150.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 130]})).unwrap()["removed"], json!(1));
    assert!(!exists(&s, stub));
    // A second line along the first doesn't mark it: the lower one goes whole.
    let along = line(&mut s, &[(200.0, 100.0), (260.0, 100.0)], false);
    s.execute(TRIM, &json!({"rect": [270, 90, 10, 20]})).unwrap();
    assert!(!exists(&s, h) && exists(&s, along));
}

#[test]
fn a_self_crossing_path_loses_its_loop() {
    let mut s = session();
    // A bow: its first and third segments cross at (50, 50).
    let bow = line(&mut s, &[(0.0, 0.0), (100.0, 100.0), (100.0, 0.0), (0.0, 100.0)], false);
    let r = s.execute(TRIM, &json!({"at": [100, 50]})).unwrap();
    assert_eq!(r["removed"], json!(1));
    let made = ids(&r);
    assert_eq!(made.len(), 2);
    assert_eq!(made[0], bow);
    assert!(near(ends(&s, made[0]).1, 50.0, 50.0) && near(ends(&s, made[1]).0, 50.0, 50.0));
}

#[test]
fn compound_path_members_are_trimmed_and_an_emptied_compound_path_goes() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let b = line(&mut s, &[(100.0, 50.0), (100.0, 150.0)], false);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let members = |s: &Session| s.doc().unwrap().doc.node(compound).map(|n| n.children().unwrap().len());
    assert_eq!(members(&s), Some(2));
    // The members cross each other: a middle stretch splits one member in the compound path.
    assert_eq!(s.execute(TRIM, &json!({"at": [100, 75]})).unwrap()["removed"], json!(1));
    assert_eq!(members(&s), Some(2));
    assert_eq!(s.execute(TRIM, &json!({"at": [100, 125]})).unwrap()["removed"], json!(1));
    assert_eq!(members(&s), Some(1));
    assert_eq!(s.execute(TRIM, &json!({"at": [200, 100]})).unwrap()["removed"], json!(1));
    assert_eq!(members(&s), None, "the emptied compound path is removed");
    assert!(stack(&s).is_empty());
}

#[test]
fn the_selection_stays_as_it_was_and_the_pieces_of_a_selected_path_are_selected() {
    let mut s = session();
    let (_, v1, _) = across_and_uprights(&mut s);
    s.execute("select.set", &json!({"ids": [v1.0]})).unwrap();
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [v1], "the trimmed path was not selected");
    let mut s = session();
    let (h, ..) = across_and_uprights(&mut s);
    s.execute("select.set", &json!({"ids": [h.0]})).unwrap();
    let made = ids(&s.execute(TRIM, &json!({"at": [150, 100]})).unwrap());
    assert_eq!(made.len(), 2);
    let sel = &s.doc().unwrap().selection;
    assert!(made.iter().all(|id| sel.contains(*id)), "{:?}", sel.objects);
    // The second piece now ends on an upright: nothing crosses it, and it goes whole.
    s.execute("select.set", &json!({"ids": [made[1].0]})).unwrap();
    assert_eq!(s.execute(TRIM, &json!({"at": [250, 100]})).unwrap(), json!({"ids": [], "removed": 1}));
    assert!(s.doc().unwrap().selection.is_empty(), "a removed path leaves the selection");
}

/// Run the command with `p`, and check that it leaves the selection exactly as changing it one
/// id at a time does: for each trimmed path in the plan's order, its anchors and segments let go,
/// a path with no pieces left removed, and each piece of a selected path added; then each emptied
/// compound path removed. Returns the selection.
fn same_selection_as_one_id_at_a_time(s: &mut Session, p: Value) -> Selection {
    let st = s.doc().unwrap();
    let pick = super::pick(&p).unwrap();
    let root = crate::cmd::ordinary_isolation(st);
    let plan: Vec<(NodeId, usize)> =
        plan::plan(&st.doc, root, &pick, Limits::COMMAND, &mut Stretches::default()).unwrap().into_iter().map(|t| (t.id, t.pieces.len())).collect();
    let mut compounds: Vec<NodeId> = plan
        .iter()
        .filter_map(|(id, _)| st.doc.parent_of(*id))
        .filter(|c| matches!(st.doc.node(*c).map(|n| &n.kind), Some(NodeKind::Compound { .. })))
        .collect();
    compounds.dedup();
    let mut want = st.selection.clone();
    let made = ids(&s.execute(TRIM, &p).unwrap());
    assert_eq!(made.len(), plan.iter().map(|(_, n)| n).sum::<usize>());
    let mut made = made.into_iter();
    for (id, n) in plan {
        let selected = want.contains(id);
        want.anchors.remove(&id);
        want.segments.remove(&id);
        let pieces: Vec<NodeId> = made.by_ref().take(n).collect();
        if pieces.is_empty() {
            want.remove(id);
        } else if selected {
            for piece in pieces {
                if !want.contains(piece) {
                    want.add(piece);
                }
            }
        }
    }
    let st = s.doc().unwrap();
    for c in compounds {
        if st.doc.node(c).is_none() {
            want.remove(c);
        }
    }
    want.prune(&st.doc);
    assert_eq!(st.selection, want);
    st.selection.clone()
}

/// Two lines across split by a rectangle, one of them selected; a selected line nothing crosses
/// and a selected compound path of two such lines, which the rectangle removes whole; and a
/// selected line elsewhere with an anchor and a segment direct-selected. Returns (the selected
/// line across, the line removed whole, the compound path, the line elsewhere).
fn trim_scene(s: &mut Session) -> (NodeId, NodeId, NodeId, NodeId) {
    let (h, ..) = across_and_uprights(s);
    line(s, &[(0.0, 120.0), (300.0, 120.0)], false);
    let alone = line(s, &[(145.0, 200.0), (155.0, 200.0)], false);
    let c1 = line(s, &[(145.0, 170.0), (155.0, 170.0)], false);
    let c2 = line(s, &[(145.0, 180.0), (155.0, 180.0)], false);
    s.execute("select.set", &json!({"ids": [c1.0, c2.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let elsewhere = line(s, &[(0.0, 250.0), (10.0, 250.0), (20.0, 250.0)], false);
    s.execute("select.set", &json!({"ids": [elsewhere.0, h.0, alone.0, compound.0]})).unwrap();
    s.edit("direct", |_, sel| {
        sel.anchors.insert(elsewhere, [(0, 1)].into());
        sel.anchors.insert(h, [(0, 0)].into());
        sel.segments.insert(elsewhere, [(0, 0)].into());
        Ok(())
    })
    .unwrap();
    (h, alone, compound, elsewhere)
}

#[test]
fn the_selection_after_a_trim_is_the_one_changing_it_one_id_at_a_time_gives() {
    // A removed key object stops being the key.
    let mut s = session();
    let (h, alone, compound, elsewhere) = trim_scene(&mut s);
    s.edit("key", |_, sel| {
        sel.key = Some(alone);
        Ok(())
    })
    .unwrap();
    let sel = same_selection_as_one_id_at_a_time(&mut s, json!({"rect": [140, 90, 20, 120]}));
    assert_eq!(sel.key, None);
    assert!(!sel.contains(alone) && !sel.contains(compound));
    assert_eq!(&sel.objects[..2], [elsewhere, h]);
    assert_eq!(sel.objects.len(), 3, "{:?}", sel.objects);
    assert!(sel.anchors.contains_key(&elsewhere) && sel.segments.contains_key(&elsewhere) && !sel.anchors.contains_key(&h));
    // A key object that keeps its first piece stays the key.
    let mut s = session();
    let (h, alone, compound, _) = trim_scene(&mut s);
    s.edit("key", |_, sel| {
        sel.key = Some(h);
        Ok(())
    })
    .unwrap();
    let sel = same_selection_as_one_id_at_a_time(&mut s, json!({"rect": [140, 90, 20, 120]}));
    assert_eq!(sel.key, Some(h));
    assert!(!sel.contains(alone) && !sel.contains(compound));
    // Trimming only paths that are not selected leaves a targeted object targeted.
    let mut s = session();
    let (h, _, _, elsewhere) = trim_scene(&mut s);
    s.execute("select.set", &json!({"ids": [elsewhere.0]})).unwrap();
    s.edit("target", |_, sel| {
        sel.target = Some(elsewhere);
        Ok(())
    })
    .unwrap();
    let sel = same_selection_as_one_id_at_a_time(&mut s, json!({"rect": [140, 90, 20, 40]}));
    assert_eq!((sel.objects.as_slice(), sel.target), ([elsewhere].as_slice(), Some(elsewhere)));
    assert!(exists(&s, h));
    // A selected path that gains a piece changes the object selection, which lets go of the target.
    let mut s = session();
    let (h, _, _, elsewhere) = trim_scene(&mut s);
    s.execute("select.set", &json!({"ids": [elsewhere.0, h.0]})).unwrap();
    s.edit("target", |_, sel| {
        sel.target = Some(elsewhere);
        Ok(())
    })
    .unwrap();
    let sel = same_selection_as_one_id_at_a_time(&mut s, json!({"rect": [140, 90, 20, 40]}));
    assert_eq!((sel.objects.len(), sel.target), (3, None));
    // So does a selected path that is removed whole.
    let mut s = session();
    let (_, alone, _, elsewhere) = trim_scene(&mut s);
    s.execute("select.set", &json!({"ids": [elsewhere.0, alone.0]})).unwrap();
    s.edit("target", |_, sel| {
        sel.target = Some(elsewhere);
        Ok(())
    })
    .unwrap();
    let sel = same_selection_as_one_id_at_a_time(&mut s, json!({"rect": [140, 190, 20, 20]}));
    assert_eq!((sel.objects.as_slice(), sel.target), ([elsewhere].as_slice(), None));
}

#[test]
fn many_paths_far_from_the_trimmed_one_cost_no_crossing_search() {
    let mut s = session();
    let (h, ..) = across_and_uprights(&mut s);
    // 3,000 short lines far below, each crossing its neighbor.
    s.edit("many", |d, _| {
        let layer = d.layers[0].id;
        for i in 0..3000 {
            let x = (i % 100) as f64 * 3.0;
            let y = 1000.0 + (i / 100) as f64 * 3.0;
            let sp = craft_geom::SubPath::polyline(
                &[Point::new(x, y), Point::new(x + 5.0, y + 5.0), Point::new(x + 5.0, y), Point::new(x, y + 5.0)],
                false,
            );
            let id = d.alloc_id();
            let top = d.node(layer).unwrap().children().unwrap().len();
            d.insert(Some(layer), top, vectorcraft_doc::Node::path(id, PathData::single(sp), Default::default()))?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(s.execute(TRIM, &json!({"at": [150, 100]})).unwrap()["removed"], json!(1));
    assert!(near(ends(&s, h).1, 100.0, 100.0));
    // A rectangle over all of them takes every stretch it touches.
    let r = s.execute(TRIM, &json!({"rect": [-10, 990, 400, 200]})).unwrap();
    assert!(r["removed"].as_u64().unwrap() >= 3000, "{}", r["removed"]);
    assert_eq!(stack(&s).len(), 4, "the line across in two pieces and the uprights");
}

#[test]
fn the_tool_trims_on_release_as_one_step_and_escape_drops_a_drag() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let mut s = session();
    let (h, v1, _) = across_and_uprights(&mut s);
    let h2 = line(&mut s, &[(0.0, 120.0), (300.0, 120.0)], false);
    let view = crate::ViewInfo { smart_guides: false, ..crate::ViewInfo::default() };
    s.select_tool("trimAtCrossings", view).unwrap();
    assert_eq!(s.tool_id(), "trimAtCrossings");
    let n = steps(&s);
    let ev = |kind, x, y| PointerEvent::new(kind, x, y);
    let alt = Mods { alt: true, ..Mods::default() };
    // A freehand drag down through the middle of the first line across and then right through the
    // right upright, between the two lines across: nothing changes until the release.
    s.pointer(&ev(PointerKind::Down, 150.0, 90.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 150.0, 110.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 250.0, 110.0), view).unwrap();
    assert!(near(ends(&s, h).1, 300.0, 100.0));
    s.pointer(&ev(PointerKind::Up, 250.0, 110.0), view).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step for the drag");
    // The two stretches it crossed are gone. The line's box also touches the first line's right
    // end and the upright's top, which stay.
    let pieces: Vec<(Point, Point)> = stack(&s).into_iter().map(|id| ends(&s, id)).collect();
    let has = |a: (f64, f64), b: (f64, f64)| pieces.iter().any(|(p, q)| near(*p, a.0, a.1) && near(*q, b.0, b.1));
    assert!(has((0.0, 100.0), (100.0, 100.0)) && has((200.0, 100.0), (300.0, 100.0)), "{pieces:?}");
    assert!(has((200.0, 50.0), (200.0, 100.0)) && has((200.0, 120.0), (200.0, 150.0)), "{pieces:?}");
    assert!(!has((100.0, 100.0), (200.0, 100.0)) && !has((200.0, 100.0), (200.0, 120.0)), "{pieces:?}");
    assert!(near(ends(&s, h2).1, 300.0, 120.0) && near(ends(&s, v1).0, 100.0, 50.0));
    // A drag that crosses nothing removes nothing and leaves no undo step.
    let before = s.doc().unwrap().doc.clone();
    s.pointer(&ev(PointerKind::Down, 250.0, 200.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 280.0, 240.0), view).unwrap();
    s.pointer(&ev(PointerKind::Up, 280.0, 240.0), view).unwrap();
    assert_eq!(steps(&s), n + 1);
    assert!(*s.doc().unwrap().doc == *before);
    // Escape during a drag: the release removes nothing.
    s.pointer(&ev(PointerKind::Down, 90.0, 40.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 110.0, 60.0), view).unwrap();
    s.tool_key(ToolKey::Escape, Mods::default(), view).unwrap();
    s.pointer(&ev(PointerKind::Up, 110.0, 60.0), view).unwrap();
    assert_eq!(steps(&s), n + 1);
    assert!(near(ends(&s, v1).0, 100.0, 50.0));
    // An Alt-drag removes what its rectangle touches: the second line across, between the uprights.
    s.pointer(&ev(PointerKind::Down, 140.0, 115.0).with_mods(alt), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 160.0, 125.0).with_mods(alt), view).unwrap();
    s.pointer(&ev(PointerKind::Up, 160.0, 125.0).with_mods(alt), view).unwrap();
    assert!(near(ends(&s, h2).1, 100.0, 120.0));
    assert_eq!(steps(&s), n + 2);
    // A click on the upright's top stretch removes it.
    s.pointer(&ev(PointerKind::Down, 100.0, 70.0), view).unwrap();
    s.pointer(&ev(PointerKind::Up, 100.0, 70.0), view).unwrap();
    assert!(near(ends(&s, v1).0, 100.0, 100.0));
    assert_eq!(steps(&s), n + 3);
}

/// The tool's Join option is on by default and keeps what a click leaves of the line across one path; off, the click
/// leaves each stretch between two crossings a path of its own, with the line's appearance and in its place in the
/// stacking order, as one undo step. The option is kept while another tool is active, and a value that is not true
/// or false is refused.
#[test]
fn with_join_off_the_tool_leaves_each_stretch_between_crossings_a_path_of_its_own() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let (h, v1, v2) = across_and_uprights(&mut s);
    s.execute("select.set", &json!({"ids": [h.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 5})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let look = s.doc().unwrap().doc.node(h).unwrap().appearance.clone();
    let view = crate::ViewInfo { smart_guides: false, ..crate::ViewInfo::default() };
    s.select_tool("trimAtCrossings", view).unwrap();
    assert_eq!(s.tool_options_of("trimAtCrossings")["join"], json!(true));
    let click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 40.0, 100.0), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 40.0, 100.0), view).unwrap();
    };
    // On: the line keeps 100 to 300 as one path, running through the crossing at 200.
    let n = steps(&s);
    click(&mut s);
    assert_eq!(stack(&s), vec![h, v1, v2]);
    assert!(near(ends(&s, h).0, 100.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.set_tool_option_cmd(&json!({"key": "join", "value": "no"})).is_err());
    s.set_tool_option_cmd(&json!({"key": "join", "value": false})).unwrap();
    // Kept while another tool is active.
    s.select_tool("selection", view).unwrap();
    assert_eq!(s.tool_options_of("trimAtCrossings")["join"], json!(false));
    s.select_tool("trimAtCrossings", view).unwrap();
    // Off: 100 to 200 and 200 to 300, the first in the line's place and the second right above it.
    click(&mut s);
    assert_eq!(steps(&s), n + 1, "one undo step");
    let after = stack(&s);
    assert_eq!(after.len(), 4, "{after:?}");
    assert_eq!((after[0], after[2], after[3]), (h, v1, v2));
    assert!(near(ends(&s, h).0, 100.0, 100.0) && near(ends(&s, h).1, 200.0, 100.0));
    assert!(near(ends(&s, after[1]).0, 200.0, 100.0) && near(ends(&s, after[1]).1, 300.0, 100.0));
    for id in [h, after[1]] {
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance, look);
    }
    // One undo puts the line back whole.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stack(&s), vec![h, v1, v2]);
    assert!(near(ends(&s, h).0, 0.0, 100.0) && near(ends(&s, h).1, 300.0, 100.0));
}

/// `join: false` on closed paths, paths of several subpaths, compound path members and grouped paths: each stretch
/// left is a piece of its own, in the same container; with `join` left out the stretches left side by side stay
/// one piece.
#[test]
fn join_false_divides_what_is_left_at_every_crossing_in_closed_compound_and_grouped_paths() {
    // A square crossed by a line across and a line down: four stretches. Removing the top-left one leaves three,
    // joined into one open path by default and three paths without join.
    for join in [true, false] {
        let mut s = session();
        let sq = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.none", &json!({})).unwrap();
        line(&mut s, &[(50.0, 150.0), (250.0, 150.0)], false);
        line(&mut s, &[(150.0, 50.0), (150.0, 250.0)], false);
        let mut p = json!({"at": [125, 100]});
        if !join {
            p["join"] = json!(false);
        }
        let r = s.execute(TRIM, &p).unwrap();
        assert_eq!(r["removed"], json!(1));
        let pieces = ids(&r);
        assert_eq!(pieces.len(), if join { 1 } else { 3 }, "join {join}: {pieces:?}");
        assert_eq!(pieces[0], sq);
        assert!(pieces.iter().all(|id| path(&s, *id).subpaths.iter().all(|sp| !sp.closed)));
        // What is left is the same length either way: three quarters of the outline.
        let left: f64 = pieces.iter().map(|id| path_length(&s, *id)).sum();
        assert!((left - 300.0).abs() < 1e-6, "join {join}: {left}");
    }

    // A path of two subpaths, each a line across that an upright crosses twice: the pieces stay the path's subpaths.
    let mut s = session();
    let line_at = |y: f64| craft_geom::SubPath::polyline(&[Point::new(0.0, y), Point::new(300.0, y)], false);
    let two = s
        .edit("two", |d, _| {
            let layer = d.layers[0].id;
            let id = d.alloc_id();
            d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, PathData::new(vec![line_at(100.0), line_at(200.0)]), Default::default()))?;
            Ok(id)
        })
        .unwrap();
    line(&mut s, &[(100.0, 50.0), (100.0, 250.0)], false);
    line(&mut s, &[(200.0, 50.0), (200.0, 250.0)], false);
    assert_eq!(ids(&s.execute(TRIM, &json!({"at": [40, 100], "join": false})).unwrap()), vec![two]);
    assert_eq!(path(&s, two).subpaths.len(), 3, "100 to 200, 200 to 300, and the other subpath whole");

    // Compound path members and grouped paths: the pieces stay in the compound path or the group.
    let mut s = session();
    let a = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let b = line(&mut s, &[(0.0, 200.0), (300.0, 200.0)], false);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    line(&mut s, &[(100.0, 50.0), (100.0, 250.0)], false);
    line(&mut s, &[(200.0, 50.0), (200.0, 250.0)], false);
    let r = s.execute(TRIM, &json!({"rect": [20, 90, 20, 120], "join": false})).unwrap();
    assert_eq!(r["removed"], json!(2));
    let children = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().children().unwrap().len();
    assert_eq!((children(&s, compound), children(&s, group)), (2, 2));
}

/// The length of the path's outline.
fn path_length(s: &Session, id: NodeId) -> f64 {
    use craft_geom::kurbo::ParamCurveArclen;
    path(s, id).to_bezpath().segments().map(|seg| seg.arclen(1e-9)).sum()
}

/// The ends of each red path the tool shows.
fn highlighted(s: &mut Session, view: crate::ViewInfo) -> Vec<(Point, Point)> {
    use craft_geom::kurbo::ParamCurve;
    s.overlays(view)
        .into_iter()
        .filter_map(|o| match o {
            vectorcraft_tools::Overlay::Path { path, color, .. } if color == vectorcraft_tools::builder::HIGHLIGHT_RED => {
                let segs: Vec<_> = path.segments().collect();
                Some((segs.first()?.start(), segs.last()?.end()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn hovering_with_the_tool_shows_the_stretch_its_click_removes() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let (h, _, _) = across_and_uprights(&mut s);
    let hidden = line(&mut s, &[(0.0, 200.0), (300.0, 200.0)], false);
    set_flags(&mut s, hidden, false, false);
    let view = crate::ViewInfo { smart_guides: false, ..crate::ViewInfo::default() };
    s.select_tool("trimAtCrossings", view).unwrap();
    let n = steps(&s);
    // Over the middle of the line across: the stretch between the uprights, and nothing changes.
    s.pointer(&PointerEvent::new(PointerKind::Move, 150.0, 101.0), view).unwrap();
    let shown = highlighted(&mut s, view);
    assert!(matches!(shown.as_slice(), [(a, b)] if near(*a, 100.0, 100.0) && near(*b, 200.0, 100.0)), "{shown:?}");
    assert_eq!(steps(&s), n);
    // Over the hidden path and over empty canvas: nothing.
    s.pointer(&PointerEvent::new(PointerKind::Move, 150.0, 200.0), view).unwrap();
    assert!(highlighted(&mut s, view).is_empty());
    s.pointer(&PointerEvent::new(PointerKind::Move, 150.0, 250.0), view).unwrap();
    assert!(highlighted(&mut s, view).is_empty());
    // A click where the stretch was shown removes exactly it: the line keeps 0 to 100 and 200 to 300.
    s.pointer(&PointerEvent::new(PointerKind::Move, 150.0, 101.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 101.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 101.0), view).unwrap();
    assert_eq!(steps(&s), n + 1);
    assert!(near(ends(&s, h).0, 0.0, 100.0) && near(ends(&s, h).1, 100.0, 100.0));
    let rest = stack(&s).into_iter().find(|id| *id != h && path(&s, *id).subpaths.len() == 1 && near(ends(&s, *id).0, 200.0, 100.0));
    assert!(rest.is_some_and(|id| near(ends(&s, id).1, 300.0, 100.0)));
    assert!(highlighted(&mut s, view).is_empty(), "the edit drops the highlight");
}

/// The red paths the tool shows.
fn red(s: &mut Session, view: crate::ViewInfo) -> Vec<craft_geom::BezPath> {
    s.overlays(view)
        .into_iter()
        .filter_map(|o| match o {
            vectorcraft_tools::Overlay::Path { path, color, .. } if color == vectorcraft_tools::builder::HIGHLIGHT_RED => Some(path),
            _ => None,
        })
        .collect()
}

/// The length of every path in the first layer.
fn total_length(s: &Session) -> f64 {
    use craft_geom::kurbo::ParamCurveArclen;
    stack(s).into_iter().flat_map(|id| path(s, id).to_bezpath().segments().collect::<Vec<_>>()).map(|seg| seg.arclen(1e-9)).sum()
}

/// `act` removes exactly the red paths shown before it: the paths lose their length, and nothing
/// is left on the middle of any of them.
fn removes_what_was_shown(s: &mut Session, view: crate::ViewInfo, act: &dyn Fn(&mut Session)) {
    use craft_geom::kurbo::{ParamCurve, ParamCurveArclen};
    let shown = red(s, view);
    assert!(!shown.is_empty());
    let shown_length: f64 = shown.iter().flat_map(|p| p.segments().collect::<Vec<_>>()).map(|seg| seg.arclen(1e-9)).sum();
    let before = total_length(s);
    act(s);
    assert!((before - total_length(s) - shown_length).abs() < 1e-3, "{before} - {} != {shown_length}", total_length(s));
    for p in &shown {
        let segs: Vec<_> = p.segments().collect();
        let mid = segs[segs.len() / 2].eval(if segs.len() % 2 == 1 { 0.5 } else { 0.0 });
        let left = stack(s).into_iter().filter_map(|id| path(s, id).nearest(mid)).map(|n| n.4).fold(f64::INFINITY, f64::min);
        assert!(left > 0.5, "a path is left at {mid:?}");
    }
}

#[test]
fn what_the_tool_shows_before_a_click_or_a_release_is_what_the_command_removes() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let view = crate::ViewInfo { smart_guides: false, ..crate::ViewInfo::default() };
    let ev = |kind, x, y| PointerEvent::new(kind, x, y);
    let alt = Mods { alt: true, ..Mods::default() };
    let setup = || {
        let mut s = session();
        s.execute("shape.ellipse", &json!({"x": 100, "y": 50, "width": 200, "height": 100})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        line(&mut s, &[(50.0, 100.0), (350.0, 100.0)], false);
        // A Z whose first and last sides cross.
        line(&mut s, &[(0.0, 160.0), (100.0, 260.0), (100.0, 160.0), (0.0, 260.0)], false);
        s.select_tool("trimAtCrossings", view).unwrap();
        s
    };
    // A click on the ellipse's top, on the line inside it and on the Z's loop.
    for (x, y) in [(200.0, 51.0), (200.0, 101.0), (101.0, 210.0)] {
        let mut s = setup();
        s.pointer(&ev(PointerKind::Move, x, y), view).unwrap();
        removes_what_was_shown(&mut s, view, &|s| {
            s.pointer(&ev(PointerKind::Down, x, y), view).unwrap();
            s.pointer(&ev(PointerKind::Up, x, y), view).unwrap();
        });
    }
    // An Alt rectangle over the ellipse's left side and the line.
    let mut s = setup();
    s.pointer(&ev(PointerKind::Down, 90.0, 90.0).with_mods(alt), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 120.0, 110.0).with_mods(alt), view).unwrap();
    removes_what_was_shown(&mut s, view, &|s| {
        s.pointer(&ev(PointerKind::Up, 120.0, 110.0).with_mods(alt), view).unwrap();
    });
    // A freehand line through the ellipse's bottom and the Z's tail.
    let mut s = setup();
    s.pointer(&ev(PointerKind::Down, 200.0, 140.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 200.0, 170.0), view).unwrap();
    s.pointer(&ev(PointerKind::Drag, 10.0, 250.0), view).unwrap();
    removes_what_was_shown(&mut s, view, &|s| {
        s.pointer(&ev(PointerKind::Up, 10.0, 250.0), view).unwrap();
    });
}

#[test]
fn a_line_too_long_to_check_against_the_paths_is_refused() {
    let mut s = session();
    // A zigzag of 1,000 segments, and a line of 100,000 points inside its box that crosses none.
    let zigzag: Vec<(f64, f64)> = (0..=1000).map(|i| (i as f64 * 0.3, (i % 2) as f64 * 200.0)).collect();
    let z = line(&mut s, &zigzag, false);
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    let points: Vec<Value> = (0..100_000).map(|i| json!([150.0 + (i % 2) as f64 * 0.01, 150.0])).collect();
    let err = s.execute(TRIM, &json!({ "points": points })).unwrap_err().to_string();
    assert!(err.contains("too long"), "{err}");
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before);
    // A short line there is checked, and removes nothing.
    assert_eq!(s.execute(TRIM, &json!({"points": [[150.0, 150.0], [150.01, 150.0]]})).unwrap()["removed"], json!(0));
    assert!(exists(&s, z));
}

#[test]
fn bad_params_are_refused_and_change_nothing() {
    let mut s = session();
    across_and_uprights(&mut s);
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    for bad in [
        json!({}),
        json!({"at": null}),
        json!({"at": [150]}),
        json!({"at": [150, "y"]}),
        json!({"at": [150, 1e308]}),
        json!({"at": [150, 100], "tolerance": -1}),
        json!({"at": [150, 100], "tolerance": 101}),
        json!({"at": [150, 100], "tolerance": "3"}),
        json!({"at": [150, 100], "rect": [140, 90, 20, 40]}),
        json!({"rect": [140, 90, 20]}),
        json!({"rect": "all"}),
        json!({"rect": [0, 0, 1e9, 5]}),
        json!({"points": [[150, 80]]}),
        json!({"points": [[150, 80], [150]]}),
        json!({"points": "x"}),
        json!({"points": [[150, 80], [150, 130]], "at": [1, 2]}),
        json!({"at": [150, 100], "join": "no"}),
        json!({"rect": [140, 90, 20, 40], "join": 0}),
    ] {
        assert!(s.execute(TRIM, &bad).is_err(), "{bad}");
    }
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before);
}

#[test]
fn a_line_ending_on_a_curve_that_was_cut_still_divides_it_there() {
    // An open egg-shaped curve, lines across it whose stubs on the left are trimmed away, so each
    // line ends on the curve, and the curve's bottom trimmed off below the last line, which cuts
    // its segments there. A click on the curve between the last two lines removes only that
    // stretch: the lines' ends on it still divide it, however the curve was cut. Twenty placements,
    // as how near a cut end lies to the curve depends on the coordinates.
    for shift in 0..20 {
        let dx = shift as f64 * 7.31;
        let mut s = session();
        let egg = json!({"anchors": [
            {"x": 160.0 + dx, "y": 40.0, "out": [110.0 + dx, 80.0]},
            {"x": 92.3 + dx, "y": 190.7, "in": [88.0 + dx, 140.0], "out": [97.0 + dx, 240.0]},
            {"x": 170.0 + dx, "y": 268.0, "in": [130.0 + dx, 265.0], "out": [210.0 + dx, 271.0]},
            {"x": 236.4 + dx, "y": 170.2, "in": [238.0 + dx, 230.0], "out": [233.0 + dx, 110.0]},
            {"x": 150.0 + dx, "y": 20.0, "in": [200.0 + dx, 40.0]}
        ], "closed": false});
        let egg = NodeId(s.execute("path.create", &egg).unwrap()["id"].as_u64().unwrap());
        s.execute("select.none", &json!({})).unwrap();
        let ys: Vec<f64> = (0..8).map(|k| 70.0 + k as f64 * 23.17 + shift as f64 * 0.37).collect();
        let lines: Vec<NodeId> = ys.iter().map(|y| line(&mut s, &[(40.0 + dx, *y), (300.0 + dx, *y)], false)).collect();
        for y in &ys {
            assert_eq!(s.execute(TRIM, &json!({"at": [50.0 + dx, y], "tolerance": 0.5})).unwrap()["removed"], json!(1));
        }
        assert_eq!(s.execute(TRIM, &json!({"at": [170.0 + dx, 268.0], "tolerance": 0.5})).unwrap()["removed"], json!(1));
        let start = |id: NodeId| path(&s, id).subpaths[0].anchors[0].p;
        let ends: Vec<Point> = lines.iter().map(|id| start(*id)).collect();
        // Off every path but the lines: the curve's pieces.
        let off_curve = |s: &Session, p: Point| {
            stack(s).into_iter().filter(|id| !lines.contains(id)).filter_map(|id| path(s, id).nearest(p)).map(|n| n.4).fold(f64::INFINITY, f64::min)
        };
        let (a, b) = (ends[6], ends[7]);
        let click = path(&s, egg).nearest(a.midpoint(b)).unwrap().3;
        assert!(off_curve(&s, a) < 1e-3 && off_curve(&s, click) < 1e-3);
        assert_eq!(s.execute(TRIM, &json!({"at": [click.x, click.y], "tolerance": 0.5})).unwrap()["removed"], json!(1));
        assert!(off_curve(&s, click) > 0.5, "{shift}: the stretch clicked is left");
        for (k, e) in ends.iter().enumerate().take(7) {
            assert!(off_curve(&s, *e) < 1e-3, "{shift}: the curve no longer reaches line {k}'s end");
        }
    }
}

/// A + of two lines crossing at (100, 100): `h` across from x = 0 to 200, `v` down from y = 0 to 200.
fn plus(s: &mut Session) -> (NodeId, NodeId) {
    let h = line(s, &[(0.0, 100.0), (200.0, 100.0)], false);
    let v = line(s, &[(100.0, 0.0), (100.0, 200.0)], false);
    (h, v)
}

fn anchors(s: &Session, id: NodeId) -> Vec<Point> {
    path(s, id).subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect()
}

/// Whether the path's only subpath is open and runs through the points, one way or the other.
fn runs_through(s: &Session, id: NodeId, pts: &[(f64, f64)]) -> bool {
    let p = path(s, id);
    if p.subpaths.len() != 1 || p.subpaths[0].closed {
        return false;
    }
    let got = anchors(s, id);
    let fits = |order: &mut dyn Iterator<Item = &(f64, f64)>| got.len() == pts.len() && got.iter().zip(order).all(|(g, (x, y))| near(*g, *x, *y));
    fits(&mut pts.iter()) || fits(&mut pts.iter().rev())
}

#[test]
fn a_new_end_joins_an_end_already_there_and_that_path_keeps_its_place() {
    let mut s = session();
    let (h, v) = plus(&mut s);
    // The right arm goes: h now ends at the crossing, where v runs on, so nothing joins.
    let r = s.execute(TRIM, &json!({"at": [150, 100], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(0), "{r}");
    // The top arm goes: v's new end lies on h's end, so they become one corner path, h's.
    let n = steps(&s);
    let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    assert!(exists(&s, h) && !exists(&s, v), "the path that was there keeps its id");
    assert!(runs_through(&s, h, &[(0.0, 100.0), (100.0, 100.0), (100.0, 200.0)]), "{:?}", anchors(&s, h));
    assert_eq!(ids(&r), vec![h]);
    assert_eq!(steps(&s), n + 1, "the trim and the join are one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(exists(&s, h) && exists(&s, v));
}

#[test]
fn without_join_the_ends_stay_apart() {
    let mut s = session();
    let (h, v) = plus(&mut s);
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    let r = s.execute(TRIM, &json!({"at": [100, 50]})).unwrap();
    assert!(r.get("joined").is_none(), "{r}");
    assert!(exists(&s, h) && exists(&s, v));
}

#[test]
fn one_pick_that_takes_two_arms_joins_the_two_that_are_left() {
    let mut s = session();
    let (h, v) = plus(&mut s);
    // A line across the right arm and the top arm, missing the crossing.
    let r = s.execute(TRIM, &json!({"points": [[150, 120], [150, 80], [120, 50], [80, 50]], "joinEnds": true})).unwrap();
    assert_eq!(r["removed"], json!(2), "{r}");
    assert_eq!(r["joined"], json!(1), "{r}");
    let left: Vec<NodeId> = [h, v].into_iter().filter(|i| exists(&s, *i)).collect();
    assert_eq!(left.len(), 1, "two new ends joined into one path");
    assert!(runs_through(&s, left[0], &[(0.0, 100.0), (100.0, 100.0), (100.0, 200.0)]), "{:?}", anchors(&s, left[0]));
    assert_eq!(left[0], h, "of two new ends, the lower path keeps its look");
}

#[test]
fn same_layer_and_same_style_keep_ends_apart() {
    // On different layers: no join by default, a join with sameLayer off.
    for same_layer in [true, false] {
        let mut s = session();
        let h = line(&mut s, &[(0.0, 100.0), (200.0, 100.0)], false);
        s.execute("layer.new", &json!({})).unwrap();
        let v = line(&mut s, &[(100.0, 0.0), (100.0, 200.0)], false);
        {
            let d = &s.doc().unwrap().doc;
            assert_ne!(d.layer_of(h), d.layer_of(v), "the test needs two layers");
        }
        s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
        let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": {"sameLayer": same_layer}})).unwrap();
        assert_eq!(r["joined"], json!(if same_layer { 0 } else { 1 }), "sameLayer {same_layer}: {r}");
    }
    // Looking different: a join unless sameStyle is on.
    for same_style in [true, false] {
        let mut s = session();
        let (h, v) = plus(&mut s);
        s.edit("look", |d, _| {
            d.node_mut(v).unwrap().opacity = 0.5;
            Ok(())
        })
        .unwrap();
        s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
        let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": {"sameStyle": same_style}})).unwrap();
        assert_eq!(r["joined"], json!(if same_style { 0 } else { 1 }), "sameStyle {same_style}: {r}");
        assert!(exists(&s, h));
    }
}

#[test]
fn the_two_ends_of_one_path_close_it() {
    let mut s = session();
    // A bow-tie crossing itself at (100, 100): a left loop and a right loop.
    let p = line(&mut s, &[(0.0, 0.0), (200.0, 200.0), (200.0, 0.0), (0.0, 200.0)], true);
    let r = s.execute(TRIM, &json!({"at": [200, 100], "joinEnds": true})).unwrap();
    assert_eq!(r["removed"], json!(1), "{r}");
    assert_eq!(r["joined"], json!(1), "{r}");
    // The left loop is left, its two ends at the crossing joined: closed again.
    let pd = path(&s, p);
    assert_eq!(pd.subpaths.len(), 1, "{pd:?}");
    assert!(pd.subpaths[0].closed, "{pd:?}");
    assert!(anchors(&s, p).iter().all(|q| q.x <= 100.0 + 1e-6), "only the left loop is left: {:?}", anchors(&s, p));
}

/// A pick that leaves only a middle stretch whose two new ends each lie on the end of another path:
/// both join, though the first join carries the second new end onto the path it joined.
#[test]
fn both_new_ends_of_a_piece_join_the_paths_at_them() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let left = line(&mut s, &[(100.0, 0.0), (100.0, 100.0)], false);
    let right = line(&mut s, &[(200.0, 0.0), (200.0, 100.0)], false);
    let r = s.execute(TRIM, &json!({"points": [[50, 80], [50, 120], [250, 120], [250, 80]], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(2), "{r}");
    let kept: Vec<NodeId> = [h, left, right].into_iter().filter(|id| exists(&s, *id)).collect();
    let [one] = kept.as_slice() else { panic!("one path left: {kept:?}") };
    assert!(runs_through(&s, *one, &[(100.0, 0.0), (100.0, 100.0), (200.0, 100.0), (200.0, 0.0)]), "{:?}", anchors(&s, *one));
}

/// A selected path's piece joined into a path that wasn't selected: the joined path is selected.
#[test]
fn a_path_that_takes_in_a_selected_piece_is_selected() {
    let mut s = session();
    let (h, v) = plus(&mut s);
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    s.execute("select.set", &json!({"ids": [v.0]})).unwrap();
    let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    assert!(exists(&s, h) && !exists(&s, v));
    assert_eq!(s.doc().unwrap().selection.objects, [h]);
}

/// A selected path whose piece with a new id is joined into a path that wasn't selected: that path
/// is selected, whichever piece the new id went to.
#[test]
fn a_path_that_takes_in_a_new_piece_of_a_selected_path_is_selected() {
    for (stub, upright) in [(200.0, 100.0), (100.0, 200.0)] {
        let mut s = session();
        let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
        line(&mut s, &[(upright, 50.0), (upright, 150.0)], false);
        // Ends on the line, so its end is where a new end of the line comes.
        let end = line(&mut s, &[(stub, 0.0), (stub, 100.0)], false);
        s.execute("select.set", &json!({"ids": [h.0]})).unwrap();
        let r = s.execute(TRIM, &json!({"at": [150, 100], "joinEnds": true})).unwrap();
        assert_eq!(r["joined"], json!(1), "{r}");
        let sel = s.doc().unwrap().selection.objects.clone();
        assert!(exists(&s, end) && sel.contains(&end), "stub at {stub}: {sel:?}");
        assert_eq!(sel.len(), 2, "the line's other piece and the joined path: {sel:?}");
    }
}

/// A trim that would make more joins than one trim may stops joining at the limit, says so, and
/// leaves a consistent drawing: every join made is whole, the other new ends stay open where the
/// trim left them, and one undo takes it all back.
#[test]
fn joining_stops_at_its_limit_and_leaves_the_rest_open() {
    let mut s = session();
    let n = super::join::MAX_JOINS + 100;
    // Each unit: `h` across from x = 0 to 4 and `v` up from h's middle, ending on it.
    let units: Vec<(NodeId, NodeId)> = (0..n)
        .map(|k| {
            let y = 10.0 + 10.0 * k as f64;
            (line(&mut s, &[(0.0, y), (4.0, y)], false), line(&mut s, &[(2.0, y), (2.0, y - 4.0)], false))
        })
        .collect();
    // A thin rectangle down every unit's right half: each h loses it and its new end lies on v's end.
    let r = s.execute(TRIM, &json!({"rect": [3.0, 0.0, 0.5, 20.0 + 10.0 * n as f64], "joinEnds": true})).unwrap();
    assert_eq!(r["removed"], json!(n), "the trim itself is whole");
    assert_eq!(r["joined"], json!(super::join::MAX_JOINS), "{}", r["joined"]);
    assert_eq!(r["joinLimit"], json!(true));
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("left open")), "the tool's status bar says so: {r}");
    let (mut joined, mut open) = (0, 0);
    for (k, (h, v)) in units.iter().enumerate() {
        let y = 10.0 + 10.0 * k as f64;
        if exists(&s, *h) && exists(&s, *v) {
            // Not reached: both still there, h ending at the cut, apart from v.
            open += 1;
            assert!(near(ends(&s, *h).1, 2.0, y), "unit {k}: {:?}", ends(&s, *h));
            assert_eq!(path(&s, *h).subpaths.len(), 1);
        } else {
            // Joined into one path of one open subpath through the corner.
            joined += 1;
            let left = if exists(&s, *h) { *h } else { *v };
            assert_eq!(path(&s, left).subpaths.len(), 1, "unit {k}");
            assert!(runs_through(&s, left, &[(0.0, y), (2.0, y), (2.0, y - 4.0)]), "unit {k}: {:?}", anchors(&s, left));
        }
    }
    assert_eq!((joined, open), (super::join::MAX_JOINS, 100));
    s.execute("edit.undo", &json!({})).unwrap();
    // The trim is undone too, not only the joins: each h runs to x = 4 again (review #11545).
    for (k, (h, v)) in units.iter().enumerate() {
        let y = 10.0 + 10.0 * k as f64;
        assert!(exists(&s, *h) && exists(&s, *v) && path(&s, *h).subpaths[0].anchors.len() == 2, "unit {k}");
        assert!(near(ends(&s, *h).0, 0.0, y) && near(ends(&s, *h).1, 4.0, y), "unit {k}: {:?}", ends(&s, *h));
    }
}

/// Below the limits a trim says nothing of them.
#[test]
fn a_trim_within_the_limits_does_not_say_joinlimit() {
    let mut s = session();
    plus(&mut s);
    s.execute(TRIM, &json!({"at": [150, 100], "joinEnds": true})).unwrap();
    let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1));
    assert!(r.get("joinLimit").is_none(), "{r}");
}

/// The places a trim joins ends at are counted once per spot, and at most MAX_PLACES of them.
#[test]
fn join_places_are_each_counted_once_and_bounded() {
    use craft_geom::Point;
    let (p, more) = super::join::places([Point::new(1.0, 1.0), Point::new(1.0, 1.0), Point::new(5.0, 1.0)]);
    assert_eq!((p.len(), more), (2, false));
    let many = (0..super::join::MAX_PLACES + 1).map(|i| Point::new(i as f64, 0.0));
    let (p, more) = super::join::places(many);
    assert_eq!((p.len(), more), (super::join::MAX_PLACES, true));
}

/// The tool's Join Cut Ends option, off by default, sends `joinEnds` with its trims.
#[test]
fn the_tools_join_ends_option_joins_what_its_click_leaves() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let (h, v) = plus(&mut s);
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    let view = crate::ViewInfo { smart_guides: false, ..crate::ViewInfo::default() };
    s.select_tool("trimAtCrossings", view).unwrap();
    assert_eq!(s.tool_options_of("trimAtCrossings")["joinEnds"], json!(false));
    let click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 50.0), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 50.0), view).unwrap();
    };
    click(&mut s);
    assert!(exists(&s, h) && exists(&s, v), "off: the ends stay apart");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.set_tool_option_cmd(&json!({"key": "joinEnds", "value": 1})).is_err());
    s.set_tool_option_cmd(&json!({"key": "joinEnds", "value": true})).unwrap();
    click(&mut s);
    assert!(exists(&s, h) && !exists(&s, v), "on: v's new end joins h's end");
}

/// A path made from the SVG path data `d`, which may hold several subpaths.
fn svg(s: &mut Session, d: &str) -> NodeId {
    NodeId(s.execute("path.create", &json!({ "anchors": [], "d": d })).unwrap()["id"].as_u64().unwrap())
}

/// Review #11545: a path a join turns round loses the anchors direct-selected on it, which
/// would name other points after the join.
#[test]
fn a_path_a_join_turns_round_loses_its_direct_selected_anchors() {
    let mut s = session();
    // h runs from the crossing to the left, so the join turns it round.
    let h = line(&mut s, &[(100.0, 100.0), (0.0, 100.0)], false);
    let v = line(&mut s, &[(100.0, 0.0), (100.0, 200.0)], false);
    s.execute("select.anchors", &json!({"id": h.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    assert!(exists(&s, h) && !exists(&s, v));
    assert!(!s.doc().unwrap().selection.anchors.contains_key(&h), "{:?}", s.doc().unwrap().selection.anchors);
}

/// Review #11545: two cut places in one grid cell but further apart than the join reach are
/// both kept.
#[test]
fn cut_places_in_one_cell_are_both_kept() {
    use craft_geom::Point;
    let (p, more) = super::join::places([Point::new(0.00001, 0.00001), Point::new(0.00099, 0.00099), Point::new(0.00099, 0.00099)]);
    assert_eq!((p.len(), more), (2, false), "only the very same point counts once");
}

/// Review #11545: an open member of a compound clipping path is not joined to a cut end that
/// lies on its end; the mask stays as it was.
#[test]
fn a_cut_end_does_not_join_a_member_of_a_compound_clipping_path() {
    let mut s = session();
    let art = line(&mut s, &[(50.0, 50.0), (250.0, 50.0), (250.0, 250.0), (50.0, 250.0)], true);
    let m1 = line(&mut s, &[(100.0, 100.0), (160.0, 160.0)], false);
    let m2 = line(&mut s, &[(60.0, 200.0), (90.0, 230.0)], false);
    s.execute("select.set", &json!({"ids": [m1.0, m2.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let mask = s.doc().unwrap().selection.objects[0];
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    // A plus whose right arm goes: h's new end lies on the mask member's end at (100, 100).
    let (h, _) = plus(&mut s);
    let before = path(&s, m1);
    let r = s.execute(TRIM, &json!({"at": [150, 100], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(0), "{r}");
    assert!(exists(&s, h));
    assert_eq!(path(&s, m1), before, "the mask member is unchanged");
}

/// Review #11545 (major): a subpath the trim leaves whole keeps its ends as they were: an end of
/// it at the open end a removed stretch ran to is not new, and does not join there.
#[test]
fn an_untouched_subpath_does_not_join_at_an_open_end_a_stretch_ran_to() {
    let mut s = session();
    // Two subpaths: A runs right from (0, 10), B down from the same point.
    let ab = svg(&mut s, "M0 10 L40 10 M0 10 L0 50");
    line(&mut s, &[(20.0, 0.0), (20.0, 30.0)], false);
    // Another path ending at (0, 10).
    let c = line(&mut s, &[(0.0, 10.0), (-30.0, 10.0)], false);
    // A's stretch from its open end at (0, 10) to the crossing at x = 20 goes.
    let r = s.execute(TRIM, &json!({"at": [10, 10], "joinEnds": true})).unwrap();
    assert_eq!(r["removed"], json!(1), "{r}");
    assert_eq!(r["joined"], json!(0), "B is not cut: {r}");
    assert!(exists(&s, c) && exists(&s, ab));
    assert_eq!(path(&s, ab).subpaths.len(), 2);
}

/// Review #11545: a path of two subpaths that each get a new end on another path's end joins
/// both: the path keeps its other subpath after the first join, and that subpath's end still
/// takes part.
#[test]
fn both_subpaths_of_one_path_join_where_they_were_cut() {
    let mut s = session();
    let h1 = line(&mut s, &[(0.0, 100.0), (100.0, 100.0)], false);
    let h2 = line(&mut s, &[(300.0, 100.0), (400.0, 100.0)], false);
    let p = svg(&mut s, "M100 0 L100 200 M400 0 L400 200");
    // A rectangle across both upper halves: each subpath's new end lies on an h's end.
    let r = s.execute(TRIM, &json!({"rect": [95, 40, 310, 20], "joinEnds": true})).unwrap();
    assert_eq!(r["removed"], json!(2), "{r}");
    assert_eq!(r["joined"], json!(2), "{r}");
    assert!(exists(&s, h1) && exists(&s, h2) && !exists(&s, p));
    assert!(runs_through(&s, h1, &[(0.0, 100.0), (100.0, 100.0), (100.0, 200.0)]), "{:?}", anchors(&s, h1));
    assert!(runs_through(&s, h2, &[(300.0, 100.0), (400.0, 100.0), (400.0, 200.0)]), "{:?}", anchors(&s, h2));
}

/// Review #11545: the ends looked at by lookups count against a limit too; past it the joining
/// stops and says so.
#[test]
fn the_ends_looked_at_count_against_a_limit() {
    let mut s = session();
    plus(&mut s);
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    let r = s.execute(TRIM, &json!({"at": [100, 50]})).unwrap();
    let fresh: Vec<NodeId> = ids(&r);
    s.execute("edit.undo", &json!({})).unwrap();
    // Weld by hand after the same trim, with room to look at one end only.
    s.execute(TRIM, &json!({"at": [100, 50]})).unwrap();
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(100.0, 100.0)];
    // Room for the two ends near the place the index finds, none for a lookup.
    let tight = super::join::Limits { scanned: 2, ..super::join::Limits::TRIM };
    // Both ends of each piece the trim left, as new.
    let new: std::collections::HashSet<super::join::End> = fresh.iter().flat_map(|id| [(*id, 0, true), (*id, 0, false)]).collect();
    let w = super::join::weld(&mut d, None, &at, new.clone(), Default::default(), rule, tight).unwrap();
    assert!(w.limited && w.count == 0, "{w:?}");
    assert_eq!(w.scanned, 2, "the index is built, and the lookup stops at the limit without reading the cell: {w:?}");
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, super::join::Limits::TRIM).unwrap();
    assert!(!w.limited && w.count == 1, "{w:?}");
}

/// Review #11545: every pair of ends looked at counts against the pair limit, also two too far
/// apart to join (both near the place, not near each other).
#[test]
fn pairs_too_far_apart_to_join_count_against_the_limit() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 100.0), (99.9991, 100.0)], false);
    line(&mut s, &[(100.0009, 100.0), (200.0, 100.0)], false);
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(100.0, 100.0)];
    let new: std::collections::HashSet<super::join::End> = [(a, 0, false)].into_iter().collect();
    let none = super::join::Limits { pairs: 0, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut d, None, &at, new.clone(), Default::default(), rule, none).unwrap();
    assert!(w.limited && w.count == 0, "the one pair looked at is past a limit of none: {w:?}");
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, super::join::Limits::TRIM).unwrap();
    assert!(!w.limited && w.count == 0, "too far apart to join: {w:?}");
}

/// Review #11545: a cut end is new even where another subpath of the same path already ends:
/// cuts are known by the subpath they were made in, not by position.
#[test]
fn a_cut_end_at_another_subpaths_end_still_joins() {
    let mut s = session();
    // A horizontal subpath through (20, 10), and a diagonal one starting there.
    let p = svg(&mut s, "M0 10 L20 10 L40 10 M20 10 L50 40");
    line(&mut s, &[(20.0, 0.0), (20.0, 20.0)], false);
    // The stretch from the open end at (0, 10) to the crossing at x = 20 goes: the horizontal's new
    // end at (20, 10) lies on the diagonal's start.
    let r = s.execute(TRIM, &json!({"at": [10, 10], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    assert_eq!(path(&s, p).subpaths.len(), 1);
    assert!(runs_through(&s, p, &[(40.0, 10.0), (20.0, 10.0), (50.0, 40.0)]), "{:?}", anchors(&s, p));
}

/// Review #11545: a subpath that comes back to its own start and is cut there leaves a new end,
/// told by its place along the subpath, not by its coordinates.
#[test]
fn a_cut_where_a_subpath_returns_to_its_start_still_joins() {
    let mut s = session();
    let p = svg(&mut s, "M0 0 L10 0 L10 10 L-10 -10");
    let e = line(&mut s, &[(-20.0, 0.0), (0.0, 0.0)], false);
    // The stretch from the start round to (0, 0) goes: the piece left starts at (0, 0), a cut.
    let r = s.execute(TRIM, &json!({"at": [5, 5], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    let joined = if exists(&s, e) { e } else { p };
    assert!(runs_through(&s, joined, &[(-20.0, 0.0), (0.0, 0.0), (-10.0, -10.0)]), "{:?}", anchors(&s, joined));
}

/// Review #11545: a piece of a member of a selected compound path that a join takes into an
/// unselected path leaves that path selected, so the selection still holds the art.
#[test]
fn a_path_taking_in_a_selected_compound_members_piece_is_selected() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (200.0, 100.0)], false);
    let far = line(&mut s, &[(0.0, 400.0), (50.0, 400.0)], false);
    s.execute("select.set", &json!({"ids": [h.0, far.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let v = line(&mut s, &[(100.0, 100.0), (100.0, 200.0)], false);
    s.execute("select.set", &json!({"ids": [compound.0]})).unwrap();
    let r = s.execute(TRIM, &json!({"at": [150, 100], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    let sel = s.doc().unwrap().selection.objects.clone();
    assert!(exists(&s, v) && sel.contains(&v), "the path that took the piece in is selected: {sel:?}");
    assert!(sel.contains(&compound), "the compound path stays selected: {sel:?}");
}

/// Review #11545: a path selected through a selected group that a join takes in, though the trim
/// left it whole and its first partner was unselected, leaves the path that ends up with it selected.
#[test]
fn a_path_taking_in_an_untrimmed_path_of_a_selected_group_is_selected() {
    let mut s = session();
    line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let left = line(&mut s, &[(100.0, 0.0), (100.0, 100.0)], false);
    let right = line(&mut s, &[(200.0, 0.0), (200.0, 100.0)], false);
    let far = line(&mut s, &[(0.0, 400.0), (50.0, 400.0)], false);
    s.execute("select.set", &json!({"ids": [left.0, far.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    let r = s.execute(TRIM, &json!({"points": [[50, 80], [50, 120], [250, 120], [250, 80]], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(2), "{r}");
    let sel = s.doc().unwrap().selection.objects.clone();
    assert!(!exists(&s, left) && exists(&s, right), "the right stub took in the left one");
    assert!(sel.contains(&right) && sel.contains(&group), "{sel:?}");
}

/// Review #11545: with sameStyle, members of compound paths are compared by the compound paths'
/// look, the one drawn.
#[test]
fn same_style_compares_compound_members_by_their_compound_path() {
    for same in [true, false] {
        let mut s = session();
        let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
        let far = line(&mut s, &[(0.0, 400.0), (50.0, 400.0)], false);
        s.execute("select.set", &json!({"ids": [h.0, far.0]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        let v = line(&mut s, &[(100.0, 100.0), (100.0, 200.0)], false);
        let far2 = line(&mut s, &[(400.0, 400.0), (450.0, 400.0)], false);
        s.execute("select.set", &json!({"ids": [v.0, far2.0]})).unwrap();
        let b = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        if !same {
            s.edit("look", |d, _| {
                d.node_mut(b).unwrap().opacity = 0.5;
                Ok(())
            })
            .unwrap();
        }
        s.execute("select.none", &json!({})).unwrap();
        let r = s.execute(TRIM, &json!({"at": [150, 100], "joinEnds": {"sameStyle": true}})).unwrap();
        assert_eq!(r["joined"], json!(if same { 1 } else { 0 }), "same look {same}: {r}");
    }
}

/// Review #11545: a new end that can join an end that was there before does, though another new end
/// within reach of it comes first in paint order.
#[test]
fn a_new_end_joins_an_old_end_before_another_new_one() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 100.0), (100.0, 100.0)], false);
    let b = line(&mut s, &[(200.0, 100.0008), (100.0, 100.0008)], false);
    let c = line(&mut s, &[(100.0, 200.0), (100.0, 100.0016)], false);
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(100.0, 100.0), craft_geom::Point::new(100.0, 100.0008)];
    let new: std::collections::HashSet<super::join::End> = [(a, 0, false), (b, 0, false)].into_iter().collect();
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, super::join::Limits::TRIM).unwrap();
    assert_eq!(w.count, 1, "{w:?}");
    let count = |id| d.node(id).and_then(|n| n.path_data()).map(|p| p.subpaths[0].anchors.len());
    assert_eq!((count(a), count(b), count(c)), (Some(2), None, Some(3)), "b joined c, a stays open: {w:?}");
}

/// Review #11545: the ends a join puts back are checked against the limit before it is made, so a
/// join that would pass it is not made, and the result says so.
#[test]
fn a_join_that_would_pass_the_reindex_limit_is_not_made() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 100.0), (100.0, 100.0)], false);
    // Within reach but not on it: a join would snap a's end onto b's.
    let b = line(&mut s, &[(100.0005, 100.0), (200.0, 200.0)], false);
    let base: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(100.0, 100.0)];
    let new: std::collections::HashSet<super::join::End> = [(a, 0, false)].into_iter().collect();
    let tight = super::join::Limits { reindexed: 1, ..super::join::Limits::TRIM };
    let mut limited = base.clone();
    let w = super::join::weld(&mut limited, None, &at, new.clone(), Default::default(), rule, tight).unwrap();
    assert!(w.limited && w.count == 0, "{w:?}");
    // Nothing moved: no end was snapped before the limit was checked.
    for id in [a, b] {
        assert_eq!(limited.node(id).and_then(|n| n.path_data()), base.node(id).and_then(|n| n.path_data()), "{id:?}");
    }
    // Room for the ends of both paths: the join is made.
    let exact = super::join::Limits { reindexed: 4, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut base.clone(), None, &at, new, Default::default(), rule, exact).unwrap();
    assert!(!w.limited && w.count == 1, "{w:?}");
}

/// Pre-review: with `join: false`, ends where a path is only divided at a crossing are not cut ends,
/// so another path's cut at the same place does not weld them back together.
#[test]
fn ends_join_false_only_divided_are_not_welded() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    // Both uprights cross h and look different from it, so no end of theirs may join h's.
    let low = line(&mut s, &[(100.0, 90.0), (100.0, 150.0)], false);
    let up = line(&mut s, &[(200.0, 0.0), (200.0, 200.0)], false);
    s.edit("look", |d, _| {
        d.node_mut(low).unwrap().opacity = 0.5;
        d.node_mut(up).unwrap().opacity = 0.5;
        Ok(())
    })
    .unwrap();
    // One line through h left of x = 100 and the upright above h.
    let pick = json!({"points": [[50, 90], [50, 110], [50, 60], [210, 60]], "join": false, "joinEnds": {"sameStyle": true}});
    let r = s.execute(TRIM, &pick).unwrap();
    assert_eq!(r["removed"], json!(2), "{r}");
    assert_eq!(r["joined"], json!(0), "the pieces of h at x = 200 stay apart: {r}");
    // h is left as two pieces, x = 100 to 200 and 200 to 300, still apart.
    let pieces: usize = ids(&r).into_iter().filter(|id| exists(&s, *id)).map(|id| path(&s, id).subpaths.len()).sum();
    assert!(exists(&s, h) && pieces >= 2, "{r}");
}

/// Pre-review: a path that gives one of several subpaths to a join is still there, and listed.
#[test]
fn a_path_giving_one_of_its_subpaths_to_a_join_stays_in_ids() {
    let mut s = session();
    line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let left = svg(&mut s, "M100 0 L100 100 M350 250 L380 250");
    let right = line(&mut s, &[(200.0, 0.0), (200.0, 100.0)], false);
    let r = s.execute(TRIM, &json!({"points": [[50, 80], [50, 120], [250, 120], [250, 80]], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(2), "{r}");
    assert!(exists(&s, left) && exists(&s, right), "{r}");
    let listed = ids(&r);
    assert!(listed.contains(&left) && listed.contains(&right), "{r}");
}

/// Pre-review: a join that moves a path onto a locked artboard leaves it there: no later join
/// changes it.
#[test]
fn a_path_a_join_moves_onto_a_locked_artboard_takes_no_further_join() {
    let mut s = session();
    let a = line(&mut s, &[(1100.0, 1100.0), (1100.0, 1300.0)], false);
    let b = line(&mut s, &[(1300.0, 1100.0), (1100.0, 1100.0)], false);
    let c = line(&mut s, &[(1000.0, 1300.0), (1100.0, 1300.0)], false);
    s.execute("artboard.new", &json!({"x": 1150, "y": 1150, "width": 100, "height": 100})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    assert!([a, b, c].iter().all(|id| d.is_editable(*id)), "each is off the locked artboard");
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(1100.0, 1100.0), craft_geom::Point::new(1100.0, 1300.0)];
    let new: std::collections::HashSet<super::join::End> = [(a, 0, true), (a, 0, false)].into_iter().collect();
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, super::join::Limits::TRIM).unwrap();
    assert_eq!(w.count, 1, "{w:?}");
    let count = |id| d.node(id).and_then(|n| n.path_data()).map(|p| p.subpaths[0].anchors.len());
    assert_eq!(count(c), Some(2), "c is left as it was: {w:?}");
}

/// Pre-review: with `join: false`, an end where the trim only divided a path is not an end that was
/// there before either: a cut end at that place joins the path whose end was there, as with `join`
/// on.
#[test]
fn a_cut_end_joins_an_old_end_not_one_the_trim_only_divided() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let low = line(&mut s, &[(100.0, 90.0), (100.0, 150.0)], false);
    let up = line(&mut s, &[(200.0, 0.0), (200.0, 200.0)], false);
    s.edit("look", |d, _| {
        d.node_mut(low).unwrap().opacity = 0.5;
        Ok(())
    })
    .unwrap();
    // Untouched, ending where the upright crosses h.
    let o = line(&mut s, &[(250.0, 150.0), (200.0, 100.0)], false);
    let pick = json!({"points": [[50, 90], [50, 110], [50, 60], [210, 60]], "join": false, "joinEnds": {"sameStyle": true}});
    let r = s.execute(TRIM, &pick).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    // The upright's cut end joined o (o keeps its place), not a piece of h.
    assert!(exists(&s, o) && !exists(&s, up), "{r}");
    assert!(runs_through(&s, o, &[(250.0, 150.0), (200.0, 100.0), (200.0, 200.0)]), "{:?}", anchors(&s, o));
    assert!(exists(&s, h));
}

/// Pre-review: only ends near a cut place are indexed and count against the limit on ends looked at;
/// a path's far ends do not.
#[test]
fn only_ends_near_the_cut_places_are_indexed() {
    let mut s = session();
    let far: String = (0..10).map(|k| format!(" M{} 250 L{} 250", 300 + 10 * k, 305 + 10 * k)).collect();
    svg(&mut s, &format!("M0 100 L100 100{far}"));
    line(&mut s, &[(100.0005, 100.0), (200.0, 200.0)], false);
    let d = &s.doc().unwrap().doc;
    let at = [craft_geom::Point::new(100.0, 100.0)];
    assert!(super::join::index_fits(d, &at, 2), "the two ends at the place, not the 20 far ones");
    assert!(!super::join::index_fits(d, &at, 1));
}

/// Pre-review: putting a joined path's ends back walks all its subpaths, so each join is charged
/// two ends per subpath of both paths before it is made, far subpaths included.
#[test]
fn a_join_is_charged_for_every_subpath_it_walks() {
    let mut s = session();
    let far: String = (0..10).map(|k| format!(" M{} 250 L{} 250", 300 + 10 * k, 305 + 10 * k)).collect();
    let a = svg(&mut s, &format!("M0 100 L100 100{far}"));
    line(&mut s, &[(100.0005, 100.0), (200.0, 200.0)], false);
    let base: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(100.0, 100.0)];
    let new: std::collections::HashSet<super::join::End> = [(a, 0, false)].into_iter().collect();
    // 11 subpaths and 1: 24 ends walked.
    let short = super::join::Limits { reindexed: 23, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut base.clone(), None, &at, new.clone(), Default::default(), rule, short).unwrap();
    assert!(w.limited && w.count == 0, "{w:?}");
    let enough = super::join::Limits { reindexed: 24, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut base.clone(), None, &at, new, Default::default(), rule, enough).unwrap();
    assert!(!w.limited && w.count == 1, "{w:?}");
}

/// Pre-review: ends found near a cut place on locked paths count against the limit too, and the
/// lookups share what is left of it.
#[test]
fn locked_ends_found_count_against_the_lookup_limit() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 100.0), (100.0, 100.0)], false);
    line(&mut s, &[(100.0005, 100.0), (200.0, 200.0)], false);
    for k in 0..8 {
        let ang = std::f64::consts::TAU * k as f64 / 8.0;
        let l = line(&mut s, &[(100.0 + 50.0 * ang.cos(), 30.0 + 50.0 * ang.sin()), (100.0, 100.0002)], false);
        set_flags(&mut s, l, true, true);
    }
    let base: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(100.0, 100.0)];
    let new: std::collections::HashSet<super::join::End> = [(a, 0, false)].into_iter().collect();
    // 10 ends found (8 locked, 2 editable): no room left to read the 2 again.
    let ten = super::join::Limits { scanned: 10, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut base.clone(), None, &at, new.clone(), Default::default(), rule, ten).unwrap();
    assert!(w.limited && w.count == 0, "{w:?}");
    let twelve = super::join::Limits { scanned: 12, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut base.clone(), None, &at, new, Default::default(), rule, twelve).unwrap();
    assert!(!w.limited && w.count == 1, "{w:?}");
}

/// Pre-review: building the end index counts the ends it takes against the limit on ends looked
/// at, and stops before going past it: a crowded cut place cannot make it grow unbounded.
#[test]
fn building_the_end_index_counts_against_the_limit() {
    let mut s = session();
    for k in 0..50 {
        let a = std::f64::consts::TAU * k as f64 / 50.0;
        line(&mut s, &[(100.0 + 50.0 * a.cos(), 100.0 + 50.0 * a.sin()), (100.0, 100.0)], false);
    }
    let d = &s.doc().unwrap().doc;
    let at = [craft_geom::Point::new(100.0, 100.0)];
    assert!(!super::join::index_fits(d, &at, 10), "50 ends at the place, room for 10");
    assert!(super::join::index_fits(d, &at, 50), "room for all 50");
}

/// Pre-review: Align's key anchor on a path a join changes (its points numbered anew) goes, with
/// the path's direct-selected anchors.
#[test]
fn a_key_anchor_on_a_path_a_join_changes_goes() {
    let mut s = session();
    let (h, v) = plus(&mut s);
    s.execute(TRIM, &json!({"at": [150, 100]})).unwrap();
    s.edit("pick", |_, sel| {
        sel.objects = vec![h];
        sel.anchors.insert(h, [(0, 0), (0, 1)].into_iter().collect());
        sel.key_anchor = Some((h, (0, 0)));
        Ok(())
    })
    .unwrap();
    let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    assert!(exists(&s, h) && !exists(&s, v), "h took in v's piece");
    assert_eq!(s.doc().unwrap().selection.key_anchor, None);
}

/// Pre-review: the live editability check is kept per layer object, the object a locked artboard
/// is measured against: in a sublayer, an editable object's answer is not taken for another that a
/// join moved onto the locked artboard.
#[test]
fn a_sublayers_objects_are_checked_each_on_its_own() {
    let mut s = session();
    s.execute("layer.newSublayer", &json!({})).unwrap();
    // Lowest in paint order, so its new end is tried first at (1100, 1300).
    let c = line(&mut s, &[(1000.0, 1300.0), (1100.0, 1300.0)], false);
    let a = line(&mut s, &[(1100.0, 1100.0), (1100.0, 1300.0)], false);
    let b = line(&mut s, &[(1300.0, 1100.0), (1100.0, 1100.0)], false);
    s.execute("artboard.new", &json!({"x": 1150, "y": 1150, "width": 100, "height": 100})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    assert!([a, b, c].iter().all(|id| d.is_editable(*id)), "each is off the locked artboard");
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(1100.0, 1100.0), craft_geom::Point::new(1100.0, 1300.0)];
    // a's ends and c's end are new: a joins b's old end first (b moves onto the locked artboard);
    // then c's new end, tried first, meets the end a carried onto b.
    let new: std::collections::HashSet<super::join::End> = [(a, 0, true), (a, 0, false), (c, 0, false)].into_iter().collect();
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, super::join::Limits::TRIM).unwrap();
    assert_eq!(w.count, 1, "{w:?}");
    let count = |id| d.node(id).and_then(|n| n.path_data()).map(|p| p.subpaths[0].anchors.len());
    assert_eq!(count(c), Some(2), "c is left as it was: {w:?}");
}

/// Review #11545: two ends both within reach of a cut place but not of each other don't join.
#[test]
fn ends_near_a_cut_place_join_only_when_near_each_other() {
    let mut s = session();
    let red = line(&mut s, &[(0.0, 100.0), (200.0, 100.0)], false);
    let blue = line(&mut s, &[(0.0, 100.0008), (200.0, 100.0008)], false);
    line(&mut s, &[(100.0, 0.0), (100.0, 200.0)], false);
    // An existing blue end just below the red line, 0.0016 pt from the blue line's cut.
    let end = line(&mut s, &[(100.0, 99.9992), (150.0, 50.0)], false);
    s.edit("look", |d, _| {
        for id in [blue, end] {
            d.node_mut(id).unwrap().opacity = 0.5;
        }
        Ok(())
    })
    .unwrap();
    let _ = red;
    let r = s.execute(TRIM, &json!({"rect": [150, 99, 10, 2], "joinEnds": {"sameStyle": true}})).unwrap();
    assert_eq!(r["removed"], json!(2), "{r}");
    assert_eq!(r["joined"], json!(0), "{r}");
    assert!(exists(&s, end) && exists(&s, blue));
}

/// Review #11545: the anchor where a join meets keeps both handles; it stays smooth only while they
/// still line up, so its kind agrees with its handles.
#[test]
fn a_smooth_end_joined_to_a_handle_off_its_line_becomes_a_corner() {
    let mut s = session();
    // A smooth start at (100, 100), its handles along y = 100.
    let a = NodeId(
        s.execute(
            "path.create",
            &json!({"anchors": [{"x": 100, "y": 100, "in": [75, 100], "out": [125, 100]}, {"x": 300, "y": 100}], "closed": false}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    // An upright with a corner at (100, 100) whose handle below points down and to the right.
    s.execute(
        "path.create",
        &json!({"anchors": [{"x": 100, "y": 0}, {"x": 100, "y": 100, "in": [100, 80], "out": [130, 120]}, {"x": 100, "y": 200}], "closed": false}),
    )
    .unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(path(&s, a).subpaths[0].anchors[0].kind, craft_geom::path::AnchorKind::Smooth);
    let r = s.execute(TRIM, &json!({"at": [100, 50], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    let pd = path(&s, a);
    let at: Vec<_> = pd.subpaths.iter().flat_map(|sp| sp.anchors.iter()).filter(|q| near(q.p, 100.0, 100.0)).collect();
    let [j] = at.as_slice() else { panic!("one anchor at the join: {pd:?}") };
    assert!(j.has_in() && j.has_out(), "both handles kept: {j:?}");
    assert_eq!(j.kind, craft_geom::path::AnchorKind::Corner, "handles off one line: {j:?}");
}

/// Review #11545: an end just within reach of a cut place, across a cell edge from it, is found:
/// the cut at (-1e-20, 0) and the old end at (0.001, 0) are 0.001 pt apart once rounded.
#[test]
fn an_end_at_the_edge_of_reach_across_a_cell_edge_joins() {
    let mut s = session();
    let cut = line(&mut s, &[(-100.0, 0.0), (-1e-20, 0.0)], false);
    let old = line(&mut s, &[(0.001, 0.0), (100.0, 0.0)], false);
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(-1e-20, 0.0)];
    let new: std::collections::HashSet<super::join::End> = [(cut, 0, false)].into_iter().collect();
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, super::join::Limits::TRIM).unwrap();
    assert_eq!(w.count, 1, "{w:?}");
    assert!(d.node(old).is_some() != d.node(cut).is_some(), "one path is left");
}

/// Review #11545: once every new end has joined, no further lookup is made, so a budget that the
/// joins fit in does not report a limit.
#[test]
fn no_lookup_is_made_once_no_new_end_is_left() {
    let mut s = session();
    let cut = line(&mut s, &[(-100.0, 0.0), (0.0, 0.0)], false);
    line(&mut s, &[(0.0, 0.0), (100.0, 0.0)], false);
    line(&mut s, &[(0.0, 0.0), (0.0, 100.0)], false);
    let mut d: vectorcraft_doc::Document = (*s.doc().unwrap().doc).clone();
    let rule = super::join::join_rule(&json!({"joinEnds": true})).unwrap().unwrap();
    let at = [craft_geom::Point::new(0.0, 0.0)];
    let new: std::collections::HashSet<super::join::End> = [(cut, 0, false)].into_iter().collect();
    // The index finds three ends, the first lookup reads them: six; the join takes the only new end.
    let limits = super::join::Limits { scanned: 7, ..super::join::Limits::TRIM };
    let w = super::join::weld(&mut d, None, &at, new, Default::default(), rule, limits).unwrap();
    assert_eq!(w.count, 1, "{w:?}");
    assert!(!w.limited, "nothing was left to join: {w:?}");
}

/// Review #11545: selection goes with the subpath that carries it. A selected line joins one
/// subpath of A; A's other subpath, which took in nothing selected, then joins B: B is not selected.
#[test]
fn selection_follows_only_the_subpath_that_carries_it() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (200.0, 100.0)], false);
    let a = NodeId(s.execute("path.create", &json!({"anchors": [], "d": "M100 0 L100 100 M0 300 L200 300"})).unwrap()["id"].as_u64().unwrap());
    let b = line(&mut s, &[(100.0, 200.0), (100.0, 300.0)], false);
    s.execute("select.set", &json!({"ids": [h.0]})).unwrap();
    let r = s.execute(TRIM, &json!({"rect": [150, 90, 10, 220], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(2), "{r}");
    assert!(!exists(&s, h) && exists(&s, a) && exists(&s, b), "{r}");
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
}

#[test]
fn a_join_at_a_kept_path_s_first_anchor_keeps_that_path_s_direction() {
    // Arrowheads go by direction: the kept path's untouched end must stay its last anchor.
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (200.0, 100.0)], false);
    let k = line(&mut s, &[(100.0, 100.0), (100.0, 300.0)], false);
    s.execute("select.set", &json!({"ids": [h.0]})).unwrap();
    let r = s.execute(TRIM, &json!({"rect": [150, 90, 10, 20], "joinEnds": true})).unwrap();
    assert_eq!(r["joined"], json!(1), "{r}");
    assert!(!exists(&s, h), "{r}");
    let pd = path(&s, k);
    let pts: Vec<(f64, f64)> = pd.subpaths[0].anchors.iter().map(|a| (a.p.x, a.p.y)).collect();
    assert_eq!(pts, [(0.0, 100.0), (100.0, 100.0), (100.0, 300.0)]);
}

#[test]
fn a_path_whose_selected_subpath_moves_on_is_not_selected() {
    let mut s = session();
    let h = line(&mut s, &[(0.0, 100.0), (300.0, 100.0)], false);
    let q =
        NodeId(s.execute("path.create", &json!({"anchors": [], "d": "M100 100 L100 200 L300 200 M0 500 L50 500"})).unwrap()["id"].as_u64().unwrap());
    let r = line(&mut s, &[(200.0, 200.0), (200.0, 400.0)], false);
    s.execute("select.set", &json!({"ids": [h.0]})).unwrap();
    let out = s.execute(TRIM, &json!({"rect": [250, 90, 10, 120], "joinEnds": true})).unwrap();
    assert_eq!(out["joined"], json!(2), "{out}");
    assert!(!exists(&s, h) && exists(&s, q) && exists(&s, r), "{out}");
    assert_eq!(s.doc().unwrap().selection.objects, [r]);
}
