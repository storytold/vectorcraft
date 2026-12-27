use super::*;
use egui::{Color32, Mesh, Rect, Shape, pos2};
use vectorcraft_color::GradientStop;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint};

include!("../tests/support/paint_preview/tests.rs");

/// The chip of an outward contour goes round the shape's corners as the gradient does: round
/// ones are farther from the shape than its sides are, and sharp ones as far as its sides.
#[test]
fn an_outward_contour_chip_shows_its_corners() {
    use vectorcraft_color::{ContourCorners, ContourDirection, ContourGradient};
    let chip = |direction, corners| {
        let mut gp = paint(GradientKind::Contour, 0.0);
        gp.contour = Some(ContourGradient { direction, corners, ..Default::default() });
        let colors = gradient_chip_colors(&gp, 20.0, 20.0, 20, 20);
        // Three points in from the left side at its middle, and from both sides of the corner.
        (colors[10 * 21 + 3].r(), colors[3 * 21 + 3].r())
    };
    let (side, corner) = chip(ContourDirection::Outward, ContourCorners::Round);
    assert!(corner + 20 < side, "round: {corner} at the corner, {side} at the side");
    let (side, corner) = chip(ContourDirection::Outward, ContourCorners::Sharp);
    assert_eq!(corner, side);
    assert_eq!(chip(ContourDirection::Inward, ContourCorners::Sharp), chip(ContourDirection::Inward, ContourCorners::Round));
}

/// A chip of a radial gradient half as tall as it is wide is an ellipse too, and shows the focal point at the same
/// place in it, whatever the size of the object the gradient lies on.
#[test]
fn radial_chip_keeps_the_aspect_and_the_focal_point() {
    let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i].r();
    let mut gp = paint(GradientKind::Radial, 0.0);
    let c = craft_geom::kurbo::Point::new(50.0, 50.0);
    let round = vectorcraft_color::GradientGeom { start: c, end: c + craft_geom::kurbo::Vec2::new(10.0, 0.0), aspect: 1.0, focal: None };
    gp.geom = Some(round);
    let circle = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
    let same = |a: u8, b: u8| a.abs_diff(b) <= 2;
    assert!(same(at(&circle, 2, 1), at(&circle, 1, 2)), "{circle:?}");
    gp.geom = Some(vectorcraft_color::GradientGeom { aspect: 0.5, ..round });
    let ellipse = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
    assert!(same(at(&ellipse, 1, 2), at(&circle, 1, 2)), "as wide: {ellipse:?}");
    // The edge of the ellipse is halfway up the chip, where the circle is halfway along.
    assert!(same(at(&ellipse, 2, 1), at(&circle, 0, 2)), "half as tall: {ellipse:?}");
    // On the grid of a 20 pt chip, whose rows miss the center, a very thin ellipse still shows its first color.
    gp.geom = Some(vectorcraft_color::GradientGeom { aspect: 0.01, ..round });
    let (cols, rows) = chip_grid(&gp.gradient, 20.0, 20.0);
    let thin = gradient_chip_colors(&gp, 20.0, 20.0, cols, rows);
    assert!(thin.iter().any(|c| c.r() > 60), "{thin:?}");
    let focal = Some(c + craft_geom::kurbo::Vec2::new(5.0, 0.0));
    gp.geom = Some(vectorcraft_color::GradientGeom { focal, ..round });
    let off_center = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
    assert!(at(&off_center, 3, 2) > at(&off_center, 1, 2), "lighter near the focal point: {off_center:?}");
}

