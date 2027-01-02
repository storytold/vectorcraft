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
use std::f64::consts::{SQRT_2, TAU};

use craft_geom::{Point, Vec2};

use super::brushstrokes::{LEFT, RIGHT};
use super::pixelate::{Around, Place, cell, jittered, rand};
use super::sketch_relief::{Field, paint, start};
use super::texture::{Texture, nearest_two, premultiply};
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

/// The values of `field` along a stroke: their mean, the least and the greatest.
struct Along {
    mean: f64,
    least: f64,
    greatest: f64,
}

/// The values of `field` along a stroke `len` points long that runs along the diagonal `dir` with
/// its middle at `q`.
fn stroke(field: &Field, q: Point, dir: Vec2, len: f64, place: &Place) -> Along {
    // From pixel to pixel across their corners at 72 ppi, so that thin strokes stay sharp.
    let step = SQRT_2 * finest(place);
    let n = (len / step).round().max(1.0) as usize;
    let mut along = Along { mean: 0.0, least: f64::INFINITY, greatest: f64::NEG_INFINITY };
    for k in 0..n {
        let v = field.read(q + dir * ((k as f64 - 0.5 * (n - 1) as f64) * step), place);
        along.mean += v / n as f64;
        along.least = along.least.min(v);
        along.greatest = along.greatest.max(v);
    }
    along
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
    0.93 + 0.3 * size
}

/// The share of each sample set that Halftone Pattern lets run to full black or full white.
/// Black uses covered pixels. White uses the object's bounds, or covered pixels if the ends are too close.
const HALFTONE_ENDS: f64 = 0.034;

/// The tone at `share` of the way from the lowest to the highest value in `tones`.
fn tone_at_share(tones: &mut [f32], share: f64) -> Option<f64> {
    let last = tones.len().checked_sub(1)?;
    let k = (share * last as f64).round() as usize;
    Some(f64::from(*tones.select_nth_unstable_by(k, f32::total_cmp).1))
}

/// Halftone Pattern: the object in grays under a soft `kind` screen anchored at its center. Covered
/// pixels set the black point. All pixels within the object's bounds, including openings, set the
/// white point. If the points are too close, both come from covered pixels. The screen's marks
/// repeat every 4 × `size` (1..12) + 2 points and the tones are softened to suit. `contrast` (0..50)
/// hardens tones and screen, to pure black and white at 50.
pub(super) fn halftone_pattern(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, size: f64, contrast: f64, kind: HalftonePattern) {
    if !(size.is_finite() && size > 0.0 && contrast.is_finite()) {
        return;
    }
    let Some((place, bounds, tones)) = start(px, w, h, space) else { return };
    let contrast = contrast.clamp(0.0, 50.0);
    let mut tones = tones.covered_fully(px).blur(halftone_soft(size) / place.px);
    // The tones along a shape's outline run into white, whatever its own.
    let (low, high) = range(px, &tones);
    let even = spread(px).min(high - low) < LEAST_SPREAD;
    let period = 4.0 * size + 2.0;
    // How strongly the screen shows in black, and how much more in white.
    let coarse = size.clamp(1.0, 12.0) - 1.0;
    let (depth, more) = (0.007 + 0.035 * coarse, (0.107 - 0.015 * coarse).max(0.0));
    // An object of a single tone prints solid when it is black, and its screen deepens with the
    // contrast, so that a gray one gets both ink and paper.
    let strength = |tone: f64| if even { ((0.04 + 0.025 * size + 0.0056 * contrast) * tone).min(0.27) } else { depth + more * tone };
    let wave = |v: f64| (TAU * (v / period).rem_euclid(1.0)).cos();
    for (i, v) in tones.v.iter_mut().enumerate() {
        // Only the ends of uneven tones read what the object leaves open.
        if even && px[i][3] == 0 {
            continue;
        }
        let q = place.at(i % w, i / w);
        // From -1 in the middle of the dark marks to 1 in the middle of the light ones.
        let screen = match kind {
            HalftonePattern::Line => wave(q.y),
            HalftonePattern::Circle => wave(q.x.hypot(q.y)),
            HalftonePattern::Dot => wave(q.x) * wave(q.y),
        };
        let tone = f64::from(*v);
        *v = (tone + strength(tone) * screen) as f32;
    }
    let ends = || {
        let mut covered: Vec<_> = tones.v.iter().zip(px.iter()).filter(|(_, p)| p[3] > 0).map(|(v, _)| *v).collect();
        // A clear pixel on a side has the tone next to it, but in a thin object it is an opening.
        let tone = |i: usize, v: f32| {
            let q = place.at(i % w, i / w);
            let opening = px[i][3] == 0 && !bounds.holds(q);
            bounds.encloses(q).then_some(if opening { 1.0 } else { v })
        };
        let mut inside: Vec<_> = tones.v.iter().enumerate().filter_map(|(i, v)| tone(i, *v)).collect();
        let low = tone_at_share(&mut covered, HALFTONE_ENDS)?;
        let high_share = 1.0 - HALFTONE_ENDS;
        let high = match tone_at_share(&mut inside, high_share) {
            Some(high) if high - low >= LEAST_SPREAD => high,
            _ => tone_at_share(&mut covered, high_share)?,
        };
        (high - low >= LEAST_SPREAD).then_some((low, high))
    };
    let found = if even { None } else { ends() };
    let (low, high) = found.unwrap_or((0.0, 1.0));
    let gain = (0.95 * (50.0 / (50.0 - contrast).max(1e-6)).powf(1.4)).max(1.0);
    place.each(px, |x, y, p| {
        if p[3] > 0 {
            let v = (tones.get(x as isize, y as isize) - low) / (high - low);
            paint(p, 0.5 + (v - 0.5) * gain);
        }
    });
}

