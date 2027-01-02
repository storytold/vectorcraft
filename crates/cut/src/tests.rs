use std::sync::Arc;

use craft_geom::{Anchor, FillRule, PathData, SubPath, shapes};
use kurbo::{Affine, BezPath, Point, Rect};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use super::*;

fn node(id: u64, kind: NodeKind) -> Node {
    Node::new(NodeId(id), kind)
}

fn path_node(id: u64, path: PathData) -> Node {
    node(id, NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false })
}

/// A polyline through `pts` (points), closed or open.
fn poly(id: u64, pts: &[(f64, f64)], closed: bool) -> Node {
    let anchors = pts.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect();
    path_node(id, PathData::single(SubPath::new(anchors, closed)))
}

fn square(id: u64, x: f64, y: f64, side: f64) -> Node {
    poly(id, &[(x, y), (x + side, y), (x + side, y + side), (x, y + side)], true)
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

fn first_points(paths: &[craft_plotter::Path]) -> Vec<(f64, f64)> {
    paths.iter().map(|p| p[0]).collect()
}

#[test]
fn overlapping_roots_collect_each_path_at_its_first_visit() {
    let left = Arc::new(square(1, 0.0, 0.0, 10.0));
    let right = Arc::new(square(2, 20.0, 0.0, 10.0));
    let group = Node::group(NodeId(3), vec![Arc::clone(&left), Arc::clone(&right)]);

    let group_first = collect(&[&group, &right], 0.1).unwrap();
    assert_eq!(group_first.paths, collect(&[&left, &right], 0.1).unwrap().paths);

    let path_first = collect(&[&right, &group], 0.1).unwrap();
    assert_eq!(path_first.paths, collect(&[&right, &left], 0.1).unwrap().paths);
}

#[test]
fn paths_inside_groups_and_compound_paths_are_collected_and_other_kinds_are_named() {
    let compound = node(
        3,
        NodeKind::Compound { children: vec![Arc::new(square(4, 0.0, 0.0, 10.0)), Arc::new(square(5, 2.0, 2.0, 4.0))], rule: FillRule::EvenOdd },
    );
    let mut hidden = square(6, 50.0, 50.0, 10.0);
    hidden.visible = false;
    let guide = node(
        7,
        NodeKind::Path { path: shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), rule: FillRule::NonZero, live: None, clipping: false, guide: true },
    );
    let symbol = node(8, NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    let group = Node::group(NodeId(2), vec![Arc::new(compound), Arc::new(hidden), Arc::new(guide), Arc::new(symbol)]);
    let open = poly(9, &[(100.0, 0.0), (110.0, 0.0)], false);
    let design = collect(&[&group, &open], 0.1).unwrap();
    // The compound's two squares, in paint order, then the open path; closed paths end where they start.
    assert_eq!(design.paths.len(), 3);
    assert_eq!(design.paths[0].first(), design.paths[0].last());
    assert_eq!(design.paths[1][0], Point::new(2.0, 2.0));
    assert_eq!(design.paths[2], vec![Point::new(100.0, 0.0), Point::new(110.0, 0.0)]);
    assert_eq!(design.warnings.len(), 1);
    assert!(design.warnings[0].starts_with("symbols"), "{:?}", design.warnings);

    let symbol = node(10, NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    assert_eq!(collect(&[&symbol], 0.1), Err(Error::NothingToCut));

    // A clip group is cut whole, with a warning.
    let clip = node(11, NodeKind::Group { children: vec![Arc::new(square(12, 0.0, 0.0, 10.0)), Arc::new(square(13, 5.0, 5.0, 20.0))], clip: true });
    let design = collect(&[&clip], 0.1).unwrap();
    assert_eq!(design.paths.len(), 2);
    assert!(design.warnings.iter().any(|w| w.starts_with("clipping masks")), "{:?}", design.warnings);

    // A compound shape is cut as its own paths, with a warning; a plain group has none.
    let mut shape = Node::group(NodeId(18), vec![Arc::new(square(19, 0.0, 0.0, 10.0)), Arc::new(square(20, 5.0, 5.0, 10.0))]);
    assert!(collect(&[&shape], 0.1).unwrap().warnings.is_empty());
    shape.extras_mut().compound_shape = true;
    let design = collect(&[&shape], 0.1).unwrap();
    assert_eq!(design.paths.len(), 2);
    assert!(design.warnings.iter().any(|w| w.starts_with("compound shapes")), "{:?}", design.warnings);

    // A path with a live effect is cut along its own line, with a warning; a hidden effect counts for nothing.
    let mut roughened = square(14, 0.0, 0.0, 10.0);
    let effect = |visible| vectorcraft_doc::Effect { id: "distort.roughen".into(), params: serde_json::Value::Null, visible };
    roughened.appearance = vectorcraft_doc::Appearance { effects: vec![effect(false)], ..Default::default() }.into();
    assert!(collect(&[&roughened], 0.1).unwrap().warnings.is_empty());
    roughened.appearance = vectorcraft_doc::Appearance { effects: vec![effect(true)], ..Default::default() }.into();
    let design = collect(&[&roughened], 0.1).unwrap();
    assert_eq!(design.paths.len(), 1);
    assert!(design.warnings.iter().any(|w| w.starts_with("effects")), "{:?}", design.warnings);
    // So does a fill's effect, and not a hidden fill's.
    for visible in [true, false] {
        roughened.appearance = vectorcraft_doc::Appearance::default_art().into();
        let fill = roughened.appearance.fill_mut().unwrap();
        fill.effects = vec![effect(true)];
        fill.visible = visible;
        let warnings = collect(&[&roughened], 0.1).unwrap().warnings;
        assert_eq!(warnings.iter().any(|w| w.starts_with("effects")), visible, "{warnings:?}");
    }

    // An enabled opacity mask leaves the path whole, with one warning for all masked paths.
    let mut masked = square(15, 0.0, 0.0, 10.0);
    let mut mask = vectorcraft_doc::OpacityMask::new(square(16, 2.0, 2.0, 4.0), true);
    masked.extras_mut().mask = Some(Box::new(mask.clone()));
    let mut other_masked = square(17, 20.0, 0.0, 10.0);
    other_masked.extras_mut().mask = Some(Box::new(mask.clone()));
    let design = collect(&[&masked, &other_masked], 0.1).unwrap();
    assert_eq!(design.paths, collect(&[&square(15, 0.0, 0.0, 10.0), &square(17, 20.0, 0.0, 10.0)], 0.1).unwrap().paths);
    assert_eq!(design.warnings.len(), 1);
    assert!(design.warnings[0].starts_with("opacity masks"), "{:?}", design.warnings);
    mask.disabled = true;
    masked.extras_mut().mask = Some(Box::new(mask));
    assert!(collect(&[&masked], 0.1).unwrap().warnings.is_empty());
}

#[test]
fn flattening_stops_once_the_points_pass_the_budget() {
    let circle = shapes::ellipse(Rect::new(0.0, 0.0, 1000.0, 1000.0)).to_bezpath();
    let lines = collect::flatten(&circle, 0.01, usize::MAX).unwrap();
    let all = lines[0].len();
    assert!(all > 100, "{all}");
    assert_eq!(collect::flatten(&circle, 0.01, all).map(|l| l[0].len()), Ok(all));
    assert_eq!(collect::flatten(&circle, 0.01, 50), Err(Error::TooManyPoints));
}

#[test]
fn flattening_refuses_a_curve_too_fine_for_the_budget_before_flattening_it() {
    // Flattening either curve within this tolerance would take more than 10^150 steps.
    let circle = shapes::ellipse(Rect::new(0.0, 0.0, 1000.0, 1000.0)).to_bezpath();
    let mut quad = BezPath::new();
    quad.move_to((0.0, 0.0));
    quad.quad_to((500.0, 1000.0), (1000.0, 0.0));
    for curve in [circle, quad] {
        assert_eq!(collect::flatten(&curve, f64::MIN_POSITIVE, craft_plotter::MAX_POINTS), Err(Error::TooManyPoints));
    }
}

#[test]
fn a_straight_curve_is_not_charged_for_moves_the_flattener_does_not_make() {
    // A cubic along a line, its parameter running unevenly: flattened, it is its two ends. At
    // 0.005 mm on the media and a scale of 100, its second derivative alone suggests some 1,600
    // moves, far past what two points left allow.
    let mut cubic = BezPath::new();
    cubic.move_to((0.0, 0.0));
    cubic.curve_to((0.0, 0.0), (512.0, 0.0), (1536.0, 0.0));
    let tolerance = 0.005 / (MM_PER_PT * 100.0);
    assert_eq!(collect::flatten(&cubic, tolerance, 2), Ok(vec![vec![Point::new(0.0, 0.0), Point::new(1536.0, 0.0)]]));
    let mut quad = BezPath::new();
    quad.move_to((0.0, 0.0));
    quad.quad_to((1500.0, 0.0), (1536.0, 0.0));
    assert_eq!(collect::flatten(&quad, tolerance, 2), Ok(vec![vec![Point::new(0.0, 0.0), Point::new(1536.0, 0.0)]]));
}

#[test]
fn a_straight_curve_that_turns_back_is_traced_to_where_it_turns() {
    // Along the x axis out past 76 and back to 10, and out to 50 and back to the start.
    let mut cubic = BezPath::new();
    cubic.move_to((0.0, 0.0));
    cubic.curve_to((100.0, 0.0), (100.0, 0.0), (10.0, 0.0));
    let mut quad = BezPath::new();
    quad.move_to((0.0, 0.0));
    quad.quad_to((100.0, 0.0), (0.0, 0.0));
    for bez in [cubic, quad] {
        let seg = bez.segments().next().unwrap();
        let farthest = (0..=10_000).map(|i| kurbo::ParamCurve::eval(&seg, f64::from(i) / 10_000.0).x).fold(f64::MIN, f64::max);
        assert!(farthest > 50.0 - 1e-9, "{farthest}");
        let lines = collect::flatten(&bez, 0.01, usize::MAX).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let reach = lines[0].iter().map(|p| p.x).fold(f64::MIN, f64::max);
        assert!((reach - farthest).abs() < 0.01, "{reach} {farthest} {lines:?}");
        assert!(lines[0].iter().all(|p| p.y == 0.0), "{lines:?}");
        assert_eq!(lines[0].last(), Some(&kurbo::ParamCurve::end(&seg)));
    }
}

#[test]
fn a_straight_curve_that_only_pauses_is_traced_by_its_ends() {
    // Along the x axis, its speed falling to zero once (at the middle, then at t = 0.2) and
    // rising again: it does not turn back, so its two ends trace it and fit a budget of two
    // points.
    for (p1, p2, end) in [(30.0, 0.0, 30.0), (1.0, -3.0, 13.0)] {
        let mut cubic = BezPath::new();
        cubic.move_to((0.0, 0.0));
        cubic.curve_to((p1, 0.0), (p2, 0.0), (end, 0.0));
        assert_eq!(collect::flatten(&cubic, 0.01, 2), Ok(vec![vec![Point::new(0.0, 0.0), Point::new(end, 0.0)]]), "{p1} {p2} {end}");
    }
}

#[test]
fn a_straight_curve_with_coincident_ends_keeps_its_turns() {
    let mut cubic = BezPath::new();
    cubic.move_to((0.0, 0.0));
    cubic.curve_to((2.0, 0.0), (-2.0, 0.0), (0.0, 0.0));
    let lines = collect::flatten(&cubic, 1.0, 4).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    let extreme = 1.0 / 3.0_f64.sqrt();
    assert!(line.iter().any(|p| (p.x - extreme).abs() < 1e-12), "{line:?}");
    assert!(line.iter().any(|p| (p.x + extreme).abs() < 1e-12), "{line:?}");
    assert_eq!(line.first(), Some(&Point::new(0.0, 0.0)));
    assert_eq!(line.last(), line.first());
}

#[test]
fn a_straight_curve_keeps_turns_at_large_coordinates() {
    // The third and fourth turn back 16 pt past their end, where rounding gives both turns one
    // point; the fourth starts far enough away that its start rounds to steps of 131,072 pt.
    for (start, p1, p2, end, reach) in [
        (-1e21, 1e14, 0.0, 0.0, 1.0),
        (0.0, 0.0, 1e154, 1.0, 1e153),
        (6.77e16, 1.00000161e17, 1e17, 1e17, 1e17),
        (-1e21, 1.00165e17, 9.99999999964e16, 1e17, 1e17),
    ] {
        let mut cubic = BezPath::new();
        cubic.move_to((start, 0.0));
        cubic.curve_to((p1, 0.0), (p2, 0.0), (end, 0.0));
        let lines = collect::flatten(&cubic, 1.0, 4).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].iter().any(|p| p.x > reach), "{lines:?}");
        assert_eq!(lines[0].last(), Some(&Point::new(end, 0.0)));
    }
}

#[test]
fn a_straight_curve_that_never_turns_back_stays_one_line_at_large_coordinates() {
    // Rounding puts both roots of this curve's speed 16 pt past its end, though it never turns.
    let mut cubic = BezPath::new();
    cubic.move_to((-1e21, 0.0));
    cubic.curve_to((100016500000000000.0, 0.0), (99999999999727776.0, 0.0), (1e17, 0.0));
    assert_eq!(collect::flatten(&cubic, 1.0, 2), Ok(vec![vec![Point::new(-1e21, 0.0), Point::new(1e17, 0.0)]]));
}

#[test]
fn a_straight_curve_that_never_turns_back_stays_one_line_with_a_single_rounded_root() {
    // Rounding gives this curve's speed one root, whose point lands 16 pt past its end.
    let mut cubic = BezPath::new();
    cubic.move_to((-1e21, 0.0));
    cubic.curve_to((1.0008470874856786e17, 0.0), (9.999999999275982e16, 0.0), (1e17, 0.0));
    assert_eq!(collect::flatten(&cubic, 1.0, 2), Ok(vec![vec![Point::new(-1e21, 0.0), Point::new(1e17, 0.0)]]));
}

#[test]
fn a_straight_curve_keeps_turns_when_its_steps_square_out_of_range() {
    // The fourth case of a_straight_curve_keeps_turns_at_large_coordinates, scaled by powers of
    // two with its tolerance: the squares of its steps overflow at the first scale and underflow
    // at the second.
    for scale in [2.0_f64.powi(560), 2.0_f64.powi(-600)] {
        let mut cubic = BezPath::new();
        cubic.move_to((-1e21 * scale, 0.0));
        cubic.curve_to((1.00165e17 * scale, 0.0), (9.99999999964e16 * scale, 0.0), (1e17 * scale, 0.0));
        let lines = collect::flatten(&cubic, scale, 4).unwrap();
        assert_eq!(lines.len(), 1, "{scale} {lines:?}");
        assert!(lines[0].iter().any(|p| p.x > 1e17 * scale), "{scale} {lines:?}");
        assert_eq!(lines[0].last(), Some(&Point::new(1e17 * scale, 0.0)));
    }
}

#[test]
fn a_straight_curve_keeps_a_turn_back_that_barely_clears_a_pause() {
    // Its steps give b² just over ac, an excess that a scale with more digits than a power of two
    // would round away: it runs back about 101 pt before going on to its end.
    let k = 2.0_f64.powi(86);
    let mut cubic = BezPath::new();
    cubic.move_to((0.0, 0.0));
    cubic.curve_to((k, 0.0), (-9.0 * k, 0.0), (91.0 * k - 2.0_f64.powi(41), 0.0));
    let lines = collect::flatten(&cubic, 1.0, 4).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].windows(2).any(|w| w[0].x - w[1].x > 1.0), "{lines:?}");
}

