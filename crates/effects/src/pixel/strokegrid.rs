//! The grid of 1-point cells the Brush Strokes filters paint on ([`Grid`]).
//!
//! The filters work on neighboring cells instead of neighboring pixels, so their strokes and
//! lines are as thick at any resolution of 72 ppi or more. Below that a cell is a pixel, and the
//! lines are drawn fainter instead ([`Grid::fine`]). A cell holds the object's straight color averaged by
//! coverage. No filter mixes in what lies beyond the object or beyond the raster, and the object
//! keeps its coverage. Cells without paint only count as white where a share of the object's tones
//! is taken ([`Grid::levels`]).

use craft_geom::{Point, Vec2};

use super::PixelSpace;
use super::pixelate::Place;

/// The least average coverage (0..255) of a cell that holds paint; below it the straight color is
/// too coarse to use.
const LEAST_COVER: u64 = 8;

/// An object is of a single tone when its cells differ by no more than this.
const PLAIN_SPREAD: u8 = 3;

/// The cells beside a cell and at its corners.
pub(super) const AROUND: [(isize, isize); 8] = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];

/// The most cells the clear part of an object's bounds counts for.
const MOST_CLEAR: f64 = 1e15;

/// The most rows of a turned grid counted one by one for the clear part of an object's bounds.
const MOST_ROWS: f64 = 1_048_576.0;

/// The most cells a stroke's window reaches each way.
const MAX_HALF: f64 = 256.0;

/// The object on a grid of cells about a point across, laid out from the object's center.
pub(super) struct Grid<'a> {
    place: &'a Place,
    pub(super) w: usize,
    pub(super) h: usize,
    /// Pixels per cell side.
    step: usize,
    /// How many pixels of the first column and row lie before the raster.
    phase: (usize, usize),
    /// The cell whose first pixel holds the object's center.
    anchor: (isize, isize),
    /// The straight color of each cell.
    pub(super) rgb: Vec<[u8; 3]>,
    /// Whether each cell holds paint.
    solid: Vec<bool>,
    /// Whether the object was of a single tone to start with.
    plain: bool,
}

impl<'a> Grid<'a> {
    pub(super) fn new(px: &[[u8; 4]], w: usize, h: usize, place: &'a Place) -> Option<Self> {
        if w == 0 || h == 0 || w.checked_mul(h) != Some(px.len()) {
            return None;
        }
        let step = (1.0 / place.px).round().clamp(1.0, 4096.0) as usize;
        let center = place.to_px * Point::ORIGIN;
        // Cells start at the pixel holding the center, whatever part of the object the raster holds.
        // Rounded to 2^-20 pixels first, so a center on a pixel's edge falls to the same side in
        // every view.
        let start = |c: f64| if c.is_finite() { ((c * 1_048_576.0).round() / 1_048_576.0).floor().clamp(-1e15, 1e15) as i64 } else { 0 };
        let (cx, cy) = (start(center.x), start(center.y));
        let phase = |c: i64| (-c).rem_euclid(step as i64) as usize;
        let phase = (phase(cx), phase(cy));
        let anchor = ((cx + phase.0 as i64).div_euclid(step as i64) as isize, (cy + phase.1 as i64).div_euclid(step as i64) as isize);
        let (gw, gh) = ((w + phase.0).div_ceil(step), (h + phase.1).div_ceil(step));
        // Premultiplied sums, coverage and pixels of each cell.
        let mut sums = vec![[0u64; 5]; gw.checked_mul(gh)?];
        for (y, row) in px.chunks_exact(w).enumerate() {
            let line = (y + phase.1) / step * gw;
            for (x, p) in row.iter().enumerate() {
                if let Some(s) = sums.get_mut(line + (x + phase.0) / step) {
                    for (s, v) in s.iter_mut().zip(p) {
                        *s += u64::from(*v);
                    }
                    s[4] += 1;
                }
            }
        }
        let solid = sums.iter().map(|s| s[3] > 0 && s[3] >= LEAST_COVER * s[4]).collect();
        let rgb = sums.iter().map(|s| [s[0], s[1], s[2]].map(|v| (v * 255 + s[3] / 2).checked_div(s[3]).unwrap_or(0).min(255) as u8)).collect();
        let cover: Vec<u8> = sums.iter().map(|s| s[3].checked_div(s[4]).unwrap_or(0).min(255) as u8).collect();
        let mut grid = Self { place, w: gw, h: gh, step, phase, anchor, rgb, solid, plain: false };
        // Twice, for the cells two in from the paint's edge.
        for _ in 0..2 {
            grid.settle(&cover);
        }
        let (mut least, mut most) = (255, 0);
        grid.each(|_, _, i| {
            let v = brightest(grid.rgb[i]);
            (least, most) = (v.min(least), v.max(most));
        });
        grid.plain = most.saturating_sub(least) <= PLAIN_SPREAD;
        Some(grid)
    }

