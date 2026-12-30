use std::borrow::Cow;

use crate::{ArrowAlign, Arrowhead, Dash, LineCap, StrokeLayer, WidthProfile};
use craft_geom::FillRule;
use kurbo::{BezPath, Line, ParamCurve, PathEl, Point, Rect, Shape, Vec2};
use vectorcraft_color::{Color, Paint};

use super::*;

#[test]
fn the_last_nonempty_subpath_decides_whether_paths_end_closed() {
    use craft_geom::{PathData, SubPath, shapes};

    let closed = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let empty = PathData::single(SubPath::new(vec![], false));
    let open = shapes::line(Point::new(0.0, 0.0), Point::new(10.0, 0.0));
    assert!(ends_closed([&closed, &empty].into_iter()));
    assert!(!ends_closed([&closed, &open].into_iter()));
    assert!(!ends_closed(std::iter::empty()));
}

/// A captured trimming setting takes precedence and is restored across nested scopes.
#[test]
fn scoped_trimming_overrides_the_process_setting() {
    let process = trims_inner_lobes();
    with_trim_inner_lobes(!process, || {
        assert_eq!(trims_inner_lobes(), !process);
        with_trim_inner_lobes(process, || assert_eq!(trims_inner_lobes(), process));
        assert_eq!(trims_inner_lobes(), !process);
    });
    assert_eq!(trims_inner_lobes(), process);
}

/// Turns, mirrors and even scales keep a pen round; a stretch or a slant doesn't.
#[test]
fn a_placement_scales_a_stroke_evenly_or_not_at_all() {
    use kurbo::Affine;
    let turned = Affine::translate((7.0, -2.0)) * Affine::rotate(0.4) * Affine::scale_non_uniform(-3.0, 3.0);
    assert!(placed_width_scale(turned).is_some_and(|k| (k - 3.0).abs() < 1e-9));
    for uneven in [Affine::scale_non_uniform(4.0, 1.0), Affine::skew(0.5, 0.0), Affine::scale(0.0), Affine::scale(f64::NAN)] {
        assert_eq!(placed_width_scale(uneven), None, "{uneven:?}");
    }
}

/// The inner lobe of a tight turn counts where it shows on the page, however small it is in the art
/// that a placement enlarges.
#[test]
fn a_lobe_is_looked_for_at_the_size_a_placement_draws() {
    let path = kurbo::Affine::scale(1e-4) * tight_hit_arc();
    let st = stroke(150.0 * 1e-4, |_| {});
    with_trim_inner_lobes(true, || {
        assert!(!is_plain_along_placed(&path, &st, kurbo::Affine::scale(1e4)));
        assert!(is_plain_along_placed(&line(0.0, 60.0), &st, kurbo::Affine::scale(1e4)));
    });
}

/// A stroke so small that its outlines at the usual tolerance are only roughly round is round on
/// the page that a placement draws it on 500 times as large.
#[test]
fn the_outline_of_an_enlarged_stroke_is_as_close_as_any_on_the_page() {
    let placed = kurbo::Affine::scale(500.0);
    let circle = kurbo::Circle::new((0.0, 0.0), 0.02).to_path(1e-6);
    let st = stroke(0.01, |st| st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }));
    let region = outline_region_placed(&craft_geom::PathData::from_bezpath(&circle), FillRule::NonZero, &st, placed).to_bezpath();
    let WrittenShape::Fill(written) = for_writer_placed(&circle, FillRule::NonZero, &st, placed).shape else { panic!("an outline") };
    let contour = contour_region_placed(&craft_geom::PathData::from_bezpath(&circle), FillRule::NonZero, &st, placed).unwrap().to_bezpath();
    for (name, outline) in [("region", &region), ("writer", &written[0]), ("contour", &contour)] {
        let (mut inner, mut outer) = (0, 0);
        for seg in outline.segments() {
            for i in 0..8 {
                let r = (placed * seg.eval(f64::from(i) / 8.0)).to_vec2().hypot();
                let (edge, count) = if r < 10.0 { (7.5, &mut inner) } else { (12.5, &mut outer) };
                assert!((r - edge).abs() < 0.1, "{name}: {r} pt from the middle");
                *count += 1;
            }
        }
        assert!(inner > 0 && outer > 0, "{name}: {inner} and {outer} points");
    }
}

/// Dashes too short to draw leave a line solid, also where a placement enlarges them to 1 pt.
#[test]
fn dashes_too_short_to_draw_stay_solid_when_enlarged() {
    let outlined = |entry: Option<f64>| {
        let st = stroke(1e-5, |st| {
            st.dash = entry.map(|v| Dash { pattern: vec![v, v], offset: 0.0, align_corners: false });
            st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        });
        let WrittenShape::Fill(fills) = for_writer_placed(&line(0.0, 9.5e-5), FillRule::NonZero, &st, kurbo::Affine::scale(1e6)).shape else {
            panic!("an outline")
        };
        fills
    };
    let solid = outlined(None);
    assert_eq!(outlined(Some(1e-6)), solid);
    assert_ne!(outlined(Some(1e-5)), solid);
}

/// An arrowhead on a hairline has the least weight a head is drawn at, which a placement enlarges
/// with the rest of the stroke.
#[test]
fn an_arrowhead_at_the_least_weight_is_enlarged_with_its_stroke() {
    let st =
        stroke(0.05, |st| (st.start_arrow, st.end_arrow, st.arrow_scale) = (Some(Arrowhead::Triangle), Some(Arrowhead::Triangle), (100.0, 1000.0)));
    let bounds = |shape: WrittenShape| {
        let WrittenShape::Fill(fills) = shape else { panic!("an outline") };
        fills.iter().map(Shape::bounding_box).reduce(|a, b| a.union(b)).unwrap()
    };
    let plain = bounds(for_writer(&line(0.0, 60.0), FillRule::NonZero, &st).shape);
    let placed = bounds(for_writer_placed(&line(0.0, 60.0), FillRule::NonZero, &st, kurbo::Affine::scale(100.0)).shape);
    let off = [plain.x0 - placed.x0, plain.y0 - placed.y0, plain.x1 - placed.x1, plain.y1 - placed.y1];
    assert!(plain.height() > 0.5 && off.iter().all(|d| d.abs() < 0.01), "{plain:?}, {placed:?}");
}

/// Nested scopes start with a clean report and pass their fallbacks to their parent.
#[test]
fn scoped_lobe_fallback_passes_on_nested_reports() {
    let (_, outer) = with_lobe_fallback(|| {
        assert_eq!(with_lobe_fallback(note_lobe_fallback), ((), true));
        assert_eq!(with_lobe_fallback(|| 7), (7, false));
    });
    assert!(outer);
    let (_, unwound_report) = with_lobe_fallback(|| {
        let unwound = std::panic::catch_unwind(|| {
            with_lobe_fallback(|| {
                note_lobe_fallback();
                std::panic::resume_unwind(Box::new(()));
            });
        });
        assert!(unwound.is_err());
    });
    assert!(unwound_report);
    assert_eq!(with_lobe_fallback(|| ()), ((), false));
}

#[test]
fn bounds_probes_do_not_report_outline_fallbacks_to_output() {
    let (_, reported) = with_lobe_fallback(|| {
        without_lobe_fallback(|| {
            assert!(with_lobe_fallback(note_lobe_fallback).1);
            note_lobe_fallback();
        });
    });
    assert!(!reported);
    let (_, reported) = with_lobe_fallback(|| {
        note_lobe_fallback();
        assert!(std::panic::catch_unwind(|| without_lobe_fallback(|| panic!("probe failed"))).is_err());
    });
    assert!(reported, "a failed probe preserves an earlier output warning");
    assert!(
        with_lobe_fallback(|| {
            without_lobe_fallback(|| ());
            note_lobe_fallback();
        })
        .1,
        "reporting resumes after the probe"
    );
}

/// A cache key follows a scoped change and returns to its previous value afterward.
#[test]
fn trim_key_follows_the_scoped_setting() {
    let before = trim_key();
    with_trim_inner_lobes(!trims_inner_lobes(), || assert_ne!(trim_key(), before));
    assert_eq!(trim_key(), before);
    {
        let _single = crate::blend::SingleStrokes::set(true);
        assert_ne!(trim_key(), before, "blends draw differently with single strokes");
    }
    assert_eq!(trim_key(), before);
}

