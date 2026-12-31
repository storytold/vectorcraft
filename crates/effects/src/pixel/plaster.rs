//! The raised surfaces of Texture › Craquelure, Mosaic Tiles and Patchwork.
//!
//! Craquelure and Mosaic Tiles paint the object on a surface as high as its colours are bright, with
//! cracks or grout sunk into it, lit from the top: what falls away downwards turns dark and what
//! rises downwards turns bright. The cracks, tiles and squares lie in document space around the
//! object's centre, as every Texture pattern does, and the object keeps its outline. The top is that
//! of the page, or the way a later Transform effect turns it, with the pattern
//! ([`PixelSpace::carried`]).

use std::collections::HashMap;

use craft_geom::{Point, Vec2};

use super::pixelate::{Around, Place, cell, rand, value_noise};
use super::texture::{premultiply, straight};
use super::{Channels, GROUT_WIDTH, PixelSpace, TILE_SIZE, blur_plane, box_plane, transpose};

/// Seeds of the patterns (the other Texture filters use the ones between and above).
const SALT_CRACKS: u64 = 64;
const SALT_TILES: u64 = 88;
const SALT_PATCH: u64 = 96;

/// How far the light looks along the page for the surface's slope, and how wide it looks across.
const STEP: f64 = 1.0;
const ACROSS: f64 = 3.0;
/// How far from a pixel the surface that shades it lies, in points.
pub(super) const RELIEF_REACH: f64 = 3.0;
/// The specks and lines Craquelure's plaster fills in: narrower than this many points each way.
const FILLED: f64 = 2.0;

/// The share of a pixel within `d` of an edge (negative: beyond it), for pixels `px` wide. Edges
/// stay hard at 72 ppi and up, and blend once a pixel holds more than a point.
fn hard(d: f64, px: f64) -> f64 {
    let width = (px - 0.75).max(px.min(0.25)).max(1e-9);
    (d / width + 0.5).clamp(0.0, 1.0)
}

/// Smooth random values in [-1, 1) along a line: `t` in cells, line `j` of pattern `salt`.
fn drift(salt: u64, t: f64, j: i64) -> f64 {
    let Some(i) = cell(t) else { return 0.0 };
    let f = t - i as f64;
    let (a, b) = (rand(salt, i, j, 0), rand(salt, i.wrapping_add(1), j, 0));
    2.0 * (a + (b - a) * f * f * (3.0 - 2.0 * f)) - 1.0
}

/// Each pixel's value: the brightest of its straight colour's channels (0..1).
fn values(px: &[[u8; 4]]) -> Vec<f32> {
    px.iter().map(|p| straight(*p).into_iter().fold(0.0, f32::max)).collect()
}

/// How much of the relief's shade a tone of value `v` takes. All of it, but on the K plane of a CMYK
/// document as much as there is black ink: the other inks shade colours without any.
fn takes(space: &PixelSpace, v: f64) -> f64 {
    if space.channels == Channels::KPlane { (4.0 * (1.0 - v)).clamp(0.0, 1.0) } else { 1.0 }
}

/// How many pixels hold each of 256 levels: in 16 groups of 16 levels.
#[derive(Clone, Copy, Default)]
struct Counts {
    groups: [u32; 16],
    levels: [[u32; 16]; 16],
}

impl Counts {
    /// Count level `level` once more (`add`) or once less.
    fn count(&mut self, level: u8, add: bool) {
        let (group, step) = (usize::from(level >> 4), usize::from(level & 15));
        for n in [&mut self.groups[group], &mut self.levels[group][step]] {
            *n = if add { *n + 1 } else { *n - 1 };
        }
    }
}

/// The place in `counts` of its item number `n` (from 0), with how many items lie before that place.
fn holds(counts: &[u32; 16], n: u32) -> (usize, u32) {
    let mut before = 0;
    for (i, c) in counts.iter().enumerate() {
        if before + c > n {
            return (i, before);
        }
        before += c;
    }
    (15, before)
}

