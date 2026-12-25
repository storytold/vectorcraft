//! Stylize › Glowing Edges.

use super::paper::{Tone, tones};
use super::pixelate::Place;
use super::texture::premultiply;
use super::{PixelSpace, dilate_plane};

/// How far (points) from a pixel the content lies that decides Glowing Edges' color there: half of
/// the line `width` and half of the square `smoothness` across. A line whose half isn't a whole
/// number of pixels reads one pixel more, and the tones it reads come from a few pixels around them
/// ([`super::PixelFx::pixels_around`]).
pub(super) fn glow_reach(width: f64, smoothness: f64) -> f64 {
    0.5 * (width.max(0.0) + smoothness.max(0.0))
}

/// Glowing Edges: each color channel of the object, on white paper ([`tones`]), is smoothed by the
/// median of a square `smoothness` points across. It then glows as brightly as it changes within
/// half of `width` points, `brightness` / 2 times as much, on black. The object keeps its coverage.
pub(super) fn glow(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, width: f64, brightness: f64, smoothness: f64) {
    if w == 0 || h == 0 || w.checked_mul(h) != Some(px.len()) || !(width.is_finite() && brightness.is_finite() && smoothness.is_finite()) {
        return;
    }
    let Some(place) = Place::new(space, w, h) else { return };
    let tones = tones(px, w, space, &place);
    // The square's side in pixels is the odd number nearest to Smoothness.
    let radius = (0.5 * (smoothness.max(0.0) / place.px - 1.0)).round().max(0.0) as usize;
    let half_width = 0.5 * width.max(0.0) / place.px;
    let gain = 0.5 * brightness.max(0.0) as f32;
    let mut glow: [Vec<f32>; 3] = Default::default();
    for (channel, out) in glow.iter_mut().enumerate() {
        let smoothed = median(&tones, channel, w, h, radius);
        // The largest value plus the largest complement within the line's reach is 1 more than the
        // range of the values there. Pixels off the paper count towards neither.
        let largest = |value: fn(f32) -> f32| {
            let mut plane: Vec<f32> =
                smoothed.iter().zip(&tones).map(|(v, t)| if t.is_some() { value(f32::from(*v) / 255.0) } else { 0.0 }).collect();
            dilate_plane(&mut plane, w, h, half_width);
            plane
        };
        *out = largest(|v| v);
        for (light, dark) in out.iter_mut().zip(largest(|v| 1.0 - v)) {
            *light = gain * (*light + dark - 1.0);
        }
    }
    let [red, green, blue] = &glow;
    for (p, ((r, g), b)) in px.iter_mut().zip(red.iter().zip(green).zip(blue)) {
        *p = premultiply([*r, *g, *b], f32::from(p[3]) / 255.0);
    }
}

/// Coarse buckets of the median's histograms, and levels in each.
const BUCKETS: usize = 16;

/// The median of channel `channel` of the `tones` in the square within `radius` pixels of each
/// pixel (0 for a pixel without a tone). Its cost doesn't grow with the radius: each column keeps a
/// histogram of its part of the window, the window's coarse histogram slides over the columns', and
/// only the fine buckets a median falls in are brought up to date.
fn median(tones: &[Tone], channel: usize, w: usize, h: usize, radius: usize) -> Vec<u8> {
    // A column's count fits 16 bits.
    let radius = radius.min(w.max(h)).min(usize::from(u16::MAX) / 2);
    let value = |t: &Tone| t.and_then(|c| c.get(channel).copied());
    if radius == 0 {
        return tones.iter().map(|t| value(t).unwrap_or(0)).collect();
    }
    let mut coarse = vec![[0u16; BUCKETS]; w];
    let mut fine = vec![[[0u16; BUCKETS]; BUCKETS]; w];
    let mut out = vec![0; tones.len()];
    // The rows in the columns' histograms: from the first, up to and without the second.
    let mut rows = (0, 0);
    for (y, (line, row)) in out.chunks_exact_mut(w).zip(tones.chunks_exact(w)).enumerate() {
        while rows.1 < h.min(y + radius + 1) {
            count(tones, rows.1, w, &value, &mut coarse, &mut fine, |n| *n = n.saturating_add(1));
            rows.1 += 1;
        }
        while rows.0 < y.saturating_sub(radius) {
            count(tones, rows.0, w, &value, &mut coarse, &mut fine, |n| *n = n.saturating_sub(1));
            rows.0 += 1;
        }
        let mut window = Slide::default();
        // Each fine bucket is as of the columns its own slide holds.
        let mut parts: [Slide; BUCKETS] = Default::default();
        for (x, (m, tone)) in line.iter_mut().zip(row).enumerate() {
            let columns = (x.saturating_sub(radius), w.min(x + radius + 1));
            window.to(columns, |c| coarse.get(c));
            if tone.is_none() {
                continue;
            }
            // The rank of the median, the lower of the two of an even count.
            let mut rank = window.counts.iter().sum::<u32>().div_ceil(2);
            let bucket = place_of(&window.counts, &mut rank);
            if let Some(part) = parts.get_mut(bucket) {
                part.to(columns, |c| fine.get(c).and_then(|f| f.get(bucket)));
                *m = (bucket * BUCKETS + place_of(&part.counts, &mut rank)) as u8;
            }
        }
    }
    out
}

