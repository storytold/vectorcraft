//! Effect › Artistic (Colored Pencil, Neon Glow, Plastic Wrap, Poster Edges, Rough Pastels and
//! Underpainting): filters that draw an object again from its tones and its edges. Original
//! filters built from textbook operations (blurs, medians, distances, smears along a line).
//!
//! They read only the raster: past its edges the nearest pixels go on. What an object doesn't
//! cover is filled from the nearest pixel it covers ([`Art::grown`]) or white paper
//! ([`Art::on_paper`]), and Underpainting leaves it out. Lengths are in document units, and coverage
//! is kept.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};

use craft_geom::{Point, Vec2};

use super::patches::{Canvas, FAINT};
use super::pixelate::{Place, value_noise};
use super::texture::{Light, Texture, premultiply};
use super::{Channels, Gauss, PixelSpace, box_plane, near_plane, transpose};

const SALT_PENCIL: u64 = 304;
const SALT_THREAD: u64 = 200;

/// The directions (document axes, y down) of Colored Pencil's two hatchings.
const HATCHES: [Vec2; 2] = [Vec2::new(FRAC_1_SQRT_2, -FRAC_1_SQRT_2), Vec2::new(FRAC_1_SQRT_2, FRAC_1_SQRT_2)];

/// How far (points) a pencil line picks up its color, each way, and in how many steps.
const PICK: f64 = 7.0;
const PICKS: isize = 5;

/// The direction (document axes, y down) that Rough Pastels drags color in.
const DRAG: Vec2 = Vec2::new(0.8, -0.6);

/// How far apart (points) the canvas threads lie at 100 % scaling.
const THREAD: f64 = 2.95;

/// One value (0..255) per pixel.
type Plane = Vec<f32>;

/// A surface that a filter paints on: `texture` scaled by `scaling` (0.5..2), in relief as strong
/// as `relief` (0..50), lit from `light`, its heights turned over by `invert`.
pub(super) struct Surface<'a> {
    pub(super) texture: &'a Texture,
    pub(super) scaling: f64,
    pub(super) relief: f64,
    pub(super) light: Light,
    pub(super) invert: bool,
}

impl Surface<'_> {
    fn usable(&self) -> bool {
        self.scaling.is_finite() && self.scaling > 0.0 && self.relief.is_finite()
    }

    /// How much light (-1..1, 0 for a level surface) each pixel of `place` gets.
    fn shades(&self, place: &Place) -> Plane {
        let toward = self.light.toward();
        let turn = if self.invert { -1.0 } else { 1.0 };
        // Canvas threads finer than two pixels fade instead of aliasing.
        let fade = (1.5 * self.scaling / place.px).min(1.0) * turn;
        // Slopes over a quarter point of the surface, or half a pixel where pixels are larger.
        let step = (0.25f64).max(0.5 * place.px / self.scaling);
        let mut out = Vec::with_capacity(place.w * place.h);
        for y in 0..place.h {
            for x in 0..place.w {
                let q = place.at(x, y);
                let p = Point::new(q.x / self.scaling, q.y / self.scaling);
                let shade = if matches!(self.texture, Texture::Canvas) {
                    // Light from above or below shows the threads across, light from the side those
                    // up and down.
                    let side = if toward.x == 0.0 { 0.0 } else { toward.x * thread(SALT_THREAD + 4, p.y, p.x) };
                    let upright = if toward.y == 0.0 { 0.0 } else { toward.y * thread(SALT_THREAD, p.x, p.y) };
                    -(side + upright) * fade
                } else {
                    let d = toward * step;
                    (self.texture.height(p - d) - self.texture.height(p + d)) / step * turn
                };
                out.push(if shade.is_finite() { shade.clamp(-1.0, 1.0) as f32 } else { 0.0 });
            }
        }
        out
    }
}

/// The light on uneven canvas threads (-1..1) that run along `along`, at `across` (points).
fn thread(salt: u64, along: f64, across: f64) -> f64 {
    let wander = value_noise(salt, along / 7.0, across / 3.0);
    let depth = value_noise(salt + 1, along / 5.0, across / 1.5);
    let fibre = value_noise(salt + 2, along / 2.5, across / 1.2);
    ((TAU * (across / THREAD + 0.45 * wander)).sin() * (0.5 + 0.7 * depth) + 1.1 * (fibre - 0.5)).clamp(-1.0, 1.0)
}

/// An object's colors as planes, on a raster of usable size.
struct Art {
    place: Place,
    w: usize,
    h: usize,
    color: [Plane; 3],
    channels: Channels,
}

impl Art {
    fn new(px: &[[u8; 4]], w: usize, h: usize, space: &PixelSpace) -> Option<Self> {
        let place = Place::new(space, w, h)?;
        if w == 0 || h == 0 || px.len() != w * h || px.iter().all(|p| p[3] == 0) {
            return None;
        }
        Some(Art { place, w, h, color: Default::default(), channels: space.channels })
    }

    /// The object on white paper.
    fn on_paper(px: &[[u8; 4]], w: usize, h: usize, space: &PixelSpace) -> Option<Self> {
        let mut art = Self::new(px, w, h, space)?;
        art.color = [0, 1, 2].map(|c| px.iter().map(|p| f32::from(p[c]) + 255.0 - f32::from(p[3])).collect());
        Some(art)
    }

