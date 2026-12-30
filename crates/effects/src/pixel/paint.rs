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

use craft_geom::{Affine, Point};

use super::PixelSpace;
use super::brushstrokes::{LEFT, MARGIN};
use super::patches::{Canvas, JUDGE, share};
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

/// How far (document units) Smudge Stick reaches for Stroke Length `stroke`: its strokes, the window
/// that clears the colours they smudge, and [`join_corners`].
pub(super) fn smudge_reach(stroke: f64) -> f64 {
    smudge_length(stroke) + 0.5 * SMUDGE_CLEAR + 3.0 * MARGIN
}

/// Where two pixels of the thin marks `marks` in a raster `w` pixels wide touch only at a corner, a
/// slanted stroke would slip between them: one of the two pixels beside that corner takes the
/// lighter of their tones in `tone`, unless it is darker.
fn join_corners(tone: &mut [u8], marks: &[bool], w: usize) {
    for k in (0..marks.len().saturating_sub(w)).filter(|k| (k + 1) % w != 0) {
        let joined = match [k, k + 1, k + w, k + w + 1].map(|k| marks[k]) {
            [true, false, false, true] => Some((k + 1, tone[k].max(tone[k + w + 1]))),
            [false, true, true, false] => Some((k, tone[k + 1].max(tone[k + w]))),
            _ => None,
        };
        if let Some((at, v)) = joined {
            tone[at] = tone[at].min(v);
        }
    }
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

/// The width (points) of the window whose mean tone Sponge sets a pixel off against, for Brush Size
/// `brush` (0..10).
fn sponge_around(brush: f64) -> f64 {
    13.0 + brush.clamp(0.0, 10.0)
}

/// The width (points) of the window that rounds the outlines of Sponge's blobs, for Smoothness
/// `smoothness` (1..15).
fn sponge_round(smoothness: f64) -> f64 {
    3.0 + 0.25 * smoothness.clamp(1.0, 15.0)
}

/// The width (points) of the window over which Sponge blurs its colours before it dabs them.
const SPONGE_SOFT: f64 = 2.0;

/// The width (points) of the window over which Sponge blurs its blobs before it rounds them.
const SPONGE_CRISP: f64 = 3.0;

/// How far (document units) Sponge reaches: for its blobs, the tones around that it sets a pixel off
/// against, and what rounds their outlines; for its colours, their median and the dabs over it.
pub(super) fn sponge_reach(brush: f64, smoothness: f64) -> f64 {
    let blobs = sponge_around(brush) + SPONGE_CRISP + sponge_round(smoothness);
    let colours = sponge_softness(brush, smoothness) + SPONGE_SOFT + sponge_dab(brush);
    0.5 * blobs.max(colours) + 3.0 * MARGIN
}

/// The size (points) of Sponge's blobs at Brush Size 0; they grow little with the brush.
const SPONGE_BLOB: f64 = 4.4;

/// How far (points) from an edge Watercolor's tide lines run.
const TIDE: f64 = 4.0;

/// Smudge Stick: the darker tones smudged into the lighter ones beside them along short strokes
/// that fall to the right, `stroke` (0..10) long, and streaked by the bristles; each pixel keeps its
/// hue. The lightest tones of the object are lightened to full brightness by `intensity` (0..10), so
/// they lose their detail, over a range that `highlight` (0..20) widens (see
/// [`Canvas::highlights`]). `turn` turns the strokes and streaks. Coverage is kept.
pub(super) fn smudge_stick(
    px: &mut [[u8; 4]],
    w: usize,
    h: usize,
    space: &PixelSpace,
    (stroke, highlight, intensity): (f64, f64, f64),
    turn: Affine,
) {
    if ![stroke, highlight, intensity].iter().all(|v| v.is_finite()) {
        return;
    }
    // The object's bounds stay along the page's axes.
    let (Some(place), Some(mut art)) = (Place::new(&space.carried(turn), w, h), Canvas::new(px, w, h, space)) else { return };
    let lift = art.highlights(&art.tone(), highlight);
    let intensity = (intensity / 10.0).clamp(0.0, 1.0) as f32;
    // Light specks go, but not dark lines as thin: the strokes widen those.
    let (before, cleared) = (art.tone(), art.ranked((SMUDGE_CLEAR, SMUDGE_CLEAR), 0.5));
    let own = std::mem::replace(&mut art.colour, cleared);
    let mut thin: Vec<bool> = before.into_iter().zip(art.tone()).map(|(before, after)| after.saturating_sub(before) > 80).collect();
    for (k, _) in thin.iter().enumerate().filter(|(_, thin)| **thin) {
        for (plane, own) in art.colour.iter_mut().zip(&own) {
            plane[k] = own[k];
        }
    }
    let mut tone = art.tone();
    // A clear pixel between painted ones is no dark mark.
    for (thin, covered) in thin.iter_mut().zip(art.covered()) {
        *thin &= *covered;
    }
    join_corners(&mut tone, &thin, w);
    let along = LEFT * smudge_length(stroke);
    let [a, b, c, d, ..] = place.to_px.as_coeffs();
    let smudged = art.darkest_along(&tone, (a * along.x + c * along.y, b * along.x + d * along.y), place.to_px * Point::ZERO);
    // A few of the bristles leave much lighter marks, a sixth of the lightest on average.
    let marks = |i: i64, j: i64| {
        let mark = |d: i64| rand(SALT_SMUDGE, i.wrapping_add(d), j.wrapping_add(d), 0).powi(5);
        (0..BRISTLES).map(mark).sum::<f64>() / BRISTLES as f64 - 1.0 / 6.0
    };
    let streak = |k: usize| (33.0 * (1.0 / 6.0 + place.evened(k % w, k / w, marks)) - 3.0) as f32;
    let (black_ink, bare) = (art.black_ink(), art.bare());
    art.set_tone(|k| {
        let own = f32::from(smudged[k]);
        // Clear pixels need no streaks, and the streaks put no coloured ink where there is none.
        if px[k][3] == 0 || (bare[k] && smudged[k] == 255) {
            return own;
        }
        if black_ink { own + streak(k).max(0.0) } else { 0.8275 * own + streak(k) + lift(own) * intensity }
    });
    art.paint(px);
}

/// Sponge: the object as if dabbed with a sponge, in flat blobs of two tones, one a little lighter
/// and one a little darker than its colours, with crisp borders. The lighter blobs gather on what is
/// lighter than its surroundings and the darker ones on what is darker. `definition` (0..25) sets how
/// far apart the two tones are and how much a small brush evens the object's out towards the middle.
/// A larger `brush` (0..10) paints more dark blobs on dark colours, keeps black and white cleaner and
/// sets detail off more. It and `smoothness` (1..15) decide how much detail the dabs leave, and
/// `smoothness` rounds the blobs.
pub(super) fn sponge(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, brush: f64, definition: f64, smoothness: f64) {
    if ![brush, definition, smoothness].iter().all(|v| v.is_finite()) {
        return;
    }
    let (Some(place), Some(mut art)) = (Place::new(space, w, h), Canvas::new(px, w, h, space)) else { return };
    let (brush, definition) = (brush.clamp(0.0, 10.0), definition.clamp(0.0, 25.0));
    let blobs = (definition > 0.0).then(|| {
        let tone = art.tone();
        let around = art.mean(&tone, sponge_around(brush));
        let blobs = sponge_blobs(&art, &place, &tone, &around, brush, smoothness);
        (around, blobs)
    });
    let window = sponge_softness(brush, smoothness);
    art.colour = art.ranked((window, window), 0.5);
    // The colours are medians already, so each decides for itself.
    art.dab(SPONGE_SOFT, sponge_dab(brush), 0.0);
    if let Some((around, blobs)) = blobs {
        // How much detail is set off, and how far tones move to the middle; a definition below the
        // usual one does less of both.
        let detail = (0.03 * brush * definition / 20.0) as f32;
        let middle = (0.025 * (10.0 - brush) * (definition / 12.0).min(1.0)) as f32;
        let (tone, black_ink) = (art.tone(), art.black_ink());
        art.set_tone(|k| {
            let own = f32::from(tone[k]);
            let ends = 1.0 - 0.1 * brush as f32 * ((own - 128.0) / 128.0).powi(4);
            let set_off = own + (own - around[k]).clamp(-40.0, 40.0) * detail;
            let changed = set_off + (128.0 - set_off) * middle + definition as f32 * blobs[k] * ends;
            if black_ink { changed.max(own) } else { changed }
        });
    }
    art.paint(px);
}

/// Where Sponge dabs `art`, whose tones are `tone` with the mean `around` each: 1 in a lighter blob,
/// -1 in a darker one, and between the two in the narrow border between them.
fn sponge_blobs(art: &Canvas, place: &Place, tone: &[u8], around: &[f32], brush: f64, smoothness: f64) -> Vec<f32> {
    let near = art.rank(tone, (5.0, 5.0), 0.5);
    let blob = SPONGE_BLOB + 0.12 * brush;
    let blobs: Vec<u8> = (0..tone.len())
        .map(|k| {
            let q = place.at(k % art.w, k / art.w);
            let n = 2.5 * smooth_noise(SALT_SPONGE, q, blob) + 0.8 * smooth_noise(SALT_SPONGE + 1, q, 0.5 * blob);
            let near = f64::from(near[k]);
            let lean = ((near - f64::from(around[k])) / 12.0).clamp(-2.2, 2.2) * (0.5 + 0.03 * brush);
            // A larger brush holds more pigment, which dark colours show.
            let pigment = 0.1 + 0.16 * brush * (1.0 - near / 220.0).max(0.0);
            if n + lean > pigment { 255 } else { 0 }
        })
        .collect();
    let soft: Vec<u8> = art.mean(&blobs, SPONGE_CRISP).into_iter().map(|v| v.round() as u8).collect();
    let round = sponge_round(smoothness);
    art.rank(&soft, (round, round), 0.5).into_iter().map(|v| ((f32::from(v) / 255.0 - 0.5) * 6.0).clamp(-1.0, 1.0)).collect()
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
    let tide = 0.5 * f32::from(texture.clamp(1, 3) as u8 - 1);
    // The least detailed washes leave out the flecks and the narrow light strokes.
    let fine = share(detail as f32, 1.0, 4.0);
    let flecks = watercolor_flecks(&art, &first, fine * (0.35 + 0.65 * tide));
    let clear = (fine > 0.0).then(|| art.centered_median(5.0));
    let near = (tide > 0.0).then(|| Tide::new(&art, &first));
    let side = 6.05 - 0.15 * detail;
    art.dab(0.0, side, side + JUDGE);
    // A round brush can't fill the light corners narrower than itself.
    let radius = 2.84 - 0.06 * detail;
    let brush = art.disc(radius);
    art.colour = [0, 1, 2].map(|c| art.without_light(&art.colour[c], &brush));
    if let Some(clear) = &clear {
        light_strokes(&mut art, clear, radius, fine);
    }

    let tone = art.tone();
    let beside = art.lightest(&tone, &art.neighbours(1.5));
    art.set_tone(|k| {
        let own = f32::from(tone[k]);
        let pooled = 0.5 * (1.0 + tide) * (f32::from(beside[k]) - own);
        near.as_ref().map_or(own - pooled, |near| near.tone(k, own, pooled, tide)) * (1.0 - flecks[k])
    });

    let tone = art.tone();
    let spread = art.stretch(&tone, 0.07 * shadow.clamp(0.0, 10.0) - 0.01, 0.01);
    art.set_tone(|k| spread[usize::from(tone[k])]);
    art.paint(px);
}

/// How dark (0..1) the flecks are that Watercolor leaves in dark paint where `art`, whose tones are
/// `tone`, has marks narrower than 6 points that are darker still, at most as dark as `strength`.
fn watercolor_flecks(art: &Canvas, tone: &[u8], strength: f32) -> Vec<f32> {
    // The darkening goes in the coloured inks: in the black one too, it would darken twice.
    if art.black_ink() || strength <= 0.0 {
        return vec![0.0; tone.len()];
    }
    let tone = art.rank(tone, (3.0, 3.0), 0.5);
    let without = art.without_dark(&tone, &art.square(6.0));
    let fleck = |(own, around): (&u8, &u8)| {
        let (own, around) = (f32::from(*own), f32::from(*around));
        share(around - own, 13.0, 12.0) * share(200.0 - around, 0.0, 25.0) * strength
    };
    tone.iter().zip(&without).map(fleck).collect()
}

/// Paint the light strokes of the colours `clear` that Watercolor's round brush, `radius` points in
/// radius, is too wide for back over `art`, as strongly as `strength` (0..1).
fn light_strokes(art: &mut Canvas, clear: &[Vec<u8>; 3], radius: f64, strength: f32) {
    let light: Vec<u8> = (0..clear[0].len()).map(|k| clear[0][k].max(clear[1][k]).max(clear[2][k])).collect();
    let wide = art.without_light(&light, &art.disc(radius));
    // Less than √2, so that it is round at a pixel per point too.
    let brush = art.disc(1.4);
    let clear = [0, 1, 2].map(|c| art.without_light(&clear[c], &brush));
    let tone = art.tone();
    for (k, (own, wide)) in tone.into_iter().zip(wide).enumerate() {
        let light = f32::from(clear[0][k].max(clear[1][k]).max(clear[2][k]));
        let cover = strength * share(light - f32::from(own.max(wide)), 22.0, 14.0) * share(light, 150.0, 30.0);
        for (plane, clear) in art.colour.iter_mut().zip(&clear) {
            plane[k] = (f32::from(plane[k]) + (f32::from(clear[k]) - f32::from(plane[k])) * cover).round() as u8;
        }
    }
}

/// What Watercolor's tide lines follow: the edges within [`TIDE`] points of each pixel.
struct Tide {
    /// The lightest and the darkest tone around.
    light: Vec<u8>,
    dark: Vec<u8>,
    /// How near an edge lies (0..255), and the most and the least of that beside the pixel.
    step: Vec<u8>,
    high: Vec<u8>,
    low: Vec<u8>,
    /// Where uneven paint settles: 255 in its lighter patches, 0 in its darker ones.
    settled: Vec<u8>,
}

impl Tide {
    /// The edges of `art`, whose tones are `tone`.
    fn new(art: &Canvas, tone: &[u8]) -> Self {
        let around = art.block(TIDE);
        let (light, dark) = (art.lightest(tone, &around), art.darkest(tone, &around));
        let step: Vec<u8> = light.iter().zip(&dark).map(|(l, d)| l.saturating_sub(*d).saturating_mul(12)).collect();
        let line = art.block(1.0);
        let (high, low) = (art.lightest(&step, &line), art.darkest(&step, &line));
        // The line runs just past where the edge is seen: there its tones still tell the sides apart.
        let (light, dark) = (art.lightest(&light, &line), art.darkest(&dark, &line));
        let smooth = art.rank(tone, (5.0, 5.0), 0.5);
        let mean = art.mean(&smooth, 9.0);
        let settled: Vec<u8> =
            smooth.iter().zip(mean).map(|(own, mean)| (127.5 + 127.5 * (1.6 * (f32::from(*own) - mean)).clamp(-1.0, 1.0)).round() as u8).collect();
        Tide { light, dark, step, high, low, settled: art.rank(&settled, (3.0, 3.0), 0.5) }
    }

    /// The tone of pixel `k` for its painted tone `own` and the colour `pooled` at its border, with
    /// tide lines as strong as `tide` (0..1).
    fn tone(&self, k: usize, own: f32, pooled: f32, tide: f32) -> f32 {
        let [light, dark, step, high, low, settled] =
            [&self.light, &self.dark, &self.step, &self.high, &self.low, &self.settled].map(|plane| f32::from(plane[k]));
        let range = light - dark;
        // Light paint that is a little uneven settles in patches.
        let uneven = share(range, 0.0, 4.0) * share(60.0 - range, 0.0, 40.0) * share(own, 90.0, 70.0) * share(250.0 - own, 0.0, 15.0);
        let patch = settled / 127.5 - 1.0;
        let own = own + tide * uneven * patch.abs() * (14.0 * patch - 20.0);
        // How far above halfway across the edge the pixel's tone lies: only its light side changes.
        let above = own - 0.5 * (light + dark);
        if above < 0.0 {
            return own - pooled;
        }
        let paper = 1.4 * tide * step / 255.0 * (above / range.max(1.0)).min(1.0);
        let line = share(1.4 * (high - low) / 255.0, 0.2, 1.0) * share(range, -15.0, 45.0);
        (own + paper * (255.0 - own) - pooled) * (1.0 - tide * line)
    }
}