/// The median of `v` (0..1) over the pixels within `r` each way that `px` covers, in 256 steps.
/// Its time per pixel doesn't grow with `r`.
pub(super) fn median(v: &[f32], px: &[[u8; 4]], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut out = v.to_vec();
    if r == 0 || w == 0 {
        return out;
    }
    // Clear pixels don't count.
    let level = |x: usize, y: usize| match (v.get(y * w + x), px.get(y * w + x)) {
        (Some(v), Some(p)) if p[3] > 0 => Some((v * 255.0).round() as u8),
        _ => None,
    };
    // What each column holds within `r` rows of the row at hand.
    let mut columns = vec![Counts::default(); w];
    for (y, row) in out.chunks_exact_mut(w).enumerate().take(h) {
        let enter = if y == 0 { 0..(r + 1).min(h) } else { (y + r).min(h)..(y + r + 1).min(h) };
        for (x, column) in columns.iter_mut().enumerate() {
            enter.clone().filter_map(|y| level(x, y)).for_each(|l| column.count(l, true));
            if let Some(l) = y.checked_sub(r + 1).and_then(|y| level(x, y)) {
                column.count(l, false);
            }
        }
        let mut groups = [0u32; 16];
        for column in columns.iter().take(r) {
            groups.iter_mut().zip(column.groups).for_each(|(n, c)| *n += c);
        }
        // Each group's levels, and the columns they were last counted over.
        let mut levels: [([u32; 16], std::ops::Range<usize>); 16] = std::array::from_fn(|_| ([0; 16], 0..0));
        for (x, out) in row.iter_mut().enumerate() {
            if let Some(column) = columns.get(x + r) {
                groups.iter_mut().zip(column.groups).for_each(|(n, c)| *n += c);
            }
            if let Some(column) = x.checked_sub(r + 1).and_then(|x| columns.get(x)) {
                groups.iter_mut().zip(column.groups).for_each(|(n, c)| *n -= c);
            }
            let total: u32 = groups.iter().sum();
            if total == 0 {
                continue;
            }
            let (group, before) = holds(&groups, total / 2);
            let (counts, over) = &mut levels[group];
            let now = x.saturating_sub(r)..(x + r + 1).min(w);
            if over.end <= now.start {
                (*counts, *over) = ([0; 16], now.start..now.start);
            }
            for column in columns.iter().take(now.end).skip(over.end) {
                counts.iter_mut().zip(column.levels[group]).for_each(|(n, c)| *n += c);
            }
            for column in columns.iter().take(now.start).skip(over.start) {
                counts.iter_mut().zip(column.levels[group]).for_each(|(n, c)| *n -= c);
            }
            *over = now;
            let (step, _) = holds(counts, total / 2 - before);
            *out = (group * 16 + step) as f32 / 255.0;
        }
    }
    out
}

/// The mean of `v` over boxes that reach `rx` × `ry` pixels beyond the middle one each way, with
/// white (1) around the raster. Of the pixels at a box's ends only the part it reaches counts.
fn means(v: &[f32], w: usize, h: usize, (rx, ry): (f64, f64)) -> Vec<f32> {
    let mut mean = v.to_vec();
    if w == 0 || h == 0 {
        return mean;
    }
    let mut tmp = vec![0.0; v.len()];
    // The means over the box of whole pixels inside, and the one with both end pixels whole.
    let mut wider = Vec::new();
    for (len, other, reach) in [(w, h, rx), (h, w, ry)] {
        let reach = reach.clamp(0.0, w.max(h) as f64);
        let r = reach as usize;
        whole_means(&mean, &mut tmp, len, r);
        let part = reach - r as f64;
        if part > 0.0 {
            wider.resize(v.len(), 0.0);
            whole_means(&mean, &mut wider, len, r + 1);
            let share = (part * (2 * r + 3) as f64 / (2.0 * reach + 1.0)) as f32;
            tmp.iter_mut().zip(&wider).for_each(|(m, wider)| *m += (wider - *m) * share);
        }
        transpose(&tmp, &mut mean, len, other);
    }
    mean
}

