//! Texture › Grain, Stained Glass and Texturizer (Craquelure, Mosaic Tiles and Patchwork are in
//! [`super::plaster`]).
//!
//! Like the Pixelate filters' patterns, theirs (grain, panes and the
//! Texturizer's surfaces, all generated here, no image files) lie in document space around the
//! object's centre: the same at any zoom or resolution, moving with the object, and the same on
//! every redraw (hash noise of the pattern's cell indices). Surfaces in relief are height fields
//! whose slopes, taken in document units, are lit from one side.

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::sync::Arc;

use craft_geom::{Affine, Point, Vec2};

use super::canvas;
use super::loaded::{LOADED, LoadedTexture, texture};
use super::pixelate::{AROUND, Around, Panes, Place, cell, gap, pane_reach, rand, value_noise};
use super::{PixelSpace, blur_plane, pick};

/// Grain's types, in its Grain Type menu's order: (label, parameter value).
pub const GRAIN_TYPES: [(&str, &str); 10] = [
    ("Regular", "regular"),
    ("Soft", "soft"),
    ("Sprinkles", "sprinkles"),
    ("Clumped", "clumped"),
    ("Contrasty", "contrasty"),
    ("Enlarged", "enlarged"),
    ("Stippled", "stippled"),
    ("Horizontal", "horizontal"),
    ("Vertical", "vertical"),
    ("Speckle", "speckle"),
];

/// A Grain type ([`GRAIN_TYPES`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grain {
    Regular,
    Soft,
    Sprinkles,
    Clumped,
    Contrasty,
    Enlarged,
    Stippled,
    Horizontal,
    Vertical,
    Speckle,
}

impl Grain {
    const ALL: [Grain; 10] = [
        Grain::Regular,
        Grain::Soft,
        Grain::Sprinkles,
        Grain::Clumped,
        Grain::Contrasty,
        Grain::Enlarged,
        Grain::Stippled,
        Grain::Horizontal,
        Grain::Vertical,
        Grain::Speckle,
    ];

    /// The type of Grain Type `value` (a [`GRAIN_TYPES`] value, any case); Regular otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&GRAIN_TYPES, &Self::ALL, value, Grain::Regular)
    }
}

/// Texturizer's textures, in its Texture menu's order: (label, parameter value).
pub const TEXTURES: [(&str, &str); 4] = [("Brick", "brick"), ("Burlap", "burlap"), ("Canvas", "canvas"), ("Sandstone", "sandstone")];

/// Texturizer's Texture menu once a texture is loaded: [`TEXTURES`], then the loaded one.
pub const TEXTURES_LOADED: [(&str, &str); 5] =
    [("Brick", "brick"), ("Burlap", "burlap"), ("Canvas", "canvas"), ("Sandstone", "sandstone"), ("Loaded Texture", LOADED)];

/// A Texturizer surface ([`TEXTURES`]), made in code or loaded from an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Texture {
    Brick,
    Burlap,
    Canvas,
    Sandstone,
    /// An image the user loaded ([`LoadedTexture`]).
    Loaded(Arc<LoadedTexture>),
}

impl Texture {
    const ALL: [Texture; 4] = [Texture::Brick, Texture::Burlap, Texture::Canvas, Texture::Sandstone];

    /// The texture of `value` (a [`TEXTURES`] value, any case); Canvas otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&TEXTURES, &Self::ALL, value, Texture::Canvas)
    }

    /// The texture of `value` with `stored` the effect's `textureImage`: the loaded texture for
    /// [`LOADED`] (any case) when `stored` holds one, else as [`Texture::parse`].
    pub fn parse_with(value: &str, stored: Option<&str>) -> Self {
        match stored.filter(|_| value.eq_ignore_ascii_case(LOADED)).and_then(texture) {
            Some(t) => Texture::Loaded(t),
            None => Self::parse(value),
        }
    }

    /// The surface's height at `p` (points at 100 %), in points: slopes of about 1 at most.
    pub(super) fn height(&self, p: Point) -> f64 {
        match self {
            Texture::Brick => brick(p),
            Texture::Burlap => weave(p, 7.0, true),
            Texture::Canvas => weave(p, 4.0, false),
            Texture::Sandstone => sandstone(p),
            Texture::Loaded(t) => t.height(p),
        }
    }
}