#[test]
fn a_straight_diagonal_curve_keeps_a_turn_back_that_rounding_hides_from_its_steps() {
    // Its steps give b² just over ac, by less than the rounding of the steps themselves: it runs
    // back about 2,400 pt between its ends.
    let x = [-1.2379400392853803e27, 2.2437663212047517e27, -3.6364488654008046e27, 6.294581227533023e27];
    let mut cubic = BezPath::new();
    cubic.move_to((x[0], x[0]));
    cubic.curve_to((x[1], x[1]), (x[2], x[2]), (x[3], x[3]));
    let lines = collect::flatten(&cubic, 1.0, 4).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].len() > 2, "{lines:?}");
}

#[test]
fn a_straight_curve_whose_exact_steps_only_pause_stays_one_line() {
    // Its steps give b² equal to ac exactly, so it pauses without turning back; the rounded roots
    // of its speed land 0.875 pt apart in reverse order.
    let k = 2.0_f64.powi(55);
    let mut cubic = BezPath::new();
    cubic.move_to((0.0, 0.0));
    cubic.curve_to((k, 0.0), (-33.0 * k, 0.0), (1123.0 * k, 0.0));
    assert_eq!(collect::flatten(&cubic, 1.0, 2), Ok(vec![vec![Point::new(0.0, 0.0), Point::new(1123.0 * k, 0.0)]]));
}

#[test]
fn a_straight_diagonal_curve_that_runs_out_and_back_keeps_its_turn() {
    // Both control points lie on the line, but the rounded direction puts them about 512 pt off it,
    // half a rounding step at this size.
    let d = (2.0_f64.powi(25) + 1.0) * 2.0_f64.powi(37);
    let mut cubic = BezPath::new();
    cubic.move_to((0.0, 0.0));
    cubic.curve_to((d, 3.0 * d), (d, 3.0 * d), (0.0, 0.0));
    let lines = collect::flatten(&cubic, 1.0, 4).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].iter().any(|p| p.x > d / 2.0), "{lines:?}");
}

#[test]
fn a_curve_that_bends_by_more_than_the_tolerance_at_large_coordinates_is_not_straight() {
    // Its control point lies 0.375 pt off the line, far less than a rounding step of its distance.
    let mut quad = BezPath::new();
    quad.move_to((0.0, 0.0));
    quad.quad_to((2.0_f64.powi(49), 0.375), (2.0_f64.powi(50), 0.0));
    let lines = collect::flatten(&quad, 0.01, 64).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].iter().any(|p| p.y > 0.1), "{lines:?}");
}
#[test]
fn a_single_point_left_out_does_not_count_against_the_budget() {
    let mut open = BezPath::new();
    open.move_to((0.0, 0.0));
    open.line_to((10.0, 0.0));
    open.move_to((20.0, 0.0));
    let mut closed = open.clone();
    closed.close_path();
    for bez in [open, closed] {
        assert_eq!(collect::flatten(&bez, 0.1, 2), Ok(vec![vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0)]]));
    }
}

#[test]
fn collect_refuses_a_tolerance_that_is_not_a_positive_number() {
    let circle = path_node(1, shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)));
    assert!(collect(&[&circle], 0.1).is_ok());
    // Zero last: without the check it asks the flattener for an unbounded number of points.
    for tolerance in [-0.1, f64::NAN, f64::INFINITY, 0.0] {
        assert!(matches!(collect(&[&circle], tolerance), Err(Error::Invalid(_))), "{tolerance}");
    }
}

#[test]
fn inner_paths_are_cut_first_and_then_the_nearest_path_next() {
    // Paint order: the far square, the outer square, the near square, the square inside the outer one.
    let far = square(1, 300.0, 0.0, 20.0);
    let outer = square(2, 0.0, 0.0, 100.0);
    let near_one = square(3, 150.0, 0.0, 20.0);
    let inner = square(4, 40.0, 40.0, 20.0);
    let plan = plan(&[&far, &outer, &near_one, &inner], &Options::default()).unwrap();
    let mm = |x: f64, y: f64| (x * MM_PER_PT, y * MM_PER_PT);
    let starts = first_points(&plan.toolpaths);
    // The outer square starts nearest the origin, but waits for the square inside it.
    let expected = [mm(40.0, 40.0), mm(0.0, 0.0), mm(150.0, 0.0), mm(300.0, 0.0)];
    assert_eq!(starts.len(), expected.len());
    for (got, want) in starts.iter().zip(expected) {
        assert!(near(*got, want), "{starts:?}");
    }
    assert_eq!(plan.path_count, 4);
    let [from, to] = plan.opening_move(Language::Gpgl).unwrap();
    assert!(near(from, (0.0, 0.0)) && near(to, mm(40.0, 40.0)));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
}

#[test]
fn an_open_path_is_cut_from_its_nearer_end() {
    // Laid out at the media's corner, the line runs from 190 pt right of the origin back to it.
    let line = poly(1, &[(200.0, 10.0), (10.0, 10.0)], false);
    let plan = plan(&[&line], &Options::default()).unwrap();
    assert!(near(plan.toolpaths[0][0], (0.0, 0.0)), "{:?}", plan.toolpaths);
    assert!(near(plan.toolpaths[0][1], (190.0 * MM_PER_PT, 0.0)), "{:?}", plan.toolpaths);
}

#[test]
fn overcut_order_keeps_a_fitting_direction() {
    let corner = poly(1, &[(0.0, 0.0), (pt(10.0), 0.0), (pt(10.0), pt(10.0))], false);
    let options = Options { overcut_mm: 1.0, limits: Limits { media_length_mm: Some(100.0), ..Limits::default() }, ..Options::default() };
    // The nearer lower endpoint would overcut above the top edge.
    let fitted = plan(&[&corner], &options).unwrap();
    assert!(near(fitted.toolpaths[0][0], (0.0, 0.0)));
    assert!(fitted.bounds_mm[1] >= 0.0);
    // With room on every side, the nearer lower endpoint remains available.
    let away = Options { layout: Layout { position_mm: (2.0, 2.0), ..Layout::default() }, ..options.clone() };
    let fitted = plan(&[&corner], &away).unwrap();
    assert!(near(fitted.toolpaths[0][0], (12.0, 12.0)));
    // Neither direction fits a sheet exactly as wide as the unextended path.
    let tight = Options { limits: Limits { media_width_mm: Some(10.0), ..options.limits }, ..options };
    assert!(matches!(plan(&[&corner], &tight), Err(Error::PastLimits(_))));
}

#[test]
fn overcut_order_keeps_a_direction_that_fits_the_device_width() {
    // The nearer endpoint sends the blade to 100.018 mm at the corner, or 100.025 mm in HP-GL.
    let corner = poly(1, &[(0.0, 0.0), (pt(99.018), 0.0), (pt(99.018), pt(10.0))], false);
    let mut options =
        Options { language: Language::Hpgl, overcut_mm: 1.0, layout: Layout { position_mm: (0.0, 2.0), ..Layout::default() }, ..Options::default() };
    let roomy = plan(&[&corner], &options).unwrap();
    assert!(near(roomy.toolpaths[0][0], (0.0, 2.0)));

    // Both directions fit in continuous coordinates, but the reversed cut fits once rounded.
    options.limits.media_width_mm = Some(100.02);
    let fitted = plan(&[&corner], &options).unwrap();
    let written = String::from_utf8(encode(&fitted).unwrap().0).unwrap();
    assert!(near(fitted.toolpaths[0][0], (99.018, 12.0)));
    assert!(written.contains("PU3961,0;"), "{written}");

    options.limits.media_width_mm = Some(99.02);
    assert!(matches!(plan(&[&corner], &options).and_then(|p| program(&p)), Err(Error::PastLimits(_))));
}

#[test]
fn overcut_order_keeps_a_direction_that_fits_the_device_feed() {
    let corner = poly(1, &[(0.0, 0.0), (pt(10.0), 0.0), (pt(10.0), pt(10.0))], false);
    let mut options = Options {
        language: Language::Hpgl,
        overcut_mm: 1.0,
        layout: Layout { position_mm: (0.0, 1.005), ..Layout::default() },
        limits: Limits { media_length_mm: Some(100.0), ..Limits::default() },
        ..Options::default()
    };
    let fitted = plan(&[&corner], &options).unwrap();
    assert!(near(fitted.toolpaths[0][0], (10.0, 11.005)));
    assert!(program(&fitted).is_ok());

    // The nearer end overcuts up to y=0.005 mm, which rounds above the top of the longer sheet.
    options.limits.media_length_mm = Some(100.02);
    let fitted = plan(&[&corner], &options).unwrap();
    let written = String::from_utf8(encode(&fitted).unwrap().0).unwrap();
    assert!(near(fitted.toolpaths[0][0], (0.0, 1.005)));
    assert!(written.contains("PU0,3961;"), "{written}");

    options.limits.media_width_mm = Some(10.0);
    assert!(matches!(plan(&[&corner], &options).and_then(|p| program(&p)), Err(Error::PastLimits(_))));
}

#[test]
fn overcut_feed_order_accounts_for_other_paths_at_a_half_step() {
    let top = poly(1, &[(pt(30.0), 0.0), (pt(40.0), 0.0)], false);
    let corner = poly(2, &[(0.0, pt(21.01)), (0.0, pt(31.01)), (pt(10.0), pt(31.01))], false);
    let options = Options {
        language: Language::Hpgl,
        overcut_mm: 1.0,
        layout: Layout { position_mm: (2.0, 0.0075), ..Layout::default() },
        limits: Limits { media_length_mm: Some(100.02), ..Limits::default() },
        ..Options::default()
    };
    // Reversing the nearer cut takes the job's bottom 1 mm farther down. That changes how the
    // encoder rounds the separate top line at a half-device-step boundary.
    let fitted = plan(&[&top, &corner], &options).unwrap();
    let written = String::from_utf8(encode(&fitted).unwrap().0).unwrap();
    assert!(near(fitted.toolpaths[0][0], (2.0, 21.0175)));
    assert!((fitted.bounds_mm[3] - 32.0175).abs() < 1e-9);
    assert!(written.contains(",4000;"), "{written}");
}

#[test]
fn overcut_order_checks_mark_boundaries_in_page_coordinates() {
    let options = Options { overcut_mm: 1.0, ..page_at(100.0, 200.0, MarkSystem::Silhouette) };
    let marks = options.print_and_cut.unwrap().marks;
    let top = marks.inside()[1] + 2.0;
    let right = marks.inside()[2];
    let corner_at = |right: f64| {
        poly(
            1,
            &[(100.0 + pt(right - 10.0), 200.0 + pt(top)), (100.0 + pt(right), 200.0 + pt(top)), (100.0 + pt(right), 200.0 + pt(top + 10.0))],
            false,
        )
    };
    // Forward overcut crosses the right boundary; reverse overcut fits above the corner.
    let fitted = plan(&[&corner_at(right)], &options).unwrap();
    let (ox, oy) = marks.origin_mm();
    assert!(near(fitted.toolpaths[0][0], (right - ox, top + 10.0 - oy)), "{:?}", fitted.toolpaths);
    // Away from the boundary, the closer forward direction is available again.
    let fitted = plan(&[&corner_at(right - 2.0)], &options).unwrap();
    assert!(near(fitted.toolpaths[0][0], (right - 12.0 - ox, top - oy)));
    assert!(matches!(plan(&[&corner_at(right + 1.0)], &options), Err(Error::PastLimits(_))));
}

#[test]
fn overcut_order_keeps_fitting_directions_after_the_pick_limit() {
    let path = vec![(10.0, 10.0), (10.0, 0.0), (0.0, 0.0)];
    let fits = |p: &craft_plotter::Path| {
        let cut = craft_plotter::overcut_path(p, 1.0);
        craft_plotter::find_bbox(&[cut]).is_some_and(|(y0, x0, y1, x1)| check_media(&[x0, y0, x1, y1], &Limits::default()).is_ok())
    };
    let (paths, warning) = order::order_fitting(vec![path; 400], (0.0, 0.0), fits);
    assert_eq!(warning, Some(order::UNSORTED));
    assert_eq!(paths.len(), 400);
    assert!(paths.iter().all(fits));
}

#[test]
fn hpgl_cuts_the_path_nearest_its_opening_position_first() {
    let top = poly(1, &[(0.0, 0.0), (pt(10.0), 0.0)], false);
    let bottom = poly(2, &[(0.0, pt(90.0)), (pt(10.0), pt(90.0))], false);
    let starts_nearer = |plan: &Plan, language| {
        let [origin, first] = plan.opening_move(language).unwrap();
        let [_, other] = plan.toolpaths.as_slice() else { panic!("expected two paths: {:?}", plan.toolpaths) };
        let other_distance = dist(origin, *other.first().unwrap()).min(dist(origin, *other.last().unwrap()));
        assert!(dist(origin, first) < other_distance, "{language:?} {origin:?} {first:?} {other:?}");
    };
    for media_length_mm in [Some(100.0), None] {
        let options = Options {
            language: Language::Hpgl,
            layout: Layout { position_mm: (0.0, 5.0), ..Layout::default() },
            limits: Limits { media_length_mm, ..Limits::default() },
            ..Options::default()
        };
        starts_nearer(&plan(&[&top, &bottom], &options).unwrap(), Language::Hpgl);
        starts_nearer(&plan(&[&top, &bottom], &Options { language: Language::Gpgl, ..options }).unwrap(), Language::Gpgl);
    }
}

#[test]
fn curves_are_flattened_within_the_tolerance_on_the_media() {
    // A circle of 72 pt radius (25.4 mm), cut at twice its size: 50.8 mm on the media.
    let circle = path_node(1, shapes::ellipse(Rect::new(0.0, 0.0, 144.0, 144.0)));
    let options = Options { layout: Layout { scale: 2.0, position_mm: (10.0, 10.0), ..Layout::default() }, ..Options::default() };
    let plan = plan(&[&circle], &options).unwrap();
    let (center, r) = ((60.8, 60.8), 50.8);
    let radius = |p: (f64, f64)| (p.0 - center.0).hypot(p.1 - center.1);
    // The four-curve circle lies within 0.03% of its radius of the true one.
    let curve_error = r * 3e-4;
    let points = &plan.toolpaths[0];
    assert!(points.len() > 16, "{}", points.len());
    for w in points.windows(2) {
        assert!((radius(w[0]) - r).abs() <= curve_error, "{:?} is off the curve", w[0]);
        let mid = ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0);
        assert!(r - radius(mid) <= options.tolerance_mm + curve_error, "a chord strays {} mm from the curve", r - radius(mid));
    }
}

