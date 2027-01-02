use super::mask_centerlines;

fn mask(width: usize, height: usize, inside: impl Fn(usize, usize) -> bool) -> Vec<bool> {
    (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| inside(x, y)).collect()
}

#[test]
fn rectangle_centerline_runs_through_its_middle_with_its_thickness() {
    let shape = mask(120, 40, |x, y| (10..110).contains(&x) && (12..28).contains(&y));
    let lines = mask_centerlines(&shape, 120, 40, 0.5, 0.0).unwrap();
    assert!(!lines.is_empty());
    let longest = lines.iter().max_by(|a, b| a.path.bounds().unwrap().width().total_cmp(&b.path.bounds().unwrap().width())).unwrap();
    let b = longest.path.bounds().unwrap();
    assert!(b.width() > 60.0 && b.height() < 3.0, "{b:?}");
    assert!(b.y0 > 17.0 && b.y1 < 23.0, "{b:?}");
    assert!(longest.width > 12.0 && longest.width < 20.0, "{}", longest.width);
}

#[test]
fn following_the_outline_refuses_invalid_centerline_widths() {
    let shape = mask(120, 40, |x, y| (10..110).contains(&x) && (12..28).contains(&y));
    let mut lines = mask_centerlines(&shape, 120, 40, 0.5, 0.0).unwrap();
    assert_eq!(lines.len(), 1);
    for width in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        lines[0].width = width;
        let result = super::follow_outline(&mut lines, &shape, 120, || false);
        assert!(matches!(result, Err(crate::TraceError::Decode(message)) if message == "invalid centerline width"), "width {width}");
    }
}

#[test]
fn t_junction_keeps_its_three_arms() {
    let shape = mask(100, 100, |x, y| ((10..90).contains(&x) && (10..26).contains(&y)) || ((42..58).contains(&x) && (10..90).contains(&y)));
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
    assert!(lines.len() >= 3, "{}", lines.len());
    assert!(lines.iter().any(|l| l.path.bounds().unwrap().height() > 40.0));
    assert!(lines.iter().filter(|l| l.path.bounds().unwrap().width() > 15.0).count() >= 2);
}

#[test]
fn ring_preserves_hole_in_its_skeleton() {
    let shape = mask(100, 100, |x, y| {
        let d = (x as f64 - 50.0).hypot(y as f64 - 50.0);
        (25.0..35.0).contains(&d)
    });
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().any(|line| line.path.subpaths.iter().any(|sub| sub.closed)));
    assert!(lines.iter().all(|line| line.width > 5.0 && line.width < 15.0));
}

#[test]
fn malformed_masks_and_nonfinite_options_are_refused() {
    assert!(mask_centerlines(&[true], 2, 2, 0.5, 0.0).is_err());
    assert!(mask_centerlines(&[true], 1, 1, f64::NAN, 0.0).is_err());
    assert!(mask_centerlines(&[true], 1, 1, 0.5, -1.0).is_err());
    assert!(mask_centerlines(&[false; 16], 4, 4, 0.5, 0.0).unwrap().is_empty());
}

#[test]
fn stadium_and_l_keep_long_center_runs() {
    let stadium = mask(140, 50, |x, y| {
        let p = craft_geom::Point::new(x as f64, y as f64);
        p.distance(craft_geom::Point::new((x as f64).clamp(25.0, 115.0), 25.0)) < 12.0
    });
    let lines = mask_centerlines(&stadium, 140, 50, 0.5, 0.0).unwrap();
    assert!(lines.iter().any(|line| line.path.bounds().unwrap().width() > 70.0));
    let longest = lines.iter().max_by(|a, b| a.path.bounds().unwrap().width().total_cmp(&b.path.bounds().unwrap().width())).unwrap();
    let bounds = longest.path.bounds().unwrap();
    assert!((bounds.x0 - longest.width / 2.0 - 13.0).abs() < 3.0, "round cap left extent: {bounds:?}, {}", longest.width);
    assert!((bounds.x1 + longest.width / 2.0 - 127.0).abs() < 3.0, "round cap right extent: {bounds:?}, {}", longest.width);
    let shape = mask(100, 100, |x, y| ((10..26).contains(&x) && (10..90).contains(&y)) || ((10..90).contains(&x) && (74..90).contains(&y)));
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
    assert!(lines.iter().any(|line| {
        let b = line.path.bounds().unwrap();
        b.width() > 40.0 && b.height() > 40.0
    }));
}

