//! Pixelate › Color Halftone, Crystallize, Mezzotint and Pointillize.
//!
//! Their patterns (screens, crystals, grains and dots) lie in document space around the object's
//! centre, so they keep their size at any zoom or resolution and move with the object. The random
//! ones hash the pattern's cell indices: every redraw gives the same result.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::sync::OnceLock;

use craft_geom::{Affine, Point, Vec2};

use super::texture::{edge, nearest_two, premultiply, straight};
use super::{Channels, Gauss, PixelSpace, Px16, gaussian, pick, to16, with_margin};
use crate::util::noise;

/// Mezzotint's patterns, in its Type menu's order: (label, parameter value).
pub const MEZZOTINT_TYPES: [(&str, &str); 10] = [
    ("Fine Dots", "fineDots"),
    ("Medium Dots", "mediumDots"),
    ("Grainy Dots", "grainyDots"),
    ("Coarse Dots", "coarseDots"),
    ("Short Lines", "shortLines"),
    ("Medium Lines", "mediumLines"),
    ("Long Lines", "longLines"),
    ("Short Strokes", "shortStrokes"),
    ("Medium Strokes", "mediumStrokes"),
    ("Long Strokes", "longStrokes"),
];

/// A Mezzotint pattern ([`MEZZOTINT_TYPES`]): random dots, or horizontal lines or strokes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mezzotint {
    /// Dots `size` points across (smooth blobs when `smooth`), plus fine grain when `grainy`.
    Dots { size: u8, smooth: bool, grainy: bool },
    /// Horizontal streaks about `length` points long and `width` points thick.
    Lines { length: u8, width: u8 },
}

/// The patterns of [`MEZZOTINT_TYPES`], in the same order.
const MEZZOTINT_KINDS: [Mezzotint; 10] = {
    const fn dots(size: u8, smooth: bool, grainy: bool) -> Mezzotint {
        Mezzotint::Dots { size, smooth, grainy }
    }
    const fn lines(length: u8, width: u8) -> Mezzotint {
        Mezzotint::Lines { length, width }
    }
    [
        dots(1, false, false),
        dots(2, true, false),
        dots(3, true, true),
        dots(4, true, false),
        lines(4, 1),
        lines(8, 1),
        lines(16, 1),
        lines(6, 2),
        lines(12, 2),
        lines(24, 2),
    ]
};

impl Mezzotint {
    /// Fine Dots, the first type.
    pub const FINE_DOTS: Mezzotint = Mezzotint::Dots { size: 1, smooth: false, grainy: false };

    /// The pattern of Type `value` (a [`MEZZOTINT_TYPES`] value, any case); Fine Dots otherwise.
    pub fn parse(value: &str) -> Self {
        pick(&MEZZOTINT_TYPES, &MEZZOTINT_KINDS, value, Self::FINE_DOTS)
    }

    /// Tone `v` (0..1) with more contrast around the middle, blobs the most: large dots keep the
    /// picture readable that way.
    fn contrast(self, v: f64) -> f64 {
        match self {
            Mezzotint::Dots { smooth: true, .. } => v * v * v * (v * (6.0 * v - 15.0) + 10.0),
            _ => v * v * (3.0 - 2.0 * v),
        }
    }

    /// How much wider than 0..1 the thresholds are spread. Blended noise keeps nearer the middle
    /// than single grains do: it is spread wider.
    fn spread(self) -> f64 {
        if matches!(self, Mezzotint::Dots { smooth: true, .. }) { 2.0 } else { 1.5 }
    }
}

/// Seeds of the filters' noise ("PIXELATE" and a filter number).
const SEED: u64 = 0x5049_5845_4C41_5445;

/// A random number in [0, 1) for cell (`i`, `j`) of pattern `salt`; `k` picks one of several.
pub(super) fn rand(salt: u64, i: i64, j: i64, k: u64) -> f64 {
    0.5 * (noise(SEED ^ salt, i as u64, j as u64, k) + 1.0)
}

/// The cell holding coordinate `v` (in cells); `None` far beyond any raster (or not finite).
pub(super) fn cell(v: f64) -> Option<i64> {
    let f = v.floor();
    (f.abs() < 1e15).then_some(f as i64)
}