/// The thin-stroke check rules out a gentle curve and keeps a tight arc for exact checking.
#[test]
fn curvature_bound_keeps_the_tight_arc() {
    let mut gentle = BezPath::new();
    gentle.move_to((0.0, 0.0));
    gentle.quad_to((1.0, 0.1), (2.0, 0.0));
    let mut tight = BezPath::new();
    tight.move_to((0.1, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (0.1, 0.1), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(0.001, |a, b, c| tight.curve_to(a, b, c));
    let st = stroke(0.3, |_| {});
    assert!(!may_have_inner_lobe(&gentle, &st, st.width));
    assert!(may_have_inner_lobe(&tight, &st, st.width));
}

#[test]
fn trimming_keeps_fine_constant_width_fitting_on_a_shallow_cubic() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.curve_to((0.1, 0.0), (50.0, 0.008), (100.0, 0.0));
    let style = kurbo::Stroke::new(0.02);
    let tol = 0.0001;
    let full = expand(&path, &style, tol);
    let (trimmed, found) = expand::expand_lobes(&path, &style, tol, true);
    assert!(!found);
    assert!(full.bounding_box().y1 > style.width / 2.0 + 10.0 * tol);
    assert!((trimmed.bounding_box().y1 - full.bounding_box().y1).abs() <= tol);
}

/// The lobe check on a gentle curve skips construction of its dense dashes.
#[test]
fn a_gentle_curve_skips_dense_dash_construction() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.quad_to((100.0, 10.0), (200.0, 0.0));
    let st = stroke(30.0, |st| {
        st.dash = Some(Dash { pattern: vec![0.05, 0.05], offset: 0.0, align_corners: false });
    });
    with_trim_inner_lobes(true, || {
        let before = dash::DASH_BUILDS.with(Cell::get);
        assert!(!has_inner_lobe(&path, &st, st.width, OUTLINE_TOL));
        assert_eq!(dash::DASH_BUILDS.with(Cell::get), before);
    });
}

/// Consecutive crossing probes share one set of outlines, including for a width profile.
#[test]
fn crossing_probes_reuse_the_stroke_outlines() {
    let mut path = BezPath::new();
    path.move_to((30.0, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    let builds = || outline::HIT_OUTLINE_BUILDS.with(Cell::get);
    let profile = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
    with_trim_inner_lobes(true, || {
        for profile in [None, Some(profile)] {
            let st = stroke(150.0, |st| st.profile = profile);
            let before = builds();
            for x in [13.0, 14.0, 15.0] {
                let probe = Line::new((x, -15.0), (x, -13.0));
                assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), Some(false));
            }
            assert_eq!(builds() - before, 1);
        }
    });
}

/// A three-quarter arc small enough for the 150 pt test strokes to have an inner lobe.
fn tight_hit_arc() -> BezPath {
    let mut path = BezPath::new();
    path.move_to((30.0, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    path
}

/// A line that starts in a removed lobe of an inside stroke leaves the fill at (16, -14), where the line
/// that closes the arc's fill crosses it. Far away it runs just below a square, along the square's edge.
/// The stroke paints beside that edge, so the untrimmed tester decides. Below a square 1 pt higher the line
/// is outside the fill, and only the lobe is on the stroke's side.
#[test]
fn a_long_probe_from_a_lobe_finds_the_stroke_beside_a_far_edge() {
    let st = stroke(75.0, |st| st.align = crate::StrokeAlign::Inside);
    let probe = Line::new((14.0, -14.0), (3000.0, -14.0));
    with_trim_inner_lobes(true, || {
        for (gap, expected) in [(0.5 * PROBE_TOL, None), (1.0, Some(false))] {
            let mut path = tight_hit_arc();
            let bottom = -14.0 - gap;
            path.extend(Rect::new(500.0, bottom - 400.0, 900.0, bottom).to_path(0.1));
            assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), expected, "{gap} pt below the square");
        }
    });
}

/// A perpendicular probe from the removed lobe counts only within endpoint tolerance of the far edge.
#[test]
fn a_probe_from_a_lobe_that_ends_on_a_far_edge_touches_the_stroke() {
    let st = stroke(75.0, |st| st.align = crate::StrokeAlign::Inside);
    let mut path = tight_hit_arc();
    path.extend(Rect::new(200.0, -214.0, 600.0, 186.0).to_path(0.1));
    with_trim_inner_lobes(true, || {
        for (end, expected) in [(200.0 - 0.5 * PROBE_TOL, None), (199.0, Some(false))] {
            let probe = Line::new((14.0, -14.0), (end, -14.0));
            assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), expected, "to x = {end}");
        }
    });
}

/// A probe inside the removed lobe misses the stroke however short it is, even shorter than the distance within
/// which places along a probe count as one.
#[test]
fn a_very_short_probe_in_a_lobe_misses_the_stroke() {
    let st = stroke(75.0, |st| st.align = crate::StrokeAlign::Inside);
    let mut path = tight_hit_arc();
    path.extend(Rect::new(1200.0, -214.0, 1600.0, 186.0).to_path(0.1));
    with_trim_inner_lobes(true, || {
        for length in [1.0, 1e-8, 1e-10] {
            let probe = Line::new((14.0, -14.0), (14.0 + length, -14.0));
            assert_eq!(probe_on_side(probe, &path, FillRule::NonZero, true), (vec![probe], vec![]), "{length} pt long");
            assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), Some(false), "{length} pt long");
        }
    });
}

/// A probe can touch the stroke at a single point between its ends.
#[test]
fn a_probe_from_a_lobe_touches_a_far_corner_between_its_ends() {
    let st = stroke(75.0, |st| st.align = crate::StrokeAlign::Inside);
    let probe = Line::new((14.0, -14.0), (3000.0, -14.0));
    with_trim_inner_lobes(true, || {
        for (shift, expected) in [(0.0, None), (-1.0, Some(false))] {
            let mut path = tight_hit_arc();
            path.move_to((500.0, -14.0 + shift));
            path.line_to((700.0, -214.0 + shift));
            path.line_to((500.0, -414.0 + shift));
            path.line_to((300.0, -214.0 + shift));
            path.close_path();
            assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), expected, "diamond y offset {shift}");
        }
    });
}

/// An open line's two fill edges enclose nothing.
#[test]
fn a_probe_from_a_lobe_that_ends_near_an_open_line_misses_the_stroke() {
    let st = stroke(75.0, |st| st.align = crate::StrokeAlign::Inside);
    let mut path = tight_hit_arc();
    path.move_to((200.0, -214.0));
    path.line_to((200.0, 186.0));
    path.extend(Rect::new(1200.0, -214.0, 1600.0, 186.0).to_path(0.1));
    let probe = Line::new((14.0, -14.0), (200.0 - 0.5 * PROBE_TOL, -14.0));
    with_trim_inner_lobes(true, || {
        assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), Some(false));
    });
}

/// A separate open stroke paints where the probe ends on an implicit fill edge.
#[test]
fn a_probe_endpoint_on_an_implicit_fill_edge_touches_the_stroke() {
    let st = stroke(75.0, |st| st.align = crate::StrokeAlign::Inside);
    let mut path = tight_hit_arc();
    path.move_to((500.0, -214.0));
    path.line_to((900.0, -214.0));
    path.line_to((900.0, 186.0));
    path.line_to((500.0, 186.0));
    path.move_to((510.0, -114.0));
    path.line_to((510.0, 86.0));
    path.extend(Rect::new(1200.0, -214.0, 1600.0, 186.0).to_path(0.1));

    with_trim_inner_lobes(true, || {
        for (end, expected) in [(500.0, None), (499.0, Some(false))] {
            let probe = Line::new((14.0, -14.0), (end, -14.0));
            assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, probe), expected, "to x = {end}");
        }
    });
}