/// The means of `src` over `2 r + 1` pixels of its rows of `len`, with white (1) past their ends.
fn whole_means(src: &[f32], out: &mut [f32], len: usize, r: usize) {
    box_plane(src, out, len, r);
    // The boxes count what lies beyond the raster as 0.
    for row in out.chunks_exact_mut(len) {
        for (i, m) in row.iter_mut().enumerate() {
            let inside = (i + r).min(len - 1) + 1 - i.saturating_sub(r);
            *m += (2 * r + 1 - inside) as f32 / (2 * r + 1) as f32;
        }
    }
}

/// The value of `v` (`w` × `h` pixels) that lies `by` pixels from the center of pixel (`x`, `y`),
/// between the four around it, with white (1) past the raster.
fn between(v: &[f32], (w, h): (usize, usize), (x, y): (usize, usize), by: Vec2) -> f64 {
    let at = |x: i64, y: i64| {
        let inside = usize::try_from(x).ok().filter(|x| *x < w).zip(usize::try_from(y).ok().filter(|y| *y < h));
        f64::from(inside.and_then(|(x, y)| v.get(y * w + x)).copied().unwrap_or(1.0))
    };
    let (left, top) = (by.x.floor(), by.y.floor());
    let (fx, fy) = (by.x - left, by.y - top);
    let (i, j) = ((x as i64).saturating_add(left as i64), (y as i64).saturating_add(top as i64));
    if fx == 0.0 && fy == 0.0 {
        return at(i, j);
    }
    let (right, below) = (i.saturating_add(1), j.saturating_add(1));
    let row = |j: i64| at(i, j) * (1.0 - fx) + at(right, j) * fx;
    row(j) * (1.0 - fy) + row(below) * fy
}

/// The most places on each side of a pixel that [`means_along`] reads.
const MOST_BESIDE: f64 = 8.0;

/// The mean of `v` (`w` × `h` pixels of `px` points) along a line through each pixel, `length` points
/// long, that runs `way` pixels a point: that of an odd number of places on it about a pixel apart,
/// or farther where the line is longer than 17 pixels.
fn means_along(v: &[f32], (w, h): (usize, usize), way: Vec2, length: f64, px: f64) -> Vec<f32> {
    let beside = (0.5 * (length / px - 1.0)).round().clamp(0.0, MOST_BESIDE) as i32;
    if beside == 0 {
        return v.to_vec();
    }
    let places = f64::from(2 * beside + 1);
    let ways: Vec<Vec2> = (-beside..=beside).map(|n| way * (f64::from(n) * length / places)).collect();
    let mean = |k: usize| ways.iter().map(|by| between(v, (w, h), (k % w, k / w), *by)).sum::<f64>() / places;
    (0..v.len()).map(|k| mean(k) as f32).collect()
}