/// Where a raster's pixels lie relative to the object's centre, in document units.
pub(super) struct Place {
    /// Pixel coordinates → document coordinates relative to the centre.
    pub(super) to_rel: Affine,
    /// The other way.
    pub(super) to_px: Affine,
    /// A pixel's size in document units.
    pub(super) px: f64,
    /// The raster's size in pixels.
    pub(super) w: usize,
    pub(super) h: usize,
}

impl Place {
    pub(super) fn new(space: &PixelSpace, w: usize, h: usize) -> Option<Self> {
        let to_rel = Affine::translate(-space.center.to_vec2()) * space.to_doc;
        let to_px = to_rel.inverse();
        (to_rel.is_finite() && to_px.is_finite() && space.px.is_finite() && space.px > 0.0).then_some(Self { to_rel, to_px, px: space.px, w, h })
    }

    /// The centre of pixel (`x`, `y`).
    pub(super) fn at(&self, x: usize, y: usize) -> Point {
        self.to_rel * Point::new(x as f64 + 0.5, y as f64 + 0.5)
    }

    /// What pixel (`x`, `y`) shows of `field`, random values around 0 for the cells of a grid of
    /// points. A pixel up to a point in size shows the cell at its centre. A larger one shows about
    /// the mean of the cells it covers: that of up to 25 samples spread over it, made fainter past
    /// four points as the mean of more cells would be.
    pub(super) fn evened(&self, x: usize, y: usize, field: impl Fn(i64, i64) -> f64) -> f64 {
        let at = |dx: f64, dy: f64| {
            let q = self.to_rel * Point::new(x as f64 + dx, y as f64 + dy);
            cell(q.x).zip(cell(q.y)).map_or(0.0, |(i, j)| field(i, j))
        };
        let mean = |side: u32| {
            let step = |n: u32| (f64::from(n) + 0.5) / f64::from(side);
            (0..side * side).map(|n| at(step(n % side), step(n / side))).sum::<f64>() / f64::from(side * side)
        };
        // Between two whole sizes it blends their means, so the grain doesn't jump as a view zooms.
        let size = self.px.clamp(1.0, 4.0);
        let (side, between) = (size as u32, size.fract());
        let shown = mean(side);
        let shown = if between > 0.0 { shown + (mean(side + 1) - shown) * between } else { shown };
        shown / (0.25 * self.px).max(1.0)
    }

    /// The index of the pixel holding point `p`; `None` outside the raster.
    pub(super) fn index(&self, p: Point) -> Option<usize> {
        let q = self.to_px * p;
        (q.x >= 0.0 && q.y >= 0.0 && q.x < self.w as f64 && q.y < self.h as f64).then(|| q.y as usize * self.w + q.x as usize)
    }

    /// Run `f(x, y, pixel)` on every pixel.
    pub(super) fn each(&self, px: &mut [[u8; 4]], mut f: impl FnMut(usize, usize, &mut [u8; 4])) {
        for (y, row) in px.chunks_exact_mut(self.w.max(1)).enumerate().take(self.h) {
            for (x, p) in row.iter_mut().enumerate() {
                f(x, y, p);
            }
        }
    }
}

/// The cells around a pixel's cell, in the order they can hold its nearest random point: the
/// cell itself, its 8 neighbours, then the ring around them.
pub(super) const AROUND: [(i64, i64); 25] = [
    (0, 0),
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
    (-2, -2),
    (-1, -2),
    (0, -2),
    (1, -2),
    (2, -2),
    (-2, -1),
    (2, -1),
    (-2, 0),
    (2, 0),
    (-2, 1),
    (2, 1),
    (-2, 2),
    (-1, 2),
    (0, 2),
    (1, 2),
    (2, 2),
];

/// What the cells [`AROUND`] one cell hold, made when first asked for and kept while consecutive
/// pixels stay in that cell.
pub(super) struct Around<T> {
    cell: Option<(i64, i64)>,
    items: [Option<T>; 25],
}

impl<T: Copy> Around<T> {
    pub(super) fn new() -> Self {
        Self { cell: None, items: [None; 25] }
    }

