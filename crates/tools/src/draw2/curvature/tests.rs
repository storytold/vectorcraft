use super::*;
use crate::testutil::*;
use craft_geom::{ParamCurve, PathData};
use vectorcraft_doc::{Appearance, Document, Node, Selection};

/// The Curvature tool has its own cursor, not the Pen's start-a-path one.
#[test]
fn curvature_tool_shows_its_cursor() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    assert_eq!(CurvatureTool::default().cursor(&cx, Point::new(10.0, 10.0), Mods::default()), Cursor::Curvature);
}

/// Points turned by a quarter with an uneven scale are told from points mirrored across a diagonal.
#[test]
fn a_mirror_that_swaps_the_axes_is_not_a_quarter_turn() {
    let corner = [(100.0, 100.0), (200.0, 100.0), (200.0, 300.0)].map(|(x, y)| (Point::new(x, y), true));
    let mapped = |to: fn(Point) -> Point| SubPath::polyline(&corner.map(|(p, _)| to(p)), false);
    assert!(stretched(&mapped(|p| Point::new(-0.5 * p.y, p.x)), &corner, true));
    assert!(stretched(&mapped(|p| Point::new(0.5 * p.y, -p.x)), &corner, true));
    assert!(!stretched(&mapped(|p| Point::new(0.5 * p.y, p.x)), &corner, true));
    assert!(!stretched(&mapped(|p| Point::new(-0.5 * p.y, -p.x)), &corner, true));
    assert!(stretched(&mapped(|p| Point::new(-0.5 * p.x, p.y)), &corner, false));
    // The corner drawn from its other end, turned by 180 degrees and halved: its order is the reverse.
    let halved = [(200.0, 300.0), (200.0, 100.0), (100.0, 100.0)].map(|(x, y)| Point::new(500.0 - 0.5 * x, 500.0 - 0.5 * y));
    let (_, current) = carried(&SubPath::polyline(&halved, false), &corner, Some(2)).expect("the same corners");
    assert_eq!(current, Some(0));
}

#[test]
fn first_click_creates_then_notify_tracks_path() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = CurvatureTool::default();
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
    assert!(matches!(&a[0], Action::Exec(c, v) if c == "path.curvature" && v.get("id").is_none() && v["points"].as_array().unwrap().len() == 1));
    assert_eq!(a[1], Action::Notify("created".into()));
    // Pretend the engine created `id` with one anchor: it is a rect (4 anchors) so it doesn't match.
    let mut s2 = Selection::default();
    s2.set([id]);
    let cx2 = crate::testutil::cx(&d, &s2, &p);
    t.notify(&cx2, "created");
    assert_eq!(t.id, Some(id));
    assert!(t.active(&cx2).is_none());
    // With four points it matches, so a click appends a fifth.
    t.pts = vec![(Point::new(100.0, 100.0), false); 4];
    let a = t.pointer(&cx2, &PointerEvent::new(PointerKind::Down, 400.0, 400.0));
    assert!(matches!(&a[0], Action::Exec(_, v) if v["id"] == id.0 && v["points"].as_array().unwrap().len() == 5));
}

/// Points snap to Smart Guides (#506): the first lands on another object's anchor and says so.
#[test]
fn points_snap_to_smart_guides() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = CurvatureTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 202.0, 99.0));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "anchor")));
    t.hover_ended(&cx);
    assert!(t.overlays(&cx).is_empty(), "leaving the canvas clears the hover target label");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 202.0, 99.0));
    assert!(matches!(&a[0], Action::Exec(_, v) if v["points"][0]["x"] == 200.0 && v["points"][0]["y"] == 100.0), "{a:?}");
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "anchor")));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 202.0, 99.0));
    assert!(t.overlays(&cx).is_empty());
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

/// A press on an end of the selected path goes on from it only with Alt, so only then is the path
/// outlined, also where the pointer snaps to nothing.
#[test]
fn only_alt_outlines_the_path_whose_end_is_continued() {
    let (mut d, id) = doc_with_rect();
    *d.node_mut(id).unwrap().path_data_mut().unwrap() = PathData::single(SubPath::polyline(&[pt(100.0, 100.0), pt(200.0, 100.0)], false));
    let (mut s, p) = (Selection::default(), paint());
    s.set([id]);
    let c = cx(&d, &s, &p);
    let narrow = ToolContext { snapping_tolerance: 1.0, ..c };
    let alt = Mods { alt: true, ..Mods::default() };
    for (c, at) in [(&c, pt(200.0, 100.0)), (&narrow, pt(203.0, 103.0))] {
        for (m, want) in [(Mods::default(), None), (alt, Some(id))] {
            let mut t = CurvatureTool::default();
            t.pointer(c, &PointerEvent::new(PointerKind::Move, at.x, at.y).with_mods(m));
            assert_eq!(t.hover_object(c, at, m).map(|h| h.id), want, "at {at:?} with {m:?}");
        }
    }
}

/// An open pen-style path: a corner start, two smooth anchors with uneven handles, a cusp and
/// an end with only an incoming handle.
fn wave() -> SubPath {
    SubPath::new(
        vec![
            Anchor::corner(pt(0.0, 100.0)),
            Anchor::with_handles(pt(100.0, 0.0), pt(60.0, 10.0), pt(160.0, -15.0)),
            Anchor::with_handles(pt(250.0, 80.0), pt(220.0, 30.0), pt(280.0, 130.0)),
            Anchor::with_handles(pt(350.0, 150.0), pt(320.0, 160.0), pt(380.0, 100.0)),
            Anchor::with_handles(pt(450.0, 60.0), pt(420.0, 90.0), pt(450.0, 60.0)),
        ],
        false,
    )
}

/// Every point of `a` lies on `b` (within 1e-6), sampled.
fn lies_on(a: &SubPath, b: &SubPath) -> bool {
    let b = PathData::single(b.clone());
    (0..a.segment_count()).all(|i| (0..=20).all(|k| b.nearest(a.segment(i).eval(k as f64 / 20.0)).is_some_and(|n| n.4 < 1e-6)))
}

fn collinear(a: Vec2, b: Vec2) -> bool {
    a.cross(b).abs() < 1e-6 * a.hypot().max(1.0) * b.hypot().max(1.0)
}

#[test]
fn moving_a_point_recurves_only_its_two_segments() {
    let before = wave();
    let mut sp = before.clone();
    assert_eq!(sp.anchors[2].kind, AnchorKind::Smooth);
    assert!(curvature_move(&mut sp, 2, pt(260.0, 140.0)));
    assert_eq!(sp.anchors[2].p, pt(260.0, 140.0));
    // The segments beyond its neighbours are bit-identical.
    assert_eq!(sp.segment(0), before.segment(0));
    assert_eq!(sp.segment(3), before.segment(3));
    // The neighbours keep their handle directions on its segments, and their other handles.
    assert!(collinear(sp.anchors[1].h_out - sp.anchors[1].p, before.anchors[1].h_out - before.anchors[1].p));
    assert!(collinear(sp.anchors[3].h_in - sp.anchors[3].p, before.anchors[3].h_in - before.anchors[3].p));
    assert_eq!((sp.anchors[1].h_in, sp.anchors[3].h_out), (before.anchors[1].h_in, before.anchors[3].h_out));
    // The moved smooth point takes the Curvature tool's handles, along the circle through it
    // and its neighbours, whatever the spacing: between a third and two thirds of its chord.
    let a = sp.anchors[2];
    let (prev, next) = (sp.anchors[1].p, sp.anchors[3].p);
    assert_eq!(a.kind, AnchorKind::Smooth);
    assert_eq!(Some((a.h_in, a.h_out)), smooth_handles(prev, a.p, next));
    assert!(collinear(a.h_in - a.p, a.h_out - a.p) && (a.h_in - a.p).dot(a.h_out - a.p) < 0.0);
    for (h, to) in [(a.h_in, prev), (a.h_out, next)] {
        let r = a.p.distance(h) / a.p.distance(to);
        assert!((1.0 / 3.0 - 1e-9..=2.0 / 3.0 + 1e-9).contains(&r), "{r}");
    }
    // A cusp keeps its handle directions; a moved end changes its one segment only.
    assert_eq!(sp.anchors[3].kind, AnchorKind::Corner);
    assert!(curvature_move(&mut sp, 3, pt(360.0, 170.0)));
    assert!(collinear(sp.anchors[3].h_out - sp.anchors[3].p, before.anchors[3].h_out - before.anchors[3].p));
    let mut end = before.clone();
    assert!(curvature_move(&mut end, 4, pt(470.0, 20.0)));
    assert_eq!(end.segment(2), before.segment(2));
    assert!(!curvature_move(&mut end, 5, pt(0.0, 0.0)));
}

/// A smooth end of an open path has one segment: its one handle into the curve, mirroring the
/// neighbour's tangent in their chord, and nothing on the outer side.
#[test]
fn moving_a_smooth_end_gives_it_the_end_handle() {
    let mut sp = curvature_spline(&[(pt(0.0, 0.0), false), (pt(100.0, 60.0), false), (pt(200.0, 0.0), false), (pt(300.0, 50.0), false)], false);
    sp.anchors[0].kind = AnchorKind::Smooth;
    let before = sp.clone();
    assert!(curvature_move(&mut sp, 0, pt(-20.0, 30.0)));
    let (e, b) = (sp.anchors[0], sp.anchors[1]);
    assert!(!e.has_in() && e.has_out());
    assert_eq!(Some(e.h_out), end_handle(e.p, &b, true));
    assert_eq!(sp.segment(2), before.segment(2));
    assert_eq!(sp.anchors[2], before.anchors[2]);
}

