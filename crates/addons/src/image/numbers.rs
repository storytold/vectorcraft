//! The numbers of an image's pixels, and the sRGB colors that they show as on the canvas.

#[cfg(test)]
mod tests;

use vectorcraft_color::cms::{IccProfile, ProfileKind, SRGB, icc::builtin_rgb};
use vectorcraft_doc::source_icc::{Scratch, neutral_srgb, rgba_in_srgb, source_profile};

use super::mask::{INTENT, nearest_numbers};

/// The space that the numbers of an image are in: the one of the RGB or gray ICC profile that the
/// canvas draws the image through, or sRGB, the default, for an image that it draws without one.
#[derive(Default)]
pub struct Numbers(Option<Profiled>);

/// A profile that images are drawn through, with the bytes it was read from.
struct Profiled {
    icc: Vec<u8>,
    profile: IccProfile,
}

impl Numbers {
    /// The numbers of an image that embeds ICC profile `icc` (empty for none), with RGB samples
    /// (`color`) or gray ones.
    pub fn of(icc: Vec<u8>, color: bool) -> Self {
        // An image is drawn as it is when its profile has no conversion to sRGB.
        let draws = |p: &IccProfile| rgba_in_srgb(&mut [[0; 4]], p, p.kind == ProfileKind::Gray, &mut Scratch::default()).is_some();
        let profile = source_profile(Some(&icc), color).filter(draws);
        Self(profile.map(|profile| Profiled { icc, profile }))
    }

    /// Whether every color has the same numbers in both.
    pub fn same_as(&self, other: &Self) -> bool {
        self.0.as_ref().map(|p| &p.icc) == other.0.as_ref().map(|p| &p.icc)
    }

    /// The sRGB color that a pixel with the numbers `c` shows as. A gray image has one number for
    /// each pixel, so each of `c` is a gray of its own there.
    pub fn shown(&self, c: [u8; 3]) -> [u8; 3] {
        let Some(Profiled { profile, .. }) = &self.0 else { return c };
        let mut scratch = Scratch::default();
        if profile.kind == ProfileKind::Gray {
            let mut px = c.map(|v| [v, v, v, 255]);
            let drawn = rgba_in_srgb(&mut px, profile, true, &mut scratch);
            return drawn.map_or(c, |()| px.map(|[gray, ..]| gray));
        }
        let [r, g, b] = c;
        let mut px = [[r, g, b, 255]];
        if rgba_in_srgb(&mut px, profile, false, &mut scratch).is_none() {
            return c;
        }
        let [[r, g, b, _]] = px;
        [r, g, b]
    }

    /// The numbers, of 8 bits each, of the pixels that show nearest to the sRGB color `c`. Each of
    /// its channels is a gray of its own in a gray image, so that only a gray becomes a gray.
    pub fn showing(&self, c: [u8; 3]) -> [u8; 3] {
        let Some(Profiled { profile, .. }) = &self.0 else { return c };
        let unit = c.map(|v| f32::from(v) / 255.0);
        if profile.kind == ProfileKind::Gray {
            return eight_bit(unit.map(|gray| gray_showing(profile, gray)));
        }
        let numbers = match profile.from_srgb(unit, INTENT) {
            Some(numbers) => <[f32; 3]>::try_from(numbers).ok(),
            None => builtin_rgb(SRGB).and_then(|srgb| nearest_numbers(profile, &srgb, unit)),
        };
        self.beside(numbers.map_or(c, eight_bit), c)
    }

    /// The RGB numbers at most one step from `numbers` on each channel that show as the sRGB color
    /// `c`: `numbers` themselves when they do, or when none does. Each channel of `numbers` was
    /// rounded on its own, which can end a step beside them. A color at the edge of sRGB keeps
    /// `numbers`, as many numbers outside sRGB show as it too.
    fn beside(&self, numbers: [u8; 3], c: [u8; 3]) -> [u8; 3] {
        if self.shown(numbers) == c || c.iter().any(|v| matches!(v, 0 | 255)) {
            return numbers;
        }
        let steps = numbers.map(|v| [v, v.saturating_sub(1), v.saturating_add(1)]);
        let [r, g, b] = &steps;
        let mut around = r.iter().flat_map(|r| g.iter().flat_map(move |g| b.iter().map(move |b| [*r, *g, *b])));
        around.find(|around| self.shown(*around) == c).unwrap_or(numbers)
    }

    /// The numbers here of the color that a pixel with the numbers `c` shows in an image of the
    /// numbers `from`. Between two RGB profiles, a color outside sRGB stays outside it.
    pub fn converted(&self, from: &Self, c: [u8; 3]) -> [u8; 3] {
        let color = c.map(|v| f32::from(v) / 255.0);
        if let (Some(Profiled { profile: from, .. }), Some(Profiled { profile: to, .. })) = (&from.0, &self.0)
            && from.kind == ProfileKind::Rgb
            && to.kind == ProfileKind::Rgb
            && let Some(numbers) = from.to_rgb_of(to, &color, INTENT, false).or_else(|| nearest_numbers(to, from, color))
        {
            return eight_bit(numbers);
        }
        self.showing(from.shown(c))
    }
}

/// The number of gray profile `profile`, from 0 to 1, that shows nearest to the sRGB gray `gray`:
/// one of the 256 numbers of 8 bits when the profile only converts to sRGB, and of several that
/// show as near, the one nearest to `gray` itself.
fn gray_showing(profile: &IccProfile, gray: f32) -> f32 {
    if let Some([number]) = profile.from_srgb([gray; 3], INTENT).as_deref() {
        return *number;
    }
    let numbers: Vec<f32> = (0..=u8::MAX).map(|v| f32::from(v) / 255.0).collect();
    let mut shown = vec![0.0f32; numbers.len() * 3];
    if profile.to_srgb_pixels(&numbers, &mut shown, INTENT).is_none() {
        return gray;
    }
    let apart = |(number, rgb): (&f32, &[f32; 3])| ((neutral_srgb(rgb) - gray).abs(), (number - gray).abs(), *number);
    let ranked = numbers.iter().zip(shown.as_chunks::<3>().0).map(apart);
    ranked.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))).map_or(gray, |(.., number)| number)
}

/// Numbers from 0 to 1 at 8 bits each.
fn eight_bit(numbers: [f32; 3]) -> [u8; 3] {
    numbers.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}
