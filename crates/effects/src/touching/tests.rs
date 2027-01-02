use craft_geom::{Affine, Anchor, SubPath, rotate_deg, shapes};
use craft_pathops as po;

use super::*;

/// The Precision the tests close gaps at, in points.
const PRECISION: f64 = 0.01;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PathData {
    shapes::rectangle(Rect::new(x0, y0, x1, y1))
}

fn polygon(points: &[(f64, f64)]) -> SubPath {
    SubPath::polyline(&points.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), true)
}

fn non_zero(paths: &[PathData]) -> Vec<(&PathData, FillRule)> {
    paths.iter().map(|p| (p, FillRule::NonZero)).collect()
}

/// The union of `paths` with their gaps closed at `precision`.
fn united_at(paths: &[PathData], precision: f64) -> PathData {
    let mut closed = paths.to_vec();
    for (i, path) in close_gaps(&non_zero(paths), precision).unwrap() {
        closed[i] = path;
    }
    po::try_unite_all_with(&non_zero(&closed), precision).unwrap()
}

fn united(paths: &[PathData]) -> PathData {
    united_at(paths, PRECISION)
}

fn area(path: &PathData) -> f64 {
    po::area(path, FillRule::NonZero)
}

/// Does `close_gaps` leave all of `paths` as they are?
fn unchanged(paths: &[PathData]) -> bool {
    close_gaps(&non_zero(paths), PRECISION) == Ok(vec![])
}

/// The half of a disk of radius 100 on the right of `x`, or on the left of it.
fn half_disk(x: f64, right: bool) -> PathData {
    let side = if right { 100.0 } else { -100.0 };
    let k = 0.552_284_749_830_793_4;
    let at = |across: f64, y: f64| Point::new(x + side * across, 100.0 * y);
    let anchors = vec![
        Anchor::with_handles(at(0.0, -1.0), at(0.0, -1.0), at(k, -1.0)),
        Anchor::with_handles(at(1.0, 0.0), at(1.0, -k), at(1.0, k)),
        Anchor::with_handles(at(0.0, 1.0), at(k, 1.0), at(0.0, 1.0)),
    ];
    PathData::single(SubPath::new(anchors, true))
}

/// Two half disks with a gap up to the precision make one disk, at any angle and far from the origin. With
/// a wider gap they stay two parts.
#[test]
fn half_disks_with_a_thin_gap_unite_into_one_disk() {
    for (degrees, far) in [(0.0, 0.0), (30.0, 0.0), (90.0, 0.0), (30.0, 12_000.0)] {
        let turn = Affine::translate((far, -far)) * rotate_deg(degrees);
        let halves = |gap: f64| [half_disk(0.0, false), half_disk(gap, true)].map(|p| p.transformed(turn));
        let whole = area(&united(&halves(0.0)));
        for gap in [0.0, 1e-6, 0.000_1, 0.001, PRECISION] {
            let disk = united(&halves(gap));
            assert_eq!(disk.subpaths.len(), 1, "gap {gap}, turned {degrees}, at {far}");
            assert!((area(&disk) - whole).abs() <= 250.0 * PRECISION, "gap {gap}, turned {degrees}, at {far}");
        }
        for gap in [0.012, 0.05] {
            assert_eq!(united(&halves(gap)).subpaths.len(), 2, "gap {gap}, turned {degrees}, at {far}");
        }
    }
}

/// A higher Precision closes no gap wider than the limit, and a lower one closes only gaps up to it.
#[test]
fn the_precision_and_the_limit_bound_the_gap() {
    let squares = |gap: f64| [rect(0.0, 0.0, 10.0, 10.0), rect(10.0 + gap, 0.0, 20.0, 10.0)];
    let parts = |gap: f64, precision: f64| united_at(&squares(gap), precision).subpaths.len();
    assert_eq!((parts(0.02, PRECISION), parts(0.02, 1.0)), (2, 1));
    assert_eq!((parts(0.005, 0.001), parts(0.005, PRECISION)), (2, 1));
    assert_eq!(close_gaps(&non_zero(&squares(2.0 * WIDEST_CLOSED_GAP)), 1.0), Ok(vec![]));
}

