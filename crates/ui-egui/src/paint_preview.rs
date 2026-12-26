//! Paint previews: the gradient face a paint well draws, and the paint a well shows.
//!
//! The framework's well draws the checkerboard under every face, so a face paints only its own
//! colours.

use std::hash::{Hash, Hasher};

use craft::color_ui::ui::{self as color_ui, GradientPreview, ImagePreview};
use craft::theme::Srgba;
use craft::ui::primitives::{CachedTexture, ContentPainterCx, FacePaint};
use craft_geom::kurbo::{Point, Rect as Bounds};
use egui::emath::GuiRounding;
use egui::{Color32, Mesh, Rect, Shape, Stroke, pos2};
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, Paint};

use crate::panels::color::printable_paint;

/// A face drawing `gradient` as it would look on an object of the well's shape: linear along its
/// angle, radial from the centre, freeform from its colour points. The rect is rounded to whole
/// pixels, as filled rectangles are when drawn, so the face lines up with a colour well beside it
/// (#3826).
pub fn paint_face(gradient: &GradientPaint) -> FacePaint {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // The serialised form holds every field the mesh reads.
    serde_json::to_string(gradient).unwrap_or_default().hash(&mut hasher);
    let gradient = gradient.clone();
    FacePaint::new(hasher.finish(), move |cx, rect| gradient_mesh(cx, rect, &gradient))
}

/// Paints `gradient` into `rect` as [`paint_face`]'s face does, without building a keyed face
/// (for a painter that draws it once and never caches it).
pub fn gradient_mesh(cx: &ContentPainterCx<'_>, rect: Rect, gradient: &GradientPaint) {
    let rect = rect.round_to_pixels(cx.painter.pixels_per_point());
    if !(rect.width() > 0.0 && rect.height() > 0.0) {
        return;
    }
    if gradient.gradient.kind == GradientKind::Linear
        && !gradient.gradient.is_spread()
        && let Some(mesh) = linear_chip_mesh(gradient, rect)
    {
        cx.data_shapes([Shape::mesh(mesh)]);
        return;
    }
    let (cols, rows) = chip_grid(&gradient.gradient, rect.width(), rect.height());
    let colors = gradient_chip_colors(gradient, rect.width(), rect.height(), cols, rows);
    let mut mesh = Mesh::default();
    for (k, color) in colors.into_iter().enumerate() {
        let (i, j) = (k % (cols + 1), k / (cols + 1));
        let at = pos2(rect.left() + rect.width() * i as f32 / cols as f32, rect.top() + rect.height() * j as f32 / rows as f32);
        mesh.colored_vertex(at, color);
    }
    for j in 0..rows as u32 {
        for i in 0..cols as u32 {
            let v = j * (cols as u32 + 1) + i;
            mesh.add_triangle(v, v + 1, v + cols as u32 + 1);
            mesh.add_triangle(v + 1, v + cols as u32 + 2, v + cols as u32 + 1);
        }
    }
    cx.data_shapes([Shape::mesh(mesh)]);
}

/// Most strips a linear chip is cut into per point of its width plus height; a gradient with more
/// stops and midpoints than that is drawn on the grid instead.
const LINEAR_CHIP_CUTS_PER_POINT: f32 = 2.0;

