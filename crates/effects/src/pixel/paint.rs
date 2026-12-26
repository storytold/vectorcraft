//! Effect › Artistic › Smudge Stick, Sponge and Watercolor. Original filters built from public
//! behaviour documentation: <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/artistic-filters.html> (Smudge Stick smudges the
//! dark areas with short diagonal strokes and brightens the light ones, Sponge paints highly
//! textured areas of contrasting colour, Watercolor simplifies detail with a medium brush loaded
//! with water and deepens the colour where tones change at edges). Visual approximations, not
//! reproductions of a proprietary algorithm; the ranges and defaults are chosen for VectorCraft.
//!
//! All three keep the object's coverage, so they paint nothing outside it. Their patterns lie in
//! document space around the object's centre, as the Brush Strokes' and Texture filters' do.

use super::PixelSpace;
use super::brushstrokes::{MARGIN, RIGHT, Smear, TONE_SOFTNESS, mix, ramp, streak, stroke_reach, unpremultiply};
use super::patches::{Canvas, JUDGE};
use super::pixelate::Place;
use super::texture::{Tones, premultiply, smooth_noise, straight};

const SALT_SMUDGE: u64 = 320;
const SALT_SPONGE: u64 = 328;

/// The length (points) of Smudge Stick's short strokes for Stroke Length `stroke` (0..10); the
/// light areas are smudged with strokes twice as long.
fn smudge_length(stroke: f64) -> f64 {
    1.0 + 1.5 * stroke.clamp(0.0, 10.0)
}

/// How far (document units) Smudge Stick reaches for Stroke Length `stroke`: its strokes and the
/// softened tones that choose them.
pub(super) fn smudge_reach(stroke: f64) -> f64 {
    stroke_reach(2.0 * smudge_length(stroke)).max(3.0 * TONE_SOFTNESS + MARGIN)
}

/// The width (points) of the window whose median Sponge takes, for Brush Size `brush` (0..10) and
/// Smoothness `smoothness` (1..15).
fn sponge_softness(brush: f64, smoothness: f64) -> f64 {
    3.0 + 0.5 * brush.clamp(0.0, 10.0) + 0.4 * smoothness.clamp(1.0, 15.0)
}

/// The width (points) of the dabs that give Sponge's blobs crisp borders, for Brush Size `brush`
/// (0..10).
fn sponge_dab(brush: f64) -> f64 {
    2.5 + 0.3 * brush.clamp(0.0, 10.0)
}

/// How far (document units) Sponge reaches: the median of the colours, and the dabs over it.
pub(super) fn sponge_reach(brush: f64, smoothness: f64) -> f64 {
    0.5 * sponge_softness(brush, smoothness) + 0.5 * sponge_dab(brush) + 2.0 * MARGIN
}

/// The size (points) of Sponge's blobs at Brush Size 0; they grow little with the brush.
const SPONGE_BLOB: f64 = 5.0;

/// How far (points) from an edge Watercolor's tide lines run.
const TIDE: f64 = 4.0;

/// Smudge Stick: the dark areas smudged along short diagonal strokes `stroke` (0..10) long, the
/// light areas smudged with longer strokes and lightened towards white as strongly as `intensity`
/// (0..10) says, so they lose their detail; `highlight` (0..20) widens the area counted as light.
pub(super) fn smudge_stick(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, stroke: f64, highlight: f64, intensity: f64) {
    if ![stroke, highlight, intensity].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(place) = Place::new(space, w, h) else { return };
    let len = smudge_length(stroke);
    let (short, long) = (Smear::new(px, w, h, &place, len), Smear::new(px, w, h, &place, 2.0 * len));
    let tones = Tones::new(px, w, h, TONE_SOFTNESS / place.px);
    // Tones above the threshold count as light; a wider highlight area lowers it.
    let threshold = 0.9 - 0.5 * (highlight / 20.0).clamp(0.0, 1.0);
    let lift = (0.7 * intensity / 10.0).clamp(0.0, 0.7) as f32;
    let row = (0.25 * len).max(1.0);
    place.each(px, |x, y, p| {
        if p[3] == 0 {
            return;
        }
        let q = place.at(x, y);
        let own = straight(*p);
        let paint = |smear: &Smear, salt: u64| {
            let (c, a) = unpremultiply(smear.stroke(salt, q, RIGHT, row));
            if a > 0.0 { c } else { own }
        };
        // Bristle marks along the dark strokes.
        let bristle = (1.0 + 0.08 * streak(SALT_SMUDGE + 2, q, RIGHT, len, 0.5)) as f32;
        let dark = paint(&short, SALT_SMUDGE).map(|v| v * bristle);
        let light = paint(&long, SALT_SMUDGE + 1);
        let t = ramp((tones.get(x, y) - threshold) / 0.2 + 0.5) as f32;
        let bright = light.map(|v| v + (1.0 - v) * lift);
        *p = premultiply(mix(dark, bright, t), f32::from(p[3]) / 255.0);
    });
}

