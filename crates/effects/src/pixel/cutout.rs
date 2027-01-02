//! Effect › Artistic › Cutout: the object as flat sheets of cut paper, traced by `craft-cutout`.
//!
//! The object is traced on a copy with one pixel per point, and the shapes are filled at the
//! raster's own size. Their edges are sharp, and the least area of a piece and the detail of its
//! outline are the same at any zoom or Document Raster Effects resolution. Parts of the object that
//! do not touch are traced apart, so none takes colour from another.

use super::PixelSpace;
use super::patches::FAINT;
use super::pixelate::Place;
use super::texture::premultiply;
use craft_cutout::{Rect, Settings, trace_covered};
use craft_geom::Point;
use std::collections::VecDeque;
use std::ops::Range;

/// The most pixels the traced copy has. That of a larger object has pixels wider than a point.
const MOST_CELLS: f64 = 2_097_152.0;

/// How many sizes of its pixels are tried, each a quarter wider than the last: enough for a raster whose
/// pixels are 10^19 points wide.
const COARSENINGS: usize = 200;

/// How many pixels are filled at a time.
const FILLED_AT_ONCE: usize = 1 << 20;

/// A part of fewer pixels of the copy is one piece: at any Edge Simplicity its pieces are too small.
const SMALLEST: usize = 25;

/// The maximum total area of the boxes of the parts that are traced, in multiples of the copy's area.
/// Larger totals use one trace.
const MOST_TRACED: usize = 4;

/// The straight colour of a pixel, each channel 0..1.
type Colour = [f32; 3];

/// The step, of `levels`, that a colour's tone falls into: the plain mean of the three channels, as
/// `craft-cutout` sorts them.
fn band(c: Colour, levels: usize) -> u8 {
    ((tone(c) * levels as f32) as usize).min(levels - 1) as u8
}

fn tone(c: Colour) -> f32 {
    (c[0] + c[1] + c[2]) / 3.0
}

/// Where the pixels of the traced copy lie in the raster. They start from the object's centre, so
/// the copy is the same wherever the raster starts.
#[derive(Clone, Copy, Debug)]
struct Grid {
    /// The size of the copy's pixels in raster pixels.
    cell: f64,
    /// Where the copy starts in the raster.
    start: Point,
    w: usize,
    h: usize,
}

impl Grid {
    /// The grid over a raster of `w` × `h` pixels lying as `place` says, with pixels a point wide,
    /// or wider when that makes more than `most` of them.
    fn new(place: &Place, (w, h): (usize, usize), most: f64) -> Option<Self> {
        let (w, h) = (w as f64, h as f64);
        let centre = place.to_px * Point::ORIGIN;
        // One more on each axis: the grid starts before the raster and ends after it.
        let fits = |cell: &f64| (w / cell + 2.0) * (h / cell + 2.0) <= most.max(16.0);
        let cell = std::iter::successors(Some(1.0 / place.px), |cell| Some(cell * 1.25)).take(COARSENINGS).find(fits)?;
        if !(centre.is_finite() && cell.is_finite() && cell > 0.0) {
            return None;
        }
        let first = Point::new((-centre.x / cell).floor(), (-centre.y / cell).floor());
        let last = Point::new(((w - centre.x) / cell).ceil(), ((h - centre.y) / cell).ceil());
        let start = Point::new(first.x * cell + centre.x, first.y * cell + centre.y);
        start.is_finite().then_some(Self { cell, start, w: (last.x - first.x).max(1.0) as usize, h: (last.y - first.y).max(1.0) as usize })
    }

    /// The column of the copy that each of the raster's `w` lies in, and the row of each of its `h`.
    fn lines(&self, w: usize, h: usize) -> [Vec<usize>; 2] {
        let to = |i: usize, start: f64, most: usize| (((i as f64 + 0.5 - start) / self.cell).max(0.0) as usize).min(most - 1);
        [(0..w).map(|x| to(x, self.start.x, self.w)).collect(), (0..h).map(|y| to(y, self.start.y, self.h)).collect()]
    }