/// An implicit fill edge splits the part of a profiled miter that an outside stroke paints.
#[test]
fn an_implicit_fill_edge_splits_a_profiled_corner_probe() {
    let st = stroke(10.0, |st| {
        st.align = crate::StrokeAlign::Outside;
        st.join = LineJoin::Miter;
        st.miter_limit = 4.0;
        st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    });
    let mut path = BezPath::new();
    path.move_to((-3.0, -20.0));
    path.line_to((20.0, -20.0));
    path.line_to((20.0, 20.0));
    path.line_to((-3.0, 20.0));
    path.extend(square(100.0));

    let corner = Corner::Joint {
        segs: [PathSeg::Line(Line::new((0.0, 100.0), (0.0, 0.0))), PathSeg::Line(Line::new((0.0, 0.0), (100.0, 0.0)))],
        at: [(1.0, 400.0); 2],
        closed: true,
    };
    let probe = Line::new((-4.0, -5.0), (-1.0, -5.0));
    let side = Some((&path, FillRule::NonZero, false));
    with_trim_inner_lobes(true, || {
        assert!(corner_outline_hit_segment(&st, (&corner, 10.0), probe, side, |_| true));
    });
}

/// A width profile needs a lobe outline only where the stroke turns tightly enough.
#[test]
fn profiled_probes_only_need_a_lobe_outline_on_the_tight_arc() {
    let mut gentle = BezPath::new();
    gentle.move_to((0.0, 0.0));
    gentle.quad_to((100.0, 10.0), (200.0, 0.0));
    let tight = tight_hit_arc();
    let st = stroke(150.0, |st| {
        st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    });
    with_trim_inner_lobes(true, || {
        assert!(lobe_outline(&gentle, &st, st.width, OUTLINE_TOL).is_none());
        let probe = Line::new((100.0, 4.0), (100.0, 6.0));
        assert_eq!(trimmed_stroke_hit_segment(&st, &gentle, FillRule::NonZero, probe), None);

        assert!(lobe_outline(&tight, &st, st.width, OUTLINE_TOL).is_some());
        let probe = Line::new((14.0, -15.0), (14.0, -13.0));
        assert_eq!(trimmed_stroke_hit_segment(&st, &tight, FillRule::NonZero, probe), Some(false));
    });
}

/// Alternating probes of five overlapping strokes build each stroke's outlines once.
#[test]
fn alternating_crossing_probes_reuse_all_five_stroke_outlines() {
    let path = tight_hit_arc();
    let plain = [150.0, 151.0, 152.0, 153.0].map(|width| stroke(width, |_| {}));
    let profiled = stroke(150.0, |st| {
        st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    });
    let builds = || outline::HIT_OUTLINE_BUILDS.with(Cell::get);
    with_trim_inner_lobes(true, || {
        let before = builds();
        for x in [13.0, 14.0, 15.0] {
            let probe = Line::new((x, -15.0), (x, -13.0));
            for st in plain.iter().chain(std::iter::once(&profiled)) {
                assert_eq!(trimmed_stroke_hit_segment(st, &path, FillRule::NonZero, probe), Some(false));
            }
        }
        assert_eq!(builds() - before, 5);
    });
}

/// The memo evicts by its total size and keeps an oversized stroke only while it is newest.
#[test]
fn crossing_probes_evict_stroke_outlines_by_size() {
    let limit = outline::HIT_OUTLINE_ELEMENT_LIMIT;
    let line = |y, points| {
        let mut path = BezPath::new();
        path.move_to((0.0, y));
        for x in 1..points {
            path.line_to((x as f64, y));
        }
        path
    };
    let older = line(0.0, limit / 2 + 1);
    let newer = line(1.0, limit / 2 + 1);
    let oversized = line(2.0, limit + 1);
    let st = stroke(1.0, |_| {});
    let probe = |path: &BezPath| {
        let line = Line::new((0.0, -1.0), (0.0, 4.0));
        assert_eq!(trimmed_stroke_hit_segment(&st, path, FillRule::NonZero, line), None);
    };
    let builds = || outline::HIT_OUTLINE_BUILDS.with(Cell::get);
    with_trim_inner_lobes(true, || {
        let before = builds();
        probe(&older);
        probe(&newer);
        probe(&newer);
        assert_eq!(builds() - before, 2, "the newest stroke is still cached");
        probe(&older);
        assert_eq!(builds() - before, 3, "the oldest stroke was evicted");

        probe(&oversized);
        let before = builds();
        probe(&oversized);
        assert_eq!(builds(), before, "consecutive probes reuse the oversized stroke");
        probe(&newer);
        probe(&oversized);
        assert_eq!(builds() - before, 2, "probing another stroke evicts the oversized stroke");
    });
}

/// On a semicircle made of several cubics, the trimmed outline can double back along the normal
/// where two cubics meet. That edge cancels out in the fill, so probes across it in the removed
/// lobe miss, and the band itself is left to the untrimmed tester.
#[test]
fn probes_across_a_trimmed_join_hit_only_the_painted_band() {
    let mut path = BezPath::new();
    path.move_to((30.0, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    assert!(path.segments().count() >= 2, "the semicircle is made of several cubics");
    let st = stroke(150.0, |st| st.cap = LineCap::Butt);
    with_trim_inner_lobes(true, || {
        let across = Line::new((-5.0, -20.0), (5.0, -20.0));
        assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, across), Some(false));
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, Point::new(0.0, -20.0), 0.5), Some(false));
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, Point::new(0.0, 60.0), 0.5), None);
    });
    with_trim_inner_lobes(false, || assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, Point::new(0.0, -20.0), 0.5), None));
}

/// A dashed stroke with a tight curve and a long straight run leaves a dash gap on the straight
/// run, far from the removed lobe, to the untrimmed tester.
#[test]
fn a_dash_gap_away_from_the_lobe_is_left_to_the_untrimmed_tester() {
    let mut path = BezPath::new();
    path.move_to((30.0, 0.0));
    let arc = kurbo::Arc::new(Point::ZERO, (30.0, 30.0), 0.0, std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    path.line_to((-30.0, -1000.0));
    let st = stroke(150.0, |st| {
        st.cap = LineCap::Butt;
        // One dash along the semicircle (94.2 long), then a gap along the straight run.
        st.dash = Some(dashed(&[94.0, 2000.0], 0.0));
    });
    with_trim_inner_lobes(true, || {
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, Point::new(0.0, -20.0), 0.5), Some(false), "the lobe");
        assert_eq!(trimmed_stroke_hit(&st, &path, FillRule::NonZero, Point::new(-30.0, -450.0), 0.5), None, "a dash gap");
        let gap = Line::new((-40.0, -450.0), (-20.0, -450.0));
        assert_eq!(trimmed_stroke_hit_segment(&st, &path, FillRule::NonZero, gap), None, "across a dash gap");
    });
}

fn line(x0: f64, x1: f64) -> BezPath {
    let mut b = BezPath::new();
    b.move_to((x0, 0.0));
    b.line_to((x1, 0.0));
    b
}

fn square(size: f64) -> BezPath {
    Rect::new(0.0, 0.0, size, size).to_path(0.1)
}

fn stroke(width: f64, f: impl FnOnce(&mut StrokeLayer)) -> StrokeLayer {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    f(&mut st);
    st
}

#[test]
fn dash_period_overflowing_to_infinity_is_solid() {
    assert!(dash(&line(0.0, 60.0), &dashed(&[f64::MAX, f64::MAX], -1.0)).is_none());
}

fn dashed(pattern: &[f64], offset: f64) -> Dash {
    Dash { pattern: pattern.to_vec(), offset, align_corners: false }
}

fn length(bp: &BezPath) -> f64 {
    bp.segments().map(|s| kurbo::ParamCurveArclen::arclen(&s, 1e-9)).sum()
}

