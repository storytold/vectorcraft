//! The gradient or pattern under the graphics or the Map Art of a side, laid out as the picture of
//! that side is ([`MeshGraphics::unrolled`]).
//!
//! The paint lies in the plane of the art, and the side is laid out flat along its outline and its
//! depth. Every triangle of the mesh has its corners in both ([`MeshPaint::art`],
//! [`MeshGraphics::art`]), so the paint is drawn flat first, and each pixel of the side's picture
//! then takes the color at the point of the art that its triangle shows there. The side has the
//! colors under its graphics that it has without them.
//!
//! One triangle gives a pixel its whole color, and no pixel is a blend of a triangle and what lies
//! beside it, so the edges between triangles draw no seam. Two triangles that meet on a pixel's
//! sample show one point of the art there, and either may draw it. A pixel that no triangle draws,
//! beside the side or between two triangles after rounding, takes the nearest one drawn
//! ([`nearest_covered`]).
//!
//! [`MeshGraphics::unrolled`]: vectorcraft_render::effects::MeshGraphics::unrolled
//! [`MeshGraphics::art`]: vectorcraft_render::effects::MeshGraphics::art

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeId};
use vectorcraft_render::effects::{MappedFacets, MeshGraphics, MeshPaint, SolidMesh, opaque_paint};
use vectorcraft_render::{Rendered, Renderer};

use super::{MARGIN, TextureBudget, TracedPixels, ground_paint, nearest_covered, paint_frame, traced_pixels};

/// The pixels of the flat paint for each pixel of the side's picture, along a side of both. The flat
/// paint is never larger than the picture may be.
const FLAT_SCALE: f64 = 2.0;

/// The most steps that laying gradients and patterns out on the sides of one export takes: one for
/// each pixel a triangle covers, and some for each triangle and each row it crosses
/// ([`Placed::steps`]). VectorCraft's own value.
pub(super) const MAX_STEPS: u64 = 1 << 26;

/// Where the paint of a side lies on it: for each corner of the side's mesh, its point of the side
/// laid out flat and its point of the art. The facets of a bevel with Map Art are divided, as the
/// export writes them ([`MappedFacets`]).
pub(super) struct Layout<'a> {
    paint: &'a MeshPaint,
    /// Is the side made of the right edge of the art, and is it made of the bottom one ([`far_edges`])?
    edges: (bool, bool),
    on: Cow<'a, [Point]>,
    art: Cow<'a, [Point]>,
    triangles: Cow<'a, [[u32; 3]]>,
}

/// The picture of a paint as it lies on the flat art: the part of the art's plane it covers, its
/// pixels a point and its size in pixels.
struct Flat {
    frame: Rect,
    scale: f64,
    size: (u32, u32),
}

impl<'a> Layout<'a> {
    /// The layout of `paint` on the side that `g` unrolls: on `facets`, its facets divided under Map Art,
    /// or on its `triangles`. The side is one of `parts`, the meshes of one 3D asset.
    pub fn of((g, paint): (&'a MeshGraphics, &'a MeshPaint), triangles: &'a [[u32; 3]], facets: Option<MappedFacets>, parts: &[SolidMesh]) -> Self {
        let edges = far_edges(paint, &parts.iter().filter_map(|p| p.paint.as_ref()).collect::<Vec<_>>());
        match facets {
            Some((triangles, on, art)) => Self { paint, edges, on: on.into(), art: art.into(), triangles: triangles.into() },
            None => Self { paint, edges, on: (&g.art).into(), art: (&paint.art).into(), triangles: triangles.into() },
        }
    }

    /// The opacity of the side and its graphics together: that of the fill or stroke and the
    /// object's. The opacity of a gradient's stops is in its pixels.
    pub fn opacity(&self) -> f32 {
        self.paint.opacity * self.paint.object
    }

    /// Take from `budget` what [`Self::pixels`] takes for a picture of `w` × `h` pixels over `frame` at
    /// `scale` pixels a point: the lines of the outline a gradient follows, the pixels of the flat paint
    /// and of the side, and the steps between them. False past its limits, and when the paint has no
    /// picture; `budget` holds which of the two it was.
    pub fn take(&self, budget: &mut TextureBudget, (frame, scale): (Rect, f64), (w, h): (u32, u32)) -> bool {
        let Some(flat) = self.flat(scale, w.max(h)) else {
            budget.averaged = true;
            return false;
        };
        let pixels = u64::from(w) * u64::from(h) + u64::from(flat.size.0) * u64::from(flat.size.1);
        self.paint.traced.as_ref().is_none_or(|art| budget.trace(art, flat.scale)) && budget.lay(self.steps((frame, scale)), pixels)
    }

    /// The paint in the pixels of the side's picture, `w` × `h` pixels over `frame` at `scale` pixels a
    /// point, for which [`Self::take`] made room. `None` when the paint has no picture.
    pub fn pixels(&self, doc: &Document, renderer: &mut Renderer, (frame, scale): (Rect, f64), (w, h): (u32, u32)) -> Option<TracedPixels> {
        let flat = self.flat(scale, w.max(h))?;
        let drawn = flat_pixels(doc, renderer, self.paint, (flat.frame, flat.scale), flat.size)?;
        self.lay(&drawn, (flat.frame, flat.scale), (frame, scale), (w, h))
    }