    /// Calls `f` with each pixel of the copy and each raster pixel it is made of: those in it, or the
    /// one at its centre where the raster's are larger.
    fn each(&self, px: &[[u8; 4]], [columns, rows]: &[Vec<usize>; 2], mut f: impl FnMut(usize, [u8; 4])) {
        let w = columns.len();
        if self.cell >= 1.0 {
            for (row, y) in px.chunks_exact(w.max(1)).zip(rows) {
                for (p, x) in row.iter().zip(columns) {
                    f(y * self.w + x, *p);
                }
            }
            return;
        }
        // The raster pixel at the centre of the copy's `i`th.
        let at = |i: usize, start: f64, most: usize| {
            let v = (start + (i as f64 + 0.5) * self.cell).floor();
            (v >= 0.0 && v < most as f64).then_some(v as usize)
        };
        let sampled: Vec<Option<usize>> = (0..self.w).map(|x| at(x, self.start.x, w)).collect();
        for y in 0..self.h {
            let Some(row) = at(y, self.start.y, rows.len()) else { continue };
            for (x, column) in sampled.iter().enumerate() {
                if let Some(p) = column.and_then(|c| px.get(row * w + c)) {
                    f(y * self.w + x, *p);
                }
            }
        }
    }
}

/// The object at the size it is traced at.
struct Small {
    w: usize,
    colour: Vec<Colour>,
    /// The pixels whose colour the object gives.
    covered: Vec<bool>,
    /// The pixels the object paints at all, however faintly.
    painted: Vec<bool>,
}

impl Small {
    /// The copy of `px` on `grid`. A pixel has the mean colour of the raster's in it; those too faint
    /// for 8 bits to hold their colour are left out.
    fn new(px: &[[u8; 4]], grid: &Grid, lines: &[Vec<usize>; 2], levels: usize) -> Self {
        let n = grid.w * grid.h;
        // Whole numbers, so the mean is the same however many of the raster's pixels are in one.
        let (mut sums, mut painted) = (vec![[0u64; 4]; n], vec![false; n]);
        grid.each(px, lines, |to, p| {
            painted[to] |= p[3] > 0;
            if p[3] >= FAINT {
                for (s, v) in sums[to].iter_mut().zip(p) {
                    *s += u64::from(v);
                }
            }
        });
        let mean = |v: u64, a: u64| (v as f64 / a as f64).min(1.0) as f32;
        let (colour, covered) = sums.into_iter().map(|[r, g, b, a]| (if a > 0 { [r, g, b].map(|v| mean(v, a)) } else { [0.0; 3] }, a > 0)).unzip();
        let mut small = Self { w: grid.w, colour, covered, painted };
        // A smaller raster can't tell a blend from art of that colour, and shows it a pixel or two wide.
        if grid.cell >= 2.0 {
            let mut balance = vec![0i32; n];
            grid.each(px, lines, |to, p| {
                if p[3] >= FAINT {
                    let c = [p[0], p[1], p[2]].map(|v| (f32::from(v) / f32::from(p[3])).min(1.0));
                    balance[to] += if band(c, levels) == band(small.colour[to], levels) { 1 } else { -1 };
                }
            });
            small.join_edges(&balance, levels);
        }
        small
    }

    /// Along a straight edge between two colours, the pixels it runs through have a tone between
    /// theirs and make up a line of its own. Give each pixel of such a line the colour of the side
    /// nearer to it in tone. A pixel is a blend, and no line of the art, when no more of the raster's
    /// pixels in it have its tone than another (`balance`). The pixels of a slanted edge, which make
    /// up no line, keep the blend that says where in them the edge lies.
    fn join_edges(&mut self, balance: &[i32], levels: usize) {
        let (w, len) = (self.w, self.colour.len());
        let bands: Vec<Option<u8>> = self.colour.iter().zip(&self.covered).map(|(c, covered)| covered.then(|| band(*c, levels))).collect();
        let joined = |i: usize| {
            let x = i % w;
            // The neighbours across an edge, and those along it.
            let beside = (x > 0 && x + 1 < w).then(|| [i - 1, i + 1]);
            let above = (i >= w && i + w < len).then(|| [i - w, i + w]);
            [(beside, above), (above, beside)].into_iter().find_map(|(across, along)| {
                let ([a, b], along) = (across?, along?);
                let (from, own, to) = (bands[a]?, bands[i]?, bands[b]?);
                let between = from.min(to) < own && own < from.max(to);
                let line = along.iter().any(|n| bands[*n] == Some(own));
                let far = |n: usize| (tone(self.colour[n]) - tone(self.colour[i])).abs();
                (between && line).then(|| self.colour[if far(a) <= far(b) { a } else { b }])
            })
        };
        let changes: Vec<(usize, Colour)> = (0..len).filter(|i| balance[*i] <= 0).filter_map(|i| Some((i, joined(i)?))).collect();
        for (i, c) in changes {
            self.colour[i] = c;
        }
    }
}