fn moves(bp: &BezPath) -> usize {
    bp.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count()
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// #1396: a stroke wider than the shape still covers the interior and reaches half the weight past it.
/// A thinner stroke keeps the hole in the middle.
#[test]
fn a_stroke_wider_than_the_shape_covers_the_interior() {
    let circle = kurbo::Circle::new(Point::new(0.0, 0.0), 5.0).to_path(0.1);
    let st = stroke(40.0, |_| {});
    let outline = line_outline(&circle, &st, 40.0, 0.25);
    let b = outline.bounding_box();
    assert!(b.x0 < -24.0 && b.x1 > 24.0, "half the weight past the radius: {b:?}");
    // The outline's contours meet along the normals through the center, so the center itself
    // lies on their edges: it is checked in the united region, and the points around it here.
    for k in 0..12 {
        let a = 0.3 + f64::from(k) * std::f64::consts::PI / 6.0;
        for r in [0.01, 0.1, 1.0] {
            let p = Point::new(r * a.cos(), r * a.sin());
            assert!(kurbo::Shape::contains(&outline, p), "the middle of a fat stroke is painted at {p:?}");
        }
    }
    let region = outline_region(&craft_geom::PathData::from_bezpath(&circle), craft_geom::FillRule::NonZero, &st).to_bezpath();
    assert!(kurbo::Shape::contains(&region, Point::ZERO), "the center of a fat stroke is painted");
    let thin = line_outline(&circle, &stroke(4.0, |_| {}), 4.0, 0.25);
    assert!(!kurbo::Shape::contains(&thin, Point::ZERO), "a narrow stroke stays a ring");
    assert!(kurbo::Shape::contains(&thin, Point::new(5.0, 0.0)));
    let square = line_outline(&Rect::new(0.0, 0.0, 8.0, 8.0).to_path(0.1), &st, 40.0, 0.25);
    assert!(kurbo::Shape::contains(&square, Point::new(4.0, 4.0)), "a fat stroke on a small rectangle covers it");
}

// ---------------------------------------------------------------- dashes and dots

#[test]
fn zero_length_dashes_are_dots_along_the_tangent() {
    let d = dash(&line(0.0, 60.0), &dashed(&[0.0, 6.0], 0.0)).unwrap();
    assert!(d.path.elements().is_empty(), "no dash has length");
    let xs: Vec<f64> = d.dots.iter().map(|p| p.at.x).collect();
    assert_eq!(d.dots.len(), 11, "{xs:?}");
    for (i, dot) in d.dots.iter().enumerate() {
        assert!(near(dot.at.x, 6.0 * i as f64, 1e-9) && near(dot.at.y, 0.0, 1e-12));
        assert!(near(dot.dir.x, 1.0, 1e-12));
    }
    // The offset shifts the dots along the path.
    let d = dash(&line(0.0, 60.0), &dashed(&[0.0, 6.0], 3.0)).unwrap();
    assert_eq!(d.dots.len(), 10);
    assert!(near(d.dots[0].at.x, 3.0, 1e-9));
    // Dots on a curve follow its direction.
    let c = kurbo::Circle::new((0.0, 0.0), 50.0).to_path(1e-6);
    let d = dash(&c, &dashed(&[0.0, 10.0], 0.0)).unwrap();
    for dot in &d.dots {
        assert!(dot.dir.dot(dot.at.to_vec2()).abs() < 1e-3, "tangent ⟂ radius at {:?}", dot.at);
    }
}

#[test]
fn dots_on_a_closed_path_are_not_doubled_at_the_start() {
    let d = dash(&square(60.0), &dashed(&[0.0, 6.0], 0.0)).unwrap();
    assert_eq!(d.dots.len(), 40);
}

#[test]
fn dashes_follow_arc_length_and_join_across_the_start_of_closed_paths() {
    let d = dash(&line(10.0, 90.0), &dashed(&[10.0, 10.0], 0.0)).unwrap();
    assert_eq!(moves(&d.path), 4);
    assert!(near(length(&d.path), 40.0, 1e-6));
    // An odd pattern repeats with dashes and gaps swapped: 10 on, 10 off, 10 on…
    let odd = dash(&line(0.0, 80.0), &dashed(&[10.0], 0.0)).unwrap();
    assert_eq!(moves(&odd.path), 4);
    // Perimeter 400, dashes of 20 starting 10 into the pattern: the dash at 390..410 runs
    // through the start point and is one dash.
    let sq = dash(&square(100.0), &dashed(&[20.0, 20.0], 10.0)).unwrap();
    assert_eq!(moves(&sq.path), 10);
    assert!(near(length(&sq.path), 200.0, 1e-6));
    // A pattern without length is a solid line; one dash round a closed path stays closed.
    assert!(dash(&line(0.0, 10.0), &dashed(&[0.0, 0.0], 0.0)).is_none());
    let whole = dash(&square(10.0), &dashed(&[100.0, 1.0], 0.0)).unwrap();
    assert!(is_closed(&whole.path));
    // A pattern far too fine for the path is drawn solid rather than as millions of dashes.
    assert!(dash(&line(0.0, 1e6), &dashed(&[0.001, 0.001], 0.0)).is_none());
}

/// kurbo's search for the end of the dash never ends on a curve this long.
#[test]
fn a_far_curve_is_dashed_by_its_length() {
    let mut curve = BezPath::new();
    curve.move_to((0.0, 0.0));
    curve.curve_to((4e13, 0.0), (8e13, 0.0), (4e14, 0.0));
    let d = dash(&curve, &dashed(&[2e14, 3e14], 0.0)).unwrap();
    assert_eq!(moves(&d.path), 1);
    let end = d.path.segments().last().unwrap().end();
    assert!(near(end.x / 2e14, 1.0, 1e-9), "{end:?}");
    // A coordinate that is not finite leaves the whole line solid.
    curve.curve_to((f64::NAN, 0.0), (5e14, 0.0), (6e14, 0.0));
    assert!(dash(&curve, &dashed(&[2e14, 3e14], 0.0)).is_none());
    // With coordinates whose squares overflow, a pattern in points is far too fine to draw.
    let huge = kurbo::Affine::scale(1e200) * kurbo::Circle::new(Point::ZERO, 1.0).to_path(0.1);
    assert!(dash(&huge, &dashed(&[12.0], 0.0)).is_none());
}

/// kurbo's points on this curve are not numbers: their sums pass the largest one.
#[test]
fn a_curve_near_the_largest_number_is_dashed_at_real_points() {
    let mut curve = BezPath::new();
    curve.move_to((-8e307, 0.0));
    curve.curve_to((-7e307, 0.0), (7e307, 0.0), (8e307, 0.0));
    let d = dash(&curve, &dashed(&[5e307, 5e307], 0.0)).unwrap();
    let ends: Vec<f64> = d.path.segments().flat_map(|s| [s.start().x / 1e307, s.end().x / 1e307]).collect();
    assert_eq!(ends.len(), 4, "{ends:?}");
    for (end, want) in ends.iter().zip([-8.0, -3.0, 2.0, 7.0]) {
        assert!(near(*end, want, 1e-9), "{ends:?}");
    }
    let dots = dash(&curve, &dashed(&[0.0, 1e308], -8e307)).unwrap().dots;
    assert!(matches!(dots[..], [dot] if near(dot.at.x / 1e307, 0.0, 1e-9) && near(dot.dir.x, 1.0, 1e-9)), "{dots:?}");
}

/// The dots on short lines far out point along them, down the first and back up the second.
#[test]
fn dots_on_short_lines_far_out_follow_them() {
    let mut path = BezPath::new();
    path.move_to((1e200, 0.0));
    path.line_to((1e200, 10.0));
    path.line_to((1e200, -5.0));
    let dots = dash(&path, &dashed(&[0.0, 3.0], 0.0)).unwrap().dots;
    let want = [(0.0, 1.0), (3.0, 1.0), (6.0, 1.0), (9.0, 1.0), (8.0, -1.0), (5.0, -1.0), (2.0, -1.0), (-1.0, -1.0), (-4.0, -1.0)];
    assert_eq!(dots.len(), want.len(), "{dots:?}");
    for (dot, (y, dir)) in dots.iter().zip(want) {
        assert!(near(dot.at.y, y, 1e-9) && near(dot.dir.x, 0.0, 1e-9) && near(dot.dir.y, dir, 1e-9), "{dot:?}, not at {y}");
    }
}

/// The dashes of `d` as (start x, end x), for dashes along the x axis.
fn spans_x(d: &Dashed) -> Vec<(f64, f64)> {
    let mut out = vec![];
    for el in d.path.elements() {
        match el {
            PathEl::MoveTo(p) => out.push((p.x, p.x)),
            PathEl::LineTo(p) => {
                if let Some(last) = out.last_mut() {
                    last.1 = p.x;
                }
            }
            _ => {}
        }
    }
    out
}

/// Ten segments of 10 pt along the x axis from 0 to 100.
fn steps() -> BezPath {
    let mut b = BezPath::new();
    b.move_to((0.0, 0.0));
    for i in 1..=10 {
        b.line_to((f64::from(i) * 10.0, 0.0));
    }
    b
}

/// Whether a segment lies outside x 30..60.
fn outside(s: &PathSeg) -> bool {
    s.start().x >= 60.0 || s.end().x <= 30.0
}

#[test]
fn dashes_kept_on_some_segments_keep_the_phase_of_the_whole_line() {
    // A period of 7 starting 2 into it: dashes at -2..2, 5..9, 12..16, …
    let pattern = dashed(&[4.0, 3.0], 2.0);
    let all = dash(&steps(), &pattern).unwrap();
    let kept = dash_kept(&steps(), &pattern, &|s| outside(s)).unwrap();
    // The dashes of the whole line, cut at x 30 and 60.
    let cut: Vec<(f64, f64)> =
        spans_x(&all).into_iter().flat_map(|(a, b)| [(a, b.min(30.0)), (a.max(60.0), b)]).filter(|(a, b)| b - a > 1e-9).collect();
    let got = spans_x(&kept);
    assert_eq!(got.len(), cut.len(), "{got:?} against {cut:?}");
    for ((a, b), (c, d)) in got.iter().zip(&cut) {
        assert!(near(*a, *c, 1e-9) && near(*b, *d, 1e-9), "{got:?} against {cut:?}");
    }
    // The dash after the gap starts where the whole line's does, at 61, not at 60.
    assert!(got.iter().any(|(a, _)| near(*a, 61.0, 1e-9)), "{got:?}");
    // Dots on segments left out are left out (the dot at 60 ends a segment left out).
    let dots = dash_kept(&steps(), &dashed(&[0.0, 5.0], 0.0), &|s| outside(s)).unwrap();
    let xs: Vec<f64> = dots.dots.iter().map(|d| d.at.x).collect();
    let want = [0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 65.0, 70.0, 75.0, 80.0, 85.0, 90.0, 95.0, 100.0];
    assert!(xs.len() == want.len() && xs.iter().zip(want).all(|(x, w)| near(*x, w, 1e-9)), "{xs:?}");
    // Keeping every segment is the whole line's dashing, and keeping none leaves nothing.
    assert_eq!(dash_kept(&steps(), &pattern, &|_| true).unwrap().path, all.path);
    let none = dash_kept(&steps(), &pattern, &|_| false).unwrap();
    assert!(none.path.elements().is_empty() && none.dots.is_empty());
    // A pattern too fine for the whole line draws it solid, however few segments are kept.
    assert!(dash_kept(&line(0.0, 1e6), &dashed(&[0.001, 0.001], 0.0), &|s| s.start().x < 1.0).is_none());
}

#[test]
fn a_closed_path_with_segments_left_out_is_dashed_in_open_pieces() {
    // One dash all the way round: with the right side left out it is no longer closed.
    let keep_left = |s: &PathSeg| s.start().x < 5.0 || s.end().x < 5.0;
    let whole = dash_kept(&square(10.0), &dashed(&[100.0, 1.0], 0.0), &keep_left).unwrap();
    assert!(!is_closed(&whole.path), "{:?}", whole.path.to_svg());
    // The bottom side left out: of the 10 dashes, the one through the start point stays one dash,
    // the one into the bottom side is cut and the two on it are left out.
    let kept = dash_kept(&square(100.0), &dashed(&[20.0, 20.0], 10.0), &|s| s.start().y < 50.0 || s.end().y < 50.0).unwrap();
    assert_eq!(moves(&kept.path), 8, "{}", kept.path.to_svg());
    assert!(!kept.path.elements().iter().any(|e| matches!(e, PathEl::MoveTo(p) if p.distance(Point::ZERO) < 1e-9)), "{}", kept.path.to_svg());
}

#[test]
fn dot_outlines_take_the_cap_shape_and_wind_like_stroked_dashes() {
    let dots = [Dot { at: Point::new(10.0, 0.0), dir: Vec2::new(1.0, 0.0), t: 0.0, closed: false }];
    let round = dot_outline(&dots, 4.0, LineCap::Round, 1e-4);
    assert!(near(round.area(), std::f64::consts::PI * 4.0, 1e-3));
    let sq = dot_outline(&dots, 4.0, LineCap::Square, 1e-4);
    assert!(near(sq.area(), 16.0, 1e-9));
    assert!(sq.contains(Point::new(11.9, 1.9)) && !round.contains(Point::new(11.9, 1.9)));
    assert!(dot_outline(&dots, 4.0, LineCap::Butt, 1e-4).elements().is_empty());
    // A dot overlapping a dash adds to it under the non-zero rule instead of cancelling it.
    let dash_outline = kurbo::stroke(line(0.0, 10.0).iter(), &kurbo::Stroke::new(4.0), &Default::default(), 1e-4);
    for o in [&round, &sq] {
        assert_eq!(o.area().signum(), dash_outline.area().signum());
    }
    let st = stroke(4.0, |s| {
        s.cap = LineCap::Round;
        s.dash = Some(dashed(&[10.0, 1.0, 0.0, 1.0], 0.0));
    });
    let o = line_outline(&line(0.0, 12.0), &st, 4.0, 1e-3);
    assert!(o.contains(Point::new(10.5, 0.0)), "the dot overlapping the dash end is painted");
}

#[test]
fn expand_stroke_region_of_a_round_line_stays_compact() {
    use craft_geom::{FillRule, PathData, Point, SubPath};
    use std::f64::consts::PI;
    let path = PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(100.0, 50.0)], false));
    let st = stroke(10.0, |s| s.cap = crate::LineCap::Round);
    let region = crate::stroke_geometry::outline::outline_region(&path, FillRule::NonZero, &st);
    let anchors = region.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>();
    assert!(anchors <= 8, "expand stroke should use few anchors for a round line, got {anchors}");
    let area = region.subpaths.iter().map(|s| s.area()).sum::<f64>().abs();
    assert!(near(area, 100.0 * 10.0 + PI * 5.0 * 5.0, 1.0), "{area}");
    // Extra colinear anchors along the spine must not multiply outline anchors (#3446).
    let dense: Vec<Point> = (0..=20).map(|i| Point::new(i as f64 * 5.0, 50.0)).collect();
    let dense_path = PathData::single(SubPath::polyline(&dense, false));
    let dense_region = crate::stroke_geometry::outline::outline_region(&dense_path, FillRule::NonZero, &st);
    let dense_anchors = dense_region.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>();
    assert_eq!(dense_anchors, anchors, "colinear spine points should not add outline anchors");
}

