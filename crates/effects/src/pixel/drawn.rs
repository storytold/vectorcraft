//! Effect › Artistic (Colored Pencil, Neon Glow, Plastic Wrap, Poster Edges, Rough Pastels and
//! Underpainting): filters that draw an object again from its tones and its edges. Original
//! filters built from textbook operations (blurs, medians, distances, smears along a line).
//!
//! They read only the raster: past its edges the nearest pixels go on. What an object doesn't
//! cover is filled from the nearest pixel it covers ([`Art::grown`]) or white paper
//! ([`Art::on_paper`]), and Underpainting leaves it out. Lengths are in document units, and coverage
//! is kept.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};

use craft_geom::{Affine, Point, Vec2};

use super::brushstrokes::MARGIN;
use super::patches::{Canvas, FAINT};
use super::pixelate::{Place, value_noise};
use super::texture::{Light, Texture, premultiply};
use super::{Channels, Gauss, PixelSpace, box_plane, near_plane, transpose, turned_back};

const SALT_PENCIL: u64 = 304;
const SALT_THREAD: u64 = 200;

/// The directions (document axes, y down) of Colored Pencil's two hatchings.
const HATCHES: [Vec2; 2] = [Vec2::new(FRAC_1_SQRT_2, -FRAC_1_SQRT_2), Vec2::new(FRAC_1_SQRT_2, FRAC_1_SQRT_2)];

/// How far (points) a pencil line picks up its color, each way, and in how many steps.
const PICK: f64 = 7.0;
const PICKS: isize = 5;

/// How far (points, as a softness) Colored Pencil compares a color with those around it.
const SURROUNDINGS: f64 = 7.0;

/// How softly (points) Colored Pencil takes the tones whose edges it draws along.
const BESIDE_SOFT: f64 = 0.5;

/// How far (points) the ends of the pencil strokes along an edge run out, each way.
const STROKE_END: f64 = 1.8;

/// The direction (document axes, y down) that Rough Pastels drags color in.
const DRAG: Vec2 = Vec2::new(0.64, -0.768_374_908_459_1);

/// How far apart (points) the canvas threads lie at 100 % scaling.
const THREAD: f64 = 2.95;

/// One value (0..255) per pixel.
type Plane = Vec<f32>;

/// A surface that a filter paints on: `texture` scaled by `scaling` (0.5..2), in relief as strong
/// as `relief` (0..50), lit from `light` on the page, its heights turned over by `invert`. `turn`
/// turns the surface and what the filter draws along it ([`super::pattern_turn`]).
pub(super) struct Surface<'a> {
    pub(super) texture: &'a Texture,
    pub(super) scaling: f64,
    pub(super) relief: f64,
    pub(super) light: Light,
    pub(super) invert: bool,
    pub(super) turn: Affine,
}

