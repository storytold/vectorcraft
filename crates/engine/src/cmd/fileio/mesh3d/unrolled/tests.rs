use craft_geom::{BezPath, FillRule, PathData};
use vectorcraft_doc::NodeKind;
use vectorcraft_doc::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};

use super::*;

/// A linear gradient across the art from (0, 0) to (100, 100), from red to blue at `opacity`, or red
/// alone when `plain`, for a mesh whose corners show `art`.
fn ramp(plain: bool, opacity: f32, art: Vec<Point>) -> MeshPaint {
    let stop = |offset: f32, color: Color| GradientStop { opacity, ..GradientStop::new(offset, color) };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let end = if plain { red } else { Color::rgb(0.0, 0.0, 1.0) };
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0, red), stop(1.0, end)]));
    let fit = Rect::new(0.0, 0.0, 100.0, 100.0);
    g.pin(fit);
    MeshPaint { paint: Paint::Gradient(Box::new(g)), fit: Some(fit), traced: None, area: None, art, opacity: 1.0, object: 1.0 }
}

/// The corners of a `w` × `h` rectangle at the origin, clockwise from its top left.
fn corners(w: f64, h: f64) -> Vec<Point> {
    [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| Point::new(x, y)).to_vec()
}

/// `paint` on `triangles`, whose corners lie at `on`.
fn layout<'a>(on: &'a [Point], paint: &'a MeshPaint, triangles: &'a [[u32; 3]]) -> Layout<'a> {
    Layout { paint, on: on.into(), art: (&paint.art).into(), triangles: triangles.into() }
}

/// The pixels of `layout` on a side of `side` points, in a picture 128 pixels long.
fn pixels(layout: &Layout, side: (f64, f64), budget: &mut TextureBudget) -> Option<TracedPixels> {
    let scale = 128.0 / side.0.max(side.1);
    let size = (((side.0 * scale).ceil() as u32).max(1), ((side.1 * scale).ceil() as u32).max(1));
    let frame = Rect::new(0.0, 0.0, side.0, side.1);
    if !layout.take(budget, (frame, scale), size) {
        return None;
    }
    layout.pixels(&Document::new(612.0, 792.0), &mut Renderer::new(), (frame, scale), size)
}

/// Each triangle over the whole side counts the pixels it covers. More of them than one export may
/// take are refused before anything is drawn, and the budget tells that a picture was left out. The
/// lines of a refused outline are not counted either.
#[test]
fn triangles_past_the_step_limit_are_refused_before_they_are_drawn() {
    let on = corners(100.0, 100.0);
    let paint = ramp(false, 1.0, corners(100.0, 100.0));
    let both = [[0, 1, 2], [0, 2, 3]];
    let mut budget = TextureBudget::default();
    let laid = pixels(&layout(&on, &paint, &both), (100.0, 100.0), &mut budget);
    assert!(laid.is_some());
    // The picture and the flat paint, each of 128 × 128 pixels, and a step for each pixel at least.
    assert_eq!((budget.painted.0, budget.plain, budget.averaged), (2 * 128 * 128, false, false));
    assert!((128 * 128..2 * 128 * 128).contains(&budget.steps), "{}", budget.steps);
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let outline = Node::path(NodeId(0), square, Appearance::basic(paint.paint.clone(), Paint::None, 0.0));
    let outline = Arc::new(outline);
    let many = both.repeat(1 << 13);
    let covered = MeshPaint { area: Some(outline.clone()), ..paint.clone() };
    let traced = MeshPaint { traced: Some(outline), ..paint };
    let mut budget = TextureBudget::default();
    assert!(layout(&on, &covered, &both).take(&mut budget, (Rect::new(0.0, 0.0, 100.0, 100.0), 1.28), (128, 128)));
    assert_eq!(budget.painted.0, 3 * 128 * 128);
    assert!(budget.lines > 0);
    for paint in [covered, traced] {
        let mut budget = TextureBudget::default();
        let laid = pixels(&layout(&on, &paint, &many), (100.0, 100.0), &mut budget);
        assert!(laid.is_none());
        assert_eq!((budget.painted.0, budget.steps, budget.lines), (0, 0, 0));
        assert!(budget.plain && !budget.averaged);
    }
}