    /// Give each partly covered cell the color of its most covered neighbor when the two differ by
    /// no more than the rounding of a color stored at that coverage. Along an antialiased outline
    /// that rounding would show as edges and detail the object doesn't have.
    fn settle(&mut self, cover: &[u8]) {
        let mut out = self.rgb.clone();
        self.each(|x, y, i| {
            let own = cover[i];
            if own == 255 {
                return;
            }
            let near = AROUND.iter().filter_map(|(dx, dy)| self.holds(x + dx, y + dy)).filter(|j| cover[*j] > own).max_by_key(|j| cover[*j]);
            let coarse = 255 / own.max(1) + 1;
            if let Some(j) = near.filter(|j| self.rgb[i].iter().zip(&self.rgb[*j]).all(|(a, b)| a.abs_diff(*b) <= coarse)) {
                out[i] = self.rgb[j];
            }
        });
        self.rgb = out;
    }

    /// How strongly to draw what is a cell or two wide (0..1): less where a pixel, and so a cell,
    /// is wider than a point, as in a view zoomed out.
    pub(super) fn fine(&self) -> f32 {
        let k = (1.0 / self.cell()) as f32;
        if k.is_finite() { k.clamp(0.0, 1.0) } else { 1.0 }
    }

    /// A cell's side in document units.
    fn cell(&self) -> f64 {
        self.step as f64 * self.place.px
    }

    /// `len` document units in cells.
    pub(super) fn cells(&self, len: f64) -> f64 {
        let n = len / self.cell();
        if n.is_finite() { n.max(0.0) } else { 0.0 }
    }

    /// `len` document units in whole cells, at least one.
    pub(super) fn window(&self, len: f64) -> usize {
        self.cells(len).round().clamp(1.0, 2.0 * MAX_HALF) as usize
    }

    /// The center of cell (`x`, `y`), in document units from the object's center.
    pub(super) fn at(&self, x: usize, y: usize) -> Point {
        let mid = |v: usize, phase: usize| (v * self.step) as f64 - phase as f64 + 0.5 * self.step as f64;
        self.place.to_rel * Point::new(mid(x, self.phase.0), mid(y, self.phase.1))
    }

    /// The cells beside a cell on a line along `dir` (document axes).
    pub(super) fn beside(&self, dir: Vec2) -> [(isize, isize); 2] {
        let d = self.place.to_px * dir.to_point() - self.place.to_px * Point::ORIGIN;
        let long = d.x.abs().max(d.y.abs());
        // Without a direction the cell itself, which changes no average.
        let (x, y) = if long.is_finite() && long > 0.0 { ((d.x / long).round() as isize, (d.y / long).round() as isize) } else { (0, 0) };
        [(x, y), (-x, -y)]
    }

    fn holds(&self, x: isize, y: isize) -> Option<usize> {
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        let i = y.checked_mul(self.w)?.checked_add(x)?;
        (x < self.w && self.solid.get(i) == Some(&true)).then_some(i)
    }

    /// The brightest channel of each cell, by which edges are found: colors as bright as each
    /// other, such as pure red and white, have no edge between them.
    pub(super) fn tones(&self) -> Vec<[u8; 1]> {
        self.rgb.iter().map(|c| [brightest(*c)]).collect()
    }

