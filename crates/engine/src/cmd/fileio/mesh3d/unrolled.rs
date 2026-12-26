//! The gradient or pattern under the graphics or the Map Art of a side, laid out as the picture of
//! that side is ([`MeshGraphics::unrolled`]).
//!
//! The paint lies in the plane of the art, and the side is laid out flat along its outline and its
//! depth. Every triangle of the mesh has its corners in both ([`MeshPaint::art`],
//! [`MeshGraphics::art`]), so the paint is drawn flat first, and each pixel of the side's picture
//! then takes the color at the point of the art that its triangle shows there. The side has the
//! colors under its graphics that it has without them.
//!
//! The color depends only on the point of the art, so triangles that share an edge agree there.
//! A pixel that no triangle draws takes the nearest one drawn ([`nearest_covered`]).
//!
//! A wall is made of the edge of the art, where the four pixels around a point lie half outside it.
//! Those outside take a color from inside the art's outline ([`extend_edge_colors`]), so a wall shows
//! nothing that a pattern has past the edge. Where the art is narrower than a pixel or two of the flat
//! paint, a color may be from up to a pixel beside it. The outline does not show a gap narrower than
//! a pixel of the flat paint, so a color there may be from up to three pixels away, across the gap.
//!
//! [`MeshGraphics::unrolled`]: vectorcraft_render::effects::MeshGraphics::unrolled
//! [`MeshGraphics::art`]: vectorcraft_render::effects::MeshGraphics::art

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, cancel};
use vectorcraft_render::effects::{MappedFacets, MeshGraphics, MeshPaint, opaque_paint};
use vectorcraft_render::{Rendered, Renderer};

use super::{MARGIN, TextureBudget, TracedPixels, ground_paint, nearest_covered, paint_frame, traced_pixels};

/// The pixels of the flat paint for each pixel of the side's picture, along a side of both. The flat
/// paint is never larger than the picture may be.
const FLAT_SCALE: f64 = 2.0;

/// The pixels of the flat paint on each side of the bounds of the art's points.
const AROUND: u32 = 3;

/// The most steps that laying gradients and patterns out on the sides of one export takes: one for
/// each pixel a triangle covers, and some for each triangle and each row it crosses
/// ([`Placed::steps`]). VectorCraft's own value.
pub(super) const MAX_STEPS: u64 = 1 << 26;

/// Where the paint of a side lies on it: for each corner of the side's mesh, its point of the side
/// laid out flat and its point of the art. The facets of a bevel with Map Art are divided, as the
/// export writes them ([`MappedFacets`]).
pub(super) struct Layout<'a> {
    paint: &'a MeshPaint,
    on: Cow<'a, [Point]>,
    art: Cow<'a, [Point]>,
    triangles: Cow<'a, [[u32; 3]]>,
}

/// The picture of a paint as it lies on the flat art: the part of the art's plane it covers, which is
/// [`AROUND`] pixels more on each side than the bounds of the art's points, its pixels a point and its
/// size in pixels.
struct Flat {
    frame: Rect,
    scale: f64,
    size: (u32, u32),
}

impl<'a> Layout<'a> {
    /// The layout of `paint` on the side that `g` unrolls: on `facets`, its facets divided under Map Art,
    /// or on its `triangles`.
    pub fn of((g, paint): (&'a MeshGraphics, &'a MeshPaint), triangles: &'a [[u32; 3]], facets: Option<MappedFacets>) -> Self {
        match facets {
            Some((triangles, on, art)) => Self { paint, on: on.into(), art: art.into(), triangles: triangles.into() },
            None => Self { paint, on: (&g.art).into(), art: (&paint.art).into(), triangles: triangles.into() },
        }
    }

    /// The opacity of the side and its graphics together: that of the fill or stroke and the
    /// object's. The opacity of a gradient's stops is in its pixels.
    pub fn opacity(&self) -> f32 {
        self.paint.opacity * self.paint.object
    }