/// Moving a point in an open run of curvature points solves one cubic spline through the whole
/// run: segments far from the drag change too, not only the dragged point's own segments.
#[test]
fn reflow_splines_the_whole_open_run_and_changes_far_segments() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0)];
    let original = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), false);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 3, original.anchors[3].p));
    assert_eq!(edited, original);

    let moved = pt(210.0, 184.0);
    assert!(curvature_move_reflow(&mut edited, 3, moved));
    for (i, (before, after)) in original.anchors.iter().zip(&edited.anchors).enumerate() {
        assert_eq!(after.p, if i == 3 { moved } else { before.p });
        assert_eq!(after.kind, before.kind);
    }
    let knots: Vec<usize> = (0..edited.anchors.len()).collect();
    let want = spline_knot_handles(&edited, &knots).unwrap();
    for (j, (h_in, h_out)) in (1..edited.anchors.len() - 1).zip(want) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "point {j} is not on the spline: {:?}", edited.anchors[j]);
    }
    assert_eq!(edited.anchors[0], original.anchors[0]);
    assert_eq!(edited.anchors[6], original.anchors[6]);
    for seg in 0..edited.segment_count() {
        assert_ne!(edited.segment(seg), original.segment(seg), "segment {seg} should relax with the run");
    }
    assert_ne!(edited.segment(0), original.segment(0), "far segment at the start changes");
    assert_ne!(edited.segment(5), original.segment(5), "far segment at the end changes");
}

/// A closed run of curvature points is solved as one periodic spline, across the seam too; far
/// segments change as well.
#[test]
fn reflow_splines_a_closed_run_across_the_seam_and_changes_far_segments() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0)];
    let original = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), true);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 0, original.anchors[0].p));
    assert_eq!(edited, original);

    assert!(curvature_move_reflow(&mut edited, 0, pt(-18.0, 127.0)));
    let want = spline_periodic_handles(&edited).unwrap();
    for (i, (h_in, h_out)) in want.into_iter().enumerate() {
        assert!(handles_match(edited.anchors[i], h_in, h_out), "point {i} is not on the periodic spline: {:?}", edited.anchors[i]);
    }
    for seg in 0..edited.segment_count() {
        assert_ne!(edited.segment(seg), original.segment(seg), "segment {seg} should relax with the run");
    }
    assert_ne!(edited.segment(3), original.segment(3), "a segment far across the seam changes");
}

/// A corner bounds each spline run: both runs beside it are re-solved, while the corner itself
/// keeps its kind and handles.
#[test]
fn reflow_stops_at_corners() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0), (520.0, 60.0)];
    let points: Vec<_> = points.iter().enumerate().map(|(i, &(x, y))| (pt(x, y), i == 4)).collect();
    let original = curvature_spline(&points, false);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 2, pt(130.0, 42.0)));
    assert_eq!(edited.anchors[4], original.anchors[4], "the corner is untouched");
    let left = spline_knot_handles(&edited, &[0, 1, 2, 3, 4]).unwrap();
    for (j, (h_in, h_out)) in [1, 2, 3].into_iter().zip(left) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "left run at point {j}: {:?}", edited.anchors[j]);
    }
    let right = spline_knot_handles(&edited, &[4, 5, 6, 7]).unwrap();
    for (j, (h_in, h_out)) in [5, 6].into_iter().zip(right) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "right run at point {j}: {:?}", edited.anchors[j]);
    }
    assert_eq!(edited.anchors[0], original.anchors[0]);
    assert_eq!(edited.anchors[7], original.anchors[7]);
    for seg in 0..edited.segment_count() {
        assert_ne!(edited.segment(seg), original.segment(seg), "run segment {seg} should relax to its spline");
    }

    // The same holds for a closed path: the corner breaks the loop into one run.
    let mut closed: Vec<_> = points.iter().map(|&(p, _)| (p, false)).collect();
    closed[4].1 = true;
    let original = curvature_spline(&closed, true);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 3, pt(210.0, 184.0)));
    assert_eq!(edited.anchors[4], original.anchors[4], "the corner is untouched");
    let mut knots = vec![4];
    knots.extend([5, 6, 7, 0, 1, 2, 3]);
    knots.push(4);
    let want = spline_knot_handles(&edited, &knots).unwrap();
    for (j, (h_in, h_out)) in [5, 6, 7, 0, 1, 2, 3].into_iter().zip(want) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "closed run at point {j}: {:?}", edited.anchors[j]);
    }
    for seg in 0..edited.segment_count() {
        assert_ne!(edited.segment(seg), original.segment(seg), "closed run segment {seg} should relax to its spline");
    }
}

/// A full reflow relaxes every curvature run to its spline, keeps corners and authored Pen
/// handles as they are, and changes segments well away from the drag.
#[test]
fn reflow_relaxes_the_whole_subpath_and_keeps_corners_and_authored_handles() {
    let points: Vec<_> = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0), (520.0, 60.0)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| (pt(x, y), i == 5))
        .collect();
    let mut original = curvature_spline(&points, false);
    // Give the smooth point after the corner authored Pen handles, off the Curvature rule.
    let authored = Anchor::with_handles(pt(450.0, 102.0), pt(420.0, 80.0), pt(480.0, 140.0));
    original.anchors[6] = authored;
    let authored_is_curvature = is_curvature_smooth(&original, 6);
    assert!(!authored_is_curvature);
    let curvature: Vec<usize> = (0..original.anchors.len()).filter(|&j| is_curvature_smooth(&original, j)).collect();
    assert!(curvature.contains(&1) && curvature.contains(&2) && curvature.contains(&3) && curvature.contains(&4), "{curvature:?}");
    let corner_before = original.anchors[5];
    let mut edited = original.clone();
    let moved = pt(206.0, 196.0);
    assert!(curvature_move_reflow(&mut edited, 3, moved));
    for (i, (before, after)) in original.anchors.iter().zip(&edited.anchors).enumerate() {
        assert_eq!(after.p, if i == 3 { moved } else { before.p });
        assert_eq!(after.kind, before.kind);
    }
    // Every smooth curvature-style point in the run now follows the cubic spline through it.
    let want = spline_knot_handles(&edited, &[0, 1, 2, 3, 4, 5]).unwrap();
    for (j, (h_in, h_out)) in [1, 2, 3, 4].into_iter().zip(want) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "point {j}: {:?}", edited.anchors[j]);
    }
    // The corner and the authored handle stay as they were.
    assert_eq!(edited.anchors[5], corner_before);
    assert_eq!(edited.anchors[6], authored);
    // Segments away from the dragged point change too, including the far end of the run.
    for seg in 0..=4 {
        assert_ne!(edited.segment(seg), original.segment(seg), "segment {seg}");
    }
    assert_ne!(edited.segment(0), original.segment(0), "far segment at the start changes");
    assert_ne!(edited.segment(4), original.segment(4), "far segment at the corner changes");
    for seg in 5..=7 {
        assert_eq!(edited.segment(seg), original.segment(seg), "segment {seg} beyond the corner stays");
    }
}

/// A very small drag of one smooth point blends the handles smoothly from the current curve: every
/// segment moves only a small amount instead of jumping to the spline.
#[test]
fn reflow_blends_a_small_nudge_continuously() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0)];
    let original = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), true);
    let mut edited = original.clone();
    let from = pt(217.0, 120.0);
    let to = pt(217.001, 120.001);
    assert!(curvature_move_reflow(&mut edited, 3, to));
    for seg in 0..original.segment_count() {
        let (a, b) = (original.segment(seg), edited.segment(seg));
        for (u, v) in [a.p0, a.p1, a.p2, a.p3].into_iter().zip([b.p0, b.p1, b.p2, b.p3]) {
            let moved = u.distance(v);
            assert!(moved <= 0.02, "segment {seg} moved by {moved} from a {:.6} pt drag", from.distance(to));
        }
    }
    assert_eq!(edited.anchors[3].p, to);
}

/// Authored handles end a spline run: the authored point stays a fixed boundary, so dragging the
/// far end twice keeps relaxing the run before it and changing segment 3.
#[test]
fn authored_handles_end_a_spline_run_across_drags() {
    let points = [(0.0, 100.0), (80.0, 30.0), (160.0, 10.0), (240.0, 30.0), (320.0, 10.0), (400.0, 30.0), (480.0, 100.0)];
    let mut sp = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), false);
    let p = sp.anchors[3].p;
    let tangent = Vec2::new(1.0, 0.0);
    let authored = Anchor { p, h_in: p - tangent * 40.0, h_out: p + tangent * 40.0, kind: AnchorKind::Smooth };
    sp.anchors[3] = authored;
    assert!(is_spline_smooth(&sp, 3), "the authored handles look like a spline point");
    assert!(!is_curvature_smooth(&sp, 3));
    let flags_before = curvature_style_flags(&sp);
    assert!(!flags_before[3], "authored handles are not a free run point");
    let first = pt(480.0, 200.0);
    assert!(curvature_move_reflow(&mut sp, 6, first));
    assert_eq!(sp.anchors[3], authored, "the authored handles stay");
    let after_first = sp.segment(3);
    let flags_after = curvature_style_flags(&sp);
    assert_eq!(
        flags_after,
        flags_before,
        "the run flags stop changing: spline {:?}, anchors {:?}",
        (0..7).map(|i| is_spline_smooth(&sp, i)).collect::<Vec<_>>(),
        sp.anchors
    );
    let second = pt(480.0, 260.0);
    assert!(curvature_move_reflow(&mut sp, 6, second));
    assert_eq!(sp.anchors[3], authored);
    assert_eq!(curvature_style_flags(&sp), flags_before);
    assert_ne!(sp.segment(3), after_first, "the second drag still affects segment 3");
}

