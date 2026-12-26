//! Effect › Sketch › Chalk & Charcoal, Conté Crayon, Halftone Pattern, Reticulation and Water Paper
//! (the other Sketch filters live in [`super::sketch_ink`], [`super::sketch_relief`] and
//! [`super::brushstrokes`]). Original filters built from public behavior documentation:
//! <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html> (Chalk & Charcoal redraws
//! the object on mid-gray paper in chalk and in diagonal charcoal lines, Conté Crayon draws dark
//! areas in black and light areas in white on a textured paper, Halftone Pattern keeps the range of
//! tones under a screen, Reticulation clumps the shadows and lightly grains the highlights, Water
//! Paper lets colors flow and blend on damp fibrous paper). Visual approximations, not reproductions
//! of a proprietary algorithm; the ranges and defaults are chosen for VectorCraft.
//!
//! All five keep the object's coverage. Their sizes are in document points, whatever the raster's
//! resolution; where a pixel is wider than a point, the marks that are a point wide are a pixel
//! wide instead.

use std::collections::HashMap;
use std::f64::consts::{PI, SQRT_2, TAU};

use craft_geom::{Point, Vec2};

use super::brushstrokes::{LEFT, RIGHT};
use super::pixelate::{Place, cell, rand};
use super::sketch_relief::{Field, paint, start};
use super::texture::{Light, Texture, premultiply, smooth_noise};
use super::{PixelSpace, pick};

const SALT_CHALK: u64 = 216;
const SALT_CONTE: u64 = 0xC047E;
const SALT_RETICULATION: u64 = 0x5245_7469;
const SALT_WATER: u64 = 208;

/// The width (points) of the finest marks: a point, or a pixel where pixels are larger.
pub(super) fn finest(place: &Place) -> f64 {
    place.px.max(1.0)
}

/// A random number (0..1) for the cell that holds (`x`, `y`).
pub(super) fn speck(salt: u64, x: f64, y: f64) -> f64 {
    match (cell(x), cell(y)) {
        (Some(i), Some(j)) => rand(salt, i, j, 0),
        _ => 0.5,
    }
}

/// The mean and the least of the values of `field` along a stroke `len` points long that runs
/// along the diagonal `dir` with its middle at `q`.
pub(super) fn stroke(field: &Field, q: Point, dir: Vec2, len: f64, place: &Place) -> (f64, f64) {
    // From pixel to pixel across their corners at 72 ppi, so that thin strokes stay sharp.
    let step = SQRT_2 * finest(place);
    let n = (len / step).round().max(1.0) as usize;
    let (mut sum, mut least) = (0.0, f64::INFINITY);
    for k in 0..n {
        let v = field.read(q + dir * ((k as f64 - 0.5 * (n - 1) as f64) * step), place);
        sum += v;
        least = least.min(v);
    }
    (sum / n as f64, least)
}

/// The least and the greatest value of `field` where `px` has paint.
fn range(px: &[[u8; 4]], field: &Field) -> (f64, f64) {
    let shown = px.iter().zip(&field.v).filter(|(p, _)| p[3] > 0);
    shown.fold((1.0, 0.0), |(lo, hi): (f64, f64), (_, v)| (lo.min(f64::from(*v)), hi.max(f64::from(*v))))
}

/// How many of the finest marks a stroke is wide at most, with the pixels between which it is read.
pub(super) const MARKS_AROUND: f64 = 2.0;

/// How many of the finest marks [`median`] looks to each side.
pub(super) const MEDIAN_MARKS: f64 = 4.0;

/// The middle values of `field` in squares of 9 × 9 of the finest marks: first along the rows, then
/// down the columns. Features thinner than half a square go and the edges of larger ones stay.
fn median(field: Field, place: &Place) -> Field {
    let step = finest(place) / place.px;
    let to = |k: usize| ((k as f64 - MEDIAN_MARKS) * step).round() as isize;
    let offsets: [isize; 9] = std::array::from_fn(to);
    let pass = |f: &Field, down: bool| {
        let at = |i: usize| {
            let (x, y) = ((i % f.w) as isize, (i / f.w) as isize);
            let mut v = offsets.map(|k| if down { f.get(x, y + k) } else { f.get(x + k, y) } as f32);
            *v.select_nth_unstable_by(4, f32::total_cmp).1
        };
        Field { v: (0..f.v.len()).map(at).collect(), w: f.w, h: f.h }
    };
    pass(&pass(&field, false), true)
}