#[test]
fn the_layout_scales_mirrors_turns_and_places_the_design() {
    // A right angle: 25.4 mm across, then 12.7 mm down.
    let pts = vec![vec![Point::new(0.0, 0.0), Point::new(72.0, 0.0), Point::new(72.0, 36.0)]];
    let laid = |layout: Layout| layout.place(&pts).unwrap();
    let check = |layout: Layout, want: [(f64, f64); 3]| {
        let placed = laid(layout);
        for (got, want) in placed.paths[0].iter().zip(want) {
            assert!(near(*got, want), "{layout:?}: {:?}", placed.paths[0]);
        }
        // The first copy maps back onto the art.
        let back = placed.to_document * Point::new(placed.paths[0][1].0, placed.paths[0][1].1);
        assert!((back - Point::new(72.0, 0.0)).hypot() < 1e-9, "{layout:?}: {back:?}");
    };
    check(Layout::default(), [(0.0, 0.0), (25.4, 0.0), (25.4, 12.7)]);
    check(Layout { scale: 2.0, mirror_horizontal: true, position_mm: (10.0, 20.0), ..Layout::default() }, [(60.8, 20.0), (10.0, 20.0), (10.0, 45.4)]);
    check(Layout { mirror_vertical: true, ..Layout::default() }, [(0.0, 12.7), (25.4, 12.7), (25.4, 0.0)]);
    // Clockwise on the media: the edge that ran right runs down.
    check(Layout { rotation_deg: 90.0, ..Layout::default() }, [(12.7, 0.0), (12.7, 25.4), (0.0, 25.4)]);
    check(Layout { origin: Origin::Center, position_mm: (100.0, 100.0), ..Layout::default() }, [(87.3, 93.65), (112.7, 93.65), (112.7, 106.35)]);
}

#[test]
fn copies_follow_in_rows_of_the_given_columns() {
    let pts = vec![vec![Point::new(0.0, 0.0), Point::new(72.0, 0.0), Point::new(72.0, 72.0)]];
    let placed = Layout { copies: 3, columns: 2, spacing_mm: 5.0, position_mm: (1.0, 2.0), ..Layout::default() }.place(&pts).unwrap();
    let starts = first_points(&placed.paths);
    let want = [(1.0, 2.0), (31.4, 2.0), (1.0, 32.4)];
    assert_eq!(starts.len(), 3);
    for (got, want) in starts.iter().zip(want) {
        assert!(near(*got, want), "{starts:?}");
    }
    // Without columns every copy is in one row.
    let placed = Layout { copies: 3, ..Layout::default() }.place(&pts).unwrap();
    assert_eq!(placed.paths.len(), 3);
    assert!(placed.paths.iter().all(|p| p[0].1.abs() < 1e-9), "{:?}", first_points(&placed.paths));
}

#[test]
fn past_the_work_limit_paths_keep_their_order_and_inner_paths_still_come_first() {
    // 400 small squares in a row, painted right to left, then a ring around the first of them.
    let mut paths: Vec<craft_plotter::Path> = (0..400)
        .rev()
        .map(|i| {
            let x = 20.0 + f64::from(i) * 10.0;
            vec![(x, 20.0), (x + 5.0, 20.0), (x + 5.0, 25.0), (x, 25.0), (x, 20.0)]
        })
        .collect();
    paths.push(vec![(10.0, 10.0), (35.0, 10.0), (35.0, 35.0), (10.0, 35.0), (10.0, 10.0)]);
    // A ring around the far square, painted before it: both still wait when the picks run out.
    paths.insert(0, vec![(4007.0, 10.0), (4030.0, 10.0), (4030.0, 35.0), (4007.0, 35.0), (4007.0, 10.0)]);
    let (ordered, warning) = order(paths.clone(), (0.0, 0.0));
    assert_eq!(warning, Some(order::UNSORTED));
    assert_eq!(ordered.len(), paths.len());
    let at = |start: (f64, f64)| ordered.iter().position(|p| p[0] == start).unwrap();
    assert!(at((20.0, 20.0)) < at((10.0, 10.0)), "the square inside the ring is cut before it");
    assert!(at((4010.0, 20.0)) < at((4007.0, 10.0)), "past the picks, the far square is cut before the ring painted first");
    // The nearest-first picks start at the near end of the row and run out before the far end;
    // from there the rest keep paint order, right to left.
    let far = at((20.0 + 399.0 * 10.0, 20.0));
    assert!(far > 0 && ordered[0][0] == (20.0, 20.0), "{:?}", &ordered[..3]);
    assert!(far < ordered.len() / 2, "the far end is cut at {far} of {}", ordered.len());
    // test-lint: allow all-unguarded the asserts above leave more than 200 paths from `far` on
    assert!(ordered[far..].windows(2).all(|w| w[1][0].0 < w[0][0].0), "the rest keep paint order");
}

#[test]
fn passes_are_traced_and_measured() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let options = Options { passes: 2, ..Options::default() };
    let plan = plan(&[&line], &options).unwrap();
    assert_eq!(plan.path_count, 1);
    assert_eq!(plan.toolpaths.len(), 2);
    assert!((plan.cut_length_mm - 50.8).abs() < 1e-9, "{}", plan.cut_length_mm);
    // The second pass travels back from the end to the start.
    assert!((plan.travel_length_mm - 25.4).abs() < 1e-9, "{}", plan.travel_length_mm);
    assert!((plan.estimated_seconds(10.0, Language::Hpgl) - 7.62).abs() < 1e-9);
}

#[test]
fn gpgl_travel_ends_with_the_move_the_program_parks_the_head_with() {
    // 25.4 mm right, then 25.4 mm down, placed 5 mm from the left edge and 8 mm from the top.
    let corner = poly(1, &[(0.0, 0.0), (72.0, 0.0), (72.0, 72.0)], false);
    let options = Options { layout: Layout { position_mm: (5.0, 8.0), ..Layout::default() }, ..Options::default() };
    let mut plan = plan(&[&corner], &options).unwrap();
    // Offsets and an end feed the program writes into the park, so the reading must take them off.
    (plan.job.origin_right_mm, plan.job.origin_down_mm, plan.job.end_feed_mm) = (2.0, 3.0, 4.0);
    let end = *plan.toolpaths.last().unwrap().last().unwrap();
    // HP-GL lifts the head where the cut ends.
    assert_eq!(plan.closing_move(Language::Hpgl), None);
    let hpgl = plan.travel_in(Language::Hpgl);
    assert_eq!(hpgl[1..], plan.travel[..]);
    // GP-GL's last command moves the head to `M<down>,<right>`, in 0.1 mm steps from the offsets.
    let program = encoded(&plan, Language::Gpgl).0;
    let last = program.split(|&b| b == 0x03).rfind(|c| !c.is_empty()).unwrap();
    let last = std::str::from_utf8(last).unwrap().strip_prefix('M').unwrap();
    let (down, right) = last.split_once(',').unwrap();
    let parked = (right.parse::<f64>().unwrap() / 10.0 - 2.0, down.parse::<f64>().unwrap() / 10.0 - 3.0);
    let [from, to] = plan.closing_move(Language::Gpgl).unwrap();
    assert!(near(from, end), "{from:?} {end:?}");
    assert!(near(to, parked), "{to:?} {parked:?}");
    let travel = plan.travel_in(Language::Gpgl);
    assert_eq!(travel[1..=plan.travel.len()], plan.travel[..]);
    assert_eq!(travel.len(), plan.travel.len() + 2);
    let closing = dist(from, to);
    assert!(closing > 0.0);
    let opening = |l: Language| plan.opening_move(l).map_or(0.0, |[a, b]| dist(a, b));
    assert!((plan.travel_length_in(Language::Gpgl) - opening(Language::Gpgl) - plan.travel_length_mm - closing).abs() < 1e-9);
    let more = opening(Language::Gpgl) + closing - opening(Language::Hpgl);
    assert!((plan.estimated_seconds(10.0, Language::Gpgl) - plan.estimated_seconds(10.0, Language::Hpgl) - more / 10.0).abs() < 1e-9);
    // The Silhouette dialect parks the head with its last move, in 0.05 mm steps from the offsets,
    // and adds the end feed as it is, a negative one included.
    let silhouette = Language::Silhouette(Generation::Cameo4);
    for end_feed in [4.0, -1.0] {
        plan.job.end_feed_mm = end_feed;
        let program = encoded(&plan, silhouette).0;
        let last = program.split(|&b| b == 0x03).rfind(|c| c.starts_with(b"M")).unwrap();
        let last = std::str::from_utf8(last).unwrap().strip_prefix('M').unwrap();
        let (down, right) = last.split_once(',').unwrap();
        let parked = (right.parse::<f64>().unwrap() / 20.0 - 2.0, down.parse::<f64>().unwrap() / 20.0 - 3.0);
        let [from, to] = plan.closing_move(silhouette).unwrap();
        assert!(near(from, end), "{from:?} {end:?}");
        assert!(near(to, parked), "{end_feed} {to:?} {parked:?}");
        let opening = plan.opening_move(silhouette).map_or(0.0, |[a, b]| dist(a, b));
        let length = plan.travel_length_in(silhouette) - opening - plan.travel_length_mm;
        assert!((length - dist(from, to)).abs() < 1e-9);
    }
}

#[test]
fn travel_starts_where_each_program_starts_the_head() {
    // A square at the media's top-left corner, on media 1,000 mm long: HP-GL's origin is 1,000 mm
    // below it.
    let square = square(1, 0.0, 0.0, 72.0);
    let options = Options { limits: Limits { media_length_mm: Some(1000.0), ..Limits::default() }, ..Options::default() };
    let mut plan = plan(&[&square], &options).unwrap();
    (plan.job.origin_right_mm, plan.job.origin_down_mm) = (2.0, 3.0);
    let first = plan.toolpaths[0][0];
    // The first command after the set-up moves the head up from the program's origin, in the
    // language's units, which the first travel move must match.
    let first_move = |plan: &Plan, language: Language, units_per_mm: f64| {
        let program = String::from_utf8(encoded(plan, language).0).unwrap();
        let coords = program.split(['\n', '\x03']).find_map(|c| c.strip_prefix("PU").or_else(|| c.strip_prefix('M'))).unwrap();
        let (a, b) = coords.trim_end_matches(';').split_once(',').unwrap();
        a.parse::<f64>().unwrap().hypot(b.parse::<f64>().unwrap()) / units_per_mm
    };
    let silhouette = Language::Silhouette(Generation::Cameo4);
    for (language, units_per_mm) in [(Language::Hpgl, 40.0), (Language::Gpgl, 10.0), (silhouette, 20.0)] {
        let [from, to] = plan.opening_move(language).unwrap();
        assert!(near(to, first), "{language:?} {to:?} {first:?}");
        assert_eq!(plan.travel_in(language)[0], [from, to]);
        let program = first_move(&plan, language, units_per_mm);
        assert!((dist(from, to) - program).abs() < 1e-9, "{language:?} {from:?} {program}");
    }
    assert!((dist(plan.opening_move(Language::Hpgl).unwrap()[0], first) - 1000.0).abs() < 1e-9);
    // A print-and-cut job starts the head at the first registration mark, which the Silhouette
    // program measures from once the machine has found the marks: the square is 40 mm right of it
    // and 50 mm down.
    let sq = self::square(1, pt(50.0), pt(60.0), pt(10.0));
    let marked = super::plan(&[&sq], &page_at(0.0, 0.0, MarkSystem::Silhouette)).unwrap();
    let [from, to] = marked.opening_move(silhouette).unwrap();
    assert!(near(to, (40.0, 50.0)), "{to:?}");
    let program = first_move(&marked, silhouette, 20.0);
    assert!((dist(from, to) - program).abs() < 1e-9, "{from:?} {program}");
}

#[test]
fn gpgl_and_silhouette_travel_ends_where_the_program_parks_the_head() {
    let corner = poly(1, &[(0.0, 0.0), (72.0, 0.0), (72.0, 72.0)], false);
    let options = Options { layout: Layout { position_mm: (5.0, 8.0), ..Layout::default() }, ..Options::default() };
    let mut plan = plan(&[&corner], &options).unwrap();
    // Offsets and an end feed the program writes into the park, so the reading must take them off.
    (plan.job.origin_right_mm, plan.job.origin_down_mm, plan.job.end_feed_mm) = (2.0, 3.0, 4.0);
    let end = *plan.toolpaths.last().unwrap().last().unwrap();
    for language in [Language::Gpgl, Language::Silhouette(Generation::Cameo4)] {
        let lines = program(&Plan { language, ..plan.clone() }).unwrap().0.transcript();
        // The last move, `M<down>,<right>` in the language's steps, parks the head.
        let park = lines.iter().rfind(|l| l.starts_with('M')).unwrap();
        let (down, right) = park[1..].split_once(',').unwrap();
        let step = language.step_mm();
        let parked = (right.parse::<f64>().unwrap() * step - 2.0, down.parse::<f64>().unwrap() * step - 3.0);
        let [from, to] = plan.closing_move(language).unwrap_or_else(|| panic!("{language:?} has no closing move"));
        assert!(near(from, end), "{language:?} {from:?} {end:?}");
        assert!(near(to, parked), "{language:?} {to:?} {parked:?}");
        let closing = dist(from, to);
        let opening = |l: Language| plan.opening_move(l).map_or(0.0, |[a, b]| dist(a, b));
        assert!((plan.travel_length_in(language) - opening(language) - plan.travel_length_mm - closing).abs() < 1e-9, "{language:?}");
        let more = opening(language) + closing - opening(Language::Hpgl);
        assert!((plan.estimated_seconds(10.0, language) - plan.estimated_seconds(10.0, Language::Hpgl) - more / 10.0).abs() < 1e-9);
    }
}

#[test]
fn export_writes_the_program_in_each_language() {
    // 25.4 mm right, then 25.4 mm down.
    let corner = poly(1, &[(0.0, 0.0), (72.0, 0.0), (72.0, 72.0)], false);
    let plan = plan(&[&corner], &Options::default()).unwrap();
    // HP-GL: 40 units to the millimeter, y up from the cut's bottom edge.
    assert_eq!(encoded(&plan, Language::Hpgl).0, b"IN;\nSP1;\nPU0,1016;\nPD1016,1016,1016,0;\nPU;\nSP0;\n".to_vec());
    // GP-GL: feed first, 0.1 mm steps, ETX after each command, parked below the cut.
    assert_eq!(encoded(&plan, Language::Gpgl).0, b"M0,0\x03D0,254\x03D254,254\x03M254,0\x03".to_vec());
    // With a media length, HP-GL starts from the nearer lower endpoint and measures y up from
    // the media's bottom edge, so the layout's distance from the top is kept.
    let placed = |y: f64| {
        let limits = Limits { media_length_mm: Some(100.0), ..Limits::default() };
        let options = Options { layout: Layout { position_mm: (0.0, y), ..Layout::default() }, limits, ..Options::default() };
        encode(&super::plan(&[&corner], &options).unwrap()).unwrap().0
    };
    assert_eq!(placed(10.0), b"IN;\nSP1;\nPU1016,2584;\nPD1016,3600,0,3600;\nPU;\nSP0;\n".to_vec());
    assert_eq!(placed(20.0), b"IN;\nSP1;\nPU1016,2184;\nPD1016,3200,0,3200;\nPU;\nSP0;\n".to_vec());
}

#[test]
fn dmpl_export_measures_y_up_from_the_bottom_edge_hpgl_uses() {
    // 25.4 mm right, then 25.4 mm down.
    let corner = poly(1, &[(0.0, 0.0), (72.0, 0.0), (72.0, 72.0)], false);
    let plan = plan(&[&corner], &Options::default()).unwrap();
    // Absolute coordinates in 0.001 in steps, y up from the cut's bottom edge.
    assert_eq!(encoded(&plan, Language::Dmpl).0, b";:\nEC1\nA\nU0,1000\nD1000,1000,1000,0\nU0,0\n@\n".to_vec());
    // With the media's length, the cut starts at the nearer lower endpoint. The y coordinates
    // measure up from the same bottom edge HP-GL uses, keeping the layout's distance from the top.
    let placed = |y: f64| {
        let limits = Limits { media_length_mm: Some(100.0), ..Limits::default() };
        let layout = Layout { position_mm: (0.0, y), ..Layout::default() };
        let options = Options { layout, limits, language: Language::Dmpl, ..Options::default() };
        String::from_utf8(encode(&super::plan(&[&corner], &options).unwrap()).unwrap().0).unwrap()
    };
    assert_eq!(placed(10.0), ";:\nEC1\nA\nU1000,2543\nD1000,3543,0,3543\nU0,0\n@\n");
    assert_eq!(placed(20.0), ";:\nEC1\nA\nU1000,2150\nD1000,3150,0,3150\nU0,0\n@\n");
}