#[test]
fn contour_stroke_keeps_arrowhead_with_a_zero_width_body() {
    use craft_geom::{FillRule, PathData};

    let path = PathData::from_bezpath(&line(0.0, 100.0));
    let mut st = stroke(10.0, |st| {
        st.end_arrow = Some(Arrowhead::Triangle);
        st.arrow_align = ArrowAlign::Tip;
        st.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)] });
    });
    let region = contour_region(&path, FillRule::NonZero, &st, 20.0).unwrap().to_bezpath();
    assert!(region.contains(Point::new(90.0, 0.0)), "the arrowhead still paints");
    assert!(!region.contains(Point::new(50.0, 0.0)), "the display width floor leaves the zero-width body empty");

    st.profile = Some(WidthProfile::default());
    let region = contour_region(&path, FillRule::NonZero, &st, 20.0).unwrap().to_bezpath();
    assert!(region.contains(Point::new(50.0, 0.0)), "a profile without points keeps its full width");
}

/// A line's outline takes its width profile, its dashes (each reading the profile where it sits) or neither.
#[test]
fn line_outline_uses_the_profile_dashes_or_a_plain_stroke() {
    let l = line(0.0, 100.0);
    let plain = line_outline(&l, &stroke(10.0, |_| {}), 10.0, 1e-3);
    assert!(near(plain.area().abs(), 1000.0, 1e-6));
    let lens = line_outline(&l, &stroke(10.0, |s| s.profile = Some(WidthProfile::lens())), 10.0, 1e-3);
    // The lens swells on a cubic, flat at the middle: 7/12 of the full-width band (#5714).
    assert!(near(lens.area().abs(), 1000.0 * 7.0 / 12.0, 0.05));
    // Each dash takes its widths from where it sits along the lens (0 → 1 → 0). Half of the lens
    // rises as w(u) = u + u² − u³ (u from 0 to 1 across that half): the dash over 0..25 covers
    // its first half, ∫₀^½ w = 29/192, the one over 50..75 the wider other half, 83/192.
    let st = stroke(10.0, |s| {
        s.profile = Some(WidthProfile::lens());
        s.dash = Some(dashed(&[25.0, 25.0], 0.0));
    });
    assert!(near(line_outline(&l, &st, 10.0, 1e-3).area().abs(), 500.0 * (29.0 + 83.0) / 192.0, 0.05));
    assert!(line_outline(&BezPath::new(), &st, 10.0, 1e-3).elements().is_empty());
}