/// A corner boundary uses its real tangent (zero without handles), and the spline stays curvature
/// continuous at the first smooth point after it.
#[test]
fn spline_curvature_matches_after_a_corner_boundary() {
    let points = [(0.0, 100.0), (70.0, 30.0), (160.0, 10.0), (250.0, 50.0), (340.0, 120.0)];
    let points: Vec<_> = points.iter().enumerate().map(|(i, &(x, y))| (pt(x, y), i == 0 || i == 4)).collect();
    let mut sp = curvature_spline(&points, false);
    assert!(curvature_move_reflow(&mut sp, 2, pt(170.0, 90.0)));
    let (s0, s1) = (sp.segment(0), sp.segment(1));
    let (d0, dd0) = (s0.p3 - s0.p2, (s0.p3 - s0.p2) + (s0.p1 - s0.p2));
    let (d1, dd1) = (s1.p1 - s1.p0, (s1.p2 - s1.p1) + (s1.p0 - s1.p1));
    let before = d0.cross(dd0) / d0.hypot().powi(3);
    let after = d1.cross(dd1) / d1.hypot().powi(3);
    assert!((before - after).abs() < 1e-6, "curvature {before} on the left, {after} on the right");
}

/// A zero-length chord does not reject the run: dragging a point onto its neighbor, away again and
/// then dragging another point still relaxes the far segments.
#[test]
fn zero_length_chords_keep_the_run_solvable() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0), (520.0, 60.0)];
    let mut sp = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), false);
    let neighbor = sp.anchors[2].p;
    let flags_start = curvature_style_flags(&sp);
    assert!(curvature_move_reflow(&mut sp, 3, neighbor), "onto the neighbor");
    let flags_on = curvature_style_flags(&sp);
    let anchors_on = sp.anchors.clone();
    assert!(curvature_move_reflow(&mut sp, 3, pt(190.0, 170.0)), "away again");
    let flags_third = curvature_style_flags(&sp);
    let anchors_away = sp.anchors.clone();
    let before = sp.clone();
    assert!(curvature_move_reflow(&mut sp, 5, pt(390.0, 180.0)));
    assert_ne!(
        sp.segment(0),
        before.segment(0),
        "the far starting segment changes: start {flags_start:?}, on {flags_on:?} {anchors_on:?}, third {flags_third:?} {anchors_away:?}, spline {:?}",
        (0..8).map(|i| is_spline_smooth(&sp, i)).collect::<Vec<_>>()
    );
    assert_ne!(sp.segment(6), before.segment(6), "the far ending segment changes");
    assert!(sp.anchors.iter().all(|a| [a.p, a.h_in, a.h_out].iter().all(|q| q.x.is_finite() && q.y.is_finite())));
}

/// A second drag keeps recognizing the spline points and re-solves the whole run again, not
/// falling back to the local rule after the first reflow.
#[test]
fn reflow_keeps_the_same_run_on_a_second_drag() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (405.0, 45.0), (480.0, 102.0), (550.0, 60.0)];
    let points: Vec<_> = points.iter().enumerate().map(|(i, &(x, y))| (pt(x, y), i == 4)).collect();
    let original = curvature_spline(&points, false);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 2, pt(130.0, 42.0)));
    let first = edited.clone();
    assert!(curvature_move_reflow(&mut edited, 2, pt(160.0, 148.0)));
    let want = spline_knot_handles(&edited, &[0, 1, 2, 3, 4]).unwrap();
    for (j, (h_in, h_out)) in [1, 2, 3].into_iter().zip(want) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "point {j} on the second drag: {:?}", edited.anchors[j]);
    }
    assert_ne!(edited.segment(0), first.segment(0), "far segment relaxes again on the second drag");
    assert_ne!(edited.segment(3), first.segment(3), "far segment at the corner relaxes again");

    // A closed all-curvature run stays a periodic-spline run on the second drag too.
    let points: Vec<_> = points.into_iter().map(|(p, _)| (p, false)).collect();
    let original = curvature_spline(&points, true);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 1, pt(40.0, 5.0)));
    let first = edited.clone();
    assert!(curvature_move_reflow(&mut edited, 1, pt(90.0, 55.0)));
    let want = spline_periodic_handles(&edited).unwrap();
    for (i, (h_in, h_out)) in want.into_iter().enumerate() {
        assert!(handles_match(edited.anchors[i], h_in, h_out), "closed point {i} on the second drag: {:?}", edited.anchors[i]);
    }
    assert_ne!(edited.segment(3), first.segment(3), "far segment changes again on the closed run");
}

/// Dragging a different point next still recognizes the whole spline run and re-solves it.
#[test]
fn reflow_after_dragging_a_different_point_keeps_relaxing_the_run() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0), (450.0, 102.0), (520.0, 60.0)];
    let original = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), false);
    let mut edited = original.clone();
    assert!(curvature_move_reflow(&mut edited, 2, pt(130.0, 42.0)));
    let first = edited.clone();
    assert!(curvature_move_reflow(&mut edited, 5, pt(390.0, 150.0)));
    let knots: Vec<usize> = (0..edited.anchors.len()).collect();
    let want = spline_knot_handles(&edited, &knots).unwrap();
    for (j, (h_in, h_out)) in (1..edited.anchors.len() - 1).zip(want) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "point {j} after dragging another point: {:?}", edited.anchors[j]);
    }
    assert_ne!(edited.segment(0), first.segment(0), "far segment near the start relaxes when a different point is dragged");
    assert_ne!(edited.segment(6), first.segment(6), "far segment near the end relaxes when a different point is dragged");
}

#[test]
fn reflow_fits_the_dragged_point_to_the_new_neighbor_tangents() {
    let original = wave();
    for q in [pt(130.0, -60.0), pt(200.0, 230.0), pt(280.0, -40.0), pt(325.0, 205.0)] {
        let mut edited = original.clone();
        assert!(curvature_move_reflow(&mut edited, 2, q));
        let (prev, point, next) = (edited.anchors[1], edited.anchors[2], edited.anchors[3]);
        let (h_in, h_out) = smooth_handles(prev.p, point.p, next.p).unwrap();
        assert_eq!(point.h_in, fit_to_tangent(point.p, h_in, prev.p, prev.h_out), "dragged to {q:?}");
        assert_eq!(point.h_out, fit_to_tangent(point.p, h_out, next.p, next.h_in), "dragged to {q:?}");
    }
}

#[test]
fn reflow_keeps_neighbor_handles_continuous_when_nudging_an_authored_path() {
    let mut path = SubPath::new(
        vec![Anchor::corner(pt(0.0, 0.0)), Anchor::with_handles(pt(100.0, 0.0), pt(100.0, -30.0), pt(100.0, 30.0)), Anchor::corner(pt(200.0, 0.0))],
        false,
    );
    let original = path.anchors[1];
    assert!(curvature_move_reflow(&mut path, 2, pt(200.0, 0.01)));
    let nudged = path.anchors[1];
    assert!(nudged.h_in.distance(original.h_in) < 0.05, "{nudged:?}");
    assert!(nudged.h_out.distance(original.h_out) < 0.05, "{nudged:?}");
}

#[test]
fn reflow_keeps_both_handles_on_one_smooth_tangent() {
    let mut path = SubPath::new(
        vec![Anchor::corner(pt(0.0, 0.0)), Anchor::with_handles(pt(100.0, 0.0), pt(65.0, 0.0), pt(151.0, 0.0)), Anchor::corner(pt(200.0, 0.0))],
        false,
    );
    assert!(curvature_move_reflow(&mut path, 2, pt(166.0, 55.0)));
    let a = path.anchors[1];
    let (left, right) = (a.h_in - a.p, a.h_out - a.p);
    assert!(collinear(left, right) && left.dot(right) < 0.0, "{a:?}");
}

#[test]
fn reflow_separates_coincident_points_without_jumping_the_authored_handles() {
    let mut path = SubPath::new(
        vec![Anchor::corner(pt(0.0, 0.0)), Anchor::with_handles(pt(100.0, 0.0), pt(68.0, -5.0), pt(132.0, 5.0)), Anchor::corner(pt(100.0, 0.0))],
        false,
    );
    let before = path.anchors[1];
    assert!(curvature_move_reflow(&mut path, 2, pt(100.01, 0.0)));
    let after = path.anchors[1];
    assert!(after.h_in.distance(before.h_in) < 0.05 && after.h_out.distance(before.h_out) < 0.05, "{after:?}");
}

