//! Effect › Distort (Diffuse Glow, Glass, Ocean Ripple).
//!
//! Glass and Ocean Ripple give each pixel the color of another, as far away as a surface decides
//! (the slope of Glass's texture, patches of noise for the ripples), so its colors stay crisp. The
//! object keeps its outline ([`bend`]). Diffuse Glow brightens the object's light areas to white
//! and sprinkles them with grain. Every surface lies in document space around the object's centre,
//! as the Texture filters' do.

use std::sync::Arc;

use craft_geom::{Point, Vec2};

use super::loaded::{LOADED, LoadedTexture, texture};
use super::paper::tones;
use super::pixelate::{Place, cell, rand, value_noise};
use super::texture::{Texture, cell_noise, premultiply, straight};
use super::{PixelSpace, blur_plane, pick};

const SALT_GLOW: u64 = 120;
const SALT_FROST: u64 = 128;
const SALT_RIPPLE: u64 = 136;

/// Glass's surfaces, in its Texture menu's order: (label, parameter value).
pub const GLASS_TEXTURES: [(&str, &str); 4] = [("Blocks", "blocks"), ("Canvas", "canvas"), ("Frosted", "frosted"), ("Tiny Lens", "tinyLens")];

/// Glass's Texture menu once a texture is loaded: [`GLASS_TEXTURES`], then the loaded one.
pub const GLASS_TEXTURES_LOADED: [(&str, &str); 5] =
    [("Blocks", "blocks"), ("Canvas", "canvas"), ("Frosted", "frosted"), ("Tiny Lens", "tinyLens"), ("Loaded Texture", LOADED)];

/// A Glass surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlassTexture {
    Blocks,
    Canvas,
    Frosted,
    TinyLens,
    /// An image the user loaded ([`LoadedTexture`]).
    Loaded(Arc<LoadedTexture>),
}

impl GlassTexture {
    const ALL: [GlassTexture; 4] = [GlassTexture::Blocks, GlassTexture::Canvas, GlassTexture::Frosted, GlassTexture::TinyLens];

    /// The surface of `value` (a [`GLASS_TEXTURES`] value, any case); Frosted otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&GLASS_TEXTURES, &Self::ALL, value, GlassTexture::Frosted)
    }

    /// The surface of `value` with `stored` the effect's `textureImage`: the loaded texture
    /// for [`LOADED`] (any case) when `stored` holds one, else as [`GlassTexture::parse`].
    pub fn parse_with(value: &str, stored: Option<&str>) -> Self {
        match stored.filter(|_| value.eq_ignore_ascii_case(LOADED)).and_then(texture) {
            Some(t) => GlassTexture::Loaded(t),
            None => Self::parse(value),
        }
    }

    /// How steeply the surface rises at `p` (points at 100 %) across and down, smoothed as
    /// `smoothness` (1..15) says and over at least `pixel`: about 1 at the steepest, save that
    /// Frosted's noise has slopes of 1 on average and steeper ones here and there.
    fn slope(&self, p: Point, smoothness: f64, pixel: f64) -> Vec2 {
        let (height, period): (&dyn Fn(Point) -> f64, f64) = match self {
            GlassTexture::Frosted => return frosted_slope(p, FROST_GRAIN * smoothness),
            GlassTexture::Blocks => (&blocks, BLOCK),
            GlassTexture::Canvas => (&|p| Texture::Canvas.height(p), 4.0),
            GlassTexture::TinyLens => (&tiny_lens, LENS),
            GlassTexture::Loaded(t) => (&|p| t.height(p), f64::INFINITY),
        };
        // A quarter point per step of Smoothness. A repeating surface is measured over half its
        // period at most, farther across its rises and falls would cancel out, and Smoothness runs
        // evenly up to there.
        let least = 0.25f64.max(0.5 * pixel);
        let step =
            if period.is_finite() { least + (0.25 * period - least).max(0.0) * (smoothness - 1.0) / 14.0 } else { least.max(0.25 * smoothness) };
        let at = |dx: f64, dy: f64| height(Point::new(p.x + dx, p.y + dy));
        Vec2::new(at(step, 0.0) - at(-step, 0.0), at(0.0, step) - at(0.0, -step)) / (2.0 * step)
    }
}