/// Light a surface `high` over the pixels (0..1 each, as high as white where there is no art) from
/// the top of `place` as strongly as `gain` says, and give each pixel the value it shows in its own
/// hue. Alpha stays. `point` is how long a point of the light's reach is: less than 1 for a
/// pattern scaled below the smallest the dialog offers. The surface and the light change a tone as
/// much as [`takes`] says; its neighbours are lit by the whole surface.
fn light_from_above(px: &mut [[u8; 4]], space: &PixelSpace, place: &Place, value: &[f32], high: &[f32], (gain, point): (f64, f64)) {
    let (w, h) = (place.w, place.h);
    let (across, step) = (ACROSS * point, STEP * point);
    // One step down the pattern, at least a pixel.
    let k = step.max(place.px);
    // The box each side of the slope covers, `across` along the pattern's x and `step` along its y, and
    // the pixels from its middle to the pixel it shades.
    let [a, b, c, d, _, _] = place.to_px.as_coeffs();
    let (right, down) = (Vec2::new(a, b), Vec2::new(c, d));
    let (mean, ahead) = if a.abs().min(b.abs()) <= 1e-9 * a.abs().max(b.abs()) {
        // The pattern's axes are those of the pixels.
        let half = |x: f64, y: f64| (0.5 * (x.abs() * across + y.abs() * step - 1.0)).round();
        (means(high, w, h, (half(a, c), half(b, d))), Vec2::new((c * k).round(), (d * k).round()))
    } else {
        let wide = means_along(high, (w, h), right, across, place.px);
        (means_along(&wide, (w, h), down, step, place.px), down * k)
    };
    // Three points across add up, as three pixels do at 72 ppi.
    let gain = ACROSS * gain * step / k;
    place.each(px, |x, y, p| {
        let i = y * w + x;
        let (Some(v), Some(own)) = (value.get(i), high.get(i)) else { return };
        if p[3] == 0 {
            return;
        }
        let slope = between(&mean, (w, h), (x, y), ahead) - between(&mean, (w, h), (x, y), -ahead);
        let tone = f64::from(*v);
        let shown = (tone + (f64::from(*own) - tone + gain * slope) * takes(space, tone)).clamp(0.0, 1.0) as f32;
        // Near black a colour has no hue to speak of: the light added to it is white.
        let added = (shown - v).max(0.0) * (1.0 - v / 0.12).max(0.0);
        let c = straight(*p).map(|c| if *v > 0.0 { c / v * (shown - added) + added } else { shown });
        *p = premultiply(c, f32::from(p[3]) / 255.0);
    });
}

/// How much of the pixel at `b` across and `a` along the lines of pattern `salt` is crack. The
/// lines lie about `step` apart, wander, break off and widen in places.
fn cracks_along(salt: u64, a: f64, b: f64, step: f64, px: f64) -> f64 {
    let Some(j0) = cell(b / step) else { return 0.0 };
    let (thin, wide) = (0.45f64.min(0.2 * step), 1.45f64.min(0.3 * step));
    let sway = (step / 8.0).min(1.0);
    let mut crack: f64 = 0.0;
    for j in [j0, j0.wrapping_sub(1), j0.wrapping_add(1)] {
        let off = b - (j as f64 + 0.5 + 0.7 * (rand(salt, j, 0, 1) - 0.5)) * step;
        if off.abs() > wide + 1.6 * sway + px {
            continue;
        }
        let whole = 0.5 * drift(salt + 3, a / (0.9 * step), j) + 0.5 * rand(salt, j, 0, 2) + 0.03 * step.min(18.0) * drift(salt + 6, a / 4.5, j);
        if whole <= 0.0 {
            continue;
        }
        // Ragged in places, straight in others.
        let rough = (1.5 * drift(salt + 5, a / (1.1 * step), j) - 0.1).clamp(0.0, 1.0);
        let line = sway * (1.1 * rough * drift(salt + 2, a / 1.8, j) + 0.5 * drift(salt + 1, a / (1.45 * step), j));
        let half = if drift(salt + 4, a / (0.35 * step), j) > 0.2 { wide } else { thin };
        crack = crack.max(hard(half - (off - line).abs(), px));
    }
    crack
}

/// How far Craquelure's softened tones reach, as a share of the crack spacing.
const CRACK_SOFT: f64 = 0.3;
/// How far a crack moves aside for a full step of tone, and at most, in points.
const CRACK_FOLLOW: f64 = 90.0;
const CRACK_SHIFT: f64 = 4.5;

/// How far (points) Craquelure softens the tones whose detail bends its cracks.
const CRACK_NEAR: f64 = 0.8;

