//! Object › Path › Smooth (`object.path.smooth`): the slider from minimum to maximum smoothing and
//! Auto-Smooth, as the Smooth slider help page describes
//! (https://helpx.adobe.com/illustrator/desktop/draw-shapes-and-paths/modify-paths/refine-path-segments-with-the-smooth-slider.html).

use craft_geom::kurbo::ParamCurveNearest;
use craft_geom::{ParamCurve, PathData, Point};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn path_of(s: &Session, id: NodeId) -> PathData {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { path, .. } => path.clone(),
        _ => panic!("not a path"),
    }
}

/// A path through `points`, selected: its id.
fn polyline(s: &mut Session, points: &[(f64, f64)], closed: bool) -> NodeId {
    let anchors: Vec<Value> = points.iter().map(|&(x, y)| json!({"x": x, "y": y})).collect();
    NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": closed})).unwrap()["id"].as_u64().unwrap())
}

/// A sine wave 300 pt long with an anchor every 3 pt, its anchors 1.5 pt above and below it in turn.
fn jagged_wave(s: &mut Session) -> NodeId {
    let pts: Vec<(f64, f64)> = (0..=100u32)
        .map(|i| (f64::from(i) * 3.0, 200.0 + 40.0 * (f64::from(i) * 3.0 / 50.0).sin() + if i.is_multiple_of(2) { 1.5 } else { -1.5 }))
        .collect();
    polyline(s, &pts, false)
}

/// A closed ring of radius `r` around (`cx`, 300) with 120 anchors, `jag` pt in and out in turn.
fn jagged_ring(s: &mut Session, cx: f64, r: f64, jag: f64) -> NodeId {
    let pts: Vec<(f64, f64)> = (0..120u32)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 120.0;
            let rr = r + if i.is_multiple_of(2) { jag } else { -jag };
            (cx + rr * a.cos(), 300.0 + rr * a.sin())
        })
        .collect();
    polyline(s, &pts, true)
}