    /// Each cell's value of rank `rank` (0 the least, 0.5 the median, 1 the greatest) among the
    /// cells of `src` on a one-cell-wide stroke through it: `len` cells long on a diagonal, as long
    /// in other directions. `dir` is in document axes.
    pub(super) fn stroked<const N: usize>(&self, src: &[[u8; N]], dir: Vec2, len: f64, rank: f64) -> Vec<[u8; N]> {
        let mut out = src.to_vec();
        let d = self.place.to_px * dir.to_point() - self.place.to_px * Point::ORIGIN;
        let long = d.hypot();
        if !(d.is_finite() && long > 0.0) || src.len() != self.solid.len() {
            return out;
        }
        let steep = d.y.abs() > d.x.abs();
        // Lines step one cell along the longer axis (`u`) and by `slope` along the other (`v`).
        let (du, dv) = if steep { (d.y, d.x) } else { (d.x, d.y) };
        let half = (0.5 * self.cells(len) * std::f64::consts::SQRT_2 * du.abs() / long + 1e-6).floor().min(MAX_HALF) as usize;
        if half == 0 {
            return out;
        }
        let slope = dv / du;
        let (nu, nv, au) = if steep { (self.h, self.w, self.anchor.1) } else { (self.w, self.h, self.anchor.0) };
        let shift: Vec<isize> = (0..nu).map(|u| (slope * (u as isize - au) as f64).round() as isize).collect();
        let (low, high) = (shift.iter().min().copied().unwrap_or(0), shift.iter().max().copied().unwrap_or(0));
        let index = |u: usize, v: usize| if steep { u * self.w + v } else { v * self.w + u };
        // The painted cells of one line, by `u`.
        let mut line: Vec<Option<usize>> = vec![None; nu];
        for c in -high..nv as isize - low {
            let inside = |u: usize| usize::try_from(shift[u] + c).is_ok_and(|v| v < nv);
            // `shift` rises or falls all the way, so the cells inside lie together.
            let from = shift.partition_point(|s| if slope >= 0.0 { s + c < 0 } else { s + c >= nv as isize });
            let mut to = from;
            while to < nu && inside(to) {
                let i = index(to, (shift[to] + c) as usize);
                line[to] = self.solid[i].then_some(i);
                to += 1;
            }
            let mut tally = Tally::<N>::default();
            for i in line[from..to.min(from + half)].iter().flatten() {
                tally.add(src[*i], true);
            }
            for u in from..to {
                if let Some(i) = line.get(u + half).filter(|_| u + half < to).copied().flatten() {
                    tally.add(src[i], true);
                }
                if let Some(i) = u.checked_sub(half + 1).filter(|k| *k >= from).and_then(|k| line[k]) {
                    tally.add(src[i], false);
                }
                if let Some(i) = line[u] {
                    out[i] = tally.rank(rank);
                }
            }
        }
        out
    }

    /// Each cell's median among the painted cells of `src` in the `size` × `size` square about it.
    pub(super) fn median<const N: usize>(&self, src: &[[u8; N]], size: usize) -> Vec<[u8; N]> {
        let mut out = src.to_vec();
        if size <= 1 || src.len() != self.solid.len() {
            return out;
        }
        let (back, ahead) = ((size / 2) as isize, ((size - 1) / 2) as isize);
        for y in 0..self.h as isize {
            let mut tally = Tally::<N>::default();
            let column = |x: isize, add: bool, tally: &mut Tally<N>| {
                for r in y - back..=y + ahead {
                    if let Some(i) = self.holds(x, r) {
                        tally.add(src[i], add);
                    }
                }
            };
            for x in 0..ahead {
                column(x, true, &mut tally);
            }
            for x in 0..self.w as isize {
                column(x + ahead, true, &mut tally);
                column(x - back - 1, false, &mut tally);
                if let Some(i) = self.holds(x, y) {
                    out[i] = tally.rank(0.5);
                }
            }
        }
        out
    }

    /// Each cell's least and greatest value among the painted cells of `src` in the `size` ×
    /// `size` square about it; (255, 0) where there are none.
    pub(super) fn extremes(&self, src: &[[u8; 1]], size: usize) -> Vec<(u8, u8)> {
        let start: Vec<(u8, u8)> = src.iter().zip(&self.solid).map(|(v, s)| if *s { (v[0], v[0]) } else { (255, 0) }).collect();
        if size <= 1 || start.len() != self.solid.len() {
            return start;
        }
        let (back, ahead) = (size / 2, (size - 1) / 2);
        let both = |a: (u8, u8), b: &(u8, u8)| (a.0.min(b.0), a.1.max(b.1));
        let mut rows = start.clone();
        for (row, from) in rows.chunks_exact_mut(self.w).zip(start.chunks_exact(self.w)) {
            for (x, v) in row.iter_mut().enumerate() {
                *v = from[x.saturating_sub(back)..(x + ahead + 1).min(self.w)].iter().fold((255, 0), both);
            }
        }
        let mut out = vec![(255, 0); rows.len()];
        for (y, line) in out.chunks_exact_mut(self.w).enumerate() {
            for r in y.saturating_sub(back)..(y + ahead + 1).min(self.h) {
                for (v, b) in line.iter_mut().zip(&rows[r * self.w..]) {
                    *v = both(*v, b);
                }
            }
        }
        out
    }

