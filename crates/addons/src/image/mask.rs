//! Color masks: the colors of an image that are hidden.

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_color::cms::{IccProfile, Intent, PROPHOTO_RGB, SRGB, icc};
use vectorcraft_doc::color_mask::{ColorMask, MaskBackground, MaskMatch};
use vectorcraft_doc::{Document, ImageBlob, Node, NodeKind, changed_nodes};
use vectorcraft_engine_base::Result;

use crate::image::{Background, DecodedImages, MAX_COLORS, Match, Pixels, Settings, clear, decode, leveled};

/// Color Mask's command.
pub const COLOR_MASK: &str = "addon.image.colorMask";
/// Remove Color Mask's command.
pub const REMOVE_COLOR_MASK: &str = "addon.image.removeColorMask";
/// Apply Color Mask's command.
pub const APPLY_COLOR_MASK: &str = "addon.image.applyColorMask";

impl Settings {
    /// The settings a mask was made with, `None` when a file gave ones out of range.
    pub fn of(m: &ColorMask) -> Option<Self> {
        let percent = |v: f64| v.is_finite() && (0.0..=100.0).contains(&v);
        if !percent(m.tolerance) || !percent(m.softness) {
            return None;
        }
        let background = match m.background {
            MaskBackground::Edges => Background::Edges,
            MaskBackground::Corners => Background::Corners,
            MaskBackground::Colors if (1..=MAX_COLORS).contains(&m.colors.len()) => Background::Colors(m.colors.clone()),
            MaskBackground::Colors => return None,
        };
        let measure = match m.measure {
            MaskMatch::Distance => Match::Distance,
            MaskMatch::Channels => Match::Channels,
        };
        Some(Self { background, contiguous: m.contiguous, measure, tolerance: m.tolerance, softness: m.softness })
    }

    /// A mask with these settings whose masked pixels are `key`, made from the pixels `from`.
    pub fn mask(&self, key: String, from: String) -> ColorMask {
        let (background, colors) = match &self.background {
            Background::Edges => (MaskBackground::Edges, vec![]),
            Background::Corners => (MaskBackground::Corners, vec![]),
            Background::Colors(c) => (MaskBackground::Colors, c.clone()),
        };
        let measure = match self.measure {
            Match::Distance => MaskMatch::Distance,
            Match::Channels => MaskMatch::Channels,
        };
        ColorMask { key, from, background, colors, contiguous: self.contiguous, measure, tolerance: self.tolerance, softness: self.softness }
    }
}

/// The masked pixels of `blob` (`None`: no pixel is hidden, the image's own pixels show) as
/// `settings` say, with errors of command `cmd`.
pub fn masked(blob: &ImageBlob, settings: &Settings, kept: Option<&mut DecodedImages>, cmd: &str) -> Result<Option<(String, ImageBlob, u64)>> {
    Ok(clear(blob, settings, kept, cmd)?.map(|out| (out.blob.content_key(), out.blob, out.cleared)))
}

/// The intent the colors of a mask are converted with, as the image's pixels are shown.
pub const INTENT: Intent = Intent::RelativeColorimetric;