/// Texturizer's light directions, in its Light menu's order: (label, parameter value).
pub const LIGHT_DIRECTIONS: [(&str, &str); 8] = [
    ("Bottom", "bottom"),
    ("Bottom Left", "bottomLeft"),
    ("Left", "left"),
    ("Top Left", "topLeft"),
    ("Top", "top"),
    ("Top Right", "topRight"),
    ("Right", "right"),
    ("Bottom Right", "bottomRight"),
];

/// Where a surface is lit from ([`LIGHT_DIRECTIONS`]), on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Bottom,
    BottomLeft,
    Left,
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
}

impl Light {
    pub(super) const ALL: [Light; 8] =
        [Light::Bottom, Light::BottomLeft, Light::Left, Light::TopLeft, Light::Top, Light::TopRight, Light::Right, Light::BottomRight];

    /// The direction of `value` (a [`LIGHT_DIRECTIONS`] value, any case); Top otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&LIGHT_DIRECTIONS, &Self::ALL, value, Light::Top)
    }

    /// The unit vector towards the light (document axes, y down).
    pub(super) fn toward(self) -> Vec2 {
        let d = FRAC_1_SQRT_2;
        match self {
            Light::Bottom => Vec2::new(0.0, 1.0),
            Light::BottomLeft => Vec2::new(-d, d),
            Light::Left => Vec2::new(-1.0, 0.0),
            Light::TopLeft => Vec2::new(-d, -d),
            Light::Top => Vec2::new(0.0, -1.0),
            Light::TopRight => Vec2::new(d, -d),
            Light::Right => Vec2::new(1.0, 0.0),
            Light::BottomRight => Vec2::new(d, d),
        }
    }
}

/// Seeds of the Texture filters' patterns (Pixelate's use smaller salts, the filters of
/// [`super::plaster`] ones of their own).
const SALT_GRAIN: u64 = 72;
const SALT_GLASS: u64 = 104;
const SALT_SURFACE: u64 = 112;

/// A pixel's straight colour (0..1).
pub(super) fn straight(p: [u8; 4]) -> [f32; 3] {
    let a = f32::from(p[3]);
    [p[0], p[1], p[2]].map(|v| if a > 0.0 { (f32::from(v) / a).min(1.0) } else { 0.0 })
}

/// The pixel of straight colour `c` at coverage `alpha` (0..1), premultiplied.
pub(super) fn premultiply(c: [f32; 3], alpha: f32) -> [u8; 4] {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round();
    let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * a).round().min(a) as u8);
    [r, g, b, a as u8]
}

/// How a surface whose height rises along `slope` (height per length) faces a light from
/// `toward`: 0 flat, positive facing it, negative turned away.
fn facing(slope: Vec2, toward: Vec2) -> f64 {
    -slope.dot(toward)
}

/// The share of a pixel `px` wide that lies within `d` of a line (negative `d`: beyond it).
fn cover(d: f64, px: f64) -> f64 {
    (d / px + 0.5).clamp(0.0, 1.0)
}

/// The luma of colour `c` (Rec. 601 weights).
pub(super) fn luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// Strict distance ordering, with the original hypot comparison at rounding/tie boundaries.
fn distance_less(a2: f64, b2: f64, exact: impl FnOnce() -> (f64, f64)) -> bool {
    // Cell distances are small and finite. Preserve hypot's ordering at rounding/tie
    // boundaries, without computing it for every candidate of every pixel.
    if b2.is_finite() && (a2 - b2).abs() <= 8.0 * f64::EPSILON * (a2 + b2) {
        let (a, b) = exact();
        a < b
    } else {
        a2 < b2
    }
}

/// The two random points nearest to (`u`, `v`) (in cells), `point(i, j)` being cell (`i`, `j`)'s,
/// found among the cells [`AROUND`] the one holding it.
pub(super) fn nearest_two(u: f64, v: f64, around: &mut Around<Point>, point: impl Fn(i64, i64) -> Point) -> Option<(Point, Point)> {
    let (i, j) = (cell(u)?, cell(v)?);
    let mut best: [(f64, Option<Point>); 2] = [(f64::INFINITY, None); 2];
    for (k, (di, dj)) in AROUND.iter().enumerate() {
        // A cell farther than the second point so far can't hold a nearer one.
        let (gx, gy) = (gap(i.wrapping_add(*di), u), gap(j.wrapping_add(*dj), v));
        let exact = |p: Option<Point>| p.map_or(f64::INFINITY, |p| (p.x - u).hypot(p.y - v));
        if !distance_less(gx * gx + gy * gy, best[1].0, || (gx.hypot(gy), exact(best[1].1))) {
            continue;
        }
        let Some(p) = around.get((i, j), k, &point) else { continue };
        let d2 = (p.x - u) * (p.x - u) + (p.y - v) * (p.y - v);
        if distance_less(d2, best[0].0, || (exact(Some(p)), exact(best[0].1))) {
            best = [(d2, Some(p)), best[0]];
        } else if distance_less(d2, best[1].0, || (exact(Some(p)), exact(best[1].1))) {
            best[1] = (d2, Some(p));
        }
    }
    Some((best[0].1?, best[1].1?))
}

