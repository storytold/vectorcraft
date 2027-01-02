//! Blur › Radial Blur and Smart Blur (Normal, Edge Only and Overlay Edge).

use std::ops::Range;

use craft_geom::{Affine, Point, Rect, Vec2};

use super::pixelate::{Place, cell, rand};
use super::{PixelSpace, Px16, add, mean, pick, sub, to8, to16};

/// Zoom's total spread, in log scale: `amount` 100 scales the content between 1/√2 and √2.
pub(super) fn zoom_extent(amount: f64) -> f64 {
    (1.0 + amount / 100.0).ln()
}

/// How far Radial Blur's Blur Center `center` (0..1 across and down `bounds`) lies from the
/// farthest corner of `bounds`, and from its nearest side.
pub(super) fn center_reach(bounds: Rect, center: [f64; 2]) -> (f64, f64) {
    // The share of the width (height) on the far side of the center, doubled: 1 at the middle.
    let far = |f: f64| 1.0 + (2.0 * f - 1.0).abs();
    let (w, h) = (bounds.width(), bounds.height());
    let near = ((2.0 - far(center[0])) * w).min((2.0 - far(center[1])) * h);
    (0.5 * (far(center[0]) * w).hypot(far(center[1]) * h), 0.5 * near)
}

/// Where Radial Blur's Blur Center `center` (0..1 across and down the object's bounds) lies in the
/// document: the object's centre at (0.5, 0.5).
pub(super) fn blur_center(space: &PixelSpace, center: [f64; 2]) -> Point {
    let shift = Vec2::new((center[0] - 0.5) * space.size.x, (center[1] - 0.5) * space.size.y);
    if shift.x.is_finite() && shift.y.is_finite() { space.center + shift } else { space.center }
}

/// The seed of Radial Blur's grain.
const SALT_RADIAL: u64 = 160;

/// How many samples Radial Blur averages at `passes` (its quality): 4 for Draft (4), 16 for Good (6)
/// and 32 for Best (8).
fn radial_samples(passes: u32) -> u32 {
    match passes {
        0..=4 => 4,
        5..=6 => 16,
        _ => 32,
    }
}

/// Radial Blur: the average of the content turned (spin) or scaled (zoom) about the Blur Center
/// (`center`, [`blur_center`]) over evenly spaced steps spanning `amount`, [`radial_samples`] of
/// them. The steps start at a random place in each square point of the object (each pixel when
/// pixels are larger), so that few samples give a fine grain instead of repeated outlines.
#[allow(clippy::too_many_arguments)] // the effect's four options
pub(super) fn radial(data: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, amount: f64, zoom: bool, passes: u32, center: [f64; 2]) {
    let Some(place) = Place::new(space, w, h) else { return };
    // Relative to the object's center, as `place` is.
    let c = blur_center(space, center) - space.center;
    let total = if zoom { zoom_extent(amount) } else { amount.to_radians() };
    if !total.is_finite() {
        return;
    }
    let n = radial_samples(passes);
    let turn = |d: f64| if zoom { Affine::scale(d.exp()) } else { Affine::rotate(d) };
    let step = turn(total / f64::from(n));
    // From the way to a sample from the Blur Center to its pixel.
    let to_px = place.to_px * Affine::translate(c);
    let grain = place.px.max(1.0);
    let src = data.to_vec();
    let mut last = None;
    place.each(data, |x, y, out| {
        let q = place.at(x, y);
        let (Some(i), Some(j)) = (cell(q.x / grain), cell(q.y / grain)) else { return };
        let first = match last {
            Some((at, first)) if at == (i, j) => first,
            _ => turn(total * (rand(SALT_RADIAL, i, j, 0) / f64::from(n) - 0.5)),
        };
        last = Some(((i, j), first));
        let mut way = first * (q - c);
        let mut sum = [0.0f32; 4];
        for _ in 0..n {
            let s = to_px * way;
            for (sum, v) in sum.iter_mut().zip(bilinear(&src, w, h, s.x - 0.5, s.y - 0.5)) {
                *sum += v;
            }
            way = step * way;
        }
        *out = sum.map(|v| (v / n as f32).round() as u8);
    });
}

