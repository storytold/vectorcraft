//! Scattered screening: round dots at irregular positions, with no grid or angle, whose edges run
//! together into blobs as the tone rises.
//!
//! The dots' centers are a random scatter with none nearer than [`NEAREST`] cells to another,
//! about one per cell. Each dot gets a radius from the tone under it ([`Radii`]), read from a
//! reference area so that the share of an area in ink is the tone there. Around each center a
//! bell-shaped field falls off, as wide as a share of the dot's radius, and the fields of neighbors
//! add up. The ink is where that sum is above the height a lone dot has at its radius. Where two
//! dots come close, the sum between them joins them with a rounded neck. The bells of small dots are
//! narrow, so light tones keep round dots; the spread sets how wide the bells are for their dots'
//! size and how much the dots' sizes differ ([`Law`]). Where two dots would meet in a point, or
//! leave a hole too small to stay round, a small dot joins them ([`bridges`]), reducing tight turns in
//! the outline.
//!
//! Everything is placed from the document's origin and the seed, so the same art and settings give
//! the same dots whatever part of the screen is drawn. Inside this module lengths are in cells.

use std::collections::{BTreeMap, VecDeque};

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, shapes};
use vectorcraft_trace::Level;

use super::{Inside, MIN_TONE, Samples};
use crate::util::noise;

/// The least distance between two dots' centers. With [`CANDIDATES`] it gives one dot per cell.
const NEAREST: f64 = 0.76;
/// How many cells from the document's origin dots can be placed: closer in, a place in a cell still
/// has more than three decimals.
pub(super) const FARTHEST: f64 = 1e12;
/// Random places tried for a dot in each cell.
const CANDIDATES: usize = 12;
/// Rounds in which the places are taken ([`scatter`]).
const ROUNDS: usize = 12;
/// Field samples along the side of a cell.
const NODES: usize = 8;
/// How close the outlines follow the field.
const TOLERANCE: f64 = 0.015;
/// The radius of the smallest dot: one of [`MIN_TONE`]'s area is 0.056.
const SPECK: f64 = 0.05;
/// The side in cells of the area [`RADII`] were measured in.
#[cfg(test)]
const REFERENCE: usize = 64;
/// How many scatters [`RADII`] were measured over.
#[cfg(test)]
const SAMPLES: usize = 4;
/// The radii, in cells, at which the reference area's ink is measured: [`RADIUS_STEPS`] of them,
/// spaced by the same factor from [`RADIUS_LEAST`] to [`RADIUS_MOST`].
#[cfg(test)]
const RADIUS_STEPS: usize = 128;
const RADIUS_LEAST: f64 = 0.02;
/// The largest radius: it covers the widest gap between dots, and keeps a bell's height inside an
/// `f32`.
const RADIUS_MOST: f64 = 2.0;
/// A bell's width as a share of its dot's radius ([`Law::fall`]) at no spread and at full spread.
const SOFT_LEAST: f64 = 0.8;
const SOFT_MOST: f64 = 4.0;
/// How much the dots' sizes differ at no spread and at full spread.
const VARY_LEAST: f64 = 0.3;
const VARY_MOST: f64 = 1.0;
/// The least fall of a bell, which keeps a large dot's bell within a few cells.
const FALL_LEAST: f64 = 3.0;
/// How far below a lone dot's edge a bell is left out: e^−10 of that height.
const CUT: f64 = 10.0;
/// The most a bell rises above a lone dot's edge, e^60 of it, which keeps the sum of the bells
/// finite.
const TOP: f64 = 60.0;
/// How far the areas of two colors overlap where they meet inside a blob, so that no light line
/// shows between them.
const OVERLAP: f64 = 0.03;

/// Entry `n` of a table of `w` × `h` entries, row by row, and those next to it on every side.
fn next_to(n: usize, (w, h): (usize, usize)) -> impl Iterator<Item = usize> {
    let (i, j) = (n % w, n / w);
    (j.saturating_sub(1)..(j + 2).min(h)).flat_map(move |j| (i.saturating_sub(1)..(i + 2).min(w)).map(move |i| j * w + i))
}

/// Whether square `i`, `j` (by its top left node) of a field `w` × `h` nodes may hold an outline
/// of color `c`: not when its corners are ink and the nodes around them are all `c`.
fn may_hold_outline(colors: &[Option<[u8; 3]>], field: &[f32], (w, h): (usize, usize), (i, j): (usize, usize), c: [u8; 3]) -> bool {
    let corners = [j * w + i, j * w + i + 1, (j + 1) * w + i, (j + 1) * w + i + 1];
    let mut near = (j.saturating_sub(1)..(j + 3).min(h)).flat_map(|j| (i.saturating_sub(1)..(i + 3).min(w)).map(move |i| j * w + i));
    !(corners.iter().all(|&n| field[n] > 0.0) && near.all(|n| colors[n] == Some(c)))
}

/// Colors whose overlapping cut may be positive here. If the cut is positive, the difference
/// between this dot's distance and the nearest dot's distance is less than twice OVERLAP,
/// since the distance between the two dots is at most the sum of their distances to this node.
struct ColorCandidates {
    /// Node ranges in one shared color buffer, including the end of the last node.
    starts: Vec<usize>,
    colors: Vec<[u8; 3]>,
}

impl ColorCandidates {
    fn new(nodes: usize) -> Self {
        let mut starts = Vec::with_capacity(nodes + 1);
        starts.push(0);
        Self { starts, colors: Vec::new() }
    }

    /// Append one node without allocating scratch storage or a separate color vector.
    fn push(&mut self, dots: impl IntoIterator<Item = ([u8; 3], f64)>, nearest: f64) {
        let start = self.colors.len();
        let farthest = nearest.sqrt() + 2.0 * OVERLAP;
        for (color, distance) in dots {
            if distance.sqrt() <= farthest && !self.colors[start..].contains(&color) {
                self.colors.push(color);
            }
        }
        self.starts.push(self.colors.len());
    }

    fn at(&self, n: usize) -> &[[u8; 3]] {
        &self.colors[self.starts[n]..self.starts[n + 1]]
    }
}

/// A piece is single-colored only if no overlapping cut of another color reaches its ink.
fn piece_colors(pieces: &[u32], candidates: &ColorCandidates) -> BTreeMap<u32, Option<[u8; 3]>> {
    let mut colors: BTreeMap<u32, Option<[u8; 3]>> = BTreeMap::new();
    for (n, &piece) in pieces.iter().enumerate().filter(|p| *p.1 != 0) {
        for &c in candidates.at(n) {
            colors.entry(piece).and_modify(|one| *one = one.filter(|one| *one == c)).or_insert(Some(c));
        }
    }
    colors
}

/// Every positive corner of a cut contributes all its adjacent squares, even when the
/// nearest-dot labels around it never name that color.
fn color_outline_squares(
    colors: &[Option<[u8; 3]>],
    candidates: &ColorCandidates,
    field: &[f32],
    (w, h): (usize, usize),
    mixed: impl Fn(usize) -> bool,
) -> BTreeMap<[u8; 3], Vec<(usize, usize)>> {
    let mut squares: BTreeMap<[u8; 3], Vec<(usize, usize)>> = BTreeMap::new();
    let mut seen: Vec<[u8; 3]> = vec![];
    for j in 0..h - 1 {
        for i in 0..w - 1 {
            if ![j * w + i, j * w + i + 1, (j + 1) * w + i, (j + 1) * w + i + 1].iter().any(|&n| mixed(n)) {
                continue;
            }
            seen.clear();
            let corners = [j * w + i, j * w + i + 1, (j + 1) * w + i, (j + 1) * w + i + 1];
            for c in corners.iter().filter(|&&n| field[n] > 0.0).flat_map(|&n| candidates.at(n).iter().copied()) {
                if !seen.contains(&c) {
                    seen.push(c);
                    if may_hold_outline(colors, field, (w, h), (i, j), c) {
                        squares.entry(c).or_default().push((i, j));
                    }
                }
            }
        }
    }
    squares
}

/// The ink of one screen.
pub(super) struct Ink {
    /// Each piece of ink with its holes and, with the colors asked for, its color as
    /// [`Samples::cell_color`] gives it.
    pub shapes: Vec<(PathData, [u8; 3])>,
    /// How many separate outlines the ink has, holes left out.
    pub count: usize,
}

/// A dot's center and its size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dot {
    x: f64,
    y: f64,
    /// The larger, the larger the dot for the same tone ([`Law::grow`]): 0..1 for a dot of the
    /// scatter.
    size: f64,
    /// The dot's radius over the tone's ([`Law::size`]): [`Law::grow`] of `size`, set by
    /// [`joined`].
    grow: f64,
    /// The log of the share of its bell the dot adds to the field: 0 for a dot of the scatter, and
    /// below 0 for a joining dot that a waist needs only a little of ([`pinch`]).
    lift: f64,
    /// The dot joins others ([`bridges`]) and is not one of the scatter's.
    bridge: bool,
}

/// The dots of the cells `nx` × `ny` from a corner cell, positions measured from that corner.
#[derive(Clone)]
struct Scatter {
    nx: usize,
    ny: usize,
    dots: Vec<Dot>,
    /// Where each cell's dots start in `dots`, row by row, and the end.
    starts: Vec<usize>,
}

impl Scatter {
    /// The dots in the cells up to `reach` cells away from the one `x`, `y` is in.
    fn around(&self, x: f64, y: f64, reach: usize) -> impl Iterator<Item = usize> {
        let range = |v: f64, n: usize| {
            let v = (v.max(0.0) as usize).min(n.saturating_sub(1));
            v.saturating_sub(reach)..(v + reach + 1).min(n)
        };
        let columns = range(x, self.nx);
        range(y, self.ny).flat_map(move |j| {
            let at = |i: usize| self.starts.get(j * self.nx + i).copied().unwrap_or(self.dots.len());
            at(columns.start)..at(columns.end)
        })
    }

    /// These dots and `more`, each after the dots of its cell.
    fn with(&self, more: Vec<Dot>) -> Self {
        let cell =
            |d: &Dot| ((d.y.max(0.0) as usize).min(self.ny.saturating_sub(1))) * self.nx + (d.x.max(0.0) as usize).min(self.nx.saturating_sub(1));
        let mut by_cell: Vec<Vec<Dot>> = vec![vec![]; self.nx * self.ny];
        for d in more {
            if let Some(c) = by_cell.get_mut(cell(&d)) {
                c.push(d);
            }
        }
        let (mut dots, mut starts) = (Vec::with_capacity(self.dots.len()), Vec::with_capacity(self.starts.len()));
        for (c, extra) in by_cell.into_iter().enumerate() {
            starts.push(dots.len());
            let ours = self.starts.get(c).copied().unwrap_or(0)..self.starts.get(c + 1).copied().unwrap_or(0);
            dots.extend(self.dots.get(ours).unwrap_or_default());
            dots.extend(extra);
        }
        starts.push(dots.len());
        Self { nx: self.nx, ny: self.ny, dots, starts }
    }
}

/// Cells on each side needed by every scatter round.
fn scatter_margin() -> usize {
    (ROUNDS as f64 * 2.0 * NEAREST).ceil() as usize + 1
}

