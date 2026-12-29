//! Effect › Brush Strokes (Accented Edges, Angled Strokes, Crosshatch, Dark Strokes, Ink Outlines,
//! Spatter, Sprayed Strokes, Sumi-e).
//!
//! The filters work on a grid of cells about a point across ([`Grid`]) laid out from the object's
//! center, so they look the same at any resolution, and they keep the object's coverage. A brush
//! stroke is a median along a line one cell wide: it clears detail thinner than the stroke is long
//! and leaves flat color as it is. Dark Strokes, Ink Outlines and Sumi-e then stretch the
//! object's tones, so a share of it becomes black and a share as light as its hues allow. Spatter
//! and Sprayed Strokes move whole cells by noise.
//!
//! [`Smear`] is the older stroke, an average along a segment, that the Artistic and Sketch filters
//! paint with.

use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

use craft_geom::{Point, Vec2};

use super::pixelate::{Place, cell, rand, value_noise};
use super::sketch::{finest, speck};
use super::sketch_relief::{paint, start};
use super::strokegrid::{AROUND, Grid, brightest, byte, toned};
use super::texture::smooth_noise;
use super::{PixelSpace, gaussian, pick, to16};

const SALT_SPATTER: u64 = 176;
const SALT_SPRAYED: u64 = 184;

/// Sprayed Strokes' stroke directions, in its Stroke Direction menu's order: (label, parameter
/// value).
pub const STROKE_DIRECTIONS: [(&str, &str); 4] =
    [("Right Diagonal", "rightDiagonal"), ("Horizontal", "horizontal"), ("Left Diagonal", "leftDiagonal"), ("Vertical", "vertical")];

/// The way Sprayed Strokes are painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeDirection {
    RightDiagonal,
    Horizontal,
    LeftDiagonal,
    Vertical,
}

impl StrokeDirection {
    pub(super) const ALL: [StrokeDirection; 4] =
        [StrokeDirection::RightDiagonal, StrokeDirection::Horizontal, StrokeDirection::LeftDiagonal, StrokeDirection::Vertical];

    /// The direction of `value` (a [`STROKE_DIRECTIONS`] value, any case); Right Diagonal
    /// otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&STROKE_DIRECTIONS, &Self::ALL, value, StrokeDirection::RightDiagonal)
    }

    /// The unit vector along the strokes (document axes, y down).
    pub(super) fn along(self) -> Vec2 {
        match self {
            StrokeDirection::RightDiagonal => RIGHT,
            StrokeDirection::Horizontal => Vec2::new(1.0, 0.0),
            StrokeDirection::LeftDiagonal => LEFT,
            StrokeDirection::Vertical => Vec2::new(0.0, 1.0),
        }
    }
}

/// Along a right diagonal stroke, rising to the right (y down).
pub(super) const RIGHT: Vec2 = Vec2::new(FRAC_1_SQRT_2, -FRAC_1_SQRT_2);
/// Along a left diagonal stroke, falling to the right.
pub(super) const LEFT: Vec2 = Vec2::new(FRAC_1_SQRT_2, FRAC_1_SQRT_2);

/// The most samples a stroke averages, whatever its length.
const MAX_SAMPLES: usize = 16;

/// The share of its length by which a stroke is shifted along itself at random, at most.
const JITTER: f64 = 0.25;

/// How soft (points, the σ) the tones are that decide which strokes a pixel gets.
pub(super) const TONE_SOFTNESS: f64 = 1.0;

/// A pixel at 72 ppi (points): how far the neighbours of the Sobel operator and of sampling
/// between pixels add to a filter's reach.
pub(super) const MARGIN: f64 = 1.0;

/// How far (document units) strokes `len` long reach: half their length, their random shift,
/// three times the upper bound on the prefilter sigma, and a margin for interpolation.
pub(super) fn stroke_reach(len: f64) -> f64 {
    let len = if len.is_finite() { len.max(0.0) } else { 0.0 };
    (0.5 + JITTER + 1.5 / (MAX_SAMPLES - 1) as f64) * len + MARGIN
}