#[test]
fn a_short_seam_closes_at_every_precision_that_reaches_it() {
    let shapes = [rect(0.0, 0.0, 1.0, 0.04), rect(1.004, 0.0, 2.0, 0.04)];
    let paths = non_zero(&shapes);
    for precision in [0.01, 0.1, 1.0] {
        let moved = close_gaps(&paths, precision).unwrap();
        let [(1, front)] = moved.as_slice() else { panic!("only the front shape moves at {precision}: {moved:?}") };
        assert!((front.bounds().unwrap().x0 - shapes[0].bounds().unwrap().x1).abs() <= MEETS, "precision {precision}");
    }
}

/// A search that takes too many steps closes no gap and says so.
#[test]
fn a_search_past_its_limit_is_an_error() {
    let squares = [rect(0.0, 0.0, 10.0, 10.0), rect(10.004, 0.0, 20.0, 10.0)];
    assert_eq!(close_gaps_within(&non_zero(&squares), PRECISION, 100), Err(TooManyEdges));
    assert_eq!(close_gaps_within(&non_zero(&squares), PRECISION, MAX_STEPS).unwrap().len(), 1);
}

/// Anchors along a straight edge, closer together than the gap is wide, do not change what closes. Neither
/// does the shape that has them.
#[test]
fn edges_in_many_short_pieces_close() {
    let mut points: Vec<(f64, f64)> = (0..=200).map(|k| (1.004, f64::from(k) * 0.005)).collect();
    points.extend([(2.0, 1.0), (2.0, 0.0)]);
    let pair = [rect(0.0, 0.0, 1.0, 1.0), PathData::single(polygon(&points))];
    assert_eq!(united(&pair).subpaths.len(), 1);
    let [plain, pieces] = pair;
    assert_eq!(united(&[pieces, plain]).subpaths.len(), 1);
}

/// Rounded rectangles have no corners: their straight sides close, and the arcs part from there.
#[test]
fn sides_that_run_into_arcs_close() {
    let rounded = |x: f64| shapes::rounded_rectangle(Rect::new(x, 0.0, x + 20.0, 20.0), 4.0);
    assert_eq!(united(&[rounded(0.0), rounded(20.004)]).subpaths.len(), 1);
}

/// A line has no area, so no shape is put on it, and it does not hide the edge of a shape behind it.
#[test]
fn a_line_without_area_joins_nothing() {
    let line = |x: f64| PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x, 10.0)], false));
    let square = |x: f64| rect(x, 0.0, x + 10.0, 10.0);
    assert!(unchanged(&[line(0.0), square(0.004)]) && unchanged(&[square(0.0), line(10.004)]));
    let moved = close_gaps(&non_zero(&[square(0.0), line(10.004), square(10.004)]), PRECISION).unwrap();
    assert_eq!(moved.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [2]);
}

/// The steps of a search count for the limit of 3D geometry, and stop at it.
#[test]
fn a_search_counts_as_work_for_3d_geometry() {
    let squares = [rect(0.0, 0.0, 10.0, 10.0), rect(10.004, 0.0, 20.0, 10.0)];
    let search = || close_gaps(&non_zero(&squares), PRECISION);
    let before = vectorcraft_three_d::geometry_work();
    assert_eq!(search().unwrap().len(), 1);
    let steps = vectorcraft_three_d::geometry_work() - before;
    assert_eq!(vectorcraft_three_d::within_geometry_work(steps - 1, search), Err(TooManyEdges));
}

/// Merge leaves both keys' shapes unchanged when the work limit stops the second search.
#[test]
fn merge_leaves_every_shape_unchanged_when_a_later_key_runs_out_of_work() {
    let shape = |x, key| Shape::new(rect(x, 0.0, x + 10.0, 10.0), FillRule::NonZero, key);
    let original = [shape(0.0, 0), shape(10.004, 0), shape(30.0, 1), shape(40.004, 1)];
    let mut first_key = original[..2].to_vec();
    let before = vectorcraft_three_d::geometry_work();
    close_shape_gaps(PathfinderOp::Merge, &mut first_key, PRECISION).unwrap();
    let steps = vectorcraft_three_d::geometry_work() - before;
    assert_ne!(first_key[1].path, original[1].path);

    let mut shapes = original.clone();
    let result = vectorcraft_three_d::within_geometry_work(steps, || close_shape_gaps(PathfinderOp::Merge, &mut shapes, PRECISION));
    assert_eq!(result, Err(TooManyEdges));
    assert_eq!(shapes, original);
}

