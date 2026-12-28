//! Blur › Radial Blur and Smart Blur (Normal, Edge Only and Overlay Edge).

use craft_geom::{Affine, Point, Rect, Vec2};

use super::pixelate::{Place, cell, rand};
use super::{PixelSpace, Px16, box_blur, pick, to8, to16, with_margin};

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

/// `src` (rows of `w` pixels) box-blurred with radius `prefilter`, the copy that the offsets of
/// [`smart_grid`] are read from, with the `prefilter` pixels on each side of the raster that the blur
/// spreads into; `None` when they are read from `src` itself.
fn smart_near(src: &[Px16], w: usize, h: usize, prefilter: usize) -> Option<Vec<Px16>> {
    (prefilter > 0).then(|| {
        let mut b = with_margin(src, w, h, prefilter);
        box_blur(&mut b, w + 2 * prefilter, prefilter);
        b
    })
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

/// One pass of [`smart`] along the rows of `src` (`w` values each) or its columns: each value
/// averaged with the values on both sides of it that `steps` names, weighted by their weights and by
/// how close to it they (all values of a block) are, down to nothing `t` away. The walk each way keeps
/// the smallest closeness it met, so nothing counts from beyond an edge.
fn smart_pass(src: &[f32], out: &mut [f32], w: usize, rows: bool, SmartSteps { block, steps }: &SmartSteps, t: f32) {
    let per_level = 1.0 / t;
    let blocks = (*block > 1).then(|| {
        let of = |join: fn(f32, f32) -> f32| smart_blocks(src, w, rows, *block, join);
        [of(f32::min), of(f32::max), of(|a, b| 0.5 * (a + b))]
    });
    // For each value of a row: how close the values met so far on one side are, and the sum of the
    // weights. The weighted sum of the values builds up in `out`.
    let (mut kept, mut total) = (vec![1.0f32; w], vec![1.0f32; w]);
    let h = src.len() / w;
    for (y, (line, out)) in src.chunks_exact(w).zip(out.chunks_exact_mut(w)).enumerate() {
        out.copy_from_slice(line);
        total.fill(1.0);
        for before in [true, false] {
            kept.fill(1.0);
            for (first, len, weight) in steps {
                let last = first + len - 1;
                let (skip, from) = match (rows, before) {
                    (true, _) if last >= w => break,
                    (true, true) => (last, y * w..(y + 1) * w - last),
                    (true, false) => (0, y * w + first..(y + 1) * w - (len - 1)),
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
pub(super) fn smart(data: &mut [[u8; 4]], w: usize, h: usize, px: f64, radius: f64, threshold: f64, samples: u32) {
    let sigma = smart_sigma(radius) / px;
    let look = (SMART_TAIL * sigma).floor();
    if w == 0 || look.is_nan() || look < 1.0 {
        return;
    }
    let steps = SmartSteps::new(look as usize, sigma, w.max(h));
    // Past 25 levels the threshold lets in less and less of what lies farther off.
    let t = (if threshold <= 25.0 { threshold } else { 5.0 * threshold.sqrt() } / 255.0).max(1e-6) as f32;
    let mut plane = vec![0.0f32; data.len()];
    let mut next = vec![0.0f32; data.len()];
    for k in 0..3 {
        for (p, v) in data.iter().zip(&mut plane) {
            let [_, _, _, a] = *p;
            *v = match p.get(k) {
                Some(&channel) if a > 0 => (f32::from(channel) / f32::from(a)).min(1.0),
                _ => SMART_CLEAR,
            };
        }
        for _ in 0..smart_passes(samples) {
            smart_pass(&plane, &mut next, w, true, &steps, t);
            smart_pass(&next, &mut plane, w, false, &steps, t);
        }
        for (p, &v) in data.iter_mut().zip(&plane) {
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
    let sum = |p: &Px16| p.iter().map(|v| u32::from(*v)).sum::<u32>();
    let r = if radius.is_nan() { 0.0 } else { (radius / px).min(MAX_SMART) };
    // Spread over whole pixels, so that the outermost offsets lie within `r` and are kept.
    let (offsets, prefilter) = smart_grid(r.floor(), samples);
    let wide: Vec<(isize, isize)> = offsets.into_iter().filter(|o| o.hypot() > 1.0 && o.hypot() <= r).map(|o| (o.x as isize, o.y as isize)).collect();
    let nearest = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let blurred = smart_near(&src, w, h, prefilter);
    // Pixel (`x`, `y`) of a `w` × `h` raster; transparent beyond it.
    let read = |px: &[Px16], (w, h): (usize, usize), x: isize, y: isize| match (usize::try_from(x), usize::try_from(y)) {
        (Ok(x), Ok(y)) if x < w && y < h => px.get(y * w + x).copied().unwrap_or_default(),
        _ => [0; 4],
    };
    let around = prefilter as isize;
    let mut edge = vec![false; src.len()];
    for (y, (row, out)) in src.chunks_exact(w).zip(edge.chunks_exact_mut(w)).enumerate().take(h) {
        for (x, (c, e)) in row.iter().zip(out.iter_mut()).enumerate() {
            let own = sum(c);
            let differs = |n: &Px16| !close(n, c, t) && own >= sum(n);
            // The pixel at the offset and, with `copy`, its blurred copy, which spreads past the raster.
            let found = |(dx, dy): &(isize, isize), copy: bool| {
                let (sx, sy) = (x as isize + dx, y as isize + dy);
                let near = |b: &[Px16]| differs(&read(b, (w + 2 * prefilter, h + 2 * prefilter), sx + around, sy + around));
                differs(&read(&src, (w, h), sx, sy)) || (copy && blurred.as_deref().is_some_and(near))
            };
            *e = nearest.iter().any(|o| found(o, false)) || wide.iter().any(|o| found(o, true));
        }
    }
    if overlay {
        smart(data, w, h, px, radius, threshold, samples);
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