/// The dots of screen `channel` for `seed` in the cells `nx` × `ny` from cell (`x0`, `y0`) of the
/// document.
///
/// Each cell has [`CANDIDATES`] random places, each with a random rank. In each round every
/// place that ranks above all others within [`NEAREST`] of it gets a dot, and the places that
/// near to a dot are dropped. A round reads no farther than 2 × [`NEAREST`], so with enough cells
/// around the wanted ones the dots do not depend on which cells were asked for.
fn scatter(seed: u64, channel: usize, (x0, y0): (i64, i64), (nx, ny): (usize, usize)) -> Scatter {
    let margin = scatter_margin();
    let (w, h) = (nx + 2 * margin, ny + 2 * margin);
    let corner = (x0 - margin as i64, y0 - margin as i64);
    // Every random number has its own place in the sequence of its cell.
    let random = |i: usize, j: usize, k: usize, what: u64| {
        let (a, b) = ((corner.0 + i as i64) as u64, (corner.1 + j as i64) as u64);
        (noise(seed, a, b, (channel as u64) << 32 | (k as u64) << 2 | what) + 1.0) / 2.0
    };
    let places: Vec<(Point, f64)> = (0..w * h * CANDIDATES)
        .map(|n| {
            let (cell, k) = (n / CANDIDATES, n % CANDIDATES);
            let (i, j) = (cell % w, cell / w);
            (Point::new(i as f64 + random(i, j, k, 0), j as f64 + random(i, j, k, 1)), random(i, j, k, 2))
        })
        .collect();
    let near = |n: usize| next_to(n / CANDIDATES, (w, h)).flat_map(|c| c * CANDIDATES..(c + 1) * CANDIDATES);
    let close = |a: usize, b: usize| a != b && places[a].0.distance_squared(places[b].0) < NEAREST * NEAREST;
    let mut open = vec![true; places.len()];
    let mut taken = vec![false; places.len()];
    let mut left: Vec<usize> = (0..places.len()).collect();
    for _ in 0..ROUNDS {
        let above = |a: usize, b: usize| (places[a].1, a) > (places[b].1, b);
        // (The rank is the cheapest test and leaves out half of the places.)
        let won: Vec<usize> = left.iter().copied().filter(|&n| near(n).all(|o| !above(o, n) || !open[o] || !close(n, o))).collect();
        for n in won {
            taken[n] = true;
            for o in near(n).filter(|&o| o == n || close(n, o)) {
                open[o] = false;
            }
        }
        left.retain(|&n| open[n]);
        if left.is_empty() {
            break;
        }
    }
    let (mut dots, mut starts) = (vec![], Vec::with_capacity(nx * ny + 1));
    for j in margin..margin + ny {
        for i in margin..margin + nx {
            starts.push(dots.len());
            for k in 0..CANDIDATES {
                let n = (j * w + i) * CANDIDATES + k;
                if taken[n] {
                    let p = places[n].0;
                    dots.push(Dot { x: p.x - margin as f64, y: p.y - margin as f64, size: random(i, j, k, 3), grow: 1.0, lift: 0.0, bridge: false });
                }
            }
        }
    }
    starts.push(dots.len());
    Scatter { nx, ny, dots, starts }
}

/// The shape of the field for a spread.
#[derive(Clone, Copy, Debug)]
struct Law {
    /// A bell's width as a share of its dot's radius.
    soft: f64,
    /// How much the dots' sizes differ.
    vary: f64,
}

impl Law {
    /// The law for `spread` (0..1): at 0 the bells are narrow and dots join little more than
    /// where they touch, and at 1 wide bells and dots of more different sizes make heavy blobs.
    fn of(spread: f64) -> Self {
        let s = spread.clamp(0.0, 1.0);
        Self { soft: SOFT_LEAST * (SOFT_MOST / SOFT_LEAST).powf(s), vary: VARY_LEAST + (VARY_MOST - VARY_LEAST) * s }
    }

    /// How many times the tone's radius a dot of `size` is.
    fn grow(self, size: f64) -> f64 {
        (self.vary * (size - 0.5)).exp()
    }

    /// A dot's radius for `radius`, by its own size.
    fn size(self, d: &Dot, radius: f64) -> f64 {
        d.grow * radius
    }

    /// How fast the bell of a dot of `radius` falls off: exp(−fall × distance²). Its width is a
    /// share of the radius, so a small dot's bell is as round at its edge as a large one's.
    fn fall(self, radius: f64) -> f64 {
        (1.0 / (2.0 * self.soft * radius * radius)).max(FALL_LEAST)
    }

    /// The most times the tone's radius a dot is: the largest dot of the scatter, or the largest
    /// joining dot ([`JOIN_MOST`] times the smallest dot).
    fn most(self) -> f64 {
        self.grow(1.0).max(JOIN_MOST * self.grow(0.0))
    }

    /// The farthest a bell of a dot of `radius` reaches: past it, the bell is below e^−[`CUT`].
    fn reach(self, radius: f64) -> f64 {
        let fall = self.fall(radius);
        ((fall * self.most().powi(2) * radius * radius + CUT) / fall).sqrt()
    }

    /// The field at `x`, `y` with every dot of `radius` in cells, from the dots `near`: positive
    /// where there is ink. It is the log of the sum of the bells, each its dot's share
    /// ([`Dot::lift`]) of 1 at its dot's edge, and it rises with the radius.
    fn at(self, dots: &Scatter, near: &[usize], x: f64, y: f64, radius: f64) -> f64 {
        let fall = self.fall(radius);
        let mut sum = 0.0;
        if radius > 0.0 {
            for d in near.iter().filter_map(|&n| dots.dots.get(n)) {
                let top = fall * self.size(d, radius).powi(2) + d.lift;
                let e = top - fall * ((d.x - x).powi(2) + (d.y - y).powi(2));
                if e > -CUT {
                    sum += e.min(TOP).exp();
                }
            }
        }
        sum.max(1e-30).ln()
    }

