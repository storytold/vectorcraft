//! Effect › Video: De-Interlace and NTSC Colors.

use std::collections::BTreeMap;

use craft_geom::{Affine, Point, Rect, Vec2};

use super::{ArtBounds, PixelSpace};

/// The tallest field line De-Interlace reads across (document units): one pixel at the lowest
/// document raster resolution, 1 ppi.
pub(super) const MAX_LINE: f64 = 72.0;

/// The color of a pixel, the line its center lies in, and whether the bounds of the art hold its center.
type Sampled = ([u8; 4], f64, bool);

/// The color that a line taken out copies, the fraction of its pixel that the art covers, and whether
/// the line of pixels it comes from has its middle inside the bounds of the art.
type Source = ([u8; 4], f64, bool);

/// The bounds of the art in the document, for points in the frame that De-Interlace's lines lie in.
struct Bounds {
    /// That frame → the document.
    to_doc: Affine,
    bounds: Rect,
    /// [`ArtBounds::soft`].
    soft: bool,
    /// Half the width and height of a pixel's box in document units.
    half: Vec2,
    /// Half the sides of a pixel in document units, when they are not along the axes of the document.
    turned: Option<[Vec2; 2]>,
    /// How far outside the bounds a point on their edge can lie for its rounding error.
    slack: f64,
}

impl Bounds {
    /// The bounds `art` for pixels that `to_doc` takes into the document and `to_px` takes the frame to, with
    /// lines this tall.
    fn new(to_doc: Affine, to_px: Affine, art: ArtBounds, line: f64) -> Self {
        let [a, b, c, d, ..] = to_doc.as_coeffs();
        let half = Vec2::new(0.5 * (a.abs() + c.abs()), 0.5 * (b.abs() + d.abs()));
        let [u, v] = [Vec2::new(0.5 * a, 0.5 * b), Vec2::new(0.5 * c, 0.5 * d)];
        let slack = 1e-6 * line;
        // A pixel along the axes of the document is its box.
        let along = (u.y.abs() <= slack && v.x.abs() <= slack) || (u.x.abs() <= slack && v.y.abs() <= slack);
        let turned = Some([u, v]).filter(|_| !along && u.cross(v) != 0.0);
        Self { to_doc: to_doc * to_px, bounds: art.rect, soft: art.soft, half, turned, slack }
    }

    fn hold(&self, q: Point) -> bool {
        let (p, b) = (self.to_doc * q, self.bounds.inflate(self.slack, self.slack));
        p.x >= b.x0 && p.x <= b.x1 && p.y >= b.y0 && p.y <= b.y1
    }

    /// Whether a pixel with its center at `q` covers part of the bounds.
    fn touch(&self, q: Point) -> bool {
        let x = (self.half.x - self.slack).max(0.0);
        let y = (self.half.y - self.slack).max(0.0);
        let (p, b) = (self.to_doc * q, self.bounds.inflate(x, y));
        p.x >= b.x0 && p.x <= b.x1 && p.y >= b.y0 && p.y <= b.y1
    }

    /// The fraction of the pixel at `q` that the art covers: the share of it inside the bounds, with slack
    /// for fully covered pixels. With hard edges it is all of the pixel or none, by its center.
    fn cover(&self, q: Point) -> f64 {
        if !self.soft {
            return f64::from(u8::from(self.hold(q)));
        }
        let (p, b) = (self.to_doc * q, self.bounds);
        if let Some([u, v]) = self.turned {
            let inner = b.inflate(self.slack - self.half.x, self.slack - self.half.y);
            if p.x >= inner.x0 && p.x <= inner.x1 && p.y >= inner.y0 && p.y <= inner.y1 {
                return 1.0;
            }
            let pixel = [p - u - v, p + u - v, p + u + v, p - u + v];
            let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from);
            let inside = crate::clip::signed_area(&crate::clip::convex_intersection(&pixel, &corners)).abs();
            return (inside / (8.0 * u.cross(v).abs())).min(1.0);
        }
        let share = |low: f64, high: f64, half: f64| {
            if low <= -half + self.slack && high >= half - self.slack {
                return 1.0;
            }
            let overlap = high.min(half) - low.max(-half);
            if overlap > 0.0 { overlap / (2.0 * half) } else { 0.0 }
        };
        share(b.x0 - p.x, b.x1 - p.x, self.half.x) * share(b.y0 - p.y, b.y1 - p.y, self.half.y)
    }

    /// The point of the bounds nearest to `q`.
    fn nearest(&self, q: Point) -> Point {
        let (p, b) = (self.to_doc * q, self.bounds);
        self.to_doc.inverse() * Point::new(p.x.max(b.x0).min(b.x1), p.y.max(b.y0).min(b.y1))
    }
}

