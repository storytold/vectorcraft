//! The colors of thin art: strokes and small lettering too narrow to have a flat inside.

use std::collections::HashSet;

use super::unmix::Px;

type Rgb = [f64; 3];

/// The widest a stroke may be, in pixels. A wider one has a flat inside.
const WIDEST: isize = 5;

/// The ground starts within this many pixels of the first one that stands off from a stroke.
const SOFT_EDGE: isize = 3;

/// How far (in RGB) a stroke's color is from the ground on either side.
const GROUND_APART: f64 = 48.0;

/// The least cosine between the ways from a stroke's color to the ground on its two sides. A pixel
/// between two grounds is their blend, and points opposite ways.
const SAME_SIDE: f64 = -0.3;

/// A color this close (in RGB) to a known one is that color.
const KNOWN_APART: f64 = 25.0;

/// How far (in RGB) a pixel may lie off the line between two colors and still be a blend of them.
const BLEND_OFF: f64 = 20.0;

/// Known colors within this many pixels of a stroke can blend into it.
const BESIDE: usize = 4;

/// How far (in RGB) sharpening can push the edge of a color past it, away from the ground.
const OVERSHOOT: f64 = 60.0;

/// How far a JPEG can push the brightness of a color past itself beside an edge, as a share of the step
/// in brightness at the edge.
const RINGING: f64 = 0.25;

/// The most of a pixel's hue that a JPEG can take from the colors beside it, when it keeps the hue of
/// four pixels as one.
const SMEARED: f64 = 0.5;

/// About how many pixels of a color are looked at for ringing.
const RINGS: usize = 200;

/// How far apart (in RGB) the pixels of one stroke color may be.
const ONE_COLOR: f64 = 32.0;

/// How strongly pixel values bend against the light they stand for.
const GAMMA: f64 = 2.2;

/// A stroke at full strength runs on in one color for this many times its width, and at least for
/// [`LEAST`] pixels.
const LONG: isize = 4;

/// The fewest pixels that make a color.
const LEAST: usize = 8;

/// The least share of a noisy image that makes a color, the share that solid colors need as well.
const LEAST_SHARE: f64 = 0.001;

/// A stroke this many pixels from a gradient or nearer can be a part of it.
const AWAY: usize = 12;

/// How far from a stroke its color reaches, in pixels.
const NEAR_STROKE: usize = 2;

/// The least share of its color that a stroke's middle holds.
const THINNEST: f64 = 0.2;

/// The most noise, in RGB steps, that is allowed for.
const MAX_NOISE: f64 = 16.0;

/// The most stroke pixels that are grouped into colors.
const SAMPLE: usize = 3000;

/// The most groups of stroke pixels that are looked at.
const MAX_GROUPS: usize = 12;

fn dist2(a: Rgb, b: Rgb) -> f64 {
    dot(sub(a, b), sub(a, b))
}

fn dot(a: Rgb, b: Rgb) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: Rgb, b: Rgb) -> Rgb {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The middle one of `values` in order (0 when there are none).
fn median(mut values: Vec<f64>) -> f64 {
    let middle = values.len() / 2;
    if middle < values.len() { *values.select_nth_unstable_by(middle, f64::total_cmp).1 } else { 0.0 }
}

/// Where `c` lies along the line from `a` to `b` (0 at `a`, 1 at `b`), and its squared distance from
/// the line.
fn along(c: Rgb, a: Rgb, b: Rgb) -> (f64, f64) {
    let (ab, ac) = (sub(b, a), sub(c, a));
    let t = dot(ac, ab) / dot(ab, ab).max(1e-9);
    (t, dist2(ac, ab.map(|v| t * v)))
}

/// The light that the pixel values `v` stand for, 0 to 255 as well.
fn light(v: Rgb) -> Rgb {
    v.map(|k| (k / 255.0).max(0.0).powf(GAMMA) * 255.0)
}

/// The pixel values that stand for `light`.
fn pixel_values(light: Rgb) -> Rgb {
    light.map(|k| (k / 255.0).max(0.0).powf(1.0 / GAMMA) * 255.0)
}

/// The squared distance from `c` to the nearest blend of `a` and `b`.
fn off_blend2(c: Rgb, a: Rgb, b: Rgb) -> f64 {
    match along(c, a, b) {
        (t, _) if t <= 0.0 => dist2(c, a),
        (t, _) if t >= 1.0 => dist2(c, b),
        (_, d) => d,
    }
}

/// The same, whether the pixel values were blended or the light they stand for.
fn off_any_blend2(c: Rgb, a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (light(a), light(b));
    let t = along(light(c), la, lb).0.clamp(0.0, 1.0);
    let mix = pixel_values([0, 1, 2].map(|k| la[k] + t * (lb[k] - la[k])));
    off_blend2(c, a, b).min(dist2(c, mix))
}

/// Whether `c` lies within `off2` (squared) of a mix of three of `colors`, whether the pixel values
/// were blended or the light they stand for.
fn mix_of_three(c: Rgb, colors: &[Rgb], off2: f64) -> bool {
    // A step of light changes a dark pixel value more than a bright one. Each channel counts by how much
    // the value `c` has there changes, so that the nearest mix in light is about the nearest in values.
    let slope = c.map(|k| (k.max(16.0) / 255.0).powf(1.0 - GAMMA));
    let weighed = |v: Rgb| {
        let l = light(v);
        [0, 1, 2].map(|k| l[k] * slope[k])
    };
    let lights: Vec<Rgb> = colors.iter().map(|q| weighed(*q)).collect();
    let of_light = |mix: Rgb| dist2(c, pixel_values([0, 1, 2].map(|k| mix[k] / slope[k]))) < off2;
    mixes_of_three(c, colors).any(|mix| dist2(c, mix) < off2) || mixes_of_three(weighed(c), &lights).any(of_light)
}

/// For every three of `colors`, the point on their plane nearest to `c`, where that is a mix of them.
fn mixes_of_three(c: Rgb, colors: &[Rgb]) -> impl Iterator<Item = Rgb> + '_ {
    pairs(colors).flat_map(move |(a, b)| {
        colors.iter().filter_map(move |&o| {
            // The weights of `a`, `b` and `o` nearest to `c`, on the plane of the three.
            let (u, v, p) = (sub(a, o), sub(b, o), sub(c, o));
            let (uu, uv, vv, pu, pv) = (dot(u, u), dot(u, v), dot(v, v), dot(p, u), dot(p, v));
            let det = uu * vv - uv * uv;
            if det < 1.0 {
                return None;
            }
            let (s, t) = ((pu * vv - pv * uv) / det, (pv * uu - pu * uv) / det);
            (s >= 0.0 && t >= 0.0 && s + t <= 1.0).then(|| [0, 1, 2].map(|k| o[k] + s * u[k] + t * v[k]))
        })
    })
}

