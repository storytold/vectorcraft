//! Effect › Sketch › Bas Relief, Chrome, Note Paper, Plaster and Torn Edges. Original filters built
//! from public behavior documentation:
//! <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html> (Bas Relief carves the
//! object in low relief lit from a direction, Chrome treats it as a polished surface whose light
//! areas are high and dark areas low, Note Paper embosses it on grainy handmade paper, Plaster
//! molds it from plaster with the dark areas raised, Torn Edges rebuilds it from ragged pieces of
//! torn paper). Visual approximations, not reproductions of a proprietary algorithm; the ranges
//! and defaults are chosen for VectorCraft.
//!
//! All five draw in grays and keep the object's coverage. Their sizes are in document points,
//! whatever the raster's resolution. A see-through pixel inside the object's bounds counts as
//! white, and past the bounds the tones at the edge carry on, so an outline takes a rim but the
//! sides of a picture don't.

use craft_geom::{Point, Rect, Vec2};

use super::pixelate::Place;
use super::texture::{Light, premultiply, smooth_noise};
use super::{Channels, PixelSpace, transpose};

const SALT_PAPER: u64 = 0x4e4f_5450;
const SALT_TORN: u64 = 0x74_6f72_6e5f_6564;

/// How far below a split a tone still counts as light: rounding a color to 8 bits must not tip a
/// tone that lies on the split.
const LEVEL: f64 = 1.0 / 255.0;

/// How far (points) from a pixel Note Paper and Plaster read the slope that shades it.
pub(super) const NEAR: f64 = 1.0;

/// How many pixels a softening looks across at any size: each of its three boxes can take a share of
/// the pixel beside a pixel.
pub(super) const SOFT_PIXELS: f64 = 3.0;

/// How many pixels Bas Relief looks across at any size: two softenings, and the slope between them,
/// which lies between the pixels on either side.
pub(super) const RELIEF_PIXELS: f64 = 2.0 * SOFT_PIXELS + 1.0;

/// How many pixels Note Paper looks across at any size: it reads the surface between the pixels
/// around a place, and evens the surface in the same way.
pub(super) const PAPER_PIXELS: f64 = 2.0;

/// How many pixels Plaster looks across at any size: two softenings, the slope, and the pixels around
/// the place that lights it.
pub(super) const PLASTER_PIXELS: f64 = 2.0 * SOFT_PIXELS + 2.0;

/// A gray `v` (0..1) at the coverage of `p`.
pub(super) fn paint(p: &mut [u8; 4], v: f64) {
    let v = if v.is_finite() { v.clamp(0.0, 1.0) as f32 } else { 1.0 };
    *p = premultiply([v; 3], f32::from(p[3]) / 255.0);
}

