//! The profile of a stroke that follows its outline, and the mask the outline is measured on.

use craft_geom::kurbo::{BezPath, ParamCurveNearest};
use craft_geom::{FillRule, PathData, Point};

use super::{GREEDY_PROFILE_ROUNDS, mask, sparse_profile, sparse_profile_with_rounds};

#[test]
fn a_sparse_profile_keeps_steps_and_drops_points_its_curve_passes() {
    let taper: Vec<_> = (0..=100).map(|i| (f64::from(i) / 100.0, 1.0 + f64::from(i) / 100.0, 1.0)).collect();
    assert_eq!(sparse_profile(&taper, 0.01).unwrap().points, [taper[0], taper[100]]);
    let step: Vec<_> = (0..=10).map(|i| (f64::from(i) / 20.0, 1.0, 1.0)).chain((10..=20).map(|i| (f64::from(i) / 20.0, 2.0, 1.0))).collect();
    let profile = sparse_profile(&step, 0.01).unwrap();
    assert_eq!(profile.points, [(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 2.0, 1.0), (1.0, 2.0, 1.0)]);
    // Each side of a step too small to keep is still held to the slack.
    let small_step = [(0.0, 1.0, 1.0), (0.5, 1.9, 1.0), (0.5, 2.8, 1.0), (1.0, 1.0, 1.0)];
    let profile = sparse_profile(&small_step, 1.0).unwrap();
    let left = profile.at(0.5).0;
    for measured in [1.9, 2.8] {
        assert!((left - measured).abs() <= 1.0, "{:?}", profile.points);
    }
}

#[test]
fn a_sparse_profile_keeps_narrow_widths_between_zero_ends() {
    let sides = [(0.0, 0.0, 0.0), (0.25, 0.25, 0.4), (0.5, 0.25, 0.4), (0.75, 0.25, 0.4), (1.0, 0.0, 0.0)];
    let (left, right) = sparse_profile(&sides, 1.0).unwrap().at(0.5);
    assert!(left > 0.0 && right > 0.0);
}

#[test]
fn a_sparse_profile_keeps_steps_between_narrow_widths() {
    let sides = [(0.0, 0.1, 0.1), (0.5, 0.1, 0.1), (0.5, 0.4, 0.1), (1.0, 0.4, 0.1)];
    assert_eq!(sparse_profile(&sides, 1.0).unwrap().points, sides);
}

#[test]
fn repeated_width_changes_fit_in_bounded_rounds() {
    let mut sides: Vec<_> = (0..=256).map(|i| (f64::from(i) / 256.0, f64::from(i % 2), 1.0)).collect();
    sides.last_mut().unwrap().2 = 1.125;
    let (profile, rounds) = sparse_profile_with_rounds(&sides, 0.25).unwrap();
    assert!(rounds > GREEDY_PROFILE_ROUNDS);
    let halving_rounds = (sides.len() - 1).next_power_of_two().ilog2() as usize;
    assert!(rounds <= GREEDY_PROFILE_ROUNDS + halving_rounds + 1, "{rounds} rounds");
    for (t, left, right) in sides {
        let (a, b) = profile.at(t);
        assert!((left - a).abs().max((right - b).abs()) <= 0.25);
    }
}

fn path(d: &str) -> PathData {
    PathData::from_bezpath(&BezPath::from_svg(d).unwrap())
}

#[test]
fn the_mask_follows_quadratic_curves_stored_as_cubics() {
    // A square of 40 with one corner cut by the parabola sqrt(x / 40) + sqrt(y / 40) = 1.
    let corner = path("M40,0 Q0,0 0,40 L40,40 Z");
    let (width, height) = (82, 82);
    let mask = mask::sample(&corner, FillRule::EvenOdd, Point::new(-0.5, -0.5), 0.5, (width, height), &mut mask::Work::default()).unwrap();
    for y in 1..80 {
        for x in 1..80 {
            let at = |cell: usize| (cell as f64 - 0.5) * 0.5 / 40.0;
            let from_curve = at(x).sqrt() + at(y).sqrt() - 1.0;
            if from_curve.abs() > 0.02 {
                assert_eq!(mask[y * width + x], from_curve > 0.0, "cell ({x}, {y})");
            }
        }
    }
}