#[test]
fn varying_outline_width_reaches_the_profile() {
    let shape = mask(140, 80, |x, y| {
        let half = 4.0 + (x as f64) / 8.0;
        (10..130).contains(&x) && (y as f64 - 40.0).abs() < half
    });
    let lines = mask_centerlines(&shape, 140, 80, 0.5, 0.0).unwrap();
    assert!(lines.iter().any(|line| {
        let lo = line.widths.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let hi = line.widths.iter().map(|p| p.1).fold(0.0, f64::max);
        hi > lo * 1.5
    }));
}

#[test]
fn tiny_disconnected_component_is_not_silently_lost() {
    let shape = mask(140, 50, |x, y| ((10..100).contains(&x) && (10..26).contains(&y)) || (x == 120 && y == 30));
    assert!(mask_centerlines(&shape, 140, 50, 0.5, 0.0).is_err());
}

#[test]
fn component_whose_branches_are_all_pruned_is_refused() {
    let shape = mask(140, 50, |x, y| ((10..100).contains(&x) && (10..26).contains(&y)) || ((116..124).contains(&x) && (30..34).contains(&y)));
    assert!(mask_centerlines(&shape, 140, 50, 0.5, 0.0).unwrap().len() >= 2);
    assert!(mask_centerlines(&shape, 140, 50, 0.5, 20.0).is_err());
    let single = mask(140, 50, |x, y| (10..100).contains(&x) && (10..26).contains(&y));
    assert!(!mask_centerlines(&single, 140, 50, 0.5, 20.0).unwrap().is_empty());
}

/// The centerlines of one-pixel lines in cells of ten pixels: first `bars`, then square `rings`,
/// then `crosses`. A bar has two line ends and one branch, a ring has one branch and no end, and a
/// cross has four line ends, one junction and four branches.
fn centerlines_of_marks(bars: usize, rings: usize, crosses: usize) -> Result<Vec<super::CenterlineBranch>, crate::TraceError> {
    let (width, height) = (400, 270);
    let shape = mask(width, height, |x, y| {
        let cell = y / 10 * 40 + x / 10;
        let (x, y) = (x % 10, y % 10);
        let inside = (1..8).contains(&x) && (1..8).contains(&y);
        inside
            && if cell < bars {
                y == 1
            } else if cell < bars + rings {
                x == 1 || x == 7 || y == 1 || y == 7
            } else {
                cell < bars + rings + crosses && (x == 4 || y == 4)
            }
    });
    mask_centerlines(&shape, width, height, 0.5, 0.0)
}

#[test]
fn a_shape_past_a_skeleton_limit_gets_the_error_of_that_limit() {
    let junctions = || Err(crate::TraceError::TooManyJunctions { max: 512 }.to_string());
    let branches = || Err(crate::TraceError::TooManyBranches { max: 1024 }.to_string());
    for (bars, rings, crosses, expected) in [
        (256, 0, 0, Ok(256)),
        (254, 0, 1, junctions()),
        (257, 0, 0, junctions()),
        (0, 1024, 0, Ok(1024)),
        (0, 1025, 0, branches()),
        (1, 1024, 0, branches()),
    ] {
        let found = centerlines_of_marks(bars, rings, crosses).map(|lines| lines.len()).map_err(|error| error.to_string());
        assert_eq!(found, expected, "{bars} bars, {rings} rings and {crosses} crosses");
    }
}

/// A lattice of 450 by 450 lines has over 200,000 junctions.
#[test]
fn a_dense_lattice_gets_the_error_of_the_junction_limit() {
    let size = 1800;
    let lattice = mask(size, size, |x, y| x % 4 == 1 || y % 4 == 1);
    let error = mask_centerlines(&lattice, size, size, 0.5, 0.0).unwrap_err();
    assert!(matches!(error, crate::TraceError::TooManyJunctions { max: 512 }), "{error}");
}

