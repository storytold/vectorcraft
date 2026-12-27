//! Effect › Artistic (Cutout, Dry Brush, Film Grain, Fresco, Paint Daubs and Palette Knife; the others
//! are in `drawn` and `paint`). Original filters built from public behavior documentation:
//! <https://helpx.adobe.com/illustrator/using/summary-effects.html> and
//! <https://helpx.adobe.com/photoshop-elements/using/artistic-filters.html>.
//! These are visual approximations, not reproductions of a proprietary algorithm.

use super::patches::{Canvas, JUDGE};
use super::pixelate::{Place, rand};
use super::texture::{premultiply, smooth_noise, straight};
use super::{PixelSpace, blur_plane, pick};

const MARGIN: f64 = 1.0;

const SALT_FILM: u64 = 256;
const SALT_DAUB: u64 = 272;

/// Paint Daubs' brush types, in the Brush Type menu's order: (label, parameter value).
/// Illustrator's list: <https://helpx.adobe.com/illustrator/using/filter-effects.html#paint_daubs>.
pub const PAINT_DAUB_BRUSH_TYPES: [(&str, &str); 6] = [
    ("Simple", "simple"),
    ("Light Rough", "lightRough"),
    ("Dark Rough", "darkRough"),
    ("Wide Sharp", "wideSharp"),
    ("Wide Blurry", "wideBlurry"),
    ("Sparkle", "sparkle"),
];

/// A Paint Daubs brush ([`PAINT_DAUB_BRUSH_TYPES`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintDaubBrush {
    Simple,
    LightRough,
    DarkRough,
    WideSharp,
    WideBlurry,
    Sparkle,
}

impl PaintDaubBrush {
    const ALL: [PaintDaubBrush; 6] = [
        PaintDaubBrush::Simple,
        PaintDaubBrush::LightRough,
        PaintDaubBrush::DarkRough,
        PaintDaubBrush::WideSharp,
        PaintDaubBrush::WideBlurry,
        PaintDaubBrush::Sparkle,
    ];

    /// The brush of Brush Type `value` (a [`PAINT_DAUB_BRUSH_TYPES`] value, any case); Simple otherwise.
    pub fn parse(value: &str) -> Self {
        if value.eq_ignore_ascii_case("wideRough") {
            return PaintDaubBrush::WideSharp;
        }
        if value.eq_ignore_ascii_case("hue") {
            return PaintDaubBrush::WideBlurry;
        }
        pick(&PAINT_DAUB_BRUSH_TYPES, &Self::ALL, value, PaintDaubBrush::Simple)
    }
}

/// Film Grain: each square point of the object is mixed with a random tone, as strongly as `grain`
/// (0..20) says and no less in the shadows than in the lights; its hue stays. The lightest tones of
/// the object are lightened to full brightness by `intensity` (0..10), over a range that `highlight`
/// (0..20) widens (see [`Canvas::highlights`]). The grain lies around the centre of the object's
/// bounds, so it moves with the object, and pixels larger than a point show it evened out.
/// Coverage is kept.
pub(super) fn film_grain(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, grain: f64, highlight: f64, intensity: f64) {
    if ![grain, highlight, intensity].iter().all(|v| v.is_finite()) {
        return;
    }
    let grain = (grain / 20.0).clamp(0.0, 1.0) as f32;
    let intensity = (intensity / 10.0).clamp(0.0, 1.0) as f32;
    if grain == 0.0 && intensity == 0.0 {
        return;
    }
    let (Some(place), Some(mut art)) = (Place::new(space, w, h), Canvas::new(px, w, h, space)) else { return };
    let tone = art.tone();
    let lift = art.highlights(&tone, highlight);
    let (black_ink, bare) = (art.black_ink(), art.bare());
    art.set_tone(|k| {
        let own = f32::from(tone[k]);
        // The grain puts no coloured ink where there is none.
        if bare[k] {
            return own;
        }
        let random = 255.0 * (0.5 + place.evened(k % w, k / w, |i, j| rand(SALT_FILM, i, j, 0) - 0.5)) as f32;
        let grained = own + (random - own) * grain;
        let grained = if black_ink { grained.max(own) } else { grained };
        grained + lift(own) * intensity
    });
    art.paint(px);
}