    /// [`Law::at`] at `p` with its slopes, for one `radius` around `p`: one pass over the dots
    /// `near`.
    fn local(self, dots: &Scatter, near: &[usize], p: Point, radius: f64) -> Local {
        let fall = self.fall(radius);
        // The sum of the bells, its gradient and its second derivatives.
        let (mut s, mut gx, mut gy, mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        if radius > 0.0 {
            for d in near.iter().filter_map(|&n| dots.dots.get(n)) {
                let (dx, dy) = (p.x - d.x, p.y - d.y);
                let e = fall * self.size(d, radius).powi(2) + d.lift - fall * (dx * dx + dy * dy);
                if e > -CUT {
                    let w = e.min(TOP).exp();
                    let (ex, ey) = (-2.0 * fall * dx, -2.0 * fall * dy);
                    s += w;
                    (gx, gy) = (gx + w * ex, gy + w * ey);
                    (xx, yy, xy) = (xx + w * (ex * ex - 2.0 * fall), yy + w * (ey * ey - 2.0 * fall), xy + w * ex * ey);
                }
            }
        }
        if s < 1e-30 {
            return Local { value: 1e-30f64.ln(), ..Local::default() };
        }
        // The log of the sum.
        let (gx, gy) = (gx / s, gy / s);
        Local { value: s.ln(), gx, gy, xx: xx / s - gx * gx, yy: yy / s - gy * gy, xy: xy / s - gx * gy }
    }

    /// The field at the nodes ([`NODES`] per cell) from (`from`, `from`) cells in, over `nx` × `ny`
    /// cells with both ends, row by row, with every dot of `radius` in cells ([`Law::at`]). The
    /// bells are added up along rows and columns, which is quicker for one radius.
    #[cfg(test)]
    fn nodes(self, dots: &Scatter, radius: f64, from: usize, (nx, ny): (usize, usize)) -> Vec<f32> {
        let (w, h) = (nx * NODES + 1, ny * NODES + 1);
        let mut sums = vec![0.0f64; w * h];
        let fall = self.fall(radius);
        // The nodes `reach` around `v`, with `top` less the bell's fall to each.
        let along = |v: f64, n: usize, reach: f64, top: f64| {
            let v = v - from as f64;
            let lo = ((v - reach) * NODES as f64).ceil().max(0.0) as usize;
            let hi = ((v + reach) * NODES as f64).floor().min(n as f64 - 1.0);
            let hi = if hi < 0.0 { 0 } else { hi as usize + 1 };
            (lo, (lo..hi).map(|k| top - fall * (k as f64 / NODES as f64 - v).powi(2)).map(|e| (e, e.exp())).collect::<Vec<(f64, f64)>>())
        };
        for d in &dots.dots {
            let top = fall * self.size(d, radius).powi(2) + d.lift;
            let reach = ((top + CUT).max(0.0) / fall).sqrt();
            let ((x, across), (y, down)) = (along(d.x, w, reach, 0.0), along(d.y, h, reach, top));
            for (j, b) in down.iter().enumerate() {
                let start = (y + j) * w + x;
                let Some(row) = sums.get_mut(start..start + across.len()) else { continue };
                for (s, a) in row.iter_mut().zip(&across) {
                    // (As [`Law::at`] leaves them out.)
                    if a.0 + b.0 > -CUT {
                        *s += a.1 * b.1;
                    }
                }
            }
        }
        sums.into_iter().map(|sum| (sum.max(1e-30).ln()) as f32).collect()
    }
}

/// How many cells of dots around an area its field reads.
const AROUND: usize = 3;

/// The spreads [`RADII`] holds radii for: k / ([`SPREADS`] − 1) for each k.
const SPREADS: usize = 11;
/// The tones [`RADII`] holds radii for: k / [`TONE_STEPS`] for each k up to it.
const TONE_STEPS: usize = 64;

/// The dot radius in cells at which a share k / [`TONE_STEPS`] of an area is ink, for each spread
/// k / ([`SPREADS`] − 1), with the field's shape for that spread ([`Law::of`]). The radii were
/// measured on four scatters over a reference area 64 cells wide (`tests::measure`); after a
/// change to the field, the scatter or the joining dots, print them again with the test
/// `radii_table`.
#[rustfmt::skip]
const RADII: [[f32; TONE_STEPS + 1]; SPREADS] = [
    [
        0.02000, 0.07005, 0.09929, 0.12180, 0.14032, 0.15690, 0.17178, 0.18548, 0.19824, 0.21001, 0.22082, 0.23035, 0.23720,
        0.24144, 0.24494, 0.24710, 0.24927, 0.25146, 0.25359, 0.25544, 0.25731, 0.25920, 0.26110, 0.26298, 0.26482, 0.26666,
        0.26852, 0.27040, 0.27228, 0.27406, 0.27586, 0.27767, 0.27949, 0.28133, 0.28313, 0.28488, 0.28665, 0.28843, 0.29022,
        0.29203, 0.29376, 0.29547, 0.29718, 0.29891, 0.30064, 0.30239, 0.30419, 0.30609, 0.30799, 0.30992, 0.31185, 0.31379,
        0.31599, 0.31842, 0.32086, 0.32332, 0.32580, 0.32906, 0.33255, 0.33608, 0.34045, 0.34632, 0.35408, 0.36904, 0.72458,
    ],
    [
        0.02000, 0.06980, 0.09889, 0.12131, 0.13982, 0.15624, 0.17115, 0.18473, 0.19716, 0.20845, 0.21874, 0.22613, 0.22985,
        0.23308, 0.23594, 0.23774, 0.23956, 0.24138, 0.24323, 0.24489, 0.24638, 0.24788, 0.24939, 0.25091, 0.25244, 0.25395,
        0.25546, 0.25697, 0.25849, 0.26002, 0.26156, 0.26307, 0.26451, 0.26595, 0.26741, 0.26887, 0.27035, 0.27183, 0.27332,
        0.27483, 0.27635, 0.27787, 0.27941, 0.28095, 0.28253, 0.28432, 0.28611, 0.28792, 0.28974, 0.29157, 0.29354, 0.29572,
        0.29792, 0.30014, 0.30237, 0.30495, 0.30789, 0.31085, 0.31385, 0.31837, 0.32355, 0.33034, 0.33948, 0.35947, 0.77908,
    ],
    [
        0.02000, 0.06947, 0.09847, 0.12075, 0.13914, 0.15553, 0.17026, 0.18355, 0.19546, 0.20598, 0.21376, 0.21917, 0.22144,
        0.22373, 0.22605, 0.22784, 0.22922, 0.23061, 0.23200, 0.23341, 0.23482, 0.23613, 0.23737, 0.23860, 0.23985, 0.24110,
        0.24235, 0.24362, 0.24488, 0.24613, 0.24739, 0.24866, 0.24993, 0.25121, 0.25250, 0.25384, 0.25524, 0.25665, 0.25807,
        0.25949, 0.26092, 0.26236, 0.26408, 0.26583, 0.26759, 0.26937, 0.27116, 0.27302, 0.27500, 0.27699, 0.27900, 0.28102,
        0.28329, 0.28595, 0.28863, 0.29133, 0.29446, 0.29802, 0.30161, 0.30675, 0.31361, 0.32283, 0.33694, 0.36651, 0.80785,
    ],
    [
        0.02000, 0.06908, 0.09795, 0.12004, 0.13837, 0.15463, 0.16909, 0.18189, 0.19292, 0.20181, 0.20666, 0.21060, 0.21251,
        0.21409, 0.21567, 0.21727, 0.21888, 0.22004, 0.22119, 0.22234, 0.22349, 0.22465, 0.22582, 0.22699, 0.22812, 0.22925,
        0.23039, 0.23153, 0.23268, 0.23383, 0.23499, 0.23623, 0.23752, 0.23883, 0.24013, 0.24145, 0.24277, 0.24410, 0.24563,
        0.24718, 0.24873, 0.25030, 0.25187, 0.25352, 0.25541, 0.25732, 0.25925, 0.26119, 0.26322, 0.26541, 0.26762, 0.26986,
        0.27211, 0.27527, 0.27852, 0.28180, 0.28622, 0.29090, 0.29632, 0.30225, 0.31036, 0.32171, 0.33794, 0.36538, 0.75133,
    ],
    [
        0.02000, 0.06858, 0.09731, 0.11928, 0.13752, 0.15353, 0.16745, 0.17934, 0.18924, 0.19512, 0.19823, 0.20058, 0.20297,
        0.20451, 0.20571, 0.20692, 0.20813, 0.20936, 0.21059, 0.21171, 0.21273, 0.21376, 0.21479, 0.21583, 0.21688, 0.21793,
        0.21898, 0.22010, 0.22123, 0.22237, 0.22351, 0.22465, 0.22580, 0.22696, 0.22835, 0.22978, 0.23121, 0.23265, 0.23410,
        0.23558, 0.23734, 0.23912, 0.24091, 0.24271, 0.24461, 0.24681, 0.24902, 0.25126, 0.25360, 0.25637, 0.25917, 0.26200,
        0.26531, 0.26875, 0.27225, 0.27687, 0.28157, 0.28660, 0.29176, 0.29921, 0.30792, 0.31802, 0.33248, 0.37371, 0.77908,
    ],
    [
        0.02000, 0.06813, 0.09662, 0.11842, 0.13651, 0.15208, 0.16510, 0.17591, 0.18309, 0.18678, 0.18984, 0.19127, 0.19272,
        0.19418, 0.19565, 0.19688, 0.19786, 0.19884, 0.19983, 0.20082, 0.20181, 0.20282, 0.20382, 0.20484, 0.20587, 0.20690,
        0.20794, 0.20898, 0.21003, 0.21108, 0.21231, 0.21356, 0.21482, 0.21609, 0.21737, 0.21865, 0.22024, 0.22194, 0.22365,
        0.22538, 0.22713, 0.22925, 0.23139, 0.23355, 0.23576, 0.23823, 0.24072, 0.24323, 0.24602, 0.24897, 0.25196, 0.25522,
        0.25869, 0.26221, 0.26606, 0.27000, 0.27441, 0.27941, 0.28496, 0.29120, 0.29792, 0.30751, 0.33525, 0.38036, 0.75133,
    ],
    [
        0.02000, 0.06759, 0.09589, 0.11746, 0.13523, 0.14991, 0.16168, 0.17047, 0.17543, 0.17779, 0.17972, 0.18167, 0.18316,
        0.18418, 0.18520, 0.18623, 0.18727, 0.18831, 0.18935, 0.19028, 0.19120, 0.19213, 0.19307, 0.19401, 0.19495, 0.19590,
        0.19694, 0.19808, 0.19924, 0.20040, 0.20157, 0.20274, 0.20402, 0.20565, 0.20729, 0.20895, 0.21062, 0.21254, 0.21459,
        0.21667, 0.21876, 0.22099, 0.22324, 0.22552, 0.22786, 0.23029, 0.23275, 0.23524, 0.23816, 0.24115, 0.24418, 0.24723,
        0.25031, 0.25346, 0.25685, 0.26030, 0.26414, 0.26867, 0.27342, 0.27874, 0.28858, 0.31074, 0.34141, 0.38678, 0.75133,
    ],
    [
        0.02000, 0.06703, 0.09511, 0.11642, 0.13356, 0.14714, 0.15723, 0.16374, 0.16648, 0.16920, 0.17072, 0.17184, 0.17297,
        0.17411, 0.17525, 0.17634, 0.17718, 0.17802, 0.17887, 0.17972, 0.18058, 0.18144, 0.18230, 0.18329, 0.18437, 0.18546,
        0.18655, 0.18765, 0.18876, 0.19008, 0.19170, 0.19334, 0.19499, 0.19669, 0.19860, 0.20053, 0.20249, 0.20449, 0.20655,
        0.20863, 0.21073, 0.21287, 0.21503, 0.21722, 0.21946, 0.22184, 0.22424, 0.22667, 0.22921, 0.23179, 0.23440, 0.23712,
        0.23993, 0.24277, 0.24575, 0.24887, 0.25203, 0.25636, 0.26139, 0.27474, 0.29212, 0.31602, 0.34669, 0.39401, 0.72458,
    ],
    [
        0.02000, 0.06640, 0.09421, 0.11515, 0.13124, 0.14304, 0.15121, 0.15525, 0.15827, 0.15956, 0.16085, 0.16216, 0.16348,
        0.16443, 0.16525, 0.16607, 0.16689, 0.16772, 0.16856, 0.16940, 0.17030, 0.17131, 0.17233, 0.17335, 0.17438, 0.17541,
        0.17660, 0.17821, 0.17984, 0.18148, 0.18318, 0.18502, 0.18687, 0.18874, 0.19060, 0.19248, 0.19437, 0.19628, 0.19811,
        0.19995, 0.20181, 0.20369, 0.20575, 0.20784, 0.20994, 0.21207, 0.21423, 0.21641, 0.21861, 0.22088, 0.22318, 0.22551,
        0.22788, 0.23033, 0.23280, 0.23530, 0.24028, 0.24756, 0.26232, 0.27827, 0.29645, 0.31995, 0.35177, 0.39936, 0.83768,
    ],
    [
        0.02000, 0.06571, 0.09322, 0.11351, 0.12804, 0.13799, 0.14384, 0.14733, 0.14882, 0.15033, 0.15185, 0.15292, 0.15376,
        0.15460, 0.15544, 0.15629, 0.15715, 0.15800, 0.15896, 0.15991, 0.16088, 0.16184, 0.16282, 0.16380, 0.16532, 0.16688,
        0.16846, 0.17005, 0.17173, 0.17342, 0.17512, 0.17684, 0.17856, 0.18031, 0.18206, 0.18373, 0.18536, 0.18700, 0.18866,
        0.19041, 0.19225, 0.19410, 0.19597, 0.19780, 0.19963, 0.20147, 0.20332, 0.20522, 0.20715, 0.20909, 0.21105, 0.21306,
        0.21510, 0.21716, 0.21973, 0.22594, 0.23680, 0.25017, 0.26485, 0.28125, 0.30025, 0.32374, 0.35536, 0.40326, 0.77908,
    ],
    [
        0.02000, 0.06504, 0.09216, 0.11132, 0.12391, 0.13210, 0.13672, 0.13852, 0.14034, 0.14194, 0.14281, 0.14368, 0.14456,
        0.14545, 0.14634, 0.14725, 0.14817, 0.14910, 0.15003, 0.15097, 0.15192, 0.15317, 0.15472, 0.15628, 0.15785, 0.15938,
        0.16090, 0.16245, 0.16400, 0.16557, 0.16715, 0.16874, 0.17029, 0.17172, 0.17315, 0.17459, 0.17605, 0.17761, 0.17919,
        0.18079, 0.18240, 0.18399, 0.18558, 0.18719, 0.18881, 0.19041, 0.19201, 0.19361, 0.19524, 0.19689, 0.19862, 0.20035,
        0.20211, 0.20474, 0.21431, 0.22638, 0.23918, 0.25345, 0.26782, 0.28372, 0.30343, 0.32686, 0.35886, 0.40880, 0.90069,
    ],
];

/// The field's shape for a spread, and the dot radius at which a share `tone` of an area is ink
/// ([`RADII`]). All screens of a halftone share one.
pub(super) struct Radii {
    law: Law,
    /// The logs of the radii for the tones k / [`TONE_STEPS`].
    logs: [f64; TONE_STEPS + 1],
}

impl Radii {
    /// The radii for `spread` (0..1), between those of the spreads around it in [`RADII`] by
    /// their logs.
    pub fn of(spread: f64) -> Self {
        let s = spread.clamp(0.0, 1.0) * (SPREADS - 1) as f64;
        let below = (s.floor() as usize).min(SPREADS - 2);
        let u = s - below as f64;
        let log = |row: usize, k: usize| f64::from(RADII[row][k]).max(RADIUS_LEAST).ln();
        Self { law: Law::of(spread), logs: std::array::from_fn(|k| log(below, k) * (1.0 - u) + log(below + 1, k) * u) }
    }

    /// The radius in cells for `tone` (0..1). Tones below [`MIN_TONE`] fade to none, and tones
    /// that near to full grow to [`RADIUS_MOST`], which leaves no gap.
    fn radius(&self, tone: f64) -> f64 {
        let t = tone.clamp(0.0, 1.0);
        let at = t * TONE_STEPS as f64;
        let k = (at as usize).min(TONE_STEPS - 1);
        let v = at - k as f64;
        let fade = |t: f64| (1.0 - t / MIN_TONE).max(0.0);
        let r = (self.logs[k] * (1.0 - v) + self.logs[k + 1] * v).exp() * (1.0 - fade(t));
        (r + (RADIUS_MOST - r) * fade(1.0 - t)).min(RADIUS_MOST)
    }
}

/// The art's tones for one screen: three samples along the side of a cell, as [`Samples::cell_points`]
/// takes them, each the mean of the cell around it.
struct Tones {
    /// The column and row of the first sample.
    first: (i64, i64),
    w: usize,
    h: usize,
    means: Vec<f64>,
    /// Which samples are inside the outline the dots are clipped to; `None` without one.
    inside: Option<Vec<bool>>,
}

impl Tones {
    /// The tones over the cells `nx` × `ny` from cell (`x0`, `y0`) of side `cell`. With an
    /// `outline`, a mean leaves out the samples outside it while it has some inside, or some on
    /// pixels that hold the art ([`Samples::within`]), so the white around the art does not lighten
    /// the dots on its edge.
    fn new(
        samples: &Samples,
        cell: f64,
        channel: usize,
        (x0, y0): (i64, i64),
        (nx, ny): (usize, usize),
        outline: Option<&(BezPath, FillRule)>,
    ) -> Self {
        // The scatter margin and a cell for the means and for reading between samples.
        let margin = AROUND + 1;
        let (cx, cy) = (x0 - margin as i64, y0 - margin as i64);
        let (w, h) = (3 * (nx + 2 * margin), 3 * (ny + 2 * margin));
        let first = (3 * cx, 3 * cy);
        let grid = outline.map(|o| Inside::new(o, Affine::IDENTITY, cell, cy, y0 + ny as i64 + margin as i64 - 1));
        let inside = grid.map(|g| {
            (0..w * h)
                .map(|n| {
                    let (i, j) = (n % w, n / w);
                    g.contains(cx + (i / 3) as i64, cy + (j / 3) as i64, (i % 3) * 3 + j % 3)
                })
                .collect::<Vec<bool>>()
        });
        let tones: Vec<f64> = (0..w * h).map(|n| samples.tone(Self::place(first, n % w, n / w, cell), channel).clamp(0.0, 1.0)).collect();
        let means = (0..w * h)
            .map(|n| {
                let mean = |of: &dyn Fn(usize) -> bool| {
                    let (sum, n) = next_to(n, (w, h)).filter(|&n| of(n)).fold((0.0, 0u32), |(sum, n), k| (sum + tones[k], n + 1));
                    (n > 0).then(|| sum / f64::from(n))
                };
                let art = |n: usize| samples.is_art(Self::place(first, n % w, n / w, cell));
                let clipped = inside.as_ref().and_then(|inside| mean(&|n| inside[n]).or_else(|| mean(&art)));
                clipped.or_else(|| mean(&|_| true)).unwrap_or(0.0)
            })
            .collect();
        Self { first, w, h, means, inside }
    }

    /// Sample `i`, `j`'s place in the document.
    fn place(first: (i64, i64), i: usize, j: usize, cell: f64) -> Point {
        let at = |first: i64, i: usize| ((first + i as i64) as f64 + 0.5) * cell / 3.0;
        Point::new(at(first.0, i), at(first.1, j))
    }

    /// The tone at `x`, `y` cells from the area's corner, between the samples around it.
    fn at(&self, x: f64, y: f64) -> f64 {
        let margin = (AROUND + 1) as f64;
        let (u, v) = (((x + margin) * 3.0 - 0.5).max(0.0), ((y + margin) * 3.0 - 0.5).max(0.0));
        let (i, j) = ((u as usize).min(self.w - 2), (v as usize).min(self.h - 2));
        let (u, v) = (u - i as f64, v - j as f64);
        let m = |i: usize, j: usize| self.means[j * self.w + i];
        (m(i, j) * (1.0 - u) + m(i + 1, j) * u) * (1.0 - v) + (m(i, j + 1) * (1.0 - u) + m(i + 1, j + 1) * u) * v
    }