#[test]
fn dmpl_travel_starts_and_ends_at_the_bottom_left_origin() {
    let corner = poly(1, &[(0.0, 0.0), (72.0, 0.0), (72.0, 72.0)], false);
    let layout = Layout { position_mm: (5.0, 8.0), ..Layout::default() };
    let options = Options { layout, limits: Limits { media_length_mm: Some(1000.0), ..Limits::default() }, ..Options::default() };
    let plan = plan(&[&corner], &options).unwrap();
    let (first, end) = (plan.toolpaths[0][0], *plan.toolpaths.last().unwrap().last().unwrap());
    // The program ends with `U0,0`, the media's left edge 1,000 mm down, where it also starts.
    let lines = program(&Plan { language: Language::Dmpl, ..plan.clone() }).unwrap().0.transcript();
    assert_eq!(lines[lines.len() - 2..], ["U0,0".to_string(), "@".to_string()]);
    assert_eq!(plan.opening_move(Language::Dmpl), Some([(0.0, 1000.0), first]));
    assert_eq!(plan.closing_move(Language::Dmpl), Some([end, (0.0, 1000.0)]));
    let travel = plan.travel_in(Language::Dmpl);
    assert_eq!(travel.len(), plan.travel.len() + 2);
    assert_eq!(travel[1..=plan.travel.len()], plan.travel[..]);
    // The return to the origin is what DMPL travels beyond HP-GL, which lifts the head where it ends.
    let closing = dist(end, (0.0, 1000.0));
    assert!(closing > 0.0);
    assert!((plan.travel_length_in(Language::Dmpl) - plan.travel_length_in(Language::Hpgl) - closing).abs() < 1e-9);
    assert!((plan.estimated_seconds(10.0, Language::Dmpl) - plan.estimated_seconds(10.0, Language::Hpgl) - closing / 10.0).abs() < 1e-9);
}

#[test]
fn dmpl_orders_paths_from_the_origin_shown_in_the_preview() {
    // Three one-millimeter cuts, with the upper two separated across the roll.
    let [upper, lower, far] = [(10.0, 10.0), (10.0, 90.0), (90.0, 30.0)].map(|(x, y)| {
        let (x, y) = (x - 10.0, y - 10.0);
        [(x / MM_PER_PT, y / MM_PER_PT), ((x + 1.0) / MM_PER_PT, y / MM_PER_PT)]
    });
    let paths = [poly(1, &upper, false), poly(2, &lower, false), poly(3, &far, false)];
    let nodes = paths.each_ref();
    let machine = machine("generic-dmpl").unwrap();
    let layout = Layout { position_mm: (10.0, 10.0), ..Layout::default() };
    for media_length_mm in [Some(100.0), None] {
        let limits = Limits { media_width_mm: Some(100.0), media_length_mm, ..Limits::default() };
        let options = Options { machine: Some(machine), language: Language::Dmpl, layout, limits, ..Options::default() };
        let plan = plan(&nodes, &options).unwrap();
        let [origin, first] = plan.opening_move(Language::Dmpl).unwrap();
        let upper_first = [(origin, (10.0, 10.0)), ((11.0, 10.0), (11.0, 90.0)), ((10.0, 90.0), (90.0, 30.0)), ((91.0, 30.0), origin)];
        let upper_first_travel = upper_first.iter().map(|&(a, b)| dist(a, b)).sum::<f64>();
        assert!(near(first, (10.0, 90.0)), "the opening move reaches the nearest cut: {origin:?} to {first:?}");
        assert!(plan.travel_length_in(Language::Dmpl) < upper_first_travel, "starting at the opening point shortens the full trip");
    }
}

#[test]
fn hpgl_warns_once_about_coordinates_past_the_classic_range() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let options = Options { layout: Layout { position_mm: (1000.0, 0.0), ..Layout::default() }, ..Options::default() };
    let far = plan(&[&line], &options).unwrap();
    let (bytes, warnings) = encoded(&far, Language::Hpgl);
    assert!(String::from_utf8(bytes).unwrap().contains("PU40000,0;"));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("older HP-GL devices may not read"), "{warnings:?}");
    assert!(encoded(&far, Language::Gpgl).1.is_empty());

    let near = plan(&[&line], &Options::default()).unwrap();
    assert!(encoded(&near, Language::Hpgl).1.is_empty());

    // A path that starts inside the range and is cut past it.
    let options = Options { layout: Layout { position_mm: (800.0, 0.0), ..Layout::default() }, ..Options::default() };
    let crossing = plan(&[&line], &options).unwrap();
    let (bytes, crossing_warnings) = encoded(&crossing, Language::Hpgl);
    assert!(String::from_utf8(bytes).unwrap().contains("PU32000,0;\nPD33016,0;"));
    assert_eq!(crossing_warnings, warnings);

    // The media's length can put the written y coordinates past the range even for a small cut.
    let options = Options { limits: Limits { media_length_mm: Some(1000.0), ..Limits::default() }, ..Options::default() };
    let long_media = plan(&[&line], &options).unwrap();
    assert_eq!(encoded(&long_media, Language::Hpgl).1, warnings);
}

#[test]
fn hpgl_leaves_out_the_job_origin_offsets() {
    // 25.4 mm right on 100 mm of media: y is measured up from the media's bottom edge whatever the
    // job's origin offsets, which HP-GL does not write.
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let options = Options { limits: Limits { media_length_mm: Some(100.0), ..Limits::default() }, ..Options::default() };
    let mut plan = plan(&[&line], &options).unwrap();
    let plain = encoded(&plan, Language::Hpgl).0;
    assert_eq!(plain, b"IN;\nSP1;\nPU0,4000;\nPD1016,4000;\nPU;\nSP0;\n".to_vec());
    (plan.job.origin_right_mm, plan.job.origin_down_mm) = (10.0, 3.0);
    assert_eq!(encoded(&plan, Language::Hpgl).0, plain);
}

#[test]
fn hpgl_writes_only_requested_tool_settings_before_cutting() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let transcript = |tooling| {
        let options = Options { tooling, ..Options::default() };
        program(&plan(&[&line], &options).unwrap()).unwrap().0.transcript()
    };
    let set = transcript(Tooling { speed: Some(20), force: Some(80), blade_offset_mm: Some(0.9), ..Tooling::default() });
    let select = set.iter().position(|line| line == "SP1;").unwrap();
    let first_move = set.iter().position(|line| line.starts_with("PU")).unwrap();
    assert_eq!(set.get(select + 1..first_move).unwrap(), ["VS20;", "FS80;", "FC36,0;"]);

    let plain = transcript(Tooling::default());
    assert!(plain.iter().any(|line| line.starts_with("PD")), "{plain:?}");
    assert!(!plain.iter().any(|line| ["VS", "FS", "FC"].into_iter().any(|prefix| line.starts_with(prefix))), "{plain:?}");
}

/// `plan` encoded in `language`.
fn encoded(plan: &Plan, language: Language) -> (Vec<u8>, Vec<String>) {
    encode(&Plan { language, ..plan.clone() }).unwrap()
}

#[test]
fn the_silhouette_region_without_a_media_size_covers_the_job_origin_offsets() {
    // 25.4 mm right with no media size, moved 10 mm right and 3 mm down by the job's origin.
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let options = Options { language: Language::Silhouette(Generation::Cameo4), ..Options::default() };
    let mut plan = plan(&[&line], &options).unwrap();
    (plan.job.origin_right_mm, plan.job.origin_down_mm) = (10.0, 3.0);
    let lines = program(&plan).unwrap().0.transcript();
    let region = lines.iter().find_map(|l| l.strip_prefix('Z')).unwrap_or_else(|| panic!("{lines:?}"));
    let (down, right) = region.split_once(',').unwrap();
    let step = plan.language.step_mm();
    let (down, right) = (down.parse::<f64>().unwrap() * step, right.parse::<f64>().unwrap() * step);
    assert!(down >= 3.0 - 1e-9 && right >= 35.4 - 1e-9, "{lines:?}");
}

#[test]
fn the_silhouette_dialect_sets_the_tool_and_announces_the_media() {
    // 25.4 mm right, for a CAMEO 4 with a speed, a force and a blade offset.
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let cameo = machine("silhouette-cameo-4").unwrap();
    let tooling = Tooling { tool: Tool::AutoBlade, speed: Some(5), force: Some(12), blade_offset_mm: Some(0.5), ..Tooling::default() };
    let options = Options { language: cameo.default_language(), tooling, machine: Some(cameo), ..Options::default() };
    let plan = plan(&[&line], &options).unwrap();
    // The machine's media size stands in for the limits left out.
    assert_eq!((plan.media_width_mm, plan.media_length_mm), (cameo.media_width_mm, cameo.media_length_mm));
    let lines = program(&plan).unwrap().0.transcript();
    // The force, speed and offset go out in the machine's units (offset 0.5 mm is 10 steps of 0.05 mm),
    // and the cutting region is the machine's media, not the cut's reach.
    let has = |s: &str| lines.iter().any(|l| l == s);
    assert!(has("J1"), "{lines:?}");
    assert!(has("FX12,1"), "{lines:?}");
    assert!(has("!5,1"), "{lines:?}");
    assert!(has("FC10,1,1"), "{lines:?}");
    assert!(has("Z60000,6096"), "{lines:?}");
    // A pen has no blade offset: the dialect gets none of the default 0.9 mm (18 steps).
    let pen = Options { tooling: Tooling { tool: Tool::Pen, ..Tooling::default() }, ..options.clone() };
    let lines = program(&super::plan(&[&line], &pen).unwrap()).unwrap().0.transcript();
    assert!(lines.iter().any(|l| l.starts_with("FC")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.starts_with("FC18")), "{lines:?}");
    let blade = Options { tooling: Tooling { tool: Tool::AutoBlade, ..Tooling::default() }, ..options.clone() };
    let lines = program(&super::plan(&[&line], &blade).unwrap()).unwrap().0.transcript();
    assert!(lines.iter().any(|l| l == "FC18,1,1"), "{lines:?}");
    let portrait = machine("silhouette-portrait-4").unwrap();
    let options = Options {
        language: portrait.default_language(),
        tooling: Tooling { tool: portrait.default_tool(), ..Tooling::default() },
        machine: Some(portrait),
        ..Options::default()
    };
    let lines = program(&super::plan(&[&line], &options).unwrap()).unwrap().0.transcript();
    assert!(!lines.iter().any(|l| l == "J1"), "{lines:?}");
}

#[test]
fn without_a_media_size_the_silhouette_region_reaches_the_offset_cut() {
    // A 25.4 mm square with no media size, moved 2 mm right and 3 mm down by the job's origin: the
    // region the program announces reaches the square's far corner, 28.4 mm down and 27.4 mm right.
    let square = square(1, 0.0, 0.0, 72.0);
    let options = Options { language: Language::Silhouette(Generation::Cameo4), ..Options::default() };
    let mut plan = plan(&[&square], &options).unwrap();
    assert_eq!((plan.media_width_mm, plan.media_length_mm), (None, None));
    assert!(near((plan.bounds_mm[2], plan.bounds_mm[3]), (25.4, 25.4)), "{:?}", plan.bounds_mm);
    (plan.job.origin_right_mm, plan.job.origin_down_mm) = (2.0, 3.0);
    let lines = program(&plan).unwrap().0.transcript();
    assert!(lines.iter().any(|l| l == "Z568,548"), "{lines:?}");
}

#[test]
fn a_machine_refuses_what_its_language_tools_and_panel_do_not_take() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let with = |machine: &str, language: Language, tooling: Tooling| {
        plan(&[&sq], &Options { language, tooling, machine: Some(super::machine(machine).unwrap()), ..Options::default() })
    };
    let cameo = Language::Silhouette(craft_plotter::gpgl::silhouette::Generation::Cameo4);
    let blade = Tooling::default();
    let refused = |r: Result<Plan, Error>| matches!(r, Err(Error::Invalid(_)));
    // A language the machine does not read, and a tool it does not hold.
    assert!(refused(with("silhouette-cameo-4", Language::Hpgl, Tooling { tool: Tool::AutoBlade, ..blade })));
    assert!(refused(with("graphtec-ce6000-40", Language::Hpgl, Tooling { tool: Tool::AutoBlade, ..blade })));
    // Punch needs the second carriage; a job uses tool holder 1.
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { tool: Tool::Punch, ..blade })));
    // The generic HP-GL profile leaves speed on the panel. A machine with a speed range
    // accepts values in that range. DMPL jobs cannot set speed.
    assert!(refused(with("generic-hpgl", Language::Hpgl, Tooling { speed: Some(5), ..blade })));
    assert!(with("graphtec-ce6000-40", Language::Hpgl, Tooling { speed: Some(5), ..blade }).is_ok());
    assert!(refused(with("graphtec-ce6000-40", Language::Hpgl, Tooling { speed: Some(256), ..blade })));
    assert!(with("generic-dmpl", Language::Dmpl, blade).is_ok());
    assert!(refused(with("generic-dmpl", Language::Dmpl, Tooling { speed: Some(5), ..blade })));
    assert!(refused(plan(&[&sq], &Options { language: Language::Dmpl, tooling: Tooling { speed: Some(5), ..blade }, ..Options::default() })));
    assert!(with("generic-gpgl", Language::Gpgl, Tooling { speed: Some(10), ..blade }).is_ok());
    assert!(refused(with("generic-gpgl", Language::Gpgl, Tooling { speed: Some(11), ..blade })));
    // The generic GP-GL machine takes its force from its panel; plain GP-GL sets no blade offset.
    // The dialect takes both within the machine's ranges.
    assert!(refused(with("generic-gpgl", Language::Gpgl, Tooling { force: Some(5), acceleration: Some(1), ..blade })));
    assert!(refused(with("generic-gpgl", Language::Gpgl, Tooling { blade_offset_mm: Some(0.5), ..blade })));
    let auto = Tooling { tool: Tool::AutoBlade, ..blade };
    assert!(with("silhouette-cameo-4", cameo, Tooling { force: Some(33), speed: Some(30), blade_offset_mm: Some(2.0), ..auto }).is_ok());
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { force: Some(34), ..auto })));
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { speed: Some(0), ..auto })));
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { blade_offset_mm: Some(2.5), ..auto })));
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { tool: Tool::Pen, blade_offset_mm: Some(0.5), ..blade })));
    // Media wider than the machine takes is past its limits; a narrower one is used instead of its own.
    let wide = Options {
        language: cameo,
        tooling: auto,
        machine: machine("silhouette-cameo-4"),
        limits: Limits { media_width_mm: Some(400.0), ..Limits::default() },
        ..Options::default()
    };
    assert!(matches!(plan(&[&sq], &wide), Err(Error::PastLimits(_))));
    let narrow = Options { limits: Limits { media_width_mm: Some(200.0), ..Limits::default() }, ..wide };
    assert_eq!(plan(&[&sq], &narrow).unwrap().media_width_mm, Some(200.0));
}

