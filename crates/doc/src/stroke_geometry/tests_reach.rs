//! The document's stroke bounds and clicks (`vectorcraft_doc` reach) against the geometry the
//! stroke really paints: every painted point is inside the visual bounds and hits.

use crate::{ArrowAlign, Arrowhead, Dash, LineCap, LineJoin, StrokeAlign, StrokeLayer, WidthProfile};
use craft_geom::hit::{fill_contains, stroke_contains};
use craft_geom::{FillRule, PathData};
use kurbo::{BezPath, Point, Rect, Shape};
use vectorcraft_color::{Color, Paint};

use super::outline_region;

fn paths() -> Vec<BezPath> {
    let mut curve = BezPath::new();
    curve.move_to((10.0, 60.0));
    curve.curve_to((30.0, 0.0), (70.0, 120.0), (90.0, 40.0));
    let mut zigzag = BezPath::new();
    zigzag.move_to((10.0, 20.0));
    zigzag.line_to((40.0, 70.0));
    zigzag.line_to((55.0, 15.0));
    zigzag.line_to((90.0, 60.0));
    let mut tri = BezPath::new();
    tri.move_to((10.0, 10.0));
    tri.line_to((90.0, 30.0));
    tri.line_to((10.0, 50.0));
    tri.close_path();
    vec![curve, zigzag, tri, Rect::new(20.0, 20.0, 80.0, 70.0).to_path(0.1)]
}

/// Check `st` along `bp`: the painted region's box is inside the bounds, and points of the
/// region (on a 1.5 pt grid) hit within a quarter point, as the painted outlines are flattened.
/// Variable widths are drawn straight between their offsets at the path's samples and inner
/// corners, which beside sharp corners can paint up to about a point past the exact width there.
fn check(bp: &BezPath, st: &StrokeLayer, what: &str) {
    let region = outline_region(&PathData::from_bezpath(bp), FillRule::NonZero, st).to_bezpath();
    if region.elements().is_empty() {
        return;
    }
    let painted = region.bounding_box();
    let bounds = st.bounds_on(bp, bp.bounding_box());
    assert!(bounds.inflate(0.05, 0.05).contains_rect(painted), "{what}: paints {painted:?} outside {bounds:?}");
    check_clicks(bp, st, &region, what);
}

/// Check that points of `region`, what `st` paints along `bp`, hit as [`check`] says.
fn check_clicks(bp: &BezPath, st: &StrokeLayer, region: &BezPath, what: &str) {
    let painted = region.bounding_box();
    let tol = if st.profile.is_some() { 1.0 } else { 0.25 };
    // Off the outline's own coordinates, so no sample sits level with a vertex.
    let (mut x, mut checked) = (painted.x0 + 0.371, 0);
    #[allow(clippy::while_float, reason = "1.5 pt steps across the small shapes of these tests")]
    while x <= painted.x1 {
        let mut y = painted.y0 + 0.293;
        while y <= painted.y1 {
            let p = Point::new(x, y);
            if fill_contains(region, FillRule::EvenOdd, p) {
                assert!(st.hits(bp, FillRule::NonZero, p, tol), "{what}: painted {p:?} doesn't hit");
                checked += 1;
            }
            y += 1.5;
        }
        x += 1.5;
    }
    assert!(checked > 0, "{what}: no samples");
}

#[test]
fn a_butt_capped_open_path_is_measured_where_it_paints() {
    let mut vertical = BezPath::new();
    vertical.move_to((50.0, 10.0));
    vertical.line_to((50.0, 90.0));
    let mut diagonal = BezPath::new();
    diagonal.move_to((10.0, 10.0));
    diagonal.line_to((40.0, 50.0));
    let mut arc = BezPath::new();
    arc.move_to((10.0, 50.0));
    arc.curve_to((10.0, 22.4), (32.4, 0.0), (60.0, 0.0));
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    stroke.cap = LineCap::Butt;
    for (name, bp) in [("vertical", vertical), ("diagonal", diagonal), ("arc", arc)] {
        let painted = outline_region(&PathData::from_bezpath(&bp), FillRule::NonZero, &stroke).to_bezpath().bounding_box();
        let bounds = stroke.bounds_on(&bp, bp.bounding_box());
        for (got, want) in [(bounds.x0, painted.x0), (bounds.y0, painted.y0), (bounds.x1, painted.x1), (bounds.y1, painted.y1)] {
            assert!((got - want).abs() < 0.05, "{name}: measured {bounds:?}, paints {painted:?}");
        }
    }
}