#[test]
fn anchors_past_the_limit_of_a_centerline_get_an_error_of_their_own() {
    let refused = || Err(crate::TraceError::TooManyCenterlineAnchors { max: 200_000 }.to_string());
    for (count, more, expected) in [(199_998, 1, Ok(199_999)), (199_999, 1, Ok(200_000)), (200_000, 1, refused()), (usize::MAX, 1, refused())] {
        assert_eq!(super::with_anchors(count, more).map_err(|error| error.to_string()), expected, "{count} and {more}");
    }
}

/// Samples of the flattened centerlines, at most half a pixel apart within each subpath.
fn centerline_points(lines: &[super::CenterlineBranch]) -> Vec<craft_geom::Point> {
    let mut points = vec![];
    for line in lines {
        let (mut start, mut previous) = (kurbo::Point::ORIGIN, kurbo::Point::ORIGIN);
        kurbo::flatten(line.path.to_bezpath(), 0.05, |el| {
            let end = match el {
                kurbo::PathEl::MoveTo(p) => {
                    start = p;
                    previous = p;
                    points.push(p);
                    return;
                }
                kurbo::PathEl::LineTo(p) => p,
                kurbo::PathEl::ClosePath => start,
                _ => panic!("flatten returned a curve"),
            };
            let steps = (previous.distance(end) / 0.5).ceil() as usize;
            for step in 1..steps {
                points.push(previous.lerp(end, step as f64 / steps as f64));
            }
            points.push(end);
            previous = end;
        });
    }
    points
}

#[test]
fn an_h_keeps_its_stems_and_bar_apart_on_the_ink() {
    // Two square-ended stems joined by a bar: two T-junctions, not one crossing, also when the
    // counters are narrower than the stems.
    let (width, height) = (90, 100);
    for right in [62usize, 34] {
        let stem = |x: usize| (10..26).contains(&x) || (right..right + 16).contains(&x);
        let shape = mask(width, height, |x, y| ((10..90).contains(&y) && stem(x)) || ((10..right + 16).contains(&x) && (42..58).contains(&y)));
        let lines = mask_centerlines(&shape, width, height, 0.5, 0.0).unwrap();
        for p in centerline_points(&lines) {
            let (x, y) = (p.x.floor() as usize, p.y.floor() as usize);
            assert!(shape[y * width + x], "centerline point {p:?} lies in a counter");
        }
        let endpoints = |line: &super::CenterlineBranch| {
            let path = line.path.to_bezpath();
            let elements = path.elements();
            (elements.first().unwrap().end_point().unwrap(), elements.last().unwrap().end_point().unwrap())
        };
        // Merged into one crossing, each stem half would run on along the bar to its middle.
        let junction = |x0: usize| {
            let x1 = (x0 + 16) as f64;
            let mut halves: Vec<_> = lines
                .iter()
                .filter(|l| l.path.bounds().is_some_and(|b| b.x0 >= x0 as f64 && b.x1 <= x1 && b.height() > 20.0))
                .map(|line| {
                    let (a, b) = endpoints(line);
                    if a.y <= b.y { (a, b) } else { (b, a) }
                })
                .collect();
            assert_eq!(halves.len(), 2, "stem at {x0} above and below the bar, right stem at {right}");
            halves.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
            let (upper_end, lower_end) = (halves[0].1, halves[1].0);
            assert!(upper_end.distance(lower_end) <= 1.0, "stem at {x0} has separated junction endpoints: {upper_end:?}, {lower_end:?}");
            [upper_end, lower_end]
        };
        let (left_junction, right_junction) = (junction(10), junction(right));
        let has_bar = lines
            .iter()
            .filter(|line| line.path.bounds().is_some_and(|b| b.x0 <= 26.0 && b.x1 >= right as f64 && b.y0 >= 42.0 && b.y1 <= 58.0))
            .any(|line| {
                let (a, b) = endpoints(line);
                let (left, right) = if a.x <= b.x { (a, b) } else { (b, a) };
                left_junction.iter().all(|&p| left.distance(p) <= 1.0) && right_junction.iter().all(|&p| right.distance(p) <= 1.0)
            });
        assert!(has_bar, "crossbar joins both stem junctions, right stem at {right}");
    }
}

