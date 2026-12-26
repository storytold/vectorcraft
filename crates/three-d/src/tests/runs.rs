//! Revolve's side as numbered surfaces, one for each run of the profile between corner anchors.
use std::f64::consts::PI;

use crate::*;
use craft_geom::{Anchor, SubPath};

fn profile(data: &str) -> PathData {
    PathData::from_bezpath(&BezPath::from_svg(data).unwrap())
}

/// The surfaces of `path` swept about the left of `bounds`.
fn listed(path: &PathData, bounds: Rect, o: Revolve) -> Vec<SolidSurface> {
    revolve_surfaces(path, bounds, Revolve { map_runs: true, ..o })
}

/// `listed` for a full turn, as each surface's width and height rounded to a thousandth of a point.
fn sizes(path: &PathData, bounds: Rect) -> Vec<(f64, f64)> {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    listed(path, bounds, Revolve::default()).iter().map(|s| (round(s.width), round(s.height))).collect()
}

fn signed_area(points: &[Point]) -> f64 {
    points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>() / 2.0
}

fn centroid(points: &[Point]) -> Point {
    let n = points.len() as f64;
    Point::new(points.iter().map(|p| p.x).sum::<f64>() / n, points.iter().map(|p| p.y).sum::<f64>() / n)
}

#[test]
fn a_straight_wall_is_one_surface_as_wide_as_its_sweep() {
    let (path, bounds) = (profile("M50 0 L50 80"), Rect::new(0.0, 0.0, 50.0, 80.0));
    let full = listed(&path, bounds, Revolve::default());
    assert_eq!(full.iter().map(|s| s.kind).collect::<Vec<_>>(), [SurfaceKind::Wall]);
    assert!((full[0].width - 100.0 * PI).abs() < 1e-9 && (full[0].height - 80.0).abs() < 1e-6, "{full:?}");
    let half = Revolve { angle: 180.0, cap_ends: false, ..Revolve::default() };
    let open = listed(&path, bounds, half);
    assert_eq!(open.len(), 1);
    assert!((open[0].width - 50.0 * PI).abs() < 1e-9, "{open:?}");
    // With Cap on the two cut faces follow it, each the region between the wall and the axis.
    let closed = listed(&path, bounds, Revolve { cap_ends: true, ..half });
    assert!(closed[0].kind == SurfaceKind::Wall && closed.len() == 3, "{closed:?}");
    for cut in &closed[1..] {
        assert!(matches!(cut.kind, SurfaceKind::End(_)));
        assert!((cut.width - 50.0).abs() < 1e-9 && (cut.height - 80.0).abs() < 1e-9 && cut.center == Some(Point::new(25.0, 40.0)), "{cut:?}");
    }
    assert_ne!(closed[1].kind, closed[2].kind);
}

#[test]
fn surfaces_follow_the_path_from_its_first_anchor() {
    let bounds = Rect::new(0.0, 0.0, 40.0, 80.0);
    let around = 251.327;
    assert_eq!(sizes(&profile("M0 0 L40 0 L40 80"), bounds), [(around, 40.0), (around, 80.0)]);
    // The path reversed numbers them the other way.
    assert_eq!(sizes(&profile("M40 80 L40 0 L0 0"), bounds), [(around, 80.0), (around, 40.0)]);
    // Contours number in turn.
    assert_eq!(sizes(&profile("M40 0 L40 30 M40 50 L40 60"), bounds), [(around, 30.0), (around, 10.0)]);
}