/// Only the near edge of a shape thinner than the gap is moved, so the shape stays.
#[test]
fn a_thin_shape_beside_an_edge_keeps_its_far_edge() {
    let shapes = [rect(0.0, 0.0, 10.0, 10.0), rect(10.004, 0.0, 10.006, 10.0)];
    let moved = close_gaps(&non_zero(&shapes), PRECISION).unwrap();
    let [(1, strip)] = moved.as_slice() else { panic!("only the strip moves: {moved:?}") };
    let bounds = strip.bounds().unwrap();
    assert!((bounds.x0 - 10.0).abs() < 1e-9 && (bounds.x1 - 10.006).abs() < 1e-9, "{bounds:?}");
}

/// The shared corners become one corner each, without a short edge across the closed gap.
#[test]
fn closed_corners_have_one_anchor() {
    let exact = united(&[rect(0.0, 0.0, 10.0, 10.0), rect(10.0, 0.0, 20.0, 10.0)]);
    let closed = united(&[rect(0.0, 0.0, 10.0, 10.0), rect(10.004, 0.0, 20.0, 10.0)]);
    assert_eq!(closed.anchor_count(), exact.anchor_count());
}

#[test]
fn staggered_corners_move_within_precision_and_the_shapes_unite() {
    let paths = [rect(0.0, 0.0, 10.0, 10.0), rect(10.009, 0.008, 20.0, 10.008)];
    let moved = close_gaps(&non_zero(&paths), PRECISION).unwrap();
    let [(1, front)] = moved.as_slice() else { panic!("only the front shape moves: {moved:?}") };
    for (_, _, original) in paths[1].anchors() {
        assert!(front.anchors().any(|(_, _, moved)| original.p.distance(moved.p) <= PRECISION), "{:?}", original.p);
    }
    let union = po::try_unite_all_with(&[(&paths[0], FillRule::NonZero), (front, FillRule::NonZero)], PRECISION).unwrap();
    assert_eq!(union.subpaths.len(), 1);
}

/// A disk in a round hole that is a little larger: the curves beside each other close all the way round.
#[test]
fn curved_edges_close() {
    let hole = |r: f64| {
        let (plate, circle) = (rect(-50.0, -50.0, 50.0, 50.0), shapes::ellipse(Rect::new(-r, -r, r, r)));
        po::boolean(&plate, FillRule::NonZero, &circle, FillRule::NonZero, po::BoolOp::Difference)
    };
    let disk = shapes::ellipse(Rect::new(-20.0, -20.0, 20.0, 20.0));
    let filled = united(&[hole(20.005), disk.clone()]);
    assert_eq!(filled.subpaths.len(), 1);
    assert!((area(&filled) - 10_000.0).abs() < 0.1);
    assert!(unchanged(&[hole(20.1), disk]));
}

/// An edge behind that folds past a corner of the shape in front does not take that shape's edge with it: a wide
/// fold past both corners, and a narrow one past a corner of a long edge.
#[test]
fn an_edge_that_folds_away_is_not_copied() {
    let precision = 0.025;
    let at = |x: f64, y: f64| Point::new(x, y);
    for (width, first, second) in [(1.0, at(10.0, 0.0), at(-10.0, 0.01)), (1000.0, at(-30.0, 0.0), at(930.0, 0.001))] {
        let corner = |p: Point| Anchor::with_handles(p, p, p);
        let folded = PathData::single(SubPath::new(
            vec![
                Anchor::with_handles(at(0.0, 0.0), at(0.0, 0.0), first),
                Anchor::with_handles(at(width, 0.0), second, at(width, 0.0)),
                corner(at(width, -10.0)),
                corner(at(0.0, -10.0)),
            ],
            true,
        ));
        let paths = [folded, rect(0.0, 0.02, width, 10.02)];
        for (i, moved) in close_gaps(&non_zero(&paths), precision).unwrap() {
            let (now, near) = (moved.bounds().unwrap(), paths[i].bounds().unwrap().inflate(2.0 * precision, 2.0 * precision));
            assert_eq!(near.union(now), near, "width {width}: {now:?}");
        }
    }
}