/// Sponge: the object as if dabbed with a sponge, in flat blobs a little lighter and darker than
/// its colours, with crisp borders. `definition` (0..25) sets how far apart the two are, and
/// `brush` (0..10) and `smoothness` (1..15) how much detail the dabs leave.
pub(super) fn sponge(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, brush: f64, definition: f64, smoothness: f64) {
    if ![brush, definition, smoothness].iter().all(|v| v.is_finite()) {
        return;
    }
    let (Some(place), Some(mut art)) = (Place::new(space, w, h), Canvas::new(px, w, h, space)) else { return };
    let definition = definition.clamp(0.0, 25.0);
    if definition > 0.0 {
        let blob = SPONGE_BLOB + 0.12 * brush.clamp(0.0, 10.0);
        let (tone, black_ink) = (art.tone(), art.black_ink());
        art.set_tone(|k| {
            let q = place.at(k % w, k / w);
            let n = 0.75 * smooth_noise(SALT_SPONGE, q, blob) + 0.25 * smooth_noise(SALT_SPONGE + 1, q, 0.5 * blob);
            // The blobs are more often darker than lighter, as wet pigment is.
            let change = (definition * ((4.0 * n).clamp(-1.0, 1.0) - 0.2)) as f32;
            f32::from(tone[k]) + if black_ink { change.max(0.0) } else { change }
        });
    }
    let window = sponge_softness(brush, smoothness);
    art.colour = art.ranked((window, window), 0.5);
    // The colours are medians already, so each decides for itself.
    art.dab(0.0, sponge_dab(brush), 0.0);
    art.paint(px);
}

/// Watercolor: the object in flat, round washes of colour with dark borders, its tones spread
/// from black to white. A smaller `detail` (1..14) paints larger washes, a larger `shadow` (0..10)
/// turns more of the dark tones black, and `texture` (1..3) above 1 draws dried tide lines beside
/// the edges and brightens the paper between.
pub(super) fn watercolor(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, detail: f64, shadow: f64, texture: u32) {
    if ![detail, shadow].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(mut art) = Canvas::new(px, w, h, space) else { return };
    let tone = art.tone();
    let spread = art.stretch(&tone, (0.04 * shadow.clamp(0.0, 10.0) - 0.03).max(0.0), 0.01);
    art.set_tone(|k| spread[usize::from(tone[k])]);
    let first = art.tone();
    let detail = detail.clamp(1.0, 14.0);
    let side = 6.05 - 0.15 * detail;
    art.dab(0.0, side, side + JUDGE);
    // A round brush can't fill the light corners narrower than itself.
    let brush = art.disc(2.84 - 0.06 * detail);
    art.colour = [0, 1, 2].map(|c| art.lightest(&art.darkest(&art.colour[c], &brush), &brush));

    let tone = art.tone();
    let beside = art.lightest(&tone, &art.neighbours(1.5));
    let tide = 0.5 * f32::from(texture.clamp(1, 3) as u8 - 1);
    // The tones around each pixel, how near it lies to an edge between them, and where that begins.
    let near = (tide > 0.0).then(|| {
        let around = art.neighbours(TIDE);
        let (light, dark) = (art.lightest(&first, &around), art.darkest(&first, &around));
        let step: Vec<u8> = light.iter().zip(&dark).map(|(l, d)| l.saturating_sub(*d).saturating_mul(4)).collect();
        let line = art.neighbours(1.0);
        let (high, low) = (art.lightest(&step, &line), art.darkest(&step, &line));
        (light, dark, step, high, low)
    });
    art.set_tone(|k| {
        let own = f32::from(tone[k]);
        let pooled = 0.3 * (1.0 + tide) * (f32::from(beside[k]) - own);
        let Some((light, dark, step, high, low)) = &near else { return own - pooled };
        let (light, dark) = (f32::from(light[k]), f32::from(dark[k]));
        // How far above halfway across the edge the pixel's tone lies: only its light side changes.
        let above = own - 0.5 * (light + dark);
        if above < 0.0 {
            return own - pooled;
        }
        let paper = 0.8 * tide * f32::from(step[k]) / 255.0 * (above / (light - dark).max(1.0)).min(1.0);
        let line = (1.4 * (f32::from(high[k]) - f32::from(low[k])) / 255.0 - 0.2).clamp(0.0, 1.0);
        (own + paper * (255.0 - own) - pooled) * (1.0 - tide * line)
    });
    art.paint(px);
}