/// Cuts a Classic linear gradient without spread into strips at each stop and
/// midpoint, with up to three more cuts in each half of a span, the widest slices first, while the
/// budget set by [`LINEAR_CHIP_CUTS_PER_POINT`] has room for them. Returns `None` for other mixing
/// methods, for stops out of offset order or with a non-finite offset or midpoint, for a chip too
/// small to hold the two outer cuts, and when the distinct stop and midpoint positions inside the
/// chip alone exceed the budget.
fn linear_chip_mesh(gp: &GradientPaint, rect: Rect) -> Option<Mesh> {
    const SLICES_PER_HALF: usize = 4;
    let g = &gp.gradient;
    if !g.method.is_classic()
        || g.stops.iter().any(|s| !(s.offset.is_finite() && s.midpoint.is_finite()))
        || g.stops.windows(2).any(|w| w[0].offset > w[1].offset)
    {
        return None;
    }
    // Reserve two cuts for the outer strip bounds.
    let budget = ((LINEAR_CHIP_CUTS_PER_POINT * (rect.width() + rect.height())) as usize).checked_sub(2)?;

    let mut cuts: Vec<_> = g.stops.iter().map(|s| s.offset).filter(|t| (0.0..=1.0).contains(t)).collect();
    let mut hard_stops = Vec::new();
    cuts.dedup_by(|a, b| {
        if a == b {
            hard_stops.push(*a);
            true
        } else {
            false
        }
    });
    // Each span between two stops at different offsets, with the offset its midpoint is drawn at.
    let spans: Vec<_> =
        g.stops.windows(2).filter(|w| w[0].offset < w[1].offset).map(|w| (w[0].offset, w[0].half_mix_offset(&w[1]), w[1].offset)).collect();
    cuts.extend(spans.iter().map(|&(_, middle, _)| middle));
    cuts.retain(|t| (0.0..=1.0).contains(t));
    cuts.sort_by(f32::total_cmp);
    cuts.dedup();
    // Cuts at 0 and 1 fall on the chip's outer bounds, which the budget already reserves.
    let spare = budget.checked_sub(cuts.iter().filter(|t| 0.0 < **t && **t < 1.0).count())?;
    // Extra cuts limit the interpolation error from profile conversion and premultiplied opacity.
    // They take only the room the stops and midpoints leave, and each one goes to the half of a
    // span whose slices on the chip are the widest so far.
    let halves: Vec<_> = spans
        .iter()
        .flat_map(|&(start, middle, end)| [(start, middle), (middle, end)])
        .map(|(from, to)| (from.max(0.0), to.min(1.0)))
        .filter(|(from, to)| from < to)
        .collect();
    let mut slices: Vec<_> =
        halves.iter().enumerate().flat_map(|(half, (from, to))| (1..SLICES_PER_HALF).map(move |n| ((to - from) / n as f32, half))).collect();
    slices.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut extra = vec![0_usize; halves.len()];
    for &(_, half) in slices.iter().take(spare) {
        extra[half] += 1;
    }
    for (&(from, to), &extra) in halves.iter().zip(&extra) {
        cuts.extend((1..=extra).map(|i| from + (to - from) * (i as f32 / (extra + 1) as f32)));
    }
    cuts.extend([f32::NEG_INFINITY, f32::INFINITY]);
    cuts.sort_by(f32::total_cmp);
    cuts.dedup();

    let bounds = Bounds::new(0.0, 0.0, f64::from(rect.width()), f64::from(rect.height()));
    let geom = chip_geom(gp, bounds);
    // The fitted gradient spans the chip. Roundoff can put its outer corners past the endpoints.
    let corners = [Point::ORIGIN, Point::new(bounds.x1, 0.0), Point::new(bounds.x1, bounds.y1), Point::new(0.0, bounds.y1)]
        .map(|p| (p, geom.param_at(GradientKind::Linear, p).clamp(0.0, 1.0)));
    let sample = g.sampler();
    let first = g.stops.first().map(|s| s.offset);
    let last = g.stops.last().map(|s| (s.offset, rgba((s.color, s.opacity))));
    let mut mesh = Mesh::default();
    let mut strip = Vec::with_capacity(6);
    for cut in cuts.windows(2) {
        let (low, high) = (cut[0], cut[1]);
        let (lo, hi) = (f64::from(low), f64::from(high));
        strip.clear();
        // Walk the rectangle in winding order. Its in-range corners and the two cut lines'
        // intersections with its edges form the clipped convex polygon in the same order.
        for (i, &(p, t)) in corners.iter().enumerate() {
            let (q, u) = corners[(i + 1) % corners.len()];
            if lo <= t && t <= hi {
                strip.push((p, t));
            }
            let levels = if t < u { [lo, hi] } else { [hi, lo] };
            for level in levels {
                if t.min(u) < level && level < t.max(u) {
                    strip.push((p.lerp(q, (level - t) / (u - t)), level));
                }
            }
        }
        if strip.len() < 3 {
            continue;
        }
        // Past the last stop the gradient keeps that stop's color. The sampler gives a Classic mix
        // at the stop itself, an RGB color, which can't show the color of a CMYK or Lab stop
        // outside a narrow working RGB space, so the padded strip takes the stop's color
        // throughout instead of fading across it.
        let padded = last.filter(|&(offset, _)| low >= offset).map(|(_, color)| color);
        // The sampler takes the earlier color at a hard stop, and the first stop's own color at
        // the first stop, where the mix after it can start from another color for the same reason.
        // Start the following strip with the first sample on the other side, at the very same
        // geometric position.
        let hard = low.is_finite() && (first == Some(low) || hard_stops.get(hard_stops.partition_point(|t| *t < low)) == Some(&low));
        let base = mesh.vertices.len() as u32;
        for &(p, t) in &strip {
            let offset = t.clamp(0.0, 1.0) as f32;
            let offset = if hard && offset <= low { low.next_up() } else { offset };
            let color = padded.unwrap_or_else(|| rgba(sample(offset)));
            mesh.colored_vertex(pos2((f64::from(rect.left()) + p.x) as f32, (f64::from(rect.top()) + p.y) as f32), color);
        }
        for i in 1..strip.len() as u32 - 1 {
            mesh.add_triangle(base, base + i, base + i + 1);
        }
    }
    Some(mesh)
}