/// A gradient that repeats or reflects as many times as a chip has cells (8 on a 24-point chip)
/// still shows its runs: the grid gets more cells than runs, so its points do not all sample
/// the same place in a run.
#[test]
fn a_chip_repeated_once_a_cell_is_not_one_color() {
    for spread in [vectorcraft_color::GradientSpread::Repeat, vectorcraft_color::GradientSpread::Reflect] {
        let mut gp = paint(GradientKind::Linear, 0.0);
        gp.gradient.spread = spread;
        gp.gradient.repeats = 8;
        let (cols, rows) = chip_grid(&gp.gradient, 24.0, 24.0);
        assert!(cols > 8 && rows > 8, "{spread:?}: {cols} x {rows}");
        let chip = gradient_chip_colors(&gp, 24.0, 24.0, cols, rows);
        let row: std::collections::HashSet<Color32> = chip.iter().take(cols + 1).copied().collect();
        assert!(row.len() > 2, "{spread:?}: {row:?}");
    }
    // A gradient that pads keeps a cell about every 3 points.
    assert_eq!(chip_grid(&Gradient::default(), 24.0, 24.0), (8, 8));
    // Many runs give a small chip at most a cell a point.
    let mut many = paint(GradientKind::Linear, 0.0).gradient;
    many.spread = vectorcraft_color::GradientSpread::Repeat;
    many.repeats = 100;
    assert_eq!(chip_grid(&many, 24.0, 12.0), (24, 12));
    assert_eq!(chip_grid(&many, 400.0, 400.0), (128, 128));
    // A count that matches a chip's points still shows its runs.
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.spread = vectorcraft_color::GradientSpread::Repeat;
    gp.gradient.repeats = 23;
    let (cols, rows) = chip_grid(&gp.gradient, 23.0, 23.0);
    let chip = gradient_chip_colors(&gp, 23.0, 23.0, cols, rows);
    let row: std::collections::HashSet<Color32> = chip.iter().take(cols + 1).copied().collect();
    assert!(row.len() > 2, "{cols}: {row:?}");
}