/// Give each pixel of a picture `w` wide that is not in `known` the value of one near it that is, going
/// only through pixels that `through` lets by.
fn spread<T: Copy>(values: &mut [T], known: &mut [bool], w: usize, through: impl Fn(usize) -> bool) {
    let len = known.len();
    let mut next: VecDeque<usize> = (0..len).filter(|i| known[*i] && around(*i, w, len).any(|n| !known[n])).collect();
    while let Some(i) = next.pop_front() {
        for n in around(i, w, len) {
            if !known[n] && through(n) {
                known[n] = true;
                values[n] = values[i];
                next.push_back(n);
            }
        }
    }
}

/// The pixels beside, above and below pixel `i` of `len` in rows of `w`.
fn around(i: usize, w: usize, len: usize) -> impl Iterator<Item = usize> {
    let x = i % w;
    [(x > 0).then(|| i.wrapping_sub(1)), (x + 1 < w).then_some(i + 1), i.checked_sub(w), Some(i + w).filter(|n| *n < len)].into_iter().flatten()
}

/// The owner of a pixel that belongs to no part.
const NO_PART: u32 = u32::MAX;

/// A connected part of the traced copy. Any covered raster pixel in a cell covers that cell,
/// so parts less than two points apart can count as touching on a one-point grid.
#[derive(Clone, Debug)]
struct Part {
    /// How many pixels of the copy it covers, and the sum of their colours.
    cells: usize,
    sum: [f64; 3],
    /// The columns and rows of the copy it paints in.
    columns: Range<usize>,
    rows: Range<usize>,
}

impl Part {
    const NONE: Part = Part { cells: 0, sum: [0.0; 3], columns: 0..0, rows: 0..0 };

    fn cover(&mut self, c: Colour) {
        self.cells += 1;
        for (s, v) in self.sum.iter_mut().zip(c) {
            *s += f64::from(v);
        }
    }

    /// Widen its columns and rows to take in these.
    fn paint(&mut self, columns: Range<usize>, rows: Range<usize>) {
        for (own, more) in [(&mut self.columns, columns), (&mut self.rows, rows)] {
            *own = if own.end == 0 { more } else { own.start.min(more.start)..own.end.max(more.end) };
        }
    }

    /// Its one colour, when it is too small for more.
    fn flat(&self) -> Option<Colour> {
        (self.cells < SMALLEST).then(|| self.sum.map(|v| (v / self.cells.max(1) as f64) as f32))
    }
}

/// The parts of `small`, and the one each pixel belongs to. A faint pixel belongs to the part it runs on
/// from, and to none ([`NO_PART`]) when it touches no part.
fn parts(small: &Small) -> (Vec<u32>, Vec<Part>) {
    let len = small.covered.len();
    let (mut owner, mut parts) = (vec![NO_PART; len], vec![]);
    let mut known = vec![false; len];
    let mut next = vec![];
    for first in 0..len {
        if known[first] || !small.covered[first] {
            continue;
        }
        let mut part = Part::NONE;
        known[first] = true;
        next.push(first);
        while let Some(i) = next.pop() {
            owner[i] = parts.len() as u32;
            part.cover(small.colour[i]);
            for n in around(i, small.w, len) {
                if small.covered[n] && !known[n] {
                    known[n] = true;
                    next.push(n);
                }
            }
        }
        parts.push(part);
    }
    spread(&mut owner, &mut known, small.w, |i| small.painted[i]);
    for i in (0..len).filter(|i| small.painted[*i]) {
        if let Some(part) = parts.get_mut(owner[i] as usize) {
            let (x, y) = (i % small.w, i / small.w);
            part.paint(x..x + 1, y..y + 1);
        }
    }
    let traced: u64 = parts.iter().filter(|p| p.flat().is_none()).map(|p| p.columns.len() as u64 * p.rows.len() as u64).sum();
    if traced > (MOST_TRACED * len) as u64 {
        join_traced(&mut owner, &mut parts);
    }
    (owner, parts)
}