#[test]
fn a_part_on_the_axis_sweeps_no_surface() {
    let bounds = Rect::new(0.0, 0.0, 40.0, 80.0);
    assert_eq!(listed(&profile("M0 0 L0 80"), bounds, Revolve::default()), []);
    // It also ends the run before it and starts another.
    let heights = |d: &str| sizes(&profile(d), bounds).into_iter().map(|(_, h)| h).collect::<Vec<_>>();
    assert_eq!(heights("M20 0 L0 0 L0 80 L40 80"), [20.0, 40.0]);
    // The side of a closed square that lies on the axis is left out until the axis moves away.
    let square = profile("M0 0 L40 0 L40 80 L0 80 Z");
    assert_eq!(heights("M0 0 L40 0 L40 80 L0 80 Z"), [40.0, 80.0, 40.0]);
    let ring = Revolve { offset: 50.0, ..Revolve::default() };
    assert_eq!(listed(&square, bounds, ring).len(), 4);
    let half = Revolve { angle: 180.0, cap_ends: true, ..Revolve::default() };
    let cut = listed(&square, bounds, half);
    assert_eq!(cut.len(), 5);
    assert!(cut[3..].iter().all(|s| (s.width, s.height) == (40.0, 80.0)), "{cut:?}");
}

/// Two contours that lie on each other leave nothing to cut under the even-odd rule.
#[test]
fn cut_faces_are_listed_where_the_fill_rule_fills_the_profile() {
    let twice = profile("M0 0 L40 0 L40 80 L0 80 Z M0 0 L40 0 L40 80 L0 80 Z");
    let bounds = Rect::new(0.0, 0.0, 40.0, 80.0);
    for (fill_rule, cuts) in [(FillRule::EvenOdd, 0), (FillRule::NonZero, 2)] {
        let o = Revolve { angle: 180.0, cap_ends: true, map_runs: true, fill_rule, ..Revolve::default() };
        let ends = listed(&twice, bounds, o).iter().filter(|s| matches!(s.kind, SurfaceKind::End(_))).count();
        assert_eq!(ends, cuts, "{fill_rule:?}");
        // Seen from behind, the cut faces show their outsides.
        let faces = revolve(&twice, bounds, Revolve { rotation_y: 180.0, ..o }).unwrap();
        assert_eq!(faces.iter().filter(|f| f.end.is_some()).count(), cuts, "{fill_rule:?}");
    }
}

/// A contour that goes round a rectangle and back the other way fills none of it, and neither does an
/// open one that goes down a wall and back.
#[test]
fn a_profile_that_runs_back_over_itself_has_no_cut_faces() {
    let bounds = Rect::new(0.0, 0.0, 40.0, 80.0);
    let o = Revolve { angle: 180.0, cap_ends: true, map_runs: true, rotation_y: 180.0, ..Revolve::default() };
    for data in ["M10 0 L40 0 L40 80 L10 80 L10 0 L10 80 L40 80 L40 0 Z", "M40 0 L40 80 L40 0"] {
        let path = profile(data);
        let surfaces = listed(&path, bounds, o);
        assert!(!surfaces.is_empty() && surfaces.iter().all(|s| s.kind == SurfaceKind::Wall), "{data}: {surfaces:?}");
        let faces = revolve(&path, bounds, o).unwrap();
        assert!(!faces.is_empty(), "{data}");
        assert!(faces.iter().all(|f| f.end.is_none()), "{data}");
    }
}