    /// Item `k` of [`AROUND`] cell (`i`, `j`): `make(cell i', j')`.
    pub(super) fn get(&mut self, (i, j): (i64, i64), k: usize, make: impl FnOnce(i64, i64) -> T) -> Option<T> {
        if self.cell != Some((i, j)) {
            self.cell = Some((i, j));
            self.items = [None; 25];
        }
        let (di, dj) = AROUND.get(k)?;
        let slot = self.items.get_mut(k)?;
        Some(*slot.get_or_insert_with(|| make(i.wrapping_add(*di), j.wrapping_add(*dj))))
    }
}

/// A random point of cell (`i`, `j`) of pattern `salt` within `jitter` (0..1, a share of the
/// cell) of its centre, in cells.
pub(super) fn jittered(salt: u64, i: i64, j: i64, jitter: f64) -> Point {
    Point::new(i as f64 + 0.5 + jitter * (rand(salt, i, j, 0) - 0.5), j as f64 + 0.5 + jitter * (rand(salt, i, j, 1) - 0.5))
}

/// How far cell `c` lies from coordinate `t` (in cells) along one axis.
pub(super) fn gap(c: i64, t: f64) -> f64 {
    (c as f64 - t).max(t - c as f64 - 1.0).max(0.0)
}

/// Smooth random values in [0, 1) of pattern `salt` at whole coordinates, blended between them.
pub(super) fn value_noise(salt: u64, x: f64, y: f64) -> f64 {
    let (Some(i), Some(j)) = (cell(x), cell(y)) else { return 0.5 };
    let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (smooth(x - i as f64), smooth(y - j as f64));
    let at = |di: i64, dj: i64| rand(salt, i.wrapping_add(di), j.wrapping_add(dj), 0);
    let top_left = at(0, 0);
    let bottom_left = at(0, 1);
    let top = top_left + (at(1, 0) - top_left) * fx;
    let bottom = bottom_left + (at(1, 1) - bottom_left) * fx;
    top + (bottom - top) * fy
}

/// How far apart Crystallize's crystals lie, in Cell Sizes.
const CRYSTAL_PITCH: f64 = 0.69;
/// How far a crystal's point lies from the middle of its square of the grid, as a share of the square.
const CRYSTAL_JITTER: f64 = 0.9;
/// How many pixels wide the blend between two crystals is.
const CRYSTAL_BLEND: f64 = 1.5;

/// How far (points) from a pixel the content that decides Crystallize's lies.
pub(super) fn crystallize_reach(cell_size: f64) -> f64 {
    pane_reach(CRYSTAL_PITCH * cell_size)
}