#[test]
fn short_arms_past_a_stem_are_kept() {
    // A stem crossed by a bar that reaches 13 px past it on each side, about the bar's own width:
    // an f's crossbar, or the stem under a letter's bowl.
    let (width, height) = (100, 100);
    let shape = mask(width, height, |x, y| ((40..56).contains(&x) && (10..90).contains(&y)) || ((27..69).contains(&x) && (30..44).contains(&y)));
    let lines = mask_centerlines(&shape, width, height, 0.5, 0.0).unwrap();
    let bounds: Vec<_> = lines.iter().filter_map(|l| l.path.bounds()).collect();
    assert!(bounds.iter().any(|b| b.x0 < 36.0 && b.height() < 3.0), "left arm of the bar is missing: {bounds:?}");
    assert!(bounds.iter().any(|b| b.x1 > 60.0 && b.height() < 3.0), "right arm of the bar is missing: {bounds:?}");
    // Corner spurs at the square ends are still removed: one line per arm of the cross.
    assert_eq!(lines.len(), 4, "{bounds:?}");
}

#[test]
fn minimum_branch_length_removes_crossbar_arms_and_rejoins_the_stem() {
    let shape = mask(100, 100, |x, y| ((40..56).contains(&x) && (10..90).contains(&y)) || ((27..69).contains(&x) && (43..57).contains(&y)));
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 40.0).unwrap();
    assert_eq!(lines.len(), 1);
    let bounds = lines[0].path.bounds().unwrap();
    assert!(bounds.height() > 60.0, "{bounds:?}");
    assert!(bounds.x0 >= 40.0 && bounds.x1 <= 56.0, "{bounds:?}");
}

#[test]
fn a_single_true_poll_at_any_checkpoint_is_reported_as_cancellation() {
    let shape = mask(100, 100, |x, y| ((40..56).contains(&x) && (10..90).contains(&y)) || ((27..69).contains(&x) && (43..57).contains(&y)));
    let mut total_polls = 0;
    let lines = super::mask_centerlines_watched(&shape, 100, 100, 0.5, 40.0, || {
        total_polls += 1;
        false
    })
    .unwrap();
    assert_eq!(lines.len(), 1);
    assert!(total_polls > 0);
    for cancel_at in 1..=total_polls {
        let mut polls = 0;
        let result = super::mask_centerlines_watched(&shape, 100, 100, 0.5, 40.0, || {
            polls += 1;
            polls == cancel_at
        });
        assert!(matches!(result, Err(crate::TraceError::Cancelled)), "expected cancellation at poll {cancel_at}");
    }
}

#[test]
fn cancellation_during_extraction_is_reported_without_partial_output() {
    let shape = mask(160, 160, |x, y| (10..150).contains(&x) && (10..150).contains(&y));
    let mut polls = 0;
    let result = super::mask_centerlines_watched(&shape, 160, 160, 0.5, 0.0, || {
        polls += 1;
        polls >= 5
    });
    assert!(matches!(result, Err(crate::TraceError::Cancelled)));
    assert!(polls >= 5);
}

#[test]
fn a_single_true_poll_while_measuring_to_the_outline_is_reported_as_cancellation() {
    // A bar that narrows to a point, so that one end runs on to the outline.
    let shape = mask(160, 100, |x, y| {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        (10.0..140.0).contains(&x) && (y - 50.0).abs() < (8.0_f64).min((140.0 - x) * 0.25)
    });
    let extract = |poll: &mut dyn FnMut() -> bool| {
        let mut lines = super::mask_outline_centerlines_watched(&shape, 160, 100, 1.0, 0.0, &mut *poll)?;
        super::follow_outline(&mut lines, &shape, 160, &mut *poll)?;
        Ok::<_, crate::TraceError>(lines)
    };
    let mut total_polls = 0;
    let lines = extract(&mut || {
        total_polls += 1;
        false
    })
    .unwrap();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].sides.iter().any(|&(_, left, right)| left == 0.0 && right == 0.0), "the pointed end closes on the outline");
    for cancel_at in 1..=total_polls {
        let mut polls = 0;
        let result = extract(&mut || {
            polls += 1;
            polls == cancel_at
        });
        assert!(matches!(result, Err(crate::TraceError::Cancelled)), "expected cancellation at poll {cancel_at} of {total_polls}");
    }
}