/// The last mesh [`paint_face`] paints for `gp` at display scale `ppp`, in a square picture or
/// in a `side` x `side` rect at its top-left corner.
fn face_mesh(gp: GradientPaint, ppp: f32, side: Option<f32>) -> Mesh {
    use craft::ui::contract::Show as _;
    use craft::ui::display::Picture;
    use craft::ui::list::ThumbAspect;
    use craft::ui::testing::Fixture;
    let mut fixture = Fixture::new(move |ui| {
        let face = paint_face(&gp);
        Picture::painter("", ThumbAspect::new(1, 1), move |cx, rect| {
            let rect = side.map_or(rect, |side| Rect::from_min_size(rect.min, egui::Vec2::splat(side)));
            face.paint(cx, rect);
        })
        .show(ui);
    });
    fixture.ctx().set_pixels_per_point(ppp);
    fixture.ctx().tessellation_options_mut(|o| o.feathering = false);
    fixture.frame(vec![]);
    let shapes = fixture.frame_shapes();
    fn meshes<'a>(shape: &'a Shape, out: &mut Vec<&'a Mesh>) {
        match shape {
            Shape::Mesh(mesh) => out.push(mesh),
            Shape::Vec(inner) => inner.iter().for_each(|s| meshes(s, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    shapes.iter().for_each(|s| meshes(s, &mut found));
    (**found.last().expect("the face paints a mesh")).clone()
}

/// At a display scale that puts the picture between pixels, the face's outer mesh edges fall
/// on whole pixels, as a filled rectangle's do (#3826): the toolbar's Gradient button sat up to
/// half a pixel off its neighbors. Edges inside a linear face follow its stops.
#[test]
fn gradient_face_lines_up_with_whole_pixels() {
    let ppp = 1.5;
    let mesh = face_mesh(paint(GradientKind::Linear, 0.0), ppp, None);
    let bounds = mesh.calc_bounds();
    let whole = |v: f32| ((v * ppp).round() - v * ppp).abs() < 1e-3;
    assert!([bounds.left(), bounds.right(), bounds.top(), bounds.bottom()].into_iter().all(whole), "{bounds:?}");
}

/// Stops black up to `start`, white from `start` to `end`, then black, with `extra` more black
/// stops spread over the black parts.
fn narrow_band(start: f32, end: f32, extra: usize) -> GradientPaint {
    let (black, white) = (Color::BLACK, Color::WHITE);
    let mut stops = vec![(0.0, black)];
    stops.extend((1..=extra / 2).map(|i| (start * i as f32 / (extra / 2 + 1) as f32, black)));
    stops.extend([(start, black), (start, white), (end, white), (end, black)]);
    let rest = extra - extra / 2;
    stops.extend((1..=rest).map(|i| (end + (1.0 - end) * i as f32 / (rest + 1) as f32, black)));
    stops.push((1.0, black));
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops = stops.into_iter().map(|(t, c)| GradientStop::new(t, c)).collect();
    gp
}

/// Asserts a 24-point face of `gp` draws a triangle inside the band from `start` to `end`, that
/// every triangle inside it is white, and that every triangle outside it is black.
fn assert_band_is_white(gp: GradientPaint, start: f32, end: f32) {
    let mesh = face_mesh(gp, 1.0, Some(24.0));
    let bounds = mesh.calc_bounds();
    let x_at = |t| bounds.left() + t * bounds.width();
    let triangles: Vec<_> = mesh.indices.as_chunks::<3>().0.iter().map(|triangle| triangle.map(|index| mesh.vertices[index as usize])).collect();
    let inside: Vec<_> = triangles.iter().filter(|t| t.iter().all(|v| x_at(start) - 1e-3 < v.pos.x && v.pos.x < x_at(end) + 1e-3)).collect();
    let outside: Vec<_> =
        triangles.iter().filter(|t| t.iter().all(|v| v.pos.x < x_at(start) + 1e-3) || t.iter().all(|v| v.pos.x > x_at(end) - 1e-3)).collect();
    assert!(!inside.is_empty() && !outside.is_empty());
    assert_eq!(inside.len() + outside.len(), triangles.len(), "a triangle crosses an edge of the band");
    assert!(inside.iter().all(|t| t.iter().all(|v| v.color == Color32::WHITE)), "{inside:?}");
    assert!(outside.iter().all(|t| t.iter().all(|v| v.color == Color32::BLACK)), "{outside:?}");
}

/// A white band 6% wide on a black linear gradient stays white on a 24-point face, where grid
/// samples about every 3 points could fall on either side of it.
#[test]
fn linear_face_keeps_a_narrow_band() {
    assert_band_is_white(narrow_band(0.40, 0.46, 0), 0.40, 0.46);
}

/// Extra black stops around the band leave too little room for every extra sample but enough
/// for the stops and midpoints, so the face still cuts at the band's edges.
#[test]
fn linear_face_keeps_a_narrow_band_among_many_stops() {
    let gp = narrow_band(0.40, 0.46, 12);
    assert_eq!(gp.gradient.stops.len(), 18);
    assert_band_is_white(gp, 0.40, 0.46);
}

/// A 24-point face has room for 96 cuts with its two outer edges. Stops and midpoints at 95
/// positions, the edges included, are cut into strips, and 97 positions use the grid.
#[test]
fn linear_face_counts_its_outer_edges_once_in_the_cut_budget() {
    let side = 24.0;
    assert_band_is_white(narrow_band(0.40, 0.46, 44), 0.40, 0.46);
    let over = narrow_band(0.40, 0.46, 45);
    let (cols, rows) = chip_grid(&over.gradient, side, side);
    assert_eq!(face_mesh(over, 1.0, Some(side)).vertices.len(), (cols + 1) * (rows + 1));
}

/// Stops crowded at the end of a gradient leave too little room for a cut in every half of a
/// span. The long fade before them still gets three cuts in each half, and the face stays
/// within its budget.
#[test]
fn linear_face_gives_spare_cuts_to_the_widest_spans() {
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops = vec![GradientStop { opacity: 0.0, ..GradientStop::new(0.0, Color::WHITE) }];
    gp.gradient.stops.extend((0..24).map(|i| GradientStop::new(0.99 + 0.01 * i as f32 / 23.0, Color::BLACK)));
    let mesh = face_mesh(gp, 1.0, Some(24.0));
    let bounds = mesh.calc_bounds();
    let mut offsets: Vec<_> = mesh.vertices.iter().map(|v| (v.pos.x - bounds.left()) / bounds.width()).collect();
    offsets.sort_by(f32::total_cmp);
    offsets.dedup();
    assert!(offsets.len() <= 96, "{}", offsets.len());
    for (start, end) in [(0.0, 0.495), (0.495, 0.99)] {
        let inside = offsets.iter().filter(|&&t| start + 1e-3 < t && t < end - 1e-3).count();
        assert_eq!(inside, 3, "{start} to {end}: {offsets:?}");
    }
}

/// A linear gradient with more stops than its face has room to cut strips for is drawn on the
/// grid, and one with a few stops is cut into strips.
#[test]
fn linear_face_with_too_many_stops_uses_the_grid() {
    let side = 24.0;
    let grid_vertices = |g: &Gradient| {
        let (cols, rows) = chip_grid(g, side, side);
        (cols + 1) * (rows + 1)
    };
    let mut many = paint(GradientKind::Linear, 0.0);
    many.gradient.stops = (0..200).map(|i| GradientStop::new(i as f32 / 199.0, if i % 2 == 0 { Color::BLACK } else { Color::WHITE })).collect();
    let expected = grid_vertices(&many.gradient);
    assert_eq!(face_mesh(many, 1.0, Some(side)).vertices.len(), expected, "200 stops on a 24-point face");
    let few = paint(GradientKind::Linear, 0.0);
    let expected = grid_vertices(&few.gradient);
    assert_ne!(face_mesh(few, 1.0, Some(side)).vertices.len(), expected, "two stops");
}

/// The same two stops produce strips with Classic mixing and use the grid with Perceptual or hue mixing.
#[test]
fn linear_face_cuts_strips_only_for_classic_mixing() {
    let side = 24.0;
    let mut gp = paint(GradientKind::Linear, 0.0);
    let (cols, rows) = chip_grid(&gp.gradient, side, side);
    let grid_vertices = (cols + 1) * (rows + 1);
    let classic = face_mesh(gp.clone(), 1.0, Some(side));
    assert_ne!(classic.vertices.len(), grid_vertices);
    for method in [vectorcraft_color::GradientMethod::Perceptual, vectorcraft_color::GradientMethod::HueClockwise] {
        gp.gradient.method = method;
        let grid = face_mesh(gp.clone(), 1.0, Some(side));
        assert_eq!(grid.vertices.len(), grid_vertices, "{method:?}");
    }
}

/// An opaque Classic span has sampled vertices inside both halves, with a moved midpoint and
/// with a stored midpoint past the editor's range, which the sampler clamps.
#[test]
fn linear_face_samples_inside_each_half_of_a_classic_span() {
    for stored in [0.35, 1.5] {
        linear_face_samples_inside_each_half_with_midpoint(stored, stored.clamp(0.01, 0.99));
    }
}

/// Asserts a two-stop face with `stored` as its midpoint matches the sampler at every vertex
/// and has at least three vertices inside each half of the span, split at `midpoint`.
fn linear_face_samples_inside_each_half_with_midpoint(stored: f32, midpoint: f32) {
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops[0].midpoint = stored;
    let mesh = face_mesh(gp.clone(), 1.0, Some(24.0));
    let bounds = mesh.calc_bounds();
    let sample = gp.gradient.sampler();
    let mut offsets = Vec::new();
    for vertex in &mesh.vertices {
        let offset = (vertex.pos.x - bounds.left()) / bounds.width();
        let expected = rgba(sample(offset));
        assert!(
            vertex.color.to_array().into_iter().zip(expected.to_array()).all(|(a, b)| a.abs_diff(b) <= 1),
            "at {offset}: {:?} vs {expected:?}",
            vertex.color
        );
        offsets.push(offset);
    }
    offsets.sort_by(f32::total_cmp);
    offsets.dedup();
    for (start, end) in [(0.0, midpoint), (midpoint, 1.0)] {
        assert!(offsets.iter().filter(|&&t| start + 1e-3 < t && t < end - 1e-3).count() >= 3, "{offsets:?}");
    }
}

/// Stops stored out of offset order, or at a non-finite offset, are drawn on the grid, which
/// samples them as the sampler reads them.
#[test]
fn linear_face_with_out_of_order_or_non_finite_stops_uses_the_grid() {
    let side = 24.0;
    let mut gp = paint(GradientKind::Linear, 0.0);
    let (cols, rows) = chip_grid(&gp.gradient, side, side);
    gp.gradient.stops =
        [(0.0, Color::BLACK), (0.7, Color::WHITE), (0.3, Color::BLACK), (1.0, Color::WHITE)].map(|(t, c)| GradientStop::new(t, c)).to_vec();
    assert_eq!(face_mesh(gp.clone(), 1.0, Some(side)).vertices.len(), (cols + 1) * (rows + 1), "out of order");
    gp.gradient.stops = [(0.0, Color::BLACK), (f32::NAN, Color::WHITE), (1.0, Color::WHITE)].map(|(t, c)| GradientStop::new(t, c)).to_vec();
    assert_eq!(face_mesh(gp.clone(), 1.0, Some(side)).vertices.len(), (cols + 1) * (rows + 1), "NaN offset");
    gp.gradient.stops = [(0.0, Color::BLACK), (1.0, Color::WHITE)].map(|(t, c)| GradientStop::new(t, c)).to_vec();
    gp.gradient.stops[0].midpoint = f32::NAN;
    assert_eq!(face_mesh(gp, 1.0, Some(side)).vertices.len(), (cols + 1) * (rows + 1), "NaN midpoint");
}

/// A repeating or reflecting linear gradient, and a chip too small for the two outer cuts, are
/// drawn on the grid, as before strips were cut.
#[test]
fn linear_face_with_spread_or_a_tiny_chip_uses_the_grid() {
    let side = 24.0;
    for spread in [vectorcraft_color::GradientSpread::Repeat, vectorcraft_color::GradientSpread::Reflect] {
        let mut gp = paint(GradientKind::Linear, 0.0);
        gp.gradient.spread = spread;
        gp.gradient.repeats = 8;
        let (cols, rows) = chip_grid(&gp.gradient, side, side);
        assert_eq!(face_mesh(gp, 1.0, Some(side)).vertices.len(), (cols + 1) * (rows + 1), "{spread:?}");
    }
    let gp = paint(GradientKind::Linear, 0.0);
    let strips = |side: f32| linear_chip_mesh(&gp, Rect::from_min_size(pos2(0.0, 0.0), egui::Vec2::splat(side)));
    assert!(strips(0.25).is_none(), "a quarter-point chip");
    assert!(strips(side).is_some(), "a {side}-point chip");
}

/// Two stops at one offset keep a sharp edge: the face has a black and a white vertex at the
/// same place on it.
#[test]
fn linear_face_has_both_colors_on_the_hard_stop() {
    let offset = 0.5;
    let (black, white) = (Color::BLACK, Color::WHITE);
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops = [(0.0, black), (offset, black), (offset, white), (1.0, white)].map(|(t, c)| GradientStop::new(t, c)).to_vec();
    let mesh = face_mesh(gp, 1.0, Some(24.0));
    let bounds = mesh.calc_bounds();
    let edge = bounds.left() + offset * bounds.width();
    assert!(mesh.vertices.iter().any(|v| {
        (v.pos.x - edge).abs() < 1e-3 && v.color == Color32::BLACK && mesh.vertices.iter().any(|w| w.pos == v.pos && w.color == Color32::WHITE)
    }));
}

/// A corner whose offset rounds to the hard stop keeps the color of its own strip.
#[test]
fn linear_face_keeps_corner_color_when_offset_rounds_to_hard_stop() {
    let offset = 0.4118365_f32;
    let (black, white) = (Color::BLACK, Color::WHITE);
    let mut gp = paint(GradientKind::Linear, 35.0);
    gp.gradient.stops = [(0.0, black), (offset, black), (offset, white), (1.0, white)].map(|(t, c)| GradientStop::new(t, c)).to_vec();
    let mesh = face_mesh(gp, 1.0, Some(24.0));
    let colors: Vec<_> = mesh.indices.as_chunks::<3>().0.iter().map(|triangle| triangle.map(|index| mesh.vertices[index as usize].color)).collect();
    assert!(!colors.is_empty() && colors.contains(&[Color32::BLACK; 3]) && colors.contains(&[Color32::WHITE; 3]), "{colors:?}");
    assert!(colors.iter().all(|c| *c == [Color32::BLACK; 3] || *c == [Color32::WHITE; 3]), "{colors:?}");
}

/// Hard stops at both ends (black then white at 0, white then black at 1) leave the whole face
/// the color the sampler gives inside the gradient, at any angle.
#[test]
fn linear_face_samples_both_hard_endpoints() {
    let (black, white) = (Color::BLACK, Color::WHITE);
    // Reversing the direction to 180 degrees can project a corner just below zero.
    for angle in [0.0, 30.0, 180.0] {
        let mut gp = paint(GradientKind::Linear, angle);
        gp.gradient.stops = [(0.0, black), (0.0, white), (1.0, white), (1.0, black)].map(|(t, c)| GradientStop::new(t, c)).to_vec();
        let color = rgba(gp.gradient.sampler()(1.0));
        let mesh = face_mesh(gp, 1.0, Some(24.0));
        assert!(!mesh.vertices.is_empty());
        assert!(mesh.vertices.iter().all(|v| v.color == color), "{angle} degrees");
    }
}

/// Past a last stop before 100% the face keeps that stop's own color, also under a working
/// RGB profile other than sRGB, and the span before it ends at that color.
#[test]
fn linear_face_holds_the_last_stop_color_past_it() {
    use vectorcraft_color::cms::{Cms, ColorSettings, PROPHOTO_RGB, with_active};
    let last = 0.6;
    let end = Color::rgb(0.2, 0.6, 0.4);
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops = vec![GradientStop::new(0.0, Color::rgb(0.9, 0.1, 0.1)), GradientStop::new(last, end)];
    let settings = ColorSettings { rgb: PROPHOTO_RGB.into(), ..Default::default() };
    let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::Vec2::splat(24.0));
    let (mesh, want, at_stop) = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        let mesh = linear_chip_mesh(&gp, rect).expect("a Classic linear face is cut into strips");
        (mesh, rgba((end, 1.0)), rgba(gp.gradient.sampler()(last)))
    });
    assert_eq!(want, at_stop, "the span ends at the stop's color");
    let edge = last * rect.width();
    let tail: Vec<_> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|triangle| triangle.map(|index| mesh.vertices[index as usize]))
        .filter(|triangle| triangle.iter().all(|v| v.pos.x >= edge - 1e-3))
        .flatten()
        .collect();
    assert!(!tail.is_empty());
    assert!(tail.iter().all(|v| v.color == want), "{tail:?} vs {want:?}");
}