/// Halftone Pattern's screens, in its Pattern Type menu's order: (label, parameter value).
pub const HALFTONE_TYPES: [(&str, &str); 3] = [("Circle", "circle"), ("Dot", "dot"), ("Line", "line")];

/// A Halftone Pattern screen ([`HALFTONE_TYPES`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HalftonePattern {
    /// Rings round the object's center.
    Circle,
    /// Dots in rows, every other row offset by half the distance between them.
    Dot,
    /// Horizontal lines.
    Line,
}

impl HalftonePattern {
    const ALL: [HalftonePattern; 3] = [HalftonePattern::Circle, HalftonePattern::Dot, HalftonePattern::Line];

    /// The screen of Pattern Type `value` (a [`HALFTONE_TYPES`] value, any case); Dot otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&HALFTONE_TYPES, &Self::ALL, value, HalftonePattern::Dot)
    }
}

/// The least spread between the darkest and the lightest tone that Halftone Pattern stretches to
/// black and white. A flatter object keeps its tones.
const LEAST_SPREAD: f64 = 0.1;

/// The spread of an object's own tones, whatever its coverage. Pixels that it covers far less than
/// others don't count: their colors are rounded.
fn spread(px: &[[u8; 4]]) -> f64 {
    let least = (px.iter().map(|p| p[3]).max().unwrap_or(0) / 4).max(1);
    let own = px.iter().filter(|p| p[3] >= least).map(|p| (f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2])) / (3.0 * f64::from(p[3])));
    let (low, high) = own.fold((1.0, 0.0), |(lo, hi): (f64, f64), v| (lo.min(v), hi.max(v)));
    high - low
}

/// The σ (points) that Halftone Pattern softens the tones by.
pub(super) fn halftone_soft(size: f64) -> f64 {
    1.0 + 0.25 * size
}

/// Halftone Pattern: the object in grays under a soft `kind` screen anchored at its center. Its
/// darkest tone goes to black and its lightest to white paper. The screen's marks repeat every
/// 4 × `size` (1..12) + 2 points and the tones are softened to suit. `contrast` (0..50) hardens
/// tones and screen, to pure black and white at 50.
pub(super) fn halftone_pattern(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, size: f64, contrast: f64, kind: HalftonePattern) {
    if !(size.is_finite() && size > 0.0 && contrast.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let contrast = contrast.clamp(0.0, 50.0);
    let mut tones = tones.blur(halftone_soft(size) / place.px);
    // Faint art is drawn from the tones it would have if it covered fully.
    let cover = f32::from(px.iter().map(|p| p[3]).max().unwrap_or(255)) / 255.0;
    for v in &mut tones.v {
        *v = (1.0 - (1.0 - *v) / cover).max(0.0);
    }
    let (mut low, mut high) = range(px, &tones);
    // The tones along a shape's outline run into white, whatever its own.
    if spread(px).min(high - low) < LEAST_SPREAD {
        (low, high) = (0.0, 1.0);
    }
    // A little past both ends, so that the screen shows in the lightest tone too.
    const PAST: f64 = 0.09;
    let (low, high) = ((1.0 - PAST) * low, (1.0 + PAST) * high);
    let period = 4.0 * size + 2.0;
    let depth = 0.04 + 0.025 * size + 0.0056 * contrast;
    let gain = 1.1 * (50.0 / (50.0 - contrast).max(1e-6)).powf(1.1);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let wave = |v: f64| (TAU * (v / period).rem_euclid(1.0)).cos();
        // From -1 in the middle of the dark marks to 1 in the middle of the light ones.
        let screen = match kind {
            HalftonePattern::Line => wave(q.y),
            HalftonePattern::Circle => wave(q.x.hypot(q.y)),
            HalftonePattern::Dot => wave(q.x) * wave(q.y),
        };
        let tone = tones.get(x as isize, y as isize);
        let v = (tone + (depth * tone).min(0.27) * screen - low) / (high - low);
        paint(p, 0.5 + (v - 0.5) * gain);
    });
}

/// The σ (points) that Chalk & Charcoal softens the tones by.
const CHALK_SOFT: f64 = 0.7;

/// The width (points) of a stroke of chalk or charcoal.
const CHALK_WIDTH: f64 = 1.7;

