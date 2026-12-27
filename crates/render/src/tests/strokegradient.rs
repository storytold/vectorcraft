//! Gradients along and across strokes: positions along the path and across the stroke, no seams
//! between the slices, translucent stops painted once.

use craft_geom::PathData;
use vectorcraft_color::{Color, Gradient, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, StrokeGradientMode, StrokeLayer};

use crate::*;

const SIZE: u32 = 200;

/// `bp` stroked 20 pt with `g` laid `mode`, on a 200×200 page (white, or transparent).
fn render(bp: &BezPath, g: Gradient, mode: StrokeGradientMode, white: bool) -> Rendered {
    let background = white.then_some([255, 255, 255, 255]);
    render_with(bp, g, mode, &RenderOptions { background, ..Default::default() })
}

/// [`render`] with the options `opts`.
fn render_with(bp: &BezPath, g: Gradient, mode: StrokeGradientMode, opts: &RenderOptions) -> Rendered {
    let mut st = StrokeLayer::new(Paint::Gradient(Box::new(GradientPaint::new(g))), 20.0);
    st.gradient_mode = mode;
    let mut d = Document::new(SIZE as f64, SIZE as f64);
    let n = Node::path(d.alloc_id(), PathData::from_bezpath(bp), Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    Renderer::new().render(&d, SIZE, SIZE, Affine::IDENTITY, opts)
}

fn line(a: (f64, f64), b: (f64, f64)) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(a);
    p.line_to(b);
    p
}

/// Grey level (0..1) at the centre of pixel (x, y).
fn grey(img: &Rendered, x: f64, y: f64) -> f64 {
    img.pixel(x as u32, y as u32)[0] as f64 / 255.0
}

#[test]
fn along_a_quarter_of_the_length_is_a_quarter_of_the_gradient_in_any_direction() {
    for (a, b) in [((20.0, 100.0), (180.0, 100.0)), ((100.0, 180.0), (100.0, 20.0)), ((30.0, 30.0), (170.0, 170.0))] {
        let img = render(&line(a, b), Gradient::default(), StrokeGradientMode::Along, true);
        for (f, off) in [(0.25, 0.0), (0.25, 6.0), (0.75, -6.0), (0.5, 0.0)] {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = (dx * dx + dy * dy).sqrt();
            let (x, y) = (a.0 + dx * f - dy / len * off, a.1 + dy * f + dx / len * off);
            let want = 1.0 - f;
            assert!((grey(&img, x, y) - want).abs() < 0.03, "{a:?}→{b:?} at {f}: {} vs {want}", grey(&img, x, y));
        }
    }
}

/// A gradient that reflects twice runs its stops twice along the stroke, the second run
/// backwards.
#[test]
fn along_a_reflecting_gradient_runs_its_stops_that_many_times() {
    let g = Gradient { spread: vectorcraft_color::GradientSpread::Reflect, repeats: 2, ..Gradient::default() };
    let img = render(&line((20.0, 100.0), (180.0, 100.0)), g, StrokeGradientMode::Along, true);
    for (f, want) in [(0.125, 0.75), (0.375, 0.25), (0.625, 0.25), (0.875, 0.75)] {
        let x = 20.0 + 160.0 * f;
        assert!((grey(&img, x, 100.0) - want).abs() < 0.03, "at {f}: {} vs {want}", grey(&img, x, 100.0));
    }
}

/// Runs with more Smooth midpoints between two process swatches than one gradient draws Smooth
/// still show their curves along a stroke, drawn as on the canvas or with rich black.
#[test]
fn along_a_repeating_gradient_keeps_smooth_midpoints_between_swatches() {
    // 129 short spans up to 0.2, then one from black to white, twice along the stroke.
    let stops = (0..=130u8).map(|i| {
        let (name, color) = if i.is_multiple_of(2) { ("Snow", Color::WHITE) } else { ("Coal", Color::BLACK) };
        let offset = if i == 130 { 1.0 } else { 0.2 * f32::from(i) / 129.0 };
        GradientStop { midpoint: 0.8, swatch: Some(name.into()), ..GradientStop::new(offset, color) }
    });
    let g = Gradient {
        spread: vectorcraft_color::GradientSpread::Repeat,
        repeats: 2,
        midpoints: vectorcraft_color::MidpointCurve::Smooth,
        ..Gradient::new(vectorcraft_color::GradientKind::Linear, stops.collect())
    };
    for rich_black in [false, true] {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), rich_black, ..Default::default() };
        let img = render_with(&line((20.0, 100.0), (180.0, 100.0)), g.clone(), StrokeGradientMode::Along, &opts);
        for run in [0.0, 80.0] {
            // Halfway from black to white the curve shows 0.116, where straight lines show 0.31.
            let x = 20.0 + run + 80.0 * 0.6;
            assert!((grey(&img, x, 100.0) - 0.116).abs() < 0.03, "rich black {rich_black}, at {x}: {}", grey(&img, x, 100.0));
        }
    }
}