#[test]
fn summa_s2_cut_files_distinguish_loaded_media_and_cutting_widths() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    for (id, cut_width, load_width) in
        [("summa-s2-75", 742.0, 840.0), ("summa-s2-120", 1200.0, 1300.0), ("summa-s2-140", 1350.0, 1450.0), ("summa-s2-160", 1580.0, 1680.0)]
    {
        let profile = machine(id).expect("the Summa model is available for DMPL file export");
        assert_eq!(profile.default_language(), Language::Dmpl);
        assert_eq!(profile.file_extension, Some("dmp"));
        assert_eq!((profile.usb, profile.verified), (None, false));
        let options = Options {
            language: profile.default_language(),
            machine: Some(profile),
            limits: Limits { media_width_mm: Some(load_width), ..Limits::default() },
            ..Options::default()
        };
        let laid = plan(&[&line], &options).unwrap();
        assert_eq!((laid.media_width_mm, laid.cut_width_mm, laid.media_length_mm), (Some(load_width), Some(cut_width), None));
        assert_eq!(encoded(&laid, Language::Dmpl).0, b";:\nEC1\nA\nU0,0\nD1000,0\nU0,0\n@\n".to_vec());

        let too_wide = poly(2, &[(0.0, 0.0), ((cut_width + 1.0) / MM_PER_PT, 0.0)], false);
        assert!(matches!(plan(&[&too_wide], &options), Err(Error::PastLimits(message)) if message.contains("the machine cuts across")));
        let oversized_roll = Options { limits: Limits { media_width_mm: Some(load_width + 1.0), ..Limits::default() }, ..options };
        assert!(matches!(plan(&[&line], &oversized_roll), Err(Error::PastLimits(message)) if message.contains("takes")));
    }
}

#[test]
fn the_cameo_5_line_takes_its_own_force_and_speed_ranges() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let lines = |id: &str, tooling: Tooling| -> Result<Vec<String>, Error> {
        let m = machine(id).unwrap();
        let p = plan(&[&sq], &Options { language: m.default_language(), tooling, machine: Some(m), ..Options::default() })?;
        Ok(program(&p)?.0.transcript())
    };
    let auto = Tooling { tool: Tool::AutoBlade, ..Tooling::default() };
    // A CAMEO 5 takes force 40, which a CAMEO 4 refuses, and the program sends it.
    let cameo5 = lines("silhouette-cameo-5", Tooling { force: Some(40), speed: Some(30), ..auto }).unwrap();
    assert!(cameo5.iter().any(|l| l == "FX40,1") && cameo5.iter().any(|l| l == "!30,1"), "{cameo5:?}");
    assert!(matches!(lines("silhouette-cameo-5", Tooling { force: Some(41), ..auto }), Err(Error::Invalid(_))));
    assert!(matches!(lines("silhouette-cameo-4", Tooling { force: Some(40), ..auto }), Err(Error::Invalid(_))));
    // The Alpha machines read the same dialect and take the same ranges.
    let alpha = lines("silhouette-cameo-5-alpha-plus", Tooling { force: Some(40), speed: Some(30), ..auto }).unwrap();
    assert!(alpha.iter().any(|l| l == "FX40,1"), "{alpha:?}");
    // A Portrait 4 is slower: speed 10 is its fastest.
    assert!(lines("silhouette-portrait-4", Tooling { speed: Some(10), ..auto }).is_ok());
    assert!(matches!(lines("silhouette-portrait-4", Tooling { speed: Some(11), ..auto }), Err(Error::Invalid(_))));
}

#[test]
fn a_machine_with_no_language_is_refused_by_name() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let curio = machine("silhouette-curio-2").unwrap();
    assert!(curio.languages.is_empty());
    for language in Language::ALL {
        let options =
            Options { language, tooling: Tooling { tool: curio.default_tool(), ..Tooling::default() }, machine: Some(curio), ..Options::default() };
        match plan(&[&sq], &options) {
            Err(Error::Invalid(m)) => assert!(m.starts_with("no program is written for the Silhouette Curio 2 yet"), "{m}"),
            other => panic!("{language:?}: {other:?}"),
        }
    }
}

#[test]
fn the_blade_depth_goes_out_for_a_blade_the_machine_adjusts() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let cameo = machine("silhouette-cameo-4").unwrap();
    let with = |language: Language, tool: Tool, depth: Option<u8>| {
        let tooling = Tooling { tool, depth, ..Tooling::default() };
        plan(&[&sq], &Options { language, tooling, machine: Some(cameo), ..Options::default() })
    };
    let language = cameo.default_language();
    let lines = program(&with(language, Tool::AutoBlade, Some(7)).unwrap()).unwrap().0.transcript();
    assert!(lines.iter().any(|l| l == "TF7,1"), "{lines:?}");
    // Left out, the machine keeps its own depth.
    let lines = program(&with(language, Tool::AutoBlade, None).unwrap()).unwrap().0.transcript();
    assert!(!lines.iter().any(|l| l.starts_with("TF")), "{lines:?}");
    let refused = |r: Result<Plan, Error>| match r {
        Err(Error::Invalid(m)) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(with(language, Tool::AutoBlade, Some(11))), "the depth of the autoblade must be from 1 to 10");
    assert_eq!(refused(with(language, Tool::AutoBlade, Some(0))), "the depth of the autoblade must be from 1 to 10");
    // A blade set by hand, or a pen, has no depth the machine sets: only the AutoBlade has one.
    assert!(refused(with(language, Tool::Ratchet, Some(5))).contains("does not set the depth"));
    assert!(refused(with(language, Tool::DeepCut, Some(5))).contains("does not set the depth"));
    assert_eq!(Tool::ALL.into_iter().filter(|t| t.depth().is_some()).collect::<Vec<_>>(), [Tool::AutoBlade]);
    assert!(refused(with(language, Tool::Pen, Some(5))).contains("does not set the depth"));
    // Older Silhouette machines and other languages send no depth.
    let legacy = Options {
        language: Language::Silhouette(Generation::Legacy),
        tooling: Tooling { tool: Tool::AutoBlade, depth: Some(5), ..Tooling::default() },
        ..Options::default()
    };
    assert!(refused(plan(&[&sq], &legacy)).contains("sets no blade depth"));
}

#[test]
fn settings_outside_their_ranges_are_refused() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let refused = |o: Options| matches!(plan(&[&sq], &o), Err(Error::Invalid(_)));
    let layout = |l: Layout| Options { layout: l, ..Options::default() };
    assert!(refused(Options { tolerance_mm: 0.0, ..Options::default() }));
    assert!(refused(Options { tolerance_mm: f64::NAN, ..Options::default() }));
    assert!(refused(Options { passes: 0, ..Options::default() }));
    assert!(refused(Options { passes: 11, ..Options::default() }));
    assert!(refused(Options { overcut_mm: 2.5, ..Options::default() }));
    assert!(refused(layout(Layout { scale: 0.0, ..Layout::default() })));
    assert!(refused(layout(Layout { rotation_deg: f64::INFINITY, ..Layout::default() })));
    assert!(refused(layout(Layout { position_mm: (f64::NAN, 0.0), ..Layout::default() })));
    assert!(refused(layout(Layout { copies: 0, ..Layout::default() })));
    assert!(refused(layout(Layout { columns: 1001, copies: 2, ..Layout::default() })));
    assert!(refused(layout(Layout { spacing_mm: -1.0, ..Layout::default() })));
    assert!(refused(Options { limits: Limits { media_width_mm: Some(0.0), ..Limits::default() }, ..Options::default() }));
    assert!(refused(Options { limits: Limits { max_passes: Some(0), ..Limits::default() }, ..Options::default() }));
    // The edges of each range are taken (away from the media's edge, which the overcut would cross).
    let away = Layout { position_mm: (5.0, 5.0), ..Layout::default() };
    assert!(plan(&[&sq], &Options { passes: 10, overcut_mm: 2.0, tolerance_mm: 0.005, layout: away, ..Options::default() }).is_ok());
}

#[test]
fn a_layout_past_the_machine_limits_is_refused() {
    // 25.4 mm square.
    let sq = square(1, 0.0, 0.0, 72.0);
    let with = |limits: Limits, layout: Layout| plan(&[&sq], &Options { limits, layout, ..Options::default() });
    let width = |w: f64| Limits { media_width_mm: Some(w), ..Limits::default() };
    assert!(with(width(25.4), Layout::default()).is_ok());
    assert!(matches!(with(width(25.0), Layout::default()), Err(Error::PastLimits(_))));
    assert!(matches!(with(width(30.0), Layout { position_mm: (5.0, 0.0), ..Layout::default() }), Err(Error::PastLimits(_))));
    let length = Limits { media_length_mm: Some(40.0), ..Limits::default() };
    assert!(matches!(with(length, Layout { copies: 2, columns: 1, ..Layout::default() }), Err(Error::PastLimits(_))));
    assert!(matches!(with(Limits::default(), Layout { position_mm: (-1.0, 0.0), ..Layout::default() }), Err(Error::PastLimits(_))));
    // The overcut counts: it reaches 1 mm past the square's corners.
    let overcut = Options { overcut_mm: 1.0, limits: width(25.4), ..Options::default() };
    assert!(matches!(plan(&[&sq], &overcut), Err(Error::PastLimits(_))));
    let passes = Options { passes: 3, limits: Limits { max_passes: Some(2), ..Limits::default() }, ..Options::default() };
    assert!(matches!(plan(&[&sq], &passes), Err(Error::PastLimits(_))));
}

/// A4 portrait, mm.
const A4: (f64, f64) = (210.0, 297.0);

/// `mm` in points.
fn pt(mm: f64) -> f64 {
    mm / MM_PER_PT
}

#[test]
fn registration_marks_lie_the_margin_in_from_the_page_edges() {
    use marks::Mark;
    let three = Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, 10.0).unwrap();
    assert_eq!((three.origin_mm(), three.width_mm(), three.length_mm()), ((10.0, 10.0), 190.0, 277.0));
    // A filled square at the top-left corner, corner marks top-right and bottom-left, arms inward.
    assert_eq!(
        three.marks(),
        vec![
            Mark::Square([10.0, 10.0, 15.0, 15.0]),
            Mark::Corner([(180.0, 10.0), (200.0, 10.0), (200.0, 30.0)]),
            Mark::Corner([(30.0, 287.0), (10.0, 287.0), (10.0, 267.0)]),
        ]
    );
    let four = Marks::on_page(MarkSystem::SilhouetteFour, A4.0, A4.1, 10.0).unwrap();
    let marks = four.marks();
    assert_eq!(marks.len(), 4);
    assert_eq!(marks[0], Mark::Corner([(30.0, 10.0), (10.0, 10.0), (10.0, 30.0)]));
    assert_eq!(marks[3], Mark::Corner([(180.0, 287.0), (200.0, 287.0), (200.0, 267.0)]));
    // Bad margins and pages too small for the marks are refused.
    assert!(matches!(Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, -1.0), Err(Error::Invalid(_))));
    assert!(matches!(Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, 0.1), Err(Error::Invalid(_))));
    assert!(Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, 0.25).is_ok());
    assert!(matches!(Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, f64::NAN), Err(Error::Invalid(_))));
    assert!(matches!(Marks::on_page(MarkSystem::Silhouette, 60.0, A4.1, 10.0), Err(Error::Invalid(_))));
}

#[test]
fn marks_read_back_from_where_they_lie_follow_a_moved_mark() {
    use marks::Mark;

    for system in MarkSystem::ALL {
        let placed = Marks::on_page(system, A4.0, A4.1, 12.0).unwrap();
        let mut shapes = placed.marks();
        shapes.reverse();
        assert_eq!(Marks::from_marks(&shapes).unwrap(), placed, "{system:?}");
    }
    // The top-right mark moved 5 mm right: the marks span 5 mm more across.
    let placed = Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, 10.0).unwrap();
    let mut shapes = placed.marks();
    if let Mark::Corner(pts) = &mut shapes[1] {
        for p in pts {
            p.0 += 5.0;
        }
    }
    let moved = Marks::from_marks(&shapes).unwrap();
    assert_eq!((moved.origin_mm(), moved.width_mm(), moved.length_mm()), ((10.0, 10.0), 195.0, 277.0));
    // Two marks, or marks dragged on top of each other, are not registration marks.
    assert!(matches!(Marks::from_marks(&shapes[..2]), Err(Error::Invalid(_))));
    let piled = [shapes[0].clone(), shapes[0].clone(), shapes[0].clone()];
    assert!(matches!(Marks::from_marks(&piled), Err(Error::Invalid(_))));
    // Three of the four corners, without the square, match no mark system; nor does a square
    // anywhere but the top-left, or a square among four marks.
    let four = Marks::on_page(MarkSystem::SilhouetteFour, A4.0, A4.1, 10.0).unwrap().marks();
    assert!(matches!(Marks::from_marks(&four[..3]), Err(Error::Invalid(_))));
    let mut square_elsewhere = placed.marks();
    square_elsewhere[0] = four[0].clone();
    square_elsewhere[2] = Mark::Square([10.0, 282.0, 15.0, 287.0]);
    assert!(matches!(Marks::from_marks(&square_elsewhere), Err(Error::Invalid(_))));
    let mut four_with_square = four.clone();
    four_with_square[0] = placed.marks()[0].clone();
    assert!(matches!(Marks::from_marks(&four_with_square), Err(Error::Invalid(_))));
    // Resizing or reversing a mark's arms no longer matches the printed mark system.
    for (index, mark) in [
        (0, Mark::Square([10.0, 10.0, 16.0, 15.0])),
        (1, Mark::Corner([(185.0, 10.0), (200.0, 10.0), (200.0, 30.0)])),
        (1, Mark::Corner([(220.0, 10.0), (200.0, 10.0), (200.0, -10.0)])),
    ] {
        let mut shapes = placed.marks();
        shapes[index] = mark;
        assert!(matches!(Marks::from_marks(&shapes), Err(Error::Invalid(_))));
    }
    // A mark moved out of line with the first is not where the machine searches for it: the
    // top-right mark 5 mm down, the bottom-left 5 mm right, or a fourth mark 5 mm up.
    for (index, mark) in
        [(1, Mark::Corner([(180.0, 15.0), (200.0, 15.0), (200.0, 35.0)])), (2, Mark::Corner([(35.0, 287.0), (15.0, 287.0), (15.0, 267.0)]))]
    {
        let mut shapes = placed.marks();
        shapes[index] = mark;
        let refused = Marks::from_marks(&shapes);
        assert!(matches!(&refused, Err(Error::Invalid(m)) if m.contains("out of line")), "{refused:?}");
    }
    let mut lifted = four.clone();
    lifted[3] = Mark::Corner([(180.0, 282.0), (200.0, 282.0), (200.0, 262.0)]);
    let refused = Marks::from_marks(&lifted);
    assert!(matches!(&refused, Err(Error::Invalid(m)) if m.contains("out of line")), "{refused:?}");
}

/// Print-and-cut options for an A4 page at (`x`, `y`) points with 10 mm marks of `system`.
fn page_at(x: f64, y: f64, system: MarkSystem) -> Options {
    let marks = Marks::on_page(system, A4.0, A4.1, 10.0).unwrap();
    Options { print_and_cut: Some(PrintAndCut { page_origin_pt: (x, y), marks }), ..Options::default() }
}