/// The side (points) of Glass's blocks and of its tiny lenses.
const BLOCK: f64 = 10.0;
const LENS: f64 = 4.0;

/// Square glass blocks [`BLOCK`] across, flat on top with 2.5-point bevels.
fn blocks(p: Point) -> f64 {
    const BEVEL: f64 = 2.5;
    let to_edge = |v: f64| {
        let t = v.rem_euclid(BLOCK);
        t.min(BLOCK - t)
    };
    to_edge(p.x).min(to_edge(p.y)).min(BEVEL)
}

/// Tiny lenses [`LENS`] across in rows and columns, each a shallow dome.
fn tiny_lens(p: Point) -> f64 {
    let r = 0.5 * LENS;
    let off = |v: f64| v.rem_euclid(LENS) - r;
    let d2 = off(p.x).powi(2) + off(p.y).powi(2);
    0.5 * r * (1.0 - d2 / (r * r)).max(0.0)
}

/// The size of frosted glass's bumps per step of Smoothness (points).
const FROST_GRAIN: f64 = 1.5;

/// The slope of frosted glass at `p`: smooth noise in bumps `size` across, made of layers turned
/// against each other so no direction stands out. Its root mean square is 1 each way.
fn frosted_slope(p: Point, size: f64) -> Vec2 {
    const LAYERS: u64 = 3;
    // The root mean square of a layer's slope, in cells.
    const STEEP: f64 = 0.77;
    let mut sum = Vec2::ZERO;
    for layer in 0..LAYERS {
        let (sin, cos) = (0.4 + 1.1 * layer as f64).sin_cos();
        let (x, y) = ((cos * p.x + sin * p.y) / size, (cos * p.y - sin * p.x) / size);
        let g = noise_slope(SALT_FROST + layer, x, y);
        sum += Vec2::new(cos * g.x - sin * g.y, sin * g.x + cos * g.y);
    }
    sum / (STEEP * (LAYERS as f64).sqrt())
}

/// The slope at (`x`, `y`) of [`value_noise`] of pattern `salt` spread over -1..1.
fn noise_slope(salt: u64, x: f64, y: f64) -> Vec2 {
    let (Some(i), Some(j)) = (cell(x), cell(y)) else { return Vec2::ZERO };
    let (tx, ty) = (x - i as f64, y - j as f64);
    let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
    let rise = |t: f64| 6.0 * t * (1.0 - t);
    let at = |di: i64, dj: i64| rand(salt, i.wrapping_add(di), j.wrapping_add(dj), 0);
    let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    let twist = a - b - c + d;
    Vec2::new((b - a + twist * smooth(ty)) * rise(tx), (c - a + twist * smooth(tx)) * rise(ty)) * 2.0
}

/// The longest shift (points) Glass gives at `distortion` (0..20).
pub(super) fn glass_shift(distortion: f64) -> f64 {
    3.0 * distortion.clamp(0.0, 20.0)
}

/// The longest shift (points) Ocean Ripple gives for Ripple Size `size` (1..15) and Ripple
/// Magnitude `magnitude` (0..20).
pub(super) fn ripple_shift(size: f64, magnitude: f64) -> f64 {
    0.055 * magnitude.clamp(0.0, 20.0).powf(1.5) * (1.0 + size.clamp(1.0, 15.0))
}

/// How far (points) Diffuse Glow spreads the light (the σ of its blur).
pub(super) const GLOW_SPREAD: f64 = 10.0;