#[test]
fn reflow_preserves_the_stationary_tangent_of_a_closed_two_point_path() {
    let mut path = SubPath::new(vec![Anchor::corner(pt(0.0, 0.0)), Anchor::with_handles(pt(100.0, 0.0), pt(100.0, -30.0), pt(100.0, 40.0))], true);
    assert!(curvature_move_reflow(&mut path, 0, pt(-100.0, 0.0)));
    assert_eq!((path.anchors[1].h_in, path.anchors[1].h_out), (pt(100.0, -60.0), pt(100.0, 80.0)));
}

#[test]
fn reflow_keeps_the_outer_handle_continuous_as_two_anchors_meet() {
    let original = curvature_spline(&[(pt(0.0, 0.0), false), (pt(100.0, 0.0), false), (pt(200.0, 0.0), false)], false);
    let mut almost = original.clone();
    assert!(curvature_move_reflow(&mut almost, 2, pt(100.0001, 0.0)));
    let mut exact = original;
    assert!(curvature_move_reflow(&mut exact, 2, pt(100.0, 0.0)));
    let (almost, exact) = (almost.anchors[1], exact.anchors[1]);
    assert!(exact.h_in.distance(almost.h_in) < 0.01, "{exact:?} vs {almost:?}");
    assert_eq!(exact.h_out, exact.p);
}

#[test]
fn reflow_at_contact_has_the_same_limit_from_different_directions() {
    let original = curvature_spline(&[(pt(0.0, 0.0), false), (pt(100.0, 0.0), false), (pt(200.0, 0.0), false)], false);
    let mut at_contact = original.clone();
    assert!(curvature_move_reflow(&mut at_contact, 2, pt(100.0, 0.0)));
    for q in [pt(100.0001, 0.0), pt(100.0, 0.0001), pt(100.0, -0.0001)] {
        let mut nearly = original.clone();
        assert!(curvature_move_reflow(&mut nearly, 2, q));
        assert!(at_contact.anchors[1].h_in.distance(nearly.anchors[1].h_in) < 0.01, "{q:?}");
    }
}

#[test]
fn reflow_preserves_a_scripts_authored_handle_angles_on_a_nudge() {
    let middle = Anchor { p: pt(100.0, 0.0), h_in: pt(65.0, 10.0), h_out: pt(130.0, 25.0), kind: AnchorKind::Smooth };
    let mut path = SubPath::new(vec![Anchor::corner(pt(0.0, 0.0)), middle, Anchor::corner(pt(200.0, 0.0))], false);
    assert!(curvature_move_reflow(&mut path, 2, pt(200.0, 0.01)));
    let after = path.anchors[1];
    assert!(middle.h_in.distance(after.h_in) < 0.05 && middle.h_out.distance(after.h_out) < 0.05, "{after:?}");
}

#[test]
fn reflow_on_either_side_of_an_authored_fold_is_continuous() {
    let original = SubPath::new(
        vec![Anchor::corner(pt(0.0, 0.0)), Anchor::with_handles(pt(100.0, 0.0), pt(70.0, 0.0), pt(130.0, 0.0)), Anchor::corner(pt(80.0, 0.0))],
        false,
    );
    let mut above = original.clone();
    let mut below = original;
    assert!(curvature_move_reflow(&mut above, 2, pt(70.0, -0.0001)));
    assert!(curvature_move_reflow(&mut below, 2, pt(70.0, 0.0001)));
    let (above, below) = (above.anchors[1], below.anchors[1]);
    assert!(above.h_in.distance(below.h_in) < 0.01 && above.h_out.distance(below.h_out) < 0.01, "{above:?} vs {below:?}");
}

#[test]
fn reflow_collapses_neighbor_handles_when_the_path_folds_back() {
    let mut path = curvature_spline(&[(pt(0.0, 0.0), false), (pt(100.0, 0.0), false), (pt(180.0, 90.0), false)], false);
    assert!(path.anchors[1].has_in() && path.anchors[1].has_out());

    assert!(curvature_move_reflow(&mut path, 2, pt(40.0, 0.0)));
    let folded = path.anchors[1];
    assert_eq!(folded.kind, AnchorKind::Smooth);
    assert_eq!((folded.h_in, folded.h_out), (folded.p, folded.p));
}

#[test]
fn moving_a_corner_without_handles_keeps_its_sides_straight() {
    let (d, id) = doc_with_rect();
    let mut sp = d.node(id).unwrap().path_data().unwrap().subpaths[0].clone();
    assert!(curvature_move(&mut sp, 0, pt(80.0, 70.0)));
    assert_eq!((sp.anchors.len(), sp.segment_count()), (4, 4));
    assert!((0..sp.segment_count()).all(|i| sp.segment_is_line(i)));
    assert_eq!(sp.anchors[0], Anchor::corner(pt(80.0, 70.0)));
}

/// A circle's top point dragged far up stretches it into a shape that narrows from its sides
/// toward the point (#6192), instead of swinging out wider than the circle first. The moved point
/// stays smooth, and its segments meet the neighbors' unchanged tangents.
#[test]
fn stretching_a_circle_narrows_toward_the_dragged_point() {
    let k = 100.0 * 0.552_284_749_830_793_4;
    let circle = SubPath::new(
        vec![
            Anchor::with_handles(pt(0.0, -100.0), pt(-k, -100.0), pt(k, -100.0)),
            Anchor::with_handles(pt(100.0, 0.0), pt(100.0, -k), pt(100.0, k)),
            Anchor::with_handles(pt(0.0, 100.0), pt(k, 100.0), pt(-k, 100.0)),
            Anchor::with_handles(pt(-100.0, 0.0), pt(-100.0, k), pt(-100.0, -k)),
        ],
        true,
    );
    // On the circle, the neighbors' tangents match it, and the point keeps the circle's handles.
    let mut near = circle.clone();
    assert!(curvature_move(&mut near, 0, pt(0.0, -100.0)));
    for (a, b) in near.anchors.iter().zip(&circle.anchors) {
        assert!(a.h_in.distance(b.h_in) < 1e-6 && a.h_out.distance(b.h_out) < 1e-6, "{a:?} != {b:?}");
    }
    for top in [-150.0, -250.0, -400.0, -800.0] {
        let mut sp = circle.clone();
        assert!(curvature_move(&mut sp, 0, pt(0.0, top)));
        let a = sp.anchors[0];
        assert_eq!(a.kind, AnchorKind::Smooth);
        assert!(collinear(a.h_in - a.p, a.h_out - a.p) && (a.h_in - a.p).dot(a.h_out - a.p) < 0.0);
        // Segment 0 runs from the top to the right point, segment 3 from the left point to the top.
        for (seg, side) in [(0, 1.0), (3, -1.0)] {
            let c = sp.segment(seg);
            let mut last: Option<f64> = None;
            for j in 0..=200 {
                let t = j as f64 / 200.0;
                let p = c.eval(if side > 0.0 { t } else { 1.0 - t });
                assert!(p.x.abs() <= 100.0 + 1e-9, "top {top}: segment {seg} swings out to x = {}", p.x);
                // From the top down to the side the width only grows.
                if let Some(l) = last {
                    assert!(p.x.abs() >= l - 1e-9, "top {top}: segment {seg} narrows again at t = {t}");
                }
                last = Some(p.x.abs());
            }
        }
    }
}

/// The moved point's handles change continuously while it crosses a neighbor's tangent line, while
/// the line its own handle runs along passes through the neighbor, and while the two lines turn
/// parallel.
#[test]
fn a_moved_point_s_handles_change_continuously() {
    let handles = |sp: &SubPath, q: Point| -> (Vec2, Vec2) {
        let mut sp = sp.clone();
        assert!(curvature_move(&mut sp, 1, q));
        (sp.anchors[1].h_in - q, sp.anchors[1].h_out - q)
    };
    let near = |a: (Vec2, Vec2), b: (Vec2, Vec2)| (a.0 - b.0).hypot() < 0.05 && (a.1 - b.1).hypot() < 0.05;
    // The neighbor's handle points away from the moved point: its line passes through it at y = 0.
    let away = SubPath::new(
        vec![
            Anchor::corner(pt(-100.0, 0.0)),
            Anchor::with_handles(pt(0.0, -20.0), pt(-30.0, -20.0), pt(30.0, -20.0)),
            Anchor::with_handles(pt(100.0, 0.0), pt(200.0, 10.0), pt(0.0, -10.0)),
        ],
        false,
    );
    assert!(near(handles(&away, pt(0.0, -0.001)), handles(&away, pt(0.0, 0.001))));
    // The neighbor's handle runs the same way as the moved point's: their lines are parallel at x = 0.
    let parallel = SubPath::new(
        vec![
            Anchor::corner(pt(-100.0, 0.0)),
            Anchor::with_handles(pt(0.0, -50.0), pt(-30.0, -50.0), pt(30.0, -50.0)),
            Anchor::with_handles(pt(100.0, 0.0), pt(150.0, 0.0), pt(50.0, 0.0)),
        ],
        false,
    );
    assert!(near(handles(&parallel, pt(-0.001, -50.0)), handles(&parallel, pt(0.001, -50.0))));
    // A circle's top dragged across the right point's tangent line, x = 100.
    let k = 100.0 * 0.552_284_749_830_793_4;
    let circle = SubPath::new(
        vec![
            Anchor::with_handles(pt(-100.0, 0.0), pt(-100.0, k), pt(-100.0, -k)),
            Anchor::with_handles(pt(0.0, -100.0), pt(-k, -100.0), pt(k, -100.0)),
            Anchor::with_handles(pt(100.0, 0.0), pt(100.0, -k), pt(100.0, k)),
            Anchor::with_handles(pt(0.0, 100.0), pt(k, 100.0), pt(-k, 100.0)),
        ],
        true,
    );
    for y in [-150.0, -300.0] {
        assert!(near(handles(&circle, pt(99.999, y)), handles(&circle, pt(100.001, y))), "y {y}");
    }
}