    /// Each cell averaged with its painted neighbors at the offsets `around`.
    pub(super) fn averaged(&self, src: &[[u8; 3]], around: &[(isize, isize)]) -> Vec<[u8; 3]> {
        let mut out = src.to_vec();
        self.each(|x, y, i| {
            let (mut sum, mut n) = (src[i].map(u32::from), 1);
            for j in around.iter().filter_map(|(dx, dy)| self.holds(x + dx, y + dy)) {
                n += 1;
                for (s, v) in sum.iter_mut().zip(src[j]) {
                    *s += u32::from(v);
                }
            }
            out[i] = sum.map(|s| ((s + n / 2) / n) as u8);
        });
        out
    }

    /// Each cell's surroundings: its average with the painted cells of `src` up to `reach` cells away
    /// along each axis, taken twice. The time doesn't depend on `reach`.
    pub(super) fn surroundings<const N: usize>(&self, src: &[[u8; N]], reach: usize) -> Vec<[u8; N]> {
        let once = self.square_mean(src, reach);
        self.square_mean(&once, reach)
    }

    /// Each cell's average with the painted cells of `src` in the square reaching `reach` cells each
    /// way.
    fn square_mean<const N: usize>(&self, src: &[[u8; N]], reach: usize) -> Vec<[u8; N]> {
        let mut out = src.to_vec();
        if reach == 0 || src.len() != self.solid.len() {
            return out;
        }
        // The sums and the painted cells of each column over the rows in reach.
        let mut columns = vec![([0u64; N], 0u64); self.w];
        let tally = |(sum, n): &mut ([u64; N], u64), i: usize, add: bool| {
            if !self.solid[i] {
                return;
            }
            let step = |s: &mut u64, v: u64| *s = if add { *s + v } else { s.saturating_sub(v) };
            for (s, v) in sum.iter_mut().zip(src[i]) {
                step(s, u64::from(v));
            }
            step(n, 1);
        };
        let row = |columns: &mut Vec<([u64; N], u64)>, y: usize, add: bool| {
            for (x, c) in columns.iter_mut().enumerate() {
                tally(c, y * self.w + x, add);
            }
        };
        for y in 0..reach.min(self.h) {
            row(&mut columns, y, true);
        }
        for y in 0..self.h {
            if y + reach < self.h {
                row(&mut columns, y + reach, true);
            }
            if let Some(gone) = y.checked_sub(reach + 1) {
                row(&mut columns, gone, false);
            }
            let (mut sum, mut n) = ([0u64; N], 0u64);
            for (s, m) in columns.iter().take(reach) {
                sum = std::array::from_fn(|c| sum[c] + s[c]);
                n += m;
            }
            for x in 0..self.w {
                if let Some((s, m)) = columns.get(x + reach) {
                    sum = std::array::from_fn(|c| sum[c] + s[c]);
                    n += m;
                }
                if let Some((s, m)) = x.checked_sub(reach + 1).and_then(|gone| columns.get(gone)) {
                    sum = std::array::from_fn(|c| sum[c].saturating_sub(s[c]));
                    n = n.saturating_sub(*m);
                }
                let i = y * self.w + x;
                if self.solid[i] && n > 0 {
                    out[i] = sum.map(|s| ((s + n / 2) / n) as u8);
                }
            }
        }
        out
    }