/// The brightness of `c`, and how far each channel lies from it (the hue).
fn split(c: Rgb) -> (f64, Rgb) {
    let y = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    (y, c.map(|k| k - y))
}

/// The squared distance from `c` to a mix of `a` and `b` whose brightness and hue are blended each on
/// its own, as where a JPEG keeps the hue of four pixels as one. A mix past black or full strength is
/// cut off there.
fn off_smear2(c: Rgb, a: Rgb, b: Rgb) -> f64 {
    let ((yc, hc), (ya, ha), (yb, hb)) = (split(c), split(a), split(b));
    let (low, high) = (ya.min(yb), ya.max(yb));
    let dark = yc - yc.clamp(low, high);
    let whole = 3.0 * dark * dark + off_blend2(hc, ha, hb);
    let uncut: Vec<usize> = (0..3).filter(|&k| c[k] > 1.0 && c[k] < 254.0).collect();
    if uncut.is_empty() || uncut.len() == 3 {
        return whole;
    }
    let cut = (0..=16).map(|i| {
        let hue = [0, 1, 2].map(|k| ha[k] + f64::from(i) / 16.0 * (hb[k] - ha[k]));
        let y = uncut.iter().map(|&k| c[k] - hue[k]).sum::<f64>() / uncut.len() as f64;
        dist2(c, hue.map(|h| (h + y.clamp(low, high)).clamp(0.0, 255.0)))
    });
    cut.fold(whole, f64::min)
}

/// The squared distance from `c` to what a JPEG makes of the color `q` beside the colors `around`: its
/// brightness rings past itself, away from theirs, by up to [`RINGING`] of the step between them, and up
/// to [`SMEARED`] of its hue is theirs. A color past black or full strength is cut off there.
fn off_ring2(c: Rgb, q: Rgb, around: &[Rgb]) -> f64 {
    let (y, hue) = split(q);
    // How far `q` lies above the darkest color around, and below the brightest.
    let (up, down) = around.iter().map(|o| y - split(*o).0).fold((0.0f64, 0.0f64), |(up, down), d| (up.max(d), down.min(d)));
    let mixes = around.iter().flat_map(|o| {
        let other = split(*o).1;
        (0..=4).map(move |i| [0, 1, 2].map(|k| hue[k] + SMEARED * f64::from(i) / 4.0 * (other[k] - hue[k])))
    });
    let rung = mixes.flat_map(|mix| {
        (0..=16).map(move |i| {
            let y = y + RINGING * (down + f64::from(i) / 16.0 * (up - down));
            mix.map(|k| (k + y).clamp(0.0, 255.0))
        })
    });
    rung.map(|r| dist2(c, r)).fold(f64::MAX, f64::min)
}

/// Every pair of `colors`.
fn pairs(colors: &[Rgb]) -> impl Iterator<Item = (Rgb, Rgb)> + '_ {
    colors.iter().enumerate().flat_map(|(i, a)| colors.iter().skip(i + 1).map(|b| (*a, *b)))
}

/// The color of an opaque pixel.
fn opaque_color(p: &Px) -> Rgb {
    [0, 1, 2].map(|k| f64::from(p[k]) / f64::from(p[3]) * 255.0)
}

/// A pixel in the middle of a thin stroke, with the color on either side of the stroke.
#[derive(Clone, Copy)]
struct Core {
    x: usize,
    y: usize,
    color: Rgb,
    ground: Rgb,
    /// Whether the pixel is as strong as the stroke's color, with nothing beside it that thins it.
    full: bool,
}

/// What lies across a thin stroke.
struct Across {
    /// The mean of the two sides.
    ground: Rgb,
    sides: [Rgb; 2],
    /// The sum of how far each pixel across the stroke is from the ground.
    sum: Rgb,
    /// How many pixels across the stroke is.
    wide: isize,
    /// Whether both sides are transparent, so that the stroke's edges fade and keep its color.
    clear: bool,
}

struct Image<'a> {
    pix: &'a [Px],
    w: usize,
    h: usize,
    /// The known color each pixel is close to, as an index; `u8::MAX` for none.
    known: Vec<u8>,
}

impl<'a> Image<'a> {
    fn new(pix: &'a [Px], w: usize, h: usize, palette: &[Rgb]) -> Self {
        let closest = |p: &Px| {
            let c = opaque_color(p);
            let (i, d) = palette.iter().enumerate().map(|(i, q)| (i, dist2(c, *q))).min_by(|a, b| a.1.total_cmp(&b.1))?;
            (d < KNOWN_APART.powi(2)).then_some(i as u8)
        };
        Image { pix, w, h, known: pix.iter().map(|p| if p[3] > 0.98 { closest(p).unwrap_or(u8::MAX) } else { u8::MAX }).collect() }
    }

    /// The color of the pixel at (`x`, `y`), `None` where it is not opaque.
    fn at(&self, x: usize, y: usize) -> Option<Rgb> {
        self.pix.get(y * self.w + x).filter(|p| p[3] > 0.98).map(opaque_color)
    }

    /// The pixel `k` steps of `way` from (`x`, `y`): `None` outside the image, `Some(None)` where it
    /// is not opaque.
    fn step(&self, x: usize, y: usize, way: (isize, isize), k: isize) -> Option<Option<Rgb>> {
        let (x, y) = (x.checked_add_signed(k * way.0)?, y.checked_add_signed(k * way.1)?);
        (x < self.w && y < self.h).then(|| self.at(x, y))
    }

    /// The same, `None` as well where the pixel is not close to a known color.
    fn known_step(&self, x: usize, y: usize, way: (isize, isize), k: isize) -> Option<Rgb> {
        let q = self.step(x, y, way, k)??;
        let (x, y) = (x.checked_add_signed(k * way.0)?, y.checked_add_signed(k * way.1)?);
        self.known.get(y * self.w + x).is_some_and(|n| *n != u8::MAX).then_some(q)
    }