#[test]
fn going_on_from_an_end_keeps_the_old_segments() {
    let before = wave();
    let mut sp = before.clone();
    curvature_extend(&mut sp, false, pt(550.0, 120.0), EndCurve::Keep, false);
    assert_eq!(sp.anchors.len(), 6);
    assert!((0..4).all(|i| sp.segment(i) == before.segment(i)));
    // The old end turns smooth, going on along its incoming handle, a third of the chord out.
    let e = sp.anchors[4];
    assert_eq!(e.kind, AnchorKind::Smooth);
    assert!(collinear(e.h_out - e.p, e.p - e.h_in) && (e.h_out - e.p).dot(e.p - e.h_in) > 0.0);
    assert!((e.h_out.distance(e.p) - e.p.distance(pt(550.0, 120.0)) / 3.0).abs() < 1e-9);
    // The new end has no outer handle and one into the curve, mirroring the old end's tangent.
    let n = sp.anchors[5];
    assert_eq!((n.p, n.has_out(), n.kind), (pt(550.0, 120.0), false, AnchorKind::Corner));
    assert_eq!(Some(n.h_in), end_handle(n.p, &e, false));
    // The point placed then curves through its neighbours as a drawn path's points do.
    curvature_extend(&mut sp, false, pt(650.0, 60.0), EndCurve::Smooth, false);
    let drawn = curvature_spline(&[(pt(450.0, 60.0), false), (pt(550.0, 120.0), false), (pt(650.0, 60.0), false)], false);
    assert_eq!((sp.anchors[5].h_in, sp.anchors[5].h_out), (drawn.anchors[1].h_in, drawn.anchors[1].h_out));
    assert!((0..4).all(|i| sp.segment(i) == before.segment(i)));
    // A corner stays one.
    curvature_extend(&mut sp, false, pt(700.0, 100.0), EndCurve::Corner, false);
    assert!(!sp.anchors[6].has_in() && !sp.anchors[6].has_out());
    // From the start: the old segments come one later, and the new end is the first anchor.
    let mut sp = before.clone();
    curvature_extend(&mut sp, true, pt(-100.0, 50.0), EndCurve::Keep, false);
    assert!(sp.anchors[0].p == pt(-100.0, 50.0) && !sp.anchors[0].has_in() && sp.anchors[0].has_out());
    assert!((0..4).all(|i| sp.segment(i + 1) == before.segment(i)));
    // A corner end without handles goes on along its segment's tangent.
    let old = sp.anchors[1];
    assert!(old.has_in() && !old.has_out());
    assert!(collinear(old.h_in - old.p, old.p - before.anchors[1].h_in) && (old.h_in - old.p).dot(old.p - before.anchors[1].h_in) > 0.0);
}

#[test]
fn closing_keeps_the_old_segments() {
    let before = wave();
    let mut sp = before.clone();
    curvature_close(&mut sp, false, EndCurve::Keep);
    assert!(sp.closed && sp.anchors.len() == 5);
    assert!((0..4).all(|i| sp.segment(i) == before.segment(i)));
    // The first anchor gains an incoming handle along its tangent: no kink there.
    let f = sp.anchors[0];
    assert!(f.has_in() && collinear(f.p - f.h_in, before.anchors[1].h_in - f.p));
}

#[test]
fn inserting_a_point_keeps_the_shape() {
    let before = wave();
    let mut sp = before.clone();
    assert_eq!(curvature_insert(&mut sp, 1, 0.3), Some(2));
    assert_eq!(sp.anchors.len(), 6);
    assert_eq!(sp.anchors[2].kind, AnchorKind::Smooth);
    assert!(lies_on(&sp, &before) && lies_on(&before, &sp));
    // On a straight side the point is smooth too, its handles along the side.
    let (d, id) = doc_with_rect();
    let rect = d.node(id).unwrap().path_data().unwrap().subpaths[0].clone();
    let mut sp = rect.clone();
    let i = curvature_insert(&mut sp, 0, 0.5).unwrap();
    assert_eq!(sp.anchors[i].kind, AnchorKind::Smooth);
    assert!(sp.anchors[i].has_in() && sp.anchors[i].has_out());
    assert!(lies_on(&sp, &rect) && lies_on(&rect, &sp));
    assert_eq!(curvature_insert(&mut sp, 99, 0.5), None);
}

/// Dragging a newly inserted point on a curvature run solves the whole run, existing points far
/// from the insertion included, through the cubic spline with the new point.
#[test]
fn inserting_and_dragging_a_point_reflows_the_curvature_run() {
    let points = [(0.0, 80.0), (70.0, 30.0), (144.0, 75.0), (217.0, 120.0), (300.0, 72.0), (375.0, 45.0)];
    let original = curvature_spline(&points.map(|(x, y)| (pt(x, y), false)), false);
    let mut edited = original.clone();
    let moved = pt(190.0, 180.0);
    assert_eq!(curvature_insert_move(&mut edited, 2, 0.5, moved), Some(3));
    assert_eq!(edited.anchors.len(), 7);
    assert_eq!(edited.anchors[3].p, moved);
    assert_eq!(edited.anchors[3].kind, AnchorKind::Smooth);
    let knots: Vec<usize> = (0..edited.anchors.len()).collect();
    let want = spline_knot_handles(&edited, &knots).unwrap();
    for (j, (h_in, h_out)) in (1..edited.anchors.len() - 1).zip(want) {
        assert!(handles_match(edited.anchors[j], h_in, h_out), "point {j} is not on the spline: {:?}", edited.anchors[j]);
    }
    // Existing points on both sides of the insertion, and segments far from it, relax too.
    assert_ne!(edited.anchors[1], original.anchors[1], "an existing point far before the insertion changes");
    assert_ne!(edited.anchors[5], original.anchors[4], "an existing point far after the insertion changes");
    assert_ne!(edited.segment(0), original.segment(0), "far segment before the insertion changes");
    assert_ne!(edited.segment(5), original.segment(4), "far segment after the insertion changes");

    // Insertion starts from the current curve shape: no drag, or a tiny one, does not jump.
    let mut inserted = original.clone();
    let ai = curvature_insert(&mut inserted, 2, 0.5).unwrap();
    let at = inserted.anchors[ai].p;
    assert!(lies_on(&inserted, &original) && lies_on(&original, &inserted));
    let mut held = original.clone();
    assert_eq!(curvature_insert_move(&mut held, 2, 0.5, at), Some(ai));
    assert_eq!(held, inserted, "a zero-distance insertion keeps the current shape");
    let mut tiny = original.clone();
    assert_eq!(curvature_insert_move(&mut tiny, 2, 0.5, at + Vec2::new(0.001, 0.001)), Some(ai));
    for seg in 0..tiny.segment_count() {
        let (a, b) = (inserted.segment(seg), tiny.segment(seg));
        for (u, v) in [a.p0, a.p1, a.p2, a.p3].into_iter().zip([b.p0, b.p1, b.p2, b.p3]) {
            assert!(u.distance(v) < 0.01, "segment {seg} jumps by {}", u.distance(v));
        }
    }
}

/// On a segment away from curvature-style points, inserting and dragging adds a smooth point
/// locally without changing the other handles, as an authored path expects.
#[test]
fn inserting_and_dragging_on_an_authored_segment_keeps_the_other_handles() {
    let original = wave();
    let mut edited = original.clone();
    let moved = pt(300.0, 260.0);
    assert_eq!(curvature_insert_move(&mut edited, 2, 0.5, moved), Some(3));
    assert_eq!(edited.anchors[3].p, moved);
    assert_eq!(edited.anchors[3].kind, AnchorKind::Smooth);
    for (old, new) in [(0, 0), (1, 1), (4, 5)] {
        assert_eq!(edited.anchors[new], original.anchors[old], "anchor {new} keeps its kind and handles");
    }
    for (old, new) in [(0, 0), (1, 1), (3, 4)] {
        assert_eq!(edited.segment(new), original.segment(old), "segment {new} away from the insertion keeps its shape");
    }
}