/// The σ (points) that Chalk & Charcoal softens the tones by.
const CHALK_SOFT: f64 = 0.5;

/// How far (points) the darkest and the lightest tones spread before the strokes are drawn.
const CHALK_SPREAD: f64 = 1.0;

/// The length and the width (points) of a stroke of charcoal and of one of chalk.
const CHARCOAL_STROKE: [f64; 2] = [6.5, 2.1];
const CHALK_STROKE: [f64; 2] = [12.3, 2.5];

/// How far (points) Chalk & Charcoal draws tones along: half a stroke from the middle of its
/// line, as spread and softened.
pub(super) fn chalk_carry() -> f64 {
    CHALK_STROKE[0] + CHALK_STROKE[1] + CHALK_SPREAD + 3.0 * CHALK_SOFT
}

/// `field` moved by the share `by` towards the least (or, for `most`, the greatest) of the values
/// a point above, below and to each side of a pixel and its own.
fn spread_tones(field: &Field, place: &Place, by: f64, most: bool) -> Field {
    let step = (CHALK_SPREAD * finest(place) / place.px).round().min(field.w.max(field.h) as f64).max(1.0) as isize;
    let at = |i: usize| {
        let (x, y) = ((i % field.w) as isize, (i / field.w) as isize);
        let around = [field.get(x - step, y), field.get(x + step, y), field.get(x, y - step), field.get(x, y + step)];
        let own = field.get(x, y);
        let end = around.into_iter().fold(own, if most { f64::max } else { f64::min });
        (own + by * (end - own)) as f32
    };
    Field { v: (0..field.v.len()).map(at).collect(), w: field.w, h: field.h }
}

/// Strokes `len` points long and `width` wide along `dir`, in lines side by side.
struct Strokes<'a> {
    salt: u64,
    dir: Vec2,
    len: f64,
    width: f64,
    place: &'a Place,
    /// The tones the strokes are drawn for, and what they make of those under them.
    tones: Field,
    pick: fn(Along) -> f64,
    /// The latest stroke of each line, under the line's number modulo the count: the line, the
    /// stroke in it, its tone and a random number (0..1).
    latest: Vec<[f64; 4]>,
}