/// Glass: the object seen through a `texture` surface scaled by `scaling` (0.5..2), bent by
/// `distortion` (0..20) and smoothed by `smoothness` (1..15); `invert` turns the surface's heights
/// over.
#[allow(clippy::too_many_arguments)] // the effect's five options
pub(super) fn glass(
    px: &mut [[u8; 4]],
    w: usize,
    h: usize,
    space: &PixelSpace,
    distortion: f64,
    smoothness: f64,
    texture: &GlassTexture,
    scaling: f64,
    invert: bool,
) {
    let Some(place) = Place::new(space, w, h) else { return };
    if !(scaling.is_finite() && scaling > 0.0 && smoothness.is_finite()) {
        return;
    }
    // A slope of 1 shifts the object by this much.
    let gain = distortion.clamp(0.0, 20.0) * if matches!(texture, GlassTexture::Frosted) { 1.08 } else { 1.5 };
    let gain = if invert { -gain } else { gain };
    let (smoothness, pixel) = (smoothness.clamp(1.0, 15.0), place.px / scaling);
    bend(px, &place, glass_shift(distortion), |q| texture.slope(Point::new(q.x / scaling, q.y / scaling), smoothness, pixel) * gain);
}

/// Ocean Ripple: the object as if under rippling water. Patches that grow with `size` (1..15) take
/// their colors from up to [`ripple_shift`] away. The shift runs into the object, so near its left
/// side the colors come from the right and near its top from below.
pub(super) fn ocean_ripple(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, size: f64, magnitude: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    let most = ripple_shift(size, magnitude);
    // Patches are about twice as long across the direction they shift in as along it.
    let grown = (size.clamp(1.0, 15.0) / 9.0).powf(0.25);
    let (along, across) = (4.2 * grown, 8.0 * grown);
    let shift = |n: f64, at: f64, length: f64| {
        // Noise around the middle leaves the object in place.
        let n = 2.0 * n - 1.0;
        let n = (2.2 * (n.abs() - 0.12).max(0.0)).min(1.0).copysign(n);
        // How far across the object the pixel lies.
        let u = if length > 0.0 { (at / length + 0.5).clamp(0.0, 1.0) } else { 0.5 };
        n * most.min(length) * if n > 0.0 { 1.0 - u } else { u }
    };
    bend(px, &place, most * std::f64::consts::SQRT_2, |q| {
        Vec2::new(
            shift(value_noise(SALT_RIPPLE, q.x / along, q.y / across), q.x, space.size.x),
            shift(value_noise(SALT_RIPPLE + 1, q.x / across, q.y / along), q.y, space.size.y),
        )
    });
}

/// Diffuse Glow: the object as seen through a soft diffusion filter. Its light, on white paper
/// ([`tones`]) and spread over [`GLOW_SPREAD`], turns it white where it is brighter than a level
/// that `clear` (0..20) raises and `glow` (0..20) lowers. `graininess` (0..10) roughens the white
/// with grain.
pub(super) fn diffuse_glow(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, graininess: f64, glow: f64, clear: f64) {
    let (graininess, glow, clear) = (graininess.clamp(0.0, 10.0), glow.clamp(0.0, 20.0), clear.clamp(0.0, 20.0));
    if graininess == 0.0 && glow == 0.0 {
        return;
    }
    let Some(place) = Place::new(space, w, h) else { return };
    let tones = tones(px, w, space, &place);
    // The mean light around each pixel, of the pixels that have any.
    let spread = |value: &dyn Fn([u8; 3]) -> f32| {
        let mut plane: Vec<f32> = tones.iter().map(|t| t.map_or(0.0, value)).collect();
        blur_plane(&mut plane, w, h, GLOW_SPREAD / place.px);
        plane
    };
    let light = spread(&|c| c.iter().map(|v| f32::from(*v)).sum::<f32>() / 765.0);
    let share = spread(&|_| 1.0);
    let steep = 2.75 * (glow / 8.0).min(1.0);
    let from = 0.2 + 0.02 * clear - 0.0145 * glow;
    let grain = 0.025 * graininess;
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let i = y * w + x;
        let mean = match (light.get(i), share.get(i)) {
            (Some(l), Some(s)) if *s > 0.0 => f64::from(l / s),
            _ => 0.0,
        };
        let white = (steep * (mean - from)).clamp(0.0, 1.0) + grain * cell_noise(SALT_GLOW, place.at(x, y), 1.0, 0);
        let white = white.clamp(0.0, 1.0) as f32;
        *p = premultiply(straight(*p).map(|v| v + (1.0 - v) * white), f32::from(p[3]) / 255.0);
    });
}