    /// Whether the pixels within `r` of (`x`, `y`) are all close to the known color `k`.
    fn all_known(&self, x: usize, y: usize, r: usize, k: u8) -> bool {
        (y - r..=y + r).all(|yy| (x - r..=x + r).all(|xx| self.known.get(yy * self.w + xx) == Some(&k)))
    }

    /// How uneven the flat colors are beside their edges, where JPEG speckle and the rings of
    /// sharpening lie: each pixel's step to the neighbor that differs most from it, exceeded by a
    /// quarter of the pixels.
    fn noise(&self) -> f64 {
        let mut steps = Vec::new();
        for y in 2..self.h.saturating_sub(2) {
            for x in 2..self.w.saturating_sub(2) {
                let Some(&k) = self.known.get(y * self.w + x).filter(|k| **k != u8::MAX) else { continue };
                if !self.all_known(x, y, 1, k) || self.all_known(x, y, 2, k) {
                    continue;
                }
                let Some(c) = self.at(x, y) else { continue };
                let beside = [self.at(x - 1, y), self.at(x + 1, y), self.at(x, y - 1), self.at(x, y + 1)];
                steps.push(beside.into_iter().flatten().map(|q| dist2(q, c)).fold(0.0, f64::max));
            }
        }
        steps.sort_by(f64::total_cmp);
        steps.get(steps.len() * 3 / 4).map_or(0.0, |d| d.sqrt().min(MAX_NOISE))
    }

    /// What lies across the thin stroke whose middle is at (`x`, `y`), if there is one: at most
    /// [`WIDEST`] pixels across, with the pixel the farthest of them from the ground. The ground is a
    /// known color, past the pixels the stroke's soft edge blends. Where speckle hides it (`noisy`),
    /// the first pixel that stands off from the stroke will do.
    fn across(&self, x: usize, y: usize, c: Rgb, noisy: bool) -> Option<Across> {
        [(1, 0), (0, 1), (1, 1), (1, -1)].into_iter().find_map(|way| {
            // How many steps away the stroke ends on one side, the ground there, and the steps to it.
            let side = |s: isize| {
                let (end, first) = (1..=WIDEST).find_map(|k| match self.step(x, y, way, s * k) {
                    None => Some(None),
                    Some(Some(q)) if dist2(q, c) < GROUND_APART.powi(2) => None,
                    Some(q) => Some(Some((k, q))),
                })??;
                if first.is_none() {
                    return Some((end, None, end));
                }
                match (end..end + SOFT_EDGE).find_map(|k| Some((k, self.known_step(x, y, way, s * k)?))) {
                    Some((k, q)) => Some((end, Some(q), k)),
                    None => noisy.then_some((end, first, end)),
                }
            };
            let ((before, a, from), (after, b, to)) = (side(-1)?, side(1)?);
            if before + after > WIDEST + 1 {
                return None;
            }
            let ground = match (a, b) {
                (Some(a), Some(b)) => {
                    let (u, v) = (sub(a, c), sub(b, c));
                    if dot(u, v) < SAME_SIDE * (dot(u, u) * dot(v, v)).sqrt() {
                        return None;
                    }
                    [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0)
                }
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => [255.0; 3],
            };
            let far = dist2(c, ground).sqrt() + 2.0;
            let middle = (1 - before..after).all(|k| self.step(x, y, way, k).flatten().is_none_or(|q| dist2(q, ground).sqrt() <= far));
            let pixels = (-from..=to).filter_map(|k| self.step(x, y, way, k).flatten());
            let sum = pixels.fold([0.0; 3], |sum, q| [0, 1, 2].map(|k| sum[k] + q[k] - ground[k]));
            let (sides, wide) = ([a.unwrap_or(ground), b.unwrap_or(ground)], before + after - 1);
            middle.then_some(Across { ground, sides, sum, wide, clear: a.is_none() && b.is_none() })
        })
    }

    /// The colors of `palette` that at least two of the pixels around (`x`, `y`) are close to.
    fn beside(&self, x: usize, y: usize, palette: &[Rgb]) -> Vec<Rgb> {
        let mut counts = vec![0u32; palette.len()];
        for yy in y.saturating_sub(BESIDE)..(y + BESIDE + 1).min(self.h) {
            for xx in x.saturating_sub(BESIDE)..(x + BESIDE + 1).min(self.w) {
                if let Some(n) = self.known.get(yy * self.w + xx).and_then(|k| counts.get_mut(usize::from(*k))) {
                    *n += 1;
                }
            }
        }
        palette.iter().zip(counts).filter(|(_, n)| *n >= 2).map(|(c, _)| *c).collect()
    }