/// A smooth step from 0 at `t` ≤ 0 to 1 at `t` ≥ 1.
fn step(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `base` moved towards white by the share `s` above 0, or towards black below 0.
fn shaded(base: f64, s: f64) -> f64 {
    if s < 0.0 { base * (1.0 + s) } else { base + (1.0 - base) * s }
}

/// The bounds of what the object paints: the box round the covered pixels, along the axes
/// of the [`Place`] they are measured in: the document's, or those that a texture frame carries.
/// ([`PixelSpace::size`] leaves room for miters and what else a stroke can reach.)
pub(super) struct Bounds {
    /// The middle of the box.
    center: Point,
    /// From there to the middles of the outermost pixels.
    half: Vec2,
    /// The size of a pixel along each axis.
    pixel: Vec2,
}

impl Bounds {
    /// `None` when no pixel is covered.
    pub(super) fn new(px: &[[u8; 4]], w: usize, place: &Place) -> Option<Self> {
        let mut covered: Option<Rect> = None;
        for (y, row) in px.chunks_exact(w).enumerate() {
            let shown = |p: &[u8; 4]| p[3] > 0;
            if let (Some(first), Some(last)) = (row.iter().position(shown), row.iter().rposition(shown)) {
                let ends = Rect::from_points(place.at(first, y), place.at(last, y));
                covered = Some(covered.map_or(ends, |c| c.union(ends)));
            }
        }
        let covered = covered.filter(Rect::is_finite)?;
        let [a, b, c, d, _, _] = place.to_rel.as_coeffs();
        Some(Self { center: covered.center(), half: 0.5 * covered.size().to_vec2(), pixel: Vec2::new(a.abs() + c.abs(), b.abs() + d.abs()) })
    }

    /// Does `q` lie in the bounds, beyond the pixels that their sides cut across?
    pub(super) fn holds(&self, q: Point) -> bool {
        let (d, inner) = (q - self.center, self.half - 0.9 * self.pixel);
        d.x.abs() <= inner.x && d.y.abs() <= inner.y
    }

    /// [`Self::holds`], but all of an object that is at most two pixels thick lies in them.
    pub(super) fn encloses(&self, q: Point) -> bool {
        let within = |d: f64, half: f64, pixel: f64| d.abs() <= if half < 0.9 * pixel { half + 0.1 * pixel } else { half - 0.9 * pixel };
        let d = q - self.center;
        within(d.x, self.half.x, self.pixel.x) && within(d.y, self.half.y, self.pixel.y)
    }

    /// Does `q` lie in the bounds, the outermost pixels included?
    pub(super) fn reaches(&self, q: Point) -> bool {
        let (d, outer) = (q - self.center, self.half + 0.1 * self.pixel);
        d.x.abs() <= outer.x && d.y.abs() <= outer.y
    }

    /// The point nearest `q` in the bounds, `inset` pixels in from the outermost ones.
    fn nearest(&self, q: Point, inset: f64) -> Point {
        let (d, far) = (q - self.center, self.half - inset * self.pixel);
        let (x, y) = (far.x.max(0.0), far.y.max(0.0));
        self.center + Vec2::new(d.x.clamp(-x, x), d.y.clamp(-y, y))
    }

    /// How far `q` lies towards the light at `toward`: 0 on the side of the bounds away from it, 1
    /// on the side facing it.
    fn ramp(&self, q: Point, toward: Vec2) -> f64 {
        let half = self.half + 0.5 * self.pixel;
        let span = 2.0 * ((half.x * toward.x).abs() + (half.y * toward.y).abs());
        if span > 0.0 { (0.5 + (q - self.center).dot(toward) / span).clamp(0.0, 1.0) } else { 0.5 }
    }
}

/// A plane of values over a raster. Past the raster its edge values carry on.
#[derive(Clone)]
pub(super) struct Field {
    pub(super) v: Vec<f32>,
    pub(super) w: usize,
    pub(super) h: usize,
}

impl Field {
    /// The object's tones: the mean of its red, green and blue over white. The pixels past
    /// `bounds` repeat the outermost ones, and a pixel that the sides cut across lies over the tone
    /// next to it inside.
    fn tones(px: &[[u8; 4]], w: usize, h: usize, place: &Place, bounds: &Bounds) -> Self {
        let mean = |p: [u8; 4]| (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 765.0;
        let on_white = |p: [u8; 4]| mean(p) + 1.0 - f32::from(p[3]) / 255.0;
        let v = px
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if p[3] == 255 {
                    return mean(*p);
                }
                let q = place.at(i % w, i / w);
                if bounds.holds(q) {
                    return on_white(*p);
                }
                // The outermost pixel here (`p` itself on the sides) and the one next to it inside.
                let nearest = |inset: f64| place.index(bounds.nearest(q, inset)).and_then(|k| px.get(k)).unwrap_or(p);
                let (edge, inner) = (nearest(0.0), nearest(1.0));
                if inner[3] <= edge[3] {
                    return on_white(*edge);
                }
                // The side cuts across the outermost pixel. Only the part of it past the side takes
                // the tone inside: art that is see-through all over lies over white here too.
                let share = f32::from(edge[3]) / f32::from(inner[3]);
                mean(*edge) + share * (1.0 - f32::from(inner[3]) / 255.0) + (1.0 - share) * on_white(*inner)
            })
            .collect();
        Self { v, w, h }
    }

    /// The tones that faint art would have if it covered fully: as if the coverage of its most opaque
    /// pixel were all of it.
    pub(super) fn covered_fully(mut self, px: &[[u8; 4]]) -> Self {
        let cover = f32::from(px.iter().map(|p| p[3]).max().unwrap_or(255).max(1)) / 255.0;
        if cover < 1.0 {
            for v in &mut self.v {
                *v = (1.0 - (1.0 - *v) / cover).max(0.0);
            }
        }
        self
    }

    /// 1 where the value reaches `level`, else 0.
    fn split(mut self, level: f64) -> Self {
        for v in &mut self.v {
            *v = if f64::from(*v) >= level - LEVEL { 1.0 } else { 0.0 };
        }
        self
    }

    /// Gaussian blur of `sigma` pixels (three box passes along each axis).
    fn soften(self, sigma: f64) -> Self {
        self.boxes(sigma, 0.5 * ((4.0 * sigma * sigma + 1.0).sqrt() - 1.0))
    }

    /// Gaussian blur of `sigma` pixels, as [`Self::soften`], but as exact below 2 pixels as above.
    pub(super) fn blur(self, sigma: f64) -> Self {
        // Each box holds `whole` pixels on each side of its middle one and a share of the next two,
        // chosen so that its variance is a third of σ².
        let whole = (0.5 * ((4.0 * sigma * sigma + 1.0).sqrt() - 1.0)).floor();
        let (width, next) = (2.0 * whole + 1.0, (whole + 1.0) * (whole + 1.0));
        let third = sigma * sigma / 3.0;
        let share = (third * width - whole * (whole + 1.0) * width / 3.0) / (2.0 * (next - third));
        self.boxes(sigma, whole + share.clamp(0.0, 1.0))
    }

    /// Three passes along each axis of a box that reaches `half` pixels past its middle one, for a
    /// blur of `sigma` pixels.
    fn boxes(mut self, sigma: f64, half: f64) -> Self {
        if sigma.is_nan() || sigma <= 0.05 || self.v.is_empty() {
            return self;
        }
        let mut tmp = vec![0.0; self.v.len()];
        let mut long = Vec::new();
        for (len, other) in [(self.w, self.h), (self.h, self.w)] {
            // The box's ends may cover part of a pixel.
            let half = half.min(2.0 * len as f64);
            for _ in 0..3 {
                for (row, out) in self.v.chunks_exact(len).zip(tmp.chunks_exact_mut(len)) {
                    box_row(row, out, half, &mut long);
                }
                std::mem::swap(&mut self.v, &mut tmp);
            }
            transpose(&self.v, &mut tmp, len, other);
            std::mem::swap(&mut self.v, &mut tmp);
        }
        self
    }

    pub(super) fn get(&self, x: isize, y: isize) -> f64 {
        let (x, y) = (x.clamp(0, self.w as isize - 1) as usize, y.clamp(0, self.h as isize - 1) as usize);
        self.v.get(y * self.w + x).map_or(0.0, |v| f64::from(*v))
    }

    /// The value at `q` (relative to the object's center), between the pixels around it.
    pub(super) fn read(&self, q: Point, place: &Place) -> f64 {
        let p = place.to_px * q;
        let (x, y) = (p.x.clamp(-1.0, self.w as f64 + 1.0) - 0.5, p.y.clamp(-1.0, self.h as f64 + 1.0) - 0.5);
        let (i, j) = (x.floor(), y.floor());
        let (fx, fy) = (x - i, y - j);
        let (i, j) = (i as isize, j as isize);
        let row = |j: isize| self.get(i, j) * (1.0 - fx) + self.get(i + 1, j) * fx;
        row(j) * (1.0 - fy) + row(j + 1) * fy
    }

    /// The slope at pixel (`x`, `y`) per document unit along the document's axes.
    pub(super) fn slope(&self, x: usize, y: usize, place: &Place) -> Vec2 {
        let (x, y) = (x as isize, y as isize);
        let gx = 0.5 * (self.get(x + 1, y) - self.get(x - 1, y));
        let gy = 0.5 * (self.get(x, y + 1) - self.get(x, y - 1));
        let [a, b, c, d, _, _] = place.to_px.as_coeffs();
        Vec2::new(gx * a + gy * b, gx * c + gy * d)
    }
}