/// The numbers of RGB profile `profile` that show nearest to the sRGB color `color`, for a profile
/// that only converts to sRGB, as a scanner's can: the nearest of 17 levels a channel, then of the
/// numbers around it at smaller and smaller steps, down to a quarter of an 8-bit level. `None` when
/// the profile can't convert.
pub fn nearest_numbers(profile: &IccProfile, color: [f32; 3]) -> Option<[f32; 3]> {
    const LEVELS: u8 = 16;
    const LEAST_STEP: f32 = 1.0 / 1024.0;
    /// The search ends after this many moves and halvings. One that finds its place in the cell of
    /// the nearest level takes about a dozen.
    const ROUNDS: usize = 64;
    // Compared in ProPhoto RGB: many numbers of a wide space show as one color at the edge of sRGB,
    // where the search would stop away from the numbers that make that color.
    let wide = icc::builtin_rgb(PROPHOTO_RGB)?;
    let target = icc::builtin_rgb(SRGB)?.to_rgb_of(&wide, &color, INTENT, false)?;
    let nearest = |numbers: &[[f32; 3]]| {
        let mut shown = vec![[0.0f32; 3]; numbers.len()];
        profile.to_rgb_pixels_of(&wide, numbers.as_flattened(), shown.as_flattened_mut(), INTENT, false)?;
        let apart = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>();
        // Shown colors are compared at a sixteenth of an 8-bit level, past the rounding of the
        // conversion. Of several that show as near, as in a range the profile shows as one white, it
        // takes the one whose own numbers are nearest to the color's.
        let shown_as = |rgb: [f32; 3]| rgb.map(|v| (v * 4096.0).round());
        let ranked = numbers.iter().zip(shown).map(|(n, s)| (apart(shown_as(s), shown_as(target)), apart(*n, color), *n));
        ranked.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))).map(|(_, _, n)| n)
    };
    let cube =
        |axis: &[f32]| -> Vec<[f32; 3]> { axis.iter().flat_map(|r| axis.iter().flat_map(move |g| axis.iter().map(move |b| [*r, *g, *b]))).collect() };
    let levels: Vec<f32> = (0..=LEVELS).map(|i| f32::from(i) / f32::from(LEVELS)).collect();
    let mut at = nearest(&cube(&levels))?;
    let mut step = 0.5 / f32::from(LEVELS);
    for _ in 0..ROUNDS {
        if step < LEAST_STEP {
            break;
        }
        let [r, g, b] = at;
        let moved = |[dr, dg, db]: [f32; 3]| [r + dr, g + dg, b + db].map(|v| v.clamp(0.0, 1.0));
        // Where it is comes first, so it moves only to nearer numbers.
        let around: Vec<[f32; 3]> = std::iter::once(at).chain(cube(&[-step, 0.0, step]).into_iter().map(moved)).collect();
        let next = nearest(&around)?;
        if next == at {
            step /= 2.0;
        }
        at = next;
    }
    Some(at)
}

/// Recolors a mask's colors as pixels of an image with this ICC profile, gray or not.
type RecolorColors<'a> = dyn Fn(&[[u8; 3]], Option<&[u8]>, bool) -> Vec<[u8; 3]> + 'a;

/// Whether mask `m` hides the colors it lists, rather than ones found in the image: its colors are
/// then recolored with the image. A list a file made too long is not.
pub fn hides_its_colors(m: &ColorMask) -> bool {
    Settings::of(m).is_some_and(|s| matches!(s.background, Background::Colors(_)))
}

/// Color mask `m` for an image recolored pixel by pixel: `own` are the image's pixels, `shown` the
/// masked ones and `new` the recolored ones. Gives the new masked pixels, `new` with as much of each
/// pixel hidden as `shown` hides of `own`, and the mask's colors. When the mask hides the colors it
/// lists, `recolor` recolors each on its own (given the colors, the image's ICC profile and whether
/// it is gray). An image whose file has an EXIF orientation hides what the mask's settings hide of
/// `own`: its `shown` can come from a version that turned the pixels. `None` when an image can't be
/// read.
pub fn recolored(m: &ColorMask, recolor: &RecolorColors<'_>, [own, shown, new]: [&ImageBlob; 3]) -> Option<(Vec<[u8; 3]>, ImageBlob)> {
    let read = |blob: &ImageBlob| decode(blob, None, COLOR_MASK).ok();
    let (old, old_gray, old_icc) = read(own)?;
    let (w, h) = old.dimensions();
    let levels: Vec<u8> = match Settings::of(m) {
        Some(settings) if vectorcraft_doc::cmyk::exif_orientation(&own.bytes).is_some() => {
            super::levels(w as usize, h as usize, &|i| old.rgba16(i), &settings)
        }
        _ => {
            let shown = read(shown)?.0;
            if shown.dimensions() != (w, h) {
                return None;
            }
            let level = |i: usize| match (u32::from(old.rgba16(i)[3]), u32::from(shown.rgba16(i)[3])) {
                (0, _) => 255,
                (a, s) => ((s * 255 + a / 2) / a).min(255) as u8,
            };
            (0..w as usize * h as usize).map(level).collect()
        }
    };
    drop(old);
    let (px, gray, icc) = read(new)?;
    if px.dimensions() != (w, h) {
        return None;
    }
    let colors = if hides_its_colors(m) { recolor(&m.colors, old_icc.as_deref(), old_gray) } else { m.colors.clone() };
    let blob = match leveled(new, Arc::try_unwrap(px).unwrap_or_else(|px| Pixels::clone(&px)), gray, icc, &levels, COLOR_MASK).ok()? {
        Some(out) => out.blob,
        None => new.clone(),
    };
    Some((colors, blob))
}