    /// The object's straight colors. A pixel too faint for 8 bits to hold its color takes that of
    /// the nearest that isn't, or keeps its own where that is more than `lent` (document units) away.
    /// One that the object doesn't cover takes the color of the nearest that it does. A filter that
    /// looks `lent` around a pixel meets no color that 8 bits don't hold around one that isn't faint.
    fn grown(px: &[[u8; 4]], w: usize, h: usize, space: &PixelSpace, lent: f64) -> Option<Self> {
        let mut art = Self::new(px, w, h, space)?;
        let mut from: Vec<u32> = (0..px.len() as u32).collect();
        // The distances from the pixels of alpha `least` or more.
        let nearest = |least: u8, from: &mut Vec<u32>| {
            let start = px.iter().map(|p| if p[3] >= least { 0.0 } else { f32::INFINITY }).collect();
            art.distances(start, 1.0, Some(from))
        };
        if px.iter().any(|p| (1..FAINT).contains(&p[3])) {
            // A neighbor counts as near however large the pixels are.
            let lent = lent.max(1.5 * art.place.px) as f32;
            let far = nearest(FAINT, &mut from);
            for (k, (from, far)) in from.iter_mut().zip(far).enumerate() {
                if far > lent {
                    *from = k as u32;
                }
            }
        }
        if px.iter().any(|p| p[3] == 0) {
            nearest(1, &mut from);
        }
        art.color = [0, 1, 2].map(|c| {
            let of = |k: &u32| px.get(*k as usize).map_or(0.0, |p| (255.0 * f32::from(p[c]) / f32::from(p[3].max(1))).min(255.0));
            from.iter().map(of).collect()
        });
        Some(art)
    }

    /// Whether the colors are the black ink of a CMYK object. Shading that darkens goes in its other
    /// inks: in both, it would darken twice.
    fn black_ink(&self) -> bool {
        self.channels == Channels::KPlane
    }

    /// The largest channel of each pixel: how light its color is, whatever its hue.
    fn tone(&self) -> Plane {
        let [r, g, b] = &self.color;
        r.iter().zip(g).zip(b).map(|((r, g), b)| r.max(*g).max(*b)).collect()
    }

    /// The mean channel of each pixel.
    fn grey(&self) -> Plane {
        let [r, g, b] = &self.color;
        r.iter().zip(g).zip(b).map(|((r, g), b)| (r + g + b) / 3.0).collect()
    }

    /// `length` (document units) in pixels, no more than the raster is wide or high.
    fn pixels(&self, length: f64) -> f64 {
        (length / self.place.px).clamp(0.0, self.w.max(self.h) as f64)
    }

    /// The step in whole pixels that comes nearest to `v` (document units).
    fn step(&self, v: Vec2) -> (isize, isize) {
        let d = self.place.to_px * v.to_point() - self.place.to_px * Point::ZERO;
        let far = (self.w.max(self.h)) as f64;
        (d.x.clamp(-far, far).round() as isize, d.y.clamp(-far, far).round() as isize)
    }

    /// The index of the pixel `by` away from (`x`, `y`), or of the one at the raster's edge there.
    fn shifted(&self, x: usize, y: usize, by: (isize, isize)) -> usize {
        y.saturating_add_signed(by.1).min(self.h - 1) * self.w + x.saturating_add_signed(by.0).min(self.w - 1)
    }

    /// A plane of `f` of each pixel's column, row and index.
    fn map(&self, mut f: impl FnMut(usize, usize, usize) -> f32) -> Plane {
        (0..self.w * self.h).map(|k| f(k % self.w, k / self.w, k)).collect()
    }

    /// `plane` softened by a Gaussian of `sigma` document units ([`softened`]).
    fn soft(&self, plane: &[f32], sigma: f64) -> Plane {
        softened(plane, self.w, self.h, self.pixels(sigma))
    }

    /// The smallest, over all pixels, of the value in `plane` plus `slope` times the distance (in
    /// document units) from there, measured along rows, columns and diagonals. `from` takes, from
    /// there, the entry of the pixel it is found at.
    fn distances(&self, mut plane: Plane, slope: f64, mut from: Option<&mut Vec<u32>>) -> Plane {
        let (w, h) = (self.w, self.h);
        let straight = (slope * self.place.px) as f32;
        let diagonal = straight * std::f32::consts::SQRT_2;
        let mut take = |plane: &mut Plane, k: usize, other: usize, by: f32| {
            let v = plane[other] + by;
            if v < plane[k] {
                plane[k] = v;
                if let Some(from) = from.as_deref_mut() {
                    from[k] = from[other];
                }
            }
        };
        for down in [true, false] {
            for row in 0..h {
                let y = if down { row } else { h - 1 - row };
                let last = (row > 0).then(|| if down { (y - 1) * w } else { (y + 1) * w });
                let own = y * w;
                if let Some(last) = last {
                    for x in 0..w {
                        take(&mut plane, own + x, last + x, straight);
                        if x > 0 {
                            take(&mut plane, own + x, last + x - 1, diagonal);
                        }
                        if x + 1 < w {
                            take(&mut plane, own + x, last + x + 1, diagonal);
                        }
                    }
                }
                for x in 1..w {
                    take(&mut plane, own + x, own + x - 1, straight);
                }
                for x in (1..w).rev() {
                    take(&mut plane, own + x - 1, own + x, straight);
                }
            }
        }
        plane
    }