/// Give each pixel the color of the one `shift(q)` away (document units; `q` its center relative to
/// the object's center, the shift capped at `most`). A pixel keeps its coverage: where the shift
/// leads out of the object or to a much fainter part of it, half of it is tried, then a quarter,
/// and then the pixel keeps its color.
fn bend(px: &mut [[u8; 4]], place: &Place, most: f64, shift: impl Fn(Point) -> Vec2) {
    if !(most.is_finite() && most > 0.0) {
        return;
    }
    let src = px.to_vec();
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let d = shift(q);
        if !(d.x.is_finite() && d.y.is_finite()) {
            return;
        }
        let d = d * (most / d.hypot().max(most));
        let solid = |s: &&[u8; 4]| u16::from(s[3]) * 2 >= u16::from(p[3]);
        let Some(s) = [1.0, 0.5, 0.25].iter().find_map(|part| src.get(place.index(q + d * *part)?).filter(solid)) else { return };
        *p = if s[3] == p[3] { *s } else { premultiply(straight(*s), f32::from(p[3]) / 255.0) };
    });
}

/// Move the object's content by `shift(q)` (document units; `q` a pixel's centre relative to the
/// object's centre, its length capped at `most`): each pixel takes the colour `shift` away from it,
/// interpolated between pixels, transparent beyond the raster.
pub(super) fn displace(px: &mut [[u8; 4]], w: usize, h: usize, place: &Place, most: f64, shift: impl Fn(Point) -> Vec2) {
    if !(most.is_finite() && most > 0.0) {
        return;
    }
    let src = px.to_vec();
    place.each(px, |x, y, p| {
        let q = place.at(x, y);
        let d = shift(q);
        if !(d.x.is_finite() && d.y.is_finite()) {
            return;
        }
        let len = d.hypot();
        let d = if len > most { d * (most / len) } else { d };
        let s = place.to_px * (q + d);
        *p = sample(&src, w, h, s.x - 0.5, s.y - 0.5);
    });
}

/// The premultiplied colour at (`x`, `y`) of `w` × `h` pixels (pixel centres at whole
/// coordinates), interpolated between the four around it, transparent outside.
fn sample(src: &[[u8; 4]], w: usize, h: usize, x: f64, y: f64) -> [u8; 4] {
    if !(x.is_finite() && y.is_finite()) {
        return [0; 4];
    }
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    // Inside the raster, read the two adjacent pixels in each row together.
    let rows = if x0 >= 0.0 && y0 >= 0.0 && x0 + 1.0 < w as f64 && y0 + 1.0 < h as f64 {
        let i = y0 as usize * w + x0 as usize;
        src.get(i..i + 2).zip(src.get(i + w..i + w + 2))
    } else {
        None
    };
    let at = |i: f64, j: f64| -> [f64; 4] {
        if i < 0.0 || j < 0.0 || i >= w as f64 || j >= h as f64 {
            return [0.0; 4];
        }
        src.get(j as usize * w + i as usize).map_or([0.0; 4], |p| p.map(f64::from))
    };
    let (a, b, c, d) = match rows {
        Some(([a, b], [c, d])) => (a.map(f64::from), b.map(f64::from), c.map(f64::from), d.map(f64::from)),
        _ => (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0)),
    };
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bottom = c[k] + (d[k] - c[k]) * fx;
        (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displacement_samples_keep_interior_and_transparent_border_values() {
        let pixels = [[4, 8, 12, 16], [20, 24, 28, 32], [36, 40, 44, 48], [52, 56, 60, 64]];
        assert_eq!(sample(&pixels, 2, 2, 0.25, 0.5), [24, 28, 32, 36]);
        assert_eq!(sample(&pixels, 2, 2, 1.5, 0.5), [18, 20, 22, 24]);
        assert_eq!(sample(&pixels, 2, 2, -0.5, 0.0), [2, 4, 6, 8]);
        assert_eq!(sample(&pixels[..3], 2, 2, 0.5, 0.5), [15, 18, 21, 24]);
        assert_eq!(sample(&pixels, 2, 2, f64::NAN, 0.0), [0; 4]);
    }
}