/// The outer wall borders a hole along its middle fourth. Both sweeps split the wall at the
/// crossings and lay out its art the same way round.
#[test]
fn a_wall_that_borders_a_hole_in_part_is_laid_out_the_same_way_in_the_mesh() {
    let path = profile("M10 0 L60 0 L60 80 L10 80 Z M40 35 L80 35 L80 55 L40 55 Z");
    let bounds = path.bounds().unwrap();
    // A quarter turn, so the way across the page is the way round the sweep.
    let o = Revolve {
        angle: 90.0,
        cap_ends: false,
        map_runs: true,
        fill_rule: FillRule::EvenOdd,
        rotation_x: 0.0,
        rotation_y: 0.0,
        ..Revolve::default()
    };
    let rises = |points: Vec<(f64, f64)>| {
        let first = points.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let last = points.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        last.1 > first.1
    };
    let bands = [(0.0, 35.0, true), (35.0, 55.0, false), (55.0, 80.0, true)];
    let band = |ys: &[f64], outward| {
        let lo = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        bands.iter().position(|&(a, b, out)| (lo - a).abs() < 1e-6 && (hi - b).abs() < 1e-6 && outward == out).unwrap()
    };
    let faces = revolve(&path, bounds, o).unwrap();
    let mut drawn = vec![];
    let mut drawn_bands = [false; 3];
    for c in faces.iter().filter_map(|f| f.surface.as_ref()).filter(|c| c.surface == 1) {
        let ys: Vec<_> = c.page.iter().map(|p| p.y).collect();
        drawn_bands[band(&ys, c.outward)] = true;
        drawn.extend(c.page.iter().zip(&c.uv).map(|(page, uv)| (page.x, uv.x)));
    }
    let (mesh, on) = revolve_mesh_numbered(&path, FillRule::EvenOdd, bounds, o).unwrap();
    let mut kept = vec![];
    let mut kept_bands = [false; 3];
    for (triangle, on) in mesh.triangles.iter().zip(&on) {
        let Some((1, points)) = on else { continue };
        let ys = triangle.map(|k| bounds.center().y - mesh.positions[k as usize][1]);
        kept_bands[band(&ys, mesh.normals[triangle[0] as usize][2] > 0.0)] = true;
        kept.extend(triangle.iter().zip(points).map(|(k, uv)| (mesh.positions[*k as usize][0], uv.x)));
    }
    assert_eq!(drawn_bands, [true; 3]);
    assert_eq!(kept_bands, drawn_bands);
    assert_eq!(rises(drawn), rises(kept));
}

#[test]
fn only_corner_anchors_divide_the_profile() {
    let bounds = Rect::new(0.0, 0.0, 60.0, 80.0);
    let at = |x: f64, y: f64| Point::new(x, y);
    let swept = |middle: Anchor| {
        let path = PathData::new(vec![SubPath::new(vec![Anchor::corner(at(40.0, 0.0)), middle, Anchor::corner(at(40.0, 80.0))], false)]);
        sizes(&path, bounds).len()
    };
    assert_eq!(swept(Anchor::smooth(at(60.0, 40.0), at(60.0, 60.0))), 1);
    assert_eq!(swept(Anchor::corner(at(60.0, 40.0))), 2);
    // A closed contour whose first anchor is smooth has one surface across it.
    let teardrop = |first: Anchor| {
        let anchors = vec![first, Anchor::corner(at(30.0, 80.0)), Anchor::corner(at(20.0, 40.0))];
        sizes(&PathData::new(vec![SubPath::new(anchors, true)]), bounds).len()
    };
    assert_eq!(teardrop(Anchor::smooth(at(40.0, 0.0), at(60.0, 0.0))), 2);
    assert_eq!(teardrop(Anchor::corner(at(40.0, 0.0))), 3);
}

#[test]
fn coincident_smooth_anchors_keep_the_run_across_the_seam() {
    let seam = Point::new(30.0, 0.0);
    let smooth = Anchor::smooth(seam, seam);
    let bounds = Rect::new(0.0, -10.0, 40.0, 10.0);
    for (leading, trailing) in [(2, 0), (0, 2), (2, 2)] {
        let mut anchors = vec![smooth; leading + 1];
        anchors.extend([(32.0, 10.0), (40.0, 0.0), (32.0, -10.0)].map(|p| Anchor::corner(Point::new(p.0, p.1))));
        anchors.extend(std::iter::repeat_n(smooth, trailing));
        let points: Vec<_> = anchors.iter().map(|a| a.p).chain([seam]).collect();
        let segments: Vec<_> = (0..anchors.len()).collect();
        let layout_at = |path: &PathData, axis| {
            let layout = crate::runs::Runs::of(path, axis, PI).layout(0, &points, &segments, &[], 1.0);
            [leading, leading + 3].map(|i| layout.corners(i, [points[i], points[i + 1]], axis, [0.0, PI]).unwrap())
        };
        let path = PathData::new(vec![SubPath::new(anchors.clone(), true)]);
        let surfaces = listed(&path, bounds, Revolve::default());
        assert_eq!(surfaces.len(), 3);
        let [(outgoing, out), (incoming, into)] = layout_at(&path, 0.0);
        assert_eq!((outgoing, incoming), (0, 0));
        assert!(into[0].y.abs() < 1e-6);
        assert!(out[0].y > 0.0 && (out[0].y - into[1].y).abs() < 1e-6);
        assert!((out[1].y - surfaces[0].height).abs() < 1e-6);

        let [(outgoing, _), (incoming, _)] = layout_at(&path, seam.x);
        assert_ne!(outgoing, incoming);
        for i in [1, anchors.len() - 1].into_iter().filter(|&i| anchors[i].p == seam) {
            let mut with_corner = anchors.clone();
            with_corner[i] = Anchor::corner(seam);
            let path = PathData::new(vec![SubPath::new(with_corner, true)]);
            assert_eq!(listed(&path, bounds, Revolve::default()).len(), 4);
        }
    }
}

