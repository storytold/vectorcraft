//! Effect › Sketch › Charcoal, Photocopy and Stamp. Original filters built from public
//! behavior documentation: <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html> (the Sketch effects
//! redraw the object in the foreground and background colors, black on white here; Charcoal draws
//! the edges boldly and sketches the midtones with diagonal strokes, Photocopy copies large dark
//! areas only around their edges, Stamp simplifies the image to solid black and white as a rubber
//! stamp would, with the outlines of its lighter areas). Visual approximations, not reproductions of a proprietary algorithm; the ranges
//! and defaults are chosen for VectorCraft.
//!
//! All three keep the object's coverage, so they paint nothing outside it. Their sizes are in
//! document points, whatever the raster's resolution.

use super::PixelSpace;
use super::brushstrokes::{LEFT, RIGHT};
use super::pixelate::Place;
use super::sketch::finest;
use super::sketch_relief::{Field, paint, start};

/// How far (points) Charcoal's strokes run to either side.
const STROKE: f64 = 6.0 * std::f64::consts::SQRT_2;

/// The σ (points) of the area over which Charcoal looks how much detail there is, and how far
/// (points) an area full of detail reaches past where it is measured.
const DETAILED: [f64; 2] = [4.9, 7.0];

/// The σ (points) that Charcoal softens the tones by first.
fn charcoal_soft(detail: f64) -> f64 {
    0.5 + 0.15 * (5.0 - detail.clamp(0.0, 5.0))
}

/// The σ (points) of the surroundings that Charcoal looks for a dark area's outline in.
fn charcoal_outline(thickness: f64) -> f64 {
    (1.0 + 3.2 * (thickness.clamp(1.0, 7.0) - 1.0)) / 12f64.sqrt()
}

/// How far (points) Charcoal carries tones: along a stroke, and then to where it looks for detail or
/// for an outline.
pub(super) fn charcoal_carry(thickness: f64, detail: f64) -> f64 {
    let detailed = STROKE + 3.0 * (DETAILED[0] + 1.0) + DETAILED[1];
    3.0 * charcoal_soft(detail) + detailed.max(3.0 * charcoal_outline(thickness))
}

/// How far `v` lies above `from`, as a share (0..1) of `range`.
fn share(v: f32, from: f32, range: f32) -> f32 {
    ((v - from) / range).clamp(0.0, 1.0)
}

/// Charcoal: dark areas full of detail hatched along both diagonals, with thin lines around the
/// strokes. A flat area stays paper, and so does a light one but for those lines. An edge that rises
/// to the right gets a line of its own. `thickness` (1..7) above 1 draws an outline inside dark flat
/// areas too, and widens it. `detail` (0..5) keeps finer features. The higher `balance` (0..100), the
/// lighter the tones the charcoal takes.
pub(super) fn charcoal(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, thickness: f64, detail: f64, balance: f64) {
    if !(thickness.is_finite() && detail.is_finite() && balance.is_finite()) {
        return;
    }
    let Some((place, bounds, tones)) = start(px, w, h, space) else { return };
    let bold = (thickness.clamp(1.0, 7.0) - 1.0) as f32;
    let pixels = |points: f64| points / place.px;
    // The strokes' thinnest lines are a point wide, or a pixel where pixels are larger.
    let next = pixels(1.0).max(1.0);
    let field = |value: &dyn Fn(usize) -> f32| Field { v: (0..w * h).map(value).collect(), w, h };
    let tones = tones.blur(pixels(charcoal_soft(detail)));

    // Along a stroke a dark or a light speck gives way to the tone around it.
    let [rising, falling] = [RIGHT, LEFT].map(|dir| tones.median_along(dir * STROKE, &place, &bounds));
    let strokes = field(&|k| 0.5 * (rising.v[k] + falling.v[k]));
    // Where both strokes leave out something, there is detail.
    let specks = field(&|k| {
        let (own, a, b) = (tones.v[k], rising.v[k], falling.v[k]);
        share((a - own).abs().min((b - own).abs()), 0.0, 0.01)
    });
    // Each of these is as large as the raster, so they go once they are read.
    drop((rising, falling));
    let near = specks.highest(pixels(2.0)).blur(pixels(0.8));
    let much = specks.blur(pixels(DETAILED[0]));
    let full = field(&|k| share(much.v[k], 0.4, 0.2)).highest(pixels(DETAILED[1])).blur(pixels(1.0));
    drop(much);

    let (above, below) = (strokes.highest(next), strokes.lowest(next));
    let uneven = field(&|k| share(above.v[k] - below.v[k], 0.0, 0.006)).highest(next).blur(pixels(0.8));
    drop(below);
    let beside = strokes.clone().blur(pixels(1.2));
    let dark = 0.276 + 0.0036 * (balance.clamp(0.0, 100.0) as f32 - 50.0);
    let range = 0.243 - 0.009 * bold;
    let hatching = field(&|k| {
        let own = strokes.v[k];
        let tone = 2.0 * own - beside.v[k];
        let line = share(above.v[k] - own, 0.01, 0.176) * share(0.765 - own, 0.0, 0.098);
        let ink = (1.0 - share(tone, dark, range)) * uneven.v[k] * full.v[k];
        // The strokes' tones are rounded, which leaves a trace of detail along plain edges too.
        near.v[k] * ink + share(near.v[k], 0.4, 0.4) * line.min(0.4)
    });
    drop((above, uneven, beside));

    // An edge that rises to the right is still steep in the tones smeared that way.
    let smeared = tones.mean_along(RIGHT * STROKE, &place, Some(&bounds));
    let (most, least) = (tones.highest(pixels(8.0)), tones.lowest(pixels(8.0)));
    let around = (bold > 0.0).then(|| tones.blur(pixels(charcoal_outline(thickness))));
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let k = y * w + x;
        let range = most.v[k] - least.v[k];
        let steep = smeared.slope(x, y, &place).hypot2().sqrt() as f32 * finest(&place) as f32 / range.max(0.08);
        let edge = 0.7 * share(steep, 0.16, 0.167) * share(range, 0.04, 0.04) * (1.0 - near.v[k] * full.v[k]);
        let outline = around.as_ref().map_or(0.0, |around| {
            let own = strokes.v[k];
            share(around.v[k] - own, 0.008, 0.047) * share(4.0 - own / 0.106, 0.0, 1.0) * (bold / 3.0).min(1.0)
        });
        paint(p, 1.0 - f64::from(hatching.v[k].max(edge).max(outline).min(1.0)));
    });
}