/// Make the parts that need a trace one part, in the place of the first of them; those of the others
/// are left empty. Parts of one colour need no trace and stay as they are.
fn join_traced(owner: &mut [u32], parts: &mut [Part]) {
    let traced: Vec<bool> = parts.iter().map(|p| p.flat().is_none()).collect();
    let Some(first) = traced.iter().position(|t| *t) else { return };
    let mut all = Part::NONE;
    for (part, _) in parts.iter_mut().zip(&traced).filter(|(_, traced)| **traced) {
        let part = std::mem::replace(part, Part::NONE);
        all.cells += part.cells;
        for (sum, value) in all.sum.iter_mut().zip(part.sum) {
            *sum += value;
        }
        all.paint(part.columns, part.rows);
    }
    parts[first] = all;
    for of in owner.iter_mut().filter(|of| traced.get(**of as usize) == Some(&true)) {
        *of = first as u32;
    }
}

/// Cutout: the object as flat sheets of paper. Its tones, the plain mean of the three channels, fall
/// into `levels` (2..8) equal steps, and each connected area of one step is a piece in the mean colour
/// of its pixels. Pieces smaller than `simplicity` (0..10) allows join a neighbour, and the outlines
/// are straight-sided, simpler with `simplicity` and closer to the art with `fidelity` (1..3).
/// Coverage is kept. Art too faint for 8 bits to hold its colours stays as it is, unless it runs on from
/// art that isn't.
/// Settings outside their ranges count as the nearest end. A non-finite setting leaves the raster unchanged.
pub(super) fn cutout(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, levels: f64, simplicity: f64, fidelity: f64) {
    cut(px, (w, h), space, (levels, simplicity, fidelity), MOST_CELLS);
}

/// [`cutout`] with a traced copy of at most `most` pixels.
fn cut(px: &mut [[u8; 4]], (w, h): (usize, usize), space: &PixelSpace, (levels, simplicity, fidelity): (f64, f64, f64), most: f64) {
    if w == 0 || h == 0 || px.len() != w * h || ![levels, simplicity, fidelity].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(grid) = Place::new(space, w, h).and_then(|place| Grid::new(&place, (w, h), most)) else { return };
    let levels = levels.round().clamp(2.0, 8.0) as usize;
    let settings = Settings::new(levels, simplicity as f32, fidelity as f32);
    let lines = grid.lines(w, h);
    let small = Small::new(px, &grid, &lines, levels);
    let (owner, parts) = parts(&small);
    let flats: Vec<Option<Colour>> = parts.iter().map(Part::flat).collect();
    if flats.iter().any(Option::is_some) {
        fill_flat(px, &grid, &lines, &owner, &flats);
    }
    for (k, (part, _)) in parts.iter().zip(&flats).enumerate().filter(|(_, (_, flat))| flat.is_none()) {
        fill(px, &grid, &lines, (&small, &owner, k as u32), part, &settings);
    }
}

/// Paint the parts of one colour, `flats` by `owner`, over the pixels of `px`: all in one pass, as
/// there can be very many of them.
fn fill_flat(px: &mut [[u8; 4]], grid: &Grid, [columns, rows]: &[Vec<usize>; 2], owner: &[u32], flats: &[Option<Colour>]) {
    for (row, y) in px.chunks_exact_mut(columns.len().max(1)).zip(rows) {
        let owners = &owner[y * grid.w..][..grid.w];
        for (p, column) in row.iter_mut().zip(columns).filter(|(p, _)| p[3] > 0) {
            if let Some(c) = flats.get(owners[*column] as usize).copied().flatten() {
                *p = premultiply(c, f32::from(p[3]) / 255.0);
            }
        }
    }
}

