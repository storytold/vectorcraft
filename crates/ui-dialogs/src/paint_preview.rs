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
use vectorcraft_color::{Color, ContourCorners, ContourDirection, Gradient, GradientGeom, GradientKind, GradientPaint, Paint};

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
/// midpoint and along the curve of a Smooth midpoint, with up to three more cuts in each half of a span, the widest slices first, while the
/// budget set by [`LINEAR_CHIP_CUTS_PER_POINT`] has room for them. Returns `None` for other mixing
/// methods, for stops out of offset order or with a non-finite offset or midpoint, for a chip too
/// small to hold the two outer cuts, and when the distinct stop, midpoint and curve positions
/// inside the chip alone exceed the budget.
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
    // Smooth midpoints curve on both sides, so the strips are cut where straight mixes follow them.
    let curve = g.painted_midpoints();
    if !curve.is_straight() {
        cuts.extend(g.stops.windows(2).flat_map(|w| curve.stops_between(&w[0], &w[1])).map(|(t, _)| t));
    }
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
pub fn printable_rect_face(cmyk: bool, colors: u64, paint: &Paint) -> FacePaint {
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
                let from_sides = (p.x.min(b.width() - p.x), p.y.min(b.height() - p.y));
                if contour.direction == ContourDirection::Inward {
                    return rgba(sample((from_sides.0.min(from_sides.1) / reach).clamp(0.0, 1.0) as f32));
                }
                // Out from a shape whose sides are `reach` inside the chip's.
                let (across, down) = ((reach - from_sides.0).max(0.0), (reach - from_sides.1).max(0.0));
                let out = if contour.corners == ContourCorners::Sharp { across.max(down) } else { across.hypot(down) };
                rgba(sample((out / reach).clamp(0.0, 1.0) as f32))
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
        && let Some(placed) = gp.geom.or(gp.shape).filter(|g| g.aspect.is_finite()).map(|g| g.drawn_as(gp.gradient.kind))
    {
        // A thinner ellipse would fall between the points a chip is sampled at.
        geom.aspect = placed.aspect.abs().clamp(CHIP_ASPECT_MIN, 1.0 / CHIP_ASPECT_MIN).copysign(placed.aspect);
        geom.keep_focal_from(&placed);
    }
    geom
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Color, Color32, GradientPaint, Mesh, Rect};

    /// `linear_chip_mesh` of this module.
    pub fn linear_chip_mesh(gp: &GradientPaint, rect: Rect) -> Option<Mesh> {
        super::linear_chip_mesh(gp, rect)
    }

    /// `rgba` of this module.
    pub fn rgba(a0: (Color, f32)) -> Color32 {
        super::rgba(a0)
    }
}