/// De-Interlace: the odd (or, with `even`, the even) fields of the image are made again from the
/// others. The fields are the lines of the document's raster grid (each [`PixelSpace::line`]
/// tall, numbered from 1 at the top of the page): a line taken out becomes a copy of the line
/// above it (the one below at the top), or with `interpolate` the average of the two.
///
/// With `object`, the pixels' own transform into the document and the bounds of the art there, the
/// picture ends at those bounds however wide the border of the raster around them is: no line is read
/// from outside them, and nothing is painted there but the soft pixels at the edge of the art. A row of
/// pixels with its middle outside the bounds is copied only when the other field line has none inside.
pub(super) fn deinterlace(
    px: &mut [[u8; 4]],
    (w, h): (usize, usize),
    space: &PixelSpace,
    object: Option<(Affine, ArtBounds)>,
    even: bool,
    interpolate: bool,
) {
    let line = space.line;
    let to_px = space.to_doc.inverse();
    if !(line.is_finite() && line > 0.0 && to_px.is_finite() && space.to_doc.is_finite()) {
        return;
    }
    let src = px.to_vec();
    // The line a pixel center at `y` lies in. One on the edge of two lines lies in the lower one,
    // whatever its rounding error.
    let line_at = |y: f64| (y / line + 1e-6).floor();
    let object = object.map(|(to_doc, art)| Bounds::new(to_doc, to_px, art, line));
    let held = |q: Point| object.as_ref().is_none_or(|o| o.hold(q));
    let cover = |q: Point| object.as_ref().map_or(1.0, |o| o.cover(q));
    let middle = |k: f64| (k + 0.5) * line;
    // Whether the bounds hold the height `y` at the place along the lines nearest to `q`.
    let holds_row = |q: Point, y: f64| object.as_ref().is_none_or(|o| o.hold(Point::new(o.nearest(q).x, y)));
    // Whether line `k` holds anything for `q`. One that the bounds cut off before its middle does not,
    // whatever the size of the pixels.
    let eligible = |q: Point, k| holds_row(q, middle(k));
    let at = |q: Point| -> Option<(Sampled, Point)> {
        let p = to_px * q;
        if !(p.x >= 0.0 && p.y >= 0.0 && p.x < w as f64 && p.y < h as f64) {
            return None;
        }
        let center = space.to_doc * Point::new(p.x.floor() + 0.5, p.y.floor() + 0.5);
        if object.as_ref().is_some_and(|o| !o.touch(center)) {
            return None;
        }
        let color = *src.get(p.y as usize * w + p.x as usize)?;
        Some(((color, line_at(center.y), held(center)), center))
    };
    // Prefer centers inside the art at the requested column. Check nearby columns when the line
    // misses that column's pixel center. A pixel taller than a line can stand in for a skipped line.
    let skips = space.px > line * (1.0 + 1e-9);
    let sample = |q: Point, k: f64| {
        if !eligible(q, k) {
            return None;
        }
        let first = at(q);
        let on_line = |&((_, line, _), _): &(Sampled, Point)| line == k;
        let held_on_line = |&((_, line, held), _): &(Sampled, Point)| line == k && held;
        // Compute coverage only for the selected source pixel.
        let with_cover = |((color, _, _), center): (Sampled, Point)| -> Source { (color, cover(center), holds_row(center, center.y)) };
        if let Some(pixel) = first.filter(held_on_line) {
            return Some(with_cover(pixel));
        }
        let middle = middle(k);
        let centered = at(Point::new(q.x, middle));
        let beside = 0.5 * space.px;
        centered
            .filter(held_on_line)
            .or_else(|| first.filter(on_line))
            .or_else(|| centered.filter(on_line))
            .or_else(|| [-beside, beside].into_iter().filter_map(|dx| at(Point::new(q.x + dx, middle))).find(on_line))
            .or_else(|| first.filter(|_| skips))
            .map(with_cover)
    };
    let average = |above: Option<[u8; 4]>, below: Option<[u8; 4]>| match (interpolate, above, below) {
        (true, Some(a), Some(b)) => Some([0, 1, 2, 3].map(|c| (u16::from(a[c]) + u16::from(b[c])).div_ceil(2) as u8)),
        (_, a, b) => a.or(b),
    };
    // `v` covering no more of its pixel than `alpha`, so the soft pixels at the edge of the art stay.
    let covering = |v: [u8; 4], alpha: u8| {
        let (from, to) = (u16::from(v[3]), u16::from(alpha));
        if from > to { v.map(|c| ((u16::from(c) * to + from / 2) / from) as u8) } else { v }
    };
    // The middle of pixel `i` in the document, and the line it lies in.
    let place = |i: usize| {
        let q = space.to_doc * Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
        (q, line_at(q.y))
    };
    // The pixels near a corner of the picture: the lines beside theirs lie in it only to their side,
    // if at all.
    let mut corners = Vec::new();
    for (i, out) in px.iter_mut().enumerate().take(w.saturating_mul(h)) {
        let (q, k) = place(i);
        // Line k + 1: odd lines have an even k.
        if !k.is_finite() || ((k as i64).rem_euclid(2) == 1) != even {
            continue;
        }
        // Sample a soft edge in its own column and cap its coverage. Empty pixels outside stay empty.
        if out[3] == 0 && !held(q) {
            continue;
        }
        let target_cover = cover(q);
        let cap_sample = |(v, source_cover, _): Source| {
            if source_cover <= 0.0 {
                return v;
            }
            let share = target_cover / source_cover;
            let v = if share > 1.0 + 1e-9 { grown(v, share.min(MOST_GROWTH)) } else { v };
            if target_cover >= 1.0 {
                return v;
            }
            let cap = (f64::from(v[3]) * share.min(1.0)).round() as u8;
            covering(v, out[3].max(cap))
        };
        let above = sample(Point::new(q.x, q.y - line), k - 1.0);
        let below = sample(Point::new(q.x, q.y + line), k + 1.0);
        let (above, below) = inner_sources(above, below);
        if let Some(v) = average(above.map(cap_sample), below.map(cap_sample)) {
            *out = v;
        } else if out[3] > 0 {
            // Nothing is painted where the picture is empty.
            corners.push(i);
        }
    }
    if corners.is_empty() {
        return;
    }
    // The lines above and below the corners' pixels, by number and whether they are the ones above.
    let first = place(0).0.x;
    let mut kept: BTreeMap<(i64, bool), KeptLine> = BTreeMap::new();
    for i in &corners {
        let k = place(*i).1 as i64;
        for key in [(k.saturating_sub(1), true), (k.saturating_add(1), false)] {
            kept.entry(key).or_insert_with(|| KeptLine::new(space.px, first));
        }
    }
    for (i, color) in src.iter().enumerate().take(w.saturating_mul(h)).filter(|(_, v)| v[3] > 0) {
        let (at, k) = place(i);
        if !eligible(at, k) {
            continue;
        }
        for above in [true, false] {
            if let Some(line) = kept.get_mut(&(k as i64, above)) {
                line.add(Covered { across: if above { -at.y } else { at.y }, at, color: *color });
            }
        }
    }
    for i in corners {
        let (q, k) = place(i);
        let Some(out) = px.get_mut(i) else { continue };
        // At most two lines away ([`PixelFx::reach`](super::PixelFx::reach)).
        let nearest = |key| kept.get(&key).and_then(|l| l.nearest(q, out[3], 2.0 * line));
        let (above, below) = (nearest(((k as i64).saturating_sub(1), true)), nearest(((k as i64).saturating_add(1), false)));
        if let Some(v) = average(above, below) {
            *out = covering(v, out[3]);
        }
    }
}