/// `row` averaged over `half` pixels to each side of every pixel, the end values carrying on past
/// the ends. `long` is scratch space.
fn box_row(row: &[f32], out: &mut [f32], half: f64, long: &mut Vec<f32>) {
    let (Some(first), Some(last)) = (row.first(), row.last()) else { return };
    let whole = half.floor() as usize;
    let part = half - half.floor();
    let norm = 1.0 / (2.0 * half + 1.0);
    // The row with `whole` + 1 more values at each end.
    long.clear();
    long.extend(std::iter::repeat_n(*first, whole + 1));
    long.extend_from_slice(row);
    long.extend(std::iter::repeat_n(*last, whole + 1));
    let mut sum: f64 = long.iter().skip(1).take(2 * whole + 1).map(|v| f64::from(*v)).sum();
    let ends = long.iter().zip(long.iter().skip(1)).zip(long.iter().skip(2 * whole + 2));
    for (o, ((before, leaving), after)) in out.iter_mut().zip(ends) {
        let (before, after) = (f64::from(*before), f64::from(*after));
        *o = ((sum + part * (before + after)) * norm) as f32;
        sum += after - f64::from(*leaving);
    }
}

/// Where the Sketch filters start: the raster's place, the object's bounds and its tones; `None`
/// when there is nothing to draw.
pub(super) fn start(px: &[[u8; 4]], w: usize, h: usize, space: &PixelSpace) -> Option<(Place, Bounds, Field)> {
    if w == 0 || h == 0 || w.checked_mul(h) != Some(px.len()) {
        return None;
    }
    let place = Place::new(space, w, h)?;
    let bounds = Bounds::new(px, w, &place)?;
    let tones = Field::tones(px, w, h, &place, &bounds);
    // An ink plane without ink stays empty: the shading of the other plane would print twice.
    let blank = || tones.v.iter().all(|v| f64::from(*v) >= 1.0 - LEVEL);
    if matches!(space.channels, Channels::CmyPlane | Channels::KPlane) && blank() {
        return None;
    }
    Some((place, bounds, tones))
}