/// The bound on a whole piece holds for a straight and for a curved edge, in both directions.
#[test]
fn every_point_of_a_piece_is_measured_against_the_edge() {
    let at = |x: f64, y: f64| Point::new(x, y);
    let line: PathSeg = Line::new(at(0.0, 0.0), at(1000.0, 0.0)).into();
    let arc: PathSeg = CubicBez::new(at(0.0, 0.0), at(300.0, 400.0), at(700.0, 400.0), at(1000.0, 0.0)).into();
    let spike: PathSeg = CubicBez::new(at(0.0, 0.0), at(-30.0, 0.0), at(930.0, 0.001), at(1000.0, 0.0)).into();
    let moved = |seg: &PathSeg, by: f64| Affine::translate((0.0, by)) * *seg;
    let within = |piece: &PathSeg, edge: &PathSeg, reach: f64| all_within(piece, edge, reach, &Work(Cell::new(MAX_STEPS)));
    for edge in [line, arc] {
        for (by, near) in [(0.0, true), (0.03, true), (0.06, false)] {
            assert_eq!(within(&moved(&edge, by), &edge, 0.05), Ok(near), "{by}");
            assert_eq!(within(&moved(&edge, by).reverse(), &edge, 0.05), Ok(near), "{by}, turned round");
        }
    }
    assert_eq!(within(&spike, &line, 0.05), Ok(false), "a narrow fold past the end");
    assert_eq!(within(&spike, &line, 1.0), Ok(true));
    // The points it is measured at count as work.
    assert_eq!(all_within(&moved(&arc, 0.03), &arc, 0.05, &Work(Cell::new(3))), Err(TooManyEdges));
    assert_eq!(stays_beside(&line, &line, 0.05, &Work(Cell::new(16))), Err(TooManyEdges));
}

/// The rest of an edge that leaves far from the shape behind and comes back to its corner is not part of the thin gap.
#[test]
fn an_edge_that_comes_back_to_its_corner_keeps_its_loop() {
    let at = |x: f64, y: f64| Point::new(x, y);
    let corner = |p: Point| Anchor::with_handles(p, p, p);
    let looped = PathData::single(SubPath::new(
        vec![
            Anchor::with_handles(at(0.0, 0.004), at(0.0, 0.004), at(100.0, 0.004)),
            Anchor::with_handles(at(1.0, 0.004), at(-100.0, 10.004), at(1.0, 0.004)),
            corner(at(1.0, 20.0)),
            corner(at(0.0, 20.0)),
        ],
        true,
    ));
    let right = looped.bounds().unwrap().x1;
    assert!(right > 20.0);
    let paths = [rect(-0.01, -10.0, 1.006, 0.0), looped.clone()];
    for (i, moved) in close_gaps(&non_zero(&paths), 0.01).unwrap() {
        assert!(i == 0 || (moved.bounds().unwrap().x1 - right).abs() < 0.1, "{moved:?}");
    }

    let edge = looped.to_bezpath().segments().next().unwrap();
    let t = 0.0034;
    assert!(edge.eval(t).distance(edge.end()) < 0.05);
    assert!(!is_short(&edge, t, 1.0, 0.05) && !is_short(&edge, 1.0, t, 0.05), "the loop between them");
    assert!(is_short(&edge, 1.0 - 1e-5, 1.0, 0.05) && is_short(&edge, 1.0, 1.0, 0.05));
    let line: PathSeg = Line::new(at(0.0, 0.0), at(1.0, 0.0)).into();
    assert!(is_short(&line, 0.96, 1.0, 0.05) && !is_short(&line, 0.9, 1.0, 0.05));
}

/// A rectangle moves onto the edge of an EvenOdd hole in same-direction contours.
/// With NonZero the inner contour is filled and the rectangle stays in place.
#[test]
fn the_fill_rule_decides_whether_an_inner_edge_can_close_a_gap() {
    let mut plate = rect(0.0, 0.0, 50.0, 50.0);
    plate.subpaths.extend(rect(10.0, 10.0, 40.0, 40.0).subpaths);
    let inset = rect(10.004, 15.0, 20.0, 25.0);
    let search = |rule| close_gaps(&[(&plate, rule), (&inset, FillRule::NonZero)], PRECISION).unwrap();

    let moved = search(FillRule::EvenOdd);
    let [(1, front)] = moved.as_slice() else { panic!("only the inset rectangle moves: {moved:?}") };
    assert!((front.bounds().unwrap().x0 - 10.0).abs() <= MEETS);
    assert!(search(FillRule::NonZero).is_empty());
}

