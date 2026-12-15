use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, shapes};
use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Document};
use vectorcraft_testkit::fixtures::DocBuilder;
use vectorcraft_testkit::raster::{Image, render_view};

fn rectangle(direction: ContourDirection, stroke: bool) -> Document {
    let mut doc = DocBuilder::new(100.0, 100.0);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint =
        Paint::Gradient(Box::new(GradientPaint { contour: Some(ContourGradient { direction, distance: 10.0 }), ..GradientPaint::new(gradient) }));
    let appearance = if stroke { Appearance::basic(Paint::None, paint, 24.0) } else { Appearance::basic(paint, Paint::None, 0.0) };
    doc.path(shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), appearance, |_| {});
    doc.build()
}

#[test]
fn inward_reaches_the_last_stop_at_the_same_distance_from_every_edge() {
    let image = render_view(&rectangle(ContourDirection::Inward, false), 100, 100);
    for [(near_x, near_y), (set_x, set_y)] in [[(26, 50), (37, 50)], [(73, 50), (62, 50)], [(50, 26), (50, 37)], [(50, 73), (50, 62)]] {
        assert!(image.over_white(near_x, near_y)[0] < 80, "first stop beside edge at ({near_x}, {near_y})");
        assert!(image.over_white(set_x, set_y)[0] > 245, "last stop past distance at ({set_x}, {set_y})");
    }
}

#[test]
fn outward_falloff_stays_visible_past_the_geometry_and_stops_at_its_distance() {
    let image = render_view(&rectangle(ContourDirection::Outward, false), 100, 100);
    let shade = |x| image.over_white(x, 50)[0];
    assert!(shade(20) < shade(17) && shade(17) < shade(12), "falloff outside the left edge");
    assert_eq!(shade(12), shade(8), "blank past the chosen distance");
    assert!(shade(25) < shade(20), "the interior takes the first stop");
}

#[test]
fn contour_stroke_grades_from_both_edges_of_its_outline() {
    let image = render_view(&rectangle(ContourDirection::Inward, true), 100, 100);
    let shade = |x| image.over_white(x, 51)[0];
    assert!(shade(14) < shade(25), "the outside edge starts the ramp");
    assert!(shade(35) < shade(25), "the inside edge starts the ramp");
    assert!(shade(38) > shade(35), "the unpainted interior is outside the stroke");
}

#[test]
fn contours_follow_holes_only_when_the_fill_rule_creates_them() {
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut outline = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    outline.subpaths.extend(shapes::rectangle(Rect::new(34.0, 34.0, 66.0, 66.0)).subpaths);
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let mut doc = DocBuilder::new(100.0, 100.0);
        doc.path(outline.clone(), Appearance::basic(paint.clone(), Paint::None, 0.0), |n| {
            if let vectorcraft_doc::NodeKind::Path { rule: current, .. } = &mut n.kind {
                *current = rule;
            }
        });
        let image = render_view(&doc.build(), 100, 100);
        let adjacent = image.over_white(32, 50)[0];
        if rule == FillRule::NonZero {
            assert!(adjacent > 245, "the invisible inner path does not restart the ramp");
        } else {
            assert!(adjacent < 80, "the visible hole starts its own ramp");
            assert!(image.over_white(50, 50)[0] > 245, "the hole is clear");
        }
    }
}

#[test]
fn over_budget_contour_reports_its_solid_fallback() {
    let mut points: Vec<Point> = (0..5000).map(|i| Point::new(20.0 + 60.0 * f64::from(i) / 5000.0, 20.0)).collect();
    points.extend([Point::new(80.0, 20.0), Point::new(80.0, 80.0), Point::new(20.0, 80.0)]);
    let outline = PathData::single(SubPath::polyline(&points, true));
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut doc = DocBuilder::new(100.0, 100.0);
    doc.path(outline, Appearance::basic(paint, Paint::None, 0.0), |_| {});
    let mut renderer = vectorcraft_render::Renderer::new();
    let image = renderer.render(&doc.build(), 100, 100, Affine::IDENTITY, &Default::default());
    assert!(renderer.stats.contour_fallbacks > 0, "callers can identify the substituted paint");
    let image = Image { width: image.width, height: image.height, rgba: image.pixels };
    assert!(image.over_white(50, 50)[0] < 30, "the artwork displays its first stop");
}