/// Crystallize: every pixel takes the object's color at the nearest of the random points about 0.7
/// `cell_size` apart: polygon crystals of solid color, blended where they meet. The object keeps
/// its outline.
pub(super) fn crystallize(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, cell_size: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    if !(cell_size.is_finite() && cell_size > 0.0) {
        return;
    }
    let pitch = CRYSTAL_PITCH * cell_size;
    let mut panes = Panes::new(px, &place, pitch);
    let mut around = Around::new();
    place.each(px, |x, y, out| {
        if out[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (u, v) = (q.x / pitch, q.y / pitch);
        let Some((near, next)) = nearest_two(u, v, &mut around, |i, j| jittered(1, i, j, CRYSTAL_JITTER)) else { return };
        let own = straight(*out);
        let mut c = panes.color(near).unwrap_or(own);
        let share = (edge(u, v, near, next).0 * pitch / (CRYSTAL_BLEND * place.px) + 0.5).min(1.0) as f32;
        if share < 1.0 {
            for (c, other) in c.iter_mut().zip(panes.color(next).unwrap_or(own)) {
                *c = other + (*c - other) * share;
            }
        }
        *out = premultiply(c, f32::from(out[3]) / 255.0);
    });
}

/// The colors of Crystallize's crystals and Stained Glass's panes, spaced `pitch` points apart.
/// Read each color at its random point or search the circles around it for nearby color.
pub(super) struct Panes {
    soft: Soft,
    /// Where the pixels of `soft` lie: the raster's, with clear ones around them.
    place: Place,
    pitch: f64,
    /// The two panes read last, with their colors.
    last: [Option<(Point, Option<[f32; 3]>)>; 2],
    /// The colors of the panes whose point lies beside the object, by the point's bits.
    beside: HashMap<[u64; 2], Option<[f32; 3]>>,
}

/// The circles around a pane's point, an eighth of a pane apart, that a color is looked for on.
const PANE_RINGS: i32 = 11;

/// How far (points) from a pixel the color of its pane or of the one next to it is read, `pitch`
/// being how far apart the panes' points lie.
pub(super) fn pane_reach(pitch: f64) -> f64 {
    // The point next to a pixel lies within 2.33 panes of it.
    (2.33 + f64::from(PANE_RINGS) / 8.0) * pitch + CELL_SOFT
}

/// The most pixels (standard deviation) that [`Panes::new`] softens over, which bounds the clear
/// pixels it adds on each side to about 256 where a point is more than 170 pixels.
const PANE_SOFT_PIXELS: f64 = 85.0;

impl Panes {
    /// The panes of the raster `px`, softened with clear pixels around it as far as the softening
    /// carries, so that the colors are the same whether the raster ends at the object or past it.
    pub(super) fn new(px: &[[u8; 4]], place: &Place, pitch: f64) -> Self {
        let sigma = (DOT_SOFT / place.px).min(PANE_SOFT_PIXELS);
        let margin = Gauss::of(sigma).map_or(0, Gauss::spread);
        let (w, h) = (place.w + 2 * margin, place.h + 2 * margin);
        let padded = with_margin(px, place.w, place.h, margin);
        let shift = Vec2::new(margin as f64, margin as f64);
        let place = Place { to_rel: place.to_rel * Affine::translate(-shift), to_px: Affine::translate(shift) * place.to_px, px: place.px, w, h };
        Self { soft: Soft::new(&padded, w, sigma), place, pitch, last: [None; 2], beside: HashMap::new() }
    }

    /// The straight color (0..1) of the pane around `at` (in panes); `None` where no part of the
    /// object is near.
    pub(super) fn color(&mut self, at: Point) -> Option<[f32; 3]> {
        if let Some((_, c)) = self.last.iter().flatten().find(|(p, _)| *p == at) {
            return *c;
        }
        let center = Point::new(at.x * self.pitch, at.y * self.pitch);
        let read = |way: Vec2| self.soft.straight(self.place.index(center + way * self.pitch));
        // A point beside the object takes the nearest color on circles around it, out to the farthest
        // pixel of its pane.
        let around = |ring: i32| {
            let way = |k: i32| Vec2::from_angle(TAU * f64::from(k) / f64::from(8 * ring)) * f64::from(ring) / 8.0;
            (0..8 * ring).find_map(|k| read(way(k)))
        };
        let c =
            read(Vec2::ZERO).or_else(|| *self.beside.entry([at.x.to_bits(), at.y.to_bits()]).or_insert_with(|| (1..=PANE_RINGS).find_map(around)));
        self.last = [Some((at, c)), self.last[0]];
        c
    }
}

/// The object's colours softened by a Gaussian of `sigma` pixels: what the cell filters
/// (Crystallize, Pointillize, Patchwork, Stained Glass) fill their cells with.
pub(super) struct Soft {
    colour: Vec<Px16>,
}

impl Soft {
    pub(super) fn new(px: &[[u8; 4]], w: usize, sigma: f64) -> Self {
        let mut colour = to16(px);
        gaussian(&mut colour, w, sigma);
        Self { colour }
    }

    /// The straight colour (0..1) around pixel `k`, also just beside the object; `None` where there
    /// is none within the blur.
    pub(super) fn straight(&self, k: Option<usize>) -> Option<[f32; 3]> {
        let p = self.colour.get(k?)?;
        // Under a thousandth of the blur's coverage the colour is only rounding.
        let a = f32::from(p[3]);
        (p[3] >= 64).then(|| [p[0], p[1], p[2]].map(|v| (f32::from(v) / a).min(1.0)))
    }
}

/// Pointillize's dots, in Cell Sizes: how far apart they lie, and their radius.
const DOT_PITCH: f64 = 0.71;
const DOT_RADIUS: f64 = 0.455;
/// How far a dot lies from the middle of its square of the grid, as a share of the square.
const DOT_JITTER: f64 = 1.0;
/// How far each channel of a dot's colour can stray from the object's.
const DOT_STRAY: f64 = 64.0 / 255.0;
/// How far (points) the colour a dot takes is softened.
const DOT_SOFT: f64 = 0.5;
/// How far (points) from the point of a dot, a crystal or a pane its colour comes from.
pub(super) const CELL_SOFT: f64 = 3.0 * DOT_SOFT;

/// How far (points) from a pixel the content that decides Pointillize's lies: its two nearest dots
/// and the softened colour at their centres.
pub(super) fn pointillize_reach(cell_size: f64) -> f64 {
    2.0 * std::f64::consts::SQRT_2 * DOT_PITCH * cell_size + CELL_SOFT
}

/// Pointillize: the object as round dots `cell` across, packed closely at random on a white canvas,
/// each the object's colour at its centre with every channel a little off at random. Dots stop
/// where they meet, and the object keeps its outline.
pub(super) fn pointillize(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, cell_size: f64) {
    let Some(place) = Place::new(space, w, h) else { return };
    if !(cell_size.is_finite() && cell_size > 0.0) {
        return;
    }
    let (pitch, radius) = (DOT_PITCH * cell_size, DOT_RADIUS * cell_size);
    let soft = Soft::new(px, w, DOT_SOFT / place.px);
    // The colour of the dot at `at` (in squares of the grid): the object's at its centre, or the
    // mean of what the dot covers when its centre lies beside the object; `None` without either.
    let colour = |at: Point| {
        let read = |x: f64, y: f64| soft.straight(place.index(Point::new(at.x * pitch + x * radius, at.y * pitch + y * radius)));
        let c = read(0.0, 0.0).or_else(|| {
            let (mut sum, mut n) = ([0.0; 3], 0.0);
            for k in 0..64 {
                let (x, y) = (f64::from(k % 8) / 3.5 - 1.0, f64::from(k / 8) / 3.5 - 1.0);
                if let Some(c) = Some((x, y)).filter(|(x, y)| x.hypot(*y) <= 1.0).and_then(|(x, y)| read(x, y)) {
                    sum.iter_mut().zip(c).for_each(|(sum, c)| *sum += c);
                    n += 1.0;
                }
            }
            (n > 0.0).then(|| sum.map(|c| c / n))
        })?;
        Some(stray(c, at, space.channels))
    };
    let mut around = Around::new();
    let mut last: Option<(Point, Option<[f32; 3]>)> = None;
    place.each(px, |x, y, out| {
        if out[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (u, v) = (q.x / pitch, q.y / pitch);
        let Some((near, next)) = nearest_two(u, v, &mut around, |i, j| jittered(2, i, j, DOT_JITTER)) else { return };
        // For a dot that covers too little of the object to read a colour there.
        let own = straight(*out);
        let found = match last {
            Some((at, c)) if at == near => c,
            _ => colour(near),
        };
        last = Some((near, found));
        // The dot's colour where it lies, white beside it.
        let shown = |at: Point, c: Option<[f32; 3]>| {
            let dist = (at.x - u).hypot(at.y - v) * pitch;
            let cover = ((radius - dist) / place.px + 0.5).clamp(0.0, 1.0) as f32;
            c.unwrap_or_else(|| stray(own, at, space.channels)).map(|v| 1.0 + (v - 1.0) * cover)
        };
        let mut c = shown(near, found);
        let share = (edge(u, v, near, next).0 * pitch / place.px + 0.5).min(1.0) as f32;
        if share < 1.0 {
            for (c, other) in c.iter_mut().zip(shown(next, colour(next))) {
                *c = other + (*c - other) * share;
            }
        }
        *out = premultiply(c, f32::from(out[3]) / 255.0);
    });
}

/// Colour `c` of the dot at `at`, each of its `channels` off by up to [`DOT_STRAY`] (mostly by less).
fn stray(c: [f32; 3], at: Point, channels: Channels) -> [f32; 3] {
    let (Some(i), Some(j)) = (cell(at.x), cell(at.y)) else { return c };
    let off = |k: u64| (DOT_STRAY * (rand(2, i, j, k) + rand(2, i, j, k + 1) - 1.0)) as f32;
    if channels == Channels::KPlane {
        // One ink, and none where the object has next to none: black doesn't dirty its colours.
        let share = c.map(|v| ((1.0 - v) / DOT_STRAY as f32).clamp(0.0, 1.0));
        let off = off(4);
        return std::array::from_fn(|k| (c[k] + off * share[k]).clamp(0.0, 1.0));
    }
    let mut k = 2;
    c.map(|v| {
        k += 2;
        (v + off(k)).clamp(0.0, 1.0)
    })
}

/// A pixel's colour as the channels the Pixelate filters treat apart (straight, 0..1; see
/// [`Channels`]), and how many of the four there are.
fn split(p: [u8; 4], channels: Channels) -> ([f32; 4], usize) {
    let a = f32::from(p[3]);
    let [r, g, b] = [p[0], p[1], p[2]].map(|v| if a > 0.0 { (f32::from(v) / a).min(1.0) } else { 0.0 });
    match channels {
        Channels::Rgb => ([r, g, b, 0.0], 3),
        Channels::Cmyk => {
            // A light black generation, as separations print: black ink takes over in the
            // shadows, coloured inks build the midtones.
            let k = (1.0 - r.max(g).max(b)).powi(2);
            let ink = |v: f32| if k < 1.0 { ((1.0 - v - k) / (1.0 - k)).clamp(0.0, 1.0) } else { 0.0 };
            ([ink(r), ink(g), ink(b), k], 4)
        }
        Channels::CmyPlane => ([1.0 - r, 1.0 - g, 1.0 - b, 0.0], 3),
        Channels::KPlane => ([1.0 - r, 0.0, 0.0, 0.0], 1),
    }
}

/// The pixel of channel values `v` ([`split`]'s) at coverage `alpha` (premultiplied).
fn join(v: [f32; 4], channels: Channels, alpha: u8) -> [u8; 4] {
    let [a, b, c, d] = v.map(|x| x.clamp(0.0, 1.0));
    let rgb = match channels {
        Channels::Rgb => [a, b, c],
        Channels::Cmyk => [(1.0 - a) * (1.0 - d), (1.0 - b) * (1.0 - d), (1.0 - c) * (1.0 - d)],
        Channels::CmyPlane => [1.0 - a, 1.0 - b, 1.0 - c],
        Channels::KPlane => [1.0 - a; 3],
    };
    let al = f32::from(alpha);
    let [r, g, b] = rgb.map(|x| (x * al).round().clamp(0.0, al) as u8);
    [r, g, b, alpha]
}

/// Which of Color Halftone's four screen angles channel `i` of `channels` uses: the K plane's
/// only channel is the fourth (black) one.
fn angle_of(channels: Channels, i: usize) -> usize {
    if channels == Channels::KPlane { 3 } else { i }
}

/// The share of a `1` × `1` square that a circle of radius `rho` around its centre covers.
fn circle_in_square(rho: f64) -> f64 {
    let half = 0.5;
    if rho <= half {
        std::f64::consts::PI * rho * rho
    } else if rho < std::f64::consts::FRAC_1_SQRT_2 {
        // The circle less the four caps beyond the square's sides.
        let cap = rho * rho * (half / rho).acos() - half * (rho * rho - half * half).sqrt();
        std::f64::consts::PI * rho * rho - 4.0 * cap
    } else {
        1.0
    }
}

/// The radius (in cells) of the dot that covers share `v` of its cell.
fn dot_radius(v: f64) -> f64 {
    const STEPS: usize = 256;
    static TABLE: OnceLock<[f64; STEPS + 1]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|k| {
            let target = k as f64 / STEPS as f64;
            let (mut lo, mut hi) = (0.0, std::f64::consts::FRAC_1_SQRT_2);
            for _ in 0..48 {
                let mid = 0.5 * (lo + hi);
                if circle_in_square(mid) < target {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            hi
        })
    });
    let x = if v.is_finite() { v.clamp(0.0, 1.0) * STEPS as f64 } else { 0.0 };
    let k = (x.floor() as usize).min(STEPS - 1);
    let (a, b) = (table.get(k).copied().unwrap_or(0.0), table.get(k + 1).copied().unwrap_or(0.0));
    a + (b - a) * (x - k as f64)
}

/// One channel's halftone screen: square cells at an angle, each with the dot of its mean value.
struct Screen {
    /// Document coordinates relative to the centre → cells.
    to_cells: Affine,
    /// The first cell's indices and the grid's size in cells.
    origin: (i64, i64),
    size: (usize, usize),
    /// Per cell: the channel's sum (× coverage) and the coverage's (then the dot's radius in
    /// document units, in `sums[k][0]`).
    sums: Vec<[f32; 2]>,
}

impl Screen {
    /// The screen at `angle`° with cells `side` wide over the raster `place` covers; `None` when
    /// it would have more than `limit` cells.
    fn new(place: &Place, angle: f64, side: f64, limit: usize) -> Option<Self> {
        let to_cells = Affine::scale(1.0 / side) * Affine::rotate(angle.to_radians());
        let corners = [(0.0, 0.0), (place.w as f64, 0.0), (0.0, place.h as f64), (place.w as f64, place.h as f64)];
        let pts = corners.map(|(x, y)| to_cells * (place.to_rel * Point::new(x, y)));
        let (lo, hi) = pts.iter().fold(((f64::INFINITY, f64::INFINITY), (f64::NEG_INFINITY, f64::NEG_INFINITY)), |(lo, hi), p| {
            ((lo.0.min(p.x), lo.1.min(p.y)), (hi.0.max(p.x), hi.1.max(p.y)))
        });
        let (i0, j0, i1, j1) = (cell(lo.0)?.checked_sub(1)?, cell(lo.1)?.checked_sub(1)?, cell(hi.0)?.checked_add(1)?, cell(hi.1)?.checked_add(1)?);
        let gw = usize::try_from(i1.checked_sub(i0)?.checked_add(1)?).ok()?;
        let gh = usize::try_from(j1.checked_sub(j0)?.checked_add(1)?).ok()?;
        (gw.checked_mul(gh)? <= limit).then(|| Self { to_cells, origin: (i0, j0), size: (gw, gh), sums: vec![[0.0; 2]; gw * gh] })
    }

    /// The index of cell (`i`, `j`) in the grid.
    fn slot(&self, i: i64, j: i64) -> Option<usize> {
        let x = usize::try_from(i.checked_sub(self.origin.0)?).ok().filter(|x| *x < self.size.0)?;
        let y = usize::try_from(j.checked_sub(self.origin.1)?).ok().filter(|y| *y < self.size.1)?;
        Some(y * self.size.0 + x)
    }
}

/// Color Halftone: each channel screened at its angle in square cells sized so that a dot of
/// `max_radius` (pixels of the document's raster grid, `space.line` each) fills one; each cell's
/// dot covers the mean ink coverage of that cell (white stays white, black black).
/// Coverage stays as it is.
pub(super) fn color_halftone(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, max_radius: f64, angles: [f64; 4]) {
    let Some(place) = Place::new(space, w, h) else { return };
    let side = max_radius * space.line * std::f64::consts::SQRT_2;
    // Cells under 3 pixels can't show their dots: on average a screen is the image itself.
    if !(side.is_finite() && side / place.px >= 3.0) {
        return;
    }
    // Screen RGB as dark ink against white, like the CMY channel previews.
    let channels = if space.channels == Channels::Rgb { Channels::CmyPlane } else { space.channels };
    let n = split([0; 4], channels).1;
    let limit = w.saturating_mul(h).saturating_add(4096);
    let mut screens = Vec::with_capacity(n);
    for i in 0..n {
        let angle = angles.get(angle_of(channels, i)).copied().unwrap_or(0.0);
        let Some(s) = Screen::new(&place, angle, side, limit) else { return };
        screens.push(s);
    }
    // Each cell's mean of each channel, weighted by coverage.
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let (v, _) = split(*p, channels);
        let a = f32::from(p[3]) / 255.0;
        let q = place.at(x, y);
        for (s, v) in screens.iter_mut().zip(v) {
            let c = s.to_cells * q;
            if let (Some(i), Some(j)) = (cell(c.x), cell(c.y))
                && let Some(sum) = s.slot(i, j).and_then(|k| s.sums.get_mut(k))
            {
                sum[0] += v * a;
                sum[1] += a;
            }
        }
    });
    for s in &mut screens {
        for sum in &mut s.sums {
            let mean = if sum[1] > 1e-6 { f64::from(sum[0] / sum[1]) } else { 0.0 };
            // Full strength fills the cell, corners too; none leaves no speck.
            let radius = match mean {
                m if m >= 254.5 / 255.0 => side / std::f64::consts::SQRT_2 + 0.5 * place.px,
                m if m <= 0.5 / 255.0 => 0.0,
                m => dot_radius(m) * side,
            };
            sum[0] = radius as f32;
        }
    }
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let mut v = [0.0f32; 4];
        for (s, out) in screens.iter().zip(v.iter_mut()) {
            let c = s.to_cells * q;
            let (Some(i), Some(j)) = (cell(c.x), cell(c.y)) else { continue };
            // A dot reaches past its cell into the neighbours on the pixel's side only.
            let (si, sj) = (if c.x - (i as f64) < 0.5 { -1 } else { 1 }, if c.y - (j as f64) < 0.5 { -1 } else { 1 });
            for (di, dj) in [(0, 0), (si, 0), (0, sj), (si, sj)] {
                let (ci, cj) = (i.wrapping_add(di), j.wrapping_add(dj));
                let radius = s.slot(ci, cj).and_then(|k| s.sums.get(k)).map_or(0.0, |sum| f64::from(sum[0]));
                if radius <= 0.0 {
                    continue;
                }
                let dist = (c.x - (ci as f64 + 0.5)).hypot(c.y - (cj as f64 + 0.5)) * side;
                *out = out.max(((radius - dist) / place.px + 0.5).clamp(0.0, 1.0) as f32);
            }
        }
        *p = join(v, channels, p[3]);
    });
}