/// Trace `part`, the `k`th, and paint it over the pixels of `px` that belong to it by `owner`.
fn fill(
    px: &mut [[u8; 4]],
    grid: &Grid,
    [columns, rows]: &[Vec<usize>; 2],
    (small, owner, k): (&Small, &[u32], u32),
    part: &Part,
    settings: &Settings,
) {
    let within = |lines: &[usize], of: &Range<usize>| lines.partition_point(|v| *v < of.start)..lines.partition_point(|v| *v < of.end);
    let (across, down) = (within(columns, &part.columns), within(rows, &part.rows));
    if across.is_empty() {
        return;
    }
    let Some(paper) = traced(small, owner, k, part, settings).scaled(grid.cell, [grid.start.x, grid.start.y]) else { return };
    for top in down.clone().step_by((FILLED_AT_ONCE / across.len()).max(1)) {
        let bottom = (top + (FILLED_AT_ONCE / across.len()).max(1)).min(down.end);
        let filled = paper.render(Rect::new(across.start as i32, top as i32, across.end as i32, bottom as i32));
        for y in top..bottom {
            let row = &mut px[y * columns.len()..][across.clone()];
            let owners = &owner[rows[y] * grid.w..][..grid.w];
            for (i, (p, column)) in row.iter_mut().zip(&columns[across.clone()]).enumerate() {
                if p[3] == 0 || owners[*column] != k {
                    continue;
                }
                if let Some(c) = filled.get((y - top) * across.len() + i).copied() {
                    *p = premultiply(c, f32::from(p[3]) / 255.0);
                }
            }
        }
    }
}

/// The shapes of `part`, the `k`th of `small` by `owner`. They run on over the pixels it does not cover,
/// which count for no shape's colour or area.
fn traced(small: &Small, owner: &[u32], k: u32, part: &Part, settings: &Settings) -> craft_cutout::Traced {
    let cells = || part.rows.clone().flat_map(|y| part.columns.clone().map(move |x| y * small.w + x));
    let mut colour: Vec<Colour> = cells().map(|i| small.colour[i]).collect();
    let covered: Vec<bool> = cells().map(|i| small.covered[i] && owner[i] == k).collect();
    spread(&mut colour, &mut covered.clone(), part.columns.len(), |_| true);
    let area = Rect::new(part.columns.start as i32, part.rows.start as i32, part.columns.end as i32, part.rows.end as i32);
    trace_covered(&colour, &covered, area, settings)
}

#[cfg(test)]
mod tests {
    use super::super::Channels;
    use super::*;
    use craft_geom::{Affine, Vec2};

    /// A raster of `w` × `h` pixels, `px` points wide, centred on the document's origin.
    fn space(w: usize, h: usize, px: f64) -> PixelSpace {
        let size = Vec2::new(w as f64 * px, h as f64 * px);
        PixelSpace {
            to_doc: Affine::translate(-0.5 * size) * Affine::scale(px),
            px,
            center: Point::ORIGIN,
            size,
            painted: None,
            channels: Channels::Rgb,
            line: 1.0,
            extent: 0.5 * size.hypot(),
        }
    }

    /// The raster of `art`, the grey (0..255) at a point of the document, each pixel the mean of 16
    /// points in it.
    fn drawn(w: usize, h: usize, px: f64, art: impl Fn(Point) -> f64) -> Vec<[u8; 4]> {
        let to_doc = space(w, h, px).to_doc;
        (0..w * h)
            .map(|i| {
                let at = |k: usize| Point::new((i % w) as f64 + ((k % 4) as f64 + 0.5) / 4.0, (i / w) as f64 + ((k / 4) as f64 + 0.5) / 4.0);
                let v = ((0..16).map(|k| art(to_doc * at(k))).sum::<f64>() / 16.0).round() as u8;
                [v, v, v, 255]
            })
            .collect()
    }

    const DEFAULTS: (f64, f64, f64) = (4.0, 4.0, 2.0);

    fn cut_paper(mut px: Vec<[u8; 4]>, w: usize, h: usize, size: f64, settings: (f64, f64, f64)) -> Vec<[u8; 4]> {
        cut(&mut px, (w, h), &space(w, h, size), settings, MOST_CELLS);
        px
    }