    /// Exaggerate each pixel's difference from its four neighbors a document unit away (a pixel
    /// where those are larger) by `amount`.
    fn sharpen(&mut self, amount: f32) {
        let far = self.pixels(1.0).round().max(1.0) as isize;
        let amount = amount * (1.0 / self.place.px as f32).min(1.0);
        self.color = [0, 1, 2].map(|c| {
            let plane = &self.color[c];
            self.map(|x, y, k| {
                let around: f32 = [(far, 0), (-far, 0), (0, far), (0, -far)].iter().map(|by| plane[self.shifted(x, y, *by)]).sum();
                plane[k] + amount * (plane[k] - around / 4.0)
            })
        });
    }

    /// The colors painted back over `px`, whose coverage stays.
    fn paint(&self, px: &mut [[u8; 4]]) {
        let [r, g, b] = &self.color;
        for (((p, r), g), b) in px.iter_mut().zip(r).zip(g).zip(b) {
            if p[3] > 0 {
                *p = premultiply([*r, *g, *b].map(|v| v / 255.0), f32::from(p[3]) / 255.0);
            }
        }
    }
}

/// `plane`, `w` × `h` values, softened by a Gaussian of `sigma` pixels ([`Gauss`]). Past the edges
/// the nearest values go on.
pub(super) fn softened(plane: &[f32], w: usize, h: usize, sigma: f64) -> Plane {
    let mut out = plane.to_vec();
    let Some(gauss) = Gauss::of(sigma) else { return out };
    let mut tmp = vec![0.0; out.len()];
    for (len, other) in [(w, h), (h, w)] {
        match gauss {
            Gauss::Near(side) => {
                near_plane(&out, &mut tmp, len, side, true);
                std::mem::swap(&mut out, &mut tmp);
            }
            Gauss::Boxes(boxes) => match padding(boxes, len) {
                Some(past) => soft_padded(&mut out, len, boxes, past),
                None => soft_summed(&mut out, len, boxes),
            },
        }
        transpose(&out, &mut tmp, len, other);
        std::mem::swap(&mut out, &mut tmp);
    }
    out
}

/// How many pixels past each end of a row of `len` box passes of the radii `boxes` read, or `None`
/// when that is more than the row holds: padding it would take longer than softening it.
pub(super) fn padding(boxes: [usize; 3], len: usize) -> Option<usize> {
    let past: usize = boxes.iter().sum();
    (past <= len).then_some(past)
}

/// Soften the rows of `len` values of `plane` by box passes of the radii `boxes`, which read `past`
/// pixels past their ends. Each row goes on there in its end pixels. The sums leave out the value of
/// its first pixel, which keeps them short.
pub(super) fn soft_padded(plane: &mut [f32], len: usize, boxes: [usize; 3], past: usize) {
    let wide = len + 2 * past;
    let (mut line, mut next) = (vec![0.0f32; wide], vec![0.0f32; wide]);
    for row in plane.chunks_exact_mut(len) {
        let (first, last) = (row[0], row[len - 1]);
        line[..past].fill(0.0);
        for (l, v) in line[past..].iter_mut().zip(row.iter()) {
            *l = v - first;
        }
        line[past + len..].fill(last - first);
        for r in boxes {
            box_plane(&line, &mut next, wide, r);
            std::mem::swap(&mut line, &mut next);
        }
        for (v, l) in row.iter_mut().zip(&line[past..]) {
            *v = l + first;
        }
    }
}

/// What [`soft_padded`] does, in a time that doesn't depend on the radii: a box pass is a difference
/// of two running sums, so three passes are one of eight running sums of running sums of running
/// sums. Past the ends of a row, where its values stay the same, those are polynomials.
pub(super) fn soft_summed(plane: &mut [f32], len: usize, boxes: [usize; 3]) {
    // Where the eight sums are read, from a pixel's column, and whether they are added.
    let [a, b, c] = boxes.map(|r| [(r as i64 + 1, 1.0), (-(r as i64), -1.0)]);
    let ends = a.into_iter().flat_map(|(a, s)| b.map(|(b, t)| (a + b, s * t))).flat_map(|(a, s)| c.map(|(c, t)| (a + c, s * t)));
    let ends: Vec<(i64, f64)> = ends.collect();
    let share = 1.0 / boxes.iter().map(|r| (2 * r + 1) as f64).product::<f64>();
    let mut sums = Vec::with_capacity(len);
    for row in plane.chunks_exact_mut(len) {
        let (first, last) = (row[0], f64::from(row[len - 1] - row[0]));
        // The sums, up to but not including each column, of the row's values less its first, of
        // those sums, and of the sums of those.
        let (mut one, mut two, mut three) = (0.0f64, 0.0f64, 0.0f64);
        sums.clear();
        for v in row.iter() {
            sums.push(three);
            three += two;
            two += one;
            one += f64::from(v - first);
        }
        let sum = |at: i64| {
            if at <= 0 {
                return 0.0;
            }
            sums.get(at as usize).copied().unwrap_or_else(|| {
                let m = (at - len as i64) as f64;
                let pairs = m * (m - 1.0) / 2.0;
                three + m * two + pairs * one + pairs * (m - 2.0) / 3.0 * last
            })
        };
        for (x, v) in row.iter_mut().enumerate() {
            let all: f64 = ends.iter().map(|(by, sign)| sign * sum(x as i64 + by)).sum();
            *v = first + (all * share) as f32;
        }
    }
}