/// How far (points) from a pixel the content that decides Craquelure's lies.
pub(super) fn craquelure_reach(spacing: f64) -> f64 {
    craquelure_steps(spacing).iter().sum()
}

/// How far (points) Craquelure's steps look, each at what the one before it made: the specks it
/// fills in, the two softenings, and the slope of the surface. In pixels wider than 4 points no
/// specks are filled in, so there these count a pixel too many.
pub(super) fn craquelure_steps(spacing: f64) -> [f64; 4] {
    [FILLED, 3.0 * CRACK_NEAR, 3.0 * CRACK_SOFT * spacing.max(0.0), RELIEF_REACH]
}

/// Craquelure: the object painted on plaster as high as its colours are bright, lit from the top of
/// the page, with cracks about `spacing` apart that bend where the tone changes. `depth` (0..10)
/// sets how dark the cracks are and how far the plaster stands out; `brightness` (0..10) how light
/// the cracks are.
pub(super) fn craquelure(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, spacing: f64, depth: f64, brightness: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    // Without depth there are neither cracks nor relief.
    if !(spacing.is_finite() && spacing > 0.0 && depth > 0.0) {
        return;
    }
    let (depth, brightness) = (depth.min(10.0), brightness.clamp(0.0, 10.0));
    let relief = (depth / 3.0).min(1.0);
    // Specks and thin lines are as bright as the plaster around them, in their own hue.
    let value = values(px);
    let filled = median(&value, px, w, h, ((FILLED / place.px).round() as usize).min(w.max(h)));
    // The tones' detail, without the slow changes that would tilt every crack.
    let soften = |plane: &[f32], sigma: f64| {
        let (mut v, mut a): (Vec<f32>, Vec<f32>) = plane.iter().zip(px.iter()).map(|(v, p)| (v * f32::from(p[3]), f32::from(p[3]))).unzip();
        blur_plane(&mut v, w, h, sigma / place.px);
        blur_plane(&mut a, w, h, sigma / place.px);
        v.iter().zip(a).map(|(v, a)| if a > 0.02 { v / a } else { 0.0 }).collect::<Vec<f32>>()
    };
    let near = soften(&filled, CRACK_NEAR);
    let far = soften(&near, CRACK_SOFT * spacing);
    // Broken lines leave plates larger than the lines' distance, wide spacings most of all.
    let step = (0.72 * spacing).min(6.0 + 0.4 * spacing);
    let (top, power) = (1.0 - 0.01 * depth * (10.0 - brightness), 1.0 + 0.075 * depth);
    let high: Vec<f32> = (0..px.len())
        .map(|i| {
            let (Some(v), Some(m)) = (value.get(i), filled.get(i)) else { return 1.0 };
            if px.get(i).is_none_or(|p| p[3] == 0) {
                return 1.0;
            }
            let m = f64::from(*v) + relief * f64::from(m - v);
            let q = place.at(i % w, i / w);
            let detail = f64::from(near.get(i).copied().unwrap_or(0.0) - far.get(i).copied().unwrap_or(0.0));
            let shift = (CRACK_FOLLOW * detail).clamp(-CRACK_SHIFT, CRACK_SHIFT);
            let (x, y) = (q.x + shift, q.y + shift);
            let crack = cracks_along(SALT_CRACKS, x, y, step, place.px).max(cracks_along(SALT_CRACKS + 100, y, x, step, place.px));
            (m + (top * m.powf(power) - m) * crack) as f32
        })
        .collect();
    light_from_above(px, space, &place, &value, &high, (relief, 1.0));
}

/// How long a point of the grout's raggedness and of the tiles' light is: tiles or grout scaled
/// below the smallest the dialog offers keep the look of those.
fn tile_point(tile: f64, grout: f64) -> f64 {
    (tile / TILE_SIZE.range.0).min(grout / GROUT_WIDTH.range.0).min(1.0)
}