#[test]
fn aligned_width_doubles_only_closed_inside_and_outside_strokes() {
    let mut st = stroke(3.0, |s| s.align = crate::StrokeAlign::Inside);
    assert_eq!(aligned_width(&st, true), 6.0);
    assert_eq!(aligned_width(&st, false), 3.0);
    st.align = crate::StrokeAlign::Center;
    assert_eq!(aligned_width(&st, true), 3.0);
}

// ---------------------------------------------------------------- arrowheads

fn arrows(kind: Arrowhead, align: ArrowAlign, cap: LineCap) -> StrokeLayer {
    stroke(2.0, |s| {
        s.end_arrow = Some(kind);
        s.arrow_align = align;
        s.cap = cap;
    })
}

#[test]
fn no_heads_borrows_the_path_and_closed_paths_get_none() {
    let l = line(0.0, 50.0);
    assert!(matches!(stroke_pieces(&l, &stroke(2.0, |_| {})).line, Cow::Borrowed(_)));
    let st = stroke(2.0, |s| {
        s.start_arrow = Some(Arrowhead::Triangle);
        s.end_arrow = Some(Arrowhead::Triangle);
        s.arrow_align = ArrowAlign::Tip;
    });
    let sq = square(50.0);
    let p = stroke_pieces(&sq, &st);
    assert!(p.heads.is_empty());
    assert_eq!(p.line.as_ref(), &sq);
}

#[test]
fn tip_mode_shortens_the_stroke_by_the_head_and_puts_the_tip_on_the_end_point() {
    for kind in Arrowhead::ALL {
        let st = arrows(kind.clone(), ArrowAlign::Tip, LineCap::Butt);
        let l = line(0.0, 100.0);
        let p = stroke_pieces(&l, &st);
        let [h] = &p.heads[..] else { panic!("one head") };
        assert_eq!(h.tip, Point::new(100.0, 0.0), "{kind:?}");
        assert!(near(h.dir.x, 1.0, 1e-9), "{kind:?}");
        assert!(h.inset > 0.0 && h.inset <= 8.0, "{kind:?} inset {}", h.inset);
        assert!(near(length(&p.line), 100.0 - h.inset, 1e-6), "{kind:?}");
        // Nothing reaches past the tip.
        assert!(h.outline.bounding_box().x1 <= 100.0 + 0.01, "{kind:?}");
        assert!(h.outline.area().abs() > 0.5, "{kind:?}");
    }
    // Both ends, on a curve: the start head points back along the path.
    let mut c = BezPath::new();
    c.move_to((0.0, 0.0));
    c.curve_to((30.0, -40.0), (70.0, -40.0), (100.0, 0.0));
    let st = stroke(2.0, |s| {
        s.start_arrow = Some(Arrowhead::Triangle);
        s.end_arrow = Some(Arrowhead::Arrow);
        s.arrow_align = ArrowAlign::Tip;
    });
    let p = stroke_pieces(&c, &st);
    assert_eq!(p.heads.len(), 2);
    assert_eq!(p.heads[0].tip, Point::new(0.0, 0.0));
    assert!(p.heads[0].dir.x < 0.0 && p.heads[0].dir.y > 0.0, "{:?}", p.heads[0].dir);
    let total = length(&c);
    assert!(near(length(&p.line), total - p.heads[0].inset - p.heads[1].inset, 1e-5));
    // A path shorter than its heads leaves no line.
    let short = line(0.0, 3.0);
    let p = stroke_pieces(&short, &arrows(Arrowhead::Triangle, ArrowAlign::Tip, LineCap::Butt));
    assert!(p.line.elements().is_empty());
    assert_eq!(p.heads.len(), 1);
}

#[test]
fn extend_mode_keeps_the_path_and_overhangs_by_the_inset() {
    let l = line(0.0, 100.0);
    let st = arrows(Arrowhead::Triangle, ArrowAlign::Extend, LineCap::Butt);
    let p = stroke_pieces(&l, &st);
    assert!(matches!(p.line, Cow::Borrowed(_)));
    let h = &p.heads[0];
    assert!(near(h.tip.x, 100.0 + h.inset, 1e-9));
    // The same head as in tip mode, moved by the overhang.
    let tip = stroke_pieces(&l, &arrows(Arrowhead::Triangle, ArrowAlign::Tip, LineCap::Butt));
    let mut moved = tip.heads[0].outline.clone();
    moved.apply_affine(kurbo::Affine::translate((h.inset, 0.0)));
    let pts = |b: &BezPath| b.elements().iter().filter_map(|e| e.end_point()).collect::<Vec<_>>();
    let (a, b) = (pts(&moved), pts(&h.outline));
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(&b).all(|(p, q)| p.distance(*q) < 1e-9));
}

#[test]
fn hollow_heads_are_rings_and_the_stroke_stays_out_of_the_hole() {
    for (kind, cap) in [(Arrowhead::CircleOpen, LineCap::Round), (Arrowhead::SquareOpen, LineCap::Square), (Arrowhead::TriangleOpen, LineCap::Butt)] {
        let st = arrows(kind.clone(), ArrowAlign::Tip, cap);
        let l = line(0.0, 100.0);
        let p = stroke_pieces(&l, &st);
        let h = &p.heads[0];
        let line_o = line_outline(&p.line, &st, st.width, 1e-3);
        // A point inside the hole is neither head nor line.
        let hole = Point::new(100.0 - 8.0 * 0.45, 0.0);
        assert_eq!(h.outline.winding(hole), 0, "{kind:?} hole");
        assert_eq!(line_o.winding(hole), 0, "{kind:?} line in the hole");
        // The line reaches the back wall, so they overlap (no seam).
        let back_wall = Point::new(100.0 - 8.0 + 0.25, 0.0);
        assert_ne!(h.outline.winding(back_wall), 0, "{kind:?} wall");
        assert_ne!(line_o.winding(back_wall - Vec2::new(0.2, 0.0)), 0, "{kind:?} line reaches the wall");
    }
    // The open arrow is a chevron: open between its arms.
    let l = line(0.0, 100.0);
    let p = stroke_pieces(&l, &arrows(Arrowhead::ArrowOpen, ArrowAlign::Tip, LineCap::Butt));
    let h = &p.heads[0];
    assert_eq!(h.outline.winding(Point::new(93.0, 0.0)), 0);
    assert_ne!(h.outline.winding(Point::new(99.0, 0.0)), 0);
}

#[test]
fn round_caps_never_poke_past_the_tip() {
    for kind in Arrowhead::ALL {
        for scale in [10.0, 100.0, 300.0] {
            let mut st = arrows(kind.clone(), ArrowAlign::Tip, LineCap::Round);
            st.arrow_scale = (scale, scale);
            let l = line(0.0, 100.0);
            let p = stroke_pieces(&l, &st);
            let o = line_outline(&p.line, &st, st.width, 1e-3);
            assert!(o.bounding_box().x1 <= 100.0 + 1e-3, "{kind:?} at {scale}%: {}", o.bounding_box().x1);
        }
    }
}

// ---------------------------------------------------------------- robustness

