//! Flat patches of paint with crisp borders, for the filters that repaint an object in dabs (Dry
//! Brush, Fresco, Paint Daubs, Palette Knife, Sponge and Watercolor). Built from textbook window
//! operations: the darkest and lightest tone, a tone by its rank, the commonest tone and the mean
//! of a window around each pixel.
//!
//! A window reads only pixels the object covers, and not those its outline runs through, so nothing
//! outside the object or the raster enters the result. Window sizes are in document units
//! ([`PixelSpace::px`]) and at least a pixel; the time per pixel hardly depends on them.

use std::collections::VecDeque;

use craft_geom::Point;

use super::pixelate::Place;
use super::texture::{premultiply, straight};
use super::{Channels, PixelSpace};

/// How much wider (points) than a dab the window is whose median decides its colour
/// ([`Canvas::dab`]).
pub(super) const JUDGE: f64 = 2.0;

/// One value (0..255) per pixel.
pub(super) type Plane = Vec<u8>;

/// The alpha (0..255) a pixel needs for its colour to be read: 8 bits hold that of a fainter one in
/// fewer than 16 steps.
pub(super) const FAINT: u8 = 16;

/// How many rectangles make up a large round window.
const STEPS: usize = 12;

/// The shape of a window: rectangles that together cover it, each by its first and last column and
/// its first and last row around the pixel.
type Window = Vec<((isize, isize), (isize, isize))>;

/// How far `v` lies above `from`, as a share (0..1) of `range`.
pub(super) fn share(v: f32, from: f32, range: f32) -> f32 {
    ((v - from) / range).clamp(0.0, 1.0)
}

/// The object's straight colours, a plane per channel, and the pixels a window reads.
pub(super) struct Canvas {
    pub(super) w: usize,
    pub(super) h: usize,
    /// The size of a pixel in document units.
    unit: f64,
    pub(super) colour: [Plane; 3],
    /// The pixels a window reads. The straight colour of a faint pixel, or of one an outline runs
    /// through, is rounded too much to read: it is repainted from the others.
    covered: Vec<bool>,
    /// The mean alpha (1..255) of those pixels; 255 without any.
    alpha: f32,
    /// What the colours are: light, or some of a CMYK object's inks, which are painted apart.
    channels: Channels,
    /// How many pixels of the object's painted bounds show the paper: it counts as white among its
    /// tones.
    paper: u64,
}

impl Canvas {
    /// `px`, `w` × `h`, opened for painting; `None` without a usable size or pixel grid, or with
    /// nothing in it to paint. Art that is faint all over opens too, with no pixel for a window to
    /// read: solid art elsewhere, which a crop may leave out, must not decide whether it is painted.
    pub(super) fn new(px: &[[u8; 4]], w: usize, h: usize, space: &PixelSpace) -> Option<Self> {
        if !(space.px.is_finite() && space.px > 0.0) || w == 0 || h == 0 || px.len() != w * h || px.iter().all(|p| p[3] == 0) {
            return None;
        }
        let colours: Vec<[u8; 3]> = px.iter().map(|p| straight(*p).map(|v| (v * 255.0).round() as u8)).collect();
        let colour = [0, 1, 2].map(|c| colours.iter().map(|p| p[c]).collect());
        let alpha: Plane = px.iter().map(|p| p[3]).collect();
        // Count paper within the painted bounds. Without finite bounds or a usable placement,
        // count no paper.
        let sheet = space.on_paint();
        let paper = Place::new(&sheet, w, h).filter(|_| sheet.size.is_finite()).map_or(0, |place| {
            let inside = (sheet.size.x / space.px * (sheet.size.y / space.px)).abs();
            // A pixel counts as far as it lies inside the bounds, and a faint one no more than it covers.
            let (half, reach) = (0.5 * sheet.size, 0.5 * space.px);
            let overlap = |at: f64, half: f64| (((at + reach).min(half) - (at - reach).max(-half)) / space.px).clamp(0.0, 1.0);
            let within = |k: usize| {
                let q = place.at(k % w, k / w);
                overlap(q.x, half.x) * overlap(q.y, half.y)
            };
            let part = |a: u8| if a >= FAINT { 1.0 } else { f64::from(a) / 255.0 };
            let painted: f64 = alpha.iter().enumerate().filter(|(_, a)| **a > 0).map(|(k, a)| part(*a).min(within(k))).sum();
            (inside - painted).clamp(0.0, 1e15) as u64
        });
        let mut art = Canvas { w, h, unit: space.px, colour, covered: vec![true; w * h], alpha: 255.0, channels: space.channels, paper };
        // An outline runs where the coverage falls steeply around a pixel that covers less than a
        // neighbour does.
        let next = vec![((-1, 1), (-1, 1))];
        let (low, high) = (art.darkest(&alpha, &next), art.lightest(&alpha, &next));
        art.covered =
            alpha.iter().zip(low.iter().zip(&high)).map(|(own, (low, high))| *own >= FAINT && (own == high || high - low < high / 4)).collect();
        let read = art.covered.iter().filter(|c| **c).count();
        if read > 0 {
            let sum: u64 = alpha.iter().zip(&art.covered).map(|(a, covered)| u64::from(*a) * u64::from(*covered)).sum();
            art.alpha = sum as f32 / read as f32;
        }
        Some(art)
    }