/// The farthest that 11 points on each segment of `from` lie from the nearest point of `to`.
fn farthest(from: &PathData, to: &PathData) -> f64 {
    let off = |p: Point| {
        to.subpaths
            .iter()
            .flat_map(|sp| (0..sp.segment_count()).map(move |i| sp.segment(i).nearest(p, 1e-9).distance_sq.sqrt()))
            .fold(f64::INFINITY, f64::min)
    };
    from.subpaths
        .iter()
        .flat_map(|sp| (0..sp.segment_count()).flat_map(move |i| (0..=10).map(move |k| sp.segment(i).eval(f64::from(k) / 10.0))))
        .map(off)
        .fold(0.0, f64::max)
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn minimum_smoothing_leaves_the_path_where_it_was() {
    let mut s = session();
    let id = jagged_wave(&mut s);
    let before = path_of(&s, id);
    let steps = undo_len(&s);
    let out = s.execute("object.path.smooth", &json!({"level": 0})).unwrap();
    assert_eq!(out["level"], json!(0.0));
    let after = path_of(&s, id);
    assert_eq!(after, before, "level 0 is an exact no-op");
    assert_eq!(undo_len(&s), steps, "level 0 records no undo step");
}

#[test]
fn more_smoothing_removes_the_jags_and_relaxes_the_shape_at_high_levels() {
    let mut s = session();
    let id = jagged_wave(&mut s);
    let before = path_of(&s, id);
    let (mut counts, mut moved) = (vec![], vec![]);
    for level in [25, 50, 75, 100] {
        let out = s.execute("object.path.smooth", &json!({ "level": level })).unwrap();
        let after = path_of(&s, id);
        assert_eq!(out["after"].as_u64().unwrap() as usize, after.anchor_count());
        counts.push(after.anchor_count());
        let far = farthest(&before, &after);
        moved.push(far);
        // The end points of an open path stay put.
        let (a, b) = (&before.subpaths[0].anchors.to_vec(), &after.subpaths[0].anchors.to_vec());
        assert_eq!((a[0].p, a[a.len() - 1].p), (b[0].p, b[b.len() - 1].p));
        assert!(!after.subpaths[0].closed);
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // Level 25 removes the jags while keeping the wave; higher levels progressively relax it,
    // and level 100 dramatically flattens the 40 pt sine wave toward a sweeping arc.
    assert!(moved[0] <= 5.0, "level 25 keeps the wave: {moved:?}");
    assert!(moved[1] > moved[0] && moved[2] > moved[1] && moved[3] > moved[2], "progressive relaxation: {moved:?}");
    assert!(moved[3] > 28.0, "level 100 dramatically flattens the wave: {moved:?}");
    assert!(counts[0] < 101 / 2 && counts[1] <= 12 && counts[3] <= 6, "anchor counts: {counts:?}");
}

#[test]
fn auto_smooth_adapts_to_path_irregularity() {
    let mut s = session();
    let circle_id = NodeId(s.execute("shape.ellipse", &json!({"x": 120, "y": 120, "width": 160, "height": 160})).unwrap()["id"].as_u64().unwrap());
    let circle_out = s.execute("object.path.smooth", &json!({"auto": true, "level": 0})).unwrap();
    let circle_level = circle_out["level"].as_f64().unwrap();
    assert!((15.0..=25.0).contains(&circle_level), "smooth circle gets gentle auto level: {circle_level}");
    let _ = circle_id;

    let wave_id = jagged_wave(&mut s);
    let wave_out = s.execute("object.path.smooth", &json!({"auto": true, "level": 0})).unwrap();
    let wave_level = wave_out["level"].as_f64().unwrap();
    assert!(wave_level > circle_level + 10.0, "jagged wave ({wave_level}) should get stronger auto level than circle ({circle_level})");
    let auto = path_of(&s, wave_id);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.path.smooth", &json!({"level": wave_level})).unwrap();
    assert_eq!(path_of(&s, wave_id), auto);
}

/// High smoothing on a closed sharp star dramatically transforms it toward a smooth rounded oval
/// without collapsing its area toward a point.
#[test]
fn high_smoothing_transforms_closed_star_toward_ellipse_without_collapsing() {
    let mut s = session();
    let cx = 250.0;
    let cy = 250.0;
    let pts: Vec<(f64, f64)> = (0..10u32)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 10.0;
            let r = if i.is_multiple_of(2) { 100.0 } else { 40.0 };
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    let id = polyline(&mut s, &pts, true);
    let radial_spread = |path: &PathData| -> (f64, f64) {
        let mut rmin = f64::INFINITY;
        let mut rmax = 0.0f64;
        for sp in &path.subpaths {
            for i in 0..sp.segment_count() {
                for k in 0..=8 {
                    let p = sp.segment(i).eval(f64::from(k) / 8.0);
                    let r = p.distance(Point::new(cx, cy));
                    rmin = rmin.min(r);
                    rmax = rmax.max(r);
                }
            }
        }
        (rmin, rmax)
    };
    let (rmin0, rmax0) = radial_spread(&path_of(&s, id));
    assert!(rmax0 - rmin0 > 55.0);

    s.execute("object.path.smooth", &json!({"level": 100})).unwrap();
    let after = path_of(&s, id);
    assert!(after.subpaths[0].closed);
    let (rmin1, rmax1) = radial_spread(&after);
    // Star points collapse cleanly into a smooth oval/circle with substantial preserved radius.
    assert!(rmax1 - rmin1 < 12.0, "star should round dramatically at level 100: rmin={rmin1}, rmax={rmax1}");
    assert!(rmin1 > 50.0, "closed loop must not collapse toward its center: rmin={rmin1}");
    assert!(sharpest_turn(&after) < 10.0, "kink left at level 100: {}°", sharpest_turn(&after));
}

#[test]
fn closed_paths_and_compound_path_members_smooth_in_one_undo_step() {
    let mut s = session();
    let outer = jagged_ring(&mut s, 300.0, 100.0, 2.0);
    let inner = jagged_ring(&mut s, 300.0, 40.0, 1.0);
    s.execute("select.set", &json!({"ids": [outer.0, inner.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let (o, i) = (path_of(&s, outer), path_of(&s, inner));
    let steps = undo_len(&s);
    let out = s.execute("object.path.smooth", &json!({"level": 100})).unwrap();
    assert_eq!(out["ids"].as_array().unwrap().len(), 2);
    assert_eq!(undo_len(&s), steps + 1);
    for id in [outer, inner] {
        let now = path_of(&s, id);
        assert!(now.subpaths[0].closed);
        assert!(now.anchor_count() < 120 / 4, "{}", now.anchor_count());
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((path_of(&s, outer), path_of(&s, inner)), (o, i));
}

#[test]
fn smooths_the_objects_given() {
    let mut s = session();
    let a = jagged_wave(&mut s);
    let b = jagged_ring(&mut s, 300.0, 50.0, 1.0);
    let ring = path_of(&s, b);
    // `b` is selected; `ids` names `a` instead.
    let out = s.execute("object.path.smooth", &json!({"ids": [a.0], "level": 100})).unwrap();
    assert_eq!(out["ids"], json!([a.0]));
    assert_eq!(path_of(&s, b), ring);
}

#[test]
fn bad_params_are_refused_and_change_nothing() {
    let mut s = session();
    let id = jagged_wave(&mut s);
    let before = path_of(&s, id);
    let steps = undo_len(&s);
    for p in [
        json!({"level": "50"}),
        json!({"level": 250}),
        json!({"auto": true, "level": "max"}),
        json!({"auto": "yes"}),
        json!({"ids": "all"}),
        json!({"ids": [999_999]}),
    ] {
        assert!(s.execute("object.path.smooth", &p).is_err(), "{p}");
    }
    assert_eq!((path_of(&s, id), undo_len(&s)), (before, steps));
    // A level in a saved step past the ends counts as the end.
    assert_eq!(s.replay("object.path.smooth", &json!({"level": 250})).unwrap()["level"], json!(100.0));
}

/// A wave 360 pt long with an anchor every 9 pt pushed up to 6 pt off it, as a shaky hand draws.
fn shaky_wave(s: &mut Session) -> NodeId {
    let pts: Vec<(f64, f64)> =
        (0..=40u32).map(|i| (20.0 + f64::from(i) * 9.0, 150.0 + 60.0 * (f64::from(i) / 6.0).sin() + f64::from((i * 37) % 13) - 6.0)).collect();
    polyline(s, &pts, false)
}

/// The largest turn (degrees) at any anchor between two segments of `path`: a kink when large.
fn sharpest_turn(path: &PathData) -> f64 {
    path.subpaths
        .iter()
        .flat_map(|sp| (1..sp.segment_count()).map(move |i| (sp.segment(i - 1), sp.segment(i))))
        .map(|(a, b)| {
            let (out, inn) = ((a.p3 - a.p2).normalize(), (b.p1 - b.p0).normalize());
            out.dot(inn).clamp(-1.0, 1.0).acos().to_degrees()
        })
        .fold(0.0, f64::max)
}

/// Auto-Smooth takes a shaky line to one smooth curve: no kinks left at its anchors, far fewer of
/// them, and the wave still where it was.
#[test]
fn auto_smooth_leaves_no_jags_in_a_shaky_line() {
    let mut s = session();
    let id = shaky_wave(&mut s);
    let before = path_of(&s, id);
    s.execute("object.path.smooth", &json!({"auto": true})).unwrap();
    let after = path_of(&s, id);
    assert!(sharpest_turn(&after) < 12.0, "a kink of {}°", sharpest_turn(&after));
    assert!(after.anchor_count() <= before.anchor_count() / 3, "{} anchors", after.anchor_count());
    assert!(farthest(&after, &before) < 8.0, "{}", farthest(&after, &before));
}

/// With anchor points of a path direct-selected, Smooth changes only the section between them: the
/// anchors outside it stay exactly where they were, and the section is smoothed and stays selected.
#[test]
fn direct_selected_anchors_smooth_only_their_section() {
    let mut s = session();
    let id = shaky_wave(&mut s);
    let before = path_of(&s, id);
    let anchors: Vec<Value> = (10..=30).map(|i| json!([0, i])).collect();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": anchors})).unwrap();
    s.execute("object.path.smooth", &json!({"level": 100})).unwrap();
    let after = path_of(&s, id);
    let (a, b) = (&before.subpaths[0].anchors.to_vec(), &after.subpaths[0].anchors.to_vec());
    assert!(b.len() < a.len(), "{} → {}", a.len(), b.len());
    // Anchors 0..=10 and 30..=40 are untouched, the section between them refitted.
    assert_eq!(a[..=10].iter().map(|x| x.p).collect::<Vec<_>>(), b[..=10].iter().map(|x| x.p).collect::<Vec<_>>());
    assert_eq!(a[30..].iter().map(|x| x.p).collect::<Vec<_>>(), b[b.len() - 11..].iter().map(|x| x.p).collect::<Vec<_>>());
    let sel = &s.doc().unwrap().selection;
    assert!(sel.anchors.get(&id).is_some_and(|set| !set.is_empty()), "the section stays direct-selected");
}

/// Selecting only a single anchor point smooths the entire path rather than leaving it untouched.
#[test]
fn single_direct_selected_anchor_smooths_the_whole_path() {
    let mut s = session();
    let id = shaky_wave(&mut s);
    let before = path_of(&s, id);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 20]]})).unwrap();
    s.execute("object.path.smooth", &json!({"level": 100})).unwrap();
    let after = path_of(&s, id);
    assert!(after.anchor_count() <= before.anchor_count() / 4, "{} → {}", before.anchor_count(), after.anchor_count());
    assert!(farthest(&before, &after) > 20.0, "whole path should smooth when only one anchor is selected");
}

/// Smoothing a selected two-segment run that crosses anchor 0 of a closed path still restores the
/// path's start near the original anchor 0 so dash offsets do not jump to a neighboring anchor.
#[test]
fn closed_two_segment_run_crossing_anchor_zero_keeps_start_position() {
    let mut s = session();
    let r = s
        .execute(
            "path.create",
            &json!({
                "closed": true,
                "anchors": [
                    {"x": 100, "y": 0},
                    {"x": 200, "y": 100},
                    {"x": 100, "y": 200},
                    {"x": 0, "y": 100},
                ]
            }),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let start_before = path_of(&s, id).subpaths[0].anchors[0].p;
    // Select anchors 3, 0, 1 -> the two segments meeting at anchor 0 (segments 3 and 0).
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 3], [0, 0], [0, 1]]})).unwrap();
    s.execute("object.path.smooth", &json!({"level": 60})).unwrap();
    let start_after = path_of(&s, id).subpaths[0].anchors[0].p;
    assert!(
        start_after.distance(start_before) < 40.0,
        "start should stay near original anchor 0 rather than jumping to anchor 1 or 3: {start_before:?} → {start_after:?}"
    );
}