    /// The art's color under a dot at `x`, `y`: the mean of the samples of the cell around it that
    /// are inside the outline, or with none, of those that show the art ([`Samples::art_mask`]).
    fn color(&self, samples: &Samples, cell: f64, x: f64, y: f64) -> [u8; 3] {
        let margin = (AROUND + 1) as f64;
        let (i, j) = ((((x + margin) * 3.0) as usize).clamp(1, self.w - 2), (((y + margin) * 3.0) as usize).clamp(1, self.h - 2));
        let c = Self::place(self.first, i, j, cell);
        let mask = self.inside.as_ref().map_or(super::ALL_SAMPLES, |inside| {
            let mask = (0..9).filter(|k| inside[(j + k % 3 - 1) * self.w + i + k / 3 - 1]).fold(0, |mask, k| mask | 1 << k);
            samples.art_mask(c, cell, Affine::IDENTITY, mask).unwrap_or(super::ALL_SAMPLES)
        });
        samples.cell_color(c, cell, Affine::IDENTITY, mask)
    }
}

/// The settings of one scattered screen.
pub(super) struct Screen<'a> {
    pub cell: f64,
    /// The sampled channel, which also picks the screen's own scatter.
    pub channel: usize,
    pub radii: &'a Radii,
    pub seed: u64,
    /// The outline the dots are clipped to later.
    pub outline: Option<&'a (BezPath, FillRule)>,
    /// Take each piece of ink's color from the art under its dots.
    pub colors: bool,
}

/// The whole cells enumerated for the art, including the padding used by the field.
fn cell_bounds(bounds: Rect, cell: f64) -> (i64, i64, i64, i64) {
    let whole = |v: f64| v.clamp(-1e15, 1e15) as i64;
    let from = |v: f64| whole((v / cell - 0.9).floor());
    let to = |v: f64| whole((v / cell + 0.9).ceil());
    let (x0, y0) = (from(bounds.x0), from(bounds.y0));
    let count = |lo: i64, hi: i64| (hi - lo).max(1);
    (x0, y0, count(x0, to(bounds.x1)), count(y0, to(bounds.y1)))
}

/// The cells scattered for the art, including the surrounding dots read by the field.
pub(super) fn cell_count(bounds: Rect, cell: f64) -> f64 {
    let (_, _, nx, ny) = cell_bounds(bounds, cell);
    (nx as f64 + 2.0 * AROUND as f64) * (ny as f64 + 2.0 * AROUND as f64)
}

/// Screens made together within a 128 MiB budget for the scatter's candidate scratch.
/// A screen that exceeds that budget runs alone. Include both field padding and the scatter
/// margin, since thin art can have far more candidates than its unpadded area suggests.
pub(super) fn batch_size(bounds: Rect, cell: f64) -> usize {
    let (_, _, nx, ny) = cell_bounds(bounds, cell);
    let padding = 2.0 * (AROUND + scatter_margin()) as f64;
    let candidates = (nx as f64 + padding) * (ny as f64 + padding) * CANDIDATES as f64;
    // places, left, won, open and taken can all be live in the same round.
    let bytes = candidates * (std::mem::size_of::<(Point, f64)>() + 2 * std::mem::size_of::<usize>() + 2 * std::mem::size_of::<bool>()) as f64;
    ((128.0 * 1024.0 * 1024.0 / bytes) as usize).clamp(1, 4)
}

impl Screen<'_> {
    /// The ink of the art `samples` show over `bounds`.
    pub fn ink(&self, samples: &Samples, bounds: Rect) -> Ink {
        let cell = self.cell;
        // Whole cells, so the nodes have the same places whatever the bounds. Nothing reaches two
        // cells past the bounds ([`super::reach`]).
        // (The limit is past [`FARTHEST`], for bounds nothing was planned for.)
        let (x0, y0, nx, ny) = cell_bounds(bounds, cell);
        let count = |n: i64| usize::try_from(n).unwrap_or(0).max(1);
        let (nx, ny) = (count(nx), count(ny));
        let around = AROUND as i64;
        let dots = scatter(self.seed, self.channel, (x0 - around, y0 - around), (nx + 2 * AROUND, ny + 2 * AROUND));
        let tones = Tones::new(samples, cell, self.channel, (x0, y0), (nx, ny), self.outline);
        let radius = |x: f64, y: f64| self.radii.radius(tones.at(x - AROUND as f64, y - AROUND as f64));
        let dots = joined(self.radii.law, dots, &radius, true);
        let map = InkMap { tones, radii: self.radii, dots, w: nx * NODES + 3, h: ny * NODES + 3 };
        let in_cells = Affine::scale(1.0 / NODES as f64) * Affine::translate((-1.0, -1.0));
        let place = Affine::scale(cell) * Affine::translate((x0 as f64, y0 as f64)) * in_cells;
        let field = map.field((nx, ny));
        let mut ink = if self.colors { map.colored(&field, samples, cell) } else { map.plain(&field) };
        for (path, _) in &mut ink.shapes {
            *path = path.transformed(place);
        }
        ink
    }
}

/// The least radius of the waist a joining dot makes, as a share of the smallest dot's radius
/// there.
const NECK_ROUND: f64 = 0.55;
/// The radius, as a share of the smallest dot's, below which a waist or the tips of two dots
/// count as a pinch ([`pinch`]).
const PINCH: f64 = 1.0;
/// The half width, as a share of the smallest dot's radius, below which a hole is filled.
const HOLE: f64 = 0.5;
/// How far the field between two dots, at its lowest, is from the edge at most for a pinch
/// between them to be looked for.
const NECK_FAR: f64 = 1.5;
/// Pinches nearer than this, in cells, are one.
const SAME_NECK: f64 = 0.02;
/// How far past round by itself ([`pinch`]) a waist still gets part of a joining dot.
const FADE: f64 = 3.0;
/// The largest joining dot, as a share of the smallest dot's radius there.
const JOIN_MOST: f64 = 3.0;
/// How many times the pinches are looked for: a joining dot can leave a pinch of its own.
const BRIDGE_PASSES: usize = 3;

/// `dots` with the joining dots ([`bridges`]) for the field from the dots with the radius
/// `radius(x, y)`. The rows of cells are shared out over the cores when `parallel`.
fn joined(law: Law, dots: Scatter, radius: &(dyn Fn(f64, f64) -> f64 + Sync), parallel: bool) -> Scatter {
    let (mut dots, mut focus) = (dots, None);
    for d in &mut dots.dots {
        d.grow = law.grow(d.size);
    }
    for _ in 0..BRIDGE_PASSES {
        let more = bridges(law, &dots, radius, parallel, focus.as_deref());
        if more.is_empty() {
            break;
        }
        // A later pass looks only near the dots this one added.
        let mut cells = vec![false; dots.nx * dots.ny];
        for d in &more {
            let (i, j) = (d.x.max(0.0) as usize, d.y.max(0.0) as usize);
            for j in j.saturating_sub(3)..(j + 4).min(dots.ny) {
                for i in i.saturating_sub(3)..(i + 4).min(dots.nx) {
                    cells[j * dots.nx + i] = true;
                }
            }
        }
        dots = dots.with(more);
        focus = Some(cells);
    }
    dots
}

/// The dots that join the pairs of neighbors in `dots` whose outlines would pinch, and fill the
/// holes among three dots too small to stay round; with `focus`, only around the dots of the
/// cells it marks.
///
/// Where two dots meet, the outline goes from two round dots to one shape through a waist that
/// narrows to a point; just before, the two dots point at each other ([`pinch`]). A dot at the
/// saddle between them, reaching into both, joins them with a round waist instead.
fn bridges(law: Law, dots: &Scatter, radius: &(dyn Fn(f64, f64) -> f64 + Sync), parallel: bool, focus: Option<&[bool]>) -> Vec<Dot> {
    let value = |near: &[usize], x: f64, y: f64| law.at(dots, near, x, y, radius(x, y));
    // A dot at `p` about `wide` in radius, from the least round waist to three times the smallest
    // dot, `small`, whose bell adds a share `need` of a dot's.
    let joining = |p: Point, wide: f64, small: f64, need: f64| {
        let r = radius(p.x, p.y);
        // (Its size is a share of the radius of the tone at each place, so where the tone rises
        // steeply it grows with it: at most to the largest dot, [`Law::most`].)
        let wide = (wide.clamp(NECK_ROUND * small, JOIN_MOST * small) / r).min(law.most());
        (r > 0.0 && wide > 0.0 && need > 0.0).then(|| Dot {
            x: p.x,
            y: p.y,
            size: 0.5 + wide.ln() / law.vary,
            grow: wide,
            lift: need.min(1.0).ln(),
            bridge: true,
        })
    };
    let rows: Vec<usize> = (0..dots.ny).collect();
    let row = |&j: &usize| {
        let (mut out, mut near) = (vec![], vec![]);
        let at = |i: usize| dots.starts.get(j * dots.nx + i).copied().unwrap_or(0);
        // (A dot is in the cell its center is in, as [`Scatter::with`] places it.)
        let marked = |d: &Dot| focus.is_none_or(|f| f.get(j * dots.nx + (d.x.max(0.0) as usize).min(dots.nx.saturating_sub(1))) == Some(&true));
        for a in (at(0)..at(dots.nx)).filter(|&a| marked(&dots.dots[a])) {
            let d = dots.dots[a];
            // The dots within two cells. (Two dots farther apart have another between them, nearer
            // to each, so the waists and holes that need a joining dot are among nearer ones.)
            let within = |b: &usize| dots.dots.get(*b).is_some_and(|e| (e.x - d.x).hypot(e.y - d.y) < 2.0);
            let close: Vec<usize> = dots.around(d.x, d.y, 2).filter(|&b| b > a).filter(within).collect();
            for &b in &close {
                let e = dots.dots[b];
                let (mx, my) = ((d.x + e.x) / 2.0, (d.y + e.y) / 2.0);
                // (The largest radius between the two: on the edge of clipped art it falls to
                // none just outside, where one of the dots can be.)
                let r = radius(mx, my).max(radius(d.x, d.y)).max(radius(e.x, e.y));
                // Dots too far apart for their bells to meet.
                let apart = (d.x - e.x).hypot(d.y - e.y) - law.size(&d, r) - law.size(&e, r);
                if r <= 0.0 || apart > 4.0 * law.soft * r {
                    continue;
                }
                let steps = 8;
                let point = |t: f64| (d.x + (e.x - d.x) * t, d.y + (e.y - d.y) * t);
                // (Quick tests first. The other dots only raise the field, so between the two it
                // is at least as high as from these two alone; and it is at most as high as halfway.)
                let pair = [a, b];
                let lowest = (1..steps).map(|k| point(k as f64 / steps as f64)).map(|(x, y)| value(&pair, x, y)).fold(f64::INFINITY, f64::min);
                if lowest > NECK_FAR {
                    continue;
                }
                near.clear();
                near.extend(dots.around(mx, my, law.reach(r).ceil() as usize + 1));
                if value(&near, mx, my) < -NECK_FAR {
                    continue;
                }
                let along = |t: f64| {
                    let (x, y) = point(t);
                    value(&near, x, y)
                };
                // The lowest point between the two: none when the field only falls from one to
                // the other, or when it is too far from the edge to matter.
                let profile: Vec<f64> = (0..=steps).map(|k| along(k as f64 / steps as f64)).collect();
                let Some(k) = (1..steps).min_by(|&p, &q| profile[p].total_cmp(&profile[q])) else { continue };
                if profile[k] >= profile[0].min(profile[steps]) || !(-NECK_FAR..NECK_FAR).contains(&profile[k]) {
                    continue;
                }
                // The lowest point of the parabola through the lowest step and those around it: near
                // enough for Newton's steps to take over.
                let (a, b, c) = (profile[k - 1], profile[k], profile[k + 1]);
                let bend = a - 2.0 * b + c;
                let shift = if bend > 0.0 { ((a - c) / (2.0 * bend)).clamp(-1.0, 1.0) } else { 0.0 };
                let t = (k as f64 + shift) / steps as f64;
                let start = Point::new(d.x + (e.x - d.x) * t, d.y + (e.y - d.y) * t);
                let here = radius(start.x, start.y);
                let small = law.grow(0.0) * here.min(r);
                if small <= 0.0 {
                    continue;
                }
                // (With the radius at the start: the tone changes little over the steps.)
                let f = |p: Point| law.local(dots, &near, p, here);
                if let Some((p, need)) = pinch(&f, start, PINCH * small) {
                    // Reaching into both dots by a round waist.
                    let into = |q: &Dot| (q.x - p.x).hypot(q.y - p.y) - law.size(q, r);
                    out.extend(joining(p, into(&d).max(into(&e)) + NECK_ROUND * small, small, need));
                }
            }
            // A hole among three dots too small to stay round is filled.
            for (k, &b) in close.iter().enumerate() {
                for &c in &close[k + 1..] {
                    let (e, g) = (dots.dots[b], dots.dots[c]);
                    let (mx, my) = ((d.x + e.x + g.x) / 3.0, (d.y + e.y + g.y) / 3.0);
                    let r = radius(mx, my);
                    let far = |p: &Dot, q: &Dot| (p.x - q.x).hypot(p.y - q.y) - law.size(p, r) - law.size(q, r) > 4.0 * law.soft * r;
                    // (The three alone already ink the middle: the other dots only raise it.)
                    if r <= 0.0 || far(&d, &e) || far(&d, &g) || far(&e, &g) || value(&[a, b, c], mx, my) >= 0.0 {
                        continue;
                    }
                    near.clear();
                    near.extend(dots.around(mx, my, law.reach(r).ceil() as usize + 1));
                    if !(-NECK_FAR..0.0).contains(&value(&near, mx, my)) {
                        continue;
                    }
                    let small = law.grow(0.0) * r;
                    let f = |p: Point| law.local(dots, &near, p, r);
                    if let Some((p, long)) = speck_hole(&f, Point::new(mx, my), HOLE * small) {
                        out.extend(joining(p, long + NECK_ROUND * small, small, 1.0));
                    }
                }
            }
        }
        out
    };
    let found = if parallel { vectorcraft_trace::parallel_map(&rows, row) } else { rows.iter().map(row).collect() };
    // Two pairs of dots can lead to the same saddle; it is joined once. (The kept dots by the
    // square of side SAME_NECK they are in: one nearer is in the same square or one next to it.)
    let mut kept: BTreeMap<(i64, i64), Vec<Dot>> = BTreeMap::new();
    let mut out: Vec<Dot> = vec![];
    for b in found.into_iter().flatten() {
        let square = ((b.x / SAME_NECK).floor() as i64, (b.y / SAME_NECK).floor() as i64);
        let near = (-1..=1).flat_map(|j| (-1..=1).map(move |i| (square.0 + i, square.1 + j)));
        let seen = near.filter_map(|s| kept.get(&s)).flatten().any(|o| (o.x - b.x).hypot(o.y - b.y) < SAME_NECK);
        if !seen {
            kept.entry(square).or_default().push(b);
            out.push(b);
        }
    }
    out
}