impl Surface<'_> {
    fn usable(&self) -> bool {
        self.scaling.is_finite() && self.scaling > 0.0 && self.relief.is_finite()
    }

    /// How much light (-1..1, 0 for a level surface) each pixel of `place` gets, which `turn` carries
    /// ([`Art::carry`]).
    fn shades(&self, place: &Place) -> Plane {
        let toward = turned_back(self.turn, self.light.toward());
        let side_up = if self.invert { -1.0 } else { 1.0 };
        // Canvas threads finer than two pixels fade instead of aliasing.
        let fade = (1.5 * self.scaling / place.px).min(1.0) * side_up;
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
                    (self.texture.height(p - d) - self.texture.height(p + d)) / step * side_up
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

    /// Lay out what is drawn from here on in `space` as `turn` carries it ([`PixelSpace::carried`]). The
    /// object's bounds lie along the page's axes, so they are read before.
    fn carry(&mut self, space: &PixelSpace, turn: Affine) {
        if let Some(place) = Place::new(&space.carried(turn), self.w, self.h) {
            self.place = place;
        }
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
        self.step_within(v, self.w.max(self.h))
    }

    /// [`Self::step`], at most `far` pixels along each side of the raster.
    fn step_within(&self, v: Vec2, far: usize) -> (isize, isize) {
        let d = self.place.to_px * v.to_point() - self.place.to_px * Point::ZERO;
        let far = far as f64;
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

    /// [`Self::soft`] over the pixels that `px` covers: nothing passes from one part of the object to
    /// another across a gap, however narrow. The other pixels keep their values.
    fn soft_apart(&self, px: &[[u8; 4]], plane: &[f32], sigma: f64) -> Plane {
        let mut out = plane.to_vec();
        let Some(gauss) = Gauss::of(self.pixels(sigma)) else { return out };
        let mut covers: Plane = px.iter().map(|p| if p[3] > 0 { 1.0 } else { 0.0 }).collect();
        let mut tmp = vec![0.0; out.len()];
        for (len, other) in [(self.w, self.h), (self.h, self.w)] {
            let mut soften = soft_rows(gauss, len);
            for (row, covers) in out.chunks_exact_mut(len).zip(covers.chunks_exact(len)) {
                let mut rest = row;
                for same in covers.chunk_by(|a, b| a == b) {
                    let (run, after) = std::mem::take(&mut rest).split_at_mut(same.len());
                    rest = after;
                    if same[0] > 0.0 && same.len() > 1 {
                        soften(run);
                    }
                }
            }
            transpose(&out, &mut tmp, len, other);
            std::mem::swap(&mut out, &mut tmp);
            transpose(&covers, &mut tmp, len, other);
            std::mem::swap(&mut covers, &mut tmp);
        }
        out
    }

    /// The mean of `plane` over a square that reaches `half` document units each way.
    fn mean(&self, plane: &[f32], half: f64) -> Plane {
        match self.pixels(half).round() as usize {
            0 => plane.to_vec(),
            half => passed(plane, self.w, self.h, Gauss::Boxes([0, 0, half])),
        }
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

/// The pixels of `px` that the object doesn't cover, each with the covered pixel it continues. Within
/// the object's painted bounds they are paper, which continues none: past the bounds the object goes
/// on as it ends there.
fn uncovered<'a>(px: &'a [[u8; 4]], place: &'a Place, space: &PixelSpace) -> impl Iterator<Item = (usize, Option<usize>)> + use<'a> {
    let sheet = space.on_paint();
    let middle = sheet.center - space.center;
    let half = |size: f64| (0.5 * (size - place.px)).max(0.0);
    let (wide, high) = (half(sheet.size.x), half(sheet.size.y));
    let continued = move |k: usize| {
        let q = place.at(k % place.w, k / place.w) - middle;
        let inner = Point::new(q.x.max(-wide).min(wide), q.y.max(-high).min(high)) + middle;
        place.index(inner).filter(|k| px[*k][3] > 0)
    };
    (0..px.len()).filter(move |k| px[*k][3] == 0).map(move |k| (k, continued(k)))
}

/// `plane`, `w` × `h` values, softened by a Gaussian of `sigma` pixels ([`Gauss`]). Past the edges
/// the nearest values go on.
pub(super) fn softened(plane: &[f32], w: usize, h: usize, sigma: f64) -> Plane {
    Gauss::of(sigma).map_or_else(|| plane.to_vec(), |gauss| passed(plane, w, h, gauss))
}

/// `plane`, `w` × `h` values, after the passes of `gauss` along both axes. Past the edges the nearest
/// values go on.
fn passed(plane: &[f32], w: usize, h: usize, gauss: Gauss) -> Plane {
    let mut out = plane.to_vec();
    let mut tmp = vec![0.0; out.len()];
    for (len, other) in [(w, h), (h, w)] {
        out.chunks_exact_mut(len).for_each(soft_rows(gauss, len));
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

/// Soften rows or runs up to `len` pixels long by the passes of `gauss`, reusing scratch space.
fn soft_rows(gauss: Gauss, len: usize) -> impl FnMut(&mut [f32]) {
    let boxes = if let Gauss::Boxes(boxes) = gauss { boxes } else { [0; 3] };
    let mut padded = padding(boxes, len).map(|past| soft_padded(boxes, len, past));
    let mut summed = soft_summed(boxes, len);
    let mut before = Vec::with_capacity(len);
    move |row| match gauss {
        Gauss::Near(side) => {
            before.clear();
            before.extend_from_slice(row);
            near_plane(&before, row, row.len(), side, true);
        }
        Gauss::Boxes(_) => match padded.as_mut().filter(|_| padding(boxes, row.len()).is_some()) {
            Some(padded) => padded(row),
            None => summed(row),
        },
    }
}

/// Soften rows by extending their original ends before all three box passes.
/// The sums leave out the first pixel's value to keep them short.
pub(super) fn soft_padded(boxes: [usize; 3], len: usize, past: usize) -> impl FnMut(&mut [f32]) {
    let capacity = len + 2 * past;
    let (mut line, mut next) = (vec![0.0f32; capacity], vec![0.0f32; capacity]);
    move |row| {
        let len = row.len();
        let wide = len + 2 * past;
        let (mut line, mut next) = (&mut line[..wide], &mut next[..wide]);
        let (first, last) = (row[0], row[len - 1]);
        line[..past].fill(0.0);
        for (l, v) in line[past..].iter_mut().zip(row.iter()) {
            *l = v - first;
        }
        line[past + len..].fill(last - first);
        for r in boxes {
            box_plane(line, next, wide, r);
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
pub(super) fn soft_summed(boxes: [usize; 3], len: usize) -> impl FnMut(&mut [f32]) {
    // Where the eight sums are read, from a pixel's column, and whether they are added.
    let [a, b, c] = boxes.map(|r| [(r as i64 + 1, 1.0), (-(r as i64), -1.0)]);
    let ends = a.into_iter().flat_map(|(a, s)| b.map(|(b, t)| (a + b, s * t))).flat_map(|(a, s)| c.map(|(c, t)| (a + c, s * t)));
    let ends: Vec<(i64, f64)> = ends.collect();
    let share = 1.0 / boxes.iter().map(|r| (2 * r + 1) as f64).product::<f64>();
    let mut sums = Vec::with_capacity(len);
    move |row| {
        let len = row.len();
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

/// Colored Pencil: the object in crossed pencil lines on gray paper. The lines along each diagonal
/// drag its colors, so marks narrower than they are long break up into hatching. They cover its
/// busy areas and the dark side of its edges, over a band that widens with `width` (1..24), and
/// leave paper on colors that are lighter than those around them. Its flat areas stay paper, `paper`
/// (0..50) from black to white. `pressure` (0..15) is how much paper the lines hide. `turn` turns
/// the lines.
pub(super) fn colored_pencil(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, (width, pressure, paper): (f64, f64, f64), turn: Affine) {
    if ![width, pressure, paper].iter().all(|v| v.is_finite()) {
        return;
    }
    let width = width.clamp(1.0, 24.0);
    let Some(mut art) = Art::grown(px, w, h, space, pencil_far(width)) else { return };
    let pressure = pressure.clamp(0.0, 15.0);
    let paper = (paper.clamp(0.0, 50.0) / 50.0 * 255.0) as f32;
    let tone = art.grey();
    // A band narrower than a pixel is drawn a pixel wide and fainter.
    let narrow = pencil_band(width);
    let band = narrow.max(art.place.px);
    let thin = (narrow / band) as f32;
    // Light pressure shows more of the paper along an edge than in a busy area, which the lines go
    // over again.
    let along_edges = (pressure / 12.0).powi(2).min(1.0) as f32 * thin;
    let over_busy = 0.6 * (pressure / 8.0).powf(1.25).min(1.0) as f32 * thin;
    // How much firmer than usual the pencil is pressed.
    let firm = ((pressure - 8.0) / 4.0).clamp(0.0, 1.0) as f32;
    // An object has an edge where it ends within its bounds. One that fills them, such as an image,
    // goes on past them and gets no frame.
    let mut beside = art.soft(&tone, BESIDE_SOFT);
    for (k, _) in uncovered(px, &art.place, space).filter(|(_, continued)| continued.is_none()) {
        beside[k] = 255.0;
    }
    art.carry(space, turn);
    let len = w * h;
    // How much of the lines the paper shows through.
    let mut bare = Plane::new();
    let mut drawn = [0, 1, 2].map(|_| vec![0.0f32; len]);
    let mut covered = vec![0.0f32; len];
    for (n, hatch) in HATCHES.into_iter().enumerate() {
        let lines = pencil_lines(&art, &tone, hatch);
        let [r, g, b] = &lines;
        let own = art.map(|_, _, k| (r[k] + g[k] + b[k]) / 3.0);
        if n == 0 {
            bare = pencil_gaps(&art, &own, &art.soft(&tone, SURROUNDINGS), width, firm);
        }
        let lightest = lightest_along(&art, beside.clone(), hatch, band);
        let edge = art.map(|_, _, k| ((lightest[k] - own[k] - 9.0) / (10.0 + 4.0 * firm)).clamp(0.0, 1.2));
        // The ends of the strokes run out.
        let ends = [-1.0, -0.5, 0.0, 0.5, 1.0].map(|part| art.step(hatch * (STROKE_END * part)));
        // Fine marks that the lines leave out show how busy an area is. A mark that stands out by
        // itself doesn't count.
        let busy = art.map(|_, _, k| {
            let lost = (tone[k] - own[k]).abs();
            if lost < 20.0 { lost.min(8.0) } else { 0.0 }
        });
        let busy = art.soft(&busy, pencil_softness(width));
        for k in 0..len {
            let (x, y) = (k % w, k / w);
            let edge = (ends.iter().map(|by| edge[art.shifted(x, y, *by)]).sum::<f32>() / 5.0).min(1.0);
            let fill = ((busy[k] - 2.0) / 2.0).clamp(0.0, 1.0);
            let share = (edge * along_edges).max(fill * over_busy);
            if share <= 0.0 {
                continue;
            }
            // Each line presses a little differently.
            let q = art.place.at(x, y).to_vec2();
            let uneven = 1.0 + 0.7 * (value_noise(SALT_PENCIL + n as u64, q.cross(hatch) / 0.9, q.dot(hatch) / 40.0) as f32 - 0.5);
            let share = (share * uneven).min(1.0);
            covered[k] += share;
            for (sum, line) in drawn.iter_mut().zip(&lines) {
                sum[k] += share * line[k];
            }
        }
    }
    art.color = drawn.map(|sum| {
        art.map(|_, _, k| {
            let v = if covered[k] < 1.0 { paper * (1.0 - covered[k]) + sum[k] } else { sum[k] / covered[k] };
            v + (paper - v) * bare[k]
        })
    });
    art.sharpen(1.3);
    art.paint(px);
}

/// How wide (document units) the bands along edges are at pencil width `width` (1..24).
fn pencil_band(width: f64) -> f64 {
    2.5 + 1.15 * width
}

/// The colors that pencil lines along `hatch` pick up: at each pixel the mean of the middle three
/// along the line, by their `tone`.
fn pencil_lines(art: &Art, tone: &[f32], hatch: Vec2) -> [Plane; 3] {
    let taps: Vec<(isize, isize)> = (-PICKS..=PICKS).map(|i| art.step(hatch * (PICK * i as f64 / PICKS as f64))).collect();
    let middle = taps.len() / 2;
    let mut lines = [0, 1, 2].map(|_| vec![0.0f32; tone.len()]);
    // Each is one number that sorts by its tone, then by its pixel.
    let mut found = vec![0u64; taps.len()];
    for k in 0..tone.len() {
        for (f, by) in found.iter_mut().zip(&taps) {
            let at = art.shifted(k % art.w, k / art.w, *by);
            *f = u64::from(tone[at].max(0.0).to_bits()) << 32 | at as u64;
        }
        found.sort_unstable();
        let found = [found[middle - 1], found[middle], found[middle + 1]].map(|f| f as u32 as usize);
        for (line, color) in lines.iter_mut().zip(&art.color) {
            line[k] = found.iter().map(|at| color[*at]).sum::<f32>() / 3.0;
        }
    }
    lines
}

/// How much paper (0..0.5) strokes along the first hatching leave: most where a line's tone `own` is
/// lighter than the tones `around` it, in strokes that widen with `width`. A `firm` pencil (0..1)
/// leaves less elsewhere.
fn pencil_gaps(art: &Art, own: &[f32], around: &[f32], width: f64, firm: f32) -> Plane {
    let wide = 1.8 + 0.25 * width;
    art.map(|x, y, k| {
        let q = art.place.at(x, y).to_vec2();
        let stroke = value_noise(SALT_PENCIL + 2, q.cross(HATCHES[0]) / wide, q.dot(HATCHES[0]) / 14.0) as f32 - 0.5;
        let light = ((own[k] - around[k]) / 25.0).clamp(-1.0, 1.0);
        0.5 * ((1.1 - 0.4 * firm) * stroke + 1.1 * light - 0.2 * firm).clamp(0.0, 1.0)
    })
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
    // The lines over busy areas, and the ends of those along edges, whose lightest tone is softened.
    PICK + (STROKE_END + pencil_band(width)).max(3.0 * pencil_softness(width)) + 2.0
}

/// The softness (document units) of Colored Pencil's busy areas at pencil width `width` (1..24).
fn pencil_softness(width: f64) -> f64 {
    4.5 + 0.35 * width
}

/// How far (document units) Colored Pencil's steps look at pencil width `width`: the neighbors the
/// lines are sharpened against, the band along an edge, and the softened tones that show the edge. No
/// other chain of its steps has as many or narrower ones: the colors along a line and the ends of the
/// strokes come from the nearest pixel, and the busy areas and a color's surroundings are wider. The
/// second time is for the color that a pixel there takes where the object doesn't cover it, and the
/// last step for the color that a faint one takes ([`Art::grown`]).
pub(super) fn colored_pencil_steps(width: f64) -> [f64; 7] {
    let width = width.clamp(1.0, 24.0);
    let (band, soft) = (pencil_band(width), 3.0 * BESIDE_SOFT);
    [1.0, band, soft, 1.0, band, soft, pencil_far(width)]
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

/// Plastic Wrap: the object under a shiny film. The film bulges over the middle of the object and
/// folds along its edges. It shines white where it faces the viewer and grays the colors beside its
/// highlights. `highlight` (0..20) is how strong the light is; `detail` (0..15) lets fainter edges
/// fold the film, and `smoothness` (1..15) widens its folds. Only edges between tones fold it, not
/// the object's outline. Coverage is kept.
pub(super) fn plastic_wrap(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, highlight: f64, detail: f64, smoothness: f64) {
    if ![highlight, detail, smoothness].iter().all(|v| v.is_finite()) || highlight <= 0.0 {
        return;
    }
    let Some(mut art) = Art::grown(px, w, h, space, film_far(smoothness)) else { return };
    let light = (highlight.min(20.0) / 20.0) as f32;
    let (fold, lean) = film_folds(smoothness);
    // The change of tone (levels per point) from which an edge tilts the film as far as it goes.
    let steepest = (14.25 - 0.75 * detail.clamp(0.0, 15.0)) as f32;
    let tone = art.soft_apart(px, &art.grey(), FILM_SOFT);
    // Pixel steps in the document's axes, per pixel and point: the film leans the same way in a
    // turned raster.
    let [a, b, c, d, ..] = art.place.to_rel.as_coeffs().map(|v| (v / (art.place.px * art.place.px)) as f32);
    let mut tilt = [vec![0.0f32; w * h], vec![0.0f32; w * h], vec![0.0f32; w * h]];
    for (k, p) in px.iter().enumerate() {
        if p[3] == 0 {
            continue;
        }
        // Beside a gap the tone goes on as it is here.
        let near = |by| {
            let other = art.shifted(k % w, k / w, by);
            tone[if px[other][3] > 0 { other } else { k }]
        };
        let slope = |ahead, behind| 0.5 * (near(ahead) - near(behind));
        let (across, down) = (slope((1, 0), (-1, 0)), slope((0, 1), (0, -1)));
        let (x, y) = (a * across + c * down, b * across + d * down);
        let steep = x.hypot(y);
        if steep.is_finite() && steep > 0.0 {
            let share = (steep / steepest).min(1.0);
            tilt[0][k] = x / steep * share;
            tilt[1][k] = y / steep * share;
            tilt[2][k] = share;
        }
    }
    // One film lies over the whole object, so a fold goes on over the gaps between its parts.
    let [across, down, held] = tilt.map(|plane| art.soft(&plane, fold));
    // Where no edge tilts it, the film is one bulge over the object's painted bounds, with the light on
    // its middle.
    let sheet = space.on_paint();
    let middle = sheet.center - space.center;
    let radius = (0.5 * sheet.size.x.min(sheet.size.y)).max(art.place.px);
    let gloss = art.map(|x, y, k| {
        let q = (art.place.at(x, y) - middle).to_vec2() / radius;
        let free = (1.0 - held[k]).clamp(0.0, 1.0);
        let round = |v: f64| if v.is_finite() { v.clamp(-2.0, 2.0) as f32 * free } else { 0.0 };
        let (x, y) = ((lean * across[k] + round(q.x)).abs(), (lean * down[k] + round(q.y)).abs());
        (1.0 - x.max(y) - 0.5 * x.min(y)).clamp(0.0, 1.0)
    });
    // The light goes in a CMYK object's black ink only where it brightens it: its other inks darken.
    let least = if art.black_ink() { 1.0 } else { 0.0 };
    art.color = [0, 1, 2].map(|c| {
        art.map(|_, _, k| {
            let (v, gloss) = (art.color[c][k], gloss[k]);
            (v + (255.0 * gloss - v) * gloss * light).max(least * v)
        })
    });
    art.paint(px);
}

/// How far (points) Plastic Wrap softens the tones whose edges shape the film.
const FILM_SOFT: f64 = 1.0;

/// How wide (document units) the folds are that Plastic Wrap's film makes along an edge at
/// `smoothness` (1..15), and how steep.
fn film_folds(smoothness: f64) -> (f64, f32) {
    let wide = 0.6 + 0.2 * smoothness.clamp(1.0, 15.0).powf(1.35);
    (wide, (0.4 + 0.75 * wide) as f32)
}

/// How far (document units) around a pixel Plastic Wrap looks at `smoothness`.
fn film_far(smoothness: f64) -> f64 {
    3.0 * (FILM_SOFT + film_folds(smoothness).0) + 3.0
}

/// How far (document units) Plastic Wrap reads around a pixel at `smoothness`.
pub(super) fn plastic_wrap_reach(smoothness: f64) -> f64 {
    grown_reach(film_far(smoothness))
}

/// How far (document units) Plastic Wrap's steps look at `smoothness`: the folds, the neighbors
/// between which a tone changes, the softened tones, and the color that a faint pixel takes
/// ([`Art::grown`]). It reads no color where the object doesn't cover a pixel.
pub(super) fn plastic_wrap_steps(smoothness: f64) -> [f64; 4] {
    [3.0 * film_folds(smoothness).0, 1.0, 3.0 * FILM_SOFT, film_far(smoothness)]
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

/// How far apart (points) the pastel lines lie that Rough Pastels compares.
const RIDGE: f64 = 2.2;

/// How far (points) Rough Pastels' strokes lie down to the right of the colors they drag.
const ASIDE: f64 = 4.2;

/// How far back along a stroke, as a share of half its length, its middle color lies.
const LAG: f64 = 0.36;

/// The most pixels Rough Pastels adds past the edge of a raster narrower than that, where whole
/// strokes would take a sheet of more than [`PASTEL_SHEET`] pixels: enough for every stroke at
/// ordinary resolutions.
const PASTEL_PADDING: usize = 256;

/// The largest sheet (pixels) that Rough Pastels pads to the length of its strokes: about what a
/// picture of 2000 by 2000 pixels takes without any.
const PASTEL_SHEET: usize = 1 << 22;

/// Half the length (document units) of Rough Pastels' strokes at Stroke Length `length` (0..40).
fn drag_length(length: f64) -> f64 {
    13.0 + 1.16 * length.clamp(0.0, 40.0)
}

/// How far (document units) around a pixel Rough Pastels looks at Stroke Length `length`.
fn drag_far(length: f64) -> f64 {
    (1.0 + LAG) * drag_length(length) + ASIDE + RIDGE + 2.0
}

/// How far (document units) Rough Pastels reads around a pixel at Stroke Length `length`. That holds in
/// pixels of any size: its strokes run over the nearest pixels, so wider ones than they reach leave
/// only the neighbor that a faint pixel takes its color from.
pub(super) fn rough_pastels_reach(length: f64) -> f64 {
    // A faint pixel takes its color from as far again.
    2.0 * drag_far(length)
}

/// Rough Pastels: the object under strokes that drag its colors up to the right, farther for a
/// higher `length` (0..40). The `surface` breaks them up: its raised parts keep the object's own
/// colors. A higher `detail` (1..20) makes each stroke stand out more from those beside it. The
/// white of the paper within the object's painted bounds is dragged in as well. The strokes turn with the
/// surface. Coverage is kept.
pub(super) fn rough_pastels(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, (length, detail): (f64, f64), surface: &Surface) {
    if ![length, detail].iter().all(|v| v.is_finite()) || !surface.usable() {
        return;
    }
    // The object's straight colors, translucent or not.
    let Some(mut art) = Art::grown(px, w, h, space, drag_far(length)) else { return };
    // The paper is white.
    for (k, continued) in uncovered(px, &art.place, space) {
        for color in &mut art.color {
            color[k] = continued.map_or(255.0, |k| color[k]);
        }
    }
    art.carry(space, surface.turn);
    let detail = detail.clamp(1.0, 20.0);
    let long = drag_length(length);
    // How much of a stroke each pixel shows: about two fifths on level ground, and all of it or none
    // where the surface is steep.
    let deep = 0.15 * surface.relief.clamp(0.0, 50.0) as f32;
    let strokes: Plane = surface.shades(&art.place).into_iter().map(|shade| (0.4 - deep * shade).clamp(0.0, 1.0)).collect();
    // Pastel has more contrast than the art, around a middle gray that keeps its tone. Black ink gets
    // none: with the other inks' it would count twice.
    let (contrast, middle) = (if art.black_ink() { 1.0 } else { 1.4 }, 113.0);
    // The strokes stand out by their difference from those beside them.
    let beside = Vec2::new(-DRAG.y, DRAG.x) * RIDGE;
    let ridges = (0.055 * long * detail / RIDGE) as f32;
    let ahead = DRAG * ((1.0 - LAG) * long) - Vec2::new(-DRAG.y, DRAG.x) * ASIDE;
    // Pad the sheet out to the stroke starts, even when they lie beyond a raster edge. Where that
    // takes too large a sheet, the strokes that start past the padding start at its edge.
    let starts = |far: usize, most: usize| {
        let (stroke, next) = (art.step_within(ahead, far), art.step_within(ahead + beside, far));
        let past = |a: isize, b: isize, side: usize| {
            let most = side.max(most);
            (a.min(b).min(0).unsigned_abs().min(most), a.max(b).max(0).unsigned_abs().min(most))
        };
        (stroke, next, past(stroke.0, next.0, w), past(stroke.1, next.1, h))
    };
    let whole = starts(PASTEL_SHEET, PASTEL_SHEET);
    let ((left, right), (up, down)) = (whole.2, whole.3);
    let fits = (left + w + right).saturating_mul(up + h + down) <= PASTEL_SHEET;
    let far = if fits { PASTEL_SHEET } else { w.max(h).max(PASTEL_PADDING) };
    let (stroke, next, (left, right), (up, down)) = if fits { whole } else { starts(far, PASTEL_PADDING) };
    let sheet = Sheet { w: left + w + right, h: up + h + down };
    let back: Vec<(isize, isize)> = halvings(long, art.place.px, far).map(|part| art.step_within(DRAG * -part, far)).collect();
    art.color = [0, 1, 2].map(|c| {
        let color = &art.color[c];
        let wide = sheet.map(|x, y, _| color[y.saturating_sub(up).min(h - 1) * w + x.saturating_sub(left).min(w - 1)]);
        let dragged = sheet.dragged(wide, &back);
        art.map(|x, y, k| {
            let v = dragged[sheet.shifted(x + left, y + up, stroke)];
            let ridge = ridges * (v - dragged[sheet.shifted(x + left, y + up, next)]);
            let pastel = (middle + contrast * (v - middle) + ridge).clamp(0.0, 255.0);
            color[k] + (pastel - color[k]) * strokes[k]
        })
    });
    art.paint(px);
}

/// The parts of `length` (document units) whose steps, taken or not, end at each pixel along it: a
/// half, a quarter and so on down to a pixel, `px` wide, of the `far` it has at most.
fn halvings(length: f64, px: f64, far: usize) -> impl Iterator<Item = f64> {
    let rounds = (length / px).min(far as f64).max(1.0).log2().ceil().max(1.0) as i32;
    (1..=rounds).map(move |round| length * 0.5f64.powi(round))
}

/// The size of a plane.
struct Sheet {
    w: usize,
    h: usize,
}

impl Sheet {
    /// A plane of `f` of each pixel's column, row and index.
    fn map(&self, mut f: impl FnMut(usize, usize, usize) -> f32) -> Plane {
        (0..self.w * self.h).map(|k| f(k % self.w, k / self.w, k)).collect()
    }

    /// The index of the pixel `by` away from (`x`, `y`), or of the one at the plane's edge there.
    fn shifted(&self, x: usize, y: usize, by: (isize, isize)) -> usize {
        y.saturating_add_signed(by.1).min(self.h - 1) * self.w + x.saturating_add_signed(by.0).min(self.w - 1)
    }

    /// The mean of the values of `plane` along a line behind each pixel, up to twice as long as the
    /// steps `back` together: those in its middle count most, and those at its ends least.
    fn dragged(&self, mut plane: Plane, back: &[(isize, isize)]) -> Plane {
        // The mean of twice as many values is that of two means, one as long behind the other. The
        // mean of evenly weighted means is weighted like a tent.
        for by in back.iter().chain(back) {
            plane = self.map(|x, y, k| 0.5 * (plane[k] + plane[self.shifted(x, y, *by)]));
        }
        plane
    }
}

/// The width (points) of the window in which Underpainting finds the plain tone it paints with, and
/// the share of the tones there that are darker: a little less than half, since paint gathers in the
/// darks.
const FORGET: f64 = 15.0;
const DARKER: f64 = 0.45;

/// How softly (points) Underpainting lays in hues, whatever its brush.
const HUE_SOFT: f64 = 4.0;

/// How far (levels) a softened tone has to be from the plain one for Underpainting's brush to cover
/// it as far as it does.
const LAID_ON: f32 = 22.0;

/// How far (document units) Underpainting's brush reaches each way at Brush Size `size` (0..40).
fn brush_half(size: f64) -> f64 {
    8.6 + 0.57 * size.clamp(0.0, 40.0)
}

/// How far (document units) Underpainting reads around a pixel at Brush Size `size`.
pub(super) fn underpainting_reach(size: f64) -> f64 {
    0.5 * FORGET + brush_half(size).max(3.0 * HUE_SOFT) + 3.0
}

/// How far (document units) Underpainting's steps look that [`underpainting_reach`] holds only in
/// pixels up to a point wide: the pixels that tell where an outline runs, and the rounding to whole
/// pixels, a quarter of one for the window of the plain tone and half of one for the brush. In pixels
/// wider than the window or the brush, neither reads past its own pixel.
pub(super) fn underpainting_steps() -> [f64; 2] {
    [MARGIN; 2]
}

/// Underpainting: the object laid in with a brush as wide as `brush_size` (0..40) says, which
/// leaves out narrow marks and softens its edges. It works on tones (a color's largest channel) and
/// lays the hues in apart from them, so a narrow mark as light as its ground only runs into it. The
/// `surface` shows within the brush's reach of an edge between two tones, as strongly as
/// `texture_coverage` (0..40) and its relief say, and not in flat areas. Coverage is kept.
pub(super) fn underpainting(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, brush_size: f64, texture_coverage: f64, surface: &Surface) {
    if ![brush_size, texture_coverage].iter().all(|v| v.is_finite()) || !surface.usable() {
        return;
    }
    // Only what the object covers counts, so a thin line keeps its color.
    let (Some(mut art), Some(sheet)) = (Art::new(px, w, h, space), Canvas::new(px, w, h, space)) else { return };
    let brush = brush_half(brush_size);
    let cover = art.map(|_, _, k| f32::from(px[k][3]) / 255.0);
    let own = sheet.tone();
    let plain: Plane = sheet.rank(&own, (FORGET, FORGET), DARKER).into_iter().map(f32::from).collect();
    let (sum, whole) = (art.mean(&art.map(|_, _, k| plain[k] * cover[k]), brush), art.mean(&cover, brush));
    // The box passes can leave a small residue outside the object.
    let soft = art.map(|_, _, k| if cover[k] > 0.0 && whole[k] > 0.0 { sum[k] / whole[k] } else { plain[k] });
    // A mark far from the median tone leaves little of its hue: black none, a red one on white most.
    let hue_weights = art.map(|_, _, k| {
        let (tone, usual) = (f32::from(own[k]).max(1.0), plain[k].max(1.0));
        cover[k] * tone.min(usual) / tone.max(usual)
    });
    let hue_total = art.soft(&hue_weights, HUE_SOFT);
    let hues = [0, 1, 2].map(|c| {
        let hue = |k: usize| if own[k] == 0 { 1.0 } else { f32::from(sheet.colour[c][k]) / f32::from(own[k]) };
        let sum = art.soft(&art.map(|_, _, k| hue(k) * hue_weights[k]), HUE_SOFT);
        art.map(|_, _, k| if cover[k] > 0.0 && hue_total[k] > 0.0 { sum[k] / hue_total[k] } else { hue(k) })
    });
    let strength = (52.0 * (texture_coverage.clamp(0.0, 40.0) / 16.0).powf(0.42) * (surface.relief.clamp(0.0, 50.0) / 4.0).powf(0.7)) as f32;
    art.carry(space, surface.turn);
    let shades = surface.shades(&art.place);
    // The brush lays on the softened tones, with the light on the surface, where they differ from the
    // plain ones. A fifth of the plain tone always shows, so that shapes keep a faint outline.
    let tones = art.map(|_, _, k| {
        let laid = (soft[k] + shades[k] * strength).clamp(0.0, 255.0);
        let share = 0.8 * ((soft[k] - plain[k]).abs() / LAID_ON).min(1.0);
        plain[k] + (laid - plain[k]) * share
    });
    art.color = [0, 1, 2].map(|c| {
        art.map(|_, _, k| {
            // Hues that run together stay as light as the tone.
            let lightest = hues.iter().map(|hue| hue[k]).fold(1e-6, f32::max);
            tones[k] * hues[c][k] / lightest
        })
    });
    art.paint(px);
}

#[cfg(test)]
mod tests {
    use super::super::tests_paint::space;
    use super::*;

    #[test]
    fn covered_runs_soften_like_rows_with_the_same_ends() {
        let plane = [20.0, 220.0, 80.0, 60.0, 120.0, 40.0, 100.0, 80.0, 255.0];
        let mut px = [[255; 4]; 9];
        let art = Art::new(&px, 9, 1, &space(9, 1)).unwrap();
        let run = Art::new(&px[..8], 8, 1, &space(8, 1)).unwrap();
        for sigma in [0.5, 1.7, 4.0] {
            px[8][3] = 255;
            assert_eq!(art.soft_apart(&px, &plane, sigma), art.soft(&plane, sigma));
            px[8][3] = 0;
            let softened = art.soft_apart(&px, &plane, sigma);
            assert_eq!(&softened[..8], run.soft(&plane[..8], sigma));
            assert_eq!(softened[8], plane[8]);
        }
    }
}
