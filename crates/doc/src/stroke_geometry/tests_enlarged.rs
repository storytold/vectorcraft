//! Strokes enlarged for a writer: when one is, and what is decided at the stroke's own size.

use craft_geom::hit::fill_contains;
use craft_geom::{FillRule, PathData};
use kurbo::{Affine, BezPath, Point, Rect, Shape};
use vectorcraft_color::gradient::Ramp;
use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint};

use super::expand::expand_lobes;
use super::{EnlargedStroke, OUTLINE_TOL, enlarged_for_writer, line_outline, with_enlarged_lobe_cutoff, with_trim_inner_lobes};
use crate::{Dash, StrokeLayer};

fn black(width: f64) -> StrokeLayer {
    StrokeLayer::new(Paint::solid(Color::BLACK), width)
}

/// A dash pattern fitted to corners, which writers draw as filled outlines.
fn fitted(width: f64, pattern: Vec<f64>) -> StrokeLayer {
    let dash = Some(Dash { pattern, offset: 0.0, align_corners: true });
    StrokeLayer { dash, ..black(width) }
}

/// A three-quarter arc of radius 30 around the origin, open in the quarter with positive x and
/// negative y, times `scale`.
fn arc(scale: f64) -> BezPath {
    let mut arc = BezPath::new();
    arc.move_to((30.0, 0.0));
    kurbo::Arc::new((0.0, 0.0), (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    Affine::scale(scale) * arc
}

#[test]
fn only_enlarged_strokes_with_outlines_are_enlarged() {
    let square = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
    let scale = |bp: &BezPath, st: &StrokeLayer, xf, area| enlarged_for_writer(bp, FillRule::NonZero, st, xf, area).map(|(e, _)| e.scale);
    let dashed = fitted(1.0, vec![3.0, 2.0]);
    let wide = Affine::scale_non_uniform(9.5, 2.0);
    with_trim_inner_lobes(false, || {
        assert_eq!(scale(&square, &dashed, wide, false), Some(10.0), "the larger stretch, rounded up");
        assert_eq!(scale(&square, &dashed, Affine::rotate(0.7), false), None, "turned type is not enlarged");
        assert_eq!(scale(&square, &dashed, Affine::scale(0.5), false), None, "smaller type is not enlarged");
        assert_eq!(scale(&square, &black(1.0), wide, false), None, "a plain stroke needs no outline");
        assert_eq!(scale(&square, &black(1.0), wide, true), Some(10.0), "a paint drawn over its area needs one");
        // A path a million points out has room for 3 times its size within the 4 million allowed.
        let far = Affine::translate((1.0e6, 0.0)) * &square;
        assert_eq!(scale(&far, &dashed, wide, false), Some(3.0));
        assert_eq!(scale(&square, &dashed, Affine::scale(f64::INFINITY), false), None);
    });
}

#[test]
fn the_area_of_a_tiny_stroke_is_outlined_at_the_size_it_is_shown_at() {
    let square = Rect::new(0.0, 0.0, 0.01, 0.01).to_path(1e-6);
    let (enlarged, area) = enlarged_for_writer(&square, FillRule::NonZero, &black(0.002), Affine::scale_non_uniform(1000.0, 500.0), true).unwrap();
    assert_eq!(enlarged.scale, 1000.0);
    // A 10 pt square under a 2 pt stroke with mitered corners: 12 by 12 outside, 8 by 8 inside.
    let area = area.unwrap().to_bezpath();
    assert!((area.area().abs() - 80.0).abs() < 0.1, "{}", area.area());
}

/// The outline made for a stroke's placed size is in the stroke's own coordinates.
#[test]
fn a_region_made_for_its_placed_size_keeps_the_strokes_shape() {
    let line = BezPath::from_vec(vec![kurbo::PathEl::MoveTo(Point::ZERO), kurbo::PathEl::LineTo(Point::new(10.0, 0.0))]);
    let round = StrokeLayer { cap: crate::LineCap::Round, ..black(2.0) };
    for placed in [Affine::IDENTITY, Affine::scale(0.5), Affine::scale_non_uniform(100.0, 3.0)] {
        let region = super::try_outline_region_placed(&PathData::from_bezpath(&line), FillRule::NonZero, &round, placed).unwrap().to_bezpath();
        let b = region.bounding_box();
        assert!((b.x0 + 1.0).abs() < 0.01 && (b.x1 - 11.0).abs() < 0.01 && (b.height() - 2.0).abs() < 0.01, "{b:?}");
        assert!((region.area().abs() - 20.0 - std::f64::consts::PI).abs() < 0.05, "{}", region.area());
    }
}

#[test]
fn a_dash_pattern_too_fine_for_its_own_size_is_left_out() {
    let line = BezPath::from_vec(vec![kurbo::PathEl::MoveTo(Point::ZERO), kurbo::PathEl::LineTo(Point::new(0.01, 0.0))]);
    assert_eq!(EnlargedStroke::new(&line, &fitted(0.001, vec![5e-7, 5e-7]), 1e5).stroke.dash, None);
    let kept = StrokeLayer { dash: Some(Dash { pattern: vec![0.25, 0.5], offset: 0.125, align_corners: false }), ..black(0.001) };
    let dash = EnlargedStroke::new(&line, &kept, 1000.0).stroke.dash.unwrap();
    assert_eq!((dash.pattern, dash.offset), (vec![250.0, 500.0], 125.0));
}

#[test]
fn placed_paints_are_enlarged_with_the_stroke() {
    let line = BezPath::from_vec(vec![kurbo::PathEl::MoveTo(Point::ZERO), kurbo::PathEl::LineTo(Point::new(0.01, 0.0))]);
    let enlarged = |paint, scale| EnlargedStroke::new(&line, &StrokeLayer::new(paint, 0.001), scale).stroke.paint;
    let Paint::Pattern { xf, .. } = enlarged(Paint::Pattern { pattern: "Checks".into(), xf: Affine::translate((0.5, 0.25)) }, 100.0) else {
        panic!("a pattern stays one")
    };
    assert_eq!(xf.as_coeffs(), [100.0, 0.0, 0.0, 100.0, 50.0, 25.0]);
    let distance = |distance, scale| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Default::default() });
        g.contour = Some(ContourGradient { distance, direction: ContourDirection::Outward, ..Default::default() });
        let Paint::Gradient(g) = enlarged(Paint::Gradient(Box::new(g)), scale) else { panic!("a gradient stays one") };
        g.contour().unwrap().distance
    };
    assert_eq!(distance(0.5, 100.0), 50.0);
    assert_eq!(distance(1000.0, 1.0e4), ContourGradient::MAX_DISTANCE, "a distance past the largest one stays valid");
    assert_eq!(distance(0.0, 100.0), 0.0, "one that paints no contour still paints none");
}

