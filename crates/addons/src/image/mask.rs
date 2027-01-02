//! Color masks: the colors of an image that are hidden.

#[cfg(test)]
mod tests;

use std::sync::Arc;

use vectorcraft_color::cms::{IccProfile, Intent, PROPHOTO_RGB, icc};
use vectorcraft_doc::color_mask::{ColorMask, MaskBackground, MaskMatch};
use vectorcraft_doc::{Document, ImageBlob, Node, NodeKind, changed_nodes};
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::bad;

use crate::image::{Background, Cleared, DecodedImages, MAX_COLORS, Match, Settings, can_change, clear, decode, leveled, own_copy, too_large};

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
        ColorMask {
            key,
            from,
            background,
            colors,
            picked: vec![],
            contiguous: self.contiguous,
            measure,
            tolerance: self.tolerance,
            softness: self.softness,
        }
    }
}

/// The masked pixels of `blob` (`None`: no pixel is hidden, the image's own pixels show) as
/// `settings` say, with errors of command `cmd`.
pub fn masked(blob: &ImageBlob, settings: &Settings, kept: Option<&mut DecodedImages>, cmd: &str) -> Result<Option<(String, ImageBlob, u64)>> {
    Ok(clear(blob, settings, kept, cmd)?.map(|out| (out.blob.content_key(), out.blob, out.cleared)))
}

/// The intent the colors of a mask are converted with, as the image's pixels are shown.
pub const INTENT: Intent = Intent::RelativeColorimetric;

