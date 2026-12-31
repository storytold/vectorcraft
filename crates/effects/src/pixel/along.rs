//! Windows over a [`Field`]: the mean and the median along lines in any direction, and the greatest
//! and the least value in a square. The time per pixel doesn't grow with the window.

use craft_geom::{Point, Vec2};

use super::pixelate::Place;
use super::sketch_relief::{Bounds, Field};
use super::{transpose, window_max};

/// Run `f` on every line of pixels of a `w` × `h` raster in the direction `dir` (pixels). Each pixel
/// lies on one line, which steps aside at the same places from the pixel at `origin`, however the
/// raster is cropped.
fn each_line(w: usize, h: usize, dir: Vec2, origin: Point, mut f: impl FnMut(&[usize])) {
    let steep = dir.y.abs() > dir.x.abs();
    let (long, short, slope, from) = if steep { (h, w, dir.x / dir.y, origin.y) } else { (w, h, dir.y / dir.x, origin.x) };
    let slope = if slope.is_finite() { slope } else { 0.0 };
    let from = if from.is_finite() { from.floor() } else { 0.0 };
    let at = |i: usize| ((i as f64 - from) * slope).round();
    // How far each pixel of a line lies aside from its first: ever farther to one side.
    let aside: Vec<isize> = (0..long).map(|i| (at(i) - at(0)) as isize).collect();
    let (Some(least), Some(most)) = (aside.iter().min(), aside.iter().max()) else { return };
    let mut line = Vec::with_capacity(long);
    for first in -most..short as isize - least {
        // The part of the line that lies in the raster.
        let (above, below) = (|v: &isize| first + v < 0, |v: &isize| first + v < short as isize);
        let part = if slope < 0.0 {
            aside.partition_point(|v| !below(v))..aside.partition_point(|v| !above(v))
        } else {
            aside.partition_point(above)..aside.partition_point(below)
        };
        line.clear();
        line.extend(part.map(|i| {
            let j = (first + aside[i]) as usize;
            if steep { i * w + j } else { j * w + i }
        }));
        if !line.is_empty() {
            f(&line);
        }
    }
}

/// How many of each value (0..255) a window holds, and its median.
struct Tally {
    counts: [u32; 256],
    all: u32,
    /// The median, and how many values are less.
    middle: usize,
    below: u32,
}

impl Tally {
    fn new() -> Self {
        Self { counts: [0; 256], all: 0, middle: 0, below: 0 }
    }

    fn add(&mut self, v: u8) {
        self.counts[usize::from(v)] += 1;
        self.all += 1;
        self.below += u32::from(usize::from(v) < self.middle);
    }

    fn remove(&mut self, v: u8) {
        self.counts[usize::from(v)] -= 1;
        self.all -= 1;
        self.below -= u32::from(usize::from(v) < self.middle);
    }

    /// The median of the values, the lesser of the two in the middle of an even number of them.
    fn median(&mut self) -> f32 {
        let rank = self.all.saturating_sub(1) / 2;
        while self.below > rank {
            self.middle -= 1;
            self.below -= self.counts[self.middle];
        }
        while self.middle < 255 && self.below + self.counts[self.middle] <= rank {
            self.below += self.counts[self.middle];
            self.middle += 1;
        }
        self.middle as f32 / 255.0
    }
}

impl Field {
    /// The mean of the values on the line through each pixel that reaches `half` (document units) to
    /// either side. Without `bounds` the line ends at the raster's sides; with them it is as in
    /// [`Self::median_along`].
    pub(super) fn mean_along(&self, half: Vec2, place: &Place, bounds: Option<&Bounds>) -> Field {
        let mut out = self.v.clone();
        let (dir, longest) = self.line(half, place);
        let mut inside = Vec::new();
        each_line(self.w, self.h, dir, place.to_px * Point::ZERO, |whole| {
            let line = self.within(whole, place, bounds, &mut inside);
            let (mut from, mut to, mut sum) = (0, 0, 0.0f64);
            for (k, at) in line.iter().enumerate() {
                let reach = if bounds.is_some() { longest.min(k).min(line.len() - 1 - k) } else { longest };
                while to <= (k + reach).min(line.len() - 1) {
                    sum += f64::from(self.v[line[to]]);
                    to += 1;
                }
                while from + reach < k {
                    sum -= f64::from(self.v[line[from]]);
                    from += 1;
                }
                out[*at] = (sum / (to - from) as f64) as f32;
            }
        });
        Field { v: out, w: self.w, h: self.h }
    }