/// How far (`u`, `v`) lies from the border between the cells of `near` and `next` (its nearest
/// points, [`nearest_two`]), and the way away from it (unit), in cells.
pub(super) fn edge(u: f64, v: f64, near: Point, next: Point) -> (f64, Vec2) {
    let q = Point::new(u, v);
    let apart = near - next;
    let len = apart.hypot();
    if !(len.is_finite() && len > 1e-12) {
        return (0.0, Vec2::ZERO);
    }
    (((q - next).hypot2() - (q - near).hypot2()) / (2.0 * len), apart / len)
}

/// The object's straight luminance (0..1) softened by a Gaussian of `sigma` pixels, weighted by
/// coverage so the transparency around it doesn't darken its edges.
pub(super) struct Tones {
    v: Vec<f32>,
    w: usize,
    h: usize,
}

impl Tones {
    pub(super) fn new(px: &[[u8; 4]], w: usize, h: usize, sigma: f64) -> Self {
        let mut l: Vec<f32> = px.iter().map(|p| luma([p[0], p[1], p[2]].map(f32::from)) / 255.0).collect();
        let mut a: Vec<f32> = px.iter().map(|p| f32::from(p[3]) / 255.0).collect();
        blur_plane(&mut l, w, h, sigma);
        blur_plane(&mut a, w, h, sigma);
        for (l, a) in l.iter_mut().zip(a) {
            *l = if a > 1e-4 { (*l / a).clamp(0.0, 1.0) } else { 0.0 };
        }
        Self { v: l, w, h }
    }

    pub(super) fn get(&self, x: usize, y: usize) -> f64 {
        let (x, y) = (x.min(self.w.saturating_sub(1)), y.min(self.h.saturating_sub(1)));
        self.v.get(y * self.w + x).map_or(0.0, |v| f64::from(*v))
    }
}

/// A random value in [-1, 1) for the `size`-point cell holding `q`; `k` picks one of several.
pub(super) fn cell_noise(salt: u64, q: Point, size: f64, k: u64) -> f64 {
    match (cell(q.x / size), cell(q.y / size)) {
        (Some(i), Some(j)) => 2.0 * rand(salt, i, j, k) - 1.0,
        _ => 0.0,
    }
}

/// [`value_noise`] in [-1, 1) over cells `size` points wide.
pub(super) fn smooth_noise(salt: u64, q: Point, size: f64) -> f64 {
    2.0 * value_noise(salt, q.x / size, q.y / size) - 1.0
}