/// The numbers of RGB profile `profile` that show nearest to the color that the numbers `color` of
/// RGB profile `from` make, for a profile that nothing converts into, as a scanner's can be: the
/// nearest of 17 levels a channel, then of the numbers around it at smaller and smaller steps, down
/// to a quarter of an 8-bit level. `None` when a profile can't convert.
pub fn nearest_numbers(profile: &IccProfile, from: &IccProfile, color: [f32; 3]) -> Option<[f32; 3]> {
    const LEVELS: u8 = 16;
    const LEAST_STEP: f32 = 1.0 / 1024.0;
    /// The search ends after this many moves and halvings. One that finds its place in the cell of
    /// the nearest level takes about a dozen.
    const ROUNDS: usize = 64;
    // Compared in ProPhoto RGB: many numbers of a wide space show as one color at the edge of sRGB,
    // where the search would stop away from the numbers that make that color.
    let wide = icc::builtin_rgb(PROPHOTO_RGB)?;
    let target = from.to_rgb_of(&wide, &color, INTENT, false)?;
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

/// The settings of mask `m` of the image pixels `own`, when the image's file has an EXIF
/// orientation: what the mask hides is read from them then, as its masked pixels can come from a
/// version that turned the pixels.
fn oriented_settings(m: &ColorMask, own: &ImageBlob) -> Option<Settings> {
    Settings::of(m).filter(|_| vectorcraft_doc::cmyk::exif_orientation(&own.bytes).is_some())
}

/// The size in pixels of the first image that [`recolored`] reads for the same arguments and that is
/// too large to change.
pub fn recolor_too_large(m: &ColorMask, [own, shown, new]: [&ImageBlob; 3]) -> Option<(u32, u32)> {
    let shown = oriented_settings(m, own).is_none().then_some(shown);
    [Some(own), shown, Some(new)].into_iter().flatten().find_map(too_large)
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
    let levels: Vec<u8> = match oriented_settings(m, own) {
        Some(settings) => super::levels(w as usize, h as usize, &|i| old.rgba16(i), &settings),
        None => {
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
    let (px, gray, icc) = own_copy(new, None, COLOR_MASK).ok()?;
    if px.dimensions() != (w, h) {
        return None;
    }
    let colors = if hides_its_colors(m) { recolor(&m.colors, old_icc.as_deref(), old_gray) } else { m.colors.clone() };
    let blob = match leveled(new, px, gray, icc, &Arc::new(levels), COLOR_MASK).ok()? {
        Some(out) => out.blob,
        None => new.clone(),
    };
    Some((colors, blob))
}

/// What an image's color mask shows of the image, for a command that changes the image's own pixels
/// (Crop Image, Remove Background) to change in the same way.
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
    /// are missing, or it hides nothing because the image can't be masked ([`can_change`]).
    pub fn of(doc: &Document, n: &Node) -> Option<Self> {
        let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) else { return None };
        let own = doc.images.get(&im.key)?;
        if !m.made_for(im) || own.is_cmyk() {
            return None;
        }
        if m.key == im.key {
            return can_change(own).then_some(Self::Own);
        }
        match oriented_settings(m, own) {
            Some(settings) => Some(masked(own, &settings, None, COLOR_MASK).ok()?.map_or(Self::Own, |(_, blob, _)| Self::Masked(blob))),
            None => doc.images.get(&m.key).cloned().map(Self::Masked),
        }
    }

    /// What the mask shows of the image after its background was cleared as `own` says: as much of
    /// each shown pixel is cleared as of the image's own, and the hidden ones stay hidden. `None`
    /// when the masked pixels can't be read or are of another size than the image: the engine then
    /// makes them again. An error when they are too large to change, or when none that is not clear
    /// would be left, as when the mask hides them all already.
    pub fn leveled(self, own: &Cleared, kept: Option<&mut DecodedImages>, cmd: &str) -> Result<Option<Self>> {
        let Self::Masked(shown) = self else { return Ok(Some(self)) };
        if let Some((w, h)) = too_large(&shown) {
            return Err(bad(cmd, format!("an image of {w} × {h} pixels is too large to change")));
        }
        let Ok((px, gray, icc)) = own_copy(&shown, kept, cmd) else { return Ok(None) };
        if px.dimensions() != (own.width, own.height) {
            return Ok(None);
        }
        if !px.any_shown() {
            return Err(bad(cmd, NOTHING_SHOWN));
        }
        match leveled(&shown, px, gray, icc, &own.levels, cmd)? {
            Some(out) if !out.left => Err(bad(cmd, NOTHING_SHOWN)),
            Some(out) => Ok(Some(Self::Masked(out.blob))),
            None => Ok(Some(Self::Masked(shown))),
        }
    }
}

/// Why Remove Background refuses an image whose color mask shows nothing but background.
pub const NOTHING_SHOWN: &str = "every pixel that the color mask shows matches the background: no image would be left";

/// Whether `n`, or anything in it (opacity-mask art included), is an image whose mask is out of
/// date ([`stale_mask`]). What is the same as in `old`, `n`'s counterpart before an edit, is not
/// looked at.
pub fn stale_in(doc: &Document, n: &Arc<Node>, old: Option<&Arc<Node>>) -> bool {
    if old.is_some_and(|o| Arc::ptr_eq(o, n)) {
        return false;
    }
    if stale_mask(doc, n) {
        return true;
    }
    let old_mask = old.and_then(|o| o.extras().mask.as_ref()).map(|m| &m.art);
    if n.extras().mask.as_ref().is_some_and(|m| stale_in(doc, &m.art, old_mask)) {
        return true;
    }
    let Some(children) = n.children() else { return false };
    let before = old.and_then(|o| o.children()).map_or(&[][..], Vec::as_slice);
    changed_nodes(before, children).any(|(_, c, b)| stale_in(doc, c, b))
}

/// Whether `n` is an image whose color mask was not made from its own pixels (or whose masked
/// pixels `doc` doesn't have). A mask that hides nothing (its masked pixels are the image's own)
/// is up to date while the image's key stays the same, even when its pixels are missing.
pub fn stale_mask(doc: &Document, n: &Node) -> bool {
    matches!((&n.kind, Document::color_mask_of(n)), (NodeKind::Image(im), Some(m))
        if im.pixels.is_none() && !(m.made_for(im) && (m.key == im.key || doc.images.contains_key(&m.key))))
}