/// On a straight side the inserted point's handles lie along it, each a third of its own part
/// of the side; a drag then moves it as a smooth Curvature point.
#[test]
fn a_point_inserted_on_a_line_takes_the_chord_rule_and_drags_smooth() {
    let (d, id) = doc_with_rect();
    let rect = d.node(id).unwrap().path_data().unwrap().subpaths[0].clone();
    let mut sp = rect.clone();
    let i = curvature_insert(&mut sp, 0, 0.25).unwrap();
    let (a, prev, next) = (sp.anchors[i], sp.anchors[i - 1].p, sp.anchors[i + 1].p);
    assert!((a.p.distance(a.h_in) - a.p.distance(prev) / 3.0).abs() < 1e-9);
    assert!((a.p.distance(a.h_out) - a.p.distance(next) / 3.0).abs() < 1e-9);
    assert!(collinear(a.h_out - a.p, next - prev) && (a.h_out - a.p).dot(next - prev) > 0.0);
    assert!(sp.segment_is_line(0) || lies_on(&sp, &rect));
    // A drag bends it as a smooth point; the sides beyond stay straight.
    let q = pt(a.p.x, a.p.y - 40.0);
    assert!(curvature_move(&mut sp, i, q));
    let m = sp.anchors[i];
    assert_eq!(Some((m.h_in, m.h_out)), smooth_handles(prev, q, next));
    assert_eq!((sp.anchors.len(), sp.segment_count()), (5, 5));
    assert!((2..sp.segment_count()).all(|s| sp.segment_is_line(s)));
}

#[test]
fn curvature_smooth_uses_the_tool_rule() {
    let mut sp = curvature_spline(&[(pt(0.0, 0.0), true), (pt(100.0, 60.0), true), (pt(200.0, 0.0), false), (pt(300.0, 50.0), false)], false);
    // A corner in the middle takes the bisector handles.
    assert!(curvature_smooth(&mut sp, 1));
    let a = sp.anchors[1];
    assert_eq!((a.kind, Some((a.h_in, a.h_out))), (AnchorKind::Smooth, smooth_handles(pt(0.0, 0.0), a.p, pt(200.0, 0.0))));
    // An end curves into its segment, mirroring its neighbour's tangent.
    assert!(curvature_smooth(&mut sp, 0));
    let e = sp.anchors[0];
    assert!(!e.has_in() && Some(e.h_out) == end_handle(e.p, &sp.anchors[1], true));
    // No direction: a fold, or an end whose neighbour has no handle there, stays as it is.
    let mut fold = SubPath::new(vec![Anchor::corner(pt(0.0, 0.0)), Anchor::corner(pt(100.0, 0.0)), Anchor::corner(pt(0.0, 0.0))], false);
    let before = fold.clone();
    assert!(!curvature_smooth(&mut fold, 1) && !curvature_smooth(&mut fold, 0) && !curvature_smooth(&mut fold, 9));
    assert_eq!(fold, before);
}

/// Removing a point of a path the tool drew leaves the path it draws through the remaining points,
/// open or closed, and two points left are a straight line.
#[test]
fn curvature_remove_curves_through_the_remaining_points() {
    let at = |corners: &[usize]| -> Vec<(Point, bool)> {
        [(0.0, 0.0), (100.0, -80.0), (220.0, 30.0), (300.0, -60.0), (420.0, 10.0), (500.0, -40.0)]
            .iter()
            .enumerate()
            .map(|(j, &(x, y))| (pt(x, y), corners.contains(&j)))
            .collect()
    };
    // A corner in the middle, and corners next to both ends (the ends then have no handle).
    for pts in [at(&[2]), at(&[1, 4]), at(&[])] {
        for closed in [false, true] {
            for i in 0..pts.len() {
                let mut sp = curvature_spline(&pts, closed);
                assert!(curvature_remove(&mut sp, i));
                let rest: Vec<(Point, bool)> = pts.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, &q)| q).collect();
                let want = curvature_spline(&rest, closed);
                assert_eq!(sp.closed, want.closed);
                for (a, b) in sp.anchors.iter().zip(&want.anchors) {
                    assert!(a.h_in.distance(b.h_in) < 1e-6 && a.h_out.distance(b.h_out) < 1e-6, "{pts:?} closed {closed}, point {i}: {a:?} != {b:?}");
                }
            }
        }
    }
    let pts = at(&[2]);
    for closed in [false, true] {
        let mut sp = curvature_spline(&pts[..3], closed);
        assert!(curvature_remove(&mut sp, 1));
        assert!(!sp.closed && sp.segment_is_line(0), "two points are a line: {sp:?}");
    }
    let mut sp = curvature_spline(&pts, false);
    let before = sp.clone();
    assert!(!curvature_remove(&mut sp, 9));
    assert_eq!(sp, before);
}

/// A corner neighbor with handles keeps their directions; its handle on the new segment scales
/// with the segment's chord.
#[test]
fn curvature_remove_keeps_a_corner_neighbors_handle_direction() {
    let corner = Anchor { p: pt(100.0, 0.0), h_in: pt(80.0, -20.0), h_out: pt(120.0, -30.0), kind: AnchorKind::Corner };
    let mut sp = SubPath::new(vec![Anchor::corner(pt(0.0, 0.0)), corner, Anchor::corner(pt(200.0, 0.0)), Anchor::corner(pt(300.0, 0.0))], false);
    assert!(curvature_remove(&mut sp, 2));
    let c = sp.anchors[1];
    assert_eq!(c.h_in, corner.h_in);
    let (old, new) = (corner.h_out - corner.p, c.h_out - c.p);
    assert!(old.cross(new).abs() < 1e-9 && old.dot(new) > 0.0, "{c:?}");
    assert!((new.hypot() / old.hypot() - 2.0).abs() < 1e-9, "the chord doubled: {c:?}");
    // Two anchors left: the corner keeps its handle on the segment that stays.
    let mut sp = SubPath::new(vec![Anchor::corner(pt(0.0, 0.0)), corner, Anchor::corner(pt(200.0, 0.0))], false);
    assert!(curvature_remove(&mut sp, 2));
    assert_eq!((sp.anchors[1].h_in, sp.anchors[1].h_out), (corner.h_in, corner.p));
}

/// A curved end counts as smooth for the toggle: a double-click turns it into a corner.
#[test]
fn double_click_on_a_curved_end_makes_it_a_corner() {
    let sp = curvature_spline(&[(pt(100.0, 300.0), false), (pt(200.0, 200.0), false), (pt(300.0, 300.0), false)], false);
    let (d, id) = doc_with(sp);
    let (s, p) = (selected(id, None), paint());
    let cx = quiet(&d, &s, &p);
    let a = CurvatureTool::default().pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 100.0, 300.0));
    assert!(a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "path.convertAnchor" && v["anchor"] == 0 && v["to"] == "corner")), "{a:?}");
}

/// Double-clicking an unselected path selects it whole for editing, without toggling a point, and
/// the full Down, Up, Down, Up, DoubleClick gesture starts no path and makes no edit.
#[test]
fn double_click_on_an_unselected_path_selects_it() {
    let sp = wave();
    let (d, id) = doc_with(sp.clone());
    let (s, p) = (Selection::default(), paint());
    let cx = quiet(&d, &s, &p);
    let at = sp.segment(1).eval(0.5);
    let mut t = CurvatureTool::default();
    let mut actions = vec![];
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        actions.extend(t.pointer(&cx, &PointerEvent::new(kind, at.x, at.y)));
    }
    assert_eq!(actions, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))], "{actions:?}");
    assert!(actions.iter().all(|a| !matches!(a, Action::Exec(c, _) if c == "path.curvature")), "no path or undo step");
    assert!(!t.busy(), "no transient press state is left");
}

/// A double-click on a path inside a group selects the path itself, entering the group context.
#[test]
fn double_click_on_a_path_in_a_group_selects_the_path() {
    let mut d = Document::new(800.0, 600.0);
    let l = d.layers[0].id;
    let (group, id) = (d.alloc_id(), d.alloc_id());
    let sp = SubPath::polyline(&[pt(100.0, 300.0), pt(300.0, 300.0)], false);
    let path = Node::path(id, PathData::single(sp), Appearance::default_art());
    d.insert(Some(l), 0, Node::new(group, vectorcraft_doc::NodeKind::Group { children: vec![std::sync::Arc::new(path)], clip: false })).unwrap();
    let (s, p) = (Selection::default(), paint());
    let cx = quiet(&d, &s, &p);
    let a = CurvatureTool::default().pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 200.0, 300.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))], "{a:?}");
}

/// A double-click on a compound path's part selects that part for editing.
#[test]
fn double_click_on_a_compound_path_part_selects_the_part() {
    let mut d = Document::new(800.0, 600.0);
    let l = d.layers[0].id;
    let (compound, a_id, b_id) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let part = |id, y| {
        let sp = SubPath::polyline(&[pt(100.0, y), pt(300.0, y)], false);
        std::sync::Arc::new(Node::path(id, PathData::single(sp), Appearance::default_art()))
    };
    let mut node = Node::new(
        compound,
        vectorcraft_doc::NodeKind::Compound { children: vec![part(a_id, 300.0), part(b_id, 200.0)], rule: craft_geom::FillRule::NonZero },
    );
    node.appearance = Appearance::default_art().into();
    d.insert(Some(l), 0, node).unwrap();
    let (s, p) = (Selection::default(), paint());
    let cx = quiet(&d, &s, &p);
    let a = CurvatureTool::default().pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 200.0, 300.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [a_id.0]}))], "{a:?}");
}