/// `v` darkened towards black by `shade` below 0, lightened by it above.
fn shaded(v: f32, shade: f32) -> f32 {
    v * (1.0 + shade)
}

/// Colored Pencil: the object in crossed pencil lines on gray paper. The lines along each diagonal
/// drag its colors, so marks narrower than they are long break up into hatching. They cover its
/// busy areas and the dark side of its edges, over a band that widens with `width` (1..24); its
/// flat areas stay paper, `paper` (0..50) from black to white. `pressure` (0..15) is how much paper
/// the lines hide.
pub(super) fn colored_pencil(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, width: f64, pressure: f64, paper: f64) {
    if ![width, pressure, paper].iter().all(|v| v.is_finite()) {
        return;
    }
    let width = width.clamp(1.0, 24.0);
    let Some(mut art) = Art::grown(px, w, h, space, pencil_far(width)) else { return };
    let press = (pressure.clamp(0.0, 15.0) / 9.0) as f32;
    let paper = (paper.clamp(0.0, 50.0) / 50.0 * 255.0) as f32;
    let tone = art.grey();
    // A band narrower than a pixel is drawn a pixel wide and fainter.
    let narrow = 4.5 + 0.7 * width;
    let band = narrow.max(art.place.px);
    let press = press * (narrow / band) as f32;
    let len = w * h;
    let mut drawn = [0, 1, 2].map(|_| vec![0.0f32; len]);
    let mut covered = vec![0.0f32; len];
    for (n, hatch) in HATCHES.into_iter().enumerate() {
        let taps: Vec<(isize, isize)> = (-PICKS..=PICKS).map(|i| art.step(hatch * (PICK * i as f64 / PICKS as f64))).collect();
        // The middle three of the colors along the line, by their tone.
        let middle = taps.len() / 2;
        let mut lines = [0, 1, 2].map(|_| vec![0.0f32; len]);
        let mut found = vec![(0.0f32, 0usize); taps.len()];
        for k in 0..len {
            for (f, by) in found.iter_mut().zip(&taps) {
                let at = art.shifted(k % w, k / w, *by);
                *f = (tone[at], at);
            }
            found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            for (line, color) in lines.iter_mut().zip(&art.color) {
                line[k] = found[middle - 1..=middle + 1].iter().map(|(_, at)| color[*at]).sum::<f32>() / 3.0;
            }
        }
        let [r, g, b] = &lines;
        let own = art.map(|_, _, k| (r[k] + g[k] + b[k]) / 3.0);
        let lightest = lightest_along(&art, own.clone(), hatch, band);
        // Fine marks that the lines leave out show how busy an area is. A mark that stands out by
        // itself doesn't count.
        let busy = art.map(|_, _, k| {
            let lost = (tone[k] - own[k]).abs();
            if lost < 24.0 { lost.min(8.0) } else { 0.0 }
        });
        let busy = art.soft(&busy, pencil_softness(width));
        for k in 0..len {
            let edge = (lightest[k] - own[k] - 5.0) / 8.0;
            let shown = (edge + (busy[k] - 1.5) / 1.2).clamp(0.0, 1.0);
            if shown <= 0.0 {
                continue;
            }
            // Each line presses a little differently.
            let q = art.place.at(k % w, k / w).to_vec2();
            let uneven = value_noise(SALT_PENCIL + n as u64, q.cross(hatch) / 0.9, q.dot(hatch) / 40.0) as f32 - 0.5;
            let share = shown * (press + 0.5 * uneven * press.min(1.0)).clamp(0.0, 1.0);
            covered[k] += share;
            for (sum, line) in drawn.iter_mut().zip(&lines) {
                sum[k] += share * line[k];
            }
        }
    }
    art.color = drawn.map(|sum| art.map(|_, _, k| if covered[k] < 1.0 { paper * (1.0 - covered[k]) + sum[k] } else { sum[k] / covered[k] }));
    art.sharpen(2.2);
    art.paint(px);
}

/// The lightest value of `plane` within `reach` (document units) each way along `dir`.
fn lightest_along(art: &Art, mut plane: Plane, dir: Vec2, reach: f64) -> Plane {
    // Each round takes the ends of a line that the one before has gone along.
    let mut done = 0.0;
    let reach = reach.min(art.place.px * (art.w.max(art.h)) as f64);
    #[allow(clippy::while_float, reason = "`reach` is no longer than the art's longer side, and each pass goes a pixel along it")]
    while done < reach {
        let far = (done + art.place.px).min(reach - done);
        let (ahead, behind) = (art.step(dir * far), art.step(dir * -far));
        if ahead == (0, 0) {
            break;
        }
        plane = art.map(|x, y, k| plane[k].max(plane[art.shifted(x, y, ahead)]).max(plane[art.shifted(x, y, behind)]));
        done += far;
    }
    plane
}

/// How far (document units) a filter reads that looks `far` around a pixel at [`Art::grown`]
/// colors: one that the object doesn't cover there takes its color from no farther away than the
/// pixel itself, along rows, columns and diagonals, and a faint one there from up to `far` on.
fn grown_reach(far: f64) -> f64 {
    3.1 * far
}