/// Before a first stop after 0% the face shows that stop's own color, and the strip after it
/// starts from the same color, also under a working RGB profile other than sRGB.
#[test]
fn linear_face_starts_the_first_span_from_the_first_stop_color() {
    use vectorcraft_color::cms::{Cms, ColorSettings, PROPHOTO_RGB, with_active};
    let first = 0.4;
    let start = Color::rgb(0.9, 0.1, 0.1);
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops = vec![GradientStop::new(first, start), GradientStop::new(1.0, Color::rgb(0.2, 0.6, 0.4))];
    let settings = ColorSettings { rgb: PROPHOTO_RGB.into(), ..Default::default() };
    let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::Vec2::splat(24.0));
    let (mesh, own, mix) = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        let mesh = linear_chip_mesh(&gp, rect).expect("a Classic linear face is cut into strips");
        (mesh, rgba((start, 1.0)), rgba(gp.gradient.sampler()(first.next_up())))
    });
    let near = |a: Color32, b: Color32| a.to_array().into_iter().zip(b.to_array()).all(|(a, b)| a.abs_diff(b) <= 1);
    assert!(near(own, mix), "no step just past the stop: {own:?} then {mix:?}");
    let edge = first * rect.width();
    let triangles: Vec<_> = mesh.indices.as_chunks::<3>().0.iter().map(|triangle| triangle.map(|index| mesh.vertices[index as usize])).collect();
    let before: Vec<_> = triangles.iter().filter(|t| t.iter().all(|v| v.pos.x <= edge + 1e-3)).collect();
    let after: Vec<_> = triangles.iter().filter(|t| t.iter().all(|v| v.pos.x >= edge - 1e-3)).collect();
    assert!(!before.is_empty() && !after.is_empty());
    assert!(before.iter().all(|t| t.iter().all(|v| v.color == own)), "{before:?} vs {own:?}");
    let at_edge: Vec<_> = after.iter().flat_map(|t| t.iter()).filter(|v| (v.pos.x - edge).abs() < 1e-3).collect();
    assert!(!at_edge.is_empty() && at_edge.iter().all(|v| near(v.color, own)), "{at_edge:?} vs {own:?}");
    assert!(after.iter().any(|t| t.iter().any(|v| !near(v.color, own))), "the span then leaves the stop's color");
}