/// An Alt-click on either end of a selected open path makes it the current point without
/// converting it, and the next click goes on from it.
#[test]
fn alt_click_on_an_open_end_goes_on_from_it() {
    let (d, id) = doc_with(wave());
    let (s, p) = (selected(id, None), paint());
    let cx = quiet(&d, &s, &p);
    let mut t = CurvatureTool::default();
    let alt = Mods { alt: true, ..Mods::default() };
    for (x, y, ai) in [(450.0, 60.0, 4), (0.0, 100.0, 0)] {
        assert_eq!(t.cursor(&cx, pt(x, y), alt), Cursor::PenContinue);
        let a = press(&mut t, &cx, x, y, true);
        assert_eq!(a, vec![select_point((id, 0, ai))]);
        assert!(!t.busy(), "an Alt-click does not grab the point");
    }
    // As the engine does it: the Alt-clicked end is current, and the next click goes on from it.
    let s = selected(id, Some(0));
    let a = press(&mut t, &quiet(&d, &s, &p), -50.0, 150.0, false);
    assert!(matches!(edit_op(&a[0]), Some(("extend", v)) if v["end"] == "start" && v["from"] == "keep"), "{a:?}");
    // With the start current, an Alt-click on the other end makes that end current; a plain click
    // there closes the path.
    let cx = quiet(&d, &s, &p);
    assert_eq!(t.cursor(&cx, pt(450.0, 60.0), alt), Cursor::PenContinue);
    assert_eq!(press(&mut t, &cx, 450.0, 60.0, true), vec![select_point((id, 0, 4))]);
    assert_eq!(t.cursor(&cx, pt(450.0, 60.0), Mods::default()), Cursor::PenClose);
    assert!(matches!(edit_op(&press(&mut t, &cx, 450.0, 60.0, false)[0]), Some(("close", v)) if v["end"] == "start"));
    // A closed path has no ends: an Alt-click on its first point converts it.
    let mut closed = wave();
    closed.closed = true;
    let (d, id) = doc_with(closed);
    let s = selected(id, None);
    let cx = quiet(&d, &s, &p);
    assert_eq!(t.cursor(&cx, pt(0.0, 100.0), alt), Cursor::PenConvert);
    let a = press(&mut t, &cx, 0.0, 100.0, true);
    assert!(a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "path.convertAnchor" && v["anchor"] == 0)), "{a:?}");
}

/// An Alt-click that starts a path places a corner point, as later Alt-clicks do; a plain click
/// places a smooth one.
#[test]
fn alt_click_starts_a_path_with_a_corner() {
    let d = Document::new(800.0, 600.0);
    let (s, p) = (Selection::default(), paint());
    let cx = quiet(&d, &s, &p);
    for alt in [true, false] {
        let mut t = CurvatureTool::default();
        let a = press(&mut t, &cx, 100.0, 120.0, alt);
        assert!(matches!(&a[0], Action::Exec(c, v) if c == "path.curvature" && v["points"][0]["corner"] == alt), "{a:?}");
        assert_eq!(t.pts, vec![(pt(100.0, 120.0), alt)]);
    }
}

/// A document with one path, `sp`.
fn doc_with(sp: SubPath) -> (Document, NodeId) {
    let mut d = Document::new(800.0, 600.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, PathData::single(sp), Appearance::default_art())).unwrap();
    (d, id)
}

/// Path `id` selected, anchor `current` of its first subpath direct-selected (or none).
fn selected(id: NodeId, current: Option<usize>) -> Selection {
    let mut s = Selection::default();
    s.set([id]);
    if let Some(ai) = current {
        s.anchors.insert(id, [(0, ai)].into());
    }
    s
}

/// A context without snapping.
fn quiet<'a>(d: &'a Document, s: &'a Selection, p: &'a crate::PaintDefaults) -> ToolContext<'a> {
    ToolContext { smart_guides: false, snap_to_point: false, ..cx(d, s, p) }
}

fn press(t: &mut CurvatureTool, cx: &ToolContext, x: f64, y: f64, alt: bool) -> Vec<Action> {
    let ev = PointerEvent::new(PointerKind::Down, x, y).with_mods(Mods { alt, ..Mods::default() });
    let mut a = t.pointer(cx, &ev);
    a.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Up, x, y)));
    a
}

/// With Snap to Pixel on, Smart Guides label the point that a press takes, of the path being drawn or
/// of a selected one, not what the whole pixel beside it lines up with.
#[test]
fn a_hover_on_a_point_labels_it_with_snap_to_pixel() {
    let points = [pt(100.0, 100.0), pt(200.0, 150.0)];
    let (d, id) = doc_with(SubPath::polyline(&points, false));
    let (s, p) = (selected(id, None), paint());
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    let drawing = CurvatureTool { id: Some(id), pts: points.map(|p| (p, false)).to_vec(), ..CurvatureTool::default() };
    for (mut t, active) in [(drawing, true), (CurvatureTool::default(), false)] {
        assert_eq!(t.active(&c).is_some(), active);
        for at in points {
            t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x + 3.2, at.y + 0.1));
            let guides = drawn_smart_guides(&t, &c);
            assert!(matches!(&guides[..], [Overlay::Label { p, text, .. }] if *p == at && text == "anchor"), "active {active}, {at:?}: {guides:?}");
        }
    }
}

/// The op and params of a `path.curvatureEdit` action.
fn edit_op(a: &Action) -> Option<(&str, &Value)> {
    match a {
        Action::Exec(c, v) | Action::Preview(c, v) if c == EDIT => Some((v["op"].as_str()?, v)),
        _ => None,
    }
}

#[test]
fn a_press_on_a_point_selects_it_and_a_drag_moves_it() {
    let (d, id) = doc_with(wave());
    let (s, p) = (selected(id, None), paint());
    let cx = quiet(&d, &s, &p);
    let mut t = CurvatureTool::default();
    assert_eq!(t.cursor(&cx, pt(250.0, 81.0), Mods::default()), Cursor::Move);
    assert_eq!(t.cursor(&cx, pt(450.0, 61.0), Mods::default()), Cursor::PenContinue);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 251.0, 81.0));
    assert!(t.hover.is_some());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 251.0, 81.0));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 2]], "mode": "set"}))]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 260.0, 140.0));
    assert_eq!(a[0], Action::Begin("Curvature".into()));
    let (op, moved) = edit_op(&a[1]).unwrap();
    assert_eq!(op, "move");
    assert_eq!(moved, &json!({"id": id.0, "subpath": 0, "op": "move", "anchor": 2, "x": 260.0, "y": 140.0, "reflow": true}));
    assert!(t.busy());
    t.hover_ended(&cx);
    assert!(t.busy(), "leaving the canvas keeps the active drag");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 260.0, 140.0)), vec![Action::Commit]);
    assert!(t.hover.is_none(), "the release clears any stale hover preview");
    // A press without a drag only selects.
    assert_eq!(press(&mut t, &cx, 100.0, 0.0, false).len(), 1);
}

/// A dropped drag of a point of the path being drawn puts the point back where it was at the
/// press, and the path goes on: the next click adds a point to it.
#[test]
fn a_dropped_drag_puts_the_point_back_and_keeps_drawing() {
    let (d, id) = doc_with(SubPath::polyline(&[pt(100.0, 100.0), pt(200.0, 100.0), pt(300.0, 100.0)], false));
    let (s, p) = (selected(id, None), paint());
    let cx = quiet(&d, &s, &p);
    let mut t = CurvatureTool {
        pts: vec![(pt(100.0, 100.0), false), (pt(200.0, 100.0), false), (pt(300.0, 100.0), false)],
        id: Some(id),
        current: Some(2),
        ..Default::default()
    };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 100.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 220.0, 160.0));
    assert_eq!(a[0], Action::Begin("Curvature".into()));
    assert_eq!(t.pts[1].0, pt(220.0, 160.0));
    assert!(t.drop_press(&cx).is_empty(), "the engine has undone the preview");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 0.0, 0.0)), vec![]);
    assert_eq!(t.pts[1].0, pt(200.0, 100.0), "the point is back");
    assert_eq!(t.current, Some(2), "the current point is the one before the press");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 400.0, 200.0));
    assert!(
        matches!(&a[0], Action::Exec(_, v) if v["id"] == id.0 && v["points"][1]["y"] == 100.0 && v["points"].as_array().unwrap().len() == 4),
        "{a:?}"
    );
}

/// #2120: the dragged end of a slanted straight path keeps to its extension (Smart Guides).
#[test]
fn a_dragged_end_of_a_straight_path_keeps_to_its_extension() {
    let (d, id) = doc_with(SubPath::polyline(&[pt(300.0, 400.0), pt(380.0, 340.0)], false));
    let (s, p) = (selected(id, None), paint());
    let cx = cx(&d, &s, &p);
    let mut t = CurvatureTool::default();
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 380.0, 340.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 421.5, 312.0));
    let moved = a.get(1).and_then(edit_op).map(|(op, v)| (op, v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap()));
    assert!(matches!(moved, Some(("move", x, y)) if (x - 420.0).abs() < 1e-9 && (y - 310.0).abs() < 1e-9), "{a:?}");
}

