use craft_geom::{Affine, Vec2};

use super::*;

const CANVAS: ScreenRect = ScreenRect { min: Pos2::ZERO, max: Pos2::new(200.0, 160.0) };

fn quad(x: f64, y: f64, width: f64, height: f64) -> [Point; 4] {
    [(x, y), (x + width, y), (x + width, y + height), (x, y + height)].map(Point::from)
}

fn region(quads: &[[Point; 4]]) -> Region {
    Region::new(quads.iter().copied(), CANVAS).unwrap()
}

#[test]
fn inversion_keeps_the_tint_when_the_outline_exceeds_the_limit() {
    use craft::ui::canvas::{CanvasSpace, with_canvas_space};
    use craft::ui::contract::Show as _;
    use craft::ui::testing::Frames;
    use egui::{Color32, Shape};

    const INVERTED: Color32 = Color32::from_rgb(1, 254, 3);
    let invert: InvertTriangles = Arc::new(|_, triangles| Shape::rect_filled(ScreenRect::from_points(triangles.as_flattened()), 0.0, INVERTED));
    let view = CanvasView::new(CANVAS, Point::new(100.0, 80.0), 1.0);
    let quads: Vec<_> = (0..5100).map(|i| quad(2.0 + 2.0 * f64::from(i % 85), 2.0 + 2.0 * f64::from(i / 85), 1.0, 1.0)).collect();
    assert!(region(&quads).rim.len() > MAX_OUTLINE_SEGMENTS);

    let mut frames = Frames::new();
    let mut paint_selection = |quads: &[[Point; 4]]| {
        let overlays: Vec<_> = quads.iter().map(|&quad| Overlay::TextSelection { quad }).collect();
        frames.frame_shapes(|ui| {
            with_canvas_space(ui, CanvasSpace::new(view, 1.0), |ui| {
                SelectedText::new(&overlays, &invert).show_at(ui, CANVAS);
            });
        })
    };
    let small = paint_selection(&quads[..3]);
    assert!(small.iter().any(|shape| matches!(shape, Shape::Rect(rect) if rect.fill == INVERTED)));

    let large = paint_selection(&quads);
    let [r, g, b, a] = TINT;
    let tint = Color32::from_rgba_unmultiplied(r, g, b, a);
    assert!(!large.is_empty(), "the large selection still paints");
    assert!(
        large.iter().all(|shape| matches!(shape, Shape::Mesh(mesh) if mesh.vertices.iter().any(|v| v.color == tint))),
        "the large selection paints only the tint"
    );
}

/// The tint covers the marks a tool lists before the selected text, such as the path that type runs along, and lies
/// under the marks listed after it. Inverted text lies under all of them.
#[test]
fn the_tint_keeps_its_place_among_the_tools_marks() {
    use craft::ui::canvas::{CanvasSpace, with_canvas_space};
    use craft::ui::primitives::PaintSlot;
    use craft::ui::testing::Frames;
    use craft_geom::Shape as _;
    use egui::{Color32, Shape, epaint::ColorMode};

    const INVERTED: Color32 = Color32::from_rgb(1, 254, 3);
    const BEFORE: [u8; 3] = [200, 10, 20];
    const AFTER: [u8; 3] = [20, 10, 200];
    let line = |color| {
        let path = craft_geom::Line::new((20.0, 40.0), (120.0, 40.0)).to_path(0.1);
        Overlay::Path { path, color, width: 1.0, dashed: false }
    };
    let overlays = [line(BEFORE), Overlay::TextSelection { quad: quad(30.0, 30.0, 60.0, 20.0) }, line(AFTER)];
    let space = CanvasSpace::new(CanvasView::new(CANVAS, Point::new(100.0, 80.0), 1.0), 1.0);
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.services.invert_triangles =
        Some(Arc::new(|_, triangles| Shape::rect_filled(ScreenRect::from_points(triangles.as_flattened()), 0.0, INVERTED)));
    let [r, g, b, a] = TINT;
    let tint = Color32::from_rgba_unmultiplied(r, g, b, a);
    let [before, after] = [BEFORE, AFTER].map(|[r, g, b]| Color32::from_rgb(r, g, b));
    for (preference, expected) in [(false, [before, tint, after]), (true, [INVERTED, before, after])] {
        app.session.prefs.invert_text_selection = preference;
        let shapes = Frames::new().frame_shapes(|ui| {
            with_canvas_space(ui, space, |ui| {
                let text_inversion = PaintSlot::reserve(ui.painter());
                super::super::overlays::show(&app, ui, &space, &overlays, &[], text_inversion);
            });
        });
        let mut order: Vec<Color32> = shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Mesh(mesh) => mesh.vertices.iter().map(|v| v.color).find(|c| [tint, before, after].contains(c)),
                Shape::Rect(rect) => Some(rect.fill),
                Shape::LineSegment { stroke, .. } => Some(stroke.color),
                Shape::Path(path) => match path.stroke.color {
                    ColorMode::Solid(color) => Some(color),
                    ColorMode::UV(_) => None,
                },
                _ => None,
            })
            .filter(|color| [tint, INVERTED, before, after].contains(color))
            .collect();
        order.dedup();
        assert_eq!(order, expected, "preference {preference}");
    }
}