/// The widest a [`Grid`] cell gets where it holds more than one pixel, on its diagonal (points).
const CELL: f64 = 2.0;

/// The cells by which a partly covered cell's color is settled when the grid is made.
const SETTLE_CELLS: f64 = 2.0;

/// The cells Accented Edges looks across at any size: a band is two cells wide at least, and each
/// of its two squares reaches up to half a cell further than its size in points.
pub(super) const ACCENT_CELLS: f64 = SETTLE_CELLS + 2.0;

/// The cells Spatter and Sprayed Strokes look across at any size: a shift ends on a whole cell.
pub(super) const SCATTER_CELLS: f64 = SETTLE_CELLS + 1.0;

/// The cells that `passes` layers of diagonal strokes look across at any size, each layer rounded
/// to whole cells, averaged and brought out against the cells [`BEYOND`].
pub(super) fn diagonal_cells(passes: u32) -> f64 {
    SETTLE_CELLS + 4.0 * f64::from(passes)
}

/// How far Accented Edges reaches for Edge Width `width` and Smoothness `smoothness`: the edges'
/// square and the smoothing's, corner to corner.
pub(super) fn accent_reach(width: f64, smoothness: f64) -> f64 {
    FRAC_1_SQRT_2 * (width.clamp(1.0, 14.0) + 1.0 + smoothness.clamp(1.0, 15.0)) + 2.0 * CELL
}

/// How far `passes` layers of diagonal strokes `len` long reach, each brought out against its
/// neighbors, with the softened tones they are chosen by.
pub(super) fn diagonal_reach(len: f64, passes: u32) -> f64 {
    let len = if len.is_finite() { len.max(0.0) } else { 0.0 };
    f64::from(passes) * (FRAC_1_SQRT_2 * len + 2.0 * CELL) + CELL
}

/// The length of Crosshatch's strokes in each pass, as a share of its Stroke Length.
const HATCH_PASSES: [f64; 3] = [0.8, 1.1, 1.4];

/// How far Crosshatch reaches in `passes` passes at Stroke Length `len`.
pub(super) fn crosshatch_reach(len: f64, passes: u32) -> f64 {
    let len = if len.is_finite() { len.max(0.0) } else { 0.0 };
    HATCH_PASSES.iter().take(passes.clamp(1, 3) as usize).map(|share| FRAC_1_SQRT_2 * share * len + 2.0 * CELL).sum::<f64>() + CELL
}

/// The cells Ink Outlines and Sumi-e look across at any size, besides their strokes: the edges and
/// the surroundings they are found against, softened tones and the settled cells.
pub(super) const INK_CELLS: f64 = SETTLE_CELLS + 8.0;

/// How far Dark Strokes, Ink Outlines (its strokes `len` long) and Sumi-e (its outlines as `width`
/// and `pressure` say) carry the object's colors.
pub(super) fn dark_carry() -> f64 {
    diagonal_reach(LIGHT_LENGTH, 1)
}

pub(super) fn ink_carry(len: f64) -> f64 {
    diagonal_reach(INK_LENGTH * len, 1) + 3.0 * CELL
}

pub(super) fn sumi_carry(width: f64, pressure: f64) -> f64 {
    diagonal_reach(SUMI_LENGTH, 1) + FRAC_1_SQRT_2 * sumi_outline(width, pressure) + 2.0 * CELL
}

/// The longest shift (points) Spatter gives along each axis at Spray Radius `radius` (0..25).
fn spatter_shift(radius: f64) -> f64 {
    1.4 * radius.clamp(0.0, 25.0).sqrt()
}

/// How far Spatter reaches at Spray Radius `radius`.
pub(super) fn spatter_reach(radius: f64) -> f64 {
    SQRT_2 * spatter_shift(radius) + CELL
}

/// The longest shift (points) along the strokes, and across them, that Sprayed Strokes gives at
/// Spray Radius `radius` (0..25).
fn spray_shift(radius: f64) -> (f64, f64) {
    let r = radius.clamp(0.0, 25.0);
    (0.6 * r, 0.25 * r)
}