/// Take row `y` into or out of the columns' histograms: `change` alters each count.
fn count(
    tones: &[Tone],
    y: usize,
    w: usize,
    value: &impl Fn(&Tone) -> Option<u8>,
    coarse: &mut [[u16; BUCKETS]],
    fine: &mut [[[u16; BUCKETS]; BUCKETS]],
    change: impl Fn(&mut u16),
) {
    for ((t, coarse), fine) in tones.iter().skip(y * w).zip(coarse).zip(fine) {
        if let Some(v) = value(t) {
            let (bucket, level) = (usize::from(v) / BUCKETS, usize::from(v) % BUCKETS);
            change(&mut coarse[bucket]);
            change(&mut fine[bucket][level]);
        }
    }
}

/// The first of `counts` that `rank` (from 1) falls in, taking the ones before it off `rank`.
fn place_of(counts: &[u32; BUCKETS], rank: &mut u32) -> usize {
    for (i, n) in counts.iter().enumerate() {
        if *rank <= *n {
            return i;
        }
        *rank -= n;
    }
    BUCKETS - 1
}

/// Counts summed over a run of columns that moves right.
#[derive(Clone, Copy, Default)]
struct Slide {
    counts: [u32; BUCKETS],
    /// The columns summed: from the first, up to and without the second.
    columns: (usize, usize),
}

impl Slide {
    /// Move to `columns`, reading a column's counts with `of`.
    fn to<'a>(&mut self, columns: (usize, usize), of: impl Fn(usize) -> Option<&'a [u16; BUCKETS]>) {
        // Start again when the two runs share no column.
        if columns.0 >= self.columns.1 {
            *self = Self { counts: [0; BUCKETS], columns: (columns.0, columns.0) };
        }
        for c in (self.columns.1..columns.1).filter_map(&of) {
            for (n, m) in self.counts.iter_mut().zip(c) {
                *n += u32::from(*m);
            }
        }
        for c in (self.columns.0..columns.0).filter_map(&of) {
            for (n, m) in self.counts.iter_mut().zip(c) {
                *n -= u32::from(*m);
            }
        }
        self.columns = columns;
    }
}

/// The Sobel gradient's length over a `w` × `h` plane of values (zero beyond its edges): 8 × the
/// slope per pixel on a ramp, 4 × the step at a sharp edge. Empty when the sizes don't match.
pub(super) fn sobel(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    if w == 0 || w.checked_mul(h) != Some(v.len()) {
        return Vec::new();
    }
    let at = |x: usize, dx: isize, y: usize, dy: isize| -> f32 {
        match (x.checked_add_signed(dx), y.checked_add_signed(dy)) {
            (Some(x), Some(y)) if x < w && y < h => v.get(y * w + x).copied().unwrap_or(0.0),
            _ => 0.0,
        }
    };
    (0..v.len())
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let gx = at(x, 1, y, -1) - at(x, -1, y, -1) + 2.0 * (at(x, 1, y, 0) - at(x, -1, y, 0)) + at(x, 1, y, 1) - at(x, -1, y, 1);
            let gy = at(x, -1, y, 1) - at(x, -1, y, -1) + 2.0 * (at(x, 0, y, 1) - at(x, 0, y, -1)) + at(x, 1, y, 1) - at(x, 1, y, -1);
            gx.hypot(gy)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sliding_median_matches_a_sort_of_each_window() {
        let (w, h) = (23usize, 17usize);
        // Scattered values over all the coarse buckets, with gaps.
        let tones: Vec<Tone> = (0..w * h).map(|i| (i % 7 != 3).then_some([((i * 7919) % 251) as u8, 0, 0])).collect();
        for radius in [0usize, 1, 2, 6, 40] {
            let got = median(&tones, 0, w, h, radius);
            for (i, tone) in tones.iter().enumerate() {
                let (x, y) = (i % w, i / w);
                let mut window: Vec<u8> = (y.saturating_sub(radius)..h.min(y + radius + 1))
                    .flat_map(|j| (x.saturating_sub(radius)..w.min(x + radius + 1)).map(move |i| (i, j)))
                    .filter_map(|(i, j)| tones[j * w + i].map(|c| c[0]))
                    .collect();
                window.sort_unstable();
                let want = if tone.is_some() { window[(window.len() - 1) / 2] } else { 0 };
                assert_eq!(got[i], want, "radius {radius} at {x}, {y}");
            }
        }
    }
}