#[test]
fn alt_click_or_double_click_toggles_and_delete_removes() {
    let (d, id) = doc_with(wave());
    let p = paint();
    let s = selected(id, None);
    let cx = quiet(&d, &s, &p);
    let mut t = CurvatureTool::default();
    let to = |a: &[Action]| a.iter().find(|a| matches!(a, Action::Exec(c, _) if c == "path.convertAnchor")).cloned();
    let a = press(&mut t, &cx, 100.0, 0.0, true);
    assert!(matches!(to(&a), Some(Action::Exec(_, v)) if v["anchor"] == 1 && v["to"] == "corner"), "{a:?}");
    assert_eq!(t.cursor(&cx, pt(100.0, 0.0), Mods { alt: true, ..Mods::default() }), Cursor::PenConvert);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 0.0, 100.0));
    assert!(matches!(to(&a), Some(Action::Exec(_, v)) if v["anchor"] == 0 && v["to"] == "smooth"), "{a:?}");
    // Delete is the tool's while a point is current, and removes it.
    assert!(!t.claims_key(&cx, ToolKey::Delete));
    let s = selected(id, Some(2));
    let cx = quiet(&d, &s, &p);
    assert!(t.claims_key(&cx, ToolKey::Backspace));
    assert_eq!(t.key(&cx, ToolKey::Delete, Mods::default()), vec![delete_point((id, 0, 2))]);
    // Esc lets go of the point.
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    // A Pen endpoint pick on the current anchor does not continue the path as a current end.
    let mut pen = s.clone();
    pen.pen_endpoint = vectorcraft_doc::selection::PenEndpoint(Some((id, (0, 0))));
    let pen_cx = quiet(&d, &pen, &p);
    assert!(current_end(&pen_cx).is_none(), "the automatic Pen endpoint pick is not a current end");
}

#[test]
fn a_press_on_a_segment_adds_a_point_and_a_drag_moves_it_in_one_step() {
    let (d, id) = doc_with(wave());
    let (s, p) = (selected(id, None), paint());
    let cx = quiet(&d, &s, &p);
    let mut t = CurvatureTool::default();
    let on = wave().segment(1).eval(0.5);
    assert_eq!(t.cursor(&cx, on, Mods::default()), Cursor::PenAdd);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, on.x, on.y));
    assert_eq!(a[0], Action::Begin("Curvature".into()));
    assert!(
        matches!(edit_op(&a[1]), Some(("insert", v)) if v["segment"] == 1 && (v["t"].as_f64().unwrap() - 0.5).abs() < 1e-3 && v.get("x").is_none() && v["reflow"] == true)
    );
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, on.x + 1.0, on.y + 40.0));
    assert!(matches!(edit_op(&a[0]), Some(("insert", v)) if v["segment"] == 1 && v["y"] == on.y + 40.0 && v["reflow"] == true), "{a:?}");
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, on.x, on.y + 40.0)), vec![Action::Commit]);
}

#[test]
fn clicks_go_on_from_a_current_end_and_the_other_end_closes() {
    let p = paint();
    let mut sp = wave();
    let mut t = CurvatureTool::default();
    let (d, id) = doc_with(sp.clone());
    let s = selected(id, Some(4));
    let a = press(&mut t, &quiet(&d, &s, &p), 550.0, 120.0, false);
    assert!(matches!(edit_op(&a[0]), Some(("extend", v)) if v["end"] == "end" && v["from"] == "keep" && v["x"] == 550.0), "{a:?}");
    // As the engine does it: the new end is current, and the next click curves through it.
    curvature_extend(&mut sp, false, pt(550.0, 120.0), EndCurve::Keep, false);
    let (d, id) = doc_with(sp.clone());
    let s = selected(id, Some(5));
    let cx = quiet(&d, &s, &p);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 650.0, 60.0));
    let ovs = t.overlays(&cx);
    assert!(ovs.iter().any(|o| matches!(o, Overlay::Path { .. })), "the rubber band shows");
    let from = pt(550.0, 120.0);
    let to = pt(650.0, 60.0);
    assert!(ovs.iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &cx.segment_measure_label(from, to))));
    t.hover_ended(&cx);
    assert!(t.overlays(&cx).is_empty(), "leaving the canvas hides the rubber band and measurement");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Move, to.x, to.y));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })), "the current path's rubber band returns");
    let a = press(&mut t, &cx, 650.0, 60.0, true);
    assert!(matches!(edit_op(&a[0]), Some(("extend", v)) if v["from"] == "smooth"), "{a:?}");
    curvature_extend(&mut sp, false, pt(650.0, 60.0), EndCurve::Smooth, false);
    let (d, id) = doc_with(sp.clone());
    let s = selected(id, Some(6));
    let cx = quiet(&d, &s, &p);
    // The Alt-clicked point stays a corner; a click on the first point closes.
    assert_eq!(t.cursor(&cx, pt(0.0, 100.0), Mods::default()), Cursor::PenClose);
    let a = press(&mut t, &cx, 0.0, 100.0, false);
    assert!(matches!(edit_op(&a[0]), Some(("close", v)) if v["from"] == "corner" && v["end"] == "end"), "{a:?}");
    // Any other end keeps its curve; the start goes on from the start.
    let s = selected(id, Some(0));
    let a = press(&mut t, &quiet(&d, &s, &p), -50.0, 150.0, false);
    assert!(matches!(edit_op(&a[0]), Some(("extend", v)) if v["end"] == "start" && v["from"] == "keep"), "{a:?}");
}

/// The label stays right of and below the pointer in a view turned with Rotate View, both going on
/// from the current end of a selected path and while drawing one, also where the grid moves the next
/// point away from the pointer.
#[test]
fn the_measurement_label_stays_beside_the_pointer_in_a_turned_view() {
    let p = paint();
    let to = pt(650.0, 60.0);
    let hover = |mut t: CurvatureTool, c: &ToolContext| -> (Box<dyn Tool>, Point) {
        t.pointer(c, &PointerEvent::new(PointerKind::Move, to.x, to.y));
        (Box::new(t), to)
    };
    for snap_to_grid in [false, true] {
        let (d, id) = doc_with(wave());
        let s = selected(id, Some(4));
        let c = ToolContext { snap_to_grid, ..quiet(&d, &s, &p) };
        check_label_beside_point("from a selected path's end", &c, |c| hover(CurvatureTool::default(), c));
        let (d, id) = doc_with(SubPath::polyline(&[pt(100.0, 100.0), pt(200.0, 150.0)], false));
        let s = selected(id, None);
        let pts = [(pt(100.0, 100.0), false), (pt(200.0, 150.0), false)];
        let c = ToolContext { snap_to_grid, ..quiet(&d, &s, &p) };
        check_label_beside_point("a path being drawn", &c, |c| {
            hover(CurvatureTool { id: Some(id), pts: pts.to_vec(), ..CurvatureTool::default() }, c)
        });
    }
}

/// With Enable Rubber Band for the Curvature tool off, the preview curve is hidden but
/// Measurement Labels still shows the readout, both while drawing a path and going on from the
/// current end of a selected one.
#[test]
fn the_measurement_label_shows_with_the_rubber_band_off() {
    let p = paint();
    let measure =
        |o: &[Overlay]| o.iter().filter_map(|o| if let Overlay::Measure { text, .. } = o { Some(text.clone()) } else { None }).collect::<Vec<_>>();
    let band = |o: &[Overlay]| o.iter().any(|o| matches!(o, Overlay::Path { .. }));
    let to = pt(650.0, 60.0);
    // Going on from the current end of a selected path.
    let (d, id) = doc_with(wave());
    let s = selected(id, Some(4));
    let on = quiet(&d, &s, &p);
    let off = ToolContext { curvature_rubber_band: false, ..quiet(&d, &s, &p) };
    let mut t = CurvatureTool::default();
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, to.x, to.y));
    let from = pt(450.0, 60.0);
    let o = t.overlays(&off);
    assert_eq!(measure(&o), vec![off.segment_measure_label(from, to)], "{o:?}");
    assert!(!band(&o), "{o:?}");
    let o = t.overlays(&on);
    assert_eq!(measure(&o), vec![on.segment_measure_label(from, to)], "{o:?}");
    assert!(band(&o), "{o:?}");
    // A path being drawn.
    let (d, id) = doc_with(SubPath::polyline(&[pt(100.0, 100.0), pt(200.0, 150.0)], false));
    let s = selected(id, None);
    let on = quiet(&d, &s, &p);
    let off = ToolContext { curvature_rubber_band: false, ..quiet(&d, &s, &p) };
    let mut t = CurvatureTool { id: Some(id), pts: vec![(pt(100.0, 100.0), false), (pt(200.0, 150.0), false)], ..CurvatureTool::default() };
    assert!(t.active(&off).is_some());
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, to.x, to.y));
    let from = pt(200.0, 150.0);
    let o = t.overlays(&off);
    assert_eq!(measure(&o), vec![off.segment_measure_label(from, to)], "{o:?}");
    assert!(!band(&o), "{o:?}");
    let o = t.overlays(&on);
    assert_eq!(measure(&o), vec![on.segment_measure_label(from, to)], "{o:?}");
    assert!(band(&o), "{o:?}");
    for rubber in [true, false] {
        let unlabeled = ToolContext { curvature_rubber_band: rubber, measurement_labels: false, ..quiet(&d, &s, &p) };
        assert!(measure(&t.overlays(&unlabeled)).is_empty());
    }
    // Hovering exactly on the last point measures no segment.
    t.pointer(&off, &PointerEvent::new(PointerKind::Move, from.x, from.y));
    assert!(measure(&t.overlays(&off)).is_empty());
}
