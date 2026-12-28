//! Effect › Sketch › Charcoal, Photocopy and Stamp. Original filters built from public
//! behavior documentation: <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html> (the Sketch effects
//! redraw the object in the foreground and background colors, black on white here; Charcoal draws
//! the edges boldly and sketches the midtones with diagonal strokes, Photocopy copies large dark
//! areas only around their edges, Stamp simplifies the image to solid black and white as a rubber
//! stamp would). Visual approximations, not reproductions of a proprietary algorithm; the ranges
//! and defaults are chosen for VectorCraft.
//!
//! All three keep the object's coverage, so they paint nothing outside it. Their sizes are in
//! document points, whatever the raster's resolution.

use craft_geom::Point;

use super::PixelSpace;
use super::brushstrokes::{LEFT, RIGHT};
use super::pixelate::Place;
use super::sketch::{finest, stroke};
use super::sketch_relief::{Field, paint, start};
use super::texture::Tones;

/// A pixel's size (points) at 72 ppi: how far the neighbours of a gradient add to a filter's reach.
const MARGIN: f64 = 1.0;

/// The tone at (`x`, `y`) and its gradient per pixel, from central differences.
fn gradient(tones: &Tones, x: usize, y: usize) -> (f64, f64, f64) {
    let gx = 0.5 * (tones.get(x + 1, y) - tones.get(x.saturating_sub(1), y));
    let gy = 0.5 * (tones.get(x, y + 1) - tones.get(x, y.saturating_sub(1)));
    (tones.get(x, y), gx, gy)
}

/// The length (points) of the strokes that smear Charcoal's ink, and of those that shape its
/// contours.
const SMEAR: [f64; 2] = [13.0, 9.0];

/// The σ (points) that Charcoal softens its measure of the detail by.
fn detail_soft(thickness: f64) -> f64 {
    0.4 * thickness.clamp(1.0, 7.0)
}

/// The σ (points) that Charcoal softens the tones by before it looks for detail and contours.
fn fine_soft(detail: f64) -> f64 {
    0.5 + 0.3 * (5.0 - detail.clamp(0.0, 5.0))
}

/// How far (points) Charcoal smears dark areas: half a stroke, and what the ink is softened by.
pub(super) fn charcoal_carry(thickness: f64, detail: f64) -> f64 {
    0.5 * SMEAR[0] + 3.0 * (detail_soft(thickness) + fine_soft(detail))
}

/// Charcoal: dark areas with detail in them smeared along both diagonals, and thin contours along
/// the edges in the light areas. A flat area stays paper, with a line along its edge that
/// `thickness` (1..7) widens. `detail` (0..5) keeps finer features. The higher `balance` (0..100),
/// the lighter the tones the charcoal takes.
pub(super) fn charcoal(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, thickness: f64, detail: f64, balance: f64) {
    if !(thickness.is_finite() && detail.is_finite() && balance.is_finite()) {
        return;
    }
    let Some((place, _, tones)) = start(px, w, h, space) else { return };
    let bold = thickness.clamp(1.0, 7.0) - 1.0;
    let fine = tones.clone().blur(fine_soft(detail) / place.px);
    let tones = tones.blur(0.5 / place.px);
    let field = |value: &dyn Fn(usize, usize) -> f64| Field { v: (0..w * h).map(|k| value(k % w, k / w) as f32).collect(), w, h };
    // Where the tones change, and how dark they are there.
    let detailed = field(&|x, y| fine.slope(x, y, &place).hypot2().sqrt()).blur(detail_soft(thickness) / place.px);
    let lightest = 0.495 + 0.003 * (balance.clamp(0.0, 100.0) - 50.0);
    let ink = field(&|x, y| {
        let (x, y) = (x as isize, y as isize);
        let detailed = (60.0 * (1.0 + 0.25 * bold) * detailed.get(x, y) - 0.1).clamp(0.0, 1.0);
        detailed * ((lightest - tones.get(x, y)) / 0.16).clamp(0.0, 1.0)
    });
    let across = |f: &Field, q: Point, len: f64| [RIGHT, LEFT].map(|dir| stroke(f, q, dir, len, &place).0);
    // The tones that the contours follow, darkest along either diagonal.
    let shapes = field(&|x, y| {
        let [a, b] = across(&fine, place.at(x, y), SMEAR[1]);
        a.min(b)
    });
    // The tone a contour follows, and half its width (points).
    const CONTOUR: f64 = 0.8;
    let wide = 0.7 * (1.0 + 0.2 * bold) * finest(&place);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let [a, b] = across(&ink, place.at(x, y), SMEAR[0]);
        // The strokes falling to the right are the fainter ones.
        let ink = (2.6 * (a.max(0.85 * b) - 0.36)).clamp(0.0, 1.0);
        let slope = shapes.slope(x, y, &place).hypot2().sqrt();
        let off = (shapes.get(x as isize, y as isize) - CONTOUR) / (slope.max(0.004) * wide);
        // Steep edges take a contour only from bold charcoal.
        let steep = (1.0 - (14.0 - 2.6 * bold).max(0.0) * slope).clamp(0.0, 1.0);
        let contour = steep * (-off * off).exp() * (12.0 * slope - 0.1).clamp(0.0, 1.0);
        paint(p, (1.0 - ink) * (1.0 - 0.6 * contour));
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

/// The σ (points) Stamp softens the object by for Smoothness `smoothness` (1..50).
fn stamp_softness(smoothness: f64) -> f64 {
    0.1 * smoothness.clamp(1.0, 50.0)
}

/// How far (document units) Stamp reaches: the softened tones and their neighbours.
pub(super) fn stamp_reach(smoothness: f64) -> f64 {
    stamp_steps(smoothness).iter().sum()
}

/// How far (document units) Stamp's steps look: the softening of the tones, and the neighbors that
/// give their slope.
pub(super) fn stamp_steps(smoothness: f64) -> [f64; 2] {
    [3.0 * stamp_softness(smoothness), MARGIN]
}

/// Stamp: the object as solid black and white, like a rubber stamp. `balance` (0..50) sets how much
/// of the object prints black and `smoothness` (1..50) rounds the shapes.
pub(super) fn stamp(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, balance: f64, smoothness: f64) {
    if !(balance.is_finite() && smoothness.is_finite()) {
        return;
    }
    let Some(place) = Place::new(space, w, h) else { return };
    let tones = Tones::new(px, w, h, stamp_softness(smoothness) / place.px);
    let threshold = 0.2 + 0.6 * balance.clamp(0.0, 50.0) / 50.0;
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let (tone, gx, gy) = gradient(&tones, x, y);
        // A one pixel wide edge, whatever the softening.
        paint(p, 0.5 - (threshold - tone) / gx.hypot(gy).max(0.01));
    });
}