/// Grain: noise of `kind` over the object in 1-point grains (2 for Enlarged, clumps for Clumped),
/// as strong as `intensity` (0..100); `contrast` (0..100, 50 leaves it) sets the image's
/// contrast. Sprinkles and Stippled use the background colour, white.
pub(super) fn grain(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, intensity: f64, contrast: f64, kind: Grain) {
    let Some(place) = Place::new(space, w, h) else { return };
    let a = (intensity / 100.0).clamp(0.0, 1.0);
    let k = (0.5 + contrast / 100.0).clamp(0.5, 1.5) as f32;
    let s = SALT_GRAIN;
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let mut c = straight(*p).map(|v| (v - 0.5) * k + 0.5);
        let chance = 0.5 * (cell_noise(s, q, 1.0, 3) + 1.0);
        match kind {
            Grain::Regular => add(&mut c, |ch| cell_noise(s, q, 1.0, ch), 0.5 * a),
            Grain::Soft => add(&mut c, |ch| smooth_noise(s + ch, q, 1.0), 0.4 * a),
            Grain::Clumped => add(&mut c, |ch| 0.65 * smooth_noise(s + ch, q, 3.0) + 0.35 * cell_noise(s, q, 1.0, ch), 0.6 * a),
            Grain::Enlarged => add(&mut c, |ch| 0.5 * (smooth_noise(s + ch, q, 2.0) + cell_noise(s, q, 2.0, ch)), 0.5 * a),
            Grain::Contrasty => {
                c = c.map(|v| (v - 0.5) * 1.4 + 0.5);
                add(&mut c, |_| cell_noise(s, q, 1.0, 4), 0.6 * a);
            }
            Grain::Horizontal | Grain::Vertical => {
                // Streaks one point thick: a value per row (column) drifting along it.
                let (along, across) = if kind == Grain::Horizontal { (q.x, q.y) } else { (q.y, q.x) };
                let line = cell(across).unwrap_or(0);
                let n = 0.6 * (2.0 * rand(s, 0, line, 6) - 1.0) + 0.4 * (2.0 * value_noise(s + 7, along / 12.0, line as f64) - 1.0);
                add(&mut c, |_| n, 0.5 * a);
            }
            Grain::Sprinkles => {
                if chance < 0.35 * a {
                    c = c.map(|v| v + (1.0 - v) * 0.9);
                }
            }
            Grain::Speckle => {
                if chance < 0.25 * a {
                    c = c.map(|v| v * 0.25);
                } else {
                    add(&mut c, |_| cell_noise(s, q, 1.0, 5), 0.1 * a);
                }
            }
            Grain::Stippled => {
                // Dots of the colour where it is dark, the background between them.
                let dots = f64::from(1.0 - luma(c).clamp(0.0, 1.0)) * (0.35 + 0.65 * a);
                c = if chance < dots { c.map(|v| v * 0.6) } else { [1.0; 3] };
            }
        }
        *p = premultiply(c, f32::from(p[3]) / 255.0);
    });
}

/// Add noise `n(channel)` (-1..1) times `amount` to colour `c`.
fn add(c: &mut [f32; 3], n: impl Fn(u64) -> f64, amount: f64) {
    for (ch, v) in c.iter_mut().enumerate() {
        *v += (amount * n(ch as u64)) as f32;
    }
}

/// How far apart (points) Stained Glass's panes lie at `cell_size`.
fn glass_pitch(cell_size: f64) -> f64 {
    2.0 * cell_size + 2.0
}

/// How far (points) from a pixel the content that decides Stained Glass's lies.
pub(super) fn glass_reach(cell_size: f64) -> f64 {
    pane_reach(glass_pitch(cell_size))
}

/// The point of Stained Glass's pane (`i`, `j`), in panes: rows of panes half a pane apart, so that
/// most have six sides, each point a little off at random.
fn glass_point(i: i64, j: i64) -> Point {
    let row = if j.rem_euclid(2) == 0 { 0.25 } else { -0.25 };
    let off = |k: u64| rand(SALT_GLASS, i, j, k) - 0.5;
    Point::new(i as f64 + 0.5 + row + 0.5 * off(0), j as f64 + 0.5 + 0.7 * off(1))
}

/// Half the lead's width (points) per step of Stained Glass's Border Thickness, and the most of a
/// pane's pitch it takes.
const LEAD: f64 = 0.4;
const LEAD_MOST: f64 = 0.35;
/// How much a step of Stained Glass's Light Intensity adds to the center of the object.
const GLASS_LIGHT: f64 = 0.106;
/// How far from the center the light fades out, as a share of the shorter side of the object's bounds.
const GLASS_LIGHT_SPREAD: f64 = 0.445;

