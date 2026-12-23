//! The holes Make Compound Path cuts: each path runs opposite to what it overlaps, and keeps its
//! direction where it overlaps nothing (#1197, #14160).

use craft_geom::{Point, SubPath};
use serde_json::{Value, json};

use super::session;
use crate::*;

/// Two square rings that are apart, each hole running against its outside.
const RINGS: &str = "M10 20H90V80H10Z M30 35V65H70V35Z M110 20H190V80H110Z M130 35V65H170V35Z";

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap()
}

/// Draw each of `paths` in front of the ones before it → their ids.
fn draw(s: &mut Session, paths: &[&str]) -> Vec<u64> {
    paths.iter().map(|d| run(s, "path.create", json!({ "d": d }))["id"].as_u64().unwrap()).collect()
}

/// Make one compound path of `ids`.
fn make(s: &mut Session, ids: &[u64]) -> NodeId {
    run(s, "select.set", json!({ "ids": ids }));
    NodeId(run(s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap())
}

/// Is there a painted object at each of these points on the line `y`?
fn filled(s: &Session, y: f64, xs: &[f64]) -> Vec<bool> {
    let doc = &s.doc().unwrap().doc;
    xs.iter().map(|&x| vectorcraft_doc::hit::hit_test(doc, Point::new(x, y), Default::default()).is_some()).collect()
}

/// The contours of the paths in `id`, in paint order.
fn contours(s: &Session, id: NodeId) -> Vec<SubPath> {
    let mut out = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| out.extend(n.path_data().into_iter().flat_map(|p| p.subpaths.clone())));
    out
}

#[test]
fn rings_made_again_after_release_keep_their_holes() {
    let mut s = session();
    let ring = draw(&mut s, &[RINGS]);
    let across = [20.0, 50.0, 80.0, 100.0, 120.0, 150.0, 180.0];
    let drawn = filled(&s, 50.0, &across);
    assert_eq!(drawn, [true, false, true, false, true, false, true]);
    run(&mut s, "select.set", json!({ "ids": ring }));
    run(&mut s, "object.compoundPath.release", json!({}));
    let c = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(contours(&s, c).len(), 4);
    assert_eq!(filled(&s, 50.0, &across), drawn);
}

#[test]
fn outlined_letters_made_again_after_release_keep_their_counters() {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 50, "y": 200, "text": "boa", "size": 100}))["id"].clone();
    run(&mut s, "select.set", json!({ "ids": [text] }));
    let letters = run(&mut s, "type.createOutlines", json!({}))["ids"].clone();
    run(&mut s, "select.set", json!({ "ids": letters }));
    let c = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    let outlines = contours(&s, c);
    assert_eq!(outlines.len(), 6, "each letter has an outline and a counter");
    // The first release leaves a path per letter where a letter is one path, the second splits it.
    run(&mut s, "object.compoundPath.release", json!({}));
    run(&mut s, "object.compoundPath.release", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects.len(), outlines.len());
    let c = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(contours(&s, c), outlines, "every contour runs the way it did");
}

/// The path at the back need not be the one around the others.
#[test]
fn a_path_inside_one_in_front_of_it_cuts_a_hole() {
    let mut s = session();
    // The third is apart from both, in front, with a hole of its own.
    let ids = draw(&mut s, &["M40 40H60V60H40Z", "M0 0H100V100H0Z", "M200 0H300V100H200Z", "M240 40V60H260V40Z"]);
    make(&mut s, &ids);
    assert_eq!(filled(&s, 50.0, &[20.0, 50.0, 220.0, 250.0]), [true, false, true, false]);
}

/// All run the same way, so only their depth tells which cut a hole and which fill it again.
#[test]
fn nested_paths_alternate_between_filled_and_hole() {
    let mut s = session();
    let ids = draw(&mut s, &["M0 0H140V140H0Z", "M20 20H120V120H20Z", "M40 40H100V100H40Z", "M60 60H80V80H60Z"]);
    make(&mut s, &ids);
    assert_eq!(filled(&s, 70.0, &[10.0, 30.0, 50.0, 70.0]), [true, false, true, false]);
}

/// The contours of an even-odd compound path can all run the same way and still have holes: they
/// keep them when it is made again, after Release or as it is.
#[test]
fn an_even_odd_compound_path_keeps_its_holes() {
    let d = "M200 0H300V100H200Z M220 20H280V80H220Z";
    for release in [false, true] {
        let mut s = session();
        let ids = draw(&mut s, &["M0 0H100V100H0Z", d]);
        run(&mut s, "path.setFillRule", json!({"rule": "evenOdd", "ids": [ids[1]]}));
        let across = [50.0, 210.0, 250.0, 290.0];
        assert_eq!(filled(&s, 50.0, &across), [true, true, false, true]);
        if release {
            run(&mut s, "select.set", json!({ "ids": [ids[1]] }));
            run(&mut s, "object.compoundPath.release", json!({}));
        }
        run(&mut s, "select.all", json!({}));
        run(&mut s, "object.compoundPath.make", json!({}));
        assert_eq!(filled(&s, 50.0, &across), [true, true, false, true], "release: {release}");
    }
}

/// Paths that are all even-odd make an even-odd compound path, and none has to turn.
#[test]
fn even_odd_paths_make_an_even_odd_compound_path() {
    let mut s = session();
    let ids = draw(&mut s, &["M0 0H100V100H0Z M20 20H80V80H20Z", "M60 0H200V100H60Z"]);
    run(&mut s, "path.setFillRule", json!({"rule": "evenOdd", "ids": ids}));
    let drawn: Vec<f64> = s.doc().unwrap().doc.layers.iter().flat_map(|l| contours(&s, l.id)).map(|sp| sp.signed_area()).collect();
    let c = make(&mut s, &ids);
    assert!(matches!(s.doc().unwrap().doc.node(c).unwrap().kind, NodeKind::Compound { rule: craft_geom::FillRule::EvenOdd, .. }));
    assert_eq!(contours(&s, c).iter().map(SubPath::signed_area).collect::<Vec<_>>(), drawn);
    assert_eq!(filled(&s, 50.0, &[10.0, 50.0, 70.0, 90.0, 150.0]), [true, false, true, false, true]);
}

/// A compound path whose first path is the hole still cuts by its outside, and keeps the hole.
#[test]
fn a_compound_path_inside_another_path_cuts_by_its_outside() {
    let mut s = session();
    let ids = draw(&mut s, &["M0 0H100V100H0Z", "M40 40V60H60V40Z M20 20H80V80H20Z"]);
    make(&mut s, &ids);
    assert_eq!(filled(&s, 50.0, &[10.0, 30.0, 50.0]), [true, false, true]);
}

#[test]
fn one_undo_restores_the_paths_and_their_directions() {
    let mut s = session();
    let ids = draw(&mut s, &["M40 40H60V60H40Z", "M0 0H100V100H0Z"]);
    let before = s.doc().unwrap().doc.clone();
    let c = make(&mut s, &ids);
    let areas: Vec<f64> = contours(&s, c).iter().map(SubPath::signed_area).collect();
    assert!(areas[0] * areas[1] < 0.0, "one was reversed: {areas:?}");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), serde_json::to_value(&before).unwrap());
}