/// Edges that overlap in part, three shapes in a row, four tiles at one corner, and edges at a small angle.
#[test]
fn partly_shared_edges_rows_tiles_and_slanted_edges_close() {
    let g = 0.005;
    let shared_in_part = [rect(0.0, 0.0, 10.0, 10.0), rect(10.0 + g, 4.0, 20.0, 18.0)];
    let row = [rect(0.0, 0.0, 10.0, 10.0), rect(10.0 + g, 0.0, 20.0, 10.0), rect(20.0 + g, 0.0, 30.0, 10.0)];
    let around = [rect(0.0, 0.0, 10.0, 10.0), rect(20.0 + g, 0.0, 30.0, 10.0), rect(10.0 + g, 0.0, 20.0, 10.0)];
    let tiles = [rect(0.0, 0.0, 10.0, 10.0), rect(10.0 + g, 0.0, 20.0, 10.0), rect(0.0, 10.0 + g, 10.0, 20.0), rect(10.0 + g, 10.0 + g, 20.0, 20.0)];
    let slanted = [rect(0.0, 0.0, 10.0, 10.0), PathData::single(polygon(&[(10.001, 0.0), (20.0, 0.0), (20.0, 10.0), (10.009, 10.0)]))];
    for (shapes, whole) in [(&shared_in_part[..], 240.0), (&row[..], 300.0), (&around[..], 300.0), (&tiles[..], 400.0), (&slanted[..], 200.0)] {
        let one = united(shapes);
        assert_eq!(one.subpaths.len(), 1, "{shapes:?}");
        assert!((area(&one) - whole).abs() < 0.3, "{shapes:?}");
    }
}

/// An edge goes on the nearest of two shapes behind it that are both near enough, in either order of those, and
/// past a shape behind both that does not end in the gap.
#[test]
fn an_edge_closes_on_the_nearest_shape() {
    let (far, thin, front) = (rect(0.0, 0.0, 10.0, 10.0), rect(10.004, 0.0, 10.006, 10.0), rect(10.008, 0.0, 20.0, 10.0));
    for behind in [[far.clone(), thin.clone()], [thin, far.clone()]] {
        let mut closed = [behind.to_vec(), vec![front.clone()]].concat();
        for (i, path) in close_gaps(&non_zero(&closed.clone()), PRECISION).unwrap() {
            closed[i] = path;
        }
        let mut spans: Vec<(f64, f64)> = closed.iter().filter_map(PathData::bounds).map(|b| (b.x0, b.x1)).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        for side_by_side in spans.windows(2) {
            assert!((side_by_side[0].1 - side_by_side[1].0).abs() < 1e-9, "{spans:?}");
        }
    }
    let moved = close_gaps(&non_zero(&[rect(-5.0, -5.0, 25.0, 15.0), far, front]), PRECISION).unwrap();
    assert_eq!(moved.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [2]);
}

/// An open path fills up to the line between its ends, and that edge closes too.
#[test]
fn the_closing_edge_of_an_open_path_closes() {
    let points = [(10.004, 0.0), (20.0, 0.0), (20.0, 10.0), (10.004, 10.0)].map(|(x, y)| Point::new(x, y));
    let open = PathData::single(SubPath::polyline(&points, false));
    assert_eq!(united(&[rect(0.0, 0.0, 10.0, 10.0), open]).subpaths.len(), 1);
}

/// A thin slit inside one shape stays as drawn, also when an edge of that shape is moved.
#[test]
fn a_slit_inside_one_shape_stays() {
    let slit = PathData::new(vec![
        polygon(&[(10.004, 0.0), (20.0, 0.0), (20.0, 10.0), (10.004, 10.0)]),
        polygon(&[(20.004, 0.0), (30.0, 0.0), (30.0, 10.0), (20.004, 10.0)]),
    ]);
    assert!(unchanged(std::slice::from_ref(&slit)));
    let one = united(&[rect(0.0, 0.0, 10.0, 10.0), slit]);
    assert_eq!(one.subpaths.len(), 2, "the shape and its first part, and its other part");
}