/// `src` (`w` × `h`) read between its pixels at (`x`, `y`), whose centers lie at whole numbers;
/// transparent outside it.
fn bilinear(src: &[[u8; 4]], w: usize, h: usize, x: f64, y: f64) -> [f32; 4] {
    if !(x > -1.0 && y > -1.0 && x < w as f64 && y < h as f64) {
        return [0.0; 4];
    }
    // Counted from a pixel before the raster, so that the numbers are not negative.
    let (i, j) = ((x + 1.0) as usize, (y + 1.0) as usize);
    let (fx, fy) = ((x + 1.0 - i as f64) as f32, (y + 1.0 - j as f64) as f32);
    let two = |j: usize| -> [[u8; 4]; 2] {
        if !(1..=h).contains(&j) {
            return [[0; 4]; 2];
        }
        let row = (j - 1) * w;
        if (1..w).contains(&i) {
            // Both pixels lie inside.
            return src.get(row + i - 1..).and_then(<[_]>::first_chunk).copied().unwrap_or([[0; 4]; 2]);
        }
        let at = |i: usize| if (1..=w).contains(&i) { src.get(row + i - 1).copied().unwrap_or([0; 4]) } else { [0; 4] };
        [at(i), at(i + 1)]
    };
    let ([a, b], [c, d]) = (two(j), two(j + 1));
    let mix = |a: u8, b: u8| f32::from(a) + (f32::from(b) - f32::from(a)) * fx;
    std::array::from_fn(|k| {
        let (top, bottom) = (mix(a[k], b[k]), mix(c[k], d[k]));
        top + (bottom - top) * fy
    })
}

/// The largest radius (pixels) Smart Blur looks over: farther neighbours are as good as gone.
const MAX_SMART: f64 = 4096.0;

/// Smart Blur's modes, in its Mode menu's order: (label, parameter value).
pub const SMART_BLUR_MODES: [(&str, &str); 3] = [("Normal", "normal"), ("Edge Only", "edgeOnly"), ("Overlay Edge", "overlayEdge")];

/// What Smart Blur draws ([`SMART_BLUR_MODES`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartBlurMode {
    /// The object blurred.
    Normal,
    /// The edges in white on black.
    EdgeOnly,
    /// The edges in white over the object blurred.
    OverlayEdge,
}

impl SmartBlurMode {
    const ALL: [SmartBlurMode; 3] = [SmartBlurMode::Normal, SmartBlurMode::EdgeOnly, SmartBlurMode::OverlayEdge];

    /// The mode of `value` (a [`SMART_BLUR_MODES`] value, any case); Normal otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&SMART_BLUR_MODES, &Self::ALL, value, SmartBlurMode::Normal)
    }
}

/// Smart Blur's `threshold` (8-bit levels) in the levels of [`Px16`].
fn levels(threshold: f64) -> i32 {
    (threshold.clamp(0.0, 255.0) * 257.0) as i32
}

/// Do all of `a`'s channels lie within `t` levels of `b`'s?
fn close(a: &Px16, b: &Px16, t: i32) -> bool {
    a.iter().zip(b).all(|(a, b)| (*a as i32 - *b as i32).abs() <= t)
}

/// The offsets Smart Blur's edge modes look at around a pixel out to about `r` pixels (up to round(`r`)),
/// with the radius of the box blur of the copy they are read from (0: the pixels themselves):
/// every pixel of the square of side 2 · round(`r`) + 1, or `samples` × `samples` points spread
/// over the square once it is wider than `samples` pixels, read from a copy box-blurred over the
/// gaps between them. The callers keep the offsets inside their disc.
fn smart_grid(r: f64, samples: u32) -> (Vec<Vec2>, usize) {
    let n = samples.clamp(3, 15) as f64;
    let k = r.round();
    if 2.0 * k < n {
        let k = k as i32;
        ((-k..=k).flat_map(|dy| (-k..=k).map(move |dx| Vec2::new(dx as f64, dy as f64))).collect(), 0)
    } else {
        let gap = 2.0 * r / (n - 1.0);
        let grid = (0..n as i32).map(|i| -r + gap * i as f64);
        (grid.clone().flat_map(|dy| grid.clone().map(move |dx| Vec2::new(dx.round(), dy.round()))).collect(), (gap / 2.0).floor() as usize)
    }
}

/// How far from a pixel Smart Blur's edge modes ([`smart_edges`]) read, in the units of `radius`:
/// `radius`, and the box blur of the copy that a wide radius's offsets are read from ([`smart_grid`]).
pub(super) fn edge_reach(radius: f64, samples: u32) -> f64 {
    radius + radius / (samples.clamp(3, 15) as f64 - 1.0)
}