/// Mezzotint: every channel turned fully on or off where it is above or below a random threshold
/// pattern, the same for all channels: greys become dots or streaks of black and white, colours add
/// the pure colours between.
pub(super) fn mezzotint(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, kind: Mezzotint) {
    let Some(place) = Place::new(space, w, h) else { return };
    // Inks that share a pattern print over each other: a grey split into four inks would come out
    // too light. So a CMYK document's screen colours are taken as three, and the K plane has a
    // pattern of its own.
    let (channels, salt) = match space.channels {
        Channels::Cmyk => (Channels::CmyPlane, SALT_MEZZOTINT),
        Channels::KPlane => (Channels::KPlane, SALT_MEZZOTINT + 1),
        channels => (channels, SALT_MEZZOTINT),
    };
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let (mut v, n) = split(*p, channels);
        let mut t = threshold(kind, salt, q);
        if channels == Channels::KPlane && t < 0.5 {
            // No scatter of black ink where the art has none: the coloured inks bring it.
            t = (0.5 - (0.5 - t) / kind.spread()).max(0.0);
        }
        for value in v.iter_mut().take(n) {
            *value = if kind.contrast(f64::from(*value)) > t { 1.0 } else { 0.0 };
        }
        *p = join(v, channels, p[3]);
    });
}

/// Mezzotint's seed.
const SALT_MEZZOTINT: u64 = 16;

/// Mezzotint's threshold at point `q` (document units around the centre) of pattern `salt`. It
/// passes 0 and 1 at both ends, so black and white get a scatter of dots too.
fn threshold(kind: Mezzotint, salt: u64, q: Point) -> f64 {
    let grain = |size: f64| match (cell(q.x / size), cell(q.y / size)) {
        (Some(i), Some(j)) => rand(salt, i, j, 1),
        _ => 0.5,
    };
    let noise = match kind {
        Mezzotint::Dots { size, smooth: false, .. } => grain(f64::from(size)),
        Mezzotint::Dots { size, grainy, .. } => {
            // Rough blobs, a little wider than high.
            let s = 0.9 * f64::from(size);
            let blob = value_noise(salt, q.x / s, 1.25 * q.y / s);
            let rough = if grainy { 0.5 } else { 0.22 };
            blob + (grain(1.0) - blob) * rough
        }
        // Blended along x only: whole rows.
        Mezzotint::Lines { length, width } => value_noise(salt, q.x / f64::from(length), (q.y / f64::from(width)).floor()),
    };
    0.5 + kind.spread() * (noise - 0.5)
}