    /// Each cell averaged with its eight painted neighbors, itself weighing twice as much as a
    /// neighbor beside it and those weighing twice as much as one at its corner.
    pub(super) fn softened<const N: usize>(&self, src: &[[u8; N]]) -> Vec<[u8; N]> {
        let mut out = src.to_vec();
        self.each(|x, y, i| {
            let (mut sum, mut n) = ([0u32; N], 0);
            for (dy, ky) in [(-1, 1), (0, 2), (1, 1)] {
                for (dx, kx) in [(-1, 1), (0, 2), (1, 1)] {
                    if let Some(j) = self.holds(x + dx, y + dy) {
                        n += kx * ky;
                        for (s, v) in sum.iter_mut().zip(src[j]) {
                            *s += u32::from(v) * kx * ky;
                        }
                    }
                }
            }
            if n > 0 {
                out[i] = sum.map(|s| ((s + n / 2) / n) as u8);
            }
        });
        out
    }

    /// Bring the detail out: each channel moves away from its painted `around` neighbors by
    /// `amount` × its mean difference from them.
    pub(super) fn sharpened(&self, src: &[[u8; 3]], around: &[(isize, isize)], amount: f64) -> Vec<[u8; 3]> {
        let mut out = src.to_vec();
        if !(amount > 0.0 && amount.is_finite()) || around.is_empty() {
            return out;
        }
        let k = amount as f32 / around.len() as f32;
        self.each(|x, y, i| {
            let own = src[i].map(i32::from);
            let mut d = [0i32; 3];
            for j in around.iter().filter_map(|(dx, dy)| self.holds(x + dx, y + dy)) {
                for ((d, o), v) in d.iter_mut().zip(own).zip(src[j]) {
                    *d += o - i32::from(v);
                }
            }
            out[i] = std::array::from_fn(|c| byte(own[c] as f32 + k * d[c] as f32));
        });
        out
    }

    /// Run `f(x, y, index)` on every painted cell.
    pub(super) fn each(&self, mut f: impl FnMut(isize, isize, usize)) {
        for (i, _) in self.solid.iter().enumerate().filter(|(_, s)| **s) {
            f((i % self.w) as isize, (i / self.w) as isize, i);
        }
    }

    /// How many cells of the object's painted bounds hold no paint.
    fn clear(&self, space: &PixelSpace) -> u64 {
        let side = self.cell();
        let sheet = space.on_paint();
        let middle = sheet.center - space.center;
        let [a, b, c, d, ..] = self.place.to_rel.as_coeffs().map(f64::abs);
        // Upright or a quarter turn, up to the rounding of the turn's sine and cosine.
        let aligned = (b <= 1e-12 * a && c <= 1e-12 * d) || (a <= 1e-12 * b && d <= 1e-12 * c);
        // On a grid along the document axes every cell that holds some of the bounds counts, on a
        // turned one every cell with its center in them, on their edge too.
        let far = [sheet.size.x, sheet.size.y].map(|size| if aligned { 0.5 * (size + side) - 1e-6 * side } else { 0.5 * size + 1e-6 * side });
        let all = if aligned {
            // The cells whose centers, `side` apart from `from` on, lie within `far`.
            let within = |from: f64, far: f64| ((far - from) / side).floor() - ((-far - from) / side).ceil() + 1.0;
            let first = self.at(0, 0) - middle;
            within(first.x, far[0]).max(0.0) * within(first.y, far[1]).max(0.0)
        } else {
            // The rows of cells the bounds reach, also beyond the raster.
            let [_, along, _, down, ..] = self.place.to_px.as_coeffs();
            let mid = (self.place.to_px * middle.to_point()).y;
            let reach = (along * far[0]).abs() + (down * far[1]).abs();
            let row = |y: f64| (y + self.phase.1 as f64) / self.step as f64 - 0.5;
            let (top, bottom) = (row(mid - reach).floor(), row(mid + reach).ceil());
            if bottom - top <= MOST_ROWS {
                (top as i64..=bottom as i64).filter_map(|y| self.span(y, middle, far)).map(|[first, last]| last - first + 1.0).sum()
            } else {
                // So many rows that the area in cell units is close enough.
                sheet.size.x * sheet.size.y / (side * side)
            }
        };
        // The painted cells come from the same spans, so bounds full of paint leave none clear.
        let painted: u64 = (0..self.h).filter_map(|y| Some(self.painted(y, self.span(y as i64, middle, far)?))).sum();
        if all.is_finite() { (all.round().clamp(0.0, MOST_CLEAR) as u64).saturating_sub(painted) } else { 0 }
    }