/// How far (document units) around a pixel Colored Pencil looks at pencil width `width` (1..24).
fn pencil_far(width: f64) -> f64 {
    PICK + (4.5 + 0.7 * width).max(3.0 * pencil_softness(width)) + 2.0
}

/// The softness (document units) of Colored Pencil's busy areas at pencil width `width` (1..24).
fn pencil_softness(width: f64) -> f64 {
    4.5 + 0.35 * width
}

/// How far (document units) Colored Pencil's steps look at pencil width `width`: the colors along a
/// line, the busy areas around a pixel, and the neighbors the lines are sharpened against. The second
/// time is for the color that a pixel there takes where the object doesn't cover it, and the last
/// step for the color that a faint one takes ([`Art::grown`]).
pub(super) fn colored_pencil_steps(width: f64) -> [f64; 7] {
    let width = width.clamp(1.0, 24.0);
    let busy = 3.0 * pencil_softness(width);
    [PICK, busy, 1.0, PICK, busy, 1.0, pencil_far(width)]
}

/// How widely (document units) Colored Pencil reads around a pixel at pencil width `width`.
pub(super) fn colored_pencil_reach(width: f64) -> f64 {
    grown_reach(pencil_far(width.clamp(1.0, 24.0)))
}

/// The softness (document units) of Neon Glow's narrow glow at `size` (-24..24); its wide one is
/// twice as soft.
fn glow_softness(size: f64) -> f64 {
    0.77 + 0.435 * size.abs().min(24.0)
}

/// How far (document units) around a pixel Neon Glow looks at `size`.
fn glow_far(size: f64) -> f64 {
    6.0 * glow_softness(size) + 1.0
}

/// How far (document units) Neon Glow reads around a pixel at `size`.
pub(super) fn neon_glow_reach(size: f64) -> f64 {
    grown_reach(glow_far(size))
}

/// How far (document units) Neon Glow's steps look at `size`: the softened tones, the color that a
/// pixel there takes where the object doesn't cover it, and the one a faint pixel takes
/// ([`Art::grown`]).
pub(super) fn neon_glow_steps(size: f64) -> [f64; 3] {
    [glow_far(size); 3]
}

/// Neon Glow: the object in grays with `colour` glowing in its light areas around darker ones. The
/// glow is white next to them, `colour` farther out, and dark in the middle of wide light areas;
/// it spreads as `size` says (up to 24), as far as `brightness` (0..50) lights it. Below 0, `size`
/// makes the dark areas glow over the grays instead. Coverage is kept.
pub(super) fn neon_glow(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, size: f64, brightness: f64, colour: [f32; 3]) {
    if ![size, brightness].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(mut art) = Art::grown(px, w, h, space, glow_far(size)) else { return };
    let brightness = brightness.clamp(0.0, 50.0);
    let grey: Plane = art.grey().into_iter().map(|v| v / 255.0).collect();
    let dark = size < 0.0;
    let near = art.soft(&grey, glow_softness(size));
    let wide = art.soft(&grey, 2.0 * glow_softness(size));
    let white = 1.0 / (1.0 - ((brightness + 2.0) / 51.7).min(0.97)) as f32;
    // Without brightness there is no color in the glow.
    let hue = white.powf(1.5) * (brightness / 5.0).min(1.0) as f32;
    let colour = colour.map(|v| v.clamp(0.0, 1.0));
    let lit = |k: usize, v: f32| {
        if dark {
            let own = grey[k];
            let glow = (1.0 - own) * v * (wide[k] * hue).clamp(0.0, 1.0);
            let base = own * (0.5 + 0.125 * white).min(1.0);
            return 1.0 - (1.0 - base) * (1.0 - glow);
        }
        let glow = v * ((1.0 - wide[k]) * hue).clamp(0.0, 1.0);
        grey[k] * (1.0 - (1.0 - ((1.0 - near[k]) * white).clamp(0.0, 1.0)) * (1.0 - glow))
    };
    art.color = colour.map(|v| art.map(|_, _, k| 255.0 * lit(k, v)));
    art.paint(px);
}

