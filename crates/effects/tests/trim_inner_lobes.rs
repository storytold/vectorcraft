//! Trim Inner Stroke Lobes on Tight Curves: the canvas outline, Outline Stroke, the writers and
//! width profile strokes all leave out the lobe past the center of a tight arc while the setting is
//! on, and paint it again once it is off. One test in its own process, since the setting holds for
//! the whole process.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::f64::consts::PI;

use craft_geom::{FillRule, PathData};
use kurbo::{BezPath, Point, Shape};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Dash, LineCap, StrokeLayer, WidthProfile};
use vectorcraft_effects::stroke::{
    WrittenShape, for_writer, is_plain_along, line_outline, line_outline_untrimmed, outline_region, outline_region_untrimmed, set_trim_inner_lobes,
    trims_inner_lobes,
};

/// Turns the setting off again when the test ends, also when it fails.
struct Off;

impl Drop for Off {
    fn drop(&mut self) {
        set_trim_inner_lobes(false);
    }
}

/// A three-quarter arc of radius `r` about the origin, from the positive x axis through positive y.
fn arc(r: f64) -> BezPath {
    let mut path = BezPath::new();
    path.move_to((r, 0.0));
    kurbo::Arc::new(Point::ZERO, (r, r), 0.0, 1.5 * PI, 0.0).to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    path
}

/// What the writers fill for `st` along `path`, or `None` for a plain stroke.
fn written(path: &BezPath, st: &StrokeLayer) -> Option<BezPath> {
    match for_writer(path, FillRule::NonZero, st).shape {
        WrittenShape::Stroke { .. } => None,
        WrittenShape::Fill(fills) => Some(fills.into_iter().fold(BezPath::new(), |mut all, f| {
            all.extend(f.iter());
            all
        })),
    }
}

#[test]
fn every_stroke_outline_follows_the_trim_setting() {
    let _off = Off;
    // A 150 pt stroke along an arc of radius 30: its lobe past the center has a radius of 45, and
    // shows in the quarter between the caps.
    let path = arc(30.0);
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    st.cap = LineCap::Butt;
    let profiled = StrokeLayer { profile: Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }), ..st.clone() };
    let dashed = StrokeLayer { dash: Some(Dash { pattern: vec![60.0, 10.0], offset: 0.0, align_corners: false }), ..st.clone() };
    let at = |d: f64, turn: f64| Point::new(d * (turn * PI).cos(), d * (turn * PI).sin());
    let (lobe, band) = (at(20.0, 1.75), at(60.0, 0.75));
    let paints = |outline: &BezPath, p: Point| outline.winding(p) != 0;
    let region = |st: &StrokeLayer| outline_region(&PathData::from_bezpath(&path), FillRule::NonZero, st).to_bezpath();

    assert!(!trims_inner_lobes(), "off by default");
    let canvas_off = line_outline(&path, &st, 150.0, 0.05);
    for (name, outline) in
        [("canvas", &canvas_off), ("Outline Stroke", &region(&st)), ("width profile", &line_outline(&path, &profiled, 150.0, 0.05))]
    {
        assert!(paints(outline, lobe) && paints(outline, band), "off, {name} paints the lobe and the band");
    }
    assert!(is_plain_along(&path, &st) && written(&path, &st).is_none(), "off, the writers draw a plain stroke");
    assert!(written(&path, &dashed).is_none(), "and a plain dashed stroke");

    set_trim_inner_lobes(true);
    assert!(trims_inner_lobes());
    let outlines = [
        ("canvas", line_outline(&path, &st, 150.0, 0.05)),
        ("Outline Stroke", region(&st)),
        ("width profile", line_outline(&path, &profiled, 150.0, 0.05)),
        ("Outline Stroke of the width profile", region(&profiled)),
        ("written", written(&path, &st).expect("the writers fill the trimmed outline")),
    ];
    for (name, outline) in &outlines {
        assert!(!paints(outline, lobe), "on, {name} leaves out the lobe");
        assert!(paints(outline, band), "on, {name} paints the band");
    }
    assert!(!is_plain_along(&path, &st), "a plain stroke with a lobe is no longer plain");
    let dashes = written(&path, &dashed).expect("the writers fill a dashed stroke with a lobe");
    assert!(!paints(&dashes, lobe), "the dashes leave out the lobe too");
    assert!(is_plain_along(&arc(150.0), &st), "an arc with room for the stroke stays plain");
    assert!(paints(&line_outline_untrimmed(&path, &st, 150.0, 0.05), lobe), "a file's own stroke geometry keeps the lobe");
    let file_region = outline_region_untrimmed(&PathData::from_bezpath(&path), FillRule::NonZero, &st).to_bezpath();
    assert!(paints(&file_region, lobe) && paints(&file_region, band), "and so does its outlined region");

    set_trim_inner_lobes(false);
    assert_eq!(line_outline(&path, &st, 150.0, 0.05).elements(), canvas_off.elements(), "off again, the outline is as before");
}