    /// The first and the last cell of row `y`, which may lie beyond the raster, whose centers are
    /// within `far` of `middle`, a point relative to the object's center, along each document axis.
    fn span(&self, y: i64, middle: Vec2, far: [f64; 2]) -> Option<[f64; 2]> {
        if far[0] < 0.0 || far[1] < 0.0 {
            return None;
        }
        let step = self.step as f64;
        let mid = |v: f64, phase: usize| (v + 0.5) * step - phase as f64;
        let start = self.place.to_rel * Point::new(mid(0.0, self.phase.0), mid(y as f64, self.phase.1)) - middle;
        let [a, b, ..] = self.place.to_rel.as_coeffs();
        let (mut first, mut last) = (f64::NEG_INFINITY, f64::INFINITY);
        for (from, next, far) in [(start.x, a * step, far[0]), (start.y, b * step, far[1])] {
            if next.abs() > 1e-12 * self.cell() {
                let (s, t) = ((-far - from) / next, (far - from) / next);
                (first, last) = (first.max(s.min(t)), last.min(s.max(t)));
            } else if from.abs() > far {
                return None;
            }
        }
        let (first, last) = (first.ceil(), last.floor());
        (first.is_finite() && last.is_finite() && first <= last).then_some([first, last])
    }

    /// How many cells of the raster's row `y` from `first` to `last` hold paint.
    fn painted(&self, y: usize, [first, last]: [f64; 2]) -> u64 {
        if last < 0.0 {
            return 0;
        }
        let (start, end) = ((first.max(0.0) as usize).min(self.w), (last as usize).saturating_add(1).min(self.w));
        let cells = self.solid.get(y * self.w + start..y * self.w + end).unwrap_or_default();
        cells.iter().filter(|s| **s).count() as u64
    }

    /// The tones below which `black` (0..1) of the object's painted bounds lies and above which `white`
    /// of them lies, for [`Self::stretch`]; what the object leaves clear of them counts as white,
    /// and paint an earlier effect laid beyond them, such as a shadow, counts with the object.
    /// A share of 0 leaves that end of the tones as it is, and all of a tone goes along with any
    /// part of it, but white never turns black. `None` for an object of a single tone.
    pub(super) fn levels(&self, space: &PixelSpace, black: f64, white: f64) -> Option<[f32; 2]> {
        if self.plain {
            return None;
        }
        let mut count = [0u64; 256];
        self.each(|_, _, i| count[usize::from(brightest(self.rgb[i]))] += 1);
        let painted: u64 = count.iter().sum();
        if painted == 0 {
            return None;
        }
        let clear = self.clear(space);
        count[255] += clear;
        let all = painted + clear;
        // The tone of the cell that has `below` darker cells before it.
        let tone = |below: u64| {
            let mut left = below.min(all - 1);
            count
                .iter()
                .position(|n| {
                    if left < *n {
                        true
                    } else {
                        left -= n;
                        false
                    }
                })
                .unwrap_or(255)
        };
        // How many cells lie before the last one in a share, counted from the share's end of the
        // tones: a share that ends with a tone takes none of the next.
        let before = |s: f64| ((s.clamp(0.0, 1.0) * all as f64 - 1e-6).ceil() as u64).saturating_sub(1);
        let low = if black > 0.0 { tone(before(black)).min(254) } else { 0 };
        let high = if white > 0.0 { tone(all.saturating_sub(before(white) + 1)) } else { 255 };
        Some([low as f32, high as f32])
    }

    /// Stretch the tones so that `low` becomes black and `high` as light as its hue allows,
    /// keeping each color's hue. Where the two shares meet, `low` and all below it turn black.
    pub(super) fn stretch(&mut self, [low, high]: [f32; 2]) {
        let range = (high - low).max(1.0);
        for c in &mut self.rgb {
            let v = f32::from(brightest(*c));
            *c = toned(*c, 255.0 * (v - low) / range);
        }
    }

