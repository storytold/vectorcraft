//! Effect › Video: De-Interlace and NTSC Colors.

use std::collections::BTreeMap;

use craft_geom::Point;

use super::PixelSpace;

/// The tallest field line De-Interlace reads across (document units): one pixel at the lowest
/// document raster resolution, 1 ppi.
pub(super) const MAX_LINE: f64 = 72.0;

/// De-Interlace: the odd (or, with `even`, the even) fields of the image are made again from the
/// others. The fields are the lines of the document's raster grid (each [`PixelSpace::line`]
/// tall, numbered from 1 at the top of the page): a line taken out becomes a copy of the line
/// above it (the one below at the top), or with `interpolate` the average of the two.
pub(super) fn deinterlace(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, even: bool, interpolate: bool) {
    let line = space.line;
    let to_px = space.to_doc.inverse();
    if !(line.is_finite() && line > 0.0 && to_px.is_finite() && space.to_doc.is_finite()) {
        return;
    }
    let src = px.to_vec();
    // The line a pixel centre at `y` lies in. One on the edge of two lines lies in the lower one,
    // whatever its rounding error.
    let line_at = |y: f64| (y / line + 1e-6).floor();
    // The pixel holding document point `q`, and the line its centre lies in.
    let at = |q: Point| {
        let p = to_px * q;
        if !(p.x >= 0.0 && p.y >= 0.0 && p.x < w as f64 && p.y < h as f64) {
            return None;
        }
        let centre = space.to_doc * Point::new(p.x.floor() + 0.5, p.y.floor() + 0.5);
        Some((*src.get(p.y as usize * w + p.x as usize)?, line_at(centre.y)))
    };
    // What line `k` holds at `q`. On turned lines the pixel at `q` can have its centre in the next
    // line, or `q` can lie outside the picture, so the pixels at the middle of line `k` are tried
    // after it. Pixels taller than a line skip lines, so the pixel at `q` stands for a line with no
    // pixel centre in it.
    let skips = space.px > line * (1.0 + 1e-9);
    let sample = |q: Point, k: f64| {
        let middle = (k + 0.5) * line;
        let beside = 0.5 * space.px;
        let first = at(q);
        let others = [0.0, -beside, beside].into_iter().filter_map(|dx| at(Point::new(q.x + dx, middle)));
        first.into_iter().chain(others).find(|(_, held)| *held == k).or(first.filter(|_| skips)).map(|(v, _)| v)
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
        let (above, below) = (sample(Point::new(q.x, q.y - line), k - 1.0), sample(Point::new(q.x, q.y + line), k + 1.0));
        if let Some(v) = average(above, below) {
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