/// A field's value at a point, its gradient and its second derivatives.
#[derive(Clone, Copy, Debug, Default)]
struct Local {
    value: f64,
    gx: f64,
    gy: f64,
    xx: f64,
    yy: f64,
    xy: f64,
}

/// The point nearest to `start` where the gradient of the field `f` is zero (by Newton's steps),
/// the field there and its least and greatest curvature; `None` when the steps lead more than half
/// a cell away.
fn settle(f: &dyn Fn(Point) -> Local, start: Point) -> Option<(Point, f64, f64, f64)> {
    // Newton's steps to where the gradient is zero.
    let mut p = start;
    for _ in 0..8 {
        let Local { gx, gy, xx, yy, xy, .. } = f(p);
        let det = xx * yy - xy * xy;
        if det.abs() < 1e-12 {
            return None;
        }
        let step = craft_geom::Vec2::new((yy * gx - xy * gy) / det, (xx * gy - xy * gx) / det);
        p -= step;
        if p.distance(start) > 0.5 {
            return None;
        }
        if step.hypot() < 1e-6 {
            break;
        }
    }
    let Local { value, xx, yy, xy, .. } = f(p);
    // The field's least and greatest curvature there.
    let (mean, spread) = ((xx + yy) / 2.0, (((xx - yy) / 2.0).powi(2) + xy * xy).sqrt());
    Some((p, value, mean - spread, mean + spread))
}

/// The saddle of `f` nearest to `start` when the outline of `f` > 0 turns tighter than `round`
/// there or is not far from it, and how much of a joining dot it needs: all where the two dots
/// meet or are about to, down to none where the waist is [`FADE`] times as round as it needs to
/// be.
///
/// Across the waist between two dots the field falls at a rate `across`, and along it the field
/// rises at a rate `along` (its second derivatives at the saddle). With the field `c` there, the
/// waist is round to `round` when `c` ≥ `round`² × `along`² / (2 × `across`), and the two dots
/// are round at their tips when −`c` ≥ `round`² × `across`² / (2 × `along`).
fn pinch(f: &dyn Fn(Point) -> Local, start: Point, round: f64) -> Option<(Point, f64)> {
    let (p, c, least, most) = settle(f, start)?;
    // Across the waist the field falls, along it the field rises.
    let (along, across) = (most, -least);
    if along <= 0.0 || across <= 0.0 {
        return None;
    }
    let (join, apart) = (round * round * along * along / (2.0 * across), round * round * across * across / (2.0 * along));
    // (A waist that is round by itself needs less help the rounder it is, and none at all from
    // [`FADE`] times `join`, so that a joining dot fades out as the tone rises.)
    (c < FADE * join && c > -apart).then_some((p, if c > 0.0 { 1.0 - c / (FADE * join) } else { 1.0 }))
}

/// The lowest point of `f` nearest to `start` when `f` < 0 there in a hole narrower than
/// 2 × `round`, and the hole's half length.
fn speck_hole(f: &dyn Fn(Point) -> Local, start: Point, round: f64) -> Option<(Point, f64)> {
    let (p, c, least, most) = settle(f, start)?;
    if least <= 0.0 || c >= 0.0 {
        return None;
    }
    // The hole is an ellipse with half axes √(2|c| / curvature).
    let (narrow, long) = ((-2.0 * c / most).sqrt(), (-2.0 * c / least).sqrt());
    (narrow < round).then_some((p, long))
}

/// A screen's ink as a field of `w` × `h` nodes, positive where there is ink: at each node, the
/// dots' field ([`Law::at`]) with the radius of the tone there. Node (1, 1) is the area's corner;
/// the nodes around the area close the outlines.
struct InkMap<'a> {
    tones: Tones,
    radii: &'a Radii,
    /// Positions from [`AROUND`] cells before the corner.
    dots: Scatter,
    w: usize,
    h: usize,
}