/// Shapes that meet exactly, overlap, lie in each other or touch at one point are not moved.
#[test]
fn shapes_without_a_thin_gap_between_edges_are_not_moved() {
    let square = || rect(0.0, 0.0, 10.0, 10.0);
    let circle = |x: f64| shapes::ellipse(Rect::new(x - 5.0, -5.0, x + 5.0, 5.0));
    let slice = |from: f64, to: f64| {
        let at = |a: f64| (100.0 * f64::to_radians(a).cos(), 100.0 * f64::to_radians(a).sin());
        PathData::single(polygon(&[(0.0, 0.0), at(from), at(to)]))
    };
    let cases = [
        ("exact", [square(), rect(10.0, 0.0, 20.0, 10.0)]),
        ("overlap", [square(), rect(9.995, 0.0, 20.0, 10.0)]),
        ("inside", [square(), rect(0.005, 0.005, 9.995, 9.995)]),
        ("around", [rect(0.005, 0.005, 9.995, 9.995), square()]),
        ("corner", [square(), rect(10.004, 10.004, 20.0, 20.0)]),
        ("tangent circles", [circle(0.0), circle(10.0)]),
        ("near circles", [circle(0.0), circle(10.004)]),
        ("slices from one point", [slice(0.0, 40.0), slice(43.0, 80.0)]),
        ("slices farther apart", [slice(0.0, 40.0), slice(60.0, 80.0)]),
    ];
    for (name, shapes) in cases {
        let paths = non_zero(&shapes);
        for precision in [PRECISION, 0.1, 1.0] {
            assert_eq!(close_gaps(&paths, precision), Ok(vec![]), "{name} at {precision}");
        }
    }
}

/// Coordinates that are not finite or are very large, paths without area and a tiny precision leave all as it is.
#[test]
fn degenerate_paths_are_left_alone() {
    let mut broken = rect(10.004, 0.0, 20.0, 10.0);
    broken.subpaths[0].anchors.first_mut().unwrap().h_out.x = f64::NAN;
    let square = rect(0.0, 0.0, 10.0, 10.0);
    let point = PathData::single(SubPath::new(vec![Anchor::corner(Point::new(10.0, 5.0))], false));
    let far = rect(1e12, 0.0, 2e12, 10.0);
    let shapes = [square.clone(), broken, PathData::default(), point, far, rect(-10.0, 0.0, -0.004, 10.0)];
    let moved = close_gaps(&non_zero(&shapes), PRECISION).unwrap();
    assert_eq!(moved.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [5], "only the sound neighbor of the square");
    let near = [square, rect(10.000_01, 0.0, 20.0, 10.0)];
    for precision in [0.0, 1e-9, -1.0, f64::NAN] {
        assert_eq!(close_gaps(&non_zero(&near), precision), Ok(vec![]), "{precision}");
    }
}