    /// Take from `budget` what [`Self::pixels`] takes for a picture of `w` × `h` pixels over `frame` at
    /// `scale` pixels a point: the lines of the paint outlines, the pixels of the flat paint and of the
    /// side, and the steps between them. For a gradient with transparent stops or freeform points,
    /// the flat and side pictures count once as drawn and once with the gradient made opaque. When
    /// `paint.area` is present, its outline counts once as a picture the size of the flat paint.
    /// False past the budget's limits and when the paint has no picture.
    /// In either case the budget records the reason and takes nothing.
    pub fn take(&self, budget: &mut TextureBudget, (frame, scale): (Rect, f64), (w, h): (u32, u32)) -> bool {
        let Some(flat) = self.flat(scale, w.max(h)) else {
            budget.averaged = true;
            return false;
        };
        let flat_count = u64::from(flat.size.0) * u64::from(flat.size.1);
        let side_count = u64::from(w) * u64::from(h);
        let pictures = 1 + u64::from(opaque_paint(&self.paint.paint).1.is_some());
        let area_count = flat_count * u64::from(self.paint.area.is_some());
        let pixels = flat_count.saturating_add(side_count).saturating_mul(pictures).saturating_add(area_count);
        let min_steps = self.triangles.len() as u64;
        let Some(room) = budget.lay_room(pixels, min_steps) else { return false };
        let lines = budget.lines;
        let outlined = self.paint.traced.iter().chain(&self.paint.area).all(|art| budget.trace(art, flat.scale));
        let steps = if outlined { self.steps((frame, scale), min_steps, room) } else { 0 };
        if !outlined || steps > room {
            budget.plain = true;
            budget.lines = lines;
            return false;
        }
        budget.steps += steps;
        budget.painted.0 += pixels;
        true
    }

    /// The paint in the pixels of the side's picture, `w` × `h` pixels over `frame` at `scale` pixels a
    /// point, for which [`Self::take`] made room. `None` when the paint has no picture or work is canceled.
    pub fn pixels(&self, doc: &Document, renderer: &mut Renderer, (frame, scale): (Rect, f64), (w, h): (u32, u32)) -> Option<TracedPixels> {
        let flat = self.flat(scale, w.max(h))?;
        let drawn = flat_pixels(doc, renderer, self.paint, (flat.frame, flat.scale), flat.size)?;
        self.lay(&drawn, (flat.frame, flat.scale), (frame, scale), (w, h))
    }

    /// The flat paint under a side whose picture has `scale` pixels a point and is at most `most` long.
    /// `None` when the paint has no picture.
    fn flat(&self, scale: f64, most: u32) -> Option<Flat> {
        let art = paint_frame(self.paint)?;
        let around = 2 * AROUND;
        // An export's pictures are at least 128 pixels long.
        let scale = (FLAT_SCALE * scale).min(f64::from(most.saturating_sub(around).max(1)) / art.width().max(art.height()));
        let fit = |side: f64| ((side * scale).ceil() as u32).saturating_add(around).min(most.max(around + 1));
        let frame = art.inflate(f64::from(AROUND) / scale, f64::from(AROUND) / scale);
        Some(Flat { frame, scale, size: (fit(art.width()), fit(art.height())) })
    }

    /// The steps of [`Self::lay`], starting with one for each triangle. Counting stops past `limit`.
    fn steps(&self, at: (Rect, f64), mut steps: u64, limit: u64) -> u64 {
        for t in self.triangles.iter() {
            if steps > limit {
                break;
            }
            steps = steps.saturating_add(self.placed(t, at).map_or(0, |t| t.steps()));
        }
        steps
    }

    /// Triangle `t` in the pixels of a picture of `frame` at `scale` pixels a point. `None` for one
    /// without an area there, or with a corner that has no place.
    fn placed(&self, t: &[u32; 3], (frame, scale): (Rect, f64)) -> Option<Placed> {
        let corner = |i: u32| {
            let (on, art) = (*self.on.get(i as usize)?, *self.art.get(i as usize)?);
            Some((Point::new((on.x - frame.x0) * scale, (on.y - frame.y0) * scale), art))
        };
        let [a, b, c] = [corner(t[0])?, corner(t[1])?, corner(t[2])?];
        let placed = Placed { on: [a.0, b.0, c.0], art: [a.1, b.1, c.1] };
        let area = placed.twice_area();
        let known = area.is_finite() && placed.art.iter().all(|p| p.is_finite());
        (known && area != 0.0).then_some(placed)
    }

