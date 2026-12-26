//! Which lines under a transform that stretches one stroke can draw, and the outline of the others.

use kurbo::{Affine, BezPath, Rect, Shape};
use vectorcraft_color::Paint;

use super::stretched::{FileLine, HAIRLINE, dashed_lines_measured, shown_scale, stretch};
use crate::{Dash, LineCap, StrokeLayer};

/// A 2 pt line with butt caps under `xf`.
fn line(xf: Affine) -> FileLine {
    FileLine { xf, width: 2.0, cap: LineCap::Butt, dashed: false, enlarged: 1.0 }
}

fn path(svg: &str) -> BezPath {
    BezPath::from_svg(svg).unwrap()
}

#[test]
fn a_transform_stretches_when_it_scales_unlike_in_two_directions() {
    let wide = Affine::rotate(0.4) * Affine::scale_non_uniform(4.0, 1.0);
    assert!(stretch(wide).is_some_and(|most| (most - 4.0).abs() < 1e-9));
    for xf in [Affine::rotate(0.4) * Affine::scale(3.0), Affine::FLIP_Y, Affine::scale_non_uniform(4.0, 0.0), Affine::scale(f64::NAN)] {
        assert_eq!(stretch(xf), None, "{xf:?}");
    }
}

#[test]
fn straight_lines_of_one_weight_are_strokes_and_others_are_not() {
    let wide = line(Affine::scale_non_uniform(4.0, 1.0));
    let close = |got: Option<(f64, f64)>, want: (f64, f64)| got.is_some_and(|(w, d)| (w - want.0).abs() < 1e-9 && (d - want.1).abs() < 1e-9);
    assert!(close(wide.one_weight(&path("M0 0V10M20 0V10")), (4.0, 1.0)), "upright lines");
    assert!(close(wide.one_weight(&path("M0 0H10")), (1.0, 4.0)), "a level line");
    // Points along a line, two of them in one place, leave it one straight line.
    for svg in ["M0 0L0 10L0 20", "M0 0L0 0L0 10L0 10L0 20", "M0 0L0 10L0 20M20 20L20 10L20 0"] {
        assert!(close(wide.one_weight(&path(svg)), (4.0, 1.0)), "{svg}");
    }
    // Lines of two weights, a slanted one, a corner, a turn back and a curve.
    for svg in ["M0 0V10M0 0H10", "M0 0L10 10", "M0 0V10H10", "M0 0V10V5", "M0 0Q0 10 10 10"] {
        assert_eq!(wide.one_weight(&path(svg)), None, "{svg}");
    }
    // Caps and dashes end with the line only when it is a butt one, or too thin for its cap to show.
    let round = FileLine { cap: LineCap::Round, ..wide };
    assert_eq!(round.one_weight(&path("M0 0V10")), None);
    assert!(close(FileLine { width: HAIRLINE / 4.0, ..round }.one_weight(&path("M0 0V10")), (4.0, 1.0)));
    // Nearly even: the line is close enough to a stroke of the mean weight, its dashes are not.
    let nearly = line(Affine::scale_non_uniform(2.0, 2.004));
    let mean = 4.008f64.sqrt();
    assert!(close(nearly.one_weight(&path("M0 0L10 10")), (mean, mean)));
    assert_eq!(FileLine { dashed: true, ..nearly }.one_weight(&path("M0 0L10 10")), None);
    // Shown 100 times larger, neither is the line.
    assert_eq!(FileLine { enlarged: 100.0, ..nearly }.one_weight(&path("M0 0L10 10")), None);
}