#[test]
fn beveled_corners_are_measured_where_they_paint() {
    let mut tip = BezPath::new();
    tip.move_to((0.0, 100.0));
    tip.line_to((20.0, 0.0));
    tip.line_to((40.0, 100.0));
    tip.close_path();
    let mut chevron = BezPath::new();
    chevron.move_to((0.0, 100.0));
    chevron.line_to((20.0, 0.0));
    chevron.line_to((40.0, 100.0));
    // A rectangle with no width turns back at its top and bottom.
    let flat = craft_geom::shapes::rectangle(Rect::new(3.0, 100.0, 3.0, 150.0)).to_bezpath();
    let ps = paths();
    for (name, bp) in [("tip", &tip), ("chevron", &chevron), ("zigzag", &ps[1]), ("triangle", &ps[2]), ("flat", &flat)] {
        for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
            for (join, limit) in [(LineJoin::Bevel, 10.0), (LineJoin::Miter, 1.0), (LineJoin::Miter, 2.0), (LineJoin::Miter, 10.0)] {
                let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
                (st.cap, st.join, st.miter_limit) = (cap, join, limit);
                let painted = outline_region(&PathData::from_bezpath(bp), FillRule::NonZero, &st).to_bezpath().bounding_box();
                let bounds = st.bounds_on(bp, bp.bounding_box());
                for (got, want) in [(bounds.x0, painted.x0), (bounds.y0, painted.y0), (bounds.x1, painted.x1), (bounds.y1, painted.y1)] {
                    assert!((got - want).abs() < 0.05, "{name} {cap:?} {join:?} {limit}: measured {bounds:?}, paints {painted:?}");
                }
            }
        }
    }
}

/// A closed loop of one curve has a corner where it closes. Its miter there is 5/3 times as long as
/// the stroke reaches from the path.
#[test]
fn the_corner_of_a_closed_path_of_one_curve_is_measured_where_it_paints() {
    let mut loop_ = BezPath::new();
    loop_.move_to((20.0, 60.0));
    loop_.curve_to((100.0, 0.0), (100.0, 120.0), (20.0, 60.0));
    loop_.close_path();
    let styles = [(LineJoin::Miter, 10.0), (LineJoin::Miter, 1.5), (LineJoin::Round, 10.0), (LineJoin::Bevel, 10.0)];
    for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
        for (join, limit) in styles {
            let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 6.0);
            (st.align, st.join, st.miter_limit) = (align, join, limit);
            let what = format!("{align:?} {join:?} {limit}");
            check(&loop_, &st, &what);
            let painted = outline_region(&PathData::from_bezpath(&loop_), FillRule::NonZero, &st).to_bezpath().bounding_box();
            let bounds = st.bounds_on(&loop_, loop_.bounding_box());
            assert!((bounds.x0 - painted.x0).abs() < 0.05, "{what}: measured {bounds:?}, paints {painted:?}");
        }
    }
}

/// Check that points near the corner of the loop below that `st` leaves unpainted miss, beyond the
/// click tolerance and the outlines' own.
fn check_misses(bp: &BezPath, st: &StrokeLayer, what: &str) {
    let region = outline_region(&PathData::from_bezpath(bp), FillRule::NonZero, st).to_bezpath();
    let mut missed = 0;
    for i in 0..28 {
        for j in 0..20 {
            let p = Point::new(-9.629 + 2.5 * f64::from(i), 36.293 + 2.5 * f64::from(j));
            let near = |path: &BezPath| stroke_contains(path, 0.0, 0.15, p);
            if fill_contains(&region, FillRule::EvenOdd, p) || near(&region) || near(bp) {
                continue;
            }
            assert!(!st.hits(bp, FillRule::NonZero, p, 0.1), "{what}: unpainted {p:?} hits");
            missed += 1;
        }
    }
    assert!(missed > 0, "{what}: no samples");
}