/// The lengths (points) of the strokes of charcoal and of chalk.
const CHALK_LENGTHS: [f64; 2] = [9.0, 13.0];

/// How far (points) Chalk & Charcoal draws tones along: half a stroke, as softened.
pub(super) fn chalk_carry() -> f64 {
    0.5 * CHALK_LENGTHS[1] + 3.0 * CHALK_SOFT
}

/// Strokes `len` points long along `dir`, in lines side by side.
struct Strokes {
    salt: u64,
    dir: Vec2,
    len: f64,
}

impl Strokes {
    /// The middle of the stroke that holds `q`, and a random number (0..1) of that stroke.
    fn at(&self, q: Point, width: f64) -> (Point, f64) {
        let normal = Vec2::new(-self.dir.y, self.dir.x);
        let line = (q.to_vec2().dot(normal) / width).floor();
        // Each line starts elsewhere, so the ends of the strokes don't line up.
        let shift = speck(self.salt, line, 0.0);
        let k = (q.to_vec2().dot(self.dir) / self.len + shift).floor();
        let middle = normal * ((line + 0.5) * width) + self.dir * ((k + 0.5 - shift) * self.len);
        (middle.to_point(), speck(self.salt + 1, line, k))
    }

    /// The tone the stroke through `q` is drawn for: `dark` (0..1) of the darkest under it, and as
    /// much of the mean there as of the tone in the stroke's middle.
    fn tone(&self, tones: &Field, q: Point, middle: Point, dark: f64, place: &Place) -> f64 {
        let (mean, least) = stroke(tones, q, self.dir, self.len, place);
        dark * least + (1.0 - dark) * 0.5 * (mean + tones.read(middle, place))
    }
}

/// Chalk & Charcoal: mid-gray paper with white chalk over the light areas, in strokes rising to the
/// right, and black charcoal over the dark ones, in strokes falling to the right. `chalk` and
/// `charcoal` (0..20) set how far each reaches into the midtones (0 leaves it out) and `pressure`
/// (0..5) how strongly both cover the paper.
pub(super) fn chalk_charcoal(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, chalk: f64, charcoal: f64, pressure: f64) {
    if !(chalk.is_finite() && charcoal.is_finite() && pressure.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let mut tones = tones.blur(CHALK_SOFT / place.px);
    // The darkest tone goes to black and the lightest to white, unless they lie near middle gray.
    let (low, high) = range(px, &tones);
    let (low, high) = (low.min(0.3) as f32, high.max(0.7) as f32);
    for v in &mut tones.v {
        *v = if *v < 0.5 { 0.5 * (*v - low) / (0.5 - low) } else { 0.5 + 0.5 * (*v - 0.5) / (high - 0.5) };
    }
    let gain = 0.55 * (pressure.clamp(0.0, 5.0) + 1.0);
    // The tones where the charcoal ends and the chalk starts.
    let charcoal_end = 0.51 * (1.0 - (-charcoal.clamp(0.0, 20.0) / 3.0).exp());
    let chalk_start = 0.4 + 0.6 * (-chalk.clamp(0.0, 20.0) / 3.7).exp();
    let falling = Strokes { salt: SALT_CHALK, dir: LEFT, len: CHALK_LENGTHS[0] };
    let rising = Strokes { salt: SALT_CHALK + 2, dir: RIGHT, len: CHALK_LENGTHS[1] };
    let width = CHALK_WIDTH.max(place.px);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (mut black, mut white) = (0.0, 0.0);
        if charcoal_end > 0.0 {
            let (middle, n) = falling.at(q, width);
            let tone = falling.tone(&tones, q, middle, 0.75, &place);
            // Some strokes let the paper through.
            black = (gain * (charcoal_end - tone) / charcoal_end).clamp(0.0, 1.0) * (1.0 - 0.16 * (2.0 * n - 1.1).max(0.0));
        }
        if chalk_start < 1.0 {
            let (middle, n) = rising.at(q, width);
            let tone = rising.tone(&tones, q, middle, 0.25, &place);
            white = (gain * (tone - chalk_start) / (1.0 - chalk_start) * (0.82 + 0.22 * n)).clamp(0.0, 1.0);
        }
        paint(p, (0.5 + 0.5 * white) * (1.0 - black));
    });
}