/// The solid colour of `color` as the framework's colour type.
fn srgba(color: &Color) -> Srgba {
    let [r, g, b, _] = color.to_rgba8(1.0);
    Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)
}

/// `paint` as a paint well shows it. `tile` gives the texture of the pattern named to it; `None`
/// shows the field fill until the host has one.
pub fn well_paint(paint: &Paint, tile: &dyn Fn(&str) -> Option<CachedTexture>) -> color_ui::Paint {
    match paint {
        Paint::None => color_ui::Paint::None,
        Paint::Solid { color, .. } => color_ui::Paint::Solid(srgba(color)),
        Paint::Gradient(g) => {
            let stops = g.gradient.stops.iter().map(|s| (s.offset, srgba(&s.color).with_alpha(s.opacity))).collect();
            color_ui::Paint::Gradient(GradientPreview::new(stops).face(paint_face(g)))
        }
        Paint::Pattern { pattern, .. } => color_ui::Paint::Pattern(ImagePreview::new(pattern.clone(), tile(pattern))),
    }
}

/// A face painting `paint` with [`paint_rect`], keyed by every field of the paint.
pub fn rect_face(paint: &Paint) -> FacePaint {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(paint).unwrap_or_default().hash(&mut hasher);
    let paint = paint.clone();
    FacePaint::new(hasher.finish(), move |cx, rect| paint_rect(cx, rect, &paint))
}

/// [`rect_face`] showing `paint` as [`printable_paint`] gives it, mapped when the face is drawn, so a list that draws a
/// few of its faces maps those alone. `cmyk` is as `printable_paint` takes it, and `colors` is the key of the color
/// settings in use ([`crate::panels::color_key`]).
pub(crate) fn printable_rect_face(cmyk: bool, colors: u64, paint: &Paint) -> FacePaint {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (cmyk, colors, serde_json::to_string(paint).unwrap_or_default()).hash(&mut hasher);
    let paint = paint.clone();
    FacePaint::new(hasher.finish(), move |cx, rect| paint_rect(cx, rect, &printable_paint(cmyk, &paint)))
}

/// Paints `paint` into `rect` of a content painter (a `Picture::painter` body). Nothing is drawn
/// for no paint: the picture's own surface shows.
pub fn paint_rect(cx: &ContentPainterCx<'_>, rect: Rect, paint: &Paint) {
    match paint {
        Paint::None => {}
        Paint::Solid { color, .. } => {
            let [r, g, b, _] = color.to_rgba8(1.0);
            cx.data_shapes([Shape::rect_filled(rect, 0.0, Color32::from_rgb(r, g, b))]);
        }
        Paint::Gradient(g) => paint_face(g).paint(cx, rect),
        Paint::Pattern { .. } => {
            let mut shapes = vec![Shape::rect_filled(rect, 0.0, Color32::from_gray(200))];
            for i in 0..4 {
                let x = rect.left() + rect.width() * i as f32 / 4.0;
                shapes.push(Shape::line_segment(
                    [pos2(x, rect.bottom()), pos2(x + rect.width() / 4.0, rect.top())],
                    Stroke::new(1.0, Color32::from_gray(90)),
                ));
            }
            cx.data_shapes(shapes);
        }
    }
}

/// Most grid cells across (and down) a chip of a gradient that repeats or reflects.
const SPREAD_CHIP_CELLS: usize = 128;