    /// The pixels of `drawn`, the flat paint over `flat` at `flat_scale`, laid out over the picture
    /// that [`Self::pixels`] describes. `None` when no triangle covers a pixel or work is canceled.
    fn lay(&self, drawn: &TracedPixels, (flat, flat_scale): (Rect, f64), (frame, scale): (Rect, f64), (w, h): (u32, u32)) -> Option<TracedPixels> {
        let (margin, width) = (f64::from(MARGIN), w + 2 * MARGIN);
        let count = width as usize * (h + 2 * MARGIN) as usize;
        let (across, down) = (Samples { count: w, extent: frame.width() * scale }, Samples { count: h, extent: frame.height() * scale });
        let mut covered = vec![0u8; count];
        let mut shown = vec![[0u8; 4]; count];
        let mut opaque = drawn.opaque.as_ref().map(|from| (from, vec![[0u8; 4]; count]));
        for t in self.triangles.iter().filter_map(|t| self.placed(t, (frame, scale))) {
            let (top, bottom) = t.rows();
            for y in down.within(top, bottom) {
                if cancel::is_cancelled() {
                    return None;
                }
                let Some((left, right)) = t.span(down.at(y)) else { continue };
                for x in across.within(left, right) {
                    let art = t.art_at(Point::new(across.at(x), down.at(y)));
                    let at = Point::new((art.x - flat.x0) * flat_scale + margin, (art.y - flat.y0) * flat_scale + margin);
                    let k = (y + MARGIN) as usize * width as usize + (x + MARGIN) as usize;
                    covered[k] = 255;
                    shown[k] = sample(&drawn.shown, at);
                    if let Some((from, into)) = &mut opaque {
                        into[k] = sample(from, at);
                    }
                }
            }
        }
        if cancel::is_cancelled() {
            return None;
        }
        let nearest = nearest_covered(&covered, width as usize)?;
        let spread =
            |pixels: &[[u8; 4]]| Rendered { width, height: h + 2 * MARGIN, pixels: nearest.iter().flat_map(|k| pixels[*k as usize]).collect() };
        Some(TracedPixels { shown: spread(&shown), opaque: opaque.map(|(_, pixels)| spread(&pixels)) })
    }
}

/// `paint` as it lies on the flat art, over `flat` at `scale` pixels a point, with the margins of
/// [`TracedPixels`].
fn flat_pixels(doc: &Document, renderer: &mut Renderer, paint: &MeshPaint, (flat, scale): (Rect, f64), (w, h): (u32, u32)) -> Option<TracedPixels> {
    if let Some(art) = &paint.traced {
        return traced_pixels(doc, renderer, art, (flat, scale), (w, h));
    }
    let (cols, rows) = (w + 2 * MARGIN, h + 2 * MARGIN);
    let (pw, ph) = (u16::try_from(cols).ok()?, u16::try_from(rows).ok()?);
    let margin = f64::from(MARGIN);
    let view = Affine::translate((margin, margin)) * Affine::scale(scale) * Affine::translate((-flat.x0, -flat.y0));
    // A pixel more on each side, so that the pixels at the edge are covered whole.
    let reach = (margin + 1.0) / scale;
    let back = Rect::new(flat.x0 - reach, flat.y0 - reach, flat.x0 + f64::from(w) / scale + reach, flat.y0 + f64::from(h) / scale + reach);
    let (ground, area) = ground_paint((&paint.paint, paint.fit), back);
    let mut draw = |paint: Paint| {
        let node = Node::path(NodeId(0), craft_geom::shapes::rectangle(area), Appearance::basic(paint, Paint::None, 0.0));
        renderer.render_node(doc, &Arc::new(node), pw, ph, view)
    };
    let opaque = match opaque_paint(&ground) {
        (opaque, Some(_)) => Some(draw(opaque)?),
        _ => None,
    };
    let mut drawn = TracedPixels { shown: draw(ground)?, opaque };
    if let Some(mask) = paint.area.as_ref().and_then(|area| renderer.render_node(doc, area, pw, ph, view)) {
        if cancel::is_cancelled() {
            return None;
        }
        extend_edge_colors(&mut drawn, &mask);
        if cancel::is_cancelled() {
            return None;
        }
    }
    Some(drawn)
}