/// What an image's color mask shows of the image, for a command that cuts the image's own pixels
/// (Crop Image) to cut in the same way.
#[derive(Clone, Debug)]
pub enum MaskPixels {
    /// The image's own pixels: the mask hides none.
    Own,
    /// The image's own pixels with the hidden ones clear, in the same places.
    Masked(ImageBlob),
}

impl MaskPixels {
    /// What the color mask of image node `n` shows of the image in `doc`. The masked pixels of an
    /// image whose file has an EXIF orientation are made again with the mask's settings, as a
    /// version that turned the pixels can have made them. `None` when `n` has no color mask, or one
    /// that the engine makes for the new pixels: its masked pixels are not of the image's own or
    /// are missing, or the image is CMYK, where a mask hides nothing until the image is RGB.
    pub fn of(doc: &Document, n: &Node) -> Option<Self> {
        let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) else { return None };
        let own = doc.images.get(&im.key)?;
        if !m.made_for(im) || own.is_cmyk() {
            return None;
        }
        if m.key == im.key {
            return Some(Self::Own);
        }
        match Settings::of(m) {
            Some(settings) if vectorcraft_doc::cmyk::exif_orientation(&own.bytes).is_some() => {
                Some(masked(own, &settings, None, COLOR_MASK).ok()?.map_or(Self::Own, |(_, blob, _)| Self::Masked(blob)))
            }
            _ => doc.images.get(&m.key).cloned().map(Self::Masked),
        }
    }
}

/// The opacity mask art of one document in which [`stale_in`] found nothing out of date, each with the art it was
/// compared with, by their addresses. For one pass, which keeps that art in memory.
#[derive(Default)]
pub struct UpToDate(HashSet<(*const Node, Option<*const Node>)>);

/// Whether `n`, or anything in it (opacity-mask art included), is an image whose mask is out of
/// date ([`stale_mask`]). What is the same as in `old`, `n`'s counterpart before an edit, is not
/// looked at. `known` records the opacity mask art already found up to date in this pass.
pub fn stale_in(doc: &Document, n: &Arc<Node>, old: Option<&Arc<Node>>, known: &mut UpToDate) -> bool {
    if old.is_some_and(|o| Arc::ptr_eq(o, n)) {
        return false;
    }
    if stale_mask(doc, n) {
        return true;
    }
    let old_mask = old.and_then(|o| o.extras().mask.as_ref()).map(|m| &m.art);
    if n.extras().mask.as_ref().is_some_and(|m| stale_art(doc, &m.art, old_mask, known)) {
        return true;
    }
    let Some(children) = n.children() else { return false };
    let before = old.and_then(|o| o.children()).map_or(&[][..], Vec::as_slice);
    changed_nodes(before, children).any(|(_, c, b)| stale_in(doc, c, b, known))
}

/// [`stale_in`] for the art of an opacity mask. Art that several objects share is looked at once for each counterpart,
/// and once altogether when it has no counterpart.
fn stale_art(doc: &Document, art: &Arc<Node>, old: Option<&Arc<Node>>, known: &mut UpToDate) -> bool {
    let key = (Arc::as_ptr(art), old.map(Arc::as_ptr));
    if known.0.contains(&(key.0, None)) || known.0.contains(&key) {
        return false;
    }
    if stale_in(doc, art, old, known) {
        return true;
    }
    known.0.insert(key);
    false
}

/// Whether `n` is an image whose color mask was not made from its own pixels (or whose masked
/// pixels `doc` doesn't have). A mask that hides nothing (its masked pixels are the image's own)
/// is up to date while the image's key stays the same, even when its pixels are missing.
pub fn stale_mask(doc: &Document, n: &Node) -> bool {
    matches!((&n.kind, Document::color_mask_of(n)), (NodeKind::Image(im), Some(m))
        if im.pixels.is_none() && !(m.made_for(im) && (m.key == im.key || doc.images.contains_key(&m.key))))
}