#[test]
fn a_print_and_cut_job_cuts_the_art_where_it_lies_measured_from_the_first_mark() {
    // A 10 mm square 50 mm right and 60 mm down the page, on a page that starts at (100, 200) pt.
    let sq = square(1, 100.0 + pt(50.0), 200.0 + pt(60.0), pt(10.0));
    let plan = plan(&[&sq], &page_at(100.0, 200.0, MarkSystem::Silhouette)).unwrap();
    let reg = plan.job.registration.unwrap();
    assert_eq!((reg.origin_right_mm, reg.origin_down_mm, reg.width_mm, reg.length_mm), (10.0, 10.0, 190.0, 277.0));
    assert!(reg.search && !reg.quad);
    // The machine measures from the first mark, 10 mm in from the page's corner.
    let start = plan.toolpaths[0][0];
    assert!(near(start, (40.0, 50.0)), "{start:?}");
    assert!(near((plan.bounds_mm[0], plan.bounds_mm[1]), (40.0, 50.0)), "{:?}", plan.bounds_mm);
    // The preview draws the toolpath over the art.
    let back = plan.to_document * Point::new(start.0, start.1);
    assert!((back - Point::new(100.0 + pt(50.0), 200.0 + pt(60.0))).hypot() < 1e-9, "{back:?}");
    let four = super::plan(&[&sq], &page_at(100.0, 200.0, MarkSystem::SilhouetteFour)).unwrap();
    assert!(four.job.registration.is_some_and(|r| r.quad));
}

#[test]
fn a_print_and_cut_job_refuses_art_outside_the_marks_and_a_layout() {
    // 5 mm in from the page's left edge: left of the marks.
    let outside = square(1, pt(5.0), pt(50.0), pt(10.0));
    assert!(matches!(plan(&[&outside], &page_at(0.0, 0.0, MarkSystem::Silhouette)), Err(Error::PastLimits(_))));
    let inside = square(1, pt(50.0), pt(50.0), pt(10.0));
    let scaled = Options { layout: Layout { scale: 2.0, ..Layout::default() }, ..page_at(0.0, 0.0, MarkSystem::Silhouette) };
    assert!(matches!(plan(&[&inside], &scaled), Err(Error::Invalid(_))));
    assert!(plan(&[&inside], &page_at(0.0, 0.0, MarkSystem::Silhouette)).is_ok());
    // The art fits 100 mm media, but the marks' strokes reach 200.25 mm across and 287.25 mm down.
    let media = |w: f64, l: f64| Options {
        limits: Limits { media_width_mm: Some(w), media_length_mm: Some(l), ..Limits::default() },
        ..page_at(0.0, 0.0, MarkSystem::Silhouette)
    };
    assert!(matches!(plan(&[&inside], &media(100.0, 300.0)), Err(Error::PastLimits(_))));
    assert!(matches!(plan(&[&inside], &media(210.0, 100.0)), Err(Error::PastLimits(_))));
    assert!(matches!(plan(&[&inside], &media(200.0, 297.0)), Err(Error::PastLimits(_))));
    assert!(matches!(plan(&[&inside], &media(210.0, 287.0)), Err(Error::PastLimits(_))));
    assert!(plan(&[&inside], &media(200.25, 287.25)).is_ok());
    assert!(plan(&[&inside], &media(210.0, 297.0)).is_ok());
}

#[test]
fn a_marked_silhouette_plan_refuses_media_whose_cutting_region_ends_short_of_the_marks() {
    // The right mark's stroke reaches 190.26 mm across a page 200.01 mm wide.
    let marks = Marks::on_page(MarkSystem::Silhouette, 200.01, A4.1, 10.0).unwrap();
    let inside = square(1, pt(50.0), pt(50.0), pt(10.0));
    let options = |width: f64| Options {
        language: Language::Silhouette(Generation::Cameo4),
        limits: Limits { media_width_mm: Some(width), ..Limits::default() },
        print_and_cut: Some(PrintAndCut { page_origin_pt: (0.0, 0.0), marks }),
        ..Options::default()
    };
    // 190.27 mm of media rounds to a 190.25 mm region: the plan, and so the preview, refuses it.
    let short = plan(&[&inside], &options(190.27));
    assert!(matches!(&short, Err(Error::PastLimits(m)) if m.contains("cutting region")), "{short:?}");
    let fits = plan(&[&inside], &options(190.30)).unwrap();
    assert!(encode(&fits).is_ok());
}

#[test]
fn the_silhouette_program_searches_for_the_marks_and_waits_before_the_cut() {
    let sq = square(1, pt(50.0), pt(60.0), pt(10.0));
    let silhouette = Language::Silhouette(Generation::Cameo4);
    let plan = plan(&[&sq], &page_at(0.0, 0.0, MarkSystem::Silhouette)).unwrap();
    let marked = program(&Plan { language: silhouette, ..plan.clone() }).unwrap().0;
    let at = wait_at_byte(&marked).unwrap();
    let bytes = marked.to_stream();
    let (before, after) = bytes.split_at(at);
    let before = String::from_utf8_lossy(before);
    // The announced region reaches the marks on the page, not just the cut from the first mark.
    let area = before.split('\x03').find_map(|c| c.strip_prefix('Z')).unwrap();
    let (down, right) = area.split_once(',').unwrap();
    let down = down.parse::<f64>().unwrap() * 0.05;
    let right = right.parse::<f64>().unwrap() * 0.05;
    let marks = plan.marks.unwrap();
    assert!(right >= marks.extent()[2], "{area}");
    assert!(down >= marks.extent()[3], "{area}");
    // An automatic three-mark search of the marks' span, 0.05 mm steps, ending the first part.
    assert!(before.ends_with("TB123,5540,3800,0,0\x03"), "{before:?}");
    // The cut comes after the search: the square's first corner, 40 mm right and 50 mm down the marks.
    let after = String::from_utf8_lossy(after);
    assert!(!after.contains("TB12"), "{after:?}");
    assert!(after.contains("M1000,800\x03"), "{after:?}");
    // No cutting command goes to the machine before the search, and the cut follows it.
    let cuts = |s: &str| s.split('\x03').filter(|c| c.starts_with('D') || c.starts_with("BZ")).count();
    assert_eq!(cuts(&before), 0, "{before:?}");
    assert!(cuts(&after) > 0, "{after:?}");
    // Four marks search with the four-mark command.
    let four = super::plan(&[&sq], &page_at(0.0, 0.0, MarkSystem::SilhouetteFour)).unwrap();
    assert!(String::from_utf8_lossy(&encoded(&four, silhouette).0).contains("TB124,"));
    // Without marks the program has no search and no wait.
    let plain = super::plan(&[&sq], &Options::default()).unwrap();
    let unmarked = program(&Plan { language: silhouette, ..plain }).unwrap().0;
    assert_eq!(wait_at_byte(&unmarked), None);
    assert!(!String::from_utf8_lossy(&unmarked.to_stream()).contains("TB12"));
    // HP-GL, DMPL and plain GP-GL have no search command: a job with marks is refused in them.
    for language in [Language::Hpgl, Language::Dmpl, Language::Gpgl] {
        assert!(matches!(encode(&Plan { language, ..plan.clone() }), Err(Error::Invalid(_))), "{language:?}");
    }
}

#[test]
fn a_graphtec_job_is_limited_to_its_cutting_width_not_its_media_width() {
    // The CE7000-40 loads media up to 484 mm wide and cuts at most 375 mm across.
    let ce = machine("graphtec-ce7000-40").unwrap();
    let options = Options { language: ce.default_language(), machine: Some(ce), ..Options::default() };
    let across = |mm: f64| poly(1, &[(0.0, 0.0), (mm / MM_PER_PT, 0.0)], false);
    assert!(plan(&[&across(370.0)], &options).is_ok());
    assert!(matches!(plan(&[&across(400.0)], &options), Err(Error::PastLimits(_))));
    // 484 mm media is taken, and the cut on it is still held to 375 mm.
    let loaded = Options { limits: Limits { media_width_mm: Some(484.0), ..Limits::default() }, ..options.clone() };
    let fits = plan(&[&across(100.0)], &loaded).unwrap();
    assert_eq!(fits.media_width_mm, Some(484.0));
    assert!(encode(&fits).is_ok());
    assert!(matches!(plan(&[&across(400.0)], &loaded), Err(Error::PastLimits(m)) if m.contains("375 mm the machine cuts across")));
    let wider = Options { limits: Limits { media_width_mm: Some(500.0), ..Limits::default() }, ..options };
    assert!(matches!(plan(&[&across(100.0)], &wider), Err(Error::PastLimits(m)) if m.contains("(484 mm)")));
}

#[test]
fn ce_lite_50_keeps_cutting_limits_separate_from_media_width_and_uses_graphtec_gpgl_conditions() {
    let ce = machine("graphtec-ce-lite-50").unwrap();
    assert_eq!(ce.languages, [Language::Hpgl, Language::Gpgl]);
    assert_eq!(ce.media_length_mm, None);
    assert_eq!(ce.usb, None);
    assert!(!ce.verified);

    let tooling = Tooling { speed: Some(50), force: Some(26), acceleration: Some(2), condition: Some(8), ..Tooling::default() };
    let limits = Limits { media_width_mm: Some(508.0), ..Limits::default() };
    let options = Options { language: Language::Gpgl, tooling, limits, machine: Some(ce), ..Options::default() };
    let across = |mm: f64| poly(1, &[(0.0, 0.0), (mm / MM_PER_PT, 0.0)], false);
    let fits = plan(&[&across(490.0)], &options).unwrap();
    assert_eq!(fits.media_width_mm, Some(508.0));
    assert_eq!(program(&fits).unwrap().0.transcript()[..4], ["J8", "!150,8", "*2,26,8", "M0,0"]);
    assert!(matches!(plan(&[&across(499.0)], &options), Err(Error::PastLimits(m)) if m.contains("498 mm")));
    let wider = Options { limits: Limits { media_width_mm: Some(509.0), ..Limits::default() }, ..options.clone() };
    assert!(matches!(plan(&[&across(100.0)], &wider), Err(Error::PastLimits(m)) if m.contains("508 mm")));

    for tooling in [
        Tooling { speed: Some(12), ..tooling },
        Tooling { speed: Some(55), ..tooling },
        Tooling { force: Some(27), ..tooling },
        Tooling { acceleration: Some(3), ..tooling },
        Tooling { condition: Some(9), ..tooling },
    ] {
        assert!(matches!(plan(&[&across(100.0)], &Options { tooling, ..options.clone() }), Err(Error::Invalid(_))));
    }
    let hpgl = Options { language: Language::Hpgl, tooling: Tooling::default(), ..options };
    assert!(encode(&plan(&[&across(100.0)], &hpgl).unwrap()).is_ok());
}

#[test]
fn a_graphtec_gpgl_job_selects_its_tool_condition_and_sets_its_speed_force_and_acceleration() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let fc = machine("graphtec-fc9000-100").unwrap();
    let tooling = Tooling { speed: Some(30), force: Some(20), acceleration: Some(4), condition: Some(3), ..Tooling::default() };
    let options = Options { language: Language::Gpgl, tooling, machine: Some(fc), ..Options::default() };
    let lines = |options: &Options| program(&plan(&[&line], options).unwrap()).unwrap().0.transcript();
    // Condition 3 is selected and given 30 cm/s, written as 130, then acceleration 4 and force 20,
    // before the first move.
    assert_eq!(lines(&options)[..4], ["J3", "!130,3", "*4,20,3", "M0,0"]);
    // Without a condition they are set on the one selected on the machine.
    let selected = Options { tooling: Tooling { condition: None, ..tooling }, ..options.clone() };
    assert_eq!(lines(&selected)[..3], ["!130", "*4,20", "M0,0"]);
    // The speed of the generic machine is its own share of the top speed, written as given.
    let generic = Options { tooling: Tooling { speed: Some(5), ..Tooling::default() }, machine: machine("generic-gpgl"), ..options.clone() };
    assert_eq!(lines(&generic)[..2], ["!5", "M0,0"]);
    // Left out, nothing is set before the moves.
    let panel = Options { tooling: Tooling::default(), ..options };
    assert_eq!(lines(&panel)[0], "M0,0");
}

#[test]
fn a_gpgl_plan_encoded_in_the_silhouette_dialect_keeps_its_speed() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let tooling = Tooling { speed: Some(5), ..Tooling::default() };
    let options = Options { language: Language::Gpgl, tooling, machine: machine("generic-gpgl"), ..Options::default() };
    let mut plan = plan(&[&line], &options).unwrap();
    plan.language = Language::Silhouette(Generation::Cameo4);
    let lines = program(&plan).unwrap().0.transcript();
    assert!(lines.iter().any(|l| l == "!5,1"), "{lines:?}");
    // A speed in cm/s, or one past what the Silhouette machines take, is not carried over; a speed
    // given on the operation is used as it is.
    let fc = Options { tooling: Tooling { speed: Some(30), ..Tooling::default() }, machine: machine("graphtec-fc9000-100"), ..options.clone() };
    let fast = Options { tooling: Tooling { speed: Some(100), ..Tooling::default() }, machine: None, ..options };
    for options in [fc, fast] {
        let mut plan = super::plan(&[&line], &options).unwrap();
        plan.language = Language::Silhouette(Generation::Cameo4);
        assert!(matches!(program(&plan), Err(Error::Invalid(m)) if m.contains("planned for GP-GL")));
        plan.job.operations[0].settings.speed = Some(3);
        let lines = program(&plan).unwrap().0.transcript();
        assert!(lines.iter().any(|l| l == "!3,1"), "{lines:?}");
    }
    // A plan made for Silhouette whose speed was taken out of the job sets none.
    let auto = Tooling { tool: Tool::AutoBlade, ..tooling };
    let cameo =
        Options { language: Language::Silhouette(Generation::Cameo4), tooling: auto, machine: machine("silhouette-cameo-4"), ..Options::default() };
    let mut plan = super::plan(&[&line], &cameo).unwrap();
    plan.job.operations[0].settings.speed = None;
    let lines = program(&plan).unwrap().0.transcript();
    assert!(!lines.iter().any(|l| l.starts_with('!')), "{lines:?}");
}

#[test]
fn a_gpgl_force_past_what_silhouette_takes_is_refused() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let encode = |force: u32| {
        let tooling = Tooling { force: Some(force), acceleration: Some(8), ..Tooling::default() };
        let options = Options { language: Language::Gpgl, tooling, machine: machine("graphtec-fc9000-100"), ..Options::default() };
        let mut plan = plan(&[&line], &options).unwrap();
        plan.language = Language::Silhouette(Generation::Cameo4);
        program(&plan).map(|p| p.0.transcript())
    };
    assert!(matches!(encode(48), Err(Error::Invalid(m)) if m.contains("force 48")));
    let lines = encode(20).unwrap();
    assert!(lines.iter().any(|l| l.starts_with("FX20")), "{lines:?}");
}

