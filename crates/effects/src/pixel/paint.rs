//! Effect › Artistic › Smudge Stick, Sponge and Watercolor. Original filters built from public
//! behaviour documentation: <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/artistic-filters.html> (Smudge Stick smudges the
//! darker areas with short diagonal strokes and brightens the light ones, Sponge paints highly
//! textured areas of contrasting colour, Watercolor simplifies detail with a medium brush loaded
//! with water and deepens the colour where tones change at edges). Visual approximations, not
//! reproductions of a proprietary algorithm; the ranges and defaults are chosen for VectorCraft.
//!
//! All three keep the object's coverage, so they paint nothing outside it. Their patterns lie in
//! document space around the object's centre, as the Brush Strokes' and Texture filters' do.

use craft_geom::Point;

use super::PixelSpace;
use super::brushstrokes::{LEFT, MARGIN};
use super::patches::{Canvas, JUDGE};
use super::pixelate::{Place, rand};
use super::texture::smooth_noise;

const SALT_SMUDGE: u64 = 320;
const SALT_SPONGE: u64 = 328;

/// How far (points) Smudge Stick's strokes run to either side at Stroke Length `stroke` (0..10).
fn smudge_length(stroke: f64) -> f64 {
    std::f64::consts::SQRT_2 * (1.0 + 0.4 * stroke.clamp(0.0, 10.0))
}

/// The width (points) of the window that clears light specks from Smudge Stick's colours.
const SMUDGE_CLEAR: f64 = 3.0;

/// How many light bristle marks (points along the stroke) Smudge Stick evens out into a streak.
const BRISTLES: i64 = 4;