/// Random values around 0 whose lumps are about as wide as the cells they are made on, laid out
/// from the object's center.
pub(super) struct Lumps {
    salt: u64,
    /// A cell's side (points).
    cell: f64,
    /// The squares of [`Self::SIDE`] cells that pixels lie in, with [`Self::MARGIN`] around each.
    tiles: HashMap<(i64, i64), Field>,
}

impl Lumps {
    pub(super) const SIDE: i64 = 128;
    /// Room for the softening and the cubic, so that neighboring squares get the same values.
    pub(super) const MARGIN: i64 = 14;

    fn new(salt: u64, cell: f64) -> Self {
        Self { salt, cell, tiles: HashMap::new() }
    }

    /// Noise of standard deviation 1 on the cells of square (`i`, `j`).
    pub(super) fn tile(salt: u64, (i, j): (i64, i64)) -> Field {
        let side = Self::SIDE + 2 * Self::MARGIN;
        let (i0, j0) = (i * Self::SIDE - Self::MARGIN, j * Self::SIDE - Self::MARGIN);
        let v = (0..side).flat_map(|j| (0..side).map(move |i| rand(salt, i0 + i, j0 + j, 0) as f32 - 0.5)).collect();
        // Twice what lies between two blurs, so that the lumps are all about as wide.
        let mut field = Field { v, w: side as usize, h: side as usize };
        for _ in 0..2 {
            let wide = field.clone().blur(1.45);
            field = field.blur(1.02);
            for (v, wide) in field.v.iter_mut().zip(wide.v) {
                *v = (*v - wide) * 10.65;
            }
        }
        field
    }

    /// The value at `q`, on a cubic through the cells around it.
    fn at(&mut self, q: Point) -> f64 {
        let (x, y) = (q.x / self.cell - 0.5, q.y / self.cell - 0.5);
        let (Some(i), Some(j)) = (cell(x), cell(y)) else { return 0.0 };
        let (across, down) = (i.div_euclid(Self::SIDE), j.div_euclid(Self::SIDE));
        let salt = self.salt;
        let field = self.tiles.entry((across, down)).or_insert_with(|| Self::tile(salt, (across, down)));
        let from = |square: i64| (square * Self::SIDE - Self::MARGIN) as f64;
        let (x, y) = (x - from(across), y - from(down));
        let (i, j) = (x.floor(), y.floor());
        let weights = |t: f64| {
            let (t2, t3) = (t * t, t * t * t);
            [0.5 * (2.0 * t2 - t - t3), 0.5 * (2.0 - 5.0 * t2 + 3.0 * t3), 0.5 * (t + 4.0 * t2 - 3.0 * t3), 0.5 * (t3 - t2)]
        };
        let (across, down) = (weights(x - i), weights(y - j));
        let (i, j) = (i as isize - 1, j as isize - 1);
        let row = |j: isize| -> f64 { (0..4isize).zip(across).map(|(di, k)| k * field.get(i + di, j)).sum() };
        (0..4isize).zip(down).map(|(dj, k)| k * row(j + dj)).sum()
    }
}

/// The σs (points) that Reticulation softens the tones by and sharpens their edges against.
const RETICULATION_SOFT: [f64; 2] = [0.7, 3.0];

/// How far (points) the tones that Reticulation draws a pixel from lie: half a square of
/// [`median`], and the softening.
pub(super) fn reticulation_carry() -> f64 {
    MEDIAN_MARKS + 3.0 * RETICULATION_SOFT[1]
}

/// Reticulation: the object in the clumped grain of a wrinkled film, without its finest features.
/// The shadows and lower midtones are one dark clump, and the lighter tones rise from it to light
/// paper with dark specks. The higher `density` (0..50), the more of the midtones rise.
/// `foreground` (0..50) darkens the clumps and `background` (0..50) lightens the paper.
pub(super) fn reticulation(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, density: f64, foreground: f64, background: f64) {
    if !(density.is_finite() && foreground.is_finite() && background.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let density = density.clamp(0.0, 50.0);
    let mut lumps = Lumps::new(SALT_RETICULATION, finest(&place));
    let tones = median(tones, &place);
    let [soft, wide] = RETICULATION_SOFT.map(|s| tones.clone().blur(s / place.px));
    let logit = |v: f64| (v / (1.0 - v)).ln();
    let dark = logit(0.64 - 0.0125 * foreground.clamp(0.0, 50.0));
    let light = 0.85 + 0.07 * background.clamp(0.0, 50.0);
    let knee = 0.50 - 0.003 * density;
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let (i, j) = (x as isize, y as isize);
        let tone = soft.get(i, j) + 1.3 * (soft.get(i, j) - wide.get(i, j));
        let rise = 1.0 - (1.0 - ((tone - knee) / (1.0 - knee)).clamp(0.0, 1.0)).powf(2.5);
        // The grain is the weaker the darker the clump.
        let v = dark + (light - dark) * rise + (0.9 + 0.4 * rise) * lumps.at(place.at(x, y));
        paint(p, 1.06 / (1.0 + (-v).exp()) - 0.03);
    });
}