/// The sources of a line, without one from outside the bounds of the art when the other is from inside.
fn inner_sources(above: Option<Source>, below: Option<Source>) -> (Option<Source>, Option<Source>) {
    let inside = |s: &Source| s.2;
    if above.as_ref().is_some_and(inside) == below.as_ref().is_some_and(inside) {
        return (above, below);
    }
    (above.filter(inside), below.filter(inside))
}

/// The most that [`grown`] raises a coverage. The bounds of art at least a pixel wide and tall hold a
/// quarter or more of each pixel whose center is in them; they can hold any share of the others.
const MOST_GROWTH: f64 = 4.0;

/// The premultiplied color `v` covering `share` (1 or more) times as much of its pixel, up to all of it.
fn grown(v: [u8; 4], share: f64) -> [u8; 4] {
    let share = share.min(255.0 / f64::from(v[3].max(1)));
    v.map(|c| (f64::from(c) * share).round() as u8)
}

/// A pixel of a [`KeptLine`] that holds paint.
pub(super) struct Covered {
    /// Where it lies across the line, less the nearer it is to the line that is made again.
    pub(super) across: f64,
    pub(super) at: Point,
    pub(super) color: [u8; 4],
}

/// The painted pixels of one line of the picture, in steps along it, each as wide as a pixel. In each
/// step, those that cover no more than one nearer to the line that is made again are left out, and the
/// others are in order across the line.
pub(super) struct KeptLine {
    px: f64,
    /// The middle of the picture's first pixel, in the middle of a step.
    first: f64,
    pub(super) steps: BTreeMap<i64, Vec<Covered>>,
    /// The most that any of them covers.
    most: u8,
    /// `across` and the height of the one nearest to the line that is made again.
    near: Option<(f64, f64)>,
}

impl KeptLine {
    pub(super) fn new(px: f64, first: f64) -> Self {
        Self { px, first, steps: BTreeMap::new(), most: 0, near: None }
    }