impl InkMap<'_> {
    fn field(&self, (nx, ny): (usize, usize)) -> Vec<f32> {
        let (w, h) = (self.w, self.h);
        let rows: Vec<usize> = (0..=ny).collect();
        let nodes: Vec<f32> = vectorcraft_trace::parallel_map(&rows, |&j| self.cells(j, nx, ny)).into_iter().flatten().collect();
        let inner = |i: usize, j: usize| nodes.get(j * (w - 2) + i).copied().unwrap_or(-1.0);
        (0..w * h)
            .map(|n| {
                let (i, j) = (n % w, n / w);
                // A node around the area is as light as its neighbor in it is dark.
                let v = inner(i.clamp(1, w - 2) - 1, j.clamp(1, h - 2) - 1);
                if i == 0 || j == 0 || i == w - 1 || j == h - 1 { -v.abs() } else { v }
            })
            .collect()
    }

    /// The field at the area's nodes in row `j` of `ny` cells, row by row: [`NODES`] rows of
    /// `nx` × [`NODES`] + 1 nodes, and after the last row of cells the area's last row of nodes.
    fn cells(&self, j: usize, nx: usize, ny: usize) -> Vec<f32> {
        let w = nx * NODES + 1;
        let rows = if j == ny { 1 } else { NODES };
        let mut out = vec![0.0f32; rows * w];
        let law = self.radii.law;
        let (mut near, mut around) = (vec![], vec![]);
        for i in 0..=nx {
            let columns = if i == nx { 1 } else { NODES };
            let place = |k: usize, l: usize| ((i * NODES + k) as f64 / NODES as f64, (j * NODES + l) as f64 / NODES as f64);
            let radii: Vec<f64> =
                (0..rows * columns).map(|n| place(n % columns, n / columns)).map(|(x, y)| self.radii.radius(self.tones.at(x, y))).collect();
            // (A node at full tone is ink: a dot is nearer to it than that dot's radius, and the
            // dots of the cells around give a field no higher than all of them do.)
            let full = |r: f64| r >= RADIUS_MOST;
            let reach = radii.iter().filter(|r| !full(**r)).fold(0.0f64, |most, &r| most.max(law.reach(r)));
            // The dots whose bells reach a node of this cell.
            let middle = |v: usize| (v + AROUND) as f64 + 0.5;
            near.clear();
            near.extend(self.dots.around(middle(i), middle(j), reach.ceil() as usize + 1));
            around.clear();
            around.extend(self.dots.around(middle(i), middle(j), 2));
            for (n, &radius) in radii.iter().enumerate() {
                let (k, l) = (n % columns, n / columns);
                let (x, y) = place(k, l);
                let dots = if full(radius) { &around } else { &near };
                out[l * w + i * NODES + k] = law.at(&self.dots, dots, x + AROUND as f64, y + AROUND as f64, radius) as f32;
            }
        }
        out
    }

    /// A dot's center in nodes; `None` outside the area.
    fn node(&self, d: &Dot) -> Option<Point> {
        let at = |v: f64| (v - AROUND as f64) * NODES as f64 + 1.0;
        let p = Point::new(at(d.x), at(d.y));
        (p.x >= 1.0 && p.y >= 1.0 && p.x < (self.w - 2) as f64 && p.y < (self.h - 2) as f64).then_some(p)
    }

    /// The dots too small for any node to see, by their index, as circles of their radius: those
    /// between four nodes that are light. A dot that small stands alone, since its bell is narrow.
    fn specks(&self, field: &[f32]) -> Vec<(usize, PathData)> {
        let mut out = vec![];
        for (n, d) in self.dots.dots.iter().enumerate().filter(|(_, d)| !d.bridge) {
            let Some(p) = self.node(d) else { continue };
            let at = p.y as usize * self.w + p.x as usize;
            if [at, at + 1, at + self.w, at + self.w + 1].iter().any(|k| field.get(*k).is_none_or(|v| *v > 0.0)) {
                continue;
            }
            let tone = self.tones.at((p.x - 1.0) / NODES as f64, (p.y - 1.0) / NODES as f64);
            let r = self.radii.law.size(d, self.radii.radius(tone)) * NODES as f64;
            if r > SPECK * NODES as f64 {
                out.push((n, shapes::ellipse(Rect::from_center_size(p, (2.0 * r, 2.0 * r)))));
            }
        }
        out
    }

    /// Each connected piece of ink's number, by node; 0 for light.
    fn pieces(&self, field: &[f32]) -> Vec<u32> {
        let mut piece = vec![0u32; field.len()];
        let (mut last, mut queue) = (0, VecDeque::new());
        for n in 0..field.len() {
            if field[n] <= 0.0 || piece[n] != 0 {
                continue;
            }
            last += 1;
            piece[n] = last;
            queue.push_back(n);
            while let Some(n) = queue.pop_front() {
                for k in next_to(n, (self.w, self.h)) {
                    if field[k] > 0.0 && piece[k] == 0 {
                        piece[k] = last;
                        queue.push_back(k);
                    }
                }
            }
        }
        piece
    }

    /// The ink in one color.
    fn plain(&self, field: &[f32]) -> Ink {
        let pieces = self.pieces(field);
        let mut shapes: BTreeMap<u32, BezPath> = BTreeMap::new();
        let mut count = 0;
        for o in Level::new(field, self.w, self.h).map(|l| l.outlines(TOLERANCE * NODES as f64)).unwrap_or_default() {
            count += usize::from(!o.hole);
            let piece = pieces.get(o.sample.1 * self.w + o.sample.0).copied().unwrap_or(0);
            shapes.entry(piece).or_default().extend(o.path);
        }
        let mut shapes: Vec<(PathData, [u8; 3])> = shapes.into_values().map(|p| (PathData::from_bezpath(&p), [0; 3])).collect();
        let specks = self.specks(field);
        count += specks.len();
        shapes.extend(specks.into_iter().map(|(_, path)| (path, [0; 3])));
        Ink { shapes, count }
    }

    /// The ink with each dot in the color of the art under it: a piece of ink whose dots have
    /// several colors is cut halfway between the dots of different colors.
    fn colored(&self, field: &[f32], samples: &Samples, cell: f64) -> Ink {
        let (w, h) = (self.w, self.h);
        let color: Vec<[u8; 3]> = self.dots.dots.iter().map(|d| self.tones.color(samples, cell, d.x - AROUND as f64, d.y - AROUND as f64)).collect();
        let pieces = self.pieces(field);
        // A node's place among the dots.
        let place = |i: usize, j: usize| {
            let at = |i: usize| (i as f64 - 1.0) / NODES as f64 + AROUND as f64;
            (at(i), at(j))
        };
        let away = |n: usize, (x, y): (f64, f64)| (self.dots.dots[n].x - x).powi(2) + (self.dots.dots[n].y - y).powi(2);
        let nearest = |p: (f64, f64), of: &dyn Fn(usize) -> bool| {
            // (A dot that joins two others takes no part: the colors are cut between the dots.)
            self.dots.around(p.0, p.1, 2).filter(|&n| !self.dots.dots[n].bridge && of(n)).map(|n| (away(n, p), n)).min_by(|a, b| a.0.total_cmp(&b.0))
        };
        // The color of the nearest dot by node, for the nodes in or next to ink.
        let mut colors = Vec::with_capacity(w * h);
        let mut candidates = ColorCandidates::new(w * h);
        for n in 0..w * h {
            let p = place(n % w, n / w);
            let closest = next_to(n, (w, h)).any(|k| field[k] > 0.0).then(|| nearest(p, &|_| true)).flatten();
            if let Some((distance, dot)) = closest {
                colors.push(Some(color[dot]));
                let dots = self.dots.around(p.0, p.1, 2).filter(|&k| !self.dots.dots[k].bridge).map(|k| (color[k], away(k, p)));
                candidates.push(dots, distance);
            } else {
                colors.push(None);
                candidates.push(std::iter::empty(), 0.0);
            }
        }
        let of_piece = piece_colors(&pieces, &candidates);
        let mut shapes: BTreeMap<([u8; 3], u32), BezPath> = BTreeMap::new();
        let mut count = 0;
        let mut add = |color: [u8; 3], o: vectorcraft_trace::LevelOutline| {
            let piece = pieces.get(o.sample.1 * w + o.sample.0).copied().unwrap_or(0);
            shapes.entry((color, piece)).or_default().extend(o.path);
        };
        let tolerance = TOLERANCE * NODES as f64;
        let Some(level) = Level::new(field, w, h) else { return Ink { shapes: vec![], count: 0 } };
        for o in level.outlines(tolerance) {
            // Dots that have run together count as one, whatever their colors.
            count += usize::from(!o.hole);
            let piece = pieces.get(o.sample.1 * w + o.sample.0).copied().unwrap_or(0);
            if let Some(Some(color)) = of_piece.get(&piece) {
                add(*color, o);
            }
        }
        let squares = color_outline_squares(&colors, &candidates, field, (w, h), |n| matches!(of_piece.get(&pieces[n]), Some(None)));
        for (c, squares) in squares {
            // How far node `i`, `j` is inside the area nearer to a dot of this color than to
            // another, in cells, and [`OVERLAP`].
            let cut = |i: usize, j: usize| {
                // Only the pieces of several colors have an outline here.
                if matches!(of_piece.get(&pieces[j * w + i]), Some(Some(_))) {
                    return -1.0;
                }
                if next_to(j * w + i, (w, h)).all(|n| colors[n] == Some(c)) {
                    return 1.0;
                }
                let p = place(i, j);
                match (nearest(p, &|n| color[n] == c), nearest(p, &|n| color[n] != c)) {
                    (Some((a, m)), Some((b, n))) => {
                        let (d, e) = (&self.dots.dots[m], &self.dots.dots[n]);
                        ((b - a) / (2.0 * (d.x - e.x).hypot(d.y - e.y).max(1e-6)) + OVERLAP) as f32
                    }
                    (Some(_), None) => 1.0,
                    _ => -1.0,
                }
            };
            for o in level.outlines_cut(&squares, &cut, tolerance) {
                add(c, o);
            }
        }
        let mut shapes: Vec<(PathData, [u8; 3])> = shapes.into_iter().map(|((c, _), p)| (PathData::from_bezpath(&p), c)).collect();
        let specks = self.specks(field);
        count += specks.len();
        shapes.extend(specks.into_iter().map(|(n, path)| (path, color[n])));
        Ink { shapes, count }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::color::Color;

    use super::super::tests::{dark_in, effect, flat_art, ramp};
    use super::super::{Halftone, Screening};
    use super::*;

    const ART: Rect = Rect { x0: 0.0, y0: 0.0, x1: 160.0, y1: 160.0 };

    /// Scattered screening in cells of 4 points, unclipped.
    fn screen(spread: f64, seed: u64) -> Halftone {
        Halftone::of(&effect(json!({"frequency": 18, "screening": "scattered", "spread": spread, "seed": seed, "clip": false}))).unwrap()
    }

    /// The ink and the dot count of art of one `tone` over [`ART`] and past it.
    fn flat(h: &Halftone, tone: f64) -> (PathData, usize) {
        let s = flat_art(ART, tone, h, |_| true);
        let (mut layers, count) = h.layers(&s, ART, None);
        (layers.pop().map(|l| l.0).unwrap_or_default(), count)
    }

    /// How round the outlines of `ink` are, those well inside [`ART`], against a dot of radius
    /// `dot` (points): the sharpest turn along them times `dot`, so 2 is a turn as tight as half
    /// that radius; how many places turn tighter than that; and the area of the smallest piece of
    /// ink over the dot's; and where the sharpest turn is. The outlines are followed in steps of
    /// about a hundredth of a `cell`, so a corner shows as a turn in one step.
    fn roundness(ink: &PathData, cell: f64, dot: f64) -> (f64, usize, f64, Point) {
        use craft_geom::kurbo::PathEl;
        let inner = ART.inset(-2.0 * cell);
        let step = cell / 100.0;
        let (mut sharpest, mut tight, mut least, mut at) = (0.0f64, 0, f64::INFINITY, Point::ZERO);
        let mut outlines: Vec<Vec<Point>> = vec![];
        craft_geom::kurbo::flatten(ink.to_bezpath().elements().iter().copied(), cell * 1e-5, |el| match el {
            PathEl::MoveTo(p) => outlines.push(vec![p]),
            PathEl::LineTo(p) => outlines.last_mut().into_iter().for_each(|o| o.push(p)),
            _ => {}
        });
        let area = |o: &[Point]| o.iter().zip(o.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>() / 2.0;
        // Pieces of ink wind the way the largest outline does; holes the other way.
        let way = outlines.iter().map(|o| area(o)).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(1.0).signum();
        for o in outlines.iter().filter(|o| o.len() > 2 && o.iter().all(|p| inner.contains(*p))) {
            if area(o).signum() == way {
                least = least.min(area(o).abs());
            }
            // Even steps around the closed outline, about `step` long, then the turn at each.
            let sides: Vec<(Point, Point)> = o.iter().copied().zip(o.iter().copied().cycle().skip(1)).collect();
            let length: f64 = sides.iter().map(|(a, b)| a.distance(*b)).sum();
            let n = ((length / step).round() as usize).max(3);
            let step = length / n as f64;
            let mut even = Vec::with_capacity(n);
            let (mut side, mut before) = (0, 0.0);
            for k in 0..n {
                let at = k as f64 * step;
                while side + 1 < sides.len() && before + sides[side].0.distance(sides[side].1) < at {
                    before += sides[side].0.distance(sides[side].1);
                    side += 1;
                }
                let (a, b) = sides[side];
                even.push(a.lerp(b, ((at - before) / a.distance(b).max(1e-12)).clamp(0.0, 1.0)));
            }
            let mut was = false;
            for k in 0..n {
                let (a, b, c) = (even[(k + n - 1) % n], even[k], even[(k + 1) % n]);
                let turn = (b - a).cross(c - b).atan2((b - a).dot(c - b)).abs() / step * dot;
                tight += usize::from(turn > 2.0 && !was);
                was = turn > 2.0;
                if turn > sharpest {
                    (sharpest, at) = (turn, b);
                }
            }
        }
        (sharpest, tight, least / (std::f64::consts::PI * dot * dot), at)
    }

    #[test]
    fn scattered_batches_follow_padded_candidate_memory() {
        let small = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(batch_size(small, 1.0), 4, "small screens retain full concurrency");
        let large = Rect::new(0.0, 0.0, 300.0, 300.0);
        assert!(batch_size(large, 1.0) < batch_size(small, 1.0));
        for length in [10_000.0, 10_001.0] {
            let thin = Rect::new(0.0, 0.0, length, 1.0);
            assert_eq!(batch_size(thin, 1.0), 1, "large candidate scratch runs alone");
            assert_eq!(batch_size(Rect::new(-1.0, -length, 0.0, 0.0), 1.0), batch_size(thin, 1.0));
        }
        assert_eq!(batch_size(Rect::new(0.0, 0.0, 1e12, 1.0), 1.0), 1, "oversized scratch never starts extra screens");
    }

    /// At the spreads [`RADII`] holds and at one between them.
    #[test]
    fn coverage_follows_the_tone_at_every_spread() {
        for spread in [0.0, 35.0, 50.0, 100.0] {
            for tone in [0.03, 0.2, 0.5, 0.8, 0.95] {
                let (ink, _) = flat(&screen(spread, 3), tone);
                let coverage = dark_in(&ink, ART) / ART.area();
                assert!((coverage - tone).abs() < 0.025, "spread {spread}: {coverage} for {tone}");
            }
        }
    }

    /// At full spread the outlines of a light and a middle tint are soft: places that turn tighter
    /// than half the smallest dot's radius are rare (fewer than 1 in 100 pieces of ink in the
    /// light tint, 15 in 100 in the middle one), and no piece of ink is smaller than that dot.
    #[test]
    fn full_spread_outlines_turn_round_and_leave_no_specks() {
        let (h, radii) = (screen(100.0, 3), Radii::of(1.0));
        for (tone, share) in [(0.15, 0.01), (0.5, 0.15)] {
            let (ink, pieces) = flat(&h, tone);
            let dot = radii.law.grow(0.0) * radii.radius(tone) * h.cell();
            let (turn, tight, least, at) = roundness(&ink, h.cell(), dot);
            assert!(pieces > 100, "{tone}: {pieces} pieces");
            assert!((tight as f64) < share * pieces as f64, "{tone}: {tight} tight turns in {pieces} pieces, the sharpest {turn} at {at:?}");
            assert!(least > 0.8, "{tone}: a piece {least} of a dot");
        }
    }

    /// `f` with its slopes by central differences.
    fn numeric(f: impl Fn(Point) -> f64) -> impl Fn(Point) -> Local {
        move |p: Point| {
            let h = 1e-3;
            let (c, xp, xm, yp, ym) = (f(p), f(p + (h, 0.0)), f(p - (h, 0.0)), f(p + (0.0, h)), f(p - (0.0, h)));
            let xy = (f(p + (h, h)) - f(p + (h, -h)) - f(p + (-h, h)) + f(p - (h, h))) / (4.0 * h * h);
            let (gx, gy) = ((xp - xm) / (2.0 * h), (yp - ym) / (2.0 * h));
            Local { value: c, gx, gy, xx: (xp + xm - 2.0 * c) / (h * h), yy: (yp + ym - 2.0 * c) / (h * h), xy }
        }
    }

    /// The field's slopes in one pass are those of the field itself, between dots of different
    /// sizes and where the field is light.
    #[test]
    fn the_field_slopes_match_the_field() {
        let law = Law::of(0.7);
        // Three dots in one cell, near enough that no bell is left out at the points below.
        let dot = |x: f64, y: f64, size: f64| Dot { x, y, size, grow: law.grow(size), lift: 0.0, bridge: false };
        let mut dots = Scatter { nx: 1, ny: 1, dots: vec![dot(0.2, 0.3, 0.1), dot(0.7, 0.4, 0.9), dot(0.4, 0.8, 0.5)], starts: vec![0, 3] };
        // (One that adds half a bell, as a joining dot can.)
        dots.dots[2].lift = 0.5f64.ln();
        let near = [0, 1, 2];
        let slopes = numeric(|p| law.at(&dots, &near, p.x, p.y, 0.3));
        for p in [Point::new(0.45, 0.35), Point::new(0.3, 0.6), Point::new(0.9, 0.9)] {
            let (a, b) = (law.local(&dots, &near, p, 0.3), slopes(p));
            let pairs = [(a.value, b.value), (a.gx, b.gx), (a.gy, b.gy), (a.xx, b.xx), (a.yy, b.yy), (a.xy, b.xy)];
            for (x, y) in pairs {
                assert!((x - y).abs() < 1e-3 * (1.0 + y.abs()), "{p:?}: {a:?} against {b:?}");
            }
        }
    }

    /// Two dots that meet in a point are a pinch, from either side of meeting; two well apart or
    /// one inside the other are not.
    #[test]
    fn two_dots_meeting_in_a_point_pinch() {
        // Two bells, each 1 at a radius of 1 from its center, `d` apart: the waist closes at
        // d = 2√(1 + ln 2), about 2.60.
        let pair = |d: f64| numeric(move |p: Point| ((1.0 - p.x.powi(2) - p.y.powi(2)).exp() + (1.0 - (p.x - d).powi(2) - p.y.powi(2)).exp()).ln());
        for (d, pinched) in [(2.6, true), (2.65, true), (2.4, true), (3.0, false), (1.0, false)] {
            let at = pinch(&pair(d), Point::new(d / 2.0 + 0.05, 0.1), 0.5);
            assert_eq!(at.is_some(), pinched, "{d}: {at:?}");
            if let Some((p, need)) = at {
                assert!(p.distance(Point::new(d / 2.0, 0.0)) < 1e-4 && need > 0.0 && need <= 1.0, "{d}: {p:?} {need}");
            }
        }
    }

    /// As the tone rises, the neck between two dots does not snap thinner: the dot that joins them
    /// fades away as the waist gets round by itself, and does not vanish at once.
    #[test]
    fn a_neck_does_not_snap_thinner_as_the_tone_rises() {
        let law = Law::of(0.0);
        let dot = |x: f64| Dot { x, y: 1.5, size: 0.5, grow: law.grow(0.5), lift: 0.0, bridge: false };
        // Two dots of the same size in cells (1, 1) and (2, 1) of 4 × 3, the least distance apart.
        let mut starts = vec![0; 6];
        starts.push(1);
        starts.extend([2; 6]);
        let pair = Scatter { nx: 4, ny: 3, dots: vec![dot(2.0 - NEAREST / 2.0), dot(2.0 + NEAREST / 2.0)], starts };
        let (mut last, mut joined_at) = (0, None);
        for k in 0..80 {
            let r = 0.25 + 0.0025 * f64::from(k);
            let dots = joined(law, pair.clone(), &|_, _| r, false);
            let all: Vec<usize> = (0..dots.dots.len()).collect();
            // The width of the neck across the middle, in steps of a thousandth of a cell.
            let width = (0..1000).filter(|n| law.at(&dots, &all, 2.0, 1.0 + f64::from(*n) / 1000.0, r) > 0.0).count();
            // (A step narrows it by less than 4 hundredths of a cell, where a joining dot that
            // vanished at once would take a quarter of a cell off it.)
            assert!(width + 40 >= last, "radius {r}: the neck narrows from {last} to {width}");
            if dots.dots.len() > 2 && joined_at.is_none() {
                joined_at = Some(r);
            }
            last = width;
        }
        assert!(joined_at.is_some(), "no joining dot at any radius");
    }

    /// A hole narrower than the round is filled, from its lowest point; a wide hole and a low
    /// that is ink are not.
    #[test]
    fn a_hole_narrower_than_the_round_is_filled() {
        let bowl = |c: f64| numeric(move |p: Point| (p.x - 0.3).powi(2) + 4.0 * (p.y + 0.2).powi(2) + c);
        let (p, long) = speck_hole(&bowl(-0.01), Point::new(0.0, 0.0), 0.5).unwrap();
        assert!(p.distance(Point::new(0.3, -0.2)) < 1e-4 && (long - 0.1).abs() < 1e-3, "{p:?} {long}");
        assert!(speck_hole(&bowl(-2.0), Point::ZERO, 0.5).is_none());
        assert!(speck_hole(&bowl(0.01), Point::ZERO, 0.5).is_none());
    }

    /// The radii of [`RADII`]'s row for `spread`: for each tone, the dot radius at which that share
    /// of a reference area is ink, with every dot of that radius and the joining dots they need.
    pub(super) fn measure(spread: f64) -> Vec<f64> {
        let law = Law::of(spread);
        // Scatters of their own, the same for every seed, so the seed moves the dots and not the
        // radii.
        let side = REFERENCE + 2 * AROUND;
        let scatters: Vec<Scatter> = (0..SAMPLES).map(|k| scatter(0, usize::from(u16::MAX) - k, (0, 0), (side, side))).collect();
        let step = (RADIUS_MOST / RADIUS_LEAST).ln() / (RADIUS_STEPS - 1) as f64;
        let steps: Vec<f64> = (0..RADIUS_STEPS).map(|k| RADIUS_LEAST * (step * k as f64).exp()).collect();
        // The share of the area in ink at each radius, over all the scatters. The field rises with
        // the radius, so the share does too; the running maximum keeps it from dipping on a
        // rounding.
        let shares = vectorcraft_trace::parallel_map(&steps, |&r| {
            let share = |dots: &Scatter| {
                let field = law.nodes(&joined(law, dots.clone(), &|_, _| r, false), r, AROUND, (REFERENCE, REFERENCE));
                field.iter().filter(|v| **v > 0.0).count() as f64 / field.len().max(1) as f64
            };
            scatters.iter().map(share).sum::<f64>() / SAMPLES as f64
        });
        let mut most = 0.0f64;
        let shares: Vec<f64> = shares
            .into_iter()
            .map(|share| {
                most = most.max(share);
                most
            })
            .collect();
        // The radius of each tone, between the steps around its share.
        (0..=TONE_STEPS)
            .map(|k| {
                let t = k as f64 / TONE_STEPS as f64;
                let above = shares.iter().position(|s| *s >= t).unwrap_or(RADIUS_STEPS - 1);
                let below = above.saturating_sub(1);
                let (a, b) = (shares[below], shares[above]);
                let u = if b > a { ((t - a) / (b - a)).clamp(0.0, 1.0) } else { 1.0 };
                (steps[below].ln() + (steps[above].ln() - steps[below].ln()) * u).exp()
            })
            .collect()
    }

    /// Prints [`RADII`] as [`measure`] makes it, to paste over the table.
    #[test]
    #[ignore = "prints the table of radii, about a minute's work: cargo test -p vectorcraft-effects --release radii_table -- --ignored --nocapture"]
    fn radii_table() {
        let rows: Vec<String> = (0..SPREADS)
            .map(|k| {
                let radii = measure(k as f64 / (SPREADS - 1) as f64);
                let line: Vec<String> = radii.iter().map(|r| format!("{r:.5}")).collect();
                let lines: Vec<String> = line.chunks(13).map(|c| format!("        {},", c.join(", "))).collect();
                format!("    [\n{}\n    ],", lines.join("\n"))
            })
            .collect();
        println!("{}", rows.join("\n"));
    }

    /// Along a ramp too the ink follows the tone, a long strip at a time.
    #[test]
    fn coverage_rises_along_a_ramp() {
        let h = screen(50.0, 0);
        let (s, b) = ramp(640.0, 0.0, 1.0);
        let ink = &h.layers(&s, b, None).0[0].0;
        for k in 0..4 {
            let strip = Rect::new(f64::from(k) * 160.0, 0.0, f64::from(k + 1) * 160.0, 24.0).intersect(b);
            let (coverage, tone) = (dark_in(ink, strip) / strip.area(), strip.center().x / 640.0);
            assert!((coverage - tone).abs() < 0.07, "{coverage} for {tone}");
        }
    }

    #[test]
    fn white_gets_no_ink_and_black_is_solid() {
        let h = screen(50.0, 0);
        assert_eq!(flat(&h, 0.0).1, 0);
        let solid = flat(&h, 1.0).0;
        assert!((dark_in(&solid, ART) - ART.area()).abs() < 1e-6 * ART.area());
        let inside = |s: &&craft_geom::SubPath| s.anchors.iter().any(|a| ART.contains(a.p));
        assert_eq!(solid.subpaths.iter().filter(inside).count(), 0, "no outline inside the art");
        let negative = Halftone { invert: true, ..h };
        assert_eq!(dark_in(&flat(&negative, 1.0).0, ART), 0.0);
        assert!((dark_in(&flat(&negative, 0.2).0, ART) / ART.area() - 0.8).abs() < 0.025);
    }

    /// The dots' centers keep their distance, number about one per cell, and have no period of a
    /// cell along the axes or the diagonal: a grid's waves would add up over the dots.
    #[test]
    fn dots_are_scattered_without_a_grid() {
        let dots = scatter(7, 0, (-20, 5), (40, 40));
        let n = dots.dots.len() as f64;
        assert!((n / 1600.0 - 1.0).abs() < 0.06, "{n} dots in 1600 cells");
        for (i, a) in dots.dots.iter().enumerate() {
            assert!(dots.dots[i + 1..].iter().all(|b| (a.x - b.x).hypot(a.y - b.y) >= NEAREST));
        }
        for wave in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let (re, im) = dots.dots.iter().fold((0.0, 0.0), |(re, im), d| {
                let t = std::f64::consts::TAU * (wave.0 * d.x + wave.1 * d.y);
                (re + t.cos(), im + t.sin())
            });
            let power = (re * re + im * im) / n;
            assert!(power < 10.0, "{wave:?}: {power} of {n} for a grid");
        }
    }

    /// The dots are the same whichever cells are asked for.
    #[test]
    fn dots_do_not_depend_on_the_area_asked_for() {
        let all = scatter(7, 2, (0, 0), (30, 30));
        let part = scatter(7, 2, (11, 4), (6, 9));
        for (i, j) in (0..54).map(|n| (n % 6, n / 6)) {
            let of = |s: &Scatter, i: usize, j: usize, (dx, dy): (f64, f64)| -> Vec<(i64, i64)> {
                let cell = j * s.nx + i;
                let round = |v: f64| (v * 1e6).round() as i64;
                s.dots[s.starts[cell]..s.starts[cell + 1]].iter().map(|d| (round(d.x + dx), round(d.y + dy))).collect()
            };
            assert_eq!(of(&part, i, j, (11.0, 4.0)), of(&all, i + 11, j + 4, (0.0, 0.0)), "cell {i}, {j}");
        }
    }

    /// Dots run together as the tone rises, sooner the larger the spread.
    #[test]
    fn dots_join_as_the_tone_and_the_spread_rise() {
        let dots = |spread: f64, tone: f64| flat(&screen(spread, 0), tone).1;
        let light = dots(50.0, 0.15);
        assert!(light > 1200, "{light} separate dots in about 1700 cells");
        assert!(dots(50.0, 0.65) < light / 4, "{}", dots(50.0, 0.65));
        let (apart, joined, heavy) = (dots(0.0, 0.3), dots(50.0, 0.3), dots(100.0, 0.3));
        assert!(heavy < joined && joined < apart && 5 * heavy < 4 * apart, "{apart}, {joined}, {heavy}");
    }

    /// A dot that stands alone has four anchors, and joined dots have about as many each.
    #[test]
    fn outlines_have_few_anchors() {
        let (light, dots) = flat(&screen(0.0, 0), 0.2);
        let anchors = |p: &PathData| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>() as f64;
        assert!(anchors(&light) / (dots as f64) < 4.3, "{} anchors for {dots} dots", anchors(&light));
        let (dark, _) = flat(&screen(50.0, 0), 0.6);
        let cells = ART.area() / 16.0;
        assert!(anchors(&dark) / cells < 8.0, "{} anchors in {cells} cells", anchors(&dark));
    }

    #[test]
    fn settings_repeat_and_the_seed_and_the_ink_move_the_dots() {
        let h = screen(50.0, 4);
        let first = flat(&h, 0.4).0;
        assert_eq!(flat(&h, 0.4).0, first);
        assert_ne!(flat(&screen(50.0, 5), 0.4).0, first);
        // Equal cyan, magenta, yellow and black: four scatters of their own.
        let cmyk = Halftone { mono: false, ..h };
        let (region, scale) = cmyk.plan(ART).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let s = Samples::new([90u8; 4].repeat(w * hh), (w, hh), region, scale, false, false).unwrap();
        let (layers, _) = cmyk.layers(&s, ART, None);
        assert_eq!(layers.len(), 4);
        for (i, a) in layers.iter().enumerate() {
            for b in &layers[i + 1..] {
                // Unrelated screens share the product of their coverages.
                let both = super::super::tests::dark_within(&a.0, &b.0) / region.area();
                assert!((both - (90.0f64 / 255.0).powi(2)).abs() < 0.04, "{:?} over {:?}: {both}", a.1, b.1);
            }
        }
    }

    /// Large scattered art keeps all four inks in paint order and counts dots from every batch.
    #[test]
    fn large_cmyk_art_keeps_all_four_scattered_screens() {
        let cmyk = Halftone { frequency: 288.0, mono: false, ..screen(0.0, 4) };
        let bounds = Rect::new(0.0, 0.0, 60.01, 60.01);
        assert!(batch_size(bounds, cmyk.cell()) < cmyk.screens().len(), "the four inks must span multiple batches");
        let (region, scale) = cmyk.plan(bounds).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let s = Samples::new([90u8; 4].repeat(w * hh), (w, hh), region, scale, false, false).unwrap();
        let (layers, count) = cmyk.layers(&s, bounds, None);
        let inks: Vec<_> = layers.iter().map(|l| l.1).collect();
        assert_eq!(
            inks,
            vec![Color::cmyk(0.0, 0.0, 1.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)]
        );
        assert!(layers.iter().all(|l| !l.0.is_empty()));
        let counts = [2, 1, 0, 3].map(|channel| {
            Screen { cell: cmyk.cell(), channel, radii: &Radii::of(0.0), seed: 4, outline: None, colors: false }.ink(&s, bounds).count
        });
        assert!(counts.iter().all(|&count| count > 0));
        assert_eq!(count, counts.iter().sum::<usize>());
    }

    #[test]
    fn ink_stays_within_two_cells_of_the_bounds() {
        for invert in [false, true] {
            let h = Halftone { invert, ..screen(100.0, 0) };
            for b in [Rect::new(3.1, 2.2, 39.9, 41.7), Rect::new(0.0, 0.0, 40.0, 40.0)] {
                let s = flat_art(b, 0.5, &h, |p| b.contains(p));
                let ink = h.layers(&s, b, None).0[0].0.control_bounds().unwrap();
                assert!(b.inflate(8.0, 8.0).contains_rect(ink), "{ink:?} around {b:?}");
            }
        }
    }

    /// Clipped to the art, the ink on its edge is as dark as where the art runs on past it.
    #[test]
    fn clipped_art_keeps_its_tone_to_the_edge() {
        // (Dots that stay small, whose ink is spread evenly enough to measure in a band a cell
        // wide.)
        let h = Halftone { clip: true, ..screen(0.0, 0) };
        let s = flat_art(ART, 0.6, &h, |p| ART.contains(p));
        let outline = (shapes::rectangle(ART).to_bezpath(), FillRule::NonZero);
        let ink = &h.layers(&s, ART, Some(&outline)).0[0].0;
        let inner = ART.inset(-4.0);
        let band = |ink: &PathData| (dark_in(ink, ART) - dark_in(ink, inner)) / (ART.area() - inner.area());
        // The same dots, from art that does not end at the band.
        let past = flat_art(ART, 0.6, &h, |_| true);
        let unclipped = &Halftone { clip: false, ..h.clone() }.layers(&past, ART, None).0[0].0;
        let (edge, inside) = (band(ink), band(unclipped));
        assert!(edge > 0.4 && (edge - inside).abs() < 0.04, "{edge} on the edge against {inside}");
        let bounds = ink.bounds().unwrap();
        assert!(ART.inflate(1e-3, 1e-3).contains_rect(bounds), "{bounds:?}");
        // The default spread keeps the edge near the requested tone in this smaller area.
        let h = Halftone { clip: true, ..screen(50.0, 0) };
        let s = flat_art(ART, 0.6, &h, |p| ART.contains(p));
        let ink = &h.layers(&s, ART, Some(&outline)).0[0].0;
        let edge = band(ink);
        assert!((edge - 0.6).abs() < 0.07, "{edge} on the edge at the default spread");
    }

    /// Inside one color's ink a square holds no outline of that color; on a seam with another
    /// color or on the ink's edge it may.
    #[test]
    fn color_outline_squares_skip_interiors_and_keep_seams_and_ink_edges() {
        let c = [204, 0, 0];
        let mut colors = [Some(c); 16];
        let mut field = [1.0; 16];
        assert!(!may_hold_outline(&colors, &field, (4, 4), (1, 1), c));
        colors[0] = Some([0, 34, 255]);
        assert!(may_hold_outline(&colors, &field, (4, 4), (1, 1), c));
        colors[0] = Some(c);
        field[5] = 0.0;
        assert!(may_hold_outline(&colors, &field, (4, 4), (1, 1), c));
    }

    /// With the art's colors, joined dots over two colors are cut between the dots: both colors
    /// stay on their side, and together they are the ink of one color.
    #[test]
    fn dots_from_the_art_are_cut_where_its_colors_meet() {
        let h = Halftone { from_art: true, ..screen(50.0, 0) };
        let (region, scale) = h.plan(ART).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        // Red and blue of about the same lightness, meeting at x = 80.
        let red_side = |n: usize| region.x0 + (n % w) as f64 / scale < 80.0;
        let px: Vec<u8> = (0..w * hh).flat_map(|n| if red_side(n) { [204, 0, 0, 255] } else { [0, 34, 255, 255] }).collect();
        let s = Samples::new(px, (w, hh), region, scale, true, false).unwrap();
        let (layers, dots) = h.layers(&s, ART, None);
        let (one, one_dots) = Halftone { from_art: false, ..h.clone() }.layers(&s, ART, None);
        assert_eq!(dots, one_dots, "joined dots count as one whatever their colors");
        let one = &one[0].0;
        let of = |c: Color| layers.iter().find(|l| l.1 == c).map(|l| &l.0).unwrap();
        let (red, blue) = (of(Color::rgb(0.8, 0.0, 0.0)), of(Color::rgb(0.0, 2.0 / 15.0, 1.0)));
        let cell = h.cell();
        let (left, right) = (Rect::new(0.0, 0.0, 80.0 - 2.0 * cell, 160.0), Rect::new(80.0 + 2.0 * cell, 0.0, 160.0, 160.0));
        assert!(dark_in(red, right) < 1e-6 && dark_in(blue, left) < 1e-6);
        assert!((dark_in(red, left) - dark_in(one, left)).abs() < 0.01 * left.area(), "{} against {}", dark_in(red, left), dark_in(one, left));
        let all: f64 = layers.iter().map(|l| dark_in(&l.0, ART)).sum();
        assert!((all / dark_in(one, ART) - 1.0).abs() < 0.01, "{all} against {}", dark_in(one, ART));
    }

    #[test]
    fn art_too_far_from_the_origin_to_place_dots_in_is_refused() {
        let far = Rect::new(1e13, 0.0, 1e13 + 40.0, 40.0);
        assert!(screen(50.0, 0).plan(far).is_none());
        assert!(Halftone { screening: Screening::Am, ..screen(50.0, 0) }.plan(far).is_some());
    }

    #[test]
    fn color_candidate_storage_stays_compact_for_dark_art() {
        let nodes = 4096;
        for dots in [vec![], vec![([2, 3, 4], 0.0)], vec![([2, 3, 4], 0.0), ([4, 3, 2], 0.001), ([2, 3, 4], 0.0)]] {
            let mut candidates = ColorCandidates::new(nodes);
            for _ in 0..nodes {
                candidates.push(dots.iter().copied(), 0.0);
            }
            for n in 0..nodes {
                assert_eq!(candidates.at(n).len(), dots.len().min(2));
            }
            let bytes = candidates.starts.capacity() * std::mem::size_of::<usize>() + candidates.colors.capacity() * std::mem::size_of::<[u8; 3]>();
            assert!(bytes < nodes * std::mem::size_of::<Vec<[u8; 3]>>(), "{bytes} bytes for {nodes} nodes");
        }
    }

    #[test]
    fn an_overlapping_color_without_nearest_labels_keeps_its_closed_outline() {
        use craft_geom::kurbo::Shape;
        let red = [204, 0, 0];
        let blue = [0, 34, 255];
        let other = [(-0.08, 0.0), (0.08, 0.0), (0.0, -0.08), (0.0, 0.08)];
        let at = |i: usize| (i as f64 - 1.5) / NODES as f64;
        let distances = |i: usize, j: usize| {
            let (x, y) = (at(i), at(j));
            let mut dots = vec![(red, x * x + y * y)];
            dots.extend(other.map(|(a, b)| (blue, (x - a).powi(2) + (y - b).powi(2))));
            dots
        };
        let mut candidates = ColorCandidates::new(16);
        for n in 0..16 {
            let dots = distances(n % 4, n / 4);
            let nearest = dots.iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            assert_eq!(nearest.0, blue, "no node has a red nearest-dot label");
            candidates.push(dots.iter().copied(), nearest.1);
        }
        let field = [1.0; 16];
        let pieces = [1; 16];
        let of_piece = piece_colors(&pieces, &candidates);
        assert_eq!(of_piece.get(&1), Some(&None), "the second color prevents the single-color shortcut");
        let mut one = ColorCandidates::new(1);
        one.push([(blue, 0.0)], 0.0);
        assert_eq!(piece_colors(&[1], &one).get(&1), Some(&Some(blue)));
        assert!(piece_colors(&[0], &one).is_empty());
        let by_color = color_outline_squares(&[Some(blue); 16], &candidates, &field, (4, 4), |n| of_piece.get(&pieces[n]) == Some(&None));
        let squares = by_color.get(&red).cloned().unwrap_or_default();
        let cut = |i: usize, j: usize| {
            let dots = distances(i, j);
            let nearest_other = dots.iter().skip(1).map(|d| d.1).min_by(f64::total_cmp).unwrap();
            ((nearest_other - dots[0].1) / (2.0 * 0.08) + OVERLAP) as f32
        };
        let level = Level::new(&field, 4, 4).unwrap();
        let selected = level.outlines_cut(&squares, &cut, 0.01);
        let all: Vec<_> = (0..9).map(|n| (n % 3, n / 3)).collect();
        assert_eq!(selected.len(), 1);
        assert!(selected[0].path.area().abs() > 0.0);
        assert_eq!(selected, level.outlines_cut(&all, &cut, 0.01));
        let mut separated = ColorCandidates::new(2);
        separated.push([(red, 0.0), (blue, 1.0)], 0.0);
        separated.push([], 0.0);
        assert_eq!(separated.at(0), &[red]);
        assert!(separated.at(1).is_empty());
        assert!(color_outline_squares(&[Some(blue); 16], &candidates, &field, (4, 4), |_| false).is_empty());
        assert!(color_outline_squares(&[Some(blue); 16], &candidates, &[-1.0; 16], (4, 4), |_| true).is_empty());
    }

    #[test]
    fn scattered_plan_counts_padded_cells_on_long_thin_art() {
        let h = Halftone { frequency: 35.0, ..screen(50.0, 0) };
        for b in [Rect::new(0.0, 0.0, 1.0, 1000.0), Rect::new(-1000.0, -1.0, 0.0, 0.0)] {
            assert!(h.plan(b).is_some(), "{b:?}");
            assert!(Halftone { screening: Screening::Am, ..h.clone() }.plan(b).is_none());
        }
        let unit = Halftone { frequency: 72.0, ..h.clone() };
        assert!(unit.plan(Rect::new(0.0, 0.0, 300.0, 300.0)).is_some());
        assert!(
            unit.plan(Rect::new(0.0, 0.0, 2.0 * f64::from(u32::MAX), 1.0)).is_none(),
            "counts wider than usize on 32-bit targets still exceed the limit"
        );
        assert!(unit.plan(Rect::new(0.0, 0.0, 310.0, 310.0)).is_none(), "padding counts toward the limit");
        assert!(h.plan(Rect::new(0.0, 0.0, 1000.0, 1000.0)).is_none());
        assert!(h.plan(Rect::new(0.0, 0.0, 0.0, 1000.0)).is_none());
        assert!(h.plan(Rect::new(0.0, 0.0, f64::INFINITY, 1000.0)).is_none());
    }

    #[test]
    fn scattered_settings_are_read_and_brought_into_range() {
        let of = |p: serde_json::Value| Halftone::of(&effect(p)).unwrap().screening;
        assert_eq!(of(json!({"screening": "Scattered"})), Screening::Scattered { spread: 0.5, seed: 0 });
        assert_eq!(of(json!({"screening": "scattered", "spread": 180, "seed": -3})), Screening::Scattered { spread: 1.0, seed: 0 });
        assert_eq!(of(json!({"screening": "scattered", "spread": -1, "seed": 1e300})), Screening::Scattered { spread: 0.0, seed: 999_999 });
    }
}