/// Plastic Wrap: the object under a shiny film. The film bulges over its flat areas, where the
/// light dims light colors and brightens dark ones more the farther they are from an edge, and it
/// folds over its busy areas, along winding lines. `highlight` (0..20) is how strong the light is;
/// `detail` (0..15) lets fainter edges shape the film, and `smoothness` (1..15) widens its folds.
/// Coverage is kept.
pub(super) fn plastic_wrap(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, highlight: f64, detail: f64, smoothness: f64) {
    if ![highlight, detail, smoothness].iter().all(|v| v.is_finite()) || highlight <= 0.0 {
        return;
    }
    // It reads the whole object, so color may come from anywhere in it.
    let Some(mut art) = Art::grown(px, w, h, space, f64::INFINITY) else { return };
    let light = (highlight.min(20.0) / 15.0) as f32;
    let detail = detail.clamp(0.0, 15.0);
    let smooth = smoothness.clamp(1.0, 15.0);
    let tone = art.grey();
    let pixel = art.place.px as f32;
    let slopes = |plane: &Plane| {
        let slope = |ahead: (isize, isize), behind: (isize, isize)| {
            art.map(|x, y, _| (plane[art.shifted(x, y, ahead)] - plane[art.shifted(x, y, behind)]) / (2.0 * pixel))
        };
        (slope((1, 0), (-1, 0)), slope((0, 1), (0, -1)))
    };
    // How far (points) the film rises from the edges: a faint edge holds it down less.
    let soft = art.soft(&tone, 1.2 + 0.1 * smooth);
    let gain = (0.25 * 1.16f64.powf(detail)) as f32;
    let held = |edge: f32| 24.0 / (0.35 + edge * gain);
    let (gx, gy) = slopes(&soft);
    // The object's outline holds the film down too. In a coarse raster a pixel it covers in part can
    // be all that lies past it.
    let outline = |x: usize, y: usize| {
        let around = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)].map(|by| u32::from(px[art.shifted(x, y, by)][3]));
        let (low, high) = around.iter().fold((255, 0), |(low, high), a| (low.min(*a), high.max(*a)));
        low == 0 || 10 * low < 9 * high
    };
    let start = art.map(|x, y, k| held(if outline(x, y) { 40.0 } else { gx[k].hypot(gy[k]).min(40.0) }));
    let lowest = held(40.0);
    let rise: Plane = art.distances(start, 1.0, None).into_iter().map(|d| d - lowest).collect();
    // Its height as a share of the highest point of the bulge around it.
    let top = art.distances(rise.iter().map(|d| -d).collect(), 0.7, None);
    let bulge = art.map(|_, _, k| rise[k] / (-top[k]).max(2.5));
    let bulge = art.soft(&bulge, 0.6 + 0.14 * smooth);
    // The folds follow the contours of the detail of their size, in lines of even width.
    let size = 1.0 + 0.3 * smooth;
    let (fine, coarse) = (art.soft(&tone, size), art.soft(&tone, 2.0 * size));
    let marks = art.map(|_, _, k| fine[k] - coarse[k]);
    let (gx, gy) = slopes(&marks);
    let strong = art.soft(&marks.iter().map(|v| v * v).collect::<Plane>(), 2.5 * size);
    let near = art.soft(&rise, 2.0);
    let line = (0.5 + 0.28 * smooth) as f32;
    let busy = art.map(|_, _, k| {
        let strong = strong[k].max(0.0).sqrt();
        let share = ((strong * (0.4 + 0.07 * detail as f32) - 0.35) / 1.2).clamp(0.0, 1.0);
        // A steep edge by itself makes no folds, nor does what lies far from any.
        share / (1.0 + (strong / 16.0).powi(2)) * (1.6 - near[k] / 10.0).clamp(0.0, 1.0)
    });
    let folds = art.map(|_, _, k| {
        let slope = gx[k].hypot(gy[k]);
        let off = marks[k] / (line * slope + 0.02 * strong[k].max(0.0).sqrt() + 1e-3);
        let facing = 0.5 - 0.5 * (0.6 * gx[k] + 0.8 * gy[k]) / (slope + 1e-3);
        (0.25 + 0.95 * facing) / (1.0 + off * off).powi(2)
    });
    let folds = art.soft(&folds, 0.5 + 0.05 * smooth);
    let around = art.soft(&tone, AMONG);
    let dim = if art.black_ink() { 0.0 } else { 0.14 * (3.0 * light).min(1.0) };
    let shine = art.map(|_, _, k| {
        // A bulge shines less among lighter colors, over near black and where it is very wide.
        let among = (1.0 - (around[k] - soft[k]).max(0.0) / 130.0).max(0.0);
        let wide = (2.1 + top[k] / 30.0).clamp(0.4, 1.0);
        let share = 0.5 * among * wide * (soft[k] / 50.0).min(1.0);
        let round = bulge[k].max(0.0).powf(2.0) * share * (1.0 - 0.75 * busy[k]);
        (round.max(0.85 * folds[k] * busy[k]) * light).clamp(0.0, 1.0)
    });
    art.color = [0, 1, 2].map(|c| {
        art.map(|_, _, k| {
            let v = art.color[c][k] * (1.0 - dim * (1.5 * bulge[k]).clamp(0.0, 1.0));
            v + (225.0 - v).max(0.0) * shine[k]
        })
    });
    art.paint(px);
}

/// Poster Edges: the object's tones in 2^(`posterization` + 1) even steps (`posterization` 0..6)
/// that keep its hues, with black lines on the darker side of its edges and along its outline. A
/// tone is a color's largest channel, so pure hues and white meet without a line. `thickness`
/// (0..10) widens the lines, and `intensity` (0..10) lets fainter edges take one. Coverage is kept.
pub(super) fn poster_edges(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, thickness: f64, intensity: f64, posterization: f64) {
    if ![thickness, intensity, posterization].iter().all(|v| v.is_finite()) {
        return;
    }
    let (Some(mut art), Some(sheet)) = (Art::grown(px, w, h, space, POSTER_FAR), Art::on_paper(px, w, h, space)) else { return };
    let steps = 2f32.powi(posterization.round().clamp(0.0, 6.0) as i32 + 1);
    let own = art.tone();
    let level: Plane = art.soft(&own, 0.8).into_iter().map(|v| (v / 255.0 * steps).round() / steps * 255.0).collect();
    // A pixel is on a line where it is darker than the mean of the tones around it. A line thinner
    // than a pixel is drawn a pixel wide and fainter.
    let tone = sheet.tone();
    let line = poster_line(thickness);
    let shown = line.max(0.9 * art.place.px);
    let share = (line / shown) as f32;
    let around = art.soft(&tone, shown);
    let tone = art.soft(&tone, 0.8);
    let faintest = 0.012;
    let range = (0.06 + 0.04 / (intensity.clamp(0.0, 10.0) + 0.3)) as f32;
    art.color = [0, 1, 2].map(|c| {
        art.map(|_, _, k| {
            let ink = if around[k] < 2.0 { 0.0 } else { ((1.0 - tone[k] / around[k] - faintest) / range).clamp(0.0, 1.0) };
            (art.color[c][k] * level[k] / own[k].max(1.0)).min(255.0) * (1.0 - ink * share)
        })
    });
    art.paint(px);
}