    /// Which pixels a window reads: not clear or faint ones, nor those an outline runs through.
    pub(super) fn covered(&self) -> &[bool] {
        &self.covered
    }

    /// Whether the colours are the black ink of a CMYK object. Marks that darken go in its other
    /// inks: in both, they would darken twice.
    pub(super) fn black_ink(&self) -> bool {
        self.channels == Channels::KPlane
    }

    /// Which pixels of a CMYK object's coloured inks have none of them: paper, or black ink alone.
    /// No pixel of other channels is.
    pub(super) fn bare(&self) -> Vec<bool> {
        let coloured = self.channels == Channels::CmyPlane;
        let [c, m, y] = &self.colour;
        c.iter().zip(m).zip(y).map(|((c, m), y)| coloured && [*c, *m, *y] == [255; 3]).collect()
    }

    /// The colours painted back over `px`, whose coverage stays.
    pub(super) fn paint(&self, px: &mut [[u8; 4]]) {
        let [r, g, b] = &self.colour;
        for (((p, r), g), b) in px.iter_mut().zip(r).zip(g).zip(b) {
            if p[3] > 0 {
                *p = premultiply([*r, *g, *b].map(|v| f32::from(v) / 255.0), f32::from(p[3]) / 255.0);
            }
        }
    }

    /// `length` (document units) in whole pixels, at least 1.
    fn pixels(&self, length: f64) -> usize {
        // A window wider than twice the raster reads no more than one that wide.
        (length / self.unit).round().clamp(1.0, (2 * self.w.max(self.h) + 1) as f64) as usize
    }

    /// A square window `side` (document units) wide.
    pub(super) fn square(&self, side: f64) -> Window {
        let side = span(self.pixels(side));
        vec![(side, side)]
    }

    /// A square window that reaches `radius` (document units) to every side, and at least to the
    /// pixels next to each.
    pub(super) fn block(&self, radius: f64) -> Window {
        let r = self.pixels(radius) as isize;
        vec![((-r, r), (-r, r))]
    }

    /// `plane` without the light marks that are narrower than `window`. Wider ones stay in place.
    pub(super) fn without_light(&self, plane: &[u8], window: &Window) -> Plane {
        self.lightest(&self.darkest(plane, window), &mirrored(window))
    }

    /// `plane` without the dark marks that are narrower than `window`. Wider ones stay in place.
    pub(super) fn without_dark(&self, plane: &[u8], window: &Window) -> Plane {
        self.darkest(&self.lightest(plane, window), &mirrored(window))
    }

    /// [`Self::disc`], with at least the pixels next to each in it.
    pub(super) fn neighbours(&self, radius: f64) -> Window {
        self.disc(radius.max(self.unit))
    }

    /// A round window `radius` (document units) in radius. One of many pixels has an outline of
    /// [`STEPS`] steps in each quarter.
    pub(super) fn disc(&self, radius: f64) -> Window {
        let r = (radius / self.unit).clamp(0.0, (self.w.max(self.h) + 1) as f64);
        let n = r.floor() as usize;
        let mut heights: Vec<usize> = if n < STEPS {
            (0..=n).collect()
        } else {
            (0..STEPS).map(|i| (r * ((i as f64 + 0.5) / STEPS as f64 * std::f64::consts::FRAC_PI_2).sin()).floor() as usize).collect()
        };
        // The tallest and narrowest rectangle first.
        heights.reverse();
        let mut window: Window = vec![];
        for tall in heights {
            let wide = (r * r - (tall * tall) as f64).max(0.0).sqrt().floor() as isize;
            if window.last().is_none_or(|(across, _)| across.1 < wide) {
                let tall = tall as isize;
                window.push(((-wide, wide), (-tall, tall)));
            }
        }
        window
    }