    /// The median of the values (0..1, in steps of 1/255) on the line through each pixel that reaches
    /// `half` (document units) to either side. Near the sides of `bounds` the line is shorter, but as
    /// long on both sides, so it leaves an even gradient as it is there too. The values past them
    /// stay.
    pub(super) fn median_along(&self, half: Vec2, place: &Place, bounds: &Bounds) -> Field {
        let tones: Vec<u8> = self.v.iter().map(|v| (v * 255.0).round() as u8).collect();
        let mut out = self.v.clone();
        let (dir, reach) = self.line(half, place);
        let mut inside = Vec::new();
        each_line(self.w, self.h, dir, place.to_px * Point::ZERO, |whole| {
            let line = self.within(whole, place, Some(bounds), &mut inside);
            let (mut from, mut to, mut window) = (0, 0, Tally::new());
            for (k, at) in line.iter().enumerate() {
                let reach = reach.min(k).min(line.len() - 1 - k);
                while to <= k + reach {
                    window.add(tones[line[to]]);
                    to += 1;
                }
                while from < k - reach {
                    window.remove(tones[line[from]]);
                    from += 1;
                }
                out[*at] = window.median();
            }
        });
        Field { v: out, w: self.w, h: self.h }
    }

    /// The part of `line` that lies in `bounds`, kept in `inside`, or all of it without them.
    fn within<'a>(&self, line: &'a [usize], place: &Place, bounds: Option<&Bounds>, inside: &'a mut Vec<usize>) -> &'a [usize] {
        let Some(bounds) = bounds else { return line };
        inside.clear();
        inside.extend(line.iter().copied().filter(|k| bounds.reaches(place.at(k % self.w, k / self.w))));
        inside
    }

    /// `half` (document units) in pixels, and how many pixels a line along it reaches to either side.
    fn line(&self, half: Vec2, place: &Place) -> (Vec2, usize) {
        let [a, b, c, d, _, _] = place.to_px.as_coeffs();
        let dir = Vec2::new(a * half.x + c * half.y, b * half.x + d * half.y);
        // Pixels too small to count along the line: each window holds its own pixel only.
        if !dir.is_finite() {
            return (Vec2::ZERO, 0);
        }
        // A window wider than the raster holds no more than one as wide.
        (dir, dir.x.abs().max(dir.y.abs()).round().min(self.w.max(self.h) as f64) as usize)
    }

    /// The greatest value in the square window that reaches `reach` pixels to every side.
    pub(super) fn highest(&self, reach: f64) -> Field {
        let reach = reach.round().clamp(0.0, self.w.max(self.h) as f64) as usize;
        let mut v = self.v.clone();
        if reach == 0 || v.is_empty() {
            return Field { v, w: self.w, h: self.h };
        }
        let mut tmp = vec![0.0; v.len()];
        for (len, other) in [(self.w, self.h), (self.h, self.w)] {
            for (row, out) in v.chunks_exact(len).zip(tmp.chunks_exact_mut(len)) {
                window_max(row, reach, out);
            }
            transpose(&tmp, &mut v, len, other);
        }
        Field { v, w: self.w, h: self.h }
    }

    /// The least value in the square window that reaches `reach` pixels to every side.
    pub(super) fn lowest(&self, reach: f64) -> Field {
        let flip = |f: Field| Field { v: f.v.into_iter().map(|v| -v).collect(), w: f.w, h: f.h };
        flip(flip(self.clone()).highest(reach))
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, Vec2};