/// How widely (document units) Poster Edges averages the tones around a pixel at `thickness`.
fn poster_line(thickness: f64) -> f64 {
    1.2 + 0.29 * thickness.clamp(0.0, 10.0)
}

/// How far (document units) around a pixel the softened tones lie that choose Poster Edges' steps.
const POSTER_FAR: f64 = 3.0 * 0.8 + 1.0;

/// How far (document units) Poster Edges reads around a pixel at `thickness`.
pub(super) fn poster_edges_reach(thickness: f64) -> f64 {
    // The lines, and the softened tones that choose the steps.
    (3.0 * poster_line(thickness) + 2.0).max(grown_reach(POSTER_FAR))
}

/// How far (document units) Poster Edges' steps look: the softened tones, the color that a pixel there
/// takes where the object doesn't cover it, and the one a faint pixel takes ([`Art::grown`]).
pub(super) fn poster_edges_steps() -> [f64; 3] {
    [POSTER_FAR; 3]
}

/// The width (document units) of the windows Rough Pastels compares a color with.
const AROUND: f64 = 9.0;

/// How long (document units) Rough Pastels' strokes are at Stroke Length `length` (0..40).
fn drag_length(length: f64) -> f64 {
    5.0 + 1.2 * length.clamp(0.0, 40.0)
}

/// How far (document units) Rough Pastels reads around a pixel at Stroke Length `length`.
pub(super) fn rough_pastels_reach(length: f64) -> f64 {
    // A faint pixel takes its color from up to a stroke farther on.
    2.0 * drag_length(length) + AROUND + 2.0
}

/// The softness (document units) of Rough Pastels' windows: the mean over [`AROUND`], in the blur's terms.
fn pastel_window() -> f64 {
    AROUND / 12f64.sqrt()
}

/// How far (document units) Rough Pastels' steps look at Stroke Length `length`: the mean colors, how
/// much the art strays from them, and the color that a faint pixel takes ([`Art::grown`]).
pub(super) fn rough_pastels_steps(length: f64) -> [f64; 3] {
    [3.0 * pastel_window(), 3.0 * pastel_window(), drag_length(length)]
}

/// Rough Pastels: strokes `length` (0..40) long that drag the colors up to the right, those of the
/// white paper around the object included, on a `surface` whose raised parts take more of its own colors and whose hollows more of the dragged
/// ones. A higher `detail` (1..20) makes the strokes contrast more. Coverage is kept.
pub(super) fn rough_pastels(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, length: f64, detail: f64, surface: &Surface) {
    if ![length, detail].iter().all(|v| v.is_finite()) || !surface.usable() {
        return;
    }
    // The object's straight colors, translucent or not, with white paper where it covers nothing.
    let Some(mut art) = Art::grown(px, w, h, space, drag_length(length)) else { return };
    for color in &mut art.color {
        for (v, _) in color.iter_mut().zip(px.iter()).filter(|(_, p)| p[3] == 0) {
            *v = 255.0;
        }
    }
    let length = length.clamp(0.0, 40.0);
    let detail = detail.clamp(1.0, 20.0) as f32;
    let relief = surface.relief.clamp(0.0, 50.0) as f32;
    let shades = surface.shades(&art.place);
    let deep = (relief / 8.0).min(1.0) * (0.4 + 0.035 * relief);
    let contrast = 0.5 + 0.1 * detail;
    let streaks = (1.6 + 0.25 * detail) * (1.0 + 0.06 * length as f32);
    // The most (0..255) that a streak stands out.
    let most = 40.0 + 2.5 * length as f32;
    let own = (1.0 - (0.45 + length as f32 / 60.0)).max(0.15);
    let window = pastel_window();
    // The surface throws hardly any shade where the color is flat.
    let level = if art.black_ink() { 0.0 } else { 0.0012 * relief };
    let mut rough = vec![0.0f32; w * h];
    let around = [0, 1, 2].map(|c| art.soft(&art.color[c], window));
    for (color, around) in art.color.iter().zip(&around) {
        for ((r, v), a) in rough.iter_mut().zip(color).zip(around) {
            *r = r.max((v - a).abs());
        }
    }
    let rough = art.soft(&rough, window);
    art.color = [0, 1, 2].map(|c| {
        let color = &art.color[c];
        let dragged = dragged(&art, color, drag_length(length));
        let level_of = art.soft(&dragged, 0.75 * window);
        art.map(|_, _, k| {
            let (v, drag, mean) = (color[k], dragged[k], around[c][k]);
            let up = (0.5 + shades[k] * deep).clamp(0.0, 1.0);
            // Marks much fainter than the strokes are long go under in them.
            let mark = v - mean;
            let mark = mark * mark.abs() / (mark.abs() + 6.0 + 1.6 * length as f32);
            let streak = drag - level_of[k];
            let streak = streak * streaks * most / (most + streak.abs() * streaks);
            let hollow = drag + (drag - mean) * contrast * 0.4 + streak;
            let raised = v * own + drag * (1.0 - own) + mark * (contrast * 0.5 + 1.0 - own) + streak;
            let v = hollow + (raised - hollow) * up;
            shaded(v + shades[k] * rough[k].min(30.0) * relief / 20.0, 2.0 * (up - 0.5) * level)
        })
    });
    art.paint(px);
}