#[test]
fn degenerate_paths_and_patterns_neither_panic_nor_hang() {
    let finite = |b: &BezPath| b.elements().iter().filter_map(|e| e.end_point()).all(|q| q.x.is_finite() && q.y.is_finite());
    let mut point = BezPath::new();
    point.move_to((0.0, 0.0));
    let lone = point.clone();
    point.line_to((0.0, 0.0));
    let mut still_curve = BezPath::new();
    still_curve.move_to((0.0, 0.0));
    still_curve.curve_to((0.0, 0.0), (0.0, 0.0), (0.0, 0.0));
    // Drawing on after a ClosePath, and curves whose handles sit on their end points.
    let mut mixed = BezPath::new();
    mixed.move_to((0.0, 0.0));
    mixed.line_to((10.0, 0.0));
    mixed.close_path();
    mixed.line_to((5.0, 5.0));
    mixed.move_to((20.0, 0.0));
    mixed.curve_to((20.0, 0.0), (50.0, 50.0), (50.0, 50.0));
    mixed.quad_to((50.0, 50.0), (90.0, 0.0));
    let paths = [BezPath::new(), lone, point, still_curve, mixed, square(20.0)];
    // Negative, non-finite and sub-tolerance entries (the last used to loop forever on a
    // zero-length path), and offsets far outside the pattern.
    let patterns: [&[f64]; 6] = [&[0.0, 6.0], &[-1.0, 3.0], &[f64::NAN, 1.0], &[1e-12, 1e-12], &[0.0], &[3.0, 0.0]];
    for bp in &paths {
        for kind in Arrowhead::ALL {
            for align in [ArrowAlign::Extend, ArrowAlign::Tip] {
                for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
                    for pat in patterns {
                        for off in [0.0, -7.0, 1e12, f64::INFINITY] {
                            let st = stroke(2.0, |s| {
                                s.start_arrow = Some(kind.clone());
                                s.end_arrow = Some(kind.clone());
                                s.arrow_align = align;
                                s.cap = cap;
                                s.dash = Some(dashed(pat, off));
                            });
                            let p = stroke_pieces(bp, &st);
                            // Degenerate paths can intentionally produce no arrowheads.
                            // test-lint: allow all-unguarded Empty output is valid for these inputs.
                            assert!(p.heads.iter().all(|h| finite(&h.outline)), "{bp:?} {kind:?}");
                            assert!(finite(&line_outline(&p.line, &st, 2.0, 0.01)), "{bp:?} {pat:?} {off}");
                        }
                    }
                }
            }
        }
    }
    assert!(dash(&line(0.0, 1e-9), &dashed(&[1e-12, 1e-12], 0.0)).is_none(), "too fine to advance: solid");
}

/// Grid points within `reach` of the inside of `path` (not past an open end) that `outline`
/// leaves unpainted.
fn unpainted_near(path: &BezPath, outline: &BezPath, reach: f64) -> Vec<Point> {
    let b = path.bounding_box().inflate(reach, reach);
    let ends: Vec<Point> = if is_closed(path) { vec![] } else { path.segments().flat_map(|s| [s.start(), s.end()]).collect() };
    let ends = [ends.first().copied(), ends.last().copied()];
    let mut missed = Vec::new();
    for i in 0..=60 {
        for j in 0..=60 {
            // Off the shapes' axes, where the outline's contours can meet edge to edge.
            let p = Point::new(b.x0 + b.width() * (f64::from(i) + 0.13) / 60.5, b.y0 + b.height() * (f64::from(j) + 0.17) / 60.5);
            let nearest = path
                .segments()
                .map(|s| (s, kurbo::ParamCurveNearest::nearest(&s, p, 1e-6)))
                .min_by(|a, b| a.1.distance_sq.total_cmp(&b.1.distance_sq))
                .map(|(s, n)| (s.eval(n.t), n.distance_sq.sqrt()));
            let Some((at, dist)) = nearest else { continue };
            let past_end = ends.iter().flatten().any(|e| e.distance(at) < 1e-6);
            if dist <= reach && !past_end && outline.winding(p) == 0 {
                missed.push(p);
            }
        }
    }
    missed
}