/// The coverage-weighted Gaussian softening of the planes `planes` (premultiplied by `alpha`) by
/// `sigma` pixels: each divided by the softened coverage, so transparency doesn't darken edges.
fn soften(planes: &mut [Vec<f32>], alpha: &[f32], w: usize, h: usize, sigma: f64) {
    let mut a = alpha.to_vec();
    blur_plane(&mut a, w, h, sigma);
    for plane in planes {
        for (v, c) in plane.iter_mut().zip(alpha) {
            *v *= c;
        }
        blur_plane(plane, w, h, sigma);
        for (v, c) in plane.iter_mut().zip(&a) {
            *v = if *c > 1e-4 { (*v / c).clamp(0.0, 1.0) } else { 0.0 };
        }
    }
}

/// The pixels' straight colour channels and their coverage (0..1), as planes.
fn planes(px: &[[u8; 4]]) -> ([Vec<f32>; 3], Vec<f32>) {
    let mut colours = std::array::from_fn(|_| Vec::with_capacity(px.len()));
    let mut alpha = Vec::with_capacity(px.len());
    for &p in px {
        for (plane, channel) in colours.iter_mut().zip(straight(p)) {
            plane.push(channel);
        }
        alpha.push(f32::from(p[3]) / 255.0);
    }
    (colours, alpha)
}

/// Cutout: the object as flat pieces of coloured paper. Its colours, softened as `simplicity`
/// (0..10) asks and less as `fidelity` (1..3) keeps detail, fall into `levels` (2..8) steps per
/// colour channel; each step's piece is painted in the average colour of what falls into it, so
/// colours keep their hue. Slivers (the blends along softened edges) take the nearest large
/// piece's colour, so the pieces meet with crisp edges. Coverage is kept.
pub(super) fn cutout(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, levels: f64, simplicity: f64, fidelity: f64) {
    if !([levels, simplicity, fidelity].iter().all(|v| v.is_finite()) && space.px.is_finite() && space.px > 0.0) {
        return;
    }
    let levels = levels.round().clamp(2.0, 8.0) as usize;
    // Simpler edges come from softer colours; more fidelity softens them less.
    let sigma = 0.6 * simplicity.clamp(0.0, 10.0) * (4.0 - fidelity.clamp(1.0, 3.0)) / 3.0 / space.px;
    let (mut colour, alpha) = planes(px);
    soften(&mut colour, &alpha, w, h, sigma);
    let at = |k: usize| [0, 1, 2].map(|i| colour[i].get(k).copied().unwrap_or(0.0));
    let piece = |c: [f32; 3]| c.iter().fold(0, |n, v| n * levels + ((v * levels as f32) as usize).min(levels - 1));
    // Each piece's colour: the coverage-weighted mean of the softened colours in it.
    let mut sums = vec![[0.0f64; 4]; levels * levels * levels];
    for (k, a) in alpha.iter().enumerate() {
        let c = at(k);
        let Some(sum) = sums.get_mut(piece(c)) else { continue };
        for (s, v) in sum.iter_mut().zip(c) {
            *s += f64::from(v * a);
        }
        sum[3] += f64::from(*a);
    }
    let mean = |sum: &[f64; 4]| [0, 1, 2].map(|i| (sum[i] / sum[3]) as f32);
    let total: f64 = sums.iter().map(|s| s[3]).sum();
    let heaviest = sums.iter().map(|s| s[3]).fold(0.0, f64::max);
    // Pieces of at least 1% of the object (and always the largest one) are kept.
    let large: Vec<[f32; 3]> = sums.iter().filter(|s| s[3] > 0.0 && (s[3] >= 0.01 * total || s[3] >= heaviest)).map(mean).collect();
    let paint: Vec<Option<[f32; 3]>> = sums
        .iter()
        .map(|s| {
            let c = (s[3] > 0.0).then(|| mean(s))?;
            let far = |o: &[f32; 3]| o.iter().zip(c).map(|(a, b)| (a - b) * (a - b)).sum::<f32>();
            large.iter().min_by(|a, b| far(a).total_cmp(&far(b))).copied()
        })
        .collect();
    for (k, p) in px.iter_mut().enumerate() {
        if p[3] == 0 {
            continue;
        }
        if let Some(Some(c)) = paint.get(piece(at(k))) {
            *p = premultiply(*c, f32::from(p[3]) / 255.0);
        }
    }
}