#[test]
fn across_runs_from_the_left_edge_to_the_right() {
    // Travelling right, the left edge is the top one (y 90), the right edge the bottom (y 110).
    let img = render(&line((20.0, 100.0), (180.0, 100.0)), Gradient::default(), StrokeGradientMode::Across, true);
    for (y, want) in [(91.0, 0.925), (95.0, 0.725), (100.0, 0.475), (108.0, 0.075)] {
        for x in [40.0, 100.0, 160.0] {
            assert!((grey(&img, x, y) - want).abs() < 0.03, "({x}, {y}): {} vs {want}", grey(&img, x, y));
        }
    }
    // Within (the default) the gradient lies on the page: left to right here.
    let within = render(&line((20.0, 100.0), (180.0, 100.0)), Gradient::default(), StrokeGradientMode::Within, true);
    assert!(grey(&within, 40.0, 91.0) > grey(&within, 160.0, 91.0) + 0.5);
}

/// At the corner a closed path starts at, an across gradient keeps its colors from the sides to the
/// miter's diagonal, and an along gradient starts on one side of the diagonal and ends on the other.
#[test]
fn a_gradient_meets_itself_on_the_diagonal_of_a_corner() {
    let mut square = line((60.0, 60.0), (140.0, 60.0));
    square.line_to((140.0, 140.0));
    square.line_to((60.0, 140.0));
    square.close_path();
    // Outside the corner at (60, 60), the left edge, which is white.
    let across = render(&square, Gradient::default(), StrokeGradientMode::Across, true);
    let beside = grey(&across, 80.0, 52.0);
    for (x, y) in [(58.0, 52.0), (54.0, 52.0), (52.0, 54.0), (52.0, 58.0)] {
        assert!((grey(&across, x, y) - beside).abs() < 0.02, "({x}, {y}): {} vs {beside} beside the corner", grey(&across, x, y));
    }
    let along = render(&square, Gradient::default(), StrokeGradientMode::Along, true);
    for (x, y, want) in [(58.0, 52.0, 1.0), (55.0, 52.0, 1.0), (52.0, 55.0, 0.0), (52.0, 58.0, 0.0)] {
        assert!((grey(&along, x, y) - want).abs() < 0.02, "({x}, {y}): {} vs {want}", grey(&along, x, y));
    }
}

#[test]
fn slices_meet_without_seams_and_translucent_stops_paint_once() {
    let circle = kurbo::Circle::new((100.0, 100.0), 60.0).to_path(0.01);
    let mut half = Gradient::default();
    for s in &mut half.stops {
        s.opacity = 0.5;
    }
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        let solid = render(&circle, Gradient::default(), mode, false);
        let translucent = render(&circle, half.clone(), mode, false);
        for k in 0..720 {
            let a = k as f64 * std::f64::consts::TAU / 720.0;
            for r in [55.0, 60.0, 65.0] {
                let (x, y) = (100.0 + r * a.cos(), 100.0 + r * a.sin());
                assert_eq!(solid.pixel(x as u32, y as u32)[3], 255, "{mode:?}: a seam at ({x:.1}, {y:.1})");
                let alpha = translucent.pixel(x as u32, y as u32)[3] as i32;
                assert!((alpha - 128).abs() <= 2, "{mode:?}: alpha {alpha} at ({x:.1}, {y:.1})");
            }
        }
    }
}

#[test]
fn corners_and_tight_turns_have_no_holes() {
    let mut corner = line((40.0, 40.0), (160.0, 40.0));
    corner.line_to((160.0, 160.0));
    corner.line_to((60.0, 120.0));
    let tight = kurbo::Circle::new((100.0, 100.0), 6.0).to_path(0.01);
    let mut half = Gradient::default();
    for s in &mut half.stops {
        s.opacity = 0.5;
    }
    for mode in [StrokeGradientMode::Within, StrokeGradientMode::Along, StrokeGradientMode::Across] {
        for (bp, probes) in [
            (
                &corner,
                vec![(160.0, 40.0), (156.0, 36.0), (165.0, 45.0), (163.0, 37.0), (157.0, 43.0), (160.0, 160.0), (166.0, 158.0), (152.0, 157.0)],
            ),
            // The stroke's inside edge folds over the centre: a 4 pt hole stays there.
            (&tight, vec![(105.5, 100.0), (95.0, 103.0), (108.0, 100.0), (100.0, 113.0), (91.0, 92.0), (100.0, 94.0)]),
        ] {
            let solid = render(bp, Gradient::default(), mode, false);
            let translucent = render(bp, half.clone(), mode, false);
            for (x, y) in probes {
                assert_eq!(solid.pixel(x as u32, y as u32)[3], 255, "{mode:?}: a hole at ({x}, {y})");
                let alpha = translucent.pixel(x as u32, y as u32)[3] as i32;
                assert!((alpha - 128).abs() <= 2, "{mode:?}: alpha {alpha} at ({x}, {y})");
            }
        }
    }
}