/// The σ (points) that Conté Crayon softens the tones by.
pub(super) const CONTE_SOFT: f64 = 1.1;

/// Conté Crayon: the dark areas drawn in a dense black crayon and the light areas in a pure white
/// one on mid-gray paper. The paper's surface (`texture` scaled by `scaling` (0.5..2), its heights
/// turned over when `invert`) is lit from `light`: the slopes facing it take more white and those
/// behind them more black, the more so the higher `relief` (0..50). `foreground` and `background`
/// (0..20) set how far the black and the white crayon reach into the midtones.
#[allow(clippy::too_many_arguments)] // the effect's seven options
pub(super) fn conte_crayon(
    px: &mut [[u8; 4]],
    w: usize,
    h: usize,
    space: &PixelSpace,
    foreground: f64,
    background: f64,
    texture: &Texture,
    scaling: f64,
    relief: f64,
    light: Light,
    invert: bool,
) {
    if !([foreground, background, scaling, relief].iter().all(|v| v.is_finite()) && scaling > 0.0) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let tones = tones.blur(CONTE_SOFT / place.px);
    // The upper half of the range adds less: more would leave only the paper.
    let relief = relief.clamp(0.0, 25.0) + 0.2 * (relief.clamp(25.0, 50.0) - 25.0);
    let toward = light.toward();
    let beside = Vec2::new(-toward.y, toward.x);
    let width = finest(&place);
    // The slope is measured across a point of the page, or across a pixel where pixels are larger.
    let step = 0.5 * width / scaling;
    let flip = if invert { -1.0 } else { 1.0 };
    let black_from = 0.5 + 0.015 * (foreground.clamp(0.0, 20.0) - 11.0);
    let white_from = 0.66 - 0.015 * (background.clamp(0.0, 20.0) - 7.0) + 0.026 * (relief - 4.0);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let t = Point::new(q.x / scaling, q.y / scaling);
        let slope = (texture.height(t - toward * step) - texture.height(t + toward * step)) / (2.0 * step);
        // The crayon runs across the light in long uneven lines.
        let (line, along) = (q.to_vec2().dot(toward) / width, q.to_vec2().dot(beside) / width);
        let uneven = 1.2 * (speck(SALT_CONTE, line, along / 8.0) - 0.5) + 0.8 * (speck(SALT_CONTE + 1, line, along / 2.0) - 0.5);
        let grain = if slope.is_finite() { 2.2 * flip * slope.clamp(-1.0, 1.0) + uneven } else { uneven };
        let tone = tones.get(x as isize, y as isize) + 0.026 * relief * (grain - 0.34);
        let black = (2.0 * (black_from - tone)).clamp(0.0, 0.5);
        let white = (3.0 * (tone - white_from)).clamp(0.0, 0.5);
        paint(p, 0.5 - black + white);
    });
}

/// The σs (points) that Water Paper blends the colors by and softens the fibers' own tones by.
fn water_soft(fiber: f64) -> [f64; 2] {
    [0.13 * fiber, 0.4 + 0.02 * fiber]
}

/// How far (points) a dark color creeps along the longest fibers.
fn water_creep(fiber: f64) -> f64 {
    3.0 + 0.3 * fiber
}

/// How far (points) Water Paper carries colors.
pub(super) fn water_carry(fiber_length: f64) -> f64 {
    let fiber = fiber_length.clamp(3.0, 50.0);
    let [blend, thread] = water_soft(fiber);
    (3.0 * blend).max(water_creep(fiber) + 3.0 * thread)
}