#[test]
fn the_mask_reorders_edges_that_cross_between_rows() {
    let outline = BezPath::from_svg("M2,2 L22,22 L2,22 L22,2 Z").unwrap();
    let bow_tie = PathData::from_bezpath(&outline);
    let (width, height) = (24, 24);
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let cells = mask::sample(&bow_tie, rule, Point::ORIGIN, 1.0, (width, height), &mut mask::Work::default()).unwrap();
        for (y, row) in cells.chunks_exact(width).enumerate() {
            for (x, &inside) in row.iter().enumerate() {
                let p = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                if outline.segments().any(|edge| edge.nearest(p, 1e-3).distance_sq <= 0.25 * 0.25) {
                    continue;
                }
                assert_eq!(inside, craft_geom::hit::fill_contains(&outline, rule, p), "cell ({x}, {y})");
            }
        }
    }
}

#[test]
fn the_mask_applies_the_fill_rule_and_refuses_a_contour_between_samples() {
    let squares = path("M0,0 L10,0 L10,10 L0,10 Z M3,3 L7,3 L7,7 L3,7 Z");
    let at = |rule| {
        let mask = mask::sample(&squares, rule, Point::ORIGIN, 1.0, (10, 10), &mut mask::Work::default()).unwrap();
        (mask[5 * 10 + 1], mask[5 * 10 + 5], mask.iter().filter(|on| **on).count())
    };
    assert_eq!(at(FillRule::NonZero), (true, true, 100));
    assert_eq!(at(FillRule::EvenOdd), (true, false, 84));
    let speck = path("M0,0 L10,0 L10,10 L0,10 Z M3.1,3.1 L3.2,3.1 L3.2,3.2 L3.1,3.2 Z");
    let error = mask::sample(&speck, FillRule::NonZero, Point::ORIGIN, 1.0, (10, 10), &mut mask::Work::default()).unwrap_err().to_string();
    assert!(error.contains("no interior samples"), "{error}");
}

#[test]
fn sampling_work_does_not_grow_with_anchors_a_row_does_not_cross() {
    let work = |anchors: usize| {
        let top: String = (0..=anchors).map(|i| format!("L{},0 ", 100.0 * i as f64 / anchors as f64)).collect();
        let mut work = mask::Work::default();
        mask::sample(&path(&format!("M0,0 {top} L100,100 L0,100 Z")), FillRule::NonZero, Point::ORIGIN, 1.0, (100, 100), &mut work).unwrap();
        work.crossings
    };
    assert_eq!(work(1), 200, "each row crosses the left and the right edge");
    assert_eq!(work(500), 200);
}

#[test]
fn crossings_past_the_command_limit_are_refused() {
    let square = path("M0,0 L10,0 L10,10 L0,10 Z");
    let mut work = mask::Work { crossings: mask::MAX_CROSSINGS - 19, ..mask::Work::default() };
    let error = mask::sample(&square, FillRule::NonZero, Point::ORIGIN, 1.0, (10, 10), &mut work).unwrap_err().to_string();
    assert!(error.contains("work limit exceeded; raise tolerance"), "{error}");
    assert_eq!(work.crossings, mask::MAX_CROSSINGS + 1, "the work stops at the edge that passes the limit");
}

#[test]
fn a_closed_triangle_counts_three_pieces() {
    let triangle = path("M0,0 L10,0 L0,10 Z");
    let mut work = mask::Work::default();
    mask::sample(&triangle, FillRule::NonZero, Point::ORIGIN, 1.0, (10, 10), &mut work).unwrap();
    assert_eq!(work.pieces, 3);
}

#[test]
fn a_curve_stops_counting_pieces_at_the_command_limit() {
    let outline = path("M0,0 C0,10 10,10 10,0 Z");
    let mut work = mask::Work { pieces: mask::MAX_PIECES - 1, ..mask::Work::default() };
    let error = mask::sample(&outline, FillRule::NonZero, Point::ORIGIN, 1.0, (10, 10), &mut work).unwrap_err().to_string();
    assert!(error.contains("work limit exceeded"), "{error}");
    assert_eq!(work.pieces, mask::MAX_PIECES + 1);
}

#[test]
fn pieces_between_rows_count_toward_the_command_limit() {
    let square = path("M0,0.25 L10,0.25 L10,10 L0,10 Z");
    let sample = |work: &mut mask::Work| mask::sample(&square, FillRule::NonZero, Point::ORIGIN, 1.0, (10, 10), work);
    let mut square_work = mask::Work::default();
    sample(&mut square_work).unwrap();

    let mut work = mask::Work { pieces: mask::MAX_PIECES - square_work.pieces, ..mask::Work::default() };
    sample(&mut work).unwrap();
    assert_eq!(work.pieces, mask::MAX_PIECES);
    let error = sample(&mut work).unwrap_err().to_string();
    assert!(error.contains("work limit exceeded; raise tolerance"), "{error}");
    assert_eq!(work.pieces, mask::MAX_PIECES + 1);
    assert_eq!(work.crossings, square_work.crossings, "the first piece crosses no rows");
}