#[test]
fn a_colors_only_budget_refuses_a_layout_without_taking_anything() {
    let on = corners(100.0, 100.0);
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut paint = ramp(false, 1.0, on.clone());
    let outline = Node::path(NodeId(0), craft_geom::shapes::rectangle(frame), Appearance::basic(paint.paint.clone(), Paint::None, 0.0));
    paint.area = Some(Arc::new(outline));
    let mut budget = TextureBudget { colors_only: true, ..TextureBudget::default() };
    assert!(!layout(&on, &paint, &[[0, 1, 2], [0, 2, 3]]).take(&mut budget, (frame, 1.28), (128, 128)));
    assert!(budget.plain && !budget.averaged);
    assert_eq!((budget.pixels, budget.painted, budget.steps, budget.lines), (0, (0, 0), 0, 0));
}

#[test]
fn a_canceled_layout_returns_no_pixels() {
    let on = corners(2.0, 2.0);
    let paint = ramp(false, 1.0, on.clone());
    let layout = layout(&on, &paint, &[[0, 1, 2], [0, 2, 3]]);
    let drawn = TracedPixels { shown: Rendered { width: 1, height: 1, pixels: vec![255, 0, 0, 255] }, opaque: None };
    let frame = (Rect::new(0.0, 0.0, 2.0, 2.0), 1.0);
    assert!(layout.lay(&drawn, frame, frame, (2, 2)).is_some());
    let token = cancel::CancelToken::new();
    token.cancel();
    assert!(cancel::scope(&token, None, || layout.lay(&drawn, frame, frame, (2, 2))).is_none());
}

#[test]
fn a_half_opaque_ramp_takes_twice_the_pixels_of_an_opaque_ramp() {
    let on = corners(100.0, 100.0);
    let triangles = [[0, 1, 2], [0, 2, 3]];
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    for (opacity, expected) in [(1.0, 32_768), (0.5, 65_536)] {
        let paint = ramp(false, opacity, on.clone());
        let mut budget = TextureBudget::default();
        assert!(layout(&on, &paint, &triangles).take(&mut budget, (frame, 1.28), (128, 128)));
        assert_eq!(budget.painted.0, expected);
    }
}

/// A side thinner than a pixel of its picture shows its gradient from end to end.
#[test]
fn a_side_thinner_than_a_pixel_shows_its_gradient() {
    let on = corners(400.0, 0.001);
    let art = [(0.0, 0.0), (100.0, 0.0), (100.0, 0.0), (0.0, 0.0)].map(|(x, y)| Point::new(x, y)).to_vec();
    let paint = ramp(false, 1.0, art);
    let layout = layout(&on, &paint, &[[0, 1, 2], [0, 2, 3]]);
    let laid = pixels(&layout, (400.0, 0.001), &mut TextureBudget::default()).unwrap().shown;
    assert_eq!((laid.width, laid.height), (128 + 2 * MARGIN, 1 + 2 * MARGIN));
    let [left, middle, right] = [0, 64, 127].map(|x| laid.pixel(x + MARGIN, MARGIN));
    assert!(left[0] > 245 && left[2] < 10 && right[0] < 10 && right[2] > 245, "{left:?} {right:?}");
    assert!((100..=155).contains(&middle[0]) && (100..=155).contains(&middle[2]), "{middle:?}");
}

const RED: [u8; 4] = [128, 0, 0, 128];
const OPAQUE_RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const SIZE: u32 = 16;