/// The box-blurred copy of a raster that the offsets of [`smart_grid`] are read from, with the
/// pixels on each side of the raster that the blur spreads into. It is made a row at a time from the
/// top, and only in the columns that are read, so that it holds one row however wide the blur is.
struct SmartCopy<'a> {
    /// The raster: rows of `w` pixels, `h` of them.
    src: &'a [Px16],
    w: usize,
    h: usize,
    /// The radius of the blur, and how far the copy goes past each side of the raster.
    r: usize,
    /// The columns that are read, counted from `r` pixels before the raster: in order and apart.
    spans: Vec<Range<usize>>,
    /// For each column, the sum over the rows in reach of the raster's rows blurred along themselves.
    sums: Vec<[u64; 4]>,
    /// A row of the raster blurred along itself, and then the copy's row.
    line: Vec<Px16>,
    /// The first row of the copy that `sums` has not reached.
    next: isize,
}

impl<'a> SmartCopy<'a> {
    /// The copy of `src` (`w` × `h`) blurred with radius `r`, read at `offsets` from its pixels.
    fn new(src: &'a [Px16], w: usize, h: usize, r: usize, offsets: &[(isize, isize)]) -> Self {
        let wide = w + 2 * r;
        let mut starts: Vec<isize> = offsets.iter().map(|(dx, _)| dx + r as isize).collect();
        starts.sort_unstable();
        starts.dedup();
        let inside = |x: isize| x.clamp(0, wide as isize) as usize;
        let mut spans: Vec<Range<usize>> = Vec::new();
        for span in starts.into_iter().map(|x| inside(x)..inside(x + w as isize)).filter(|span| !span.is_empty()) {
            match spans.last_mut() {
                Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
                _ => spans.push(span),
            }
        }
        Self { src, w, h, r, spans, sums: vec![[0; 4]; wide], line: vec![[0; 4]; wide], next: -(r as isize) }
    }

    /// Row `y` of the copy (from -`r`, and no row before the last one asked for), whose first pixel
    /// lies `r` pixels before the raster. Only the columns of `spans` hold it.
    fn row(&mut self, y: isize) -> &[Px16] {
        let r = self.r as isize;
        while self.next <= y {
            // The row that comes into reach, and the one that leaves it.
            self.change(self.next + r, add);
            self.change(self.next - r - 1, sub);
            self.next += 1;
        }
        let n = 2 * self.r as u64 + 1;
        for span in &self.spans {
            for (o, sum) in self.line.iter_mut().zip(&self.sums).take(span.end).skip(span.start) {
                *o = mean(sum, n);
            }
        }
        &self.line
    }

    /// Adds row `y` of the raster, blurred along itself, to the sums or takes it away (`change`);
    /// nothing for a row outside the raster.
    fn change(&mut self, y: isize, change: fn(&mut [u64; 4], &Px16)) {
        let Some(y) = usize::try_from(y).ok().filter(|y| *y < self.h) else { return };
        let Some(row) = self.src.get(y * self.w..(y + 1) * self.w) else { return };
        let n = 2 * self.r + 1;
        for span in &self.spans {
            // The pixels in reach of the one before the span. Those in reach of column `x` end at
            // the raster's pixel `x`, as the columns start `r` pixels before the raster.
            let mut acc = [0u64; 4];
            row.iter().take(span.start).skip(span.start.saturating_sub(n)).for_each(|p| add(&mut acc, p));
            let columns = self.line.iter_mut().zip(&mut self.sums).enumerate();
            for (x, (o, sum)) in columns.take(span.end).skip(span.start) {
                if let Some(p) = row.get(x) {
                    add(&mut acc, p);
                }
                if let Some(p) = x.checked_sub(n).and_then(|i| row.get(i)) {
                    sub(&mut acc, p);
                }
                *o = mean(&acc, n as u64);
                change(sum, o);
            }
        }
    }
}

/// Is a pixel `c` on an edge beside `n`: does a channel of `n` lie more than `t` levels from its own,
/// and do `c`'s channels add up to at least `n`'s?
fn on_edge(c: &Px16, n: &Px16, t: i32) -> bool {
    let sum = |p: &Px16| p.iter().map(|v| u32::from(*v)).sum::<u32>();
    !close(n, c, t) && sum(c) >= sum(n)
}