    use super::super::pixelate::Place;
    use super::super::tests_relief::space;
    use super::{Bounds, Field, each_line};

    const W: usize = 23;
    const H: usize = 17;

    /// The bounds of an object that covers a `w` × `h` raster.
    fn full(w: usize, h: usize, place: &Place) -> Bounds {
        Bounds::new(&vec![[0, 0, 0, 255]; w * h], w, place).unwrap()
    }

    fn field() -> Field {
        Field { v: (0..W * H).map(|k| ((k * 7919) % 251) as f32 / 255.0).collect(), w: W, h: H }
    }

    /// The mean of the values of `f` up to `n` pixels from pixel `k` along (`dx`, `dy`), and their
    /// median, which reads as far to one side as to the other.
    fn window(f: &Field, k: usize, n: isize, (dx, dy): (isize, isize)) -> (f32, f32) {
        let inside = |i: isize| {
            let x = (k % W).checked_add_signed(i * dx).filter(|x| *x < W)?;
            let y = (k / W).checked_add_signed(i * dy).filter(|y| *y < H)?;
            Some(f.v[y * W + x])
        };
        let all: Vec<f32> = (-n..=n).filter_map(inside).collect();
        let mut v: Vec<f32> = (0..=n).map_while(|i| Some([inside(-i)?, inside(i)?])).flatten().skip(1).collect();
        v.sort_by(f32::total_cmp);
        (all.iter().sum::<f32>() / all.len() as f32, v[(v.len() - 1) / 2])
    }

    #[test]
    fn lines_visit_every_pixel_once() {
        // A raster of one row takes no longer for its length.
        for (w, h) in [(W, H), (200_000, 1), (1, 200_000)] {
            for dir in [Vec2::new(1.0, 1.0), Vec2::new(-1.0, 1.0), Vec2::new(3.0, -1.0), Vec2::new(0.4, 2.0), Vec2::new(0.0, 1.0), Vec2::ZERO] {
                for origin in [Point::ZERO, Point::new(-7.5, 1e12)] {
                    let mut seen = vec![0u8; w * h];
                    each_line(w, h, dir, origin, |line| {
                        for k in line {
                            seen[*k] += 1;
                        }
                    });
                    assert_eq!(seen, vec![1; w * h], "{w} x {h}, {dir:?}, {origin:?}");
                }
            }
        }
    }

    /// Values weighted by coverage have the same mean with clear pixels around them and without.
    #[test]
    fn a_weighted_mean_ignores_clear_pixels_around() {
        let (f, pad, half) = (field(), 9, Vec2::new(6.0, 6.0));
        let (w, h) = (W + 2 * pad, H + 2 * pad);
        let of = |k: usize| Some(((k % w).checked_sub(pad)?, (k / w).checked_sub(pad)?)).filter(|(x, y)| *x < W && *y < H);
        let plane = |value: &dyn Fn(usize) -> f32| Field { v: (0..w * h).map(|k| of(k).map_or(0.0, |(x, y)| value(y * W + x))).collect(), w, h };
        let place = Place::new(&space(w, h), w, h).unwrap();
        let [sums, cover] = [plane(&|k| f.v[k]), plane(&|_| 1.0)].map(|p| p.mean_along(half, &place, None));
        let tight = f.mean_along(half, &Place::new(&space(W, H), W, H).unwrap(), None);
        for (k, tight) in tight.v.iter().enumerate() {
            let i = (k / W + pad) * w + k % W + pad;
            let padded = sums.v[i] / cover.v[i];
            assert!((padded - tight).abs() < 1e-5, "{k}: {padded} {tight}");
        }
    }