/// A loop of one curve whose profile is wider at the start than at the end: everything it paints near
/// its corner hits, where the wide end paints past the narrow one too, and nothing else does.
#[test]
fn clicks_cover_a_loop_of_one_curve_with_another_width_at_each_end() {
    let mut loop_ = BezPath::new();
    loop_.move_to((20.0, 60.0));
    loop_.curve_to((180.0, -60.0), (180.0, 180.0), (20.0, 60.0));
    loop_.close_path();
    let both = WidthProfile { points: vec![(0.0, 2.0, 2.0), (1.0, 0.1, 0.1)] };
    let one_side = WidthProfile { points: vec![(0.0, 0.0, 2.0), (1.0, 0.0, 0.6)] };
    for (name, profile) in [("both sides", both), ("one side", one_side)] {
        for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
            for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
                for weight in [24.0, 12.0, 2.0] {
                    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), weight);
                    (st.align, st.join, st.profile) = (align, join, Some(profile.clone()));
                    let what = format!("{name} {align:?} {join:?} {weight}");
                    check_misses(&loop_, &st, &what);
                    // The two outlines a click at the corner is tested against join a thinner
                    // stroke's ends in different ways, and only what both paint hits.
                    if weight == 24.0 {
                        check(&loop_, &st, &what);
                    }
                }
            }
        }
    }
}

/// Check that in `around`, on a grid of 4.3 pt, what `st` paints along `bp` hits and what it leaves
/// unpainted misses, for clicks and for short lines. The sides of a varying width run straight from
/// where they meet on the inner side of a corner, up to about 1.5 pt beside the exact width, so clicks
/// within 1.7 pt of the paint are not told.
fn check_corners(bp: &BezPath, st: &StrokeLayer, around: Rect, what: &str) {
    let region = outline_region(&PathData::from_bezpath(bp), FillRule::NonZero, st).to_bezpath();
    let near = |path: &BezPath, p: Point, by: f64| stroke_contains(path, 0.0, by, p);
    let (mut painted, mut unpainted) = (0, 0);
    let mut y = around.y0 + 0.293;
    #[allow(clippy::while_float, reason = "4.3 pt steps across the area a test gives")]
    while y < around.y1 {
        let mut x = around.x0 + 0.371;
        while x < around.x1 {
            let p = Point::new(x, y);
            let line = || st.hits_segment(bp, FillRule::NonZero, p, Point::new(x + 0.01, y));
            if fill_contains(&region, FillRule::EvenOdd, p) {
                assert!(st.hits(bp, FillRule::NonZero, p, 0.5), "{what}: painted {p:?} doesn't hit");
                assert!(near(&region, p, 0.5) || line(), "{what}: a short line at painted {p:?} doesn't hit");
                painted += 1;
            } else if !near(&region, p, 1.7) && !near(bp, p, 0.25) {
                assert!(!st.hits(bp, FillRule::NonZero, p, 0.1), "{what}: unpainted {p:?} hits");
                assert!(!line(), "{what}: a short line at unpainted {p:?} hits");
                unpainted += 1;
            }
            x += 4.3;
        }
        y += 4.3;
    }
    assert!(painted > 50 && unpainted > 50, "{what}: {painted} painted and {unpainted} unpainted samples");
}

fn polygon(points: &[(f64, f64)], closed: bool) -> BezPath {
    let mut bp = BezPath::new();
    bp.move_to(points[0]);
    for &p in &points[1..] {
        bp.line_to(p);
    }
    if closed {
        bp.close_path();
    }
    bp
}

/// Beside the corners of an open path whose stroke tapers from 20 pt a side to 2 pt, clicks hit what
/// the outline paints: at a right, an acute and an obtuse angle, along a segment too short for the
/// inner sides to meet beside it, and where a curve follows a line.
#[test]
fn clicks_beside_the_corners_of_a_tapered_path_follow_its_outline() {
    let taper = |a: f64, b: f64| WidthProfile { points: vec![(0.0, a, a), (1.0, b, b)] };
    let mut curve = BezPath::new();
    curve.move_to((0.0, 0.0));
    curve.line_to((200.0, 0.0));
    curve.curve_to((200.0, 60.0), (180.0, 120.0), (120.0, 160.0));
    for (name, bp, profile, around) in [
        ("right", polygon(&[(0.0, 0.0), (200.0, 0.0), (200.0, 200.0)], false), taper(1.0, 0.1), Rect::new(130.0, -40.0, 240.0, 190.0)),
        ("acute", polygon(&[(0.0, 0.0), (200.0, 0.0), (40.0, 120.0)], false), taper(1.0, 0.1), Rect::new(100.0, -40.0, 280.0, 100.0)),
        ("obtuse", polygon(&[(0.0, 0.0), (200.0, 0.0), (340.0, 140.0)], false), taper(1.0, 0.1), Rect::new(130.0, -40.0, 320.0, 120.0)),
        ("short", polygon(&[(0.0, 0.0), (200.0, 0.0), (200.0, 12.0), (320.0, 12.0)], false), taper(0.1, 1.0), Rect::new(130.0, -40.0, 260.0, 60.0)),
        ("line and curve", curve, taper(1.0, 0.1), Rect::new(130.0, -40.0, 240.0, 130.0)),
    ] {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 40.0);
            (st.join, st.profile) = (join, Some(profile.clone()));
            check_corners(&bp, &st, around, &format!("{name} {join:?}"));
        }
    }
}