/// The σ (points) Bas Relief softens the tones by before it carves them, for Detail `detail`
/// (1..15): how wide the rims are.
fn carving(detail: f64) -> f64 {
    0.4 + 0.3 * (15.0 - detail.clamp(1.0, 15.0))
}

/// The σ (points) that rounds Bas Relief's carving for Smoothness `smoothness` (1..15).
fn rounding(smoothness: f64) -> f64 {
    0.5 * (smoothness.clamp(1.0, 15.0) - 1.0)
}

/// How far (points) Bas Relief's rims lie from the tones that cast them: the two softenings, and the
/// slope between them.
pub(super) fn relief_carry(detail: f64, smoothness: f64) -> f64 {
    3.0 * (carving(detail) + rounding(smoothness)) + NEAR
}

/// Bas Relief: the object carved in low relief and lit from `light`. Flat areas run from white on
/// the side facing the light to black on the other. An edge that gets lighter towards the light is
/// white, one that gets darker is black, even where the tones barely change. `detail` (1..15)
/// narrows the carving and `smoothness` (1..15) rounds it.
pub(super) fn bas_relief(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, detail: f64, smoothness: f64, light: Light) {
    if !(detail.is_finite() && smoothness.is_finite()) {
        return;
    }
    let Some((place, bounds, tones)) = start(px, w, h, space) else { return };
    let tones = tones.soften(carving(detail) / place.px);
    let toward = light.toward();
    // The slope (tones per point) that is shaded halfway.
    const HALFWAY: f64 = 0.003;
    let mut relief = Field { v: Vec::with_capacity(px.len()), w, h };
    for y in 0..h {
        for x in 0..w {
            let rise = tones.slope(x, y, &place).dot(toward);
            relief.v.push(shaded(bounds.ramp(place.at(x, y), toward), rise / (rise.abs() + HALFWAY)) as f32);
        }
    }
    let relief = relief.soften(rounding(smoothness) / place.px);
    place.each(px, |x, y, p| paint(p, relief.get(x as isize, y as isize)));
}

/// The σ (points) of the surface Chrome polishes for Smoothness `smoothness` (0..10).
fn polish(smoothness: f64) -> f64 {
    2.6 + 0.45 * smoothness.clamp(0.0, 10.0)
}