/// How far Sprayed Strokes reaches at Spray Radius `radius`.
pub(super) fn spray_reach(radius: f64) -> f64 {
    let (along, across) = spray_shift(radius);
    along.hypot(across) + CELL
}

/// Returns the prefilter's standard deviation in pixels for samples `gap` pixels apart.
/// It is zero through one pixel and approaches half the gap as the gap grows.
pub(super) fn smear_prefilter_sigma(gap: f64) -> f64 {
    if gap > 1.0 { 0.5 * (gap - 1.0).sqrt() * (gap + 1.0).sqrt() } else { 0.0 }
}

/// The object's colors averaged along strokes `len` long using up to [`MAX_SAMPLES`] samples.
/// The prefilter starts at zero when samples are one pixel apart and grows with their spacing.
pub(super) struct Smear<'a> {
    /// Premultiplied colours (0..1).
    src: Vec<[f32; 4]>,
    w: usize,
    h: usize,
    place: &'a Place,
    pub(super) len: f64,
    n: usize,
}

impl<'a> Smear<'a> {
    pub(super) fn new(px: &[[u8; 4]], w: usize, h: usize, place: &'a Place, len: f64) -> Self {
        let len = if len.is_finite() { len.max(0.0) } else { 0.0 };
        let span = len / place.px;
        let n = if span.is_finite() { (span.ceil() as usize).saturating_add(1).clamp(1, MAX_SAMPLES) } else { MAX_SAMPLES };
        let gap = if n > 1 { span / (n - 1) as f64 } else { 0.0 };
        let src = if gap > 1.0 {
            let mut wide = to16(px);
            gaussian(&mut wide, w, smear_prefilter_sigma(gap));
            wide.iter().map(|p| p.map(|v| f32::from(v) / 65535.0)).collect()
        } else {
            // Match to16 followed by normalization, without the intermediate raster.
            px.iter().map(|p| p.map(|v| f32::from(u16::from(v) * 257) / 65535.0)).collect()
        };
        Self { src, w, h, place, len, n }
    }

    /// The premultiplied colour (0..1) averaged along the stroke through `centre` (relative to the
    /// object's centre) along `dir`.
    fn at(&self, centre: Point, dir: Vec2) -> [f32; 4] {
        let half = dir * (0.5 * self.len);
        let (a, b) = (self.place.to_px * (centre - half), self.place.to_px * (centre + half));
        if !(a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite()) {
            return [0.0; 4];
        }
        // Pixel centres at whole coordinates.
        let (mut x, mut y, step) = match self.n {
            0 | 1 => (0.5 * (a.x + b.x) - 0.5, 0.5 * (a.y + b.y) - 0.5, (0.0, 0.0)),
            n => (a.x - 0.5, a.y - 0.5, ((b.x - a.x) / (n - 1) as f64, (b.y - a.y) / (n - 1) as f64)),
        };
        let mut acc = [0.0f32; 4];
        for _ in 0..self.n {
            self.add(&mut acc, x, y);
            x += step.0;
            y += step.1;
        }
        acc.map(|v| v / self.n.max(1) as f32)
    }