    fn step_at(&self, q: Point) -> i64 {
        ((q.x - self.first) / self.px).round() as i64
    }

    pub(super) fn add(&mut self, p: Covered) {
        self.most = self.most.max(p.color[3]);
        if self.near.is_none_or(|(across, _)| p.across < across) {
            self.near = Some((p.across, p.at.y));
        }
        let kept = self.steps.entry(self.step_at(p.at)).or_default();
        // Those farther across cover more.
        let nearer = kept.partition_point(|k| k.across <= p.across);
        if nearer.checked_sub(1).and_then(|i| kept.get(i)).is_some_and(|k| k.color[3] >= p.color[3]) {
            return;
        }
        let fuller = kept.partition_point(|k| k.across < p.across || k.color[3] <= p.color[3]);
        let from = kept.partition_point(|k| k.across < p.across);
        drop(kept.splice(from..fuller, [p]));
    }

    /// The color of the pixel nearest to `q` that covers at least `alpha` and lies at most `reach`
    /// away.
    pub(super) fn nearest(&self, q: Point, alpha: u8, reach: f64) -> Option<[u8; 4]> {
        // Every pixel of the line lies at least this far across the lines from `q`.
        let gap = (q.y - self.near?.1).abs();
        if self.most < alpha || gap > reach {
            return None;
        }
        let from = self.step_at(q);
        let (mut least, mut color) = (reach, None);
        // Whether pixels farther along can still be nearer.
        let mut look = |(step, pixels): (&i64, &Vec<Covered>)| {
            if let Some(p) = pixels.get(pixels.partition_point(|p| p.color[3] < alpha)) {
                let d = p.at.distance(q);
                if d <= least {
                    (least, color) = (d, Some(p.color));
                }
            }
            let along = (*step as f64 - from as f64).abs() * self.px;
            along <= (least * least - gap * gap).max(0.0).sqrt() + self.px
        };
        // Each side ends at the first step too far away, which `all` stops at.
        let _ = self.steps.range(from..).all(&mut look);
        let _ = self.steps.range(..from).rev().all(&mut look);
        color
    }
}

/// The largest I and Q (the two axes of a color's chroma in YIQ) that NTSC Colors leaves alone: a
/// color past the ellipse they span is too saturated for a television's signal.
const CHROMA: [f32; 2] = [0.4434, 0.5004];

/// NTSC Colors: a color too saturated for a television's composite signal (its chroma in YIQ past
/// [`CHROMA`]) is darkened, keeping its hue, until its chroma fits: pure red turns to 181, pure
/// green to 210. Yellow, blue and all less saturated colors stay as they are.
pub(super) fn ntsc(px: &mut [[u8; 4]]) {
    for p in px.iter_mut().filter(|p| p[3] > 0) {
        // Straight color (the pixels are premultiplied).
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| (f32::from(v) / f32::from(p[3])).min(1.0));
        let (i, q) = (0.596 * r - 0.274 * g - 0.322 * b, 0.211 * r - 0.523 * g + 0.312 * b);
        let chroma = (i / CHROMA[0]).hypot(q / CHROMA[1]);
        if chroma > 1.0 {
            let [r, g, b] = [p[0], p[1], p[2]].map(|v| (f32::from(v) / chroma).round() as u8);
            *p = [r, g, b, p[3]];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The edge of soft art at 0.25 cuts a corner off a unit pixel with its center at 0. At 45 degrees that
    /// corner is a right triangle as tall as the corner reaches past the edge, with that height squared as its
    /// area. An edge that only the box of a turned pixel reaches covers nothing of it.
    #[test]
    fn a_turned_pixel_is_covered_by_the_share_of_its_own_area() {
        let corner = std::f64::consts::FRAC_1_SQRT_2;
        let right = |x: f64| Rect::new(-10.0, -10.0, x, 10.0);
        let cases = [
            ("turned", 45.0, right(0.25), 1.0 - (corner - 0.25).powi(2)),
            ("turned, past its middle", 45.0, right(-0.25), (corner - 0.25).powi(2)),
            ("turned, inside", 45.0, right(1.0), 1.0),
            ("turned, outside", 45.0, right(-1.0), 0.0),
            ("turned, at the corner of the art", 45.0, Rect::new(-10.0, -10.0, -0.4, -0.4), 0.0),
            ("upright", 0.0, right(0.25), 0.75),
            ("a quarter turn", 90.0, right(0.25), 0.75),
        ];
        for (what, angle, rect, want) in cases {
            let bounds = Bounds::new(Affine::rotate(f64::to_radians(angle)), Affine::IDENTITY, ArtBounds { rect, soft: true }, 1.0);
            let got = bounds.cover(Point::ZERO);
            assert!((got - want).abs() < 1e-9, "{what}: {got}, want {want}");
        }
    }
}