/// Chrome: the object's tones as a polished surface, high where they are light, that mirrors the
/// object itself. A flat place shows the tone there. The steeper the surface, the further towards
/// the lighter side, and from the object's middle, the place it mirrors. `detail` (0..10) adds
/// finer relief to the surface and `smoothness` (0..10) evens it.
pub(super) fn chrome(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, detail: f64, smoothness: f64) {
    if !(detail.is_finite() && smoothness.is_finite()) {
        return;
    }
    let Some((place, bounds, tones)) = start(px, w, h, space) else { return };
    // The slopes (tones per point) at which the mirrored place is about halfway to the middle, and
    // halfway along its reach from there.
    const TO_MIDDLE: f64 = 1.0 / 190.0;
    const TO_SIDE: f64 = 0.014;
    let sigma = polish(smoothness) / place.px;
    let fine = 0.01 * detail.clamp(0.0, 10.0);
    let mut surface = tones.clone().soften(sigma);
    if fine > 0.0 {
        let finer = tones.clone().soften(0.35 * sigma);
        for (s, f) in surface.v.iter_mut().zip(finer.v) {
            *s += (f - *s) * fine as f32;
        }
    }
    let reach = 1.4 * bounds.half.x.max(bounds.half.y);
    // What each pixel mirrors.
    let mut seen: Vec<Point> = Vec::with_capacity(px.len());
    for y in 0..h {
        for x in 0..w {
            let q = place.at(x, y);
            let slope = surface.slope(x, y, &place);
            let steep = slope.hypot2().sqrt();
            let k = steep / TO_MIDDLE;
            let out = 1.0 - k / (k * k + 1.0).sqrt();
            let q = bounds.center + (q - bounds.center) * out + slope * (reach / (steep + TO_SIDE));
            seen.push(bounds.nearest(q, 0.0));
        }
    }
    // Where neighboring pixels mirror places far apart, each shows the average of what lies
    // between them.
    const SOFTENED: [f64; 4] = [0.6, 1.5, 4.0, 10.0];
    let levels = SOFTENED.map(|s| tones.clone().soften(s / place.px));
    place.each(px, |x, y, p| {
        let at = |x: usize, y: usize| seen.get(y.min(h - 1) * w + x.min(w - 1)).copied().unwrap_or(Point::ZERO);
        let q = at(x, y);
        let across = at(x + 1, y) - at(x.saturating_sub(1), y);
        let down = at(x, y + 1) - at(x, y.saturating_sub(1));
        // Per point, so that a finer raster shows the same picture.
        let apart = 0.2 * across.hypot2().max(down.hypot2()).sqrt() / place.px;
        let mut pairs = SOFTENED.iter().zip(&levels).zip(SOFTENED.iter().zip(&levels).skip(1));
        let v = match pairs.find(|(_, (far, _))| apart < **far) {
            Some(((near, level), _)) if apart <= *near => level.read(q, &place),
            Some(((near, level), (far, next))) => {
                let (v, share) = (level.read(q, &place), (apart / near).ln() / (far / near).ln());
                v + (next.read(q, &place) - v) * share
            }
            None => levels.last().map_or(1.0, |level| level.read(q, &place)),
        };
        paint(p, v);
    });
}

/// Note Paper: the object split into two grays, cut from grainy paper and lit from the top. Tones
/// from `balance` (0..50, over 50) up are light paper, darker ones dark paper. `graininess` (0..10)
/// roughens the paper and `relief` (0..50) sets how strongly its grain and the edges between the
/// two papers stand out.
pub(super) fn note_paper(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, balance: f64, graininess: f64, relief: f64) {
    if !(balance.is_finite() && graininess.is_finite() && relief.is_finite()) {
        return;
    }
    let Some((place, bounds, tones)) = start(px, w, h, space) else { return };
    const DARK: f64 = 0.68;
    const LIGHT: f64 = 0.95;
    let paper = tones.split(balance.clamp(0.0, 50.0) / 50.0);
    let height = (relief.clamp(0.0, 50.0) / 11.0).powf(2.3);
    let grain = 0.02 * graininess.clamp(0.0, 10.0);
    let mut surface = paper.clone();
    for (i, v) in surface.v.iter_mut().enumerate() {
        // Past the sides the outermost fibers go on, as the tones do.
        let q = bounds.nearest(place.at(i % w, i / w), 0.0);
        let fiber = if grain > 0.0 { grain * smooth_noise(SALT_PAPER, q + Vec2::new(0.5, 0.5), 1.0) } else { 0.0 };
        *v = 1.2 * *v + fiber as f32;
    }
    // Fibers lie flat: the surface is evened over three points along and none across, which makes
    // the grain three points long and one high.
    let along = Vec2::new(NEAR, 0.0);
    let v = (0..px.len()).map(|i| {
        let q = place.at(i % w, i / w);
        ((surface.read(q - along, &place) + surface.read(q, &place) + surface.read(q + along, &place)) / 3.0) as f32
    });
    let surface = Field { v: v.collect(), w, h };
    let down = Vec2::new(0.0, NEAR);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let rise = surface.read(q + down, &place) - surface.read(q - down, &place);
        let level = DARK + (LIGHT - DARK) * paper.get(x as isize, y as isize);
        paint(p, level + height * rise);
    });
}