    /// The line's window ends at the object's bounds, and what lies past them stays.
    #[test]
    fn windows_in_bounds_leave_a_gradient_alone() {
        let (w, h) = (40, 40);
        let place = Place::new(&space(w, h), w, h).unwrap();
        let shown = |k: usize| (8..32).contains(&(k % w)) && (8..32).contains(&(k / w));
        let px: Vec<[u8; 4]> = (0..w * h).map(|k| if shown(k) { [0, 0, 0, 255] } else { [0; 4] }).collect();
        let f = Field { v: (0..w * h).map(|k| (4 * (k % w).clamp(8, 31)) as f32 / 255.0).collect(), w, h };
        let (half, bounds) = (Vec2::new(8.0, 8.0), Bounds::new(&px, w, &place).unwrap());
        for out in [f.median_along(half, &place, &bounds), f.mean_along(half, &place, Some(&bounds))] {
            for (k, (a, b)) in out.v.iter().zip(&f.v).enumerate() {
                assert!((a - b).abs() < 1e-5, "{k}: {a} {b}");
            }
        }
    }

    #[test]
    fn windows_along_a_line_match_a_scan_of_each() {
        let (f, place) = (field(), Place::new(&space(W, H), W, H).unwrap());
        for (dx, dy) in [(1, 0), (0, 1), (1, 1), (1, -1)] {
            // The longest window is wider than the raster.
            for n in [0, 1, 4, 60] {
                let half = Vec2::new(dx as f64, dy as f64) * n as f64;
                let (mean, median) = (f.mean_along(half, &place, None), f.median_along(half, &place, &full(W, H, &place)));
                for k in 0..W * H {
                    let want = window(&f, k, n, (dx, dy));
                    assert!((mean.v[k] - want.0).abs() < 1e-5, "mean {k} {n} ({dx}, {dy}): {} {want:?}", mean.v[k]);
                    assert!((median.v[k] - want.1).abs() < 1e-5, "median {k} {n} ({dx}, {dy}): {} {want:?}", median.v[k]);
                }
            }
        }
    }

    #[test]
    fn a_line_of_no_finite_length_holds_its_own_pixel() {
        let (f, place) = (field(), Place::new(&space(W, H), W, H).unwrap());
        for half in [Vec2::new(f64::INFINITY, 1.0), Vec2::new(1.0, f64::NAN)] {
            assert_eq!(f.mean_along(half, &place, None).v, f.v, "{half:?}");
        }
    }

    #[test]
    fn a_square_window_holds_its_extremes() {
        let f = field();
        for reach in [0usize, 1, 3, 40] {
            let (high, low) = (f.highest(reach as f64), f.lowest(reach as f64));
            for k in 0..W * H {
                let near = |i: usize| (i % W).abs_diff(k % W) <= reach && (i / W).abs_diff(k / W) <= reach;
                let v: Vec<f32> = (0..W * H).filter(|i| near(*i)).map(|i| f.v[i]).collect();
                assert_eq!(high.v[k], v.iter().copied().fold(0.0, f32::max), "highest {k} {reach}");
                assert_eq!(low.v[k], v.iter().copied().fold(1.0, f32::min), "lowest {k} {reach}");
            }
        }
    }

    /// A slanted line steps aside at the same pixels of the document however the raster is cropped.
    #[test]
    fn a_slanted_line_follows_the_document() {
        let (f, half) = (field(), Vec2::new(4.0, 1.7));
        let place = Place::new(&space(W, H), W, H).unwrap();
        let whole = f.median_along(half, &place, &full(W, H, &place));
        // Two columns fewer on the left.
        let cut = Field { v: (0..(W - 2) * H).map(|k| f.v[k / (W - 2) * W + k % (W - 2) + 2]).collect(), w: W - 2, h: H };
        let mut moved = space(W, H);
        moved.to_doc = craft_geom::Affine::translate((2.0, 0.0));
        moved.center = Point::new(W as f64 / 2.0, H as f64 / 2.0);
        let place = Place::new(&moved, W - 2, H).unwrap();
        let cut = cut.median_along(half, &place, &full(W - 2, H, &place));
        for k in (0..(W - 2) * H).filter(|k| k % (W - 2) >= 4) {
            assert_eq!(cut.v[k], whole.v[k / (W - 2) * W + k % (W - 2) + 2], "{k}");
        }
    }
}