/// How far (document units) Smudge Stick reaches for Stroke Length `stroke`: its strokes, and the
/// window that clears the colours they smudge.
pub(super) fn smudge_reach(stroke: f64) -> f64 {
    smudge_length(stroke) + 0.5 * SMUDGE_CLEAR + 2.0 * MARGIN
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

/// How far (document units) Sponge reaches: the tones around that it sets a pixel off against, the
/// median of the colours, and the dabs over it.
pub(super) fn sponge_reach(brush: f64, smoothness: f64) -> f64 {
    0.5 * SPONGE_AROUND + 0.5 * sponge_softness(brush, smoothness) + 0.5 * sponge_dab(brush) + 3.0 * MARGIN
}

/// The width (points) of the window whose mean tone Sponge sets a pixel off against.
const SPONGE_AROUND: f64 = 11.0;

/// The size (points) of Sponge's blobs at Brush Size 0; they grow little with the brush.
const SPONGE_BLOB: f64 = 5.0;

/// How far (points) from an edge Watercolor's tide lines run.
const TIDE: f64 = 4.0;

/// Smudge Stick: the darker tones smudged into the lighter ones beside them along short strokes
/// that fall to the right, `stroke` (0..10) long, and streaked by the bristles; each pixel keeps its
/// hue. The lightest tones of the object are lightened to full brightness by `intensity` (0..10), so
/// they lose their detail, over a range that `highlight` (0..20) widens (see
/// [`Canvas::highlights`]). Coverage is kept.
pub(super) fn smudge_stick(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, stroke: f64, highlight: f64, intensity: f64) {
    if ![stroke, highlight, intensity].iter().all(|v| v.is_finite()) {
        return;
    }
    let (Some(place), Some(mut art)) = (Place::new(space, w, h), Canvas::new(px, w, h, space)) else { return };
    let lift = art.highlights(&art.tone(), highlight);
    let intensity = (intensity / 10.0).clamp(0.0, 1.0) as f32;
    // Light specks go, but not dark lines as thin: the strokes widen those.
    let (before, cleared) = (art.tone(), art.ranked((SMUDGE_CLEAR, SMUDGE_CLEAR), 0.5));
    let own = std::mem::replace(&mut art.colour, cleared);
    for (k, (before, after)) in before.into_iter().zip(art.tone()).enumerate() {
        if after.saturating_sub(before) > 80 {
            for (plane, own) in art.colour.iter_mut().zip(&own) {
                plane[k] = own[k];
            }
        }
    }
    let along = LEFT * smudge_length(stroke);
    let [a, b, c, d, ..] = place.to_px.as_coeffs();
    let smudged = art.darkest_along(&art.tone(), (a * along.x + c * along.y, b * along.x + d * along.y), place.to_px * Point::ZERO);
    // A few of the bristles leave much lighter marks, a sixth of the lightest on average.
    let marks = |i: i64, j: i64| {
        let mark = |d: i64| rand(SALT_SMUDGE, i.wrapping_add(d), j.wrapping_add(d), 0).powi(5);
        (0..BRISTLES).map(mark).sum::<f64>() / BRISTLES as f64 - 1.0 / 6.0
    };
    let streak = |k: usize| (33.0 * (1.0 / 6.0 + place.evened(k % w, k / w, marks)) - 3.0) as f32;
    let (black_ink, bare) = (art.black_ink(), art.bare());
    art.set_tone(|k| {
        let own = f32::from(smudged[k]);
        // The streaks put no coloured ink where there is none.
        if bare[k] && smudged[k] == 255 {
            return own;
        }
        if black_ink { own + streak(k).max(0.0) } else { 0.8275 * own + streak(k) + lift(own) * intensity }
    });
    art.paint(px);
}

/// Sponge: the object as if dabbed with a sponge, in flat blobs a little lighter and darker than
/// its colours, with crisp borders. `definition` (0..25) sets how far apart the two are and how much
/// a small brush evens the tones out towards the middle. A larger `brush` (0..10) paints darker
/// blobs, keeps black and white cleaner and sets detail off more, and it and `smoothness` (1..15)
/// decide how much detail the dabs leave.
pub(super) fn sponge(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, brush: f64, definition: f64, smoothness: f64) {
    if ![brush, definition, smoothness].iter().all(|v| v.is_finite()) {
        return;
    }
    let (Some(place), Some(mut art)) = (Place::new(space, w, h), Canvas::new(px, w, h, space)) else { return };
    let definition = definition.clamp(0.0, 25.0);
    if definition > 0.0 {
        let brush = brush.clamp(0.0, 10.0);
        let blob = SPONGE_BLOB + 0.12 * brush;
        let (tone, black_ink) = (art.tone(), art.black_ink());
        let around = art.mean(&tone, SPONGE_AROUND);
        // How much detail is set off, and how far tones move to the middle; a definition below the
        // usual one does less of both.
        let detail = (0.03 * brush * definition / 20.0) as f32;
        let middle = (0.025 * (10.0 - brush) * (definition / 12.0).min(1.0)) as f32;
        art.set_tone(|k| {
            let own = f32::from(tone[k]);
            let q = place.at(k % w, k / w);
            // A larger brush holds more pigment.
            let n = 0.75 * smooth_noise(SALT_SPONGE, q, blob) + 0.25 * smooth_noise(SALT_SPONGE + 1, q, 0.5 * blob) - 0.03 * brush;
            let ends = 1.0 - 0.1 * brush as f32 * ((own - 128.0) / 128.0).powi(4);
            let blot = (definition * (4.0 * n).clamp(-1.0, 1.0)) as f32 * ends;
            let set_off = own + (own - around[k]).clamp(-40.0, 40.0) * detail;
            let changed = set_off + (128.0 - set_off) * middle + blot;
            if black_ink { changed.max(own) } else { changed }
        });
    }
    let window = sponge_softness(brush, smoothness);
    art.colour = art.ranked((window, window), 0.5);
    // The colours are medians already, so each decides for itself.
    art.dab(0.0, sponge_dab(brush), 0.0);
    art.paint(px);
}

/// Watercolor: the object in flat, round washes of colour with dark borders. A smaller `detail`
/// (1..14) paints larger washes, and `texture` (1..3) above 1 draws dried tide lines beside the
/// edges and brightens the paper between. The painted tones are then spread from black to white; a
/// larger `shadow` (0..10) turns more of the dark ones black.
pub(super) fn watercolor(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, detail: f64, shadow: f64, texture: u32) {
    if ![detail, shadow].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(mut art) = Canvas::new(px, w, h, space) else { return };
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
        let step: Vec<u8> = light.iter().zip(&dark).map(|(l, d)| l.saturating_sub(*d).saturating_mul(8)).collect();
        let line = art.neighbours(1.0);
        let (high, low) = (art.lightest(&step, &line), art.darkest(&step, &line));
        // The line runs just past where the edge is seen: there its tones still tell the sides apart.
        let (light, dark) = (art.lightest(&light, &line), art.darkest(&dark, &line));
        (light, dark, step, high, low)
    });
    art.set_tone(|k| {
        let own = f32::from(tone[k]);
        let pooled = 0.5 * (1.0 + tide) * (f32::from(beside[k]) - own);
        let Some((light, dark, step, high, low)) = &near else { return own - pooled };
        let (light, dark) = (f32::from(light[k]), f32::from(dark[k]));
        // How far above halfway across the edge the pixel's tone lies: only its light side changes.
        let above = own - 0.5 * (light + dark);
        if above < 0.0 {
            return own - pooled;
        }
        let paper = 1.4 * tide * f32::from(step[k]) / 255.0 * (above / (light - dark).max(1.0)).min(1.0);
        let line = (1.4 * (f32::from(high[k]) - f32::from(low[k])) / 255.0 - 0.2).clamp(0.0, 1.0);
        (own + paper * (255.0 - own) - pooled) * (1.0 - tide * line)
    });

    let tone = art.tone();
    let spread = art.stretch(&tone, 0.07 * shadow.clamp(0.0, 10.0) - 0.01, 0.01);
    art.set_tone(|k| spread[usize::from(tone[k])]);
    art.paint(px);
}