/// The σ (points) that Photocopy softens a pixel's own tone by.
const COPY_SOFT: f64 = 1.0;

/// The σ (points) of the surroundings that Photocopy compares a pixel with.
pub(super) fn copy_surroundings(detail: f64) -> f64 {
    2.0 + 0.6 * detail.clamp(1.0, 24.0)
}

/// Photocopy: as black as a pixel is darker than its surroundings, white elsewhere. Large dark
/// areas copy darkest along their edges and fade to paper inside. The higher `detail` (1..24), the
/// wider the surroundings, so more of a dark area copies. `darkness` (1..50) is the strength of the
/// toner.
pub(super) fn photocopy(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, detail: f64, darkness: f64) {
    if !(detail.is_finite() && darkness.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let near = tones.clone().blur(COPY_SOFT / place.px);
    let around = tones.blur(copy_surroundings(detail) / place.px);
    let darkness = darkness.clamp(1.0, 50.0);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let (x, y) = (x as isize, y as isize);
        paint(p, 1.0 - darkness * (around.get(x, y) - near.get(x, y)));
    });
}

/// The σ (points) of the surroundings that Stamp compares a pixel with.
const STAMP_SURROUNDINGS: f64 = 3.45;

/// The σ (points) that Stamp softens the tones by before it compares them.
const STAMP_NEAR: f64 = 0.25;

/// The σ (points) that Stamp softens its ink by for Smoothness `smoothness` (1..50).
fn stamp_softness(smoothness: f64) -> f64 {
    0.35 + 0.52 * smoothness.clamp(1.0, 50.0)
}

/// How far (points) Stamp reaches: a pixel's surroundings, and what its ink is softened by.
pub(super) fn stamp_reach(smoothness: f64) -> f64 {
    stamp_steps(smoothness).iter().sum()
}

/// How far (points) Stamp's steps look: the surroundings of a pixel, and the softening of the ink
/// made from them. Each of the two reads whole pixels, up to 1.75 past three times its σ.
pub(super) fn stamp_steps(smoothness: f64) -> [f64; 2] {
    [STAMP_SURROUNDINGS, stamp_softness(smoothness)].map(|sigma| 3.0 * sigma + 1.75)
}

/// Stamp: the object as solid black and white, like a rubber stamp. The darkest areas print whole;
/// a lighter one prints where it is darker than its surroundings, so a large flat area prints as an
/// outline and a textured one fills with ink. The higher `balance` (0..50), the lighter the tones
/// that print and the more ink they take. `smoothness` (1..50) rounds the shapes.
pub(super) fn stamp(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, balance: f64, smoothness: f64) {
    if !(balance.is_finite() && smoothness.is_finite()) {
        return;
    }
    if w == 0 || h == 0 || w.checked_mul(h) != Some(px.len()) {
        return;
    }
    let Some(place) = Place::new(space, w, h) else { return };
    let cover = Field { v: px.iter().map(|p| f32::from(p[3]) / 255.0).collect(), w, h };
    let opaque = px.iter().all(|p| p[3] == 255);
    // Softens `f`, whose values are multiplied by the coverage. What is not covered doesn't count.
    let soften = |f: Field, sigma: f64| {
        let mut f = f.blur(sigma / place.px);
        if opaque {
            return f;
        }
        for (v, a) in f.v.iter_mut().zip(cover.clone().blur(sigma / place.px).v) {
            // However little a faint mark covers once it is spread, it keeps its tone.
            *v = if a > 0.0 { (*v / a).clamp(0.0, 1.0) } else { 1.0 };
        }
        f
    };
    let balance = balance.clamp(0.0, 50.0);
    let tones = Field { v: px.iter().map(|p| (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 765.0).collect(), w, h };
    let around = soften(tones.clone(), STAMP_SURROUNDINGS);
    // The tone below which an area prints whole.
    let solid = 0.2 + 0.0047 * balance;
    let mut paper = soften(tones, STAMP_NEAR);
    for ((v, around), a) in paper.v.iter_mut().zip(around.v).zip(&cover.v) {
        let tone = f64::from(*v);
        let darker = (f64::from(around) - tone).max(0.0);
        let ink = 1.6 * balance * darker * (1.0 - tone).max(0.0) + 60.0 * (solid - tone).max(0.0);
        *v = a * (1.0 - ink).max(0.0) as f32;
    }
    let soft = stamp_softness(smoothness);
    let paper = soften(paper, soft);
    /// The share of paper at which ink and paper meet.
    const MEET: f64 = 0.655;
    // An edge about a pixel wide, whatever the softening.
    let sharp = 8.2 * soft / place.px.clamp(1e-6, 1.0);
    place.each(px, |x, y, p| {
        if p[3] > 0 {
            paint(p, 0.5 + sharp * (paper.get(x as isize, y as isize) - MEET));
        }
    });
}
