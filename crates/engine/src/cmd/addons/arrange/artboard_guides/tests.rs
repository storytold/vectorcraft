//! Add Artboard Guides: the guide rectangles it adds and where, the artboards it takes, the layer
//! it reuses, one undo step (none when nothing is added), when it is off, and bad params refused
//! without a change.

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, SubPath};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use super::{COMMAND, LAYER};
use crate::Session;
use crate::tests::calls::undo_len;

/// A new document with one 400 × 300 pt artboard and a second one beside it.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("artboard.new", &json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
    s
}

fn board(s: &Session, i: usize) -> Rect {
    s.doc().unwrap().doc.artboards[i].rect
}

fn ids(r: &Value) -> Vec<NodeId> {
    r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect()
}

/// The guide rectangle of path `id`: its bounds, and that it is a guide on layer `layer`.
fn guide(s: &Session, layer: NodeId, id: NodeId) -> Rect {
    let d = &s.doc().unwrap().doc;
    let n = d.node(id).unwrap();
    assert!(matches!(n.kind, NodeKind::Path { guide: true, .. }), "{id:?} is a guide path");
    assert!(d.node(layer).unwrap().children().unwrap().iter().any(|c| c.id == id), "{id:?} is on the guides layer");
    n.geometric_bounds().unwrap()
}

fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-9)
}

fn layer_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.layers.iter().map(|l| l.display_name()).collect()
}

#[test]
fn a_positive_offset_puts_a_guide_outside_the_active_artboard_on_a_new_layer() {
    let mut s = session();
    let n = undo_len(&s);
    let before = layer_names(&s);
    let r = s.execute(COMMAND, &json!({"offset": 9})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    let layer = NodeId(r["layer"].as_u64().unwrap());
    assert_eq!(r["skipped"], json!(0));
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    // The active artboard is the first when the view has not picked one.
    assert!(near(guide(&s, layer, id), board(&s, 0).inflate(9.0, 9.0)), "{:?}", guide(&s, layer, id));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.last().unwrap().id, layer, "the new layer goes above the others");
    assert_eq!(d.layers.last().unwrap().display_name(), LAYER);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layer_names(&s), before, "undo takes the layer away with the guide");
}

#[test]
fn the_active_artboard_is_the_one_the_view_keeps() {
    let mut s = session();
    let second = s.doc().unwrap().doc.artboards[1].id;
    s.doc_mut().unwrap().active_artboard = Some(second);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    assert!(near(guide(&s, layer, id), board(&s, 1)), "offset 0: on the artboard's edges");
    assert_eq!(s.journal.last().unwrap().1["artboard"], json!(1), "the journal records the artboard for a replay");
    // The artboard the app passes wins over the view's.
    let r = s.execute(COMMAND, &json!({"offset": 4, "artboard": 0})).unwrap();
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    assert!(near(guide(&s, layer, id), board(&s, 0).inflate(4.0, 4.0)));
    assert!(s.execute(COMMAND, &json!({"artboard": 5})).is_err(), "no such artboard");
}

#[test]
fn a_negative_offset_insets_every_artboard_and_reuses_the_layer_keeping_its_lock_and_visibility() {
    let mut s = session();
    let layer = NodeId(s.execute("layer.new", &json!({"name": LAYER})).unwrap()["id"].as_u64().unwrap());
    s.execute("layer.new", &json!({"name": "Art"})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [layer.0], "visible": false})).unwrap();
    let (layers, n) = (s.doc().unwrap().doc.layers.len(), undo_len(&s));
    let r = s.execute(COMMAND, &json!({"offset": -12, "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one undo step for every artboard");
    assert_eq!(r["layer"], json!(layer.0), "the layer of that name is reused");
    assert_eq!(s.doc().unwrap().doc.layers.len(), layers, "no layer is added");
    let added = ids(&r);
    assert_eq!(added.len(), 2);
    for (i, id) in added.into_iter().enumerate() {
        assert!(near(guide(&s, layer, id), board(&s, i).inflate(-12.0, -12.0)), "artboard {i}");
    }
    let l = s.doc().unwrap().doc.node(layer).unwrap().clone();
    assert!(l.locked && !l.visible, "the layer keeps its lock and visibility");
}

#[test]
fn listed_artboards_get_a_guide_each_and_a_guide_already_there_is_not_added_again() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({"offset": 5, "artboards": [1]})).unwrap();
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    assert!(near(guide(&s, layer, id), board(&s, 1).inflate(5.0, 5.0)));
    // Again: nothing to add, and no undo step.
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let again = s.execute(COMMAND, &json!({"offset": 5, "artboards": [1, 1]})).unwrap();
    assert_eq!(again, json!({"ids": [], "layer": layer.0, "skipped": 1}));
    assert_eq!(undo_len(&s), n, "a run that adds nothing makes no step");
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before) || *s.doc().unwrap().doc == *before);
    // Both artboards: only the new one is added.
    let both = s.execute(COMMAND, &json!({"offset": 5, "artboards": [0, 1]})).unwrap();
    assert_eq!(both["skipped"], json!(1));
    let [first] = ids(&both)[..] else { panic!("one guide: {both}") };
    assert!(near(guide(&s, layer, first), board(&s, 0).inflate(5.0, 5.0)));
    assert_eq!(undo_len(&s), n + 1);
}