/// The colors `color` dragged `length` (document units) along [`DRAG`]: the mean of those behind
/// each pixel, the nearest half of them counting most.
fn dragged(art: &Art, color: &[f32], length: f64) -> Plane {
    // The mean of twice as many colors is that of two means, one as long behind the other.
    let rounds = art.pixels(length).max(1.0).log2().ceil().max(1.0) as i32;
    let mut mean = color.to_vec();
    let mut half = vec![];
    for round in 0..rounds {
        let back = art.step(DRAG * (-length * 0.5f64.powi(rounds - round)));
        let next = art.map(|x, y, k| 0.5 * (mean[k] + mean[art.shifted(x, y, back)]));
        half = std::mem::replace(&mut mean, next);
    }
    for (m, h) in mean.iter_mut().zip(half) {
        *m = 0.65 * *m + 0.35 * h;
    }
    mean
}

/// How widely (document units) Plastic Wrap averages the tones among which a bulge shines.
const AMONG: f64 = 34.0;

/// How far (document units) Plastic Wrap carries tones across an object.
pub(super) fn plastic_wrap_carry() -> f64 {
    3.0 * AMONG
}

/// The width (points) of the window whose median color Underpainting paints with.
const FORGET: f64 = 8.0;

/// How wide (document units) Underpainting's brush is at Brush Size `size` (0..40).
fn brush_width(size: f64) -> f64 {
    11.0 + 0.4 * size.clamp(0.0, 40.0)
}

/// How far (document units) Underpainting reads around a pixel at Brush Size `size`.
pub(super) fn underpainting_reach(size: f64) -> f64 {
    0.5 * FORGET + 1.7 * brush_width(size) + 2.0
}

/// The softness (document units) of Underpainting's brush at Brush Size `size`, and of the places
/// where one color runs into another.
fn brush_softness(size: f64) -> (f64, f64) {
    let brush = brush_width(size) / 12f64.sqrt();
    (brush * std::f64::consts::SQRT_2, 0.45 * brush)
}

/// How far (document units) Underpainting's steps look at Brush Size `size`, each at what the one
/// before it made: the median colors, the brush, and where one color runs into another.
pub(super) fn underpainting_steps(size: f64) -> [f64; 3] {
    let (wide, turning) = brush_softness(size);
    [0.5 * FORGET, 3.0 * wide, 3.0 * turning]
}

/// Underpainting: the object laid in with a brush as wide as `brush_size` (0..40) says, which
/// leaves out narrow marks and softens its edges. The `surface` shows where one color runs into
/// another, as strongly as `texture_coverage` (0..40) and its relief say, and not in flat areas.
/// Coverage is kept.
pub(super) fn underpainting(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, brush_size: f64, texture_coverage: f64, surface: &Surface) {
    if ![brush_size, texture_coverage].iter().all(|v| v.is_finite()) || !surface.usable() {
        return;
    }
    // Only what the object covers counts, so a thin line keeps its color.
    let (Some(mut art), Some(sheet)) = (Art::new(px, w, h, space), Canvas::new(px, w, h, space)) else { return };
    let (wide, turn) = brush_softness(brush_size);
    let plain = sheet.ranked((FORGET, FORGET), 0.5).map(|plane| plane.into_iter().map(f32::from).collect::<Plane>());
    let cover = art.map(|_, _, k| f32::from(px[k][3]) / 255.0);
    let whole = art.soft(&cover, wide);
    let soft = [0, 1, 2].map(|c| {
        let sum = art.soft(&art.map(|_, _, k| plain[c][k] * cover[k]), wide);
        art.map(|_, _, k| if cover[k] > 0.0 { sum[k] / whole[k].max(1e-6) } else { plain[c][k] })
    });
    let turning = art.map(|_, _, k| (0..3).map(|c| (plain[c][k] - soft[c][k]).abs()).fold(0.0, f32::max));
    let turning = art.soft(&turning, turn);
    let strength = (0.13 * (texture_coverage.clamp(0.0, 40.0) / 16.0).powf(0.42) * surface.relief.clamp(0.0, 50.0).powf(0.75)) as f32;
    let shades = surface.shades(&art.place);
    art.color = [0, 1, 2].map(|c| {
        art.map(|_, _, k| {
            let shade = shades[k] * strength * ((turning[k] - 2.0) / 40.0).clamp(0.0, 1.0);
            shaded(0.75 * soft[c][k] + 0.25 * plain[c][k], shade.clamp(-0.85, 0.45))
        })
    });
    art.paint(px);
}
