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
    MeshPaint { paint: Paint::Gradient(Box::new(g)), fit: Some(fit), traced: None, art, opacity: 1.0, object: 1.0, far_edges: (false, false) }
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
/// lines of the outline that a refused gradient follows are not counted either.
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
    let paint = MeshPaint { traced: Some(Arc::new(outline)), ..paint };
    let many = both.repeat(1 << 13);
    let mut budget = TextureBudget::default();
    let laid = pixels(&layout(&on, &paint, &many), (100.0, 100.0), &mut budget);
    assert!(laid.is_none());
    assert_eq!((budget.painted.0, budget.steps, budget.lines), (0, 0, 0));
    assert!(budget.plain && !budget.averaged);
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

/// A wall made of the right edge of the art takes the last whole pixel inside the art, when a pixel
/// beside it lies partly past the edge.
#[test]
fn a_wall_at_the_edge_of_the_art_takes_no_paint_past_it() {
    let on = corners(4.0, 1.0);
    let paint = ramp(true, 1.0, [(2.5, 0.0), (2.5, 0.0), (2.5, 1.0), (2.5, 1.0)].map(|(x, y)| Point::new(x, y)).to_vec());
    let layout = layout(&on, &paint, &[[0, 1, 2], [0, 2, 3]]);
    // Red over the first two pixels of the flat paint, blue over the third and its margin.
    let (width, height) = (3 + 2 * MARGIN, 1 + 2 * MARGIN);
    let row = (0..width).flat_map(|x| if x < MARGIN + 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect::<Vec<u8>>();
    let drawn = TracedPixels { shown: Rendered { width, height, pixels: row.repeat(height as usize) }, opaque: None };
    let laid = layout.lay(&drawn, (Rect::new(0.0, 0.0, 2.5, 1.0), 1.0), (Rect::new(0.0, 0.0, 4.0, 1.0), 1.0), (4, 1)).unwrap().shown;
    let found = [0, 1, 2, 3].map(|x| laid.pixel(x + MARGIN, MARGIN));
    assert_eq!(found, [[255, 0, 0, 255]; 4]);
}

/// The pixel that a wall made of one edge of the art shows lies inside the art, on whichever edge the
/// wall is. The walls are those of a 100 × 80 pt solid.
#[test]
fn a_thin_wall_takes_the_pixel_on_the_inner_side_of_its_edge() {
    let on = corners(1.0, 1.0);
    for (from, to, far_edges, start) in [
        ((0.0, 0.0), (0.0, 80.0), (false, false), (0.0, 0.0)),
        ((100.0, 0.0), (100.0, 80.0), (true, false), (99.0, 0.0)),
        ((0.0, 0.0), (100.0, 0.0), (false, false), (0.0, 0.0)),
        ((0.0, 80.0), (100.0, 80.0), (false, true), (0.0, 79.0)),
    ] {
        let wall = MeshPaint { far_edges, ..ramp(true, 1.0, vec![Point::new(from.0, from.1), Point::new(to.0, to.1)]) };
        let flat = layout(&on, &wall, &[]).flat(0.5, 1000).unwrap();
        assert_eq!((flat.frame.x0, flat.frame.y0, flat.scale), (start.0, start.1, 1.0), "{from:?} {to:?}");
    }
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