    /// A flat color stays exact in a pixel of the copy that is the mean of very many of the raster's.
    #[test]
    fn a_flat_colour_is_the_same_from_few_and_from_many_pixels() {
        for side in [16, 512] {
            let grid = Grid { cell: side as f64, start: Point::ORIGIN, w: 1, h: 1 };
            let small = Small::new(&vec![[200, 40, 40, 255]; side * side], &grid, &grid.lines(side, side), 4);
            assert_eq!(small.covered, [true], "{side}");
            for (v, exact) in small.colour[0].into_iter().zip([200.0, 40.0, 40.0]) {
                assert!((v - exact / 255.0).abs() < 1e-6, "{side}: {v} for {exact}");
            }
        }
    }

    #[test]
    fn a_singular_transform_or_non_finite_setting_leaves_the_raster_unchanged() {
        let (w, h) = (16, 16);
        let px: Vec<[u8; 4]> = (0..w * h).map(|i| [20 + 20 * (i % 2) as u8, 0, 0, 255]).collect();
        assert_ne!(cut_paper(px.clone(), w, h, 1.0, DEFAULTS), px);

        let usual = space(w, h, 1.0);
        let singular = PixelSpace { to_doc: Affine::scale(0.0), ..usual };
        let mut out = px.clone();
        let (levels, simplicity, fidelity) = DEFAULTS;
        cutout(&mut out, w, h, &singular, levels, simplicity, fidelity);
        assert_eq!(out, px);

        for settings in [(f64::NAN, simplicity, fidelity), (levels, f64::INFINITY, fidelity), (levels, simplicity, f64::NEG_INFINITY)] {
            assert_eq!(cut_paper(px.clone(), w, h, 1.0, settings), px);
        }
    }

    #[test]
    fn an_edge_is_continuous_across_fill_tiles() {
        let w = 1024;
        let boundary = FILLED_AT_ONCE / w;
        let h = boundary + 8;
        let px: Vec<[u8; 4]> = (0..w * h)
            .map(|i| {
                let x = i % w;
                let v = if x < w / 2 { 20 + 8 * (x % 2) as u8 } else { 232 };
                [v, v, v, 255]
            })
            .collect();
        let out = cut_paper(px, w, h, 0.125, DEFAULTS);
        let row = |y: usize| &out[y * w..(y + 1) * w];
        assert_eq!(row(boundary - 1), row(boundary));
        assert_eq!(row(boundary)[w / 2 - 2], [24, 24, 24, 255]);
        assert_eq!(row(boundary)[w / 2 + 2], [232, 232, 232, 255]);
    }

    /// A dark disc on light paper has a sharp edge in the same place at every resolution: at 8 pixels
    /// per point no more than 2 pixels of a row blend the two colours at each side of the disc.
    #[test]
    fn shapes_lie_in_the_same_place_with_sharp_edges_at_any_resolution() {
        let disc = |p: Point| if p.to_vec2().hypot() < 14.0 { 40.0 } else { 220.0 };
        let coarse = cut_paper(drawn(48, 48, 1.0, disc), 48, 48, 1.0, DEFAULTS);
        let fine = cut_paper(drawn(384, 384, 0.125, disc), 384, 384, 0.125, DEFAULTS);
        let far = cut_paper(drawn(24, 24, 2.0, disc), 24, 24, 2.0, DEFAULTS);
        // The points of the row through the middle that are dark.
        let dark = |px: &[[u8; 4]], w: usize, size: f64| {
            px[w / 2 * w..(w / 2 + 1) * w].iter().map(|p| f64::from(220 - p[0].min(220)) / 180.0).sum::<f64>() * size
        };
        let widths = [dark(&coarse, 48, 1.0), dark(&fine, 384, 0.125), dark(&far, 24, 2.0)];
        assert!(widths.iter().all(|w| (w - 28.0).abs() < 2.0), "{widths:?}");
        let blends = fine[192 * 384..193 * 384].iter().filter(|p| (60..200).contains(&p[0])).count();
        assert!(blends <= 4, "{blends} blended pixels");
    }