/// A contour gradient's colors run over its distance, which a writer gets enlarged with the stroke,
/// also when the gradient stores no settings.
#[test]
fn a_writer_gets_the_contour_distance_enlarged() {
    let square = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
    let enlarged = |contour, stretch| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Default::default() });
        g.contour = contour;
        let st = StrokeLayer::new(Paint::Gradient(Box::new(g)), 2.0);
        let (enlarged, area) = enlarged_for_writer(&square, FillRule::NonZero, &st, Affine::scale(stretch), true).unwrap();
        assert!(area.is_some_and(|area| !area.is_empty()));
        let Paint::Gradient(g) = enlarged.stroke.paint else { panic!("a gradient stays one") };
        (enlarged.scale, g.contour().unwrap())
    };
    let default = ContourGradient::default();
    let shown = (10.0, ContourGradient { distance: 10.0 * default.distance, ..default });
    assert_eq!(enlarged(None, 10.0), shown, "a gradient that stores no settings has the default distance");
    assert_eq!(enlarged(Some(default), 10.0), shown);
    let far = ContourGradient { distance: 5000.0, ..default };
    let largest = ContourGradient { distance: ContourGradient::MAX_DISTANCE, ..default };
    assert_eq!(enlarged(Some(far), 1000.0), (1000.0, largest), "a long distance does not make the outline coarser");
}