/// The grid (columns, rows) a `width` x `height` chip of gradient `g` is sampled on: a cell about
/// every 3 points (at most 64 a side, 16 for a freeform gradient, whose sampling is costly per
/// spot; the mesh interpolates between them), and for a gradient that repeats or reflects at
/// least 4 cells a run along each side (at most one a point, and [`SPREAD_CHIP_CELLS`]), so the
/// grid's points do not all fall at the same place in a run and paint the chip one color. For
/// such a gradient a side gets a cell or two more when its points would fall at fewer than three
/// places in a run.
pub fn chip_grid(g: &Gradient, width: f32, height: f32) -> (usize, usize) {
    let freeform = g.kind == GradientKind::Freeform;
    let max = if freeform { 16 } else { 64 };
    let runs = if g.is_spread() { g.repeat_count() as usize } else { 1 };
    let least = if runs > 1 { (4 * runs).min(SPREAD_CHIP_CELLS) } else { 1 };
    let gcd = |mut a: usize, mut b: usize| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let side = |len: f32| {
        let mut cells = ((len / 3.0).ceil() as usize).clamp(1, max).max(least.min(len.ceil() as usize));
        // Points `i / cells` of the way along fall at `cells / gcd(cells, runs)` places in a run.
        while runs > 1 && cells / gcd(cells, runs) < 3 {
            cells += 1;
        }
        cells
    };
    (side(width), side(height))
}

/// The colours at the `(cols + 1) x (rows + 1)` grid points (row by row) of a `width` x `height`
/// chip showing `gp` as it would look on an object of that size, with the gradient's opacity as
/// their alpha.
pub fn gradient_chip_colors(gp: &GradientPaint, width: f32, height: f32, cols: usize, rows: usize) -> Vec<Color32> {
    let b = Bounds::new(0.0, 0.0, f64::from(width), f64::from(height));
    let at = |k: usize| {
        let (i, j) = (k % (cols + 1), k / (cols + 1));
        Point::new(b.width() * i as f64 / cols as f64, b.height() * j as f64 / rows as f64)
    };
    let n = (cols + 1) * (rows + 1);
    if let Some(contour) = gp.contour() {
        let reach = b.width().min(b.height()) * 0.3;
        let sample = gp.gradient.sampler();
        return (0..n)
            .map(|k| {
                let p = at(k);
                let from_edge = p.x.min(b.width() - p.x).min(p.y).min(b.height() - p.y);
                let depth = (from_edge / reach).clamp(0.0, 1.0) as f32;
                let t = if contour.direction == vectorcraft_color::ContourDirection::Inward { depth } else { 1.0 - depth };
                rgba(sample(t))
            })
            .collect();
    }
    if gp.gradient.kind == GradientKind::Freeform {
        let Some(painted) = vectorcraft_color::freeform::painted_box(b) else { return vec![Color32::TRANSPARENT; n] };
        let field = gp.freeform_on(painted).model_field(vectorcraft_color::freeform::spread_scale(painted));
        return (0..n)
            .map(|k| {
                let ([r, g, b], a) = field.display_sample(at(k));
                let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(if a.is_finite() { a } else { 1.0 }))
            })
            .collect();
    }
    let geom = chip_geom(gp, b);
    let sample = gp.gradient.sampler();
    (0..n)
        .map(|k| {
            let t = gp.gradient.spread_param(geom.param_at(gp.gradient.kind, at(k))).clamp(0.0, 1.0) as f32;
            rgba(sample(t))
        })
        .collect()
}

