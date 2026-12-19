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