/// The colors of a contour gradient whose enlarged distance passes the largest one keep their
/// places: they are cut off at the largest distance, not squeezed into it.
#[test]
fn a_cut_contour_distance_keeps_the_place_of_each_color() {
    let line = BezPath::from_vec(vec![kurbo::PathEl::MoveTo(Point::ZERO), kurbo::PathEl::LineTo(Point::new(1.0, 0.0))]);
    for method in GradientMethod::ALL {
        let color = |offset, r, g, b| GradientStop::new(offset, Color::rgb(r, g, b));
        // A sharp step at the outline, an early stop with an off-center midpoint, and a stop past
        // the cut at 0.8 with a swatch of its own.
        let ink = |name: &str, stop| GradientStop { swatch: Some(name.into()), ..stop };
        let stops = vec![
            color(0.0, 0.0, 1.0, 0.0),
            color(0.0, 1.0, 0.0, 0.0),
            ink("Blue", GradientStop { midpoint: 0.25, ..color(0.0002, 0.0, 0.0, 1.0) }),
            ink("Yellow", color(1.0, 1.0, 1.0, 0.0)),
        ];
        let gradient = Gradient { method, ..Gradient::new(GradientKind::Contour, stops) };
        let mut paint = GradientPaint::new(gradient.clone());
        paint.contour = Some(ContourGradient { distance: 5000.0, direction: ContourDirection::Inward, ..Default::default() });
        let stroke = StrokeLayer::new(Paint::Gradient(Box::new(paint)), 1000.0);
        let Paint::Gradient(cut) = EnlargedStroke::new(&line, &stroke, 1000.0).stroke.paint else { panic!("a gradient stays one") };
        assert_eq!(cut.contour().unwrap().distance, ContourGradient::MAX_DISTANCE);
        let swatches = |g: &Gradient| g.stops.iter().map(|s| s.swatch.clone()).collect::<Vec<_>>();
        assert_eq!(swatches(&cut.gradient), swatches(&gradient), "each stop keeps its ink");
        let (own, cut) = (Ramp::new(&gradient, &Color::to_rgb), Ramp::new(&cut.gradient, &Color::to_rgb));
        for distance in [0.0, 0.5, 1.0, 500.0, 1200.0, 2500.0, 4000.0] {
            let (own, cut) = (own.at((distance / 5000.0) as f32), cut.at((distance / 4000.0) as f32));
            let same = own.iter().zip(cut).all(|(a, b)| (a - b).abs() < 1.0 / 255.0);
            assert!(same, "{method:?} at {distance}: {own:?} and {cut:?}");
        }
    }
}

/// The canvas decides at a stroke's own size which inner lobes to trim, where one of a tiny arc is
/// too short to trim.
#[test]
fn an_enlarged_stroke_keeps_the_lobes_it_has_at_its_own_size() {
    let paints_lobe = |size: f64| {
        let enlarged = EnlargedStroke::new(&arc(size), &black(150.0 * size), 4.0 / size);
        let region = enlarged.region(FillRule::NonZero).expect("the arc's stroke has an outline").to_bezpath();
        let paints = |x: f64, y: f64| fill_contains(&region, FillRule::NonZero, Point::new(4.0 * x, 4.0 * y));
        assert!(paints(14.0, 14.0) && paints(-14.0, 14.0) && paints(-14.0, -14.0), "the lobe leaves no hole in the stroke");
        // The lobe past the arc's center shows in the quarter between the caps.
        paints(14.0, -14.0)
    };
    with_trim_inner_lobes(false, || assert!(paints_lobe(1.0), "strokes keep their lobes with trimming off"));
    with_trim_inner_lobes(true, || {
        assert!(!paints_lobe(1.0), "an arc at its size loses the lobe");
        assert!(paints_lobe(5e-6), "a tiny one keeps it");
    });
}

/// The canvas ignores a handle too short to give the path a direction at its own size. An enlarged
/// stroke ignores the same ones, so that its caps face the same way, trimmed or not.
#[test]
fn an_enlarged_stroke_ignores_the_handles_ignored_at_its_own_size() {
    // A handle straight up from the start of a curve that leaves toward the upper right. Where the
    // handle counts, the stroke turns on the spot and paints a wedge behind the slanted cap.
    let from_start = |handle: f64| format!("M0 0 C0 {handle} .05 .02 .1 .02");
    let to_end = |handle: f64| format!("M.1 .02 C.05 .02 0 {handle} 0 0");
    let short_dashes = || StrokeLayer { dash: Some(Dash { pattern: vec![0.001, 0.05], offset: 0.0, align_corners: false }), ..black(0.01) };
    let cases = [
        (from_start(5e-7), black(0.01), false),
        (from_start(1.5e-6), black(0.01), true),
        (to_end(5e-7), black(0.01), false),
        (to_end(1.5e-6), black(0.01), true),
        // Without the handle these are straight.
        ("M0 0 C0 .0000005 .05 0 .1 0".into(), black(0.01), false),
        ("M0 0 C0 .0000015 .05 0 .1 0".into(), black(0.01), true),
        ("M.1 0 C.05 0 0 .0000005 0 0".into(), black(0.01), false),
        // The dash cut from the start of the curve has a much shorter handle than the curve.
        (from_start(4e-6), short_dashes(), false),
    ];
    let (wedge, band) = (Point::new(-0.0029, 0.00196), Point::new(0.0003, 0.00012));
    for trim in [false, true] {
        for (svg, st, counts) in &cases {
            let path = BezPath::from_svg(svg).unwrap();
            let own = with_trim_inner_lobes(trim, || line_outline(&path, st, st.width, 1e-4));
            let enlarged = with_trim_inner_lobes(trim, || EnlargedStroke::new(&path, st, 1000.0).region(FillRule::NonZero)).unwrap().to_bezpath();
            let paints = |p: Point| [own.winding(p) != 0, fill_contains(&enlarged, FillRule::NonZero, Point::new(1000.0 * p.x, 1000.0 * p.y))];
            assert_eq!(paints(band), [true; 2], "{svg}, trimming {trim}: the stroke is painted");
            assert_eq!(paints(wedge), [*counts; 2], "{svg}, trimming {trim}: the wedge at its own size and enlarged");
        }
    }
}