/// Give the pixels of the flat paint at the edge of the art colors from inside it. A partially covered
/// pixel takes the color of the nearest fully covered pixel within three pixels if every pixel the
/// line between their centers crosses has coverage in `mask`. Otherwise it keeps its color. Fully
/// covered pixels keep their colors. An uncovered pixel with a covered neighbor takes the resolved
/// color of its nearest covered pixel. Diagonal neighbors count. Pixels farther outside keep their
/// colors for outward bevels. Once work is canceled it stops, and the colors stay as they are.
fn extend_edge_colors(drawn: &mut TracedPixels, mask: &Rendered) {
    let (width, height) = (mask.width as usize, mask.height as usize);
    let pixels = mask.pixels.as_chunks::<4>().0;
    let coverage: Vec<u8> = pixels.iter().map(|p| if p[3] > 0 { 255 } else { 0 }).collect();
    let Some(mut source) = nearest_covered(&coverage, width) else { return };
    let mut offsets = Vec::with_capacity(28);
    for dy in -3_isize..=3 {
        for dx in -3_isize..=3 {
            if (1..=9).contains(&(dx * dx + dy * dy)) {
                offsets.push((dx, dy));
            }
        }
    }
    offsets.sort_unstable_by_key(|&(dx, dy)| (dx * dx + dy * dy, dy, dx));

    for (k, (pixel, from)) in pixels.iter().zip(&mut source).enumerate() {
        if k % width == 0 && cancel::is_cancelled() {
            return;
        }
        *from = match pixel[3] {
            0 => continue,
            255 => k as u32,
            _ => {
                let (x, y) = (k % width, k / width);
                let full = offsets.iter().find_map(|&(dx, dy)| {
                    let (col, row) = (x.checked_add_signed(dx)?, y.checked_add_signed(dy)?);
                    if col >= width || row >= height {
                        return None;
                    }
                    let other = row * width + col;
                    (pixels[other][3] == 255 && covered_line(&coverage, width, (x, y), (dx, dy))).then_some(other as u32)
                });
                full.unwrap_or(k as u32)
            }
        };
    }
    // Uncovered pixels still point to their nearest covered pixel, where the source is now resolved.
    for (k, &alpha) in coverage.iter().enumerate() {
        if alpha == 0 {
            let nearest = source[k] as usize;
            let beside = (k % width).abs_diff(nearest % width) <= 1 && (k / width).abs_diff(nearest / width) <= 1;
            source[k] = if beside { source[nearest] } else { k as u32 };
        }
    }
    for image in std::iter::once(&mut drawn.shown).chain(&mut drawn.opaque) {
        let pixels = image.pixels.as_chunks::<4>().0;
        image.pixels = source.iter().flat_map(|&k| pixels[k as usize]).collect();
    }
}

/// Check the coverage of each pixel the line crosses between its two pixel centers.
fn covered_line(coverage: &[u8], width: usize, (x, y): (usize, usize), (dx, dy): (isize, isize)) -> bool {
    let (cols, rows) = (dx.abs(), dy.abs());
    let (mut col, mut row) = (0, 0);
    while (col, row) != (cols, rows) {
        let next_col = (2 * col + 1) * rows;
        let next_row = (2 * row + 1) * cols;
        // At a corner the line enters the diagonal pixel directly.
        col += isize::from(next_col <= next_row);
        row += isize::from(next_row <= next_col);
        let x = x.wrapping_add_signed(col * dx.signum());
        let y = y.wrapping_add_signed(row * dy.signum());
        if coverage[y * width + x] == 0 {
            return false;
        }
    }
    true
}