#[test]
fn a_path_beside_its_shape_reaches_across_to_it_or_is_refused() {
    let shape = mask(120, 60, |x, y| (10..110).contains(&x) && (22..38).contains(&y));
    let mut lines = [straight_branch(18.0, 102.0, 16.0)];
    lines[0].path.transform(craft_geom::Affine::translate((0.0, -9.75)));
    super::follow_outline(&mut lines, &shape, 120, || false).unwrap();
    let half = lines[0].width * 0.5;
    let middle = lines[0].sides.iter().find(|s| s.0 > 0.5).unwrap();
    let (near, far) = (middle.1.min(middle.2) * half, middle.1.max(middle.2) * half);
    assert_eq!(near, 0.0);
    assert!((far - 17.75).abs() < 0.1, "the far side is {far} pixels away");

    lines[0].path.transform(craft_geom::Affine::translate((0.0, -0.5)));
    let error = super::follow_outline(&mut lines, &shape, 120, || false).unwrap_err().to_string();
    assert!(error.contains("leaves the shape"), "{error}");
}

#[test]
fn the_loose_fit_check_detects_when_a_path_strays_from_ink() {
    let shape = mask(120, 60, |x, y| (10..110).contains(&x) && (22..38).contains(&y));
    let mut never = || false;
    let mut ink = super::source::Ink::new(&shape, 120, &mut never);
    let mut line = straight_branch(18.0, 102.0, 16.0);
    assert!(!super::outline::leaves_ink(&mut ink, &line).unwrap());
    line.path.transform(craft_geom::Affine::translate((0.0, -9.375)));
    assert!(!super::outline::leaves_ink(&mut ink, &line).unwrap());
    line.path.transform(craft_geom::Affine::translate((0.0, -0.25)));
    assert!(super::outline::leaves_ink(&mut ink, &line).unwrap());
}

#[test]
fn the_loose_fit_check_detects_a_path_past_the_end_of_a_bar() {
    let shape = mask(120, 60, |x, y| (10..110).contains(&x) && (22..38).contains(&y));
    let mut never = || false;
    let mut ink = super::source::Ink::new(&shape, 120, &mut never);
    let line = straight_branch(18.0, 111.0, 16.0);
    assert!(super::outline::leaves_ink(&mut ink, &line).unwrap());
}

#[test]
fn a_retry_fits_the_samples_before_smoothing() {
    use super::source::{self, Geometry, Ink, Sample};
    use crate::logo::Style;
    use craft_geom::Point;

    let shape = mask(48, 48, |x, y| y == 32 && (8..=32).contains(&x) || x == 32 && (8..32).contains(&y));
    let mut never = || false;
    let mut ink = Ink::new(&shape, 48, &mut never);
    // The wide samples smooth across the inside of the narrow bend.
    let samples = (0..=12)
        .map(|i| {
            let along = f64::from(i) * 4.0;
            let p = Point::new(8.5 + along.min(24.0), 32.5 - (along - 24.0).max(0.0));
            Sample { p, diameter: 20.0 }
        })
        .collect();
    let mut geometry =
        Geometry { samples, straight: vec![], square_ends: [false; 2], sharp_corner: false, faced: [false; 2], open_ends: [false; 2], seam: None };
    let loose = Style { tol: 0.5, max_dev: 1.0, snap: false, restore: None, ..Style::default() };
    let tight = Style { max_dev: 0.5, ..loose };
    let expected = source::fit(&mut ink, &mut geometry, false, 20.0, &tight).unwrap();
    let actual = super::outline::fit(&mut ink, geometry, [false; 2], 20.0, &loose, &tight).unwrap();
    assert_eq!(actual.path, expected.path);
}