impl<'a> Strokes<'a> {
    fn new(salt: u64, dir: Vec2, [len, width]: [f64; 2], place: &'a Place, tones: Field, pick: fn(Along) -> f64) -> Self {
        Self { salt, dir, len, width: width.max(place.px), place, tones, pick, latest: vec![[f64::NAN; 4]; 4096] }
    }

    fn tone(&self, middle: Point) -> f64 {
        (self.pick)(stroke(&self.tones, middle, self.dir, self.len, self.place))
    }

    /// The tone that the stroke which holds `q` is drawn for there, a little of it from the
    /// stroke's own middle, and a random number (0..1) of that stroke.
    fn at(&mut self, q: Point) -> (f64, f64) {
        let normal = Vec2::new(-self.dir.y, self.dir.x);
        let line = (q.to_vec2().dot(normal) / self.width).floor();
        // Each line starts elsewhere, so the ends of the strokes don't line up.
        let shift = speck(self.salt, line, 0.0);
        let k = (q.to_vec2().dot(self.dir) / self.len + shift).floor();
        let slot = line.rem_euclid(self.latest.len() as f64) as usize;
        let known = self.latest.get(slot).filter(|s| s[0] == line && s[1] == k);
        let [_, _, whole, n] = known.copied().unwrap_or_else(|| {
            let middle = normal * ((line + 0.5) * self.width) + self.dir * ((k + 0.5 - shift) * self.len);
            [line, k, self.tone(middle.to_point()), speck(self.salt + 1, line, k)]
        });
        if let Some(latest) = self.latest.get_mut(slot) {
            *latest = [line, k, whole, n];
        }
        let own = self.tone(q);
        (own + 0.11 * (whole - own), n)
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
    let (darker, lighter) = (spread_tones(&tones, &place, 0.7, false), spread_tones(&tones, &place, 0.3, true));
    let gain = 0.54 * (pressure.clamp(0.0, 5.0) + 1.0);
    // The tones where the charcoal ends and the chalk starts.
    let charcoal_end = 0.52 * (1.0 - (-charcoal.clamp(0.0, 20.0) / 4.35).exp());
    let chalk_start = 0.43 + 0.57 * (-chalk.clamp(0.0, 20.0) / 4.06).exp();
    let mut falling = Strokes::new(SALT_CHALK, LEFT, CHARCOAL_STROKE, &place, darker, |s| s.least + 0.03 * (s.mean - s.least));
    let mut rising = Strokes::new(SALT_CHALK + 2, RIGHT, CHALK_STROKE, &place, lighter, |s| s.greatest + 0.42 * (s.mean - s.greatest));
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (mut black, mut white) = (0.0, 0.0);
        if charcoal_end > 0.0 {
            let (tone, n) = falling.at(q);
            // Some strokes let the paper through.
            black = (gain * (charcoal_end - tone) / charcoal_end).clamp(0.0, 1.0) * (1.0 - 0.25 * (8.0 * n - 5.4).clamp(0.0, 1.0));
        }
        if chalk_start < 1.0 {
            let (tone, n) = rising.at(q);
            white = (gain * (tone - chalk_start) / (1.0 - chalk_start) * (0.78 + 0.27 * n)).clamp(0.0, 1.0);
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
        // What lies between two blurs, so that the lumps are all about as wide.
        let field = Field { v, w: side as usize, h: side as usize };
        let wide = field.clone().blur(1.44);
        let mut field = field.blur(0.98);
        for (v, wide) in field.v.iter_mut().zip(wide.v) {
            *v = (*v - 0.84 * wide) * 21.05;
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

/// The size (points) of the clumps that Reticulation's cracks run around.
const CLUMP: f64 = 5.1;

/// The mean of the object's own values of `field` and their standard deviation.
fn mean_and_deviation(px: &[[u8; 4]], field: &Field) -> (f64, f64) {
    let shown = || px.iter().zip(&field.v).filter(|(p, _)| p[3] > 0).map(|(_, v)| f64::from(*v));
    let n = shown().count().max(1) as f64;
    let mean = shown().sum::<f64>() / n;
    (mean, (shown().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n).sqrt())
}

/// Reticulation: the object in the grain of a wrinkled film, without its finest features. The
/// shadows and lower midtones are dark, broken into clumps by darker cracks, and the lighter tones
/// rise from them to light paper with dark specks. The higher `density` (0..50), the more of the
/// midtones rise. `foreground` (0..50) darkens the shadows and `background` (0..50) lightens the
/// paper. A picture of varied tones is spread about its mean, but not one of mostly blacks and whites.
/// One of nearly even dark or middle tones stays dark.
pub(super) fn reticulation(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, density: f64, foreground: f64, background: f64) {
    if !(density.is_finite() && foreground.is_finite() && background.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let density = density.clamp(0.0, 50.0);
    let mut lumps = Lumps::new(SALT_RETICULATION, finest(&place));
    let clump = CLUMP * finest(&place);
    let mut around = Around::new();
    let tones = median(tones, &place);
    let (mean, deviation) = mean_and_deviation(px, &tones);
    // How much of the spreading applies: none to an even object, nor to one of blacks and whites.
    let varied = ((deviation - 0.12) / 0.08).clamp(0.0, 1.0) * ((0.3 - deviation) / 0.05).clamp(0.0, 1.0);
    let [soft, wide] = RETICULATION_SOFT.map(|s| tones.clone().blur(s / place.px));
    let logit = |v: f64| (v / (1.0 - v)).ln();
    let dark = logit(0.64 - 0.0125 * foreground.clamp(0.0, 50.0));
    let background = background.clamp(0.0, 50.0);
    let light = 0.73 + 0.088 * background;
    let knee = 0.475 - 0.0027 * density + 0.5 * (0.2 - deviation).max(0.0);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let (i, j) = (x as isize, y as isize);
        let tone = soft.get(i, j) + 1.3 * (soft.get(i, j) - wide.get(i, j));
        let tone = tone + varied * (0.55 + 1.27 * (tone - mean) - tone);
        let rise = ((tone - knee) / (1.0 - knee)).clamp(0.0, 1.0).powf(0.65);
        let q = place.at(x, y);
        let specks = lumps.at(q);
        let mut grain = specks;
        if rise < 1.0 {
            // The cracks are darkest halfway between the middles of two clumps.
            let (u, v) = (q.x / clump, q.y / clump);
            let two = nearest_two(u, v, &mut around, |i, j| jittered(SALT_RETICULATION + 1, i, j, 1.0));
            let cracked = two.map_or(1.0, |(near, next)| {
                let apart = (next.x - u).hypot(next.y - v) - (near.x - u).hypot(near.y - v);
                (apart / 0.5).clamp(0.0, 1.0) * (0.95 + 0.1 * speck(SALT_RETICULATION + 2, near.x, near.y))
            });
            // Of mean 0 and standard deviation 1, as the specks are.
            let cracked = (cracked + 0.2 * specks - 0.5) / 0.383;
            grain = cracked + rise * (specks - cracked);
        }
        let v = dark + (light - dark) * rise + (0.85 + rise * (0.15 + 0.025 * background)) * grain;
        paint(p, 1.06 / (1.0 + (-v).exp()) - 0.03);
    });
}

/// The σ (points) that Conté Crayon softens the tones by.
pub(super) const CONTE_SOFT: f64 = 1.1;

/// Conté Crayon: the dark areas drawn in a dense black crayon and the light areas in a pure white
/// one on mid-gray paper. The paper's surface (`texture` scaled by `scaling` (0.5..2), its heights
/// turned over when `invert`) is lit from the direction `toward` (a unit vector in `space`): the
/// slopes facing it take more white and those behind them more black, the more so the higher `relief`
/// (0..50). `foreground` and `background` (0..20) set how far the black and the white crayon reach
/// into the midtones.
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
    toward: Vec2,
    invert: bool,
) {
    if !([foreground, background, scaling, relief].iter().all(|v| v.is_finite()) && scaling > 0.0) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let tones = tones.blur(CONTE_SOFT / place.px);
    // The upper half of the range adds less: more would leave only the paper.
    let relief = relief.clamp(0.0, 25.0) + 0.2 * (relief.clamp(25.0, 50.0) - 25.0);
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

/// The σ (points) that Water Paper blends the colors by in every direction.
fn water_blend(fiber: f64) -> f64 {
    1.88 + 0.128 * fiber
}

/// How far (points) Water Paper's threads mix the colors to either side.
fn water_thread(fiber: f64) -> f64 {
    2.7 + 0.32 * fiber
}

/// The share of Water Paper's colors that is mixed along the threads across, and along those down.
/// The rest is blended in every direction, and more of it at long fibers.
fn water_share(fiber: f64) -> f32 {
    0.27 - 0.004 * fiber as f32
}

/// The σ (points) that Water Paper softens the colors by that creep along the fibers.
const WATER_SOFT: f64 = 0.64;

/// How far (points) a dark color creeps along a fiber at most.
fn water_creep(fiber: f64) -> f64 {
    4.6 + 0.11 * fiber
}

/// How far (points) Water Paper carries colors.
pub(super) fn water_carry(fiber_length: f64) -> f64 {
    let fiber = fiber_length.clamp(3.0, 50.0);
    (3.0 * water_blend(fiber)).max(water_thread(fiber)).max(water_creep(fiber) + 3.0 * WATER_SOFT)
}

/// Water Paper: colors flow into each other on damp paper woven from horizontal and vertical
/// fibers, and along the fibers farther than across them. Two rows of fibers in four draw the darker
/// colors beside them along, and black the farthest, so that a grid of threads two points wide and
/// two apart covers the whole object. What the object leaves open within its bounds is white paper,
/// which flows into it too. `fiber_length` (3..50) sets how far the colors flow. `brightness` and
/// `contrast` (0..100; 50 leaves the colors as they are) adjust the result.
pub(super) fn water_paper(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, fiber_length: f64, brightness: f64, contrast: f64) {
    if !(fiber_length.is_finite() && brightness.is_finite() && contrast.is_finite()) {
        return;
    }
    let Some((place, bounds, _)) = start(px, w, h, space) else { return };
    let fiber = fiber_length.clamp(3.0, 50.0);
    let [blend, thread] = [water_blend(fiber), WATER_SOFT].map(|s| s / place.px);
    // Straight colors, weighted by coverage: only white paper flows in from within the bounds, and
    // nothing from beyond them.
    let full = px.iter().map(|p| p[3]).max().unwrap_or(0);
    // A pixel that the bounds' sides cut across is open only where nothing is painted.
    let is_open = |q: Point, cover: u8| bounds.holds(q) || (cover == 0 && bounds.encloses(q));
    let open: Vec<u8> = px.iter().enumerate().map(|(i, p)| if is_open(place.at(i % w, i / w), p[3]) { full - p[3] } else { 0 }).collect();
    let plane = |value: &dyn Fn(&[u8; 4]) -> u8| {
        let v = px.iter().zip(&open).map(|(p, open)| (f32::from(value(p)) + f32::from(*open)) / 255.0).collect();
        Field { v, w, h }
    };
    let over = |mut sums: Field, cover: &Field, unreached: f32| {
        for (v, a) in sums.v.iter_mut().zip(&cover.v) {
            // However little a faint mark covers once it is spread, it keeps its color. What is
            // left below that is rounding.
            *v = if *a > 1e-9 { (*v / a).clamp(0.0, 1.0) } else { unreached };
        }
        sums
    };
    let (reach, share) = (water_thread(fiber), water_share(fiber));
    let spread = |sums: Field| {
        let [across, down] = [Vec2::new(reach, 0.0), Vec2::new(0.0, reach)].map(|half| sums.mean_along(half, &place, None));
        [across, down, sums.blur(blend)]
    };
    let [cover_across, cover_down, cover] = spread(plane(&|p| p[3]));
    let colors: [Field; 3] = std::array::from_fn(|c| {
        let [across, down, blended] = spread(plane(&|p| p[c]));
        let (across, down) = (over(across, &cover_across, 1.0), over(down, &cover_down, 1.0));
        let mut mixed = over(blended, &cover, 1.0);
        for ((v, across), down) in mixed.v.iter_mut().zip(across.v).zip(down.v) {
            *v += share * (across + down - 2.0 * *v);
        }
        mixed
    });
    // Fibers skip samples that neither paint nor white paper reaches.
    let wet = over(plane(&|p| p[0].max(p[1]).max(p[2])).blur(thread), &plane(&|p| p[3]).blur(thread), f32::NAN);
    let lift = 0.006 * (brightness.clamp(0.0, 100.0) - 50.0);
    let gain = 1.0 / (1.0 - 0.775 * (contrast.clamp(0.0, 100.0) - 50.0) / 50.0);
    let width = finest(&place);
    // How much (0..1) the fiber through `q` darkens `tone` there, how much it lightens it, and how
    // light the fiber is itself. `across` counts the fibers' cells, `along` (points) runs along
    // them, and `dir` gives their direction in document coordinates.
    let creep = |salt: u64, q: Point, across: f64, along: f64, dir: Vec2, tone: f64| {
        let row = across.floor();
        // Two rows that carry dark colors and two that carry light ones.
        let pair = (0.5 * row).floor();
        let dark = pair.rem_euclid(2.0) < 1.0;
        let shift = 9.0 * speck(salt + 1, pair, 0.0);
        let part = along / (0.24 * fiber) + shift;
        let reach = water_creep(fiber) * (0.25 + 0.75 * speck(salt + 2, pair, part)) * if dark { 1.0 } else { 0.55 };
        let (mut least, mut most) = (1.0f64, 0.0f64);
        for k in 0..=(reach / width).round() as i32 {
            let to = dir * (f64::from(k) * width);
            for p in [q + to, q - to] {
                if let Some(v) = place.index(p).map(|i| f64::from(wet.v[i])).filter(|v| v.is_finite()) {
                    (least, most) = (least.min(v), most.max(v));
                }
            }
        }
        // One light row in two has threads that are lighter still.
        let bright = row.rem_euclid(4.0) == 2.0;
        let shine = if bright { speck(salt + 3, row, along / fiber + shift) } else { 0.0 };
        // Any color leaves a trace along a dark fiber.
        let trace = if dark { 0.2 * (1.0 - (least / tone.max(1e-3)).min(1.0)) } else { 0.0 };
        // Light colors don't creep farther.
        let least = least + ((least - 0.5) / 0.12).clamp(0.0, 1.0) * (1.0 - least);
        // Long fibers spread the color thinner, and let less of it between them.
        let share = if dark { 0.72 * (1.06 - 0.012 * fiber) } else { (0.6 - 0.019 * fiber).max(0.0) };
        let share = share * (0.75 + 0.5 * speck(salt + 4, pair, part));
        let light = if dark { 0.0 } else { 0.006 + 0.05 * (most - tone).max(0.0) };
        (trace.max(share * (1.0 - (least / tone.max(1e-3)).min(1.0))), light, shine)
    };
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let color = colors.each_ref().map(|f| f.get(x as isize, y as isize));
        let tone = color[0].max(color[1]).max(color[2]);
        let q = place.at(x, y);
        let (dark_across, light_across, shine_across) = creep(SALT_WATER, q, q.y / width, q.x, Vec2::new(1.0, 0.0), tone);
        let (dark_down, light_down, shine_down) = creep(SALT_WATER + 8, q, q.x / width, q.y, Vec2::new(0.0, 1.0), tone);
        let v = tone * (1.0 - dark_across.max(dark_down)) + light_across.max(light_down);
        let shine = shine_across.max(shine_down);
        let v = v + (0.02 * shine.powi(4) + 0.05 * shine.powi(60)) * (3.0 * (1.0 - v)).min(1.0);
        let v = ((v + lift - 0.5) * gain + 0.5).clamp(0.0, 1.0);
        // The hue fades out towards black, so that a lift turns near black gray.
        let hue = (tone / 0.1).min(1.0);
        let color = color.map(|c| ((1.0 - hue * (1.0 - c / tone.max(1e-6))) * v) as f32);
        *p = premultiply(color, f32::from(p[3]) / 255.0);
    });
}