/// Water Paper: colors flow into each other on damp paper woven from horizontal and vertical
/// fibers, and the dark ones creep along the fibers into lighter ones. `fiber_length` (3..50) sets
/// how far. `brightness` and `contrast` (0..100; 50 leaves the colors as they are) adjust the
/// result.
pub(super) fn water_paper(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, fiber_length: f64, brightness: f64, contrast: f64) {
    if !(fiber_length.is_finite() && brightness.is_finite() && contrast.is_finite()) {
        return;
    }
    let Some((place, _, _)) = start(px, w, h, space) else { return };
    let fiber = fiber_length.clamp(3.0, 50.0);
    let [blend, thread] = water_soft(fiber).map(|s| s / place.px);
    // Straight colors, weighted by coverage: nothing from beyond the object flows into it.
    let softened = |value: &dyn Fn(&[u8; 4]) -> u8, sigma: f64| {
        let plane = |value: &dyn Fn(&[u8; 4]) -> u8| Field { v: px.iter().map(|p| f32::from(value(p)) / 255.0).collect(), w, h }.blur(sigma);
        let (mut sums, cover) = (plane(value), plane(&|p| p[3]));
        for (v, a) in sums.v.iter_mut().zip(cover.v) {
            *v = if a > 1e-4 { (*v / a).clamp(0.0, 1.0) } else { 1.0 };
        }
        sums
    };
    let colors: [Field; 3] = std::array::from_fn(|c| softened(&|p| p[c], blend));
    let mut wet = softened(&|p| p[0].max(p[1]).max(p[2]), thread);
    for v in &mut wet.v {
        // Light colors don't creep.
        *v += ((*v - 0.5) / 0.12).clamp(0.0, 1.0) * (1.0 - *v);
    }
    let lift = 0.0065 * (brightness.clamp(0.0, 100.0) - 50.0);
    let gain = 1.0 / (1.0 - 0.775 * (contrast.clamp(0.0, 100.0) - 50.0) / 50.0);
    let width = finest(&place);
    let [a, b, c, d, _, _] = place.to_px.as_coeffs();
    // How much (0..1) the fiber through `q` darkens `tone` there, and how light the fiber is.
    // `across` counts the fibers' cells, `along` (points) runs along them and `dir` does in pixels.
    let creep = |salt: u64, q: Point, across: f64, along: f64, dir: Vec2, tone: f64| {
        let row = across.floor();
        let shift = 9.0 * speck(salt, row, 0.0);
        let uneven = speck(salt + 1, row, along / (0.6 * fiber) + shift);
        // Every fourth cell or so holds the middle of a fiber.
        let wave = 0.5 + 0.5 * (0.5 * PI * row + 3.0 * smooth_noise(salt + 2, Point::new(0.0, row), 12.0)).cos();
        let reach = water_creep(fiber) * (0.3 + 0.7 * wave) * (0.5 + 0.5 * uneven);
        let at = place.to_px * q;
        let mut least = 1.0f64;
        for k in 0..=(reach / width) as i32 {
            let to = dir * (f64::from(k) * width);
            for p in [at + to, at - to] {
                least = least.min(wet.get(p.x.floor() as isize, p.y.floor() as isize));
            }
        }
        // Long fibers spread the color thinner.
        let share = (0.15 + 0.65 * wave) * (1.06 - 0.004 * fiber);
        (share * (1.0 - (least / tone.max(1e-3)).min(1.0)), speck(salt + 3, row, along / fiber + shift))
    };
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let color = colors.each_ref().map(|f| f.get(x as isize, y as isize));
        let tone = color[0].max(color[1]).max(color[2]);
        let q = place.at(x, y);
        let (dark_across, light_across) = creep(SALT_WATER, q, q.y / width, q.x, Vec2::new(a, b), tone);
        let (dark_down, light_down) = creep(SALT_WATER + 4, q, q.x / width, q.y, Vec2::new(c, d), tone);
        let v = tone * (1.0 - dark_across.max(dark_down));
        let shine = light_across.max(light_down);
        let v = v + (0.02 * shine.powi(4) + 0.05 * shine.powi(60)) * (3.0 * (1.0 - v)).min(1.0);
        let v = ((v + lift - 0.5) * gain + 0.5).clamp(0.0, 1.0);
        // The hue fades out towards black, so that a lift turns near black gray.
        let hue = (tone / 0.1).min(1.0);
        let color = color.map(|c| ((1.0 - hue * (1.0 - c / tone.max(1e-6))) * v) as f32);
        *p = premultiply(color, f32::from(p[3]) / 255.0);
    });
}