#[test]
fn converted_forces_are_checked_against_the_target_generation() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    for generation in [Generation::Legacy, Generation::Cameo3, Generation::Cameo4] {
        for force in [None, Some(20), Some(48)] {
            let options = Options { tooling: Tooling { force, ..Tooling::default() }, machine: machine("graphtec-fc9000-100"), ..Options::default() };
            let mut plan = plan(&[&line], &options).unwrap();
            plan.language = Language::Silhouette(generation);
            let result = program(&plan);
            if force == Some(48) {
                assert!(matches!(result, Err(Error::Invalid(m)) if m.contains("force 48")), "{generation:?}");
            } else {
                let lines = result.unwrap().0.transcript();
                assert_eq!(lines.iter().any(|l| l.starts_with("FX20")), force.is_some(), "{lines:?}");
            }
        }
    }
    // A machine-specific range is retained only for the generation it was planned for.
    let options = Options {
        language: Language::Silhouette(Generation::Cameo4),
        tooling: Tooling { tool: Tool::AutoBlade, force: Some(40), ..Tooling::default() },
        machine: machine("silhouette-cameo-5"),
        ..Options::default()
    };
    let mut plan = plan(&[&line], &options).unwrap();
    assert!(program(&plan).is_ok());
    // Changing an operation's force also requires validation, even in the same generation.
    plan.job.operations[0].settings.force = Some(48);
    assert!(matches!(program(&plan), Err(Error::Invalid(m)) if m.contains("force 48")));
    plan.job.operations[0].settings.force = Some(40);
    plan.language = Language::Silhouette(Generation::Legacy);
    assert!(matches!(program(&plan), Err(Error::Invalid(m)) if m.contains("force 40")));
}

#[test]
fn planning_a_silhouette_force_without_a_machine_checks_the_generation_range() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    for generation in [Generation::Legacy, Generation::Cameo3, Generation::Cameo4] {
        let options =
            Options { language: Language::Silhouette(generation), tooling: Tooling { force: Some(48), ..Tooling::default() }, ..Options::default() };
        assert!(matches!(plan(&[&line], &options), Err(Error::Invalid(m)) if m.contains("the force must be from 1 to 33")));
        let top = Options { tooling: Tooling { force: Some(33), ..options.tooling }, ..options };
        assert!(plan(&[&line], &top).is_ok());
    }
}

#[test]
fn a_silhouette_force_without_a_machine_stays_within_what_every_machine_takes() {
    let line = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let encode = |force: u32, machine: Option<&'static Machine>| {
        let tooling = Tooling { tool: Tool::AutoBlade, force: Some(force), ..Tooling::default() };
        let options = Options { language: Language::Silhouette(Generation::Cameo4), tooling, machine, ..Options::default() };
        program(&plan(&[&line], &options)?).map(|p| p.0.transcript())
    };
    // Without a machine, a force a CAMEO 4 refuses is refused; with a CAMEO 5, which takes it, it is sent.
    assert!(matches!(encode(40, None), Err(Error::Invalid(m)) if m.contains("force 40")));
    assert!(encode(33, None).unwrap().iter().any(|l| l == "FX33,1"));
    assert!(encode(40, machine("silhouette-cameo-5")).unwrap().iter().any(|l| l == "FX40,1"));
}

#[test]
fn a_graphtec_machine_takes_only_its_own_speeds_forces_accelerations_and_conditions() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let with = |id: &str, language: Language, tooling: Tooling| {
        plan(&[&sq], &Options { language, tooling, machine: Some(machine(id).unwrap()), ..Options::default() })
    };
    let gpgl = |id: &str, tooling: Tooling| with(id, Language::Gpgl, tooling);
    let refused = |r: Result<Plan, Error>| matches!(r, Err(Error::Invalid(_)));
    let t = Tooling::default();
    // The CE6000-40 takes 1 to 10 cm/s, then steps of 5 to 60; the CE6000-60 takes 64 cm/s too.
    assert!(gpgl("graphtec-ce6000-40", Tooling { speed: Some(60), ..t }).is_ok());
    assert!(matches!(gpgl("graphtec-ce6000-40", Tooling { speed: Some(12), ..t }), Err(Error::Invalid(m)) if m.contains("10, 15, 20")));
    assert!(refused(gpgl("graphtec-ce6000-40", Tooling { speed: Some(64), ..t })));
    assert!(gpgl("graphtec-ce6000-60", Tooling { speed: Some(64), ..t }).is_ok());
    assert!(gpgl("graphtec-fc8600-60", Tooling { speed: Some(105), ..t }).is_ok());
    assert!(refused(gpgl("graphtec-fc8600-60", Tooling { speed: Some(110), ..t })));
    // Force and acceleration go together, within each model's ranges.
    let pair = |force: u32, acceleration: u32| Tooling { force: Some(force), acceleration: Some(acceleration), ..t };
    assert!(gpgl("graphtec-ce7000-40", pair(38, 3)).is_ok());
    assert!(refused(gpgl("graphtec-ce6000-40", pair(32, 3))));
    assert!(refused(gpgl("graphtec-ce7000-130", pair(10, 3))));
    assert!(gpgl("graphtec-fc9000-160", pair(48, 8)).is_ok());
    assert!(refused(gpgl("graphtec-fc9000-160", pair(49, 1))));
    assert!(refused(gpgl("graphtec-ce8000-60", Tooling { force: Some(10), ..t })));
    assert!(refused(gpgl("graphtec-ce8000-60", Tooling { acceleration: Some(1), ..t })));
    // Tool conditions 1 to 8.
    assert!(gpgl("graphtec-ce8000-130", Tooling { condition: Some(8), ..t }).is_ok());
    assert!(refused(gpgl("graphtec-ce8000-130", Tooling { condition: Some(0), ..t })));
    assert!(refused(gpgl("graphtec-ce8000-130", Tooling { condition: Some(9), ..t })));
    // HP-GL sets neither conditions nor acceleration, and the generic GP-GL machine selects no condition.
    assert!(refused(with("graphtec-ce8000-130", Language::Hpgl, Tooling { condition: Some(1), ..t })));
    assert!(refused(with("graphtec-ce8000-130", Language::Hpgl, pair(10, 1))));
    assert!(refused(gpgl("generic-gpgl", Tooling { condition: Some(1), ..t })));
    // Without a machine, `J` takes conditions 1 to 8.
    let bare = |tooling: Tooling| plan(&[&sq], &Options { language: Language::Gpgl, tooling, ..Options::default() });
    assert!(bare(Tooling { condition: Some(8), ..t }).is_ok());
    assert!(refused(bare(Tooling { condition: Some(9), ..t })));
    // The Silhouette dialect sets no acceleration and selects no condition.
    let cameo = Language::Silhouette(Generation::Cameo4);
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { tool: Tool::AutoBlade, acceleration: Some(1), ..t })));
    assert!(refused(with("silhouette-cameo-4", cameo, Tooling { tool: Tool::AutoBlade, condition: Some(1), ..t })));
}

#[test]
fn a_speed_and_acceleration_the_machine_works_out_itself_is_warned_about() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let warned = |id: &str, speed: u32, acceleration: u32| {
        let tooling = Tooling { speed: Some(speed), force: Some(10), acceleration: Some(acceleration), ..Tooling::default() };
        let options = Options { language: Language::Gpgl, tooling, machine: machine(id), ..Options::default() };
        plan(&[&sq], &options).unwrap().warnings.iter().any(|w| w.contains("works out its own speed and acceleration"))
    };
    // 64 cm/s with acceleration 3 on the 60 cm wide models.
    assert!(warned("graphtec-ce6000-60", 64, 3));
    assert!(!warned("graphtec-ce6000-60", 64, 2));
    assert!(!warned("graphtec-ce6000-60", 60, 3));
    // Acceleration 2 at 65 cm/s and above on the wide ones.
    assert!(warned("graphtec-ce7000-160", 65, 2));
    assert!(warned("graphtec-ce8000-130", 71, 2));
    assert!(!warned("graphtec-ce8000-130", 60, 2));
    assert!(!warned("graphtec-ce8000-130", 71, 1));
    // The CE6000-40 and the FC series have no such pair.
    assert!(!warned("graphtec-ce6000-40", 60, 3));
    assert!(!warned("graphtec-fc8600-100", 105, 8));
}

#[test]
fn an_export_whose_rounded_coordinates_pass_the_media_is_refused() {
    let pt = |mm: f64| mm / MM_PER_PT;
    let across = |mm: f64| poly(1, &[(0.0, 0.0), (pt(mm), 0.0)], false);
    let along = |mm: f64| poly(1, &[(0.0, 0.0), (0.0, pt(mm))], false);
    let export = |line: &Node, limits: Limits, language: Language| {
        let plan = plan(&[line], &Options { limits, language, ..Options::default() }).unwrap();
        encode(&plan).map(|_| ())
    };
    let width = |w: f64| Limits { media_width_mm: Some(w), ..Limits::default() };
    let length = |l: f64| Limits { media_length_mm: Some(l), ..Limits::default() };
    // GP-GL rounds 1.06 mm to 1.1 mm and 1.04 mm to 1.0 mm.
    assert!(matches!(export(&across(1.06), width(1.06), Language::Gpgl), Err(Error::PastLimits(_))));
    assert!(export(&across(1.04), width(1.04), Language::Gpgl).is_ok());
    assert!(matches!(export(&along(1.06), length(1.06), Language::Gpgl), Err(Error::PastLimits(_))));
    assert!(export(&along(1.04), length(1.04), Language::Gpgl).is_ok());
    // The writer multiplies 1.15 mm by 10 and rounds it up to 12 units (1.2 mm).
    assert!(matches!(export(&across(1.15), width(1.15), Language::Gpgl), Err(Error::PastLimits(_))));
    // HP-GL rounds 1.07 mm to 1.075 mm and 1.06 mm to 1.05 mm.
    assert!(matches!(export(&across(1.07), width(1.07), Language::Hpgl), Err(Error::PastLimits(_))));
    assert!(export(&across(1.06), width(1.06), Language::Hpgl).is_ok());
    // The writer multiplies 1.5875 mm by 40 and rounds it up to 64 units (1.6 mm); dividing by the
    // 0.025 mm step would round it down to 63.
    assert!(matches!(export(&across(1.5875), width(1.5875), Language::Hpgl), Err(Error::PastLimits(_))));
    assert!(matches!(export(&along(1.5875), length(1.5875), Language::Hpgl), Err(Error::PastLimits(_))));
    // The Silhouette dialect rounds 1.08 mm to 1.1 mm and 1.06 mm to 1.05 mm.
    let silhouette = Language::Silhouette(Generation::Cameo4);
    assert!(matches!(export(&along(1.08), length(1.08), silhouette), Err(Error::PastLimits(_))));
    assert!(export(&along(1.06), length(1.06), silhouette).is_ok());
    // The writer multiplies 1.025 mm by 20 and rounds it up to 21 units (1.05 mm).
    assert!(matches!(export(&along(1.025), length(1.025), silhouette), Err(Error::PastLimits(_))));
    // Without the media's length, HP-GL's y starts at the cut's bottom edge and is not refused.
    assert!(export(&along(1.07), Limits::default(), Language::Hpgl).is_ok());
    // The Silhouette dialect rounds across as it rounds along the feed.
    assert!(matches!(export(&across(1.08), width(1.08), silhouette), Err(Error::PastLimits(_))));
    assert!(export(&across(1.06), width(1.06), silhouette).is_ok());
}

#[test]
fn a_dmpl_export_whose_rounded_coordinates_pass_the_media_is_refused() {
    let pt = |mm: f64| mm / MM_PER_PT;
    let export = |to: (f64, f64), limits: Limits| {
        let line = poly(1, &[(0.0, 0.0), (pt(to.0), pt(to.1))], false);
        encode(&plan(&[&line], &Options { limits, language: Language::Dmpl, ..Options::default() }).unwrap()).map(|_| ())
    };
    let width = |w: f64| Limits { media_width_mm: Some(w), ..Limits::default() };
    let length = |l: f64| Limits { media_length_mm: Some(l), ..Limits::default() };
    // 0.001 in steps round 1.01 mm up to 40 steps (1.016 mm) and 1.0 mm down to 39, across and,
    // measured up from the media's bottom edge, along the feed.
    assert!(matches!(export((1.01, 0.0), width(1.01)), Err(Error::PastLimits(_))));
    assert!(export((1.0, 0.0), width(1.0)).is_ok());
    assert!(matches!(export((0.0, 1.01), length(1.01)), Err(Error::PastLimits(_))));
    assert!(export((0.0, 1.0), length(1.0)).is_ok());
}

#[test]
fn marks_read_with_their_stroke_widths_reach_as_far_as_the_strokes() {
    let placed = Marks::on_page(MarkSystem::SilhouetteFour, A4.0, A4.1, 10.0).unwrap();
    let shapes = placed.marks();
    assert_eq!(Marks::from_stroked_marks(&shapes, &[0.5; 4]).unwrap(), placed);
    let wider = Marks::from_stroked_marks(&shapes, &[0.5, 0.5, 0.5, 0.508]).unwrap();
    assert!((wider.extent()[2] - placed.extent()[2] - 0.004).abs() < 1e-9, "{:?}", wider.extent());
    assert_eq!((wider.origin_mm(), wider.width_mm(), wider.length_mm()), (placed.origin_mm(), placed.width_mm(), placed.length_mm()));
    assert!(matches!(Marks::from_stroked_marks(&shapes, &[0.5; 3]), Err(Error::Invalid(_))));
}

#[test]
fn toolpaths_past_the_point_limit_with_passes_and_overcut_are_refused_before_they_are_made() {
    // 100,000 points in a zigzag: every corner is sharp, so an overcut adds two points at each.
    let zigzag: Vec<(f64, f64)> = (0..100_000).map(|i| (f64::from(i) * 0.1, f64::from(i % 2))).collect();
    let line = poly(1, &zigzag, false);
    // 5 mm in from the media's corner, so the overcut past the top corners stays on the media.
    let layout = Layout { position_mm: (5.0, 5.0), ..Layout::default() };
    let with = |passes: u8, overcut_mm: f64| plan(&[&line], &Options { passes, overcut_mm, layout, ..Options::default() });
    // Ten passes of the plain path hold a million points: a job with several passes is still taken.
    let ten = with(10, 0.0).unwrap();
    assert_eq!(ten.toolpaths.iter().map(Vec::len).sum::<usize>(), 1_000_000);
    // With the overcut each pass holds about 300,000 points: ten of them pass the limit.
    assert_eq!(with(10, 0.5), Err(Error::TooManyToolpathPoints));
    assert!(with(6, 0.5).is_ok());
}

#[test]
fn the_silhouette_region_taken_from_the_marks_is_rounded_out_to_reach_them() {
    // On A4 with a 10.03 mm margin, the top-right corner's stroke reaches 200.22 mm across.
    let marks = Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, 10.03).unwrap();
    let options = Options { print_and_cut: Some(PrintAndCut { page_origin_pt: (0.0, 0.0), marks }), ..Options::default() };
    let sq = square(1, pt(50.0), pt(60.0), pt(10.0));
    let silhouette = Language::Silhouette(Generation::Cameo4);
    let plan = plan(&[&sq], &options).unwrap();
    let bytes = encoded(&plan, silhouette).0;
    let program = String::from_utf8_lossy(&bytes);
    let area = program.split('\x03').find_map(|c| c.strip_prefix('Z')).unwrap();
    let (down, right) = area.split_once(',').unwrap();
    let (down, right) = (down.parse::<f64>().unwrap(), right.parse::<f64>().unwrap());
    assert!(right * 0.05 >= marks.extent()[2] && down * 0.05 >= marks.extent()[3], "{area} for {:?}", marks.extent());
    assert_eq!(right, 4005.0, "{area}");
    // A media width given is announced as it is.
    let given = Options { limits: Limits { media_width_mm: Some(201.0), ..Limits::default() }, ..options };
    let bytes = encoded(&super::plan(&[&sq], &given).unwrap(), silhouette).0;
    let program = String::from_utf8_lossy(&bytes);
    let area = program.split('\x03').find_map(|c| c.strip_prefix('Z')).unwrap();
    assert!(area.ends_with(",4020"), "{area}");
}