#[test]
fn a_closed_run_starts_at_its_only_corner() {
    let first = Anchor::smooth(Point::new(40.0, 0.0), Point::new(60.0, 0.0));
    let corner = Anchor::corner(Point::new(35.0, 80.0));
    let path = PathData::new(vec![SubPath::new(vec![first, corner], true)]);
    let bounds = Rect::new(0.0, 0.0, 60.0, 80.0);
    let o = Revolve { angle: 90.0, cap_ends: false, map_runs: true, ..Revolve::default() };
    let surfaces = revolve_surfaces(&path, bounds, o);
    assert_eq!(surfaces.len(), 1);
    let height = surfaces[0].height;
    let check = |points: Vec<(f64, f64)>| {
        let mut ends = [false; 2];
        let mut across_first = None;
        for (y, flat_y) in points {
            if (y - 80.0).abs() < 1e-6 {
                if flat_y.abs() < 1e-6 {
                    ends[0] = true;
                } else {
                    assert!((flat_y - height).abs() < 1e-6);
                    ends[1] = true;
                }
            } else if y.abs() < 1e-6 {
                assert!(flat_y > 1e-6 && flat_y < height - 1e-6);
                let previous: f64 = *across_first.get_or_insert(flat_y);
                assert!((flat_y - previous).abs() < 1e-6);
            }
        }
        assert_eq!(ends, [true; 2]);
        assert!(across_first.is_some());
    };
    let faces = revolve(&path, bounds, o).unwrap();
    check(faces.iter().filter_map(|f| f.surface.as_ref()).flat_map(|c| c.page.iter().zip(&c.uv).map(|(page, uv)| (page.y, uv.y))).collect());

    let (mesh, on) = revolve_mesh_numbered(&path, FillRule::NonZero, bounds, o).unwrap();
    let mut kept = vec![];
    for (triangle, on) in mesh.triangles.iter().zip(&on) {
        let Some((0, points)) = on else { continue };
        kept.extend(triangle.iter().zip(points).map(|(k, uv)| (bounds.center().y - mesh.positions[*k as usize][1], uv.y)));
    }
    check(kept);
}

/// Profiles that climb, fall, lie level, wall a hole or run either way round, with their bounds.
fn shapes() -> Vec<(PathData, Rect)> {
    [
        "M0 0 L40 0 L40 80",
        "M40 80 L40 0 L0 0",
        "M20 0 L45 30 L20 60 L60 90",
        "M10 0 L60 0 L60 80 L10 80 Z",
        "M10 80 L60 80 L60 0 L10 0 Z",
        "M10 0 L60 0 L60 80 L10 80 Z M25 20 L25 60 L45 60 L45 20 Z",
    ]
    .into_iter()
    .map(|d| {
        let p = profile(d);
        let b = p.bounds().unwrap();
        (p, b)
    })
    .collect()
}