#[test]
fn narrow_end_to_end_quads_keep_their_long_outline_edges() {
    let first = quad(20.0, 10.0, 0.0005, 100.0);
    let second = quad(20.0, 110.0, 0.0005, 100.0);
    let canvas = CANVAS.with_max_y(220.0);
    let region = Region::new([first, second].into_iter(), canvas).unwrap();
    assert!(length(&region) > 399.0, "both quads keep both long sides");
}

/// Is `p` inside the convex `polygon`, whichever way its corners run?
fn inside(polygon: &[Point], p: Point) -> bool {
    let sides: Vec<f64> = edges(polygon, 0.0).map(|(a, b)| side(a, b, p)).collect();
    sides.iter().all(|d| *d > 0.0) || sides.iter().all(|d| *d < 0.0)
}

fn length(region: &Region) -> f32 {
    region.rim.iter().map(|[a, b]| a.distance(*b)).sum()
}

/// Every point of the canvas inside a quad is in one triangle, and every other point is in none. No line around the
/// region runs through the inside of a quad.
fn assert_covered_once(quads: &[[Point; 4]]) {
    let region = region(quads);
    let triangles: Vec<[Point; 3]> = region.triangles.iter().map(|t| t.map(|p| Point::new(f64::from(p.x), f64::from(p.y)))).collect();
    // The steps keep the points off the edges of the quads.
    for (i, j) in (0..61).flat_map(|i| (0..53).map(move |j| (i, j))) {
        let p = Point::new(0.137 + 3.271 * f64::from(i), 0.291 + 3.013 * f64::from(j));
        let expected = usize::from(quads.iter().any(|q| inside(q, p)));
        assert_eq!(triangles.iter().filter(|t| inside(*t, p)).count(), expected, "{p:?} in {quads:?}");
    }
    for [a, b] in &region.rim {
        let middle = Point::new(f64::from(a.x + b.x) / 2.0, f64::from(a.y + b.y) / 2.0);
        // A little off the line on both sides, so a point on a quad's own edge does not count.
        let off = Vec2::new(f64::from(a.y - b.y), f64::from(b.x - a.x)).normalize() * 0.02;
        assert!(!quads.iter().any(|q| inside(q, middle + off) && inside(q, middle - off)), "{a:?} to {b:?} in {quads:?}");
    }
}

fn assert_matching_edges_and_area(quads: &[[Point; 4]], union_area: f64) {
    let region = region(quads);
    let triangles: Vec<_> = region.triangles.iter().map(|t| t.map(|p| Point::new(f64::from(p.x), f64::from(p.y)))).collect();
    // Allow for conversion to f32 screen points when checking whether a corner lies on an edge.
    let tolerance = 2e-5;
    for triangle in &triangles {
        for (a, b) in edges(triangle, 0.0) {
            let length = a.distance(b);
            let along = (b - a) / length;
            for &corner in triangles.iter().flatten() {
                let distance = (corner - a).dot(along);
                assert!(
                    !(distance > tolerance && distance < length - tolerance && side(a, b, corner).abs() <= tolerance),
                    "corner {corner:?} lies inside edge {a:?} to {b:?}"
                );
            }
        }
    }
    let area: f64 = triangles.iter().map(|&[a, b, c]| (b - a).cross(c - a).abs() / 2.0).sum();
    assert!((area - union_area).abs() < 1e-3, "{area} should cover {union_area}");
}