/// A closed curve too small to have directions paints the round turn it paints at its own size, also
/// when it is enlarged past the outline's tolerance.
#[test]
fn an_enlarged_stroke_keeps_a_curve_too_small_to_have_directions() {
    let path = BezPath::from_svg("M0 0 C.0000009 0 0 .0000009 0 0").unwrap();
    let st = black(0.01);
    assert_ne!(line_outline(&path, &st, st.width, 1e-4).winding(Point::new(0.003, 0.0005)), 0, "at its own size");
    let region = EnlargedStroke::new(&path, &st, 20000.0).region(FillRule::NonZero).unwrap().to_bezpath();
    assert!(fill_contains(&region, FillRule::NonZero, Point::new(60.0, 10.0)), "enlarged");
}

/// Each turn of a stroke is decided on its own: one that is trimmed does not trim the others.
#[test]
fn an_enlarged_stroke_trims_only_the_turns_trimmed_at_its_own_size() {
    // Around arcs of radius 0.006 and 0.018, the inner side of a stroke 0.04 wide runs backward by
    // 0.014 and 0.002 for each radian turned: past the cutoff of 0.01, and never past it.
    let mut both = arc(0.0002);
    both.extend((Affine::translate((0.2, 0.0)) * arc(0.0006)).iter());
    let region = with_trim_inner_lobes(true, || EnlargedStroke::new(&both, &black(0.04), 1000.0).region(FillRule::NonZero)).unwrap().to_bezpath();
    let paints = |x: f64, y: f64| fill_contains(&region, FillRule::NonZero, Point::new(x, y));
    assert!(!paints(4.0, -4.0), "the lobe of the tight arc is trimmed");
    assert!(paints(200.6, -0.6), "that of the wide arc stays");
    assert!(paints(200.6, 0.6) && paints(199.4, 0.6), "and leaves no hole in the stroke");
}

/// The canvas outlines a stroke that is shown enlarged at its own size, at a fine tolerance. A lobe
/// too short to trim is painted there as it is with trimming off.
#[test]
fn a_finely_outlined_stroke_paints_the_lobes_too_short_to_trim() {
    // The inner side runs backward by 0.0035 along each quarter turn.
    let (path, st) = (arc(5e-5), black(0.0075));
    let outline = |trim: bool| with_trim_inner_lobes(trim, || line_outline(&path, &st, st.width, 1e-4));
    let (swept, trimmed) = (outline(false), outline(true));
    for (x, y) in [(14.0, 14.0), (30.0, 30.0), (-30.0, -30.0), (14.0, -14.0)] {
        assert_ne!(trimmed.winding(Point::new(5e-5 * x, 5e-5 * y)), 0, "({x}, {y}) is painted");
    }
    assert_eq!(trimmed.elements(), swept.elements());
}

/// The tolerance a stroke is outlined at and the size it is enlarged to do not change which lobes
/// are trimmed, also for one about as long as the cutoff.
#[test]
fn lobes_near_the_cutoff_are_decided_alike_at_every_tolerance_and_size() {
    // A hairpin that turns by half a circle around a point: the inner side of a stroke with half
    // width h runs backward by 3.14 h, or by 2.83 h when it is measured in two steps.
    let hairpin = "M0 0 C1 0 1 .00001 0 .00001";
    // A curve that turns by a right angle next to a handle almost on its start: 1.55 h.
    let hook = "M0 0 C.000005 0 0 .05 0 .1";
    for (svg, half, lobe) in [(hairpin, 0.0033, false), (hairpin, 0.004, true), (hook, 0.0067, true)] {
        let path = BezPath::from_svg(svg).unwrap();
        let style = |scale: f64| kurbo::Stroke::new(2.0 * half * scale);
        for tol in [OUTLINE_TOL, 1e-4] {
            assert_eq!(expand_lobes(&path, &style(1.0), tol, true).1, lobe, "{svg}, half width {half} at {tol}");
        }
        let enlarged = with_enlarged_lobe_cutoff(1000.0, || expand_lobes(&(Affine::scale(1000.0) * &path), &style(1000.0), OUTLINE_TOL, true).1);
        assert_eq!(enlarged, lobe, "{svg}, half width {half}, enlarged");
    }
}