    /// A straight edge between black and white that lies halfway across a point makes no gray piece a
    /// point wide, and a gray line a point wide between them stays.
    #[test]
    fn an_edge_leaves_no_line_and_a_line_of_the_art_stays() {
        let (w, h) = (160, 640);
        let gray = |art: &dyn Fn(Point) -> f64| {
            let out = cut_paper(drawn(w, h, 0.25, art), w, h, 0.25, DEFAULTS);
            out[h / 2 * w..(h / 2 + 1) * w].iter().filter(|p| (30..225).contains(&p[0])).count()
        };
        let edge = gray(&|p| if p.x < 0.5 { 0.0 } else { 255.0 });
        assert!(edge <= 1, "{edge} gray pixels along the edge");
        let line = gray(&|p| {
            if p.x < 0.0 {
                0.0
            } else if p.x < 1.0 {
                140.0
            } else {
                255.0
            }
        });
        assert!((3..=6).contains(&line), "{line} gray pixels across the line");
    }

    /// Clear pixels stay clear, and neither they nor faint ones enter the colour of a piece beside them.
    #[test]
    fn nothing_outside_the_object_enters_its_colours() {
        let (w, h) = (40, 40);
        let red = [200, 40, 40, 255];
        // A square with a faint rim, whose 8-bit colour rounds to pure green.
        let mut px = vec![[0; 4]; w * h];
        for (i, p) in px.iter_mut().enumerate() {
            let inside = |by: usize| (10 - by..30 + by).contains(&(i % w)) && (10 - by..30 + by).contains(&(i / w));
            if inside(0) {
                *p = red;
            } else if inside(1) {
                *p = [0, 2, 0, 2];
            }
        }
        let out = cut_paper(px.clone(), w, h, 1.0, DEFAULTS);
        assert_eq!(out.iter().map(|p| p[3]).collect::<Vec<_>>(), px.iter().map(|p| p[3]).collect::<Vec<_>>());
        assert_eq!(out[20 * w + 20], red);
        assert_eq!(out[10 * w + 10], red, "the corner");
        assert_eq!(out[9 * w + 20], [2, 0, 0, 2], "the faint rim takes the object's colour");
        // Faint art stays as it is, also beside an object it does not touch.
        px[2 * w..3 * w].fill([3, 1, 0, 9]);
        let out = cut_paper(px, w, h, 1.0, DEFAULTS);
        assert_eq!((out[2 * w + 20], out[20 * w + 20]), ([3, 1, 0, 9], red));
    }