    /// Whether the pixel and its four neighbors are one color.
    fn flat(&self, x: usize, y: usize, c: Rgb) -> bool {
        [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().all(|way| self.step(x, y, way, 1).flatten().is_some_and(|q| dist2(q, c) < 100.0))
    }

    /// Where the squares wider than a stroke end that hold only flat pixels within `off2` (squared) of `c`
    /// and close to no known color. None when at least half of them are of one color, as in solid art.
    fn shaded_areas(&self, c: Rgb, off2: f64) -> Vec<(usize, usize)> {
        // The side of the largest such square that ends at each pixel of the row above and of this row.
        let (mut above, mut row) = (vec![0; self.w + 1], vec![0; self.w + 1]);
        let (mut ends, mut colors): (Vec<(usize, usize)>, Vec<Rgb>) = (Vec::new(), Vec::new());
        for y in 0..self.h {
            let (mut left, mut corner) = (0, 0);
            for (x, (up, side)) in above.iter().skip(1).zip(row.iter_mut().skip(1)).enumerate() {
                let near = self.at(x, y).filter(|q| self.known.get(y * self.w + x) == Some(&u8::MAX) && dist2(*q, c) < off2);
                let of_color = near.is_some_and(|q| self.flat(x, y, q));
                *side = if of_color { 1 + left.min(corner).min(*up) } else { 0 };
                (left, corner) = (*side, *up);
                if let Some(q) = near.filter(|_| *side > WIDEST.unsigned_abs()) {
                    ends.push((x, y));
                    colors.push(q);
                }
            }
            std::mem::swap(&mut above, &mut row);
        }
        let middle = [0, 1, 2].map(|k| median(colors.iter().map(|q| q[k]).collect()));
        let solid = colors.iter().filter(|q| dist2(**q, middle) < 9.0).count();
        if 2 * solid >= colors.len() { Vec::new() } else { ends }
    }

    /// Whether at least `long` pixels in a row, this one among them, are within `off2` (squared) of `c`.
    fn runs_on(&self, x: usize, y: usize, c: Rgb, long: isize, off2: f64) -> bool {
        [(1, 0), (0, 1), (1, 1), (1, -1)].into_iter().any(|way| {
            let run = |s: isize| (1..long).take_while(|k| self.step(x, y, way, s * k).flatten().is_some_and(|q| dist2(q, c) < off2)).count();
            run(1) + run(-1) + 1 >= long.unsigned_abs()
        })
    }
}

/// The colors of thin strokes that `known` leaves out, at most `most` of them, most common first.
///
/// A stroke is found by its cross-section: a few pixels that stand off from the ground on both sides.
/// Its middle pixels count for a new color unless their color is close to a known one, or is one that
/// known colors leave there: a blend of two or three known colors beside it, or a known color thinned
/// by the ground, tinted by subpixel smoothing, or sharpened past itself. The margins widen with the
/// image's noise, and in a noisy image a color needs the share of the pixels that solid colors need, and
/// is left out when most of its pixels can be a known color that rings beside an edge ([`off_ring2`]).
pub(crate) fn thin_colours(pix: &[Px], w: usize, h: usize, known: &[[u8; 3]], most: usize) -> Vec<[u8; 3]> {
    let mut palette: Vec<Rgb> = known.iter().map(|c| c.map(f64::from)).collect();
    palette.push([255.0; 3]);
    let img = Image::new(pix, w, h, &palette);
    let noise = img.noise();
    let off2 = (BLEND_OFF + noise).powi(2);
    let one2 = (ONE_COLOR + noise).powi(2);
    let apart2 = (KNOWN_APART + 4.0 * noise.min(12.0)).powi(2);

    let mut cores: Vec<Core> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if img.known.get(y * w + x) != Some(&u8::MAX) {
                continue;
            }
            let Some(color) = img.at(x, y) else { continue };
            if palette.iter().any(|q| dist2(color, *q) < apart2) {
                continue;
            }
            let Some(Across { ground, sides, sum, wide, clear }) = img.across(x, y, color, noise >= 1.0) else { continue };
            // Neither a flat pixel nor one with nothing around it to blend with is thinned, unless its
            // color changes along the stroke, as an edge's does.
            let long = (LONG * wide).max(LEAST as isize);
            let full = (clear || img.flat(x, y, color)) && img.runs_on(x, y, color, long, 3.0 * (4.0 + noise).powi(2));
            // The whole stroke's color, as strong against the ground as the pixel's.
            let strength = (dist2(color, ground) / dot(sum, sum).max(1e-9)).sqrt();
            let whole = [0, 1, 2].map(|k| ground[k] + strength * sum[k]);
            let left_by = |q: &Rgb| {
                let thinned = [ground, sides[0], sides[1]]
                    .into_iter()
                    .any(|g| along(color, g, *q).0 < 1.0 && off_any_blend2(color, g, *q) < off2 || noise >= 1.0 && off_smear2(color, g, *q) < off2);
                let (t, d) = along(color, ground, *q);
                // Subpixel smoothing tints the two edges of a stroke in opposite colors.
                let (whole_t, whole_d) = along(whole, ground, *q);
                let tinted = whole_t > 0.0 && whole_d < off2 && d > 9.0 * whole_d;
                let sharpened = t > 1.0 && d < off2 && dist2(color, *q) < OVERSHOOT.powi(2);
                // (The ground leaves no color of its own there, also when it is named some levels off.)
                dist2(ground, *q) >= KNOWN_APART.powi(2) && (!full && (thinned || tinted) || sharpened)
            };
            let beside = img.beside(x, y, &palette);
            if palette.iter().any(left_by)
                || !full && (pairs(&beside).any(|(a, b)| off_any_blend2(color, a, b) < off2) || mix_of_three(color, &beside, off2))
            {
                continue;
            }
            cores.push(Core { x, y, color, ground, full: full || clear });
        }
    }
    let cores = joined(&cores, w, h, one2);

    let least = (LEAST_SHARE * noise.min(1.0) * (w * h) as f64).max(LEAST as f64);
    let mut groups = grouped(&cores, one2);
    groups.retain(|(color, _)| {
        let count = cores.iter().filter(|c| dist2(c.color, *color) < one2).count();
        count as f64 >= least && palette.iter().all(|q| dist2(*q, *color) >= apart2)
    });
    groups.retain(|&(color, _)| {
        let of = |c: &&Core| dist2(c.color, color) < one2;
        let count = cores.iter().filter(of).count();
        // A known color that rings past itself along an edge is no color of its own.
        if noise >= 1.0 {
            let looked_at = cores.iter().filter(of).enumerate().filter(|(i, _)| one_in(count / RINGS + 1, *i)).map(|(_, c)| c);
            let (rings, all) = looked_at.fold((0, 0), |(rings, all), c| {
                let mut around = img.beside(c.x, c.y, &palette);
                around.push(c.ground);
                (rings + usize::from(palette.iter().any(|q| off_ring2(c.color, *q, &around) < BLEND_OFF.powi(2))), all + 1)
            });
            if 2 * rings > all {
                return false;
            }
        }
        // The corner of a gradient is narrow as well, but most of its color lies in wide areas, and too
        // little of it lies away from them to make a color.
        let shaded = img.shaded_areas(color, one2);
        let cell = |x: usize, y: usize| (x / AWAY, y / AWAY);
        let cells: HashSet<(usize, usize)> = shaded.iter().map(|&(x, y)| cell(x, y)).collect();
        let away = |c: &&Core| {
            let (cx, cy) = cell(c.x, c.y);
            !(cx.saturating_sub(1)..cx + 2).any(|x| (cy.saturating_sub(1)..cy + 2).any(|y| cells.contains(&(x, y))))
        };
        shaded.len() <= count || cores.iter().filter(of).filter(away).count() as f64 >= least
    });
    // The group whose color a thinner part of its strokes left as group `i`.
    let part_of = |i: usize| {
        let &(color, ground) = groups.get(i)?;
        let of = |c: &&Core| dist2(c.color, color) < one2;
        let count = cores.iter().filter(of).count();
        // (Only the middle one of three pixels across a stroke can be told to be full.)
        let full = 4 * cores.iter().filter(of).filter(|c| c.full).count() > count;
        let whole = |o: Rgb| along(color, ground, o).0 < 1.0 && off_blend2(color, ground, o) < off2;
        groups.iter().enumerate().position(|(j, (o, _))| !full && j != i && whole(*o))
    };
    let parts: Vec<Option<usize>> = (0..groups.len()).map(part_of).collect();
    // The group that group `i` is a part of in the end, or itself. Of strokes thinned by a light and a dark
    // ground, each can be a part of the other: the most common one stands for them.
    let whole = |i: usize| {
        let next = |i: usize| parts.get(i).copied().flatten().unwrap_or(i);
        let last = (0..groups.len()).fold(i, |i, _| next(i));
        (0..groups.len()).fold((last, last), |(at, first), _| (next(at), first.min(next(at)))).1
    };
    // Each color with its place in the order: that of its most common part.
    let mut found: Vec<(usize, Rgb)> = Vec::new();
    for (i, &(color, _)) in groups.iter().enumerate() {
        if whole(i) == i && found.iter().all(|(_, q)| dist2(*q, color) >= apart2) {
            found.push(((0..i).find(|j| whole(*j) == i).unwrap_or(i), color));
        }
    }
    found.sort_by_key(|(place, _)| *place);
    found.into_iter().take(most).map(|(_, c)| c.map(|v| v.round().clamp(0.0, 255.0) as u8)).collect()
}