/// #1396: whatever the weight is next to the size of the shape, every point within half the
/// weight of the path is painted (the stroke is the path swept by a pen that wide).
#[test]
fn a_fat_stroke_paints_everything_within_half_its_weight() {
    let mut shapes: Vec<(String, BezPath)> = Vec::new();
    for r in [3.0, 6.0, 10.0, 15.0, 20.0, 24.0, 40.0] {
        let circle = kurbo::Circle::new(Point::ZERO, r).to_path(0.01);
        let mut ellipse = kurbo::Ellipse::new(Point::ZERO, (r, r / 2.0), 0.3).to_path(0.01);
        ellipse.close_path();
        let arc = BezPath::from_vec(circle.elements().iter().take(3).copied().collect());
        let mut l = BezPath::new();
        l.move_to((0.0, 0.0));
        for p in [(r * 2.0, 0.0), (r * 2.0, r), (r, r), (r, r * 2.0), (0.0, r * 2.0)] {
            l.line_to(p);
        }
        l.close_path();
        let mut two = circle.clone();
        two.extend(kurbo::Circle::new(Point::new(200.0, 0.0), 60.0).to_path(0.01).iter());
        shapes.extend([
            (format!("circle r={r}"), circle),
            (format!("ellipse {r}"), ellipse),
            (format!("rect {r}"), Rect::new(0.0, 0.0, r, r * 1.5).to_path(0.1)),
            (format!("open arc r={r}"), arc),
            (format!("L {r}"), l),
            (format!("circle r={r} beside a large one"), two),
        ]);
    }
    let mut failures = Vec::new();
    for (name, path) in &shapes {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            let outline = line_outline(path, &stroke(50.0, |s| s.join = join), 50.0, 0.05);
            // A bevel stops short of the pen's reach at a corner.
            let reach = if join == LineJoin::Bevel { 16.0 } else { 24.5 };
            let missed = unpainted_near(path, &outline, reach);
            if !missed.is_empty() {
                failures.push(format!("{name} {join:?}: {} unpainted, e.g. {:?} ({} contours)", missed.len(), missed.first(), moves(&outline)));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A stroke the shape has room for keeps its hole, also beside a subpath that has none.
#[test]
fn a_stroke_narrower_than_the_shape_keeps_its_hole() {
    let mut path = kurbo::Circle::new(Point::ZERO, 30.0).to_path(0.01);
    path.extend(kurbo::Circle::new(Point::new(200.0, 0.0), 10.0).to_path(0.01).iter());
    for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
        let outline = line_outline(&path, &stroke(50.0, |s| s.join = join), 50.0, 0.05);
        assert_eq!(outline.winding(Point::ZERO), 0, "{join:?}: the hole of the wide ring");
        assert_eq!(outline.winding(Point::new(4.0, 0.0)), 0, "{join:?}: up to its inner edge");
        assert_ne!(outline.winding(Point::new(6.0, 0.0)), 0, "{join:?}");
        assert_ne!(outline.winding(Point::new(200.0, 0.0)), 0, "{join:?}: the small circle is solid");
    }
}

/// A subpixel stroke must retain its geometric thickness even when the normal display tolerance
/// is close to its weight. Original uneven circular arcs, independent of any user fixture.
#[test]
fn thin_curved_strokes_keep_their_width_between_notches() {
    use kurbo::{CubicBez, ParamCurve, ParamCurveDeriv, Shape};
    for (radius, degrees) in [(450.0, 47.0_f64), (438.0, 77.0), (450.0, 54.0)] {
        let a = degrees.to_radians();
        let k = 4.0 / 3.0 * (a / 4.0).tan();
        let curve = CubicBez::new(
            (radius, 0.0),
            (radius, k * radius),
            (radius * a.cos() + k * radius * a.sin(), radius * a.sin() - k * radius * a.cos()),
            (radius * a.cos(), radius * a.sin()),
        );
        let mut line = BezPath::new();
        line.move_to(curve.p0);
        line.curve_to(curve.p1, curve.p2, curve.p3);
        for width in [0.25, 1.0 / 3.0, 0.5, 1.0] {
            let st = StrokeLayer::new(Paint::solid(Color::BLACK), width);
            let outline = line_outline(&line, &st, width, 0.25);
            for step in 1..40 {
                let t = step as f64 / 40.0;
                let p = curve.eval(t);
                let tangent = curve.deriv().eval(t).to_vec2().normalize();
                let normal = kurbo::Vec2::new(-tangent.y, tangent.x);
                for side in [-1.0, 1.0] {
                    assert_ne!(
                        outline.winding(p + normal * (side * width * 0.45)),
                        0,
                        "missing inner band at radius {radius}, {degrees} degrees, width {width}, t {t}"
                    );
                    assert_eq!(
                        outline.winding(p + normal * (side * width * 0.55)),
                        0,
                        "outside intended band at radius {radius}, {degrees} degrees, width {width}, t {t}"
                    );
                }
            }
        }
    }
}

/// A butt-capped stroke four times as wide as the radius of a three-quarter arc paints the shape
/// SVG 2 defines (https://www.w3.org/TR/SVG2/painting.html#StrokeShape): every point on the normal
/// at each point of the arc within half the width of it. That is the sector out to the radius plus
/// half the width, and, past the center, a disc of half the width less the radius on the side
/// opposite each point of the arc, which shows in the gap between the caps. The disc is solid where
/// it overlaps the sector, the canvas and Outline Stroke paint nothing else, and the arc is checked
/// running either way round.
#[test]
fn a_stroke_wider_than_an_arc_paints_the_shape_its_normals_sweep() {
    use std::f64::consts::{PI, TAU};
    let (r, half, sweep) = (10.0, 20.0, 1.5 * PI);
    for turn in [1.0, -1.0] {
        let arc = kurbo::Arc::new(Point::ZERO, (r, r), 0.0, turn * sweep, 0.0);
        let mut path = BezPath::new();
        path.move_to((r, 0.0));
        arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        let st = stroke(2.0 * half, |s| s.cap = LineCap::Butt);
        // The angle of `p` the way the arc turns, from its start.
        let along = |p: Point| (turn * p.y).atan2(p.x).rem_euclid(TAU);
        let swept = |p: Point| {
            let away = p.to_vec2().hypot();
            (along(p) <= sweep && away <= r + half) || ((along(p) + PI).rem_euclid(TAU) <= sweep && away <= half - r)
        };
        let painted = [
            ("canvas", line_outline(&path, &st, 2.0 * half, 0.05)),
            ("Outline Stroke", outline_region(&craft_geom::PathData::from_bezpath(&path), craft_geom::FillRule::NonZero, &st).to_bezpath()),
        ];
        // Where the disc overlaps the sector (left blank when the two were wound against each
        // other), and in the gap between the caps: on the disc past the center, and beyond it.
        let gap = |d: f64, a: f64| Point::new(d * a.cos(), turn * d * a.sin());
        let (in_sector, on_disc, past_disc) = (gap(5.0, 1.25 * PI), gap(5.0, 1.75 * PI), gap(15.0, 1.75 * PI));
        assert!(swept(in_sector) && swept(on_disc) && !swept(past_disc), "the samples sit where they are meant to");
        for (name, outline) in &painted {
            assert_ne!(outline.winding(in_sector), 0, "{name}, turn {turn}: the sector is solid where the disc overlaps it");
            assert_ne!(outline.winding(on_disc), 0, "{name}, turn {turn}: the disc past the center");
            assert_eq!(outline.winding(past_disc), 0, "{name}, turn {turn}: nothing past the disc in the gap");
            let mut wrong = Vec::new();
            let reach = r + half + 2.0;
            for i in 0..=80 {
                for j in 0..=80 {
                    let p = Point::new(-reach + 2.0 * reach * (f64::from(i) + 0.13) / 80.5, -reach + 2.0 * reach * (f64::from(j) + 0.29) / 80.5);
                    // Points within a quarter point of the shape's edge are left out.
                    let near = [(0.25, 0.0), (-0.25, 0.0), (0.0, 0.25), (0.0, -0.25)].map(|v| swept(p + Vec2::from(v)));
                    if near.iter().any(|s| *s != swept(p)) {
                        continue;
                    }
                    if (outline.winding(p) != 0) != swept(p) {
                        wrong.push(p);
                    }
                }
            }
            assert!(wrong.is_empty(), "{name}, turn {turn}: {} points differ, e.g. {:?}", wrong.len(), wrong.first());
        }
    }
}

/// Trimmed, a butt-capped stroke wider than twice the radius of a three-quarter arc leaves out the
/// lobe past the arc's center where it shows, in the quarter between the caps, and paints every
/// other point as the untrimmed outline does. Untrimmed, the outline is `expand`'s. An arc with
/// room for half the width has no lobe, and trimming leaves its outline as it is.
#[test]
fn trimming_leaves_out_only_the_inner_lobe_of_a_tight_arc() {
    use std::f64::consts::PI;
    let arc = |r: f64| {
        let mut path = BezPath::new();
        path.move_to((r, 0.0));
        kurbo::Arc::new(Point::ZERO, (r, r), 0.0, 1.5 * PI, 0.0).to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
        path
    };
    let (r, half, tol) = (30.0, 75.0, 0.05);
    let st = kurbo::Stroke::new(2.0 * half).with_caps(kurbo::Cap::Butt);
    let path = arc(r);
    let (swept, had) = expand::expand_lobes(&path, &st, tol, false);
    let (trimmed, found) = expand::expand_lobes(&path, &st, tol, true);
    assert!(had && found, "the arc turns tighter than half the width");
    assert_eq!(swept.elements(), expand(&path, &st, tol).elements(), "untrimmed, the outline is expand's");
    // The lobe shows within half the width less the radius of the center, in the quarter the arc
    // leaves out (positive x, negative y).
    let lobe = |p: Point| p.x > 0.0 && p.y < 0.0 && p.to_vec2().hypot() < half - r;
    let reach = r + half + 2.0;
    let mut in_lobe = 0;
    for i in 0..=60 {
        for j in 0..=60 {
            let p = Point::new(-reach + 2.0 * reach * (f64::from(i) + 0.37) / 61.0, -reach + 2.0 * reach * (f64::from(j) + 0.61) / 61.0);
            // Points within half a point of the lobe's edges are left out.
            if p.x.abs() < 0.5 || p.y.abs() < 0.5 || (p.to_vec2().hypot() - (half - r)).abs() < 0.5 {
                continue;
            }
            let (was, is) = (swept.winding(p) != 0, trimmed.winding(p) != 0);
            if lobe(p) {
                in_lobe += 1;
                assert!(was && !is, "{p:?} in the lobe: painted untrimmed, left out trimmed");
            } else {
                assert_eq!(was, is, "{p:?} outside the lobe paints as before");
            }
        }
    }
    assert!(in_lobe > 20, "the grid reaches into the lobe ({in_lobe} points)");
    let gentle = arc(2.0 * half);
    let (gentle_swept, _) = expand::expand_lobes(&gentle, &st, tol, false);
    let (gentle_trimmed, gentle_lobes) = expand::expand_lobes(&gentle, &st, tol, true);
    assert!(!gentle_lobes, "an arc twice as wide as the stroke has room");
    assert_eq!(gentle_trimmed.elements(), gentle_swept.elements(), "and trimming leaves it as it is");
}

#[test]
fn collinear_cubic_with_endpoint_handles_keeps_its_outline() {
    let path = BezPath::from_svg("M0 0 C0 0 30 40 30 40").unwrap();
    let st = kurbo::Stroke::new(20.0);
    let (untrimmed, _) = expand::expand_lobes(&path, &st, OUTLINE_TOL, false);
    let (trimmed, lobes) = expand::expand_lobes(&path, &st, OUTLINE_TOL, true);
    assert!(!lobes);
    assert_eq!(trimmed.elements(), untrimmed.elements());
}

#[test]
fn nearly_collinear_turns_keep_the_same_lobe_classification_at_each_fit() {
    // The third curve starts with a tight turn, next to handles on and near its start.
    let curves = [("M0 0 C1 0 1 .005 0 .005", 20.0, true), ("M0 0 C1 0 1 0 0 0", 20.0, false), ("M0 0 C0 0 0 .015 20 0", 60.0, true)];
    for (svg, width, has_lobe) in curves {
        let st = StrokeLayer::new(Paint::solid(Color::BLACK), width);
        let path = BezPath::from_svg(svg).unwrap();
        for tol in [0.001, 0.005, OUTLINE_TOL, 0.25] {
            assert_eq!(has_inner_lobe(&path, &st, st.width, tol), has_lobe, "{svg} at {tol}");
        }
        for trim in [true, false] {
            let written = with_trim_inner_lobes(trim, || for_writer(&path, FillRule::NonZero, &st));
            assert_eq!(matches!(written.shape, WrittenShape::Fill(_)), trim && has_lobe, "{svg} with trimming {trim}");
        }
    }
}