    /// Colours of one tone that touch share a piece in the mean of them, whatever their hue. Those apart
    /// keep their own, large and small.
    #[test]
    fn hues_of_one_tone_share_a_piece_where_they_touch() {
        let (w, h) = (32, 32);
        let (red, blue) = ([150, 30, 30, 255], [30, 30, 150, 255]);
        let touching: Vec<[u8; 4]> = (0..w * h).map(|i| if i % w < w / 2 { red } else { blue }).collect();
        let out = cut_paper(touching.clone(), w, h, 1.0, DEFAULTS);
        assert_eq!(out, vec![[90, 30, 90, 255]; w * h]);
        let mut apart = touching;
        for (i, p) in apart.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            // Two columns of the upper half, and squares of 4 × 4 in the lower.
            if (y < 16 && (14..18).contains(&x)) || (y >= 16 && (x % 8 >= 4 || y % 8 >= 4)) || y == 15 {
                *p = [0; 4];
            }
        }
        assert_eq!(cut_paper(apart.clone(), w, h, 1.0, DEFAULTS), apart);
        // An L with a thin red arm above a thick blue one: the clear area beside them, nearer to the red,
        // has no share in the colour.
        let arm = |i: usize| (i / w < 2, i % w < 8);
        let mut px = vec![[0; 4]; w * h];
        for (i, p) in px.iter_mut().enumerate() {
            match arm(i) {
                (true, _) => *p = red,
                (_, true) => *p = blue,
                _ => {}
            }
        }
        let out = cut_paper(px, w, h, 1.0, DEFAULTS);
        // 64 red pixels and 240 blue ones.
        assert_eq!(out[0], [55, 30, 125, 255]);
    }

    #[test]
    fn the_arms_of_a_u_keep_their_own_colours() {
        let (w, h) = (32, 32);
        let (red, blue, light) = ([150, 30, 30, 255], [30, 30, 150, 255], [220, 220, 220, 255]);
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if y >= 24 {
                    return light;
                }
                let mut p = if x < w / 2 { red } else { blue };
                if (8..24).contains(&x) {
                    p[3] = 0;
                }
                p
            })
            .collect();
        let out = cut_paper(px, w, h, 1.0, DEFAULTS);
        assert_eq!((out[12 * w + 4], out[12 * w + 28], out[28 * w + 16]), (red, blue, light));
    }

    /// The copy of an object with too many points has wider pixels and still covers all of it.
    #[test]
    fn a_large_object_is_traced_on_a_coarser_copy() {
        let (w, h) = (200, 100);
        let half = |p: Point| if p.x < 0.0 { 20.0 } else { 240.0 };
        let px = drawn(w, h, 10.0, half);
        let place = Place::new(&space(w, h, 10.0), w, h).unwrap();
        let grid = Grid::new(&place, (w, h), 5_000.0).unwrap();
        assert!(grid.w * grid.h <= 5_000 && grid.w * grid.h > 2_000, "{grid:?}");
        assert!(grid.start.x <= 0.0 && grid.start.x + grid.w as f64 * grid.cell >= w as f64, "{grid:?}");
        let mut out = px.clone();
        cut(&mut out, (w, h), &space(w, h, 10.0), DEFAULTS, 5_000.0);
        for x in [0, w / 2 - 5, w / 2 + 5, w - 1] {
            assert_eq!(out[h / 2 * w + x], px[h / 2 * w + x], "column {x}");
        }
        // A very long, thin object.
        let long = PixelSpace { to_doc: Affine::scale(1e6), px: 1e6, ..space(w, 1, 1.0) };
        let grid = Grid::new(&Place::new(&long, w, 1).unwrap(), (w, 1), MOST_CELLS).unwrap();
        assert!((grid.w * grid.h) as f64 <= MOST_CELLS, "{grid:?}");
    }

    /// How many parts of `px`, a raster of `w` × `h` pixels a point wide, are traced.
    fn traces(px: &[[u8; 4]], w: usize, h: usize) -> usize {
        let grid = Grid::new(&Place::new(&space(w, h, 1.0), w, h).unwrap(), (w, h), MOST_CELLS).unwrap();
        parts(&Small::new(px, &grid, &grid.lines(w, h), 4)).1.iter().filter(|p| p.flat().is_none()).count()
    }

    /// Square rings in one another, each in the area of the next, are traced in one, and all are painted.
    /// The one in the middle, of 12 pixels, is too small to trace and keeps its own colour of the same tone.
    #[test]
    fn many_rings_in_one_another_are_traced_together() {
        let (w, h) = (80, 80);
        let ring = |i: usize| (i % w).min(w - 1 - i % w).min(i / w).min(h - 1 - i / w);
        let px: Vec<[u8; 4]> = (0..w * h)
            .map(|i| match ring(i) {
                38 => [30, 60, 90, 255],
                r if r.is_multiple_of(2) => [90, 60, 30, 255],
                _ => [0; 4],
            })
            .collect();
        assert_eq!(traces(&px, w, h), 1);
        assert_eq!(cut_paper(px.clone(), w, h, 1.0, DEFAULTS), px);
    }

    /// Faint rings in one another, each running on from one opaque pixel, take the colour of that pixel
    /// without a trace, however much of the picture their boxes take together.
    #[test]
    fn small_parts_with_overlapping_boxes_keep_their_own_colours() {
        let (w, h) = (80, 80);
        // Each pixel with its ring's opaque one in red or blue, and the rest of the ring `faint`.
        let rings = |faint: [[u8; 4]; 2]| -> Vec<[u8; 4]> {
            (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let ring = x.min(w - 1 - x).min(y).min(h - 1 - y);
                    match (ring % 4, x == ring && y == ring) {
                        (0, true) => [200, 40, 40, 255],
                        (2, true) => [40, 40, 200, 255],
                        (0, false) => faint[0],
                        (2, false) => faint[1],
                        _ => [0; 4],
                    }
                })
                .collect()
        };
        let px = rings([[0, 2, 0, 2]; 2]);
        assert_eq!(traces(&px, w, h), 0);
        assert_eq!(cut_paper(px, w, h, 1.0, DEFAULTS), rings([[2, 0, 0, 2], [0, 0, 2, 2]]));
    }
}