/// Draw the outline and extend colors in paint that is blue wherever the outline does not fully
/// cover a pixel.
fn masked_paint(outline: &str, fill_rule: FillRule) -> TracedPixels {
    let path = PathData::from_bezpath(&BezPath::from_svg(outline).unwrap());
    let mut node = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 1.0)), Paint::None, 0.0));
    if let NodeKind::Path { rule, .. } = &mut node.kind {
        *rule = fill_rule;
    }
    let mask = Renderer::new().render_node(&Document::new(16.0, 16.0), &Arc::new(node), 16, 16, Affine::IDENTITY).unwrap();
    let image = |inside| Rendered {
        width: mask.width,
        height: mask.height,
        pixels: mask.pixels.as_chunks::<4>().0.iter().flat_map(|p| if p[3] == 255 { inside } else { BLUE }).collect(),
    };
    let mut drawn = TracedPixels { shown: image(RED), opaque: Some(image(OPAQUE_RED)) };
    extend_edge_colors(&mut drawn, &mask);
    assert_eq!(drawn.shown.pixels.len(), (4 * SIZE * SIZE) as usize);
    assert_eq!(drawn.opaque.as_ref().unwrap().pixels.len(), (4 * SIZE * SIZE) as usize);
    drawn
}

/// Check the exact color sampled on a wall in both pictures of the paint.
fn assert_wall_color(drawn: &TracedPixels, at: Point) {
    assert_eq!(sample(&drawn.shown, at), RED, "{at:?}");
    assert_eq!(sample(drawn.opaque.as_ref().unwrap(), at), OPAQUE_RED, "{at:?}");
}

#[test]
fn a_wall_at_the_edge_of_the_art_takes_no_paint_past_it() {
    let drawn = masked_paint("M4 4H12V12H4Z", FillRule::NonZero);
    for (x, y) in [(4.0, 8.0), (12.0, 8.0), (8.0, 4.0), (8.0, 12.0)] {
        assert_wall_color(&drawn, Point::new(x, y));
    }
    assert_eq!(drawn.shown.pixel(1, 8), BLUE);
    assert_eq!(drawn.opaque.unwrap().pixel(1, 8), BLUE);

    for outline in ["M4 4H12V12Z", "M4 4L12 12H4Z"] {
        let drawn = masked_paint(outline, FillRule::NonZero);
        assert_wall_color(&drawn, Point::new(8.0, 8.0));
    }
}

#[test]
fn a_hole_wall_takes_its_color_from_the_ring() {
    let drawn = masked_paint("M2 2H14V14H2Z M5 5H11V11H5Z", FillRule::EvenOdd);
    assert_wall_color(&drawn, Point::new(5.0, 8.0));
    assert_eq!(drawn.shown.pixel(7, 8), BLUE);
}

#[test]
fn a_thin_wall_takes_the_pixel_on_the_inner_side_of_its_edge() {
    let drawn = masked_paint("M4.25 2H6.75V14H4.25Z", FillRule::NonZero);
    assert_wall_color(&drawn, Point::new(4.25, 8.0));
    assert_wall_color(&drawn, Point::new(6.75, 8.0));
}

#[test]
fn an_acute_tip_takes_its_color_from_full_pixels_nearby() {
    let drawn = masked_paint("M8.5 5.5L12 13H5Z", FillRule::NonZero);
    assert_wall_color(&drawn, Point::new(8.5, 5.5));
}

#[test]
fn adjacent_segments_of_a_curved_wall_agree_at_the_join() {
    let drawn = masked_paint("M2 10C2 6.7 4.7 4 8 4C11.3 4 14 6.7 14 10V14H2Z", FillRule::NonZero);
    let a = Point::new(3.75, 5.75);
    let join = Point::new(8.0, 4.0);
    let b = Point::new(12.25, 5.75);
    let on = [Point::new(0.0, 0.0), Point::new(4.0, 0.0), Point::new(4.0, 3.0)];
    let first = Placed { on, art: [a, join, join] };
    let second = Placed { on, art: [join, b, b] };
    assert_wall_color(&drawn, first.art_at(on[1]));
    assert_wall_color(&drawn, second.art_at(on[0]));
}