#[test]
fn a_short_run_deep_inside_a_shape_still_reaches_its_outline() {
    use super::source::{Geometry, Ink, Sample};

    let shape = mask(120, 60, |x, y| (10..110).contains(&x) && (10..50).contains(&y));
    let mut never = || false;
    let mut ink = Ink::new(&shape, 120, &mut never);
    // Two samples a pixel apart, with a disc much smaller than the way out.
    let samples = [20.5, 21.5].map(|x| Sample { p: craft_geom::Point::new(x, 30.0), diameter: 8.0 }).to_vec();
    let mut geometry =
        Geometry { samples, straight: vec![], square_ends: [false; 2], sharp_corner: false, faced: [false; 2], open_ends: [false; 2], seam: None };
    super::outline::extend_free_ends(&mut ink, &mut geometry, [true; 2]).unwrap();
    assert_eq!(geometry.open_ends, [true; 2]);
    let ends = (geometry.samples.first().unwrap().p, geometry.samples.last().unwrap().p);
    assert!((ends.0.x - 10.0).abs() < 1.0 && (ends.1.x - 110.0).abs() < 1.0, "{ends:?}");
}

#[test]
fn a_free_end_reaches_a_point_and_still_meets_a_slanted_face_squarely() {
    use super::source::{Geometry, Ink, Sample};
    use craft_geom::Point;

    let root_three = 3.0_f64.sqrt();
    let tip = Point::new(100.0 + 20.0 * root_three, 40.0);
    let slanted_face = |y: f64| 125.0 + 0.5 * (y - 40.0);
    let extend = |end_x: &dyn Fn(f64) -> f64| {
        let shape = mask(160, 80, |x, y| {
            let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
            (20.0..60.0).contains(&y) && x >= 10.0 && x < end_x(y)
        });
        let mut never = || false;
        let mut ink = Ink::new(&shape, 160, &mut never);
        let samples = (30..=100).map(|x| Sample { p: Point::new(f64::from(x), 40.0), diameter: 40.0 }).collect();
        let mut geometry = Geometry {
            samples,
            straight: vec![],
            square_ends: [false; 2],
            sharp_corner: false,
            faced: [false; 2],
            open_ends: [false; 2],
            seam: None,
        };
        super::outline::extend_free_ends(&mut ink, &mut geometry, [false, true]).unwrap();
        assert_eq!(geometry.open_ends, [false, true]);
        geometry.samples.last().unwrap().p
    };

    let pointed = extend(&|y| tip.x - (y - tip.y).abs() * root_three);
    assert!(pointed.distance(tip) < 1.5, "the pointed end stops at {pointed:?}");

    let slanted = extend(&slanted_face);
    assert!((slanted.x - slanted_face(slanted.y)).abs() < 1.5, "the slanted end stops at {slanted:?}");
    assert!(slanted.y < 35.0, "the slanted end turns toward the face normal, got {slanted:?}");
}

fn straight_branch(start: f64, end: f64, width: f64) -> super::CenterlineBranch {
    use craft_geom::{PathData, Point, SubPath};

    super::CenterlineBranch {
        path: PathData::single(SubPath::polyline(&[Point::new(start, 30.0), Point::new(end, 30.0)], false)),
        width,
        widths: vec![(0.0, 1.0), (1.0, 1.0)],
        sides: vec![],
        square_ends: [false; 2],
        sharp_corner: false,
        faced: [false; 2],
        open_ends: [false; 2],
        seam: None,
    }
}

#[test]
fn a_recovered_cap_reaches_its_face_even_if_one_side_narrows_at_its_base() {
    let shape = mask(120, 60, |x, y| (10..110).contains(&x) && (22..38).contains(&y) && (x != 18 || y >= 27));
    let mut lines = [straight_branch(18.0, 102.0, 16.0)];
    lines[0].square_ends = [true; 2];
    lines[0].faced = [true; 2];
    super::follow_outline(&mut lines, &shape, 120, || false).unwrap();
    let (_, left, right) = lines[0].sides[0];
    let face = 18.0 - (left + right) * lines[0].width * 0.25;
    assert!((face - 10.0).abs() < 0.5, "the cap reaches the source face at x = 10, got {face}");
}