/// How much of the pixel at `b` across and `a` along the grout lines of pattern `salt` is grout:
/// lines `grout` wide between tiles `tile` wide, eaten into the tiles unevenly on both sides. A
/// pixel that spans several lines takes the mean at as many places in it, up to 8, of the share over
/// the whole distance from line to line.
pub(super) fn grout_along(salt: u64, a: f64, b: f64, tile: f64, grout: f64, px: f64) -> f64 {
    let pitch = tile + grout;
    if px <= pitch {
        return grout_near(salt, a, b, tile, grout, px);
    }
    let places = (px / pitch).ceil().min(8.0);
    let apart = px / places;
    let covers = (0..places as u32).map(|k| (f64::from(k) + 0.5) * apart - 0.5 * px).map(|t| grout_near(salt, a + t, b + t, tile, grout, pitch));
    covers.sum::<f64>() / places
}

/// [`grout_along`] for a pixel that spans one line at most.
fn grout_near(salt: u64, a: f64, b: f64, tile: f64, grout: f64, px: f64) -> f64 {
    let pitch = tile + grout;
    let Some(j0) = cell(b / pitch + 0.5) else { return 0.0 };
    // The raggedness leaves a fifth of thin grout at least, so its lines don't break off.
    let (bite, rag) = (0.24 * tile, (0.4 * (tile / 6.0).min(1.0)).min(0.2 * grout));
    let ragged = 2.2 * tile_point(tile, grout);
    let mut cover: f64 = 0.0;
    for j in [j0, j0.wrapping_sub(1), j0.wrapping_add(1)] {
        // Each line runs a little beside its place on the grid, and wanders.
        let off = b - (j as f64 + 0.2 * (rand(salt, j, 0, 1) - 0.5) + 0.1 * drift(salt + 5, a / (0.9 * pitch), j)) * pitch;
        if off.abs() > 0.5 * grout + bite + rag + px {
            continue;
        }
        let side = if off >= 0.0 { 1 } else { 2 };
        let edge =
            0.45 * grout + bite * drift(salt + side, a / (0.42 * pitch), j).max(0.0) + rag * (drift(salt + 2 + side, a / ragged, j).round() - 0.8);
        if grout < px || 2.0 * edge < px {
            // Lines thinner than a pixel, here or everywhere, shade every pixel they cross, by their
            // share of it.
            let within = |edge: f64| ((edge - off.abs()) / px + 0.5).clamp(0.0, 1.0);
            cover += within(edge) - within(-edge);
        } else {
            cover = cover.max(hard(edge - off.abs(), px));
        }
    }
    cover.min(1.0)
}

/// Mosaic Tiles: the object laid in rough square tiles `tile` across with sunken grout `grout` wide
/// between them, as light as `lighten` (0..10) says; the tiles stand as high as their colours are
/// bright and are lit from the top of the page.
pub(super) fn mosaic_tiles(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, tile: f64, grout: f64, lighten: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    if !(tile.is_finite() && tile > 0.0 && grout.is_finite() && grout >= 0.0) {
        return;
    }
    let top = 1.0 - 0.06 * (10.0 - lighten.clamp(0.0, 10.0));
    let value = values(px);
    let high: Vec<f32> = value
        .iter()
        .enumerate()
        .map(|(i, v)| {
            if px.get(i).is_none_or(|p| p[3] == 0) {
                return 1.0;
            }
            let q = place.at(i % w, i / w);
            let along = grout_along(SALT_TILES, q.x, q.y, tile, grout, place.px);
            let down = grout_along(SALT_TILES + 100, q.y, q.x, tile, grout, place.px);
            let sunk = along + down - along * down;
            let v = f64::from(*v);
            (v + (top * v.powf(1.45) - v) * sunk) as f32
        })
        .collect();
    light_from_above(px, space, &place, &value, &high, (1.0, tile_point(tile, grout)));
}