/// Which pixels can hold one of the colors `thin` of strokes in an uneven image: those within
/// [`NEAR_STROKE`] of a stroke that one of them left, or of a pixel closer to one of them than to every
/// color in `known` that no two known colors beside it mix to. Those closest to a known color, and close
/// to it, cannot. `None` in an even image, where speckle leaves no color that a mix with a stroke's could
/// come near.
pub(crate) fn beside_strokes(pix: &[Px], w: usize, h: usize, known: &[[u8; 3]], thin: &[[u8; 3]]) -> Option<Vec<bool>> {
    let mut palette: Vec<Rgb> = known.iter().map(|c| c.map(f64::from)).collect();
    palette.push([255.0; 3]);
    let thin: Vec<Rgb> = thin.iter().map(|c| c.map(f64::from)).collect();
    let img = Image::new(pix, w, h, &palette);
    let noise = img.noise();
    if noise < 1.0 || thin.is_empty() {
        return None;
    }
    let off2 = (BLEND_OFF + noise).powi(2);
    let nearest = |c: Rgb, of: &[Rgb]| of.iter().map(|q| dist2(c, *q)).fold(f64::MAX, f64::min);
    // Whether a stroke with pixel `c` in its middle can be a color of `thin` that the ground has thinned.
    let left_by = |c: Rgb, a: &Across| {
        let blends = |g: Rgb, q: Rgb| along(c, g, q).0 > THINNEST && off_any_blend2(c, g, q) < off2;
        thin.iter().any(|q| [a.ground, a.sides[0], a.sides[1]].into_iter().any(|g| blends(g, *q)))
    };
    let mut near = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let of_stroke = |c: Rgb| match (img.across(x, y, c, true), nearest(c, &thin) < nearest(c, &palette)) {
                (Some(_), true) => true,
                (Some(a), false) => left_by(c, &a),
                // Where two known colors meet, their mix can come close to a stroke's color.
                (None, true) => !pairs(&img.beside(x, y, &palette)).any(|(a, b)| off_any_blend2(c, a, b).min(off_smear2(c, a, b)) < off2),
                (None, false) => false,
            };
            if img.at(x, y).is_some_and(of_stroke) {
                for row in near.chunks_mut(w).skip(y.saturating_sub(NEAR_STROKE)).take(y.min(NEAR_STROKE) + NEAR_STROKE + 1) {
                    row.iter_mut().skip(x.saturating_sub(NEAR_STROKE)).take(x.min(NEAR_STROKE) + NEAR_STROKE + 1).for_each(|n| *n = true);
                }
            }
        }
    }
    let of_known2 = (KNOWN_APART + noise).powi(2);
    for (n, p) in near.iter_mut().zip(pix) {
        let c = opaque_color(p);
        *n &= p[3] <= 0.98 || nearest(c, &palette) >= of_known2.min(nearest(c, &thin));
    }
    Some(near)
}

/// The `cores` with at least two more of their color within two pixels.
fn joined(cores: &[Core], w: usize, h: usize, one2: f64) -> Vec<Core> {
    let mut index = vec![u32::MAX; if cores.is_empty() { 0 } else { w * h }];
    for (i, c) in cores.iter().enumerate() {
        if let Some(slot) = index.get_mut(c.y * w + c.x) {
            *slot = i as u32;
        }
    }
    let near = |c: &&Core| {
        let mut n = 0;
        for y in c.y.saturating_sub(2)..(c.y + 3).min(h) {
            for x in c.x.saturating_sub(2)..(c.x + 3).min(w) {
                let other = index.get(y * w + x).and_then(|i| cores.get(*i as usize));
                n += usize::from((x, y) != (c.x, c.y) && other.is_some_and(|o| dist2(o.color, c.color) < one2));
            }
        }
        n >= 2
    };
    cores.iter().filter(near).copied().collect()
}

/// Whether the `i`th of a list is picked when one in `stride` is, in a scrambled order, so that strokes
/// lying in step with the rows all get their share.
fn one_in(stride: usize, i: usize) -> bool {
    // SplitMix64.
    let z = (i as u64).wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (z ^ (z >> 31)).is_multiple_of(stride as u64)
}

