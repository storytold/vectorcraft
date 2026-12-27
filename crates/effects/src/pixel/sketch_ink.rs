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
use super::sketch::{finest, stroke};
use super::sketch_relief::{Field, paint, start};

/// The length (points) of the strokes that smear Charcoal's ink, and of those that shape its
/// contours.
const SMEAR: [f64; 2] = [14.0, 9.0];

/// The σ (points) of the ink beside a stroke that Charcoal sets the stroke off against.
const BESIDE: f64 = 0.95;

/// The σ (points) that Charcoal softens its measure of the detail by.
fn detail_soft(thickness: f64) -> f64 {
    0.14 + 0.52 * (thickness.clamp(1.0, 7.0) - 1.0)
}

/// The σs (points) that Charcoal softens the tones by before it looks for detail and for contours.
fn fine_soft(detail: f64) -> [f64; 2] {
    let coarse = 5.0 - detail.clamp(0.0, 5.0);
    [0.3 + 0.15 * coarse, 0.35 + 0.3 * coarse]
}

/// How far (points) Charcoal smears dark areas: half a stroke, and what the ink is softened by.
pub(super) fn charcoal_carry(thickness: f64, detail: f64) -> f64 {
    0.5 * SMEAR[0] + 3.0 * (detail_soft(thickness) + fine_soft(detail)[1] + BESIDE)
}

/// Charcoal: dark areas with detail in them hatched along both diagonals, and thin contours along
/// the soft edges in the light areas. A flat area stays paper. Fine charcoal draws its edge only
/// where it rises to the right; `thickness` (1..7) widens that line and takes it all the way round.
/// `detail` (0..5) keeps finer features. The higher `balance` (0..100), the lighter the tones the
/// charcoal takes.
pub(super) fn charcoal(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, thickness: f64, detail: f64, balance: f64) {
    if !(thickness.is_finite() && detail.is_finite() && balance.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let bold = thickness.clamp(1.0, 7.0) - 1.0;
    let [fine, smooth] = fine_soft(detail).map(|soft| tones.clone().blur(soft / place.px));
    let tones = tones.blur(0.5 / place.px);
    let field = |value: &dyn Fn(usize, usize) -> f64| Field { v: (0..w * h).map(|k| value(k % w, k / w) as f32).collect(), w, h };
    // Where the tones change, and how dark they are there.
    let detailed = field(&|x, y| fine.slope(x, y, &place).hypot2().sqrt()).blur(detail_soft(thickness) / place.px);
    let lightest = 0.52 + 0.003 * (balance.clamp(0.0, 100.0) - 50.0) - 0.01 * bold;
    let ink = field(&|x, y| {
        let (x, y) = (x as isize, y as isize);
        let detailed = ((80.0 + 5.5 * bold) * detailed.get(x, y) - 0.08).clamp(0.0, 1.0);
        detailed * ((lightest - tones.get(x, y)) / 0.22).clamp(0.0, 1.0)
    });
    // The ink smeared along each diagonal, its strokes set off against what lies beside them.
    let [rising, falling] = [RIGHT, LEFT].map(|dir| {
        let mut strokes = field(&|x, y| stroke(&ink, place.at(x, y), dir, SMEAR[0], &place).mean);
        let beside = strokes.clone().blur(BESIDE / place.px);
        for (v, beside) in strokes.v.iter_mut().zip(beside.v) {
            *v += 0.75 * (*v - beside);
        }
        strokes
    });
    // The tones that the contours follow, darkest along either diagonal.
    let shapes = field(&|x, y| {
        let q = place.at(x, y);
        let [a, b] = [RIGHT, LEFT].map(|dir| stroke(&smooth, q, dir, SMEAR[1], &place).mean);
        a.min(b)
    });
    // The tone a contour follows, and half its width (points).
    const CONTOUR: f64 = 0.8;
    let wide = 0.6 * (1.0 + 0.2 * bold) * finest(&place);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let (i, j) = (x as isize, y as isize);
        let (a, b) = (rising.get(i, j), falling.get(i, j));
        // The strokes falling to the right are the fainter ones. Those of fine charcoal only cross
        // the others.
        let crossing = b.min(1.8 * a.max(0.0) + 0.25 * bold);
        let ink = (1.44 * (0.66 * a + (0.58 + 0.07 * bold) * crossing - 0.27 - 0.03 * bold)).clamp(0.0, 1.0);
        let slope = shapes.slope(x, y, &place).hypot2().sqrt();
        let off = (shapes.get(i, j) - CONTOUR) / (slope.max(0.004) * wide);
        // Steep edges take no contour.
        let steep = (1.0 - (16.5 - 1.1 * bold) * slope).clamp(0.0, 1.0);
        let contour = steep * (-off * off).exp() * (35.0 * slope - 0.13).clamp(0.0, 1.0);
        paint(p, (1.0 - ink) * (1.0 - contour));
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
    3.0 * (STAMP_SURROUNDINGS + stamp_softness(smoothness)) + 1.0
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
            *v = if a > 1e-4 { (*v / a).clamp(0.0, 1.0) } else { 1.0 };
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