#[test]
fn a_long_bar_keeps_a_one_pixel_notch_in_its_width_measurements() {
    let shape = mask(12_020, 44, |x, y| (10..12_011).contains(&x) && (20..40).contains(&y) && (x != 6_012 || y >= 25));
    let mut lines = [straight_branch(10.5, 12_010.5, 20.0)];
    super::follow_outline(&mut lines, &shape, 12_020, || false).unwrap();
    assert!(
        lines[0].sides.iter().any(|&(t, left, right)| (6_011.99..6_013.01).contains(&(10.5 + 12_000.0 * t)) && left < 0.7 && right > 0.9),
        "the profile narrows on the notched side"
    );
}

#[test]
fn an_elbow_needs_a_pointed_outer_boundary_to_pin_a_sharp_join() {
    // The two arms are identical. Only the outer quarter of the 90-degree bend changes.
    for sharp in [false, true] {
        let shape = mask(96, 96, |x, y| {
            let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
            let arms = ((8.0..24.0).contains(&x) && (8.0..72.0).contains(&y)) || ((16.0..88.0).contains(&x) && (64.0..80.0).contains(&y));
            let outer = (8.0..16.0).contains(&x) && (72.0..80.0).contains(&y);
            arms || (outer && (sharp || (x - 16.0).hypot(y - 72.0) <= 8.0))
        });
        let lines = mask_centerlines(&shape, 96, 96, 1.0, 0.0).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].sharp_corner, sharp);
    }
}

#[test]
fn a_mixed_seam_can_cancel_before_creating_either_piece() {
    let shape = mask(124, 42, |x, y| {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        ((10.0..104.0).contains(&x) && (12.0..28.0).contains(&y)) || (x - 104.0).hypot(y - 20.0) < 8.0
    });
    let mut lines = mask_centerlines(&shape, 124, 42, 1.0, 0.0).unwrap();
    assert_eq!(lines.len(), 1);
    super::follow_outline(&mut lines, &shape, 124, || false).unwrap();
    let line = lines.pop().unwrap();
    assert!(!line.sides.is_empty());
    assert_ne!(line.square_ends[0], line.square_ends[1]);
    assert!(matches!(line.clone().split_mixed(|| true), Err(crate::TraceError::Cancelled)));
    let [left, right] = line.split_mixed(|| false).unwrap().unwrap();
    assert!(left.sides.is_empty() && right.sides.is_empty());
}

#[test]
fn a_supported_square_end_is_not_discarded_when_the_other_end_is_unclassified() {
    let flat = mask(160, 100, |x, y| (10..140).contains(&x) && (42..58).contains(&y));
    let flat_lines = mask_centerlines(&flat, 160, 100, 1.0, 0.0).unwrap();
    assert_eq!(flat_lines.len(), 1, "the constant-width control makes one branch");
    assert_eq!(flat_lines[0].square_ends, [true; 2], "the straight square ends are supported");
    // Keep the left end and its straight run unchanged, then converge to a point at x = 140.
    let pointed = mask(160, 100, |x, y| {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        (10.0..140.0).contains(&x) && (y - 50.0).abs() < (8.0_f64).min((140.0 - x) * 0.25)
    });
    let result = mask_centerlines(&pointed, 160, 100, 1.0, 0.0);
    assert!(
        matches!(&result, Err(crate::TraceError::Decode(message)) if message.contains("unclassified opposite end")),
        "retain the supported end or refuse the unsupported combination: {result:?}"
    );
}

#[test]
fn a_flat_ended_taper_keeps_both_square_caps_and_a_varying_profile() {
    let tapered = mask(160, 100, |x, y| {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        (10.0..140.0).contains(&x) && (y - 50.0).abs() < 8.0 + (x - 80.0).max(0.0) * 0.15
    });
    let lines = mask_centerlines(&tapered, 160, 100, 1.0, 0.0).unwrap();
    assert_eq!(lines.len(), 1, "uniform end styles keep the branch whole");
    let line = &lines[0];
    assert_eq!(line.square_ends, [true; 2]);
    let anchors = &line.path.subpaths[0].anchors;
    let mut ends = [(anchors.first().unwrap().p, line.widths.first().unwrap().1), (anchors.last().unwrap().p, line.widths.last().unwrap().1)];
    ends.sort_by(|(a, _), (b, _)| a.x.total_cmp(&b.x));
    let [(left, narrow), (right, wide)] = ends;
    assert!(wide > narrow * 1.5, "the endpoint profile must retain the taper");
    let (left_face, right_face) = (left.x - narrow * line.width * 0.5, right.x + wide * line.width * 0.5);
    assert!((left_face - 10.0).abs() < 2.0 && (right_face - 140.0).abs() < 2.0, "square cap extents: {left_face}, {right_face}");
}