/// Marks in `edge` the pixels of `src` (`w` × `h`) on an edge ([`on_edge`]) beside a pixel at one of
/// `offsets` in the copy blurred with radius `r` ([`SmartCopy`]).
fn mark_copy_edges(src: &[Px16], (w, h): (usize, usize), r: usize, offsets: &[(isize, isize)], t: i32, edge: &mut [bool]) {
    let mut copy = SmartCopy::new(src, w, h, r, offsets);
    // The rows with a pixel that isn't marked yet: the others have nothing to look for.
    let open: Vec<bool> = edge.chunks_exact(w).map(|row| row.contains(&false)).collect();
    for y in -(r as isize)..(h + r) as isize {
        // The raster's rows that read row `y` of the copy, and how far to the side.
        let readers = offsets.iter().filter_map(|(dx, dy)| Some((*dx, usize::try_from(y - dy).ok().filter(|row| open.get(*row) == Some(&true))?)));
        let mut readers = readers.peekable();
        if readers.peek().is_none() {
            continue;
        }
        let line = copy.row(y);
        for (dx, row) in readers {
            // Where the raster's first pixel reads the row. What lies past its ends is transparent,
            // as it is in the raster itself.
            let start = dx + r as isize;
            let (skip, from) = (usize::try_from(-start).unwrap_or(0), usize::try_from(start).unwrap_or(0));
            let pixels = row * w..(row + 1) * w;
            let (Some(own), Some(edge)) = (src.get(pixels.clone()), edge.get_mut(pixels)) else { continue };
            for ((e, c), n) in edge.iter_mut().zip(own).skip(skip).zip(line.iter().skip(from)) {
                *e = *e || on_edge(c, n, t);
            }
        }
    }
}

/// How far Smart Blur's passes look, in their standard deviations.
const SMART_TAIL: f64 = 2.5;

/// The standard deviation (in the units of `radius`, points) of one of Smart Blur's passes: half the
/// radius up to 3 points, growing with its square root past that.
fn smart_sigma(radius: f64) -> f64 {
    if radius <= 3.0 { 0.5 * radius } else { 0.5 * (3.0 * radius).sqrt() }
}

/// How often Smart Blur goes over the object: 2, 3 or 4 times for 5, 7 or 9 `samples`.
fn smart_passes(samples: u32) -> u32 {
    (samples.saturating_sub(1) / 2).clamp(1, 7)
}

/// How far (points) from a pixel the content that decides Smart Blur's Normal mode lies: each pass
/// carries colors along the rows and then along the columns.
pub(super) fn smart_reach(radius: f64, samples: u32) -> f64 {
    std::f64::consts::SQRT_2 * f64::from(smart_passes(samples)) * SMART_TAIL * smart_sigma(radius)
}

/// The value of a transparent pixel in [`smart_pass`], too far from every color to count.
const SMART_CLEAR: f32 = 1e6;

/// How many of the pixels on each side [`smart_pass`] reads one by one, and in how many blocks at most
/// it reads the ones after them. At 72 ppi and coarser it reads each pixel.
const SMART_NEAR: usize = 8;
const SMART_BLOCKS: usize = 16;

/// The pixels on each side that [`smart_pass`] reads, the nearest first.
struct SmartSteps {
    /// How many pixels a block holds: a power of two.
    block: usize,
    /// How far away each step's pixels begin, how many they are (1 or `block`) and their weight.
    steps: Vec<(usize, usize, f32)>,
}

impl SmartSteps {
    /// The steps out to `look` pixels of a blur of standard deviation `sigma` pixels, without those
    /// that end past a raster `longest` pixels along its longer side. The blocks follow `look` alone,
    /// so that clear pixels around the object don't change what the blur reads.
    fn new(look: usize, sigma: f64, longest: usize) -> Self {
        let far = look.saturating_sub(SMART_NEAR);
        let block = far.div_ceil(SMART_BLOCKS).next_power_of_two();
        let weight = |first: usize, len: usize| {
            let middle = first as f64 + 0.5 * (len as f64 - 1.0);
            (len as f64 * (-0.5 * (middle / sigma).powi(2)).exp()) as f32
        };
        let near = (1..=look.min(SMART_NEAR)).map(|k| (k, 1));
        let steps = near.chain((0..far / block).map(|n| (SMART_NEAR + 1 + n * block, block)));
        let steps: Vec<_> = steps.filter(|(first, len)| first + len - 1 < longest).map(|(first, len)| (first, len, weight(first, len))).collect();
        // No blocks to join when none of them fits.
        let block = if steps.iter().any(|(_, len, _)| *len > 1) { block } else { 1 };
        Self { block, steps }
    }

    /// How far away the farthest pixel lies that they read.
    fn reach(&self) -> usize {
        self.steps.iter().map(|(first, len, _)| first + len - 1).max().unwrap_or(0)
    }
}