#[test]
fn an_outline_reaches_as_far_as_the_transform_takes_the_line() {
    let square = path("M20 20H80V80H20Z");
    for enlarged in [1.0, 64.0] {
        let wide = FileLine { enlarged, ..line(Affine::scale_non_uniform(4.0, 1.0)) };
        let mut st = StrokeLayer::new(Paint::None, wide.width * wide.outline_scale());
        let (outline, work) = wide.outline(&square, st.clone(), true).unwrap();
        let b = outline.bounding_box();
        let want = Rect::new(16.0, 19.0, 84.0, 81.0);
        assert!([b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().all(|d| d.abs() < 0.02), "{b:?}");
        assert!(work >= outline.elements().len());
        // Too many dashes to cut: no outline within limits, an undashed one without them.
        st.dash = Some(Dash { pattern: vec![1e-5, 1e-5], ..Default::default() });
        let dashed = FileLine { dashed: true, ..wide };
        assert!(dashed.outline(&square, st.clone(), true).is_none());
        assert_eq!(dashed.outline(&square, st, false).map(|(o, _)| o), Some(outline));
    }
}

#[test]
fn a_line_in_the_gap_of_a_long_dash_pattern_counts_its_dashes() {
    let wide = line(Affine::scale_non_uniform(4.0, 1.0));
    let mut st = StrokeLayer::new(Paint::None, wide.width * wide.outline_scale());
    // Each of the three subpaths starts the pattern again, in its first gap.
    st.dash = Some(Dash { pattern: [1.0, 1000.0].repeat(50), offset: 10.0, ..Default::default() });
    let (outline, work) = FileLine { dashed: true, ..wide }.outline(&path("M0 0L4 4M9 0L13 4M18 0L22 4"), st, true).unwrap();
    assert!(outline.elements().is_empty(), "{outline:?}");
    assert!(work >= 3 * 100, "{work}");
}

/// A pattern of one entry has half as many dashes for its periods, so the limit on dashes alone
/// would let such a line through.
#[test]
fn a_line_is_not_outlined_undashed_within_limits() {
    let wide = FileLine { dashed: true, ..line(Affine::scale_non_uniform(4.0, 1.0)) };
    let mut st = StrokeLayer::new(Paint::None, wide.width * wide.outline_scale());
    st.dash = Some(Dash { pattern: vec![0.1 * wide.outline_scale()], ..Default::default() });
    let down = path("M0 0V15000");
    assert!(wide.outline(&down, st.clone(), true).is_none(), "150,000 periods");
    assert!(wide.outline(&path("M0 0V1500"), st, true).is_some(), "15,000 periods");
}

/// The length of a line, which counts its dashes, is measured only when its curves are near enough
/// and, within limits, few enough to outline: the work of measuring a curve grows with its size.
#[test]
fn curves_out_of_the_limits_are_not_measured_for_their_dashes() {
    let wide = FileLine { dashed: true, ..line(Affine::scale_non_uniform(4.0, 1.0)) };
    let mut st = StrokeLayer::new(Paint::None, wide.width * wide.outline_scale());
    let dash = 5.0 * wide.outline_scale();
    st.dash = Some(Dash { pattern: vec![dash, dash], ..Default::default() });
    // How many lines were measured, and whether there is an outline.
    let measured = |svg: &str, within_limits: bool| {
        let before = dashed_lines_measured();
        let outline = wide.outline(&path(svg), st.clone(), within_limits);
        (dashed_lines_measured() - before, outline.is_some())
    };
    let near = "M20 50C20 80 80 80 80 50";
    assert_eq!(measured(near, true), (1, true));
    assert_eq!(measured("M0 0C4e6 0 4e6 3e6 0 2e6", true), (0, false));
    assert_eq!(measured(&format!("M20 50{}", "C20 80 80 80 80 50C80 20 20 20 20 50".repeat(10_000)), true), (0, false));
    assert_eq!(measured(near, false), (1, true));
    assert_eq!(measured("M0 0C4e6 0 4e6 3e6 0 2e6", false), (1, true));
    assert_eq!(measured("M0 0C4e15 0 4e15 3e15 0 2e15", false), (0, true));
    // A straight line is measured at once however long it is, beside a near curve too.
    assert_eq!(measured(&format!("{near}L8e6 50"), false), (1, true));
}

#[test]
fn a_line_with_too_many_corners_has_no_outline_within_limits() {
    let wide = line(Affine::scale_non_uniform(4.0, 1.0));
    let zigzag = |n: i32| (0..n).map(|i| kurbo::Point::new(f64::from(i), f64::from(i % 2))).collect::<Vec<_>>();
    let outlined = |n: i32| {
        let mut bp = BezPath::new();
        for (i, p) in zigzag(n).into_iter().enumerate() {
            if i == 0 { bp.move_to(p) } else { bp.line_to(p) }
        }
        wide.outline(&bp, StrokeLayer::new(Paint::None, wide.width * wide.outline_scale()), true).is_some()
    };
    assert!(outlined(1000));
    assert!(!outlined(200_000));
}

#[test]
fn patterns_shown_at_nearly_one_size_have_one_scale() {
    assert_eq!([0.5, 1.0, 1.5, 2.0, 100.0].map(|s| shown_scale(1.0, Affine::scale(s))), [1.0, 1.0, 2.0, 2.0, 128.0]);
    assert_eq!(shown_scale(8.0, Affine::scale(f64::INFINITY)), 8.0);
}