    /// Paint the grid's colors on the pixels, each keeping its coverage. Between the cells'
    /// centers they blend.
    pub(super) fn paint(&self, px: &mut [[u8; 4]]) {
        let step = self.step as f32;
        let near = |v: usize, phase: usize| {
            let t = ((v + phase) as f32 + 0.5) / step - 0.5;
            (t.floor() as isize, t - t.floor())
        };
        self.place.each(px, |x, y, p| {
            if p[3] == 0 {
                return;
            }
            let c = if self.step == 1 {
                self.holds(x as isize, y as isize).map(|i| self.rgb[i].map(f32::from))
            } else {
                let ((i, fx), (j, fy)) = (near(x, self.phase.0), near(y, self.phase.1));
                let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
                for (j, ky) in [(j, 1.0 - fy), (j + 1, fy)] {
                    for (i, kx) in [(i, 1.0 - fx), (i + 1, fx)] {
                        if let Some(i) = self.holds(i, j) {
                            n += kx * ky;
                            for (s, v) in sum.iter_mut().zip(self.rgb[i]) {
                                *s += f32::from(v) * kx * ky;
                            }
                        }
                    }
                }
                (n > 1e-3).then(|| sum.map(|s| s / n))
            };
            // A pixel with too little paint around it keeps its own color.
            if let Some(c) = c {
                let a = f32::from(p[3]);
                let [r, g, b] = c.map(|v| (v * a / 255.0).round().min(a) as u8);
                *p = [r, g, b, p[3]];
            }
        });
    }

    /// The color of cell `i` moved by `d` (document units): that of the painted cell nearest to
    /// there on the way back. Beyond the raster the cells on its edge repeat.
    pub(super) fn moved(&self, i: usize, d: Vec2) -> [u8; 3] {
        let v = (self.place.to_px * d.to_point() - self.place.to_px * Point::ORIGIN) / self.step as f64;
        let (x, y) = ((i % self.w) as f64, (i / self.w) as f64);
        let clamp = |v: f64, n: usize| v.round().clamp(0.0, n.saturating_sub(1) as f64) as isize;
        let mut k = 1.0;
        while v.is_finite() && k > 0.1 {
            if let Some(j) = self.holds(clamp(x + k * v.x, self.w), clamp(y + k * v.y, self.h)) {
                return self.rgb[j];
            }
            k -= 0.25;
        }
        self.rgb[i]
    }
}

/// The brightest channel.
pub(super) fn brightest(c: [u8; 3]) -> u8 {
    c[0].max(c[1]).max(c[2])
}

/// `c` darkened or lightened until its brightest channel is `tone` (0..255), its hue kept; black
/// turns gray.
pub(super) fn toned(c: [u8; 3], tone: f32) -> [u8; 3] {
    let (tone, m) = (tone.clamp(0.0, 255.0), brightest(c));
    if m == 0 { [byte(tone); 3] } else { c.map(|v| byte(f32::from(v) * tone / f32::from(m))) }
}

/// `v` rounded to 0..255.
pub(super) fn byte(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// How many cells of a window hold each value, channel by channel, by value and by sixteens.
struct Tally<const N: usize> {
    fine: [[u32; 256]; N],
    coarse: [[u32; 16]; N],
    n: u32,
}

impl<const N: usize> Default for Tally<N> {
    fn default() -> Self {
        Self { fine: [[0; 256]; N], coarse: [[0; 16]; N], n: 0 }
    }
}

impl<const N: usize> Tally<N> {
    /// Count a cell in, or out again.
    fn add(&mut self, c: [u8; N], add: bool) {
        let step = |n: &mut u32| *n = if add { *n + 1 } else { n.saturating_sub(1) };
        for ((fine, coarse), v) in self.fine.iter_mut().zip(&mut self.coarse).zip(c) {
            step(&mut fine[usize::from(v)]);
            step(&mut coarse[usize::from(v >> 4)]);
        }
        step(&mut self.n);
    }

    /// Each channel's value of rank `rank` (0..1).
    fn rank(&self, rank: f64) -> [u8; N] {
        let below = (rank * f64::from(self.n.saturating_sub(1))).round() as u32;
        std::array::from_fn(|c| {
            let mut left = below;
            let mut pass = |n: &u32| {
                let found = left < *n;
                if !found {
                    left -= n;
                }
                found
            };
            let sixteen = self.coarse[c].iter().position(&mut pass).unwrap_or(15);
            let first = sixteen * 16;
            (first + self.fine[c][first..first + 16].iter().position(&mut pass).unwrap_or(15)) as u8
        })
    }
}