/// A sampled color and opacity as a chip vertex's color; a non-finite opacity counts as opaque.
fn rgba((c, a): (Color, f32)) -> Color32 {
    let [r, g, b, a] = c.to_rgba8(if a.is_finite() { a } else { 1.0 });
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// The smallest aspect a chip shows.
const CHIP_ASPECT_MIN: f64 = 0.25;

/// The geometry `gp` has on a chip of `bounds`.
fn chip_geom(gp: &GradientPaint, bounds: Bounds) -> GradientGeom {
    // A placed gradient keeps its direction; a fresh one is fitted to the chip at its angle.
    let angle = gp.geom.map_or(gp.angle, |g| g.angle_deg());
    let mut geom = GradientGeom::fit(gp.gradient.kind, bounds, if angle.is_finite() { angle } else { 0.0 });
    // The chip shows the shape the gradient has on its object: its aspect, with a mirrored conic turning the same way,
    // and its focal point at the same place in the ellipse.
    if gp.gradient.kind.is_centered()
        && let Some(placed) = gp.geom.filter(|g| g.aspect.is_finite())
    {
        // A thinner ellipse would fall between the points a chip is sampled at.
        geom.aspect = placed.aspect.abs().clamp(CHIP_ASPECT_MIN, 1.0 / CHIP_ASPECT_MIN).copysign(placed.aspect);
        geom.keep_focal_from(&placed);
    }
    geom
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::GradientStop;

    fn paint(kind: GradientKind, angle: f64) -> GradientPaint {
        let mut gp = GradientPaint::new(Gradient { kind, ..Gradient::default() });
        gp.angle = angle;
        gp
    }

    #[test]
    fn linear_chip_follows_the_angle() {
        // 5 x 5 grid points on a 20 x 20 chip; White (start) to Black (end).
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i];
        let side = gradient_chip_colors(&paint(GradientKind::Linear, 0.0), 20.0, 20.0, 4, 4);
        assert_eq!(at(&side, 0, 2), Color32::WHITE);
        assert_eq!(at(&side, 4, 2), Color32::BLACK);
        assert_eq!(at(&side, 2, 0), at(&side, 2, 4));
        // 90 degrees runs bottom to top: constant along rows, white at the bottom.
        let up = gradient_chip_colors(&paint(GradientKind::Linear, 90.0), 20.0, 20.0, 4, 4);
        assert_eq!(at(&up, 0, 4), Color32::WHITE);
        assert_eq!(at(&up, 0, 0), Color32::BLACK);
        assert_eq!(at(&up, 0, 2), at(&up, 4, 2));
    }

    /// A conic chip sweeps clockwise from its angle, or counterclockwise when the gradient is
    /// mirrored.
    #[test]
    fn conic_chip_sweeps_the_way_the_gradient_turns() {
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i].r();
        let mut gp = paint(GradientKind::Conic, 0.0);
        let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        // From the right: a quarter turn on is below the center, halfway around left of it.
        assert!(at(&chip, 2, 4).abs_diff(191) <= 2 && at(&chip, 2, 0).abs_diff(64) <= 2, "{chip:?}");
        assert!(at(&chip, 0, 2).abs_diff(128) <= 2, "{chip:?}");
        let c = craft_geom::kurbo::Point::new(50.0, 50.0);
        gp.geom = Some(vectorcraft_color::GradientGeom { start: c, end: c + craft_geom::kurbo::Vec2::new(10.0, 0.0), aspect: -1.0, focal: None });
        let mirrored = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        assert!(at(&mirrored, 2, 4).abs_diff(64) <= 2 && at(&mirrored, 2, 0).abs_diff(191) <= 2, "{mirrored:?}");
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

    /// A diamond chip runs from the center out to a square whose edges pass through the chip's
    /// corners: halfway along an edge and halfway to a corner are the same color.
    #[test]
    fn diamond_chip_runs_out_to_the_corners() {
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i].r();
        let chip = gradient_chip_colors(&paint(GradientKind::Diamond, 0.0), 20.0, 20.0, 4, 4);
        assert_eq!((at(&chip, 2, 2), at(&chip, 0, 0), at(&chip, 4, 4)), (255, 0, 0), "{chip:?}");
        for (i, j) in [(2, 0), (0, 2), (1, 1), (3, 3)] {
            assert!(at(&chip, i, j).abs_diff(128) <= 2, "({i}, {j}): {chip:?}");
        }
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

    #[test]
    fn radial_chip_runs_from_the_centre_out() {
        let colors = gradient_chip_colors(&paint(GradientKind::Radial, 0.0), 20.0, 20.0, 4, 4);
        assert_eq!(colors[2 * 5 + 2], Color32::WHITE);
        assert_eq!(colors[0], Color32::BLACK);
    }

    /// A stop at opacity 0 is clear on the chip of every kind, and one at 50% half clear.
    #[test]
    fn chip_shows_the_stops_opacity() {
        for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic] {
            let mut gp = paint(kind, 0.0);
            gp.gradient.stops = vec![
                GradientStop { opacity: 0.5, ..GradientStop::new(0.0, Color::BLACK) },
                GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) },
            ];
            let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
            let (lo, hi) = chip.iter().fold((u8::MAX, 0), |(lo, hi), c| (lo.min(c.a()), hi.max(c.a())));
            // No grid point of a conic chip lands exactly at the end of its sweep.
            assert!(lo <= if kind == GradientKind::Conic { 12 } else { 0 }, "{kind:?}: {chip:?}");
            assert!(hi.abs_diff(128) <= 1, "{kind:?}: {chip:?}");
        }
        let at = |colors: &[Color32], i: usize, j: usize| colors[j * 5 + i];
        let mut gp = paint(GradientKind::Linear, 0.0);
        gp.gradient.stops[1].opacity = 0.0;
        let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        assert_eq!(at(&chip, 0, 2), Color32::WHITE);
        assert_eq!(at(&chip, 4, 2).a(), 0);
        // Radial: an opaque edge around a clear center.
        let mut gp = paint(GradientKind::Radial, 0.0);
        gp.gradient.stops[0].opacity = 0.0;
        let chip = gradient_chip_colors(&gp, 20.0, 20.0, 4, 4);
        assert_eq!(at(&chip, 2, 2).a(), 0);
        assert_eq!(chip[0], Color32::BLACK);
    }

    #[test]
    fn freeform_chip_shows_the_points_opacity() {
        use craft_geom::kurbo::Point;
        use vectorcraft_color::{Freeform, FreeformPoint};
        let chip = |opacity: f32| {
            let mut gp = paint(GradientKind::Freeform, 0.0);
            let point = FreeformPoint { opacity, ..FreeformPoint::new(Point::new(10.0, 10.0), Color::BLACK) };
            gp.freeform = Some(Freeform { points: vec![point], ..Default::default() });
            gradient_chip_colors(&gp, 20.0, 20.0, 4, 4)
        };
        let (clear, opaque) = (chip(0.0), chip(1.0));
        assert_eq!((clear.len(), opaque.len()), (25, 25), "a color at each corner of the 4 by 4 cells");
        assert!(clear.iter().all(|c| c.a() == 0), "{clear:?}");
        assert!(opaque.iter().all(|c| *c == Color32::BLACK), "{opaque:?}");
    }

    /// A Holographic glow's chip is clear at the corners and nearly opaque at the center; a foil's
    /// chip is opaque everywhere.
    #[test]
    fn holographic_chips_show_a_glow_clear_at_its_edge_and_a_foil_opaque() {
        let lib = vectorcraft_color::libraries::builtin_library("holographic").unwrap();
        let chip = |name: &str| match &lib.swatch(name).unwrap().paint {
            Paint::Gradient(g) => gradient_chip_colors(g, 20.0, 20.0, 4, 4),
            p => panic!("{name}: {p:?}"),
        };
        let glow = chip("Mint Halo");
        assert!([0, 4, 20, 24].iter().all(|&i| glow[i].a() == 0), "{glow:?}");
        assert!(glow[2 * 5 + 2].a() >= 240, "{glow:?}");
        let foil = chip("Prism Veil");
        assert_eq!(foil.len(), glow.len(), "the same 5 by 5 corners");
        assert!(foil.iter().all(|c| c.a() == 255), "{foil:?}");
    }

    #[test]
    fn freeform_chip_mixes_points_in_the_model_they_share() {
        use craft_geom::kurbo::Point;
        use vectorcraft_color::{Freeform, FreeformPoint};
        let chip = |a: Color, b: Color| {
            let p = |x, c| FreeformPoint::new(Point::new(x, 10.0), c);
            let mut gp = paint(GradientKind::Freeform, 0.0);
            gp.freeform = Some(Freeform { points: vec![p(0.0, a), p(20.0, b)], ..Default::default() });
            gradient_chip_colors(&gp, 20.0, 20.0, 4, 4)[2 * 5 + 2]
        };
        let near = |got: Color32, want: [u8; 4]| [got.r(), got.g(), got.b()].iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3);
        let got = chip(Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let want = Color::cmyk(0.5, 0.0, 0.0, 0.5).to_rgba8(1.0);
        assert!(near(got, want), "CMYK: {got:?} vs {want:?}");
        let got = chip(Color::lab(90.0, -60.0, 40.0), Color::lab(30.0, 60.0, -40.0));
        let want = Color::lab(60.0, 0.0, 0.0).to_rgba8(1.0);
        assert!(near(got, want), "Lab: {got:?} vs {want:?}");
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
        let colors: Vec<_> =
            mesh.indices.as_chunks::<3>().0.iter().map(|triangle| triangle.map(|index| mesh.vertices[index as usize].color)).collect();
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
        let closest_to =
            |y: f32| mesh.vertices.iter().min_by(|a, b| (a.pos.y - y).abs().total_cmp(&(b.pos.y - y).abs())).expect("the face has vertices");
        let top = closest_to(bounds.top());
        let bottom = closest_to(bounds.bottom());
        assert!(bottom.color.r() > top.color.r());
        let middle_y = bounds.bottom() - midpoint * bounds.height();
        let middle = closest_to(middle_y);
        assert!((middle.pos.y - middle_y).abs() < 1e-3);
        assert_eq!(middle.color, middle_color);
    }
}