/// The sRGB profile with its primaries moved toward gray: a working space that can't hold
/// saturated sRGB colors.
fn narrow_rgb_icc() -> Vec<u8> {
    let mut icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
    let word = |icc: &[u8], at: usize| u32::from_be_bytes(icc[at..at + 4].try_into().unwrap());
    let tags = word(&icc, 128) as usize;
    let colorants = [b"rXYZ", b"gXYZ", b"bXYZ"].map(|sig| {
        let entry = (0..tags).map(|i| 132 + i * 12).find(|e| &icc[*e..*e + 4] == sig).unwrap();
        word(&icc, entry + 4) as usize + 8
    });
    for axis in [0, 4, 8] {
        let values = colorants.map(|at| f64::from(word(&icc, at + axis) as i32));
        let mean = values.iter().sum::<f64>() / 3.0;
        for (at, value) in colorants.into_iter().zip(values) {
            icc[at + axis..at + axis + 4].copy_from_slice(&((0.7 * value + 0.3 * mean).round() as i32).to_be_bytes());
        }
    }
    icc
}

/// Lab stops outside a narrow working RGB space keep their own color before the first stop and
/// past the last one, though the mix beside them can't reach it.
#[test]
fn linear_face_keeps_end_colors_outside_the_working_space() {
    if !crate::testing::in_own_process("paint_preview::tests::linear_face_keeps_end_colors_outside_the_working_space") {
        return;
    }
    use vectorcraft_color::cms::{Cms, ColorSettings, register_icc, unregister_icc, with_active};
    let (first, last) = (0.3, 0.6);
    let (red, green) = (Color::lab(54.3, 80.8, 69.9), Color::lab(87.8, -79.3, 81.0));
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops = vec![GradientStop::new(first, red), GradientStop::new(last, green)];
    let name = register_icc(&narrow_rgb_icc(), Some("Gradient Face Narrow RGB".into())).unwrap().name;
    let settings = ColorSettings { rgb: name.clone(), ..Default::default() };
    let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::Vec2::splat(24.0));
    let (mesh, ends, mixes) = with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        let sample = gp.gradient.sampler();
        let mixes = [rgba(sample(first.next_up())), rgba(sample(last))];
        (linear_chip_mesh(&gp, rect).expect("a Classic linear face is cut into strips"), [red, green].map(|c| rgba((c, 1.0))), mixes)
    });
    assert!(unregister_icc(&name));
    assert!(ends[0] != mixes[0] && ends[1] != mixes[1], "the space can't hold the stops: {ends:?}, {mixes:?}");
    let (from, to) = (first * rect.width(), last * rect.width());
    let triangles: Vec<_> = mesh.indices.as_chunks::<3>().0.iter().map(|triangle| triangle.map(|index| mesh.vertices[index as usize])).collect();
    let all = |inside: &dyn Fn(f32) -> bool| triangles.iter().filter(|t| t.iter().all(|v| inside(v.pos.x))).flatten().collect::<Vec<_>>();
    let (before, after) = (all(&|x| x <= from + 1e-3), all(&|x| x >= to - 1e-3));
    assert!(!before.is_empty() && before.iter().all(|v| v.color == ends[0]), "{before:?} vs {:?}", ends[0]);
    assert!(!after.is_empty() && after.iter().all(|v| v.color == ends[1]), "{after:?} vs {:?}", ends[1]);
    let between = all(&|x| from - 1e-3 <= x && x <= to + 1e-3);
    let near = |a: Color32, b: Color32| a.to_array().into_iter().zip(b.to_array()).all(|(a, b)| a.abs_diff(b) <= 1);
    for (edge, mix) in [(from, mixes[0]), (to, mixes[1])] {
        let at_edge: Vec<_> = between.iter().filter(|v| (v.pos.x - edge).abs() < 1e-3).collect();
        assert!(!at_edge.is_empty() && at_edge.iter().all(|v| near(v.color, mix)), "{at_edge:?} vs {mix:?}");
    }
}