/// One of Patchwork's squares: its colour (0..1) and how high it stands (0 black..1 white, a little
/// more or less at random).
#[derive(Clone, Copy)]
struct Patch {
    colour: [f32; 3],
    height: f64,
}

/// How much wider (points) a Patchwork square is than its Square Size.
pub(crate) const PATCH_EXTRA: f64 = 5.0;

/// The Square Sizes Patchwork draws. The dialog offers 0 to 10; scaling an object goes past them.
pub(super) const PATCH_SIZES: std::ops::RangeInclusive<f64> = -4.5..=40.0;

/// The side of a Patchwork square of size `square`, in points.
fn patch_side(square: f64) -> f64 {
    square.max(*PATCH_SIZES.start()) + PATCH_EXTRA
}

/// How far (points) from a pixel the content that decides Patchwork's lies: the squares above and
/// below its own, and the colours around their centres.
pub(super) fn patchwork_reach(square: f64) -> f64 {
    2.7 * patch_side(square)
}

/// How dark the two points at the bottom of a Patchwork square are, and how bright the two at its
/// top, per step of relief: outer point first.
const PATCH_BOTTOM: [f64; 2] = [0.056, 0.032];
const PATCH_TOP: [f64; 2] = [0.005, 0.025];
/// How much the step up or down to the next square adds, per step of relief.
const PATCH_STEP: f64 = 0.7;
/// How strong the lumps in a square's paint are, per step of relief.
const PATCH_LUMPS: f64 = 0.006;
/// How far apart the heights of equally bright squares can be.
const PATCH_UNEVEN: f64 = 0.04;
/// How dark the seams between squares are.
const PATCH_SEAM: f64 = 0.09;
/// The most squares Patchwork keeps at a time.
const MAX_KEPT: usize = 1 << 16;

/// Colour `c` as Patchwork's squares show it, in its own hue: half tone as three-quarter tone.
fn brightened(c: [f32; 3]) -> [f32; 3] {
    let v = c.into_iter().fold(0.0, f32::max);
    c.map(|c| c * (2.0 - v))
}

/// How high a square of colour `c` stands (0..1): as its brightest channel.
fn height(c: [f32; 3]) -> f64 {
    f64::from(c.into_iter().fold(0.0, f32::max))
}