#[test]
fn a_guide_grouped_inside_the_layer_is_not_added_again() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({"offset": 5})).unwrap();
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert!(d.node(layer).unwrap().children().unwrap().iter().any(|c| c.id == group));
    assert!(d.node(group).unwrap().children().unwrap().iter().any(|c| c.id == id));
    let (before, n) = (d.clone(), undo_len(&s));
    let again = s.execute(COMMAND, &json!({"offset": 5})).unwrap();
    assert_eq!(again, json!({"ids": [], "layer": layer.0, "skipped": 1}));
    assert_eq!(undo_len(&s), n, "a run that adds nothing makes no step");
    assert!(*s.doc().unwrap().doc == *before, "the document is unchanged");
}

#[test]
fn a_guide_drawn_the_other_way_round_or_from_another_corner_is_not_added_again() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({"offset": 5})).unwrap();
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    let b = board(&s, 0).inflate(5.0, 5.0);
    let corners = [Point::new(b.x0, b.y1), Point::new(b.x1, b.y1), Point::new(b.x1, b.y0), Point::new(b.x0, b.y0)];
    // Reversed from the top-left corner, reversed from the bottom-left one, and the same way round from the bottom-right one.
    for points in [vec![corners[3], corners[0], corners[1], corners[2]], corners.to_vec(), vec![corners[1], corners[0], corners[3], corners[2]]] {
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if let Some(NodeKind::Path { path, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
            *path = PathData::single(SubPath::polyline(&points, true));
        }
        let n = undo_len(&s);
        let again = s.execute(COMMAND, &json!({"offset": 5})).unwrap();
        assert_eq!(again, json!({"ids": [], "layer": layer.0, "skipped": 1}), "{points:?}");
        assert_eq!(undo_len(&s), n);
    }
}

#[test]
fn collinear_midpoints_do_not_add_another_guide_or_history_step() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    let b = board(&s, 0);
    let points = [
        Point::new(b.center().x, b.y0),
        Point::new(b.x1, b.y0),
        Point::new(b.x1, b.center().y),
        Point::new(b.x1, b.y1),
        Point::new(b.center().x, b.y1),
        Point::new(b.x0, b.y1),
        Point::new(b.x0, b.center().y),
        Point::new(b.x0, b.y0),
    ];
    for reverse in [false, true] {
        let mut points = points.to_vec();
        if reverse {
            points.reverse();
        }
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("guide path") };
        *path = PathData::single(SubPath::polyline(&points, true));
        let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let again = s.execute(COMMAND, &json!({})).unwrap();
        assert_eq!(again, json!({"ids": [], "layer": r["layer"], "skipped": 1}));
        assert_eq!(undo_len(&s), n);
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn a_closing_anchor_on_the_first_one_does_not_add_another_guide_or_history_step() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    let b = board(&s, 0);
    let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)];
    for reverse in [false, true] {
        let mut points = corners.to_vec();
        if reverse {
            points.reverse();
        }
        points.push(points[0]);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("guide path") };
        *path = PathData::single(SubPath::polyline(&points, true));
        let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let again = s.execute(COMMAND, &json!({})).unwrap();
        assert_eq!(again, json!({"ids": [], "layer": r["layer"], "skipped": 1}), "reverse: {reverse}");
        assert_eq!(undo_len(&s), n);
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn handles_along_a_side_still_match_and_handles_off_it_do_not() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    let b = board(&s, 0);
    let mid = Point::new(b.center().x, b.y0);
    let points = [mid, Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1), Point::new(b.x0, b.y0)];
    let corner = points[1];
    let set = |s: &mut Session, h_in: Point, h_out: Point, corner_in: Point| {
        let mut sp = SubPath::polyline(&points, true);
        sp.anchors[0].h_in = h_in;
        sp.anchors[0].h_out = h_out;
        sp.anchors[1].h_in = corner_in;
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("guide path") };
        *path = PathData::single(sp);
    };
    // The extra anchor's handles lie along the top side: the guide still matches.
    // Then a handle past the corner on a segment that still runs one way (along x: 0, 9, 6, 8 eighths).
    let eighth = (corner.x - mid.x) / 8.0;
    for (h_out, corner_in) in
        [(Point::new(mid.x + 20.0, b.y0), corner), (Point::new(mid.x + 9.0 * eighth, b.y0), Point::new(mid.x + 6.0 * eighth, b.y0))]
    {
        set(&mut s, Point::new(mid.x - 20.0, b.y0), h_out, corner_in);
        let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let again = s.execute(COMMAND, &json!({})).unwrap();
        assert_eq!(again, json!({"ids": [], "layer": r["layer"], "skipped": 1}), "{h_out:?} {corner_in:?}");
        assert_eq!(undo_len(&s), n);
        assert_eq!(s.doc().unwrap().doc, before);
    }
    // A handle off the side bends it: the path is not that guide, so one is added.
    set(&mut s, Point::new(mid.x - 20.0, b.y0), Point::new(mid.x + 20.0, b.y0 + 10.0), corner);
    let other = s.execute(COMMAND, &json!({})).unwrap();
    assert_eq!(other["skipped"], json!(0));
    assert_eq!(ids(&other).len(), 1);
}