/// The σ (points) that simplifies Plaster's shapes for Smoothness `smoothness` (1..15).
fn molding(smoothness: f64) -> f64 {
    0.3 + 0.185 * smoothness.clamp(1.0, 15.0)
}

/// The σ (points) of the slopes round Plaster's shapes.
const BEVEL: f64 = 3.4;
/// The σ (points) of the shapes' own sides.
const SIDES: f64 = 2.1;

/// How far (points) Plaster's slopes lie from the tones that raise them: the shapes' softening, that
/// of the slopes, and the place beside a pixel that lights it.
pub(super) fn plaster_carry(smoothness: f64) -> f64 {
    3.0 * (molding(smoothness) + BEVEL) + 2.0 * NEAR
}

/// Plaster: the object molded in gray plaster and lit from `light`. Tones below `image_balance`
/// (1..50, over 50) stand up as flat black shapes. The lighter ones are plaster that runs from
/// white on the side facing the light to black on the other, with a bright slope on the side of
/// each shape facing the light and a dark one behind it. `smoothness` (1..15) simplifies the
/// shapes.
pub(super) fn plaster(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, image_balance: f64, smoothness: f64, light: Light) {
    if !(image_balance.is_finite() && smoothness.is_finite()) {
        return;
    }
    let Some((place, bounds, tones)) = start(px, w, h, space) else { return };
    let balance = image_balance.clamp(1.0, 50.0) / 50.0;
    let mut shapes = tones.split(balance).soften(molding(smoothness) / place.px);
    // The simplified shapes, their sides steep but not jagged. The balance decides here too which
    // of the small shapes stay. A low one still leaves wide dark areas black.
    const STEEP: f32 = 2.25;
    let level = ((0.78 * balance) as f32).max(0.5 / STEEP);
    for v in &mut shapes.v {
        *v = ((*v - level) * STEEP + 0.5).clamp(0.0, 1.0);
    }
    let height = shapes.clone().soften(BEVEL / place.px);
    let sides = shapes.soften(SIDES / place.px);
    let toward = light.toward();
    let across: Vec<f32> = (0..px.len()).map(|i| height.slope(i % w, i / w, &place).dot(toward) as f32).collect();
    let across = Field { v: across, w, h };
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let rise = across.read(q + toward * NEAR, &place);
        let plaster = shaded(bounds.ramp(q, toward), (7.6 * BEVEL * rise).tanh());
        let level = sides.get(x as isize, y as isize);
        // A thin gray line marks the foot of each shape, whatever the light.
        let foot = 0.29 * (-((level - 0.56) / 0.27).powi(2)).exp();
        paint(p, (plaster * step(level / 0.55)).max(foot));
    });
}

/// The σ (points) of the ragged band between Torn Edges' pieces for Smoothness `smoothness` (0..15).
fn torn_band(smoothness: f64) -> f64 {
    6.6 - 0.42 * smoothness.clamp(0.0, 15.0)
}

/// How far (points) the tones lie that decide a pixel of Torn Edges.
pub(super) fn torn_carry(smoothness: f64) -> f64 {
    3.0 * torn_band(smoothness)
}

/// Torn Edges: the object in black and white pieces of torn paper. Tones from `image_balance`
/// (0..50, over 50) up are white, darker ones black. `smoothness` (0..15) narrows the ragged band
/// between them and keeps smaller pieces, and `contrast` (0..20) hardens the change from black to
/// white, to pure black and white at 20.
pub(super) fn torn_edges(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, image_balance: f64, smoothness: f64, contrast: f64) {
    if !(image_balance.is_finite() && smoothness.is_finite() && contrast.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let pieces = tones.split(image_balance.clamp(0.0, 50.0) / 50.0).soften(torn_band(smoothness) / place.px);
    // How white a place must be round about to be white, and how far the tear strays from it. The
    // tear stays short of 0 and 1, so at full contrast flat areas have no specks.
    const TEAR: f64 = 0.3;
    const STRAY: f64 = 0.24;
    let soft = 1.0 - contrast.clamp(0.0, 20.0) / 20.0;
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y) + Vec2::new(0.5, 0.5);
        let white = pieces.get(x as isize, y as isize) + STRAY * smooth_noise(SALT_TORN, q, 1.6) - TEAR;
        let v = if soft > 0.0 { white / soft + 0.5 } else { f64::from(u8::from(white >= 0.0)) };
        paint(p, v);
    });
}