/// Patchwork: the object in squares `square` + 5 points across, each the brightened mean colour
/// around its centre, standing as high as it is bright (and a little more or less at random), lit
/// from the top of the page as strongly as `relief` (0..25) says.
pub(super) fn patchwork(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, square: f64, relief: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    let side = patch_side(square);
    if !side.is_finite() {
        return;
    }
    let relief = relief.clamp(0.0, 25.0);
    // How long a point of the edges' shade, the seams and the lumps is: squares scaled below the
    // smallest the dialog offers keep the look of those.
    let point = (side / PATCH_EXTRA).min(1.0);
    // Where a square's mean colour is read along each axis, in squares, and how much each reading
    // counts: a Gaussian of 0.3 squares, out to 0.75. Large pixels need fewer readings.
    let steps = (1.2 * side / place.px).ceil().clamp(1.0, 5.0) as i32;
    let readings: Vec<(f64, f64)> = (-steps..=steps)
        .map(|k| {
            let t = f64::from(k) / f64::from(steps);
            (0.5 + 0.75 * t, (-0.5 * (2.5 * t).powi(2)).exp())
        })
        .collect();
    let whole = readings.iter().map(|(_, weight)| weight).sum::<f64>().powi(2) as f32;
    // Each reading is the mean of the pixels up to halfway to the next one, so none is left out. The
    // canvas around the object is white; how transparent the object is doesn't count.
    let half = 0.5 * (0.75 * side / f64::from(steps) / place.px - 1.0);
    let planes: [Vec<f32>; 3] = std::array::from_fn(|c| {
        let plane: Vec<f32> = px.iter().map(|p| if p[3] > 0 { straight(*p)[c] } else { 1.0 }).collect();
        means(&plane, w, h, (half, half))
    });
    let patch = |i: i64, j: i64| {
        let mut mean = [0.0f32; 3];
        for (y, down) in &readings {
            for (x, across) in &readings {
                let at = Point::new((i as f64 + x) * side, (j as f64 + y) * side);
                let k = place.index(at);
                let share = (down * across) as f32 / whole;
                for (m, plane) in mean.iter_mut().zip(&planes) {
                    *m += share * k.and_then(|k| plane.get(k)).copied().unwrap_or(1.0);
                }
            }
        }
        let colour = brightened(mean.map(|v| v.min(1.0)));
        let height = height(colour);
        Patch { colour, height: height + PATCH_UNEVEN * (rand(SALT_PATCH, i, j, 0) - 0.5) }
    };
    // Every row of pixels crosses the same squares as the one above it: they are kept.
    let mut made = HashMap::new();
    let mut patch = |i: i64, j: i64| {
        if made.len() >= MAX_KEPT {
            made.clear();
        }
        *made.entry((i, j)).or_insert_with(|| patch(i, j))
    };
    // The squares above and below, as `AROUND` lists them.
    const ABOVE: usize = 3;
    const BELOW: usize = 4;
    let mut around = Around::new();
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (Some(i), Some(j)) = (cell(q.x / side), cell(q.y / side)) else { return };
        let mut get = |k: usize| around.get((i, j), k, &mut patch);
        let Some(own) = get(0) else { return };
        let (fx, fy) = (q.x - i as f64 * side, q.y - j as f64 * side);
        // The squares' upper and lower edges are a little worn.
        let worn = (relief / 8.0).min(1.0) * (0.5 * drift(SALT_PATCH + 1, q.x / (2.5 * point), j)).max(0.0);
        // How much of the pixel lies between `from` and `to` points from an edge `d` away.
        let band = |d: f64, from: f64, to: f64| {
            let within = |to: f64| ((to * point - d) / place.px + 0.5).clamp(0.0, 1.0);
            (within(to) - within(from)).max(0.0)
        };
        let (outer, inner) = (band(side - fy, 0.0, 1.0 + worn), band(side - fy, 1.0 + worn, 2.0 + worn));
        let (first, second) = (band(fy, 0.0, 1.0), band(fy, 1.0, 2.0));
        let mut light = relief * (PATCH_TOP[0] * first + PATCH_TOP[1] * second - PATCH_BOTTOM[0] * outer - PATCH_BOTTOM[1] * inner);
        // Lumps in the paint, faint next to the edges.
        light += relief * PATCH_LUMPS * (value_noise(SALT_PATCH + 2, q.x / (2.5 * point), q.y / (2.0 * point)) - 0.5);
        // A lower square below lies in the shadow of the one above it; a higher one catches light.
        let step = |lower: f64, upper: f64| PATCH_STEP * relief * (lower - upper);
        if outer + inner > 0.0
            && let Some(below) = get(BELOW)
        {
            light += step(below.height, own.height) * (outer + inner);
        }
        if first + second > 0.0
            && let Some(above) = get(ABOVE)
        {
            light += step(own.height, above.height) * (first + 0.5 * second);
        }
        let shade = takes(space, height(own.colour));
        light *= shade;
        let seam = band(fx, 0.0, 1.0).max(band(side - fx, 0.0, 1.0)) * PATCH_SEAM * shade;
        let brightest = own.colour.into_iter().fold(0.0, f32::max).max(0.05);
        // Brighter up to the point where a channel is full: the hue stays.
        let k = ((light - seam).exp() as f32).min(1.0 / brightest);
        let floor = 0.05 * (relief / 8.0).min(1.0) as f32;
        *p = premultiply(own.colour.map(|v| v.max(floor) * k), f32::from(p[3]) / 255.0);
    });
}