/// The window (points, across and down) of a Paint Daubs dab `size` (1..50) wide; the wide brushes'
/// are flat.
fn paint_daub_window(size: f64, kind: PaintDaubBrush) -> (f64, f64) {
    let size = size.clamp(1.0, 50.0);
    match kind {
        PaintDaubBrush::WideSharp | PaintDaubBrush::WideBlurry => (1.5 * size, 0.6 * size),
        PaintDaubBrush::Simple | PaintDaubBrush::LightRough | PaintDaubBrush::DarkRough | PaintDaubBrush::Sparkle => (size, size),
    }
}

/// How far (document units) from a pixel the colours lie that Paint Daubs paints it with.
pub(super) fn paint_daub_reach(size: f64, kind: PaintDaubBrush) -> f64 {
    let (across, down) = paint_daub_window(size, kind);
    // The dab, the softening of the blurry brush, and the neighbours that sharpen it.
    0.5 * across.max(down) + 0.15 * size + 3.0 * MARGIN
}

/// How many of the colours in a Paint Daubs dab are darker than the one it is painted with: light
/// paint covers dark.
const DAUB_SHARE: f64 = 0.7935;

/// Paint Daubs: the object painted in thick dabs `size` (1..50) points wide in which the lighter
/// paint covers the darker, their borders and the weave of the paint sharpened by `sharpness`
/// (0..40). `kind` roughens the dabs with light or dark bristles, widens them, or adds sparkles.
/// Coverage is kept.
pub(super) fn paint_daubs(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, size: f64, sharpness: f64, kind: PaintDaubBrush) {
    if !([size, sharpness].iter().all(|v| v.is_finite()) && size > 0.0) {
        return;
    }
    let (Some(place), Some(mut art)) = (Place::new(space, w, h), Canvas::new(px, w, h, space)) else { return };
    // Wide dabs lie across the document: along the raster's columns in a view turned on its side.
    // In between, where a window can't be turned, they gradually become square.
    let (across, down) = paint_daub_window(size, kind);
    let [a, b, ..] = space.to_doc.as_coeffs();
    let (cos, sin) = if a.hypot(b) > 0.0 { (a / a.hypot(b), b / a.hypot(b)) } else { (1.0, 0.0) };
    art.colour = art.ranked(((across * cos).hypot(down * sin), (across * sin).hypot(down * cos)), DAUB_SHARE);
    let sharpness = sharpness.clamp(0.0, 40.0);
    let size = size.clamp(1.0, 50.0);
    match kind {
        PaintDaubBrush::WideSharp => art.sharpen(1.5 * sharpness),
        PaintDaubBrush::WideBlurry => {
            art.soften(0.3 * size);
            art.sharpen(0.3 * sharpness);
        }
        PaintDaubBrush::Simple | PaintDaubBrush::LightRough | PaintDaubBrush::DarkRough | PaintDaubBrush::Sparkle => art.sharpen(sharpness),
    }
    let tone = art.tone();
    let own = |k: usize| f32::from(tone[k]);
    let noise = |k: usize, size: f64| smooth_noise(SALT_DAUB, place.at(k % w, k / w), size) as f32;
    let bristle = |k: usize| (2.0 * noise(k, 1.5 + 0.1 * size)).clamp(0.0, 1.0);
    match kind {
        PaintDaubBrush::LightRough => art.whiten(|k| 0.35 * bristle(k)),
        PaintDaubBrush::DarkRough if art.black_ink() => {}
        PaintDaubBrush::DarkRough => art.set_tone(|k| own(k) * (1.0 - 0.35 * bristle(k))),
        // Bright specks on the lighter dabs.
        PaintDaubBrush::Sparkle => art.whiten(|k| (8.0 * (noise(k, 4.0) - 0.45)).clamp(0.0, 1.0) * ((own(k) - 100.0) / 60.0).clamp(0.0, 1.0)),
        PaintDaubBrush::Simple | PaintDaubBrush::WideSharp | PaintDaubBrush::WideBlurry => {}
    }
    art.paint(px);
}