/// Every face that shows its outside lies within its own surface and reads the right way round: the
/// corners run the same way round on the page as on the flat surface.
#[test]
fn art_on_every_surface_is_inside_it_and_never_mirrored() {
    for (path, bounds) in shapes() {
        for edge in [Edge::Left, Edge::Right] {
            for (rotation_x, rotation_y, angle) in [(0.0, 0.0, 360.0), (-35.0, 20.0, 360.0), (50.0, 140.0, 250.0)] {
                let o = Revolve {
                    map_runs: true,
                    edge,
                    offset: 5.0,
                    rotation_x,
                    rotation_y,
                    angle,
                    shade: false,
                    fill_rule: FillRule::EvenOdd,
                    ..Revolve::default()
                };
                let surfaces = revolve_surfaces(&path, bounds, o);
                let faces = revolve(&path, bounds, o).unwrap();
                let mut seen = vec![false; surfaces.len()];
                for cell in faces.iter().filter_map(|f| f.surface.as_ref()) {
                    let surface = surfaces[cell.surface];
                    let within = |p: &Point| (-1e-6..=surface.width + 1e-6).contains(&p.x) && (-1e-6..=surface.height + 1e-6).contains(&p.y);
                    assert!(cell.uv.len() >= 3, "{cell:?} on {surface:?}");
                    assert!(cell.uv.iter().all(within), "{cell:?} on {surface:?}");
                    let (page, flat) = (signed_area(&cell.page), signed_area(&cell.uv));
                    if cell.outward && page.abs() > 1e-3 {
                        assert!(page * flat > 0.0, "{path:?} {o:?}: {cell:?}");
                        seen[cell.surface] = true;
                    }
                }
                assert!(seen.contains(&true));
            }
        }
    }
}

/// The faces of a cylinder cover its flat surface once.
#[test]
fn the_faces_of_a_wall_cover_its_flat_surface() {
    let (path, bounds) = (profile("M50 0 L50 80"), Rect::new(0.0, 0.0, 50.0, 80.0));
    let faces = revolve(&path, bounds, Revolve { map_runs: true, rotation_x: 20.0, ..Revolve::default() }).unwrap();
    let covered: f64 = faces.iter().filter_map(|f| f.surface.as_ref()).map(|c| signed_area(&c.uv).abs()).sum();
    assert!((covered - 100.0 * PI * 80.0).abs() < 1e-3, "{covered}");
}

/// Splitting the whole side moves a point to the same place of the solid: the middle of each face on
/// the whole side is the middle of that face on its run.
#[test]
fn a_split_keeps_each_point_where_it_is_on_the_solid() {
    for edge in [Edge::Left, Edge::Right] {
        for angle in [360.0, 250.0] {
            for data in ["M10 0 L40 0 L40 80", "M40 80 L25 30 L50 0", "M10 0 L60 0 L60 80 L10 80 Z"] {
                let path = profile(data);
                let bounds = path.bounds().unwrap();
                let o = Revolve { edge, angle, offset: 5.0, rotation_x: 25.0, rotation_y: 10.0, shade: false, ..Revolve::default() };
                let surfaces = revolve_surfaces(&path, bounds, o);
                let whole = revolve(&path, bounds, Revolve { map_surface: true, ..o }).unwrap();
                let runs = revolve(&path, bounds, Revolve { map_runs: true, ..o }).unwrap();
                let mut compared = 0;
                for a in whole.iter().filter_map(|f| f.surface.as_ref()) {
                    // The whole side of a closed profile has one more edge, whose faces are left out.
                    let Some(b) = runs.iter().filter_map(|f| f.surface.as_ref()).find(|b| b.page == a.page) else { continue };
                    let at = centroid(&a.uv);
                    let (run, moved) = revolve_split(&path, bounds, o, at).unwrap();
                    let (surface, on_run) = (surfaces[b.surface], centroid(&b.uv));
                    assert_eq!(run, b.surface, "{data}: {at:?}");
                    let expected = Point::new(on_run.x - surface.width / 2.0, on_run.y - surface.height / 2.0);
                    assert!(moved.distance(expected) < 1e-6, "{data} {angle} {edge:?}: {moved:?} for {expected:?}");
                    compared += 1;
                }
                assert!(compared > 50, "{data}: {compared}");
            }
        }
    }
}

