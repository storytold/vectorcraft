//! Strokes that follow the source outline, and the mask they are measured on.

use super::{COMMAND, GREEDY_PROFILE_ROUNDS, mask, sparse_profile, sparse_profile_with_rounds};
use crate::Session;
use craft_geom::kurbo::{BezPath, ParamCurve, ParamCurveDeriv, ParamCurveNearest};
use craft_geom::{FillRule, PathData, Point};
use serde_json::json;
use vectorcraft_doc::NodeId;

/// Wide heavy letters 100 pt tall, with strokes of about 28 pt.
const S: &str = "M120,0 L38,0 Q0,0 0,32 Q0,62 38,62 L84,62 Q92,62 92,68 Q92,74 84,74 L2,74 L2,100 L84,100 Q122,100 122,68 \
                 Q122,38 84,38 L38,38 Q30,38 30,32 Q30,26 38,26 L120,26 Z";
const A: &str = "M0,100 L50,12 Q58,0 72,0 Q86,0 94,12 L144,100 L110,100 L101,83 L43,83 L34,100 Z M56,59 L88,59 L72,31 Z";
const P: &str = "M0,100 L0,0 L85,0 Q130,0 130,36 Q130,72 85,72 L30,72 L30,100 Z M30,27 L30,46 L82,46 Q100,46 100,36 Q100,27 82,27 Z";
const E: &str = "M120,0 L40,0 Q0,0 0,40 L0,60 Q0,100 40,100 L120,100 L120,74 L42,74 Q32,74 31,63 L112,63 L112,38 L31,38 \
                 Q32,26 42,26 L120,26 Z";

type Regions = Vec<(BezPath, FillRule)>;

fn draw(s: &mut Session, d: &str) -> u64 {
    s.execute("path.create", &json!({"d":d})).unwrap()["id"].as_u64().unwrap()
}

fn regions(s: &Session, ids: &serde_json::Value) -> Regions {
    let doc = &s.doc().unwrap().doc;
    ids.as_array().unwrap().iter().flat_map(|id| doc.node(NodeId(id.as_u64().unwrap())).unwrap().clip_shapes(None)).collect()
}

/// The regions in straight pieces: the winding of a quadratic curve stored as a cubic can be wrong near the curve.
fn flat(regions: &Regions) -> Regions {
    let flatten = |path: &BezPath| {
        let mut out = BezPath::new();
        craft_geom::kurbo::flatten(path.elements().iter().copied(), 1e-3, |el| out.push(el));
        out
    };
    regions.iter().map(|(path, rule)| (flatten(path), *rule)).collect()
}

fn painted(regions: &Regions, p: Point) -> bool {
    regions.iter().any(|(path, rule)| craft_geom::hit::fill_contains(path, *rule, p))
}

/// Probes `by` to each side of the source outline that `ink` paints otherwise than the source does.
fn strays(source: &Regions, ink: &Regions, by: f64) -> Vec<Point> {
    let mut strays = vec![];
    let mut probes = 0;
    let segments: Vec<_> = source.iter().flat_map(|(path, _)| path.segments()).collect();
    let (source, ink) = (flat(source), flat(ink));
    for segment in segments.iter().map(|s| s.to_cubic()) {
        for k in 0..12 {
            let u = (f64::from(k) + 0.5) / 12.0;
            let along = segment.deriv().eval(u).to_vec2().normalize();
            for side in [by, -by] {
                let p = segment.eval(u) + craft_geom::kurbo::Vec2::new(-along.y, along.x) * side;
                // Near a corner the probe can lie closer to the next edge than `by`.
                if segments.iter().any(|s| s.nearest(p, 1e-3).distance_sq < (0.9 * by).powi(2)) {
                    continue;
                }
                probes += 1;
                if painted(&ink, p) != painted(&source, p) {
                    strays.push(p);
                }
            }
        }
    }
    assert!(probes > 20, "the outline is probed");
    strays
}

fn variable_width_ink(d: &str, tolerance: f64) -> (Regions, Regions) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = draw(&mut s, d);
    let source = regions(&s, &json!([id]));
    s.execute(COMMAND, &json!({"ids":[id],"tolerance":tolerance,"minimumBranchLength":2,"variableWidth":true})).unwrap();
    let expanded = s.execute("object.expand", &json!({"object":false,"fill":false,"stroke":true,"trimInnerStrokeLobes":false})).unwrap();
    let ink = regions(&s, &expanded["ids"]);
    (source, ink)
}

#[test]
fn variable_width_strokes_of_heavy_letters_stay_within_the_tolerance_of_their_outlines() {
    for (name, d) in [("S", S), ("A", A), ("P", P), ("E", E)] {
        let (source, ink) = variable_width_ink(d, 0.5);
        let strays = strays(&source, &ink, 0.5);
        assert!(strays.is_empty(), "{name} departs from its outline at {strays:?}");
    }
}

#[test]
fn slanted_tapered_and_pointed_ends_run_on_to_the_outline() {
    for (name, d) in [("slanted", "M0,0 L90,0 L110,24 L20,24 Z"), ("tapered", "M0,20 L100,0 L100,50 L0,30 Z"), ("pointed", "M0,0 L100,20 L0,40 Z")] {
        let (source, ink) = variable_width_ink(d, 0.5);
        let strays = strays(&source, &ink, 0.6);
        assert!(strays.is_empty(), "the {name} shape departs from its outline at {strays:?}");
    }
}

#[test]
fn a_profile_keeps_few_points_of_a_heavy_letter() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = draw(&mut s, S);
    let out = s.execute(COMMAND, &json!({"ids":[id],"variableWidth":true})).unwrap();
    assert_eq!(out["count"], 1);
    let node = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    let points = &node.appearance.stroke().unwrap().profile.as_ref().unwrap().points;
    assert!(points.iter().any(|p| (p.1 - p.2).abs() > 0.2), "a bend is wider on its outside");
    assert!(points.len() < 100, "{} points for a measured line of more than 1,000", points.len());
}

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
fn a_one_cell_thick_rectangle_keeps_width_in_the_middle() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = draw(&mut s, "M20,20 H100 V20.25 H20 Z");
    let out = s.execute(COMMAND, &json!({"ids":[id],"tolerance":0.5,"variableWidth":true})).unwrap();
    assert_eq!(out["count"], 1);
    let node = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    let stroke = node.appearance.stroke().unwrap();
    let (left, right) = stroke.profile.as_ref().unwrap().at(0.5);
    assert!((left + right) * stroke.width > 0.0);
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