/// The color of `from` at `at`, between the centers of the four pixels around it.
pub(super) fn sample(from: &Rendered, at: Point) -> [u8; 4] {
    let (cols, rows) = (from.width as usize, from.height as usize);
    let pixels = from.pixels.as_chunks::<4>().0;
    let (x, y) = ((at.x - 0.5).clamp(0.0, (cols - 1) as f64), (at.y - 0.5).clamp(0.0, (rows - 1) as f64));
    let (left, top) = (x as usize, y as usize);
    let (right, bottom) = ((left + 1).min(cols - 1), (top + 1).min(rows - 1));
    let (fx, fy) = ((x - left as f64) as f32, (y - top as f64) as f32);
    let row = |y: usize, k: usize| f32::from(pixels[y * cols + left][k]) * (1.0 - fx) + f32::from(pixels[y * cols + right][k]) * fx;
    std::array::from_fn(|k| (row(top, k) * (1.0 - fy) + row(bottom, k) * fy).round() as u8)
}

/// The points along one side of a picture at which its `count` pixels are sampled, where the picture
/// holds something for `extent` pixels: the middle of each pixel, and of the part that is held of the
/// last one, so a side thinner than a pixel is sampled within it.
struct Samples {
    count: u32,
    extent: f64,
}

impl Samples {
    /// Where pixel `k` is sampled.
    fn at(&self, k: u32) -> f64 {
        let start = f64::from(k);
        let end = if k + 1 < self.count { start + 1.0 } else { self.extent.clamp(start, start + 1.0) };
        (start + end) / 2.0
    }

    /// The pixels sampled from `low` to `high`, both included.
    fn within(&self, low: f64, high: f64) -> Range<u32> {
        let last = self.count - 1;
        let end = self.at(last);
        let from = if low <= end { ((low - 0.5).ceil().max(0.0) as u32).min(last) } else { self.count };
        let to = if high >= end { self.count } else { ((high - 0.5).floor() + 1.0).max(0.0) as u32 };
        from..to
    }
}

/// A triangle of a side: its corners in the pixels of the side's picture, and their points of the
/// art.
struct Placed {
    on: [Point; 3],
    art: [Point; 3],
}

impl Placed {
    /// Twice the area in pixels, negative for corners in the other order.
    fn twice_area(&self) -> f64 {
        let [a, b, c] = self.on;
        (b - a).cross(c - a)
    }

    /// The highest and the lowest corner.
    fn rows(&self) -> (f64, f64) {
        let [a, b, c] = self.on.map(|p| p.y);
        (a.min(b).min(c), a.max(b).max(c))
    }

    /// The steps the triangle takes, counted without drawing it. The rows it crosses are at most a
    /// pixel longer than its height; their spans add up to at most its area and its widest one, and
    /// each may hold a pixel more than its length.
    fn steps(&self) -> u64 {
        let (top, bottom) = self.rows();
        let [a, b, c] = self.on.map(|p| p.x);
        let wide = a.max(b).max(c) - a.min(b).min(c);
        (2.0 * (bottom - top + 1.0) + wide + self.twice_area().abs() / 2.0).ceil() as u64
    }

    /// Where the row at height `y` enters and leaves the triangle.
    fn span(&self, y: f64) -> Option<(f64, f64)> {
        let [a, b, c] = self.on;
        let mut span: Option<(f64, f64)> = None;
        for (a, b) in [(a, b), (b, c), (c, a)] {
            if !(a.y.min(b.y)..=a.y.max(b.y)).contains(&y) {
                continue;
            }
            let crossed = a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x);
            let (left, right) = if a.y == b.y { (a.x.min(b.x), a.x.max(b.x)) } else { (crossed, crossed) };
            span = Some(span.map_or((left, right), |(l, r)| (l.min(left), r.max(right))));
        }
        span
    }

    /// The point of the art at `p`, a point of the triangle.
    fn art_at(&self, p: Point) -> Point {
        let [a, b, c] = self.on;
        let area = self.twice_area();
        let s = ((p - a).cross(c - a) / area).clamp(0.0, 1.0);
        let t = ((b - a).cross(p - a) / area).clamp(0.0, 1.0 - s);
        self.art[0] + (self.art[1] - self.art[0]) * s + (self.art[2] - self.art[0]) * t
    }
}

#[cfg(test)]
mod tests;