/// Stained Glass: the object as panes of single colors a little over twice `cell_size` apart, leaded
/// in the foreground color (black) between them and along the object's bounds, 0.8 points wide per
/// step of `border` (1..20). A light behind its center adds up to `light` (0..10) and fades out
/// towards the sides. The object keeps its outline.
pub(super) fn stained_glass(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, cell_size: f64, border: f64, light: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    if !(cell_size.is_finite() && cell_size > 0.0 && border.is_finite()) {
        return;
    }
    let pitch = glass_pitch(cell_size);
    let half = (LEAD * border).clamp(0.0, LEAD_MOST * pitch);
    let light = GLASS_LIGHT * light.clamp(0.0, 10.0);
    let bounds = Some(space.size / 2.0).filter(|s| s.is_finite() && s.x > 0.0 && s.y > 0.0);
    let mut panes = Panes::new(px, &place, pitch);
    let mut around = Around::new();
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (u, v) = (q.x / pitch, q.y / pitch);
        let Some((near, next)) = nearest_two(u, v, &mut around, glass_point) else { return };
        let mut border = edge(u, v, near, next).0 * pitch;
        let mut glow = 0.0;
        if let Some(s) = bounds {
            let (dx, dy) = (q.x.abs() - s.x, q.y.abs() - s.y);
            let distance = if dx <= 0.0 && dy <= 0.0 { -dx.max(dy) } else { dx.max(0.0).hypot(dy.max(0.0)) };
            border = border.min(distance);
            glow = light * (1.0 - q.to_vec2().hypot() / (2.0 * GLASS_LIGHT_SPREAD * s.x.min(s.y))).max(0.0);
        }
        let glass = 1.0 - cover(half - border, place.px) as f32;
        let c = panes.color(near).unwrap_or_else(|| straight(*p));
        *p = premultiply(c.map(|v| (v + glow as f32).min(1.0) * glass), f32::from(p[3]) / 255.0);
    });
}

/// Brick in stretcher bond (bricks 20 × 8 points, 1.5-point mortar): each brick raised with
/// 1-point bevels and a little higher or lower than the next, rough faced, the mortar sandy.
fn brick(p: Point) -> f64 {
    const LENGTH: f64 = 20.0;
    const COURSE: f64 = 8.0;
    const MORTAR: f64 = 1.5;
    let Some(row) = cell(p.y / COURSE) else { return 0.0 };
    let x = p.x + if row.rem_euclid(2) == 1 { 0.5 * LENGTH } else { 0.0 };
    let Some(col) = cell(x / LENGTH) else { return 0.0 };
    let (fx, fy) = (x - col as f64 * LENGTH, p.y - row as f64 * COURSE);
    let edge = fx.min(LENGTH - fx).min(fy).min(COURSE - fy) - 0.5 * MORTAR;
    if edge <= 0.0 {
        return 0.2 * value_noise(SALT_SURFACE, p.x / 0.6, p.y / 0.6);
    }
    edge.min(1.0) + 0.4 * rand(SALT_SURFACE, col, row, 2) + 0.3 * value_noise(SALT_SURFACE + 1, p.x / 1.5, p.y / 1.5)
}

/// A plain weave of threads `period` points apart, each passing over one thread and under the
/// next; `coarse` threads (burlap) wander and are hairy, fine ones (canvas) are even.
fn weave(p: Point, period: f64, coarse: bool) -> f64 {
    let (wander, hair) = if coarse { (0.35, 0.35) } else { (0.08, 0.12) };
    let drift = |salt: u64, t: f64| wander * (2.0 * value_noise(salt, t / (4.0 * period), 0.5) - 1.0);
    let x = p.x / period + drift(SALT_SURFACE + 3, p.y);
    let y = p.y / period + drift(SALT_SURFACE + 4, p.x);
    let (Some(i), Some(j)) = (cell(x), cell(y)) else { return 0.0 };
    let (fx, fy) = (x - i as f64, y - j as f64);
    // Each thread is round across and rises and falls along its length, over one crossing thread
    // and under the next; the higher of the two threads shows.
    let profile = |t: f64| (PI * t).sin().max(0.0).sqrt();
    let over = if i.wrapping_add(j).rem_euclid(2) == 0 { 0.5 } else { -0.5 };
    let down = profile(fx) * (0.5 + over * (PI * fy).sin());
    let across = profile(fy) * (0.5 - over * (PI * fx).sin());
    let thread = down.max(across);
    let fibres = hair * value_noise(SALT_SURFACE + 5, p.x / (0.25 * period), p.y / (0.25 * period));
    (thread + fibres) * period / PI
}

/// Sandstone: four octaves of smooth noise (8 down to 1 point) over a fine sandy grain.
fn sandstone(p: Point) -> f64 {
    let (mut h, mut size, mut amp) = (0.0, 8.0, 1.6);
    for octave in 0..4 {
        h += amp * value_noise(SALT_SURFACE + 8 + octave, p.x / size, p.y / size);
        size *= 0.5;
        amp *= 0.5;
    }
    h + 0.06 * cell_noise(SALT_SURFACE + 12, p, 0.5, 0)
}