/// Where a closed polygon's profile has another width at each end, the outline steps from one to the
/// other at the corner where the profile starts. Clicks hit what it paints there and at the other
/// corners, on either side of the path and whichever way it runs.
#[test]
fn clicks_beside_the_corners_of_a_closed_polygon_follow_its_outline() {
    let square = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
    let reversed = [(0.0, 100.0), (100.0, 100.0), (100.0, 0.0), (0.0, 0.0)];
    let triangle = [(0.0, 0.0), (200.0, -60.0), (200.0, 60.0)];
    let both = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)] };
    let right = WidthProfile { points: vec![(0.0, 0.0, 1.0), (1.0, 0.0, 0.4)] };
    let left = WidthProfile { points: vec![(0.0, 1.0, 0.0), (1.0, 0.4, 0.0)] };
    let (by_square, by_triangle) = (Rect::new(-40.0, -40.0, 140.0, 140.0), Rect::new(-60.0, -80.0, 230.0, 90.0));
    for (name, points, profile, start, around) in [
        ("square", &square[..], &both, 0.0, by_square),
        ("square, profile from its second corner", &square, &both, 0.25, by_square),
        ("reversed square", &reversed, &both, 0.0, by_square),
        ("triangle, right side", &triangle, &right, 0.0, by_triangle),
        ("triangle, left side", &triangle, &left, 0.0, by_triangle),
    ] {
        let bp = polygon(points, true);
        for (align, weight, join) in [
            (StrokeAlign::Center, 40.0, LineJoin::Miter),
            (StrokeAlign::Center, 40.0, LineJoin::Round),
            (StrokeAlign::Center, 40.0, LineJoin::Bevel),
            (StrokeAlign::Inside, 20.0, LineJoin::Miter),
            (StrokeAlign::Outside, 20.0, LineJoin::Miter),
        ] {
            // Nothing is painted on the side that has no width.
            if (name == "triangle, right side" && align == StrokeAlign::Outside) || (name == "triangle, left side" && align == StrokeAlign::Inside) {
                continue;
            }
            let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), weight);
            (st.align, st.join, st.profile, st.profile_start) = (align, join, Some(profile.clone()), start);
            check_corners(&bp, &st, around, &format!("{name} {align:?} {join:?}"));
        }
    }
}

/// A profile that is as wide all along hits where a stroke without one does.
#[test]
fn an_even_profile_hits_at_corners_like_a_stroke_without_one() {
    let bp = polygon(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true);
    let plain = StrokeLayer::new(Paint::solid(Color::BLACK), 40.0);
    let mut even = plain.clone();
    even.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    let mut hits = 0;
    for i in 0..72 {
        for j in 0..72 {
            let p = Point::new(-39.629 + 2.5 * f64::from(i), -39.707 + 2.5 * f64::from(j));
            let want = plain.hits(&bp, FillRule::NonZero, p, 0.1);
            assert_eq!(even.hits(&bp, FillRule::NonZero, p, 0.1), want, "{p:?}");
            hits += i32::from(want);
        }
    }
    assert!((1000..4000).contains(&hits), "{hits} of 5184 points hit");
}