#[test]
fn a_media_size_that_rounds_short_of_the_marks_is_refused() {
    // The top-right corner's stroke reaches 200.22 mm across: a 200.22 mm media width fits it, but
    // the region announced in 0.05 mm steps would end at 200.20 mm.
    let marks = Marks::on_page(MarkSystem::Silhouette, A4.0, A4.1, 10.03).unwrap();
    let sq = square(1, pt(50.0), pt(60.0), pt(10.0));
    let with = |width: f64, length: f64| {
        let limits = Limits { media_width_mm: Some(width), media_length_mm: Some(length), ..Limits::default() };
        let language = Language::Silhouette(Generation::Cameo4);
        let options = Options { print_and_cut: Some(PrintAndCut { page_origin_pt: (0.0, 0.0), marks }), limits, language, ..Options::default() };
        plan(&[&sq], &options).and_then(|plan| encode(&plan))
    };
    let [_, _, right, down] = marks.extent();
    assert!(matches!(with(right, 300.0), Err(Error::PastLimits(e)) if e.contains("across") && e.contains("200.25")));
    assert!(matches!(with(220.0, down), Err(Error::PastLimits(e)) if e.contains("along the feed")));
    // A media size on the step that reaches the marks is taken.
    assert!(with(200.25, 300.0).is_ok());
}

#[test]
fn marks_read_back_a_rounding_error_short_of_the_least_span_are_taken() {
    let placed = Marks::on_page(MarkSystem::Silhouette, 61.0, 61.0, 10.0).unwrap();
    let short = |by: f64| {
        let mut shapes = placed.marks();
        for mark in &mut shapes[1..] {
            if let marks::Mark::Corner(pts) = mark {
                for p in pts.iter_mut() {
                    p.0 -= by;
                    p.1 -= by;
                }
            }
        }
        Marks::from_marks(&shapes)
    };
    assert!(short(1e-14).is_ok());
    assert!(matches!(short(0.001), Err(Error::Invalid(_))));
}

#[test]
fn an_export_checks_the_media_with_the_job_origin_offsets() {
    // A 25.4 mm line across and one along 30 mm of media, then moved 10 mm by the job's origin.
    let across = poly(1, &[(0.0, 0.0), (72.0, 0.0)], false);
    let along = poly(1, &[(0.0, 0.0), (0.0, 72.0)], false);
    let media = Limits { media_width_mm: Some(30.0), media_length_mm: Some(30.0), ..Limits::default() };
    let export = |line: &Node, language: Language, right: f64, down: f64| {
        let mut plan = plan(&[line], &Options { limits: media, language, ..Options::default() }).unwrap();
        plan.job.origin_right_mm = right;
        plan.job.origin_down_mm = down;
        encode(&plan).map(|_| ())
    };
    for language in [Language::Gpgl, Language::Silhouette(Generation::Cameo4)] {
        assert!(export(&across, language, 0.0, 0.0).is_ok());
        assert!(matches!(export(&across, language, 10.0, 0.0), Err(Error::PastLimits(_))), "{language:?}");
        assert!(matches!(export(&along, language, 0.0, 10.0), Err(Error::PastLimits(_))), "{language:?}");
    }
    // HP-GL does not write the offsets.
    assert!(export(&across, Language::Hpgl, 10.0, 10.0).is_ok());
    // DMPL does not write the offset across either: the line still ends 1000 steps (25.4 mm) across.
    let mut plan = plan(&[&across], &Options { limits: media, language: Language::Dmpl, ..Options::default() }).unwrap();
    plan.job.origin_right_mm = 10.0;
    let lines = program(&plan).unwrap().0.transcript();
    assert!(lines.iter().any(|l| l.starts_with("D1000,")), "{lines:?}");
}

#[test]
fn a_dmpl_export_checks_the_media_length_with_the_encoders_rounding() {
    // Media lengths around each half step of 0.001 in from 990 to 1010 steps.
    let (accepted, refused) = media_length_rounding_sweep(Language::Dmpl, 990..1010);
    assert!(accepted > 0 && refused > 0, "{accepted} accepted, {refused} refused");
}

#[test]
fn an_hpgl_export_checks_the_media_length_with_the_encoders_rounding() {
    // Media lengths around each half step of 0.025 mm from 800 to 810 steps.
    let (accepted, refused) = media_length_rounding_sweep(Language::Hpgl, 800..810);
    assert!(accepted > 0 && refused > 0, "{accepted} accepted, {refused} refused");
}

/// Exports a 4.1 mm line along the feed in `language` on media lengths 128 floating-point steps
/// around each half unit `n + 0.5` for `n` in `steps`, and checks that every accepted program
/// writes its `y` within the media. Returns how many lengths were accepted and refused.
fn media_length_rounding_sweep(language: Language, steps: std::ops::Range<i32>) -> (usize, usize) {
    let line = poly(1, &[(0.0, 0.0), (0.0, 4.1 / MM_PER_PT)], false);
    let base = plan(&[&line], &Options { language, ..Options::default() }).unwrap();
    let per_mm = language.units_per_mm();
    let (mut accepted, mut refused) = (0, 0);
    for n in steps {
        let mut length = (f64::from(n) + 0.5) / per_mm;
        for _ in 0..64 {
            length = length.next_down();
        }
        for _ in 0..128 {
            length = length.next_up();
            let Ok((written, _)) = program(&Plan { media_length_mm: Some(length), ..base.clone() }) else {
                refused += 1;
                continue;
            };
            accepted += 1;
            for line in written.transcript() {
                // DMPL writes `Ux,y` and `Dx,y,…`, HP-GL `PUx,y;` and `PDx,y,…;`.
                let text = line.strip_prefix('P').unwrap_or(line.as_str());
                let Some(coords) = text.strip_prefix('U').or_else(|| text.strip_prefix('D')) else { continue };
                let coords = coords.trim_end_matches(';');
                if coords.is_empty() {
                    continue;
                }
                let values: Vec<f64> = coords.split(',').map(|v| v.parse().unwrap()).collect();
                for y in values.chunks(2).map(|xy| xy[1]) {
                    assert!(y / per_mm <= length + 1e-6, "{line} on {length} mm");
                }
            }
        }
    }
    (accepted, refused)
}

#[test]
fn camm_writes_one_point_per_crlf_line_measured_up_from_the_cut() {
    // 25.4 mm right, then 25.4 mm down.
    let corner = poly(1, &[(0.0, 0.0), (72.0, 0.0), (72.0, 72.0)], false);
    let placed = |x: f64, y: f64, language: Language| {
        let options = Options { layout: Layout { position_mm: (x, y), ..Layout::default() }, language, ..Options::default() };
        super::plan(&[&corner], &options).unwrap()
    };
    let gx24 = Language::Camm(Camm::Gx24);
    let body = "PA;\r\nPU0,1016;\r\nPD1016,1016;\r\nPD1016,0;\r\nPU;\r\n!PG;\r\n";
    assert_eq!(String::from_utf8(encode(&placed(0.0, 0.0, gx24)).unwrap().0).unwrap(), format!("IN;\r\n{body}"));
    // The GX-300 to GX-640 program starts with 64 semicolons.
    let pro = String::from_utf8(encode(&placed(0.0, 0.0, Language::Camm(Camm::GxPro))).unwrap().0).unwrap();
    assert_eq!(pro, format!("{}IN;\r\n{body}", ";".repeat(64)));
    // x keeps the distance from the media's left edge; y is measured up from the cut's own bottom
    // edge, so moving the cut down the media writes the same program.
    assert_eq!(encode(&placed(0.0, 50.0, gx24)).unwrap(), encode(&placed(0.0, 0.0, gx24)).unwrap());
    assert!(String::from_utf8(encode(&placed(10.0, 0.0, gx24)).unwrap().0).unwrap().contains("PU400,1016;\r\nPD1416,1016;"));
    // The program starts at the origin level with the cut's lowest point and ends where the cut does.
    let plan = placed(10.0, 50.0, gx24);
    assert_eq!(plan.opening_move(gx24), Some([(0.0, 75.4), (10.0, 50.0)]));
    assert_eq!(plan.closing_move(gx24), None);
    // The dry-run transcript is one command per line.
    assert_eq!(program(&plan).unwrap().0.commands.len(), 7);
}

#[test]
fn a_roland_gx_takes_only_its_own_camm_framing_and_leaves_the_tool_to_its_panel() {
    let sq = square(1, 0.0, 0.0, 10.0);
    let with = |id: &str, language: Language, tooling: Tooling| {
        plan(&[&sq], &Options { language, tooling, machine: Some(super::machine(id).unwrap()), ..Options::default() })
    };
    let blade = Tooling::default();
    let (gx24, pro) = (Language::Camm(Camm::Gx24), Language::Camm(Camm::GxPro));
    let gx = super::machine("roland-gx-24").unwrap();
    assert_eq!(gx.default_language(), gx24);
    assert_eq!(super::machine("roland-gx-640").unwrap().default_language(), pro);
    assert!(with("roland-gx-24", gx24, blade).is_ok());
    assert!(with("roland-gx-640", pro, blade).is_ok());
    let refused = |r: Result<Plan, Error>| matches!(r, Err(Error::Invalid(_)));
    assert!(refused(with("roland-gx-24", pro, blade)));
    assert!(refused(with("roland-gx-640", gx24, blade)));
    assert!(refused(with("roland-gx-24", Language::Hpgl, blade)));
    // CAMM-GL III as written here sets no speed, force or blade offset.
    assert!(refused(with("roland-gx-24", gx24, Tooling { speed: Some(5), ..blade })));
    assert!(refused(with("roland-gx-24", gx24, Tooling { force: Some(5), ..blade })));
    assert!(refused(with("roland-gx-24", gx24, Tooling { blade_offset_mm: Some(0.5), ..blade })));
    assert!(refused(with("roland-gx-24", gx24, Tooling { tool: Tool::Pen, ..blade })));
    // The GX-24 loads media 700 mm wide and cuts 584 mm of it.
    let across = |mm: f64| poly(2, &[(0.0, 0.0), (mm / MM_PER_PT, 0.0)], false);
    let on = |line: &Node, width: f64| {
        let options =
            Options { language: gx24, machine: Some(gx), limits: Limits { media_width_mm: Some(width), ..Limits::default() }, ..Options::default() };
        plan(&[line], &options)
    };
    assert!(on(&across(580.0), 700.0).is_ok());
    assert!(matches!(on(&across(590.0), 700.0), Err(Error::PastLimits(_))));
    assert!(matches!(on(&across(100.0), 710.0), Err(Error::PastLimits(_))));
}

#[test]
fn a_camm_cut_at_the_top_edge_whose_height_rounds_up_still_exports() {
    let gx24 = Language::Camm(Camm::Gx24);
    // A 10.02 mm line along the feed at the media's top edge: its height rounds up to 401 units
    // (10.025 mm), which is also where the top edge is written from the cut's bottom.
    let line = poly(1, &[(0.0, 0.0), (0.0, 10.02 / MM_PER_PT)], false);
    let at_top = plan(&[&line], &Options { language: gx24, ..Options::default() }).unwrap();
    assert!(at_top.bounds_mm[1].abs() < 1e-9);
    let written = String::from_utf8(encode(&at_top).unwrap().0).unwrap();
    assert!(written.contains("PU0,401;\r\nPD0,0;"), "{written}");
    // Every height at the top edge exports, whichever way it rounds.
    for steps in 1..200 {
        let tall = poly(1, &[(0.0, 0.0), (0.0, f64::from(steps) * 0.0123 / MM_PER_PT)], false);
        let plan = plan(&[&tall], &Options { language: gx24, ..Options::default() }).unwrap();
        assert!(program(&plan).is_ok(), "{steps} steps");
    }
    // A top above the edge is refused once it writes a unit past the edge: 0.012 mm above it
    // rounds to the edge, 0.013 mm above it to one unit past.
    let raised = |up: f64| Plan { toolpaths: vec![vec![(0.0, -up), (0.0, 10.0)]], bounds_mm: [0.0, -up, 0.0, 10.0], ..at_top.clone() };
    let written = String::from_utf8(encode(&raised(0.012)).unwrap().0).unwrap();
    assert!(written.contains("PU0,400;\r\nPD0,0;"), "{written}");
    assert!(matches!(program(&raised(0.013)), Err(Error::PastLimits(_))));
    // The rounded height is also checked against the media's length.
    let on = |length: f64| Plan { media_length_mm: Some(length), ..at_top.clone() };
    assert!(matches!(program(&on(10.02)), Err(Error::PastLimits(_))));
    assert!(program(&on(10.025)).is_ok());
}

#[test]
fn camm_refuses_silhouette_registration_marks() {
    let sq = square(1, 100.0, 100.0, 10.0);
    let mut plan = plan(&[&sq], &Options { language: Language::Camm(Camm::Gx24), ..Options::default() }).unwrap();
    plan.marks = Some(Marks::on_page(MarkSystem::Silhouette, 210.0, 297.0, 10.0).unwrap());
    assert!(matches!(program(&plan), Err(Error::Invalid(_))));
}

#[test]
fn camm_requests_the_roland_mark_search_before_cutting() {
    let art = poly(1, &[(pt(50.0), pt(60.0)), (pt(60.0), pt(60.0))], false);
    for (system, camm, count) in [(MarkSystem::RolandThree, Camm::Gx24, 3), (MarkSystem::RolandFour, Camm::GxPro, 4)] {
        let options = Options { language: Language::Camm(camm), ..page_at(0.0, 0.0, system) };
        let planned = plan(&[&art], &options).unwrap();
        let output = String::from_utf8(encode(&planned).unwrap().0).unwrap();
        let search = format!("@PJL DO CROPMARK 0,0,7200,10680,{count};\r\n");
        assert!(output.contains(&format!("{search}@PJL ENTER LANGUAGE = CAMMGL3\r\nIN;\r\n")), "{output:?}");
        assert!(output.contains("PU1600,9080;\r\nPD2000,9080;"), "{output:?}");
        assert!(output.ends_with("!PG;\r\n\x1b%-12345X@PJL RESET\r\n@PJL ENTER LANGUAGE = RESET\r\n"), "{output:?}");
        assert!(planned.warnings.iter().any(|warning| warning == ROLAND_MARKS_UNVERIFIED));
    }
}

#[test]
fn circle_marks_round_trip_and_refuse_invalid_layouts() {
    for system in [MarkSystem::RolandThree, MarkSystem::RolandFour] {
        let marks = Marks::on_page(system, 210.0, 297.0, 10.0).unwrap();
        let mut shapes = marks.marks();
        shapes.rotate_left(1);
        assert_eq!(Marks::from_marks(&shapes).unwrap(), marks);
        assert!(Marks::from_marks(&shapes[..2]).is_err());
        let mut mixed = shapes.clone();
        mixed[0] = marks::Mark::Square([10.0, 10.0, 15.0, 15.0]);
        assert!(Marks::from_marks(&mixed).is_err());
        for displacement in [1.0, f64::NAN, f64::INFINITY] {
            let mut changed = shapes.clone();
            let marks::Mark::Circle((x, y)) = &mut changed[0] else { panic!("circle expected") };
            if displacement.is_finite() {
                // Moving the bottom-right circle horizontally can define a valid three-circle width.
                // Move it vertically to break its alignment with the bottom-left circle instead.
                *y += displacement;
            } else {
                *x += displacement;
            }
            assert!(Marks::from_marks(&changed).is_err());
        }
    }
}