/// A part of a raster: its columns and its rows.
#[derive(Clone)]
struct Part {
    x: Range<usize>,
    y: Range<usize>,
}

impl Part {
    /// The part between the sides `left`, `top`, `right` and `bottom`, as far as it lies in a raster of
    /// `w` × `h` pixels.
    fn new([left, top, right, bottom]: [usize; 4], (w, h): (usize, usize)) -> Self {
        let (right, bottom) = (right.min(w), bottom.min(h));
        Self { x: left.min(right)..right, y: top.min(bottom)..bottom }
    }

    /// How many pixels it holds.
    fn len(&self) -> usize {
        self.x.len() * self.y.len()
    }

    /// What a pass along the rows, or the columns, reads to make this part: the pixels up to `reach` away
    /// along them, in a raster of `w` × `h` pixels.
    fn read_by_pass(&self, rows: bool, reach: usize, (w, h): (usize, usize)) -> Self {
        let around = |r: &Range<usize>, most: usize| r.start.saturating_sub(reach)..(r.end + reach).min(most);
        if rows { Self { x: around(&self.x, w), y: self.y.clone() } } else { Self { x: self.x.clone(), y: around(&self.y, h) } }
    }
}

#[cfg(test)]
thread_local! {
    /// How many values [`smart_pass`] has made on this thread.
    pub(super) static SMART_VALUES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Joins `block` values (a power of two) starting at each position along its row or column.
/// Only positions with a full block are read by [`smart_pass`].
fn smart_blocks(values: &[f32], w: usize, rows: bool, block: usize, join: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    let mut values = values.to_vec();
    let mut ahead = Vec::with_capacity(w);
    for len in (0..block.ilog2()).map(|k| 1 << k) {
        for y in 0..values.len() / w {
            // The other half of the block; the values it is made of are not joined yet.
            let half = if rows { y * w + len..(y + 1) * w } else { (y + len) * w..(y + len + 1) * w };
            ahead.clear();
            ahead.extend_from_slice(values.get(half).unwrap_or_default());
            for (v, a) in values.iter_mut().skip(y * w).zip(&ahead) {
                *v = join(*v, *a);
            }
        }
    }
    values
}

/// One pass of [`smart`] along the rows of `src` or its columns: each value averaged with the values on
/// both sides of it that `steps` names, weighted by their weights and by how close to it they (all values
/// of a block) are, down to nothing `t` away. The walk each way keeps the smallest closeness it met, so
/// nothing counts from beyond an edge. `src` holds the part `read` of the raster, and `out` takes the part
/// `made`, which reads no more than `read` ([`Part::read_by_pass`]).
fn smart_pass(src: &[f32], out: &mut [f32], (read, made): (&Part, &Part), rows: bool, SmartSteps { block, steps }: &SmartSteps, t: f32) {
    #[cfg(test)]
    SMART_VALUES.set(SMART_VALUES.get() + out.len());
    let per_level = 1.0 / t;
    let (w, h, wide) = (read.x.len(), read.y.len(), made.x.len());
    // Where `made` begins in `read`.
    let (left, top) = (made.x.start - read.x.start, made.y.start - read.y.start);
    let blocks = (*block > 1).then(|| {
        let of = |join: fn(f32, f32) -> f32| smart_blocks(src, w, rows, *block, join);
        [of(f32::min), of(f32::max), of(|a, b| 0.5 * (a + b))]
    });
    // For each value of a row: how close the values met so far on one side are, and the sum of the
    // weights. The weighted sum of the values builds up in `out`.
    let (mut kept, mut total) = (vec![1.0f32; wide], vec![1.0f32; wide]);
    for ((y, line), out) in src.chunks_exact(w).enumerate().skip(top).zip(out.chunks_exact_mut(wide)) {
        let Some(line) = line.get(left..left + wide) else { break };
        out.copy_from_slice(line);
        total.fill(1.0);
        for before in [true, false] {
            kept.fill(1.0);
            for (first, len, weight) in steps {
                let last = first + len - 1;
                // The first value that has the step's pixels on this side, and those pixels (the first of
                // each block) for it and the values after it.
                let (skip, from) = match (rows, before) {
                    (true, true) if last >= left + wide => break,
                    (true, true) => {
                        let skip = last.saturating_sub(left);
                        (skip, y * w + left + skip - last..y * w + left + wide - last)
                    }
                    (true, false) if left + last >= w => break,
                    (true, false) => {
                        let start = y * w + left + first;
                        (0, start..start + wide.min(w - left - last))
                    }
                    (false, true) if last > y => break,
                    (false, true) => (0, (y - last) * w..(y - last + 1) * w),
                    (false, false) if last >= h - y => break,
                    (false, false) => (0, (y + first) * w..(y + first + 1) * w),
                };
                let [low, high, mean] = blocks.as_ref().filter(|_| *len > 1).map_or([src; 3], |b| b.each_ref().map(Vec::as_slice));
                let (Some(low), Some(high), Some(mean)) = (low.get(from.clone()), high.get(from.clone()), mean.get(from)) else { break };
                let sums = kept.iter_mut().zip(&mut total).zip(out.iter_mut()).zip(line).skip(skip);
                for ((((((kept, total), sum), c), low), high), mean) in sums.zip(low).zip(high).zip(mean) {
                    *kept = kept.min(1.0 - (high - c).max(c - low) * per_level).max(0.0);
                    *sum += weight * *kept * mean;
                    *total += weight * *kept;
                }
            }
        }
        for (o, total) in out.iter_mut().zip(&total) {
            *o /= total;
        }
    }
}

/// Smart Blur (Normal mode): blurs the colors within `radius` points where they are closer than
/// the blur limit, so that edges stay sharp. Each channel is blurred by itself in passes along the
/// rows and then the columns ([`smart_pass`]), as many as `samples` says ([`smart_passes`]). The
/// object keeps its coverage, and `px` is a pixel's size in points.
/// Above 25, the blur limit grows more slowly at 5 times the square root of `threshold`
/// (50 levels at 100), while edge modes compare with the full `threshold`.
/// Only the pixels between the sides `shown` (left, top, right and bottom) are blurred, as they are in the
/// whole raster, and the others stay as they are: each pass makes the values that the passes after it read.
pub(super) fn smart(data: &mut [[u8; 4]], (w, h): (usize, usize), shown: [usize; 4], px: f64, radius: f64, threshold: f64, samples: u32) {
    let sigma = smart_sigma(radius) / px;
    let look = (SMART_TAIL * sigma).floor();
    let shown = Part::new(shown, (w, h));
    if shown.len() == 0 || look.is_nan() || look < 1.0 {
        return;
    }
    let steps = SmartSteps::new(look as usize, sigma, w.max(h));
    // The part each pass makes, from the last one back to the source that the first one reads. The passes
    // go along the rows and the columns in turn.
    let passes = 2 * smart_passes(samples) as usize;
    let mut source = shown.clone();
    let mut parts = vec![source.clone()];
    for pass in (0..passes).rev() {
        source = source.read_by_pass(pass % 2 == 0, steps.reach(), (w, h));
        parts.push(source.clone());
    }
    parts.reverse();
    // Past 25 levels the threshold lets in less and less of what lies farther off.
    let t = (if threshold <= 25.0 { threshold } else { 5.0 * threshold.sqrt() } / 255.0).max(1e-6) as f32;
    let mut plane: Vec<f32> = Vec::with_capacity(source.len());
    let mut next: Vec<f32> = Vec::with_capacity(source.len());
    for k in 0..3 {
        plane.clear();
        for row in data.chunks_exact(w).take(source.y.end).skip(source.y.start) {
            plane.extend(row.iter().take(source.x.end).skip(source.x.start).map(|p| {
                let [_, _, _, a] = *p;
                match p.get(k) {
                    Some(&channel) if a > 0 => (f32::from(channel) / f32::from(a)).min(1.0),
                    _ => SMART_CLEAR,
                }
            }));
        }
        for (pass, (read, made)) in parts.iter().zip(parts.iter().skip(1)).enumerate() {
            next.resize(made.len(), 0.0);
            smart_pass(&plane, &mut next, (read, made), pass % 2 == 0, &steps, t);
            std::mem::swap(&mut plane, &mut next);
        }
        let rows = data.chunks_exact_mut(w).take(shown.y.end).skip(shown.y.start);
        for (row, values) in rows.zip(plane.chunks_exact(shown.x.len())) {
            for (p, &v) in row.iter_mut().skip(shown.x.start).zip(values) {
                let [_, _, _, a] = *p;
                if a > 0
                    && let Some(channel) = p.get_mut(k)
                {
                    let a = f32::from(a);
                    *channel = (v.clamp(0.0, 1.0) * a).round().min(a) as u8;
                }
            }
        }
    }
}

/// Smart Blur's Edge Only (`overlay` false) and Overlay Edge (`overlay` true) modes: the pixels on
/// an edge drawn white, over black or over the Normal mode's result ([`smart`]). A pixel is on an
/// edge when one of the pixels the search reads within `radius` points of it (transparent beyond
/// the raster) has a premultiplied channel more than `threshold` levels from its own and its
/// channels add up to at least that pixel's. The search reads the offsets of [`smart_grid`] for the whole
/// pixels of `radius`, kept within `radius`, from the pixels and, for a wide radius, from the
/// box-blurred copy, and always the four nearest pixels. A straight step between two colors gives
/// a line on the side whose channels add up to more, about `radius` wide (the whole pixels of
/// `radius` while every pixel within it is read, and at least one pixel), and lines on both sides
/// when the sums are equal. The white and the black keep the pixel's coverage. `px` is a pixel's
/// size in points.
#[allow(clippy::too_many_arguments)] // the effect's four options
pub(super) fn smart_edges(data: &mut [[u8; 4]], w: usize, h: usize, px: f64, radius: f64, threshold: f64, samples: u32, overlay: bool) {
    let src = to16(data);
    let t = levels(threshold);
    let r = if radius.is_nan() { 0.0 } else { (radius / px).min(MAX_SMART) };
    // Spread over whole pixels, so that the outermost offsets lie within `r` and are kept.
    let (offsets, prefilter) = smart_grid(r.floor(), samples);
    let wide: Vec<(isize, isize)> = offsets.into_iter().filter(|o| o.hypot() > 1.0 && o.hypot() <= r).map(|o| (o.x as isize, o.y as isize)).collect();
    let nearest = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    // Pixel (`x`, `y`) of the raster; transparent beyond it.
    let read = |x: isize, y: isize| match (usize::try_from(x), usize::try_from(y)) {
        (Ok(x), Ok(y)) if x < w && y < h => src.get(y * w + x).copied().unwrap_or_default(),
        _ => [0; 4],
    };
    let mut edge = vec![false; src.len()];
    for (y, (row, out)) in src.chunks_exact(w).zip(edge.chunks_exact_mut(w)).enumerate().take(h) {
        for (x, (c, e)) in row.iter().zip(out.iter_mut()).enumerate() {
            *e = nearest.iter().chain(&wide).any(|(dx, dy)| on_edge(c, &read(x as isize + dx, y as isize + dy), t));
        }
    }
    if prefilter > 0 {
        mark_copy_edges(&src, (w, h), prefilter, &wide, t, &mut edge);
    }
    if overlay {
        smart(data, (w, h), [0, 0, w, h], px, radius, threshold, samples);
    }
    for ((p, c), on_edge) in data.iter_mut().zip(&src).zip(&edge) {
        let a = to8(c[3]);
        if *on_edge {
            *p = [a; 4];
        } else if !overlay {
            *p = [0, 0, 0, a];
        }
    }
}

#[cfg(test)]
mod copy_tests {
    use super::super::{box_cols, box_rows, with_margin};
    use super::*;

    /// `src` (`w` × `h`) with `r` clear pixels on each side, box-blurred with radius `r` at once.
    fn whole_copy(src: &[Px16], w: usize, h: usize, r: usize) -> Vec<Px16> {
        let mut copy = with_margin(src, w, h, r);
        let mut rows = vec![[0u16; 4]; copy.len()];
        box_rows(&copy, &mut rows, w + 2 * r, r);
        box_cols(&rows, &mut copy, w + 2 * r, r);
        copy
    }

    /// The offsets of [`smart_grid`] in whole pixels, and the radius of the blur.
    fn grid(radius: f64, samples: u32) -> (Vec<(isize, isize)>, usize) {
        let (offsets, r) = smart_grid(radius, samples);
        (offsets.into_iter().map(|o| (o.x as isize, o.y as isize)).collect(), r)
    }

    /// The copy made a row at a time holds, in each column that is read, the pixels of the one
    /// blurred at once: in rasters wider and narrower than the gaps between the offsets.
    #[test]
    fn a_copy_made_by_rows_is_the_one_blurred_at_once() {
        for (w, h, radius, samples, columns) in
            [(40, 9, 37.0, 5, 58), (7, 50, 37.0, 5, 7), (15, 11, 60.0, 7, 25), (64, 48, 20.0, 9, 68), (1, 1, 60.0, 7, 1)]
        {
            let src: Vec<Px16> = (0..w * h).map(|i| [i * 7_919, i * 104_729 + 11, i * i * 31, 65_535 - i].map(|v| (v % 65_536) as u16)).collect();
            let (offsets, r) = grid(radius, samples);
            let whole = whole_copy(&src, w, h, r);
            let mut copy = SmartCopy::new(&src, w, h, r, &offsets);
            let spans = copy.spans.clone();
            assert_eq!(spans.iter().map(Range::len).sum::<usize>(), columns, "{w} × {h}");
            let (mut got, mut want) = (Vec::new(), Vec::new());
            for (y, row) in whole.chunks_exact(w + 2 * r).enumerate() {
                let line = copy.row(y as isize - r as isize);
                for span in &spans {
                    got.extend_from_slice(&line[span.clone()]);
                    want.extend_from_slice(&row[span.clone()]);
                }
            }
            assert_eq!(want.len(), columns * (h + 2 * r), "{w} × {h}");
            assert_eq!(got, want, "{w} × {h}");
        }
    }

    /// The copy of a wide and low raster holds one row of it, not the hundreds of rows its blur
    /// spreads into above and below.
    #[test]
    fn a_copy_of_a_low_raster_holds_one_row() {
        let (w, h) = (30_000, 8);
        let src = vec![[65_535u16; 4]; w * h];
        let (offsets, r) = grid(3333.0, 5);
        assert_eq!(r, 833);
        let mut copy = SmartCopy::new(&src, w, h, r, &offsets);
        copy.row((h + r) as isize - 1);
        // 32 bytes a column for the sums and 8 for the row.
        let held = copy.sums.capacity() * size_of::<[u64; 4]>() + copy.line.capacity() * size_of::<Px16>();
        assert!(held <= (w + 2 * r) * 40, "{held} bytes");
    }

    /// Edge Only draws the edges that a search through the copy blurred at once finds, some of which
    /// the pixels at the offsets alone don't show.
    #[test]
    fn edges_are_those_the_whole_copy_shows() {
        // A dark band and a dark spot, narrower than the gaps between the offsets.
        let dark = |x: usize, y: usize| (20..24).contains(&x) || ((60..66).contains(&x) && (10..15).contains(&y));
        for (w, h, radius, samples) in [(90, 90, 30.0, 5), (90, 4, 30.0, 5), (26, 90, 30.0, 5), (100, 90, 41.0, 7)] {
            let data: Vec<[u8; 4]> = (0..w * h).map(|i| if dark(i % w, i / w) { [60, 60, 60, 255] } else { [200, 200, 200, 255] }).collect();
            let src = to16(&data);
            let (offsets, r) = grid(radius, samples);
            let whole = whole_copy(&src, w, h, r);
            let read = |px: &[Px16], w: usize, x: isize, y: isize| match (usize::try_from(x), usize::try_from(y)) {
                (Ok(x), Ok(y)) if x < w => px.get(y * w + x).copied().unwrap_or_default(),
                _ => [0; 4],
            };
            let t = levels(20.0);
            let search = |with_copy: bool| -> Vec<[u8; 4]> {
                let found = |i: usize| {
                    let (x, y) = ((i % w) as isize, (i / w) as isize);
                    let nearest = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| on_edge(&src[i], &read(&src, w, x + dx, y + dy), t));
                    let around = r as isize;
                    nearest
                        || offsets.iter().filter(|(dx, dy)| (1.5..=radius).contains(&(*dx as f64).hypot(*dy as f64))).any(|(dx, dy)| {
                            let (x, y) = (x + dx, y + dy);
                            on_edge(&src[i], &read(&src, w, x, y), t)
                                || (with_copy && on_edge(&src[i], &read(&whole, w + 2 * r, x + around, y + around), t))
                        })
                };
                (0..w * h).map(|i| if found(i) { [255; 4] } else { [0, 0, 0, 255] }).collect()
            };
            let mut drawn = data.clone();
            smart_edges(&mut drawn, w, h, 1.0, radius, 20.0, samples, false);
            assert_eq!(drawn, search(true), "{w} × {h}, radius {radius}");
            // In the middle of the raster no sample lies outside it. At (43, 45) the samples lie on
            // columns 13, 28, 43, 58 and 73, beside the band, and the copy's column 28 holds part of it.
            if (w, h) == (90, 90) {
                assert_eq!((drawn[45 * w + 43], search(false)[45 * w + 43]), ([255; 4], [0, 0, 0, 255]));
            }
        }
    }
}