/// A point near an edge of the whole side stays as far from it, inside and past it. An edge of a full
/// turn's side is a quarter turn from the middle of the run.
#[test]
fn a_split_keeps_points_as_far_past_each_edge() {
    let (path, bounds) = (profile("M50 0 L50 80"), Rect::new(0.0, 0.0, 100.0, 80.0));
    let radius = 50.0;
    for edge in [Edge::Left, Edge::Right] {
        for (angle, outside) in [(360.0, 7.0), (360.0, -7.0), (250.0, 7.0), (250.0, -7.0)] {
            let o = Revolve { edge, angle, cap_ends: false, ..Revolve::default() };
            let surfaces = listed(&path, bounds, o);
            assert_eq!(surfaces.len(), 1);
            let (half_width, half_height) = (surfaces[0].width / 2.0, surfaces[0].height / 2.0);
            let sweep = o.angle.to_radians();
            let middle = (surface_middle(sweep, edge) - sweep / 2.0) * radius;
            for sign in [-1.0, 1.0] {
                let x = sign * (half_width + outside);
                let y = sign * (half_height + outside);
                let across = if angle == 360.0 {
                    (Point::new(x, 0.0), Point::new(middle + sign * outside, 0.0))
                } else {
                    (Point::new(middle + x, 0.0), Point::new(x, 0.0))
                };
                for (at, expected) in [across, (Point::new(middle, y), Point::new(0.0, y))] {
                    let (run, moved) = revolve_split(&path, bounds, o, at).unwrap();
                    assert_eq!(run, 0);
                    assert!(moved.distance(expected) < 1e-6, "{edge:?} {angle}: {at:?} moved to {moved:?}, expected {expected:?}");
                }
            }
        }
    }
}

#[test]
fn a_split_keeps_horizontal_offsets_at_and_past_the_axis() {
    let path = profile("M40 0 L0 0");
    let bounds = path.bounds().unwrap();
    for angle in [360.0, 250.0] {
        let o = Revolve { angle, ..Revolve::default() };
        for y in [20.0, 27.0] {
            for x in [-1000.0, 1000.0] {
                let (run, moved) = revolve_split(&path, bounds, o, Point::new(x, y)).unwrap();
                assert_eq!(run, 0);
                assert_eq!(moved.x, x, "{angle}: ({x}, {y})");
            }
        }
    }
}

#[test]
fn a_profile_that_sweeps_nothing_cannot_be_split() {
    let bounds = Rect::new(0.0, 0.0, 40.0, 80.0);
    assert_eq!(revolve_split(&profile("M0 0 L0 80"), bounds, Revolve::default(), Point::ZERO), None);
    assert_eq!(revolve_split(&profile("M40 0 L40 80"), bounds, Revolve::default(), Point::new(f64::NAN, 0.0)), None);
}

/// Each side triangle of the mesh names the surface it lies on, and those of the end caps none.
#[test]
fn the_mesh_numbers_each_run() {
    let path = profile("M20 0 L40 0 L40 80 L20 80");
    let bounds = Rect::new(0.0, 0.0, 40.0, 80.0);
    let o = Revolve { map_runs: true, ..Revolve::default() };
    let surfaces = revolve_surfaces(&path, bounds, o);
    let (mesh, on) = revolve_mesh_numbered(&path, FillRule::NonZero, bounds, o).unwrap();
    assert_eq!(on.len(), mesh.triangles.len());
    let numbers: std::collections::BTreeSet<usize> = on.iter().flatten().map(|(k, _)| *k).collect();
    assert_eq!(numbers.into_iter().collect::<Vec<_>>(), (0..surfaces.len()).collect::<Vec<_>>());
    assert!(on.iter().any(Option::is_none), "the end caps lie on no surface");
    let mut covered = vec![0.0; surfaces.len()];
    for (k, points) in on.iter().flatten() {
        covered[*k] += signed_area(points).abs();
    }
    // The wall's triangles cover it; a disc narrows toward the axis and covers part of its width.
    assert!((covered[1] - surfaces[1].width * surfaces[1].height).abs() < 1e-3, "{covered:?}");
    assert!(covered[0] < surfaces[0].width * surfaces[0].height && covered[0] > 0.0);
}