#[test]
fn every_artboard_shares_one_walk_of_existing_guides() {
    let mut s = session();
    s.execute(COMMAND, &json!({"all": true})).unwrap();
    super::GUIDE_NODES_VISITED.with(|count| count.set(0));
    s.execute(COMMAND, &json!({})).unwrap();
    let single = super::GUIDE_NODES_VISITED.with(|count| count.replace(0));
    assert!(single > 0);
    let n = undo_len(&s);
    let r = s.execute(COMMAND, &json!({"all": true})).unwrap();
    assert_eq!(super::GUIDE_NODES_VISITED.with(|count| count.get()), single);
    assert!(ids(&r).is_empty());
    assert_eq!(r["skipped"], json!(2));
    assert_eq!(undo_len(&s), n);
}

#[test]
fn release_guides_gives_back_a_rectangle_path() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({"offset": 3})).unwrap();
    let [id] = ids(&r)[..] else { panic!("one guide: {r}") };
    s.execute("view.guides.release", &json!({"ids": [id.0]})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(matches!(n.kind, NodeKind::Path { guide: false, .. }));
    assert!(near(n.geometric_bounds().unwrap(), board(&s, 0).inflate(3.0, 3.0)));
}

#[test]
fn an_inset_that_leaves_no_width_or_height_and_bad_params_are_refused_without_a_change() {
    let mut s = session();
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    // The second artboard is 100 pt tall: an inset of 50 leaves it no height.
    for p in [
        json!({"offset": -50, "all": true}),
        json!({"offset": -200}),
        json!({"offset": "9 pt"}),
        json!({"offset": 1_000_001}),
        json!({"offset": -1e308}),
        json!({"all": 1}),
        json!({"all": true, "artboards": [0]}),
        json!({"artboards": []}),
        json!({"artboards": [2]}),
        json!({"artboards": [-1]}),
        json!({"artboards": [0.5]}),
        json!({"artboards": "0"}),
    ] {
        assert!(s.execute(COMMAND, &p).is_err(), "{p}");
    }
    assert_eq!(undo_len(&s), n);
    assert!(*s.doc().unwrap().doc == *before, "the document is unchanged");
    let e = s.execute(COMMAND, &json!({"offset": -150})).unwrap_err().to_string();
    assert!(e.contains("no width or height"), "{e}");
}

#[test]
fn a_guide_past_the_edge_of_the_canvas_is_refused() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 3_999_000, "y": 0, "width": 500, "height": 100})).unwrap();
    let n = undo_len(&s);
    let e = s.execute(COMMAND, &json!({"offset": 600, "artboards": [2]})).unwrap_err().to_string();
    assert!(e.contains("past the edge of the canvas"), "{e}");
    assert_eq!(undo_len(&s), n);
    s.execute(COMMAND, &json!({"offset": 400, "artboards": [2]})).unwrap();
}

#[test]
fn it_is_off_without_artboards() {
    let mut s = session();
    let enabled = |s: &Session| s.commands().into_iter().find(|c| c.id == COMMAND).unwrap().enabled;
    assert!(enabled(&s));
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards.clear();
    assert!(!enabled(&s));
    assert!(s.execute(COMMAND, &json!({})).is_err());
}