/// Texturizer: the object on a `texture` surface scaled by `scaling` (0.5..2), in relief as
/// strong as `relief` (0..50) and lit from `light`; `invert` turns the surface's heights over, and
/// `basis` carries the surface through a later Transform effect.
pub(super) fn texturizer_with_basis(
    px: &mut [[u8; 4]],
    w: usize,
    h: usize,
    space: &PixelSpace,
    texture: &Texture,
    (scaling, relief, light, invert): (f64, f64, Light, bool),
    basis: Affine,
) {
    let Some(mut place) = Place::new(space, w, h) else { return };
    if !(scaling.is_finite() && scaling > 0.0) {
        return;
    }
    // Slopes over a quarter point of the texture each way (half a point of Canvas's threads), or
    // half a pixel where pixels are larger.
    let threads = matches!(texture, Texture::Canvas).then(canvas::tile);
    let step = if threads.is_some() { 0.5f64 } else { 0.25 }.max(0.5 * place.px / scaling);
    let inverse = basis.inverse();
    if basis != Affine::IDENTITY {
        place.to_rel = inverse * place.to_rel;
    }
    // Keep measuring the slopes along page axes, where the light direction is defined.
    let dx = (inverse * Point::new(step, 0.0)).to_vec2();
    let dy = (inverse * Point::new(0.0, step)).to_vec2();
    let strength = 0.05 * relief.clamp(0.0, 50.0) * if invert { -1.0 } else { 1.0 };
    let toward = light.toward();
    let (ahead, behind) = (dx * toward.x + dy * toward.y, -(dx * toward.x + dy * toward.y));
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let t = Point::new(q.x / scaling, q.y / scaling);
        if !(t.x.is_finite() && t.y.is_finite()) {
            return;
        }
        let light = if let Some(threads) = threads {
            threads.height(t + behind) - threads.height(t + ahead)
        } else {
            let (left, right, up, down) = (texture.height(t - dx), texture.height(t + dx), texture.height(t - dy), texture.height(t + dy));
            let slope = Vec2::new(right - left, down - up) / (2.0 * step);
            // Ridges catch some light from any side and hollows stay in shade, so the surface shows
            // whichever way it runs.
            let ridge = (texture.height(t) - 0.25 * (left + right + up + down)) / step;
            facing(slope, toward) + ridge
        };
        // The relief adds the same light to every color and channel.
        let light = Some(strength * light).filter(|l| l.is_finite()).unwrap_or(0.0) as f32;
        *p = premultiply(straight(*p).map(|v| v + light), f32::from(p[3]) / 255.0);
    });
}

#[cfg(test)]
mod nearest_tests {
    use super::*;

    /// Compare with all 25 candidates, without the production distance-pruning shortcut.
    fn brute_force(u: f64, v: f64, point: &impl Fn(i64, i64) -> Point) -> Option<(Point, Point)> {
        let (i, j) = (cell(u)?, cell(v)?);
        let mut candidates: Vec<_> = AROUND
            .iter()
            .map(|(di, dj)| {
                let p = point(i.wrapping_add(*di), j.wrapping_add(*dj));
                ((p.x - u).hypot(p.y - v), p)
            })
            .collect();
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        Some((candidates.first()?.1, candidates.get(1)?.1))
    }

    #[test]
    fn nearest_points_match_all_candidates_at_cell_and_rounding_boundaries() {
        let mut queries = vec![];
        for y in -20..=20 {
            for x in -24..=24 {
                queries.push((f64::from(x) / 13.0, f64::from(y) / 11.0));
            }
        }
        queries.extend([
            (0.0, 0.0),
            (0.5, 0.5),
            (1.0 - f64::EPSILON, -1.0),
            (1.0 + f64::EPSILON, -1.0 - f64::EPSILON),
            (4.0e6, -4.0e6),
            (1.0e14 + 0.25, -1.0e14 + 0.5),
            (f64::INFINITY, 0.0),
            (f64::NAN, 0.0),
        ]);
        for pattern in 0..3 {
            let point = |i: i64, j: i64| match pattern {
                0 => super::super::pixelate::jittered(SALT_GLASS, i, j, 1.0),
                1 => Point::new(i as f64 + 0.5, j as f64 + 0.5),
                _ => Point::new(i as f64, j as f64),
            };
            let mut around = Around::new();
            for &(u, v) in &queries {
                assert_eq!(nearest_two(u, v, &mut around, point), brute_force(u, v, &point), "pattern {pattern} at ({u}, {v})");
            }
        }
    }
}