    /// The largest channel of each pixel: how light its colour is, whatever its hue.
    pub(super) fn tone(&self) -> Plane {
        let [r, g, b] = &self.colour;
        r.iter().zip(g).zip(b).map(|((r, g), b)| *r.max(g).max(b)).collect()
    }

    /// Give each pixel the tone `tone` (0..255 for its index) and keep its hue. A pixel that is
    /// nearly black has no hue to keep, and is lightened towards grey.
    pub(super) fn set_tone(&mut self, tone: impl Fn(usize) -> f32) {
        for (k, own) in self.tone().into_iter().map(f32::from).enumerate() {
            let v = tone(k).clamp(0.0, 255.0);
            let hue = if v > own { (own / 16.0).min(1.0) } else { 1.0 };
            for plane in &mut self.colour {
                let scaled = f32::from(plane[k]) * v / own.max(1.0);
                plane[k] = (v + (scaled - v) * hue).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// Mix white into each pixel, as much as `share` (0..1 for its index) says.
    pub(super) fn whiten(&mut self, share: impl Fn(usize) -> f32) {
        for k in 0..self.w * self.h {
            let share = share(k).clamp(0.0, 1.0);
            for plane in &mut self.colour {
                let own = f32::from(plane[k]);
                plane[k] = (own + (255.0 - own) * share).round() as u8;
            }
        }
    }

    /// The darkest covered value of `plane` within `window` of each pixel.
    pub(super) fn darkest(&self, plane: &[u8], window: &Window) -> Plane {
        self.extreme(plane, window, 0)
    }

    /// The lightest covered value of `plane` within `window` of each pixel.
    pub(super) fn lightest(&self, plane: &[u8], window: &Window) -> Plane {
        self.extreme(plane, window, 255)
    }

    /// The darkest covered value of `plane` on the line through each pixel that reaches `half`
    /// (columns, rows) to either side; a pixel with none covered there keeps its own. The time per
    /// pixel doesn't depend on the length.
    pub(super) fn darkest_along(&self, plane: &[u8], half: (f64, f64), centre: Point) -> Plane {
        let steep = half.1.abs() > half.0.abs();
        let (far, side) = if steep { (half.1, half.0) } else { (half.0, half.1) };
        let reach = far.abs().round().clamp(0.0, self.w.max(self.h) as f64) as usize;
        let mut out = plane.to_vec();
        if reach == 0 || !far.is_finite() || !side.is_finite() {
            return out;
        }
        // Start the shifts at the object's centre. Read across in reverse on a negative slope
        // so the shifts always increase.
        let (long, wide, centre) = if steep { (self.h, self.w, centre.y) } else { (self.w, self.h, centre.x) };
        let slope = side / far;
        let rise = slope.abs();
        let offset = 0.5 - centre;
        let (offset, phase) = if offset.abs() < 1e15 {
            (offset, 0.0)
        } else {
            // Only the fractional shift matters when the centre is far from the raster.
            (0.0, if offset.is_finite() { (rise * offset).fract() } else { 0.0 })
        };
        let shift = |n: usize| (rise * (n as f64 + offset) + phase + 0.5).floor();
        let shifts: Vec<isize> = (0..long).map(|n| (shift(n) - shift(0)) as isize).collect();
        let mut line = Vec::with_capacity(long);
        // The pixels of the line, by their place on it, that no darker one follows.
        let mut darkest: VecDeque<usize> = VecDeque::new();
        // As the lines move across the raster, both ends of the part inside move forward.
        let (mut first, mut end) = (0, 0);
        for start in (-shifts[long - 1]..wide as isize).rev() {
            while first < long && start + shifts[first] < 0 {
                first += 1;
            }
            while end < long && start + shifts[end] < wide as isize {
                end += 1;
            }
            line.clear();
            line.extend(shifts[first..end].iter().enumerate().map(|(n, shift)| {
                let n = first + n;
                let across = (start + shift) as usize;
                let across = if slope < 0.0 { wide - 1 - across } else { across };
                if steep { n * self.w + across } else { across * self.w + n }
            }));
            let read = |n: usize| plane[line[n]];
            darkest.clear();
            let reach = reach.min(line.len().saturating_sub(1));
            for n in 0..line.len() + reach {
                if n < line.len() && self.covered[line[n]] {
                    while darkest.back().is_some_and(|last| read(*last) >= read(n)) {
                        darkest.pop_back();
                    }
                    darkest.push_back(n);
                }
                let Some(at) = n.checked_sub(reach).filter(|at| *at < line.len()) else { continue };
                while darkest.front().is_some_and(|first| first + reach < at) {
                    darkest.pop_front();
                }
                if let Some(v) = darkest.front().map(|first| read(*first)) {
                    out[line[at]] = v;
                }
            }
        }
        out
    }

    /// [`Self::darkest`] of the values with the bits of `flip` turned: 255 finds the lightest.
    fn extreme(&self, plane: &[u8], window: &Window, flip: u8) -> Plane {
        // 255 loses to every covered value.
        let read: Plane = plane.iter().zip(&self.covered).map(|(v, c)| if *c { v ^ flip } else { 255 }).collect();
        let mut out = self.smallest(&read, window);
        // 255 is also what a window with nothing covered in it finds: the pixel, which isn't covered
        // either, then keeps its own value.
        let unsure = out.iter().zip(&self.covered).any(|(o, covered)| *o == 255 && !covered);
        let found = unsure.then(|| self.smallest(&self.covered.iter().map(|c| if *c { 0 } else { 255 }).collect::<Plane>(), window));
        for (k, o) in out.iter_mut().enumerate() {
            *o = if found.as_ref().is_some_and(|f| f[k] != 0) { plane[k] } else { *o ^ flip };
        }
        out
    }

    /// The smallest value of `plane` within `window` of each pixel.
    fn smallest(&self, plane: &[u8], window: &Window) -> Plane {
        let mut out = vec![255u8; plane.len()];
        let mut line = vec![255u8; plane.len()];
        let mut last: Option<(isize, isize)> = None;
        for (across, down) in window {
            let (across, down) = (&within(*across, self.w), &within(*down, self.h));
            // Two of the last one, side by side or overlapping, make up a window up to twice as wide.
            let grown = last.filter(|(lo, hi)| across.0 <= *lo && across.1 >= *hi && across.1 - across.0 < 2 * (hi - lo + 1));
            for (from, to) in plane.chunks_exact(self.w).zip(line.chunks_exact_mut(self.w)) {
                match grown {
                    Some((lo, hi)) => widen(to, (lo - across.0) as usize, (across.1 - hi) as usize),
                    None => slide(from, across.0, across.1, to),
                }
            }
            last = Some(*across);
            slide_rows(&line, self.w, *down, &mut out);
        }
        out
    }

    /// Call `f` with each pixel's index, and the sum and the number of the covered values of
    /// `plane` in the window from column `across.0` to `across.1` and row `down.0` to `down.1`.
    fn sums(&self, plane: &[u8], across: (isize, isize), down: (isize, isize), mut f: impl FnMut(usize, u64, u32)) {
        let (w, h) = (self.w, self.h);
        let mut columns = vec![(0u32, 0u32); w];
        walk(h, down, |y, step| {
            let row = |y: usize| plane[y * w..(y + 1) * w].iter().zip(&self.covered[y * w..(y + 1) * w]);
            match step {
                Step::Enter(at) => {
                    for (c, (v, covered)) in columns.iter_mut().zip(row(at)) {
                        *c = (c.0 + u32::from(*v) * u32::from(*covered), c.1 + u32::from(*covered));
                    }
                }
                Step::Leave(at) => {
                    for (c, (v, covered)) in columns.iter_mut().zip(row(at)) {
                        *c = (c.0 - u32::from(*v) * u32::from(*covered), c.1 - u32::from(*covered));
                    }
                }
                Step::Here => {
                    let (mut sum, mut n) = (0u64, 0u32);
                    walk(w, across, |x, step| match step {
                        Step::Enter(at) => (sum, n) = (sum + u64::from(columns[at].0), n + columns[at].1),
                        Step::Leave(at) => (sum, n) = (sum - u64::from(columns[at].0), n - columns[at].1),
                        Step::Here => f(y * w + x, sum, n),
                    });
                }
            }
        });
    }

    /// The mean of the covered values of `plane` in a square window `side` (document units) wide.
    pub(super) fn mean(&self, plane: &[u8], side: f64) -> Vec<f32> {
        let mut out: Vec<f32> = plane.iter().map(|v| f32::from(*v)).collect();
        let window = span(self.pixels(side));
        if window != (0, 0) {
            self.sums(plane, window, window, |k, sum, n| {
                if n > 0 {
                    out[k] = sum as f32 / n as f32;
                }
            });
        }
        out
    }

    /// The colours averaged over a square window `side` (document units) wide.
    pub(super) fn soften(&mut self, side: f64) {
        self.colour = [0, 1, 2].map(|c| self.mean(&self.colour[c], side).into_iter().map(|v| v.round() as u8).collect());
    }

    /// Fill `out` with what `pick` finds in the histogram of the covered values of `plane` in the
    /// `size` window (across and down, in pixels) of each pixel; a window with nothing covered
    /// in it leaves the pixel as it is.
    fn histograms(&self, plane: &[u8], size: (usize, usize), pick: impl Fn(&Histogram) -> u8) -> Plane {
        let (w, h) = (self.w, self.h);
        let (across, down) = (span(size.0), span(size.1));
        let mut out = plane.to_vec();
        if across == (0, 0) && down == (0, 0) {
            return out;
        }
        if down.1 - down.0 < COUNTED {
            // A low window: count the pixels of each column that enters or leaves it.
            for y in 0..h {
                let first = y.saturating_add_signed(down.0);
                let last = y.saturating_add_signed(down.1).min(h - 1);
                let mut window = Histogram::default();
                walk(w, across, |x, step| match step {
                    Step::Enter(at) => {
                        for k in (first * w + at..=last * w + at).step_by(w).filter(|k| self.covered[*k]) {
                            window.add(plane[k]);
                        }
                    }
                    Step::Leave(at) => {
                        for k in (first * w + at..=last * w + at).step_by(w).filter(|k| self.covered[*k]) {
                            window.remove(plane[k]);
                        }
                    }
                    Step::Here if window.n > 0 => out[y * w + x] = pick(&window),
                    Step::Here => {}
                });
            }
            return out;
        }
        // Each column's histogram over the window's rows; a window is the sum of its columns'.
        let mut columns = vec![Histogram::default(); w];
        walk(h, down, |y, step| {
            let row = |y: usize| plane[y * w..(y + 1) * w].iter().zip(&self.covered[y * w..(y + 1) * w]);
            match step {
                Step::Enter(at) => columns.iter_mut().zip(row(at)).filter(|(_, (_, c))| **c).for_each(|(h, (v, _))| h.add(*v)),
                Step::Leave(at) => columns.iter_mut().zip(row(at)).filter(|(_, (_, c))| **c).for_each(|(h, (v, _))| h.remove(*v)),
                Step::Here => {
                    let mut window = Histogram::default();
                    walk(w, across, |x, step| match step {
                        Step::Enter(at) => window.add_all(&columns[at]),
                        Step::Leave(at) => window.remove_all(&columns[at]),
                        Step::Here if window.n > 0 => out[y * w + x] = pick(&window),
                        Step::Here => {}
                    });
                }
            }
        });
        out
    }

    /// The value of `plane` that `share` (0..1) of a window's covered values are darker than: 0.5
    /// is their median. The window is `size` (across and down, document units).
    pub(super) fn rank(&self, plane: &[u8], size: (f64, f64), share: f64) -> Plane {
        self.histograms(plane, (self.pixels(size.0), self.pixels(size.1)), |window| window.rank(share))
    }

    /// The colours by their rank in a window (see [`Self::rank`]), each channel for itself.
    pub(super) fn ranked(&self, size: (f64, f64), share: f64) -> [Plane; 3] {
        [0, 1, 2].map(|c| self.rank(&self.colour[c], size, share))
    }

    /// The median color in a square window `side` points wide, widened by one pixel if even.
    pub(super) fn centered_median(&self, side: f64) -> [Plane; 3] {
        let side = self.pixels(side) | 1;
        [0, 1, 2].map(|c| self.histograms(&self.colour[c], (side, side), |window| window.rank(0.5)))
    }

    /// The commonest covered value of `plane` in a square window `side` (document units) wide, the
    /// darkest of them when several are as common.
    pub(super) fn commonest(&self, plane: &[u8], side: f64) -> Plane {
        let side = self.pixels(side);
        self.histograms(plane, (side, side), |window| {
            let most = window.counts.iter().fold(0, |a, b| a.max(*b));
            window.counts.iter().position(|n| *n == most).unwrap_or(0) as u8
        })
    }

    /// Repaint in dabs `side` wide: each pixel takes the darkest or the lightest colour around it,
    /// whichever is nearer the median colour `judge` wide, so tones that ran into each other meet
    /// at a crisp border. Each channel is the darkest or lightest by itself, so two hues mix where
    /// they meet. The colours are first averaged over `soft`. All in document units.
    pub(super) fn dab(&mut self, soft: f64, side: f64, judge: f64) {
        let median = self.ranked((judge, judge), 0.5);
        self.soften(soft);
        let window = self.square(side);
        let dark = [0, 1, 2].map(|c| self.darkest(&self.colour[c], &window));
        let light = [0, 1, 2].map(|c| self.lightest(&self.colour[c], &window));
        for k in 0..self.w * self.h {
            let far = |from: &[Plane; 3]| (0..3).map(|c| u32::from(median[c][k].abs_diff(from[c][k]))).sum::<u32>();
            let from = if far(&dark) <= far(&light) { &dark } else { &light };
            for (plane, from) in self.colour.iter_mut().zip(from) {
                plane[k] = from[k];
            }
        }
    }

    /// Exaggerate each pixel's difference from its four neighbours a document unit away (a pixel
    /// where those are larger) by `amount`.
    pub(super) fn sharpen(&mut self, amount: f64) {
        let (w, h) = (self.w, self.h);
        let far = self.pixels(1.0);
        // Neighbours that are farther away than a unit differ by more.
        let amount = (amount * (1.0 / self.unit).min(1.0)) as f32;
        if amount <= 0.0 {
            return;
        }
        self.colour = [0, 1, 2].map(|c| {
            let plane = &self.colour[c];
            let mut out = plane.clone();
            for (k, o) in out.iter_mut().enumerate() {
                let (x, y) = (k % w, k / w);
                let own = f32::from(plane[k]);
                let at = |inside: bool, k: usize| if inside && self.covered[k] { f32::from(plane[k]) } else { own };
                let around = at(x >= far, k.saturating_sub(far))
                    + at(x + far < w, (k + far).min(w * h - 1))
                    + at(y >= far, k.saturating_sub(far * w))
                    + at(y + far < h, (k + far * w).min(w * h - 1));
                *o = (own + amount * (own - around / 4.0)).round().clamp(0.0, 255.0) as u8;
            }
            out
        });
    }

    /// How far apart rounding alone sets the tones of a single colour.
    fn rounding(&self) -> f32 {
        2.0 * 255.0 / self.alpha
    }

    /// The tones that the shares `at` (0..1) of the object's tones `tone` are darker than. The paper
    /// that shows inside its bounds counts as white. Where the coloured inks of a CMYK object are
    /// missing, which may be paper or black ink, they don't count. `None` when no pixel counts: then
    /// nothing tells how dark the object is.
    fn shares(&self, tone: &[u8], at: [f64; 2]) -> Option<[f32; 2]> {
        let mut counts = [0u64; 256];
        for ((v, covered), bare) in tone.iter().zip(&self.covered).zip(self.bare()) {
            counts[usize::from(*v)] += u64::from(*covered && !bare);
        }
        let read: u64 = counts.iter().sum();
        if read == 0 {
            return None;
        }
        counts[255] += self.paper;
        let all = read + self.paper;
        Some(at.map(|share| {
            let mut left = ((all as f64 * share.clamp(0.0, 1.0)) as u64).min(all - 1);
            counts
                .iter()
                .position(|n| {
                    let here = *n > left;
                    left = left.saturating_sub(*n);
                    here
                })
                .unwrap_or(255) as f32
        }))
    }

    /// How much light (0..255) the tones `tone` gain at Highlight Area `area` (0..20): none in the
    /// darker part of the object, and rising to white in its lightest. A larger area starts darker
    /// and reaches white sooner. The object's black ink gains none.
    pub(super) fn highlights(&self, tone: &[u8], area: f64) -> impl Fn(f32) -> f32 + use<> {
        let area = area.clamp(0.0, 20.0);
        // Without a tone to measure, none gains any.
        let [lo, hi] = self.shares(tone, [0.60 - 0.028 * area, 0.98 - 0.033 * area]).unwrap_or([255.0; 2]);
        // Opaque colours are exact; rounding in a translucent one must not light up as speckles.
        let lo = lo + (self.rounding() - 2.0).max(0.0);
        let (range, black_ink) = ((hi - lo).max(1.0), self.black_ink());
        move |v| if black_ink { 0.0 } else { ((v - lo) / range).clamp(0.0, 1.0) * 255.0 }
    }

    /// A table that turns the darkest `dark` (0..1) of the object's tones black and the lightest
    /// `light` white, and spreads those between. A tone that fills all between is among the darkest,
    /// unless one of its color's channels is at full strength, as in white and red. One plate of a CMYK object doesn't tell whether
    /// its tone is dark beside the rest, so there it stays (see [`Self::stretch`]), and in the
    /// object's screen colours too, which show what the plates print.
    pub(super) fn crush(&self, tone: &[u8], dark: f64, light: f64) -> [f32; 256] {
        if self.channels != Channels::Rgb {
            return self.stretch(tone, dark, light);
        }
        let Some([lo, hi]) = self.shares(tone, [dark, 1.0 - light]) else { return unchanged() };
        // Opaque colours are exact; a translucent one's rounding must not leave light speckles.
        let floor = lo + (self.rounding() - 2.0).max(0.0);
        std::array::from_fn(|v| {
            let v = v as f32;
            if v <= floor && v < 255.0 { 0.0 } else { ((v - lo).max(1.0) * 255.0 / (hi - lo).max(1.0)).min(255.0) }
        })
    }

    /// A table that spreads the object's tones over the whole range: the darkest `dark` (0..1) of
    /// them turn black, the lightest `light` white. A tone that fills all between stays, as do those
    /// no farther from it than rounding sets them. All stay when no pixel's tone can be measured.
    ///
    /// The inks of a CMYK object are painted apart, and one plate doesn't tell how light the object
    /// is: the black ink stays.
    pub(super) fn stretch(&self, tone: &[u8], dark: f64, light: f64) -> [f32; 256] {
        if self.black_ink() {
            return unchanged();
        }
        let Some([lo, hi]) = self.shares(tone, [dark, 1.0 - light]) else { return unchanged() };
        let rounding = self.rounding();
        let strength = |range: f32| ((range - rounding) / 32.0).clamp(0.0, 1.0);
        let between = strength(hi - lo);
        std::array::from_fn(|v| {
            let v = v as f32;
            if v < lo {
                v * (1.0 - between.max(strength(lo - v)))
            } else if v > hi {
                v + (255.0 - v) * between.max(strength(v - hi))
            } else {
                v + ((v - lo) * 255.0 / (hi - lo).max(1.0) - v) * between
            }
        })
    }
}

/// The table of tones that leaves each as it is.
fn unchanged() -> [f32; 256] {
    std::array::from_fn(|v| v as f32)
}

/// Windows lower than this many pixels are counted pixel by pixel, higher ones column by column.
const COUNTED: isize = 14;

/// How many of each value (0..255) a window holds.
#[derive(Clone)]
struct Histogram {
    counts: [u32; 256],
    /// The counts of 16 neighbouring values together.
    groups: [u32; 16],
    /// How many values there are.
    n: u32,
}

impl Default for Histogram {
    fn default() -> Self {
        Histogram { counts: [0; 256], groups: [0; 16], n: 0 }
    }
}

impl Histogram {
    fn add(&mut self, v: u8) {
        self.counts[usize::from(v)] += 1;
        self.groups[usize::from(v / 16)] += 1;
        self.n += 1;
    }

    fn remove(&mut self, v: u8) {
        self.counts[usize::from(v)] -= 1;
        self.groups[usize::from(v / 16)] -= 1;
        self.n -= 1;
    }

    fn add_all(&mut self, other: &Histogram) {
        self.counts.iter_mut().zip(&other.counts).for_each(|(a, b)| *a += b);
        self.groups.iter_mut().zip(&other.groups).for_each(|(a, b)| *a += b);
        self.n += other.n;
    }

    fn remove_all(&mut self, other: &Histogram) {
        self.counts.iter_mut().zip(&other.counts).for_each(|(a, b)| *a -= b);
        self.groups.iter_mut().zip(&other.groups).for_each(|(a, b)| *a -= b);
        self.n -= other.n;
    }

    /// The value that `share` (0..1) of the values are darker than.
    fn rank(&self, share: f64) -> u8 {
        let mut left = ((f64::from(self.n) * share.clamp(0.0, 1.0)) as u32).min(self.n.saturating_sub(1));
        let mut group = 0;
        while group < 15 && self.groups[group] <= left {
            left -= self.groups[group];
            group += 1;
        }
        let mut v = 16 * group;
        while v < 255 && self.counts[v] <= left {
            left -= self.counts[v];
            v += 1;
        }
        v as u8
    }
}

/// The first and last offset of a window `n` pixels wide around a pixel.
fn span(n: usize) -> (isize, isize) {
    let lo = -((n / 2) as isize);
    (lo, lo + n as isize - 1)
}

/// `window` turned by half a turn: one an even number of pixels wide reaches farther to one side.
fn mirrored(window: &Window) -> Window {
    window.iter().map(|((left, right), (top, bottom))| ((-right, -left), (-bottom, -top))).collect()
}

/// A window's offsets without those that lie outside a line of `n` pixels from each of them, so that
/// what [`slide`] and [`slide_rows`] set aside is no more than three times the line.
pub(super) fn within((lo, hi): (isize, isize), n: usize) -> (isize, isize) {
    let far = n.saturating_sub(1) as isize;
    (lo.clamp(-far, far), hi.clamp(-far, far))
}

/// What [`walk`] reports.
enum Step {
    /// The value at this index enters the window.
    Enter(usize),
    /// The value at this index leaves the window.
    Leave(usize),
    /// The window is complete for the current position.
    Here,
}

/// Slide the window from `lo` to `hi` along positions `0..n`, calling `f` with the position and the
/// values that enter and leave.
fn walk(n: usize, (lo, hi): (isize, isize), mut f: impl FnMut(usize, Step)) {
    let inside = |i: isize| usize::try_from(i).ok().filter(|i| *i < n);
    for i in 0..n {
        let at = i as isize;
        if i == 0 {
            for k in (lo..hi).filter_map(inside) {
                f(0, Step::Enter(k));
            }
        } else if let Some(k) = inside(at + lo - 1) {
            f(i, Step::Leave(k));
        }
        if let Some(k) = inside(at + hi) {
            f(i, Step::Enter(k));
        }
        f(i, Step::Here);
    }
}

/// The smallest value of `row` from `lo` to `hi` columns around each column, into `out`. The time
/// doesn't depend on the width: the row is cut into blocks as wide as the window, and a window is
/// the end of one block and the start of the next.
fn slide(row: &[u8], lo: isize, hi: isize, out: &mut [u8]) {
    let k = (hi - lo + 1).max(1) as usize;
    if k == 1 && lo == 0 {
        out.copy_from_slice(row);
        return;
    }
    let read = |j: usize| usize::try_from(j as isize + lo).ok().and_then(|i| row.get(i)).copied().unwrap_or(255);
    let mut start: Vec<u8> = (0..row.len() + k - 1).map(read).collect();
    let mut end = start.clone();
    for block in start.chunks_mut(k) {
        for i in 1..block.len() {
            block[i] = block[i].min(block[i - 1]);
        }
    }
    for block in end.chunks_mut(k) {
        for i in (1..block.len()).rev() {
            block[i - 1] = block[i - 1].min(block[i]);
        }
    }
    for (x, o) in out.iter_mut().enumerate() {
        *o = end[x].min(start[x + k - 1]);
    }
}

/// Turn the smallest value of a window around each column into that of one `left` columns farther to
/// the left and `right` to the right, together no more than the window is wide.
fn widen(line: &mut [u8], left: usize, right: usize) {
    let own = line.to_vec();
    // A window around a column outside the line holds nothing more than the first or last one does.
    for (x, o) in line.iter_mut().enumerate() {
        *o = own[x.saturating_sub(left)].min(own[(x + right).min(own.len() - 1)]);
    }
}

/// Lower each value of `out` to the smallest of `plane`, whose rows are `w` wide, from `lo` to `hi`
/// rows around it. Works as [`slide`] does, a whole row at a time.
fn slide_rows(plane: &[u8], w: usize, (lo, hi): (isize, isize), out: &mut [u8]) {
    let h = plane.len() / w;
    let lower = |to: &mut [u8], from: &[u8]| to.iter_mut().zip(from).for_each(|(a, b)| *a = (*a).min(*b));
    let k = (hi - lo + 1).max(1) as usize;
    if k <= 8 {
        for (y, to) in out.chunks_exact_mut(w).enumerate() {
            for y in (lo..=hi).filter_map(|dy| y.checked_add_signed(dy)).filter(|y| *y < h) {
                lower(to, &plane[y * w..(y + 1) * w]);
            }
        }
        return;
    }
    let mut start = vec![255u8; (h + k - 1) * w];
    for (j, to) in start.chunks_exact_mut(w).enumerate() {
        if let Some(y) = usize::try_from(j as isize + lo).ok().filter(|y| *y < h) {
            to.copy_from_slice(&plane[y * w..(y + 1) * w]);
        }
    }
    let mut end = start.clone();
    for block in start.chunks_mut(k * w) {
        for i in 1..block.len() / w {
            let (above, row) = block.split_at_mut(i * w);
            lower(&mut row[..w], &above[(i - 1) * w..]);
        }
    }
    for block in end.chunks_mut(k * w) {
        for i in (1..block.len() / w).rev() {
            let (row, below) = block.split_at_mut(i * w);
            lower(&mut row[(i - 1) * w..], &below[..w]);
        }
    }
    for (y, to) in out.chunks_exact_mut(w).enumerate() {
        lower(to, &end[y * w..(y + 1) * w]);
        lower(to, &start[(y + k - 1) * w..(y + k) * w]);
    }
}