/// The colors `cores` gather around, each with its ground, most common first.
fn grouped(cores: &[Core], one2: f64) -> Vec<(Rgb, Rgb)> {
    let stride = cores.len() / SAMPLE + 1;
    let mut left: Vec<Core> = cores.iter().enumerate().filter(|(i, _)| one_in(stride, *i)).map(|(_, c)| *c).collect();
    let mut groups = Vec::new();
    while groups.len() < MAX_GROUPS {
        let around = |c: &Core| left.iter().filter(|o| dist2(o.color, c.color) < one2).count();
        let Some(center) = left.iter().max_by_key(|c| around(c)).map(|c| c.color) else { break };
        let members: Vec<Core> = left.iter().filter(|c| dist2(c.color, center) < one2).copied().collect();
        if members.len() * stride < LEAST {
            break;
        }
        let color = [0, 1, 2].map(|k| median(members.iter().map(|c| c.color[k]).collect()));
        let ground = [0, 1, 2].map(|k| median(members.iter().map(|c| c.ground[k]).collect()));
        left.retain(|c| dist2(c.color, center) >= one2 && dist2(c.color, color) >= one2);
        groups.push((color, ground));
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: [u8; 3] = [60, 110, 200];

    /// A 60 × 40 image, from the opaque color of each pixel.
    fn image(f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<Px> {
        let pixel = |i: usize| {
            let c = f(i % 60, i / 60).map(|v| f32::from(v) / 255.0);
            [c[0], c[1], c[2], 1.0]
        };
        (0..60 * 40).map(pixel).collect()
    }

    /// Bars three pixels wide whose middle is a little darker than the ink at their edges, as sharpening
    /// leaves it, add no color. Bars whose middle is far darker do.
    #[test]
    fn the_rim_that_sharpening_leaves_is_no_color() {
        let bars = |rim: [u8; 3], uneven: u8| {
            image(|x, y| match x {
                24 | 26 | 34 | 36 if (4..36).contains(&y) => INK,
                25 | 35 if (4..36).contains(&y) => rim,
                _ => [255 - uneven * ((x + y) % 2) as u8; 3],
            })
        };
        for uneven in [0, 2] {
            assert!(thin_colours(&bars([25, 84, 190], uneven), 60, 40, &[INK], 8).is_empty(), "uneven by {uneven}");
            assert_eq!(thin_colours(&bars([10, 30, 70], uneven), 60, 40, &[INK], 8), vec![[10, 30, 70]], "uneven by {uneven}");
        }
    }

    /// Red on green blended as light, half and half, and yellow on red whose hue a JPEG has smeared past
    /// full strength, are no colors of their own.
    #[test]
    fn a_blend_of_light_and_a_smear_cut_off_at_full_strength_are_no_colors() {
        let (red, green, yellow) = ([210, 40, 50], [20, 140, 70], [255, 220, 0]);
        let line = |ground: [u8; 3], c: [u8; 3], uneven: u8| {
            image(|x, y| match x {
                20 | 30 => c,
                _ => ground.map(|v| v + uneven * ((x + y) % 2) as u8),
            })
        };
        assert!(thin_colours(&line(green, [154, 105, 61], 0), 60, 40, &[red, green], 8).is_empty(), "light");
        let vivid = [230, 0, 18];
        assert!(thin_colours(&line(vivid, [255, 181, 71], 2), 60, 40, &[vivid, yellow], 8).is_empty(), "smear");
    }

    /// A JPEG pushes a navy outline between orange and white darker and smears the orange's hue into it.
    /// The dark red it leaves is no color of its own. It is one in an even image, and where no orange
    /// lies beside it.
    #[test]
    fn a_known_color_that_rings_beside_an_edge_is_no_color() {
        let (navy, orange, dark) = ([43, 45, 66], [224, 122, 31], [36, 0, 0]);
        let outline = |fill: [u8; 3], uneven: u8| {
            image(|x, y| match x {
                0..8 => navy,
                20..30 => fill,
                30 | 31 => dark,
                _ => [255 - uneven * ((x + y) % 2) as u8; 3],
            })
        };
        let found = |fill: [u8; 3], uneven: u8| thin_colours(&outline(fill, uneven), 60, 40, &[navy, orange], 8);
        assert_eq!(found(orange, 2), Vec::<[u8; 3]>::new());
        assert_eq!(found(orange, 0), vec![dark], "an even image");
        assert_eq!(found([255; 3], 2), vec![dark], "no orange beside it");
    }

    /// Three dark lines down a tall uneven image, of which only the first can be a navy that rings beside
    /// orange: the dark is a color, although each row has its three pixels in the same order.
    #[test]
    fn a_color_that_rings_in_one_of_its_strokes_is_kept() {
        let (navy, orange, dark) = ([43, 45, 66], [224, 122, 31], [36, 0, 0]);
        let art = |i: usize| match (i % 60, i / 60) {
            (0..8, _) => navy,
            (20..30, _) => orange,
            (30 | 42 | 52, _) => dark,
            (x, y) => [255 - 2 * ((x + y) % 2) as u8; 3],
        };
        let pix: Vec<Px> = (0..60 * 160).map(|i| art(i).map(|v| f32::from(v) / 255.0)).map(|c| [c[0], c[1], c[2], 1.0]).collect();
        assert_eq!(thin_colours(&pix, 60, 160, &[navy, orange], 8), vec![dark]);
    }

    /// Light blue hairlines that can be thinned navy ones count for the navy, so with room for one color it
    /// is found before the green of fewer lines.
    #[test]
    fn thinner_strokes_count_for_the_color_they_are_a_part_of() {
        let (navy, thinned, green) = ([20, 30, 120], [137, 142, 187], [20, 140, 70]);
        let art = image(|x, y| match y {
            4 | 8 | 12 | 16 if (5..55).contains(&x) => thinned,
            22 | 26 if (5..55).contains(&x) => green,
            32 if (5..20).contains(&x) => navy,
            _ => [255; 3],
        });
        assert_eq!(thin_colours(&art, 60, 40, &[INK], 1), vec![navy]);
        assert_eq!(thin_colours(&art, 60, 40, &[INK], 8), vec![navy, green]);
    }

    /// Purple hairlines thinned by white and by black leave two colors, each of which can be a thinner part
    /// of the other. The one that more of the lines have is found.
    #[test]
    fn strokes_thinned_by_a_light_and_a_dark_ground_keep_a_color() {
        let (on_white, on_black) = ([163, 83, 171], [132, 53, 141]);
        let found = |whites: &[usize], blacks: &[usize]| {
            let art = image(|x, y| match y {
                y if whites.contains(&y) && (5..55).contains(&x) => on_white,
                y if blacks.contains(&y) && (5..55).contains(&x) => on_black,
                0..20 => [255; 3],
                _ => [0; 3],
            });
            thin_colours(&art, 60, 40, &[[0; 3]], 8)
        };
        assert_eq!(found(&[4, 9, 14], &[27, 33]), vec![on_white]);
        assert_eq!(found(&[6, 13], &[24, 29, 34]), vec![on_black]);
        assert_eq!(found(&[4, 9, 14], &[]), vec![on_white], "on white only");
        assert_eq!(found(&[], &[24, 29, 34]), vec![on_black], "on black only");
    }

    /// Two to twelve strokes with a pixel in each of 60 rows are all picked from: none gets less than a
    /// quarter of its share or twice as much.
    #[test]
    fn strokes_in_step_with_the_rows_are_all_picked_from() {
        for stride in 2..6 {
            for strokes in 2..13 {
                let picks: Vec<usize> = (0..strokes).map(|s| (0..60).filter(|row| one_in(stride, row * strokes + s)).count()).collect();
                let share = 60 / stride;
                let (least, most) = (picks.iter().min(), picks.iter().max());
                let even = least.is_some_and(|n| 4 * n >= share) && most.is_some_and(|n| *n < 2 * share);
                assert!(even, "one in {stride} of {strokes} strokes: {picks:?}");
            }
        }
    }

    /// Only the pixels beside a stroke can hold its color in an uneven image, and not those close to a
    /// known color or at the edge of cut-out art. In an even image nothing is said.
    #[test]
    fn a_stroke_color_reaches_only_the_pixels_beside_the_stroke() {
        let (dark, shade) = ([98, 6, 0], [150, 160, 210]);
        let art = |uneven: u8| {
            let mut pix = image(|x, y| match x {
                20 | 21 => dark,
                22 | 40..46 | 49.. => shade,
                _ => [255 - uneven * ((x + y) % 2) as u8; 3],
            });
            pix.iter_mut().enumerate().filter(|(i, _)| i % 60 >= 57).for_each(|(_, p)| *p = [0.0; 4]);
            pix
        };
        let beside = beside_strokes(&art(2), 60, 40, &[INK], &[dark]).unwrap_or_default();
        let row: Vec<usize> = (0..60).filter(|x| beside.get(20 * 60 + x) == Some(&true)).collect();
        assert_eq!(row, vec![20, 21, 22]);
        assert_eq!(beside_strokes(&art(0), 60, 40, &[INK], &[dark]), None);
        assert_eq!(beside_strokes(&art(2), 60, 40, &[INK], &[]), None);
    }

    /// A black line whose strength changes every five pixels, on transparency and as squares of an
    /// enlarged image on white, adds no gray.
    #[test]
    fn a_stroke_that_changes_along_its_length_adds_no_color() {
        for (wide, ground) in [(2, [0.0; 4]), (5, [1.0; 4])] {
            let mut pix = image(|x, _| [[40, 80, 120, 160][x / 5 % 4]; 3]);
            for (_, p) in pix.iter_mut().enumerate().filter(|(i, _)| !(20..20 + wide).contains(&(i / 60))) {
                *p = ground;
            }
            assert_eq!(thin_colours(&pix, 60, 40, &[[0; 3]], 8), Vec::<[u8; 3]>::new(), "{wide} wide");
        }
    }

    /// Orange strokes keep their color beside a few pixels of a stronger orange, which are too few to
    /// be a color where the image is a little uneven.
    #[test]
    fn a_few_stronger_pixels_do_not_take_a_color_away() {
        const ORANGE: [u8; 3] = [240, 150, 60];
        let pix: Vec<Px> = (0..200 * 200)
            .map(|i| {
                let (x, y) = (i % 200, i / 200);
                let c = match x {
                    40 | 41 | 80 | 81 if (10..190).contains(&y) => ORANGE,
                    120 | 121 if (50..62).contains(&y) => [235, 125, 10],
                    _ => [255 - 2 * ((x + y) % 2) as u8; 3],
                };
                let c = c.map(|v| f32::from(v) / 255.0);
                [c[0], c[1], c[2], 1.0]
            })
            .collect();
        assert_eq!(thin_colours(&pix, 200, 200, &[INK], 8), vec![ORANGE]);
    }

    /// Two pixel wide gray rules close to black art, on white and on transparency, and a black hairline
    /// a little off the pixel grid: the gray is a color of its own, the near black is not.
    #[test]
    fn a_rule_at_full_strength_keeps_its_color_and_a_hairline_off_the_grid_adds_none() {
        const GRAY: [u8; 3] = [128, 128, 128];
        const BLACK: [u8; 3] = [0, 0, 0];
        let ruled = |from: usize, wide: usize, rule: [u8; 3]| {
            image(|x, y| match y {
                4..15 if x > 4 => BLACK,
                _ if x > 4 && (from..from + wide).contains(&y) => rule,
                _ => [255; 3],
            })
        };
        let clear = |pix: Vec<Px>| -> Vec<Px> { pix.into_iter().map(|p| if p[0] == 1.0 { [0.0; 4] } else { p }).collect() };
        assert_eq!(thin_colours(&ruled(18, 3, GRAY), 60, 40, &[BLACK], 8), vec![GRAY], "on white");
        assert_eq!(thin_colours(&clear(ruled(18, 2, GRAY)), 60, 40, &[BLACK], 8), vec![GRAY], "on transparency");
        assert!(thin_colours(&ruled(28, 1, [20; 3]), 60, 40, &[BLACK], 8).is_empty(), "off the grid");
    }

    /// A gray rule keeps its color on a lighter gray that is known a level off.
    #[test]
    fn a_ground_named_a_level_off_it_is_not_sharpened_into_a_stroke() {
        const GRAY: [u8; 3] = [170, 170, 170];
        let rule = image(|_, y| if (18..21).contains(&y) { GRAY } else { [201; 3] });
        for named in [200, 201, 202] {
            assert_eq!(thin_colours(&rule, 60, 40, &[[named; 3]], 8), vec![GRAY], "ground named {named}");
        }
    }

    /// Gray rules at full strength keep their color beside black ones that are found with them, and on
    /// transparency a pixel or two from solid black art.
    #[test]
    fn a_rule_at_full_strength_keeps_its_color_beside_black() {
        const GRAY: [u8; 3] = [128, 128, 128];
        let rules = image(|_, y| match y {
            8..11 => GRAY,
            20..23 => [0; 3],
            _ => [255; 3],
        });
        let found = thin_colours(&rules, 60, 40, &[INK], 8);
        assert!(found.contains(&GRAY) && found.contains(&[0; 3]), "{found:?}");
        for gap in [1, 2] {
            let mut pix = image(|_, y| if y < 15 { [0; 3] } else { GRAY });
            for (_, p) in pix.iter_mut().enumerate().filter(|(i, _)| i / 60 >= 15 && !(15 + gap..17 + gap).contains(&(i / 60))) {
                *p = [0.0; 4];
            }
            assert_eq!(thin_colours(&pix, 60, 40, &[[0; 3]], 8), vec![GRAY], "{gap} from the art");
        }
    }

    /// The narrow corner of a shape adds no color when a gradient fills the shape, unless it is too
    /// speckled to be one. A solid one adds its color, and strokes do beside a square of theirs.
    #[test]
    fn the_corner_of_a_gradient_is_no_thin_stroke() {
        const TEAL: [u8; 3] = [20, 140, 130];
        let shape = |slope: usize, speckle: usize| {
            let on = |x: usize, y: usize| x >= 4 && y.abs_diff(20) < 13 && x + 3 * y.abs_diff(20) < 50;
            image(|x, y| if on(x, y) { TEAL.map(|v| v + (slope * y + speckle * ((x + y) % 2)) as u8) } else { [255; 3] })
        };
        assert_eq!(thin_colours(&shape(3, 0), 60, 40, &[INK], 8), Vec::<[u8; 3]>::new());
        assert_ne!(thin_colours(&shape(3, 12), 60, 40, &[INK], 8), Vec::<[u8; 3]>::new());
        assert_eq!(thin_colours(&shape(0, 0), 60, 40, &[INK], 8), vec![TEAL]);
        let strokes = image(|x, y| if (x % 12 < 2 && x > 6) || (x < 46 && y < 38 && x >= 22 && y >= 10) { TEAL } else { [255; 3] });
        assert_eq!(thin_colours(&strokes, 60, 40, &[INK], 8), vec![TEAL]);
    }

    /// A stroke whose color lies between white and the color of a gradient's corner is no thinner part of
    /// that corner, which adds no color itself.
    #[test]
    fn the_corner_of_a_gradient_takes_no_color_from_a_stroke() {
        const LIGHT: [u8; 3] = [150, 220, 220];
        let art = image(|x, y| match x {
            4..44 if y.abs_diff(20) < 13 && x + 3 * y.abs_diff(20) < 44 => [20, 140 + 3 * y as u8, 130 + 3 * y as u8],
            54 | 55 if (4..36).contains(&y) => LIGHT,
            _ => [255; 3],
        });
        assert_eq!(thin_colours(&art, 60, 40, &[INK], 8), vec![LIGHT]);
    }

    /// Strokes keep their color when a gradient some way off them passes through it.
    #[test]
    fn a_gradient_elsewhere_leaves_a_stroke_its_color() {
        const OLIVE: [u8; 3] = [120, 120, 40];
        let art = image(|x, y| match x {
            2..24 if (5..35).contains(&y) => [40 + 4 * y as u8, 120, 40],
            48 | 49 if (10..30).contains(&y) => OLIVE,
            _ => [255; 3],
        });
        let found = thin_colours(&art, 60, 40, &[INK], 8);
        assert!(found.contains(&OLIVE), "{found:?}");
    }

    /// A line that mixes white with the red and the blue on either side of it is none of its own, and
    /// one of a color they do not mix to is.
    #[test]
    fn a_mix_of_three_colors_beside_it_is_no_color() {
        let (red, blue, green) = ([210, 40, 50], [40, 80, 200], [20, 140, 70]);
        let line = |c: [u8; 3]| {
            image(|x, _| match x {
                20..28 => red,
                30 => c,
                33..41 => blue,
                _ => [255; 3],
            })
        };
        assert!(thin_colours(&line([177, 138, 177]), 60, 40, &[red, blue], 8).is_empty());
        assert_eq!(thin_colours(&line(green), 60, 40, &[red, blue], 8), vec![green]);
    }

    /// A gray line that mixes the light of pure red, green and blue beside it is no color of its own,
    /// though no blend of their pixel values comes near it. A dark gray one is.
    #[test]
    fn a_mix_of_the_light_of_three_colors_beside_it_is_no_color() {
        let (red, green, blue) = ([255, 0, 0], [0, 255, 0], [0, 0, 255]);
        let line = |gray: u8| {
            image(|x, _| match x {
                20..27 => red,
                27 => green,
                30 => [gray; 3],
                33..41 => blue,
                _ => [255; 3],
            })
        };
        // A third of the light in each channel.
        assert!(thin_colours(&line(155), 60, 40, &[red, green, blue], 8).is_empty());
        assert_eq!(thin_colours(&line(30), 60, 40, &[red, green, blue], 8), vec![[30; 3]]);
    }

    /// A color six RGB steps from a mix of the light of three colors is such a mix, also where it has
    /// little of one channel. One no mix comes near is not.
    #[test]
    fn a_mix_of_the_light_of_three_colors_may_be_some_levels_off() {
        let pure = [[255.0, 0.0, 0.0], [0.0, 255.0, 0.0], [0.0, 0.0, 255.0]];
        assert!(mix_of_three([189.0, 189.0, 43.0], &pure, BLEND_OFF.powi(2)));
        assert!(mix_of_three([244.0, 162.0, 45.0], &[[230.0, 0.0, 18.0], [255.0, 220.0, 0.0], [0.0, 60.0, 160.0]], BLEND_OFF.powi(2)));
        assert!(!mix_of_three([30.0; 3], &pure, BLEND_OFF.powi(2)));
    }

    /// Four rules a pixel wide down a tall image, in two colors by turns: every row has the same four
    /// stroke pixels in the same order, and both colors are found.
    #[test]
    fn strokes_in_step_with_the_rows_are_all_found() {
        let (green, orange) = ([20, 140, 70], [230, 128, 55]);
        let rules = |i: usize| match i % 60 {
            10 | 30 => green,
            20 | 40 => orange,
            _ => [255; 3],
        };
        let pix: Vec<Px> = (0..60 * 1000).map(|i| rules(i).map(|v| f32::from(v) / 255.0)).map(|c| [c[0], c[1], c[2], 1.0]).collect();
        let mut found = thin_colours(&pix, 60, 1000, &[INK], 8);
        found.sort();
        assert_eq!(found, vec![green, orange]);
        assert_eq!(thin_colours(&pix, 60, 1000, &[INK], 1).len(), 1);
    }

    #[test]
    fn tiny_and_blank_images_have_no_thin_colors() {
        assert!(thin_colours(&[], 0, 0, &[INK], 8).is_empty());
        assert!(thin_colours(&[[0.0, 0.0, 0.0, 1.0]], 1, 1, &[INK], 8).is_empty());
        assert!(thin_colours(&image(|_, _| [255; 3]), 60, 40, &[], 8).is_empty());
        assert!(thin_colours(&[[0.0; 4]; 2400], 60, 40, &[INK], 8).is_empty());
    }
}