#[test]
fn turned_quads_share_edge_segments() {
    let center = Point::new(85.0, 60.0);
    let turn = Affine::rotate_about(30.0_f64.to_radians(), center);
    let first = quad(40.0, 60.0, 80.0, 20.0).map(|p| turn * p);
    let second = quad(73.0, 52.0, 24.0, 16.0).map(|p| turn * (turn * p));
    // The first quad's edge passes through the center of the second, covering half its area.
    assert_matching_edges_and_area(&[first, second], 80.0 * 20.0 + 24.0 * 16.0 / 2.0);
}

#[test]
fn three_quads_share_edge_segments() {
    let first = quad(40.0, 60.0, 80.0, 20.0);
    let second = quad(65.0, 50.0, 30.0, 20.0);
    let third = quad(80.0, 45.0, 30.0, 30.0);
    // The second adds a strip above the first. The third adds a strip above the second and a piece to its right.
    let union_area = 80.0 * 20.0 + 30.0 * 10.0 + 30.0 * 5.0 + 15.0 * 10.0;
    assert_matching_edges_and_area(&[first, second, third], union_area);
}

/// Lines set closer than their height, each a quad: the overlap is inverted once and the outline goes around both.
#[test]
fn overlapping_quads_are_covered_once() {
    let lines = [quad(20.0, 20.0, 100.0, 20.0), quad(20.0, 35.0, 80.0, 20.0)];
    assert_covered_once(&lines);
    assert!((length(&region(&lines)) - 270.0).abs() < 0.1, "around the union: {:?}", region(&lines).rim);
    let cross = [quad(20.0, 60.0, 120.0, 20.0), quad(70.0, 20.0, 20.0, 100.0), quad(60.0, 50.0, 40.0, 40.0)];
    assert_covered_once(&cross);
}

#[test]
fn overlap_narrower_than_touch_is_covered_once() {
    let overlap = TOUCH / 2.0;
    let height = 16.0;
    let region = region(&[quad(0.0, 0.0, 1.0, height), quad(1.0 - overlap, 0.0, 1.0, height)]);
    let area: f64 = region
        .triangles
        .iter()
        .map(|triangle| {
            let [a, b, c] = triangle.map(|p| Point::new(f64::from(p.x), f64::from(p.y)));
            (b - a).cross(c - a).abs() / 2.0
        })
        .sum();
    let union = (2.0 - overlap) * height;
    assert!((area - union).abs() < overlap * height / 100.0, "{area} should cover {union}");
    assert!((f64::from(length(&region)) - 2.0 * (2.0 - overlap + height)).abs() < 4.0 * TOUCH, "{:?}", region.rim);
}

/// Quads side by side within the touch tolerance have no line between them, and a quad given twice is one quad.
#[test]
fn touching_and_repeated_quads_make_one_outline() {
    let touching = [quad(20.0, 20.0, 50.0, 20.0), quad(70.0, 20.0, 50.0, 20.0)];
    assert_covered_once(&touching);
    assert!((length(&region(&touching)) - 240.0).abs() < 0.1, "{:?}", region(&touching).rim);
    let nearly_touching = [touching[0], quad(70.0 + TOUCH / 2.0, 20.0, 50.0, 20.0)];
    assert!((length(&region(&nearly_touching)) - 240.0).abs() < 0.1, "one outline across a small gap");
    let repeated = [quad(20.0, 20.0, 50.0, 20.0); 3];
    assert_covered_once(&repeated);
    assert!((length(&region(&repeated)) - 140.0).abs() < 0.1, "{:?}", region(&repeated).rim);
}

/// Turned, mirrored and warped quads that overlap at an angle, as type on a path gives them.
#[test]
fn turned_and_warped_quads_are_covered_once() {
    let turned =
        |degrees: f64, x: f64| quad(x, 60.0, 60.0, 30.0).map(|p| Affine::rotate_about(f64::to_radians(degrees), Point::new(100.0, 75.0)) * p);
    let mirrored = {
        let mut q = turned(-35.0, 80.0);
        q.reverse();
        q
    };
    assert_covered_once(&[turned(20.0, 40.0), mirrored, turned(75.0, 70.0)]);
    let warped = [(30.0, 30.0), (150.0, 50.0), (130.0, 100.0), (50.0, 130.0)].map(Point::from);
    assert_covered_once(&[warped, turned(10.0, 60.0)]);
}