/// A gap that a cut could leave is found along the whole edge, also where the points that a search measures miss
/// it. Shapes that meet, cross at an angle or are farther apart have none, and only the marked ones are looked at.
#[test]
fn shapes_that_may_leave_a_gap_after_a_cut_are_told() {
    let leaves = |back: PathData, front: PathData, joined: bool| {
        may_leave_gaps(&[(back, FillRule::NonZero), (front, FillRule::NonZero)], &[true, joined], PRECISION).unwrap()
    };
    // The long lower side crosses y = 0 between the points that are measured on the edge there.
    let sloped = || PathData::single(polygon(&[(0.0, -0.125), (1000.0, 1.875), (1000.0, 50.0), (0.0, 50.0)]));
    let bar = || rect(0.0, -10.0, 1000.0, 0.0);
    assert!(unchanged(&[sloped(), bar()]));
    assert!(leaves(sloped(), bar(), true));
    assert!(!leaves(sloped(), bar(), false));

    let square = |x: f64| rect(x, 0.0, x + 10.0, 10.0);
    let turned = PathData::single(polygon(&[(10.0, 5.0), (15.0, 10.0), (10.0, 15.0), (5.0, 10.0)]));
    for (front, expected) in [(square(10.004), true), (square(10.0), false), (square(10.02), false), (turned, false)] {
        assert_eq!(leaves(square(0.0), front.clone(), true), expected, "{front:?}");
    }
    // The curve y = 0.1 (x - lowest)², which runs beside a short edge below its lowest point and turns away within
    // a small part of its length.
    for lowest in [0.0, 504.0] {
        let end = |x: f64, third: f64| {
            let (y, slope) = (0.1 * (x - lowest).powi(2), 0.2 * (x - lowest));
            Anchor::with_handles(Point::new(x, y), Point::new(x - third, y - slope * third), Point::new(x + third, y + slope * third))
        };
        let mut ends = [end(0.0, 1000.0 / 3.0), end(1000.0, 1000.0 / 3.0)];
        // The side that closes the shape is straight.
        (ends[0].h_in, ends[1].h_out) = (ends[0].p, ends[1].p);
        let bowl = PathData::single(SubPath::new(ends.to_vec(), true));
        assert!(leaves(bowl, rect(lowest + 0.02, -1.0, lowest + 0.12, -0.004), true), "{lowest}");
    }
    // Half disks beside each other along the diameter, and one in front of the disk's own arc.
    for (x, right, expected) in [(0.004, true, true), (0.0, true, false), (0.0, false, false), (-0.004, false, true)] {
        assert_eq!(leaves(half_disk(0.0, false), half_disk(x, right), true), expected, "{x}, right {right}");
    }
}

/// A curve that runs to the right but turns upright for a small part of its length, beside an edge of a thin bar
/// there, can leave a gap to it. Its directions at the ends of the pieces that are looked at tell nothing of that.
#[test]
fn a_curve_that_turns_between_its_ends_may_leave_a_gap() {
    let c = 65.0 / 128.0;
    // The curve x = 1e8 ((t - c)³ / 3 - 1e-6 (t - c)), y = 1000 t by the powers of t.
    let powers = [1e8 * (1e-6 * c - c * c * c / 3.0), 1e8 * (c * c - 1e-6), -1e8 * c, 1e8 / 3.0];
    let first = powers[0] + powers[1] / 3.0;
    let second = powers[0] + 2.0 * powers[1] / 3.0 + powers[2] / 3.0;
    let mut curve = BezPath::new();
    curve.move_to((powers[0], 0.0));
    curve.curve_to((first, 1000.0 / 3.0), (second, 2000.0 / 3.0), (powers.iter().sum::<f64>(), 1000.0));
    curve.line_to((-1e7, 1000.0));
    curve.line_to((-1e7, 0.0));
    curve.close_path();
    let left = 0.067_666_666_666_7;
    let paths = [PathData::from_bezpath(&curve), rect(-1e7, 506.7925, 1e7, 506.8325), rect(left, 0.0, left + 1.0, 1000.0)];
    let paths = paths.map(|path| (path, FillRule::NonZero));
    assert_eq!(may_leave_gaps(&paths, &[false, false, true], PRECISION), Ok(true));
}

/// Merge closes gaps between shapes of one fill only, and Divide closes none.
#[test]
fn only_shapes_that_an_operation_joins_are_moved() {
    let shapes = |[back, front]: [u64; 2]| {
        [Shape::new(rect(0.0, 0.0, 10.0, 10.0), FillRule::NonZero, back), Shape::new(rect(10.004, 0.0, 20.0, 10.0), FillRule::NonZero, front)]
    };
    let moves = |op: PathfinderOp, keys: [u64; 2]| {
        let mut moved = shapes(keys);
        close_shape_gaps(op, &mut moved, PRECISION).unwrap();
        moved[1].path != shapes(keys)[1].path
    };
    assert!(moves(PathfinderOp::Unite, [0, 1]) && moves(PathfinderOp::Exclude, [0, 1]) && moves(PathfinderOp::Merge, [3, 3]));
    assert!(!moves(PathfinderOp::Merge, [0, 1]) && !moves(PathfinderOp::Divide, [0, 0]) && !moves(PathfinderOp::MinusFront, [0, 0]));
}