#[test]
fn bounds_and_clicks_cover_what_every_stroke_paints() {
    let profiles = [None, Some(WidthProfile::lens()), Some(WidthProfile { points: vec![(0.0, 2.0, 0.5), (0.6, 0.8, 1.6), (1.0, 1.2, 0.3)] })];
    for (pi, bp) in paths().iter().enumerate() {
        for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
            for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
                for (join, limit) in [(LineJoin::Miter, 10.0), (LineJoin::Miter, 2.0), (LineJoin::Round, 10.0), (LineJoin::Bevel, 10.0)] {
                    for (fi, profile) in profiles.iter().enumerate() {
                        for dash in [None, Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false })] {
                            let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 6.0);
                            (st.align, st.cap, st.join, st.miter_limit, st.profile, st.dash) =
                                (align, cap, join, limit, profile.clone(), dash.clone());
                            check(bp, &st, &format!("path {pi} {align:?} {cap:?} {join:?} {limit} profile {fi} dashed {}", dash.is_some()));
                        }
                    }
                }
            }
        }
    }
}

/// Custom heads: one wholly behind its tip, and a long one reaching as far in front of its tip as
/// behind it (its tip sits halfway along it past the end point with Extend).
fn custom_heads() -> Vec<Arrowhead> {
    use craft_geom::{Point as P, SubPath};
    let head = |name: &str, pts: &[(f64, f64)]| {
        let pts: Vec<P> = pts.iter().map(|&(x, y)| P::new(x, y)).collect();
        let path = PathData::single(SubPath::polyline(&pts, true));
        Arrowhead::Custom(std::sync::Arc::new(crate::CustomArrowhead::new(name.into(), path)))
    };
    vec![head("Wedge", &[(0.0, 0.0), (3.0, 2.0), (3.0, -1.0)]), head("Spindle", &[(-10.0, 0.0), (0.0, 2.0), (10.0, 0.0), (0.0, -2.0)])]
}

/// Paths with a subpath that never leaves its first point, which a round or projecting cap draws
/// as a dot at (140, 130): a closed lone anchor, a line to the same point, open and closed, and a
/// curve with every handle on the point, alone and after a closed triangle.
fn dot_paths() -> Vec<BezPath> {
    let at = Point::new(140.0, 130.0);
    let mut lone = BezPath::new();
    lone.move_to(at);
    lone.close_path();
    let mut line = BezPath::new();
    line.move_to(at);
    line.line_to(at);
    let mut closed_line = line.clone();
    closed_line.close_path();
    let mut curve = BezPath::new();
    curve.move_to(at);
    curve.curve_to(at, at, at);
    curve.close_path();
    let mut beside = paths()[2].clone();
    beside.extend(lone.iter());
    vec![lone, line, closed_line, curve, beside]
}

/// A click on the dot a round or projecting cap draws for a subpath that never leaves its first
/// point hits the path, and where no dot is drawn (butt caps, dashes, width profiles, an inside
/// stroke of a closed subpath) a click beside the point misses.
#[test]
fn clicks_hit_the_dot_a_cap_draws_for_a_subpath_with_no_length() {
    let beside = Point::new(142.0, 130.0);
    let mut painted = 0;
    for (pi, bp) in dot_paths().iter().enumerate() {
        for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
            for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
                for profile in [None, Some(WidthProfile::lens())] {
                    for dash in [None, Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false })] {
                        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 6.0);
                        (st.align, st.cap, st.profile, st.dash) = (align, cap, profile.clone(), dash.clone());
                        let what = format!("path {pi} {align:?} {cap:?} profile {} dashed {}", profile.is_some(), dash.is_some());
                        let region = outline_region(&PathData::from_bezpath(bp), FillRule::NonZero, &st).to_bezpath();
                        if !fill_contains(&region, FillRule::EvenOdd, beside) {
                            assert!(!st.hits(bp, FillRule::NonZero, beside, 0.25), "{what}: a click beside the point hits, where no dot is drawn");
                            continue;
                        }
                        painted += 1;
                        check_clicks(bp, &st, &region, &what);
                    }
                }
            }
        }
    }
    assert_eq!(painted, 22, "dots drawn");
}

#[test]
fn bounds_and_clicks_cover_every_arrowhead() {
    let bp = &paths()[0];
    for kind in Arrowhead::ALL.into_iter().chain(custom_heads()) {
        for align in [ArrowAlign::Extend, ArrowAlign::Tip] {
            for (scale, cap) in [(50.0, LineCap::Round), (100.0, LineCap::Butt), (300.0, LineCap::Square)] {
                let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
                (st.start_arrow, st.end_arrow, st.arrow_align, st.arrow_scale, st.cap) =
                    (Some(kind.clone()), Some(kind.clone()), align, (scale, scale), cap);
                check(bp, &st, &format!("{kind:?} {align:?} {scale}%"));
            }
        }
    }
}