/// Thousands of quads that all overlap are given up on, and as many beside each other, in one row or column or in many
/// rows, are not.
#[test]
fn too_many_overlapping_quads_make_no_region() {
    let row: Vec<_> = (0..3000).map(|i| quad(0.06 * f64::from(i), 20.0, 0.06, 20.0)).collect();
    let column = row.iter().map(|q| q.map(|p| Point::new(p.y, 0.8 * p.x)));
    // Around the row, less up to `TOUCH` at each seam; with lines between the quads it would be thousands of points.
    assert!((length(&region(&row)) - 400.0).abs() < 10.0, "one outline");
    assert!(Region::new(column, CANVAS).is_some());
    let quads = |step: f64| (0..3000).map(move |i| quad(step * f64::from(i % 60), step * f64::from(i / 60), 2.0, 2.0));
    assert!(Region::new(quads(0.001), CANVAS).is_none());
    assert!(!Region::new(quads(2.0), CANVAS).unwrap().triangles.is_empty());
}

/// A grid with gaps between glyphs stays within the work limit at either angle.
#[test]
fn spaced_glyph_grid_makes_a_region() {
    let canvas = ScreenRect { min: Pos2::new(-1000.0, -1000.0), max: Pos2::new(1000.0, 1000.0) };
    for degrees in [0.0_f64, 35.0] {
        let turn = Affine::rotate_about(degrees.to_radians(), Point::new(0.0, 0.0));
        let quads =
            (0..200).flat_map(|row| (0..200).map(move |column| quad(3.0 * f64::from(column), 3.0 * f64::from(row), 1.0, 1.0).map(|p| turn * p)));
        assert_eq!(Region::new(quads, canvas).unwrap().triangles.len(), 2 * 200 * 200);
    }
}

/// Long, spaced lines can share axis-aligned bounds after rotation while their polygons stay apart.
#[test]
fn turned_spaced_lines_make_a_region() {
    let turn = Affine::rotate_about(45.0_f64.to_radians(), Point::new(0.0, 0.0));
    let quads =
        (0..300).flat_map(|row| (0..3).map(move |column| quad(1200.0 * f64::from(column), 3.0 * f64::from(row), 1200.0, 1.0).map(|p| turn * p)));
    let canvas = ScreenRect { min: Pos2::new(-4000.0, -4000.0), max: Pos2::new(4000.0, 4000.0) };
    assert!(!Region::new(quads, canvas).unwrap().triangles.is_empty());

    // Every pair meets on both screen axes, but the gap across lines exceeds TOUCH.
    let lines = (0..1500).map(|row| quad(0.0, 1.5 * f64::from(row), 2500.0, 1.0).map(|p| turn * p));
    let region = Region::new(lines, canvas).unwrap();
    assert_eq!(region.triangles.len(), 2 * 1500);
    assert_eq!(region.rim.len(), 4 * 1500);
}

/// Quads off the canvas, without an area or with a corner that is not finite add nothing, and the others stay. A quad
/// far larger than the canvas is cut to it, with no line on the canvas.
#[test]
fn quads_that_show_nothing_are_skipped() {
    let nothing = [
        quad(400.0, 20.0, 50.0, 20.0),
        quad(20.0, 20.0, 0.0, 20.0),
        quad(20.0, 20.0, 50.0, 0.0),
        quad(f64::NAN, 20.0, 50.0, 20.0),
        quad(20.0, f64::INFINITY, 50.0, 20.0),
    ];
    let none = region(&nothing);
    assert!(none.triangles.is_empty() && none.rim.is_empty(), "{none:?}");
    let shown = quad(20.0, 60.0, 50.0, 20.0);
    let mixed: Vec<_> = nothing.into_iter().chain([shown]).collect();
    assert_eq!(region(&mixed).triangles, region(&[shown]).triangles);

    let huge = [quad(-1.0e7, -1.0e7, 2.0e7, 2.0e7)];
    assert_covered_once(&huge);
    let near = CANVAS.expand(2.0 * BEYOND as f32);
    let cut = region(&huge);
    assert!(cut.triangles.iter().flatten().all(|p| near.contains(*p)), "{cut:?}");
    assert!(cut.rim.iter().flatten().all(|p| !CANVAS.contains(*p)), "{cut:?}");
}

#[test]
fn off_canvas_quads_count_toward_the_budget() {
    let outside = quad(400.0, 20.0, 50.0, 20.0);
    assert!(Region::new(std::iter::repeat_n(outside, MAX_STEPS + 1), CANVAS).is_none());
}