    /// The flat paint under a side whose picture has `scale` pixels a point and is at most `most` long.
    /// `None` when the paint has no picture.
    fn flat(&self, scale: f64, most: u32) -> Option<Flat> {
        let frame = paint_frame(self.paint)?;
        let scale = (FLAT_SCALE * scale).min(f64::from(most) / frame.width().max(frame.height()));
        let fit = |side: f64| ((side * scale).ceil() as u32).clamp(1, most);
        // A wall made of the right or the bottom edge of the art takes a pixel inside the art.
        let past = |edge: bool| if edge { -1.0 / scale } else { 0.0 };
        let inward = Vec2::new(past(self.edges.0), past(self.edges.1));
        Some(Flat { frame: frame + inward, scale, size: (fit(frame.width()), fit(frame.height())) })
    }

    /// The steps of [`Self::lay`]. Counting stops past [`MAX_STEPS`].
    fn steps(&self, at: (Rect, f64)) -> u64 {
        let mut steps = self.triangles.len() as u64;
        for t in self.triangles.iter() {
            if steps > MAX_STEPS {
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
    /// that [`Self::pixels`] describes. `None` when no triangle has an area.
    fn lay(&self, drawn: &TracedPixels, (flat, flat_scale): (Rect, f64), (frame, scale): (Rect, f64), (w, h): (u32, u32)) -> Option<TracedPixels> {
        let (margin, width) = (f64::from(MARGIN), w + 2 * MARGIN);
        let count = width as usize * (h + 2 * MARGIN) as usize;
        let (across, down) = (Samples { count: w, extent: frame.width() * scale }, Samples { count: h, extent: frame.height() * scale });
        // A point on the edge of the art takes the last whole pixel inside it, and none of the paint past
        // it. The small part of a pixel added is the rounding of a side that is a whole number of them.
        let inside = |at: f64, side: f64| (at * flat_scale).clamp(0.5, (side * flat_scale + 1e-6).floor().max(1.0) - 0.5) + margin;
        let mut covered = vec![0u8; count];
        let mut shown = vec![[0u8; 4]; count];
        let mut opaque = drawn.opaque.as_ref().map(|from| (from, vec![[0u8; 4]; count]));
        for t in self.triangles.iter().filter_map(|t| self.placed(t, (frame, scale))) {
            let (top, bottom) = t.rows();
            for y in down.within(top, bottom) {
                let Some((left, right)) = t.span(down.at(y)) else { continue };
                for x in across.within(left, right) {
                    let art = t.art_at(Point::new(across.at(x), down.at(y)));
                    let at = Point::new(inside(art.x - flat.x0, flat.width()), inside(art.y - flat.y0, flat.height()));
                    let k = (y + MARGIN) as usize * width as usize + (x + MARGIN) as usize;
                    covered[k] = 255;
                    shown[k] = sample(&drawn.shown, at);
                    if let Some((from, into)) = &mut opaque {
                        into[k] = sample(from, at);
                    }
                }
            }
        }
        let nearest = nearest_covered(&covered, width as usize)?;
        let spread =
            |pixels: &[[u8; 4]]| Rendered { width, height: h + 2 * MARGIN, pixels: nearest.iter().flat_map(|k| pixels[*k as usize]).collect() };
        Some(TracedPixels { shown: spread(&shown), opaque: opaque.map(|(_, pixels)| spread(&pixels)) })
    }
}

/// Is `paint` on a wall made of the right edge of some art, and is it on one made of a bottom edge?
/// Such a wall shows one line of the art, where the art of one of `paints`, the paints of the meshes of
/// an asset, ends and that of none begins.
fn far_edges(paint: &MeshPaint, paints: &[&MeshPaint]) -> (bool, bool) {
    /// How far apart two points of one edge may lie, in points.
    const NEAR: f64 = 1e-6;
    let own = paint.art_bounds().unwrap_or_default();
    let (right, bottom) = (own.width() < NEAR, own.height() < NEAR);
    if !right && !bottom {
        return (false, false);
    }
    let same = |p: &&&MeshPaint| p.paint == paint.paint && p.fit == paint.fit && p.traced == paint.traced;
    let art: Vec<Rect> = paints.iter().filter(same).filter_map(|p| p.art_bounds()).collect();
    let holds = |(from, to): (f64, f64), (low, high): (f64, f64)| from <= low + NEAR && to >= high - NEAR;
    let beside_x = |b: &&Rect| b.width() > NEAR && holds((b.y0, b.y1), (own.y0, own.y1));
    let beside_y = |b: &&Rect| b.height() > NEAR && holds((b.x0, b.x1), (own.x0, own.x1));
    let meets = |a: f64, b: f64| (a - b).abs() < NEAR;
    let x = right && art.iter().filter(beside_x).any(|b| meets(b.x1, own.x1)) && !art.iter().filter(beside_x).any(|b| meets(b.x0, own.x0));
    let y = bottom && art.iter().filter(beside_y).any(|b| meets(b.y1, own.y1)) && !art.iter().filter(beside_y).any(|b| meets(b.y0, own.y0));
    (x, y)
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
    let (paint, area) = ground_paint((&paint.paint, paint.fit), back);
    let mut draw = |paint: Paint| {
        let node = Node::path(NodeId(0), craft_geom::shapes::rectangle(area), Appearance::basic(paint, Paint::None, 0.0));
        renderer.render_node(doc, &Arc::new(node), pw, ph, view)
    };
    let opaque = match opaque_paint(&paint) {
        (opaque, Some(_)) => Some(draw(opaque)?),
        _ => None,
    };
    Some(TracedPixels { shown: draw(paint)?, opaque })
}

/// The color of `from` at `at`, between the centers of the four pixels around it.
fn sample(from: &Rendered, at: Point) -> [u8; 4] {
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