#[test]
fn uniform_width_ends_reach_the_faces_of_a_steady_taper() {
    // The narrow end moves inward by more than its pinned straight segment.
    for flip in [false, true] {
        let tapered = mask(160, 100, |x, y| {
            let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
            let x = if flip { 160.0 - x } else { x };
            (10.0..140.0).contains(&x) && (y - 50.0).abs() < 4.0 + (x - 10.0) * 0.12
        });
        let mut lines = mask_centerlines(&tapered, 160, 100, 1.0, 0.0).unwrap();
        assert_eq!(lines.len(), 1);
        let line = &mut lines[0];
        assert_eq!(line.square_ends, [true; 2], "both flat ends are recovered");
        let before = line.path.bounds().unwrap();
        line.seat_ends_for_uniform_width();
        let after = line.path.bounds().unwrap();
        let (near, far) = if flip { (20.0, 150.0) } else { (10.0, 140.0) };
        let faces = (after.x0 - line.width * 0.5, after.x1 + line.width * 0.5);
        assert!((faces.0 - near).abs() < 2.0 && (faces.1 - far).abs() < 2.0, "flip={flip}, {before:?} to {after:?}, faces {faces:?}");
        assert!(after.y0 > 48.0 && after.y1 < 52.0, "the path stays on the bar's axis: {after:?}");
    }
}

#[test]
fn shortening_an_end_stops_before_a_turn_and_passes_collinear_anchors() {
    use craft_geom::{Point, SubPath};

    for last in [false, true] {
        let path = |points: [(f64, f64); 3]| {
            let mut points = points.map(Point::from);
            if last {
                points.reverse();
            }
            SubPath::polyline(&points, false)
        };
        let tip = |sub: &SubPath| if last { sub.anchors.last().unwrap().p } else { sub.anchors.first().unwrap().p };
        let mut elbow = path([(0.0, 0.0), (5.0, 0.0), (5.0, 40.0)]);
        super::move_end(&mut elbow, last, -12.0);
        assert_eq!(elbow.anchors.len(), 3, "the corner stays: last={last}");
        assert!(tip(&elbow).distance(Point::new(4.0, 0.0)) < 1e-9, "the end keeps its direction: {:?}", tip(&elbow));
        let mut straight = path([(0.0, 0.0), (5.0, 0.0), (40.0, 0.0)]);
        super::move_end(&mut straight, last, -12.0);
        assert_eq!(straight.anchors.len(), 2);
        assert!(tip(&straight).distance(Point::new(12.0, 0.0)) < 1e-9, "{:?}", tip(&straight));
        super::move_end(&mut straight, last, 20.0);
        assert!(tip(&straight).distance(Point::new(-8.0, 0.0)) < 1e-9, "{:?}", tip(&straight));
    }
}

#[test]
fn round_rings_do_not_acquire_source_sharp_corners() {
    for half_width in [3.0_f64, 4.0, 5.0, 6.0, 8.0] {
        let shape = mask(100, 100, |x, y| {
            let radius = (x as f64 + 0.5 - 50.0).hypot(y as f64 + 0.5 - 50.0);
            (30.0 - half_width..30.0 + half_width).contains(&radius)
        });
        let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|line| !line.sharp_corner), "a rounded source has no sharp corners: half_width={half_width}");
        for line in &lines {
            assert!(!line.path.subpaths.is_empty());
            assert!(line.path.subpaths.iter().all(|sub| sub.closed), "a rounded ring keeps its closed topology");
        }
    }
}