#[test]
fn a_faint_edge_without_full_coverage_extends_only_one_pixel() {
    let mask = Rendered { width: 5, height: 1, pixels: [0, 0, 0, 1, 0].map(|alpha| [0, 0, 0, alpha]).concat() };
    let mut drawn = TracedPixels { shown: Rendered { width: 5, height: 1, pixels: [BLUE, BLUE, BLUE, RED, BLUE].concat() }, opaque: None };
    extend_edge_colors(&mut drawn, &mask);
    assert_eq!(drawn.shown.pixels.as_chunks::<4>().0, &[BLUE, BLUE, RED, RED, RED]);
}

#[test]
fn an_edge_pixel_uses_full_coverage_only_within_three_pixels() {
    let mask = Rendered { width: 6, height: 1, pixels: [255, 128, 128, 128, 128, 0].map(|alpha| [0, 0, 0, alpha]).concat() };
    let mut drawn = TracedPixels { shown: Rendered { width: 6, height: 1, pixels: [RED, BLUE, BLUE, BLUE, BLUE, BLUE].concat() }, opaque: None };
    extend_edge_colors(&mut drawn, &mask);
    assert_eq!(drawn.shown.pixels.as_chunks::<4>().0, &[RED, RED, RED, RED, BLUE, BLUE]);
}

#[test]
fn a_strip_across_a_gap_keeps_its_own_color() {
    let green = [0, 255, 0, 255];
    let mask = Rendered { width: 5, height: 1, pixels: [255, 0, 0, 128, 0].map(|alpha| [0, 0, 0, alpha]).concat() };
    let mut drawn = TracedPixels { shown: Rendered { width: 5, height: 1, pixels: [RED, BLUE, BLUE, green, BLUE].concat() }, opaque: None };
    extend_edge_colors(&mut drawn, &mask);
    assert_eq!(drawn.shown.pixels.as_chunks::<4>().0, &[RED, RED, green, green, green]);
}

/// Triangles that meet between pixel centers leave no line: under a half opaque paint of one color
/// every pixel of the picture and its margins is the same, along the edges and at the corner where
/// the triangles meet.
#[test]
fn no_seam_shows_between_triangles() {
    let mut on = corners(100.0, 100.0);
    on.push(Point::new(37.3, 61.9));
    let paint = ramp(true, 0.5, on.clone());
    let layout = layout(&on, &paint, &[[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]]);
    let laid = pixels(&layout, (100.0, 100.0), &mut TextureBudget::default()).unwrap().shown;
    let found = laid.pixels.as_chunks::<4>().0;
    assert_eq!(found.len(), ((128 + 2 * MARGIN) * (128 + 2 * MARGIN)) as usize);
    let first = found[0];
    assert!((126..=129).contains(&first[0]) && (126..=129).contains(&first[3]) && first[2] == 0, "{first:?}");
    assert_eq!(found.iter().filter(|p| **p != first).count(), 0);
}

/// A corner without a place, and a triangle without an area, draw nothing; the others keep their
/// pixels. With no triangle left there is no picture, though the budget had room for it.
#[test]
fn triangles_without_a_place_or_an_area_are_left_out() {
    let (mut on, mut art) = (corners(100.0, 100.0), corners(100.0, 100.0));
    on.push(Point::new(50.0, 50.0));
    art.push(Point::new(f64::NAN, 0.0));
    let paint = ramp(false, 1.0, art);
    let shown = |triangles: &[[u32; 3]]| {
        let mut budget = TextureBudget::default();
        let laid = pixels(&layout(&on, &paint, triangles), (100.0, 100.0), &mut budget);
        assert!(!budget.plain && !budget.averaged && budget.painted.0 > 0, "{budget:?}");
        laid.map(|laid| laid.shown.pixel(MARGIN, MARGIN + 64))
    };
    let left = shown(&[[0, 1, 2], [0, 2, 3], [0, 0, 1], [0, 1, 9]]).unwrap();
    assert!(left[0] > 245 && left[2] < 10, "{left:?}");
    assert_eq!(shown(&[[0, 0, 1], [0, 1, 9], [0, 1, 4]]), None);
}