/// Fresco: the object in short, coarse dabs on dark plaster. Its tones are spread so that the
/// darkest fifth turns black and the lightest fifth white, and busy areas darken further. The
/// transparent part of its bounds counts among them as white, and one tone that fills more than
/// four fifths as dark, unless it is white. `brush_size` (1..10) and a smaller `brush_detail` (0..10) widen the dabs; `texture` (1..3)
/// darkens the busy areas more. Coverage is kept.
pub(super) fn fresco(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, brush_size: f64, brush_detail: f64, texture: f64) {
    if ![brush_size, brush_detail, texture].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(mut art) = Canvas::new(px, w, h, space) else { return };
    let brush_size = brush_size.clamp(1.0, 10.0);
    let coarse = 10.0 - brush_detail.clamp(0.0, 10.0);
    let texture = texture.round().clamp(1.0, 3.0) as f32;
    let tone = art.tone();
    let spread = art.crush(&tone, 0.2, 0.2);
    // Light and dark marks narrower than the window: none in a plain area or along a plain edge.
    let window = art.square(4.0 + 0.35 * brush_size + 0.1 * coarse);
    let without_light = art.lightest(&art.darkest(&tone, &window), &window);
    let without_dark = art.darkest(&art.lightest(&tone, &window), &window);
    art.set_tone(|k| {
        let (own, busy) = (f32::from(tone[k]), f32::from(without_dark[k].saturating_sub(without_light[k])));
        let dabbed = spread[usize::from(tone[k])] * (-(0.03 + 0.01 * texture) * (busy - 9.0).max(0.0)).exp();
        // A little of the first colour glimmers in the dark of a busy area.
        dabbed.max(0.16 * (own - 30.0 * (texture - 1.0)).max(0.0) * (busy / 6.0).min(1.0))
    });
    let side = 2.0 + 0.3 * brush_size + 0.1 * coarse;
    art.dab(0.0, side, side + JUDGE);
    art.paint(px);
}

/// How wide (points) Dry Brush's dabs are at Brush Size `size` (1..10) and Brush Detail `detail`
/// (0..10; 10 keeps the most detail).
fn dry_brush_side(size: f64, detail: f64) -> f64 {
    3.0 + 0.7 * size.clamp(1.0, 10.0) + 0.3 * (10.0 - detail.clamp(0.0, 10.0))
}

/// How far (document units) Dry Brush reads from a pixel: its dabs, and what softens or judges them.
pub(super) fn dry_brush_reach(size: f64, detail: f64) -> f64 {
    0.5 * dry_brush_side(size, detail) + JUDGE + 2.0 * MARGIN
}

/// Dry Brush: the object in small, flat dabs that meet at crisp borders. A
/// larger `size` (1..10) and a smaller `detail` (0..10) paint wider dabs, and `texture` (1..3)
/// keeps the dabs' colours stronger. Coverage is kept.
pub(super) fn dry_brush(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, size: f64, detail: f64, texture: f64) {
    if ![size, detail, texture].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(mut art) = Canvas::new(px, w, h, space) else { return };
    let side = dry_brush_side(size, detail);
    art.dab(4.0 - texture.clamp(1.0, 3.0), side, side + JUDGE);
    art.paint(px);
}

/// How often Palette Knife goes over the object at Stroke Detail `detail` (1..3): each time
/// smooths the outlines of its patches.
fn palette_knife_passes(detail: f64) -> u8 {
    4 - detail.round().clamp(1.0, 3.0) as u8
}

/// How wide (points) the window is that Softness `softness` (0..10) blurs the patches over.
fn palette_knife_blur(softness: f64) -> f64 {
    0.7 * softness.clamp(0.0, 10.0)
}

/// How far (document units) from a pixel the colours lie that Palette Knife paints it with.
pub(super) fn palette_knife_reach(stroke_size: f64, stroke_detail: f64, softness: f64) -> f64 {
    0.5 * stroke_size.clamp(1.0, 50.0) * f64::from(palette_knife_passes(stroke_detail)) + 0.5 * palette_knife_blur(softness) + 2.0 * MARGIN
}

/// Artistic › Palette Knife: the object in flat patches about `stroke_size` (1..50) points wide,
/// each of the commonest tone there, with their hues smeared as widely. A smaller `stroke_detail`
/// (1..3) rounds the patches' outlines, and `softness` (0..10) blurs them. Coverage is kept.
pub(super) fn palette_knife(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, stroke_size: f64, stroke_detail: f64, softness: f64) {
    if ![stroke_size, stroke_detail, softness].iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(mut art) = Canvas::new(px, w, h, space) else { return };
    let side = stroke_size.clamp(1.0, 50.0);
    let mut tone = art.tone();
    for _ in 0..palette_knife_passes(stroke_detail) {
        tone = art.commonest(&tone, side);
    }
    let tone = art.mean(&tone, palette_knife_blur(softness));
    art.soften(side);
    art.set_tone(|k| tone[k]);
    art.paint(px);
}