/// The chip shows a Smooth midpoint's curve: each strip starts at the color the gradient has
/// there, and halfway to the midpoint it differs from a Straight one's.
#[test]
fn linear_face_follows_a_smooth_midpoint() {
    let mut gp = paint(GradientKind::Linear, 0.0);
    gp.gradient.stops[0].midpoint = 0.8;
    let shade = |gp: &GradientPaint| {
        let mesh = face_mesh(gp.clone(), 1.0, Some(200.0));
        let bounds = mesh.calc_bounds();
        let at = bounds.left() + 0.4 * bounds.width();
        let v = mesh.vertices.iter().min_by(|a, b| (a.pos.x - at).abs().total_cmp(&(b.pos.x - at).abs())).expect("the face has vertices");
        let own = rgba(gp.gradient.sampler()((v.pos.x - bounds.left()) / bounds.width()));
        assert!(v.color.r().abs_diff(own.r()) <= 1, "{:?} is not {own:?}", v.color);
        v.color.r()
    };
    let straight = shade(&gp);
    gp.gradient.midpoints = vectorcraft_color::MidpointCurve::Smooth;
    assert!(straight.abs_diff(shade(&gp)) > 20, "{straight}");
}

/// A linear gradient at 90 degrees runs from its start stop at the bottom to its end stop at the
/// top, with an edge at its moved midpoint carrying the sampled color there.
#[test]
fn vertical_linear_face_runs_bottom_to_top_through_its_midpoint() {
    let mut gp = paint(GradientKind::Linear, 90.0);
    let midpoint = 0.40;
    gp.gradient.stops[0].midpoint = midpoint;
    let middle_color = rgba(gp.gradient.sampler()(midpoint));
    let mesh = face_mesh(gp, 1.0, Some(24.0));
    let bounds = mesh.calc_bounds();
    let closest_to = |y: f32| mesh.vertices.iter().min_by(|a, b| (a.pos.y - y).abs().total_cmp(&(b.pos.y - y).abs())).expect("the face has vertices");
    let top = closest_to(bounds.top());
    let bottom = closest_to(bounds.bottom());
    assert!(bottom.color.r() > top.color.r());
    let middle_y = bounds.bottom() - midpoint * bounds.height();
    let middle = closest_to(middle_y);
    assert!((middle.pos.y - middle_y).abs() < 1e-3);
    assert_eq!(middle.color, middle_color);
}