    /// Add the colour at (`x`, `y`) (pixel centres at whole coordinates), interpolated between the
    /// four pixels around it, to `acc`; transparent outside.
    fn add(&self, acc: &mut [f32; 4], x: f64, y: f64) {
        let (x0, y0) = (x.floor(), y.floor());
        if !(x0 >= -1.0 && y0 >= -1.0 && x0 < self.w as f64 && y0 < self.h as f64) {
            return;
        }
        let (fx, fy) = ((x - x0) as f32, (y - y0) as f32);
        let (i, j) = (x0 as isize, y0 as isize);
        // Inside the raster: the four pixels as two pairs.
        if i >= 0 && j >= 0 && (i as usize) + 1 < self.w && (j as usize) + 1 < self.h {
            let at = j as usize * self.w + i as usize;
            if let (Some([p00, p10]), Some([p01, p11])) = (self.src.get(at..at + 2), self.src.get(at + self.w..at + self.w + 2)) {
                let (k00, k10, k01, k11) = ((1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy);
                for (c, a) in acc.iter_mut().enumerate() {
                    *a += p00[c] * k00 + p10[c] * k10 + p01[c] * k01 + p11[c] * k11;
                }
            }
            return;
        }
        for (row, wy) in [(j, 1.0 - fy), (j + 1, fy)] {
            let Some(row) = usize::try_from(row).ok().filter(|r| *r < self.h) else { continue };
            for (col, wx) in [(i, 1.0 - fx), (i + 1, fx)] {
                let Some(col) = usize::try_from(col).ok().filter(|c| *c < self.w) else { continue };
                if let Some(p) = self.src.get(row * self.w + col) {
                    let k = wx * wy;
                    for (a, v) in acc.iter_mut().zip(p) {
                        *a += v * k;
                    }
                }
            }
        }
    }

    /// The stroke of pattern `salt` through `q` along `dir`, its rows `width` apart.
    pub(super) fn stroke(&self, salt: u64, q: Point, dir: Vec2, width: f64) -> [f32; 4] {
        self.at(q + dir * stroke_shift(salt, q, dir, self.len, width), dir)
    }
}

/// `q`'s coordinates along `dir` (unit) and across it.
fn frame(q: Point, dir: Vec2) -> (f64, f64) {
    (q.x * dir.x + q.y * dir.y, q.y * dir.x - q.x * dir.y)
}

/// How far along `dir` the stroke through `q` is shifted: strokes `len` long lie in rows `width`
/// apart across `dir`, each row starting at random, each stroke shifted by up to [`JITTER`] ×
/// `len`.
pub(super) fn stroke_shift(salt: u64, q: Point, dir: Vec2, len: f64, width: f64) -> f64 {
    if !(len > 0.0 && width > 0.0) {
        return 0.0;
    }
    let (u, v) = frame(q, dir);
    let Some(row) = cell(v / width) else { return 0.0 };
    let Some(col) = cell(u / len + rand(salt, row, 0, 0)) else { return 0.0 };
    (2.0 * rand(salt, col, row, 1) - 1.0) * JITTER * len
}

/// Smooth noise in [-1, 1) streaked along `dir`: blobs `along` long and `across` wide.
pub(super) fn streak(salt: u64, q: Point, dir: Vec2, along: f64, across: f64) -> f64 {
    let (u, v) = frame(q, dir);
    2.0 * value_noise(salt, u / along.max(1e-3), v / across.max(1e-3)) - 1.0
}

/// The straight colour and coverage of premultiplied `pm` (0..1).
pub(super) fn unpremultiply(pm: [f32; 4]) -> ([f32; 3], f32) {
    let a = pm[3].clamp(0.0, 1.0);
    if a > 1e-6 { ([pm[0], pm[1], pm[2]].map(|v| (v / a).clamp(0.0, 1.0)), a) } else { ([0.0; 3], 0.0) }
}

/// `a` + (`b` − `a`) × `t`, channel by channel.
pub(super) fn mix<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// A smooth step from 0 at `t` ≤ 0 to 1 at `t` ≥ 1.
pub(super) fn ramp(t: f64) -> f64 {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    t * t * (3.0 - 2.0 * t)
}

/// The cells two away from a cell: a stroke two cells wide stands out against them.
const BEYOND: [(isize, isize); 4] = [(0, -2), (-2, 0), (2, 0), (0, 2)];

/// `a` with the share `t` (0..1) of `b`.
fn blend(a: u8, b: u8, t: f32) -> u8 {
    byte(f32::from(a) + (f32::from(b) - f32::from(a)) * t)
}

/// The grid's colors in strokes `len` long, each channel along `dark` where it is darker than
/// `split` (0..1) and along `light` where it is lighter; near the split the two blend.
fn two_way(grid: &Grid, [dark, light]: [Vec2; 2], len: f64, split: f64) -> Vec<[u8; 3]> {
    let (one, other) = (grid.stroked(&grid.rgb, dark, len, 0.5), grid.stroked(&grid.rgb, light, len, 0.5));
    let soft = grid.softened(&grid.rgb);
    let split = 255.0 * split as f32;
    let mut out = one;
    for ((a, b), s) in out.iter_mut().zip(&other).zip(&soft) {
        *a = std::array::from_fn(|c| blend(a[c], b[c], ((f32::from(s[c]) - split) / 128.0 + 0.5).clamp(0.0, 1.0)));
    }
    out
}

/// Accented Edges: the object smoothed, with bands about `width` (1..14) wide along its edges
/// that keep their hue and turn lighter when `brightness` (0..50) is above 25, darker when it is
/// below; `smoothness` (1..15) is the size of the detail that is smoothed away first.
pub(super) fn accented_edges(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, width: f64, brightness: f64, smoothness: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    grid.rgb = grid.median(&grid.rgb, grid.window(smoothness.clamp(1.0, 15.0)));
    // Where cells are too wide for the bands, bands of two cells are drawn fainter.
    let band = width.clamp(1.0, 14.0) + 1.0;
    let near = grid.extremes(&grid.tones(), grid.window(band).max(2));
    let faint = (0.5 * grid.cells(band)).min(1.0);
    // Dark lines cover the picture sooner than light ones, so they take less.
    let from = brightness.clamp(0.0, 50.0) - 25.0;
    let gain = (if from > 0.0 { 0.25 } else { 0.12 } * from * faint) as f32;
    for (c, (low, high)) in grid.rgb.iter_mut().zip(near) {
        let d = f32::from(high.saturating_sub(low));
        if d > 0.0 {
            *c = toned(*c, f32::from(brightest(*c)) + gain * d);
        }
    }
    grid.paint(px);
}

/// Angled Strokes: the object repainted in diagonal strokes `len` long, dark areas in right
/// diagonal strokes and light areas in left diagonal ones; `balance` (0..100) moves the split
/// (0 all left diagonal, 100 all right diagonal) and `sharpness` (0..10) brings the strokes out.
pub(super) fn angled_strokes(
    px: &mut [[u8; 4]],
    w: usize,
    h: usize,
    space: &PixelSpace,
    (balance, len, sharpness): (f64, f64, f64),
    [right, left]: [Vec2; 2],
) {
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    // The blend is half the tones wide, so the ends of the range leave one direction only.
    let split = -0.25 + 1.5 * (balance / 100.0).clamp(0.0, 1.0);
    let strokes = grid.averaged(&two_way(&grid, [right, left], len, split), &[(1, 0)]);
    grid.rgb = grid.sharpened(&strokes, &BEYOND, 0.5 * sharpness.clamp(0.0, 10.0) * f64::from(grid.fine()));
    grid.paint(px);
}

/// Crosshatch: the object redrawn in strokes `len` long along both diagonals, `right` and `left`,
/// at once, brought out by `sharpness` (0..20), `passes` (1..3) times over: each pass makes the
/// hatching stronger and its strokes longer. Lines much thinner than the strokes are long go.
pub(super) fn crosshatch(
    px: &mut [[u8; 4]],
    w: usize,
    h: usize,
    space: &PixelSpace,
    (len, sharpness, passes): (f64, f64, u32),
    [right, left]: [Vec2; 2],
) {
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    for (pass, share) in HATCH_PASSES.iter().take(passes.clamp(1, 3) as usize).enumerate() {
        let mut both = grid.stroked(&grid.rgb, right, share * len, 0.5);
        for (a, b) in both.iter_mut().zip(grid.stroked(&grid.rgb, left, share * len, 0.5)) {
            *a = std::array::from_fn(|c| a[c].midpoint(b[c]));
        }
        if pass == 0 {
            // Two cells make a stroke's width.
            both = grid.averaged(&both, &[(1, 0), (0, 1), (1, 1)]);
        }
        grid.rgb = grid.sharpened(&both, &BEYOND, 0.7 * sharpness.clamp(0.0, 20.0) * f64::from(grid.fine()));
    }
    grid.paint(px);
}

/// Dark Strokes' strokes over the dark areas and over the light ones (points).
const DARK_LENGTH: f64 = 5.0;
const LIGHT_LENGTH: f64 = 15.0;

/// Dark Strokes: dark areas in short left diagonal strokes that thicken their dark detail, light
/// areas in long right diagonal ones, and 5% of the object's bounds turned black per step of
/// `black` (0..10) and as light as its hues allow per step of `white` (0..10); `balance` (0..10)
/// moves the tone between dark and light up.
pub(super) fn dark_strokes(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, balance: f64, black: f64, white: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    // Lines thinner than the strokes are long stay: a dark stroke takes the least of each channel, so
    // where two dark hues meet it is darker than either.
    let short = grid.stroked(&grid.rgb, LEFT, DARK_LENGTH, 0.0);
    let long = grid.stroked(&grid.rgb, RIGHT, LIGHT_LENGTH, 0.5);
    let split = 255.0 * (0.15 + 0.07 * balance.clamp(0.0, 10.0)) as f32;
    // How far each cell is from dark (0) to light (255).
    let mut share = grid.softened(&grid.tones());
    for (s, c) in share.iter_mut().zip(&grid.rgb) {
        s[0] = byte(255.0 * ((f32::from(s[0].min(brightest(*c))) - split) / 64.0 + 0.5));
    }
    for (((c, a), b), s) in grid.rgb.iter_mut().zip(&short).zip(&long).zip(&share) {
        *c = std::array::from_fn(|k| blend(a[k], b[k], f32::from(s[0]) / 255.0));
    }
    // The strokes run together in the dark areas and right beside them.
    let along = grid.averaged(&grid.rgb, &grid.beside(LEFT));
    let near = grid.extremes(&share, 3);
    let fine = grid.fine();
    for ((c, soft), (least, _)) in grid.rgb.iter_mut().zip(&along).zip(&near) {
        *c = std::array::from_fn(|k| blend(c[k], soft[k], (1.0 - f32::from(*least) / 255.0) * fine));
    }
    if let Some(levels) = grid.levels(space, 0.05 * black.clamp(0.0, 10.0), 0.05 * white.clamp(0.0, 10.0)) {
        grid.stretch(levels);
    }
    grid.paint(px);
}

/// The length of Ink Outlines' strokes as a share of its Stroke Length.
const INK_LENGTH: f64 = 0.8;

/// The value from which each channel of a cell is for Ink Outlines to take it for white paper.
const PAPER: u8 = 250;

/// Ink Outlines: the object redrawn in strokes `len` long, its strong edges drawn as a black line
/// on their dark side and a second one on their light side, its dark detail as fine gray lines. On
/// white the second line lies farther out and only follows edges with a light tone
/// between them and the white, such as antialiased curves. `dark` (0..50) and `light` (0..50) are
/// the shares of the object's bounds, in percent, that turn black and as light as their hues
/// allow.
pub(super) fn ink_outlines(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, len: f64, dark: f64, light: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    let own = grid.tones();
    let paper: Vec<bool> = grid.rgb.iter().map(|c| c.iter().all(|v| *v >= PAPER)).collect();
    // Dark detail differs from what surrounds it.
    let detail = grid.median(&own, grid.window(3.0));
    let around = grid.surroundings(&detail, grid.window(5.0) / 2);
    let [close, wide] = [7, 9].map(|n| grid.extremes(&own, n));
    // Only the darkest areas are drawn along the other diagonal.
    grid.rgb = two_way(&grid, [LEFT, RIGHT], INK_LENGTH * len, 0.2);
    let shapes = grid.median(&grid.tones(), grid.window(5.0));
    let [near, far] = [3, 5].map(|n| grid.extremes(&shapes, n));
    let fine = grid.fine();
    // How strongly a difference in tone is drawn as an edge.
    let edge = |d: u8| ((f32::from(d) - 20.0) / 50.0).clamp(0.0, 1.0);
    for (i, c) in grid.rgb.iter_mut().enumerate() {
        let (tone, shape) = (own[i][0], shapes[i][0]);
        let line = edge(near[i].1.saturating_sub(shape));
        let ink = if paper[i] {
            let [inner, outer] = [&close, &wide].map(|e| tone.saturating_sub(e[i].0));
            if (1..=40).contains(&inner) && outer > 40 { 1.0 } else { line }
        } else {
            let second = edge(shape.saturating_sub(far[i].0)) - edge(shape.saturating_sub(near[i].0));
            // A deeper difference is an edge, which has its lines already.
            let d = f32::from(around[i][0]) - f32::from(detail[i][0]);
            let mark = (0.045 * (d - 3.5)).clamp(0.0, 0.42) * ((70.0 - d) / 30.0).clamp(0.0, 1.0);
            line.max(second).max(mark)
        };
        *c = c.map(|v| blend(v, 0, ink * fine));
    }
    grid.rgb = grid.sharpened(&grid.rgb, &AROUND, f64::from(fine));
    if let Some(levels) = grid.levels(space, 0.01 * dark.clamp(0.0, 50.0), 0.01 * light.clamp(0.0, 50.0)) {
        grid.stretch(levels);
    }
    grid.paint(px);
}

/// Spatter: the object as if sprayed with a spatter airbrush, each cell taking the color of one
/// up to [`spatter_shift`] away along each axis; `smoothness` (1..15) makes the clumps larger.
pub(super) fn spatter(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, radius: f64, smoothness: f64) {
    let most = spatter_shift(radius);
    let clump = 2.4 * (smoothness.clamp(1.0, 15.0) / 5.0).powf(0.7);
    scatter(px, w, h, space, radius, |q| {
        let n = |salt: u64| spread(0.9 * smooth_noise(salt, q, clump) + 0.2 * smooth_noise(salt + 2, q, 0.7));
        Vec2::new(n(SALT_SPATTER), n(SALT_SPATTER + 1)) * most
    });
}

/// Sprayed Strokes: the object repainted in strokes sprayed along `dir`, each about `len` long and
/// moved by up to [`spray_shift`].
pub(super) fn sprayed_strokes(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, len: f64, radius: f64, dir: StrokeDirection) {
    let (dir, (along, across)) = (dir.along(), spray_shift(radius));
    let len = if len.is_finite() { (0.8 * len).max(1.0) } else { 1.0 };
    scatter(px, w, h, space, radius, |q| {
        let n = |salt: u64| spread(streak(salt, q, dir, len, 1.2));
        dir * (along * n(SALT_SPRAYED)) + Vec2::new(-dir.y, dir.x) * (across * n(SALT_SPRAYED + 1))
    });
}

/// Noise value `n` (-1..1, mostly near 0) spread over -1..1.
fn spread(n: f64) -> f64 {
    (1.4 * n).clamp(-1.0, 1.0)
}

/// Give each cell the color of the one `shift(q)` (points) from it, `q` its center. The cells on
/// the object's edge stand in for what lies beyond it. A `radius` of 0 leaves the object as it is.
fn scatter(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, radius: f64, shift: impl Fn(Point) -> Vec2) {
    if radius <= 0.0 {
        return;
    }
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    let mut out = grid.rgb.clone();
    grid.each(|x, y, i| out[i] = grid.moved(i, shift(grid.at(x as usize, y as usize))));
    grid.rgb = out;
    grid.paint(px);
}

/// Sumi-e's strokes (points).
const SUMI_LENGTH: f64 = 15.0;

/// How wide (points) Sumi-e's outlines are at Stroke Width `width` (3..15) and Stroke Pressure
/// `pressure` (0..15).
fn sumi_outline(width: f64, pressure: f64) -> f64 {
    2.0 + 2.0 * (1.0 + 0.18 * width.clamp(3.0, 15.0) + 0.12 * pressure.clamp(0.0, 15.0)).min(6.0)
}

/// Sumi-e: the object as if painted with a wet brush on rice paper, in right diagonal strokes with
/// soft edges and black outlines on the dark side of its edges, its colors running into each
/// other. `width` (3..15) and `pressure` (0..15) make the outlines wider, `pressure` also darker.
/// The higher `contrast` (0..40), the larger the shares of the object's bounds that turn black and
/// as light as their hues allow.
pub(super) fn sumi_e(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, width: f64, pressure: f64, contrast: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    let Some(mut grid) = Grid::new(px, w, h, &place) else { return };
    let pressure = pressure.clamp(0.0, 15.0);
    let hues = grid.surroundings(&grid.rgb, grid.window(5.0) / 2);
    let strokes = grid.stroked(&grid.rgb, RIGHT, SUMI_LENGTH, 0.5);
    grid.rgb = grid.sharpened(&strokes, &BEYOND, (0.3 + 0.08 * pressure) * f64::from(grid.fine()));
    // The dark strokes spread over the light ones beside them.
    let wet: Vec<[u8; 1]> = grid.extremes(&grid.tones(), grid.window(3.0)).into_iter().map(|(low, _)| [low]).collect();
    for ((c, hue), tone) in grid.rgb.iter_mut().zip(&hues).zip(&wet) {
        *c = toned(*hue, f32::from(tone[0]));
    }
    let contrast = contrast.clamp(0.0, 40.0);
    let levels = grid.levels(space, 0.2225 * (1.0 - (-contrast / 12.0).exp()), 0.01 * contrast);
    let near = grid.extremes(&wet, grid.window(sumi_outline(width, pressure)));
    let ink = (0.6 + 0.4 * pressure) as f32;
    // A soft gradient's slope is no edge; the harder the brush, the fainter the edges it finds.
    let slope = (12.0 - pressure).max(0.0) as f32;
    for (((c, hue), tone), (_, high)) in grid.rgb.iter_mut().zip(&hues).zip(&wet).zip(near) {
        let tone = f32::from(tone[0]);
        let d = f32::from(high) - tone - slope;
        if d > 0.0 {
            *c = toned(*hue, tone - ink * d);
        }
    }
    if let Some(levels) = levels {
        grid.stretch(levels);
    }
    grid.rgb = grid.averaged(&grid.rgb, &AROUND);
    grid.paint(px);
}

const SALT_GRAPHIC: u64 = 200;

/// The σ (points) of the surroundings that Graphic Pen sharpens the tones against.
pub(super) const PEN_SURROUNDINGS: f64 = 2.5;

/// Graphic Pen: the object redrawn in black ink on white paper, in fine lines along `dir`. Dark
/// areas fill with ink, light ones stay paper, and in between the lines break into strokes, the
/// longer the higher `len` (1..15). The higher `balance` (0..100), the lighter the tones that take
/// ink.
pub(super) fn graphic_pen(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, len: f64, balance: f64, dir: StrokeDirection) {
    if !(len.is_finite() && balance.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let around = tones.clone().blur(PEN_SURROUNDINGS / place.px);
    let away = balance.clamp(0.0, 100.0) - 50.0;
    let middle = 0.5 + 0.0025 * away + 1e-6 * away.powi(3);
    let cells = len.clamp(1.0, 15.0).round();
    // How far the strokes' ink strays from the middle tone (σ), made up of `cells` random numbers.
    let stray = 0.14 / (cells / 12.0).sqrt();
    let along = dir.along();
    let normal = Vec2::new(-along.y, along.x);
    // A diagonal line is half a cell's diagonal wide and steps along by a whole one, so that at
    // 72 ppi every line runs through the corners of its pixels.
    let diagonal = along.x != 0.0 && along.y != 0.0;
    let (wide, step) = if diagonal { (FRAC_1_SQRT_2, SQRT_2) } else { (1.0, 1.0) };
    let (wide, step) = (wide * finest(&place), step * finest(&place));
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y).to_vec2();
        let (line, first) = (q.dot(normal) / wide + 0.25, (q.dot(along) / step + 0.25).floor());
        let sum: f64 = (0..cells as i32).map(|k| speck(SALT_GRAPHIC, line, first + f64::from(k)) - 0.5).sum();
        let (x, y) = (x as isize, y as isize);
        let tone = tones.get(x, y);
        let sharp = tone + 0.6 * (tone - around.get(x, y));
        paint(p, if sharp + stray * sum > middle { 1.0 } else { 0.0 });
    });
}
